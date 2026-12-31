use std::env;
use std::fs;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const PROGRAM_DATA_DIR_NAME: &str = "ClashEyeAgent";
const CONFIG_FILE_NAME: &str = "agent.toml";
const DEFAULT_SERVER_URL: &str = "http://192.168.1.100:18888";

/// Agent 持久化连接与托盘行为配置。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentSettings {
    #[serde(default = "default_server_url")]
    pub server_url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub source_ip: String,
    #[serde(default = "default_close_to_tray")]
    pub close_to_tray: bool,
}

fn default_server_url() -> String {
    DEFAULT_SERVER_URL.to_string()
}

fn default_close_to_tray() -> bool {
    true
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            server_url: default_server_url(),
            token: String::new(),
            source_ip: String::new(),
            close_to_tray: true,
        }
    }
}

impl AgentSettings {
    /// 返回规范化后的服务端根地址（去除尾部 `/`）。
    pub fn normalized_server_url(&self) -> String {
        self.server_url.trim().trim_end_matches('/').to_string()
    }

    /// 解析实际用于上报的本机内网 IPv4 地址：优先使用显式配置，留空时自动向服务端主机探测出站网卡 IP。
    pub fn resolve_effective_source_ip(&self) -> String {
        let configured = self.source_ip.trim();
        if !configured.is_empty() {
            return configured.to_string();
        }
        detect_outbound_ipv4(&self.server_url).unwrap_or_else(|| "127.0.0.1".to_string())
    }
}

/// 返回系统级服务共享配置文件路径（`C:\ProgramData\ClashEyeAgent\agent.toml`）。
pub fn system_config_path() -> PathBuf {
    let base = env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string());
    PathBuf::from(base)
        .join(PROGRAM_DATA_DIR_NAME)
        .join(CONFIG_FILE_NAME)
}

/// 返回当前用户级回退配置文件路径（`%APPDATA%\ClashEyeAgent\agent.toml`）。
pub fn user_config_path() -> PathBuf {
    let base = env::var("APPDATA")
        .or_else(|_| env::var("LOCALAPPDATA"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base)
        .join(PROGRAM_DATA_DIR_NAME)
        .join(CONFIG_FILE_NAME)
}

/// 加载配置：优先读取最新修改或已存在的系统级/用户级配置文件，均不存在时返回默认值并预填探测到的本机 IP。
pub fn load_settings() -> (AgentSettings, PathBuf) {
    let sys_path = system_config_path();
    let usr_path = user_config_path();

    let candidates = choose_read_order(&sys_path, &usr_path);
    for path in candidates {
        if path.exists()
            && let Ok(raw) = fs::read_to_string(&path)
            && let Ok(mut parsed) = toml::from_str::<AgentSettings>(&raw)
        {
            if parsed.server_url.trim().is_empty() {
                parsed.server_url = default_server_url();
            }
            return (parsed, path);
        }
    }

    let mut defaults = AgentSettings::default();
    if let Some(ip) = detect_outbound_ipv4(&defaults.server_url) {
        defaults.source_ip = ip;
    }
    (defaults, usr_path)
}

/// 保存配置：优先尝试写入系统级 `ProgramData`（方便 `SYSTEM` 服务共享读取），若当前非管理员无写权限则写入用户 `APPDATA`。
pub fn save_settings(settings: &AgentSettings) -> Result<PathBuf> {
    let serialized = toml::to_string_pretty(settings).context("序列化 Agent 配置失败")?;

    let sys_path = system_config_path();
    if try_write_atomic(&sys_path, &serialized).is_ok() {
        let _ = try_write_atomic(&user_config_path(), &serialized);
        return Ok(sys_path);
    }

    let usr_path = user_config_path();
    try_write_atomic(&usr_path, &serialized)
        .with_context(|| format!("写入配置文件失败: {}", usr_path.display()))?;
    Ok(usr_path)
}

/// 在提权安装服务时，显式将配置写入 `C:\ProgramData\ClashEyeAgent\agent.toml` 供 `LocalSystem` 服务读取。
pub fn save_system_settings(settings: &AgentSettings) -> Result<PathBuf> {
    let serialized = toml::to_string_pretty(settings).context("序列化系统级 Agent 配置失败")?;
    let sys_path = system_config_path();
    try_write_atomic(&sys_path, &serialized)
        .with_context(|| format!("写入系统级配置失败: {}", sys_path.display()))?;
    Ok(sys_path)
}

fn choose_read_order(sys_path: &Path, usr_path: &Path) -> [PathBuf; 2] {
    let sys_mtime = fs::metadata(sys_path).and_then(|meta| meta.modified()).ok();
    let usr_mtime = fs::metadata(usr_path).and_then(|meta| meta.modified()).ok();

    match (sys_mtime, usr_mtime) {
        (Some(sys_t), Some(usr_t)) if usr_t > sys_t => [usr_path.to_path_buf(), sys_path.to_path_buf()],
        _ => [sys_path.to_path_buf(), usr_path.to_path_buf()],
    }
}

fn try_write_atomic(target: &Path, content: &str) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = target.with_extension("toml.tmp");
    fs::write(&tmp_path, content.as_bytes())?;
    fs::rename(&tmp_path, target).or_else(|_| {
        fs::write(target, content.as_bytes())?;
        let _ = fs::remove_file(&tmp_path);
        Ok::<(), std::io::Error>(())
    })?;
    Ok(())
}

/// 通过无流量 UDP `connect` 路由表查询本机访问目标服务端或默认网关时使用的真实局域网 IPv4 地址。
pub fn detect_outbound_ipv4(server_url: &str) -> Option<String> {
    let target_addr = parse_host_port_for_probe(server_url)
        .unwrap_or_else(|| SocketAddr::from(([192, 168, 1, 1], 80)));

    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    if socket.connect(target_addr).is_ok()
        && let Ok(local_addr) = socket.local_addr()
        && let IpAddr::V4(ipv4) = local_addr.ip()
        && !ipv4.is_loopback()
        && !ipv4.is_unspecified()
    {
        return Some(ipv4.to_string());
    }

    let fallback_socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    fallback_socket
        .connect(SocketAddr::from(([192, 168, 1, 1], 80)))
        .ok()?;
    match fallback_socket.local_addr().ok()?.ip() {
        IpAddr::V4(ipv4) if !ipv4.is_loopback() && !ipv4.is_unspecified() => Some(ipv4.to_string()),
        _ => None,
    }
}

fn parse_host_port_for_probe(server_url: &str) -> Option<SocketAddr> {
    let trimmed = server_url.trim();
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(trimmed);
    let authority = without_scheme.split('/').next()?.trim();
    if authority.is_empty() {
        return None;
    }
    let host_port = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    host_port
        .to_socket_addrs()
        .ok()?
        .find(|addr| addr.is_ipv4())
}
