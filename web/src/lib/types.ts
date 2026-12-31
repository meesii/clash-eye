export type WorkspaceTab = 'overview' | 'domains' | 'devices' | 'providers' | 'live';

export type TrustStatus = 'unknown' | 'trusted' | 'suspicious';

export type OverviewRange = '24h' | '7d' | '30d';

export type DomainRange = '1h' | '24h' | '7d' | '30d' | 'all';

export type DetailRange = '24h' | '7d' | '30d';

export type DeviceRange = '24h' | '7d' | '30d';

export type ProviderRange = '24h' | '7d' | '30d' | 'all';

export type DomainSortBy = 'upload' | 'download' | 'req_count' | 'upload_ratio' | 'first_seen';

export type SortOrder = 'desc' | 'asc';

export type DomainTrustFilter = 'all' | 'new' | 'unknown' | 'suspicious' | 'trusted';

export type LiveConnKindFilter = 'client' | 'all' | 'tunnel';

export type AlertStatusFilter = 'open' | 'all';

export type ConnLogSortBy = 'time' | 'upload' | 'download';

export interface ApiResult<TData> {
    code: number;
    msg: string;
    data: TData | null;
}

export interface SessionInfo {
    authenticated: boolean;
    version: string;
    conn_ws_online: boolean;
    log_ws_online: boolean;
    open_alert_count: number;
}

export interface TrendPoint {
    ts: number;
    label: string;
    upload_bytes: number;
    download_bytes: number;
    req_count: number;
}

export interface GeoInfo {
    country_code: string;
    country: string;
    province: string;
    city: string;
    isp: string;
    label: string;
    detail: string;
}

export interface OverviewTopDomain {
    host: string;
    upload_bytes: number;
    download_bytes: number;
    req_count: number;
    upload_ratio: number;
    trust_status: TrustStatus;
    is_new: boolean;
    first_seen_at: number;
    last_dst_ip: string;
    geo: GeoInfo | null;
}

export interface OverviewProviderShare {
    provider_name: string;
    client_upload_bytes: number;
    client_download_bytes: number;
    tunnel_upload_bytes: number;
    tunnel_download_bytes: number;
    total_bytes: number;
    req_count: number;
}

export interface OverviewData {
    range: OverviewRange;
    conn_ws_online: boolean;
    log_ws_online: boolean;
    active_client_count: number;
    active_tunnel_count: number;
    upload_speed_bps: number;
    download_speed_bps: number;
    total_upload_bytes: number;
    total_download_bytes: number;
    total_req_count: number;
    unique_domain_count: number;
    active_device_count: number;
    open_alert_count: number;
    warmup_remaining_secs: number;
    trend: TrendPoint[];
    top_upload_domains: OverviewTopDomain[];
    provider_shares: OverviewProviderShare[];
}

export interface DeviceOption {
    source_ip: string;
    alias: string;
}

export interface DomainListItem {
    host: string;
    upload_bytes: number;
    download_bytes: number;
    upload_ratio: number;
    req_count: number;
    primary_source_ip: string;
    primary_device_alias: string;
    device_count: number;
    primary_provider: string;
    first_seen_at: number;
    last_seen_at: number;
    trust_status: TrustStatus;
    is_new: boolean;
    active_conn_count: number;
    note: string;
    last_dst_ip: string;
    geo: GeoInfo | null;
}

export interface DomainListData {
    total: number;
    page: number;
    page_size: number;
    device_options: DeviceOption[];
    provider_options: string[];
    items: DomainListItem[];
}

export interface DomainListQuery {
    range: DomainRange;
    search?: string;
    source_ip?: string;
    provider?: string;
    trust?: 'all' | TrustStatus;
    only_new?: boolean;
    sort_by?: DomainSortBy;
    order?: SortOrder;
    page?: number;
    page_size?: number;
}

export interface DomainDeviceShare {
    source_ip: string;
    alias: string;
    upload_bytes: number;
    download_bytes: number;
    req_count: number;
}

export interface DomainNodeShare {
    provider_name: string;
    node_name: string;
    upload_bytes: number;
    download_bytes: number;
    req_count: number;
}

export interface ConnectionLogItem {
    id: number;
    conn_id: string;
    capture_source: 'ws_conn' | 'ws_log_short' | string;
    source_ip: string;
    source_port: number;
    host: string;
    dst_ip: string;
    dst_port: number;
    network: string;
    rule: string;
    rule_payload: string;
    group_name: string;
    node_name: string;
    provider_name: string;
    upload_bytes: number;
    download_bytes: number;
    started_at: number;
    closed_at: number;
    process_name: string | null;
    process_path: string | null;
    geo: GeoInfo | null;
}

export interface PaginatedConnectionsData {
    total: number;
    page: number;
    page_size: number;
    items: ConnectionLogItem[];
}

export interface DomainDetailData {
    host: string;
    first_seen_at: number;
    last_seen_at: number;
    first_source_ip: string;
    last_dst_ip: string;
    geo: GeoInfo | null;
    trust_status: TrustStatus;
    is_new: boolean;
    note: string;
    active_conn_count: number;
    upload_bytes: number;
    download_bytes: number;
    upload_ratio: number;
    req_count: number;
    trend: TrendPoint[];
    devices: DomainDeviceShare[];
    nodes: DomainNodeShare[];
    connection_total: number;
    connection_page_size: number;
    recent_connections: ConnectionLogItem[];
}

export interface DomainProfilePatchInput {
    trust_status?: TrustStatus;
    note?: string;
}

export interface DomainProfilePatchResult {
    host: string;
    trust_status: TrustStatus;
    note: string;
    resolved_alerts: number;
}

export interface DeviceListItem {
    source_ip: string;
    alias: string;
    note: string;
    upload_bytes: number;
    night_upload_bytes: number;
    download_bytes: number;
    req_count: number;
    unique_domain_count: number;
    active_conn_count: number;
    last_seen_at: number;
}

export interface DeviceListData {
    range: DeviceRange;
    items: DeviceListItem[];
}

export interface HourlyBarPoint {
    hour: number;
    is_night: boolean;
    upload_bytes: number;
    download_bytes: number;
    req_count: number;
}

export interface DeviceTopDomain {
    host: string;
    upload_bytes: number;
    download_bytes: number;
    req_count: number;
    trust_status: TrustStatus;
    is_new: boolean;
    last_dst_ip: string;
    geo: GeoInfo | null;
}

export interface DeviceDetailData {
    source_ip: string;
    alias: string;
    note: string;
    upload_bytes: number;
    night_upload_bytes: number;
    download_bytes: number;
    req_count: number;
    unique_domain_count: number;
    hourly_profile: HourlyBarPoint[];
    top_domains: DeviceTopDomain[];
    connection_total: number;
    connection_page_size: number;
    recent_connections: ConnectionLogItem[];
}

export interface DeviceAliasUpdateResult {
    source_ip: string;
    alias: string;
    note: string;
}

export interface ProviderStatItem {
    provider_name: string;
    total_bytes: number;
    client_bytes: number;
    tunnel_bytes: number;
    client_upload_bytes: number;
    client_download_bytes: number;
    tunnel_upload_bytes: number;
    tunnel_download_bytes: number;
    total_upload_bytes: number;
    total_download_bytes: number;
    req_count: number;
    node_count: number;
}

export interface NodeStatItem {
    provider_name: string;
    node_name: string;
    total_bytes: number;
    client_bytes: number;
    tunnel_bytes: number;
    total_upload_bytes: number;
    total_download_bytes: number;
    req_count: number;
}

export interface ProviderBillingData {
    range: ProviderRange;
    providers: ProviderStatItem[];
    nodes: NodeStatItem[];
}

export interface NodeTopDomainItem {
    host: string;
    conn_kind: 'client' | 'tunnel' | string;
    upload_bytes: number;
    download_bytes: number;
    total_bytes: number;
    req_count: number;
    last_dst_ip: string;
    geo: GeoInfo | null;
}

export interface NodeDetailListData {
    items: NodeStatItem[];
    top_domains: NodeTopDomainItem[];
}

export interface LiveConnectionItem {
    conn_id: string;
    conn_kind: 'client' | 'tunnel' | string;
    source_ip: string;
    device_alias: string;
    source_port: number;
    host: string;
    dst_ip: string;
    dst_port: number;
    network: string;
    rule: string;
    rule_payload: string;
    group_name: string;
    node_name: string;
    provider_name: string;
    dialer_chain: string[];
    upload_bytes: number;
    download_bytes: number;
    upload_speed_bps: number;
    download_speed_bps: number;
    started_at: number;
    process_name: string | null;
    process_path: string | null;
    geo: GeoInfo | null;
}

export interface LiveConnectionsData {
    conn_ws_online: boolean;
    last_snapshot_at: number;
    upload_speed_bps: number;
    download_speed_bps: number;
    active_client_count: number;
    active_tunnel_count: number;
    device_options: DeviceOption[];
    items: LiveConnectionItem[];
}

export interface LiveGlobeRouteItem {
    route_key: string;
    route_mode: 'direct' | 'proxy' | 'chain' | string;
    target_code: string;
    target_label: string;
    filter_keyword: string;
    target_lon: number;
    target_lat: number;
    relay_label: string | null;
    relay_lon: number | null;
    relay_lat: number | null;
    conn_count: number;
    upload_bytes: number;
    download_bytes: number;
    upload_speed_bps: number;
    download_speed_bps: number;
    top_host: string;
    node_label: string;
}

export interface LiveGlobeData {
    conn_ws_online: boolean;
    last_snapshot_at: number;
    upload_speed_bps: number;
    download_speed_bps: number;
    active_client_count: number;
    home_lon: number;
    home_lat: number;
    home_label: string;
    routes: LiveGlobeRouteItem[];
}

export interface AlertEventItem {
    id: number;
    rule_type: string;
    host: string;
    source_ip: string;
    device_alias: string;
    status: 'open' | 'resolved' | 'ignored';
    trust_status: TrustStatus;
    upload_bytes: number;
    req_count: number;
    detail: string;
    triggered_at: number;
    updated_at: number;
    last_dst_ip: string;
    geo: GeoInfo | null;
}

export interface AlertListData {
    open_count: number;
    items: AlertEventItem[];
}

export interface AlertPatchInput {
    status: 'resolved' | 'ignored';
    trust_status?: 'trusted' | 'suspicious';
}

export interface AlertPatchResult {
    id: number;
    status: 'resolved' | 'ignored';
    host: string;
}

export interface SettingsData {
    alert_new_domain_window_hours: number;
    alert_upload_threshold_bytes: number;
    alert_warmup_until_ts: number;
    warmup_remaining_secs: number;
    retention_days: number;
    max_db_size_mb: number;
    db_size_bytes: number;
    connection_log_rows: number;
    hourly_stat_rows: number;
    domain_profile_rows: number;
}

export interface SettingsUpdateInput {
    alert_new_domain_window_hours?: number;
    alert_upload_threshold_bytes?: number;
    end_warmup_now?: boolean;
    retention_days?: number;
    max_db_size_mb?: number;
}
