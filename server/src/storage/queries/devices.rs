use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::collector::{CollectorSnapshot, ConnKind};
use crate::error::AppError;
use crate::geoip::{GeoInfo, GeoIpService};
use crate::storage::queries::{
    ConnLogSort, ConnectionLogItem, DeviceAliasRow, NewDomainRuleWindow, TimeRange, TrafficAccum,
    is_local_night_hour, load_device_aliases, load_domain_profiles, local_hour_of_day,
    query_paginated_connections_by_col, resolve_domain_ip_and_geo,
};

#[derive(Debug, Serialize)]
pub struct DeviceListData {
    pub range: String,
    pub items: Vec<DeviceListItem>,
}

#[derive(Debug, Serialize)]
pub struct DeviceListItem {
    pub source_ip: String,
    pub alias: String,
    pub note: String,
    pub upload_bytes: u64,
    pub night_upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
    pub unique_domain_count: u64,
    pub active_conn_count: usize,
    pub last_seen_at: i64,
}

#[derive(Debug, Serialize)]
pub struct DeviceDetailData {
    pub source_ip: String,
    pub alias: String,
    pub note: String,
    pub upload_bytes: u64,
    pub night_upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
    pub unique_domain_count: u64,
    pub hourly_profile: Vec<HourlyProfileBucket>,
    pub top_domains: Vec<DeviceTopDomain>,
    pub connection_total: u64,
    pub connection_page_size: usize,
    pub recent_connections: Vec<ConnectionLogItem>,
}

#[derive(Debug, Serialize)]
pub struct HourlyProfileBucket {
    pub hour: u32,
    pub is_night: bool,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
}

#[derive(Debug, Serialize)]
pub struct DeviceTopDomain {
    pub host: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub req_count: u64,
    pub trust_status: String,
    pub is_new: bool,
    pub last_dst_ip: String,
    pub geo: Option<Arc<GeoInfo>>,
}

/// 查询内网设备视角列表（仅统计 `client` 真实流量，按本地时区计算 01:00–05:59 凌晨上传量）。
pub fn query_device_list(
    conn: &Connection,
    range: TimeRange,
    now_ts: i64,
    snap: &CollectorSnapshot,
) -> Result<DeviceListData, AppError> {
    let start_ts = range.start_hour_ts(now_ts).unwrap_or(0);
    let aliases = load_device_aliases(conn)?;

    let mut active_by_ip: HashMap<&str, usize> = HashMap::new();
    for item in &snap.active_connections {
        if item.conn_kind == ConnKind::Client && !item.source_ip.is_empty() {
            *active_by_ip.entry(item.source_ip.as_str()).or_insert(0) += 1;
        }
    }

    #[derive(Default)]
    struct DeviceAgg {
        accum: TrafficAccum,
        night_upload_bytes: u64,
        domains: HashSet<String>,
        max_hour_ts: i64,
    }

    let mut dev_map: HashMap<String, DeviceAgg> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT source_ip, hour_ts, host, SUM(upload_bytes), SUM(download_bytes), SUM(req_count)
             FROM hourly_stats
             WHERE conn_kind = 'client' AND source_ip != '' AND hour_ts >= ?1
             GROUP BY source_ip, hour_ts, host",
        )?;
        let rows = stmt.query_map(params![start_ts], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?.max(0) as u64,
                row.get::<_, i64>(4)?.max(0) as u64,
                row.get::<_, i64>(5)?.max(0) as u64,
            ))
        })?;
        for row_res in rows {
            let (ip, hour_ts, host, up, down, reqs) = row_res?;
            let is_night = is_local_night_hour(hour_ts);
            let entry = dev_map.entry(ip).or_default();
            entry.accum.add(up, down, reqs);
            if is_night {
                entry.night_upload_bytes = entry.night_upload_bytes.saturating_add(up);
            }
            if !host.is_empty() {
                entry.domains.insert(host);
            }
            entry.max_hour_ts = entry.max_hour_ts.max(hour_ts);
        }
    }

    let mut last_conn_stmt = conn.prepare(
        "SELECT MAX(closed_at) FROM connection_logs WHERE source_ip = ?1 AND conn_kind = 'client'",
    )?;

    let mut items = Vec::with_capacity(dev_map.len());
    for (ip, agg) in dev_map {
        let alias_row = aliases.get(&ip);
        let active_conn_count = active_by_ip.get(ip.as_str()).copied().unwrap_or(0);
        let log_last_seen: Option<i64> = last_conn_stmt
            .query_row(params![&ip], |row| row.get(0))
            .unwrap_or(None);
        let mut last_seen_at = log_last_seen.unwrap_or(0).max(agg.max_hour_ts);
        if active_conn_count > 0 {
            last_seen_at = last_seen_at.max(snap.last_snapshot_at);
        }

        items.push(DeviceListItem {
            source_ip: ip,
            alias: alias_row.map(|row| row.alias.clone()).unwrap_or_default(),
            note: alias_row.map(|row| row.note.clone()).unwrap_or_default(),
            upload_bytes: agg.accum.upload_bytes,
            night_upload_bytes: agg.night_upload_bytes,
            download_bytes: agg.accum.download_bytes,
            req_count: agg.accum.req_count,
            unique_domain_count: agg.domains.len() as u64,
            active_conn_count,
            last_seen_at,
        });
    }

    items.sort_by(|left, right| {
        right
            .upload_bytes
            .cmp(&left.upload_bytes)
            .then_with(|| right.download_bytes.cmp(&left.download_bytes))
            .then_with(|| left.source_ip.cmp(&right.source_ip))
    });

    Ok(DeviceListData {
        range: range.as_str().to_string(),
        items,
    })
}

/// 查询单台内网设备的 24 小时上传分布画像、Top 上传域名与最近连接明细。
pub fn query_device_detail(
    conn: &Connection,
    geoip: &GeoIpService,
    snapshot: &CollectorSnapshot,
    source_ip: &str,
    range: TimeRange,
    now_ts: i64,
) -> Result<DeviceDetailData, AppError> {
    let start_ts = range.start_hour_ts(now_ts).unwrap_or(0);
    let rule_win = NewDomainRuleWindow::load(conn, now_ts);
    let profiles = load_domain_profiles(conn)?;

    let alias_row = conn
        .query_row(
            "SELECT alias, note FROM device_aliases WHERE source_ip = ?1",
            params![source_ip],
            |row| {
                Ok(DeviceAliasRow {
                    alias: row.get(0)?,
                    note: row.get(1)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default();

    let mut total = TrafficAccum::default();
    let mut night_upload_bytes = 0u64;
    let mut hour_buckets = [TrafficAccum::default(); 24];
    let mut by_host: HashMap<String, TrafficAccum> = HashMap::new();

    {
        let mut stmt = conn.prepare(
            "SELECT hour_ts, host, SUM(upload_bytes), SUM(download_bytes), SUM(req_count)
             FROM hourly_stats
             WHERE conn_kind = 'client' AND source_ip = ?1 AND hour_ts >= ?2
             GROUP BY hour_ts, host",
        )?;
        let rows = stmt.query_map(params![source_ip, start_ts], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, i64>(3)?.max(0) as u64,
                row.get::<_, i64>(4)?.max(0) as u64,
            ))
        })?;
        for row_res in rows {
            let (hour_ts, host, up, down, reqs) = row_res?;
            total.add(up, down, reqs);
            let local_hour = local_hour_of_day(hour_ts) as usize;
            if local_hour < 24 {
                hour_buckets[local_hour].add(up, down, reqs);
            }
            if (1..6).contains(&local_hour) {
                night_upload_bytes = night_upload_bytes.saturating_add(up);
            }
            if !host.is_empty() {
                by_host.entry(host).or_default().add(up, down, reqs);
            }
        }
    }

    let unique_domain_count = by_host.len() as u64;
    let hourly_profile: Vec<HourlyProfileBucket> = (0..24u32)
        .map(|hour_idx| {
            let bucket = hour_buckets[hour_idx as usize];
            HourlyProfileBucket {
                hour: hour_idx,
                is_night: (1..6).contains(&hour_idx),
                upload_bytes: bucket.upload_bytes,
                download_bytes: bucket.download_bytes,
                req_count: bucket.req_count,
            }
        })
        .collect();

    let mut top_domains: Vec<DeviceTopDomain> = by_host
        .into_iter()
        .map(|(host, acc)| {
            let profile = profiles.get(&host);
            let trust_status = profile
                .map(|prof| prof.trust_status.clone())
                .unwrap_or_else(|| "unknown".to_string());
            let is_new = profile
                .map(|prof| rule_win.is_new_domain(prof.first_seen_at))
                .unwrap_or(false);
            let stored_ip = profile.map(|prof| prof.last_dst_ip.as_str());
            let (last_dst_ip, geo) = resolve_domain_ip_and_geo(geoip, &host, stored_ip, None);

            DeviceTopDomain {
                host,
                upload_bytes: acc.upload_bytes,
                download_bytes: acc.download_bytes,
                req_count: acc.req_count,
                trust_status,
                is_new,
                last_dst_ip,
                geo,
            }
        })
        .collect();
    top_domains.sort_by(|left, right| {
        right
            .upload_bytes
            .cmp(&left.upload_bytes)
            .then_with(|| right.download_bytes.cmp(&left.download_bytes))
            .then_with(|| left.host.cmp(&right.host))
    });
    top_domains.truncate(20);

    let first_page = query_paginated_connections_by_col(
        conn,
        geoip,
        snapshot,
        "source_ip",
        source_ip,
        ConnLogSort::TimeDesc,
        1,
        30,
    )?;

    Ok(DeviceDetailData {
        source_ip: source_ip.to_string(),
        alias: alias_row.alias,
        note: alias_row.note,
        upload_bytes: total.upload_bytes,
        night_upload_bytes,
        download_bytes: total.download_bytes,
        req_count: total.req_count,
        unique_domain_count,
        hourly_profile,
        top_domains,
        connection_total: first_page.total,
        connection_page_size: first_page.page_size,
        recent_connections: first_page.items,
    })
}
