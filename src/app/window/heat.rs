//! The colour of a CPU's or graphics card's temperature, by the limits set in the fan app (auto-fan-curve), so the same
//! temperature has the same colour in both apps. The rule and the choice of the limits are the fan app's (its `tone.rs`,
//! `temp_rule` and `Auto::active`). Its files are only read, on the data thread (`Watch`); the drawing asks `ink`.
use super::ui::C;
use paceline::plugins::fans;
use serde_json::Value;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

#[derive(Clone, Copy)]
pub enum Sensor {
    Cpu,
    Gpu,
}

/// Blue under `cool`, orange from `orange`, red from `red`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rule {
    cool: f64,
    orange: f64,
    red: f64,
}
/// A colour that was reached holds until the value is more than this under its border.
const BACK: f64 = 1.0;
/// After so many seconds without being drawn a reading starts anew.
const FORGET: f64 = 10.0;
/// Exactly on the border is still blue.
const ON: f64 = 0.05;
/// Blue up to 10 under the limit, white up to 5 under it, red from 3 over it and at the safety temperature at the latest.
fn limit(limit: f64, safety: f64) -> Rule {
    let red = (limit + 3.0).min(safety);
    let orange = (limit - 5.0).min(red);
    Rule { cool: (limit - 10.0).min(orange - 5.0) + ON, orange, red }
}
/// A sensor nobody gave a limit: the warm and hot temperatures.
fn bands(warm: f64, hot: f64) -> Rule {
    let orange = warm.min(hot);
    Rule { cool: orange - 5.0 + ON, orange, red: hot }
}
/// Calm blue < white < orange < red; `was`: the step it had.
impl Rule {
    fn step(&self, v: f64, was: u8) -> u8 {
        if v >= self.red || was == 3 && v >= self.red - BACK {
            3
        } else if v >= self.orange || was >= 2 && v >= self.orange - BACK {
            2
        } else if v >= self.cool || was >= 1 && v >= self.cool - BACK {
            1
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Limits {
    cpu: Rule,
    gpu: Rule,
}
/// The fan app's own profiles: (name, CPU limit, graphics limit).
const BUILT_IN: [(&str, f64, f64); 4] = [("Quiet", 85.0, 80.0), ("Balanced", 75.0, 78.0), ("Cool", 75.0, 70.0), ("Game", 75.0, 75.0)];
impl Limits {
    /// The fan app's standard ones: its profile Balanced and its safety temperatures.
    const STANDARD: Limits = Limits { cpu: Rule { cool: 65.0 + ON, orange: 70.0, red: 78.0 }, gpu: Rule { cool: 68.0 + ON, orange: 73.0, red: 81.0 } };

    /// From fan-curve.json. `running`: the profile the fan app says it runs now; `pinned`: the one chosen by hand.
    fn of(cfg: &Value, running: Option<&str>, pinned: Option<&str>) -> Limits {
        let num = |v: &Value, k: &str, lo: f64, hi: f64| v[k].as_f64().map(|x| x.clamp(lo, hi));
        // (name, its own body; None: a built-in one as it came)
        let mut all: Vec<(&str, Option<&Value>)> = BUILT_IN.iter().map(|b| (b.0, None)).collect();
        for (k, v) in cfg["profiles"].as_object().into_iter().flatten().filter(|(k, v)| !k.trim().is_empty() && v.is_object()) {
            match all.iter_mut().find(|p| p.0.eq_ignore_ascii_case(k.trim())) {
                Some(p) => p.1 = Some(v),
                None => all.push((k.trim(), Some(v))),
            }
        }
        let find = |n: Option<&str>| n.and_then(|n| all.iter().find(|p| !n.trim().is_empty() && p.0.eq_ignore_ascii_case(n.trim())));
        let active = find(running).or_else(|| find(pinned)).or_else(|| find(cfg["profile"].as_str())).or_else(|| find(Some("Balanced")));
        let (cpu, gpu) = match active {
            Some((_, Some(body))) => (num(body, "cpuTargetC", 40.0, 95.0).unwrap_or(75.0), body["gpuTargetC"].as_f64().filter(|t| (40.0..=95.0).contains(t))),
            Some((name, None)) => BUILT_IN.iter().find(|b| b.0 == *name).map_or((75.0, Some(78.0)), |b| (b.1, Some(b.2))),
            None => (75.0, Some(78.0)),
        };
        let ceil = num(cfg, "hardCeilingC", 60.0, 100.0).unwrap_or(85.0);
        let gpu_ceil = num(cfg, "gpuCeilingC", 60.0, 100.0).unwrap_or(87.0);
        let (warm, hot) = (cfg["tempWarmC"].as_f64().unwrap_or(60.0), cfg["tempHotC"].as_f64().unwrap_or(75.0));
        Limits { cpu: limit(cpu, ceil), gpu: gpu.map_or_else(|| bands(warm, hot.min(gpu_ceil)), |l| limit(l, gpu_ceil)) }
    }
}

#[cfg(not(test))]
static NOW: std::sync::Mutex<Limits> = std::sync::Mutex::new(Limits::STANDARD);
#[cfg(not(test))]
fn now() -> Limits {
    *NOW.lock().unwrap_or_else(|e| e.into_inner())
}
#[cfg(not(test))]
fn put(l: Limits) {
    *NOW.lock().unwrap_or_else(|e| e.into_inner()) = l;
}
// (each test has its own, so that they do not disturb each other)
#[cfg(test)]
thread_local!(static NOW: Cell<Limits> = const { Cell::new(Limits::STANDARD) });
#[cfg(test)]
fn now() -> Limits {
    NOW.with(Cell::get)
}
#[cfg(test)]
fn put(l: Limits) {
    NOW.with(|n| n.set(l));
}

thread_local!(static WAS: [Cell<Option<(u8, Instant)>>; 2] = const { [Cell::new(None), Cell::new(None)] });

/// The colour of a temperature, by the number as it is shown (whole degrees).
pub fn ink(s: Sensor, t: f64) -> C {
    let t = t.round_ties_even();
    if !(1.0..=115.0).contains(&t) {
        return C::T1;
    }
    let rule = match s {
        Sensor::Cpu => now().cpu,
        Sensor::Gpu => now().gpu,
    };
    WAS.with(|w| {
        let w = &w[s as usize];
        let was = w.get().filter(|x| x.1.elapsed().as_secs_f64() <= FORGET).map_or(0, |x| x.0);
        let step = rule.step(t, was);
        w.set(Some((step, Instant::now())));
        [C::Cool, C::T1, C::Warn, C::Bad][step as usize]
    })
}

/// A file of the fan app is small; a far larger one is not it.
const MOST: u64 = 1 << 20;
/// Ok(None): there is none. Err: it cannot be read now (locked, no right), so it is tried again.
fn read(p: &Path) -> Result<Option<Value>, ()> {
    use std::io::Read;
    let f = match std::fs::File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let mut t = String::new();
    match f.take(MOST).read_to_string(&mut t) {
        Ok(_) => Ok(Some(serde_json::from_str(paceline::util::strip_bom(&t)).unwrap_or(Value::Null))),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Ok(Some(Value::Null)),
        Err(_) => Err(()),
    }
}

type Stamp = Option<(SystemTime, u64)>;
/// Looks at the fan app's files, on the data thread; they are read when one changed.
#[derive(Default)]
pub struct Watch {
    finder: fans::Finder,
    seen: Option<(PathBuf, [Stamp; 3], bool)>,
}
impl Watch {
    pub fn look(&mut self) {
        self.look_at(Instant::now(), fans::find_dir);
    }
    fn look_at(&mut self, now: Instant, find: impl FnOnce(Option<&Path>) -> Option<PathBuf>) {
        let dir = self.finder.dir_at(now, find).map(Path::to_path_buf);
        self.take(dir);
    }
    fn take(&mut self, dir: Option<PathBuf>) {
        let Some(dir) = dir else {
            self.seen = None;
            return put(Limits::STANDARD);
        };
        let files = ["fan-curve.json", "fan-auto.json", "fan-control.json"].map(|n| dir.join(n));
        let stamps = [0, 1, 2].map(|i| std::fs::metadata(&files[i]).ok().and_then(|m| Some((m.modified().ok()?, m.len()))));
        // what the fan app runs counts while it says so: 90 s, as it does itself
        let fresh = stamps[1].is_some_and(|s| s.0.elapsed().map_or(true, |e| e.as_secs() <= 90));
        let key = (dir, stamps, fresh);
        if self.seen.as_ref() == Some(&key) {
            return;
        }
        let (cfg, auto, control) = (read(&files[0]), read(&files[1]), read(&files[2]));
        let (Ok(cfg), Ok(auto), Ok(control)) = (cfg, auto, control) else { return };
        match cfg {
            None => put(Limits::STANDARD),
            // damaged: what was read before stays
            Some(c) if !c.is_object() => {}
            Some(c) => put(Limits::of(&c, auto.as_ref().filter(|_| fresh).and_then(|a| a["profile"].as_str()), control.as_ref().and_then(|c| c["pin"].as_str()))),
        }
        self.seen = Some(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use Sensor::{Cpu, Gpu};
    /// what a reading seen for the first time has
    fn first(s: Sensor, t: f64) -> C {
        WAS.with(|w| w.iter().for_each(|w| w.set(None)));
        ink(s, t)
    }
    #[test]
    fn the_borders_and_the_hold_back_are_the_fan_apps() {
        assert_eq!(Limits::of(&json!({}), None, None), Limits::STANDARD, "no file says anything");
        assert_eq!([61.0, 65.0, 66.0, 69.0, 70.0, 77.0, 78.0].map(|t| first(Cpu, t)), [C::Cool, C::Cool, C::T1, C::T1, C::Warn, C::Warn, C::Bad]);
        WAS.with(|w| w[0].set(None));
        let t = [69.0, 70.0, 69.0, 68.0, 69.0, 78.0, 77.0, 76.0, 65.0, 64.0, 65.0, 66.0].map(|t| ink(Cpu, t));
        assert_eq!(t, [C::T1, C::Warn, C::Warn, C::T1, C::T1, C::Bad, C::Bad, C::Warn, C::T1, C::Cool, C::Cool, C::T1]);
    }
    #[test]
    fn each_reading_takes_its_own_limit_of_the_profile_that_runs() {
        let cfg = json!({"profile": "Balanced", "gpuCeilingC": 87, "profiles": {"balanced": {"cpuTargetC": 70, "gpuTargetC": 85}, "Mine": {"cpuTargetC": 90}}});
        put(Limits::of(&cfg, None, None));
        assert_eq!((first(Cpu, 62.0), first(Gpu, 66.0), first(Gpu, 80.0)), (C::T1, C::Cool, C::Warn));
        // running over pinned over the file's default; Mine has no graphics limit: the warm and hot temperatures
        put(Limits::of(&cfg, Some("Mine"), Some("Quiet")));
        assert_eq!((first(Cpu, 80.0), first(Gpu, 61.0)), (C::Cool, C::Warn));
        put(Limits::of(&cfg, Some("gone"), Some("Quiet")));
        assert_eq!((first(Cpu, 75.0), first(Gpu, 75.0)), (C::Cool, C::Warn), "85 and 80");
        // the safety temperature
        put(Limits::of(&json!({"hardCeilingC": 72}), None, None));
        assert_eq!(first(Cpu, 72.0), C::Bad);
        put(Limits::STANDARD);
    }
    #[test]
    fn no_fan_app_and_a_missing_or_damaged_file_do_no_harm() {
        let d = std::env::temp_dir().join(format!("paceline-heat-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("fan-curve.json");
        let mut w = Watch::default();
        put(limit_both(50.0));
        w.take(None);
        assert_eq!(now(), Limits::STANDARD);
        std::fs::write(&file, "{ damaged").unwrap();
        w.take(Some(d.clone()));
        assert_eq!(now(), Limits::STANDARD);
        std::fs::write(&file, "\u{feff}{\"profiles\":{\"Balanced\":{\"cpuTargetC\":90,\"gpuTargetC\":90}}}").unwrap();
        w.take(Some(d.clone()));
        let good = now();
        assert_eq!((good.cpu.orange, good.gpu.orange), (85.0, 85.0), "read again when it changed");
        std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
        w.take(Some(d.clone()));
        assert_eq!(now(), good, "damaged: as before");
        std::fs::remove_file(&file).unwrap();
        w.take(Some(d.clone()));
        assert_eq!(now(), Limits::STANDARD, "gone");
        std::fs::remove_dir_all(&d).unwrap();
    }
    /// Another copy of the fan app is started: the colours go by its limits, not by those of the copy that only lies there.
    #[test]
    fn the_limits_are_of_the_copy_that_runs() {
        let d = std::env::temp_dir().join(format!("paceline-heat-two-{}", std::process::id()));
        let of = |n: &str, l: u32| {
            let v = d.join(n);
            std::fs::create_dir_all(&v).unwrap();
            std::fs::write(v.join("fan-curve.json"), format!("{{\"profiles\":{{\"Balanced\":{{\"cpuTargetC\":{l},\"gpuTargetC\":{l}}}}}}}")).unwrap();
            v
        };
        let (old, new) = (of("old", 90), of("new", 70));
        let (t, mut w) = (Instant::now(), Watch::default());
        let at = |s: u64| t + std::time::Duration::from_secs(s);
        let exe = (new.join("FanCurveApp.exe").display().to_string(), 1);
        w.look_at(at(0), |k| fans::find_in(k, Vec::new, || None, || None, || vec![old.clone()]));
        assert_eq!(now().cpu.orange, 85.0);
        for s in (2..120).step_by(2) {
            w.look_at(at(s), |k| fans::find_in(k, || vec![exe.clone()], || None, || None, || vec![old.clone()]));
            assert_eq!(now().cpu.orange, if s < 30 { 85.0 } else { 65.0 }, "{s} s");
        }
        // the first one is started too, last: a window that was open and one that opens now go by its limits, as the plugin does
        let both = || vec![exe.clone(), (old.join("FanCurveApp.exe").display().to_string(), 2)];
        for mut w in [w, Watch::default()] {
            put(Limits::STANDARD);
            w.look_at(at(200), |k| fans::find_in(k, both, || None, || None, Vec::new));
            assert_eq!(now().cpu.orange, 85.0);
        }
        put(Limits::STANDARD);
        std::fs::remove_dir_all(&d).unwrap();
    }
    fn limit_both(l: f64) -> Limits {
        Limits { cpu: limit(l, 100.0), gpu: limit(l, 100.0) }
    }
}
