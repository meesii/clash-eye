import { memo, useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { ArrowUpRight, ChevronLeft, ChevronRight, Loader2, RefreshCw, Save } from 'lucide-react';
import { toast } from 'sonner';
import { HourlyBarChart } from '@/components/mini-chart';
import { GeoFlagIcon, format_geo_tooltip } from '@/components/country-flag';
import { ProcessForensicLine } from '@/components/process-forensic-line';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet';
import { OverflowTooltip } from '@/components/ui/tooltip';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { ConnectionLogItem, ConnLogSortBy, DetailRange, DeviceDetailData } from '@/lib/types';

const { cn } = StyleUtils;

const DETAIL_RANGES: Array<{ key: DetailRange; label: string }> = [
    { key: '24h', label: '24h' },
    { key: '7d', label: '7d' },
    { key: '30d', label: '30d' },
];

const CONN_SORT_OPTIONS: Array<{ key: ConnLogSortBy; label: string }> = [
    { key: 'time', label: '最新' },
    { key: 'upload', label: '上传↓' },
    { key: 'download', label: '下载↓' },
];

const CONN_PAGE_SIZE = 30;

const DeviceConnLogsBody = memo(function DeviceConnLogsBody({
    items,
    on_open_domain,
}: {
    items: ConnectionLogItem[];
    on_open_domain: (host: string) => void;
}) {
    return (
        <tbody className="divide-y divide-border/70">
            {items.map((conn) => {
                const is_live = conn.capture_source === 'live_active';
                const is_short = conn.capture_source === 'ws_log_short';
                const dst_raw = `${conn.dst_ip || conn.host}${conn.dst_port > 0 ? `:${conn.dst_port}` : ''}`;
                const endpoint_line = `:${conn.source_port} → ${dst_raw}${conn.geo?.label ? ` · ${conn.geo.label}` : ''}`;
                const node_label = conn.node_name || conn.rule || '—';

                return (
                    <tr
                        key={conn.id}
                        className={cn(
                            'h-12 transition-colors',
                            is_live ? 'bg-emerald-500/[0.045] hover:bg-emerald-500/[0.09]' : 'hover:bg-muted/30',
                        )}
                    >
                        <td className="px-3 py-1.5 align-middle whitespace-nowrap">
                            <div className="h-4 truncate font-mono text-[11px] leading-4 tabular-nums">
                                {FormatTools.format_short_time(is_live ? conn.started_at : conn.closed_at || conn.started_at)}
                            </div>
                            <div className="mt-0.5 flex h-4 items-center gap-1 leading-4">
                                <span className="font-mono text-[10px] leading-none text-muted-foreground uppercase">
                                    {conn.network}
                                </span>
                                {is_live && (
                                    <Badge variant="emerald" className="h-3.5 px-1 py-0 text-[10px] leading-none">
                                        长连保持
                                    </Badge>
                                )}
                                {is_short && (
                                    <Badge variant="amber" className="h-3.5 px-1 py-0 text-[10px] leading-none">
                                        &lt;1s短连
                                    </Badge>
                                )}
                            </div>
                        </td>
                        <td className="px-2.5 py-1.5 align-middle">
                            <div className="flex h-4 min-w-0 items-center gap-1.5 leading-4">
                                <GeoFlagIcon geo={conn.geo} ip={dst_raw} />
                                <button
                                    type="button"
                                    onClick={() => {
                                        on_open_domain(conn.host);
                                    }}
                                    className="block min-w-0 flex-1 text-left font-mono text-[11px] leading-4 font-medium text-foreground hover:underline"
                                >
                                    <OverflowTooltip text={conn.host} />
                                </button>
                            </div>
                            <OverflowTooltip
                                text={endpoint_line}
                                tooltip_text={format_geo_tooltip(conn.geo, dst_raw)}
                                always={Boolean(conn.geo)}
                                className="mt-0.5 h-4 font-mono text-[10px] leading-4 text-muted-foreground tabular-nums"
                            />
                        </td>
                        <td className="px-2.5 py-1.5 align-middle text-[11px]">
                            <OverflowTooltip text={node_label} className="h-4 leading-4 text-foreground" />
                            <ProcessForensicLine
                                process_name={conn.process_name}
                                process_path={conn.process_path}
                                display_prefix="进程: "
                                empty_text="进程: —"
                                className="mt-0.5"
                            />
                        </td>
                        <td className="px-3 py-1.5 text-right align-middle font-mono text-[11px] whitespace-nowrap tabular-nums">
                            <div className="h-4 truncate leading-4 font-medium text-foreground">
                                ↑ {FormatTools.format_bytes(conn.upload_bytes)}
                            </div>
                            <div className="mt-0.5 h-4 truncate leading-4 text-muted-foreground">
                                ↓ {FormatTools.format_bytes(conn.download_bytes)}
                            </div>
                        </td>
                    </tr>
                );
            })}
        </tbody>
    );
});

interface DeviceDetailSheetProps {
    source_ip: string | null;
    on_close: () => void;
    on_mutated: () => void;
    on_open_domain: (host: string) => void;
}

/**
 * 内网设备视角右侧详情宽抽屉（700px）：支持设备备注名快捷编辑、24 小时上传柱状图（01-06 凌晨高亮）、上传 Top 域名联动下钻与历史连接分页明细。
 * @param props 设备 IP、关闭回调、变更通知与联动打开域名抽屉回调。
 * @returns 设备详情抽屉。
 */
export function DeviceDetailSheet({ source_ip, on_close, on_mutated, on_open_domain }: DeviceDetailSheetProps) {
    const [range, set_range] = useState<DetailRange>('7d');
    const [detail, set_detail] = useState<DeviceDetailData | null>(null);
    const [loading, set_loading] = useState(false);
    const [error_msg, set_error_msg] = useState('');
    const [alias_input, set_alias_input] = useState('');
    const [note_input, set_note_input] = useState('');
    const [saving_alias, set_saving_alias] = useState(false);
    const [reload_nonce, set_reload_nonce] = useState(0);

    const [conn_items, set_conn_items] = useState<ConnectionLogItem[]>([]);
    const [conn_total, set_conn_total] = useState(0);
    const [conn_page, set_conn_page] = useState(1);
    const [conn_sort, set_conn_sort] = useState<ConnLogSortBy>('time');
    const [conn_loading, set_conn_loading] = useState(false);
    const conn_scroll_ref = useRef<HTMLDivElement>(null);

    const load_detail = useCallback(async (target_ip: string, target_range: DetailRange, signal?: AbortSignal) => {
        set_loading(true);
        set_error_msg('');
        const result = await ApiClient.get_device_detail(target_ip, target_range, signal);
        if (signal?.aborted) {
            return;
        }
        set_loading(false);
        if (result.code !== 0 || !result.data) {
            set_error_msg(result.msg);
            return;
        }
        set_detail(result.data);
        set_alias_input(result.data.alias || '');
        set_note_input(result.data.note || '');
        set_conn_items(result.data.recent_connections);
        set_conn_total(result.data.connection_total);
        set_conn_page(1);
        set_conn_sort('time');
    }, []);

    const load_conn_page = useCallback(
        async (target_ip: string, next_page: number, next_sort: ConnLogSortBy) => {
            set_conn_loading(true);
            const result = await ApiClient.list_device_connections(target_ip, {
                page: next_page,
                page_size: CONN_PAGE_SIZE,
                sort_by: next_sort,
            });
            set_conn_loading(false);
            if (result.code !== 0 || !result.data) {
                toast.error(result.msg);
                return;
            }
            set_conn_items(result.data.items);
            set_conn_total(result.data.total);
            set_conn_page(result.data.page);
            set_conn_sort(next_sort);
            conn_scroll_ref.current?.scrollTo({ top: 0 });
        },
        [],
    );

    useEffect(() => {
        if (!source_ip) {
            set_detail(null);
            set_conn_items([]);
            set_conn_total(0);
            set_conn_page(1);
            set_conn_sort('time');
            set_error_msg('');
            return;
        }
        const controller = new AbortController();
        void load_detail(source_ip, range, controller.signal);
        return () => {
            controller.abort();
        };
    }, [load_detail, range, reload_nonce, source_ip]);

    const alias_dirty = Boolean(
        detail && (alias_input.trim() !== (detail.alias || '').trim() || note_input.trim() !== (detail.note || '').trim()),
    );

    /**
     * 保存内网设备的自定义备注名称。
     * @param event 表单提交事件。
     */
    const handle_save_alias = async (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        if (!source_ip || !alias_dirty || saving_alias) {
            return;
        }
        set_saving_alias(true);
        const result = await ApiClient.save_device_alias(source_ip, {
            alias: alias_input.trim(),
            note: note_input.trim(),
        });
        set_saving_alias(false);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        set_detail((prev) => {
            return prev ? { ...prev, alias: result.data!.alias, note: result.data!.note } : prev;
        });
        set_alias_input(result.data.alias);
        set_note_input(result.data.note);
        toast.success('设备备注已保存');
        on_mutated();
    };

    return (
        <Sheet
            open={source_ip !== null}
            onOpenChange={(open) => {
                if (!open) {
                    on_close();
                }
            }}
        >
            <SheetContent className="sm:max-w-[92vw] md:max-w-[700px]">
                <SheetHeader>
                    <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-2">
                            <SheetTitle>{detail?.alias ? detail.alias : '未命名设备'}</SheetTitle>
                            <code className="selectable rounded bg-muted px-1.5 py-0.5 font-mono text-xs text-foreground tabular-nums">
                                {source_ip || ''}
                            </code>
                        </div>
                    </div>
                    <SheetDescription>查看 24 小时上传时段分布（识别凌晨无人时段静默外传）与该设备上传排行域名</SheetDescription>
                </SheetHeader>

                <div className="flex shrink-0 items-center justify-between gap-2 border-b border-border bg-muted/25 px-5 py-2.5">
                    <span className="text-xs text-muted-foreground">统计范围</span>
                    <div className="flex items-center gap-1">
                        <div className="inline-flex items-center rounded-md bg-muted p-0.5">
                            {DETAIL_RANGES.map((item) => {
                                const active = range === item.key;
                                return (
                                    <button
                                        key={item.key}
                                        type="button"
                                        onClick={() => {
                                            set_range(item.key);
                                        }}
                                        className={cn(
                                            'h-6 rounded px-2 font-mono text-[11px] font-medium transition-colors',
                                            active ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                                        )}
                                    >
                                        {item.label}
                                    </button>
                                );
                            })}
                        </div>
                        <Button
                            type="button"
                            variant="ghost"
                            size="icon-sm"
                            aria-label="刷新设备详情"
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

                <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-5 py-3.5 sm:overflow-hidden">
                    {loading && !detail ? (
                        <div className="flex min-h-0 flex-1 flex-col gap-3 py-2">
                            <div className="h-14 shrink-0 animate-pulse rounded-lg bg-muted" />
                            <div className="h-36 shrink-0 animate-pulse rounded-lg bg-muted" />
                            <div className="min-h-[200px] flex-1 animate-pulse rounded-lg bg-muted" />
                        </div>
                    ) : error_msg ? (
                        <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-center text-xs text-destructive">
                            <p>{error_msg}</p>
                            <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                className="mt-3"
                                onClick={() => {
                                    set_reload_nonce((val) => {
                                        return val + 1;
                                    });
                                }}
                            >
                                重试
                            </Button>
                        </div>
                    ) : detail ? (
                        <>
                            <form onSubmit={handle_save_alias} className="grid shrink-0 grid-cols-1 gap-2 sm:grid-cols-[156px_1fr_auto]">
                                <Input
                                    aria-label="设备备注名"
                                    placeholder="备注名（如 主力 PC）"
                                    maxLength={48}
                                    value={alias_input}
                                    disabled={saving_alias}
                                    onChange={(event) => {
                                        set_alias_input(event.target.value);
                                    }}
                                    on_clear={() => {
                                        set_alias_input('');
                                    }}
                                    className="h-8 text-xs"
                                />
                                <Input
                                    aria-label="设备附加说明"
                                    placeholder="可选备注说明"
                                    maxLength={120}
                                    value={note_input}
                                    disabled={saving_alias}
                                    onChange={(event) => {
                                        set_note_input(event.target.value);
                                    }}
                                    on_clear={() => {
                                        set_note_input('');
                                    }}
                                    className="h-8 text-xs"
                                />
                                <Button type="submit" variant="outline" size="sm" disabled={!alias_dirty || saving_alias}>
                                    {saving_alias ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
                                    保存备注
                                </Button>
                            </form>

                            <div className="grid shrink-0 grid-cols-2 gap-2 sm:grid-cols-4">
                                <div className="rounded-lg border border-border bg-muted/20 p-2">
                                    <div className="text-[11px] text-muted-foreground">总上传</div>
                                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums">
                                        {FormatTools.format_bytes(detail.upload_bytes)}
                                    </div>
                                </div>
                                <div
                                    className={cn(
                                        'rounded-lg border p-2',
                                        detail.night_upload_bytes > 0
                                            ? 'border-amber-500/35 bg-amber-500/[0.06]'
                                            : 'border-border bg-muted/20',
                                    )}
                                >
                                    <div className="text-[11px] text-muted-foreground">凌晨上传 (01-06)</div>
                                    <div
                                        className={cn(
                                            'mt-0.5 font-mono text-sm font-semibold tabular-nums',
                                            detail.night_upload_bytes > 0 && 'text-amber-700 dark:text-amber-400',
                                        )}
                                    >
                                        {FormatTools.format_bytes(detail.night_upload_bytes)}
                                    </div>
                                </div>
                                <div className="rounded-lg border border-border bg-muted/20 p-2">
                                    <div className="text-[11px] text-muted-foreground">总下载</div>
                                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums">
                                        {FormatTools.format_bytes(detail.download_bytes)}
                                    </div>
                                </div>
                                <div className="rounded-lg border border-border bg-muted/20 p-2">
                                    <div className="text-[11px] text-muted-foreground">域名 / 请求数</div>
                                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums">
                                        {FormatTools.format_number(detail.unique_domain_count)} / {FormatTools.format_number(detail.req_count)}
                                    </div>
                                </div>
                            </div>

                            <section className="shrink-0 space-y-1.5">
                                <div className="flex flex-wrap items-center justify-between gap-2">
                                    <h3 className="text-xs font-medium text-foreground">24 小时上下行流量分布</h3>
                                    <div className="flex items-center gap-3 text-[11px] text-muted-foreground">
                                        <span className="inline-flex items-center gap-1">
                                            <span className="size-2 rounded-[2px] bg-foreground" />
                                            上传
                                        </span>
                                        <span className="inline-flex items-center gap-1">
                                            <span className="size-2 rounded-[2px] bg-amber-500 dark:bg-amber-400" />
                                            凌晨上传
                                        </span>
                                        <span className="inline-flex items-center gap-1">
                                            <span className="size-2 rounded-[2px] bg-zinc-300 dark:bg-zinc-600" />
                                            下载
                                        </span>
                                    </div>
                                </div>
                                <div className="rounded-lg border border-border px-2.5 py-2">
                                    <HourlyBarChart points={detail.hourly_profile} height={126} />
                                </div>
                            </section>

                            <section className="shrink-0 space-y-1">
                                <div className="flex items-center justify-between">
                                    <h3 className="text-xs font-medium text-foreground">该设备上传 Top 域名 ({detail.top_domains.length})</h3>
                                    <span className="text-[11px] text-muted-foreground">点击域名联动查看审计详情</span>
                                </div>
                                <div className="max-h-[108px] divide-y divide-border/70 overflow-y-auto overscroll-contain rounded-lg border border-border">
                                    {detail.top_domains.length === 0 ? (
                                        <p className="px-4 py-4 text-center text-xs text-muted-foreground">周期内暂无域名流量记录</p>
                                    ) : (
                                        detail.top_domains.map((dom, index) => {
                                            return (
                                                <button
                                                    key={dom.host}
                                                    type="button"
                                                    onClick={() => {
                                                        on_open_domain(dom.host);
                                                    }}
                                                    className="group flex h-11 w-full items-center justify-between gap-3 px-3 text-left text-xs transition-colors hover:bg-muted/40"
                                                >
                                                    <div className="flex min-w-0 flex-1 items-center gap-1.5">
                                                        <span className="w-4 shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
                                                            {index + 1}
                                                        </span>
                                                        <GeoFlagIcon geo={dom.geo} ip={dom.last_dst_ip} />
                                                        <OverflowTooltip
                                                            text={dom.host}
                                                            className="font-mono text-xs font-medium text-foreground group-hover:underline"
                                                        />
                                                        {dom.is_new && <Badge variant="amber" className="shrink-0">新</Badge>}
                                                        {dom.trust_status === 'suspicious' && <Badge variant="destructive" className="shrink-0">可疑</Badge>}
                                                        {dom.trust_status === 'trusted' && <Badge variant="emerald" className="shrink-0">可信</Badge>}
                                                    </div>
                                                    <div className="flex shrink-0 items-center gap-2 font-mono text-[11px] leading-4 tabular-nums">
                                                        <div className="text-right">
                                                            <div className="font-semibold text-foreground">
                                                                ↑ {FormatTools.format_bytes(dom.upload_bytes)}
                                                            </div>
                                                            <div className="text-[10px] text-muted-foreground">
                                                                ↓ {FormatTools.format_bytes(dom.download_bytes)} · {FormatTools.format_number(dom.req_count)}次
                                                            </div>
                                                        </div>
                                                        <ArrowUpRight className="size-3.5 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100" />
                                                    </div>
                                                </button>
                                            );
                                        })
                                    )}
                                </div>
                            </section>

                            <section
                                aria-label="历史连接明细"
                                className="flex min-h-[210px] flex-1 flex-col overflow-hidden rounded-lg border border-border bg-card"
                            >
                                <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2">
                                    <div className="flex items-center gap-1.5">
                                        <h3 className="text-xs font-semibold text-foreground">历史连接明细</h3>
                                        <span className="font-mono text-[11px] text-muted-foreground tabular-nums">
                                            ({FormatTools.format_number(conn_total)})
                                        </span>
                                        {conn_loading && <Loader2 className="size-3 animate-spin text-muted-foreground" />}
                                    </div>

                                    <div className="inline-flex items-center rounded-md bg-muted p-0.5">
                                        {CONN_SORT_OPTIONS.map((opt) => {
                                            const active = conn_sort === opt.key;
                                            return (
                                                <button
                                                    key={opt.key}
                                                    type="button"
                                                    disabled={conn_loading}
                                                    onClick={() => {
                                                        if (source_ip && opt.key !== conn_sort) {
                                                            void load_conn_page(source_ip, 1, opt.key);
                                                        }
                                                    }}
                                                    className={cn(
                                                        'h-5 rounded px-2 text-[11px] font-medium transition-colors',
                                                        active
                                                            ? 'bg-background text-foreground shadow-xs'
                                                            : 'text-muted-foreground hover:text-foreground',
                                                    )}
                                                >
                                                    {opt.label}
                                                </button>
                                            );
                                        })}
                                    </div>
                                </div>

                                <div ref={conn_scroll_ref} className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
                                    {conn_items.length === 0 ? (
                                        <div className="flex h-full min-h-[120px] items-center justify-center px-4 text-center text-xs text-muted-foreground">
                                            暂无已关闭连接记录
                                        </div>
                                    ) : (
                                        <table className="w-full table-fixed border-collapse text-left text-xs">
                                            <thead>
                                                <tr className="h-8 text-[11px] text-muted-foreground">
                                                    <th className="sticky top-0 z-10 w-[118px] bg-muted px-3 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        时间
                                                    </th>
                                                    <th className="sticky top-0 z-10 bg-muted px-2.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        目标域名 / 端口与归属
                                                    </th>
                                                    <th className="sticky top-0 z-10 w-[152px] bg-muted px-2.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        节点 / 进程
                                                    </th>
                                                    <th className="sticky top-0 z-10 w-[104px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        上传 / 下载
                                                    </th>
                                                </tr>
                                            </thead>
                                            <DeviceConnLogsBody items={conn_items} on_open_domain={on_open_domain} />
                                        </table>
                                    )}
                                </div>

                                {conn_total > 0 && (
                                    <div className="flex shrink-0 items-center justify-between border-t border-border bg-muted/20 px-3 py-1.5 text-[11px] text-muted-foreground">
                                        <span className="font-mono tabular-nums">
                                            第 {conn_page} / {Math.max(1, Math.ceil(conn_total / CONN_PAGE_SIZE))} 页 · 共{' '}
                                            {FormatTools.format_number(conn_total)} 条
                                        </span>
                                        <div className="inline-flex items-center gap-1">
                                            <Button
                                                type="button"
                                                variant="outline"
                                                size="xs"
                                                disabled={conn_page <= 1 || conn_loading || !source_ip}
                                                onClick={() => {
                                                    if (source_ip) {
                                                        void load_conn_page(source_ip, conn_page - 1, conn_sort);
                                                    }
                                                }}
                                                className="h-6 px-2 text-[11px]"
                                            >
                                                <ChevronLeft className="size-3" />
                                                上一页
                                            </Button>
                                            <Button
                                                type="button"
                                                variant="outline"
                                                size="xs"
                                                disabled={conn_page >= Math.ceil(conn_total / CONN_PAGE_SIZE) || conn_loading || !source_ip}
                                                onClick={() => {
                                                    if (source_ip) {
                                                        void load_conn_page(source_ip, conn_page + 1, conn_sort);
                                                    }
                                                }}
                                                className="h-6 px-2 text-[11px]"
                                            >
                                                下一页
                                                <ChevronRight className="size-3" />
                                            </Button>
                                        </div>
                                    </div>
                                )}
                            </section>
                        </>
                    ) : null}
                </div>
            </SheetContent>
        </Sheet>
    );
}
