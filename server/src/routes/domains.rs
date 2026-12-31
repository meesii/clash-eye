use axum::Json;
use axum::extract::State;
use chrono::Utc;
use serde::Deserialize;

use crate::collector::normalize_host;
use crate::error::{ApiJson, ApiPath, ApiQuery, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::mutations::{self, UpdateDomainProfileResult};
use crate::storage::queries::{
    self, ConnLogSort, DomainDetailData, DomainListData, DomainListFilter,
    PaginatedConnectionLogs, TimeRange,
};

#[derive(Debug, Deserialize)]
pub struct DomainsQuery {
    pub range: Option<String>,
    pub search: Option<String>,
    pub source_ip: Option<String>,
    pub provider: Option<String>,
    pub trust: Option<String>,
    pub only_new: Option<bool>,
    pub sort_by: Option<String>,
    pub order: Option<String>,
    pub page: Option<usize>,
    pub page_size: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct DomainDetailQuery {
    pub range: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DomainConnectionsQuery {
    pub page: Option<usize>,
    pub page_size: Option<usize>,
    pub sort_by: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateDomainProfileRequest {
    pub trust_status: Option<String>,
    pub note: Option<String>,
}

/// 分页查询域名安全审计列表（支持信任态、新出现、设备、订阅、关键词过滤与多列排序）。
pub async fn list_domains(
    State(state): State<AppState>,
    ApiQuery(params): ApiQuery<DomainsQuery>,
) -> Result<Json<ApiResponse<DomainListData>>, AppError> {
    let range = TimeRange::parse_domains(params.range.as_deref())?;

    let trust = match params.trust.as_deref().map(str::trim).filter(|val| !val.is_empty()) {
        None | Some("all") => "all".to_string(),
        Some(valid @ ("unknown" | "trusted" | "suspicious")) => valid.to_string(),
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "不支持的 trust 筛选值: {other}（允许 all|unknown|trusted|suspicious）"
            )));
        }
    };

    let sort_by = match params
        .sort_by
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
    {
        None | Some("first_seen") => "first_seen".to_string(),
        Some(valid @ ("upload" | "download" | "req_count" | "upload_ratio")) => {
            valid.to_string()
        }
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "不支持的 sort_by 字段: {other}（允许 upload|download|req_count|upload_ratio|first_seen）"
            )));
        }
    };

    let order_desc = match params
        .order
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
    {
        None | Some("desc") => true,
        Some("asc") => false,
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "不支持的排序方向: {other}（允许 desc|asc）"
            )));
        }
    };

    let page = params.page.unwrap_or(1);
    if page == 0 {
        return Err(AppError::BadRequest("page 必须大于等于 1".to_string()));
    }
    let raw_page_size = params.page_size.unwrap_or(20);
    if raw_page_size == 0 {
        return Err(AppError::BadRequest("page_size 必须大于等于 1".to_string()));
    }
    let page_size = raw_page_size.min(100);

    let filter = DomainListFilter {
        range,
        search: params.search,
        source_ip: params.source_ip,
        provider: params.provider,
        trust,
        only_new: params.only_new.unwrap_or(false),
        sort_by,
        order_desc,
        page,
        page_size,
    };

    let snap = state.collector_state.read_snapshot();
    let geoip = state.geoip.clone();
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| queries::query_domain_list(conn, &geoip, &filter, now_ts, &snap))
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 查询单域名详情抽屉数据（档案、趋势、关联设备与节点分布、最近 30 条连接明细）。
pub async fn get_domain_detail(
    State(state): State<AppState>,
    ApiPath(raw_host): ApiPath<String>,
    ApiQuery(params): ApiQuery<DomainDetailQuery>,
) -> Result<Json<ApiResponse<DomainDetailData>>, AppError> {
    let host = normalize_host(&raw_host);
    if host.is_empty() {
        return Err(AppError::BadRequest("域名参数不能为空".to_string()));
    }
    let range = TimeRange::parse_detail(params.range.as_deref())?;
    let snap = state.collector_state.read_snapshot();
    let geoip = state.geoip.clone();
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| queries::query_domain_detail(conn, &geoip, &host, range, now_ts, &snap))
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 分页查询单个域名的完整历史连接明细（支持按时间、上传字节、下载字节降序翻页）。
pub async fn list_domain_connections(
    State(state): State<AppState>,
    ApiPath(raw_host): ApiPath<String>,
    ApiQuery(params): ApiQuery<DomainConnectionsQuery>,
) -> Result<Json<ApiResponse<PaginatedConnectionLogs>>, AppError> {
    let host = normalize_host(&raw_host);
    if host.is_empty() {
        return Err(AppError::BadRequest("域名参数不能为空".to_string()));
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
                "host",
                &host,
                sort,
                page,
                page_size,
            )
        })
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 更新域名信任标记或备注；标记为 `trusted` 时自动关闭该域名下未处理的 `open` 告警。
pub async fn update_domain_profile(
    State(state): State<AppState>,
    ApiPath(raw_host): ApiPath<String>,
    ApiJson(req): ApiJson<UpdateDomainProfileRequest>,
) -> Result<Json<ApiResponse<UpdateDomainProfileResult>>, AppError> {
    let host = normalize_host(&raw_host);
    if host.is_empty() {
        return Err(AppError::BadRequest("域名参数不能为空".to_string()));
    }

    if req.trust_status.is_none() && req.note.is_none() {
        return Err(AppError::BadRequest(
            "至少需要提供 trust_status 或 note 字段".to_string(),
        ));
    }

    let next_trust = match req.trust_status {
        Some(raw) => {
            let trimmed = raw.trim();
            if !matches!(trimmed, "unknown" | "trusted" | "suspicious") {
                return Err(AppError::BadRequest(format!(
                    "非法的 trust_status: {trimmed}（允许 unknown|trusted|suspicious）"
                )));
            }
            Some(trimmed.to_string())
        }
        None => None,
    };

    let next_note = req.note.map(|val| val.trim().to_string());
    if let Some(ref note_str) = next_note
        && note_str.chars().count() > 500
    {
        return Err(AppError::BadRequest("域名备注长度不能超过 500 字符".to_string()));
    }

    let now_ts = Utc::now().timestamp();
    let result = state
        .storage
        .write_tx(move |tx| {
            mutations::update_domain_profile_in_tx(
                tx,
                &host,
                next_trust.as_deref(),
                next_note.as_deref(),
                now_ts,
            )
        })
        .await?;

    Ok(ApiResponse::ok(result))
}
