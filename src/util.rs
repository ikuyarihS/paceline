//! Small shared helpers: time, dates, hex, hashing, stats, hidden child processes, install paths.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// "1 day", "2 days": a count with its noun, singular for exactly one.
pub fn count(n: u64, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Days since 1970-01-01 to (year, month, day).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (year, month, day) to days since 1970-01-01.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn day_string(secs: u64) -> String {
    let (y, m, d) = civil((secs / 86400) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The day (YYYY-MM-DD) of a UTC time at a local offset in seconds (east of UTC positive).
pub fn day_string_at(secs: u64, offset_secs: i64) -> String {
    day_string((secs as i64).saturating_add(offset_secs).max(0) as u64)
}

/// The local day of a UTC time, as the owner reads it: what notes the owner reads carry ("on
/// 2026-12-22") (an import at local 03:xx said the UTC day before). Stored file
/// names (store, meter) stay on the UTC day.
pub fn local_day_string(secs: u64) -> String {
    day_string_at(secs, local_offset_secs(secs))
}

/// Seconds the local clock is ahead of UTC at `secs` (Windows' time zone, daylight saving
/// included, via FileTimeToLocalFileTime: the offset in force now, right for "today").
/// PACELINE_UTC_OFFSET_SECS replaces it (probes only: a fixed zone on any machine).
pub fn local_offset_secs(secs: u64) -> i64 {
    if let Some(o) = std::env::var("PACELINE_UTC_OFFSET_SECS").ok().and_then(|v| v.trim().parse::<i64>().ok()) {
        return o.clamp(-14 * 3600, 14 * 3600);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
        let ft = (secs + 11_644_473_600) * 10_000_000;
        let utc = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
        let mut local = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        // SAFETY: two valid FILETIME pointers for the call's duration
        if unsafe { FileTimeToLocalFileTime(&utc, &mut local) } != 0 {
            let l = ((local.dwHighDateTime as u64) << 32) | local.dwLowDateTime as u64;
            return (l as i64 - ft as i64) / 10_000_000;
        }
    }
    let _ = secs;
    0
}

/// "YYYY-MM-DD" to days since epoch.
pub fn parse_day(s: &str) -> Option<i64> {
    let p: Vec<&str> = s.split('-').collect();
    if p.len() != 3 || p[0].len() != 4 || p[1].len() != 2 || p[2].len() != 2 {
        return None;
    }
    let (y, m, d) = (p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(s: &str) -> Result<Vec<u8>, String> {
    let s = s.trim();
    if !s.is_ascii() || s.len() % 2 != 0 {
        return Err("bad hex".into());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|_| "bad hex".to_string()))
        .collect()
}

pub fn sha256(b: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b);
    h.finalize().into()
}

pub fn sha256_hex(b: &[u8]) -> String {
    hex(&sha256(b))
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("OS random source");
    b
}

pub fn median(v: &[f64]) -> Option<f64> {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = s.len();
    Some(if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 })
}

/// Nearest-rank percentile (p in 0..=100).
pub fn percentile(v: &[f64], p: f64) -> Option<f64> {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let rank = ((p / 100.0) * s.len() as f64).ceil().max(1.0) as usize;
    Some(s[rank.min(s.len()) - 1])
}

/// A mutex name plus PACELINE_INSTANCE (letters, digits, dash only) when set: probes that run a
/// whole chain from a scratch root next to the owner's running Paceline set it (probes/s7);
/// nothing else does, so every real start shares one name per session.
pub fn instance_name(name: &str) -> String {
    match std::env::var("PACELINE_INSTANCE") {
        Ok(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => format!("{name}-{s}"),
        _ => name.to_string(),
    }
}

/// Holds a named mutex for the rest of the process; false when another process holds it (one
/// engine per session: `Local\PacelineEngine`).
#[cfg(windows)]
pub fn single_instance(name: &str) -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let w: Vec<u16> = instance_name(name).encode_utf16().chain(Some(0)).collect();
    // the handle is kept open on purpose: the OS releases the mutex when the process ends
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, w.as_ptr()) };
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    !h.is_null() && !exists
}

#[cfg(not(windows))]
pub fn single_instance(_name: &str) -> bool {
    true
}

/// A program that cannot start (a damaged exe, a missing dll) is an error code, never a Windows message box that
/// waits for a click: the launcher has to go on to the previous version. The programs it starts inherit this.
#[cfg(windows)]
pub fn no_error_boxes() {
    use windows_sys::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOOPENFILEERRORBOX};
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX) };
}
#[cfg(not(windows))]
pub fn no_error_boxes() {}

/// Env key the launcher sets on every engine it starts (trusted only in an engine whose parent is the
/// launcher, util::parent_launcher): the session's stop file was judged by the
/// launcher at the session start (engine::stop_is_stale), so the engine and every restart of it
/// obey any stop file they find. Value SESSION_STALE_DROPPED (first engine only) = the launcher
/// dropped a stale one (the engine logs the event), else SESSION_JUDGED.
pub const SESSION_ENV: &str = "PACELINE_SESSION";
pub const SESSION_JUDGED: &str = "judged";
pub const SESSION_STALE_DROPPED: &str = "stale-dropped";

/// Held by the session's launcher for its life: one launcher per session, and an engine run on its
/// own while a launcher runs leaves the stop file's judgment to it.
pub const SESSION_MUTEX: &str = "Local\\PacelineSession";

/// Held by the running engine (util::single_instance in the engine exe and `paceline engine`).
pub const ENGINE_MUTEX: &str = "Local\\PacelineEngine";

/// Runs `f` while holding the named mutex `name` (exact name, shared with the window app, so no
/// PACELINE_INSTANCE suffix). Waits up to `wait`; past that `f` runs anyway (a stuck holder must
/// not lose the owner's choice), as the app's writer does.
#[cfg(windows)]
pub fn with_named_mutex<T>(name: &str, wait: std::time::Duration, f: impl FnOnce() -> T) -> T {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
    let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, w.as_ptr()) };
    if h.is_null() {
        return f();
    }
    let r = unsafe { WaitForSingleObject(h, wait.as_millis().min(u32::MAX as u128 - 1) as u32) };
    let owned = r == WAIT_OBJECT_0 || r == WAIT_ABANDONED;
    let out = f();
    unsafe {
        if owned {
            ReleaseMutex(h);
        }
        CloseHandle(h);
    }
    out
}

#[cfg(not(windows))]
pub fn with_named_mutex<T>(_name: &str, _wait: std::time::Duration, f: impl FnOnce() -> T) -> T {
    f()
}

/// rename(from, to) over an existing file, retried for about 1 s while a reader holds `to` open
/// (Windows refuses the replace then).
pub fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut n = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if n < 40 && e.kind() != std::io::ErrorKind::NotFound => {
                n += 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
                let _ = e;
            }
            Err(e) => return Err(e),
        }
    }
}

/// The memory helper's folder (src/bin/memsvc.rs install): `<drive>:\PacelineHelper-<16 hex>` on
/// the install root's drive. The drive root's children cannot be renamed or replaced by a
/// standard user (no delete-child there), and the random name cannot be guessed and planted
/// ahead (rt gate blocker 1: a folder an unelevated program made first kept its own ACE).
pub fn helper_dir_on(root: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut it = root.components();
    let (Some(Component::Prefix(p)), Some(Component::RootDir)) = (it.next(), it.next()) else { return None };
    let mut base = PathBuf::from(p.as_os_str());
    base.push("\\");
    Some(base.join(format!("{HELPER_DIR_PREFIX}{}", hex(&random_bytes::<8>()))))
}
pub const HELPER_DIR_PREFIX: &str = "PacelineHelper-";

/// Makes a NEW folder whose DACL is set at creation and protected (nothing inherited):
/// SYSTEM and Administrators full, Users read and run. Fails when the path exists already (it
/// never adopts a folder someone else made, nor its ACEs).
#[cfg(windows)]
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    let sddl: Vec<u16> = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)".encode_utf16().chain(Some(0)).collect();
    let mut sd: *mut std::ffi::c_void = std::ptr::null_mut();
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
    let w: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let ok = unsafe { CreateDirectoryW(w.as_ptr(), &sa) } != 0;
    let err = std::io::Error::last_os_error();
    unsafe { LocalFree(sd as _) };
    if ok {
        Ok(())
    } else {
        Err(err)
    }
}

#[cfg(not(windows))]
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

/// True when a process of this session holds the named mutex (single_instance).
#[cfg(windows)]
pub fn mutex_exists(name: &str) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::OpenMutexW;
    let w: Vec<u16> = instance_name(name).encode_utf16().chain(Some(0)).collect();
    // SYNCHRONIZE (0x0010_0000): enough to open it; the handle is closed at once
    let h = unsafe { OpenMutexW(0x0010_0000, 0, w.as_ptr()) };
    if h.is_null() {
        return false;
    }
    unsafe { CloseHandle(h) };
    true
}

#[cfg(not(windows))]
pub fn mutex_exists(_name: &str) -> bool {
    false
}

/// This process's creation time (unix ms): set by the OS at CreateProcess, so it is earlier than
/// anything another process does after starting it.
pub fn process_start_ms() -> u64 {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let (mut c, mut e, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
        if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) != 0 {
            let ft = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
            // FILETIME: 100 ns since 1601-01-01
            return (ft / 10_000).saturating_sub(11_644_473_600_000);
        }
    }
    now_ms()
}

/// Future-stamp slack for a stop file on a volume whose file times are coarse (FAT: 2 s steps).
pub const COARSE_FILE_TIME_SLACK_MS: u64 = 2_000;

/// How far past "now" a just-written file's time can read on `path`'s volume: 0 on NTFS and ReFS
/// (the file time comes from the same system clock, never ahead of a later read of it), else
/// COARSE_FILE_TIME_SLACK_MS (FAT's 2 s steps, or a volume whose file system cannot be read).
pub fn file_time_slack_ms(path: &Path) -> u64 {
    match volume_fs_name(path) {
        Some(n) if n.eq_ignore_ascii_case("NTFS") || n.eq_ignore_ascii_case("ReFS") => 0,
        _ => COARSE_FILE_TIME_SLACK_MS,
    }
}

#[cfg(windows)]
fn volume_fs_name(path: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    let w: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let mut vol = [0u16; 512];
    let mut fs = [0u16; 64];
    unsafe {
        if GetVolumePathNameW(w.as_ptr(), vol.as_mut_ptr(), vol.len() as u32) == 0 {
            return None;
        }
        if GetVolumeInformationW(vol.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), fs.as_mut_ptr(), fs.len() as u32) == 0 {
            return None;
        }
    }
    let n = fs.iter().position(|&c| c == 0).unwrap_or(fs.len());
    Some(String::from_utf16_lossy(&fs[..n]))
}

#[cfg(not(windows))]
fn volume_fs_name(_path: &Path) -> Option<String> {
    None
}

/// The parent process when it is Paceline's `name` (`paceline.exe` = the launcher,
/// `paceline-engine.exe` = the starter) in `root` or in this exe's folder, and was created before
/// this process (a reused pid is not): (pid, creation unix ms). None for any other parent. A session
/// is told by who started a process, never by an environment value a shell could carry.
#[cfg(windows)]
pub fn paceline_parent(root: &Path, name: &str) -> Option<(u32, u64)> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::Threading::{GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    let me = std::process::id();
    let ppid = unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = None;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            if e.th32ProcessID == me {
                found = Some(e.th32ParentProcessID);
                break;
            }
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        found?
    };
    let (path, created) = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, ppid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let named = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        let (mut c, mut x, mut k, mut u): (FILETIME, FILETIME, FILETIME, FILETIME) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
        let timed = GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u) != 0;
        CloseHandle(h);
        if !named || !timed {
            return None;
        }
        let ft = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
        (String::from_utf16_lossy(&buf[..len as usize]), (ft / 10_000).saturating_sub(11_644_473_600_000))
    };
    let mut want = vec![root.join(name)];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        want.push(d.join(name));
    }
    let is = |w: &PathBuf| match (std::fs::canonicalize(&path), std::fs::canonicalize(w)) {
        (Ok(a), Ok(b)) => a == b,
        _ => path.eq_ignore_ascii_case(&w.to_string_lossy()),
    };
    (want.iter().any(is) && created <= process_start_ms()).then_some((ppid, created))
}

#[cfg(not(windows))]
pub fn paceline_parent(_root: &Path, _name: &str) -> Option<(u32, u64)> {
    None
}

/// The launcher (`paceline.exe run`) this engine was started by, if any (paceline_parent).
pub fn parent_launcher(root: &Path) -> Option<(u32, u64)> {
    paceline_parent(root, "paceline.exe")
}

/// A launcher's session start (unix ms): its starter's creation time when the starter
/// (`paceline-engine.exe run`) started it, else this launcher's own.
pub fn launcher_session_t0(root: &Path) -> u64 {
    paceline_parent(root, "paceline-engine.exe").map(|p| p.1).unwrap_or_else(process_start_ms)
}
/// While it lives, what is typed in the console is not shown. Input that is no console (a pipe) is left alone.
pub struct HiddenInput(#[cfg(windows)] Option<(windows_sys::Win32::Foundation::HANDLE, u32)>);
impl HiddenInput {
    pub fn start() -> Result<HiddenInput, String> {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE};
            let (h, mut mode) = (GetStdHandle(STD_INPUT_HANDLE), 0);
            if GetConsoleMode(h, &mut mode) == 0 {
                return Ok(HiddenInput(None));
            }
            if SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) == 0 {
                return Err("this console cannot hide what is typed".into());
            }
            Ok(HiddenInput(Some((h, mode))))
        }
        #[cfg(not(windows))]
        Ok(HiddenInput())
    }
}
impl Drop for HiddenInput {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some((h, mode)) = self.0 {
            unsafe { windows_sys::Win32::System::Console::SetConsoleMode(h, mode) };
        }
    }
}

/// A child process that never opens a console window.
pub fn hidden(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Install root: `<root>/app/<version>/paceline*.exe` -> `<root>`; else the exe folder.
/// All data lives under the install root (the install drive), never a fixed C: path.
pub fn install_root() -> PathBuf {
    if let Ok(r) = std::env::var("PACELINE_ROOT") {
        return PathBuf::from(r);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    if let Some(app) = dir.parent() {
        if app.file_name().map(|n| n.eq_ignore_ascii_case("app")).unwrap_or(false) {
            if let Some(r) = app.parent() {
                return r.to_path_buf();
            }
        }
    }
    dir
}

/// The roots of this PC's fixed drives (`C:\`, ...): a default that needs a path is looked for there
/// at run time, never written in.
pub fn fixed_drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        const DRIVE_FIXED: u32 = 3;
        let fixed = |r: &String| unsafe { GetDriveTypeW(r.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>().as_ptr()) } == DRIVE_FIXED;
        ('A'..='Z').map(|c| format!("{c}:\\")).filter(fixed).map(PathBuf::from).collect()
    }
    #[cfg(not(windows))]
    Vec::new()
}

/// Seconds this PC has been awake since it started (sleep and hibernation not counted): two readings
/// tell a sleeping PC from one too busy to take a sample.
pub fn awake_secs() -> f64 {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn QueryUnbiasedInterruptTime(t: *mut u64) -> i32;
        }
        let mut t = 0u64;
        unsafe { QueryUnbiasedInterruptTime(&mut t) };
        (t as f64 / 1e6).round() / 10.0
    }
    #[cfg(not(windows))]
    0.0
}

pub fn data_dir(root: &std::path::Path) -> PathBuf {
    root.join("data")
}

/// Scratch dir for tests: next to the test binary (the cargo target dir), never the temp dir.
pub fn test_dir(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let d = exe.parent().unwrap().join("paceline-test-tmp").join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_round_trip() {
        assert_eq!(day_string(0), "1970-01-01");
        let d = days_from_civil(2026, 12, 20);
        assert_eq!(day_string(d as u64 * 86400), "2026-12-20");
        assert_eq!(parse_day("2024-02-29"), Some(days_from_civil(2024, 2, 29)));
        assert_eq!(parse_day("2024-13-01"), None);
    }
    /// the notes' day is the local day. 2026-12-21 20:30 UTC is 03:30 on 12-22 at
    /// UTC+7 (the gate's "on 2026-12-21" at local 03:xx), and 21:30 on 12-20 at UTC-5 is 02:30 UTC.
    #[test]
    fn notes_carry_the_local_day() {
        let at = |y, m, d, h: u64, min: u64| days_from_civil(y, m, d) as u64 * 86400 + h * 3600 + min * 60;
        let late = at(2026, 12, 21, 20, 30);
        assert_eq!(day_string(late), "2026-12-21");
        assert_eq!(day_string_at(late, 7 * 3600), "2026-12-22");
        assert_eq!(day_string_at(at(2026, 12, 21, 2, 30), -5 * 3600), "2026-12-20");
        assert_eq!(day_string_at(at(2026, 12, 21, 12, 0), 0), "2026-12-21");
        // this machine's own zone: the offset Windows gives for now, within the real range
        let o = local_offset_secs(now_secs());
        assert!((-14 * 3600..=14 * 3600).contains(&o), "{o}");
        assert_eq!(local_day_string(late), day_string_at(late, local_offset_secs(late)));
    }
    /// rt gate blocker 1: the helper folder is made new with its protected DACL (never an
    /// existing folder), lives at the drive root under an unguessable name.
    #[cfg(windows)]
    #[test]
    fn helper_folder_is_new_private_and_at_the_drive_root() {
        let base = test_dir("private-dir");
        let d = base.join("helper");
        create_private_dir(&d).unwrap();
        assert_eq!(create_private_dir(&d).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists, "never adopts an existing folder");
        let out = std::process::Command::new("icacls.exe").arg(&d).output().unwrap();
        let acl = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(!acl.contains("(I)"), "nothing inherited: {acl}");
        let me = std::env::var("USERNAME").unwrap_or_default();
        assert!(me.is_empty() || !acl.to_lowercase().contains(&format!("\\{}:", me.to_lowercase())), "no ACE for the user: {acl}");
        let h = helper_dir_on(Path::new(r"D:\Apps\Paceline")).unwrap();
        assert_eq!(h.parent(), Some(Path::new(r"D:\")));
        assert!(h.file_name().unwrap().to_str().unwrap().starts_with(HELPER_DIR_PREFIX));
        assert_ne!(helper_dir_on(Path::new(r"D:\Apps\Paceline")), Some(h), "a new name each time");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stats_and_hex() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), Some(2.5));
        let v: Vec<f64> = (1..=100).map(|x| x as f64).collect();
        assert_eq!(percentile(&v, 99.0), Some(99.0));
        assert_eq!(unhex(&hex(&[0, 255, 16])).unwrap(), vec![0, 255, 16]);
        assert!(unhex("zz").is_err());
    }
}

/// A file of lines. A power cut can end one in the middle of a letter: that line is damaged, and the others are read.
pub fn read_lines(p: &std::path::Path) -> std::io::Result<String> {
    Ok(String::from_utf8(std::fs::read(p)?).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}
/// Text without a leading UTF-8 byte order mark: files a person (Notepad) or another program
/// (PowerShell 5.1 `Set-Content -Encoding utf8`) writes may start with one, and serde_json rejects it.
pub fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}
