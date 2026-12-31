use axum::Json;
use axum::extract::State;
use chrono::Utc;
use serde::Deserialize;

use crate::error::{ApiJson, ApiPath, ApiQuery, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::mutations::{self, DeviceAliasResult};
use crate::storage::queries::{
    self, ConnLogSort, DeviceDetailData, DeviceListData, PaginatedConnectionLogs, TimeRange,
};

#[derive(Debug, Deserialize)]
pub struct DevicesQuery {
    pub range: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeviceConnectionsQuery {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
    pub sort_by: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateDeviceAliasRequest {
    pub alias: String,
    pub note: Option<String>,
}

/// 查询所有活跃内网设备流量排行与凌晨（01:00–05:59）静默上传汇总。
pub async fn list_devices(
    State(state): State<AppState>,
    ApiQuery(params): ApiQuery<DevicesQuery>,
) -> Result<Json<ApiResponse<DeviceListData>>, AppError> {
    let range = TimeRange::parse_devices(params.range.as_deref())?;
    let snap = state.collector_state.read_snapshot();
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| queries::query_device_list(conn, range, now_ts, &snap))
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 查询单台内网设备详情抽屉（24 小时上传分布柱图、Top 上传域名榜与最近连接明细）。
pub async fn get_device_detail(
    State(state): State<AppState>,
    ApiPath(raw_ip): ApiPath<String>,
    ApiQuery(params): ApiQuery<DevicesQuery>,
) -> Result<Json<ApiResponse<DeviceDetailData>>, AppError> {
    let source_ip = raw_ip.trim().to_string();
    if source_ip.is_empty() {
        return Err(AppError::BadRequest("设备 IP 不能为空".to_string()));
    }
    let range = TimeRange::parse_detail(params.range.as_deref())?;
    let snap = state.collector_state.read_snapshot();
    let geoip = state.geoip.clone();
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| {
            queries::query_device_detail(conn, &geoip, &snap, &source_ip, range, now_ts)
        })
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 分页查询单台内网设备的完整历史连接明细（支持按时间、上传字节、下载字节降序翻页）。
pub async fn list_device_connections(
    State(state): State<AppState>,
    ApiPath(raw_ip): ApiPath<String>,
    ApiQuery(params): ApiQuery<DeviceConnectionsQuery>,
) -> Result<Json<ApiResponse<PaginatedConnectionLogs>>, AppError> {
    let source_ip = raw_ip.trim().to_string();
    if source_ip.is_empty() {
        return Err(AppError::BadRequest("设备 IP 不能为空".to_string()));
    }
    let sort = ConnLogSort::parse(params.sort_by.as_deref())?;
    let page = params.page.unwrap_or(1);
    if page == 0 {
        return Err(AppError::BadRequest("page 必须大于等于 1".to_string()));
    }
    let page_size = params.page_size.unwrap_or(30).clamp(1, 100);
    let snap = state.collector_state.read_snapshot();
    let geoip = state.geoip.clone();

    let data = state
        .storage
        .query(move |conn| {
            queries::query_paginated_connections_by_col(
                conn,
                &geoip,
                &snap,
                "source_ip",
                &source_ip,
                sort,
                page,
                page_size,
            )
        })
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 保存内网设备的自定义备注名称。
pub async fn update_device_alias(
    State(state): State<AppState>,
    ApiPath(raw_ip): ApiPath<String>,
    ApiJson(req): ApiJson<UpdateDeviceAliasRequest>,
) -> Result<Json<ApiResponse<DeviceAliasResult>>, AppError> {
    let source_ip = raw_ip.trim().to_string();
    if source_ip.is_empty() || source_ip.len() > 64 {
        return Err(AppError::BadRequest("设备 IP 参数非法".to_string()));
    }

    let alias = req.alias.trim().to_string();
    if alias.chars().count() > 64 {
        return Err(AppError::BadRequest("设备备注名不能超过 64 字符".to_string()));
    }
    let note = req.note.map(|val| val.trim().to_string());
    if let Some(ref note_str) = note
        && note_str.chars().count() > 256
    {
        return Err(AppError::BadRequest("设备说明不能超过 256 字符".to_string()));
    }

    let now_ts = Utc::now().timestamp();
    let result = state
        .storage
        .write_tx(move |tx| {
            mutations::upsert_device_alias_in_tx(tx, &source_ip, &alias, note.as_deref(), now_ts)
        })
        .await?;

    Ok(ApiResponse::ok(result))
}
