use std::env;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub server: ServerConfig,
    pub mihomo: MihomoConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub alert: AlertConfig,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_listen")]
    pub listen: String,
    #[serde(default = "default_password")]
    pub password: String,
    #[serde(default)]
    pub session_secret: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            password: default_password(),
            session_secret: String::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct MihomoConfig {
    pub api_url: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default = "default_provider_sync_secs")]
    pub provider_sync_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StorageConfig {
    #[serde(default = "default_db_path")]
    pub db_path: String,
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    #[serde(default = "default_max_db_size_mb")]
    pub max_db_size_mb: u64,
    #[serde(default = "default_flush_interval_secs")]
    pub flush_interval_secs: u64,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            db_path: default_db_path(),
            retention_days: default_retention_days(),
            max_db_size_mb: default_max_db_size_mb(),
            flush_interval_secs: default_flush_interval_secs(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AlertConfig {
    #[serde(default = "default_new_domain_window_hours")]
    pub new_domain_window_hours: u64,
    #[serde(default = "default_upload_threshold_mb")]
    pub upload_threshold_mb: u64,
    #[serde(default = "default_warmup_hours")]
    pub warmup_hours: u64,
}

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            new_domain_window_hours: default_new_domain_window_hours(),
            upload_threshold_mb: default_upload_threshold_mb(),
            warmup_hours: default_warmup_hours(),
        }
    }
}

fn default_listen() -> String {
    "0.0.0.0:8090".to_string()
}

fn default_password() -> String {
    "change-me-strong-password".to_string()
}

fn default_provider_sync_secs() -> u64 {
    300
}

fn default_db_path() -> String {
    "/data/clash-eye.db".to_string()
}

fn default_retention_days() -> u32 {
    180
}

fn default_max_db_size_mb() -> u64 {
    8192
}

fn default_flush_interval_secs() -> u64 {
    5
}

fn default_new_domain_window_hours() -> u64 {
    168
}

fn default_upload_threshold_mb() -> u64 {
    5
}

fn default_warmup_hours() -> u64 {
    24
}

impl AppConfig {
    /// 加载配置文件并应用环境变量覆盖，同时完成入口参数边界校验。
    pub fn load() -> Result<Self> {
        let config_path = env::var("CLASH_EYE_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let local_path = PathBuf::from("config.toml");
                if local_path.exists() {
                    local_path
                } else {
                    PathBuf::from("/data/config.toml")
                }
            });

        let mut config = if config_path.exists() {
            let raw_toml = fs::read_to_string(&config_path)
                .with_context(|| format!("读取配置文件失败: {}", config_path.display()))?;
            toml::from_str::<AppConfig>(&raw_toml)
                .with_context(|| format!("解析配置文件失败: {}", config_path.display()))?
        } else {
            let api_url = env::var("CLASH_EYE_MIHOMO_URL").with_context(|| {
                format!(
                    "未找到配置文件 {} 且未设置 CLASH_EYE_MIHOMO_URL",
                    config_path.display()
                )
            })?;
            AppConfig {
                server: ServerConfig::default(),
                mihomo: MihomoConfig {
                    api_url,
                    secret: String::new(),
                    provider_sync_secs: default_provider_sync_secs(),
                },
                storage: StorageConfig::default(),
                alert: AlertConfig::default(),
            }
        };

        if let Ok(listen) = env::var("CLASH_EYE_LISTEN")
            && !listen.trim().is_empty()
        {
            config.server.listen = listen.trim().to_string();
        }
        if let Ok(password) = env::var("CLASH_EYE_PASSWORD")
            && !password.is_empty()
        {
            config.server.password = password;
        }
        if let Ok(session_secret) = env::var("CLASH_EYE_SESSION_SECRET")
            && !session_secret.trim().is_empty()
        {
            config.server.session_secret = session_secret.trim().to_string();
        }
        if let Ok(api_url) = env::var("CLASH_EYE_MIHOMO_URL")
            && !api_url.trim().is_empty()
        {
            config.mihomo.api_url = api_url.trim().to_string();
        }
        if let Ok(secret) = env::var("CLASH_EYE_MIHOMO_SECRET") {
            config.mihomo.secret = secret;
        }
        if let Ok(db_path) = env::var("CLASH_EYE_DB_PATH")
            && !db_path.trim().is_empty()
        {
            config.storage.db_path = db_path.trim().to_string();
        }

        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.mihomo.api_url.trim().is_empty() {
            bail!("mihomo.api_url 不能为空");
        }
        let parsed = url::Url::parse(self.mihomo.api_url.trim())
            .with_context(|| format!("mihomo.api_url 格式非法: {}", self.mihomo.api_url))?;
        match parsed.scheme() {
            "http" | "https" => {}
            other => bail!("mihomo.api_url 仅支持 http/https，当前为: {other}"),
        }
        if self.storage.flush_interval_secs == 0 {
            bail!("storage.flush_interval_secs 必须大于 0");
        }
        if self.storage.retention_days == 0 {
            bail!("storage.retention_days 必须大于 0");
        }
        if self.storage.max_db_size_mb < 64 {
            bail!("storage.max_db_size_mb 不能小于 64 MB");
        }
        Ok(())
    }
}
