//! Programs that take more and more and never give it back: private memory, open handles, or processes left behind. Looked
//! at once a minute from the engine's own process list, which names services Paceline may not open as well. It only tells:
//! nothing here is ever closed or restarted.
//!
//! One bucket holds the LOWEST value of ten looks, so what goes up and comes back is no growth. A leak is growth of
//! those lows for hours, in every part of the time, that has not slowed down (`steady`), and big enough to matter.
//! Handles are looked at over days as well: programs lose them slowly, a hundred an hour, for as long as the PC is on.
use crate::collectors::live::Snap;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Looks in a bucket, a minute apart: ten minutes.
const LOOKS: u32 = 10;
/// Buckets kept: 12 hours.
const KEEP: usize = 72;
/// What a program takes in its first hour is its start.
const START_SECS: u64 = 3_600;
/// The stretches looked at, in buckets, 5 to 12 h, and the least that must grow in any of them: 4 h. Nothing is told
/// on less, however fast it grows: a cache that fills in three hours and the first rise of a sawtooth look the same until then.
const SPANS: [usize; 8] = [30, 36, 42, 48, 54, 60, 66, 72];
const GROWS: usize = 24;
/// The same for handles over days: a far bucket is the lowest of 12 near ones (2 h), 36 are kept (3 days), and what
/// grew for less than 24 h is not told.
const FAR_LOOKS: u32 = 12;
const FAR_KEEP: usize = 36;
const FAR_SPANS: [usize; 5] = [15, 18, 24, 30, 36];
const FAR_GROWS: usize = 12;
/// Growth that counts, MB ...
const GROWTH_MB: f64 = 500.0;
/// ... and at least this share of what it had.
const SHARE: f64 = 0.15;
pub const HANDLES: f64 = 5_000.0;
pub const PROCESSES: f64 = 20.0;
/// Under these a process is not followed.
const FROM_MB: f64 = 100.0;
const FROM_HANDLES: u32 = 3_000;
const SERIES_MAX: usize = 120;
const PROGRAMS_MAX: usize = 80;
const TOLD_MAX: usize = 100;
const DAY: u64 = 86_400;

/// Grow by design: Windows' own stores, virtual machines, and browsers' processes (a tab is one).
const NEVER: &[&str] = &["", "system", "registry", "memory compression", "secure system", "vmmem", "vmmemwsl", "vmwp.exe"];
const TABS: &[&str] = &["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "arc.exe", "msedgewebview2.exe", "chromium.exe"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Memory,
    Handles,
    Processes,
}

/// (when it ended, the lowest value of its looks)
type Bucket = (u64, f64);
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Lows {
    v: VecDeque<Bucket>,
    low: f64,
    n: u32,
}
impl Lows {
    /// One value; the lowest of `looks` of them makes a bucket. Its value, when one is full.
    fn add(&mut self, now: u64, x: f64, looks: u32, keep: usize) -> Option<f64> {
        self.low = if self.n == 0 { x } else { self.low.min(x) };
        self.n += 1;
        if self.n < looks {
            return None;
        }
        self.n = 0;
        self.v.push_back((now, self.low.round()));
        while self.v.len() > keep {
            self.v.pop_front();
        }
        Some(self.low)
    }
}

/// Growth of a series: (since when, from, to).
type Growth = (u64, f64, f64);
/// Steady growth over the last `n` lows. Looked at is the floor, what it never came back under later, so whatever is given
/// back was no growth. From where it leaves its first level to where it reaches the last, whatever stood still before or
/// after, it takes `least` buckets and most of the stretch; in between it never rests longer than a sixth of the stretch, no single jump
/// makes most of it, and the last third grew nearly as much as the first (what levels off grows less and less). A level is
/// a twentieth of the growth wide, so a wobble is no rise.
fn steady(v: &VecDeque<Bucket>, n: usize, least: usize) -> Option<Growth> {
    if v.len() < n {
        return None;
    }
    let w: Vec<Bucket> = v.iter().skip(v.len() - n).copied().collect();
    let mut floor: Vec<f64> = w.iter().map(|x| x.1).collect();
    (0..n - 1).rev().for_each(|i| floor[i] = floor[i].min(floor[i + 1]));
    let grew = floor[n - 1] - floor[0];
    if grew <= 0.0 {
        return None;
    }
    // how long it stays on the level it has at `i`
    let level = |i: usize| floor[i..].iter().take_while(|x| **x <= floor[i] + grew / 20.0).count() - 1;
    let a = level(0);
    let b = floor.iter().position(|x| *x >= floor[n - 1] - grew / 20.0)?;
    if b < a + least.max(n * 3 / 4) {
        return None;
    }
    let rest = (a..b).map(level).max().unwrap_or(0);
    let jump = floor.windows(2).map(|p| p[1] - p[0]).fold(0.0, f64::max);
    let third = (b - a) / 3;
    let (first, last) = (floor[a + third] - floor[a], floor[b] - floor[b - third]);
    (rest <= n / 6 && jump <= grew * 0.5 && last >= (first * 0.75).max(grew / 5.0)).then_some((w[a].0, floor[a], floor[b]))
}
/// It went down before, by most of what it had gained: only what goes over that old peak counts as new.
fn old_peak(v: &VecDeque<Bucket>) -> f64 {
    let (mut top, mut floor, mut peak) = (f64::MIN, f64::MAX, 0.0f64);
    for (_, x) in v {
        if *x > top {
            top = *x;
        }
        floor = floor.min(*x);
        if top - floor > 100.0 && top - x > (top - floor) * 0.5 {
            peak = peak.max(top);
            (top, floor) = (*x, *x);
        }
    }
    peak
}
fn grows(v: &VecDeque<Bucket>, need: f64, spans: &[usize], least: usize) -> Option<Growth> {
    let peak = old_peak(v);
    spans.iter().filter_map(|n| steady(v, *n, least).filter(|g| g.2 - g.1 >= need.max(g.1 * SHARE) && g.2 >= peak * 1.2)).max_by(|a, b| (a.2 - a.1).total_cmp(&(b.2 - b.1)))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Series {
    pid: u32,
    created: u64,
    exe: String,
    session0: bool,
    mb: Lows,
    handles: Lows,
    /// how many processes its program had at each bucket: memory that came with new windows or tabs is use, no leak
    peers: VecDeque<u32>,
    /// handles over days, and the processes at each of those buckets
    far: Lows,
    far_peers: VecDeque<u32>,
}
/// It came with three more processes of its program since `since`.
fn tabs(v: &VecDeque<Bucket>, peers: &VecDeque<u32>, since: u64) -> bool {
    let i = v.iter().position(|b| b.0 >= since).unwrap_or(0).min(peers.len().saturating_sub(1));
    peers.back().copied().unwrap_or(1) >= peers.get(i).copied().unwrap_or(1) + 3
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Program {
    exe: String,
    n: Lows,
}

/// One leak, as shown and told.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Leak {
    pub exe: String,
    /// 0: about the program's processes
    pub pid: u32,
    #[serde(default)]
    pub created: u64,
    pub what: What,
    /// the names of the services in it, for a service host
    #[serde(default)]
    pub services: Vec<String>,
    #[serde(default)]
    pub service: bool,
    pub since: u64,
    pub from: f64,
    pub now: f64,
    pub per_hour: f64,
}
impl Leak {
    fn new(exe: &str, pid: u32, created: u64, what: What, service: bool, g: Growth, now: u64) -> Leak {
        let h = (now.saturating_sub(g.0) as f64 / 3600.0).max(0.5);
        Leak { exe: exe.into(), pid, created, what, services: vec![], service, since: g.0, from: g.1, now: g.2, per_hour: (g.2 - g.1) / h }
    }
    /// Its program, for "told once" and "ignore": a service host is one program for each of its services.
    pub fn who(&self) -> String {
        if self.services.is_empty() { self.exe.to_ascii_lowercase() } else { format!("{} ({})", self.exe.to_ascii_lowercase(), self.services.join(", ")) }
    }
    pub fn name(&self) -> String {
        if self.services.is_empty() { self.exe.clone() } else { format!("the Windows service {} ({})", self.services.join(", "), self.exe) }
    }
    /// "keeps growing: 4.2 GB now, 1.1 GB at 09:10, about 450 MB more every hour"
    pub fn words(&self, at: &str) -> String {
        let n = |x: f64| match self.what {
            What::Memory if x < 1024.0 => format!("{x:.0} MB"),
            What::Memory => crate::jobs::gb(x),
            What::Handles => format!("{x:.0} open handles"),
            What::Processes => format!("{x:.0} processes"),
        };
        let rate = match self.what {
            What::Memory => n(self.per_hour),
            _ => format!("{:.0}", self.per_hour.max(1.0)),
        };
        let does = match self.what {
            What::Memory => "takes more and more memory and gives none back",
            What::Handles => "opens more and more handles (Windows' tickets for files and other programs) and closes none",
            What::Processes => "leaves more and more processes behind",
        };
        format!("It {does}: {} now, {} {at}, about {rate} more every hour.", n(self.now), n(self.from))
    }
    pub fn advice(&self) -> &'static str {
        match (self.what, self.service) {
            (_, true) => "Restart that service, or the PC, when it suits you: that gives it all back.",
            (What::Processes, _) => "Close the program that starts them, or end the ones left over in Task Manager.",
            _ => "Close and open that program again when it suits you: that gives it all back.",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
struct Told {
    ts: u64,
    created: u64,
    size: f64,
    /// what `size` counts
    what: Option<What>,
}
/// data/leaks.json: the lows of what is followed, the leaks open now and what was told. Bounded; a bad file starts empty.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Leaks {
    series: Vec<Series>,
    programs: Vec<Program>,
    pub open: Vec<Leak>,
    told: BTreeMap<String, Told>,
}

impl Leaks {
    pub fn file(data: &std::path::Path) -> std::path::PathBuf {
        data.join("leaks.json")
    }
    /// One look, a minute after the last. `skip`: a game, by exe name. `services` names the services a process hosts.
    /// Returns the leaks to tell of now, once per program.
    pub fn look(&mut self, now: u64, snap: &[Snap], skip: &dyn Fn(&str) -> bool, ignored: &[String], services: &dyn Fn(u32) -> Vec<String>) -> Vec<Leak> {
        let never = |e: &str| NEVER.contains(&e.to_ascii_lowercase().as_str()) || skip(e);
        let procs: HashMap<u32, &Snap> = snap.iter().filter(|s| s.pid > 4 && !never(&s.exe)).map(|s| (s.pid, s)).collect();
        let mut count: HashMap<String, u32> = HashMap::new();
        for s in procs.values() {
            // a tool that lives a second is none that is left behind, nor is a session of Claude the owner opened. Started
            // "later" than now: the clock was set back, so its age is not known and it counts as before
            let born = crate::safety::filetime_secs(s.created);
            if (born > now || now - born >= 600) && !crate::engine::is_claude(&s.exe) {
                *count.entry(s.exe.to_ascii_lowercase()).or_insert(0) += 1;
            }
        }

        self.series.retain(|x| procs.get(&x.pid).is_some_and(|s| s.created == x.created));
        let have: HashSet<u32> = self.series.iter().map(|x| x.pid).collect();
        let mb = |s: &Snap| s.private as f64 / 1_048_576.0;
        let mut new: Vec<&&Snap> = procs.values().filter(|s| !have.contains(&s.pid) && (mb(s) >= FROM_MB || s.handles >= FROM_HANDLES)).collect();
        new.sort_by(|a, b| b.private.cmp(&a.private).then(b.handles.cmp(&a.handles)));
        for s in new {
            if self.series.len() >= SERIES_MAX {
                // the one that has shown the least growth makes room, never one that is a leak now
                let least = |x: &Series| (x.mb.v.back().map_or(0.0, |b| b.1) - x.mb.v.front().map_or(0.0, |b| b.1)).max(0.0) + (x.handles.v.back().map_or(0.0, |b| b.1) - x.handles.v.front().map_or(0.0, |b| b.1)).max(0.0) / 10.0;
                let out = self.series.iter().enumerate().filter(|(_, x)| x.mb.v.len() >= 24 && !self.open.iter().any(|l| l.pid == x.pid)).map(|(i, x)| (i, least(x))).filter(|x| x.1 < 50.0).min_by(|a, b| a.1.total_cmp(&b.1));
                match out {
                    Some((i, _)) => self.series.swap_remove(i),
                    None => break,
                };
            }
            self.series.push(Series { pid: s.pid, created: s.created, exe: s.exe.clone(), session0: s.session == 0, ..Default::default() });
        }
        for x in &mut self.series {
            let s = procs[&x.pid];
            // only at its start: a clock that is set back later makes nothing young again
            if x.mb.v.is_empty() && now.saturating_sub(crate::safety::filetime_secs(x.created)) < START_SECS {
                continue;
            }
            let peers = || count.get(&x.exe.to_ascii_lowercase()).copied().unwrap_or(1);
            let push = |v: &mut VecDeque<u32>, keep: usize| {
                v.push_back(peers());
                while v.len() > keep {
                    v.pop_front();
                }
            };
            if x.mb.add(now, mb(s), LOOKS, KEEP).is_some() {
                push(&mut x.peers, KEEP);
            }
            if x.handles.add(now, s.handles as f64, LOOKS, KEEP).and_then(|low| x.far.add(now, low, FAR_LOOKS, FAR_KEEP)).is_some() {
                push(&mut x.far_peers, FAR_KEEP);
            }
        }
        let mut names: Vec<(&String, &u32)> = count.iter().filter(|(e, n)| (**n >= 5 || self.programs.iter().any(|p| p.exe == **e)) && !TABS.contains(&e.as_str())).collect();
        names.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        self.programs.retain(|p| count.contains_key(&p.exe));
        for (e, _) in names {
            if self.programs.len() < PROGRAMS_MAX && !self.programs.iter().any(|p| p.exe == *e) {
                self.programs.push(Program { exe: e.clone(), ..Default::default() });
            }
        }
        for p in &mut self.programs {
            p.n.add(now, count[&p.exe] as f64, LOOKS, KEEP);
        }

        // what leaks now
        let mut found: Vec<Leak> = Vec::new();
        for x in &self.series {
            let m = grows(&x.mb.v, GROWTH_MB, &SPANS, GROWS).filter(|g| !tabs(&x.mb.v, &x.peers, g.0)).map(|g| (What::Memory, g));
            let h = || grows(&x.handles.v, HANDLES, &SPANS, GROWS).filter(|g| !tabs(&x.mb.v, &x.peers, g.0)).map(|g| (What::Handles, g));
            let far = || grows(&x.far.v, HANDLES, &FAR_SPANS, FAR_GROWS).filter(|g| !tabs(&x.far.v, &x.far_peers, g.0)).map(|g| (What::Handles, g));
            found.extend(m.or_else(h).or_else(far).map(|(w, g)| Leak::new(&x.exe, x.pid, x.created, w, x.session0, g, now)));
        }
        for p in &self.programs {
            let shown = snap.iter().find(|s| s.exe.eq_ignore_ascii_case(&p.exe));
            found.extend(grows(&p.n.v, PROCESSES, &SPANS, GROWS).map(|g| Leak::new(shown.map_or(&p.exe, |s| &s.exe), 0, 0, What::Processes, shown.is_some_and(|s| s.session == 0), g, now)));
        }

        // an open one stays until its program ended or gave half of the growth back
        let series = &self.series;
        let programs = &self.programs;
        self.open.retain_mut(|l| {
            let at = match l.what {
                What::Processes => programs.iter().find(|p| p.exe.eq_ignore_ascii_case(&l.exe)).map(|_| count.get(&l.exe.to_ascii_lowercase()).copied().unwrap_or(0) as f64),
                w => series.iter().find(|x| x.pid == l.pid && x.created == l.created).map(|x| if w == What::Memory { mb(procs[&x.pid]) } else { procs[&x.pid].handles as f64 }),
            };
            let Some(v) = at else { return false };
            let peak = l.now.max(v);
            l.now = v;
            v >= l.from + (peak - l.from) * 0.5
        });
        // still growing at this look: news a day later
        let grows_now: HashSet<(u32, u64, What, String)> = found.iter().map(|l| (l.pid, l.created, l.what, l.exe.to_ascii_lowercase())).collect();
        for mut l in found {
            match self.open.iter_mut().find(|o| o.pid == l.pid && o.created == l.created && o.what == l.what && o.exe.eq_ignore_ascii_case(&l.exe)) {
                // its start stays the first one seen
                Some(o) => o.per_hour = l.per_hour,
                None => {
                    if l.exe.eq_ignore_ascii_case("svchost.exe") && l.pid != 0 {
                        l.services = services(l.pid);
                    }
                    self.open.push(l);
                }
            }
        }

        // once per program: again after a restart, or a day later when it is twice as bad and still grows
        let mut say = Vec::new();
        for l in self.open.iter().filter(|l| !ignored.iter().any(|i| i.eq_ignore_ascii_case(&l.who()))) {
            let size = l.now - l.from;
            let again = match self.told.get(&l.who()) {
                None => true,
                Some(t) => {
                    let gone = l.pid != 0 && t.created != l.created && !snap.iter().any(|s| s.created == t.created && s.exe.eq_ignore_ascii_case(&l.exe));
                    let back = l.pid == 0 && l.since > t.ts;
                    // (a time told that lies ahead: the clock was set back)
                    gone || back || (now >= t.ts + DAY || now < t.ts) && t.what == Some(l.what) && size >= t.size * 2.0 && grows_now.contains(&(l.pid, l.created, l.what, l.exe.to_ascii_lowercase()))
                }
            };
            if again {
                self.told.insert(l.who(), Told { ts: now, created: l.created, size, what: Some(l.what) });
                say.push(l.clone());
            }
        }
        while self.told.len() > TOLD_MAX {
            let Some(old) = self.told.iter().min_by_key(|x| x.1.ts).map(|x| x.0.clone()) else { break };
            self.told.remove(&old);
        }
        say
    }
}

/// "at 09:10", "on Dec 26 at 09:10"
pub fn when(ts: u64, now: u64) -> String {
    let at = |t: u64| (t as i64 + crate::util::local_offset_secs(t)).max(0);
    let (t, n) = (at(ts), at(now));
    let hm = format!("at {:02}:{:02}", t % 86_400 / 3600, t % 3600 / 60);
    if t / 86_400 == n / 86_400 {
        return hm;
    }
    let (_, m, d) = crate::util::civil(t / 86_400);
    format!("on {} {d} {hm}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(m as usize + 11) % 12])
}

/// The biggest programs in memory now, each with everything it started, services too: (name, MB, processes).
pub fn biggest(procs: &[crate::pressure::P], n: usize) -> Vec<(String, f64, usize)> {
    let r = crate::pressure::roots(procs);
    let mut v: Vec<(String, f64, usize)> = crate::pressure::families(procs, &r, &|p| p.pid <= 4 || p.exe.is_empty()).into_iter().map(|a| (a.name, a.mem_mb, a.pids.len())).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(n);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: u64 = 1_800_000_000;
    fn ft(secs: u64) -> u64 {
        (secs + 11_644_473_600) * 10_000_000
    }
    fn p(pid: u32, exe: &str, born: u64, mb: f64, handles: u32) -> Snap {
        Snap { pid, exe: exe.into(), created: ft(born), session: 1, private: (mb.max(0.0) * 1_048_576.0) as u64, handles, ..Default::default() }
    }
    /// The hours at which something was told, over `hours` of a made-up PC.
    fn told(l: &mut Leaks, from: f64, hours: f64, at: &dyn Fn(f64) -> Vec<Snap>) -> Vec<(f64, Leak)> {
        let mut out = vec![];
        for m in (from * 60.0) as u64..((from + hours) * 60.0) as u64 {
            let h = m as f64 / 60.0;
            out.extend(l.look(T0 + m * 60, &at(h), &|e| e == "game.exe", &[], &|_| vec!["AppXSvc".into()]).into_iter().map(|x| (h, x)));
        }
        out
    }
    fn one(exe: &'static str, f: impl Fn(f64) -> f64 + 'static) -> Box<dyn Fn(f64) -> Vec<Snap>> {
        Box::new(move |h| vec![p(100, exe, T0, f(h), 500)])
    }
    /// A little noise that repeats, so nothing here depends on chance.
    fn wobble(h: f64) -> f64 {
        ((h * 7.3).sin() + (h * 31.7).sin()) * 12.0
    }

    #[test]
    fn a_steady_leak_is_told_once_with_its_figures() {
        // a slow one, a fast one, one that has a flat hour in between
        for (rate, by) in [(130.0, 7.0), (1200.0, 6.2), (60.0, 14.0)] {
            let v = told(&mut Leaks::default(), 0.0, 20.0, &one("svc.exe", move |h| 300.0 + rate * h + wobble(h)));
            assert_eq!(v.len(), 1, "{rate} MB an hour: {v:?}");
            let (h, l) = &v[0];
            assert!(*h <= by && l.what == What::Memory && (l.per_hour / rate - 1.0).abs() < 0.25, "{rate}: at {h}, {l:?}");
        }
        let v = told(&mut Leaks::default(), 0.0, 12.0, &one("svc.exe", |h| 300.0 + 200.0 * h.min(4.0) + 200.0 * (h - 5.0).max(0.0)));
        assert_eq!(v.len(), 1, "{v:?}");
        // handles, on a program that takes no memory worth a word
        let v = told(&mut Leaks::default(), 0.0, 12.0, &|h| vec![p(100, "tray.exe", T0, 40.0, 1_000 + (h * 1_500.0) as u32)]);
        assert!(v.len() == 1 && v[0].1.what == What::Handles && v[0].1.words("at 09:10").contains("open handles"), "{v:?}");
        // a service Paceline cannot open, named by what it hosts
        let svc = |h: f64| vec![Snap { session: 0, ..p(100, "svchost.exe", T0, 200.0 + 300.0 * h, 900) }];
        let v = told(&mut Leaks::default(), 0.0, 10.0, &svc);
        assert_eq!((v.len(), v[0].1.name(), v[0].1.service), (1, "the Windows service AppXSvc (svchost.exe)".into(), true));
        assert!(v[0].1.advice().contains("Restart that service"));
    }
    #[test]
    fn more_and_more_processes_left_behind() {
        let left = |h: f64| (0..8 + (h * 6.0) as u32).map(|i| p(1000 + i, "helper.exe", T0 + if i < 8 { 0 } else { (i - 8) as u64 * 600 }, 8.0, 90)).collect::<Vec<_>>();
        let v = told(&mut Leaks::default(), 0.0, 10.0, &left);
        assert!(v.len() == 1 && v[0].1.what == What::Processes && v[0].1.pid == 0, "{v:?}");
        // a build that starts thousands of tools leaves none
        let tools = |h: f64| (0..40).map(|i| p(1000 + i, "cc.exe", T0 + (h * 3600.0) as u64, 8.0, 90)).collect::<Vec<_>>();
        assert!(told(&mut Leaks::default(), 0.0, 10.0, &tools).is_empty());
        // sessions of Claude the owner opened
        let own = |h: f64| (0..8 + (h * 6.0) as u32).map(|i| p(1000 + i, "claude.exe", T0, 8.0, 90)).collect::<Vec<_>>();
        assert!(told(&mut Leaks::default(), 0.0, 10.0, &own).is_empty());
    }
    /// Everything that grows and is no leak.
    #[test]
    fn what_is_no_leak_is_not_told() {
        let none = |name: &str, f: &dyn Fn(f64) -> Vec<Snap>| {
            let v = told(&mut Leaks::default(), 0.0, 30.0, f);
            assert!(v.is_empty(), "{name}: {v:?}");
        };
        none("start-up", &one("app.exe", |h| 3000.0 * (h / 0.8).min(1.0) + wobble(h)));
        none("a cache that levels off", &one("db.exe", |h| 200.0 + 4000.0 * (1.0 - (-h / 1.5).exp()) + wobble(h)));
        for hours in [3.0, 6.0] {
            none("a slow cache that levels off", &one("db.exe", move |h| 200.0 + 3000.0 * (1.0 - (-h / hours).exp())));
        }
        for hours in [0.2, 0.7, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 3.9] {
            for mb in [1500.0, 4000.0, 12_000.0] {
                none(&format!("a sawtooth of {mb} MB in {hours} h"), &one("gc.exe", move |h| 400.0 + mb * (h / hours).fract() + wobble(h)));
                none(&format!("a cache of {mb} MB full after {hours} h"), &one("db.exe", move |h| 200.0 + mb * (h / hours).min(1.0)));
            }
            none(&format!("handles in {hours} h"), &move |h| vec![p(100, "app.exe", T0, 90.0, 4_000 + (30_000.0 * (h / hours).fract()) as u32)]);
        }
        none("one jump", &one("app.exe", |h| if h < 5.0 { 300.0 } else { 2300.0 }));
        none("a big one that moves a little", &one("vm.exe", |h| 12_000.0 + 60.0 * h));
        none("a game", &one("game.exe", |h| 2000.0 + 400.0 * h));
        none("a day of work", &one("ide.exe", |h| 1500.0 + 700.0 * (h / 3.0).sin().abs() + wobble(h) * 5.0));
        // a tab every quarter of an hour: new processes, and the browser's own one grows with them
        none("a browser with new tabs", &|h| {
            let n = (h * 4.0) as u32;
            let mut v = vec![p(100, "chrome.exe", T0, 400.0 + 40.0 * n as f64, 2_000 + 60 * n)];
            v.extend((0..n).map(|i| p(200 + i, "chrome.exe", T0 + i as u64 * 900, 180.0, 400)));
            v
        });
        // handles that come and go
        none("handles", &|h| vec![p(100, "app.exe", T0, 90.0, 4_000 + (9_000.0 * (h / 1.3).fract()) as u32)]);
    }
    /// Growth of under 4 hours, whatever comes before, after and in between: every shape, alone and after standing still.
    #[test]
    fn what_grows_for_less_than_four_hours_is_not_told() {
        let mut bad = vec![];
        for idle in [0.0, 0.4, 0.7, 1.5, 3.0, 4.5, 8.0] {
            for hours in [1.0, 2.0, 3.0, 3.9] {
                for (mb, noise) in [(1000.0, 0.0), (4000.0, 0.0), (1000.0, 1.0)] {
                    let shapes: [(&str, Box<dyn Fn(f64) -> f64>); 6] = [
                        ("sawtooth", Box::new(move |t| (t / hours).fract())),
                        ("one tooth", Box::new(move |t| if t < hours { t / hours } else { 0.0 })),
                        ("full cache", Box::new(move |t| (t / hours).min(1.0))),
                        ("levels off", Box::new(move |t| 1.0 - (-t / hours).exp())),
                        ("a jump, a rest, a cache", Box::new(move |t| if t <= 0.0 { 0.0 } else { 0.3 + ((t - 1.5) / hours).clamp(0.0, 1.0) })),
                        ("two caches", Box::new(move |t| (t / hours * 2.0).min(1.0) + ((t - hours / 2.0 - 2.0) / hours * 2.0).clamp(0.0, 1.0))),
                    ];
                    for (name, f) in shapes {
                        let v = told(&mut Leaks::default(), 0.0, 24.0, &one("app.exe", move |h| 300.0 + mb * f((h - idle).max(0.0)) + noise * wobble(h)));
                        bad.extend(v.first().map(|x| format!("{name}, {mb} MB in {hours} h, still for {idle} h, noise {noise}: at {:.1} h", x.0)));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} told: {bad:#?}", bad.len());
    }
    /// ... and what leaks is, also after standing still, in steps, or under a sawtooth of its own.
    #[test]
    fn a_leak_is_told_whatever_its_shape() {
        let mut bad = vec![];
        for idle in [0.0, 0.7, 3.0, 8.0] {
            for rate in [100.0, 300.0, 1500.0] {
                let shapes: [(&str, Box<dyn Fn(f64) -> f64>); 5] = [
                    ("even", Box::new(|t| t)),
                    ("a step an hour", Box::new(|t| t.floor())),
                    ("a step every two hours", Box::new(|t| (t / 2.0).floor() * 2.0)),
                    ("faster and faster", Box::new(|t| t * (1.0 + t / 10.0))),
                    ("under a small sawtooth", Box::new(|t| t + 0.4 * (t / 0.7).fract())),
                ];
                for (name, f) in shapes {
                    let v = told(&mut Leaks::default(), 0.0, idle + 16.0, &one("app.exe", move |h| 300.0 + rate * f((h - idle).max(0.0)) + wobble(h)));
                    if v.len() != 1 || v[0].0 < idle + 4.0 || v[0].1.since + 1800 < T0 + (idle * 3600.0) as u64 {
                        bad.push(format!("{name}, {rate} MB an hour after {idle} h: {:?}", v.iter().map(|x| (x.0, x.1.since - T0)).collect::<Vec<_>>()));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }
    /// Handles go slowly: 124 to 450 an hour were found on two PCs, over days, by programs that hold 11,000 to 21,000.
    #[test]
    fn a_slow_loss_of_handles_is_told_and_a_cache_of_them_is_not() {
        let run = |hours: f64, f: &dyn Fn(f64) -> f64| told(&mut Leaks::default(), 0.0, hours, &|h| vec![p(100, "tray.exe", T0, 40.0, f(h).max(0.0) as u32)]);
        for (rate, by) in [(124.0, 72.0), (231.0, 48.0), (450.0, 42.0)] {
            let v = run(90.0, &|h| 600.0 + rate * h + wobble(h));
            // a day later, twice as bad, it is news again
            assert!(!v.is_empty() && v.windows(2).all(|w| w[1].0 - w[0].0 >= 24.0) && v[0].0 >= 24.0 && v[0].0 <= by && (v[0].1.per_hour / rate - 1.0).abs() < 0.25, "{rate} an hour: {v:?}");
            // one that has many already
            assert!(!run(60.0, &|h| 12_000.0 + rate * h).is_empty(), "{rate} an hour on top of 12,000");
        }
        // rests while nobody is at the PC
        assert!(!run(60.0, &|h| 3_000.0 + 300.0 * ((h / 8.0).floor() * 6.0 + (h % 8.0).min(6.0))).is_empty());
        let shapes = |idle: f64, hours: f64| {
            let mut bad = vec![];
            for n in [6_000.0, 25_000.0] {
                let shapes: [(&str, Box<dyn Fn(f64) -> f64>); 5] = [
                    ("full", Box::new(move |t| (t / hours).min(1.0))),
                    ("sawtooth", Box::new(move |t| (t / hours).fract())),
                    ("levels off", Box::new(move |t| 1.0 - (-t / (hours / 2.0)).exp())),
                    ("one jump", Box::new(move |t| (t > hours) as u32 as f64)),
                    ("a day's work", Box::new(move |t| (t / 24.0 * std::f64::consts::PI).sin().abs())),
                ];
                for (name, f) in shapes {
                    // while it fills for more than 4 hours the near look may tell, as before; never after it stopped
                    let v = run(96.0, &|h| 4_000.0 + n * f((h - idle).max(0.0)));
                    let ok = |x: &(f64, Leak)| x.1.since + 24 * 3600 > T0 + (x.0 * 3600.0) as u64 && (name != "full" || x.0 <= idle + hours + 2.5);
                    bad.extend(v.iter().filter(|x| !ok(x)).map(|x| format!("{name}, {n} in {hours} h, still for {idle} h: at {:.1} h", x.0)));
                }
            }
            bad
        };
        let shapes = &shapes;
        let bad: Vec<String> = std::thread::scope(|s| {
            let all: Vec<_> = [0.0, 26.0].into_iter().flat_map(|i| [5.0, 12.0, 20.0].map(|h| (i, h))).map(|(i, h)| s.spawn(move || shapes(i, h))).collect();
            all.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        assert!(bad.is_empty(), "{} told: {bad:#?}", bad.len());
        // new windows, each a process
        let tabs = |h: f64| (0..1 + (h / 6.0) as u32).map(|i| p(100 + i, "ide.exe", T0 + i as u64 * 21_600, 60.0, if i == 0 { 4_000 + (200.0 * h) as u32 } else { 300 })).collect::<Vec<_>>();
        assert!(told(&mut Leaks::default(), 0.0, 80.0, &tabs).is_empty());
    }
    /// The clock set back by some hours: the history goes on, and nothing is told for it.
    #[test]
    fn a_clock_set_back_loses_nothing() {
        let mut l = Leaks::default();
        let f = |h: f64| vec![p(100, "svc.exe", T0, 300.0 + 150.0 * h, 500)];
        assert!(told(&mut l, 0.0, 4.0, &f).is_empty());
        let mut at = None;
        for m in 0..6 * 60u64 {
            // four hours back: Windows says it was started later than now
            if !l.look(T0 - 1_800 + m * 60, &f(4.0 + m as f64 / 60.0), &|_| false, &[], &|_| vec![]).is_empty() {
                assert!(at.replace(m).is_none(), "told twice");
            }
        }
        assert!(at.is_some_and(|m| m < 4 * 60), "{at:?}");
    }
    /// Told for its memory: handles that grow later are on the list, but no second alert (MB and handles do not compare).
    #[test]
    fn a_second_kind_of_growth_is_no_second_alert() {
        let mut l = Leaks::default();
        let v = told(&mut l, 0.0, 60.0, &|h| vec![p(100, "svc.exe", T0, 300.0 + 150.0 * h.min(8.0), 1_000 + (900.0 * (h - 10.0).max(0.0)) as u32)]);
        assert!(v.len() == 1 && v[0].1.what == What::Memory && l.open.iter().any(|x| x.what == What::Handles), "{v:?} {:?}", l.open);
    }
    /// Told again after it restarted and leaks again, or a day later when it is twice as bad; never in between.
    #[test]
    fn told_again_only_when_there_is_news() {
        let v = told(&mut Leaks::default(), 0.0, 60.0, &one("svc.exe", |h| 300.0 + 150.0 * h));
        assert!(v.len() == 3 && v.windows(2).all(|w| w[1].0 - w[0].0 >= 24.0 && w[1].1.now - w[1].1.from >= 2.0 * (w[0].1.now - w[0].1.from)), "{v:?}");
        // the same size a day later: not again
        assert_eq!(told(&mut Leaks::default(), 0.0, 60.0, &one("svc.exe", |h| 300.0 + 150.0 * h.min(8.0))).len(), 1);
        let again = |h: f64| vec![if h < 9.0 { p(100, "svc.exe", T0, 300.0 + 200.0 * h, 1) } else { p(101, "svc.exe", T0 + 9 * 3600, 300.0 + 200.0 * (h - 9.0), 1) }];
        let mut l = Leaks::default();
        let v = told(&mut l, 0.0, 20.0, &again);
        assert_eq!(v.iter().map(|x| x.1.pid).collect::<Vec<_>>(), [100, 101]);
        assert_eq!(l.open.len(), 1, "the one that ended is off the list");
        // a second process of the same program that leaks beside it is the same news
        let both = |h: f64| vec![p(100, "svc.exe", T0, 300.0 + 200.0 * h, 1), p(101, "svc.exe", T0, 200.0 + 180.0 * h, 1)];
        assert_eq!(told(&mut Leaks::default(), 0.0, 15.0, &both).len(), 1);
        // ignored: kept on the list, not told; gone from the list once it gave the memory back
        let mut l = Leaks::default();
        let f = one("svc.exe", |h| if h < 12.0 { 300.0 + 200.0 * h } else { 300.0 });
        for m in 0..14 * 60u64 {
            assert!(l.look(T0 + m * 60, &f(m as f64 / 60.0), &|_| false, &["SVC.exe".into()], &|_| vec![]).is_empty());
            assert!(m != 11 * 60 || l.open.len() == 1);
        }
        assert!(l.open.is_empty());
    }
    /// A restart of Paceline in the middle changes nothing, however long it was away; the file stays small.
    #[test]
    fn history_survives_a_restart_in_a_small_file() {
        let f = one("svc.exe", |h| 300.0 + 150.0 * h);
        let mut l = Leaks::default();
        assert!(told(&mut l, 0.0, 4.0, &f).is_empty());
        let mut l: Leaks = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        let v = told(&mut l, 4.1, 6.0, &f);
        assert!(v.len() == 1 && v[0].0 < 7.0, "{v:?}");
        let mut back: Leaks = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert!(back.open.len() == 1 && told(&mut back, 10.2, 5.0, &f).is_empty(), "already told");
        // six hours without Paceline: that one jump is no steady growth, and the leak is found again after it
        let mut l = Leaks::default();
        told(&mut l, 0.0, 3.0, &f);
        let v = told(&mut l, 9.0, 9.0, &f);
        assert!(v.len() == 1 && v[0].0 > 9.5, "{v:?}");
        let many = |h: f64| (0..600).map(|i| p(100 + i, &format!("a{}.exe", i % 90), T0, 150.0 + i as f64 + 20.0 * h, 200)).collect::<Vec<_>>();
        let mut l = Leaks::default();
        told(&mut l, 0.0, 16.0, &many);
        // three days of handles, without looking at 600 processes 4,000 times
        for x in &mut l.series {
            for k in 0..FAR_KEEP as u64 {
                x.far.add(T0 + k * 1_600, 12_345.0 + 100.0 * k as f64, 1, FAR_KEEP);
                x.far_peers.push_back(7);
            }
        }
        let n = serde_json::to_string(&l).unwrap().len();
        assert!(n < 700_000 && l.series.len() <= SERIES_MAX, "{n} bytes");
        // 0.05% of the CPU of one core is 30 ms a minute: a look at 600 processes with every series full, this slow build
        // included. The quickest of ten, so a busy PC does not decide it
        let look = many(16.0);
        let ms = (0..10).map(|i| {
            let t = std::time::Instant::now();
            l.look(T0 + 57_600 + i * 60, &look, &|_| false, &[], &|_| vec![]);
            t.elapsed().as_secs_f64() * 1000.0
        });
        let ms = ms.fold(f64::MAX, f64::min);
        println!("a look: {ms:.2} ms, file {n} bytes");
        assert!(ms < 30.0, "{ms} ms");
        assert!(serde_json::from_str::<Leaks>("{\"series\": 5}").is_err() && serde_json::from_str::<Leaks>("{}").unwrap() == Leaks::default());
    }
}
