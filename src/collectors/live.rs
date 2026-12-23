//! Live Windows readers. Query-only rights (PROCESS_QUERY_LIMITED_INFORMATION) everywhere here.
use super::{filetime, parse_cpu_sets, wide_to_string, CpuSet};
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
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
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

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
    /// read, write and other operations so far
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
        io_ops: io.ReadOperationCount + io.WriteOperationCount + io.OtherOperationCount,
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

pub fn foreground_pid() -> u32 {
    unsafe {
        let w = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, &mut pid);
        pid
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
    match crate::safety::ac_guard(&path) {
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


/// The memory priority of an open process, 5 (normal) when it cannot be read.
pub(crate) fn memory_priority(h: HANDLE) -> u32 {
    use windows_sys::Win32::System::Threading::{GetProcessInformation, ProcessMemoryPriority};
    let mut mem = 5u32;
    unsafe { GetProcessInformation(h, ProcessMemoryPriority, &mut mem as *mut u32 as *mut c_void, 4) };
    mem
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
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then_some(m.ullAvailPhys as f64 / 1_048_576.0)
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

/// GPU Engine performance counters (engtype_3D), the method governor2 uses daily.
pub struct Gpu {
    q: *mut c_void,
    c: *mut c_void,
    ok: bool,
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
        let mut out = Vec::new();
        if !self.ok {
            return out;
        }
        unsafe {
            if PdhCollectQueryData(self.q as _) != 0 {
                return out;
            }
            let (mut size, mut count) = (0u32, 0u32);
            PdhGetFormattedCounterArrayW(self.c as _, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut());
            if size == 0 {
                return out;
            }
            let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
            let p = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.c as _, PDH_FMT_DOUBLE, &mut size, &mut count, p) != 0 {
                return out;
            }
            for i in 0..count as usize {
                let it = &*p.add(i);
                let mut n = 0usize;
                while *it.szName.add(n) != 0 {
                    n += 1;
                }
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(it.szName, n));
                out.push((name, it.FmtValue.Anonymous.doubleValue));
            }
        }
        out
    }
}

/// disk0 idle % since the previous read (None: the counter is not there), as governor2 reads it.
pub fn disk0_idle(c: &mut Gpu) -> Option<f64> {
    c.sample().first().map(|v| v.1.clamp(0.0, 100.0).round())
}

/// How fast disk0 answers: the average time per transfer since the previous read, and the transfers waiting now
/// (governor2.ps1 `slowDisk`). None at the first read, after a pause of 15 s between two reads (the average would
/// mix in another time), and when a counter is not there.
pub struct DiskGauge {
    ms: Gpu,
    queue: Gpu,
    at: std::time::Instant,
    warm: bool,
}
impl DiskGauge {
    pub fn new() -> DiskGauge {
        DiskGauge { ms: Gpu::with_path("\\PhysicalDisk(0*)\\Avg. Disk sec/Transfer"), queue: Gpu::with_path("\\PhysicalDisk(0*)\\Current Disk Queue Length"), at: std::time::Instant::now(), warm: false }
    }
    pub fn read(&mut self) -> Option<crate::jobs::DiskReading> {
        let (ms, queue) = (self.ms.sample().first()?.1 * 1000.0, self.queue.sample().first()?.1);
        let fresh = std::mem::replace(&mut self.warm, true) && self.at.elapsed().as_millis() as u64 <= crate::jobs::GAP_MS;
        self.at = std::time::Instant::now();
        (fresh && ms.is_finite() && queue.is_finite()).then_some(crate::jobs::DiskReading { ms, queue })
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
