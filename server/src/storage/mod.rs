pub mod mutations;
pub mod queries;
pub mod retention;
pub mod schema;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, Transaction};

use crate::config::AppConfig;
use crate::error::AppError;

#[derive(Debug, Clone)]
pub struct StorageManager {
    db_path: PathBuf,
}

impl StorageManager {
    /// 初始化数据库父目录、开启 WAL 与增量回收，并完成表结构与默认参数建库。
    pub fn init(config: &AppConfig) -> Result<Self> {
        let db_path = PathBuf::from(&config.storage.db_path);
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("创建数据库目录失败: {}", parent.display()))?;
        }

        let manager = Self { db_path };
        let conn = manager.open_write_conn()?;
        schema::initialize_schema(&conn, config)?;
        Ok(manager)
    }

    /// 打开带 WAL 与页缓存调优的读写连接。
    pub fn open_write_conn(&self) -> Result<Connection> {
        let conn = Connection::open(&self.db_path)
            .with_context(|| format!("打开 SQLite 写连接失败: {}", self.db_path.display()))?;
        apply_common_pragmas(&conn, false)?;
        Ok(conn)
    }

    /// 打开只读查询连接（供 HTTP API 并发查询使用，由 SQLite 引擎强制保证读取零副作用）。
    pub fn open_read_conn(&self) -> Result<Connection> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&self.db_path, flags)
            .with_context(|| format!("打开 SQLite 只读连接失败: {}", self.db_path.display()))?;
        apply_common_pragmas(&conn, true)?;
        Ok(conn)
    }

    /// 在阻塞线程池中打开只读连接执行查询，避免阻塞 Tokio 异步工作线程。
    pub async fn query<T, F>(&self, func: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, AppError> + Send + 'static,
    {
        let storage = self.clone();
        tokio::task::spawn_blocking(move || {
            let conn = storage.open_read_conn()?;
            func(&conn)
        })
        .await
        .map_err(|err| AppError::Internal(anyhow::anyhow!("数据库只读查询线程异常: {err}")))?
    }

    /// 在阻塞线程池中打开读写连接并开启单个事务执行低频管理写入。
    pub async fn write_tx<T, F>(&self, func: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T, AppError> + Send + 'static,
    {
        let storage = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = storage.open_write_conn()?;
            let tx = conn.transaction()?;
            let result = func(&tx)?;
            tx.commit()?;
            Ok(result)
        })
        .await
        .map_err(|err| AppError::Internal(anyhow::anyhow!("数据库写事务线程异常: {err}")))?
    }

    /// 统计主库及 `-wal` / `-shm` 附属文件的磁盘总字节数。
    pub fn total_disk_bytes(&self) -> u64 {
        let base = self.db_path.as_os_str().to_string_lossy();
        let wal_path = PathBuf::from(format!("{base}-wal"));
        let shm_path = PathBuf::from(format!("{base}-shm"));

        file_len_or_zero(&self.db_path)
            .saturating_add(file_len_or_zero(&wal_path))
            .saturating_add(file_len_or_zero(&shm_path))
    }
}

fn apply_common_pragmas(conn: &Connection, read_only: bool) -> Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    if read_only {
        conn.execute_batch(
            "PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16000;",
        )?;
    } else {
        // 首次建库必须在建表前设置 auto_vacuum = INCREMENTAL，后续 incremental_vacuum 才能原地收缩文件体积。
        let page_count: i64 = conn.query_row("PRAGMA page_count;", [], |row| row.get(0))?;
        if page_count == 0 {
            conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
        }
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -32000;
             PRAGMA foreign_keys = ON;",
        )?;
    }
    Ok(())
}

fn file_len_or_zero(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}
