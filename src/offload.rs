//! Everything that can wait for a disk or another program, off the sampling thread.
//!
//! On 2026-12-23 at 19:06:39 the engine took no sample for 18 s: that look wrote two journal rows ("would do", nothing
//! was changed) and waited for each to reach a disk with 109 requests in its queue. So: the sampling thread hands
//! rows to Windows and goes on; syncing, the bulk store, file times, governor2's log, the bus, the
//! memory helper and the folder reads of the anti-cheat check each happen on a thread that may wait.
use serde_json::Value;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

fn thread(name: &str, f: impl FnOnce() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).stack_size(256 * 1024).spawn(f).ok()
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- the store ----------

enum Job {
    Append(Vec<(PathBuf, String)>),
    Replace(PathBuf, String),
    Sync(std::fs::File),
}
/// Writes the bulk store and syncs the journal.
pub struct Writer {
    tx: Option<Sender<Job>>,
    t: Option<std::thread::JoinHandle<()>>,
    /// The disk is slow now: the journal is not synced (that would hold up the next row too).
    pub slow: Arc<AtomicBool>,
}
impl Writer {
    pub fn start() -> Writer {
        let (tx, rx) = channel::<Job>();
        let slow = Arc::new(AtomicBool::new(false));
        let s = slow.clone();
        let t = thread("writer", move || {
            let mut waiting: Option<std::fs::File> = None;
            loop {
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(Job::Append(files)) => {
                        let _ = crate::storage::append_all(&files);
                    }
                    Ok(Job::Replace(p, text)) => {
                        let _ = crate::config::write_atomic(&p, &text);
                    }
                    Ok(Job::Sync(f)) => waiting = Some(f),
                    Err(RecvTimeoutError::Timeout) if s.load(Ordering::Relaxed) => {}
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(f) = waiting.take() {
                            let _ = f.sync_data();
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        if let Some(f) = waiting.take() {
                            let _ = f.sync_data();
                        }
                        return;
                    }
                }
            }
        });
        Writer { tx: Some(tx), t, slow }
    }
    pub fn append(&self, files: Vec<(PathBuf, String)>) {
        if let Some(tx) = self.tx.as_ref().filter(|_| !files.is_empty()) {
            let _ = tx.send(Job::Append(files));
        }
    }
    /// A whole file, written anew.
    pub fn replace(&self, p: PathBuf, text: String) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Job::Replace(p, text));
        }
    }
    pub fn journal(&self, dir: &Path) -> JournalFile {
        JournalFile { dir: dir.to_path_buf(), day: String::new(), f: None, tx: self.tx.clone() }
    }
    /// Everything handed over is written, the journal synced. The journal files must be gone by then.
    pub fn finish(&mut self) {
        self.tx = None;
        if let Some(t) = self.t.take() {
            let _ = t.join();
        }
    }
}

/// The undo journal. A row is in Windows' hands before its change is made, so it survives an engine that crashes or is
/// killed. It is synced to the disk a moment later: only a power cut could lose it before, and that ends every process
/// the row is about.
pub struct JournalFile {
    dir: PathBuf,
    day: String,
    f: Option<std::fs::File>,
    tx: Option<Sender<Job>>,
}
impl JournalFile {
    #[cfg(test)]
    pub fn at(dir: &Path) -> JournalFile {
        JournalFile { dir: dir.into(), day: String::new(), f: None, tx: None }
    }
    pub fn append<T: serde::Serialize>(&mut self, ts: u64, rec: &T) -> std::io::Result<()> {
        let mut line = serde_json::to_string(rec).map_err(std::io::Error::other)?;
        line.push('\n');
        let day = crate::util::day_string(ts);
        if self.f.is_none() || day != self.day {
            std::fs::create_dir_all(&self.dir)?;
            // kept open: opening it anew for every row reads the folder again
            self.f = Some(crate::storage::open_append(&self.dir.join(format!("journal-{day}.jsonl")))?);
            self.day = day;
        }
        let f = self.f.as_mut().ok_or_else(|| std::io::Error::other("no journal file"))?;
        if let Err(e) = f.write_all(line.as_bytes()) {
            self.f = None;
            return Err(e);
        }
        if let (Some(tx), Ok(h)) = (&self.tx, f.try_clone()) {
            let _ = tx.send(Job::Sync(h));
        }
        Ok(())
    }
}

// ---------- files that are watched ----------

#[derive(Clone, Default)]
pub struct Seen {
    pub config: Option<SystemTime>,
    pub goals: Option<SystemTime>,
    /// data/pressure.json, beside config.json
    pub pressure: Option<SystemTime>,
    /// data/choices.json
    pub choices: Option<SystemTime>,
    pub stop: bool,
    /// governor2's log, its newest part (collectors::governor2_log_tail)
    pub gov2_tail: Option<String>,
}
pub struct Watch {
    now: Arc<Mutex<Seen>>,
    exes: Arc<Mutex<HashSet<u32>>>,
    end: Arc<AtomicBool>,
    known: HashSet<(u32, u64)>,
}
/// The anti-cheat answer of a running program is read again this often (safety::ac_guard_ahead keeps it longer).
const REREAD_SECS: u64 = 300;
fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}
impl Watch {
    pub fn start(config: PathBuf, goals: PathBuf, stop: PathBuf) -> Watch {
        let pressure = config.with_file_name("pressure.json");
        let choices = config.with_file_name("choices.json");
        let look = move |s: &mut Seen| (s.config, s.goals, s.pressure, s.choices, s.stop) = (mtime(&config), mtime(&goals), mtime(&pressure), mtime(&choices), stop.exists());
        let mut first = Seen { gov2_tail: crate::collectors::governor2_log_tail(), ..Default::default() };
        look(&mut first);
        let w = Watch { now: Arc::new(Mutex::new(first.clone())), exes: Default::default(), end: Default::default(), known: HashSet::new() };
        let (now, exes, end) = (w.now.clone(), w.exes.clone(), w.end.clone());
        thread("watch", move || {
            let (mut s, mut at) = (first, Instant::now());
            let mut paths: std::collections::HashMap<String, Instant> = Default::default();
            while !end.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                look(&mut s);
                if at.elapsed().as_secs() >= 5 {
                    at = Instant::now();
                    s.gov2_tail = crate::collectors::governor2_log_tail();
                }
                *lock(&now) = s.clone();
                #[cfg(windows)]
                for pid in std::mem::take(&mut *lock(&exes)) {
                    if let Some(p) = crate::collectors::live::exe_path(pid) {
                        paths.entry(p).or_insert_with(|| Instant::now().checked_sub(Duration::from_secs(REREAD_SECS)).unwrap_or_else(Instant::now));
                    }
                }
                // a few at a time: a start with hundreds of programs is no burst of folder reads
                for (p, t) in paths.iter_mut().filter(|x| x.1.elapsed().as_secs() >= REREAD_SECS).take(8) {
                    crate::safety::ac_guard_ahead(p);
                    *t = Instant::now();
                }
                if paths.len() > 2000 {
                    paths.clear();
                }
            }
        });
        w
    }
    pub fn now(&self) -> Seen {
        lock(&self.now).clone()
    }
    /// The programs that run now: new ones get their anti-cheat answer read ahead.
    pub fn programs(&mut self, procs: impl Iterator<Item = (u32, u64)>) {
        let all: HashSet<(u32, u64)> = procs.collect();
        let new: Vec<u32> = all.difference(&self.known).map(|p| p.0).collect();
        self.known = all;
        if !new.is_empty() {
            lock(&self.exes).extend(new);
        }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.end.store(true, Ordering::Relaxed);
    }
}

// ---------- the bus, and who plays sound ----------

#[derive(Default)]
struct BusNow {
    all: Option<(Value, Instant)>,
    sound: HashSet<u32>,
}
pub struct Bus {
    tx: Sender<(u16, Value, f64, f64)>,
    now: Arc<Mutex<BusNow>>,
}
impl Bus {
    pub fn start() -> Bus {
        let (tx, rx): (_, Receiver<(u16, Value, f64, f64)>) = channel();
        let now: Arc<Mutex<BusNow>> = Default::default();
        let me = now.clone();
        thread("bus", move || {
            while let Ok(mut m) = rx.recv() {
                // it waited: only the newest counts
                while let Ok(n) = rx.try_recv() {
                    m = n;
                }
                let (port, signals, c, r) = m;
                let _ = crate::bus::publish(port, "process", &signals, c, r);
                let all = crate::bus::read(port).ok().map(|v| (v, Instant::now()));
                #[cfg(windows)]
                let sound = crate::collectors::live::playing_sound().into_iter().collect();
                #[cfg(not(windows))]
                let sound = HashSet::new();
                *lock(&me) = BusNow { all, sound };
            }
        });
        Bus { tx, now }
    }
    /// Publishes this plugin's signals and asks for everyone's; the answer is there at a later look.
    pub fn tick(&self, port: u16, signals: Value, cpu: f64, ram: f64) {
        let _ = self.tx.send((port, signals, cpu, ram));
    }
    /// Every signal as last read; none when that is over 12 s ago (the hub is gone or stuck).
    pub fn all(&self) -> Value {
        lock(&self.now).all.as_ref().filter(|x| x.1.elapsed().as_secs() < 12).map(|x| x.0.clone()).unwrap_or(Value::Null)
    }
    pub fn sound(&self) -> HashSet<u32> {
        lock(&self.now).sound.clone()
    }
}

// ---------- the memory helper ----------

pub struct MemAnswer {
    pub helper: Option<crate::memory::HelperStatus>,
    /// how long the helper took to say how it is
    pub asked_ms: f64,
    /// a clean was asked for, and the helper was there
    pub cleaned: bool,
}
/// Asks the memory helper: its status, and a clean when it is wanted. The helper may take seconds on a stuck disk.
pub struct Helper {
    tx: Sender<bool>,
    rx: Receiver<MemAnswer>,
    pub waiting: bool,
}
impl Helper {
    pub fn start() -> Helper {
        let (tx, asked) = channel::<bool>();
        let (answer, rx) = channel();
        thread("memory", move || {
            while let Ok(clean) = asked.recv() {
                let t = Instant::now();
                let mut helper = crate::memory::helper_call("GET", "/status");
                let asked_ms = t.elapsed().as_secs_f64() * 1000.0;
                let cleaned = clean && helper.is_some();
                if cleaned {
                    helper = crate::memory::helper_call("POST", "/purge?why=auto").or(helper);
                }
                if answer.send(MemAnswer { helper, asked_ms, cleaned }).is_err() {
                    return;
                }
            }
        });
        Helper { tx, rx, waiting: false }
    }
    pub fn ask(&mut self, clean: bool) {
        self.waiting = self.tx.send(clean).is_ok();
    }
    pub fn answer(&mut self) -> Option<MemAnswer> {
        let a = self.rx.try_recv().ok()?;
        self.waiting = false;
        Some(a)
    }
}

/// Names the step of a look that took long, so the next gap in the samples has its cause on disk.
pub struct Laps {
    at: Instant,
    pub slow: Vec<(&'static str, u64)>,
}
impl Laps {
    pub const SLOW_MS: u64 = 1_500;
    pub fn start() -> Laps {
        Laps { at: Instant::now(), slow: vec![] }
    }
    pub fn lap(&mut self, step: &'static str) {
        let ms = self.at.elapsed().as_millis() as u64;
        if ms >= Laps::SLOW_MS {
            self.slow.push((step, ms));
        }
        self.at = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_journal_row_is_readable_at_once_and_a_slow_disk_syncs_nothing() {
        let d = crate::util::test_dir("journalfile");
        let mut w = Writer::start();
        w.slow.store(true, Ordering::Relaxed);
        let mut j = w.journal(&d);
        let t0 = 1_800_000_000;
        for i in 0..3u64 {
            j.append(t0, &serde_json::json!({"id": i})).unwrap();
            let text = std::fs::read_to_string(d.join(format!("journal-{}.jsonl", crate::util::day_string(t0)))).unwrap();
            assert_eq!(text.lines().count() as u64, i + 1, "another process (the next engine) reads the row before the change is made");
        }
        j.append(t0 + 86_400, &serde_json::json!({"id": 9})).unwrap();
        assert!(d.join(format!("journal-{}.jsonl", crate::util::day_string(t0 + 86_400))).exists(), "a new day, a new file");
        // a fresh install has no store folder yet
        w.append(vec![(d.join("new").join("samples-x.jsonl"), "first\n".into())]);
        w.append(vec![(d.join("samples-x.jsonl"), "a\n".into()), (d.join("samples-x.jsonl"), "b\n".into())]);
        drop(j);
        w.finish();
        assert_eq!(std::fs::read_to_string(d.join("samples-x.jsonl")).unwrap(), "a\nb\n", "what was handed over is on disk when the engine ends");
        assert_eq!(std::fs::read_to_string(d.join("new").join("samples-x.jsonl")).unwrap(), "first\n");
    }
}
