//! What Paceline does for your background jobs (`hold.job_roots`) besides the game hold:
//! the busy-disk hold, the memory rule and the low priority of whole job trees. The rules here
//! decide from plain numbers; the engine reads those numbers and acts through the one Enforcer
//! (safety check, journal, undo). With no job patterns there is no job, so nothing here acts.
//! Every clock here is `util::awake_secs` in ms: it never jumps back and stands still while the
//! PC sleeps, so neither a clock change nor a sleep ends or prolongs a pause.
use crate::actuate::{decode_restraint_before, encode_restraint_before, Actuator};
use crate::safety::{Action, IoPriority, Priority, Restraint, Target};
use crate::shadow::{Enforcer, Entry, Mode};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Journal names of the three parts (the game hold is "hold").
pub const DISK: &str = "hold-disk";
pub const MEMORY: &str = "hold-memory";
pub const LOW: &str = "jobs";

/// pid and creation time: a pid Windows gave to another process is another key.
pub type Key = (u32, u64);

/// One process of a job tree, as the engine read it this sample.
#[derive(Clone, Debug, Default)]
pub struct JobProc {
    pub pid: u32,
    pub created: u64,
    /// The pid of its real parent (collectors::real_children), 0 when that one is gone.
    pub parent: u32,
    pub exe: String,
    pub age_secs: f64,
    /// Reads and writes since it started.
    pub io_ops: u64,
    /// Memory only it uses (its commit), MB.
    pub mem_mb: f64,
    /// One of our jobs that may be paused now: never claude.exe, an exempt one, a server (`Servers`), or one some
    /// hold (ours or governor2's) already pauses.
    pub may_pause: bool,
}
impl JobProc {
    pub fn key(&self) -> Key {
        (self.pid, self.created)
    }
}

/// "1.6 GB"
pub fn gb(mb: f64) -> String {
    format!("{:.1} GB", mb / 1024.0)
}

// ---------- the busy-disk hold ----------

/// The disk is slow while a transfer waits longer than this, at every sample for DISK_SLOW_FOR: one slow sample
/// happens every minute on a disk nobody waits for. Many transfers waiting on a disk that answers each in 1 ms is a
/// fast disk at work. The idle share never counts: many tiny writes read 0 to 10% idle on such a disk.
pub const DISK_SLOW_MS: f64 = 10.0;
pub const DISK_SLOW_FOR_MS: u64 = 6_000;
/// The disk is stuck, acted on at the first sample: a transfer waits this long, with this many of them waiting
/// (pressure::PressureCfg's own limits).
pub const DISK_STUCK_MS: f64 = 25.0;
pub const DISK_STUCK_QUEUE: f64 = 4.0;
/// A job process over this many reads and writes a second is heavy on the disk.
pub const HEAVY_OPS: f64 = 150.0;
/// A paused process runs again after this long at the latest, or once the disk was fine for FINE.
pub const DISK_PAUSE_MS: u64 = 30_000;
pub const DISK_FINE_MS: u64 = 5_000;
/// After each pause it runs for at least this long, whatever the disk does, twice as long after
/// each further pause: the burst our own release makes can never hold it for ever.
pub const DISK_RUN_MS: u64 = 30_000;
pub const DISK_RUN_MAX_MS: u64 = 240_000;
/// This long without a pause after that and the count starts again.
pub const DISK_CLEAN_MS: u64 = 300_000;
/// Two samples further apart than this (the PC stalled) give no rate.
pub const GAP_MS: u64 = 15_000;
/// Not more than this many go at one sample.
const DISK_RESUMES: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiskReading {
    /// how long a transfer waits
    pub ms: f64,
    pub queue: f64,
}
impl DiskReading {
    /// `ms`: the average since the last sample; `queue`: this one moment, which says nothing beside an average that is
    /// fine. A disk that finished nothing with requests waiting has no average (it reports 0): the wait has no end.
    pub fn of(ms: f64, queue: f64, per_sec: f64) -> DiskReading {
        let ms = if per_sec <= 0.0 && queue >= 1.0 { f64::INFINITY } else { ms };
        DiskReading { ms, queue }
    }
    pub fn slow(&self) -> bool {
        self.ms > DISK_SLOW_MS
    }
    pub fn stuck(&self) -> bool {
        self.ms >= DISK_STUCK_MS && self.queue >= DISK_STUCK_QUEUE
    }
    pub fn words(&self) -> String {
        if self.ms.is_infinite() {
            return format!("the disk is slow: nothing finished, {:.0} waiting", self.queue);
        }
        format!("the disk is slow: {:.0} ms per transfer, {:.0} waiting", self.ms, self.queue)
    }
}

#[derive(Default)]
pub struct DiskHold {
    ops: HashMap<Key, (u64, u64)>,
    held: HashMap<Key, u64>,
    /// When a process was last let go, and how many times in a row.
    ran: HashMap<Key, (u64, u32)>,
    fine_since: Option<u64>,
    slow_since: Option<u64>,
    seen: u64,
}

fn run_ms(times: u32) -> u64 {
    (DISK_RUN_MS << times.saturating_sub(1).min(8)).min(DISK_RUN_MAX_MS)
}

impl DiskHold {
    /// This rule still pauses `pid`. False also once it left the job tree (its parent ended): then nothing would let it
    /// go later, so the engine does it now.
    pub fn holds(&self, pid: u32) -> bool {
        self.held.keys().any(|k| k.0 == pid)
    }
    /// It stands down (a game hold, governor2): its pauses are over, what it knows of the jobs' runs stays.
    pub fn let_go(&mut self) {
        self.held.clear();
    }
    /// One sample: (pids to pause, pids to let go). An unreadable disk counts neither as slow nor
    /// as fine: nothing new is paused, and what is paused still goes after DISK_PAUSE_MS.
    pub fn update(&mut self, now: u64, disk: Option<DiskReading>, procs: &[JobProc]) -> (Vec<u32>, Vec<u32>) {
        let born: HashMap<u32, u64> = procs.iter().map(|p| (p.pid, p.created)).collect();
        self.held.retain(|k, _| born.get(&k.0) == Some(&k.1));
        self.ran.retain(|_, (at, n)| now < *at + run_ms(*n) + DISK_CLEAN_MS);
        match disk {
            Some(d) if !d.slow() => {
                self.fine_since.get_or_insert(now);
            }
            _ => self.fine_since = None,
        }
        // an unread disk, a fine one and a gap between two samples each start the time over
        if !disk.is_some_and(|d| d.slow()) || now.saturating_sub(std::mem::replace(&mut self.seen, now)) > GAP_MS {
            self.slow_since = None;
        }
        self.seen = now;
        if disk.is_some_and(|d| d.slow()) {
            self.slow_since.get_or_insert(now);
        }
        let mut go: Vec<(u64, Key)> = self
            .held
            .iter()
            .filter(|(_, since)| now.saturating_sub(**since) >= DISK_PAUSE_MS || self.fine_since.is_some_and(|f| now - f >= DISK_FINE_MS))
            .map(|(k, since)| (*since, *k))
            .collect();
        go.sort_unstable();
        go.truncate(DISK_RESUMES);
        for (_, k) in &go {
            self.held.remove(k);
            // the one it works for too: a script that starts one tool after another is not paused
            // again through its next tool
            let parent = procs.iter().find(|p| p.key() == *k).and_then(|p| born.get(&p.parent).map(|c| (p.parent, *c)));
            for k in [Some(*k), parent].into_iter().flatten() {
                let r = self.ran.entry(k).or_insert((0, 0));
                if r.1 == 0 || r.0 != now {
                    *r = (now, r.1 + 1);
                }
            }
        }
        let mut pause = Vec::new();
        let slow = disk.is_some_and(|d| d.stuck()) || self.slow_since.is_some_and(|s| now - s >= DISK_SLOW_FOR_MS);
        let mut seen = HashMap::new();
        for p in procs {
            let k = p.key();
            seen.insert(k, (p.io_ops, now));
            let Some((ops, at)) = self.ops.get(&k).copied() else { continue };
            let dt = now.saturating_sub(at);
            if !slow || !p.may_pause || dt == 0 || dt > GAP_MS || self.held.contains_key(&k) {
                continue;
            }
            let rate = p.io_ops.saturating_sub(ops) as f64 * 1000.0 / dt as f64;
            let runs = |k: Key| self.ran.get(&k).is_some_and(|(at, n)| now < *at + run_ms(*n));
            if rate > HEAVY_OPS && !runs(k) && !born.get(&p.parent).is_some_and(|c| runs((p.parent, *c))) {
                pause.push(p.pid);
                self.held.insert(k, now);
            }
        }
        self.ops = seen;
        (pause, go.into_iter().map(|g| g.1 .0).collect())
    }
}

// ---------- the memory rule ----------

/// Free RAM (what Windows can hand out at once) under this is low; it is fine again at the second
/// value, held for OK_MS.
pub const LOW_MB: f64 = 2048.0;
pub const OK_MB: f64 = 3072.0;
const OK_MS: u64 = 10_000;
/// A job shell over the first and still growing is reported; over the second, with free RAM low,
/// it is ended.
pub const SHELL_REPORT_MB: f64 = 2048.0;
pub const SHELL_END_MB: f64 = 4096.0;
/// Growth is judged over this window: its later half never goes as low as its earlier half did.
const WINDOW_MS: u64 = 60_000;
const MIN_SPAN_MS: u64 = 6_000;
const RECENT_MS: u64 = 20_000;
const GROW_MB: f64 = 50.0;
/// One more growing process is paused per this long, so the last pause can show its effect.
const PICK_MS: u64 = 10_000;
const RESUME_MS: u64 = 5_000;
/// This many processes of one name, each over SERVER_MB, started under one script within a minute.
const BURST: usize = 3;
const BURST_MS: u64 = 60_000;
const SERVER_MB: f64 = 50.0;
/// A growing process that another job started less than BURST_MS ago can be the first of such servers: it is no pick
/// until it is that old, or larger than any short server.
const NO_SERVER_MB: f64 = 2048.0;

#[derive(Clone, Debug, PartialEq)]
pub enum MemStep {
    Pause(u32, String),
    Resume(u32),
    /// pid 0: about the whole PC.
    Report(u32, String),
    End(u32, String),
}

struct Birth {
    at: u64,
    exe: String,
    /// The job processes above it, nearest first.
    above: Vec<Key>,
    mb: f64,
}

#[derive(Default)]
pub struct MemHold {
    hist: HashMap<Key, VecDeque<(u64, f64)>>,
    births: HashMap<Key, Birth>,
    /// Processes of a burst of short memory servers, for as long as they live: the burst itself is forgotten after a
    /// minute. (What serves a page is no matter of this rule: `Servers`, told by `may_pause`.)
    burst: HashSet<Key>,
    /// The sample each process was first seen at; 0 = it ran already at the first one.
    first: HashMap<Key, u64>,
    held: HashMap<Key, u64>,
    reported: HashMap<Key, f64>,
    low_since: Option<u64>,
    ok_since: Option<u64>,
    picked: Option<u64>,
    resumed: u64,
    last: Option<u64>,
    said_none: bool,
}

/// Still growing: over the window the later half's lowest value is GROW_MB over the earlier
/// half's (memory that goes up and comes back is no growth), and some of it is recent.
fn growing(h: &VecDeque<(u64, f64)>) -> bool {
    let (Some(first), Some(last)) = (h.front(), h.back()) else { return false };
    let span = last.0 - first.0;
    if h.len() < 3 || span < MIN_SPAN_MS {
        return false;
    }
    let mid = first.0 + span / 2;
    let low = |late: bool| h.iter().filter(|x| (x.0 >= mid) == late).map(|x| x.1).fold(f64::MAX, f64::min);
    let before = h.iter().rev().find(|x| x.0 + RECENT_MS <= last.0).unwrap_or(first).1;
    low(true) - low(false) >= GROW_MB && last.1 - before >= GROW_MB / 5.0
}

impl MemHold {
    /// As DiskHold::holds.
    pub fn holds(&self, pid: u32) -> bool {
        self.held.keys().any(|k| k.0 == pid)
    }
    /// The engine did not (or no longer) pause this one.
    pub fn forget(&mut self, pid: u32) {
        self.held.retain(|k, _| k.0 != pid);
    }
    /// One sample. `free_mb` None = not read: nothing new is paused or ended. `may_pause` false = a game
    /// hold or governor2 holds the jobs now: only reports, an end and what may go.
    pub fn update(&mut self, now: u64, free_mb: Option<f64>, procs: &[JobProc], may_pause: bool) -> Vec<MemStep> {
        let mut out = Vec::new();
        let by_pid: HashMap<u32, &JobProc> = procs.iter().map(|p| (p.pid, p)).collect();
        let alive = |k: &Key| by_pid.get(&k.0).is_some_and(|p| p.created == k.1);
        if self.last.is_some_and(|l| now.saturating_sub(l) > 2 * GAP_MS) {
            self.hist.clear();
        }
        let start = if self.last.replace(now).is_some() { now } else { 0 };
        self.first.retain(|k, _| alive(k));
        self.burst.retain(alive);
        self.hist.retain(|k, _| alive(k));
        self.held.retain(|k, _| alive(k));
        self.reported.retain(|k, _| alive(k));
        self.births.retain(|_, b| b.at + BURST_MS > now);
        for p in procs {
            self.first.entry(p.key()).or_insert(start);
            let h = self.hist.entry(p.key()).or_default();
            h.push_back((now, p.mem_mb));
            while h.front().is_some_and(|x| x.0 + WINDOW_MS < now) {
                h.pop_front();
            }
            let age = (p.age_secs.max(0.0) * 1000.0) as u64;
            if let Some(b) = self.births.get_mut(&p.key()) {
                b.mb = b.mb.max(p.mem_mb);
            } else if age < BURST_MS {
                let (mut above, mut at) = (Vec::new(), p.parent);
                while let Some(q) = by_pid.get(&at).filter(|q| !above.contains(&q.key()) && q.pid != p.pid) {
                    above.push(q.key());
                    at = q.parent;
                }
                self.births.insert(p.key(), Birth { at: now.saturating_sub(age), exe: p.exe.to_ascii_lowercase(), above, mb: p.mem_mb });
            }
        }
        let low = free_mb.is_some_and(|f| f < LOW_MB);
        if low {
            self.low_since.get_or_insert(now);
            self.ok_since = None;
        } else if free_mb.is_some_and(|f| f >= OK_MB) {
            if now - *self.ok_since.get_or_insert(now) >= OK_MS {
                self.low_since = None;
                self.said_none = false;
            }
        } else {
            self.ok_since = None;
        }

        // a job shell that keeps growing
        let grows: HashSet<Key> = self.hist.iter().filter(|(_, h)| growing(h)).map(|(k, _)| *k).collect();
        let mut ended = HashSet::new();
        for p in procs.iter().filter(|p| crate::safety::is_shell(&p.exe) && p.mem_mb > SHELL_REPORT_MB && grows.contains(&p.key())) {
            if low && p.may_pause && p.mem_mb > SHELL_END_MB {
                ended.insert(p.key());
                out.push(MemStep::End(p.pid, format!("this job shell used {} and kept growing with only {} of RAM free", gb(p.mem_mb), gb(free_mb.unwrap_or(0.0)))));
            } else if self.reported.get(&p.key()).is_none_or(|m| p.mem_mb >= m + 1024.0) {
                self.reported.insert(p.key(), p.mem_mb);
                out.push(MemStep::Report(p.pid, format!("this job shell uses {} and is still growing", gb(p.mem_mb))));
            }
        }

        // enough free RAM again: one at a time, the longest paused first
        if self.low_since.is_none() && !low && now.saturating_sub(self.resumed) >= RESUME_MS {
            if let Some(k) = self.held.iter().map(|(k, t)| (*t, *k)).min().map(|x| x.1) {
                self.held.remove(&k);
                self.resumed = now;
                out.push(MemStep::Resume(k.0));
            }
        }
        let (true, true, Some(since)) = (low, may_pause, self.low_since) else { return out };
        let free = gb(free_mb.unwrap_or(0.0));

        // short memory servers: the script that starts them waits, never a server (a paused one
        // keeps its memory; a running one ends and gives it back)
        let mut count: HashMap<(Key, &str), usize> = HashMap::new();
        for b in self.births.values().filter(|b| b.mb >= SERVER_MB) {
            for a in &b.above {
                *count.entry((*a, b.exe.as_str())).or_insert(0) += 1;
            }
        }
        let mut starters: BTreeMap<Key, (String, usize)> = BTreeMap::new();
        for b in self.births.values().filter(|b| b.mb >= SERVER_MB) {
            if let Some(a) = b.above.iter().find(|a| count[&(**a, b.exe.as_str())] >= BURST && alive(a)) {
                starters.insert(*a, (b.exe.clone(), count[&(*a, b.exe.as_str())]));
            }
        }
        let server = |p: &JobProc| {
            let (mut at, mut seen) = (p.parent, HashSet::new());
            while let Some(q) = by_pid.get(&at).filter(|q| seen.insert(q.pid)) {
                if starters.get(&q.key()).is_some_and(|s| s.0 == p.exe.to_ascii_lowercase()) {
                    return true;
                }
                at = q.parent;
            }
            false
        };
        self.burst.extend(procs.iter().filter(|p| server(p)).map(|p| p.key()));
        // one that was paused before it was known as a server runs again (engine::strays)
        self.held.retain(|k, _| !self.burst.contains(k));
        let maybe_server = |p: &JobProc| p.age_secs * 1000.0 < BURST_MS as f64 && p.mem_mb < NO_SERVER_MB && by_pid.get(&p.parent).is_some_and(|q| !crate::engine::is_claude(&q.exe));
        let mut pause: Vec<(Key, String)> = Vec::new();
        let free_to = |p: &JobProc, pause: &[(Key, String)]| p.may_pause && !self.held.contains_key(&p.key()) && !ended.contains(&p.key()) && !self.burst.contains(&p.key()) && !pause.iter().any(|x| x.0 == p.key());
        for (k, (exe, n)) in &starters {
            if let Some(p) = by_pid.get(&k.0).filter(|p| free_to(p, &pause)) {
                pause.push((p.key(), format!("RAM is low, {free} free: it started {n} {exe} within a minute, so it waits and they run on")));
            }
        }
        // a new job start waits: its first process, or the one a claude.exe starts
        for p in procs.iter().filter(|p| self.first.get(&p.key()).is_some_and(|t| *t > 0 && *t >= since) && by_pid.get(&p.parent).is_none_or(|q| crate::engine::is_claude(&q.exe))) {
            if free_to(p, &pause) {
                pause.push((p.key(), format!("RAM is low, {free} free: new job starts wait")));
            }
        }
        if self.picked.is_none_or(|t| now.saturating_sub(t) >= PICK_MS) {
            let big = procs.iter().filter(|p| grows.contains(&p.key()) && free_to(p, &pause) && !maybe_server(p)).max_by(|a, b| a.mem_mb.total_cmp(&b.mem_mb));
            if let Some(p) = big {
                self.picked = Some(now);
                pause.push((p.key(), format!("RAM is low, {free} free: it is the largest job still growing, {}", gb(p.mem_mb))));
            } else if pause.is_empty() && self.held.is_empty() && ended.is_empty() && !procs.iter().any(|p| p.may_pause && grows.contains(&p.key())) && now - since >= PICK_MS && !std::mem::replace(&mut self.said_none, true) {
                out.push(MemStep::Report(0, format!("RAM is low, {free} free, and none of your jobs is growing: nothing to pause")));
            }
        }
        for (k, why) in pause {
            self.held.insert(k, now);
            out.push(MemStep::Pause(k.0, why));
        }
        out
    }
}

// ---------- servers ----------

/// A job process that listens on a TCP port without a break for this long is a server.
pub const SERVES_AFTER_MS: u64 = 30_000;
/// One that stopped listening is none any more after this long.
const DEAF_MS: u64 = 30_000;
/// A command line that served before is taken for a server from its first second; it has this long to listen again.
const AGAIN_SECS: f64 = 120.0;

struct Ear {
    since: u64,
    last: u64,
    port: u16,
}
/// One program that serves, for the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Served {
    pub pid: u32,
    pub exe: String,
    /// "vite", "server": what runs in it
    pub name: String,
    /// None: a dev server that does not listen yet
    pub port: Option<u16>,
    /// The same at every start of the same command line: what "never pause this" is kept by.
    pub id: String,
}
/// What a server is, for every part that pauses jobs: a job process that listens on a port steadily, or a dev server told
/// by its command; the programs between it and claude.exe that read its output (it stops when their pipe is full); and
/// what a dev server started for itself. A server never waits at its start and is paused by the game hold only, unless
/// the owner marked it. (The short memory servers of a test, which the memory rule tells by their number, are jobs.)
#[derive(Default)]
pub struct Servers {
    ears: HashMap<Key, Ear>,
    serves: BTreeMap<u32, Served>,
    /// the servers, and what belongs to them
    all: HashSet<u32>,
    kept: HashSet<u32>,
    /// what each command line runs, read once
    runs: HashMap<Key, (crate::startlimit::Runs, String)>,
    /// who served at the last look, and every program above it that started it: (its id, the server's id)
    seen: Vec<(String, String)>,
}
/// `Served::id`: never the command line itself, which can hold a password.
fn server_id(exe: &str, cmd: &str) -> String {
    let w: Vec<String> = crate::startlimit::words(cmd).into_iter().skip(1).map(|x| x.to_lowercase()).collect();
    crate::util::sha256_hex(format!("{}|{}", exe.to_lowercase(), w.join(" ")).as_bytes())[..16].to_string()
}
impl Servers {
    /// One look. `procs`: every job process, claude.exe too. `ports`: who listens where (None: not read). `marked`: the
    /// ids the owner marked "never pause this". `known`: the servers a command line was or started before (`seen`): one that is
    /// started again must not be paused before it can listen.
    pub fn update<'a>(&mut self, now: u64, procs: &[JobProc], cmd: &dyn Fn(u32) -> Option<&'a str>, ports: Option<&HashMap<u32, Vec<u16>>>, marked: &dyn Fn(&str) -> bool, known: &dyn Fn(&str) -> Vec<String>) {
        let by: HashMap<u32, &JobProc> = procs.iter().map(|p| (p.pid, p)).collect();
        self.ears.retain(|k, _| by.get(&k.0).is_some_and(|p| p.created == k.1));
        self.runs.retain(|k, _| by.get(&k.0).is_some_and(|p| p.created == k.1));
        for p in procs {
            self.runs.entry(p.key()).or_insert_with(|| {
                let c = cmd(p.pid);
                (crate::startlimit::Runs::of(&p.exe, c), server_id(&p.exe, c.unwrap_or("")))
            });
        }
        // by command first
        let mut serves = BTreeMap::new();
        let mut dev = HashSet::new();
        let mut front: Vec<(u32, Vec<String>)> = Vec::new();
        for p in procs {
            let (runs, id) = &self.runs[&p.key()];
            let is_dev = runs.dev_server();
            let open: Vec<u16> = ports.and_then(|m| m.get(&p.pid)).cloned().unwrap_or_default();
            // a browser's port is for the test that steers it, and 9229 for a debugger
            let port = open.into_iter().filter(|x| !runs.browser() && !(9229..=9239).contains(x)).min();
            let k = p.key();
            if let Some(port) = port {
                let e = self.ears.entry(k).or_insert(Ear { since: now, last: now, port });
                // nobody looked in between: from the start, unless it is known as a server
                if now.saturating_sub(e.last) > GAP_MS && e.last.saturating_sub(e.since) < SERVES_AFTER_MS {
                    e.since = now;
                }
                (e.last, e.port) = (now, port);
            } else if ports.is_some() {
                let long = |e: &Ear| e.last.saturating_sub(e.since) >= SERVES_AFTER_MS;
                self.ears.retain(|x, e| *x != k || long(e) && now.saturating_sub(e.last) < DEAF_MS);
            }
            let ear = self.ears.get(&k);
            let long = ear.is_some_and(|e| e.last.saturating_sub(e.since) >= SERVES_AFTER_MS);
            let named = ear.is_some() && runs.named_server() && !self.under_test(p, &by);
            let read = cmd(p.pid).is_some_and(|c| !c.is_empty());
            let young = p.age_secs < AGAIN_SECS;
            let mut was = if read && !self.under_test(p, &by) { known(id) } else { vec![] };
            let again = was.contains(id) && (ear.is_some() || young) || read && marked(id);
            // the servers it started before: 2 minutes for those too, and no limit for a marked one
            was.retain(|x| x != id && (young || marked(x)));
            front.push((p.pid, was));
            if (is_dev || long || named || again) && !crate::engine::is_claude(&p.exe) {
                if is_dev {
                    dev.insert(p.pid);
                }
                let name = if runs.name.is_empty() { p.exe.clone() } else { runs.name.clone() };
                serves.insert(p.pid, Served { pid: p.pid, exe: p.exe.clone(), name, port: ear.map(|e| e.port), id: id.clone() });
            }
        }
        // what belongs to one: up to claude.exe, and below a dev server
        let (mut all, mut kept) = (HashSet::new(), HashSet::new());
        self.seen.clear();
        let below = |from: &HashSet<u32>| {
            let mut s = from.clone();
            loop {
                let n = s.len();
                s.extend(procs.iter().filter(|p| s.contains(&p.parent) && !crate::engine::is_claude(&p.exe)).map(|p| p.pid).collect::<Vec<_>>());
                if s.len() == n {
                    return s;
                }
            }
        };
        // which servers run below a program
        let mut over: HashSet<(u32, &str)> = HashSet::new();
        for x in serves.values() {
            let mut up = Vec::new();
            let mut at = by[&x.pid].parent;
            let mut claude = false;
            while let Some(q) = by.get(&at).filter(|q| q.pid != x.pid && !up.contains(&q.pid)) {
                if crate::engine::is_claude(&q.exe) {
                    claude = true;
                    break;
                }
                up.push(q.pid);
                at = q.parent;
            }
            over.extend(up.iter().map(|q| (*q, x.id.as_str())));
            if (x.port.is_some() || dev.contains(&x.pid)) && !self.under_test(by[&x.pid], &by) {
                self.seen.push((x.id.clone(), x.id.clone()));
                // a shell with nothing after it can be any shell
                let one = |q: &&u32| cmd(**q).is_some_and(|c| crate::startlimit::words(c).len() > if crate::safety::is_shell(&by[*q].exe) { 1 } else { 0 });
                self.seen.extend(up.iter().filter(one).map(|q| (self.runs[&by[q].key()].1.clone(), x.id.clone())));
            }
            if !claude {
                // no claude.exe above: only the shells and package runners in front of it, never a script that runs other jobs too
                let n = up.iter().take_while(|p| crate::safety::is_shell(&by[p].exe) || self.runs[&by[p].key()].0.wrapper).count();
                up.truncate(n);
            }
            let mut own: HashSet<u32> = HashSet::from([x.pid]);
            if dev.contains(&x.pid) || marked(&x.id) {
                own = below(&own);
            }
            own.extend(up);
            if marked(&x.id) {
                kept.extend(own.iter().copied());
            }
            all.extend(own);
        }
        // what is about to start one again, until that one runs: paused now, it never would
        for (pid, of) in front {
            for id in of.iter().filter(|id| !over.contains(&(pid, id.as_str()))) {
                all.insert(pid);
                if marked(id) {
                    kept.insert(pid);
                }
            }
        }
        (self.serves, self.all, self.kept) = (serves, all, kept);
    }
    /// A test started it: such a server lives for the test and is a job, whatever it is called.
    fn under_test(&self, p: &JobProc, by: &HashMap<u32, &JobProc>) -> bool {
        let (mut at, mut seen) = (p.pid, HashSet::new());
        while let Some(q) = by.get(&at).filter(|q| seen.insert(q.pid)) {
            if self.runs.get(&q.key()).is_some_and(|r| r.0.test_runner()) {
                return true;
            }
            at = q.parent;
        }
        false
    }
    /// A server, or one that belongs to it.
    pub fn is(&self, pid: u32) -> bool {
        self.all.contains(&pid)
    }
    pub fn pids(&self) -> &HashSet<u32> {
        &self.all
    }
    /// The owner marked it, or the server it belongs to, "never pause this".
    pub fn kept(&self) -> &HashSet<u32> {
        &self.kept
    }
    /// Command lines to know again at their next start: (id, id of the server it is or starts).
    pub fn seen(&self) -> &[(String, String)] {
        &self.seen
    }
    pub fn list(&self) -> impl Iterator<Item = &Served> {
        self.serves.values()
    }
}

// ---------- low priority for whole job trees ----------

/// A job process for the low priority step: what it runs at now, and whether it may be lowered.
#[derive(Clone, Debug, Default)]
pub struct LowProc {
    pub t: Target,
    /// The pid Windows names as its parent, also when that one is gone.
    pub parent: u32,
    /// GetPriorityClass, the I/O and the memory priority now.
    pub class: u32,
    pub io: u32,
    pub mem: u32,
    pub age_secs: f64,
    /// One of the jobs: it is lowered. Anything else only gets back what it inherited.
    pub job: bool,
    /// It keeps its own priority (Never touch, a priority in a rule, the recorder while it records).
    pub keeps: bool,
}
pub const LOW_WHY: &str = "background job: it runs when nothing else needs the CPU or the disk";
pub const CLAUDE_WHY: &str = "claude.exe keeps normal priority in a job tree";
pub const KEEPS_WHY: &str = "it started with the low priority of the job that started it and keeps its own instead";
/// A process that got the low priority from its parent has it already; its own journal row waits this long,
/// so the thousands of tools that live a second write none.
pub const INHERIT_SECS: f64 = 5.0;

/// The memory priority of a lowered process (Restraint::Full), and the mark of our low priority: Windows hands it to a
/// child, a program that only sets itself to Idle keeps 5 and governor2 sets 1.
pub const LOW_MEMORY: u32 = 2;

/// One process the low priority step has judged.
struct Known {
    created: u64,
    /// Class and I/O priority it goes back to; None: it does not have the low priority from us.
    to: Option<(u32, u32)>,
    /// It inherited the low priority and has no journal row for it yet.
    waits: bool,
    gone: bool,
}
/// Keeps whole job trees low. A child starts with its parent's lowered CPU, disk and memory priority, so whatever is
/// read on it is ours, not its own. Each process is judged once, at the first sample it is seen and before any other
/// part of Paceline changes it: what it inherited (it carries LOW_MEMORY) is noted with the value to go back to, and it
/// is either put back at once (claude.exe, whatever keeps its own priority) or journaled as lowered. Its parent may be
/// gone by then.
#[derive(Default)]
pub struct Low {
    known: HashMap<u32, Known>,
}
impl Low {
    /// After a crash: the jobs the last engine had lowered, so what they started is known as theirs.
    pub fn seed(&mut self, journal: &[Entry]) {
        let undone: HashSet<u64> = journal.iter().filter_map(|e| e.undo_of).collect();
        for e in journal.iter().filter(|e| e.kind == "live" && e.feature == LOW && !undone.contains(&e.id)) {
            let Some(to) = decode_restraint_before(&e.before) else { continue };
            self.known.insert(e.pid, Known { created: e.created, to: Some(to), waits: false, gone: false });
        }
    }
    pub fn is_empty(&self) -> bool {
        self.known.is_empty()
    }
    fn get(&self, pid: u32, created: u64) -> Option<&Known> {
        self.known.get(&pid).filter(|k| k.created == created)
    }
    /// What a process born to `parent` at `created` would have started with, when `parent` runs low by us.
    fn from_parent(&self, parent: u32, created: u64) -> Option<(u32, u32)> {
        let (class, io) = self.known.get(&parent).filter(|k| k.created <= created)?.to?;
        // Windows hands down only a class below normal
        let below = class == Priority::Idle.class() || class == Priority::BelowNormal.class();
        Some((if below { class } else { Priority::Normal.class() }, io.min(IoPriority::Normal.value())))
    }
    /// It has the low priority from us, or may have, and nothing is settled yet.
    pub fn reached(&self, pid: u32, parent: u32, created: u64) -> bool {
        self.get(pid, created).map_or_else(|| self.from_parent(parent, created).is_some(), |k| k.waits)
    }
    /// Judged, and nothing it inherited is left to put back.
    pub fn settled(&self, pid: u32, created: u64) -> bool {
        self.get(pid, created).is_some_and(|k| !k.waits)
    }
    /// The processes that inherited the low priority and have no row yet.
    pub fn waiting(&self) -> impl Iterator<Item = u32> + '_ {
        self.known.iter().filter(|x| x.1.waits).map(|x| *x.0)
    }
    /// One that is gone is remembered until the next call: a child may be seen only after its parent went.
    pub fn forget_exited(&mut self, alive: impl Fn(Key) -> bool) {
        self.known.retain(|p, k| {
            let was_gone = std::mem::replace(&mut k.gone, !alive((*p, k.created)));
            !(k.gone && was_gone)
        });
    }
    /// Lowest CPU, disk and memory priority for every job that has no open row yet; claude.exe and whatever keeps
    /// its own priority get back what they inherited. Returns the pids that could not be changed.
    pub fn lower<A: Actuator>(&mut self, enf: &mut Enforcer<A>, procs: &[LowProc], inherit_secs: f64, readonly: &[String], now: u64) -> Vec<Key> {
        let mut failed = Vec::new();
        let (idle, normal) = (Priority::Idle.class(), (Priority::Normal.class(), IoPriority::Normal.value()));
        // parents first: a child asks what its parent inherited
        let mut procs: Vec<&LowProc> = procs.iter().collect();
        procs.sort_by_key(|p| p.t.created);
        // all are judged before any is changed: lowering a parent again must not hide what its children had from it
        for p in &procs {
            let (pid, created) = (p.t.pid, p.t.created);
            if self.get(pid, created).is_none() {
                // only what carries our mark has it from us. No parent known (it came and went between two samples): normal
                let unseen = || (p.class == idle && p.io == 0).then_some(normal);
                let to = if p.mem == LOW_MEMORY { self.from_parent(p.parent, created).or_else(unseen) } else { None };
                self.known.insert(pid, Known { created, to, waits: to.is_some(), gone: false });
            }
        }
        // one whose row was undone while it runs has nothing from us any more, so its next children have not either
        let rows: HashSet<Key> = enf.open().iter().filter(|e| e.feature == LOW).map(|e| (e.pid, e.created)).collect();
        for (_, k) in self.known.iter_mut().filter(|(p, k)| !k.waits && !k.gone && !rows.contains(&(**p, k.created))) {
            k.to = None;
        }
        for p in procs {
            let (pid, created) = (p.t.pid, p.t.created);
            let claude = crate::engine::is_claude(&p.t.exe);
            let (low_class, low_io) = (p.class == idle, p.io == 0);
            let open = rows.contains(&(pid, created));
            let k = self.known.get_mut(&pid).expect("judged above");
            // one that raised itself again (or was raised) is lowered again; claude.exe the other way round
            if open && (claude || low_class) {
                continue;
            }
            // of what it runs at now, the part that is ours is replaced by its own
            let ours = k.to.filter(|_| k.waits || open).map(|t| (if low_class { t.0 } else { p.class }, if low_io { t.1 } else { p.io }));
            let mut act = |enf: &mut Enforcer<A>, a: Action, why: &str, before: Option<(u32, u32)>| {
                let e = enf.act_as(Mode::Live, LOW, &p.t, a, why, readonly, now, before.map(|b| encode_restraint_before(b.0, b.1)).as_deref());
                if e.kind != "live" {
                    failed.push((pid, created));
                }
                e
            };
            if let Some(own) = ours.filter(|_| claude || p.keeps) {
                // journaled as ours, then undone: the one way back, memory priority included
                let e = act(enf, Action::Restrain(Restraint::Full), KEEPS_WHY, Some(own));
                if e.kind != "live" {
                    continue;
                }
                k.waits = false;
                enf.undo_where(now, KEEPS_WHY, |x| x.id == e.id);
            }
            if p.keeps {
                continue;
            }
            if claude {
                let (class, io) = ours.unwrap_or((p.class, p.io));
                if class == idle || class == Priority::BelowNormal.class() {
                    act(enf, Action::Priority(Priority::Normal), CLAUDE_WHY, None);
                }
                if io < normal.1 {
                    act(enf, Action::IoPriority(IoPriority::Normal), CLAUDE_WHY, None);
                }
                continue;
            }
            // nothing to do: no job and nothing of ours in it; young; low by someone else's hand (governor2)
            if ours.is_none() && (!p.job || low_class && low_io) || ours.is_some() && !open && p.age_secs < inherit_secs {
                continue;
            }
            let e = act(enf, Action::Restrain(Restraint::Full), LOW_WHY, ours);
            if e.kind == "live" {
                if !k.waits && !open {
                    k.to = decode_restraint_before(&e.before);
                }
                k.waits = false;
            }
        }
        failed
    }
}

// ---------- what the app shows ----------

/// The job list: each server with its port, whether it is paused and whether it is marked "never pause"; the other jobs by
/// program, most first; and the marks of servers that do not run now (they can be taken back too).
pub fn list_json(procs: &[JobProc], servers: &Servers, marks: &BTreeMap<String, String>, open: &[Entry]) -> serde_json::Value {
    let paused: HashSet<u32> = open.iter().filter(|e| e.action == Action::Suspend).map(|e| e.pid).collect();
    let mut other: BTreeMap<&str, (u32, u32)> = BTreeMap::new();
    for p in procs.iter().filter(|p| !servers.is(p.pid) && !crate::engine::is_claude(&p.exe)) {
        let x = other.entry(p.exe.as_str()).or_default();
        *x = (x.0 + 1, x.1 + paused.contains(&p.pid) as u32);
    }
    let mut v: Vec<(&str, (u32, u32))> = other.into_iter().collect();
    v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(b.0)));
    let more = v.iter().skip(8).map(|x| x.1 .0).sum::<u32>();
    let here: HashSet<&str> = servers.list().map(|s| s.id.as_str()).collect();
    serde_json::json!({
        "servers": servers.list().map(|s| serde_json::json!({"pid": s.pid, "exe": s.exe, "name": s.name, "port": s.port, "id": s.id, "paused": paused.contains(&s.pid), "kept": marks.contains_key(&s.id)})).collect::<Vec<_>>(),
        "jobs": v.iter().take(8).map(|(e, (n, p))| serde_json::json!({"exe": e, "n": n, "paused": p})).collect::<Vec<_>>(),
        "more": more,
        "marks": marks.iter().filter(|(id, _)| !here.contains(id.as_str())).map(|(id, name)| serde_json::json!({"id": id, "name": name})).collect::<Vec<_>>(),
    })
}

/// Everything paused now, one group per reason: what (exe names with their count), why, since when.
/// Built from the open journal rows, so it says exactly what an undo would let go.
pub fn paused(open: &[Entry]) -> serde_json::Value {
    let mut g: Vec<(&Entry, u64, BTreeMap<&str, u32>)> = Vec::new();
    for e in open.iter().filter(|e| e.action == Action::Suspend) {
        // a game hold is one group whatever its rows say (the reason changes as the game loads or ends); the
        // disk's numbers change with every pause
        let same = |x: &Entry| x.feature == e.feature && (e.feature != MEMORY || x.reason.split(": ").nth(1) == e.reason.split(": ").nth(1));
        match g.iter_mut().find(|x| same(x.0)) {
            Some(x) => {
                x.1 = x.1.min(e.ts);
                *x.2.entry(&e.exe).or_insert(0) += 1;
            }
            None => g.push((e, e.ts, BTreeMap::from([(e.exe.as_str(), 1)]))),
        }
    }
    g.iter().map(|(e, since, apps)| serde_json::json!({"part": e.feature, "why": e.reason, "since": since, "count": apps.values().sum::<u32>(), "apps": apps})).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actuate::FakeActuator;

    const SLOW: Option<DiskReading> = Some(DiskReading { ms: 40.0, queue: 6.0 });
    const SLOWISH: Option<DiskReading> = Some(DiskReading { ms: 12.0, queue: 1.0 });
    const FINE: Option<DiskReading> = Some(DiskReading { ms: 0.8, queue: 0.0 });
    fn job(pid: u32, parent: u32, exe: &str) -> JobProc {
        JobProc { pid, created: 1000 + pid as u64, parent, exe: exe.into(), age_secs: 600.0, may_pause: true, ..Default::default() }
    }

    /// Slow is the wait of a transfer, never the queue alone or the idle share (it is not even an input). A heavy job is paused; a light one, one that may not be and an unread disk never.
    #[test]
    fn only_a_slow_disk_pauses_only_heavy_jobs() {
        assert!(!DiskReading { ms: 1.6, queue: 60.0 }.slow() && DiskReading { ms: 10.1, queue: 0.0 }.slow());
        assert!(SLOW.unwrap().stuck() && !DiskReading { ms: 300.0, queue: 1.0 }.stuck() && !DiskReading { ms: 9.0, queue: 40.0 }.stuck());
        let step = |disk| {
            let mut d = DiskHold::default();
            let mut p = vec![job(1, 0, "node.exe"), job(2, 0, "git.exe"), job(3, 0, "claude.exe")];
            p[2].may_pause = false;
            assert_eq!(d.update(0, disk, &p), (vec![], vec![]), "the first sample has no rate");
            (p[0].io_ops, p[1].io_ops, p[2].io_ops) = (800, 100, 9000);
            d.update(2_000, disk, &p).0
        };
        assert_eq!(step(SLOW), vec![1]);
        assert!(step(FINE).is_empty() && step(None).is_empty());
    }
    /// A disk that is only slow has to stay so for 6 s: one or two such samples pause nothing, nor do three with a
    /// fine, an unread or a missing one in between.
    #[test]
    fn a_short_slow_moment_pauses_nothing() {
        let run = |disks: &[(u64, Option<DiskReading>)]| {
            let (mut d, mut p) = (DiskHold::default(), vec![job(1, 0, "node.exe")]);
            disks.iter().find_map(|(t, r)| {
                p[0].io_ops += 50_000;
                (!d.update(*t, *r, &p).0.is_empty()).then_some(*t)
            })
        };
        let s = SLOWISH;
        // a queue of one moment on a disk that answers in 1 ms; and a disk that finishes nothing
        let of = |ms, q, n| Some(DiskReading::of(ms, q, n));
        for q in [of(1.0, 24.0, 293.0), of(0.5, 8.0, 200.0), of(1.0, 60.0, 30_000.0), of(1.0, 4.0, 0.5), of(0.0, 0.0, 0.0)] {
            assert_eq!(run(&(0..10).map(|i| (i * 2_000, q)).collect::<Vec<_>>()), None);
        }
        assert_eq!(run(&[(0, FINE), (2_000, of(0.0, 109.0, 0.0))]), Some(2_000));
        assert_eq!(of(0.0, 109.0, 0.0).unwrap().words(), "the disk is slow: nothing finished, 109 waiting");
        assert_eq!(run(&[(0, FINE), (2_000, s), (4_000, s), (6_000, s), (8_000, s)]), Some(8_000));
        assert_eq!(run(&[(0, FINE), (2_000, SLOW)]), Some(2_000), "a stuck one at once");
        for broken in [(6_000, FINE), (6_000, None)] {
            assert_eq!(run(&[(0, FINE), (2_000, s), (4_000, s), broken, (8_000, s), (10_000, s), (12_000, s)]), None);
        }
        assert_eq!(run(&[(0, FINE), (2_000, s), (22_000, s), (24_000, s), (26_000, s)]), None, "20 s without a sample");
    }
    /// The disk stays slow for 20 minutes because of our own burst after each release: the job still runs most of
    /// the time, no pause is longer than 30 s, and every run is at least 30 s.
    #[test]
    fn our_own_burst_never_holds_a_job_for_ever() {
        for step in [1_000u64, 2_000, 5_000] {
            let (mut d, mut p, mut held, mut now) = (DiskHold::default(), vec![job(1, 0, "cp.exe")], false, 0u64);
            let (mut paused_ms, mut longest, mut run, mut since, mut runs) = (0u64, 0u64, 0u64, 0u64, vec![]);
            while now < 1_200_000 {
                if !held {
                    p[0].io_ops += step; // 1000 a second while it runs
                    run += step;
                }
                let (a, b) = d.update(now, SLOW, &p);
                if held {
                    paused_ms += step;
                }
                if !a.is_empty() {
                    (held, since) = (true, now);
                    runs.push(std::mem::take(&mut run));
                }
                if !b.is_empty() {
                    held = false;
                    longest = longest.max(now - since);
                }
                now += step;
            }
            assert!(longest <= DISK_PAUSE_MS + step && runs.len() > 3, "{longest} {runs:?}");
            assert!(runs[1..].iter().all(|r| *r >= DISK_RUN_MS), "{runs:?}");
            assert!(paused_ms < 1_200_000 / 4, "paused {paused_ms} ms of 20 min at {step} ms samples");
        }
    }
    /// It goes early once the disk was fine for 5 s in a row (not on one good reading), never two release
    /// waves at once, and a stall or a sleep between two samples gives no rate.
    #[test]
    fn a_disk_pause_ends_when_the_disk_is_fine_and_a_gap_starts_none() {
        let mut d = DiskHold::default();
        let mut p: Vec<JobProc> = (1..=8).map(|i| job(i, 0, "node.exe")).collect();
        d.update(0, SLOW, &p);
        p.iter_mut().for_each(|x| x.io_ops += 5000);
        assert_eq!(d.update(1_000, SLOW, &p).0.len(), 8);
        assert!(d.update(2_000, FINE, &p).1.is_empty());
        assert!(d.update(4_000, SLOW, &p).1.is_empty(), "slow again: the 5 s start over");
        assert!(d.update(5_000, FINE, &p).1.is_empty() && d.update(9_000, FINE, &p).1.is_empty());
        assert_eq!(d.update(10_000, FINE, &p).1.len(), 5);
        assert_eq!(d.update(11_000, FINE, &p).1.len(), 3);
        assert!((1..=8).all(|i| !d.holds(i)));
        // one that left the job tree while paused is no longer held (the engine lets it go: engine::strays)
        let mut d = DiskHold::default();
        d.update(0, SLOW, &p);
        p.iter_mut().for_each(|x| x.io_ops += 5000);
        d.update(1_000, SLOW, &p);
        assert!(d.holds(1) && d.holds(2));
        d.update(2_000, SLOW, &p[1..]);
        assert!(!d.holds(1) && d.holds(2));
        let mut d = DiskHold::default();
        d.update(0, SLOW, &p);
        p.iter_mut().for_each(|x| x.io_ops += 1_000_000);
        assert!(d.update(60_000, SLOW, &p).0.is_empty(), "a minute without a sample: no rate");
        // a pid reused by another process has no history either
        d.update(61_000, SLOW, &p);
        p[0].created += 1;
        p[0].io_ops += 5000;
        assert!(d.update(62_000, SLOW, &p).0.is_empty());
    }
    /// A script that runs one short tool after another: the tool after a paused one runs.
    #[test]
    fn the_next_tool_of_a_paused_script_runs() {
        let mut d = DiskHold::default();
        let tool = |pid: u32, ops: u64| JobProc { io_ops: ops, ..job(pid, 1, "git.exe") };
        d.update(0, SLOW, &[job(1, 0, "bash.exe"), tool(2, 0)]);
        assert_eq!(d.update(1_000, SLOW, &[job(1, 0, "bash.exe"), tool(2, 900)]).0, vec![2]);
        assert_eq!(d.update(31_000, SLOW, &[job(1, 0, "bash.exe"), tool(2, 900)]).1, vec![2]);
        d.update(32_000, SLOW, &[job(1, 0, "bash.exe"), tool(3, 0)]);
        assert!(d.update(33_000, SLOW, &[job(1, 0, "bash.exe"), tool(3, 900)]).0.is_empty());
    }

    /// Runs `f(second) -> (free MB, processes)` for `secs` seconds at `step`; every step with its second.
    fn run(m: &mut MemHold, from: u64, secs: u64, step: u64, f: &dyn Fn(u64) -> (f64, Vec<JobProc>)) -> Vec<(u64, MemStep)> {
        let mut out = vec![];
        let mut t = from;
        while t <= from + secs {
            let (free, p) = f(t);
            out.extend(m.update(t * 1000, Some(free), &p, true).into_iter().map(|s| (t, s)));
            t += step;
        }
        out
    }
    fn paused_pids(s: &[(u64, MemStep)]) -> Vec<u32> {
        s.iter().filter_map(|x| if let MemStep::Pause(p, _) = x.1 { Some(p) } else { None }).collect()
    }
    fn sized(mut p: JobProc, mb: f64) -> JobProc {
        p.mem_mb = mb;
        p
    }

    /// RAM under 2 GB pauses the largest process that still grows, not a larger one that stands still, nor one
    /// whose memory goes up and comes back; 2 GB and more pauses nothing. At any sample rate, and with growth in steps.
    #[test]
    fn low_ram_pauses_the_largest_job_still_growing() {
        for step in [1, 2, 5] {
            let at = |free: f64| {
                move |t: u64| {
                    let saw = if t % 20 < 10 { 900.0 } else { 100.0 };
                    let steps = 1500.0 + (t / 15) as f64 * 200.0;
                    (free, vec![sized(job(1, 0, "still.exe"), 6000.0), sized(job(2, 0, "node.exe"), steps), sized(job(3, 0, "small.exe"), 200.0 + 20.0 * t as f64), sized(job(4, 0, "saw.exe"), 3000.0 + saw)])
                }
            };
            let mut m = MemHold::default();
            let s = run(&mut m, 0, 40, step, &at(1500.0));
            assert!(paused_pids(&s).contains(&2) && !paused_pids(&s).iter().any(|p| *p == 1 || *p == 4), "every {step} s: {s:?}");
            assert!(run(&mut MemHold::default(), 0, 120, step, &at(2048.0)).is_empty(), "2 GB free is not low");
        }
        // never one that may not be paused
        let guard = |t: u64| (900.0, vec![JobProc { may_pause: false, ..sized(job(2, 0, "claude.exe"), 100.0 * t as f64) }]);
        assert!(paused_pids(&run(&mut MemHold::default(), 0, 60, 1, &guard)).is_empty());
        // while a game hold or governor2 holds: nothing new
        let mut m = MemHold::default();
        assert!((0..60u64).all(|t| m.update(t * 1000, Some(500.0), &[sized(job(2, 0, "node.exe"), 100.0 * t as f64)], false).is_empty()));
    }
    /// They go one at a time once 3 GB are free for 10 s; between 2 and 3 GB nothing moves.
    #[test]
    fn jobs_paused_for_ram_go_one_at_a_time_when_it_is_back() {
        let mut m = MemHold::default();
        let grow = |t: u64| (1500.0, vec![sized(job(1, 0, "a.exe"), 100.0 * t as f64), sized(job(2, 0, "b.exe"), 90.0 * t as f64)]);
        assert_eq!(paused_pids(&run(&mut m, 0, 20, 1, &grow)), vec![1, 2]);
        let flat = |free: f64| move |_t: u64| (free, vec![sized(job(1, 0, "a.exe"), 2000.0), sized(job(2, 0, "b.exe"), 1800.0)]);
        assert!(run(&mut m, 21, 60, 1, &flat(2500.0)).is_empty());
        let s = run(&mut m, 82, 30, 1, &flat(3100.0));
        assert_eq!(s, vec![(92, MemStep::Resume(1)), (97, MemStep::Resume(2))]);
        assert!(!m.holds(1) && !m.holds(2));
        let mut m = MemHold::default();
        run(&mut m, 0, 20, 1, &grow);
        assert!(m.holds(1) && m.holds(2));
        m.update(21_000, Some(1500.0), &grow(21).1[1..], true);
        assert!(!m.holds(1) && m.holds(2), "1 left the job tree");
    }
    /// A new job start waits while RAM is low: a first process, and one a claude.exe starts; not a child of a job
    /// that runs already, nor a start from before RAM was low.
    #[test]
    fn new_job_starts_wait_while_ram_is_low() {
        let mut m = MemHold::default();
        let base = |t: u64| (1800.0, vec![job(1, 0, "node.exe"), JobProc { may_pause: false, ..job(2, 1, "claude.exe") }, JobProc { age_secs: t as f64 + 3.0, ..job(3, 0, "early.exe") }]);
        assert!(paused_pids(&run(&mut m, 0, 5, 1, &base)).is_empty());
        let mut p = base(6).1;
        p.extend([(4, 0, "bash.exe"), (5, 2, "bash.exe"), (6, 1, "git.exe")].map(|(a, b, e)| JobProc { age_secs: 1.0, ..job(a, b, e) }));
        let got: Vec<(u64, MemStep)> = m.update(6_000, Some(1800.0), &p, true).into_iter().map(|s| (6, s)).collect();
        assert_eq!(paused_pids(&got), vec![4, 5]);
        assert!(matches!(&got[0].1, MemStep::Pause(4, why) if why.contains("new job starts wait")));
    }
    /// A script that starts one short memory server after another (each through its own cmd.exe): the script is
    /// paused, never a server, though a server is what grows.
    #[test]
    fn a_burst_of_memory_servers_pauses_the_script_that_starts_them() {
        let at = |t: u64| {
            let mut p = vec![sized(job(1, 0, "node.exe"), 80.0)];
            // one every 6 s, each lives 9 s and grows by 60 MB a second
            for i in 0..=t / 6 {
                let age = t - i * 6;
                if age < 9 {
                    let (sh, srv) = (100 + 2 * i as u32, 101 + 2 * i as u32);
                    p.push(JobProc { age_secs: age as f64, ..job(sh, 1, "cmd.exe") });
                    p.push(JobProc { age_secs: age as f64, ..sized(job(srv, sh, "mongod.exe"), 60.0 * age as f64) });
                }
            }
            (if t < 20 { 4000.0 } else { 1700.0 }, p)
        };
        let s = run(&mut MemHold::default(), 0, 40, 1, &at);
        assert_eq!(paused_pids(&s), vec![1], "{s:?}");
        assert!(matches!(&s[0].1, MemStep::Pause(1, why) if why.contains("mongod.exe")));
    }
    /// The same with RAM low from before the first server, when nothing tells yet that it is one: no server is ever
    /// paused, at any sample rate, nor one that outlives the minute the burst is known for. The script is.
    #[test]
    fn no_server_is_paused_before_or_after_the_burst_is_known() {
        for step in [1, 2, 5] {
            let at = |t: u64| {
                let mut p = vec![sized(job(1, 0, "script.exe"), 30.0)];
                for i in 0..4u64 {
                    // one every 6 s until the script is paused; the last one stays and grows on
                    if t >= i * 6 && (t - i * 6 < 9 || i == 3) {
                        let age = t - i * 6;
                        p.push(JobProc { age_secs: age as f64, ..sized(job(10 + i as u32, 1, "server.exe"), 15.0 * age as f64 + 50.0) });
                    }
                }
                (1500.0, p)
            };
            let s = run(&mut MemHold::default(), 0, 150, step, &at);
            assert_eq!(paused_pids(&s), vec![1], "every {step} s: {s:?}");
        }
        // a job's growing child that is no server: paused once it is a minute old, or at once when it is over 2 GB
        let child = |mb: f64| move |t: u64| (1500.0, vec![job(1, 0, "node.exe"), JobProc { age_secs: t as f64, ..sized(job(2, 1, "tool.exe"), mb * t as f64) }]);
        let s = run(&mut MemHold::default(), 0, 70, 1, &child(20.0));
        assert_eq!((paused_pids(&s), s.len(), s[0].0), (vec![2], 1, 60));
        let s = run(&mut MemHold::default(), 0, 20, 1, &child(200.0));
        assert_eq!((paused_pids(&s), s[0].0), (vec![2], 11));
        // one paused before the others came is let go when the burst is known
        let mut m = MemHold::default();
        let first = |mb: f64, age: u64| JobProc { age_secs: age as f64, ..sized(job(10, 1, "server.exe"), mb) };
        run(&mut m, 0, 12, 1, &|t| (1500.0, vec![job(1, 0, "node.exe"), first(2100.0 + 50.0 * t as f64, 40 + t)]));
        assert!(m.holds(10));
        let more = |a: u32| JobProc { age_secs: 1.0, ..sized(job(a, 1, "server.exe"), 90.0) };
        m.update(13_000, Some(1500.0), &[job(1, 0, "node.exe"), first(2700.0, 53), more(11), more(12)], true);
        assert!(!m.holds(10) && m.holds(1));
    }
    /// No job at all is a sample too: the first job that starts while RAM is low waits.
    #[test]
    fn the_first_job_to_start_waits_too() {
        let mut m = MemHold::default();
        run(&mut m, 0, 5, 1, &|_| (1500.0, vec![]));
        assert!(matches!(&m.update(6_000, Some(1500.0), &[JobProc { age_secs: 0.5, ..job(4, 0, "node.exe") }], true)[..], [MemStep::Pause(4, _)]));
    }
    /// A job shell over 2 GB that grows is reported once per GB; it is ended only over 4 GB with free RAM
    /// under 2 GB. Another program that size is never ended, a shell that stands still neither.
    #[test]
    fn a_job_shell_is_ended_only_over_4_gb_with_ram_low() {
        let shell = |exe: &'static str, free: f64| move |t: u64| (free, vec![sized(job(1, 0, exe), 1500.0 + 50.0 * t as f64)]);
        let s = run(&mut MemHold::default(), 0, 70, 1, &shell("bash.exe", 8000.0));
        let (r, e): (Vec<_>, Vec<_>) = s.iter().partition(|x| matches!(x.1, MemStep::Report(1, _)));
        assert!(r.len() == 3 && e.is_empty(), "5 GB, RAM free: only reported: {s:?}");
        // low RAM comes when it is at 4.5 GB
        let late = |exe: &'static str| move |t: u64| (if t < 60 { 8000.0 } else { 1500.0 }, vec![sized(job(1, 0, exe), 1500.0 + 50.0 * t as f64)]);
        let s = run(&mut MemHold::default(), 0, 60, 1, &late("bash.exe"));
        assert!(matches!(s.last(), Some((60, MemStep::End(1, _)))) && paused_pids(&s).is_empty(), "{s:?}");
        let s = run(&mut MemHold::default(), 0, 60, 1, &late("node.exe"));
        assert_eq!((paused_pids(&s), s.len()), (vec![1], 1), "not a shell: paused, never ended");
        // at 3 GB with RAM low: paused, not ended
        let s = run(&mut MemHold::default(), 0, 30, 1, &shell("bash.exe", 1500.0));
        assert!(!s.iter().any(|x| matches!(x.1, MemStep::End(..))) && paused_pids(&s) == vec![1]);
        let still = |_t: u64| (1500.0, vec![sized(job(1, 0, "bash.exe"), 5000.0)]);
        assert!(!run(&mut MemHold::default(), 0, 90, 1, &still).iter().any(|x| matches!(x.1, MemStep::End(..) | MemStep::Pause(..))));
    }
    /// After a sleep the window starts over: memory from before and after it is never one growth.
    #[test]
    fn a_gap_is_no_growth_and_an_unread_value_pauses_nothing() {
        let mut m = MemHold::default();
        for t in 0..5u64 {
            m.update(t * 1000, Some(1500.0), &[sized(job(1, 0, "node.exe"), 100.0)], true);
        }
        for t in 50..55u64 {
            assert!(paused_pids(&[(t, m.update(t * 1000, Some(1500.0), &[sized(job(1, 0, "node.exe"), 900.0)], true).pop().unwrap_or(MemStep::Resume(0)))]).is_empty());
        }
        let mut m = MemHold::default();
        assert!((0..60u64).all(|t| m.update(t * 1000, None, &[sized(job(1, 0, "node.exe"), 100.0 * t as f64)], true).is_empty()));
    }

    /// Created at 1000 + pid; the very low I/O priority comes with the memory priority Paceline sets.
    fn low(pid: u32, parent: u32, exe: &str, class: u32, io: u32, age: f64) -> LowProc {
        LowProc { t: Target { pid, exe: exe.into(), same_user: true, own_job: true, writable: true, created: 1000 + pid as u64, ..Default::default() }, parent, class, io, mem: if io == 0 { LOW_MEMORY } else { 5 }, age_secs: age, job: true, keeps: false }
    }
    fn low_rig() -> (Low, Enforcer<FakeActuator>) {
        (Low::default(), Enforcer::new(FakeActuator { before: Some("0x20,2".into()), ..Default::default() }, 1))
    }
    fn low_rows(e: &Enforcer<FakeActuator>) -> Vec<(u32, &str)> {
        e.open().iter().map(|r| (r.pid, r.before.as_str())).collect()
    }
    /// The whole tree runs at the lowest priority, claude.exe at normal; an undo gives a child that started low
    /// (from its lowered parent) the parent's own value from before, never Idle; what governor2 lowered is left alone.
    #[test]
    fn whole_job_trees_run_low_and_claude_normal() {
        let (mut l, mut e) = low_rig();
        assert!(l.lower(&mut e, &[low(11, 0, "node.exe", 0x20, 2, 9.0)], INHERIT_SECS, &[], 5).is_empty());
        let other = LowProc { mem: 1, ..low(19, 0, "other.exe", 0x40, 0, 99.0) };
        let tree = |age: f64| vec![low(11, 0, "node.exe", 0x40, 0, 20.0), low(12, 11, "bash.exe", 0x40, 0, age), low(13, 11, "claude.exe", 0x40, 0, age), low(14, 13, "git.exe", if age > 5.0 { 0x40 } else { 0x20 }, if age > 5.0 { 0 } else { 2 }, age), other.clone()];
        let full = Action::Restrain(Restraint::Full);
        l.lower(&mut e, &tree(1.0), INHERIT_SECS, &[], 6);
        assert_eq!(low_rows(&e), vec![(11, "0x20,2"), (14, "0x20,2")], "bash.exe is low already and too young for a row");
        assert_eq!(e.act.undone, vec![(13, full.clone(), "0x20,2".into())], "claude.exe got its own values back, all three");
        let normal = |p: LowProc| if p.t.pid == 13 { LowProc { class: 0x20, io: 2, ..p } } else { p };
        l.lower(&mut e, &tree(6.0).into_iter().map(normal).collect::<Vec<_>>(), INHERIT_SECS, &[], 11);
        assert_eq!(low_rows(&e).last(), Some(&(12, "0x20,2")));
        // nothing more on the next sample; one that raised itself is lowered again; claude.exe low by another hand is raised
        let n = e.act.applied.len();
        l.lower(&mut e, &tree(8.0).into_iter().map(normal).collect::<Vec<_>>(), INHERIT_SECS, &[], 12);
        assert_eq!(e.act.applied.len(), n);
        l.lower(&mut e, &[low(11, 0, "node.exe", 0x20, 2, 30.0), low(13, 11, "claude.exe", 0x4000, 2, 30.0)], INHERIT_SECS, &[], 13);
        assert_eq!(e.act.applied[n..], [(11, full), (13, Action::Priority(Priority::Normal))]);
        e.undo_where(14, "off", |r| r.feature == LOW);
        assert!(e.open().is_empty() && e.act.undone.iter().all(|u| !u.2.starts_with("0x40")));
    }
    /// Parents that are gone before the child has a row: the launcher of a detached worker seen at one sample, its own
    /// row closed; a child of a parent that never got a row; one whose parent no sample saw. Each gets its row, with
    /// normal to go back to; what runs low by itself is left alone.
    #[test]
    fn a_child_keeps_its_own_undo_value_when_its_parent_is_gone() {
        let (mut l, mut e) = low_rig();
        l.lower(&mut e, &[low(11, 5, "node.exe", 0x20, 2, 9.0)], INHERIT_SECS, &[], 100);
        l.lower(&mut e, &[low(12, 11, "worker.exe", 0x40, 0, 1.0), low(13, 12, "sh.exe", 0x40, 0, 0.5)], INHERIT_SECS, &[], 101);
        assert_eq!(e.open().len(), 1, "both too young for a row");
        e.close_exited(102, |_| Some(0)); // the launcher ended
        l.forget_exited(|k| k.0 > 11);
        // 16: started by the launcher just before it ended, first seen now, and no job by name
        let mut late: Vec<LowProc> = [(12, 9.0), (13, 9.0), (15, 6.0), (16, 6.0)].iter().map(|(p, age)| LowProc { job: *p != 16, ..low(*p, if *p == 15 { 7 } else { 11 }, "tool.exe", 0x40, 0, *age) }).collect();
        late.push(LowProc { mem: 5, ..low(19, 0, "old.exe", 0x40, 0, 900.0) });
        late.push(LowProc { job: false, ..low(20, 11, "raised.exe", 0x20, 2, 6.0) });
        late.push(LowProc { job: false, mem: LOW_MEMORY, ..low(21, 11, "half.exe", 0x20, 2, 6.0) });
        l.lower(&mut e, &late, INHERIT_SECS, &[], 110);
        assert_eq!(low_rows(&e), vec![(12, "0x20,2"), (13, "0x20,2"), (15, "0x20,2"), (16, "0x20,2"), (21, "0x20,2")], "old.exe is low by itself, raised.exe is no job and has nothing of ours");
        l.forget_exited(|k| k.0 == 12);
        assert!(!l.reached(30, 11, 1030) && l.reached(30, 12, 1030), "the launcher is forgotten at the second round");
    }
    /// An app that keeps its own priority gets back what it inherited at first sight, once: a rule that then sets it to
    /// idle is not fought. Its own part of a value is kept, a parent's class above normal is no child's.
    #[test]
    fn what_keeps_its_own_priority_is_put_back_once() {
        let (mut l, mut e) = low_rig();
        e.act.before = Some("0x8000,2".into());
        l.lower(&mut e, &[low(11, 0, "node.exe", 0x8000, 2, 9.0)], INHERIT_SECS, &[], 5);
        let app = |pid, class, io, age| LowProc { keeps: true, ..low(pid, 11, "app.exe", class, io, age) };
        for now in 6..9 {
            // 12 and 13 inherited (13 raised its class itself), 14 runs normal from the start and goes idle itself later
            let v = if now == 6 { [app(12, 0x40, 0, 1.0), app(13, 0x80, 0, 1.0), app(14, 0x20, 2, 1.0)] } else { [app(12, 0x40, 0, 9.0), app(13, 0x80, 2, 9.0), app(14, 0x40, 0, 9.0)] };
            assert!(l.lower(&mut e, &v, INHERIT_SECS, &[], now).is_empty());
        }
        let back: Vec<(u32, &str)> = e.act.undone.iter().map(|u| (u.0, u.2.as_str())).collect();
        assert_eq!(back, vec![(12, "0x20,2"), (13, "0x80,2")]);
        assert_eq!(low_rows(&e), vec![(11, "0x8000,2")]);
        // a job that raised only its class before it was seen still has our disk priority: that goes back too
        l.lower(&mut e, &[low(15, 11, "tool.exe", 0x20, 0, 6.0)], INHERIT_SECS, &[], 9);
        assert_eq!(low_rows(&e).last(), Some(&(15, "0x20,2")));
    }
    /// A program that sets itself to Idle has that from nobody: a job is lowered with Idle to go back to, an app that
    /// keeps its own priority is not touched. Whoever started it: a lowered job, claude.exe or a kept app that got
    /// normal back, one whose row was undone, a job under a rule. One of our own rows undone ends what is handed down.
    #[test]
    fn a_priority_a_process_set_itself_is_its_own() {
        let (mut l, mut e) = low_rig();
        let own = |pid, parent| LowProc { mem: 5, ..low(pid, parent, "x.exe", 0x40, 2, 1.0) };
        l.lower(&mut e, &[low(11, 0, "node.exe", 0x20, 2, 9.0), low(12, 0, "node.exe", 0x20, 2, 9.0)], INHERIT_SECS, &[], 5);
        l.lower(&mut e, &[low(13, 11, "claude.exe", 0x40, 0, 1.0), LowProc { keeps: true, ..low(14, 11, "app.exe", 0x40, 0, 1.0) }], INHERIT_SECS, &[], 6);
        e.undo_where(7, "no job any more", |r| r.pid == 12);
        e.act.before = Some("0x40,2".into());
        let n = (e.act.applied.len(), e.act.undone.len());
        for now in 8..11 {
            let v: Vec<LowProc> = [(21, 11), (22, 12), (23, 13), (24, 14)].iter().filter(|x| now == 8 || x.0 > 30).map(|x| own(x.0, x.1)).chain([(31, 11), (32, 13), (33, 14)].iter().map(|x| LowProc { keeps: true, ..own(x.0, x.1) })).collect();
            l.lower(&mut e, &v, INHERIT_SECS, &[], now);
        }
        assert_eq!(low_rows(&e), vec![(11, "0x20,2"), (21, "0x40,2"), (22, "0x40,2"), (23, "0x40,2"), (24, "0x40,2")]);
        assert_eq!((e.act.applied.len(), e.act.undone.len()), (n.0 + 4, n.1), "the kept ones are not touched");
        // Idle and our memory priority by its own choice, under claude.exe: still its own
        l.lower(&mut e, &[LowProc { mem: LOW_MEMORY, ..own(25, 13) }], INHERIT_SECS, &[], 12);
        assert_eq!(low_rows(&e).last(), Some(&(25, "0x40,2")));
    }
    /// The engine was killed: its rows tell the next one what a child of theirs goes back to. One that runs low by
    /// governor2 is not among them.
    #[test]
    fn after_a_crash_the_children_are_still_known() {
        let (mut l, mut e) = low_rig();
        e.act.before = Some("0x4000,1".into());
        let p = |pid: u32, class: u32, io: u32| low(pid, 11, "x.exe", class, io, 60.0);
        l.lower(&mut e, &[p(11, 0x20, 2)], INHERIT_SECS, &[], 1100);
        let journal = e.drain();
        let (mut l, mut e) = low_rig();
        l.seed(&journal);
        l.lower(&mut e, &[p(11, 0x20, 2), LowProc { mem: 1, ..p(12, 0x40, 0) }, p(13, 0x40, 0)], INHERIT_SECS, &[], 1300);
        assert_eq!(low_rows(&e), vec![(11, "0x20,2"), (13, "0x4000,1")]);
    }
    /// One look a second at made-up job processes: (pid, parent, exe, command line, ports it listens on).
    type Row = (u32, u32, &'static str, &'static str, Vec<u16>);
    fn servers(s: &mut Servers, from: u64, secs: u64, marked: &str, at: &dyn Fn(u64) -> Vec<Row>) {
        for t in from..from + secs {
            let v = at(t);
            let p: Vec<JobProc> = v.iter().map(|x| job(x.0, x.1, x.2)).collect();
            let ports: HashMap<u32, Vec<u16>> = v.iter().filter(|x| !x.4.is_empty()).map(|x| (x.0, x.4.clone())).collect();
            s.update(t * 1000, &p, &|p| v.iter().find(|x| x.0 == p).map(|x| x.3), Some(&ports), &|id| id == marked, &|_| vec![]);
        }
    }
    fn serving(secs: u64, at: &dyn Fn(u64) -> Vec<Row>) -> Vec<u32> {
        let mut s = Servers::default();
        servers(&mut s, 0, secs, "", at);
        let mut v: Vec<u32> = s.pids().iter().copied().collect();
        v.sort_unstable();
        v
    }
    /// A steady port, a dev server's command, or a script called server that listens; never a browser's debugging port, a
    /// test's short server or a job without a port.
    #[test]
    fn a_program_that_serves_a_page_is_a_server_and_not_a_job() {
        let one = |exe, cmd, ports: &'static [u16]| move |_: u64| -> Vec<Row> { vec![(9, 0, exe, cmd, ports.to_vec())] };
        assert!(serving(29, &one("node.exe", "node app.js", &[3000])).is_empty());
        assert_eq!(serving(32, &one("node.exe", "node app.js", &[3000])), [9]);
        for cmd in ["node C:/Apps/node_modules/vite/bin/vite.js", "node C:/Apps/node_modules/next/dist/bin/next dev -p 3001", "node a/node_modules/webpack/bin/webpack.js serve", "node a/node_modules/http-server/bin/http-server -p 80"] {
            assert_eq!(serving(1, &one("node.exe", cmd, &[])), [9], "{cmd}");
        }
        assert_eq!(serving(1, &one("python.exe", "python -m http.server 8000", &[])), [9]);
        assert_eq!(serving(1, &one("node.exe", "node D:/Apps/server.js", &[8080])), [9], "from the moment it listens");
        for (exe, cmd) in [("node.exe", "node C:/Apps/node_modules/vite/bin/vite.js build"), ("node.exe", "node a/node_modules/next/dist/bin/next build"), ("node.exe", "node a/node_modules/vitest/vitest.mjs run"), ("node.exe", "node D:/Apps/server.js"), ("git.exe", "git status")] {
            assert!(serving(60, &one(exe, cmd, &[])).is_empty(), "{cmd}");
        }
        for (exe, cmd) in [("chrome.exe", "chrome --headless=new --remote-debugging-port=9222"), ("chromedriver.exe", "chromedriver --port=9515"), ("node.exe", "node --inspect work.js")] {
            let ports: &'static [u16] = if exe == "node.exe" { &[9229] } else { &[9222] };
            assert!(serving(300, &one(exe, cmd, ports)).is_empty(), "{cmd}");
        }
        // a test's own server, called server.js, for 20 s
        let test = |t: u64| -> Vec<Row> {
            let mut v: Vec<Row> = vec![(1, 0, "node.exe", "node a/node_modules/mocha/bin/mocha.js", vec![])];
            v.extend((t % 40 < 20).then(|| (100 + (t / 40) as u32, 1, "node.exe", "node D:/Apps/server.js", vec![5000])));
            v
        };
        assert!(serving(300, &test).is_empty());
    }
    /// On and off never adds up to steady; a server that stops listening is one for 30 s more; a gap nobody looked in counts for nothing.
    #[test]
    fn steady_is_without_a_break() {
        let node = |ports: Vec<u16>| -> Vec<Row> { vec![(9, 0, "node.exe", "node app.js", ports)] };
        assert!(serving(600, &|t| node(if t % 20 < 18 { vec![3000] } else { vec![] })).is_empty());
        let mut s = Servers::default();
        servers(&mut s, 0, 40, "", &|_| node(vec![3000]));
        assert!(s.is(9) && s.list().next().unwrap().port == Some(3000));
        servers(&mut s, 40, 25, "", &|_| node(vec![]));
        assert!(s.is(9), "it restarts its listener");
        servers(&mut s, 65, 10, "", &|_| node(vec![]));
        assert!(!s.is(9));
        let mut s = Servers::default();
        servers(&mut s, 0, 5, "", &|_| node(vec![3000]));
        servers(&mut s, 600, 5, "", &|_| node(vec![3000]));
        assert!(!s.is(9));
        servers(&mut s, 605, 30, "", &|_| node(vec![3000]));
        assert!(s.is(9));
        // the port list was not read: nothing changes
        s.update(636_000, &[job(9, 0, "node.exe")], &|_| Some("node app.js"), None, &|_| false, &|_| vec![]);
        assert!(s.is(9));
        // the same pid, another process
        s.update(637_000, &[JobProc { created: 5, ..job(9, 0, "node.exe") }], &|_| Some("node app.js"), Some(&HashMap::from([(9, vec![3000])])), &|_| false, &|_| vec![]);
        assert!(!s.is(9));
    }
    /// What reads its output up to claude.exe, and what a dev server started for itself, belong to it; the other jobs do not.
    #[test]
    fn what_belongs_to_a_server() {
        let tree = |_: u64| -> Vec<Row> {
            vec![
                (1, 0, "node.exe", "node run.js", vec![]),
                (2, 1, "claude.exe", "claude", vec![]),
                (3, 2, "bash.exe", "bash -c 'npm run dev'", vec![]),
                (4, 3, "node.exe", "node npm-cli.js run dev", vec![]),
                (5, 4, "node.exe", "node a/node_modules/vite/bin/vite.js", vec![5173]),
                (6, 5, "esbuild.exe", "esbuild --service", vec![]),
                (7, 2, "bash.exe", "bash -c tsc", vec![]),
                (8, 7, "node.exe", "node a/node_modules/typescript/bin/tsc", vec![]),
            ]
        };
        assert_eq!(serving(1, &tree), [3, 4, 5, 6]);
        // no claude.exe above: the shell in front of it, not the script that runs everything
        let bare = |_: u64| -> Vec<Row> { vec![(1, 0, "node.exe", "node run.js", vec![]), (3, 1, "cmd.exe", "cmd /c vite", vec![]), (5, 3, "node.exe", "node a/node_modules/vite/bin/vite.js", vec![5173]), (8, 1, "rustc.exe", "rustc", vec![])] };
        assert_eq!(serving(1, &bare), [3, 5]);
        let mut s = Servers::default();
        servers(&mut s, 0, 1, "", &tree);
        let x = s.list().next().unwrap().clone();
        assert_eq!((s.list().count(), x.pid, x.name.as_str(), x.port, s.kept().len()), (1, 5, "vite", Some(5173), 0));
        servers(&mut s, 1, 1, &x.id, &tree);
        assert_eq!(s.kept().len(), 4);
        let tree_procs: Vec<JobProc> = tree(0).iter().map(|x| job(x.0, x.1, x.2)).collect();
        let marks = BTreeMap::from([(x.id.clone(), "vite".to_string()), ("0123".into(), "old".into())]);
        let v = list_json(&tree_procs, &s, &marks, &[]);
        assert_eq!((v["servers"][0]["port"].as_u64(), v["servers"][0]["kept"].as_bool(), v["marks"][0]["name"].as_str()), (Some(5173), Some(true), Some("old")), "{v}");
        assert_eq!(v["jobs"].as_array().unwrap().iter().map(|j| (j["exe"].as_str().unwrap(), j["n"].as_u64().unwrap())).collect::<Vec<_>>(), [("node.exe", 2), ("bash.exe", 1)], "servers and claude.exe are not among them");
        // the same command at the next start has the same id, another one not; the line itself is not in it
        assert_eq!(server_id("Node.exe", "\"C:\\Apps\\node.exe\"  A/vite.js"), server_id("node.exe", "node a/vite.js"));
        assert_ne!(server_id("node.exe", "node a/vite.js"), server_id("node.exe", "node b/vite.js"));
    }
    /// Started again, a server and what starts it are one before it listens, also for the next engine; marked, it is kept.
    /// Only for a while, only by the same command line, and never a test's own.
    #[test]
    fn a_server_that_starts_again_is_known_before_it_listens() {
        let mut l = crate::startlimit::Learned::default();
        let row = |pid, parent, exe: &str, age| JobProc { age_secs: age, ..job(pid, parent, exe) };
        let look = |s: &mut Servers, l: &crate::startlimit::Learned, t: u64, v: &[(JobProc, &str)], ports: &[(u32, u16)], mark: &str| {
            let p: Vec<JobProc> = v.iter().map(|x| x.0.clone()).collect();
            s.update(t, &p, &|p| v.iter().find(|x| x.0.pid == p).map(|x| x.1), Some(&ports.iter().map(|x| (x.0, vec![x.1])).collect()), &|id| id == mark, &|id| l.server(id));
        };
        let tree = |a: f64| [(row(1, 0, "claude.exe", 900.0), "claude"), (row(2, 1, "bash.exe", a), "bash -c 'npm run dev'"), (row(3, 2, "node.exe", a), "node npm-cli.js run dev"), (row(4, 3, "node.exe", a), "node app.js")];
        let mut s = Servers::default();
        for t in 0..32 {
            look(&mut s, &l, t * 1000, &tree(t as f64), &[(4, 3000)], "");
        }
        let id = s.list().next().unwrap().id.clone();
        assert!(s.seen().iter().filter(|x| l.serves(&x.0, &x.1, 5)).count() == 3 && !s.seen().iter().any(|x| l.serves(&x.0, &x.1, 6)), "{:?}", s.seen());
        let l: crate::startlimit::Learned = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        // the shell alone, then all of it, nothing listens yet
        for (n, all) in [(2, 1), (3, 2), (4, 3)] {
            let mut s = Servers::default();
            look(&mut s, &l, 0, &tree(1.0)[..n], &[], "");
            assert_eq!((s.pids().len(), s.kept().len()), (all, 0));
            look(&mut s, &l, 1000, &tree(1.0)[..n], &[], &id);
            assert_eq!((s.pids().len(), s.kept().len()), (all, all), "marked, with {n} of them there");
        }
        let one = |l: &crate::startlimit::Learned, v: &[(JobProc, &str)], mark: &str| {
            let mut s = Servers::default();
            look(&mut s, l, 0, v, &[], mark);
            (s.pids().len(), s.kept().len())
        };
        let app = |age| (row(4, 0, "node.exe", age), "node app.js");
        assert_eq!(one(&l, &[app(200.0)], ""), (0, 0), "it never listened: a job");
        assert_eq!(one(&Default::default(), &[app(200.0)], &id), (1, 1), "the owner's mark needs nothing else");
        assert_eq!(one(&l, &[(row(4, 0, "node.exe", 1.0), "node other.js"), (row(5, 0, "bash.exe", 1.0), "bash -c tsc")], &id), (0, 0));
        assert_eq!(one(&l, &[(row(1, 0, "node.exe", 1.0), "node a/node_modules/mocha/bin/mocha.js"), (row(4, 1, "node.exe", 1.0), "node app.js")], ""), (0, 0));
    }
    /// Whatever stood above a server stands for it at the next start, whichever program it is and however long it takes; with
    /// no claude.exe above, only until the server runs. The other jobs it starts are jobs.
    #[test]
    fn what_starts_a_server_again_is_no_job_until_it_runs() {
        const TOP: &[&str] = &["bash -c 'turbo dev'", "node npm-cli.js run dev", "node a/node_modules/nodemon/bin/nodemon.js app.js", "node run.js --all", "turbo dev", "turbo"];
        for (claude, top) in [true, false].into_iter().flat_map(|c| TOP.iter().map(move |t| (c, *t))) {
            let exe = |c: &str| if c.starts_with("node") { "node.exe" } else if c.starts_with("bash") { "bash.exe" } else { "turbo.exe" };
            // 1 claude.exe (or a plain script), 2 and 3 the starters, 4 the marked server, 5 one that is not marked, 6 another job
            let rows = |age: f64, n: &[u32]| -> Vec<(JobProc, &str)> {
                let all = [(1, 0, if claude { "claude.exe" } else { "python.exe" }, if claude { "claude" } else { "python all.py" }), (2, 1, exe(top), top), (3, 2, "node.exe", "node step.js"), (4, 3, "node.exe", "node app.js"), (5, 3, "node.exe", "node api.js"), (6, 3, "node.exe", "node other.js")];
                all.into_iter().filter(|x| x.0 == 1 || n.contains(&x.0)).map(|x| (JobProc { age_secs: age, ..job(x.0, x.1, x.2) }, x.3)).collect()
            };
            let mut l = crate::startlimit::Learned::default();
            let look = |s: &mut Servers, l: &crate::startlimit::Learned, t: u64, v: &[(JobProc, &str)], ports: &[u32], mark: &str| {
                let p: Vec<JobProc> = v.iter().map(|x| x.0.clone()).collect();
                s.update(t * 1000, &p, &|p| v.iter().find(|x| x.0.pid == p).map(|x| x.1), Some(&ports.iter().map(|p| (*p, vec![3000 + *p as u16])).collect()), &|id| id == mark, &|id| l.server(id));
                let sorted = |h: &HashSet<u32>| {
                    let mut v: Vec<u32> = h.iter().copied().filter(|p| *p > 1).collect();
                    v.sort_unstable();
                    v
                };
                (sorted(s.pids()), sorted(s.kept()))
            };
            let mut s = Servers::default();
            for t in 0..32 {
                look(&mut s, &l, t, &rows(t as f64, &[2, 3, 4, 5, 6]), &[4, 5], "");
            }
            s.seen().iter().for_each(|x| {
                l.serves(&x.0, &x.1, 5);
            });
            let mark = s.list().find(|x| x.pid == 4).unwrap().id.clone();
            let at = |age: f64, n: &[u32], ports: &[u32]| look(&mut Servers::default(), &l, 0, &rows(age, n), ports, &mark);
            let what = format!("{top}, claude.exe above {claude}");
            // the starters come up one after the other, the server late: kept all the way, the job beside it never
            for age in [1.0, 100.0, 900.0] {
                assert_eq!(at(age, &[2], &[]).1, [2], "{what} at {age}");
                assert_eq!(at(age, &[2, 3, 6], &[]).1, [2, 3], "{what} at {age}");
                assert_eq!(at(age, &[2, 3, 5, 6], &[5]).1, [2, 3], "{what} at {age}: the other server is up, this one is not");
                assert_eq!(at(age, &[2, 3, 4, 5, 6], &[]).1.contains(&4), true, "{what} at {age}");
            }
            // it runs: as at its first start, so a script above that runs other jobs too is a job again
            let now = at(900.0, &[2, 3, 4, 5, 6], &[4, 5]).1;
            assert_eq!(now, if claude { vec![2, 3, 4] } else { vec![4] }, "{what}");
            // not marked: no job for 2 minutes, then one, and never kept
            let plain = |age: f64| look(&mut Servers::default(), &l, 0, &rows(age, &[2, 3, 6]), &[], "");
            assert_eq!((plain(1.0), plain(200.0)), ((vec![2, 3], vec![]), (vec![], vec![])), "{what}");
        }
    }
    /// The disk hold and the memory rule leave a server alone: the engine tells them by `may_pause`, from the one definition.
    #[test]
    fn no_part_but_the_game_hold_pauses_a_server() {
        let (mut d, mut p) = (DiskHold::default(), vec![JobProc { may_pause: false, ..job(1, 0, "node.exe") }]);
        for t in 0..60u64 {
            p[0].io_ops += 90_000;
            assert!(d.update(t * 2_000, SLOW, &p).0.is_empty());
        }
    }
    #[test]
    fn what_is_paused_is_grouped_by_reason_with_its_start() {
        let row = |id: u64, ts: u64, part: &str, exe: &str, why: &str| -> Entry {
            serde_json::from_value(serde_json::json!({"id": id, "ts": ts, "kind": "live", "feature": part, "pid": id, "exe": exe, "action": "suspend", "reason": why, "before": "", "created": 5})).unwrap()
        };
        let mut open = vec![row(1, 50, "hold", "node.exe", "game running (a.exe): our jobs held"), row(2, 40, "hold", "node.exe", "quiet window after a.exe: our jobs held"), row(3, 60, DISK, "cp.exe", "the disk is slow: 9 ms per transfer, 3 waiting"), row(4, 70, MEMORY, "a.exe", "RAM is low, 1.5 GB free: new job starts wait"), row(5, 71, MEMORY, "b.exe", "RAM is low, 1.4 GB free: it is the largest job still growing, 2.0 GB")];
        open.push(Entry { action: Action::Restrain(Restraint::Full), ..row(6, 1, LOW, "node.exe", LOW_WHY) });
        let v = paused(&open);
        let rows = v.as_array().unwrap();
        assert_eq!(rows.len(), 4, "{v}");
        assert_eq!((rows[0]["since"].as_u64(), rows[0]["count"].as_u64(), rows[0]["apps"]["node.exe"].as_u64()), (Some(40), Some(2), Some(2)));
        assert!(paused(&[]).as_array().unwrap().is_empty());
    }
}
