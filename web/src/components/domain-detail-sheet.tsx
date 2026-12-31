import { memo, useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import { Check, ChevronLeft, ChevronRight, Copy, Loader2, RefreshCw, Save, ShieldAlert, ShieldCheck, Unplug } from 'lucide-react';
import { toast } from 'sonner';
import { TrafficBarChart } from '@/components/mini-chart';
import { CountryFlag, GeoFlagIcon, format_geo_tooltip } from '@/components/country-flag';
import { ProcessForensicLine } from '@/components/process-forensic-line';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet';
import { OverflowTooltip } from '@/components/ui/tooltip';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { ConnectionLogItem, ConnLogSortBy, DetailRange, DomainDetailData, TrustStatus } from '@/lib/types';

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

const DomainConnLogsBody = memo(function DomainConnLogsBody({ items }: { items: ConnectionLogItem[] }) {
    return (
        <tbody className="divide-y divide-border/70">
            {items.map((conn) => {
                const is_live = conn.capture_source === 'live_active';
                const is_short = conn.capture_source === 'ws_log_short';
                const src_endpoint = `${conn.source_ip || '内部'}${conn.source_port > 0 ? `:${conn.source_port}` : ''}`;
                const dst_raw = `${conn.dst_ip || conn.host}${conn.dst_port > 0 ? `:${conn.dst_port}` : ''}`;
                const dst_display = conn.geo?.label ? `${dst_raw} · ${conn.geo.label}` : dst_raw;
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
                        <td className="px-2.5 py-1.5 align-middle font-mono text-[11px] tabular-nums">
                            <OverflowTooltip text={src_endpoint} className="selectable h-4 leading-4 text-foreground" />
                            <div className="mt-0.5 flex h-4 min-w-0 items-center gap-1 leading-4 text-muted-foreground">
                                <span className="shrink-0">→</span>
                                <GeoFlagIcon geo={conn.geo} ip={dst_raw} />
                                <OverflowTooltip
                                    text={dst_display}
                                    tooltip_text={format_geo_tooltip(conn.geo, dst_raw)}
                                    always={Boolean(conn.geo)}
                                    className="selectable leading-4"
                                />
                            </div>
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

interface DomainDetailSheetProps {
    host: string | null;
    on_close: () => void;
    on_mutated: () => void;
    on_open_device?: (source_ip: string) => void;
}

/**
 * 域名安全审计右侧详情宽抽屉（700px）：支持标记可信/可疑、一键断连、备注编辑、分时趋势、设备与节点分布及历史连接分页明细。
 * @param props 选中域名、关闭回调、变更通知与联动打开设备抽屉回调。
 * @returns 域名详情抽屉。
 */
export function DomainDetailSheet({ host, on_close, on_mutated, on_open_device }: DomainDetailSheetProps) {
    const [range, set_range] = useState<DetailRange>('24h');
    const [detail, set_detail] = useState<DomainDetailData | null>(null);
    const [loading, set_loading] = useState(false);
    const [error_msg, set_error_msg] = useState('');
    const [note_input, set_note_input] = useState('');
    const [saving_note, set_saving_note] = useState(false);
    const [acting_trust, set_acting_trust] = useState(false);
    const [disconnecting, set_disconnecting] = useState(false);
    const [copied, set_copied] = useState(false);
    const [reload_nonce, set_reload_nonce] = useState(0);

    const [conn_items, set_conn_items] = useState<ConnectionLogItem[]>([]);
    const [conn_total, set_conn_total] = useState(0);
    const [conn_page, set_conn_page] = useState(1);
    const [conn_sort, set_conn_sort] = useState<ConnLogSortBy>('time');
    const [conn_loading, set_conn_loading] = useState(false);
    const conn_scroll_ref = useRef<HTMLDivElement>(null);

    const load_detail = useCallback(
        async (target_host: string, target_range: DetailRange, signal?: AbortSignal) => {
            set_loading(true);
            set_error_msg('');
            const result = await ApiClient.get_domain_detail(target_host, target_range, signal);
            if (signal?.aborted) {
                return;
            }
            set_loading(false);
            if (result.code !== 0 || !result.data) {
                set_error_msg(result.msg);
                return;
            }
            set_detail(result.data);
            set_note_input(result.data.note || '');
            set_conn_items(result.data.recent_connections);
            set_conn_total(result.data.connection_total);
            set_conn_page(1);
            set_conn_sort('time');
        },
        [],
    );

    const load_conn_page = useCallback(
        async (target_host: string, next_page: number, next_sort: ConnLogSortBy) => {
            set_conn_loading(true);
            const result = await ApiClient.list_domain_connections(target_host, {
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
        if (!host) {
            set_detail(null);
            set_conn_items([]);
            set_conn_total(0);
            set_conn_page(1);
            set_conn_sort('time');
            set_error_msg('');
            set_copied(false);
            return;
        }
        const controller = new AbortController();
        void load_detail(host, range, controller.signal);
        return () => {
            controller.abort();
        };
    }, [host, load_detail, range, reload_nonce]);

    const note_dirty = Boolean(detail && note_input.trim() !== (detail.note || '').trim());

    /**
     * 复制域名到剪贴板。
     */
    const handle_copy_host = async (button_el: HTMLElement | null) => {
        if (!host) {
            return;
        }
        const ok = await FormatTools.copy_text(host, button_el);
        if (!ok) {
            toast.error('剪贴板不可用，请手动选择复制');
            return;
        }
        set_copied(true);
        toast.success('已复制域名');
        window.setTimeout(() => {
            set_copied(false);
        }, 1500);
    };

    /**
     * 更新域名信任状态（若点击已选中的状态则恢复为 `unknown`）。
     * @param target_status 目标信任状态。
     */
    const handle_change_trust = async (target_status: TrustStatus) => {
        if (!detail || acting_trust) {
            return;
        }
        const next_status: TrustStatus = detail.trust_status === target_status ? 'unknown' : target_status;
        set_acting_trust(true);
        const result = await ApiClient.update_domain_profile(detail.host, { trust_status: next_status });
        set_acting_trust(false);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        set_detail((prev) => {
            return prev ? { ...prev, trust_status: result.data!.trust_status } : prev;
        });
        toast.success(`已标记为「${FormatTools.trust_labels[result.data.trust_status]}」`);
        on_mutated();
    };

    /**
     * 保存域名管理备注。
     * @param event 表单提交事件。
     */
    const handle_save_note = async (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        if (!detail || !note_dirty || saving_note) {
            return;
        }
        set_saving_note(true);
        const result = await ApiClient.update_domain_profile(detail.host, { note: note_input.trim() });
        set_saving_note(false);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        set_detail((prev) => {
            return prev ? { ...prev, note: result.data!.note } : prev;
        });
        set_note_input(result.data.note);
        toast.success('域名备注已保存');
        on_mutated();
    };

    /**
     * 一键断开当前域名下的全部活跃连接。
     */
    const handle_disconnect_host = async () => {
        if (!host || disconnecting) {
            return;
        }
        set_disconnecting(true);
        const result = await ApiClient.disconnect_host(host);
        set_disconnecting(false);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        toast.success(result.data.disconnected > 0 ? `已断开 ${result.data.disconnected} 条活跃连接` : '当前无匹配的活跃连接');
        set_reload_nonce((val) => {
            return val + 1;
        });
        on_mutated();
    };

    const render_trust_badge = (status: TrustStatus) => {
        if (status === 'trusted') {
            return <Badge variant="emerald">可信</Badge>;
        }
        if (status === 'suspicious') {
            return <Badge variant="destructive">可疑</Badge>;
        }
        return <Badge variant="muted">未确认</Badge>;
    };

    return (
        <Sheet
            open={host !== null}
            onOpenChange={(open) => {
                if (!open) {
                    on_close();
                }
            }}
        >
            <SheetContent className="sm:max-w-[92vw] md:max-w-[700px]">
                <SheetHeader>
                    <div className="flex flex-wrap items-center gap-1.5">
                        <SheetTitle>域名审计详情</SheetTitle>
                        {detail?.is_new && <Badge variant="amber">新域名</Badge>}
                        {detail && render_trust_badge(detail.trust_status)}
                        {detail && detail.active_conn_count > 0 && (
                            <Badge variant="outline" className="font-mono tabular-nums">
                                {detail.active_conn_count} 活跃
                            </Badge>
                        )}
                    </div>
                    <SheetDescription className="flex min-w-0 items-center gap-1.5">
                        <OverflowTooltip text={host || ''} className="selectable font-mono text-xs text-foreground" />
                        {host && (
                            <button
                                type="button"
                                aria-label="复制域名"
                                onClick={(event) => {
                                    void handle_copy_host(event.currentTarget);
                                }}
                                className="inline-flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground"
                            >
                                {copied ? <Check className="size-3 text-emerald-500" /> : <Copy className="size-3" />}
                            </button>
                        )}
                    </SheetDescription>
                </SheetHeader>

                <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/25 px-5 py-2.5">
                    <div className="flex flex-wrap items-center gap-1.5">
                        <Button
                            type="button"
                            variant={detail?.trust_status === 'trusted' ? 'default' : 'outline'}
                            size="xs"
                            disabled={!detail || acting_trust}
                            onClick={() => {
                                void handle_change_trust('trusted');
                            }}
                        >
                            <ShieldCheck className="size-3.5" />
                            {detail?.trust_status === 'trusted' ? '已标可信' : '标记可信'}
                        </Button>
                        <Button
                            type="button"
                            variant={detail?.trust_status === 'suspicious' ? 'destructive' : 'outline'}
                            size="xs"
                            disabled={!detail || acting_trust}
                            onClick={() => {
                                void handle_change_trust('suspicious');
                            }}
                        >
                            <ShieldAlert className="size-3.5" />
                            {detail?.trust_status === 'suspicious' ? '已标可疑' : '标记可疑'}
                        </Button>
                        <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            disabled={!host || disconnecting}
                            onClick={() => {
                                void handle_disconnect_host();
                            }}
                            className="text-destructive hover:text-destructive"
                        >
                            {disconnecting ? <Loader2 className="size-3.5 animate-spin" /> : <Unplug className="size-3.5" />}
                            断开活跃连接
                        </Button>
                    </div>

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
                            aria-label="刷新域名详情"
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
                            <form onSubmit={handle_save_note} className="flex shrink-0 items-center gap-2">
                                <Input
                                    aria-label="域名备注"
                                    placeholder="添加域名用途备注（如：Google 代码同步、群晖备份等）"
                                    maxLength={200}
                                    value={note_input}
                                    disabled={saving_note}
                                    onChange={(event) => {
                                        set_note_input(event.target.value);
                                    }}
                                    on_clear={() => {
                                        set_note_input('');
                                    }}
                                    wrapper_class_name="flex-1"
                                    className="h-8 text-xs"
                                />
                                <Button type="submit" variant="outline" size="sm" disabled={!note_dirty || saving_note}>
                                    {saving_note ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
                                    保存
                                </Button>
                            </form>

                            <div className="grid shrink-0 grid-cols-2 gap-2 sm:grid-cols-4">
                                <div className="rounded-lg border border-border bg-muted/20 p-2">
                                    <div className="text-[11px] text-muted-foreground">周期上传</div>
                                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums">
                                        {FormatTools.format_bytes(detail.upload_bytes)}
                                    </div>
                                </div>
                                <div className="rounded-lg border border-border bg-muted/20 p-2">
                                    <div className="text-[11px] text-muted-foreground">周期下载</div>
                                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums">
                                        {FormatTools.format_bytes(detail.download_bytes)}
                                    </div>
                                </div>
                                <div className="rounded-lg border border-border bg-muted/20 p-2">
                                    <div className="text-[11px] text-muted-foreground">上 / 下行比</div>
                                    <div
                                        className={cn(
                                            'mt-0.5 font-mono text-sm font-semibold tabular-nums',
                                            detail.upload_ratio >= 2 && detail.upload_bytes > 1048576 && 'text-destructive',
                                        )}
                                    >
                                        {FormatTools.format_ratio(detail.upload_ratio, detail.upload_bytes, detail.download_bytes)}
                                    </div>
                                </div>
                                <div className="rounded-lg border border-border bg-muted/20 p-2">
                                    <div className="text-[11px] text-muted-foreground">请求次数</div>
                                    <div className="mt-0.5 font-mono text-sm font-semibold tabular-nums">
                                        {FormatTools.format_number(detail.req_count)}
                                    </div>
                                </div>
                            </div>

                            <div className="flex shrink-0 flex-col gap-1 rounded-md border border-border/70 bg-muted/20 px-3 py-1.5 text-[11px] text-muted-foreground">
                                <div className="flex items-center justify-between gap-2">
                                    <span className="shrink-0">最后目标 IP / 归属：</span>
                                    <div className="flex min-w-0 items-center gap-1.5 text-foreground">
                                        <CountryFlag
                                            code={detail.geo?.country_code}
                                            title={format_geo_tooltip(detail.geo, detail.last_dst_ip)}
                                        />
                                        {detail.last_dst_ip ? (
                                            <span className="selectable shrink-0 font-mono tabular-nums">{detail.last_dst_ip}</span>
                                        ) : (
                                            <span className="text-muted-foreground">暂无 IP 记录</span>
                                        )}
                                        {detail.geo && (
                                            <>
                                                <span className="shrink-0 text-muted-foreground">·</span>
                                                <OverflowTooltip text={detail.geo.detail} className="text-muted-foreground" />
                                            </>
                                        )}
                                    </div>
                                </div>
                                <div className="flex flex-wrap items-center justify-between gap-2">
                                    <span>
                                        首次出现：<span className="font-mono text-foreground tabular-nums">{FormatTools.format_time(detail.first_seen_at)}</span>
                                        {detail.first_source_ip ? ` (${detail.first_source_ip})` : ''}
                                    </span>
                                    <span>
                                        最近活跃：<span className="font-mono text-foreground tabular-nums">{FormatTools.format_time(detail.last_seen_at)}</span>
                                    </span>
                                </div>
                            </div>

                            <section className="shrink-0 space-y-1.5">
                                <div className="flex items-center justify-between">
                                    <h3 className="text-xs font-medium text-foreground">
                                        {range === '24h' ? '24 小时上下行流量分布' : '每日上下行流量分布'}
                                    </h3>
                                    <div className="flex items-center gap-3 text-[11px] text-muted-foreground">
                                        <span className="inline-flex items-center gap-1">
                                            <span className="size-2 rounded-[2px] bg-foreground" />
                                            上传
                                        </span>
                                        <span className="inline-flex items-center gap-1">
                                            <span className="size-2 rounded-[2px] bg-zinc-300 dark:bg-zinc-600" />
                                            下载
                                        </span>
                                    </div>
                                </div>
                                <div className="rounded-lg border border-border px-2.5 py-2">
                                    <TrafficBarChart
                                        points={detail.trend}
                                        granularity={range === '24h' ? 'hour' : 'day'}
                                        height={122}
                                    />
                                </div>
                            </section>

                            <div className="grid shrink-0 grid-cols-1 gap-2.5 sm:grid-cols-2">
                                <section className="space-y-1">
                                    <h3 className="text-xs font-medium text-foreground">访问设备分布 ({detail.devices.length})</h3>
                                    <div className="max-h-[88px] divide-y divide-border/70 overflow-y-auto overscroll-contain rounded-lg border border-border">
                                        {detail.devices.length === 0 ? (
                                            <p className="px-3 py-3 text-center text-xs text-muted-foreground">暂无设备记录</p>
                                        ) : (
                                            detail.devices.map((dev) => {
                                                const has_alias = Boolean(dev.alias.trim());
                                                const dev_label = has_alias ? dev.alias : '未命名设备';
                                                return (
                                                    <div key={dev.source_ip} className="flex h-11 items-center justify-between gap-2 px-2.5 text-xs">
                                                        <div className="min-w-0 flex-1">
                                                            {on_open_device ? (
                                                                <button
                                                                    type="button"
                                                                    onClick={() => {
                                                                        on_open_device(dev.source_ip);
                                                                    }}
                                                                    className={cn(
                                                                        'block h-4 w-full min-w-0 text-left leading-4 underline-offset-4 hover:underline',
                                                                        has_alias
                                                                            ? 'font-medium text-foreground'
                                                                            : 'font-normal text-muted-foreground hover:text-foreground',
                                                                    )}
                                                                >
                                                                    <OverflowTooltip text={dev_label} />
                                                                </button>
                                                            ) : (
                                                                <OverflowTooltip
                                                                    text={dev_label}
                                                                    className={cn(
                                                                        'h-4 leading-4',
                                                                        has_alias ? 'font-medium text-foreground' : 'text-muted-foreground',
                                                                    )}
                                                                />
                                                            )}
                                                            <OverflowTooltip
                                                                text={dev.source_ip}
                                                                className="selectable font-mono text-[10px] leading-3.5 text-muted-foreground tabular-nums"
                                                            />
                                                        </div>
                                                        <div className="shrink-0 text-right font-mono text-[11px] leading-4 tabular-nums">
                                                            <div className="font-medium text-foreground">↑ {FormatTools.format_bytes(dev.upload_bytes)}</div>
                                                            <div className="text-[10px] text-muted-foreground">
                                                                ↓ {FormatTools.format_bytes(dev.download_bytes)} · {FormatTools.format_number(dev.req_count)}次
                                                            </div>
                                                        </div>
                                                    </div>
                                                );
                                            })
                                        )}
                                    </div>
                                </section>

                                <section className="space-y-1">
                                    <h3 className="text-xs font-medium text-foreground">节点与订阅分布 ({detail.nodes.length})</h3>
                                    <div className="max-h-[88px] divide-y divide-border/70 overflow-y-auto overscroll-contain rounded-lg border border-border">
                                        {detail.nodes.length === 0 ? (
                                            <p className="px-3 py-3 text-center text-xs text-muted-foreground">暂无节点记录</p>
                                        ) : (
                                            detail.nodes.map((node) => {
                                                const node_label = node.node_name || '默认出站';
                                                const prov_label = FormatTools.provider_label(node.provider_name);
                                                return (
                                                    <div
                                                        key={`${node.provider_name}-${node.node_name}`}
                                                        className="flex h-11 items-center justify-between gap-2 px-2.5 text-xs"
                                                    >
                                                        <div className="min-w-0 flex-1">
                                                            <OverflowTooltip text={node_label} className="font-medium text-foreground" />
                                                            <OverflowTooltip
                                                                text={prov_label}
                                                                className="text-[10px] leading-3.5 text-muted-foreground"
                                                            />
                                                        </div>
                                                        <div className="shrink-0 text-right font-mono text-[11px] leading-4 tabular-nums">
                                                            <div className="font-medium text-foreground">↑ {FormatTools.format_bytes(node.upload_bytes)}</div>
                                                            <div className="text-[10px] text-muted-foreground">
                                                                ↓ {FormatTools.format_bytes(node.download_bytes)} · {FormatTools.format_number(node.req_count)}次
                                                            </div>
                                                        </div>
                                                    </div>
                                                );
                                            })
                                        )}
                                    </div>
                                </section>
                            </div>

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
                                                        if (host && opt.key !== conn_sort) {
                                                            void load_conn_page(host, 1, opt.key);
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
                                            暂无历史连接明细（活跃连接关闭后自动落盘）
                                        </div>
                                    ) : (
                                        <table className="w-full table-fixed border-collapse text-left text-xs">
                                            <thead>
                                                <tr className="h-8 text-[11px] text-muted-foreground">
                                                    <th className="sticky top-0 z-10 w-[118px] bg-muted px-3 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        时间
                                                    </th>
                                                    <th className="sticky top-0 z-10 bg-muted px-2.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        源设备 / 目标与归属
                                                    </th>
                                                    <th className="sticky top-0 z-10 w-[152px] bg-muted px-2.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        节点 / 进程
                                                    </th>
                                                    <th className="sticky top-0 z-10 w-[104px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                                        上传 / 下载
                                                    </th>
                                                </tr>
                                            </thead>
                                            <DomainConnLogsBody items={conn_items} />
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
                                                disabled={conn_page <= 1 || conn_loading || !host}
                                                onClick={() => {
                                                    if (host) {
                                                        void load_conn_page(host, conn_page - 1, conn_sort);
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
                                                disabled={conn_page >= Math.ceil(conn_total / CONN_PAGE_SIZE) || conn_loading || !host}
                                                onClick={() => {
                                                    if (host) {
                                                        void load_conn_page(host, conn_page + 1, conn_sort);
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
