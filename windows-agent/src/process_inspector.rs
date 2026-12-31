use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
    TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
const MAX_CACHE_ENTRIES: usize = 4096;
const SNAPSHOT_REFRESH_INTERVAL: Duration = Duration::from_millis(1500);
const MAX_CMDLINE_CHARS: usize = 420;

type NtQueryInformationProcessFn = unsafe extern "system" fn(
    process_handle: HANDLE,
    process_information_class: u32,
    process_information: *mut c_void,
    process_information_length: u32,
    return_length: *mut u32,
) -> i32;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[derive(Debug, Clone)]
struct TreeEntry {
    exe_name: String,
    parent_pid: u32,
}

/// 单个本地进程的完整安全取证画像。
#[derive(Debug, Clone)]
pub struct ProcessForensics {
    /// 用于列表展示与 `connection_logs.process_name` 存储的精炼标识（如 `python.exe · sync.py`）。
    pub display_name: String,
    /// 可执行文件完整路径。
    pub exe_path: String,
    /// 完整启动命令行（已去除首尾空白并安全截断）。
    pub command_line: String,
    /// 父进程唤醒链（如 `svchost.exe → cmd.exe → python.exe`）。
    pub parent_chain: String,
    /// 是否属于脚本解释器或系统宿主进程（Python / Node / PowerShell / CMD / Rundll32 等）。
    pub is_interpreter: bool,
    /// 多行完整取证文本，写入 `connection_logs.process_path` 供 Web 悬浮提示卡与取证抽屉直接展示。
    pub forensic_report: String,
}

/// 带 `(PID, CreationTime)` 防复用缓存与进程树快照的轻量取证解析器。
pub struct ProcessInspector {
    cache: HashMap<(u32, u64), ProcessForensics>,
    tree_map: HashMap<u32, TreeEntry>,
    last_tree_refresh: Option<Instant>,
}

impl Default for ProcessInspector {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessInspector {
    pub fn new() -> Self {
        Self {
            cache: HashMap::with_capacity(256),
            tree_map: HashMap::with_capacity(256),
            last_tree_refresh: None,
        }
    }

    /// 按 PID 解析进程的完整取证信息：命中 `(PID, CreationTime)` 缓存时零额外系统调用。
    pub fn inspect_pid(&mut self, pid: u32) -> Option<ProcessForensics> {
        if pid == 0 {
            return None;
        }
        if pid == 4 {
            return Some(ProcessForensics {
                display_name: "System".to_string(),
                exe_path: "NT Kernel & System".to_string(),
                command_line: String::new(),
                parent_chain: String::new(),
                is_interpreter: false,
                forensic_report: "进程: System (PID 4)\n路径: NT Kernel & System".to_string(),
            });
        }

        self.refresh_tree_if_needed();

        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            // 极少数受保护系统进程（如 PPL 反病毒服务）无法打开句柄时，从 Toolhelp 快照回退进程名。
            let fallback_entry = self.tree_map.get(&pid)?;
            let parent_chain = self.build_parent_chain(pid);
            let mut lines = vec![format!("进程: {} (PID {pid})", fallback_entry.exe_name)];
            if !parent_chain.is_empty() {
                lines.push(format!("父链: {parent_chain}"));
            }
            return Some(ProcessForensics {
                display_name: fallback_entry.exe_name.clone(),
                exe_path: String::new(),
                command_line: String::new(),
                parent_chain,
                is_interpreter: is_interpreter_exe(&fallback_entry.exe_name),
                forensic_report: lines.join("\n"),
            });
        }

        let creation_key = query_creation_time(handle).unwrap_or(0);
        if creation_key != 0
            && let Some(cached) = self.cache.get(&(pid, creation_key))
        {
            unsafe {
                CloseHandle(handle);
            }
            return Some(cached.clone());
        }

        let exe_path = query_exe_path(handle).unwrap_or_default();
        let raw_cmdline = query_process_command_line(handle).unwrap_or_default();
        unsafe {
            CloseHandle(handle);
        }

        let exe_name = if !exe_path.is_empty() {
            Path::new(&exe_path)
                .file_name()
                .and_then(|os| os.to_str())
                .unwrap_or(&exe_path)
                .to_string()
        } else if let Some(entry) = self.tree_map.get(&pid) {
            entry.exe_name.clone()
        } else {
            format!("pid-{pid}")
        };

        let command_line = truncate_clean(&raw_cmdline, MAX_CMDLINE_CHARS);
        let is_interpreter = is_interpreter_exe(&exe_name);
        let display_name = if is_interpreter {
            match extract_interpreter_target(&exe_name, &raw_cmdline) {
                Some(target) => format!("{exe_name} · {target}"),
                None => exe_name.clone(),
            }
        } else {
            exe_name.clone()
        };

        let parent_chain = self.build_parent_chain(pid);
        let forensic_report = build_forensic_report(
            pid,
            &exe_name,
            &exe_path,
            &command_line,
            &parent_chain,
        );

        let info = ProcessForensics {
            display_name,
            exe_path,
            command_line,
            parent_chain,
            is_interpreter,
            forensic_report,
        };

        if creation_key != 0 {
            if self.cache.len() >= MAX_CACHE_ENTRIES {
                self.cache.clear();
            }
            self.cache.insert((pid, creation_key), info.clone());
        }

        Some(info)
    }

    fn refresh_tree_if_needed(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last_tree_refresh
            && now.saturating_duration_since(last) < SNAPSHOT_REFRESH_INTERVAL
        {
            return;
        }
        self.last_tree_refresh = Some(now);

        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return;
        }

        self.tree_map.clear();
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;

        let mut has_row = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;
        while has_row {
            let name = utf16_nul_to_string(&entry.szExeFile);
            if !name.is_empty() {
                self.tree_map.insert(
                    entry.th32ProcessID,
                    TreeEntry {
                        exe_name: name,
                        parent_pid: entry.th32ParentProcessID,
                    },
                );
            }
            has_row = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
        }

        unsafe {
            CloseHandle(snapshot);
        }
    }

    fn build_parent_chain(&self, pid: u32) -> String {
        let mut chain = Vec::with_capacity(4);
        let mut current_pid = pid;

        for _ in 0..4 {
            let Some(node) = self.tree_map.get(&current_pid) else {
                break;
            };
            if chain.is_empty() {
                chain.push(node.exe_name.clone());
            } else {
                chain.push(node.exe_name.clone());
            }
            let parent_pid = node.parent_pid;
            if parent_pid == 0 || parent_pid == current_pid {
                break;
            }
            // 防止异常循环引用
            if parent_pid == pid {
                break;
            }
            current_pid = parent_pid;
        }

        if chain.len() <= 1 {
            return String::new();
        }
        chain.reverse();
        chain.join(" → ")
    }
}

fn build_forensic_report(
    pid: u32,
    exe_name: &str,
    exe_path: &str,
    command_line: &str,
    parent_chain: &str,
) -> String {
    let mut lines = Vec::with_capacity(4);
    if !exe_path.is_empty() {
        lines.push(format!("路径: {exe_path} (PID {pid})"));
    } else {
        lines.push(format!("进程: {exe_name} (PID {pid})"));
    }
    if !command_line.is_empty() && !command_line_is_trivial(exe_path, exe_name, command_line) {
        lines.push(format!("命令: {command_line}"));
    }
    if !parent_chain.is_empty() {
        lines.push(format!("父链: {parent_chain}"));
    }
    lines.join("\n")
}

fn command_line_is_trivial(exe_path: &str, exe_name: &str, command_line: &str) -> bool {
    let trimmed = command_line.trim().trim_matches('"').trim();
    trimmed.eq_ignore_ascii_case(exe_path) || trimmed.eq_ignore_ascii_case(exe_name)
}

/// 判断是否为脚本解释器或常被木马借用的系统宿主进程（LOLBins / 脚本运行时）。
pub fn is_interpreter_exe(exe_name: &str) -> bool {
    let stem = exe_name
        .trim()
        .strip_suffix(".exe")
        .or_else(|| exe_name.trim().strip_suffix(".EXE"))
        .unwrap_or(exe_name.trim())
        .to_ascii_lowercase();

    matches!(
        stem.as_str(),
        "python"
            | "pythonw"
            | "python3"
            | "py"
            | "node"
            | "bun"
            | "deno"
            | "powershell"
            | "pwsh"
            | "cmd"
            | "wscript"
            | "cscript"
            | "mshta"
            | "rundll32"
            | "regsvr32"
            | "java"
            | "javaw"
            | "ruby"
            | "php"
            | "perl"
    )
}

/// 从解释器完整命令行中提炼真实执行的脚本文件名、模块名或内联载荷标记（例如 `sync.py`、`-m http.client`、`-c <inline>`）。
pub fn extract_interpreter_target(exe_name: &str, raw_cmdline: &str) -> Option<String> {
    let tokens = split_windows_cmdline(raw_cmdline);
    if tokens.len() <= 1 {
        return None;
    }

    let lower_exe = exe_name.to_ascii_lowercase();
    let args = &tokens[1..];
    let mut ix = 0usize;

    while ix < args.len() {
        let arg = args[ix].trim();
        if arg.is_empty() {
            ix += 1;
            continue;
        }

        // Python / Node / PowerShell 常见内联或模块参数识别
        if lower_exe.starts_with("python") || lower_exe == "py.exe" || lower_exe == "py" {
            if arg == "-c" {
                let snippet = args
                    .get(ix + 1)
                    .map(|code| summarize_inline_code(code))
                    .unwrap_or_else(|| "<inline>".to_string());
                return Some(format!("-c {snippet}"));
            }
            if arg == "-m" {
                if let Some(module_name) = args.get(ix + 1) {
                    return Some(format!("-m {}", truncate_clean(module_name, 36)));
                }
                return Some("-m".to_string());
            }
            if arg.starts_with('-') {
                // 带参选项（如 -W ignore / -X utf8）跳过其值
                if matches!(arg, "-W" | "-X" | "--check-hash-based-pycs") {
                    ix += 2;
                } else {
                    ix += 1;
                }
                continue;
            }
        } else if lower_exe.starts_with("powershell") || lower_exe.starts_with("pwsh") {
            let lower_arg = arg.to_ascii_lowercase();
            if matches!(
                lower_arg.as_str(),
                "-enc" | "-encodedcommand" | "/enc" | "/encodedcommand"
            ) {
                return Some("-EncodedCommand".to_string());
            }
            if matches!(lower_arg.as_str(), "-c" | "-command") {
                let snippet = args
                    .get(ix + 1)
                    .map(|code| summarize_inline_code(code))
                    .unwrap_or_else(|| "<command>".to_string());
                return Some(snippet);
            }
            if matches!(lower_arg.as_str(), "-f" | "-file") {
                if let Some(script_arg) = args.get(ix + 1) {
                    return Some(short_script_label(script_arg));
                }
            }
            if lower_arg.starts_with('-') {
                if matches!(
                    lower_arg.as_str(),
                    "-executionpolicy" | "-ep" | "-windowstyle" | "-w"
                ) {
                    ix += 2;
                } else {
                    ix += 1;
                }
                continue;
            }
        } else if lower_exe.starts_with("node") || lower_exe.starts_with("bun") || lower_exe.starts_with("deno") {
            if matches!(arg, "-e" | "--eval" | "-p" | "--print") {
                let snippet = args
                    .get(ix + 1)
                    .map(|code| summarize_inline_code(code))
                    .unwrap_or_else(|| "<eval>".to_string());
                return Some(format!("{arg} {snippet}"));
            }
            if arg.starts_with('-') {
                if matches!(arg, "-r" | "--require" | "--import" | "--loader") {
                    ix += 2;
                } else {
                    ix += 1;
                }
                continue;
            }
        } else if lower_exe.starts_with("cmd") {
            let lower_arg = arg.to_ascii_lowercase();
            if matches!(lower_arg.as_str(), "/c" | "/k") {
                if let Some(cmd_body) = args.get(ix + 1) {
                    return Some(short_script_label(cmd_body));
                }
            }
            if lower_arg.starts_with('/') {
                ix += 1;
                continue;
            }
        } else if arg.starts_with('-') {
            if arg == "-jar"
                && let Some(jar_file) = args.get(ix + 1)
            {
                return Some(short_script_label(jar_file));
            }
            ix += 1;
            continue;
        }

        // 第一个非选项位置参数即为目标脚本文件 / DLL 入口
        return Some(short_script_label(arg));
    }

    None
}

fn short_script_label(raw_target: &str) -> String {
    let cleaned = raw_target.trim().trim_matches('"').trim_matches('\'');
    let without_entry = cleaned.split(',').next().unwrap_or(cleaned);
    let file_name = Path::new(without_entry)
        .file_name()
        .and_then(|os| os.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(cleaned);
    truncate_clean(file_name, 42)
}

fn summarize_inline_code(raw_code: &str) -> String {
    let single_line = raw_code
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    truncate_clean(&single_line, 32)
}

fn truncate_clean(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// 按 Windows `CommandLineToArgvW` 引号规则切分命令行参数，保留带空格的脚本完整路径。
pub fn split_windows_cmdline(cmdline: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let chars: Vec<char> = cmdline.chars().collect();
    let mut ix = 0usize;

    while ix < chars.len() {
        let ch = chars[ix];
        if ch == '"' {
            in_quotes = !in_quotes;
            ix += 1;
            continue;
        }
        if ch.is_whitespace() && !in_quotes {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            while ix < chars.len() && chars[ix].is_whitespace() {
                ix += 1;
            }
            continue;
        }
        current.push(ch);
        ix += 1;
    }

    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn query_creation_time(handle: HANDLE) -> Option<u64> {
    let mut creation = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = creation;
    let mut kernel = creation;
    let mut user = creation;
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    if ok == 0 {
        return None;
    }
    Some(((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64))
}

fn query_exe_path(handle: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
    if ok == 0 || size == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..size as usize]))
}

/// 通过 `NtQueryInformationProcess(ProcessCommandLineInformation = 60)` 免 `PROCESS_VM_READ` 安全读取目标进程完整启动命令行。
fn query_process_command_line(handle: HANDLE) -> Option<String> {
    static NT_QUERY_FN: OnceLock<Option<NtQueryInformationProcessFn>> = OnceLock::new();
    let query_fn = (*NT_QUERY_FN.get_or_init(|| unsafe {
        let ntdll_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let module = GetModuleHandleW(ntdll_name.as_ptr());
        if module.is_null() {
            return None;
        }
        let proc_addr = GetProcAddress(module, c"NtQueryInformationProcess".as_ptr() as *const u8)?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            NtQueryInformationProcessFn,
        >(proc_addr))
    }))?;

    let mut needed_len = 0u32;
    let _ = unsafe {
        query_fn(
            handle,
            PROCESS_COMMAND_LINE_INFORMATION,
            null_mut(),
            0,
            &mut needed_len,
        )
    };
    if needed_len == 0 || needed_len > 65_536 {
        return None;
    }

    let mut buffer = vec![0u8; needed_len as usize];
    let status = unsafe {
        query_fn(
            handle,
            PROCESS_COMMAND_LINE_INFORMATION,
            buffer.as_mut_ptr() as *mut c_void,
            needed_len,
            &mut needed_len,
        )
    };
    if status < 0 || buffer.len() < size_of::<UnicodeString>() {
        return None;
    }

    let uni = unsafe { &*(buffer.as_ptr() as *const UnicodeString) };
    if uni.length == 0 || uni.buffer.is_null() {
        return None;
    }
    let u16_count = (uni.length as usize) / 2;
    let slice = unsafe { std::slice::from_raw_parts(uni.buffer as *const u16, u16_count) };
    let text = String::from_utf16_lossy(slice).trim().to_string();
    if text.is_empty() {
        let _ = null::<c_void>();
        None
    } else {
        Some(text)
    }
}

fn utf16_nul_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&ch| ch == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_python_script_module_and_inline_targets() {
        assert_eq!(
            extract_interpreter_target(
                "pythonw.exe",
                r#""C:\Program Files\Python312\pythonw.exe" -u "C:\Users\MeeSii\AppData\Roaming\Updater\sync_beacon.py" --silent"#
            ),
            Some("sync_beacon.py".to_string())
        );

        assert_eq!(
            extract_interpreter_target("python.exe", "python.exe -m http.client 8080"),
            Some("-m http.client".to_string())
        );

        let inline = extract_interpreter_target(
            "python.exe",
            r#"python -c "import urllib.request; urllib.request.urlopen('https://example.com')""#,
        )
        .expect("应提取 -c 内联代码摘要");
        assert!(inline.starts_with("-c import urllib.request;"));

        assert_eq!(
            extract_interpreter_target(
                "powershell.exe",
                "powershell.exe -NoProfile -WindowStyle Hidden -EncodedCommand SQBFAFgA"
            ),
            Some("-EncodedCommand".to_string())
        );
    }
}
