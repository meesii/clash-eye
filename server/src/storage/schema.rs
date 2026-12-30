use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, params};

use crate::config::AppConfig;

pub const SETTING_ALERT_WINDOW_HOURS: &str = "alert_new_domain_window_hours";
pub const SETTING_ALERT_THRESHOLD_BYTES: &str = "alert_upload_threshold_bytes";
pub const SETTING_ALERT_WARMUP_UNTIL_TS: &str = "alert_warmup_until_ts";
pub const SETTING_RETENTION_DAYS: &str = "retention_days";
pub const SETTING_MAX_DB_SIZE_MB: &str = "max_db_size_mb";

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS connection_logs (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    conn_id         TEXT    NOT NULL,
    conn_kind       TEXT    NOT NULL,
    capture_source  TEXT    NOT NULL,
    source_ip       TEXT    NOT NULL,
    source_port     INTEGER NOT NULL DEFAULT 0,
    host            TEXT    NOT NULL,
    dst_ip          TEXT    NOT NULL DEFAULT '',
    dst_port        INTEGER NOT NULL DEFAULT 0,
    network         TEXT    NOT NULL DEFAULT 'tcp',
    rule            TEXT    NOT NULL DEFAULT '',
    rule_payload    TEXT    NOT NULL DEFAULT '',
    group_name      TEXT    NOT NULL DEFAULT '',
    node_name       TEXT    NOT NULL DEFAULT '',
    provider_name   TEXT    NOT NULL DEFAULT '',
    upload_bytes    INTEGER NOT NULL DEFAULT 0,
    download_bytes  INTEGER NOT NULL DEFAULT 0,
    started_at      INTEGER NOT NULL,
    closed_at       INTEGER NOT NULL,
    process_name    TEXT,
    process_path    TEXT
);

CREATE INDEX IF NOT EXISTS idx_conn_logs_closed_at ON connection_logs(closed_at);
CREATE INDEX IF NOT EXISTS idx_conn_logs_host_time ON connection_logs(host, closed_at DESC);
CREATE INDEX IF NOT EXISTS idx_conn_logs_src_time  ON connection_logs(source_ip, closed_at DESC);
CREATE INDEX IF NOT EXISTS idx_conn_logs_prov_time ON connection_logs(provider_name, closed_at DESC);
CREATE INDEX IF NOT EXISTS idx_conn_logs_src_port  ON connection_logs(source_ip, source_port, started_at);

CREATE TABLE IF NOT EXISTS hourly_stats (
    hour_ts         INTEGER NOT NULL,
    conn_kind       TEXT    NOT NULL,
    source_ip       TEXT    NOT NULL,
    host            TEXT    NOT NULL,
    provider_name   TEXT    NOT NULL,
    node_name       TEXT    NOT NULL,
    req_count       INTEGER NOT NULL DEFAULT 0,
    upload_bytes    INTEGER NOT NULL DEFAULT 0,
    download_bytes  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (hour_ts, conn_kind, source_ip, host, provider_name, node_name)
);

CREATE INDEX IF NOT EXISTS idx_hourly_kind_time ON hourly_stats(conn_kind, hour_ts);
CREATE INDEX IF NOT EXISTS idx_hourly_host_time ON hourly_stats(host, hour_ts);
CREATE INDEX IF NOT EXISTS idx_hourly_src_time  ON hourly_stats(source_ip, hour_ts);
CREATE INDEX IF NOT EXISTS idx_hourly_prov_time ON hourly_stats(provider_name, hour_ts);

CREATE TABLE IF NOT EXISTS domain_profiles (
    host            TEXT    PRIMARY KEY,
    first_seen_at   INTEGER NOT NULL,
    last_seen_at    INTEGER NOT NULL,
    first_source_ip TEXT    NOT NULL DEFAULT '',
    last_dst_ip     TEXT    NOT NULL DEFAULT '',
    trust_status    TEXT    NOT NULL DEFAULT 'unknown',
    note            TEXT    NOT NULL DEFAULT '',
    updated_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_domain_first_seen ON domain_profiles(first_seen_at DESC);
CREATE INDEX IF NOT EXISTS idx_domain_trust      ON domain_profiles(trust_status);

CREATE TABLE IF NOT EXISTS alert_events (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    rule_type       TEXT    NOT NULL,
    host            TEXT    NOT NULL,
    source_ip       TEXT    NOT NULL DEFAULT '',
    status          TEXT    NOT NULL DEFAULT 'open',
    upload_bytes    INTEGER NOT NULL DEFAULT 0,
    req_count       INTEGER NOT NULL DEFAULT 0,
    detail          TEXT    NOT NULL DEFAULT '',
    triggered_at    INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_alerts_status_time ON alert_events(status, updated_at DESC);
CREATE UNIQUE INDEX IF NOT EXISTS idx_alerts_open_dedup
    ON alert_events(rule_type, host) WHERE status = 'open';

CREATE TABLE IF NOT EXISTS device_aliases (
    source_ip       TEXT    PRIMARY KEY,
    alias           TEXT    NOT NULL,
    note            TEXT    NOT NULL DEFAULT '',
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
    key             TEXT    PRIMARY KEY,
    value           TEXT    NOT NULL,
    updated_at      INTEGER NOT NULL
);
"#;

/// 执行幂等建表并在首次启动时写入运行时可调默认参数（含 24 小时静默学习期截止时间）。
pub fn initialize_schema(conn: &Connection, config: &AppConfig) -> Result<()> {
    conn.execute_batch(SCHEMA_SQL)?;
    migrate_domain_profiles_last_dst_ip(conn)?;

    let now_ts = Utc::now().timestamp();
    let threshold_bytes = config
        .alert
        .upload_threshold_mb
        .saturating_mul(1024 * 1024);
    let warmup_until_ts = now_ts.saturating_add((config.alert.warmup_hours as i64) * 3600);

    let defaults = [
        (
            SETTING_ALERT_WINDOW_HOURS,
            config.alert.new_domain_window_hours.to_string(),
        ),
        (SETTING_ALERT_THRESHOLD_BYTES, threshold_bytes.to_string()),
        (SETTING_ALERT_WARMUP_UNTIL_TS, warmup_until_ts.to_string()),
        (
            SETTING_RETENTION_DAYS,
            config.storage.retention_days.to_string(),
        ),
        (
            SETTING_MAX_DB_SIZE_MB,
            config.storage.max_db_size_mb.to_string(),
        ),
    ];

    let mut stmt = conn.prepare(
        "INSERT OR IGNORE INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)",
    )?;
    for (setting_key, setting_val) in defaults {
        stmt.execute(params![setting_key, setting_val, now_ts])?;
    }

    Ok(())
}

fn migrate_domain_profiles_last_dst_ip(conn: &Connection) -> Result<()> {
    let mut has_last_dst_ip = false;
    {
        let mut info_stmt = conn.prepare("PRAGMA table_info(domain_profiles);")?;
        let col_names = info_stmt.query_map([], |row| row.get::<_, String>(1))?;
        for col_res in col_names {
            if col_res? == "last_dst_ip" {
                has_last_dst_ip = true;
                break;
            }
        }
    }
    if !has_last_dst_ip {
        conn.execute_batch(
            "ALTER TABLE domain_profiles ADD COLUMN last_dst_ip TEXT NOT NULL DEFAULT '';",
        )?;
    }

    // 为升级前的历史域名从已落盘连接明细按索引快速回填最近一次真实目标 IP。
    conn.execute_batch(
        "UPDATE domain_profiles
         SET last_dst_ip = COALESCE((
             SELECT cl.dst_ip
             FROM connection_logs cl
             WHERE cl.conn_kind = 'client' AND cl.host = domain_profiles.host AND cl.dst_ip != ''
             ORDER BY cl.closed_at DESC, cl.id DESC
             LIMIT 1
         ), '')
         WHERE last_dst_ip = '';",
    )?;
    Ok(())
}

pub fn read_setting_i64(conn: &Connection, key: &str, fallback: i64) -> i64 {
    conn.query_row(
        "SELECT value FROM app_settings WHERE key = ?1",
        params![key],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .and_then(|raw| raw.parse::<i64>().ok())
    .unwrap_or(fallback)
}
