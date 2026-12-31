use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};

use crate::collector::{ConnKind, LiveConnectionItem, normalize_host};
use crate::error::{ApiJson, ApiPath, ApiQuery, ApiResponse, AppError};
use crate::geo_coords::{
    HOME_GATEWAY_LAT, HOME_GATEWAY_LON, infer_proxy_hub_coords, resolve_geo_coords,
};
use crate::geoip::GeoInfo;
use crate::routes::AppState;
use crate::storage::queries::{self, DeviceOption};

#[derive(Debug, Deserialize)]
pub struct LiveConnectionsQuery {
    pub search: Option<String>,
    pub source_ip: Option<String>,
    pub kind: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiveConnectionsData {
    pub conn_ws_online: bool,
    pub last_snapshot_at: i64,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub active_client_count: usize,
    pub active_tunnel_count: usize,
    pub device_options: Vec<DeviceOption>,
    pub items: Vec<LiveConnectionView>,
}

#[derive(Debug, Serialize)]
pub struct LiveConnectionView {
    pub conn_id: String,
    pub conn_kind: ConnKind,
    pub source_ip: String,
    pub device_alias: String,
    pub source_port: u16,
    pub host: String,
    pub dst_ip: String,
    pub dst_port: u16,
    pub network: String,
    pub rule: String,
    pub rule_payload: String,
    pub group_name: String,
    pub node_name: String,
    pub provider_name: String,
    pub dialer_chain: Vec<String>,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub started_at: i64,
    pub process_name: Option<String>,
    pub process_path: Option<String>,
    pub geo: Option<Arc<GeoInfo>>,
}

#[derive(Debug, Serialize)]
pub struct DisconnectSingleResult {
    pub disconnected: usize,
    pub conn_id: String,
}

#[derive(Debug, Deserialize)]
pub struct DisconnectHostRequest {
    pub host: String,
}

#[derive(Debug, Serialize)]
pub struct DisconnectHostResult {
    pub host: String,
    pub disconnected: usize,
}

#[derive(Debug, Serialize)]
pub struct LiveGlobeData {
    pub conn_ws_online: bool,
    pub last_snapshot_at: i64,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub active_client_count: usize,
    pub home_lon: f64,
    pub home_lat: f64,
    pub home_label: &'static str,
    pub routes: Vec<LiveGlobeRouteItem>,
}

#[derive(Debug, Serialize)]
pub struct LiveGlobeRouteItem {
    pub route_key: String,
    pub route_mode: &'static str,
    pub target_code: String,
    pub target_label: String,
    pub filter_keyword: String,
    pub target_lon: f64,
    pub target_lat: f64,
    pub relay_label: Option<String>,
    pub relay_lon: Option<f64>,
    pub relay_lat: Option<f64>,
    pub conn_count: usize,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload_speed_bps: u64,
    pub download_speed_bps: u64,
    pub top_host: String,
    pub node_label: String,
}

/// 纯内存聚合当前活跃连接的全球 3D 航线与两段式跳板折跃轨迹（零 SQLite 查询开销）。
pub async fn get_live_globe(
    State(state): State<AppState>,
) -> Result<Json<ApiResponse<LiveGlobeData>>, AppError> {
    let snap = state.collector_state.read_snapshot();
    let live_group_leaf = collect_live_group_leaves(&snap.active_connections);

    struct RouteAccum {
        route_mode: &'static str,
        target_code: String,
        target_label: String,
        filter_keyword: String,
        target_lon: f64,
        target_lat: f64,
        relay_label: Option<String>,
        relay_lon: Option<f64>,
        relay_lat: Option<f64>,
        conn_count: usize,
        upload_bytes: u64,
        download_bytes: u64,
        upload_speed_bps: u64,
        download_speed_bps: u64,
        top_host: String,
        top_host_score: u64,
        node_label: String,
    }

    let mut route_map: HashMap<String, RouteAccum> = HashMap::new();

    for conn in &snap.active_connections {
        if conn.conn_kind != ConnKind::Client {
            continue;
        }
        let Some(geo) = state
            .geoip
            .lookup(&conn.dst_ip)
            .or_else(|| state.geoip.lookup(&conn.host))
        else {
            continue;
        };
        if geo.country_code == "LAN" || geo.country_code == "UN" {
            continue;
        }

        let (target_lon, target_lat) = resolve_geo_coords(&geo);
        let is_direct = conn.node_name.eq_ignore_ascii_case("DIRECT");
        let dialer_chain = if is_direct {
            Vec::new()
        } else {
            state
                .provider_map
                .resolve_dialer_chain(&conn.node_name, &live_group_leaf)
        };

        let (route_mode, relay_opt, node_label) = if is_direct {
            ("direct", None, "本地宽带直出".to_string())
        } else if let Some(first_hop) = dialer_chain.first() {
            let full_node = format!("{} → {}", dialer_chain.join(" → "), conn.node_name);
            let relay = infer_proxy_hub_coords(first_hop).and_then(|(hub_title, r_lon, r_lat)| {
                if coords_far_apart(r_lon, r_lat, target_lon, target_lat) {
                    Some((format!("{hub_title} · {first_hop}"), r_lon, r_lat))
                } else {
                    None
                }
            });
            ("chain", relay, full_node)
        } else {
            let relay =
                infer_proxy_hub_coords(&conn.node_name).and_then(|(hub_title, r_lon, r_lat)| {
                    if coords_far_apart(r_lon, r_lat, target_lon, target_lat) {
                        Some((format!("{hub_title} · {}", conn.node_name), r_lon, r_lat))
                    } else {
                        None
                    }
                });
            ("proxy", relay, conn.node_name.clone())
        };

        let relay_key = relay_opt
            .as_ref()
            .map(|(_, lon, lat)| format!("{lon:.1},{lat:.1}"))
            .unwrap_or_default();
        let path_family = if is_direct { "direct" } else { "proxied" };
        let route_key = format!(
            "{}::{}::{:.2},{:.2}::{}",
            path_family, geo.label, target_lon, target_lat, relay_key
        );

        let conn_score = conn
            .upload_speed_bps
            .saturating_add(conn.download_speed_bps)
            .saturating_mul(1000)
            .saturating_add(conn.upload_bytes)
            .saturating_add(conn.download_bytes);

        let display_host = if !conn.host.is_empty() {
            conn.host.as_str()
        } else {
            conn.dst_ip.as_str()
        };

        let entry = route_map.entry(route_key).or_insert_with(|| {
            let (relay_label, relay_lon, relay_lat) = match relay_opt {
                Some((lbl, lon, lat)) => (Some(lbl), Some(lon), Some(lat)),
                None => (None, None, None),
            };
            RouteAccum {
                route_mode,
                target_code: geo.country_code.clone(),
                target_label: geo.label.clone(),
                filter_keyword: geo.label.clone(),
                target_lon,
                target_lat,
                relay_label,
                relay_lon,
                relay_lat,
                conn_count: 0,
                upload_bytes: 0,
                download_bytes: 0,
                upload_speed_bps: 0,
                download_speed_bps: 0,
                top_host: display_host.to_string(),
                top_host_score: conn_score,
                node_label: node_label.clone(),
            }
        });

        if route_mode == "chain" {
            entry.route_mode = "chain";
        }
        entry.conn_count += 1;
        entry.upload_bytes = entry.upload_bytes.saturating_add(conn.upload_bytes);
        entry.download_bytes = entry.download_bytes.saturating_add(conn.download_bytes);
        entry.upload_speed_bps = entry.upload_speed_bps.saturating_add(conn.upload_speed_bps);
        entry.download_speed_bps = entry
            .download_speed_bps
            .saturating_add(conn.download_speed_bps);
        if conn_score > entry.top_host_score && !display_host.is_empty() {
            entry.top_host = display_host.to_string();
            entry.top_host_score = conn_score;
            entry.node_label = node_label;
        }
    }

    let mut routes: Vec<LiveGlobeRouteItem> = route_map
        .into_iter()
        .map(|(route_key, acc)| LiveGlobeRouteItem {
            route_key,
            route_mode: acc.route_mode,
            target_code: acc.target_code,
            target_label: acc.target_label,
            filter_keyword: acc.filter_keyword,
            target_lon: acc.target_lon,
            target_lat: acc.target_lat,
            relay_label: acc.relay_label,
            relay_lon: acc.relay_lon,
            relay_lat: acc.relay_lat,
            conn_count: acc.conn_count,
            upload_bytes: acc.upload_bytes,
            download_bytes: acc.download_bytes,
            upload_speed_bps: acc.upload_speed_bps,
            download_speed_bps: acc.download_speed_bps,
            top_host: acc.top_host,
            node_label: acc.node_label,
        })
        .collect();

    routes.sort_by(|left, right| {
        let left_bps = left.upload_speed_bps.saturating_add(left.download_speed_bps);
        let right_bps = right
            .upload_speed_bps
            .saturating_add(right.download_speed_bps);
        right_bps
            .cmp(&left_bps)
            .then_with(|| {
                right
                    .upload_bytes
                    .saturating_add(right.download_bytes)
                    .cmp(&left.upload_bytes.saturating_add(left.download_bytes))
            })
            .then_with(|| left.target_label.cmp(&right.target_label))
    });
    routes.truncate(24);

    Ok(ApiResponse::ok(LiveGlobeData {
        conn_ws_online: snap.conn_ws_online,
        last_snapshot_at: snap.last_snapshot_at,
        upload_speed_bps: snap.upload_speed_bps,
        download_speed_bps: snap.download_speed_bps,
        active_client_count: snap.active_client_count,
        home_lon: HOME_GATEWAY_LON,
        home_lat: HOME_GATEWAY_LAT,
        home_label: "内网网关",
        routes,
    }))
}

fn coords_far_apart(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> bool {
    let d_lon = (lon1 - lon2).abs();
    let d_lat = (lat1 - lat2).abs();
    (d_lon * d_lon + d_lat * d_lat) > 25.0
}

/// 读取后端内存中的最新活跃连接快照，并为链式代理连接自动拼出前置跳板节点链路。
pub async fn list_live_connections(
    State(state): State<AppState>,
    ApiQuery(params): ApiQuery<LiveConnectionsQuery>,
) -> Result<Json<ApiResponse<LiveConnectionsData>>, AppError> {
    let kind_filter = match params
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
    {
        None | Some("client") => Some(ConnKind::Client),
        Some("tunnel") => Some(ConnKind::Tunnel),
        Some("all") => None,
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "不支持的 kind 参数: {other}（允许 client|tunnel|all）"
            )));
        }
    };

    let source_ip_filter = params
        .source_ip
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty());
    let search_needle = params
        .search
        .as_deref()
        .map(str::trim)
        .filter(|val| !val.is_empty())
        .map(str::to_lowercase);

    let alias_map = state
        .storage
        .query(queries::load_device_alias_only_map)
        .await?;
    let snap = state.collector_state.read_snapshot();
    let live_group_leaf = collect_live_group_leaves(&snap.active_connections);

    let mut device_ips: BTreeSet<String> = BTreeSet::new();
    for conn in &snap.active_connections {
        if conn.conn_kind == ConnKind::Client && !conn.source_ip.is_empty() {
            device_ips.insert(conn.source_ip.clone());
        }
    }
    let device_options: Vec<DeviceOption> = device_ips
        .into_iter()
        .map(|ip| {
            let alias = alias_map.get(&ip).cloned().unwrap_or_default();
            DeviceOption {
                source_ip: ip,
                alias,
            }
        })
        .collect();

    let mut items = Vec::new();
    for conn in snap.active_connections {
        if let Some(expected_kind) = kind_filter
            && conn.conn_kind != expected_kind
        {
            continue;
        }
        if let Some(expected_ip) = source_ip_filter
            && conn.source_ip != expected_ip
        {
            continue;
        }

        let device_alias = if conn.source_ip.is_empty() {
            String::new()
        } else {
            alias_map.get(&conn.source_ip).cloned().unwrap_or_default()
        };
        let dialer_chain = if conn.conn_kind == ConnKind::Client {
            state
                .provider_map
                .resolve_dialer_chain(&conn.node_name, &live_group_leaf)
        } else {
            Vec::new()
        };
        let geo = state
            .geoip
            .lookup(&conn.dst_ip)
            .or_else(|| state.geoip.lookup(&conn.host));
        let (process_name, process_path) = if conn.process_name.is_some() {
            (conn.process_name, conn.process_path)
        } else if conn.conn_kind == ConnKind::Client {
            state
                .collector_state
                .lookup_agent_process_hint(&conn.source_ip, conn.source_port, conn.started_at)
                .map(|(name, path)| (Some(name), path))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };

        if let Some(ref needle) = search_needle {
            let matched = conn.host.to_ascii_lowercase().contains(needle)
                || conn.dst_ip.to_ascii_lowercase().contains(needle)
                || conn.source_ip.to_ascii_lowercase().contains(needle)
                || device_alias.to_lowercase().contains(needle)
                || conn.node_name.to_lowercase().contains(needle)
                || conn.group_name.to_lowercase().contains(needle)
                || conn.provider_name.to_ascii_lowercase().contains(needle)
                || conn.rule_payload.to_ascii_lowercase().contains(needle)
                || process_name
                    .as_ref()
                    .is_some_and(|val| val.to_lowercase().contains(needle))
                || process_path
                    .as_ref()
                    .is_some_and(|val| val.to_lowercase().contains(needle))
                || dialer_chain
                    .iter()
                    .any(|hop| hop.to_lowercase().contains(needle))
                || geo
                    .as_ref()
                    .is_some_and(|info| info.matches_keyword(needle.as_str()));
            if !matched {
                continue;
            }
        }

        items.push(LiveConnectionView {
            conn_id: conn.conn_id,
            conn_kind: conn.conn_kind,
            source_ip: conn.source_ip,
            device_alias,
            source_port: conn.source_port,
            host: conn.host,
            dst_ip: conn.dst_ip,
            dst_port: conn.dst_port,
            network: conn.network,
            rule: conn.rule,
            rule_payload: conn.rule_payload,
            group_name: conn.group_name,
            node_name: conn.node_name,
            provider_name: conn.provider_name,
            dialer_chain,
            upload_bytes: conn.upload_bytes,
            download_bytes: conn.download_bytes,
            upload_speed_bps: conn.upload_speed_bps,
            download_speed_bps: conn.download_speed_bps,
            started_at: conn.started_at,
            process_name,
            process_path,
            geo,
        });
    }

    Ok(ApiResponse::ok(LiveConnectionsData {
        conn_ws_online: snap.conn_ws_online,
        last_snapshot_at: snap.last_snapshot_at,
        upload_speed_bps: snap.upload_speed_bps,
        download_speed_bps: snap.download_speed_bps,
        active_client_count: snap.active_client_count,
        active_tunnel_count: snap.active_tunnel_count,
        device_options,
        items,
    }))
}

fn collect_live_group_leaves(conns: &[LiveConnectionItem]) -> HashMap<String, String> {
    let mut live_group_leaf: HashMap<String, String> = HashMap::new();
    for conn in conns {
        if conn.conn_kind == ConnKind::Tunnel
            && let Some(leaf) = conn.chains.first()
        {
            for group in conn.chains.iter().skip(1) {
                live_group_leaf
                    .entry(group.clone())
                    .or_insert_with(|| leaf.clone());
            }
        }
    }
    live_group_leaf
}

/// 代理调用上游 Mihomo `DELETE /connections/{id}` 掐断单条活跃连接。
pub async fn close_live_connection(
    State(state): State<AppState>,
    ApiPath(raw_conn_id): ApiPath<String>,
) -> Result<Json<ApiResponse<DisconnectSingleResult>>, AppError> {
    let conn_id = raw_conn_id.trim().to_string();
    if conn_id.is_empty() {
        return Err(AppError::BadRequest("conn_id 不能为空".to_string()));
    }

    state
        .mihomo_client
        .close_connection(&conn_id)
        .await
        .map_err(|err| AppError::Upstream(err.to_string()))?;

    state
        .collector_state
        .remove_closed_connections(std::slice::from_ref(&conn_id));

    Ok(ApiResponse::ok(DisconnectSingleResult {
        disconnected: 1,
        conn_id,
    }))
}

/// 一键批量断开当前匹配指定域名或目标 IP 的全部活跃连接。
pub async fn disconnect_host(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<DisconnectHostRequest>,
) -> Result<Json<ApiResponse<DisconnectHostResult>>, AppError> {
    let target_host = normalize_host(&req.host);
    if target_host.is_empty() {
        return Err(AppError::BadRequest("host 不能为空".to_string()));
    }

    let snap = state.collector_state.read_snapshot();
    let target_ids: Vec<String> = snap
        .active_connections
        .into_iter()
        .filter(|conn| conn.host == target_host || conn.dst_ip == target_host)
        .map(|conn| conn.conn_id)
        .collect();

    if target_ids.is_empty() {
        return Ok(ApiResponse::ok(DisconnectHostResult {
            host: target_host,
            disconnected: 0,
        }));
    }

    let mut closed_ids = Vec::with_capacity(target_ids.len());
    let mut last_err: Option<String> = None;

    for conn_id in target_ids {
        match state.mihomo_client.close_connection(&conn_id).await {
            Ok(()) => closed_ids.push(conn_id),
            Err(err) => last_err = Some(err.to_string()),
        }
    }

    if closed_ids.is_empty()
        && let Some(err_msg) = last_err
    {
        return Err(AppError::Upstream(err_msg));
    }

    let disconnected = closed_ids.len();
    state.collector_state.remove_closed_connections(&closed_ids);

    Ok(ApiResponse::ok(DisconnectHostResult {
        host: target_host,
        disconnected,
    }))
}
