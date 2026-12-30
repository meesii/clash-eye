import { memo } from 'react';
import { Bell, LogOut, Moon, Settings, Sun } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import StyleUtils from '@/lib/utils';
import type { WorkspaceTab } from '@/lib/types';

const { cn } = StyleUtils;

const WORKSPACE_TABS: Array<{ key: WorkspaceTab; label: string }> = [
    { key: 'overview', label: '概览' },
    { key: 'domains', label: '域名' },
    { key: 'devices', label: '设备' },
    { key: 'providers', label: '订阅' },
    { key: 'live', label: '实时连接' },
];

/**
 * 渲染 clash-eye 极简几何眼睛雷达黑白品牌标识。
 * @param props 尺寸样式类名。
 * @returns SVG 标识元素。
 */
export function EyeBrandMark({ className }: { className?: string }) {
    return (
        <svg
            xmlns="http://www.w3.org/2000/svg"
            viewBox="0 0 32 32"
            fill="none"
            role="img"
            aria-label="clash-eye"
            className={cn('shrink-0', className)}
        >
            <rect width="32" height="32" rx="8" className="fill-primary" />
            <path
                d="M5.5 16C7.9 11.1 11.6 8.7 16 8.7C20.4 8.7 24.1 11.1 26.5 16C24.1 20.9 20.4 23.3 16 23.3C11.6 23.3 7.9 20.9 5.5 16Z"
                className="stroke-primary-foreground"
                strokeWidth="2"
                strokeLinejoin="round"
            />
            <circle cx="16" cy="16" r="3.5" className="fill-primary-foreground" />
        </svg>
    );
}

interface AppHeaderProps {
    active_tab: WorkspaceTab;
    on_select_tab: (tab: WorkspaceTab) => void;
    conn_ws_online: boolean;
    log_ws_online: boolean;
    open_alert_count: number;
    dark: boolean;
    on_toggle_theme: () => void;
    on_open_alerts: () => void;
    on_open_settings: () => void;
    on_logout: () => void;
}

/**
 * 固定 56px 顶部导航栏：承载品牌标识、五大工作台模块切换、双 WS 状态指示、告警角标、设置、主题切换与退出。
 * @param props 导航栏状态与操作回调。
 * @returns 顶部导航栏组件。
 */
export const AppHeader = memo(function AppHeader({
    active_tab,
    on_select_tab,
    conn_ws_online,
    log_ws_online,
    open_alert_count,
    dark,
    on_toggle_theme,
    on_open_alerts,
    on_open_settings,
    on_logout,
}: AppHeaderProps) {
    const both_online = conn_ws_online && log_ws_online;
    const partial_online = !both_online && (conn_ws_online || log_ws_online);

    const status_dot_class = both_online
        ? 'bg-emerald-500'
        : partial_online
          ? 'bg-amber-500'
          : 'bg-destructive';

    const status_text = both_online ? '采集在线' : partial_online ? '部分重连' : '采集离线';

    return (
        <header className="sticky top-0 z-30 h-14 shrink-0 border-b border-border bg-background/85 backdrop-blur-sm">
            <div className="mx-auto flex h-full max-w-[1200px] items-center justify-between gap-2 px-3 sm:gap-3 sm:px-6">
                <div className="flex min-w-0 items-center gap-2.5 sm:gap-3.5">
                    <div className="flex shrink-0 items-center gap-2">
                        <EyeBrandMark className="size-7" />
                        <span className="hidden text-sm font-semibold tracking-tight sm:inline">clash-eye</span>
                    </div>

                    <nav aria-label="审计工作台导航" className="inline-flex max-w-full items-center gap-0.5 overflow-x-auto rounded-lg bg-muted p-0.5">
                        {WORKSPACE_TABS.map((tab) => {
                            const is_active = active_tab === tab.key;
                            return (
                                <button
                                    key={tab.key}
                                    type="button"
                                    aria-current={is_active ? 'page' : undefined}
                                    onClick={() => {
                                        on_select_tab(tab.key);
                                    }}
                                    className={cn(
                                        'h-7 shrink-0 rounded-md px-2.5 text-xs font-medium whitespace-nowrap transition-colors',
                                        is_active ? 'bg-background text-foreground shadow-xs' : 'text-muted-foreground hover:text-foreground',
                                    )}
                                >
                                    {tab.label}
                                </button>
                            );
                        })}
                    </nav>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                    <Tooltip>
                        <TooltipTrigger asChild>
                            <div
                                role="status"
                                aria-label={`Mihomo 采集状态：${status_text}`}
                                className="mr-1 inline-flex h-7 items-center gap-1.5 rounded-md border border-border/80 bg-muted/40 px-2 text-xs"
                            >
                                <span className={cn('size-2 shrink-0 rounded-full', status_dot_class)} />
                                <span className="hidden text-[11px] font-medium text-muted-foreground md:inline">{status_text}</span>
                            </div>
                        </TooltipTrigger>
                        <TooltipContent>
                            <div className="space-y-0.5 font-mono text-[11px]">
                                <div>/connections: {conn_ws_online ? '在线' : '离线'}</div>
                                <div>/logs: {log_ws_online ? '在线' : '离线'}</div>
                            </div>
                        </TooltipContent>
                    </Tooltip>

                    <Tooltip>
                        <TooltipTrigger asChild>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                aria-label={open_alert_count > 0 ? `查看告警（${open_alert_count} 条待处理）` : '查看告警'}
                                onClick={on_open_alerts}
                                className="relative text-muted-foreground hover:text-foreground"
                            >
                                <Bell className="size-4" />
                                {open_alert_count > 0 && (
                                    <span className="absolute -top-0.5 -right-0.5 inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-destructive px-1 font-mono text-[10px] leading-none font-semibold text-destructive-foreground tabular-nums">
                                        {open_alert_count > 99 ? '99+' : open_alert_count}
                                    </span>
                                )}
                            </Button>
                        </TooltipTrigger>
                        <TooltipContent>{open_alert_count > 0 ? `新域名告警（${open_alert_count} 条待处理）` : '告警中心'}</TooltipContent>
                    </Tooltip>

                    <Tooltip>
                        <TooltipTrigger asChild>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                aria-label="系统设置"
                                onClick={on_open_settings}
                                className="text-muted-foreground hover:text-foreground"
                            >
                                <Settings className="size-4" />
                            </Button>
                        </TooltipTrigger>
                        <TooltipContent>系统设置与存储水位</TooltipContent>
                    </Tooltip>

                    <Tooltip>
                        <TooltipTrigger asChild>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                aria-label={dark ? '切换浅色主题' : '切换深色主题'}
                                onClick={on_toggle_theme}
                                className="text-muted-foreground hover:text-foreground"
                            >
                                {dark ? <Sun className="size-4" /> : <Moon className="size-4" />}
                            </Button>
                        </TooltipTrigger>
                        <TooltipContent>{dark ? '切换浅色' : '切换深色'}</TooltipContent>
                    </Tooltip>

                    <Tooltip>
                        <TooltipTrigger asChild>
                            <Button
                                type="button"
                                variant="ghost"
                                size="icon"
                                aria-label="退出登录"
                                onClick={on_logout}
                                className="text-muted-foreground hover:text-foreground"
                            >
                                <LogOut className="size-4" />
                            </Button>
                        </TooltipTrigger>
                        <TooltipContent>退出登录</TooltipContent>
                    </Tooltip>
                </div>
            </div>
        </header>
    );
});
