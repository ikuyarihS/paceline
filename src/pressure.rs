//! Keeps the app in front responsive while background work floods the CPU, the memory or the disk.
//!
//! `Detector` turns cheap readings (total CPU, the busiest disk, free RAM and hard page-ins) into pressure that starts
//! within seconds and ends with hysteresis. `families` sums what each app uses over all its processes. `Choke::tick`
//! is the one decision: calm the background apps behind the pressure (or, while a game runs, all of them that matter),
//! then pause our own jobs when that was not enough, and undo it all when it is over. It writes through the
//! journal like every other part, so a stop, a crash or an update undoes it too.
use crate::actuate::Actuator;
use crate::safety::{Action, Restraint, Target};
use crate::shadow::{Enforcer, Entry, Mode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Journal feature of a calming, and of a pause of our own jobs.
pub const CALM: &str = "calm";
pub const PAUSE: &str = "hold-choke";
/// The memory priority of a calmed app: one step under normal (5), so its memory is not the first to go, and the mark a
/// calmed app leaves on what it starts.
pub const CALM_MEMORY: u32 = 4;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct PressureCfg {
    pub enabled: bool,
    /// The disk is stuck: a request waits this long (ms) with at least `disk_queue` of them waiting.
    pub disk_wait_ms: f64,
    pub disk_queue: f64,
    /// Memory runs out: less than this share of RAM is free, and Windows reads this many pages a second back from disk.
    pub free_ram_pct: f64,
    pub pageins_per_sec: f64,
    /// An app counts as a cause from this share of the CPU on, all its processes together.
    pub group_cpu_pct: f64,
    /// Step 2: pause our own jobs (hold.job_roots) when calming did not help within `pause_after_secs`.
    pub pause: bool,
    pub pause_after_secs: u64,
    /// Keep calmed apps off a few whole cores: "auto" (where it was measured to help), "on", "off".
    pub steer: String,
    pub reserve_cores: u32,
    /// Calm background apps for as long as a game runs, before the PC chokes.
    pub games: bool,
    /// One note when a game starts with little free RAM: which apps hold the most.
    pub low_ram_note: bool,
    /// Leave out a few memory cleans at random while RAM is nearly full, to measure what a clean does.
    pub measure_cleaner: bool,
}
impl Default for PressureCfg {
    fn default() -> Self {
        PressureCfg {
            enabled: true,
            disk_wait_ms: 25.0,
            disk_queue: 4.0,
            free_ram_pct: 15.0,
            pageins_per_sec: 1000.0,
            group_cpu_pct: 10.0,
            pause: true,
            pause_after_secs: 20,
            steer: "auto".into(),
            reserve_cores: 2,
            games: true,
            low_ram_note: true,
            measure_cleaner: true,
        }
    }
}

// ---------- readings and triggers ----------

/// The busiest disk since the last reading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiskNow {
    /// "0 C: D:"
    pub name: String,
    pub ms: f64,
    pub queue: f64,
    pub per_sec: f64,
}
impl DiskNow {
    /// How long one request waits. A disk that finished nothing reports 0 ms, so the queue against what it got done
    /// counts too (Little's law): 109 waiting and none done is the longest wait there is.
    pub fn wait_ms(&self) -> f64 {
        let by_queue = if self.queue < 1.0 { 0.0 } else { (self.queue * 1000.0 / self.per_sec.max(0.1)).min(60_000.0) };
        // the queue is one moment, the average a whole second: a short queue says nothing on its own
        if self.queue >= 8.0 || self.per_sec < 1.0 { self.ms.max(by_queue) } else { self.ms }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// MB a second read from all disks
    pub read_mb: Option<f64>,
    pub cpu: f64,
    pub disk: Option<DiskNow>,
    pub free_mb: Option<f64>,
    pub total_mb: f64,
    pub pageins: Option<f64>,
    /// 19 of 20 turns of a normal thread came sooner than this, over the last 5 s (feel::Feel)
    pub late_ms: Option<f64>,
    /// the same over the last 2 s: the 5 s still hold the long waits of a load that is over
    pub late_now: Option<f64>,
}
impl Reading {
    pub fn free_pct(&self) -> Option<f64> {
        self.free_mb.filter(|_| self.total_mb > 0.0).map(|f| 100.0 * f / self.total_mb)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Cpu,
    Disk,
    Memory,
}
pub const KINDS: [Kind; 3] = [Kind::Cpu, Kind::Disk, Kind::Memory];
impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Cpu => "CPU",
            Kind::Disk => "disk",
            Kind::Memory => "memory",
        }
    }
}

/// Readings older than this say nothing about now.
const WINDOW_MS: u64 = 5_000;
/// Two readings further apart (the PC slept, the engine was stuck) are no unbroken stretch.
pub const GAP_MS: u64 = 15_000;
/// Pressure is over after this long without it; twice as long after each quick return, up to the cap.
const QUIET_MS: u64 = 10_000;
const QUIET_MAX_MS: u64 = 80_000;
const RELAPSE_MS: u64 = 60_000;
const CLEAN_MS: u64 = 300_000;
/// Late turns this long after a full CPU are still its own (Reading::late_now looks 2 s back).
const ECHO_MS: u64 = 3_000;
/// This long after the last look that would have started it, it is over, however uneven the time since was: a PC short of
/// RAM reads some pages back every few seconds for hours, and each time the quiet stretch began anew.
const LAST_MS: u64 = 120_000;
/// The same while slowed programs still fill the cores they made wait: that is why nothing waits, so it is looked at
/// without the slowing only then.
const TRY_MS: u64 = 300_000;
/// A program that used next to nothing for this long is given back, whatever goes on around it.
const IDLE_MS: u64 = 60_000;
/// This many threads without a core are no accident of one moment.
const QUEUED: u32 = 4;

#[derive(Clone, Debug)]
struct Track {
    hits: VecDeque<(u64, bool)>,
    since: Option<u64>,
    fine_since: Option<u64>,
    quiet: u64,
    ended: Option<u64>,
    /// the last look that would have started it
    choked: u64,
    /// the last look at all, one without an answer too
    seen: Option<u64>,
}
impl Default for Track {
    fn default() -> Self {
        Track { hits: VecDeque::new(), since: None, fine_since: None, quiet: QUIET_MS, ended: None, choked: 0, seen: None }
    }
}
impl Track {
    /// Of a time nobody looked in no more than GAP_MS counts.
    fn clock(&mut self, ms: u64) {
        let away = self.seen.replace(ms).map_or(0, |t| ms.saturating_sub(t));
        self.choked += away.saturating_sub(GAP_MS);
    }
    fn over(&mut self, ms: u64) {
        (self.since, self.fine_since, self.ended) = (None, None, Some(ms));
        self.hits.clear();
    }
    /// The counter did not answer: neither pressure nor the end of it, but the time since the last choke goes on.
    fn unread(&mut self, ms: u64, last: u64) {
        self.clock(ms);
        if self.since.is_some() && ms.saturating_sub(self.choked) >= last {
            self.over(ms);
        }
    }
    /// `span`: hits this far apart are needed before it counts. `last`: over at the latest this long after the last choke.
    fn note(&mut self, ms: u64, hit: bool, fine: bool, span: u64, last: u64) {
        self.clock(ms);
        let gap = self.hits.back().is_some_and(|h| ms.saturating_sub(h.0) > GAP_MS);
        self.hits.push_back((ms, hit));
        while self.hits.front().is_some_and(|h| ms.saturating_sub(h.0) > WINDOW_MS) {
            self.hits.pop_front();
        }
        let on: Vec<u64> = self.hits.iter().filter(|h| h.1).map(|h| h.0).collect();
        let long = on.first().zip(on.last()).is_some_and(|(a, b)| b - a >= span);
        let often = hit && on.len() * 2 >= self.hits.len();
        match self.since {
            None => {
                if often && long {
                    self.quiet = match self.ended {
                        Some(e) if ms.saturating_sub(e) < RELAPSE_MS => (self.quiet * 2).min(QUIET_MAX_MS),
                        Some(e) if ms.saturating_sub(e) < CLEAN_MS => self.quiet,
                        _ => QUIET_MS,
                    };
                    (self.since, self.fine_since, self.choked) = (Some(on[0]), None, ms);
                }
            }
            Some(_) => {
                // looks further apart than the window: the one hit is all that is known
                if often && (long || self.hits.len() == 1) {
                    self.choked = ms;
                }
                // (after a gap the quiet stretch starts now)
                self.fine_since = if !fine { None } else if gap { Some(ms) } else { self.fine_since.or(Some(ms)) };
                if self.fine_since.is_some_and(|from| ms.saturating_sub(from) >= self.quiet) || ms.saturating_sub(self.choked) >= last {
                    self.over(ms);
                }
            }
        }
    }
}

/// From this on, by the number as it is shown, a PC or a core counts as maxed out: the time and the cores that are counted.
pub const MAXED: f64 = 85.0;
pub fn maxed(cpu: f64) -> bool {
    cpu.round_ties_even() >= MAXED
}
/// Words of a record ("the CPU is full (100%)") as what was: they have the most that was read, not what is now.
pub fn past(words: &str) -> String {
    words.replace(" is full", " was full").replace(" is stuck", " was stuck")
}
/// This record's programs only waited for a CPU that was not full by its number, and nothing else filled the PC.
pub fn only_waited(kinds: &[String], words: &str) -> bool {
    matches!(kinds, [k] if k == "cpu") && words.starts_with("programs waited")
}

/// Which of the three is choking the PC, from readings about a second apart (uneven steps are fine).
#[derive(Clone, Debug, Default)]
pub struct Detector {
    t: [Track; 3],
    pub last: Reading,
    /// the worst since each began: what is told, however the last reading looks
    /// programs waited for a CPU that did not look full: the most it read meanwhile (None: it was full by its own number)
    part_full: Option<f64>,
    /// looks at a CPU that was full, and at one that kept programs waiting without being full
    looks: (u32, u32),
    full_ms: Option<u64>,
    /// this look: waits on a CPU that is not full; and a CPU still about as busy as when it choked
    part_now: bool,
    /// this look: programs wait for it, full or not by its own number, and not only as an echo of a full one
    waits_now: bool,
    cpu_busy: bool,
    /// CPU of all background apps now, and the most of it while programs waited; something is slowed
    back: f64,
    back_peak: f64,
    masked: bool,
    /// the most the CPU read while it was full or kept programs waiting
    top: f64,
    /// threads of background apps that could run and had no core, at the last two looks
    queued: [u32; 2],
    peak_late: f64,
    peak_queue: f64,
}
impl Detector {
    pub fn note(&mut self, cfg: &PressureCfg, cpu_pct: f64, r: &Reading, ms: u64) {
        // On a CPU with two kinds of cores Windows keeps the fast ones for the app in front and sends the rest to the small
        // ones: those are full, everything there waits, and the whole CPU reads 43% (measured on an i7-12800H). So long
        // waits count too.
        let full = r.cpu >= cpu_pct;
        let waits = r.cpu >= LATE_MIN_CPU && [r.late_ms, r.late_now.or(r.late_ms)].iter().all(|l| l.is_some_and(|l| l >= LATE_BAD_MS));
        if !self.is(Kind::Cpu) && !full && !waits && !self.t[0].hits.iter().any(|h| h.1) {
            (self.part_full, self.looks, self.back_peak, self.top) = (None, (0, 0), 0.0, 0.0);
        }
        if full {
            self.full_ms = Some(ms);
            self.looks.0 += 1;
        }
        // right after a full CPU the last late turns are still those of the full one
        let echo = !full && self.looks.0 >= 2 && self.full_ms.is_some_and(|t| ms.saturating_sub(t) <= ECHO_MS);
        self.part_now = waits && !full && !echo;
        self.waits_now = waits && !echo;
        if self.part_now {
            self.looks.1 += 1;
            self.part_full = Some(self.part_full.map_or(r.cpu, |c| c.max(r.cpu)));
        }
        if full || waits {
            self.top = self.top.max(r.cpu);
        }
        // Slowed programs wait no more, but still fill those cores: it is over once they, or the CPU, do clearly less.
        // A guess can be wrong, so after some minutes without a choke it is tried without the slowing.
        self.cpu_busy = self.part_full.map_or(r.cpu >= cpu_pct - 15.0, |c| r.cpu >= (c * 0.7).min(cpu_pct - 15.0));
        let held = self.part_full.is_some() && self.cpu_busy && self.back_busy() || self.crowded();
        let held = self.masked && held;
        let fine = !waits && r.cpu < cpu_pct - 15.0 && !held;
        self.t[0].note(ms, full || self.part_now || waits && self.crowded(), fine, 3_000, if held { TRY_MS } else { LAST_MS });
        if let Some(d) = &r.disk {
            let w = d.wait_ms();
            self.t[1].note(ms, w >= cfg.disk_wait_ms && d.queue >= cfg.disk_queue, w < cfg.disk_wait_ms / 2.0 || d.queue < cfg.disk_queue / 2.0, 1_000, LAST_MS);
        } else {
            self.t[1].unread(ms, LAST_MS);
        }
        if let (Some(free), Some(p)) = (r.free_pct(), r.pageins) {
            // a full PC that pages nothing is fine; so is paging (a program starting) with RAM to spare
            self.t[2].note(ms, free < cfg.free_ram_pct && p >= cfg.pageins_per_sec, free >= cfg.free_ram_pct * 1.25 || p < cfg.pageins_per_sec / 4.0, 2_000, LAST_MS);
        } else {
            self.t[2].unread(ms, LAST_MS);
        }
        self.last = r.clone();
        let worst = |on: bool, was: f64, v: f64| if on { was.max(v) } else { v };
        self.peak_late = worst(self.is(Kind::Cpu), self.peak_late, r.late_ms.unwrap_or(0.0));
        self.peak_queue = worst(self.is(Kind::Disk), self.peak_queue, r.disk.as_ref().map_or(0.0, |d| d.queue));
    }
    pub fn active(&self) -> Vec<Kind> {
        KINDS.iter().copied().filter(|k| self.t[*k as usize].since.is_some()).collect()
    }
    /// What presses at the last look itself. An overload is over only after it was quiet for a while, so `active` still names
    /// what was full a moment ago, and `words` the most that was read since it began. "waits": programs wait for the CPU;
    /// whether the CPU is full is told by the number that is shown, not here.
    pub fn pressing(&self) -> Vec<&'static str> {
        let now = |k: Kind| self.is(k) && self.t[k as usize].fine_since.is_none();
        [("waits", self.is(Kind::Cpu) && self.waits_now), ("disk", now(Kind::Disk)), ("memory", now(Kind::Memory))].into_iter().filter(|x| x.1).map(|x| x.0).collect()
    }
    /// What the background apps use together at this look, and whether any of them is slowed.
    fn background(&mut self, cpu: f64, queued: u32, slowed: bool) {
        (self.back, self.masked) = (cpu, slowed);
        self.queued = [self.queued[1], queued];
        if self.part_now {
            self.back_peak = self.back_peak.max(cpu);
        }
    }
    fn back_busy(&self) -> bool {
        self.back >= self.back_peak * 0.6
    }
    /// Background apps stand in line for a core, look after look: their cores are full, whatever the whole CPU reads.
    fn crowded(&self) -> bool {
        self.queued.iter().all(|q| *q >= QUEUED)
    }
    /// What choked it still runs as hard: a delay measured now tells whether slowing helped.
    pub fn loaded(&self) -> bool {
        KINDS.iter().filter(|k| self.is(**k)).any(|k| match k {
            Kind::Cpu => self.cpu_busy && (self.part_full.is_none() || self.back_busy()) || self.crowded(),
            k => self.t[*k as usize].fine_since.is_none(),
        })
    }
    pub fn since(&self) -> Option<u64> {
        self.t.iter().filter_map(|t| t.since).min()
    }
    pub fn is(&self, k: Kind) -> bool {
        self.t[k as usize].since.is_some()
    }
    /// The last reading already looked like a stuck disk: nothing waits for a synced write now.
    pub fn disk_slow(&self, cfg: &PressureCfg) -> bool {
        self.is(Kind::Disk) || self.last.disk.as_ref().is_some_and(|d| d.queue >= cfg.disk_queue && d.wait_ms() >= cfg.disk_wait_ms / 2.0)
    }
    /// "the disk is stuck (109 requests waiting)", in the owner's words: for the record of it, with the worst since it began.
    /// Never for what is full now (`pressing`).
    pub fn words(&self) -> String {
        let r = &self.last;
        let v: Vec<String> = self
            .active()
            .iter()
            .map(|k| match k {
                Kind::Cpu if self.looks.1 > self.looks.0 => format!("programs waited up to {:.0} ms for the CPU ({:.0}% of it in use)", self.peak_late, self.part_full.unwrap_or(self.top)),
                Kind::Cpu => format!("the CPU is full ({:.0}%)", self.top),
                Kind::Disk => format!("the disk is stuck ({:.0} requests waiting)", self.peak_queue),
                Kind::Memory => match r.free_mb {
                    Some(f) => format!("memory ran out ({} free, {} pages a second read back from disk)", crate::jobs::gb(f), r.pageins.unwrap_or(0.0).round()),
                    None => "memory ran out".into(),
                },
            })
            .collect();
        v.join(", ")
    }
}

// ---------- apps ----------

/// One process, with what it used per second since the last look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct P {
    pub pid: u32,
    pub ppid: u32,
    pub created: u64,
    pub session: u32,
    pub exe: String,
    pub cpu: f64,
    pub bytes: f64,
    pub ops: f64,
    pub faults: f64,
    pub mem_mb: f64,
    /// its threads that could run now and wait for a core
    pub ready: u32,
}
impl P {
    fn busy(&self) -> bool {
        self.cpu >= 0.1 || self.ops >= 1.0 || self.faults >= 1.0
    }
}

/// Programs that start everybody's apps: a tree ends below them.
const STARTERS: &[&str] = &[
    "explorer.exe", "services.exe", "svchost.exe", "wininit.exe", "winlogon.exe", "userinit.exe", "sihost.exe", "taskhostw.exe", "system", "smss.exe",
    "runtimebroker.exe", "taskeng.exe", "wmiprvse.exe", "dllhost.exe",
];
/// What you see, type with and hear with, and what records you: never slowed. Protected and anti-cheat processes are
/// refused by safety::check; whatever plays sound right now is told by the engine (live::playing_sound).
const HANDS_OFF: &[&str] = &[
    "explorer.exe", "sihost.exe", "ctfmon.exe", "textinputhost.exe", "searchhost.exe", "startmenuexperiencehost.exe", "shellexperiencehost.exe", "shellhost.exe",
    "lockapp.exe", "logonui.exe", "applicationframehost.exe", "taskmgr.exe", "systemsettings.exe", "taskhostw.exe", "tabtip.exe", "osk.exe", "magnify.exe", "narrator.exe",
    "chsime.exe", "unikeynt.exe", "evkey64.exe", "consent.exe", "fancurveapp.exe", "recbox.exe", "obs64.exe", "obs32.exe", "streamlabs obs.exe", "gamebar.exe", "gamebarftserver.exe",
    "bcastdvr.exe", "nvcontainer.exe", "amdrsserv.exe", "xsplit.core.exe", "bandicam.exe", "sharex.exe", "voicemeeter.exe", "voicemeeterpro.exe", "voicemeeter8x64.exe",
];
/// Programs that start games: a game takes over the priority of what starts it, and beside an anti-cheat it could never be
/// given back. They are left alone with everything they started.
const LAUNCHERS: &[&str] = &[
    "steam.exe", "epicgameslauncher.exe", "battle.net.exe", "agent.exe", "riotclientservices.exe", "riotclientux.exe", "leagueclient.exe", "galaxyclient.exe", "ubisoftconnect.exe",
    "upc.exe", "eadesktop.exe", "ealauncher.exe", "origin.exe", "xboxpcapp.exe", "gamingservices.exe", "rockstar games launcher.exe", "launcher.exe", "playnite.desktopapp.exe",
];
pub fn hands_off(exe: &str) -> bool {
    let e = exe.to_ascii_lowercase();
    HANDS_OFF.contains(&e.as_str()) || crate::safety::input_program(&e) || e.starts_with("paceline") || crate::safety::readonly_reason(&e, &[]).is_some()
}

/// It starts games (LAUNCHERS): what it starts takes over its priority.
pub fn starts_games(exe: &str) -> bool {
    LAUNCHERS.contains(&exe.to_ascii_lowercase().as_str())
}

/// Chat apps, by the start of their name: used within the last minutes counts as in use (CHAT_KEEP_MS).
const CHATS: &[&str] = &[
    "telegram", "ayugram", "discord", "whatsapp", "slack", "teams", "ms-teams", "msteams", "zalo", "signal", "viber", "line.exe", "messenger", "skype", "wechat", "weixin", "qq.exe",
    "kakaotalk", "element.exe", "threema", "wire.exe", "mattermost", "zulip", "rocket.chat",
];
fn chat_app(exe: &str) -> bool {
    CHATS.iter().any(|c| exe.starts_with(c))
}

/// Next to no CPU (%), no disk requests or pages read back (a second), no bytes: slowing it helps nobody.
fn idle(cpu: f64, requests: f64, bytes: f64) -> bool {
    cpu < 1.0 && requests < 5.0 && bytes < 65_536.0
}

/// An app: a program with everything it started; programs of one name are one app.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct App {
    pub name: String,
    pub pids: Vec<u32>,
    pub cpu: f64,
    pub bytes: f64,
    pub ops: f64,
    pub faults: f64,
    pub mem_mb: f64,
}
impl App {
    fn idle(&self) -> bool {
        idle(self.cpu, self.ops + self.faults, self.bytes)
    }
    fn who(&self) -> String {
        match self.pids.len() {
            1 => self.name.clone(),
            n => format!("{} ({n} processes)", self.name),
        }
    }
    /// What it did, in the unit of the pressure.
    fn what(&self, kinds: &[Kind]) -> String {
        let mut v = vec![];
        if kinds.is_empty() || kinds.contains(&Kind::Cpu) {
            v.push(format!("{:.0}% CPU", self.cpu));
        }
        if kinds.contains(&Kind::Disk) {
            v.push(format!("{:.1} MB/s disk", self.bytes / 1_048_576.0));
        }
        if kinds.is_empty() || kinds.contains(&Kind::Memory) {
            v.push(format!("{} RAM", if self.mem_mb < 1024.0 { format!("{:.0} MB", self.mem_mb) } else { crate::jobs::gb(self.mem_mb) }));
        }
        v.join(", ")
    }
    fn add(&mut self, p: &P) {
        self.pids.push(p.pid);
        self.cpu += p.cpu;
        self.bytes += p.bytes;
        self.ops += p.ops;
        self.faults += p.faults;
        self.mem_mb += p.mem_mb;
    }
}

/// Every process's app: the program at the top of its tree, below the shell that starts everything. A parent younger
/// than its child is a reused process id, no parent.
pub fn roots(procs: &[P]) -> HashMap<u32, String> {
    let by: HashMap<u32, &P> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut out: HashMap<u32, String> = HashMap::new();
    for p in procs {
        let mut top = p;
        for _ in 0..64 {
            match by.get(&top.ppid) {
                Some(up) if up.pid > 4 && up.pid != top.pid && up.created <= top.created && !STARTERS.contains(&up.exe.to_ascii_lowercase().as_str()) => top = up,
                _ => break,
            }
        }
        out.insert(p.pid, top.exe.to_ascii_lowercase());
    }
    out
}

pub fn families(procs: &[P], roots: &HashMap<u32, String>, skip: &dyn Fn(&P) -> bool) -> Vec<App> {
    let mut m: BTreeMap<&str, App> = BTreeMap::new();
    for p in procs.iter().filter(|p| !skip(p)) {
        let key = roots.get(&p.pid).map(String::as_str).unwrap_or("");
        let a = m.entry(key).or_default();
        if a.name.is_empty() || p.exe.eq_ignore_ascii_case(key) {
            a.name = p.exe.clone();
        }
        a.add(p);
    }
    m.into_values().collect()
}

/// The apps behind the pressure, biggest first: each with a tenth or more of it, then the next ones until the
/// chosen carry half of what the background does, so many small apps are not all let off. Never one that only holds
/// memory and does nothing: slowing it frees none.
fn causes(kind: Kind, cfg: &PressureCfg, apps: &[App], total_mb: f64) -> Vec<usize> {
    let sum = |f: &dyn Fn(&App) -> f64| apps.iter().map(f).sum::<f64>().max(1e-9);
    let (ops, bytes, faults) = (sum(&|a| a.ops), sum(&|a| a.bytes), sum(&|a| a.faults));
    // (weight of the app, big enough on its own, too small to matter)
    let w = |a: &App| -> (f64, bool, bool) {
        match kind {
            Kind::Cpu => (a.cpu, a.cpu >= cfg.group_cpu_pct, a.cpu < 1.0),
            Kind::Disk => {
                // pages read back count as disk reads: they are in no process's own read counter
                let s = ((a.ops + a.faults) / (ops + faults)).max(a.bytes / bytes);
                (s, s >= 0.1, a.ops + a.faults < 2.0 && a.bytes < 65_536.0)
            }
            Kind::Memory => {
                let s = (a.faults / faults).max(if total_mb > 0.0 { a.mem_mb / total_mb } else { 0.0 });
                (s, s >= 0.1 || a.mem_mb >= total_mb * 0.05 && total_mb > 0.0, a.faults < 2.0 && a.mem_mb < 200.0)
            }
        }
    };
    let mut v: Vec<(usize, f64, bool)> = apps.iter().enumerate().filter(|(_, a)| !a.idle()).map(|(i, a)| (i, w(a))).filter(|(_, x)| !x.2).map(|(i, x)| (i, x.0, x.1)).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    let all: f64 = v.iter().map(|x| x.1).sum();
    let mut have = 0.0;
    v.into_iter()
        .filter(|(_, w, big)| {
            let take = *big || have < all / 2.0;
            if take {
                have += w;
            }
            take
        })
        .map(|x| x.0)
        .collect()
}

// ---------- the app in front ----------

/// An app that just left the front is not slowed for this long: Alt+Tab and the taskbar are no reason to calm it.
const FRONT_KEEP_MS: u64 = 30_000;
/// A chat app is in use for longer: you write, look elsewhere, and write again.
const CHAT_KEEP_MS: u64 = 600_000;

/// The app in front with its family, and the one before it for a while.
#[derive(Clone, Debug, Default)]
pub struct Front {
    /// (app root, exe) -> last seen in front
    seen: HashMap<(String, String), u64>,
    pub exe: String,
}
impl Front {
    fn note(&mut self, pid: u32, procs: &[P], roots: &HashMap<u32, String>, ms: u64) {
        self.seen.retain(|(r, e), t| ms.saturating_sub(*t) <= if r == e && chat_app(e) { CHAT_KEEP_MS } else { FRONT_KEEP_MS });
        // the desktop and the taskbar are no app: what was in front before stays covered
        if let Some(p) = procs.iter().find(|p| p.pid == pid).filter(|p| !STARTERS.contains(&p.exe.to_ascii_lowercase().as_str())) {
            self.exe = p.exe.clone();
            let exe = p.exe.to_ascii_lowercase();
            // the chat app itself, not a terminal that started it
            if chat_app(&exe) {
                self.seen.insert((exe.clone(), exe.clone()), ms);
            }
            self.seen.insert((roots.get(&pid).cloned().unwrap_or_default(), exe), ms);
        }
    }
    /// Part of a chat app that is in use.
    fn chat(&self, p: &P, roots: &HashMap<u32, String>) -> bool {
        let (root, exe) = (roots.get(&p.pid).map(String::as_str).unwrap_or(""), p.exe.to_ascii_lowercase());
        self.seen.keys().any(|(r, e)| r == e && chat_app(e) && (r == root || *e == exe))
    }
    /// In its tree, or another process of the same program.
    pub fn covers(&self, p: &P, roots: &HashMap<u32, String>) -> bool {
        let (root, exe) = (roots.get(&p.pid).map(String::as_str).unwrap_or(""), p.exe.to_ascii_lowercase());
        self.seen.keys().any(|(r, e)| r == root || *e == exe)
    }
}

// ---------- the decision ----------

/// What a change and its undo need.
pub struct Hands<'a> {
    pub now: u64,
    pub procs: &'a [P],
    pub target: &'a dyn Fn(u32) -> Target,
    /// (priority class, I/O priority, memory priority) now
    pub prio: &'a dyn Fn(u32) -> Option<(u32, u32, u32)>,
    pub readonly: &'a [String],
    /// CPU sets that leave some whole cores to the app in front; None = no steering on this PC.
    pub steer: Option<&'a [u32]>,
}

/// What one look at the PC gives the decision.
pub struct Ctx<'a> {
    pub h: Hands<'a>,
    pub ms: u64,
    pub cfg: &'a PressureCfg,
    /// Background calming is on (restraint.enabled).
    pub calm_on: bool,
    pub front: u32,
    /// The game that runs, by pid (collectors::GameJudge, or a known game in front that does not draw yet).
    pub games: &'a [u32],
    /// Processes that play sound now: their whole app is left alone.
    pub sound: &'a HashSet<u32>,
    /// Left alone for another reason: an owner's rule, the Never touch list, recording, a job that runs at the
    /// lowest priority already.
    pub skip: &'a dyn Fn(&P) -> bool,
    /// Our own jobs that may be paused now: named in hold.job_roots, the hold on, held by nobody else.
    pub jobs: &'a HashSet<u32>,
    /// governor2 holds our jobs or lets them go: hands off.
    pub gov2: bool,
    /// Late wake-ups of a normal thread over the last 10 s, ms (feel::Feel).
    pub late_ms: Option<f64>,
    /// Every such wake-up since the last look, ms.
    pub turns: &'a [f64],
}

/// One time the PC choked, as stored (kind "chokes") and shown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Episode {
    pub ts: u64,
    pub end: u64,
    /// "cpu", "disk", "memory"
    pub kinds: Vec<String>,
    pub words: String,
    /// The apps calmed, as "msedge.exe (23 processes): 12% CPU"
    pub calmed: Vec<String>,
    pub paused: u32,
    /// It chose only apps that another record (a game, a choke) had slowed already: no act of its own, and no delay of it
    /// can tell whether slowing helped.
    pub already: bool,
    #[serde(skip)]
    fresh: bool,
    /// Why nothing was done, when nothing was.
    pub nothing: String,
    /// Delay of a normal thread, ms: from just before it choked until Paceline acted, and from 4 s after that, but only
    /// while the PC is still as full (a load that ended by itself is no help of ours).
    pub late_before: Option<f64>,
    pub late_after: Option<f64>,
    pub front: String,
    /// Programs (processes) that ran slowed at any time of it.
    pub slowed: u32,
    /// The engine ended before it was over: it ended with it, or crashed (then `end` is the last time it was seen).
    pub cut: bool,
    /// Taken up again after a restart of the engine, and when the engine before was last seen in it.
    #[serde(skip)]
    resumed: bool,
    #[serde(skip)]
    end_before: u64,
}
/// While it runs, an overload is written down this often, seconds: a crash loses no more of it.
const KEEP_SECS: u64 = 60;
/// An engine that starts within this many seconds of the last one's end goes on with the overload that one was in: it is
/// one overload, not two (the last mark is up to KEEP_SECS old, and the launcher waits before it starts an engine again).
const RESUME_SECS: u64 = 180;
/// ... and only when it chokes again within this many seconds of its own start: later it is a new one.
const RESUME_START_SECS: u64 = 60;

/// Episode::kinds of the times a game ran and background apps were slowed for it: nothing choked.
const GAME: &str = "game";
/// The program in a line of `Episode::calmed` ("<name> (<n> processes): <what it did>" or "<name>: <what it did>"), or in
/// `App::who` alone. A name can hold spaces, brackets and dots; a colon never (Windows allows none in a file name).
pub fn app_name(line: &str) -> &str {
    let who = line.split_once(": ").map_or(line, |x| x.0);
    let n = who.strip_suffix(" processes)").and_then(|x| x.rsplit_once(" (")).filter(|x| !x.1.is_empty() && x.1.bytes().all(|b| b.is_ascii_digit()));
    n.map_or(who, |x| x.0)
}
impl Episode {
    pub fn game(&self) -> bool {
        self.kinds.iter().any(|k| k == GAME)
    }
    /// The kind it is stored as: 0.4.1 and older would count a game among the chokes.
    pub fn store(&self) -> &'static str {
        if self.game() { "covers" } else { "chokes" }
    }
    /// Its line in the store. One that still runs has no end there, only when it was last seen: a version up to 0.4.13
    /// leaves such a line out, and `read` takes the last line of each.
    pub fn line(&self, runs: bool) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if runs {
            (v["end"], v["seen"]) = (serde_json::Value::Null, self.end.into());
        }
        v
    }
    /// The stored ones, each once, however many lines were written while it ran.
    pub fn read<S: AsRef<str>>(lines: impl IntoIterator<Item = S>) -> Vec<Episode> {
        let mut out: Vec<Episode> = Vec::new();
        let mut at: HashMap<(u64, bool), usize> = HashMap::new();
        for l in lines {
            let Ok(mut v) = serde_json::from_str::<serde_json::Value>(l.as_ref()) else { continue };
            if v["end"].is_null() && v["seen"].is_u64() {
                (v["end"], v["cut"]) = (v["seen"].take(), true.into());
            }
            let Ok(e) = serde_json::from_value::<Episode>(v) else { continue };
            match at.get(&e.key()) {
                Some(i) => out[*i] = e,
                None => {
                    at.insert(e.key(), out.len());
                    out.push(e);
                }
            }
        }
        out
    }
    /// What makes it the same one: when it began, and whether it is a game's.
    pub fn key(&self) -> (u64, bool) {
        (self.ts, self.game())
    }
    fn names(&self) -> impl Iterator<Item = &str> {
        self.calmed.iter().map(|x| app_name(x))
    }
    /// An app keeps its first line; its numbers fall once it is slowed.
    fn slowed(&mut self, lines: &[String], fresh: bool) {
        for d in lines {
            if !self.names().any(|n| n == app_name(d)) {
                self.calmed.push(d.clone());
            }
        }
        self.fresh |= fresh;
        self.already = !self.calmed.is_empty() && !self.fresh;
    }
}

#[derive(Default)]
pub struct Choke {
    pub det: Detector,
    pub front: Front,
    /// (app root, exe) -> when that program last did something worth slowing it for
    used: HashMap<(String, String), u64>,
    /// asked once: does input go through it (Target::input)
    typed: HashMap<(u32, u64), bool>,
    /// processes of a chat app in use, at the last look: the other parts that slow leave them alone too
    pub chat: HashSet<u32>,
    recent: HashMap<String, (f64, f64, f64, f64)>,
    recent_ms: u64,
    acted_ms: Option<u64>,
    paused_ms: Option<u64>,
    pause_done: Option<u64>,
    game_last: Option<u64>,
    /// refused: asked once more after a minute (the anti-cheat wait of a new program), then not again. (when, times)
    refused: HashMap<(u32, u64), (u64, u8)>,
    pub release: crate::governor::Release,
    pub now_ep: Option<Episode>,
    /// the last turns before it choked; those until we acted; those after
    lead: VecDeque<f64>,
    before: Vec<f64>,
    after: Vec<f64>,
    /// the last look: Detector::loaded
    loaded: bool,
    /// a busy app was too new to be slowed (safety::AC_GRACE_SECS)
    too_new: bool,
    /// episodes that ended since the last look, for the store
    pub ended: Vec<Episode>,
    /// the background apps calmed for a game now, and the record of it (Episode::game)
    pub for_game: Vec<String>,
    game_ep: Option<Episode>,
    /// since when something runs slowed by us, kept a while after the undo; and what started since and is not slowed
    since: Option<u64>,
    let_go_ms: Option<u64>,
    own_pace: HashSet<(u32, u64)>,
    /// started slowed, and Windows refused to change them: when last (seconds), and what to
    /// put back on them; tried again every CHILD_AGAIN_SECS
    late: HashMap<(u32, u64), (u64, String)>,
    /// started slowed, and may not be opened yet: new beside an installed anti-cheat (safety::AC_GRACE_SECS)
    waiting: usize,
    /// slowed by an engine that crashed, with no row of their own (left_slowed); and when Windows last refused one
    pub orphans: Vec<(u32, u64)>,
    orphan_at: Option<u64>,
    /// what the last engine was in when it ended, a moment ago (`resume`)
    cut: Vec<Episode>,
    cut_until: u64,
    /// when each that runs was last written down, by Episode::game
    noted: [Option<(u64, u64, usize)>; 2],
    /// slowed at this look: (pid, creation time); and those counted for the overload, while they run
    made: Vec<(u32, u64)>,
    counted: HashSet<(u32, u64)>,
    /// programs that run slowed now, and how many names they have
    pub held: (usize, usize),
}
/// After an undo, programs that started in that very moment are looked for this long.
const LATE_CHILD_MS: u64 = 10_000;
const CHILD_AGAIN_SECS: u64 = 60;

/// Step 2 lets the jobs go after this long: a pause that does not help is not kept.
const PAUSE_MAX_MS: u64 = 60_000;
const PAUSE_AGAIN_MS: u64 = 300_000;
/// A normal thread that waits this long for its turn: the PC feels stuck.
pub const LATE_BAD_MS: f64 = 50.0;
/// Long waits on a CPU that does less than this have another cause (a driver, a stuck disk).
pub const LATE_MIN_CPU: f64 = 25.0;
/// A game that left for less than this (a loading screen, a relaunch) keeps its cover.
const GAME_KEEP_MS: u64 = 20_000;
/// Turns kept from before it choked (about 3 s: the detector needs that long), and at most of one choke.
const LEAD_TURNS: usize = 30;
const MAX_TURNS: usize = 3_000;
/// At most this many processes are changed in one look, so that look stays short.
const MAX_PER_TICK: usize = 150;

fn rows<'a, A: Actuator>(enf: &'a Enforcer<A>, feature: &'a str) -> impl Iterator<Item = &'a Entry> {
    enf.open().iter().filter(move |e| e.feature == feature)
}

/// The mark a calming leaves on what a calmed program starts: nothing else is known to set this memory priority.
fn inherited(p: (u32, u32, u32)) -> bool {
    matches!(p.0, 0x4000 | 0x40) && p.2 == CALM_MEMORY
}
/// The marks 0.4.0 left. Task Scheduler starts its programs with the same values, so they count only below a calmed one.
fn inherited_0_4_0(p: (u32, u32, u32)) -> bool {
    p == (0x40, 0, crate::jobs::LOW_MEMORY) || p == (0x4000, 1, crate::jobs::LOW_MEMORY)
}

/// What a program started by one with these values has by itself: Windows hands on a low priority, never a high one.
fn own_start(before: &str) -> String {
    // (a change of the priority alone notes no disk priority: "0x20")
    let class = |b: &str| u32::from_str_radix(b.trim_start_matches("0x"), 16).ok();
    let Some((c, io)) = crate::actuate::decode_restraint_before(before).or_else(|| Some((class(before)?, 2))) else { return before.to_string() };
    crate::actuate::encode_restraint_before(if matches!(c, 0x40 | 0x4000) { c } else { 0x20 }, io)
}

/// It may be opened for a change now (a new program beside an anti-cheat waits its minute, and leaves no row for that).
pub fn may(t: &Target) -> bool {
    t.refused.is_none() && t.writable && !t.service
}
/// What the give-back of a slowed program writes too: a change of it goes on top of the program's row, never before it.
pub fn waits_for_its_row(a: &Action) -> bool {
    matches!(a, Action::Priority(_) | Action::IoPriority(_) | Action::Restrain(_))
}
/// Low CPU priority, memory priority a step lower, and off the kept cores; never the disk priority: each process with the
/// undo value that is known better than what is read on it. Returns the ones it was done to; the others were refused.
fn calm<A: Actuator>(enf: &mut Enforcer<A>, h: &Hands, pids: Vec<(u32, Option<String>)>, reason: &str) -> HashSet<u32> {
    let mut v = Vec::new();
    for (pid, undo_to) in pids {
        // the single-process calming of the same program goes first: one change per setting
        if enf.open().iter().any(|e| e.pid == pid && e.feature == "restraint") {
            enf.undo_where(h.now, "calmed together with its app instead", |e| e.pid == pid && e.feature == "restraint");
        }
        // with an undo value it runs slowed already and is only put on record to be put back: in front that is right too
        v.extend(Some((h.target)(pid)).filter(may).map(|t| (Target { foreground_tree: t.foreground_tree && undo_to.is_none(), ..t }, undo_to)));
    }
    enf.act_many(CALM, &v, &Action::Restrain(Restraint::Calm), reason, h.steer.map(|s| (s, "off the cores kept for the app in front")), h.readonly, h.now)
}

/// The refused undos of a program's settings; one of a pause says nothing about its pace.
fn slowing<A: Actuator>(enf: &Enforcer<A>) -> impl Iterator<Item = &Entry> {
    enf.refused().iter().filter(|e| e.action != Action::Suspend)
}
/// Since when the oldest of the programs runs slowed that could not be given back yet: a refused undo, or a row of the engine
/// before this one that waits for the anti-cheat. What they start runs slowed too, as long as they do.
fn kept_slowed<A: Actuator>(enf: &Enforcer<A>) -> Option<u64> {
    rows(enf, CALM).filter(|e| enf.reopened().contains(&e.id)).chain(enf.refused().iter().filter(|e| e.feature == CALM)).map(|e| e.ts).min()
}

impl Choke {
    /// Something chokes the PC, or a game is covered: the engine looks every second.
    pub fn busy(&self) -> bool {
        self.now_ep.is_some() || !self.det.active().is_empty()
    }

    pub fn tick<A: Actuator>(&mut self, enf: &mut Enforcer<A>, c: &Ctx) {
        let h = &c.h;
        let roots = roots(h.procs);
        let choked = self.now_ep.is_some();
        self.front.note(c.front, h.procs, &roots, c.ms);
        let by: HashMap<u32, &P> = h.procs.iter().map(|p| (p.pid, p)).collect();
        enf.give_back_refused(h.now, false, h.prio);
        // (before the ones without a row are put back: what they started is looked for a while longer)
        self.look_from(enf);
        self.put_back_orphans(enf, h, &by);
        self.own_pace.retain(|(p, t)| by.get(p).is_some_and(|x| x.created == *t));
        self.late.retain(|(p, t), _| by.get(p).is_some_and(|x| x.created == *t));
        self.refused.retain(|(p, t), _| by.get(p).is_some_and(|x| x.created == *t));
        self.typed.retain(|(p, t), _| by.get(p).is_some_and(|x| x.created == *t));
        self.note_use(h.procs, &roots, c.ms);
        self.chat = h.procs.iter().filter(|p| self.front.chat(p, &roots)).map(|p| p.pid).collect();
        let launch = h.procs.iter().filter(|p| LAUNCHERS.contains(&p.exe.to_ascii_lowercase().as_str())).map(|p| &p.pid);
        let kept_root: HashSet<&str> = c.games.iter().chain(c.sound).chain(launch).filter_map(|g| roots.get(g)).map(String::as_str).collect();
        // never: the app in front and its family, a game and its family, what the owner or safety keeps out
        let (front, typed) = (&self.front, &self.typed);
        let keep = |p: &P| p.pid <= 4 || p.session == 0 || hands_off(&p.exe) || typed.get(&(p.pid, p.created)) == Some(&true) || front.covers(p, &roots) || c.games.contains(&p.pid) || kept_root.contains(roots.get(&p.pid).map(String::as_str).unwrap_or("")) || (c.skip)(p);
        let on = c.cfg.enabled && c.calm_on;
        let kinds = if c.cfg.enabled { self.det.active() } else { vec![] };
        if !c.games.is_empty() {
            self.game_last = Some(c.ms);
        } else if self.game_last.is_some_and(|t| c.ms.saturating_sub(t) > GAME_KEEP_MS) {
            self.game_last = None;
        }
        let game = on && c.cfg.games && self.game_last.is_some();

        // came to the front, or is kept out by now (a game, a rule, playing sound): put back at once
        let back: HashSet<u32> = rows(enf, CALM).map(|e| e.pid).filter(|p| by.get(p).is_some_and(|p| keep(p))).collect();
        if !back.is_empty() {
            enf.undo_where(h.now, "in front now, or not to be slowed any more", |e| e.feature == CALM && back.contains(&e.pid));
        }
        // does nothing any more: put back while the rest stays slowed
        let quiet: HashMap<u32, u64> = rows(enf, CALM)
            .filter(|e| h.now.saturating_sub(e.ts) >= IDLE_MS / 1000)
            .filter_map(|e| by.get(&e.pid).filter(|p| p.created == e.created && !self.used_within(p, &roots, c.ms, IDLE_MS)))
            .map(|p| (p.pid, p.created))
            .collect();
        if !quiet.is_empty() {
            enf.undo_where(h.now, "it does next to nothing: slowing it helps nobody", |e| e.feature == CALM && quiet.contains_key(&e.pid));
            self.own_pace.extend(quiet);
        }

        let mut apps = families(h.procs, &roots, &|p| keep(p));
        let waiting = apps.iter().flat_map(|a| &a.pids).filter_map(|p| by.get(p)).map(|p| p.ready).sum();
        self.det.background(apps.iter().map(|a| a.cpu).sum(), waiting, rows(enf, CALM).next().is_some());
        self.smooth(&mut apps, &roots, c.ms);
        if !(kinds.is_empty() && !game) && on {
            // before anything else: a busy new program of a slowed app would be taken for one more culprit, and the slowed
            // values it was started with for its own
            self.children(enf, h, &by);
            let mut chosen: BTreeMap<usize, ()> = BTreeMap::new();
            for k in &kinds {
                chosen.extend(causes(*k, c.cfg, &apps, self.det.last.total_mb).into_iter().map(|i| (i, ())));
            }
            if game {
                // before it chokes: every background app that uses something worth having
                chosen.extend(apps.iter().enumerate().filter(|(_, a)| !a.idle() && (a.cpu >= 1.0 || a.bytes >= 1_048_576.0 || a.mem_mb >= 300.0)).map(|(i, _)| (i, ())));
            }
            let words = self.det.words();
            let names: Vec<&str> = c.games.iter().filter_map(|g| by.get(g)).map(|p| p.exe.as_str()).collect();
            let why = if !kinds.is_empty() { words.clone() } else { format!("{} runs and goes first", names.first().copied().unwrap_or("your game")) };
            let mut done: Vec<String> = Vec::new();
            let mut n = 0;
            // an app that was not slowed before this look, by its processes and by its name: that is an act
            let known: HashSet<String> = self.now_ep.iter().chain(&self.game_ep).flat_map(|e| e.names()).map(String::from).collect();
            let mut fresh = false;
            let mut have: HashSet<(u32, u64)> = rows(enf, CALM).map(|e| (e.pid, e.created)).collect();
            for (i, _) in chosen {
                let a = &apps[i];
                let mut any = false;
                let had = known.contains(app_name(&a.who())) || a.pids.iter().filter_map(|p| by.get(p)).any(|p| have.contains(&(p.pid, p.created)));
                let mut take: Vec<&&P> = Vec::new();
                for p in a.pids.iter().filter_map(|p| by.get(p)) {
                    let key = (p.pid, p.created);
                    if have.contains(&key) {
                        any = true;
                        continue;
                    }
                    // it runs slowed by us already and only waits for its row or its way back: what it runs at is not its own
                    if self.ours(&key, h) {
                        continue;
                    }
                    // a sleeping helper process costs nothing: it is taken when it wakes up. So does another program of the
                    // same tree that does nothing (a chat app started from a busy terminal)
                    if self.refuses(&key, c.ms) || n >= MAX_PER_TICK || !(p.busy() || p.mem_mb >= 100.0) || !self.used_within(p, &roots, c.ms, WINDOW_MS) {
                        continue;
                    }
                    if *self.typed.entry(key).or_insert_with(|| (h.target)(p.pid).input) {
                        continue;
                    }
                    n += 1;
                    take.push(p);
                }
                let done_to = if take.is_empty() { HashSet::new() } else { calm(enf, h, take.iter().map(|p| (p.pid, None)).collect(), &format!("{why}: {}, {}", a.who(), a.what(&kinds))) };
                for p in take {
                    let key = (p.pid, p.created);
                    if done_to.contains(&p.pid) {
                        self.since.get_or_insert(h.now);
                        self.let_go_ms = None;
                        have.insert(key);
                        self.made.push(key);
                        any = true;
                        fresh |= !had;
                    } else {
                        let r = self.refused.entry(key).or_insert((0, 0));
                        *r = (c.ms, r.1 + 1);
                        self.too_new |= (h.target)(p.pid).refused.is_some_and(|w| w.contains(crate::safety::JUST_STARTED));
                    }
                }
                if any {
                    done.push(format!("{}: {}", a.who(), a.what(&kinds)));
                }
            }
            if kinds.is_empty() {
                if !done.is_empty() {
                    let e = self.game_ep.get_or_insert_with(|| resume(&mut self.cut, true, h.now, self.cut_until).unwrap_or(Episode { ts: h.now, kinds: vec![GAME.into()], words: why, ..Default::default() }));
                    e.end = h.now;
                    e.slowed(&done, fresh);
                }
                self.for_game = done;
            } else {
                self.episode(c, &kinds, words, done, fresh, &apps);
            }
        }
        if kinds.is_empty() {
            self.end_episode(h.now);
        } else if !on {
            self.episode(c, &kinds, self.det.words(), vec![], false, &apps);
        }
        if !game {
            self.for_game.clear();
            self.end_game(h.now);
        }
        if (kinds.is_empty() && !game || !on) && (rows(enf, CALM).next().is_some() || self.since.is_some() && self.let_go_ms.is_none()) {
            let why = if !c.cfg.enabled || !c.calm_on { "background calming switched off" } else { "the PC has room again" };
            self.let_go(enf, h, why);
            self.let_go_ms = Some(c.ms);
        } else if let Some(t) = self.let_go_ms {
            // started in the moment of the undo, by a program that was still slowed
            if self.children(enf, h, &by) > 0 {
                enf.undo_where(h.now, "the PC has room again", |e| e.feature == CALM);
            }
            if enf.waits(h.now) || kept_slowed(enf).is_some() || !self.orphans.is_empty() || !self.late.is_empty() {
                // some still run slowed: what they start is looked for until the last one is given back, and a while after
                self.let_go_ms = Some(c.ms);
            } else if c.ms.saturating_sub(t) > LATE_CHILD_MS && self.waiting == 0 {
                (self.let_go_ms, self.since) = (None, None);
                self.own_pace.clear();
            }
        }
        self.pauses(enf, c, &kinds, &by);
        self.feel(c, choked);
        self.count(enf, h.now, &by);
    }
    /// How many programs run slowed now, and how many did since the overload began: each once, however often it was let go
    /// and slowed again.
    fn count<A: Actuator>(&mut self, enf: &Enforcer<A>, now: u64, by: &HashMap<u32, &P>) {
        // (the row of a program that ended is closed up to a minute later)
        let held: HashMap<(u32, u64), &str> = rows(enf, CALM).filter(|e| by.get(&e.pid).is_some_and(|p| p.created == e.created)).map(|e| ((e.pid, e.created), e.exe.as_str())).collect();
        self.held = (held.len(), held.values().collect::<HashSet<_>>().len());
        let mut made = std::mem::take(&mut self.made);
        let Some(e) = &mut self.now_ep else { return self.counted.clear() };
        if e.ts == now || e.resumed && self.counted.is_empty() {
            // what ran slowed already when it began (a game) is part of it
            made.extend(held.keys());
        }
        // an engine before this one counted what ran until it was last seen
        let from = if e.resumed { e.end_before } else { 0 };
        let new = made.into_iter().filter(|k| self.counted.insert(*k) && (from == 0 || crate::safety::filetime_secs(k.1) > from)).count();
        e.slowed += new as u32;
        self.counted.retain(|(p, c)| by.get(p).is_some_and(|x| x.created == *c));
    }
    /// What the last engine was in when it ended: this one goes on with it when the PC chokes again at once.
    pub fn go_on(&mut self, stored: &[Episode], now: u64) {
        self.cut_until = now + RESUME_START_SECS;
        self.cut = stored.iter().filter(|e| e.cut && now.abs_diff(e.end) <= RESUME_SECS).cloned().collect();
    }
    /// The lines to store now: (kind, line). One that runs is written when it begins, when one more thing is full, and once
    /// a minute, so that it is on record while it lasts and after a crash.
    pub fn notes(&mut self, now: u64) -> Vec<(&'static str, serde_json::Value)> {
        let mut v: Vec<_> = self.ended.iter().map(|e| (e.store(), e.line(false))).collect();
        for (i, e) in [&self.now_ep, &self.game_ep].into_iter().enumerate() {
            let was = &mut self.noted[i];
            let Some(e) = e else {
                *was = None;
                continue;
            };
            if was.is_none_or(|(ts, at, kinds)| ts != e.ts || kinds != e.kinds.len() || now.abs_diff(at) >= KEEP_SECS) {
                *was = Some((e.ts, now, e.kinds.len()));
                v.push((e.store(), e.line(true)));
            }
        }
        v
    }

    /// Sorts the turns measured since the last look; all of them lie before what this look did. `choked`: before this look.
    fn feel(&mut self, c: &Ctx, choked: bool) {
        // the load has to be there at both ends of the time these turns were measured in
        let was_loaded = std::mem::replace(&mut self.loaded, self.det.loaded());
        if !choked {
            self.lead.extend(c.turns);
            let n = self.lead.len();
            self.lead.drain(..n.saturating_sub(LEAD_TURNS));
        }
        let Some(e) = &mut self.now_ep else { return };
        if !choked {
            self.before = self.lead.drain(..).collect();
        } else if self.acted_ms.is_none_or(|t| t == c.ms) {
            self.before.extend(c.turns);
            let n = self.before.len();
            self.before.drain(..n.saturating_sub(MAX_TURNS));
        } else if self.acted_ms.is_some_and(|t| c.ms >= t + 4_000) && was_loaded && self.det.loaded() {
            self.after.extend(c.turns);
            let n = self.after.len();
            self.after.drain(..n.saturating_sub(MAX_TURNS));
        }
        if self.before.len() >= 10 && !(e.resumed && e.late_before.is_some()) {
            e.late_before = crate::feel::late_of(&mut self.before.clone());
        }
    }

    /// Which programs do something at this look: all processes of one name in one tree together.
    fn note_use(&mut self, procs: &[P], roots: &HashMap<u32, String>, ms: u64) {
        let mut now: HashMap<(&str, &str), (f64, f64, f64)> = HashMap::new();
        for p in procs {
            let u = now.entry((roots.get(&p.pid).map(String::as_str).unwrap_or(""), &p.exe)).or_default();
            *u = (u.0 + p.cpu, u.1 + p.ops + p.faults, u.2 + p.bytes);
        }
        self.used.retain(|_, t| ms.saturating_sub(*t) < IDLE_MS);
        self.used.extend(now.into_iter().filter(|(_, u)| !idle(u.0, u.1, u.2)).map(|((r, e), _)| ((r.to_string(), e.to_ascii_lowercase()), ms)));
    }
    fn used_within(&self, p: &P, roots: &HashMap<u32, String>, ms: u64, span: u64) -> bool {
        let key = (roots.get(&p.pid).cloned().unwrap_or_default(), p.exe.to_ascii_lowercase());
        self.used.get(&key).is_some_and(|t| ms.saturating_sub(*t) <= span)
    }

    fn refuses(&self, k: &(u32, u64), ms: u64) -> bool {
        self.refused.get(k).is_some_and(|(t, n)| *n > 1 || ms.saturating_sub(*t) < 60_000)
    }

    /// A stuck disk finishes nothing, so what an app did a few seconds ago still counts, less each second.
    fn smooth(&mut self, apps: &mut [App], roots: &HashMap<u32, String>, ms: u64) {
        let keep = 0.8f64.powf(ms.saturating_sub(self.recent_ms) as f64 / 1000.0);
        self.recent_ms = ms;
        let mut next = HashMap::new();
        for a in apps.iter_mut() {
            let key = a.pids.first().and_then(|p| roots.get(p)).cloned().unwrap_or_default();
            if let Some(o) = self.recent.get(&key) {
                a.cpu = a.cpu.max(o.0 * keep);
                a.ops = a.ops.max(o.1 * keep);
                a.bytes = a.bytes.max(o.2 * keep);
                a.faults = a.faults.max(o.3 * keep);
            }
            next.insert(key, (a.cpu, a.ops, a.bytes, a.faults));
        }
        self.recent = next;
    }

    /// Slowed by us with no row that knows its own values: left by the engine before, refused a moment ago, or just started
    /// by a slowed program. `children` and `put_back_orphans` see to it.
    fn ours(&self, key: &(u32, u64), h: &Hands) -> bool {
        self.unsettled(key, h.prio)
    }

    /// `ours` for every other part that changes a priority: what it runs at now is not its own, so it may not be stored as
    /// that. The part waits until the program has its row here (or may not be changed at all) and acts then, on top of it.
    pub fn unsettled(&self, key: &(u32, u64), prio: &dyn Fn(u32) -> Option<(u32, u32, u32)>) -> bool {
        self.orphans.contains(key) || self.late.contains_key(key) || self.since.is_some_and(|first| crate::safety::filetime_secs(key.1) + 1 >= first) && !self.own_pace.contains(key) && prio(key.0).is_some_and(inherited)
    }

    /// What a calmed program starts runs slowed from its first moment: it gets its own row, so it is put back too.
    /// Its undo value is what its parent had before, else normal.
    fn children<A: Actuator>(&mut self, enf: &mut Enforcer<A>, h: &Hands, by: &HashMap<u32, &P>) -> usize {
        let Some(first) = self.since else { return 0 };
        if enf.waits(h.now) {
            return 0;
        }
        let have: HashSet<(u32, u64)> = rows(enf, CALM).chain(slowing(enf)).map(|e| (e.pid, e.created)).collect();
        // The oldest change that is still in place knows the program's own values, whichever part made it: a newer one found
        // what the older ones had set.
        let mut before: HashMap<u32, Vec<(u64, u64, String)>> = HashMap::new();
        for e in enf.open().iter().chain(enf.refused()).filter(|e| matches!(e.action, Action::Restrain(_) | Action::Priority(_))) {
            before.entry(e.pid).or_default().push((e.created, e.id, e.before.clone()));
        }
        let of_parent = |p: &P| before.get(&p.ppid)?.iter().filter(|b| b.0 <= p.created).min_by_key(|b| (std::cmp::Reverse(b.0), b.1)).map(|b| own_start(&b.2));
        let mut young: Vec<&&P> = by
            .values()
            .filter(|p| p.pid > 4 && p.session != 0 && crate::safety::filetime_secs(p.created) + 1 >= first)
            .filter(|p| !have.contains(&(p.pid, p.created)) && !self.own_pace.contains(&(p.pid, p.created)))
            .filter(|p| self.late.get(&(p.pid, p.created)).is_none_or(|l| h.now.abs_diff(l.0) >= CHILD_AGAIN_SECS))
            .collect();
        young.sort_by_key(|p| p.created);
        let mut take: Vec<(u32, Option<String>)> = Vec::new();
        self.waiting = 0;
        for p in young {
            // it takes its parent's priority when it starts, never later: one look is enough
            if !(h.prio)(p.pid).is_some_and(inherited) || rows(enf, crate::jobs::LOW).any(|e| e.pid == p.pid) {
                self.own_pace.insert((p.pid, p.created));
                self.late.remove(&(p.pid, p.created));
                continue;
            }
            if !may(&(h.target)(p.pid)) {
                self.waiting += 1;
                continue;
            }
            // (typing goes through it: the next look puts it back)
            self.typed.entry((p.pid, p.created)).or_insert_with(|| (h.target)(p.pid).input);
            // (its parent may be given back by now: what was known at the first try counts)
            let known = self.late.get(&(p.pid, p.created)).map(|l| l.1.clone());
            let to = known.or_else(|| of_parent(p)).unwrap_or_else(|| crate::actuate::encode_restraint_before(0x20, 2));
            take.push((p.pid, Some(to)));
        }
        if take.is_empty() {
            return 0;
        }
        let asked = take.clone();
        let done = calm(enf, h, take, "started by an app that runs slowed now");
        for (key, to) in asked.into_iter().filter_map(|(p, to)| Some(((p, by.get(&p)?.created), to?))) {
            if done.contains(&key.0) {
                // its row gives it back, once: what it runs at after that is its own
                self.own_pace.insert(key);
                self.late.remove(&key);
            } else {
                self.late.insert(key, (h.now, to));
            }
        }
        self.made.extend(done.iter().filter_map(|p| by.get(p)).map(|p| (p.pid, p.created)));
        done.len()
    }

    /// What an engine before this one left slowed: open rows and refused ones (in `enf`), and programs without a row. What
    /// they start is looked for from the first moment on, also while nothing may be opened yet.
    pub fn take_over<A: Actuator>(&mut self, enf: &Enforcer<A>, orphans: Vec<(u32, u64)>) {
        self.orphans = orphans;
        self.look_from(enf);
    }
    fn look_from<A: Actuator>(&mut self, enf: &Enforcer<A>) {
        let from = self.orphans.iter().map(|o| crate::safety::filetime_secs(o.1)).chain(kept_slowed(enf)).min();
        self.since = self.since.into_iter().chain(from).min();
        // these have their own way back
        self.own_pace.extend(rows(enf, CALM).chain(slowing(enf)).map(|e| (e.pid, e.created)).chain(self.orphans.iter().copied()));
    }

    /// Programs a crashed engine left slowed: what they had before is not known, so they go back to normal. One that
    /// may not be opened yet (the anti-cheat wait) is tried again at the next look.
    pub fn put_back<A: Actuator>(&mut self, enf: &mut Enforcer<A>, h: &Hands) {
        let by: HashMap<u32, &P> = h.procs.iter().map(|p| (p.pid, p)).collect();
        self.put_back_orphans(enf, h, &by);
    }
    fn put_back_orphans<A: Actuator>(&mut self, enf: &mut Enforcer<A>, h: &Hands, by: &HashMap<u32, &P>) {
        if enf.waits(h.now) || self.orphan_at.is_some_and(|t| h.now.abs_diff(t) < 60) {
            return;
        }
        let normal = crate::actuate::encode_restraint_before(0x20, 2);
        let mut failed = None;
        let mut left = std::mem::take(&mut self.orphans);
        left.retain(|(pid, created)| {
            if !by.get(pid).is_some_and(|p| p.created == *created) {
                return false;
            }
            // an older change on it is still to be undone (the replay waits for the anti-cheat), or it may not be opened yet
            if enf.open().iter().any(|e| e.pid == *pid && enf.reopened().contains(&e.id)) || !may(&(h.target)(*pid)) {
                return true;
            }
            let steer = Hands { steer: None, ..*h };
            // refused by Windows: a row says so, and it is tried again a minute later
            if calm(enf, &steer, vec![(*pid, Some(normal.clone()))], "left slowed by a Paceline that ended without its stop").is_empty() {
                failed = Some(h.now);
                return true;
            }
            enf.undo_where(h.now, crate::shadow::REPLAY_WHY, |e| e.pid == *pid && e.feature == CALM);
            false
        });
        (self.orphans, self.orphan_at) = (left, failed);
    }

    /// Undoes every calming; what a calmed program started since the last look is put back too.
    pub fn let_go<A: Actuator>(&mut self, enf: &mut Enforcer<A>, h: &Hands, why: &str) -> Vec<Entry> {
        let by: HashMap<u32, &P> = h.procs.iter().map(|p| (p.pid, p)).collect();
        self.children(enf, h, &by);
        self.acted_ms = None;
        enf.undo_where(h.now, why, |e| e.feature == CALM)
    }
    /// Something is slowed by us, or was a moment ago.
    pub fn slows(&self) -> bool {
        self.since.is_some()
    }
    /// Programs that started slowed and may not be put back yet.
    pub fn waits(&self) -> bool {
        self.waiting > 0 || !self.orphans.is_empty() && self.orphan_at.is_none()
    }
    /// Step 2 may be due at this look: the engine reads governor2 again first.
    pub fn pause_due(&self, cfg: &PressureCfg, ms: u64) -> bool {
        cfg.pause && self.acted_ms.is_some_and(|t| ms.saturating_sub(t) >= cfg.pause_after_secs * 1000)
    }

    // ---------- step 2 ----------

    fn pauses<A: Actuator>(&mut self, enf: &mut Enforcer<A>, c: &Ctx, kinds: &[Kind], by: &HashMap<u32, &P>) {
        let now = c.h.now;
        let held: Vec<(u32, String)> = rows(enf, PAUSE).map(|e| (e.pid, e.exe.clone())).collect();
        if !held.is_empty() {
            let gone: HashSet<u32> = held.iter().map(|h| h.0).filter(|p| c.gov2 || !c.jobs.contains(p)).collect();
            if !gone.is_empty() {
                let why = if c.gov2 { "governor2 holds our jobs now: Paceline's pause steps aside" } else { "it is not one of the jobs that may be paused any more" };
                enf.undo_where(now, why, |e| e.feature == PAUSE && gone.contains(&e.pid));
                self.release.queue.retain(|p| !gone.contains(p));
            }
            if rows(enf, PAUSE).next().is_none() {
                self.release.cancel();
                self.paused_ms = None;
                return;
            }
            let long = self.paused_ms.is_some_and(|t| c.ms.saturating_sub(t) >= PAUSE_MAX_MS);
            if !self.release.active() && (kinds.is_empty() || long || !c.cfg.pause || !c.cfg.enabled) {
                // staged, as after a game: all at once would choke the disk again
                self.release.start(&held, now);
                self.pause_done = long.then_some(c.ms);
            }
            if self.release.active() {
                let idle = self.det.last.disk.as_ref().map(|d| if d.queue < 1.0 && d.wait_ms() < 5.0 { 60.0 } else { 10.0 });
                for pid in self.release.tick(now, idle, |p| by.contains_key(&p)) {
                    enf.undo_where(now, "the PC has room again: jobs go on a few at a time", |e| e.pid == pid && e.feature == PAUSE);
                }
                if !self.release.active() {
                    enf.undo_where(now, "the PC has room again", |e| e.feature == PAUSE);
                    self.paused_ms = None;
                }
            }
            return;
        }
        self.paused_ms = None;
        // calming had its time; a full CPU alone is fine as long as nothing waits for its turn
        let Some(acted) = self.acted_ms else { return };
        let stuck = kinds.iter().any(|k| *k != Kind::Cpu) || !kinds.is_empty() && c.late_ms.is_some_and(|l| l >= LATE_BAD_MS);
        let again = self.pause_done.is_none_or(|t| c.ms.saturating_sub(t) >= PAUSE_AGAIN_MS);
        if !(c.cfg.enabled && c.calm_on && c.cfg.pause && stuck && again) || c.gov2 || c.jobs.is_empty() || c.ms.saturating_sub(acted) < c.cfg.pause_after_secs * 1000 {
            return;
        }
        let why = format!("{} for {} s although background apps were slowed: our own jobs wait", self.det.words(), c.ms.saturating_sub(acted) / 1000);
        let mut n = 0;
        let roots = roots(c.h.procs);
        for p in c.jobs.iter().filter_map(|p| by.get(p)).filter(|p| !self.front.covers(p, &roots) && !c.games.contains(&p.pid)) {
            // one pause per process, whichever part made it
            if enf.open().iter().any(|e| e.pid == p.pid && e.action == Action::Suspend) {
                continue;
            }
            if enf.act(Mode::Live, PAUSE, &(c.h.target)(p.pid), Action::Suspend, &why, c.h.readonly, now).kind == "live" {
                n += 1;
            }
        }
        if n > 0 {
            self.paused_ms = Some(c.ms);
            if let Some(e) = &mut self.now_ep {
                e.paused += n;
            }
        } else {
            self.pause_done = Some(c.ms);
        }
    }

    // ---------- what is told ----------

    fn episode(&mut self, c: &Ctx, kinds: &[Kind], words: String, done: Vec<String>, fresh: bool, apps: &[App]) {
        let acted = !done.is_empty();
        if acted && self.acted_ms.is_none() {
            self.acted_ms = Some(c.ms);
        }
        let e = self.now_ep.get_or_insert_with(|| resume(&mut self.cut, false, c.h.now, self.cut_until).unwrap_or(Episode { ts: c.h.now, words: words.clone(), ..Default::default() }));
        for k in kinds.iter().map(|k| k.word().to_ascii_lowercase()) {
            if !e.kinds.contains(&k) {
                e.kinds.push(k);
                e.words = words.clone();
            }
        }
        if !self.front.exe.is_empty() {
            e.front = self.front.exe.clone();
        }
        e.slowed(&done, fresh);
        e.nothing = if !e.calmed.is_empty() {
            String::new()
        } else if !c.cfg.enabled || !c.calm_on {
            "background calming is switched off".into()
        } else if apps.iter().all(App::idle) {
            format!("no background app was behind it: it came from {} in front, or from Windows itself", if e.front.is_empty() { "the app" } else { &e.front })
        } else if self.too_new {
            format!("a busy background program had just started, and next to an anti-cheat Paceline waits {} s before it touches a program it does not know", crate::safety::AC_GRACE_SECS)
        } else {
            "the busy background programs may not be changed (Windows itself, a service, another user's, or one that typing goes through), or each of them does too little by itself".into()
        };
        e.end = c.h.now;
    }

    fn end_game(&mut self, now: u64) {
        if let Some(mut e) = self.game_ep.take() {
            e.end = now;
            self.ended.push(e);
        }
    }
    /// The times apps were slowed for a game, the one now included.
    pub fn game_now(&self) -> Option<&Episode> {
        self.game_ep.as_ref()
    }

    fn end_episode(&mut self, now: u64) {
        if let Some(mut e) = self.now_ep.take() {
            e.end = now;
            if e.already {
                (e.late_before, self.after) = (None, vec![]);
            }
            // (after a restart: what was measured before it)
            e.late_after = if self.after.len() < 10 { e.late_after.filter(|_| e.resumed) } else { crate::feel::late_of(&mut self.after) };
            self.ended.push(e);
        }
        self.acted_ms = None;
        self.too_new = false;
        self.before.clear();
        self.after.clear();
    }
    /// The engine stops: a choke that runs is stored as it is, and the next engine may go on with it (`go_on`).
    pub fn finish(&mut self, now: u64) -> Vec<Episode> {
        [&mut self.now_ep, &mut self.game_ep].into_iter().flatten().for_each(|e| e.cut = true);
        self.end_episode(now);
        self.end_game(now);
        std::mem::take(&mut self.ended)
    }
}

/// The overload (or the game) of the last engine that this one is still in.
fn resume(cut: &mut Vec<Episode>, game: bool, now: u64, until: u64) -> Option<Episode> {
    let i = cut.iter().rposition(|e| e.game() == game && now <= until)?;
    let e = cut.remove(i);
    Some(Episode { cut: false, resumed: true, end_before: e.end, fresh: !e.already && !e.calmed.is_empty(), ..e })
}
/// The episodes that ended and the ones that run, each once.
pub fn whole<'e>(past: &'e [Episode], runs: impl IntoIterator<Item = &'e Episode>) -> Vec<Episode> {
    let runs: Vec<&Episode> = runs.into_iter().collect();
    past.iter().filter(|e| !runs.iter().any(|r| r.key() == e.key())).chain(runs.iter().copied()).cloned().collect()
}

/// At the start: what a program that was calmed by the Paceline before this one started just before a crash, and has no
/// row, is put back too. (pid, creation time) of every such process. `journal`: all its rows, oldest first. What has a
/// row is left to the replay, or to `Enforcer::give_back_refused` when its undo was refused: those know its own values.
pub fn left_slowed(procs: &[P], journal: &[Entry], prio: &dyn Fn(u32) -> Option<(u32, u32, u32)>) -> Vec<(u32, u64)> {
    let Some(first) = journal.iter().filter(|e| e.kind == "live" && e.feature == CALM).map(|e| e.ts).min() else { return vec![] };
    let born: HashMap<u32, u64> = procs.iter().map(|p| (p.pid, p.created)).collect();
    let undone: HashSet<u64> = journal.iter().filter_map(|e| e.undo_of).collect();
    let refused = crate::shadow::never_undone(journal);
    // rows of processes that still run: the open calmings, and whatever is put back by its row
    let (mut rows, mut have) = (HashSet::new(), HashSet::new());
    for e in journal.iter().filter(|e| e.kind == "live" && born.get(&e.pid) == Some(&e.created)) {
        let open = !undone.contains(&e.id);
        if open && e.feature == CALM {
            rows.insert((e.pid, e.created));
        }
        if (open || refused.contains(&e.id)) && matches!(e.action, Action::Restrain(_)) {
            have.insert(e.pid);
        }
    }
    let below = |p: &P| born.get(&p.ppid).is_some_and(|c| *c <= p.created && rows.contains(&(p.ppid, *c)));
    procs
        .iter()
        .filter(|p| p.pid > 4 && p.session != 0 && !have.contains(&p.pid) && crate::safety::filetime_secs(p.created) + 1 >= first)
        .filter(|p| prio(p.pid).is_some_and(|x| inherited(x) || inherited_0_4_0(x) && below(p)))
        .map(|p| (p.pid, p.created))
        .collect()
}

/// Logical processors that background apps keep: all but `reserve` whole cores (both threads of each), the last ones,
/// because Windows fills the first ones first. Never more than a quarter of the cores. On a CPU with two kinds
/// of cores: the efficient ones. None: too few cores to keep any free.
pub fn background_cores(topo: &crate::collectors::Topology, reserve: u32) -> Option<Vec<u32>> {
    if topo.hybrid() {
        return topo.resolve("ECORE").ok().filter(|v| !v.is_empty());
    }
    let cores: std::collections::BTreeSet<(u16, u8)> = topo.sets.iter().map(|s| (s.group, s.core)).collect();
    let keep = (reserve as usize).min(cores.len() / 4);
    if keep == 0 {
        return None;
    }
    let free: HashSet<(u16, u8)> = cores.iter().rev().take(keep).copied().collect();
    Some(topo.sets.iter().filter(|s| !free.contains(&(s.group, s.core))).map(|s| s.id).collect())
}

// ---------- today, in one answer ----------

/// The first page's answer (O.5): how often, what was done, and the delay before and after.
pub fn today(eps: &[Episode], local_day: &str) -> serde_json::Value {
    // one that began yesterday and went on past midnight is one of today too, with today's part of its time
    let of_today = |t: u64| crate::util::local_day_string(t) == local_day;
    let (games, v): (Vec<&Episode>, Vec<&Episode>) = eps.iter().filter(|e| of_today(e.ts) || of_today(e.end)).partition(|e| e.game());
    let midnight = |t: u64| t - (t as i64 + crate::util::local_offset_secs(t)).rem_euclid(86_400) as u64;
    let acted: Vec<&&Episode> = v.iter().filter(|e| !e.calmed.is_empty() && (!e.already || e.paused > 0)).collect();
    // apps slowed for a game already, and our own jobs paused on top
    let held = acted.iter().filter(|e| e.already).count();
    let nothing = v.iter().filter(|e| e.calmed.is_empty()).count();
    let pair: Vec<(f64, f64)> = acted.iter().filter_map(|e| Some((e.late_before?, e.late_after?))).collect();
    let med = |f: fn(&(f64, f64)) -> f64| crate::util::median(&pair.iter().map(f).collect::<Vec<_>>()).map(f64::round);
    let secs = |all: bool| v.iter().filter(|e| all || !e.calmed.is_empty()).map(|e| e.end.saturating_sub(if of_today(e.ts) { e.ts } else { midnight(e.end) })).sum::<u64>();
    serde_json::json!({"times": v.len(), "secs": secs(true), "slowed_secs": secs(false), "acted": acted.len(), "nothing": nothing, "held": held, "already": v.len() - acted.len() - nothing, "games": games.iter().filter(|e| !e.already).count(),
        "paused": v.iter().filter(|e| e.paused > 0).count(), "measured": pair.len(), "late_before": med(|p| p.0), "late_after": med(|p| p.1)})
}

/// CPUs (Topology::class_name) where keeping background apps off two whole cores was measured to help the app in
/// front, beyond what low priority alone does (docs/DEVELOPMENT.md "Core steering").
pub const STEER_HELPS: &[&str] = &["uniform-8c16t"];
pub fn steers(cfg: &PressureCfg, efficient_cores: bool, topo: &crate::collectors::Topology) -> bool {
    match cfg.steer.as_str() {
        "on" => true,
        "off" => false,
        // two kinds of cores: calmed apps went to the efficient ones before this part existed
        _ => efficient_cores && (topo.hybrid() || STEER_HELPS.contains(&topo.class_name().as_str())),
    }
}
/// The app in front as safety::check wants it: its tree, but the desktop (explorer) started every app and is only itself.
pub fn front_tree(front: u32, procs: &[P], tree: &HashSet<u32>) -> HashSet<u32> {
    match procs.iter().find(|p| p.pid == front) {
        Some(p) if STARTERS.contains(&p.exe.to_ascii_lowercase().as_str()) => HashSet::from([front]),
        _ => tree.clone(),
    }
}

/// The apps that hold the most memory now: for the note at a game's start and the page.
pub fn memory_holders(procs: &[P], n: usize) -> Vec<(String, f64)> {
    let r = roots(procs);
    let mut v: Vec<(String, f64)> = families(procs, &r, &|p| p.pid <= 4 || p.session == 0).into_iter().map(|a| (a.name, a.mem_mb)).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(n);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actuate::FakeActuator;

    const T0: u64 = 1_800_000_000;
    const FT: u64 = (T0 - 3_600 + 11_644_473_600) * 10_000_000;
    const ME: u64 = 32_768; // MB of RAM

    fn p(pid: u32, ppid: u32, exe: &str) -> P {
        P { pid, ppid, exe: exe.into(), session: 1, created: FT + pid as u64, mem_mb: 60.0, ..Default::default() }
    }
    /// The owner's evening: many small programs of a few apps, none over 6% CPU, the chat app in front with what it
    /// started, two runs of our own jobs, a service.
    fn evening(cpu: f64, disk: bool) -> Vec<P> {
        let mut v = vec![p(1000, 4, "explorer.exe"), p(1100, 1000, "claude.exe"), p(1101, 1100, "node.exe"), p(700, 4, "svchost.exe"), p(701, 700, "SearchIndexer.exe")];
        (v[3].session, v[4].session) = (0, 0);
        v[4].cpu = 3.0;
        for i in 0..24 {
            v.push(p(2000 + i, if i == 0 { 1000 } else { 2000 }, "msedge.exe"));
            v.push(p(3000 + i, if i == 0 { 1000 } else { 3000 }, "brave.exe"));
        }
        // detached scripts, each its own tree: only their name makes them one app
        for i in 0..12 {
            v.push(p(4000 + i, 9_999, "powershell.exe"));
            v.push(p(4100 + i, 4000 + i, "node.exe"));
        }
        v.push(p(5000, 1000, "notes.exe"));
        for x in &mut v {
            if (2000..5000).contains(&x.pid) {
                x.cpu = cpu / 72.0;
                x.ops = if disk && x.pid >= 4000 { 3.0 } else if disk { 0.6 } else { 0.0 };
                x.bytes = x.ops * 65_536.0;
                x.faults = if disk && x.pid < 3000 { 40.0 } else { 0.0 };
            }
        }
        v[2].cpu = 4.0;
        v
    }
    fn calm_reading(cpu: f64) -> Reading {
        Reading { read_mb: Some(1.0), cpu, disk: Some(DiskNow { name: "0 C: D: E:".into(), ms: 0.4, queue: 0.0, per_sec: 300.0 }), free_mb: Some(3_900.0), total_mb: ME as f64, pageins: Some(20.0), late_ms: Some(1.0), late_now: None }
    }
    /// 19:06:50: queue 109, CPU 9%, paging, 88% of RAM in use
    fn stuck() -> Reading {
        Reading { disk: Some(DiskNow { name: "0 C: D: E:".into(), ms: 180.0, queue: 109.0, per_sec: 600.0 }), pageins: Some(2_400.0), ..calm_reading(9.0) }
    }

    struct Pc {
        c: Choke,
        e: Enforcer<FakeActuator>,
        cfg: PressureCfg,
        ms: u64,
        front: u32,
        games: Vec<u32>,
        sound: HashSet<u32>,
        jobs: HashSet<u32>,
        gov2: bool,
        on: bool,
        late: Option<f64>,
        prio: HashMap<u32, (u32, u32, u32)>,
        steer: Option<Vec<u32>>,
        /// input goes through these, as Windows says
        input: HashSet<u32>,
    }
    impl Pc {
        fn new() -> Pc {
            Pc { c: Choke::default(), e: Enforcer::new(FakeActuator { before: Some("0x20,2".into()), ..Default::default() }, 1), cfg: PressureCfg::default(), ms: 1_000_000, front: 1100, games: vec![], sound: HashSet::new(), jobs: HashSet::new(), gov2: false, on: true, late: Some(3.0), prio: HashMap::new(), steer: None, input: HashSet::new() }
        }
        /// One look, `step` ms after the last.
        fn look(&mut self, step: u64, r: &Reading, procs: &[P]) {
            self.ms += step;
            self.c.det.note(&self.cfg, 85.0, r, self.ms);
            let prio = self.prio.clone();
            let target = |pid: u32| {
                let x = procs.iter().find(|x| x.pid == pid).cloned().unwrap_or_default();
                Target { pid, exe: x.exe.clone(), same_user: true, writable: true, created: x.created, service: x.session == 0, own_job: self.jobs.contains(&pid), foreground_tree: pid == self.front, input: self.input.contains(&pid), ..Default::default() }
            };
            let c = Ctx {
                h: Hands { now: T0 + self.ms / 1000, procs, target: &target, prio: &|p| prio.get(&p).copied().or(Some((0x20, 2, 5))), readonly: &[], steer: self.steer.as_deref() },
                ms: self.ms,
                cfg: &self.cfg,
                calm_on: self.on,
                front: self.front,
                games: &self.games,
                sound: &self.sound,
                skip: &|_| false,
                jobs: &self.jobs,
                gov2: self.gov2,
                late_ms: self.late,
                turns: &self.late.map_or(vec![], |l| vec![l; 10]),
            };
            self.c.tick(&mut self.e, &c);
        }
        fn run(&mut self, secs: u64, r: &Reading, procs: &[P]) {
            (0..secs).for_each(|_| self.look(1_000, r, procs));
        }
        fn slowed(&self) -> HashSet<u32> {
            rows(&self.e, CALM).map(|e| e.pid).collect()
        }
        fn paused(&self) -> HashSet<u32> {
            rows(&self.e, PAUSE).map(|e| e.pid).collect()
        }
    }

    /// The name comes out of its line as `App::who` put it in, and two apps with the same first word are two.
    #[test]
    fn a_calmed_line_gives_its_program_back() {
        for name in ["msedge.exe", "Docker Desktop.exe", "Adobe Premiere Pro.exe", "Tool (x86) 2.1.exe", "Tool (2 processes).exe", "a (b).c d.exe", "Secure System"] {
            for n in [1, 3] {
                let who = App { name: name.into(), pids: vec![1; n], cpu: 31.0, ..Default::default() }.who();
                assert_eq!((app_name(&who), app_name(&format!("{who}: 31% CPU, 1.0 MB/s disk"))), (name, name));
            }
        }
        let mut e = Episode::default();
        e.slowed(&["Docker Desktop.exe (3 processes): 31% CPU".into(), "Docker Helper.exe: 9% CPU".into()], true);
        e.slowed(&["Docker Desktop.exe (2 processes): 4% CPU".into()], false);
        assert_eq!(e.calmed.len(), 2, "{:?}", e.calmed);
    }
    /// The delay before is that of the choke, not of the calm moment it began in; the delay after counts only while the
    /// PC is still full, so a load that ended by itself is not told as our help.
    #[test]
    fn the_delay_before_and_after_is_measured_in_the_choke_itself() {
        let busy = evening(92.0, false);
        let run = |full_after: u64| {
            let mut pc = Pc::new();
            pc.late = Some(1.0);
            pc.run(30, &calm_reading(20.0), &busy);
            pc.late = Some(90.0);
            for _ in 0..30 {
                pc.look(1_000, &calm_reading(100.0), &busy);
                if !pc.slowed().is_empty() {
                    break;
                }
            }
            assert!(!pc.slowed().is_empty());
            pc.late = Some(2.0);
            pc.run(full_after, &calm_reading(100.0), &busy);
            pc.late = Some(0.5);
            pc.run(120, &calm_reading(10.0), &busy);
            let e = pc.c.ended.last().cloned().unwrap();
            (e.late_before, e.late_after)
        };
        assert_eq!(run(30), (Some(90.0), Some(2.0)));
        assert_eq!(run(1), (Some(90.0), None), "it ended by itself: not measured");
    }

    /// The laptop of 24 December: its small cores full, the CPU at 43%, and turns 500 ms late.
    #[test]
    fn long_waits_count_as_a_full_cpu_and_the_slowing_stays_while_the_load_does() {
        let busy = evening(40.0, false);
        let late = |cpu: f64, l: f64| Reading { late_ms: Some(l), ..calm_reading(cpu) };
        let mut pc = Pc::new();
        pc.late = Some(500.0);
        pc.run(1, &late(100.0, 60.0), &busy);
        pc.run(5, &late(43.0, 500.0), &busy);
        assert!(!pc.slowed().is_empty(), "within 6 s");
        assert!(pc.c.now_ep.as_ref().unwrap().words.starts_with("programs waited up to 500 ms for the CPU ("), "{:?}", pc.c.now_ep);
        // slowing helps at once, and the load goes on: it stays
        pc.late = Some(1.0);
        pc.run(120, &late(42.0, 1.0), &busy);
        assert!(!pc.slowed().is_empty());
        pc.run(30, &late(15.0, 1.0), &busy);
        assert!(pc.slowed().is_empty());
        assert_eq!((pc.c.ended.len(), pc.c.ended[0].late_before, pc.c.ended[0].late_after), (1, Some(500.0), Some(1.0)));
        // late turns on a PC that does nothing, and one bad moment, are no full CPU
        let mut pc = Pc::new();
        pc.run(60, &late(12.0, 500.0), &busy);
        pc.run(2, &late(40.0, 500.0), &busy);
        pc.run(60, &late(40.0, 5.0), &busy);
        assert!(pc.slowed().is_empty() && pc.c.ended.is_empty());
    }

    /// (acted after s, let go s after the load, 10 min later still slowed, delay before, after, words), with late waits as
    /// feel::Feel gives them: over the last 5 s and 2 s, a turn being 100 ms and its wait.
    fn burst(base: f64, peak: f64, wait: f64, len: u64, helps: bool) -> (Option<u64>, Option<u64>, bool, Option<f64>, Option<f64>, String) {
        let mut pc = Pc::new();
        let (mut turns, mut t): (Vec<(f64, f64)>, f64) = (vec![], 0.0);
        let (mut acted, mut freed) = (None, None);
        for k in 0..20 + len + 600 {
            let on = k >= 20 && k < 20 + len;
            let late = if on && !(helps && acted.is_some()) { wait } else { 0.5 };
            let end = (k + 1) as f64 * 1000.0;
            while t + 100.0 + late <= end {
                t += 100.0 + late;
                turns.push((t, late));
            }
            let p95 = |secs: f64| {
                let mut v: Vec<f64> = turns.iter().filter(|x| end - x.0 < secs * 1000.0).map(|x| x.1).collect();
                (v.iter().map(|l| 100.0 + l).sum::<f64>() >= 1000.0).then(|| crate::feel::late_of(&mut v)).flatten()
            };
            pc.late = Some(late);
            let r = Reading { late_ms: p95(5.0), late_now: p95(2.0), ..calm_reading(if on { peak } else { base }) };
            pc.look(1_000, &r, &evening(if on { 60.0 } else { 6.0 }, false));
            let slowed = !pc.slowed().is_empty();
            if acted.is_none() && slowed {
                acted = Some(k + 1 - 20);
            }
            if acted.is_some() && !on && freed.is_none() && !slowed {
                freed = Some(k + 1 - 20 - len);
            }
        }
        let stuck = !pc.slowed().is_empty() || pc.c.now_ep.is_some();
        pc.c.end_episode(T0);
        let e = pc.c.ended.first().cloned().unwrap_or_default();
        (acted, freed, stuck, e.late_before, e.late_after, e.words)
    }
    #[test]
    fn apps_are_let_go_soon_after_any_load_and_no_help_is_claimed_that_was_none() {
        for (base, peak, wait, len, helps) in [
            (40.0, 100.0, 93.0, 5, true), (40.0, 100.0, 93.0, 6, true), (40.0, 100.0, 93.0, 8, true), (40.0, 100.0, 93.0, 12, true), (10.0, 100.0, 93.0, 6, true),
            (40.0, 100.0, 93.0, 6, false), (40.0, 100.0, 93.0, 9, false), (40.0, 100.0, 93.0, 60, false), (30.0, 100.0, 93.0, 60, false), (40.0, 100.0, 93.0, 60, true),
            (35.0, 43.0, 500.0, 60, true), (28.0, 43.0, 500.0, 60, true), (28.0, 43.0, 500.0, 6, true), (28.0, 43.0, 500.0, 60, false), (35.0, 43.0, 450.0, 60, false),
        ] {
            let what = format!("base {base} peak {peak} wait {wait} len {len} helps {helps}");
            let (acted, freed, stuck, before, after, words) = burst(base, peak, wait, len, helps);
            println!("{what}: acted {acted:?} freed {freed:?} {before:?} to {after:?}: {words}");
            assert!(acted.is_some_and(|a| a <= 6), "{what}: acted {acted:?}");
            assert!(freed.is_some_and(|f| f <= 14) && !stuck, "{what}: let go {freed:?}");
            assert_eq!(before, Some(wait), "{what}");
            // a load that is over before a delay under slowing was measured: nothing is claimed
            assert_eq!(after, if len < 8 { None } else if helps { Some(0.5) } else { Some(wait) }, "{what}");
            assert_eq!(words.starts_with("the CPU is full (100%)"), peak == 100.0, "{what}: {words}");
        }
    }
    /// The laptop's load as it was measured: 100% for some seconds, then Windows has moved the background apps to the small
    /// cores and it reads 26 to 57% while they still wait.
    #[test]
    fn a_load_that_moves_to_the_small_cores_is_one_choke() {
        // what they get of the CPU says nothing (18 to 39%, measured): 30 threads for a few cores do
        let queue = |cpu: f64| evening(cpu, false).into_iter().map(|p| P { ready: (p.pid >= 4000 && p.pid < 4012) as u32, ..p }).collect::<Vec<_>>();
        let load = queue(18.0);
        let mut pc = Pc::new();
        let r = |cpu: f64, l: f64| Reading { late_ms: Some(l), late_now: Some(l), ..calm_reading(cpu) };
        pc.late = Some(500.0);
        pc.run(2, &r(100.0, 90.0), &queue(90.0));
        pc.run(3, &r(49.0, 500.0), &load);
        assert!(!pc.slowed().is_empty(), "within 5 s");
        pc.late = Some(1.0);
        for i in 0..60 {
            pc.look(1_000, &r(if i % 7 == 0 { 57.0 } else { 26.0 }, 1.0), &load);
        }
        assert!(!pc.slowed().is_empty() && pc.c.ended.is_empty(), "the load goes on");
        pc.late = Some(0.5);
        pc.run(14, &r(20.0, 0.5), &evening(6.0, false));
        assert!(pc.slowed().is_empty() && pc.c.ended.len() == 1);
        let e = &pc.c.ended[0];
        assert_eq!((e.late_before, e.late_after), (Some(500.0), Some(1.0)));
        assert!(e.words.contains("(100%)") || e.words.contains("(49% of it in use)"), "{}", e.words);
    }
    /// Background apps that are always this busy cannot tell that the load is over: it is tried after some minutes.
    #[test]
    fn slowing_that_nothing_ends_is_tried_without() {
        let busy = evening(40.0, false);
        let mut pc = Pc::new();
        pc.run(8, &Reading { late_ms: Some(500.0), ..calm_reading(43.0) }, &busy);
        pc.run(200, &calm_reading(40.0), &busy);
        assert!(!pc.slowed().is_empty(), "the same load goes on");
        pc.run(130, &calm_reading(40.0), &busy);
        assert!(pc.slowed().is_empty() && pc.c.ended.len() == 1);
    }
    /// The laptop of 29 December: slowed at 10:55 and still slowed at 12:21. A PC short of RAM is never quiet for long, and a
    /// CPU that stays over 70% is not either, though nothing chokes any more.
    #[test]
    fn slowed_programs_are_given_back_soon_after_the_last_choke_however_uneven_it_is_after() {
        let procs = evening(60.0, true);
        let short = |pageins: f64| Reading { pageins: Some(pageins), free_mb: Some(1_500.0), ..calm_reading(50.0) };
        let full = calm_reading(100.0);
        let waits = Reading { late_ms: Some(245.0), ..calm_reading(48.0) };
        // what comes after the choke: (seconds between two blips, the blip, the rest)
        for (choke, every, blip, rest) in [
            (short(2_400.0), 8, short(400.0), short(60.0)),
            (short(2_400.0), 9, short(5_000.0), short(60.0)),
            (stuck(), 9, stuck(), calm_reading(9.0)),
            (full.clone(), 1, calm_reading(76.0), calm_reading(76.0)),
            (full, 9, calm_reading(100.0), calm_reading(40.0)),
            (waits.clone(), 9, waits, calm_reading(48.0)),
            // the counters stop answering, for good or most of the time
            (stuck(), 9, Reading { disk: None, pageins: None, ..calm_reading(9.0) }, Reading { disk: None, pageins: None, ..calm_reading(9.0) }),
            (short(2_400.0), 9, short(400.0), Reading { disk: None, pageins: None, ..calm_reading(9.0) }),
        ] {
            let mut pc = Pc::new();
            pc.run(8, &choke, &procs);
            assert!(!pc.slowed().is_empty(), "{choke:?}");
            let from = pc.ms;
            while !pc.slowed().is_empty() && pc.ms - from < 87 * 60_000 {
                let i = (pc.ms - from) / 1000;
                pc.look(1_000, if i % every == every - 1 { &blip } else { &rest }, &procs);
            }
            let secs = (pc.ms - from) / 1000;
            println!("{:?} then {:?}: given back after {secs} s", choke.pageins, blip.cpu);
            assert!(secs <= 310, "still slowed {secs} s after the last choke: {choke:?}, then {blip:?}");
            // it does not come back for the blips alone
            let n = pc.e.act.applied.len();
            for i in 0..600 {
                pc.look(1_000, if i % every == every - 1 { &blip } else { &rest }, &procs);
            }
            assert_eq!(pc.e.act.applied.len(), n);
        }
        // looks 7 s apart on a PC that is that stuck, for 10 minutes: the choke goes on, and so does the slowing
        let mut pc = Pc::new();
        pc.run(8, &short(2_400.0), &procs);
        (0..90).for_each(|_| pc.look(7_000, &short(2_400.0), &procs));
        assert!(!pc.slowed().is_empty());
    }

    /// The same day: Razer's keyboard program and Telegram, both at 0% CPU, slowed because memory ran out.
    #[test]
    fn what_does_nothing_or_carries_the_input_is_never_slowed() {
        let r = Reading { late_ms: Some(245.0), pageins: Some(2_400.0), free_mb: Some(1_500.0), ..calm_reading(48.0) };
        let mut procs = evening(40.0, true);
        for i in 0..11 {
            procs.push(P { mem_mb: 27.0, faults: 1.0, cpu: 0.5, ..p(7000 + i, if i == 0 { 1000 } else { 7000 }, "RazerAppEngine.exe") });
        }
        // holds 3 GB and does nothing; the same from a busy terminal; and one Windows lets drive the input of others
        procs.push(P { mem_mb: 3_000.0, cpu: 0.3, faults: 1.0, ..p(7100, 1000, "Telegram.exe") });
        procs.push(P { cpu: 12.0, faults: 50.0, ..p(7200, 1000, "WindowsTerminal.exe") });
        procs.push(P { mem_mb: 400.0, ..p(7201, 7200, "Discord.exe") });
        procs.push(P { cpu: 3.0, faults: 30.0, ..p(7300, 1000, "mytyping.exe") });
        let mut pc = Pc::new();
        pc.input = [7300].into();
        pc.run(200, &r, &procs);
        let s = pc.slowed();
        assert!(s.contains(&2000) && s.contains(&7200), "what is behind it is slowed: {s:?}");
        assert!(!s.iter().any(|x| (7000..7200).contains(x) || [7201, 7300].contains(x)), "{s:?}");
        assert!(!pc.e.act.applied.iter().any(|a| (7000..7200).contains(&a.0) || [7201, 7300].contains(&a.0)), "not for a moment");
        // a game runs: the same
        let mut pc = Pc::new();
        (pc.input, pc.games, pc.front) = ([7300].into(), vec![5000], 5000);
        pc.run(60, &calm_reading(40.0), &procs);
        assert!(pc.slowed().contains(&7200) && !pc.slowed().iter().any(|x| (7000..7200).contains(x) || [7201, 7300].contains(x)), "{:?}", pc.slowed());
        // one that wakes up is slowed, and given back when it sleeps again while the choke goes on
        let set = |cpu: f64| procs.iter().cloned().map(|p| if p.pid == 7201 { P { cpu, ..p } } else { p }).collect::<Vec<_>>();
        let mut pc = Pc::new();
        pc.run(20, &r, &set(9.0));
        assert!(pc.slowed().contains(&7201));
        pc.run(50, &r, &set(0.1));
        assert!(pc.slowed().contains(&7201), "a pause of some seconds is no end");
        pc.run(15, &r, &set(0.1));
        assert!(!pc.slowed().contains(&7201) && pc.slowed().contains(&7200));
        // on and off every 20 s: it stays slowed, with nothing written each time
        let mut pc = Pc::new();
        for i in 0..20 {
            pc.run(20, &r, &set(if i % 2 == 0 { 9.0 } else { 0.0 }));
        }
        assert_eq!(pc.e.act.applied.iter().filter(|a| a.0 == 7201).count(), 1);
        // every slowed program went to sleep, then the choke ends: nothing is left to look after
        let sleeps: Vec<P> = procs.iter().cloned().map(|p| P { cpu: 0.0, ops: 0.0, bytes: 0.0, faults: 0.0, ..p }).collect();
        pc.run(70, &r, &sleeps);
        assert!(pc.slowed().is_empty());
        pc.run(200, &calm_reading(9.0), &sleeps);
        assert!(!pc.c.slows() && !pc.c.waits());
    }
    /// A keyboard program that a slowed terminal started runs slowed from its first moment: it is put back at once.
    #[test]
    fn an_input_program_started_slowed_is_put_back_while_the_choke_goes_on() {
        let mut procs = evening(92.0, false);
        let mut pc = Pc::new();
        pc.run(6, &calm_reading(100.0), &procs);
        for (pid, exe) in [(8000, "AutoHotkey64.exe"), (8001, "mytyping.exe")] {
            procs.push(P { created: (T0 + pc.ms / 1000 + 11_644_473_600) * 10_000_000, ..p(pid, 4000, exe) });
            pc.prio.insert(pid, (0x4000, 2, CALM_MEMORY));
        }
        pc.input = [8001].into();
        pc.look(1_000, &calm_reading(100.0), &procs);
        pc.prio.extend([(8000, (0x20, 2, 5)), (8001, (0x20, 2, 5))]);
        pc.look(1_000, &calm_reading(100.0), &procs);
        assert!((8000..8002).all(|x| pc.e.act.undone.iter().any(|u| u.0 == x && u.2 == "0x20,2") && !pc.slowed().contains(&x)));
        assert!(pc.slowed().contains(&4000));
    }
    #[test]
    fn a_chat_app_used_minutes_ago_is_in_use() {
        let mut procs = evening(92.0, false);
        procs.push(P { cpu: 12.0, ..p(7000, 1000, "Telegram.exe") });
        procs.push(P { cpu: 12.0, ..p(7100, 1000, "WindowsTerminal.exe") });
        procs.push(P { cpu: 12.0, ..p(7101, 7100, "Discord.exe") });
        let mut pc = Pc::new();
        pc.front = 7000;
        pc.run(2, &calm_reading(20.0), &procs);
        pc.front = 7101;
        pc.run(2, &calm_reading(20.0), &procs);
        pc.front = 1100;
        pc.run(9 * 60, &calm_reading(100.0), &procs);
        assert!(!pc.slowed().contains(&7000) && !pc.slowed().contains(&7101) && pc.c.chat == [7000, 7101].into());
        assert!(pc.slowed().contains(&7100), "the terminal it was started from is no chat app");
        pc.run(2 * 60, &calm_reading(100.0), &procs);
        assert!(pc.slowed().contains(&7000) && pc.c.chat.is_empty(), "not looked at for 10 minutes: an app like any other");
    }
    /// The first start of this version after an older one: what that one slowed is put back from its log, also where its own
    /// undo had failed and the row was closed.
    #[test]
    fn what_an_older_version_left_slowed_is_put_back_at_the_first_start() {
        let procs = evening(92.0, false);
        let mut pc = Pc::new();
        let log = journaled(&mut pc);
        pc.run(6, &calm_reading(100.0), &procs);
        let slowed = pc.slowed();
        // some of them could not be put back, the rest is still open when the engine is killed
        pc.e.act.fail_undo = true;
        pc.e.undo_where(T0 + 2_000, "the PC has room again", |e| (3000..3100).contains(&e.pid));
        let old = crate::shadow::read_rows(&*log.borrow());
        let mark = |x: u32| Some(if slowed.contains(&x) { (0x4000, 2, CALM_MEMORY) } else { (0x20, 2, 5) });
        assert!(left_slowed(&procs, &old, &mark).is_empty(), "each has a row that knows its own values");
        let start = || {
            let mut next = Pc::new();
            next.prio = slowed.iter().map(|x| (*x, mark(*x).unwrap())).collect();
            next.e.replay(&old, T0 + 900);
            next
        };
        let mut next = start();
        assert_eq!(next.e.refused().len(), 24);
        next.look(1_000, &calm_reading(20.0), &procs);
        assert_eq!(next.e.act.undone.iter().map(|u| u.0).collect::<HashSet<_>>(), slowed);
        assert!(next.e.act.undone.iter().all(|u| u.2 == "0x20,2") && next.e.open().is_empty() && next.e.refused().is_empty());
        // and it is told no more as one that could not be put back, nor tried again by the engine after this one
        let all: Vec<Entry> = old.iter().cloned().chain(next.e.drain()).collect();
        assert!(crate::shadow::could_not_undo(&old).len() == 24 && crate::shadow::could_not_undo(&all).is_empty());
        let mut third = Pc::new();
        third.e.replay(&all, T0);
        assert!(third.e.refused().is_empty() && third.e.act.undone.is_empty());
        // put back by hand meanwhile: not touched
        let mut next = start();
        next.prio.clear();
        let n = next.e.act.undone.len();
        next.look(1_000, &calm_reading(20.0), &procs);
        assert!(next.e.act.undone.len() == n && next.e.refused().is_empty());
    }
    /// An undo that is refused (an anti-cheat runs) is tried again by the same engine until it works, with one row for each.
    #[test]
    fn a_refused_give_back_is_tried_again_until_it_works() {
        let procs = evening(92.0, false);
        let mut pc = Pc::new();
        pc.steer = Some(vec![256, 257]);
        pc.run(6, &calm_reading(100.0), &procs);
        let slowed = pc.slowed();
        pc.prio = slowed.iter().map(|x| (*x, (0x4000, 2, CALM_MEMORY))).collect();
        pc.e.act.fail_undo = true;
        pc.e.drain();
        pc.run(600, &calm_reading(20.0), &procs);
        assert!(pc.slowed().is_empty() && pc.e.refused().len() == slowed.len() * 2 && pc.e.act.undone.is_empty());
        assert_eq!(pc.e.drain().len(), slowed.len() * 2, "one row each, however often it was tried");
        // it chokes again meanwhile and is over: the slowed values are not taken for the programs' own
        pc.e.act.before = Some("0x4000,2".into());
        pc.run(6, &calm_reading(100.0), &procs);
        assert!(!pc.slowed().is_empty());
        pc.e.act.fail_undo = false;
        pc.run(60, &calm_reading(20.0), &procs);
        assert!(pc.slowed().is_empty() && pc.e.refused().is_empty());
        for x in &slowed {
            let last = pc.e.act.undone.iter().rfind(|u| u.0 == *x && matches!(u.1, Action::Restrain(_))).unwrap();
            assert_eq!(last.2, "0x20,2", "{x}");
            assert!(pc.e.act.undone.iter().any(|u| u.0 == *x && matches!(u.1, Action::CpuSets(_))));
        }
    }
    /// The engine starts while an anti-cheat runs: nothing from before is opened until games can be told from other programs,
    /// whether it has an open row, a refused one or none.
    #[test]
    fn nothing_left_from_before_is_opened_before_games_are_known() {
        let procs = evening(20.0, false);
        let row = |id: u64, kind: &str, pid: u32, of: Option<u64>| -> Entry {
            serde_json::from_value(serde_json::json!({"id": id, "ts": 1, "kind": kind, "feature": CALM, "pid": pid, "exe": "msedge.exe", "action": {"restrain": "calm"}, "reason": "r", "before": "0x20,2", "undo_of": of, "created": FT + pid as u64})).unwrap()
        };
        let journal = [row(1, "live", 2000, None), row(2, "live", 2001, None), row(3, crate::shadow::UNRESTORABLE, 2000, Some(1))];
        for running in [vec!["vgk".to_string()], vec![]] {
            let mut pc = Pc::new();
            pc.prio = [2000, 2001, 2002].map(|x| (x, (0x4000, 2, CALM_MEMORY))).into();
            let start = T0 + pc.ms / 1000;
            let (_, mut pending, _) = crate::engine::startup_replay(&mut pc.e, &journal, &["vgk".into()], &running, &Default::default(), start, |_, _| {});
            pc.c.orphans = vec![(2002, FT + 2002)];
            let mut at = vec![];
            for s in 1..30 {
                crate::engine::deferred_replay(&mut pc.e, &mut pending, start + s);
                pc.look(1_000, &calm_reading(20.0), &procs);
                at.extend(pc.e.act.undone.iter().skip(at.len()).map(|u| (u.0, s)).collect::<Vec<_>>());
            }
            assert_eq!(at.iter().map(|x| x.0).collect::<HashSet<_>>(), [2000, 2001, 2002].into(), "{running:?}");
            assert!(at.iter().all(|x| if running.is_empty() { x.1 <= 1 } else { x.1 == crate::engine::REPLAY_WAIT_SECS }), "{running:?}: {at:?}");
            // a forced try, at a stop, waits too
            assert!(pc.e.refused().is_empty() && !pc.e.waits(start + 30));
        }
    }
    /// A program without a row that Windows refuses, or that is in front, is no program to forget.
    #[test]
    fn a_program_left_without_a_row_is_put_back_in_front_too_and_after_a_refusal() {
        let procs = evening(20.0, false);
        let mut pc = Pc::new();
        (pc.front, pc.c.orphans) = (3000, vec![(3000, FT + 3000)]);
        pc.look(1_000, &calm_reading(20.0), &procs);
        assert!(pc.e.act.undone.iter().any(|u| u.0 == 3000) && pc.c.orphans.is_empty(), "the app in front first of all");
        let mut pc = Pc::new();
        (pc.e.act.fail, pc.c.orphans) = (true, vec![(3000, FT + 3000)]);
        pc.run(50, &calm_reading(20.0), &procs);
        assert_eq!(pc.e.drain().len(), 1, "one row, not one a second");
        pc.e.act.fail = false;
        pc.run(70, &calm_reading(20.0), &procs);
        assert!(pc.e.act.undone.iter().any(|u| u.0 == 3000) && pc.c.orphans.is_empty());
    }
    /// A program slowed by us that cannot be given back yet goes on starting others: each of them is given back too, whatever
    /// held it up (an anti-cheat at the start of the engine, a refused undo, a refused change) and whenever it started.
    #[test]
    fn what_a_program_starts_that_could_not_be_given_back_yet_is_given_back_too() {
        let base = evening(20.0, false);
        let born = |pc: &Pc| (T0 + pc.ms / 1000 + 11_644_473_600) * 10_000_000;
        let row = |id: u64, kind: &str, pid: u32, of: Option<u64>, before: &str| -> Entry {
            serde_json::from_value(serde_json::json!({"id": id, "ts": T0 + 900, "kind": kind, "feature": CALM, "pid": pid, "exe": "msedge.exe", "action": {"restrain": "calm"}, "reason": "r", "before": before, "undo_of": of, "created": FT + pid as u64})).unwrap()
        };
        let low = (0x4000, 2, CALM_MEMORY);
        // (left by the engine before: an open row, a refused one, none; an anti-cheat runs; the child starts after so many seconds)
        for left in 0..3 {
            for ac in [true, false] {
                for at in [0u64, 1, 5, 9, 12] {
                    let mut pc = Pc::new();
                    let mut procs = base.clone();
                    pc.prio.insert(2000, low);
                    let journal = match left {
                        0 => vec![row(1, "live", 2000, None, "0x20,2")],
                        1 => vec![row(1, "live", 2000, None, "0x20,2"), row(2, crate::shadow::UNRESTORABLE, 2000, Some(1), "0x20,2")],
                        _ => vec![],
                    };
                    let start = T0 + pc.ms / 1000;
                    let running: &[String] = if ac { &["vgk".to_string()] } else { &[] };
                    let (_, mut pending, _) = crate::engine::startup_replay(&mut pc.e, &journal, &["vgk".into()], running, &Default::default(), start, |_, _| {});
                    pc.c.take_over(&pc.e, if left == 2 { vec![(2000, FT + 2000)] } else { vec![] });
                    let mut slow_parent = true;
                    for s in 0..40 {
                        slow_parent &= !pc.e.act.undone.iter().any(|u| u.0 == 2000);
                        if s == at && slow_parent {
                            procs.push(P { created: born(&pc), ..p(8000, 2000, "msedge.exe") });
                            pc.prio.insert(8000, low);
                        }
                        // (the first look comes late: the replay may be over by then)
                        if s >= 3 {
                            crate::engine::deferred_replay(&mut pc.e, &mut pending, start + s);
                            pc.look(1_000, &calm_reading(20.0), &procs);
                        } else {
                            pc.ms += 1_000;
                        }
                    }
                    let child = procs.iter().any(|x| x.pid == 8000);
                    assert_eq!(pc.e.act.undone.iter().filter(|u| u.0 == 8000 && u.2 == "0x20,2").count(), child as usize, "left {left}, anti-cheat {ac}, at {at}");
                    assert!(pc.slowed().is_empty() && !pc.c.slows() && !pc.c.waits(), "left {left}, anti-cheat {ac}, at {at}");
                }
            }
        }
        // the undo is refused for a while, and the change of a child too: a child of a High program goes to normal, not to High
        for (own, to) in [("0x80,2", "0x20,2"), ("0x20,2", "0x20,2"), ("0x4000,2", "0x4000,2")] {
            for refused_child in [false, true] {
                let mut pc = Pc::new();
                let mut procs = evening(92.0, false);
                pc.e.act.before = Some(own.into());
                pc.run(6, &calm_reading(100.0), &procs);
                assert!(pc.slowed().contains(&2000));
                pc.prio = pc.slowed().iter().map(|x| (*x, low)).collect();
                (pc.e.act.fail_undo, pc.e.act.fail) = (true, refused_child);
                pc.run(90, &calm_reading(20.0), &procs);
                procs.push(P { created: born(&pc), ..p(8000, 2000, "ui32.exe") });
                pc.prio.insert(8000, low);
                pc.e.drain();
                pc.run(100, &calm_reading(20.0), &procs);
                assert!(pc.c.slows() && pc.e.drain().len() <= 4, "a row a minute at most");
                (pc.e.act.fail_undo, pc.e.act.fail) = (false, false);
                // the parent is given back at the first look after, the child of it may start in that very moment
                pc.look(1_000, &calm_reading(20.0), &procs);
                procs.push(P { created: born(&pc), ..p(8001, 2000, "ui32.exe") });
                pc.prio.insert(8001, low);
                pc.run(130, &calm_reading(20.0), &procs);
                for x in [8000, 8001] {
                    assert!(pc.e.act.undone.iter().any(|u| u.0 == x && u.2 == if x == 8000 { to } else { u.2.as_str() }), "{x} {own} {refused_child}: {:?}", pc.e.act.undone.iter().filter(|u| u.0 == x).collect::<Vec<_>>());
                }
                assert!(pc.slowed().is_empty() && pc.e.refused().is_empty() && !pc.c.slows());
            }
        }
    }
    /// Other parts change the parent too, before the choke or after it: what the program had before the first of them is its
    /// own. And until the child has its row, the parts that ask `unsettled` (rules, low priority for jobs) keep off it.
    #[test]
    fn a_child_gets_the_value_from_before_every_change_of_ours_on_its_parent() {
        let low = (0x4000, 2, CALM_MEMORY);
        let light = || Action::Restrain(crate::safety::Restraint::Light);
        let up = || Action::Priority(crate::safety::Priority::AboveNormal);
        for (what, first, own, want) in [("learner", light(), "0x20,2", "0x20,2"), ("learner", light(), "0x4000,1", "0x4000,1"), ("rules", up(), "0x20", "0x20,2"), ("rules", up(), "0x4000", "0x4000,2"), ("rules", up(), "0x80", "0x20,2")] {
            for refused in [false, true] {
                let mut pc = Pc::new();
                let mut procs = evening(92.0, false);
                pc.e.act.before = Some(own.into());
                let t = Target { pid: 2000, exe: "msedge.exe".into(), same_user: true, writable: true, created: FT + 2000, ..Default::default() };
                assert_eq!(pc.e.act(Mode::Live, what, &t, first.clone(), "before the choke", &[], T0).kind, "live");
                // (the choke finds what the first one had set)
                pc.e.act.before = Some("0x4000,2".into());
                pc.run(6, &calm_reading(100.0), &procs);
                assert!(pc.slowed().contains(&2000));
                pc.prio = pc.slowed().iter().map(|x| (*x, low)).collect();
                let born = (T0 + pc.ms / 1000 + 11_644_473_600) * 10_000_000;
                procs.push(P { created: born, ..p(8000, 2000, "tool.exe") });
                pc.prio.insert(8000, low);
                let prio = pc.prio.clone();
                assert!(pc.c.unsettled(&(8000, born), &|x| prio.get(&x).copied()), "nothing else may change it yet");
                pc.e.act.fail = refused;
                pc.look(1_000, &calm_reading(100.0), &procs);
                assert_eq!(pc.c.unsettled(&(8000, born), &|x| prio.get(&x).copied()), refused, "{what} {own}");
                pc.e.act.fail = false;
                // (tried again a minute later)
                for _ in 0..70 {
                    if !pc.e.open().iter().any(|e| e.pid == 8000) {
                        pc.look(1_000, &calm_reading(100.0), &procs);
                    }
                }
                assert_eq!(pc.e.open().iter().find(|e| e.pid == 8000 && e.feature == CALM).map(|e| e.before.as_str()), Some(want), "{what} {own} {refused}");
                assert!(!pc.c.unsettled(&(8000, born), &|x| prio.get(&x).copied()));
                // a rule that acts now stands on that row, and goes with it when it is given back
                let kid = Target { pid: 8000, exe: "tool.exe".into(), created: born, ..t.clone() };
                assert_eq!(pc.e.act(Mode::Live, "rules", &kid, up(), "rule", &[], T0 + pc.ms / 1000).kind, "live");
                let disk = Action::IoPriority(crate::safety::IoPriority::Low);
                assert!(waits_for_its_row(&disk) && waits_for_its_row(&up()) && !waits_for_its_row(&Action::CpuSets(vec![1])));
                assert_eq!(pc.e.act(Mode::Live, "rules", &kid, disk.clone(), "rule", &[], T0 + pc.ms / 1000).kind, "live");
                pc.run(1300, &calm_reading(20.0), &procs);
                assert!(pc.e.act.undone.iter().any(|u| u.0 == 8000 && u.1 == disk), "on top of the row it goes with it, so the loop applies the rule again");
                assert_eq!(pc.e.act.undone.iter().rfind(|u| u.0 == 8000).map(|u| u.2.as_str()), Some(want), "{what} {own} {refused}");
            }
        }
        // one that was there before anything was slowed and has these values by itself is no business of ours
        let mut pc = Pc::new();
        pc.run(6, &calm_reading(100.0), &evening(92.0, false));
        assert!(!pc.c.unsettled(&(4321, FT), &|_| Some(low)));
    }
    /// The PC goes on choking meanwhile: a program that runs slowed by us already is never slowed with that value as its own.
    #[test]
    fn a_slowed_value_is_never_taken_for_the_programs_own_while_the_choke_goes_on() {
        let low = (0x4000, 2, CALM_MEMORY);
        let born = |pc: &Pc| (T0 + pc.ms / 1000 + 11_644_473_600) * 10_000_000;
        // what Windows says a program runs at follows what was done to it
        fn step(pc: &mut Pc, r: &Reading, procs: &[P], seen: &mut (usize, usize)) {
            // (the replay before this look)
            for u in pc.e.act.undone.iter().skip(seen.1).filter(|u| matches!(u.1, Action::Restrain(_))) {
                pc.prio.insert(u.0, (0x20, 2, 5));
            }
            seen.1 = pc.e.act.undone.len();
            let marks: HashSet<u32> = pc.prio.iter().filter(|x| inherited(*x.1)).map(|x| *x.0).collect();
            // (the fake reads one value for all, so the test looks at who was chosen)
            pc.look(1_000, r, procs);
            for (pid, a) in pc.e.act.applied.iter().skip(seen.0).filter(|a| matches!(a.1, Action::Restrain(_))) {
                let row = pc.e.open().iter().chain(pc.e.refused()).rfind(|e| e.pid == *pid && e.action == *a);
                // (one that was given back at this look runs at its own values again)
                let given = pc.e.act.undone[seen.1..].iter().any(|u| u.0 == *pid);
                assert!(given || !marks.contains(pid) || row.is_none_or(|e| e.reason.starts_with("started by") || e.reason.starts_with("left slowed")), "{pid} was chosen while it ran slowed: {row:?}");
            }
            for (pid, a) in pc.e.act.applied.iter().skip(seen.0) {
                if matches!(a, Action::Restrain(_)) {
                    pc.prio.insert(*pid, (0x4000, 2, CALM_MEMORY));
                }
            }
            for u in pc.e.act.undone.iter().skip(seen.1).filter(|u| matches!(u.1, Action::Restrain(_))) {
                if !pc.e.open().iter().any(|e| e.pid == u.0) {
                    pc.prio.insert(u.0, (0x20, 2, 5));
                }
            }
            *seen = (pc.e.act.applied.len(), pc.e.act.undone.len());
        }
        let row: Entry = serde_json::from_value(serde_json::json!({"id": 1, "ts": T0 + 900, "kind": "live", "feature": CALM, "pid": 2000, "exe": "msedge.exe", "action": {"restrain": "calm"}, "reason": "r", "before": "0x20,2", "created": FT + 2000})).unwrap();
        let (full, room) = (calm_reading(100.0), calm_reading(20.0));
        for (cpu, at, orphan) in [20.0, 60.0].into_iter().flat_map(|c| [0u64, 1, 3, 5, 8, 9, 10, 11].map(|a| (c, a, false))).chain([(20.0, 0, true), (60.0, 0, true)]) {
            let mut pc = Pc::new();
            let mut procs = evening(92.0, false);
            // (the ids of this engine come after those in the log)
            pc.e = Enforcer::new(FakeActuator { before: Some("0x20,2".into()), ..Default::default() }, 10);
            pc.prio.insert(2000, low);
            let kid = P { created: born(&pc), cpu, ..p(8000, 2000, "msedge.exe") };
            let start = T0 + pc.ms / 1000;
            let (_, mut pending, _) = crate::engine::startup_replay(&mut pc.e, std::slice::from_ref(&row), &["vgk".into()], &["vgk".into()], &Default::default(), start, |_, _| {});
            pc.c.take_over(&pc.e, if orphan { vec![(8000, kid.created)] } else { vec![] });
            let mut seen = (0, 0);
            for s in 0..200 {
                if s == at {
                    procs.push(P { created: if orphan { kid.created } else { born(&pc) }, ..kid.clone() });
                    if pc.prio.get(&2000) == Some(&low) {
                        pc.prio.insert(8000, low);
                    }
                }
                crate::engine::deferred_replay(&mut pc.e, &mut pending, start + s);
                step(&mut pc, if s < 60 { &full } else { &room }, &procs, &mut seen);
            }
            assert!(!inherited(pc.prio[&8000]) && pc.slowed().is_empty() && !pc.c.slows(), "cpu {cpu}, at {at}, without a row {orphan}");
        }
        // Windows refuses the change for 3 s, and the program gets busy before it is tried again
        for busy_after in [5u64, 20, 40, 59, 61, 90] {
            let mut pc = Pc::new();
            let mut procs = evening(92.0, false);
            let mut seen = (0, 0);
            (0..6).for_each(|_| step(&mut pc, &full, &procs, &mut seen));
            assert!(pc.slowed().contains(&2000));
            procs.push(P { created: born(&pc), cpu: 0.0, ..p(8000, 2000, "msedge.exe") });
            pc.prio.insert(8000, low);
            for s in 0..400 {
                pc.e.act.fail = s < 3;
                if s == busy_after {
                    procs.last_mut().unwrap().cpu = 40.0;
                }
                step(&mut pc, if s < 200 { &full } else { &room }, &procs, &mut seen);
            }
            assert!(!inherited(pc.prio[&8000]) && pc.slowed().is_empty() && !pc.c.slows() && pc.c.late.is_empty(), "busy after {busy_after}");
        }
    }
    #[test]
    fn slowing_for_a_game_counts_as_acted_and_as_no_choke() {
        let mut pc = Pc::new();
        (pc.games, pc.front) = (vec![5000], 5000);
        pc.run(60, &calm_reading(40.0), &evening(30.0, false));
        let day = crate::util::local_day_string(T0);
        let g = pc.c.game_now().cloned().unwrap();
        assert!(g.game() && !g.calmed.is_empty() && g.words == "notes.exe runs and goes first", "{g:?}");
        let t = today(std::slice::from_ref(&g), &day);
        assert_eq!((&t["times"], &t["acted"], &t["games"]), (&0.into(), &0.into(), &1.into()));
        assert_eq!((g.already, g.store()), (false, "covers"));
        // it chokes while the game runs, and the apps are slowed already: still one act, and no delay of its own
        pc.late = Some(93.0);
        pc.run(20, &calm_reading(97.0), &evening(30.0, false));
        pc.late = Some(0.5);
        pc.run(30, &calm_reading(40.0), &evening(30.0, false));
        let c = pc.c.ended.remove(0);
        assert!(c.already && c.late_before.is_none() && c.late_after.is_none() && !c.calmed.is_empty(), "{c:?}");
        let t = today(&[g.clone(), c], &day);
        assert_eq!((&t["times"], &t["acted"], &t["already"], &t["nothing"], &t["games"]), (&1.into(), &0.into(), &1.into(), &0.into(), &1.into()));
        // the other way round: it chokes first, a game starts meanwhile
        let mut q = Pc::new();
        q.front = 5000;
        q.run(10, &calm_reading(97.0), &evening(30.0, false));
        q.games = vec![5000];
        q.run(40, &calm_reading(40.0), &evening(30.0, false));
        let all: Vec<Episode> = q.c.ended.iter().chain(q.c.game_now()).cloned().collect();
        let t = today(&all, &day);
        assert_eq!((all.len(), &t["acted"], &t["games"]), (2, &1.into(), &0.into()), "{all:?}");
        // every program of the apps is replaced after the choke: the same game, the same act
        q.run(40, &calm_reading(40.0), &evening(30.0, false).into_iter().map(|p| if (2000..5000).contains(&p.pid) { P { pid: p.pid + 10_000, ppid: if p.ppid >= 2000 && p.ppid < 5000 { p.ppid + 10_000 } else { p.ppid }, created: p.created + 10_000, ..p } } else { p }).collect::<Vec<_>>());
        assert!(q.slowed().iter().any(|p| *p > 10_000) && q.c.game_now().is_some_and(|g| g.already), "{:?}", q.c.game_now());
        pc.games.clear();
        pc.run(30, &calm_reading(40.0), &evening(30.0, false));
        assert!(pc.c.game_now().is_none() && pc.c.ended.len() == 1 && pc.c.ended[0].game());
    }

    /// The record of an overload goes on for a while with the worst of it; what presses now is of the last look alone.
    #[test]
    fn what_presses_now_is_of_the_last_look() {
        let (cfg, mut d, mut ms) = (PressureCfg::default(), Detector::default(), 1_000_000);
        let mut look = |r: &Reading, n: u64| {
            for _ in 0..n {
                ms += 1_000;
                d.note(&cfg, 85.0, r, ms);
            }
            (d.active(), d.pressing(), d.words())
        };
        let waits = Reading { late_ms: Some(500.0), late_now: Some(500.0), ..calm_reading(43.0) };
        look(&calm_reading(100.0), 6);
        assert_eq!(look(&calm_reading(26.0), 1), (vec![Kind::Cpu], vec![], "the CPU is full (100%)".into()), "on record still, and nothing presses");
        look(&calm_reading(100.0), 1);
        assert_eq!(look(&waits, 1).1, Vec::<&str>::new(), "the late turns are still those of the full CPU");
        assert_eq!(look(&waits, 5).1, ["waits"]);
        assert_eq!(look(&stuck(), 4).1, ["disk", "memory"], "a stuck disk, and pages read back");
        let (on, now, _) = look(&calm_reading(20.0), 1);
        assert_eq!((on, now), (KINDS.to_vec(), vec![]), "all quiet, all on record");
    }

    /// 0.3.0's own rule on the same evening: one process at 10% or more. (src/governor.rs Restrainer, unchanged.)
    #[test]
    fn the_evening_of_23_december_acts_within_5_s_and_the_old_rule_does_not() {
        let (busy, disk) = (evening(92.0, false), evening(6.0, true));
        let mut old = crate::governor::Restrainer::default();
        for i in 0..1_440 {
            let (total, procs) = if i < 1_400 { (100.0, &busy) } else { (9.0, &disk) };
            let per: Vec<(u32, f64)> = procs.iter().map(|x| (x.pid, x.cpu)).collect();
            assert!(old.update(&Default::default(), total, &per, i).0.is_empty(), "0.3.0 calms nothing");
        }
        // 18:43: the CPU full by many small ones
        let mut pc = Pc::new();
        pc.run(20, &calm_reading(40.0), &busy);
        assert!(pc.slowed().is_empty());
        let from = pc.ms;
        while pc.slowed().is_empty() {
            pc.look(1_000, &calm_reading(100.0), &busy);
            assert!(pc.ms - from <= 5_000, "a full CPU: nothing after 5 s");
        }
        let s = pc.slowed();
        assert!((0..24).all(|i| s.contains(&(2000 + i)) && s.contains(&(3000 + i))) && (0..12).all(|i| s.contains(&(4000 + i)) && s.contains(&(4100 + i))), "each app as a whole: {s:?}");
        assert!(s.iter().all(|x| *x >= 2000 && *x != 5000), "never the app in front, what it started, a service, or an idle program: {s:?}");
        let why = &pc.e.open()[0].reason;
        assert!(why.contains("the CPU is full (100%)") && why.contains("processes)"), "{why}");
        // a moment under the limit is no other story: the worst is told
        pc.look(1_000, &calm_reading(71.0), &busy);
        assert_eq!(pc.c.det.words(), "the CPU is full (100%)");
        // it lasts: nothing more is written while nothing changes
        let n = pc.e.open().len();
        pc.run(120, &calm_reading(100.0), &busy);
        assert_eq!(pc.e.open().len(), n);
        pc.run(30, &calm_reading(30.0), &busy);
        assert!(pc.slowed().is_empty(), "undone when it is over");
        // 19:06:39: the disk stuck, CPU 9%
        let from = pc.ms;
        while pc.slowed().is_empty() {
            pc.look(1_000, &stuck(), &disk);
            assert!(pc.ms - from <= 5_000, "a stuck disk: nothing after 5 s");
        }
        assert!(pc.slowed().contains(&4000) && pc.slowed().contains(&2000), "the scripts that write and the browser that pages");
        assert!(pc.e.open().iter().all(|e| e.reason.contains("109 requests waiting")));
        pc.run(20, &stuck(), &disk);
        pc.run(120, &calm_reading(20.0), &disk);
        assert!(pc.e.open().is_empty() && pc.e.act.applied.len() == pc.e.act.undone.len(), "all put back");
        assert_eq!(pc.c.ended.len(), 2, "two times it choked, both told");
        assert!(pc.c.ended[1].words.contains("disk") && pc.c.ended[1].nothing.is_empty() && !pc.c.ended[1].calmed.is_empty());
    }

    #[test]
    fn a_game_start_with_16_gb_taken_is_covered_within_5_s_and_undone_after() {
        // 1.6 GB free, CPU 45%, no paging yet: nothing chokes, and 0.3.0 did nothing for 3.5 hours
        let mut procs = evening(30.0, false);
        procs.push(p(6000, 1000, "launcher.exe"));
        // the shop that started another game, with its helper: a game inherits what its starter has
        procs.push(P { cpu: 4.0, ..p(6100, 1000, "steam.exe") });
        procs.push(P { cpu: 4.0, ..p(6101, 6100, "steamwebhelper.exe") });
        procs.push(P { cpu: 25.0, mem_mb: 6_000.0, ..p(6001, 6000, "PathOfExile.exe") });
        let r = Reading { free_mb: Some(1_640.0), ..calm_reading(45.0) };
        let mut old = crate::governor::Restrainer::default();
        for i in 0..600 {
            assert!(old.update(&Default::default(), 45.0, &procs.iter().map(|x| (x.pid, x.cpu)).collect::<Vec<_>>(), i).0.is_empty());
        }
        let mut pc = Pc::new();
        pc.run(10, &r, &procs);
        assert!(pc.slowed().is_empty());
        (pc.games, pc.front) = (vec![6001], 6001);
        pc.look(2_000, &r, &procs);
        let s = pc.slowed();
        assert!(s.contains(&2000) && s.contains(&4000) && s.contains(&3000), "{s:?}");
        assert!(![6000, 6001, 6100, 6101].iter().any(|x| s.contains(x)), "never the game, nor what started it, nor a program that starts games");
        assert!(!s.contains(&1100), "the app that was in front a moment ago is left alone for now");
        assert!(pc.c.now_ep.is_none() && !pc.c.for_game.is_empty(), "no choke is claimed");
        assert!(pc.e.open()[0].reason.starts_with("PathOfExile.exe runs and goes first"), "{}", pc.e.open()[0].reason);
        // a loading screen without 3D ends nothing
        pc.games.clear();
        pc.run(15, &r, &procs);
        assert!(!pc.slowed().is_empty());
        pc.games = vec![6001];
        pc.run(3_600, &r, &procs);
        procs.retain(|x| x.pid != 6001);
        (pc.games, pc.front) = (vec![], 1100);
        pc.run(40, &r, &procs);
        assert!(pc.e.open().is_empty(), "undone after the game");
        // switched off
        let mut pc = Pc::new();
        (pc.cfg.games, pc.games) = (false, vec![6001]);
        pc.run(10, &r, &procs);
        assert!(pc.e.open().is_empty());
    }

    #[test]
    fn a_full_pc_without_paging_and_a_fast_copy_do_nothing() {
        let procs = evening(20.0, true);
        let mut pc = Pc::new();
        // 97% of RAM in use, nothing read back
        pc.run(60, &Reading { free_mb: Some(900.0), pageins: Some(40.0), ..calm_reading(30.0) }, &procs);
        // programs starting: paging with RAM to spare
        pc.run(60, &Reading { free_mb: Some(12_000.0), pageins: Some(9_000.0), ..calm_reading(30.0) }, &procs);
        // a copy at full speed: 32 waiting, each served in 9 ms
        pc.run(60, &Reading { disk: Some(DiskNow { name: "0 C:".into(), ms: 9.0, queue: 32.0, per_sec: 3_400.0 }), ..calm_reading(35.0) }, &procs);
        // a big slow write now and then, one at a time: long, but nothing queues
        pc.run(60, &Reading { disk: Some(DiskNow { name: "0 C:".into(), ms: 60.0, queue: 1.0, per_sec: 20.0 }), ..calm_reading(35.0) }, &procs);
        // one busy second is a program opening
        for _ in 0..20 {
            pc.look(1_000, &calm_reading(100.0), &procs);
            pc.run(7, &calm_reading(30.0), &procs);
        }
        assert!(pc.e.drain().is_empty() && pc.c.ended.is_empty() && pc.c.now_ep.is_none());
        // unread counters are no pressure
        pc.run(60, &Reading { disk: None, pageins: None, free_mb: Some(300.0), ..calm_reading(30.0) }, &procs);
        assert!(pc.e.drain().is_empty());
    }

    #[test]
    fn on_and_off_and_uneven_steps_neither_flap_nor_miss() {
        let procs = evening(6.0, true);
        let mut pc = Pc::new();
        // stuck every other second, for two minutes: one stretch
        for i in 0..120 {
            pc.look(1_000, &if i % 2 == 0 { stuck() } else { calm_reading(9.0) }, &procs);
        }
        let live = pc.e.drain().iter().filter(|e| e.kind == "undo").count();
        assert!(!pc.slowed().is_empty() && live == 0, "no flapping: {live} undone in between");
        // looks 0.7, 3 and 4 s apart
        for steps in [[700u64, 700, 700], [3_000, 3_000, 2_000], [4_000, 700, 3_000]] {
            let mut pc = Pc::new();
            pc.run(5, &calm_reading(9.0), &procs);
            for s in steps {
                pc.look(s, &stuck(), &procs);
            }
            assert!(!pc.slowed().is_empty(), "{steps:?}");
        }
        // the PC sleeps for an hour in the middle: old readings start nothing, and the end needs its quiet time again
        let mut pc = Pc::new();
        pc.look(1_000, &stuck(), &procs);
        pc.look(3_600_000, &stuck(), &procs);
        assert!(pc.slowed().is_empty(), "one look before and one after a gap are no stretch");
        pc.look(1_000, &stuck(), &procs);
        assert!(!pc.slowed().is_empty());
        pc.look(3_600_000, &calm_reading(5.0), &procs);
        assert!(!pc.slowed().is_empty(), "one fine look after a gap ends nothing");
        pc.run(12, &calm_reading(5.0), &procs);
        assert!(pc.slowed().is_empty());
        // back within a minute: twice the quiet time is asked
        pc.run(3, &stuck(), &procs);
        assert!(!pc.slowed().is_empty());
        pc.run(14, &calm_reading(5.0), &procs);
        assert!(!pc.slowed().is_empty());
        pc.run(10, &calm_reading(5.0), &procs);
        assert!(pc.slowed().is_empty());
    }

    #[test]
    fn the_front_app_its_family_sound_and_the_desktop() {
        let mut procs = evening(92.0, false);
        // the browser in front, by one of its child processes; another program of the same name elsewhere
        procs.push(P { cpu: 2.0, ..p(7000, 9_999, "msedge.exe") });
        let mut pc = Pc::new();
        pc.front = 2005;
        pc.run(6, &calm_reading(100.0), &procs);
        assert!(!pc.slowed().is_empty() && !pc.slowed().iter().any(|x| (2000..2100).contains(x) || *x == 7000), "{:?}", pc.slowed());
        // the other browser starts to play: put back at once, whole
        pc.sound = [3007].into();
        pc.look(1_000, &calm_reading(100.0), &procs);
        assert!(!pc.slowed().iter().any(|x| (3000..3100).contains(x)));
        assert!(pc.slowed().contains(&4000));
        // a script comes to the front: put back at the next look
        pc.front = 4100;
        pc.look(1_000, &calm_reading(100.0), &procs);
        assert!(!pc.slowed().contains(&4100) && !pc.slowed().contains(&4000));
        // a click on the desktop: the app before it keeps its cover for a while, and the desktop covers nobody else
        pc.front = 1000;
        pc.sound.clear();
        pc.run(20, &calm_reading(100.0), &procs);
        assert!(!pc.slowed().contains(&4100) && pc.slowed().contains(&3000) && !pc.slowed().contains(&1000));
        pc.run(31, &calm_reading(100.0), &procs);
        assert!(pc.slowed().contains(&4100), "after that it is a background app like any other");
        // everything comes from the app in front: nothing is done, and the reason is told
        let mut pc = Pc::new();
        let only: Vec<P> = evening(0.0, false).into_iter().map(|mut x| { if x.pid == 1101 { x.cpu = 90.0 } x }).collect();
        pc.run(10, &calm_reading(100.0), &only);
        assert!(pc.e.drain().is_empty());
        let ep = pc.c.now_ep.clone().unwrap();
        assert!(ep.nothing.contains("claude.exe in front"), "{ep:?}");
        // switched off: told too
        let mut pc = Pc::new();
        pc.on = false;
        pc.run(10, &calm_reading(100.0), &procs);
        assert!(pc.e.drain().is_empty() && pc.c.now_ep.as_ref().unwrap().nothing.contains("switched off"));
    }

    #[test]
    fn switching_off_undoes_and_a_refusal_is_not_repeated() {
        let procs = evening(92.0, false);
        let mut pc = Pc::new();
        pc.run(6, &calm_reading(100.0), &procs);
        assert!(!pc.slowed().is_empty());
        pc.on = false;
        pc.look(1_000, &calm_reading(100.0), &procs);
        assert!(pc.e.open().is_empty());
        let mut pc = Pc::new();
        pc.e.act.fail = true;
        pc.run(600, &calm_reading(100.0), &procs);
        let rows = pc.e.drain();
        let per = rows.iter().filter(|e| e.pid == 3000).count();
        assert!((1..=2).contains(&per), "{per} rows for one refusing program in 10 minutes");
        assert!(pc.c.now_ep.as_ref().unwrap().nothing.contains("may not be changed"));
    }

    #[test]
    fn what_a_calmed_program_starts_is_put_back_too() {
        let mut procs = evening(92.0, false);
        let mut pc = Pc::new();
        pc.run(6, &calm_reading(100.0), &procs);
        let born = |s: u64| (T0 + s + 11_644_473_600) * 10_000_000;
        let now = pc.ms / 1000;
        // one that took over the slow start, one that set its own priority, one nobody slowed
        procs.push(P { created: born(now), ..p(8000, 4000, "git.exe") });
        procs.push(P { created: born(now), ..p(8001, 4000, "own.exe") });
        pc.prio.insert(8000, (0x4000, 2, CALM_MEMORY));
        pc.prio.insert(8001, (0x4000, 2, 5));
        pc.look(1_000, &calm_reading(100.0), &procs);
        let row = pc.e.open().iter().find(|e| e.pid == 8000).expect("it has its own row").clone();
        assert_eq!(row.before, "0x20,2", "its undo value is what its parent had, not the slowed one");
        assert!(!pc.slowed().contains(&8001));
        // a busy one of an app that chokes the PC is no new culprit: what it was started with is not taken for its own
        procs.push(P { created: born(pc.ms / 1000), cpu: 9.0, mem_mb: 200.0, ..p(8004, 4000, "node.exe") });
        pc.prio.insert(8004, (0x4000, 2, CALM_MEMORY));
        let was = pc.e.act.before.replace("0x4000,1".into());
        pc.look(1_000, &calm_reading(100.0), &procs);
        pc.e.act.before = was;
        assert_eq!(pc.e.open().iter().find(|e| e.pid == 8004).expect("a row").before, "0x20,2");
        pc.run(12, &calm_reading(20.0), &procs);
        assert!(pc.e.open().is_empty() && pc.e.act.undone.iter().any(|u| u.0 == 8000 && u.2 == "0x20,2"));
        // started in the very moment of the undo
        procs.push(P { created: born(pc.ms / 1000), ..p(8002, 4000, "tar.exe") });
        pc.prio.insert(8002, (0x4000, 2, CALM_MEMORY));
        pc.look(1_000, &calm_reading(20.0), &procs);
        assert!(pc.e.act.undone.iter().any(|u| u.0 == 8002) && pc.e.open().is_empty());
        // a crash: the rows are replayed, and a child without a row is found by its mark
        let mut pc = Pc::new();
        pc.run(6, &calm_reading(100.0), &procs);
        let journal: Vec<Entry> = pc.e.drain();
        procs.push(P { created: born(pc.ms / 1000), ..p(8003, 4000, "py.exe") });
        let prio = |x: u32| Some(if x == 8003 || x == 4000 { (0x4000, 2, CALM_MEMORY) } else { (0x20, 2, 5) });
        let left = left_slowed(&procs, &journal, &prio);
        assert_eq!(left.iter().map(|x| x.0).collect::<Vec<_>>(), vec![8003]);
        let mut next = Pc::new();
        next.e.replay(&journal, T0);
        assert!(next.e.open().is_empty() && next.e.act.undone.len() == journal.len());
        next.c.orphans = left;
        next.look(1_000, &calm_reading(20.0), &procs);
        assert!(next.c.orphans.is_empty() && next.e.act.undone.last().unwrap().0 == 8003 && next.e.open().is_empty());
        // ...and one that 0.4.0 left, which lowered the disk priority too
        for old in [(0x4000, 1, 2), (0x40, 0, 2)] {
            let mark = |x: u32| Some(if x == 8003 { old } else { (0x20, 2, 5) });
            assert_eq!(left_slowed(&procs, &journal, &mark).len(), 1, "{old:?}");
            // a scheduled task has the same values: not below a calmed app, or below another program with its old id
            let mut other = procs.clone();
            other.iter_mut().find(|p| p.pid == 8003).unwrap().ppid = 1;
            assert!(left_slowed(&other, &journal, &mark).is_empty(), "{old:?} of a scheduled task");
            let mut boot = procs.clone();
            boot.iter_mut().filter(|p| p.pid == 4000).for_each(|p| p.created += 1);
            assert!(left_slowed(&boot, &journal, &mark).is_empty(), "{old:?} after a restart of the PC");
        }
        assert!(left_slowed(&procs, &[], &prio).is_empty(), "nothing was slowed: nothing is touched");
    }

    /// The lines an engine would have stored, as it stores them.
    type Lines = std::rc::Rc<std::cell::RefCell<Vec<String>>>;
    fn journaled(pc: &mut Pc) -> Lines {
        let l: Lines = Default::default();
        let (a, b) = (l.clone(), l.clone());
        pc.e.j.sink = Some(Box::new(move |e| Ok(a.borrow_mut().push(serde_json::to_string(e).unwrap()))));
        pc.e.j.many = Some(Box::new(move |m| Ok(b.borrow_mut().push(serde_json::to_string(m).unwrap()))));
        l
    }
    fn keep(pc: &mut Pc, to: &mut Vec<String>) {
        to.extend(pc.c.notes(T0 + pc.ms / 1000).into_iter().map(|x| x.1.to_string()));
        pc.c.ended.clear();
    }
    /// The laptop of 28 December: it choked for hours. It is on record from its first moment, as one, and a version from
    /// before this one leaves the lines of a running one out instead of counting each.
    #[test]
    fn an_overload_that_lasts_for_hours_is_one_record_while_it_runs() {
        let procs = evening(92.0, false);
        let (mut pc, mut store) = (Pc::new(), Vec::new());
        let look = |pc: &mut Pc, secs: u64, cpu: f64, store: &mut Vec<String>| for _ in 0..secs / 5 {
            pc.look(5_000, &calm_reading(cpu), &procs);
            keep(pc, store);
        };
        look(&mut pc, 20, 100.0, &mut store);
        let began = Episode::read(&store);
        assert!(began.len() == 1 && !began[0].calmed.is_empty(), "on record within seconds: {store:?}");
        look(&mut pc, 3 * 3_600, 100.0, &mut store);
        let runs = Episode::read(&store);
        let now = T0 + pc.ms / 1000;
        assert_eq!((runs.len(), runs[0].ts), (1, began[0].ts));
        assert!(runs[0].cut && now - runs[0].end <= 60, "after a crash now: known up to the last minute");
        assert!((150..200).contains(&store.len()), "a line a minute: {}", store.len());
        assert!(store.iter().all(|l| serde_json::from_str::<Episode>(l).is_err()), "no end yet: 0.4.13 reads none of these");
        let t = today(&whole(&runs, pc.c.now_ep.iter()), &crate::util::local_day_string(now));
        assert_eq!((&t["times"], &t["acted"]), (&1.into(), &1.into()));
        // it ends: the one record has its end
        look(&mut pc, 120, 10.0, &mut store);
        let all = Episode::read(&store);
        assert!(all.len() == 1 && !all[0].cut && all[0].end > runs[0].end && pc.c.now_ep.is_none());
        assert_eq!(store.iter().filter(|l| serde_json::from_str::<Episode>(l).is_ok()).count(), 1);
        // it came again after that: two
        look(&mut pc, 600, 10.0, &mut store);
        look(&mut pc, 60, 100.0, &mut store);
        assert_eq!(Episode::read(&store).len(), 2);
    }
    /// The engine ends in the middle, by a crash or a stop: the next one goes on with the same overload. After a longer
    /// time, or when nothing chokes any more, it stays what it was.
    #[test]
    fn a_restart_in_the_middle_counts_one_overload() {
        let procs = evening(92.0, false);
        let run = |stop: bool, away: u64, fine: u64, full: bool| {
            let (mut pc, mut store) = (Pc::new(), Vec::new());
            for _ in 0..300 {
                pc.look(1_000, &calm_reading(100.0), &procs);
                keep(&mut pc, &mut store);
            }
            let slowed = pc.c.now_ep.as_ref().unwrap().slowed;
            assert_eq!(slowed as usize, pc.slowed().len());
            if stop {
                store.extend(pc.c.finish(T0 + pc.ms / 1000).iter().map(|e| serde_json::to_string(e).unwrap()));
            }
            let mut next = Pc::new();
            next.ms = pc.ms + away * 1000;
            let stored = Episode::read(&store);
            next.c.go_on(&stored, T0 + next.ms / 1000);
            next.run(fine, &calm_reading(10.0), &procs);
            for _ in 0..30 {
                next.look(1_000, &calm_reading(if full { 100.0 } else { 10.0 }), &procs);
                keep(&mut next, &mut store);
            }
            let all = whole(&Episode::read(&store), next.c.now_ep.iter());
            (all.len(), all.last().unwrap().cut, all.last().unwrap().slowed == slowed)
        };
        for stop in [false, true] {
            assert_eq!(run(stop, 15, 5, true), (1, false, true), "the same one, and the same programs are not counted twice");
            assert_eq!(run(stop, 900, 5, true), (2, false, true));
            assert_eq!(run(stop, 15, 70, true), (2, false, true), "over a minute of room in between: a new one");
            assert_eq!(run(stop, 15, 5, false), (1, true, true));
        }
    }
    #[test]
    fn an_overload_over_midnight_is_one_of_both_days() {
        let midnight = (T0 as i64 / 86_400 * 86_400 - crate::util::local_offset_secs(T0)) as u64;
        let e = Episode { ts: midnight - 3_600, end: midnight + 1_800, calmed: vec!["x.exe".into()], ..Default::default() };
        let t = today(std::slice::from_ref(&e), &crate::util::local_day_string(midnight + 10));
        assert_eq!((&t["times"], &t["acted"], &t["secs"]), (&1.into(), &1.into(), &1_800.into()), "not 0 while it runs since yesterday");
        assert_eq!(today(&[Episode { end: midnight - 10, ..e }], &crate::util::local_day_string(midnight + 10))["times"], 0);
    }
    /// 500 short programs a minute, as web tests start them, and the engine dies in the middle: the log is a fraction of
    /// what it was, its rows are the same ones, and every program that still runs gets its own values back.
    #[test]
    fn five_hundred_short_programs_a_minute_cost_little_and_all_are_put_back() {
        let mut pc = Pc::new();
        pc.steer = Some(vec![256, 257, 258, 259, 260, 261, 262, 263]);
        let log = journaled(&mut pc);
        let base = evening(92.0, false);
        let (mut short, mut pid, mut started): (Vec<P>, u32, u32) = (vec![], 20_000, 0);
        let mut rows = Vec::new();
        for i in 0..300u64 {
            // every 2 s 17 new ones; each lives for 6 s
            short.retain(|p| p.pid + 51 > pid);
            for k in 0..17 {
                (pid, started) = (pid + 1, started + 1);
                pc.prio.insert(pid, (0x4000, 2, CALM_MEMORY));
                short.push(P { created: (T0 + pc.ms / 1000 + 2 + 11_644_473_600) * 10_000_000 + k, ..p(pid, 4000, ["node.exe", "conhost.exe", "git.exe"][k as usize % 3]) });
            }
            let now: Vec<P> = base.iter().chain(&short).cloned().collect();
            pc.look(2_000, &calm_reading(100.0), &now);
            if i % 30 == 29 {
                let alive: HashMap<u32, u64> = now.iter().map(|p| (p.pid, p.created)).collect();
                pc.e.close_exited(T0 + pc.ms / 1000, |p| Some(alive.get(&p).copied().unwrap_or(0)));
            }
            rows.extend(pc.e.drain());
        }
        let ep = pc.c.now_ep.clone().unwrap();
        // the first two looks were before it choked: what they started has ended
        assert!(ep.slowed >= started - 34 && ep.slowed as usize <= started as usize + base.len(), "{} of {started}", ep.slowed);
        assert_eq!(pc.c.held.0, pc.slowed().len());
        // the same rows, in a fraction of the room
        let lines = log.borrow().clone();
        assert_eq!(crate::shadow::read_rows(&lines), rows);
        let (was, is): (usize, usize) = (rows.iter().map(|e| serde_json::to_string(e).unwrap().len() + 1).sum(), lines.iter().map(|l| l.len() + 1).sum());
        println!("{started} programs: {was} bytes as a line for each row, {is} now ({} bytes a program)", is / started as usize);
        assert!(rows.len() > started as usize * 3 && is * 6 < was, "{is} of {was} bytes");
        // it is killed here: the next engine reads the file, and puts back what is still in place, with its own value
        let open: Vec<Entry> = pc.e.open().to_vec();
        let mut next = Pc::new();
        next.e.replay(&crate::shadow::read_rows(&lines), T0);
        let sorted = |mut v: Vec<(u32, String, String)>| { v.sort(); v };
        let want = sorted(open.iter().map(|e| (e.pid, format!("{:?}", e.action), e.before.clone())).collect());
        assert_eq!(sorted(next.e.act.undone.iter().map(|u| (u.0, format!("{:?}", u.1), u.2.clone())).collect()), want);
        assert!(open.iter().any(|e| e.pid >= 20_000 && e.before == "0x20,2") && next.e.open().is_empty());
    }

    #[test]
    fn our_jobs_wait_only_when_calming_did_not_help() {
        let procs = evening(6.0, true);
        let jobs: HashSet<u32> = (0..12).flat_map(|i| [4000 + i, 4100 + i]).collect();
        // no job named: never paused
        let mut pc = Pc::new();
        pc.run(200, &stuck(), &procs);
        assert!(!pc.e.act.applied.iter().any(|a| a.1 == Action::Suspend));
        // governor2 holds them: hands off
        let mut pc = Pc::new();
        (pc.jobs, pc.gov2) = (jobs.clone(), true);
        pc.run(200, &stuck(), &procs);
        assert!(pc.paused().is_empty());
        // step 1 had its time: then they wait, and only they
        let mut pc = Pc::new();
        pc.jobs = jobs.clone();
        pc.run(15, &stuck(), &procs);
        assert!(pc.paused().is_empty() && !pc.slowed().is_empty());
        pc.run(10, &stuck(), &procs);
        assert_eq!(pc.paused(), jobs);
        // governor2 takes over
        pc.gov2 = true;
        pc.look(1_000, &stuck(), &procs);
        assert!(pc.paused().is_empty());
        // over: a few at a time
        let mut pc = Pc::new();
        pc.jobs = jobs.clone();
        pc.run(25, &stuck(), &procs);
        pc.run(11, &calm_reading(9.0), &procs);
        let left = pc.paused().len();
        assert!(left > 0, "never all at once");
        pc.run(30, &calm_reading(9.0), &procs);
        assert!(pc.e.open().is_empty());
        // it does not help: they go again after a minute, and are not paused over and over
        let mut pc = Pc::new();
        pc.jobs = jobs.clone();
        pc.run(370, &stuck(), &procs);
        let pauses = pc.e.act.applied.iter().filter(|a| a.0 == 4000 && a.1 == Action::Suspend).count();
        assert!(pc.paused().is_empty() && pauses == 1, "{pauses}");
        // a full CPU where nothing waits for its turn pauses nothing; one where turns come late does
        let busy = evening(92.0, false);
        let mut pc = Pc::new();
        pc.jobs = jobs.clone();
        pc.run(120, &calm_reading(100.0), &busy);
        assert!(pc.paused().is_empty());
        pc.late = Some(140.0);
        pc.look(1_000, &calm_reading(100.0), &busy);
        assert_eq!(pc.paused(), jobs);
        // a job in front is never paused
        let mut pc = Pc::new();
        (pc.jobs, pc.front) = (jobs.clone(), 4100);
        pc.run(40, &stuck(), &procs);
        assert!(!pc.paused().iter().any(|x| [4000, 4100].contains(x)));
    }

    #[test]
    fn some_whole_cores_stay_free() {
        use crate::collectors::{CpuSet, Topology};
        let set = |i: u32, core: u8, eff: u8| CpuSet { id: 256 + i, group: 0, logical: i as u8, core, llc: 0, numa: 0, efficiency: eff, parked: false, allocated: false };
        let desk = Topology { sets: (0..16).map(|i| set(i, (i / 2 * 2) as u8, 0)).collect() };
        let bg = background_cores(&desk, 2).unwrap();
        assert_eq!(bg, (256..268).collect::<Vec<u32>>(), "both threads of the last two cores");
        assert_eq!(background_cores(&desk, 9).unwrap().len(), 12, "never more than a quarter of the cores");
        let lap = Topology { sets: (0..20).map(|i| set(i, i as u8, (i < 12) as u8)).collect() };
        assert_eq!(background_cores(&lap, 2).unwrap(), (268..276).collect::<Vec<u32>>(), "two kinds of cores: the efficient ones");
        assert!(background_cores(&Topology { sets: (0..2).map(|i| set(i, i as u8, 0)).collect() }, 2).is_none(), "a small CPU keeps all its cores for all");
        let mut pc = Pc::new();
        pc.steer = Some(bg.clone());
        pc.run(6, &calm_reading(100.0), &evening(92.0, false));
        assert!(pc.e.act.applied.contains(&(2000, Action::CpuSets(bg))));
        pc.run(12, &calm_reading(10.0), &evening(92.0, false));
        assert_eq!(pc.e.act.applied.len(), pc.e.act.undone.len());
        let c = PressureCfg::default();
        assert!(!steers(&c, false, &desk) && !steers(&PressureCfg { steer: "off".into(), ..c.clone() }, true, &desk));
        assert!(steers(&PressureCfg { steer: "on".into(), ..c }, false, &desk));
    }

    /// The one call against the calls it replaced, on this very process.
    #[cfg(windows)]
    #[test]
    fn the_snapshot_says_what_opening_the_process_says() {
        use crate::collectors::live;
        let me = std::process::id();
        let _keep: Vec<u8> = vec![7; 8 << 20];
        let s = live::snapshot().into_iter().find(|s| s.pid == me).expect("this process is listed");
        let (u, o) = (s.usage(), live::self_usage().unwrap());
        assert_eq!((u.created, live::exe_name(&live::exe_path(me).unwrap())), (o.created, s.exe.clone()));
        let near = |a: u64, b: u64, by: u64| a.abs_diff(b) <= by;
        assert!(near(u.private, o.private, 16 << 20) && near(u.working_set, o.working_set, 16 << 20) && near(u.cpu_100ns, o.cpu_100ns, 5_000_000), "{u:?} {o:?}");
        assert!(o.io_ops >= u.io_ops && o.io_ops - u.io_ops < 20_000 && o.write_bytes >= u.write_bytes && s.private_ws <= s.working_set);
        assert_eq!(live::session_of(me), Some(s.session));
        let r = live::ChokeGauge::new().read();
        assert!(r.free_mb.unwrap() > 0.0 && r.total_mb > r.free_mb.unwrap());
    }

    #[test]
    fn a_dead_disk_waits_longest_and_today_is_counted() {
        let d = |ms: f64, queue: f64, per_sec: f64| DiskNow { name: "0 C:".into(), ms, queue, per_sec }.wait_ms();
        assert!(d(0.0, 109.0, 0.0) > 10_000.0, "nothing finished: Windows reports 0 ms");
        assert_eq!(d(0.3, 1.0, 5_000.0), 0.3);
        assert_eq!(d(0.0, 0.0, 0.0), 0.0, "an idle disk");
        let e = |ts: u64, calmed: bool, b: f64, a: f64| Episode { ts, end: ts + 20, calmed: if calmed { vec!["x.exe".into()] } else { vec![] }, late_before: Some(b), late_after: Some(a), ..Default::default() };
        let day = crate::util::local_day_string(T0);
        let t = today(&[e(T0 - 3 * 86_400, true, 1.0, 1.0), e(T0, true, 80.0, 10.0), e(T0 + 1, false, 60.0, 60.0)], &day);
        assert_eq!((t["times"].as_u64(), t["acted"].as_u64(), t["nothing"].as_u64()), (Some(2), Some(1), Some(1)));
        assert_eq!((t["late_before"].as_f64(), t["late_after"].as_f64()), (Some(80.0), Some(10.0)), "only where something was done");
        assert_eq!((t["secs"].as_u64(), t["slowed_secs"].as_u64()), (Some(40), Some(20)), "a choke with nothing slowed adds no slowed time");
        assert_eq!(today(&[], &day)["late_before"], serde_json::Value::Null);
    }
}
