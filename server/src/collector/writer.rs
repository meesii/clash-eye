use std::collections::HashMap;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use rusqlite::{Connection, params};
use tokio::sync::{mpsc, oneshot, watch};

use crate::collector::{CaptureSource, ConnKind};
use crate::detector::new_domain::evaluate_uploaded_hosts_in_tx;
use crate::storage::StorageManager;

const FLUSH_ITEM_THRESHOLD: usize = 500;
const WRITER_CHANNEL_CAPACITY: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HourlyKey {
    pub hour_ts: i64,
    pub conn_kind: ConnKind,
    pub source_ip: String,
    pub host: String,
    pub provider_name: String,
    pub node_name: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HourlyAccum {
    pub req_count: u64,
    pub upload_bytes: u64,
    pub download_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct HourlyDelta {
    pub key: HourlyKey,
    pub req_count: u64,
    pub upload_bytes: u64,
    pub download_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct ClosedConnRecord {
    pub conn_id: String,
    pub conn_kind: ConnKind,
    pub capture_source: CaptureSource,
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
}

#[derive(Debug, Clone)]
pub struct DomainTouch {
    pub host: String,
    pub source_ip: String,
    pub dst_ip: String,
    pub seen_at: i64,
    pub had_upload: bool,
}

#[derive(Debug, Default, Clone)]
pub struct CollectorBatch {
    pub hourly_deltas: Vec<HourlyDelta>,
    pub closed_logs: Vec<ClosedConnRecord>,
    pub domain_touches: Vec<DomainTouch>,
}

impl CollectorBatch {
    pub fn is_empty(&self) -> bool {
        self.hourly_deltas.is_empty()
            && self.closed_logs.is_empty()
            && self.domain_touches.is_empty()
    }
}

pub enum WriterCommand {
    ApplyBatch(CollectorBatch),
    TickFlush,
    Shutdown(oneshot::Sender<()>),
}

#[derive(Debug, Clone)]
struct DomainBufferEntry {
    first_seen_at: i64,
    last_seen_at: i64,
    first_source_ip: String,
    last_dst_ip: String,
    had_upload: bool,
}

#[derive(Default)]
struct WriterBuffer {
    hourly: HashMap<HourlyKey, HourlyAccum>,
    logs: Vec<ClosedConnRecord>,
    domains: HashMap<String, DomainBufferEntry>,
}

impl WriterBuffer {
    fn pending_len(&self) -> usize {
        self.hourly.len() + self.logs.len()
    }

    fn is_empty(&self) -> bool {
        self.hourly.is_empty() && self.logs.is_empty() && self.domains.is_empty()
    }

    fn ingest(&mut self, batch: CollectorBatch) {
        for delta in batch.hourly_deltas {
            let entry = self.hourly.entry(delta.key).or_default();
            entry.req_count = entry.req_count.saturating_add(delta.req_count);
            entry.upload_bytes = entry.upload_bytes.saturating_add(delta.upload_bytes);
            entry.download_bytes = entry.download_bytes.saturating_add(delta.download_bytes);
        }

        self.logs.extend(batch.closed_logs);

        for touch in batch.domain_touches {
            if touch.host.is_empty() {
                continue;
            }
            self.domains
                .entry(touch.host)
                .and_modify(|existing| {
                    if touch.seen_at < existing.first_seen_at {
                        existing.first_seen_at = touch.seen_at;
                        if !touch.source_ip.is_empty() {
                            existing.first_source_ip = touch.source_ip.clone();
                        }
                    }
                    if touch.seen_at >= existing.last_seen_at {
                        existing.last_seen_at = touch.seen_at;
                        if !touch.dst_ip.is_empty() {
                            existing.last_dst_ip = touch.dst_ip.clone();
                        }
                    } else if existing.last_dst_ip.is_empty() && !touch.dst_ip.is_empty() {
                        existing.last_dst_ip = touch.dst_ip.clone();
                    }
                    existing.had_upload |= touch.had_upload;
                })
                .or_insert(DomainBufferEntry {
                    first_seen_at: touch.seen_at,
                    last_seen_at: touch.seen_at,
                    first_source_ip: touch.source_ip,
                    last_dst_ip: touch.dst_ip,
                    had_upload: touch.had_upload,
                });
        }
    }
}

pub struct BatchWriterHandle {
    pub tx: mpsc::Sender<WriterCommand>,
    ticker_task: tokio::task::JoinHandle<()>,
    thread_handle: Option<thread::JoinHandle<()>>,
}

impl BatchWriterHandle {
    /// 优雅停止定时刷盘协程并阻塞等待所有残余内存缓冲落盘完毕。
    pub async fn shutdown(mut self) {
        self.ticker_task.abort();
        let (ack_tx, ack_rx) = oneshot::channel();
        if self.tx.send(WriterCommand::Shutdown(ack_tx)).await.is_ok() {
            let _ = ack_rx.await;
        }
        drop(self.tx);
        if let Some(handle) = self.thread_handle.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = handle.join();
            })
            .await;
        }
    }
}

/// 启动独立单写线程：按 5 秒周期或满 500 条缓冲开启单个 SQLite WAL 事务批量提交。
pub fn spawn_batch_writer(
    storage: StorageManager,
    flush_interval_secs: u64,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<BatchWriterHandle> {
    let conn = storage.open_write_conn()?;
    let (tx, rx) = mpsc::channel::<WriterCommand>(WRITER_CHANNEL_CAPACITY);

    let thread_handle = thread::Builder::new()
        .name("clash-eye-sqlite-writer".to_string())
        .spawn(move || run_writer_loop(conn, rx))?;

    let tick_tx = tx.clone();
    let interval_secs = flush_interval_secs.max(1);
    let ticker_task = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs));
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if tick_tx.send(WriterCommand::TickFlush).await.is_err() {
                        break;
                    }
                }
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
            }
        }
    });

    Ok(BatchWriterHandle {
        tx,
        ticker_task,
        thread_handle: Some(thread_handle),
    })
}

fn run_writer_loop(mut conn: Connection, mut rx: mpsc::Receiver<WriterCommand>) {
    let mut buffer = WriterBuffer::default();

    while let Some(cmd) = rx.blocking_recv() {
        match cmd {
            WriterCommand::ApplyBatch(batch) => {
                buffer.ingest(batch);
                if buffer.pending_len() >= FLUSH_ITEM_THRESHOLD
                    && let Err(err) = flush_buffer_tx(&mut conn, &mut buffer)
                {
                    tracing::error!(error = %err, "达到条数阈值触发 SQLite 批量刷盘失败");
                }
            }
            WriterCommand::TickFlush => {
                if !buffer.is_empty()
                    && let Err(err) = flush_buffer_tx(&mut conn, &mut buffer)
                {
                    tracing::error!(error = %err, "周期触发 SQLite 批量刷盘失败");
                }
            }
            WriterCommand::Shutdown(ack_tx) => {
                while let Ok(queued_cmd) = rx.try_recv() {
                    if let WriterCommand::ApplyBatch(batch) = queued_cmd {
                        buffer.ingest(batch);
                    }
                }
                if !buffer.is_empty()
                    && let Err(err) = flush_buffer_tx(&mut conn, &mut buffer)
                {
                    tracing::error!(error = %err, "退出前最终 SQLite 刷盘失败");
                }
                let _ = ack_tx.send(());
                return;
            }
        }
    }

    if !buffer.is_empty()
        && let Err(err) = flush_buffer_tx(&mut conn, &mut buffer)
    {
        tracing::error!(error = %err, "通道关闭时最终 SQLite 刷盘失败");
    }
}

fn flush_buffer_tx(conn: &mut Connection, buffer: &mut WriterBuffer) -> Result<()> {
    let now_ts = Utc::now().timestamp();
    let tx = conn.transaction()?;

    if !buffer.hourly.is_empty() {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO hourly_stats (
                 hour_ts, conn_kind, source_ip, host, provider_name, node_name,
                 req_count, upload_bytes, download_bytes
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(hour_ts, conn_kind, source_ip, host, provider_name, node_name)
             DO UPDATE SET
                 req_count = hourly_stats.req_count + excluded.req_count,
                 upload_bytes = hourly_stats.upload_bytes + excluded.upload_bytes,
                 download_bytes = hourly_stats.download_bytes + excluded.download_bytes",
        )?;

        for (key, accum) in &buffer.hourly {
            stmt.execute(params![
                key.hour_ts,
                key.conn_kind.as_str(),
                key.source_ip,
                key.host,
                key.provider_name,
                key.node_name,
                accum.req_count as i64,
                accum.upload_bytes as i64,
                accum.download_bytes as i64,
            ])?;
        }
    }

    if !buffer.logs.is_empty() {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO connection_logs (
                 conn_id, conn_kind, capture_source, source_ip, source_port,
                 host, dst_ip, dst_port, network, rule, rule_payload,
                 group_name, node_name, provider_name,
                 upload_bytes, download_bytes, started_at, closed_at,
                 process_name, process_path
             ) VALUES (
                 ?1, ?2, ?3, ?4, ?5,
                 ?6, ?7, ?8, ?9, ?10, ?11,
                 ?12, ?13, ?14,
                 ?15, ?16, ?17, ?18,
                 ?19, ?20
             )",
        )?;

        for record in &buffer.logs {
            stmt.execute(params![
                record.conn_id,
                record.conn_kind.as_str(),
                record.capture_source.as_str(),
                record.source_ip,
                record.source_port as i64,
                record.host,
                record.dst_ip,
                record.dst_port as i64,
                record.network,
                record.rule,
                record.rule_payload,
                record.group_name,
                record.node_name,
                record.provider_name,
                record.upload_bytes as i64,
                record.download_bytes as i64,
                record.started_at,
                record.closed_at,
                record.process_name,
                record.process_path,
            ])?;
        }
    }

    let mut uploaded_hosts = Vec::new();
    if !buffer.domains.is_empty() {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO domain_profiles (
                 host, first_seen_at, last_seen_at, first_source_ip, last_dst_ip, trust_status, note, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'unknown', '', ?6)
             ON CONFLICT(host) DO UPDATE SET
                 first_seen_at = MIN(domain_profiles.first_seen_at, excluded.first_seen_at),
                 last_seen_at = MAX(domain_profiles.last_seen_at, excluded.last_seen_at),
                 first_source_ip = CASE
                     WHEN domain_profiles.first_source_ip = '' THEN excluded.first_source_ip
                     ELSE domain_profiles.first_source_ip
                 END,
                 last_dst_ip = CASE
                     WHEN excluded.last_dst_ip != '' THEN excluded.last_dst_ip
                     ELSE domain_profiles.last_dst_ip
                 END,
                 updated_at = excluded.updated_at",
        )?;

        for (host, entry) in &buffer.domains {
            stmt.execute(params![
                host,
                entry.first_seen_at,
                entry.last_seen_at,
                entry.first_source_ip,
                entry.last_dst_ip,
                now_ts,
            ])?;
            if entry.had_upload {
                uploaded_hosts.push(host.clone());
            }
        }
    }

    if !uploaded_hosts.is_empty() {
        evaluate_uploaded_hosts_in_tx(&tx, &uploaded_hosts, now_ts)?;
    }

    tx.commit()?;

    tracing::debug!(
        hourly_rows = buffer.hourly.len(),
        log_rows = buffer.logs.len(),
        domains = buffer.domains.len(),
        "已完成单事务批量刷盘"
    );

    buffer.hourly.clear();
    buffer.logs.clear();
    buffer.domains.clear();
    Ok(())
}
