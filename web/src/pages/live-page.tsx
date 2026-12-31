import { memo, useCallback, useEffect, useMemo, useRef, useState, type UIEvent } from 'react';
import {
    Activity,
    ArrowRight,
    Loader2,
    Pause,
    Play,
    RefreshCw,
    Scissors,
    Search,
    Unplug,
} from 'lucide-react';
import { toast } from 'sonner';
import { CountryFlag, format_geo_tooltip } from '@/components/country-flag';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { HoverTooltip, OverflowTooltip } from '@/components/ui/tooltip';
import { usePageVisible } from '@/hooks/use-page-visible';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { LiveConnectionItem, LiveConnectionsData } from '@/lib/types';

const { cn } = StyleUtils;

type LiveSortField = 'upload_bytes' | 'upload_speed_bps' | 'download_bytes' | 'download_speed_bps' | 'started_at';

const LIVE_CACHE_PATH = '/live/connections?kind=client';
const INITIAL_VISIBLE_ROWS = 100;
const VISIBLE_STEP_ROWS = 100;

const LIVE_SORT_OPTIONS: Array<{ key: LiveSortField; label: string }> = [
    { key: 'upload_bytes', label: '按累计上传' },
    { key: 'upload_speed_bps', label: '按当前上行速率' },
    { key: 'download_bytes', label: '按累计下载' },
    { key: 'download_speed_bps', label: '按当前下行速率' },
    { key: 'started_at', label: '按最新建立' },
];

/**
 * 将连接建立时间戳格式化为简短持续时长（如 `8s`、`3m 14s`、`1h 12m`）。
 * @param started_at 建立时的 Unix 秒。
 * @param reference_ts 当前快照参考 Unix 秒。
 * @returns 等宽对齐的时长字符串。
 */
function format_live_duration(started_at: number, reference_ts: number): string {
    if (!started_at || started_at <= 0) {
        return '—';
    }
    const base_now = reference_ts > 0 ? reference_ts : Math.floor(Date.now() / 1000);
    const elapsed = Math.max(0, base_now - started_at);
    if (elapsed < 60) {
        return `${elapsed}s`;
    }
    const minutes = Math.floor(elapsed / 60);
    const seconds = elapsed % 60;
    if (minutes < 60) {
        return `${minutes}m ${String(seconds).padStart(2, '0')}s`;
    }
    const hours = Math.floor(minutes / 60);
    const rem_mins = minutes % 60;
    return `${hours}h ${String(rem_mins).padStart(2, '0')}m`;
}

/**
 * 将 Mihomo 命中规则与规则参数转换为可读中文摘要，消除碎片化的英文枚举拼接。
 * @param rule Mihomo 规则类型（如 `DomainSuffix`、`RuleSet`、`Match`）。
 * @param payload 规则命中参数（如 `chatgpt.com`、`China`）。
 * @returns 简洁直观的中文规则说明。
 */
function format_rule_summary(rule: string, payload: string): string {
    const clean_rule = rule.trim();
    const clean_payload = payload.trim();
    if (!clean_rule && !clean_payload) {
        return '默认路由';
    }
    const lower = clean_rule.toLowerCase();
    if (lower === 'match' || lower === 'final') {
        return '兜底规则';
    }
    if (lower === 'ruleset') {
        return clean_payload ? `规则集: ${clean_payload}` : '规则集匹配';
    }
    if (lower === 'domainsuffix') {
        return clean_payload ? `域名后缀: ${clean_payload}` : '域名后缀';
    }
    if (lower === 'domain') {
        return clean_payload ? `精确域名: ${clean_payload}` : '精确域名';
    }
    if (lower === 'domainkeyword') {
        return clean_payload ? `关键字: ${clean_payload}` : '域名关键字';
    }
    if (lower === 'geoip') {
        return clean_payload ? `GeoIP: ${clean_payload.toUpperCase()}` : 'GeoIP';
    }
    if (lower === 'geosite') {
        return clean_payload ? `GeoSite: ${clean_payload}` : 'GeoSite';
    }
    if (lower === 'ipcidr' || lower === 'ipcidr6') {
        return clean_payload ? `IP段: ${clean_payload}` : 'IP段匹配';
    }
    if (lower === 'dstport') {
        return clean_payload ? `目标端口: ${clean_payload}` : '目标端口';
    }
    if (lower === 'srcipcidr') {
        return clean_payload ? `源IP: ${clean_payload}` : '源IP匹配';
    }
    if (lower === 'network') {
        return clean_payload ? `协议: ${clean_payload.toUpperCase()}` : '协议匹配';
    }
    return clean_payload ? `${clean_rule}: ${clean_payload}` : clean_rule;
}

interface LiveConnectionRowProps {
    item: LiveConnectionItem;
    reference_ts: number;
    has_active_action: boolean;
    busy_single: boolean;
    busy_host: boolean;
    on_open_domain: (host: string) => void;
    on_open_device: (source_ip: string) => void;
    on_kill_single: (conn_id: string) => void;
    on_kill_host: (host: string) => void;
}

const LiveConnectionRow = memo(function LiveConnectionRow({
    item,
    reference_ts,
    has_active_action,
    busy_single,
    busy_host,
    on_open_domain,
    on_open_device,
    on_kill_single,
    on_kill_host,
}: LiveConnectionRowProps) {
    const has_dev_alias = Boolean(item.device_alias.trim());
    const has_distinct_domain = Boolean(item.host && item.host !== item.dst_ip);
    const dst_endpoint = `${item.dst_ip || item.host}${item.dst_port > 0 ? `:${item.dst_port}` : ''}`;
    const primary_target = has_distinct_domain ? item.host : dst_endpoint || '未知目标';
    const target_sub = has_distinct_domain
        ? [item.geo?.label, dst_endpoint].filter(Boolean).join(' · ')
        : item.geo?.detail || item.geo?.label || '未知归属地';

    const is_direct = item.node_name.toUpperCase() === 'DIRECT';
    const is_reject = item.node_name.toUpperCase().startsWith('REJECT');
    const has_dialer_chain = item.dialer_chain.length > 0;
    const upstream_hops_text = item.dialer_chain.join(' → ');
    const full_chain_tip = has_dialer_chain
        ? `前置跳板: ${upstream_hops_text} → 落地节点: ${item.node_name} (${FormatTools.provider_label(item.provider_name)})`
        : `${item.node_name} (${FormatTools.provider_label(item.provider_name)})`;
    const rule_text = format_rule_summary(item.rule, item.rule_payload);
    const route_sub =
        is_direct || is_reject
            ? rule_text
            : [
                  item.group_name && item.group_name !== item.node_name
                      ? `策略: ${item.group_name}`
                      : FormatTools.provider_label(item.provider_name),
                  rule_text,
              ]
                  .filter(Boolean)
                  .join(' · ');

    return (
        <tr className="h-[52px] transition-colors hover:bg-muted/30">
            <td className="px-3.5 py-1.5 align-middle">
                <button
                    type="button"
                    onClick={() => {
                        if (item.source_ip) {
                            on_open_device(item.source_ip);
                        }
                    }}
                    className={cn(
                        'block h-[18px] w-full min-w-0 text-left text-xs leading-[18px] hover:underline',
                        has_dev_alias
                            ? 'font-medium text-foreground'
                            : 'font-normal text-muted-foreground hover:text-foreground',
                    )}
                >
                    <OverflowTooltip text={has_dev_alias ? item.device_alias : '未命名设备'} />
                </button>
                <OverflowTooltip
                    text={
                        item.process_name
                            ? item.process_name
                            : `${item.source_ip}${item.source_port > 0 ? `:${item.source_port}` : ''}`
                    }
                    tooltip_text={
                        item.process_name
                            ? [
                                  `源地址: ${item.source_ip}${item.source_port > 0 ? `:${item.source_port}` : ''}`,
                                  item.process_path || `进程: ${item.process_name}`,
                              ].join('\n')
                            : undefined
                    }
                    always={Boolean(item.process_name)}
                    className={cn(
                        'mt-0.5 h-4 font-mono text-[11px] leading-4 tabular-nums',
                        item.process_name ? 'text-foreground/80' : 'text-muted-foreground',
                    )}
                />
            </td>

            <td className="px-3 py-1.5 align-middle">
                <div className="flex h-[18px] min-w-0 items-center gap-1.5 leading-[18px]">
                    {item.host ? (
                        <button
                            type="button"
                            onClick={() => {
                                on_open_domain(item.host);
                            }}
                            className="min-w-0 text-left font-mono text-[13px] font-medium text-foreground underline-offset-4 hover:underline"
                        >
                            <OverflowTooltip text={primary_target} className="selectable" />
                        </button>
                    ) : (
                        <OverflowTooltip
                            text={primary_target}
                            className="selectable font-mono text-[13px] font-medium text-foreground"
                        />
                    )}
                    <span className="shrink-0 rounded bg-muted px-1 py-0.5 font-mono text-[10px] leading-none text-muted-foreground uppercase">
                        {item.network}
                    </span>
                </div>
                <div className="mt-0.5 flex h-4 min-w-0 items-center gap-1.5 leading-4 text-[11px] text-muted-foreground">
                    <CountryFlag code={item.geo?.country_code} title={format_geo_tooltip(item.geo, dst_endpoint)} />
                    <OverflowTooltip
                        text={target_sub}
                        tooltip_text={format_geo_tooltip(item.geo, dst_endpoint)}
                        always={Boolean(item.geo?.detail)}
                        className="selectable font-mono text-[11px] tabular-nums"
                    />
                </div>
            </td>

            <td className="px-3 py-1.5 align-middle">
                {is_direct ? (
                    <div className="flex h-[18px] items-center gap-1.5 leading-[18px]">
                        <Badge variant="emerald" className="h-4 shrink-0 px-1.5 py-0 text-[10px]">
                            直连
                        </Badge>
                        <span className="text-xs font-medium text-foreground">本地宽带直出</span>
                    </div>
                ) : is_reject ? (
                    <div className="flex h-[18px] items-center gap-1.5 leading-[18px]">
                        <Badge variant="destructive" className="h-4 shrink-0 px-1.5 py-0 text-[10px]">
                            拦截
                        </Badge>
                        <span className="text-xs font-medium text-destructive">{item.node_name}</span>
                    </div>
                ) : has_dialer_chain ? (
                    <HoverTooltip content={full_chain_tip}>
                        <div className="flex h-[18px] min-w-0 items-center gap-1 leading-[18px]">
                            <span className="min-w-0 truncate text-[11px] text-muted-foreground">
                                {upstream_hops_text}
                            </span>
                            <ArrowRight className="size-3 shrink-0 text-muted-foreground" />
                            <span className="shrink-0 text-xs font-semibold text-foreground">{item.node_name}</span>
                        </div>
                    </HoverTooltip>
                ) : (
                    <OverflowTooltip
                        text={item.node_name || 'DIRECT'}
                        tooltip_text={full_chain_tip}
                        always
                        className="h-[18px] text-xs leading-[18px] font-medium text-foreground"
                    />
                )}
                <OverflowTooltip text={route_sub} className="mt-0.5 h-4 text-[11px] leading-4 text-muted-foreground" />
            </td>

            <td className="px-2 py-1.5 text-right align-middle font-mono text-[11px] whitespace-nowrap tabular-nums">
                <div className={cn(item.upload_speed_bps > 0 ? 'font-medium text-foreground' : 'text-muted-foreground')}>
                    ↑ {FormatTools.format_speed(item.upload_speed_bps)}
                </div>
                <div className="text-muted-foreground">↓ {FormatTools.format_speed(item.download_speed_bps)}</div>
            </td>

            <td className="px-2 text-right align-middle font-mono text-xs font-semibold whitespace-nowrap text-foreground tabular-nums">
                {FormatTools.format_bytes(item.upload_bytes)}
            </td>

            <td className="px-2 text-right align-middle font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                {FormatTools.format_bytes(item.download_bytes)}
            </td>

            <td className="px-2 text-right align-middle font-mono text-[11px] whitespace-nowrap text-muted-foreground tabular-nums">
                {format_live_duration(item.started_at, reference_ts)}
            </td>

            <td className="pr-3.5 pl-2 text-right align-middle whitespace-nowrap">
                <div className="inline-flex items-center justify-end gap-1">
                    <HoverTooltip content="断开此条连接">
                        <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            disabled={has_active_action}
                            onClick={() => {
                                on_kill_single(item.conn_id);
                            }}
                            className="h-6 px-2 text-[11px] hover:border-destructive/40 hover:text-destructive"
                        >
                            {busy_single ? <Loader2 className="size-3 animate-spin" /> : <Scissors className="size-3" />}
                            断开
                        </Button>
                    </HoverTooltip>

                    {item.host && (
                        <HoverTooltip content={`断开 ${item.host} 的全部活跃连接`}>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon-sm"
                                disabled={has_active_action}
                                aria-label={`断开 ${item.host} 全部连接`}
                                onClick={() => {
                                    on_kill_host(item.host);
                                }}
                                className="size-6 text-muted-foreground hover:text-destructive"
                            >
                                {busy_host ? <Loader2 className="size-3 animate-spin" /> : <Unplug className="size-3.5" />}
                            </Button>
                        </HoverTooltip>
                    )}
                </div>
            </td>
        </tr>
    );
});

interface LivePageProps {
    preset_search?: string;
    preset_nonce?: number;
    on_open_domain: (host: string) => void;
    on_open_device: (source_ip: string) => void;
    on_sync_conn_ws: (online: boolean) => void;
}

/**
 * 实时活跃连接工作台：展示内网设备的真实上网连接，按「源设备 -> 访问目标 -> 出口线路（含完整跳板链）」流向排布；
 * 采用懒挂载 Tooltip、`React.memo` 行级隔离、渐进式滚动窗口与后台标签页暂停轮询以保证高并发连接下的低 CPU 占用。
 * @param props 预设过滤词、打开域名抽屉、设备抽屉与 WS 状态同步回调。
 * @returns 实时连接页面组件。
 */
export function LivePage({
    preset_search,
    preset_nonce,
    on_open_domain,
    on_open_device,
    on_sync_conn_ws,
}: LivePageProps) {
    const page_visible = usePageVisible();
    const [source_ip, set_source_ip] = useState('__all__');
    const [search_text, set_search_text] = useState(() => {
        return preset_search || '';
    });
    const [sort_by, set_sort_by] = useState<LiveSortField>('upload_bytes');
    const [paused, set_paused] = useState(false);
    const [visible_limit, set_visible_limit] = useState(INITIAL_VISIBLE_ROWS);
    const applied_nonce_ref = useRef(preset_nonce || 0);

    useEffect(() => {
        if (preset_nonce && preset_nonce !== applied_nonce_ref.current) {
            applied_nonce_ref.current = preset_nonce;
            set_source_ip('__all__');
            set_search_text(preset_search || '');
        }
    }, [preset_nonce, preset_search]);

    const [snapshot, set_snapshot] = useState<LiveConnectionsData | null>(() => {
        return ApiClient.peek_cache<LiveConnectionsData>(LIVE_CACHE_PATH);
    });
    const [initial_loading, set_initial_loading] = useState<boolean>(() => {
        return ApiClient.peek_cache<LiveConnectionsData>(LIVE_CACHE_PATH) === null;
    });
    const [error_msg, set_error_msg] = useState('');
    const [acting_key, set_acting_key] = useState<string | null>(null);

    const search_input_ref = useRef<HTMLInputElement>(null);
    const request_seq_ref = useRef(0);

    const fetch_snapshot = useCallback(
        async (silent: boolean, signal?: AbortSignal) => {
            const current_seq = request_seq_ref.current + 1;
            request_seq_ref.current = current_seq;

            if (!silent) {
                set_initial_loading(true);
                set_error_msg('');
            }
            const result = await ApiClient.list_live_connections({ kind: 'client' }, signal);
            if (signal?.aborted || current_seq !== request_seq_ref.current) {
                return;
            }
            set_initial_loading(false);
            if (result.code !== 0 || !result.data) {
                if (!silent) {
                    set_error_msg(result.msg);
                }
                return;
            }
            set_snapshot(result.data);
            set_error_msg('');
            on_sync_conn_ws(result.data.conn_ws_online);
        },
        [on_sync_conn_ws],
    );

    useEffect(() => {
        const has_cached = ApiClient.peek_cache<LiveConnectionsData>(LIVE_CACHE_PATH) !== null;
        const controller = new AbortController();
        void fetch_snapshot(has_cached, controller.signal);
        return () => {
            controller.abort();
        };
    }, [fetch_snapshot]);

    useEffect(() => {
        if (paused || !page_visible) {
            return;
        }
        const timer = window.setInterval(() => {
            void fetch_snapshot(true);
        }, 2000);
        return () => {
            window.clearInterval(timer);
        };
    }, [fetch_snapshot, page_visible, paused]);

    useEffect(() => {
        set_visible_limit(INITIAL_VISIBLE_ROWS);
    }, [search_text, sort_by, source_ip]);

    useEffect(() => {
        const on_key_down = (event: KeyboardEvent) => {
            if (event.key !== '/' || event.ctrlKey || event.metaKey || event.altKey) {
                return;
            }
            const target = event.target as HTMLElement | null;
            if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable)) {
                return;
            }
            event.preventDefault();
            search_input_ref.current?.focus();
        };
        window.addEventListener('keydown', on_key_down);
        return () => {
            window.removeEventListener('keydown', on_key_down);
        };
    }, []);

    const sorted_items = useMemo(() => {
        if (!snapshot) {
            return [];
        }
        const needle = search_text.trim().toLowerCase();
        const filtered = snapshot.items.filter((item) => {
            if (source_ip !== '__all__' && item.source_ip !== source_ip) {
                return false;
            }
            if (!needle) {
                return true;
            }
            return (
                item.host.toLowerCase().includes(needle) ||
                item.dst_ip.toLowerCase().includes(needle) ||
                item.source_ip.toLowerCase().includes(needle) ||
                item.device_alias.toLowerCase().includes(needle) ||
                item.node_name.toLowerCase().includes(needle) ||
                item.group_name.toLowerCase().includes(needle) ||
                item.provider_name.toLowerCase().includes(needle) ||
                item.rule.toLowerCase().includes(needle) ||
                item.rule_payload.toLowerCase().includes(needle) ||
                item.dialer_chain.some((hop) => {
                    return hop.toLowerCase().includes(needle);
                }) ||
                (item.process_name?.toLowerCase().includes(needle) ?? false) ||
                (item.process_path?.toLowerCase().includes(needle) ?? false) ||
                (item.geo?.country_code.toLowerCase().includes(needle) ?? false) ||
                (item.geo?.label.toLowerCase().includes(needle) ?? false) ||
                (item.geo?.detail.toLowerCase().includes(needle) ?? false) ||
                String(item.dst_port).includes(needle) ||
                String(item.source_port).includes(needle)
            );
        });
        return filtered.sort((left, right) => {
            return right[sort_by] - left[sort_by];
        });
    }, [search_text, snapshot, sort_by, source_ip]);

    const visible_items = useMemo(() => {
        if (sorted_items.length <= visible_limit) {
            return sorted_items;
        }
        return sorted_items.slice(0, visible_limit);
    }, [sorted_items, visible_limit]);

    const handle_table_scroll = useCallback(
        (event: UIEvent<HTMLDivElement>) => {
            if (visible_limit >= sorted_items.length) {
                return;
            }
            const el = event.currentTarget;
            if (el.scrollHeight - el.scrollTop - el.clientHeight < 260) {
                set_visible_limit((prev) => {
                    return Math.min(sorted_items.length, prev + VISIBLE_STEP_ROWS);
                });
            }
        },
        [sorted_items.length, visible_limit],
    );

    /**
     * 断开单条活跃连接。
     * @param conn_id 活跃连接 ID。
     */
    const handle_kill_single = useCallback(async (conn_id: string) => {
        set_acting_key((prev_busy) => {
            return prev_busy ? prev_busy : conn_id;
        });
        const result = await ApiClient.disconnect_connection(conn_id);
        set_acting_key(null);
        if (result.code !== 0) {
            toast.error(result.msg);
            return;
        }
        set_snapshot((prev) => {
            if (!prev) {
                return prev;
            }
            return {
                ...prev,
                items: prev.items.filter((row) => {
                    return row.conn_id !== conn_id;
                }),
            };
        });
        toast.success('已断开该条连接');
    }, []);

    /**
     * 一键断开指定域名或目标 IP 下的全部活跃连接。
     * @param host 目标域名或地址。
     */
    const handle_kill_host = useCallback(
        async (host: string) => {
            if (!host) {
                return;
            }
            set_acting_key((prev_busy) => {
                return prev_busy ? prev_busy : `host:${host}`;
            });
            const result = await ApiClient.disconnect_host(host);
            set_acting_key(null);
            if (result.code !== 0 || !result.data) {
                toast.error(result.msg);
                return;
            }
            toast.success(`已断开 ${host} 的 ${result.data.disconnected} 条活跃连接`);
            void fetch_snapshot(true);
        },
        [fetch_snapshot],
    );

    const has_active_action = acting_key !== null;
    const reference_ts = snapshot?.last_snapshot_at || 0;

    return (
        <main className="mx-auto flex min-h-0 w-full max-w-[1200px] flex-1 flex-col px-3 py-4 sm:px-6 sm:py-5">
            <div className="mb-3 flex shrink-0 flex-wrap items-center justify-between gap-2 lg:flex-nowrap">
                <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2 sm:flex-nowrap">
                    <Select
                        value={source_ip}
                        onValueChange={(val) => {
                            set_source_ip(val);
                        }}
                    >
                        <SelectTrigger aria-label="按设备过滤" className="w-[168px] shrink-0">
                            <SelectValue placeholder="全部内网设备" />
                        </SelectTrigger>
                        <SelectContent>
                            <SelectItem value="__all__">全部内网设备</SelectItem>
                            {(snapshot?.device_options || []).map((dev) => {
                                return (
                                    <SelectItem key={dev.source_ip} value={dev.source_ip}>
                                        {dev.alias ? `${dev.alias} (${dev.source_ip})` : dev.source_ip}
                                    </SelectItem>
                                );
                            })}
                        </SelectContent>
                    </Select>

                    <Select
                        value={sort_by}
                        onValueChange={(val) => {
                            set_sort_by(val as LiveSortField);
                        }}
                    >
                        <SelectTrigger aria-label="实时连接排序" className="w-[136px] shrink-0">
                            <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                            {LIVE_SORT_OPTIONS.map((opt) => {
                                return (
                                    <SelectItem key={opt.key} value={opt.key}>
                                        {opt.label}
                                    </SelectItem>
                                );
                            })}
                        </SelectContent>
                    </Select>

                    <div className="relative flex min-w-[180px] flex-1 items-center rounded-md border border-input bg-background shadow-xs focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/20 sm:max-w-[290px]">
                        <Search className="ml-2.5 size-3.5 shrink-0 text-muted-foreground" />
                        <Input
                            ref={search_input_ref}
                            aria-label="搜索实时连接设备、域名、IP 或节点"
                            placeholder="过滤设备、域名、归属地或节点（/）"
                            value={search_text}
                            maxLength={200}
                            onChange={(event) => {
                                set_search_text(event.target.value);
                            }}
                            on_clear={() => {
                                set_search_text('');
                            }}
                            wrapper_class_name="flex-1"
                            className="h-8 border-0 bg-transparent px-2 text-base shadow-none focus-visible:ring-0 sm:text-xs"
                        />
                    </div>

                    {(search_text.trim() !== '' || source_ip !== '__all__') && (
                        <Button
                            type="button"
                            variant="ghost"
                            size="xs"
                            onClick={() => {
                                set_search_text('');
                                set_source_ip('__all__');
                            }}
                            className="shrink-0 text-muted-foreground"
                        >
                            重置过滤
                        </Button>
                    )}
                </div>

                <div className="flex shrink-0 items-center gap-2 font-mono text-xs whitespace-nowrap tabular-nums">
                    {snapshot && (
                        <div className="flex items-center gap-2.5 rounded-md border border-border bg-card px-3 py-1.5">
                            <span className="text-foreground">↑ {FormatTools.format_speed(snapshot.upload_speed_bps)}</span>
                            <span className="text-muted-foreground">↓ {FormatTools.format_speed(snapshot.download_speed_bps)}</span>
                            <span className="hidden text-muted-foreground md:inline">
                                · <strong className="text-foreground">{FormatTools.format_number(sorted_items.length)}</strong> 条连接
                            </span>
                        </div>
                    )}

                    <Button
                        type="button"
                        variant={paused ? 'default' : 'outline'}
                        size="sm"
                        onClick={() => {
                            set_paused((prev) => {
                                return !prev;
                            });
                        }}
                    >
                        {paused ? (
                            <>
                                <Play className="size-3.5" />
                                继续刷新
                            </>
                        ) : (
                            <>
                                <Pause className="size-3.5" />
                                2s 实时中
                            </>
                        )}
                    </Button>

                    <HoverTooltip content="立即刷新快照">
                        <Button
                            type="button"
                            variant="outline"
                            size="icon"
                            aria-label="立即刷新快照"
                            onClick={() => {
                                void fetch_snapshot(false);
                            }}
                        >
                            <RefreshCw className={cn('size-3.5', initial_loading && 'animate-spin')} />
                        </Button>
                    </HoverTooltip>
                </div>
            </div>

            <section aria-label="内网设备实时上网连接列表" className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-border bg-card">
                {initial_loading && !snapshot ? (
                    <div className="divide-y divide-border/70">
                        {Array.from({ length: 10 }).map((_, index) => {
                            return (
                                <div key={index} className="flex h-[52px] items-center gap-4 px-4">
                                    <div className="h-3.5 w-32 animate-pulse rounded bg-muted" />
                                    <div className="h-3.5 w-56 animate-pulse rounded bg-muted" />
                                    <div className="h-3.5 w-48 animate-pulse rounded bg-muted" />
                                    <div className="ml-auto h-3.5 w-24 animate-pulse rounded bg-muted" />
                                </div>
                            );
                        })}
                    </div>
                ) : error_msg && !snapshot ? (
                    <div className="flex flex-1 flex-col items-center justify-center px-6 py-16 text-center">
                        <p className="text-sm font-medium text-foreground">读取实时连接失败</p>
                        <p className="mt-1 text-xs text-muted-foreground">{error_msg}</p>
                        <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            className="mt-4"
                            onClick={() => {
                                void fetch_snapshot(false);
                            }}
                        >
                            重试
                        </Button>
                    </div>
                ) : sorted_items.length === 0 ? (
                    <div className="flex flex-1 flex-col items-center justify-center px-6 py-16 text-center">
                        <div className="mb-3 flex size-10 items-center justify-center rounded-lg border border-border bg-muted/50 text-muted-foreground">
                            <Activity className="size-4" />
                        </div>
                        <p className="text-sm font-medium text-foreground">当前没有匹配的设备活跃连接</p>
                        <p className="mt-1 text-xs text-muted-foreground">
                            {snapshot && !snapshot.conn_ws_online
                                ? 'Mihomo /connections WebSocket 当前离线，正在自动重连'
                                : '可尝试清除过滤条件或选择其他内网设备'}
                        </p>
                    </div>
                ) : (
                    <div onScroll={handle_table_scroll} className="min-h-0 flex-1 overflow-auto overscroll-contain">
                        <table className="w-full min-w-[980px] table-fixed border-collapse text-left">
                            <thead>
                                <tr className="h-10 text-xs font-medium text-muted-foreground">
                                    <th className="sticky top-0 z-10 w-[154px] bg-muted px-3.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        源设备
                                    </th>
                                    <th className="sticky top-0 z-10 bg-muted px-3 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        访问目标（域名 / 归属地）
                                    </th>
                                    <th className="sticky top-0 z-10 w-[258px] bg-muted px-3 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        出口线路（策略 / 节点链路）
                                    </th>
                                    <th className="sticky top-0 z-10 w-[104px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        当前速率
                                    </th>
                                    <th className="sticky top-0 z-10 w-[84px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        累计上传
                                    </th>
                                    <th className="sticky top-0 z-10 w-[84px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        累计下载
                                    </th>
                                    <th className="sticky top-0 z-10 w-[68px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        时长
                                    </th>
                                    <th className="sticky top-0 z-10 w-[108px] bg-muted pr-3.5 pl-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        断连处置
                                    </th>
                                </tr>
                            </thead>
                            <tbody className="divide-y divide-border/70">
                                {visible_items.map((item) => {
                                    return (
                                        <LiveConnectionRow
                                            key={item.conn_id}
                                            item={item}
                                            reference_ts={reference_ts}
                                            has_active_action={has_active_action}
                                            busy_single={acting_key === item.conn_id}
                                            busy_host={acting_key === `host:${item.host}`}
                                            on_open_domain={on_open_domain}
                                            on_open_device={on_open_device}
                                            on_kill_single={handle_kill_single}
                                            on_kill_host={handle_kill_host}
                                        />
                                    );
                                })}
                            </tbody>
                        </table>
                    </div>
                )}
            </section>
        </main>
    );
}
