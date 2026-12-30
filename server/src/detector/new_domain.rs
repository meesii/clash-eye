use anyhow::Result;
use rusqlite::{OptionalExtension, Transaction, params};

use crate::storage::schema::{
    SETTING_ALERT_THRESHOLD_BYTES, SETTING_ALERT_WARMUP_UNTIL_TS, SETTING_ALERT_WINDOW_HOURS,
    read_setting_i64,
};

pub const RULE_NEW_DOMAIN_UPLOAD: &str = "new_domain_upload";
const DEFAULT_WINDOW_HOURS: i64 = 168;
const DEFAULT_THRESHOLD_BYTES: i64 = 5 * 1024 * 1024;

/// 在批量写盘事务内检查本轮产生客户端上传的域名是否触发「陌生新域名上传超阈值」告警。
///
/// 遵循单事实源原则：累计上传量直接按 `hourly_stats(host, hour_ts)` 索引聚合，同一 `open` 域名合并更新。
pub fn evaluate_uploaded_hosts_in_tx(
    tx: &Transaction<'_>,
    candidate_hosts: &[String],
    now_ts: i64,
) -> Result<usize> {
    if candidate_hosts.is_empty() {
        return Ok(0);
    }

    let warmup_until_ts = read_setting_i64(tx, SETTING_ALERT_WARMUP_UNTIL_TS, 0);
    if now_ts <= warmup_until_ts {
        return Ok(0);
    }

    let window_secs = read_setting_i64(tx, SETTING_ALERT_WINDOW_HOURS, DEFAULT_WINDOW_HOURS)
        .max(1)
        .saturating_mul(3600);
    let threshold_bytes = read_setting_i64(
        tx,
        SETTING_ALERT_THRESHOLD_BYTES,
        DEFAULT_THRESHOLD_BYTES,
    )
    .max(1);

    let mut triggered_count = 0usize;

    let mut profile_stmt = tx.prepare_cached(
        "SELECT first_seen_at, first_source_ip, trust_status
         FROM domain_profiles
         WHERE host = ?1",
    )?;
    let mut sum_stmt = tx.prepare_cached(
        "SELECT COALESCE(SUM(upload_bytes), 0), COALESCE(SUM(req_count), 0)
         FROM hourly_stats
         WHERE conn_kind = 'client' AND host = ?1 AND hour_ts >= ?2",
    )?;
    let mut update_open_stmt = tx.prepare_cached(
        "UPDATE alert_events
         SET upload_bytes = ?1,
             req_count = ?2,
             detail = ?3,
             updated_at = ?4
         WHERE rule_type = ?5 AND host = ?6 AND status = 'open'",
    )?;
    let mut insert_open_stmt = tx.prepare_cached(
        "INSERT INTO alert_events (
             rule_type, host, source_ip, status, upload_bytes, req_count, detail, triggered_at, updated_at
         ) VALUES (?1, ?2, ?3, 'open', ?4, ?5, ?6, ?7, ?7)",
    )?;

    for host in candidate_hosts {
        let Some((first_seen_at, first_source_ip, trust_status)) = profile_stmt
            .query_row(params![host], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .optional()?
        else {
            continue;
        };

        if trust_status == "trusted" {
            continue;
        }
        if first_seen_at <= warmup_until_ts {
            continue;
        }
        if now_ts.saturating_sub(first_seen_at) > window_secs {
            continue;
        }

        let start_hour_ts = first_seen_at - first_seen_at.rem_euclid(3600);
        let (total_upload, total_reqs): (i64, i64) = sum_stmt.query_row(
            params![host, start_hour_ts],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        if total_upload < threshold_bytes {
            continue;
        }

        let upload_mb = (total_upload as f64) / (1024.0 * 1024.0);
        let detail = format!(
            "新域名 {host}（首次设备 {first_source_ip}）累计上传 {upload_mb:.2} MB（{total_reqs} 次请求）"
        );

        let updated_rows = update_open_stmt.execute(params![
            total_upload,
            total_reqs,
            detail,
            now_ts,
            RULE_NEW_DOMAIN_UPLOAD,
            host
        ])?;
        if updated_rows == 0 {
            insert_open_stmt.execute(params![
                RULE_NEW_DOMAIN_UPLOAD,
                host,
                first_source_ip,
                total_upload,
                total_reqs,
                detail,
                now_ts
            ])?;
            triggered_count += 1;
            tracing::warn!(
                host = %host,
                source_ip = %first_source_ip,
                upload_bytes = total_upload,
                "检测到陌生新域名上传超过阈值，已生成面板告警"
            );
        }
    }

    Ok(triggered_count)
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, params};

    use super::evaluate_uploaded_hosts_in_tx;
    use crate::config::{AlertConfig, AppConfig, MihomoConfig, ServerConfig, StorageConfig};
    use crate::storage::schema::{SETTING_ALERT_WARMUP_UNTIL_TS, initialize_schema};

    #[test]
    fn alert_dedup_merges_same_open_domain() {
        let mut conn = Connection::open_in_memory().expect("打开内存 SQLite 失败");
        let cfg = AppConfig {
            server: ServerConfig::default(),
            mihomo: MihomoConfig {
                api_url: "http://127.0.0.1:9090".to_string(),
                secret: String::new(),
                provider_sync_secs: 300,
            },
            storage: StorageConfig::default(),
            alert: AlertConfig {
                new_domain_window_hours: 168,
                upload_threshold_mb: 5,
                warmup_hours: 24,
            },
        };
        initialize_schema(&conn, &cfg).expect("初始化表结构失败");

        let base_ts = 1_800_000_000i64;
        conn.execute(
            "UPDATE app_settings SET value = ?1 WHERE key = ?2",
            params![(base_ts - 3600).to_string(), SETTING_ALERT_WARMUP_UNTIL_TS],
        )
        .expect("更新学习期失败");

        let hour_ts = base_ts - base_ts.rem_euclid(3600);
        conn.execute(
            "INSERT INTO domain_profiles (host, first_seen_at, last_seen_at, first_source_ip, trust_status, note, updated_at)
             VALUES ('exfil.bad.example', ?1, ?1, '192.168.1.150', 'unknown', '', ?1)",
            params![base_ts],
        )
        .expect("插入新域名档案失败");

        conn.execute(
            "INSERT INTO hourly_stats (hour_ts, conn_kind, source_ip, host, provider_name, node_name, req_count, upload_bytes, download_bytes)
             VALUES (?1, 'client', '192.168.1.150', 'exfil.bad.example', 'local', 'Webshare-USA', 3, 6291456, 1024)",
            params![hour_ts],
        )
        .expect("插入聚合统计失败");

        {
            let tx = conn.transaction().expect("开启事务失败");
            let count = evaluate_uploaded_hosts_in_tx(
                &tx,
                &["exfil.bad.example".to_string()],
                base_ts + 10,
            )
            .expect("首次告警评估失败");
            assert_eq!(count, 1);
            tx.commit().expect("提交事务失败");
        }

        conn.execute(
            "UPDATE hourly_stats SET upload_bytes = 10485760, req_count = 8 WHERE host = 'exfil.bad.example'",
            [],
        )
        .expect("累加上传流量失败");

        {
            let tx = conn.transaction().expect("开启第二次事务失败");
            let count = evaluate_uploaded_hosts_in_tx(
                &tx,
                &["exfil.bad.example".to_string()],
                base_ts + 30,
            )
            .expect("二次告警合并评估失败");
            assert_eq!(count, 0);
            tx.commit().expect("提交第二次事务失败");
        }

        let (alert_rows, latest_upload): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(MAX(upload_bytes), 0) FROM alert_events WHERE status = 'open'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("查询告警表失败");
        assert_eq!(alert_rows, 1);
        assert_eq!(latest_upload, 10_485_760);
    }
}

