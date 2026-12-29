//! The memory of paused jobs. A pause stops the processor only: on 2026-12-28 91 paused programs still held about 3 GB
//! while a second game started. So each program the game hold has paused is emptied once (`hold.free_memory`): Windows
//! takes its pages out of RAM and reads them back when it runs again; nothing is lost.
//!
//! The engine says at every sample what the hold has paused (`Unloader::set`) and every second how busy the disk is
//! (`Unloader::disk`); a thread of its own does the work, one program after the other, because what was changed in memory
//! goes to the page file. One of several GB goes in parts of `PART_MB`, and the disk is looked at before each of them. This has nothing to do with the memory cleaning of src/memory.rs, which has its own switch.
use crate::jobs::DISK_SLOW_MS;
use crate::pressure::DiskNow;
use std::collections::HashSet;

/// Smaller programs are left alone.
pub const SMALL_MB: f64 = 20.0;
/// One that holds much more than this leaves RAM in parts of this size.
const PART_MB: u64 = 256;
/// The next program, or part, waits until this much a second could have been written for the last one, and `STEP_MS` at least.
const MB_PER_SEC: f64 = 100.0;
const STEP_MS: u64 = 100;
const STEP_MAX_MS: u64 = 10_000;
/// With this many requests waiting the disk is busy, however fast it answers each.
const BUSY_QUEUE: f64 = 4.0;
/// A disk reading older than this says nothing: nothing is emptied.
const FRESH_MS: u64 = 5_000;

/// A program the hold has paused, seen asleep.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paused {
    /// The journal row of its pause: another pause of the same program is another row.
    pub row: u64,
    pub pid: u32,
    pub created: u64,
    pub exe: String,
    /// What it holds in RAM, MB.
    pub mb: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Out {
    /// A part of it, MB; there is more.
    Part(f64),
    /// MB before minus MB after.
    Freed(f64),
    /// Refused, or the program is gone.
    Failed,
    /// It runs again, or is in front now: nothing was done.
    Left,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    pub mb: f64,
    pub jobs: u32,
    pub failed: u32,
}
impl Tally {
    fn is_empty(&self) -> bool {
        self.jobs == 0 && self.failed == 0
    }
    /// "Freed 2.9 GB from 91 paused jobs"
    pub fn words(&self) -> String {
        let jobs = |n: u32| format!("{n} paused job{}", if n == 1 { "" } else { "s" });
        let size = if self.mb >= 1023.5 { crate::jobs::gb(self.mb) } else { format!("{:.0} MB", self.mb) };
        match (self.jobs, self.failed) {
            (0, n) => format!("No memory freed: {} could not be reached", jobs(n)),
            (n, 0) => format!("Freed {size} from {}", jobs(n)),
            (n, f) => format!("Freed {size} from {}, {f} could not be reached", jobs(n)),
        }
    }
}

/// How long the next program waits after one that gave back `mb`.
pub fn wait_ms(mb: f64) -> u64 {
    (STEP_MS + (mb.max(0.0) / MB_PER_SEC * 1000.0) as u64).min(STEP_MAX_MS)
}

/// The disk has room for the writes. One that cannot be read has none.
pub fn disk_calm(d: Option<&DiskNow>) -> bool {
    d.is_some_and(|d| d.wait_ms() <= DISK_SLOW_MS && d.queue < BUSY_QUEUE)
}

/// Which program is next, and what came of it. Decides from plain values only.
#[derive(Default)]
pub struct Plan {
    on: bool,
    list: Vec<Paused>,
    /// The pauses that had their turn, whatever came of it.
    done: HashSet<u64>,
    /// When the disk was last seen calm; None: busy at the last look.
    calm: Option<u64>,
    /// The pause whose program is being emptied.
    running: Option<u64>,
    /// Counted already: a part of it left RAM.
    begun: HashSet<u64>,
    sum: Tally,
    /// The part of `sum` the journal has.
    told: Tally,
    said: bool,
}
impl Plan {
    /// A new hold counts from nothing.
    pub fn begin(&mut self) {
        (self.sum, self.told, self.said) = Default::default();
    }
    /// One sample. `on`: the setting is on and what the hold waits for is still there. `open`: the rows of every pause of
    /// the hold. `list`: those of them that may be emptied.
    pub fn set(&mut self, on: bool, open: &HashSet<u64>, mut list: Vec<Paused>) {
        self.done.retain(|r| open.contains(r));
        self.begun.retain(|r| open.contains(r));
        // the largest first: they help most
        list.retain(|p| p.mb >= SMALL_MB && open.contains(&p.row));
        list.sort_by(|a, b| b.mb.total_cmp(&a.mb));
        (self.on, self.list) = (on, list);
    }
    pub fn disk(&mut self, calm: bool, ms: u64) {
        self.calm = calm.then_some(ms);
    }
    fn waiting(&self) -> Option<&Paused> {
        self.list.iter().find(|p| self.on && !self.done.contains(&p.row))
    }
    /// The next program, if one may be emptied now. It had its turn with that, unless only a part of it goes (`note`).
    pub fn next(&mut self, ms: u64) -> Option<Paused> {
        if !self.calm.is_some_and(|t| ms.saturating_sub(t) <= FRESH_MS) {
            return None;
        }
        let p = self.waiting()?.clone();
        self.done.insert(p.row);
        self.running = Some(p.row);
        Some(p)
    }
    pub fn note(&mut self, o: Out) {
        let Some(row) = self.running.take() else { return };
        match o {
            Out::Part(mb) | Out::Freed(mb) => {
                self.sum.mb += mb.max(0.0);
                self.sum.jobs += self.begun.insert(row) as u32;
                if matches!(o, Out::Part(_)) {
                    self.done.remove(&row);
                }
            }
            Out::Failed => self.sum.failed += !self.begun.contains(&row) as u32,
            Out::Left => {}
        }
    }
    /// What the journal has to say now: once when all had their turn, and at the end what came after that.
    pub fn report(&mut self) -> Option<String> {
        let new = Tally { mb: self.sum.mb - self.told.mb, jobs: self.sum.jobs - self.told.jobs, failed: self.sum.failed - self.told.failed };
        if self.running.is_some() || new.is_empty() || self.on && (self.said || self.waiting().is_some()) {
            return None;
        }
        (self.told, self.said) = (self.sum, true);
        Some(new.words())
    }
    /// For the status: this hold's sum, null while there is none.
    pub fn json(&self) -> serde_json::Value {
        let t = &self.sum;
        if t.is_empty() { serde_json::Value::Null } else { serde_json::json!({"mb": t.mb.round(), "jobs": t.jobs, "failed": t.failed, "words": t.words()}) }
    }
}

#[cfg(windows)]
pub use win::Unloader;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::actuate::{empty_memory, Ident, RamLimits};
    use crate::collectors::live;
    use crate::safety::AcGuard;
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::Duration;

    #[derive(Default)]
    struct Shared {
        plan: Plan,
        guard: Arc<AcGuard>,
    }
    fn lock(m: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn awake_ms() -> u64 {
        (crate::util::awake_secs() * 1000.0) as u64
    }
    /// One program or a part of it, looked at again at this moment: still the same one, still asleep, not in front.
    fn empty(p: &Paused, guard: &AcGuard, was: &mut Option<RamLimits>) -> Out {
        let snap = live::snapshot();
        match snap.iter().find(|s| s.pid == p.pid && s.created == p.created) {
            None => return Out::Failed,
            Some(s) if !s.asleep || live::front().pid == p.pid => return Out::Left,
            Some(_) => {}
        }
        match empty_memory(p.pid, Ident { exe: &p.exe, created: p.created }, guard, PART_MB << 20, was) {
            Ok((before, after, more)) => {
                let mb = before.saturating_sub(after) as f64 / 1_048_576.0;
                if more { Out::Part(mb) } else { Out::Freed(mb) }
            }
            Err(_) => Out::Failed,
        }
    }

    /// The engine's side. The thread starts with the first program there is to empty, and sleeps while there is none.
    #[derive(Default)]
    pub struct Unloader {
        shared: Arc<Mutex<Shared>>,
        t: Option<std::thread::JoinHandle<()>>,
    }
    impl Unloader {
        pub fn begin(&self) {
            lock(&self.shared).plan.begin();
        }
        pub fn set(&self, on: bool, open: &HashSet<u64>, list: Vec<Paused>, guard: &AcGuard) {
            let mut s = lock(&self.shared);
            if !list.is_empty() {
                s.guard = Arc::new(guard.clone());
            }
            s.plan.set(on, open, list);
        }
        pub fn disk(&mut self, d: Option<&DiskNow>) {
            let mut s = lock(&self.shared);
            s.plan.disk(disk_calm(d), awake_ms());
            if s.plan.calm.is_none() || s.plan.waiting().is_none() {
                return;
            }
            drop(s);
            if let Some(t) = &self.t {
                return t.thread().unpark();
            }
            let shared = self.shared.clone();
            // the programs that are half out, and the limits each had: a later hold ends what this one began
            let mut half = std::collections::HashMap::<(u32, u64), Option<RamLimits>>::new();
            self.t = std::thread::Builder::new().name("unload".into()).stack_size(256 * 1024).spawn(move || loop {
                let next = {
                    let mut s = lock(&shared);
                    s.plan.next(awake_ms()).map(|p| (p, s.guard.clone()))
                };
                let Some((p, guard)) = next else {
                    std::thread::park();
                    continue;
                };
                let o = empty(&p, &guard, half.entry((p.pid, p.created)).or_default());
                half.retain(|k, was| was.is_some() && live::identity(k.0).is_some_and(|i| i.1 == k.1));
                lock(&shared).plan.note(o);
                std::thread::sleep(Duration::from_millis(wait_ms(if let Out::Freed(mb) | Out::Part(mb) = o { mb } else { 0.0 })));
            }).ok();
        }
        pub fn report(&self) -> Option<String> {
            lock(&self.shared).plan.report()
        }
        /// The engine ends: nothing more is begun, and what is not in the journal yet comes back.
        pub fn finish(&self) -> Option<String> {
            lock(&self.shared).plan.on = false;
            for _ in 0..20 {
                if lock(&self.shared).plan.running.is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            self.report()
        }
        pub fn json(&self) -> serde_json::Value {
            lock(&self.shared).plan.json()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(row: u64, mb: f64) -> Paused {
        Paused { row, pid: 100 + row as u32, created: 7, exe: "node.exe".into(), mb }
    }
    fn rows(r: &[u64]) -> HashSet<u64> {
        r.iter().copied().collect()
    }
    fn all(l: &mut Plan, ms: u64) -> Vec<u64> {
        std::iter::from_fn(|| l.next(ms).map(|x| (l.note(Out::Freed(x.mb)), x.row).1)).collect()
    }

    /// Only what the hold has paused, the largest first, small ones never, each pause once however often it is named.
    #[test]
    fn each_pause_once_and_small_ones_never() {
        let mut l = Plan::default();
        l.disk(true, 1000);
        let list = vec![p(1, 40.0), p(2, 19.9), p(3, 900.0), p(9, 500.0)];
        l.set(true, &rows(&[1, 2, 3]), list.clone());
        assert_eq!(all(&mut l, 1000), [3, 1], "9 is no pause of this hold, 2 is small");
        l.set(true, &rows(&[1, 2, 3]), list);
        assert_eq!(all(&mut l, 1000), Vec::<u64>::new());
        // off the list for a moment (in front, or the quiet minute after the game) and back: still the same pause
        l.set(false, &rows(&[1, 2, 3]), vec![]);
        l.set(true, &rows(&[1, 2, 3]), vec![p(1, 40.0)]);
        assert_eq!(all(&mut l, 1000), Vec::<u64>::new());
        // it ran and was paused again: another pause
        l.set(true, &rows(&[4]), vec![Paused { row: 4, ..p(1, 60.0) }]);
        assert_eq!(all(&mut l, 1000), [4]);
    }
    /// Off, nothing. A busy disk stops it between two programs and it goes on after; an old or missing reading is no calm disk.
    #[test]
    fn the_setting_and_a_busy_disk_stop_it() {
        let mut l = Plan::default();
        let open = rows(&[1, 2]);
        l.disk(true, 1000);
        l.set(false, &open, vec![p(1, 50.0), p(2, 60.0)]);
        assert!(l.next(1000).is_none() && l.report().is_none() && l.json().is_null());
        l.set(true, &open, vec![p(1, 50.0), p(2, 60.0)]);
        assert_eq!(l.next(1000).map(|x| x.row), Some(2));
        l.note(Out::Freed(60.0));
        l.disk(false, 2000);
        assert!(l.next(2000).is_none() && l.next(60_000).is_none());
        l.disk(true, 61_000);
        assert!(l.next(61_000 + FRESH_MS + 1).is_none(), "the engine stood still: the reading is old");
        assert_eq!(l.next(62_000).map(|x| x.row), Some(1));
        let d = |ms: f64, queue: f64| DiskNow { ms, queue, per_sec: 900.0, ..Default::default() };
        assert!(disk_calm(Some(&d(0.4, 1.0))) && disk_calm(Some(&d(10.0, 0.0))));
        assert!(!disk_calm(Some(&d(10.1, 0.0))) && !disk_calm(Some(&d(0.4, 4.0))) && !disk_calm(None));
        assert_eq!((wait_ms(0.0), wait_ms(100.0), wait_ms(9000.0)), (100, 1100, 10_000));
    }
    /// One of several GB goes in parts: the disk is asked before each, it is one job in the count, and told when all of it is out.
    #[test]
    fn a_very_large_one_goes_in_parts() {
        let mut l = Plan::default();
        let open = rows(&[1, 2]);
        l.disk(true, 0);
        l.set(true, &open, vec![p(1, 600.0), p(2, 500.0)]);
        assert_eq!(l.next(0).map(|x| x.row), Some(1));
        l.note(Out::Part(256.0));
        assert!(l.report().is_none());
        l.disk(false, 1000);
        assert!(l.next(1000).is_none(), "busy between two parts");
        l.disk(true, 2000);
        assert_eq!(l.next(2000).map(|x| x.row), Some(1), "the same one goes on");
        l.note(Out::Freed(344.0));
        assert_eq!(l.next(2000).map(|x| x.row), Some(2));
        l.note(Out::Part(256.0));
        l.next(2000);
        l.note(Out::Failed);
        assert_eq!(l.report().as_deref(), Some("Freed 856 MB from 2 paused jobs"));
        assert!(l.next(2000).is_none());
    }
    /// A failure is counted and not tried again. The journal gets one line when all had their turn, one more for what came
    /// later, and together they are what the page says.
    #[test]
    fn it_is_told_once_and_the_rest_at_the_end() {
        let mut l = Plan::default();
        let open = rows(&[1, 2, 3]);
        l.disk(true, 0);
        l.set(true, &open, vec![p(1, 2048.0), p(2, 921.6)]);
        l.next(0);
        assert!(l.report().is_none(), "one is being emptied");
        l.note(Out::Freed(2048.0));
        assert!(l.report().is_none(), "one still waits");
        l.next(0);
        l.note(Out::Failed);
        assert_eq!(l.report().as_deref(), Some("Freed 2.0 GB from 1 paused job, 1 could not be reached"));
        assert!(l.next(0).is_none() && l.report().is_none(), "never a second try, never a second line");
        l.set(true, &open, vec![p(3, 30.0)]);
        l.next(0);
        l.note(Out::Freed(29.6));
        assert!(l.report().is_none(), "the hold goes on");
        l.set(false, &open, vec![]);
        assert_eq!(l.report().as_deref(), Some("Freed 30 MB from 1 paused job"));
        assert_eq!((l.report(), l.json()["jobs"].as_u64(), l.json()["words"].as_str()), (None, Some(2), Some("Freed 2.0 GB from 2 paused jobs, 1 could not be reached")));
        l.begin();
        assert!(l.json().is_null() && l.report().is_none());
        assert_eq!(Tally { mb: 2964.0, jobs: 91, failed: 0 }.words(), "Freed 2.9 GB from 91 paused jobs");
        assert_eq!(Tally { failed: 3, ..Default::default() }.words(), "No memory freed: 3 paused jobs could not be reached");
    }
}
