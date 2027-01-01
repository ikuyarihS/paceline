//! What the window shows, read off its thread: the engine's status, the bus, the update files, the store on disk, and
//! paceline.exe's lists. While the window is minimised nothing is read.
use super::history::{self, Overview, Step, Store};
use super::{orbit, procs};
use crate::{base::*, engine, rules, switch, updates};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(3);
/// Without an answer for this long the data on show is old: said so.
const LOST: Duration = Duration::from_secs(9);

#[derive(Clone)]
pub struct Data {
    /// the engine's last reply {status, history, recent}
    pub reply: Value,
    /// it answers now
    pub up: bool,
    pub ever: bool,
    pub last_ok: Option<Instant>,
    /// it was asked at least once
    pub tried: bool,
    pub other: Option<String>,
    pub engine_runs: bool,
    pub on: bool,
    pub boot: Option<bool>,
    pub bus: Option<Value>,
    pub upd: updates::Info,
    pub ov: Arc<Overview>,
    pub load: Arc<Load>,
    /// the last hour in steps of 20 s, the last 24 hours, and the times the PC was full in them
    pub hour: Arc<Vec<Step>>,
    pub day: [orbit::Hour; 24],
    pub full: Arc<Vec<paceline::pressure::Episode>>,
    /// each logical processor's load in percent, read every look; empty = the slower reading in `procs`
    pub cores: Vec<f32>,
    pub procs: Arc<procs::Usage>,
    /// how much of the time the busiest disk works, in percent; None: not read, or Windows does not say
    pub disk: Option<f64>,
    pub rules: Option<Value>,
    pub games: Option<Value>,
    pub memory: Option<Value>,
    pub dismissed: Vec<String>,
    /// where the store is
    pub dir: PathBuf,
    /// a render's own clock
    pub now: Option<f64>,
}
impl Default for Data {
    fn default() -> Data {
        Data { reply: Value::Null, up: false, ever: false, last_ok: None, tried: false, other: None, engine_runs: false, on: true, boot: None, bus: None, upd: updates::Info::from(&Value::Null, &Value::Null, "", 0.0), ov: Default::default(), load: Default::default(), hour: Default::default(), day: Default::default(), full: Default::default(), cores: vec![], procs: Default::default(), disk: None, rules: None, games: None, memory: None, dismissed: vec![], dir: data_dir(), now: None }
    }
}
impl Data {
    /// The status while the engine answers, else null.
    pub fn st(&self) -> &Value {
        if self.up { &self.reply["status"] } else { &Value::Null }
    }
}

/// The load charts' data: the chosen range, and the last 7 days.
#[derive(Default, Clone)]
pub struct Load {
    pub range: usize,
    pub steps: Vec<Step>,
    pub days: Vec<history::Day>,
    /// samples older than the range's start are on disk
    pub older: bool,
}
/// The load card's ranges: (word, seconds, seconds a step). The first one is the engine's own live samples.
pub const RANGES: [(&str, f64, i64); 4] = [("Live 6m", 360.0, 0), ("1h", 3600.0, 20), ("24h", 86400.0, 300), ("7d", 604_800.0, 1800)];

/// A range of the load, from the store and the engine's own newest steps.
pub fn load(store: &mut Store, dir: &std::path::Path, range: usize, now: f64, reply: &Value) -> Load {
    let (_, secs, step) = RANGES[range];
    let from = now - secs;
    let steps = if range == 0 {
        let n = |v: &Value| v.as_f64();
        super::fmt::list(&reply["history"]).iter().filter_map(|h| Some(Step { t0: n(&h["ts"])?, avg: n(&h["cpu"])?, min: n(&h["cpu"])?, max: n(&h["cpu"])?, sat: paceline::pressure::maxed(n(&h["cpu"])?) as u8 as f64, ram: n(&h["mem"]), gpu: n(&h["gpu"]), cards: [n(&h["gpu_a"]), n(&h["gpu_b"])], awake: n(&h["awake"]), n: 1 })).filter(|s| s.t0 >= from).collect()
    } else {
        store.range(dir, from, now, step, &reply["status"]["steps"])
    };
    Load { range, older: range == 0 || store.any_before(dir, from), days: store.days(dir, now, 7), steps }
}

static VISIBLE: AtomicBool = AtomicBool::new(true);
static PAGE: AtomicUsize = AtomicUsize::new(0);
static RANGE: AtomicUsize = AtomicUsize::new(1);
/// The load over a range is on show (it reads days of samples).
static LOAD: AtomicBool = AtomicBool::new(false);
static FORCE: AtomicBool = AtomicBool::new(false);
static WAKE: Mutex<Option<Sender<()>>> = Mutex::new(None);
fn wake() {
    if let Some(t) = WAKE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = t.send(());
    }
}
/// Read again now (a page was opened, an action changed something).
pub fn look_now(page: usize) {
    PAGE.store(page, SeqCst);
    wake();
}
pub fn show_load(yes: bool) {
    if !LOAD.swap(yes, SeqCst) && yes {
        wake();
    }
}
pub fn set_range(r: usize) {
    RANGE.store(r, SeqCst);
    wake();
}
/// The lists paceline.exe gives are read again too (a rule was changed).
pub fn lists_now() {
    FORCE.store(true, SeqCst);
    wake();
}
pub fn shown(yes: bool) {
    if VISIBLE.swap(yes, SeqCst) != yes && yes {
        wake();
    }
}

pub fn data_dir() -> PathBuf {
    root().join("data")
}
fn stamp_of(names: &[&str]) -> String {
    names.iter().map(|n| std::fs::metadata(data_dir().join(n)).ok().map(|m| format!("{:?}{}", m.modified().ok(), m.len())).unwrap_or_default()).collect()
}
/// The store changed: its newest files (the load samples and events change with every look and are read anyway).
fn store_stamp() -> String {
    let mut v: Vec<_> = std::fs::read_dir(data_dir().join("store")).into_iter().flatten().flatten().filter(|e| ["journal-", "meter-", "sessions-"].iter().any(|p| e.file_name().to_string_lossy().starts_with(p))).filter_map(|e| Some((e.metadata().ok()?.len(), e.file_name()))).collect();
    v.sort();
    format!("{v:?}")
}
pub fn dismissed() -> Vec<String> {
    app_json().map(|o| super::fmt::names(&o["dismissed"])).unwrap_or_default()
}

pub fn start() {
    let (tx, rx) = channel();
    *WAKE.lock().unwrap() = Some(tx);
    std::thread::spawn(move || reader(rx));
    std::thread::spawn(lists);
}

fn reader(rx: Receiver<()>) {
    let (mut store, mut procs) = (Store::default(), procs::Sampler::default());
    let mut last_ok: Option<Instant> = None;
    let mut ov: (String, Instant, Arc<Overview>) = (String::new(), Instant::now(), Default::default());
    let mut first = true;
    // the processes, every 8 s: rows that change places all the time cannot be read
    let mut seen: (Option<Instant>, Arc<procs::Usage>) = Default::default();
    let mut cores = Vec::new();
    let mut disk = Disk::default();
    let mut heat = super::heat::Watch::default();
    loop {
        let t = Instant::now();
        while rx.try_recv().is_ok() {}
        let now = paceline::util::now_ms() as f64 / 1000.0;
        let page = PAGE.load(SeqCst);
        let r = engine::status();
        let other = r.as_ref().ok().and_then(engine::other_folder);
        let ok = r.ok().filter(|_| other.is_none());
        if ok.is_some() {
            last_ok = Some(Instant::now());
        }
        let runs = ok.is_some() || engine::process_running();
        let (on, bus, upd, dis) = (switch::is_on(), paceline::bus::read(bus_port()).ok(), updates::read(now), dismissed());
        let memory = json(&data_dir().join("memory.json"));
        let reply = ok.clone().unwrap_or_default();
        // the first picture has the engine's data at once; the files on disk follow in the next one
        if first {
            let (reply, upd, bus, memory, dis) = (ok.clone(), upd.clone(), bus.clone(), memory.clone(), dis.clone());
            let other = other.clone();
            super::post(move |a| {
                put(a, reply, last_ok, other, runs, on);
                (a.d.upd, a.d.bus, a.d.memory, a.d.dismissed) = (upd, bus, memory, dis);
                log(&format!("window has its first data after {} ms", paceline::util::now_ms().saturating_sub(paceline::util::process_start_ms())));
            });
            first = false;
        }
        // the limits the temperatures are coloured by
        heat.look();
        let stamp = store_stamp();
        if stamp != ov.0 || ov.1.elapsed().as_secs() >= 60 {
            ov = (stamp, Instant::now(), Arc::new(store.overview(&data_dir(), now)));
        }
        let over = page == super::OVERVIEW;
        let l = (over && LOAD.load(SeqCst)).then(|| Arc::new(load(&mut store, &data_dir(), RANGE.load(SeqCst), now, &reply)));
        let day = over.then(|| (Arc::new(store.range(&data_dir(), now - 3600.0, now, 20, &reply["status"]["steps"])), store.hours(&data_dir(), now), store.episodes(&data_dir(), now)));
        let core = if over || page == super::DETAILS { procs::cores_now(&mut cores) } else { vec![] };
        let busy = if over { disk.read() } else { disk.rest() };
        let (o, p) = (ov.2.clone(), (over || page == super::DETAILS).then(|| {
            if seen.0.is_none_or(|t| t.elapsed().as_secs() >= 8) {
                seen = (Some(Instant::now()), Arc::new(procs.look()));
            }
            seen.1.clone()
        }));
        super::post(move |a| {
            put(a, ok, last_ok, other, runs, on);
            (a.d.upd, a.d.bus, a.d.memory, a.d.dismissed, a.d.ov) = (upd, bus, memory, dis, o);
            if let Some(l) = l.filter(|l| l.range == a.l.range) {
                a.d.load = l;
            }
            if let Some((h, d, f)) = day {
                (a.d.hour, a.d.day, a.d.full) = (h, d, f);
            }
            if !core.is_empty() {
                a.d.cores = core;
            }
            a.d.disk = busy;
            if let Some(p) = p {
                a.d.procs = p;
            }
            if a.page == super::LOG {
                super::acted::look();
            }
        });
        // until the next look; while the window is minimised, until it is shown again
        if VISIBLE.load(SeqCst) {
            let _ = rx.recv_timeout(REFRESH.saturating_sub(t.elapsed()).max(Duration::from_millis(300)));
        }
        while !VISIBLE.load(SeqCst) {
            if rx.recv().is_err() {
                return;
            }
        }
    }
}
/// How busy the disks are: Windows' own counter of the time each of them has nothing to do.
#[derive(Default)]
struct Disk(Option<(paceline::collectors::live::Gpu, Instant)>);
impl Disk {
    /// The busiest disk since the last look. None at the first one, and after a pause: that would be another time's average.
    fn read(&mut self) -> Option<f64> {
        let Some((c, at)) = &mut self.0 else {
            self.0 = Some((paceline::collectors::live::Gpu::with_path("\\PhysicalDisk(*)\\% Idle Time"), Instant::now()));
            return None;
        };
        let l = c.sample();
        let gap = std::mem::replace(at, Instant::now()).elapsed();
        if gap > REFRESH * 5 { None } else { busiest(&l) }
    }
    fn rest(&mut self) -> Option<f64> {
        self.0 = None;
        None
    }
}
/// (each disk and the part of the time it was idle, "_Total" among them) -> how busy the busiest one was.
fn busiest(l: &[(String, f64)]) -> Option<f64> {
    l.iter().filter(|x| x.0 != "_Total" && x.1.is_finite()).map(|x| 100.0 - x.1.clamp(0.0, 100.0)).reduce(f64::max)
}
fn put(a: &mut super::App, reply: Option<Value>, last_ok: Option<Instant>, other: Option<String>, runs: bool, on: bool) {
    let d = &mut a.d;
    d.tried = true;
    if let Some(r) = reply {
        (d.reply, d.ever) = (r, true);
    }
    d.up = d.ever && last_ok.is_some_and(|t| t.elapsed() <= LOST);
    (d.last_ok, d.other, d.engine_runs, d.on) = (last_ok, other, runs, on);
}

/// What takes a program start to read: Start with Windows, your rules, the games. Again when the settings changed.
fn lists() {
    let mut was = String::new();
    let mut at = Instant::now();
    loop {
        let force = FORCE.swap(false, SeqCst);
        let s = stamp_of(&["config.json", "goals.json", "pressure.json", "choices.json", "app.json"]);
        if VISIBLE.load(SeqCst) && (force || s != was || at.elapsed().as_secs() >= 30) {
            (was, at) = (s, Instant::now());
            let boot = paceline::startup::is_on_for(&dir()).ok();
            let (r, g) = (rules::json_of(&["rules", "--json"]), rules::json_of(&["games", "--json"]));
            super::post(move |a| {
                a.d.boot = boot;
                (a.d.rules, a.d.games) = (r.or(a.d.rules.take()), g.or(a.d.games.take()));
            });
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The number is the busiest disk's, measured between two looks; without a counter there is none.
    #[test]
    fn the_disk_is_measured_or_has_no_number() {
        let of = |v: &[(&str, f64)]| busiest(&v.iter().map(|x| (x.0.to_string(), x.1)).collect::<Vec<_>>());
        assert_eq!(of(&[("0 C:", 97.0), ("1 D:", 12.0), ("_Total", 54.0)]), Some(88.0));
        // (Windows gives a little over 100 at times)
        assert_eq!((of(&[("0 C:", 104.0)]), of(&[("_Total", 3.0)]), of(&[])), (Some(0.0), None, None));
        let mut d = Disk::default();
        assert!(d.read().is_none(), "one look says nothing yet");
        std::thread::sleep(Duration::from_millis(300));
        assert!(d.read().is_none_or(|v| (0.0..=100.0).contains(&v)));
        assert!(d.rest().is_none() && d.0.is_none(), "nothing is read while no gauge shows it");
    }
}
