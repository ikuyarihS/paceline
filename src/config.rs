//! Config: one JSON file validated by `validate` (documented as JSON Schema 2020-12 in
//! schema/config.schema.json). Hand edits, the LLM (MCP server) and the rules ini importer
//! all pass the same validator. The Rust validator is the enforcing one; a test keeps the schema
//! file's keys in step with these structs.
use crate::safety::{IoPriority, Priority};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHEMA_ID: &str = "https://raw.githubusercontent.com/ikuyarihS/paceline/main/schema/config.schema.json";
pub const SCHEMA_TEXT: &str = include_str!("../schema/config.schema.json");
pub const ROLES: &[&str] = &["ALL", "PCORE", "ECORE", "PCORE_PLUS_ECORE", "NO_SMT_SIBLING", "CACHE_CCD"];
/// Sections the LLM may never change (safety switches, update settings, collective consent, and
/// the governor2 hold: the LLM cannot enable it or edit its job roots).
pub const LOCKED: &[&str] = &["enforce", "update", "collective", "hold"];

/// governor2 job roots: a case-insensitive regex over the COMMAND LINE that names a path
/// (governor2's root regex has the form `programs[\\/](job-A|job-B)`). Rejected: any `*`
/// wildcard, a bare exe name or word with no path separator, a pattern that does not compile,
/// and one that matches everything or a shell, service, global node or browser command line.
pub fn job_root_error(r: &str) -> Option<String> {
    let t = r.trim();
    if t.is_empty() {
        return Some("empty job root".into());
    }
    // a glob wildcard ("*", "*.exe", "jobs\*") is no regex; a regex quantifier such as
    // governor2's `driver[0-9]*\.sh` is fine
    let glob = t == "*" || t.starts_with('*') || t.contains("|*") || t.contains("(*") || t.contains("\\*");
    if glob {
        return Some("wildcards are not allowed (governor2 matches the command line with an explicit regex)".into());
    }
    if !(t.contains('/') || t.contains("\\\\")) {
        return Some("a bare exe name or word is not a job root: give a command-line regex with a path, e.g. programs[\\\\/]my-job".into());
    }
    let re = match regex::RegexBuilder::new(t).case_insensitive(true).build() {
        Ok(x) => x,
        Err(e) => return Some(format!("not a valid regex: {e}")),
    };
    const SHARED: &[&str] = &[
        "",
        "C:\\Windows\\explorer.exe",
        "C:\\Windows\\System32\\svchost.exe -k netsvcs -p",
        "C:\\Windows\\System32\\cmd.exe /c echo",
        "\"C:\\Program Files\\nodejs\\node.exe\" server.js",
        "\"C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe\" --type=renderer",
        "\"D:\\Apps\\Steam\\steam.exe\" -silent",
        "D:\\Apps\\app.exe --flag",
        "C:\\Users\\me\\AppData\\Local\\Programs\\app\\app.exe",
        // our own tools under a Claude* folder are not jobs, so a root that takes that whole folder, or
        // the whole folder under it that has the tools, is refused
        "D:\\<claude>\\paceline-target\\release\\paceline-engine.exe",
        "powershell -File D:/<claude>/<sub>/programs/tools/governor2.ps1",
    ];
    // a root may name the real folders of its PC, so the samples are read with made-up names and with
    // the root's own drive letter, Claude* folder and the folder under it (a tmp folder has no tools)
    let names = |x: &str, made_up: &str| -> Vec<String> {
        let own = regex::Regex::new(x).unwrap();
        std::iter::once(made_up.to_string()).chain(own.captures_iter(t).map(|c| c[1].to_string())).collect()
    };
    let (folders, drives) = (names(r"(?i)(claude\w*)", "ClaudeJobs"), names(r"(?i)\b([a-z]):", "D"));
    let mut subs = names(r"(?i)claude(?:\\w[*+]?|\w)*(?:\[[^\]]*\]|[\\/])+(\w+)", "jobs");
    subs.retain(|s| !s.eq_ignore_ascii_case("tmp"));
    let matches = |s: &&str| folders.iter().any(|f| subs.iter().any(|u| drives.iter().any(|d| re.is_match(&s.replace("<claude>", f).replace("<sub>", u).replace("D:", &format!("{d}:"))))));
    if SHARED.iter().any(matches) {
        return Some("matches processes that are not our jobs (everything, the shell, services, the global node or a browser)".into());
    }
    None
}

pub const KEEP_BACKUPS: usize = 20;

fn is_true(b: &bool) -> bool {
    *b
}
fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Rule {
    /// Exe name, case-insensitive, `*` and `?` wildcards.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub io_priority: Option<String>,
    /// A role (ALL, PCORE, ECORE, PCORE_PLUS_ECORE, NO_SMT_SIBLING, CACHE_CCD) or LIST:0,1,2.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_set: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_plan: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub exclude_restraint: bool,
    /// terminate | restart: only rules the owner writes by hand; never the learner or the LLM.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// The owner's three goals, as
/// the app's three switches:
/// "Keep the app in front smooth" is `restraint.enabled`; these are the other two. They live in
/// their own file, data/goals.json, never in config.json: the previous version refuses an unknown
/// config key, so a new key there would stop the updater's rollback to it from starting.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct GoalsCfg {
    /// "Use cores efficiently": a rule's cpu_set acts, and on a CPU with two kinds of cores
    /// (hybrid) a calmed background app runs on the efficiency cores. Off: no cpu set is changed.
    pub efficient_cores: bool,
    /// "Prioritize my games and listed apps": the rules act. Off: no rule acts, open ones are undone.
    pub prioritize: bool,
}
impl Default for GoalsCfg {
    fn default() -> Self {
        GoalsCfg { efficient_cores: true, prioritize: true }
    }
}
impl GoalsCfg {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("goals.json")
    }
    /// The copy of the last goals that were written or read fine (data/goals.good.json).
    pub fn good_path(data_dir: &Path) -> PathBuf {
        data_dir.join("goals.good.json")
    }
    /// data/goals.json: Ok(None) when there is none (the default goals, both on), Err when it is
    /// there but cannot be read or parsed (held by another program, half written, corrupt).
    pub fn read(data_dir: &Path) -> Result<Option<GoalsCfg>, String> {
        let p = Self::path(data_dir);
        match fs::read_to_string(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("goals.json could not be read: {e}")),
            Ok(t) => serde_json::from_str(crate::util::strip_bom(&t)).map(Some).map_err(|e| format!("goals.json is not valid: {e}")),
        }
    }
    /// The goals, never silently on: a goals.json that
    /// cannot be read keeps `last` (the goals in use), else the last good copy, else the
    /// default, and returns a warning that says so. A missing file is the default, no warning.
    pub fn load_checked(data_dir: &Path, last: Option<&GoalsCfg>) -> (GoalsCfg, Option<String>) {
        match Self::read(data_dir) {
            Ok(g) => (g.unwrap_or_default(), None),
            Err(e) => {
                let good = fs::read_to_string(Self::good_path(data_dir)).ok().and_then(|t| serde_json::from_str::<GoalsCfg>(crate::util::strip_bom(&t)).ok());
                match last.cloned().or(good) {
                    Some(g) => (g, Some(format!("{e}; the last good goals are kept"))),
                    None => (GoalsCfg::default(), Some(format!("{e}; no earlier goals known, so the defaults (both on) are used"))),
                }
            }
        }
    }
    /// The goals in data/goals.json (see `load_checked`; the warning is dropped).
    pub fn load(data_dir: &Path) -> GoalsCfg {
        Self::load_checked(data_dir, None).0
    }
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let t = serde_json::to_string_pretty(self).unwrap();
        write_atomic(&Self::path(data_dir), &t)?;
        write_atomic(&Self::good_path(data_dir), &t)
    }
}

/// What the owner chose in the window since 0.4.12: data/choices.json, its own file like goals.json, because the version
/// before refuses a key it does not know in config.json and would not start after going back.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Choices {
    /// Heavy jobs wait at their start while RAM is short (src/startlimit.rs). On by default.
    pub start_limit: bool,
    /// The longest such a wait, for all starts of one command together.
    pub start_wait_secs: u64,
    /// The on/off test of it: blocks of this many minutes with and without it, one row each in the store. 0 = no test.
    pub start_test_minutes: u64,
    /// When the test ends by itself, seconds since 1970: a test nobody ends does not go on for months.
    pub start_test_ends: u64,
    /// Servers marked "never pause this": jobs::Served::id -> the name it was shown with.
    pub never_pause: BTreeMap<String, String>,
    /// Programs whose growth is not told any more (leaks::Leak::who).
    pub ignore_leaks: Vec<String>,
}
impl Default for Choices {
    fn default() -> Self {
        Choices { start_limit: true, start_wait_secs: 45, start_test_minutes: 0, start_test_ends: 0, never_pause: BTreeMap::new(), ignore_leaks: vec![] }
    }
}
impl Choices {
    pub const TEST_DAYS: u64 = 7;
    /// The blocks of the test that runs now, in minutes; 0: none, or its end is past.
    pub fn test_minutes(&self, now: u64) -> u64 {
        if now < self.start_test_ends { self.start_test_minutes } else { 0 }
    }
    /// The limit works now: the owner's switch, or the test, which has the say while it runs and leaves the switch alone.
    pub fn limits(&self, now: u64) -> bool {
        self.start_limit || self.test_minutes(now) > 0
    }
    /// The owner's switch. It ends the test: what he says now counts from now.
    pub fn set_limit(&mut self, on: bool) {
        (self.start_limit, self.start_test_minutes, self.start_test_ends) = (on, 0, 0);
    }
    pub fn set_test(&mut self, minutes: u64, now: u64) {
        (self.start_test_minutes, self.start_test_ends) = (minutes, if minutes > 0 { now + Self::TEST_DAYS * 86_400 } else { 0 });
    }
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("choices.json")
    }
    /// None there = the defaults; Err = it is there and cannot be used.
    pub fn read(data_dir: &Path) -> Result<Choices, String> {
        let t = match fs::read_to_string(Self::path(data_dir)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Choices::default()),
            Err(e) => return Err(format!("choices.json could not be read: {e}")),
            Ok(t) => t,
        };
        let c: Choices = serde_json::from_str(crate::util::strip_bom(&t)).map_err(|e| format!("choices.json is not valid: {e}"))?;
        let mut e = Vec::new();
        // the programs that start such jobs give up after 120 s
        range(&mut e, "start_wait_secs", c.start_wait_secs as f64, 5.0, 90.0);
        if c.start_test_minutes != 0 {
            range(&mut e, "start_test_minutes", c.start_test_minutes as f64, 5.0, 720.0);
        }
        if e.is_empty() { Ok(c) } else { Err(format!("choices.json is not valid: {}", e.join("; "))) }
    }
    /// A file that cannot be used changes nothing: `last` stays. At a start there is none yet: nothing waits (the limit is
    /// off) until the file is right, because what the owner chose is not known.
    pub fn load_checked(data_dir: &Path, last: Option<&Choices>) -> (Choices, Option<String>) {
        match Self::read(data_dir) {
            Ok(c) => (c, None),
            Err(e) => (last.cloned().unwrap_or(Choices { start_limit: false, ..Default::default() }), Some(format!("{e}; while Paceline runs it keeps the choices from before, but after a start no job waits and no \"never pause\" mark is known until the file is right"))),
        }
    }
    /// One edit under the config lock. A file that cannot be read is never written over.
    pub fn edit(data_dir: &Path, f: impl FnOnce(&mut Choices)) -> Result<bool, String> {
        let _lock = ConfigLock::take(data_dir, std::time::Duration::from_secs(15))?;
        let old = Self::read(data_dir).map_err(|e| format!("{e}; nothing changed"))?;
        let mut new = old.clone();
        f(&mut new);
        if new != old {
            write_atomic(&Self::path(data_dir), &serde_json::to_string_pretty(&new).unwrap()).map_err(|e| e.to_string())?;
        }
        Ok(new != old)
    }
}

/// data/pressure.json, a file made by hand; none = the defaults. A bad one never stops the engine and never turns
/// anything on or off: `last` (the settings in use) stays, else the last good ones, with a warning that says so.
pub fn load_pressure(dir: &Path, last: Option<&crate::pressure::PressureCfg>) -> (crate::pressure::PressureCfg, Option<String>) {
    let read = |name: &str| -> Result<Option<crate::pressure::PressureCfg>, String> {
        let t = match fs::read_to_string(dir.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{name} could not be read: {e}")),
            Ok(t) => t,
        };
        let q = serde_json::from_str(crate::util::strip_bom(&t)).map_err(|e| format!("{name} is not valid: {e}"))?;
        let e = pressure_errors(&q);
        if e.is_empty() { Ok(Some(q)) } else { Err(format!("{name} is not valid: {}", e.join("; "))) }
    };
    match read("pressure.json") {
        Ok(q) => (q.unwrap_or_default(), None),
        Err(e) => match last.cloned().or_else(|| read(PRESSURE_GOOD).ok().flatten()) {
            Some(q) => (q, Some(format!("{e}; the settings from before are kept"))),
            None => (Default::default(), Some(format!("{e}; no earlier settings known, so the defaults are used"))),
        },
    }
}
/// The engine's copy of the last settings it read fine, for a start with a bad pressure.json.
const PRESSURE_GOOD: &str = "pressure.good.json";
pub fn keep_good_pressure(dir: &Path, q: &crate::pressure::PressureCfg) {
    let (p, t) = (dir.join(PRESSURE_GOOD), serde_json::to_string_pretty(q).unwrap());
    let old = fs::read_to_string(&p).ok();
    // nothing is written on a PC that never had its own settings
    if old.as_ref() != Some(&t) && (old.is_some() || *q != Default::default()) {
        let _ = write_atomic(&p, &t);
    }
}

/// One writer of the config at a time across processes (the app's edits are separate CLI runs):
/// held from the load to the write, so two edits at once never lose one. On Windows the lock is
/// an open handle no other process may share: a writer that is killed releases it at once (the
/// file it leaves is not a lock). Elsewhere a lock file older than `STALE_LOCK_SECS` is taken over.
pub struct ConfigLock(PathBuf, Option<fs::File>);
#[cfg(not(windows))]
const STALE_LOCK_SECS: u64 = 30;
impl ConfigLock {
    #[cfg(windows)]
    pub fn take(data_dir: &Path, wait: std::time::Duration) -> Result<ConfigLock, String> {
        use std::os::windows::fs::OpenOptionsExt;
        let p = data_dir.join("config.lock");
        let _ = fs::create_dir_all(data_dir);
        let t = std::time::Instant::now();
        loop {
            match fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(&p) {
                Ok(f) => return Ok(ConfigLock(p, Some(f))),
                // 32 = ERROR_SHARING_VIOLATION (another writer holds it), 5 = access denied (it is being deleted)
                Err(e) if matches!(e.raw_os_error(), Some(32) | Some(5)) => {
                    if t.elapsed() >= wait {
                        return Err(format!("{BUSY}another edit of the config is in progress; try again"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => return Err(format!("config lock {}: {e}", p.display())),
            }
        }
    }
    #[cfg(not(windows))]
    pub fn take(data_dir: &Path, wait: std::time::Duration) -> Result<ConfigLock, String> {
        let p = data_dir.join("config.lock");
        let _ = fs::create_dir_all(data_dir);
        let t = std::time::Instant::now();
        loop {
            match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(f) => return Ok(ConfigLock(p, Some(f))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let age = fs::metadata(&p).and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).map(|d| d.as_secs());
                    if age.is_some_and(|a| a >= STALE_LOCK_SECS) {
                        let _ = fs::remove_file(&p);
                        continue;
                    }
                    if t.elapsed() >= wait {
                        return Err(format!("{BUSY}another edit of the config is in progress; try again"));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(e) => return Err(format!("config lock {}: {e}", p.display())),
            }
        }
    }
}
impl Drop for ConfigLock {
    fn drop(&mut self) {
        // close first, then remove: a writer that opened it in between keeps it (the remove fails)
        drop(self.1.take());
        let _ = fs::remove_file(&self.0);
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct LearnerCfg {
    pub enabled: bool,
    pub keep_probability: f64,
    pub min_trials: u32,
    pub regression_share: f64,
    pub regression_margin: f64,
    pub half_life_days: f64,
    pub warmup_secs: u64,
    pub trials_per_session: u32,
    pub sub_window_secs: u64,
    pub sub_windows: u32,
    pub cooldown_hours: u64,
}
impl Default for LearnerCfg {
    fn default() -> Self {
        LearnerCfg {
            enabled: true,
            keep_probability: 0.9,
            min_trials: 5,
            regression_share: 0.2,
            regression_margin: 0.05,
            half_life_days: 30.0,
            warmup_secs: 120,
            trials_per_session: 1,
            sub_window_secs: 10,
            sub_windows: 6,
            cooldown_hours: 24,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct RestraintCfg {
    pub enabled: bool,
    pub total_cpu_pct: f64,
    pub proc_cpu_pct: f64,
    pub window: u32,
    pub share: f64,
    pub min_dwell_secs: u64,
    pub level: String,
}
impl Default for RestraintCfg {
    fn default() -> Self {
        RestraintCfg {
            enabled: true,
            total_cpu_pct: 85.0,
            proc_cpu_pct: 10.0,
            window: 10,
            share: 0.6,
            min_dwell_secs: 10,
            level: "light".into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct PowerCfg {
    pub enabled: bool,
    pub high_pct: f64,
    pub low_pct: f64,
    pub samples: u32,
    pub min_dwell_secs: u64,
}
impl Default for PowerCfg {
    fn default() -> Self {
        PowerCfg { enabled: true, high_pct: 50.0, low_pct: 10.0, samples: 5, min_dwell_secs: 5 }
    }
}

/// governor2 absorbed: same threshold (a process outside governor2's notGame set at 3D >= 3% = game), on by default (acts from day 1).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct HoldCfg {
    pub enabled: bool,
    pub gpu_3d_pct: f64,
    /// "Our jobs" (suspended while a game runs): governor2 root regexes over the COMMAND LINE,
    /// same user SID only, never exe names (see `job_root_error`). Default: none, so the hold
    /// touches nothing until you name your jobs. Hand edit only (the whole `hold` section is LOCKED for the LLM).
    /// A config that does not name it stays without it when Paceline writes the file: "never named" and
    /// "none wanted" ([]) are not the same to an older install (engine::keep_job_roots).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_roots: Option<Vec<String>>,
    // the keys below are written only when set, so the previous version still reads this file
    /// Command-line regexes: a process that matches one is no job root (it can still be a child of one).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<String>,
    /// Never paused by the busy-disk hold and the memory rule, with everything they start: exe names, or
    /// command-line regexes with a path in them. The game hold still covers them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exempt: Vec<String>,
    /// While this file exists your jobs are held as if a game ran. Full path; empty = none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pause_file: String,
    /// Paceline writes each pause of your jobs, and its end, into this text file for other tools (src/holdlog.rs). Full path; empty = none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub log_file: String,
    /// Also hold jobs that a claude.exe started (claude.exe itself never). Off: a whole Claude session is left out.
    #[serde(skip_serializing_if = "is_false")]
    pub claude_jobs: bool,
    /// Pause disk-heavy jobs while the disk is slow (jobs::DiskHold).
    #[serde(skip_serializing_if = "is_false")]
    pub disk: bool,
    /// The memory rule for your jobs (jobs::MemHold).
    #[serde(skip_serializing_if = "is_false")]
    pub memory: bool,
    /// Lowest CPU and disk priority for whole job trees, all the time (jobs::Low).
    #[serde(skip_serializing_if = "is_false")]
    pub low_priority: bool,
    /// Take the jobs the hold has paused out of RAM (src/unload.rs). On unless it says false.
    #[serde(skip_serializing_if = "is_true")]
    pub free_memory: bool,
}
impl HoldCfg {
    pub fn roots(&self) -> &[String] {
        self.job_roots.as_deref().unwrap_or_default()
    }
}
impl Default for HoldCfg {
    fn default() -> Self {
        HoldCfg { enabled: true, gpu_3d_pct: 3.0, job_roots: None, skip: vec![], exempt: vec![], pause_file: String::new(), log_file: String::new(), claude_jobs: false, disk: false, memory: false, low_priority: false, free_memory: true }
    }
}

/// The owner's games list (the app's Games view): "Always a game" and "Never a game" by exe name.
/// They win over game detection and the hold (collectors::GameOverrides).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields, default)]
pub struct GamesCfg {
    pub always: Vec<String>,
    pub never: Vec<String>,
}
impl GamesCfg {
    pub fn is_default(&self) -> bool {
        *self == GamesCfg::default()
    }
    /// Puts `exe` on one list ("always" or "never") and off the other; "auto" takes it off both.
    pub fn set(&mut self, exe: &str, how: &str) -> Result<(), String> {
        let exe = exe.trim();
        if exe.is_empty() || exe.contains(['\\', '/', '*', '?']) {
            return Err(format!("{exe:?}: an exe name such as game.exe"));
        }
        // the one "same exe" rule (collectors::same_exe), as GameOverrides::verdict reads the lists
        let same = |n: &String| crate::collectors::same_exe(n, exe);
        self.always.retain(|n| !same(n));
        self.never.retain(|n| !same(n));
        match how {
            "always" => self.always.push(exe.to_string()),
            "never" => self.never.push(exe.to_string()),
            "auto" => {}
            x => return Err(format!("{x}: always, never or auto")),
        }
        Ok(())
    }
}

/// The health report's window (shadow::promotion_conditions): every part acts from day 1
/// (shadow::mode_for), so this gates nothing. The old switches `live` and `auto_promote` went
/// with the gate. Every config.json and config backup the previous version
/// wrote carries them, so they are still read and dropped (`Dropped`): such a config loads,
/// nothing reads them, and the next write leaves them out.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct EnforceCfg {
    pub baseline_days: u32,
    /// Legacy `enforce.live`: read and dropped, never written.
    #[serde(rename = "live", skip_serializing)]
    pub legacy_live: Dropped,
    /// Legacy `enforce.auto_promote`: read and dropped, never written.
    #[serde(rename = "auto_promote", skip_serializing)]
    pub legacy_auto_promote: Dropped,
}
impl Default for EnforceCfg {
    fn default() -> Self {
        EnforceCfg { baseline_days: 7, legacy_live: Dropped, legacy_auto_promote: Dropped }
    }
}

/// A legacy config value that is accepted on load and dropped: any JSON value parses, every
/// two compare equal (a legacy key in the file never counts as an edit), and it is never written.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dropped;
impl PartialEq for Dropped {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl<'de> Deserialize<'de> for Dropped {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(d)?;
        Ok(Dropped)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct UpdateCfg {
    pub auto: bool,
    pub channel: String,
    pub repo: String,
    /// ed25519 public key (hex) that signs releases and priors packs.
    pub public_key: String,
    pub check_hours: u64,
}
impl Default for UpdateCfg {
    fn default() -> Self {
        UpdateCfg { auto: true, channel: "stable".into(), repo: "ikuyarihS/paceline".into(), public_key: String::new(), check_hours: 6 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct CollectiveCfg {
    pub download_packs: bool,
    pub upload: bool,
    pub pack_url: String,
}
impl Default for CollectiveCfg {
    fn default() -> Self {
        CollectiveCfg {
            download_packs: true,
            upload: false,
            pack_url: "https://github.com/ikuyarihS/paceline/releases/download/priors/priors.pack.json".into(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields, default)]
pub struct PresentMonCfg {
    /// Empty = <install root>/tools/PresentMon.exe.
    pub path: String,
    /// Empty = built-in arguments; `{pid}` is replaced by the game pid.
    pub args: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct ViewCfg {
    pub enabled: bool,
    pub port: u16,
}
impl Default for ViewCfg {
    fn default() -> Self {
        ViewCfg { enabled: true, port: 47610 }
    }
}

/// The hub's signal bus on 127.0.0.1 (src/app/bus.rs serves it; plugins publish and read there).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct BusCfg {
    pub port: u16,
}
impl Default for BusCfg {
    fn default() -> Self {
        BusCfg { port: 47611 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    #[serde(rename = "$schema")]
    pub schema: String,
    pub rules: Vec<Rule>,
    pub readonly: Vec<String>,
    pub exclusions: Vec<String>,
    pub learner: LearnerCfg,
    pub restraint: RestraintCfg,
    pub power: PowerCfg,
    pub hold: HoldCfg,
    // written only when set, so a config.json saved by this version stays readable by the
    // previous one (rollback, N-1) until the owner sets a games list (s14 n-1)
    #[serde(skip_serializing_if = "GamesCfg::is_default")]
    pub games: GamesCfg,
    /// Always written. A file without it is one from before 0.4.12, when it was on (MemoryCfg::before), or one made by hand
    /// on a new install, where it is off: `ConfigStore::parse_here` tells the two apart.
    #[serde(default = "crate::memory::MemoryCfg::before")]
    pub memory: crate::memory::MemoryCfg,
    /// Its own file, data/pressure.json (`ConfigStore::load`), never a key of config.json: 0.3.0 refuses an unknown key
    /// there and would not start after going back.
    #[serde(skip)]
    pub pressure: crate::pressure::PressureCfg,
    pub enforce: EnforceCfg,
    pub update: UpdateCfg,
    pub collective: CollectiveCfg,
    pub presentmon: PresentMonCfg,
    pub view: ViewCfg,
    pub bus: BusCfg,
}
impl Default for Config {
    fn default() -> Self {
        Config {
            schema: SCHEMA_ID.into(),
            rules: vec![],
            readonly: vec![],
            exclusions: vec![],
            learner: LearnerCfg::default(),
            restraint: RestraintCfg::default(),
            power: PowerCfg::default(),
            hold: HoldCfg::default(),
            games: GamesCfg::default(),
            memory: crate::memory::MemoryCfg::default(),
            pressure: Default::default(),
            enforce: EnforceCfg::default(),
            update: UpdateCfg::default(),
            collective: CollectiveCfg::default(),
            presentmon: PresentMonCfg::default(),
            view: ViewCfg::default(),
            bus: BusCfg::default(),
        }
    }
}

/// Case-insensitive glob with `*` and `?`.
pub fn name_matches(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let n: Vec<char> = name.to_ascii_lowercase().chars().collect();
    let (mut i, mut j, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

pub fn valid_cpu_set(s: &str) -> bool {
    if ROLES.contains(&s) {
        return true;
    }
    match s.strip_prefix("LIST:") {
        Some(l) => !l.is_empty() && l.split(',').all(|x| x.trim().parse::<u32>().map(|v| v < 1024).unwrap_or(false)),
        None => false,
    }
}

fn range(e: &mut Vec<String>, name: &str, v: f64, lo: f64, hi: f64) {
    if !(v >= lo && v <= hi) {
        e.push(format!("{name} = {v} is outside the engine cap {lo}..{hi}"));
    }
}

/// Every error in a config. Empty = valid.
fn pressure_errors(q: &crate::pressure::PressureCfg) -> Vec<String> {
    let mut e = Vec::new();
    range(&mut e, "pressure.disk_wait_ms", q.disk_wait_ms, 5.0, 5000.0);
    range(&mut e, "pressure.disk_queue", q.disk_queue, 1.0, 1000.0);
    range(&mut e, "pressure.free_ram_pct", q.free_ram_pct, 1.0, 50.0);
    range(&mut e, "pressure.pageins_per_sec", q.pageins_per_sec, 50.0, 1_000_000.0);
    range(&mut e, "pressure.group_cpu_pct", q.group_cpu_pct, 1.0, 100.0);
    range(&mut e, "pressure.pause_after_secs", q.pause_after_secs as f64, 5.0, 600.0);
    range(&mut e, "pressure.reserve_cores", q.reserve_cores as f64, 1.0, 16.0);
    if !["auto", "on", "off"].contains(&q.steer.as_str()) {
        e.push(format!("pressure.steer '{}' (allowed: auto, on, off)", q.steer));
    }
    e
}
pub fn validate(c: &Config) -> Vec<String> {
    let mut e = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, r) in c.rules.iter().enumerate() {
        let at = format!("rules[{i}] '{}'", r.name);
        if r.name.trim().is_empty() {
            e.push(format!("{at}: name is empty"));
        }
        if !seen.insert(r.name.to_ascii_lowercase()) {
            e.push(format!("{at}: duplicate rule name"));
        }
        // hard limit: protected system and anti-cheat processes are read-only, so no rule may name them
        if let Some(why) = crate::safety::readonly_reason(r.name.trim(), &[]) {
            e.push(format!("{at}: {why}; rules cannot target it"));
        }
        if let Some(p) = &r.priority {
            if let Err(x) = Priority::parse(p) {
                e.push(format!("{at}: {x}"));
            }
        }
        if let Some(p) = &r.io_priority {
            if let Err(x) = IoPriority::parse(p) {
                e.push(format!("{at}: {x}"));
            }
        }
        if let Some(s) = &r.cpu_set {
            if !valid_cpu_set(s) {
                e.push(format!("{at}: cpu_set '{s}' is not a role ({}) or LIST:n,n", ROLES.join(", ")));
            }
        }
        if let Some(p) = &r.power_plan {
            if p != "balanced" && p != "high_performance" {
                e.push(format!("{at}: power_plan '{p}' (allowed: balanced, high_performance)"));
            }
        }

        if let Some(a) = &r.action {
            if a != "terminate" && a != "restart" {
                e.push(format!("{at}: action '{a}' (allowed: terminate, restart)"));
            }
        }
    }
    let l = &c.learner;
    range(&mut e, "learner.keep_probability", l.keep_probability, 0.8, 0.99);
    range(&mut e, "learner.min_trials", l.min_trials as f64, 3.0, 50.0);
    range(&mut e, "learner.regression_share", l.regression_share, 0.05, 0.5);
    range(&mut e, "learner.regression_margin", l.regression_margin, 0.01, 0.2);
    range(&mut e, "learner.half_life_days", l.half_life_days, 1.0, 365.0);
    range(&mut e, "learner.warmup_secs", l.warmup_secs as f64, 60.0, 3600.0);
    range(&mut e, "learner.trials_per_session", l.trials_per_session as f64, 1.0, 3.0);
    range(&mut e, "learner.sub_window_secs", l.sub_window_secs as f64, 5.0, 120.0);
    range(&mut e, "learner.sub_windows", l.sub_windows as f64, 3.0, 30.0);
    range(&mut e, "learner.cooldown_hours", l.cooldown_hours as f64, 1.0, 720.0);
    let r = &c.restraint;
    range(&mut e, "restraint.total_cpu_pct", r.total_cpu_pct, 50.0, 100.0);
    range(&mut e, "restraint.proc_cpu_pct", r.proc_cpu_pct, 1.0, 100.0);
    range(&mut e, "restraint.window", r.window as f64, 3.0, 120.0);
    range(&mut e, "restraint.share", r.share, 0.1, 1.0);
    range(&mut e, "restraint.min_dwell_secs", r.min_dwell_secs as f64, 5.0, 3600.0);
    if r.level != "light" && r.level != "full" {
        e.push(format!("restraint.level '{}' (allowed: light, full)", r.level));
    }
    let p = &c.power;
    range(&mut e, "power.high_pct", p.high_pct, 1.0, 100.0);
    range(&mut e, "power.low_pct", p.low_pct, 0.0, 99.0);
    if p.low_pct >= p.high_pct {
        e.push("power.low_pct must be below power.high_pct (hysteresis)".into());
    }
    range(&mut e, "power.samples", p.samples as f64, 1.0, 60.0);
    range(&mut e, "power.min_dwell_secs", p.min_dwell_secs as f64, 1.0, 3600.0);
    range(&mut e, "hold.gpu_3d_pct", c.hold.gpu_3d_pct, 0.5, 50.0);
    for (i, r) in c.hold.roots().iter().enumerate() {
        if let Some(why) = job_root_error(r) {
            e.push(format!("hold.job_roots[{i}] '{r}': {why}"));
        }
    }
    for (key, list, any_regex) in [("skip", &c.hold.skip, true), ("exempt", &c.hold.exempt, false)] {
        for (i, x) in list.iter().enumerate() {
            let regex = any_regex || x.contains(['/', '\\']);
            if x.trim().is_empty() {
                e.push(format!("hold.{key}[{i}] is empty"));
            } else if let Some(why) = regex.then(|| regex::Regex::new(x).err()).flatten() {
                e.push(format!("hold.{key}[{i}] '{x}': not a valid regex: {why}"));
            }
        }
    }
    for (key, file) in [("pause_file", &c.hold.pause_file), ("log_file", &c.hold.log_file)] {
        if !file.is_empty() && !Path::new(file).is_absolute() {
            e.push(format!("hold.{key} '{file}' must be a full path"));
        }
    }
    e.extend(pressure_errors(&c.pressure));
    range(&mut e, "enforce.baseline_days", c.enforce.baseline_days as f64, 1.0, 90.0);
    if c.update.channel != "stable" && c.update.channel != "beta" {
        e.push(format!("update.channel '{}' (allowed: stable, beta)", c.update.channel));
    }
    if !c.update.public_key.is_empty() && crate::util::unhex(&c.update.public_key).map(|k| k.len()) != Ok(32) {
        e.push("update.public_key must be 64 hex chars (ed25519)".into());
    }
    range(&mut e, "update.check_hours", c.update.check_hours as f64, 1.0, 168.0);
    if c.bus.port < 1024 || c.bus.port == c.view.port {
        e.push("bus.port must be 1024..65535 and differ from view.port".into());
    }
    if c.view.port < 1024 {
        e.push("view.port must be 1024..65535".into());
    }
    e
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    User,
    Llm,
    Import,
}

#[cfg(test)]
mod round1_tests {
    use super::*;

    /// Existing settings stay: a config.json that does not name the cleaner keeps it on, a new install has it off, and both
    /// say so in the file from the next write on.
    #[test]
    fn the_memory_cleaner_is_off_only_for_a_new_install() {
        let store = |name: &str, state: Option<&str>, cfg: Option<&str>| {
            let d = crate::util::test_dir(&format!("cleaner-{name}"));
            for (f, t) in [("state.json", state), ("config.json", cfg)] {
                t.iter().for_each(|t| fs::write(d.join(f), t).unwrap());
            }
            ConfigStore::new(&d)
        };
        let on = |s: &ConfigStore| s.load().unwrap().memory.enabled;
        assert!(!on(&store("new", None, None)));
        assert!(!on(&store("new-ran", Some(r#"{"cleaner_starts_off":true}"#), None)));
        assert!(on(&store("old-no-config", Some(r#"{"first_seen":5}"#), None)));
        assert!(on(&store("old", Some("{}"), Some("{}"))));
        // a config.json made by hand on a new install, before or after its first start; some keys of the part are no switch
        let ran = Some(r#"{"cleaner_starts_off":true}"#);
        for (i, text) in [r#"{"hold":{"disk":true}}"#, "\u{feff}{}", r#"{"memory":{"poll_secs":9}}"#].into_iter().enumerate() {
            assert!(!on(&store(&format!("hand-{i}"), ran, Some(text))) && !on(&store(&format!("hand-first-{i}"), None, Some(text))), "{text}");
            assert!(on(&store(&format!("old-hand-{i}"), Some("{}"), Some(text))), "{text}");
        }
        assert!(on(&store("hand-on", ran, Some(r#"{"memory":{"enabled":true}}"#))));
        for (state, want) in [(ran, false), (Some("{}"), true)] {
            let mut s = store(&format!("part-{want}"), state, Some("{}"));
            s.apply(r#"{"memory":{"poll_secs":9}}"#, Source::Llm, false).unwrap();
            assert_eq!((on(&s), s.load().unwrap().memory.poll_secs), (want, 9));
            fs::write(s.backups().pop().unwrap(), "{}").unwrap();
            s.rollback().unwrap();
            assert_eq!(on(&s), want, "a backup that does not name it");
        }
        let off = store("old-off", Some("{}"), Some(r#"{"memory":{"enabled":false}}"#));
        assert!(!on(&off));
        // any later edit keeps each as it is, also one that does not speak of it
        for (mut s, want) in [(store("e1", None, None), false), (store("e2", Some("{}"), Some("{}")), true), (off, false)] {
            s.apply(r#"{"exclusions":["a.exe"]}"#, Source::Llm, false).unwrap();
            assert_eq!(on(&s), want);
            assert!(fs::read_to_string(s.path()).unwrap().contains("\"memory\""));
        }
    }
    #[test]
    fn choices_are_read_checked_and_never_guessed() {
        let d = crate::util::test_dir("choices");
        assert_eq!(Choices::load_checked(&d, None), (Choices::default(), None));
        assert!(Choices::default().start_limit && Choices::default().start_wait_secs == 45);
        assert!(Choices::edit(&d, |c| c.start_limit = false).unwrap() && !Choices::edit(&d, |c| c.start_limit = false).unwrap());
        assert!(!Choices::read(&d).unwrap().start_limit);
        for bad in ["{", r#"{"start_wait_secs": 600}"#, r#"{"start_test_minutes": 1}"#] {
            fs::write(Choices::path(&d), bad).unwrap();
            let last = Choices { start_wait_secs: 30, ..Default::default() };
            let (c, w) = Choices::load_checked(&d, Some(&last));
            assert!(c == last && w.is_some());
            assert!(!Choices::load_checked(&d, None).0.start_limit, "not known: nothing waits");
            assert!(Choices::edit(&d, |c| c.start_limit = true).is_err() && fs::read_to_string(Choices::path(&d)).unwrap() == bad);
        }
        // the test leaves the switch as it is, ends by itself, and the switch ends it
        for on in [true, false] {
            let mut c = Choices { start_limit: on, ..Default::default() };
            c.set_test(30, 1_000);
            assert!(c.start_limit == on && c.limits(2_000) && c.test_minutes(2_000) == 30);
            let end = 1_000 + 7 * 86_400;
            assert!(c.test_minutes(end - 1) == 30 && c.test_minutes(end) == 0 && c.limits(end) == on);
            c.set_test(0, 3_000);
            assert_eq!(c, Choices { start_limit: on, ..Default::default() });
            c.set_test(30, 1_000);
            c.set_limit(!on);
            assert_eq!(c, Choices { start_limit: !on, ..Default::default() });
        }
        assert_eq!(Choices { start_test_minutes: 30, ..Default::default() }.test_minutes(1), 0, "no end known: no test");
        // a later version's key is no error, so going back works
        fs::write(Choices::path(&d), r#"{"start_limit": true, "newer": 5}"#).unwrap();
        assert!(Choices::read(&d).unwrap().start_limit);
        let schema: Value = serde_json::from_str(include_str!("../schema/choices.schema.json")).unwrap();
        for k in serde_json::to_value(Choices::default()).unwrap().as_object().unwrap().keys() {
            assert!(schema["properties"].get(k).is_some(), "schema lacks '{k}'");
        }
    }

    /// a config.json saved by Notepad with a UTF-8 BOM is the same config
    #[test]
    fn a_bom_config_parses() {
        let c = parse_unvalidated("\u{feff}{\"view\":{\"port\":47613}}").expect("BOM config parses");
        assert_eq!(c.view.port, 47613);
        assert_eq!(crate::util::strip_bom("\u{feff}x"), "x");
        assert_eq!(crate::util::strip_bom("x\u{feff}"), "x\u{feff}", "only a leading BOM");
    }
    /// A job root names jobs by a path; one that also takes our own tools (a whole Claude* folder, or the
    /// folder under it with the tools) is refused. The real folders of a PC, on any drive, are fine: an
    /// invalid root stops the engine at start.
    #[test]
    fn a_job_root_may_name_the_real_folders() {
        let sep = r"[\\/]";
        for ok in [r"programs[\\/](job-A|job-B)", r"Projects[\\/]nightly", r"tools[\\/]backup\.ps1", r"build[0-9]*\.sh|[a-z]:[\/\\]Claude\w*[\/\\]work[\/\\]run2|[a-z]:[\/]Claude\w*[\/]tmp[\/]z"] {
            assert_eq!(job_root_error(ok), None, "{ok}");
        }
        for dir in ["ClaudeWork", "claude_7", "ClaudeJobs"] {
            for drive in ["", "D:/", "E:/"] {
                for job in ["work/run2", "work/run20261220", "tmp/", "tmp/z", "work/bench/", "work/programs/job-A"] {
                    let r = format!("{drive}{dir}/{job}").replace('/', sep);
                    assert_eq!(job_root_error(&r), None, "{r}");
                }
                for broad in ["", "work", "work/", "work/programs/"] {
                    let r = format!("{drive}{dir}/{broad}").replace('/', sep);
                    assert!(job_root_error(&r).is_some_and(|w| w.contains("not our jobs")), "{r}");
                }
            }
        }
        for r in ["E:/", "C:/", "D:/Apps"] {
            assert!(job_root_error(&r.replace('/', sep)).is_some(), "{r}");
        }
    }

    #[test]
    fn job_roots_reject_wildcards_and_bare_exe_names() {
        for bad in ["*", "*.exe", r"jobs[\\/]\*", r"programs[\\/]x|*", "node.exe", "node", r"node\.exe", ".*", "", "/", r"C:\\", r".+[\\/].+", r"D:[\\/].*", r"programs[\\/](unclosed"] {
            let mut c = Config::default();
            c.hold.job_roots = Some(vec![bad.to_string()]);
            assert!(validate(&c).iter().any(|x| x.contains("hold.job_roots[0]")), "'{bad}' must be refused");
        }
        let mut ok = Config::default();
        ok.hold.job_roots = Some(vec![r"programs[\\/](job-A|job-B)".into()]);
        assert!(validate(&ok).is_empty(), "{:?}", validate(&ok));
    }

    #[test]
    fn the_default_names_no_jobs() {
        let c = Config::default();
        assert!(c.hold.roots().is_empty(), "{:?}", c.hold.job_roots);
        assert!(c.hold.enabled, "on by default: the game hold acts from day 1");
        assert!(validate(&c).is_empty(), "{:?}", validate(&c));
    }

    /// The new keys are off or empty by default and then not written (the previous version refuses an unknown key);
    /// set, they are read back, checked, and locked for the LLM with the rest of the section.
    #[test]
    fn the_job_holds_are_off_by_default_and_checked() {
        let d = Config::default();
        let t = serde_json::to_value(&d).unwrap()["hold"].clone();
        assert_eq!(t, serde_json::json!({"enabled": true, "gpu_3d_pct": 3.0}));
        let text = r#"{"hold":{"skip":["watch\\.sh"],"exempt":["mongod.exe","bench[\\\\/]run-"],"pause_file":"C:\\Apps\\PAUSE","log_file":"C:\\Apps\\holds.log","claude_jobs":true,"disk":true,"memory":true,"low_priority":true}}"#;
        let c = parse(text).unwrap();
        assert!(c.hold.disk && c.hold.memory && c.hold.low_priority && c.hold.claude_jobs && c.hold.exempt.len() == 2);
        // free_memory: a config from before 0.4.15 has it on and is written back without it, so that version still reads it
        assert!(c.hold.free_memory && parse("{}").unwrap().hold.free_memory && !serde_json::to_string(&c).unwrap().contains("free_memory"));
        let off = parse(r#"{"hold":{"free_memory":false}}"#).unwrap();
        assert!(!off.hold.free_memory && serde_json::to_string(&off).unwrap().contains(r#""free_memory":false"#));
        assert_eq!(parse(&serde_json::to_string(&c).unwrap()).unwrap(), c);
        assert!(validate_edit(&d, &c, Source::Llm).iter().any(|x| x.contains("cannot edit 'hold'")));
        for bad in [r#"{"skip":["("]}"#, r#"{"skip":[""]}"#, r#"{"exempt":["a/("]}"#, r#"{"exempt":[" "]}"#, r#"{"pause_file":"PAUSE"}"#, r#"{"log_file":"holds.log"}"#] {
            assert!(parse(&format!("{{\"hold\":{bad}}}")).is_err(), "{bad}");
        }
        let schema: Value = serde_json::from_str(SCHEMA_TEXT).unwrap();
        for k in serde_json::to_value(&c).unwrap()["hold"].as_object().unwrap().keys() {
            assert!(schema["properties"]["hold"]["properties"].get(k).is_some(), "schema lacks hold.{k}");
        }
    }

    #[test]
    fn llm_cannot_enable_the_hold_or_edit_job_roots() {
        let old = Config { hold: HoldCfg { enabled: false, ..HoldCfg::default() }, ..Config::default() };
        let mut on = old.clone();
        on.hold.enabled = true;
        assert!(validate_edit(&old, &on, Source::Llm).iter().any(|x| x.contains("cannot edit 'hold'")));
        let mut off = Config::default();
        off.hold.enabled = false;
        assert!(validate_edit(&Config::default(), &off, Source::Llm).iter().any(|x| x.contains("cannot edit 'hold'")), "nor switch it off");
        assert!(validate_edit(&old, &on, Source::Llm).iter().any(|x| x.contains("cannot edit 'hold'")));
        let mut roots = old.clone();
        roots.hold.job_roots = Some(vec![r"programs[\\/]job-A".into()]);
        assert!(validate_edit(&old, &roots, Source::Llm).iter().any(|x| x.contains("cannot edit 'hold'")));
        assert!(validate_edit(&old, &roots, Source::Import).is_empty(), "a hand/import edit may set it");
    }

    #[test]
    fn rollback_restores_the_newest_of_several_backups() {
        let d = crate::util::test_dir("rollback-many");
        let mut s = ConfigStore::new(&d);
        let mk = |n: &str| {
            let mut c = Config::default();
            c.rules.push(Rule { name: n.into(), priority: Some("above_normal".into()), ..Default::default() });
            c
        };
        for n in ["a.exe", "b.exe", "c.exe", "d.exe"] {
            s.apply(&serde_json::to_string_pretty(&mk(n)).unwrap(), Source::Import, false).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        assert!(s.backups().len() >= 3, "{:?}", s.backups());
        s.rollback().unwrap();
        assert_eq!(s.load().unwrap(), mk("c.exe"), "rollback restores the newest backup");
        s.rollback().unwrap();
        assert_eq!(s.load().unwrap(), mk("b.exe"));
    }
}

/// `validate` plus the edit limits of the source (the LLM cannot touch locked sections,
/// terminate/restart actions or remove read-only names).
pub fn validate_edit(old: &Config, new: &Config, src: Source) -> Vec<String> {
    let mut e = validate(new);
    if src == Source::Llm {
        let (o, n) = (serde_json::to_value(old).unwrap(), serde_json::to_value(new).unwrap());
        for k in LOCKED {
            if o.get(k) != n.get(k) {
                e.push(format!("the LLM cannot edit '{k}' (locked: safety switches, update settings, collective consent, the governor2 hold)"));
            }
        }
        let action_of = |c: &Config, name: &str| {
            c.rules.iter().find(|x| x.name.eq_ignore_ascii_case(name)).and_then(|x| x.action.clone())
        };
        for r in new.rules.iter().chain(old.rules.iter()) {
            if action_of(old, &r.name) != action_of(new, &r.name) {
                e.push(format!("the LLM cannot add, change or remove terminate/restart actions (rule '{}')", r.name));
                break;
            }
        }
        for x in &old.readonly {
            if !new.readonly.iter().any(|y| y.eq_ignore_ascii_case(x)) {
                e.push(format!("the LLM cannot remove read-only entry '{x}'"));
            }
        }
        // background calming acts from day 1, so it stays mild: only a hand edit makes it full
        if new.restraint.level == "full" && old.restraint.level != "full" {
            e.push("the LLM cannot set restraint.level to 'full' (background calming stays light unless you edit it by hand)".into());
        }
    }
    e
}

pub fn parse_unvalidated(text: &str) -> Result<Config, Vec<String>> {
    // a hand edit in Notepad may start the file with a UTF-8 BOM
    serde_json::from_str(crate::util::strip_bom(text)).map_err(|x| vec![format!("config is not valid: {x}")])
}

pub fn parse(text: &str) -> Result<Config, Vec<String>> {
    let c = parse_unvalidated(text)?;
    let e = validate(&c);
    if e.is_empty() {
        Ok(c)
    } else {
        Err(e)
    }
}

fn flatten(prefix: &str, v: &Value, out: &mut BTreeMap<String, String>) {
    match v {
        Value::Object(m) => {
            if m.is_empty() {
                out.insert(prefix.into(), "{}".into());
            }
            for (k, x) in m {
                let p = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(&p, x, out);
            }
        }
        Value::Array(a) => {
            if a.is_empty() {
                out.insert(prefix.into(), "[]".into());
            }
            for (i, x) in a.iter().enumerate() {
                flatten(&format!("{prefix}[{i}]"), x, out);
            }
        }
        _ => {
            out.insert(prefix.into(), v.to_string());
        }
    }
}

/// Line diff by JSON path: `+ path: v`, `- path: v`, `~ path: old -> new`.
pub fn diff(old: &Config, new: &Config) -> Vec<String> {
    let (mut a, mut b) = (BTreeMap::new(), BTreeMap::new());
    flatten("", &serde_json::to_value(old).unwrap(), &mut a);
    flatten("", &serde_json::to_value(new).unwrap(), &mut b);
    let mut out = Vec::new();
    for (k, v) in &a {
        match b.get(k) {
            None => out.push(format!("- {k}: {v}")),
            Some(w) if w != v => out.push(format!("~ {k}: {v} -> {w}")),
            _ => {}
        }
    }
    for (k, w) in &b {
        if !a.contains_key(k) {
            out.push(format!("+ {k}: {w}"));
        }
    }
    out
}

pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    // on the disk before the rename: a power cut leaves the old file or the new one, never an empty one
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)
}

/// The start of every error that means "another program has a config file in use; the same step works later".
pub const BUSY: &str = "busy: ";
fn busy(p: &Path, e: std::io::Error) -> String {
    format!("{BUSY}{} is in use by another program ({e}); try again", p.display())
}
/// A file step another program blocks for a moment (a scanner, an editor, a backup tool): tried for up to 2 s.
fn retry<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut n = 0;
    loop {
        match f() {
            Err(e) if n < 40 && e.kind() != std::io::ErrorKind::NotFound => {
                n += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            r => return r,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApplyReport {
    pub diff: Vec<String>,
    pub applied: bool,
    pub backup: Option<PathBuf>,
}

/// config.json plus a stack of backups; apply = validate, diff, backup, write. The engine keeps
/// an applied change on probation and calls `rollback()` when p99 regresses (engine.rs);
/// `judge_probation` is the same decision as a unit-testable helper.
pub struct ConfigStore {
    pub dir: PathBuf,
    pub probation: Option<PathBuf>,
    /// The config lock, when this store holds it across several steps (an owner edit: load, edit, write).
    held: Option<ConfigLock>,
}

/// How long a write waits for another writer of the config (the app's edit, an MCP call, the engine's rollback).
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// An engine from before 0.4.12 ran here (its state.json does not say otherwise), when the memory cleaner was on by default.
fn old_install(dir: &Path) -> bool {
    let Ok(t) = fs::read_to_string(dir.join("state.json")) else { return false };
    serde_json::from_str::<Value>(&t).map_or(true, |v| v["cleaner_starts_off"] != true)
}

/// The text says itself whether the memory cleaner is on.
fn names_cleaner(text: &str) -> bool {
    serde_json::from_str::<Value>(crate::util::strip_bom(text)).is_ok_and(|v| v["memory"].get("enabled").is_some())
}

impl ConfigStore {
    /// A config text of this install: where it does not say whether the memory cleaner is on, the install does.
    fn parse_here(&self, text: &str) -> Result<Config, Vec<String>> {
        let mut c = parse(text)?;
        if !names_cleaner(text) {
            c.memory.enabled = old_install(&self.dir);
        }
        Ok(c)
    }
    pub fn new(dir: &Path) -> Self {
        ConfigStore { dir: dir.to_path_buf(), probation: None, held: None }
    }
    /// Takes the config lock for this store's lifetime (load, edit and write as one step), and finishes or drops
    /// what a killed owner edit left (`recover`).
    pub fn hold_lock(&mut self, wait: std::time::Duration) -> Result<(), String> {
        if self.held.is_none() {
            self.held = Some(ConfigLock::take(&self.dir, wait)?);
        }
        self.recover()
    }
    /// Every write of the config (apply, rollback, the owner's edit) runs under the lock: the one this store holds,
    /// or one taken for that write.
    fn guard(&self) -> Result<Option<ConfigLock>, String> {
        if self.held.is_some() {
            Ok(None)
        } else {
            ConfigLock::take(&self.dir, LOCK_WAIT).map(Some)
        }
    }
    fn pending(&self) -> PathBuf {
        self.backup_dir().join("rebase.pending")
    }
    /// Set once the owner edit's config.json is written: from then on its staged backups must go in.
    fn committing(&self) -> PathBuf {
        self.backup_dir().join("rebase.commit")
    }
    fn staged(backup: &Path) -> PathBuf {
        backup.with_extension("json.rebase")
    }
    /// Finishes what an owner edit left: its new backups (`*.json.rebase`) go in when its config.json write
    /// happened (`rebase.commit`, or config.json is the text `rebase.pending` names), else they are dropped. So a
    /// rollback never brings back an edit the app reported as failed, and never loses one that was saved. Runs
    /// under the lock, first in every write. A backup another program holds open is retried; when it stays held the
    /// markers stay too and this returns an error, so no write (a rollback above all) runs on half-updated backups.
    pub fn recover(&self) -> Result<(), String> {
        let decided = self.committing().exists();
        let want = fs::read_to_string(self.pending()).ok();
        let commit = decided || (want.is_some() && fs::read_to_string(self.path()).ok() == want);
        if commit && !decided {
            // record the decision before the first rename: a later hand edit of config.json cannot undo it
            retry(|| fs::write(self.committing(), b"")).map_err(|e| busy(&self.committing(), e))?;
        }
        let mut left = Vec::new();
        for e in fs::read_dir(self.backup_dir()).into_iter().flatten().flatten() {
            let p = e.path();
            if !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".json.rebase")) {
                continue;
            }
            let b = p.with_extension("");
            let r = if commit && b.exists() { retry(|| fs::rename(&p, &b)) } else { retry(|| fs::remove_file(&p)) };
            if let Err(e) = r {
                left.push(busy(&b, e));
            }
        }
        if let Some(e) = left.into_iter().next() {
            return Err(e);
        }
        for m in [self.pending(), self.committing()] {
            match retry(|| fs::remove_file(&m)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(busy(&m, e)),
                _ => {}
            }
        }
        Ok(())
    }
    pub fn path(&self) -> PathBuf {
        self.dir.join("config.json")
    }
    fn backup_dir(&self) -> PathBuf {
        self.dir.join("config-backups")
    }
    /// Backups of the owner's own edits (`apply_owner`): kept for a hand restore, but never listed
    /// by `backups()`, so the engine starts no probation on them and `rollback()` never pops one.
    pub fn owner_backup_dir(&self) -> PathBuf {
        self.backup_dir().join("owner")
    }
    pub fn backups(&self) -> Vec<PathBuf> {
        Self::backups_in(&self.backup_dir())
    }
    pub fn owner_backups(&self) -> Vec<PathBuf> {
        Self::backups_in(&self.owner_backup_dir())
    }
    fn backups_in(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(dir)
            .map(|r| r.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        v.retain(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            n.starts_with("config-") && n.ends_with(".json")
        });
        v.sort();
        v
    }
    pub fn load(&self) -> Result<Config, Vec<String>> {
        let p = self.path();
        let mut c = if p.exists() {
            self.parse_here(&fs::read_to_string(&p).map_err(|x| vec![x.to_string()])?)?
        } else if old_install(&self.dir) {
            Config { memory: crate::memory::MemoryCfg::before(), ..Default::default() }
        } else {
            Config::default()
        };
        c.pressure = load_pressure(&self.dir, None).0;
        let e = validate(&c);
        if e.is_empty() { Ok(c) } else { Err(e) }
    }
    pub fn apply(&mut self, text: &str, src: Source, dry_run: bool) -> Result<ApplyReport, Vec<String>> {
        if dry_run {
            return self.apply_inner(text, src, true, false);
        }
        let _g = self.guard().map_err(|e| vec![e])?;
        self.recover().map_err(|e| vec![e])?;
        self.apply_inner(text, src, false, false)
    }
    /// The owner's own edit (the app's Your rules page, its ini import): the same validated path
    /// and a backup, but in `owner_backup_dir()`, never on probation: a later p99 regression never
    /// undoes the owner's rule (engine::new_apply_since reads `backups()` only).
    pub fn apply_owner(&mut self, text: &str, src: Source) -> Result<ApplyReport, Vec<String>> {
        let _g = self.guard().map_err(|e| vec![e])?;
        self.recover().map_err(|e| vec![e])?;
        self.apply_inner(text, src, false, true)
    }
    /// The owner's edit `new`, and the same edit in every backup a rollback restores (`replay` gives a backup with
    /// the edit in it), as one step: a rollback undoes the MCP apply or import it pops, never the owner's later edit.
    /// The new backups are staged (`*.json.rebase`, the old file time kept, so no probation starts), then
    /// `rebase.pending` names the config text the edit writes, then config.json is written, then the staged backups
    /// go in. Killed at any point, `recover` keeps the edit everywhere or nowhere.
    pub fn apply_owner_rebased(&mut self, new: &Config, src: Source, replay: &dyn Fn(&Config) -> Config) -> Result<ApplyReport, Vec<String>> {
        let _g = self.guard().map_err(|e| vec![e])?;
        self.recover().map_err(|e| vec![e])?;
        let text = serde_json::to_string_pretty(new).unwrap();
        let check = self.apply_inner(&text, src, true, true)?;
        if check.diff.is_empty() {
            return Ok(check);
        }
        let io = |x: std::io::Error| vec![x.to_string()];
        let mut staged = Vec::new();
        for b in self.backups() {
            // a backup that cannot be read now would keep the old rules and a rollback to it would drop this edit:
            // the edit stops, nothing written (a backup that is not a valid config is never restored: skipped)
            let t = match retry(|| fs::read_to_string(&b)) {
                Ok(t) => t,
                Err(e) => {
                    self.drop_staged(&staged);
                    return Err(vec![busy(&b, e)]);
                }
            };
            let Ok(old) = self.parse_here(&t) else { continue };
            let r = replay(&old);
            if r == old {
                continue;
            }
            if let Some(e) = validate(&r).into_iter().next() {
                self.drop_staged(&staged);
                return Err(vec![format!("{}: this change cannot be carried into that backup: {e}", b.display())]);
            }
            let s = Self::staged(&b);
            staged.push((s.clone(), b.clone()));
            // the staged backup keeps the old file time, so the engine starts no probation on it
            let wrote = write_atomic(&s, &serde_json::to_string_pretty(&r).unwrap())
                .and_then(|_| fs::metadata(&b).and_then(|m| m.modified()))
                .and_then(|t| fs::File::options().write(true).open(&s).and_then(|h| h.set_modified(t)));
            if let Err(e) = wrote {
                self.drop_staged(&staged);
                return Err(io(e));
            }
        }
        let parsed = parse_unvalidated(&text)?;
        if let Err(e) = write_atomic(&self.pending(), &serde_json::to_string_pretty(&parsed).unwrap()) {
            self.drop_staged(&staged);
            return Err(io(e));
        }
        match self.apply_inner(&text, src, false, true) {
            Ok(rep) => {
                // config.json holds the edit: the staged backups go in. One another program holds open is retried;
                // if it stays held, the markers stay and the next write finishes the step first (`recover`)
                if let Err(e) = self.recover() {
                    eprintln!("saved; one backup is in use by another program, its update finishes on the next config change: {e}");
                }
                Ok(rep)
            }
            Err(e) => {
                self.drop_staged(&staged);
                Err(e)
            }
        }
    }
    fn drop_staged(&self, staged: &[(PathBuf, PathBuf)]) {
        for (s, _) in staged {
            let _ = fs::remove_file(s);
        }
        let _ = fs::remove_file(self.pending());
    }
    fn apply_inner(&mut self, text: &str, src: Source, dry_run: bool, owner: bool) -> Result<ApplyReport, Vec<String>> {
        let mut new = parse_unvalidated(text)?;
        let old = self.load().unwrap_or_default();
        // an edit that does not speak of the memory cleaner does not switch it on
        if serde_json::from_str::<Value>(crate::util::strip_bom(text)).is_ok_and(|v| v.get("memory").is_none()) {
            new.memory = old.memory.clone();
        } else if !names_cleaner(text) {
            new.memory.enabled = old.memory.enabled;
        }
        let errs = validate_edit(&old, &new, src);
        if !errs.is_empty() {
            return Err(errs);
        }
        let d = diff(&old, &new);
        if dry_run || d.is_empty() {
            return Ok(ApplyReport { diff: d, applied: false, backup: None });
        }
        let dir = if owner { self.owner_backup_dir() } else { self.backup_dir() };
        let seq = Self::backups_in(&dir)
            .last()
            .and_then(|p| p.file_stem()?.to_str()?.strip_prefix("config-")?.parse::<u64>().ok())
            .unwrap_or(0)
            + 1;
        let backup = dir.join(format!("config-{seq:06}.json"));
        let io = |x: std::io::Error| vec![x.to_string()];
        write_atomic(&backup, &serde_json::to_string_pretty(&old).unwrap()).map_err(io)?;
        write_atomic(&self.path(), &serde_json::to_string_pretty(&new).unwrap()).map_err(io)?;
        let all = Self::backups_in(&dir);
        if all.len() > KEEP_BACKUPS {
            for p in &all[..all.len() - KEEP_BACKUPS] {
                let _ = fs::remove_file(p);
            }
        }
        self.probation = (!owner).then(|| backup.clone());
        Ok(ApplyReport { diff: d, applied: true, backup: Some(backup) })
    }
    /// Restore the newest backup (pops it). Returns the diff it undid.
    pub fn rollback(&mut self) -> Result<Vec<String>, String> {
        let _g = self.guard()?;
        self.recover()?;
        let b = self.backups().pop().ok_or("no backup to roll back to")?;
        let text = fs::read_to_string(&b).map_err(|x| x.to_string())?;
        let restored = self.parse_here(&text).map_err(|x| x.join("; "))?;
        let cur = self.load().unwrap_or_default();
        write_atomic(&self.path(), &serde_json::to_string_pretty(&restored).unwrap()).map_err(|x| x.to_string())?;
        let _ = fs::remove_file(&b);
        self.probation = None;
        Ok(diff(&cur, &restored))
    }
    /// After an apply: regressed=true rolls it back, false confirms it.
    pub fn judge_probation(&mut self, regressed: bool) -> Result<Option<Vec<String>>, String> {
        if self.probation.is_none() {
            return Ok(None);
        }
        if regressed {
            self.rollback().map(Some)
        } else {
            self.probation = None;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_valid_and_bad_values_are_named() {
        assert!(validate(&Config::default()).is_empty());
        let mut c = Config::default();
        c.rules.push(Rule { name: "game.exe".into(), priority: Some("realtime".into()), ..Default::default() });
        c.rules.push(Rule { name: "x.exe".into(), cpu_set: Some("FAST".into()), ..Default::default() });
        c.learner.keep_probability = 0.5;
        c.power.low_pct = 60.0;
        let e = validate(&c).join("\n");
        assert!(e.contains("Realtime priority is refused"), "{e}");
        assert!(e.contains("cpu_set 'FAST'"));
        assert!(e.contains("learner.keep_probability"));
        assert!(e.contains("hysteresis"));
        assert!(parse("{\"bogus\": 1}").is_err());
    }

    #[test]
    fn glob() {
        assert!(name_matches("Game*.EXE", "game123.exe"));
        assert!(name_matches("a?c.exe", "abc.exe"));
        assert!(!name_matches("a*.exe", "b.exe"));
    }

    #[test]
    fn llm_cannot_touch_locked_sections_or_actions() {
        let old = Config { readonly: vec!["vgc.exe".into()], ..Default::default() };
        let mut n = old.clone();
        n.enforce.baseline_days = 3;
        assert!(validate_edit(&old, &n, Source::Llm).join("\n").contains("'enforce'"));
        assert!(validate_edit(&old, &n, Source::User).is_empty());
        let mut n = old.clone();
        n.restraint.level = "full".into();
        assert!(validate_edit(&old, &n, Source::Llm).join("\n").contains("restraint.level"), "calming stays light for the LLM");
        assert!(validate_edit(&old, &n, Source::User).is_empty(), "a hand edit may make it full");
        // a config the previous version wrote (with the gate's old switches)
        // still loads; the switches are dropped, never written again, and never count as an edit
        let legacy = parse_unvalidated(r#"{"enforce":{"live":false,"auto_promote":true,"baseline_days":5}}"#).expect("a previous version's config loads");
        assert_eq!(legacy.enforce.baseline_days, 5);
        let out = serde_json::to_value(&legacy).unwrap();
        assert_eq!(out["enforce"], serde_json::json!({"baseline_days": 5}), "the legacy keys are not written back");
        let mut edited = legacy.clone();
        edited.readonly.push("foo.exe".into());
        assert!(!validate_edit(&legacy, &edited, Source::Llm).join("\n").contains("'enforce'"), "a legacy key is no LLM edit of 'enforce'");
        assert!(parse_unvalidated(r#"{"enforce":{"nope":1}}"#).is_err(), "other unknown keys are still refused");
        let mut n = old.clone();
        n.rules.push(Rule { name: "a.exe".into(), action: Some("terminate".into()), ..Default::default() });
        assert!(validate_edit(&old, &n, Source::Llm).join("\n").contains("terminate/restart"));
        let mut n = old.clone();
        n.readonly.clear();
        assert!(validate_edit(&old, &n, Source::Llm).join("\n").contains("cannot remove"));
        let mut n = old.clone();
        n.rules.push(Rule { name: "a.exe".into(), priority: Some("high".into()), ..Default::default() });
        assert!(validate_edit(&old, &n, Source::Llm).is_empty());
    }

    #[test]
    fn dry_run_diff_apply_rollback_and_probation() {
        let d = crate::util::test_dir("cfgstore");
        let mut s = ConfigStore::new(&d);
        let mut c = Config::default();
        c.rules.push(Rule { name: "game.exe".into(), priority: Some("above_normal".into()), ..Default::default() });
        let text = serde_json::to_string(&c).unwrap();
        let r = s.apply(&text, Source::Llm, true).unwrap();
        assert!(!r.applied && !s.path().exists());
        assert!(r.diff.iter().any(|l| l.starts_with("+ rules[0].priority")), "{:?}", r.diff);
        let r = s.apply(&text, Source::Llm, false).unwrap();
        assert!(r.applied && s.path().exists());
        assert_eq!(s.load().unwrap(), c);
        // regression on probation reverts to the defaults
        let undone = s.judge_probation(true).unwrap().unwrap();
        assert!(!undone.is_empty());
        assert_eq!(s.load().unwrap(), Config::default());
        // a realtime edit is refused and nothing is written
        let mut bad = c.clone();
        bad.rules[0].priority = Some("Realtime".into());
        let e = s.apply(&serde_json::to_string(&bad).unwrap(), Source::Llm, false).unwrap_err();
        assert!(e.join(" ").contains("Realtime priority is refused"));
        assert_eq!(s.load().unwrap(), Config::default());
        // manual rollback with no backups left fails cleanly
        assert!(s.rollback().is_err());
    }

    #[test]
    fn rules_cannot_target_protected_or_anti_cheat() {
        let mut c = Config::default();
        c.rules.push(Rule { name: "System".into(), priority: Some("idle".into()), ..Default::default() });
        c.rules.push(Rule { name: "EasyAntiCheat.exe".into(), priority: Some("high".into()), ..Default::default() });
        c.rules.push(Rule { name: "lsass.exe".into(), priority: Some("high".into()), ..Default::default() });
        let e = validate(&c).join("\n");
        assert!(e.contains("System is a protected system process"), "{e}");
        assert!(e.contains("EasyAntiCheat.exe is an anti-cheat process"), "{e}");
        assert!(e.contains("lsass.exe is a protected system process"), "{e}");
        let ok = Config { rules: vec![Rule { name: "game.exe".into(), priority: Some("high".into()), ..Default::default() }], ..Default::default() };
        assert!(validate(&ok).is_empty());
    }

    /// The keys of data/pressure.json act, a bad one is refused, and no save puts them into config.json (0.3.0 would refuse it).
    #[test]
    fn pressure_has_its_own_file() {
        let d = crate::util::test_dir("pressure-file");
        let mut s = ConfigStore::new(&d);
        assert_eq!(s.load().unwrap().pressure, Default::default());
        fs::write(d.join("pressure.json"), r#"{"enabled": false, "disk_queue": 6}"#).unwrap();
        let mut c = s.load().unwrap();
        assert!(!c.pressure.enabled && c.pressure.disk_queue == 6.0);
        c.rules.push(Rule { name: "a.exe".into(), priority: Some("high".into()), ..Default::default() });
        assert!(s.apply_owner(&serde_json::to_string_pretty(&c).unwrap(), Source::User).unwrap().applied);
        assert!(!fs::read_to_string(s.path()).unwrap().contains("pressure"));
        assert!(!s.load().unwrap().pressure.enabled, "a rule edit leaves it as it is");
        let mine = s.load().unwrap().pressure;
        for bad in [r#"{"disk_queue": 0}"#, r#"{"nonsense": 1}"#, r#"{"enabled": "no"}"#, r#"{"enabled": false,,}"#, r#"{"steer": "x"}"#, "{", ""] {
            fs::write(d.join("pressure.json"), bad).unwrap();
            let _ = fs::remove_file(d.join(PRESSURE_GOOD));
            assert_eq!(s.load().unwrap().pressure, Default::default(), "{bad}: the config still loads");
            let (q, w) = load_pressure(&d, None);
            assert!(q == Default::default() && w.unwrap().contains("defaults are used"), "{bad}");
            let (q, w) = load_pressure(&d, Some(&mine));
            assert!(q == mine && w.unwrap().contains("settings from before are kept"), "{bad}");
            keep_good_pressure(&d, &mine);
            assert_eq!(s.load().unwrap().pressure, mine, "{bad}: off stays off at a start");
        }
        fs::remove_file(d.join("pressure.json")).unwrap();
        assert_eq!(load_pressure(&d, Some(&mine)), (Default::default(), None), "deleted = the defaults");
        let schema: Value = serde_json::from_str(include_str!("../schema/pressure.schema.json")).unwrap();
        for k in serde_json::to_value(crate::pressure::PressureCfg::default()).unwrap().as_object().unwrap().keys() {
            assert!(schema["properties"].get(k).is_some(), "schema lacks '{k}'");
        }
    }

    #[test]
    fn schema_file_lists_every_config_key() {
        let schema: Value = serde_json::from_str(SCHEMA_TEXT).expect("schema parses");
        assert_eq!(schema["$schema"], "https://json-schema.org/draft/2020-12/schema");
        let props = &schema["properties"];
        let cfg = serde_json::to_value(Config::default()).unwrap();
        for (k, v) in cfg.as_object().unwrap() {
            assert!(props.get(k).is_some(), "schema lacks top-level '{k}'");
            if let Some(o) = v.as_object() {
                for sub in o.keys() {
                    assert!(props[k]["properties"].get(sub).is_some(), "schema lacks '{k}.{sub}'");
                }
            }
        }
        let rule = serde_json::to_value(Rule {
            name: "a".into(),
            priority: Some("x".into()),
            io_priority: Some("x".into()),
            cpu_set: Some("x".into()),
            power_plan: Some("x".into()),
            exclude_restraint: true,
            action: Some("x".into()),
            note: "x".into(),
        })
        .unwrap();
        for k in rule.as_object().unwrap().keys() {
            assert!(props["rules"]["items"]["properties"].get(k).is_some(), "schema lacks rules[].{k}");
        }
    }
}
