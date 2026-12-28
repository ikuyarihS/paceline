//! The tray program: the one part of the app that always runs. It draws the tray icon (the only Paceline icon), runs the
//! signal bus and the plugins, starts the engine, says what the owner should know, follows updates, and opens the window,
//! which is its own process and ends when it is closed (src/app/window). Nothing here stops the engine but the owner's
//! Exit or Off: the engine is in nobody's job, and its launcher brings this program back when it ends by itself (src/kin.rs).
//!
//! Two threads: this one has the icon and only draws; the worker asks the engine, watches the parts and hands over what to
//! show. A menu action runs on a thread of its own, one at a time.
use crate::{base::*, bus, engine, plugins, switch, updates, window};
use paceline::kin::{self, Beat, Pause, Silence};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Messages to the hidden window. The window process sends OPEN, EXIT and NUDGE too (by the class name).
pub const WM_TRAY: u32 = WM_APP + 1;
pub const WM_SHOW: u32 = WM_APP + 2;
pub const WM_OPEN: u32 = WM_APP + 3;
pub const WM_EXIT: u32 = WM_APP + 4;
/// Something the worker looks at changed (a plugin's switch, the update choice): look now.
pub const WM_NUDGE: u32 = WM_APP + 5;
const WM_DONE: u32 = WM_APP + 6;
const WM_RELAUNCH: u32 = WM_APP + 7;
/// Open the settings file in Notepad. Asked for by the window, started here: what the window starts ends with it, and an
/// editor with unsaved text must not.
pub const WM_SETTINGS: u32 = WM_APP + 8;
/// The window's own message: come to the front.
pub const WM_FRONT: u32 = WM_APP + 20;

pub const M_UPDATE: usize = 1;
pub const M_OPEN: usize = 2;
pub const M_ON: usize = 3;
pub const M_FELT: usize = 4;
pub const M_LEARN: usize = 5;
pub const M_BOOT: usize = 6;
pub const M_EXIT: usize = 7;

/// Enter on the icon (shellapi.h: NIN_SELECT with its key flag).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
/// How often the worker looks when nobody asks it to.
const LOOK_SECS: u64 = 10;
/// The window does not answer for this long: ended and opened again.
const WINDOW_HUNG: f64 = 30.0;

#[derive(Default, Clone)]
struct Seen {
    tip: String,
    dot: bool,
    /// the update item: (its words, can be clicked)
    update: Option<(String, bool)>,
    learning: bool,
    engine: bool,
    boot: bool,
    say: Vec<String>,
}
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
fn seen() -> MutexGuard<'static, Option<Seen>> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}
static HOST: Mutex<Option<plugins::Host>> = Mutex::new(None);
fn host<T>(f: impl FnOnce(&mut plugins::Host) -> T) -> T {
    f(HOST.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default))
}
static HWND_: AtomicIsize = AtomicIsize::new(0);
static EXITING: AtomicBool = AtomicBool::new(false);
static ACTING: AtomicBool = AtomicBool::new(false);
static WAKE: Mutex<Option<Sender<()>>> = Mutex::new(None);
/// The window's process id, 0 = closed.
static WINDOW: AtomicU32 = AtomicU32::new(0);
/// When the window was asked for while its process was there without a window (unix ms).
static ASKED: AtomicU64 = AtomicU64::new(0);
static BOOT_READ: AtomicBool = AtomicBool::new(false);
static TASKBAR: AtomicU32 = AtomicU32::new(0);

fn hwnd() -> HWND {
    HWND_.load(SeqCst) as HWND
}
fn send(msg: u32) {
    unsafe { PostMessageW(hwnd(), msg, 0, 0) };
}
fn wake() {
    if let Some(t) = WAKE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = t.send(());
    }
}
/// Shows a tray message. A test copy never shows one on the owner's screen: it goes to app.log.
pub fn balloon(text: &str) {
    if is_test() {
        return log(&format!("tray message: {text}"));
    }
    seen().get_or_insert_with(Default::default).say.push(text.to_string());
    send(WM_SHOW);
}
/// Windows cuts a tray message at 255 characters, in the middle of a word.
fn short(text: &str) -> String {
    let u: Vec<u16> = text.encode_utf16().collect();
    if u.len() <= 255 {
        return text.to_string();
    }
    let t = String::from_utf16_lossy(&u[..251]);
    format!("{} ...", t.rsplit_once(' ').map_or(t.as_str(), |x| x.0))
}

/// Tells the tray program of this folder something, from the window's process.
pub fn tell(msg: u32) -> bool {
    kin::window_of(&kin::hub_class(&dir())).is_some_and(|(h, pid)| unsafe {
        AllowSetForegroundWindow(pid);
        PostMessageW(h, msg, 0, 0) != 0
    })
}
pub fn window_class() -> String {
    format!("PacelineWindow{}", kin::instance_id(&dir()))
}

/// Runs until Exit. `open`: with the window. `show`: the event a second start of the app sets.
pub fn run(open: bool, show: HANDLE) -> i32 {
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let class = ids(&kin::hub_class(&dir()));
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), style: 0, cbClsExtra: 0, cbWndExtra: 0, hIcon: std::ptr::null_mut(), hCursor: std::ptr::null_mut(), hbrBackground: std::ptr::null_mut(), lpszMenuName: std::ptr::null() };
        RegisterClassW(&wc);
        TASKBAR.store(RegisterWindowMessageW(ids("TaskbarCreated").as_ptr()), SeqCst);
        // a hidden top-level window (not a message-only one: those never hear that Explorer started again)
        let h = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), ids("Paceline tray").as_ptr(), WS_POPUP, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null());
        if h.is_null() {
            log("the tray program could not make its window");
            return 1;
        }
        HWND_.store(h as isize, SeqCst);
        // Explorer runs at a normal level even where this app is started as administrator: its message must get through
        ChangeWindowMessageFilterEx(h, TASKBAR.load(SeqCst), MSGFLT_ALLOW, std::ptr::null_mut());
        *seen() = Some(Seen { tip: "Paceline".into(), learning: true, ..Default::default() });
        forget_old_icon();
        icon(NIM_ADD);
        crate::step("bus and plugins");
        let port = bus_port();
        let bus_up = match bus::start(port) {
            Ok(()) => Some(port),
            Err(e) => {
                log(&format!("bus not started on 127.0.0.1:{port}: {e}"));
                None
            }
        };
        if open {
            open_window();
        }
        crate::step("engine");
        // Paceline switched off (app.json): stays off, Start with Windows included
        if switch::engine_wanted() {
            std::thread::spawn(first_start);
        }
        let (tx, rx) = channel();
        *WAKE.lock().unwrap() = Some(tx);
        std::thread::spawn(move || worker(rx, bus_up));
        let ev = show as usize;
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || loop {
                if WaitForSingleObject(ev as HANDLE, INFINITE) != WAIT_OBJECT_0 {
                    return;
                }
                send(WM_OPEN);
            })
            .ok();
        crate::step("done");
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        host(|h| h.stop_all());
    }
    0
}

/// At app start: the engine is started when it does not answer and no engine process runs; said when it cannot be.
fn first_start() {
    let Some(why) = engine::ensure(switch::engine_wanted).filter(|w| w != engine::NOT_WANTED) else { return wake() };
    balloon(&if why == engine::MISSING {
        "Paceline is not running: its engine is missing (not unpacked, or removed by an antivirus). Unpack the whole zip again, then run paceline.exe install.".to_string()
    } else {
        format!("Paceline is not running: its engine did not start. Exit Paceline and open it again. Reason: {why}.")
    });
}

// ---------- the worker ----------

struct Worker {
    engine_born: Option<f64>,
    engine_gone: u32,
    engine_pause: Pause,
    launcher: (Beat, Silence, bool),
    window_quiet: Silence,
    said: f64,
    trial: String,
    current: String,
    adopt_said: bool,
    say_taken: bool,
    sync_again: f64,
    rest: kin::Rest,
}

fn worker(rx: std::sync::mpsc::Receiver<()>, bus_up: Option<u16>) {
    let mut w = Worker {
        engine_born: None,
        engine_gone: 0,
        engine_pause: Pause::default(),
        launcher: (Beat::new(kin::LAUNCHER_BEAT), Silence::default(), false),
        window_quiet: Silence::default(),
        said: 0.0,
        trial: String::new(),
        current: VERSION.into(),
        adopt_said: false,
        say_taken: false,
        sync_again: 0.0,
        rest: kin::Rest::default(),
    };
    loop {
        if EXITING.load(SeqCst) {
            return;
        }
        let now = paceline::util::awake_secs();
        host(|h| {
            // (an Exit that came meanwhile has ended them: nothing starts again)
            if !EXITING.load(SeqCst) {
                h.tick(now, bus_up, bus::heard);
                bus::set_running(h.pids());
            }
        });
        w.engine(now);
        w.window(now);
        let up = w.updates(now);
        w.show(&up);
        // what the last look used is given back to Windows: at rest this program is a few MB
        w.rest.look();
        match rx.recv_timeout(Duration::from_secs(LOOK_SECS)) {
            Ok(()) => while rx.try_recv().is_ok() {},
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

impl Worker {
    /// The engine and its launcher are watched here: one that is gone though it is wanted is started again, after a wait
    /// that grows; a launcher that hangs is ended (its engine then undoes everything and ends too).
    fn engine(&mut self, now: f64) {
        static STARTING: AtomicBool = AtomicBool::new(false);
        let up = engine::process_running();
        if up {
            self.engine_born.get_or_insert(now);
            self.engine_gone = 0;
            let (beat, quiet, spoke) = &mut self.launcher;
            let alive = beat.take();
            *spoke |= alive;
            if quiet.look(now, alive, kin::HUNG_SECS) && *spoke {
                *spoke = false;
                let exe = dir().join("paceline.exe");
                let run = |p: &paceline::collectors::live::Proc| p.exe.eq_ignore_ascii_case("paceline.exe") && paceline::collectors::live::command_line(p.pid).is_some_and(|c| c.trim_end().ends_with(" run"));
                for p in paceline::collectors::live::processes().iter().filter(|p| run(p)) {
                    if kin::end(p.pid, &exe) {
                        log("the launcher gave no sign of life for 3 minutes: ended, the engine undoes its changes and starts again");
                    }
                }
            }
            return;
        }
        self.launcher.2 = false;
        // one look can fall between two engines (an update, a restart): only the second one counts
        self.engine_gone += 1;
        if self.engine_gone < 2 || STARTING.load(SeqCst) || !switch::engine_wanted() || engine::stop_asked() {
            return;
        }
        if let Some(b) = self.engine_born.take() {
            let wait = self.engine_pause.ended(now, now - b);
            log(&format!("the engine is gone though it is wanted: started again in {wait:.0} s"));
        }
        if self.engine_pause.ready(now) {
            self.engine_pause.ended(now, 0.0);
            STARTING.store(true, SeqCst);
            std::thread::spawn(|| {
                engine::ensure(switch::engine_wanted);
                STARTING.store(false, SeqCst);
                wake();
            });
        }
    }

    /// The window hangs: ended; its waiter opens it again.
    fn window(&mut self, now: f64) {
        let pid = WINDOW.load(SeqCst);
        if pid == 0 {
            self.window_quiet = Silence::default();
            return;
        }
        let Some((h, p)) = kin::window_of(&window_class()) else { return };
        // (closed while it restarts Explorer, it finishes that first and answers nobody meanwhile: that is no hang)
        if p == pid && self.window_quiet.look(now, kin::answers(h, 2000) || paceline::explorer::running(), WINDOW_HUNG) {
            log("the window did not answer for 30 s: ended and opened again");
            self.window_quiet = Silence::default();
            kin::end(pid, &dir().join("PacelineApp.exe"));
        }
    }

    /// The tray's update state, one message per ready version, and the install folder after a switch.
    fn updates(&mut self, now: f64) -> updates::Info {
        let u = updates::read(paceline::util::now_ms() as f64 / 1000.0);
        if u.state == "ready" && updates::first_notice(&u.version) {
            balloon(&format!("Update ready: version {}. Restart to update from the tray menu, or it updates the next time Paceline starts.", u.version));
        }
        if !self.say_taken {
            self.say_taken = true;
            if let Some(t) = updates::take_say() {
                balloon(&t);
            }
        }
        // a new version on trial is not followed yet; when it is given up (it failed, or the owner went back), only this is due
        if !u.pending.is_empty() {
            self.trial = u.pending.clone();
            return u;
        }
        if !self.trial.is_empty() && !u.current.is_empty() && u.current != self.trial {
            balloon(&format!("Paceline went back from version {0} to version {1}. It does not offer {0} again.", self.trial, u.current));
        }
        if !u.current.is_empty() {
            self.trial.clear();
        }
        let adopt = updates::adopt_error().is_some();
        if adopt && !self.adopt_said {
            // the new files wait for the next start; the version in use is not a switch to follow
            (self.adopt_said, self.current) = (true, u.current.clone());
            balloon(&format!("Version {VERSION} is not in use yet: one of its files cannot be read now (another program may hold it). Until then version {} runs. Paceline tries again the next time it starts.", u.current));
        }
        // compared with this app's own version at first, so a switch made while the app was starting is seen too
        let again = !adopt && updates::sync_left() && now >= self.sync_again;
        if !u.current.is_empty() && (u.current != self.current || again) {
            self.sync_again = now + 30.0;
            self.current = u.current.clone();
            let done = updates::sync_install();
            if done.iter().any(|n| n.eq_ignore_ascii_case("PacelineApp.exe")) {
                send(WM_RELAUNCH);
            } else if !done.is_empty() {
                host(|h| h.stop_all()); // the next look starts them from their new exes
                wake();
            }
        }
        u
    }

    fn show(&mut self, up: &updates::Info) {
        if !BOOT_READ.swap(true, SeqCst) {
            let b = paceline::startup::is_on_for(&dir()).unwrap_or(false);
            seen().get_or_insert_with(Default::default).boot = b;
        }
        let d = engine::status().ok().filter(|d| engine::other_folder(d).is_none());
        let st = d.as_ref().map(|d| &d["status"]);
        if let Some(n) = st.map(|s| &s["notice"]).filter(|n| n.is_object()) {
            // the engine's one note at the start of a game with little free RAM: said once, only while it is fresh
            let id = f(&n["id"]);
            if id != self.said {
                self.said = id;
                if paceline::util::now_secs() as f64 - id < 60.0 {
                    balloon(&format!("{}. {}", s(&n["title"]), s(&n["text"])));
                }
            }
        }
        let modes = st.and_then(|s| s["modes"].as_object());
        let words = match modes {
            Some(m) if m.values().any(|v| v == "live") => "acting",
            Some(_) => "watching only",
            None if !switch::is_on() => "off, nothing is changed",
            None => "not running",
        };
        {
            let mut g = seen();
            let n = g.get_or_insert_with(Default::default);
            n.tip = format!("Paceline: {words}{}", if up.is_ready() { ", update ready" } else { "" });
            n.dot = up.is_ready();
            n.update = up.is_ready().then(|| (up.tray_words().to_string(), up.state == "ready"));
            n.engine = modes.is_some();
            if let Some(s) = st.filter(|_| modes.is_some()) {
                n.learning = s["learning_off"] != Value::Bool(true);
            }
        }
        send(WM_SHOW);
    }
}

// ---------- the window's process ----------

/// Opens the window, or brings the open one to the front.
fn open_window() {
    if EXITING.load(SeqCst) {
        return;
    }
    let pid = WINDOW.load(SeqCst);
    if pid != 0 {
        if let Some((h, p)) = kin::window_of(&window_class()).filter(|x| x.1 == pid) {
            unsafe {
                AllowSetForegroundWindow(p);
                PostMessageW(h, WM_FRONT, 0, 0);
            }
        } else {
            // it is opening, or it is just going away: then its waiter opens it again
            ASKED.store(paceline::util::now_ms(), SeqCst);
        }
        return;
    }
    ASKED.store(0, SeqCst);
    static PAUSE: Mutex<Option<Pause>> = Mutex::new(None);
    let Ok(exe) = std::env::current_exe() else { return };
    let mut c = match std::process::Command::new(exe).arg("--window").current_dir(dir()).spawn() {
        Ok(c) => c,
        Err(e) => return log(&format!("the window did not open: {e}")),
    };
    plugins::kin().adopt(&c);
    WINDOW.store(c.id(), SeqCst);
    unsafe { AllowSetForegroundWindow(c.id()) };
    let (born, at) = (paceline::util::awake_secs(), paceline::util::now_ms());
    let wait = move || {
        let code = c.wait().ok().and_then(|s| s.code());
        WINDOW.store(0, SeqCst);
        if EXITING.load(SeqCst) {
            return;
        }
        // asked for while it was closing (not while it was still opening)
        if code == Some(window::AGAIN) || code == Some(0) && ASKED.load(SeqCst) > at + 2000 {
            return send(WM_OPEN);
        }
        if code == Some(0) {
            static HINT: AtomicBool = AtomicBool::new(false);
            if !HINT.swap(true, SeqCst) {
                balloon("Still running in the tray. Right-click the icon for Exit Paceline.");
            }
            return;
        }
        // it stopped by itself: opened again after a wait that grows (the owner's own click does not wait)
        let now = paceline::util::awake_secs();
        let secs = PAUSE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).ended(now, now - born);
        log(&format!("the window stopped (code {}): opened again in {secs:.0} s", code.unwrap_or(-1)));
        while paceline::util::awake_secs() < now + secs {
            std::thread::sleep(Duration::from_millis(500));
            if EXITING.load(SeqCst) || WINDOW.load(SeqCst) != 0 {
                return;
            }
        }
        send(WM_OPEN);
    };
    let _ = std::thread::Builder::new().stack_size(128 * 1024).spawn(wait);
}
fn end_window() -> bool {
    // it restarts Explorer just now: ended half way, the desktop could stay empty. (Shorter than the launcher's patience)
    let t = std::time::Instant::now();
    while paceline::explorer::running() && t.elapsed().as_secs() < 45 {
        std::thread::sleep(Duration::from_millis(100));
    }
    let pid = WINDOW.load(SeqCst);
    pid != 0 && kin::end(pid, &dir().join("PacelineApp.exe"))
}

// ---------- the owner's actions ----------

/// One action at a time, off this thread.
fn act(f: impl FnOnce() -> Option<String> + Send + 'static) {
    if ACTING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        if let Some(t) = f() {
            balloon(&t);
        }
        ACTING.store(false, SeqCst);
        wake();
    });
}
const NOT_TAKEN: &str = "Paceline did not take that request. Check that it is running, then try again.";
pub fn felt_worse() -> String {
    if engine::post("/api/felt-worse").is_some() { "Asked Paceline to undo its last change on the app in front." } else { NOT_TAKEN }.into()
}
pub fn set_learning(on: bool) -> (bool, String) {
    match engine::post(if on { "/api/learning/on" } else { "/api/learning/off" }) {
        Some(_) => (true, if on { "Learning turned on." } else { "Learning turned off: running trials stop and are undone." }.into()),
        None => (false, NOT_TAKEN.into()),
    }
}
/// The app writes the Run value itself: works while the engine is stopped too. (is on now, words)
pub fn set_boot(on: bool) -> (Option<bool>, String) {
    match paceline::startup::set_app(on, &root(), &dir()) {
        Ok(b) if b == on => (Some(b), if b { "Paceline now opens in the tray when you sign in to Windows." } else { "Paceline no longer starts with Windows." }.into()),
        Ok(b) => (Some(b), "Start with Windows is set by another Paceline folder; this one left it alone.".into()),
        Err(_) => (None, "Could not change Start with Windows: the Run key could not be written.".into()),
    }
}
pub fn asked_words(what: &str, r: Result<(), String>) -> String {
    match (r, what) {
        (Err(e), _) => format!("Could not do that: {e}."),
        (_, "check") => "Checking for updates.".into(),
        (_, "apply") => "Restarting into the new version. If a game is running, Paceline waits until it closes.".into(),
        _ => "Going back to the previous version.".into(),
    }
}
fn menu_item(id: usize) {
    match id {
        M_OPEN => open_window(),
        M_EXIT => exit(),
        M_UPDATE => act(|| updates::ask("apply").err().map(|e| asked_words("apply", Err(e)))),
        M_ON => act(|| Some(if switch::is_on() { switch::turn_off() } else { switch::turn_on() }.1)),
        M_FELT => act(|| Some(felt_worse())),
        M_LEARN => {
            let on = !seen().as_ref().is_some_and(|s| s.learning);
            act(move || {
                let (ok, t) = set_learning(on);
                if ok {
                    seen().get_or_insert_with(Default::default).learning = on;
                }
                Some(t)
            })
        }
        M_BOOT => {
            let on = !seen().as_ref().is_some_and(|s| s.boot);
            act(move || {
                BOOT_READ.store(false, SeqCst);
                Some(set_boot(on).1)
            })
        }
        _ => {}
    }
}
/// Exit: the engine undoes its changes and stops, then this program quits. Paceline opened again meanwhile waits for that.
fn exit() {
    if EXITING.swap(true, SeqCst) {
        return;
    }
    crate::mark_exiting();
    icon(NIM_DELETE);
    end_window();
    wake();
    std::thread::spawn(|| {
        engine::give_up();
        host(|h| h.stop_all());
        engine::stop();
        send(WM_DONE);
    });
}
/// The new PacelineApp.exe is in place: this one quits (the engine keeps running) and the new one starts.
fn relaunch() {
    if EXITING.swap(true, SeqCst) {
        return;
    }
    icon(NIM_DELETE);
    wake();
    let open = end_window();
    host(|h| h.stop_all());
    if let Err(e) = updates::relaunch(!open) {
        log(&format!("update: could not start the new app: {e}"));
    }
    unsafe { PostQuitMessage(0) };
}

// ---------- the icon ----------

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_TRAY => match (l as u32) & 0xffff {
            NIN_SELECT | NIN_KEYSELECT => open_window(),
            WM_CONTEXTMENU => menu(h, (w & 0xffff) as i16 as i32, (w >> 16 & 0xffff) as i16 as i32),
            _ => {}
        },
        WM_SHOW => {
            icon(NIM_MODIFY);
            let say = std::mem::take(&mut seen().get_or_insert_with(Default::default).say);
            say.iter().for_each(|t| bubble(t));
        }
        WM_TIMER => {
            KillTimer(h, w);
            icon(NIM_ADD);
        }
        WM_OPEN => open_window(),
        WM_EXIT => exit(),
        WM_SETTINGS => {
            if let Err(e) = std::process::Command::new("notepad.exe").arg(root().join("data").join("config.json")).spawn() {
                log(&format!("the settings file did not open: {e}"));
            }
        }
        WM_NUDGE => {
            BOOT_READ.store(false, SeqCst);
            wake();
        }
        WM_COMMAND => menu_item(w & 0xffff),
        WM_RELAUNCH => relaunch(),
        WM_DONE => PostQuitMessage(0),
        // a close message (taskkill without /F, a cleaner tool) is no Exit: this window is the icon's, it stays
        WM_CLOSE => {}
        // gone all the same: a tray program without its window is no use, the launcher starts a new one
        WM_DESTROY if !EXITING.load(SeqCst) => {
            log("the tray window was destroyed: the tray program ends and starts again");
            std::process::exit(101);
        }
        // (the session ends; ENDSESSION_CLOSEAPP only asks this app to close, and it runs on)
        WM_ENDSESSION if w != 0 && l & 1 == 0 => icon(NIM_DELETE),
        // Explorer started again: its taskbar has no icon of ours
        _ if m != 0 && m == TASKBAR.load(SeqCst) => {
            ADDED.store(false, SeqCst);
            icon(NIM_ADD);
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    0
}

static ADDED: AtomicBool = AtomicBool::new(false);
/// The id of the icon: the number the app always used, so Windows keeps the owner's "show this icon" choice.
const ICON_ID: u32 = 1;
fn data() -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    (d.hWnd, d.uID) = (hwnd(), ICON_ID);
    d
}
fn put(to: &mut [u16], text: &str) {
    let mut u: Vec<u16> = text.encode_utf16().take(to.len() - 1).collect();
    u.push(0);
    to[..u.len()].copy_from_slice(&u);
}
fn icon(what: u32) {
    if EXITING.load(SeqCst) && what != NIM_DELETE {
        return;
    }
    let mut d = data();
    if what == NIM_DELETE {
        unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
        ADDED.store(false, SeqCst);
        let _ = std::fs::remove_file(root().join("state").join("tray"));
        return;
    }
    let (tip, dot) = seen().as_ref().map(|s| (s.tip.clone(), s.dot)).unwrap_or_default();
    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    d.uCallbackMessage = WM_TRAY;
    d.hIcon = crate::icon::tray(dot);
    put(&mut d.szTip, &tip);
    unsafe {
        if ADDED.load(SeqCst) && Shell_NotifyIconW(NIM_MODIFY, &d) != 0 {
            return;
        }
        let was = ADDED.swap(Shell_NotifyIconW(NIM_ADD, &d) != 0, SeqCst);
        if !ADDED.load(SeqCst) {
            // no taskbar yet (sign-in, Explorer starts again): tried until it is there
            SetTimer(hwnd(), 1, 2000, None);
            return;
        }
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &d);
        let _ = std::fs::create_dir_all(root().join("state")).and_then(|_| std::fs::write(root().join("state").join("tray"), (hwnd() as isize).to_string()));
        log(if was { "tray icon added again" } else { "tray icon added" });
    }
}
/// A tray program that was ended by force leaves its icon until the mouse passes over it: taken away here, so there are
/// never two.
fn forget_old_icon() {
    if let Some(h) = std::fs::read_to_string(root().join("state").join("tray")).ok().and_then(|t| t.trim().parse::<isize>().ok()) {
        let mut d = data();
        d.hWnd = h as HWND;
        unsafe {
            // (a window that lives again under the same number is not ours to touch)
            if IsWindow(d.hWnd) == 0 {
                Shell_NotifyIconW(NIM_DELETE, &d);
            }
        }
    }
}
fn bubble(text: &str) {
    let mut d = data();
    d.uFlags = NIF_INFO;
    put(&mut d.szInfo, &short(text));
    put(&mut d.szInfoTitle, "Paceline");
    d.dwInfoFlags = NIIF_NONE;
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
}

/// The menu's items now: (id, words, ticked, can be clicked); id 0 = a line between. While an action still runs the others
/// wait: they are grey.
fn waiting(mut v: Vec<(usize, String, bool, bool)>, acting: bool) -> Vec<(usize, String, bool, bool)> {
    v.iter_mut().filter(|x| !matches!(x.0, M_OPEN | M_EXIT)).for_each(|x| x.3 &= !acting);
    v
}
pub fn menu_items(up: &Option<(String, bool)>, on: bool, learning: bool, boot: bool, engine: bool) -> Vec<(usize, String, bool, bool)> {
    let mut v: Vec<(usize, String, bool, bool)> = up.iter().map(|(t, can)| (M_UPDATE, t.clone(), false, *can)).collect();
    v.extend([
        (M_OPEN, "Open Paceline".into(), false, true),
        (M_ON, if on { "Paceline on (click to turn off)" } else { "Paceline off (click to turn on)" }.into(), on, true),
        (M_FELT, "Felt worse: undo the last change".into(), false, true),
        (M_LEARN, "Learning".into(), learning, engine),
        (M_BOOT, "Start with Windows".into(), boot, true),
        (0, String::new(), false, false),
        (M_EXIT, "Exit Paceline".into(), false, true),
    ]);
    v
}
unsafe fn menu(h: HWND, x: i32, y: i32) {
    let s = seen().clone().unwrap_or_default();
    let m = CreatePopupMenu();
    for (id, text, tick, can) in waiting(menu_items(&s.update, switch::is_on(), s.learning, s.boot, s.engine), ACTING.load(SeqCst)) {
        let flags = if id == 0 { MF_SEPARATOR } else { MF_STRING | if tick { MF_CHECKED } else { 0 } | if can { 0 } else { MF_GRAYED } };
        AppendMenuW(m, flags, id, ids(&text).as_ptr());
        if id == M_UPDATE {
            SetMenuDefaultItem(m, M_UPDATE as u32, 0); // bold
        }
    }
    // the window is in front while its menu is open, so a click elsewhere closes it (Windows' own rule for tray menus)
    SetForegroundWindow(h);
    let id = TrackPopupMenuEx(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, h, std::ptr::null());
    PostMessageW(h, WM_NULL, 0, 0);
    DestroyMenu(m);
    // the next opening shows what Start with Windows says then
    BOOT_READ.store(false, SeqCst);
    wake();
    if id != 0 {
        menu_item(id as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_long_message_ends_at_a_word() {
        let t = "word ".repeat(80);
        let c = short(&t);
        assert!(c.encode_utf16().count() <= 255 && c.ends_with("word ..."), "{c}");
        assert_eq!(short("short"), "short");
        assert!(short(&"x".repeat(400)).len() <= 255);
    }
    #[test]
    fn the_menu_has_every_item_and_the_update_only_when_ready() {
        let words = |v: Vec<(usize, String, bool, bool)>| v.into_iter().map(|x| x.1).collect::<Vec<_>>();
        let plain = words(menu_items(&None, true, true, false, true));
        assert_eq!(plain, ["Open Paceline", "Paceline on (click to turn off)", "Felt worse: undo the last change", "Learning", "Start with Windows", "", "Exit Paceline"]);
        let up = menu_items(&Some(("Update ready: restart".into(), true)), true, false, true, false);
        assert_eq!((up[0].1.as_str(), up[0].3), ("Update ready: restart", true));
        assert!(up[2].2 && !up[4].2 && !up[4].3 && up[5].2, "{up:?}");
        let w = waiting(up, true);
        assert!(!w[0].3 && w[1].3 && !w[2].3 && w[7].3, "while an action runs only Open and Exit can be clicked: {w:?}");
    }
}
