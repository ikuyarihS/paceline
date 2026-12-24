//! What the owner feels, measured: how late a normal program gets its turn.
//!
//! A thread at normal priority sleeps 100 ms and looks how much later than that it runs again. Every program in front
//! waits in the same line, so this is the delay of a key press or a frame, and it costs ten short wake-ups a second.
//! Which core it wakes on decides what it reads: beside a full core a quieter one can be had, and a program does not
//! choose. So each turn starts from another core, all around the CPU.
//! Frame times would say more, but only exist while a game is in front and PresentMon is installed.
use std::collections::VecDeque;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_millis(100);
const KEEP: usize = 600;

#[derive(Clone, Default)]
pub struct Feel(Arc<Mutex<VecDeque<(Instant, f64)>>>, Arc<std::sync::atomic::AtomicUsize>);

impl Feel {
    pub fn start() -> Feel {
        let f = Feel::default();
        let me = f.clone();
        let _ = std::thread::Builder::new().name("feel".into()).stack_size(64 * 1024).spawn(move || for turn in 0usize.. {
            start_from_core(turn);
            let (t, awake) = (Instant::now(), crate::util::awake_secs());
            std::thread::sleep(STEP);
            let late = t.elapsed().saturating_sub(STEP).as_secs_f64() * 1000.0;
            // the PC slept in between: nobody waited
            if late > 1000.0 && (crate::util::awake_secs() - awake) * 1000.0 < late / 2.0 {
                continue;
            }
            // only this struct's thread is left: the engine ended
            if Arc::strong_count(&me.0) == 1 {
                return;
            }
            me.push(late);
        });
        f
    }
    pub fn push(&self, late_ms: f64) {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        q.push_back((Instant::now(), late_ms));
        while q.len() > KEEP {
            q.pop_front();
        }
        let n = self.1.load(Relaxed) + 1;
        self.1.store(n.min(KEEP), Relaxed);
    }
    /// The turns measured since the last call, oldest first.
    pub fn fresh(&self) -> Vec<f64> {
        let q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.1.swap(0, Relaxed).min(q.len());
        q.iter().skip(q.len() - n).map(|x| x.1).collect()
    }
    /// 19 of 20 turns came sooner than this, over the last `secs`; None with too few of them.
    pub fn p95(&self, secs: u64) -> Option<f64> {
        let q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<f64> = q.iter().rev().take_while(|x| x.0.elapsed().as_secs() < secs).map(|x| x.1).collect();
        // a second of turns at least: ten quick ones, or two that waited half a second each
        if v.iter().map(|l| STEP.as_secs_f64() * 1000.0 + l).sum::<f64>() < 1000.0 {
            return None;
        }
        late_of(&mut v)
    }
}
/// 19 of 20 of these came sooner. None without any.
pub fn late_of(v: &mut [f64]) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    v.get((v.len() * 95 / 100).min(v.len().saturating_sub(1))).copied()
}
/// The core Windows looks at first for this thread's next turn. The step shares no factor with the count,
/// so it comes to every core in time.
fn start_from_core(turn: usize) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadIdealProcessor};
    let n = std::thread::available_parallelism().map_or(1, |n| n.get()).min(64);
    unsafe { SetThreadIdealProcessor(GetCurrentThread(), (turn * step_of(n) % n) as u32) };
}
/// `n` is 64 at most, and no such number has all three.
fn step_of(n: usize) -> usize {
    [5, 7, 11].into_iter().find(|s| n % s != 0).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_turns_are_told_from_a_few_and_from_many() {
        let f = Feel::default();
        assert_eq!(f.p95(10), None, "nothing measured is no zero");
        (0..95).for_each(|_| f.push(1.0));
        (0..5).for_each(|_| f.push(80.0));
        assert_eq!(f.p95(10), Some(80.0));
        assert_eq!((f.fresh().len(), f.fresh().len()), (100, 0), "each turn is handed out once");
        f.push(7.0);
        assert_eq!(f.fresh(), vec![7.0]);
        let few = Feel::default();
        (0..6).for_each(|_| few.push(450.0));
        assert_eq!(few.p95(5), Some(450.0), "few turns because each waited");
        for n in 1..=64 {
            assert_eq!((0..n).map(|t| t * step_of(n) % n).collect::<std::collections::HashSet<_>>().len(), n, "{n} cores");
        }
        let g = Feel::default();
        g.push(4_000.0);
        assert_eq!(g.p95(10), Some(4_000.0), "a stuck PC gives few turns, and they count");
    }
}
