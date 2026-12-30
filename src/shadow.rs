//! Shadow-decision logger, undo journal, day-1 modes and the health report (no gate).
//! Every decision is journaled: `shadow` (would do), `live` (done, with the before value),
//! `denied` (safety), `failed` (OS refused), `undo` (reverted, `undo_of` = the entry id). On disk one line can stand for
//! many rows (`Many`), so whoever reads stored lines takes them through `read_rows`.
use crate::actuate::{ActError, Actuator, Ident};
use crate::config::Config;
use crate::safety::{self, Action, Target};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Shadow,
    Live,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: u64,
    pub ts: u64,
    pub kind: String,
    pub feature: String,
    pub pid: u32,
    pub exe: String,
    pub action: Action,
    pub reason: String,
    pub before: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_of: Option<u64>,
    /// Creation time of the process (100 ns; 0 = unknown, an undo then writes nothing).
    #[serde(default)]
    pub created: u64,
}

/// Durable journal writer: called for every entry as it is made, before a live change is applied.
pub type Sink = Box<dyn FnMut(&Entry) -> Result<(), String>>;

/// Kind of a stored line that stands for many rows (`Many`).
pub const MANY: &str = "many";
/// Many rows of the journal in one stored line: a whole app that is slowed in one look, what slowed apps started, or the
/// programs that ended since the last look. A program slowed for a moment cost four lines of 240 bytes, and 500 of them a
/// minute wrote 19 MB an hour; here it is about 120 bytes with its share of the line. The line is written before the first of its changes is made and
/// names each process as a row of its own does, so an undo after a crash finds the same as before. Its first fields are
/// those of an `Entry`: 0.4.13 and older read it as a report that changes nothing, and know its number as used.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Many {
    /// the highest number of the rows it stands for
    pub id: u64,
    pub ts: u64,
    pub kind: String,
    pub feature: String,
    pid: u32,
    exe: String,
    action: Action,
    pub reason: String,
    pub before: String,
    /// What was done to each of `new`; with `cores` it was moved to these too, a row with the next number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<Action>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cores: Vec<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cores_why: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new: Vec<New>,
    /// The programs that ended: by name, the numbers of their rows from .. to. The ends are numbered up to `id` in this order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gone: BTreeMap<String, Vec<(u64, u64)>>,
}
/// Number, pid, creation time, program; with its own undo values where they are not the line's `before` and none.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum New {
    Same(u64, u32, u64, String),
    Own(u64, u32, u64, String, String, String),
}
impl New {
    /// (number, pid, creation time, program)
    pub fn who(&self) -> (u64, u32, u64, &str) {
        match self {
            New::Same(i, p, c, e) | New::Own(i, p, c, e, ..) => (*i, *p, *c, e),
        }
    }
}
impl Many {
    fn of(ts: u64, feature: &str, reason: &str) -> Many {
        Many { id: 0, ts, kind: MANY.into(), feature: feature.into(), pid: 0, exe: String::new(), action: Action::Report, reason: reason.into(), before: String::new(), act: None, cores: vec![], cores_why: String::new(), new: vec![], gone: BTreeMap::new() }
    }
    /// The line, when it is one of these (the kind stands near its start).
    pub fn read(line: &str) -> Option<Many> {
        let b = line.as_bytes();
        b[..b.len().min(110)].windows(13).any(|w| w == b"\"kind\":\"many\"").then(|| serde_json::from_str(line).ok()).flatten()
    }
    /// The lowest number of the rows it stands for.
    pub fn first(&self) -> u64 {
        self.new.first().map(|n| n.who().0).or_else(|| self.ends().next().map(|e| e.0)).unwrap_or(self.id)
    }
    /// The changes it stands for, in their order.
    pub fn lives(&self) -> impl Iterator<Item = Entry> + '_ {
        self.new.iter().flat_map(move |n| {
            let (id, pid, created, exe) = n.who();
            let (before, cores_before) = match n {
                New::Same(..) => (self.before.as_str(), ""),
                New::Own(.., b, c) => (b.as_str(), c.as_str()),
            };
            let row = move |id, action, reason: &str, before: &str| Entry { id, ts: self.ts, kind: "live".into(), feature: self.feature.clone(), pid, exe: exe.into(), action, reason: reason.into(), before: before.into(), undo_of: None, created };
            let first = self.act.clone().map(|a| row(id, a, &self.reason, before));
            first.into_iter().chain((!self.cores.is_empty()).then(|| row(id + 1, Action::CpuSets(self.cores.clone()), &self.cores_why, cores_before)))
        })
    }
    /// The ends it stands for, in their order: (its number, the number of the change, program).
    pub fn ends(&self) -> impl Iterator<Item = (u64, u64, &str)> {
        let n: u64 = self.gone.values().flatten().map(|(a, b)| (b + 1).saturating_sub(*a)).sum();
        let first = (self.id + 1).saturating_sub(n);
        self.gone.iter().flat_map(|(exe, v)| v.iter().flat_map(move |(a, b)| (*a..=*b).map(move |of| (of, exe.as_str())))).enumerate().map(move |(i, (of, exe))| (first + i as u64, of, exe))
    }
}
/// How every row ends that closes a change because nothing of it is in place any more.
pub const NOTHING_LEFT: &str = "nothing left to undo";
/// Why a change of a program that ended is closed.
pub fn exited(exe: &str) -> String {
    format!("{exe} exited: {NOTHING_LEFT}")
}
/// Why a change is closed whose value somebody else has replaced since.
fn moot(exe: &str) -> String {
    format!("what Paceline changed on {exe} is no longer in place: {NOTHING_LEFT}")
}
/// The rows of the stored journal lines, oldest first: the one way every reader of whole rows takes them.
pub fn read_rows<S: AsRef<str>>(lines: impl IntoIterator<Item = S>) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    // where the changes are that a line of ends may name
    let mut at: HashMap<u64, usize> = HashMap::new();
    for l in lines {
        let l = l.as_ref();
        if let Some(m) = Many::read(l) {
            for e in m.lives() {
                at.insert(e.id, out.len());
                out.push(e);
            }
            for (id, of, exe) in m.ends() {
                // (the change itself can be on no file any more)
                let was = at.remove(&of).map(|i| out[i].clone());
                let was = was.unwrap_or(Entry { id: 0, ts: 0, kind: String::new(), feature: String::new(), pid: 0, exe: exe.into(), action: Action::Report, reason: String::new(), before: String::new(), undo_of: None, created: 0 });
                out.push(Entry { id, ts: m.ts, kind: "dropped".into(), feature: m.feature.clone(), reason: exited(exe), undo_of: Some(of), ..was });
            }
        } else if let Ok(e) = serde_json::from_str::<Entry>(l) {
            match e.undo_of {
                Some(of) => {
                    at.remove(&of);
                }
                None if e.kind == "live" => {
                    at.insert(e.id, out.len());
                }
                None => {}
            }
            out.push(e);
        }
    }
    out
}

/// Journal writer: ids, the pending rows for the view, and the durable sink.
pub struct Journal {
    pending: Vec<Entry>,
    next_id: u64,
    /// The engine's durable journal (fsync per row). None = in-memory only (tests, tools).
    pub sink: Option<Sink>,
    /// Writes a line of many rows into the same file. None = every row is a line of its own.
    pub many: Option<ManySink>,
    sink_err: Option<String>,
}
pub type ManySink = Box<dyn FnMut(&Many) -> Result<(), String>>;

impl Journal {
    #[allow(clippy::too_many_arguments)]
    fn entry(&mut self, ts: u64, kind: &str, feature: &str, pid: u32, exe: &str, action: Action, reason: String, before: String, undo_of: Option<u64>, created: u64) -> Entry {
        let e = Entry { id: self.next_id, ts, kind: kind.into(), feature: feature.into(), pid, exe: exe.into(), action, reason, before, undo_of, created };
        self.next_id += 1;
        if let Some(s) = self.sink.as_mut() {
            if let Err(x) = s(&e) {
                self.sink_err = Some(x);
            }
        }
        self.pending.push(e.clone());
        e
    }
}

pub struct Enforcer<A: Actuator> {
    pub act: A,
    pub j: Journal,
    open: Vec<Entry>,
    /// Ids of rows reopened from the journal (`reopen`) and not undone yet.
    reopened: HashSet<u64>,
    /// Rows an undo took along from above the rows it was asked for (`undo_rows`), for the
    /// loop to apply again.
    collateral: Vec<Entry>,
    /// Changes whose undo was refused (an anti-cheat ran, Windows said no): their rows are closed, the programs still have
    /// them. Tried again until it works or nothing is left to put back (`give_back_refused`), and when that was last.
    refused: Vec<Entry>,
    refused_at: u64,
    /// Changes left in place that Paceline may never put back: no creation time on record, a pause of a protected program.
    left: Vec<Entry>,
    settled_at: u64,
    /// By number of the change: how its undo is refused now.
    no: HashMap<u64, No>,
    wait_until: u64,
    /// Seconds on a clock nobody can set and that stands while the PC sleeps.
    pub clock: Box<dyn Fn() -> f64>,
}
#[derive(Default)]
struct No {
    /// Refusals for a reason that does not pass by itself.
    times: u32,
    /// The last reason.
    why: String,
    /// The first and the last refusal since an anti-cheat was the reason, by `Enforcer::clock`.
    held: Option<(f64, f64)>,
}
/// What is left of a refused change (`Enforcer::still_slowed`).
enum Left<T> {
    /// Nothing: the value is at least what it was before the change.
    Nothing,
    /// Another program lowered it since. It may come back to our value, so the change is kept, with nothing written.
    Others,
    /// Our value is in place; what to put back.
    Ours(T),
}
/// A refused undo is tried again this often, seconds.
const REFUSED_SECS: u64 = 15;
/// Refused this often for a reason that does not pass by itself: Paceline cannot do it, so the owner is told.
const REFUSED_TIMES: u32 = 3;
/// Refused this long without a break because of an anti-cheat, seconds: one can run from the start of the PC to its end, so the
/// owner is told what he can do meanwhile.
const HELD_SECS: f64 = 600.0;

/// Kind of a journal row that names a change Paceline could not undo because the row cannot be
/// verified (no `created`: written by the never-released round-1 binary). Never written to;
/// reported loudly (event + the view's "could not undo" list) with the manual fix, for as long as the program runs.
pub const UNRESTORABLE: &str = "unrestorable";
pub const REPLAY_WHY: &str = "replay after engine restart";

impl<A: Actuator> Enforcer<A> {
    pub fn new(act: A, next_id: u64) -> Self {
        Enforcer { act, j: Journal { pending: vec![], next_id: next_id.max(1), sink: None, many: None, sink_err: None }, open: vec![], reopened: HashSet::new(), collateral: vec![], refused: vec![], refused_at: 0, left: vec![], settled_at: 0, no: HashMap::new(), wait_until: 0, clock: Box::new(crate::util::awake_secs) }
    }
    pub fn set_sink(&mut self, s: Sink) {
        self.j.sink = Some(s);
    }
    /// Safety check, then log (shadow) or change (live). A live change goes through ONE actuator
    /// call: it opens the process once, verifies its identity on that handle,
    /// reads the "before" there, hands it to the journal (written and synced BEFORE the change),
    /// then writes through the same handle. A journal write that fails applies nothing; a pid
    /// that is no longer the target process is not touched.
    #[allow(clippy::too_many_arguments)]
    pub fn act(&mut self, mode: Mode, feature: &str, t: &Target, action: Action, reason: &str, readonly: &[String], now: u64) -> Entry {
        self.act_as(mode, feature, t, action, reason, readonly, now, None)
    }
    /// `act`, with the undo value given: a job process started by one we lowered runs low from its first
    /// moment, so the value read on it is ours, not its own (jobs::Low).
    #[allow(clippy::too_many_arguments)]
    pub fn act_as(&mut self, mode: Mode, feature: &str, t: &Target, action: Action, reason: &str, readonly: &[String], now: u64, undo_to: Option<&str>) -> Entry {
        if let Err(e) = safety::check(&action, t, readonly) {
            return self.j.entry(now, "denied", feature, t.pid, &t.exe, action, format!("{reason}; denied: {e}"), String::new(), None, t.created);
        }
        match mode {
            Mode::Shadow => self.j.entry(now, "shadow", feature, t.pid, &t.exe, action, format!("would do: {reason}"), String::new(), None, t.created),
            Mode::Live if self.waits_for_replay(t, &action) => {
                // base undid every reopened row at start, before any new change. While
                // a reopened row's undo is deferred, a new change on that process (or the power
                // plan) waits too, so the changes never stack on a row that is not undone yet.
                let why = format!("{reason}; not changed yet: an older change on this process from before the restart is waiting to be undone");
                self.j.entry(now, "denied", feature, t.pid, &t.exe, action, why, String::new(), None, t.created)
            }
            Mode::Live => {
                let j = &mut self.j;
                let mut row: Option<Entry> = None;
                let who = Ident { exe: &t.exe, created: t.created };
                let r = self.act.change(t.pid, who, &action, &mut |before: &str| {
                    j.sink_err = None;
                    let e = j.entry(now, "live", feature, t.pid, &t.exe, action.clone(), reason.to_string(), crate::actuate::before_of(undo_to, before), None, t.created);
                    let err = j.sink_err.take();
                    row = Some(e);
                    match err {
                        Some(x) => Err(x),
                        None => Ok(()),
                    }
                });
                match (r, row) {
                    (Ok(_), Some(e)) => {
                        self.open.push(e.clone());
                        e
                    }
                    (Ok(_), None) => self.j.entry(now, "failed", feature, t.pid, &t.exe, action, format!("{reason}; actuator wrote no journal row"), String::new(), None, t.created),
                    (Err(ActError::Journal(x)), Some(e)) => {
                        let why = format!("{reason}; journal write failed, change not applied: {x}");
                        self.j.entry(now, "failed", feature, t.pid, &t.exe, action, why, String::new(), Some(e.id), t.created)
                    }
                    (Err(x), Some(e)) => self.j.entry(now, "failed", feature, t.pid, &t.exe, action, format!("{reason}; {x}"), String::new(), Some(e.id), t.created),
                    (Err(x), None) => self.j.entry(now, "failed", feature, t.pid, &t.exe, action, format!("{reason}; {x}: not changed"), String::new(), None, t.created),
                }
            }
        }
    }
    /// The value an undo of `a` would put back, read the way `change` reads it, with nothing changed.
    fn peek(&mut self, t: &Target, a: &Action) -> Option<String> {
        let mut was = None;
        let _ = self.act.change(t.pid, Ident { exe: &t.exe, created: t.created }, a, &mut |b: &str| {
            was = Some(b.to_string());
            Err("only read".into())
        });
        was
    }
    /// `action` on many processes for one reason, and `cores` (ids, why) on each it was made on: one stored line, written
    /// before the first change. An undo value that is given counts, not the one read. What cannot be read, is refused or
    /// waits for the replay takes the way of a single row, which says why. Returns whose `action` is in place.
    #[allow(clippy::too_many_arguments)]
    pub fn act_many(&mut self, feature: &str, list: &[(Target, Option<String>)], action: &Action, reason: &str, cores: Option<(&[u32], &str)>, readonly: &[String], now: u64) -> HashSet<u32> {
        let mut done = HashSet::new();
        let mut v: Vec<(&Target, String, String)> = Vec::new();
        for (t, undo_to) in list {
            let sets = cores.map(|c| Action::CpuSets(c.0.to_vec()));
            let fine = self.j.many.is_some() && std::iter::once(action).chain(&sets).all(|a| safety::check(a, t, readonly).is_ok() && !self.waits_for_replay(t, a));
            let was = if fine { self.peek(t, action).and_then(|b| Some((b, sets.as_ref().map_or(Some(String::new()), |s| self.peek(t, s))?))) } else { None };
            if let Some((b, c)) = was {
                v.push((t, crate::actuate::before_of(undo_to.as_deref(), &b), c));
            } else if self.act_as(Mode::Live, feature, t, action.clone(), reason, readonly, now, undo_to.as_deref()).kind == "live" {
                done.insert(t.pid);
                if let (Some(s), Some(c)) = (sets, cores) {
                    self.act(Mode::Live, feature, t, s, c.1, readonly, now);
                }
            }
        }
        if v.is_empty() {
            return done;
        }
        let mut m = Many::of(now, feature, reason);
        // the undo value most of them share stands once
        let mut n: HashMap<&str, usize> = HashMap::new();
        v.iter().for_each(|x| *n.entry(&x.1).or_default() += 1);
        m.before = n.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0))).map_or(String::new(), |x| x.0.to_string());
        m.act = Some(action.clone());
        if let Some((ids, why)) = cores.filter(|c| !c.0.is_empty()) {
            (m.cores, m.cores_why) = (ids.to_vec(), why.into());
        }
        let step = 1 + !m.cores.is_empty() as u64;
        for (i, (t, b, c)) in v.iter().enumerate() {
            let id = self.j.next_id + i as u64 * step;
            m.new.push(if *b == m.before && c.is_empty() { New::Same(id, t.pid, t.created, t.exe.clone()) } else { New::Own(id, t.pid, t.created, t.exe.clone(), b.clone(), c.clone()) });
        }
        self.j.next_id += v.len() as u64 * step;
        m.id = self.j.next_id - 1;
        let written = self.j.many.as_mut().map_or(Err("no journal".into()), |s| s(&m));
        let rows: Vec<Entry> = m.lives().collect();
        self.j.pending.extend(rows.iter().cloned());
        for (r, (t, _, _)) in rows.chunks(step as usize).zip(&v) {
            // the first that is not made takes the ones after it along: never moved without being slowed
            let mut no: Option<String> = written.as_ref().err().map(|x| format!("journal write failed, change not applied: {x}"));
            for e in r {
                if no.is_none() {
                    match self.act.change(t.pid, Ident { exe: &t.exe, created: t.created }, &e.action, &mut |_: &str| Ok(())) {
                        Ok(_) => {
                            self.open.push(e.clone());
                            done.insert(t.pid);
                            continue;
                        }
                        Err(x) => no = Some(x.to_string()),
                    }
                }
                let why = format!("{}; {}", e.reason, no.as_deref().unwrap_or(""));
                self.j.entry(now, "failed", feature, t.pid, &t.exe, e.action.clone(), why, String::new(), Some(e.id), t.created);
            }
        }
        done
    }
    /// Ends a job shell (the memory rule): checked, then journaled as `ended`, then done. Never an open row: there
    /// is nothing to undo.
    pub fn end(&mut self, feature: &str, t: &Target, reason: &str, readonly: &[String], now: u64) -> Entry {
        if let Err(e) = safety::check(&Action::End, t, readonly) {
            return self.j.entry(now, "denied", feature, t.pid, &t.exe, Action::End, format!("{reason}; denied: {e}"), String::new(), None, t.created);
        }
        let j = &mut self.j;
        let mut row: Option<Entry> = None;
        let r = self.act.end(t.pid, Ident { exe: &t.exe, created: t.created }, &mut || {
            j.sink_err = None;
            row = Some(j.entry(now, "ended", feature, t.pid, &t.exe, Action::End, reason.to_string(), String::new(), None, t.created));
            j.sink_err.take().map_or(Ok(()), Err)
        });
        match (r, row) {
            (Ok(()), Some(e)) => e,
            (r, e) => {
                let x = r.err().map(|x| x.to_string()).unwrap_or_default();
                self.j.entry(now, "failed", feature, t.pid, &t.exe, Action::End, format!("{reason}; {x}: not ended"), String::new(), e.map(|e| e.id), t.created)
            }
        }
    }
    /// Something the owner should know, with nothing changed: a `reported` row.
    pub fn report(&mut self, feature: &str, t: &Target, what: &str, now: u64) -> Entry {
        self.j.entry(now, "reported", feature, t.pid, &t.exe, Action::Report, what.to_string(), String::new(), None, t.created)
    }
    /// The memory of paused jobs was freed (src/unload.rs): one `freed` row for all of them. It has no undo.
    pub fn freed(&mut self, what: &str, now: u64) -> Entry {
        self.j.entry(now, "freed", "hold", 0, "system", Action::Report, what.to_string(), String::new(), None, 0)
    }
    /// A reopened row (undo still deferred) changes the same target as `action` on `t`.
    fn waits_for_replay(&self, t: &Target, action: &Action) -> bool {
        let power = matches!(action, Action::PowerPlan(_));
        self.open.iter().any(|e| {
            self.reopened.contains(&e.id)
                && match (power, matches!(e.action, Action::PowerPlan(_))) {
                    (true, true) => true,
                    (false, false) => e.pid == t.pid && t.pid != 0 && e.created == t.created,
                    _ => false,
                }
        })
    }
    pub fn open(&self) -> &[Entry] {
        &self.open
    }
    /// Undo every open (live, not yet undone) entry that matches.
    /// Rows reopened from the journal whose replay is still deferred are left alone: only the
    /// replay (`undo_reopened`) and the stop (`undo_all`) undo them, as base undid them at start
    /// before any feature could (a feature undo before the replay is due would go
    /// through a guard that is not ready, and a young process's row would fail for good).
    /// Background calming switched off (`restraint.enabled` false, by hand or a config reload)
    /// while calmings are open: every one is undone at once, as power and learning do when they
    /// switch off. Nothing open: nothing written.
    pub fn calming_switched_off(&mut self, now: u64) -> Vec<Entry> {
        self.part_switched_off(now, &["restraint"], "background calming switched off")
    }
    /// The one rule for every part that is switched off (and its siblings):
    /// a part that does not act holds no live change, so its open rows (`features`) are undone
    /// at once with `why`. Nothing open: nothing written.
    pub fn part_switched_off(&mut self, now: u64, features: &[&str], why: &str) -> Vec<Entry> {
        if !self.open().iter().any(|e| features.contains(&e.feature.as_str())) {
            return Vec::new();
        }
        self.undo_where(now, why, |e| features.contains(&e.feature.as_str()))
    }
    pub fn undo_where(&mut self, now: u64, why: &str, f: impl Fn(&Entry) -> bool) -> Vec<Entry> {
        let reopened = std::mem::take(&mut self.reopened);
        let out = self.undo_rows(now, why, |e| !reopened.contains(&e.id) && f(e));
        self.reopened = reopened;
        out
    }
    /// Reopened rows `ids` become this engine's own open rows (no longer waiting for a replay):
    /// the game hold's suspends a crash left, which the staged release lets go (engine::startup_replay).
    pub fn adopt(&mut self, ids: &HashSet<u64>) {
        self.reopened.retain(|id| !ids.contains(id));
    }
    /// The replay's undo of reopened rows `ids`, newest first.
    pub fn undo_reopened(&mut self, now: u64, why: &str, ids: &HashSet<u64>) -> Vec<Entry> {
        self.undo_rows(now, why, |e| ids.contains(&e.id))
    }
    fn undo_rows(&mut self, now: u64, why: &str, f: impl Fn(&Entry) -> bool) -> Vec<Entry> {
        self.act.new_look();
        let all = std::mem::take(&mut self.open);
        let mut take: Vec<bool> = all.iter().map(&f).collect();
        let asked = take.clone();
        // changes on one setting of one process stack; each row's
        // `before` is the value the row under it left. Undoing a row from under a newer open row
        // on the same setting would write a stale value now and let the newer row put this row's
        // change back at its own undo. So an undo takes the newer open rows on an overlapping
        // setting with it (pop from the top, newest first); the loop applies those again
        // (`take_collateral`). Different settings (a suspend under a priority change) are left.
        for i in 0..all.len() {
            if take[i] {
                for j in i + 1..all.len() {
                    if !take[j] && stacks_on(&all[i], &all[j]) && (!self.reopened.contains(&all[j].id) || self.reopened.contains(&all[i].id)) {
                        take[j] = true;
                    }
                }
            }
        }
        for (k, e) in all.iter().enumerate() {
            if take[k] && !asked[k] {
                self.collateral.push(e.clone());
            }
        }        let (mut hit, mut keep) = (vec![], vec![]);
        for (e, t) in all.into_iter().zip(take) {
            if t {
                self.reopened.remove(&e.id);
                hit.push(e);
            } else {
                keep.push(e);
            }
        }
        self.open = keep;
        let mut out = Vec::new();
        for e in hit.into_iter().rev() {
            // before any open: the built-in protected/anti-cheat list (no OpenProcess for write on
            // those, ever), then a row with no creation time (cannot be verified: unrestorable).
            // The config's read-only names are NOT checked here: an undo restores
            // the process's own state from before our change, and a name marked read-only after
            // the change must not strand it (a suspended job would stay frozen).
            if !matches!(e.action, Action::PowerPlan(_)) {
                let locked = !safety::may_open_for_write(&e.exe, &[]);
                let early = if (locked || e.created == 0) && gone(&self.act, &e) {
                    Some(("dropped", exited(&e.exe)))
                } else if locked {
                    Some(("dropped", format!("{why}; {} is read-only: entry dropped, no write", e.exe)))
                } else if e.created == 0 {
                    Some((UNRESTORABLE, format!("{why}; Paceline did not record when {} started, so it cannot be sure process {} is still the same app and leaves it alone; {}", e.exe, e.pid, manual_fix(&e))))
                } else {
                    None
                };
                if let Some((kind, r)) = early {
                    let row = self.j.entry(now, kind, &e.feature, e.pid, &e.exe, e.action.clone(), r, e.before.clone(), Some(e.id), e.created);
                    if listed(&row) {
                        self.no.insert(e.id, No::never(row.reason.clone()));
                        self.left.push(e);
                    }
                    out.push(row);
                    continue;
                }
            }
            // a newer change on the same setting could not be undone yet: this one waits its turn below it
            let turn = !self.refused.iter().any(|r| r.id > e.id && stacks_on(&e, r));
            // identity (pid + exe + creation time) is verified by the undo call itself, on the
            // handle it writes through
            let who = Ident { exe: &e.exe, created: e.created };
            let (kind, reason) = match if turn { self.act.undo(e.pid, who, &e.action, &e.before) } else { Err(ActError::Os("a newer change on it was refused".into())) } {
                Ok(()) => ("undo", why.to_string()),
                // (a pause made by handle is over in any case; one that only could not be opened may still have the change)
                Err(ActError::NotSame(x)) if e.before == crate::actuate::PAUSED_BY_HANDLE || gone(&self.act, &e) => ("dropped", format!("{why}; {x}: entry dropped, no write")),
                Err(_) if gone(&self.act, &e) => ("dropped", exited(&e.exe)),
                // a refused or failed undo leaves the change applied; it is never
                // closed as a plain `undo`, but listed as could-not-undo with the manual fix
                Err(x) => {
                    if turn {
                        self.note_no(e.id, x.to_string());
                    }
                    (UNRESTORABLE, format!("{why}; undo failed: {x}; {}", manual_fix(&e)))
                }
            };
            out.push(self.j.entry(now, kind, &e.feature, e.pid, &e.exe, e.action.clone(), reason, e.before.clone(), Some(e.id), e.created));
            if kind == UNRESTORABLE && again(&e.action) {
                self.refused_at = now;
                self.refused.push(e);
            }
        }
        out
    }
    fn note_no(&mut self, id: u64, why: String) {
        let (passes, now) = (safety::passes(&why), (self.clock)());
        let n = self.no.entry(id).or_default();
        n.times += !passes as u32;
        n.held = n.held.or(passes.then_some((now, now))).map(|h| (h.0, now));
        n.why = why;
    }
    /// The changes only the owner can put back: the program still runs with it, and Paceline may not touch it or was refused
    /// REFUSED_TIMES, or because of an anti-cheat for HELD_SECS. One that waits for its next try, or for another program that
    /// lowered it further, is none of them.
    pub fn needs_owner(&self) -> Vec<Entry> {
        let no = |e: &Entry| self.no.get(&e.id).filter(|n| n.times >= REFUSED_TIMES || n.held.is_some_and(|h| h.1 - h.0 >= HELD_SECS));
        let mut v: Vec<Entry> = self.refused.iter().chain(&self.left).filter_map(|e| Some(Entry { reason: no(e)?.why.clone(), ..e.clone() })).filter(|e| !gone(&self.act, e)).collect();
        v.sort_by_key(|e| e.id);
        v
    }
    /// Closes a change with nothing left to put back: a stored `dropped` row, so no later engine takes it up again.
    fn settle(&mut self, now: u64, e: &Entry, why: String) -> Entry {
        self.no.remove(&e.id);
        self.j.entry(now, "dropped", &e.feature, e.pid, &e.exe, e.action.clone(), why, e.before.clone(), Some(e.id), e.created)
    }
    /// Settles what could not be undone of programs that have ended since. Nothing is opened for write.
    pub fn settle_ended(&mut self, now: u64) -> Vec<Entry> {
        self.act.new_look();
        let mut over = Vec::new();
        for list in [&mut self.refused, &mut self.left] {
            let (g, keep): (Vec<Entry>, Vec<Entry>) = std::mem::take(list).into_iter().partition(|e| gone(&self.act, e));
            *list = keep;
            over.extend(g);
        }
        over.iter().map(|e| self.settle(now, e, exited(&e.exe))).collect()
    }
    /// Changes still in place because their undo was refused.
    pub fn refused(&self) -> &[Entry] {
        &self.refused
    }
    /// The engine started while an anti-cheat runs: nothing an engine before it left is opened until game detection has
    /// samples (`engine::startup_replay`), as the open rows wait.
    pub fn wait_until(&mut self, t: u64) {
        self.wait_until = t;
    }
    pub fn waits(&self, now: u64) -> bool {
        // (a clock set back by hours does not make it wait hours)
        now < self.wait_until && self.wait_until - now <= safety::AC_GRACE_SECS + crate::engine::REPLAY_WAIT_SECS
    }
    /// Tries the refused undos again, newest first, every REFUSED_SECS or at once (`force`). One that works is an `undo`
    /// row, one with nothing left to put back a `dropped` row; one that is refused again writes nothing. `prio`: (priority
    /// class, I/O priority, memory priority) now.
    pub fn give_back_refused(&mut self, now: u64, force: bool, prio: &dyn Fn(u32) -> Option<(u32, u32, u32)>) -> Vec<Entry> {
        self.act.new_look();
        let mut out = Vec::new();
        // (also while an anti-cheat holds up everything else: this only asks whether the program still runs)
        if force || now.abs_diff(self.settled_at) >= REFUSED_SECS {
            self.settled_at = now;
            out = self.settle_ended(now);
        }
        if self.refused.is_empty() && self.left.is_empty() || self.waits(now) || !force && now.abs_diff(self.refused_at) < REFUSED_SECS {
            return out;
        }
        self.refused_at = now;
        // what may never be put back is only looked at: the owner may have done it, or the program itself
        for e in std::mem::take(&mut self.left) {
            if let Left::Nothing = self.still_slowed(&e, prio(e.pid)) {
                out.push(self.settle(now, &e, moot(&e.exe)));
            } else {
                self.left.push(e);
            }
        }
        let mut all = std::mem::take(&mut self.refused);
        all.sort_by_key(|e| std::cmp::Reverse(e.id));
        for e in all {
            // a newer change on the same setting goes first, open or refused too: its undo puts back the slowed value it found
            if self.open.iter().filter(|o| o.id > e.id).chain(&self.refused).any(|o| stacks_on(&e, o)) {
                self.refused.push(e);
                continue;
            }
            let before = match self.still_slowed(&e, prio(e.pid)) {
                Left::Ours(b) => b,
                Left::Others => {
                    self.no.remove(&e.id);
                    self.refused.push(e);
                    continue;
                }
                Left::Nothing => {
                    out.push(self.settle(now, &e, moot(&e.exe)));
                    continue;
                }
            };
            match self.act.undo(e.pid, Ident { exe: &e.exe, created: e.created }, &e.action, &before) {
                Ok(()) => {
                    self.no.remove(&e.id);
                    out.push(self.j.entry(now, "undo", &e.feature, e.pid, &e.exe, e.action.clone(), "put back now: it was refused before".into(), before, Some(e.id), e.created));
                }
                Err(_) if gone(&self.act, &e) => out.push(self.settle(now, &e, exited(&e.exe))),
                Err(x) => {
                    self.note_no(e.id, x.to_string());
                    self.refused.push(e);
                }
            }
        }
        out
    }
    /// What to put back of a refused undo, by everything the change set (`actuate::writes`). Only a value that is ours is ever
    /// replaced, and never by more than it was before the change: one that somebody else raised since stays, and while one is
    /// lower than before but not ours, nothing at all is written. What cannot be read is left to the undo, which says why.
    fn still_slowed(&mut self, e: &Entry, now: Option<(u32, u32, u32)>) -> Left<String> {
        use crate::actuate::{rank, Own, Write, ECO_ON};
        let whole = || Left::Ours(e.before.clone());
        let low = crate::actuate::lowers(&e.action);
        // of the values before the change only those are asked for that this action sets
        let was = match &e.action {
            Action::Priority(_) => u32::from_str_radix(e.before.trim_start_matches("0x"), 16).ok().map(|class| Own { class, io: 2, memory: 5, eco: 0 }),
            Action::IoPriority(_) => e.before.parse().ok().map(|io| Own { class: 0x20, io, memory: 5, eco: 0 }),
            Action::Restrain(_) => Own::decode(&e.before),
            _ => None,
        };
        let list = crate::actuate::writes(&e.action, self.act.hybrid());
        let eco = if list.contains(&Write::Eco) { self.act.eco(e.pid) } else { Some(0) };
        let read = now.zip(eco).map(|((class, io, memory), eco)| Own { class, io, memory, eco }).zip(was);
        // (the undo writes all of it: what is not ours keeps the value it has)
        let (mut put, mut ours) = (read.map(|r| r.0), false);
        for w in &list {
            let left = match (w, read) {
                (Write::Class(c), Some((now, was))) => {
                    // (one that ran at Idle by itself is not raised by the milder levels)
                    let set = if low { rank(*c).min(rank(was.class)) } else { rank(*c) };
                    let l = part(rank(now.class), set, rank(was.class));
                    if let (Left::Ours(()), Some(p)) = (&l, &mut put) {
                        p.class = was.class;
                    }
                    l
                }
                (Write::Io(v), Some((now, was))) => {
                    let l = part(now.io, if low { was.io.min(*v) } else { *v }, was.io);
                    if let (Left::Ours(()), Some(p)) = (&l, &mut put) {
                        p.io = was.io;
                    }
                    l
                }
                (Write::Memory(m), Some((now, was))) => {
                    let under_ours = list.iter().any(|w| matches!(w, Write::Class(c) if rank(now.class) == rank(*c).min(rank(was.class))));
                    let l = if was.memory < 5 && now.memory == 5 && under_ours {
                        // normal, below a priority that is ours: the undo of a newer change of ours left it so, as that one
                        // had not noted the program's own (`restraint_memory`)
                        Left::Ours(())
                    } else if (was.class, was.io, was.memory, now.memory) == (0x40, 0, 5, crate::jobs::LOW_MEMORY) && *m > now.memory {
                        // these three together are noted without the memory priority: it had them before, nobody lowered it
                        Left::Nothing
                    } else {
                        part(now.memory, was.memory.min(*m), was.memory)
                    };
                    if let (Left::Ours(()), Some(p)) = (&l, &mut put) {
                        p.memory = was.memory;
                    }
                    l
                }
                // on or not: nothing is lower than on
                (Write::Eco, Some((now, was))) if now.eco == ECO_ON && was.eco != ECO_ON => {
                    if let Some(p) = &mut put {
                        p.eco = was.eco;
                    }
                    Left::Ours(())
                }
                (Write::Eco, Some(_)) => Left::Nothing,
                (Write::Class(_) | Write::Io(_) | Write::Memory(_) | Write::Eco, None) => return whole(),
                (Write::Cores(ids), _) => {
                    let t = Target { pid: e.pid, exe: e.exe.clone(), created: e.created, ..Default::default() };
                    let set = |s: &str| crate::actuate::decode_cpusets(s).ok().map(|v| v.into_iter().collect::<HashSet<u32>>());
                    let (Some(now), Some(was)) = (self.peek(&t, &e.action).and_then(|s| set(&s)), set(&e.before)) else { return whole() };
                    let set: HashSet<u32> = ids.iter().copied().collect();
                    // (none chosen = every core)
                    let covers = |a: &HashSet<u32>| a.is_empty() || !was.is_empty() && a.is_superset(&was);
                    if now == set && set != was { Left::Ours(()) } else if covers(&now) || covers(&set) { Left::Nothing } else { Left::Others }
                }
                (Write::Pause, _) => if self.act.paused(e.pid) == Some(false) { Left::Nothing } else { Left::Ours(()) },
                // (somebody chose another plan since: it stays)
                (Write::Plan(p), _) => {
                    let now = self.peek(&Target::default(), &e.action);
                    if now.is_none_or(|g| crate::actuate::plan_guid(p) == Some(g.as_str())) { Left::Ours(()) } else { Left::Nothing }
                }
            };
            match left {
                Left::Others => return Left::Others,
                Left::Ours(()) => ours = true,
                Left::Nothing => {}
            }
        }
        match put.filter(|_| low) {
            _ if !ours => Left::Nothing,
            Some(p) => Left::Ours(p.encode()),
            None => whole(),
        }
    }
    /// open rows of processes that exited (pid gone, or now another process: its
    /// creation time differs) are closed as `dropped` with no write, so their journal files can
    /// rotate instead of staying pinned for the engine's whole uptime. Rows waiting for the startup
    /// replay are left to it. `created_now(pid)` = the creation time of the process with that pid
    /// now, 0 when none.
    /// `created_now(pid)`: Some(0) = the process is gone, Some(t) = running since t, None = unknown.
    /// Only a confirmed exit or a different creation time (a reused pid) closes a row; unknown keeps it
    /// open (a failed process query must never close a row whose change is still applied).
    pub fn close_exited(&mut self, now: u64, created_now: impl Fn(u32) -> Option<u64>) -> Vec<Entry> {
        let (gone, keep): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|e| e.pid != 0 && !self.reopened.contains(&e.id) && e.created != 0 && created_now(e.pid).is_some_and(|c| c != e.created));
        self.open = keep;
        // the many short programs a slowed app starts: their ends are one line together
        let (many, one): (Vec<Entry>, Vec<Entry>) = gone.into_iter().partition(|e| self.j.many.is_some() && e.feature == crate::pressure::CALM);
        let mut out: Vec<Entry> = one.into_iter()
            .map(|e| self.j.entry(now, "dropped", &e.feature, e.pid, &e.exe, e.action.clone(), exited(&e.exe), e.before.clone(), Some(e.id), e.created))
            .collect();
        out.extend(self.ended_together(many, now));
        out
    }
    fn ended_together(&mut self, rows: Vec<Entry>, now: u64) -> Vec<Entry> {
        if rows.is_empty() {
            return rows;
        }
        let mut m = Many::of(now, crate::pressure::CALM, "programs that ended: nothing left to undo");
        let mut of: HashMap<u64, Entry> = HashMap::new();
        let mut ids: Vec<(String, u64)> = rows.iter().map(|e| (e.exe.clone(), e.id)).collect();
        ids.sort();
        for (exe, id) in ids {
            let v = m.gone.entry(exe).or_default();
            match v.last_mut().filter(|l| l.1 + 1 == id) {
                Some(l) => l.1 = id,
                None => v.push((id, id)),
            }
        }
        self.j.next_id += rows.len() as u64;
        m.id = self.j.next_id - 1;
        rows.into_iter().for_each(|e| drop(of.insert(e.id, e)));
        // a line that cannot be written leaves the rows open on disk: the next start closes them, the programs are gone
        if let Some(s) = self.j.many.as_mut() {
            let _ = s(&m);
        }
        let out: Vec<Entry> = m.ends().filter_map(|(id, o, exe)| of.remove(&o).map(|e| Entry { id, ts: now, kind: "dropped".into(), reason: exited(exe), undo_of: Some(o), ..e })).collect();
        self.j.pending.extend(out.iter().cloned());
        out
    }
    /// "Felt worse": revert the last change on this pid.
    pub fn undo_last_pid(&mut self, pid: u32, now: u64, why: &str) -> Option<Entry> {
        let id = self.open.iter().rev().find(|e| e.pid == pid && !self.reopened.contains(&e.id))?.id;
        self.undo_where(now, why, |e| e.id == id).pop()
    }
    /// Every open row, reopened ones included (stop, restart, replay).
    pub fn undo_all(&mut self, now: u64, why: &str) -> Vec<Entry> {
        self.undo_rows(now, why, |_| true)
    }
    /// Rows undone only because they sat on top of a row an undo was asked for (drained).
    pub fn take_collateral(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.collateral)
    }
    /// Ids of reopened rows not undone yet.
    pub fn reopened(&self) -> &HashSet<u64> {
        &self.reopened
    }
    /// Crash recovery: live entries in the journal with no undo entry are reverted now.
    pub fn replay(&mut self, journal: &[Entry], now: u64) -> Vec<Entry> {
        self.reopen(journal);
        self.undo_all(now, REPLAY_WHY)
    }
    /// The open part of crash recovery: live entries in the journal with no undo entry become
    /// open again (ids returned), to be undone by `undo_where` once the caller's guard is ready
    /// (the engine defers it while a kernel anti-cheat runs, until game detection has samples).
    pub fn reopen(&mut self, journal: &[Entry]) -> HashSet<u64> {
        let undone: HashSet<u64> = journal.iter().filter_map(|e| e.undo_of).collect();
        let mut ids = HashSet::new();
        for e in journal.iter().filter(|e| e.kind == "live" && !undone.contains(&e.id)) {
            ids.insert(e.id);
            self.open.push(e.clone());
        }
        self.reopened.extend(ids.iter().copied());
        // closed, but still in place: the engine before this one was refused the undo
        for (e, why) in left_in_place(journal) {
            if matches!(e.action, Action::PowerPlan(_)) || e.created != 0 && again(&e.action) && safety::may_open_for_write(&e.exe, &[]) {
                self.refused.push(e);
            } else {
                self.no.insert(e.id, No::never(why));
                self.left.push(e);
            }
        }
        ids
    }
    pub fn drain(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.j.pending)
    }
}

impl No {
    /// Paceline may never put it back: the owner is told at once.
    fn never(why: String) -> No {
        No { times: REFUSED_TIMES, why, held: None }
    }
}
/// Where one setting stands: `now`, what the change set (`ours`), and what it was before (`was`). Higher is more.
fn part(now: u32, ours: u32, was: u32) -> Left<()> {
    if ours != was && now == ours {
        Left::Ours(())
    } else if ours < was && now < was {
        Left::Others
    } else {
        Left::Nothing
    }
}
/// A change that has an undo: it is tried again when it was refused.
fn again(a: &Action) -> bool {
    !settings(a).is_empty()
}
/// It is certain that the program of this change has ended, or that its pid is another process now.
pub fn gone<A: Actuator>(act: &A, e: &Entry) -> bool {
    e.pid != 0 && act.still(e.pid, Ident { exe: &e.exe, created: e.created }, e.ts) == Some(false)
}
/// Numbers of the changes whose undo was refused and did not work later either.
pub fn never_undone(rows: &[Entry]) -> HashSet<u64> {
    let mut v = HashSet::new();
    for (of, e) in rows.iter().filter_map(|e| Some((e.undo_of?, e))) {
        if e.kind == UNRESTORABLE { v.insert(of); } else { v.remove(&of); }
    }
    v
}

/// The settings an action writes and its undo restores.
fn settings(a: &Action) -> &'static [&'static str] {
    match a {
        Action::Priority(_) => &["class"],
        Action::IoPriority(_) => &["io"],
        Action::Restrain(_) => &["class", "io"],
        Action::CpuSets(_) => &["cpusets"],
        Action::Suspend => &["suspend"],
        Action::PowerPlan(_) => &["plan"],
        Action::End | Action::Report => &[],
    }
}

/// `b`, newer than `a`, changed a setting `a` changed on the same thing: the same process
/// (pid + creation time) or the power plan.
pub fn stacks_on(a: &Entry, b: &Entry) -> bool {
    let same = match (&a.action, &b.action) {
        (Action::PowerPlan(_), Action::PowerPlan(_)) => true,
        (Action::PowerPlan(_), _) | (_, Action::PowerPlan(_)) => false,
        _ => a.pid == b.pid && a.pid != 0 && a.created == b.created,
    };
    same && settings(&a.action).iter().any(|s| settings(&b.action).contains(s))
}

/// What the owner can do by hand for a change Paceline could not undo.
/// A journal `before` priority class (as GetPriorityClass returns it, "0x20"; a restraint's "0x20,2") in Task Manager's words.
pub fn priority_words(before: &str) -> Option<&'static str> {
    let v = u32::from_str_radix(before.split(',').next()?.trim().trim_start_matches("0x"), 16).ok()?;
    Some(match v {
        0x40 => "Low",
        0x4000 => "Below normal",
        0x20 => "Normal",
        0x8000 => "Above normal",
        0x80 => "High",
        0x100 => "Realtime",
        _ => return None,
    })
}

pub fn manual_fix(e: &Entry) -> String {
    // (Task Manager may be kept from it as Paceline is; a new start always resets it)
    if safety::passes(&e.reason) && e.pid != 0 {
        let resets = match &e.action {
            Action::Suspend => "it runs again",
            Action::IoPriority(_) => "its disk priority resets",
            Action::CpuSets(_) => "its core choice resets",
            _ => "its priority resets",
        };
        return format!("restart {} ({resets}); an anti-cheat blocks Paceline for now, and it keeps trying", e.exe);
    }
    match &e.action {
        Action::Suspend => format!("resume {} by hand (Resource Monitor: right-click it, Resume process) or end it", e.exe),
        Action::Priority(_) | Action::Restrain(_) => match priority_words(&e.before) {
            Some(w) => format!("restart {} (its priority resets), or set it back to {w} in Task Manager", e.exe),
            None => format!("restart {} (its priority resets), or set its priority back in Task Manager", e.exe),
        },
        Action::IoPriority(_) => format!("restart {} (its disk priority resets)", e.exe),
        Action::CpuSets(_) => format!("restart {} (its core choice resets)", e.exe),
        Action::PowerPlan(_) => "pick the power plan again in Windows Settings".into(),
        Action::End | Action::Report => "nothing to put back".into(),
    }
}

/// A pause left in place on a name that is protected now (stranded_suspends), not one that is over.
fn stranded(e: &Entry) -> bool {
    e.kind == "dropped" && e.action == Action::Suspend && !safety::may_open_for_write(&e.exe, &[]) && !e.reason.ends_with(NOTHING_LEFT)
}
/// The row says that its change could not be undone.
fn listed(e: &Entry) -> bool {
    e.kind == UNRESTORABLE || stranded(e)
}
/// Rows of the changes Paceline could not undo: every `unrestorable` row and every pause left in place on a newly read-only
/// name that no later row of the same change settles.
pub fn could_not_undo(rows: &[Entry]) -> Vec<&Entry> {
    let of = |e: &Entry| e.undo_of.or(listed(e).then_some(e.id));
    let last: HashMap<u64, usize> = rows.iter().enumerate().filter_map(|(i, e)| Some((of(e)?, i))).collect();
    rows.iter().enumerate().filter(|(i, e)| listed(e) && of(e).is_some_and(|o| last[&o] == *i)).map(|x| x.1).collect()
}
/// The changes `could_not_undo` names, as they were made, each with why it was not undone. (The row of the change itself can
/// be on no file any more: then the row that names it says as much.)
pub fn left_in_place(rows: &[Entry]) -> Vec<(Entry, String)> {
    let stuck = could_not_undo(rows);
    if stuck.is_empty() {
        return vec![];
    }
    let made: HashMap<u64, &Entry> = rows.iter().filter(|e| e.kind == "live").map(|e| (e.id, e)).collect();
    stuck.into_iter().map(|e| {
        let id = e.undo_of.unwrap_or(e.id);
        (made.get(&id).map_or_else(|| Entry { id, kind: "live".into(), undo_of: None, ..e.clone() }, |m| (*m).clone()), e.reason.clone())
    }).collect()
}
/// `paceline status`: the changes that need the owner, as the page lists them, and those that only wait, a line each. `left`:
/// what the journal says is still in place, of programs that run; `page`: the status of the engine, None when none runs. Only
/// the engine knows how often and how long an undo was refused.
pub fn stuck_lines(left: &[Entry], page: Option<&serde_json::Value>) -> (Vec<String>, Vec<String>) {
    let rows: &[serde_json::Value] = page.and_then(|p| p["could_not_undo"].as_array()).map_or(&[], |v| v);
    let what = |a: &serde_json::Value| serde_json::from_value::<Action>(a.clone()).map_or_else(|_| a.to_string(), |a| format!("{a:?}"));
    let need = rows.iter().map(|r| format!("{} (pid {}): {} - {}", r["exe"].as_str().unwrap_or("-"), r["pid"], what(&r["action"]), r["fix"].as_str().unwrap_or("-"))).collect();
    let wait = left.iter().filter(|e| !rows.iter().any(|r| r["of"] == e.id)).map(|e| format!("{} (pid {}): {:?}", e.exe, e.pid, e.action)).collect();
    (need, wait)
}
/// Suspends left in place by an undo: `dropped` Suspend rows on a name of the built-in
/// protected/anti-cheat list. Only a journal written by an older binary (whose list lacked that
/// name) can hold one. Resuming needs a write-access open, which Paceline never asks for on such a name, so the
/// process stays suspended: the engine reports each one as an event naming the manual fix.
pub fn stranded_suspends(undo_out: &[Entry]) -> Vec<&Entry> {
    undo_out.iter().filter(|e| stranded(e)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Rules,
    Restraint,
    Power,
    Hold,
    Learner,
}

/// Data the promotion gate reads: the plan's per-machine Phase 0 "Done when".
/// Built only by `engine::promotion_evidence` from what is ON DISK, for the engine and for
/// `paceline status` alike.
#[derive(Clone, Debug, Default)]
pub struct Evidence {
    /// Distinct days with stored samples.
    pub baseline_days: f64,
    /// Self-meter inside budget over the WHOLE window (the newest `baseline_days` sample days):
    /// a stored meter sample on every window day and not one over budget.
    pub within_budget: bool,
    pub budget_detail: String,
    /// Stored game sessions compared with governor2, and how many disagreed.
    pub sessions: u32,
    pub sessions_disagree: u32,
    /// Stored PresentMon overhead measurements.
    pub presentmon_rows: u32,
    pub presentmon_detail: String,
    pub rules_live_days: f64,
    pub learning_off: bool,
}

/// One promotion condition, in owner terms, for `paceline status` and the view.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Condition {
    pub key: &'static str,
    pub met: bool,
    pub label: String,
    pub detail: String,
}

/// The plan's per-machine Phase 0 "Done when". ALL must hold
/// for auto promotion. "PC and laptop" is program level: no machine waits for another.
pub fn promotion_conditions(cfg: &Config, ev: &Evidence) -> Vec<Condition> {
    let need = cfg.enforce.baseline_days;
    vec![
        Condition {
            key: "days",
            met: ev.baseline_days >= need as f64,
            label: format!("{} of real data collected", crate::util::count(need as u64, "day")),
            detail: format!("{} of {} stored", ev.baseline_days as u64, crate::util::count(need as u64, "day")),
        },
        Condition { key: "budget", met: ev.within_budget, label: "Paceline stayed inside its own CPU and memory budget the whole time".into(), detail: ev.budget_detail.clone() },
        Condition {
            key: "games",
            met: ev.sessions >= 1 && ev.sessions_disagree == 0,
            label: "Game detection agreed with governor2 in every game session".into(),
            detail: if ev.sessions == 0 {
                "no game session logged yet".into()
            } else {
                format!("{} of {} agreed", ev.sessions - ev.sessions_disagree, crate::util::count(ev.sessions as u64, "session"))
            },
        },
        Condition { key: "presentmon", met: ev.presentmon_rows >= 1, label: "Cost of frame-time capture measured".into(), detail: ev.presentmon_detail.clone() },
    ]
}

/// THE promotion predicate (engine and `paceline status`): every condition met.
pub fn promotion_ready(cfg: &Config, ev: &Evidence) -> bool {
    promotion_conditions(cfg, ev).iter().all(|c| c.met)
}

/// Day 1: every part acts from the first run. The rules,
/// the power plan, the game hold (while `hold.enabled`, on by default) and background calming
/// (restraint, while `restraint.enabled`; mild: level "light" by default, the LLM cannot raise it
/// to "full", and every calming is undone when the load passes or the app comes to the front);
/// the learner too (one setting at a time, undone when it makes frame times worse, mild arms
/// only: learner::arms_for) unless learning is off. The four health checks
/// (promotion_conditions, promotion_ready) are only a report the app and the view show: no
/// part waits on them.
pub fn mode_for(f: Feature, cfg: &Config, ev: &Evidence) -> Mode {
    let live = match f {
        Feature::Rules | Feature::Power => true,
        Feature::Hold => cfg.hold.enabled,
        Feature::Restraint => cfg.restraint.enabled,
        Feature::Learner => cfg.learner.enabled && !ev.learning_off,
    };
    if live {
        Mode::Live
    } else {
        Mode::Shadow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actuate::FakeActuator;
    use crate::safety::{Priority, Restraint};

    fn t(pid: u32) -> Target {
        Target { pid, exe: "app.exe".into(), same_user: true, writable: true, created: 1000 + pid as u64, ..Default::default() }
    }

    /// A process with its real values: what WinActuator reads, writes and puts back, and an anti-cheat that refuses it all.
    #[derive(Clone, Debug, PartialEq)]
    struct Proc {
        class: u32,
        io: u32,
        mem: u32,
        /// `actuate::eco_of`
        eco: u32,
        cores: Vec<u32>,
    }
    struct Sim {
        p: std::rc::Rc<std::cell::RefCell<Proc>>,
        refuse: bool,
    }
    impl Sim {
        fn read(&self, a: &Action) -> String {
            let p = self.p.borrow();
            match a {
                Action::Priority(_) => format!("{:#x}", p.class),
                Action::IoPriority(_) => p.io.to_string(),
                Action::CpuSets(_) => crate::actuate::encode_cpusets(&p.cores),
                _ => {
                    let memory = if p.mem == 4 || p.mem == crate::jobs::LOW_MEMORY && (p.class, p.io) == (0x40, 0) { 5 } else { p.mem };
                    crate::actuate::Own { class: p.class, io: p.io, memory, eco: p.eco }.encode()
                }
            }
        }
    }
    impl Actuator for Sim {
        fn change(&mut self, _: u32, _: Ident, a: &Action, j: &mut dyn FnMut(&str) -> Result<(), String>) -> Result<String, ActError> {
            if self.refuse {
                return Err(ActError::Os("an anti-cheat runs".into()));
            }
            let b = self.read(a);
            j(&b).map_err(ActError::Journal)?;
            let mut p = self.p.borrow_mut();
            let p = &mut *p;
            match a {
                Action::Priority(x) => p.class = x.class(),
                Action::IoPriority(x) => p.io = x.value(),
                Action::CpuSets(ids) => p.cores = ids.clone(),
                Action::Restrain(crate::safety::Restraint::Full) => (p.class, p.io, p.mem, p.eco) = (0x40, 0, p.mem.min(crate::jobs::LOW_MEMORY), 3),
                Action::Restrain(l) => {
                    p.class = if p.class == 0x40 { 0x40 } else { 0x4000 };
                    if *l == crate::safety::Restraint::Calm {
                        (p.mem, p.eco) = (p.mem.min(4), 3);
                    }
                }
                _ => {}
            }
            Ok(b)
        }
        fn undo(&mut self, _: u32, _: Ident, a: &Action, b: &str) -> Result<(), ActError> {
            if self.refuse {
                return Err(ActError::Os("an anti-cheat runs".into()));
            }
            let mut p = self.p.borrow_mut();
            let p = &mut *p;
            match a {
                Action::Priority(_) => p.class = u32::from_str_radix(b.trim_start_matches("0x"), 16).unwrap(),
                Action::IoPriority(_) => p.io = b.parse().unwrap(),
                Action::CpuSets(_) => p.cores = crate::actuate::decode_cpusets(b).unwrap(),
                Action::Restrain(l) => {
                    (p.class, p.io) = crate::actuate::decode_restraint_before(b).unwrap();
                    if *l != crate::safety::Restraint::Light {
                        p.mem = crate::actuate::restraint_memory(b);
                        p.eco = if p.eco == 3 { crate::actuate::Own::decode(b).unwrap().eco } else { p.eco };
                    }
                }
                _ => {}
            }
            Ok(())
        }
        fn end(&mut self, _: u32, _: Ident, _: &mut dyn FnMut() -> Result<(), String>) -> Result<(), ActError> {
            Ok(())
        }
        fn hybrid(&self) -> bool {
            true
        }
        fn eco(&self, _: u32) -> Option<u32> {
            Some(self.p.borrow().eco)
        }
    }
    /// A real program, on a CPU with two kinds of cores, whose own values are above, equal to and below what Paceline sets, in
    /// every combination and at every level, its cores changed as well, and each rule for one value alone. While the undo is
    /// refused an entry stays exactly as long as something of its change is in place, also when somebody raised the rest by
    /// hand, and then the program has its own values back: what it set itself is never touched.
    #[cfg(windows)]
    #[test]
    fn nothing_paceline_set_is_forgotten_whatever_the_programs_own_values_are() {
        use crate::actuate::{raw_own, Own, WinActuator};
        use crate::collectors::live;
        use crate::safety::{AcGuard, IoPriority};
        use std::os::windows::io::AsRawHandle;
        struct Kill(std::process::Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let k = Kill(crate::util::hidden("ping.exe").args(["-n", "600", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap());
        let pid = k.0.id();
        let (exe, created) = live::identity(pid).unwrap();
        let t = Target { pid, exe, created, same_user: true, writable: true, own_job: true, ..Default::default() };
        let set = live::cpu_sets();
        let (one, two) = (set[0].id, set[set.len() - 1].id);
        let cores = || {
            let mut b = String::new();
            let _ = WinActuator::default().change(pid, Ident { exe: &t.exe, created }, &Action::CpuSets(vec![one]), &mut |s| {
                b = s.into();
                Err("only read".into())
            });
            b
        };
        let state = |with_cores: bool| {
            let ((class, io, memory), v) = (live::priorities(pid).unwrap(), live::throttling(k.0.as_raw_handle() as _).unwrap());
            assert_eq!((v.0 & 4, v.1 & 4), (4, 4), "what else the program chose about its power stays");
            (Own { class, io, memory, eco: crate::actuate::eco_of(v) }, if with_cores { cores() } else { String::new() })
        };
        // one run: what went wrong, if anything
        let run = |own: Own, own_cores: &[u32], actions: &[Action], by_hand: bool| -> Result<(), String> {
            raw_own(pid, own);
            let moved = actions.iter().any(|a| matches!(a, Action::CpuSets(_)));
            let state = || state(moved);
            let mut e = Enforcer::new(WinActuator { hybrid: true, ..Default::default() }, 1);
            if moved {
                e.act.change(pid, Ident { exe: &t.exe, created }, &Action::CpuSets(own_cores.to_vec()), &mut |_| Ok(())).map_err(|x| format!("{x:?}"))?;
            }
            let before = state();
            if before.0 != own {
                return Err(format!("it starts at {before:?}"));
            }
            for a in actions {
                let r = e.act(Mode::Live, "calm", &t, a.clone(), "r", &[], 5);
                if r.kind != "live" {
                    return Err(format!("{r:?}"));
                }
            }
            e.act.ac = AcGuard { installed: vec!["vgk".into()], running: vec!["vgk".into()], pids: [pid].into(), ..Default::default() };
            e.undo_all(10, "over");
            let (mut want, slowed) = (before.clone(), state());
            if by_hand {
                (want.0.class, want.0.io, want.0.memory) = (0x8000, 2, 5);
                raw_own(pid, Own { eco: slowed.0.eco, ..want.0 });
            }
            let now = state();
            e.give_back_refused(1_000, true, &live::priorities);
            // (the cores are an entry of their own, and cannot even be read while an anti-cheat is there: it stays)
            let left = (now.0 != want.0) as usize + moved as usize;
            if e.refused().len() != left {
                return Err(format!("{now:?}: {:?} kept, not {left}", e.refused()));
            }
            e.act.ac = AcGuard::default();
            e.give_back_refused(2_000, true, &live::priorities);
            let end = state();
            if end != want || !e.refused().is_empty() { Err(format!("{now:?} became {end:?}, not {want:?}")) } else { Ok(()) }
        };
        // (a Paceline or governor2 on the test machine may lower this child between any two calls: one try in peace counts)
        let check = |own: Own, own_cores: &[u32], actions: &[Action], by_hand: bool| {
            let mut last = String::new();
            for n in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(if n < 5 { 0 } else { 170 }));
                match run(own, own_cores, actions, by_hand) {
                    Ok(()) => return,
                    Err(x) => last = x,
                }
            }
            panic!("{own:?} {own_cores:?} {actions:?} by hand {by_hand}: {last}");
        };
        let all_cores: [&[u32]; 3] = [&[], &[one], &[two]];
        let mut n = 0;
        for class in [0x20, 0x4000, 0x40] {
            for io in [2, 1, 0] {
                for memory in [5, 3, 1] {
                    for eco in [0, 1, 3] {
                        let own = Own { class, io, memory, eco };
                        for level in [Restraint::Light, Restraint::Calm, Restraint::Full] {
                            for by_hand in [false, true] {
                                // (each look at the cores opens the process: with every seventh, so with every level)
                                let both = [Action::Restrain(level), Action::CpuSets(vec![one])];
                                check(own, all_cores[n / 7 % 3], &both[..1 + (n % 7 == 0) as usize], by_hand);
                                n += 1;
                            }
                        }
                    }
                }
            }
        }
        for class in [0x8000, 0x20, 0x4000, 0x40] {
            check(Own { class, io: 2, memory: 5, eco: 3 }, &[], &[Action::Priority(Priority::BelowNormal)], false);
        }
        for io in [2, 1, 0] {
            check(Own { class: 0x20, io, memory: 5, eco: 1 }, &[], &[Action::IoPriority(IoPriority::Low)], false);
        }
        for own in all_cores {
            check(Own { class: 0x20, io: 2, memory: 5, eco: 0 }, own, &[Action::CpuSets(vec![one])], false);
        }
    }
    /// Whatever is changed, refused, tried again, changed on top or restarted in between, in any order: once the anti-cheat
    /// is gone and nothing is slowed any more, the program has its own values.
    #[test]
    fn whatever_order_a_refused_undo_comes_in_the_programs_own_values_come_back() {
        use crate::safety::{IoPriority, Priority, Restraint};
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut refusals = 0;
        for round in 0..40_000 {
            let own = Proc { class: [0x20, 0x20, 0x4000, 0x8000, 0x40][rnd(5) as usize], io: 2, mem: [5, 5, 3, 1][rnd(4) as usize], eco: [0, 0, 1, 3][rnd(4) as usize], cores: [vec![], vec![7]][rnd(2) as usize].clone() };
            let p = std::rc::Rc::new(std::cell::RefCell::new(own.clone()));
            // read at the moment it is asked, as Windows is
            let prio = |_| Some((p.borrow().class, p.borrow().io, p.borrow().mem));
            let mut e = Enforcer::new(Sim { p: p.clone(), refuse: false }, 1);
            let (mut now, mut journal, mut story): (u64, Vec<Entry>, Vec<String>) = (1_000, vec![], vec![]);
            let t = Target { created: 77, ..t(500) };
            for _ in 0..4 + rnd(14) {
                now += rnd(20);
                let step = rnd(11);
                let (f, a) = match step {
                    0 | 1 => ("calm", Action::Restrain(Restraint::Calm)),
                    2 => ("restraint", Action::Restrain(Restraint::Light)),
                    3 => ("low", Action::Restrain(Restraint::Full)),
                    4 => ("rules", Action::Priority([Priority::BelowNormal, Priority::Idle, Priority::High][rnd(3) as usize])),
                    5 => ("rules", Action::IoPriority(IoPriority::Low)),
                    _ => ("", Action::Report),
                };
                story.push(format!("{now}: {step} {f} {a:?}"));
                match step {
                    // (a job with a rule for its disk priority is never run low: jobs::LowProc::keeps)
                    3 if e.open().iter().any(|o| matches!(o.action, Action::IoPriority(_))) => {}
                    0 | 1 => {
                        e.act(Mode::Live, f, &t, a, "r", &[], now);
                        e.act(Mode::Live, f, &t, Action::CpuSets(vec![256 + rnd(2) as u32, 258]), "r", &[], now);
                    }
                    2..=5 => drop(e.act(Mode::Live, f, &t, a, "r", &[], now)),
                    6 | 7 => {
                        let f = ["calm", "restraint", "low", "rules"][rnd(4) as usize];
                        e.undo_where(now, "over", |x| x.feature == f);
                    }
                    8 => e.act.refuse = !e.act.refuse,
                    9 => drop(e.give_back_refused(now, rnd(2) == 0, &prio)),
                    // the engine ends, with its stop or without, and the next one starts
                    _ => {
                        if rnd(2) == 0 {
                            e.undo_all(now, "stop");
                        }
                        journal.extend(e.drain());
                        let id = journal.iter().map(|x| x.id).max().unwrap_or(0) + 1;
                        e = Enforcer::new(Sim { p: p.clone(), refuse: e.act.refuse }, id);
                        e.replay(&journal, now);
                    }
                }
                refusals += e.refused().len();
            }
            e.act.refuse = false;
            e.undo_all(now, "over");
            e.give_back_refused(now + REFUSED_SECS, false, &prio);
            let p = p.borrow();
            assert!(e.refused().is_empty() && *p == own, "round {round}: own {own:?}, now {:?}\n{}", *p, story.join("\n"));
        }
        assert!(refusals > 40_000, "{refusals}");
    }
    /// restraint restrains a process, then a rule changes its priority
    /// (the rule's `before` is the restrained class). Undoing the restraint alone would write
    /// the old class now and the rule's undo at stop would put the restrained class back. The
    /// undo takes the rule's row with it, newest first, and reports it for applying again; a
    /// CPU set change on the same process (another setting) stays.
    /// switching background calming off undoes every open calming (and only
    /// those); a second call finds nothing to do.
    #[test]
    fn switching_calming_off_undoes_every_open_calming() {
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        let a = e.act(Mode::Live, "restraint", &t(100), Action::Restrain(Restraint::Light), "busy", &[], 5);
        let b = e.act(Mode::Live, "restraint", &t(101), Action::Restrain(Restraint::Light), "busy", &[], 5);
        let p = e.act(Mode::Live, "power", &t(0), Action::PowerPlan("high_performance".into()), "load", &[], 5);
        let out = e.calming_switched_off(9);
        let mut ids: Vec<_> = out.iter().filter_map(|x| x.undo_of).collect();
        ids.sort();
        assert_eq!(ids, vec![a.id, b.id]);
        assert!(out.iter().all(|x| x.reason.contains("background calming switched off")));
        assert_eq!(e.open().iter().map(|x| x.id).collect::<Vec<_>>(), vec![p.id], "other parts stay");
        assert!(e.calming_switched_off(10).is_empty());
        // the siblings: the hold and learning (trial and kept arms) switched off
        let h = e.act(Mode::Live, "hold", &Target { own_job: true, ..t(102) }, Action::Suspend, "game running (g.exe)", &[], 11);
        let l = e.act(Mode::Live, "learner", &t(103), Action::CpuSets(vec![1]), "trial", &[], 11);
        let k = e.act(Mode::Live, "learner-kept", &t(104), Action::CpuSets(vec![2]), "kept", &[], 11);
        let out = e.part_switched_off(12, &["hold"], "game hold switched off: jobs released");
        assert_eq!(out.iter().filter_map(|x| x.undo_of).collect::<Vec<_>>(), vec![h.id]);
        let mut out: Vec<_> = e.part_switched_off(13, &["learner", "learner-kept"], "learning off: learned settings undone").iter().filter_map(|x| x.undo_of).collect();
        out.sort();
        assert_eq!(out, vec![l.id, k.id]);
        assert_eq!(e.open().iter().map(|x| x.id).collect::<Vec<_>>(), vec![p.id], "only the power plan is still open");
    }
    #[test]
    fn an_undo_from_under_a_newer_change_on_the_same_setting_takes_it_along() {
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        let r = e.act(Mode::Live, "restraint", &t(100), Action::Restrain(Restraint::Light), "busy", &[], 5);
        let h = e.act(Mode::Live, "rules", &t(100), Action::Priority(Priority::Idle), "rule", &[], 5);
        let s = e.act(Mode::Live, "learner", &t(100), Action::CpuSets(vec![1]), "trial", &[], 6);
        let other = e.act(Mode::Live, "rules", &t(101), Action::Priority(Priority::Idle), "rule", &[], 6);
        let out = e.undo_where(7, "restraint condition passed", |x| x.feature == "restraint");
        assert_eq!(out.iter().map(|x| x.undo_of).collect::<Vec<_>>(), vec![Some(h.id), Some(r.id)]);
        assert_eq!(e.act.undone.last().map(|u| u.2.clone()), Some(r.before.clone()), "the restraint's before is written last");
        assert_eq!(e.open().iter().map(|x| x.id).collect::<Vec<_>>(), vec![s.id, other.id]);
        assert_eq!(e.take_collateral().iter().map(|x| x.id).collect::<Vec<_>>(), vec![h.id]);
        assert!(e.take_collateral().is_empty());
    }

    /// Runs the engine's looks every 15 s for `secs` and gives the rows that were written.
    fn looks(e: &mut Enforcer<FakeActuator>, from: u64, secs: u64, prio: &dyn Fn(u32) -> Option<(u32, u32, u32)>) -> Vec<Entry> {
        (from..=from + secs).step_by(15).flat_map(|t| e.give_back_refused(t, false, prio)).collect()
    }
    const SLOWED: (u32, u32, u32) = (0x4000, 2, 4);
    /// The owner's case: the undo is refused, the program ends, nothing is left to put back. The list is empty and stays so
    /// after a restart; one that still runs stays, is tried again and leaves the list when it worked.
    #[test]
    fn a_refused_undo_of_a_program_that_ended_settles_for_good() {
        use std::collections::HashMap;
        let prio = |_| Some(SLOWED);
        let mut e = Enforcer::new(FakeActuator { before: Some("0x20,2".into()), procs: Some(HashMap::from([100, 101].map(|p| (p, ("app.exe".to_string(), 1000 + p as u64))))), ..Default::default() }, 1);
        for p in [100, 101] {
            e.act(Mode::Live, "calm", &t(p), Action::Restrain(Restraint::Calm), "r", &[], 5);
            e.act(Mode::Live, "calm", &t(p), Action::CpuSets(vec![1]), "r", &[], 5);
        }
        e.act.fail_undo = true;
        e.undo_all(10, "over");
        let mut log = e.drain();
        assert_eq!((could_not_undo(&log).len(), e.refused().len()), (4, 4));
        assert!(e.needs_owner().is_empty(), "the first refusal is no task for the owner");
        // 100 ends, 101 runs on and stays refused
        e.act.procs.as_mut().unwrap().remove(&100);
        let out = looks(&mut e, 25, 60, &prio);
        assert_eq!(out.iter().map(|x| (x.kind.as_str(), x.pid)).collect::<Vec<_>>(), [("dropped", 100), ("dropped", 100)], "{out:?}");
        assert!(out.iter().all(|x| x.reason.contains("exited")));
        assert_eq!(e.needs_owner().iter().map(|x| x.pid).collect::<Vec<_>>(), [101, 101], "it runs, and was refused time after time");
        log.extend(e.drain());
        assert_eq!(could_not_undo(&log).iter().map(|x| x.pid).collect::<HashSet<_>>(), [101].into());
        // the next engine: only 101 is taken up, and is put back once Windows lets it
        let mut next = Enforcer::new(FakeActuator { before: Some("0x4000,2".into()), procs: e.act.procs.clone(), ..Default::default() }, 100);
        assert!(next.replay(&log, 200).is_empty() && next.refused().iter().all(|x| x.pid == 101) && next.needs_owner().is_empty());
        next.act.before = Some(crate::actuate::encode_cpusets(&[1]));
        assert_eq!(looks(&mut next, 200, 15, &prio).iter().filter(|x| x.kind == "undo").count(), 2);
        log.extend(next.drain());
        assert!(could_not_undo(&log).is_empty() && next.refused().is_empty());
    }
    /// Rows an older version wrote, before a restart of the PC: the pids are gone or are other programs now. All are settled
    /// at the first look, also while an anti-cheat holds up everything else, with nothing written to any process.
    #[test]
    fn old_rows_from_before_a_restart_of_the_pc_clear_at_the_first_look() {
        use std::collections::HashMap;
        let row = |id: u64, kind: &str, pid: u32, exe: &str, created: u64, action: Action, of: Option<u64>| Entry { id, ts: 7, kind: kind.into(), feature: "calm".into(), pid, exe: exe.into(), action, reason: "over; undo failed: x; restart it".into(), before: "0x20,2".into(), undo_of: of, created };
        let calm = Action::Restrain(Restraint::Calm);
        let mut old = vec![];
        for i in 0..6u64 {
            old.push(row(1 + i, "live", 100 + i as u32, "sleep.exe", 50 + i, calm.clone(), None));
            old.push(row(11 + i, UNRESTORABLE, 100 + i as u32, "sleep.exe", 50 + i, calm.clone(), Some(1 + i)));
        }
        // its change is on no file any more; no creation time on record; a pause of a program that is protected now
        old.push(row(21, UNRESTORABLE, 110, "sleep.exe", 60, calm.clone(), Some(9)));
        old.push(row(22, "live", 111, "sleep.exe", 0, calm.clone(), None));
        old.push(row(23, UNRESTORABLE, 111, "sleep.exe", 0, calm.clone(), Some(22)));
        old.push(row(24, "live", 112, "vgc.exe", 70, Action::Suspend, None));
        old.push(row(25, "dropped", 112, "vgc.exe", 70, Action::Suspend, Some(24)));
        assert_eq!(could_not_undo(&old).len(), 9);
        // 100 is another program now, 101 the same program started anew, the rest is gone
        let now_runs = HashMap::from([(100, ("other.exe".to_string(), 900)), (101, ("sleep.exe".to_string(), 901))]);
        let mut e = Enforcer::new(FakeActuator { procs: Some(now_runs.clone()), ..Default::default() }, 50);
        assert!(e.replay(&old, 1_000).is_empty() && e.needs_owner().is_empty(), "never shown, not for a moment");
        e.wait_until(1_010);
        let out = e.give_back_refused(1_001, false, &|_| Some(SLOWED));
        assert!(out.len() == 9 && out.iter().all(|x| x.kind == "dropped") && e.refused().is_empty() && e.act.undone.is_empty() && e.act.verified.is_empty(), "{out:?}");
        old.extend(e.drain());
        assert!(could_not_undo(&old).is_empty() && stranded_suspends(&out).is_empty());
        // and the engine after this one has nothing to do
        let mut e = Enforcer::new(FakeActuator { procs: Some(now_runs), ..Default::default() }, 100);
        assert!(e.replay(&old, 2_000).is_empty() && e.give_back_refused(2_001, true, &|_| None).is_empty() && e.drain().is_empty());
    }
    /// A program that runs but cannot be opened is never taken for one that ended: not at its undo, not at a later try, not
    /// after a restart.
    #[test]
    fn a_program_that_cannot_be_opened_stays() {
        use std::collections::HashMap;
        let procs = Some(HashMap::from([(100, ("app.exe".to_string(), 1100))]));
        let mut e = Enforcer::new(FakeActuator { before: Some("0x20,2".into()), procs: procs.clone(), ..Default::default() }, 1);
        e.act(Mode::Live, "calm", &t(100), Action::Restrain(Restraint::Calm), "r", &[], 5);
        e.act.shut.insert(100);
        assert_eq!(e.undo_all(10, "over")[0].kind, UNRESTORABLE);
        assert!(looks(&mut e, 25, 600, &|_| None).is_empty());
        assert_eq!((e.refused().len(), e.needs_owner().len()), (1, 1));
        let mut log = e.drain();
        let mut e = Enforcer::new(FakeActuator { procs, shut: [100].into(), ..Default::default() }, 50);
        assert!(e.replay(&log, 1_000).is_empty() && looks(&mut e, 1_000, 600, &|_| None).is_empty());
        assert_eq!((e.refused().len(), e.needs_owner().len(), could_not_undo(&log).len()), (1, 1, 1));
        // it opens again: put back, and told no more
        e.act.shut.clear();
        assert_eq!(looks(&mut e, 1_700, 15, &|_| Some(SLOWED))[0].kind, "undo");
        log.extend(e.drain());
        assert!(e.needs_owner().is_empty() && could_not_undo(&log).is_empty());
    }
    /// The owner is not told while the refusal passes by itself (an anti-cheat runs, the program is too new), and what is no
    /// longer in place settles, also for a change Paceline may not touch itself.
    #[test]
    fn only_what_nobody_but_the_owner_can_do_is_told() {
        struct Ac(FakeActuator, bool);
        impl Actuator for Ac {
            fn change(&mut self, pid: u32, who: Ident, a: &Action, j: &mut dyn FnMut(&str) -> Result<(), String>) -> Result<String, ActError> {
                self.0.change(pid, who, a, j)
            }
            fn undo(&mut self, pid: u32, who: Ident, a: &Action, b: &str) -> Result<(), ActError> {
                let g = safety::AcGuard { installed: vec!["vgk".into()], running: vec!["vgk".into()], pids: [pid].into(), ..Default::default() };
                if self.1 { Err(ActError::Os(g.refuse(pid, "app.exe", 0, 0).unwrap())) } else { self.0.undo(pid, who, a, b) }
            }
            fn end(&mut self, _: u32, _: Ident, _: &mut dyn FnMut() -> Result<(), String>) -> Result<(), ActError> {
                Ok(())
            }
            fn paused(&self, _: u32) -> Option<bool> {
                Some(self.1)
            }
            fn still(&self, pid: u32, who: Ident, since: u64) -> Option<bool> {
                self.0.still(pid, who, since)
            }
        }
        let clock = std::rc::Rc::new(std::cell::Cell::new(50.0));
        let mut wall = 1_000u64;
        let mut e = Enforcer::new(Ac(FakeActuator { before: Some("0x20,2".into()), ..Default::default() }, true), 1);
        let c = clock.clone();
        e.clock = Box::new(move || c.get());
        e.act(Mode::Live, "calm", &t(100), Action::Restrain(Restraint::Calm), "r", &[], 5);
        e.undo_all(10, "over");
        for s in 0..400 {
            e.give_back_refused(25 + s * 15, false, &|_| Some(SLOWED));
        }
        assert!(e.refused().len() == 1 && e.needs_owner().is_empty(), "it waits for the anti-cheat");
        let held = |e: &Enforcer<Ac>| e.needs_owner().iter().map(|x| (x.pid, manual_fix(x))).collect::<Vec<_>>();
        let told = [(100, "restart app.exe (its priority resets); an anti-cheat blocks Paceline for now, and it keeps trying".to_string())];
        // (the clock on the wall is set forth and back meanwhile: only the one nobody can set counts)
        let mut look = |e: &mut Enforcer<Ac>, s: u64, prio| {
            clock.set(clock.get() + s as f64);
            wall += if wall % 2 == 0 { 86_401 } else { 15 };
            e.give_back_refused(wall, true, &|_| Some(prio))
        };
        look(&mut e, 585, SLOWED);
        assert!(held(&e).is_empty(), "not yet 10 minutes");
        look(&mut e, 15, SLOWED);
        assert_eq!(held(&e), told);
        // another program lowers it further: nothing is refused then, so the 10 minutes begin anew
        look(&mut e, 15, (0x40, 2, 4));
        assert!(held(&e).is_empty() && e.refused().len() == 1);
        look(&mut e, 15, SLOWED);
        look(&mut e, 599, SLOWED);
        assert!(held(&e).is_empty());
        look(&mut e, 1, SLOWED);
        assert_eq!(held(&e), told);
        // tried on all the while: it works once the anti-cheat is gone, and leaves the list
        e.act.1 = false;
        assert_eq!(look(&mut e, 15, SLOWED)[0].kind, "undo");
        assert!(held(&e).is_empty() && e.refused().is_empty() && could_not_undo(&e.drain()).is_empty());
        // or the program ends
        e.act.1 = true;
        e.act.0.procs = Some([(100, ("app.exe".to_string(), 1100))].into());
        e.act(Mode::Live, "calm", &t(100), Action::Restrain(Restraint::Calm), "r", &[], 5);
        e.undo_all(10, "over");
        look(&mut e, 600, SLOWED);
        assert_eq!(held(&e), told);
        e.act.0.procs = Some(Default::default());
        assert_eq!(look(&mut e, 15, SLOWED)[0].kind, "dropped");
        assert!(held(&e).is_empty() && could_not_undo(&e.drain()).is_empty());
        e.act.0.procs = None;
        e.act.0.undone.clear();
        e.act(Mode::Live, "calm", &t(100), Action::Restrain(Restraint::Calm), "r", &[], 5);
        e.undo_all(10, "over");
        // set back by hand meanwhile: closed in the journal too
        let out = e.give_back_refused(9_000, false, &|_| Some((0x20, 2, 5)));
        assert!(out.len() == 1 && out[0].kind == "dropped" && out[0].reason.contains("no longer in place"), "{out:?}");
        assert!(could_not_undo(&e.drain()).is_empty() && e.act.0.undone.is_empty());
        // no creation time on record, and a paused program that is protected now: told at once, until the owner has done it
        let row = |id: u64, exe: &str, created: u64, action: Action| Entry { id, ts: 7, kind: "live".into(), feature: "hold".into(), pid: 100 + id as u32, exe: exe.into(), action, reason: "r".into(), before: "0x20".into(), undo_of: None, created };
        let mut e = Enforcer::new(Ac(FakeActuator::default(), true), 50);
        let mut log = vec![row(1, "old.exe", 0, Action::Priority(Priority::Idle)), row(2, "vgc.exe", 9, Action::Suspend)];
        log.extend(e.replay(&log.clone(), 1_000));
        assert_eq!(e.needs_owner().iter().map(|x| x.id).collect::<Vec<_>>(), [1, 2]);
        assert!(e.give_back_refused(1_015, false, &|_| Some((0x40, 2, 5))).is_empty() && e.needs_owner().len() == 2);
        let mut e = Enforcer::new(Ac(FakeActuator::default(), true), 80);
        e.replay(&log, 2_000);
        assert_eq!(e.needs_owner().len(), 2, "after a restart too");
        e.act.1 = false;
        assert_eq!(e.give_back_refused(2_015, false, &|_| Some((0x20, 2, 5))).len(), 2);
        log.extend(e.drain());
        assert!(e.needs_owner().is_empty() && could_not_undo(&log).is_empty() && e.act.0.undone.is_empty());
    }
    /// Another program lowers a slowed one further while the undo is refused, and later gives it back at our value: then it is
    /// put back. Until then nothing is written to it, nothing is settled and the owner is not asked. It settles when somebody
    /// raised it to what it was, or higher, and it is never raised above that.
    #[test]
    fn what_another_program_lowered_further_is_kept_until_our_value_is_back() {
        use crate::safety::{IoPriority, Priority};
        type Now = (u32, u32, u32);
        let restrain = Action::Restrain;
        // the change, its undo value, our value, what others may lower it to, what is no less than before
        let cases: Vec<(Action, &str, Now, Vec<Now>, Vec<Now>)> = vec![
            (restrain(Restraint::Calm), "0x20,2", SLOWED, vec![(0x40, 2, 4), (0x40, 2, 2), (0x4000, 2, 1), (0x40, 0, 1)], vec![(0x20, 2, 5), (0x80, 2, 5)]),
            (restrain(Restraint::Light), "0x8000,2", (0x4000, 2, 5), vec![(0x40, 2, 5), (0x20, 2, 5)], vec![(0x8000, 2, 5), (0x80, 2, 5)]),
            (restrain(Restraint::Full), "0x20,2", (0x40, 0, 2), vec![(0x40, 0, 1), (0x4000, 0, 2), (0x40, 1, 2)], vec![(0x20, 2, 5), (0x8000, 2, 5)]),
            (Action::Priority(Priority::BelowNormal), "0x20", SLOWED, vec![(0x40, 2, 4)], vec![(0x20, 2, 4), (0x8000, 2, 4)]),
            (Action::IoPriority(IoPriority::Low), "2", (0x20, 1, 5), vec![(0x20, 0, 5)], vec![(0x20, 2, 5), (0x20, 3, 5)]),
        ];
        for (a, before, ours, lower, fine) in cases {
            let start = || {
                let mut e = Enforcer::new(FakeActuator { before: Some(before.into()), ..Default::default() }, 1);
                e.act(Mode::Live, "calm", &t(100), a.clone(), "r", &[], 5);
                e.act.fail_undo = true;
                e.undo_all(10, "over");
                e.act.fail_undo = false;
                e
            };
            for l in &lower {
                let mut e = start();
                assert!(looks(&mut e, 25, 1_200, &|_| Some(*l)).is_empty() && e.act.undone.is_empty(), "{a:?} {l:?}");
                assert!(e.refused().len() == 1 && e.needs_owner().is_empty(), "{a:?} {l:?}");
                // a restart of the engine keeps it too
                let log = e.drain();
                let mut e = Enforcer::new(FakeActuator::default(), 50);
                e.replay(&log, 2_000);
                assert!(looks(&mut e, 2_000, 60, &|_| Some(*l)).is_empty() && e.act.undone.is_empty());
                assert_eq!(looks(&mut e, 2_100, 15, &|_| Some(ours)).iter().map(|x| (x.kind.as_str(), x.before.as_str())).collect::<Vec<_>>(), [("undo", before)], "{a:?} {l:?}");
            }
            for f in fine {
                let mut e = start();
                let out = looks(&mut e, 25, 15, &|_| Some(f));
                assert!(out.len() == 1 && out[0].kind == "dropped" && e.act.undone.is_empty() && e.refused().is_empty(), "{a:?} {f:?} {out:?}");
            }
        }
        // what somebody raised stays when the rest is put back; a rule that raised a program is told by its own value only
        let put_back = |a: Action, before: &str, now: Now| {
            let mut e = Enforcer::new(FakeActuator { before: Some(before.into()), ..Default::default() }, 1);
            e.act(Mode::Live, "calm", &t(100), a, "r", &[], 5);
            e.act.fail_undo = true;
            e.undo_all(10, "over");
            e.act.fail_undo = false;
            let out = looks(&mut e, 25, 0, &|_| Some(now));
            (out[0].kind.clone(), e.act.undone.pop().map(|u| u.2))
        };
        assert_eq!(put_back(restrain(Restraint::Calm), "0x20,2", (0x80, 2, 4)), ("undo".into(), Some("0x80,2".into())));
        assert_eq!(put_back(restrain(Restraint::Calm), "0x20,2,3", (0x4000, 2, 5)), ("undo".into(), Some("0x20,2,3".into())), "what the undo of a newer change of ours left");
        assert_eq!(put_back(restrain(Restraint::Calm), "0x20,2,3", (0x20, 2, 5)), ("dropped".into(), None));
        assert_eq!(put_back(Action::Priority(Priority::High), "0x20", (0x80, 2, 5)), ("undo".into(), Some("0x20".into())));
        assert_eq!(put_back(Action::Priority(Priority::High), "0x20", (0x4000, 2, 5)), ("dropped".into(), None));
        // cores: fewer of ours, or others, are kept; all of its own back settles
        for (now, kind) in [("1,2", Some("undo")), ("1", None), ("5", None), ("", Some("dropped")), ("1,2,3,4", None)] {
            let mut e = Enforcer::new(FakeActuator { before: Some(String::new()), ..Default::default() }, 1);
            e.act(Mode::Live, "calm", &t(100), Action::CpuSets(vec![1, 2]), "r", &[], 5);
            e.act.fail_undo = true;
            e.undo_all(10, "over");
            (e.act.fail_undo, e.act.before) = (false, Some(now.into()));
            assert_eq!(looks(&mut e, 25, 0, &|_| None).first().map(|x| x.kind.as_str()), kind, "{now}");
            assert_eq!(e.refused().len(), kind.is_none() as usize);
        }
    }
    /// A pause and the power plan are tried again too; a plan somebody chose since stays.
    #[test]
    fn a_refused_pause_and_power_plan_are_tried_again() {
        let mut e = Enforcer::new(FakeActuator { before: Some(crate::actuate::HIGH_PERFORMANCE.into()), ..Default::default() }, 1);
        e.act(Mode::Live, "hold", &Target { own_job: true, ..t(100) }, Action::Suspend, "game", &[], 5);
        e.act(Mode::Live, "power", &t(0), Action::PowerPlan("high_performance".into()), "load", &[], 5);
        e.act.fail_undo = true;
        assert!(e.undo_all(10, "over").iter().all(|x| x.kind == UNRESTORABLE));
        let log = e.drain();
        e.act.fail_undo = false;
        assert_eq!(looks(&mut e, 25, 0, &|_| None).iter().filter(|x| x.kind == "undo").count(), 2);
        let mut e = Enforcer::new(FakeActuator { before: Some(crate::actuate::BALANCED.into()), ..Default::default() }, 50);
        e.replay(&log, 100);
        let out = looks(&mut e, 100, 0, &|_| None);
        assert!(out.iter().any(|x| x.kind == "dropped" && x.pid == 0) && e.act.undone.len() == 1 && e.refused().is_empty(), "{out:?}");
    }

    /// Many programs in one line: written before the first change; one that is refused, or gone by the time its turn comes,
    /// is closed on its own; an older version reads the line as one that changes nothing and knows its number as used.
    #[test]
    fn many_changes_are_one_line_before_the_first_is_made() {
        use std::{cell::RefCell, rc::Rc};
        let log: Rc<RefCell<Vec<String>>> = Default::default();
        let (a, b) = (log.clone(), log.clone());
        let mut e = Enforcer::new(FakeActuator { before: Some("0x20,2".into()), ..Default::default() }, 5);
        e.j.sink = Some(Box::new(move |x: &Entry| Ok(a.borrow_mut().push(serde_json::to_string(x).unwrap()))));
        e.j.many = Some(Box::new(move |m| Ok(b.borrow_mut().push(serde_json::to_string(m).unwrap()))));
        let act = Action::Restrain(crate::safety::Restraint::Calm);
        let cores: Option<(&[u32], &str)> = Some((&[1, 2], "cores"));
        let list = [(t(100), None), (Target { foreground_tree: true, ..t(101) }, None), (t(102), Some("0x8000,2".to_string()))];
        let done = e.act_many("calm", &list, &act, "why", cores, &[], 7);
        assert_eq!(done, HashSet::from([100, 102]), "the one in front is refused");
        let lines = log.borrow().clone();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("denied"));
        let old: Entry = serde_json::from_str(&lines[1]).expect("0.4.13 reads it as a row");
        assert_eq!((old.kind.as_str(), old.id, old.undo_of, &old.action), (MANY, 9, None, &Action::Report));
        assert_eq!(e.open().iter().map(|r| (r.id, r.pid, r.before.as_str())).collect::<Vec<_>>(), [(6, 100, "0x20,2"), (7, 100, "0x20,2"), (8, 102, "0x8000,2"), (9, 102, "0x20,2")]);
        assert_eq!(read_rows(&lines), e.drain());
        // the disk takes nothing: nothing is changed
        let n = e.act.applied.len();
        let was = e.j.many.replace(Box::new(|_| Err("disk full".into())));
        assert!(e.act_many("calm", &[(t(103), None)], &act, "why", cores, &[], 8).is_empty() && e.act.applied.len() == n);
        assert_eq!(e.drain().iter().filter(|r| r.kind == "failed" && r.reason.contains("disk full")).count(), 2);
        // a program that ends between the look and its change: its rows are closed, nothing stays open
        struct Gone(FakeActuator, u32);
        impl Actuator for Gone {
            fn change(&mut self, pid: u32, who: Ident, a: &Action, j: &mut dyn FnMut(&str) -> Result<(), String>) -> Result<String, ActError> {
                self.1 += 1;
                if self.1 > 2 { Err(ActError::NotSame("gone".into())) } else { self.0.change(pid, who, a, j) }
            }
            fn undo(&mut self, pid: u32, who: Ident, a: &Action, b: &str) -> Result<(), ActError> {
                self.0.undo(pid, who, a, b)
            }
            fn end(&mut self, pid: u32, who: Ident, j: &mut dyn FnMut() -> Result<(), String>) -> Result<(), ActError> {
                self.0.end(pid, who, j)
            }
        }
        e.j.many = was;
        log.borrow_mut().clear();
        let mut g = Enforcer::new(Gone(FakeActuator::default(), 0), 50);
        (g.j.sink, g.j.many) = (e.j.sink.take(), e.j.many.take());
        assert!(g.act_many("calm", &[(t(104), None)], &act, "why", cores, &[], 9).is_empty() && g.open().is_empty());
        let mut next = Enforcer::new(FakeActuator::default(), 90);
        assert!(next.reopen(&read_rows(&*log.borrow())).is_empty(), "nothing to undo after a crash either");
        // a line cut off by a crash is no row
        assert!(read_rows([&lines[1][..lines[1].len() - 5]]).is_empty());
    }

    #[test]
    fn shadow_logs_and_changes_nothing() {
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        let x = e.act(Mode::Shadow, "rules", &t(100), Action::Priority(Priority::High), "rule app.exe", &[], 5);
        assert_eq!(x.kind, "shadow");
        assert!(x.reason.starts_with("would do"));
        assert!(e.act.applied.is_empty());
        assert!(e.open().is_empty());
        let d = e.act(Mode::Shadow, "hold", &t(100), Action::Suspend, "game running", &[], 5);
        assert_eq!(d.kind, "denied", "safety is checked in shadow mode too");
        assert_eq!(e.drain().len(), 2);
    }

    #[test]
    fn ending_and_reporting_are_journaled_and_never_open() {
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        let sh = Target { exe: "bash.exe".into(), own_job: true, ..t(7) };
        let x = e.end("hold-memory", &sh, "4.5 GB and growing", &[], 5);
        assert_eq!((x.kind.as_str(), e.act.ended.clone()), ("ended", vec![7]));
        assert_eq!(e.end("hold-memory", &t(8), "x", &[], 5).kind, "denied", "not one of our jobs");
        assert_eq!(e.report("hold-memory", &sh, "2.1 GB", 6).kind, "reported");
        let f = e.freed("Freed 2.9 GB from 91 paused jobs", 6);
        assert_eq!((f.kind.as_str(), f.feature.as_str(), f.pid), ("freed", "hold", 0));
        e.act.fail = true;
        assert_eq!(e.end("hold-memory", &sh, "x", &[], 7).kind, "failed");
        assert!(e.open().is_empty() && e.act.ended == vec![7] && e.undo_all(8, "stop").is_empty());
        // a failed journal write ends nothing
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        e.set_sink(Box::new(|_| Err("disk full".into())));
        assert_eq!(e.end("hold-memory", &sh, "x", &[], 7).kind, "failed");
        assert!(e.act.ended.is_empty());
    }
    /// rtgate-1 blocker 1: a name added to config `readonly` AFTER a live change applies to new
    /// changes only; it never cancels the undo (hold release, stop, replay) of that change.
    #[test]
    fn readonly_added_later_never_strands_an_undo() {
        let job = Target { pid: 500, exe: "node.exe".into(), same_user: true, own_job: true, writable: true, created: 5, ..Default::default() };
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        let x = e.act(Mode::Live, "hold", &job, Action::Suspend, "game running", &[], 1);
        assert_eq!(x.kind, "live");
        // the owner or the LLM now marks node.exe read-only: a NEW change is denied...
        let ro = vec!["node.exe".to_string()];
        assert_eq!(e.act(Mode::Live, "hold", &job, Action::Suspend, "again", &ro, 2).kind, "denied");
        // ...but the quiet-window release still resumes the job it suspended
        let r = e.undo_where(3, "quiet window passed", |x| x.feature == "hold");
        assert_eq!(r.iter().map(|x| x.kind.as_str()).collect::<Vec<_>>(), vec!["undo"]);
        assert_eq!(e.act.undone, vec![(500, Action::Suspend, "before-1".to_string())]);
        assert!(e.open().is_empty());
        // crash before the release: replay resumes it too
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        e.act(Mode::Live, "hold", &job, Action::Suspend, "game running", &[], 1);
        let journal = e.drain();
        let mut e2 = Enforcer::new(FakeActuator::default(), 100);
        let r = e2.replay(&journal, 9);
        assert_eq!(r.iter().map(|x| x.kind.as_str()).collect::<Vec<_>>(), vec!["undo"]);
        assert_eq!(e2.act.undone, vec![(500, Action::Suspend, "before-1".to_string())]);
    }
    /// PROBE rt-2/rt-3: journal rows an OLDER binary applied to an exe that this binary's built-in
    /// anti-cheat list names. Real durable journal (append_durable / Store::read_all) and real
    /// replay; FakeActuator as the OS. Decision 3: no write, so no restore. No data lost: both
    /// applied rows and a `dropped` row naming why stay on disk. The Suspend is reported as
    /// stranded (the process stays suspended). Control: an unlisted exe is restored.
    /// Run: cargo test --lib probe_replay_newly_listed -- --nocapture
    #[test]
    fn probe_replay_newly_listed() {
        use crate::storage::{append_durable, Store};
        use std::collections::HashMap;
        let run = |label: &str, exe: &str| {
            let dir = crate::util::test_dir(&format!("probe-newly-listed-{label}"));
            let row = |id: u64, pid: u32, action: Action, created: u64| Entry {
                id, ts: 1_797_700_000, kind: "live".into(), feature: "hold".into(), pid, exe: exe.into(), action,
                reason: "applied by the older binary".into(), before: "0x20".into(), undo_of: None, created,
            };
            for r in [row(1, 700, Action::Priority(crate::safety::Priority::BelowNormal), 111), row(2, 701, Action::Suspend, 222)] {
                append_durable(&dir, "journal", r.ts, &r).unwrap();
            }
            let journal: Vec<Entry> = Store::new(&dir, 30, u64::MAX).read_all("journal").iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
            let procs: HashMap<u32, (String, u64)> = [(700, (exe.to_string(), 111)), (701, (exe.to_string(), 222))].into_iter().collect();
            let mut enf = Enforcer::new(FakeActuator { procs: Some(procs), ..Default::default() }, 3);
            let d2 = dir.clone();
            enf.j.sink = Some(Box::new(move |e: &Entry| append_durable(&d2, "journal", e.ts, e).map_err(|x| x.to_string())));
            let out = enf.replay(&journal, 1_797_700_100);
            let disk: Vec<Entry> = Store::new(&dir, 30, u64::MAX).read_all("journal").iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
            for e in &disk {
                println!("{label}: disk id={} kind={} exe={} action={:?} undo_of={:?} reason={}", e.id, e.kind, e.exe, e.action, e.undo_of, e.reason);
            }
            let stranded: Vec<u32> = stranded_suspends(&out).iter().map(|e| e.pid).collect();
            println!("{label}: replay kinds={:?} restores_written={} stranded_suspends={stranded:?}", out.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), enf.act.undone.len());
            (out.iter().map(|e| e.kind.clone()).collect::<Vec<_>>(), enf.act.undone.len(), disk, stranded)
        };
        let listed = "vgc.exe";
        assert!(crate::safety::ANTI_CHEAT.contains(&listed));
        let (kinds, writes, disk, stranded) = run("listed", listed);
        assert_eq!(writes, 0, "decision 3: no write-access open on an anti-cheat-listed process");
        assert_eq!(kinds, vec!["dropped", "dropped"]);
        for id in [1u64, 2] {
            assert!(disk.iter().any(|e| e.id == id && e.kind == "live"), "applied row {id} lost");
            let d = disk.iter().find(|e| e.undo_of == Some(id)).unwrap_or_else(|| panic!("no record of why row {id} was not undone"));
            assert!(d.kind == "dropped" && d.reason.contains("read-only") && d.reason.contains(listed), "{}", d.reason);
        }
        assert_eq!(stranded, vec![701], "the Suspend left in place is reported (the priority row is not a freeze)");
        let (kinds, writes, _, stranded) = run("control", "game.exe");
        assert_eq!((kinds, writes, stranded), (vec!["undo".to_string(), "undo".to_string()], 2, vec![]));
    }
    #[test]
    fn live_applies_journals_and_undoes() {
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        e.act(Mode::Live, "rules", &t(100), Action::Priority(Priority::AboveNormal), "r", &[], 1);
        e.act(Mode::Live, "restraint", &t(200), Action::Restrain(Restraint::Light), "busy", &[], 2);
        assert_eq!(e.act.applied.len(), 2);
        let u = e.undo_last_pid(200, 3, "felt worse").unwrap();
        assert_eq!((u.kind.as_str(), u.undo_of), ("undo", Some(2)));
        assert_eq!(e.open().len(), 1);
        let journal = e.drain();
        // engine crash: a new enforcer replays the journal and undoes what is still open
        let mut e2 = Enforcer::new(FakeActuator::default(), 100);
        let undone = e2.replay(&journal, 9);
        assert_eq!(undone.len(), 1);
        assert_eq!(e2.act.undone[0].0, 100);
        let mut f = Enforcer::new(FakeActuator { fail: true, ..Default::default() }, 1);
        assert_eq!(f.act(Mode::Live, "rules", &t(5), Action::Priority(Priority::High), "r", &[], 1).kind, "failed");
    }

    #[test]
    fn live_change_is_journaled_durably_before_it_is_applied() {
        use std::{cell::RefCell, rc::Rc};
        // the journal write fails: nothing is applied, nothing stays open
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        e.j.sink = Some(Box::new(|_x: &Entry| Err("disk full".to_string())));
        let x = e.act(Mode::Live, "rules", &t(100), Action::Priority(Priority::High), "r", &[], 1);
        assert_eq!(x.kind, "failed");
        assert!(e.act.applied.is_empty(), "no change without its journal row on disk");
        assert!(e.open().is_empty());
        // the journal write succeeds: the live row (with its before) reaches the sink, then the change
        let log: Rc<RefCell<Vec<Entry>>> = Default::default();
        let l2 = log.clone();
        let mut ok = Enforcer::new(FakeActuator::default(), 1);
        ok.j.sink = Some(Box::new(move |x: &Entry| {
            l2.borrow_mut().push(x.clone());
            Ok(())
        }));
        let x = ok.act(Mode::Live, "rules", &t(100), Action::Priority(Priority::High), "r", &[], 1);
        assert_eq!(x.kind, "live");
        assert_eq!(ok.act.applied.len(), 1);
        let rows = log.borrow();
        assert_eq!((rows[0].kind.as_str(), rows[0].before.as_str()), ("live", "before-1"));
        // the undo row is journaled too, as it is made
        drop(rows);
        ok.undo_all(2, "stop");
        assert_eq!(log.borrow().last().unwrap().kind, "undo");
    }

    #[test]
    fn replay_and_undo_check_process_identity() {
        use std::collections::HashMap;
        let mut src = Enforcer::new(FakeActuator::default(), 1);
        let mut tg = t(100);
        tg.created = 555;
        src.act(Mode::Live, "rules", &tg, Action::Priority(Priority::High), "r", &[], 1);
        let journal = src.drain();
        let with = |exe: &str, created: u64| FakeActuator { procs: Some(HashMap::from([(100u32, (exe.to_string(), created))])), ..Default::default() };
        // pid 100 now belongs to another exe: no write
        let mut e = Enforcer::new(with("oldgame.exe", 555), 100);
        let out = e.replay(&journal, 9);
        assert!(e.act.undone.is_empty());
        assert_eq!(out[0].kind, "dropped");
        assert_eq!(out[0].undo_of, Some(journal.iter().find(|x| x.kind == "live").unwrap().id));
        // same exe, other creation time (pid reused by a new instance): no write
        let mut e = Enforcer::new(with("app.exe", 999), 100);
        e.replay(&journal, 9);
        assert!(e.act.undone.is_empty());
        // the process is gone: no write
        let mut e = Enforcer::new(FakeActuator { procs: Some(HashMap::new()), ..Default::default() }, 100);
        e.replay(&journal, 9);
        assert!(e.act.undone.is_empty());
        // same identity: undone
        let mut e = Enforcer::new(with("APP.EXE", 555), 100);
        assert_eq!(e.replay(&journal, 9)[0].kind, "undo");
        assert_eq!(e.act.undone.len(), 1);
        // undo_all (stop, update) checks it too
        let mut live = Enforcer::new(with("app.exe", 555), 1);
        assert_eq!(live.act(Mode::Live, "rules", &tg, Action::Priority(Priority::High), "r", &[], 1).kind, "live");
        live.act.procs = Some(HashMap::from([(100u32, ("other.exe".to_string(), 555u64))]));
        assert_eq!(live.undo_all(2, "engine stopped")[0].kind, "dropped");
        assert!(live.act.undone.is_empty());
        // an anti-cheat entry in a journal is never opened for write
        let mut ac = Entry { exe: "EasyAntiCheat.exe".into(), ..journal.iter().find(|x| x.kind == "live").unwrap().clone() };
        ac.id = 4242;
        let mut e = Enforcer::new(FakeActuator::default(), 5000);
        assert_eq!(e.replay(&[ac], 9)[0].kind, "dropped");
        assert!(e.act.undone.is_empty());
    }

    /// a journal row WITHOUT `created` (the shape the round-1 binary wrote) cannot
    /// be verified: replay drops it as `unrestorable` with the manual fix, never opens or writes,
    /// and the view's "could not undo" list names it. A row with `created` is still undone.
    #[test]
    fn refused_undo_is_listed_never_closed_silently() {
        // the undo of a live change is refused (the anti-cheat guard saw the process
        // become a game): the change stays applied, so the row is `unrestorable` with the manual
        // fix and listed, never a plain `undo`
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        e.act(Mode::Live, "rules", &t(300), Action::Priority(Priority::BelowNormal), "rule", &[], 1);
        e.act.fail_undo = true;
        let out = e.undo_all(2, "engine stopped");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, UNRESTORABLE, "{:?}", out[0]);
        assert_eq!(out[0].undo_of, Some(1));
        assert!(out[0].reason.contains("undo failed") && out[0].reason.contains("Task Manager"), "{}", out[0].reason);
        assert_eq!(could_not_undo(&out).len(), 1, "listed in the view and status");
    }

    #[test]
    fn row_without_created_is_unrestorable_never_written() {
        let old = r#"{"id":7,"ts":1797700000,"kind":"live","feature":"rules","pid":4321,"exe":"game.exe","action":{"priority":"high"},"reason":"rule game.exe","before":"0x20"}"#;
        let row: Entry = serde_json::from_str(old).unwrap();
        assert_eq!(row.created, 0, "fixture is the round-1 shape: no created field");
        let mut ok = row.clone();
        ok.id = 8;
        ok.pid = 4322;
        ok.created = 99;
        let mut e = Enforcer::new(FakeActuator::default(), 100);
        let out = e.replay(&[row, ok], 9);
        let kinds: Vec<(u64, &str)> = out.iter().map(|x| (x.undo_of.unwrap(), x.kind.as_str())).collect();
        assert!(kinds.contains(&(7, UNRESTORABLE)) && kinds.contains(&(8, "undo")), "{kinds:?}");
        assert_eq!(e.act.undone.iter().map(|u| u.0).collect::<Vec<_>>(), vec![4322], "no write for the unverifiable row");
        assert!(!e.act.verified.iter().any(|v| v.0 == 4321), "the unverifiable row is never even opened");
        let listed = could_not_undo(&out);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].reason.contains("cannot be sure") && listed[0].reason.contains("restart") && !listed[0].reason.contains("0x"), "{}", listed[0].reason);
        // a closed row is never replayed again
        let mut journal: Vec<Entry> = vec![serde_json::from_str(old).unwrap()];
        journal.extend(out);
        let mut e2 = Enforcer::new(FakeActuator::default(), 200);
        assert!(e2.replay(&journal, 10).is_empty());
    }

    /// the identity an undo or change is meant for travels INTO the actuator call
    /// that writes (verified there, on its handle); a mismatch found there drops the row.
    #[test]
    fn identity_travels_into_the_writing_call() {
        use std::collections::HashMap;
        let mut tg = t(100);
        tg.created = 555;
        let procs = HashMap::from([(100u32, ("app.exe".to_string(), 555u64))]);
        let mut e = Enforcer::new(FakeActuator { procs: Some(procs.clone()), ..Default::default() }, 1);
        assert_eq!(e.act(Mode::Live, "rules", &tg, Action::Priority(Priority::High), "r", &[], 1).kind, "live");
        // the pid is reused between the change and its undo: the undo call itself refuses
        e.act.procs = Some(HashMap::from([(100u32, ("app.exe".to_string(), 777u64))]));
        let out = e.undo_all(2, "stop");
        assert_eq!(out[0].kind, "dropped");
        assert!(e.act.undone.is_empty());
        assert_eq!(e.act.verified, vec![(100, "app.exe".to_string(), 555), (100, "app.exe".to_string(), 555)]);
        // a change on a pid that is no longer the target: no journal row, nothing applied
        let mut e = Enforcer::new(FakeActuator { procs: Some(HashMap::from([(100u32, ("other.exe".to_string(), 555u64))])), ..Default::default() }, 1);
        let x = e.act(Mode::Live, "rules", &tg, Action::Priority(Priority::High), "r", &[], 1);
        assert_eq!((x.kind.as_str(), x.undo_of), ("failed", None));
        assert!(e.act.applied.is_empty() && e.open().is_empty());
        assert!(!e.drain().iter().any(|r| r.kind == "live"));
    }

    #[test]
    fn rows_of_exited_processes_close_without_a_write() {
        let mut e = Enforcer::new(FakeActuator::default(), 1);
        let a = e.act(Mode::Live, "rules", &t(100), Action::Priority(crate::safety::Priority::Idle), "rule", &[], 5);
        let b = e.act(Mode::Live, "rules", &t(101), Action::Priority(crate::safety::Priority::Idle), "rule", &[], 5);
        let c = e.act(Mode::Live, "rules", &t(102), Action::Priority(crate::safety::Priority::Idle), "rule", &[], 5);
        // 100 runs on (same creation time), 101 exited, 102 is now another process (pid reused)
        // a failed or empty process query (unknown for every pid) closes nothing
        assert!(e.close_exited(8, |_| None).is_empty());
        assert_eq!(e.open().len(), 3, "unknown never counts as gone");
        let out = e.close_exited(9, |pid| match pid { 100 => Some(1100), 102 => Some(7), _ => Some(0) });
        assert_eq!(out.iter().map(|x| (x.kind.as_str(), x.undo_of)).collect::<Vec<_>>(), vec![("dropped", Some(b.id)), ("dropped", Some(c.id))]);
        assert_eq!(e.open().iter().map(|x| x.id).collect::<Vec<_>>(), vec![a.id]);
        assert!(e.act.undone.is_empty(), "no write for a process that is gone");
    }

    #[test]
    fn manual_fix_speaks_task_manager_words_not_hex() {
        let e = Entry { id: 1, ts: 0, kind: "live".into(), feature: "rules".into(), pid: 9, exe: "ping.exe".into(), action: Action::Priority(crate::safety::Priority::Idle), reason: String::new(), before: "0x20".into(), undo_of: None, created: 1 };
        assert_eq!(manual_fix(&e), "restart ping.exe (its priority resets), or set it back to Normal in Task Manager");
        let r = Entry { action: Action::Restrain(Restraint::Light), before: "0x4000,2".into(), ..e.clone() };
        assert!(manual_fix(&r).contains("back to Below normal"), "{}", manual_fix(&r));
        let u = Entry { before: String::new(), ..e };
        assert!(!manual_fix(&u).contains("0x") && !manual_fix(&u).contains("unknown"));
    }

    #[test]
    fn day_one_modes_and_the_health_report() {
        let mut c = Config::default();
        // first run: no stored day, nothing measured
        let mut ev = Evidence::default();
        assert_eq!(mode_for(Feature::Rules, &c, &ev), Mode::Live, "rules act from the first run");
        assert_eq!(mode_for(Feature::Power, &c, &ev), Mode::Live, "the power plan acts from the first run");
        assert_eq!(mode_for(Feature::Hold, &c, &ev), Mode::Live, "the game hold acts from the first run (on by default)");
        assert_eq!(mode_for(Feature::Learner, &c, &ev), Mode::Live, "the learner acts from the first run");
        assert_eq!(mode_for(Feature::Restraint, &c, &ev), Mode::Live, "background calming acts from the first run");
        assert_eq!(promotion_conditions(&c, &ev).iter().filter(|x| x.met).count(), 0, "the report lists all four unmet");
        ev.learning_off = true;
        assert_eq!(mode_for(Feature::Learner, &c, &ev), Mode::Shadow, "learning off stops it");
        c.learner.enabled = false;
        ev.learning_off = false;
        assert_eq!(mode_for(Feature::Learner, &c, &ev), Mode::Shadow);
        c.hold.enabled = false;
        assert_eq!(mode_for(Feature::Hold, &c, &ev), Mode::Shadow);
        // no part waits on the health report: each unmet check alone, and all of them met
        let ev = Evidence { baseline_days: 7.5, within_budget: true, sessions: 1, presentmon_rows: 1, ..Default::default() };
        let c = Config::default();
        for (k, mut e) in [("all met", ev.clone()), ("days", ev.clone()), ("budget", ev.clone()), ("games none", ev.clone()), ("games disagree", ev.clone()), ("presentmon", ev.clone())] {
            match k {
                "days" => e.baseline_days = 0.0,
                "budget" => e.within_budget = false,
                "games none" => e.sessions = 0,
                "games disagree" => e.sessions_disagree = 1,
                "presentmon" => e.presentmon_rows = 0,
                _ => {}
            }
            assert_eq!(promotion_ready(&c, &e), k == "all met", "{k}: the report itself still tells met from unmet");
            for f in [Feature::Rules, Feature::Restraint, Feature::Power, Feature::Hold, Feature::Learner] {
                assert_eq!(mode_for(f, &c, &e), Mode::Live, "{k}: {f:?} acts whatever the report says");
            }
        }
        // background calming stops only by its own switch
        let mut c = Config::default();
        c.restraint.enabled = false;
        assert_eq!(mode_for(Feature::Restraint, &c, &ev), Mode::Shadow);
    }
}
