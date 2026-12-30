use std::sync::Arc;

use rusqlite::Connection;
use serde::Serialize;

use crate::config::AppConfig;
use crate::error::AppError;
use crate::geoip::{GeoInfo, GeoIpService};
use crate::storage::queries::{count_open_alerts, resolve_domain_ip_and_geo};
use crate::storage::schema::{
    SETTING_ALERT_THRESHOLD_BYTES, SETTING_ALERT_WARMUP_UNTIL_TS, SETTING_ALERT_WINDOW_HOURS,
    SETTING_MAX_DB_SIZE_MB, SETTING_RETENTION_DAYS, read_setting_i64,
};

#[derive(Debug, Serialize)]
pub struct AlertListData {
    pub open_count: u64,
    pub items: Vec<AlertEventItem>,
}

#[derive(Debug, Serialize)]
pub struct AlertEventItem {
    pub id: i64,
    pub rule_type: String,
    pub host: String,
    pub source_ip: String,
    pub device_alias: String,
    pub status: String,
    pub trust_status: String,
    pub upload_bytes: u64,
    pub req_count: u64,
    pub detail: String,
    pub triggered_at: i64,
    pub updated_at: i64,
    pub last_dst_ip: String,
    pub geo: Option<Arc<GeoInfo>>,
}

#[derive(Debug, Serialize)]
pub struct SettingsData {
    pub alert_new_domain_window_hours: u64,
    pub alert_upload_threshold_bytes: u64,
    pub alert_warmup_until_ts: i64,
    pub warmup_remaining_secs: i64,
    pub retention_days: u32,
    pub max_db_size_mb: u64,
    pub db_size_bytes: u64,
    pub connection_log_rows: u64,
    pub hourly_stat_rows: u64,
    pub domain_profile_rows: u64,
}

/// 查询面板内告警事件列表与未读 `open` 总数。
pub fn query_alerts(
    conn: &Connection,
    geoip: &GeoIpService,
    only_open: bool,
) -> Result<AlertListData, AppError> {
    let open_count = count_open_alerts(conn)?;
    let sql = if only_open {
        "SELECT
             a.id, a.rule_type, a.host, a.source_ip,
             COALESCE(da.alias, ''),
             a.status,
             COALESCE(dp.trust_status, 'unknown'),
             a.upload_bytes, a.req_count, a.detail, a.triggered_at, a.updated_at,
             COALESCE(dp.last_dst_ip, '')
         FROM alert_events a
         LEFT JOIN device_aliases da ON da.source_ip = a.source_ip
         LEFT JOIN domain_profiles dp ON dp.host = a.host
         WHERE a.status = 'open'
         ORDER BY a.updated_at DESC, a.id DESC
         LIMIT 200"
    } else {
        "SELECT
             a.id, a.rule_type, a.host, a.source_ip,
             COALESCE(da.alias, ''),
             a.status,
             COALESCE(dp.trust_status, 'unknown'),
             a.upload_bytes, a.req_count, a.detail, a.triggered_at, a.updated_at,
             COALESCE(dp.last_dst_ip, '')
         FROM alert_events a
         LEFT JOIN device_aliases da ON da.source_ip = a.source_ip
         LEFT JOIN domain_profiles dp ON dp.host = a.host
         ORDER BY CASE WHEN a.status = 'open' THEN 0 ELSE 1 END ASC, a.updated_at DESC, a.id DESC
         LIMIT 200"
    };

    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        let host: String = row.get(2)?;
        let stored_ip: String = row.get(12)?;
        let (last_dst_ip, geo) = resolve_domain_ip_and_geo(geoip, &host, Some(&stored_ip), None);

        Ok(AlertEventItem {
            id: row.get(0)?,
            rule_type: row.get(1)?,
            host,
            source_ip: row.get(3)?,
            device_alias: row.get(4)?,
            status: row.get(5)?,
            trust_status: row.get(6)?,
            upload_bytes: row.get::<_, i64>(7)?.max(0) as u64,
            req_count: row.get::<_, i64>(8)?.max(0) as u64,
            detail: row.get(9)?,
            triggered_at: row.get(10)?,
            updated_at: row.get(11)?,
            last_dst_ip,
            geo,
        })
    })?;

    let mut items = Vec::new();
    for row_res in rows {
        items.push(row_res?);
    }

    Ok(AlertListData { open_count, items })
}

/// 读取当前运行时系统参数、磁盘占用与核心表行数统计。
pub fn query_settings(
    conn: &Connection,
    config: &AppConfig,
    db_size_bytes: u64,
    now_ts: i64,
) -> Result<SettingsData, AppError> {
    let default_threshold = (config.alert.upload_threshold_mb.saturating_mul(1024 * 1024)) as i64;
    let window_hours = read_setting_i64(
        conn,
        SETTING_ALERT_WINDOW_HOURS,
        config.alert.new_domain_window_hours as i64,
    )
    .max(1) as u64;
    let threshold_bytes =
        read_setting_i64(conn, SETTING_ALERT_THRESHOLD_BYTES, default_threshold).max(1) as u64;
    let warmup_until_ts = read_setting_i64(conn, SETTING_ALERT_WARMUP_UNTIL_TS, 0);
    let retention_days = read_setting_i64(
        conn,
        SETTING_RETENTION_DAYS,
        config.storage.retention_days as i64,
    )
    .max(1) as u32;
    let max_db_size_mb = read_setting_i64(
        conn,
        SETTING_MAX_DB_SIZE_MB,
        config.storage.max_db_size_mb as i64,
    )
    .max(64) as u64;

    let connection_log_rows: i64 =
        conn.query_row("SELECT COUNT(*) FROM connection_logs", [], |row| row.get(0))?;
    let hourly_stat_rows: i64 =
        conn.query_row("SELECT COUNT(*) FROM hourly_stats", [], |row| row.get(0))?;
    let domain_profile_rows: i64 =
        conn.query_row("SELECT COUNT(*) FROM domain_profiles", [], |row| row.get(0))?;

    Ok(SettingsData {
        alert_new_domain_window_hours: window_hours,
        alert_upload_threshold_bytes: threshold_bytes,
        alert_warmup_until_ts: warmup_until_ts,
        warmup_remaining_secs: (warmup_until_ts - now_ts).max(0),
        retention_days,
        max_db_size_mb,
        db_size_bytes,
        connection_log_rows: connection_log_rows.max(0) as u64,
        hourly_stat_rows: hourly_stat_rows.max(0) as u64,
        domain_profile_rows: domain_profile_rows.max(0) as u64,
    })
}
