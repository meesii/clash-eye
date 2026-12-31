use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_CLOSING, MIB_TCP_STATE_DELETE_TCB,
    MIB_TCP_STATE_LAST_ACK, MIB_TCP_STATE_LISTEN, MIB_TCP_STATE_TIME_WAIT, MIB_TCP6ROW_OWNER_PID,
    MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, MIB_UDPROW_OWNER_PID,
    MIB_UDPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use crate::process_inspector::ProcessInspector;
use crate::settings_store::AgentSettings;

const SCAN_INTERVAL: Duration = Duration::from_millis(150);
const REPORT_INTERVAL: Duration = Duration::from_secs(2);
const ACTIVE_REANNOUNCE_SECS: u64 = 30;
const MAX_BATCH_SIZE: usize = 1000;

#[derive(Debug, Clone, Serialize)]
struct AgentSocketsPayload {
    source_ip: String,
    items: Vec<AgentSocketReportItem>,
}

#[derive(Debug, Clone, Serialize)]
struct AgentSocketReportItem {
    source_port: u16,
    dst_ip: String,
    dst_port: u16,
    process_name: String,
    process_path: String,
    ts: i64,
}

#[derive(Debug, Deserialize)]
struct ServerApiEnvelope<T> {
    code: i32,
    msg: String,
    data: Option<T>,
}

#[derive(Debug, Deserialize)]
struct AgentSocketsResultData {
    matched: usize,
}

/// 采集线程向设置窗口底部状态栏暴露的极简运行状态。
#[derive(Debug, Clone, Default)]
pub struct CollectorTelemetry {
    pub total_matched_conns: u64,
    pub last_status_ok: bool,
    pub last_status_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SocketKey {
    is_udp: bool,
    source_port: u16,
    pid: u32,
}

struct TrackedSocket {
    last_reported_at: Instant,
    dst_ip: String,
    dst_port: u16,
    display_name: String,
    forensic_report: String,
}

/// 主动向 `clash-eye` 服务端发送一次带当前活跃套接字的连通性与认证校验请求，返回服务端确认命中的连接数。
pub fn verify_and_push_once(settings: &AgentSettings) -> Result<usize> {
    let base_url = settings.normalized_server_url();
    if base_url.is_empty() {
        bail!("请填写服务地址");
    }
    let token = settings.token.trim();
    if token.is_empty() {
        bail!("请填写访问密钥");
    }

    let source_ip = settings.resolve_effective_source_ip();
    let now_ts = Utc::now().timestamp();
    let mut inspector = ProcessInspector::new();
    let raw_rows = scan_active_ipv4_sockets();

    let mut report_items = Vec::with_capacity(raw_rows.len().min(MAX_BATCH_SIZE));
    for raw in raw_rows.into_iter().take(MAX_BATCH_SIZE) {
        if let Some(proc_info) = inspector.inspect_pid(raw.pid) {
            report_items.push(AgentSocketReportItem {
                source_port: raw.source_port,
                dst_ip: raw.dst_ip,
                dst_port: raw.dst_port,
                process_name: proc_info.display_name,
                process_path: proc_info.forensic_report,
                ts: now_ts,
            });
        }
    }

    let client = build_http_client()?;
    send_report_batch(&client, &base_url, token, &source_ip, report_items)
}

/// 启动后台高频套接字增量嗅探与 2 秒批量上报线程。
/// 当 `push_enabled_flag` 为 `false`（Windows 后台服务已接管上报）时自动休眠让出，零重复采集开销。
pub fn spawn_collector_worker(
    shared_settings: Arc<RwLock<AgentSettings>>,
    telemetry: Arc<RwLock<CollectorTelemetry>>,
    push_enabled_flag: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let client = match build_http_client() {
            Ok(cli) => cli,
            Err(err) => {
                if let Ok(mut guard) = telemetry.write() {
                    guard.last_status_ok = false;
                    guard.last_status_text = format!("HTTP 初始化失败: {err}");
                }
                return;
            }
        };

        let mut inspector = ProcessInspector::new();
        let mut tracked: HashMap<SocketKey, TrackedSocket> = HashMap::with_capacity(256);
        let mut pending_by_port: HashMap<u16, AgentSocketReportItem> = HashMap::with_capacity(128);
        let mut last_report_instant = Instant::now() - REPORT_INTERVAL;

        while !stop_flag.load(Ordering::Relaxed) {
            if !push_enabled_flag.load(Ordering::Relaxed) {
                tracked.clear();
                pending_by_port.clear();
                thread::sleep(Duration::from_millis(800));
                continue;
            }

            let now_instant = Instant::now();
            let now_ts = Utc::now().timestamp();
            let raw_rows = scan_active_ipv4_sockets();

            let mut current_keys = HashMap::with_capacity(raw_rows.len());
            for raw in raw_rows {
                let key = SocketKey {
                    is_udp: raw.is_udp,
                    source_port: raw.source_port,
                    pid: raw.pid,
                };
                current_keys.insert(key, raw);
            }

            tracked.retain(|key, _| current_keys.contains_key(key));

            for (key, raw) in current_keys {
                if let Some(existing) = tracked.get_mut(&key) {
                    if !raw.dst_ip.is_empty() && raw.dst_ip != "0.0.0.0" {
                        existing.dst_ip = raw.dst_ip;
                        existing.dst_port = raw.dst_port;
                    }
                    if now_instant.saturating_duration_since(existing.last_reported_at)
                        >= Duration::from_secs(ACTIVE_REANNOUNCE_SECS)
                    {
                        existing.last_reported_at = now_instant;
                        pending_by_port.insert(
                            key.source_port,
                            AgentSocketReportItem {
                                source_port: key.source_port,
                                dst_ip: existing.dst_ip.clone(),
                                dst_port: existing.dst_port,
                                process_name: existing.display_name.clone(),
                                process_path: existing.forensic_report.clone(),
                                ts: now_ts,
                            },
                        );
                    }
                    continue;
                }

                let Some(proc_info) = inspector.inspect_pid(raw.pid) else {
                    continue;
                };

                pending_by_port.insert(
                    raw.source_port,
                    AgentSocketReportItem {
                        source_port: raw.source_port,
                        dst_ip: raw.dst_ip.clone(),
                        dst_port: raw.dst_port,
                        process_name: proc_info.display_name.clone(),
                        process_path: proc_info.forensic_report.clone(),
                        ts: now_ts,
                    },
                );
                tracked.insert(
                    key,
                    TrackedSocket {
                        last_reported_at: now_instant,
                        dst_ip: raw.dst_ip,
                        dst_port: raw.dst_port,
                        display_name: proc_info.display_name,
                        forensic_report: proc_info.forensic_report,
                    },
                );
            }

            if now_instant.saturating_duration_since(last_report_instant) >= REPORT_INTERVAL {
                last_report_instant = now_instant;
                if !pending_by_port.is_empty() {
                    let settings_snap = shared_settings
                        .read()
                        .map(|guard| guard.clone())
                        .unwrap_or_default();
                    let base_url = settings_snap.normalized_server_url();
                    let token = settings_snap.token.trim().to_string();

                    if !base_url.is_empty() && !token.is_empty() {
                        let source_ip = settings_snap.resolve_effective_source_ip();
                        let mut batch: Vec<AgentSocketReportItem> =
                            pending_by_port.drain().map(|(_, item)| item).collect();
                        if batch.len() > MAX_BATCH_SIZE {
                            batch.truncate(MAX_BATCH_SIZE);
                        }

                        match send_report_batch(&client, &base_url, &token, &source_ip, batch) {
                            Ok(matched) => {
                                if let Ok(mut guard) = telemetry.write() {
                                    guard.total_matched_conns =
                                        guard.total_matched_conns.saturating_add(matched as u64);
                                    guard.last_status_ok = true;
                                    guard.last_status_text = format!(
                                        "已连接 · 累计关联 {} 条",
                                        guard.total_matched_conns
                                    );
                                }
                            }
                            Err(err) => {
                                if let Ok(mut guard) = telemetry.write() {
                                    guard.last_status_ok = false;
                                    guard.last_status_text = format!("上报失败: {err}");
                                }
                            }
                        }
                    } else {
                        pending_by_port.clear();
                    }
                }
            }

            thread::sleep(SCAN_INTERVAL);
        }
    })
}

fn build_http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(4))
        .connect_timeout(Duration::from_secs(2))
        .no_proxy()
        .build()
        .context("构建无代理内网 HTTP 客户端失败")
}

fn send_report_batch(
    client: &Client,
    base_url: &str,
    token: &str,
    source_ip: &str,
    items: Vec<AgentSocketReportItem>,
) -> Result<usize> {
    let endpoint = format!("{base_url}/api/v1/agent/sockets");
    let payload = AgentSocketsPayload {
        source_ip: source_ip.to_string(),
        items,
    };

    let response = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {token}"))
        .json(&payload)
        .send()
        .with_context(|| format!("无法连接 {endpoint}"))?;

    let status = response.status();
    let parsed: ServerApiEnvelope<AgentSocketsResultData> = response
        .json()
        .with_context(|| format!("服务端响应格式异常 (HTTP {status})"))?;

    if !status.is_success() || parsed.code != 0 {
        bail!("{}", parsed.msg);
    }

    Ok(parsed.data.map(|d| d.matched).unwrap_or(0))
}

#[derive(Debug, Clone)]
struct RawSocketRow {
    is_udp: bool,
    source_port: u16,
    dst_ip: String,
    dst_port: u16,
    pid: u32,
}

/// 调用 `iphlpapi.dll` 内核表接口快速枚举当前整机所有活跃出站 TCP（含 IPv6 双栈映射 IPv4）与 UDP 套接字。
fn scan_active_ipv4_sockets() -> Vec<RawSocketRow> {
    let mut results = Vec::with_capacity(256);
    collect_tcp_v4_rows(&mut results);
    collect_tcp_v6_mapped_v4_rows(&mut results);
    collect_udp_v4_rows(&mut results);
    results
}

fn collect_tcp_v4_rows(out: &mut Vec<RawSocketRow>) {
    let mut size = 0u32;
    let first_rc = unsafe {
        GetExtendedTcpTable(
            null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if first_rc != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return;
    }

    let mut buffer = vec![0u8; (size as usize) + 256];
    let mut actual_size = buffer.len() as u32;
    let rc = unsafe {
        GetExtendedTcpTable(
            buffer.as_mut_ptr() as *mut _,
            &mut actual_size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if rc != NO_ERROR {
        return;
    }

    let table = unsafe { &*(buffer.as_ptr() as *const MIB_TCPTABLE_OWNER_PID) };
    let count = table.dwNumEntries as usize;
    let rows_ptr = table.table.as_ptr();
    let max_possible = (buffer.len().saturating_sub(4)) / std::mem::size_of::<MIB_TCPROW_OWNER_PID>();
    let safe_count = count.min(max_possible);
    let rows = unsafe { std::slice::from_raw_parts(rows_ptr, safe_count) };

    let mut listen_ports = HashSet::with_capacity(32);
    for row in rows {
        if row.dwState == MIB_TCP_STATE_LISTEN as u32 {
            let lport = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
            if lport > 0 {
                listen_ports.insert(lport);
            }
        }
    }

    for row in rows {
        if row.dwOwningPid == 0 {
            continue;
        }
        let state = row.dwState;
        if state == MIB_TCP_STATE_LISTEN as u32
            || state == MIB_TCP_STATE_TIME_WAIT as u32
            || state == MIB_TCP_STATE_CLOSING as u32
            || state == MIB_TCP_STATE_LAST_ACK as u32
            || state == MIB_TCP_STATE_DELETE_TCB as u32
        {
            continue;
        }

        let source_port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
        let dst_port = u16::from_be((row.dwRemotePort & 0xFFFF) as u16);
        if source_port == 0 || dst_port == 0 || listen_ports.contains(&source_port) {
            continue;
        }

        let local_ip = Ipv4Addr::from(u32::from_be(row.dwLocalAddr));
        let remote_ip = Ipv4Addr::from(u32::from_be(row.dwRemoteAddr));
        if local_ip.is_loopback() || remote_ip.is_loopback() || remote_ip.is_unspecified() {
            continue;
        }

        out.push(RawSocketRow {
            is_udp: false,
            source_port,
            dst_ip: remote_ip.to_string(),
            dst_port,
            pid: row.dwOwningPid,
        });
    }
}

fn collect_tcp_v6_mapped_v4_rows(out: &mut Vec<RawSocketRow>) {
    let mut size = 0u32;
    let first_rc = unsafe {
        GetExtendedTcpTable(
            null_mut(),
            &mut size,
            0,
            AF_INET6 as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if first_rc != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return;
    }

    let mut buffer = vec![0u8; (size as usize) + 256];
    let mut actual_size = buffer.len() as u32;
    let rc = unsafe {
        GetExtendedTcpTable(
            buffer.as_mut_ptr() as *mut _,
            &mut actual_size,
            0,
            AF_INET6 as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if rc != NO_ERROR {
        return;
    }

    let table = unsafe { &*(buffer.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID) };
    let count = table.dwNumEntries as usize;
    let rows_ptr = table.table.as_ptr();
    let max_possible =
        (buffer.len().saturating_sub(4)) / std::mem::size_of::<MIB_TCP6ROW_OWNER_PID>();
    let safe_count = count.min(max_possible);
    let rows = unsafe { std::slice::from_raw_parts(rows_ptr, safe_count) };

    let mut listen_ports = HashSet::with_capacity(32);
    for row in rows {
        if row.dwState == MIB_TCP_STATE_LISTEN as u32 {
            let lport = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
            if lport > 0 {
                listen_ports.insert(lport);
            }
        }
    }

    for row in rows {
        if row.dwOwningPid == 0 {
            continue;
        }
        let state = row.dwState;
        if state == MIB_TCP_STATE_LISTEN as u32
            || state == MIB_TCP_STATE_TIME_WAIT as u32
            || state == MIB_TCP_STATE_CLOSING as u32
            || state == MIB_TCP_STATE_LAST_ACK as u32
            || state == MIB_TCP_STATE_DELETE_TCB as u32
        {
            continue;
        }

        let source_port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
        let dst_port = u16::from_be((row.dwRemotePort & 0xFFFF) as u16);
        if source_port == 0 || dst_port == 0 || listen_ports.contains(&source_port) {
            continue;
        }

        let Some(remote_v4) = extract_v4_mapped(&row.ucRemoteAddr) else {
            continue;
        };
        if remote_v4.is_loopback() || remote_v4.is_unspecified() {
            continue;
        }
        if let Some(local_v4) = extract_v4_mapped(&row.ucLocalAddr)
            && local_v4.is_loopback()
        {
            continue;
        }

        out.push(RawSocketRow {
            is_udp: false,
            source_port,
            dst_ip: remote_v4.to_string(),
            dst_port,
            pid: row.dwOwningPid,
        });
    }
}

fn extract_v4_mapped(bytes: &[u8; 16]) -> Option<Ipv4Addr> {
    if bytes[..10] == [0; 10] && bytes[10] == 0xFF && bytes[11] == 0xFF {
        Some(Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]))
    } else {
        None
    }
}

fn collect_udp_v4_rows(out: &mut Vec<RawSocketRow>) {
    let mut size = 0u32;
    let first_rc = unsafe {
        GetExtendedUdpTable(
            null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    if first_rc != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return;
    }

    let mut buffer = vec![0u8; (size as usize) + 256];
    let mut actual_size = buffer.len() as u32;
    let rc = unsafe {
        GetExtendedUdpTable(
            buffer.as_mut_ptr() as *mut _,
            &mut actual_size,
            0,
            AF_INET as u32,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    if rc != NO_ERROR {
        return;
    }

    let table = unsafe { &*(buffer.as_ptr() as *const MIB_UDPTABLE_OWNER_PID) };
    let count = table.dwNumEntries as usize;
    let rows_ptr = table.table.as_ptr();
    let max_possible = (buffer.len().saturating_sub(4)) / std::mem::size_of::<MIB_UDPROW_OWNER_PID>();
    let safe_count = count.min(max_possible);
    let rows = unsafe { std::slice::from_raw_parts(rows_ptr, safe_count) };

    for row in rows {
        if row.dwOwningPid == 0 {
            continue;
        }
        let local_ip = Ipv4Addr::from(u32::from_be(row.dwLocalAddr));
        if local_ip.is_loopback() || local_ip.is_multicast() {
            continue;
        }
        let source_port = u16::from_be((row.dwLocalPort & 0xFFFF) as u16);
        if source_port == 0 {
            continue;
        }

        out.push(RawSocketRow {
            is_udp: true,
            source_port,
            dst_ip: String::new(),
            dst_port: 0,
            pid: row.dwOwningPid,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_sockets_and_inspect_real_processes() {
        let rows = scan_active_ipv4_sockets();
        assert!(!rows.is_empty(), "本机应至少存在一条活跃出站套接字");
        let mut inspector = ProcessInspector::new();
        let resolved = rows
            .iter()
            .take(15)
            .filter_map(|row| inspector.inspect_pid(row.pid))
            .count();
        assert!(resolved > 0, "应至少解析出一个真实进程");
    }
}
