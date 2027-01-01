//! The engine loop: collect, meter itself, decide (shadow or live per feature), journal,
//! learn, store, update. Exit code 3 = an update was staged (the launcher restarts it).
use crate::config::write_atomic;
use crate::shadow::Evidence;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const EXIT_UPDATE: i32 = 3;
/// The engine exe found another engine running in this session (util::single_instance) and quit;
/// the launcher that started it quits too (no relaunch, never a failed probation launch).
pub const EXIT_ALREADY_RUNNING: i32 = 4;

/// The engine stopped because a stop was asked (it undid its changes first); the launcher quits.
/// Returned only under a launcher that sets util::SESSION_ENV; else 0 (what older launchers expect).
pub const EXIT_STOPPED: i32 = 5;

/// A stop file is a request to the session that was running when it was written. The session
/// judges a stop file it finds once, at its start (`session_t0_ms`: the session's first process's
/// creation time): it is stale when written before the session started (while no Paceline ran),
/// or stamped later than now (read after the file's time) by more than `future_slack_ms`: written
/// before the clock was set back, so before this moment, i.e. before the session. The slack is
/// util::file_time_slack_ms: 0 on NTFS and ReFS (a file time never reads ahead of the clock read
/// after it), 2 s on coarse-time volumes (FAT). Never judged again later in the session: the
/// launcher judges once for all its engines (util::SESSION_ENV), so a stop asked at any later time
/// (engine starting, restart gap, whatever the clock does) is obeyed. A file whose time cannot be
/// read is treated as a request (obeyed), as before.
pub fn stop_is_stale(stop_file: &Path, session_t0_ms: u64, now_ms: impl FnOnce() -> u64, future_slack_ms: u64) -> bool {
    match std::fs::metadata(stop_file).and_then(|m| m.modified()) {
        Ok(t) => match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => {
                let m = d.as_millis() as u64;
                // "now" is read after the file's time, so a stop written while judging is not ahead of it
                m < session_t0_ms || m > now_ms().saturating_add(future_slack_ms)
            }
            Err(_) => true,
        },
        Err(_) => false,
    }
}

/// Removes a stale stop file (stop_is_stale, now = the clock, slack = its volume's); a stop of this
/// session stays for the loop to obey. True when one was removed.
pub fn discard_stale_stop(stop_file: &Path, session_t0_ms: u64) -> bool {
    stop_file.exists() && stop_is_stale(stop_file, session_t0_ms, crate::util::now_ms, crate::util::file_time_slack_ms(stop_file)) && std::fs::remove_file(stop_file).is_ok()
}
/// Probe-only fault point (cargo feature `probe-faults`, never in a shipped build): when env
/// PACELINE_PROBE_FAULT names this point, the process aborts here once per root (a marker file
/// `state/fault-<point>` makes it one-shot), standing in for a crash at that step.
#[cfg(feature = "probe-faults")]
pub fn probe_fault(root: &Path, point: &str) {
    if std::env::var("PACELINE_PROBE_FAULT").ok().as_deref() == Some(point) {
        let mark = root.join("state").join(format!("fault-{point}"));
        if !mark.exists() && std::fs::write(&mark, "fired").is_ok() {
            // a hard exit without cleanup (no undo, no flush); exit, not abort, so no crash report
            std::process::exit(101);
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct EngineState {
    pub first_seen: u64,
    pub rules_live_since: u64,
    pub learning_off: bool,
    pub install_id: String,
    pub pack_seq: u64,
    pub last_pack_day: String,
    pub last_upload_day: String,
    pub last_update_check: u64,
    /// exe names (lower case) ever detected as a game here: the anti-cheat guard refuses them at
    /// first sight while a kernel anti-cheat runs
    pub known_games: std::collections::BTreeSet<String>,
    /// The Games view: every exe (lower case) Paceline treated as a game, why, and when it was
    /// first and last seen as one (the app reads it from state.json, engine on or off)
    pub games_seen: std::collections::BTreeMap<String, GameSeen>,
    /// The hold's job patterns are settled (keep_job_roots): false only in a state.json from a
    /// version that had them built in.
    pub job_roots_settled: bool,
    /// The first engine of this install was one with the memory cleaner off by default (config::old_install).
    pub cleaner_starts_off: bool,
}

/// The hold's job patterns were built in once; now the default is none. On the first start after that
/// update a config that names none gets this PC's own (`own`: collectors::governor2_root) written
/// into config.json. Only where an engine ran before (state.json without job_roots_settled): a new
/// install stays without patterns. Ok(false) = an older install whose patterns were not found; asked
/// again at the next start.
pub fn keep_job_roots(data: &Path, own: impl Fn() -> Option<String>) -> Result<bool, String> {
    let state = data.join("state.json");
    if !state.exists() || load_json::<EngineState>(&state).job_roots_settled {
        return Ok(true);
    }
    let mut cfgs = crate::config::ConfigStore::new(data);
    cfgs.hold_lock(std::time::Duration::from_secs(15))?;
    let mut c = cfgs.load().map_err(|e| e.join("; "))?;
    if c.hold.job_roots.is_some() {
        return Ok(true);
    }
    let Some(root) = own() else { return Ok(false) };
    c.hold.job_roots = Some(vec![root]);
    // into the backups that name none too: a rollback brings none of them back without the patterns
    let replay = |b: &crate::config::Config| {
        let mut b = b.clone();
        b.hold.job_roots.get_or_insert_with(|| c.hold.roots().to_vec());
        b
    };
    cfgs.apply_owner_rebased(&c, crate::config::Source::Import, &replay).map(|_| true).map_err(|e| e.join("; "))
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct GameSeen {
    pub exe: String,
    pub why: String,
    pub first: u64,
    pub last: u64,
}

/// A stored name the game lists refuse now (an older detection saved python.exe as a game): not_game,
/// unless the owner's list says "Always a game".
fn refused_game(name: &str, always: &[String]) -> bool {
    crate::collectors::not_game(name) && !always.iter().any(|a| crate::collectors::same_exe(a, name))
}
/// On load: refused names (refused_game) leave known_games and the learner's models (keys
/// `<exe>|<context>|<dim>`). True when something was dropped.
pub fn drop_refused_games(st: &mut EngineState, models: &mut crate::learner::LearnerState, always: &[String]) -> bool {
    let n = st.known_games.len() + models.models.len();
    st.known_games.retain(|k| !refused_game(k, always));
    models.models.retain(|k, _| !refused_game(k.split('|').next().unwrap_or(""), always));
    st.known_games.len() + models.models.len() < n
}

/// The Games view: every exe Paceline treats or treated as a game (seen, known from before, or
/// on the owner's lists), with why, when it was last seen, the owner's override and whether it
/// runs now. Newest first; the overrides without a sighting after.
pub fn games_list(st: &EngineState, games: &crate::config::GamesCfg, running: &[String]) -> serde_json::Value {
    use crate::collectors;
    use serde_json::{json, Value};
    let ov = collectors::GameOverrides { always: games.always.clone(), never: games.never.clone() };
    let mut rows: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    let key = |e: &str| collectors::exe_key(e);
    for g in st.games_seen.values() {
        rows.insert(key(&g.exe), json!({"exe": g.exe, "why": g.why, "first": g.first, "last": g.last}));
    }
    for k in st.known_games.iter().filter(|k| !refused_game(k, &games.always)) {
        rows.entry(key(k)).or_insert_with(|| json!({"exe": k, "why": "seen as a game before", "first": null, "last": null}));
    }
    for e in games.always.iter().chain(games.never.iter()) {
        let e = if e.to_ascii_lowercase().ends_with(".exe") { e.clone() } else { format!("{e}.exe") };
        rows.entry(key(&e)).or_insert_with(|| json!({"exe": e, "why": "on your list", "first": null, "last": null}));
    }
    let mut out: Vec<Value> = rows
        .into_values()
        .map(|mut r| {
            let exe = r["exe"].as_str().unwrap_or("").to_string();
            r["override"] = match ov.verdict(&exe) {
                Some(true) => json!("always"),
                Some(false) if ov.never.iter().any(|n| collectors::same_exe(n, &exe)) => json!("never"),
                _ => Value::Null,
            };
            r["never_by_default"] = json!(collectors::not_game_why(&exe));
            r["running"] = json!(running.iter().any(|x| collectors::same_exe(x, &exe)));
            r
        })
        .collect();
    out.sort_by(|a, b| b["last"].as_u64().unwrap_or(0).cmp(&a["last"].as_u64().unwrap_or(0)).then(a["exe"].as_str().cmp(&b["exe"].as_str())));
    json!({"games": out, "always": games.always, "never": games.never})
}

/// Set for an engine that only undoes what a crashed one left, and ends (undo_left).
pub const UNDO_ENV: &str = "PACELINE_UNDO";
/// How long that may take: a changed program younger than safety::AC_GRACE_SECS is waited for.
const UNDO_SECS: u64 = 150;
/// The changes no later row closes.
fn left_open(rows: &[crate::shadow::Entry]) -> bool {
    let closed: std::collections::HashSet<u64> = rows.iter().filter_map(|e| e.undo_of).collect();
    rows.iter().any(|e| e.kind == "live" && !closed.contains(&e.id))
}
/// Before an older version takes over: an engine that crashed may have left changes in place, and the older version cannot
/// read every row of the newer one's journal. So the engine of `from`, the version that is left, undoes them first (its
/// usual start and stop, with the same anti-cheat waits). Nothing happens while an engine runs or when no change is open.
/// `alive` is called while it waits.
pub fn undo_left(root: &Path, from: &str, mut alive: impl FnMut()) -> Result<(), String> {
    use crate::updater::{app_dir, Version};
    if crate::util::mutex_exists(crate::util::ENGINE_MUTEX) {
        return Ok(());
    }
    let store = crate::storage::Store::new(&root.join("data").join("store"), 90, u64::MAX);
    let rows = crate::shadow::read_rows(store.read_all("journal"));
    if !left_open(&rows) {
        return Ok(());
    }
    // the kept copy of that version, unless it is older than this program (it would not know what it is asked)
    let kept = app_dir(root, from).join("paceline-engine.exe");
    let newer = matches!((Version::parse(from), Version::parse(env!("CARGO_PKG_VERSION"))), (Ok(a), Ok(b)) if a >= b);
    let exe = if newer && kept.exists() { kept } else { std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("paceline-engine.exe") };
    let mut c = crate::util::hidden(&exe.to_string_lossy()).env("PACELINE_ROOT", root).env(UNDO_ENV, "1").spawn().map_err(|e| e.to_string())?;
    let t = std::time::Instant::now();
    loop {
        match c.try_wait() {
            Ok(Some(s)) if matches!(s.code(), Some(0 | EXIT_ALREADY_RUNNING | EXIT_STOPPED)) => return Ok(()),
            Ok(Some(s)) => return Err(format!("the engine ended with {}", s.code().unwrap_or(-1))),
            Ok(None) if t.elapsed().as_secs() < UNDO_SECS => {
                alive();
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            _ => {
                let _ = c.kill();
                let _ = c.wait();
                return Err(format!("the engine was not done in {UNDO_SECS} s"));
            }
        }
    }
}

/// An update (or a rollback) waits while a game is in front, while the hold holds, and while the
/// hold's staged release still has jobs queued (applying restarts the engine, and its
/// undo_all would resume the whole queue in one tick, the freeze the staged release prevents).
pub fn update_waits(game_in_front: bool, holding: bool, releasing: bool) -> bool {
    game_in_front || holding || releasing
}

/// What the update waits for, in the words of the hub (`updater::Status::state` and `game_closed`). `game`: one runs, or a
/// recording or the pause file holds; `waits`: `update_waits`; `cause`: what the hold was for (empty: an engine restart
/// found it).
pub fn update_waits_for(game: bool, waits: bool, cause: &str) -> (&'static str, bool) {
    use crate::updater::{WAITING_GAME, WAITING_JOBS};
    let by_game = !cause.is_empty() && cause != PAUSE_FILE && !cause.starts_with(RECORDING);
    match (waits, game, by_game) {
        (true, true, _) => (WAITING_GAME, false),
        // its game is gone: nobody has to close anything
        (true, false, true) => (WAITING_GAME, true),
        _ => (WAITING_JOBS, false),
    }
}
/// `hold_cause` of what is no game.
const RECORDING: &str = "the RecBox recording";
const PAUSE_FILE: &str = "your pause file";

/// Everything paused now, by whichever part: (pid, exe).
pub fn paused_now(open: &[crate::shadow::Entry]) -> Vec<(u32, String)> {
    open.iter().filter(|e| matches!(e.action, crate::safety::Action::Suspend)).map(|e| (e.pid, e.exe.clone())).collect()
}

/// An update (or going back) that was asked for, against the pauses of your jobs that no game made (the overload pause, the
/// disk pause, the memory rule, waits at a start). The restart lets everything run in one moment: on 2026-12-27 at 16:05:35
/// 174 jobs of the overload pause went at once, the CPU was full and 3.4 GB of RAM were left. So it waits until nothing is
/// paused. Those pauses end by themselves within a minute or two, but a new one can follow, and the memory rule's has no
/// end: after LIMIT_MS no part pauses anything new and what is left goes a few at a time, in two minutes at most. While a
/// game runs or its hold holds (`update_waits`) it waits as long as that lasts, as before.
#[derive(Default)]
pub struct Leaving {
    asked: Option<u64>,
    /// (time of the next step, how many go at each)
    lets_go: Option<(u64, usize)>,
}
impl Leaving {
    pub const LIMIT_MS: u64 = 120_000;
    const STEP_MS: u64 = 5_000;
    const STEPS: usize = 24;
    /// Every other part of Paceline pauses nothing new now.
    pub fn lets_go(&self) -> bool {
        self.lets_go.is_some()
    }
    /// One look (`ms`: awake time). `game`: `update_waits`. `idle`: the disk's idle share. True: not yet; and the pids that
    /// go on now.
    pub fn look(&mut self, asked: bool, game: bool, held: &[(u32, String)], first: &std::collections::HashSet<u32>, ms: u64, idle: impl FnOnce() -> Option<f64>) -> (bool, Vec<u32>) {
        if !asked || game || held.is_empty() {
            *self = Leaving::default();
            return (asked && game, vec![]);
        }
        let since = *self.asked.get_or_insert(ms);
        if self.lets_go.is_none() && ms.saturating_sub(since) >= Self::LIMIT_MS {
            self.lets_go = Some((ms, held.len().div_ceil(Self::STEPS)));
        }
        let Some((at, n)) = self.lets_go.as_mut().filter(|x| ms >= x.0) else { return (true, vec![]) };
        *at = ms + Self::STEP_MS;
        let n = (*n).max(crate::governor::release_batch(idle()));
        let mut go = crate::governor::release_order(held, first);
        go.truncate(n);
        (go.len() < held.len(), go)
    }
}

/// A stop: what is paused goes on in up to ten steps, a second apart, before the rest is undone at once. The app waits 30 s
/// for a stop, and a few jobs are no crowd: five at a time or more. `nap` waits a second and returns the time then.
pub fn let_go_staged<A: crate::actuate::Actuator>(enf: &mut crate::shadow::Enforcer<A>, first: &std::collections::HashSet<u32>, now: u64, why: &str, mut nap: impl FnMut() -> u64) -> Vec<crate::shadow::Entry> {
    let order = crate::governor::release_order(&paused_now(enf.open()), first);
    let (mut out, mut now) = (Vec::new(), now);
    for (i, step) in order.chunks(order.len().div_ceil(10).max(5)).enumerate() {
        if i > 0 {
            now = nap().max(now);
        }
        out.extend(enf.undo_where(now, why, |e| matches!(e.action, crate::safety::Action::Suspend) && step.contains(&e.pid)));
    }
    out
}

/// A known game (evidence for GameJudge): an exe Paceline judged a game before on real evidence
/// (fullscreen in front, sustained 3D, or known through one of those). Being on the owner's
/// "Always a game" list once is not evidence: taken off the list, it is judged again.
pub fn known_game(seen: &std::collections::BTreeMap<String, GameSeen>, exe: &str) -> bool {
    seen.get(&crate::collectors::exe_key(exe)).is_some_and(|g| g.why != "you marked it a game")
}

/// Records this sample's games in `seen` (exe as Windows names it, lower-case key). True when a
/// new exe was added (worth saving at once).
pub fn note_games(seen: &mut std::collections::BTreeMap<String, GameSeen>, games: &[(String, &str)], now: u64) -> bool {
    let mut added = false;
    for (exe, why) in games {
        let k = crate::collectors::exe_key(exe);
        let e = seen.entry(k).or_insert_with(|| {
            added = true;
            GameSeen { exe: exe.clone(), why: why.to_string(), first: now, last: now }
        });
        e.last = now;
        e.why = why.to_string();
    }
    added
}

pub fn load_json<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> T {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_json<T: Serialize>(p: &Path, v: &T) {
    let _ = write_atomic(p, &serde_json::to_string_pretty(v).unwrap());
}

/// Distinct days that have a stored `samples-<day>.jsonl` file, newest first.
pub fn stored_sample_days(store: &crate::storage::Store) -> Vec<i64> {
    let mut days: Vec<i64> = store
        .files()
        .into_iter()
        .filter(|f| f.1.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("samples-")))
        .map(|f| f.0)
        .collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days.dedup();
    days
}

/// Incremental reader of the stored self-meter files: per file the bytes already read and the
/// (samples, over-budget samples) seen in them. The engine keeps one across loops (a meter row
/// every 1-2 s: re-reading 7 days each minute would break its own budget); `paceline status`
/// starts from an empty one. Disk only: a sample still in the engine's RAM buffer proves nothing.
#[derive(Default, Debug)]
pub struct MeterTally {
    files: std::collections::HashMap<std::path::PathBuf, (u64, u64, u64)>,
}

impl MeterTally {
    /// (samples, over-budget samples) stored in one meter file.
    pub fn file(&mut self, p: &Path) -> (u64, u64) {
        use std::io::{Read, Seek, SeekFrom};
        let ent = self.files.entry(p.to_path_buf()).or_default();
        let len = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        if len < ent.0 {
            *ent = (0, 0, 0);
        }
        if len > ent.0 {
            if let Ok(mut f) = std::fs::File::open(p) {
                let mut buf = Vec::new();
                if f.seek(SeekFrom::Start(ent.0)).is_ok() && f.read_to_end(&mut buf).is_ok() {
                    // whole lines only: a line being appended is read on the next call
                    let end = buf.iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
                    for l in String::from_utf8_lossy(&buf[..end]).lines().filter(|l| !l.trim().is_empty()) {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(l) {
                            ent.1 += 1;
                            // a row without a verdict proves nothing: it counts as over budget
                            if v["over_budget"].as_bool() != Some(false) {
                                ent.2 += 1;
                            }
                        }
                    }
                    ent.0 += end as u64;
                }
            }
        }
        (ent.1, ent.2)
    }
}

/// THE promotion evidence, shared by the engine (at start and after each store flush) and by
/// `paceline status`. Both read only what is on disk, so both always show the same mode and the
/// same met/unmet conditions:
/// - days: distinct days with stored samples (never calendar days since the first start);
/// - budget over the WHOLE window = the newest `window_days` sample days: every one of them has
///   stored self-meter samples and not one sample is over budget (not only the last verdict);
/// - every stored game session compared with governor2 (at least one) agreed; a session whose only
///   games are names not_game refuses (python.exe, from an older detection) is no evidence;
/// - PresentMon overhead measured and stored at least once.
pub fn promotion_evidence(store: &crate::storage::Store, st: &EngineState, now: u64, window_days: u32, tally: &mut MeterTally) -> Evidence {
    let since = |t: u64| if t == 0 || now < t { 0.0 } else { (now - t) as f64 / 86400.0 };
    let days = stored_sample_days(store);
    let window: Vec<i64> = days.iter().take(window_days.max(1) as usize).copied().collect();
    let (mut rows, mut over, mut newest_over, mut missing) = (0u64, 0u64, None::<i64>, 0usize);
    for d in &window {
        let (r, o) = tally.file(&store.dir().join(format!("meter-{}.jsonl", crate::util::day_string(*d as u64 * 86400))));
        rows += r;
        over += o;
        if r == 0 {
            missing += 1;
        }
        if o > 0 && newest_over.is_none() {
            newest_over = Some(*d);
        }
    }
    let within_budget = !window.is_empty() && missing == 0 && over == 0;
    let budget_detail = if window.is_empty() {
        "no data yet".to_string()
    } else if over > 0 {
        format!("over budget in {over} of {}, newest on {}", crate::util::count(rows as u64, "check"), crate::util::day_string(newest_over.unwrap_or(0) as u64 * 86400))
    } else if missing > 0 {
        format!("no self-meter data on {missing} of {}", crate::util::count(window.len() as u64, "day"))
    } else if rows == 1 {
        format!("inside budget in the 1 check over {}", crate::util::count(window.len() as u64, "day"))
    } else {
        format!("inside budget in all {rows} checks over {}", crate::util::count(window.len() as u64, "day"))
    };
    let rows_of = |k: &str| store.read_stored(k).iter().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).collect::<Vec<_>>();
    // only game sessions count (collectors::is_game_session): a row shorter than the minimum,
    // stored by an older engine, is not a session
    let refused_only = |v: &serde_json::Value| {
        let names: Vec<&str> = ["ours", "governor2"].iter().filter_map(|k| v[*k].as_array()).flatten().filter_map(|n| n.as_str()).collect();
        !names.is_empty() && names.iter().all(|n| crate::collectors::not_game(n))
    };
    let sessions: Vec<_> = rows_of("sessions").into_iter().filter(|v| crate::collectors::is_game_session(v) && !refused_only(v)).map(|v| ((), crate::collectors::session_agrees(&v))).filter(|v| v.1.is_some()).collect();
    let pm = rows_of("presentmon");
    let presentmon_detail = match pm.last() {
        None => "not measured yet (needs a game in front with PresentMon installed)".to_string(),
        Some(v) => format!("{:.2}% CPU and {:.0} MB while capturing {}", v["cpu_pct"].as_f64().unwrap_or(0.0), v["ram_mb"].as_f64().unwrap_or(0.0), v["game"].as_str().unwrap_or("a game")),
    };
    Evidence {
        baseline_days: days.len() as f64,
        within_budget,
        budget_detail,
        sessions: sessions.len() as u32,
        sessions_disagree: sessions.iter().filter(|v| v.1 == Some(false)).count() as u32,
        presentmon_rows: pm.len() as u32,
        presentmon_detail,
        rules_live_days: since(st.rules_live_since),
        learning_off: st.learning_off,
    }
}

/// The JSON the view and `paceline status --json` show for promotion (owner terms).
pub fn promotion_json(cfg: &crate::config::Config, ev: &Evidence) -> serde_json::Value {
    let c = crate::shadow::promotion_conditions(cfg, ev);
    serde_json::json!({"ready": c.iter().all(|x| x.met), "conditions": c})
}

/// True when the config store holds a backup written after `prev_cfg_write` (the config write
/// the engine loaded last): only then is the reload an applied change that goes on probation.
/// A hand edit or a rollback writes no newer backup, so it starts no probation and a rollback
/// cannot cascade into another rollback.
/// The owner's own edit from the app (`ConfigStore::apply_owner`) keeps its backup apart, never in
/// `backups()`, so it starts no probation: a later p99 judgment never undoes the owner's rule.
pub fn new_apply_since(cfgs: &crate::config::ConfigStore, prev_cfg_write: Option<std::time::SystemTime>) -> bool {
    let newest = cfgs.backups().last().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    match (newest, prev_cfg_write) {
        (Some(b), Some(prev)) => b > prev,
        (Some(_), None) => true,
        _ => false,
    }
}

/// (baseline - arm) / baseline; positive = the arm made frame times shorter.
pub fn reward_delta(base: f64, arm: f64) -> f64 {
    if base > 0.0 {
        ((base - arm) / base).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// A Suspend an undo had to leave in place (see shadow::stranded_suspends): one event each,
/// naming the process and the manual fix, so a frozen process is never silent. Written and
/// synced at once (as the journal), never through the batched buffer: the dropped row is never
/// replayed again, so a crash before the next flush would lose the alert for good.
/// the ONE builder of the anti-cheat guard (safety::AcGuard), for the startup replay
/// and for every loop. `game_tree` = detected games and their children (empty before detection
/// has samples). Pids of open `hold` rows count as own jobs even if they left the job tree (a
/// held job is resumed, never left frozen by the guard).
/// True for a Claude process image (claude.exe, any case).
pub fn is_claude(exe: &str) -> bool {
    let e = exe.trim();
    e.eq_ignore_ascii_case("claude.exe") || e.eq_ignore_ascii_case("claude")
}

/// The jobs a hold may suspend. A hold never suspends what input goes through (safety::input_program), claude.exe or
/// anything in a Claude session tree (every descendant of a running claude.exe), even when its
/// command line matches a job root. `pairs` = (pid, parent pid), `exe_of` = pid -> image name.
pub fn hold_targets(jobs: &std::collections::HashSet<u32>, pairs: &[(u32, u32)], exe_of: &std::collections::HashMap<u32, String>) -> std::collections::HashSet<u32> {
    let claude: std::collections::HashSet<u32> = exe_of.iter().filter(|(_, e)| is_claude(e)).map(|(p, _)| *p).collect();
    let tree = crate::collectors::descendants(pairs, &claude);
    jobs.iter().copied().filter(|p| !tree.contains(p) && !exe_of.get(p).is_some_and(|e| is_claude(e) || crate::safety::input_program(e))).collect()
}

/// The jobs a hold may suspend with `hold.claude_jobs` on: what a claude.exe started too, as governor2 does; never
/// claude.exe itself (safety::check refuses it as well).
pub fn hold_targets_with(claude_jobs: bool, jobs: &std::collections::HashSet<u32>, pairs: &[(u32, u32)], exe_of: &std::collections::HashMap<u32, String>) -> std::collections::HashSet<u32> {
    if !claude_jobs {
        return hold_targets(jobs, pairs, exe_of);
    }
    jobs.iter().copied().filter(|p| !exe_of.get(p).is_some_and(|e| is_claude(e) || crate::safety::input_program(e))).collect()
}

/// The journal reason of a hold suspend: it always names what holds.
/// `now_games` = game exes detected this sample; `recording` = the RecBox exe recording now;
/// `kept` = game exes of this hold still running (under 3% 3D); `cause` = what started or last
/// kept this hold (for the quiet window).
pub fn hold_reason(now_games: &[String], recording: Option<&str>, kept: &[String], cause: &str) -> String {
    if !now_games.is_empty() {
        format!("game running ({}): our jobs held (no timed release)", now_games.join(", "))
    } else if let Some(r) = recording {
        format!("RecBox recording ({r}): our jobs held")
    } else if !kept.is_empty() {
        format!("game still running ({}): our jobs held (no timed release)", kept.join(", "))
    } else {
        format!("quiet window after {}: our jobs held", if cause.is_empty() { "the last game" } else { cause })
    }
}

pub fn build_guard(installed: &[String], running: &[String], known: &std::collections::BTreeSet<String>, game_tree: std::collections::HashSet<u32>, own_jobs: &std::collections::HashSet<u32>, open: &[crate::shadow::Entry]) -> crate::safety::AcGuard {
    let mut own = own_jobs.clone();
    own.extend(open.iter().filter(|e| ["hold", crate::jobs::DISK, crate::jobs::MEMORY, crate::jobs::LOW, crate::pressure::PAUSE, crate::startlimit::START].contains(&e.feature.as_str())).map(|e| e.pid));
    crate::safety::AcGuard {
        installed: installed.to_vec(),
        running: running.to_vec(),
        pids: if running.is_empty() { Default::default() } else { game_tree },
        known_games: if installed.is_empty() { Default::default() } else { known.iter().cloned().collect() },
        own,
    }
}

/// Seconds the startup replay waits while a kernel anti-cheat runs, so game detection has
/// samples and the guard knows which processes are games before any undo opens one.
pub const REPLAY_WAIT_SECS: u64 = 10;

/// Rule, hold and kept-arm marks of the processes an undo just closed rows on, so the loop
/// applies them again (a replay or an undo taken along from under a newer row).
/// A process background calming may slow (both sites: the restraint bundle and the learner's
/// restraint arm): never the app in front (and its children), never the recording RecBox, which
/// goes first while it records.
pub fn calm_ok(pid: u32, fg_tree: &std::collections::HashSet<u32>, recording: Option<u32>) -> bool {
    !fg_tree.contains(&pid) && recording != Some(pid)
}

pub fn forget_applied(applied: &mut std::collections::HashSet<(u32, String)>, out: &[crate::shadow::Entry]) {
    let pids: std::collections::HashSet<u32> = out.iter().filter(|e| e.pid != 0).map(|e| e.pid).collect();
    applied.retain(|(p, k)| !(pids.contains(p) && (k.starts_with("rule ") || k == "hold" || k.starts_with("kept "))));
}

/// A startup replay waiting for game detection: (due time, journal ids reopened).
pub type PendingReplay = Option<(u64, std::collections::HashSet<u64>)>;

/// Crash recovery at engine start: reopen the journal's open live rows, set the
/// actuator's guard from `build_guard` (services + known games; no game tree yet), then undo
/// at once, except rows `deferred_replay` undoes later in the loop, with detected games and
/// own jobs in the guard:
/// - while a kernel anti-cheat runs, every row, REPLAY_WAIT_SECS later;
/// - while one is installed, a row whose process is still young (AcGuard::young), once its
///   grace has ended. A young process is refused only until it is known not to be a game, so
///   its undo waits instead of failing for good (round 2 harness: a young own job was left
///   changed).
pub fn startup_replay<A: crate::actuate::Actuator>(
    enf: &mut crate::shadow::Enforcer<A>,
    journal: &[crate::shadow::Entry],
    installed: &[String],
    running: &[String],
    known: &std::collections::BTreeSet<String>,
    now: u64,
    set_guard: impl FnOnce(&mut A, crate::safety::AcGuard),
) -> (Vec<crate::shadow::Entry>, PendingReplay, Vec<(u32, String)>) {
    let mut ids = enf.reopen(journal);
    // pauses made by handle ended with the engine that made them: Windows let those processes run at that moment. Their
    // rows are closed now (nothing is written), so a game that is still on holds them again at once
    let gone: std::collections::HashSet<u64> = enf.open().iter().filter(|e| ids.contains(&e.id) && matches!(e.action, crate::safety::Action::Suspend) && e.before == crate::actuate::PAUSED_BY_HANDLE).map(|e| e.id).collect();
    ids.retain(|id| !gone.contains(id));
    let mut let_go = enf.undo_reopened(now, "Paceline ended without its stop: Windows let this process run again at that moment", &gone);
    // held jobs leaving their hold all in one tick: the
    // game hold's suspends left by a crash are not undone here at once (277 at once was
    // governor2's 12-05 freeze); they go to the hold's staged release, pid and exe returned
    let held: Vec<(u32, String)> = enf.open().iter().filter(|e| ids.contains(&e.id) && is_hold_suspend(e)).map(|e| (e.pid, e.exe.clone())).collect();
    let held_ids: std::collections::HashSet<u64> = enf.open().iter().filter(|e| ids.contains(&e.id) && is_hold_suspend(e)).map(|e| e.id).collect();
    ids.retain(|id| !held_ids.contains(id));
    enf.adopt(&held_ids);
    let g = build_guard(installed, running, known, Default::default(), &Default::default(), enf.open());
    let mut due = if running.is_empty() { now } else { now + REPLAY_WAIT_SECS };
    // what has no open row waits as long: an undo that was refused, a child of a slowed program
    enf.wait_until(due);
    let mut later = std::collections::HashSet::new();
    for e in enf.open().iter().filter(|e| ids.contains(&e.id)) {
        if !running.is_empty() {
            later.insert(e.id);
        }
        if g.young_row(e.pid, &e.exe, e.created, now) {
            later.insert(e.id);
            due = due.max(crate::safety::filetime_secs(e.created) + crate::safety::AC_GRACE_SECS);
        }
    }
    set_guard(&mut enf.act, g);
    let now_ids: std::collections::HashSet<u64> = ids.difference(&later).copied().collect();
    let_go.extend(enf.undo_reopened(now, crate::shadow::REPLAY_WHY, &now_ids));
    (let_go, if later.is_empty() { None } else { Some((due, later)) }, held)
}

/// `hold.pause_file` is there: the owner asks for a hold by hand.
pub fn pause_file_name(path: &str) -> Option<String> {
    let p = Path::new(path);
    (!path.is_empty() && p.exists()).then(|| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

/// What the busy-disk hold and the memory rule read, from <root>/state/probe-readings.json instead of the PC
/// (cargo feature `probe-faults`, never in a shipped build): {"disk_ms": 9, "queue": 0, "free_mb": 1500}.
#[cfg(feature = "probe-faults")]
fn probe_readings(root: &Path) -> Option<(crate::jobs::DiskReading, f64)> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("state").join("probe-readings.json")).ok()?).ok()?;
    Some((crate::jobs::DiskReading { ms: v["disk_ms"].as_f64()?, queue: v["queue"].as_f64()? }, v["free_mb"].as_f64()?))
}
#[cfg(not(feature = "probe-faults"))]
fn probe_readings(_root: &Path) -> Option<(crate::jobs::DiskReading, f64)> {
    None
}

/// The choke's readings from the same file, and the only programs it may touch then (names starting with `only`), so a
/// probe's engine never slows a program of this PC: {"cpu": 9, "disk_ms": 180, "queue": 109, "per_sec": 600,
/// "free_mb": 3900, "total_mb": 32768, "pageins": 2400, "late": 5, "game": "plgame.exe", "only": "pl"}.
/// None in a shipped build.
#[cfg(feature = "probe-faults")]
pub fn probe_choke(root: &Path) -> Option<(crate::pressure::Reading, serde_json::Value)> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("state").join("probe-readings.json")).ok()?).unwrap_or_default();
    let n = |k: &str| v[k].as_f64();
    let r = crate::pressure::Reading {
        cpu: n("cpu").unwrap_or(5.0),
        read_mb: Some(0.0),
        disk: Some(crate::pressure::DiskNow { name: "0 C:".into(), ms: n("disk_ms").unwrap_or(0.0), queue: n("queue").unwrap_or(0.0), per_sec: n("per_sec").unwrap_or(1000.0) }),
        free_mb: n("free_mb"),
        total_mb: n("total_mb").unwrap_or(32_768.0),
        pageins: Some(n("pageins").unwrap_or(0.0)),
        late_ms: n("late"),
        late_now: None,
    };
    Some((r, v))
}
#[cfg(not(feature = "probe-faults"))]
pub fn probe_choke(_root: &Path) -> Option<(crate::pressure::Reading, serde_json::Value)> {
    None
}

/// A game hold's suspend (the rows the staged release lets go).
pub fn is_hold_suspend(e: &crate::shadow::Entry) -> bool {
    e.feature == "hold" && matches!(e.action, crate::safety::Action::Suspend)
}

/// The deferred half of `startup_replay`, once due; the caller has set the loop's guard.
pub fn deferred_replay<A: crate::actuate::Actuator>(enf: &mut crate::shadow::Enforcer<A>, pending: &mut PendingReplay, now: u64) -> Option<Vec<crate::shadow::Entry>> {
    if !pending.as_ref().is_some_and(|(due, _)| now >= *due) {
        return None;
    }
    let (_, ids) = pending.take()?;
    Some(enf.undo_reopened(now, crate::shadow::REPLAY_WHY, &ids))
}

/// When the stop (or restart) may undo every open row: once no open row's process is still
/// young under the anti-cheat guard. Only a row reopened at start can be young
/// and still wait (the loop changes no young process but the plain ones, which need no wait), so this waits at most AC_GRACE_SECS, and only
/// when a stop comes right after a restart; an undo then never fails for youth alone.
pub fn undo_ready_at(open: &[crate::shadow::Entry], g: &crate::safety::AcGuard, now: u64) -> u64 {
    open.iter()
        .filter(|e| g.young_row(e.pid, &e.exe, e.created, now))
        .map(|e| crate::safety::filetime_secs(e.created) + crate::safety::AC_GRACE_SECS)
        .fold(now, u64::max)
}

/// Sleeps until `undo_ready_at`, then returns the time to undo at.
pub fn wait_until_undo_ready(open: &[crate::shadow::Entry], g: &crate::safety::AcGuard, now: u64) -> u64 {
    let until = undo_ready_at(open, g, now);
    while crate::util::now_secs() < until {
        #[cfg(windows)]
        crate::kin::engine_beat();
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    crate::util::now_secs().max(now)
}

pub fn report_stranded(store: &mut crate::storage::Store, out: &[crate::shadow::Entry], now: u64) {
    // an unverifiable row is logged loudly too, with its manual fix
    for e in out.iter().filter(|e| e.kind == crate::shadow::UNRESTORABLE) {
        let ev = serde_json::json!({"ts": now, "event": "change could not be undone", "pid": e.pid, "exe": e.exe, "journal_id": e.undo_of,
            // the row's own reason is the cause (no creation time, or an undo the
            // anti-cheat guard or the OS refused); never a fixed text
            "why": e.reason,
            "fix": crate::shadow::manual_fix(e)});
        if let Err(x) = crate::storage::append_durable(store.dir(), "events", now, &ev) {
            store.push("events", &serde_json::json!({"ts": now, "event": "durable event write failed", "error": x.to_string(), "event_lost_risk": ev}));
        }
    }
    for e in crate::shadow::stranded_suspends(out) {
        let ev = serde_json::json!({"ts": now, "event": "process left suspended", "pid": e.pid, "exe": e.exe, "journal_id": e.undo_of,
            "why": "an older Paceline suspended it; this version lists the exe as protected/anti-cheat and never opens it for write",
            "fix": "resume it by hand (Resource Monitor: right-click the process, Resume process) or end it"});
        if let Err(x) = crate::storage::append_durable(store.dir(), "events", now, &ev) {
            // disk refused: keep it in the batch so a later flush can still write it
            store.push("events", &serde_json::json!({"ts": now, "event": "durable event write failed", "error": x.to_string(), "event_lost_risk": ev}));
        }
    }
}
/// Open rule changes the config no longer asks for ("Remove rule" in the app undoes it)
/// : the rule of that app was removed or now names another rule first, its action left
/// the rule (an edit), "Prioritize my games and listed apps" is off, or "Use cores efficiently"
/// is off for a cpu set change. Checked on every config reload; the engine undoes these rows.
pub fn rules_to_undo(open: &[crate::shadow::Entry], cfg: &crate::config::Config, goals: &crate::config::GoalsCfg, topo: &crate::collectors::Topology) -> std::collections::HashSet<u64> {
    open.iter()
        .filter(|e| e.feature == "rules")
        .filter(|e| {
            let wanted = goals.prioritize
                && (goals.efficient_cores || !matches!(e.action, crate::safety::Action::CpuSets(_)))
                && crate::governor::acting_rule(cfg, &e.exe).is_some_and(|r| e.reason == format!("rule {}", r.name) && crate::governor::rule_actions(r, topo).0.contains(&e.action));
            !wanted
        })
        .map(|e| e.id)
        .collect()
}

#[cfg(not(windows))]
pub fn run(_root: &Path) -> Result<i32, String> {
    Err("the Paceline engine runs on Windows only".into())
}

#[cfg(windows)]
pub use win::run;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::actuate::WinActuator;
    use crate::collectors::{self, live, FrameParser, Topology};
    use crate::config::{name_matches, ConfigStore};
    use crate::governor::{self, Hold, PowerSwitch, Restrainer};
    use crate::jobs::{self, JobProc, MemStep};
    use crate::learner::{self, arms_for, judge, Learner, Session, Step, Trial, Verdict};
    use crate::pack::{self, Pack, StatsRecord};
    use crate::pressure;
    use crate::startlimit;
    use crate::safety::{Action, Priority, Restraint, Target};
    use crate::selfmeter::{interval_secs, SelfMeter};
    use crate::shadow::{mode_for, Enforcer, Entry, Feature, Mode};
    use crate::storage::Store;
    use crate::updater::{self, Version};
    use crate::util::{day_string, median, now_ms, now_secs, percentile};
    use serde_json::{json, Value};
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::io::BufRead;
    use std::sync::mpsc;

    struct FrameSource {
        pid: u32,
        game: String,
        child: std::process::Child,
        rx: mpsc::Receiver<f64>,
        /// the Windows trace PresentMon opened: it outlives a killed PresentMon
        trace: String,
        /// our arguments take the trace's name over from whoever has it
        claims: bool,
        began: std::time::Instant,
        /// wall ms and PresentMon CPU time at start: its overhead is measured over the capture
        t0: (u64, u64),
    }

    /// Ends frame capture; a capture of 10 s or more stores PresentMon's own CPU and RAM cost
    /// (plan Phase 0: "PresentMon overhead measured").
    fn close_frames(frames: &mut Option<FrameSource>, store: &mut Store, ncpu: u32) {
        if let Some(f) = frames.take() {
            let (now, pid) = (now_ms(), f.child.id());
            if now.saturating_sub(f.t0.0) >= 10_000 {
                if let Some(u) = live::usage(pid) {
                    let pct = collectors::cpu_percent(u.cpu_100ns.saturating_sub(f.t0.1), (now - f.t0.0) * 10_000, ncpu);
                    store.push("presentmon", &json!({"ts": now / 1000, "game": f.game, "secs": (now - f.t0.0) / 1000, "cpu_pct": pct, "ram_mb": u.working_set as f64 / 1_048_576.0}));
                }
            }
        }
    }

    /// The Windows trace these PresentMon arguments use, and whether they take the name over from whoever has it.
    fn trace_of(args: &[String]) -> (String, bool) {
        let is = |a: &str, n: &str| a.starts_with('-') && a.trim_start_matches('-') == n;
        let name = args.iter().position(|a| is(a, "session_name")).and_then(|i| args.get(i + 1)).cloned();
        (name.unwrap_or_else(|| "PresentMon".into()), args.iter().any(|a| is(a, "stop_existing_session")))
    }

    #[cfg(test)]
    #[test]
    fn the_trace_is_named_by_the_arguments() {
        let t = |s: &str| trace_of(&s.split(' ').map(String::from).collect::<Vec<_>>());
        assert_eq!(t("--process_id 5 --session_name paceline --stop_existing_session"), ("paceline".into(), true));
        assert_eq!(t("-session_name mine -output_stdout"), ("mine".into(), false), "one dash works in PresentMon too");
        assert_eq!(t("--output_stdout"), ("PresentMon".into(), false), "its own default name, not taken over");
    }

    impl FrameSource {
        /// PresentMon for one game pid (our own child; killed when the game leaves the front).
        fn start(root: &Path, cfg: &crate::config::Config, pid: u32, game: &str) -> Result<FrameSource, String> {
            let exe = if cfg.presentmon.path.is_empty() { root.join("tools").join("PresentMon.exe") } else { cfg.presentmon.path.clone().into() };
            if !exe.exists() {
                return Err(format!("PresentMon not found at {}", exe.display()));
            }
            let base: Vec<String> = if cfg.presentmon.args.is_empty() {
                ["--process_id", "{pid}", "--output_stdout", "--no_console_stats", "--v1_metrics", "--session_name", "paceline", "--stop_existing_session"].iter().map(|s| s.to_string()).collect()
            } else {
                cfg.presentmon.args.clone()
            };
            let args: Vec<String> = base.iter().map(|a| a.replace("{pid}", &pid.to_string())).collect();
            let (trace, claims) = trace_of(&args);
            let mut child = crate::util::hidden(&exe.to_string_lossy())
                .args(args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
            let out = child.stdout.take().ok_or("no stdout")?;
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut p = FrameParser::default();
                for l in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some(f) = p.line(&l) {
                        if tx.send(f).is_err() {
                            break;
                        }
                    }
                }
            });
            let t0 = (now_ms(), live::usage(child.id()).map(|u| u.cpu_100ns).unwrap_or(0));
            Ok(FrameSource { pid, game: game.to_string(), child, rx, trace, claims, began: std::time::Instant::now(), t0 })
        }
        fn drain(&self) -> Vec<f64> {
            self.rx.try_iter().collect()
        }
    }

    impl Drop for FrameSource {
        fn drop(&mut self) {
            // without --stop_existing_session PresentMon ends at once when the name is taken: that trace is another program's
            let ran = matches!(self.child.try_wait(), Ok(None)) && self.began.elapsed().as_millis() > 2000;
            let _ = self.child.kill();
            let _ = self.child.wait();
            // its trace would go on collecting graphics events with nobody reading them
            if self.claims || ran {
                live::stop_trace(&self.trace);
            }
        }
    }

    struct Active {
        pid: u32,
        dim: String,
        t: Trial,
    }

    /// The hold's name lists, compiled once per config.
    struct JobNames {
        roots: Vec<regex::Regex>,
        skip: Vec<regex::Regex>,
        exempt: governor::Named,
    }
    impl JobNames {
        /// The patterns as one text: a list made with other ones is of no use.
        fn of(h: &crate::config::HoldCfg) -> String {
            json!([h.roots(), h.skip]).to_string()
        }
        fn new(h: &crate::config::HoldCfg) -> JobNames {
            let skip = h.skip.iter().filter_map(|r| regex::RegexBuilder::new(r).case_insensitive(true).build().ok()).collect();
            JobNames { roots: governor::compile_roots(h.roots()), skip, exempt: governor::Named::new(&h.exempt) }
        }
    }
    /// What the low priority step looks at, parents first: the jobs, and what else of yours runs low by us (a program a
    /// job left behind that no job pattern names).
    fn low_tree<'a>(procs: &'a [live::Proc], born: &HashMap<u32, u64>, jobs: &HashSet<u32>, low: &jobs::Low) -> Vec<(&'a live::Proc, u64)> {
        let mut v: Vec<(&live::Proc, u64)> = procs.iter().filter(|p| p.pid != std::process::id()).filter_map(|p| Some((p, *born.get(&p.pid)?))).collect();
        v.sort_by_key(|x| x.1);
        let me = live::user_sid(std::process::id());
        let mut left: HashMap<u32, u64> = HashMap::new();
        v.retain(|(p, c)| {
            let behind = !jobs.contains(&p.pid) && (low.reached(p.pid, p.ppid, *c) || left.get(&p.ppid).is_some_and(|b| b <= c)) && me.is_some() && live::user_sid(p.pid) == me;
            if behind {
                left.insert(p.pid, *c);
            }
            behind || jobs.contains(&p.pid)
        });
        v
    }
    /// One process as jobs::Low wants it (query rights only); None when it is gone.
    fn low_proc(p: &live::Proc, born: &HashMap<u32, u64>, now_ms: u64, readonly: &[String]) -> Option<jobs::LowProc> {
        let (created, (class, io, mem)) = (*born.get(&p.pid)?, live::priorities(p.pid)?);
        let writable = crate::safety::may_open_for_write(&p.exe, readonly) && live::query_check(p.pid).is_ok();
        let t = Target { pid: p.pid, exe: p.exe.clone(), same_user: true, own_job: true, writable, created, ..Default::default() };
        Some(jobs::LowProc { t, parent: p.ppid, class, io, mem, age_secs: age_secs(created, now_ms), job: false, keeps: false })
    }
    fn age_secs(created: u64, now_ms: u64) -> f64 {
        now_ms as f64 / 1000.0 - (created as f64 / 1e7 - 11_644_473_600.0)
    }
    /// Slowed with its app (pressure::Choke), by its row or from its first moment: it runs at our values, not at its own, so
    /// the low priority waits until it was given back.
    fn slowed(enf: &Enforcer<WinActuator>, choke: &pressure::Choke, pid: u32, created: u64) -> bool {
        enf.open().iter().chain(enf.refused()).any(|e| e.pid == pid && e.created == created && e.feature == pressure::CALM) || choke.unsettled(&(pid, created), &live::priorities)
    }
    /// Before the low priority is undone: whatever inherited it and has no journal row yet (younger than
    /// jobs::INHERIT_SECS, or started since the last sample) gets its row now and is put back with the rest.
    /// How many rows that made; None: nothing of ours runs low.
    fn take_young(enf: &mut Enforcer<WinActuator>, choke: &pressure::Choke, low: &mut jobs::Low, names: &JobNames, readonly: &[String], now: u64) -> Option<usize> {
        let rows: HashSet<u32> = enf.open().iter().filter(|e| e.feature == jobs::LOW).map(|e| e.pid).collect();
        if rows.is_empty() && low.is_empty() {
            return None;
        }
        let (procs, wall) = (live::processes(), now_ms());
        let born: HashMap<u32, u64> = procs.iter().filter_map(|p| live::usage(p.pid).map(|u| (p.pid, u.created))).collect();
        let pairs = collectors::real_children(&procs.iter().map(|p| (p.pid, p.ppid)).collect::<Vec<_>>(), &|p| born.get(&p).copied());
        let me = live::user_sid(std::process::id());
        let tree = governor::job_tree(&pairs, &names.roots, &|p| live::command_line(p).filter(|c| !names.skip.iter().any(|r| r.is_match(c))), &|p| me.is_some() && live::user_sid(p) == me, &[]);
        let v: Vec<jobs::LowProc> = low_tree(&procs, &born, &tree, low).into_iter().filter(|(p, c)| !rows.contains(&p.pid) && !slowed(enf, choke, p.pid, *c)).filter_map(|(p, _)| low_proc(p, &born, wall, readonly)).collect();
        enf.act.ac.own.extend(v.iter().map(|p| p.t.pid));
        low.lower(enf, &v, 0.0, readonly, now);
        Some(enf.open().iter().filter(|e| e.feature == jobs::LOW && !rows.contains(&e.pid)).count())
    }
    /// After the low priority was undone: hundreds of synced rows take seconds, and a job not yet put back hands its low
    /// priority to whatever it starts meanwhile. Looks again until two looks in a row find none (a program being
    /// started is listed a moment after it took its parent's priority).
    fn put_back_late(enf: &mut Enforcer<WinActuator>, choke: &pressure::Choke, low: &mut jobs::Low, names: &JobNames, readonly: &[String], now: u64, why: &str) -> Vec<Entry> {
        let (mut out, mut clean) = (Vec::new(), 0);
        for _ in 0..20 {
            match take_young(enf, choke, low, names, readonly, now) {
                None => break,
                Some(0) => clean += 1,
                Some(_) => {
                    clean = 0;
                    out.extend(enf.undo_where(now, why, |e| e.feature == jobs::LOW));
                }
            }
            if clean == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        out
    }

    /// A second of a stop, with the sign of life the launcher waits for.
    fn nap() -> u64 {
        crate::kin::engine_beat();
        std::thread::sleep(std::time::Duration::from_secs(1));
        now_secs()
    }
    /// At the end of an engine: what the limit on starts learned, its test's block as far as it came, and the leaks.
    fn keep(data: &Path, store: &mut Store, limiter: &startlimit::StartLimit, test: &mut startlimit::Test, leaks: &crate::leaks::Leaks, now: u64) {
        if let Some(b) = test.finish(now, limiter.counts) {
            store.push("limits", &b);
        }
        if limiter.changed {
            let _ = write_atomic(&startlimit::Learned::file(data), &serde_json::to_string(&limiter.learned).unwrap_or_default());
        }
        if *leaks != Default::default() {
            let _ = write_atomic(&crate::leaks::Leaks::file(data), &serde_json::to_string(leaks).unwrap_or_default());
        }
    }

    /// The samples of 20 s put together: [start, average, low, high, RAM %, GPU %, samples, samples at 85% or more, and
    /// with two graphics cards the GPU % of each].
    struct Step20 {
        k: u64,
        cpu: (f64, f64, f64),
        ram: (f64, u32),
        gpu: f64,
        cards: ([f64; 2], u32),
        n: u32,
        full: u32,
    }
    impl Step20 {
        fn add(v: &mut VecDeque<Step20>, now: u64, cpu: f64, ram: Option<f64>, gpu: f64, cards: Option<[f64; 2]>) {
            let k = now / 20;
            if v.back().is_none_or(|s| s.k != k) {
                v.push_back(Step20 { k, cpu: (0.0, f64::MAX, 0.0), ram: (0.0, 0), gpu: 0.0, cards: ([0.0; 2], 0), n: 0, full: 0 });
                v.retain(|s| s.k + 45 > k && s.k <= k);
            }
            let Some(s) = v.back_mut() else { return };
            s.cpu = (s.cpu.0 + cpu, s.cpu.1.min(cpu), s.cpu.2.max(cpu));
            s.ram = (s.ram.0 + ram.unwrap_or(0.0), s.ram.1 + ram.is_some() as u32);
            (s.gpu, s.n, s.full) = (s.gpu + gpu, s.n + 1, s.full + pressure::maxed(cpu) as u32);
            if let Some(c) = cards {
                s.cards = ([s.cards.0[0] + c[0], s.cards.0[1] + c[1]], s.cards.1 + 1);
            }
        }
        fn json(&self) -> Value {
            let r = |x: f64| (x * 10.0).round() / 10.0;
            let n = self.n.max(1) as f64;
            let card = |i: usize| (self.cards.1 > 0).then(|| r(self.cards.0[i] / self.cards.1 as f64));
            json!([self.k * 20, r(self.cpu.0 / n), r(self.cpu.1), r(self.cpu.2), if self.ram.1 > 0 { Some(r(self.ram.0 / self.ram.1 as f64)) } else { None }, r(self.gpu / n), self.n, self.full, card(0), card(1)])
        }
    }
    /// One look at what chokes a PC; two looks closer than this say nothing new.
    fn look(root: &Path, g: &mut live::ChokeGauge, at: &mut u64, choke: &mut pressure::Choke, study: &mut crate::memory::CleanStudy, feel: &crate::feel::Feel, cfg: &crate::config::Config, ms: u64) {
        if ms.saturating_sub(*at) < 600 {
            return;
        }
        *at = ms;
        // a probe that sets "real" keeps only its list of programs from the file, and is measured for real
        let r = crate::engine::probe_choke(root).filter(|p| p.1["real"] != true).map(|p| p.0).unwrap_or_else(|| pressure::Reading { late_ms: feel.p95(5), late_now: feel.p95(2), ..g.read() });
        study.note(ms, r.pageins.unwrap_or(0.0), r.read_mb.unwrap_or(0.0));
        choke.det.note(&cfg.pressure, cfg.restraint.total_cpu_pct, &r, ms);
    }
    /// The engine ends or restarts: every calming undone, and what calmed programs started meanwhile too, looked for
    /// until two looks in a row find none (as put_back_late does for the jobs).
    fn calm_off(choke: &mut pressure::Choke, enf: &mut Enforcer<WinActuator>, cfg: &crate::config::Config, now: u64, why: &str) -> Vec<Entry> {
        let mut out = vec![];
        let mut clean = 0;
        let guard = enf.act.ac.clone();
        let until = now_secs() + crate::safety::AC_GRACE_SECS + 5;
        // one that is too new to be opened beside an anti-cheat is waited for, as wait_until_undo_ready does for a row
        while (choke.slows() || choke.waits()) && (clean < 2 || choke.waits() && now_secs() < until) {
            let now = now_secs().max(now);
            let procs = live::Rates::default().next(&live::snapshot(), 1);
            let me = live::user_sid(std::process::id());
            let by: HashMap<u32, &pressure::P> = procs.iter().map(|p| (p.pid, p)).collect();
            let target = |pid: u32| {
                let p = by.get(&pid);
                let (exe, created) = p.map(|p| (p.exe.clone(), p.created)).unwrap_or_default();
                let writable = crate::safety::may_open_for_write(&exe, &cfg.readonly) && live::query_check(pid).is_ok();
                let refused = guard.refuse(pid, &live::exe_path(pid).unwrap_or_else(|| exe.clone()), created, now_secs());
                Target { pid, created, same_user: me.is_some() && live::user_sid(pid) == me, writable, refused, exe, ..Default::default() }
            };
            let h = pressure::Hands { now, procs: &procs, target: &target, prio: &live::priorities, readonly: &cfg.readonly, steer: None };
            choke.put_back(enf, &h);
            let undone = choke.let_go(enf, &h, why);
            clean = if undone.is_empty() { clean + 1 } else { 0 };
            out.extend(undone);
            std::thread::sleep(std::time::Duration::from_millis(if choke.waits() { 1_000 } else { 100 }));
        }
        out
    }
    /// Jobs no pressure pause may touch: named in hold.exempt or on the Never touch list, with everything they start.
    fn exempt_jobs<'a>(jobs: &HashSet<u32>, pairs: &[(u32, u32)], exe_of: &HashMap<u32, String>, names: &JobNames, never: &[String], cmd: &dyn Fn(&u32) -> Option<&'a str>) -> HashSet<u32> {
        collectors::descendants(pairs, &jobs.iter().copied().filter(|p| exe_of.get(p).is_some_and(|e| names.exempt.has(e, cmd(p)) || never.iter().any(|x| name_matches(x, e)))).collect())
    }
    /// Jobs no hold may pause: on the Never touch list, with everything they start.
    fn never_jobs(own_jobs: &HashSet<u32>, pairs: &[(u32, u32)], exe_of: &HashMap<u32, String>, never: &[String]) -> HashSet<u32> {
        collectors::descendants(pairs, &own_jobs.iter().copied().filter(|p| exe_of.get(p).is_some_and(|e| never.iter().any(|x| name_matches(x, e)))).collect())
    }
    /// What the window and `paceline status` tell about choking.
    fn choke_json(c: &pressure::Choke, past: &[pressure::Episode], cfg: &crate::config::Config, late: Option<f64>, now: u64) -> Value {
        let all = pressure::whole(past, c.now_ep.iter().chain(c.game_now()));
        let l = &c.det.last;
        let runs = c.now_ep.as_ref().map(|e| e.key());
        // "active" and "now": the overload on record, until it was quiet for a while. "pressing": what presses at this very
        // look; the CPU is full when the number shown is at least "full_at"
        json!({"on": cfg.pressure.enabled && cfg.restraint.enabled, "active": c.det.active(), "pressing": c.det.pressing(), "full_at": cfg.restraint.total_cpu_pct, "now": c.now_ep, "for_game": c.for_game,
            // programs that run slowed now, of how many apps
            "held": c.held.0, "held_apps": c.held.1, "cpu": l.cpu.round(),
            "today": pressure::today(&all, &crate::util::local_day_string(now)), "past": all.iter().rev().filter(|e| !e.game() && Some(e.key()) != runs).take(8).collect::<Vec<_>>(),
            "late_ms": late.map(f64::round), "disk_queue": l.disk.as_ref().map(|d| d.queue.round()), "disk_wait_ms": l.disk.as_ref().map(|d| d.wait_ms().round()),
            "free_mb": l.free_mb.map(f64::round), "pageins": l.pageins.map(f64::round)})
    }

    fn mtime(p: &Path) -> Option<std::time::SystemTime> {
        std::fs::metadata(p).and_then(|m| m.modified()).ok()
    }

    pub fn run(root: &Path) -> Result<i32, String> {
        let data = crate::util::data_dir(root);
        std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
        let kept_roots = crate::engine::keep_job_roots(&data, collectors::governor2_root);
        let mut cfgs = ConfigStore::new(&data);
        let mut cfg = cfgs.load().map_err(|e| e.join("; "))?;
        let mut cfg_mtime = mtime(&cfgs.path());
        // the app's goal switches (data/goals.json, never config.json keys), reloaded on change
        let goals_path = crate::config::GoalsCfg::path(&cfgs.dir);
        let (mut goals, mut goals_warning) = crate::config::GoalsCfg::load_checked(&cfgs.dir, None);
        let (q, mut pressure_warning) = crate::config::load_pressure(&cfgs.dir, None);
        cfg.pressure = q;
        let mut pressure_mtime = if pressure_warning.is_some() { None } else { mtime(&cfgs.path().with_file_name("pressure.json")) };
        let mut pressure_said = None;
        if pressure_warning.is_none() {
            crate::config::keep_good_pressure(&cfgs.dir, &cfg.pressure);
        }
        let mut goals_mtime = if goals_warning.is_some() { None } else { mtime(&goals_path) };
        let state_path = data.join("state.json");
        let new_install = !state_path.exists();
        let mut st: EngineState = load_json(&state_path);
        st.cleaner_starts_off |= new_install;
        // what the owner chose in the window (data/choices.json): the limit on starts, servers, programs not told of
        let (mut choices, mut choices_warning) = crate::config::Choices::load_checked(&cfgs.dir, None);
        let mut choices_mtime = if choices_warning.is_some() { None } else { mtime(&crate::config::Choices::path(&cfgs.dir)) };
        let mut choices_said = None;
        st.job_roots_settled |= kept_roots == Ok(true);
        let learner_path = data.join("learner.json");
        let mut models = load_json(&learner_path);
        if crate::engine::drop_refused_games(&mut st, &mut models, &cfg.games.always) {
            save_json(&state_path, &st);
            save_json(&learner_path, &models);
        }
        let now0 = now_secs();
        if st.first_seen == 0 {
            st.first_seen = now0;
        }
        if st.install_id.is_empty() {
            st.install_id = crate::util::hex(&crate::util::random_bytes::<16>());
        }
        // keep_days 90: the longest kind window (sessions, for the Games view's "last seen"); every
        // other kind keeps its own shorter window (storage::WINDOWS)
        let mut store = Store::new(&data.join("store"), 90, 1 << 30);
        if kept_roots != Ok(true) {
            let why = kept_roots.err().unwrap_or_else(|| "none found on this PC".into());
            store.push("events", &json!({"ts": now0, "event": "the game hold has no job patterns: set hold.job_roots in config.json", "error": why}));
        }
        let topo = Topology { sets: live::cpu_sets() };
        let hw = topo.class_name();
        let journal: Vec<Entry> = crate::shadow::read_rows(store.read_all("journal"));
        let mut enf = Enforcer::new(WinActuator { hybrid: topo.hybrid(), ..Default::default() }, journal.iter().map(|e| e.id).max().unwrap_or(0) + 1);
        // every journal row is written as it is made (a live one before its change), and synced behind it (offload)
        let jdir = store.dir().to_path_buf();
        let mut writer = crate::offload::Writer::start();
        let mut jfile = writer.journal(&jdir);
        enf.j.sink = Some(Box::new(move |e: &Entry| jfile.append(e.ts, e).map_err(|x| x.to_string())));
        let mut jmany = writer.journal(&jdir);
        enf.j.many = Some(Box::new(move |m: &crate::shadow::Many| jmany.append(m.ts, m).map_err(|x| x.to_string())));
        // the replay undoes through the same anti-cheat guard as the loop. Services
        // and known games are read first; while a kernel anti-cheat runs (or a row's process is
        // still young), the replay waits inside the loop so detected games and own jobs are in
        // the guard too.
        let (mut ac_installed, mut ac_running, mut ac_checked) = {
            let (i, r) = live::kernel_ac();
            (i, r, now0)
        };
        let (replayed, mut pending_replay, replay_held) = crate::engine::startup_replay(&mut enf, &journal, &ac_installed, &ac_running, &st.known_games, now0, |a, g| a.ac = g);
        crate::engine::report_stranded(&mut store, &replayed, now0);
        // the view's "changes Paceline could not undo": what only the owner can put back (Enforcer::needs_owner)
        let no_undo_row = |e: &Entry| json!({"id": e.id, "of": e.id, "ts": e.ts, "pid": e.pid, "exe": e.exe, "action": e.action, "reason": e.reason, "fix": crate::shadow::manual_fix(e)});
        // gate note "journal kept fully in memory": the startup read is only for replay and what
        // could not be undone; the loop never holds the whole journal
        let mut low = jobs::Low::default();
        low.seed(&journal);
        // what runs slowed by the engine before this one with no open row for it: put back in the loop
        let mut choke = pressure::Choke::default();
        // (first what ended with its program: nothing it started days ago is to be looked for)
        enf.settle_ended(now0);
        choke.take_over(&enf, pressure::left_slowed(&live::Rates::default().next(&live::snapshot(), 1), &journal, &live::priorities));
        drop(journal);
        // replayed entries come back through drain() below; listed once there
        let mut learner = Learner::new(cfg.learner.clone(), models, now0 ^ 0x5eed_5eed);
        let mut priors: Option<Pack> = load_json(&data.join("priors.json"));
        let mut gpu = live::Gpu::new();
        // read again every minute: a card can come, go, or get a new number (a driver update)
        let (mut cards, mut cards_at) = (None, 0u64);
        // the hold's staged release (governor2 v2.3: a batch per 5 s, sized by disk0 idle)
        let (mut release, mut disk0) = (crate::governor::Release::default(), live::Gpu::with_path(live::DISK0_IDLE));
        // a hold a crash left behind is let go staged, as at the end of a game (startup_replay),
        // never before a deferred replay is due (the anti-cheat wait) or a young row's grace ends
        if !replay_held.is_empty() {
            release.start(&replay_held, now0);
            let ready = crate::engine::undo_ready_at(enf.open(), &enf.act.ac, now0);
            release.next_at = release.next_at.max(pending_replay.as_ref().map_or(0, |p| p.0)).max(ready);
        }
        let ncpu = live::logical_cpus();
        let mut meter = SelfMeter::new(ncpu);
        let (mut power, mut power_high, mut hold, mut restr) = (PowerSwitch::default(), None::<bool>, Hold::default(), Restrainer::default());
        // the hold's game identities (pid -> creation time) and what started or last kept it
        let (mut hold_ident, mut hold_cause): (HashMap<u32, u64>, String) = (HashMap::new(), String::new());
        let view: crate::web::Shared = Default::default();
        view.lock().unwrap().root = Some(root.to_path_buf());
        // no tray here: the desktop app (src/app, PacelineApp.exe) owns the one tray icon. A Start with
        // Windows value from before the app is pointed at the app (startup::refresh).
        if let Err(e) = crate::startup::refresh(root) {
            store.push("events", &json!({"ts": now0, "event": "startup refresh failed", "error": e}));
        }
        if cfg.view.enabled {
            if let Err(e) = crate::web::spawn(cfg.view.port, view.clone()) {
                store.push("events", &json!({"ts": now0, "event": "view failed", "error": e.to_string()}));
            }
        }
        let (mut prev_cpu, mut prev_sys, mut prev_wall) = (HashMap::<u32, u64>::new(), live::system_times(), now_ms());
        // the reopened hold rows are this engine's to let go: marked applied, never suspended twice
        let mut applied: HashSet<(u32, String)> = replay_held.iter().map(|(p, _)| (*p, "hold".to_string())).collect();
        let (mut over_budget, mut last_meter, mut recent, mut healthy) = (false, Value::Null, VecDeque::<Value>::new(), false);
        // promotion: the same on-disk evidence `paceline status` reads, refreshed after each flush
        let mut tally = crate::engine::MeterTally::default();
        let mut ev = crate::engine::promotion_evidence(&store, &st, now0, cfg.enforce.baseline_days, &mut tally);
        let mut cmp = collectors::SessionCompare::default();
        // the hub's bus (src/bus.rs, src/app/bus.rs): this engine is the Process plugin. Every 5 s it
        // publishes game.active and load and reads everyone's signals (temps, recording.active),
        // with governor2's real log; with no hub it works alone
        let (mut bus_at, mut gov2_log, mut last_total, mut bus_cost) = (0u64, None::<Option<String>>, 0.0f64, crate::bus::Cost::default());
        let mut gov2 = collectors::Gov2Seen::default();
        // governor2 runs as a PowerShell script: alive when a PowerShell command line names it
        let gov2_running = |procs: &[live::Proc]| procs.iter().filter(|p| p.exe.eq_ignore_ascii_case("powershell.exe") || p.exe.eq_ignore_ascii_case("pwsh.exe")).any(|p| live::command_line(p.pid).is_some_and(|c| c.to_ascii_lowercase().contains("governor2")));
        let mut exited_at = 0u64;
        // the jobs' own parts besides the game hold (src/jobs.rs), and governor2 beside them
        let (mut names, mut disk_hold, mut mem_hold, mut gauge) = (JobNames::new(&cfg.hold), jobs::DiskHold::default(), jobs::MemHold::default(), None::<live::DiskGauge>);
        let (mut g2, mut low_at, mut denied) = (collectors::Gov2Light::default(), 0u64, HashSet::<jobs::Key>::new());
        // jobs whose parent has ended, and the memory of the paused ones (src/unload.rs)
        let orphans_file = data.join("jobs-seen.json");
        let mut orphans = governor::Orphans::from_json(&std::fs::read_to_string(&orphans_file).unwrap_or_default(), &JobNames::of(&cfg.hold));
        let (mut orphans_said, mut orphans_at) = (String::new(), 0u64);
        let mut unload = crate::unload::Unloader::default();
        // scripts above held jobs that serve a pipe or did not say (pid, creation time): asked once a hold
        let mut pipe_servers = HashSet::<(u32, u64)>::new();
        let mut born = HashMap::<u32, u64>::new();
        // heavy jobs wait at their start while RAM is short (src/startlimit.rs), its on/off test, and what a server is
        let (mut limiter, mut limit_test, mut servers) = (startlimit::StartLimit::new(load_json(&startlimit::Learned::file(&data))), startlimit::Test::default(), jobs::Servers::default());
        let (mut heavy_at, mut leaving) = (now0, crate::engine::Leaving::default());
        // programs that grow and grow (src/leaks.rs): looked at once a minute
        let (mut leaks, mut leaks_at, mut leak_looks): (crate::leaks::Leaks, u64, u32) = (load_json(&crate::leaks::Leaks::file(&data)), 0, 0);
        let (mut leak_notes, mut ram_top) = (VecDeque::<crate::leaks::Leak>::new(), Value::Null);
        let (mut hold_log, mut hold_log_err) = (crate::holdlog::HoldLog::default(), None::<String>);

        let my_sid = live::user_sid(std::process::id());
        let (mut cmd_cache, mut sid_cache) = (HashMap::<u32, Option<String>>::new(), HashMap::<u32, Option<Vec<u8>>>::new());
        let mut sessions: HashMap<u32, Session> = HashMap::new();
        let mut game_judge = collectors::GameJudge::default();
        // what chokes the PC (src/pressure.rs), what the owner feels of it, and what a memory clean does
        let (mut gauge_now, mut gauge_ms, mut rates, feel) = (live::ChokeGauge::new(), 0u64, live::Rates::default(), crate::feel::Feel::start());
        let mut chokes = pressure::Episode::read(["chokes", "covers"].iter().flat_map(|k| store.read_stored_since(k, (now0 / 86400) as i64 - 2)));
        chokes.sort_by_key(|e| e.ts);
        // the last engine ended in the middle of one: the same one goes on
        choke.go_on(&chokes, now0);
        // the app in front that does not respond (src/stuck.rs)
        let mut stuck = crate::stuck::Watch::new(crate::stuck::Stuck::read(store.read_stored_since("events", (now0 / 86400) as i64 - crate::stuck::DAYS)));
        let mut study = crate::memory::CleanStudy::from_rows(store.read_stored("cleans").iter().filter_map(|l| serde_json::from_str(l).ok()).collect());
        // the last quarter of an hour in the window's own 20 s steps: what has not reached the disk yet
        let mut steps: VecDeque<Step20> = VecDeque::new();
        let (mut low_ram, mut notice) = (crate::memory::LowRam::default(), Value::Null);
        let (mut mem_worker, mut mem_asked) = (crate::offload::Helper::start(), None::<(crate::memory::MemReading, f64, bool)>);
        let bus = crate::offload::Bus::start();
        let mut mem_counters = crate::memory::MemCounters::new();
        let mut mem_backoff = crate::memory::Backoff::new(&cfg.memory);
        let (mut mem_next, mut mem_saved, mut mem_last_purge, mut mem_helper, mut mem_view) = (0u64, 0u64, 0u64, false, Value::Null);
        // the Memory plugin's last reading,
        // read every 5 s here when the plugin is off
        let (mut ram_now, mut ram_at) = (None::<crate::memory::MemReading>, 0u64);
        let (mut trial, mut frames) = (None::<Active>, None::<FrameSource>);
        let (mut sub_frames, mut sub_start) = (Vec::<f64>::new(), now0);
        let mut p99_hist: VecDeque<(u64, f64)> = VecDeque::new();
        let mut probation: Option<(u64, f64)> = None;
        let (upd_tx, upd_rx) = mpsc::channel::<Result<Option<String>, String>>();
        let (pack_tx, pack_rx) = mpsc::channel::<Result<(Vec<u8>, String), String>>();
        let mut update_running = false;
        // updates (the hub's Updates card): checked at this start when the owner's switch is on, then
        // every check_hours; downloaded in the background; a downloaded one is applied at this start
        // (the next sign-in or app restart) or on Restart to update, never while the owner is gaming
        let mut next_update_check = 0u64;
        let (mut apply_asked, mut rollback_asked, mut waiting_said) = (updater::load_state(root).ready.is_some(), false, false);
        {
            let up = updater::load_state(root);
            let said = updater::read_status(root);
            if let Some(s) = updater::start_status(&up, &said, &updater::release_key(&cfg.update), now0) {
                updater::write_status(root, &s);
            }
        }
        let stop_file = root.join("state").join("stop");
        // a stop file written before this session started (app Exit or `paceline stop` while no
        // Paceline ran) is not a request to it: dropped, judged ONCE per session. Under a launcher
        // of this build the launcher judged it at the session start (util::SESSION_ENV says so, and
        // whether it dropped one); this engine, and every restart of it, obeys any stop file it
        // finds. Under an older launcher (it sets no SESSION_ENV and never judges) the launcher's
        // first engine judges against the launcher's start and records the launcher (pid and
        // creation time, in state/session); a restart under the same launcher finds it and obeys.
        // An engine run on its own judges at its start unless a launcher of this build runs.
        // SESSION_ENV counts only when this engine's parent is the launcher (a shell's value never does)
        let launcher = crate::util::parent_launcher(root);
        let session_env = launcher.and_then(|_| std::env::var(crate::util::SESSION_ENV).ok());
        // EXIT_STOPPED only to a launcher that knows it (it sets SESSION_ENV); an older launcher
        // reads any code but 0 as a crash and restarts the engine, so it gets 0
        let stopped_code = if session_env.is_some() { crate::engine::EXIT_STOPPED } else { 0 };
        // (one that only undoes leaves a stop file to the engine after it)
        let undo_only = std::env::var_os(crate::engine::UNDO_ENV).is_some();
        let stale_dropped = match session_env.as_deref() {
            _ if undo_only => false,
            Some(v) => v == crate::util::SESSION_STALE_DROPPED,
            None => match launcher {
                Some((pid, created)) => {
                    let mark = root.join("state").join("session");
                    let id = format!("{pid}:{created}");
                    if std::fs::read_to_string(&mark).map(|s| s.trim() == id).unwrap_or(false) {
                        false
                    } else {
                        let dropped = crate::engine::discard_stale_stop(&stop_file, created);
                        let _ = std::fs::create_dir_all(root.join("state"));
                        let _ = std::fs::write(&mark, &id);
                        dropped
                    }
                }
                None => !crate::util::mutex_exists(crate::util::SESSION_MUTEX) && crate::engine::discard_stale_stop(&stop_file, crate::util::process_start_ms()),
            },
        };
        if stale_dropped {
            store.push("events", &json!({"ts": now0, "event": "stale stop file ignored at start"}));
        }
        let mut watch = crate::offload::Watch::start(cfgs.path(), goals_path.clone(), stop_file.clone());
        // what this engine starts (PresentMon, curl, reg) ends with it; it ends itself when its launcher is gone
        crate::kin::children_end_with_me();
        let owner = launcher.and_then(|(pid, _)| crate::kin::Owner::of(pid));
        let mut orphaned = undo_only;
        // on trial after an update: when this version fails, an older launcher goes back to one that cannot read the rows of
        // a calming. None is made until the version is proven (seconds after the first sample)
        let mut unproven = updater::load_state(root).pending.is_some();
        live::stay_awake();
        loop {
            let now = now_secs();
            // the next sample is due one interval after this one STARTED
            let sample_start = std::time::Instant::now();
            let mut laps = crate::offload::Laps::start();
            let seen_files = watch.now();
            crate::kin::engine_beat();
            if !orphaned && owner.as_ref().is_some_and(|o| o.gone()) {
                orphaned = true;
                store.push("events", &json!({"ts": now, "event": "the launcher ended: everything is undone and the engine ends too"}));
            }
            if seen_files.stop || orphaned {
                // the stop file stays until the undo is done and saved: a crash on the way leaves
                // it for the engine the launcher restarts, which obeys it
                let now = crate::engine::wait_until_undo_ready(enf.open(), &enf.act.ac, now);
                #[cfg(feature = "probe-faults")]
                crate::engine::probe_fault(root, "mid-undo");
                if let Some(w) = unload.finish() {
                    enf.freed(&w, now);
                }
                let mut out = crate::engine::let_go_staged(&mut enf, servers.pids(), now, "engine stopped", nap);
                let now = now_secs().max(now);
                take_young(&mut enf, &choke, &mut low, &names, &cfg.readonly, now);
                out.extend(calm_off(&mut choke, &mut enf, &cfg, now, "engine stopped"));
                out.extend(enf.undo_all(now, "engine stopped"));
                out.extend(put_back_late(&mut enf, &choke, &mut low, &names, &cfg.readonly, now, "engine stopped"));
                out.extend(enf.give_back_refused(now_secs().max(now), true, &live::priorities));
                hold_log.stop(now);
                crate::engine::report_stranded(&mut store, &out, now);
                close_frames(&mut frames, &mut store, ncpu);
                if let Some(row) = cmp.finish(now) {
                    store.push("sessions", &row);
                }
                choke.finish(now).iter().for_each(|e| store.push(e.store(), e));
                stuck.finish().iter().for_each(|s| store.push("events", &s.line()));
                keep(&data, &mut store, &limiter, &mut limit_test, &leaks, now);
                // journal rows were written as they were made (Enforcer::sink); synced before the stop is confirmed
                let _ = enf.drain();
                (enf.j.sink, enf.j.many) = (None, None);
                writer.finish();
                let _ = store.flush(now);
                save_json(&state_path, &st);
                if !undo_only {
                    let _ = std::fs::remove_file(&stop_file);
                }
                return Ok(stopped_code);
            }
            // config hot reload (hand edits, MCP); only a backup newer than the last load = an
            // applied change on probation; any other reload ends a running probation unjudged
            let m = seen_files.config;
            let mut reloaded = false;
            if m != cfg_mtime {
                let prev = cfg_mtime;
                cfg_mtime = m;
                match cfgs.load() {
                    Ok(c) => {
                        // other patterns name other jobs: what the old ones named is none any more
                        if c.hold.job_roots != cfg.hold.job_roots || c.hold.skip != cfg.hold.skip {
                            orphans = Default::default();
                        }
                        // (its own file, read below)
                        cfg = crate::config::Config { pressure: cfg.pressure.clone(), ..c };
                        reloaded = true;
                        names = JobNames::new(&cfg.hold);
                        denied.clear();
                        learner.cfg = cfg.learner.clone();
                        let applied_change = crate::engine::new_apply_since(&cfgs, prev);
                        if applied_change {
                            let before: Vec<f64> = p99_hist.iter().filter(|x| x.0 + 600 >= now).map(|x| x.1).collect();
                            probation = median(&before).map(|b| (now, b));
                        } else {
                            probation = None;
                        }
                        store.push("events", &json!({"ts": now, "event": "config reloaded", "probation": probation.is_some()}));
                    }
                    Err(e) => store.push("events", &json!({"ts": now, "event": "config rejected", "errors": e})),
                }
            }
            if seen_files.pressure != pressure_mtime || pressure_warning.is_some() {
                // a bad one keeps the settings in use and is tried again next sample, like goals.json
                let (q, w) = crate::config::load_pressure(&cfgs.dir, Some(&cfg.pressure));
                if w.is_none() {
                    pressure_mtime = seen_files.pressure;
                    crate::config::keep_good_pressure(&cfgs.dir, &q);
                    store.push("events", &json!({"ts": now, "event": "pressure settings reloaded"}));
                    reloaded = true;
                }
                pressure_warning = w;
                cfg.pressure = q;
            }
            if pressure_warning != pressure_said {
                if let Some(w) = &pressure_warning {
                    store.push("events", &json!({"ts": now, "event": "pressure settings rejected", "warning": w}));
                }
                pressure_said = pressure_warning.clone();
            }
            if seen_files.choices != choices_mtime || choices_warning.is_some() {
                // a bad one keeps the choices in use and is tried again next sample, like goals.json
                let (c, w) = crate::config::Choices::load_checked(&cfgs.dir, Some(&choices));
                if w.is_none() {
                    choices_mtime = seen_files.choices;
                }
                (choices, choices_warning) = (c, w);
            }
            if choices_warning != choices_said {
                if let Some(w) = &choices_warning {
                    store.push("events", &json!({"ts": now, "event": "the window's choices rejected", "warning": w}));
                }
                choices_said = choices_warning.clone();
            }
            let gm = seen_files.goals;
            if gm != goals_mtime || goals_warning.is_some() {
                // an unreadable goals.json keeps the goals in use and is tried again next sample
                // (its mtime is not taken), never read as "both on"
                let (g, w) = crate::config::GoalsCfg::load_checked(&cfgs.dir, Some(&goals));
                if w.is_none() {
                    goals_mtime = gm;
                }
                if w != goals_warning {
                    if let Some(w) = &w {
                        store.push("events", &json!({"ts": now, "event": "goals unreadable", "warning": w}));
                    }
                    goals_warning = w;
                }
                if g != goals {
                    goals = g;
                    reloaded = true;
                    store.push("events", &json!({"ts": now, "event": "goals reloaded", "goals": goals}));
                }
            }
            // whoever keeps jobs low or pauses them must not run low itself (a job started Paceline, or governor2 lowered it)
            if cfg.hold.enabled && !names.roots.is_empty() {
                crate::actuate::not_lowered(std::process::id());
            }
            laps.lap("settings");
            let mono = (crate::util::awake_secs() * 1000.0) as u64;
            look(root, &mut gauge_now, &mut gauge_ms, &mut choke, &mut study, &feel, &cfg, mono);
            unload.disk(choke.det.last.disk.as_ref());
            writer.slow.store(choke.det.disk_slow(&cfg.pressure), std::sync::atomic::Ordering::Relaxed);
            let snap = live::snapshot();
            let rated = rates.next(&snap, ncpu);
            watch.programs(snap.iter().filter(|s| s.pid > 4).map(|s| (s.pid, s.created)));
            let procs: Vec<live::Proc> = if snap.is_empty() { live::processes() } else { snap.iter().map(|s| live::Proc { pid: s.pid, ppid: s.ppid, exe: s.exe.clone() }).collect() };
            let exe_of: HashMap<u32, String> = procs.iter().map(|p| (p.pid, p.exe.clone())).collect();
            let pairs: Vec<(u32, u32)> = procs.iter().map(|p| (p.pid, p.ppid)).collect();
            let wall = now_ms();
            // from the same one call; a process of its own is opened only when that call failed
            let use_of: HashMap<u32, live::Usage> = if snap.is_empty() {
                procs.iter().filter(|p| p.pid > 4).filter_map(|p| live::usage(p.pid).map(|u| (p.pid, u))).collect()
            } else {
                snap.iter().filter(|s| s.pid > 4).map(|s| (s.pid, s.usage())).collect()
            };
            // services and protected processes are listed too now; calming and the top list keep to what may be changed
            let hidden: HashSet<u32> = snap.iter().filter(|s| s.session == 0 || crate::safety::readonly_reason(&s.exe, &[]).is_some()).map(|s| s.pid).collect();
            // a pid Windows gave to another process since the last sample: what was known of the old one is not true of it
            for (p, u) in &use_of {
                if born.insert(*p, u.created).is_some_and(|c| c != u.created) {
                    cmd_cache.remove(p);
                    sid_cache.remove(p);
                    applied.retain(|k| k.0 != *p);
                }
            }
            born.retain(|p, _| exe_of.contains_key(p));
            // a job's children are real ones only (governor2 v2.5)
            let job_pairs = collectors::real_children(&pairs, &|p| use_of.get(&p).map(|u| u.created));
            // of an app that is stuck the app itself, not the stand-in window Windows shows for it
            let front_now = live::front();
            let fg = front_now.pid;
            let fg_tree = collectors::descendants(&pairs, &[fg].into_iter().collect());
            // governor2 job tree ($t): roots by a regex over the command line (minus $skip), same
            // user SID only, plus descendants. Command line and SID are read once per pid (cached
            // while it runs). Our own jobs never count as games (governor2 gpu3d skips $t).
            cmd_cache.retain(|p, _| exe_of.contains_key(p));
            sid_cache.retain(|p, _| exe_of.contains_key(p));
            // for questions about pipes, in all of this look
            let mut pipe_wait = std::time::Duration::from_millis(250);
            // what an exempt job left behind when it ended, with everything that starts
            let mut left_exempt: HashSet<u32> = HashSet::new();
            let jobs: HashSet<u32> = if cfg.hold.roots().is_empty() {
                HashSet::new()
            } else {
                for p in &procs {
                    cmd_cache.entry(p.pid).or_insert_with(|| live::command_line(p.pid));
                }
                let mut tree = governor::job_tree(&job_pairs, &names.roots, &|p| cmd_cache.get(&p).cloned().flatten().filter(|c| !names.skip.iter().any(|r| r.is_match(c))), &|_| true, &[]);
                // one whose parent has ended stays one of them while it is plainly that job's own work: nothing that serves
                // others, stands by itself or has windows, no game, no Claude session, nor Paceline. In doubt it is none
                let heirs = orphans.heirs(&pairs, &job_pairs, &|p| born.get(&p).copied(), &live::console_of, &tree);
                if !heirs.is_empty() {
                    let (tcp, udp) = (live::listening(), live::udp_ports());
                    let plain = |p: u32| {
                        let (Some(e), Some(Some(c))) = (exe_of.get(&p), cmd_cache.get(&p)) else { return governor::Left::Free };
                        if e.eq_ignore_ascii_case("conhost.exe") {
                            return governor::Left::Console;
                        }
                        let work = !e.to_ascii_lowercase().starts_with("paceline")
                            && !cfg.games.always.iter().any(|g| collectors::same_exe(g, e))
                            && !crate::engine::known_game(&st.games_seen, e)
                            && !crate::engine::is_claude(e)
                            && !governor::is_claude_script(c)
                            && !governor::skipped(c, &names.skip)
                            && live::is_console(p)
                            && live::console_of(p) != 0
                            && tcp.as_ref().is_some_and(|m| !m.contains_key(&p))
                            && udp.as_ref().is_some_and(|m| !m.contains(&p));
                        if work { governor::Left::Work } else { governor::Left::Free }
                    };
                    let mut kept = governor::own_work(heirs.keys().copied(), &job_pairs, &tree, &plain);
                    if !kept.is_empty() {
                        let t = std::time::Instant::now();
                        let pipes = live::pipes_of(&kept.iter().copied().collect::<Vec<_>>(), pipe_wait);
                        pipe_wait = pipe_wait.saturating_sub(t.elapsed());
                        kept = governor::own_work(heirs.keys().copied(), &job_pairs, &tree, &|p| match plain(p) {
                            governor::Left::Work if governor::serves_a_pipe(pipes.get(&p).map(Vec::as_slice)) => governor::Left::Free,
                            x => x,
                        });
                    }
                    left_exempt = collectors::descendants(&job_pairs, &heirs.iter().filter(|x| *x.1).map(|x| *x.0).collect());
                    left_exempt.retain(|p| kept.contains(p));
                    tree.extend(kept);
                }
                for p in &tree {
                    sid_cache.entry(*p).or_insert_with(|| live::user_sid(*p));
                }
                tree.retain(|p| my_sid.is_some() && sid_cache.get(p).cloned().flatten() == my_sid);
                tree
            };
            laps.lap("programs");
            let sample3d = gpu.sample();
            let per3d = collectors::sum_3d(&sample3d);
            if now.abs_diff(cards_at) >= 60 {
                (cards, cards_at) = (collectors::two_cards(live::gpu_cards()), now);
            }
            let card_pct = cards.as_ref().map(|c: &[collectors::GpuCard; 2]| [collectors::card_3d(&sample3d, c[0].luid), collectors::card_3d(&sample3d, c[1].luid)]);
            laps.lap("graphics load");
            let gpu_pct = collectors::load_sum(per3d.values().copied());
            // game detection with real evidence and the owner's games list (collectors::GameJudge)
            let overrides = collectors::GameOverrides { always: cfg.games.always.clone(), never: cfg.games.never.clone() };
            let running: Vec<u32> = procs.iter().map(|p| p.pid).collect();
            let game_front = collectors::game_front(fg, &job_pairs, &|p| exe_of.get(&p).cloned(), &overrides);
            let judged = {
                // "a known game" is one Paceline itself judged a game on real evidence
                // (games_seen), not every name the old 3D-only detection saved into known_games
                let seen = &st.games_seen;
                game_judge.sample(
                    now,
                    &collectors::GameInputs {
                        per3d: &per3d,
                        exe_of: &|p| exe_of.get(&p).cloned(),
                        threshold: cfg.hold.gpu_3d_pct,
                        jobs: &jobs,
                        fg_tree: &game_front,
                        fullscreen: live::foreground_fullscreen(),
                        known: &|e: &str| crate::engine::known_game(seen, e) && !overrides.not_game(e),
                        overrides: &overrides,
                        running: &running,
                    },
                )
            };
            let games: Vec<u32> = judged.iter().map(|g| g.0).collect();
            let seen_now: Vec<(String, &str)> = judged.iter().filter_map(|(p, w)| exe_of.get(p).map(|e| (e.clone(), *w))).collect();
            if crate::engine::note_games(&mut st.games_seen, &seen_now, now) {
                save_json(&state_path, &st);
            }
            let game_fg = games.iter().copied().find(|g| fg_tree.contains(g));
            // governor2's own verdict on the same sample, compared per game session
            if now >= bus_at + 5 {
                bus_at = now;
                let game = game_fg.or(games.first().copied()).and_then(|g| exe_of.get(&g).cloned());
                let (c, r) = bus_cost.sample();
                bus.tick(crate::bus::port(cfg.bus.port), json!({"game.active": game, "load": (last_total * 10.0).round() / 10.0}), c, r);
                // decision 2026-12-21: governor2's real log when there is one, else the copy of its rule
                let tail = seen_files.gov2_tail.clone();
                cmp.by_flag = tail.as_deref().is_some_and(collectors::governor2_by_flag);
                gov2_log = tail.as_ref().and_then(|t| collectors::governor2_log_state(t));
                gov2 = collectors::Gov2Seen::read(now, tail.as_deref(), || gov2_running(&procs));
            }
            let bus_all = bus.all();
            // the disk and memory holds pause single jobs, so governor2 is asked at every sample while one may act
            // (on = a job pattern is set, also while no job runs: what a rule knows from then decides on the first job)
            let part_on = |on: bool| on && cfg.hold.enabled && !names.roots.is_empty();
            let (disk_on, mem_on, low_on) = (part_on(cfg.hold.disk), part_on(cfg.hold.memory), part_on(cfg.hold.low_priority));
            if disk_on || mem_on {
                let (tail, mut alive) = (collectors::governor2_log_tail(), None);
                let mut runs = || *alive.get_or_insert_with(|| gov2_running(&procs));
                gov2 = collectors::Gov2Seen::read(now, tail.as_deref(), &mut runs);
                g2 = collectors::Gov2Light::read(tail.or_else(collectors::governor2_log_any_age).as_deref(), &mut runs);
            }
            let ours: Vec<String> = games.iter().filter_map(|g| exe_of.get(g).cloned()).collect();
            // a session shorter than collectors::MIN_GAME_SESSION_SECS is never stored
            if let Some(row) = collectors::session_sample(&mut cmp, now, &per3d, &|p| exe_of.get(&p).cloned(), &games, &jobs, gov2_log.as_ref()) {
                store.push("sessions", &row);
            }
            // RecBox recording (its plugin's signal, fresh only) and the fan app's CPU temperature
            let recording: Option<u32> = crate::bus::fresh(&bus_all, "recording.active", 15.0)
                .and_then(|v| v.as_bool())
                .filter(|b| *b)
                .and_then(|_| crate::bus::fresh(&bus_all, "recording.pid", 15.0))
                .and_then(|v| v.as_u64())
                .map(|p| p as u32)
                // any local program can publish on the bus, so the pid must be the
                // running installed RecBox (its exe path, plugins::recbox::is_recbox)
                // before anything is held or raised
                .filter(|p| exe_of.get(p).is_some_and(|x| crate::plugins::recbox::NAMES.iter().any(|n| n.eq_ignore_ascii_case(x))))
                .filter(|p| live::exe_path(*p).is_some_and(|path| crate::plugins::recbox::is_recbox(&path)));
            // the fan app's temperatures (the Fans plugin sends none from files older than 2 minutes)
            let temp = |k: &str| crate::bus::fresh(&bus_all, k, 30.0).and_then(|v| v.as_f64());
            let (temp_cpu, temp_gpu) = (temp("temps.cpu"), temp("temps.gpu"));
            // the anti-cheat guard (safety::AcGuard), one predicate for
            // the target check and the actuator's write open. Services are read every 30 s
            // (query-status rights only). While one is installed a new process waits
            // AC_GRACE_SECS (a rule acts at first sight, before a game draws 3D); while one runs,
            // detected games and their children, known game names and game library exes are
            // refused.
            if now >= ac_checked + 30 {
                (ac_installed, ac_running) = live::kernel_ac();
                ac_checked = now;
            }
            let mut new_game = false;
            for g in &games {
                if let Some(e) = exe_of.get(g) {
                    new_game |= st.known_games.insert(collectors::exe_key(e));
                }
            }
            if new_game {
                save_json(&state_path, &st);
            }
            let ac = crate::engine::build_guard(&ac_installed, &ac_running, &st.known_games, collectors::descendants(&pairs, &games.iter().copied().collect()), &jobs, enf.open());
            enf.act.ac = ac.clone();
            // the deferred startup replay, now that the guard has detected games
            if let Some(out) = crate::engine::deferred_replay(&mut enf, &mut pending_replay, now) {
                crate::engine::report_stranded(&mut store, &out, now);
                // rules and holds made since the restart on these processes were
                // undone with the reopened rows (newest first); they apply again on this tick
                crate::engine::forget_applied(&mut applied, &out);
            }
            // rows an undo took along from above the row it was asked for (shadow::undo_rows):
            // rules, holds and kept arms apply again; restraint and the power plan decide again
            let coll = enf.take_collateral();
            crate::engine::forget_applied(&mut applied, &coll);
            for e in &coll {
                match e.feature.as_str() {
                    "restraint" => {
                        restr.restrained.remove(&e.pid);
                    }
                    "power" => power_high = None,
                    _ => {}
                }
            }
            laps.lap("games and governor2");
            let on_ac = live::on_ac();
            let sys = live::system_times();
            let total = match (sys, prev_sys) {
                (Some((i, t)), Some((pi, pt))) if t > pt => (100.0 * (1.0 - (i.saturating_sub(pi)) as f64 / (t - pt) as f64)).clamp(0.0, 100.0),
                _ => 0.0,
            };
            prev_sys = sys;
            last_total = total;
            let dwall = wall.saturating_sub(prev_wall).max(1) * 10_000;
            prev_wall = wall;
            let mut per = Vec::new();
            let mut seen = HashMap::new();
            for p in &procs {
                if p.pid <= 4 || hidden.contains(&p.pid) {
                    continue;
                }
                if let Some(u) = use_of.get(&p.pid) {
                    if let Some(prev) = prev_cpu.get(&p.pid) {
                        per.push((p.pid, collectors::cpu_percent(u.cpu_100ns.saturating_sub(*prev), dwall, ncpu)));
                    }
                    seen.insert(p.pid, u.cpu_100ns);
                }
            }
            prev_cpu = seen;
            if let Some(u) = live::self_usage() {
                if let Some(s) = meter.sample(wall, u.cpu_100ns, u.working_set, u.write_bytes) {
                    over_budget = s.over_budget;
                    store.push("meter", &s);
                    last_meter = serde_json::to_value(&s).unwrap_or_default();
                }
            }
            let ev_now = ev.clone();
            let mode = |f: Feature| mode_for(f, &cfg, &ev_now);
            if mode(Feature::Rules) == Mode::Live && st.rules_live_since == 0 {
                st.rules_live_since = now;
                save_json(&state_path, &st);
            }
            let mut top = per.clone();
            top.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            top.truncate(5);
            if !cfg.memory.enabled && now >= ram_at + 5 {
                ram_now = mem_counters.as_mut().and_then(|c| c.read());
                ram_at = now;
            }
            let late = feel.p95(10);
            let ram_pct = ram_now.filter(|m| m.total_mb > 0.0).map(|m| crate::memory::ram_pct(&m));
            let mut line = json!({"ts": now, "total": total, "ac": on_ac, "fg": exe_of.get(&fg),
                "games": games.iter().map(|g| exe_of.get(g)).collect::<Vec<_>>(),
                "ram": ram_pct, "ram_mb": ram_now.filter(|m| m.total_mb > 0.0).map(|m| m.used_mb.round()),
                "gpu": gpu_pct.round(), "late": late.map(f64::round), "disk_q": choke.det.last.disk.as_ref().map(|d| d.queue.round()), "wait_ms": choke.det.last.disk.as_ref().map(|d| d.wait_ms().round()),
                "pagein": choke.det.last.pageins.map(f64::round),
                "top": top.iter().map(|(p, c)| json!([exe_of.get(p), c])).collect::<Vec<_>>()});
            if let Some(c) = card_pct {
                (line["gpu_a"], line["gpu_b"]) = (json!(c[0].round()), json!(c[1].round()));
            }
            store.push("samples", &line);
            Step20::add(&mut steps, now, total, ram_pct, gpu_pct, card_pct);
            // never claude.exe or a Claude session tree (hold_targets)
            let hold_jobs = crate::engine::hold_targets_with(cfg.hold.claude_jobs, &jobs, &job_pairs, &exe_of);
            let own_jobs = &hold_jobs;
            let target = |pid: u32| -> Target {
                if pid == 0 {
                    return Target { pid: 0, exe: "system".into(), ..Default::default() };
                }
                let sess = live::session_of(pid);
                let exe = exe_of.get(&pid).cloned().unwrap_or_default();
                // QUERY rights only here, in shadow and live alike (names, then
                // anti-cheat install markers, then a game under a running kernel anti-cheat);
                // write rights are asked for only by the actuator at the moment of a live change
                let may_write = pid > 4 && crate::safety::may_open_for_write(&exe, &cfg.readonly);
                let created = live::created(pid);
                let check = if may_write { live::query_check(pid) } else { Ok(String::new()) };
                let refused = match &check {
                    Err(e) => Some(e.clone()),
                    Ok(path) => ac.refuse(pid, if path.is_empty() { &exe } else { path }, created, now),
                };
                Target {
                    pid,
                    same_user: my_sid.is_some() && live::user_sid(pid) == my_sid,
                    foreground_tree: fg_tree.contains(&pid),
                    service: sess.map(|s| live::told_session(&exe, s)) == Some(0),
                    own_job: own_jobs.contains(&pid),
                    writable: may_write && check.is_ok(),
                    refused,
                    created,
                    input: crate::safety::input_program(&exe) || may_write && live::ui_access(pid),
                    exe,
                }
            };
            applied.retain(|(p, _)| *p == 0 || exe_of.contains_key(p));
            // a rule removed or changed (the app's "Remove rule", an edit) or a goal switched off:
            // its open changes are undone at once; only their keys leave `applied`, so the rule's
            // other changes are not made twice
            if reloaded {
                let ids = crate::engine::rules_to_undo(enf.open(), &cfg, &goals, &topo);
                if !ids.is_empty() {
                    let keys: Vec<(u32, String)> = enf.open().iter().filter(|e| ids.contains(&e.id)).map(|e| (e.pid, format!("rule {:?}", e.action))).collect();
                    enf.undo_where(now, "your rule was removed or changed, or its goal switched off", |e| ids.contains(&e.id));
                    for k in keys {
                        applied.remove(&k);
                    }
                }
                if !goals.efficient_cores {
                    enf.undo_where(now, "Use cores efficiently switched off", |e| e.feature == "restraint" && matches!(e.action, Action::CpuSets(_)));
                }
            }
            // our jobs always run at the lowest CPU and disk priority, claude.exe at normal (hold.low_priority). An app on
            // the Never touch list, or with a priority in one of your rules, keeps its own, and so does RecBox while it
            // records, and what input goes through. Before every other part that sets a priority: those must find a
            // process's own values, not ours
            let records: HashSet<u32> = recording.into_iter().chain(enf.open().iter().filter(|e| e.feature == "recording").map(|e| e.pid)).collect();
            let keeps = |pid: u32, e: &str| records.contains(&pid) || crate::safety::input_program(e) || cfg.exclusions.iter().any(|x| name_matches(x, e)) || governor::acting_rule(&cfg, e).is_some_and(|r| r.priority.is_some() || r.io_priority.is_some());
            if low_on {
                enf.undo_where(now, "no longer one of your background jobs, or it keeps its own priority", |e| e.feature == jobs::LOW && (keeps(e.pid, &e.exe) || reloaded && !jobs.contains(&e.pid)));
                // every 5 minutes all of them are looked at again: one that raised itself is lowered again
                let all = now >= low_at + 300;
                if all {
                    low_at = now;
                }
                let have: HashSet<u32> = enf.open().iter().filter(|e| e.feature == jobs::LOW).map(|e| e.pid).collect();
                let v: Vec<jobs::LowProc> = low_tree(&procs, &born, &jobs, &low)
                    .into_iter()
                    .filter(|(p, c)| !denied.contains(&(p.pid, *c)) && !slowed(&enf, &choke, p.pid, *c))
                    .filter_map(|(p, c)| {
                        let (job, keeps) = (jobs.contains(&p.pid), keeps(p.pid, &p.exe));
                        let look = if job && !keeps { all || !have.contains(&p.pid) } else { !low.settled(p.pid, c) };
                        look.then(|| low_proc(p, &born, wall, &cfg.readonly)).flatten().map(|x| jobs::LowProc { job, keeps, ..x })
                    })
                    .collect();
                // a background calming of the same process goes first: it is the milder of the two
                for p in v.iter().map(|p| p.t.pid).filter(|p| restr.restrained.contains_key(p)).collect::<Vec<_>>() {
                    enf.undo_where(now, "your background jobs run at the lowest priority instead", |e| e.pid == p && e.feature == "restraint");
                    restr.restrained.remove(&p);
                }
                enf.act.ac.own.extend(v.iter().map(|p| p.t.pid));
                denied.extend(low.lower(&mut enf, &v, jobs::INHERIT_SECS, &cfg.readonly, now));
            } else if !low.is_empty() || enf.open().iter().any(|e| e.feature == jobs::LOW) {
                // switched off, now or while no engine ran
                take_young(&mut enf, &choke, &mut low, &names, &cfg.readonly, now);
                enf.part_switched_off(now, &[jobs::LOW], "low priority for your jobs switched off");
                put_back_late(&mut enf, &choke, &mut low, &names, &cfg.readonly, now, "low priority for your jobs switched off");
                low = Default::default();
            }
            // runs slowed by us without a row of its own yet: changed now, it would get the slowed values back as its own
            let unsettled = |choke: &pressure::Choke, p: &u32| born.get(p).is_some_and(|b| choke.unsettled(&(*p, *b), &live::priorities));
            // Phase 1: rules ("Prioritize my games and listed apps"; cpu sets only with "Use cores efficiently")
            for p in procs.iter().filter(|_| goals.prioritize) {
                let Some(rule) = governor::acting_rule(&cfg, &p.exe) else { continue };
                // too new to tell whether it is a game while a kernel anti-cheat is installed:
                // not marked applied, so the rule acts once the wait is over
                if !ac.installed.is_empty() && ac.young(p.pid, live::created(p.pid), now) && target(p.pid).refused.is_some() {
                    continue;
                }
                let (acts, notes) = governor::rule_actions(rule, &topo);
                // (not marked applied either: the rule acts at the next look, when the program has its row)
                let waits = acts.iter().any(|a| pressure::waits_for_its_row(a) && !applied.contains(&(p.pid, format!("rule {a:?}")))) && unsettled(&choke, &p.pid) && pressure::may(&target(p.pid));
                for a in acts.into_iter().filter(|a| !matches!(a, Action::PowerPlan(_)) && !(waits && pressure::waits_for_its_row(a)) && (goals.efficient_cores || !matches!(a, Action::CpuSets(_)))) {
                    if applied.insert((p.pid, format!("rule {a:?}"))) {
                        enf.act(mode(Feature::Rules), "rules", &target(p.pid), a, &format!("rule {}", rule.name), &cfg.readonly, now);
                    }
                }
                for n in notes {
                    if applied.insert((p.pid, n.clone())) {
                        store.push("events", &json!({"ts": now, "pid": p.pid, "exe": p.exe, "note": n}));
                    }
                }
            }
            let lows: HashSet<u32> = enf.open().iter().filter(|e| e.feature == jobs::LOW).map(|e| e.pid).chain(low.waiting()).collect();
            // slowed already, as a job or with its app (pressure::Choke): the parts below leave it alone
            let low_now: HashSet<u32> = lows.iter().copied().chain(enf.open().iter().filter(|e| e.feature == pressure::CALM).map(|e| e.pid)).collect();
            restr.restrained.retain(|p, _| !low_now.contains(p));
            laps.lap("rules");
            // restraint bundle (foreground tree, games, exclusions never)
            if cfg.restraint.enabled {
                let level = if cfg.restraint.level == "full" { Restraint::Calm } else { Restraint::Light };
                let cand: Vec<(u32, f64)> = per
                    .iter()
                    .copied()
                    .filter(|(pid, _)| {
                        let e = exe_of.get(pid).map(|s| s.as_str()).unwrap_or("");
                        calm_ok(*pid, &fg_tree, recording)
                            && !low_now.contains(pid)
                            && !choke.chat.contains(pid)
                            && !crate::safety::input_program(e)
                            && !games.contains(pid)
                            && !cfg.exclusions.iter().any(|x| name_matches(x, e))
                            && !governor::match_rule(&cfg.rules, e).map(|r| r.exclude_restraint).unwrap_or(false)
                    })
                    .collect();
                let (start, stop) = restr.update(&cfg.restraint, total, &cand, now);
                for pid in start {
                    let t = target(pid);
                    if t.input {
                        continue;
                    }
                    // (looked at again at the next sample)
                    if unsettled(&choke, &pid) {
                        restr.restrained.remove(&pid);
                        continue;
                    }
                    let row = enf.act(mode(Feature::Restraint), "restraint", &t, Action::Restrain(level), &format!("busy background process, system at {total:.0}%"), &cfg.readonly, now);
                    // "Use cores efficiently" on a CPU with two kinds of cores: a calmed background
                    // app also runs on the efficiency cores (undone with its calming); never an
                    // app one of your rules names
                    let ruled = governor::match_rule(&cfg.rules, exe_of.get(&pid).map(|s| s.as_str()).unwrap_or("")).is_some();
                    if row.kind == "live" && goals.efficient_cores && topo.hybrid() && !ruled {
                        if let Ok(ids) = topo.resolve("ECORE") {
                            enf.act(mode(Feature::Restraint), "restraint", &target(pid), Action::CpuSets(ids), "busy background app on the efficiency cores", &cfg.readonly, now);
                        }
                    }
                }
                for pid in stop {
                    enf.undo_where(now, "restraint condition passed", |e| e.pid == pid && e.feature == "restraint");
                }
            } else if !enf.calming_switched_off(now).is_empty() || !restr.restrained.is_empty() {
                // switched off while calmings are open: all undone at once
                restr.restrained.clear();
            }
            let fg_r: Vec<u32> = enf.open().iter().filter(|e| e.feature == "restraint" && (fg_tree.contains(&e.pid) || recording == Some(e.pid))).map(|e| e.pid).collect();
            for pid in fg_r {
                enf.undo_where(now, "came to the foreground", |e| e.pid == pid && e.feature == "restraint");
                restr.restrained.remove(&pid);
            }
            // power plans: per-app rule for the app in front, else load hysteresis; AC only
            if cfg.power.enabled && on_ac {
                // the rule that acts (a "Never touch" app sets no power plan either)
                let fg_plan = governor::acting_rule(&cfg, exe_of.get(&fg).map(|s| s.as_str()).unwrap_or("")).and_then(|r| r.power_plan.clone());
                let by_load = power.update(&cfg.power, total, now);
                let want = fg_plan.map(|p| p == "high_performance").or(by_load);
                if let Some(h) = want {
                    if power_high != Some(h) {
                        power_high = Some(h);
                        enf.undo_where(now, "power plan change", |e| e.feature == "power");
                        if h {
                            enf.act(mode(Feature::Power), "power", &target(0), Action::PowerPlan("high_performance".into()), &format!("load {total:.0}% or app rule"), &cfg.readonly, now);
                        }
                    }
                }
            } else if power_high == Some(true) {
                power_high = None;
                enf.undo_where(now, "on battery or power switching off", |e| e.feature == "power");
            }
            // an update that has waited long enough lets the jobs go (engine::Leaving): until it restarts nothing is paused anew
            let lets_go = leaving.lets_go();
            // the memory rule, the busy-disk hold (src/jobs.rs) and the limit on starts read every job process once
            let job_parent: HashMap<u32, u32> = job_pairs.iter().copied().collect();
            let mut job_procs: Vec<JobProc> = Vec::new();
            let mut pausable: HashSet<u32> = HashSet::new();
            if jobs.is_empty() {
                servers = Default::default();
                orphans = Default::default();
            } else {
                let paused: HashSet<u32> = enf.open().iter().filter(|e| e.action == Action::Suspend).map(|e| e.pid).collect();
                let cmd = |p: &u32| cmd_cache.get(p).and_then(|c| c.as_deref());
                let mut exempt = exempt_jobs(&jobs, &job_pairs, &exe_of, &names, &cfg.exclusions, &cmd);
                exempt.extend(&left_exempt);
                // (what no hold may pause for the sake of its parent stays no job without it)
                let never = never_jobs(own_jobs, &job_pairs, &exe_of, &cfg.exclusions);
                orphans.note(own_jobs.iter().filter(|p| !never.contains(p)).map(|p| (*p, exempt.contains(p))), &|p| born.get(&p).copied(), &|p| job_parent.get(&p).copied(), &live::console_of);
                for p in &jobs {
                    let (Some(u), Some(exe)) = (use_of.get(p), exe_of.get(p)) else { continue };
                    job_procs.push(JobProc { pid: *p, created: u.created, parent: *job_parent.get(p).unwrap_or(&0), exe: exe.clone(), age_secs: age_secs(u.created, wall), io_ops: u.io_ops, mem_mb: u.private as f64 / 1_048_576.0, may_pause: false });
                }
                // what serves a page is no job: only the game hold pauses it
                servers.update(mono, &job_procs, &|p| cmd(&p), live::listening().as_ref(), &|id| choices.never_pause.contains_key(id), &|id| limiter.learned.server(id));
                for (id, of) in servers.seen() {
                    if limiter.learned.serves(id, of, now) {
                        // written at this look: an engine that is killed forgets none
                        (limiter.changed, heavy_at) = (true, 0);
                    }
                }
                for j in &mut job_procs {
                    if own_jobs.contains(&j.pid) && !exempt.contains(&j.pid) && !servers.is(j.pid) {
                        pausable.insert(j.pid);
                    }
                    j.may_pause = pausable.contains(&j.pid) && !paused.contains(&j.pid) && !g2.may_hold(j.pid) && !denied.contains(&j.key());
                }
            }
            // the next engine goes on with what is known of them
            if now >= orphans_at + 10 {
                orphans_at = now;
                let t = orphans.to_json(&JobNames::of(&cfg.hold));
                if t != orphans_said {
                    writer.replace(orphans_file.clone(), t.clone());
                    orphans_said = t;
                }
            }
            let probed = crate::engine::probe_readings(root);
            let (mut disk_now, mut free_now) = (None::<jobs::DiskReading>, None::<f64>);
            // paused, and since then no job any more (its parent ended) or exempt by an edit: nothing would let it go later
            let strays = |enf: &mut Enforcer<WinActuator>, part: &str, held: &dyn Fn(u32) -> bool| {
                if enf.open().iter().any(|e| e.feature == part && !(held(e.pid) && pausable.contains(&e.pid))) {
                    enf.undo_where(now, "it is not one of the jobs that may be paused any more", |e| e.feature == part && !(held(e.pid) && pausable.contains(&e.pid)));
                }
            };
            // governor2 holds the jobs (or this one): Paceline's own pause of it ends, two guards never pause one process
            let mem_open = |enf: &Enforcer<WinActuator>| enf.open().iter().any(|e| e.feature == jobs::MEMORY);
            if mem_open(&enf) && (gov2.holds() || g2.releasing || !g2.light.is_empty()) {
                for e in enf.undo_where(now, "governor2 holds this job now: Paceline's pause steps aside", |e| e.feature == jobs::MEMORY && (gov2.holds() || g2.may_hold(e.pid))) {
                    mem_hold.forget(e.pid);
                }
            }
            if mem_on {
                free_now = probed.map(|p| p.1).or_else(live::free_ram_mb);
                for step in mem_hold.update(mono, free_now, &job_procs, !hold.holding && !gov2.holds() && !g2.releasing && !lets_go) {
                    match step {
                        MemStep::Pause(pid, why) => {
                            let row = enf.act(Mode::Live, jobs::MEMORY, &target(pid), Action::Suspend, &why, &cfg.readonly, now);
                            if row.kind != "live" {
                                mem_hold.forget(pid);
                                denied.insert((pid, row.created));
                            }
                        }
                        MemStep::Resume(pid) => {
                            enf.undo_where(now, "enough RAM is free again", |e| e.pid == pid && e.feature == jobs::MEMORY);
                        }
                        MemStep::Report(pid, what) => {
                            enf.report(jobs::MEMORY, &target(pid), &what, now);
                        }
                        MemStep::End(pid, why) => {
                            let row = enf.end(jobs::MEMORY, &target(pid), &why, &cfg.readonly, now);
                            if row.kind != "ended" {
                                denied.insert((pid, row.created));
                            }
                        }
                    }
                }
                strays(&mut enf, jobs::MEMORY, &|p| mem_hold.holds(p));
            } else {
                if mem_open(&enf) {
                    enf.part_switched_off(now, &[jobs::MEMORY], "the memory rule was switched off");
                }
                mem_hold = Default::default();
            }
            // governor2 hold: our jobs suspended while any game runs (one sample under 3% 3D never
            // releases); released after governor2's quiet window $Q (60 s; doubles, cap 600 s,
            // when a hold returns within 3 min of a release; halves after 15 min clean)
            let live_pids: HashSet<u32> = procs.iter().map(|p| p.pid).collect();
            // a RecBox recording holds our jobs while it records; its pid is
            // never kept as a game (Hold::update_with), and a game is kept by its identity (pid +
            // creation time), so a reused pid never keeps a hold
            for g in &games {
                hold_ident.entry(*g).or_insert_with(|| live::created(*g));
            }
            // one marked "Never a game" while it runs lets go too (after the quiet window), not only when it closes
            let same = |p: u32| live_pids.contains(&p) && !exe_of.get(&p).is_some_and(|e| overrides.not_game(e)) && hold_ident.get(&p).is_none_or(|c| *c == 0 || live::created(p) == *c);
            let now_games: Vec<String> = games.iter().filter_map(|g| exe_of.get(g).cloned()).collect();
            let rec_exe = recording.map(|p| exe_of.get(&p).cloned().unwrap_or_else(|| "RecBox.exe".into()));
            if !now_games.is_empty() {
                hold_cause = now_games.join(", ");
            } else if let Some(r) = &rec_exe {
                hold_cause = format!("{} ({r})", crate::engine::RECORDING);
            }
            // the owner's pause file holds like a game, for as long as it is there (governor2's flag)
            let by_file = crate::engine::pause_file_name(&cfg.hold.pause_file);
            if by_file.is_some() && now_games.is_empty() && rec_exe.is_none() {
                hold_cause = crate::engine::PAUSE_FILE.into();
            }
            hold.releasing = release.active();
            let step = hold.update_with(games.iter().copied(), recording.is_some() || by_file.is_some(), same, !own_jobs.is_empty(), now);
            hold_ident.retain(|p, _| hold.games.contains(p) || games.contains(p));
            let kept: Vec<String> = hold.games.iter().filter_map(|g| exe_of.get(g).cloned()).collect();
            let hold_why = match &by_file {
                Some(n) if now_games.is_empty() && rec_exe.is_none() => format!("your pause file is there ({n}): our jobs held (no timed release)"),
                _ => crate::engine::hold_reason(&now_games, rec_exe.as_deref(), &kept, &hold_cause),
            };
            // the disk hold ends before a game hold starts (one pause per process), and while governor2 runs
            let disk_open = enf.open().iter().any(|e| e.feature == jobs::DISK);
            if disk_open && (!disk_on || hold.holding || g2.running) {
                let why = if !disk_on { "the busy-disk hold was switched off" } else if g2.running { "governor2 runs: it looks after the disk" } else { "the game hold takes over" };
                enf.undo_where(now, why, |e| e.feature == jobs::DISK);
                disk_hold.let_go();
            }
            // so do the waits at a start: the game hold pauses those jobs itself, in this same sample
            if (hold.holding || gov2.holds()) && enf.open().iter().any(|e| e.feature == startlimit::START) {
                limiter.stand_down(mono);
                enf.undo_where(now, "the game hold takes over", |e| e.feature == startlimit::START);
            }
            // paused for memory already: the game hold takes such a job when that pause ends
            let mem_paused: HashSet<u32> = enf.open().iter().filter(|e| e.feature == jobs::MEMORY || e.feature == pressure::PAUSE).map(|e| e.pid).collect();
            // about to suspend a job, governor2's state is read at this moment (not
            // up to 5 s old), so Paceline never holds what governor2 already holds at a game start
            let about_to_suspend = hold.holding && own_jobs.iter().any(|p| !applied.contains(&(*p, "hold".to_string())));
            // what its light hold or its staged release may still pause: read every sample above when another part needs it
            if hold.holding && !(disk_on || mem_on) {
                g2 = collectors::Gov2Light::read(collectors::governor2_log_any_age().as_deref(), || gov2_running(&procs));
            }
            // its light hold took one that is held here already: this pause ends (the job is taken again when that one does)
            if !g2.light.is_empty() && enf.open().iter().any(|e| e.feature == "hold" && g2.light.contains(&e.pid)) {
                enf.undo_where(now, "governor2 holds this job now: Paceline's pause steps aside", |e| e.feature == "hold" && g2.light.contains(&e.pid));
                applied.retain(|k| k.1 != "hold" || !g2.light.contains(&k.0));
            }
            // an app on the Never touch list, with everything it starts, is paused by no hold, this one included
            let never: HashSet<u32> = if hold.holding { never_jobs(own_jobs, &job_pairs, &exe_of, &cfg.exclusions) } else { HashSet::new() };
            if enf.open().iter().any(|e| e.feature == "hold" && never.contains(&e.pid)) {
                enf.undo_where(now, "it is on your Never touch list", |e| e.feature == "hold" && never.contains(&e.pid));
                applied.retain(|k| k.1 != "hold" || !never.contains(&k.0));
            }
            // a server marked "never pause this", with what belongs to it
            let kept = servers.kept();
            if enf.open().iter().any(|e| e.feature == "hold" && kept.contains(&e.pid)) {
                enf.undo_where(now, "you marked this server never pause", |e| e.feature == "hold" && kept.contains(&e.pid));
                applied.retain(|k| k.1 != "hold" || !kept.contains(&k.0));
            }
            // a held script goes on when it is on the Never touch list or in `hold.skip` now, or when something it started was let go
            let scripts: HashSet<u32> = enf.open().iter().filter(|e| hold.holding && crate::engine::is_hold_suspend(e) && !own_jobs.contains(&e.pid)).map(|e| e.pid).collect();
            if !scripts.is_empty() {
                let skipped = |p: &u32| cmd_cache.get(p).and_then(|c| c.as_deref()).is_some_and(|c| governor::skipped(c, &names.skip));
                let named = scripts.iter().copied().filter(|p| skipped(p) || exe_of.get(p).is_some_and(|e| cfg.exclusions.iter().any(|x| name_matches(x, e))));
                let free = named.chain(never.iter().copied()).chain(kept.iter().copied()).collect();
                let go = governor::launchers_to_free(&job_pairs, &scripts, &free, &|p| exe_of.get(&p).cloned());
                if !go.is_empty() {
                    enf.undo_where(now, "it, or something it started, is not to be paused any more", |e| e.feature == "hold" && go.contains(&e.pid));
                    applied.retain(|k| k.1 != "hold" || !go.contains(&k.0));
                }
            }
            // the scripts that start these jobs and nothing else are held with them. One that serves a page is the owner's own
            let starters: HashSet<u32> = if hold.holding {
                let held = own_jobs.iter().copied().filter(|p| !never.contains(p) && !kept.contains(p)).collect();
                let ports = std::cell::OnceCell::new();
                let who = |p: u32| (p, born.get(&p).copied().unwrap_or(0));
                let find = |not: &HashSet<(u32, u64)>| governor::launchers(&job_pairs, &held, &names.skip, &|p| exe_of.get(&p).cloned(), &|p| cmd_cache.get(&p).cloned().flatten(), &|p| {
                    // (a program for windows is somebody's app, whatever it runs)
                    !not.contains(&who(p)) && live::is_console(p) && !fg_tree.contains(&p) && !hidden.contains(&p) && !games.contains(&p) && my_sid.is_some() && live::user_sid(p) == my_sid
                        && !exe_of.get(&p).is_some_and(|e| cfg.exclusions.iter().any(|x| name_matches(x, e)))
                        && ports.get_or_init(live::listening).as_ref().is_some_and(|m| !m.contains_key(&p))
                        // (one that is too new to be opened beside an anti-cheat is taken at a later look)
                        && target(p).refused.is_none()
                });
                // nor one that serves a pipe: whoever is not held yet is asked first, at the next look when there is no time left
                let found = find(&pipe_servers);
                let new: Vec<u32> = found.iter().copied().filter(|p| !applied.contains(&(*p, "hold".to_string()))).collect();
                if new.is_empty() {
                    found
                } else if pipe_wait.as_millis() < 100 {
                    find(&pipe_servers.iter().copied().chain(new.into_iter().map(who)).collect())
                } else {
                    let pipes = live::pipes_of(&new, pipe_wait);
                    pipe_servers.extend(new.into_iter().filter(|p| governor::serves_a_pipe(pipes.get(p).map(Vec::as_slice))).map(who));
                    find(&pipe_servers)
                }
            } else {
                pipe_servers.clear();
                HashSet::new()
            };
            let about_to_suspend = about_to_suspend || starters.iter().any(|p| !applied.contains(&(*p, "hold".to_string())));
            if step == Some(true) {
                unload.begin();
            }
            gov2.fresh_before_hold(now, about_to_suspend, || collectors::Gov2Seen::read(now, collectors::governor2_log_tail().as_deref(), || gov2_running(&procs)));
            match step {
                // never every job in one tick (governor2's 12-05 freeze); a staged
                // release, below, once governor2 is retired as on every machine without it
                Some(false) => {
                    let held: Vec<(u32, String)> = enf.open().iter().filter(|e| e.feature == "hold").map(|e| (e.pid, e.exe.clone())).collect();
                    release.start_with(&held, servers.pids(), now);
                    let _ = live::disk0_idle(&mut disk0); // idle is measured from here on
                    let queued: HashSet<u32> = release.queue.iter().copied().collect();
                    applied.retain(|k| k.1 != "hold" || queued.contains(&k.0));
                }
                // governor2 holds now: Paceline steps aside (its hold rows undone; governor2's own
                // suspend keeps the jobs held), and takes over the moment governor2 lets go
                _ if hold.holding && (g2.releasing || !collectors::paceline_holds(true, gov2.alive, gov2.holding)) => {
                    if !enf.undo_where(now, "governor2 holds our jobs now: Paceline's hold steps aside", |e| e.feature == "hold").is_empty() {
                        applied.retain(|k| k.1 != "hold");
                    }
                }
                _ if hold.holding => {
                    // one that governor2's light hold pauses is taken when that pause ends
                    for pid in own_jobs.union(&starters).filter(|p| !mem_paused.contains(p) && !g2.may_hold(**p) && !never.contains(p) && !kept.contains(p)) {
                        if applied.insert((*pid, "hold".into())) {
                            let t = target(*pid);
                            enf.act(mode(Feature::Hold), "hold", &Target { own_job: t.own_job || starters.contains(pid), ..t }, Action::Suspend, &hold_why, &cfg.readonly, now);
                        }
                    }
                }
                _ => {}
            }
            if release.active() {
                if hold.holding || !cfg.hold.enabled {
                    // a game is back (what is still queued stays held; what went is held again
                    // above), or the hold was switched off (released at once, below)
                    release.cancel();
                } else if now >= release.next_at {
                    let idle = live::disk0_idle(&mut disk0);
                    let go = release.tick(now, idle, |p| live_pids.contains(&p));
                    let after = if hold_cause.is_empty() { "the hold an engine restart found".to_string() } else { format!("quiet window passed after {hold_cause}") };
                    let why = format!("{after}: staged release, disk0 idle {}", idle.map(|d| format!("{d:.0}%")).unwrap_or_else(|| "unknown".into()));
                    for pid in &go {
                        enf.undo_where(now, &why, |e| e.pid == *pid && e.feature == "hold");
                        applied.remove(&(*pid, "hold".to_string()));
                    }
                    if !release.active() {
                        // the last batch went: rows of jobs that exited meanwhile are closed too
                        enf.undo_where(now, &why, |e| e.feature == "hold");
                        applied.retain(|k| k.1 != "hold");
                        hold.released(now);
                    }
                }
            }
            // the busy-disk hold: only while no game hold holds or lets go, and governor2 does not run
            if disk_on {
                disk_now = probed.map(|p| p.0).or_else(|| gauge.get_or_insert_with(live::DiskGauge::new).read());
                if !hold.holding && !release.active() && !g2.running && !lets_go {
                    let (pause, go) = disk_hold.update(mono, disk_now, &job_procs);
                    for pid in go {
                        enf.undo_where(now, "the disk had time to catch up: the job runs again", |e| e.pid == pid && e.feature == jobs::DISK);
                    }
                    let why = disk_now.map(|d| d.words()).unwrap_or_default();
                    for pid in pause.into_iter().filter(|p| !enf.open().iter().any(|e| e.pid == *p && e.action == Action::Suspend)).collect::<Vec<_>>() {
                        let row = enf.act(Mode::Live, jobs::DISK, &target(pid), Action::Suspend, &why, &cfg.readonly, now);
                        if row.kind != "live" {
                            denied.insert((pid, row.created));
                        }
                    }
                    strays(&mut enf, jobs::DISK, &|p| disk_hold.holds(p));
                }
            } else {
                (gauge, disk_hold) = (None, Default::default());
            }
            // the hold switched off (hand edit or config reload) while jobs are held: released at
            // once, not when the game ends (the one switch-off rule, Enforcer::part_switched_off)
            if !cfg.hold.enabled && !enf.part_switched_off(now, &["hold"], "game hold switched off: jobs released").is_empty() {
                applied.retain(|k| k.1 != "hold");
            }
            // what this hold has paused leaves RAM, once each, on a thread of its own (src/unload.rs). A pause made in this
            // sample is seen asleep in the next one
            {
                let on = cfg.hold.enabled && cfg.hold.free_memory && hold.holding && (!hold.games.is_empty() || recording.is_some() || by_file.is_some());
                let open: Vec<&Entry> = enf.open().iter().filter(|e| crate::engine::is_hold_suspend(e)).collect();
                let seen_now: HashMap<u32, &live::Snap> = if on { snap.iter().map(|s| (s.pid, s)).collect() } else { HashMap::new() };
                let may = |e: &Entry| !games.contains(&e.pid) && recording != Some(e.pid) && !fg_tree.contains(&e.pid) && crate::safety::may_open_for_write(&e.exe, &cfg.readonly);
                let list = open.iter().filter(|e| on && may(e)).filter_map(|e| {
                    let s = seen_now.get(&e.pid).filter(|s| s.created == e.created && s.asleep)?;
                    Some(crate::unload::Paused { row: e.id, pid: e.pid, created: e.created, exe: e.exe.clone(), mb: s.working_set as f64 / 1_048_576.0 })
                }).collect();
                unload.set(on, &open.iter().map(|e| e.id).collect(), list, &ac);
                if let Some(w) = unload.report() {
                    enf.freed(&w, now);
                }
            }
            // a new heavy job waits at its start while RAM is short (src/startlimit.rs)
            let test_minutes = choices.test_minutes(now);
            let limit_on = part_on(choices.limits(now));
            // asked while there can be jobs, not only while some run: the end of the last one counts too, and `near` ends with it
            if !cfg.hold.roots().is_empty() || !limiter.idle() {
                let off = if !limit_on {
                    Some("the wait for RAM was switched off")
                } else if startlimit::Test::off_now(test_minutes, now) {
                    Some("a part of the on/off test without the wait began")
                } else if hold.holding || release.active() || gov2.holds() || g2.releasing {
                    Some("the game hold has the jobs now")
                } else if lets_go {
                    Some("Paceline restarts soon")
                } else {
                    None
                };
                let used: HashMap<u32, &pressure::P> = rated.iter().filter(|p| jobs.contains(&p.pid)).map(|p| (p.pid, p)).collect();
                let paused: HashSet<u32> = enf.open().iter().filter(|e| e.action == Action::Suspend).map(|e| e.pid).collect();
                let v: Vec<startlimit::Job> = job_procs
                    .iter()
                    .filter_map(|p| {
                        let u = used.get(&p.pid)?;
                        // asked once, when it is new
                        let new = !limiter.knows(p.key());
                        let may_wait = new && pausable.contains(&p.pid) && !g2.may_hold(p.pid) && !denied.contains(&p.key()) && !startlimit::by_hand(p.pid, &job_parent, &exe_of);
                        Some(startlimit::Job { pid: p.pid, created: p.created, parent: p.parent, exe: p.exe.clone(), cmd: if new { cmd_cache.get(&p.pid).cloned().flatten() } else { None }, age_secs: p.age_secs, ram_mb: u.mem_mb, cpu: u.cpu, may_wait, paused: paused.contains(&p.pid), apart: servers.is(p.pid) || crate::engine::is_claude(&p.exe) })
                    })
                    .collect();
                let free = probed.map(|p| p.1).or_else(live::free_ram_mb);
                for s in limiter.update(mono, now, free, choke.det.last.total_mb, &v, off, choices.start_wait_secs * 1000) {
                    match s {
                        startlimit::Step::Wait(pid, why) => {
                            let row = enf.act(Mode::Live, startlimit::START, &target(pid), Action::Suspend, &why, &cfg.readonly, now);
                            if row.kind != "live" {
                                limiter.forget(pid, mono);
                                denied.insert((pid, row.created));
                            }
                        }
                        startlimit::Step::Go(pid, why) => {
                            enf.undo_where(now, &why, |e| e.pid == pid && e.feature == startlimit::START);
                        }
                    }
                }
                // it became a server, was named exempt or left the job tree meanwhile: it runs
                let gone: HashSet<u32> = enf.open().iter().filter(|e| e.feature == startlimit::START && !(limiter.holds(e.pid) && pausable.contains(&e.pid))).map(|e| e.pid).collect();
                if !gone.is_empty() {
                    enf.undo_where(now, "it is not one of the jobs that wait any more", |e| e.feature == startlimit::START && gone.contains(&e.pid));
                    gone.iter().for_each(|p| limiter.forget(*p, mono));
                }
            }
            if limiter.changed && now >= heavy_at + 300 {
                (limiter.changed, heavy_at) = (false, now);
                writer.replace(startlimit::Learned::file(&data), serde_json::to_string(&limiter.learned).unwrap_or_default());
            }
            {
                let minutes = if limit_on { test_minutes } else { 0 };
                let look = startlimit::Look { ram_short: choke.det.is(pressure::Kind::Memory), pageins: choke.det.last.pageins.unwrap_or(0.0), late_ms: late, game: !games.is_empty() };
                if let Some(b) = limit_test.tick(minutes, now, mono, look, limiter.counts) {
                    store.push("limits", &b);
                }
            }
            // the PC chokes, or a game runs (src/pressure.rs): background apps are slowed, then our own jobs wait
            {
                laps.lap("holds");
                let waiting = enf.open().iter().any(|e| e.feature == pressure::PAUSE);
                let due = choke.pause_due(&cfg.pressure, mono);
                if (waiting || due) && !(disk_on || mem_on) {
                    // governor2 is asked at the moment a job may be paused, never from a read some seconds old
                    let (tail, mut alive) = (collectors::governor2_log_tail(), None);
                    let mut runs = || *alive.get_or_insert_with(|| gov2_running(&procs));
                    gov2 = collectors::Gov2Seen::read(now, tail.as_deref(), &mut runs);
                    g2 = collectors::Gov2Light::read(tail.or_else(collectors::governor2_log_any_age).as_deref(), &mut runs);
                }
                let may_wait: HashSet<u32> = if (waiting || due) && cfg.hold.enabled && !names.roots.is_empty() && !hold.holding && !release.active() {
                    let cmd = |p: &u32| cmd_cache.get(p).and_then(|c| c.as_deref());
                    let exempt = exempt_jobs(&jobs, &job_pairs, &exe_of, &names, &cfg.exclusions, &cmd);
                    own_jobs.iter().copied().filter(|p| !exempt.contains(p) && !left_exempt.contains(p) && !servers.is(*p) && !g2.may_hold(*p)).collect()
                } else {
                    HashSet::new()
                };
                // a game that is known, in front and still loading draws nothing yet: covered from its first second
                let mut playing = games.clone();
                let known = |e: &str| !overrides.not_game(e) && (overrides.verdict(e) == Some(true) || crate::engine::known_game(&st.games_seen, e));
                playing.extend(Some(fg).filter(|p| !games.contains(p) && exe_of.get(p).is_some_and(|e| known(e))));
                let ruled = |e: &str| cfg.exclusions.iter().any(|x| name_matches(x, e)) || governor::match_rule(&cfg.rules, e).is_some_and(|r| r.exclude_restraint || r.priority.is_some() || r.io_priority.is_some() || r.cpu_set.is_some());
                let probed = crate::engine::probe_choke(root).map(|p| p.1);
                let only = probed.as_ref().map(|v| v["only"].as_str().unwrap_or("-").to_string());
                if let Some(v) = &probed {
                    playing = procs.iter().filter(|p| v["game"].as_str().is_some_and(|g| g.eq_ignore_ascii_case(&p.exe))).map(|p| p.pid).collect();
                }
                let mut turns = feel.fresh();
                if let Some(l) = probed.as_ref().and_then(|v| v["late"].as_f64()) {
                    turns = vec![l; 10];
                }
                let late = probed.as_ref().map_or(late, |v| v["late"].as_f64());
                let front = pressure::front_tree(fg, &rated, &fg_tree);
                let cores = if pressure::steers(&cfg.pressure, goals.efficient_cores, &topo) { pressure::background_cores(&topo, cfg.pressure.reserve_cores) } else { None };
                unproven = unproven && updater::load_state(root).pending.is_some();
                // before a restart: what it paused goes on a few at a time, and it pauses nothing new
                let no_pause = lets_go.then(|| pressure::PressureCfg { pause: false, ..cfg.pressure.clone() });
                let ctx = pressure::Ctx {
                    h: pressure::Hands {
                        now,
                        procs: &rated,
                        target: &|p| Target { foreground_tree: front.contains(&p), ..target(p) },
                        prio: &live::priorities,
                        readonly: &cfg.readonly,
                        steer: cores.as_deref(),
                    },
                    ms: mono,
                    cfg: no_pause.as_ref().unwrap_or(&cfg.pressure),
                    calm_on: mode(Feature::Restraint) == Mode::Live && !unproven,
                    front: fg,
                    games: &playing,
                    sound: &bus.sound(),
                    skip: &|p| only.as_ref().is_some_and(|o| !p.exe.starts_with(o.as_str())) || recording == Some(p.pid) || lows.contains(&p.pid) || ruled(&p.exe) || cfg.readonly.iter().any(|x| name_matches(x, &p.exe)),
                    jobs: &may_wait,
                    gov2: gov2.holds() || g2.releasing,
                    late_ms: late,
                    turns: &turns,
                };
                choke.tick(&mut enf, &ctx);
                // written down at once, the one that still runs too
                for (kind, line) in choke.notes(now) {
                    writer.append(store.one(kind, now, &line));
                }
                for e in choke.ended.drain(..) {
                    chokes.retain(|x| x.key() != e.key());
                    chokes.push(e);
                }
                chokes.retain(|e| e.end + 2 * 86_400 >= now);
                for s in stuck.look(&crate::stuck::Look { now, ms: mono, front: front_now, exe: exe_of.get(&fg).map_or("", String::as_str), created: born.get(&fg).copied().unwrap_or(0), alive: &|p, c| born.get(&p) == Some(&c), full: &choke.det.active() }) {
                    writer.append(store.one("events", now, &s.line()));
                }
                let game = playing.first().and_then(|g| exe_of.get(g)).map(String::as_str);
                if let Some(n) = low_ram.tick(cfg.pressure.low_ram_note, game, choke.det.last.free_mb, choke.det.last.total_mb, now, || pressure::memory_holders(&rated, 3)) {
                    store.push("events", &json!({"ts": now, "event": "little free RAM at a game's start", "note": n}));
                    notice = n;
                }
                laps.lap("calming");
            }
            // the pauses of your jobs, for the tools that read them from a file
            {
                let on = cfg.hold.enabled && !names.roots.is_empty() && !cfg.hold.log_file.is_empty();
                let why = crate::holdlog::Why { by_file: by_file.is_some() && now_games.is_empty(), game: now_games.first().or(rec_exe.as_ref()).map_or("", String::as_str) };
                let file = on.then(|| std::path::Path::new(&cfg.hold.log_file));
                // governor2 beside us matters only when both would write into one file
                let shared = file.is_some_and(collectors::is_gov2_log);
                hold_log.tick(now, file, shared && (g2.running || gov2.alive), || shared && gov2_running(&procs), enf.open(), why);
                if hold_log.error != hold_log_err {
                    hold_log_err = hold_log.error.clone();
                    store.push("events", &json!({"ts": now, "event": if hold_log_err.is_some() { "the log of your jobs' pauses cannot be written" } else { "the log of your jobs' pauses is written again" }, "note": hold_log_err}));
                }
            }
            // while RecBox records it goes first (above normal); undone when the recording stops
            match recording {
                Some(pid) if cfg.hold.enabled => {
                    // a RecBox younger than the anti-cheat wait is not opened for write yet; not marked
                    // applied, so it goes first once the wait is over (as rules do)
                    let young = !ac.installed.is_empty() && ac.young(pid, live::created(pid), now);
                    if !young && !unsettled(&choke, &pid) && applied.insert((pid, "recording".into())) {
                        enf.act(mode(Feature::Hold), "recording", &target(pid), Action::Priority(Priority::AboveNormal), "RecBox is recording: it goes first", &cfg.readonly, now);
                    }
                }
                _ => {
                    if enf.open().iter().any(|e| e.feature == "recording") {
                        enf.undo_where(now, "recording stopped", |e| e.feature == "recording");
                    }
                    applied.retain(|k| k.1 != "recording");
                }
            }
            // rows of processes that exited are closed (their journal files can rotate)
            if now >= exited_at + 60 {
                exited_at = now;
                // each pid is asked on its own (live::liveness): an empty or failed process list
                // closes nothing
                let closed = enf.close_exited(now, live::liveness);
                enf.act.forget_exited();
                denied.retain(|(p, c)| born.get(p) == Some(c));
                low.forget_exited(|(p, c)| born.get(&p) == Some(&c));
                crate::engine::forget_applied(&mut applied, &closed);
            }
            // view buttons
            let (felt, learn_req) = {
                let mut v = view.lock().unwrap();
                (std::mem::take(&mut v.felt_worse), v.learning_request.take())
            };
            if let Some(on) = learn_req {
                st.learning_off = !on;
                ev.learning_off = st.learning_off;
                save_json(&state_path, &st);
            }
            // learning acts only while `learner.enabled` and not switched off from the app (mode_for)
            let learner_on = cfg.learner.enabled && !st.learning_off;
            if felt || !learner_on {
                if let Some(a) = trial.take() {
                    enf.undo_where(now, "felt worse or learning off: trial stopped", |e| e.feature == "learner");
                    if felt {
                        learner.felt_worse(&a.t.key, &a.t.arm, now);
                    }
                } else if felt {
                    enf.undo_last_pid(fg, now, "felt worse");
                    let ctx = format!("{}|{hw}", if on_ac { "ac" } else { "battery" });
                    for (dim, _) in learner::ARMS {
                        let k = learner::key(exe_of.get(&fg).map(|s| s.as_str()).unwrap_or(""), &ctx, dim);
                        if let Some(arm) = learner.kept(&k).map(String::from) {
                            learner.felt_worse(&k, &arm, now);
                            enf.undo_where(now, "felt worse: kept arm dropped", |e| e.pid == fg && e.feature == "learner-kept");
                        }
                    }
                }
            }
            // learning switched off: its kept arms are undone too (the one switch-off rule)
            if !learner_on {
                enf.part_switched_off(now, &["learner", "learner-kept"], "learning off: learned settings undone");
            }
            // Phase 2: learner on the game in front (needs PresentMon frames)
            let mut purge_paused = false;
            if let Some(g) = game_fg {
                let exe = exe_of.get(&g).cloned().unwrap_or_default();
                let ctx = format!("{}|{hw}", if on_ac { "ac" } else { "battery" });
                if frames.as_ref().map(|f| f.pid) != Some(g) {
                    close_frames(&mut frames, &mut store, ncpu);
                    // another game in front: earlier frame times are not comparable, so a config
                    // probation ends with no verdict
                    p99_hist.clear();
                    if probation.take().is_some() {
                        store.push("events", &json!({"ts": now, "event": "config probation ended: game changed, no verdict"}));
                    }
                    frames = match FrameSource::start(root, &cfg, g, &exe) {
                        Ok(f) => Some(f),
                        Err(e) => {
                            if applied.insert((g, "presentmon".into())) {
                                store.push("events", &json!({"ts": now, "event": "no frame data", "error": e}));
                            }
                            None
                        }
                    };
                    sub_frames.clear();
                    sub_start = now;
                }
                if let Some(f) = &frames {
                    sub_frames.extend(f.drain());
                }
                let arm_actions = |dim: &str, arm: &str| -> Vec<(u32, Action)> {
                    match dim {
                        "cpu_set" => topo.resolve(arm).map(|ids| vec![(g, Action::CpuSets(ids))]).unwrap_or_default(),
                        "power_plan" if arm == "high_performance" => vec![(0, Action::PowerPlan(arm.into()))],
                        "restraint" if arm != "none" => {
                            let lv = if arm == "full" { Restraint::Calm } else { Restraint::Light };
                            per.iter().filter(|(p, c)| *c >= cfg.restraint.proc_cpu_pct && !low_now.contains(p) && !choke.chat.contains(p) && calm_ok(*p, &fg_tree, recording) && !target(*p).input && !unsettled(&choke, p)).map(|(p, _)| (*p, Action::Restrain(lv))).collect()
                        }
                        _ => vec![],
                    }
                };
                let s = sessions.entry(g).or_insert(Session { started: now, trials: 0 });
                // mild: no new trial while the CPU runs hot (90 C and up, from the Fans plugin)
                if trial.is_none() && frames.is_some() && !st.learning_off && s.may_trial(&cfg.learner, now) && temp_cpu.map(|c| c < 90.0).unwrap_or(true) {
                    let dims: Vec<&str> = learner::ARMS.iter().map(|a| a.0).filter(|d| arms_for(d, topo.hybrid(), topo.smt(), on_ac).len() > 1).filter(|d| *d != "standby_purge" || (mem_helper && cfg.memory.enabled)).collect();
                    if !dims.is_empty() {
                        let dim = dims[(now as usize / 60) % dims.len()];
                        let arms = arms_for(dim, topo.hybrid(), topo.smt(), on_ac);
                        let k = learner::key(&exe, &ctx, dim);
                        if let Some(path) = live::exe_path(g) {
                            let fp = std::fs::metadata(&path).map(|m| format!("{}:{:?}", m.len(), m.modified().ok())).unwrap_or_default();
                            learner.reexplore(&k, &fp);
                        }
                        let ctx_short = if on_ac { "ac" } else { "battery" };
                        let prior = priors.as_ref().map(|p| pack::priors_for(p, "paceline", &exe, &hw, ctx_short, dim));
                        let arm = learner.choose(&k, &arms, now, prior.as_ref());
                        s.trials += 1;
                        if arm != arms[0] {
                            if mode(Feature::Learner) == Mode::Live {
                                trial = Some(Active { pid: g, dim: dim.to_string(), t: Trial::new(&k, &arm, cfg.learner.sub_windows as usize) });
                            } else {
                                for (pid, a) in arm_actions(dim, &arm) {
                                    enf.act(Mode::Shadow, "learner", &target(pid), a, &format!("trial {dim}={arm} for {exe}"), &cfg.readonly, now);
                                }
                            }
                        }
                    }
                }
                // the Memory plugin waits while the learner tries it off, or keeps it off for this game
                purge_paused = trial.as_ref().is_some_and(|t| t.dim == "standby_purge") || learner.kept(&learner::key(&exe, &ctx, "standby_purge")) == Some("off");
                if trial.is_none() && mode(Feature::Learner) == Mode::Live {
                    for (dim, _) in learner::ARMS {
                        let k = learner::key(&exe, &ctx, dim);
                        // a kept arm from older state outside today's mild set (restraint "full") is not applied
                        if let Some(arm) = learner.kept(&k).map(String::from).filter(|a| arms_for(dim, topo.hybrid(), topo.smt(), on_ac).contains(&a.as_str())) {
                            if applied.insert((g, format!("kept {dim}"))) {
                                for (pid, a) in arm_actions(dim, &arm) {
                                    enf.act(Mode::Live, "learner-kept", &target(pid), a, &format!("kept arm {dim}={arm} for {exe}"), &cfg.readonly, now);
                                }
                            }
                        }
                    }
                }
                if now >= sub_start + cfg.learner.sub_window_secs {
                    if let Some(p99) = percentile(&sub_frames, 99.0) {
                        p99_hist.push_back((now, p99));
                        while p99_hist.len() > 720 {
                            p99_hist.pop_front();
                        }
                        let mut done = None;
                        if let Some(a) = trial.as_mut() {
                            match a.t.push(&cfg.learner, p99) {
                                Step::ApplyArm => {
                                    for (pid, x) in arm_actions(&a.dim, &a.t.arm) {
                                        enf.act(Mode::Live, "learner", &target(pid), x, &format!("trial {}={} for {exe}", a.dim, a.t.arm), &cfg.readonly, now);
                                    }
                                }
                                Step::RevertArm => {
                                    enf.undo_where(now, "trial arm window over", |e| e.feature == "learner");
                                }
                                Step::Done(v) => done = Some(v),
                                Step::Continue => {}
                            }
                        }
                        if let Some((v, a)) = done.and_then(|v| trial.take().map(|a| (v, a))) {
                            enf.undo_where(now, &format!("trial done: {v:?}"), |e| e.feature == "learner");
                            learner.record(&a.t.key, &a.t.arm, v, now);
                            let base = median(&a.t.pre.iter().chain(a.t.post.iter()).copied().collect::<Vec<_>>()).unwrap_or(0.0);
                            let rec = StatsRecord {
                                format: pack::STATS_FORMAT.into(),
                                producer: "paceline".into(),
                                install_id: st.install_id.clone(),
                                day: day_string(now),
                                hw_class: hw.clone(),
                                app: exe.to_ascii_lowercase(),
                                context: if on_ac { "ac".into() } else { "battery".into() },
                                arm: format!("{}={}", a.dim, a.t.arm),
                                trials: 1,
                                median_reward_delta: reward_delta(base, median(&a.t.arm_p99).unwrap_or(base)),
                                app_major: 0,
                            };
                            store.push("stats-outbox", &pack::sanitize(rec));
                            save_json(&learner_path, &learner.state);
                        }
                        // config probation: an applied config that regresses p99 is reverted
                        if let Some((t0, base)) = probation {
                            let after: Vec<f64> = p99_hist.iter().filter(|x| x.0 > t0).map(|x| x.1).collect();
                            if after.len() >= cfg.learner.sub_windows as usize {
                                let mut again = false;
                                if judge(&cfg.learner, base, &after) == Verdict::Regression {
                                    let r = cfgs.rollback();
                                    // a config file in use by another program (or another writer): the change stays on
                                    // probation and the rollback is tried again at the next judgment
                                    again = matches!(&r, Err(e) if e.starts_with(crate::config::BUSY));
                                    store.push("events", &json!({"ts": now, "event": if again { "config change regressed p99: rollback waits, a config file is in use" } else { "config change regressed p99: rolled back" }, "result": format!("{r:?}")}));
                                }
                                if !again {
                                    probation = None;
                                }
                            }
                        }
                    }
                    sub_frames.clear();
                    sub_start = now;
                }
            } else {
                if let Some(a) = trial.take() {
                    enf.undo_where(now, "game left the front: trial discarded", |e| e.feature == "learner");
                    learner.record(&a.t.key, &a.t.arm, Verdict::Discarded, now);
                }
                close_frames(&mut frames, &mut store, ncpu);
                enf.undo_where(now, "game left the front", |e| e.feature == "learner-kept");
                applied.retain(|k| !k.1.starts_with("kept "));
            }
            sessions.retain(|p, _| exe_of.contains_key(p));
            if let Some(a) = &trial {
                if !exe_of.contains_key(&a.pid) {
                    trial = None;
                }
            }
            // updates: the automatic check never while a game is in front; Check now (the hub) at once.
            // A download only waits; applying (or going back) restarts the engine, never while gaming.
            let upd_req = view.lock().unwrap().update_request.take();
            let gaming = update_waits(game_fg.is_some(), hold.holding, release.active());
            let leave = apply_asked || rollback_asked || matches!(upd_req.as_deref(), Some("apply" | "rollback"));
            let (waits, go) = leaving.look(leave, gaming, &crate::engine::paused_now(enf.open()), servers.pids(), mono, || live::disk0_idle(&mut disk0));
            if !go.is_empty() {
                enf.undo_where(now, "Paceline restarts soon: paused jobs go on a few at a time first", |e| e.action == Action::Suspend && go.contains(&e.pid));
                go.iter().for_each(|p| limiter.forget(*p, mono));
            }
            // while a switch waits for the game or the jobs, a check would only take its line away
            let manual = upd_req.as_deref() == Some("check") && !(leave && waits);
            let mut restart_into_update = false;
            if !update_running && (manual || (!apply_asked && !rollback_asked && cfg.update.auto && game_fg.is_none() && now >= next_update_check)) {
                next_update_check = now + cfg.update.check_hours * 3600;
                if manual || !updater::load_state(root).auto_off {
                    st.last_update_check = now;
                    update_running = true;
                    let (r, u, tx) = (root.to_path_buf(), cfg.update.clone(), upd_tx.clone());
                    std::thread::spawn(move || {
                        let cur = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
                        let res = updater::engine_check(&r, &u, &cur, crate::util::now_secs());
                        let _ = tx.send(res.map(|o| o.map(|v| v.to_string())));
                    });
                }
            }
            match upd_req.as_deref() {
                Some("apply") => (apply_asked, waiting_said) = (true, false),
                Some("rollback") => (rollback_asked, waiting_said) = (true, false),
                _ => {}
            }
            if let Ok(res) = upd_rx.try_recv() {
                update_running = false;
                store.push("events", &json!({"ts": now, "event": "update check", "result": format!("{res:?}")}));
            }
            // at once, also while a check runs: this engine's own ends with it, and a download that ends after the switch is
            // dropped (updater::download)
            if apply_asked || rollback_asked {
                let up = updater::load_state(root);
                let target = if rollback_asked { Some(up.previous.clone()).filter(|p| !p.is_empty()) } else { up.ready.clone() };
                match updater::apply_gate(target.is_some(), true, waits) {
                    updater::Gate::Idle => (apply_asked, rollback_asked) = (false, false),
                    updater::Gate::Wait => {
                        // said once, and again when another check's result took its place
                        let said = updater::read_status(root);
                        let there = game_fg.is_some() || !games.is_empty() || !hold.games.is_empty() || recording.is_some() || by_file.is_some();
                        let (state, game_closed) = crate::engine::update_waits_for(there, gaming, &hold_cause);
                        let other = said.state != state || said.game_closed != game_closed || Some(&said.version) != target.as_ref();
                        if !waiting_said || other && said.state != updater::CHECKING && said.state != updater::DOWNLOADING {
                            waiting_said = true;
                            let notes = if rollback_asked { String::new() } else { up.ready_notes.clone() };
                            updater::write_status(root, &updater::Status { state: state.into(), game_closed, version: target.clone().unwrap_or_default(), progress: 100.0, notes, ts: now, ..Default::default() });
                        }
                    }
                    updater::Gate::Apply => {
                        let r = if rollback_asked {
                            updater::go_back(root).map(Some)
                        } else {
                            updater::apply_ready(root)
                        };
                        store.push("events", &json!({"ts": now, "event": if rollback_asked { "update rollback" } else { "update apply" }, "result": format!("{r:?}")}));
                        match r {
                            Ok(Some(v)) => {
                                let notes = if rollback_asked { String::new() } else { up.ready_notes.clone() };
                                updater::write_status(root, &updater::Status { state: updater::APPLYING.into(), version: v, progress: 100.0, notes, ts: now, ..Default::default() });
                                restart_into_update = true;
                            }
                            Ok(None) => (apply_asked, rollback_asked) = (false, false),
                            Err(e) => {
                                (apply_asked, rollback_asked) = (false, false);
                                updater::write_status(root, &updater::Status { state: updater::ERROR.into(), error: format!("Could not switch versions: {e}"), ts: now, ..Default::default() });
                            }
                        }
                    }
                }
            }
            {
                if restart_into_update {
                    let now = crate::engine::wait_until_undo_ready(enf.open(), &enf.act.ac, now);
                    if let Some(w) = unload.finish() {
                        enf.freed(&w, now);
                    }
                    // nothing is paused by now (engine::Leaving); whatever was paused since goes in steps too
                    let mut out = crate::engine::let_go_staged(&mut enf, servers.pids(), now, "restarting into the new version", nap);
                    let now = now_secs().max(now);
                    take_young(&mut enf, &choke, &mut low, &names, &cfg.readonly, now);
                    out.extend(calm_off(&mut choke, &mut enf, &cfg, now, "restarting into the new version"));
                    out.extend(enf.undo_all(now, "restarting into the new version"));
                    choke.finish(now).iter().for_each(|e| store.push(e.store(), e));
                    stuck.finish().iter().for_each(|s| store.push("events", &s.line()));
                    out.extend(put_back_late(&mut enf, &choke, &mut low, &names, &cfg.readonly, now, "restarting into the new version"));
                    out.extend(enf.give_back_refused(now_secs().max(now), true, &live::priorities));
                    hold_log.stop(now);
                    crate::engine::report_stranded(&mut store, &out, now);
                    close_frames(&mut frames, &mut store, ncpu);
                    if let Some(row) = cmp.finish(now) {
                        store.push("sessions", &row);
                    }
                    keep(&data, &mut store, &limiter, &mut limit_test, &leaks, now);
                    let _ = enf.drain();
                    (enf.j.sink, enf.j.many) = (None, None);
                    writer.finish();
                    let _ = store.flush(now);
                    save_json(&state_path, &st);
                    save_json(&learner_path, &learner.state);
                    return Ok(EXIT_UPDATE);
                }
            }
            // collective: signed priors pack once a day; upload only through the (empty) backend interface
            let today = day_string(now);
            if cfg.collective.download_packs && !cfg.update.public_key.is_empty() && st.last_pack_day != today && game_fg.is_none() {
                st.last_pack_day = today.clone();
                let (url, tx) = (cfg.collective.pack_url.clone(), pack_tx.clone());
                std::thread::spawn(move || {
                    let r = updater::curl_fetch(&url).and_then(|b| updater::curl_fetch(&format!("{url}.sig")).map(|s| (b, String::from_utf8_lossy(&s).trim().to_string())));
                    let _ = tx.send(r);
                });
            }
            if let Ok(r) = pack_rx.try_recv() {
                let res = r.and_then(|(b, s)| pack::verify_pack(&b, &s, &cfg.update.public_key, st.pack_seq));
                match res {
                    Ok(p) => {
                        st.pack_seq = p.seq;
                        save_json(&data.join("priors.json"), &Some(p.clone()));
                        priors = Some(p);
                    }
                    Err(e) => store.push("events", &json!({"ts": now, "event": "priors pack refused", "error": e})),
                }
            }
            if cfg.collective.upload && pack::may_upload(&st.last_upload_day, &today) {
                st.last_upload_day = today.clone();
                let recs: Vec<StatsRecord> = store.read_all("stats-outbox").iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
                let r = pack::Uploader::upload(&mut pack::NoBackend, "", &recs);
                store.push("events", &json!({"ts": now, "event": "upload", "result": format!("{r:?}")}));
            }
            // once a minute: programs that take more and more (src/leaks.rs), from the list this look has read anyway
            if !snap.is_empty() && mono >= leaks_at + 60_000 {
                leaks_at = mono;
                let game = |e: &str| overrides.verdict(e) == Some(true) || st.games_seen.contains_key(&collectors::exe_key(e)) || st.known_games.contains(&collectors::exe_key(e));
                for l in leaks.look(now, &snap, &game, &choices.ignore_leaks, &live::services_in) {
                    store.push("events", &json!({"ts": now, "event": "a program keeps growing", "leak": l}));
                    leak_notes.push_back(l);
                }
                ram_top = json!(crate::leaks::biggest(&rated, 6));
                leak_looks += 1;
                if leak_looks % 10 == 0 {
                    writer.replace(crate::leaks::Leaks::file(&data), serde_json::to_string(&leaks).unwrap_or_default());
                }
            }
            // told one at a time, and never over a game
            if games.is_empty() && notice["id"].as_u64().is_none_or(|t| now >= t + 60) {
                if let Some(l) = leak_notes.pop_front() {
                    notice = json!({"id": now, "title": format!("{} keeps growing", l.name()), "text": format!("{} {}", l.words(&crate::leaks::when(l.since, now)), l.advice())});
                }
            }
            // journal, view, store, health
            for e in enf.drain() {
                recent.push_back(serde_json::to_value(&e).unwrap_or_default());
                if recent.len() > 50 {
                    recent.pop_front();
                }
            }
            let no_undo: Vec<Value> = enf.needs_owner().iter().map(no_undo_row).collect();
            {
                let mut v = view.lock().unwrap();
                let modes: serde_json::Map<String, Value> = [("rules", Feature::Rules), ("restraint", Feature::Restraint), ("power", Feature::Power), ("hold", Feature::Hold), ("learner", Feature::Learner)]
                    .iter()
                    // the power plan part does nothing at all with power.enabled false (not even logging what it
                    // would do): it says "off", not "live" (gate note: it read as acting while off). Hold and
                    // restraint turned off still log what they would do: "shadow".
                    .map(|(n, f)| {
                        let off = *n == "power" && !cfg.power.enabled;
                        (n.to_string(), json!(if off { "off" } else if mode(*f) == Mode::Live { "live" } else { "shadow" }))
                    })
                    // the jobs' parts, off without a job pattern
                    .chain([(pressure::CALM, cfg.pressure.enabled && cfg.restraint.enabled), (jobs::LOW, low_on), (jobs::DISK, disk_on), (jobs::MEMORY, mem_on), (startlimit::START, limit_on), (pressure::PAUSE, part_on(cfg.pressure.enabled && cfg.pressure.pause))].map(|(n, on)| (n.to_string(), json!(if on { "live" } else { "off" }))))
                    .collect();
                v.status = json!({"version": env!("CARGO_PKG_VERSION"), "modes": modes, "cpu_pct_1m": last_meter["cpu_pct_1m"], "ram_mb": last_meter["ram_mb"],
                    "over_budget": over_budget, "game": game_fg.and_then(|g| exe_of.get(&g)), "foreground": exe_of.get(&fg),
                    "baseline_days": ev.baseline_days, "learning_off": st.learning_off, "topology": hw,
                    "recording": recording.is_some(), "temp_cpu": temp_cpu, "bus": !bus_all.is_null(),
                    "promotion": crate::engine::promotion_json(&cfg, &ev), "could_not_undo": no_undo, "game_session": cmp.running(now),
                    "kernel_anti_cheat": ac_running, "games": ours, "memory": mem_view, "cpu_total": total, "on_ac": on_ac, "ts": now,
                    "ram": ram_now.and_then(|m| crate::memory::ram_json(&m, ram_at)), "gpu": gpu_pct.round(), "notice": notice,
                    "steps": steps.iter().map(Step20::json).collect::<Vec<_>>(),
                    "choke": choke_json(&choke, &chokes, &cfg, late, now),
                    "cleaner": if cfg.memory.enabled && mem_helper { json!({"on": cfg.pressure.measure_cleaner, "measuring": cfg.pressure.measure_cleaner && ram_now.is_some_and(|m| crate::memory::ram_pct(&m) >= crate::memory::CROWDED_PCT), "result": study.result()}) } else { Value::Null },
                    "goals_warning": goals_warning, "hold_state": {"holding": hold.holding, "governor2_holds": gov2.holds() || g2.releasing, "jobs": jobs.len(), "targets": own_jobs.len(), "cause": if hold.holding { Some(&hold_cause) } else { None },
                        "paused": jobs::paused(enf.open()), "low_priority": lows.len(), "governor2_runs": g2.running, "disk_ms": disk_now.map(|d| (d.ms * 10.0).round() / 10.0), "disk_queue": disk_now.map(|d| d.queue), "free_ram_mb": free_now.map(|f| f.round())},
                    // whose engine this is: the app tells its own from one of another folder on the same port
                    "root": root.to_string_lossy(), "pid": std::process::id()});
                // (one more key inside is over the macro's recursion limit)
                v.status["temp_gpu"] = json!(temp_gpu);
                v.status["hold_state"]["freed"] = if hold.holding || release.active() { unload.json() } else { Value::Null };
                // two graphics cards: each by name, the stronger one first ("gpu" stays both together)
                v.status["gpus"] = json!(cards.as_ref().zip(card_pct).map(|(c, p)| {
                    let l = collectors::card_labels(c);
                    [0, 1].map(|i| json!({"label": l[i], "name": if l[i].starts_with("GPU") { format!("{}: {}", l[i], c[i].short()) } else { c[i].short() }, "pct": p[i].round()}))
                }));
                v.status["pressure_warning"] = json!(pressure_warning);
                v.status["stuck"] = stuck.json();
                v.status["choices_warning"] = json!(choices_warning);
                v.status["job_list"] = jobs::list_json(&job_procs, &servers, &choices.never_pause, enf.open());
                v.status["start_limit"] = json!({"on": limit_on, "waiting": limiter.waiting(), "waits": limiter.counts.waits, "waited_secs": limiter.counts.waited_ms / 1000, "heavy_done": limiter.counts.done, "wait_secs": choices.start_wait_secs, "test": limit_test.json()});
                v.status["leaks"] = json!({"list": leaks.open, "ignored": choices.ignore_leaks, "top": ram_top});
                v.recent = recent.iter().cloned().collect();
                v.push_history(json!({"ts": now, "cpu": total, "self": last_meter["cpu_pct_1m"], "ram": last_meter["ram_mb"], "mem": ram_pct, "gpu": gpu_pct.round(), "gpu_a": card_pct.map(|c| c[0].round()), "gpu_b": card_pct.map(|c| c[1].round()), "game": !games.is_empty(), "awake": crate::util::awake_secs()}));
            }
            // the Memory plugin (src/memory.rs): the standby list cleaner's rule, through the admin helper
            laps.lap("learning and updates");
            if cfg.memory.enabled && now >= mem_next && !mem_worker.waiting {
                let t0 = std::time::Instant::now();
                let reading = mem_counters.as_mut().and_then(|c| c.read());
                if reading.is_some() {
                    (ram_now, ram_at) = (reading, now);
                }
                let want = reading.is_some_and(|m| crate::memory::should_purge(&cfg.memory, &m, mem_last_purge, now));
                // the measurement: one in ten is left out while RAM is nearly full, and written down
                let dice = crate::util::random_bytes::<1>()[0] as f64 / 256.0;
                let out = want && mem_helper && !purge_paused && reading.is_some_and(|m| crate::memory::CleanStudy::leave_out(cfg.pressure.measure_cleaner, &m, dice));
                if out {
                    mem_last_purge = now;
                    study.begin(now, mono, true, &reading.unwrap_or_default());
                    store.push("events", &json!({"ts": now, "event": "memory clean left out for the measurement"}));
                }
                mem_worker.ask(want && !purge_paused && !out);
                mem_asked = Some((reading.unwrap_or_default(), t0.elapsed().as_secs_f64() * 1000.0, want));
            }
            if let Some((a, (m, read_ms, want))) = mem_worker.answer().and_then(|a| mem_asked.take().map(|q| (a, q))) {
                mem_helper = a.helper.is_some();
                if a.cleaned {
                    mem_last_purge = now;
                    study.begin(now, mono, false, &m);
                }
                // as before: the check's own time and the helper's answer, not the clean
                mem_next = now + mem_backoff.note(&cfg.memory, read_ms + a.asked_ms);
                let status = a.helper;
                mem_view = json!({"ts": now, "helper": mem_helper, "standby_mb": m.standby_mb.round(), "free_mb": m.free_mb.round(), "total_mb": m.total_mb.round(), "used_mb": m.used_mb.round(),
                    "threshold_mb": crate::memory::free_threshold(&cfg.memory, m.total_mb).round(), "standby_min_mb": cfg.memory.standby_min_mb,
                    "poll_secs": mem_backoff.poll_secs, "cost_pct": (mem_backoff.cost_pct * 1000.0).round() / 1000.0, "budget_pct": cfg.memory.cpu_budget_pct,
                    "paused_by_learner": purge_paused, "helper_status": status});
                if want || now >= mem_saved + 60 {
                    mem_saved = now;
                    writer.replace(data.join("memory.json"), mem_view.to_string());
                }
            } else if !cfg.memory.enabled && !mem_view["enabled_off"].as_bool().unwrap_or(false) {
                // what the owner would switch on
                let limit = if cfg.memory.free_below_mb > 0 { cfg.memory.free_below_mb } else { crate::memory::suggested_mb(choke.det.last.total_mb) };
                mem_view = json!({"ts": now, "enabled_off": true, "threshold_mb": limit, "standby_min_mb": cfg.memory.standby_min_mb, "poll_secs": cfg.memory.poll_secs});
                let _ = write_atomic(&data.join("memory.json"), &mem_view.to_string());
            }
            // samples reach the disk during a game too (every 120 s, the lighter
            // rate); the purge and the evidence re-read wait for the game to end
            for r in study.fresh.drain(..) {
                store.push("cleans", &r);
            }
            for (step, ms) in std::mem::take(&mut laps.slow) {
                store.push("events", &json!({"ts": now, "event": "a slow step held up the samples", "step": step, "ms": ms}));
            }
            let plan = store.flush_plan(now, !games.is_empty());
            // the bulk store goes to the writer thread; what must read the disk here waits until it answers again
            if plan == crate::storage::FlushPlan::FlushOnly || plan == crate::storage::FlushPlan::FlushAndPurge && (choke.busy() || choke.det.disk_slow(&cfg.pressure)) {
                writer.append(store.take(now));
            } else if plan == crate::storage::FlushPlan::FlushAndPurge {
                writer.append(store.take(now));
                store.purge(now);
                save_json(&state_path, &st);
                ev = crate::engine::promotion_evidence(&store, &st, now, cfg.enforce.baseline_days, &mut tally);
                save_json(&learner_path, &learner.state);
            }
            if !healthy {
                healthy = true;
                let _ = write_atomic(&updater::health_path(root, env!("CARGO_PKG_VERSION")), &now.to_string());
            }
            laps.lap("store");
            for (step, ms) in laps.slow.drain(..) {
                store.push("events", &json!({"ts": now, "event": "a slow step held up the samples", "step": step, "ms": ms}));
            }
            // between two samples the choke readings are taken every second, and one that starts pressure ends the wait
            let secs = interval_secs(over_budget, game_fg.is_some()).min(if limiter.near() && !over_budget { 1 } else if choke.busy() { 2 } else { u64::MAX });
            loop {
                let rest = crate::selfmeter::sleep_after(secs, sample_start.elapsed());
                crate::kin::engine_beat();
                std::thread::sleep(rest.min(std::time::Duration::from_secs(1)));
                if rest <= std::time::Duration::from_secs(1) {
                    break;
                }
                let before = choke.det.active();
                look(root, &mut gauge_now, &mut gauge_ms, &mut choke, &mut study, &feel, &cfg, (crate::util::awake_secs() * 1000.0) as u64);
                unload.disk(choke.det.last.disk.as_ref());
                if choke.det.active() != before {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// "Remove rule" in the app undoes the rule's open changes; an edit undoes
    /// what the rule no longer asks; a goal switched off undoes what it covers
    #[test]
    fn removed_or_changed_rules_are_undone() {
        use crate::config::{Config, Rule};
        use crate::safety::{Action, Priority};
        use crate::shadow::Entry;
        let topo = crate::collectors::Topology::default();
        let row = |id: u64, exe: &str, action: Action| Entry { id, ts: 1, kind: "live".into(), feature: "rules".into(), pid: id as u32, exe: exe.into(), action, reason: format!("rule {exe}"), before: "0x20".into(), undo_of: None, created: 1 };
        let open = vec![row(1, "game.exe", Action::Priority(Priority::High)), row(2, "tool.exe", Action::Priority(Priority::High)), row(3, "game.exe", Action::CpuSets(vec![256]))];
        let cfg = Config { rules: vec![Rule { name: "game.exe".into(), priority: Some("high".into()), ..Default::default() }], ..Default::default() };
        let ids: std::collections::HashSet<u64> = [2, 3].into_iter().collect();
        let on = crate::config::GoalsCfg::default();
        assert_eq!(rules_to_undo(&open, &cfg, &on, &topo), ids, "tool.exe's rule removed; game.exe's rule names no cpu set now");
        let off = crate::config::GoalsCfg { prioritize: false, ..on.clone() };
        assert_eq!(rules_to_undo(&open, &cfg, &off, &topo).len(), 3, "Prioritize off: every rule change undone");
        let mut edited = cfg.clone();
        edited.rules[0].priority = Some("above_normal".into());
        assert!(rules_to_undo(&open, &edited, &on, &topo).contains(&1), "an edited priority is undone (the new one applies next)");
        let mut wild = cfg.clone();
        wild.rules.insert(0, Rule { name: "*.exe".into(), priority: Some("high".into()), ..Default::default() });
        assert!(rules_to_undo(&open, &wild, &on, &topo).contains(&1), "another rule now matches first: the old rule's change goes");
        // Never touch on an app a wildcard rule changed: the wildcard's change is undone
        let open_w = vec![Entry { reason: "rule game*.exe".into(), ..row(5, "game.exe", Action::Priority(Priority::BelowNormal)) }];
        let wc = Config { rules: vec![Rule { name: "game*.exe".into(), priority: Some("below_normal".into()), ..Default::default() }], ..Default::default() };
        assert!(rules_to_undo(&open_w, &wc, &on, &topo).is_empty());
        let nt = crate::rules::never(&wc, "game.exe", "2026-12-21").unwrap();
        assert!(rules_to_undo(&open_w, &nt, &on, &topo).contains(&5), "Never touch undoes the wildcard's change");
    }
    /// background calming never slows the recording RecBox (nor the app in front)
    #[test]
    fn calming_skips_the_recording_recbox_and_the_front_app() {
        let fg: std::collections::HashSet<u32> = [10, 11].into_iter().collect();
        assert!(!calm_ok(10, &fg, None) && !calm_ok(11, &fg, Some(42)));
        assert!(!calm_ok(42, &fg, Some(42)), "the recording pid");
        assert!(calm_ok(42, &fg, None) && calm_ok(43, &fg, Some(42)));
    }
    #[test]
    fn a_stop_file_is_judged_against_the_session_start() {
        let d = crate::util::test_dir("stale-stop");
        let stop = d.join("state").join("stop");
        assert!(!discard_stale_stop(&stop, 0), "no file: nothing dropped");
        assert!(!stop_is_stale(&stop, u64::MAX, || 0, 0), "no file: not stale");
        std::fs::create_dir_all(stop.parent().unwrap()).unwrap();
        std::fs::write(&stop, "stop").unwrap();
        let m = std::fs::metadata(&stop).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        // past side, threshold t0: written at or after the session start = kept; 1 ms before = stale
        assert!(!stop_is_stale(&stop, m, || m, 0));
        assert!(!stop_is_stale(&stop, m - 1, || m + 5, 0));
        assert!(!stop_is_stale(&stop, 0, || m, 0));
        assert!(stop_is_stale(&stop, m + 1, || m + 1, 0));
        // future side, threshold now + slack: at it = kept; 1 ms past it = stale (written before
        // the clock was set back); slack 0 (NTFS, ReFS) and 2 s (coarse volumes)
        assert!(!stop_is_stale(&stop, 0, || m, 0));
        assert!(stop_is_stale(&stop, 0, || m - 1, 0));
        assert!(stop_is_stale(&stop, 0, || m - 500, 0));
        assert!(!stop_is_stale(&stop, 0, || m - 2_000, crate::util::COARSE_FILE_TIME_SLACK_MS));
        assert!(stop_is_stale(&stop, 0, || m - 2_001, crate::util::COARSE_FILE_TIME_SLACK_MS));
        // "now" is read after the file's time: a clock read that came first would be behind it
        let read = std::cell::Cell::new(false);
        assert!(!stop_is_stale(&stop, 0, || { read.set(true); m }, 0) && read.get());
        // this test dir is on NTFS here: slack 0, and a file just written is not stale
        assert!(!discard_stale_stop(&stop, 0) && stop.exists());
        assert!(!discard_stale_stop(&stop, m) && stop.exists());
        assert!(discard_stale_stop(&stop, m + 1));
        assert!(!stop.exists());
    }

    #[test]
    fn session_start_comes_only_from_a_paceline_parent() {
        // the test runner is no Paceline launcher or starter: no parent session, own start time
        let d = crate::util::test_dir("session-parent");
        assert_eq!(crate::util::parent_launcher(&d), None);
        assert_eq!(crate::util::paceline_parent(&d, "paceline-engine.exe"), None);
        let own = crate::util::process_start_ms();
        assert_eq!(crate::util::launcher_session_t0(&d), own);
        assert!(own > 1_600_000_000_000 && own <= crate::util::now_ms(), "creation time is a real unix-ms time in the past");
        // a stray environment value names no session
        std::env::set_var(crate::util::SESSION_ENV, crate::util::SESSION_JUDGED);
        assert_eq!(crate::util::parent_launcher(&d), None);
        std::env::remove_var(crate::util::SESSION_ENV);
        let slack = crate::util::file_time_slack_ms(&d);
        assert!(slack == 0 || slack == crate::util::COARSE_FILE_TIME_SLACK_MS, "{slack}");
    }
    #[test]
    fn probation_only_for_a_new_apply() {
        use crate::config::{Config, ConfigStore, Rule, Source};
        let d = crate::util::test_dir("probation");
        let mut s = ConfigStore::new(&d);
        let mt = |s: &ConfigStore| std::fs::metadata(s.path()).and_then(|m| m.modified()).ok();
        let pause = || std::thread::sleep(std::time::Duration::from_millis(40));
        let mut c = Config::default();
        c.rules.push(Rule { name: "game.exe".into(), priority: Some("above_normal".into()), ..Default::default() });
        // MCP apply B1 writes a backup: on probation
        let prev = mt(&s);
        pause();
        s.apply(&serde_json::to_string(&c).unwrap(), Source::Llm, false).unwrap();
        assert!(new_apply_since(&s, prev));
        // a later hand edit writes no backup: no probation (a running one ends)
        let prev = mt(&s);
        pause();
        c.rules[0].priority = Some("high".into());
        std::fs::write(s.path(), serde_json::to_string_pretty(&c).unwrap()).unwrap();
        assert!(!new_apply_since(&s, prev));
        // the rollback's own write starts no probation: no cascade
        let prev = mt(&s);
        pause();
        s.rollback().unwrap();
        assert!(!new_apply_since(&s, prev));
        // the next MCP apply is on probation again
        let prev = mt(&s);
        pause();
        c.rules[0].priority = Some("below_normal".into());
        s.apply(&serde_json::to_string(&c).unwrap(), Source::Llm, false).unwrap();
        assert!(new_apply_since(&s, prev));
        // the owner's own edit from the app (Always prioritize, import) is never on
        // probation, so a later p99 judgment never rolls the owner's rule back
        let prev = mt(&s);
        pause();
        let a = crate::rules::always(&c, "valorant.exe", "ALL", "2026-12-21").unwrap();
        let rep = crate::rules::save(&mut s, &c, &a).unwrap();
        assert!(rep.applied && s.probation.is_none());
        assert!(rep.backup.as_ref().unwrap().starts_with(s.owner_backup_dir()) && s.owner_backups().len() == 1, "kept apart for a hand restore");
        assert!(!new_apply_since(&s, prev), "an owner edit starts no probation");
        assert_eq!(s.judge_probation(true).unwrap(), None, "a regression judged now rolls nothing back");
        assert!(s.load().unwrap().rules.iter().any(|r| r.name == "valorant.exe"));
        // an MCP apply after it is on probation again, and its backup has no marker
        let prev = mt(&s);
        pause();
        let mut m = s.load().unwrap();
        m.rules.push(Rule { name: "x.exe".into(), priority: Some("above_normal".into()), ..Default::default() });
        s.apply(&serde_json::to_string(&m).unwrap(), Source::Llm, false).unwrap();
        assert!(new_apply_since(&s, prev));
        // rolling the MCP apply back leaves the owner's rule in place
        s.rollback().unwrap();
        assert!(s.load().unwrap().rules.iter().any(|r| r.name == "valorant.exe"));
        // an MCP apply, then owner edits, then the MCP rollback (or the engine's,
        // when both land in one tick): the rollback undoes the MCP apply only, the owner's rules stay
        let owner_edit = |s: &mut ConfigStore, f: &dyn Fn(&Config) -> Result<Config, String>| {
            let base = s.load().unwrap();
            let new = f(&base).unwrap();
            crate::rules::save(s, &base, &new).unwrap();
        };
        let prev = mt(&s);
        pause();
        let mut m = s.load().unwrap();
        m.rules.push(Rule { name: "llm.exe".into(), priority: Some("below_normal".into()), ..Default::default() });
        s.apply(&serde_json::to_string(&m).unwrap(), Source::Llm, false).unwrap();
        let backup_time = std::fs::metadata(s.backups().last().unwrap()).unwrap().modified().unwrap();
        owner_edit(&mut s, &|c| crate::rules::always(c, "steam.exe", "ALL", "2026-12-21"));
        owner_edit(&mut s, &|c| crate::rules::never(c, "obs64.exe", "2026-12-21"));
        owner_edit(&mut s, &|c| crate::rules::remove(c, "valorant.exe"));
        assert_eq!(std::fs::metadata(s.backups().last().unwrap()).unwrap().modified().unwrap(), backup_time, "the rebase keeps the backup's time");
        assert!(new_apply_since(&s, prev), "same tick: the engine sees the MCP apply");
        s.rollback().unwrap();
        let after = s.load().unwrap();
        let names: Vec<&str> = after.rules.iter().map(|r| r.name.as_str()).collect();
        assert!(!names.contains(&"llm.exe"), "the MCP apply is undone: {names:?}");
        assert!(names.contains(&"steam.exe") && names.contains(&"obs64.exe"), "the owner's later rules stay: {names:?}");
        assert!(!names.contains(&"valorant.exe"), "the owner's later remove stays: {names:?}");
        // the owner edits a rule the MCP apply created; rolling that apply back keeps the edit
        pause();
        let mut m = s.load().unwrap();
        m.rules.push(Rule { name: "tool.exe".into(), priority: Some("below_normal".into()), ..Default::default() });
        s.apply(&serde_json::to_string(&m).unwrap(), Source::Llm, false).unwrap();
        owner_edit(&mut s, &|c| crate::rules::edit(c, "tool.exe", Some("high"), None, None));
        s.rollback().unwrap();
        let t = s.load().unwrap();
        assert_eq!(t.rules.iter().find(|r| r.name == "tool.exe").and_then(|r| r.priority.as_deref()), Some("high"), "{:?}", t.rules);
        // an owner edit killed after it staged its backups but before config.json: dropped everywhere
        let before = s.load().unwrap();
        let n = s.backups().len();
        let staged = s.backups()[0].with_extension("json.rebase");
        std::fs::write(&staged, serde_json::to_string_pretty(&crate::rules::always(&before, "ghost.exe", "ALL", "2026-12-21").unwrap()).unwrap()).unwrap();
        std::fs::write(d.join("config-backups").join("rebase.pending"), "{\"rules\":[{\"name\":\"ghost.exe\"}]}").unwrap();
        s.recover().unwrap();
        assert!(!staged.exists() && !d.join("config-backups").join("rebase.pending").exists());
        while s.rollback().is_ok() {
            assert!(!s.load().unwrap().rules.iter().any(|r| r.name == "ghost.exe"), "a failed edit never comes back");
        }
        assert!(n > 0);
        // killed after its config.json write: the staged backups go in
        let mut s = ConfigStore::new(&crate::util::test_dir("probation-commit"));
        s.apply(&serde_json::to_string(&Config::default()).unwrap(), Source::Llm, false).unwrap();
        let mut c1 = Config::default();
        c1.rules.push(Rule { name: "x1.exe".into(), priority: Some("normal".into()), ..Default::default() });
        s.apply(&serde_json::to_string(&c1).unwrap(), Source::Llm, false).unwrap();
        let after = crate::rules::always(&c1, "kept.exe", "ALL", "2026-12-21").unwrap();
        let text = serde_json::to_string_pretty(&after).unwrap();
        let b = s.backups().pop().unwrap();
        let old: Config = serde_json::from_str(&std::fs::read_to_string(&b).unwrap()).unwrap();
        std::fs::write(b.with_extension("json.rebase"), serde_json::to_string_pretty(&crate::rules::replay(&old, &c1, &after)).unwrap()).unwrap();
        std::fs::write(s.dir.join("config-backups").join("rebase.pending"), &text).unwrap();
        std::fs::write(s.path(), &text).unwrap();
        s.recover().unwrap();
        s.rollback().unwrap();
        assert!(s.load().unwrap().rules.iter().any(|r| r.name == "kept.exe"), "a saved edit stays through the rollback");
    }

    /// another program holds a probation backup open (read and write shared, delete not) during an owner
    /// edit. The edit is saved; the backup's update waits; no rollback runs on half-updated backups; once the file is
    /// let go the next write finishes the update and the rollback keeps the owner's rule. A hand edit of config.json
    /// after the edit was saved does not undo that decision.
    #[cfg(windows)]
    #[test]
    fn an_owner_edit_with_a_backup_held_open_is_never_lost() {
        use crate::config::{Config, ConfigStore, Rule, Source};
        use std::os::windows::fs::OpenOptionsExt;
        let d = crate::util::test_dir("probation-held");
        let mut s = ConfigStore::new(&d);
        let rule = |n: &str| Rule { name: n.into(), priority: Some("below_normal".into()), ..Default::default() };
        for n in 1..=2 {
            let c = Config { rules: (0..n).map(|i| rule(&format!("app{i}.exe"))).collect(), ..Default::default() };
            s.apply(&serde_json::to_string(&c).unwrap(), Source::Llm, false).unwrap();
        }
        let newest = s.backups().pop().unwrap();
        let hold = || std::fs::OpenOptions::new().read(true).share_mode(1 | 2).open(&newest).unwrap();
        let base = s.load().unwrap();
        let new = crate::rules::always(&base, "killme.exe", "ALL", "2026-12-21").unwrap();
        let h = hold();
        crate::rules::save(&mut s, &base, &new).expect("the edit is saved");
        assert!(s.load().unwrap().rules.iter().any(|r| r.name == "killme.exe"));
        assert!(newest.with_extension("json.rebase").exists(), "the held backup's update waits");
        let cur = std::fs::read_to_string(s.path()).unwrap();
        let e = s.rollback().expect_err("no rollback on half-updated backups");
        assert!(e.starts_with(crate::config::BUSY), "{e}");
        assert_eq!(std::fs::read_to_string(s.path()).unwrap(), cur, "a refused rollback changes nothing");
        let e = s.apply(&serde_json::to_string(&base).unwrap(), Source::Llm, false).expect_err("no apply either");
        assert!(e[0].starts_with(crate::config::BUSY), "{e:?}");
        // a hand edit of config.json while the update waits: the saved edit's backups still go in
        let mut hand = s.load().unwrap();
        hand.rules.push(rule("hand.exe"));
        std::fs::write(s.path(), serde_json::to_string_pretty(&hand).unwrap()).unwrap();
        drop(h);
        s.rollback().unwrap();
        assert!(s.load().unwrap().rules.iter().any(|r| r.name == "killme.exe"), "the owner's rule stays after the rollback");
        assert!(!newest.with_extension("json.rebase").exists() && !d.join("config-backups").join("rebase.pending").exists() && !d.join("config-backups").join("rebase.commit").exists());
        // held while the edit reads its backups (no read sharing): the edit stops and writes nothing
        let mut c = s.load().unwrap();
        c.rules.push(rule("llm.exe"));
        s.apply(&serde_json::to_string(&c).unwrap(), Source::Llm, false).unwrap();
        let newest = s.backups().pop().unwrap();
        let h = std::fs::OpenOptions::new().read(true).share_mode(0).open(&newest).unwrap();
        let base = s.load().unwrap();
        let before = std::fs::read_to_string(s.path()).unwrap();
        let e = crate::rules::save(&mut s, &base, &crate::rules::always(&base, "other.exe", "ALL", "2026-12-21").unwrap()).expect_err("refused");
        assert!(e[0].starts_with(crate::config::BUSY), "{e:?}");
        assert_eq!(std::fs::read_to_string(s.path()).unwrap(), before);
        drop(h);
        assert!(std::fs::read_dir(d.join("config-backups")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains("rebase")));
    }
    #[test]
    fn config_lock_one_writer_at_a_time() {
        use crate::config::ConfigLock;
        let d = crate::util::test_dir("cfglock");
        let a = ConfigLock::take(&d, std::time::Duration::from_millis(0)).unwrap();
        assert!(ConfigLock::take(&d, std::time::Duration::from_millis(100)).is_err(), "a second writer waits, then gives up");
        drop(a);
        assert!(ConfigLock::take(&d, std::time::Duration::from_millis(0)).is_ok(), "free again once the first is done");
        // the file a killed writer left is no lock: the next edit goes at once
        let p = d.join("config.lock");
        std::fs::write(&p, "").unwrap();
        #[cfg(not(windows))]
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120)).unwrap();
        let t = std::time::Instant::now();
        assert!(ConfigLock::take(&d, std::time::Duration::from_millis(0)).is_ok());
        assert!(t.elapsed() < std::time::Duration::from_secs(1));
    }

    /// Seeds `n` stored sample days ending at `now` with a clean meter file each, one agreeing
    /// game session and one PresentMon measurement: every Phase 0 condition met.
    fn seed_all_met(d: &Path, now: u64, n: u64) {
        for back in 0..n {
            let day = crate::util::day_string(now - back * 86400);
            std::fs::write(d.join(format!("samples-{day}.jsonl")), "{}\n").unwrap();
            std::fs::write(d.join(format!("meter-{day}.jsonl")), "{\"over_budget\":false}\n{\"over_budget\":false}\n").unwrap();
        }
        let day = crate::util::day_string(now);
        std::fs::write(d.join(format!("sessions-{day}.jsonl")), "{\"agree\":true,\"samples\":120,\"start\":0,\"end\":120,\"secs\":120}\n").unwrap();
        std::fs::write(d.join(format!("presentmon-{day}.jsonl")), "{\"cpu_pct\":0.4,\"ram_mb\":30,\"game\":\"game.exe\"}\n").unwrap();
    }

    /// The health report's verdict (all four met) on the stored data; it gates no part
    ///, but the report must still tell met from unmet.
    fn mode_now(d: &Path, now: u64) -> crate::shadow::Mode {
        let c = crate::config::Config::default();
        let st = EngineState { first_seen: now - 40 * 86400, ..Default::default() };
        let store = crate::storage::Store::new(d, 30, u64::MAX);
        report(&c, &promotion_evidence(&store, &st, now, c.enforce.baseline_days, &mut MeterTally::default()))
    }
    /// Live = every health check met, Shadow = not (the report's verdict in the old test words).
    fn report(c: &crate::config::Config, ev: &crate::shadow::Evidence) -> crate::shadow::Mode {
        if crate::shadow::promotion_ready(c, ev) {
            crate::shadow::Mode::Live
        } else {
            crate::shadow::Mode::Shadow
        }
    }

    #[test]
    fn promotion_needs_stored_days_and_a_proven_budget() {
        use crate::shadow::Mode;
        let now = 20_000 * 86400 + 3600;
        let d = crate::util::test_dir("promote");
        // first start long ago, no data at all
        assert_eq!(mode_now(&d, now), Mode::Shadow, "calendar days never promote");
        seed_all_met(&d, now, 6);
        assert_eq!(mode_now(&d, now), Mode::Shadow, "6 days of samples < 7");
        seed_all_met(&d, now, 7);
        assert_eq!(mode_now(&d, now), Mode::Live, "every condition met");
        let meter = d.join(format!("meter-{}.jsonl", crate::util::day_string(now)));
        std::fs::remove_file(&meter).unwrap();
        assert_eq!(mode_now(&d, now), Mode::Shadow, "a window day with no meter sample = unproven");
        std::fs::write(&meter, "{\"over_budget\":false}\n{\"over_budget\":true}\n").unwrap();
        assert_eq!(mode_now(&d, now), Mode::Shadow, "last sample over budget");
    }

    /// the plan's full per-machine Phase 0 Done-when. Each of
    /// these inputs has 7 stored days and a LAST meter verdict inside budget (HEAD promoted all
    /// of them); each must stay in shadow, and status lists exactly the unmet condition.
    #[test]
    fn promotion_is_the_full_phase0_done_when() {
        use crate::shadow::{promotion_conditions, Mode};
        let now = 20_000 * 86400 + 3600;
        let unmet = |d: &Path| {
            let c = crate::config::Config::default();
            let store = crate::storage::Store::new(d, 30, u64::MAX);
            let ev = promotion_evidence(&store, &EngineState::default(), now, 7, &mut MeterTally::default());
            promotion_conditions(&c, &ev).into_iter().filter(|x| !x.met).map(|x| x.key).collect::<Vec<_>>()
        };
        let day = |back: u64| crate::util::day_string(now - back * 86400);
        // budget broken earlier in the window, last verdict in budget
        let d = crate::util::test_dir("p0-budget");
        seed_all_met(&d, now, 7);
        std::fs::write(d.join(format!("meter-{}.jsonl", day(3))), "{\"over_budget\":true}\n{\"over_budget\":false}\n").unwrap();
        assert_eq!((mode_now(&d, now), unmet(&d)), (Mode::Shadow, vec!["budget"]));
        // a meter sample OUTSIDE the window (8th newest day) no longer blocks
        let d = crate::util::test_dir("p0-budget-old");
        seed_all_met(&d, now, 8);
        std::fs::write(d.join(format!("meter-{}.jsonl", day(7))), "{\"over_budget\":true}\n").unwrap();
        assert_eq!(mode_now(&d, now), Mode::Live, "the window is the newest 7 sample days");
        // one game session disagreed with governor2
        let d = crate::util::test_dir("p0-games");
        seed_all_met(&d, now, 7);
        std::fs::write(d.join(format!("sessions-{}.jsonl", day(2))), "{\"agree\":false,\"disagree\":3,\"start\":0,\"end\":300,\"secs\":300}\n").unwrap();
        assert_eq!((mode_now(&d, now), unmet(&d)), (Mode::Shadow, vec!["games"]));
        // no game session logged at all: unproven
        let d = crate::util::test_dir("p0-nogames");
        seed_all_met(&d, now, 7);
        std::fs::remove_file(d.join(format!("sessions-{}.jsonl", day(0)))).unwrap();
        assert_eq!((mode_now(&d, now), unmet(&d)), (Mode::Shadow, vec!["games"]));
        // rows an older engine stored for a few seconds of desktop-app 3D are
        // not game sessions: they neither prove the check nor break it
        std::fs::write(d.join(format!("sessions-{}.jsonl", day(0))), include_str!("../tests/fixtures/laptop-sessions-false.jsonl")).unwrap();
        assert_eq!((mode_now(&d, now), unmet(&d)), (Mode::Shadow, vec!["games"]), "61 short laptop rows = 0 sessions");
        std::fs::write(d.join(format!("sessions-{}.jsonl", day(1))), "{\"agree\":false,\"disagree\":2,\"start\":0,\"end\":8,\"secs\":8}\n").unwrap();
        std::fs::write(d.join(format!("sessions-{}.jsonl", day(2))), "{\"agree\":true,\"start\":0,\"end\":120,\"secs\":120}\n").unwrap();
        assert_eq!(mode_now(&d, now), Mode::Live, "a 120 s session counts; an 8 s disagreement is not a session");
        // a session whose only game is a name not_game refuses is no evidence, agreed or not
        let row = |agree: bool, ours: &str, g2: &str| format!("{{\"agree\":{agree},\"start\":0,\"end\":300,\"secs\":300,\"ours\":[{ours}],\"governor2\":[{g2}]}}\n");
        let d = crate::util::test_dir("p0-python");
        seed_all_met(&d, now, 7);
        let f = d.join(format!("sessions-{}.jsonl", day(0)));
        std::fs::write(&f, row(true, "\"python.exe\"", "\"python.exe\"") + &row(false, "\"python.exe\"", "")).unwrap();
        assert_eq!((mode_now(&d, now), unmet(&d)), (Mode::Shadow, vec!["games"]), "python only: no session logged");
        std::fs::write(&f, row(false, "\"python.exe\"", "") + &row(true, "\"pathofexile.exe\"", "\"pathofexile.exe\"")).unwrap();
        assert_eq!(mode_now(&d, now), Mode::Live, "one real session agreed; the python one does not count");
        std::fs::write(&f, row(false, "\"pathofexile.exe\",\"python.exe\"", "\"python.exe\"")).unwrap();
        assert_eq!((mode_now(&d, now), unmet(&d)), (Mode::Shadow, vec!["games"]), "a real game in it: it counts");
        // PresentMon overhead never measured
        let d = crate::util::test_dir("p0-pm");
        seed_all_met(&d, now, 7);
        std::fs::remove_file(d.join(format!("presentmon-{}.jsonl", day(0)))).unwrap();
        assert_eq!((mode_now(&d, now), unmet(&d)), (Mode::Shadow, vec!["presentmon"]));
    }

    /// The first start after the built-in job patterns went: an older install keeps this PC's own in its
    /// config.json; a new install, and a config that names its patterns (none too), stays as it is.
    #[test]
    fn an_older_install_keeps_its_job_patterns() {
        use crate::config::{Config, ConfigStore};
        let own = || Some(r"build[0-9]*\.sh|D:[\/]Apps[\/]run2".to_string());
        let run = |name: &str, state: Option<&str>, cfg: Option<&str>, own: &dyn Fn() -> Option<String>| {
            let d = crate::util::test_dir(&format!("job-roots-{name}"));
            for (f, t) in [("state.json", state), ("config.json", cfg)] {
                if let Some(t) = t {
                    std::fs::write(d.join(f), t).unwrap();
                }
            }
            let r = keep_job_roots(&d, own);
            let s = ConfigStore::new(&d);
            assert!(s.backups().is_empty(), "{name}: no probation, so no rollback undoes it");
            (r, s.load().unwrap(), std::fs::read_to_string(s.path()).ok())
        };
        let old = Some(r#"{"first_seen":5}"#);
        let (r, c, _) = run("old", old, Some(r#"{"hold":{"enabled":false}}"#), &own);
        assert_eq!((r, c.hold.enabled, c.hold.roots().to_vec()), (Ok(true), false, vec![own().unwrap()]));
        let mut rest = c;
        rest.hold = Default::default();
        assert_eq!(rest, Config { memory: crate::memory::MemoryCfg::before(), ..Default::default() }, "nothing else changed: the memory cleaner stays on in an older install");
        assert_eq!(run("old-no-config", old, None, &own).1.hold.roots(), [own().unwrap()]);
        let (r, _, t) = run("old-not-found", old, Some("{}"), &|| None);
        assert_eq!((r, t.as_deref()), (Ok(false), Some("{}")), "asked again at the next start");
        let never = || -> Option<String> { panic!("looked for patterns") };
        assert_eq!(run("new", None, Some("{}"), &never).2.as_deref(), Some("{}"));
        assert_eq!(run("new-no-config", None, None, &never).2, None);
        assert_eq!(run("settled", Some(r#"{"job_roots_settled":true}"#), Some("{}"), &never).2.as_deref(), Some("{}"));
        let none = r#"{"hold":{"job_roots":[]}}"#;
        assert_eq!(run("named", old, Some(none), &never).2.as_deref(), Some(none));
    }
    /// a name not_game refuses (python.exe, stored by an older detection) leaves the stored lists
    #[test]
    fn refused_names_leave_known_games_and_the_learner_on_load() {
        let load = || {
            let st = EngineState { known_games: ["pathofexile.exe", "python.exe"].map(String::from).into(), ..Default::default() };
            let mut m = crate::learner::LearnerState::default();
            for k in ["pathofexile.exe|ac|uniform-8c16t|cpu_set", "python.exe|ac|uniform-8c16t|power_plan"] {
                m.models.insert(k.into(), Default::default());
            }
            (st, m)
        };
        let (mut st, mut m) = load();
        let shown = |st: &EngineState, g: &crate::config::GamesCfg| games_list(st, g, &[])["games"].as_array().unwrap().iter().map(|r| r["exe"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(shown(&st, &Default::default()), ["pathofexile.exe"], "the list before the engine's next start");
        assert!(drop_refused_games(&mut st, &mut m, &[]));
        assert_eq!(st.known_games.iter().collect::<Vec<_>>(), ["pathofexile.exe"]);
        assert_eq!(m.models.keys().collect::<Vec<_>>(), ["pathofexile.exe|ac|uniform-8c16t|cpu_set"]);
        assert!(!drop_refused_games(&mut st, &mut m, &[]), "nothing left to drop");
        let (mut st, mut m) = load();
        assert!(!drop_refused_games(&mut st, &mut m, &["Python".into()]), "the owner's Always a game keeps it");
        assert_eq!((st.known_games.len(), m.models.len()), (2, 2));
    }

    #[test]
    fn engine_and_status_read_the_same_evidence_a_buffered_meter_sample_proves_nothing() {
        use crate::config::Config;
        use crate::shadow::Mode;
        let d = crate::util::test_dir("twin");
        let now = 20_000 * 86400 + 3600;
        seed_all_met(&d, now, 7);
        std::fs::remove_file(d.join(format!("meter-{}.jsonl", crate::util::day_string(now)))).unwrap();
        let st = EngineState { first_seen: now - 8 * 86400, ..Default::default() };
        let c = Config::default();
        // the engine has a meter sample inside budget, still in its RAM buffer (not flushed),
        // and a tally it keeps across loops
        let mut engine_store = crate::storage::Store::new(&d, 30, u64::MAX);
        let mut engine_tally = MeterTally::default();
        engine_store.push("meter", &serde_json::json!({"over_budget": false}));
        // `paceline status` is a fresh reader: it sees only the disk
        let status_store = crate::storage::Store::new(&d, 30, u64::MAX);
        let engine_mode = report(&c, &promotion_evidence(&engine_store, &st, now, 7, &mut engine_tally));
        let status_mode = report(&c, &promotion_evidence(&status_store, &st, now, 7, &mut MeterTally::default()));
        assert_eq!(engine_mode, status_mode, "twin divergence");
        assert_eq!(engine_mode, Mode::Shadow, "an unflushed meter sample proves no budget");
        engine_store.flush(now).unwrap();
        assert_eq!(report(&c, &promotion_evidence(&engine_store, &st, now, 7, &mut engine_tally)), Mode::Live);
        assert_eq!(report(&c, &promotion_evidence(&status_store, &st, now, 7, &mut MeterTally::default())), Mode::Live);
        // the engine's incremental tally sees an over-budget row appended later, as status does
        engine_store.push("meter", &serde_json::json!({"over_budget": true}));
        engine_store.flush(now).unwrap();
        assert_eq!(report(&c, &promotion_evidence(&engine_store, &st, now, 7, &mut engine_tally)), Mode::Shadow);
        assert_eq!(report(&c, &promotion_evidence(&status_store, &st, now, 7, &mut MeterTally::default())), Mode::Shadow);
    }
    /// A hold never suspends claude.exe or its session tree, even when
    /// their command lines match a job root; other jobs stay held.
    #[test]
    fn hold_targets_leave_claude_and_its_session_tree_out() {
        // 10 node (job root) -> 11 claude.exe -> 12 bash -> 13 git; 20 suite node (job root) -> 21 conhost
        let pairs = vec![(10, 1), (11, 10), (12, 11), (13, 12), (20, 1), (21, 20), (30, 1)];
        use std::collections::{HashMap, HashSet};
        let exe_of: HashMap<u32, String> = [(10, "node.exe"), (11, "Claude.exe"), (12, "bash.exe"), (13, "git.exe"), (20, "node.exe"), (21, "conhost.exe"), (30, "claude.exe")].into_iter().map(|(p, e)| (p, e.to_string())).collect();
        let jobs: HashSet<u32> = [10, 11, 12, 13, 20, 21, 30].into_iter().collect();
        let mut got: Vec<u32> = hold_targets(&jobs, &pairs, &exe_of).into_iter().collect();
        got.sort();
        assert_eq!(got, vec![10, 20, 21], "claude.exe (any case) and everything under it are never held");
        assert!(hold_targets(&HashSet::new(), &pairs, &exe_of).is_empty());
    }
    /// `hold.claude_jobs`: what a claude.exe started is held too, as governor2 does; claude.exe never.
    #[test]
    fn jobs_under_claude_are_held_only_when_asked() {
        use std::collections::{HashMap, HashSet};
        let pairs = vec![(10, 1), (11, 10), (12, 11), (30, 1), (31, 30)];
        let exe_of: HashMap<u32, String> = [(10, "node.exe"), (11, "claude.exe"), (12, "bash.exe"), (30, "claude.exe"), (31, "bash.exe")].into_iter().map(|(p, e)| (p, e.to_string())).collect();
        let jobs: HashSet<u32> = [10, 11, 12].into_iter().collect();
        assert_eq!(hold_targets_with(true, &jobs, &pairs, &exe_of), [10, 12].into_iter().collect(), "31 is in a Claude session but no job");
        assert_eq!(hold_targets_with(false, &jobs, &pairs, &exe_of), [10].into_iter().collect());
        // a job's keyboard program: what is typed goes through it
        let mut exe_of = exe_of.clone();
        exe_of.insert(10, "AutoHotkey64.exe".into());
        assert!([true, false].iter().all(|c| !hold_targets_with(*c, &jobs, &pairs, &exe_of).contains(&10)));
    }
    /// A crash while a hold holds, with pauses made by handle: Windows let the jobs run when the engine ended, so the
    /// next engine closes the rows at once (also under an anti-cheat), queues nothing, and a game still on holds again.
    #[test]
    fn a_crash_with_pauses_by_handle_leaves_nothing_to_release() {
        use crate::shadow::{Enforcer, Entry};
        let journal: Vec<Entry> = ["hold", crate::jobs::DISK, crate::jobs::MEMORY].iter().enumerate().map(|(i, f)| serde_json::from_value(serde_json::json!({"id": i + 1, "ts": 1, "kind": "live", "feature": f, "pid": i + 50, "exe": "job.exe",
            "action": "suspend", "reason": "r", "before": crate::actuate::PAUSED_BY_HANDLE, "created": 5})).unwrap()).collect();
        let mut e = Enforcer::new(crate::actuate::FakeActuator::default(), 10);
        let (out, pending, held) = startup_replay(&mut e, &journal, &["vgk".into()], &["vgk".into()], &Default::default(), 1_797_000_000, |_, _| {});
        assert_eq!((out.len(), pending.is_none(), held.len(), e.open().len()), (3, true, 0, 0));
        assert!(out.iter().all(|r| r.kind == "undo" && r.reason.contains("Windows let this process run")));
    }
    #[test]
    fn the_pause_file_counts_only_while_it_is_there() {
        let d = crate::util::test_dir("pause-file");
        let p = d.join("HOLD-NOW");
        let path = p.to_string_lossy().into_owned();
        assert_eq!((pause_file_name(""), pause_file_name(&path)), (None, None));
        std::fs::write(&p, "").unwrap();
        assert_eq!(pause_file_name(&path).as_deref(), Some("HOLD-NOW"));
    }
    /// Every hold reason names what holds.
    #[test]
    fn update_waits_for_the_staged_release_to_finish() {
        // 277 held jobs, a game from t=10 to t=100, "Restart to
        // update" asked at t=50. Applying restarts the engine and undo_all resumes whatever is still
        // held; the update must wait until the staged release has let every job go.
        let jobs: Vec<(u32, String)> = (1..=277u32).map(|p| (p, if p % 10 == 0 { "git".to_string() } else { format!("job{p}") })).collect();
        let mut held: std::collections::HashSet<u32> = jobs.iter().map(|j| j.0).collect();
        let (mut release, mut asked, mut applied_at, mut max_tick) = (crate::governor::Release::default(), false, None, 0usize);
        for now in 0..400u64 {
            let game = (10..100).contains(&now);
            let holding = game;
            if now == 100 {
                release.start(&jobs, now);
            }
            if release.active() && now >= release.next_at {
                let out = release.tick(now, Some(60.0), |p| held.contains(&p));
                max_tick = max_tick.max(out.len());
                for p in out {
                    held.remove(&p);
                }
            }
            asked |= now == 50;
            let gaming = update_waits(game, holding, release.active());
            if asked && crate::updater::apply_gate(true, true, gaming) == crate::updater::Gate::Apply {
                // restart_into_update: undo_all resumes everything still held, in one tick
                assert!(held.is_empty(), "applied at {now} with {} jobs still held", held.len());
                applied_at = Some(now);
                break;
            }
        }
        assert!(max_tick <= 15, "{max_tick} jobs resumed in one tick");
        let at = applied_at.expect("the update applies once the release is done");
        assert!(at > 100 && !release.active(), "applied at {at}");
        // and each of the three alone keeps it waiting
        for (g, h, r) in [(true, false, false), (false, true, false), (false, false, true)] {
            assert!(update_waits(g, h, r));
        }
        assert!(!update_waits(false, false, false));
    }
    /// The card said "Waiting until your game closes" while no game was there any more: the hold's quiet minute and the staged
    /// release still ran. It says so only while one is.
    #[test]
    fn an_update_says_the_game_is_closed_when_it_is() {
        // (state, the game is closed): the state is one the windows before this one know too, else they offer a restart
        const WAITING_GAME: (&str, bool) = ("waiting_game", false);
        const GAME_CLOSED: (&str, bool) = ("waiting_game", true);
        const WAITING_JOBS: (&str, bool) = ("waiting_jobs", false);
        // (a game runs, the hold holds, the release runs, what it was for)
        let of = |game: bool, holding: bool, releasing: bool, cause: &str| update_waits_for(game, update_waits(false, holding, releasing), cause);
        assert_eq!(of(true, true, false, "plgame.exe"), WAITING_GAME);
        assert_eq!(update_waits_for(true, update_waits(true, false, false), ""), WAITING_GAME, "a game with no job to pause");
        // it closed: the quiet minute, then the release
        assert_eq!((of(false, true, false, "plgame.exe"), of(false, false, true, "plgame.exe")), (GAME_CLOSED, GAME_CLOSED));
        // back in the game while the release ran
        assert_eq!(of(true, true, true, "plgame.exe"), WAITING_GAME);
        // what was no game is not called one
        for cause in ["", PAUSE_FILE, "the RecBox recording (RecBox.exe)"] {
            assert_eq!(of(false, false, true, cause), WAITING_JOBS, "{cause}");
        }
        // jobs another part paused, after a game or not
        assert_eq!((of(false, false, false, "plgame.exe"), of(false, false, false, "")), (WAITING_JOBS, WAITING_JOBS));
    }

    /// 174 jobs of the overload pause, an update asked for: it waits while they are paused, and is never put off for ever.
    /// Whatever the pause and however often it comes back, no moment lets more than a few go, and none is left paused.
    #[test]
    fn an_update_waits_for_every_pause_and_then_lets_them_go_in_steps() {
        use crate::actuate::FakeActuator;
        use crate::safety::{Action, Target};
        use crate::shadow::{Enforcer, Mode};
        let t = |pid: u32| Target { pid, exe: if pid % 9 == 0 { "git.exe" } else { "node.exe" }.into(), same_user: true, own_job: true, writable: true, created: 5, ..Default::default() };
        for part in [crate::pressure::PAUSE, crate::jobs::DISK, crate::jobs::MEMORY, crate::startlimit::START] {
            for (ends, step, n) in [(None, 2_000u64, 174u32), (Some(60_000u64), 1_000, 174), (None, 5_000, 1), (None, 2_000, 30)] {
                let mut e = Enforcer::new(FakeActuator::default(), 1);
                (1..=n).for_each(|p| drop(e.act(Mode::Live, part, &t(100 + p), Action::Suspend, "x", &[], 0)));
                let (mut l, mut ms, mut most, mut first) = (Leaving::default(), 10_000, 0, vec![]);
                let restarted = loop {
                    // the part itself lets them go when it is done
                    if ends.is_some_and(|x| ms - 10_000 >= x) {
                        e.undo_where(1, "over", |_| true);
                    }
                    let (waits, go) = l.look(true, false, &paused_now(e.open()), &[107].into(), ms, || Some(10.0));
                    if first.is_empty() {
                        first = go.clone();
                    }
                    most = most.max(e.undo_where(2, "go", |r| go.contains(&r.pid)).len());
                    if !waits {
                        break ms - 10_000;
                    }
                    assert!(!e.open().is_empty() && ms < 600_000, "{part}: it waits for nothing");
                    ms += step;
                };
                assert!(e.open().is_empty(), "{part}: the restart finds nothing paused");
                assert!(most <= 8 && restarted <= Leaving::LIMIT_MS + 24 * 5_000 + 25_000, "{part} {n}: {most} at once, after {restarted} ms");
                match ends {
                    Some(x) => assert!((x..x + step).contains(&restarted) && most == 0),
                    None => assert!(restarted >= Leaving::LIMIT_MS && first.first() == Some(&if n >= 7 { 107 } else { 101 }), "servers first"),
                }
            }
        }
        // nothing paused: at once. A game: as long as it lasts, also in the middle of the steps. Not asked: nothing goes
        let held: Vec<(u32, String)> = (1..=50).map(|p| (p, "a.exe".into())).collect();
        let look = |l: &mut Leaving, asked, game, held: &[(u32, String)], ms| l.look(asked, game, held, &Default::default(), ms, || None);
        let mut l = Leaving::default();
        assert_eq!(look(&mut l, true, false, &[], 0), (false, vec![]));
        assert_eq!(look(&mut l, true, true, &[], 0), (true, vec![]));
        assert_eq!(look(&mut l, true, false, &held, 1_000), (true, vec![]));
        assert_eq!(look(&mut l, true, false, &held, 122_000).1.len(), 3);
        assert!(l.lets_go());
        assert_eq!(look(&mut l, true, true, &held, 130_000), (true, vec![]));
        assert!(!l.lets_go() && look(&mut l, true, false, &held, 140_000).1.is_empty(), "the time starts again after the game");
        assert_eq!(look(&mut l, false, false, &held, 900_000), (false, vec![]));
    }
    /// A stop lets go in steps within ten seconds, a handful at once, and leaves nothing paused.
    #[test]
    fn a_stop_lets_paused_jobs_go_in_steps() {
        use crate::actuate::FakeActuator;
        use crate::safety::{Action, Priority, Target};
        use crate::shadow::{Enforcer, Mode};
        for (n, naps) in [(0u32, 0), (4, 0), (5, 0), (6, 1), (174, 9), (400, 9)] {
            let mut e = Enforcer::new(FakeActuator::default(), 1);
            for p in 1..=n {
                let t = Target { pid: 100 + p, exe: "node.exe".into(), same_user: true, own_job: true, writable: true, created: 5, ..Default::default() };
                e.act(Mode::Live, if p % 2 == 0 { "hold" } else { crate::pressure::PAUSE }, &t, Action::Suspend, "x", &[], 0);
                e.act(Mode::Live, "rules", &t, Action::Priority(Priority::High), "x", &[], 0);
            }
            let mut slept = 0;
            let out = let_go_staged(&mut e, &[103].into(), 100, "stop", || {
                slept += 1;
                100 + slept
            });
            let at = |s: u64| out.iter().filter(|r| r.ts == s).count();
            assert_eq!((out.len() as u32, slept), (n, naps));
            assert!((100..=110).all(|s| at(s) <= 5.max(n as usize / 10 + 1)), "{n}");
            assert!(paused_now(e.open()).is_empty() && e.open().len() as u32 == n, "other changes are undone after it");
            assert!(n < 3 || out.iter().take(5.max(n as usize / 10 + 1)).any(|r| r.pid == 103), "a server is among the first");
        }
    }
    #[test]
    fn a_crash_mid_hold_lets_the_jobs_go_staged_not_at_once() {
        // the same at the engine's other start: the engine crashes while 277
        // jobs are held; the launcher restarts it and its startup replay used to undo every row in
        // one tick. The hold rows now go to the staged release; other rows are replayed as before.
        let now = 1_797_000_000u64;
        let row = |id: u64, pid: u32, feature: &str, action: serde_json::Value| -> crate::shadow::Entry {
            serde_json::from_value(serde_json::json!({"id": id, "ts": 1, "kind": "live", "feature": feature, "pid": pid, "exe": format!("job{pid}.exe"),
                "action": action, "reason": "r", "before": "", "created": 5})).unwrap()
        };
        let mut journal: Vec<crate::shadow::Entry> = (1..=277u32).map(|p| row(p as u64, p, "hold", serde_json::json!("suspend"))).collect();
        journal.push(row(900, 900, "rules", serde_json::json!({"priority": "high"})));
        let mut e = crate::shadow::Enforcer::new(crate::actuate::FakeActuator::default(), 10);
        let (out, pending, held) = startup_replay(&mut e, &journal, &[], &[], &Default::default(), now, |_, _| {});
        assert_eq!((out.len(), out[0].pid, pending.is_none()), (1, 900, true), "the rule row replays at once, no hold row does");
        assert_eq!((held.len(), e.act.undone.len()), (277, 1));
        // the engine's release over them: a batch per 5 s, never more than 15
        let mut rel = crate::governor::Release::default();
        rel.start(&held, now);
        let (mut t, mut max_tick) = (now, 0usize);
        while rel.active() {
            t += 1;
            if t >= rel.next_at {
                let go = rel.tick(t, Some(60.0), |_| true);
                let mut n = 0;
                for p in &go {
                    n += e.undo_where(t, "staged", |x| x.pid == *p && is_hold_suspend(x)).len();
                }
                max_tick = max_tick.max(n);
            }
        }
        assert!(max_tick <= 15, "{max_tick} resumed in one tick");
        assert_eq!((e.act.undone.len(), e.open().iter().filter(|x| is_hold_suspend(x)).count()), (278, 0));
    }

    #[test]
    fn hold_reason_always_names_the_game_or_recbox() {
        let g = vec!["PathOfExile.exe".to_string()];
        assert_eq!(hold_reason(&g, None, &[], ""), "game running (PathOfExile.exe): our jobs held (no timed release)");
        assert_eq!(hold_reason(&[], Some("RecBox.exe"), &[], ""), "RecBox recording (RecBox.exe): our jobs held");
        assert_eq!(hold_reason(&[], None, &g, "PathOfExile.exe"), "game still running (PathOfExile.exe): our jobs held (no timed release)");
        assert_eq!(hold_reason(&[], None, &[], "the RecBox recording (RecBox.exe)"), "quiet window after the RecBox recording (RecBox.exe): our jobs held");
        assert!(!hold_reason(&[], None, &[], "").starts_with("game running"), "no game: never says a game runs");
    }
    /// PROBE rt-4: the "process left suspended" alert must be on disk before the engine goes on:
    /// an engine killed before its next batched flush (60 s, 120 s while a game runs)
    /// must not lose it, and the dropped row is never replayed again, so it is never re-emitted.
    /// Run: cargo test --lib probe_stranded_alert_survives_a_crash -- --nocapture
    #[test]
    fn probe_stranded_alert_survives_a_crash() {
        use crate::shadow::Entry;
        use crate::storage::Store;
        let d = crate::util::test_dir("probe-alert-crash");
        let now = 20_000 * 86400 + 3600;
        let dropped = Entry { id: 2, ts: now, kind: "dropped".into(), feature: "hold".into(), pid: 4242, exe: "vgc.exe".into(), action: crate::safety::Action::Suspend,
            reason: "replay after engine restart; vgc.exe is read-only: entry dropped, no write".into(), before: String::new(), undo_of: Some(1), created: 7 };
        let mut store = Store::new(&d, 30, u64::MAX);
        report_stranded(&mut store, &[dropped], now);
        // a game runs: no batched flush is due yet; then the engine is killed (no flush)
        assert!(!store.due(now + 60, true));
        drop(store);
        let after = Store::new(&d, 30, u64::MAX).read_all("events");
        println!("events on disk after the kill: {after:?}");
        assert!(after.iter().any(|l| l.contains("process left suspended") && l.contains("\"pid\":4242")), "alert lost in the RAM buffer");
    }
    /// replay of a journal row with no `created` logs it LOUDLY: a durable event
    /// (on disk before any flush) naming the exe and the manual fix.
    /// Going back undoes first only when a change is still in place: a closed one asks for nothing.
    #[test]
    fn a_change_is_left_open_until_a_row_closes_it() {
        let row = |id: u64, kind: &str, of: Option<u64>| -> crate::shadow::Entry { serde_json::from_value(serde_json::json!({"id": id, "ts": 1, "kind": kind, "feature": "calm", "pid": 5, "exe": "a.exe", "action": {"restrain": "calm"}, "reason": "r", "before": "0x20,2", "undo_of": of})).unwrap() };
        assert!(!left_open(&[]) && !left_open(&[row(1, "shadow", None)]));
        assert!(left_open(&[row(1, "live", None)]) && left_open(&[row(1, "live", None), row(2, "live", None), row(3, "undo", Some(1))]));
        assert!(!left_open(&[row(1, "live", None), row(2, "undo", Some(1))]));
    }
    #[test]
    fn unrestorable_row_is_logged_loudly_on_disk() {
        use crate::actuate::FakeActuator;
        use crate::shadow::{Enforcer, Entry};
        let d = crate::util::test_dir("unrestorable-event");
        let now = 20_000 * 86400 + 3600;
        let old: Entry = serde_json::from_str(r#"{"id":3,"ts":1,"kind":"live","feature":"hold","pid":77,"exe":"job.exe","action":"suspend","reason":"r","before":""}"#).unwrap();
        let mut enf = Enforcer::new(FakeActuator::default(), 10);
        let out = enf.replay(&[old], now);
        let mut store = crate::storage::Store::new(&d, 30, u64::MAX);
        report_stranded(&mut store, &out, now);
        assert!(enf.act.undone.is_empty());
        drop(store);
        let ev = crate::storage::Store::new(&d, 30, u64::MAX).read_all("events");
        assert!(ev.iter().any(|l| l.contains("change could not be undone") && l.contains("job.exe") && l.contains("Resume process")), "{ev:?}");
    }

    /// the durable event names the row's own cause; an undo refused by the guard
    /// (row has `created`) is not reported as "no creation time".
    #[test]
    fn could_not_undo_event_names_the_rows_own_cause() {
        use crate::actuate::FakeActuator;
        use crate::safety::{Action, Priority, Target};
        use crate::shadow::{Enforcer, Mode};
        let d = crate::util::test_dir("unrestorable-why");
        let now = 20_000 * 86400 + 3600;
        let mut enf = Enforcer::new(FakeActuator::default(), 1);
        let t = Target { pid: 41, exe: "shooter.exe".into(), same_user: true, writable: true, created: 99, ..Default::default() };
        enf.act(Mode::Live, "rules", &t, Action::Priority(Priority::BelowNormal), "rule", &[], now);
        enf.act.fail_undo = true;
        let out = enf.undo_all(now, "engine stopped");
        let mut store = crate::storage::Store::new(&d, 30, u64::MAX);
        report_stranded(&mut store, &out, now);
        drop(store);
        let ev = crate::storage::Store::new(&d, 30, u64::MAX).read_all("events");
        let row: serde_json::Value = serde_json::from_str(ev.iter().find(|l| l.contains("change could not be undone")).expect("event")).unwrap();
        let why = row["why"].as_str().unwrap();
        assert!(why.contains("undo failed") && !why.contains("no process creation time"), "{why}");
    }

    /// the startup replay and the loop build the guard with one function. Known
    /// games count only while an anti-cheat is installed, the game tree only while one runs, and
    /// a pid of an open hold row is an own job even after it left the job tree.
    #[test]
    fn one_guard_builder_for_replay_and_loop() {
        use crate::shadow::Entry;
        use std::collections::HashSet;
        let known: std::collections::BTreeSet<String> = ["shooter.exe".to_string()].into_iter().collect();
        let tree: HashSet<u32> = [5].into_iter().collect();
        let held: Entry = serde_json::from_str(r#"{"id":3,"ts":1,"kind":"live","feature":"hold","pid":77,"exe":"job.exe","action":"suspend","reason":"r","before":"","created":9}"#).unwrap();
        let none = build_guard(&[], &[], &known, tree.clone(), &HashSet::new(), &[]);
        assert!(none.known_games.is_empty() && none.pids.is_empty(), "no anti-cheat: the guard refuses nothing");
        let inst = build_guard(&["vgk".into()], &[], &known, tree.clone(), &HashSet::new(), std::slice::from_ref(&held));
        assert!(inst.known_games.contains("shooter.exe") && inst.pids.is_empty());
        assert!(inst.own.contains(&77), "an open hold row is an own job");
        let run = build_guard(&["vgk".into()], &["vgk".into()], &known, tree, &HashSet::new(), &[]);
        assert!(run.pids.contains(&5));
        let path = r"C:\Games\Shooter\shooter.exe";
        assert!(run.refuse(8, path, 0, 1_800_000_000).is_some(), "a known game is refused at startup, before detection");
        assert!(inst.refuse(77, r"C:\Apps\job.exe", (1_800_000_000 + 11_644_473_600) * 10_000_000, 1_800_000_000).is_none(), "a young held job is still resumed");
    }

    /// reopen + undo_where (the deferred replay) gives what replay gives.
    #[test]
    fn deferred_replay_equals_replay() {
        use crate::actuate::FakeActuator;
        use crate::shadow::{Enforcer, Entry, REPLAY_WHY};
        let rows: Vec<Entry> = [
            r#"{"id":1,"ts":1,"kind":"live","feature":"rules","pid":7,"exe":"a.exe","action":{"priority":"high"},"reason":"r","before":"0x20","created":5}"#,
            r#"{"id":2,"ts":1,"kind":"live","feature":"hold","pid":8,"exe":"b.exe","action":"suspend","reason":"r","before":"","created":5}"#,
            r#"{"id":3,"ts":2,"kind":"undo","feature":"hold","pid":8,"exe":"b.exe","action":"suspend","reason":"r","before":"","undo_of":2,"created":5}"#,
            r#"{"id":4,"ts":2,"kind":"live","feature":"rules","pid":9,"exe":"c.exe","action":{"priority":"high"},"reason":"r","before":"0x20"}"#,
        ].iter().map(|r| serde_json::from_str(r).unwrap()).collect();
        let mut a = Enforcer::new(FakeActuator::default(), 10);
        let ra: Vec<(Option<u64>, String)> = a.replay(&rows, 50).into_iter().map(|e| (e.undo_of, e.kind)).collect();
        let mut b = Enforcer::new(FakeActuator::default(), 10);
        let ids = b.reopen(&rows);
        assert_eq!(ids, [1u64, 4].into_iter().collect());
        let rb: Vec<(Option<u64>, String)> = b.undo_reopened(50, REPLAY_WHY, &ids).into_iter().map(|e| (e.undo_of, e.kind)).collect();
        assert_eq!(ra, rb);
        assert_eq!(a.act.undone, b.act.undone);
    }

    /// round 2 harness: a row whose process is still young while a kernel anti-cheat is
    /// installed is undone once its grace has ended (never refused for good); an old row is
    /// undone at once; while one runs, every row waits REPLAY_WAIT_SECS.
    #[test]
    fn startup_replay_waits_out_the_young_grace_instead_of_failing() {
        use crate::actuate::FakeActuator;
        use crate::shadow::{Enforcer, Entry};
        let now = 1_800_000_000u64;
        let ft = |secs: u64| (secs + 11_644_473_600) * 10_000_000;
        let row = |id: u64, pid: u32, created: u64| -> Entry {
            serde_json::from_value(serde_json::json!({"id": id, "ts": 1, "kind": "live", "feature": "rules", "pid": pid, "exe": "a.exe",
                "action": {"priority": "high"}, "reason": "r", "before": "0x20", "created": created})).unwrap()
        };
        let rows = vec![row(1, 7, ft(now - 3600)), row(2, 8, ft(now - 5))];
        let known = std::collections::BTreeSet::new();
        let ac: Vec<String> = vec!["vgk".into()];
        // none installed: both at once
        let mut a = Enforcer::new(FakeActuator::default(), 10);
        let (out, pending, _) = startup_replay(&mut a, &rows, &[], &[], &known, now, |_, _| {});
        assert_eq!((out.len(), pending.is_none()), (2, true));
        // installed, not running: the old row at once, the young one when its grace ends
        let mut b = Enforcer::new(FakeActuator::default(), 10);
        let (out, mut pending, _) = startup_replay(&mut b, &rows, &ac, &[], &known, now, |_, _| {});
        assert_eq!(out.iter().map(|e| e.undo_of).collect::<Vec<_>>(), vec![Some(1)]);
        let due = now - 5 + crate::safety::AC_GRACE_SECS;
        assert_eq!(pending.as_ref().map(|p| (p.0, p.1.len())), Some((due, 1)));
        assert!(deferred_replay(&mut b, &mut pending, due - 1).is_none());
        let out = deferred_replay(&mut b, &mut pending, due).unwrap();
        assert_eq!((out[0].undo_of, out[0].kind.as_str()), (Some(2), "undo"));
        assert!(pending.is_none() && deferred_replay(&mut b, &mut pending, due + 9).is_none());
        // running: both wait, at least REPLAY_WAIT_SECS and to the young row's grace end
        let mut c = Enforcer::new(FakeActuator::default(), 10);
        let (out, pending, _) = startup_replay(&mut c, &rows, &ac, &ac, &known, now, |_, _| {});
        assert!(out.is_empty() && c.act.undone.is_empty());
        assert_eq!(pending.map(|p| (p.0, p.1.len())), Some((due.max(now + REPLAY_WAIT_SECS), 2)));
    }

    /// a rule acting on a process while its reopened row waits (anti-cheat running)
    /// would read the crash-left change as its `before`, and its undo at stop would put that
    /// change back. So the new change waits (nothing written) until the deferred replay has
    /// undone the reopened rows, newest first; the rule mark is forgotten so the rule applies
    /// again. Another process on a reused pid is not held back.
    #[test]
    fn changes_on_a_process_wait_for_its_deferred_replay() {
        use crate::actuate::FakeActuator;
        use crate::safety::{Action, Priority, Target};
        use crate::shadow::{Enforcer, Entry, Mode};
        let now = 1_800_000_000u64;
        let created = (now - 3600 + 11_644_473_600) * 10_000_000;
        let row: Entry = serde_json::from_value(serde_json::json!({"id": 1, "ts": 1, "kind": "live", "feature": "rules", "pid": 7, "exe": "a.exe",
            "action": {"priority": "below_normal"}, "reason": "r", "before": "0x20", "created": created})).unwrap();
        let other: Entry = serde_json::from_value(serde_json::json!({"id": 2, "ts": 1, "kind": "live", "feature": "rules", "pid": 9, "exe": "b.exe",
            "action": {"priority": "below_normal"}, "reason": "r", "before": "0x20", "created": created})).unwrap();
        let ac: Vec<String> = vec!["vgk".into()];
        let mut e = Enforcer::new(FakeActuator::default(), 10);
        let (out, mut pending, _) = startup_replay(&mut e, &[row, other], &ac, &ac, &Default::default(), now, |_, _| {});
        assert!(out.is_empty() && pending.is_some());
        let t = Target { pid: 7, exe: "a.exe".into(), same_user: true, writable: true, created, ..Default::default() };
        let newer = e.act(Mode::Live, "rules", &t, Action::Priority(Priority::BelowNormal), "rule a", &[], now + 1);
        assert_eq!(newer.kind, "denied", "{}", newer.reason);
        assert!(e.act.applied.is_empty(), "nothing written while the older row waits");
        let t9 = Target { pid: 9, exe: "b.exe".into(), same_user: true, writable: true, created: created + 1, ..Default::default() };
        let unrelated = e.act(Mode::Live, "rules", &t9, Action::Priority(Priority::BelowNormal), "rule b", &[], now + 1);
        let mut applied: std::collections::HashSet<(u32, String)> = [(7, "rule x".to_string()), (9, "rule y".to_string()), (7, "presentmon".to_string())].into_iter().collect();
        let out = deferred_replay(&mut e, &mut pending, now + REPLAY_WAIT_SECS).unwrap();
        assert_eq!(unrelated.kind, "live", "pid 9 of another creation time is another process");
        // the reopened rows, newest first; the pid 9 row of the other process stays open
        assert_eq!(out.iter().map(|x| x.undo_of).collect::<Vec<_>>(), vec![Some(2), Some(1)]);
        assert_eq!(e.act.undone.last().map(|u| u.2.clone()), Some("0x20".to_string()));
        assert_eq!(e.open().iter().map(|x| x.id).collect::<Vec<_>>(), vec![unrelated.id]);
        forget_applied(&mut applied, &out);
        assert_eq!(applied, [(7, "presentmon".to_string())].into_iter().collect());
        // the rule applies again once the replay is done
        let again = e.act(Mode::Live, "rules", &t, Action::Priority(Priority::BelowNormal), "rule a", &[], now + REPLAY_WAIT_SECS + 1);
        assert_eq!(again.kind, "live");
    }

    /// a feature undo or "felt worse" before the replay is due leaves the
    /// reopened rows to the replay; a stop right after a restart waits until no open row's
    /// process is young, so its undo is not refused for youth alone.
    #[test]
    fn reopened_rows_are_undone_only_by_the_replay_or_the_stop() {
        use crate::actuate::FakeActuator;
        use crate::shadow::{Enforcer, Entry};
        let now = 1_800_000_000u64;
        let ft = |secs: u64| (secs + 11_644_473_600) * 10_000_000;
        let row = |id: u64, pid: u32, created: u64| -> Entry {
            serde_json::from_value(serde_json::json!({"id": id, "ts": 1, "kind": "live", "feature": "rules", "pid": pid, "exe": "a.exe",
                "action": {"priority": "idle"}, "reason": "r", "before": "0x20", "created": created})).unwrap()
        };
        let ac: Vec<String> = vec!["vgk".into()];
        let mut e = Enforcer::new(FakeActuator::default(), 10);
        let (out, mut pending, _) = startup_replay(&mut e, &[row(1, 7, ft(now - 3600)), row(2, 8, ft(now - 5))], &ac, &ac, &Default::default(), now, |_, _| {});
        assert!(out.is_empty());
        assert!(e.undo_where(now + 1, "restraint condition passed", |x| x.feature == "rules").is_empty());
        assert!(e.undo_last_pid(7, now + 1, "felt worse").is_none());
        assert_eq!(e.open().len(), 2);
        let g = build_guard(&ac, &ac, &Default::default(), Default::default(), &Default::default(), e.open());
        assert_eq!(undo_ready_at(e.open(), &g, now + 2), now - 5 + crate::safety::AC_GRACE_SECS);
        assert_eq!(undo_ready_at(e.open(), &g, now + 60), now + 60);
        assert_eq!(undo_ready_at(e.open(), &crate::safety::AcGuard::default(), now + 2), now + 2);
        let out = deferred_replay(&mut e, &mut pending, now + 60).unwrap();
        assert_eq!(out.len(), 2);
        assert!(e.open().is_empty() && e.reopened().is_empty());
    }

    #[test]
    fn reward() {
        assert!((reward_delta(10.0, 9.0) - 0.1).abs() < 1e-9);
        assert_eq!(reward_delta(0.0, 9.0), 0.0);
    }
}