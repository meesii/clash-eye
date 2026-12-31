pub mod admin;
pub mod billing;
pub mod devices;
pub mod domains;
pub mod overview;

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

use chrono::{Days, Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::collector::{CollectorSnapshot, ConnKind};
use crate::error::AppError;
use crate::geoip::{GeoInfo, GeoIpService};
use crate::storage::schema::{
    SETTING_ALERT_WARMUP_UNTIL_TS, SETTING_ALERT_WINDOW_HOURS, read_setting_i64,
};

pub use admin::{AlertListData, SettingsData, query_alerts, query_settings};
pub use billing::{
    NodeDetailListData, ProviderBillingData, query_node_details, query_provider_billing,
};
pub use devices::{DeviceDetailData, DeviceListData, query_device_detail, query_device_list};
pub use domains::{
    DomainDetailData, DomainListData, DomainListFilter, query_domain_detail, query_domain_list,
};
pub use overview::{OverviewData, query_overview};

const DEFAULT_WINDOW_HOURS: i64 = 168;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeRange {
    Hours1,
    Hours24,
    Days7,
    Days30,
    All,
}

impl TimeRange {
    pub fn parse_overview(raw: Option<&str>) -> Result<Self, AppError> {
        match raw.map(str::trim).filter(|val| !val.is_empty()) {
            None | Some("24h") => Ok(Self::Hours24),
            Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some(other) => Err(AppError::BadRequest(format!(
                "不支持的概览时间范围: {other}（允许 24h|7d|30d）"
            ))),
        }
    }

    pub fn parse_domains(raw: Option<&str>) -> Result<Self, AppError> {
        match raw.map(str::trim).filter(|val| !val.is_empty()) {
            Some("1h") => Ok(Self::Hours1),
            None | Some("24h") => Ok(Self::Hours24),
            Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some("all") => Ok(Self::All),
            Some(other) => Err(AppError::BadRequest(format!(
                "不支持的域名查询时间范围: {other}（允许 1h|24h|7d|30d|all）"
            ))),
        }
    }

    pub fn parse_detail(raw: Option<&str>) -> Result<Self, AppError> {
        match raw.map(str::trim).filter(|val| !val.is_empty()) {
            Some("1h") => Ok(Self::Hours1),
            Some("24h") => Ok(Self::Hours24),
            None | Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some("all") => Ok(Self::All),
            Some(other) => Err(AppError::BadRequest(format!(
                "不支持的详情时间范围: {other}（允许 24h|7d|30d）"
            ))),
        }
    }

    pub fn parse_devices(raw: Option<&str>) -> Result<Self, AppError> {
        match raw.map(str::trim).filter(|val| !val.is_empty()) {
            None | Some("24h") => Ok(Self::Hours24),
            Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some(other) => Err(AppError::BadRequest(format!(
                "不支持的设备时间范围: {other}（允许 24h|7d|30d）"
            ))),
        }
    }

    pub fn parse_billing(raw: Option<&str>, default_range: Self) -> Result<Self, AppError> {
        match raw.map(str::trim).filter(|val| !val.is_empty()) {
            None => Ok(default_range),
            Some("24h") => Ok(Self::Hours24),
            Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some("all") => Ok(Self::All),
            Some(other) => Err(AppError::BadRequest(format!(
                "不支持的账单时间范围: {other}（允许 24h|7d|30d|all）"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hours1 => "1h",
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::All => "all",
        }
    }

    /// 计算与趋势图桶完全对齐的起始 `hour_ts`（`None` 表示全量历史）。
    pub fn start_hour_ts(self, now_ts: i64) -> Option<i64> {
        let cur_hour_ts = now_ts - now_ts.rem_euclid(3600);
        match self {
            Self::Hours1 => Some(cur_hour_ts),
            Self::Hours24 => Some(cur_hour_ts - 23 * 3600),
            Self::Days7 => Some(start_of_recent_local_days(now_ts, 7)),
            Self::Days30 => Some(start_of_recent_local_days(now_ts, 30)),
            Self::All => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TrendPoint {
    pub ts: i64,
    pub label: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceOption {
    pub source_ip: String,
    pub alias: String,
}

#[derive(Debug, Serialize)]
pub struct ConnectionLogItem {
    pub id: i64,
    pub conn_id: String,
    pub capture_source: String,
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
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub started_at: i64,
    pub closed_at: i64,
    pub process_name: Option<String>,
    pub process_path: Option<String>,
    pub geo: Option<Arc<GeoInfo>>,
}

#[derive(Debug, Clone)]
pub(super) struct DomainProfileRow {
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub first_source_ip: String,
    pub last_dst_ip: String,
    pub trust_status: String,
    pub note: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct DeviceAliasRow {
    pub alias: String,
    pub note: String,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct NewDomainRuleWindow {
    warmup_until_ts: i64,
    window_secs: i64,
    now_ts: i64,
}

impl NewDomainRuleWindow {
    pub(super) fn load(conn: &Connection, now_ts: i64) -> Self {
        let warmup_until_ts = read_setting_i64(conn, SETTING_ALERT_WARMUP_UNTIL_TS, 0);
        let window_secs = read_setting_i64(conn, SETTING_ALERT_WINDOW_HOURS, DEFAULT_WINDOW_HOURS)
            .max(1)
            .saturating_mul(3600);
        Self {
            warmup_until_ts,
            window_secs,
            now_ts,
        }
    }

    pub(super) fn is_new_domain(self, first_seen_at: i64) -> bool {
        first_seen_at > self.warmup_until_ts
            && self.now_ts.saturating_sub(first_seen_at) <= self.window_secs
    }

    pub(super) fn warmup_remaining_secs(self) -> i64 {
        (self.warmup_until_ts - self.now_ts).max(0)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct TrafficAccum {
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
}

impl TrafficAccum {
    pub(super) fn add(&mut self, upload: u64, download: u64, reqs: u64) {
        self.upload_bytes = self.upload_bytes.saturating_add(upload);
        self.download_bytes = self.download_bytes.saturating_add(download);
        self.req_count = self.req_count.saturating_add(reqs);
    }

    pub(super) fn total_bytes(self) -> u64 {
        self.upload_bytes.saturating_add(self.download_bytes)
    }
}

/// 查询当前未处理告警总数（`status = 'open'`）。
pub fn count_open_alerts(conn: &Connection) -> Result<u64, AppError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM alert_events WHERE status = 'open'",
        [],
        |row| row.get(0),
    )?;
    Ok(count.max(0) as u64)
}

/// 加载全部内网设备备注映射表（供实时连接与聚合列表快速关联）。
pub fn load_device_alias_only_map(conn: &Connection) -> Result<HashMap<String, String>, AppError> {
    let full_map = load_device_aliases(conn)?;
    Ok(full_map
        .into_iter()
        .map(|(ip, item)| (ip, item.alias))
        .collect())
}

pub fn compute_upload_ratio(upload_bytes: u64, download_bytes: u64) -> f64 {
    if upload_bytes == 0 {
        return 0.0;
    }
    let denom = download_bytes.max(1) as f64;
    let raw = (upload_bytes as f64) / denom;
    (raw * 100.0).round() / 100.0
}

pub(super) fn load_device_aliases(
    conn: &Connection,
) -> Result<HashMap<String, DeviceAliasRow>, AppError> {
    let mut stmt = conn.prepare("SELECT source_ip, alias, note FROM device_aliases")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            DeviceAliasRow {
                alias: row.get(1)?,
                note: row.get(2)?,
            },
        ))
    })?;
    let mut map = HashMap::new();
    for row_res in rows {
        let (ip, row) = row_res?;
        map.insert(ip, row);
    }
    Ok(map)
}

pub(super) fn load_domain_profiles(
    conn: &Connection,
) -> Result<HashMap<String, DomainProfileRow>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT host, first_seen_at, last_seen_at, first_source_ip, last_dst_ip, trust_status, note
         FROM domain_profiles",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            DomainProfileRow {
                first_seen_at: row.get(1)?,
                last_seen_at: row.get(2)?,
                first_source_ip: row.get(3)?,
                last_dst_ip: row.get(4)?,
                trust_status: row.get(5)?,
                note: row.get(6)?,
            },
        ))
    })?;
    let mut map = HashMap::new();
    for row_res in rows {
        let (host, prof) = row_res?;
        map.insert(host, prof);
    }
    Ok(map)
}

/// 综合实时活跃连接、域名档案 `last_dst_ip` 与纯 IP 域名本身，解析该域名的最终目标 IP 与归属地。
pub(super) fn resolve_domain_ip_and_geo(
    geoip: &GeoIpService,
    host: &str,
    profile_last_ip: Option<&str>,
    live_dst_ip: Option<&str>,
) -> (String, Option<Arc<GeoInfo>>) {
    let chosen_ip = live_dst_ip
        .map(str::trim)
        .filter(|ip| ip.parse::<IpAddr>().is_ok())
        .or_else(|| {
            profile_last_ip
                .map(str::trim)
                .filter(|ip| ip.parse::<IpAddr>().is_ok())
        })
        .or_else(|| {
            let trimmed_host = host.trim();
            if trimmed_host.parse::<IpAddr>().is_ok() {
                Some(trimmed_host)
            } else {
                None
            }
        })
        .unwrap_or("");

    let geo = if chosen_ip.is_empty() {
        None
    } else {
        geoip.lookup(chosen_ip)
    };
    (chosen_ip.to_string(), geo)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnLogSort {
    TimeDesc,
    UploadDesc,
    DownloadDesc,
}

impl ConnLogSort {
    pub fn parse(raw: Option<&str>) -> Result<Self, AppError> {
        match raw.map(str::trim).filter(|val| !val.is_empty()) {
            None | Some("time") => Ok(Self::TimeDesc),
            Some("upload") => Ok(Self::UploadDesc),
            Some("download") => Ok(Self::DownloadDesc),
            Some(other) => Err(AppError::BadRequest(format!(
                "不支持的连接明细排序字段: {other}（允许 time|upload|download）"
            ))),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PaginatedConnectionLogs {
    pub total: u64,
    pub page: usize,
    pub page_size: usize,
    pub items: Vec<ConnectionLogItem>,
}

/// 按域名或源设备 IP 分页查询连接明细：将当前仍在保持的活跃长连接置顶展示，随后衔接 180 天已关闭历史记录（只读零副作用）。
pub fn query_paginated_connections_by_col(
    conn: &Connection,
    geoip: &GeoIpService,
    snapshot: &CollectorSnapshot,
    filter_col: &str,
    filter_val: &str,
    sort: ConnLogSort,
    page: usize,
    page_size: usize,
) -> Result<PaginatedConnectionLogs, AppError> {
    let safe_page = page.max(1);
    let safe_size = page_size.clamp(1, 100);
    let offset = safe_page.saturating_sub(1).saturating_mul(safe_size);

    let is_host_filter = filter_col == "host";
    let mut matching_live: Vec<_> = snapshot
        .active_connections
        .iter()
        .filter(|item| {
            item.conn_kind == ConnKind::Client
                && if is_host_filter {
                    item.host == filter_val
                } else {
                    item.source_ip == filter_val
                }
        })
        .collect();

    matching_live.sort_by(|left, right| match sort {
        ConnLogSort::TimeDesc => right
            .started_at
            .cmp(&left.started_at)
            .then_with(|| right.upload_bytes.cmp(&left.upload_bytes))
            .then_with(|| left.conn_id.cmp(&right.conn_id)),
        ConnLogSort::UploadDesc => right
            .upload_bytes
            .cmp(&left.upload_bytes)
            .then_with(|| right.started_at.cmp(&left.started_at))
            .then_with(|| left.conn_id.cmp(&right.conn_id)),
        ConnLogSort::DownloadDesc => right
            .download_bytes
            .cmp(&left.download_bytes)
            .then_with(|| right.started_at.cmp(&left.started_at))
            .then_with(|| left.conn_id.cmp(&right.conn_id)),
    });

    let live_len = matching_live.len();

    let count_sql = if is_host_filter {
        "SELECT COUNT(*) FROM connection_logs WHERE conn_kind = 'client' AND host = ?1"
    } else {
        "SELECT COUNT(*) FROM connection_logs WHERE conn_kind = 'client' AND source_ip = ?1"
    };
    let total_raw: i64 = conn.query_row(count_sql, params![filter_val], |row| row.get(0))?;
    let db_total = total_raw.max(0) as u64;
    let total = (live_len as u64).saturating_add(db_total);

    let mut items = Vec::with_capacity(safe_size);
    let live_start = offset.min(live_len);
    let live_end = offset.saturating_add(safe_size).min(live_len);
    for (idx, live_conn) in matching_live[live_start..live_end].iter().enumerate() {
        let global_live_idx = live_start + idx;
        let geo = geoip
            .lookup(&live_conn.dst_ip)
            .or_else(|| geoip.lookup(&live_conn.host));
        items.push(ConnectionLogItem {
            id: -((global_live_idx + 1) as i64),
            conn_id: live_conn.conn_id.clone(),
            capture_source: "live_active".to_string(),
            source_ip: live_conn.source_ip.clone(),
            source_port: live_conn.source_port,
            host: live_conn.host.clone(),
            dst_ip: live_conn.dst_ip.clone(),
            dst_port: live_conn.dst_port,
            network: live_conn.network.clone(),
            rule: live_conn.rule.clone(),
            rule_payload: live_conn.rule_payload.clone(),
            group_name: live_conn.group_name.clone(),
            node_name: live_conn.node_name.clone(),
            provider_name: live_conn.provider_name.clone(),
            upload_bytes: live_conn.upload_bytes,
            download_bytes: live_conn.download_bytes,
            started_at: live_conn.started_at,
            closed_at: 0,
            process_name: live_conn.process_name.clone(),
            process_path: live_conn.process_path.clone(),
            geo,
        });
    }

    let remaining_needed = safe_size.saturating_sub(items.len());
    if remaining_needed > 0 {
        let db_offset = offset.saturating_sub(live_len);
        let where_col = if is_host_filter { "host" } else { "source_ip" };
        let order_clause = match sort {
            ConnLogSort::TimeDesc => "closed_at DESC, id DESC",
            ConnLogSort::UploadDesc => "upload_bytes DESC, closed_at DESC, id DESC",
            ConnLogSort::DownloadDesc => "download_bytes DESC, closed_at DESC, id DESC",
        };

        let sql = format!(
            "SELECT
                 id, conn_id, capture_source, source_ip, source_port,
                 host, dst_ip, dst_port, network, rule, rule_payload,
                 group_name, node_name, provider_name,
                 upload_bytes, download_bytes, started_at, closed_at, process_name, process_path
             FROM connection_logs
             WHERE conn_kind = 'client' AND {where_col} = ?1
             ORDER BY {order_clause}
             LIMIT ?2 OFFSET ?3"
        );

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![filter_val, remaining_needed as i64, db_offset as i64],
            |row| {
                let host: String = row.get(5)?;
                let dst_ip: String = row.get(6)?;
                let geo = geoip
                    .lookup(&dst_ip)
                    .or_else(|| geoip.lookup(&host));

                Ok(ConnectionLogItem {
                    id: row.get(0)?,
                    conn_id: row.get(1)?,
                    capture_source: row.get(2)?,
                    source_ip: row.get(3)?,
                    source_port: row.get::<_, i64>(4)?.clamp(0, u16::MAX as i64) as u16,
                    host,
                    dst_ip,
                    dst_port: row.get::<_, i64>(7)?.clamp(0, u16::MAX as i64) as u16,
                    network: row.get(8)?,
                    rule: row.get(9)?,
                    rule_payload: row.get(10)?,
                    group_name: row.get(11)?,
                    node_name: row.get(12)?,
                    provider_name: row.get(13)?,
                    upload_bytes: row.get::<_, i64>(14)?.max(0) as u64,
                    download_bytes: row.get::<_, i64>(15)?.max(0) as u64,
                    started_at: row.get(16)?,
                    closed_at: row.get(17)?,
                    process_name: row.get(18)?,
                    process_path: row.get(19)?,
                    geo,
                })
            },
        )?;

        for row_res in rows {
            items.push(row_res?);
        }
    }

    Ok(PaginatedConnectionLogs {
        total,
        page: safe_page,
        page_size: safe_size,
        items,
    })
}

pub(super) fn build_trend_series(
    range: TimeRange,
    now_ts: i64,
    hourly_buckets: &HashMap<i64, TrafficAccum>,
) -> Vec<TrendPoint> {
    let cur_hour_ts = now_ts - now_ts.rem_euclid(3600);
    match range {
        TimeRange::Hours1 => {
            let acc = hourly_buckets.get(&cur_hour_ts).copied().unwrap_or_default();
            vec![TrendPoint {
                ts: cur_hour_ts,
                label: format_local_hour_label(cur_hour_ts),
                upload_bytes: acc.upload_bytes,
                download_bytes: acc.download_bytes,
                req_count: acc.req_count,
            }]
        }
        TimeRange::Hours24 => {
            let start_hour = cur_hour_ts - 23 * 3600;
            (0..24i64)
                .map(|offset| {
                    let bucket_ts = start_hour + offset * 3600;
                    let acc = hourly_buckets.get(&bucket_ts).copied().unwrap_or_default();
                    TrendPoint {
                        ts: bucket_ts,
                        label: format_local_hour_label(bucket_ts),
                        upload_bytes: acc.upload_bytes,
                        download_bytes: acc.download_bytes,
                        req_count: acc.req_count,
                    }
                })
                .collect()
        }
        TimeRange::Days7 => build_daily_trend(now_ts, 7, hourly_buckets),
        TimeRange::Days30 | TimeRange::All => build_daily_trend(now_ts, 30, hourly_buckets),
    }
}

fn build_daily_trend(
    now_ts: i64,
    days_count: usize,
    hourly_buckets: &HashMap<i64, TrafficAccum>,
) -> Vec<TrendPoint> {
    let today = local_date_of(now_ts);
    let start_date = today
        .checked_sub_days(Days::new(days_count.saturating_sub(1) as u64))
        .unwrap_or(today);

    let mut daily_map: HashMap<NaiveDate, TrafficAccum> = HashMap::new();
    for (&hour_ts, &acc) in hourly_buckets {
        let bucket_date = local_date_of(hour_ts);
        if bucket_date >= start_date && bucket_date <= today {
            daily_map
                .entry(bucket_date)
                .or_default()
                .add(acc.upload_bytes, acc.download_bytes, acc.req_count);
        }
    }

    (0..days_count)
        .map(|day_idx| {
            let date = start_date
                .checked_add_days(Days::new(day_idx as u64))
                .unwrap_or(today);
            let acc = daily_map.get(&date).copied().unwrap_or_default();
            TrendPoint {
                ts: local_midnight_ts(date),
                label: date.format("%m-%d").to_string(),
                upload_bytes: acc.upload_bytes,
                download_bytes: acc.download_bytes,
                req_count: acc.req_count,
            }
        })
        .collect()
}

fn start_of_recent_local_days(now_ts: i64, days_count: usize) -> i64 {
    let today = local_date_of(now_ts);
    let start_date = today
        .checked_sub_days(Days::new(days_count.saturating_sub(1) as u64))
        .unwrap_or(today);
    local_midnight_ts(start_date)
}

fn local_date_of(ts: i64) -> NaiveDate {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .unwrap_or_else(Local::now)
        .date_naive()
}

fn local_midnight_ts(date: NaiveDate) -> i64 {
    let Some(naive_dt) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    match Local.from_local_datetime(&naive_dt) {
        chrono::LocalResult::Single(dt) => dt.timestamp(),
        chrono::LocalResult::Ambiguous(earliest, _) => earliest.timestamp(),
        chrono::LocalResult::None => naive_dt.and_utc().timestamp(),
    }
}

pub(super) fn local_hour_of_day(ts: i64) -> u32 {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.hour())
        .unwrap_or(0)
}

pub(super) fn is_local_night_hour(ts: i64) -> bool {
    let hour = local_hour_of_day(ts);
    (1..6).contains(&hour)
}

fn format_local_hour_label(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.format("%H:00").to_string())
        .unwrap_or_else(|| "00:00".to_string())
}
