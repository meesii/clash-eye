use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::Response;
use chrono::Utc;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::config::AppConfig;
use crate::error::AppError;
use crate::routes::AppState;

type HmacSha256 = Hmac<Sha256>;

pub const SESSION_COOKIE_NAME: &str = "clash_eye_session";
pub const SESSION_TTL_SECS: i64 = 2_592_000;
const SECRET_FILE_NAME: &str = ".session_secret";

#[derive(Clone)]
pub struct AuthManager {
    session_secret: Arc<Vec<u8>>,
}

impl AuthManager {
    /// 初始化会话签名密钥：若配置未显式指定 `session_secret`，则在数据库同级目录持久化 `.session_secret`。
    pub fn init(config: &AppConfig) -> Result<Self> {
        let configured = config.server.session_secret.trim();
        let secret_bytes = if !configured.is_empty() {
            configured.as_bytes().to_vec()
        } else {
            load_or_create_secret_file(&config.storage.db_path)?
        };

        Ok(Self {
            session_secret: Arc::new(secret_bytes),
        })
    }

    /// 对输入密码与期望密码先分别做 SHA-256，再执行 32 字节定长常量时间比对，消除长度与字符侧信道。
    pub fn verify_secret_constant_time(candidate: &str, expected: &str) -> bool {
        let candidate_hash = Sha256::digest(candidate.as_bytes());
        let expected_hash = Sha256::digest(expected.as_bytes());
        bool::from(candidate_hash.as_slice().ct_eq(expected_hash.as_slice()))
    }

    /// 签发有效期为 30 天的无状态 HMAC-SHA256 会话令牌，格式为 `{exp_ts}.{hmac_hex}`。
    pub fn issue_session_token(&self, now_ts: i64) -> String {
        let exp_ts = now_ts.saturating_add(SESSION_TTL_SECS);
        let exp_raw = exp_ts.to_string();
        let sig_hex = self.sign_exp(&exp_raw);
        format!("{exp_raw}.{sig_hex}")
    }

    /// 构造登录成功下发的 `Set-Cookie` 响应头值。
    pub fn build_login_set_cookie(&self, now_ts: i64) -> String {
        let token = self.issue_session_token(now_ts);
        format!(
            "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={SESSION_TTL_SECS}"
        )
    }

    /// 构造退出登录清除会话的 `Set-Cookie` 响应头值。
    pub fn build_logout_set_cookie() -> String {
        format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0")
    }

    /// 校验会话令牌签名合法性且尚未过期。
    pub fn verify_session_token(&self, token: &str, now_ts: i64) -> bool {
        let Some((exp_part, sig_hex)) = token.trim().split_once('.') else {
            return false;
        };
        let Ok(exp_ts) = exp_part.parse::<i64>() else {
            return false;
        };
        if exp_ts <= now_ts {
            return false;
        }
        let Ok(sig_bytes) = hex::decode(sig_hex) else {
            return false;
        };
        let Ok(mut mac) = HmacSha256::new_from_slice(&self.session_secret) else {
            return false;
        };
        mac.update(exp_part.as_bytes());
        mac.verify_slice(&sig_bytes).is_ok()
    }

    /// 从 HTTP 请求头中提取 `clash_eye_session` Cookie 并完成签名与过期校验。
    pub fn is_authenticated(&self, headers: &HeaderMap) -> bool {
        let Some(token) = extract_session_cookie(headers) else {
            return false;
        };
        self.verify_session_token(&token, Utc::now().timestamp())
    }

    fn sign_exp(&self, exp_raw: &str) -> String {
        // HMAC-SHA256 接受任意长度密钥，new_from_slice 对任意字节切片恒成功。
        let mut mac = HmacSha256::new_from_slice(&self.session_secret)
            .expect("HMAC-SHA256 支持任意长度密钥");
        mac.update(exp_raw.as_bytes());
        hex::encode(mac.finalize().into_bytes())
    }
}

/// 保护 `/api/v1/*` 业务路由的会话认证中间件，放行公开认证接口、健康检查与 Agent 独立鉴权接口。
pub async fn require_session_auth(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let raw_path = req.uri().path();
    if is_public_api_path(raw_path) || state.auth.is_authenticated(req.headers()) {
        Ok(next.run(req).await)
    } else {
        Err(AppError::Unauthorized("未登录或会话已过期".to_string()))
    }
}

fn is_public_api_path(raw_path: &str) -> bool {
    let sub_path = raw_path.strip_prefix("/api/v1").unwrap_or(raw_path);
    matches!(
        sub_path,
        "/auth/login" | "/auth/logout" | "/auth/session" | "/health" | "/agent/sockets"
    )
}

fn extract_session_cookie(headers: &HeaderMap) -> Option<String> {
    let prefix = format!("{SESSION_COOKIE_NAME}=");
    for header_val in headers.get_all(header::COOKIE) {
        let Ok(cookie_str) = header_val.to_str() else {
            continue;
        };
        for segment in cookie_str.split(';') {
            let trimmed = segment.trim();
            if let Some(val) = trimmed.strip_prefix(&prefix)
                && !val.is_empty()
            {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn load_or_create_secret_file(db_path_raw: &str) -> Result<Vec<u8>> {
    if db_path_raw == ":memory:" || db_path_raw.starts_with("file::memory:") {
        let mut random_bytes = [0u8; 32];
        rand::fill(&mut random_bytes);
        return Ok(hex::encode(random_bytes).into_bytes());
    }

    let db_path = Path::new(db_path_raw);
    let secret_path = match db_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(SECRET_FILE_NAME),
        _ => PathBuf::from(SECRET_FILE_NAME),
    };

    if secret_path.exists() {
        let existing = fs::read_to_string(&secret_path)
            .with_context(|| format!("读取会话密钥文件失败: {}", secret_path.display()))?;
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.as_bytes().to_vec());
        }
    }

    if let Some(parent) = secret_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建会话密钥目录失败: {}", parent.display()))?;
    }

    let mut random_bytes = [0u8; 32];
    rand::fill(&mut random_bytes);
    let hex_secret = hex::encode(random_bytes);
    fs::write(&secret_path, &hex_secret)
        .with_context(|| format!("写入会话密钥文件失败: {}", secret_path.display()))?;
    Ok(hex_secret.into_bytes())
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::AuthManager;
    use crate::config::{AlertConfig, AppConfig, MihomoConfig, ServerConfig, StorageConfig};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    #[test]
    fn session_secret_persists_next_to_db_and_validates_tokens() {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_dir = env::temp_dir().join(format!(
            "clash-eye-auth-test-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).expect("创建临时测试目录失败");

        let db_path = temp_dir.join("clash-eye.db");
        let cfg = AppConfig {
            server: ServerConfig {
                listen: "127.0.0.1:0".to_string(),
                password: "strong-password-123".to_string(),
                session_secret: String::new(),
            },
            mihomo: MihomoConfig {
                api_url: "http://127.0.0.1:9090".to_string(),
                secret: String::new(),
                provider_sync_secs: 300,
            },
            storage: StorageConfig {
                db_path: db_path.to_string_lossy().into_owned(),
                ..StorageConfig::default()
            },
            alert: AlertConfig::default(),
        };

        let auth_first = AuthManager::init(&cfg).expect("首次初始化 AuthManager 失败");
        let secret_file = temp_dir.join(".session_secret");
        assert!(secret_file.exists(), "应自动生成 .session_secret 文件");
        let saved_hex = fs::read_to_string(&secret_file).expect("读取 .session_secret 失败");
        assert_eq!(saved_hex.trim().len(), 64);

        let now_ts = 1_800_000_000i64;
        let token = auth_first.issue_session_token(now_ts);

        // 模拟服务重启后重新加载同一目录下的 .session_secret
        let auth_restarted = AuthManager::init(&cfg).expect("重启加载 AuthManager 失败");
        assert!(auth_restarted.verify_session_token(&token, now_ts + 3600));
        assert!(!auth_restarted.verify_session_token(&token, now_ts + 2_592_000));
        assert!(!auth_restarted.verify_session_token(&format!("{token}00"), now_ts + 10));

        assert!(AuthManager::verify_secret_constant_time(
            "strong-password-123",
            "strong-password-123"
        ));
        assert!(!AuthManager::verify_secret_constant_time(
            "short",
            "strong-password-123"
        ));

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
