use std::collections::HashMap;
use std::sync::Arc;

use rusqlite::{Connection, params};
use serde::Serialize;

use crate::error::AppError;
use crate::geoip::{GeoInfo, GeoIpService};
use crate::storage::queries::{TimeRange, resolve_domain_ip_and_geo};

#[derive(Debug, Serialize)]
pub struct ProviderBillingData {
    pub range: String,
    pub providers: Vec<ProviderBillingItem>,
    pub nodes: Vec<NodeBillingItem>,
}

#[derive(Debug, Serialize)]
pub struct ProviderBillingItem {
    pub provider_name: String,
    pub total_bytes: u64,
    pub client_bytes: u64,
    pub tunnel_bytes: u64,
    pub client_upload_bytes: u64,
    pub client_download_bytes: u64,
    pub tunnel_upload_bytes: u64,
    pub tunnel_download_bytes: u64,
    pub total_upload_bytes: u64,
    pub total_download_bytes: u64,
    pub req_count: u64,
    pub node_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeBillingItem {
    pub provider_name: String,
    pub node_name: String,
    pub total_bytes: u64,
    pub client_bytes: u64,
    pub tunnel_bytes: u64,
    pub total_upload_bytes: u64,
    pub total_download_bytes: u64,
    pub req_count: u64,
}

#[derive(Debug, Serialize)]
pub struct NodeDetailListData {
    pub items: Vec<NodeBillingItem>,
    pub top_domains: Vec<NodeTopDomainItem>,
}

#[derive(Debug, Serialize)]
pub struct NodeTopDomainItem {
    pub host: String,
    pub conn_kind: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub total_bytes: u64,
    pub req_count: u64,
    pub last_dst_ip: String,
    pub geo: Option<Arc<GeoInfo>>,
}

struct NodeRawSplit {
    provider_name: String,
    node_name: String,
    client_up: u64,
    client_down: u64,
    tunnel_up: u64,
    tunnel_down: u64,
    req_count: u64,
}

impl NodeRawSplit {
    fn into_node_item(self) -> NodeBillingItem {
        let client_bytes = self.client_up.saturating_add(self.client_down);
        let tunnel_bytes = self.tunnel_up.saturating_add(self.tunnel_down);
        let total_upload_bytes = self.client_up.saturating_add(self.tunnel_up);
        let total_download_bytes = self.client_down.saturating_add(self.tunnel_down);
        let total_bytes = client_bytes.saturating_add(tunnel_bytes);
        NodeBillingItem {
            provider_name: self.provider_name,
            node_name: self.node_name,
            total_bytes,
            client_bytes,
            tunnel_bytes,
            total_upload_bytes,
            total_download_bytes,
            req_count: self.req_count,
        }
    }
}

/// 查询订阅与节点真实流量账单，严格拆分直出业务流量（`client`）与链式中转隧道流量（`tunnel`）。
pub fn query_provider_billing(
    conn: &Connection,
    range: TimeRange,
    now_ts: i64,
) -> Result<ProviderBillingData, AppError> {
    let start_opt = range.start_hour_ts(now_ts);
    let node_splits = load_node_billing_splits(conn, start_opt, None, None)?;

    #[derive(Default)]
    struct ProvAgg {
        client_up: u64,
        client_down: u64,
        tunnel_up: u64,
        tunnel_down: u64,
        reqs: u64,
        node_count: usize,
    }

    let mut prov_map: HashMap<String, ProvAgg> = HashMap::new();
    let mut nodes = Vec::with_capacity(node_splits.len());

    for split in node_splits {
        let entry = prov_map.entry(split.provider_name.clone()).or_default();
        entry.client_up = entry.client_up.saturating_add(split.client_up);
        entry.client_down = entry.client_down.saturating_add(split.client_down);
        entry.tunnel_up = entry.tunnel_up.saturating_add(split.tunnel_up);
        entry.tunnel_down = entry.tunnel_down.saturating_add(split.tunnel_down);
        entry.reqs = entry.reqs.saturating_add(split.req_count);
        entry.node_count += 1;

        nodes.push(split.into_node_item());
    }

    let mut providers: Vec<ProviderBillingItem> = prov_map
        .into_iter()
        .map(|(provider_name, agg)| {
            let client_bytes = agg.client_up.saturating_add(agg.client_down);
            let tunnel_bytes = agg.tunnel_up.saturating_add(agg.tunnel_down);
            let total_upload_bytes = agg.client_up.saturating_add(agg.tunnel_up);
            let total_download_bytes = agg.client_down.saturating_add(agg.tunnel_down);
            let total_bytes = client_bytes.saturating_add(tunnel_bytes);
            ProviderBillingItem {
                provider_name,
                total_bytes,
                client_bytes,
                tunnel_bytes,
                client_upload_bytes: agg.client_up,
                client_download_bytes: agg.client_down,
                tunnel_upload_bytes: agg.tunnel_up,
                tunnel_download_bytes: agg.tunnel_down,
                total_upload_bytes,
                total_download_bytes,
                req_count: agg.reqs,
                node_count: agg.node_count,
            }
        })
        .collect();

    providers.sort_by(|left, right| {
        right
            .total_bytes
            .cmp(&left.total_bytes)
            .then_with(|| left.provider_name.cmp(&right.provider_name))
    });
    nodes.sort_by(|left, right| {
        right
            .total_bytes
            .cmp(&left.total_bytes)
            .then_with(|| left.provider_name.cmp(&right.provider_name))
            .then_with(|| left.node_name.cmp(&right.node_name))
    });

    Ok(ProviderBillingData {
        range: range.as_str().to_string(),
        providers,
        nodes,
    })
}

/// 查询节点流量排行及关联消耗最大的 Top 域名列表（支持按订阅或单节点筛选）。
pub fn query_node_details(
    conn: &Connection,
    geoip: &GeoIpService,
    provider_filter: Option<&str>,
    node_filter: Option<&str>,
    range: TimeRange,
    now_ts: i64,
) -> Result<NodeDetailListData, AppError> {
    let start_opt = range.start_hour_ts(now_ts);
    let clean_prov = provider_filter.map(str::trim).filter(|val| !val.is_empty());
    let clean_node = node_filter.map(str::trim).filter(|val| !val.is_empty());

    let splits = load_node_billing_splits(conn, start_opt, clean_prov, clean_node)?;
    let mut items: Vec<NodeBillingItem> = splits
        .into_iter()
        .map(NodeRawSplit::into_node_item)
        .collect();
    items.sort_by(|left, right| {
        right
            .total_bytes
            .cmp(&left.total_bytes)
            .then_with(|| left.provider_name.cmp(&right.provider_name))
            .then_with(|| left.node_name.cmp(&right.node_name))
    });

    let mut top_domains = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT
                 h.host,
                 h.conn_kind,
                 SUM(h.upload_bytes) AS up_b,
                 SUM(h.download_bytes) AS down_b,
                 SUM(h.upload_bytes + h.download_bytes) AS total_b,
                 SUM(h.req_count) AS req_c,
                 COALESCE(dp.last_dst_ip, '')
             FROM hourly_stats h
             LEFT JOIN domain_profiles dp ON dp.host = h.host
             WHERE (?1 IS NULL OR h.hour_ts >= ?1)
               AND (?2 IS NULL OR h.provider_name = ?2)
               AND (?3 IS NULL OR h.node_name = ?3)
             GROUP BY h.host, h.conn_kind
             ORDER BY total_b DESC, h.host ASC
             LIMIT 30",
        )?;
        let rows = stmt.query_map(params![start_opt, clean_prov, clean_node], |row| {
            let host: String = row.get(0)?;
            let stored_ip: String = row.get(6)?;
            let (last_dst_ip, geo) =
                resolve_domain_ip_and_geo(geoip, &host, Some(&stored_ip), None);
            Ok(NodeTopDomainItem {
                host,
                conn_kind: row.get(1)?,
                upload_bytes: row.get::<_, i64>(2)?.max(0) as u64,
                download_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                total_bytes: row.get::<_, i64>(4)?.max(0) as u64,
                req_count: row.get::<_, i64>(5)?.max(0) as u64,
                last_dst_ip,
                geo,
            })
        })?;
        for row_res in rows {
            top_domains.push(row_res?);
        }
    }

    Ok(NodeDetailListData { items, top_domains })
}

fn load_node_billing_splits(
    conn: &Connection,
    start_opt: Option<i64>,
    provider_filter: Option<&str>,
    node_filter: Option<&str>,
) -> Result<Vec<NodeRawSplit>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT
             provider_name,
             node_name,
             SUM(CASE WHEN conn_kind = 'client' THEN upload_bytes ELSE 0 END),
             SUM(CASE WHEN conn_kind = 'client' THEN download_bytes ELSE 0 END),
             SUM(CASE WHEN conn_kind = 'tunnel' THEN upload_bytes ELSE 0 END),
             SUM(CASE WHEN conn_kind = 'tunnel' THEN download_bytes ELSE 0 END),
             SUM(req_count)
         FROM hourly_stats
         WHERE (?1 IS NULL OR hour_ts >= ?1)
           AND (?2 IS NULL OR provider_name = ?2)
           AND (?3 IS NULL OR node_name = ?3)
         GROUP BY provider_name, node_name",
    )?;
    let rows = stmt.query_map(params![start_opt, provider_filter, node_filter], |row| {
        Ok(NodeRawSplit {
            provider_name: row.get(0)?,
            node_name: row.get(1)?,
            client_up: row.get::<_, i64>(2)?.max(0) as u64,
            client_down: row.get::<_, i64>(3)?.max(0) as u64,
            tunnel_up: row.get::<_, i64>(4)?.max(0) as u64,
            tunnel_down: row.get::<_, i64>(5)?.max(0) as u64,
            req_count: row.get::<_, i64>(6)?.max(0) as u64,
        })
    })?;

    let mut out = Vec::new();
    for row_res in rows {
        out.push(row_res?);
    }
    Ok(out)
}
