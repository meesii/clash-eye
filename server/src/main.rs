mod auth;
mod collector;
mod config;
mod detector;
mod error;
mod geo_coords;
mod geoip;
mod mihomo;
mod routes;
mod storage;

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

use crate::auth::AuthManager;
use crate::collector::conn_stream::spawn_connections_collector;
use crate::collector::log_stream::spawn_logs_collector;
use crate::collector::writer::spawn_batch_writer;
use crate::collector::{CollectorRuntimeState, ShortConnDedupTracker};
use crate::config::AppConfig;
use crate::geoip::GeoIpService;
use crate::mihomo::client::MihomoClient;
use crate::mihomo::provider_map::ProviderMapCache;
use crate::routes::{AppState, build_router};
use crate::storage::StorageManager;
use crate::storage::retention::spawn_retention_worker;

#[tokio::main]
async fn main() -> Result<()> {
    init_tracing();

    let config = Arc::new(AppConfig::load()?);
    tracing::info!(
        listen = %config.server.listen,
        mihomo_url = %config.mihomo.api_url,
        db_path = %config.storage.db_path,
        "clash-eye 正在启动"
    );

    let storage = StorageManager::init(&config)?;
    let auth = AuthManager::init(&config)?;
    let geoip = GeoIpService::init(Path::new(&config.storage.db_path));
    let mihomo_client = MihomoClient::new(&config.mihomo)?;
    let provider_map = ProviderMapCache::new();

    match mihomo_client.get_version().await {
        Ok(ver) => {
            tracing::info!(mihomo_version = %ver.version, meta = ver.meta, "已连通 Mihomo API");
        }
        Err(err) => {
            tracing::warn!(error = %err, "启动时探测 Mihomo /version 失败，后台将继续自动重连");
        }
    }

    match provider_map.sync_once(&mihomo_client).await {
        Ok((prov_count, node_count)) => {
            tracing::info!(
                providers = prov_count,
                nodes = node_count,
                "已完成初始节点订阅归属映射"
            );
        }
        Err(err) => {
            tracing::warn!(error = %err, "启动时同步 /providers/proxies 失败，后台将继续定时重试");
        }
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let writer_handle = spawn_batch_writer(
        storage.clone(),
        config.storage.flush_interval_secs,
        shutdown_rx.clone(),
    )?;

    let provider_task = provider_map.clone().spawn_sync_worker(
        mihomo_client.clone(),
        config.mihomo.provider_sync_secs,
        shutdown_rx.clone(),
    );

    let retention_task = spawn_retention_worker(
        storage.clone(),
        config.storage.retention_days,
        config.storage.max_db_size_mb,
        shutdown_rx.clone(),
    );

    let dedup_tracker = ShortConnDedupTracker::new();
    let collector_state = CollectorRuntimeState::new();

    let conn_task = spawn_connections_collector(
        mihomo_client.clone(),
        provider_map.clone(),
        dedup_tracker.clone(),
        collector_state.clone(),
        writer_handle.tx.clone(),
        shutdown_rx.clone(),
    );

    let log_task = spawn_logs_collector(
        mihomo_client.clone(),
        provider_map.clone(),
        dedup_tracker,
        collector_state.clone(),
        writer_handle.tx.clone(),
        shutdown_rx,
    );

    let app_state = AppState {
        config: config.clone(),
        auth,
        geoip,
        storage,
        mihomo_client,
        provider_map,
        collector_state,
    };

    let router = build_router(app_state);
    let listener = TcpListener::bind(&config.server.listen)
        .await
        .with_context(|| format!("监听端口失败: {}", config.server.listen))?;
    tracing::info!(listen = %config.server.listen, "HTTP 服务已就绪");

    axum::serve(listener, router)
        .with_graceful_shutdown(wait_for_shutdown_signal(shutdown_tx))
        .await
        .context("HTTP 服务运行异常")?;

    let _ = tokio::join!(conn_task, log_task, provider_task, retention_task);
    writer_handle.shutdown().await;
    tracing::info!("clash-eye 已完成缓冲刷盘并安全退出");
    Ok(())
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("clash_eye=info,tower_http=warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();
}

async fn wait_for_shutdown_signal(shutdown_tx: watch::Sender<bool>) {
    if let Err(err) = tokio::signal::ctrl_c().await {
        tracing::error!(error = %err, "监听退出信号失败");
    }
    tracing::info!("收到退出信号，正在优雅关闭采集流并刷写内存缓冲...");
    let _ = shutdown_tx.send(true);
}
