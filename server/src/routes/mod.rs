pub mod agent;
pub mod alerts;
pub mod auth;
pub mod devices;
pub mod domains;
pub mod live;
pub mod overview;
pub mod providers;
pub mod settings;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use rust_embed::RustEmbed;
use serde::Serialize;

use crate::auth::{AuthManager, require_session_auth};
use crate::collector::CollectorRuntimeState;
use crate::config::AppConfig;
use crate::error::{ApiResponse, AppError};
use crate::geoip::GeoIpService;
use crate::mihomo::client::MihomoClient;
use crate::mihomo::provider_map::ProviderMapCache;
use crate::storage::StorageManager;

#[derive(RustEmbed)]
#[folder = "web/dist"]
struct WebAssets;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub auth: AuthManager,
    pub geoip: GeoIpService,
    pub storage: StorageManager,
    pub mihomo_client: MihomoClient,
    pub provider_map: ProviderMapCache,
    pub collector_state: CollectorRuntimeState,
}

#[derive(Debug, Serialize)]
pub struct HealthPayload {
    pub version: &'static str,
    pub conn_ws_online: bool,
    pub log_ws_online: bool,
    pub last_snapshot_at: i64,
    pub active_client_count: usize,
    pub active_tunnel_count: usize,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub tunnel_upload_speed_bps: u64,
    pub tunnel_download_speed_bps: u64,
    pub providers: Vec<String>,
    pub mapped_nodes: usize,
    pub db_size_bytes: u64,
}

/// 装配 `/api/v1` REST 路由、会话认证中间件及 `rust-embed` 静态前端 SPA 托管。
pub fn build_router(state: AppState) -> Router {
    let api_v1 = Router::new()
        .route("/health", get(get_health))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/session", get(auth::get_session))
        .route("/agent/sockets", post(agent::report_sockets))
        .route("/overview", get(overview::get_overview))
        .route("/domains", get(domains::list_domains))
        .route("/domains/{host}/detail", get(domains::get_domain_detail))
        .route(
            "/domains/{host}/connections",
            get(domains::list_domain_connections),
        )
        .route(
            "/domains/{host}/profile",
            patch(domains::update_domain_profile),
        )
        .route("/devices", get(devices::list_devices))
        .route("/devices/{ip}/detail", get(devices::get_device_detail))
        .route(
            "/devices/{ip}/connections",
            get(devices::list_device_connections),
        )
        .route("/devices/{ip}/alias", put(devices::update_device_alias))
        .route("/providers", get(providers::get_providers))
        .route("/nodes", get(providers::get_nodes))
        .route("/live/connections", get(live::list_live_connections))
        .route("/live/globe", get(live::get_live_globe))
        .route(
            "/live/connections/{conn_id}",
            delete(live::close_live_connection),
        )
        .route("/live/disconnect-host", post(live::disconnect_host))
        .route("/alerts", get(alerts::list_alerts))
        .route("/alerts/{id}", patch(alerts::update_alert))
        .route(
            "/settings",
            get(settings::get_settings).put(settings::update_settings),
        )
        .fallback(api_not_found)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_session_auth,
        ));

    Router::new()
        .nest("/api/v1", api_v1)
        .fallback(serve_web_asset)
        .with_state(state)
}

async fn get_health(State(state): State<AppState>) -> Json<ApiResponse<HealthPayload>> {
    let snap = state.collector_state.read_snapshot();
    let (providers, mapped_nodes, _) = state.provider_map.snapshot_summary();
    ApiResponse::ok(HealthPayload {
        version: env!("CARGO_PKG_VERSION"),
        conn_ws_online: snap.conn_ws_online,
        log_ws_online: snap.log_ws_online,
        last_snapshot_at: snap.last_snapshot_at,
        active_client_count: snap.active_client_count,
        active_tunnel_count: snap.active_tunnel_count,
        upload_speed_bps: snap.upload_speed_bps,
        download_speed_bps: snap.download_speed_bps,
        tunnel_upload_speed_bps: snap.tunnel_upload_speed_bps,
        tunnel_download_speed_bps: snap.tunnel_download_speed_bps,
        providers,
        mapped_nodes,
        db_size_bytes: state.storage.total_disk_bytes(),
    })
}

async fn api_not_found(uri: Uri) -> Response {
    AppError::NotFound(uri.path().to_string()).into_response()
}

async fn serve_web_asset(uri: Uri) -> Response {
    let raw_path = uri.path();
    if raw_path == "/api" || raw_path.starts_with("/api/") {
        return AppError::NotFound(raw_path.to_string()).into_response();
    }

    let clean_path = raw_path.trim_start_matches('/');
    if !clean_path.is_empty()
        && clean_path != "index.html"
        && let Some(asset) = WebAssets::get(clean_path)
    {
        let mime = mime_guess::from_path(clean_path).first_or_octet_stream();
        let cache_control =
            if clean_path.starts_with("assets/") || clean_path.starts_with("flags/") {
                "public, max-age=31536000, immutable"
            } else if clean_path.ends_with(".html") {
                "no-cache"
            } else {
                "public, max-age=3600"
            };
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime.as_ref().to_string()),
                (header::CACHE_CONTROL, cache_control.to_string()),
            ],
            asset.data,
        )
            .into_response();
    }

    if let Some(index_asset) = WebAssets::get("index.html") {
        (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    "text/html; charset=utf-8".to_string(),
                ),
                (header::CACHE_CONTROL, "no-cache".to_string()),
            ],
            index_asset.data,
        )
            .into_response()
    } else {
        (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    "text/plain; charset=utf-8".to_string(),
                ),
                (header::CACHE_CONTROL, "no-cache".to_string()),
            ],
            "clash-eye: 前端静态资源尚未构建（请先在 web/ 目录执行构建产出 web/dist/index.html）",
        )
            .into_response()
    }
}
