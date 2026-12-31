//! What the window reads from the store on disk, so it works while the engine is off: the journal (every done, only logged
//! and undo), the self-meter, game sessions, and the load samples of the last days in 20-second steps. A file is read on
//! from where the last read stopped; a file no longer on disk leaves the memory.
use super::fmt::{list, num, yes};
use crate::base::{f, s};
use super::orbit::Hour;
use paceline::pressure::Episode;
use paceline::shadow::Many;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One row of the journal, or `n` alike ones of the same second with nothing else about the program in between.
/// A busy day writes hundreds of thousands: a row holds only its own numbers, what it says is shared.
#[derive(Clone, Debug)]
pub struct JRow {
    pub id: i64,
    pub ts: f64,
    pub pid: u32,
    pub n: u32,
    pub what: Arc<What>,
}
#[derive(Debug)]
pub struct What {
    pub kind: Arc<str>,
    pub feature: Arc<str>,
    pub exe: Arc<str>,
    pub reason: Arc<str>,
    pub action: Arc<Value>,
    /// a pause Windows itself ends with the engine that made it (src/actuate.rs PAUSED_BY_HANDLE)
    pub by_handle: bool,
    /// the program in lower case: its rows are one timeline
    pub who: Arc<str>,
}
impl std::ops::Deref for JRow {
    type Target = What;
    fn deref(&self) -> &What {
        &self.what
    }
}
impl JRow {
    /// The program, or the whole PC.
    pub fn app(&self) -> &str {
        if self.pid == 0 && &*self.exe == "system" { "Whole PC" } else { &self.exe }
    }
}
/// How many journal rows these stand for.
pub fn total<'r>(rows: impl IntoIterator<Item = &'r Arc<JRow>>) -> usize {
    rows.into_iter().map(|r| r.n as usize).sum()
}

/// Each text once in memory: a day has hundreds of thousands of rows and a few thousand texts.
#[derive(Default)]
struct Texts {
    t: HashSet<Arc<str>>,
    v: HashMap<Arc<str>, Arc<Value>>,
    w: HashMap<([usize; 5], bool), Arc<What>>,
}
impl Texts {
    fn text(&mut self, x: &str) -> Arc<str> {
        if let Some(t) = self.t.get(x) {
            return t.clone();
        }
        let t: Arc<str> = x.into();
        self.t.insert(t.clone());
        t
    }
    fn value(&mut self, v: Value) -> Arc<Value> {
        let k = self.text(&v.to_string());
        self.v.entry(k).or_insert_with(|| Arc::new(v)).clone()
    }
    /// What no row uses any more goes.
    fn sweep(&mut self) {
        self.w.retain(|_, w| Arc::strong_count(w) > 1);
        self.v.retain(|_, v| Arc::strong_count(v) > 1);
        self.t.retain(|t| Arc::strong_count(t) > 1);
    }
    fn what(&mut self, kind: &str, feature: &str, exe: &str, reason: &str, action: Arc<Value>, by_handle: bool) -> Arc<What> {
        let [kind, feature, exe, reason] = [kind, feature, exe, reason].map(|t| self.text(t));
        let who = self.text(&exe.to_ascii_lowercase());
        let p = |t: &Arc<str>| t.as_ptr() as usize;
        // texts are held once, so the same address is the same text
        let key = ([p(&kind), p(&feature), p(&exe), p(&reason), Arc::as_ptr(&action) as usize], by_handle);
        self.w.entry(key).or_insert_with(|| Arc::new(What { kind, feature, exe, reason, action, by_handle, who })).clone()
    }
    /// The rows of a line that stands for many: each change and each end with its own number.
    fn many(&mut self, m: &Many) -> Vec<(JRow, Option<i64>)> {
        let mut out = Vec::new();
        let (act, cores) = (self.value(json!(m.act)), self.value(json!({"cpu_sets": m.cores})));
        // what a program's rows share, looked up once a line
        let mut seen: HashMap<&str, [Option<Arc<What>>; 2]> = HashMap::new();
        for n in &m.new {
            let (id, pid, _, exe) = n.who();
            let w = seen.entry(exe).or_insert_with(|| [Some(self.what("live", &m.feature, exe, &m.reason, act.clone(), false)), (!m.cores.is_empty()).then(|| self.what("live", &m.feature, exe, &m.cores_why, cores.clone(), false))]);
            out.extend(w.iter().flatten().enumerate().map(|(i, w)| (JRow { id: id as i64 + i as i64, ts: m.ts as f64, pid, n: 1, what: w.clone() }, None)));
        }
        let gone = self.value(json!({"restrain": "calm"}));
        let mut last: Option<(&str, Arc<What>)> = None;
        for (id, of, exe) in m.ends() {
            if last.as_ref().is_none_or(|l| l.0 != exe) {
                last = Some((exe, self.what("dropped", &m.feature, exe, &paceline::shadow::exited(exe), gone.clone(), false)));
            }
            let what = last.as_ref().unwrap().1.clone();
            out.push((JRow { id: id as i64, ts: m.ts as f64, pid: 1, n: 1, what }, Some(of as i64)));
        }
        out
    }
    /// A line of the journal, and the id of the change it closes.
    fn row(&mut self, line: &str) -> Option<(JRow, Option<i64>)> {
        let mut o: Value = serde_json::from_str(line).ok().filter(|o: &Value| o.is_object())?;
        let action = self.value(o["action"].take());
        let what = self.what(s(&o["kind"]), s(&o["feature"]), s(&o["exe"]), s(&o["reason"]), action, o["before"] == paceline::actuate::PAUSED_BY_HANDLE);
        let r = JRow { id: num(&o["id"]).unwrap_or(-1.0) as i64, ts: f(&o["ts"]), pid: f(&o["pid"]) as u32, n: 1, what };
        Some((r, num(&o["undo_of"]).map(|u| u as i64)))
    }
}

/// One journal file: its rows, alike neighbours together.
#[derive(Default)]
struct Journal {
    tail: Tail,
    rows: Vec<Arc<JRow>>,
    /// where the last row of the newest second is, for each program and each thing done to it: slowed and moved to other
    /// cores by turns, a hundred processes are two rows
    at: HashMap<(usize, usize), usize>,
    second: f64,
}
impl Journal {
    fn add(&mut self, r: JRow) {
        if r.ts != self.second {
            self.second = r.ts;
            self.at.clear();
        }
        let who = (r.who.as_ptr() as usize, Arc::as_ptr(&r.action) as usize);
        if let Some(i) = self.at.get(&who) {
            let l = &mut self.rows[*i];
            if Arc::ptr_eq(&l.what, &r.what) && (l.pid == 0) == (r.pid == 0) {
                let l = Arc::make_mut(l);
                (l.id, l.n) = (r.id, l.n + 1);
                return;
            }
        }
        self.at.insert(who, self.rows.len());
        self.rows.push(Arc::new(r));
    }
}

/// Every row of the last 8 days (the 7 day chart and the timelines); of older files only what tells a change still in place.
pub const ROWS_WINDOW: f64 = 8.0 * 86400.0;
/// collectors::MIN_GAME_SESSION_SECS: a shorter row, stored by an older engine, is not a game session.
const MIN_SESSION: f64 = 120.0;

/// A file read on from where the last read stopped.
#[derive(Default)]
struct Tail {
    at: u64,
}
impl Tail {
    /// The file is shorter than what was read of it: it started over.
    fn over(&self, p: &Path) -> bool {
        std::fs::metadata(p).is_ok_and(|m| m.len() < self.at)
    }
    /// Every whole line added since the last read, a few MB of the file in memory at a time.
    fn lines(&mut self, p: &Path, mut each: impl FnMut(&str)) {
        let Ok(mut fs) = std::fs::File::open(p) else { return };
        loop {
            let mut b = Vec::new();
            if fs.seek(SeekFrom::Start(self.at)).is_err() || (&mut fs).take(PART).read_to_end(&mut b).is_err() {
                return;
            }
            // a line still being written stays for the next read
            let end = b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
            if end == 0 {
                // no line is this long: a damaged part is passed over
                if b.len() as u64 == PART {
                    self.at += PART;
                    continue;
                }
                return;
            }
            self.at += end as u64;
            String::from_utf8_lossy(&b[..end]).lines().for_each(&mut each);
        }
    }
}
const PART: u64 = 4 << 20;
fn day_of(p: &Path, kind: &str) -> Option<i64> {
    paceline::util::parse_day(p.file_name()?.to_str()?.strip_prefix(kind)?.strip_prefix('-')?.strip_suffix(".jsonl")?)
}
/// The files of one kind, oldest first, each with its day (UTC days since 1970).
pub fn files(store: &Path, kind: &str) -> Vec<(PathBuf, i64)> {
    let mut v: Vec<_> = std::fs::read_dir(store).into_iter().flatten().flatten().map(|e| e.path()).filter_map(|p| day_of(&p, kind).map(|d| (p, d))).collect();
    v.sort();
    v
}

/// What the pages show of the store.
#[derive(Default, Clone)]
pub struct Overview {
    /// The files are still to be read: until then nothing here does not mean "none".
    pub unread: bool,
    /// the journal of the last ROWS_WINDOW, oldest first
    pub rows: Vec<Arc<JRow>>,
    /// changes in place now: live rows no later row closes
    pub open: Vec<Arc<JRow>>,
    /// the last hour of the self-meter: (time, CPU %, MB)
    pub meter: Vec<(f64, f64, f64)>,
    /// game sessions of the last 7 days: (start, end, our programs taken as games, still running)
    pub sessions: Vec<Session>,
}
impl Overview {
    /// The rows from a moment on.
    pub fn since(&self, t: f64) -> &[Arc<JRow>] {
        &self.rows[self.rows.partition_point(|r| r.ts < t)..]
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub a: f64,
    pub b: f64,
    pub ours: Vec<String>,
    pub ongoing: bool,
}

#[derive(Default)]
pub struct Store {
    journal: BTreeMap<PathBuf, Journal>,
    texts: Texts,
    /// changes no row closed yet, by id, with the file they are in
    open: HashMap<i64, (PathBuf, Arc<JRow>)>,
    /// closed before the change itself was read (the clock was set back in between)
    early: HashSet<i64>,
    /// rows from later than now (the clock was set back): they wait for their time
    ahead: Vec<(PathBuf, JRow, Option<i64>)>,
    now: f64,
    load: HashMap<PathBuf, (Tail, BTreeMap<i64, Agg>)>,
    /// the times the PC was full, and the files' sizes they were read at
    full: (Vec<(PathBuf, u64)>, Arc<Vec<Episode>>),
}

/// One 20-second step of the load: sums and counts of its samples.
#[derive(Clone, Copy)]
struct Agg {
    sum: f64,
    min: f64,
    max: f64,
    ram: f64,
    gpu: f64,
    cards: [(f64, u32); 2],
    n: u32,
    sat: u32,
    ram_n: u32,
    gpu_n: u32,
    games: u32,
}
const NONE: Agg = Agg { sum: 0.0, min: f64::MAX, max: f64::MIN, ram: 0.0, gpu: 0.0, cards: [(0.0, 0); 2], n: 0, sat: 0, ram_n: 0, gpu_n: 0, games: 0 };
pub const STEP: i64 = 20;
pub const SATURATED: f64 = 85.0;

/// A step of a chart: the average, the lowest and highest sample, the share of samples over 85%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub t0: f64,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub sat: f64,
    pub ram: Option<f64>,
    /// all graphics cards together
    pub gpu: Option<f64>,
    /// each of two graphics cards; none with one card, and in samples from before 0.4.5
    pub cards: [Option<f64>; 2],
    /// seconds the PC had been awake (a live sample only)
    pub awake: Option<f64>,
    /// how many samples it holds
    pub n: u32,
}
/// One local day: its average, busiest hour and minutes over 85%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Day {
    pub day: i64,
    pub avg: f64,
    pub hour: u32,
    pub hour_avg: f64,
    pub maxed_min: f64,
    pub n: u32,
}

impl Store {
    pub fn overview(&mut self, data: &Path, now: f64) -> Overview {
        let mut o = Overview::default();
        let store = data.join("store");
        let js = files(&store, "journal");
        let gone = |k: &PathBuf| !js.iter().any(|(p, _)| p == k);
        // a file started over, or the clock went back: all of it is read again
        if now < self.now - 5.0 || self.journal.iter().any(|(p, j)| j.tail.over(p)) {
            (self.journal, self.open, self.early, self.ahead) = Default::default();
            self.texts.sweep();
        } else if self.journal.keys().any(gone) {
            self.journal.retain(|k, _| !gone(k));
            self.open.retain(|_, (k, _)| !gone(k));
            self.ahead.retain(|(k, _, _)| !gone(k));
            self.texts.sweep();
        }
        self.now = now;
        for (p, r, undo) in std::mem::take(&mut self.ahead) {
            self.take(&p, r, undo, now);
        }
        for (p, _) in &js {
            let mut tail = std::mem::take(&mut self.journal.entry(p.clone()).or_default().tail);
            tail.lines(p, |l| {
                if let Some(m) = Many::read(l) {
                    self.texts.many(&m).into_iter().for_each(|(r, undo)| self.take(p, r, undo, now));
                } else if let Some((r, undo)) = self.texts.row(l) {
                    self.take(p, r, undo, now);
                }
            });
            self.journal.entry(p.clone()).or_default().tail = tail;
        }
        for (p, day) in &js {
            if ((*day + 1) as f64) * 86400.0 < now - ROWS_WINDOW {
                let j = self.journal.entry(p.clone()).or_default();
                (j.rows, j.at) = Default::default();
            }
        }
        o.open = self.open.values().map(|x| x.1.clone()).collect();
        o.open.sort_by(|a, b| a.ts.total_cmp(&b.ts).then(a.id.cmp(&b.id)));
        o.rows = self.journal.values().flat_map(|j| &j.rows).filter(|r| r.ts >= now - ROWS_WINDOW).cloned().collect();
        o.rows.sort_by(|a, b| a.ts.total_cmp(&b.ts).then(a.id.cmp(&b.id)));

        for (p, _) in files(&store, "meter").iter().rev().take(2) {
            for m in last_lines(p, 256 * 1024).iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                if let (Some(t), Some(c), Some(r)) = (num(&m["ts"]), num(&m["cpu_pct_1m"]), num(&m["ram_mb"])) {
                    if t <= now && t >= now - 3600.0 {
                        o.meter.push((t, c, r));
                    }
                }
            }
        }
        o.meter.sort_by(|a, b| a.0.total_cmp(&b.0));
        if o.meter.len() > 360 {
            let k = o.meter.len().div_ceil(360);
            let last = o.meter.len() - 1;
            let mut i = 0;
            o.meter.retain(|_| {
                i += 1;
                (i - 1) % k == 0 || i - 1 == last
            });
        }
        for (p, _) in files(&store, "sessions").iter().rev().take(8) {
            for x in paceline::util::read_lines(p).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                let (a, b) = (f(&x["start"]), f(&x["end"]));
                if b < now - 7.0 * 86400.0 || a > now || num(&x["secs"]).unwrap_or(b - a) < MIN_SESSION {
                    continue;
                }
                // only real ones: judged by the evidence-based detection with a game of ours, or with a live game hold in them
                let ours = super::fmt::names(&x["ours"]);
                if !ours.is_empty() && yes(&x["judged"]) || o.rows.iter().any(|r| &*r.feature == "hold" && &*r.kind == "live" && r.ts >= a - 5.0 && r.ts <= b + 5.0) {
                    o.sessions.push(Session { a, b, ours, ongoing: false });
                }
            }
        }
        o.sessions.sort_by(|a, b| a.a.total_cmp(&b.a));
        // a game running now shows before its sessions row is stored (at its end)
        let after = o.sessions.iter().map(|s| s.b).fold(0.0, f64::max);
        if let Some((a, b)) = self.ongoing(data, now, after).filter(|(a, b)| b - a >= MIN_SESSION) {
            o.sessions.push(Session { a, b, ours: vec![], ongoing: true });
        }
        o
    }

    /// One row of the journal into its file's rows and the changes in place.
    fn take(&mut self, p: &Path, r: JRow, undo: Option<i64>, now: f64) {
        if r.ts > now {
            self.ahead.push((p.to_path_buf(), r, undo));
            return;
        }
        if let Some(u) = undo {
            if self.open.remove(&u).is_none() {
                self.early.insert(u);
            }
        }
        if &*r.kind == "live" && !self.early.remove(&r.id) {
            self.open.insert(r.id, (p.to_path_buf(), Arc::new(r.clone())));
        }
        // of an older file only what tells a change still in place
        if r.ts >= now - ROWS_WINDOW {
            self.journal.entry(p.to_path_buf()).or_default().add(r);
        }
    }

    /// The 20 s steps in [from, to], oldest first.
    fn steps(&mut self, data: &Path, from: f64, to: f64) -> Vec<(i64, Agg)> {
        let fs = files(&data.join("store"), "samples");
        let day = |t: f64| (t / 86400.0).floor() as i64;
        // only the files on disk and of the longest range stay in memory
        self.load.retain(|k, _| fs.iter().any(|(p, d)| p == k && *d >= day(to) - 9));
        let (k0, k1) = ((from / STEP as f64).floor() as i64, (to / STEP as f64).floor() as i64);
        let mut v = Vec::new();
        for (p, d) in fs.into_iter().filter(|(_, d)| *d >= day(from) && *d <= day(to)) {
            let _ = d;
            let e = self.load.entry(p.clone()).or_default();
            if e.0.over(&p) {
                *e = Default::default();
            }
            let (tail, steps) = (&mut e.0, &mut e.1);
            tail.lines(&p, |l| sample(l.as_bytes(), steps));
            v.extend(e.1.range(k0..=k1).map(|(k, a)| (*k, *a)));
        }
        v.sort_by_key(|x| x.0);
        v
    }

    /// [from, to] in steps of `step` seconds. `live`: the engine's own 20 s steps of the last quarter of an hour (status
    /// "steps"), for what has not reached the disk yet: the line runs up to now with no hole.
    pub fn range(&mut self, data: &Path, from: f64, to: f64, step: i64, live: &Value) -> Vec<Step> {
        let mut st = self.steps(data, from, to);
        for l in list(live) {
            let v = |i: usize| num(&l[i]);
            let (Some(t0), Some(avg)) = (v(0), v(1)) else { continue };
            let n = v(6).unwrap_or(0.0) as u32;
            let k = (t0 / STEP as f64).floor() as i64;
            if n < 1 || t0 < from || t0 > to {
                continue;
            }
            // the newest stored step is often half written: the engine's has all of its samples
            match st.last() {
                Some((last, _)) if k < *last => continue,
                Some((last, a)) if k == *last => {
                    if a.n >= n {
                        continue;
                    }
                    st.pop();
                }
                _ => {}
            }
            let part = |x: Option<f64>| x.map_or((0.0, 0), |x| (x * n as f64, n));
            let ((ram, ram_n), (gpu, gpu_n)) = (part(v(4)), part(v(5)));
            st.push((k, Agg { sum: avg * n as f64, min: v(2).unwrap_or(avg), max: v(3).unwrap_or(avg), ram, gpu, cards: [part(v(8)), part(v(9))], n, sat: v(7).unwrap_or(0.0) as u32, ram_n, gpu_n, games: 0 }));
        }
        let mut out: Vec<(i64, Agg)> = Vec::new();
        for (k, a) in st {
            let k = (k * STEP).div_euclid(step);
            if out.last().is_none_or(|x| x.0 != k) {
                out.push((k, NONE));
            }
            let c = &mut out.last_mut().unwrap().1;
            *c = Agg { sum: c.sum + a.sum, min: c.min.min(a.min), max: c.max.max(a.max), ram: c.ram + a.ram, gpu: c.gpu + a.gpu, cards: [0, 1].map(|i| (c.cards[i].0 + a.cards[i].0, c.cards[i].1 + a.cards[i].1)), n: c.n + a.n, sat: c.sat + a.sat, ram_n: c.ram_n + a.ram_n, gpu_n: c.gpu_n + a.gpu_n, games: c.games + a.games };
        }
        let mean = |x: f64, n: u32| (n > 0).then(|| x / n as f64);
        out.into_iter().map(|(k, a)| Step { t0: (k * step) as f64, avg: a.sum / a.n as f64, min: a.min, max: a.max, sat: a.sat as f64 / a.n as f64, ram: mean(a.ram, a.ram_n), gpu: mean(a.gpu, a.gpu_n), cards: a.cards.map(|c| mean(c.0, c.1)), awake: None, n: a.n }).collect()
    }

    /// One row per local day for the last `days` days, oldest first.
    pub fn days(&mut self, data: &Path, now: f64, days: usize) -> Vec<Day> {
        let first = super::fmt::local(now).day - days as i64 + 1;
        let mut v: Vec<Day> = (0..days).map(|i| Day { day: first + i as i64, avg: -1.0, hour: 0, hour_avg: -1.0, maxed_min: 0.0, n: 0 }).collect();
        let mut hours: BTreeMap<(usize, u32), (f64, u32, u32)> = BTreeMap::new();
        let mut sums = vec![0.0; days];
        for (k, a) in self.steps(data, now - (days as f64 + 0.0) * 86400.0, now) {
            let l = super::fmt::local((k * STEP) as f64);
            let i = l.day - first;
            if i < 0 || i >= days as i64 {
                continue;
            }
            let i = i as usize;
            sums[i] += a.sum;
            v[i].n += a.n;
            v[i].maxed_min += a.sat as f64 / a.n as f64 * STEP as f64 / 60.0;
            let h = hours.entry((i, l.h)).or_default();
            *h = (h.0 + a.sum, h.1 + a.n, h.2 + 1);
        }
        for (i, d) in v.iter_mut().enumerate().filter(|(_, d)| d.n > 0) {
            d.avg = sums[i] / d.n as f64;
            // only an hour with samples in at least 5 minutes of it (15 steps of 20 s)
            for ((_, h), (sum, n, _)) in hours.range((i, 0)..=(i, 24)).filter(|(_, x)| x.2 >= 15) {
                if sum / *n as f64 > d.hour_avg {
                    (d.hour, d.hour_avg) = (*h, sum / *n as f64);
                }
            }
        }
        v
    }

    /// A game session still running: the newest run of steps whose samples name a game, started after `after`, with no gap
    /// over a minute, and fresh (its last step at most 5 minutes old).
    fn ongoing(&mut self, data: &Path, now: f64, after: f64) -> Option<(f64, f64)> {
        let v = self.steps(data, after.max(now - 86400.0), now);
        let i = v.iter().rposition(|x| x.1.games > 0)?;
        let b = ((v[i].0 + 1) * STEP) as f64;
        if now - b > 300.0 {
            return None;
        }
        let mut j = i;
        while j > 0 && v[j - 1].1.games > 0 && v[j].0 - v[j - 1].0 <= 3 {
            j -= 1;
        }
        let a = after.max((v[j].0 * STEP) as f64);
        (b > a).then(|| (a, b.min(now)))
    }

    /// The times the PC was full in the last 24 hours and a bit, oldest first.
    pub fn episodes(&mut self, data: &Path, now: f64) -> Arc<Vec<Episode>> {
        let fs: Vec<(PathBuf, u64)> = files(&data.join("store"), "chokes").into_iter().filter(|(_, d)| (*d + 1) as f64 * 86400.0 > now - 90_000.0).map(|(p, _)| (p.clone(), std::fs::metadata(&p).map_or(0, |m| m.len()))).collect();
        if fs != self.full.0 || self.full.1.iter().any(|e| (e.ts as f64) < now - 90_000.0) {
            let all: Vec<String> = fs.iter().filter_map(|(p, _)| paceline::util::read_lines(p).ok()).collect();
            let mut v: Vec<Episode> = Episode::read(all.iter().flat_map(|t| t.lines())).into_iter().filter(|e| e.ts as f64 >= now - 90_000.0 && e.ts as f64 <= now).collect();
            v.sort_by_key(|e| e.ts);
            self.full = (fs, Arc::new(v));
        }
        self.full.1.clone()
    }
    /// The last 24 hours, each at its hour of the day; the hours after this one are yesterday's.
    pub fn hours(&mut self, data: &Path, now: f64) -> [Hour; 24] {
        let mut v = [Hour::default(); 24];
        let from = hours_from(now);
        for (k, _) in self.steps(data, from, now) {
            v[super::fmt::local((k * STEP) as f64).h as usize % 24].seen = true;
        }
        for e in self.episodes(data, now).iter().filter(|e| e.ts as f64 >= from) {
            let h = &mut v[super::fmt::local(e.ts as f64).h as usize % 24];
            (h.seen, h.full, h.helped) = (true, h.full + 1, h.helped + helps(e) as u32);
        }
        v
    }

    /// Is there any sample before `t`? A gap at a range's start is then "Paceline was not running", not "no data yet".
    pub fn any_before(&mut self, data: &Path, t: f64) -> bool {
        !self.steps(data, t - 86400.0, t).is_empty() || files(&data.join("store"), "samples").iter().any(|(_, d)| ((d + 1) as f64) * 86400.0 < t - 86400.0)
    }
}

/// A change in place as a picture's fixture writes it: {exe, pid, n, ts, feature, action}.
pub fn open_row(o: &Value) -> Arc<JRow> {
    let what = Texts::default().what("live", s(&o["feature"]), s(&o["exe"]), s(&o["reason"]), Arc::new(o["action"].clone()), false);
    Arc::new(JRow { id: f(&o["ts"]) as i64, ts: f(&o["ts"]), pid: f(&o["pid"]) as u32, n: (f(&o["n"]) as u32).max(1), what })
}
/// The first moment of the 24 hours that end with this one.
fn hours_from(now: f64) -> f64 {
    let l = super::fmt::local(now);
    now.floor() - (l.mi * 60 + l.s) as f64 - 23.0 * 3600.0
}
/// The clock hour `h` of the last 24: from, to.
pub fn hour_span(h: usize, now: f64) -> (f64, f64) {
    let a = (0..24).map(|i| hours_from(now) + i as f64 * 3600.0).find(|t| super::fmt::local(*t).h as usize == h).unwrap_or(now - 3600.0);
    (a, a + 3600.0)
}
/// Paceline did something about it.
pub fn helps(e: &Episode) -> bool {
    !e.calmed.is_empty() || e.paused > 0
}
/// What is on record of an hour: who took the CPU, how it was, and what Paceline did. Averages of its samples.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Past {
    pub hour: usize,
    pub from: f64,
    pub to: f64,
    /// how many samples there are; 0 = nothing is on record
    pub n: usize,
    pub cpu: f64,
    pub gpu: Option<f64>,
    pub ram_mb: Option<f64>,
    pub late: Option<f64>,
    /// the program that was in front most of the time
    pub front: String,
    /// (program, its part of the CPU in percent), the biggest first
    pub top: Vec<(String, f64)>,
    pub full: usize,
    pub helped: usize,
    /// the programs that were slowed, each once; the most jobs that were paused at a time, and how often some were (which
    /// ones is not stored, so they are never added up: the same ones can be paused each time)
    pub calmed: Vec<String>,
    pub paused: usize,
    pub pauses: usize,
    /// the answer time before and after, of the longest time it was full
    pub wait: Option<(f64, f64)>,
    pub why: String,
}
pub fn past(data: &Path, hour: usize, now: f64) -> Past {
    let (from, to) = hour_span(hour, now);
    let mut p = Past { hour, from, to: to.min(now), ..Default::default() };
    let store = data.join("store");
    let mut top: HashMap<String, f64> = HashMap::new();
    let mut front: HashMap<String, usize> = HashMap::new();
    // (sum, how many) of each reading that a sample can lack
    let mut mean = [(0.0, 0usize); 3];
    let mut each = |l: &str| {
        if value(l.as_bytes(), b"\"ts\":").is_none_or(|t| t < from || t >= to || t > now) {
            return;
        }
        let Ok(o) = serde_json::from_str::<Value>(l) else { return };
        let Some(cpu) = num(&o["total"]) else { return };
        p.n += 1;
        p.cpu += cpu;
        for (m, k) in mean.iter_mut().zip(["gpu", "ram_mb", "late"]) {
            if let Some(v) = num(&o[k]) {
                *m = (m.0 + v, m.1 + 1);
            }
        }
        if let Some(f) = o["fg"].as_str() {
            *front.entry(f.into()).or_default() += 1;
        }
        for t in list(&o["top"]) {
            if let (Some(e), Some(v)) = (t[0].as_str(), num(&t[1])) {
                *top.entry(e.into()).or_default() += v;
            }
        }
    };
    let day = |t: f64| (t / 86400.0).floor() as i64;
    for (f, _) in files(&store, "samples").into_iter().filter(|(_, d)| *d >= day(from) && *d <= day(to)) {
        Tail::default().lines(&f, &mut each);
    }
    if p.n > 0 {
        p.cpu /= p.n as f64;
        [p.gpu, p.ram_mb, p.late] = mean.map(|(s, n)| (n > 0).then(|| s / n as f64));
        p.top = top.into_iter().map(|(e, v)| (e, v / p.n as f64)).collect();
        p.top.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        p.front = front.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|x| x.0).unwrap_or_default();
    }
    let lines: Vec<String> = ["chokes", "covers"].iter().flat_map(|k| files(&store, k)).filter(|(_, d)| *d >= day(from) - 1 && *d <= day(to)).filter_map(|(f, _)| paceline::util::read_lines(&f).ok()).collect();
    let mut long = 0;
    for e in Episode::read(lines.iter().flat_map(|t| t.lines())).into_iter().filter(|e| e.ts as f64 >= from && (e.ts as f64) < to && e.ts as f64 <= now) {
        p.full += !e.game() as usize;
        p.helped += (!e.game() && helps(&e)) as usize;
        p.paused = p.paused.max(e.paused as usize);
        p.pauses += (e.paused > 0) as usize;
        for c in &e.calmed {
            let n = paceline::pressure::app_name(c).to_string();
            if !n.is_empty() && !p.calmed.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                p.calmed.push(n);
            }
        }
        if e.end.saturating_sub(e.ts) >= long && !e.game() {
            long = e.end.saturating_sub(e.ts);
            (p.wait, p.why) = (e.late_before.zip(e.late_after), e.words.clone());
        } else if p.why.is_empty() {
            p.why = e.words.clone();
        }
    }
    p
}

/// One sample line into its step. Read by key, not as JSON: a week of them is 50 MB.
fn sample(b: &[u8], to: &mut BTreeMap<i64, Agg>) {
    let (Some(ts), Some(tot)) = (value(b, b"\"ts\":"), value(b, b"\"total\":")) else { return };
    let a = to.entry((ts / STEP as f64).floor() as i64).or_insert(NONE);
    a.sum += tot;
    a.n += 1;
    (a.min, a.max) = (a.min.min(tot), a.max.max(tot));
    a.sat += (tot > SATURATED) as u32;
    if let Some(r) = value(b, b"\"ram\":") {
        (a.ram, a.ram_n) = (a.ram + r, a.ram_n + 1);
    }
    if let Some(g) = value(b, b"\"gpu\":") {
        (a.gpu, a.gpu_n) = (a.gpu + g, a.gpu_n + 1);
    }
    for (c, key) in a.cards.iter_mut().zip([&b"\"gpu_a\":"[..], b"\"gpu_b\":"]) {
        if let Some(g) = value(b, key) {
            *c = (c.0 + g, c.1 + 1);
        }
    }
    if find(b, b"\"games\":[").is_some_and(|i| b.get(i).is_some_and(|c| *c != b']')) {
        a.games += 1;
    }
}
fn find(b: &[u8], key: &[u8]) -> Option<usize> {
    b.windows(key.len()).position(|w| w == key).map(|i| i + key.len())
}
fn value(b: &[u8], key: &[u8]) -> Option<f64> {
    let i = find(b, key)?;
    let n = b[i..].iter().take_while(|c| c.is_ascii_digit() || b"-+.eE".contains(c)).count();
    std::str::from_utf8(&b[i..i + n]).ok()?.parse().ok()
}
/// The last whole lines of a file (the meter files reach megabytes a day).
fn last_lines(p: &Path, bytes: u64) -> Vec<String> {
    let Ok(mut fs) = std::fs::File::open(p) else { return vec![] };
    let len = fs.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(bytes);
    let mut b = Vec::new();
    if fs.seek(SeekFrom::Start(from)).is_err() || fs.read_to_end(&mut b).is_err() {
        return vec![];
    }
    let t = String::from_utf8_lossy(&b);
    t.lines().skip((from > 0) as usize).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line(ts: u64, total: f64, more: &str) -> String {
        format!("{{\"ts\":{ts},\"total\":{total}{more}}}\n")
    }
    /// An hour of the ring shows what is on record, and nothing else: another hour, an empty one, one that is not over.
    #[test]
    fn an_hour_tells_only_what_is_on_record() {
        std::env::set_var("PACELINE_UTC_OFFSET_SECS", "0");
        let d = paceline::util::test_dir("window-hours");
        let store = d.join("store");
        std::fs::create_dir_all(&store).unwrap();
        let t0 = 1_800_000_000u64 / 86400 * 86400 + 14 * 3600; // 14:00
        let now = (t0 + 3600 + 600) as f64; // 15:10
        let day = paceline::util::day_string(t0);
        let s = |t: u64, cpu: f64, top: &str| line(t, cpu, &format!(",\"late\":4,\"fg\":\"game.exe\",\"gpu\":50,\"top\":{top}"));
        std::fs::write(store.join(format!("samples-{day}.jsonl")), s(t0 - 10, 99.0, "[[\"other.exe\",90]]") + &s(t0 + 5, 40.0, "[[\"a.exe\",20],[\"a.exe\",10],[\"b.exe\",6]]") + &s(t0 + 9, 60.0, "[[\"a.exe\",30],[null,3]]") + &s(t0 + 3600, 1.0, "[]")).unwrap();
        let e = |ts: u64, end: u64, calmed: &str, more: &str| format!("{{\"ts\":{ts},\"end\":{end},\"kinds\":[\"cpu\"],\"words\":\"w{ts}\",\"calmed\":{calmed},\"paused\":2,\"slowed\":7{more}}}\n");
        std::fs::write(store.join(format!("chokes-{day}.jsonl")), e(t0 + 100, t0 + 160, "[\"B.exe (3 processes): 9% CPU\",\"My Tool (x86) 2.1.exe (2 processes): 5% CPU\"]", ",\"late_before\":14.0,\"late_after\":1.0") + &e(t0 + 300, t0 + 310, "[]", "") + &e(t0 + 3700, t0 + 3710, "[\"c.exe: 1% CPU\"]", "")).unwrap();
        let p = past(&d, 14, now);
        assert_eq!((p.n, p.cpu, p.late, p.gpu, p.ram_mb, p.front.as_str()), (2, 50.0, Some(4.0), Some(50.0), None, "game.exe"));
        assert_eq!(p.top, [("a.exe".to_string(), 30.0), ("b.exe".to_string(), 3.0)]);
        assert_eq!((p.full, p.helped, p.paused, p.pauses, p.calmed.clone(), p.wait), (2, 2, 2, 2, vec!["B.exe".to_string(), "My Tool (x86) 2.1.exe".to_string()], Some((14.0, 1.0))));
        assert_eq!((past(&d, 15, now).n, past(&d, 15, now).full), (1, 1));
        // yesterday 20:00 has no record
        let none = past(&d, 20, now);
        assert_eq!((none.n, none.full, none.from), (0, 0, (t0 + 6 * 3600 - 86400) as f64));
        let h = Store::default().hours(&d, now);
        assert_eq!(h[14], Hour { seen: true, full: 2, helped: 2 });
        assert!(h[15].seen && h[13].seen && !h[20].seen && h[20].full == 0);
    }
    #[test]
    fn a_day_is_read_on_and_a_half_written_line_waits() {
        let d = paceline::util::test_dir("window-history");
        let store = d.join("store");
        std::fs::create_dir_all(&store).unwrap();
        let t0 = 1_800_000_000u64 / 20 * 20;
        let p = store.join(format!("samples-{}.jsonl", paceline::util::day_string(t0)));
        std::fs::write(&p, line(t0, 40.0, ",\"ram\":50,\"games\":[]") + &line(t0 + 5, 90.0, ",\"ram\":60,\"gpu\":7") + "{\"ts\":18000").unwrap();
        let mut s = Store::default();
        let r = s.range(&d, t0 as f64 - 60.0, t0 as f64 + 60.0, 20, &Value::Null);
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].avg, r[0].min, r[0].max, r[0].sat, r[0].ram, r[0].gpu), (65.0, 40.0, 90.0, 0.5, Some(55.0), Some(7.0)));
        // the rest of the line and one more sample; the engine's own steps run on to now
        std::fs::write(&p, line(t0, 40.0, ",\"ram\":50,\"games\":[]") + &line(t0 + 5, 90.0, ",\"ram\":60,\"gpu\":7") + &line(t0 + 20, 10.0, "")).unwrap();
        let live = json!([[t0 + 20, 30.0, 10.0, 50.0, 70.0, 3.0, 5, 0], [t0 + 40, 20.0, 20.0, 20.0, 71.0, 4.0, 2, 0], [t0, 1.0, 1.0, 1.0, 1.0, 1.0, 9, 0]]);
        let r = s.range(&d, t0 as f64 - 60.0, t0 as f64 + 60.0, 20, &live);
        assert_eq!(r.iter().map(|x| x.avg).collect::<Vec<_>>(), [65.0, 30.0, 20.0], "the half stored step gives way to the engine's, an older one does not");
        assert_eq!(s.range(&d, t0 as f64, t0 as f64 + 59.0, 60, &live).len(), 1);
        assert_eq!(r[0].cards, [None; 2], "one card, or a sample from before two were told apart");
        let live = json!([[t0 + 40, 20.0, 20.0, 20.0, 71.0, 14.0, 2, 0, 4.0, 10.0], [t0 + 60, 20.0, 20.0, 20.0, 71.0, 4.0, 2, 0, null, null]]);
        std::fs::write(d.join("store").join(format!("samples-{}.jsonl", paceline::util::day_string(t0 + 86400))), line(t0 + 86400, 1.0, ",\"gpu\":7,\"gpu_a\":2,\"gpu_b\":5")).unwrap();
        assert_eq!(s.range(&d, t0 as f64 + 40.0, t0 as f64 + 70.0, 20, &live).iter().map(|x| x.cards).collect::<Vec<_>>(), [[Some(4.0), Some(10.0)], [None; 2]]);
        assert_eq!(s.range(&d, t0 as f64 + 86390.0, t0 as f64 + 86410.0, 20, &Value::Null).iter().map(|x| (x.gpu, x.cards)).collect::<Vec<_>>(), [(Some(7.0), [Some(2.0), Some(5.0)])]);
        assert!(!s.any_before(&d, t0 as f64 - 1.0) && s.any_before(&d, t0 as f64 + 30.0));
    }
    #[test]
    fn open_changes_and_a_running_game() {
        let d = paceline::util::test_dir("window-journal");
        let store = d.join("store");
        std::fs::create_dir_all(&store).unwrap();
        let now = 1_800_000_000u64 / 20 * 20;
        let day = paceline::util::day_string(now);
        let row = |id: u64, kind: &str, undo: Value| json!({"id": id, "ts": now - 1000 + id, "pid": 5, "exe": "a.exe", "kind": kind, "feature": "restraint", "reason": "r", "action": {"restrain": "full"}, "undo_of": undo}).to_string() + "\n";
        std::fs::write(store.join(format!("journal-{day}.jsonl")), row(1, "live", Value::Null) + &row(2, "live", Value::Null) + &row(3, "undo", json!(1)) + "broken\n").unwrap();
        std::fs::write(store.join(format!("samples-{day}.jsonl")), (0..20).map(|i| line(now - 400 + i * 20, 50.0, ",\"games\":[\"g.exe\"]")).collect::<String>()).unwrap();
        let mut s = Store::default();
        let o = s.overview(&d, now as f64);
        assert_eq!((total(&o.rows), o.open.len(), o.open[0].id), (3, 1, 2));
        assert!(o.sessions.len() == 1 && o.sessions[0].ongoing, "{:?}", o.sessions);
        // the undo of the second one is appended: only the new line is read
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(store.join(format!("journal-{day}.jsonl"))).unwrap().write_all(row(4, "undo", json!(2)).as_bytes()).unwrap();
        let o = s.overview(&d, now as f64);
        assert_eq!((total(&o.rows), o.open.len()), (4, 0));
        assert!(s.overview(&d, now as f64 + 400.0).sessions.is_empty(), "a game last seen 7 minutes ago is not running");
    }
    /// The same programs as a line for each row and as lines of many: the same rows, counts and changes in place.
    #[test]
    fn a_line_of_many_counts_as_its_rows() {
        let now = 1_800_000_000u64;
        let read = |name: &str, text: String| {
            let d = paceline::util::test_dir(name);
            std::fs::create_dir_all(d.join("store")).unwrap();
            std::fs::write(d.join("store").join(format!("journal-{}.jsonl", paceline::util::day_string(now))), text).unwrap();
            let o = Store::default().overview(&d, now as f64);
            let n = |k: &str, e: &str| total(o.rows.iter().filter(|r| &*r.kind == k && &*r.exe == e));
            (["a.exe", "b.exe"].map(|e| (n("live", e), n("dropped", e))), o.open.iter().map(|r| (r.id, r.pid, r.exe.to_string(), what_is(&r.action))).collect::<Vec<_>>(), o.rows.len())
        };
        fn what_is(a: &Value) -> String {
            a.to_string()
        }
        let one = |id: u64, ts: u64, kind: &str, i: u64, act: Value, of: Value| json!({"id": id, "ts": ts, "pid": 50 + i, "exe": (["a.exe", "b.exe"][i as usize % 2]), "kind": kind, "feature": "calm", "reason": "r", "before": "", "action": act, "undo_of": of}).to_string() + "\n";
        let acts = [json!({"restrain": "calm"}), json!({"cpu_sets": [1, 2]})];
        let mut a = String::new();
        for i in 0..200u64 {
            for (k, act) in acts.iter().enumerate() {
                a += &one(1 + i * 2 + k as u64, now - 90, "live", i, act.clone(), Value::Null);
            }
        }
        for i in 0..190u64 {
            for (k, act) in acts.iter().enumerate() {
                a += &one(1_000 + i * 2 + k as u64, now - 30, "dropped", i, act.clone(), json!(1 + i * 2 + k as u64));
            }
        }
        let many = |id: u64, ts: u64, more: &str| format!("{{\"id\":{id},\"ts\":{ts},\"kind\":\"many\",\"feature\":\"calm\",\"pid\":0,\"exe\":\"\",\"action\":\"report\",\"reason\":\"r\",\"before\":\"\",{more}}}\n");
        let new: Vec<Value> = (0..200u64).map(|i| json!([1 + i * 2, 50 + i, 5, (["a.exe", "b.exe"][i as usize % 2])])).collect();
        let gone = |r: u64| (0..190u64).filter(|i| i % 2 == r).map(|i| json!([1 + i * 2, 2 + i * 2])).collect::<Vec<_>>();
        let b = many(400, now - 90, &format!("\"act\":{},\"cores\":[1,2],\"cores_why\":\"r\",\"new\":{}", acts[0], json!(new))) + &many(1_379, now - 30, &format!("\"gone\":{}", json!({"a.exe": gone(0), "b.exe": gone(1)})));
        assert!(b.len() * 9 < a.len(), "{} of {} bytes", b.len(), a.len());
        let (x, y) = (read("window-one", a), read("window-many", b));
        assert_eq!((&x.0, &x.1), (&y.0, &y.1));
        assert_eq!(x.0, [(200, 190); 2]);
        assert!(x.1.len() == 20 && x.2 <= 8 && y.2 <= 8, "a hundred programs slowed and moved are a few rows in memory: {} and {}", x.2, y.2);
    }
    /// Alike rows of the same second are one with their count; what closes a change is found over files and in rows
    /// merged away; a file that is gone or started over, and a clock set back, leave nothing behind.
    #[test]
    fn a_flood_of_alike_rows_stays_small_and_counts_right() {
        use std::io::Write;
        let d = paceline::util::test_dir("window-flood");
        let store = d.join("store");
        std::fs::create_dir_all(&store).unwrap();
        let t0 = (1_800_000_000u64 / 86400 * 86400 + 86400) / 20 * 20;
        let file = |t: u64| store.join(format!("journal-{}.jsonl", paceline::util::day_string(t)));
        let row = |id: u64, ts: u64, kind: &str, why: &str, undo: Value| json!({"id": id, "ts": ts, "pid": id + 4, "exe": "a.exe", "kind": kind, "feature": "calm", "reason": why, "action": {"restrain": "calm"}, "undo_of": undo}).to_string() + "\n";
        // yesterday: one change still in place, one that a row of today closes
        std::fs::write(file(t0 - 100), row(1, t0 - 100, "live", "r", Value::Null) + &row(2, t0 - 100, "live", "r", Value::Null)).unwrap();
        let mut t = row(3, t0, "undo", "r", json!(2));
        for i in 0..30_000u64 {
            t += &row(10 + i * 2, t0 + i / 1000, "live", if i % 1000 < 500 { "r" } else { "other" }, Value::Null);
        }
        for i in 0..30_000u64 {
            t += &row(11 + i * 2, t0 + 29 + i / 30_000, "dropped", "r", json!(10 + i * 2));
        }
        assert!(t.len() as u64 > PART, "more than one part of the file");
        std::fs::write(file(t0), &t).unwrap();
        let mut s = Store::default();
        let n = |o: &Overview, k: &str| total(o.rows.iter().filter(|r| &*r.kind == k));
        let o = s.overview(&d, t0 as f64 + 40.0);
        assert_eq!((n(&o, "live"), n(&o, "dropped"), n(&o, "undo")), (30_002, 30_000, 1));
        assert_eq!(o.rows.len(), 1 + 1 + 30 * 2 + 1, "two alike yesterday; today 30 seconds of two live, and the dropped ones");
        assert_eq!(o.open.iter().map(|r| r.id).collect::<Vec<_>>(), [1]);
        assert!(o.rows.windows(2).all(|w| w[0].ts <= w[1].ts));
        // read on: into a row already there; a row from later than now waits for its time
        let mut f = std::fs::OpenOptions::new().append(true).open(file(t0)).unwrap();
        f.write_all((row(90_001, t0 + 29, "dropped", "r", Value::Null) + &row(90_002, t0 + 100, "undo", "r", json!(1))).as_bytes()).unwrap();
        let o2 = s.overview(&d, t0 as f64 + 41.0);
        assert_eq!((n(&o2, "dropped"), o2.rows.len(), o2.open.len()), (30_001, o.rows.len(), 1));
        assert_eq!(n(&o, "dropped"), 30_000, "what the window shows already does not change under it");
        assert_eq!(s.overview(&d, t0 as f64 + 100.0).open.len(), 0);
        assert_eq!(s.overview(&d, t0 as f64 + 50.0).open.len(), 1, "the clock went back");
        // a change stamped ahead of now whose undo is stamped before it
        f.write_all((row(90_003, t0 + 200, "live", "r", Value::Null) + &row(90_004, t0 + 110, "undo", "r", json!(90_003))).as_bytes()).unwrap();
        assert_eq!([120, 210].map(|t| s.overview(&d, (t0 + t) as f64).open.len()), [0, 0]);
        // what was done by turns stays by turns (a program's timeline lists it), also when only its case differs
        let turn = |id: u64, exe: &str, why: &str| json!({"id": id, "ts": t0 + 211, "pid": 9, "exe": exe, "kind": "shadow", "feature": "calm", "reason": why, "action": "x"}).to_string() + "\n";
        let turns = [("b.exe", "p"), ("c.exe", "p"), ("b.exe", "p"), ("b.exe", "q"), ("B.exe", "q"), ("b.exe", "q"), ("b.exe", "p")];
        f.write_all(turns.iter().zip(90_010..).map(|((e, w), i)| turn(i, e, w)).collect::<String>().as_bytes()).unwrap();
        let o = s.overview(&d, (t0 + 220) as f64);
        let got: Vec<_> = o.rows.iter().filter(|r| &*r.kind == "shadow").map(|r| (r.id, &*r.exe, &*r.reason, r.n)).collect();
        assert_eq!(got, [(90_011, "c.exe", "p", 1), (90_012, "b.exe", "p", 2), (90_013, "b.exe", "q", 1), (90_014, "B.exe", "q", 1), (90_015, "b.exe", "q", 1), (90_016, "b.exe", "p", 1)]);
        // eight days on only a change in place counts of an old file; a file that is gone takes its changes along
        let o = s.overview(&d, t0 as f64 + ROWS_WINDOW + 86400.0 * 2.0);
        assert_eq!((o.rows.len(), o.open.len()), (0, 0));
        std::fs::write(file(t0), row(5, t0, "live", "r", Value::Null)).unwrap();
        let o = s.overview(&d, t0 as f64 + 100.0);
        assert_eq!((n(&o, "live"), o.open.iter().map(|r| r.id).collect::<Vec<_>>()), (3, vec![1, 2, 5]), "started over: read again");
        std::fs::remove_file(file(t0 - 100)).unwrap();
        let o = s.overview(&d, t0 as f64 + 101.0);
        assert_eq!((n(&o, "live"), o.open.len()), (1, 1));
    }
}
