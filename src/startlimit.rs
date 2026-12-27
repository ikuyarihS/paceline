//! Heavy jobs wait at their start while RAM is short. Pausing a job that runs does not give its RAM back, so the help has
//! to come before a job takes it: a NEW heavy job of yours is paused at first sight until there is room, first come first
//! served. It never pauses a job that runs and ends nothing (that is the memory rule, `hold.memory`, which has nothing to
//! do with this). The rules decide from plain numbers; the engine reads those and acts through the one Enforcer.
//!
//! What keeps it harmless: one heavy job always runs; a start waits `wait_ms` at most, and all starts of one command
//! together no longer than that, because the programs that start these jobs give up after 120 s; one that only waits for
//! another (a parent for its child, one half of a pipe for the other) does not count as running, so nothing waits for it.
//! Every clock here is `util::awake_secs` in ms.
use crate::jobs::{gb, Key};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Journal name of these waits.
pub const START: &str = "hold-start";
/// A command that takes this much RAM is heavy; anything under it never waits.
pub const HEAVY_MB: f64 = 300.0;
/// Only a process this young is a new start (a sample comes every 1 to 5 s).
const NEW_SECS: f64 = 10.0;
/// A heavy job this long after its start has taken what it takes.
const TAKES_MS: u64 = 120_000;
/// It used no CPU for this long: it waits for something itself, and nothing waits for it.
const IDLE_MS: u64 = 8_000;
const BUSY_CPU: f64 = 0.2;
/// A command younger than this may still be given up by the program that started it.
const COMMAND_SECS: f64 = 120.0;
/// Two programs of one shell started this close together are the two halves of a pipe.
const PIPE_100NS: u64 = 20_000_000;
/// Switched off: this many go on at one look.
const OFF_STEP: usize = 3;

// ---------- commands ----------

/// The words of a command line, quotes taken off.
pub fn words(cmd: &str) -> Vec<String> {
    let (mut out, mut w, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in cmd.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any || !w.is_empty() {
                    out.push(std::mem::take(&mut w));
                }
                any = false;
            }
            c => w.push(c),
        }
    }
    if any || !w.is_empty() {
        out.push(w);
    }
    out
}
fn stem(path: &str) -> String {
    let n = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    [".exe", ".cmd", ".bat", ".ps1", ".mjs", ".cjs", ".js", ".mts", ".ts", ".py"].iter().find_map(|e| n.strip_suffix(e)).unwrap_or(&n).to_string()
}
/// "node_modules/@playwright/test/cli.js" is playwright: a file name that says nothing gives way to its package.
fn script_name(path: &str) -> String {
    let s = stem(path);
    if !["cli", "index", "main", "bin", "run", "start"].contains(&s.as_str()) {
        return s;
    }
    let p = path.replace('\\', "/").to_ascii_lowercase();
    p.rsplit_once("node_modules/").and_then(|(_, r)| r.split('/').next()).map(|x| x.trim_start_matches('@').to_string()).unwrap_or(s)
}

/// What a command line runs: the program or, for an interpreter, its script; and the words after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Runs {
    pub exe: String,
    /// Lower case, without folder and ending. Empty: a command given in the line itself ("node -e ...").
    pub name: String,
    pub rest: Vec<String>,
    /// npm, npx and their like: it starts the program and hands its output on.
    pub wrapper: bool,
}
impl Runs {
    pub fn of(exe: &str, cmd: Option<&str>) -> Runs {
        let mut w = words(cmd.unwrap_or("")).into_iter().skip(1).peekable();
        let program = stem(exe);
        let mut r = Runs { exe: exe.to_ascii_lowercase(), name: program.clone(), rest: vec![], wrapper: false };
        let python = program.starts_with("python") || program == "py";
        if !python && !["node", "bun", "deno"].contains(&program.as_str()) {
            r.rest = w.collect();
            return r;
        }
        r.name.clear();
        let mut flags = Vec::new();
        while let Some(x) = w.next() {
            if python && x == "-m" {
                r.name = w.next().unwrap_or_default().to_ascii_lowercase();
                break;
            }
            if x.starts_with('-') {
                if ["-e", "-p", "-c", "--eval", "--print", "-"].contains(&x.as_str()) {
                    break;
                }
                if ["-r", "--require", "--import", "--loader", "-X", "-W"].contains(&x.as_str()) {
                    w.next();
                }
                flags.push(x);
                continue;
            }
            r.name = script_name(&x);
            break;
        }
        r.rest = w.collect();
        // a package runner: what it runs is the next word
        if ["npx", "npx-cli", "npm", "npm-cli", "pnpm", "yarn"].contains(&r.name.as_str()) {
            r.wrapper = true;
            let skip = |x: &&String| !x.starts_with('-') && !["exec", "x", "dlx"].contains(&x.as_str());
            if let Some(i) = r.rest.iter().position(|x| skip(&x)).filter(|i| r.name.starts_with("npx") || r.rest[..*i].iter().any(|x| !x.starts_with('-'))) {
                r.name = script_name(&r.rest[i]);
                r.rest.drain(..=i);
            }
        }
        if flags.iter().any(|f| f == "--test") {
            r.rest.insert(0, "--test".into());
        }
        r
    }
    /// The first word after the name that is no flag.
    fn sub(&self) -> &str {
        self.rest.iter().find(|x| !x.starts_with('-')).map_or("", |x| x.as_str())
    }
    fn has(&self, flag: &str) -> bool {
        self.rest.iter().any(|x| x.starts_with(flag))
    }
    /// A browser, or the program that drives one: its open port is for the test that steers it.
    pub fn browser(&self) -> bool {
        const B: &[&str] = &["chrome", "msedge", "chromium", "firefox", "brave", "opera", "vivaldi", "chrome-headless-shell", "headless_shell", "msedgewebview2", "chromedriver", "msedgedriver", "geckodriver"];
        B.contains(&stem(&self.exe).as_str()) || self.has("--remote-debugging-p")
    }
    /// A part of a program that is started already (a browser's page, a tool's worker): it is counted with that program.
    fn part(&self) -> bool {
        self.has("--type=") || self.has("-contentproc")
    }
    pub fn test_runner(&self) -> bool {
        ["jest", "vitest", "mocha", "ava", "tap", "karma", "cypress", "playwright", "pytest", "unittest", "nose2"].contains(&self.name.as_str()) || self.rest.first().is_some_and(|x| x == "--test" || x == "test")
    }
    /// A well-known dev server, told by its command alone, from its first second.
    pub fn dev_server(&self) -> bool {
        let (n, s) = (self.name.as_str(), self.sub());
        // these serve unless a word says otherwise, and that word may come after a flag's value (`vite --mode x build`)
        let any = |w: &[&str]| self.rest.iter().any(|x| w.contains(&x.as_str()));
        let says = any(&["--help", "-h", "--version", "-v"]);
        match n {
            "vite" | "astro" | "nuxt" | "nuxi" | "parcel" => !says && (["dev", "serve", "preview"].contains(&s) || !any(&["build", "optimize", "check", "generate", "prepare", "sync", "add", "typecheck", "analyze", "info", "telemetry", "upgrade"])),
            "next" => !says && (["dev", "start"].contains(&s) || !any(&["build", "lint", "export", "info", "telemetry", "upgrade", "typegen"])),
            "webpack" | "webpack-cli" => any(&["serve", "server", "s"]),
            "ng" | "vue-cli-service" | "jekyll" | "docusaurus" => ["serve", "start"].contains(&s),
            "react-scripts" | "react-scripts-start" => s == "start",
            "storybook" | "wrangler" | "remix" | "start-storybook" => s == "dev" || n == "start-storybook",
            "gatsby" => ["develop", "serve"].contains(&s),
            "hugo" => ["server", "serve"].contains(&s),
            "webpack-dev-server" | "http-server" | "live-server" | "serve" | "browser-sync" | "http.server" | "uvicorn" | "gunicorn" | "hypercorn" | "waitress" => true,
            "flask" => self.rest.iter().any(|x| x == "run"),
            "streamlit" => s == "run",
            "manage" => s == "runserver",
            _ => false,
        }
    }
    /// A script that names itself a server: counted as one from the moment it listens.
    pub fn named_server(&self) -> bool {
        self.name.split(['-', '_', '.']).any(|w| ["server", "serve", "devserver"].contains(&w))
    }

    /// The kind of command its RAM is learned for; None: nothing to know it by again, a shell or a package runner.
    pub fn kind(&self) -> Option<String> {
        if self.name.is_empty() || self.wrapper || crate::safety::is_shell(&self.exe) || self.part() {
            return None;
        }
        // digits in a script's name are a run's number or a date
        let plain = |x: &str| x.chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).take(48).collect::<String>();
        let mut k = self.exe.clone();
        if stem(&self.exe) != self.name {
            k += &format!(" {}", plain(&self.name));
        }
        if let Some(i) = self.rest.iter().position(|x| x == "--crate-name") {
            k += &format!(" {}", plain(self.rest.get(i + 1).map_or("", |x| x.as_str())));
        } else if self.browser() {
            k += if self.has("--headless") || self.has("-headless") { " headless" } else { "" };
        } else if let Some(x) = Some(self.sub()).filter(|x| (2..=20).contains(&x.len()) && x.chars().all(|c| c.is_ascii_lowercase() || c == '-' || c == ':')) {
            k += &format!(" {x}");
        }
        Some(k)
    }
    /// A sensible first guess for the known heavy ones, MB, until this PC has seen what they take.
    fn guess(&self) -> Option<f64> {
        let s = self.sub();
        let by_exe = match stem(&self.exe).as_str() {
            "rustc" => 700.0,
            "link" | "lld-link" | "rust-lld" | "ld" | "ld.lld" => 800.0,
            "cl" | "clang" | "clang++" | "clang-cl" | "cc1" | "cc1plus" | "gcc" | "g++" | "compile" => 400.0,
            "msbuild" | "vbcscompiler" | "csc" => 500.0,
            "dotnet" if ["build", "test", "publish", "run"].contains(&s) => 600.0,
            "java" | "javaw" | "kotlinc" => 1000.0,
            _ if self.browser() && !stem(&self.exe).ends_with("driver") && (self.has("--headless") || self.has("-headless") || self.has("--remote-debugging-p")) => 900.0,
            _ => 0.0,
        };
        let by_name = match self.name.as_str() {
            "tsc" | "rollup" | "vue-tsc" => 800.0,
            "webpack" | "webpack-cli" | "vite" | "parcel" | "nuxt" | "nuxi" | "astro" => 1000.0,
            "next" | "ng" => 1500.0,
            "jest" | "vitest" | "eslint" | "cypress" => 600.0,
            "mocha" | "karma" | "playwright" | "pytest" => 500.0,
            _ => 0.0,
        };
        Some(f64::max(by_exe, by_name)).filter(|x| *x > 0.0)
    }
}

/// Programs the owner types in or starts others from by hand.
const TERMINALS: &[&str] = &[
    "explorer.exe", "windowsterminal.exe", "openconsole.exe", "wezterm-gui.exe", "alacritty.exe", "conemu64.exe", "conemu.exe", "conemuc64.exe", "mintty.exe", "tabby.exe", "hyper.exe",
    "powershell_ise.exe", "sshd.exe", "code.exe", "code - insiders.exe", "cursor.exe", "windsurf.exe", "devenv.exe", "idea64.exe", "pycharm64.exe", "webstorm64.exe", "rider64.exe",
];
/// Started from the owner's own terminal (or desktop) by hand: not by a claude.exe that sits in between.
pub fn by_hand(pid: u32, parent: &HashMap<u32, u32>, exe_of: &HashMap<u32, String>) -> bool {
    let mut at = pid;
    for _ in 0..64 {
        let Some(up) = parent.get(&at).copied().filter(|p| *p > 4 && *p != at) else { return false };
        let Some(exe) = exe_of.get(&up) else { return false };
        if crate::engine::is_claude(exe) {
            return false;
        }
        if TERMINALS.contains(&exe.to_ascii_lowercase().as_str()) {
            return true;
        }
        at = up;
    }
    false
}

// ---------- what each kind of command took before ----------

const KINDS_MAX: usize = 300;
const SERVERS_MAX: usize = 200;
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Took {
    pub mb: f64,
    pub n: u32,
    pub last: u64,
}
/// data/heavy.json. A bad file is no knowledge, never an error.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Learned {
    pub kinds: BTreeMap<String, Took>,
    /// command lines that served a page or started what did, by `jobs::Served::id`: the servers' ids, and when last
    pub servers: BTreeMap<String, (Vec<String>, u64)>,
}
impl Learned {
    /// The command line `id` is the server `of`, or started it. True when that is new.
    pub fn serves(&mut self, id: &str, of: &str, now: u64) -> bool {
        let x = self.servers.entry(id.to_string()).or_default();
        x.1 = now;
        if x.0.iter().any(|o| o == of) {
            return false;
        }
        x.0.push(of.to_string());
        // a monorepo's one command starts dozens
        if x.0.len() > 40 {
            x.0.remove(0);
        }
        while self.servers.len() > SERVERS_MAX {
            let Some(old) = self.servers.iter().min_by_key(|x| x.1 .1).map(|x| x.0.clone()) else { break };
            self.servers.remove(&old);
        }
        true
    }
    pub fn server(&self, id: &str) -> Vec<String> {
        self.servers.get(id).map(|x| x.0.clone()).unwrap_or_default()
    }
    pub fn file(data: &std::path::Path) -> std::path::PathBuf {
        data.join("heavy.json")
    }
    /// Up at once, down slowly, from the guess on: one short run does not make a compiler light.
    pub fn note(&mut self, kind: &str, mb: f64, now: u64) {
        // small ones are kept only where the guess says something else
        let guess = guessed(kind);
        if mb < HEAVY_MB / 3.0 && !self.kinds.contains_key(kind) && guess.is_none() {
            return;
        }
        let t = self.kinds.entry(kind.to_string()).or_insert(Took { mb: guess.unwrap_or(0.0), ..Default::default() });
        t.mb = if mb >= t.mb { mb } else { t.mb * 0.7 + mb * 0.3 }.round();
        (t.n, t.last) = (t.n.saturating_add(1), now);
        while self.kinds.len() > KINDS_MAX {
            let Some(old) = self.kinds.iter().min_by_key(|x| x.1.last).map(|x| x.0.clone()) else { break };
            self.kinds.remove(&old);
        }
    }
    fn expects(&self, kind: Option<&str>, runs: &Runs) -> f64 {
        match kind {
            None => 0.0,
            Some(k) => self.kinds.get(k).map(|t| t.mb).or_else(|| runs.guess()).unwrap_or(0.0),
        }
    }
}
fn guessed(kind: &str) -> Option<f64> {
    let mut w = kind.split(' ');
    let exe = w.next().unwrap_or("").to_string();
    let rest: Vec<String> = w.map(String::from).collect();
    let name = if ["node.exe", "bun.exe", "deno.exe"].contains(&exe.as_str()) || exe.starts_with("py") { rest.first().cloned().unwrap_or_default() } else { stem(&exe) };
    Runs { exe, name, rest, wrapper: false }.guess()
}

// ---------- the queue ----------

/// One job process at this look.
#[derive(Clone, Debug, Default)]
pub struct Job {
    pub pid: u32,
    pub created: u64,
    /// Its real parent's pid, 0 when that one is gone.
    pub parent: u32,
    pub exe: String,
    pub cmd: Option<String>,
    pub age_secs: f64,
    /// RAM only it uses now, MB.
    pub ram_mb: f64,
    /// % of the whole CPU since the last look.
    pub cpu: f64,
    /// It may wait: a job that may be paused, no server, not started by hand.
    pub may_wait: bool,
    /// Paused now, by whichever part.
    pub paused: bool,
    /// claude.exe or a server: no job at work that others wait for, and what it takes is not learned.
    pub apart: bool,
}
impl Job {
    fn key(&self) -> Key {
        (self.pid, self.created)
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Wait(u32, String),
    Go(u32, String),
}

struct Known {
    kind: Option<String>,
    part: bool,
    apart: bool,
    expect: f64,
    peak: f64,
    /// since when it runs: its start, or the end of its wait
    from: u64,
    busy: u64,
    ran: bool,
}
struct Waits {
    key: Key,
    since: u64,
    /// the command it belongs to (`unit`)
    unit: Key,
    /// the shell that started it, 0 = another program did
    pipe: u32,
}
/// What the last look counted, for the on/off test and the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Counts {
    pub waits: u64,
    pub waited_ms: u64,
    /// heavy jobs that ended
    pub done: u64,
}

#[derive(Default)]
pub struct StartLimit {
    known: HashMap<Key, Known>,
    waits: Vec<Waits>,
    /// how long starts of one command have waited together, ms
    spent: HashMap<Key, u64>,
    pub learned: Learned,
    pub changed: bool,
    last: Option<u64>,
    near: bool,
    pub counts: Counts,
}

impl StartLimit {
    pub fn new(learned: Learned) -> StartLimit {
        StartLimit { learned, ..Default::default() }
    }
    /// It keeps this one waiting now.
    pub fn holds(&self, pid: u32) -> bool {
        self.waits.iter().any(|w| w.key.0 == pid)
    }
    pub fn knows(&self, k: Key) -> bool {
        self.known.contains_key(&k)
    }
    /// It follows no job: nothing to be asked for.
    pub fn idle(&self) -> bool {
        self.known.is_empty()
    }
    pub fn waiting(&self) -> usize {
        self.waits.len()
    }
    /// RAM is about to matter while heavy jobs run: the engine looks every second, so a new one is met early.
    pub fn near(&self) -> bool {
        self.near
    }
    /// The engine could not pause it: it runs.
    pub fn forget(&mut self, pid: u32, ms: u64) {
        self.waits.retain(|w| w.key.0 != pid);
        for (_, k) in self.known.iter_mut().filter(|k| k.0 .0 == pid) {
            (k.from, k.busy, k.ran) = (ms, ms, true);
        }
    }
    /// Another part takes the jobs over (a game began): the waits are over, their pauses are the engine's to end.
    pub fn stand_down(&mut self, ms: u64) -> Vec<u32> {
        let v: Vec<u32> = self.waits.iter().map(|w| w.key.0).collect();
        v.iter().for_each(|p| self.forget(*p, ms));
        v
    }

    /// One look. `free_mb` None = not read: nothing new waits. `off`: why nothing may wait now, if so.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, ms: u64, now: u64, free_mb: Option<f64>, total_mb: f64, jobs: &[Job], off: Option<&str>, wait_ms: u64) -> Vec<Step> {
        let mut out = Vec::new();
        let first = self.last.is_none();
        let dt = ms.saturating_sub(self.last.replace(ms).unwrap_or(ms));
        let by: HashMap<u32, &Job> = jobs.iter().map(|j| (j.pid, j)).collect();
        let alive = |k: &Key| by.get(&k.0).is_some_and(|j| j.created == k.1);

        // what ended: what it took is learned, unless it never ran
        self.waits.retain(|w| alive(&w.key));
        let gone: Vec<Key> = self.known.keys().filter(|k| !alive(k)).copied().collect();
        for k in gone {
            // what a server took says nothing about a job
            let Some(x) = self.known.remove(&k).filter(|x| x.ran && !x.apart) else { continue };
            self.counts.done += (x.peak >= HEAVY_MB) as u64;
            if let Some(kind) = &x.kind {
                self.learned.note(kind, x.peak, now);
                self.changed = true;
            }
        }
        let units: HashSet<Key> = self.waits.iter().map(|w| w.unit).collect();
        self.spent.retain(|u, _| alive(u) || units.contains(u));
        for u in &units {
            *self.spent.entry(*u).or_insert(0) += dt;
        }
        self.counts.waited_ms += dt * self.waits.len() as u64;

        // parents first: a child asks what its parent does
        let mut order: Vec<&Job> = jobs.iter().collect();
        order.sort_by_key(|j| (j.created, j.pid));
        let mut fresh: Vec<&Job> = Vec::new();
        let mut parts: HashMap<u32, f64> = HashMap::new();
        for j in &order {
            let k = self.known.entry(j.key()).or_insert_with(|| {
                let runs = Runs::of(&j.exe, j.cmd.as_deref());
                let kind = runs.kind();
                fresh.push(*j);
                Known { expect: self.learned.expects(kind.as_deref(), &runs), kind, part: runs.part(), apart: j.apart, peak: 0.0, from: ms.saturating_sub((j.age_secs.max(0.0) * 1000.0) as u64), busy: ms, ran: true }
            });
            k.apart |= j.apart;
            if j.cpu >= BUSY_CPU {
                k.busy = ms;
            }
            if k.part {
                *parts.entry(j.parent).or_insert(0.0) += j.ram_mb;
            }
        }
        let took = |j: &Job| j.ram_mb + parts.get(&j.pid).copied().unwrap_or(0.0);
        for j in &order {
            let t = took(j);
            if let Some(k) = self.known.get_mut(&j.key()) {
                k.peak = k.peak.max(t);
            }
        }

        let low = crate::memory::low_ram_mb(total_mb);
        let mut waiting: HashSet<Key> = self.waits.iter().map(|w| w.key).collect();
        // what heavy jobs that run will still take
        let still = |known: &HashMap<Key, Known>, waiting: &HashSet<Key>| -> f64 {
            // one the limit just let go still reads as paused at this look, and has its RAM still to take
            order.iter().filter(|j| !waiting.contains(&j.key())).filter_map(|j| known.get(&j.key()).map(|k| (j, k))).filter(|(j, k)| (!j.paused || k.from == ms) && k.expect >= HEAVY_MB && ms.saturating_sub(k.from) < TAKES_MS).map(|(j, k)| (k.expect - took(j)).max(0.0)).sum()
        };
        let above = |j: &Job| {
            let (mut v, mut at) = (HashSet::new(), j.parent);
            while let Some(q) = by.get(&at).filter(|q| q.pid != j.pid && !v.contains(&q.pid)) {
                v.insert(q.pid);
                at = q.parent;
            }
            v
        };
        // a heavy job that does something, besides this one and those that wait for it
        let others = |known: &HashMap<Key, Known>, waiting: &HashSet<Key>, me: &Job| {
            let up = above(me);
            order.iter().filter(|j| j.pid != me.pid && !up.contains(&j.pid) && !waiting.contains(&j.key())).any(|j| known.get(&j.key()).is_some_and(|k| !k.part && !k.apart && (!j.paused || k.from == ms) && k.expect.max(k.peak) >= HEAVY_MB && ms.saturating_sub(k.busy.max(k.from)) < IDLE_MS))
        };
        let room = |known: &HashMap<Key, Known>, waiting: &HashSet<Key>, me: &Job| free_mb.is_some_and(|f| f - still(known, waiting) - known.get(&me.key()).map_or(0.0, |k| k.expect) >= low);

        // those that wait, in their order; the first one that stays keeps the ones behind it
        let (mut blocked, mut let_off) = (false, 0);
        let mut halves: Vec<(u32, u64)> = Vec::new();
        for w in std::mem::take(&mut self.waits) {
            let me = by[&w.key.0];
            let waited = ms.saturating_sub(w.since);
            let spent = self.spent.get(&w.unit).copied().unwrap_or(0).max(waited);
            let s = waited.div_ceil(1000);
            let why = if spent >= wait_ms {
                Some(format!("it waited {s} s, as long as a start may: it runs now"))
            } else if let Some(o) = off {
                let_off += 1;
                (let_off <= OFF_STEP).then(|| format!("{o}: it runs now"))
            } else if halves.iter().any(|h| h.0 == w.pipe && h.1.abs_diff(w.key.1) < PIPE_100NS) {
                Some(format!("the other half of its pipe runs: it runs too, after {s} s"))
            } else if blocked {
                None
            } else if !others(&self.known, &waiting, me) {
                Some(format!("no other heavy job is at work: it runs after {s} s"))
            } else if room(&self.known, &waiting, me) {
                Some(format!("there is RAM for it now: it runs after {s} s"))
            } else {
                None
            };
            match why {
                Some(t) => {
                    waiting.remove(&w.key);
                    halves.extend((w.pipe != 0).then_some((w.pipe, w.key.1)));
                    if let Some(k) = self.known.get_mut(&w.key) {
                        (k.from, k.busy, k.ran) = (ms, ms, true);
                    }
                    out.push(Step::Go(w.key.0, t));
                }
                None => {
                    blocked = true;
                    self.waits.push(w);
                }
            }
        }

        // new starts: heavy, may be touched, and their RAM is not taken yet. One that is not judged yet is no running job
        fresh.retain(|j| {
            let k = &self.known[&j.key()];
            !first && off.is_none() && free_mb.is_some() && k.expect >= HEAVY_MB && !k.part && j.may_wait && !j.paused && j.age_secs <= NEW_SECS && took(j) <= (k.expect * 0.4).max(100.0)
        });
        waiting.extend(fresh.iter().map(|j| j.key()));
        for j in fresh {
            let k = &self.known[&j.key()];
            if !others(&self.known, &waiting, j) || !blocked && room(&self.known, &waiting, j) {
                waiting.remove(&j.key());
                continue;
            }
            // the other half of a pipe runs already: that one would wait for this one
            let shell = by.get(&j.parent).is_some_and(|p| crate::safety::is_shell(&p.exe));
            if shell && order.iter().any(|q| q.pid != j.pid && q.parent == j.parent && !waiting.contains(&q.key()) && q.created.abs_diff(j.created) < PIPE_100NS) {
                waiting.remove(&j.key());
                continue;
            }
            // the topmost program of its command that is young enough to be given up
            let mut unit = j.key();
            let mut at = j.parent;
            while let Some(q) = by.get(&at).filter(|q| q.age_secs <= COMMAND_SECS && !crate::engine::is_claude(&q.exe) && q.key() != unit) {
                unit = q.key();
                at = q.parent;
            }
            if self.spent.get(&unit).is_some_and(|s| *s >= wait_ms) {
                waiting.remove(&j.key());
                continue;
            }
            let more = still(&self.known, &waiting);
            let free = free_mb.unwrap_or(0.0);
            let why = format!(
                "RAM is short: {} free{}, and this start usually takes {}. It waits its turn, {} s at most",
                gb(free),
                if more >= 100.0 { format!(", {} of it for jobs that run", gb(more)) } else { String::new() },
                gb(k.expect),
                wait_ms / 1000
            );
            blocked = true;
            self.waits.push(Waits { key: j.key(), since: ms, unit, pipe: if shell { j.parent } else { 0 } });
            if let Some(k) = self.known.get_mut(&j.key()) {
                k.ran = false;
            }
            self.counts.waits += 1;
            out.push(Step::Wait(j.pid, why));
        }
        let heavy = self.known.values().any(|k| !k.apart && k.expect >= HEAVY_MB && ms.saturating_sub(k.busy) < IDLE_MS);
        self.near = !self.waits.is_empty() || heavy && off.is_none() && free_mb.is_some_and(|f| f < low * 1.5);
        out
    }
}

// ---------- the on/off test ----------

/// One block of the test, as stored (kind "limits").
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Block {
    pub ts: u64,
    pub end: u64,
    pub on: bool,
    pub minutes: u64,
    /// false: Paceline or the test stopped in the middle of it
    pub whole: bool,
    /// time that was measured in it (the PC awake, the engine looking)
    pub secs: f64,
    pub ram_short_secs: f64,
    /// pages read back from disk
    pub pages_read: f64,
    /// how late a normal program got its turn: the mean of the 19-of-20 figures, and the worst of them
    pub late_ms: Option<f64>,
    pub late_worst_ms: Option<f64>,
    pub waits: u64,
    pub waited_secs: f64,
    pub heavy_done: u64,
    pub game_secs: f64,
}
/// What one look adds to a block.
#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub ram_short: bool,
    pub pageins: f64,
    pub late_ms: Option<f64>,
    pub game: bool,
}
#[derive(Default)]
pub struct Test {
    now: Option<(u64, Block)>,
    last: u64,
    late: (f64, u32, f64),
    from: Counts,
}
/// Block number `k`: on, off, off, on, so a slow change over the day falls on both alike. Every other group of four or so
/// is the other way round (off, on, on, off), or the same hours of every day would always be the same.
fn arm(k: u64) -> bool {
    let turned = (k / 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 63 == 1;
    matches!(k % 4, 0 | 3) != turned
}
impl Test {
    /// The limit is off in this block of the test. `minutes` 0: no test.
    pub fn off_now(minutes: u64, now: u64) -> bool {
        minutes > 0 && !arm(now / (minutes * 60))
    }
    /// One look; a block that ended.
    pub fn tick(&mut self, minutes: u64, now: u64, ms: u64, l: Look, c: Counts) -> Option<Block> {
        let k = (minutes > 0).then(|| now / (minutes.max(1) * 60));
        let dt = ms.saturating_sub(std::mem::replace(&mut self.last, ms));
        let mut ended = None;
        if self.now.as_ref().map(|x| (x.0, x.1.minutes)) != k.map(|k| (k, minutes)) {
            ended = self.close(now, c, k.is_some_and(|k| self.now.as_ref().is_some_and(|x| x.0 + 1 == k && x.1.minutes == minutes && now.saturating_sub(x.1.ts) + 60 >= minutes * 60)));
            self.now = k.map(|k| (k, Block { ts: now, on: arm(k), minutes, ..Default::default() }));
            (self.from, self.late) = (c, (0.0, 0, 0.0));
            return ended;
        }
        let Some((_, b)) = &mut self.now else { return ended };
        b.end = now;
        // nobody looked in between (sleep, a stuck engine): that time is not measured
        if dt > crate::jobs::GAP_MS {
            return ended;
        }
        let s = dt as f64 / 1000.0;
        b.secs += s;
        b.ram_short_secs += if l.ram_short { s } else { 0.0 };
        b.pages_read += l.pageins * s;
        b.game_secs += if l.game { s } else { 0.0 };
        if let Some(x) = l.late_ms {
            self.late = (self.late.0 + x, self.late.1 + 1, self.late.2.max(x));
        }
        ended
    }
    fn close(&mut self, now: u64, c: Counts, whole: bool) -> Option<Block> {
        let (_, mut b) = self.now.take()?;
        let r = |x: f64| (x * 10.0).round() / 10.0;
        (b.end, b.whole) = (now, whole);
        (b.waits, b.waited_secs, b.heavy_done) = (c.waits - self.from.waits, r((c.waited_ms - self.from.waited_ms) as f64 / 1000.0), c.done - self.from.done);
        (b.secs, b.ram_short_secs, b.pages_read, b.game_secs) = (r(b.secs), r(b.ram_short_secs), b.pages_read.round(), r(b.game_secs));
        if self.late.1 > 0 {
            (b.late_ms, b.late_worst_ms) = (Some(r(self.late.0 / self.late.1 as f64)), Some(r(self.late.2)));
        }
        (b.secs > 0.0).then_some(b)
    }
    /// The engine ends: the block that runs is stored as it is.
    pub fn finish(&mut self, now: u64, c: Counts) -> Option<Block> {
        self.close(now, c, false)
    }
    pub fn json(&self) -> serde_json::Value {
        self.now.as_ref().map_or(serde_json::Value::Null, |(_, b)| serde_json::json!({"on": b.on, "minutes": b.minutes, "since": b.ts}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: f64 = 1024.0;
    const WAIT: u64 = 45_000;

    fn job(pid: u32, parent: u32, exe: &str, cmd: &str, age: f64, ram: f64) -> Job {
        Job { pid, created: 1_000_000_000 * pid as u64, parent, exe: exe.into(), cmd: Some(format!("{exe} {cmd}")), age_secs: age, ram_mb: ram, cpu: 5.0, may_wait: true, paused: false, apart: false }
    }
    fn tsc(pid: u32, age: f64, ram: f64) -> Job {
        job(pid, 0, "node.exe", r"D:\Apps\node_modules\typescript\bin\tsc -p .", age, ram)
    }
    fn waits(s: &[Step]) -> Vec<u32> {
        s.iter().filter_map(|x| if let Step::Wait(p, _) = x { Some(*p) } else { None }).collect()
    }
    fn goes(s: &[Step]) -> Vec<u32> {
        s.iter().filter_map(|x| if let Step::Go(p, _) = x { Some(*p) } else { None }).collect()
    }
    /// One heavy job at work on a 32 GB PC with 3.5 GB free.
    fn busy() -> StartLimit {
        let mut l = StartLimit::default();
        assert!(l.update(0, 100, Some(3.5 * GB), 32.0 * GB, &[tsc(1, 60.0, 700.0)], None, WAIT).is_empty(), "what runs at the first look never waits");
        l
    }

    #[test]
    fn commands_are_known_by_what_they_run() {
        let k = |exe: &str, c: &str| Runs::of(exe, Some(&format!("\"C:\\Apps y\\{exe}\" {c}"))).kind();
        assert_eq!(k("git.exe", "status").as_deref(), Some("git.exe status"));
        assert_eq!(k("node.exe", r#""D:\Apps b\node_modules\vitest\vitest.mjs" run --pool forks"#).as_deref(), Some("node.exe vitest run"));
        assert_eq!(k("node.exe", r"--max-old-space-size=4096 D:\Apps\node_modules\@playwright\test\cli.js test").as_deref(), Some("node.exe playwright test"));
        assert_eq!(k("python.exe", "-X utf8 -m pytest tests/a.py").as_deref(), Some("python.exe pytest"));
        assert_eq!(k("python.exe", "run-20261227.py").as_deref(), Some("python.exe run-########"));
        assert_eq!(k("rustc.exe", "--crate-name paceline --edition=2021").as_deref(), Some("rustc.exe paceline"));
        assert_eq!(k("cargo.exe", "test --offline").as_deref(), Some("cargo.exe test"));
        assert_eq!(k("node.exe", "-e \"console.log(1)\""), None, "nothing to know it by again");
        assert_eq!(k("bash.exe", "-c \"tsc -p .\""), None);
        assert_eq!(k("chrome.exe", "--headless=new --type=renderer"), None, "a page is counted with its browser");
        assert_eq!(Runs::of("node.exe", Some("node C:/Apps/npx-cli.js --yes vite --port 3")).name, "vite");
        assert!(Runs::of("node.exe", Some("node C:/Apps/npm-cli.js exec -- vite")).dev_server());
        for (c, yes) in [("vite", true), ("vite --port 3000", true), ("vite --mode production build", false), ("vite build", false), ("vite preview --outDir build", true), ("parcel serve src/index.html --dist-dir build", true), ("next dev --dir build", true), ("next", true), ("next -p 3000", true), ("next --turbo dev", true), ("next build", false), ("next --debug lint", false),
            ("webpack --config a.js serve", true), ("webpack --config a.js", false), ("nuxi typecheck", false), ("astro --root site check", false), ("vite --version", false)] {
            assert_eq!(Runs::of("node.exe", Some(&format!("node C:/Apps/npx-cli.js {c}"))).dev_server(), yes, "{c}");
        }
        assert_eq!(k("node.exe", "C:/Apps/npm-cli.js run dev"), None, "it only starts the program");
        let heavy = |exe: &str, c: &str| Learned::default().expects(Runs::of(exe, Some(&format!("{exe} {c}"))).kind().as_deref(), &Runs::of(exe, Some(&format!("{exe} {c}")))) >= HEAVY_MB;
        for (e, c) in [("rustc.exe", "--crate-name x"), ("node.exe", "a/node_modules/typescript/bin/tsc"), ("chrome.exe", "--headless=new --remote-debugging-port=0"), ("node.exe", "a/node_modules/vite/bin/vite.js build"), ("python.exe", "-m pytest")] {
            assert!(heavy(e, c), "{e} {c}");
        }
        for (e, c) in [("git.exe", "status"), ("node.exe", "script.js"), ("cargo.exe", "build"), ("bash.exe", "-c x"), ("chrome.exe", "https://x"), ("chromedriver.exe", "--port=1")] {
            assert!(!heavy(e, c), "{e} {c}");
        }
    }
    /// The case it is for, and the ones it must leave alone.
    #[test]
    fn a_new_heavy_job_waits_while_ram_is_short_and_nothing_else_does() {
        let mut l = busy();
        let run = tsc(1, 62.0, 700.0);
        let now = [run.clone(), tsc(2, 1.0, 40.0), job(3, 0, "git.exe", "status", 0.5, 8.0), job(4, 0, "node.exe", "short.js", 0.5, 30.0), Job { may_wait: false, ..tsc(5, 1.0, 40.0) }, tsc(6, 1.0, 600.0), tsc(7, 40.0, 40.0)];
        let s = l.update(2_000, 102, Some(3.5 * GB), 32.0 * GB, &now, None, WAIT);
        assert_eq!(waits(&s), [2], "a light one, one that may not wait, one that took its RAM and an older one run on: {s:?}");
        assert!(matches!(&s[0], Step::Wait(_, w) if w.contains("3.5 GB free") && w.contains("45 s at most") && w.len() < 160), "{s:?}");
        // room to spare: nothing waits
        let mut l = busy();
        assert!(l.update(2_000, 102, Some(9.0 * GB), 32.0 * GB, &[run.clone(), tsc(2, 1.0, 40.0)], None, WAIT).is_empty());
        // enough now, but not once the running jobs have taken theirs
        let mut l = busy();
        let many: Vec<Job> = (10..16).map(|p| tsc(p, 1.0, 40.0)).collect();
        let s = l.update(2_000, 102, Some(6.0 * GB), 32.0 * GB, &[vec![run.clone()], many].concat(), None, WAIT);
        assert_eq!(waits(&s), [13, 14, 15], "three fit into what is over 3.2 GB");
        // not read, switched off, or the first look
        for (free, off) in [(None, None), (Some(1000.0), Some("switched off"))] {
            assert!(busy().update(2_000, 102, free, 32.0 * GB, &[run.clone(), tsc(2, 1.0, 40.0)], off, WAIT).is_empty());
        }
        // the same on a 16 GB laptop
        let mut l = StartLimit::default();
        l.update(0, 100, Some(2.4 * GB), 16.0 * GB, &[run.clone()], None, WAIT);
        assert_eq!(waits(&l.update(2_000, 102, Some(2.4 * GB), 16.0 * GB, &[run, tsc(2, 1.0, 40.0)], None, WAIT)), [2]);
    }
    #[test]
    fn one_heavy_job_always_runs() {
        let mut l = StartLimit::default();
        l.update(0, 100, Some(500.0), 32.0 * GB, &[], None, WAIT);
        let s = l.update(2_000, 102, Some(500.0), 32.0 * GB, &[tsc(1, 1.0, 20.0), tsc(2, 1.0, 20.0), tsc(3, 0.9, 20.0)], None, WAIT);
        assert_eq!(waits(&s), [2, 3]);
        // the first ends: the next one goes, one at a time, in their order
        let w = |p| Job { paused: true, cpu: 0.0, ..tsc(p, 5.0, 20.0) };
        let s = l.update(6_000, 106, Some(500.0), 32.0 * GB, &[w(2), w(3)], None, WAIT);
        assert_eq!((goes(&s), waits(&s)), (vec![2], vec![]), "{s:?}");
        // one paused by another part does not count as running
        let mut l = busy();
        assert!(l.update(2_000, 102, Some(500.0), 32.0 * GB, &[Job { paused: true, ..tsc(1, 62.0, 700.0) }, tsc(2, 1.0, 20.0)], None, WAIT).is_empty());
    }
    /// claude.exe and a dev server are big and busy all day: the only heavy job never waits for them, and they are none of
    /// the heavy jobs done. A second one waits for the first as always.
    #[test]
    fn nothing_waits_for_claude_or_a_server() {
        let mut l = StartLimit::default();
        let big = |age: f64| [Job { apart: true, may_wait: false, ..job(50, 0, "claude.exe", "", age, 900.0) }, Job { apart: true, may_wait: false, ..job(51, 50, "node.exe", "a/node_modules/vite/bin/vite.js", age, 700.0) }];
        l.update(0, 100, Some(1000.0), 32.0 * GB, &big(100.0), None, WAIT);
        let s = l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[big(102.0).to_vec(), vec![tsc(2, 1.0, 20.0), tsc(3, 0.5, 20.0)]].concat(), None, WAIT);
        assert_eq!(waits(&s), [3], "{s:?}");
        l.update(4_000, 104, Some(1000.0), 32.0 * GB, &[], None, WAIT);
        assert_eq!(l.counts.done, 0, "neither of the two is a heavy job that was finished");
        assert!(!l.learned.kinds.contains_key("claude.exe") && !l.learned.kinds.contains_key("node.exe vite"), "nor what one takes: {:?}", l.learned);
    }
    /// First come first served, also when a smaller one would fit; and room lets the first one go.
    #[test]
    fn they_go_in_the_order_they_came() {
        let mut l = busy();
        let run = |ms: u64| tsc(1, 60.0 + ms as f64 / 1000.0, 700.0);
        l.learned.note("node.exe small", 310.0, 1);
        let small = |age, paused| Job { paused, ..job(3, 0, "node.exe", "small.js", age, 20.0) };
        assert_eq!(waits(&l.update(2_000, 102, Some(3.5 * GB), 32.0 * GB, &[run(2_000), tsc(2, 1.0, 20.0)], None, WAIT)), [2]);
        let two = |a| Job { paused: true, cpu: 0.0, ..tsc(2, a, 20.0) };
        assert_eq!(waits(&l.update(4_000, 104, Some(3.7 * GB), 32.0 * GB, &[run(4_000), two(3.0), small(1.0, false)], None, WAIT)), [3]);
        assert!(l.update(6_000, 106, Some(3.7 * GB), 32.0 * GB, &[run(6_000), two(5.0), small(3.0, true)], None, WAIT).is_empty(), "the small one fits, but it is not its turn");
        assert_eq!(goes(&l.update(8_000, 108, Some(6.0 * GB), 32.0 * GB, &[run(8_000), two(7.0), small(5.0, true)], None, WAIT)), [2, 3]);
    }
    /// 45 s and not longer, at any pace of looking and through a gap; the starts of one command share them.
    /// Room for one lets one go, not all that wait: the one let go has its RAM still to take.
    #[test]
    fn room_for_one_lets_one_go() {
        let mut l = busy();
        let v = |ram: f64, paused: bool| {
            let mut v = vec![tsc(1, 60.0, ram)];
            v.extend((2..6).map(|p| Job { paused, ..tsc(p, 1.0, 10.0) }));
            v
        };
        assert_eq!(waits(&l.update(2_000, 2, Some(2500.0), 0.0, &v(800.0, false), None, 45_000)), [2, 3, 4, 5]);
        // 1000 MB over the line, each of them takes 800
        assert_eq!(goes(&l.update(4_000, 4, Some(2048.0 + 1000.0), 0.0, &v(800.0, true), None, 45_000)), [2]);
        assert_eq!(l.waiting(), 3);
    }
    /// The last job ends while RAM is short: the engine goes back to its own pace, and that job is counted.
    #[test]
    fn nothing_is_left_when_the_last_job_ends() {
        let mut l = busy();
        l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0)], None, WAIT);
        assert!(l.near() && !l.idle());
        l.update(4_000, 104, Some(1000.0), 32.0 * GB, &[], None, WAIT);
        assert!(!l.near() && l.idle() && l.counts.done == 1);
    }
    #[test]
    fn a_wait_has_a_hard_limit() {
        for step in [1_000u64, 2_000, 5_000] {
            let mut l = busy();
            let mut t = 2_000;
            assert_eq!(waits(&l.update(t, 102, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0), tsc(2, 1.0, 20.0)], None, WAIT)), [2]);
            loop {
                t += step;
                let s = l.update(t, 100 + t / 1000, Some(1000.0), 32.0 * GB, &[tsc(1, 60.0 + t as f64 / 1000.0, 700.0), Job { paused: true, ..tsc(2, t as f64 / 1000.0, 20.0) }], None, WAIT);
                if !s.is_empty() {
                    assert!(goes(&s) == [2] && matches!(&s[0], Step::Go(_, w) if w.contains("as long as a start may")), "{s:?}");
                    break;
                }
            }
            assert!((WAIT..WAIT + step + 1).contains(&(t - 2_000)), "every {step} ms: {t}");
        }
        let mut l = busy();
        l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0), tsc(2, 1.0, 20.0)], None, WAIT);
        assert_eq!(goes(&l.update(200_000, 300, Some(1000.0), 32.0 * GB, &[tsc(1, 260.0, 700.0), Job { paused: true, ..tsc(2, 199.0, 20.0) }], None, WAIT)), [2], "nobody looked for minutes");
        // a command that starts one heavy tool after the other has waited its 45 s in all
        let mut l = busy();
        let sh = |a| job(20, 0, "bash.exe", "-c build", a, 5.0);
        let tool = |p, a, paused| Job { parent: 20, paused, ..tsc(p, a, 20.0) };
        l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0), sh(2.0), tool(21, 1.0, false)], None, WAIT);
        for t in 2..25u64 {
            l.update(2_000 * t, 100 + 2 * t, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0), sh(2.0 * t as f64), tool(21, 2.0 * t as f64, true)], None, WAIT);
        }
        assert!(l.waiting() == 0 && l.counts.waited_ms <= WAIT + 2_000, "{:?}", l.counts);
        let s = l.update(50_000, 150, Some(1000.0), 32.0 * GB, &[tsc(1, 110.0, 700.0), sh(50.0), tool(22, 1.0, false)], None, WAIT);
        assert!(s.is_empty(), "its second tool does not wait again: {s:?}");
    }
    /// A parent or a sibling that waits for the new one must not keep it waiting.
    #[test]
    fn nothing_waits_for_what_waits_for_it() {
        // only its own parent is heavy
        let mut l = StartLimit::default();
        let parent = |a| job(1, 0, "node.exe", "a/node_modules/webpack/bin/webpack.js", a, 900.0);
        l.update(0, 100, Some(1000.0), 32.0 * GB, &[parent(9.0)], None, WAIT);
        assert!(l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[parent(11.0), Job { parent: 1, ..tsc(2, 1.0, 20.0) }], None, WAIT).is_empty());
        // both halves of a pipe
        let mut l = busy();
        let sh = job(20, 0, "bash.exe", "-c 'a | b'", 1.0, 5.0);
        let half = |p, c| Job { parent: 20, created: c, ..tsc(p, 1.0, 20.0) };
        let s = l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0), sh.clone(), half(21, 21_000_000_000), half(22, 21_000_000_100)], None, WAIT);
        assert_eq!(waits(&s), [21, 22], "both wait");
        let p = |p, c| Job { paused: true, ..half(p, c) };
        let s = l.update(4_000, 104, Some(4.1 * GB), 32.0 * GB, &[tsc(1, 64.0, 700.0), sh.clone(), p(21, 21_000_000_000), p(22, 21_000_000_100)], None, WAIT);
        assert_eq!(goes(&s), [21, 22], "and go together");
        let mut l = StartLimit::default();
        l.update(0, 100, Some(1000.0), 32.0 * GB, &[], None, WAIT);
        assert!(l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[sh, half(21, 21_000_000_000), half(22, 21_000_000_100)], None, WAIT).is_empty(), "one half runs, so does the other");
        // a sibling that sits still, waiting for it: over after 8 s, not 45
        let mut l = busy();
        l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0), tsc(2, 1.0, 20.0)], None, WAIT);
        let still = |t: u64| [Job { cpu: 0.0, ..tsc(1, 60.0 + t as f64, 700.0) }, Job { paused: true, cpu: 0.0, ..tsc(2, t as f64, 20.0) }];
        let t = (2..30u64).find(|t| !l.update(t * 2_000, 100 + t * 2, Some(1000.0), 32.0 * GB, &still(t * 2), None, WAIT).is_empty()).unwrap();
        assert!(t * 2 <= 12, "{t}");
    }
    #[test]
    fn switched_off_a_few_go_at_each_look() {
        let mut l = busy();
        let v: Vec<Job> = (2..10).map(|p| tsc(p, 1.0, 20.0)).collect();
        assert_eq!(waits(&l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[vec![tsc(1, 62.0, 700.0)], v.clone()].concat(), None, WAIT)).len(), 8);
        let p: Vec<Job> = v.into_iter().map(|j| Job { paused: true, ..j }).collect();
        let n: Vec<usize> = (2..5u64).map(|t| goes(&l.update(t * 2_000, 100, Some(1000.0), 32.0 * GB, &[vec![tsc(1, 62.0, 700.0)], p.clone()].concat(), Some("off"), WAIT)).len()).collect();
        assert_eq!(n, [3, 3, 2]);
        assert_eq!(l.waiting(), 0);
    }
    /// What a kind took is learned when it ends: a heavy script waits the second time, a compiler that is light here does not.
    #[test]
    fn what_a_command_took_is_learned_and_bounded() {
        let mut l = busy();
        let own = |p, ram, age| job(p, 0, "python.exe", "D:/Apps/train.py --x", age, ram);
        assert!(l.update(2_000, 102, Some(1000.0), 32.0 * GB, &[tsc(1, 62.0, 700.0), own(2, 30.0, 1.0)], None, WAIT).is_empty(), "not known yet");
        l.update(4_000, 104, Some(1000.0), 32.0 * GB, &[tsc(1, 64.0, 700.0), own(2, 1500.0, 3.0)], None, WAIT);
        l.update(6_000, 106, Some(1000.0), 32.0 * GB, &[tsc(1, 66.0, 700.0)], None, WAIT);
        assert_eq!((l.learned.kinds["python.exe train"].mb, l.counts.done), (1500.0, 1));
        assert_eq!(waits(&l.update(8_000, 108, Some(1000.0), 32.0 * GB, &[tsc(1, 68.0, 700.0), own(3, 30.0, 1.0)], None, WAIT)), [3]);
        // killed while it waited: nothing is learned from that
        l.update(10_000, 110, Some(1000.0), 32.0 * GB, &[tsc(1, 70.0, 700.0)], None, WAIT);
        assert_eq!(l.learned.kinds["python.exe train"].n, 1);
        let mut k = Learned::default();
        k.note("node.exe tsc", 40.0, 0);
        assert!(k.kinds["node.exe tsc"].mb >= HEAVY_MB, "one short run (tsc --version) does not make it light");
        (0..12).for_each(|i| k.note("node.exe tsc", 90.0, i));
        assert!(k.kinds["node.exe tsc"].mb < HEAVY_MB, "small here, whatever the guess says");
        k.note("git.exe status", 9.0, 1);
        assert!(!k.kinds.contains_key("git.exe status"));
        (0..1000u64).for_each(|i| k.note(&format!("x{i}.exe"), 500.0, 100 + i));
        assert!(k.kinds.len() == KINDS_MAX && k.kinds.contains_key("x999.exe") && !k.kinds.contains_key("x1.exe"));
        assert!(serde_json::to_string(&k).unwrap().len() < 32_000);
    }
    #[test]
    fn started_by_hand_is_told_from_started_by_claude() {
        let exe = |v: &[(u32, &str)]| v.iter().map(|(p, e)| (*p, e.to_string())).collect::<HashMap<_, _>>();
        let par = |v: &[(u32, u32)]| v.iter().copied().collect::<HashMap<_, _>>();
        let e = exe(&[(10, "explorer.exe"), (11, "WindowsTerminal.exe"), (12, "pwsh.exe"), (13, "claude.exe"), (14, "bash.exe"), (15, "node.exe"), (16, "node.exe")]);
        let p = par(&[(11, 10), (12, 11), (13, 12), (14, 13), (15, 14), (16, 12)]);
        assert!(!by_hand(15, &p, &e) && by_hand(16, &p, &e) && !by_hand(15, &par(&[(15, 14), (14, 0)]), &e));
    }

    /// On, off, off, on; a gap is not measured; the numbers of a block are its own.
    #[test]
    fn the_test_runs_in_turning_blocks() {
        let mut t = Test::default();
        let (mut v, mut c) = (Vec::new(), Counts::default());
        for s in 0..(4 * 600 + 10u64) {
            let on = !Test::off_now(10, s);
            c.waits += (on && s % 60 == 0) as u64;
            c.done += (s % 100 == 0) as u64;
            // the PC sleeps for a minute of the third block
            if (1500..1560).contains(&s) {
                continue;
            }
            v.extend(t.tick(10, s, s * 1000, Look { ram_short: !on, pageins: 10.0, late_ms: Some(3.0), game: false }, c));
        }
        assert_eq!(v.iter().map(|b| b.on).collect::<Vec<_>>(), [true, false, false, true]);
        assert!(v.iter().all(|b| b.whole && b.late_ms == Some(3.0) && b.heavy_done >= 5), "{v:?}");
        assert!(v[0].waits >= 9 && v[1].waits <= 1 && v[0].ram_short_secs == 0.0 && v[1].ram_short_secs > 590.0);
        assert!((535.0..545.0).contains(&v[2].secs) && v[2].pages_read < 5_500.0, "{:?}", v[2]);
        // switched off, or the engine ends: stored, but not whole
        assert!(!t.tick(0, 2_420, 2_420_000, Look::default(), c).unwrap().whole && t.tick(0, 2_430, 2_430_000, Look::default(), c).is_none());
        assert!(!Test::off_now(0, 700));
        // both halves of the time are alike in length, and each hour of the day gets both within a week
        for m in [10u64, 30, 60, 120] {
            let days = (0..7 * 1440 / m).map(|k| (k * m % 1440 / 60, arm(k))).collect::<Vec<_>>();
            let on = days.iter().filter(|x| x.1).count() * 100 / days.len();
            assert!((48..=52).contains(&on), "{m} minutes: {on}%");
            for h in (0..24).filter(|h| days.iter().any(|x| x.0 == *h)) {
                let v: Vec<bool> = days.iter().filter(|x| x.0 == h).map(|x| x.1).collect();
                let on = v.iter().filter(|x| **x).count();
                assert!(on * 4 >= v.len() && on * 4 <= v.len() * 3, "{m} minutes, {h}:00: on in {on} of {}", v.len());
            }
        }
        t.tick(10, 3_000, 3_000_000, Look::default(), c);
        t.tick(10, 3_002, 3_002_000, Look::default(), c);
        assert!(!t.finish(3_004, c).unwrap().whole && t.finish(3_005, c).is_none());
    }
}
