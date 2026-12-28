//! Who ends with whom. Every program Paceline starts ends when its owner ends, also after a crash
//! or a forced end: Windows closes the owner's job object then, and that ends whatever is in it.
//! Three programs are on purpose in nobody's job: the starter, the launcher and the engine. A crash
//! of the tray program must never stop the engine, and an engine that is killed leaves apps slowed.
//! (An Explorer that Paceline starts again is Windows' own and in no job of ours either: src/explorer.rs.)
//! Instead the engine watches its launcher and, when that is gone, undoes everything and ends (Owner).
//!
//! A part that stops answering is ended and started again: the engine by the launcher (Beat), the
//! tray program by the launcher (HubWatch), the launcher, the plugins and the window by the tray
//! program. Every restart waits longer than the one before it (Pause), so a part that cannot run is
//! never started in a loop.
use std::path::Path;

/// The waits before the next start of a part that ended by itself, seconds.
pub const PAUSES: [f64; 7] = [10.0, 20.0, 40.0, 80.0, 160.0, 320.0, 600.0];
/// A part that ran this long is well again: the next wait is the short one.
pub const WELL_SECS: f64 = 600.0;
/// No sign of life for this long (time the PC was awake) = hung.
pub const HUNG_SECS: f64 = 180.0;

/// The growing wait between two starts. Times are awake seconds (util::awake_secs).
#[derive(Default, Clone, Debug)]
pub struct Pause {
    n: usize,
    until: f64,
}
impl Pause {
    /// The part ended after `ran` seconds; returns how long to wait before its next start.
    pub fn ended(&mut self, now: f64, ran: f64) -> f64 {
        if ran >= WELL_SECS {
            self.n = 0;
        }
        let wait = PAUSES[self.n.min(PAUSES.len() - 1)];
        self.n += 1;
        self.until = now + wait;
        wait
    }
    pub fn ready(&self, now: f64) -> bool {
        now >= self.until
    }
    /// The owner asked for it: no wait.
    pub fn clear(&mut self) {
        *self = Pause::default();
    }
}

/// Tells "no sign of life" from "the watcher itself did not run": a watcher that was held up (all of
/// Paceline paused, a frozen PC) starts counting again.
#[derive(Default, Clone, Debug)]
pub struct Silence {
    last: f64,
    looked: f64,
}
impl Silence {
    /// `alive`: a sign of life since the last look. True = hung.
    pub fn look(&mut self, now: f64, alive: bool, limit: f64) -> bool {
        if alive || self.looked == 0.0 || now - self.looked > 15.0 {
            self.last = now;
        }
        self.looked = now;
        now - self.last > limit
    }
}

/// Gives back to Windows what a waiting process used once and no longer needs: 20 s after it started, then every 10 minutes.
/// Not for the engine, whose pages must stay in memory (it has to act while the PC chokes).
#[cfg(windows)]
pub struct Rest(f64);
#[cfg(windows)]
impl Default for Rest {
    fn default() -> Self {
        Rest(crate::util::awake_secs() + 20.0)
    }
}
#[cfg(windows)]
impl Rest {
    pub fn look(&mut self) {
        let now = crate::util::awake_secs();
        if now >= self.0 {
            self.0 = now + 600.0;
            use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
            unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
        }
    }
}

/// "-" and 12 hex digits of the folder's hash: names of the tray program's own things (one per install folder).
pub fn instance_id(dir: &Path) -> String {
    let d = dir.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
    format!("-{}", crate::util::sha256_hex(d.as_bytes())[..12].to_uppercase())
}
pub fn app_mutex(dir: &Path) -> String {
    format!("Local\\PacelineApp{}", instance_id(dir))
}
/// The class of the tray program's hidden window.
pub fn hub_class(dir: &Path) -> String {
    format!("PacelineHub{}", instance_id(dir))
}
pub const ENGINE_BEAT: &str = "Local\\PacelineEngineBeat";
pub const LAUNCHER_BEAT: &str = "Local\\PacelineLauncherBeat";

#[cfg(windows)]
pub use win::*;
#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0};
    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG};

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// A job whose programs end when its last handle closes: when this process ends, however it ends.
    pub struct Kin(HANDLE);
    unsafe impl Send for Kin {}
    unsafe impl Sync for Kin {}
    impl Kin {
        pub fn new() -> Kin {
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                let mut l: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                l.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(h, JobObjectExtendedLimitInformation, &l as *const _ as _, std::mem::size_of_val(&l) as u32);
                Kin(h)
            }
        }
        /// The child and everything it starts from now on end with this process.
        pub fn adopt(&self, c: &std::process::Child) -> bool {
            unsafe { AssignProcessToJobObject(self.0, c.as_raw_handle() as HANDLE) != 0 }
        }
    }
    impl Drop for Kin {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Every program this process starts from now on ends with it (this process joins its own job, and
    /// what it starts is born into it). Not for the starter and the launcher: the engine outlives them.
    pub fn children_end_with_me() {
        static JOB: OnceLock<Kin> = OnceLock::new();
        let k = JOB.get_or_init(Kin::new);
        unsafe { AssignProcessToJobObject(k.0, GetCurrentProcess()) };
    }

    /// A sign of life between two processes: an event the one sets in its loop and the other reads.
    pub struct Beat(HANDLE);
    unsafe impl Send for Beat {}
    unsafe impl Sync for Beat {}
    impl Beat {
        pub fn new(name: &str) -> Beat {
            let w = wide(&crate::util::instance_name(name));
            Beat(unsafe { CreateEventW(std::ptr::null(), 0, 0, w.as_ptr()) })
        }
        pub fn set(&self) {
            unsafe { SetEvent(self.0) };
        }
        /// Set since the last look?
        pub fn take(&self) -> bool {
            unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
        }
    }
    impl Drop for Beat {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }
    /// The engine's own sign of life (its loop, and the waits of its undo).
    pub fn engine_beat() {
        static B: OnceLock<Beat> = OnceLock::new();
        B.get_or_init(|| Beat::new(ENGINE_BEAT)).set();
    }

    /// Another process, held open: a reused pid can never be taken for it.
    pub struct Owner(HANDLE);
    unsafe impl Send for Owner {}
    impl Owner {
        pub fn of(pid: u32) -> Option<Owner> {
            let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            (!h.is_null()).then_some(Owner(h))
        }
        pub fn gone(&self) -> bool {
            self.wait(0)
        }
        /// True when it ended within `ms`.
        pub fn wait(&self, ms: u32) -> bool {
            unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
        }
    }
    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Ends a process by its id, only when its program is `exe` (a reused id is left alone).
    pub fn end(pid: u32, exe: &Path) -> bool {
        if !crate::collectors::live::exe_path(pid).is_some_and(|p| p.eq_ignore_ascii_case(&exe.to_string_lossy())) {
            return false;
        }
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if h.is_null() {
                return false;
            }
            let ok = TerminateProcess(h, 9) != 0;
            CloseHandle(h);
            ok
        }
    }
    /// A window of this class: (its handle, its process).
    pub fn window_of(class: &str) -> Option<(HWND, u32)> {
        unsafe {
            let h = FindWindowW(wide(class).as_ptr(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid);
            Some((h, pid))
        }
    }
    /// Does the window's thread take messages? (waits up to `ms`)
    pub fn answers(h: HWND, ms: u32) -> bool {
        let mut r = 0usize;
        unsafe { SendMessageTimeoutW(h, 0, 0, 0, SMTO_ABORTIFHUNG, ms, &mut r) != 0 }
    }

    /// The launcher's watch over the tray program: while the engine runs there is always one tray icon.
    /// Only a tray program that was there is brought back (an engine run alone stays alone), and not one
    /// that is being closed.
    pub struct HubWatch {
        class: String,
        mutex: String,
        exe: std::path::PathBuf,
        seen: bool,
        gone: f64,
        quiet: Silence,
        born: f64,
        pause: Pause,
        due: f64,
        stop: std::path::PathBuf,
    }
    impl HubWatch {
        pub fn new(root: &Path) -> HubWatch {
            HubWatch { class: hub_class(root), mutex: app_mutex(root), exe: root.join("PacelineApp.exe"), seen: false, gone: 0.0, quiet: Silence::default(), born: 0.0, pause: Pause::default(), due: 0.0, stop: root.join("state").join("stop") }
        }
        /// Every pass of the launcher's loop (2 s); looks every 6 s.
        pub fn tick(&mut self, now: f64) {
            if now < self.due {
                return;
            }
            self.due = now + 6.0;
            // (exact names: the tray program has one per folder, whatever PACELINE_INSTANCE says)
            if exists_exact(&self.mutex) {
                if self.gone > 0.0 || !self.seen {
                    self.born = now;
                    self.quiet = Silence::default();
                }
                (self.seen, self.gone) = (true, 0.0);
                // a tray program of an older version has no such window: not judged
                let Some((h, pid)) = window_of(&self.class) else { return };
                let ok = answers(h, 3000);
                if self.quiet.look(crate::util::awake_secs(), ok, 60.0) {
                    end(pid, &self.exe);
                }
                return;
            }
            if !self.seen || self.stop.exists() || exists_exact(&format!("{}.Exiting", self.mutex)) {
                return;
            }
            if self.gone == 0.0 {
                self.gone = now;
                self.pause.ended(now, now - self.born);
            }
            if self.pause.ready(now) && self.exe.exists() {
                self.gone = now;
                self.pause.ended(now, 0.0);
                let _ = crate::util::hidden(&self.exe.to_string_lossy()).arg("--tray").current_dir(self.exe.parent().unwrap_or(Path::new("."))).spawn();
            }
        }
    }
    /// A named event or mutex with exactly this name is there.
    pub fn exists_exact(name: &str) -> bool {
        unsafe {
            let w = wide(name);
            for h in [OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, w.as_ptr()), OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, w.as_ptr())] {
                if !h.is_null() {
                    CloseHandle(h);
                    return true;
                }
            }
            false
        }
    }
}
#[cfg(not(windows))]
pub fn children_end_with_me() {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_restart_waits_longer_and_a_long_run_starts_over() {
        let mut p = Pause::default();
        assert!(p.ready(0.0));
        let waits: Vec<f64> = (0..9).map(|i| p.ended(i as f64, 1.0)).collect();
        assert_eq!(waits, vec![10.0, 20.0, 40.0, 80.0, 160.0, 320.0, 600.0, 600.0, 600.0]);
        assert!(!p.ready(600.0) && p.ready(608.0));
        assert_eq!(p.ended(5000.0, 700.0), 10.0, "it ran 700 s: well again");
        p.clear();
        assert!(p.ready(5000.0));
    }
    #[test]
    fn silence_is_hung_only_when_the_watcher_was_watching() {
        let mut s = Silence::default();
        assert!(!s.look(100.0, false, 60.0), "the first look starts the count");
        for t in 1..=30 {
            assert!(!s.look(100.0 + t as f64 * 2.0, false, 60.0), "{t}");
        }
        assert!(s.look(162.0, false, 60.0));
        assert!(!s.look(164.0, true, 60.0), "a sign of life");
        assert!(!s.look(400.0, false, 60.0), "the watcher itself was held up for minutes");
        assert!(!s.look(402.0, false, 60.0));
    }
    #[test]
    fn the_folder_names_its_tray_program_as_the_older_one_does() {
        // the name version 0.3.0 gives this folder: both must see each other as the same one
        assert_eq!(instance_id(Path::new("C:\\Apps\\Some\\")), instance_id(Path::new("c:/apps/some")));
        assert_eq!(instance_id(Path::new("x")).len(), 13);
    }
    #[cfg(windows)]
    #[test]
    fn a_child_ends_with_its_owners_job() {
        let k = Kin::new();
        let mut c = crate::util::hidden("ping.exe").args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        assert!(k.adopt(&c));
        assert!(c.try_wait().unwrap().is_none());
        drop(k);
        for _ in 0..100 {
            if c.try_wait().unwrap().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = c.kill();
        panic!("the child outlived the job");
    }
}
