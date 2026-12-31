import { useCallback, useEffect, useRef, useState, type FormEvent } from 'react';
import {
    ArrowDownWideNarrow,
    ArrowUpNarrowWide,
    ChevronLeft,
    ChevronRight,
    Eye,
    Globe,
    Loader2,
    RefreshCw,
    Search,
    ShieldCheck,
    Unplug,
} from 'lucide-react';
import { toast } from 'sonner';
import { Badge } from '@/components/ui/badge';
import { CountryFlag, format_geo_tooltip } from '@/components/country-flag';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { HoverTooltip, OverflowTooltip } from '@/components/ui/tooltip';
import ApiClient from '@/lib/api';
import FormatTools from '@/lib/format';
import StyleUtils from '@/lib/utils';
import type {
    DeviceOption,
    DomainListData,
    DomainListItem,
    DomainRange,
    DomainSortBy,
    DomainTrustFilter,
    SortOrder,
} from '@/lib/types';

const { cn } = StyleUtils;

const RANGE_OPTIONS: Array<{ key: DomainRange; label: string }> = [
    { key: '1h', label: '1h' },
    { key: '24h', label: '24h' },
    { key: '7d', label: '7d' },
    { key: '30d', label: '30d' },
    { key: 'all', label: '全部' },
];

const TRUST_TABS: Array<{ key: DomainTrustFilter; label: string }> = [
    { key: 'all', label: '全部' },
    { key: 'new', label: '新出现' },
    { key: 'unknown', label: '未确认' },
    { key: 'suspicious', label: '可疑' },
    { key: 'trusted', label: '可信' },
];

const SORT_OPTIONS: Array<{ key: DomainSortBy; label: string }> = [
    { key: 'first_seen', label: '按最新域名' },
    { key: 'upload', label: '按上传量' },
    { key: 'download', label: '按下载量' },
    { key: 'upload_ratio', label: '按上/下行比' },
    { key: 'req_count', label: '按请求数' },
];

interface DomainsPageProps {
    mutation_tick: number;
    on_open_domain: (host: string) => void;
    on_mutated: () => void;
}

/**
 * 域名安全审计核心工作台：默认按上传量降序排列，支持多维过滤、`/` 快捷键检索、行内一键标可信/断连与点击下钻详情抽屉。
 * @param props 全局变更信号、打开域名抽屉回调与变更通知。
 * @returns 域名审计页面组件。
 */
export function DomainsPage({ mutation_tick, on_open_domain, on_mutated }: DomainsPageProps) {
    const [range, set_range] = useState<DomainRange>('24h');
    const [trust_filter, set_trust_filter] = useState<DomainTrustFilter>('all');
    const [source_ip, set_source_ip] = useState('__all__');
    const [provider, set_provider] = useState('__all__');
    const [sort_by, set_sort_by] = useState<DomainSortBy>('first_seen');
    const [order, set_order] = useState<SortOrder>('desc');
    const [page, set_page] = useState(1);
    const [page_size, set_page_size] = useState<20 | 50>(20);

    const [search_input, set_search_input] = useState('');
    const [applied_search, set_applied_search] = useState('');

    const initial_cache_key = ApiClient.domains_cache_key({
        range: '24h',
        trust: 'all',
        only_new: false,
        sort_by: 'first_seen',
        order: 'desc',
        page: 1,
        page_size: 20,
    });
    const initial_cached = ApiClient.peek_cache<DomainListData>(initial_cache_key);

    const [items, set_items] = useState<DomainListItem[]>(() => {
        return initial_cached?.items || [];
    });
    const [total, set_total] = useState<number>(() => {
        return initial_cached?.total || 0;
    });
    const [device_options, set_device_options] = useState<DeviceOption[]>(() => {
        return initial_cached?.device_options || [];
    });
    const [provider_options, set_provider_options] = useState<string[]>(() => {
        return initial_cached?.provider_options || [];
    });
    const [loading, set_loading] = useState<boolean>(() => {
        return initial_cached === null;
    });
    const [error_msg, set_error_msg] = useState('');
    const [reload_nonce, set_reload_nonce] = useState(0);
    const [acting_host, set_acting_host] = useState<string | null>(null);

    const search_input_ref = useRef<HTMLInputElement>(null);

    const load_domains = useCallback(
        async (signal?: AbortSignal) => {
            const only_new = trust_filter === 'new';
            const trust_param = trust_filter === 'new' ? 'all' : trust_filter;
            const query_params = {
                range,
                search: applied_search || undefined,
                source_ip: source_ip === '__all__' ? undefined : source_ip,
                provider: provider === '__all__' ? undefined : provider,
                trust: trust_param,
                only_new,
                sort_by,
                order,
                page,
                page_size,
            };
            const cached = ApiClient.peek_cache<DomainListData>(ApiClient.domains_cache_key(query_params));
            if (cached) {
                set_items(cached.items);
                set_total(cached.total);
                set_device_options(cached.device_options);
                set_provider_options(cached.provider_options);
            } else {
                set_loading(true);
            }
            set_error_msg('');

            const result = await ApiClient.list_domains(query_params, signal);
            if (signal?.aborted) {
                return;
            }
            set_loading(false);
            if (result.code !== 0 || !result.data) {
                set_error_msg(result.msg);
                return;
            }
            set_items(result.data.items);
            set_total(result.data.total);
            set_device_options(result.data.device_options);
            set_provider_options(result.data.provider_options);
        },
        [applied_search, order, page, page_size, provider, range, sort_by, source_ip, trust_filter],
    );

    useEffect(() => {
        const controller = new AbortController();
        void load_domains(controller.signal);
        return () => {
            controller.abort();
        };
    }, [load_domains, mutation_tick, reload_nonce]);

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

    useEffect(() => {
        const trimmed = search_input.trim();
        if (trimmed === applied_search) {
            return;
        }
        if (trimmed === '') {
            set_applied_search('');
            set_page(1);
            return;
        }
        const timer = window.setTimeout(() => {
            set_applied_search(trimmed);
            set_page(1);
        }, 220);
        return () => {
            window.clearTimeout(timer);
        };
    }, [applied_search, search_input]);

    /**
     * 提交域名关键字立即检索。
     * @param event 表单提交事件。
     */
    const handle_search_submit = (event: FormEvent<HTMLFormElement>) => {
        event.preventDefault();
        const trimmed = search_input.trim();
        if (trimmed !== applied_search) {
            set_applied_search(trimmed);
            set_page(1);
        }
    };

    /**
     * 清空搜索框并立即重置搜索结果。
     */
    const handle_clear_search = () => {
        set_search_input('');
        if (applied_search !== '') {
            set_applied_search('');
            set_page(1);
        }
    };

    /**
     * 重置所有筛选条件。
     */
    const handle_reset_filters = () => {
        set_trust_filter('all');
        set_source_ip('__all__');
        set_provider('__all__');
        set_search_input('');
        set_applied_search('');
        set_sort_by('first_seen');
        set_order('desc');
        set_page(1);
    };

    /**
     * 点击表头列快速切换排序字段与方向。
     * @param field 排序字段。
     */
    const handle_column_sort = (field: DomainSortBy) => {
        if (sort_by === field) {
            set_order((prev) => {
                return prev === 'desc' ? 'asc' : 'desc';
            });
        } else {
            set_sort_by(field);
            set_order('desc');
        }
        set_page(1);
    };

    /**
     * 行内一键切换域名可信状态。
     * @param item 域名行数据。
     */
    const handle_quick_trust = async (item: DomainListItem) => {
        if (acting_host) {
            return;
        }
        const next_trust = item.trust_status === 'trusted' ? 'unknown' : 'trusted';
        set_acting_host(item.host);
        const result = await ApiClient.update_domain_profile(item.host, { trust_status: next_trust });
        set_acting_host(null);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        toast.success(next_trust === 'trusted' ? `已将 ${item.host} 标记为可信` : `已取消 ${item.host} 的可信标记`);
        on_mutated();
    };

    /**
     * 行内一键断开该域名下的活跃连接。
     * @param host 目标域名。
     */
    const handle_quick_disconnect = async (host: string) => {
        if (acting_host) {
            return;
        }
        set_acting_host(host);
        const result = await ApiClient.disconnect_host(host);
        set_acting_host(null);
        if (result.code !== 0 || !result.data) {
            toast.error(result.msg);
            return;
        }
        toast.success(
            result.data.disconnected > 0
                ? `已断开 ${host} 的 ${result.data.disconnected} 条活跃连接`
                : `${host} 当前没有活跃连接`,
        );
        on_mutated();
    };

    const total_pages = Math.max(1, Math.ceil(total / page_size));
    const has_active_filter =
        trust_filter !== 'all' || source_ip !== '__all__' || provider !== '__all__' || applied_search !== '';

    return (
        <main className="mx-auto flex min-h-0 w-full max-w-[1200px] flex-1 flex-col px-3 py-4 sm:px-6 sm:py-5">
            <div className="mb-3 flex shrink-0 flex-col gap-2.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                        <div role="tablist" aria-label="时间范围" className="inline-flex items-center gap-0.5 rounded-lg bg-muted p-0.5">
                            {RANGE_OPTIONS.map((opt) => {
                                const active = range === opt.key;
                                return (
                                    <button
                                        key={opt.key}
                                        type="button"
                                        role="tab"
                                        aria-selected={active}
                                        onClick={() => {
                                            set_range(opt.key);
                                            set_page(1);
                                        }}
                                        className={cn(
                                            'h-7 rounded-md px-2.5 text-xs font-medium whitespace-nowrap transition-colors',
                                            active ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                                        )}
                                    >
                                        {opt.label}
                                    </button>
                                );
                            })}
                        </div>

                        <div role="tablist" aria-label="信任状态" className="inline-flex max-w-full items-center gap-0.5 overflow-x-auto rounded-lg bg-muted p-0.5">
                            {TRUST_TABS.map((tab) => {
                                const active = trust_filter === tab.key;
                                return (
                                    <button
                                        key={tab.key}
                                        type="button"
                                        role="tab"
                                        aria-selected={active}
                                        onClick={() => {
                                            set_trust_filter(tab.key);
                                            set_page(1);
                                        }}
                                        className={cn(
                                            'h-7 shrink-0 rounded-md px-2.5 text-xs font-medium whitespace-nowrap transition-colors',
                                            active ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                                        )}
                                    >
                                        {tab.label}
                                    </button>
                                );
                            })}
                        </div>
                    </div>

                    <div className="flex items-center gap-1.5">
                        <Select
                            value={sort_by}
                            onValueChange={(val) => {
                                set_sort_by(val as DomainSortBy);
                                set_page(1);
                            }}
                        >
                            <SelectTrigger aria-label="排序字段" className="w-[122px]">
                                <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                                {SORT_OPTIONS.map((opt) => {
                                    return (
                                        <SelectItem key={opt.key} value={opt.key}>
                                            {opt.label}
                                        </SelectItem>
                                    );
                                })}
                            </SelectContent>
                        </Select>

                        <HoverTooltip content={order === 'desc' ? '降序排列' : '升序排列'}>
                            <Button
                                type="button"
                                variant="outline"
                                size="icon"
                                aria-label={order === 'desc' ? '当前降序，点击切为升序' : '当前升序，点击切为降序'}
                                onClick={() => {
                                    set_order((prev) => {
                                        return prev === 'desc' ? 'asc' : 'desc';
                                    });
                                    set_page(1);
                                }}
                            >
                                {order === 'desc' ? <ArrowDownWideNarrow className="size-3.5" /> : <ArrowUpNarrowWide className="size-3.5" />}
                            </Button>
                        </HoverTooltip>

                        <HoverTooltip content="刷新列表">
                            <Button
                                type="button"
                                variant="outline"
                                size="icon"
                                aria-label="刷新列表"
                                disabled={loading}
                                onClick={() => {
                                    set_reload_nonce((val) => {
                                        return val + 1;
                                    });
                                }}
                            >
                                <RefreshCw className={cn('size-3.5', loading && 'animate-spin')} />
                            </Button>
                        </HoverTooltip>
                    </div>
                </div>

                <div className="flex flex-wrap items-center gap-2">
                    <Select
                        value={source_ip}
                        onValueChange={(val) => {
                            set_source_ip(val);
                            set_page(1);
                        }}
                    >
                        <SelectTrigger aria-label="按设备筛选" className="w-[176px]">
                            <SelectValue placeholder="全部内网设备" />
                        </SelectTrigger>
                        <SelectContent>
                            <SelectItem value="__all__">全部内网设备</SelectItem>
                            {device_options.map((dev) => {
                                return (
                                    <SelectItem key={dev.source_ip} value={dev.source_ip}>
                                        {dev.alias ? `${dev.alias} (${dev.source_ip})` : dev.source_ip}
                                    </SelectItem>
                                );
                            })}
                        </SelectContent>
                    </Select>

                    <Select
                        value={provider}
                        onValueChange={(val) => {
                            set_provider(val);
                            set_page(1);
                        }}
                    >
                        <SelectTrigger aria-label="按订阅筛选" className="w-[144px]">
                            <SelectValue placeholder="全部订阅" />
                        </SelectTrigger>
                        <SelectContent>
                            <SelectItem value="__all__">全部订阅归属</SelectItem>
                            {provider_options.map((prov) => {
                                return (
                                    <SelectItem key={prov} value={prov}>
                                        {FormatTools.provider_label(prov)}
                                    </SelectItem>
                                );
                            })}
                        </SelectContent>
                    </Select>

                    <form
                        onSubmit={handle_search_submit}
                        className="flex min-w-[220px] flex-1 items-center rounded-md border border-input bg-background shadow-xs focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/20 sm:max-w-[340px]"
                    >
                        <Search className="ml-2.5 size-3.5 shrink-0 text-muted-foreground" />
                        <Input
                            ref={search_input_ref}
                            aria-label="搜索域名、IP、归属地或备注"
                            placeholder="搜索域名、目标 IP、归属地或备注（/）"
                            value={search_input}
                            maxLength={200}
                            onChange={(event) => {
                                const next_val = event.target.value;
                                set_search_input(next_val);
                                if (next_val.trim() === '' && applied_search !== '') {
                                    set_applied_search('');
                                    set_page(1);
                                }
                            }}
                            on_clear={handle_clear_search}
                            wrapper_class_name="flex-1"
                            className="h-8 border-0 bg-transparent px-2 text-base shadow-none focus-visible:ring-0 sm:text-xs"
                        />
                    </form>

                    {has_active_filter && (
                        <Button type="button" variant="ghost" size="xs" onClick={handle_reset_filters} className="text-muted-foreground">
                            重置筛选
                        </Button>
                    )}
                </div>
            </div>

            <section aria-label="域名审计表格" className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-border bg-card">
                {loading && items.length === 0 ? (
                    <div className="divide-y divide-border/70">
                        {Array.from({ length: 10 }).map((_, index) => {
                            return (
                                <div key={index} className="flex h-12 items-center gap-4 px-4">
                                    <div className="h-3.5 w-60 animate-pulse rounded bg-muted" />
                                    <div className="ml-auto h-3.5 w-20 animate-pulse rounded bg-muted" />
                                    <div className="h-3.5 w-20 animate-pulse rounded bg-muted" />
                                    <div className="hidden h-3.5 w-28 animate-pulse rounded bg-muted md:block" />
                                </div>
                            );
                        })}
                    </div>
                ) : error_msg ? (
                    <div className="flex flex-1 flex-col items-center justify-center px-6 py-16 text-center">
                        <p className="text-sm font-medium text-foreground">加载域名列表失败</p>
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
                ) : items.length === 0 ? (
                    <div className="flex flex-1 flex-col items-center justify-center px-6 py-16 text-center">
                        <div className="mb-3 flex size-10 items-center justify-center rounded-lg border border-border bg-muted/50 text-muted-foreground">
                            <Globe className="size-4" />
                        </div>
                        <p className="text-sm font-medium text-foreground">{has_active_filter ? '未找到匹配的域名记录' : '当前时间范围内暂无域名流量'}</p>
                        <p className="mt-1 text-xs text-muted-foreground">
                            {has_active_filter ? '尝试放宽时间范围或清除检索筛选条件' : 'Mihomo 产生客户端连接后将自动汇总至此'}
                        </p>
                        {has_active_filter && (
                            <Button type="button" variant="outline" size="sm" onClick={handle_reset_filters} className="mt-4">
                                重置筛选
                            </Button>
                        )}
                    </div>
                ) : (
                    <>
                        <div className="min-h-0 flex-1 overflow-auto">
                            <table className="w-full min-w-[980px] table-fixed border-collapse text-left">
                                <thead>
                                    <tr className="h-10 text-xs font-medium text-muted-foreground">
                                        <th className="sticky top-0 z-10 bg-muted px-3.5 font-medium shadow-[inset_0_-1px_0_var(--border)]">
                                            域名 / 状态
                                        </th>
                                        <th className="sticky top-0 z-10 w-[160px] bg-muted px-2.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            目标 IP / 归属地
                                        </th>
                                        <th className="sticky top-0 z-10 w-[90px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            <button
                                                type="button"
                                                onClick={() => {
                                                    handle_column_sort('upload');
                                                }}
                                                className={cn('hover:text-foreground', sort_by === 'upload' && 'font-semibold text-foreground')}
                                            >
                                                上传 {sort_by === 'upload' ? (order === 'desc' ? '↓' : '↑') : ''}
                                            </button>
                                        </th>
                                        <th className="sticky top-0 z-10 w-[90px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            <button
                                                type="button"
                                                onClick={() => {
                                                    handle_column_sort('download');
                                                }}
                                                className={cn('hover:text-foreground', sort_by === 'download' && 'font-semibold text-foreground')}
                                            >
                                                下载 {sort_by === 'download' ? (order === 'desc' ? '↓' : '↑') : ''}
                                            </button>
                                        </th>
                                        <th className="sticky top-0 z-10 w-[86px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            <button
                                                type="button"
                                                onClick={() => {
                                                    handle_column_sort('upload_ratio');
                                                }}
                                                className={cn('hover:text-foreground', sort_by === 'upload_ratio' && 'font-semibold text-foreground')}
                                            >
                                                上/下行比 {sort_by === 'upload_ratio' ? (order === 'desc' ? '↓' : '↑') : ''}
                                            </button>
                                        </th>
                                        <th className="sticky top-0 z-10 w-[76px] bg-muted px-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            <button
                                                type="button"
                                                onClick={() => {
                                                    handle_column_sort('req_count');
                                                }}
                                                className={cn('hover:text-foreground', sort_by === 'req_count' && 'font-semibold text-foreground')}
                                            >
                                                请求数 {sort_by === 'req_count' ? (order === 'desc' ? '↓' : '↑') : ''}
                                            </button>
                                        </th>
                                        <th className="sticky top-0 z-10 w-[140px] bg-muted px-2.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            主要设备 / 订阅
                                        </th>
                                        <th className="sticky top-0 z-10 w-[124px] bg-muted px-2.5 font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            <button
                                                type="button"
                                                onClick={() => {
                                                    handle_column_sort('first_seen');
                                                }}
                                                className={cn('hover:text-foreground', sort_by === 'first_seen' && 'font-semibold text-foreground')}
                                            >
                                                首次出现 {sort_by === 'first_seen' ? (order === 'desc' ? '↓' : '↑') : ''}
                                            </button>
                                        </th>
                                        <th className="sticky top-0 z-10 w-[100px] bg-muted pr-3.5 pl-2 text-right font-medium whitespace-nowrap shadow-[inset_0_-1px_0_var(--border)]">
                                            操作
                                        </th>
                                    </tr>
                                </thead>
                                <tbody className="divide-y divide-border/70">
                                    {items.map((item) => {
                                        const is_busy = acting_host === item.host;
                                        const high_ratio = item.upload_ratio >= 2 && item.upload_bytes > 1048576;
                                        const has_dev_alias = Boolean(item.primary_device_alias.trim());
                                        const dev_display = has_dev_alias
                                            ? item.primary_device_alias
                                            : item.primary_source_ip || '—';
                                        const dev_tip =
                                            has_dev_alias && item.primary_source_ip
                                                ? `${item.primary_device_alias} (${item.primary_source_ip})`
                                                : dev_display;

                                        return (
                                            <tr key={item.host} className="group h-[52px] transition-colors hover:bg-muted/30">
                                                <td className="px-3.5 py-2 align-middle">
                                                    <div className="flex min-w-0 items-center gap-1.5">
                                                        <button
                                                            type="button"
                                                            onClick={() => {
                                                                on_open_domain(item.host);
                                                            }}
                                                            className="min-w-0 text-left font-mono text-[13px] font-medium text-foreground underline-offset-4 hover:underline"
                                                        >
                                                            <OverflowTooltip text={item.host} className="selectable" />
                                                        </button>
                                                        {item.is_new && <Badge variant="amber" className="shrink-0">新域名</Badge>}
                                                        {item.trust_status === 'suspicious' && <Badge variant="destructive" className="shrink-0">可疑</Badge>}
                                                        {item.trust_status === 'trusted' && <Badge variant="emerald" className="shrink-0">可信</Badge>}
                                                        {item.active_conn_count > 0 && (
                                                            <HoverTooltip content={`当前 ${item.active_conn_count} 条活跃连接`}>
                                                                <span className="inline-flex shrink-0 items-center gap-1 font-mono text-[11px] text-emerald-600 tabular-nums dark:text-emerald-400">
                                                                    <span className="size-1.5 rounded-full bg-emerald-500" />
                                                                    {item.active_conn_count}
                                                                </span>
                                                            </HoverTooltip>
                                                        )}
                                                    </div>
                                                    {item.note && (
                                                        <OverflowTooltip
                                                            text={item.note}
                                                            className="mt-0.5 text-[11px] text-muted-foreground"
                                                        />
                                                    )}
                                                </td>

                                                <td className="px-2.5 py-1.5 align-middle">
                                                    {item.geo || item.last_dst_ip ? (
                                                        <>
                                                            <div className="flex min-w-0 items-center gap-1.5">
                                                                <CountryFlag
                                                                    code={item.geo?.country_code}
                                                                    title={format_geo_tooltip(item.geo, item.last_dst_ip)}
                                                                />
                                                                <OverflowTooltip
                                                                    text={item.geo?.label || '未知地区'}
                                                                    tooltip_text={format_geo_tooltip(item.geo, item.last_dst_ip)}
                                                                    always={Boolean(item.geo?.detail)}
                                                                    className="text-xs font-medium text-foreground"
                                                                />
                                                            </div>
                                                            <OverflowTooltip
                                                                text={item.last_dst_ip || '—'}
                                                                className="selectable mt-0.5 font-mono text-[11px] text-muted-foreground tabular-nums"
                                                            />
                                                        </>
                                                    ) : (
                                                        <span className="font-mono text-xs text-muted-foreground">—</span>
                                                    )}
                                                </td>

                                                <td className="px-2.5 text-right font-mono text-xs font-semibold whitespace-nowrap text-foreground tabular-nums">
                                                    {FormatTools.format_bytes(item.upload_bytes)}
                                                </td>

                                                <td className="px-2.5 text-right font-mono text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                                                    {FormatTools.format_bytes(item.download_bytes)}
                                                </td>

                                                <td
                                                    className={cn(
                                                        'px-2.5 text-right font-mono text-xs whitespace-nowrap tabular-nums',
                                                        high_ratio ? 'font-semibold text-destructive' : 'text-muted-foreground',
                                                    )}
                                                >
                                                    {FormatTools.format_ratio(item.upload_ratio, item.upload_bytes, item.download_bytes)}
                                                </td>

                                                <td className="px-2.5 text-right font-mono text-xs whitespace-nowrap text-foreground tabular-nums">
                                                    {FormatTools.format_number(item.req_count)}
                                                </td>

                                                <td className="px-3 py-1.5 text-xs whitespace-nowrap">
                                                    <div className="flex h-4 items-center gap-1 leading-4">
                                                        <OverflowTooltip
                                                            text={dev_display}
                                                            tooltip_text={dev_tip}
                                                            always={has_dev_alias && Boolean(item.primary_source_ip)}
                                                            className={cn(
                                                                'max-w-[120px]',
                                                                has_dev_alias
                                                                    ? 'font-medium text-foreground'
                                                                    : 'font-mono text-muted-foreground tabular-nums',
                                                            )}
                                                        />
                                                        {item.device_count > 1 && (
                                                            <span className="shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">
                                                                +{item.device_count - 1}
                                                            </span>
                                                        )}
                                                    </div>
                                                    <div className="mt-0.5 h-4 text-[11px] leading-4 text-muted-foreground">
                                                        {FormatTools.provider_label(item.primary_provider)}
                                                    </div>
                                                </td>

                                                <td className="px-3 py-1.5 whitespace-nowrap">
                                                    <div className="font-mono text-[11px] text-foreground tabular-nums">
                                                        {FormatTools.format_time(item.first_seen_at)}
                                                    </div>
                                                    <div className="text-[11px] text-muted-foreground">
                                                        活跃于 {FormatTools.format_relative(item.last_seen_at)}
                                                    </div>
                                                </td>

                                                <td className="pr-3.5 pl-2 text-right whitespace-nowrap">
                                                    <div className="inline-flex items-center justify-end gap-0.5">
                                                        <HoverTooltip
                                                            content={item.trust_status === 'trusted' ? '已可信（点击取消）' : '快捷标记可信'}
                                                        >
                                                            <Button
                                                                type="button"
                                                                variant="ghost"
                                                                size="icon-sm"
                                                                disabled={is_busy}
                                                                aria-label={item.trust_status === 'trusted' ? '取消可信' : '标记可信'}
                                                                onClick={() => {
                                                                    void handle_quick_trust(item);
                                                                }}
                                                                className={cn(
                                                                    'text-muted-foreground hover:text-foreground',
                                                                    item.trust_status === 'trusted' && 'text-emerald-600 dark:text-emerald-400',
                                                                )}
                                                            >
                                                                {is_busy ? <Loader2 className="size-3.5 animate-spin" /> : <ShieldCheck className="size-3.5" />}
                                                            </Button>
                                                        </HoverTooltip>

                                                        <HoverTooltip content="断开该域名活跃连接">
                                                            <Button
                                                                type="button"
                                                                variant="ghost"
                                                                size="icon-sm"
                                                                disabled={is_busy}
                                                                aria-label="断开该域名活跃连接"
                                                                onClick={() => {
                                                                    void handle_quick_disconnect(item.host);
                                                                }}
                                                                className={cn(
                                                                    'text-muted-foreground hover:text-destructive',
                                                                    item.active_conn_count > 0 && 'text-destructive/80',
                                                                )}
                                                            >
                                                                <Unplug className="size-3.5" />
                                                            </Button>
                                                        </HoverTooltip>

                                                        <HoverTooltip content="查看详情与连接取证">
                                                            <Button
                                                                type="button"
                                                                variant="ghost"
                                                                size="icon-sm"
                                                                aria-label="查看审计详情"
                                                                onClick={() => {
                                                                    on_open_domain(item.host);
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

                        <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-border bg-muted/20 px-3.5 py-2.5 text-xs text-muted-foreground">
                            <div className="flex items-center gap-2">
                                <span>
                                    共 <strong className="font-mono text-foreground tabular-nums">{FormatTools.format_number(total)}</strong> 个域名
                                </span>
                                <span>·</span>
                                <span className="font-mono tabular-nums">
                                    第 {page} / {total_pages} 页
                                </span>
                            </div>

                            <div className="flex items-center gap-2">
                                <Select
                                    value={String(page_size)}
                                    onValueChange={(val) => {
                                        set_page_size(val === '50' ? 50 : 20);
                                        set_page(1);
                                    }}
                                >
                                    <SelectTrigger aria-label="每页行数" className="h-7 w-[88px]">
                                        <SelectValue />
                                    </SelectTrigger>
                                    <SelectContent>
                                        <SelectItem value="20">20 条/页</SelectItem>
                                        <SelectItem value="50">50 条/页</SelectItem>
                                    </SelectContent>
                                </Select>

                                <div className="inline-flex items-center gap-1">
                                    <Button
                                        type="button"
                                        variant="outline"
                                        size="xs"
                                        disabled={page <= 1 || loading}
                                        onClick={() => {
                                            set_page((prev) => {
                                                return Math.max(1, prev - 1);
                                            });
                                        }}
                                    >
                                        <ChevronLeft className="size-3.5" />
                                        上一页
                                    </Button>
                                    <Button
                                        type="button"
                                        variant="outline"
                                        size="xs"
                                        disabled={page >= total_pages || loading}
                                        onClick={() => {
                                            set_page((prev) => {
                                                return Math.min(total_pages, prev + 1);
                                            });
                                        }}
                                    >
                                        下一页
                                        <ChevronRight className="size-3.5" />
                                    </Button>
                                </div>
                            </div>
                        </div>
                    </>
                )}
            </section>
        </main>
    );
}
