use std::collections::HashMap;
use std::sync::Arc;

use rusqlite::{Connection, params};
use serde::Serialize;

use crate::collector::{CollectorSnapshot, ConnKind};
use crate::error::AppError;
use crate::geoip::{GeoInfo, GeoIpService};
use crate::storage::queries::{
    NewDomainRuleWindow, TimeRange, TrafficAccum, TrendPoint, build_trend_series,
    compute_upload_ratio, count_open_alerts, resolve_domain_ip_and_geo,
};

#[derive(Debug, Serialize)]
pub struct OverviewData {
    pub range: String,
    pub conn_ws_online: bool,
    pub log_ws_online: bool,
    pub active_client_count: usize,
    pub active_tunnel_count: usize,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub total_upload_bytes: u64,
    pub total_download_bytes: u64,
    pub total_req_count: u64,
    pub unique_domain_count: u64,
    pub active_device_count: u64,
    pub open_alert_count: u64,
    pub warmup_remaining_secs: i64,
    pub trend: Vec<TrendPoint>,
    pub top_upload_domains: Vec<OverviewTopDomain>,
    pub provider_shares: Vec<OverviewProviderShare>,
}

#[derive(Debug, Serialize)]
pub struct OverviewTopDomain {
    pub host: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
    pub upload_ratio: f64,
    pub trust_status: String,
    pub is_new: bool,
    pub first_seen_at: i64,
    pub last_dst_ip: String,
    pub geo: Option<Arc<GeoInfo>>,
}

#[derive(Debug, Serialize)]
pub struct OverviewProviderShare {
    pub provider_name: String,
    pub client_upload_bytes: u64,
    pub client_download_bytes: u64,
    pub tunnel_upload_bytes: u64,
    pub tunnel_download_bytes: u64,
    pub total_bytes: u64,
    pub req_count: u64,
}

/// 查询概览页核心指标、时间趋势、Top 15 上传域名与订阅流量分布。
pub fn query_overview(
    conn: &Connection,
    geoip: &GeoIpService,
    range: TimeRange,
    now_ts: i64,
    snap: &CollectorSnapshot,
) -> Result<OverviewData, AppError> {
    let start_ts = range.start_hour_ts(now_ts).unwrap_or(0);
    let rule_win = NewDomainRuleWindow::load(conn, now_ts);
    let open_alert_count = count_open_alerts(conn)?;

    let (total_up, total_down, total_reqs, unique_domains, active_devices): (
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = conn.query_row(
        "SELECT
             COALESCE(SUM(upload_bytes), 0),
             COALESCE(SUM(download_bytes), 0),
             COALESCE(SUM(req_count), 0),
             COUNT(DISTINCT host),
             COUNT(DISTINCT CASE WHEN source_ip != '' THEN source_ip END)
         FROM hourly_stats
         WHERE conn_kind = 'client' AND hour_ts >= ?1",
        params![start_ts],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        },
    )?;

    let mut hourly_buckets: HashMap<i64, TrafficAccum> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT hour_ts, SUM(upload_bytes), SUM(download_bytes), SUM(req_count)
             FROM hourly_stats
             WHERE conn_kind = 'client' AND hour_ts >= ?1
             GROUP BY hour_ts",
        )?;
        let rows = stmt.query_map(params![start_ts], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?.max(0) as u64,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, i64>(3)?.max(0) as u64,
            ))
        })?;
        for row_res in rows {
            let (hour_ts, up, down, reqs) = row_res?;
            hourly_buckets.entry(hour_ts).or_default().add(up, down, reqs);
        }
    }
    let trend = build_trend_series(range, now_ts, &hourly_buckets);

    let mut live_ip_by_host: HashMap<&str, &str> = HashMap::new();
    for item in &snap.active_connections {
        if item.conn_kind == ConnKind::Client && !item.dst_ip.is_empty() {
            live_ip_by_host.entry(item.host.as_str()).or_insert(item.dst_ip.as_str());
        }
    }

    let mut top_upload_domains = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT
                 h.host,
                 SUM(h.upload_bytes) AS up_sum,
                 SUM(h.download_bytes) AS down_sum,
                 SUM(h.req_count) AS req_sum,
                 COALESCE(dp.trust_status, 'unknown'),
                 COALESCE(dp.first_seen_at, MIN(h.hour_ts)),
                 COALESCE(dp.last_dst_ip, '')
             FROM hourly_stats h
             LEFT JOIN domain_profiles dp ON dp.host = h.host
             WHERE h.conn_kind = 'client' AND h.hour_ts >= ?1
             GROUP BY h.host
             ORDER BY up_sum DESC, down_sum DESC, h.host ASC
             LIMIT 15",
        )?;
        let rows = stmt.query_map(params![start_ts], |row| {
            let host: String = row.get(0)?;
            let upload_bytes = row.get::<_, i64>(1)?.max(0) as u64;
            let download_bytes = row.get::<_, i64>(2)?.max(0) as u64;
            let req_count = row.get::<_, i64>(3)?.max(0) as u64;
            let trust_status: String = row.get(4)?;
            let first_seen_at: i64 = row.get(5)?;
            let stored_ip: String = row.get(6)?;
            let live_ip = live_ip_by_host.get(host.as_str()).copied();
            let (last_dst_ip, geo) =
                resolve_domain_ip_and_geo(geoip, &host, Some(&stored_ip), live_ip);

            Ok(OverviewTopDomain {
                host,
                upload_bytes,
                download_bytes,
                req_count,
                upload_ratio: compute_upload_ratio(upload_bytes, download_bytes),
                trust_status,
                is_new: rule_win.is_new_domain(first_seen_at),
                first_seen_at,
                last_dst_ip,
                geo,
            })
        })?;
        for row_res in rows {
            top_upload_domains.push(row_res?);
        }
    }

    let mut provider_shares = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT
                 provider_name,
                 SUM(CASE WHEN conn_kind = 'client' THEN upload_bytes ELSE 0 END) AS c_up,
                 SUM(CASE WHEN conn_kind = 'client' THEN download_bytes ELSE 0 END) AS c_down,
                 SUM(CASE WHEN conn_kind = 'tunnel' THEN upload_bytes ELSE 0 END) AS t_up,
                 SUM(CASE WHEN conn_kind = 'tunnel' THEN download_bytes ELSE 0 END) AS t_down,
                 SUM(upload_bytes + download_bytes) AS total_b,
                 SUM(req_count) AS total_reqs
             FROM hourly_stats
             WHERE hour_ts >= ?1
             GROUP BY provider_name
             ORDER BY total_b DESC, provider_name ASC
             LIMIT 10",
        )?;
        let rows = stmt.query_map(params![start_ts], |row| {
            Ok(OverviewProviderShare {
                provider_name: row.get(0)?,
                client_upload_bytes: row.get::<_, i64>(1)?.max(0) as u64,
                client_download_bytes: row.get::<_, i64>(2)?.max(0) as u64,
                tunnel_upload_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                tunnel_download_bytes: row.get::<_, i64>(4)?.max(0) as u64,
                total_bytes: row.get::<_, i64>(5)?.max(0) as u64,
                req_count: row.get::<_, i64>(6)?.max(0) as u64,
            })
        })?;
        for row_res in rows {
            provider_shares.push(row_res?);
        }
    }

    Ok(OverviewData {
        range: range.as_str().to_string(),
        conn_ws_online: snap.conn_ws_online,
        log_ws_online: snap.log_ws_online,
        active_client_count: snap.active_client_count,
        active_tunnel_count: snap.active_tunnel_count,
        upload_speed_bps: snap.upload_speed_bps,
        download_speed_bps: snap.download_speed_bps,
        total_upload_bytes: total_up.max(0) as u64,
        total_download_bytes: total_down.max(0) as u64,
        total_req_count: total_reqs.max(0) as u64,
        unique_domain_count: unique_domains.max(0) as u64,
        active_device_count: active_devices.max(0) as u64,
        open_alert_count,
        warmup_remaining_secs: rule_win.warmup_remaining_secs(),
        trend,
        top_upload_domains,
        provider_shares,
    })
}
