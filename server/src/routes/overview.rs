use axum::Json;
use axum::extract::State;
use chrono::Utc;
use serde::Deserialize;

use crate::error::{ApiQuery, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::queries::{self, OverviewData, TimeRange};

#[derive(Debug, Deserialize)]
pub struct OverviewQuery {
    pub range: Option<String>,
}

/// 查询概览仪表盘统计指标、小时/按天流量曲线、Top 上传域名与订阅分布。
pub async fn get_overview(
    State(state): State<AppState>,
    ApiQuery(params): ApiQuery<OverviewQuery>,
) -> Result<Json<ApiResponse<OverviewData>>, AppError> {
    let range = TimeRange::parse_overview(params.range.as_deref())?;
    let snap = state.collector_state.read_snapshot();
    let geoip = state.geoip.clone();
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| queries::query_overview(conn, &geoip, range, now_ts, &snap))
        .await?;

    Ok(ApiResponse::ok(data))
}
