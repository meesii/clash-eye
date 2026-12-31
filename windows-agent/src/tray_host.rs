use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::thread;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, HWND_MESSAGE, IMAGE_ICON, LR_DEFAULTSIZE,
    LR_SHARED, LoadIconW, LoadImageW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_DESTROY,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, IDI_APPLICATION,
};

use crate::service_control::{ServiceStatusKind, query_service_status};

const WM_TRAY_CALLBACK: u32 = WM_APP + 42;
const WM_TRAY_SHUTDOWN: u32 = WM_APP + 43;
const TRAY_ICON_UID: u32 = 1001;
const EMBEDDED_ICON_RES_ID: usize = 1;

const MENU_CMD_OPEN_SETTINGS: usize = 2001;
const MENU_CMD_INSTALL_SVC: usize = 2002;
const MENU_CMD_RESTART_SVC: usize = 2003;
const MENU_CMD_STOP_SVC: usize = 2004;
const MENU_CMD_UNINSTALL_SVC: usize = 2005;
const MENU_CMD_QUIT_TRAY: usize = 2006;

/// 系统托盘向 GPUI 主循环投递的用户交互指令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenWindow,
    InstallService,
    RestartService,
    StopService,
    UninstallService,
    QuitTray,
}

static TRAY_SENDER: OnceLock<Sender<TrayCommand>> = OnceLock::new();

/// 系统托盘句柄：在应用退出时销毁隐藏窗口并移除任务栏通知区域图标。
#[derive(Clone, Copy)]
pub struct TrayHandle {
    hwnd_raw: isize,
}

impl TrayHandle {
    pub fn shutdown(self) {
        if self.hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(self.hwnd_raw as HWND, WM_TRAY_SHUTDOWN, 0, 0);
            }
        }
    }
}

/// 启动原生 Win32 系统托盘图标与右键菜单线程（零额外 GUI 框架冲突）。
pub fn spawn_system_tray(tx: Sender<TrayCommand>) -> TrayHandle {
    let _ = TRAY_SENDER.set(tx);
    let (hwnd_tx, hwnd_rx) = std::sync::mpsc::sync_channel::<isize>(1);

    thread::spawn(move || unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide_nul("ClashEyeAgentTrayMsgWnd");

        let wnd_class = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(tray_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };
        let _ = RegisterClassW(&wnd_class);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            let _ = hwnd_tx.send(0);
            return;
        }
        let _ = hwnd_tx.send(hwnd as isize);

        let hicon = load_embedded_tray_icon(hinstance);
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_UID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = hicon;
        write_wide_fixed(&mut nid.szTip, "clash-eye 进程取证 Agent");

        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyWindow(hwnd);
    });

    let hwnd_raw = hwnd_rx.recv().unwrap_or(0);
    TrayHandle { hwnd_raw }
}

unsafe fn load_embedded_tray_icon(hinstance: *mut std::ffi::c_void) -> *mut std::ffi::c_void {
    let icon = unsafe {
        LoadImageW(
            hinstance,
            EMBEDDED_ICON_RES_ID as *const u16,
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
    };
    if !icon.is_null() {
        return icon;
    }
    unsafe { LoadIconW(null_mut(), IDI_APPLICATION) }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY_CALLBACK => {
            let mouse_msg = (lparam as u32) & 0xFFFF;
            match mouse_msg {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                    send_tray_cmd(TrayCommand::OpenWindow);
                }
                WM_RBUTTONUP => unsafe {
                    show_tray_context_menu(hwnd);
                },
                _ => {}
            }
            0
        }
        WM_TRAY_SHUTDOWN => unsafe {
            PostQuitMessage(0);
            0
        },
        WM_DESTROY => unsafe {
            PostQuitMessage(0);
            0
        },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn show_tray_context_menu(hwnd: HWND) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }

    let svc_status = query_service_status();
    let status_label = match svc_status {
        ServiceStatusKind::Running => "后台服务：运行中 (SYSTEM)",
        ServiceStatusKind::Stopped => "后台服务：已停止",
        ServiceStatusKind::Transitioning => "后台服务：状态切换中",
        ServiceStatusKind::NotInstalled => "后台服务：未安装",
    };

    unsafe {
        let lbl_open = to_wide_nul("打开配置与嗅探窗口");
        let lbl_status = to_wide_nul(status_label);
        let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_OPEN_SETTINGS, lbl_open.as_ptr());
        let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, lbl_status.as_ptr());
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, null());

        match svc_status {
            ServiceStatusKind::NotInstalled => {
                let lbl_install = to_wide_nul("安装并启动后台服务");
                let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_INSTALL_SVC, lbl_install.as_ptr());
            }
            ServiceStatusKind::Stopped => {
                let lbl_start = to_wide_nul("启动后台服务");
                let lbl_uninst = to_wide_nul("卸载后台服务");
                let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_RESTART_SVC, lbl_start.as_ptr());
                let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_UNINSTALL_SVC, lbl_uninst.as_ptr());
            }
            ServiceStatusKind::Running | ServiceStatusKind::Transitioning => {
                let lbl_restart = to_wide_nul("重启后台服务");
                let lbl_stop = to_wide_nul("停止后台服务");
                let lbl_uninst = to_wide_nul("卸载后台服务");
                let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_RESTART_SVC, lbl_restart.as_ptr());
                let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_STOP_SVC, lbl_stop.as_ptr());
                let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_UNINSTALL_SVC, lbl_uninst.as_ptr());
            }
        }

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let lbl_quit = to_wide_nul("退出托盘程序");
        let _ = AppendMenuW(menu, MF_STRING, MENU_CMD_QUIT_TRAY, lbl_quit.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        ) as usize;
        let _ = PostMessageW(hwnd, WM_NULL, 0, 0);
        let _ = DestroyMenu(menu);

        match cmd {
            MENU_CMD_OPEN_SETTINGS => send_tray_cmd(TrayCommand::OpenWindow),
            MENU_CMD_INSTALL_SVC => send_tray_cmd(TrayCommand::InstallService),
            MENU_CMD_RESTART_SVC => send_tray_cmd(TrayCommand::RestartService),
            MENU_CMD_STOP_SVC => send_tray_cmd(TrayCommand::StopService),
            MENU_CMD_UNINSTALL_SVC => send_tray_cmd(TrayCommand::UninstallService),
            MENU_CMD_QUIT_TRAY => send_tray_cmd(TrayCommand::QuitTray),
            _ => {}
        }
    }
}

fn send_tray_cmd(cmd: TrayCommand) {
    if let Some(tx) = TRAY_SENDER.get() {
        let _ = tx.send(cmd);
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    wide
}

fn write_wide_fixed(target: &mut [u16], text: &str) {
    target.fill(0);
    for (ix, code) in text.encode_utf16().take(target.len().saturating_sub(1)).enumerate() {
        target[ix] = code;
    }
}
