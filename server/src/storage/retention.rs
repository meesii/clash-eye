use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, params};
use tokio::sync::watch;

use crate::storage::StorageManager;
use crate::storage::schema::{
    SETTING_MAX_DB_SIZE_MB, SETTING_RETENTION_DAYS, read_setting_i64,
};

const DELETE_BATCH_ROWS: i64 = 20_000;
const CHECK_INTERVAL_SECS: u64 = 3600;
const MAX_SIZE_TRIM_ROUNDS: usize = 64;

#[derive(Debug, Default, Clone, Copy)]
pub struct RetentionReport {
    pub expired_deleted: usize,
    pub size_deleted: usize,
    pub disk_bytes_after: u64,
}

/// 启动每小时一次的滚动清理协程，双重约束天数上限与 8 GB 硬水位（含 WAL/SHM <= 10 GB）。
pub fn spawn_retention_worker(
    storage: StorageManager,
    default_retention_days: u32,
    default_max_db_size_mb: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(CHECK_INTERVAL_SECS));
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    let storage_cloned = storage.clone();
                    let run_res = tokio::task::spawn_blocking(move || {
                        run_retention_once(
                            &storage_cloned,
                            default_retention_days,
                            default_max_db_size_mb,
                        )
                    })
                    .await;

                    match run_res {
                        Ok(Ok(report)) => {
                            if report.expired_deleted > 0 || report.size_deleted > 0 {
                                tracing::info!(
                                    expired_deleted = report.expired_deleted,
                                    size_deleted = report.size_deleted,
                                    disk_mb = report.disk_bytes_after / (1024 * 1024),
                                    "已完成 connection_logs 滚动清理"
                                );
                            }
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(error = %err, "执行 connection_logs 滚动清理失败");
                        }
                        Err(join_err) => {
                            tracing::warn!(error = %join_err, "滚动清理任务线程异常");
                        }
                    }
                }
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    })
}

/// 执行单次过期明细清理与磁盘硬水位淘汰（永不删除 `hourly_stats` 与 `domain_profiles`）。
pub fn run_retention_once(
    storage: &StorageManager,
    default_retention_days: u32,
    default_max_db_size_mb: u64,
) -> Result<RetentionReport> {
    let conn = storage.open_write_conn()?;
    let retention_days = read_setting_i64(
        &conn,
        SETTING_RETENTION_DAYS,
        default_retention_days as i64,
    )
    .max(1);
    let max_db_size_mb = read_setting_i64(
        &conn,
        SETTING_MAX_DB_SIZE_MB,
        default_max_db_size_mb as i64,
    )
    .max(64) as u64;

    let cutoff_ts = Utc::now().timestamp() - retention_days * 86_400;
    let mut expired_deleted = 0usize;

    loop {
        let deleted = delete_expired_batch(&conn, cutoff_ts, DELETE_BATCH_ROWS)?;
        expired_deleted += deleted;
        if (deleted as i64) < DELETE_BATCH_ROWS {
            break;
        }
    }

    if expired_deleted > 0 {
        reclaim_disk_pages(&conn)?;
    }

    let hard_cap_bytes = max_db_size_mb.saturating_mul(1024 * 1024);
    // 触发 8.0 GB 硬水位时回落至 90%（7.2 GB），避免频繁在临界线抖动。
    let target_bytes = hard_cap_bytes.saturating_mul(9) / 10;
    let mut size_deleted = 0usize;

    if storage.total_disk_bytes() > hard_cap_bytes {
        for _ in 0..MAX_SIZE_TRIM_ROUNDS {
            if storage.total_disk_bytes() <= target_bytes {
                break;
            }
            let deleted = delete_oldest_batch(&conn, DELETE_BATCH_ROWS)?;
            if deleted == 0 {
                reclaim_disk_pages(&conn)?;
                break;
            }
            size_deleted += deleted;
            reclaim_disk_pages(&conn)?;
        }
    }

    Ok(RetentionReport {
        expired_deleted,
        size_deleted,
        disk_bytes_after: storage.total_disk_bytes(),
    })
}

fn delete_expired_batch(conn: &Connection, cutoff_ts: i64, batch_limit: i64) -> Result<usize> {
    let deleted = conn.execute(
        "DELETE FROM connection_logs
         WHERE id IN (
             SELECT id FROM connection_logs
             WHERE closed_at < ?1
             ORDER BY closed_at ASC
             LIMIT ?2
         )",
        params![cutoff_ts, batch_limit],
    )?;
    Ok(deleted)
}

fn delete_oldest_batch(conn: &Connection, batch_limit: i64) -> Result<usize> {
    let deleted = conn.execute(
        "DELETE FROM connection_logs
         WHERE id IN (
             SELECT id FROM connection_logs
             ORDER BY closed_at ASC
             LIMIT ?1
         )",
        params![batch_limit],
    )?;
    Ok(deleted)
}

fn reclaim_disk_pages(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA incremental_vacuum;
         PRAGMA wal_checkpoint(TRUNCATE);",
    )?;
    Ok(())
}
