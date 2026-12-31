pub mod conn_stream;
pub mod log_stream;
pub mod writer;

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::Serialize;

pub const BACKOFF_STEPS_SECS: [u64; 4] = [1, 2, 5, 15];
const RECENT_CONN_TTL: Duration = Duration::from_secs(6);
const AGENT_HINT_TTL_SECS: i64 = 300;
const MAX_AGENT_HINTS: usize = 10_000;

#[derive(Debug, Clone)]
pub struct AgentSocketHint {
    pub source_port: u16,
    pub process_name: String,
    pub process_path: Option<String>,
    pub ts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnKind {
    Client,
    Tunnel,
}

impl ConnKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Tunnel => "tunnel",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureSource {
    WsConn,
    WsLogShort,
}

impl CaptureSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WsConn => "ws_conn",
            Self::WsLogShort => "ws_log_short",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConnTupleKey {
    pub network: String,
    pub source_ip: String,
    pub source_port: u16,
    pub dst_port: u16,
}

/// 跨 `/connections` 与 `/logs` 双流的最近活跃四元组追踪器，消除双流异步到达时序竞争。
#[derive(Debug, Default, Clone)]
pub struct ShortConnDedupTracker {
    seen: Arc<Mutex<HashMap<ConnTupleKey, Instant>>>,
}

impl ShortConnDedupTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_seen_batch(&self, keys: &[ConnTupleKey], now: Instant) {
        let Ok(mut guard) = self.seen.lock() else {
            return;
        };
        for key in keys {
            guard.insert(key.clone(), now);
        }
        guard.retain(|_, last_seen| now.saturating_duration_since(*last_seen) <= RECENT_CONN_TTL);
    }

    pub fn was_seen(&self, key: &ConnTupleKey, now: Instant) -> bool {
        let Ok(guard) = self.seen.lock() else {
            return false;
        };
        guard
            .get(key)
            .is_some_and(|seen_at| now.saturating_duration_since(*seen_at) <= RECENT_CONN_TTL)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveConnectionItem {
    pub conn_id: String,
    pub conn_kind: ConnKind,
    pub source_ip: String,
    pub source_port: u16,
    pub host: String,
    pub dst_ip: String,
    pub dst_port: u16,
    pub network: String,
    pub rule: String,
    pub rule_payload: String,
    pub group_name: String,
    pub node_name: String,
    pub provider_name: String,
    pub chains: Vec<String>,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub started_at: i64,
    pub process_name: Option<String>,
    pub process_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CollectorSnapshot {
    pub conn_ws_online: bool,
    pub log_ws_online: bool,
    pub last_snapshot_at: i64,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub tunnel_upload_speed_bps: u64,
    pub tunnel_download_speed_bps: u64,
    pub active_client_count: usize,
    pub active_tunnel_count: usize,
    pub active_connections: Vec<LiveConnectionItem>,
}

#[derive(Debug, Clone, Default)]
pub struct CollectorRuntimeState {
    inner: Arc<RwLock<CollectorSnapshot>>,
    agent_hints: Arc<Mutex<HashMap<(String, u16), AgentSocketHint>>>,
}

impl CollectorRuntimeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update_connections_snapshot(
        &self,
        snapshot_at: i64,
        upload_speed_bps: u64,
        download_speed_bps: u64,
        tunnel_upload_speed_bps: u64,
        tunnel_download_speed_bps: u64,
        active_connections: Vec<LiveConnectionItem>,
    ) {
        let Ok(mut guard) = self.inner.write() else {
            return;
        };
        let mut client_count = 0usize;
        let mut tunnel_count = 0usize;
        for item in &active_connections {
            match item.conn_kind {
                ConnKind::Client => client_count += 1,
                ConnKind::Tunnel => tunnel_count += 1,
            }
        }
        guard.conn_ws_online = true;
        guard.last_snapshot_at = snapshot_at;
        guard.upload_speed_bps = upload_speed_bps;
        guard.download_speed_bps = download_speed_bps;
        guard.tunnel_upload_speed_bps = tunnel_upload_speed_bps;
        guard.tunnel_download_speed_bps = tunnel_download_speed_bps;
        guard.active_client_count = client_count;
        guard.active_tunnel_count = tunnel_count;
        guard.active_connections = active_connections;
    }

    pub fn set_conn_ws_online(&self, online: bool) {
        let Ok(mut guard) = self.inner.write() else {
            return;
        };
        guard.conn_ws_online = online;
        if !online {
            guard.upload_speed_bps = 0;
            guard.download_speed_bps = 0;
            guard.tunnel_upload_speed_bps = 0;
            guard.tunnel_download_speed_bps = 0;
            guard.active_client_count = 0;
            guard.active_tunnel_count = 0;
            guard.active_connections.clear();
        }
    }

    pub fn set_log_ws_online(&self, online: bool) {
        if let Ok(mut guard) = self.inner.write() {
            guard.log_ws_online = online;
        }
    }

    pub fn read_snapshot(&self) -> CollectorSnapshot {
        let mut snap = self
            .inner
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        if let Ok(hint_guard) = self.agent_hints.lock()
            && !hint_guard.is_empty()
        {
            for conn in &mut snap.active_connections {
                if conn.conn_kind == ConnKind::Client
                    && conn.process_name.is_none()
                    && let Some(hint) =
                        hint_guard.get(&(conn.source_ip.clone(), conn.source_port))
                    && hint.ts >= conn.started_at.saturating_sub(15)
                {
                    conn.process_name = Some(hint.process_name.clone());
                    conn.process_path = hint.process_path.clone();
                }
            }
        }
        snap
    }

    /// 断开活跃连接后立即从内存实时视图中剔除已关闭的 `conn_id`，避免前端等待下一秒快照。
    pub fn remove_closed_connections(&self, closed_ids: &[String]) {
        if closed_ids.is_empty() {
            return;
        }
        let Ok(mut guard) = self.inner.write() else {
            return;
        };
        guard
            .active_connections
            .retain(|item| !closed_ids.iter().any(|closed| closed == &item.conn_id));
        let mut client_count = 0usize;
        let mut tunnel_count = 0usize;
        for item in &guard.active_connections {
            match item.conn_kind {
                ConnKind::Client => client_count += 1,
                ConnKind::Tunnel => tunnel_count += 1,
            }
        }
        guard.active_client_count = client_count;
        guard.active_tunnel_count = tunnel_count;
    }

    /// 记录 Windows Agent 上报的本地端口进程映射，立即同步至当前活跃连接视图并返回命中的活跃连接条数。
    pub fn apply_agent_socket_hints(
        &self,
        source_ip: &str,
        hints: &[AgentSocketHint],
        now_ts: i64,
    ) -> usize {
        if hints.is_empty() {
            return 0;
        }

        let mut latest_by_port: HashMap<u16, &AgentSocketHint> =
            HashMap::with_capacity(hints.len());
        if let Ok(mut hint_guard) = self.agent_hints.lock() {
            hint_guard.retain(|_, item| now_ts.saturating_sub(item.ts) <= AGENT_HINT_TTL_SECS);
            for hint in hints {
                latest_by_port.insert(hint.source_port, hint);
                if hint_guard.len() < MAX_AGENT_HINTS
                    || hint_guard.contains_key(&(source_ip.to_string(), hint.source_port))
                {
                    hint_guard.insert((source_ip.to_string(), hint.source_port), hint.clone());
                }
            }
        }

        let Ok(mut snap_guard) = self.inner.write() else {
            return 0;
        };
        let mut matched = 0usize;
        for conn in &mut snap_guard.active_connections {
            if conn.conn_kind == ConnKind::Client
                && conn.source_ip == source_ip
                && let Some(hint) = latest_by_port.get(&conn.source_port)
                && hint.ts >= conn.started_at.saturating_sub(15)
            {
                conn.process_name = Some(hint.process_name.clone());
                conn.process_path = hint.process_path.clone();
                matched += 1;
            }
        }
        matched
    }

    /// 按 `(source_ip, source_port)` 查询活跃或刚关闭连接的进程名与取证详情（兼容长连接与 `±15s` 时钟偏差）。
    pub fn lookup_agent_process_hint(
        &self,
        source_ip: &str,
        source_port: u16,
        started_at: i64,
    ) -> Option<(String, Option<String>)> {
        if source_ip.is_empty() || source_port == 0 {
            return None;
        }
        let guard = self.agent_hints.lock().ok()?;
        let hint = guard.get(&(source_ip.to_string(), source_port))?;
        if hint.ts >= started_at.saturating_sub(15) {
            Some((hint.process_name.clone(), hint.process_path.clone()))
        } else {
            None
        }
    }
}

/// 规范化域名或目标地址：转小写、去除首尾空白、剥离端口与末尾根域点号。
pub fn normalize_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let without_port = if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((ipv6_body, _)) = rest.split_once(']') {
            ipv6_body
        } else {
            trimmed
        }
    } else if trimmed.parse::<IpAddr>().is_ok() {
        trimmed
    } else if let Some((host_part, port_part)) = trimmed.rsplit_once(':') {
        if !host_part.contains(':') && port_part.chars().all(|ch| ch.is_ascii_digit()) {
            host_part
        } else {
            trimmed
        }
    } else {
        trimmed
    };

    without_port
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

pub fn is_loopback_or_unspecified_ip(raw_ip: &str) -> bool {
    let trimmed = raw_ip.trim();
    trimmed.is_empty()
        || trimmed == "0.0.0.0"
        || trimmed == "::"
        || trimmed == "127.0.0.1"
        || trimmed == "::1"
}
