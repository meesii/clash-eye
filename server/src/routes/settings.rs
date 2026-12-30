use axum::Json;
use axum::extract::State;
use chrono::Utc;
use serde::Deserialize;

use crate::error::{ApiJson, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::mutations::{self, SettingsPatch};
use crate::storage::queries::{self, SettingsData};

#[derive(Debug, Deserialize)]
pub struct UpdateSettingsRequest {
    pub alert_new_domain_window_hours: Option<u64>,
    pub alert_upload_threshold_bytes: Option<u64>,
    pub end_warmup_now: Option<bool>,
    pub retention_days: Option<u32>,
    pub max_db_size_mb: Option<u64>,
}

/// 读取当前运行时告警阈值、保留策略与 SQLite 磁盘及数据量指标。
pub async fn get_settings(
    State(state): State<AppState>,
) -> Result<Json<ApiResponse<SettingsData>>, AppError> {
    let db_size_bytes = state.storage.total_disk_bytes();
    let cfg = state.config.clone();
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| queries::query_settings(conn, &cfg, db_size_bytes, now_ts))
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 在线更新告警窗口、上传阈值、保留天数、磁盘硬水位或立即结束学习期。
pub async fn update_settings(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<UpdateSettingsRequest>,
) -> Result<Json<ApiResponse<SettingsData>>, AppError> {
    if let Some(hours) = req.alert_new_domain_window_hours
        && !(1..=8760).contains(&hours)
    {
        return Err(AppError::BadRequest(
            "alert_new_domain_window_hours 必须在 1 到 8760 小时之间".to_string(),
        ));
    }
    if let Some(threshold) = req.alert_upload_threshold_bytes
        && threshold == 0
    {
        return Err(AppError::BadRequest(
            "alert_upload_threshold_bytes 必须大于 0".to_string(),
        ));
    }
    if let Some(days) = req.retention_days
        && !(1..=3650).contains(&days)
    {
        return Err(AppError::BadRequest(
            "retention_days 必须在 1 到 3650 天之间".to_string(),
        ));
    }
    if let Some(max_mb) = req.max_db_size_mb
        && max_mb < 64
    {
        return Err(AppError::BadRequest(
            "max_db_size_mb 不能小于 64 MB".to_string(),
        ));
    }

    let patch = SettingsPatch {
        alert_new_domain_window_hours: req.alert_new_domain_window_hours,
        alert_upload_threshold_bytes: req.alert_upload_threshold_bytes,
        end_warmup_now: req.end_warmup_now.unwrap_or(false),
        retention_days: req.retention_days,
        max_db_size_mb: req.max_db_size_mb,
    };

    let now_ts = Utc::now().timestamp();
    state
        .storage
        .write_tx(move |tx| mutations::update_settings_in_tx(tx, &patch, now_ts))
        .await?;

    let db_size_bytes = state.storage.total_disk_bytes();
    let cfg = state.config.clone();
    let updated = state
        .storage
        .query(move |conn| queries::query_settings(conn, &cfg, db_size_bytes, now_ts))
        .await?;

    Ok(ApiResponse::ok(updated))
}
