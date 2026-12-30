import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Eye, Laptop, Loader2, Moon, PencilLine, RefreshCw, Save, Search } from 'lucide-react';
import { toast } from 'sonner';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { HoverTooltip, OverflowTooltip } from '@/components/ui/tooltip';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type { DeviceListData, DeviceListItem, DeviceRange } from '@/lib/types';

const { cn } = StyleUtils;

const DEVICE_RANGES: Array<{ key: DeviceRange; label: string }> = [
    { key: '24h', label: '24 小时' },
    { key: '7d', label: '7 天' },
    { key: '30d', label: '30 天' },
];

interface DevicesPageProps {
    mutation_tick: number;
    on_open_device: (source_ip: string) => void;
    on_mutated: () => void;
}

/**
 * 内网设备审计页面：展示每台终端的总上传、凌晨 01–06 点上传高亮、总下载、请求与域名规模，支持快速设置备注名与抽屉下钻。
 * @param props 全局变更信号、打开设备抽屉回调与变更通知。
 * @returns 设备视角页面组件。
 */
export function DevicesPage({ mutation_tick, on_open_device, on_mutated }: DevicesPageProps) {
    const [range, set_range] = useState<DeviceRange>('24h');
    const [search_text, set_search_text] = useState('');
    const [items, set_items] = useState<DeviceListItem[]>(() => {
        return ApiClient.peek_cache<DeviceListData>('/devices?range=24h')?.items || [];
    });
    const [loading, set_loading] = useState<boolean>(() => {
        return ApiClient.peek_cache<DeviceListData>('/devices?range=24h') === null;
    });
    const [error_msg, set_error_msg] = useState('');
    const [reload_nonce, set_reload_nonce] = useState(0);

    const [editing_device, set_editing_device] = useState<DeviceListItem | null>(null);
    const [alias_input, set_alias_input] = useState('');
    const [note_input, set_note_input] = useState('');
    const [saving_alias, set_saving_alias] = useState(false);

    const search_input_ref = useRef<HTMLInputElement>(null);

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

    const load_devices = useCallback(
        async (signal?: AbortSignal) => {
            const cached = ApiClient.peek_cache<DeviceListData>(`/devices?range=${range}`);
            if (cached) {
                set_items(cached.items);
            } else {
                set_loading(true);
            }
            set_error_msg('');
            const result = await ApiClient.list_devices(range, signal);
            if (signal?.aborted) {
                return;
            }
            set_loading(false);
            if (result.code !== 0 || !result.data) {
                set_error_msg(result.msg);
                return;
            }
            set_items(result.data.items);
        },
        [range],
    );

    useEffect(() => {
        const controller = new AbortController();
        void load_devices(controller.signal);
        return () => {
            controller.abort();
        };
    }, [load_devices, mutation_tick, reload_nonce]);

    /**
     * 打开设备备注快捷修改弹窗。
     * @param device 目标设备条目。
     */
    const open_alias_editor = (device: DeviceListItem) => {
        set_editing_device(device);
        set_alias_input(device.alias || '');
        set_note_input(device.note || '');
    };

    /**
     * 提交设备备注修改。
     * @param event 表单提交事件。
     */
    const handle_save_alias = async (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        if (!editing_device || saving_alias) {
            return;
        }
        set_saving_alias(true);
        const result = await ApiClient.save_device_alias(editing_device.source_ip, {
            alias: alias_input.trim(),
            note: note_input.trim(),
        });
        set_saving_alias(false);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        toast.success('设备备注名已更新');
        set_editing_device(null);
        on_mutated();
    };

    const filtered_items = useMemo(() => {
        const needle = search_text.trim().toLowerCase();
        if (!needle) {
            return items;
        }
        return items.filter((device) => {
            return (
                device.source_ip.toLowerCase().includes(needle) ||
                device.alias.toLowerCase().includes(needle) ||
                device.note.toLowerCase().includes(needle)
            );
        });
    }, [items, search_text]);

    const total_night_upload = items.reduce((sum, item) => {
        return sum + item.night_upload_bytes;
    }, 0);

    return (
        <main className="mx-auto flex min-h-0 w-full max-w-[1200px] flex-1 flex-col px-3 py-4 sm:px-6 sm:py-5">
            <div className="mb-3 flex shrink-0 flex-wrap items-center justify-between gap-2.5">
                <div className="flex flex-wrap items-center gap-2">
                    <div role="tablist" aria-label="设备统计时间范围" className="inline-flex items-center gap-0.5 rounded-lg bg-muted p-0.5">
                        {DEVICE_RANGES.map((opt) => {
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

                    <div className="relative flex w-[220px] items-center rounded-md border border-input bg-background shadow-xs focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/20 sm:w-[260px]">
                        <Search className="ml-2.5 size-3.5 shrink-0 text-muted-foreground" />
                        <Input
                            ref={search_input_ref}
                            aria-label="搜索设备备注或 IP"
                            placeholder="过滤设备备注名或 IP（/）"
                            value={search_text}
                            maxLength={100}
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
                </div>

                <div className="flex items-center gap-2.5 text-xs text-muted-foreground">
                    <span className="hidden items-center gap-1.5 sm:inline-flex">
                        <Moon className="size-3.5 text-amber-600 dark:text-amber-400" />
                        全网凌晨 (01–06点) 累计上传：
                        <strong
                            className={cn(
                                'font-mono tabular-nums',
                                total_night_upload > 0 ? 'text-amber-700 dark:text-amber-400' : 'text-foreground',
                            )}
                        >
                            {FormatTools.format_bytes(total_night_upload)}
                        </strong>
                    </span>

                    <Button
                        type="button"
                        variant="outline"
                        size="icon"
                        aria-label="刷新设备列表"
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

            <section aria-label="内网设备列表" className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-border bg-card">
                {loading && items.length === 0 ? (
                    <div className="divide-y divide-border/70">
                        {Array.from({ length: 8 }).map((_, index) => {
                            return (
                                <div key={index} className="flex h-12 items-center gap-4 px-4">
                                    <div className="h-3.5 w-44 animate-pulse rounded bg-muted" />
                                    <div className="ml-auto h-3.5 w-24 animate-pulse rounded bg-muted" />
                                    <div className="h-3.5 w-24 animate-pulse rounded bg-muted" />
                                </div>
                            );
                        })}
                    </div>
                ) : error_msg ? (
                    <div className="flex flex-1 flex-col items-center justify-center px-6 py-16 text-center">
                        <p className="text-sm font-medium text-foreground">设备数据加载失败</p>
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
                ) : filtered_items.length === 0 ? (
                    <div className="flex flex-1 flex-col items-center justify-center px-6 py-16 text-center">
                        <div className="mb-3 flex size-10 items-center justify-center rounded-lg border border-border bg-muted/50 text-muted-foreground">
                            <Laptop className="size-4" />
                        </div>
                        <p className="text-sm font-medium text-foreground">
                            {search_text.trim() ? '未找到匹配的内网设备' : '当前周期内暂无活跃内网设备'}
                        </p>
                        <p className="mt-1 text-xs text-muted-foreground">
                            {search_text.trim() ? '可清除过滤词查看全部设备' : '局域网终端产生代理或直连请求后将自动出现'}
                        </p>
                    </div>
                ) : (
                    <div className="min-h-0 flex-1 overflow-auto">
                        <table className="w-full min-w-[960px] table-fixed border-collapse text-left">
                            <thead>
                                <tr className="h-10 text-xs font-medium text-muted-foreground">
                                    <th className="sticky top-0 z-10 bg-muted px-3.5 font-medium shadow-[inset_0_-1px_0_var(--border)]">
                                        内网设备 / IP
                                    </th>
                                    <th className="sticky top-0 z-10 w-[112px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        总上传
                                    </th>
                                    <th className="sticky top-0 z-10 w-[150px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        凌晨上传 (01–06点)
                                    </th>
                                    <th className="sticky top-0 z-10 w-[112px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        总下载
                                    </th>
                                    <th className="sticky top-0 z-10 w-[96px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        请求数
                                    </th>
                                    <th className="sticky top-0 z-10 w-[96px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        访问域名数
                                    </th>
                                    <th className="sticky top-0 z-10 w-[86px] bg-muted px-3 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        活跃连接
                                    </th>
                                    <th className="sticky top-0 z-10 w-[136px] bg-muted px-3 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        最近活跃
                                    </th>
                                    <th className="sticky top-0 z-10 w-[92px] bg-muted pr-3.5 pl-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                        操作
                                    </th>
                                </tr>
                            </thead>
                            <tbody className="divide-y divide-border/70">
                                {filtered_items.map((device) => {
                                    const has_alias = Boolean(device.alias.trim());
                                    const has_night = device.night_upload_bytes > 0;
                                    const night_pct =
                                        has_night && device.upload_bytes > 0
                                            ? Math.min(100, (device.night_upload_bytes / device.upload_bytes) * 100)
                                            : 0;

                                    return (
                                        <tr key={device.source_ip} className="group h-[52px] transition-colors hover:bg-muted/30">
                                            <td className="max-w-[300px] px-3.5 py-1.5 align-middle">
                                                <button
                                                    type="button"
                                                    onClick={() => {
                                                        on_open_device(device.source_ip);
                                                    }}
                                                    className="block w-full min-w-0 text-left"
                                                >
                                                    <div className="flex h-[18px] min-w-0 items-center leading-[18px]">
                                                        <OverflowTooltip
                                                            text={has_alias ? device.alias : '未命名设备'}
                                                            className={cn(
                                                                'text-[13px] underline-offset-4 group-hover:underline',
                                                                has_alias
                                                                    ? 'font-medium text-foreground'
                                                                    : 'font-normal text-muted-foreground group-hover:text-foreground',
                                                            )}
                                                        />
                                                    </div>
                                                    <div className="mt-0.5 flex h-4 min-w-0 items-center gap-1.5 leading-4 text-[11px] text-muted-foreground">
                                                        <code className="selectable shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
                                                            {device.source_ip}
                                                        </code>
                                                        {device.note && (
                                                            <>
                                                                <span className="shrink-0 text-muted-foreground/50">·</span>
                                                                <OverflowTooltip
                                                                    text={device.note}
                                                                    className="text-[11px] text-muted-foreground"
                                                                />
                                                            </>
                                                        )}
                                                    </div>
                                                </button>
                                            </td>

                                            <td className="px-3 text-right font-mono text-xs font-semibold whitespace-nowrap text-foreground tabular-nums">
                                                {FormatTools.format_bytes(device.upload_bytes)}
                                            </td>

                                            <td className="px-3 text-right font-mono text-xs whitespace-nowrap tabular-nums">
                                                {has_night ? (
                                                    <div className="inline-flex items-center justify-end gap-1.5">
                                                        <Badge variant="amber" className="font-mono tabular-nums">
                                                            {FormatTools.format_bytes(device.night_upload_bytes)}
                                                        </Badge>
                                                        <span className="text-[11px] text-amber-700 dark:text-amber-400">
                                                            {night_pct.toFixed(0)}%
                                                        </span>
                                                    </div>
                                                ) : (
                                                    <span className="text-muted-foreground">0 B</span>
                                                )}
                                            </td>

                                            <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                                                {FormatTools.format_bytes(device.download_bytes)}
                                            </td>

                                            <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                {FormatTools.format_number(device.req_count)}
                                            </td>

                                            <td className="px-3 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                {FormatTools.format_number(device.unique_domain_count)}
                                            </td>

                                            <td className="px-3 text-right font-mono text-xs whitespace-nowrap tabular-nums">
                                                {device.active_conn_count > 0 ? (
                                                    <span className="inline-flex items-center justify-end gap-1 text-emerald-600 dark:text-emerald-400">
                                                        <span className="size-1.5 rounded-full bg-emerald-500" />
                                                        {device.active_conn_count}
                                                    </span>
                                                ) : (
                                                    <span className="text-muted-foreground">0</span>
                                                )}
                                            </td>

                                            <td className="px-3 py-1.5 whitespace-nowrap">
                                                <div className="font-mono text-[11px] text-foreground tabular-nums">
                                                    {FormatTools.format_time(device.last_seen_at)}
                                                </div>
                                                <div className="text-[11px] text-muted-foreground">
                                                    {FormatTools.format_relative(device.last_seen_at)}
                                                </div>
                                            </td>

                                            <td className="pr-3.5 pl-2 text-right whitespace-nowrap">
                                                <div className="inline-flex items-center justify-end gap-0.5">
                                                    <HoverTooltip content="设置设备备注名">
                                                        <Button
                                                            type="button"
                                                            variant="ghost"
                                                            size="icon-sm"
                                                            aria-label={`编辑 ${device.source_ip} 备注名`}
                                                            onClick={() => {
                                                                open_alias_editor(device);
                                                            }}
                                                            className="text-muted-foreground hover:text-foreground"
                                                        >
                                                            <PencilLine className="size-3.5" />
                                                        </Button>
                                                    </HoverTooltip>

                                                    <HoverTooltip content="24 小时上传分布与 Top 域名">
                                                        <Button
                                                            type="button"
                                                            variant="ghost"
                                                            size="icon-sm"
                                                            aria-label={`查看 ${device.source_ip} 详情`}
                                                            onClick={() => {
                                                                on_open_device(device.source_ip);
                                                            }}
                                                            className="text-muted-foreground hover:text-foreground"
                                                        >
                                                            <Eye className="size-3.5" />
                                                        </Button>
                                                    </HoverTooltip>
                                                </div>
                                            </td>
                                        </tr>
                                    );
                                })}
                            </tbody>
                        </table>
                    </div>
                )}
            </section>

            <Dialog
                open={editing_device !== null}
                onOpenChange={(next_open) => {
                    if (!next_open && !saving_alias) {
                        set_editing_device(null);
                    }
                }}
            >
                <DialogContent className="max-w-[400px]">
                    <DialogHeader>
                        <DialogTitle>设置内网设备备注</DialogTitle>
                        <DialogDescription>
                            为 <code className="font-mono text-foreground">{editing_device?.source_ip}</code> 指定易于识别的终端名称
                        </DialogDescription>
                    </DialogHeader>
                    <form onSubmit={handle_save_alias} className="space-y-3.5">
                        <div className="space-y-1.5">
                            <Label htmlFor="device-alias-name">设备备注名称</Label>
                            <Input
                                id="device-alias-name"
                                autoFocus
                                maxLength={48}
                                placeholder="如：主力 PC、群晖 NAS、MacBook"
                                value={alias_input}
                                disabled={saving_alias}
                                onChange={(event) => {
                                    set_alias_input(event.target.value);
                                }}
                                on_clear={() => {
                                    set_alias_input('');
                                }}
                            />
                        </div>
                        <div className="space-y-1.5">
                            <Label htmlFor="device-alias-note">附加说明（可选）</Label>
                            <Input
                                id="device-alias-note"
                                maxLength={120}
                                placeholder="如：书房有线网卡 / 24 小时开机"
                                value={note_input}
                                disabled={saving_alias}
                                onChange={(event) => {
                                    set_note_input(event.target.value);
                                }}
                                on_clear={() => {
                                    set_note_input('');
                                }}
                            />
                        </div>
                        <DialogFooter>
                            <Button
                                type="button"
                                variant="outline"
                                size="sm"
                                disabled={saving_alias}
                                onClick={() => {
                                    set_editing_device(null);
                                }}
                            >
                                取消
                            </Button>
                            <Button type="submit" size="sm" disabled={saving_alias}>
                                {saving_alias ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
                                保存
                            </Button>
                        </DialogFooter>
                    </form>
                </DialogContent>
            </Dialog>
        </main>
    );
}
