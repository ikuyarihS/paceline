//! Everything Paceline did, for the Decisions log page (pages/acted.rs): the log on disk as one row per action, a change and
//! its undo or end on one row (`undo_of`). A bad night writes 600,000 lines, so a thread of its own reads them (only the
//! files and the part of them the chosen range needs), keeps 40 bytes an action, and filters, groups, sorts and counts;
//! the page draws the rows on screen. All of it is let go when the page is left.
use super::fmt::*;
use super::history::files;
use super::App;
use paceline::shadow::Many as Batch;
use paceline::stuck::Stuck;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::Value;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The time ranges: (word, seconds up to now).
pub const RANGES: [(&str, f64); 5] = [("1h", 3600.0), ("6h", 21600.0), ("24h", 86400.0), ("7d", 604_800.0), ("All kept", f64::INFINITY)];
/// The logs the plain data view shows: (its files, its name).
pub const LOGS: [(&str, &str); 5] = [("journal", "Actions"), ("cleans", "Memory cleans"), ("chokes", "Times the PC choked"), ("covers", "Apps slowed for a game"), ("events", "Events of Paceline itself")];
/// What was done, by colour: the filter's boxes and the picture's key.
pub const CATS: [&str; 7] = ["Slowed down", "Moved to other cores", "Paused", "Priority or power plan", "Memory clean, app ended", "Only logged, not done", "Blocked or failed"];
pub const ENDED: [&str; 6] = ["Any ending", "Still in place", "Put back", "Program closed", "Not put back", "Nothing to undo"];
pub const GROUPS: [&str; 6] = ["none", "program", "what was done", "why", "moment", "hour"];
pub const COLS: [&str; 9] = ["Time", "Program", "Process", "What was done", "Why", "How long", "Part", "Why it ended", "Log number"];
/// The last two are there on request.
pub const COLS_STD: u16 = 0b0_0111_1111;
const NONE: u32 = u32::MAX;
/// The clock can be set back a little: reading starts this many seconds before the range.
const SLACK: f64 = 1800.0;
const PART: u64 = 4 << 20;
/// A row that is no line of the actions' own log (a memory clean and a restart of Explorer have no number).
const OTHER_LOG: u64 = 1 << 63;

/// A long list in parts: what the page shows shares them, and adding to the list copies only the last part.
#[derive(Clone)]
pub struct Many<T>(Vec<Arc<Vec<T>>>, usize);
impl<T> Default for Many<T> {
    fn default() -> Self {
        Many(vec![], 0)
    }
}
impl<T: Clone> Many<T> {
    const N: usize = 4096;
    pub fn len(&self) -> usize {
        self.1
    }
    pub fn get(&self, i: u32) -> &T {
        &self.0[i as usize / Self::N][i as usize % Self::N]
    }
    fn get_mut(&mut self, i: u32) -> &mut T {
        &mut Arc::make_mut(&mut self.0[i as usize / Self::N])[i as usize % Self::N]
    }
    fn push(&mut self, t: T) -> u32 {
        if self.1 % Self::N == 0 {
            self.0.push(Arc::new(Vec::new()));
        }
        Arc::make_mut(self.0.last_mut().unwrap()).push(t);
        self.1 += 1;
        self.1 as u32 - 1
    }
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter().flat_map(|p| p.iter())
    }
}

/// One action, with its end once it has one.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub id: u64,
    pub ts: u32,
    /// when it was undone or ended (with `end_what`)
    pub end: u32,
    pub pid: u32,
    what: u32,
    end_what: u32,
    /// where its line and its end's line are
    off: u32,
    end_off: u32,
    file: u16,
    end_file: u16,
}
/// What many rows share.
#[derive(Debug, Clone)]
pub struct What {
    pub kind: Arc<str>,
    pub feature: Arc<str>,
    pub exe: Arc<str>,
    pub reason: Arc<str>,
    /// what the action does, in the past tense
    did: Arc<str>,
    cat: u8,
    /// a pause Windows itself ends with the engine that made it
    pub by_handle: bool,
}
impl What {
    /// Seen, not done: an app in front that did not respond.
    pub fn seen(&self) -> bool {
        &*self.kind == SEEN
    }
    pub fn app(&self) -> &str {
        match &*self.exe {
            "" if self.seen() => "An app Windows did not name",
            "system" => "Whole PC",
            "" => "-",
            x => x,
        }
    }
    pub fn part(&self) -> String {
        part_of(&self.feature)
    }
    fn done(&self, failed: bool) -> String {
        let d = &self.did;
        match &*self.kind {
            _ if failed => format!("Failed, not {d}"),
            "failed" => format!("Failed, not {d}"),
            "denied" => format!("Blocked, not {d}"),
            "undo" => format!("Put back, was {d}"),
            "dropped" => format!("Ended, was {d}"),
            "unrestorable" => format!("Could not put back, was {d}"),
            "reported" => "Reported, nothing changed".into(),
            SEEN => "Did not respond, only seen".into(),
            "ended" => "Ended the program".into(),
            "freed" => "Took paused jobs out of memory".into(),
            _ => cap(d),
        }
    }
}
/// The part's name; the plugins and the recording rule have rows too.
pub fn part_of(feature: &str) -> String {
    match feature {
        "memory" => "Memory".into(),
        "recording" => "Recording goes first".into(),
        "explorer" => "Restart Explorer".into(),
        "stuck" => "App in front".into(),
        f => part_name(f),
    }
}
fn cat(kind: &str, action: &Value) -> u8 {
    let key = action.as_str().or_else(|| action.as_object().and_then(|o| o.keys().next()).map(|k| k.as_str())).unwrap_or("");
    match (kind, key) {
        ("denied" | "failed", _) => 6,
        ("shadow" | "reported" | SEEN, _) => 5,
        (_, "restrain") => 0,
        (_, "cpu_sets") => 1,
        (_, "suspend") => 2,
        (_, "priority" | "io_priority" | "power_plan") => 3,
        _ => 4,
    }
}
/// The words of an event without what only a watch mode's row begins with, and without control characters.
fn words_of(reason: &str) -> String {
    let r = reason.trim();
    let r = r.strip_prefix("would do: ").unwrap_or(r);
    r.chars().filter(|c| !c.is_control()).collect()
}
/// Why, without what is only about this one program: "the CPU is full (98%): a.exe (3 processes), 6% CPU" -> the first part.
pub fn shared_why(exe: &str, reason: &str) -> String {
    let r = words_of(reason);
    let cut = [r.find(&format!(": {exe}")).filter(|_| !exe.is_empty()), r.find("; ")].into_iter().flatten().min();
    cut.map_or(r.clone(), |i| r[..i].to_string())
}

#[derive(Deserialize)]
struct Line<'a> {
    id: u64,
    ts: f64,
    #[serde(borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow, default)]
    feature: Cow<'a, str>,
    #[serde(borrow, default)]
    exe: Cow<'a, str>,
    #[serde(borrow, default)]
    reason: Cow<'a, str>,
    #[serde(borrow, default)]
    before: Cow<'a, str>,
    #[serde(default)]
    pid: u32,
    #[serde(borrow)]
    action: &'a RawValue,
    #[serde(default)]
    undo_of: Option<u64>,
}
#[derive(Deserialize)]
struct Head {
    #[serde(default)]
    id: u64,
    ts: f64,
    /// of a choke: when it was over, or last seen while it runs
    #[serde(default)]
    end: Option<f64>,
    #[serde(default)]
    seen: Option<f64>,
}
#[derive(Deserialize)]
struct Clean {
    ts: f64,
    #[serde(default)]
    left_out: bool,
    #[serde(default)]
    used_pct: f64,
}
/// Reads a line; one with damaged letters too.
fn parse<T>(l: &[u8], take: impl FnOnce(Line) -> T) -> Option<T> {
    match serde_json::from_slice::<Line>(l) {
        Ok(r) => Some(take(r)),
        Err(_) if std::str::from_utf8(l).is_err() => serde_json::from_str::<Line>(&String::from_utf8_lossy(l)).ok().map(take),
        Err(_) => None,
    }
}

/// A line that stands for many rows (src/shadow.rs).
fn batch_of(l: &[u8]) -> Option<Batch> {
    std::str::from_utf8(l).ok().and_then(Batch::read)
}

/// The end of a change whose own row was not read yet.
struct Late {
    of: u64,
    id: u64,
    ts: u32,
    pid: u32,
    what: u32,
    off: u32,
    file: u16,
}
struct Src {
    path: PathBuf,
    /// read up to here; none = only looked into for the start of a change
    at: Option<u64>,
    /// which of ACTIONS it is of
    log: usize,
}

/// What was read of the log.
pub struct Index {
    dir: PathBuf,
    range: usize,
    from: f64,
    rows: Many<Row>,
    whats: Many<What>,
    files: Vec<Src>,
    texts: HashSet<Arc<str>>,
    keys: HashMap<([usize; 5], bool), u32>,
    /// changes with no end yet
    open: HashMap<u64, u32>,
    /// apps that did not respond, by when it began and process
    stuck: HashMap<(u64, u32), u32>,
    broken: usize,
    /// ends whose start is on no file any more
    no_start: usize,
    unread: Vec<String>,
}
fn day_at(t: f64) -> i64 {
    (t / 86400.0).floor() as i64
}
fn day_words(d: i64) -> String {
    let t = d as f64 * 86400.0;
    format!("{} to {}", day_hm(t), day_hm(t + 86400.0))
}
/// The logs the table, the picture and the actions' plain data are made of: what one of them lacks is said for all three.
/// Of the events only the restarts of Explorer (src/explorer.rs) and the apps in front that did not respond (src/stuck.rs).
const ACTIONS: [&str; 3] = ["journal", "cleans", "events"];
const RESTART: &[u8] = b"\"explorer\":{";
const STUCK: &[u8] = b"\"stuck\":{";
/// Kind of a row that tells what was seen; nothing was done.
const SEEN: &str = "seen";
/// The days one log has a file for; an emptied one holds no more than a missing one.
fn days_of(dir: &Path, kind: &str) -> Vec<i64> {
    files(&dir.join("store"), kind).into_iter().filter(|f| std::fs::metadata(&f.0).is_ok_and(|m| m.len() > 0)).map(|f| f.1).collect()
}
/// "All kept" of these logs begins with the oldest file of any of them.
fn kept_from(dir: &Path, kinds: &[&str], now: f64) -> f64 {
    kinds.iter().filter_map(|k| days_of(dir, k).first().copied()).min().map_or(now - 86400.0, |d| d as f64 * 86400.0).min(now)
}
/// A log that gets a file only on a day with something to write: the days in the range it has none for.
fn no_file(dir: &Path, kind: &str, name: &str, from: f64, now: f64) -> Option<String> {
    let there = days_of(dir, kind);
    let none: Vec<String> = (day_at(from)..=day_at(now)).filter(|d| !there.contains(d)).map(|d| month_day(d as f64 * 86400.0)).collect();
    (!none.is_empty()).then(|| format!("{name} no file for the days that begin on {}: it is gone, or there was nothing to write.", none.join(", ")))
}
impl Index {
    /// The range up to now. `tick` hears how far it is and stops it with false.
    pub fn load(dir: &Path, range: usize, now: f64, tick: &mut dyn FnMut(f32) -> bool) -> Option<Index> {
        let secs = RANGES[range].1;
        let from = if secs.is_finite() { now - secs } else { kept_from(dir, &ACTIONS, now) };
        let mut x = Index { dir: dir.into(), range, from, rows: Many::default(), whats: Many::default(), files: vec![], texts: HashSet::new(), keys: HashMap::new(), open: HashMap::new(), stuck: HashMap::new(), broken: 0, no_start: 0, unread: vec![] };
        x.read(tick).then_some(x)
    }
    /// The start of a range that slides with the clock.
    fn since(&self, range: usize, now: f64) -> f64 {
        let s = RANGES[range].1;
        if s.is_finite() { (now - s).max(self.from) } else { self.from }
    }
    /// A file is gone or started over: what was read is no longer what is there.
    fn stale(&self) -> bool {
        self.files.iter().any(|f| std::fs::metadata(&f.path).map_or(true, |m| f.at.is_some_and(|a| m.len() < a)))
    }
    /// What was added since the last read. None = read it all again; else whether anything was.
    pub fn look(&mut self) -> Option<bool> {
        if self.stale() {
            return None;
        }
        // `whats` grows too when an app in front that did not respond is over: no row comes or goes then
        let was = (self.rows.len(), self.open.len(), self.broken, self.unread.len(), self.whats.len());
        self.read(&mut |_| true);
        Some(was != (self.rows.len(), self.open.len(), self.broken, self.unread.len(), self.whats.len()))
    }
    fn read(&mut self, tick: &mut dyn FnMut(f32) -> bool) -> bool {
        let since = self.from - SLACK;
        self.unread.clear();
        for (log, name) in ACTIONS.into_iter().enumerate() {
            for (path, day) in files(&self.dir.join("store"), name) {
                let known = self.files.iter().position(|f| f.path == path);
                if (day + 1) as f64 * 86400.0 <= since || known.is_some_and(|i| self.files[i].at.is_some()) {
                    continue;
                }
                let at = Some(if day as f64 * 86400.0 >= since || log > 0 { 0 } else { seek(&path, &|h| h.ts < since).unwrap_or(0) });
                match known {
                    Some(i) => self.files[i].at = at,
                    None => self.files.push(Src { path, at, log }),
                }
            }
        }
        let left = |f: &Src| f.at.map_or(0, |a| std::fs::metadata(&f.path).map_or(0, |m| m.len()).saturating_sub(a));
        let all = self.files.iter().map(left).sum::<u64>().max(1);
        let (mut done, mut late, mut b) = (0u64, Vec::new(), Vec::new());
        for i in 0..self.files.len() {
            let Some(mut at) = self.files[i].at else { continue };
            let (path, log) = (self.files[i].path.clone(), self.files[i].log);
            let mut fs = match std::fs::File::open(&path) {
                Ok(f) => f,
                Err(e) => {
                    self.not_read(&path, &e);
                    continue;
                }
            };
            loop {
                b.clear();
                if let Err(e) = fs.seek(SeekFrom::Start(at)).and_then(|_| (&mut fs).take(PART).read_to_end(&mut b)) {
                    self.not_read(&path, &e);
                    break;
                }
                // a line still being written waits for the next look
                let end = b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
                if end == 0 {
                    // no line is this long: a damaged part is passed over
                    if b.len() as u64 == PART {
                        (at, self.broken) = (at + PART, self.broken + 1);
                        continue;
                    }
                    break;
                }
                let mut o = at;
                for l in b[..end].split_inclusive(|c| *c == b'\n') {
                    if !l.iter().all(|c| c.is_ascii_whitespace()) && !self.line(l, log, i as u16, o as u32, &mut late) {
                        self.broken += 1;
                    }
                    o += l.len() as u64;
                }
                (at, done) = (at + end as u64, done + end as u64);
                if !tick((done as f64 / all as f64) as f32) {
                    return false;
                }
            }
            self.files[i].at = Some(at);
        }
        self.late(late);
        true
    }
    fn not_read(&mut self, p: &Path, e: &std::io::Error) {
        let day = p.file_stem().and_then(|n| n.to_str()).and_then(|n| paceline::util::parse_day(&n[n.len().saturating_sub(10)..]));
        self.unread.push(format!("{} could not be read ({e}).", cap(&day.map_or("A part of the log".into(), day_words))));
    }
    fn text(&mut self, x: &str) -> Arc<str> {
        if let Some(t) = self.texts.get(x) {
            return t.clone();
        }
        let t: Arc<str> = x.into();
        self.texts.insert(t.clone());
        t
    }
    fn what(&mut self, r: &Line) -> u32 {
        self.what_of([&r.kind, &r.feature, &r.exe, &r.reason, r.action.get()], &r.before)
    }
    /// Kind, part, program, reason and action (as it is written), and what was there before.
    fn what_of(&mut self, t: [&str; 5], before: &str) -> u32 {
        let t = t.map(|x| self.text(x));
        let by_handle = before == paceline::actuate::PAUSED_BY_HANDLE;
        let key = ([0, 1, 2, 3, 4].map(|i| t[i].as_ptr() as usize), by_handle);
        if let Some(w) = self.keys.get(&key) {
            return *w;
        }
        let action: Value = serde_json::from_str(&t[4]).unwrap_or_default();
        let did = if &*t[0] == "shadow" { would(&action, &t[2], Some(before)) } else { did(&action) };
        let did = self.text(&did);
        let cat = cat(&t[0], &action);
        let [kind, feature, exe, reason, _] = t;
        let reason = self.text(&words_of(&reason));
        let w = self.whats.push(What { kind, feature, exe, reason, did, cat, by_handle });
        self.keys.insert(key, w);
        w
    }
    /// The changes of a line that stands for many: (number, process, what).
    fn lives(&mut self, m: &Batch) -> Vec<(u64, u32, u32)> {
        let (act, cores) = (serde_json::json!(m.act).to_string(), serde_json::json!({"cpu_sets": m.cores}).to_string());
        let mut seen: HashMap<&str, [Option<u32>; 2]> = HashMap::new();
        let mut v = Vec::with_capacity(m.new.len() * 2);
        for n in &m.new {
            let (id, pid, _, exe) = n.who();
            let w = *seen.entry(exe).or_insert_with(|| [Some(self.what_of(["live", &m.feature, exe, &m.reason, &act], "")), (!m.cores.is_empty()).then(|| self.what_of(["live", &m.feature, exe, &m.cores_why, &cores], ""))]);
            v.extend(w.iter().flatten().enumerate().map(|(i, w)| (id + i as u64, pid, *w)));
        }
        v
    }
    fn many(&mut self, m: &Batch, file: u16, off: u32, late: &mut Vec<Late>) {
        let ts = m.ts as u32;
        for (id, pid, what) in self.lives(m) {
            let i = self.rows.push(Row { id, ts, end: 0, pid, what, end_what: NONE, off, end_off: 0, file, end_file: 0 });
            self.open.insert(id, i);
        }
        let mut last: Option<(&str, u32)> = None;
        for (id, of, exe) in m.ends() {
            let what = match last {
                Some((e, w)) if e == exe => w,
                _ => self.what_of(["dropped", &m.feature, exe, &paceline::shadow::exited(exe), "{\"restrain\":\"calm\"}"], ""),
            };
            last = Some((exe, what));
            match self.open.remove(&of) {
                Some(i) => self.close(i, ts, what, file, off),
                None => late.push(Late { of, id, ts, pid: 0, what, off, file }),
            }
        }
    }
    /// An app in front that did not respond: written when it began and again when it was over.
    fn seen(&mut self, s: &Stuck, file: u16, off: u32) {
        let i = match self.stuck.get(&(s.ts, s.pid)) {
            Some(i) => *i,
            None => {
                let full = s.full.iter().map(|k| if k == "cpu" { "CPU" } else { k }).collect::<Vec<_>>().join(" and ");
                let what = self.seen_as(s, format!("Windows had no answer from it for 5 s or more{}", if full.is_empty() { String::new() } else { format!("; the PC was short of {full} then") }));
                let i = self.rows.push(Row { id: OTHER_LOG | (file as u64) << 40 | off as u64, ts: s.ts as u32, end: 0, pid: s.pid, what, end_what: NONE, off, end_off: 0, file, end_file: 0 });
                self.stuck.insert((s.ts, s.pid), i);
                i
            }
        };
        if let Some((secs, words)) = s.over() {
            let what = self.seen_as(s, cap(words));
            self.close(i, (s.ts + secs) as u32, what, file, off);
        }
    }
    fn seen_as(&mut self, s: &Stuck, reason: String) -> u32 {
        let did = self.text("did not respond");
        self.whats.push(What { kind: SEEN.into(), feature: "stuck".into(), exe: s.exe.as_str().into(), reason: reason.into(), did, cat: 5, by_handle: false })
    }
    /// One line into the rows; false = it cannot be read.
    fn line(&mut self, l: &[u8], log: usize, file: u16, off: u32, late: &mut Vec<Late>) -> bool {
        if log == 0 {
            if let Some(m) = batch_of(l) {
                self.many(&m, file, off, late);
                return true;
            }
        }
        if log == 2 {
            if l.windows(STUCK.len()).any(|w| w == STUCK) {
                let s = serde_json::from_slice::<Value>(l).ok().as_ref().and_then(Stuck::of);
                return s.map(|s| self.seen(&s, file, off)).is_some();
            }
            if !l.windows(RESTART.len()).any(|w| w == RESTART) {
                return true;
            }
            let Ok(e) = serde_json::from_slice::<Value>(l) else { return false };
            let (Some(ts), Some((ok, why))) = (e["ts"].as_f64(), paceline::explorer::told(&e)) else { return false };
            let did = self.text("restarted Explorer");
            let what = self.whats.push(What { kind: if ok { "live" } else { "failed" }.into(), feature: "explorer".into(), exe: "explorer.exe".into(), reason: why.into(), did, cat: if ok { 4 } else { 6 }, by_handle: false });
            self.rows.push(Row { id: OTHER_LOG | (file as u64) << 40 | off as u64, ts: ts as u32, end: 0, pid: 0, what, end_what: NONE, off, end_off: 0, file, end_file: 0 });
            return true;
        }
        if log == 1 {
            let Ok(c) = serde_json::from_slice::<Clean>(l) else { return false };
            let kind = if c.left_out { "shadow" } else { "live" };
            let reason: Arc<str> = if c.left_out { "left out on purpose, to measure whether cleaning helps".into() } else { format!("memory {:.0}% in use", c.used_pct).into() }; // plain: why something was done, a sentence of then
            let did = self.text(if c.left_out { "left the memory as it is" } else { "dropped cached files from memory" });
            let w = What { kind: kind.into(), feature: "memory".into(), exe: "system".into(), reason, did, cat: if c.left_out { 5 } else { 4 }, by_handle: false };
            let what = self.whats.push(w);
            self.rows.push(Row { id: OTHER_LOG | (file as u64) << 40 | off as u64, ts: c.ts as u32, end: 0, pid: 0, what, end_what: NONE, off, end_off: 0, file, end_file: 0 });
            return true;
        }
        let Some((id, ts, pid, what, of, live)) = parse(l, |r| (r.id, r.ts as u32, r.pid, self.what(&r), r.undo_of, r.kind == "live")) else { return false };
        match of {
            Some(of) => match self.open.remove(&of) {
                Some(i) => self.close(i, ts, what, file, off),
                None => late.push(Late { of, id, ts, pid, what, off, file }),
            },
            None => {
                let i = self.rows.push(Row { id, ts, end: 0, pid, what, end_what: NONE, off, end_off: 0, file, end_file: 0 });
                if live {
                    self.open.insert(id, i);
                }
            }
        }
        true
    }
    fn close(&mut self, i: u32, ts: u32, what: u32, file: u16, off: u32) {
        let r = self.rows.get_mut(i);
        (r.end, r.end_what, r.end_file, r.end_off) = (ts, what, file, off);
    }
    /// The ends whose change is not among the open ones: it was read already (closed twice, or the clock was set back), it is
    /// further up in the log, or it is gone: then the end is a row of its own.
    fn late(&mut self, late: Vec<Late>) {
        if late.is_empty() {
            return;
        }
        let mut want: HashMap<u64, Option<u32>> = late.iter().map(|l| (l.of, None)).collect();
        for (i, r) in self.rows.iter().enumerate() {
            if let Some(w) = want.get_mut(&r.id) {
                *w = Some(i as u32);
            }
        }
        let mut up = Vec::new();
        for l in late {
            match want[&l.of] {
                Some(i) if self.rows.get(i).end_what == NONE => {
                    self.open.remove(&l.of);
                    self.close(i, l.ts, l.what, l.file, l.off);
                }
                Some(_) => self.alone(l),
                None => up.push(l),
            }
        }
        up.sort_by_key(|l| (l.of, l.id));
        self.starts(up);
    }
    fn alone(&mut self, l: Late) {
        self.rows.push(Row { id: l.id, ts: l.ts, end: 0, pid: l.pid, what: l.what, end_what: NONE, off: l.off, end_off: 0, file: l.file, end_file: 0 });
    }
    /// Looks further up in the log for the changes these end (by their number, which only grows).
    fn starts(&mut self, up: Vec<Late>) {
        let first = |p: &Path| -> Option<u64> {
            let mut b = Vec::new();
            std::fs::File::open(p).ok()?.take(1 << 20).read_to_end(&mut b).ok()?;
            b.split(|c| *c == b'\n').find_map(|l| batch_of(l).map(|m| m.first()).or_else(|| serde_json::from_slice::<Head>(l).ok().map(|h| h.id)))
        };
        let fs: Vec<(PathBuf, u64)> = if up.is_empty() { vec![] } else { files(&self.dir.join("store"), "journal").into_iter().filter_map(|f| first(&f.0).map(|i| (f.0, i))).collect() };
        let mut up = up.into_iter().peekable();
        while let Some(of) = up.peek().map(|l| l.of) {
            let k = fs.iter().rposition(|f| f.1 <= of);
            let gone = |x: &mut Index, l: Late| {
                x.no_start += 1;
                x.alone(l);
            };
            let Some(k) = k else {
                gone(self, up.next().unwrap());
                continue;
            };
            let next = fs.get(k + 1).map_or(u64::MAX, |f| f.1);
            let path = &fs[k].0;
            let (mut at, mut b) = (seek(path, &|h| h.id < of).unwrap_or(0), Vec::new());
            let file = match self.files.iter().position(|f| f.path == *path) {
                Some(i) => i,
                None => {
                    self.files.push(Src { path: path.clone(), at: None, log: 0 });
                    self.files.len() - 1
                }
            } as u16;
            'file: loop {
                b.clear();
                let got = std::fs::File::open(path).and_then(|mut f| {
                    f.seek(SeekFrom::Start(at))?;
                    f.take(1 << 18).read_to_end(&mut b)
                });
                let end = b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
                if got.is_err() || end == 0 {
                    // the end of this file: what it should have held is gone
                    while up.peek().is_some_and(|l| l.of < next) {
                        gone(self, up.next().unwrap());
                    }
                    break;
                }
                let mut o = at;
                for l in b[..end].split_inclusive(|c| *c == b'\n') {
                    // (a line of many has the highest of its numbers first: one that is all lower is passed over)
                    let found: Vec<(u64, u32, u32, u32)> = match batch_of(l) {
                        Some(m) if up.peek().is_some_and(|w| w.of > m.id) => vec![],
                        Some(m) => self.lives(&m).into_iter().map(|(id, pid, what)| (id, m.ts as u32, pid, what)).collect(),
                        None => parse(l, |r| (r.id, r.ts as u32, r.pid, self.what(&r))).into_iter().collect(),
                    };
                    for (id, ts, pid, what) in found {
                        while up.peek().is_some_and(|w| w.of < id) {
                            gone(self, up.next().unwrap());
                        }
                        if up.peek().is_some_and(|w| w.of == id) {
                            let w = up.next().unwrap();
                            self.rows.push(Row { id, ts, end: w.ts, pid, what, end_what: w.what, off: o as u32, end_off: w.off, file, end_file: w.file });
                            while up.peek().is_some_and(|w| w.of == id) {
                                self.alone(up.next().unwrap());
                            }
                            // the next one far on, or in the next file: found faster by halves
                            if up.peek().is_some_and(|w| w.of > id + 5000 || w.of >= next) {
                                break 'file;
                            }
                        }
                        if up.peek().is_none() {
                            return;
                        }
                    }
                    o += l.len() as u64;
                }
                at += end as u64;
            }
        }
    }
}
/// A line's start near the first line that is not `before` (never after it), by halves: the lines are in order.
fn seek(p: &Path, before: &dyn Fn(&Head) -> bool) -> std::io::Result<u64> {
    let mut f = std::fs::File::open(p)?;
    let (mut lo, mut hi) = (0, f.metadata()?.len());
    let mut b = Vec::new();
    while hi - lo > 1 << 17 {
        let mid = lo + (hi - lo) / 2;
        b.clear();
        f.seek(SeekFrom::Start(mid))?;
        (&mut f).take(1 << 16).read_to_end(&mut b)?;
        let mut o = mid;
        let mut found = None;
        for (i, l) in b.split_inclusive(|c| *c == b'\n').enumerate() {
            if i > 0 && l.ends_with(b"\n") {
                if let Ok(h) = serde_json::from_slice::<Head>(l) {
                    found = Some((o, h));
                    break;
                }
            }
            o += l.len() as u64;
        }
        match found {
            Some((o, h)) if o < hi && before(&h) => lo = o,
            _ => hi = mid,
        }
    }
    Ok(lo)
}

// ---------- what the page asks for ----------

/// One narrowing of the time: from .. to (both included). With a third number only what a picture that began there
/// counted in it (`shown_at`), so that a click on a column lists the actions the column says; without, all that began or ended in it.
pub type Pick = (u32, u32, Option<u32>);

fn picks(p: &[Pick], r: &Row) -> bool {
    p.iter().all(|&(a, b, t0)| match t0 {
        Some(t0) => (a.max(t0) as f64..=b as f64).contains(&shown_at(r, t0 as f64)),
        None => (a..=b).contains(&r.ts) || r.end_what != NONE && (a..=b).contains(&r.end),
    })
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Ask {
    pub dir: PathBuf,
    pub range: usize,
    /// only what was done or ended from .. to (both included)
    pub window: Option<(u32, u32)>,
    /// how the window came to be, when a column was clicked
    pub picked: Vec<Pick>,
    pub exe: Option<String>,
    pub part: Option<String>,
    /// a bit for each of CATS that is not shown
    pub hide: u8,
    pub ended: usize,
    pub find: String,
    pub group: usize,
    pub sort: usize,
    pub desc: bool,
    pub data: bool,
    pub log: usize,
    /// the picture: how many steps its width has room for, how many programs get a line of their own
    pub bins: usize,
    pub lanes: usize,
}
#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub n: usize,
    pub cats: [usize; 7],
}
/// One stored line: when, and where it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raw {
    ts: u32,
    off: u32,
    file: u16,
}
/// One program's line in the picture.
#[derive(Clone, Default)]
pub struct Lane {
    pub name: String,
    /// none = the rest, together
    pub exe: Option<String>,
    pub n: usize,
    /// per step: how many of each colour began, and the colour that was in place (its number + 1)
    pub began: Vec<[u32; 7]>,
    pub held: Vec<u8>,
}
#[derive(Clone, Default)]
pub struct Pic {
    pub t0: f64,
    pub t1: f64,
    /// seconds a column, and the first column's start
    pub slot: f64,
    pub c0: f64,
    pub cols: Vec<[u32; 7]>,
    pub lanes: Vec<Lane>,
    pub rest: usize,
}
/// What the page shows for an `Ask`.
pub struct View {
    pub ask: Ask,
    pub now: f64,
    pub from: f64,
    rows: Many<Row>,
    whats: Many<What>,
    files: Arc<Vec<PathBuf>>,
    /// the table: rows by number, a group's heading as HEAD + its number
    items: Vec<u32>,
    pub groups: Vec<Group>,
    /// actions shown, and in the range before any filter
    pub n: usize,
    pub all: usize,
    /// of these, what was only seen (an app that did not respond): no action
    pub seen: (usize, usize),
    /// per colour, under every other filter
    pub cats: [usize; 7],
    pub raw: Vec<Raw>,
    pub pic: Pic,
    /// what is left out and why
    pub notes: Vec<String>,
}
const HEAD: u32 = 1 << 31;
pub enum Item<'v> {
    Head(&'v Group),
    Act(&'v Row),
}
impl View {
    /// Lines of the table, or of the plain data.
    pub fn len(&self) -> usize {
        if self.ask.data { self.raw.len() } else { self.items.len() }
    }
    pub fn item(&self, i: usize) -> Item<'_> {
        match self.items[i] {
            g if g & HEAD > 0 => Item::Head(&self.groups[(g & !HEAD) as usize]),
            r => Item::Act(self.rows.get(r)),
        }
    }
    /// The heading a line stands under.
    pub fn head_of(&self, i: usize) -> Option<&Group> {
        self.items[..=i].iter().rev().find(|g| **g & HEAD > 0).map(|g| &self.groups[(g & !HEAD) as usize])
    }
    pub fn rows(&self) -> impl Iterator<Item = &Row> {
        self.items.iter().filter(|i| **i & HEAD == 0).map(|i| self.rows.get(*i))
    }
    pub fn what(&self, r: &Row) -> &What {
        self.whats.get(r.what)
    }
    pub fn end(&self, r: &Row) -> Option<&What> {
        (r.end_what != NONE).then(|| self.whats.get(r.end_what))
    }
    pub fn done(&self, r: &Row) -> String {
        self.what(r).done(failed(&self.whats, r))
    }
    pub fn cat(&self, r: &Row) -> usize {
        cat_of(&self.whats, r)
    }
    /// How it ended: ENDED's number.
    pub fn ended(&self, r: &Row) -> usize {
        ended(&self.whats, r)
    }
    /// The number the log gave it.
    pub fn number(r: &Row) -> String {
        if r.id & OTHER_LOG > 0 { "-".into() } else { r.id.to_string() }
    }
    /// In the picture where it began; where it ended when it began before.
    pub fn at(&self, r: &Row) -> f64 {
        shown_at(r, self.pic.t0)
    }
    fn key(&self, i: usize) -> Option<(u64, u32, u32)> {
        if self.ask.data { self.raw.get(i).map(|r| (0, r.ts, r.off)) } else { self.items.get(i).map(|x| if x & HEAD > 0 { (u64::MAX, *x, 0) } else { (self.rows.get(*x).id, 0, 0) }) }
    }
}
fn shown_at(r: &Row, t0: f64) -> f64 {
    if (r.ts as f64) < t0 && r.end_what != NONE { r.end as f64 } else { r.ts as f64 }
}
/// The change was written down first and then did not happen.
fn failed(w: &Many<What>, r: &Row) -> bool {
    r.end_what != NONE && &*w.get(r.end_what).kind == "failed"
}
fn cat_of(w: &Many<What>, r: &Row) -> usize {
    if failed(w, r) { 6 } else { w.get(r.what).cat as usize }
}
fn ended(w: &Many<What>, r: &Row) -> usize {
    let a = w.get(r.what);
    let e = if &*a.kind != "live" { a } else if r.end_what != NONE { w.get(r.end_what) } else if matches!(&*a.feature, "memory" | "explorer") { return 5 } else { return 1 };
    match &*e.kind {
        "undo" => 2,
        "dropped" if ["exited", " is gone", " is now "].iter().any(|x| e.reason.contains(x)) => 3,
        "dropped" if e.reason.ends_with(paceline::shadow::NOTHING_LEFT) => 5,
        "dropped" | "unrestorable" => 4,
        _ => 5,
    }
}
/// Each text's place in the alphabet (alike texts have the same).
fn ranks(t: Vec<String>) -> Vec<i64> {
    let mut u: Vec<&String> = t.iter().collect();
    u.sort_unstable();
    u.dedup();
    t.iter().map(|x| u.binary_search(&x).unwrap_or(0) as i64).collect()
}

impl Index {
    pub fn view(&self, q: &Ask, now: f64) -> View {
        let from = if q.data && q.log > 0 && RANGES[q.range].1.is_infinite() { kept_from(&self.dir, &[LOGS[q.log].0], now) } else { self.since(q.range, now) };
        let find = q.find.trim().to_lowercase();
        let w = &self.whats;
        // what a row's shared part alone decides, once for all its rows
        let same = |a: &Option<String>, b: &str| a.as_ref().is_none_or(|a| a.eq_ignore_ascii_case(b));
        let fits: Vec<bool> = w.iter().map(|x| same(&q.exe, &x.exe) && same(&q.part, &x.part())).collect();
        let hit = |t: String| t.to_lowercase().contains(&find);
        let found: Vec<bool> = if find.is_empty() { vec![] } else { w.iter().map(|x| hit(format!("{}\n{}\n{}\n{}", x.app(), x.done(false), x.reason, x.part()))).collect() };
        let picked = if q.picked.is_empty() { q.window.iter().map(|w| (w.0, w.1, None)).collect() } else { q.picked.clone() };
        let has_end = |r: &Row| r.end_what != NONE;
        let (mut n, mut all, mut cats, mut ahead, mut seen) = (0, 0, [0; 7], 0, (0, 0));
        let mut keep: Vec<u32> = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            if (r.ts as f64) < from && !(has_end(r) && r.end as f64 >= from) {
                continue;
            }
            // the clock was set back (a row of this very minute is only newer than the look)
            if r.ts as f64 > now + 60.0 {
                ahead += 1;
                continue;
            }
            all += 1;
            let only = w.get(r.what).seen() as usize;
            seen.1 += only;
            if !fits[r.what as usize] || !picks(&picked, r) || q.ended > 0 && ended(w, r) != q.ended {
                continue;
            }
            if !find.is_empty() && !found[r.what as usize] && !(has_end(r) && found[r.end_what as usize]) && !r.pid.to_string().contains(&find) {
                continue;
            }
            let c = cat_of(w, r);
            cats[c] += 1;
            if q.hide >> c & 1 == 0 {
                n += 1;
                seen.0 += only;
                keep.push(i as u32);
            }
        }
        let files: Vec<PathBuf> = self.files.iter().map(|f| f.path.clone()).collect();
        let mut v = View { ask: q.clone(), now, from, rows: self.rows.clone(), whats: w.clone(), files: Arc::new(files), items: vec![], groups: vec![], n, all, seen, cats, raw: vec![], pic: Pic::default(), notes: self.notes(from, now, q) };
        if ahead > 0 && !(q.data && q.log > 0) {
            v.notes.push(format!("{} stamped later than now, as the PC's clock was set back: shown when that time comes.", count2(ahead, "action is", "actions are")));
        }
        v.pic = self.picture(&keep, q, from, now);
        if q.data {
            if q.log == 0 { v.raw = self.raw(&keep, from, q) } else { self.other(&mut v, &find) }
            v.raw.sort_unstable_by_key(|r| (r.ts, r.file, r.off));
            // a line that stands for many actions is there once
            v.raw.dedup();
            if q.desc || q.sort != 0 {
                v.raw.reverse();
            }
            // the picture's words count the actions, not the lines
            v.items = keep;
        } else {
            self.table(&mut v, keep);
        }
        v
    }
    /// The lines of these actions (a memory clean and a restart have their one line in another log), each in the range by its
    /// own time.
    fn raw(&self, keep: &[u32], from: f64, q: &Ask) -> Vec<Raw> {
        let ok = |t: u32| t as f64 >= from && q.window.is_none_or(|(a, b)| t >= a && t <= b);
        let mut v = Vec::new();
        for r in keep.iter().map(|i| self.rows.get(*i)) {
            v.extend(ok(r.ts).then_some(Raw { ts: r.ts, off: r.off, file: r.file }));
            v.extend((r.end_what != NONE && ok(r.end)).then_some(Raw { ts: r.end, off: r.end_off, file: r.end_file }));
        }
        v
    }
    /// The lines of another log: few, read as they are asked for.
    fn other(&self, v: &mut View, find: &str) {
        let q = &v.ask;
        let mut fs = (*v.files).clone();
        let mut broken = 0;
        // a choke that runs is written down every minute: its last line counts, and the time it lasted, not when it began
        let spans = matches!(q.log, 2 | 3);
        let mut last: HashMap<u64, Option<Raw>> = HashMap::new();
        for (p, day) in files(&self.dir.join("store"), LOGS[q.log].0) {
            if (day + 1) as f64 * 86400.0 <= v.from {
                continue;
            }
            let b = match std::fs::read(&p) {
                Ok(b) => b,
                Err(e) => {
                    v.notes.push(format!("{} could not be read ({e}).", cap(&day_words(day))));
                    continue;
                }
            };
            let (file, mut o) = (fs.len() as u16, 0);
            for l in b.split_inclusive(|c| *c == b'\n').filter(|l| l.ends_with(b"\n")) {
                let found = || find.is_empty() || String::from_utf8_lossy(l).to_lowercase().contains(find);
                match serde_json::from_slice::<Head>(l) {
                    Ok(h) if spans => {
                        let to = h.end.or(h.seen).unwrap_or(h.ts).max(h.ts);
                        let fits = to >= v.from && q.window.is_none_or(|(a, b)| to >= a as f64 && h.ts <= b as f64) && found();
                        last.insert(h.ts as u64, fits.then_some(Raw { ts: h.ts as u32, off: o, file }));
                    }
                    Ok(h) if h.ts >= v.from && q.window.is_none_or(|(a, b)| h.ts >= a as f64 && h.ts <= b as f64) && found() => v.raw.push(Raw { ts: h.ts as u32, off: o, file }),
                    Err(_) if !l.iter().all(|c| c.is_ascii_whitespace()) => broken += 1,
                    _ => {}
                }
                o += l.len() as u32;
            }
            fs.push(p);
        }
        v.raw.extend(last.into_values().flatten());
        if broken > 0 {
            v.notes.push(damaged(broken));
        }
        v.files = Arc::new(fs);
    }
    /// The rows in their order, under their headings.
    fn table(&self, v: &mut View, keep: Vec<u32>) {
        let (q, w, now) = (v.ask.clone(), &self.whats, v.now);
        let exe = |w: &Many<What>| ranks(w.iter().map(|x| x.app().to_lowercase()).collect());
        let done = |w: &Many<What>| ranks([false, true].into_iter().flat_map(|f| w.iter().map(move |x| x.done(f))).collect());
        let end_ok = |r: &Row| r.end_what != NONE;
        let done_at = |r: &Row| r.what as usize + if failed(w, r) { w.len() } else { 0 };
        let none = Vec::new();
        let by = match q.sort {
            1 => exe(w),
            3 => done(w),
            4 | 7 => ranks(w.iter().map(|x| x.reason.to_lowercase()).collect()),
            6 => ranks(w.iter().map(|x| x.part()).collect()),
            _ => none.clone(),
        };
        let key = |r: &Row| match q.sort {
            1 | 4 | 6 => by[r.what as usize],
            2 => r.pid as i64,
            3 => by[done_at(r)],
            5 => match ended(w, r) {
                5 => -1,
                1 => now as i64 - r.ts as i64,
                _ if end_ok(r) => r.end as i64 - r.ts as i64,
                _ => -1,
            },
            7 => if end_ok(r) { by[r.end_what as usize] } else { -1 },
            8 => (r.id & !OTHER_LOG) as i64,
            _ => 0,
        };
        // the groups: by their time for a moment and an hour, else the largest first
        let part = match q.group {
            1 => exe(w),
            2 => done(w),
            3 => ranks(w.iter().map(|x| shared_why(&x.exe, &x.reason)).collect()),
            _ => none,
        };
        // the clock's distance from UTC, asked once an hour of the log: it asks Windows
        let zone: std::cell::RefCell<HashMap<u32, i64>> = Default::default();
        let hour = |t: u32| (t as i64 + *zone.borrow_mut().entry(t / 3600).or_insert_with(|| paceline::util::local_offset_secs(t as u64))).div_euclid(3600);
        let group = |r: &Row| match q.group {
            1 | 3 => part[r.what as usize],
            2 => part[done_at(r)],
            4 => r.ts as i64,
            5 => hour(r.ts),
            _ => 0,
        };
        let newest = q.sort != 0 || q.desc;
        let mut place: HashMap<i64, i64> = HashMap::new();
        if q.group > 0 {
            let mut g: HashMap<i64, (Group, i64)> = HashMap::new();
            for r in keep.iter().map(|i| self.rows.get(*i)) {
                let k = group(r);
                let e = g.entry(k).or_insert_with(|| {
                    let x = w.get(r.what);
                    let name = match q.group {
                        1 => x.app().to_string(),
                        2 => x.done(failed(w, r)),
                        3 => cap(&shared_why(&x.exe, &x.reason)),
                        4 => format!("{} {}", month_day(r.ts as f64), hms(r.ts as f64)),
                        _ => {
                            let l = local(r.ts as f64);
                            format!("{}, {:02}:00 to {:02}:00", month_day(r.ts as f64), l.h, (l.h + 1) % 24)
                        }
                    };
                    (Group { name, n: 0, cats: [0; 7] }, k)
                });
                e.0.n += 1;
                e.0.cats[cat_of(w, r)] += 1;
            }
            let mut g: Vec<(Group, i64)> = g.into_values().collect();
            match q.group {
                4 | 5 => g.sort_by_key(|x| if newest { -x.1 } else { x.1 }),
                _ => g.sort_by(|a, b| b.0.n.cmp(&a.0.n).then(a.1.cmp(&b.1))),
            }
            place = g.iter().enumerate().map(|(i, x)| (x.1, i as i64)).collect();
            v.groups = g.into_iter().map(|x| x.0).collect();
        }
        let mut order: Vec<(i64, i64, i64, i64, u32)> = keep.into_iter().map(|i| {
            let r = self.rows.get(i);
            let (k, t, id) = (key(r), r.ts as i64, (r.id & !OTHER_LOG) as i64);
            let (t, id) = if newest { (-t, -id) } else { (t, id) };
            (if q.group > 0 { place[&group(r)] } else { 0 }, if q.desc { -k } else { k }, t, id, i)
        }).collect();
        order.sort_unstable();
        let mut last = -1;
        for (g, _, _, _, i) in order {
            if q.group > 0 && g != last {
                v.items.push(HEAD | g as u32);
                last = g;
            }
            v.items.push(i);
        }
    }
    fn picture(&self, keep: &[u32], q: &Ask, from: f64, now: f64) -> Pic {
        let w = &self.whats;
        // a moment is drawn with what is around it: 5 minutes at least
        let (t0, t1) = match q.window {
            Some((a, b)) => {
                let (a, b) = (a as f64, b as f64 + 1.0);
                let more = ((300.0 - (b - a)) / 2.0).max(0.0);
                (a - more, b + more)
            }
            None => (from, now.max(from + 60.0)),
        };
        let (span, bins) = (t1 - t0, q.bins.clamp(40, 600));
        let slot = if span > 93_600.0 {
            [3600.0, 10800.0, 21600.0].into_iter().find(|s| span / s <= bins as f64 * 0.7).unwrap_or(86400.0)
        } else {
            [10.0, 60.0, 300.0, 900.0].into_iter().find(|s| span / s <= 24.5).unwrap_or(3600.0)
        };
        let off = paceline::util::local_offset_secs(t0.max(0.0) as u64) as f64;
        let c0 = ((t0 + off) / slot).floor() * slot - off;
        let mut p = Pic { t0, t1, slot, c0, cols: vec![[0; 7]; (((t1 - c0) / slot).ceil() as usize).max(1)], ..Default::default() };
        // the programs with the most actions, by name whatever its case
        let exe: Vec<String> = w.iter().map(|x| x.exe.to_ascii_lowercase()).collect();
        let mut count: HashMap<&str, (usize, u32)> = HashMap::new();
        for r in keep.iter().map(|i| self.rows.get(*i)) {
            count.entry(&exe[r.what as usize]).or_insert((0, r.what)).0 += 1;
        }
        let mut top: Vec<(&str, (usize, u32))> = count.into_iter().collect();
        top.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(b.0)));
        // one more line for the rest, unless the rest is one program
        let lanes = if top.len() <= q.lanes { top.len() } else { q.lanes - 1 };
        let empty = |name: String, exe: Option<String>, n| Lane { name, exe, n, began: vec![[0; 7]; bins], held: vec![0; bins] };
        p.lanes = top[..lanes].iter().map(|(k, (n, x))| empty(w.get(*x).app().to_string(), Some(k.to_string()), *n)).collect();
        if top.len() > lanes {
            p.rest = top.len() - lanes;
            p.lanes.push(empty(count2(p.rest, "other program", "other programs"), None, top[lanes..].iter().map(|x| x.1 .0).sum()));
        }
        let place: HashMap<&str, usize> = top[..lanes].iter().enumerate().map(|(i, x)| (x.0, i)).collect();
        let lane: Vec<usize> = exe.iter().map(|e| place.get(e.as_str()).copied().unwrap_or(lanes)).collect();
        let mut held = vec![[0i32; 7]; p.lanes.len() * (bins + 1)];
        let bin = |t: f64| (((t - t0) / span * bins as f64) as i64).clamp(0, bins as i64 - 1) as usize;
        for r in keep.iter().map(|i| self.rows.get(*i)) {
            let (c, l, t) = (cat_of(w, r), lane[r.what as usize], shown_at(r, t0));
            let k = (((t - c0) / slot) as usize).min(p.cols.len() - 1);
            if t >= t0 {
                p.cols[k][c] += 1;
                p.lanes[l].began[bin(t)][c] += 1;
            }
            let e = ended(w, r);
            if &*w.get(r.what).kind == "live" && e != 5 {
                let end = if e == 1 { t1 } else { r.end as f64 };
                if end > t0 && (r.ts as f64) < t1 {
                    held[l * (bins + 1) + bin(r.ts as f64)][c] += 1;
                    held[l * (bins + 1) + bin(end) + 1][c] -= 1;
                }
            }
        }
        for (l, h) in p.lanes.iter_mut().zip(held.chunks(bins + 1)) {
            let mut sum = [0i32; 7];
            for (i, d) in h[..bins].iter().enumerate() {
                (0..7).for_each(|c| sum[c] += d[c]);
                let top = (0..7).max_by_key(|c| (sum[*c], 7 - c)).unwrap();
                l.held[i] = if sum[top] > 0 { top as u8 + 1 } else { 0 };
            }
        }
        p
    }
    /// What is left out, and why.
    fn notes(&self, from: f64, now: f64, q: &Ask) -> Vec<String> {
        let mut v = Vec::new();
        if q.data && q.log > 0 {
            v.extend(no_file(&self.dir, LOGS[q.log].0, "this log has", from, now));
            return v;
        }
        let days = days_of(&self.dir, ACTIONS[0]);
        let today = day_at(now);
        match days.first() {
            None => v.push("No log of actions is on disk, so there is nothing to show from it.".into()),
            Some(first) => {
                if *first > day_at(from) {
                    v.push(format!("The log on disk starts at {}. Older days are gone, so what was done before is not shown.", day_hm(*first as f64 * 86400.0)));
                }
                for d in (*first).max(day_at(from))..=today {
                    if days.contains(&d) {
                        continue;
                    }
                    if d == today {
                        v.push(format!("{} to now has no file: it is gone, or Paceline did nothing since then.", day_hm(d as f64 * 86400.0)));
                    } else {
                        v.push(format!("{} is missing: the file of that day is gone, or Paceline did nothing then.", day_words(d)));
                    }
                }
            }
        }
        // one note for both: a quiet day has neither
        let none: Vec<String> = [(ACTIONS[1], "memory cleans have"), (ACTIONS[2], "times an app did not respond and restarts of Explorer have")].iter().filter_map(|(k, w)| no_file(&self.dir, k, w, from, now)).map(|n| n.trim_end_matches('.').to_string()).collect();
        v.extend((!none.is_empty()).then(|| none.join("; ") + "."));
        v.extend(self.unread.iter().cloned());
        if self.broken > 0 {
            v.push(damaged(self.broken));
        }
        if self.no_start > 0 {
            v.push(format!("{} of a change whose beginning is no longer on disk: shown by the time it ended.", count2(self.no_start, "row is the end", "rows are the end")));
        }
        v
    }
}
fn damaged(n: usize) -> String {
    format!("{} damaged and cannot be read, so {} left out.", count2(n, "line of the log is", "lines of the log are"), if n == 1 { "it is" } else { "they are" })
}

// ---------- the lines as they are stored ----------

/// Reads lines by their place, a part of a file in memory at a time.
struct Lines<'v> {
    files: &'v [PathBuf],
    open: Option<(u16, std::fs::File)>,
    from: u64,
    b: Vec<u8>,
    /// the next line stands before this one
    back: bool,
}
impl<'v> Lines<'v> {
    fn new(v: &'v View) -> Lines<'v> {
        let back = v.raw.first().zip(v.raw.last()).is_some_and(|(a, b)| a.ts > b.ts);
        Lines { files: &v.files, open: None, from: 0, b: vec![], back }
    }
    fn get(&mut self, r: &Raw) -> std::io::Result<String> {
        let off = r.off as u64;
        if self.open.as_ref().is_none_or(|o| o.0 != r.file) {
            self.open = Some((r.file, std::fs::File::open(&self.files[r.file as usize])?));
            self.b.clear();
        }
        let have = |s: &Self| {
            let i = off.checked_sub(s.from).filter(|i| *i < s.b.len() as u64)? as usize;
            s.b[i..].iter().position(|c| *c == b'\n').map(|n| (i, i + n))
        };
        let mut at = have(self);
        for size in [1u64 << 19, PART] {
            if at.is_none() {
                self.from = if self.back && size < PART { off.saturating_sub(size - (1 << 16)) } else { off };
                let f = &mut self.open.as_mut().unwrap().1;
                self.b.clear();
                f.seek(SeekFrom::Start(self.from))?;
                f.take(size).read_to_end(&mut self.b)?;
                at = have(self);
            }
        }
        let (a, b) = at.ok_or_else(|| std::io::Error::other("the log changed while it was read"))?;
        let t = String::from_utf8_lossy(&self.b[a..b]).trim_end().to_string();
        if t.starts_with('{') { Ok(t) } else { Err(std::io::Error::other("the log changed while it was read")) }
    }
}
/// A line's fields in their stored order, each as it is written.
struct Pairs(Vec<(String, Box<RawValue>)>);
impl<'de> Deserialize<'de> for Pairs {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Pairs;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Pairs, A::Error> {
                let mut v = Vec::new();
                while let Some(e) = m.next_entry()? {
                    v.push(e);
                }
                Ok(Pairs(v))
            }
        }
        d.deserialize_map(V)
    }
}
fn cell(raw: &str) -> String {
    let mut t = if raw == "null" { String::new() } else { serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw.to_string()) };
    // a text a spreadsheet would run as a formula stays a text; a number stays a number
    if t.starts_with(['=', '+', '-', '@', '\t', '\r']) && t.parse::<f64>().is_err() {
        t.insert(0, '\'');
    }
    if t.contains([',', '"', '\n', '\r']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t }
}
/// Every line of the view as CSV, a column for each field any of them has. Returns how many lines.
pub fn csv(v: &View, out: &mut dyn Write) -> std::io::Result<usize> {
    let read = |l: String| serde_json::from_str::<Pairs>(&l).map(|p| p.0).map_err(std::io::Error::other);
    let mut heads: Vec<String> = Vec::new();
    let mut lines = Lines::new(v);
    for r in &v.raw {
        for (i, (k, _)) in read(lines.get(r)?)?.iter().enumerate() {
            if !heads.contains(k) {
                heads.insert(i.min(heads.len()), k.clone());
            }
        }
    }
    let join = |c: Vec<String>| c.join(",") + "\r\n";
    out.write_all(join(heads.iter().map(|h| cell(h)).collect()).as_bytes())?;
    let mut lines = Lines::new(v);
    for r in &v.raw {
        let p = read(lines.get(r)?)?;
        out.write_all(join(heads.iter().map(|h| p.iter().find(|x| x.0 == *h).map_or(String::new(), |x| cell(x.1.get()))).collect()).as_bytes())?;
    }
    Ok(v.raw.len())
}
/// The CSV in a file: written beside it first, so a stop half way leaves no half file under its name.
pub fn save(v: &View, to: &Path) -> Result<usize, String> {
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let write = || -> std::io::Result<usize> {
        let mut f = std::io::BufWriter::with_capacity(1 << 18, std::fs::File::create(&part)?);
        f.write_all(b"\xef\xbb\xbf")?;
        let n = csv(v, &mut f)?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&part, to)?;
        Ok(n)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&part);
        e.to_string()
    })
}

// ---------- the page's state and the thread that reads for it ----------

pub struct Acted {
    pub range: usize,
    pub window: Option<(u32, u32)>,
    pub picked: Vec<Pick>,
    pub exe: Option<String>,
    pub part: Option<String>,
    pub hide: u8,
    pub ended: usize,
    pub group: usize,
    pub sort: usize,
    pub desc: bool,
    pub cols: u16,
    pub pick_cols: bool,
    pub hide_pic: bool,
    pub data: bool,
    pub log: usize,
    pub say: String,
    /// the line the table should start with
    first: usize,
    /// the line it starts with, how many are on screen
    pub top: Cell<usize>,
    pub seen: Cell<usize>,
    pub view: Option<Arc<View>>,
    /// the stored lines around the ones on screen: from which on
    lines: Option<(usize, Vec<String>)>,
    asked: Option<usize>,
    pub progress: f32,
    sent: Option<Ask>,
    /// a picture without a window reads by itself
    held: Option<Index>,
}
impl Default for Acted {
    fn default() -> Self {
        Acted { range: 2, window: None, picked: vec![], exe: None, part: None, hide: 0, ended: 0, group: 0, sort: 0, desc: true, cols: COLS_STD, pick_cols: false, hide_pic: false, data: false, log: 0, say: String::new(), first: 0, top: Cell::new(0), seen: Cell::new(0), view: None, lines: None, asked: None, progress: 0.0, sent: None, held: None }
    }
}
/// The search field.
pub const FIND: &str = "in-acted";
/// The table's scroll bar.
pub const BAR: &str = "acted-bar";
impl Acted {
    /// Only what a column of this picture counts, of what is listed now.
    pub fn pick(&mut self, (a, b): (u32, u32), t0: f64) {
        if self.picked.is_empty() {
            self.picked.extend(self.window.map(|w| (w.0, w.1, None)));
        }
        self.picked.push((a, b, Some(t0.max(0.0).ceil() as u32)));
        self.window = Some((a, b));
    }
    /// When what is listed was, for the Time chip: the moment that was opened, narrowed by each column clicked after it. Of
    /// two times where one holds the other the shorter one says it all; else both hold.
    pub fn times(&self) -> Vec<(u32, u32)> {
        let all: Vec<(u32, u32)> = if self.picked.is_empty() { self.window.into_iter().collect() } else { self.picked.iter().map(|p| (p.0, p.1)).collect() };
        let holds = |x: &(u32, u32), y: &(u32, u32)| x.0 <= y.0 && y.1 <= x.1;
        let mut v: Vec<(u32, u32)> = Vec::new();
        for t in all {
            if !v.iter().any(|x| holds(&t, x)) {
                v.retain(|x| !holds(x, &t));
                v.push(t);
            }
        }
        v
    }
    pub fn any_time(&mut self) {
        self.window = None;
        self.picked.clear();
    }
    pub fn filtered(&self, find: &str) -> bool {
        self.window.is_some() || self.exe.is_some() || self.part.is_some() || self.hide != 0 || self.ended != 0 || !find.trim().is_empty()
    }
    /// The page is still on its way to what was asked for.
    pub fn waits(&self) -> bool {
        self.view.as_ref().map(|v| &v.ask) != self.sent.as_ref()
    }
    pub fn line(&self, i: usize) -> Option<&str> {
        let (from, l) = self.lines.as_ref()?;
        l.get(i.checked_sub(*from)?).map(|x| x.as_str())
    }
}
fn wanted(a: &App) -> Ask {
    let l = &a.l.acted;
    let find = a.l.text.get(FIND).cloned().unwrap_or_default();
    // a step of the picture is 3 px wide
    Ask { dir: a.d.dir.clone(), range: l.range, window: l.window, picked: l.picked.clone(), exe: l.exe.clone(), part: l.part.clone(), hide: l.hide, ended: l.ended, find, group: l.group, sort: l.sort, desc: l.desc, data: l.data, log: l.log, bins: (a.inner() / 3.0) as usize, lanes: if a.narrow() { 5 } else { 7 } }
}
/// Opens the page at a moment, or for a program or a part, with every other filter off: nothing of it stays hidden.
pub fn open(a: &mut App, range: usize, window: Option<(f64, f64)>, exe: Option<&str>, part: Option<&str>) {
    let (cols, hide_pic) = (a.l.acted.cols, a.l.acted.hide_pic);
    close(a);
    a.l.text.remove(FIND);
    a.l.acted = Acted { range, window: window.map(|(x, y)| (x.max(0.0) as u32, y.max(x) as u32)), exe: exe.map(String::from), part: part.map(String::from), cols, hide_pic, ..Default::default() };
    a.show_page(super::LOG);
}
/// The shortest range that holds a moment, and still does a few minutes from now.
pub fn range_for(t: f64, now: f64) -> usize {
    RANGES.iter().position(|r| t - 300.0 > now - r.1).unwrap_or(RANGES.len() - 1)
}
/// Before the page is built: what it should show is asked for when that changed.
pub fn ask(a: &mut App) {
    let q = wanted(a);
    let l = &mut a.l.acted;
    if l.sent.as_ref() != Some(&q) {
        // another width is no other list
        let same = l.sent.as_ref().is_some_and(|s| Ask { bins: q.bins, lanes: q.lanes, ..s.clone() } == q);
        if !same {
            (l.first, l.lines, l.asked) = (0, None, None);
            l.top.set(0);
            l.say.clear();
        }
        l.sent = Some(q.clone());
        if a.headless {
            let now = a.time();
            let l = &mut a.l.acted;
            if l.held.as_ref().is_none_or(|x| x.dir != q.dir || x.range != q.range) {
                l.held = Index::load(&q.dir, q.range, now, &mut |_| true);
            }
            l.view = l.held.as_ref().map(|x| Arc::new(x.view(&q, now)));
        } else {
            send(Msg::Ask(Box::new(q)));
        }
    }
    let l = &mut a.l.acted;
    let Some(v) = l.view.clone().filter(|v| v.ask.data) else { return };
    // the stored lines: the ones on screen with some on each side
    let have = l.lines.as_ref().map(|(f, x)| (*f, f + x.len()));
    let need = (l.first, (l.first + 40).min(v.raw.len()));
    if need.0 < need.1 && have.is_none_or(|h| h.0 > need.0 || h.1 < need.1) && l.asked != Some(l.first) {
        l.asked = Some(l.first);
        if a.headless { l.lines = Some(lines(&v, l.first)) } else { send(Msg::Lines(v, l.first)) }
    }
}
fn lines(v: &View, first: usize) -> (usize, Vec<String>) {
    let from = first.saturating_sub(60);
    let mut l = Lines::new(v);
    (from, v.raw[from..].iter().take(160).map(|r| l.get(r).unwrap_or_else(|_| "This line is no longer on disk.".into())).collect())
}
/// The table moves by some lines; false = it was at its end already, so the page may move instead.
pub fn scroll(a: &mut App, by: i64) -> bool {
    let l = &mut a.l.acted;
    let Some(v) = &l.view else { return false };
    let most = v.len().saturating_sub(l.seen.get()) as i64;
    let to = (l.top.get() as i64 + by).clamp(0, most) as usize;
    if to == l.top.get() {
        return false;
    }
    l.first = to;
    a.build();
    true
}
/// The scroll bar is held at `y` (page coordinates).
pub fn drag(a: &mut App, y: f32) {
    let Some(r) = a.rect(BAR) else { return };
    let l = &a.l.acted;
    let most = l.view.as_ref().map_or(0, |v| v.len()).saturating_sub(l.seen.get());
    let h = thumb(r.h, l.seen.get(), most);
    let to = ((y - r.y - h / 2.0) / (r.h - h).max(1.0)).clamp(0.0, 1.0) as f64 * most as f64;
    scroll(a, to.round() as i64 - l.top.get() as i64);
}
pub fn thumb(h: f32, seen: usize, most: usize) -> f32 {
    (h * seen as f32 / (seen + most).max(1) as f32).max(28.0).min(h)
}
/// The page is left: everything read for it goes.
pub fn close(a: &mut App) {
    let l = &mut a.l.acted;
    (l.view, l.lines, l.asked, l.sent, l.held, l.first) = (None, None, None, None, None, 0);
    l.say.clear();
    if let Some(t) = TO.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = t.send(Msg::Stop);
    }
}
/// The log may have grown (the window's reader looked again).
pub fn look() {
    if TO.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        send(Msg::Look);
    }
}

enum Msg {
    Ask(Box<Ask>),
    Look,
    Lines(Arc<View>, usize),
    Stop,
}
static TO: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
fn send(m: Msg) {
    let mut to = TO.lock().unwrap_or_else(|e| e.into_inner());
    let t = to.get_or_insert_with(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || reader(rx, |f| super::post(f)));
        tx
    });
    let _ = t.send(m);
}
/// What the window's thread does with what was read.
type Then = Box<dyn FnOnce(&mut App) + Send>;
fn reader(rx: Receiver<Msg>, post: impl Fn(Then)) {
    let mut held: Option<Index> = None;
    let mut q: Option<Ask> = None;
    let mut wait: VecDeque<Msg> = VecDeque::new();
    let (mut last, mut cost) = (Instant::now(), Duration::ZERO);
    loop {
        if wait.is_empty() {
            let Ok(m) = rx.recv() else { return };
            wait.push_back(m);
        }
        wait.extend(rx.try_iter());
        // only the newest of each counts
        let (mut asked, mut look, mut want) = (false, false, None);
        for m in wait.drain(..) {
            match m {
                Msg::Ask(x) => (q, asked) = (Some(*x), true),
                Msg::Look => look = true,
                Msg::Lines(v, i) => want = Some((v, i)),
                Msg::Stop => return,
            }
        }
        if let Some((v, i)) = want {
            let l = lines(&v, i);
            post(Box::new(move |a| {
                if a.l.acted.view.as_ref().is_some_and(|x| Arc::ptr_eq(x, &v)) {
                    a.l.acted.lines = Some(l);
                }
            }));
        }
        let Some(ask) = q.clone() else { continue };
        let now = paceline::util::now_ms() as f64 / 1000.0;
        let covers = |x: &Index| x.dir == ask.dir && RANGES[x.range].1 >= RANGES[ask.range].1;
        let mut fresh = false;
        let mut t = Instant::now();
        if held.as_ref().is_some_and(covers) && look {
            // a long list is not worked out again every 3 s: it may take a 20th of the time
            if !asked && last.elapsed() < cost * 20 {
                continue;
            }
            match held.as_mut().unwrap().look() {
                None => held = None,
                Some(new) => fresh = new || last.elapsed().as_secs() >= 20,
            }
        }
        if !held.as_ref().is_some_and(covers) {
            drop(held.take());
            let mut said = Instant::now();
            held = Index::load(&ask.dir, ask.range, now, &mut |f| {
                if said.elapsed().as_millis() > 100 {
                    said = Instant::now();
                    post(Box::new(move |a| a.l.acted.progress = f));
                }
                wait.extend(rx.try_iter());
                !wait.iter().any(|m| matches!(m, Msg::Stop) || matches!(m, Msg::Ask(x) if x.range != ask.range))
            });
            // the first read of the whole log comes once: the pause is for what each look costs
            (fresh, t) = (true, Instant::now());
        }
        let Some(x) = held.as_ref().filter(|_| asked || fresh) else { continue };
        let v = Arc::new(x.view(&ask, now));
        (last, cost) = (Instant::now(), t.elapsed());
        post(Box::new(move |a| put(a, v)));
    }
}
/// A new list arrives: the line at the top stays the same one, also when rows came in above it.
fn put(a: &mut App, v: Arc<View>) {
    let l = &mut a.l.acted;
    if a.page != super::LOG || l.sent.as_ref().is_none_or(|s| s.range != v.ask.range || s.data != v.ask.data) {
        return;
    }
    if l.top.get() > 0 {
        if let Some(k) = l.view.as_ref().filter(|o| o.ask == v.ask).and_then(|o| o.key(l.top.get())) {
            l.first = (0..v.len()).find(|i| v.key(*i) == Some(k)).unwrap_or(l.top.get());
        }
    }
    (l.view, l.lines, l.asked, l.progress) = (Some(v), None, None, 0.0);
}
/// Where the table starts.
pub fn first(a: &App) -> usize {
    a.l.acted.first
}

// ---------- a moment in words, for the charts ----------

/// One thing done, from the window's own list or from the engine's.
pub struct Deed<'a> {
    pub kind: &'a str,
    pub exe: &'a str,
    pub action: &'a Value,
    pub reason: &'a str,
    pub n: usize,
    pub ts: f64,
}
/// When, what, why, and up to `most` programs by name with what was done to each.
pub fn moment(d: &[Deed], most: usize) -> Vec<String> {
    let (a, b) = d.iter().fold((f64::MAX, 0.0f64), |(a, b), x| (a.min(x.ts), b.max(x.ts)));
    if d.is_empty() {
        return vec![];
    }
    let when = if a == b { hms(a) } else if hm(a) == hm(b) { format!("{} to {}", hms(a), hms(b)) } else if local(a).day == local(b).day { format!("{} to {}", hm(a), hm(b)) } else { format!("{} to {}", day_hm(a), day_hm(b)) };
    let of = |k: &str| d.iter().filter(|x| x.kind == k).map(|x| x.n).sum::<usize>();
    let mut n: Vec<String> = Vec::new();
    for (k, w) in [("live", " made"), ("undo", " put back"), ("shadow", " only logged"), ("denied", " blocked"), ("failed", " failed")] {
        // "3 changes made, 2 put back"
        let noun = if n.is_empty() { if of(k) == 1 { " change" } else { " changes" } } else { "" };
        n.extend((of(k) > 0).then(|| format!("{}{noun}{w}", many_of(of(k)))));
    }
    let rest = d.iter().filter(|x| !["live", "undo", "shadow", "denied", "failed"].contains(&x.kind)).map(|x| x.n).sum::<usize>();
    n.extend((rest > 0).then(|| format!("{} other", many_of(rest))));
    let mut v = vec![format!("{when}, Paceline: {}", n.join(", "))];
    // (a program that closed is no reason to act)
    for (kinds, word) in [(&["live", "shadow", "denied", "failed", "ended", "reported", "freed"][..], "Why"), (&["undo"][..], "Put back because")] {
        let mut why: HashMap<String, usize> = HashMap::new();
        d.iter().filter(|x| kinds.contains(&x.kind)).for_each(|x| *why.entry(shared_why(x.exe, x.reason)).or_default() += x.n);
        let mut why: Vec<(String, usize)> = why.into_iter().collect();
        why.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        if let Some((w, _)) = why.first() {
            v.push(format!("{word}: {w}{}", if why.len() > 1 { format!(" (and {})", count(why.len() - 1, "more reason")) } else { String::new() }));
        }
    }
    // a program once: how many of its processes, and everything done to it
    let mut apps: Vec<(&str, usize, Vec<(String, usize)>)> = Vec::new();
    for x in d {
        let i = apps.iter().position(|y| y.0.eq_ignore_ascii_case(x.exe)).unwrap_or_else(|| {
            apps.push((x.exe, 0, vec![]));
            apps.len() - 1
        });
        let act = did(x.action);
        let w = match x.kind {
            "live" => act,
            "undo" => format!("put back ({act})"),
            "shadow" => format!("only logged ({act})"),
            "denied" => format!("blocked, not {act}"),
            "failed" => format!("failed, not {act}"),
            "ended" => "ended".into(),
            "reported" => "reported".into(),
            "freed" => "memory of paused jobs freed".into(),
            "unrestorable" => format!("could not be put back ({act})"),
            _ => format!("closed by itself ({act})"),
        };
        let e = &mut apps[i];
        match e.2.iter_mut().find(|y| y.0 == w) {
            Some(y) => y.1 += x.n,
            None => e.2.push((w, x.n)),
        }
        e.1 = e.2.iter().map(|y| y.1).max().unwrap_or(1);
    }
    apps.sort_by_key(|x| std::cmp::Reverse(x.1));
    for (exe, n, w) in apps.iter().take(most) {
        let name = if *exe == "system" { "Whole PC" } else { exe };
        v.push(format!("{name}{}: {}", if *n > 1 { format!(" ({n} times)") } else { String::new() }, w.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")));
    }
    if apps.len() > most {
        v.push(format!("and {}", count(apps.len() - most, "more program")));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const T0: u64 = 1_800_000_000 / 86400 * 86400 + 86400; // a store day's first second
    fn row(id: u64, ts: u64, kind: &str, exe: &str, of: Option<u64>) -> String {
        let mut o = json!({"id": id, "ts": ts, "kind": kind, "feature": "jobs", "pid": id + 7, "exe": exe, "action": {"restrain": "full"}, "reason": if of.is_some() { format!("{exe} exited: nothing left to undo") } else { format!("busy: {exe} (3 processes), 6% CPU") }, "before": "0x20,2", "created": 5});
        if let Some(u) = of {
            o["undo_of"] = u.into();
        }
        o.to_string() + "\n"
    }
    fn store(name: &str) -> (PathBuf, impl Fn(u64, &str)) {
        let d = paceline::util::test_dir(name);
        let s = d.join("store");
        std::fs::create_dir_all(&s).unwrap();
        (d, move |t, text: &str| std::fs::write(s.join(format!("journal-{}.jsonl", paceline::util::day_string(t))), text).unwrap())
    }
    fn load(d: &Path, range: usize, now: u64) -> Index {
        Index::load(d, range, now as f64, &mut |_| true).unwrap()
    }
    fn q(range: usize) -> Ask {
        Ask { range, desc: true, bins: 100, lanes: 5, ..Default::default() }
    }
    fn ids(v: &View) -> Vec<u64> {
        v.rows().map(|r| r.id).collect()
    }
    #[test]
    fn an_action_and_its_end_are_one_row_and_nothing_goes_unsaid() {
        let (d, file) = store("acted-rows");
        // a day before: a change that ends today; its file has 3 MB more, so it is found by halves
        let mut old = row(1, T0 - 80_000, "live", "old.exe", None);
        for i in 0..12_000 {
            old += &row(2 + i, T0 - 79_000 + i * 6, "denied", "x.exe", None);
        }
        file(T0 - 86400, &old);
        let day = row(20_000, T0 + 10, "live", "a.exe", None)
            + &row(20_001, T0 + 20, "dropped", "a.exe", Some(20_000))
            + "{\"id\":20002,\"ts\":\n\n"
            + &row(20_003, T0 + 30, "dropped", "old.exe", Some(1))
            + &row(20_004, T0 + 40, "undo", "gone.exe", Some(19_990))
            + &row(20_005, T0 + 50, "live", "b.exe", None)
            + &row(20_006, T0 + 60, "failed", "b.exe", Some(20_005))
            + &row(20_007, T0 + 70, "live", "c.exe", None)
            + &row(20_008, T0 + 80, "dropped", "a.exe", Some(20_000))
            + "{\"id\":20009,\"ts\":1800";
        file(T0, &day);
        let x = load(&d, 0, T0 + 3000);
        let v = x.view(&q(0), T0 as f64 + 3000.0);
        assert!(x.rows.len() < 6000, "only the end of the older file is read: {}", x.rows.len());
        let got: Vec<_> = v.rows().filter(|r| r.id >= 20_000 || r.id == 1).map(|r| (r.id, v.done(r), v.ended(r))).collect();
        let slow = |w: &str| format!("{w}slowed down strongly");
        assert_eq!(got, [(20_008, slow("Ended, was "), 3), (20_007, "Slowed down strongly".into(), 1), (20_005, slow("Failed, not "), 5), (20_004, slow("Put back, was "), 2), (20_000, "Slowed down strongly".into(), 3), (1, "Slowed down strongly".into(), 3)]);
        let a = v.rows().find(|r| r.id == 1).unwrap();
        assert_eq!((a.ts as u64, a.end as u64), (T0 - 80_000, T0 + 30), "its beginning comes from the day before");
        assert!(v.notes.iter().any(|n| n.starts_with("1 line of the log is damaged")) && v.notes.iter().any(|n| n.starts_with("1 row is the end")), "{:?}", v.notes);
        // the half written line ends, and one more
        file(T0, &(day.clone() + "000000,\"kind\":\"no\"}\n" + &row(20_010, T0 + 90, "undo", "c.exe", Some(20_007))));
        let mut x = x;
        assert_eq!(x.look(), Some(true));
        let v = x.view(&q(0), T0 as f64 + 3000.0);
        assert_eq!(v.rows().find(|r| r.id == 20_007).map(|r| v.ended(r)), Some(2));
        assert_eq!((x.broken, x.look()), (2, Some(false)));
        // it started over, or its file went: all is read again
        file(T0, &row(1, T0, "live", "a.exe", None));
        assert_eq!(x.look(), None);
        std::fs::remove_file(d.join("store").join(format!("journal-{}.jsonl", paceline::util::day_string(T0 - 86400)))).unwrap();
        assert_eq!(load(&d, 0, T0 + 3000).view(&q(0), T0 as f64 + 3000.0).n, 1);
    }
    /// A restart of Explorer is a line among Paceline's own events: a row like any other; the other events are none.
    #[test]
    fn a_restart_of_explorer_is_a_row_and_other_events_are_not() {
        let (d, file) = store("acted-explorer");
        file(T0, &row(1, T0 + 10, "live", "a.exe", None));
        let sum = |h: u32| json!({"processes": 1, "handles": h, "threads": 50, "ram_mb": 100});
        let ok = json!({"ts": T0 + 20, "event": "Explorer restarted", "explorer": {"by": "button", "secs": 6.5, "started_by": "Paceline", "before": sum(9000), "after": sum(2000), "left": 0, "error": null}}).to_string();
        let no = json!({"ts": T0 + 30, "event": "Explorer restart failed", "explorer": {"by": "command", "secs": null, "before": sum(9000), "after": sum(0), "left": 0, "error": "Explorer did not come back."}}).to_string();
        let ev = d.join("store").join(format!("events-{}.jsonl", paceline::util::day_string(T0)));
        let other = json!({"ts": T0 + 15, "event": "a program keeps growing", "leak": {"exe": "explorer.exe"}}).to_string();
        std::fs::write(&ev, format!("{other}\n{ok}\n")).unwrap();
        let now = T0 as f64 + 100.0;
        let mut x = load(&d, 2, T0 + 100);
        assert_eq!(x.view(&q(2), now).n, 2);
        std::fs::write(&ev, format!("{other}\n{ok}\n{no}\n")).unwrap();
        assert_eq!(x.look(), Some(true), "one more while the page is open");
        let v = x.view(&Ask { part: Some("Restart Explorer".into()), ..q(2) }, now);
        let got: Vec<_> = v.rows().map(|r| (v.done(r), v.what(r).reason.to_string(), v.cat(r), v.ended(r))).collect();
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].0.as_str(), got[0].1.as_str(), got[0].2, got[0].3), ("Failed, not restarted Explorer", "asked for with the command; Explorer did not come back.", 6, 5));
        assert!(got[1].0 == "Restarted Explorer" && got[1].1.contains("the button; back after 6.5 s, started by Paceline; handles 9000 before, 2000 after") && (got[1].2, got[1].3) == (4, 5), "{got:?}");
        assert_eq!(x.broken, 0);
        // its stored line is in the actions' plain data
        let v = x.view(&Ask { data: true, ..q(2) }, now);
        assert!(v.len() == 3 && lines(&v, 0).1[0] == no);
        // the file is gone: not without a word
        let said = v.notes;
        std::fs::remove_file(&ev).unwrap();
        let v = load(&d, 2, T0 + 100).view(&q(2), now);
        assert!(v.n == 1 && v.notes != said && v.notes.iter().any(|n| n.contains("restarts of Explorer have no file")), "{:?}", v.notes);
    }
    #[test]
    fn a_missing_day_is_named() {
        let (d, file) = store("acted-gone");
        let v = load(&d, 2, T0).view(&q(2), T0 as f64);
        assert!((v.n, v.notes.len()) == (0, 2) && v.notes[0].starts_with("No log"), "{:?}", v.notes);
        file(T0 - 4 * 86400, &row(1, T0 - 4 * 86400, "live", "a.exe", None));
        file(T0 - 2 * 86400, &row(2, T0 - 2 * 86400, "live", "a.exe", None));
        let v = load(&d, 3, T0 + 5).view(&q(3), T0 as f64 + 5.0);
        assert_eq!((v.n, v.notes.len()), (2, 5), "{:?}", v.notes);
        assert!(v.notes[3].contains("to now has no file"), "the running day too");
        assert!(v.notes[0].starts_with("The log on disk starts at") && v.notes[1].contains("is missing"));
        assert!(load(&d, 4, T0 + 5).view(&q(4), T0 as f64 + 5.0).notes.len() == 4, "all that is kept: nothing older is missed");
        assert!(load(&d, 0, T0 - 2 * 86400 + 1).view(&q(0), T0 as f64 - 2.0 * 86400.0 + 1.0).notes.iter().any(|n| n.contains("is missing")));
    }
    /// The "0" of 2026-12-28: a choke that ran for half an hour was no line of "Times the PC choked", because its line was
    /// written only at its end; and one that began before the hour that is shown is one of it while it goes on.
    #[test]
    fn a_choke_that_runs_is_in_its_log_once() {
        let d = paceline::util::test_dir("acted-chokes");
        let s = d.join("store");
        std::fs::create_dir_all(&s).unwrap();
        let f = s.join(format!("chokes-{}.jsonl", paceline::util::day_string(T0)));
        let now = T0 + 40_000;
        let open = |ts: u64, seen: u64| format!("{}\n", json!({"ts": ts, "end": null, "seen": seen, "kinds": ["cpu"], "words": format!("seen {seen}"), "calmed": ["a.exe: 3% CPU"]}));
        let over = |ts: u64, end: u64| format!("{}\n", json!({"ts": ts, "end": end, "kinds": ["cpu"], "words": format!("over {end}"), "calmed": []}));
        // one long over; one that began two hours ago, written down every minute, and still runs
        let runs = now - 7_200;
        let text = over(T0 + 100, T0 + 200) + &(0..120).map(|i| open(runs, runs + i * 60)).collect::<String>();
        std::fs::write(&f, &text).unwrap();
        let look = |range: usize, ask: &dyn Fn(Ask) -> Ask| {
            let v = load(&d, range, now).view(&ask(Ask { data: true, log: 2, ..q(range) }), now as f64);
            lines(&v, 0).1.into_iter().filter(|l| l.starts_with('{')).collect::<Vec<_>>()
        };
        let last = open(runs, runs + 119 * 60).trim_end().to_string();
        assert_eq!(look(0, &|a| a), [last.clone()], "one line in the last hour: its newest");
        assert_eq!(look(2, &|a| a).len(), 2);
        assert_eq!(look(0, &|a| Ask { find: "seen".into(), ..a }), [last]);
        assert!(look(0, &|a| Ask { find: "over".into(), ..a }).is_empty());
        assert_eq!(look(2, &|a| Ask { window: Some(((runs + 60) as u32, (runs + 90) as u32)), ..a }).len(), 1, "it ran at that moment");
        // it ends: one record, not two
        std::fs::write(&f, text + &over(runs, now - 10)).unwrap();
        assert_eq!(look(0, &|a| a), [over(runs, now - 10).trim_end()]);
    }
    /// What the engine writes for many programs at once (shadow::Many) lists the same actions as a line for each, with the
    /// beginning found in a line of the day before.
    #[test]
    fn a_line_of_many_lists_each_action() {
        use paceline::shadow::Many;
        let head = |id: u64, ts: u64, more: Value| {
            let mut o = format!("{{\"id\":{id},\"ts\":{ts},\"kind\":\"many\",\"feature\":\"calm\",\"pid\":0,\"exe\":\"\",\"action\":\"report\",\"reason\":\"r\",\"before\":\"0x20,2\"");
            more.as_object().unwrap().iter().for_each(|(k, v)| o += &format!(",\"{k}\":{v}"));
            o + "}\n"
        };
        let new = |from: u64, n: u64| (0..n).map(|i| json!([from + i * 2, 100 + i, 5, (["node.exe", "git.exe"][i as usize % 2])])).collect::<Vec<_>>();
        let act = |from: u64, n: u64| json!({"act": {"restrain": "calm"}, "cores": [1, 2], "cores_why": "off the cores", "new": new(from, n)});
        let (d, file) = store("acted-many");
        // yesterday: 40 programs (1 to 80) behind 3 MB of other rows' numbers, one more line of them after
        let mut old: String = String::new();
        old += &head(80, T0 - 80_000, act(1, 40));
        for i in 0..12_000 {
            old += &row(100 + i, T0 - 79_000 + i * 6, "denied", "x.exe", None);
        }
        old += &head(12_203, T0 - 60, act(12_200, 2));
        file(T0 - 86_400, &old);
        // today: 3 programs, then the ends of two of them, of one of yesterday's, and of one nobody knows
        let day = head(20_005, T0 + 10, act(20_000, 3)) + &head(20_011, T0 + 60, json!({"gone": {"git.exe": [[43, 44], [20_002, 20_003]], "node.exe": [[20_000, 20_000]], "old.exe": [[19_000, 19_000]]}}));
        assert!(day.lines().chain(old.lines().take(1)).all(|l| Many::read(l).is_some()));
        file(T0, &day);
        let v = load(&d, 0, T0 + 3000).view(&q(0), T0 as f64 + 3000.0);
        let got: Vec<_> = v.rows().filter(|r| r.id >= 19_000 || r.id < 100).map(|r| (r.id, v.what(r).app().to_string(), r.pid, v.done(r), v.ended(r))).collect();
        let (slow, moved) = ("Slowed down a little", "Moved to 2 chosen cores");
        let is = |id, exe: &str, pid, done: &str, ended| (id, exe.to_string(), pid, done.to_string(), ended);
        assert_eq!(got, [
            is(20_009 + 1, "old.exe", 0, "Ended, was slowed down a little", 3),
            is(20_005, "node.exe", 102, moved, 1), is(20_004, "node.exe", 102, slow, 1),
            is(20_003, "git.exe", 101, moved, 3), is(20_002, "git.exe", 101, slow, 3),
            is(20_001, "node.exe", 100, moved, 1), is(20_000, "node.exe", 100, slow, 3),
            is(44, "git.exe", 121, moved, 3), is(43, "git.exe", 121, slow, 3),
        ].map(|x| if x.0 == 20_010 { (20_011, x.1, x.2, x.3, x.4) } else { x }));
        assert!(v.notes.iter().any(|n| n.starts_with("1 row is the end")), "{:?}", v.notes);
        // the plain data has each stored line once
        let v = load(&d, 0, T0 + 3000).view(&Ask { data: true, find: "git.exe".into(), ..q(0) }, T0 as f64 + 3000.0);
        assert_eq!(lines(&v, 0).1, [day.lines().nth(1).unwrap(), day.lines().next().unwrap(), old.lines().last().unwrap()]);
        assert_eq!(csv(&v, &mut std::io::sink()).unwrap(), 3);
    }
    /// An app in front that did not respond is a row that says it was only seen; its two lines are one row, and it is no action.
    #[test]
    fn an_app_that_did_not_respond_is_seen_not_done() {
        let (d, file) = store("acted-stuck");
        file(T0, &row(1, T0 + 10, "live", "a.exe", None));
        let ev = d.join("store").join(format!("events-{}.jsonl", paceline::util::day_string(T0)));
        let s = Stuck { ts: T0 + 20, exe: "stuckapp.exe".into(), pid: 77, full: vec!["memory".into()], ..Default::default() };
        let begin = s.line().to_string() + "\n";
        std::fs::write(&ev, &begin).unwrap();
        let now = T0 as f64 + 100.0;
        let mut x = load(&d, 2, T0 + 100);
        let told = |x: &Index| x.view(&q(2), now).rows().map(|r| (r.pid, r.end as u64)).collect::<Vec<_>>();
        assert_eq!(told(&x), [(77, 0), (8, 0)], "there while it lasts");
        let more = Stuck { end: Some(T0 + 49), how: "answered".into(), ..s.clone() }.line().to_string() + "\n";
        std::fs::write(&ev, begin.clone() + &more).unwrap();
        assert_eq!((x.look(), x.look()), (Some(true), Some(false)), "its end is news, once");
        for x in [&x, &load(&d, 2, T0 + 100)] {
            assert_eq!(told(x), [(77, T0 + 49), (8, 0)]);
            let v = x.view(&q(2), now);
            let r = v.rows().next().unwrap();
            assert_eq!((v.n, v.all, v.seen, v.done(r).as_str(), v.cat(r), v.ended(r)), (2, 2, (1, 1), "Did not respond, only seen", 5, 5));
            assert!(v.what(r).reason.contains("short of memory") && v.end(r).unwrap().reason.contains("answered again"));
        }
        // only its end is on disk
        std::fs::write(&ev, &more).unwrap();
        assert_eq!(told(&load(&d, 2, T0 + 100)), [(77, T0 + 49), (8, 0)]);
    }
    /// Any file of any log gone or emptied, on any day, in every range and view: whenever that takes a line away, the page
    /// says something it did not say before.
    #[test]
    fn no_file_goes_without_a_word() {
        let now = T0 as f64 + 40_000.0;
        let d = paceline::util::test_dir("acted-files");
        let s = d.join("store");
        std::fs::create_dir_all(&s).unwrap();
        let path = |k: &str, day: u64| s.join(format!("{k}-{}.jsonl", paceline::util::day_string(T0 - day * 86400)));
        // near the end of each day, so that the shortest range has lines too; the logs begin on different days
        let text = |k: &str, day: u64| {
            let t = if day == 0 { T0 + 39_000 } else { T0 - day * 86400 + 80_000 };
            if k == "journal" { row(1000 - day * 10, t, "live", "a.exe", None) } else { format!("{{\"ts\":{t},\"used_pct\":80}}\n") }
        };
        let first = |k: &str| match k { "journal" => 9, "cleans" => 10, _ => 11 };
        LOGS.iter().for_each(|(k, _)| (0..=first(k)).for_each(|x| std::fs::write(path(k, x), text(k, x)).unwrap()));
        let look = |range: usize| -> Vec<(usize, Vec<String>, f64)> {
            let x = load(&d, range, now as u64);
            (0..=LOGS.len()).map(|v| {
                let v = x.view(&Ask { data: v > 0, log: v.saturating_sub(1), ..q(range) }, now);
                (v.len(), v.notes, v.from)
            }).collect()
        };
        let whole: Vec<_> = (0..RANGES.len()).map(look).collect();
        assert_eq!(whole[4].iter().map(|v| v.0).collect::<Vec<_>>(), [21, 21, 11, 12, 12, 12], "all that is kept, of each log");
        let mut cases = 0;
        for (k, _) in LOGS {
            for day in 0..=first(k) {
                for empty in [false, true] {
                    if empty { std::fs::write(path(k, day), "").unwrap() } else { std::fs::remove_file(path(k, day)).unwrap() }
                    for (range, was) in whole.iter().enumerate() {
                        for (i, (now, was)) in look(range).iter().zip(was).enumerate() {
                            if now.0 != was.0 {
                                cases += 1;
                                assert!(now.1 != was.1 || now.2 != was.2, "{k} of day -{day} gone (emptied: {empty}), range {range}, view {i}: {} then {} lines, {:?}", was.0, now.0, now.1);
                            }
                        }
                    }
                    std::fs::write(path(k, day), text(k, day)).unwrap();
                }
            }
        }
        assert!(cases > 150, "{cases}");
    }
    #[test]
    fn a_clock_set_back_holds_rows_back_and_says_so() {
        let (d, file) = store("acted-ahead");
        file(T0, &(row(1, T0 + 10, "live", "a.exe", None) + &row(2, T0 + 130, "live", "a.exe", None) + &row(3, T0 + 5000, "live", "a.exe", None)));
        let v = load(&d, 0, T0 + 100).view(&q(0), T0 as f64 + 100.0);
        assert_eq!((v.n, v.pic.cols.iter().flatten().sum::<u32>()), (2, 2), "one of this minute is there, in the picture too");
        assert!(v.notes.iter().any(|n| n.starts_with("1 action is stamped later than now")), "{:?}", v.notes);
        let v = load(&d, 2, T0 + 5001).view(&q(2), T0 as f64 + 5001.0);
        assert!(v.n == 3 && !v.notes.iter().any(|n| n.contains("later than now")));
    }
    #[test]
    fn filters_groups_and_sorting_keep_every_row_open() {
        let (d, file) = store("acted-view");
        let mut t = String::new();
        for i in 0..60u64 {
            t += &row(i * 2 + 1, T0 + i * 60, if i % 10 == 9 { "denied" } else { "live" }, ["b.exe", "A.exe", "c.exe"][i as usize % 3], None);
            if i % 2 == 0 {
                t += &row(i * 2 + 2, T0 + i * 60 + 5 + i, "undo", ["b.exe", "A.exe", "c.exe"][i as usize % 3], Some(i * 2 + 1));
            }
        }
        file(T0, &t);
        let now = T0 as f64 + 3600.0;
        let x = load(&d, 2, T0 + 3600);
        let v = x.view(&q(2), now);
        assert_eq!((v.n, v.all, v.len()), (60, 60, 60));
        assert!(ids(&v).windows(2).all(|w| w[0] > w[1]), "newest first");
        assert_eq!(v.pic.cols.iter().flatten().sum::<u32>(), 60, "the columns hold every row");
        assert_eq!(v.pic.lanes.iter().map(|l| l.n).sum::<usize>(), 60);
        for g in 1..GROUPS.len() {
            let v = x.view(&Ask { group: g, ..q(2) }, now);
            assert_eq!((v.rows().count(), v.len()), (60, 60 + v.groups.len()), "{}", GROUPS[g]);
            assert_eq!(v.groups.iter().map(|g| g.n).sum::<usize>(), 60);
            assert!(matches!(v.item(0), Item::Head(_)) && v.head_of(1).unwrap().name == v.groups[0].name);
        }
        let v = x.view(&Ask { sort: 1, desc: false, ..q(2) }, now);
        assert_eq!(v.rows().map(|r| v.what(r).app().to_string()).collect::<Vec<_>>().chunk_by(|a, b| a == b).map(|c| c[0].clone()).collect::<Vec<_>>(), ["A.exe", "b.exe", "c.exe"]);
        let long = |v: &View| v.rows().map(|r| if v.ended(r) == 5 { -1 } else if v.ended(r) == 1 { now as i64 - r.ts as i64 } else { r.end as i64 - r.ts as i64 }).collect::<Vec<_>>();
        assert!(long(&x.view(&Ask { sort: 5, ..q(2) }, now)).windows(2).all(|w| w[0] >= w[1]));
        // each filter alone, and together
        let n = |a: Ask| x.view(&a, now).n;
        assert_eq!(n(Ask { exe: Some("a.exe".into()), ..q(2) }), 20);
        assert_eq!((n(Ask { hide: 1 << 6, ..q(2) }), x.view(&Ask { hide: 1 << 6, ..q(2) }, now).cats[6]), (54, 6), "what is hidden is still counted");
        assert_eq!((n(Ask { ended: 1, ..q(2) }), n(Ask { ended: 2, ..q(2) }), n(Ask { ended: 5, ..q(2) })), (24, 30, 6));
        assert_eq!((n(Ask { find: " B.EXE ".into(), ..q(2) }), n(Ask { find: "no such".into(), ..q(2) })), (20, 0));
        assert_eq!(n(Ask { part: Some("Learning".into()), ..q(2) }), 0);
        // a moment holds what began and what ended in it
        let w = (T0 as u32 + 120, T0 as u32 + 127);
        assert_eq!(ids(&x.view(&Ask { window: Some(w), ..q(2) }, now)), [5]);
        assert_eq!(ids(&x.view(&Ask { window: Some((w.1, w.1)), ..q(2) }, now)), [5], "by its end");
    }
    /// A click on a column lists what the column counted, also when it is one of a picture that a click made.
    #[test]
    fn a_picked_column_lists_what_it_counts() {
        let (d, file) = store("acted-pick");
        let mut t = String::new();
        // what begins lasts 1 s to 3 h: many end in another column, some began before the range
        for i in 1..400u64 {
            t += &row(i, T0 + i * 100, "live", ["a.exe", "b.exe", "c.exe"][i as usize % 3], None);
        }
        for i in 1..400u64 {
            if i % 7 > 0 {
                t += &row(1000 + i, T0 + i * 100 + [1, 90, 700, 3600, 10_800][i as usize % 5], "undo", ["a.exe", "b.exe", "c.exe"][i as usize % 3], Some(i));
            }
        }
        file(T0, &t);
        let now = T0 as f64 + 52_000.0;
        let x = load(&d, 4, now as u64);
        let sum = |c: &[u32; 7]| c.iter().sum::<u32>() as usize;
        let (mut cases, mut moved) = (0, 0);
        for range in 0..4 {
            for start in [None, Some((T0 as u32 + 30_000, T0 as u32 + 30_400))] {
                let first = Ask { window: start, ..q(range) };
                let mut todo = vec![(first, 0)];
                while let Some((ask, deep)) = todo.pop() {
                    let v = x.view(&ask, now);
                    assert_eq!(v.pic.cols.iter().map(sum).sum::<usize>(), v.n, "{ask:?}");
                    for (i, c) in v.pic.cols.iter().enumerate().filter(|c| sum(c.1) > 0) {
                        let a = v.pic.c0 + i as f64 * v.pic.slot;
                        let mut l = Acted { window: ask.window, picked: ask.picked.clone(), ..Default::default() };
                        l.pick((a.max(0.0) as u32, (a + v.pic.slot - 1.0) as u32), v.pic.t0);
                        let next = Ask { window: l.window, picked: l.picked, ..ask.clone() };
                        let n = x.view(&next, now).n;
                        assert_eq!(n, sum(c), "column {i} of {ask:?}");
                        cases += 1;
                        moved += (x.view(&Ask { picked: vec![], ..next.clone() }, now).n != n) as usize;
                        if deep < 2 && i % 5 == 0 {
                            todo.push((next, deep + 1));
                        }
                    }
                }
            }
        }
        assert!(cases > 100 && moved > 50, "{cases} columns, {moved} where the time alone would list others");
    }
    /// One moment opened, then a column of its picture clicked: the chip still says the moment, which is what is listed.
    #[test]
    fn the_time_chip_says_what_is_listed() {
        let open = |w: Option<(u32, u32)>, cols: &[(u32, u32)]| {
            let mut l = Acted { window: w, ..Default::default() };
            cols.iter().for_each(|c| l.pick(*c, 0.0));
            l.times()
        };
        let (moment, minute) = ((30_050, 30_050), (30_000, 30_059));
        assert_eq!(open(Some(moment), &[]), [moment]);
        assert_eq!(open(Some(moment), &[minute]), [moment], "not the whole minute");
        assert_eq!(open(None, &[(28_800, 32_399), minute]), [minute]);
        assert_eq!(open(Some((30_000, 30_400)), &[(30_300, 30_359)]), [(30_300, 30_359)]);
        // a column from before the moment, for what began then and ended in it: both are named
        assert_eq!(open(Some(moment), &[(29_940, 29_999)]), [moment, (29_940, 29_999)]);
        assert!(open(None, &[]).is_empty());
    }
    #[test]
    fn a_text_in_the_csv_is_never_a_formula() {
        let c = [(r#""=1+1""#, "'=1+1"), (r#""@x""#, "'@x"), (r#""-a,b""#, "\"'-a,b\""), (r#""-5""#, "-5"), ("-5", "-5"), (r#""a=b""#, "a=b"), ("null", "")];
        for (raw, want) in c {
            assert_eq!(cell(raw), want);
        }
    }
    #[test]
    fn the_plain_data_is_every_stored_line_and_so_is_the_csv() {
        let (d, file) = store("acted-data");
        let odd = json!({"id": 9, "ts": T0 + 9, "kind": "live", "feature": "jobs", "pid": 1, "exe": "a,\"b\".exe", "action": {"cpu_sets": [1, 2]}, "reason": "one\ntwo", "before": "", "extra": null, "created": 1}).to_string() + "\r\n";
        file(T0, &(row(1, T0 + 1, "live", "a.exe", None) + &row(2, T0 + 5, "undo", "a.exe", Some(1)) + "broken\n" + &odd));
        std::fs::write(d.join("store").join(format!("events-{}.jsonl", paceline::util::day_string(T0))), format!("{{\"event\":\"x\",\"ts\":{}}}\n{{\"event\":\"y\",\"ts\":{}}}\n", T0 + 1, T0 + 2)).unwrap();
        let x = load(&d, 2, T0 + 100);
        let v = x.view(&Ask { data: true, ..q(2) }, T0 as f64 + 100.0);
        assert_eq!((v.n, v.len(), v.rows().count()), (2, 3, 2), "two actions, three lines");
        let (from, l) = lines(&v, 0);
        assert!(from == 0 && l[0] == odd.trim_end() && l[2] == row(1, T0 + 1, "live", "a.exe", None).trim_end());
        let mut out = Vec::new();
        assert_eq!(csv(&v, &mut out).unwrap(), 3);
        let t = String::from_utf8(out).unwrap();
        assert!(t.contains("\"a,\"\"b\"\".exe\"") && t.contains("\"{\"\"cpu_sets\"\":[1,2]}\"") && t.contains("\"one\ntwo\""), "{t}");
        let head = t.lines().next().unwrap();
        assert!(["id", "undo_of", "extra", "before"].iter().all(|k| head.split(',').any(|h| h == *k)), "{head}");
        let to = d.join("out.csv");
        assert_eq!(save(&v, &to), Ok(3));
        assert!(std::fs::read(&to).unwrap().starts_with(b"\xef\xbb\xbf"));
        // a memory clean is a row of the table, so its line is there too
        let clean = format!("{{\"ts\":{},\"left_out\":false,\"used_pct\":81.5}}\n", T0 + 3);
        std::fs::write(d.join("store").join(format!("cleans-{}.jsonl", paceline::util::day_string(T0))), &clean).unwrap();
        let c = load(&d, 2, T0 + 100).view(&Ask { data: true, ..q(2) }, T0 as f64 + 100.0);
        let mut out = Vec::new();
        assert_eq!((c.n, c.len(), csv(&c, &mut out).unwrap()), (3, 4, 4));
        assert!(lines(&c, 0).1.iter().any(|l| l == clean.trim_end()) && String::from_utf8(out).unwrap().contains("81.5"));
        // another log, and a filter on the data
        let e = x.view(&Ask { data: true, log: 4, find: "\"Y\"".into(), ..q(2) }, T0 as f64 + 100.0);
        assert_eq!(lines(&e, 0).1.len(), 1);
        assert_eq!(x.view(&Ask { data: true, ended: 2, ..q(2) }, T0 as f64 + 100.0).len(), 2);
        // the log went away under it: an error, and no half file
        std::fs::remove_file(d.join("store").join(format!("journal-{}.jsonl", paceline::util::day_string(T0)))).unwrap();
        assert!(save(&v, &d.join("no.csv")).is_err() && !d.join("no.csv").exists() && !d.join("no.csv.part").exists());
        assert_eq!(std::fs::read_to_string(&to).unwrap().lines().filter(|l| l.contains("T0")).count(), 0);
    }
    #[test]
    fn a_moment_says_when_what_why_and_to_whom() {
        let (r, c) = (json!({"restrain": "calm"}), json!({"cpu_sets": [1, 2]}));
        let d = |kind, exe, action, reason, n| Deed { kind, exe, action, reason, n, ts: 1_800_000_000.0 };
        let m = moment(&[d("live", "b.exe", &r, "the CPU is full (98%): b.exe (26 processes), 6% CPU", 26), d("live", "b.exe", &c, "the CPU is full (98%): b.exe (26 processes), 6% CPU", 26), d("live", "a.exe", &r, "the CPU is full (98%): a.exe, 3% CPU", 1), d("undo", "z.exe", &r, "the PC has room again", 2)], 2);
        assert_eq!(m[0], format!("{}, Paceline: 53 changes made, 2 put back", hms(1_800_000_000.0)));
        assert_eq!(m[1..], ["Why: the CPU is full (98%)", "Put back because: the PC has room again", "b.exe (26 times): slowed down a little, moved to 2 chosen cores", "z.exe (2 times): put back (slowed down a little)", "and 1 more program"]);
        assert!(moment(&[], 3).is_empty());
    }
    /// The thread that reads: the newest question is answered, new lines come in on their own and move nothing the reader
    /// looks at, and leaving ends it.
    #[test]
    fn the_reader_answers_follows_the_log_and_ends() {
        let (d, file) = store("acted-reader");
        let now = paceline::util::now_secs();
        let t0 = now / 86400 * 86400;
        let mut t: String = (0..50).map(|i| row(i * 2 + 1, now.max(t0 + 60) - 50 + i, "live", "a.exe", None)).collect();
        file(now, &t);
        let (tx, rx) = channel();
        let (say, hear) = channel::<Then>();
        let hand = std::thread::spawn(move || reader(rx, move |f| drop(say.send(f))));
        let mut a = App::new(true, false, 1000.0);
        a.page = super::super::LOG;
        let ask = Ask { dir: d, ..q(4) };
        let get = |a: &mut App, done: &dyn Fn(&App) -> bool| {
            while !done(a) {
                hear.recv_timeout(Duration::from_secs(20)).expect("an answer")(a);
            }
        };
        a.l.acted.sent = Some(ask.clone());
        for find in ["x", "xy", ""] {
            tx.send(Msg::Ask(Box::new(Ask { find: find.into(), ..ask.clone() }))).unwrap();
        }
        get(&mut a, &|a| !a.l.acted.waits());
        assert_eq!(a.l.acted.view.as_ref().unwrap().n, 50);
        // three rows down; one more row comes in above, and one of those there ends
        a.l.acted.top.set(3);
        let top = ids(a.l.acted.view.as_ref().unwrap())[3];
        t += &(row(200, now, "live", "b.exe", None) + &row(201, now, "undo", "a.exe", Some(1)));
        file(now, &t);
        std::thread::sleep(Duration::from_millis(300));
        while a.l.acted.view.as_ref().unwrap().n == 50 {
            tx.send(Msg::Look).unwrap();
            if let Ok(f) = hear.recv_timeout(Duration::from_millis(200)) {
                f(&mut a);
            }
        }
        let v = a.l.acted.view.clone().unwrap();
        assert_eq!((v.n, first(&a), ids(&v)[first(&a)]), (51, 4, top));
        // the stored lines, on request
        let dv = Ask { data: true, ..ask };
        a.l.acted.sent = Some(dv.clone());
        tx.send(Msg::Ask(Box::new(dv))).unwrap();
        get(&mut a, &|a| !a.l.acted.waits());
        tx.send(Msg::Lines(a.l.acted.view.clone().unwrap(), 0)).unwrap();
        get(&mut a, &|a| a.l.acted.line(0).is_some());
        assert!(a.l.acted.line(51).is_some() && a.l.acted.line(52).is_none());
        tx.send(Msg::Stop).unwrap();
        hand.join().unwrap();
    }
    /// A day of many alike lines. (A debug build is many times slower than what ships: a fifth of a heavy day.)
    #[test]
    fn a_heavy_day_is_read_and_shown() {
        let (d, file) = store("acted-heavy");
        let mut t = String::new();
        for i in 0..16_000u64 {
            t += &row(i * 2 + 1, T0 + i * 5, "live", ["node.exe", "bash.exe", "git.exe"][i as usize % 3], None);
            t += &row(i * 2 + 2, T0 + i * 5, "dropped", ["node.exe", "bash.exe", "git.exe"][i as usize % 3], Some(i * 2 + 1));
        }
        file(T0, &t);
        let x = load(&d, 2, T0 + 86_000);
        let v = x.view(&q(2), T0 as f64 + 86_000.0);
        assert_eq!((v.n, x.open.len(), std::mem::size_of::<Row>()), (16_000, 0, 40));
        assert!(x.whats.len() < 10, "what rows share is held once: {}", x.whats.len());
        assert!(load(&d, 0, T0 + 86_000).rows.len() < 4_000, "an hour reads an hour");
        let v = x.view(&Ask { data: true, ..q(2) }, T0 as f64 + 86_000.0);
        assert_eq!(v.len(), 32_000);
        assert_eq!(csv(&v, &mut std::io::sink()).unwrap(), 32_000);
    }
}
