//! The adaptive core: Thompson sampling per app + context + dimension, interleaved trials
//! (baseline, arm, baseline), share-based rollback, 90% posterior keep over >= 5 trials,
//! 30-day evidence half-life, re-explore on app/driver/topology change, "felt worse".
use crate::config::LearnerCfg;
use crate::util::median;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Discrete arms per dimension; the first value is the baseline (= the rule result).
pub const ARMS: &[(&str, &[&str])] = &[
    ("cpu_set", &["ALL", "PCORE", "PCORE_PLUS_ECORE", "NO_SMT_SIBLING"]),
    ("restraint", &["none", "light", "full"]),
    ("power_plan", &["balanced", "high_performance"]),
    // the Memory plugin's standby list purge, measured like any other setting: frame times with
    // it on (the baseline) against off, per game (src/memory.rs; tried only with the helper set up)
    ("standby_purge", &["on", "off"]),
];

/// Arms that exist on this machine and context (never wider than the safety envelope). Mild
/// only: the learner acts from day 1, so the "full" restraint arm is never tried.
pub fn arms_for(dim: &str, hybrid: bool, smt: bool, on_ac: bool) -> Vec<&'static str> {
    let all = ARMS.iter().find(|a| a.0 == dim).map(|a| a.1.to_vec()).unwrap_or_default();
    all.into_iter()
        .filter(|a| match (dim, *a) {
            ("cpu_set", "PCORE") | ("cpu_set", "PCORE_PLUS_ECORE") => hybrid,
            ("cpu_set", "NO_SMT_SIBLING") => smt,
            ("power_plan", "high_performance") => on_ac,
            ("restraint", "full") => false,
            _ => true,
        })
        .collect()
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in (0, 1).
    pub fn f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    pub fn normal(&mut self) -> f64 {
        let (u, v) = (self.f64(), self.f64());
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }
    /// Marsaglia-Tsang.
    pub fn gamma(&mut self, k: f64) -> f64 {
        if k < 1.0 {
            let u = self.f64();
            return self.gamma(k + 1.0) * u.powf(1.0 / k);
        }
        let d = k - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        loop {
            let x = self.normal();
            let v = (1.0 + c * x).powi(3);
            if v <= 0.0 {
                continue;
            }
            if self.f64().ln() < 0.5 * x * x + d - d * v + d * v.ln() {
                return d * v;
            }
        }
    }
    pub fn beta(&mut self, a: f64, b: f64) -> f64 {
        let x = self.gamma(a);
        let y = self.gamma(b);
        x / (x + y)
    }
}

/// Beta posterior of "this arm beats the baseline".
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ArmStats {
    pub a: f64,
    pub b: f64,
    pub trials: u32,
    pub cooldown_until: u64,
}
impl Default for ArmStats {
    fn default() -> Self {
        ArmStats { a: 1.0, b: 1.0, trials: 0, cooldown_until: 0 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub arms: BTreeMap<String, ArmStats>,
    pub kept: Option<String>,
    pub updated: u64,
    pub fingerprint: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Win,
    Loss,
    Regression,
    Discarded,
}

/// Judge trial sub-windows (p99 frame time, lower is better) against the baseline p99.
/// Regression = a SHARE of sub-windows over baseline by more than the margin (never all-of).
pub fn judge(cfg: &LearnerCfg, baseline_p99: f64, trial: &[f64]) -> Verdict {
    if trial.is_empty() || !(baseline_p99 > 0.0) {
        return Verdict::Discarded;
    }
    let over = trial.iter().filter(|x| **x > baseline_p99 * (1.0 + cfg.regression_margin)).count();
    if over as f64 / trial.len() as f64 >= cfg.regression_share {
        Verdict::Regression
    } else if median(trial).unwrap_or(f64::MAX) < baseline_p99 {
        Verdict::Win
    } else {
        Verdict::Loss
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Pre,
    Arm,
    Post,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Continue,
    ApplyArm,
    RevertArm,
    Done(Verdict),
}

/// One interleaved trial: `subs` baseline sub-windows, `subs` arm sub-windows, `subs` baseline.
#[derive(Clone, Debug)]
pub struct Trial {
    pub key: String,
    pub arm: String,
    pub phase: Phase,
    pub pre: Vec<f64>,
    pub arm_p99: Vec<f64>,
    pub post: Vec<f64>,
    pub subs: usize,
}

impl Trial {
    pub fn new(key: &str, arm: &str, subs: usize) -> Self {
        Trial { key: key.into(), arm: arm.into(), phase: Phase::Pre, pre: vec![], arm_p99: vec![], post: vec![], subs: subs.max(3) }
    }
    /// Feed the p99 of one finished sub-window.
    pub fn push(&mut self, cfg: &LearnerCfg, p99: f64) -> Step {
        match self.phase {
            Phase::Pre => {
                self.pre.push(p99);
                if self.pre.len() >= self.subs {
                    self.phase = Phase::Arm;
                    return Step::ApplyArm;
                }
                Step::Continue
            }
            Phase::Arm => {
                self.arm_p99.push(p99);
                let base = median(&self.pre).unwrap_or(0.0);
                if self.arm_p99.len() >= 3 && judge(cfg, base, &self.arm_p99) == Verdict::Regression {
                    return Step::Done(Verdict::Regression);
                }
                if self.arm_p99.len() >= self.subs {
                    if judge(cfg, base, &self.arm_p99) == Verdict::Regression {
                        return Step::Done(Verdict::Regression);
                    }
                    self.phase = Phase::Post;
                    return Step::RevertArm;
                }
                Step::Continue
            }
            Phase::Post => {
                self.post.push(p99);
                if self.post.len() >= self.subs {
                    let both: Vec<f64> = self.pre.iter().chain(self.post.iter()).copied().collect();
                    return Step::Done(judge(cfg, median(&both).unwrap_or(0.0), &self.arm_p99));
                }
                Step::Continue
            }
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct LearnerState {
    pub models: BTreeMap<String, Model>,
}

pub struct Learner {
    pub cfg: LearnerCfg,
    pub state: LearnerState,
    rng: Rng,
}

pub fn key(app: &str, context: &str, dim: &str) -> String {
    format!("{}|{context}|{dim}", app.to_ascii_lowercase())
}

impl Learner {
    pub fn new(cfg: LearnerCfg, state: LearnerState, seed: u64) -> Self {
        Learner { cfg, state, rng: Rng::new(seed) }
    }

    fn decay(cfg: &LearnerCfg, m: &mut Model, now: u64) {
        if m.updated > 0 && now > m.updated {
            let f = 0.5f64.powf((now - m.updated) as f64 / (cfg.half_life_days * 86400.0));
            for s in m.arms.values_mut() {
                s.a = 1.0 + (s.a - 1.0) * f;
                s.b = 1.0 + (s.b - 1.0) * f;
            }
        }
        m.updated = now;
    }

    /// Posterior probability that the arm beats the baseline (Monte Carlo, fixed seed).
    pub fn p_better(s: &ArmStats) -> f64 {
        let mut r = Rng::new(0x9E37_79B9_7F4A_7C15);
        let n = 4000;
        (0..n).filter(|_| r.beta(s.a, s.b) > 0.5).count() as f64 / n as f64
    }

    pub fn should_keep(&self, s: &ArmStats) -> bool {
        s.trials >= self.cfg.min_trials && Self::p_better(s) >= self.cfg.keep_probability
    }

    /// Thompson sampling. `arms[0]` is the baseline (fixed at 0.5). A prior (arm -> median
    /// reward delta from a signed pack) adds 2 pseudo-trials to arms already in `arms`; it
    /// reorders, never adds arms; local trials outweigh it after a few rounds.
    pub fn choose(&mut self, key: &str, arms: &[&str], now: u64, prior: Option<&BTreeMap<String, f64>>) -> String {
        let m = self.state.models.entry(key.to_string()).or_default();
        Self::decay(&self.cfg, m, now);
        let mut best = (arms.first().copied().unwrap_or("").to_string(), 0.5);
        for arm in arms.iter().skip(1) {
            let s = m.arms.get(*arm).cloned().unwrap_or_default();
            if s.cooldown_until > now {
                continue;
            }
            let (mut a, mut b) = (s.a, s.b);
            if let Some(d) = prior.and_then(|p| p.get(*arm)) {
                if *d > 0.0 {
                    a += 2.0;
                } else {
                    b += 2.0;
                }
            }
            let x = self.rng.beta(a, b);
            if x > best.1 {
                best = (arm.to_string(), x);
            }
        }
        best.0
    }

    pub fn record(&mut self, key: &str, arm: &str, v: Verdict, now: u64) {
        let cool = self.cfg.cooldown_hours * 3600;
        let m = self.state.models.entry(key.to_string()).or_default();
        Self::decay(&self.cfg, m, now);
        let s = m.arms.entry(arm.to_string()).or_default();
        match v {
            Verdict::Win => s.a += 1.0,
            Verdict::Loss => s.b += 1.0,
            Verdict::Regression => {
                s.b += 2.0;
                s.cooldown_until = now + cool;
            }
            Verdict::Discarded => return,
        }
        s.trials += 1;
        let s = s.clone();
        let keep = self.should_keep(&s);
        let m = self.state.models.get_mut(key).unwrap();
        if keep {
            m.kept = Some(arm.to_string());
        } else if m.kept.as_deref() == Some(arm) {
            m.kept = None;
        }
    }

    /// Tray/view button: strong negative on the arm in front, cool-down, drop it if kept.
    pub fn felt_worse(&mut self, key: &str, arm: &str, now: u64) {
        let cool = self.cfg.cooldown_hours * 3600;
        let m = self.state.models.entry(key.to_string()).or_default();
        let s = m.arms.entry(arm.to_string()).or_default();
        s.b += 3.0;
        s.cooldown_until = now + cool;
        if m.kept.as_deref() == Some(arm) {
            m.kept = None;
        }
    }

    /// New app version / driver / Windows build: drop the kept arm and shrink old evidence.
    pub fn reexplore(&mut self, key: &str, fingerprint: &str) -> bool {
        let m = self.state.models.entry(key.to_string()).or_default();
        if m.fingerprint == fingerprint {
            return false;
        }
        let first = m.fingerprint.is_empty();
        m.fingerprint = fingerprint.to_string();
        if first {
            return false;
        }
        m.kept = None;
        for s in m.arms.values_mut() {
            s.a = 1.0 + (s.a - 1.0) * 0.25;
            s.b = 1.0 + (s.b - 1.0) * 0.25;
            s.trials /= 4;
        }
        true
    }

    pub fn kept(&self, key: &str) -> Option<&str> {
        self.state.models.get(key).and_then(|m| m.kept.as_deref())
    }
}

/// Per-session guard: no trial in the first `warmup_secs`, at most `trials_per_session`.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub started: u64,
    pub trials: u32,
}

impl Session {
    pub fn may_trial(&self, cfg: &LearnerCfg, now: u64) -> bool {
        now >= self.started + cfg.warmup_secs && self.trials < cfg.trials_per_session
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> LearnerCfg {
        LearnerCfg::default()
    }

    #[test]
    fn judge_share_based() {
        let c = cfg();
        assert_eq!(judge(&c, 10.0, &[9.0, 9.5, 9.0]), Verdict::Win);
        assert_eq!(judge(&c, 10.0, &[10.2, 10.4, 10.1]), Verdict::Loss);
        // over the limit everywhere except one sub-window: still a regression
        assert_eq!(judge(&c, 10.0, &[12.0, 12.0, 9.0, 12.0, 12.0, 12.0]), Verdict::Regression);
        // 2 of 10 sub-windows over = 20% share: regression
        let mut v = vec![9.0; 8];
        v.extend([20.0, 20.0]);
        assert_eq!(judge(&c, 10.0, &v), Verdict::Regression);
        assert_eq!(judge(&c, 0.0, &[1.0]), Verdict::Discarded);
    }

    #[test]
    fn injected_regression_rolls_back_within_one_window() {
        let c = cfg();
        let mut t = Trial::new("g|ac|cpu_set", "PCORE", 6);
        for _ in 0..5 {
            assert_eq!(t.push(&c, 10.0), Step::Continue);
        }
        assert_eq!(t.push(&c, 10.0), Step::ApplyArm);
        let mut steps = 0;
        loop {
            steps += 1;
            if let Step::Done(v) = t.push(&c, 15.0) {
                assert_eq!(v, Verdict::Regression);
                break;
            }
            assert!(steps <= 6, "must roll back within one arm window");
        }
        assert!(steps <= 3);
    }

    #[test]
    fn interleaved_trial_win() {
        let c = cfg();
        let mut t = Trial::new("k", "PCORE", 3);
        let mut out = vec![];
        for p in [10.0, 10.0, 10.0, 9.0, 9.0, 9.0, 10.0, 10.0, 10.0] {
            out.push(t.push(&c, p));
        }
        assert_eq!(out[2], Step::ApplyArm);
        assert_eq!(out[5], Step::RevertArm);
        assert_eq!(out[8], Step::Done(Verdict::Win));
    }

    #[test]
    fn keep_after_five_wins_rollback_on_losses_and_decay() {
        let mut l = Learner::new(cfg(), LearnerState::default(), 7);
        let k = key("Game.exe", "ac|hybrid", "cpu_set");
        for i in 0..4 {
            l.record(&k, "PCORE", Verdict::Win, 1000 + i);
            assert_eq!(l.kept(&k), None, "needs at least 5 trials");
        }
        l.record(&k, "PCORE", Verdict::Win, 1010);
        assert_eq!(l.kept(&k), Some("PCORE"));
        l.felt_worse(&k, "PCORE", 1020);
        assert_eq!(l.kept(&k), None);
        let before = l.state.models[&k].arms["PCORE"].a;
        l.record(&k, "ALL_X", Verdict::Loss, 1020 + 30 * 86400);
        let after = l.state.models[&k].arms["PCORE"].a;
        assert!((after - 1.0 - (before - 1.0) / 2.0).abs() < 1e-4, "30-day half-life");
        assert!(l.reexplore(&k, "v2") == false, "first fingerprint only records");
        assert!(l.reexplore(&k, "v3"));
    }

    #[test]
    fn thompson_prefers_winner_and_local_evidence_beats_prior() {
        let mut l = Learner::new(cfg(), LearnerState::default(), 11);
        let k = "app|ac|cpu_set";
        for i in 0..8 {
            l.record(k, "PCORE", Verdict::Win, 10 + i);
            l.record(k, "NO_SMT_SIBLING", Verdict::Loss, 10 + i);
        }
        let arms = ["ALL", "PCORE", "NO_SMT_SIBLING"];
        let mut prior = BTreeMap::new();
        prior.insert("NO_SMT_SIBLING".to_string(), 0.3); // a wrong prior
        let picks: Vec<String> = (0..200).map(|_| l.choose(k, &arms, 100, Some(&prior))).collect();
        let pc = picks.iter().filter(|p| *p == "PCORE").count();
        let ns = picks.iter().filter(|p| *p == "NO_SMT_SIBLING").count();
        assert!(pc > 150 && ns < 20, "pc={pc} ns={ns}");
        l.record(k, "PCORE", Verdict::Regression, 200);
        assert!(l.choose(k, &arms, 300, None) != "PCORE", "cool-down after regression");
        let s = Session { started: 0, trials: 0 };
        assert!(!s.may_trial(&l.cfg, 60) && s.may_trial(&l.cfg, 120));
        assert_eq!(arms_for("cpu_set", false, true, true), vec!["ALL", "NO_SMT_SIBLING"]);
        assert_eq!(arms_for("power_plan", true, true, false), vec!["balanced"]);
        assert_eq!(arms_for("restraint", true, true, true), vec!["none", "light"], "mild: never the full restraint arm");
    }
}
