use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use tokio::sync::watch;

use crate::mihomo::client::MihomoClient;
use crate::mihomo::types::MihomoProxyEntry;

pub const PROVIDER_DIRECT: &str = "direct";
pub const PROVIDER_REJECT: &str = "reject";
pub const PROVIDER_LOCAL: &str = "local";

#[derive(Debug, Default, Clone)]
pub struct ProviderSnapshot {
    pub node_to_provider: HashMap<String, String>,
    pub provider_names: Vec<String>,
    pub proxy_entries: HashMap<String, MihomoProxyEntry>,
    pub last_synced_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ProviderMapCache {
    inner: Arc<RwLock<ProviderSnapshot>>,
}

impl ProviderMapCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// 立即从 Mihomo `/providers/proxies` 与 `/proxies` 同步订阅归属及 `dialer-proxy` 前置跳板拓扑。
    pub async fn sync_once(&self, client: &MihomoClient) -> Result<(usize, usize)> {
        let resp = client.get_proxy_providers().await?;
        let proxies_opt = client.get_proxies().await.ok();
        let mut next_map = HashMap::new();
        let mut provider_names = Vec::new();

        for (provider_key, provider) in resp.providers {
            if provider.vehicle_type.eq_ignore_ascii_case("Compatible") {
                continue;
            }
            let canonical_provider = if provider.name.trim().is_empty() {
                provider_key
            } else {
                provider.name.trim().to_string()
            };
            provider_names.push(canonical_provider.clone());

            for proxy in provider.proxies {
                let proxy_name = proxy.name.trim();
                if proxy_name.is_empty()
                    || proxy_name.eq_ignore_ascii_case("DIRECT")
                    || is_reject_node(proxy_name)
                {
                    continue;
                }
                next_map.insert(proxy_name.to_string(), canonical_provider.clone());
            }
        }

        provider_names.sort();
        provider_names.dedup();
        let provider_count = provider_names.len();
        let node_count = next_map.len();
        let synced_at = Utc::now().timestamp();

        if let Ok(mut guard) = self.inner.write() {
            let proxy_entries = match proxies_opt {
                Some(parsed) => parsed.proxies,
                None => std::mem::take(&mut guard.proxy_entries),
            };
            *guard = ProviderSnapshot {
                node_to_provider: next_map,
                provider_names,
                proxy_entries,
                last_synced_at: synced_at,
            };
        }

        Ok((provider_count, node_count))
    }

    /// 解析某个落地出站节点的前置 `dialer-proxy` 实际跳板节点链（按流量经过顺序排列，不包含落地节点自身）。
    pub fn resolve_dialer_chain(
        &self,
        leaf_node: &str,
        live_group_leaf: &HashMap<String, String>,
    ) -> Vec<String> {
        let Ok(guard) = self.inner.read() else {
            return Vec::new();
        };
        if guard.proxy_entries.is_empty() {
            return Vec::new();
        }

        let mut hops_reversed = Vec::new();
        let mut cursor = leaf_node.trim();

        for _ in 0..6 {
            let Some(entry) = guard.proxy_entries.get(cursor) else {
                break;
            };
            let dialer_name = entry.dialer_proxy.trim();
            if dialer_name.is_empty() || dialer_name.eq_ignore_ascii_case("DIRECT") {
                break;
            }

            let resolved_leaf =
                resolve_group_to_leaf(dialer_name, &guard.proxy_entries, live_group_leaf);
            if resolved_leaf.is_empty()
                || resolved_leaf.eq_ignore_ascii_case("DIRECT")
                || resolved_leaf == leaf_node
                || hops_reversed.iter().any(|existing| existing == &resolved_leaf)
            {
                break;
            }

            hops_reversed.push(resolved_leaf);
            cursor = hops_reversed.last().map(String::as_str).unwrap_or("");
        }

        hops_reversed.reverse();
        hops_reversed
    }

    /// 根据出站节点名解析所属订阅：`DIRECT` -> `direct`、`REJECT*` -> `reject`、真实订阅 -> `ytoo`/`mesl`/...、其余手动节点 -> `local`。
    pub fn resolve_provider(&self, node_name: &str, hint_provider: Option<&str>) -> String {
        let trimmed = node_name.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("DIRECT") {
            return PROVIDER_DIRECT.to_string();
        }
        if is_reject_node(trimmed) {
            return PROVIDER_REJECT.to_string();
        }

        if let Ok(guard) = self.inner.read()
            && let Some(mapped) = guard.node_to_provider.get(trimmed)
        {
            return mapped.clone();
        }

        if let Some(raw_hint) = hint_provider {
            let clean_hint = raw_hint.trim();
            if !clean_hint.is_empty()
                && !clean_hint.eq_ignore_ascii_case("Compatible")
                && !clean_hint.eq_ignore_ascii_case("default")
            {
                return clean_hint.to_string();
            }
        }

        PROVIDER_LOCAL.to_string()
    }

    pub fn snapshot_summary(&self) -> (Vec<String>, usize, i64) {
        match self.inner.read() {
            Ok(guard) => (
                guard.provider_names.clone(),
                guard.node_to_provider.len(),
                guard.last_synced_at,
            ),
            Err(_) => (Vec::new(), 0, 0),
        }
    }

    /// 启动后台定时同步任务（默认每 300 秒同步一次）。
    pub fn spawn_sync_worker(
        self,
        client: MihomoClient,
        sync_interval_secs: u64,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        let interval_secs = sync_interval_secs.max(30);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(interval_secs));
            // 首次同步已在启动阶段执行，跳过立刻触发的第一次 tick。
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = ticker.tick() => {
                        match self.sync_once(&client).await {
                            Ok((prov_count, node_count)) => {
                                tracing::debug!(
                                    providers = prov_count,
                                    nodes = node_count,
                                    "已刷新节点订阅归属映射"
                                );
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "定时刷新节点订阅归属失败，保留上次缓存");
                            }
                        }
                    }
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                }
            }
        })
    }
}

fn is_reject_node(node_name: &str) -> bool {
    node_name.eq_ignore_ascii_case("REJECT")
        || node_name
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("REJECT-"))
}

fn resolve_group_to_leaf(
    start_name: &str,
    proxy_entries: &HashMap<String, MihomoProxyEntry>,
    live_group_leaf: &HashMap<String, String>,
) -> String {
    if let Some(live_leaf) = live_group_leaf.get(start_name) {
        let trimmed = live_leaf.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let mut cursor = start_name.trim();
    for _ in 0..8 {
        if let Some(live_leaf) = live_group_leaf.get(cursor) {
            let trimmed = live_leaf.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        let Some(entry) = proxy_entries.get(cursor) else {
            return cursor.to_string();
        };
        match entry
            .now
            .as_deref()
            .map(str::trim)
            .filter(|val| !val.is_empty())
        {
            Some(next_name) if next_name != cursor => {
                cursor = next_name;
            }
            _ => return cursor.to_string(),
        }
    }
    cursor.to_string()
}
