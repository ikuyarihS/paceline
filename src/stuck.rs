//! The app in front does not respond: seen and written down, never acted on.
//!
//! On 2026-12-28 a laptop stood still for half a minute. Windows shows a window that has not answered for 5 s through a
//! stand-in window of its own (class `Ghost`, of dwm.exe), so the samples named dwm.exe and nothing said that an app was
//! stuck. `live::front` asks Windows which window is behind the stand-in and whether Windows calls it stuck. Both answers
//! come from Windows' own books: no message is sent to the window, so a stuck one never holds up the engine.
//!
//! `Watch` turns those looks into records: from when to when, which app, how it ended, and what was full meanwhile. A
//! record is a line of `events-*.jsonl` with `stuck`, written when it begins and once more when it is over (the last line
//! of each counts). A stand-in in front with no app Windows can name is told without a name.
use crate::collectors::live::Front;
use serde::{Deserialize, Serialize};

/// Windows calls a window stuck once it has not answered for this long, so it began this much before it is seen.
const HUNG_SECS: u64 = 5;
/// One look can fall into the moment after a sleep, when nothing has answered yet: a stuck app is told from this long on.
const STEADY_MS: u64 = 1_500;
/// The owner looks at another window and comes back within this time: the same record goes on.
const KEEP_MS: u64 = 10_000;
/// Two looks further apart (the PC slept, or the engine got no turn) say nothing about the time between.
const GAP_MS: u64 = 15_000;
/// Records of this many days are read back at a start.
pub const DAYS: i64 = 2;

/// One time an app in front did not respond.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Stuck {
    #[serde(skip)]
    pub ts: u64,
    /// None while it lasts, and when Paceline ended before it was over.
    pub end: Option<u64>,
    /// "" = Windows did not say which app is behind its stand-in.
    pub exe: String,
    pub pid: u32,
    /// "answered", "closed" (the app ended), "left" (another app came to the front), "asleep" (the PC slept).
    pub how: String,
    /// What was full at any time of it: "cpu", "disk", "memory".
    pub full: Vec<String>,
}
impl Stuck {
    pub fn line(&self) -> serde_json::Value {
        serde_json::json!({"ts": self.ts, "event": "the app in front did not respond", "stuck": self})
    }
    pub fn of(line: &serde_json::Value) -> Option<Stuck> {
        let s: Stuck = serde_json::from_value(line.get("stuck")?.clone()).ok()?;
        Some(Stuck { ts: line["ts"].as_u64()?, ..s })
    }
    /// The records of the stored events, each once.
    pub fn read<S: AsRef<str>>(lines: impl IntoIterator<Item = S>) -> Vec<Stuck> {
        let mut out: Vec<Stuck> = Vec::new();
        for l in lines {
            let l = l.as_ref();
            let Some(s) = l.contains("\"stuck\":{").then(|| serde_json::from_str(l).ok()).flatten().as_ref().and_then(Stuck::of) else { continue };
            match out.iter_mut().rev().find(|x| x.same(&s)) {
                Some(x) => *x = s,
                None => out.push(s),
            }
        }
        out
    }
    pub fn same(&self, o: &Stuck) -> bool {
        (self.ts, self.pid) == (o.ts, o.pid)
    }
    /// (how long it lasted in seconds, and how it ended in words); None: it still lasts, or nobody saw its end.
    pub fn over(&self) -> Option<(u64, &'static str)> {
        let words = match self.how.as_str() {
            "answered" => "it answered again",
            "closed" => "it was closed",
            "asleep" => "then the PC slept or Paceline got no turn",
            "stopped" => "then Paceline ended",
            _ => "then another app was in front",
        };
        self.end.map(|e| (e.saturating_sub(self.ts), words))
    }
}

/// What one look sees.
pub struct Look<'a> {
    pub now: u64,
    /// ms the PC has been awake
    pub ms: u64,
    pub front: Front,
    pub exe: &'a str,
    pub created: u64,
    /// Does this process (pid, creation time) still run?
    pub alive: &'a dyn Fn(u32, u64) -> bool,
    /// what chokes the PC now
    pub full: &'a [crate::pressure::Kind],
}
struct Open {
    s: Stuck,
    created: u64,
    first: u64,
    last: u64,
    told: bool,
}
impl Open {
    /// Over at `ms` (awake time, so a clock that is set meanwhile changes no length).
    fn close(mut self, ms: u64, how: &str) -> Option<Stuck> {
        (self.s.end, self.s.how) = (Some(self.s.ts + HUNG_SECS + ms.saturating_sub(self.first) / 1000), how.into());
        self.told.then_some(self.s)
    }
}
#[derive(Default)]
pub struct Watch {
    open: Vec<Open>,
    at: Option<(u64, u64)>,
    /// the ones that are over, oldest first
    pub past: Vec<Stuck>,
}
impl Watch {
    /// With the records an engine before stored.
    pub fn new(past: Vec<Stuck>) -> Watch {
        Watch { past, ..Default::default() }
    }
    /// One look; what is to be stored now comes back.
    pub fn look(&mut self, l: &Look) -> Vec<Stuck> {
        let mut out = Vec::new();
        let gap = self.at.replace((l.now, l.ms)).is_some_and(|(now, ms)| {
            let (wall, awake) = (l.now.saturating_sub(now) * 1000, l.ms.saturating_sub(ms));
            awake > GAP_MS || wall.saturating_sub(awake) > GAP_MS
        });
        let here = |o: &Open| o.s.pid == l.front.pid && o.created == l.created;
        for o in std::mem::take(&mut self.open) {
            let over = if gap {
                Some((o.last, "asleep"))
            } else if o.s.pid != 0 && !(l.alive)(o.s.pid, o.created) {
                Some((l.ms, "closed"))
            } else if here(&o) && l.front.stuck {
                None
            } else if here(&o) {
                Some((l.ms, "answered"))
            } else {
                (l.ms.saturating_sub(o.last) > KEEP_MS).then_some((o.last, "left"))
            };
            match over {
                Some((ms, how)) => out.extend(o.close(ms, how)),
                None => self.open.push(o),
            }
        }
        self.past.extend(out.iter().cloned());
        self.past.retain(|s| s.ts + DAYS as u64 * 86_400 >= l.now);
        if !l.front.stuck {
            return out;
        }
        let i = self.open.iter().position(here).unwrap_or_else(|| {
            let s = Stuck { ts: l.now.saturating_sub(HUNG_SECS), exe: l.exe.into(), pid: l.front.pid, ..Default::default() };
            self.open.push(Open { s, created: l.created, first: l.ms, last: l.ms, told: false });
            self.open.len() - 1
        });
        let o = &mut self.open[i];
        o.last = l.ms;
        for k in l.full.iter().map(|k| k.word().to_ascii_lowercase()) {
            if !o.s.full.contains(&k) {
                o.s.full.push(k);
            }
        }
        if !o.told && l.ms.saturating_sub(o.first) >= STEADY_MS {
            o.told = true;
            out.push(o.s.clone());
        }
        out
    }
    /// The one in front now, if it is stuck.
    pub fn now(&self) -> Option<&Stuck> {
        self.open.iter().filter(|o| o.told).max_by_key(|o| o.last).map(|o| &o.s)
    }
    /// The engine stops.
    pub fn finish(&mut self) -> Vec<Stuck> {
        std::mem::take(&mut self.open).into_iter().filter_map(|o| { let last = o.last; o.close(last, "stopped") }).collect()
    }
    pub fn json(&self) -> serde_json::Value {
        let one = |s: &Stuck| {
            let mut v = serde_json::to_value(s).unwrap_or_default();
            v["ts"] = s.ts.into();
            v["words"] = s.over().map(|x| x.1).into();
            v
        };
        // the list is the newest ones only; how many there were today is counted over all of them
        let day = crate::util::local_day_string(self.at.map_or_else(crate::util::now_secs, |a| a.0));
        let of_today = |s: &&Stuck| std::iter::once(s.ts).chain(s.end).any(|t| crate::util::local_day_string(t) == day);
        serde_json::json!({"now": self.now().map(one), "today": self.past.iter().filter(of_today).count(), "past": self.past.iter().rev().take(20).map(one).collect::<Vec<_>>()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const T0: u64 = 1_800_000_000;
    /// A made-up PC: what Windows says of the front, second by second.
    struct Pc {
        w: Watch,
        now: u64,
        ms: u64,
        gone: Vec<u32>,
        rows: Vec<Stuck>,
        full: Vec<crate::pressure::Kind>,
    }
    impl Pc {
        fn new() -> Pc {
            Pc { w: Watch::default(), now: T0, ms: 50_000, gone: vec![], rows: vec![], full: vec![] }
        }
        /// `secs` of looks every `step` seconds at `pid` in front.
        fn run(&mut self, pid: u32, stuck: bool, secs: u64, step: u64) {
            for _ in 0..secs / step {
                (self.now, self.ms) = (self.now + step, self.ms + step * 1000);
                self.once(pid, stuck);
            }
        }
        fn once(&mut self, pid: u32, stuck: bool) {
            let gone = self.gone.clone();
            let exe = match pid { 0 => String::new(), p => format!("app{p}.exe") };
            let v = self.w.look(&Look { now: self.now, ms: self.ms, front: Front { pid, stuck }, exe: &exe, created: pid as u64 * 10, alive: &|p, c| !gone.contains(&p) && c == p as u64 * 10, full: &self.full });
            self.rows.extend(v);
        }
        /// (app, seconds, how) of what is over.
        fn told(&self) -> Vec<(String, u64, String)> {
            self.w.past.iter().map(|s| (s.exe.clone(), s.end.unwrap() - s.ts, s.how.clone())).collect()
        }
    }
    fn is(a: &str, secs: u64, how: &str) -> (String, u64, String) {
        (a.into(), secs, how.into())
    }

    /// The laptop's half minute: seen while it lasts, with what was full, and once in the store however many lines it took.
    #[test]
    fn a_stuck_app_is_told_while_it_lasts_and_is_one_record() {
        let mut pc = Pc::new();
        pc.run(1, false, 60, 2);
        assert!(pc.w.now().is_none() && pc.rows.is_empty());
        pc.full = vec![crate::pressure::Kind::Memory];
        pc.run(1, true, 2, 2);
        assert!(pc.w.now().is_none(), "one look alone is not told");
        pc.run(1, true, 22, 2);
        let s = pc.w.now().expect("told while it lasts").clone();
        assert_eq!((s.ts, s.end, s.exe.as_str(), s.full.as_slice()), (T0 + 62 - 5, None, "app1.exe", &["memory".to_string()][..]), "it began 5 s before Windows called it stuck");
        pc.run(1, false, 10, 2);
        assert_eq!((pc.w.now(), pc.told()), (None, vec![is("app1.exe", 29, "answered")]));
        // two lines, one record; a row without its end is what a crash leaves
        let lines: Vec<String> = pc.rows.iter().map(|s| s.line().to_string()).collect();
        assert_eq!((lines.len(), Stuck::read(&lines)), (2, pc.w.past.clone()));
        assert_eq!(Stuck::read(&lines[..1])[0].over(), None);
        assert!(Stuck::read(["{\"ts\":5,\"event\":\"x\"}", "no json \"stuck\":{"]).is_empty());
    }
    /// Two apps one after the other; one for a moment behind another window; one that is closed while it hangs.
    #[test]
    fn two_stuck_apps_a_glance_elsewhere_and_one_that_ends() {
        let mut pc = Pc::new();
        pc.run(1, true, 10, 1);
        pc.run(3, false, 4, 1);
        pc.run(1, true, 10, 1);
        assert!(pc.told().is_empty(), "a glance at another window does not cut it");
        pc.run(2, true, 20, 1);
        assert_eq!(pc.told(), [is("app1.exe", 28, "left")], "to the last look at it: 5 before + 23");
        pc.gone = vec![2];
        pc.run(3, false, 30, 1);
        assert_eq!(pc.told()[1], is("app2.exe", 25, "closed"));
        assert_eq!(pc.told().len(), 2);
        // a new process with the number of the closed one is another app: `created` tells them apart
        let ids: Vec<u32> = pc.rows.iter().map(|r| r.pid).collect();
        assert_eq!(ids, [1, 2, 1, 2]);
    }
    /// The PC sleeps while it is stuck: the sleep is no part of it, and what has not answered yet right after is not told.
    #[test]
    fn a_sleep_in_between_is_not_counted() {
        let mut pc = Pc::new();
        pc.run(1, true, 10, 2);
        // three hours asleep: the clock moves, the awake time does not
        pc.now += 10_800;
        pc.once(1, true);
        assert_eq!(pc.told(), [is("app1.exe", 13, "asleep")]);
        pc.run(1, false, 10, 2);
        assert_eq!(pc.told().len(), 1, "one look at an app that wakes up: not told");
        // an engine that got no turn for a minute knows nothing of it either
        pc.run(1, true, 10, 2);
        (pc.now, pc.ms) = (pc.now + 60, pc.ms + 60_000);
        pc.once(1, false);
        assert_eq!(pc.told()[1..], [is("app1.exe", 13, "asleep")]);
        // the clock is set back an hour: no length changes, nothing underflows
        pc.run(1, true, 10, 2);
        pc.now -= 3_600;
        pc.run(1, true, 10, 2);
        pc.run(1, false, 2, 2);
        assert_eq!(pc.told()[2..], [is("app1.exe", 25, "answered")]);
    }
    /// On and off by the second, as a window that answers now and then, and uneven steps.
    #[test]
    fn short_and_uneven_moments_are_not_told() {
        let mut pc = Pc::new();
        for i in 0..40 {
            pc.run(1, i % 2 == 0, 1, 1);
        }
        assert!(pc.rows.is_empty());
        for step in [1, 5, 2, 9, 1] {
            (pc.now, pc.ms) = (pc.now + step, pc.ms + step * 1000);
            pc.once(1, true);
        }
        pc.once(1, false);
        assert_eq!(pc.told(), [is("app1.exe", 5 + 17, "answered")]);
    }
    /// The list that is sent is short, the count of the day is not; the day before is no part of it.
    #[test]
    fn the_day_is_counted_whole() {
        let mut pc = Pc::new();
        pc.run(1, true, 10, 2);
        pc.run(1, false, 2, 2);
        pc.now += 86_400;
        for _ in 0..45 {
            pc.run(1, false, 4, 2);
            pc.run(1, true, 10, 2);
            pc.run(1, false, 2, 2);
        }
        let v = pc.w.json();
        assert_eq!((pc.w.past.len(), &v["today"], v["past"].as_array().unwrap().len()), (46, &45.into(), 20));
    }
    /// Windows does not say which app: told without a name, and the engine's stop closes it.
    #[test]
    fn an_app_windows_does_not_name_is_told_without_a_name() {
        let mut pc = Pc::new();
        pc.run(0, true, 6, 2);
        assert_eq!(pc.w.now().map(|s| s.exe.as_str()), Some(""));
        let v = pc.w.finish();
        assert_eq!((v.len(), v[0].over()), (1, Some((9, "then Paceline ended"))));
        assert!(pc.w.now().is_none());
    }
}
