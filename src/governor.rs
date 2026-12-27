//! Rules parity pieces: power plan switching with hysteresis, the governor2 hold (absorbed),
//! ProBalance-style restraint (share of samples, never all-of-window) and rule -> actions.
use crate::collectors::Topology;
use crate::config::{name_matches, PowerCfg, RestraintCfg, Rule};
use crate::safety::{Action, IoPriority, Priority};
use std::collections::{HashMap, HashSet, VecDeque};

/// Load-based plan switching: N-sample average, high/low thresholds, minimum dwell.
#[derive(Default)]
pub struct PowerSwitch {
    samples: VecDeque<f64>,
    pub high: bool,
    last_switch: u64,
}

impl PowerSwitch {
    /// Returns Some(new state: true = high performance) when the plan should switch.
    pub fn update(&mut self, cfg: &PowerCfg, load_pct: f64, now: u64) -> Option<bool> {
        self.samples.push_back(load_pct);
        while self.samples.len() > cfg.samples as usize {
            self.samples.pop_front();
        }
        if self.samples.len() < cfg.samples as usize || now < self.last_switch + cfg.min_dwell_secs {
            return None;
        }
        let avg = self.samples.iter().sum::<f64>() / self.samples.len() as f64;
        let next = if !self.high && avg >= cfg.high_pct {
            true
        } else if self.high && avg <= cfg.low_pct {
            false
        } else {
            return None;
        };
        self.high = next;
        self.last_switch = now;
        Some(next)
    }
}

/// governor2 quiet window (`$Q`): starts at 60 s...
pub const QUIET_SECS: u64 = 60;
/// ...doubles (cap 600 s) when a hold starts again within RELAPSE_SECS of the last release...
pub const QUIET_MAX_SECS: u64 = 600;
pub const RELAPSE_SECS: u64 = 180;
/// ...and halves (floor 60 s) after each 15 min with no hold since the last release.
pub const CLEAN_SECS: u64 = 900;

/// governor2 hold: while a game runs our jobs stay suspended (no timed release).
/// The hold starts when a game is detected and we have jobs (governor2: `$gaming -and $t.Count`).
/// The quiet clock runs only while no game is on: a detected game resets it (governor2:
/// `$quietFrom = $null`), and Paceline also keeps it stopped while a game pid detected during
/// this hold still runs (a paused or alt-tabbed game under 3% 3D), so it never releases earlier
/// than governor2. Release after `window` quiet seconds. `window` follows governor2's `$Q` exactly.
#[derive(Default)]
pub struct Hold {
    pub holding: bool,
    /// Game pids detected since the hold began; the quiet clock waits while any of them is alive.
    pub games: HashSet<u32>,
    /// Start of the quiet clock (governor2 `$quietFrom`).
    pub quiet_since: Option<u64>,
    /// Current quiet window in seconds (governor2 `$Q`; 0 = not set yet = QUIET_SECS).
    pub window: u64,
    /// Time of the last release (governor2 `$lastRel`).
    pub last_release: Option<u64>,
    /// The staged release still lets jobs go (the engine sets it): a game now goes on with the same hold, so the
    /// window neither doubles nor halves (governor2: "GAME again during staged release").
    pub releasing: bool,
}

impl Hold {
    /// `detected` = game pids this sample; `alive` = the pid still runs; `has_jobs` = our job
    /// tree is not empty; `now` in seconds. Returns Some(true) when the hold starts, Some(false)
    /// when it releases.
    pub fn update(&mut self, detected: impl IntoIterator<Item = u32>, alive: impl Fn(u32) -> bool, has_jobs: bool, now: u64) -> Option<bool> {
        self.update_with(detected, false, alive, has_jobs, now)
    }
    /// As `update`, plus `momentary`: a cause that holds only while it is on this sample (a
    /// RecBox recording). It starts a hold and stops the quiet clock like
    /// a detected game, but its pid never joins `games`: RecBox keeps running after a recording
    /// ends, so keeping its pid would hold our jobs for as long as RecBox runs (the 2026-12-21
    /// incident: a hold started by a recording lasted 2.5 h with no game).
    pub fn update_with(&mut self, detected: impl IntoIterator<Item = u32>, momentary: bool, alive: impl Fn(u32) -> bool, has_jobs: bool, now: u64) -> Option<bool> {
        if self.window == 0 {
            self.window = QUIET_SECS;
        }
        let detected: Vec<u32> = detected.into_iter().collect();
        if !self.holding {
            self.games.clear();
            // governor2: Q halves after 15 min clean (and the clean clock restarts)
            if let Some(r) = self.last_release.filter(|_| !self.releasing) {
                if now >= r + CLEAN_SECS && self.window > QUIET_SECS {
                    self.window = (self.window / 2).max(QUIET_SECS);
                    self.last_release = Some(now);
                }
            }
            if (detected.is_empty() && !momentary) || !has_jobs {
                return None;
            }
            // governor2: a hold back within 3 min of a release doubles Q (cap 600 s)
            if !self.releasing && self.last_release.is_some_and(|r| now < r + RELAPSE_SECS) {
                self.window = (self.window * 2).min(QUIET_MAX_SECS);
            }
            self.holding = true;
            self.games.extend(detected);
            self.quiet_since = None;
            return Some(true);
        }
        self.games.extend(detected.iter().copied());
        self.games.retain(|p| alive(*p));
        if !detected.is_empty() || momentary || !self.games.is_empty() {
            self.quiet_since = None;
            return None;
        }
        let since = *self.quiet_since.get_or_insert(now);
        if now >= since + self.window {
            self.holding = false;
            self.quiet_since = None;
            self.last_release = Some(now);
            return Some(false);
        }
        None
    }
}

impl Hold {
    /// The staged release let the last job go: governor2 counts its 3 and 15 minutes from here.
    pub fn released(&mut self, now: u64) {
        if self.last_release.is_some() {
            self.last_release = Some(now);
        }
    }
}

/// `hold.exempt` and `hold.skip`: an entry with a slash or backslash in it is a regex over the command line, else an
/// exe name (`*` and `?` allowed).
#[derive(Default)]
pub struct Named {
    exes: Vec<String>,
    cmds: Vec<regex::Regex>,
}
impl Named {
    pub fn new(list: &[String]) -> Named {
        let (cmds, exes): (Vec<&String>, Vec<&String>) = list.iter().partition(|x| x.contains(['/', '\\']));
        Named { exes: exes.into_iter().cloned().collect(), cmds: cmds.iter().filter_map(|r| regex::RegexBuilder::new(r).case_insensitive(true).build().ok()).collect() }
    }
    pub fn has(&self, exe: &str, cmd: Option<&str>) -> bool {
        self.exes.iter().any(|x| name_matches(x, exe)) || cmd.is_some_and(|c| self.cmds.iter().any(|r| r.is_match(c)))
    }
}

/// governor2 v2.3 staged release (277 jobs resumed at
/// once left disk0 0% idle for 6 min): when the quiet window passes, the
/// held jobs go back one batch per RELEASE_TICK_SECS, the batch sized by disk0 idle (>= 50%: 15,
/// >= 25%: 5, else 1; unknown idle: 1), disk tools last. A game (or a recording) during the
/// release holds the whole tree again (the engine re-suspends what was already released).
pub const RELEASE_TICK_SECS: u64 = 5;
/// governor2's `$diskTool` (process names, matched whole and case-insensitive).
pub const DISK_TOOLS: &[&str] = &["cp", "git", "python", "python3", "du", "find", "robocopy", "rsync", "tar", "7z", "xcopy"];
pub fn release_batch(disk0_idle_pct: Option<f64>) -> usize {
    match disk0_idle_pct {
        Some(d) if d >= 50.0 => 15,
        Some(d) if d >= 25.0 => 5,
        _ => 1,
    }
}
pub fn is_disk_tool(exe: &str) -> bool {
    // the one "same exe" rule (collectors::same_exe)
    DISK_TOOLS.iter().any(|t| crate::collectors::same_exe(t, exe))
}
/// The order paused jobs go on in: servers, then the rest, then the disk tools.
pub fn release_order(held: &[(u32, String)], first: &HashSet<u32>) -> Vec<u32> {
    let mut q: Vec<&(u32, String)> = held.iter().collect();
    q.sort_by_key(|h| if first.contains(&h.0) { 0 } else { 1 + is_disk_tool(&h.1) as u8 });
    q.into_iter().map(|h| h.0).collect()
}
#[derive(Debug, Default)]
pub struct Release {
    /// pids still held, in release order
    pub queue: VecDeque<u32>,
    /// time of the next batch
    pub next_at: u64,
    /// jobs in this release and when it started (for the journal line)
    pub total: usize,
    pub from: u64,
}
impl Release {
    /// Start a staged release of `held` (pid, exe): every non disk tool first, in the given
    /// order, then the disk tools. The first batch goes one tick later (governor2: the RELEASE
    /// start tick resumes nothing).
    pub fn start(&mut self, held: &[(u32, String)], now: u64) {
        self.start_with(held, &HashSet::new(), now);
    }
    /// `start`, with the servers (jobs::Servers) before everything else: somebody has their page open.
    pub fn start_with(&mut self, held: &[(u32, String)], first: &HashSet<u32>, now: u64) {
        let mut q = release_order(held, first);
        let mut seen = HashSet::new();
        q.retain(|p| seen.insert(*p));
        self.total = q.len();
        self.queue = q.into();
        self.next_at = now + RELEASE_TICK_SECS;
        self.from = now;
    }
    pub fn active(&self) -> bool {
        !self.queue.is_empty()
    }
    /// The pids to resume now: none before `next_at`; else up to release_batch(idle) pids, a
    /// pid that is gone not counting against the batch (governor2: `$k--` only for a held one).
    pub fn tick(&mut self, now: u64, disk0_idle_pct: Option<f64>, alive: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut out = Vec::new();
        if self.queue.is_empty() || now < self.next_at {
            return out;
        }
        self.next_at = now + RELEASE_TICK_SECS;
        let mut k = release_batch(disk0_idle_pct);
        while k > 0 {
            let Some(p) = self.queue.pop_front() else { break };
            if alive(p) {
                out.push(p);
                k -= 1;
            }
        }
        out
    }
    /// A game came back: the release stops; what is still queued stays held.
    pub fn cancel(&mut self) {
        self.queue.clear();
    }
}

/// governor2's `$skip` regex, copied exactly: a root whose command line matches it is not a root.
pub const GOV2_SKIP: &str = r"governor\.ps1|governor2\.ps1|pause-all\.ps1|watch\.sh";
/// The configured job roots as governor2 uses them: case-insensitive regexes over the command
/// line. Invalid ones are skipped here (config validation already rejects them).
pub fn compile_roots(roots: &[String]) -> Vec<regex::Regex> {
    roots.iter().filter(|r| crate::config::job_root_error(r).is_none()).filter_map(|r| regex::RegexBuilder::new(r).case_insensitive(true).build().ok()).collect()
}

fn skip_re() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::RegexBuilder::new(GOV2_SKIP).case_insensitive(true).build().expect("governor2 skip regex"))
}

/// Our jobs (governor2): processes whose COMMAND LINE matches a job-root regex (and not
/// governor2's `$skip`), never the engine itself, and that run as
/// our user (`same_user` compares the user SID), plus their same-user descendants, minus games.
/// Never chosen by exe name: another node.exe or cargo.exe on the machine is not ours.
pub fn job_tree(
    procs: &[(u32, u32)],
    roots: &[regex::Regex],
    cmdline_of: &dyn Fn(u32) -> Option<String>,
    same_user: &dyn Fn(u32) -> bool,
    games: &[u32],
) -> HashSet<u32> {
    if roots.is_empty() {
        return HashSet::new();
    }
    let root_pids: HashSet<u32> = procs
        .iter()
        .filter(|(pid, _)| *pid > 4)
        .filter(|(pid, _)| cmdline_of(*pid).is_some_and(|c| roots.iter().any(|r| r.is_match(&c)) && !skip_re().is_match(&c)))
        .filter(|(pid, _)| same_user(*pid))
        .map(|p| p.0)
        .collect();
    let mut s = crate::collectors::descendants(procs, &root_pids);
    let me = std::process::id();
    s.retain(|p| *p != me && same_user(*p));
    for g in games {
        s.remove(g);
    }
    s
}

/// Background restraint: restrain a process when, over the last `window` samples, a share of
/// at least `share` had the system busy and the process busy. One quiet sample per window
/// cannot keep a hog unrestrained. Released at under half that share after the minimum dwell.
#[derive(Default)]
pub struct Restrainer {
    hist: HashMap<u32, VecDeque<bool>>,
    pub restrained: HashMap<u32, u64>,
}

impl Restrainer {
    /// `per` = (pid, cpu %) of candidates (foreground tree, services, exclusions already removed).
    /// Returns (start, stop). Exited pids come back in stop so their journal entries close.
    pub fn update(&mut self, cfg: &RestraintCfg, total: f64, per: &[(u32, f64)], now: u64) -> (Vec<u32>, Vec<u32>) {
        let seen: HashSet<u32> = per.iter().map(|p| p.0).collect();
        self.hist.retain(|p, _| seen.contains(p));
        let mut stop: Vec<u32> = self.restrained.keys().filter(|p| !seen.contains(p)).copied().collect();
        for p in &stop {
            self.restrained.remove(p);
        }
        let mut start = Vec::new();
        for (pid, cpu) in per {
            let h = self.hist.entry(*pid).or_default();
            h.push_back(total >= cfg.total_cpu_pct && *cpu >= cfg.proc_cpu_pct);
            while h.len() > cfg.window as usize {
                h.pop_front();
            }
            let share = h.iter().filter(|x| **x).count() as f64 / h.len() as f64;
            match self.restrained.get(pid) {
                None => {
                    if h.len() >= cfg.window as usize && share >= cfg.share {
                        self.restrained.insert(*pid, now);
                        start.push(*pid);
                    }
                }
                Some(since) => {
                    if share < cfg.share / 2.0 && now >= since + cfg.min_dwell_secs {
                        self.restrained.remove(pid);
                        stop.push(*pid);
                    }
                }
            }
        }
        (start, stop)
    }
}

pub fn match_rule<'a>(rules: &'a [Rule], exe: &str) -> Option<&'a Rule> {
    rules.iter().find(|r| name_matches(&r.name, exe))
}

/// The rule that acts on `exe`: none when an entry of the "Never touch" list (exclusions,
/// exact names or patterns) matches it, else the first rule that matches (gate note: a
/// wildcard rule such as `*game*.exe` still set priority on `mygame.exe` from the Never touch
/// list, whose exact name no rule carried).
pub fn acting_rule<'a>(cfg: &'a crate::config::Config, exe: &str) -> Option<&'a Rule> {
    if cfg.exclusions.iter().any(|x| name_matches(x, exe)) {
        return None;
    }
    match_rule(&cfg.rules, exe)
}

/// Actions of a rule on this machine. Terminate/restart are journaled, never executed.
pub fn rule_actions(r: &Rule, topo: &Topology) -> (Vec<Action>, Vec<String>) {
    let (mut a, mut notes) = (Vec::new(), Vec::new());
    if let Some(p) = &r.priority {
        match Priority::parse(p) {
            Ok(p) => a.push(Action::Priority(p)),
            Err(e) => notes.push(e),
        }
    }
    if let Some(p) = &r.io_priority {
        match IoPriority::parse(p) {
            Ok(p) => a.push(Action::IoPriority(p)),
            Err(e) => notes.push(e),
        }
    }
    if let Some(s) = &r.cpu_set {
        match topo.resolve(s) {
            Ok(ids) => a.push(Action::CpuSets(ids)),
            Err(e) => notes.push(e),
        }
    }
    if let Some(p) = &r.power_plan {
        a.push(Action::PowerPlan(p.clone()));
    }
    if let Some(x) = &r.action {
        notes.push(format!("rule action '{x}' is logged only: the engine never terminates processes"));
    }
    (a, notes)
}

#[cfg(test)]
mod acting_rule_tests {
    use super::*;
    #[test]
    fn never_touch_beats_a_wildcard_rule() {
        let r = |n: &str, p: &str| Rule { name: n.into(), priority: Some(p.into()), ..Default::default() };
        let cfg = crate::config::Config { rules: vec![r("*game*.exe", "normal"), r("other.exe", "high")], exclusions: vec!["MyGame.exe".into(), "tool*.exe".into()], ..Default::default() };
        assert!(acting_rule(&cfg, "mygame.exe").is_none(), "an exact Never touch name: no rule acts");
        assert!(acting_rule(&cfg, "toolgame.exe").is_none(), "a Never touch pattern: no rule acts");
        assert_eq!(acting_rule(&cfg, "bestgame.exe").map(|x| x.name.as_str()), Some("*game*.exe"), "other apps keep the wildcard");
        assert_eq!(acting_rule(&cfg, "other.exe").map(|x| x.name.as_str()), Some("other.exe"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::CpuSet;

    #[test]
    fn power_hysteresis_and_dwell() {
        let cfg = PowerCfg::default();
        let mut p = PowerSwitch::default();
        for t in 0..4 {
            assert_eq!(p.update(&cfg, 90.0, t), None, "needs 5 samples");
        }
        assert_eq!(p.update(&cfg, 90.0, 10), Some(true));
        assert_eq!(p.update(&cfg, 0.0, 11), None, "minimum dwell");
        for t in 12..20 {
            let r = p.update(&cfg, 30.0, t);
            assert_eq!(r, None, "30% is inside the hysteresis band");
        }
        let mut last = None;
        for t in 20..26 {
            last = p.update(&cfg, 0.0, t).or(last);
        }
        assert_eq!(last, Some(false));
    }

    #[test]
    fn hold_survives_empty_game_sample() {
        let mut h = Hold::default();
        assert_eq!(h.update([42u32], |_| true, true, 0), Some(true));
        // alt-tab, pause or loading: the game is under 3% 3D for a sample but its pid still runs
        for t in 1..50 {
            assert_eq!(h.update([0u32; 0], |p| p == 42, true, t * 100), None);
            assert!(h.holding);
        }
        // another detected game joins; the first exits: still held
        assert_eq!(h.update([77u32], |p| p == 42 || p == 77, true, 5000), None);
        assert_eq!(h.update([0u32; 0], |p| p == 77, true, 5001), None);
        // the last game process exits: the quiet window starts, still held
        assert_eq!(h.update([0u32; 0], |_| false, true, 5002), None);
        assert!(h.holding && h.games.is_empty());
        assert_eq!(h.update([0u32; 0], |_| false, true, 5002 + QUIET_SECS), Some(false));
    }

    /// A game that comes back while the staged release still runs goes on with the same hold: the window keeps its
    /// length, and the 3 minutes count from the end of the release (governor2: `$lastRel` is set when it is done).
    #[test]
    fn a_game_during_the_release_does_not_double_the_window() {
        let on = |p: u32| p == 7;
        let released = |h: &mut Hold| {
            h.update([7u32], on, true, 0);
            h.update([0u32; 0], |_| false, true, 1);
            assert_eq!(h.update([0u32; 0], |_| false, true, 61), Some(false));
        };
        let mut h = Hold::default();
        released(&mut h);
        h.releasing = true;
        assert_eq!((h.update([7u32], on, true, 90), h.window), (Some(true), QUIET_SECS));
        let mut h = Hold::default();
        released(&mut h);
        h.releasing = true;
        h.update([0u32; 0], |_| false, true, 400);
        h.releasing = false;
        h.released(400);
        assert_eq!((h.update([7u32], on, true, 500), h.window), (Some(true), 2 * QUIET_SECS), "100 s after the last job went");
        let mut h = Hold::default();
        h.released(5);
        assert_eq!(h.last_release, None, "what a crash left is no release of a hold");
    }
    #[test]
    fn named_takes_exe_names_and_command_line_patterns() {
        let n = Named::new(&["mongod*.exe".into(), r"bench[\\/]run-".into()]);
        assert!(n.has("MongoD5.exe", None) && n.has("node.exe", Some(r"node D:\Apps\bench\run-7\a.js")));
        assert!(!n.has("node.exe", Some("node a.js")) && !n.has("node.exe", None) && !Named::default().has("x.exe", Some("x")));
    }
    /// A recording holds while it is on; once it ends the quiet window
    /// runs even though RecBox's pid is still alive, and the hold is released.
    #[test]
    fn a_recording_holds_only_while_it_is_on_not_while_recbox_runs() {
        let mut h = Hold::default();
        let recbox_alive = |_p: u32| true;
        assert_eq!(h.update_with([0u32; 0], true, recbox_alive, false, 0), None, "no jobs: no hold");
        assert_eq!(h.update_with([0u32; 0], true, recbox_alive, true, 10), Some(true));
        assert!(h.games.is_empty(), "the recording's pid is never kept");
        assert_eq!(h.update_with([0u32; 0], true, recbox_alive, true, 500), None, "still recording: held");
        assert_eq!(h.update_with([0u32; 0], false, recbox_alive, true, 501), None, "recording ended: quiet window starts");
        assert_eq!(h.update_with([0u32; 0], false, recbox_alive, true, 501 + QUIET_SECS), Some(false), "released while RecBox still runs");
        assert_eq!(h.update_with([0u32; 0], false, recbox_alive, true, 9000), None, "no new hold without a cause");
        assert!(!h.holding);
    }

    #[test]
    fn hold_quiet_window_is_governor2s_q() {
        let off = |_p: u32| false;
        let mut h = Hold::default();
        // governor2 starts a hold only when it has jobs ($gaming -and $t.Count)
        assert_eq!(h.update([16u32], |_| true, false, 900), None);
        assert_eq!(h.update([16u32], |_| true, true, 1000), Some(true));
        // the game exits; not released on the same sample
        assert_eq!(h.update([0u32; 0], off, true, 1001), None);
        assert_eq!(h.update([0u32; 0], off, true, 1060), None, "59 s quiet: still held");
        // a game sample inside the quiet window resets the clock ($quietFrom = $null), Q unchanged
        assert_eq!(h.update([5u32], |p| p == 5, true, 1030), None);
        assert_eq!(h.window, 60);
        assert_eq!(h.update([0u32; 0], off, true, 1031), None);
        assert_eq!(h.update([0u32; 0], off, true, 1090), None);
        assert_eq!(h.update([0u32; 0], off, true, 1091), Some(false), "60 s quiet: released");
        assert_eq!(h.window, 60, "Q is kept after a release (no reset)");
        // a hold back within 3 min of the release doubles Q: 120, 240, 480, 600 (cap)
        let mut t = 1091;
        for want in [120u64, 240, 480, 600, 600] {
            t += 179;
            assert_eq!(h.update([9u32], |p| p == 9, true, t), Some(true));
            assert_eq!(h.window, want);
            t += 1;
            assert_eq!(h.update([0u32; 0], off, true, t), None);
            assert_eq!(h.update([0u32; 0], off, true, t + want - 1), None, "Q={want}: held");
            t += want;
            assert_eq!(h.update([0u32; 0], off, true, t), Some(false));
        }
        // a hold 3 min or more after the release keeps Q
        t += 180;
        assert_eq!(h.update([9u32], |p| p == 9, true, t), Some(true));
        assert_eq!(h.window, 600);
        t += 1;
        h.update([0u32; 0], off, true, t);
        t += 600;
        assert_eq!(h.update([0u32; 0], off, true, t), Some(false));
        // 15 min clean halves Q (floor 60): 300, 150, 75, 60
        for want in [300u64, 150, 75, 60, 60] {
            t += CLEAN_SECS;
            assert_eq!(h.update([0u32; 0], off, true, t), None);
            assert_eq!(h.window, want);
        }
    }
    #[test]
    fn job_roots_are_command_line_regexes_of_our_user_only() {
        let roots = compile_roots(&[r"programs[\\/](job-A|job-B)".to_string()]);
        let procs = vec![(10, 1), (11, 10), (12, 1), (13, 11), (14, 1), (15, 10)];
        let cmd = |p: u32| -> Option<String> {
            Some(match p {
                10 => r"node D:\Apps\programs\job-A\run.mjs".into(),
                12 => "\"C:\\Program Files\\nodejs\\node.exe\" other.js".into(),
                14 => r"node D:\Apps\programs\job-A\run.mjs".into(),
                _ => "x.exe".into(),
            })
        };
        // 14 matches the regex but runs as another user; 15 is a child running as another user
        let mine = |p: u32| p != 14 && p != 15;
        let s = job_tree(&procs, &roots, &cmd, &mine, &[13]);
        assert!(s.contains(&10) && s.contains(&11), "{s:?}");
        assert!(!s.contains(&12), "another node.exe is not ours");
        assert!(!s.contains(&13), "games are never held");
        assert!(!s.contains(&14) && !s.contains(&15), "another user's processes are never ours");
        // a bare exe name or a wildcard never selects anything
        assert!(compile_roots(&["node.exe".into(), "*".into(), ".*".into()]).is_empty());
        // a root regex in governor2's form is valid and selects what governor2 selects, minus $skip
        let g2 = compile_roots(&[r"build[0-9]*\.sh|[a-z]:[\/\\]Work[\/\\]run2|[a-z]:[\/]Apps[\/]programs[\/](job-A|job-B)".to_string()]);
        assert_eq!(g2.len(), 1, "it passes validation");
        let cmd2 = |p: u32| -> Option<String> {
            Some(match p {
                // governor2 matches this alternative with forward slashes only ([\/]), as here
                20 => "node D:/Apps/programs/job-A/run.mjs".into(),
                25 => r"node D:\Apps\programs\job-A\run.mjs".into(),
                21 => "bash D:/Apps/run2026-x/build3.sh".into(),
                22 => "bash watch.sh D:/Apps/build3.sh".into(),
                23 => r"powershell -File D:\Apps\programs\tools\governor2.ps1 build3.sh".into(),
                _ => r#""C:\Program Files\nodejs\node.exe" server.js"#.into(),
            })
        };
        let all = |_p: u32| true;
        let mut s: Vec<u32> = job_tree(&[(20, 1), (21, 1), (22, 1), (23, 1), (24, 1), (25, 1)], &g2, &cmd2, &all, &[]).into_iter().collect();
        s.sort();
        assert_eq!(s, vec![20, 21], "skip (watch.sh, governor2.ps1) and the global node are not ours");
        // the shipped default names no job: a stranger's own scripts are never held
        let none = compile_roots(crate::config::Config::default().hold.roots());
        let theirs = |p: u32| Some(["bash ./driver.sh", "python train.py --run runA1", "code.exe C:/Apps/suite"][p as usize - 30].to_string());
        let tree = job_tree(&[(30, 1), (31, 1), (32, 1)], &none, &theirs, &all, &[]);
        assert!(tree.is_empty(), "{tree:?}");
        assert_eq!(Hold::default().update([7u32], |_| true, !tree.is_empty(), 0), None, "a game with no jobs starts no hold");
    }

    #[test]
    fn hold_has_no_timed_release() {
        let mut h = Hold::default();
        let alive = |_p: u32| true;
        assert_eq!(h.update([7u32], alive, true, 0), Some(true));
        for t in 0..10_000u64 {
            assert_eq!(h.update([7u32], alive, true, t * 60), None);
        }
        assert_eq!(h.update([0u32; 0], |_| false, true, 700_000), None);
        assert_eq!(h.update([0u32; 0], |_| false, true, 700_000 + QUIET_SECS), Some(false));
    }

    #[test]
    fn restraint_fires_despite_one_dip_per_window() {
        let cfg = RestraintCfg::default();
        let mut r = Restrainer::default();
        let mut started = false;
        for i in 0..40u64 {
            let cpu = if i % 10 == 3 { 1.0 } else { 40.0 };
            let (s, _) = r.update(&cfg, 95.0, &[(500, cpu)], i);
            started |= s.contains(&500);
        }
        assert!(started, "one quiet sample per window must not disarm restraint");
        let mut stopped = false;
        for i in 40..80u64 {
            let (_, st) = r.update(&cfg, 20.0, &[(500, 1.0)], i);
            stopped |= st.contains(&500);
        }
        assert!(stopped);
        r.update(&cfg, 95.0, &[(600, 50.0)], 100);
        r.restrained.insert(600, 100);
        let (_, st) = r.update(&cfg, 95.0, &[], 101);
        assert_eq!(st, vec![600], "exited pid closes its restraint");
    }

    #[test]
    fn rules_to_actions() {
        let topo = Topology { sets: (0..4).map(|i| CpuSet { id: 256 + i, group: 0, logical: i as u8, core: i as u8, llc: 0, numa: 0, efficiency: 0, parked: false, allocated: false }).collect() };
        let r = Rule { name: "game*.exe".into(), priority: Some("above_normal".into()), cpu_set: Some("ECORE".into()), action: Some("terminate".into()), ..Default::default() };
        assert!(match_rule(std::slice::from_ref(&r), "GAME1.exe").is_some());
        let (a, notes) = rule_actions(&r, &topo);
        assert_eq!(a, vec![Action::Priority(Priority::AboveNormal)]);
        assert_eq!(notes.len(), 2);
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;

    /// the hold is released in stages as governor2 v2.3 does (a batch per
    /// 5 s sized by disk0 idle, disk tools last), never every job in one tick.
    #[test]
    fn staged_release_batches_by_disk_idle_disk_tools_last() {
        let mut held: Vec<(u32, String)> = (1..=40).map(|p| (p, format!("job{p}.exe"))).collect();
        held.insert(0, (99, "git.exe".into()));
        held.push((98, "Robocopy.EXE".into()));
        let mut r = Release::default();
        r.start(&held, 1000);
        assert_eq!(r.total, 42);
        assert!(r.tick(1000, Some(100.0), |_| true).is_empty(), "the start tick resumes nothing");
        assert!(r.tick(1004, Some(100.0), |_| true).is_empty(), "one batch per 5 s");
        assert_eq!(r.tick(1005, Some(100.0), |_| true), (1..=15).collect::<Vec<u32>>());
        assert_eq!(r.tick(1010, Some(49.0), |_| true).len(), 5);
        assert_eq!(r.tick(1015, Some(24.0), |_| true), vec![21]);
        assert_eq!(r.tick(1020, None, |_| true), vec![22], "idle unknown: one at a time");
        // a job that exited does not count against the batch
        assert_eq!(r.tick(1025, Some(30.0), |p| p != 23), vec![24, 25, 26, 27, 28]);
        let mut rest = Vec::new();
        let mut now = 1030;
        while r.active() {
            rest.extend(r.tick(now, Some(100.0), |_| true));
            now += 5;
        }
        assert_eq!(rest.last().copied(), Some(98), "disk tools go last");
        assert_eq!(&rest[rest.len() - 2..], &[99, 98]);
        assert_eq!((release_batch(Some(50.0)), release_batch(Some(49.9)), release_batch(Some(25.0)), release_batch(Some(24.9))), (15, 5, 5, 1));
        // a game back: the release stops, what is queued stays held
        let mut r = Release::default();
        r.start(&held, 0);
        r.cancel();
        assert!(!r.active() && r.tick(100, Some(100.0), |_| true).is_empty());
        // servers go on first, a disk tool among them too
        let mut r = Release::default();
        r.start_with(&held, &[30, 98].into(), 0);
        assert_eq!(r.tick(5, Some(30.0), |_| true), [30, 98, 1, 2, 3]);
        // nothing held: nothing to release
        let mut r = Release::default();
        r.start(&[], 0);
        assert!(!r.active());
    }
}