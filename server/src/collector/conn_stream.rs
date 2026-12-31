use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::collector::writer::{
    ClosedConnRecord, CollectorBatch, DomainTouch, HourlyDelta, HourlyKey, WriterCommand,
};
use crate::collector::{
    BACKOFF_STEPS_SECS, CaptureSource, CollectorRuntimeState, ConnKind, ConnTupleKey,
    LiveConnectionItem, ShortConnDedupTracker, is_loopback_or_unspecified_ip, normalize_host,
};
use crate::mihomo::client::MihomoClient;
use crate::mihomo::provider_map::ProviderMapCache;
use crate::mihomo::types::{MihomoConnection, MihomoConnectionsSnapshot};

#[derive(Debug, Clone)]
struct ActiveConnState {
    conn_id: String,
    conn_kind: ConnKind,
    source_ip: String,
    source_port: u16,
    host: String,
    host_from_ip_fallback: bool,
    dst_ip: String,
    dst_port: u16,
    network: String,
    rule: String,
    rule_payload: String,
    group_name: String,
    node_name: String,
    provider_name: String,
    chains: Vec<String>,
    started_at: i64,
    last_upload: u64,
    last_download: u64,
    last_upload_speed_bps: u64,
    last_download_speed_bps: u64,
    process_name: Option<String>,
    process_path: Option<String>,
    seen_in_tick: bool,
}

impl ActiveConnState {
    fn to_closed_record(
        &self,
        closed_at: i64,
        runtime_state: &CollectorRuntimeState,
    ) -> ClosedConnRecord {
        let (process_name, process_path) = if self.process_name.is_some() {
            (self.process_name.clone(), self.process_path.clone())
        } else if let Some((hint_name, hint_path)) = runtime_state.lookup_agent_process_hint(
            &self.source_ip,
            self.source_port,
            self.started_at,
        ) {
            (Some(hint_name), hint_path)
        } else {
            (None, None)
        };

        ClosedConnRecord {
            conn_id: self.conn_id.clone(),
            conn_kind: self.conn_kind,
            capture_source: CaptureSource::WsConn,
            source_ip: self.source_ip.clone(),
            source_port: self.source_port,
            host: self.host.clone(),
            dst_ip: self.dst_ip.clone(),
            dst_port: self.dst_port,
            network: self.network.clone(),
            rule: self.rule.clone(),
            rule_payload: self.rule_payload.clone(),
            group_name: self.group_name.clone(),
            node_name: self.node_name.clone(),
            provider_name: self.provider_name.clone(),
            upload_bytes: self.last_upload,
            download_bytes: self.last_download,
            started_at: self.started_at,
            closed_at,
            process_name,
            process_path,
        }
    }

    fn to_live_item(&self) -> LiveConnectionItem {
        LiveConnectionItem {
            conn_id: self.conn_id.clone(),
            conn_kind: self.conn_kind,
            source_ip: self.source_ip.clone(),
            source_port: self.source_port,
            host: self.host.clone(),
            dst_ip: self.dst_ip.clone(),
            dst_port: self.dst_port,
            network: self.network.clone(),
            rule: self.rule.clone(),
            rule_payload: self.rule_payload.clone(),
            group_name: self.group_name.clone(),
            node_name: self.node_name.clone(),
            provider_name: self.provider_name.clone(),
            chains: self.chains.clone(),
            upload_bytes: self.last_upload,
            download_bytes: self.last_download,
            upload_speed_bps: self.last_upload_speed_bps,
            download_speed_bps: self.last_download_speed_bps,
            started_at: self.started_at,
            process_name: self.process_name.clone(),
            process_path: self.process_path.clone(),
        }
    }
}

/// 启动 `ws://.../connections` 主采集协程，负责秒级快照字节增量结算、链式代理去重与断线退避重连。
pub fn spawn_connections_collector(
    client: MihomoClient,
    provider_map: ProviderMapCache,
    dedup_tracker: ShortConnDedupTracker,
    runtime_state: CollectorRuntimeState,
    writer_tx: mpsc::Sender<WriterCommand>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut active_conns: HashMap<String, ActiveConnState> = HashMap::new();
        let mut backoff_idx = 0usize;

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            let ws_url = match client.build_connections_ws_url() {
                Ok(url) => url,
                Err(err) => {
                    tracing::error!(error = %err, "构造 /connections WS 地址失败");
                    break;
                }
            };

            match connect_async(&ws_url).await {
                Ok((mut ws_stream, _)) => {
                    tracing::info!("已连接 Mihomo /connections WebSocket 数据流");
                    backoff_idx = 0;
                    let mut is_first_snapshot = true;
                    let mut last_tick_instant: Option<Instant> = None;

                    loop {
                        tokio::select! {
                            maybe_msg = ws_stream.next() => {
                                match maybe_msg {
                                    Some(Ok(Message::Text(text))) => {
                                        match serde_json::from_str::<MihomoConnectionsSnapshot>(&text) {
                                            Ok(snapshot) => {
                                                let now_instant = Instant::now();
                                                let now_ts = Utc::now().timestamp();
                                                let elapsed_secs = last_tick_instant
                                                    .map(|prev| now_instant.saturating_duration_since(prev).as_secs_f64().max(0.2))
                                                    .unwrap_or(1.0);
                                                last_tick_instant = Some(now_instant);

                                                let batch = process_snapshot(
                                                    snapshot,
                                                    now_ts,
                                                    now_instant,
                                                    elapsed_secs,
                                                    is_first_snapshot,
                                                    &mut active_conns,
                                                    &provider_map,
                                                    &dedup_tracker,
                                                    &runtime_state,
                                                );
                                                is_first_snapshot = false;

                                                if !batch.is_empty()
                                                    && writer_tx.send(WriterCommand::ApplyBatch(batch)).await.is_err()
                                                {
                                                    return;
                                                }
                                            }
                                            Err(err) => {
                                                tracing::warn!(error = %err, "解析 /connections JSON 快照失败");
                                            }
                                        }
                                    }
                                    Some(Ok(Message::Binary(bin))) => {
                                        if let Ok(snapshot) = serde_json::from_slice::<MihomoConnectionsSnapshot>(&bin) {
                                            let now_instant = Instant::now();
                                            let now_ts = Utc::now().timestamp();
                                            let elapsed_secs = last_tick_instant
                                                .map(|prev| now_instant.saturating_duration_since(prev).as_secs_f64().max(0.2))
                                                .unwrap_or(1.0);
                                            last_tick_instant = Some(now_instant);

                                            let batch = process_snapshot(
                                                snapshot,
                                                now_ts,
                                                now_instant,
                                                elapsed_secs,
                                                is_first_snapshot,
                                                &mut active_conns,
                                                &provider_map,
                                                &dedup_tracker,
                                                &runtime_state,
                                            );
                                            is_first_snapshot = false;

                                            if !batch.is_empty()
                                                && writer_tx.send(WriterCommand::ApplyBatch(batch)).await.is_err()
                                            {
                                                return;
                                            }
                                        }
                                    }
                                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                                    Some(Ok(Message::Close(_))) | None => {
                                        tracing::warn!("Mihomo /connections WebSocket 已断开，结算当前活跃连接并准备重连");
                                        break;
                                    }
                                    Some(Err(err)) => {
                                        tracing::warn!(error = %err, "读取 Mihomo /connections WebSocket 失败");
                                        break;
                                    }
                                }
                            }
                            _ = shutdown_rx.changed() => {
                                if *shutdown_rx.borrow() {
                                    settle_all_active(&mut active_conns, &writer_tx, &runtime_state).await;
                                    return;
                                }
                            }
                        }
                    }

                    // WS 断线或 Mihomo 重启时全量结算活跃表，防止未关闭连接丢失明细。
                    settle_all_active(&mut active_conns, &writer_tx, &runtime_state).await;
                }
                Err(err) => {
                    runtime_state.set_conn_ws_online(false);
                    tracing::warn!(error = %err, "连接 Mihomo /connections WebSocket 失败");
                }
            }

            let wait_secs = BACKOFF_STEPS_SECS[backoff_idx.min(BACKOFF_STEPS_SECS.len() - 1)];
            backoff_idx = (backoff_idx + 1).min(BACKOFF_STEPS_SECS.len() - 1);

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {}
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn process_snapshot(
    snapshot: MihomoConnectionsSnapshot,
    now_ts: i64,
    now_instant: Instant,
    elapsed_secs: f64,
    is_first_snapshot: bool,
    active_conns: &mut HashMap<String, ActiveConnState>,
    provider_map: &ProviderMapCache,
    dedup_tracker: &ShortConnDedupTracker,
    runtime_state: &CollectorRuntimeState,
) -> CollectorBatch {
    for state in active_conns.values_mut() {
        state.seen_in_tick = false;
        state.last_upload_speed_bps = 0;
        state.last_download_speed_bps = 0;
    }

    let hour_ts = now_ts - now_ts.rem_euclid(3600);
    let connections = snapshot.connections.unwrap_or_default();

    let mut batch = CollectorBatch::default();
    let mut seen_tuples = Vec::with_capacity(connections.len());
    let mut client_delta_up_total = 0u64;
    let mut client_delta_down_total = 0u64;
    let mut tunnel_delta_up_total = 0u64;
    let mut tunnel_delta_down_total = 0u64;

    for raw_conn in connections {
        let parsed = extract_conn_fields(&raw_conn, now_ts, provider_map);

        if parsed.conn_kind == ConnKind::Client && parsed.source_port > 0 && parsed.dst_port > 0 {
            seen_tuples.push(ConnTupleKey {
                network: parsed.network.clone(),
                source_ip: parsed.source_ip.clone(),
                source_port: parsed.source_port,
                dst_port: parsed.dst_port,
            });
        }

        if let Some(existing) = active_conns.get_mut(&raw_conn.id) {
            existing.seen_in_tick = true;
            // 若建连首帧尚未完成 TLS 嗅探，后续帧补齐了真实域名，则原地升级为真实域名。
            if existing.host_from_ip_fallback && !parsed.host_from_ip_fallback {
                existing.host = parsed.host;
                existing.host_from_ip_fallback = false;
            }
            if existing.conn_kind == ConnKind::Client
                && existing.process_name.is_none()
                && let Some((hint_name, hint_path)) = runtime_state.lookup_agent_process_hint(
                    &existing.source_ip,
                    existing.source_port,
                    existing.started_at,
                )
            {
                existing.process_name = Some(hint_name);
                existing.process_path = hint_path;
            }

            let delta_up = raw_conn.upload.saturating_sub(existing.last_upload);
            let delta_down = raw_conn.download.saturating_sub(existing.last_download);
            existing.last_upload = raw_conn.upload;
            existing.last_download = raw_conn.download;
            existing.last_upload_speed_bps = ((delta_up as f64) / elapsed_secs) as u64;
            existing.last_download_speed_bps = ((delta_down as f64) / elapsed_secs) as u64;

            match existing.conn_kind {
                ConnKind::Client => {
                    client_delta_up_total = client_delta_up_total.saturating_add(delta_up);
                    client_delta_down_total = client_delta_down_total.saturating_add(delta_down);
                }
                ConnKind::Tunnel => {
                    tunnel_delta_up_total = tunnel_delta_up_total.saturating_add(delta_up);
                    tunnel_delta_down_total = tunnel_delta_down_total.saturating_add(delta_down);
                }
            }

            if delta_up > 0 || delta_down > 0 {
                batch.hourly_deltas.push(HourlyDelta {
                    key: HourlyKey {
                        hour_ts,
                        conn_kind: existing.conn_kind,
                        source_ip: existing.source_ip.clone(),
                        host: existing.host.clone(),
                        provider_name: existing.provider_name.clone(),
                        node_name: existing.node_name.clone(),
                    },
                    req_count: 0,
                    upload_bytes: delta_up,
                    download_bytes: delta_down,
                });

                if existing.conn_kind == ConnKind::Client {
                    if existing.dst_ip.is_empty() && !parsed.dst_ip.is_empty() {
                        existing.dst_ip = parsed.dst_ip;
                    }
                    batch.domain_touches.push(DomainTouch {
                        host: existing.host.clone(),
                        source_ip: existing.source_ip.clone(),
                        dst_ip: valid_ip_literal(&existing.dst_ip),
                        seen_at: now_ts,
                        had_upload: delta_up > 0,
                    });
                }
            }
        } else {
            // WS 建立后的首帧快照中，早已存在的历史长连接仅建立字节基线，避免服务重启或断线重连导致历史流量重复累加。
            let is_preexisting_baseline = is_first_snapshot && parsed.started_at + 2 < now_ts;

            let (init_req, init_up, init_down) = if is_preexisting_baseline {
                (0u64, 0u64, 0u64)
            } else {
                (1u64, raw_conn.upload, raw_conn.download)
            };

            let up_speed = ((init_up as f64) / elapsed_secs) as u64;
            let down_speed = ((init_down as f64) / elapsed_secs) as u64;

            if !is_preexisting_baseline {
                match parsed.conn_kind {
                    ConnKind::Client => {
                        client_delta_up_total = client_delta_up_total.saturating_add(init_up);
                        client_delta_down_total = client_delta_down_total.saturating_add(init_down);
                    }
                    ConnKind::Tunnel => {
                        tunnel_delta_up_total = tunnel_delta_up_total.saturating_add(init_up);
                        tunnel_delta_down_total = tunnel_delta_down_total.saturating_add(init_down);
                    }
                }

                batch.hourly_deltas.push(HourlyDelta {
                    key: HourlyKey {
                        hour_ts,
                        conn_kind: parsed.conn_kind,
                        source_ip: parsed.source_ip.clone(),
                        host: parsed.host.clone(),
                        provider_name: parsed.provider_name.clone(),
                        node_name: parsed.node_name.clone(),
                    },
                    req_count: init_req,
                    upload_bytes: init_up,
                    download_bytes: init_down,
                });
            }

            if parsed.conn_kind == ConnKind::Client {
                batch.domain_touches.push(DomainTouch {
                    host: parsed.host.clone(),
                    source_ip: parsed.source_ip.clone(),
                    dst_ip: valid_ip_literal(&parsed.dst_ip),
                    seen_at: if is_preexisting_baseline {
                        parsed.started_at
                    } else {
                        now_ts
                    },
                    had_upload: init_up > 0,
                });
            }

            let (init_proc_name, init_proc_path) =
                if parsed.conn_kind == ConnKind::Client && parsed.process_name.is_none() {
                    if let Some((hint_name, hint_path)) = runtime_state.lookup_agent_process_hint(
                        &parsed.source_ip,
                        parsed.source_port,
                        parsed.started_at,
                    ) {
                        (Some(hint_name), hint_path)
                    } else {
                        (None, None)
                    }
                } else {
                    (parsed.process_name, parsed.process_path)
                };

            active_conns.insert(
                raw_conn.id.clone(),
                ActiveConnState {
                    conn_id: raw_conn.id,
                    conn_kind: parsed.conn_kind,
                    source_ip: parsed.source_ip,
                    source_port: parsed.source_port,
                    host: parsed.host,
                    host_from_ip_fallback: parsed.host_from_ip_fallback,
                    dst_ip: parsed.dst_ip,
                    dst_port: parsed.dst_port,
                    network: parsed.network,
                    rule: parsed.rule,
                    rule_payload: parsed.rule_payload,
                    group_name: parsed.group_name,
                    node_name: parsed.node_name,
                    provider_name: parsed.provider_name,
                    chains: parsed.chains,
                    started_at: parsed.started_at,
                    last_upload: raw_conn.upload,
                    last_download: raw_conn.download,
                    last_upload_speed_bps: up_speed,
                    last_download_speed_bps: down_speed,
                    process_name: init_proc_name,
                    process_path: init_proc_path,
                    seen_in_tick: true,
                },
            );
        }
    }

    if !seen_tuples.is_empty() {
        dedup_tracker.mark_seen_batch(&seen_tuples, now_instant);
    }

    active_conns.retain(|_, state| {
        if state.seen_in_tick {
            true
        } else {
            batch
                .closed_logs
                .push(state.to_closed_record(now_ts, runtime_state));
            false
        }
    });

    let mut live_items: Vec<LiveConnectionItem> = active_conns
        .values()
        .map(ActiveConnState::to_live_item)
        .collect();
    live_items.sort_by(|left, right| right.upload_bytes.cmp(&left.upload_bytes));

    let client_up_bps = if is_first_snapshot {
        0
    } else {
        ((client_delta_up_total as f64) / elapsed_secs) as u64
    };
    let client_down_bps = if is_first_snapshot {
        0
    } else {
        ((client_delta_down_total as f64) / elapsed_secs) as u64
    };
    let tunnel_up_bps = if is_first_snapshot {
        0
    } else {
        ((tunnel_delta_up_total as f64) / elapsed_secs) as u64
    };
    let tunnel_down_bps = if is_first_snapshot {
        0
    } else {
        ((tunnel_delta_down_total as f64) / elapsed_secs) as u64
    };

    runtime_state.update_connections_snapshot(
        now_ts,
        client_up_bps,
        client_down_bps,
        tunnel_up_bps,
        tunnel_down_bps,
        live_items,
    );

    batch
}

async fn settle_all_active(
    active_conns: &mut HashMap<String, ActiveConnState>,
    writer_tx: &mpsc::Sender<WriterCommand>,
    runtime_state: &CollectorRuntimeState,
) {
    runtime_state.set_conn_ws_online(false);
    if active_conns.is_empty() {
        return;
    }
    let now_ts = Utc::now().timestamp();
    let closed_logs: Vec<ClosedConnRecord> = active_conns
        .drain()
        .map(|(_, state)| state.to_closed_record(now_ts, runtime_state))
        .collect();
    let batch = CollectorBatch {
        hourly_deltas: Vec::new(),
        closed_logs,
        domain_touches: Vec::new(),
    };
    let _ = writer_tx.send(WriterCommand::ApplyBatch(batch)).await;
}

struct ExtractedConnFields {
    conn_kind: ConnKind,
    source_ip: String,
    source_port: u16,
    host: String,
    host_from_ip_fallback: bool,
    dst_ip: String,
    dst_port: u16,
    network: String,
    rule: String,
    rule_payload: String,
    group_name: String,
    node_name: String,
    provider_name: String,
    chains: Vec<String>,
    started_at: i64,
    process_name: Option<String>,
    process_path: Option<String>,
}

/// 解析单条 Mihomo 连接并完成链式代理 `client` / `tunnel` 分类与出口节点订阅映射。
fn classify_conn_kind(raw_conn: &MihomoConnection) -> ConnKind {
    let top_group = raw_conn
        .chains
        .last()
        .map(|item| item.trim())
        .unwrap_or("");
    // Mihomo 内部 dialer-proxy 隧道连接与内核自身连接（Inner / 空源 IP / Jump 拨号链）统一归为 tunnel，防止业务总流量翻倍。
    let is_tunnel = raw_conn.metadata.conn_type.eq_ignore_ascii_case("Inner")
        || is_loopback_or_unspecified_ip(&raw_conn.metadata.source_ip)
        || top_group.eq_ignore_ascii_case("Jump");

    if is_tunnel {
        ConnKind::Tunnel
    } else {
        ConnKind::Client
    }
}

fn valid_ip_literal(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.parse::<IpAddr>().is_ok() {
        trimmed.to_string()
    } else {
        String::new()
    }
}

fn extract_conn_fields(
    raw_conn: &MihomoConnection,
    fallback_ts: i64,
    provider_map: &ProviderMapCache,
) -> ExtractedConnFields {
    let conn_kind = classify_conn_kind(raw_conn);
    let source_ip = match conn_kind {
        ConnKind::Client => raw_conn.metadata.source_ip.trim().to_string(),
        ConnKind::Tunnel => String::new(),
    };
    let source_port = raw_conn
        .metadata
        .source_port
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    let dst_port = raw_conn
        .metadata
        .destination_port
        .trim()
        .parse::<u16>()
        .unwrap_or(0);

    let explicit_host = normalize_host(&raw_conn.metadata.host);
    let sniffed_host = normalize_host(&raw_conn.metadata.sniff_host);
    let (host, host_from_ip_fallback) = if !explicit_host.is_empty() {
        (explicit_host, false)
    } else if !sniffed_host.is_empty() {
        (sniffed_host, false)
    } else {
        let fallback_dst = normalize_host(&raw_conn.metadata.destination_ip);
        if !fallback_dst.is_empty() {
            (fallback_dst, true)
        } else {
            let remote_dst = normalize_host(&raw_conn.metadata.remote_destination);
            if !remote_dst.is_empty() {
                (remote_dst, true)
            } else {
                ("unknown".to_string(), true)
            }
        }
    };

    let dst_ip = if !raw_conn.metadata.destination_ip.trim().is_empty() {
        raw_conn.metadata.destination_ip.trim().to_string()
    } else {
        raw_conn.metadata.remote_destination.trim().to_string()
    };

    let network = {
        let raw_net = raw_conn.metadata.network.trim();
        if raw_net.is_empty() {
            "tcp".to_string()
        } else {
            raw_net.to_ascii_lowercase()
        }
    };

    // Mihomo chains 顺序：[最末级实际出站节点, ..., 顶层命中策略组]
    let node_name = raw_conn
        .chains
        .first()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .unwrap_or("DIRECT")
        .to_string();
    let group_name = raw_conn
        .chains
        .last()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .unwrap_or(&node_name)
        .to_string();

    let hint_provider = raw_conn.provider_chains.first().map(String::as_str);
    let provider_name = provider_map.resolve_provider(&node_name, hint_provider);

    let started_at = DateTime::parse_from_rfc3339(raw_conn.start.trim())
        .map(|dt| dt.timestamp())
        .unwrap_or(fallback_ts);

    let process_name = {
        let proc_trimmed = raw_conn.metadata.process.trim();
        if proc_trimmed.is_empty() {
            None
        } else {
            Some(proc_trimmed.to_string())
        }
    };
    let process_path = {
        let path_trimmed = raw_conn.metadata.process_path.trim();
        if path_trimmed.is_empty() {
            None
        } else {
            Some(path_trimmed.to_string())
        }
    };

    ExtractedConnFields {
        conn_kind,
        source_ip,
        source_port,
        host,
        host_from_ip_fallback,
        dst_ip,
        dst_port,
        network,
        rule: raw_conn.rule.trim().to_string(),
        rule_payload: raw_conn.rule_payload.trim().to_string(),
        group_name,
        node_name,
        provider_name,
        chains: raw_conn
            .chains
            .iter()
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect(),
        started_at,
        process_name,
        process_path,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Instant;

    use super::{classify_conn_kind, process_snapshot};
    use crate::collector::{CollectorRuntimeState, ConnKind, ShortConnDedupTracker};
    use crate::mihomo::provider_map::ProviderMapCache;
    use crate::mihomo::types::{
        MihomoConnMetadata, MihomoConnection, MihomoConnectionsSnapshot,
    };

    fn build_sample_conn(
        id: &str,
        conn_type: &str,
        source_ip: &str,
        host: &str,
        dst_ip: &str,
        chains: Vec<&str>,
        provider_chains: Vec<&str>,
        upload: u64,
        download: u64,
        start: &str,
    ) -> MihomoConnection {
        MihomoConnection {
            id: id.to_string(),
            metadata: MihomoConnMetadata {
                network: "tcp".to_string(),
                conn_type: conn_type.to_string(),
                source_ip: source_ip.to_string(),
                destination_ip: dst_ip.to_string(),
                source_port: "52001".to_string(),
                destination_port: "443".to_string(),
                host: host.to_string(),
                sniff_host: String::new(),
                remote_destination: String::new(),
                process: String::new(),
                process_path: String::new(),
            },
            upload,
            download,
            start: start.to_string(),
            chains: chains.into_iter().map(str::to_string).collect(),
            provider_chains: provider_chains.into_iter().map(str::to_string).collect(),
            rule: "Domain".to_string(),
            rule_payload: host.to_string(),
        }
    }

    #[test]
    fn chain_proxy_dedup_separates_client_and_tunnel() {
        let client_conn = build_sample_conn(
            "c-1",
            "Tun",
            "192.168.1.150",
            "daily-cloudcode-pa.googleapis.com",
            "",
            vec!["Webshare-USA", "Antigravity"],
            vec!["", ""],
            1000,
            2000,
            "2026-12-30T00:00:10Z",
        );
        let tunnel_conn = build_sample_conn(
            "t-1",
            "Inner",
            "",
            "",
            "8.8.8.8",
            vec!["🇭🇰 香港 04", "HongKong", "Jump"],
            vec!["mesl", "", ""],
            1080,
            2120,
            "2026-12-30T00:00:10Z",
        );

        assert_eq!(classify_conn_kind(&client_conn), ConnKind::Client);
        assert_eq!(classify_conn_kind(&tunnel_conn), ConnKind::Tunnel);

        let now_ts = 1_798_588_810i64;
        let now_inst = Instant::now();
        let mut active = HashMap::new();
        let provider_map = ProviderMapCache::new();
        let dedup = ShortConnDedupTracker::new();
        let runtime = CollectorRuntimeState::new();

        let batch1 = process_snapshot(
            MihomoConnectionsSnapshot {
                connections: Some(vec![client_conn, tunnel_conn]),
            },
            now_ts,
            now_inst,
            1.0,
            false,
            &mut active,
            &provider_map,
            &dedup,
            &runtime,
        );

        let client_up: u64 = batch1
            .hourly_deltas
            .iter()
            .filter(|item| item.key.conn_kind == ConnKind::Client)
            .map(|item| item.upload_bytes)
            .sum();
        let tunnel_up: u64 = batch1
            .hourly_deltas
            .iter()
            .filter(|item| item.key.conn_kind == ConnKind::Tunnel)
            .map(|item| item.upload_bytes)
            .sum();

        assert_eq!(client_up, 1000);
        assert_eq!(tunnel_up, 1080);
        // 隧道连接的目标服务器 IP 不得进入 domain_profiles
        assert_eq!(batch1.domain_touches.len(), 1);
        assert_eq!(
            batch1.domain_touches[0].host,
            "daily-cloudcode-pa.googleapis.com"
        );
    }
}

