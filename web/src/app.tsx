import { Suspense, lazy, useCallback, useEffect, useState } from 'react';
import { Loader2 } from 'lucide-react';
import { Toaster, toast } from 'sonner';
import { AppHeader, EyeBrandMark } from '@/components/app-header';
import { LoginView } from '@/components/login-view';
import { TooltipProvider } from '@/components/ui/tooltip';
import { usePageVisible } from '@/hooks/use-page-visible';
import { useTheme } from '@/hooks/use-theme';
import ApiClient, { SESSION_EXPIRED_EVENT } from '@/lib/api';
import { OverviewPage } from '@/pages/overview-page';
import type { SessionInfo, WorkspaceTab } from '@/lib/types';

const DomainsPage = lazy(() => {
    return import('@/pages/domains-page').then((mod) => {
        return { default: mod.DomainsPage };
    });
});
const DevicesPage = lazy(() => {
    return import('@/pages/devices-page').then((mod) => {
        return { default: mod.DevicesPage };
    });
});
const ProvidersPage = lazy(() => {
    return import('@/pages/providers-page').then((mod) => {
        return { default: mod.ProvidersPage };
    });
});
const LivePage = lazy(() => {
    return import('@/pages/live-page').then((mod) => {
        return { default: mod.LivePage };
    });
});
const AlertSheet = lazy(() => {
    return import('@/components/alert-sheet').then((mod) => {
        return { default: mod.AlertSheet };
    });
});
const DeviceDetailSheet = lazy(() => {
    return import('@/components/device-detail-sheet').then((mod) => {
        return { default: mod.DeviceDetailSheet };
    });
});
const DomainDetailSheet = lazy(() => {
    return import('@/components/domain-detail-sheet').then((mod) => {
        return { default: mod.DomainDetailSheet };
    });
});
const SettingsDialog = lazy(() => {
    return import('@/components/settings-dialog').then((mod) => {
        return { default: mod.SettingsDialog };
    });
});

const VALID_TABS: WorkspaceTab[] = ['overview', 'domains', 'devices', 'providers', 'live'];

function read_initial_tab(): WorkspaceTab {
    const raw = window.location.hash.replace(/^#/, '') as WorkspaceTab;
    if (VALID_TABS.includes(raw)) {
        return raw;
    }
    return 'overview';
}

function WorkspaceFallback() {
    return (
        <main className="mx-auto flex min-h-0 w-full max-w-[1200px] flex-1 items-center justify-center px-6 py-16">
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
        </main>
    );
}

/**
 * clash-eye 根组件：统一编排 HttpOnly Cookie 会话校验、56px 顶栏、路由分包懒加载与空闲预取、后台标签页节能轮询及跨页面详情抽屉联动。
 * @returns 应用根视图。
 */
export default function App() {
    const { dark, toggle_theme } = useTheme();
    const page_visible = usePageVisible();

    const [checking_session, set_checking_session] = useState(true);
    const [authenticated, set_authenticated] = useState(false);
    const [expired_notice, set_expired_notice] = useState(false);

    const [conn_ws_online, set_conn_ws_online] = useState(false);
    const [log_ws_online, set_log_ws_online] = useState(false);
    const [open_alert_count, set_open_alert_count] = useState(0);

    const [active_tab, set_active_tab] = useState<WorkspaceTab>(() => {
        return read_initial_tab();
    });
    const [live_preset, set_live_preset] = useState<{ keyword: string; nonce: number }>({
        keyword: '',
        nonce: 0,
    });
    const [mutation_tick, set_mutation_tick] = useState(0);

    const [selected_domain_host, set_selected_domain_host] = useState<string | null>(null);
    const [selected_device_ip, set_selected_device_ip] = useState<string | null>(null);
    const [alerts_open, set_alerts_open] = useState(false);
    const [settings_open, set_settings_open] = useState(false);
    const [overlays_mounted, set_overlays_mounted] = useState(false);

    const apply_session_info = useCallback((info: SessionInfo) => {
        set_authenticated(info.authenticated);
        set_conn_ws_online(info.conn_ws_online);
        set_log_ws_online(info.log_ws_online);
        set_open_alert_count(info.open_alert_count);
    }, []);

    const refresh_session_silent = useCallback(
        async (signal?: AbortSignal) => {
            const result = await ApiClient.get_session(signal);
            if (signal?.aborted) {
                return;
            }
            if (result.code === 0 && result.data) {
                apply_session_info(result.data);
            }
        },
        [apply_session_info],
    );

    useEffect(() => {
        const controller = new AbortController();
        const bootstrap = async () => {
            const result = await ApiClient.get_session(controller.signal);
            if (controller.signal.aborted) {
                return;
            }
            if (result.code === 0 && result.data) {
                apply_session_info(result.data);
            }
            set_checking_session(false);
        };
        void bootstrap();
        return () => {
            controller.abort();
        };
    }, [apply_session_info]);

    // 首屏渲染完成后在浏览器空闲期静默预取其余工作台与抽屉代码块，兼顾首屏极速启动与后续 0ms 秒切。
    useEffect(() => {
        if (!authenticated) {
            return;
        }
        const warm_chunks = () => {
            void import('@/pages/domains-page');
            void import('@/pages/devices-page');
            void import('@/pages/providers-page');
            void import('@/pages/live-page');
            void import('@/components/domain-detail-sheet');
            void import('@/components/device-detail-sheet');
            void import('@/components/alert-sheet');
            void import('@/components/settings-dialog');
            set_overlays_mounted(true);
        };

        if (typeof window.requestIdleCallback === 'function') {
            const idle_id = window.requestIdleCallback(warm_chunks, { timeout: 1200 });
            return () => {
                window.cancelIdleCallback(idle_id);
            };
        }
        const timer = globalThis.setTimeout(warm_chunks, 200);
        return () => {
            globalThis.clearTimeout(timer);
        };
    }, [authenticated]);

    useEffect(() => {
        if (selected_domain_host !== null || selected_device_ip !== null || alerts_open || settings_open) {
            set_overlays_mounted(true);
        }
    }, [alerts_open, selected_device_ip, selected_domain_host, settings_open]);

    useEffect(() => {
        const handle_expired = () => {
            set_authenticated(false);
            set_expired_notice(true);
            set_selected_domain_host(null);
            set_selected_device_ip(null);
            set_alerts_open(false);
            set_settings_open(false);
        };
        window.addEventListener(SESSION_EXPIRED_EVENT, handle_expired);
        return () => {
            window.removeEventListener(SESSION_EXPIRED_EVENT, handle_expired);
        };
    }, []);

    useEffect(() => {
        if (!authenticated || !page_visible) {
            return;
        }
        void refresh_session_silent();
        const timer = window.setInterval(() => {
            void refresh_session_silent();
        }, 15000);
        return () => {
            window.clearInterval(timer);
        };
    }, [authenticated, page_visible, refresh_session_silent]);

    const handle_select_tab = useCallback((next_tab: WorkspaceTab) => {
        set_live_preset({ keyword: '', nonce: 0 });
        set_active_tab(next_tab);
        try {
            window.history.replaceState(null, '', `#${next_tab}`);
        } catch {
            // 忽略受限环境 URL 更新异常
        }
    }, []);

    const handle_open_live_filtered = useCallback((keyword?: string) => {
        const clean_kw = (keyword || '').trim();
        set_live_preset((prev) => {
            return {
                keyword: clean_kw,
                nonce: clean_kw ? prev.nonce + 1 : 0,
            };
        });
        set_active_tab('live');
        try {
            window.history.replaceState(null, '', '#live');
        } catch {
            // 忽略受限环境 URL 更新异常
        }
    }, []);

    const handle_mutated = useCallback(() => {
        set_mutation_tick((prev) => {
            return prev + 1;
        });
        void refresh_session_silent();
    }, [refresh_session_silent]);

    const handle_sync_runtime = useCallback(
        (status: { conn_ws_online: boolean; log_ws_online: boolean; open_alert_count: number }) => {
            set_conn_ws_online(status.conn_ws_online);
            set_log_ws_online(status.log_ws_online);
            set_open_alert_count(status.open_alert_count);
        },
        [],
    );

    const handle_open_alerts = useCallback(() => {
        set_alerts_open(true);
    }, []);

    const handle_open_settings = useCallback(() => {
        set_settings_open(true);
    }, []);

    const handle_logout = useCallback(async () => {
        await ApiClient.logout();
        ApiClient.clear_cache();
        set_authenticated(false);
        set_expired_notice(false);
        set_selected_domain_host(null);
        set_selected_device_ip(null);
        set_alerts_open(false);
        set_settings_open(false);
        toast.success('已退出登录');
    }, []);

    const render_active_page = () => {
        if (active_tab === 'overview') {
            return (
                <OverviewPage
                    mutation_tick={mutation_tick}
                    on_open_domain={set_selected_domain_host}
                    on_open_alerts={handle_open_alerts}
                    on_navigate_tab={handle_select_tab}
                    on_open_live_filtered={handle_open_live_filtered}
                    on_sync_runtime={handle_sync_runtime}
                />
            );
        }
        return (
            <Suspense fallback={<WorkspaceFallback />}>
                {active_tab === 'domains' ? (
                    <DomainsPage
                        mutation_tick={mutation_tick}
                        on_open_domain={set_selected_domain_host}
                        on_mutated={handle_mutated}
                    />
                ) : active_tab === 'devices' ? (
                    <DevicesPage
                        mutation_tick={mutation_tick}
                        on_open_device={set_selected_device_ip}
                        on_mutated={handle_mutated}
                    />
                ) : active_tab === 'providers' ? (
                    <ProvidersPage mutation_tick={mutation_tick} on_open_domain={set_selected_domain_host} />
                ) : (
                    <LivePage
                        preset_search={live_preset.keyword}
                        preset_nonce={live_preset.nonce}
                        on_open_domain={set_selected_domain_host}
                        on_open_device={set_selected_device_ip}
                        on_sync_conn_ws={set_conn_ws_online}
                    />
                )}
            </Suspense>
        );
    };

    const is_fixed_viewport_tab =
        active_tab === 'domains' || active_tab === 'devices' || active_tab === 'live';
    const is_desktop_fixed_split = active_tab === 'overview' || active_tab === 'providers';

    return (
        <TooltipProvider>
            {checking_session ? (
                <div className="flex min-h-dvh flex-col items-center justify-center gap-3 bg-background">
                    <EyeBrandMark className="size-9 opacity-90" />
                    <Loader2 className="size-4 animate-spin text-muted-foreground" />
                </div>
            ) : !authenticated ? (
                <LoginView
                    dark={dark}
                    on_toggle_theme={toggle_theme}
                    expired_notice={expired_notice}
                    on_success={(session_data) => {
                        set_expired_notice(false);
                        apply_session_info(session_data);
                        toast.success('已进入审计工作台');
                    }}
                />
            ) : (
                <div
                    className={
                        is_fixed_viewport_tab
                            ? 'flex h-dvh flex-col overflow-hidden bg-background'
                            : is_desktop_fixed_split
                              ? 'flex min-h-dvh flex-col bg-background lg:h-dvh lg:overflow-hidden'
                              : 'flex min-h-dvh flex-col bg-background'
                    }
                >
                    <AppHeader
                        active_tab={active_tab}
                        on_select_tab={handle_select_tab}
                        conn_ws_online={conn_ws_online}
                        log_ws_online={log_ws_online}
                        open_alert_count={open_alert_count}
                        dark={dark}
                        on_toggle_theme={toggle_theme}
                        on_open_alerts={handle_open_alerts}
                        on_open_settings={handle_open_settings}
                        on_logout={() => {
                            void handle_logout();
                        }}
                    />

                    {render_active_page()}

                    {overlays_mounted && (
                        <Suspense fallback={null}>
                            <AlertSheet
                                open={alerts_open}
                                on_close={() => {
                                    set_alerts_open(false);
                                }}
                                on_mutated={handle_mutated}
                                on_open_domain={set_selected_domain_host}
                            />

                            <DeviceDetailSheet
                                source_ip={selected_device_ip}
                                on_close={() => {
                                    set_selected_device_ip(null);
                                }}
                                on_mutated={handle_mutated}
                                on_open_domain={set_selected_domain_host}
                            />

                            <DomainDetailSheet
                                host={selected_domain_host}
                                on_close={() => {
                                    set_selected_domain_host(null);
                                }}
                                on_mutated={handle_mutated}
                                on_open_device={(source_ip) => {
                                    set_selected_domain_host(null);
                                    set_selected_device_ip(source_ip);
                                }}
                            />

                            <SettingsDialog
                                open={settings_open}
                                on_close={() => {
                                    set_settings_open(false);
                                }}
                                on_mutated={handle_mutated}
                            />
                        </Suspense>
                    )}
                </div>
            )}
            <Toaster theme={dark ? 'dark' : 'light'} position="top-center" richColors closeButton />
        </TooltipProvider>
    );
}
