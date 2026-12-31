#![cfg_attr(not(test), windows_subsystem = "windows")]

mod agent_window;
mod process_inspector;
mod service_control;
mod settings_store;
mod socket_collector;
mod tray_host;

use std::env;
use std::fs;
use std::path::PathBuf;
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use gpui_kit::{App, AppContext as _, AsyncApp};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForSingleObject,
};

use crate::agent_window::{
    AgentRuntimeContext, AgentWindowView, build_agent_window_options, reveal_and_focus_gpui_window,
};
use crate::service_control::{
    ServiceOp, execute_service_op_elevated, perform_service_op_from_gui, query_service_status,
    run_windows_service_dispatcher,
};
use crate::settings_store::{AgentSettings, load_settings};
use crate::socket_collector::{CollectorTelemetry, spawn_collector_worker};
use crate::tray_host::{TrayCommand, spawn_system_tray};

const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\ClashEyeAgentDesktopMutex";
const SHOW_WINDOW_EVENT_NAME: &str = "Local\\ClashEyeAgentShowWindowEvent";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();

    // 1. Windows SCM 系统服务后台运行入口（Session 0 无窗口）
    if args.iter().any(|arg| arg == "--service-run") {
        if let Err(err) = run_windows_service_dispatcher() {
            eprintln!("service error: {err}");
            std::process::exit(1);
        }
        return;
    }

    // 2. UAC 提权服务操作内部子进程入口（由 GUI 点击安装/卸载按钮通过 ShellExecuteExW runas 触发）
    if let Some(op_pos) = args.iter().position(|arg| arg == "--service-op") {
        let exit_code = run_elevated_helper_cli(&args[op_pos + 1..]);
        std::process::exit(exit_code);
    }

    let start_minimized = args.iter().any(|arg| arg == "--minimized" || arg == "--tray");

    // 3. 单实例检测：若托盘程序已在运行，再次双击图标直接唤醒已有配置窗口置顶
    let _instance_mutex = match acquire_single_instance_or_signal() {
        Some(handle) => handle,
        None => return,
    };

    run_desktop_gui_with_tray(start_minimized);
}

fn run_elevated_helper_cli(rest_args: &[String]) -> i32 {
    let Some(op_raw) = rest_args.first() else {
        return 2;
    };
    let Some(op) = ServiceOp::from_arg(op_raw) else {
        return 2;
    };

    let mut imported_settings: Option<AgentSettings> = None;
    if let Some(cfg_pos) = rest_args.iter().position(|arg| arg == "--from-config")
        && let Some(cfg_path_raw) = rest_args.get(cfg_pos + 1)
        && let Ok(raw_toml) = fs::read_to_string(PathBuf::from(cfg_path_raw))
        && let Ok(parsed) = toml::from_str::<AgentSettings>(&raw_toml)
    {
        imported_settings = Some(parsed);
    }

    match execute_service_op_elevated(op, imported_settings.as_ref()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

struct WinHandleGuard(*mut std::ffi::c_void);
unsafe impl Send for WinHandleGuard {}
unsafe impl Sync for WinHandleGuard {}

impl Drop for WinHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn acquire_single_instance_or_signal() -> Option<WinHandleGuard> {
    unsafe {
        let mutex_name = to_wide_nul(SINGLE_INSTANCE_MUTEX_NAME);
        let mutex = CreateMutexW(null(), 0, mutex_name.as_ptr());
        if mutex.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            let evt_name = to_wide_nul(SHOW_WINDOW_EVENT_NAME);
            let evt = OpenEventW(EVENT_MODIFY_STATE, 0, evt_name.as_ptr());
            if !evt.is_null() {
                let _ = SetEvent(evt);
                CloseHandle(evt);
            }
            return None;
        }
        Some(WinHandleGuard(mutex))
    }
}

fn spawn_show_event_listener(tx: mpsc::Sender<TrayCommand>, stop_flag: Arc<AtomicBool>) {
    std::thread::spawn(move || unsafe {
        let evt_name = to_wide_nul(SHOW_WINDOW_EVENT_NAME);
        let evt = CreateEventW(null(), 0, 0, evt_name.as_ptr());
        if evt.is_null() {
            return;
        }
        while !stop_flag.load(Ordering::Relaxed) {
            let rc = WaitForSingleObject(evt, 500);
            if rc == 0 {
                let _ = tx.send(TrayCommand::OpenWindow);
            }
        }
        CloseHandle(evt);
    });
}

fn ensure_agent_window_open(runtime: &AgentRuntimeContext, cx: &mut App) {
    let _ = reveal_and_focus_gpui_window();
    if let Some(existing_window) = cx.windows().first().copied() {
        let _ = existing_window.update(cx, |_, window, _| {
            window.activate_window();
        });
        return;
    }

    let runtime_cloned = runtime.clone();
    gpui_kit::open_window(build_agent_window_options(cx), cx, move |window, cx| {
        cx.new(|cx| AgentWindowView::new(runtime_cloned, window, cx))
    })
    .detach();
}

fn run_desktop_gui_with_tray(start_minimized: bool) {
    let (initial_settings, initial_cfg_path) = load_settings();
    let service_running = query_service_status().is_running();

    let shared_settings = Arc::new(RwLock::new(initial_settings));
    let config_path = Arc::new(RwLock::new(initial_cfg_path));
    let telemetry = Arc::new(RwLock::new(CollectorTelemetry::default()));
    let gui_push_enabled = Arc::new(AtomicBool::new(!service_running));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let allow_quit_flag = Arc::new(AtomicBool::new(false));

    let _collector_handle = spawn_collector_worker(
        shared_settings.clone(),
        telemetry.clone(),
        gui_push_enabled.clone(),
        stop_flag.clone(),
    );

    let (tray_tx, tray_rx) = mpsc::channel::<TrayCommand>();
    let tray_handle = spawn_system_tray(tray_tx.clone());
    spawn_show_event_listener(tray_tx, stop_flag.clone());

    let runtime = AgentRuntimeContext {
        shared_settings,
        config_path,
        telemetry,
        gui_push_enabled,
        allow_quit_flag: allow_quit_flag.clone(),
    };

    let stop_for_app = stop_flag.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);

            if !start_minimized {
                ensure_agent_window_open(&runtime, cx);
            }

            let runtime_for_loop = runtime.clone();
            let stop_for_loop = stop_for_app.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;

                    if runtime_for_loop.allow_quit_flag.load(Ordering::Relaxed)
                        && cx.update(|cx| cx.windows().is_empty())
                    {
                        stop_for_loop.store(true, Ordering::SeqCst);
                        tray_handle.shutdown();
                        cx.update(|cx| cx.quit());
                        break;
                    }

                    while let Ok(cmd) = tray_rx.try_recv() {
                        match cmd {
                            TrayCommand::OpenWindow => {
                                cx.update(|cx| {
                                    ensure_agent_window_open(&runtime_for_loop, cx);
                                });
                            }
                            TrayCommand::InstallService
                            | TrayCommand::RestartService
                            | TrayCommand::StopService
                            | TrayCommand::UninstallService => {
                                let op = match cmd {
                                    TrayCommand::InstallService => ServiceOp::Install,
                                    TrayCommand::RestartService => ServiceOp::Restart,
                                    TrayCommand::StopService => ServiceOp::Stop,
                                    _ => ServiceOp::Uninstall,
                                };
                                let cfg = runtime_for_loop
                                    .shared_settings
                                    .read()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                let cfg_path = runtime_for_loop
                                    .config_path
                                    .read()
                                    .map(|g| g.clone())
                                    .unwrap_or_default();
                                let runtime_bg = runtime_for_loop.clone();
                                let _ = cx
                                    .background_spawn(async move {
                                        let _ = perform_service_op_from_gui(op, &cfg, &cfg_path);
                                        let running = query_service_status().is_running();
                                        runtime_bg
                                            .gui_push_enabled
                                            .store(!running, Ordering::Relaxed);
                                    })
                                    .await;
                            }
                            TrayCommand::QuitTray => {
                                runtime_for_loop
                                    .allow_quit_flag
                                    .store(true, Ordering::SeqCst);
                                stop_for_loop.store(true, Ordering::SeqCst);
                                tray_handle.shutdown();
                                cx.update(|cx| cx.quit());
                                return;
                            }
                        }
                    }
                }
            })
            .detach();
        });

    stop_flag.store(true, Ordering::SeqCst);
    tray_handle.shutdown();
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    wide
}
