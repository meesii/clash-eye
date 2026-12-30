use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::{Client, RequestBuilder};
use url::Url;

use crate::config::MihomoConfig;
use crate::mihomo::types::{
    MihomoProvidersResponse, MihomoProxiesResponse, MihomoVersionResponse,
};

#[derive(Debug, Clone)]
pub struct MihomoClient {
    base_url: Url,
    secret: String,
    http: Client,
}

impl MihomoClient {
    /// 创建 Mihomo HTTP 与 WebSocket 地址管理客户端。
    pub fn new(config: &MihomoConfig) -> Result<Self> {
        let mut raw_base = config.api_url.trim().to_string();
        if !raw_base.ends_with('/') {
            raw_base.push('/');
        }
        let base_url = Url::parse(&raw_base)
            .with_context(|| format!("解析 Mihomo API URL 失败: {}", config.api_url))?;

        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()
            .context("构建 reqwest HTTP 客户端失败")?;

        Ok(Self {
            base_url,
            secret: config.secret.clone(),
            http,
        })
    }

    /// 构造 `ws(s)://.../connections?token=...` 订阅地址。
    pub fn build_connections_ws_url(&self) -> Result<String> {
        let mut ws_url = self.to_ws_base()?.join("connections")?;
        if !self.secret.is_empty() {
            ws_url
                .query_pairs_mut()
                .append_pair("token", &self.secret);
        }
        Ok(ws_url.into())
    }

    /// 构造 `ws(s)://.../logs?level=info&token=...` 订阅地址。
    pub fn build_logs_ws_url(&self) -> Result<String> {
        let mut ws_url = self.to_ws_base()?.join("logs")?;
        {
            let mut pairs = ws_url.query_pairs_mut();
            pairs.append_pair("level", "info");
            if !self.secret.is_empty() {
                pairs.append_pair("token", &self.secret);
            }
        }
        Ok(ws_url.into())
    }

    pub async fn get_version(&self) -> Result<MihomoVersionResponse> {
        let endpoint = self.base_url.join("version")?;
        let resp = self
            .with_auth(self.http.get(endpoint))
            .send()
            .await
            .context("请求 Mihomo /version 失败")?
            .error_for_status()
            .context("Mihomo /version 返回非 2xx 状态码")?;
        resp.json::<MihomoVersionResponse>()
            .await
            .context("反序列化 Mihomo /version 响应失败")
    }

    pub async fn get_proxy_providers(&self) -> Result<MihomoProvidersResponse> {
        let endpoint = self.base_url.join("providers/proxies")?;
        let resp = self
            .with_auth(self.http.get(endpoint))
            .send()
            .await
            .context("请求 Mihomo /providers/proxies 失败")?
            .error_for_status()
            .context("Mihomo /providers/proxies 返回非 2xx 状态码")?;
        resp.json::<MihomoProvidersResponse>()
            .await
            .context("反序列化 Mihomo /providers/proxies 响应失败")
    }

    pub async fn get_proxies(&self) -> Result<MihomoProxiesResponse> {
        let endpoint = self.base_url.join("proxies")?;
        let resp = self
            .with_auth(self.http.get(endpoint))
            .send()
            .await
            .context("请求 Mihomo /proxies 失败")?
            .error_for_status()
            .context("Mihomo /proxies 返回非 2xx 状态码")?;
        resp.json::<MihomoProxiesResponse>()
            .await
            .context("反序列化 Mihomo /proxies 响应失败")
    }

    pub async fn close_connection(&self, conn_id: &str) -> Result<()> {
        let safe_id: String = url::form_urlencoded::byte_serialize(conn_id.as_bytes()).collect();
        let endpoint = self.base_url.join(&format!("connections/{safe_id}"))?;
        self.with_auth(self.http.delete(endpoint))
            .send()
            .await
            .with_context(|| format!("请求断开连接 {conn_id} 失败"))?
            .error_for_status()
            .with_context(|| format!("断开连接 {conn_id} 返回非 2xx 状态码"))?;
        Ok(())
    }

    fn with_auth(&self, builder: RequestBuilder) -> RequestBuilder {
        if self.secret.is_empty() {
            builder
        } else {
            builder.bearer_auth(&self.secret)
        }
    }

    fn to_ws_base(&self) -> Result<Url> {
        let mut ws_base = self.base_url.clone();
        let next_scheme = match ws_base.scheme() {
            "http" => "ws",
            "https" => "wss",
            other => bail!("不支持的 Mihomo URL 协议: {other}"),
        };
        ws_base
            .set_scheme(next_scheme)
            .map_err(|_| anyhow::anyhow!("切换 WebSocket 协议失败"))?;
        Ok(ws_base)
    }
}
