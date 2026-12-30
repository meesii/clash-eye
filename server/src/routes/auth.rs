use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::auth::AuthManager;
use crate::error::{ApiJson, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::queries;

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct SessionInfo {
    pub authenticated: bool,
    pub version: &'static str,
    pub conn_ws_online: bool,
    pub log_ws_online: bool,
    pub open_alert_count: u64,
}

#[derive(Debug, Serialize)]
pub struct LogoutPayload {
    pub logged_out: bool,
}

/// 校验独立登录密码并签发 30 天 `HttpOnly` 签名会话 Cookie。
pub async fn login(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<LoginRequest>,
) -> Result<impl IntoResponse, AppError> {
    if !AuthManager::verify_secret_constant_time(&req.password, &state.config.server.password) {
        return Err(AppError::Unauthorized("密码错误".to_string()));
    }

    let now_ts = Utc::now().timestamp();
    let set_cookie = state.auth.build_login_set_cookie(now_ts);
    let open_alert_count = state.storage.query(queries::count_open_alerts).await?;
    let snap = state.collector_state.read_snapshot();

    let payload = SessionInfo {
        authenticated: true,
        version: env!("CARGO_PKG_VERSION"),
        conn_ws_online: snap.conn_ws_online,
        log_ws_online: snap.log_ws_online,
        open_alert_count,
    };

    Ok(([(header::SET_COOKIE, set_cookie)], ApiResponse::ok(payload)))
}

/// 清除浏览器会话 Cookie。
pub async fn logout() -> impl IntoResponse {
    let clear_cookie = AuthManager::build_logout_set_cookie();
    (
        [(header::SET_COOKIE, clear_cookie)],
        ApiResponse::ok(LogoutPayload { logged_out: true }),
    )
}

/// 查询当前会话登录态与采集器在线摘要（未登录时亦始终返回 HTTP 200）。
pub async fn get_session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ApiResponse<SessionInfo>>, AppError> {
    let authenticated = state.auth.is_authenticated(&headers);
    let open_alert_count = if authenticated {
        state.storage.query(queries::count_open_alerts).await?
    } else {
        0
    };
    let snap = state.collector_state.read_snapshot();

    Ok(ApiResponse::ok(SessionInfo {
        authenticated,
        version: env!("CARGO_PKG_VERSION"),
        conn_ws_online: snap.conn_ws_online,
        log_ws_online: snap.log_ws_online,
        open_alert_count,
    }))
}
