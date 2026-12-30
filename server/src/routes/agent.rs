use std::env;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::auth::AuthManager;
use crate::collector::AgentSocketHint;
use crate::error::{ApiJson, ApiResponse, AppError};
use crate::routes::AppState;
use crate::storage::mutations;

const MAX_AGENT_BATCH_ITEMS: usize = 5000;

#[derive(Debug, Deserialize)]
pub struct AgentSocketsRequest {
    pub source_ip: String,
    pub items: Vec<AgentSocketItem>,
}

#[derive(Debug, Deserialize)]
pub struct AgentSocketItem {
    pub source_port: u16,
    #[serde(default)]
    #[allow(dead_code)]
    pub dst_ip: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub dst_port: u16,
    pub process_name: String,
    #[serde(default)]
    pub process_path: String,
    pub ts: i64,
}

#[derive(Debug, Serialize)]
pub struct AgentSocketsResult {
    pub matched: usize,
}

/// 二期预留 Windows 伴生进程 Agent 上报接口：校验 Bearer Token 并回填活跃连接与历史连接日志的进程信息。
pub async fn report_sockets(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<AgentSocketsRequest>,
) -> Result<Json<ApiResponse<AgentSocketsResult>>, AppError> {
    let bearer_token = extract_bearer_token(&headers)
        .ok_or_else(|| AppError::Unauthorized("缺少 Bearer 认证令牌".to_string()))?;

    let expected_token = env::var("CLASH_EYE_AGENT_TOKEN")
        .ok()
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty())
        .unwrap_or_else(|| state.config.server.password.clone());

    if !AuthManager::verify_secret_constant_time(bearer_token, &expected_token) {
        return Err(AppError::Unauthorized("Agent Token 无效".to_string()));
    }

    let source_ip = req.source_ip.trim().to_string();
    if source_ip.is_empty() {
        return Err(AppError::BadRequest("source_ip 不能为空".to_string()));
    }
    if req.items.len() > MAX_AGENT_BATCH_ITEMS {
        return Err(AppError::BadRequest(format!(
            "单次上报条数不能超过 {MAX_AGENT_BATCH_ITEMS}"
        )));
    }

    let hints: Vec<AgentSocketHint> = req
        .items
        .into_iter()
        .filter_map(|item| {
            let proc_name = item.process_name.trim().to_string();
            if item.source_port == 0 || proc_name.is_empty() {
                return None;
            }
            let proc_path = {
                let trimmed = item.process_path.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            };
            Some(AgentSocketHint {
                source_port: item.source_port,
                process_name: proc_name,
                process_path: proc_path,
                ts: item.ts,
            })
        })
        .collect();

    if hints.is_empty() {
        return Ok(ApiResponse::ok(AgentSocketsResult { matched: 0 }));
    }

    let now_ts = Utc::now().timestamp();
    let live_matched =
        state
            .collector_state
            .apply_agent_socket_hints(&source_ip, &hints, now_ts);

    let db_matched = state
        .storage
        .write_tx(move |tx| mutations::backfill_agent_sockets_in_tx(tx, &source_ip, &hints))
        .await?;

    Ok(ApiResponse::ok(AgentSocketsResult {
        matched: live_matched.saturating_add(db_matched),
    }))
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw_val = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = raw_val.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("Bearer") {
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}
