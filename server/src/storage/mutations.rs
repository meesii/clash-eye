use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;

use crate::collector::AgentSocketHint;
use crate::error::AppError;
use crate::storage::schema::{
    SETTING_ALERT_THRESHOLD_BYTES, SETTING_ALERT_WARMUP_UNTIL_TS, SETTING_ALERT_WINDOW_HOURS,
    SETTING_MAX_DB_SIZE_MB, SETTING_RETENTION_DAYS, read_setting_i64,
};

#[derive(Debug, Serialize)]
pub struct UpdateDomainProfileResult {
    pub host: String,
    pub trust_status: String,
    pub note: String,
    pub resolved_alerts: usize,
}

#[derive(Debug, Serialize)]
pub struct DeviceAliasResult {
    pub source_ip: String,
    pub alias: String,
    pub note: String,
}

#[derive(Debug, Serialize)]
pub struct UpdateAlertResult {
    pub id: i64,
    pub status: String,
    pub host: String,
}

#[derive(Debug, Clone)]
pub struct SettingsPatch {
    pub alert_new_domain_window_hours: Option<u64>,
    pub alert_upload_threshold_bytes: Option<u64>,
    pub end_warmup_now: bool,
    pub retention_days: Option<u32>,
    pub max_db_size_mb: Option<u64>,
}

/// 在单事务内更新域名信任档案与备注；若标记为 `trusted`，自动关闭该域名下所有 `open` 告警。
pub fn update_domain_profile_in_tx(
    tx: &Transaction<'_>,
    host: &str,
    next_trust: Option<&str>,
    next_note: Option<&str>,
    now_ts: i64,
) -> Result<UpdateDomainProfileResult, AppError> {
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT trust_status, note FROM domain_profiles WHERE host = ?1",
            params![host],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;

    let (final_trust, final_note) = match existing {
        Some((cur_trust, cur_note)) => {
            let merged_trust = next_trust.unwrap_or(&cur_trust).to_string();
            let merged_note = next_note.unwrap_or(&cur_note).to_string();
            tx.execute(
                "UPDATE domain_profiles
                 SET trust_status = ?1, note = ?2, updated_at = ?3
                 WHERE host = ?4",
                params![merged_trust, merged_note, now_ts, host],
            )?;
            (merged_trust, merged_note)
        }
        None => {
            let init_trust = next_trust.unwrap_or("unknown").to_string();
            let init_note = next_note.unwrap_or("").to_string();
            tx.execute(
                "INSERT INTO domain_profiles (
                     host, first_seen_at, last_seen_at, first_source_ip, trust_status, note, updated_at
                 ) VALUES (?1, ?2, ?2, '', ?3, ?4, ?2)",
                params![host, now_ts, init_trust, init_note],
            )?;
            (init_trust, init_note)
        }
    };

    let resolved_alerts = if final_trust == "trusted" {
        tx.execute(
            "UPDATE alert_events
             SET status = 'resolved', updated_at = ?1
             WHERE host = ?2 AND status = 'open'",
            params![now_ts, host],
        )?
    } else {
        0
    };

    Ok(UpdateDomainProfileResult {
        host: host.to_string(),
        trust_status: final_trust,
        note: final_note,
        resolved_alerts,
    })
}

/// 在单事务内保存内网设备自定义备注名与补充说明。
pub fn upsert_device_alias_in_tx(
    tx: &Transaction<'_>,
    source_ip: &str,
    alias: &str,
    note_opt: Option<&str>,
    now_ts: i64,
) -> Result<DeviceAliasResult, AppError> {
    let existing_note: Option<String> = tx
        .query_row(
            "SELECT note FROM device_aliases WHERE source_ip = ?1",
            params![source_ip],
            |row| row.get(0),
        )
        .optional()?;

    let final_note = match note_opt {
        Some(raw_note) => raw_note.to_string(),
        None => existing_note.unwrap_or_default(),
    };

    tx.execute(
        "INSERT INTO device_aliases (source_ip, alias, note, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(source_ip) DO UPDATE SET
             alias = excluded.alias,
             note = excluded.note,
             updated_at = excluded.updated_at",
        params![source_ip, alias, final_note, now_ts],
    )?;

    Ok(DeviceAliasResult {
        source_ip: source_ip.to_string(),
        alias: alias.to_string(),
        note: final_note,
    })
}

/// 在单事务内处置面板告警状态（`resolved` / `ignored`），支持联动修改域名信任状态。
pub fn update_alert_in_tx(
    tx: &Transaction<'_>,
    alert_id: i64,
    next_status: &str,
    next_trust: Option<&str>,
    now_ts: i64,
) -> Result<UpdateAlertResult, AppError> {
    let host: String = tx
        .query_row(
            "SELECT host FROM alert_events WHERE id = ?1",
            params![alert_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| AppError::BadRequest(format!("告警事件 #{alert_id} 不存在")))?;

    tx.execute(
        "UPDATE alert_events SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![next_status, now_ts, alert_id],
    )?;

    if let Some(trust) = next_trust {
        update_domain_profile_in_tx(tx, &host, Some(trust), None, now_ts)?;
    }

    Ok(UpdateAlertResult {
        id: alert_id,
        status: next_status.to_string(),
        host,
    })
}

/// 在单事务内批量更新运行时设置项（含手动立即结束首次安装静默学习期）。
pub fn update_settings_in_tx(
    tx: &Transaction<'_>,
    patch: &SettingsPatch,
    now_ts: i64,
) -> Result<(), AppError> {
    let mut upsert_stmt = tx.prepare(
        "INSERT INTO app_settings (key, value, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET
             value = excluded.value,
             updated_at = excluded.updated_at",
    )?;

    if let Some(window_hours) = patch.alert_new_domain_window_hours {
        upsert_stmt.execute(params![
            SETTING_ALERT_WINDOW_HOURS,
            window_hours.to_string(),
            now_ts
        ])?;
    }
    if let Some(threshold_bytes) = patch.alert_upload_threshold_bytes {
        upsert_stmt.execute(params![
            SETTING_ALERT_THRESHOLD_BYTES,
            threshold_bytes.to_string(),
            now_ts
        ])?;
    }
    if let Some(retention_days) = patch.retention_days {
        upsert_stmt.execute(params![
            SETTING_RETENTION_DAYS,
            retention_days.to_string(),
            now_ts
        ])?;
    }
    if let Some(max_db_size_mb) = patch.max_db_size_mb {
        upsert_stmt.execute(params![
            SETTING_MAX_DB_SIZE_MB,
            max_db_size_mb.to_string(),
            now_ts
        ])?;
    }
    if patch.end_warmup_now {
        let ended_ts = now_ts.saturating_sub(1);
        let cur_warmup = read_setting_i64(tx, SETTING_ALERT_WARMUP_UNTIL_TS, 0);
        if cur_warmup > ended_ts {
            upsert_stmt.execute(params![
                SETTING_ALERT_WARMUP_UNTIL_TS,
                ended_ts.to_string(),
                now_ts
            ])?;
        }
    }

    Ok(())
}

/// 在单事务内将 Windows Agent 上报的本地端口进程信息回填至 `connection_logs`（兼容短连接与持续打开的长连接）。
pub fn backfill_agent_sockets_in_tx(
    tx: &Transaction<'_>,
    source_ip: &str,
    hints: &[AgentSocketHint],
) -> Result<usize, AppError> {
    if hints.is_empty() {
        return Ok(0);
    }

    // 使用 BETWEEN 区间谓词可直接命中复合索引 idx_conn_logs_src_port(source_ip, source_port, started_at) 第三列，
    // 同时约束 closed_at >= ts - 15 确保不会误改同一临时端口更早以前已关闭的旧连接。
    let mut stmt = tx.prepare(
        "UPDATE connection_logs
         SET process_name = ?1,
             process_path = ?2
         WHERE source_ip = ?3
           AND source_port = ?4
           AND started_at BETWEEN ?5 AND ?6
           AND closed_at >= ?7",
    )?;

    let mut updated_total = 0usize;
    for item in hints {
        let min_started = item.ts.saturating_sub(86_400);
        let max_started = item.ts.saturating_add(15);
        let min_closed = item.ts.saturating_sub(15);
        let rows = stmt.execute(params![
            item.process_name,
            item.process_path,
            source_ip,
            item.source_port as i64,
            min_started,
            max_started,
            min_closed,
        ])?;
        updated_total = updated_total.saturating_add(rows);
    }

    Ok(updated_total)
}
