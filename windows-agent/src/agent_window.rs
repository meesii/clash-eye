use std::mem::size_of;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, StyledExt as _, Theme, ThemeMode, ThemeRegistry,
    WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{
        Input, InputEvent, InputGroup, InputGroupAddon, InputGroupAddonAlignment,
        InputGroupButton, InputState,
    },
    switch::Switch,
    v_flex,
};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, Context, Entity, Hsla, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, TitlebarOptions, Window,
    WindowBackgroundAppearance, WindowBounds, WindowOptions, div, prelude::FluentBuilder as _, px,
    rgb, size, transparent_black,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GWL_STYLE, GetWindowLongW, GetWindowThreadProcessId, SW_HIDE, SW_RESTORE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow, WS_MAXIMIZEBOX, WS_THICKFRAME,
};

use crate::service_control::{
    ServiceOp, ServiceStatusKind, perform_service_op_from_gui, query_service_status,
};
use crate::settings_store::{
    AgentSettings, detect_outbound_ipv4, save_settings, system_config_path,
};
use crate::socket_collector::{CollectorTelemetry, verify_and_push_once};

const BRAND_THEME_JSON: &str = include_str!("../assets/brand-theme.json");
static THEME_BOOTSTRAPPED: AtomicBool = AtomicBool::new(false);

#[repr(C)]
struct RtlOsVersionInfoW {
    os_version_info_size: u32,
    major_version: u32,
    minor_version: u32,
    build_number: u32,
    platform_id: u32,
    csd_version: [u16; 128],
}

/// 检测当前系统是否为支持原生 DWM Mica 云母材质的 Windows 11（Build >= 22621）。
fn is_win11_mica_supported() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| unsafe {
        let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let hmod = GetModuleHandleW(ntdll.as_ptr());
        if hmod.is_null() {
            return false;
        }
        let Some(proc_addr) = GetProcAddress(hmod, b"RtlGetVersion\0".as_ptr()) else {
            return false;
        };
        let rtl_get_version: unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32 =
            std::mem::transmute(proc_addr);
        let mut info: RtlOsVersionInfoW = std::mem::zeroed();
        info.os_version_info_size = size_of::<RtlOsVersionInfoW>() as u32;
        rtl_get_version(&mut info) == 0 && info.build_number >= 22621
    })
}

/// 构造 WinUI 3（Windows 11 Mica 云母材质）固定尺寸且禁止最大化的小窗参数。
pub fn build_agent_window_options(cx: &App) -> WindowOptions {
    let window_background = if is_win11_mica_supported() {
        WindowBackgroundAppearance::MicaBackdrop
    } else {
        WindowBackgroundAppearance::Opaque
    };

    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(404.), px(344.)),
            cx,
        ))),
        window_min_size: Some(size(px(404.), px(344.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Clash Eye Agent".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_background,
        is_movable: true,
        is_resizable: false,
        focus: true,
        show: true,
        app_id: Some("com.clasheye.agent".to_string()),
        ..WindowOptions::default()
    }
}

fn install_winui_theme(window: &mut Window, cx: &mut App) {
    let _ = ThemeRegistry::global_mut(cx).load_themes_from_str(BRAND_THEME_JSON);
    let light = ThemeRegistry::global(cx)
        .themes()
        .get("WinUI Light")
        .cloned();
    let dark = ThemeRegistry::global(cx)
        .themes()
        .get("WinUI Dark")
        .cloned();
    if let Some(light_cfg) = light {
        Theme::global_mut(cx).light_theme = light_cfg;
    }
    if let Some(dark_cfg) = dark {
        Theme::global_mut(cx).dark_theme = dark_cfg;
    }
    Theme::sync_system_appearance(Some(window), cx);
}

/// 查找当前进程所属的 GPUI 原生窗口句柄。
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

/// 锁定窗口不可拖拽缩放与禁用双击标题栏最大化，并将原生标题栏与 Windows 11 Mica 明暗材质同步。
fn sync_native_window_chrome(is_dark: bool) {
    let Some(hwnd) = find_own_gpui_hwnd() else {
        return;
    };
    let dark_flag: i32 = if is_dark { 1 } else { 0 };
    let (caption_color, text_color): (u32, u32) = if is_win11_mica_supported() {
        (DWMWA_COLOR_DEFAULT, DWMWA_COLOR_DEFAULT)
    } else if is_dark {
        (0x00202020, 0x00FFFFFF)
    } else {
        (0x00F3F3F3, 0x001A1A1A)
    };

    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        let locked_style = style & !((WS_THICKFRAME | WS_MAXIMIZEBOX) as i32);
        if locked_style != style {
            let _ = SetWindowLongW(hwnd, GWL_STYLE, locked_style);
        }

        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark_flag as *const i32 as *const _,
            size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            &caption_color as *const u32 as *const _,
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR as u32,
            &text_color as *const u32 as *const _,
            size_of::<u32>() as u32,
        );
        let _ = SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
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

/// `Clash Eye` Windows 连接与后台服务配置小窗（WinUI 3 / Mica Fluent 风格）。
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
    last_synced_dark: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

impl AgentWindowView {
    pub fn new(
        runtime: AgentRuntimeContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if !THEME_BOOTSTRAPPED.swap(true, Ordering::Relaxed) {
            install_winui_theme(window, cx);
        }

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
                .placeholder("访问密码")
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

        let mut subscriptions: Vec<Subscription> =
            [&server_url_input, &token_input, &source_ip_input]
                .into_iter()
                .map(|input| {
                    cx.subscribe_in(input, window, |this, _, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            this.on_save_and_test(window, cx);
                        }
                    })
                })
                .collect();
        subscriptions.push(cx.observe_window_appearance(window, |this, window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
            this.last_synced_dark = None;
            cx.notify();
        }));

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
            last_synced_dark: None,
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
                .width(px(340.))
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

    fn render_connection_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .p_3p5()
            .gap_3()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().group_box)
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(cx.theme().muted_foreground)
                            .child("服务地址"),
                    )
                    .child(Input::new(&self.server_url_input).cleanable(true)),
            )
            .child(
                h_flex()
                    .items_start()
                    .gap_2p5()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("访问密钥"),
                            )
                            .child(Input::new(&self.token_input).mask_toggle()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("本机 IP"),
                            )
                            .child(
                                InputGroup::new("source-ip-group")
                                    .bg(cx.theme().input_background())
                                    .input(Input::new(&self.source_ip_input))
                                    .addon(
                                        InputGroupAddon::new("detect-ip-addon")
                                            .align(InputGroupAddonAlignment::InlineEnd)
                                            .child(
                                                InputGroupButton::new("detect-lan-ip")
                                                    .outline()
                                                    .label("识别")
                                                    .tooltip("自动识别本机内网 IP")
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.on_detect_ip(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            ),
                    ),
            )
    }

    fn render_service_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let svc_state = self.service_status;
        let (svc_subtitle, svc_color) = match svc_state {
            ServiceStatusKind::Running => ("运行中 · SYSTEM 全权限采集", cx.theme().success),
            ServiceStatusKind::Stopped => ("已安装 · 当前已停止", cx.theme().muted_foreground),
            ServiceStatusKind::Transitioning => {
                ("正在同步服务状态…", cx.theme().muted_foreground)
            }
            ServiceStatusKind::NotInstalled => {
                ("未安装 · 开机静默自启", cx.theme().muted_foreground)
            }
        };

        v_flex()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().group_box)
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .px_3p5()
                    .py_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_xs().font_medium().child("Windows 后台服务"))
                            .child(div().text_xs().text_color(svc_color).child(svc_subtitle)),
                    )
                    .child(
                        h_flex().gap_1p5().map(|row| match svc_state {
                            ServiceStatusKind::NotInstalled => row.child(
                                Button::new("install-service-btn")
                                    .outline()
                                    .loading(self.is_service_busy)
                                    .label("安装服务")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.trigger_service_op(ServiceOp::Install, window, cx);
                                    })),
                            ),
                            ServiceStatusKind::Stopped => row
                                .child(
                                    Button::new("start-service-btn")
                                        .outline()
                                        .loading(self.is_service_busy)
                                        .label("启动")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.trigger_service_op(ServiceOp::Start, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("uninstall-service-btn")
                                        .danger()
                                        .ghost()
                                        .disabled(self.is_service_busy)
                                        .label("卸载…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_uninstall_service(window, cx);
                                        })),
                                ),
                            ServiceStatusKind::Running | ServiceStatusKind::Transitioning => row
                                .child(
                                    Button::new("restart-service-btn")
                                        .outline()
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
                                        .disabled(self.is_service_busy)
                                        .label("停止")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.trigger_service_op(ServiceOp::Stop, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("uninstall-service-btn")
                                        .danger()
                                        .ghost()
                                        .disabled(self.is_service_busy)
                                        .label("卸载…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_uninstall_service(window, cx);
                                        })),
                                ),
                        }),
                    ),
            )
            .child(div().h(px(1.)).w_full().bg(cx.theme().border))
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .px_3p5()
                    .py_2p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .child("关闭窗口时隐藏到系统托盘"),
                    )
                    .child(
                        Switch::new("close-to-tray-switch")
                            .checked(self.close_to_tray)
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.close_to_tray = *checked;
                                let _ = this.persist_current_form(cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_dark = cx.theme().is_dark();
        let (dot_color, text_color, status_msg): (Hsla, Hsla, SharedString) =
            match &self.feedback_text {
                Some((true, msg)) => (
                    cx.theme().success,
                    cx.theme().muted_foreground,
                    msg.clone(),
                ),
                Some((false, msg)) => (cx.theme().danger, cx.theme().danger, msg.clone()),
                None => {
                    if self.service_status.is_running() {
                        (
                            cx.theme().success,
                            cx.theme().muted_foreground,
                            "后台服务自动上报中".into(),
                        )
                    } else if !self.telemetry_snap.last_status_text.is_empty() {
                        let ok = self.telemetry_snap.last_status_ok;
                        (
                            if ok {
                                cx.theme().success
                            } else {
                                cx.theme().danger
                            },
                            if ok {
                                cx.theme().muted_foreground
                            } else {
                                cx.theme().danger
                            },
                            self.telemetry_snap.last_status_text.clone().into(),
                        )
                    } else {
                        (
                            cx.theme().muted_foreground.opacity(0.5),
                            cx.theme().muted_foreground,
                            "等待连接校验".into(),
                        )
                    }
                }
            };

        h_flex()
            .justify_between()
            .gap_2p5()
            .px_0p5()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .size(px(7.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(dot_color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(text_color)
                            .child(status_msg),
                    ),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap_1p5()
                    .child(
                        Button::new("toggle-theme")
                            .ghost()
                            .icon(if is_dark {
                                IconName::Sun
                            } else {
                                IconName::Moon
                            })
                            .tooltip(if is_dark {
                                "切换浅色主题"
                            } else {
                                "切换深色主题"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                let next = if cx.theme().is_dark() {
                                    ThemeMode::Light
                                } else {
                                    ThemeMode::Dark
                                };
                                Theme::change(next, Some(window), cx);
                                this.last_synced_dark = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("save-and-test")
                            .primary()
                            .loading(self.is_testing_conn)
                            .label("保存并测试")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.on_save_and_test(window, cx);
                            })),
                    ),
            )
    }
}

impl Render for AgentWindowView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_dark = cx.theme().is_dark();
        if self.last_synced_dark != Some(is_dark) {
            self.last_synced_dark = Some(is_dark);
            sync_native_window_chrome(is_dark);
        }

        let root_bg: Hsla = if is_win11_mica_supported() {
            transparent_black()
        } else if is_dark {
            rgb(0x202020).into()
        } else {
            rgb(0xF3F3F3).into()
        };

        v_flex()
            .size_full()
            .justify_between()
            .px_4()
            .pt_2p5()
            .pb_4()
            .bg(root_bg)
            .text_color(cx.theme().foreground)
            .child(
                v_flex()
                    .gap_2p5()
                    .child(self.render_connection_card(cx))
                    .child(self.render_service_card(cx)),
            )
            .child(self.render_footer(cx))
    }
}
