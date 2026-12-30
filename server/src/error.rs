use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{FromRequest, FromRequestParts, Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thiserror::Error;

pub const CODE_OK: i32 = 0;
pub const CODE_BAD_REQUEST: i32 = 40000;
pub const CODE_UNAUTHORIZED: i32 = 40100;
pub const CODE_UPSTREAM_ERROR: i32 = 50200;
pub const CODE_INTERNAL_ERROR: i32 = 50000;

#[derive(Debug, Serialize)]
pub struct ApiResponse<T: Serialize> {
    pub code: i32,
    pub msg: String,
    pub data: Option<T>,
}

impl<T: Serialize> ApiResponse<T> {
    pub fn ok(data: T) -> Json<Self> {
        Json(Self {
            code: CODE_OK,
            msg: "ok".to_string(),
            data: Some(data),
        })
    }
}

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("接口路径不存在: {0}")]
    NotFound(String),
    #[error("上游 Mihomo 通信失败: {0}")]
    Upstream(String),
    #[error("数据库操作失败: {0}")]
    Storage(#[from] rusqlite::Error),
    #[error("{0}")]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    pub fn business_code(&self) -> i32 {
        match self {
            Self::BadRequest(_) | Self::NotFound(_) => CODE_BAD_REQUEST,
            Self::Unauthorized(_) => CODE_UNAUTHORIZED,
            Self::Upstream(_) => CODE_UPSTREAM_ERROR,
            Self::Storage(_) | Self::Internal(_) => CODE_INTERNAL_ERROR,
        }
    }

    pub fn http_status(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Upstream(_) => StatusCode::BAD_GATEWAY,
            Self::Storage(_) | Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if matches!(self, Self::Storage(_) | Self::Internal(_)) {
            tracing::error!(error = %self, "请求处理内部错误");
        }
        let status = self.http_status();
        let body = Json(ApiResponse::<()> {
            code: self.business_code(),
            msg: self.to_string(),
            data: None,
        });
        (status, body).into_response()
    }
}

/// 统一将查询参数反序列化错误转换为 `{ code: 40000, msg, data: null }` JSON 响应。
pub struct ApiQuery<T>(pub T);

impl<S, T> FromRequestParts<S> for ApiQuery<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        Query::<T>::from_request_parts(parts, state)
            .await
            .map(|Query(params)| Self(params))
            .map_err(|rej: QueryRejection| AppError::BadRequest(format!("查询参数非法: {}", rej.body_text())))
    }
}

/// 统一将路径参数反序列化错误转换为 `{ code: 40000, msg, data: null }` JSON 响应。
pub struct ApiPath<T>(pub T);

impl<S, T> FromRequestParts<S> for ApiPath<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Send,
{
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        Path::<T>::from_request_parts(parts, state)
            .await
            .map(|Path(val)| Self(val))
            .map_err(|rej: PathRejection| AppError::BadRequest(format!("路径参数非法: {}", rej.body_text())))
    }
}

/// 统一将 JSON 请求体解析错误转换为 `{ code: 40000, msg, data: null }` JSON 响应。
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = AppError;

    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, Self::Rejection> {
        Json::<T>::from_request(req, state)
            .await
            .map(|Json(payload)| Self(payload))
            .map_err(|rej: JsonRejection| AppError::BadRequest(format!("JSON 请求体非法: {}", rej.body_text())))
    }
}
