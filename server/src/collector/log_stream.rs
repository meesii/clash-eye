use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::Utc;
use futures_util::StreamExt;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::collector::writer::{
    ClosedConnRecord, CollectorBatch, DomainTouch, HourlyDelta, HourlyKey, WriterCommand,
};
use crate::collector::{
    BACKOFF_STEPS_SECS, CaptureSource, CollectorRuntimeState, ConnKind, ConnTupleKey,
    ShortConnDedupTracker, is_loopback_or_unspecified_ip, normalize_host,
};
use crate::mihomo::client::MihomoClient;
use crate::mihomo::provider_map::ProviderMapCache;
use crate::mihomo::types::MihomoLogMessage;

const SHORT_CONFIRM_DELAY: Duration = Duration::from_secs(2);
const SWEEP_INTERVAL: Duration = Duration::from_millis(500);
const MAX_PENDING_WINDOW_SIZE: usize = 20_000;

static SHORT_ID_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedConnLog {
    pub network: String,
    pub source_ip: String,
    pub source_port: u16,
    pub host: String,
    pub dst_ip: String,
    pub dst_port: u16,
    pub rule: String,
    pub rule_payload: String,
    pub group_name: String,
    pub node_name: String,
}

#[derive(Debug, Clone)]
struct PendingShortConn {
    parsed: ParsedConnLog,
    seen_instant: Instant,
    seen_ts: i64,
}

/// 启动 `ws://.../logs?level=info` 短连接补漏协程，通过滑动去重窗口捕获 `<1s` 瞬时连接。
pub fn spawn_logs_collector(
    client: MihomoClient,
    provider_map: ProviderMapCache,
    dedup_tracker: ShortConnDedupTracker,
    runtime_state: CollectorRuntimeState,
    writer_tx: mpsc::Sender<WriterCommand>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut pending_window: HashMap<ConnTupleKey, PendingShortConn> = HashMap::new();
        let mut backoff_idx = 0usize;

        loop {
            if *shutdown_rx.borrow() {
                break;
            }

            let ws_url = match client.build_logs_ws_url() {
                Ok(url) => url,
                Err(err) => {
                    tracing::error!(error = %err, "构造 /logs WS 地址失败");
                    break;
                }
            };

            match connect_async(&ws_url).await {
                Ok((mut ws_stream, _)) => {
                    tracing::info!("已连接 Mihomo /logs WebSocket 短连接补漏流");
                    runtime_state.set_log_ws_online(true);
                    backoff_idx = 0;
                    let mut sweep_ticker = tokio::time::interval(SWEEP_INTERVAL);

                    loop {
                        tokio::select! {
                            maybe_msg = ws_stream.next() => {
                                match maybe_msg {
                                    Some(Ok(Message::Text(text))) => {
                                        ingest_log_json(&text, &mut pending_window);
                                    }
                                    Some(Ok(Message::Binary(bin))) => {
                                        if let Ok(text) = std::str::from_utf8(&bin) {
                                            ingest_log_json(text, &mut pending_window);
                                        }
                                    }
                                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                                    Some(Ok(Message::Close(_))) | None => {
                                        tracing::warn!("Mihomo /logs WebSocket 已断开，准备重连");
                                        break;
                                    }
                                    Some(Err(err)) => {
                                        tracing::warn!(error = %err, "读取 Mihomo /logs WebSocket 失败");
                                        break;
                                    }
                                }
                            }
                            _ = sweep_ticker.tick() => {
                                let batch = sweep_short_connections(
                                    &mut pending_window,
                                    &dedup_tracker,
                                    &provider_map,
                                );
                                if !batch.is_empty()
                                    && writer_tx.send(WriterCommand::ApplyBatch(batch)).await.is_err()
                                {
                                    return;
                                }
                            }
                            _ = shutdown_rx.changed() => {
                                if *shutdown_rx.borrow() {
                                    runtime_state.set_log_ws_online(false);
                                    return;
                                }
                            }
                        }
                    }

                    runtime_state.set_log_ws_online(false);
                }
                Err(err) => {
                    runtime_state.set_log_ws_online(false);
                    tracing::warn!(error = %err, "连接 Mihomo /logs WebSocket 失败");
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

fn ingest_log_json(raw_json: &str, pending_window: &mut HashMap<ConnTupleKey, PendingShortConn>) {
    let Ok(log_msg) = serde_json::from_str::<MihomoLogMessage>(raw_json) else {
        return;
    };
    let Some(parsed) = parse_mihomo_conn_log(&log_msg.payload) else {
        return;
    };

    if pending_window.len() >= MAX_PENDING_WINDOW_SIZE {
        let now = Instant::now();
        pending_window.retain(|_, item| {
            now.saturating_duration_since(item.seen_instant) <= Duration::from_secs(3)
        });
        if pending_window.len() >= MAX_PENDING_WINDOW_SIZE {
            return;
        }
    }

    let key = ConnTupleKey {
        network: parsed.network.clone(),
        source_ip: parsed.source_ip.clone(),
        source_port: parsed.source_port,
        dst_port: parsed.dst_port,
    };
    pending_window
        .entry(key)
        .or_insert_with(|| PendingShortConn {
            parsed,
            seen_instant: Instant::now(),
            seen_ts: Utc::now().timestamp(),
        });
}

fn sweep_short_connections(
    pending_window: &mut HashMap<ConnTupleKey, PendingShortConn>,
    dedup_tracker: &ShortConnDedupTracker,
    provider_map: &ProviderMapCache,
) -> CollectorBatch {
    let mut batch = CollectorBatch::default();
    if pending_window.is_empty() {
        return batch;
    }

    let now_instant = Instant::now();

    pending_window.retain(|key, item| {
        if dedup_tracker.was_seen(key, now_instant) {
            return false;
        }
        if now_instant.saturating_duration_since(item.seen_instant) < SHORT_CONFIRM_DELAY {
            return true;
        }

        let hour_ts = item.seen_ts - item.seen_ts.rem_euclid(3600);
        let provider_name = provider_map.resolve_provider(&item.parsed.node_name, None);
        let seq = SHORT_ID_SEQ.fetch_add(1, Ordering::Relaxed);
        let generated_id = format!("short-{}-{seq}", item.seen_ts);

        batch.hourly_deltas.push(HourlyDelta {
            key: HourlyKey {
                hour_ts,
                conn_kind: ConnKind::Client,
                source_ip: item.parsed.source_ip.clone(),
                host: item.parsed.host.clone(),
                provider_name: provider_name.clone(),
                node_name: item.parsed.node_name.clone(),
            },
            req_count: 1,
            upload_bytes: 0,
            download_bytes: 0,
        });

        batch.closed_logs.push(ClosedConnRecord {
            conn_id: generated_id,
            conn_kind: ConnKind::Client,
            capture_source: CaptureSource::WsLogShort,
            source_ip: item.parsed.source_ip.clone(),
            source_port: item.parsed.source_port,
            host: item.parsed.host.clone(),
            dst_ip: item.parsed.dst_ip.clone(),
            dst_port: item.parsed.dst_port,
            network: item.parsed.network.clone(),
            rule: item.parsed.rule.clone(),
            rule_payload: item.parsed.rule_payload.clone(),
            group_name: item.parsed.group_name.clone(),
            node_name: item.parsed.node_name.clone(),
            provider_name,
            upload_bytes: 0,
            download_bytes: 0,
            started_at: item.seen_ts,
            closed_at: item.seen_ts,
            process_name: None,
            process_path: None,
        });

        batch.domain_touches.push(DomainTouch {
            host: item.parsed.host.clone(),
            source_ip: item.parsed.source_ip.clone(),
            dst_ip: item.parsed.dst_ip.clone(),
            seen_at: item.seen_ts,
            had_upload: false,
        });

        false
    });

    batch
}

/// 解析 Mihomo 标准建连日志行（兼容节点名内部自带 `[0.2]` 等方括号标签的场景）。
///
/// 示例：`[TCP] 192.168.1.150:51863 --> host:443 match Domain(x) using PROXY[🐰 日用 专线 香港[0.2]]`
pub fn parse_mihomo_conn_log(payload: &str) -> Option<ParsedConnLog> {
    let trimmed = payload.trim();
    let (network, rest) = if let Some(after_tcp) = trimmed.strip_prefix("[TCP] ") {
        ("tcp", after_tcp)
    } else if let Some(after_udp) = trimmed.strip_prefix("[UDP] ") {
        ("udp", after_udp)
    } else {
        return None;
    };

    let (src_part, rhs) = rest.split_once(" --> ")?;
    let src_clean = strip_trailing_paren(src_part.trim());
    let (source_ip, source_port) = parse_host_port(src_clean)?;
    if source_port == 0 || is_loopback_or_unspecified_ip(&source_ip) {
        return None;
    }

    let (target_and_match, using_part) = rhs.rsplit_once(" using ")?;
    let (group_name, node_name) = parse_using_chain(using_part.trim());
    if group_name.eq_ignore_ascii_case("Jump") {
        return None;
    }

    let (dst_part, rule, rule_payload) =
        if let Some((dst_raw, match_raw)) = target_and_match.split_once(" match ") {
            let (parsed_rule, parsed_payload) = parse_match_clause(match_raw.trim());
            (dst_raw.trim(), parsed_rule, parsed_payload)
        } else {
            (target_and_match.trim(), String::new(), String::new())
        };

    let (raw_target, dst_port) = parse_host_port(dst_part)?;
    let host = normalize_host(&raw_target);
    if host.is_empty() {
        return None;
    }

    let dst_ip = if host.parse::<IpAddr>().is_ok() {
        host.clone()
    } else {
        String::new()
    };

    Some(ParsedConnLog {
        network: network.to_string(),
        source_ip,
        source_port,
        host,
        dst_ip,
        dst_port,
        rule,
        rule_payload,
        group_name,
        node_name,
    })
}

fn strip_trailing_paren(input: &str) -> &str {
    if input.ends_with(')')
        && let Some(open_idx) = input.rfind('(')
    {
        return input[..open_idx].trim();
    }
    input
}

fn parse_host_port(input: &str) -> Option<(String, u16)> {
    let trimmed = input.trim();
    if let Some(after_open) = trimmed.strip_prefix('[') {
        let (ipv6_addr, port_part) = after_open.split_once("]:")?;
        let port = port_part.parse::<u16>().ok()?;
        return Some((ipv6_addr.to_string(), port));
    }
    let (host_part, port_part) = trimmed.rsplit_once(':')?;
    if host_part.is_empty() || host_part.contains(':') {
        return None;
    }
    let port = port_part.parse::<u16>().ok()?;
    Some((host_part.to_string(), port))
}

fn parse_match_clause(match_raw: &str) -> (String, String) {
    if match_raw.ends_with(')')
        && let Some(open_idx) = match_raw.find('(')
    {
        let rule = match_raw[..open_idx].trim().to_string();
        let payload = match_raw[open_idx + 1..match_raw.len() - 1]
            .trim()
            .to_string();
        return (rule, payload);
    }
    (match_raw.to_string(), String::new())
}

fn parse_using_chain(using_raw: &str) -> (String, String) {
    // 必须按第一个 `[` 与末尾 `]` 切分，保留节点名中自带的 `[0.2]` 等标签，不能用非贪婪 `]` 截断。
    if using_raw.ends_with(']')
        && let Some(first_bracket) = using_raw.find('[')
    {
        let group = using_raw[..first_bracket].trim();
        let node = using_raw[first_bracket + 1..using_raw.len() - 1].trim();
        if !group.is_empty() && !node.is_empty() {
            return (group.to_string(), node.to_string());
        }
    }
    let fallback = if using_raw.is_empty() {
        "DIRECT".to_string()
    } else {
        using_raw.to_string()
    };
    (fallback.clone(), fallback)
}

#[cfg(test)]
mod tests {
    use super::parse_mihomo_conn_log;

    #[test]
    fn parse_tcp_log_with_bracketed_node_tag() {
        let line = "[TCP] 192.168.1.150:51863 --> daily-cloudcode-pa.googleapis.com:443 match Domain(googleapis.com) using Antigravity[🐰 日用 专线 香港[0.2]]";
        let parsed = parse_mihomo_conn_log(line).expect("应成功解析带方括号倍率标签的节点日志");
        assert_eq!(parsed.network, "tcp");
        assert_eq!(parsed.source_ip, "192.168.1.150");
        assert_eq!(parsed.source_port, 51863);
        assert_eq!(parsed.host, "daily-cloudcode-pa.googleapis.com");
        assert_eq!(parsed.dst_ip, "");
        assert_eq!(parsed.dst_port, 443);
        assert_eq!(parsed.rule, "Domain");
        assert_eq!(parsed.rule_payload, "googleapis.com");
        assert_eq!(parsed.group_name, "Antigravity");
        assert_eq!(parsed.node_name, "🐰 日用 专线 香港[0.2]");
    }

    #[test]
    fn parse_udp_ip_and_direct_log() {
        let line = "[UDP] 192.168.1.150:60547 --> 74.125.247.130:3478 match Network(udp) using DIRECT";
        let parsed = parse_mihomo_conn_log(line).expect("应成功解析直连 UDP 日志");
        assert_eq!(parsed.network, "udp");
        assert_eq!(parsed.host, "74.125.247.130");
        assert_eq!(parsed.dst_ip, "74.125.247.130");
        assert_eq!(parsed.dst_port, 3478);
        assert_eq!(parsed.rule, "Network");
        assert_eq!(parsed.rule_payload, "udp");
        assert_eq!(parsed.group_name, "DIRECT");
        assert_eq!(parsed.node_name, "DIRECT");
    }

    #[test]
    fn ignore_internal_mihomo_and_jump_logs() {
        assert!(parse_mihomo_conn_log("[UDP] mihomo --> 119.29.29.29:53 using DIRECT").is_none());
        assert!(
            parse_mihomo_conn_log(
                "[TCP] 127.0.0.1:41234 --> 8.8.8.8:443 match Match using Jump[🇭🇰 香港 04]"
            )
            .is_none()
        );
    }
}

