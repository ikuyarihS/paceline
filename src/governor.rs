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

/// What is known of a job of the last look.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Known {
    born: u64,
    /// `hold.exempt` covers it: that goes with it, and with what it starts.
    exempt: bool,
    /// The console it runs in (the pid of its conhost.exe). 0: none, or not known.
    console: u32,
    /// It was seen in the console of the job that started it.
    shares: bool,
}
/// Our jobs of the last look. When the program that started one has ended, no tree leads to it any more; it is still one
/// of our jobs when it runs in that program's console. One without a console, or with one of its own, was started to stand
/// by itself: a background server that others use too (2026-12-29: one that every session's hooks wait for).
#[derive(Default)]
pub struct Orphans(HashMap<u32, Known>);
impl Orphans {
    /// Those of them whose parent has ended, and what a job started just before it ended itself, each with its exempt mark:
    /// neither is in `tree`. `pairs`: the parents as Windows names them; `real`: collectors::real_children. A program a job
    /// started that ended again between two looks is not known, so what that one left behind is not either.
    pub fn heirs(&self, pairs: &[(u32, u32)], real: &[(u32, u32)], born: &dyn Fn(u32) -> Option<u64>, console: &dyn Fn(u32) -> u32, tree: &HashSet<u32>) -> HashMap<u32, bool> {
        if self.0.is_empty() {
            return HashMap::new();
        }
        let led: HashSet<u32> = real.iter().filter(|x| x.1 != 0).map(|x| x.0).collect();
        let ours = |p: u32, up: u32| {
            let b = born(p)?;
            match self.0.get(&p).filter(|x| x.born == b) {
                Some(x) => x.shares.then_some(x.exempt),
                None => self.0.get(&up).filter(|x| x.born <= b && x.console != 0 && x.console == console(p)).map(|x| x.exempt),
            }
        };
        pairs.iter().filter(|(p, _)| *p > 4 && !tree.contains(p) && !led.contains(p)).filter_map(|(p, up)| Some((*p, ours(*p, *up)?))).collect()
    }
    /// The jobs of this look, each with its exempt mark. `up`: the program that started one, while it runs.
    pub fn note(&mut self, jobs: impl IntoIterator<Item = (u32, bool)>, born: &dyn Fn(u32) -> Option<u64>, up: &dyn Fn(u32) -> Option<u32>, console: &dyn Fn(u32) -> u32) {
        let mut now: HashMap<u32, Known> = jobs
            .into_iter()
            .filter_map(|(p, exempt)| {
                let b = born(p)?;
                let was = self.0.get(&p).filter(|x| x.born == b).copied().unwrap_or_default();
                Some((p, Known { born: b, exempt, console: if was.console != 0 { was.console } else { console(p) }, shares: was.shares }))
            })
            .collect();
        let share: Vec<u32> = now.iter().filter(|(p, x)| x.console != 0 && up(**p).and_then(|u| now.get(&u)).is_some_and(|u| u.console == x.console)).map(|x| *x.0).collect();
        share.iter().for_each(|p| now.get_mut(p).unwrap().shares = true);
        self.0 = now;
    }
    /// For the next engine: pid, creation time and exempt mark of those that stay jobs when their parent ends. `of`: the
    /// job patterns they were found by.
    pub fn to_json(&self, of: &str) -> String {
        let mut v: Vec<(u32, u64, bool)> = self.0.iter().filter(|x| x.1.shares).map(|(p, x)| (*p, x.born, x.exempt)).collect();
        v.sort_unstable();
        serde_json::json!({"of": of, "jobs": v}).to_string()
    }
    /// What the last engine knew: only the programs themselves (the creation time tells one from a later one with its pid),
    /// not what they started since. Nothing when it was found by other patterns.
    pub fn from_json(text: &str, of: &str) -> Orphans {
        let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
        let jobs: Vec<(u32, u64, bool)> = if v["of"] == of { serde_json::from_value(v["jobs"].clone()).unwrap_or_default() } else { vec![] };
        Orphans(jobs.into_iter().map(|(p, born, exempt)| (p, Known { born, exempt, console: 0, shares: true })).collect())
    }
}

/// What a program is that an ended job left behind, or one under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Left {
    /// The job's own work, as far as can be seen.
    Work,
    /// It serves others, stands by itself or has windows of its own, or nobody can say.
    Free,
    /// The conhost.exe of a console: never held for itself, others may write to it.
    Console,
}
/// Which programs of the `heirs` and of what they started stay jobs. One `Free` among them and none of its tree does: what
/// stands above a server or a game may have to read its output. What is in `tree` is a job by itself.
pub fn own_work(heirs: impl IntoIterator<Item = u32>, real: &[(u32, u32)], tree: &HashSet<u32>, what: &dyn Fn(u32) -> Left) -> HashSet<u32> {
    let mut out = HashSet::new();
    for h in heirs {
        let all: Vec<(u32, Left)> = crate::collectors::descendants(real, &HashSet::from([h])).into_iter().filter(|p| !tree.contains(p)).map(|p| (p, what(p))).collect();
        if all.iter().all(|x| x.1 != Left::Free) {
            out.extend(all.iter().filter(|x| x.1 == Left::Work).map(|x| x.0));
        }
    }
    out
}

/// Pipes a program has for itself and its own children, or that every program of its kind has: node's, Python's and older
/// Rust's between processes, those of the Git shells, PowerShell's and .NET's for a debugger.
fn own_pipe(name: &str) -> bool {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    name.is_empty() || R.get_or_init(|| regex::Regex::new(r"(?i)^\\?(uv\\|pyc-\d|python-pipe-\d|__rust_anonymous_pipe|(msys|cygwin)-|[0-9a-f]{16}-\d+-pipe-|PSHost\.|dotnet-diagnostic-|clr-debug-pipe-|Win32Pipes\.)").expect("own pipes")).is_match(name)
}
/// Does a program with these pipe ends serve others? `pipes`: (its end is the server's, the name); None: one of them could
/// not be read, and the answer is yes.
pub fn serves_a_pipe(pipes: Option<&[(bool, String)]>) -> bool {
    pipes.is_none_or(|v| v.iter().any(|(server, name)| *server && !own_pipe(name)))
}

/// A Claude session that runs as a script: `node ...\claude-code\cli.js`.
pub fn is_claude_script(cmd: &str) -> bool {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"(?i)claude-(code|agent-sdk)[\\/]([^\s\x22]*[\\/])?[^\s\x22\\/]+\.[cm]?js\b").expect("claude script")).is_match(cmd)
}
/// `hold.skip` or governor2's own list names this command line.
pub fn skipped(cmd: &str, skip: &[regex::Regex]) -> bool {
    skip_re().is_match(cmd) || skip.iter().any(|r| r.is_match(cmd))
}

/// It runs a script or a command it was given: never a prompt somebody types into.
fn scripted(exe: &str, cmd: &str) -> bool {
    let e = exe.to_ascii_lowercase();
    let mut w = crate::startlimit::words(cmd).into_iter().skip(1).map(|x| x.to_ascii_lowercase());
    match e.strip_suffix(".exe").unwrap_or(&e) {
        "cmd" => w.take_while(|x| x.starts_with('/')).any(|x| x.starts_with("/c")),
        "powershell" | "pwsh" => {
            let is = |x: &str, f: &str| x.len() > 1 && f.starts_with(x);
            w.find_map(|x| if x.len() > 3 && is(&x, "-noexit") { Some(false) } else { (x == "-ec" || x.ends_with(".ps1") || ["-file", "-command", "-encodedcommand"].iter().any(|f| is(&x, f))).then_some(true) }).unwrap_or(false)
        }
        "bash" | "sh" | "zsh" | "dash" => {
            while let Some(x) = w.next() {
                if ["-o", "+o", "--rcfile", "--init-file"].contains(&x.as_str()) {
                    w.next();
                } else if !x.starts_with(['-', '+']) || !x.starts_with("--") && x.contains('c') {
                    return true;
                }
            }
            false
        }
        "env" => w.next().is_some(),
        n if ["node", "bun", "deno", "py"].contains(&n) || n.starts_with("python") && !n.starts_with("pythonw") => w.any(|x| ["-e", "-c", "-p", "--eval", "--print"].contains(&x.as_str())) || !crate::startlimit::Runs::of(exe, Some(cmd)).name.is_empty(),
        _ => false,
    }
}

/// The scripts that start our jobs and nothing else, up to the first: no job pattern names them, but one that runs on
/// starts the next job in the middle of a hold (2026-12-28: a launcher, its three shells and its test runner). Every
/// program such a script runs now has to be one of `jobs` or such a script itself: the desktop, a terminal, an editor, a
/// Claude session and a script that also runs something of yours are none, nor is one that `skip` names. `may`: the caller's
/// own reasons against one.
pub fn launchers(real: &[(u32, u32)], jobs: &HashSet<u32>, skip: &[regex::Regex], exe_of: &dyn Fn(u32) -> Option<String>, cmd_of: &dyn Fn(u32) -> Option<String>, may: &dyn Fn(u32) -> bool) -> HashSet<u32> {
    let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
    for (p, up) in real.iter().filter(|x| x.1 > 4 && x.0 != x.1) {
        // (every console program has its conhost.exe)
        if !exe_of(*p).is_some_and(|e| e.eq_ignore_ascii_case("conhost.exe")) {
            kids.entry(*up).or_default().push(*p);
        }
    }
    let (mut all, mut out, mut no) = (jobs.clone(), HashSet::new(), HashSet::new());
    loop {
        let found: Vec<u32> = kids.iter().filter(|(p, k)| !all.contains(*p) && !no.contains(*p) && k.iter().all(|c| all.contains(c))).map(|x| *x.0).collect();
        if found.is_empty() {
            return out;
        }
        for p in found {
            if exe_of(p).is_some_and(|e| cmd_of(p).is_some_and(|c| scripted(&e, &c) && !is_claude_script(&c) && !skipped(&c, skip))) && may(p) {
                all.insert(p);
                out.insert(p);
            } else {
                no.insert(p);
            }
        }
    }
}

/// Which of the held `scripts` (`launchers`) are let go now: the ones in `free` (what may run again in this hold), and the
/// ones that started one of them.
pub fn launchers_to_free(real: &[(u32, u32)], scripts: &HashSet<u32>, free: &HashSet<u32>, exe_of: &dyn Fn(u32) -> Option<String>) -> HashSet<u32> {
    let mut out: HashSet<u32> = scripts.intersection(free).copied().collect();
    loop {
        let up: Vec<u32> = real.iter().filter(|(p, up)| scripts.contains(up) && !out.contains(up) && (free.contains(p) || out.contains(p)) && !exe_of(*p).is_some_and(|e| e.eq_ignore_ascii_case("conhost.exe"))).map(|x| x.1).collect();
        if up.is_empty() {
            return out;
        }
        out.extend(up);
    }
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

    fn set(p: &[u32]) -> HashSet<u32> {
        p.iter().copied().collect()
    }
    /// A job whose parent has ended is still one of our jobs, and so is what it started just before it ended. Not: a program
    /// that took over the pid of a job or of its parent, one another live program started, and one the caller refuses.
    #[test]
    fn a_job_whose_parent_has_ended_is_still_one_of_our_jobs() {
        let roots = compile_roots(&[r"D:[\\/]Apps[\\/]jobs[\\/]".into()]);
        let cmd = |p: u32| Some(if p == 10 { r"node D:\Apps\jobs\run.mjs".to_string() } else { "bash step.sh".into() });
        // 10 (the job pattern) starts 11, 11 starts 12; 30 is the owner's own
        // all of them in one console
        let con = |_: u32| 900;
        let look = |o: &mut Orphans, procs: &[(u32, u32, u64)], refused: u32| {
            let pairs: Vec<(u32, u32)> = procs.iter().map(|x| (x.0, x.1)).collect();
            let born = |p: u32| procs.iter().find(|x| x.0 == p).map(|x| x.2);
            let real = crate::collectors::real_children(&pairs, &born);
            let mut t = job_tree(&real, &roots, &cmd, &|_| true, &[]);
            let named = t.clone();
            t.extend(own_work(o.heirs(&pairs, &real, &born, &con, &named).into_keys(), &real, &named, &|p| if p == refused { Left::Free } else { Left::Work }));
            o.note(t.iter().map(|p| (*p, false)), &born, &|p| real.iter().find(|x| x.0 == p).map(|x| x.1), &con);
            t
        };
        assert!(job_tree(&[(11, 0), (12, 11)], &roots, &cmd, &|_| true, &[]).is_empty(), "the tree alone loses both when 10 has ended");
        let mut o = Orphans::default();
        assert_eq!(look(&mut o, &[(10, 1, 100), (11, 10, 110), (12, 11, 120), (30, 1, 50)], 0), set(&[10, 11, 12]));
        // 10 is gone, and 13 came from 11 meanwhile; then 11 is gone too, right after it started 14
        assert_eq!(look(&mut o, &[(11, 10, 110), (12, 11, 120), (13, 11, 130), (30, 1, 50)], 0), set(&[11, 12, 13]));
        assert_eq!(look(&mut o, &[(12, 11, 120), (13, 11, 130), (14, 11, 140), (30, 1, 50)], 0), set(&[12, 13, 14]));
        // 12 ended and its pid is another program's now; 11's pid too, and that one starts 15
        assert_eq!(look(&mut o, &[(12, 30, 200), (11, 1, 190), (15, 11, 210), (13, 11, 130), (14, 11, 140), (30, 1, 50)], 14), set(&[13]));
        assert_eq!(look(&mut o, &[(12, 30, 200), (14, 11, 140), (30, 1, 50)], 0), set(&[]), "one that was let go does not come back");
        assert!(Orphans::default().heirs(&[(12, 11)], &[(12, 0)], &|_| Some(1), &con, &set(&[])).is_empty());
        // an exempt job stays exempt without its parent, and so does what it started last; 21 was none
        let at = |p: u32| Some(p as u64);
        o.note([(9, false), (20, true), (21, false)], &at, &|_| Some(9), &con);
        let left = o.heirs(&[(20, 9), (21, 9), (22, 20)], &[(20, 0), (21, 0), (22, 0)], &at, &con, &set(&[]));
        assert_eq!((left.len(), left[&20], left[&21]), (3, true, false));
        o.note([(20, true)], &at, &|_| None, &con);
        assert!(o.heirs(&[(22, 20)], &[(22, 0)], &at, &con, &set(&[]))[&22]);
    }
    /// The server of 2026-12-29: a job's hook starts it detached and ends, then the job ends. It has no console: no job. Nor is
    /// one with a console of its own, seen beside the job that started it or not. The next engine knows the same of them, by
    /// pid and creation time.
    #[test]
    fn what_an_ended_job_left_behind_without_its_console_is_none() {
        // 10 is the job; 11 runs in its console 900, 12 in none, 13 in its own; 21, 22 and 23 the same, started after the look
        let con = |p: u32| [900, 900, 0, 804][(p % 10) as usize];
        let at = |p: u32| Some(p as u64);
        let mut o = Orphans::default();
        o.note([10, 11, 12, 13].map(|p| (p, p == 11)), &at, &|_| Some(10), &con);
        let pairs = [11, 12, 13, 21, 22, 23].map(|p| (p, 10));
        let real = pairs.map(|x| (x.0, 0));
        let sorted = |m: HashMap<u32, bool>| m.into_iter().collect::<std::collections::BTreeMap<_, _>>().into_iter().collect::<Vec<_>>();
        assert_eq!(sorted(o.heirs(&pairs, &real, &at, &con, &set(&[]))), [(11, true), (21, false)]);
        let text = o.to_json("a");
        let next = Orphans::from_json(&text, "a");
        assert_eq!(sorted(next.heirs(&pairs, &real, &at, &con, &set(&[]))), [(11, true)], "the parent of 21 is not known any more");
        assert!(next.heirs(&pairs, &real, &|p| Some(p as u64 + 1), &con, &set(&[])).is_empty(), "other programs with these pids");
        assert!(Orphans::from_json(&text, "b").0.is_empty() && Orphans::from_json("", "").0.is_empty() && Orphans::from_json("{\"of\":\"a\"", "a").0.is_empty());
    }
    /// A server, a game or a program with windows among what an ended job left: nothing of that tree is held. The other trees
    /// are; a console's conhost.exe never, and a job by its own name is not asked about.
    #[test]
    fn one_that_serves_others_frees_its_whole_tree() {
        let real = [(11, 0), (12, 11), (13, 12), (14, 11), (21, 0), (22, 21), (23, 21), (31, 0), (32, 31)];
        let what = |p: u32| match p {
            13 | 32 => Left::Free,
            23 => Left::Console,
            _ => Left::Work,
        };
        assert_eq!(own_work([11, 21, 31], &real, &set(&[32]), &what), set(&[21, 22, 31]));
    }
    #[test]
    fn a_pipe_for_others_is_told_from_a_programs_own() {
        let p = |server: bool, n: &str| serves_a_pipe(Some(&[(true, String::new()), (server, n.to_string())]));
        assert!(p(true, r"\memory-bank-1f2e3d4c") && p(true, r"\uvx") && p(true, "?"));
        assert!(!p(false, r"\memory-bank-1f2e3d4c") && !serves_a_pipe(Some(&[])) && serves_a_pipe(None));
        for own in [r"\uv\0-25192", r"\msys-fa7a64b1b35ec2ac-29104-sigwait", r"\fa7a64b1b35ec2ac-29104-pipe-nt-0x1", r"\PSHost.134429621920216002.14612.DefaultAppDomain.powershell", r"\dotnet-diagnostic-77", r"\pyc-7-0-x", r"\python-pipe-14252-1-68985d5cbb90f266", r"\__rust_anonymous_pipe1__.4240.0"] {
            assert!(!p(true, own), "{own}");
        }
    }

    /// The launcher of 2026-12-28 is held like its children, with every script between them. The desktop, a terminal, a
    /// prompt, a Claude session, a script that also runs something else and one with no job left are not.
    #[test]
    fn a_job_launcher_is_held_like_its_children_and_nothing_else_is() {
        let p: &[(u32, u32, &str, &str)] = &[
            (10, 1, "powershell.exe", r#"powershell -NoProfile -File D:\Apps\tools\heavy.ps1 -What "full suite" -Cmd "bash full.sh""#),
            (11, 10, "bash.exe", r#""C:\Program Files\Git\bin\bash.exe" "D:/Apps/heavy.lock.sh""#),
            (12, 11, "node.exe", "node tests/suite.mjs"),
            (13, 12, "node.exe", "a job"),
            (14, 10, "conhost.exe", "conhost.exe 0x4"),
            // explorer > terminal > a prompt > a job
            (20, 1, "explorer.exe", "explorer.exe"),
            (21, 20, "WindowsTerminal.exe", "wt.exe"),
            (22, 21, "powershell.exe", "powershell.exe"),
            (23, 22, "node.exe", "a job"),
            // a Claude session > its shell > a job
            (30, 1, "claude.exe", "claude"),
            (31, 30, "bash.exe", "bash -c -l 'node x'"),
            (32, 31, "node.exe", "a job"),
            // a script that runs a job and a player
            (40, 1, "cmd.exe", "cmd /c evening.bat"),
            (41, 40, "node.exe", "a job"),
            (42, 40, "player.exe", "player.exe"),
            (50, 1, "bash.exe", "bash idle.sh"),
            // the owner's page
            (60, 1, "node.exe", "node page.js"),
            (61, 60, "node.exe", "a job"),
        ];
        let real: Vec<(u32, u32)> = p.iter().map(|x| (x.0, if x.1 == 1 { 0 } else { x.1 })).collect();
        let exe = |q: u32| p.iter().find(|x| x.0 == q).map(|x| x.2.to_string());
        let cmd = |q: u32| p.iter().find(|x| x.0 == q).map(|x| x.3.to_string());
        let jobs = set(&[13, 23, 32, 41, 61]);
        assert_eq!(launchers(&real, &jobs, &[], &exe, &cmd, &|q| q != 60), set(&[10, 11, 12, 31]));
        assert!(launchers(&real, &set(&[]), &[], &exe, &cmd, &|_| true).is_empty());
        // what `hold.skip` or the built-in list names is none, nor is what stands above it; nor a Claude session run by node
        let skip = [regex::Regex::new(r"suite\.mjs").unwrap()];
        assert_eq!(launchers(&real, &jobs, &skip, &exe, &cmd, &|q| q != 60), set(&[31]));
        for (c, yes) in [
            ("node suite.js", true),
            ("node pause-all.ps1.js", false),
            (r"node D:\Apps\npm\node_modules\@anthropic-ai\claude-code\cli.js --resume", false),
            (r#""C:\Program Files\nodejs\node.exe" "D:/Apps/x y/claude-agent-sdk/dist/cli.mjs""#, false),
            (r"node D:\Apps\claude-code-notes\run.js", true),
        ] {
            assert_eq!(!launchers(&[(8, 0), (9, 8)], &set(&[9]), &[], &|_| Some("node.exe".into()), &|_| Some(c.into()), &|_| true).is_empty(), yes, "{c}");
        }
        // held, then one of them or its job may run again: so may every script above it, and no other
        let free = |f: &[u32]| launchers_to_free(&real, &set(&[10, 11, 12, 31]), &set(f), &exe);
        assert_eq!((free(&[13]), free(&[11]), free(&[32])), (set(&[10, 11, 12]), set(&[10, 11]), set(&[31])));
        assert!(free(&[]).is_empty() && free(&[14, 23]).is_empty());
        for (e, c, yes) in [
            ("powershell.exe", "powershell -NoExit -Command . x.ps1", false),
            ("pwsh.exe", "pwsh -ExecutionPolicy Bypass", false),
            ("powershell.exe", "powershell -ExecutionPolicy Bypass -c dir", true),
            ("cmd.exe", "cmd /k build.bat", false),
            ("cmd.exe", r#"C:\Windows\system32\cmd.exe /d /s /c "npm test""#, true),
            ("bash.exe", "bash --login -i", false),
            ("bash.exe", "bash -lc make", true),
            ("node.exe", "node", false),
            ("node.exe", "node -e 1", true),
            ("python3.12.exe", "python -m pytest", true),
            ("python.exe", "python", false),
            ("pythonw.exe", "pythonw.exe app.pyw", false),
            ("pythonw3.13.exe", "pythonw3.13 app.py", false),
            ("code.exe", "code x.js", false),
        ] {
            assert_eq!(scripted(e, c), yes, "{c}");
        }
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