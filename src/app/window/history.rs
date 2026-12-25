//! What the window reads from the store on disk, so it works while the engine is off: the journal (every done, only logged
//! and undo), the self-meter, game sessions, and the load samples of the last days in 20-second steps. A file is read on
//! from where the last read stopped; a file no longer on disk leaves the memory.
use super::fmt::{list, num, yes};
use crate::base::{f, s};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct JRow {
    pub id: i64,
    pub ts: f64,
    pub pid: i64,
    pub undo_of: Option<i64>,
    pub kind: String,
    pub feature: String,
    pub exe: String,
    pub reason: String,
    pub action: Value,
    /// a pause Windows itself ends with the engine that made it (src/actuate.rs PAUSED_BY_HANDLE)
    pub by_handle: bool,
}
impl JRow {
    pub fn parse(line: &str) -> Option<JRow> {
        let mut o: Value = serde_json::from_str(line).ok().filter(|o: &Value| o.is_object())?;
        let t = |k: &str| s(&o[k]).to_string();
        Some(JRow {
            id: num(&o["id"]).unwrap_or(-1.0) as i64,
            ts: f(&o["ts"]),
            pid: f(&o["pid"]) as i64,
            undo_of: num(&o["undo_of"]).map(|u| u as i64),
            kind: t("kind"),
            feature: t("feature"),
            exe: t("exe"),
            reason: t("reason"),
            by_handle: o["before"] == paceline::actuate::PAUSED_BY_HANDLE,
            action: o["action"].take(),
        })
    }
    /// The program, or the whole PC.
    pub fn app(&self) -> &str {
        if self.pid == 0 && self.exe == "system" { "Whole PC" } else { &self.exe }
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
    /// The whole lines added since the last read; None when the file started over (all of it comes again).
    fn read(&mut self, p: &Path) -> (bool, String) {
        let Ok(mut fs) = std::fs::File::open(p) else { return (false, String::new()) };
        let len = fs.metadata().map(|m| m.len()).unwrap_or(0);
        let over = len < self.at;
        if over {
            self.at = 0;
        }
        if len == self.at {
            return (over, String::new());
        }
        let mut b = Vec::with_capacity((len - self.at) as usize);
        if fs.seek(SeekFrom::Start(self.at)).is_err() || fs.take(256 << 20).read_to_end(&mut b).is_err() {
            return (over, String::new());
        }
        // a line still being written stays for the next read
        let end = b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
        b.truncate(end);
        self.at += end as u64;
        (over, String::from_utf8_lossy(&b).into_owned())
    }
}
fn day_of(p: &Path, kind: &str) -> Option<i64> {
    paceline::util::parse_day(p.file_name()?.to_str()?.strip_prefix(kind)?.strip_prefix('-')?.strip_suffix(".jsonl")?)
}
fn files(store: &Path, kind: &str) -> Vec<(PathBuf, i64)> {
    let mut v: Vec<_> = std::fs::read_dir(store).into_iter().flatten().flatten().map(|e| e.path()).filter_map(|p| day_of(&p, kind).map(|d| (p, d))).collect();
    v.sort();
    v
}

/// What the pages show of the store.
#[derive(Default, Clone)]
pub struct Overview {
    /// the journal of the last ROWS_WINDOW, oldest first
    pub rows: Vec<Arc<JRow>>,
    /// changes in place now: live rows no later row closes
    pub open: Vec<Arc<JRow>>,
    /// the last hour of the self-meter: (time, CPU %, MB)
    pub meter: Vec<(f64, f64, f64)>,
    /// game sessions of the last 7 days: (start, end, our programs taken as games, still running)
    pub sessions: Vec<Session>,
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
    journal: HashMap<PathBuf, (Tail, bool, Vec<Arc<JRow>>)>,
    load: HashMap<PathBuf, (Tail, BTreeMap<i64, Agg>)>,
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
        self.journal.retain(|k, _| js.iter().any(|(p, _)| p == k));
        let mut all: Vec<Arc<JRow>> = Vec::new();
        for (p, day) in &js {
            let full = (*day + 1) as f64 * 86400.0 >= now - ROWS_WINDOW;
            let e = self.journal.entry(p.clone()).or_insert_with(|| (Tail::default(), full, vec![]));
            if e.1 != full {
                e.1 = full;
                e.2.retain(|r| r.kind == "live" || r.undo_of.is_some());
                e.2.shrink_to_fit();
            }
            let (over, text) = e.0.read(p);
            if over {
                e.2.clear();
            }
            e.2.extend(text.lines().filter_map(JRow::parse).filter(|r| full || r.kind == "live" || r.undo_of.is_some()).map(Arc::new));
            all.extend(e.2.iter().filter(|r| r.ts <= now).cloned());
        }
        all.sort_by(|a, b| a.ts.total_cmp(&b.ts).then(a.id.cmp(&b.id)));
        let closed: HashSet<i64> = all.iter().filter_map(|r| r.undo_of).collect();
        o.open = all.iter().filter(|r| r.kind == "live" && !closed.contains(&r.id)).cloned().collect();
        all.retain(|r| r.ts >= now - ROWS_WINDOW);
        o.rows = all;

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
            for x in std::fs::read_to_string(p).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
                let (a, b) = (f(&x["start"]), f(&x["end"]));
                if b < now - 7.0 * 86400.0 || a > now || num(&x["secs"]).unwrap_or(b - a) < MIN_SESSION {
                    continue;
                }
                // only real ones: judged by the evidence-based detection with a game of ours, or with a live game hold in them
                let ours = super::fmt::names(&x["ours"]);
                if !ours.is_empty() && yes(&x["judged"]) || o.rows.iter().any(|r| r.feature == "hold" && r.kind == "live" && r.ts >= a - 5.0 && r.ts <= b + 5.0) {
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
            let (over, text) = e.0.read(&p);
            if over {
                e.1.clear();
            }
            text.lines().for_each(|l| sample(l.as_bytes(), &mut e.1));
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

    /// Is there any sample before `t`? A gap at a range's start is then "Paceline was not running", not "no data yet".
    pub fn any_before(&mut self, data: &Path, t: f64) -> bool {
        !self.steps(data, t - 86400.0, t).is_empty() || files(&data.join("store"), "samples").iter().any(|(_, d)| ((d + 1) as f64) * 86400.0 < t - 86400.0)
    }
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
    use serde_json::json;
    fn line(ts: u64, total: f64, more: &str) -> String {
        format!("{{\"ts\":{ts},\"total\":{total}{more}}}\n")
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
        assert_eq!((o.rows.len(), o.open.len(), o.open[0].id), (3, 1, 2));
        assert!(o.sessions.len() == 1 && o.sessions[0].ongoing, "{:?}", o.sessions);
        // the undo of the second one is appended: only the new line is read
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(store.join(format!("journal-{day}.jsonl"))).unwrap().write_all(row(4, "undo", json!(2)).as_bytes()).unwrap();
        let o = s.overview(&d, now as f64);
        assert_eq!((o.rows.len(), o.open.len()), (4, 0));
        assert!(s.overview(&d, now as f64 + 400.0).sessions.is_empty(), "a game last seen 7 minutes ago is not running");
    }
}
