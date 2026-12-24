//! What the owner feels, measured: how late a normal program gets its turn.
//!
//! A thread at normal priority sleeps 100 ms and looks how much later than that it runs again. Every program in front
//! waits in the same line, so this is the delay of a key press or a frame, and it costs ten short wake-ups a second.
//! Frame times would say more, but only exist while a game is in front and PresentMon is installed.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const STEP: Duration = Duration::from_millis(100);
const KEEP: usize = 600;

#[derive(Clone, Default)]
pub struct Feel(Arc<Mutex<VecDeque<(Instant, f64)>>>);

impl Feel {
    pub fn start() -> Feel {
        let f = Feel::default();
        let me = f.clone();
        let _ = std::thread::Builder::new().name("feel".into()).stack_size(64 * 1024).spawn(move || loop {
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
    }
    /// 19 of 20 turns came sooner than this, over the last `secs`; None with too few of them.
    pub fn p95(&self, secs: u64) -> Option<f64> {
        let q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<f64> = q.iter().rev().take_while(|x| x.0.elapsed().as_secs() < secs).map(|x| x.1).collect();
        // one turn that waited seconds is an answer too, however few there were
        if v.len() < 10 && !v.iter().any(|l| *l >= 500.0) {
            return None;
        }
        v.sort_by(f64::total_cmp);
        Some(v[(v.len() * 95 / 100).min(v.len() - 1)])
    }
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
        let g = Feel::default();
        g.push(4_000.0);
        assert_eq!(g.p95(10), Some(4_000.0), "a stuck PC gives few turns, and they count");
    }
}
