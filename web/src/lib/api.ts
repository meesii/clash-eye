import type {
    AlertListData,
    AlertPatchInput,
    AlertPatchResult,
    AlertStatusFilter,
    ApiResult,
    ConnLogSortBy,
    DetailRange,
    DeviceAliasUpdateResult,
    DeviceDetailData,
    DeviceListData,
    DeviceRange,
    DomainDetailData,
    DomainListData,
    DomainListQuery,
    DomainProfilePatchInput,
    DomainProfilePatchResult,
    LiveConnectionsData,
    LiveConnKindFilter,
    LiveGlobeData,
    NodeDetailListData,
    OverviewData,
    OverviewRange,
    PaginatedConnectionsData,
    ProviderBillingData,
    ProviderRange,
    SessionInfo,
    SettingsData,
    SettingsUpdateInput,
} from '@/lib/types';

export const SESSION_EXPIRED_EVENT = 'ce-session-expired';

const MAX_GET_CACHE_ENTRIES = 48;
const get_response_cache = new Map<string, unknown>();

function build_domains_path(params: DomainListQuery): string {
    const query = new URLSearchParams();
    query.set('range', params.range);
    if (params.search) {
        query.set('search', params.search);
    }
    if (params.source_ip) {
        query.set('source_ip', params.source_ip);
    }
    if (params.provider) {
        query.set('provider', params.provider);
    }
    if (params.trust && params.trust !== 'all') {
        query.set('trust', params.trust);
    }
    if (params.only_new) {
        query.set('only_new', 'true');
    }
    if (params.sort_by) {
        query.set('sort_by', params.sort_by);
    }
    if (params.order) {
        query.set('order', params.order);
    }
    if (params.page) {
        query.set('page', String(params.page));
    }
    if (params.page_size) {
        query.set('page_size', String(params.page_size));
    }
    return `/domains?${query.toString()}`;
}

/**
 * 统一 `/api/v1/*` 请求客户端，携带 HttpOnly 会话 Cookie，内置轻量内存 SWR 快照缓存（写操作自动失效）以消除页面切换骨架屏闪烁。
 */
const ApiClient = {
    /**
     * 同步读取某个只读 GET 路径最近一次成功的内存快照，用于跨 Tab 秒切零闪烁首帧渲染（后台仍照常发起最新请求刷新）。
     * @param path `/api/v1` 下的完整查询子路径。
     * @returns 命中的缓存对象或 `null`。
     */
    peek_cache<TData>(path: string): TData | null {
        const hit = get_response_cache.get(path);
        return (hit as TData | undefined) ?? null;
    },

    /**
     * 清空内存 GET 快照缓存（在任何写操作或登出时自动调用）。
     */
    clear_cache() {
        get_response_cache.clear();
    },

    /**
     * 构造域名列表查询路径（供组件读取内存缓存键与请求复用）。
     * @param params 域名列表筛选条件。
     * @returns 规范化查询子路径。
     */
    domains_cache_key(params: DomainListQuery): string {
        return build_domains_path(params);
    },

    /**
     * 发送后端 REST API 请求，统一包装为 `{ code, msg, data }` 结构。
     * @param path `/api/v1` 下的子路径（以 `/` 开头）。
     * @param options HTTP 方法、JSON 请求体、AbortSignal 与超时控制。
     * @returns 统一结果对象。
     */
    async request<TData>(
        path: string,
        options: {
            method?: string;
            body?: unknown;
            signal?: AbortSignal;
            timeout_ms?: number;
        } = {},
    ): Promise<ApiResult<TData>> {
        const method = (options.method || 'GET').toUpperCase();
        const headers = new Headers();
        if (options.body !== undefined) {
            headers.set('Content-Type', 'application/json');
        }

        try {
            const response = await fetch(`/api/v1${path}`, {
                method,
                credentials: 'include',
                headers,
                body: options.body !== undefined ? JSON.stringify(options.body) : undefined,
                signal: options.signal || AbortSignal.timeout(options.timeout_ms || 20000),
            });

            const parsed = (await response.json().catch(() => {
                return null;
            })) as ApiResult<TData> | null;

            if (!response.ok || !parsed || parsed.code !== 0) {
                const code = parsed?.code || response.status || 50000;
                const is_auth_check = path === '/auth/login' || path === '/auth/session';
                if (!is_auth_check && (code === 40100 || response.status === 401)) {
                    get_response_cache.clear();
                    window.dispatchEvent(new Event(SESSION_EXPIRED_EVENT));
                }
                return {
                    code,
                    msg: parsed?.msg || `请求失败（HTTP ${response.status}）`,
                    data: null,
                };
            }

            if (method === 'GET') {
                if (!path.startsWith('/auth/') && parsed.data !== null) {
                    if (get_response_cache.size >= MAX_GET_CACHE_ENTRIES && !get_response_cache.has(path)) {
                        const oldest_key = get_response_cache.keys().next().value;
                        if (oldest_key !== undefined) {
                            get_response_cache.delete(oldest_key);
                        }
                    }
                    get_response_cache.set(path, parsed.data);
                }
            } else {
                get_response_cache.clear();
            }

            return {
                code: 0,
                msg: parsed.msg || 'ok',
                data: parsed.data,
            };
        } catch (error) {
            if (error instanceof DOMException && error.name === 'AbortError') {
                return { code: -1, msg: '请求已取消', data: null };
            }
            return { code: 50300, msg: '无法连接 Clash Eye 服务，请检查网络或容器状态', data: null };
        }
    },

    /**
     * 提交面板密码登录并签发 HttpOnly 会话 Cookie。
     * @param password 面板密码。
     * @returns 会话与采集器基础状态。
     */
    async login(password: string) {
        return ApiClient.request<SessionInfo>('/auth/login', {
            method: 'POST',
            body: { password },
        });
    },

    /**
     * 退出登录并清除服务端会话 Cookie。
     * @returns 退出状态。
     */
    async logout() {
        return ApiClient.request<{ logged_out: boolean }>('/auth/logout', {
            method: 'POST',
        });
    },

    /**
     * 查询当前登录会话与双 WS 在线状态、未读告警计数。
     * @param signal 可选取消信号。
     * @returns 当前会话信息。
     */
    async get_session(signal?: AbortSignal) {
        return ApiClient.request<SessionInfo>('/auth/session', { signal });
    },

    /**
     * 获取概览页面 KPI、分时趋势、上传 Top 15 域名与订阅分布。
     * @param range 时间范围（24h | 7d | 30d）。
     * @param signal 可选取消信号。
     * @returns 概览聚合数据。
     */
    async get_overview(range: OverviewRange, signal?: AbortSignal) {
        const query = new URLSearchParams({ range });
        return ApiClient.request<OverviewData>(`/overview?${query.toString()}`, { signal });
    },

    /**
     * 分页查询域名安全审计列表。
     * @param params 筛选、排序与分页条件。
     * @param signal 可选取消信号。
     * @returns 域名列表与筛选项。
     */
    async list_domains(params: DomainListQuery, signal?: AbortSignal) {
        return ApiClient.request<DomainListData>(build_domains_path(params), { signal });
    },

    /**
     * 查询单个域名的完整审计详情（趋势、设备分布、节点分布、最近 50 条连接明细）。
     * @param host 目标域名或纯 IP。
     * @param range 统计周期（24h | 7d | 30d）。
     * @param signal 可选取消信号。
     * @returns 域名详情数据。
     */
    async get_domain_detail(host: string, range: DetailRange = '24h', signal?: AbortSignal) {
        const query = new URLSearchParams({ range });
        return ApiClient.request<DomainDetailData>(`/domains/${encodeURIComponent(host)}/detail?${query.toString()}`, {
            signal,
        });
    },

    /**
     * 分页查询单个域名的 180 天完整历史连接明细。
     * @param host 目标域名或 IP。
     * @param params 页码、每页条数与排序字段。
     * @param signal 可选取消信号。
     * @returns 分页连接明细。
     */
    async list_domain_connections(
        host: string,
        params: { page: number; page_size?: number; sort_by?: ConnLogSortBy },
        signal?: AbortSignal,
    ) {
        const query = new URLSearchParams({
            page: String(params.page),
            page_size: String(params.page_size || 30),
            sort_by: params.sort_by || 'time',
        });
        return ApiClient.request<PaginatedConnectionsData>(
            `/domains/${encodeURIComponent(host)}/connections?${query.toString()}`,
            { signal },
        );
    },

    /**
     * 更新域名信任状态或备注。
     * @param host 目标域名或纯 IP。
     * @param input 信任状态与备注字段。
     * @returns 更新后的档案状态及自动关闭的告警条数。
     */
    async update_domain_profile(host: string, input: DomainProfilePatchInput) {
        return ApiClient.request<DomainProfilePatchResult>(`/domains/${encodeURIComponent(host)}/profile`, {
            method: 'PATCH',
            body: input,
        });
    },

    /**
     * 查询内网活跃设备审计列表。
     * @param range 时间范围（24h | 7d | 30d）。
     * @param signal 可选取消信号。
     * @returns 设备统计列表。
     */
    async list_devices(range: DeviceRange, signal?: AbortSignal) {
        const query = new URLSearchParams({ range });
        return ApiClient.request<DeviceListData>(`/devices?${query.toString()}`, { signal });
    },

    /**
     * 查询单台内网设备的 24 小时上传分布、Top 上传域名与最近连接明细。
     * @param source_ip 设备内网 IP。
     * @param range 时间范围（24h | 7d | 30d）。
     * @param signal 可选取消信号。
     * @returns 设备详情数据。
     */
    async get_device_detail(source_ip: string, range: DetailRange = '7d', signal?: AbortSignal) {
        const query = new URLSearchParams({ range });
        return ApiClient.request<DeviceDetailData>(
            `/devices/${encodeURIComponent(source_ip)}/detail?${query.toString()}`,
            { signal },
        );
    },

    /**
     * 分页查询单台内网设备的 180 天完整历史连接明细。
     * @param source_ip 设备内网 IP。
     * @param params 页码、每页条数与排序字段。
     * @param signal 可选取消信号。
     * @returns 分页连接明细。
     */
    async list_device_connections(
        source_ip: string,
        params: { page: number; page_size?: number; sort_by?: ConnLogSortBy },
        signal?: AbortSignal,
    ) {
        const query = new URLSearchParams({
            page: String(params.page),
            page_size: String(params.page_size || 30),
            sort_by: params.sort_by || 'time',
        });
        return ApiClient.request<PaginatedConnectionsData>(
            `/devices/${encodeURIComponent(source_ip)}/connections?${query.toString()}`,
            { signal },
        );
    },

    /**
     * 保存内网设备的自定义备注名称。
     * @param source_ip 设备内网 IP。
     * @param input 备注名与附加说明。
     * @returns 更新后的备注记录。
     */
    async save_device_alias(source_ip: string, input: { alias: string; note?: string }) {
        return ApiClient.request<DeviceAliasUpdateResult>(`/devices/${encodeURIComponent(source_ip)}/alias`, {
            method: 'PUT',
            body: input,
        });
    },

    /**
     * 获取订阅与节点真实流量账单汇总。
     * @param range 时间范围（24h | 7d | 30d | all）。
     * @param signal 可选取消信号。
     * @returns 订阅与节点流量数据。
     */
    async get_providers_billing(range: ProviderRange, signal?: AbortSignal) {
        const query = new URLSearchParams({ range });
        return ApiClient.request<ProviderBillingData>(`/providers?${query.toString()}`, { signal });
    },

    /**
     * 查询指定订阅或单节点的流量明细及消耗 Top 域名。
     * @param params 订阅名、节点名与时间范围。
     * @param signal 可选取消信号。
     * @returns 节点排行与该节点 Top 域名。
     */
    async get_node_details(
        params: {
            provider?: string;
            node?: string;
            range: ProviderRange;
        },
        signal?: AbortSignal,
    ) {
        const query = new URLSearchParams();
        query.set('range', params.range);
        if (params.provider) {
            query.set('provider', params.provider);
        }
        if (params.node) {
            query.set('node', params.node);
        }
        return ApiClient.request<NodeDetailListData>(`/nodes?${query.toString()}`, { signal });
    },

    /**
     * 读取后端内存中的最新活跃连接快照。
     * @param params 搜索词、源 IP 过滤与连接类型过滤。
     * @param signal 可选取消信号。
     * @returns 活跃连接快照。
     */
    async list_live_connections(
        params: {
            search?: string;
            source_ip?: string;
            kind: LiveConnKindFilter;
        },
        signal?: AbortSignal,
    ) {
        const query = new URLSearchParams();
        query.set('kind', params.kind);
        if (params.search) {
            query.set('search', params.search);
        }
        if (params.source_ip) {
            query.set('source_ip', params.source_ip);
        }
        return ApiClient.request<LiveConnectionsData>(`/live/connections?${query.toString()}`, { signal });
    },

    /**
     * 读取纯内存聚合的全球 3D 实时连接航线与跳板轨迹快照。
     * @param signal 可选取消信号。
     * @returns 全球航线聚合数据。
     */
    async get_live_globe(signal?: AbortSignal) {
        return ApiClient.request<LiveGlobeData>('/live/globe', { signal });
    },

    /**
     * 断开单条 Mihomo 活跃连接。
     * @param conn_id Mihomo 连接 ID。
     * @returns 断开结果。
     */
    async disconnect_connection(conn_id: string) {
        return ApiClient.request<{ disconnected: number; conn_id: string }>(
            `/live/connections/${encodeURIComponent(conn_id)}`,
            { method: 'DELETE' },
        );
    },

    /**
     * 批量断开指定域名下的全部活跃连接。
     * @param host 目标域名或 IP。
     * @returns 实际断开的连接条数。
     */
    async disconnect_host(host: string) {
        return ApiClient.request<{ host: string; disconnected: number }>('/live/disconnect-host', {
            method: 'POST',
            body: { host },
        });
    },

    /**
     * 查询面板内新域名上传告警事件列表。
     * @param status 告警状态过滤（open | all）。
     * @param signal 可选取消信号。
     * @returns 告警列表与未处理数量。
     */
    async list_alerts(status: AlertStatusFilter, signal?: AbortSignal) {
        const query = new URLSearchParams({ status });
        return ApiClient.request<AlertListData>(`/alerts?${query.toString()}`, { signal });
    },

    /**
     * 处置单条告警事件（解决或忽略，可选同步标记域名信任状态）。
     * @param alert_id 告警 ID。
     * @param input 状态与联动信任态。
     * @returns 更新后的告警状态。
     */
    async update_alert(alert_id: number, input: AlertPatchInput) {
        return ApiClient.request<AlertPatchResult>(`/alerts/${alert_id}`, {
            method: 'PATCH',
            body: input,
        });
    },

    /**
     * 读取在线可调参数与 SQLite 磁盘水位统计。
     * @param signal 可选取消信号。
     * @returns 系统设置与数据库状态。
     */
    async get_settings(signal?: AbortSignal) {
        return ApiClient.request<SettingsData>('/settings', { signal });
    },

    /**
     * 更新系统告警阈值、学习期或数据保留参数。
     * @param input 待修改的设置项。
     * @returns 最新设置状态。
     */
    async update_settings(input: SettingsUpdateInput) {
        return ApiClient.request<SettingsData>('/settings', {
            method: 'PUT',
            body: input,
        });
    },
};

export default ApiClient;
