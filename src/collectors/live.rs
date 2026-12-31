//! Live Windows readers. Query-only rights (PROCESS_QUERY_LIMITED_INFORMATION) everywhere here.
use super::{filetime, parse_cpu_sets, wide_to_string, CpuSet};
use std::collections::HashMap;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::SystemInformation::GetSystemCpuSetInformation;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, GetSystemTimes, OpenProcess, QueryFullProcessImageNameW,
    IO_COUNTERS, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsHungAppWindow};

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub exe: String,
}

fn null(h: HANDLE) -> bool {
    h as isize == 0 || h as isize == -1
}

pub fn processes() -> Vec<Proc> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if null(snap) {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                out.push(Proc { pid: e.th32ProcessID, ppid: e.th32ParentProcessID, exe: wide_to_string(&e.szExeFile) });
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub cpu_100ns: u64,
    pub working_set: u64,
    pub write_bytes: u64,
    /// creation time (100 ns)
    pub created: u64,
    /// read and write operations so far
    pub io_ops: u64,
    /// memory only this process uses (its commit charge)
    pub private: u64,
}

fn ft(f: &FILETIME) -> u64 {
    filetime(f.dwLowDateTime, f.dwHighDateTime)
}

unsafe fn usage_of(h: HANDLE) -> Option<Usage> {
    let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
        (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
    if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) == 0 {
        return None;
    }
    let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
    m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    K32GetProcessMemoryInfo(h, &mut m, m.cb);
    let mut io: IO_COUNTERS = std::mem::zeroed();
    GetProcessIoCounters(h, &mut io);
    Some(Usage {
        cpu_100ns: ft(&k) + ft(&u),
        working_set: m.WorkingSetSize as u64,
        write_bytes: io.WriteTransferCount,
        created: ft(&c),
        io_ops: io.ReadOperationCount + io.WriteOperationCount,
        private: m.PagefileUsage as u64,
    })
}

pub fn usage(pid: u32) -> Option<Usage> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return None;
        }
        let r = usage_of(h);
        CloseHandle(h);
        r
    }
}

pub fn self_usage() -> Option<Usage> {
    unsafe { usage_of(GetCurrentProcess()) }
}

/// (idle, kernel+user) in 100 ns; kernel time includes idle.
pub fn system_times() -> Option<(u64, u64)> {
    unsafe {
        let (mut i, mut k, mut u): (FILETIME, FILETIME, FILETIME) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
        if GetSystemTimes(&mut i, &mut k, &mut u) == 0 {
            return None;
        }
        Some((ft(&i), ft(&k) + ft(&u)))
    }
}

/// The app in front, and whether it responds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Front {
    /// 0: none, or Windows does not say which app is behind its stand-in window
    pub pid: u32,
    /// Its window has not answered for 5 s, by Windows' own count.
    pub stuck: bool,
}
/// Class of the stand-in Windows (dwm.exe) shows for a window that does not respond.
const STAND_IN: &str = "Ghost";
/// Nothing here sends the window a message, so a stuck one never holds this up.
pub fn front() -> Front {
    front_of(unsafe { GetForegroundWindow() })
}
fn front_of(w: HWND) -> Front {
    let hung = |w: HWND| unsafe { IsHungAppWindow(w) != 0 };
    read_front(&class_of(w), hung(w) || hung(app_window(w)), window_app(w), || window_app(behind(w)))
}
/// Of a stand-in the app is the one behind it. Every other window is itself, whatever owns it: the desktop's own windows
/// (Alt+Tab, Task View, dwm.exe's) respond, so nothing is told of them.
fn read_front(class: &str, hung: bool, owner: u32, behind: impl FnOnce() -> u32) -> Front {
    // (an app may call a window of its own Ghost: Windows' stand-ins always count as stuck)
    if class == STAND_IN && hung { Front { pid: behind(), stuck: true } } else { Front { pid: owner, stuck: hung && owner != 0 } }
}
/// The stuck window behind a stand-in; null when Windows does not say (the call is in no header, so it may be missing).
fn behind(w: HWND) -> HWND {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    type Real = unsafe extern "system" fn(HWND) -> HWND;
    static F: std::sync::OnceLock<Option<Real>> = std::sync::OnceLock::new();
    let f = F.get_or_init(|| unsafe {
        let dll: Vec<u16> = "user32.dll".encode_utf16().chain(Some(0)).collect();
        GetProcAddress(GetModuleHandleW(dll.as_ptr()), c"HungWindowFromGhostWindow".as_ptr() as *const u8).map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, Real>(f))
    });
    f.map_or(std::ptr::null_mut(), |f| unsafe { f(w) })
}
fn class_of(w: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW(w, buf.as_mut_ptr(), buf.len() as i32) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// The process of the app a window shows. The frame of a Microsoft Store app belongs to ApplicationFrameHost.exe; the app
/// itself owns the core window inside it.
fn window_app(w: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(app_window(w), &mut pid) };
    pid
}
/// The app's own window in the frame of a Store app; any other window, and a frame that is still empty, is itself.
fn app_window(w: HWND) -> HWND {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let class: Vec<u16> = "Windows.UI.Core.CoreWindow".encode_utf16().chain(Some(0)).collect();
    unsafe {
        if class_of(w) == "ApplicationFrameWindow" {
            let core = FindWindowExW(w, std::ptr::null_mut(), class.as_ptr(), std::ptr::null());
            if !core.is_null() {
                return core;
            }
        }
        w
    }
}

/// The foreground window covers its whole monitor (exclusive fullscreen or borderless): the
/// game-detection evidence "fullscreen in front". The desktop and shell windows never count.
pub fn foreground_fullscreen() -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetDesktopWindow, GetShellWindow, GetWindowRect};
    unsafe {
        let w = GetForegroundWindow();
        if w.is_null() || w == GetDesktopWindow() || w == GetShellWindow() {
            return false;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(w, &mut r) == 0 {
            return false;
        }
        let m = MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if m.is_null() || GetMonitorInfoW(m, &mut mi) == 0 {
            return false;
        }
        let mr = mi.rcMonitor;
        r.left <= mr.left && r.top <= mr.top && r.right >= mr.right && r.bottom >= mr.bottom
    }
}

/// AC power (unknown = AC, desktops report 255 or 1).
pub fn on_ac() -> bool {
    unsafe {
        let mut s: SYSTEM_POWER_STATUS = std::mem::zeroed();
        GetSystemPowerStatus(&mut s) == 0 || s.ACLineStatus != 0
    }
}

pub fn session_of(pid: u32) -> Option<u32> {
    let mut s = 0u32;
    unsafe { (ProcessIdToSessionId(pid, &mut s) != 0).then_some(s) }
}

/// A probe over ssh can start its dummies only in the services' session: those named in PACELINE_PROBE_SESSION count as
/// the owner's. A shipped build knows nothing of it.
#[cfg(feature = "probe-faults")]
pub fn told_session(exe: &str, session: u32) -> u32 {
    if std::env::var("PACELINE_PROBE_SESSION").is_ok_and(|x| !x.is_empty() && exe.starts_with(&x)) { 1 } else { session }
}
#[cfg(not(feature = "probe-faults"))]
pub fn told_session(_exe: &str, session: u32) -> u32 {
    session
}

/// (exe file name, creation time in 100 ns) with query-only rights. Undo and replay compare
/// this with the journal entry before they write (a reused pid is another process).
pub fn identity(pid: u32) -> Option<(String, u64)> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return None;
        }
        let id = handle_identity(h);
        CloseHandle(h);
        id.map(|(path, c)| (exe_name(&path), c))
    }
}

/// File name of a full exe path.
pub fn exe_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

/// (full exe path, creation time in 100 ns) read on an OPEN handle: the actuator verifies the
/// identity on the very handle it then writes through, never by a second open.
///
/// # Safety
/// `h` must be a live process handle with at least PROCESS_QUERY_LIMITED_INFORMATION.
pub unsafe fn handle_identity(h: HANDLE) -> Option<(String, u64)> {
    let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) =
        (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
    if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) == 0 {
        return None;
    }
    Some((String::from_utf16_lossy(&buf[..n as usize]), ft(&c)))
}

thread_local! {
    /// Every access right query_check asked OpenProcess for on this thread (the test
    /// reads the mask the target check really requests, not a counter it never touches).
    static QUERY_ACCESS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
/// The OR of every access mask query_check requested on this thread.
pub fn query_access() -> u32 {
    QUERY_ACCESS.with(|c| c.get())
}

/// Target check with QUERY rights only (shadow and live alike): the process opens
/// with PROCESS_QUERY_LIMITED_INFORMATION, and its exe is on no built-in list and has no
/// anti-cheat install marker next to it. Write rights are requested only by the actuator at the
/// moment of a live action. Err = why it is refused.
pub fn query_check(pid: u32) -> Result<String, String> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION;
    QUERY_ACCESS.with(|c| c.set(c.get() | access));
    let path = unsafe {
        let h = OpenProcess(access, 0, pid);
        if null(h) {
            return Err(format!("pid {pid}: not openable even with query rights (protected or gone)"));
        }
        let id = handle_identity(h);
        CloseHandle(h);
        id.ok_or_else(|| format!("pid {pid}: identity unreadable"))?.0
    };
    match crate::safety::ac_guard_now(&path) {
        Some(why) => Err(why),
        None => Ok(path),
    }
}

/// Kernel anti-cheat services/drivers (safety::KERNEL_AC_SERVICES) installed on this PC, and
/// those running now: (installed, running). Service manager, query-status rights only.
pub fn kernel_ac() -> (Vec<String>, Vec<String>) {
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
        SERVICE_STATUS,
    };
    let (mut installed, mut out) = (vec![], vec![]);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm as isize == 0 {
            return (installed, out);
        }
        for name in crate::safety::KERNEL_AC_SERVICES {
            let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let s = OpenServiceW(scm, w.as_ptr(), SERVICE_QUERY_STATUS);
            if s as isize == 0 {
                continue;
            }
            installed.push(name.to_string());
            let mut st: SERVICE_STATUS = std::mem::zeroed();
            if QueryServiceStatus(s, &mut st) != 0 && st.dwCurrentState == SERVICE_RUNNING {
                out.push(name.to_string());
            }
            CloseServiceHandle(s);
        }
        CloseServiceHandle(scm);
    }
    (installed, out)
}

/// Whether a pid still runs, for closing journal rows of exited processes: Some(0) =
/// confirmed gone (no such pid, or the process has exited and only a handle keeps it), Some(t) =
/// running with creation time t, None = unknown (access denied or any other failure). Unknown
/// never counts as gone, so a failed query can never close a row whose change is still applied.
pub fn liveness(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_INVALID_PARAMETER};
    use windows_sys::Win32::System::Threading::GetExitCodeProcess;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return if GetLastError() == ERROR_INVALID_PARAMETER { Some(0) } else { None };
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        let id = if ok && code != 259 { Some(0) } else if ok { handle_identity(h).map(|x| x.1) } else { None };
        CloseHandle(h);
        id
    }
}
/// Creation time of a pid (0 = unknown).
pub fn created(pid: u32) -> u64 {
    identity(pid).map(|x| x.1).unwrap_or(0)
}

/// The user SID of a process (raw bytes), query-only rights. Same user = same SID, never the
/// same session id (a runas process in our session is another user).
pub fn user_sid(pid: u32) -> Option<Vec<u8>> {
    use windows_sys::Win32::Security::{GetLengthSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return None;
        }
        let mut tok: HANDLE = std::mem::zeroed();
        let ok = OpenProcessToken(h, TOKEN_QUERY, &mut tok) != 0;
        CloseHandle(h);
        if !ok {
            return None;
        }
        let mut buf = vec![0u64; 64];
        let mut len = 0u32;
        let ok = GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut len) != 0;
        CloseHandle(tok);
        if !ok {
            return None;
        }
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let sid = tu.User.Sid;
        let n = GetLengthSid(sid) as usize;
        if n == 0 || n > 68 {
            return None;
        }
        Some(std::slice::from_raw_parts(sid as *const u8, n).to_vec())
    }
}

/// Windows lets this process send input to every window and read it there (the UIAccess flag of its token): on-screen
/// keyboards, text input, screen readers, AutoHotkey started with UI access. Query rights only.
pub fn ui_access(pid: u32) -> bool {
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUIAccess, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::OpenProcessToken;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return false;
        }
        let mut tok: HANDLE = std::mem::zeroed();
        let ok = OpenProcessToken(h, TOKEN_QUERY, &mut tok) != 0;
        CloseHandle(h);
        if !ok {
            return false;
        }
        let (mut on, mut len) = (0u32, 0u32);
        let ok = GetTokenInformation(tok, TokenUIAccess, &mut on as *mut u32 as *mut c_void, 4, &mut len) != 0;
        CloseHandle(tok);
        ok && on != 0
    }
}

/// May this program change that process, as the actuator would open it (actuate::WRITE_ACCESS)? Read from the process's own
/// access list, so nothing is opened for write: one that runs as administrator or as another user says no, and mostly lets
/// its path be read all the same. None: it is gone, or Windows does not say.
pub fn may_change(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::System::Threading::OpenProcessToken;
    const READ_CONTROL: u32 = 0x0002_0000;
    // this program's own token, as the check wants it (0: not to be had)
    static ME: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    unsafe {
        let me = *ME.get_or_init(|| {
            let (mut t, mut d): (HANDLE, HANDLE) = std::mem::zeroed();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut t) == 0 {
                return 0;
            }
            let ok = DuplicateToken(t, SecurityIdentification, &mut d) != 0;
            CloseHandle(t);
            if ok { d as usize } else { 0 }
        }) as HANDLE;
        if null(me) {
            return None;
        }
        let h = OpenProcess(READ_CONTROL, 0, pid);
        if null(h) {
            return (GetLastError() == ERROR_ACCESS_DENIED).then_some(false);
        }
        // (u64s: the list is aligned)
        let (mut sd, mut need) = (vec![0u64; 512], 0u32);
        let what = OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
        let read = GetKernelObjectSecurity(h, what, sd.as_mut_ptr() as *mut c_void, 4096, &mut need) != 0;
        CloseHandle(h);
        if !read {
            return None;
        }
        let map = GENERIC_MAPPING { GenericRead: 0, GenericWrite: 0, GenericExecute: 0, GenericAll: 0x001F_FFFF };
        let (mut set, mut len, mut got, mut yes) = ([0u64; 16], 128u32, 0u32, 0i32);
        let ok = AccessCheck(sd.as_mut_ptr() as *mut c_void, me, crate::actuate::WRITE_ACCESS, &map, set.as_mut_ptr() as *mut PRIVILEGE_SET, &mut len, &mut got, &mut yes) != 0;
        ok.then_some(yes != 0)
    }
}

/// Full command line of a process (query-only rights, ProcessCommandLineInformation = 60):
/// governor2 picks its job roots by a regex over the command line, never by exe name.
pub fn command_line(pid: u32) -> Option<String> {
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    use windows_sys::Win32::Foundation::UNICODE_STRING;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return None;
        }
        let mut buf = vec![0u64; 8200];
        let mut len = 0u32;
        let st = NtQueryInformationProcess(h, 60, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut len);
        CloseHandle(h);
        if st < 0 {
            return None;
        }
        let us = &*(buf.as_ptr() as *const UNICODE_STRING);
        if us.Buffer.is_null() || us.Length == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(us.Buffer, us.Length as usize / 2)))
    }
}


/// A program for the console (a shell, a script host, a build tool), not one made for windows of its own (an app, a game).
/// False when Windows does not say.
pub fn is_console(pid: u32) -> bool {
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return false;
        }
        // ProcessImageInformation = 37: SECTION_IMAGE_INFORMATION, 64 bytes, the subsystem at 32 (3: console)
        let (mut b, mut len) = ([0u32; 16], 0u32);
        let st = NtQueryInformationProcess(h, 37, b.as_mut_ptr() as *mut c_void, 64, &mut len);
        CloseHandle(h);
        st >= 0 && b[8] == 3
    }
}

/// The conhost.exe of the console a program runs in; 0 when it has none (started detached) or Windows does not say.
pub fn console_of(pid: u32) -> u32 {
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return 0;
        }
        // ProcessConsoleHostProcess = 49; the low two bits are flags
        let (mut v, mut len) = (0usize, 0u32);
        let st = NtQueryInformationProcess(h, 49, &mut v as *mut usize as *mut c_void, 8, &mut len);
        CloseHandle(h);
        if st >= 0 { v as u32 & !3 } else { 0 }
    }
}

/// The pipe ends each of these programs has open: (its end is the server's, the name; empty: a pipe without a name). One
/// that is not in the answer could not be read. Asks for more than query rights (a copy of the handles), so only for what
/// an ended job left behind and for a script that a hold would take with its jobs. A pipe that somebody waits at answers
/// no question until something comes: what its threads wait at tells (`blocked_at`), and such a pipe is "?". Should one be
/// asked all the same, each program has a thread of its own, all side by side, and after `wait` in all the answers that
/// are not there count as not read. (Such a thread and its copy end when the pipe does answer.)
pub fn pipes_of(pids: &[u32], wait: std::time::Duration) -> HashMap<u32, Vec<(bool, String)>> {
    let end = std::time::Instant::now() + wait;
    let (tx, rx) = std::sync::mpsc::channel();
    for &pid in pids {
        let tx = tx.clone();
        let _ = std::thread::Builder::new().name("pipes".into()).stack_size(128 * 1024).spawn(move || drop(tx.send((pid, read_pipes(pid)))));
    }
    drop(tx);
    let mut out = HashMap::new();
    while let Ok((pid, v)) = rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now())) {
        out.extend(v.map(|v| (pid, v)));
    }
    out
}
/// The handles at which threads of a program wait in the middle of a read, a write or a pipe request, and whether it is a
/// read. None: Windows tells of no thread what it waits at.
fn blocked_at(process: HANDLE) -> Option<HashMap<usize, bool>> {
    use windows_sys::Win32::System::Threading::{THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION};
    #[link(name = "ntdll")]
    extern "system" {
        fn NtGetNextThread(process: HANDLE, thread: HANDLE, access: u32, attributes: u32, flags: u32, next: *mut HANDLE) -> i32;
        fn NtQueryInformationThread(thread: HANDLE, class: i32, out: *mut c_void, len: u32, used: *mut u32) -> i32;
    }
    // the numbers of NtReadFile, NtWriteFile and NtFsControlFile, the same in Windows 10 and 11
    const CALLS: [u16; 3] = [6, 8, 0x39];
    let (mut out, mut told) = (HashMap::new(), false);
    unsafe {
        let mut t: HANDLE = std::mem::zeroed();
        loop {
            let mut next: HANDLE = std::mem::zeroed();
            let st = NtGetNextThread(process, t, THREAD_QUERY_INFORMATION | THREAD_GET_CONTEXT, 0, 0, &mut next);
            if !null(t) {
                CloseHandle(t);
            }
            if st < 0 {
                break;
            }
            t = next;
            // ThreadLastSystemCall = 21, only of a waiting thread: its first argument, the number of the call
            let mut call = [0usize; 2];
            if NtQueryInformationThread(t, 21, call.as_mut_ptr() as *mut c_void, 16, std::ptr::null_mut()) >= 0 {
                told = true;
                if CALLS.contains(&(call[1] as u16)) {
                    out.insert(call[0], call[1] as u16 == CALLS[0]);
                }
            }
        }
    }
    told.then_some(out)
}
fn read_pipes(pid: u32) -> Option<Vec<(bool, String)>> {
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
    use windows_sys::Win32::Storage::FileSystem::{FileNameInfo, GetFileInformationByHandleEx, GetFileType, FILE_TYPE_PIPE};
    use windows_sys::Win32::System::Pipes::{GetNamedPipeInfo, PIPE_SERVER_END};
    use windows_sys::Win32::System::Threading::{PROCESS_DUP_HANDLE, PROCESS_QUERY_INFORMATION};
    // the reading end of a pipe without a name: CreatePipe asks for these rights (and the Git shells for their own pipes),
    // CreateNamedPipe never does. A program mostly waits at it, and nobody can open it from outside
    const UNNAMED: u32 = 0x0012_0189;
    // the reading end of a named one that is its first instance; the Git shells wait for signals at such a one
    const FIRST_READER: u32 = 0x001A_0089;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_DUP_HANDLE, 0, pid);
        if null(h) {
            return None;
        }
        // ProcessHandleInformation = 51: the count, then 40 bytes each, the handle at 0, its rights at 24
        let (mut buf, mut st) = (Vec::<u64>::new(), 0);
        for size in [8 * 1024usize, 64 * 1024, 512 * 1024] {
            buf = vec![0; size];
            st = NtQueryInformationProcess(h, 51, buf.as_mut_ptr() as *mut c_void, (size * 8) as u32, std::ptr::null_mut());
            if st >= 0 {
                break;
            }
        }
        let mut out = (st >= 0).then(Vec::new);
        let blocked = blocked_at(h);
        let mut readers = 0;
        for x in buf[2..].chunks_exact(5).take(if st >= 0 { buf[0] as usize } else { 0 }) {
            let mut d: HANDLE = std::mem::zeroed();
            let rights = x[3] as u32;
            if rights == UNNAMED || blocked.is_none() && rights == FIRST_READER || DuplicateHandle(h, x[0] as usize as HANDLE, GetCurrentProcess(), &mut d, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
                continue;
            }
            let mut flags = 0u32;
            let pipe = GetFileType(d) == FILE_TYPE_PIPE;
            // a server that only writes may not ask what it is: no other end has the right to write and not that one
            let writer = rights & 0x0012_0196 == 0x0012_0116 && rights & 1 == 0;
            if let Some(reads) = blocked.as_ref().and_then(|b| b.get(&(x[0] as usize))).filter(|_| pipe) {
                if *reads && rights == FIRST_READER {
                    readers += 1;
                } else {
                    out.iter_mut().for_each(|v| v.push((true, "?".into())));
                }
            // (a socket is of this type too, and is no pipe)
            } else if pipe && (writer || GetNamedPipeInfo(d, &mut flags, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0) {
                // FILE_NAME_INFO: the length in bytes, then the name
                let mut name = [0u32; 200];
                let known = GetFileInformationByHandleEx(d, FileNameInfo, name.as_mut_ptr() as *mut c_void, 800) != 0;
                let text = std::slice::from_raw_parts(name.as_ptr().add(1) as *const u16, (name[0] as usize / 2).min(398));
                let text = if known { String::from_utf16_lossy(text) } else { "?".into() };
                out.iter_mut().for_each(|v| v.push((writer || flags & PIPE_SERVER_END != 0, text.clone())));
            }
            CloseHandle(d);
        }
        CloseHandle(h);
        // a Git shell has both ends of the one it waits for signals at, and the other end says its name
        let own = out.iter().flatten().any(|(server, name)| !server && name.ends_with("-sigwait")) as i32;
        out.iter_mut().for_each(|v| v.extend((own..readers).map(|_| (true, "?".to_string()))));
        out
    }
}

/// The memory priority of an open process, 5 (normal) when it cannot be read.
pub(crate) fn memory_priority(h: HANDLE) -> u32 {
    use windows_sys::Win32::System::Threading::{GetProcessInformation, ProcessMemoryPriority};
    let mut mem = 5u32;
    unsafe { GetProcessInformation(h, ProcessMemoryPriority, &mut mem as *mut u32 as *mut c_void, 4) };
    mem
}
/// (what is set on the process itself, whether it is on) of its power throttling, a bit each: 1 is the efficiency mode, 4 the
/// timer; (0, 0) = Windows decides.
pub(crate) fn throttling(h: HANDLE) -> Option<(u32, u32)> {
    use windows_sys::Win32::System::Threading::{GetProcessInformation, ProcessPowerThrottling};
    let mut v = [1u32, 0, 0];
    (unsafe { GetProcessInformation(h, ProcessPowerThrottling, v.as_mut_ptr() as *mut c_void, 12) } != 0).then_some((v[1], v[2]))
}
/// The efficiency mode of a process now, query-only rights: `actuate::eco_of`.
pub fn eco(pid: u32) -> Option<u32> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return None;
        }
        let v = throttling(h);
        CloseHandle(h);
        v.map(crate::actuate::eco_of)
    }
}
/// (priority class, I/O priority, memory priority) of a process now, query-only rights.
pub fn priorities(pid: u32) -> Option<(u32, u32, u32)> {
    use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
    use windows_sys::Win32::System::Threading::GetPriorityClass;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return None;
        }
        let (class, mut io, mut len) = (GetPriorityClass(h), 0u32, 0u32);
        let st = NtQueryInformationProcess(h, 33, &mut io as *mut u32 as *mut c_void, 4, &mut len);
        let mem = memory_priority(h);
        CloseHandle(h);
        (class != 0 && st >= 0).then_some((class, io, mem))
    }
}

/// RAM Windows can hand out at once (Task Manager's "Available"), MB.
pub fn free_ram_mb() -> Option<f64> {
    ram_mb().map(|m| m.0)
}
/// (that, all RAM), MB.
pub fn ram_mb() -> Option<(f64, f64)> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then_some((m.ullAvailPhys as f64 / 1_048_576.0, m.ullTotalPhys as f64 / 1_048_576.0))
    }
}

pub fn exe_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if null(h) {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

pub fn cpu_sets() -> Vec<CpuSet> {
    unsafe {
        let mut len = 0u32;
        GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut len, std::mem::zeroed(), 0);
        if len == 0 {
            return vec![];
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        if GetSystemCpuSetInformation(buf.as_mut_ptr() as *mut _, len, &mut len, std::mem::zeroed(), 0) == 0 {
            return vec![];
        }
        let bytes = std::slice::from_raw_parts(buf.as_ptr() as *const u8, len as usize);
        parse_cpu_sets(bytes)
    }
}

pub fn logical_cpus() -> u32 {
    std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1)
}

/// One process as the kernel lists it.
#[derive(Clone, Debug, Default)]
pub struct Snap {
    pub pid: u32,
    pub ppid: u32,
    pub created: u64,
    pub session: u32,
    pub exe: String,
    pub cpu_100ns: u64,
    pub bytes: u64,
    pub ops: u64,
    /// pages read back from disk (hard faults), in no I/O counter of the process
    pub faults: u32,
    /// RAM only this process uses, now
    pub private_ws: u64,
    pub working_set: u64,
    pub write_bytes: u64,
    /// its commit charge
    pub private: u64,
    /// its threads that can run and wait for a core
    pub ready: u32,
    /// paused: none of its threads runs, and one at least is suspended
    pub asleep: bool,
    /// files, events and other processes it has open
    pub handles: u32,
    pub threads: u32,
}
impl Snap {
    /// The same figures `usage` reads by opening the process.
    pub fn usage(&self) -> Usage {
        Usage { cpu_100ns: self.cpu_100ns, working_set: self.working_set, write_bytes: self.write_bytes, created: self.created, io_ops: self.ops, private: self.private }
    }
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: i32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
}

#[cfg(test)]
thread_local! {
    static SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// How often this thread read the list of all processes.
#[cfg(test)]
pub fn snapshots() -> usize {
    SNAPSHOTS.with(|c| c.get())
}
/// Every process with its CPU, disk, page-in and memory counters in ONE call (SystemProcessInformation): nothing is
/// opened, so it costs little with hundreds of processes and never waits for a disk. Empty when Windows refuses.
pub fn snapshot() -> Vec<Snap> {
    #[cfg(test)]
    SNAPSHOTS.with(|c| c.set(c.get() + 1));
    let mut out = Vec::new();
    let mut buf: Vec<u64> = vec![0; 96 * 1024];
    let mut need = 0u32;
    let mut st = -1;
    for _ in 0..4 {
        st = unsafe { NtQuerySystemInformation(5, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut need) };
        if st as u32 != 0xC000_0004 {
            break;
        }
        buf = vec![0; (need as usize + 65_536) / 8];
    }
    if st < 0 {
        return out;
    }
    let base = buf.as_ptr() as *const u8;
    let end = buf.len() * 8;
    let mut off = 0usize;
    while off + 256 <= end {
        // offsets of SYSTEM_PROCESS_INFORMATION, 64 bit
        let u64_at = |o: usize| unsafe { (base.add(off + o) as *const u64).read_unaligned() };
        let u32_at = |o: usize| unsafe { (base.add(off + o) as *const u32).read_unaligned() };
        let (len, name) = (u32_at(56) as usize & 0xFFFF, u64_at(64) as usize);
        let inside = name >= base as usize && name + len <= base as usize + end;
        let exe = if inside && len > 0 { unsafe { String::from_utf16_lossy(std::slice::from_raw_parts(name as *const u16, len / 2)) } } else { String::new() };
        // SYSTEM_THREAD_INFORMATION follows, 80 bytes each, the state at 68: 1 ready, 2 running, 3 next, 5 waiting, 7 deferred
        // ready; at 72 what it waits for: 5 suspended
        let states = || (0..u32_at(4) as usize).map(|t| 256 + t * 80 + 68).filter(|o| off + o + 8 <= end).map(|o| (u32_at(o), u32_at(o + 4)));
        out.push(Snap {
            pid: u64_at(80) as u32,
            ppid: u64_at(88) as u32,
            created: u64_at(32),
            session: told_session(&exe, u32_at(100)),
            exe,
            cpu_100ns: u64_at(40) + u64_at(48),
            bytes: u64_at(232) + u64_at(240),
            ops: u64_at(208) + u64_at(216),
            faults: u32_at(16),
            private_ws: u64_at(8),
            working_set: u64_at(144),
            write_bytes: u64_at(240),
            private: u64_at(184),
            handles: u32_at(96),
            threads: u32_at(4),
            ready: states().filter(|s| matches!(s.0, 1 | 7)).count() as u32,
            asleep: states().any(|s| s == (5, 5)) && !states().any(|s| matches!(s.0, 1 | 2 | 3 | 7)),
        });
        match u32_at(0) as usize {
            0 => break,
            n => off += n,
        }
    }
    out
}

/// Who listens on which TCP ports, any address, IPv4 and IPv6. None: Windows did not say.
pub fn listening() -> Option<std::collections::HashMap<u32, Vec<u16>>> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER};
    let mut out: std::collections::HashMap<u32, Vec<u16>> = Default::default();
    // MIB_TCPROW_OWNER_PID: port at 8, pid at 20, 24 bytes; MIB_TCP6ROW_OWNER_PID: port at 20, pid at 52, 56 bytes
    for (family, size, port, pid) in [(2u32, 24usize, 8usize, 20usize), (23, 56, 20, 52)] {
        let (mut len, mut buf, mut st) = (0u32, Vec::<u32>::new(), 122);
        for _ in 0..4 {
            st = unsafe { GetExtendedTcpTable(if buf.is_empty() { std::ptr::null_mut() } else { buf.as_mut_ptr() as *mut c_void }, &mut len, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
            if st != 122 {
                break;
            }
            buf = vec![0; len as usize / 4 + 256];
            len = buf.len() as u32 * 4;
        }
        if st != 0 || buf.is_empty() {
            return None;
        }
        for i in 0..buf[0] as usize {
            let at = |o: usize| buf.get((4 + i * size + o) / 4).copied().unwrap_or(0);
            // the port stands in network order in the low half
            out.entry(at(pid)).or_default().push((at(port) as u16).swap_bytes());
        }
    }
    Some(out)
}
/// Who has a UDP port open, any address, IPv4 and IPv6. None: Windows did not say.
pub fn udp_ports() -> Option<std::collections::HashSet<u32>> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedUdpTable, UDP_TABLE_OWNER_PID};
    let mut out = std::collections::HashSet::new();
    // MIB_UDPROW_OWNER_PID: pid at 8, 12 bytes; MIB_UDP6ROW_OWNER_PID: pid at 24, 28 bytes
    for (family, size, pid) in [(2u32, 12usize, 8usize), (23, 28, 24)] {
        let (mut len, mut buf, mut st) = (0u32, Vec::<u32>::new(), 122);
        for _ in 0..4 {
            st = unsafe { GetExtendedUdpTable(if buf.is_empty() { std::ptr::null_mut() } else { buf.as_mut_ptr() as *mut c_void }, &mut len, 0, family, UDP_TABLE_OWNER_PID, 0) };
            if st != 122 {
                break;
            }
            buf = vec![0; len as usize / 4 + 256];
            len = buf.len() as u32 * 4;
        }
        if st != 0 || buf.is_empty() {
            return None;
        }
        out.extend((0..buf[0] as usize).filter_map(|i| buf.get((4 + i * size + pid) / 4)));
    }
    Some(out)
}
/// The services a process hosts (query rights on the service manager only).
pub fn services_in(pid: u32) -> Vec<String> {
    use windows_sys::Win32::System::Services::{CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, ENUM_SERVICE_STATUS_PROCESSW, SC_ENUM_PROCESS_INFO, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_WIN32};
    let mut out = vec![];
    unsafe {
        let m = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ENUMERATE_SERVICE);
        if m as isize == 0 {
            return out;
        }
        let mut buf = vec![0u64; 32 * 1024];
        let (mut need, mut n, mut more) = (0u32, 0u32, 0u32);
        // 256 KB is Windows' own limit for one answer; the rest comes with `more`
        loop {
            let ok = EnumServicesStatusExW(m, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_ACTIVE, buf.as_mut_ptr() as *mut u8, (buf.len() * 8) as u32, &mut need, &mut n, &mut more, std::ptr::null()) != 0;
            for s in std::slice::from_raw_parts(buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, n as usize) {
                if s.ServiceStatusProcess.dwProcessId == pid && !s.lpServiceName.is_null() {
                    let len = (0..256).take_while(|i| *s.lpServiceName.add(*i) != 0).count();
                    out.push(String::from_utf16_lossy(std::slice::from_raw_parts(s.lpServiceName, len)));
                }
            }
            if ok || n == 0 || more == 0 {
                break;
            }
        }
        CloseServiceHandle(m);
    }
    out.sort();
    out
}

/// Turns two snapshots into what each process used per second in between.
#[derive(Default)]
pub struct Rates {
    prev: std::collections::HashMap<(u32, u64), (u64, u64, u64, u32)>,
    at: Option<std::time::Instant>,
}
impl Rates {
    pub fn next(&mut self, snap: &[Snap], ncpu: u32) -> Vec<crate::pressure::P> {
        let secs = self.at.replace(std::time::Instant::now()).map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        let per = |d: f64| if secs > 0.05 { d / secs } else { 0.0 };
        let v = snap
            .iter()
            .map(|s| {
                // a process first seen now used all of it since the last look; at the first look nothing is known
                let new = if secs > 0.0 { (0, 0, 0, 0) } else { (s.cpu_100ns, s.bytes, s.ops, s.faults) };
                let o = self.prev.get(&(s.pid, s.created)).copied().unwrap_or(new);
                crate::pressure::P {
                    pid: s.pid,
                    ppid: s.ppid,
                    created: s.created,
                    session: s.session,
                    exe: s.exe.clone(),
                    cpu: if s.pid == 0 { 0.0 } else { (per(s.cpu_100ns.saturating_sub(o.0) as f64) / 1e7 / ncpu.max(1) as f64 * 100.0).min(100.0) },
                    bytes: per(s.bytes.saturating_sub(o.1) as f64),
                    ops: per(s.ops.saturating_sub(o.2) as f64),
                    faults: per(s.faults.saturating_sub(o.3) as f64),
                    mem_mb: s.private_ws as f64 / 1_048_576.0,
                    ready: s.ready,
                }
            })
            .collect();
        self.prev = snap.iter().map(|s| ((s.pid, s.created), (s.cpu_100ns, s.bytes, s.ops, s.faults))).collect();
        v
    }
}

/// The readings the choke triggers use, cheap enough for every second: CPU, the busiest fixed disk, free RAM and
/// pages read back from disk. Counters live in the kernel, so reading them never waits for the disk.
pub struct ChokeGauge {
    q: *mut c_void,
    c: [*mut c_void; 5],
    ok: bool,
    prev: Option<(u64, u64)>,
    last: Option<std::time::Instant>,
}
impl ChokeGauge {
    pub fn new() -> ChokeGauge {
        let paths = ["\\PhysicalDisk(*)\\Avg. Disk sec/Transfer", "\\PhysicalDisk(*)\\Current Disk Queue Length", "\\PhysicalDisk(*)\\Disk Transfers/sec", "\\Memory\\Pages Input/sec", "\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"];
        unsafe {
            let mut q = std::mem::zeroed();
            let mut ok = PdhOpenQueryW(std::ptr::null(), 0, &mut q) == 0;
            let mut c = [std::ptr::null_mut(); 5];
            for (i, p) in paths.iter().enumerate().filter(|_| ok) {
                let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
                let mut h = std::mem::zeroed();
                // one counter that is missing (a disk object switched off) leaves the others
                if PdhAddEnglishCounterW(q, w.as_ptr(), 0, &mut h) == 0 {
                    c[i] = h as *mut c_void;
                }
            }
            ok = ok && c.iter().any(|x| !x.is_null()) && PdhCollectQueryData(q) == 0;
            ChokeGauge { q: q as *mut c_void, c, ok, prev: system_times(), last: None }
        }
    }
    pub fn read(&mut self) -> crate::pressure::Reading {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut r = crate::pressure::Reading::default();
        let now = system_times();
        if let (Some((i, t)), Some((pi, pt))) = (now, self.prev) {
            if t > pt {
                r.cpu = (100.0 * (1.0 - i.saturating_sub(pi) as f64 / (t - pt) as f64)).clamp(0.0, 100.0);
            }
        }
        self.prev = now;
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
            r.free_mb = Some(m.ullAvailPhys as f64 / 1_048_576.0);
            r.total_mb = m.ullTotalPhys as f64 / 1_048_576.0;
        }
        // an average over a long pause (sleep) says nothing about now
        let fresh = self.last.replace(std::time::Instant::now()).is_some_and(|t| t.elapsed().as_millis() as u64 <= crate::pressure::GAP_MS * 2);
        if !self.ok || unsafe { PdhCollectQueryData(self.q as _) } != 0 || !fresh {
            return r;
        }
        let v = |i: usize| if self.c[i].is_null() { vec![] } else { unsafe { counter_array(self.c[i]) } };
        let (ms, queue, per) = (v(0), v(1), v(2));
        let of = |l: &[(String, f64)], n: &str| l.iter().find(|x| x.0 == n).map(|x| x.1).filter(|x| x.is_finite()).unwrap_or(0.0);
        // "0 C: D:": a disk with no letter (a card reader, a hidden one) holds nothing you wait for
        r.disk = queue
            .iter()
            .filter(|(n, _)| n.contains(':'))
            .map(|(n, q)| crate::pressure::DiskNow { name: n.clone(), ms: of(&ms, n) * 1000.0, queue: *q, per_sec: of(&per, n) })
            .max_by(|a, b| (a.wait_ms() * a.queue.min(8.0)).total_cmp(&(b.wait_ms() * b.queue.min(8.0))));
        r.pageins = v(3).first().map(|x| x.1).filter(|x| x.is_finite());
        r.read_mb = v(4).first().map(|x| x.1 / 1_048_576.0).filter(|x| x.is_finite());
        r
    }
}
impl Default for ChokeGauge {
    fn default() -> Self {
        ChokeGauge::new()
    }
}
impl Drop for ChokeGauge {
    fn drop(&mut self) {
        if self.ok {
            unsafe { PdhCloseQuery(self.q as _) };
        }
    }
}

/// Every instance of one PDH counter: (instance name, value).
///
/// # Safety
/// `c` must be a counter of a query that is open and collected.
unsafe fn counter_array(c: *mut c_void) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    let (mut size, mut count) = (0u32, 0u32);
    PdhGetFormattedCounterArrayW(c as _, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut());
    if size == 0 {
        return out;
    }
    let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
    let p = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
    if PdhGetFormattedCounterArrayW(c as _, PDH_FMT_DOUBLE, &mut size, &mut count, p) != 0 {
        return out;
    }
    for i in 0..count as usize {
        let it = &*p.add(i);
        let mut n = 0usize;
        while *it.szName.add(n) != 0 {
            n += 1;
        }
        out.push((String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n)), it.FmtValue.Anonymous.doubleValue));
    }
    out
}

/// Processes that play sound right now (the active audio sessions of every output: a call may be on a headset that is
/// not the default). Asks the audio service, so it runs on the reader thread, never on the sampling one. Empty when there is no output or the service does not answer.
pub fn playing_sound() -> Vec<u32> {
    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);
    const ENUMERATOR: Guid = Guid(0xBCDE0395, 0xE52F, 0x467C, [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E]);
    const I_ENUMERATOR: Guid = Guid(0xA95664D2, 0x9614, 0x4F35, [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6]);
    const I_MANAGER: Guid = Guid(0x77AA99A0, 0x1BD6, 0x484F, [0x8B, 0xC7, 0x2C, 0x65, 0x4C, 0x9A, 0x9B, 0x6F]);
    const I_CONTROL2: Guid = Guid(0xBFB7FF88, 0x7239, 0x4FC9, [0x8F, 0xA2, 0x07, 0xC9, 0x50, 0xBE, 0x9C, 0x6D]);
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(r: *const c_void, m: u32) -> i32;
        fn CoCreateInstance(c: *const Guid, o: *const c_void, x: u32, i: *const Guid, p: *mut *mut c_void) -> i32;
    }
    /// A COM object, released when dropped; `call!` picks a method by its place in the interface.
    struct Com(*mut c_void);
    impl Com {
        unsafe fn at(&self, slot: usize) -> *const c_void {
            *(*(self.0 as *const *const *const c_void)).add(slot)
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe {
                let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(self.at(2));
                f(self.0);
            }
        }
    }
    macro_rules! call {
        ($o:expr, $slot:expr, $($t:ty),* ; $($a:expr),*) => {{
            let f: unsafe extern "system" fn(*mut c_void, $($t),*) -> i32 = std::mem::transmute($o.at($slot));
            f($o.0, $($a),*)
        }};
    }
    unsafe fn sessions() -> Option<Vec<u32>> {
        let mut p: *mut c_void = std::ptr::null_mut();
        let mut out = vec![];
        if CoCreateInstance(&ENUMERATOR, std::ptr::null(), 1, &I_ENUMERATOR, &mut p) < 0 {
            return None;
        }
        let en = Com(p);
        // IMMDeviceEnumerator::EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
        if call!(en, 3, i32, u32, *mut *mut c_void; 0, 1, &mut p) < 0 {
            return None;
        }
        let devs = Com(p);
        let mut n = 0u32;
        // IMMDeviceCollection::GetCount
        call!(devs, 3, *mut u32; &mut n);
        for i in 0..n {
            // IMMDeviceCollection::Item; an output that goes away meanwhile is left out
            if call!(devs, 4, u32, *mut *mut c_void; i, &mut p) >= 0 {
                device(Com(p), &mut out);
            }
        }
        Some(out)
    }
    /// The processes with an active session on this output.
    unsafe fn device(dev: Com, out: &mut Vec<u32>) -> Option<()> {
        let mut p: *mut c_void = std::ptr::null_mut();
        // IMMDevice::Activate(IAudioSessionManager2)
        if call!(dev, 3, *const Guid, u32, *const c_void, *mut *mut c_void; &I_MANAGER, 1, std::ptr::null(), &mut p) < 0 {
            return None;
        }
        let man = Com(p);
        // IAudioSessionManager2::GetSessionEnumerator
        if call!(man, 5, *mut *mut c_void; &mut p) < 0 {
            return None;
        }
        let list = Com(p);
        let mut n = 0i32;
        call!(list, 3, *mut i32; &mut n);
        for i in 0..n {
            if call!(list, 4, i32, *mut *mut c_void; i, &mut p) < 0 {
                continue;
            }
            let s = Com(p);
            let mut state = 0i32;
            // IAudioSessionControl::GetState, 1 = active
            if call!(s, 3, *mut i32; &mut state) < 0 || state != 1 || call!(s, 0, *const Guid, *mut *mut c_void; &I_CONTROL2, &mut p) < 0 {
                continue;
            }
            let (s2, mut pid) = (Com(p), 0u32);
            // IAudioSessionControl2::GetProcessId
            if call!(s2, 14, *mut u32; &mut pid) >= 0 && pid > 4 {
                out.push(pid);
            }
        }
        Some(())
    }
    unsafe {
        // opened once for this thread and left open: closed and opened at every call, Windows' audio part keeps 1.6 KB each time
        thread_local!(static COM: i32 = unsafe { CoInitializeEx(std::ptr::null(), 0) });
        COM.with(|_| ());
        sessions().unwrap_or_default()
    }
}

/// The sampling thread goes before normal programs' threads (its work is a few ms every second or two), and the pages
/// it needs stay in RAM: both so that Paceline still runs when nothing else does.
pub fn stay_awake() {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
    #[link(name = "kernel32")]
    extern "system" {
        fn SetProcessWorkingSetSizeEx(h: HANDLE, min: usize, max: usize, flags: u32) -> i32;
    }
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        // the minimum is kept (QUOTA_LIMITS_HARDWS_MIN_ENABLE), the maximum is not a limit (.._MAX_DISABLE)
        SetProcessWorkingSetSizeEx(GetCurrentProcess(), 16 << 20, 96 << 20, 0x1 | 0x8);
    }
}

/// GPU Engine performance counters (engtype_3D), the method governor2 uses daily.
pub struct Gpu {
    q: *mut c_void,
    c: *mut c_void,
    ok: bool,
}

/// The graphics cards Windows uses now, from its own DirectX list. Asking DirectX itself could wake a sleeping card.
/// A card that is gone keeps its entry with an older LastSeen.
pub fn gpu_cards() -> Vec<crate::collectors::GpuCard> {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD, RRF_RT_REG_SZ};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let mut out = vec![];
    unsafe {
        let mut k: HKEY = std::mem::zeroed();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w("SOFTWARE\\Microsoft\\DirectX").as_ptr(), 0, KEY_READ, &mut k) != 0 {
            return out;
        }
        let num = |sub: *const u16, v: &str| {
            let (mut n, mut len) = (0u64, 8u32);
            (RegGetValueW(k, sub, w(v).as_ptr(), RRF_RT_REG_DWORD | RRF_RT_REG_QWORD, std::ptr::null_mut(), &mut n as *mut u64 as _, &mut len) == 0).then_some(n)
        };
        let seen = num(std::ptr::null(), "LastSeen");
        for i in 0..64 {
            let (mut sub, mut len) = ([0u16; 256], 256u32);
            if RegEnumKeyExW(k, i, sub.as_mut_ptr(), &mut len, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                break;
            }
            let s = sub.as_ptr();
            if seen.is_none() || num(s, "LastSeen") != seen {
                continue;
            }
            let (mut name, mut bytes) = ([0u16; 256], 512u32);
            if RegGetValueW(k, s, w("Description").as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), name.as_mut_ptr() as _, &mut bytes) != 0 {
                continue;
            }
            out.push(crate::collectors::GpuCard { luid: num(s, "AdapterLuid").unwrap_or(0), vendor: num(s, "VendorId").unwrap_or(0) as u32, name: crate::collectors::wide_to_string(&name), vram: num(s, "DedicatedVideoMemory").unwrap_or(0) });
        }
        RegCloseKey(k);
    }
    out
}

/// disk0's idle share (governor2.ps1 `idle`: `\PhysicalDisk(0*)\% Idle Time`, capped at 100).
pub const DISK0_IDLE: &str = "\\PhysicalDisk(0*)\\% Idle Time";

impl Gpu {
    pub fn new() -> Gpu {
        Gpu::with_path("\\GPU Engine(*engtype_3D)\\Utilization Percentage")
    }
    /// The same counter reader for any (wildcard) counter path, e.g. DISK0_IDLE.
    pub fn with_path(counter: &str) -> Gpu {
        unsafe {
            let mut q = std::mem::zeroed();
            let mut c = std::mem::zeroed();
            let mut ok = PdhOpenQueryW(std::ptr::null(), 0, &mut q) == 0;
            if ok {
                let path: Vec<u16> = counter.encode_utf16().chain(Some(0)).collect();
                ok = PdhAddEnglishCounterW(q, path.as_ptr(), 0, &mut c) == 0;
                if ok {
                    PdhCollectQueryData(q);
                }
            }
            Gpu { q: q as *mut c_void, c: c as *mut c_void, ok }
        }
    }
    /// (instance name, 3D utilisation %) since the previous call.
    pub fn sample(&mut self) -> Vec<(String, f64)> {
        if !self.ok {
            return vec![];
        }
        unsafe {
            if PdhCollectQueryData(self.q as _) != 0 {
                return vec![];
            }
            counter_array(self.c)
        }
    }
}

/// disk0 idle % since the previous read (None: the counter is not there), as governor2 reads it.
pub fn disk0_idle(c: &mut Gpu) -> Option<f64> {
    c.sample().first().map(|v| v.1.clamp(0.0, 100.0).round())
}

/// How fast disk0 answers: how long a transfer took since the previous read, and the
/// transfers waiting now. None at the first read, after a pause of 15 s between two reads (the average would
/// mix in another time), and when a counter is not there.
pub struct DiskGauge {
    ms: Gpu,
    queue: Gpu,
    per_sec: Gpu,
    at: std::time::Instant,
    warm: bool,
}
impl DiskGauge {
    pub fn new() -> DiskGauge {
        DiskGauge { ms: Gpu::with_path("\\PhysicalDisk(0*)\\Avg. Disk sec/Transfer"), queue: Gpu::with_path("\\PhysicalDisk(0*)\\Current Disk Queue Length"), per_sec: Gpu::with_path("\\PhysicalDisk(0*)\\Disk Transfers/sec"), at: std::time::Instant::now(), warm: false }
    }
    pub fn read(&mut self) -> Option<crate::jobs::DiskReading> {
        let (ms, queue, per_sec) = (self.ms.sample().first()?.1 * 1000.0, self.queue.sample().first()?.1, self.per_sec.sample().first()?.1);
        let fresh = std::mem::replace(&mut self.warm, true) && self.at.elapsed().as_millis() as u64 <= crate::jobs::GAP_MS;
        self.at = std::time::Instant::now();
        (fresh && ms.is_finite() && queue.is_finite()).then(|| crate::jobs::DiskReading::of(ms, queue, per_sec))
    }
}
impl Default for DiskGauge {
    fn default() -> Self {
        DiskGauge::new()
    }
}

impl Default for Gpu {
    fn default() -> Self {
        Gpu::new()
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        if self.ok {
            unsafe {
                PdhCloseQuery(self.q as _);
            }
        }
    }
}

/// Stops a Windows trace (ETW) by its name. True: one ran and is stopped.
pub fn stop_trace(name: &str) -> bool {
    use windows_sys::Win32::System::Diagnostics::Etw::{ControlTraceW, CONTROLTRACE_HANDLE, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES};
    // the properties, then room for the name and the log file name Windows writes back
    #[repr(C)]
    struct Props {
        p: EVENT_TRACE_PROPERTIES,
        names: [u16; 2048],
    }
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    unsafe {
        let mut b: Props = std::mem::zeroed();
        b.p.Wnode.BufferSize = std::mem::size_of::<Props>() as u32;
        b.p.LoggerNameOffset = std::mem::offset_of!(Props, names) as u32;
        b.p.LogFileNameOffset = b.p.LoggerNameOffset + 2048;
        let h: CONTROLTRACE_HANDLE = std::mem::zeroed();
        ControlTraceW(h, wide.as_ptr(), &mut b.p, EVENT_TRACE_CONTROL_STOP) == 0
    }
}

#[cfg(test)]
mod trace_tests {
    use windows_sys::Win32::System::Diagnostics::Etw::*;

    #[test]
    fn a_trace_nobody_reads_is_stopped_by_its_name() {
        let name = format!("paceline-test-{}", std::process::id());
        assert!(!super::stop_trace(&name), "no such trace runs");
        #[repr(C)]
        struct Props {
            p: EVENT_TRACE_PROPERTIES,
            name: [u16; 1024],
        }
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let rc = unsafe {
            let mut b: Props = std::mem::zeroed();
            b.p.Wnode.BufferSize = std::mem::size_of::<Props>() as u32;
            b.p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
            b.p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
            b.p.LoggerNameOffset = std::mem::offset_of!(Props, name) as u32;
            let mut h: CONTROLTRACE_HANDLE = std::mem::zeroed();
            StartTraceW(&mut h, wide.as_ptr(), &mut b.p)
        };
        if rc == 5 {
            eprintln!("not measured: this user may not start a trace");
            return;
        }
        assert_eq!(rc, 0);
        assert!(super::stop_trace(&name), "it runs without a reader and is stopped");
        assert!(!super::stop_trace(&name), "and is gone");
    }
}

#[cfg(test)]
mod front_tests {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    unsafe extern "system" fn window(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }

    /// The frame of a Store app stands for the app's window inside it. Never shown.
    #[test]
    fn a_store_app_in_front_is_the_app_not_its_frame() {
        let none = std::ptr::null_mut();
        let make = |class: &str, parent: HWND, style: u32| unsafe {
            let c: Vec<u16> = class.encode_utf16().chain(Some(0)).collect();
            let mut k: WNDCLASSW = std::mem::zeroed();
            k.lpfnWndProc = Some(window);
            k.lpszClassName = c.as_ptr();
            RegisterClassW(&k);
            CreateWindowExW(0, c.as_ptr(), c.as_ptr(), style, 0, 0, 10, 10, parent, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
        };
        let (frame, plain) = (make("ApplicationFrameWindow", none, WS_POPUP), make("PacelineTestPlain", none, WS_POPUP));
        assert!(!frame.is_null() && !plain.is_null());
        assert_eq!((super::app_window(frame), super::app_window(plain), super::window_app(none)), (frame, plain, 0));
        let (core, other) = (make("Windows.UI.Core.CoreWindow", frame, WS_CHILD), make("Windows.UI.Core.CoreWindow", plain, WS_CHILD));
        assert!(!core.is_null() && !other.is_null());
        assert_eq!((super::app_window(frame), super::app_window(plain)), (core, plain));
        unsafe { (DestroyWindow(frame), DestroyWindow(plain)) };
    }

    /// Alt+Tab, Task View and dwm.exe's own windows respond: not stuck. A stand-in is the app behind it.
    #[test]
    fn only_a_stand_in_or_a_stuck_window_is_told_as_stuck() {
        let (dwm, app) = (900, 42);
        let read = |class: &str, hung: bool, owner: u32| {
            let mut asked = false;
            let f = super::read_front(class, hung, owner, || { asked = true; app });
            (f.pid, f.stuck, asked)
        };
        assert_eq!(read("Ghost", true, dwm), (app, true, true));
        for c in ["XamlExplorerHostIslandWindow", "MultitaskingViewFrame", "Dwm", "", "Shell_TrayWnd"] {
            assert_eq!(read(c, false, dwm), (dwm, false, false), "{c}");
        }
        assert_eq!(read("Ghost", false, app), (app, false, false), "an app's own window of that name");
        assert_eq!(read("Chrome_WidgetWin_1", true, app), (app, true, false), "stuck before the stand-in is there, or with none");
        assert_eq!(super::front_of(std::ptr::null_mut()), super::Front::default(), "nothing in front");
    }
    /// The real thing, with a window of this test's own: off every screen, no button in the taskbar, never active. Its
    /// thread stops answering; Windows puts its stand-in there, and the look names this process, at once.
    #[test]
    fn windows_own_stand_in_names_the_app_behind_it() {
        use std::time::{Duration, Instant};
        let (tx, rx) = std::sync::mpsc::channel::<usize>();
        let (go, end) = std::sync::mpsc::channel::<()>();
        let t = std::thread::spawn(move || unsafe {
            let c: Vec<u16> = "PacelineTestStuck".encode_utf16().chain(Some(0)).collect();
            let mut k: WNDCLASSW = std::mem::zeroed();
            k.lpfnWndProc = Some(window);
            k.lpszClassName = c.as_ptr();
            RegisterClassW(&k);
            let none = std::ptr::null_mut();
            let h = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, c.as_ptr(), c.as_ptr(), WS_POPUP | WS_VISIBLE, -31_000, -31_000, 40, 40, none, none, none, std::ptr::null());
            let mut m: MSG = std::mem::zeroed();
            let mut pump = || while PeekMessageW(&mut m, none, 0, 0, PM_REMOVE) != 0 { DispatchMessageW(&m); };
            pump();
            tx.send(h as usize).unwrap();
            let _ = end.recv();
            pump();
            DestroyWindow(h);
        });
        let h = rx.recv().unwrap() as HWND;
        assert_eq!(super::front_of(h), super::Front { pid: std::process::id(), stuck: false });
        unsafe extern "system" fn each(h: HWND, l: LPARAM) -> i32 {
            if super::class_of(h) == super::STAND_IN {
                (*(l as *mut Vec<usize>)).push(h as usize);
            }
            1
        }
        let (t0, mut seen, mut slowest) = (Instant::now(), None, Duration::ZERO);
        while seen.is_none() && t0.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(200));
            unsafe { PostMessageW(h, WM_APP, 0, 0) };
            let mut v: Vec<usize> = vec![];
            unsafe { EnumWindows(Some(each), &mut v as *mut _ as LPARAM) };
            let at = Instant::now();
            let own = super::front_of(h);
            // (another program on this PC may hang too: only the one that stands for this window counts)
            seen = v.into_iter().map(|w| w as HWND).find(|w| super::behind(*w) == h).map(|w| (super::front_of(w), super::window_app(w), own));
            slowest = slowest.max(at.elapsed());
        }
        go.send(()).unwrap();
        t.join().unwrap();
        let Some((stand_in, owner, own)) = seen else { return eprintln!("not measured: this Windows shows no stand-in window") };
        let me = super::Front { pid: std::process::id(), stuck: true };
        assert_eq!((stand_in, own), (me, me));
        assert!(super::snapshot().iter().any(|s| s.pid == owner && s.exe.eq_ignore_ascii_case("dwm.exe")), "the stand-in is dwm.exe's");
        assert!(slowest < Duration::from_secs(1), "a look waits for nobody: {slowest:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Text input (ctfmon) has Windows' own mark that it may drive the input of others; this test has not.
    #[test]
    fn windows_tells_which_programs_drive_the_input_of_others() {
        assert!(!super::ui_access(std::process::id()) && !super::ui_access(0));
        let seen: Vec<u32> = super::processes().iter().filter(|p| p.exe.eq_ignore_ascii_case("ctfmon.exe") && super::user_sid(p.pid).is_some()).map(|p| p.pid).collect();
        println!("ctfmon asked: {}", seen.len());
        assert!(seen.into_iter().all(super::ui_access));
    }
    /// A program that lets its path be read and not itself be changed (as one that runs as administrator does) is told from
    /// one that may be changed.
    #[test]
    fn a_program_with_more_rights_is_told() {
        use windows_sys::Win32::Security::{Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SetKernelObjectSecurity, DACL_SECURITY_INFORMATION};
        let mut k = crate::util::hidden("ping.exe").args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().expect("spawn");
        let before = may_change(k.id());
        let sd: Vec<u16> = "D:(D;;0x2200;;;WD)(A;;0x1fffff;;;WD)\0".encode_utf16().collect();
        let set = unsafe {
            let mut p = std::ptr::null_mut();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(sd.as_ptr(), 1, &mut p, std::ptr::null_mut()) != 0 && SetKernelObjectSecurity(std::os::windows::io::AsRawHandle::as_raw_handle(&k), DACL_SECURITY_INFORMATION, p) != 0
        };
        let (after, path) = (may_change(k.id()), identity(k.id()));
        let _ = k.kill();
        let _ = k.wait();
        assert!(set && path.is_some());
        assert_eq!((before, after), (Some(true), Some(false)));
        assert_eq!((may_change(std::process::id()), may_change(4)), (Some(true), Some(false)));
    }
    /// A port of this very process is found, on both kinds of address, and is gone once it is closed; its handles are counted.
    /// Servers that wait at their pipes are told from a program that only reads a pipe without a name, all in one short time.
    #[test]
    fn servers_that_block_at_their_pipe_are_asked_side_by_side() {
        use std::io::BufRead;
        let run = |exe: &str, args: &[&str]| crate::util::hidden(exe).args(args).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().expect("spawn");
        // both ways; only reads; the same, not its first instance; only writes
        let mut kids: Vec<_> = ["", ", 'In'", ", 'In', 4", ", 'Out'"]
            .iter()
            .map(|how| {
                let n = format!("paceline-test-{}-{}", std::process::id(), how.len());
                run("powershell.exe", &["-NoProfile", "-Command", &format!("$p = New-Object IO.Pipes.NamedPipeServerStream '{n}'{how}; [Console]::WriteLine('up'); $p.WaitForConnection()")])
            })
            .collect();
        for k in &mut kids {
            let _ = std::io::BufReader::new(k.stdout.as_mut().unwrap()).read_line(&mut String::new());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        // what waits for the output of its child
        kids.push(run("powershell.exe", &["-NoProfile", "-Command", "$x = ping -n 60 127.0.0.1"]));
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let pids: Vec<u32> = kids.iter().map(|k| k.id()).collect();
        let t = std::time::Instant::now();
        let got = pipes_of(&pids, std::time::Duration::from_millis(250));
        let ms = t.elapsed().as_millis();
        for p in snapshot().iter().filter(|p| p.ppid == pids[4]) {
            let _ = crate::util::hidden("taskkill.exe").args(["/f", "/pid", &p.pid.to_string()]).output();
        }
        for k in &mut kids {
            let _ = k.kill();
            let _ = k.wait();
        }
        assert!(ms < 600, "{ms} ms");
        let serves = |p: &u32| crate::governor::serves_a_pipe(got.get(p).map(Vec::as_slice));
        assert_eq!(pids.iter().map(serves).collect::<Vec<_>>(), [true, true, true, true, false], "{got:?}");
    }
    #[test]
    fn who_listens_on_a_port_and_what_a_process_has_open() {
        let me = std::process::id();
        let mine = || listening().expect("the list of ports").remove(&me).unwrap_or_default();
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        assert!(mine().contains(&port));
        if let Ok(six) = std::net::TcpListener::bind(("::1", 0)) {
            assert!(mine().contains(&six.local_addr().unwrap().port()));
        }
        drop(l);
        assert!(!mine().contains(&port));
        let s = snapshot();
        let own = s.iter().find(|s| s.pid == me).unwrap();
        assert!(own.handles > 10 && own.handles < 1_000_000);
        // a service host is named by what it hosts, without opening it
        let hosts: Vec<u32> = s.iter().filter(|s| s.exe.eq_ignore_ascii_case("svchost.exe")).map(|s| s.pid).collect();
        assert!(hosts.iter().any(|p| !services_in(*p).is_empty()) && services_in(me).is_empty());
    }
    #[test]
    fn windows_lists_its_graphics_cards() {
        let v = gpu_cards();
        println!("cards {v:?}\ntwo {:?}", crate::collectors::two_cards(v.clone()));
        assert!(v.iter().all(|c| !c.name.is_empty()), "{v:?}");
        let mut g = Gpu::new();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let s = g.sample();
        v.iter().for_each(|c| println!("{} {:.1}%", c.short(), crate::collectors::card_3d(&s, c.luid)));
    }
}
