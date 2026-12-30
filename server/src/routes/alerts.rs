use axum::Json;
use axum::extract::State;
use chrono::Utc;
use serde::Deserialize;

use crate::error::{ApiJson, ApiPath, ApiQuery, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::mutations::{self, UpdateAlertResult};
use crate::storage::queries::{self, AlertListData};

#[derive(Debug, Deserialize)]
pub struct AlertsQuery {
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateAlertRequest {
    pub status: String,
    pub trust_status: Option<String>,
}

/// 获取面板内新域名上传告警事件列表及未读 `open` 总数。
pub async fn list_alerts(
    State(state): State<AppState>,
    ApiQuery(params): ApiQuery<AlertsQuery>,
) -> Result<Json<ApiResponse<AlertListData>>, AppError> {
    let only_open = match params
        .status
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
    {
        None | Some("open") => true,
        Some("all") => false,
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "不支持的告警状态筛选: {other}（允许 open|all）"
            )));
        }
    };

    let geoip = state.geoip.clone();
    let data = state
        .storage
        .query(move |conn| queries::query_alerts(conn, &geoip, only_open))
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 更新单条告警处置状态（`resolved` / `ignored`），并可选联动标记对应域名的信任状态。
pub async fn update_alert(
    State(state): State<AppState>,
    ApiPath(alert_id): ApiPath<i64>,
    ApiJson(req): ApiJson<UpdateAlertRequest>,
) -> Result<Json<ApiResponse<UpdateAlertResult>>, AppError> {
    let next_status = req.status.trim().to_string();
    if !matches!(next_status.as_str(), "resolved" | "ignored") {
        return Err(AppError::BadRequest(format!(
            "非法的告警目标状态: {next_status}（允许 resolved|ignored）"
        )));
    }

    let next_trust = match req.trust_status {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if matches!(trimmed, "trusted" | "suspicious") {
                Some(trimmed.to_string())
            } else {
                return Err(AppError::BadRequest(format!(
                    "非法的联动 trust_status: {trimmed}（允许 trusted|suspicious）"
                )));
            }
        }
        None => None,
    };

    let now_ts = Utc::now().timestamp();
    let result = state
        .storage
        .write_tx(move |tx| {
            mutations::update_alert_in_tx(
                tx,
                alert_id,
                &next_status,
                next_trust.as_deref(),
                now_ts,
            )
        })
        .await?;

    Ok(ApiResponse::ok(result))
}
