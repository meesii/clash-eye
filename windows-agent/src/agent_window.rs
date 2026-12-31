use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, Theme, ThemeMode,
    WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    switch::Switch,
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, Context, Entity, Image, ImageFormat, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, WindowBounds,
    WindowOptions, div, img, prelude::FluentBuilder as _, px, size,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, SW_HIDE, SW_RESTORE, SW_SHOW, SetForegroundWindow,
    ShowWindow,
};

use crate::service_control::{
    ServiceOp, ServiceStatusKind, perform_service_op_from_gui, query_service_status,
};
use crate::settings_store::{
    AgentSettings, detect_outbound_ipv4, save_settings, system_config_path,
};
use crate::socket_collector::{CollectorTelemetry, verify_and_push_once};

const BRAND_ICON_LIGHT_PNG: &[u8] = include_bytes!("../assets/icon-256.png");
const BRAND_ICON_DARK_PNG: &[u8] = include_bytes!("../assets/icon-dark-256.png");

fn brand_icon_image(is_dark: bool) -> Arc<Image> {
    static LIGHT_IMG: OnceLock<Arc<Image>> = OnceLock::new();
    static DARK_IMG: OnceLock<Arc<Image>> = OnceLock::new();

    if is_dark {
        DARK_IMG
            .get_or_init(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    BRAND_ICON_DARK_PNG.to_vec(),
                ))
            })
            .clone()
    } else {
        LIGHT_IMG
            .get_or_init(|| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    BRAND_ICON_LIGHT_PNG.to_vec(),
                ))
            })
            .clone()
    }
}

/// 构造紧凑 `shadcn/ui` 风格设置小窗参数（`424 × 436`）。
pub fn build_agent_window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(424.), px(436.)),
            cx,
        ))),
        window_min_size: Some(size(px(396.), px(424.))),
        is_movable: true,
        is_resizable: false,
        focus: true,
        show: true,
        app_id: Some("com.clasheye.agent".to_string()),
        ..WindowOptions::default()
    }
}

/// 查找当前进程所属的 GPUI 原生窗口句柄，用于关闭时隐藏到托盘以及从托盘毫秒级唤醒。
fn find_own_gpui_hwnd() -> Option<HWND> {
    unsafe {
        let class_name: Vec<u16> = "Zed::Window\0".encode_utf16().collect();
        let current_pid = GetCurrentProcessId();
        let mut prev: HWND = null_mut();
        loop {
            let hwnd = FindWindowExW(null_mut(), prev, class_name.as_ptr(), null());
            if hwnd.is_null() {
                return None;
            }
            let mut wnd_pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, &mut wnd_pid);
            if wnd_pid == current_pid {
                return Some(hwnd);
            }
            prev = hwnd;
        }
    }
}

/// 将隐藏在托盘中的设置窗口恢复显示并置顶聚焦。
pub fn reveal_and_focus_gpui_window() -> bool {
    if let Some(hwnd) = find_own_gpui_hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        return true;
    }
    false
}

fn hide_gpui_window_to_tray() -> bool {
    if let Some(hwnd) = find_own_gpui_hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return true;
    }
    false
}

/// 跨托盘与设置小窗共享的运行时状态。
#[derive(Clone)]
pub struct AgentRuntimeContext {
    pub shared_settings: Arc<RwLock<AgentSettings>>,
    pub config_path: Arc<RwLock<PathBuf>>,
    pub telemetry: Arc<RwLock<CollectorTelemetry>>,
    pub gui_push_enabled: Arc<AtomicBool>,
    pub allow_quit_flag: Arc<AtomicBool>,
}

/// `clash-eye` Windows 极简连接与服务配置小窗（`shadcn/ui` 风格）。
pub struct AgentWindowView {
    runtime: AgentRuntimeContext,
    server_url_input: Entity<InputState>,
    token_input: Entity<InputState>,
    source_ip_input: Entity<InputState>,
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
                .masked(true)
                .placeholder("输入 clash-eye 访问密码")
                .default_value(current_cfg.token.clone())
        });
        let source_ip_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("192.168.1.150")
                .default_value(current_cfg.source_ip.clone())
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
            if close_to_tray && hide_gpui_window_to_tray() {
                return false;
            }
            allow_quit.store(true, Ordering::SeqCst);
            true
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

        let subscriptions = [&server_url_input, &token_input, &source_ip_input]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.on_save_and_test(window, cx);
                    }
                })
            })
            .collect();

        let view = Self {
            runtime,
            server_url_input,
            token_input,
            source_ip_input,
            close_to_tray: current_cfg.close_to_tray,
            service_status: initial_svc,
            is_testing_conn: false,
            is_service_busy: false,
            feedback_text: None,
            telemetry_snap: initial_telemetry,
            _subscriptions: subscriptions,
        };

        view.start_periodic_refresh(cx);
        view
    }

    fn start_periodic_refresh(&self, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1000))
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
            self.feedback_text = Some((true, format!("已识别本机 IP：{ip}").into()));
        } else {
            self.feedback_text = Some((false, "未能自动识别，请手动填写".into()));
        }
        cx.notify();
    }

    fn on_save_and_test(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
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
        self.feedback_text = Some((true, "正在校验连接…".into()));
        cx.notify();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let verify_res = cx
                .background_spawn(async move { verify_and_push_once(&settings) })
                .await;

            this.update(cx, |state, cx| {
                state.is_testing_conn = false;
                match verify_res {
                    Ok(matched) => {
                        state.feedback_text =
                            Some((true, format!("已保存 · 连通正常（关联 {matched} 条）").into()));
                    }
                    Err(err) => {
                        state.feedback_text = Some((false, format!("连接失败：{err}").into()));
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
        _window: &mut Window,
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
        cx.spawn(async move |this, cx: &mut AsyncApp| {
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

            this.update(cx, |state, cx| {
                state.is_service_busy = false;
                state.service_status = op_res.1;
                match op_res.0 {
                    Ok(()) => {
                        let notice = match op {
                            ServiceOp::Install => "后台服务已安装并启动",
                            ServiceOp::Start => "后台服务已启动",
                            ServiceOp::Stop => "后台服务已停止",
                            ServiceOp::Restart => "后台服务已重启",
                            ServiceOp::Uninstall => "后台服务已卸载",
                        };
                        state.feedback_text = Some((true, notice.into()));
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
                .description("卸载后开机将不再自动上报本机进程，本地连接配置会保留。")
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
        let is_dark = cx.theme().is_dark();
        let status_tag = match self.service_status {
            ServiceStatusKind::Running => Tag::success().small().outline().child("服务运行中"),
            ServiceStatusKind::Transitioning => Tag::warning().small().outline().child("切换中"),
            ServiceStatusKind::Stopped => Tag::secondary().small().outline().child("服务已停止"),
            ServiceStatusKind::NotInstalled => {
                Tag::secondary().small().outline().child("托盘运行中")
            }
        };

        h_flex()
            .justify_between()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .child(img(brand_icon_image(is_dark)).size_5())
                    .child(div().text_sm().font_semibold().child("clash-eye Agent")),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .child(status_tag)
                    .child(
                        Button::new("toggle-theme")
                            .ghost()
                            .small()
                            .icon(if is_dark {
                                IconName::Sun
                            } else {
                                IconName::Moon
                            })
                            .tooltip(if is_dark { "浅色主题" } else { "深色主题" })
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

    fn render_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let svc_state = self.service_status;
        let svc_subtitle = match svc_state {
            ServiceStatusKind::Running => "开机自启 · SYSTEM 全权限采集中",
            ServiceStatusKind::Stopped => "已安装服务，当前处于停止状态",
            ServiceStatusKind::Transitioning => "正在同步服务状态…",
            ServiceStatusKind::NotInstalled => "开机静默自启，支持全权限进程溯源",
        };

        v_flex()
            .flex_1()
            .px_5()
            .py_4()
            .gap_3p5()
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(div().text_xs().font_medium().child("服务地址"))
                            .child(
                                Input::new(&self.server_url_input)
                                    .small()
                                    .cleanable(true),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(div().text_xs().font_medium().child("访问密钥"))
                            .child(Input::new(&self.token_input).small().mask_toggle()),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(div().text_xs().font_medium().child("本机 IP"))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div().flex_1().child(
                                            Input::new(&self.source_ip_input)
                                                .small()
                                                .cleanable(true),
                                        ),
                                    )
                                    .child(
                                        Button::new("detect-lan-ip")
                                            .outline()
                                            .small()
                                            .label("自动识别")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.on_detect_ip(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .child(div().h(px(1.)).w_full().bg(cx.theme().border))
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(div().text_xs().font_medium().child("Windows 后台服务"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(svc_subtitle),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .map(|row| match svc_state {
                                        ServiceStatusKind::NotInstalled => row.child(
                                            Button::new("install-service-btn")
                                                .outline()
                                                .small()
                                                .loading(self.is_service_busy)
                                                .label("安装服务")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.trigger_service_op(
                                                        ServiceOp::Install,
                                                        window,
                                                        cx,
                                                    );
                                                })),
                                        ),
                                        ServiceStatusKind::Stopped => row
                                            .child(
                                                Button::new("start-service-btn")
                                                    .outline()
                                                    .small()
                                                    .loading(self.is_service_busy)
                                                    .label("启动")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.trigger_service_op(
                                                            ServiceOp::Start,
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            )
                                            .child(
                                                Button::new("uninstall-service-btn")
                                                    .danger()
                                                    .ghost()
                                                    .small()
                                                    .disabled(self.is_service_busy)
                                                    .label("卸载…")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.confirm_uninstall_service(window, cx);
                                                    })),
                                            ),
                                        ServiceStatusKind::Running
                                        | ServiceStatusKind::Transitioning => row
                                            .child(
                                                Button::new("restart-service-btn")
                                                    .outline()
                                                    .small()
                                                    .loading(self.is_service_busy)
                                                    .label("重启")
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
                                                    .label("停止")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.trigger_service_op(
                                                            ServiceOp::Stop,
                                                            window,
                                                            cx,
                                                        );
                                                    })),
                                            )
                                            .child(
                                                Button::new("uninstall-service-btn")
                                                    .danger()
                                                    .ghost()
                                                    .small()
                                                    .disabled(self.is_service_busy)
                                                    .label("卸载…")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.confirm_uninstall_service(window, cx);
                                                    })),
                                            ),
                                    }),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .child("关闭窗口时隐藏到系统托盘"),
                            )
                            .child(
                                Switch::new("close-to-tray-switch")
                                    .small()
                                    .checked(self.close_to_tray)
                                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                        this.close_to_tray = *checked;
                                        let _ = this.persist_current_form(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_ok, status_msg): (bool, SharedString) = match &self.feedback_text {
            Some((ok, msg)) => (*ok, msg.clone()),
            None => {
                if self.service_status.is_running() {
                    (true, "后台服务正在自动上报".into())
                } else if !self.telemetry_snap.last_status_text.is_empty() {
                    (
                        self.telemetry_snap.last_status_ok,
                        self.telemetry_snap.last_status_text.clone().into(),
                    )
                } else {
                    (true, "等待连接校验".into())
                }
            }
        };

        h_flex()
            .justify_between()
            .gap_3()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(if is_ok {
                        cx.theme().muted_foreground
                    } else {
                        cx.theme().danger
                    })
                    .child(status_msg),
            )
            .child(
                Button::new("save-and-test")
                    .primary()
                    .small()
                    .loading(self.is_testing_conn)
                    .label("保存并测试")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.on_save_and_test(window, cx);
                    })),
            )
    }
}

impl Render for AgentWindowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_header(cx))
            .child(self.render_body(cx))
            .child(self.render_footer(cx))
    }
}
