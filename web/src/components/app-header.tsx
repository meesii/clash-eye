import { memo, useId } from 'react';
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
 * 渲染 clash-eye 品牌六边形折面防护与数据包立方体矢量标志（自适应浅色与深色主题对比度）。
 * @param props 尺寸样式类名。
 * @returns SVG 品牌标识元素。
 */
export function EyeBrandMark({ className }: { className?: string }) {
    const uid = useId().replace(/:/g, '');
    return (
        <>
            <svg
                xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 100 100"
                role="img"
                aria-label="clash-eye"
                className={cn('shrink-0 dark:hidden', className)}
            >
                <defs>
                    <linearGradient id={`${uid}-l-base`} gradientUnits="userSpaceOnUse" x1="8" y1="74" x2="92" y2="74">
                        <stop offset="0%" stopColor="#1022DA" />
                        <stop offset="50%" stopColor="#104FFF" />
                        <stop offset="100%" stopColor="#00AAFF" />
                    </linearGradient>
                    <linearGradient id={`${uid}-l-top`} gradientUnits="userSpaceOnUse" x1="8" y1="31" x2="64" y2="7">
                        <stop offset="0%" stopColor="#113DFA" />
                        <stop offset="100%" stopColor="#00B9FC" />
                    </linearGradient>
                    <linearGradient id={`${uid}-l-end`} gradientUnits="userSpaceOnUse" x1="52" y1="24" x2="90" y2="18">
                        <stop offset="0%" stopColor="#0255DC" />
                        <stop offset="100%" stopColor="#00ACFC" />
                    </linearGradient>
                    <linearGradient id={`${uid}-l-spine`} gradientUnits="userSpaceOnUse" x1="8" y1="69" x2="26" y2="34">
                        <stop offset="0%" stopColor="#131DD9" />
                        <stop offset="100%" stopColor="#1614B8" />
                    </linearGradient>
                    <linearGradient id={`${uid}-l-core`} gradientUnits="userSpaceOnUse" x1="38" y1="43" x2="53" y2="63">
                        <stop offset="0%" stopColor="#00CEF6" />
                        <stop offset="100%" stopColor="#00A5FC" />
                    </linearGradient>
                </defs>
                <path fill={`url(#${uid}-l-base)`} d="M7.5 28.46Q7.5 25.46 10.1 23.96L47.4 2.42Q50 .92 52.6 2.42L90.94 24.56Q92.5 25.46 90.94 26.36L74.5 35.85 50 21.71 25.5 35.85V64.15L50 78.29 74.5 64.15 90.94 73.64Q92.5 74.54 90.94 75.44L52.6 97.58Q50 99.08 47.4 97.58L10.1 76.04Q7.5 74.54 7.5 71.54Z" />
                <path fill={`url(#${uid}-l-spine)`} d="M7.5 28.46 25.5 35.85V64.15L7.5 71.54Z" />
                <path fill={`url(#${uid}-l-top)`} d="M7.5 28.46Q7.5 25.46 10.1 23.96L47.4 2.42Q50 .92 52.6 2.42L68.6 11.66 50 21.71 25.5 35.85Z" />
                <path fill={`url(#${uid}-l-end)`} d="M68.6 11.66 90.94 24.56Q92.5 25.46 90.94 26.36L74.5 35.85 50 21.71Z" />
                <path fill={`url(#${uid}-l-core)`} d="M50 33.84 64 41.92V58.08L50 66.16 36 58.08V41.92Z" />
                <path fill="#007EFA" d="M64 41.92V58.08L50 66.16V50Z" />
                <path fill="#00E5F7" d="M50 33.84 64 41.92 50 50 36 41.92Z" />
            </svg>

            <svg
                xmlns="http://www.w3.org/2000/svg"
                viewBox="0 0 100 100"
                role="img"
                aria-label="clash-eye"
                className={cn('hidden shrink-0 dark:block', className)}
            >
                <defs>
                    <linearGradient id={`${uid}-d-base`} gradientUnits="userSpaceOnUse" x1="8" y1="74" x2="92" y2="74">
                        <stop offset="0%" stopColor="#4B62FB" />
                        <stop offset="50%" stopColor="#2682FF" />
                        <stop offset="100%" stopColor="#22D2FF" />
                    </linearGradient>
                    <linearGradient id={`${uid}-d-top`} gradientUnits="userSpaceOnUse" x1="8" y1="31" x2="64" y2="7">
                        <stop offset="0%" stopColor="#276FFF" />
                        <stop offset="100%" stopColor="#18D9FF" />
                    </linearGradient>
                    <linearGradient id={`${uid}-d-end`} gradientUnits="userSpaceOnUse" x1="52" y1="24" x2="90" y2="18">
                        <stop offset="0%" stopColor="#1369EC" />
                        <stop offset="100%" stopColor="#11BFFF" />
                    </linearGradient>
                    <linearGradient id={`${uid}-d-spine`} gradientUnits="userSpaceOnUse" x1="8" y1="69" x2="26" y2="34">
                        <stop offset="0%" stopColor="#4545EB" />
                        <stop offset="100%" stopColor="#255DFF" />
                    </linearGradient>
                    <linearGradient id={`${uid}-d-core`} gradientUnits="userSpaceOnUse" x1="38" y1="43" x2="53" y2="63">
                        <stop offset="0%" stopColor="#0DEAF9" />
                        <stop offset="100%" stopColor="#00B8FF" />
                    </linearGradient>
                </defs>
                <path fill={`url(#${uid}-d-base)`} d="M7.5 28.46Q7.5 25.46 10.1 23.96L47.4 2.42Q50 .92 52.6 2.42L90.94 24.56Q92.5 25.46 90.94 26.36L74.5 35.85 50 21.71 25.5 35.85V64.15L50 78.29 74.5 64.15 90.94 73.64Q92.5 74.54 90.94 75.44L52.6 97.58Q50 99.08 47.4 97.58L10.1 76.04Q7.5 74.54 7.5 71.54Z" />
                <path fill={`url(#${uid}-d-spine)`} d="M7.5 28.46 25.5 35.85V64.15L7.5 71.54Z" />
                <path fill={`url(#${uid}-d-top)`} d="M7.5 28.46Q7.5 25.46 10.1 23.96L47.4 2.42Q50 .92 52.6 2.42L68.6 11.66 50 21.71 25.5 35.85Z" />
                <path fill={`url(#${uid}-d-end)`} d="M68.6 11.66 90.94 24.56Q92.5 25.46 90.94 26.36L74.5 35.85 50 21.71Z" />
                <path fill={`url(#${uid}-d-core)`} d="M50 33.84 64 41.92V58.08L50 66.16 36 58.08V41.92Z" />
                <path fill="#4086FF" d="M64 41.92V58.08L50 66.16V50Z" />
                <path fill="#6EFBFF" d="M50 33.84 64 41.92 50 50 36 41.92Z" />
            </svg>
        </>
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
