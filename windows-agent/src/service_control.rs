use std::env;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST,
    ERROR_SERVICE_NOT_ACTIVE, GetLastError, HANDLE, NO_ERROR, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx,
    RegisterServiceCtrlHandlerExW, SC_ACTION, SC_ACTION_RESTART, SC_MANAGER_ALL_ACCESS,
    SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN,
    SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STATUS_PROCESS, SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW,
    SERVICE_WIN32_OWN_PROCESS, SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::settings_store::{AgentSettings, load_settings, save_system_settings};
use crate::socket_collector::{CollectorTelemetry, spawn_collector_worker};

pub const SERVICE_NAME: &str = "ClashEyeAgent";
const SERVICE_DISPLAY_NAME: &str = "clash-eye Windows Process Agent";
const SERVICE_DESC_TEXT: &str =
    "7x24 socket-to-process & Python script command-line forensic reporter for clash-eye";

/// Windows 后台系统服务当前状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceStatusKind {
    NotInstalled,
    Running,
    Stopped,
    Transitioning,
}

impl ServiceStatusKind {
    pub fn is_installed(self) -> bool {
        !matches!(self, Self::NotInstalled)
    }

    pub fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// 服务控制动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceOp {
    Install,
    Start,
    Stop,
    Restart,
    Uninstall,
}

impl ServiceOp {
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Uninstall => "uninstall",
        }
    }

    pub fn from_arg(raw: &str) -> Option<Self> {
        match raw.trim() {
            "install" => Some(Self::Install),
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "restart" => Some(Self::Restart),
            "uninstall" => Some(Self::Uninstall),
            _ => None,
        }
    }
}

/// 免管理员权限只读查询 `ClashEyeAgent` 系统服务当前运行状态。
pub fn query_service_status() -> ServiceStatusKind {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return ServiceStatusKind::NotInstalled;
        }
        let svc_name = to_wide_nul(SERVICE_NAME);
        let svc = OpenServiceW(scm, svc_name.as_ptr(), SERVICE_QUERY_STATUS);
        if svc.is_null() {
            let _ = GetLastError();
            CloseServiceHandle(scm);
            return ServiceStatusKind::NotInstalled;
        }

        let mut status_proc: SERVICE_STATUS_PROCESS = std::mem::zeroed();
        let mut bytes_needed = 0u32;
        let ok = QueryServiceStatusEx(
            svc,
            SC_STATUS_PROCESS_INFO,
            &mut status_proc as *mut _ as *mut u8,
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut bytes_needed,
        );

        CloseServiceHandle(svc);
        CloseServiceHandle(scm);

        if ok == 0 {
            return ServiceStatusKind::Stopped;
        }

        match status_proc.dwCurrentState {
            SERVICE_RUNNING => ServiceStatusKind::Running,
            SERVICE_START_PENDING | SERVICE_STOP_PENDING => ServiceStatusKind::Transitioning,
            _ => ServiceStatusKind::Stopped,
        }
    }
}

/// 检查当前进程是否已具备管理员令牌。
pub fn is_current_process_elevated() -> bool {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut c_void,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

/// 在 GUI 或托盘点击服务管理按钮时调用：若当前已提权则直接执行，否则弹出原生 Windows UAC 对话框提权完成并等待退出码。
pub fn perform_service_op_from_gui(
    op: ServiceOp,
    settings: &AgentSettings,
    user_cfg_path: &Path,
) -> Result<()> {
    if is_current_process_elevated() {
        return execute_service_op_elevated(op, Some(settings));
    }

    let exe_path = env::current_exe().context("获取当前程序路径失败")?;
    let exe_wide = to_wide_nul(&exe_path.to_string_lossy());
    let verb_wide = to_wide_nul("runas");
    let args_str = format!(
        "--service-op {} --from-config \"{}\"",
        op.as_arg(),
        user_cfg_path.display()
    );
    let args_wide = to_wide_nul(&args_str);

    unsafe {
        let mut exec_info: SHELLEXECUTEINFOW = std::mem::zeroed();
        exec_info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        exec_info.fMask = SEE_MASK_NOCLOSEPROCESS;
        exec_info.lpVerb = verb_wide.as_ptr();
        exec_info.lpFile = exe_wide.as_ptr();
        exec_info.lpParameters = args_wide.as_ptr();
        exec_info.nShow = SW_HIDE;

        if ShellExecuteExW(&mut exec_info) == 0 {
            let err = GetLastError();
            if err == 1223 {
                bail!("已取消管理员授权");
            }
            bail!("请求管理员权限失败 (Win32 错误码 {err})");
        }

        if !exec_info.hProcess.is_null() {
            let wait_rc = WaitForSingleObject(exec_info.hProcess, INFINITE);
            let mut exit_code = 1u32;
            let _ = GetExitCodeProcess(exec_info.hProcess, &mut exit_code);
            CloseHandle(exec_info.hProcess);

            if wait_rc != WAIT_OBJECT_0 || exit_code != 0 {
                bail!("后台服务操作未成功完成 (退出码 {exit_code})");
            }
        }
    }

    Ok(())
}

/// 在已具备管理员权限的上下文中直接操作 Windows SCM 服务管理器。
pub fn execute_service_op_elevated(
    op: ServiceOp,
    settings_opt: Option<&AgentSettings>,
) -> Result<()> {
    if let Some(settings) = settings_opt {
        let _ = save_system_settings(settings)?;
    }

    match op {
        ServiceOp::Install => install_and_start_direct(),
        ServiceOp::Start => start_direct(),
        ServiceOp::Stop => stop_direct(),
        ServiceOp::Restart => {
            let _ = stop_direct();
            start_direct()
        }
        ServiceOp::Uninstall => uninstall_direct(),
    }
}

fn install_and_start_direct() -> Result<()> {
    let exe_path = env::current_exe().context("无法解析当前可执行文件路径")?;
    let bin_cmd = format!("\"{}\" --service-run", exe_path.display());

    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS);
        if scm.is_null() {
            bail!("打开 Windows 服务管理器失败 (错误码 {})", GetLastError());
        }

        let svc_name = to_wide_nul(SERVICE_NAME);
        let disp_name = to_wide_nul(SERVICE_DISPLAY_NAME);
        let bin_wide = to_wide_nul(&bin_cmd);

        let existing = OpenServiceW(scm, svc_name.as_ptr(), SERVICE_ALL_ACCESS);
        let svc = if !existing.is_null() {
            let _ = ChangeServiceConfigW(
                existing,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                bin_wide.as_ptr(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
                disp_name.as_ptr(),
            );
            existing
        } else {
            let created = CreateServiceW(
                scm,
                svc_name.as_ptr(),
                disp_name.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                bin_wide.as_ptr(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
            );
            if created.is_null() {
                let err = GetLastError();
                CloseServiceHandle(scm);
                bail!("创建 Windows 服务失败 (错误码 {err})");
            }
            created
        };

        // 设置服务描述与异常崩溃 5 秒自动重启保护策略
        let mut desc_wide = to_wide_nul(SERVICE_DESC_TEXT);
        let desc_struct = SERVICE_DESCRIPTIONW {
            lpDescription: desc_wide.as_mut_ptr(),
        };
        let _ = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_DESCRIPTION,
            &desc_struct as *const _ as *const c_void,
        );

        let mut actions = [
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 5_000,
            },
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 10_000,
            },
            SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 30_000,
            },
        ];
        let failure_cfg = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86_400,
            lpRebootMsg: null_mut(),
            lpCommand: null_mut(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        let _ = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            &failure_cfg as *const _ as *const c_void,
        );

        // 若旧服务正在运行先平滑停止再拉起，确保立即加载最新配置文件
        let _ = stop_service_handle(svc);
        let started = StartServiceW(svc, 0, null());
        let start_err = if started == 0 { GetLastError() } else { 0 };

        CloseServiceHandle(svc);
        CloseServiceHandle(scm);

        if started == 0 && start_err != ERROR_SERVICE_ALREADY_RUNNING {
            bail!("启动服务失败 (错误码 {start_err})");
        }
    }

    wait_for_state(ServiceStatusKind::Running, Duration::from_secs(6));
    Ok(())
}

fn start_direct() -> Result<()> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            bail!("打开服务管理器失败 (错误码 {})", GetLastError());
        }
        let svc_name = to_wide_nul(SERVICE_NAME);
        let svc = OpenServiceW(scm, svc_name.as_ptr(), SERVICE_ALL_ACCESS);
        if svc.is_null() {
            let err = GetLastError();
            CloseServiceHandle(scm);
            bail!("服务尚未安装 (错误码 {err})");
        }

        let ok = StartServiceW(svc, 0, null());
        let err = if ok == 0 { GetLastError() } else { 0 };
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);

        if ok == 0 && err != ERROR_SERVICE_ALREADY_RUNNING {
            bail!("启动服务失败 (错误码 {err})");
        }
    }
    wait_for_state(ServiceStatusKind::Running, Duration::from_secs(5));
    Ok(())
}

fn stop_direct() -> Result<()> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            bail!("打开服务管理器失败 (错误码 {})", GetLastError());
        }
        let svc_name = to_wide_nul(SERVICE_NAME);
        let svc = OpenServiceW(scm, svc_name.as_ptr(), SERVICE_ALL_ACCESS);
        if svc.is_null() {
            let err = GetLastError();
            CloseServiceHandle(scm);
            if err == ERROR_SERVICE_DOES_NOT_EXIST {
                return Ok(());
            }
            bail!("打开服务失败 (错误码 {err})");
        }

        let res = stop_service_handle(svc);
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        res?;
    }
    Ok(())
}

fn uninstall_direct() -> Result<()> {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS);
        if scm.is_null() {
            bail!("打开服务管理器失败 (错误码 {})", GetLastError());
        }
        let svc_name = to_wide_nul(SERVICE_NAME);
        let svc = OpenServiceW(scm, svc_name.as_ptr(), SERVICE_ALL_ACCESS);
        if svc.is_null() {
            let err = GetLastError();
            CloseServiceHandle(scm);
            if err == ERROR_SERVICE_DOES_NOT_EXIST {
                return Ok(());
            }
            bail!("打开服务失败 (错误码 {err})");
        }

        let _ = stop_service_handle(svc);
        let deleted = DeleteService(svc);
        let del_err = if deleted == 0 { GetLastError() } else { 0 };
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);

        if deleted == 0 {
            bail!("卸载服务失败 (错误码 {del_err})");
        }
    }
    wait_for_state(ServiceStatusKind::NotInstalled, Duration::from_secs(4));
    Ok(())
}

unsafe fn stop_service_handle(svc: *mut c_void) -> Result<()> {
    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    let ok = unsafe { ControlService(svc, SERVICE_CONTROL_STOP, &mut status) };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_SERVICE_NOT_ACTIVE {
            bail!("停止服务失败 (错误码 {err})");
        }
        return Ok(());
    }

    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        let mut proc_status: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
        let mut needed = 0u32;
        let q_ok = unsafe {
            QueryServiceStatusEx(
                svc,
                SC_STATUS_PROCESS_INFO,
                &mut proc_status as *mut _ as *mut u8,
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        };
        if q_ok == 0 || proc_status.dwCurrentState == SERVICE_STOPPED {
            break;
        }
        thread::sleep(Duration::from_millis(150));
    }
    Ok(())
}

fn wait_for_state(expected: ServiceStatusKind, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if query_service_status() == expected {
            break;
        }
        thread::sleep(Duration::from_millis(150));
    }
}

static SERVICE_STOP_SIGNAL: OnceLock<Arc<AtomicBool>> = OnceLock::new();
static SERVICE_STATUS_HANDLE: AtomicIsize = AtomicIsize::new(0);

/// Windows SCM 服务宿主入口（`--service-run`）：在 Session 0 以 `LocalSystem` 全权限运行采集器，不初始化任何 GUI。
pub fn run_windows_service_dispatcher() -> Result<()> {
    let mut svc_name = to_wide_nul(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: svc_name.as_mut_ptr(),
            lpServiceProc: Some(service_main_entry),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];

    let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if ok == 0 {
        bail!(
            "StartServiceCtrlDispatcherW 启动失败 (错误码 {})",
            unsafe { GetLastError() }
        );
    }
    Ok(())
}

unsafe extern "system" fn service_main_entry(_argc: u32, _argv: *mut *mut u16) {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let _ = SERVICE_STOP_SIGNAL.set(stop_flag.clone());

    let svc_name = to_wide_nul(SERVICE_NAME);
    let handle = unsafe {
        RegisterServiceCtrlHandlerExW(svc_name.as_ptr(), Some(service_ctrl_handler), null_mut())
    };
    if handle.is_null() {
        return;
    }
    SERVICE_STATUS_HANDLE.store(handle as isize, Ordering::SeqCst);
    report_scm_status(SERVICE_START_PENDING, 0);

    let (initial_settings, _) = load_settings();
    let shared_settings = Arc::new(RwLock::new(initial_settings));
    let telemetry = Arc::new(RwLock::new(CollectorTelemetry::default()));
    let push_enabled = Arc::new(AtomicBool::new(true));

    let worker = spawn_collector_worker(
        shared_settings.clone(),
        telemetry,
        push_enabled,
        stop_flag.clone(),
    );

    report_scm_status(SERVICE_RUNNING, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN);

    // 每 5 秒热重载一次 C:\ProgramData\ClashEyeAgent\agent.toml，用户在 GUI 修改保存后无需重启服务即可生效。
    let mut reload_ticks = 0u32;
    while !stop_flag.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(500));
        reload_ticks += 1;
        if reload_ticks % 10 == 0 {
            let (latest, _) = load_settings();
            if let Ok(mut guard) = shared_settings.write()
                && *guard != latest
            {
                *guard = latest;
            }
        }
    }

    report_scm_status(SERVICE_STOP_PENDING, 0);
    let _ = worker.join();
    report_scm_status(SERVICE_STOPPED, 0);
}

unsafe extern "system" fn service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report_scm_status(SERVICE_STOP_PENDING, 0);
            if let Some(flag) = SERVICE_STOP_SIGNAL.get() {
                flag.store(true, Ordering::SeqCst);
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => NO_ERROR,
    }
}

fn report_scm_status(current_state: u32, controls_accepted: u32) {
    let raw_handle = SERVICE_STATUS_HANDLE.load(Ordering::SeqCst);
    if raw_handle == 0 {
        return;
    }
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: current_state,
        dwControlsAccepted: controls_accepted,
        dwWin32ExitCode: NO_ERROR,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 3000,
    };
    unsafe {
        let _ = SetServiceStatus(raw_handle as *mut c_void, &status);
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    wide
}
