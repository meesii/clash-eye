use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, Theme,
    ThemeMode, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    form::{Field, Form},
    h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    switch::Switch,
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, WindowBounds,
    WindowOptions, div, prelude::FluentBuilder as _, px, size,
};

use crate::service_control::{
    ServiceOp, ServiceStatusKind, perform_service_op_from_gui, query_service_status,
};
use crate::settings_store::{
    AgentSettings, detect_outbound_ipv4, save_settings, system_config_path,
};
use crate::socket_collector::{
    CollectorTelemetry, ObservedSocketEntry, verify_and_push_once,
};

/// 矢量「雷达之眼」线条符号（使用 `currentColor` 响应浅色/深色主题语义前景色）。
const BRAND_RADAR_EYE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" fill="none">
    <path d="M21 15.5C24.3 12.7 28.0 11.3 32 11.3C36.0 11.3 39.7 12.7 43 15.5" stroke="currentColor" stroke-width="3.6" stroke-linecap="round" />
    <path d="M21 48.5C24.3 51.3 28.0 52.7 32 52.7C36.0 52.7 39.7 51.3 43 48.5" stroke="currentColor" stroke-width="3.6" stroke-linecap="round" />
    <path d="M10.5 32C15.5 23.2 23.2 18.8 32 18.8C40.8 18.8 48.5 23.2 53.5 32C48.5 40.8 40.8 45.2 32 45.2C23.2 45.2 15.5 40.8 10.5 32Z" stroke="currentColor" stroke-width="3.8" stroke-linejoin="round" />
    <circle cx="32" cy="32" r="12.2" stroke="currentColor" stroke-width="3.2" />
    <line x1="32" y1="16.2" x2="32" y2="23.2" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" />
    <line x1="32" y1="40.8" x2="32" y2="47.8" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" />
    <line x1="16.2" y1="32" x2="23.2" y2="32" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" />
    <line x1="40.8" y1="32" x2="47.8" y2="32" stroke="currentColor" stroke-width="3.2" stroke-linecap="round" />
    <circle cx="32" cy="32" r="4.6" fill="currentColor" />
</svg>"#;

/// 构造默认居中的配置与实时取证桌面窗口参数。
pub fn build_agent_window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(660.), px(590.)),
            cx,
        ))),
        window_min_size: Some(size(px(540.), px(460.))),
        is_movable: true,
        is_resizable: true,
        focus: true,
        show: true,
        app_id: Some("com.claskeye.agent".to_string()),
        ..WindowOptions::default()
    }
}

/// 跨窗口重开共享的运行时状态总线。
#[derive(Clone)]
pub struct AgentRuntimeContext {
    pub shared_settings: Arc<RwLock<AgentSettings>>,
    pub config_path: Arc<RwLock<PathBuf>>,
    pub telemetry: Arc<RwLock<CollectorTelemetry>>,
    pub gui_push_enabled: Arc<AtomicBool>,
    pub allow_quit_flag: Arc<AtomicBool>,
}

/// `clash-eye` Windows 桌面配置与实时进程嗅探工作台视图。
pub struct AgentWindowView {
    runtime: AgentRuntimeContext,
    active_tab_ix: usize,
    server_url_input: Entity<InputState>,
    token_input: Entity<InputState>,
    source_ip_input: Entity<InputState>,
    filter_input: Entity<InputState>,
    filter_query: String,
    close_to_tray: bool,
    service_status: ServiceStatusKind,
    is_testing_conn: bool,
    is_service_busy: bool,
    feedback_text: Option<(bool, SharedString)>,
    telemetry_snap: CollectorTelemetry,
    _subscriptions: Vec<Subscription>,
}

impl AgentWindowView {
    pub fn new(
        runtime: AgentRuntimeContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let current_cfg = runtime
            .shared_settings
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default();

        let server_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("http://192.168.1.100:18888")
                .default_value(current_cfg.server_url.clone())
        });
        let token_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入 clash-eye 登录密码或 Agent Token")
                .default_value(current_cfg.token.clone())
        });
        let source_ip_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("留空自动探测本机局域网 IPv4")
                .default_value(current_cfg.source_ip.clone())
        });
        let filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("按进程名、.py 脚本、命令行或端口过滤")
        });

        let filter_sub = cx.subscribe_in(&filter_input, window, |this, state, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });

        let allow_quit = runtime.allow_quit_flag.clone();
        let shared_cfg_for_close = runtime.shared_settings.clone();
        window.on_window_should_close(cx, move |_window, _cx| {
            if allow_quit.load(Ordering::Relaxed) {
                return true;
            }
            let close_to_tray = shared_cfg_for_close
                .read()
                .map(|guard| guard.close_to_tray)
                .unwrap_or(true);
            if close_to_tray {
                // 允许关闭当前窗口以释放显存，但保持 GPUI 应用主循环与系统托盘驻留，随时双击托盘重新打开。
                true
            } else {
                allow_quit.store(true, Ordering::SeqCst);
                true
            }
        });

        let initial_svc = query_service_status();
        runtime
            .gui_push_enabled
            .store(!initial_svc.is_running(), Ordering::Relaxed);

        let initial_telemetry = runtime
            .telemetry
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default();

        let view = Self {
            runtime,
            active_tab_ix: 0,
            server_url_input,
            token_input,
            source_ip_input,
            filter_input,
            filter_query: String::new(),
            close_to_tray: current_cfg.close_to_tray,
            service_status: initial_svc,
            is_testing_conn: false,
            is_service_busy: false,
            feedback_text: None,
            telemetry_snap: initial_telemetry,
            _subscriptions: vec![filter_sub],
        };

        view.start_periodic_refresh(cx);
        view
    }

    fn start_periodic_refresh(&self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(800))
                    .await;

                let svc_state = cx
                    .background_spawn(async move { query_service_status() })
                    .await;
                runtime
                    .gui_push_enabled
                    .store(!svc_state.is_running(), Ordering::Relaxed);

                let snap = runtime
                    .telemetry
                    .read()
                    .map(|guard| guard.clone())
                    .unwrap_or_default();

                let alive = this
                    .update(cx, |state, cx| {
                        state.service_status = svc_state;
                        state.telemetry_snap = snap;
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    fn collect_form_settings(&self, cx: &App) -> AgentSettings {
        AgentSettings {
            server_url: self
                .server_url_input
                .read(cx)
                .value()
                .trim()
                .trim_end_matches('/')
                .to_string(),
            token: self.token_input.read(cx).value().trim().to_string(),
            source_ip: self.source_ip_input.read(cx).value().trim().to_string(),
            close_to_tray: self.close_to_tray,
        }
    }

    fn persist_current_form(&mut self, cx: &mut Context<Self>) -> Result<AgentSettings, String> {
        let next_settings = self.collect_form_settings(cx);
        if next_settings.server_url.is_empty() {
            return Err("服务地址不能为空".to_string());
        }
        let saved_path = save_settings(&next_settings).map_err(|err| err.to_string())?;
        if let Ok(mut guard) = self.runtime.shared_settings.write() {
            *guard = next_settings.clone();
        }
        if let Ok(mut path_guard) = self.runtime.config_path.write() {
            *path_guard = saved_path;
        }
        Ok(next_settings)
    }

    fn on_detect_ip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server_url = self.server_url_input.read(cx).value().to_string();
        if let Some(ip) = detect_outbound_ipv4(&server_url) {
            self.source_ip_input.update(cx, |input, cx| {
                input.set_value(ip.clone(), window, cx);
            });
            self.feedback_text = Some((true, format!("已识别本机出站 IP：{ip}").into()));
        } else {
            self.feedback_text = Some((false, "未能自动探测局域网 IP，请手动输入".into()));
        }
        cx.notify();
    }

    fn on_save_and_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_testing_conn {
            return;
        }
        let settings = match self.persist_current_form(cx) {
            Ok(cfg) => cfg,
            Err(err_msg) => {
                self.feedback_text = Some((false, err_msg.into()));
                cx.notify();
                return;
            }
        };

        self.is_testing_conn = true;
        self.feedback_text = Some((true, "正在保存配置并校验服务端连接…".into()));
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let verify_res = cx
                .background_spawn(async move { verify_and_push_once(&settings) })
                .await;

            this.update_in(cx, |state, window, cx| {
                state.is_testing_conn = false;
                match verify_res {
                    Ok(matched) => {
                        let msg = format!(
                            "配置已保存，服务端连通正常（本次即时关联 {matched} 条活跃连接）"
                        );
                        state.feedback_text = Some((true, msg.clone().into()));
                        window.push_notification("服务端连接校验通过", cx);
                    }
                    Err(err) => {
                        let msg = format!("连接校验未通过：{err}");
                        state.feedback_text = Some((false, msg.into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn trigger_service_op(
        &mut self,
        op: ServiceOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_service_busy {
            return;
        }
        let settings = match self.persist_current_form(cx) {
            Ok(cfg) => cfg,
            Err(err_msg) => {
                self.feedback_text = Some((false, err_msg.into()));
                cx.notify();
                return;
            }
        };
        let cfg_path = self
            .runtime
            .config_path
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| system_config_path());

        self.is_service_busy = true;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let op_res = cx
                .background_spawn(async move {
                    let res = perform_service_op_from_gui(op, &settings, &cfg_path);
                    let latest_status = query_service_status();
                    (res, latest_status)
                })
                .await;

            runtime
                .gui_push_enabled
                .store(!op_res.1.is_running(), Ordering::Relaxed);

            this.update_in(cx, |state, window, cx| {
                state.is_service_busy = false;
                state.service_status = op_res.1;
                match op_res.0 {
                    Ok(()) => {
                        let notice = match op {
                            ServiceOp::Install => "Windows 后台服务已安装并启动",
                            ServiceOp::Start => "Windows 后台服务已启动",
                            ServiceOp::Stop => "Windows 后台服务已停止",
                            ServiceOp::Restart => "Windows 后台服务已重启",
                            ServiceOp::Uninstall => "Windows 后台服务已卸载",
                        };
                        state.feedback_text = Some((true, notice.into()));
                        window.push_notification(notice, cx);
                    }
                    Err(err) => {
                        state.feedback_text = Some((false, format!("{err}").into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn confirm_uninstall_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let entity_for_ok = entity.clone();
            alert
                .centered()
                .title("卸载后台服务？")
                .description("卸载后开机将不再自动以 SYSTEM 权限上报本机进程，已保存的本地连接配置会保留。")
                .confirm()
                .cancel_text("取消")
                .ok_text("卸载服务")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    if let Some(strong) = entity_for_ok.upgrade() {
                        strong.update(cx, |this, cx| {
                            this.trigger_service_op(ServiceOp::Uninstall, window, cx);
                        });
                    }
                    true
                })
        });
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status_tag = match self.service_status {
            ServiceStatusKind::Running => Tag::success().small().child("后台服务运行中"),
            ServiceStatusKind::Transitioning => Tag::warning().small().child("服务状态切换中"),
            ServiceStatusKind::Stopped => Tag::info().small().outline().child("服务已停止 · 窗口采集中"),
            ServiceStatusKind::NotInstalled => {
                Tag::secondary().small().outline().child("服务未安装 · 窗口采集中")
            }
        };

        let is_dark = cx.theme().is_dark();

        h_flex()
            .justify_between()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2p5()
                    .child(
                        h_flex()
                            .size_8()
                            .justify_center()
                            .rounded(cx.theme().radius)
                            .bg(cx.theme().primary)
                            .text_color(cx.theme().primary_foreground)
                            .child(Icon::default().data(BRAND_RADAR_EYE_SVG).size_5()),
                    )
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_semibold()
                                            .child("clash-eye Agent"),
                                    )
                                    .child(status_tag),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Windows 端口进程与脚本命令行取证伴生端"),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        TabBar::new("workspace-tabs")
                            .segmented()
                            .small()
                            .selected_index(self.active_tab_ix)
                            .child(Tab::new().label("连接与服务"))
                            .child(Tab::new().label(format!(
                                "实时进程嗅探 ({})",
                                self.telemetry_snap.active_socket_count
                            )))
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.active_tab_ix = *ix;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("toggle-theme")
                            .ghost()
                            .small()
                            .icon(if is_dark {
                                IconName::Sun
                            } else {
                                IconName::Moon
                            })
                            .tooltip(if is_dark {
                                "切换浅色外观"
                            } else {
                                "切换深色外观"
                            })
                            .on_click(|_, _, cx| {
                                let next = if cx.theme().is_dark() {
                                    ThemeMode::Light
                                } else {
                                    ThemeMode::Dark
                                };
                                Theme::change(next, None, cx);
                            }),
                    ),
            )
    }

    fn render_settings_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let svc_state = self.service_status;
        let svc_summary = match svc_state {
            ServiceStatusKind::Running => {
                "ClashEyeAgent 系统服务正在运行（LocalSystem 权限，支持读取全部高权限进程与 python.exe 完整启动参数）"
            }
            ServiceStatusKind::Stopped => {
                "ClashEyeAgent 系统服务已安装但处于停止状态（当前由本窗口在用户态临时采集上报）"
            }
            ServiceStatusKind::Transitioning => "正在同步 Windows 服务控制器状态…",
            ServiceStatusKind::NotInstalled => {
                "尚未安装系统服务（当前仅在本窗口或托盘运行时采集普通权限进程；安装服务后可开机静默自启并覆盖全权限进程）"
            }
        };

        let cfg_display_path = self
            .runtime
            .config_path
            .read()
            .map(|guard| guard.display().to_string())
            .unwrap_or_else(|_| system_config_path().display().to_string());

        v_flex()
            .id("settings-scroll-pane")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_4()
            .gap_4()
            .child(
                v_flex()
                    .gap_3()
                    .p_3p5()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().group_box)
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(div().text_sm().font_semibold().child("服务端连接"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("将本机活跃端口关联的进程名、脚本路径与父进程链实时批量上报至群晖 clash-eye"),
                            ),
                    )
                    .child(
                        Form::new()
                            .child(
                                Field::new()
                                    .label("服务地址")
                                    .description("例如 http://192.168.1.100:18888")
                                    .child(Input::new(&self.server_url_input).cleanable(true)),
                            )
                            .child(
                                Field::new()
                                    .label("认证密钥")
                                    .description("填写 clash-eye 登录密码或服务端环境变量 CLASH_EYE_AGENT_TOKEN")
                                    .child(Input::new(&self.token_input).mask_toggle()),
                            )
                            .child(
                                Field::new()
                                    .label("本机上报 IP")
                                    .description("路由器 Mihomo 看到的本机内网 IPv4 地址，多网卡环境下可手动指定")
                                    .child(Input::new(&self.source_ip_input).cleanable(true)),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .map(|el| match &self.feedback_text {
                                        Some((true, text)) => {
                                            el.text_color(cx.theme().muted_foreground).child(text.clone())
                                        }
                                        Some((false, text)) => {
                                            el.text_color(cx.theme().danger).child(text.clone())
                                        }
                                        None => {
                                            if !self.telemetry_snap.last_status_text.is_empty() {
                                                let color = if self.telemetry_snap.last_status_ok {
                                                    cx.theme().muted_foreground
                                                } else {
                                                    cx.theme().danger
                                                };
                                                el.text_color(color)
                                                    .child(self.telemetry_snap.last_status_text.clone())
                                            } else {
                                                el.text_color(cx.theme().muted_foreground)
                                                    .child(format!("配置文件：{cfg_display_path}"))
                                            }
                                        }
                                    }),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("detect-lan-ip")
                                            .outline()
                                            .small()
                                            .label("自动识别 IP")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.on_detect_ip(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("save-and-test")
                                            .primary()
                                            .small()
                                            .loading(self.is_testing_conn)
                                            .label("保存并测试连接")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.on_save_and_test(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .p_3p5()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().group_box)
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_sm().font_semibold().child("Windows 后台服务与托盘"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(svc_summary),
                            ),
                    )
                    .child(
                        Switch::new("close-to-tray-switch")
                            .checked(self.close_to_tray)
                            .label("关闭配置窗口时最小化驻留到系统托盘")
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.close_to_tray = *checked;
                                let _ = this.persist_current_form(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .map(|row| match svc_state {
                                        ServiceStatusKind::NotInstalled => row.child(
                                            Button::new("install-service-btn")
                                                .small()
                                                .icon(IconName::Check)
                                                .loading(self.is_service_busy)
                                                .label("安装并启动后台服务")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.trigger_service_op(
                                                        ServiceOp::Install,
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        ),
                                        ServiceStatusKind::Stopped => row.child(
                                            Button::new("start-service-btn")
                                                .small()
                                                .loading(self.is_service_busy)
                                                .label("启动后台服务")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.trigger_service_op(
                                                        ServiceOp::Start,
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        ),
                                        ServiceStatusKind::Running
                                        | ServiceStatusKind::Transitioning => row
                                            .child(
                                                Button::new("restart-service-btn")
                                                    .outline()
                                                    .small()
                                                    .loading(self.is_service_busy)
                                                    .label("重启服务")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.trigger_service_op(
                                                            ServiceOp::Restart,
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            )
                                            .child(
                                                Button::new("stop-service-btn")
                                                    .outline()
                                                    .small()
                                                    .disabled(self.is_service_busy)
                                                    .label("停止服务")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.trigger_service_op(
                                                            ServiceOp::Stop,
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            ),
                                    }),
                            )
                            .when(svc_state.is_installed(), |row| {
                                row.child(
                                    Button::new("uninstall-service-btn")
                                        .danger()
                                        .outline()
                                        .small()
                                        .disabled(self.is_service_busy)
                                        .label("卸载服务…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_uninstall_service(window, cx);
                                        })),
                                )
                            }),
                    ),
            )
    }

    fn render_inspector_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let needle = self.filter_query.trim().to_lowercase();
        let filtered: Vec<&ObservedSocketEntry> = self
            .telemetry_snap
            .recent_sockets
            .iter()
            .filter(|item| {
                if needle.is_empty() {
                    return true;
                }
                item.display_name.to_lowercase().contains(&needle)
                    || item.command_line.to_lowercase().contains(&needle)
                    || item.exe_path.to_lowercase().contains(&needle)
                    || item.parent_chain.to_lowercase().contains(&needle)
                    || item.dst_ip.to_lowercase().contains(&needle)
                    || item.source_port.to_string().contains(&needle)
                    || item.pid.to_string().contains(&needle)
            })
            .collect();

        v_flex()
            .flex_1()
            .min_h_0()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(
                        div().flex_1().child(
                            Input::new(&self.filter_input)
                                .small()
                                .cleanable(true)
                                .prefix(Icon::new(IconName::Search).small()),
                        ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "显示 {} 条 · 脚本解释器 {} 条",
                                filtered.len(),
                                self.telemetry_snap.interpreter_socket_count
                            )),
                    ),
            )
            .child(
                v_flex()
                    .id("live-socket-forensics-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().group_box)
                    .map(|container| {
                        if filtered.is_empty() {
                            container.child(
                                v_flex()
                                    .p_8()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("当前暂无匹配的活跃出站套接字"),
                            )
                        } else {
                            container.children(filtered.into_iter().map(|entry| {
                                render_socket_forensic_row(entry, cx)
                            }))
                        }
                    }),
            )
    }
}

fn render_socket_forensic_row(entry: &ObservedSocketEntry, cx: &App) -> impl IntoElement {
    let row_key = (
        "sock-item",
        ((entry.pid as u64) << 17)
            | ((u64::from(entry.protocol == "UDP")) << 16)
            | (entry.source_port as u64),
    );
    let target_text = if entry.dst_ip.is_empty() {
        format!("{} :{}", entry.protocol, entry.source_port)
    } else {
        format!(
            "{} :{} → {}:{}",
            entry.protocol, entry.source_port, entry.dst_ip, entry.dst_port
        )
    };

    let detail_line = if !entry.command_line.is_empty() {
        entry.command_line.clone()
    } else if !entry.exe_path.is_empty() {
        entry.exe_path.clone()
    } else {
        format!("PID {}", entry.pid)
    };

    v_flex()
        .id(row_key)
        .w_full()
        .px_3()
        .py_2()
        .gap_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(entry.display_name.clone()),
                        )
                        .when(entry.is_interpreter, |row| {
                            row.child(Tag::warning().small().outline().child("脚本解释器"))
                        })
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("PID {}", entry.pid)),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(target_text),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(detail_line),
        )
        .when(!entry.parent_chain.is_empty(), |col| {
            col.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("父链：{}", entry.parent_chain)),
            )
        })
}

impl Render for AgentWindowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_header(cx))
            .child(if self.active_tab_ix == 0 {
                self.render_settings_tab(cx).into_any_element()
            } else {
                self.render_inspector_tab(cx).into_any_element()
            })
    }
}
