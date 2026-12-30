use axum::Json;
use axum::extract::State;
use chrono::Utc;
use serde::Deserialize;

use crate::error::{ApiQuery, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::queries::{self, NodeDetailListData, ProviderBillingData, TimeRange};

#[derive(Debug, Deserialize)]
pub struct ProvidersQuery {
    pub range: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NodesQuery {
    pub provider: Option<String>,
    pub node: Option<String>,
    pub range: Option<String>,
}

/// 按订阅汇总真实上下行流量账单，明确区分业务直出（`client_bytes`）与链式中转隧道流量（`tunnel_bytes`）。
pub async fn get_providers(
    State(state): State<AppState>,
    ApiQuery(params): ApiQuery<ProvidersQuery>,
) -> Result<Json<ApiResponse<ProviderBillingData>>, AppError> {
    let range = TimeRange::parse_billing(params.range.as_deref(), TimeRange::Hours24)?;
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| queries::query_provider_billing(conn, range, now_ts))
        .await?;

    Ok(ApiResponse::ok(data))
}

/// 查询订阅下属或全局节点流量明细排行及消耗最大的关联域名。
pub async fn get_nodes(
    State(state): State<AppState>,
    ApiQuery(params): ApiQuery<NodesQuery>,
) -> Result<Json<ApiResponse<NodeDetailListData>>, AppError> {
    let range = TimeRange::parse_billing(params.range.as_deref(), TimeRange::Days7)?;
    let provider = params.provider;
    let node = params.node;
    let geoip = state.geoip.clone();
    let now_ts = Utc::now().timestamp();

    let data = state
        .storage
        .query(move |conn| {
            queries::query_node_details(
                conn,
                &geoip,
                provider.as_deref(),
                node.as_deref(),
                range,
                now_ts,
            )
        })
        .await?;

    Ok(ApiResponse::ok(data))
}
