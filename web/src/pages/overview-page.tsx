import { useCallback, useEffect, useState } from 'react';
import { AlertTriangle, ArrowDown, ArrowRight, ArrowUp, BarChart3, RefreshCw, ShieldAlert, TrendingUp } from 'lucide-react';
import { TrafficBarChart, TrafficTrendChart } from '@/components/mini-chart';
import { GeoFlagIcon } from '@/components/country-flag';
import { LiveGlobeCard } from '@/components/live-globe-card';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { OverflowTooltip } from '@/components/ui/tooltip';
import { usePageVisible } from '@/hooks/use-page-visible';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { OverviewData, OverviewRange, WorkspaceTab } from '@/lib/types';

const { cn } = StyleUtils;

const OVERVIEW_RANGES: Array<{ key: OverviewRange; label: string }> = [
    { key: '24h', label: '24 小时' },
    { key: '7d', label: '7 天' },
    { key: '30d', label: '30 天' },
];

type OverviewChartMode = 'bar' | 'line';
const CHART_MODE_STORAGE_KEY = 'ce_overview_chart_mode';

function load_initial_chart_mode(): OverviewChartMode {
    try {
        const saved = window.localStorage.getItem(CHART_MODE_STORAGE_KEY);
        if (saved === 'line' || saved === 'bar') {
            return saved;
        }
    } catch {
        // 忽略受限存储环境
    }
    return 'bar';
}

interface OverviewPageProps {
    mutation_tick: number;
    on_open_domain: (host: string) => void;
    on_open_alerts: () => void;
    on_navigate_tab: (tab: WorkspaceTab) => void;
    on_open_live_filtered: (keyword?: string) => void;
    on_sync_runtime: (status: { conn_ws_online: boolean; log_ws_online: boolean; open_alert_count: number }) => void;
}

/**
 * 概览工作台：采用桌面端 `100dvh` 非对称 Bento 布局，整合 4 张极简 KPI 卡片、上下行流量图表、上传量 Top 15 域名、
 * 3D 全球实时连接飞线地球与紧凑订阅流量分布卡片。
 * @param props 全局变更信号与跨抽屉/页面联动回调。
 * @returns 概览页面组件。
 */
export function OverviewPage({
    mutation_tick,
    on_open_domain,
    on_open_alerts,
    on_navigate_tab,
    on_open_live_filtered,
    on_sync_runtime,
}: OverviewPageProps) {
    const page_visible = usePageVisible();
    const [range, set_range] = useState<OverviewRange>('24h');
    const [chart_mode, set_chart_mode] = useState<OverviewChartMode>(() => {
        return load_initial_chart_mode();
    });
    const [data, set_data] = useState<OverviewData | null>(() => {
        return ApiClient.peek_cache<OverviewData>('/overview?range=24h');
    });
    const [loading, set_loading] = useState<boolean>(() => {
        return ApiClient.peek_cache<OverviewData>('/overview?range=24h') === null;
    });
    const [refreshing, set_refreshing] = useState(false);
    const [error_msg, set_error_msg] = useState('');

    const fetch_overview = useCallback(
        async (target_range: OverviewRange, silent: boolean, signal?: AbortSignal) => {
            if (silent) {
                set_refreshing(true);
            } else {
                set_loading(true);
                set_error_msg('');
            }
            const result = await ApiClient.get_overview(target_range, signal);
            if (signal?.aborted) {
                return;
            }
            set_loading(false);
            set_refreshing(false);

            if (result.code !== 0 || !result.data) {
                if (!silent) {
                    set_error_msg(result.msg);
                }
                return;
            }
            set_data(result.data);
            on_sync_runtime({
                conn_ws_online: result.data.conn_ws_online,
                log_ws_online: result.data.log_ws_online,
                open_alert_count: result.data.open_alert_count,
            });
        },
        [on_sync_runtime],
    );

    useEffect(() => {
        const cached = ApiClient.peek_cache<OverviewData>(`/overview?range=${range}`);
        if (cached) {
            set_data(cached);
        }
        const controller = new AbortController();
        void fetch_overview(range, Boolean(cached), controller.signal);
        return () => {
            controller.abort();
        };
    }, [fetch_overview, range]);

    useEffect(() => {
        if (mutation_tick === 0) {
            return;
        }
        const controller = new AbortController();
        void fetch_overview(range, true, controller.signal);
        return () => {
            controller.abort();
        };
    }, [fetch_overview, mutation_tick, range]);

    useEffect(() => {
        if (!page_visible) {
            return;
        }
        const timer = window.setInterval(() => {
            void fetch_overview(range, true);
        }, 10000);
        return () => {
            window.clearInterval(timer);
        };
    }, [fetch_overview, page_visible, range]);

    const provider_total_sum = data
        ? data.provider_shares.reduce((acc, item) => {
              return acc + item.total_bytes;
          }, 0)
        : 0;

    return (
        <main className="mx-auto flex min-h-0 w-full max-w-[1200px] flex-1 flex-col gap-3.5 px-3 py-4 sm:gap-4 sm:px-6 sm:py-4">
            <div className="flex shrink-0 flex-wrap items-center justify-between gap-3">
                <div role="tablist" aria-label="概览时间范围" className="inline-flex items-center gap-0.5 rounded-lg bg-muted p-0.5">
                    {OVERVIEW_RANGES.map((option) => {
                        const active = range === option.key;
                        return (
                            <button
                                key={option.key}
                                type="button"
                                role="tab"
                                aria-selected={active}
                                onClick={() => {
                                    set_range(option.key);
                                }}
                                className={cn(
                                    'h-7 rounded-md px-3 text-xs font-medium transition-colors',
                                    active ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                                )}
                            >
                                {option.label}
                            </button>
                        );
                    })}
                </div>

                <div className="flex items-center gap-2.5 text-xs text-muted-foreground">
                    {data && (
                        <span className="hidden font-mono tabular-nums sm:inline">
                            活跃业务连接 <strong className="text-foreground">{FormatTools.format_number(data.active_client_count)}</strong>
                            {data.active_tunnel_count > 0 && ` · 链式隧道 ${FormatTools.format_number(data.active_tunnel_count)}`}
                        </span>
                    )}
                    <Button
                        type="button"
                        variant="outline"
                        size="icon"
                        aria-label="刷新概览"
                        disabled={loading || refreshing}
                        onClick={() => {
                            void fetch_overview(range, Boolean(data));
                        }}
                    >
                        <RefreshCw className={cn('size-3.5', (loading || refreshing) && 'animate-spin')} />
                    </Button>
                </div>
            </div>

            {loading && !data ? (
                <div className="flex min-h-0 flex-1 flex-col gap-3.5">
                    <div className="grid shrink-0 grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
                        {Array.from({ length: 4 }).map((_, index) => {
                            return <div key={index} className="h-24 animate-pulse rounded-lg border border-border bg-card" />;
                        })}
                    </div>
                    <div className="grid min-h-0 flex-1 grid-cols-1 gap-3.5 lg:grid-cols-[1.22fr_0.98fr]">
                        <div className="flex min-h-0 flex-col gap-3.5">
                            <div className="h-52 shrink-0 animate-pulse rounded-lg border border-border bg-card" />
                            <div className="min-h-[260px] flex-1 animate-pulse rounded-lg border border-border bg-card" />
                        </div>
                        <div className="flex min-h-0 flex-col gap-3.5">
                            <div className="min-h-[340px] flex-1 animate-pulse rounded-lg border border-border bg-card" />
                            <div className="h-52 shrink-0 animate-pulse rounded-lg border border-border bg-card" />
                        </div>
                    </div>
                </div>
            ) : error_msg && !data ? (
                <div className="flex min-h-0 flex-1 flex-col items-center justify-center rounded-lg border border-border bg-card px-6 py-16 text-center">
                    <p className="text-sm font-medium text-foreground">概览数据加载失败</p>
                    <p className="mt-1 text-xs text-muted-foreground">{error_msg}</p>
                    <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="mt-4"
                        onClick={() => {
                            void fetch_overview(range, false);
                        }}
                    >
                        重试加载
                    </Button>
                </div>
            ) : data ? (
                <>
                    <section aria-label="核心指标" className="grid shrink-0 grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
                        <div className="rounded-lg border border-border bg-card p-4">
                            <div className="flex items-center justify-between text-xs text-muted-foreground">
                                <span>总上传（终端真实流量）</span>
                                <ArrowUp className="size-3.5 text-foreground" />
                            </div>
                            <div className="mt-2 font-mono text-2xl font-semibold tracking-tight tabular-nums">
                                {FormatTools.format_bytes(data.total_upload_bytes)}
                            </div>
                            <div className="mt-1.5 flex items-center justify-between font-mono text-xs text-muted-foreground tabular-nums">
                                <span>实时上行</span>
                                <span className="font-medium text-foreground">↑ {FormatTools.format_speed(data.upload_speed_bps)}</span>
                            </div>
                        </div>

                        <div className="rounded-lg border border-border bg-card p-4">
                            <div className="flex items-center justify-between text-xs text-muted-foreground">
                                <span>总下载（终端真实流量）</span>
                                <ArrowDown className="size-3.5 text-muted-foreground" />
                            </div>
                            <div className="mt-2 font-mono text-2xl font-semibold tracking-tight tabular-nums">
                                {FormatTools.format_bytes(data.total_download_bytes)}
                            </div>
                            <div className="mt-1.5 flex items-center justify-between font-mono text-xs text-muted-foreground tabular-nums">
                                <span>实时下行</span>
                                <span className="font-medium text-foreground">↓ {FormatTools.format_speed(data.download_speed_bps)}</span>
                            </div>
                        </div>

                        <div className="rounded-lg border border-border bg-card p-4">
                            <div className="flex items-center justify-between text-xs text-muted-foreground">
                                <span>总请求数</span>
                                <span className="font-mono text-[11px] tabular-nums">已去重隧道</span>
                            </div>
                            <div className="mt-2 font-mono text-2xl font-semibold tracking-tight tabular-nums">
                                {FormatTools.format_number(data.total_req_count)}
                            </div>
                            <div className="mt-1.5 flex items-center justify-between text-xs text-muted-foreground">
                                <span>
                                    独立域名 <strong className="font-mono text-foreground tabular-nums">{FormatTools.format_number(data.unique_domain_count)}</strong>
                                </span>
                                <span>
                                    活跃设备 <strong className="font-mono text-foreground tabular-nums">{FormatTools.format_number(data.active_device_count)}</strong>
                                </span>
                            </div>
                        </div>

                        <button
                            type="button"
                            onClick={on_open_alerts}
                            className={cn(
                                'rounded-lg border p-4 text-left transition-colors',
                                data.open_alert_count > 0
                                    ? 'border-destructive/40 bg-destructive/[0.04] hover:bg-destructive/[0.07]'
                                    : 'border-border bg-card hover:bg-accent/40',
                            )}
                        >
                            <div className="flex items-center justify-between text-xs text-muted-foreground">
                                <span>待处理新域名告警</span>
                                {data.open_alert_count > 0 ? (
                                    <AlertTriangle className="size-3.5 text-destructive" />
                                ) : (
                                    <ShieldAlert className="size-3.5 text-muted-foreground" />
                                )}
                            </div>
                            <div
                                className={cn(
                                    'mt-2 font-mono text-2xl font-semibold tracking-tight tabular-nums',
                                    data.open_alert_count > 0 ? 'text-destructive' : 'text-foreground',
                                )}
                            >
                                {FormatTools.format_number(data.open_alert_count)}
                            </div>
                            <div className="mt-1.5 flex items-center justify-between text-xs text-muted-foreground">
                                <span>
                                    {data.warmup_remaining_secs > 0
                                        ? `学习期：${FormatTools.format_warmup_remaining(data.warmup_remaining_secs)}`
                                        : '陌生域名外传监控中'}
                                </span>
                                <span className="text-[11px] text-foreground">查看 →</span>
                            </div>
                        </button>
                    </section>

                    <div className="grid min-h-0 flex-1 grid-cols-1 gap-3.5 lg:grid-cols-[1.22fr_0.98fr]">
                        <div className="flex min-h-0 flex-col gap-3.5">
                            <section aria-label="上下行流量统计" className="shrink-0 rounded-lg border border-border bg-card p-3.5">
                                <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                                    <div>
                                        <h2 className="text-sm font-semibold tracking-tight">
                                            {range === '24h' ? '每小时流量统计' : '每日流量统计'}
                                        </h2>
                                        <p className="text-xs text-muted-foreground">
                                            {range === '24h'
                                                ? '近 24 小时按整点分桶统计终端真实流量，已剔除链式代理重复字节'
                                                : `近 ${range === '7d' ? '7' : '30'} 天按自然日分桶统计终端真实流量，已剔除链式代理重复字节`}
                                        </p>
                                    </div>
                                    <div className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
                                        {chart_mode === 'bar' ? (
                                            <div className="flex items-center gap-3">
                                                <span className="inline-flex items-center gap-1.5">
                                                    <span className="size-2 rounded-[2px] bg-foreground" />
                                                    上传
                                                </span>
                                                <span className="inline-flex items-center gap-1.5">
                                                    <span className="size-2 rounded-[2px] bg-zinc-300 dark:bg-zinc-600" />
                                                    下载
                                                </span>
                                            </div>
                                        ) : (
                                            <div className="flex items-center gap-3">
                                                <span className="inline-flex items-center gap-1.5">
                                                    <span className="h-0.5 w-3.5 bg-foreground" />
                                                    上传
                                                </span>
                                                <span className="inline-flex items-center gap-1.5">
                                                    <span className="h-0.5 w-3.5 border-t border-dashed border-muted-foreground" />
                                                    下载
                                                </span>
                                            </div>
                                        )}

                                        <div
                                            role="tablist"
                                            aria-label="图表视图切换"
                                            className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
                                        >
                                            <button
                                                type="button"
                                                role="tab"
                                                aria-selected={chart_mode === 'bar'}
                                                onClick={() => {
                                                    set_chart_mode('bar');
                                                    try {
                                                        window.localStorage.setItem(CHART_MODE_STORAGE_KEY, 'bar');
                                                    } catch {
                                                        // 忽略受限存储环境
                                                    }
                                                }}
                                                className={cn(
                                                    'inline-flex h-6 items-center gap-1 rounded-[5px] px-2 text-[11px] font-medium transition-colors',
                                                    chart_mode === 'bar'
                                                        ? 'bg-background text-foreground shadow-xs'
                                                        : 'text-muted-foreground hover:text-foreground',
                                                )}
                                            >
                                                <BarChart3 className="size-3" />
                                                柱状
                                            </button>
                                            <button
                                                type="button"
                                                role="tab"
                                                aria-selected={chart_mode === 'line'}
                                                onClick={() => {
                                                    set_chart_mode('line');
                                                    try {
                                                        window.localStorage.setItem(CHART_MODE_STORAGE_KEY, 'line');
                                                    } catch {
                                                        // 忽略受限存储环境
                                                    }
                                                }}
                                                className={cn(
                                                    'inline-flex h-6 items-center gap-1 rounded-[5px] px-2 text-[11px] font-medium transition-colors',
                                                    chart_mode === 'line'
                                                        ? 'bg-background text-foreground shadow-xs'
                                                        : 'text-muted-foreground hover:text-foreground',
                                                )}
                                            >
                                                <TrendingUp className="size-3" />
                                                折线
                                            </button>
                                        </div>
                                    </div>
                                </div>
                                {chart_mode === 'bar' ? (
                                    <TrafficBarChart
                                        points={data.trend}
                                        granularity={range === '24h' ? 'hour' : 'day'}
                                        height={150}
                                    />
                                ) : (
                                    <TrafficTrendChart points={data.trend} height={150} />
                                )}
                            </section>

                            <section
                                aria-label="上传量 Top 15 域名"
                                className="flex min-h-[280px] flex-1 flex-col overflow-hidden rounded-lg border border-border bg-card lg:min-h-0"
                            >
                                <div className="flex shrink-0 items-center justify-between border-b border-border px-4 py-2.5">
                                    <div>
                                        <h2 className="text-sm font-semibold tracking-tight">上传量 Top 15 域名</h2>
                                        <p className="text-xs text-muted-foreground">按上行外传字节降序，点击行下钻连接取证</p>
                                    </div>
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="xs"
                                        onClick={() => {
                                            on_navigate_tab('domains');
                                        }}
                                        className="text-muted-foreground hover:text-foreground"
                                    >
                                        全部域名
                                        <ArrowRight className="size-3.5" />
                                    </Button>
                                </div>

                                {data.top_upload_domains.length === 0 ? (
                                    <div className="flex min-h-0 flex-1 items-center justify-center px-4 py-12 text-xs text-muted-foreground">
                                        当前时间范围内暂无域名上传记录
                                    </div>
                                ) : (
                                    <div className="min-h-0 flex-1 divide-y divide-border/70 overflow-y-auto overscroll-contain">
                                        {data.top_upload_domains.map((item, index) => {
                                            const high_ratio = item.upload_ratio >= 2 && item.upload_bytes > 1048576;
                                            return (
                                                <button
                                                    key={item.host}
                                                    type="button"
                                                    onClick={() => {
                                                        on_open_domain(item.host);
                                                    }}
                                                    className="group flex w-full items-center justify-between gap-3 px-4 py-2.5 text-left transition-colors hover:bg-muted/35"
                                                >
                                                    <div className="flex min-w-0 items-center gap-2.5">
                                                        <span className="w-5 shrink-0 font-mono text-xs text-muted-foreground tabular-nums">
                                                            {index + 1}
                                                        </span>
                                                        <div className="min-w-0">
                                                            <div className="flex items-center gap-1.5">
                                                                <GeoFlagIcon geo={item.geo} ip={item.last_dst_ip} />
                                                                <OverflowTooltip
                                                                    text={item.host}
                                                                    className="font-mono text-[13px] font-medium text-foreground group-hover:underline"
                                                                />
                                                                {item.is_new && <Badge variant="amber" className="shrink-0">新域名</Badge>}
                                                                {item.trust_status === 'suspicious' && <Badge variant="destructive" className="shrink-0">可疑</Badge>}
                                                                {item.trust_status === 'trusted' && <Badge variant="emerald" className="shrink-0">可信</Badge>}
                                                            </div>
                                                            <div className="mt-0.5 font-mono text-[11px] text-muted-foreground tabular-nums">
                                                                {item.geo?.label ? `${item.geo.label} · ` : ''}↓ {FormatTools.format_bytes(item.download_bytes)} · {FormatTools.format_number(item.req_count)} 次请求
                                                            </div>
                                                        </div>
                                                    </div>

                                                    <div className="shrink-0 text-right font-mono tabular-nums">
                                                        <div className="text-xs font-semibold text-foreground">
                                                            ↑ {FormatTools.format_bytes(item.upload_bytes)}
                                                        </div>
                                                        <div
                                                            className={cn(
                                                                'mt-0.5 text-[11px]',
                                                                high_ratio ? 'font-medium text-destructive' : 'text-muted-foreground',
                                                            )}
                                                        >
                                                            上/下比 {FormatTools.format_ratio(item.upload_ratio, item.upload_bytes, item.download_bytes)}
                                                        </div>
                                                    </div>
                                                </button>
                                            );
                                        })}
                                    </div>
                                )}
                            </section>
                        </div>

                        <div className="flex min-h-0 flex-col gap-3.5">
                            <LiveGlobeCard on_open_live_filtered={on_open_live_filtered} />

                            <section
                                aria-label="订阅流量分布"
                                className="flex max-h-[252px] shrink-0 flex-col overflow-hidden rounded-lg border border-border bg-card"
                            >
                                <div className="flex shrink-0 items-center justify-between border-b border-border px-4 py-2.5">
                                    <div>
                                        <h2 className="text-sm font-semibold tracking-tight">订阅真实流量分布</h2>
                                        <p className="text-xs text-muted-foreground">区分业务直出与链式前置承载隧道</p>
                                    </div>
                                    <Button
                                        type="button"
                                        variant="ghost"
                                        size="xs"
                                        onClick={() => {
                                            on_navigate_tab('providers');
                                        }}
                                        className="text-muted-foreground hover:text-foreground"
                                    >
                                        订阅账单
                                        <ArrowRight className="size-3.5" />
                                    </Button>
                                </div>

                                {data.provider_shares.length === 0 ? (
                                    <div className="flex items-center justify-center px-4 py-8 text-xs text-muted-foreground">
                                        当前时间范围内暂无订阅出站流量
                                    </div>
                                ) : (
                                    <>
                                        <div className="flex shrink-0 items-center gap-4 border-b border-border/60 bg-muted/20 px-4 py-1.5 text-[11px] text-muted-foreground">
                                            <span className="inline-flex items-center gap-1.5">
                                                <span className="size-2 rounded-[2px] bg-foreground" />
                                                业务直出
                                            </span>
                                            <span className="inline-flex items-center gap-1.5">
                                                <span className="size-2 rounded-[2px] bg-muted-foreground/45" />
                                                链式前置隧道
                                            </span>
                                        </div>

                                        <div className="min-h-0 flex-1 space-y-2.5 overflow-y-auto overscroll-contain px-4 py-3">
                                            {data.provider_shares.map((share) => {
                                                const client_bytes = share.client_upload_bytes + share.client_download_bytes;
                                                const tunnel_bytes = share.tunnel_upload_bytes + share.tunnel_download_bytes;
                                                const share_pct = provider_total_sum > 0 ? (share.total_bytes / provider_total_sum) * 100 : 0;
                                                const client_width_pct = provider_total_sum > 0 ? (client_bytes / provider_total_sum) * 100 : 0;
                                                const tunnel_width_pct = provider_total_sum > 0 ? (tunnel_bytes / provider_total_sum) * 100 : 0;

                                                return (
                                                    <div key={share.provider_name} className="space-y-1">
                                                        <div className="flex items-center justify-between text-xs">
                                                            <span className="font-medium text-foreground">
                                                                {FormatTools.provider_label(share.provider_name)}
                                                            </span>
                                                            <span className="font-mono tabular-nums">
                                                                <strong>{FormatTools.format_bytes(share.total_bytes)}</strong>
                                                                <span className="ml-1.5 text-muted-foreground">({share_pct.toFixed(1)}%)</span>
                                                            </span>
                                                        </div>

                                                        <div className="flex h-1.5 w-full overflow-hidden rounded-full bg-muted">
                                                            {client_width_pct > 0 && (
                                                                <div
                                                                    style={{ width: `${Math.max(0.8, client_width_pct).toFixed(2)}%` }}
                                                                    className="h-full bg-foreground"
                                                                />
                                                            )}
                                                            {tunnel_width_pct > 0 && (
                                                                <div
                                                                    style={{ width: `${Math.max(0.8, tunnel_width_pct).toFixed(2)}%` }}
                                                                    className="h-full bg-muted-foreground/45"
                                                                />
                                                            )}
                                                        </div>

                                                        <div className="flex flex-wrap items-center justify-between gap-2 font-mono text-[11px] text-muted-foreground tabular-nums">
                                                            <span>
                                                                直出 {FormatTools.format_bytes(client_bytes)} · 隧道 {FormatTools.format_bytes(tunnel_bytes)}
                                                            </span>
                                                            <span>{FormatTools.format_number(share.req_count)} 次请求</span>
                                                        </div>
                                                    </div>
                                                );
                                            })}
                                        </div>
                                    </>
                                )}
                            </section>
                        </div>
                    </div>
                </>
            ) : null}
        </main>
    );
}
