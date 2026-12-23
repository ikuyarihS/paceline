//! The engine meters its own CPU, RAM and disk writes every sample and logs them (kind "meter").
//! Budget (plan): under 0.5% of total CPU as a 1-minute MEAN (one spike cannot flip it, one dip
//! cannot hide a steady overrun), RAM under 80 MB. Over budget: sampling drops to 5 s.
use serde::Serialize;
use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct Budget {
    pub cpu_pct: f64,
    pub ram_mb: f64,
}
impl Default for Budget {
    fn default() -> Self {
        Budget { cpu_pct: 0.5, ram_mb: 80.0 }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct MeterSample {
    pub ts: u64,
    pub cpu_pct: f64,
    pub cpu_pct_1m: f64,
    pub ram_mb: f64,
    pub write_kb: f64,
    pub over_budget: bool,
}

pub struct SelfMeter {
    pub budget: Budget,
    ncpu: u32,
    prev: Option<(u64, u64, u64)>,
    window: VecDeque<(u64, f64)>,
}

impl SelfMeter {
    pub fn new(ncpu: u32) -> Self {
        SelfMeter { budget: Budget::default(), ncpu: ncpu.max(1), prev: None, window: VecDeque::new() }
    }
    /// now_ms wall clock, cpu in 100 ns units (kernel+user), working set and total written bytes.
    pub fn sample(&mut self, now_ms: u64, cpu_100ns: u64, ws_bytes: u64, write_bytes: u64) -> Option<MeterSample> {
        let (pm, pc, pw) = self.prev.replace((now_ms, cpu_100ns, write_bytes))?;
        if now_ms <= pm {
            return None;
        }
        let pct = crate::collectors::cpu_percent(cpu_100ns.saturating_sub(pc), (now_ms - pm) * 10_000, self.ncpu);
        self.window.push_back((now_ms, pct));
        while let Some(&(t, _)) = self.window.front() {
            if now_ms - t > 60_000 {
                self.window.pop_front();
            } else {
                break;
            }
        }
        let avg = self.window.iter().map(|x| x.1).sum::<f64>() / self.window.len() as f64;
        let ram = ws_bytes as f64 / 1_048_576.0;
        Some(MeterSample {
            ts: now_ms / 1000,
            cpu_pct: pct,
            cpu_pct_1m: avg,
            ram_mb: ram,
            write_kb: write_bytes.saturating_sub(pw) as f64 / 1024.0,
            over_budget: avg > self.budget.cpu_pct || ram > self.budget.ram_mb,
        })
    }
}

/// Sampling interval: 5 s over budget, 1 s while a game is in front, else 2 s.
pub fn interval_secs(over_budget: bool, game_in_front: bool) -> u64 {
    if over_budget {
        5
    } else if game_in_front {
        1
    } else {
        2
    }
}

/// How long the engine sleeps after a sample whose work took `worked`: the rest of the interval,
/// so the samples stay `interval` apart (sleeping the whole interval after the
/// work put the 5 s samples 6 to 8 s apart over budget, when the work is heavy, and the game
/// judge's gaps are seconds). Work longer than the interval: the next sample at once.
pub fn sleep_after(interval_secs: u64, worked: std::time::Duration) -> std::time::Duration {
    std::time::Duration::from_secs(interval_secs).saturating_sub(worked)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mean_budget_spike_and_steady_overrun() {
        let mut m = SelfMeter::new(16);
        let (mut t, mut cpu) = (0u64, 0u64);
        assert!(m.sample(t, cpu, 10 << 20, 0).is_none());
        // 2 s steps; 0.1% of 16 cpus = 0.016 cpu-seconds per second
        let step = |pct: f64| (pct / 100.0 * 16.0 * 2.0 * 1e7) as u64;
        let mut last = None;
        for i in 0..30 {
            t += 2000;
            cpu += if i == 10 { step(5.0) } else { step(0.1) };
            last = m.sample(t, cpu, 10 << 20, 4096 * i);
        }
        let s = last.clone().unwrap();
        assert!(!s.over_budget, "one spike must not flip the 1-minute mean: {s:?}");
        assert!((s.write_kb - 4.0).abs() < 1e-9);
        for _ in 0..30 {
            t += 2000;
            cpu += step(1.0);
            last = m.sample(t, cpu, 10 << 20, 0);
        }
        assert!(last.unwrap().over_budget, "a steady 1% is over budget");
        let s = m.sample(t + 2000, cpu, 200 << 20, 0).unwrap();
        assert!(s.over_budget && s.ram_mb > 80.0);
        assert_eq!(interval_secs(true, true), 5);
        assert_eq!(interval_secs(false, true), 1);
        assert_eq!(interval_secs(false, false), 2);
    }
    /// the sample's own work is taken out of the wait, so samples stay on time
    #[test]
    fn samples_stay_one_interval_apart() {
        use std::time::Duration;
        assert_eq!(sleep_after(5, Duration::from_millis(2500)), Duration::from_millis(2500), "2.5 s of work over budget: 5 s apart, not 7.5");
        assert_eq!(sleep_after(1, Duration::from_millis(30)), Duration::from_millis(970));
        assert_eq!(sleep_after(2, Duration::ZERO), Duration::from_secs(2));
        assert_eq!(sleep_after(5, Duration::from_secs(9)), Duration::ZERO, "work over the interval: next sample at once");
    }
}
