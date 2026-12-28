//! Restart Explorer: the button on the Overview and `paceline explorer restart`, only ever on the owner's click or command.
//! Ends the explorer.exe processes of this session, then sees to it that the shell is back: Windows gets a moment to start
//! it by itself (it does not where AutoRestartShell is 0), else Paceline starts it. Back = a new explorer.exe owns the
//! taskbar window, not only a process. Each restart is a line of the `events` log, shown in the Decisions log.
//! What touches Windows stands behind `Desk`, so the tests never end a real Explorer.
use serde_json::{json, Value};
use std::path::Path;

/// After its end, Windows has this long to start a new one by itself.
const WINDOWS_MS: u64 = 5_000;
/// An end that Windows accepted takes effect within this.
const END_MS: u64 = 8_000;
/// A new explorer.exe has its taskbar within this.
const BACK_MS: u64 = 20_000;
/// A start of ours without any explorer.exe after this long came to nothing.
const DIED_MS: u64 = 4_000;
/// Then it is counted, and must still be there. (All the waits together stay under the 90 s a closing window gives.)
const SETTLE_MS: u64 = 2_000;
const STEP_MS: u64 = 250;

const TURN: &str = "Local\\PacelineExplorerRestart";
pub const BUSY: &str = "Explorer is being restarted already.";
const HELP: &str = "Press Ctrl+Shift+Esc, choose Run new task, type explorer and press Enter.";

/// One explorer.exe, of any session.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub created: u64,
    pub session: u32,
    pub handles: u32,
    pub threads: u32,
    pub ram: u64,
}

/// What a restart needs of Windows.
pub trait Desk {
    fn session(&self) -> u32;
    /// Asked before anything is ended: can Explorer be started again from here?
    fn ready(&mut self) -> Result<(), String>;
    /// Every explorer.exe that runs, other people's too.
    fn list(&mut self) -> Vec<Proc>;
    /// false = Windows refused.
    fn end(&mut self, p: &Proc) -> bool;
    fn start(&mut self) -> Result<(), String>;
    /// The processes that own a taskbar window (Shell_TrayWnd).
    fn taskbar(&mut self) -> Vec<u32>;
    /// ms, only ever forward
    fn now(&self) -> u64;
    fn sleep(&mut self, ms: u64);
}

/// What all of a session's explorer.exe use together.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sum {
    pub processes: usize,
    pub handles: u64,
    pub threads: u64,
    pub ram_mb: u64,
}
impl Sum {
    fn of(v: &[Proc]) -> Sum {
        Sum { processes: v.len(), handles: v.iter().map(|p| p.handles as u64).sum(), threads: v.iter().map(|p| p.threads as u64).sum(), ram_mb: v.iter().map(|p| p.ram).sum::<u64>() / 1_048_576 }
    }
    fn json(&self) -> Value {
        json!({"processes": self.processes, "handles": self.handles, "threads": self.threads, "ram_mb": self.ram_mb})
    }
}

/// How a restart went.
#[derive(Clone, Debug, Default)]
pub struct Done {
    /// until the taskbar was there again
    pub secs: f64,
    pub before: Sum,
    pub after: Sum,
    /// Paceline had to start it: Windows did not by itself
    pub started: bool,
    /// old ones Windows did not let go
    pub left: usize,
    pub error: Option<String>,
}
impl Done {
    fn row(&self, ts: u64, by: &str) -> Value {
        let ok = self.error.is_none();
        json!({"ts": ts, "event": if ok { "Explorer restarted" } else { "Explorer restart failed" }, "explorer": {
            "by": by, "secs": ok.then_some(self.secs), "started_by": ok.then_some(if self.started { "Paceline" } else { "Windows" }),
            "before": self.before.json(), "after": self.after.json(), "left": self.left, "error": self.error}})
    }
    fn words(&self) -> String {
        if let Some(e) = &self.error {
            return e.clone();
        }
        let (b, a) = (&self.before, &self.after);
        let mut w = format!("Explorer is back after {:.0} s.", self.secs.max(1.0));
        if b.processes > 0 {
            if self.started {
                w += " Windows had not started it again after 5 s, so Paceline did.";
            }
            w += &format!(" Before and now: handles {} and {}, threads {} and {}, RAM {} MB and {} MB.", b.handles, a.handles, b.threads, a.threads, b.ram_mb, a.ram_mb);
        }
        if self.left > 0 {
            w += &format!(" {} of its processes could not be ended.", self.left);
        }
        w
    }
}

/// A stored restart in words, for the Decisions log: (it worked, why and how). None: this event is something else.
pub fn told(e: &Value) -> Option<(bool, String)> {
    let x = e["explorer"].as_object()?;
    let of = |k: &str| x.get(k).unwrap_or(&Value::Null);
    let by = format!("asked for with the {}", of("by").as_str().unwrap_or("command"));
    if let Some(e) = of("error").as_str() {
        return Some((false, format!("{by}; {e}")));
    }
    let n = |side: &str, k: &str| of(side)[k].as_u64().unwrap_or(0);
    let pair = |k: &str| format!("{} before, {} after", n("before", k), n("after", k));
    let left = of("left").as_u64().filter(|n| *n > 0).map(|n| format!("; {n} of its processes could not be ended")).unwrap_or_default();
    Some((true, format!("{by}; back after {:.1} s, started by {}; handles {}; threads {}; RAM in MB {}{left}", of("secs").as_f64().unwrap_or(0.0), of("started_by").as_str().unwrap_or("Windows"), pair("handles"), pair("threads"), pair("ram_mb"))))
}

fn mine(d: &mut impl Desk) -> Vec<Proc> {
    let me = d.session();
    d.list().into_iter().filter(|p| p.session == me).collect()
}
fn among(v: &[Proc], p: &Proc) -> bool {
    v.iter().any(|o| o.pid == p.pid && o.created == p.created)
}
/// (a new explorer.exe owns the taskbar, any new one runs)
fn look(d: &mut impl Desk, old: &[Proc]) -> (bool, bool) {
    let new: Vec<Proc> = mine(d).into_iter().filter(|p| !among(old, p)).collect();
    let bars = d.taskbar();
    (new.iter().any(|p| bars.contains(&p.pid)), !new.is_empty())
}
/// Waits for the new shell: `none` ms while no new explorer.exe runs, BACK_MS once one does.
fn back(d: &mut impl Desk, old: &[Proc], none: u64) -> bool {
    let t = d.now();
    loop {
        let (shell, any) = look(d, old);
        let waited = d.now() - t;
        let most = if any { BACK_MS } else { none };
        if shell || waited >= most {
            return shell;
        }
        d.sleep(STEP_MS);
    }
}

pub fn restart_on(d: &mut impl Desk) -> Done {
    let t0 = d.now();
    let old = mine(d);
    let mut r = Done { before: Sum::of(&old), ..Default::default() };
    if let Err(e) = d.ready() {
        r.after = r.before;
        r.error = Some(format!("Explorer was left as it is: {e}."));
        return r;
    }
    let (mut still, mut accepted) = (old.clone(), Vec::new());
    for _ in 0..2 {
        for p in &still {
            if d.end(p) {
                accepted.push(p.pid);
            }
        }
        let t = d.now();
        loop {
            still = mine(d).into_iter().filter(|p| among(&old, p)).collect();
            // one that Windows refused to end is not waited for: the desktop is empty meanwhile
            if !still.iter().any(|p| accepted.contains(&p.pid)) || d.now() - t >= END_MS {
                break;
            }
            d.sleep(STEP_MS);
        }
        if still.is_empty() {
            break;
        }
    }
    let bars = d.taskbar();
    if still.iter().any(|p| bars.contains(&p.pid) && !accepted.contains(&p.pid)) {
        (r.after, r.left) = (Sum::of(&mine(d)), still.len());
        r.error = Some("Windows did not let Paceline end Explorer, so the taskbar runs on as before.".into());
        return r;
    }
    // none ran: Windows has had its moment. Turn 0 is Windows' own, then a start of ours and one more
    let (mut none, mut why) = (if old.is_empty() { 0 } else { WINDOWS_MS }, String::new());
    for turn in 0..3 {
        if turn > 0 {
            none = match d.start() {
                Ok(()) => {
                    r.started = true;
                    why.clear();
                    DIED_MS
                }
                Err(e) => {
                    why = format!(" ({e})");
                    STEP_MS * 4
                }
            };
        }
        if back(d, &old, none) {
            r.secs = ((d.now() - t0) as f64 / 100.0).round() / 10.0;
            d.sleep(SETTLE_MS);
            // one that went down again at once is not back
            if look(d, &old).0 {
                let now = mine(d);
                (r.after, r.left) = (Sum::of(&now), now.iter().filter(|p| among(&old, p)).count());
                return r;
            }
        }
    }
    let now = mine(d);
    (r.after, r.left) = (Sum::of(&now), now.iter().filter(|p| among(&old, p)).count());
    r.error = Some(format!("{}{why}. {HELP}", if now.len() > r.left { "Explorer runs again, but the taskbar did not come back" } else { "Explorer did not come back" }));
    r
}

/// One restart at a time (`turn`: the name both the window and the command take), and its line in the log.
fn run(d: &mut impl Desk, turn: &str, store: &Path, by: &str) -> Result<String, String> {
    let Some(_turn) = win::Turn::take(turn) else { return Err(BUSY.into()) };
    let ts = crate::util::now_secs();
    let r = restart_on(d);
    let mut w = r.words();
    if let Err(e) = crate::storage::append_durable(store, "events", ts, &r.row(ts, by)) {
        w += &format!(" It could not be written to the log: {e}.");
    }
    if r.error.is_none() { Ok(w) } else { Err(w) }
}
/// Restarts this session's Explorer; takes up to a minute and a half when it does not come back. `by`: "button" or "command".
pub fn restart(root: &Path, by: &str) -> Result<String, String> {
    run(&mut win::Real::new(), TURN, &crate::util::data_dir(root).join("store"), by)
}
/// The command: Ctrl+C and Ctrl+Break no longer end it half way, which could leave the desktop empty. (A handler of its own,
/// not the ignore switch: a program that is started takes over that one, see `start_free`.)
pub fn restart_command(root: &Path) -> Result<String, String> {
    use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};
    unsafe extern "system" fn stay(event: u32) -> i32 {
        matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) as i32
    }
    unsafe { SetConsoleCtrlHandler(Some(stay), 1) };
    restart(root, "command")
}
/// A restart runs now, here or in another program of this session.
pub fn running() -> bool {
    crate::kin::exists_exact(TURN)
}
pub use win::copying;

mod win {
    use super::{Desk, Proc};
    use crate::collectors::live;
    use crate::kin::wide;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
    use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, IsWindowVisible};

    const EXE: &str = "explorer.exe";

    /// Held while a restart runs, by whichever process does it; gone with it.
    pub struct Turn(HANDLE);
    impl Turn {
        pub fn take(name: &str) -> Option<Turn> {
            let w = wide(name);
            let h = unsafe { CreateMutexW(null(), 0, w.as_ptr()) };
            let there = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            // (none: an elevated one holds it)
            if h.is_null() {
                return None;
            }
            let t = Turn(h);
            (!there).then_some(t)
        }
    }
    impl Drop for Turn {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Top windows of a class: (is it shown, its process).
    fn windows_of(class: &str) -> Vec<(bool, u32)> {
        let (c, mut h, mut v) = (wide(class), null_mut(), Vec::new());
        while v.len() < 100 {
            unsafe {
                h = FindWindowExW(null_mut(), h, c.as_ptr(), null());
                if h.is_null() {
                    break;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(h, &mut pid);
                v.push((IsWindowVisible(h) != 0, pid));
            }
        }
        v
    }
    /// Explorer's own progress window is open: it copies, moves or deletes files now.
    pub fn copying() -> bool {
        windows_of("OperationStatusWindow").into_iter().any(|(shown, pid)| shown && live::exe_path(pid).is_some_and(|p| live::exe_name(&p).eq_ignore_ascii_case(EXE)))
    }

    pub struct Real {
        parent: HANDLE,
        born: std::time::Instant,
    }
    impl Real {
        pub fn new() -> Real {
            Real { parent: null_mut(), born: std::time::Instant::now() }
        }
        /// Starts a program as a child of the session's shell host. From there it gets what Explorer has at sign-in: the
        /// user's own rights (not elevated), no lowered priority, and no job, so it does not end with Paceline.
        pub fn start_free(&self, exe: &str, args: &str, more: u32) -> Result<u32, String> {
            let (app, mut line, home) = (wide(exe), wide(&format!("\"{exe}\"{args}")), wide(&windows_dir()));
            unsafe {
                let mut size = 0usize;
                InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
                let mut room = vec![0usize; size / std::mem::size_of::<usize>() + 1];
                let list = room.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
                if InitializeProcThreadAttributeList(list, 1, 0, &mut size) == 0 {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                let parent = self.parent;
                let set = UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize, &parent as *const HANDLE as *const c_void, std::mem::size_of::<HANDLE>(), null_mut(), null());
                if set == 0 {
                    let e = std::io::Error::last_os_error();
                    DeleteProcThreadAttributeList(list);
                    return Err(e.to_string());
                }
                // the user's own variables, not Paceline's: every program started from the desktop gets them
                let (mut token, mut env): (HANDLE, *mut c_void) = (null_mut(), null_mut());
                if OpenProcessToken(parent, TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) != 0 {
                    if CreateEnvironmentBlock(&mut env, token, 0) == 0 {
                        env = null_mut();
                    }
                    CloseHandle(token);
                }
                let mut si: STARTUPINFOEXW = std::mem::zeroed();
                si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
                si.lpAttributeList = list;
                let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
                let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_DEFAULT_ERROR_MODE | NORMAL_PRIORITY_CLASS | more;
                // Whoever ignores Ctrl+C (some shells do) hands that on to all it starts: every console opened from this Explorer
                // would have a dead Ctrl+C.
                windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
                let ok = CreateProcessW(app.as_ptr(), line.as_mut_ptr(), null(), null(), 0, flags, env, home.as_ptr(), &si as *const STARTUPINFOEXW as *const STARTUPINFOW, &mut pi) != 0;
                let e = std::io::Error::last_os_error();
                DeleteProcThreadAttributeList(list);
                if !env.is_null() {
                    DestroyEnvironmentBlock(env);
                }
                if !ok {
                    return Err(e.to_string());
                }
                CloseHandle(pi.hThread);
                CloseHandle(pi.hProcess);
                Ok(pi.dwProcessId)
            }
        }
        fn close(&mut self) {
            if !self.parent.is_null() {
                unsafe { CloseHandle(self.parent) };
                self.parent = null_mut();
            }
        }
    }
    impl Drop for Real {
        fn drop(&mut self) {
            self.close();
        }
    }
    pub fn windows_dir() -> String {
        let mut b = [0u16; 512];
        let n = unsafe { GetSystemWindowsDirectoryW(b.as_mut_ptr(), b.len() as u32) } as usize;
        if n == 0 || n >= b.len() { "C:\\Windows".into() } else { String::from_utf16_lossy(&b[..n]) }
    }
    impl Desk for Real {
        fn session(&self) -> u32 {
            live::session_of(std::process::id()).unwrap_or(0)
        }
        fn ready(&mut self) -> Result<(), String> {
            self.close();
            let me = self.session();
            for s in live::snapshot().iter().filter(|s| s.session == me && s.exe.eq_ignore_ascii_case("sihost.exe")) {
                self.parent = unsafe { OpenProcess(PROCESS_CREATE_PROCESS | PROCESS_QUERY_LIMITED_INFORMATION, 0, s.pid) };
                if !self.parent.is_null() {
                    return Ok(());
                }
            }
            Err("Paceline found no way to start it again from here (sihost.exe of your session does not answer)".into())
        }
        fn list(&mut self) -> Vec<Proc> {
            // (one without a thread has ended, and only a handle keeps it)
            // An empty list is Windows' refusal, not a PC without processes: asked again, or a running Explorer would pass for a new one.
            let mut all = live::snapshot();
            for _ in 0..20 {
                if !all.is_empty() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
                all = live::snapshot();
            }
            all.iter().filter(|s| s.exe.eq_ignore_ascii_case(EXE) && s.threads > 0).map(|s| Proc { pid: s.pid, created: s.created, session: s.session, handles: s.handles, threads: s.threads, ram: s.private_ws }).collect()
        }
        fn end(&mut self, p: &Proc) -> bool {
            unsafe {
                let h = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, p.pid);
                if h.is_null() {
                    return false;
                }
                // the very process that was listed, not one that got its number since
                let same = live::handle_identity(h).is_some_and(|(path, created)| created == p.created && live::exe_name(&path).eq_ignore_ascii_case(EXE));
                let ok = same && TerminateProcess(h, 1) != 0;
                CloseHandle(h);
                ok
            }
        }
        fn start(&mut self) -> Result<(), String> {
            self.start_free(&format!("{}\\{EXE}", windows_dir()), "", 0).map(|_| ())
        }
        fn taskbar(&mut self) -> Vec<u32> {
            windows_of("Shell_TrayWnd").into_iter().map(|w| w.1).collect()
        }
        fn now(&self) -> u64 {
            self.born.elapsed().as_millis() as u64
        }
        fn sleep(&mut self, ms: u64) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const ME: u32 = 1;
    /// A desktop with a clock of its own; the shell is process 100.
    #[derive(Default)]
    struct Fake {
        t: u64,
        procs: Vec<Proc>,
        bar: Option<u32>,
        /// Windows refuses to end these
        refused: Vec<u32>,
        /// an accepted end takes this long
        slow: u64,
        ending: Vec<(u64, u32)>,
        /// Windows starts a new shell so long after the old one ended; none = AutoRestartShell 0
        by_itself: Option<u64>,
        /// what each start of ours does: the ms until its taskbar (none = a process without one), or an error
        starts: VecDeque<Result<Option<u64>, String>>,
        /// (process there, taskbar there, pid)
        coming: Vec<(u64, u64, u32)>,
        started: usize,
        asked: Vec<u32>,
        no_host: bool,
    }
    fn p(pid: u32, session: u32) -> Proc {
        Proc { pid, created: pid as u64 * 10, session, handles: 1000, threads: 50, ram: 100 << 20 }
    }
    fn desk(more: &[Proc]) -> Fake {
        let mut procs = vec![p(100, ME)];
        procs.extend_from_slice(more);
        Fake { procs, bar: Some(100), ..Default::default() }
    }
    impl Fake {
        fn tick(&mut self) {
            let t = self.t;
            for (_, pid) in self.ending.iter().filter(|e| e.0 <= t) {
                self.procs.retain(|x| x.pid != *pid);
                self.coming.retain(|c| c.2 != *pid);
                if self.bar == Some(*pid) {
                    self.bar = None;
                    // (once: what it does after that is up to each case)
                    self.coming.extend(self.by_itself.take().map(|ms| (t + ms, t + ms + 500, 200)));
                }
            }
            self.ending.retain(|e| e.0 > t);
            for &(there, bar, pid) in &self.coming {
                if t >= there && !self.procs.iter().any(|x| x.pid == pid) {
                    self.procs.push(Proc { handles: 300, threads: 20, ram: 40 << 20, ..p(pid, ME) });
                }
                if t >= bar {
                    self.bar = Some(pid);
                }
            }
        }
    }
    impl Desk for Fake {
        fn session(&self) -> u32 {
            ME
        }
        fn ready(&mut self) -> Result<(), String> {
            if self.no_host { Err("no host".into()) } else { Ok(()) }
        }
        fn list(&mut self) -> Vec<Proc> {
            self.tick();
            self.procs.clone()
        }
        fn end(&mut self, p: &Proc) -> bool {
            self.asked.push(p.pid);
            let ok = !self.refused.contains(&p.pid);
            if ok {
                self.ending.push((self.t + self.slow, p.pid));
            }
            ok
        }
        fn start(&mut self) -> Result<(), String> {
            self.started += 1;
            let after = self.starts.pop_front().unwrap_or(Err("nothing more".into()))?;
            self.coming.push((self.t, after.map_or(u64::MAX, |ms| self.t + ms), 300 + self.started as u32));
            Ok(())
        }
        fn taskbar(&mut self) -> Vec<u32> {
            self.tick();
            self.bar.into_iter().collect()
        }
        fn now(&self) -> u64 {
            self.t
        }
        fn sleep(&mut self, ms: u64) {
            self.t += ms;
        }
    }

    #[test]
    fn windows_brings_it_back_by_itself() {
        let mut d = Fake { by_itself: Some(1200), ..desk(&[]) };
        let r = restart_on(&mut d);
        assert_eq!((r.error.clone(), d.started, r.started, r.left), (None, 0, false, 0));
        assert!(r.secs > 1.0 && r.secs < 3.0, "{}", r.secs);
        assert_eq!((r.before.handles, r.before.ram_mb, r.after.handles, r.after.threads, r.after.ram_mb), (1000, 100, 300, 20, 40));
    }
    /// The laptop of 2026-12-28: AutoRestartShell 0, nothing came back in 20 s.
    #[test]
    fn with_auto_restart_shell_off_paceline_starts_it() {
        let mut d = Fake { starts: [Ok(Some(1500))].into(), ..desk(&[]) };
        let r = restart_on(&mut d);
        assert_eq!((r.error.clone(), d.started, r.started, d.bar), (None, 1, true, Some(301)));
        assert!(r.secs >= 5.0 && r.secs < 10.0, "Windows had its moment, no more: {}", r.secs);
        assert!(r.words().contains("so Paceline did"), "{}", r.words());
    }
    #[test]
    fn it_is_started_once_more_and_then_the_owner_is_told_what_to_do() {
        // the first start fails, the second one works
        let mut d = Fake { starts: [Err("denied".into()), Ok(Some(500))].into(), ..desk(&[]) };
        assert_eq!((restart_on(&mut d).error, d.started), (None, 2));
        // a process without a taskbar is no shell
        let mut d = Fake { starts: [Ok(None), Ok(None)].into(), ..desk(&[]) };
        let r = restart_on(&mut d);
        let e = r.error.clone().unwrap();
        assert!(d.started == 2 && e.contains("the taskbar did not come back") && e.contains("Ctrl+Shift+Esc") && e.contains("Run new task") && e.contains("explorer"), "{} {e}", d.started);
        assert!(d.t < 85_000, "a closing window waits 90 s: {}", d.t);
        // no process at all
        let mut d = Fake { starts: [Err("denied".into()), Err("denied".into())].into(), ..desk(&[]) };
        let e = restart_on(&mut d).error.unwrap();
        assert!(d.started == 2 && e.starts_with("Explorer did not come back (denied). Press Ctrl+Shift+Esc"), "{e}");
    }
    #[test]
    fn one_that_goes_down_again_at_once_is_not_back() {
        let mut d = Fake { by_itself: Some(500), starts: [Ok(Some(500))].into(), ..desk(&[]) };
        d.ending.push((2_000, 200));
        let r = restart_on(&mut d);
        assert_eq!((r.error, d.started, d.bar), (None, 1, Some(301)));
    }
    #[test]
    fn what_windows_does_not_let_go_is_said() {
        // a folder process stays: the shell is new all the same, and nobody waited for it
        let mut d = Fake { refused: vec![102], by_itself: Some(500), ..desk(&[p(102, ME)]) };
        let r = restart_on(&mut d);
        assert_eq!((r.error.clone(), r.left, r.after.processes), (None, 1, 2));
        assert!(r.secs < 3.0 && r.words().contains("1 of its processes could not be ended"), "{} {}", r.secs, r.words());
        assert_eq!(d.asked, [100, 102, 102], "asked once more");
        // the shell itself stays: it runs on, and no second one is started over it
        let mut d = Fake { refused: vec![100], ..desk(&[p(102, ME)]) };
        let r = restart_on(&mut d);
        assert!(r.error.unwrap().contains("runs on as before") && d.started == 0 && d.bar == Some(100));
    }
    /// Its end was accepted but takes long: never taken for "it runs on", as the desktop would be left empty.
    #[test]
    fn a_shell_that_ends_late_is_still_replaced() {
        let mut d = Fake { slow: 18_000, starts: [Ok(Some(500)), Ok(Some(500))].into(), ..desk(&[]) };
        let r = restart_on(&mut d);
        assert!(r.error.is_none() && d.bar.is_some_and(|b| b > 300), "{:?} {:?}", r.error, d.bar);
    }
    #[test]
    fn folder_processes_go_too_and_another_session_is_never_touched() {
        let mut d = Fake { by_itself: Some(500), ..desk(&[p(102, ME), p(103, ME), p(900, 2)]) };
        let r = restart_on(&mut d);
        assert_eq!((d.asked.clone(), r.before.processes, r.before.handles, r.after.processes), (vec![100, 102, 103], 3, 3000, 1));
        assert!(d.procs.contains(&p(900, 2)));
    }
    #[test]
    fn an_empty_desktop_gets_its_explorer_at_once() {
        let mut d = Fake { starts: [Ok(Some(500))].into(), ..Default::default() };
        let r = restart_on(&mut d);
        assert!(r.error.is_none() && d.asked.is_empty() && r.secs < 2.0, "{:?} {}", r.error, r.secs);
    }
    #[test]
    fn nothing_is_ended_when_it_could_not_be_started_again() {
        let mut d = Fake { no_host: true, ..desk(&[]) };
        let r = restart_on(&mut d);
        assert!(r.error.unwrap().contains("left as it is") && d.asked.is_empty() && d.bar == Some(100));
    }
    #[test]
    fn a_second_one_at_the_same_time_does_nothing_and_each_restart_is_one_line() {
        let s = crate::util::test_dir("explorer");
        let turn = format!("Local\\PacelineExplorerTest{}", std::process::id());
        let lines = || crate::storage::Store::new(&s, 30, u64::MAX).read_all("events");
        let first = win::Turn::take(&turn).unwrap();
        let mut d = Fake { by_itself: Some(500), ..desk(&[]) };
        assert_eq!(run(&mut d, &turn, &s, "button"), Err(BUSY.into()));
        assert!(d.asked.is_empty() && lines().is_empty());
        drop(first);
        assert!(run(&mut d, &turn, &s, "button").unwrap().starts_with("Explorer is back after"));
        let mut d = Fake { ..desk(&[]) };
        assert!(run(&mut d, &turn, &s, "command").unwrap_err().contains("Run new task"));
        let l: Vec<Value> = lines().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(l.len(), 2);
        let (ok, w) = told(&l[0]).unwrap();
        assert!(ok && w.starts_with("asked for with the button; back after") && w.contains("handles 1000 before, 300 after") && w.contains("threads 50 before, 20 after") && w.contains("RAM in MB 100 before, 40 after"), "{w}");
        let (ok, w) = told(&l[1]).unwrap();
        assert!(!ok && w.starts_with("asked for with the command; Explorer did not come back"), "{w}");
        assert_eq!(told(&json!({"ts": 1, "event": "config reloaded"})), None);
    }
    /// ConsoleFlags of the process' own start parameters: 1 = it ignores Ctrl+C.
    fn ignores_ctrl_c(pid: u32) -> bool {
        use windows_sys::Wdk::System::Threading::NtQueryInformationProcess;
        use windows_sys::Win32::{Foundation::CloseHandle, System::Diagnostics::Debug::ReadProcessMemory, System::Threading::*};
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            let (mut info, mut params, mut flags) = ([0usize; 6], 0usize, 0u32);
            let st = NtQueryInformationProcess(h, 0, info.as_mut_ptr() as *mut _, 48, std::ptr::null_mut());
            let a = ReadProcessMemory(h, (info[1] + 0x20) as *const _, &mut params as *mut usize as *mut _, 8, std::ptr::null_mut());
            let b = ReadProcessMemory(h, (params + 0x18) as *const _, &mut flags as *mut u32 as *mut _, 4, std::ptr::null_mut());
            CloseHandle(h);
            assert!(st == 0 && a != 0 && b != 0);
            flags & 1 != 0
        }
    }
    /// The real start, with a ping instead of Explorer: from a program whose children end with it, what is started this way
    /// is in no job, at normal CPU, disk and memory priority. (Needs a signed-in desktop.)
    #[test]
    fn what_it_starts_does_not_end_with_paceline_and_is_not_slowed() {
        use windows_sys::Win32::{Foundation::CloseHandle, System::JobObjects::IsProcessInJob, System::Threading::*};
        crate::kin::children_end_with_me();
        let mut d = win::Real::new();
        if let Err(e) = d.ready() {
            println!("not run here: {e}");
            return;
        }
        let in_job = |pid: u32| unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            let mut yes = -1;
            IsProcessInJob(h, std::ptr::null_mut(), &mut yes);
            CloseHandle(h);
            yes
        };
        let ping = format!("{}\\System32\\ping.exe", win::windows_dir());
        let mut plain = crate::util::hidden(&ping).args(["-n", "3", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        // as from a shell that ignores Ctrl+C
        unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1) };
        let deaf = crate::util::hidden(&ping).args(["-n", "3", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let free = d.start_free(&ping, " -n 3 127.0.0.1", CREATE_NO_WINDOW).unwrap();
        assert_eq!((ignores_ctrl_c(deaf.id()), ignores_ctrl_c(free)), (true, false));
        assert_eq!((in_job(plain.id()), in_job(free)), (1, 0));
        // normal: class 0x20, disk 2, memory 5
        assert_eq!(crate::collectors::live::priorities(free), Some((0x20, 2, 5)));
        let _ = plain.kill();
        let _ = plain.wait();
    }
}
