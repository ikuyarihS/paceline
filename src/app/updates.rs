//! Updates in the app. The engine does every check, download and signature check (src/updater.rs); this app reads its two
//! files (state\update-status.json: what it does now; state\update.json: current, previous, ready, channel) and asks it.
//! After a version switch (gone back, or a new version whose engine has reported healthy) `sync_install` brings the install
//! folder's exes to the current version's copies in app\<version>\ and the app starts again. A version still on trial
//! ("pending") is never copied: when it fails, the launcher goes back and the install folder was never touched.
use crate::base::*;
use paceline::updater::Version;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Info {
    pub state: String,
    pub version: String,
    pub notes: String,
    pub error: String,
    pub current: String,
    pub pending: String,
    pub previous: String,
    pub ready: String,
    pub channel: String,
    pub given_up: String,
    pub progress: f64,
    pub ts: f64,
    pub last_check: f64,
    pub auto_off: bool,
}
impl Info {
    /// A go back that waits until the game closes: the line is shown, but no update is waiting.
    pub fn going_back(&self) -> bool {
        self.waits() && !self.previous.is_empty() && self.version == self.previous
    }
    pub fn is_ready(&self) -> bool {
        self.state == "ready" || self.waits() && !self.going_back()
    }
    /// The switch was asked for and waits: for the game, for what the game had paused, or for jobs that are paused.
    pub fn waits(&self) -> bool {
        matches!(self.state.as_str(), "waiting_game" | "game_closed" | "waiting_jobs")
    }
    /// The tray menu's line.
    pub fn tray_words(&self) -> &'static str {
        match self.state.as_str() {
            "waiting_game" => "Update waits until your game closes",
            "waiting_jobs" => "Update waits until your paused jobs go on",
            "game_closed" => "Update follows when your paused programs run again",
            _ => "Update ready: restart",
        }
    }
    /// `status`: update-status.json, `state`: update.json, `cfg_channel`: the config's update.channel; `now` for a stale line.
    pub fn from(status: &Value, state: &Value, cfg_channel: &str, now: f64) -> Info {
        let t = |v: &Value| s(v).to_string();
        let mut u = Info {
            state: t(&status["state"]), version: t(&status["version"]), notes: t(&status["notes"]), error: t(&status["error"]),
            progress: f(&status["progress"]), ts: f(&status["ts"]),
            current: t(&state["current"]), pending: t(&state["pending"]), previous: t(&state["previous"]), ready: t(&state["ready"]),
            last_check: f(&state["last_check"]), auto_off: state["auto_off"].as_bool().unwrap_or(false),
            ..Default::default()
        };
        // the engine says it beside a state that older windows know (updater::Status::game_closed)
        if u.state == "waiting_game" && status["game_closed"] == true {
            u.state = "game_closed".into();
        }
        let newer = |a: &str, b: &str| matches!((Version::parse(a), Version::parse(b)), (Ok(a), Ok(b)) if a > b);
        for g in state["bad"].as_array().into_iter().flatten().map(s) {
            if newer(g, &u.current) && (u.given_up.is_empty() || newer(g, &u.given_up)) {
                u.given_up = g.to_string();
            }
        }
        let ch = s(&state["channel"]);
        u.channel = if ch == "stable" || ch == "beta" { ch } else if cfg_channel == "beta" { "beta" } else { "stable" }.to_string();
        // a download waiting (update.json) wins over an older line; a check that never finished says so
        if !u.ready.is_empty() && !matches!(u.state.as_str(), "waiting_game" | "game_closed" | "waiting_jobs" | "applying" | "checking" | "downloading") {
            if u.version != u.ready {
                u.notes = t(&state["ready_notes"]);
            }
            (u.state, u.version, u.progress) = ("ready".into(), u.ready.clone(), 100.0);
        }
        if matches!(u.state.as_str(), "checking" | "downloading") && now - u.ts > 1200.0 {
            (u.state, u.error) = ("error".into(), "The last check did not finish".into());
        }
        // a line about another version than the one in use (switched while the engine was off) says nothing
        if u.ready.is_empty() && u.is_ready() || u.state == "up_to_date" && !u.version.is_empty() && !u.current.is_empty() && u.version != u.current {
            (u.state, u.version, u.notes) = Default::default();
        }
        u
    }
}

fn state_dir() -> PathBuf {
    root().join("state")
}
fn state() -> Info {
    Info::from(&Value::Null, &json(&state_dir().join("update.json")).unwrap_or_default(), "", 0.0)
}
pub fn read(now: f64) -> Info {
    let ch = json(&root().join("data").join("config.json")).map(|c| s(&c["update"]["channel"]).to_string()).unwrap_or_default();
    Info::from(&json(&state_dir().join("update-status.json")).unwrap_or_default(), &json(&state_dir().join("update.json")).unwrap_or_default(), &ch, now)
}

/// paceline.exe with these words; it ends with this app. `wait` false: only started.
fn cli(wait: bool, args: &[&str]) -> Result<(), String> {
    if !wait {
        let exe = dir().join("paceline.exe");
        let c = paceline::util::hidden(&exe.to_string_lossy()).args(args).current_dir(dir()).env("PACELINE_ROOT", root()).spawn().map_err(|_| "paceline.exe is not next to PacelineApp.exe".to_string())?;
        crate::plugins::kin().adopt(&c);
        return Ok(());
    }
    let r = crate::rules::run_for(args, 60);
    if r.ok { Ok(()) } else if r.err.contains("not next to") || r.err.contains("did not answer") { Err(r.err) } else { Err(format!("paceline.exe {} failed", args.join(" "))) }
}

/// check | apply | rollback: Ok when asked, else why not.
pub fn ask(what: &str) -> Result<(), String> {
    // (another folder's engine on our port is not asked: it would update that folder)
    if crate::engine::asked() == (true, None) {
        return crate::engine::post(&format!("/api/update/{what}")).map(|_| ()).ok_or_else(|| "Paceline did not take that request".into());
    }
    // the engine is not running: the CLI does the same, and the next engine start runs the new version
    if what == "check" {
        return cli(false, &["update", "check"]);
    }
    // (going back first undoes what a crashed engine left, which can wait a minute for a program that just started)
    let r = crate::rules::run_for(&["update", what], if what == "rollback" { 200 } else { 60 });
    if !r.ok {
        return Err(if r.err.contains("not next to") || r.err.contains("did not answer") { r.err } else { format!("paceline.exe update {what} failed") });
    }
    if crate::switch::engine_wanted() {
        crate::engine::want();
        std::thread::spawn(|| crate::engine::ensure(crate::switch::engine_wanted));
    }
    Ok(())
}
pub fn set_auto(on: bool) -> Result<(), String> {
    cli(true, &["update", "auto", if on { "on" } else { "off" }])
}
pub fn set_channel(ch: &str) -> Result<(), String> {
    cli(true, &["update", "channel", ch])
}

/// The version whose ready message was shown (app.json "updateNotified"), so it shows once per version.
pub fn first_notice(version: &str) -> bool {
    update_app_json(|o| {
        if o["updateNotified"].as_str() == Some(version) {
            return false;
        }
        o["updateNotified"] = version.into();
        true
    })
}

fn left_mark() -> PathBuf {
    state_dir().join("sync-left")
}
/// Files a sync could not copy are due (never during a trial: the folder follows a version only when it is proven).
pub fn sync_left() -> bool {
    left_mark().exists() && state().pending.is_empty()
}
fn same(a: &Path, b: &Path) -> bool {
    let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
    len(a).is_some() && len(a) == len(b) && matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}
/// The install folder's exes brought to app\<current>\ (only in an install). A running exe cannot be overwritten but can be
/// renamed: each old copy becomes <name>.old (removed at the next start). Returns the names copied.
pub fn sync_install() -> Vec<String> {
    let mut done = Vec::new();
    if !is_root() {
        return done;
    }
    let (root, cur) = (root(), state().current);
    let src = root.join("app").join(&cur);
    if cur.is_empty() || cur.contains("..") || !src.is_dir() {
        return done;
    }
    let mut left = false;
    for f in std::fs::read_dir(&src).into_iter().flatten().flatten().map(|e| e.path()) {
        let Some(name) = f.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| n.to_lowercase().ends_with(".exe")) else { continue };
        let (dst, part) = (root.join(&name), root.join(format!("{name}.new")));
        if dst.exists() && same(&f, &dst) {
            continue;
        }
        let mut moved: Option<PathBuf> = None;
        // the whole new file first: a copy that fails (disk full, file locked) leaves the old exe in place
        let r = std::fs::copy(&f, &part).and_then(|_| {
            if dst.exists() {
                let mut old = root.join(format!("{name}.old"));
                if old.exists() && std::fs::remove_file(&old).is_err() {
                    old = root.join(format!("{name}.{}.old", paceline::util::hex(&paceline::util::random_bytes::<3>())));
                }
                std::fs::rename(&dst, &old)?;
                moved = Some(old);
            }
            std::fs::rename(&part, &dst)
        });
        match r {
            Ok(()) => done.push(name),
            Err(e) => {
                left = true;
                log(&format!("update: could not copy {name}: {e}"));
                if let Some(m) = moved.filter(|_| !dst.exists()) {
                    if let Err(e) = std::fs::rename(&m, &dst) {
                        log(&format!("update: could not put {name} back: {e}"));
                    }
                }
                let _ = std::fs::remove_file(&part);
            }
        }
    }
    // a file in use now is copied later, so the folder never stays mixed
    if left {
        let _ = std::fs::write(left_mark(), &cur);
    } else {
        let _ = std::fs::remove_file(left_mark());
    }
    if !done.is_empty() {
        log(&format!("update: install folder now at {cur} ({})", done.join(", ")));
    }
    done
}
/// The current version is proven and not this app's own: an update or a rollback happened while the app was closed.
pub fn switched() -> bool {
    let u = state();
    u.pending.is_empty() && !u.current.is_empty() && u.current != VERSION
}
/// One line left for the tray by the start before this one (the app that was put back).
pub fn take_say() -> Option<String> {
    let p = state_dir().join("update-say.txt");
    let t = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    Some(paceline::util::strip_bom(&t).trim().to_string()).filter(|t| !t.is_empty())
}
static ADOPT_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// Why the files put in by hand could not be taken over (a program holds one of them): they stay where they are, the
/// version in use runs on, and the next start tries again.
pub fn adopt_error() -> Option<String> {
    ADOPT_ERROR.lock().unwrap_or_else(|e| e.into_inner()).clone()
}
/// app\<version in use>\paceline-engine.exe while adopt_error stands.
pub fn starter_in_use() -> Option<PathBuf> {
    adopt_error()?;
    let cur = state().current;
    let d = root().join("app").join(&cur);
    (!cur.is_empty() && d.join("paceline.exe").exists() && d.join("paceline-engine.exe").exists()).then(|| d.join("paceline-engine.exe"))
}
/// A newer zip unpacked over the install by hand: this app is newer than the version in use, so that one follows
/// (src/updater.rs adopt decides; an older one, or one that was given up, is refused and sync_install puts the version in
/// use back).
pub fn adopt() {
    if !is_root() {
        return;
    }
    let (cur, exe) = (state().current, dir().join("paceline.exe"));
    if cur.is_empty() || cur == VERSION || !exe.exists() {
        return;
    }
    let t = Instant::now();
    loop {
        let r = crate::rules::run_for(&["update", "adopt", VERSION], 60);
        match r.code {
            Some(0) => {
                let _ = std::fs::remove_file(left_mark());
                return log(&format!("update: version {VERSION} was put in by hand and is now in use"));
            }
            // 4 = this app is the older one: an update was applied while it was closed
            Some(4) => return,
            // 3 = refused: the version in use is put back, and the app that starts then says why
            Some(3) => {
                let why = r.err.split("not taken over: ").last().unwrap_or("").trim().to_string();
                log(&format!("update: version {VERSION} was put in by hand and not taken over: {why}"));
                // without a kept copy of the version in use nothing can be put back: the files stay as they are
                let kept = root().join("app").join(&cur).join("paceline-engine.exe").exists();
                let say = if kept { format!("Paceline stays on version {cur}: {why}.") } else { format!("Version {VERSION} is not set up. Unpack the whole zip again, then run paceline.exe install. Reason: {why}.") };
                let _ = std::fs::write(state_dir().join("update-say.txt"), say);
                return;
            }
            _ if t.elapsed().as_secs() < 10 => std::thread::sleep(Duration::from_secs(1)),
            _ => {
                log(&format!("update: version {VERSION} was put in by hand and could not be taken over: {}", r.err));
                *ADOPT_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.err);
                return;
            }
        }
    }
}
pub fn clean_old() {
    for f in std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("old"))) {
        let _ = std::fs::remove_file(f);
    }
}
/// This app again from the install folder, after the current one has quit (main waits on --after <pid>).
pub fn relaunch(tray: bool) -> Result<(), String> {
    let exe = dir().join("PacelineApp.exe");
    let mut c = std::process::Command::new(&exe);
    if tray {
        c.arg("--tray");
    }
    c.args(["--after", &std::process::id().to_string()]).current_dir(dir()).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn a_waiting_download_wins_and_a_stale_check_says_so() {
        let st = json!({"current": "0.3.0", "ready": "0.4.0", "ready_notes": "new"});
        let u = Info::from(&json!({"state": "up_to_date", "version": "0.3.0"}), &st, "beta", 100.0);
        assert_eq!((u.state.as_str(), u.version.as_str(), u.notes.as_str(), u.channel.as_str(), u.is_ready()), ("ready", "0.4.0", "new", "beta", true));
        let u = Info::from(&json!({"state": "downloading", "ts": 10.0, "progress": 40}), &json!({"current": "0.3.0"}), "", 2000.0);
        assert_eq!((u.state.as_str(), u.error.as_str()), ("error", "The last check did not finish"));
        // the same while paused jobs are waited for; and with an update of its own it is one that waits
        let u = Info::from(&json!({"state": "waiting_jobs", "version": "0.2.0"}), &json!({"current": "0.3.0", "previous": "0.2.0", "ready": "0.4.0"}), "", 0.0);
        assert!(u.going_back() && !u.is_ready());
        let u = Info::from(&json!({"state": "waiting_jobs", "version": "0.4.0"}), &json!({"current": "0.3.0", "previous": "0.2.0", "ready": "0.4.0"}), "", 0.0);
        assert!(u.is_ready() && u.waits() && u.state == "waiting_jobs" && u.tray_words().contains("paused jobs"));
        // the game is closed, what it had paused is still let go: it waits, and no line says that a game runs
        let u = Info::from(&json!({"state": "waiting_game", "game_closed": true, "version": "0.4.0"}), &json!({"current": "0.3.0", "previous": "0.2.0", "ready": "0.4.0"}), "", 0.0);
        assert!(u.is_ready() && u.waits() && u.state == "game_closed" && !u.tray_words().contains("game"));
        let u = Info::from(&json!({"state": "waiting_game", "version": "0.2.0"}), &json!({"current": "0.3.0", "previous": "0.2.0", "ready": "0.4.0"}), "", 0.0);
        assert!(u.going_back() && !u.is_ready());
        let u = Info::from(&json!({"state": "up_to_date"}), &json!({"current": "0.3.0", "bad": ["0.3.1", "0.4.0-beta.2", "0.2.0"]}), "", 0.0);
        assert_eq!(u.given_up, "0.4.0-beta.2");
        let u = Info::from(&json!({"state": "up_to_date", "version": "0.2.0", "notes": "x"}), &json!({"current": "0.3.0"}), "", 0.0);
        assert_eq!((u.state.as_str(), u.notes.as_str()), ("", ""), "a line about another version says nothing");
    }
}
