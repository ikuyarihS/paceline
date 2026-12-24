//! The engine side: its local HTTP view (src/web.rs routes), starting it and asking it to stop.
//! Install layout: PacelineApp.exe next to paceline.exe and paceline-engine.exe.
use crate::base::*;
use paceline::collectors::live;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub fn status() -> Result<Value, String> {
    let port = view_port();
    serde_json::from_str(&paceline::bus::http(port, "GET", "/api/status", "", 2)?).map_err(|e| e.to_string())
}
/// The reply's body; None when it refused or is not there.
pub fn post(path: &str) -> Option<Value> {
    let r = paceline::bus::http(view_port(), "POST", path, "", 2).ok()?;
    Some(serde_json::from_str(&r).unwrap_or_else(|_| serde_json::json!({})))
}

/// <root>\app\<version> and <root> are both the install <root>.
fn install_of(d: &Path) -> PathBuf {
    match d.parent() {
        Some(up) if up.file_name().is_some_and(|n| n.eq_ignore_ascii_case("app")) => up.parent().unwrap_or(d).to_path_buf(),
        _ => d.to_path_buf(),
    }
}
fn inside(path: &str, dir: &Path) -> bool {
    let d = format!("{}\\", dir.to_string_lossy().trim_end_matches('\\')).to_lowercase();
    path.to_lowercase().starts_with(&d)
}
/// Engine processes now: (of this install, its folder). This install's: its image is in this folder or under its
/// app\<version>\. One whose path cannot be read (an elevated engine) counts as ours, so a second one is never
/// started; not in another Windows session, where it is another account's.
fn engines() -> Vec<(bool, Option<PathBuf>)> {
    let (dir, me) = (dir(), live::session_of(std::process::id()));
    live::processes()
        .into_iter()
        .filter(|p| p.exe.eq_ignore_ascii_case("paceline-engine.exe"))
        .map(|p| match live::exe_path(p.pid) {
            Some(path) => (inside(&path, &dir), Path::new(&path).parent().map(install_of)),
            None => (live::session_of(p.pid).is_none_or(|s| Some(s) == me), None),
        })
        .collect()
}
pub fn process_running() -> bool {
    engines().iter().any(|e| e.0)
}
/// Whose engine sent this reply: None = this folder's, else the other folder ("" = not known).
pub fn other_folder(reply: &Value) -> Option<String> {
    let st = &reply["status"];
    if let Some(r) = st["root"].as_str() {
        // (one folder can have two names, a junction: then its process tells)
        let ours = same_folder(Path::new(r), &root()) || st["pid"].as_u64().and_then(|p| live::exe_path(p as u32)).is_some_and(|p| inside(&p, &dir()));
        return (!ours).then(|| r.to_string());
    }
    let all = engines();
    if all.iter().any(|e| e.0) {
        return None;
    }
    Some(all.into_iter().find_map(|e| e.1).map(|p| p.display().to_string()).unwrap_or_default())
}
/// What answers on our port now: nothing, this folder's engine (true, None), or another folder's.
pub fn asked() -> (bool, Option<String>) {
    match status() {
        Ok(s) => (true, other_folder(&s)),
        Err(_) => (false, None),
    }
}
pub fn ours_up() -> bool {
    process_running() || asked() == (true, None)
}
/// The folders whose engines run beside this one now. None = none.
pub fn other_running() -> Option<String> {
    let mut d: Vec<String> = engines().into_iter().filter(|e| !e.0).filter_map(|e| e.1).map(|p| p.display().to_string()).collect();
    d.sort_by_key(|x| x.to_lowercase());
    d.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    (!d.is_empty()).then(|| d.join(" and in "))
}
pub fn other_words(folder: &str) -> String {
    if folder.is_empty() { "another Paceline".into() } else { format!("another Paceline (in {folder})") }
}

pub const MISSING: &str = "paceline-engine.exe is not next to PacelineApp.exe";
/// `paceline-engine.exe run` when no engine process runs. Never in this app's job: the engine outlives it.
fn start() -> Result<(), String> {
    if process_running() {
        return Err("already running".into());
    }
    // files put in by hand that could not be taken over yet: the version in use starts from its own copy
    let exe = crate::updates::starter_in_use().unwrap_or_else(|| dir().join("paceline-engine.exe"));
    if !exe.exists() {
        return Err(MISSING.into());
    }
    paceline::util::hidden(&exe.to_string_lossy()).arg("run").current_dir(dir()).env("PACELINE_ROOT", root()).spawn().map(|_| ()).map_err(|e| reason(&e))
}
/// Windows' own sentence, without the "(os error n)" after it: a tray message is short.
fn reason(e: &std::io::Error) -> String {
    let t = e.to_string();
    t.split(" (os error").next().unwrap_or(&t).trim_end_matches('.').to_string()
}

fn state_file(name: &str) -> PathBuf {
    root().join("state").join(name)
}
/// A stop the engine has not finished yet (it removes the file when its undo is saved).
pub fn stopping() -> bool {
    state_file("stop").exists()
}
/// What the last `paceline.exe stop` wrote (its time and pid, new with every stop), compared as text, never as a time.
/// None when it cannot be read now.
fn stop_mark() -> Option<String> {
    match std::fs::read_to_string(state_file("stop-asked")) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => None,
    }
}
/// The file's size and time, for "the same file as before" while its text is held. None when there is no answer.
fn stop_stamp() -> Option<String> {
    match std::fs::metadata(state_file("stop-asked")) {
        Ok(m) => Some(format!("{} {:?}", m.len(), m.modified().ok())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => None,
    }
}

struct Gate {
    /// the stop mark that was there when the engine was wanted (None: a new stop came meanwhile)
    answered: Option<String>,
    unread: bool,
    stamp: Option<String>,
    round: u64,
    done: u64,
    done_why: Option<String>,
    ended: bool,
}
static GATE: Mutex<Gate> = Mutex::new(Gate { answered: Some(String::new()), unread: false, stamp: None, round: 0, done: 0, done_why: None, ended: false });
static MOVED: Condvar = Condvar::new();
fn gate() -> MutexGuard<'static, Gate> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}
/// The engine is wanted from now on (this app's start, or an On): every stop asked before this is done with.
pub fn want() {
    let mut g = gate();
    g.stamp = stop_stamp();
    let m = stop_mark();
    g.unread = m.is_none();
    if m.is_some() {
        g.answered = m;
    }
}
/// A stop was asked since the engine was last wanted (`paceline stop`, another copy's Off).
pub fn stop_asked() -> bool {
    let mut g = gate();
    let Some(m) = stop_mark() else { return false };
    if g.unread {
        g.unread = false;
        g.answered = if g.stamp.is_none() || g.stamp == stop_stamp() { Some(m.clone()) } else { None };
    }
    Some(&m) != g.answered.as_ref()
}
/// Exit: no start that still waits may go on.
pub fn give_up() {
    gate().ended = true;
    MOVED.notify_all();
}

pub const NOT_WANTED: &str = "it was turned off again";
/// Every start goes through here. None = the engine runs; NOT_WANTED = switched off, stopped, or this app exits
/// meanwhile; else why it does not start. A start that a newer one takes over from waits for that one and gives its
/// answer. It blocks (a few seconds, longer while an undo runs): never called on a window's thread.
pub fn ensure(wanted: impl Fn() -> bool) -> Option<String> {
    let mine = {
        let mut g = gate();
        g.round += 1;
        g.round
    };
    let why = run(mine, &wanted);
    {
        let mut g = gate();
        if mine == g.round {
            g.done = mine;
            g.done_why = why.clone();
            MOVED.notify_all();
        }
    }
    let mut g = gate();
    while mine != g.round && g.done != g.round && !g.ended {
        g = MOVED.wait_timeout(g, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
    }
    if g.ended {
        Some(NOT_WANTED.into())
    } else if mine == g.round {
        why
    } else {
        g.done_why.clone()
    }
}
fn run(mine: u64, wanted: &impl Fn() -> bool) -> Option<String> {
    let is_mine = || {
        let g = gate();
        mine == g.round && !g.ended
    };
    let go = || is_mine() && wanted() && !stop_asked();
    // an engine that is there already: it stays (it answers twice, 3 s apart, with no stop open), or it is still ending
    // after an Exit or Off just before (undo, then its launcher): wait until it is gone. One that runs and never answers
    // (its port is taken) is left alone after a minute.
    // Another folder's engine on our port, with none of ours: said as it is, and nothing is started beside it
    let (mut once, t) = (false, Instant::now());
    while go() {
        let (up, other) = asked();
        let ours = process_running();
        let stop = ours && stopping();
        if !up && !ours {
            break;
        }
        if !stop && (up && once || t.elapsed().as_secs() > 60) {
            return match other {
                Some(o) if !ours => Some(format!("{} runs on this port, so this one is not started; turn that one off first", other_words(&o))),
                _ => None,
            };
        }
        once = up && !stop;
        std::thread::sleep(Duration::from_millis(if once { 3000 } else { 300 }));
    }
    // tried again for half a minute: another program (an antivirus) can hold one of the exes just now
    let mut why: Option<String> = None;
    for _ in 0..10 {
        if !go() {
            break;
        }
        {
            // under the lock: an Exit comes before this start (nothing starts) or after it (its stop finds the engine)
            let g = gate();
            if mine != g.round || g.ended {
                break;
            }
            why = start().err();
        }
        std::thread::sleep(Duration::from_secs(3));
        if process_running() {
            return if go() { None } else { Some(NOT_WANTED.into()) };
        }
        if why.is_none() {
            why = Some("it ended at once".into());
        }
    }
    let why = match why {
        Some(w) if go() => w,
        _ => return Some(NOT_WANTED.into()),
    };
    log(&format!("the engine did not start: {why}"));
    Some(why)
}

/// The engine undoes its changes and stops. The request is what `paceline.exe stop` writes: stop-asked first, then stop;
/// written by this app itself (a program that a busy PC starts seconds late would stop the session after the next one).
/// Only when an engine of THIS install runs or answers. False when nothing was stopped.
pub fn stop() -> bool {
    if !ours_up() {
        return false;
    }
    let _ = std::fs::create_dir_all(root().join("state"));
    // the file can be held for a moment by another program (an antivirus)
    let put = |name: &str, text: &str, secs: f64| {
        let t = Instant::now();
        loop {
            match std::fs::write(state_file(name), text) {
                Ok(()) => return true,
                Err(e) if t.elapsed().as_secs_f64() >= secs => {
                    log(&format!("stop: {e}"));
                    return false;
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    };
    let mark = format!("{} {}", paceline::util::now_ms(), std::process::id());
    let said = put("stop-asked", &mark, 0.0);
    let ok = put("stop", "stop", 5.0);
    if !said {
        put("stop-asked", &mark, 3.0);
    }
    ok
}
