//! paceline-memsvc: the Memory plugin's one-time admin helper (src/memory.rs). A Windows service
//! (LocalSystem, automatic start; no scheduled task) that does one thing: purge the standby list
//! when asked on 127.0.0.1 (`POST /purge?why=auto|manual`, header `X-Paceline: 1`), at most once
//! every 10 s, and answer `GET /status` with its purge counts (it is their one writer, kept in
//! memsvc.json next to its exe, in its protected folder).
//!   paceline-memsvc install     (admin, once: the app's "Set up" button asks Windows for it)
//!   paceline-memsvc uninstall   (admin)
//!   paceline-memsvc serve       run in this console (admin), for a test
//!   paceline-memsvc service     the service entry (Windows starts it)
#![cfg_attr(windows, windows_subsystem = "windows")]
use paceline::memory::{ledger_read, ledger_write, parse_request, purge_standby, standby_now, HelperStatus, HELPER_PORT, SERVICE_NAME};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static STOP: AtomicBool = AtomicBool::new(false);
static STATE: Mutex<Option<HelperStatus>> = Mutex::new(None);
const MIN_GAP_SECS: u64 = 10;

/// Next to the exe: in the service that is its protected folder (install), so SYSTEM never
/// writes into a folder a standard user can change (a link there could point the write elsewhere).
fn state_path() -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.parent().map(|d| d.join("memsvc.json")).unwrap_or_else(|| "memsvc.json".into())
}

fn serve() {
    {
        let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
        // memsvc.json, with the release history kept in the service key when an older helper wrote the
        // file back without it (HelperStatus::at_start)
        let file = std::fs::read_to_string(state_path()).ok();
        *s = Some(HelperStatus::at_start(file.as_deref(), ledger_read().as_deref()));
    }
    let Ok(l) = TcpListener::bind(("127.0.0.1", HELPER_PORT)) else { return };
    let _ = l.set_nonblocking(true);
    while !STOP.load(Ordering::SeqCst) {
        match l.accept() {
            Ok((mut c, _)) => {
                let _ = c.set_nonblocking(false);
                let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let n = c.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let (code, body) = match parse_request(&head) {
                    Some((m, p)) if m == "GET" && p.starts_with("/status") => (200, status_json()),
                    Some((m, p)) if m == "POST" && p.starts_with("/purge") => (200, purge(if p.contains("why=manual") { "manual" } else { "auto" })),
                    _ => (403, "{}".to_string()),
                };
                let _ = c.write_all(format!("HTTP/1.0 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    }
}

/// Its own working set, MB (reported with every reply).
fn own_ram_mb() -> f64 {
    paceline::collectors::live::usage(std::process::id()).map(|u| (u.working_set as f64 / 1_048_576.0 * 10.0).round() / 10.0).unwrap_or(0.0)
}

fn status_json() -> String {
    let s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut v = s.clone().unwrap_or_default();
    v.ram_mb = own_ram_mb();
    // this helper measures what its purges release (an older one answers without it)
    v.measures = true;
    serde_json::to_string(&v).unwrap_or_default()
}

fn purge(why: &str) -> String {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = g.get_or_insert_with(HelperStatus::default);
    s.ram_mb = own_ram_mb();
    s.measures = true;
    let now = paceline::util::now_secs();
    if now < s.last_ts.max(s.last_try_ts).saturating_add(MIN_GAP_SECS) {
        return serde_json::to_string(s).unwrap_or_default();
    }
    // what the purge releases, the standby list before minus after (HelperStatus::note_release)
    let before = standby_now();
    let done = purge_standby();
    if done.is_ok() {
        s.note_release(before, standby_now(), now, &paceline::util::local_day_string(now));
    }
    s.note_try(done, why == "manual", now);
    if let Ok(t) = serde_json::to_string_pretty(s) {
        let p = state_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap_or(std::path::Path::new(".")));
        let _ = paceline::config::write_atomic(&p, &t);
    }
    // the release history and counts again where an older helper never writes them (memory::ReleaseLedger)
    if s.purges > 0 {
        let _ = ledger_write(&s.ledger());
    }
    serde_json::to_string(s).unwrap_or_default()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
mod svc {
    use super::*;
    use windows_sys::Win32::System::Services::*;
    static HANDLE: Mutex<usize> = Mutex::new(0);

    fn set(state: u32) {
        let h = *HANDLE.lock().unwrap_or_else(|e| e.into_inner());
        let st = SERVICE_STATUS { dwServiceType: SERVICE_WIN32_OWN_PROCESS, dwCurrentState: state, dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 }, dwWin32ExitCode: 0, dwServiceSpecificExitCode: 0, dwCheckPoint: 0, dwWaitHint: 0 };
        unsafe {
            SetServiceStatus(h as _, &st);
        }
    }
    unsafe extern "system" fn handler(ctrl: u32, _t: u32, _d: *mut std::ffi::c_void, _c: *mut std::ffi::c_void) -> u32 {
        if ctrl == SERVICE_CONTROL_STOP || ctrl == SERVICE_CONTROL_SHUTDOWN {
            STOP.store(true, Ordering::SeqCst);
            set(SERVICE_STOP_PENDING);
        }
        0
    }
    unsafe extern "system" fn main(_argc: u32, _argv: *mut windows_sys::core::PWSTR) {
        let name = wide(SERVICE_NAME);
        let h = RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), std::ptr::null());
        *HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = h as usize;
        set(SERVICE_RUNNING);
        serve();
        set(SERVICE_STOPPED);
    }
    pub fn dispatch() -> bool {
        let mut name = wide(SERVICE_NAME);
        let table = [SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(main) }, SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None }];
        unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) != 0 }
    }
    /// The Windows service manager for helper_install (install and uninstall run elevated).
    struct Scm {
        scm: SC_HANDLE,
        svc: SC_HANDLE,
    }
    impl Scm {
        fn open() -> Result<Scm, String> {
            let name = wide(SERVICE_NAME);
            unsafe {
                let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ALL_ACCESS);
                if scm.is_null() {
                    return Err("needs administrator rights".into());
                }
                Ok(Scm { scm, svc: OpenServiceW(scm, name.as_ptr(), SERVICE_ALL_ACCESS) })
            }
        }
        fn state(&self) -> u32 {
            let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
            if self.svc.is_null() || unsafe { QueryServiceStatus(self.svc, &mut st) } == 0 {
                return SERVICE_STOPPED;
            }
            st.dwCurrentState
        }
    }
    impl Drop for Scm {
        fn drop(&mut self) {
            unsafe {
                if !self.svc.is_null() {
                    CloseServiceHandle(self.svc);
                }
                CloseServiceHandle(self.scm);
            }
        }
    }
    impl paceline::helper_install::ServiceControl for Scm {
        fn configured_exe(&mut self) -> Option<std::path::PathBuf> {
            if self.svc.is_null() {
                return None;
            }
            let mut need = 0u32;
            unsafe { QueryServiceConfigW(self.svc, std::ptr::null_mut(), 0, &mut need) };
            if need == 0 {
                return None;
            }
            let mut buf = vec![0u64; (need as usize).div_ceil(8)];
            let cfg = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
            if unsafe { QueryServiceConfigW(self.svc, cfg, need, &mut need) } == 0 {
                return None;
            }
            let p = unsafe { (*cfg).lpBinaryPathName };
            if p.is_null() {
                return None;
            }
            let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
            let cmd = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) });
            // `"<exe>" service`
            let exe = cmd.strip_prefix('"').and_then(|r| r.split('"').next()).unwrap_or(cmd.split(' ').next().unwrap_or(""));
            Some(std::path::PathBuf::from(exe))
        }
        fn stop(&mut self) {
            if self.svc.is_null() {
                return;
            }
            let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
            unsafe { ControlService(self.svc, SERVICE_CONTROL_STOP, &mut st) };
            // a running helper holds its exe and its counts: wait until it has stopped (15 s at most)
            for _ in 0..60 {
                if self.state() == SERVICE_STOPPED {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
        fn point_at(&mut self, exe: &std::path::Path) -> Result<(), String> {
            let cmd = wide(&format!("\"{}\" service", exe.display()));
            let (name, disp) = (wide(SERVICE_NAME), wide("Paceline memory helper"));
            unsafe {
                if self.svc.is_null() {
                    self.svc = CreateServiceW(self.scm, name.as_ptr(), disp.as_ptr(), SERVICE_ALL_ACCESS, SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL, cmd.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null());
                    if self.svc.is_null() {
                        return Err(format!("could not create the service ({})", std::io::Error::last_os_error()));
                    }
                } else if ChangeServiceConfigW(self.svc, SERVICE_NO_CHANGE, SERVICE_AUTO_START, SERVICE_NO_CHANGE, cmd.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), disp.as_ptr()) == 0 {
                    return Err(format!("could not change the service ({})", std::io::Error::last_os_error()));
                }
            }
            Ok(())
        }
        fn start(&mut self) {
            if !self.svc.is_null() {
                unsafe { StartServiceW(self.svc, 0, std::ptr::null()) };
            }
        }
        fn delete(&mut self) -> Result<(), String> {
            if self.svc.is_null() || unsafe { DeleteService(self.svc) } != 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error().to_string())
            }
        }
    }
    /// The drive root of the install root (`D:\`): helper folders live there (util::helper_dir_on).
    fn helper_base() -> Result<std::path::PathBuf, String> {
        let root = paceline::util::install_root();
        paceline::util::helper_dir_on(&root).and_then(|d| d.parent().map(|p| p.to_path_buf())).ok_or_else(|| format!("no drive in {}", root.display()))
    }
    /// Installs (or updates) the helper service (helper_install::install): the service runs as
    /// LocalSystem, so its exe is a copy in a NEW folder `<drive>:\PacelineHelper-<random>` made
    /// with its protected DACL already set (util::create_private_dir); no unelevated program can
    /// plant the folder first or replace the exe the service starts.
    pub fn install() -> Result<(), String> {
        let src = std::env::current_exe().map_err(|e| e.to_string())?;
        let base = helper_base()?;
        let mut scm = Scm::open()?;
        paceline::helper_install::install(&mut scm, &base, &src).map(|_| ())
    }
    pub fn uninstall() -> Result<(), String> {
        let base = helper_base()?;
        let mut scm = Scm::open()?;
        paceline::helper_install::uninstall(&mut scm, &base)
    }
}
fn main() {
    let arg = std::env::args().nth(1).unwrap_or_default();
    let r = match arg.as_str() {
        #[cfg(windows)]
        "install" => svc::install(),
        #[cfg(windows)]
        "uninstall" => svc::uninstall(),
        #[cfg(windows)]
        "service" => {
            if !svc::dispatch() {
                serve();
            }
            Ok(())
        }
        "serve" => {
            serve();
            Ok(())
        }
        _ => Err("usage: paceline-memsvc install | uninstall | serve | service".into()),
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}