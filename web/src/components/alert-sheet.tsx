import { useCallback, useEffect, useState } from 'react';
import { BellOff, CheckCircle2, Eye, EyeOff, Loader2, RefreshCw, ShieldAlert } from 'lucide-react';
import { toast } from 'sonner';
import { Badge } from '@/components/ui/badge';
import { CountryFlag, format_geo_tooltip } from '@/components/country-flag';
import { Button } from '@/components/ui/button';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '@/components/ui/sheet';
import { OverflowTooltip } from '@/components/ui/tooltip';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { AlertEventItem, AlertStatusFilter } from '@/lib/types';

const { cn } = StyleUtils;

interface AlertSheetProps {
    open: boolean;
    on_close: () => void;
    on_mutated: () => void;
    on_open_domain: (host: string) => void;
}

/**
 * 右侧新域名上传告警处置抽屉：支持切换「待处理 / 全部历史」，提供一键标可信并关闭、标可疑并断连、忽略本次与查看域名详情。
 * @param props 开关状态、关闭回调、变更通知与联动打开域名详情回调。
 * @returns 告警抽屉组件。
 */
export function AlertSheet({ open, on_close, on_mutated, on_open_domain }: AlertSheetProps) {
    const [status_filter, set_status_filter] = useState<AlertStatusFilter>('open');
    const [items, set_items] = useState<AlertEventItem[]>([]);
    const [open_count, set_open_count] = useState(0);
    const [loading, set_loading] = useState(false);
    const [error_msg, set_error_msg] = useState('');
    const [acting_id, set_acting_id] = useState<number | null>(null);
    const [reload_nonce, set_reload_nonce] = useState(0);

    const load_alerts = useCallback(async (target_status: AlertStatusFilter, signal?: AbortSignal) => {
        set_loading(true);
        set_error_msg('');
        const result = await ApiClient.list_alerts(target_status, signal);
        if (signal?.aborted) {
            return;
        }
        set_loading(false);
        if (result.code !== 0 || !result.data) {
            set_error_msg(result.msg);
            return;
        }
        set_items(result.data.items);
        set_open_count(result.data.open_count);
    }, []);

    useEffect(() => {
        if (!open) {
            return;
        }
        const controller = new AbortController();
        void load_alerts(status_filter, controller.signal);
        return () => {
            controller.abort();
        };
    }, [load_alerts, open, reload_nonce, status_filter]);

    /**
     * 标记域名为可信并关闭告警。
     * @param alert 告警条目。
     */
    const handle_trust_resolve = async (alert: AlertEventItem) => {
        if (acting_id !== null) {
            return;
        }
        set_acting_id(alert.id);
        const result = await ApiClient.update_alert(alert.id, {
            status: 'resolved',
            trust_status: 'trusted',
        });
        set_acting_id(null);
        if (result.code !== 0) {
            toast.error(result.msg);
            return;
        }
        toast.success(`已将 ${alert.host} 标记为可信并关闭告警`);
        set_reload_nonce((val) => {
            return val + 1;
        });
        on_mutated();
    };

    /**
     * 标记域名为可疑、关闭告警并立即断开该域名的所有活跃连接。
     * @param alert 告警条目。
     */
    const handle_suspicious_disconnect = async (alert: AlertEventItem) => {
        if (acting_id !== null) {
            return;
        }
        set_acting_id(alert.id);
        const patch_res = await ApiClient.update_alert(alert.id, {
            status: 'resolved',
            trust_status: 'suspicious',
        });
        if (patch_res.code !== 0) {
            set_acting_id(null);
            toast.error(patch_res.msg);
            return;
        }
        const kill_res = await ApiClient.disconnect_host(alert.host);
        set_acting_id(null);
        const killed_count = kill_res.data?.disconnected || 0;
        toast.success(`已标记可疑${killed_count > 0 ? `并断开 ${killed_count} 条活跃连接` : ''}`);
        set_reload_nonce((val) => {
            return val + 1;
        });
        on_mutated();
    };

    /**
     * 忽略单条告警事件。
     * @param alert 告警条目。
     */
    const handle_ignore = async (alert: AlertEventItem) => {
        if (acting_id !== null) {
            return;
        }
        set_acting_id(alert.id);
        const result = await ApiClient.update_alert(alert.id, { status: 'ignored' });
        set_acting_id(null);
        if (result.code !== 0) {
            toast.error(result.msg);
            return;
        }
        toast.success('已忽略本次告警');
        set_reload_nonce((val) => {
            return val + 1;
        });
        on_mutated();
    };

    const render_status_badge = (status: AlertEventItem['status']) => {
        if (status === 'open') {
            return <Badge variant="destructive">待处理</Badge>;
        }
        if (status === 'resolved') {
            return <Badge variant="emerald">已处置</Badge>;
        }
        return <Badge variant="muted">已忽略</Badge>;
    };

    return (
        <Sheet
            open={open}
            onOpenChange={(next_open) => {
                if (!next_open) {
                    on_close();
                }
            }}
        >
            <SheetContent className="sm:max-w-[92vw] md:max-w-[600px]">
                <SheetHeader>
                    <div className="flex items-center gap-2">
                        <SheetTitle>陌生新域名上传告警</SheetTitle>
                        {open_count > 0 && (
                            <Badge variant="destructive" className="font-mono tabular-nums">
                                {open_count} 待处理
                            </Badge>
                        )}
                    </div>
                    <SheetDescription>当观察窗口内首次出现的新域名产生大额上传时自动触发，仅在面板内静默呈现</SheetDescription>
                </SheetHeader>

                <div className="flex shrink-0 items-center justify-between border-b border-border bg-muted/25 px-5 py-2.5">
                    <div className="inline-flex items-center rounded-lg bg-muted p-0.5">
                        <button
                            type="button"
                            onClick={() => {
                                set_status_filter('open');
                            }}
                            className={cn(
                                'h-7 rounded-md px-3 text-xs font-medium transition-colors',
                                status_filter === 'open' ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                            )}
                        >
                            待处理 ({open_count})
                        </button>
                        <button
                            type="button"
                            onClick={() => {
                                set_status_filter('all');
                            }}
                            className={cn(
                                'h-7 rounded-md px-3 text-xs font-medium transition-colors',
                                status_filter === 'all' ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                            )}
                        >
                            全部历史
                        </button>
                    </div>

                    <Button
                        type="button"
                        variant="ghost"
                        size="icon-sm"
                        aria-label="刷新告警"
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

                <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
                    {loading && items.length === 0 ? (
                        <div className="space-y-3">
                            {Array.from({ length: 4 }).map((_, index) => {
                                return <div key={index} className="h-28 animate-pulse rounded-lg bg-muted" />;
                            })}
                        </div>
                    ) : error_msg ? (
                        <div className="rounded-lg border border-destructive/30 bg-destructive/5 p-4 text-center text-xs text-destructive">
                            <p>{error_msg}</p>
                        </div>
                    ) : items.length === 0 ? (
                        <div className="flex flex-col items-center justify-center py-16 text-center">
                            <div className="mb-3 flex size-10 items-center justify-center rounded-lg border border-border bg-muted/50 text-muted-foreground">
                                <BellOff className="size-4" />
                            </div>
                            <p className="text-sm font-medium text-foreground">
                                {status_filter === 'open' ? '当前没有待处理告警' : '暂无历史告警记录'}
                            </p>
                            <p className="mt-1 text-xs text-muted-foreground">内网终端向陌生新域名上传超阈值流量时将在此汇总</p>
                        </div>
                    ) : (
                        <div className="space-y-3">
                            {items.map((item) => {
                                const busy = acting_id === item.id;
                                return (
                                    <div key={item.id} className="space-y-2.5 rounded-lg border border-border bg-card p-3.5 shadow-2xs">
                                        <div className="flex items-start justify-between gap-2">
                                            <div className="min-w-0 flex-1">
                                                <button
                                                    type="button"
                                                    onClick={() => {
                                                        on_open_domain(item.host);
                                                    }}
                                                    className="block w-full min-w-0 text-left font-mono text-[13px] font-semibold text-foreground underline-offset-4 hover:underline"
                                                >
                                                    <OverflowTooltip text={item.host} />
                                                </button>
                                                {(item.geo || item.last_dst_ip) && (
                                                    <div className="mt-1 flex min-w-0 items-center gap-1.5 text-[11px] text-muted-foreground">
                                                        <CountryFlag
                                                            code={item.geo?.country_code}
                                                            title={format_geo_tooltip(item.geo, item.last_dst_ip)}
                                                        />
                                                        {item.last_dst_ip && (
                                                            <span className="selectable shrink-0 font-mono text-foreground tabular-nums">
                                                                {item.last_dst_ip}
                                                            </span>
                                                        )}
                                                        {item.geo && (
                                                            <>
                                                                {item.last_dst_ip && <span className="shrink-0">·</span>}
                                                                <OverflowTooltip text={item.geo.detail} className="text-muted-foreground" />
                                                            </>
                                                        )}
                                                    </div>
                                                )}
                                                <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] text-muted-foreground">
                                                    <span>
                                                        设备：
                                                        <span className="font-mono text-foreground tabular-nums">
                                                            {item.device_alias ? `${item.device_alias} (${item.source_ip})` : item.source_ip || '未知'}
                                                        </span>
                                                    </span>
                                                    <span>·</span>
                                                    <span className="font-mono tabular-nums">{FormatTools.format_time(item.triggered_at)}</span>
                                                </div>
                                            </div>
                                            <div className="flex shrink-0 items-center gap-1">
                                                {item.trust_status === 'trusted' && <Badge variant="emerald">可信</Badge>}
                                                {item.trust_status === 'suspicious' && <Badge variant="destructive">可疑</Badge>}
                                                {render_status_badge(item.status)}
                                            </div>
                                        </div>

                                        <div className="flex items-center justify-between rounded-md border border-border/70 bg-muted/30 px-3 py-1.5 font-mono text-xs tabular-nums">
                                            <span>
                                                累计上传：<strong className="text-destructive">{FormatTools.format_bytes(item.upload_bytes)}</strong>
                                            </span>
                                            <span className="text-muted-foreground">{FormatTools.format_number(item.req_count)} 次请求</span>
                                        </div>

                                        {item.detail && (
                                            <OverflowTooltip
                                                text={item.detail}
                                                className="text-xs leading-relaxed text-muted-foreground"
                                            />
                                        )}

                                        <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                                            {item.status === 'open' && (
                                                <>
                                                    <Button
                                                        type="button"
                                                        variant="outline"
                                                        size="xs"
                                                        disabled={busy}
                                                        onClick={() => {
                                                            void handle_trust_resolve(item);
                                                        }}
                                                    >
                                                        {busy ? <Loader2 className="size-3 animate-spin" /> : <CheckCircle2 className="size-3" />}
                                                        标记可信并关闭
                                                    </Button>
                                                    <Button
                                                        type="button"
                                                        variant="destructive"
                                                        size="xs"
                                                        disabled={busy}
                                                        onClick={() => {
                                                            void handle_suspicious_disconnect(item);
                                                        }}
                                                    >
                                                        <ShieldAlert className="size-3" />
                                                        标记可疑并断连
                                                    </Button>
                                                    <Button
                                                        type="button"
                                                        variant="ghost"
                                                        size="xs"
                                                        disabled={busy}
                                                        onClick={() => {
                                                            void handle_ignore(item);
                                                        }}
                                                        className="text-muted-foreground"
                                                    >
                                                        <EyeOff className="size-3" />
                                                        忽略本次
                                                    </Button>
                                                </>
                                            )}
                                            <Button
                                                type="button"
                                                variant="ghost"
                                                size="xs"
                                                onClick={() => {
                                                    on_open_domain(item.host);
                                                }}
                                                className="ml-auto text-muted-foreground hover:text-foreground"
                                            >
                                                <Eye className="size-3" />
                                                域名详情
                                            </Button>
                                        </div>
                                    </div>
                                );
                            })}
                        </div>
                    )}
                </div>
            </SheetContent>
        </Sheet>
    );
}
