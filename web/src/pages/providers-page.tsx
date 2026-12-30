import { useCallback, useEffect, useMemo, useState, type UIEvent } from 'react';
import { ArrowUpRight, Layers, RefreshCw, Search, Server, X } from 'lucide-react';
import { Badge } from '@/components/ui/badge';
import { GeoFlagIcon } from '@/components/country-flag';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { OverflowTooltip } from '@/components/ui/tooltip';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { NodeStatItem, NodeTopDomainItem, ProviderBillingData, ProviderRange } from '@/lib/types';

const { cn } = StyleUtils;

const PROVIDER_RANGES: Array<{ key: ProviderRange; label: string }> = [
    { key: '24h', label: '24 小时' },
    { key: '7d', label: '7 天' },
    { key: '30d', label: '30 天' },
    { key: 'all', label: '全部历史' },
];

interface ProvidersPageProps {
    mutation_tick: number;
    on_open_domain: (host: string) => void;
}

/**
 * 订阅与节点真实流量账单工作台：上半区按订阅拆分「业务直出」与「链式隧道」真实字节，下半区展示节点排行并支持点击查看节点消耗 Top 域名。
 * @param props 全局变更信号与联动打开域名详情回调。
 * @returns 订阅与节点账单页面组件。
 */
export function ProvidersPage({ mutation_tick, on_open_domain }: ProvidersPageProps) {
    const [range, set_range] = useState<ProviderRange>('24h');
    const [billing, set_billing] = useState<ProviderBillingData | null>(() => {
        return ApiClient.peek_cache<ProviderBillingData>('/providers?range=24h');
    });
    const [loading, set_loading] = useState<boolean>(() => {
        return ApiClient.peek_cache<ProviderBillingData>('/providers?range=24h') === null;
    });
    const [error_msg, set_error_msg] = useState('');
    const [reload_nonce, set_reload_nonce] = useState(0);

    const [selected_provider, set_selected_provider] = useState<string | null>(null);
    const [node_search, set_node_search] = useState('');
    const [visible_nodes_limit, set_visible_nodes_limit] = useState(80);
    const [selected_node, set_selected_node] = useState<{ provider_name: string; node_name: string } | null>(null);
    const [node_domains, set_node_domains] = useState<NodeTopDomainItem[]>([]);
    const [loading_node_domains, set_loading_node_domains] = useState(false);

    const load_billing = useCallback(
        async (signal?: AbortSignal) => {
            const cached = ApiClient.peek_cache<ProviderBillingData>(`/providers?range=${range}`);
            if (cached) {
                set_billing(cached);
            } else {
                set_loading(true);
            }
            set_error_msg('');
            const result = await ApiClient.get_providers_billing(range, signal);
            if (signal?.aborted) {
                return;
            }
            set_loading(false);
            if (result.code !== 0 || !result.data) {
                set_error_msg(result.msg);
                return;
            }
            set_billing(result.data);
        },
        [range],
    );

    useEffect(() => {
        const controller = new AbortController();
        void load_billing(controller.signal);
        return () => {
            controller.abort();
        };
    }, [load_billing, mutation_tick, reload_nonce]);

    useEffect(() => {
        if (!selected_node) {
            set_node_domains([]);
            return;
        }
        const controller = new AbortController();
        const fetch_node_top = async () => {
            set_loading_node_domains(true);
            const result = await ApiClient.get_node_details(
                {
                    provider: selected_node.provider_name,
                    node: selected_node.node_name,
                    range,
                },
                controller.signal,
            );
            if (controller.signal.aborted) {
                return;
            }
            set_loading_node_domains(false);
            if (result.code === 0 && result.data) {
                set_node_domains(result.data.top_domains);
            }
        };
        void fetch_node_top();
        return () => {
            controller.abort();
        };
    }, [range, reload_nonce, selected_node]);

    const filtered_nodes = useMemo(() => {
        if (!billing) {
            return [];
        }
        const needle = node_search.trim().toLowerCase();
        const list = billing.nodes.filter((node) => {
            if (selected_provider && node.provider_name !== selected_provider) {
                return false;
            }
            if (!needle) {
                return true;
            }
            return (
                node.node_name.toLowerCase().includes(needle) ||
                node.provider_name.toLowerCase().includes(needle) ||
                FormatTools.provider_label(node.provider_name).toLowerCase().includes(needle)
            );
        });
        return [...list].sort((left, right) => {
            return right.total_bytes - left.total_bytes;
        });
    }, [billing, node_search, selected_provider]);

    useEffect(() => {
        set_visible_nodes_limit(80);
    }, [node_search, range, selected_provider]);

    const visible_nodes = useMemo(() => {
        if (filtered_nodes.length <= visible_nodes_limit) {
            return filtered_nodes;
        }
        return filtered_nodes.slice(0, visible_nodes_limit);
    }, [filtered_nodes, visible_nodes_limit]);

    const handle_nodes_scroll = useCallback(
        (event: UIEvent<HTMLDivElement>) => {
            if (visible_nodes_limit >= filtered_nodes.length) {
                return;
            }
            const el = event.currentTarget;
            if (el.scrollHeight - el.scrollTop - el.clientHeight < 200) {
                set_visible_nodes_limit((prev) => {
                    return Math.min(filtered_nodes.length, prev + 80);
                });
            }
        },
        [filtered_nodes.length, visible_nodes_limit],
    );

    const grand_total_bytes = useMemo(() => {
        if (!billing) {
            return 0;
        }
        return billing.providers.reduce((sum, item) => {
            return sum + item.total_bytes;
        }, 0);
    }, [billing]);

    /**
     * 切换选中的节点以展开或收起其消耗 Top 域名侧栏。
     * @param node 节点统计行。
     */
    const toggle_select_node = (node: NodeStatItem) => {
        set_selected_node((prev) => {
            if (prev && prev.provider_name === node.provider_name && prev.node_name === node.node_name) {
                return null;
            }
            return { provider_name: node.provider_name, node_name: node.node_name };
        });
    };

    return (
        <main className="mx-auto flex min-h-0 w-full max-w-[1200px] flex-1 flex-col gap-3.5 px-3 py-4 sm:gap-4 sm:px-6 sm:py-4">
            <div className="flex shrink-0 flex-wrap items-center justify-between gap-2.5">
                <div role="tablist" aria-label="账单时间范围" className="inline-flex items-center gap-0.5 rounded-lg bg-muted p-0.5">
                    {PROVIDER_RANGES.map((opt) => {
                        const active = range === opt.key;
                        return (
                            <button
                                key={opt.key}
                                type="button"
                                role="tab"
                                aria-selected={active}
                                onClick={() => {
                                    set_range(opt.key);
                                }}
                                className={cn(
                                    'h-7 rounded-md px-3 text-xs font-medium transition-colors',
                                    active ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                                )}
                            >
                                {opt.label}
                            </button>
                        );
                    })}
                </div>

                <div className="flex items-center gap-2.5 text-xs text-muted-foreground">
                    <span className="hidden sm:inline">真实物理字节统计（不折算机场倍率，已拆分直出与链式前置隧道）</span>
                    <Button
                        type="button"
                        variant="outline"
                        size="icon"
                        aria-label="刷新账单"
                        disabled={loading}
                        onClick={() => {
                            set_reload_nonce((val) => {
                                return val + 1;
                            });
                        }}
                    >
                        <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
                    </Button>
                </div>
            </div>

            {loading && !billing ? (
                <div className="flex min-h-0 flex-1 flex-col gap-4">
                    <div className="h-52 shrink-0 animate-pulse rounded-lg border border-border bg-card" />
                    <div className="min-h-[260px] flex-1 animate-pulse rounded-lg border border-border bg-card" />
                </div>
            ) : error_msg ? (
                <div className="flex min-h-0 flex-1 flex-col items-center justify-center rounded-lg border border-border bg-card px-6 py-16 text-center">
                    <p className="text-sm font-medium text-foreground">账单数据加载失败</p>
                    <p className="mt-1 text-xs text-muted-foreground">{error_msg}</p>
                    <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="mt-4"
                        onClick={() => {
                            set_reload_nonce((val) => {
                                return val + 1;
                            });
                        }}
                    >
                        重试加载
                    </Button>
                </div>
            ) : billing ? (
                <>
                    <section aria-label="订阅真实流量账单表" className="shrink-0 overflow-hidden rounded-lg border border-border bg-card">
                        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-3">
                            <div>
                                <h2 className="text-sm font-semibold tracking-tight">订阅真实流量账单</h2>
                                <p className="text-xs text-muted-foreground">点击任意订阅行可筛选下方节点明细</p>
                            </div>
                            {selected_provider && (
                                <Button
                                    type="button"
                                    variant="outline"
                                    size="xs"
                                    onClick={() => {
                                        set_selected_provider(null);
                                    }}
                                >
                                    已筛选：{FormatTools.provider_label(selected_provider)}
                                    <X className="size-3" />
                                </Button>
                            )}
                        </div>

                        {billing.providers.length === 0 ? (
                            <div className="flex flex-col items-center justify-center px-6 py-12 text-center">
                                <Layers className="mb-2 size-5 text-muted-foreground" />
                                <p className="text-xs text-muted-foreground">当前时间范围内暂无订阅流量记录</p>
                            </div>
                        ) : (
                            <div className="max-h-[280px] overflow-auto overscroll-contain">
                                <table className="w-full border-collapse text-left">
                                    <thead>
                                        <tr className="h-9 text-xs font-medium text-muted-foreground">
                                            <th className="sticky top-0 z-10 min-w-[170px] bg-muted px-4 font-medium shadow-[inset_0_-1px_0_var(--border)]">订阅名称</th>
                                            <th className="sticky top-0 z-10 w-[150px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">总计真实流量</th>
                                            <th className="sticky top-0 z-10 w-[126px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">其中业务直出</th>
                                            <th className="sticky top-0 z-10 w-[126px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">其中链式隧道</th>
                                            <th className="sticky top-0 z-10 w-[112px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">总上传</th>
                                            <th className="sticky top-0 z-10 w-[112px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">总下载</th>
                                            <th className="sticky top-0 z-10 w-[92px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">请求数</th>
                                            <th className="sticky top-0 z-10 w-[80px] bg-muted pr-4 pl-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">节点数</th>
                                        </tr>
                                    </thead>
                                    <tbody className="divide-y divide-border/70">
                                        {billing.providers.map((prov) => {
                                            const is_selected = selected_provider === prov.provider_name;
                                            const pct = grand_total_bytes > 0 ? (prov.total_bytes / grand_total_bytes) * 100 : 0;

                                            return (
                                                <tr
                                                    key={prov.provider_name}
                                                    onClick={() => {
                                                        set_selected_provider((prev) => {
                                                            return prev === prov.provider_name ? null : prov.provider_name;
                                                        });
                                                    }}
                                                    className={cn(
                                                        'h-12 cursor-pointer transition-colors hover:bg-muted/35',
                                                        is_selected && 'bg-muted/55',
                                                    )}
                                                >
                                                    <td className="px-4 py-2">
                                                        <div className="flex items-center gap-2">
                                                            <span className="text-[13px] font-medium text-foreground">
                                                                {FormatTools.provider_label(prov.provider_name)}
                                                            </span>
                                                            {prov.provider_name !== FormatTools.provider_label(prov.provider_name) && (
                                                                <code className="font-mono text-[11px] text-muted-foreground">{prov.provider_name}</code>
                                                            )}
                                                            {is_selected && <Badge variant="default">筛选中</Badge>}
                                                        </div>
                                                    </td>

                                                    <td className="px-3 text-right font-mono text-xs whitespace-nowrap tabular-nums">
                                                        <div className="font-semibold text-foreground">{FormatTools.format_bytes(prov.total_bytes)}</div>
                                                        <div className="text-[10px] text-muted-foreground">{pct.toFixed(1)}%</div>
                                                    </td>

                                                    <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                        {FormatTools.format_bytes(prov.client_bytes)}
                                                    </td>

                                                    <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                                                        {FormatTools.format_bytes(prov.tunnel_bytes)}
                                                    </td>

                                                    <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                        ↑ {FormatTools.format_bytes(prov.total_upload_bytes)}
                                                    </td>

                                                    <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                                                        ↓ {FormatTools.format_bytes(prov.total_download_bytes)}
                                                    </td>

                                                    <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                        {FormatTools.format_number(prov.req_count)}
                                                    </td>

                                                    <td className="pr-4 pl-2 text-right font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                                                        {FormatTools.format_number(prov.node_count)}
                                                    </td>
                                                </tr>
                                            );
                                        })}
                                    </tbody>
                                </table>
                            </div>
                        )}
                    </section>

                    <div className={cn('grid min-h-0 flex-1 grid-cols-1 gap-4', selected_node && 'lg:grid-cols-[1fr_380px]')}>
                        <section
                            aria-label="节点真实流量明细表"
                            className="flex min-h-[300px] flex-col overflow-hidden rounded-lg border border-border bg-card lg:min-h-0"
                        >
                            <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-3">
                                <div>
                                    <h2 className="text-sm font-semibold tracking-tight">
                                        节点真实流量明细
                                        {selected_provider ? ` · ${FormatTools.provider_label(selected_provider)}` : ''}
                                    </h2>
                                    <p className="text-xs text-muted-foreground">按节点真实总流量降序，点击节点展开该节点的消耗 Top 域名</p>
                                </div>
                                <div className="flex items-center gap-2.5">
                                    <div className="relative flex w-[188px] items-center rounded-md border border-input bg-background shadow-xs focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/20 sm:w-[220px]">
                                        <Search className="ml-2.5 size-3.5 shrink-0 text-muted-foreground" />
                                        <Input
                                            aria-label="过滤节点名称"
                                            placeholder="过滤节点名称或订阅"
                                            value={node_search}
                                            maxLength={100}
                                            onChange={(event) => {
                                                set_node_search(event.target.value);
                                            }}
                                            on_clear={() => {
                                                set_node_search('');
                                            }}
                                            wrapper_class_name="flex-1"
                                            className="h-7 border-0 bg-transparent px-2 text-xs shadow-none focus-visible:ring-0"
                                        />
                                    </div>
                                    <span className="font-mono text-xs text-muted-foreground tabular-nums">
                                        {FormatTools.format_number(filtered_nodes.length)} 个节点
                                    </span>
                                </div>
                            </div>

                            {filtered_nodes.length === 0 ? (
                                <div className="flex min-h-0 flex-1 flex-col items-center justify-center px-6 py-12 text-center">
                                    <Server className="mb-2 size-5 text-muted-foreground" />
                                    <p className="text-xs text-muted-foreground">暂无节点流量数据</p>
                                </div>
                            ) : (
                                <div onScroll={handle_nodes_scroll} className="min-h-0 flex-1 overflow-auto overscroll-contain">
                                    <table className="w-full border-collapse text-left">
                                        <thead>
                                            <tr className="h-9 text-xs font-medium text-muted-foreground">
                                                <th className="sticky top-0 z-10 min-w-[200px] bg-muted px-4 font-medium shadow-[inset_0_-1px_0_var(--border)]">
                                                    节点名称 / 所属订阅
                                                </th>
                                                <th className="sticky top-0 z-10 w-[124px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                    总计真实流量
                                                </th>
                                                <th className="sticky top-0 z-10 w-[112px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                    业务直出
                                                </th>
                                                <th className="sticky top-0 z-10 w-[112px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                    链式隧道
                                                </th>
                                                <th className="sticky top-0 z-10 w-[110px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                    上传 / 下载
                                                </th>
                                                <th className="sticky top-0 z-10 w-[84px] bg-muted pr-4 pl-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                    请求数
                                                </th>
                                            </tr>
                                        </thead>
                                        <tbody className="divide-y divide-border/70">
                                            {visible_nodes.map((node) => {
                                                const active =
                                                    selected_node?.provider_name === node.provider_name &&
                                                    selected_node?.node_name === node.node_name;

                                                return (
                                                    <tr
                                                        key={`${node.provider_name}::${node.node_name}`}
                                                        onClick={() => {
                                                            toggle_select_node(node);
                                                        }}
                                                        className={cn(
                                                            'h-12 cursor-pointer transition-colors hover:bg-muted/35',
                                                            active && 'bg-muted/55',
                                                        )}
                                                    >
                                                        <td className="px-4 py-2">
                                                            <div className="text-xs font-medium text-foreground">{node.node_name || '默认出站'}</div>
                                                            <div className="text-[11px] text-muted-foreground">
                                                                {FormatTools.provider_label(node.provider_name)}
                                                            </div>
                                                        </td>

                                                        <td className="px-3 text-right font-mono text-xs font-semibold whitespace-nowrap text-foreground tabular-nums">
                                                            {FormatTools.format_bytes(node.total_bytes)}
                                                        </td>

                                                        <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                            {FormatTools.format_bytes(node.client_bytes)}
                                                        </td>

                                                        <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                                                            {FormatTools.format_bytes(node.tunnel_bytes)}
                                                        </td>

                                                        <td className="px-3 py-1.5 text-right font-mono text-[11px] whitespace-nowrap tabular-nums">
                                                            <div className="text-foreground">↑ {FormatTools.format_bytes(node.total_upload_bytes)}</div>
                                                            <div className="text-muted-foreground">↓ {FormatTools.format_bytes(node.total_download_bytes)}</div>
                                                        </td>

                                                        <td className="pr-4 pl-2 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                            {FormatTools.format_number(node.req_count)}
                                                        </td>
                                                    </tr>
                                                );
                                            })}
                                        </tbody>
                                    </table>
                                </div>
                            )}
                        </section>

                        {selected_node && (
                            <aside
                                aria-label="节点消耗 Top 域名"
                                className="flex min-h-[300px] flex-col overflow-hidden rounded-lg border border-border bg-card lg:min-h-0"
                            >
                                <div className="flex shrink-0 items-start justify-between gap-2 border-b border-border px-4 py-3">
                                    <div className="min-w-0">
                                        <OverflowTooltip
                                            text={selected_node.node_name || '默认出站'}
                                            className="text-xs font-semibold text-foreground"
                                        />
                                        <p className="text-[11px] text-muted-foreground">
                                            {FormatTools.provider_label(selected_node.provider_name)} · 消耗 Top 域名明细
                                        </p>
                                    </div>
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="icon-sm"
                                        aria-label="关闭节点域名面板"
                                        onClick={() => {
                                            set_selected_node(null);
                                        }}
                                    >
                                        <X className="size-3.5" />
                                    </Button>
                                </div>

                                <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
                                    {loading_node_domains ? (
                                        <div className="space-y-2.5 p-4">
                                            {Array.from({ length: 6 }).map((_, index) => {
                                                return <div key={index} className="h-11 animate-pulse rounded bg-muted" />;
                                            })}
                                        </div>
                                    ) : node_domains.length === 0 ? (
                                        <div className="px-4 py-12 text-center text-xs text-muted-foreground">该节点暂无关联域名记录</div>
                                    ) : (
                                        <div className="divide-y divide-border/70">
                                            {node_domains.map((dom, index) => {
                                                const is_tunnel = dom.conn_kind === 'tunnel';
                                                return (
                                                    <div key={`${dom.host}-${dom.conn_kind}-${index}`} className="px-3.5 py-2.5 text-xs hover:bg-muted/30">
                                                        <div className="flex items-center justify-between gap-2">
                                                            <div className="flex min-w-0 items-center gap-1.5">
                                                                <span className="w-4 shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
                                                                    {index + 1}
                                                                </span>
                                                                <GeoFlagIcon geo={dom.geo} ip={dom.last_dst_ip} />
                                                                {is_tunnel ? (
                                                                    <OverflowTooltip
                                                                        text={dom.host || '内部拨号目标'}
                                                                        className="selectable font-mono text-xs text-foreground"
                                                                    />
                                                                ) : (
                                                                    <button
                                                                        type="button"
                                                                        onClick={() => {
                                                                            on_open_domain(dom.host);
                                                                        }}
                                                                        className="group inline-flex min-w-0 items-center gap-1 text-left font-mono text-xs font-medium text-foreground hover:underline"
                                                                    >
                                                                        <OverflowTooltip text={dom.host} />
                                                                        <ArrowUpRight className="size-3 shrink-0 text-muted-foreground" />
                                                                    </button>
                                                                )}
                                                            </div>
                                                            <Badge variant={is_tunnel ? 'muted' : 'outline'}>{is_tunnel ? '隧道' : '直出'}</Badge>
                                                        </div>
                                                        <div className="mt-1 flex items-center justify-between pl-5 font-mono text-[11px] text-muted-foreground tabular-nums">
                                                            <span>
                                                                ↑ {FormatTools.format_bytes(dom.upload_bytes)} / ↓ {FormatTools.format_bytes(dom.download_bytes)}
                                                            </span>
                                                            <span className="font-medium text-foreground">
                                                                {FormatTools.format_bytes(dom.total_bytes)} ({FormatTools.format_number(dom.req_count)}次)
                                                            </span>
                                                        </div>
                                                    </div>
                                                );
                                            })}
                                        </div>
                                    )}
                                </div>
                            </aside>
                        )}
                    </div>
                </>
            ) : null}
        </main>
    );
}
