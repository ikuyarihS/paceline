//! The Overview: the orbit (src/app/window/orbit.rs) with what it says beside it, and eight tiles, in one of three layouts (choice.rs). A tile opens what the page
//! listed before (overview.rs, busy.rs, care.rs, rules.rs) in its place; Back returns. Pressing a program shows what can be
//! done with it, and pulling it to another ring sets its rule (rules.rs `plan`). The last 24 hours are behind the tile "Last hour".
use super::super::blocks::{self, Kind, Level};
use super::super::charts::Sensor;
use super::super::choice::{Page, Tile};
use super::super::history::{helps, hour_at, hours_from, lasts};
use super::super::ring::{Act, Dial, Outer, Ring};
use super::super::water;
use super::super::orbit::{self, glyph_of, short_name, Glyph, Hour, Model, Mood, Prog, NORMAL, PAUSED, SLOWED};
use super::super::procs::Group;
use super::*;
use crate::base::{f, s};
use paceline::pressure::{only_waited, past, Episode};
use std::collections::BTreeMap;

pub const LOAD: usize = 0;
pub const MEMORY: usize = 1;
pub const FULL: usize = 2;
pub const JOBS: usize = 3;
pub const CHANGED: usize = 4;
pub const NEEDS: usize = 5;
pub const PARTS: usize = 6;
pub const EXPLORER: usize = 7;
/// What each tile opens: its heading, and one line under it.
pub const SHEETS: [(&str, &str); 8] = [
    ("How busy your PC is", "Over time, by program, by core."),
    ("Memory", "What holds it now, and what grows."),
    ("When your PC choked", "What filled it or kept programs waiting, what Paceline did, and what waits now."),
    ("Your background jobs", "They wait first when the PC is full or a game runs."),
    ("What is changed now", "Each change goes back when Paceline turns off or the program closes."),
    ("What needs you", "Only what Paceline cannot do by itself."),
    ("Rules and parts", "What each part of Paceline does now, your goals, and what it costs."),
    ("Taskbar and folder windows", "A restart of Explorer helps when they are slow."),
];
/// The orbit and the column beside it stand under each other below this width.
const BESIDE: f32 = 860.0;
const SIDE: f32 = 336.0;
/// The widest the first page gets.
pub const MOST: f32 = 1840.0;
/// The picture of the programs is never less high than this: then the page scrolls.
const SEA: f32 = 140.0;
/// The height of the control under the orbit.
const PICK: f32 = 38.0;

pub fn page(a: &App, used: f32) -> Node {
    match a.l.sheet {
        Some(i) => sheet(a, i.min(SHEETS.len() - 1)),
        None => orbit_page(a, used),
    }
}
pub fn open(a: &mut App, i: usize) {
    a.l.sheet = Some(i);
    a.l.explorer_ask = false;
    a.top();
}
pub fn close(a: &mut App) {
    if a.l.sheet.take().is_some() {
        a.l.explorer_ask = false;
        a.top();
    }
}
/// What a tile opens: all of what the page said and could do before.
fn sheet(a: &App, i: usize) -> Node {
    let st = status(a);
    // what a click did takes the place of the line under the heading: nothing below it moves
    let said = !a.l.ov_say.is_empty() && a.l.said.is_some_and(|t| t.elapsed() < SAID);
    let line = if said { text(a.l.ov_say.clone(), SM, C::T1).live().tip(&a.l.ov_say) } else { text(SHEETS[i].1, SM, C::T2) };
    let head = row(SP4, vec![col(vec![text(SHEETS[i].0, LG, C::T1).strong().head(1), if said && i == LOAD { line.one() } else { line }.min(if i == LOAD { measure(&a.g, "X", SM, false).1 } else { 0.0 })]).star().mid(), secondary("sheet-close", "Back", close).name("Back to the Overview").mid()]);
    let mut v = vec![head];
    let (none, small) = (v.len(), |t: &str| card("", vec![text(t, MD, C::T1)]));
    match i {
        LOAD => v.push(busy::page(a)),
        MEMORY => {
            v.push(card("Memory in use", busy::memory(a)));
            v.extend(care::ram_card(a, st));
        }
        FULL => {
            v.extend(overview::choke(a, st));
            v.extend(overview::paused(a, st));
            v.extend(overview::stuck_card(a, st));
            if v.len() == none {
                v.push(small(if alive(a) { "What happened today is not read yet." } else { "This shows while Paceline runs." }));
            }
        }
        JOBS => {
            v.extend(care::jobs_card(a, st));
            v.extend(overview::paused(a, st));
            if v.len() == none {
                v.push(small(if st["job_list"].is_object() { "No background job runs now." } else if alive(a) { "Your jobs are not read now." } else { "Your jobs show here while Paceline runs." }));
            }
        }
        CHANGED => v.extend([overview::impacted(a), overview::day_card(a)]),
        NEEDS => v.extend([card("Needs your action", vec![overview::items(overview::actions(a), true)]), card("Needs your attention", vec![overview::items(overview::notes(a), false)])]),
        PARTS => {
            let (acts, notes) = (overview::actions(a), overview::notes(a));
            v.extend([overview::hero(a, &acts, &notes), rules::overview_card(a), overview::doing(a, st), overview::health(a), overview::legend()]);
        }
        EXPLORER => v.push(overview::explorer(a)),
        _ => {}
    }
    colg(SP4, v)
}

// ---------- what the readings say ----------

/// The programs Paceline (or a rule of yours) slowed or paused: how many processes of each. (What counts is `kind_of`'s to say,
/// here and in the tile "Programs": one program never has two states on the page.)
fn held(a: &App) -> BTreeMap<String, (usize, usize)> {
    let mut m: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for r in overview::open_now(a) {
        let (slow, still) = match kind_of(&r.feature, &r.action) { Some(Kind::Paused) => (0, 1), Some(Kind::Slowed) => (1, 0), _ => continue };
        let e = m.entry(r.who.to_string()).or_default();
        *e = (e.0 + slow * r.n as usize, e.1 + still * r.n as usize);
    }
    for g in overview::paused_groups(status(a)) {
        for (k, n) in g["apps"].as_object().into_iter().flatten() {
            let e = m.entry(k.to_lowercase()).or_default();
            e.1 = e.1.max(f(n) as usize);
        }
    }
    m
}
/// The ring a program is on now.
pub fn ring_now(a: &App, exe: &str) -> usize {
    ring_in(a, &held(a), exe)
}
fn ring_in(a: &App, held: &BTreeMap<String, (usize, usize)>, exe: &str) -> usize {
    match held.get(&exe.to_lowercase()) {
        Some((slow, still)) if still >= slow => PAUSED,
        Some(_) => SLOWED,
        None if rules::slows(a, exe) => SLOWED,
        None => NORMAL,
    }
}
/// The logical processors the slowed programs were given, and those programs. Empty: they may run anywhere.
pub fn kept(a: &App, n: usize) -> (Vec<bool>, Vec<String>) {
    let (mut ids, mut who): (Vec<u32>, Vec<String>) = Default::default();
    for r in overview::open_now(a).iter().filter(|r| matches!(&*r.feature, "calm" | "restraint")) {
        let l = list(&r.action["cpu_sets"]);
        if !l.is_empty() && !who.contains(&short_name(&r.exe)) {
            who.push(short_name(&r.exe));
        }
        ids.extend(l.iter().map(|x| f(x) as u32));
    }
    // (a picture is drawn from a saved PC: Windows numbers its processors from 256 on)
    let v = if ids.is_empty() { vec![] } else if a.headless { (0..n).map(|i| ids.contains(&(256 + i as u32))).collect() } else { super::super::procs::of_sets(&ids, n) };
    // all of them is no choice, none of them is not known
    if v.iter().all(|x| *x) || !v.iter().any(|x| *x) { (vec![], vec![]) } else { (v, who) }
}
/// The overload on record, or None: it is over only after it was quiet for a while, so what was full can be fine by now.
/// What is full at this moment is `Pressing`.
fn full_now(st: &Value) -> Option<&Value> {
    Some(&st["choke"]["now"]).filter(|c| c.is_object())
}
/// An overload as the engine tells it.
fn episode(v: &Value) -> Episode {
    let mut e = Episode::default();
    (e.ts, e.end) = (ts(v) as u64, num(&v["end"]).unwrap_or(ts(v)) as u64);
    (e.kinds, e.words, e.calmed) = (names(&v["kinds"]), s(&v["words"]).into(), names(&v["calmed"]));
    (e.paused, e.already) = (f(&v["paused"]) as u32, yes(&v["already"]));
    (e.late_before, e.late_after) = (num(&v["late_before"]), num(&v["late_after"]));
    e
}
/// The overload that runs, and the engine's last ones: the store has them only a while later.
fn news(a: &App) -> (Option<Episode>, Vec<Episode>) {
    let st = status(a);
    (full_now(st).map(episode), list(&st["choke"]["past"]).iter().map(episode).filter(|e| !e.game()).collect())
}
/// The last 24 hours by hour, with what the store does not have yet. Every count of them and every "never" goes by this one.
fn day(a: &App) -> [Hour; 24] {
    let (mut d, from) = (a.d.day, hours_from(a.time()));
    let (now, past) = news(a);
    let old = past.iter().filter(|e| lasts(e, from) && now.as_ref().is_none_or(|n| n.ts != e.ts));
    for e in old.chain(&now) {
        let h = &mut d[hour_at(e, from)];
        // (counted as it was when it was written)
        if let Some(was) = a.d.full.iter().find(|x| x.ts == e.ts && lasts(x, from)) {
            let n = if only_waited(&was.kinds, &was.words) { &mut h.waited } else { &mut h.full };
            *n = n.saturating_sub(1);
            h.helped = h.helped.saturating_sub(helps(was) as u32);
        }
        let waited = only_waited(&e.kinds, &e.words) as u32;
        (h.seen, h.full, h.waited, h.helped) = (true, h.full + 1 - waited, h.waited + waited, h.helped + helps(e) as u32);
    }
    d
}
/// What fills the PC at the moment of one reading. The state's word, its sentence and the colour of the CPU's number all come
/// from here, with the very number that stands beside them: the record of an overload (`choke.now`) has the most that was read
/// since it began, and lasts on while the PC recovers.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Pressing {
    pub cpu: bool,
    /// programs wait for a CPU that is not full by its number (its small cores are)
    pub waits: bool,
    pub disk: bool,
    pub memory: bool,
}
impl Pressing {
    /// The one answer for every page: by the one reading of the CPU (`load_now`).
    pub fn now(a: &App) -> Pressing {
        let st = status(a);
        if a.d.on && st["modes"].is_object() { Pressing::of(st, load_now(a)) } else { Default::default() }
    }
    /// `cpu`: the CPU's number that is shown.
    fn of(st: &Value, cpu: Option<f64>) -> Pressing {
        let c = &st["choke"];
        let Some(rec) = full_now(st) else { return Default::default() };
        let on = names(if c["active"].is_array() { &c["active"] } else { &rec["kinds"] });
        // (an engine from before this part names only what is on record)
        let now = if c["pressing"].is_array() { names(&c["pressing"]) } else { on.clone() };
        let has = |l: &[String], k: &str| l.iter().any(|x| x == k);
        let full = has(&on, "cpu") && cpu.is_some_and(|v| v.round_ties_even() >= num(&c["full_at"]).unwrap_or(charts::MAXED));
        Pressing { cpu: full, waits: !full && has(&now, "waits"), disk: has(&now, "disk"), memory: has(&now, "memory") }
    }
    pub fn any(self) -> bool {
        self != Pressing::default()
    }
    /// In words, with the numbers of the same reading.
    fn words(self, c: &Value, cpu: Option<f64>, late: Option<f64>) -> String {
        let mut v = Vec::new();
        if let Some(cpu) = cpu.filter(|_| self.cpu) {
            v.push(format!("the CPU is full ({cpu:.0}%)")); // plain: in a sentence, the number beside it has the colour
        }
        if self.waits {
            let of = cpu.map_or(String::new(), |c| format!(" ({c:.0}% of it in use)")); // plain: as above
            v.push(format!("programs wait{} for the CPU{of}", late.map_or(String::new(), |l| format!(" {}", ms(l)))));
        }
        if self.disk {
            v.push(format!("the disk is stuck{}", num(&c["disk_queue"]).map_or(String::new(), |q| format!(" ({} waiting)", count2(q as usize, "request", "requests")))));
        }
        if self.memory {
            v.push(format!("memory ran out{}", num(&c["free_mb"]).map_or(String::new(), |m| format!(" ({} free, {} pages a second read back from disk)", gb(m), many_of(num(&c["pageins"]).unwrap_or(0.0) as usize)))));
        }
        v.join(", ")
    }
}
/// The number of the help that runs now: another one is another help. 0 = none.
fn help_now(st: &Value) -> u64 {
    match full_now(st) {
        Some(c) if !list(&c["calmed"]).is_empty() || f(&c["paused"]) > 0.0 => f(&c["ts"]) as u64,
        None if !list(&st["choke"]["for_game"]).is_empty() => 1,
        _ => 0,
    }
}
fn mood(a: &App) -> Mood {
    let st = status(a);
    if !a.d.on {
        Mood::Off
    } else if !st["modes"].is_object() {
        Mood::Down
    } else if Pressing::now(a).any() {
        Mood::Full
    } else if f(&st["choke"]["held"]) > 0.0 || !list(&st["choke"]["for_game"]).is_empty() || !overview::paused_groups(st).is_empty() {
        Mood::Helped
    } else {
        Mood::Calm
    }
}
/// Who is in the middle: the game, else the program in front.
fn front(st: &Value) -> &str {
    if s(&st["game"]).is_empty() { s(&st["foreground"]) } else { s(&st["game"]) }
}
/// The CPU's number of this moment, the only one that any page shows, names or colours: the engine's newest sample. Without one
/// it is the window's own count of the programs, which is taken on the first page only and is old on the others.
pub fn load_now(a: &App) -> Option<f64> {
    num(&status(a)["cpu_total"]).or((a.page == super::super::OVERVIEW && a.d.procs.cores > 0).then_some(a.d.procs.total_pct))
}
/// Each core's load of this moment, in the same way: what the orbit's ring of cores shows.
pub fn cores_now(a: &App) -> Vec<f32> {
    if a.d.cores.is_empty() { a.d.procs.core_pct.iter().map(|c| *c as f32).collect() } else { a.d.cores.clone() }
}

/// What stands around the orbit: only what was chosen is worked out.
fn outer(a: &App) -> Outer {
    let st = status(a);
    let (busy, full) = (charts::LOAD.get().1, charts::RAM.get().1);
    let disk = a.d.disk;
    match a.l.ring {
        Ring::Nothing => Outer { ring: Ring::Nothing, ..Default::default() },
        Ring::Gauges => Outer { ring: Ring::Gauges, dials: vec![Dial::percent("Graphics", num(&st["gpu"]), busy), Dial::heat("Graphics heat", charts::Sensor::Gpu, num(&st["temp_gpu"])), Dial::heat("CPU heat", charts::Sensor::Cpu, num(&st["temp_cpu"])), Dial::percent("Disk", disk, busy)], ..Default::default() },
        Ring::Fullest => {
            let l = [("CPU", load_now(a), busy), ("Memory", num(&st["ram"]["pct"]), full), ("Graphics", num(&st["gpu"]), busy), ("Disk", disk, busy)];
            // the one that is on show stays until another one is clearly fuller: two alike ones do not take turns
            let was = a.scene.borrow().fullest();
            let most = l.iter().filter_map(|x| Some((x.1? + if was.as_deref().is_some_and(|w| w.starts_with(x.0)) { 5.0 } else { 0.0 }, x))).max_by(|x, y| x.0.total_cmp(&y.0));
            let mut d = most.map_or(Dial::percent("Nothing is read now", None, 0), |(_, x)| Dial::percent(x.0, x.1, x.2));
            if d.value.is_some() {
                // (full, and its colour, by the rule that the state and the tiles go by)
                let full = match &*d.name {
                    "CPU" => {
                        d.role = cpu_ink(a);
                        cpu_full(a)
                    }
                    "Memory" => {
                        d.role = memory_ink(num(&st["ram"]["pct"]));
                        d.role == C::Bad
                    }
                    _ => d.value >= Some(0.9),
                };
                // (a disk is never full of work in these words: they would say that it has no room left)
                d.name += if d.name == "Disk" { " is busiest" } else if full { " is full" } else { " is fullest" };
            }
            Outer { ring: Ring::Fullest, dials: vec![d], ..Default::default() }
        }
        Ring::Actions => Outer { ring: Ring::Actions, acts: acts(a), ..Default::default() },
    }
}
/// The last things Paceline did to programs, the newest first: what it did to many processes at once is one of them.
fn acts(a: &App) -> Vec<Act> {
    let now = a.time();
    let mut rows: Vec<_> = a.d.ov.rows.iter().filter(|r| r.pid != 0 && matches!(&*r.kind, "live" | "undo") && kind_of(&r.feature, &r.action).is_some()).collect();
    rows.sort_by(|x, y| y.ts.total_cmp(&x.ts).then(y.id.cmp(&x.id)));
    let mut v: Vec<Act> = Vec::new();
    for r in rows {
        let back = &*r.kind == "undo";
        let kind = if back { Kind::Left } else { kind_of(&r.feature, &r.action).unwrap_or_default() };
        let what = kind.word();
        // (the same thing done to its other processes within a minute)
        if v.iter().any(|x| x.exe == *r.who && x.what == what && (x.ts - r.ts).abs() < 60.0) {
            continue;
        }
        if v.len() == super::super::ring::ACTS {
            break;
        }
        let gone = (now - r.ts).max(0.0);
        let when = if gone < 60.0 { "now".into() } else if gone < 3600.0 { format!("{:.0} min", (gone / 60.0).floor()) } else { format!("{:.0} h", (gone / 3600.0).floor()) };
        let why = if back { format!("Its change was taken back: {}", past(&plain_why(&r.feature, &r.reason))) } else { format!("{}: {}", cap(&did(&r.action)), past(&plain_why(&r.feature, &r.reason))) };
        v.push(Act { exe: r.who.to_string(), ts: r.ts, name: short_name(&r.exe), what: what.into(), when, kind, why });
    }
    v
}

/// What the orbit shows, for an orbit in the box `r`.
pub fn model(a: &App, r: R) -> Model {
    let (st, p) = (status(a), &a.d.procs);
    let mood = mood(a);
    let mut m = Model { mood, chosen: a.l.sel.clone(), ..Default::default() };
    let games = busy::game_names(a);
    let who = front(st);
    (m.who, m.glyph) = match mood {
        Mood::Off => ("Off".into(), Glyph::Off),
        Mood::Down => (if a.d.tried && !a.d.up { "Not running" } else { "Starting" }.into(), Glyph::Off),
        _ if who.is_empty() => ("Desktop".into(), Glyph::Window),
        _ => (short_name(who), glyph_of(who, if s(&st["game"]).is_empty() { busy::kind_of_name(a, who) } else { "games" })),
    };
    m.outer = outer(a);
    m.late = num(&st["choke"]["late_ms"]);
    (m.big, m.under) = match m.late {
        Some(v) => (ms(v), "to answer".into()),
        None => ("-".into(), "no reading".into()),
    };
    m.beat = f(&st["ts"]) as u64;
    m.help = if mood == Mood::Helped && help_now(st) == 0 { 2 } else { help_now(st) };
    m.load = (load_now(a).unwrap_or(0.0) / 100.0) as f32;
    m.cores = cores_now(a);
    m.core_of = p.core_of.clone();
    m.kept = kept(a, m.cores.len()).0;
    let held = held(a);
    let all = p.cores.max(1) as f64;
    let mut l: Vec<(f64, &Group, usize)> = p.groups.iter().filter(|g| !g.name.eq_ignore_ascii_case(who) || who.is_empty()).map(|g| {
        let ring = ring_in(a, &held, &g.name);
        let key = g.name.to_lowercase();
        // one that is shown stays until another one clearly uses more: they do not change places all the time
        let stays = a.scene.borrow().shows(&key);
        let kept = key == a.l.sel || a.scene.borrow().drag.as_ref().is_some_and(|d| d.key == key);
        (if kept { 1e9 } else { g.cores * if stays { 1.6 } else { 1.0 } + if ring != NORMAL { 0.02 } else { 0.0 } }, g, ring)
    }).collect();
    l.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.ram_mb.total_cmp(&a.1.ram_mb)));
    if !a.l.sel.is_empty() {
        m.lit = if a.headless { a.l.lit.clone() } else { l.iter().find(|x| x.1.name.eq_ignore_ascii_case(&a.l.sel)).and_then(|x| super::super::procs::may_run_on(&x.1.pids, m.cores.len())) };
    }
    let room = orbit::room(r);
    let rest = |l: &[(f64, &Group, usize)], ring: usize| l.iter().filter(|x| x.2 == ring).count();
    // each ring's small ones are one dot with their number
    let mut k = l.iter().take(room).filter(|x| x.0 >= 0.005).count();
    while k > 0 && k + (0..3).filter(|r| rest(&l[k..], *r) > 0).count() > room {
        k -= 1;
    }
    for (_, g, ring) in &l[..k] {
        m.progs.push(Prog { key: g.name.to_lowercase(), name: short_name(&g.name), glyph: glyph_of(&g.name, &busy::kind_of(g, &games)), ring: *ring, share: (g.cores / all) as f32, more: 0 });
    }
    for ring in 0..3 {
        let n = rest(&l[k..], ring);
        if n > 0 {
            let share = l[k..].iter().filter(|x| x.2 == ring).map(|x| x.1.cores).sum::<f64>() / all;
            m.progs.push(Prog { key: format!("more-{ring}"), name: if n == 1 { "small one" } else { "small ones" }.into(), ring, share: share as f32, more: n, ..Default::default() });
        }
    }
    m
}
/// The colour of the state's word (owner 2027-01-01); the word says the state, the colour only repeats it.
fn word_ink(m: Mood, load: Option<f64>) -> C {
    match m {
        Mood::Off | Mood::Down => C::T2,
        Mood::Full => C::Bad,
        Mood::Helped => C::Acc,
        Mood::Calm => match load {
            None => C::T2,
            Some(v) if charts::load_word(v) == "busy" => C::Warn,
            Some(_) => C::T1,
        },
    }
}
/// The colour of the CPU's number, by the number as shown: blue while it is low, orange from "Busy from", red while the CPU is
/// what is full.
pub fn cpu_ink(a: &App) -> C {
    match load_now(a) {
        None => C::T1,
        Some(_) if cpu_full(a) => C::Bad,
        Some(v) => load_level(v),
    }
}
/// Is the CPU full now, by its number that is shown? Then the number is red and the words say "full", on every page.
pub fn cpu_full(a: &App) -> bool {
    Pressing::now(a).cpu
}
/// How much the CPU, the graphics card or the disk has to do.
fn load_level(v: f64) -> C {
    charts::level_ink(v, charts::LOAD.get().1)
}
/// The same for the memory in use.
fn memory_ink(pct: Option<f64>) -> C {
    pct.map_or(C::T1, charts::ram_ink)
}
/// The state in one or two words, and one line about it.
pub fn words(a: &App, m: &Model) -> (String, String) {
    let st = status(a);
    let two = |x: &str, y: String| (x.to_string(), y);
    let behind = |v: Vec<String>| -> String {
        let n: Vec<String> = v.iter().map(|x| short_name(x)).collect();
        match n.len() {
            0 => String::new(),
            1 | 2 => n.join(" and "),
            // (no number: the page has one count of the slowed ones, `slow_or_still`)
            _ => format!("{}, {} and others", n[0], n[1]),
        }
    };
    // an overload that is on record still, and fills nothing at this moment
    let was = || full_now(st).map_or(String::new(), |c| format!(" {} from {} on, not any more.", if only_waited(&names(&c["kinds"]), s(&c["words"])) { "Programs waited for the CPU" } else { "Your PC was full" }, hm(ts(c))));
    match m.mood {
        Mood::Off => two("Paceline is off", if a.d.up { "It undoes its changes now.".into() } else { overview::left(a).unwrap_or("Nothing on your PC is changed.".into()) }),
        Mood::Down if a.d.tried && !a.d.up => two("Not running", overview::left(a).map_or("Nothing on your PC is watched or changed.".into(), |l| format!("Nothing on your PC is watched. {l}"))),
        Mood::Down => two("Starting", "The first readings come in a few seconds.".into()),
        Mood::Full => {
            let c = full_now(st).unwrap_or(&Value::Null);
            let slowed: Vec<String> = names(&c["calmed"]).iter().map(|x| paceline::pressure::app_name(x).to_string()).collect();
            let load = load_now(a);
            let p = Pressing::now(a);
            let did = if !slowed.is_empty() { format!(" Paceline slowed {}.", behind(slowed)) } else if p.waits { String::new() } else { " Programs wait for their turn.".into() };
            two(if p == (Pressing { waits: true, ..Default::default() }) { "Waiting" } else { "Full" }, format!("{}.{did}", cap(&p.words(&st["choke"], load, m.late))))
        }
        Mood::Helped => {
            let what = slow_or_still(a).map_or("Some programs wait.".into(), |w| w + ".");
            two("Paceline made room", format!("{} goes first. {what}{}", m.who, was()))
        }
        Mood::Calm => {
            let load = load_now(a);
            let busy = load.is_some_and(|v| charts::load_word(v) == "busy");
            // (the numbers of the tile Programs, the program in the middle among them)
            let of = crowd(a).of.map(|l| l.len());
            let (slowed, paused) = (of[Kind::Slowed as usize], of[Kind::Paused as usize]);
            let n = of.iter().sum::<usize>() - slowed - paused;
            let rest: String = [(slowed, "slowed"), (paused, "paused")].iter().filter(|x| x.0 > 0).map(|x| format!(", {} {}", x.0, x.1)).collect();
            // (without an answer time nothing is said about waiting, and without a load not that it is calm)
            let wait = match m.late {
                Some(v) if v >= 15.0 => Some(format!("Programs wait {} for their turn.", ms(v))),
                Some(_) => Some("No running program waits.".into()),
                None => None,
            };
            let run = (n > 0).then(|| format!("{} as they like{rest}.", count2(n, "program runs", "programs run")));
            let said: Vec<String> = wait.into_iter().chain(run).collect();
            two(if load.is_none() { "No reading" } else if busy { "Busy" } else { "Calm" }, if said.is_empty() { "How long programs wait is not read now.".into() } else { said.join(" ") } + &was())
        }
    }
}
/// "2 programs run slowed, 1 paused": the numbers of the tile Programs, wherever the page counts them. None: there is none.
fn slow_or_still(a: &App) -> Option<String> {
    let of = crowd(a).of;
    Some(match (of[Kind::Slowed as usize].len(), of[Kind::Paused as usize].len()) {
        (0, 0) => return None,
        (n, 0) => format!("{} slowed", count2(n, "program runs", "programs run")),
        (0, n) => format!("{} paused", count2(n, "program is", "programs are")),
        (n, k) => format!("{} slowed, {k} paused", count2(n, "program runs", "programs run")),
    })
}
/// The time the day's numbers stand for: hours without a record say nothing.
fn on_record(day: &[Hour; 24]) -> String {
    match day.iter().filter(|h| h.seen).count() {
        24 => "in 24 hours".into(),
        n => format!("in {} on record", count(n, "hour")),
    }
}
fn times(n: usize) -> String {
    match n {
        0 => "never".into(),
        1 => "once".into(),
        n => format!("{n} times"),
    }
}

// ---------- the page ----------

/// The width of the page.
pub fn wide(a: &App) -> f32 {
    (a.w - 2.0 * SP4).min(if a.l.sheet.is_none() { MOST } else { PAGE_MAX })
}
/// What one layout is made of: one reading, for all the parts of the page.
struct Parts<'a> {
    a: &'a App,
    m: Model,
    c: Crowd,
    big: String,
    small: String,
}
/// Builds `f` with a picture as high as fits into `all`, never less than `least`; with its height.
fn fill(a: &App, w: f32, all: f32, least: f32, f: impl Fn(f32) -> Node) -> (Node, f32) {
    let mut n = f(least);
    let h = n.lay(&a.g, 0.0, 0.0, w);
    let more = (all - h).floor();
    if more < 1.0 { (n, h) } else { (f(least + more), h + more) }
}
/// `used`: the height of what stands over it.
fn orbit_page(a: &App, used: f32) -> Node {
    let wide = wide(a);
    let beside = a.w >= BESIDE;
    // all of it is in sight in a window of the usual size
    let all = if beside { (a.shown_h() - used - SP4).max(560.0) } else { (wide + 12.0).min(520.0) };
    let sea = a.l.layout == Page::Sea;
    // the choice of what is around the orbit stands under it, where that takes no room to speak of from it
    let picks = |w: f32, h: f32| beside && (h - PICK).min(w) >= 0.94 * h.min(w);
    let side = match a.l.layout {
        _ if !beside => wide,
        Page::Sea => (wide * 0.345).clamp(SIDE, 560.0).floor(),
        _ => (wide - SP4 - all * 1.06).clamp(SIDE, 760.0).floor(),
    };
    let w = if beside { wide - side - SP4 } else { wide };
    let (h, c) = (if picks(w, all) { all - PICK } else { all }, crowd(a));
    let m = model(a, R::new(0.0, 0.0, w, h));
    let (big, small) = words(a, &m);
    let p = Parts { a, m, c, big, small };
    let n = match a.l.layout {
        Page::Sea if beside => {
            let over = p.programs(SEA).lay(&a.g, 0.0, 0.0, w) - SEA;
            let (right, h) = fill(a, side, all, 44.0, |h| p.sea_column(side, h));
            row(SP4, vec![p.programs(all.max(h) - over).star(), right.w(side)])
        }
        Page::Sea => colg(SP3, vec![p.programs(SEA), p.sea_column(wide, 44.0)]),
        Page::Tidy if beside => {
            let (right, _) = fill(a, side, all, SEA, |h| p.column(side, 36.0, Some(h)));
            row(SP4, vec![p.orbit(w, all, picks(w, all)).star(), right.w(side)])
        }
        Page::Wide if beside => {
            let over = p.programs(SEA).lay(&a.g, 0.0, 0.0, wide) - SEA + SP2;
            let guess = (all * 0.25).clamp(SEA, 340.0).floor();
            let w = (wide * 0.47).min((all - over - guess) * 1.2).max(320.0).floor();
            let side = wide - w - SP4;
            let least = p.column(side, 56.0, None).lay(&a.g, 0.0, 0.0, side);
            let pic = guess.min(all - over - least).max(SEA).floor();
            let (right, top) = fill(a, side, all - over - pic, 56.0, |h| p.column(side, h, None));
            colg(SP2, vec![row(SP4, vec![p.orbit(w, top, picks(w, top)).w(w), right.star()]), p.programs(pic)])
        }
        _ => colg(SP3, vec![p.orbit(wide, all, false), p.column(wide, 36.0, Some(if a.w < 480.0 { SEA } else { 170.0 }))]),
    };
    if !sea {
        a.scene.borrow_mut().next = Some(p.m.clone());
    }
    a.blocks.borrow_mut().next = Some(p.c.look);
    n
}
impl Parts<'_> {
    /// The orbit in a box of this size, with the choice of what is around it.
    fn orbit(&self, w: f32, h: f32, pick: bool) -> Node {
        let (a, m) = (self.a, &self.m);
        let h = if pick { h - PICK } else { h };
        let scene = a.scene.clone();
        let mut kids = vec![spot(orbit::HEART, format!("In use: {}, {} {}. Show what uses the PC", m.who, m.big, m.under), |a| open(a, LOAD))];
        for p in &m.progs {
            let state = orbit::RINGS[p.ring].1.to_lowercase();
            let key = p.key.clone();
            if p.more > 0 {
                kids.push(spot(&format!("orb-{key}"), format!("{} more, {state}, {} of the CPU together. Show what uses the PC", p.more, share(p.share)), |a| open(a, LOAD)).tip(format!("{} more programs, {state}, {} of the CPU", p.more, share(p.share))));
            } else {
                kids.push(spot(&format!("orb-{key}"), format!("{}, {state}, {} of the CPU. Show what can be done", p.name, share(p.share)), move |a| choose(a, &key)).tip(format!("{}, {state}, {} of the CPU", p.name, share(p.share))));
            }
        }
        for (i, x) in m.outer.acts.iter().take(super::super::ring::Geo::of(R::new(0.0, 0.0, w, h), Ring::Actions).acts().len()).enumerate() {
            let y = x.clone();
            kids.push(spot(&format!("orb-{}{i}", orbit::ACT), format!("{} {}, {}. Show why", x.name, x.what, if x.when == "now" { "just now".into() } else { format!("{} ago", x.when) }), move |a| {
                a.l.sel.clear();
                a.l.act = if a.l.act.as_ref().is_some_and(|z| z.exe == y.exe && z.ts == y.ts) { None } else { Some(y.clone()) };
            }));
        }
        let same = number_of((format!("{:?}", m.mood), m.progs.iter().map(|p| p.ring).collect::<Vec<_>>()));
        let mut stage = draw(h, move |c, _, _| scene.borrow().page(c)).tag("stage").from(same).name(format!("{}. {} The program in use is in the middle, the others on the rings Normal, Slowed and Paused around it", self.big, self.small));
        stage.kids = kids;
        let stage = stage.id(STAGE);
        if !pick {
            return stage;
        }
        let b = ctl(Look::Combo, "orbit-ring", a.l.ring.name(), |a| {
            let now = super::super::ring::ALL.iter().position(|x| x.0 == a.l.ring).unwrap_or(0);
            a.choose("orbit-ring", super::super::ring::ALL.iter().map(|x| x.2.to_string()).collect(), now, |a, i| a.set_ring(super::super::ring::ALL[i].0));
        }).name(format!("Around the orbit: {}. Choose what is there", a.l.ring.name()));
        col(vec![stage, row(0.0, vec![col(vec![]).star(), b.hug(), col(vec![]).star()]).top(2.0)])
    }
    /// The state in a word with one line about it, and the card of what happened. The line stands beside a short word.
    fn head(&self, w: f32) -> Vec<Node> {
        let big = text(self.big.clone(), 30.0, word_ink(self.m.mood, load_now(self.a))).strong().head(1).live().tag("tint word");
        let room = measure(&self.a.g, &self.big, 30.0, true).0;
        let mut v = vec![if room < 0.36 * w { row(SP3, vec![big.one().hug(), text(self.small.clone(), MD, C::T2).star().mid()]) } else { col(vec![big, text(self.small.clone(), MD, C::T2)]) }];
        v.extend(event(self.a, &self.m));
        v
    }
    /// The orbit already shows this number (its gauge has a name that begins so).
    fn has(&self, name: &str) -> bool {
        self.a.l.layout != Page::Sea && self.m.outer.dials.iter().any(|d| d.value.is_some() && (d.name == name || d.name.strip_prefix(name).is_some_and(|x| x.starts_with(" is "))))
    }
    /// What the gauges do not show now: the graphics card with its heat, and the disk. Each number is on the page once.
    fn rest(&self) -> Option<Node> {
        let st = status(self.a);
        let (gpu, hot) = (num(&st["gpu"]).filter(|_| !self.has("Graphics")), num(&st["temp_gpu"]).filter(|_| !self.has("Graphics heat")));
        let one = |k: &str, tag: &'static str, v: String| row(SP2, vec![text(k, XS, C::T2).one().mid(), text(v, MD, C::T1).strong().one().tab().tag(tag).mid()]).star();
        let mut v = Vec::new();
        let card: Vec<String> = gpu.map(|x| ink(load_level(x), format!("{x:.0}%"))).into_iter().chain(hot.map(|t| degrees(Sensor::Gpu, t))).collect();
        v.extend((!card.is_empty()).then(|| one("Graphics", if gpu.is_some() { "tint graphics" } else { "tint graphics heat" }, card.join(", "))));
        v.extend(self.a.d.disk.filter(|_| !self.has("Disk")).map(|x| one("Disk", "tint disk", ink(load_level(x), format!("{x:.0}%")))));
        (!v.is_empty()).then(|| row(SP3, v).bg(C::S1).rad(8.0).pad(SP3, SP2, SP3, SP2))
    }
    /// The column beside the orbit (or under it). `pic`: the height of the charts; `sea`: with the programs, so high.
    fn column(&self, w: f32, pic: f32, sea: Option<f32>) -> Node {
        let mut v = self.head(w);
        v.extend(self.rest());
        v.push(tiles(140.0, SP2, vec![self.cpu(pic), self.memory(pic, sea.is_none())]));
        v.extend(sea.map(|h| self.programs(h)));
        v.extend(self.foot(w));
        colg(SP2, v)
    }
    /// The column beside the programs when they have the place of the orbit: what the orbit told is in tiles.
    fn sea_column(&self, w: f32, pic: f32) -> Node {
        let (a, m, st) = (self.a, &self.m, status(self.a));
        let late = m.late;
        let pct = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.0}%")); // drawn with load_level
        let part = |v: Option<f64>| v.map(|v| (v / 100.0) as f32);
        // (the bar has a colour when its number is high)
        let one = |id: &str, big: String, ink: C, tags: [&'static str; 2], right: String, under: &str, much: Option<f32>| {
            let role = if matches!(ink, C::Warn | C::Bad) { ink } else { C::Calm };
            let bar = draw(4.0, move |c, r, _| {
                c.round(r, 2.0, C::S3);
                if let Some(v) = much {
                    c.round(R::new(r.x, r.y, (r.w * v.clamp(0.0, 1.0)).max(4.0), r.h), 2.0, role);
                }
            }).from((much.map(|v| (v * 200.0) as i32), role));
            let name = format!("{under}: {big}{}. Show what uses the PC", if right.is_empty() { String::new() } else { format!(", {}", plain(right.clone())) });
            col(vec![row(SP2, vec![text(big, LG, ink).strong().one().tab().tag(tags[0]).star(), text(right, SM, C::T2).one().tag(tags[1]).hug().mid()]), text(under, XS, C::T2).one(), bar.top(SP1)]).bg(C::S1).rad(8.0).pad(SP3, SP2, SP3, 10.0).id(id).name(name).click(|a| open(a, LOAD))
        };
        let level = |v: Option<f64>| v.map_or(C::T1, load_level);
        let heat = |k: &str, of: Sensor| num(&st[k]).map_or(String::new(), |t| degrees(of, t));
        let (cpu, gpu) = (load_now(a), num(&st["gpu"]));
        let mut v = self.head(w);
        // (four of them: in one row or two by two)
        v.push(tiles(if w < 640.0 { (w - SP2) / 2.0 - 1.0 } else { 140.0 }, SP2, vec![
            one("now-cpu", pct(cpu), cpu_ink(a), ["tint cpu", "tint cpu heat"], heat("temp_cpu", Sensor::Cpu), "CPU", part(cpu)),
            one("now-graphics", pct(gpu), level(gpu), ["tint graphics", "tint graphics heat"], heat("temp_gpu", Sensor::Gpu), "Graphics", part(gpu)),
            one("now-disk", pct(a.d.disk), level(a.d.disk), ["tint disk", ""], String::new(), "Disk", part(a.d.disk)),
            one("now-answer", m.big.clone(), late.map_or(C::T1, charts::delay_ink), ["tint answer", ""], m.under.clone(), &m.who, late.map(|v| (v / 50.0) as f32)),
        ]));
        v.push(self.memory(20.0, false));
        v.push(self.cpu(pic));
        v.extend(self.foot(w));
        colg(SP2, v)
    }
    /// The four small tiles.
    fn foot(&self, w: f32) -> Vec<Node> {
        let four = w >= 660.0;
        let l = [FULL, NEEDS, PARTS, EXPLORER].map(|i| thin(self.a, i, if four { 48.0 } else { 20.0 }));
        if four {
            return vec![tiles(150.0, SP2, l.into())];
        }
        let mut l = l.into_iter();
        let two: Vec<Node> = l.by_ref().take(2).collect();
        vec![tiles(140.0, SP2, two), tiles(140.0, SP2, l.collect())]
    }
    /// The CPU now and over the last hour. A number that a gauge or a tile shows is not said again.
    fn cpu(&self, h: f32) -> Node {
        let (a, st) = (self.a, status(self.a));
        let load = load_now(a);
        let sea = a.l.layout == Page::Sea;
        let alone = sea || self.has("CPU");
        let heat = num(&st["temp_cpu"]).filter(|_| !sea && !self.has("CPU heat")).map_or(String::new(), |t| degrees(Sensor::Cpu, t));
        let none = if a.d.on && !a.d.tried { "no reading yet" } else { "no reading now" };
        let top = if sea {
            text("CPU, last hour", XS, C::T2).one()
        } else {
            let (big, under) = match load {
                Some(_) if alone => ("CPU".into(), "last hour"),
                Some(v) => (format!("{v:.0}%"), "CPU, last hour"), // drawn with cpu_ink
                None => ("-".into(), "CPU, last hour"),
            };
            // (where the word "CPU" stands in its place, the number is elsewhere)
            let ink = if alone { C::T1 } else { cpu_ink(a) };
            facts(if alone { "tint cpu name" } else { "tint cpu" }, big, ink, if load.is_none() { none.into() } else { heat }, under)
        };
        press(col(vec![top, last_hour(a, h).top(SP1)]), LOAD, format!("Last hour, {}", load.map_or(none.into(), |v| format!("CPU {v:.0}%")))) // plain: for a screen reader
    }
    /// The memory in use. `names`: with the programs that hold most of it.
    fn memory(&self, h: f32, names: bool) -> Node {
        let (a, ram) = (self.a, &status(self.a)["ram"]);
        let (used, total) = (num(&ram["used_mb"]), num(&ram["total_mb"]));
        let none = if a.d.on && !a.d.tried { "no reading yet" } else { "no reading now" };
        let of = used.zip(total).map(|(u, t)| format!("{:.0} of {:.0} GB", u / 1024.0, t / 1024.0));
        let pct = num(&ram["pct"]).or(used.zip(total).map(|(u, t)| 100.0 * u / t.max(1.0)));
        let ink = memory_ink(pct);
        let top = match (pct, used.zip(total)) {
            // (its percent is on the ring)
            (Some(_), Some((u, t))) if self.has("Memory") => facts("tint memory size", format!("{:.0} GB", u / 1024.0), ink, format!("of {:.0} GB", t / 1024.0), "Memory in use"),
            (Some(v), _) => facts("tint memory", format!("{v:.0}%"), ink, of.unwrap_or_default(), "Memory"), // drawn with memory_ink
            (None, _) => facts("tint memory", "-".into(), ink, none.into(), "Memory"),
        };
        // (a name needs a line: as many as the height has)
        let lines = if names { ((h - 26.0) / 20.0).floor().clamp(0.0, 16.0) as usize } else { 0 };
        let mut v = vec![top, memory(a, if lines > 0 { 20.0 } else { h }).top(SP1)];
        if lines > 0 {
            let mut l: Vec<&Group> = a.d.procs.groups.iter().filter(|g| g.ram_mb >= 1.0).collect();
            l.sort_by(|x, y| y.ram_mb.total_cmp(&x.ram_mb).then(x.name.cmp(&y.name)));
            v.push(col(l.into_iter().take(lines).map(|g| row(SP2, vec![text(short_name(&g.name), XS, C::T2).one().star().mid(), text(gb(g.ram_mb), XS, C::T1).one().tab().hug().mid()]).min(20.0)).collect()).top(6.0));
        }
        press(col(v), MEMORY, format!("Memory, {}", used.zip(total).map_or(none.into(), |(u, t)| format!("{:.1} of {:.0} GB", u / 1024.0, t / 1024.0))))
    }
}
fn degrees(of: Sensor, t: f64) -> String {
    ink(charts::temp_role(of, t), format!("{t:.0} °C"))
}
/// A number, what stands at its right, and what it is. `tag`: the value, for the memory of its colour.
fn facts(tag: &'static str, big: String, ink: C, right: String, under: &str) -> Node {
    col(vec![row(SP2, vec![text(big, LG, ink).strong().one().tab().tag(tag).star(), text(right, XS, C::T2).one().tag(if tag.starts_with("tint cpu") { "tint cpu heat" } else { "" }).hug().mid()]), text(under, XS, C::T2).one()])
}
/// A tile that opens a page.
fn press(n: Node, i: usize, name: String) -> Node {
    n.bg(C::S1).rad(8.0).pad(SP3, SP2, SP3, 10.0).id(format!("tile-{i}")).name(format!("{name}. Open {}", SHEETS[i].0)).click(move |a| open(a, i))
}
fn share(v: f32) -> String {
    let p = v as f64 * 100.0;
    if p >= 0.95 { format!("{p:.0}%") } else if p > 0.0 { "under 1%".into() } else { "0%".into() } // plain: a program's part, no reading of the PC
}
/// A control of the orbit: where it is follows the picture (mod.rs `place`).
fn spot(id: &str, name: String, act: impl Fn(&mut App) + 'static) -> Node {
    draw(0.0, |_, _, _| {}).id(id).name(name).tag("orb").click(act)
}
// ---------- the card: what happened, and what can be taken back ----------

fn box_with(hot: bool, icon: Glyph, title: String, sub: String, more: Vec<Node>) -> Node {
    let mut v = vec![box_line(hot, icon, title, sub, vec![])];
    v.extend(more);
    col(v).bg(if hot { C::HeartAcc } else { C::S1 }).rad(8.0).pad(SP3, 10.0, SP3, 10.0)
}
/// What happened, and its button at the right.
fn box_line(hot: bool, icon: Glyph, title: String, sub: String, button: Vec<Node>) -> Node {
    let disc = draw(28.0, move |c, r, _| {
        c.dot(r.x + 14.0, r.y + 14.0, 14.0, if hot { C::Acc } else { C::S3 });
        orbit::glyph(c, icon, r.x + 14.0, r.y + 14.0, 17.0, if hot { C::OnAcc } else { C::T2 }, 2.0);
    }).w(28.0).from((hot, icon));
    let mut w = vec![text(title, MD, C::T1).strong().live()];
    if !sub.is_empty() {
        w.push(text(sub, SM, if hot { C::T1 } else { C::T2 }));
    }
    let mut v = vec![disc.mid(), col(w).star().mid()];
    v.extend(button.into_iter().map(|b| b.mid()));
    row(SP3, v)
}
fn box_one(hot: bool, icon: Glyph, title: String, sub: String, button: Vec<Node>) -> Node {
    col(vec![box_line(hot, icon, title, sub, button)]).bg(if hot { C::HeartAcc } else { C::S1 }).rad(8.0).pad(SP3, 10.0, SP3, 10.0)
}
fn event(a: &App, m: &Model) -> Option<Node> {
    if !a.l.sel.is_empty() {
        if let Some(n) = program_card(a, m) {
            return Some(n);
        }
    }
    if let Some(x) = a.l.act.as_ref().filter(|_| a.l.ring == Ring::Actions && a.l.back.is_none()) {
        return Some(act_card(a, x));
    }
    let said = a.l.said.is_some_and(|t| t.elapsed() < SAID) && !a.l.say.is_empty();
    if let Some(b) = &a.l.back {
        // (Paceline went off, ended or only watches since: the rule is there and does nothing now)
        let (title, sub) = rules::waits(a, b).map_or((b.title.clone(), b.sub.clone()), |then| (format!("The rule for {} is saved", short_name(&b.exe)), then));
        return Some(box_one(true, Glyph::Window, title, sub, vec![primary("orb-undo", "Undo", rules::take_back).name(format!("Undo: {}", b.title)).off(a.busy("rules"))]));
    }
    if said {
        return Some(box_with(false, Glyph::Window, a.l.say.clone(), String::new(), vec![]));
    }
    let st = status(a);
    if matches!(m.mood, Mood::Off | Mood::Down) {
        return None;
    }
    let full = full_now(st);
    let helped = full.filter(|c| help_now(st) > 1 && !yes(&c["already"]));
    // "Undo" takes back Paceline's last change of the program in front: only then is there something to undo
    let undo = || {
        let who = s(&st["foreground"]);
        let one = !who.is_empty() && overview::open_now(a).iter().any(|r| r.exe.eq_ignore_ascii_case(who) && &*r.feature != "rules");
        one.then(|| primary("orb-felt", "Undo", felt_worse).name("Felt worse: undo the last change").off(a.busy("felt"))).into_iter().collect::<Vec<_>>()
    };
    if let Some(c) = helped {
        let slow = crowd(a).of[Kind::Slowed as usize].len();
        let slow = if list(&c["calmed"]).is_empty() { 0 } else { slow };
        let jobs = f(&c["paused"]) as usize;
        let did = match (slow, jobs) {
            (0, 0) => "Slowed what filled the PC".into(),
            (0, k) => format!("Paused {}", count(k, "job")),
            (n, 0) => format!("{} slowed", count2(n, "program runs", "programs run")),
            (n, k) => format!("{} slowed, {} paused", count2(n, "program runs", "programs run"), count(k, "job")),
        };
        return Some(box_one(true, Glyph::Window, did, waited(c).unwrap_or(format!("Since {}, {}", hm(ts(c)), dur((a.time() - ts(c)).max(0.0)))), undo()));
    }
    if m.mood == Mood::Helped {
        let back = if s(&st["game"]).is_empty() && list(&st["games"]).is_empty() { "What Paceline slowed or paused goes on by itself when there is room again." } else { "What Paceline changed goes back when the game closes." };
        return Some(box_one(true, Glyph::Window, slow_or_still(a).unwrap_or("Made room".into()), back.into(), undo()));
    }
    // the last help on record
    let (now, past) = news(a);
    let last = a.d.full.iter().chain(&past).filter(|e| helps(e) && now.as_ref().is_none_or(|n| n.ts != e.ts)).max_by_key(|e| e.ts);
    Some(match last {
        Some(e) => {
            let v = serde_json::to_value(e).unwrap_or_default();
            let n = e.calmed.len();
            let what = format!("{}{}", cap(&e.words.split(" (").next().unwrap_or("").replacen(" is ", " was ", 1)), if n > 0 { format!(", {} slowed for {}", count(n, "program"), dur(e.end.saturating_sub(e.ts).max(1) as f64)) } else { String::new() });
            box_with(false, Glyph::Clock, format!("Last help {}", ago(e.ts as f64, a.time())), waited(&v).map_or(what.clone(), |w| format!("{what}. {w}")), vec![])
        }
        None if a.d.ov.unread => box_with(false, Glyph::Clock, "Reading what was done".into(), String::new(), vec![]),
        None => {
            let (title, sub) = no_help(a, now, &past);
            box_with(false, Glyph::Clock, title, sub, vec![])
        }
    })
}
/// There is no help on record: when the PC was full and nothing was slowed for it, by the overloads that the tile beside it counts.
fn no_help(a: &App, now: Option<Episode>, past: &[Episode]) -> (String, String) {
    let (d, from) = (day(a), hours_from(a.time()));
    if let Some(e) = now {
        let p = Pressing::now(a);
        let only = if p.any() { p == (Pressing { waits: true, ..Default::default() }) } else { only_waited(&e.kinds, &e.words) };
        let at = hm(e.ts as f64);
        let began = match (p.any(), only) {
            (true, false) => format!("Your PC has been full since {at}"),
            (true, true) => format!("Programs have waited for the CPU since {at}"),
            (false, false) => format!("Your PC was full from {at} on"),
            (false, true) => format!("Programs waited for the CPU from {at} on"),
        };
        return if helps(&e) {
            ("Slowed already".into(), format!("{began}. The programs that used the most were slowed before."))
        } else if p.any() {
            ("No help so far".into(), format!("{began}, and nothing was slowed for it so far."))
        } else {
            ("Nothing was slowed".into(), format!("{began}, and nothing was slowed for it."))
        };
    }
    if let Some(e) = a.d.full.iter().chain(past).filter(|e| lasts(e, from)).max_by_key(|e| e.ts) {
        let what = if only_waited(&e.kinds, &e.words) { "Programs waited for the CPU" } else { "Your PC was full" };
        return ("Nothing was slowed".into(), format!("{what} at {} for {}, and nothing was slowed for it.", hm(e.ts as f64), dur(e.end.saturating_sub(e.ts).max(1) as f64)));
    }
    let (full, waited) = d.iter().fold((0, 0), |x, h| (x.0 + h.full as usize, x.1 + h.waited as usize));
    match (full, waited) {
        _ if !d.iter().any(|h| h.seen) => ("No record yet".into(), "What Paceline does shows here.".into()),
        (0, 0) => ("No help was needed".into(), format!("Your PC was not full {}.", on_record(&d))),
        (0, n) => ("Programs waited".into(), format!("They waited for the CPU {} {}.", times(n), on_record(&d))),
        (n, _) => ("Your PC was full".into(), format!("It was full {} {}.", times(n), on_record(&d))),
    }
}
/// "Answer time went from 14 ms to 1 ms", only when both were measured.
fn waited(e: &Value) -> Option<String> {
    let (b, x) = (num(&e["late_before"])?, num(&e["late_after"])?);
    Some(if ms(b) == ms(x) { format!("Answer time stayed at {}", ms(x)) } else { format!("Answer time went from {} to {}", ms(b), ms(x)) })
}

/// An action that was pressed: what was done and why, and whether it is still in place. Nothing is undone here: the one button
/// writes a rule and says so, and is there only while Paceline itself slows the program and such a rule ends all of it.
fn act_card(a: &App, x: &Act) -> Node {
    let mut b = Vec::new();
    // this very action: what was done within its minute (`acts`), not what came after it
    let here: Vec<_> = overview::open_now(a).into_iter().filter(|r| *r.who == x.exe && kind_of(&r.feature, &r.action) == Some(x.kind) && r.ts <= x.ts && x.ts - r.ts < 60.0).collect();
    let own = |r: &&std::sync::Arc<super::super::history::JRow>| !matches!(&*r.feature, "calm" | "restraint");
    let why = match here.iter().find(own).or(here.first()) {
        None if x.kind == Kind::Left => String::new(),
        None => "It is over: nothing of it is in place now.".into(),
        Some(r) if x.kind != Kind::Slowed || own(&r) => rules::stays(a, &x.exe, x.kind, &r.feature),
        Some(_) => match rules::never_slow(a, &x.exe) {
            Err(e) => e,
            Ok(_) => {
                let e = x.exe.clone();
                b.push(primary("orb-act-never", &format!("Never slow {}", x.name), move |a| {
                    a.l.act = None;
                    // (asked again: a rule can have come since)
                    match rules::never_slow(a, &e) {
                        Ok(p) => rules::carry_out(a, &e, p),
                        Err(w) => say(a, w),
                    }
                }).off(a.busy("rules")).name(format!("Never slow {}", x.name)));
                String::new()
            }
        },
    };
    let k = x.exe.clone();
    b.push(secondary("orb-act-more", "History", move |a| {
        a.l.act = None;
        a.l.open.insert(format!("proc:{k}"));
        open(a, LOAD);
        a.build();
        a.focus(&format!("row-proc:{k}"));
    }).name(format!("What Paceline did to {}", x.name)));
    b.push(secondary("orb-act-close", "Close", |a| a.l.act = None));
    let mut v: Vec<Node> = (!why.is_empty()).then(|| text(why, SM, C::T1).top(SP2)).into_iter().collect();
    v.push(wrap(SP2, SP2, b).top(SP3));
    box_with(false, Glyph::Clock, format!("{} {}", x.name, match x.kind { Kind::Left => "was put back to normal", Kind::Changed => "was changed", Kind::Raised => "got a higher priority", Kind::Moved => "was moved to other cores", Kind::Slowed => "was slowed", Kind::Paused => "was paused" }), format!("{}, {}. {}", hm(x.ts), ago(x.ts, a.time()), x.why), v)
}
/// A program that was pressed: what it is, how it runs, and what can be done with it.
fn program_card(a: &App, m: &Model) -> Option<Node> {
    let g = a.d.procs.groups.iter().find(|g| g.name.eq_ignore_ascii_case(&a.l.sel))?;
    let ring = ring_now(a, &g.name);
    let n = a.d.procs.cores;
    let cores = |v: f64| charts::cores(v);
    let state = orbit::RINGS[ring].1;
    let place = m.lit.as_ref().map(|l| {
        let on: Vec<usize> = (0..l.len()).filter(|i| l[*i]).collect();
        let of = |i: &usize| m.core_of.get(*i).copied().unwrap_or(*i as u8);
        let mut c: Vec<u8> = on.iter().map(of).collect();
        c.dedup();
        let mut all: Vec<u8> = (0..l.len()).map(|i| of(&i)).collect();
        all.dedup();
        if on.len() == l.len() { "Runs on every core.".to_string() } else { format!("Runs on {} of {} cores, lit in the ring.", c.len(), all.len()) }
    });
    let sub = format!("{state}. {} of {n} cores, {}, {}.{}", cores(g.cores), gb(g.ram_mb), busy::prio_words(&g.priority).to_lowercase(), place.map(|p| format!(" {p}")).unwrap_or_default());
    let mut b = Vec::new();
    let mut why = None;
    let (to, w) = if ring == NORMAL { (SLOWED, "Run slowed") } else { (NORMAL, "Run normally") };
    let plan = rules::plan(a, &g.name, to);
    match &plan {
        Ok(_) => {
            let e = g.name.clone();
            b.push(primary("orb-move", w, move |a| rules::move_to(a, &e, to)).off(a.busy("rules")).name(format!("{w}: {}", short_name(&g.name))));
        }
        Err(e) => why = Some(e.clone()),
    }
    let k = g.name.to_lowercase();
    b.push(secondary("orb-more", "History", move |a| {
        a.l.open.insert(format!("proc:{k}"));
        open(a, LOAD);
        // its row, wherever it is on that page
        a.build();
        a.focus(&format!("row-proc:{k}"));
    }).name(format!("What Paceline did to {}", short_name(&g.name))));
    let disk = rules::low_disk(a, &g.name);
    if disk.is_some() {
        b.push(secondary("orb-rules", "Open Your rules", |a| a.show_page(RULES)));
    }
    // (without the orbit a press on a job shows this card: the way to the jobs is here)
    if a.l.layout == Page::Sea && crowd(a).look.progs.iter().any(|p| p.job && p.key == g.name.to_lowercase()) {
        b.push(secondary("orb-jobs", "Background jobs", |a| open(a, JOBS)));
    }
    b.push(secondary("orb-close", "Close", |a| a.l.sel.clear()));
    let mut v = Vec::new();
    v.extend(disk.map(|w| text(w, SM, C::T1).top(SP2)));
    v.extend(why.map(|w| text(w, SM, C::T1).top(SP2)));
    v.push(wrap(SP2, SP2, b).top(SP3));
    // (one that is protected has no actions, and the line above says why)
    if !matches!(plan, Err(_)) || rules::has_actions(a, &g.name) {
        v.extend(rules::actions(a, &g.name, "orb").map(|n| n.m(-SP2, SP1, 0.0, 0.0)));
    }
    Some(box_with(false, glyph_of(&g.name, &g.cat), short_name(&g.name), sub, v))
}

// ---------- pressing and pulling ----------

fn choose(a: &mut App, key: &str) {
    a.l.sel = if a.l.sel == key { String::new() } else { key.to_string() };
}
/// Keys of the orbit: Escape goes one step back, the arrows go through the blocks of "Programs".
pub fn key(a: &mut App, k: u16) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RIGHT};
    match k {
        VK_LEFT | VK_RIGHT | VK_HOME | VK_END if a.on_blocks().is_some() => {
            let from = a.l.block.clone().filter(|_| k == VK_LEFT || k == VK_RIGHT);
            let by = if k == VK_LEFT || k == VK_END { -1 } else { 1 };
            let to = a.blocks.borrow().beside(a.on_blocks() == Some(true), from.as_deref(), by);
            a.point_block(to);
            true
        }
        VK_ESCAPE if a.l.block.is_some() && a.scene.borrow().drag.is_none() => {
            a.point_block(None);
            true
        }
        VK_ESCAPE if a.scene.borrow().drag.is_some() => {
            a.now.down.clear();
            drag_end(a, false)
        }
        VK_ESCAPE if a.l.act.is_some() => {
            a.l.act = None;
            true
        }
        VK_ESCAPE if !a.l.sel.is_empty() => {
            a.l.sel.clear();
            true
        }
        _ => false,
    }
}
/// The mouse moves with a program held. True: that is what it does.
pub fn drag_to(a: &mut App, x: f32, y: f32) -> bool {
    let held = a.scene.borrow().drag.is_some();
    let Some(key) = a.now.down.strip_prefix("orb-").map(String::from) else { return false };
    let id = format!("orb-{key}");
    if id == orbit::HEART || key.starts_with("more-") || !a.scene.borrow().shows(&key) {
        return false;
    }
    if !held && a.from().is_none_or(|f| (f.0 - x).hypot(f.1 - y) < 6.0) {
        return false;
    }
    let ring = a.scene.borrow().ring_at(x, y);
    let same = {
        let mut s = a.scene.borrow_mut();
        let same = s.drag.as_ref().is_some_and(|d| d.ring == ring);
        s.pointer(x, y);
        same
    };
    if !same {
        let exe = full_name(a, &key);
        let name = short_name(&exe);
        let (ok, words) = if ring == ring_now(a, &exe) {
            (true, format!("{name} stays {}.", orbit::RINGS[ring].1.to_lowercase()))
        } else {
            match rules::plan(a, &exe, ring) {
                Ok(p) => (true, p.will),
                Err(w) => (false, w),
            }
        };
        a.scene.borrow_mut().held(Some(orbit::Drag { key, x, y, ring, words, ok }));
    }
    a.scene_moved();
    true
}
fn full_name(a: &App, key: &str) -> String {
    a.d.procs.groups.iter().find(|g| g.name.eq_ignore_ascii_case(key)).map_or(key.to_string(), |g| g.name.clone())
}
/// It is let go: on another ring its rule is set. False = nothing was held.
pub fn drag_end(a: &mut App, drop: bool) -> bool {
    let d = {
        let s = a.scene.borrow();
        let Some(d) = &s.drag else { return false };
        (d.key.clone(), d.ring, d.ok, d.words.clone())
    };
    a.scene.borrow_mut().held(None);
    let exe = full_name(a, &d.0);
    if drop && d.1 != ring_now(a, &exe) {
        if d.2 {
            rules::move_to(a, &exe, d.1);
        } else {
            a.l.back = None;
            say(a, d.3);
        }
    }
    a.scene_moved();
    true
}

// ---------- the tiles ----------

/// One of the four small ones: a picture and two short lines, or one line.
fn thin(a: &App, i: usize, high: f32) -> Node {
    let day = day(a);
    let (full, waited, helped) = day.iter().fold((0, 0, 0), |x, h| (x.0 + h.full as usize, x.1 + h.waited as usize, x.2 + h.helped as usize));
    let known = day.iter().any(|h| h.seen);
    let acts = overview::actions(a).len();
    let none = if a.d.on && !a.d.tried { "no reading yet" } else { "no reading now" };
    let two = |pic: Node, title: String, sub: String| {
        let name = format!("{title}, {}", plain(sub.clone()));
        press(row(SP2, vec![pic.mid(), col(vec![text(title, MD, C::T1).strong().one(), text(sub, XS, C::T2).one()]).star().mid()]).min(36.0), i, name).pad(10.0, 6.0, 10.0, 6.0)
    };
    let one = |title: &str, sub: String, said: String| {
        press(row(SP2, vec![text(title, MD, C::T1).strong().one().star().mid(), text(sub, XS, C::T2).one().hug().mid()]).min(high), i, format!("{title}, {said}")).pad(10.0, SP2, 10.0, SP2)
    };
    match i {
        FULL => two(columns(day, local(a.time()).h as usize % 24, 26.0).w(28.0), if full > 0 { format!("Full {}", times(full)) } else if waited > 0 { format!("Waited {}", times(waited)) } else if known { "Never full".into() } else { "When full".into() }, if full > 0 && waited > 0 { format!("waited {waited}, helped {}", times(helped)) } else if full + waited > 0 { format!("helped {}", times(helped)) } else if known { on_record(&day) } else { "no record yet".into() }),
        NEEDS => two(draw(26.0, move |c, r, _| {
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            if acts == 0 {
                c.circle(x, y, 12.0, C::Ctrl, 2.0, &[]);
                c.poly(&[(x - 5.5, y), (x - 1.5, y + 4.5), (x + 6.0, y - 4.5)], C::T2, 2.2);
            } else {
                c.dot(x, y, 12.0, C::Warn);
                let s = measure(c.g, "!", MD, true);
                c.text("!", x - s.0 / 2.0, y - s.1 / 2.0, MD, C::S1, true);
            }
        }).w(28.0).from(acts), "Needs you".into(), if acts == 0 && a.d.on && !a.d.tried { none.into() } else if acts == 0 { "nothing right now".into() } else { ink(C::Warn, count(acts, "thing")) }),
        PARTS => {
            let on = a.d.rules.as_ref().map(|d| list(&d["goals"]).iter().filter(|g| yes(&g["on"])).count());
            one("Rules and parts", on.map_or(String::new(), |n| format!("{n} on")), on.map_or("not read yet".into(), |n| format!("{} on", count(n, "goal"))))
        }
        _ => {
            let busy = a.busy("explorer");
            one("Restart Explorer", if busy { "restarting".into() } else { String::new() }, if busy { "restarting" } else { "if it is slow" }.into())
        }
    }
}
/// What was done to a process, or None: it runs as it would without Paceline. A job's low priority is how it always runs, and
/// one that was taken out of it runs normally. A low disk priority alone slows nobody: the program has the CPU as before.
fn kind_of(feature: &str, action: &Value) -> Option<Kind> {
    if let Some(t) = action.as_str() {
        return (t == "suspend").then_some(Kind::Paused);
    }
    if feature == paceline::jobs::LOW || action.get("power_plan").is_some() {
        return None;
    }
    let low = |v: &Value| matches!(s(v), "idle" | "below_normal" | "low" | "very_low");
    let high = |v: &Value| matches!(s(v), "above_normal" | "high");
    Some(if action.get("restrain").is_some() || low(&action["priority"]) {
        Kind::Slowed
    } else if !list(&action["cpu_sets"]).is_empty() {
        Kind::Moved
    } else if high(&action["priority"]) || high(&action["io_priority"]) {
        Kind::Raised
    } else {
        Kind::Changed
    })
}
/// Every program that runs, its processes, and what was done to them: the tile "Programs". With it the names of those in each
/// state, and the jobs by name.
struct Crowd {
    look: blocks::Look,
    of: [Vec<String>; 6],
    /// how many processes go first, run normally, are lowered, slowed and paused, and the programs they are of
    levels: [(usize, Vec<String>); 5],
    jobs: Vec<(String, usize)>,
    more_jobs: usize,
}
fn crowd(a: &App) -> Crowd {
    let (st, p) = (status(a), &a.d.procs);
    let l = &st["job_list"];
    let mut jobs: Vec<(String, usize)> = Vec::new();
    if alive(a) {
        for (e, n) in list(&l["jobs"]).iter().map(|j| (s(&j["exe"]).to_lowercase(), f(&j["n"]) as usize)).chain(list(&l["servers"]).iter().map(|j| (s(&j["exe"]).to_lowercase(), 1))) {
            match jobs.iter_mut().find(|x| x.0 == e) {
                Some(x) => x.1 += n,
                None => jobs.push((e, n)),
            }
        }
    }
    let low = f(&st["hold_state"]["low_priority"]) > 0.0;
    let (open, held) = (overview::open_now(a), held(a));
    let mut still: BTreeMap<String, usize> = BTreeMap::new();
    for (k, n) in overview::paused_groups(st).iter().flat_map(|g| g["apps"].as_object().into_iter().flatten()) {
        *still.entry(k.to_lowercase()).or_default() += f(n) as usize;
    }
    let all = p.cores.max(1) as f32;
    let mut c = Crowd { look: blocks::Look { ts: p.ts, secs: p.secs, progs: vec![], tile: a.l.tile }, of: Default::default(), levels: Default::default(), jobs: vec![], more_jobs: f(&l["more"]) as usize };
    for g in &p.groups {
        let key = g.name.to_lowercase();
        let n = g.count.max(1);
        let known = g.pids.len() == n && g.each.len() == n;
        let mut b: Vec<blocks::Block> = (0..n).map(|i| {
            let (id, load) = if known { (g.pids[i], g.each[i]) } else { (i as u32, g.cores as f32 / n as f32) };
            blocks::Block { key: format!("{key}/{id}"), load: load / all, kind: Kind::Left, base: if known { g.base.get(i).copied().unwrap_or(0) } else { 0 } }
        }).collect();
        let mut done: Vec<String> = Vec::new();
        let mut new: Vec<(Kind, usize)> = Vec::new();
        for r in open.iter().filter(|r| *r.who == key) {
            let Some(k) = kind_of(&r.feature, &r.action) else { continue };
            if known && g.pids.contains(&r.pid) {
                b.iter_mut().filter(|x| x.key.ends_with(&format!("/{}", r.pid))).for_each(|x| x.kind = x.kind.max(k));
            } else {
                new.push((k, r.n as usize));
            }
            // (why it was done then, not what is now)
            let why = past(&plain_why(&r.feature, &r.reason));
            let w = if why.is_empty() { cap(&did(&r.action)) } else { format!("{}: {why}", cap(&did(&r.action))) };
            if !done.contains(&w) && done.len() < 3 {
                done.push(w);
            }
        }
        // (a saved PC does not say which of them it was: then as many of them as there were. One that has just started is not in
        // the list yet, and one that ended has its row a moment longer: it is one of them until the list is read again, and only
        // where no other one shows that state)
        for (k, n) in new {
            if !known || b.iter().all(|x| x.kind < k) {
                b.iter_mut().filter(|x| x.kind < k).take(n).for_each(|x| x.kind = k);
            }
        }
        let has = b.iter().filter(|x| x.kind == Kind::Paused).count();
        let more = still.get(&key).copied().unwrap_or(0).saturating_sub(has);
        if more > 0 {
            b.iter_mut().rev().filter(|x| x.kind != Kind::Paused).take(more).for_each(|x| x.kind = Kind::Paused);
            if done.is_empty() {
                done.push("Paused".into());
            }
        }
        let name = short_name(&g.name);
        let job = jobs.iter().find(|x| x.0 == key);
        // all of it is in the state it has on the orbit
        let ring = ring_in(a, &held, &key);
        if ring == SLOWED && rules::slows(a, &key) && b.iter().all(|x| x.kind < Kind::Slowed) {
            // (your rule holds, and the row of it is not read yet)
            b.iter_mut().for_each(|x| x.kind = Kind::Slowed);
            done.push("Slowed: your rule".into());
        }
        let state = match ring { PAUSED => Kind::Paused, SLOWED => Kind::Slowed, _ => b.iter().map(|x| x.kind).filter(|k| *k < Kind::Slowed).max().unwrap_or_default() };
        // (one that is slowed or paused as a whole, and nobody says which of its processes: all of them)
        if state >= Kind::Slowed && b.iter().all(|x| x.kind != state) {
            b.iter_mut().for_each(|x| x.kind = state);
        }
        c.of[state as usize].push(name.clone());
        for l in Level::ALL {
            let n = b.iter().filter(|x| x.level() == l).count();
            c.levels[l as usize].0 += n;
            if n > 0 {
                c.levels[l as usize].1.push(name.clone());
            }
        }
        c.jobs.extend(job.map(|j| (name.clone(), j.1)));
        let note = match job {
            Some(j) if j.1 < n => format!("{} of the {n} are background jobs{}", j.1, if low { ", at low priority as always" } else { "" }),
            Some(_) => format!("A background job{}", if low { ", at low priority as always" } else { "" }),
            None if a.d.ov.unread && b.iter().all(|x| x.kind == Kind::Left) => "What was done to it is not read yet".into(),
            None => String::new(),
        };
        c.look.progs.push(blocks::Prog { key, name, job: job.is_some(), done, note, state: Some(state), blocks: b });
    }
    c
}
/// Some names, and how many more there are.
fn few(l: &[String], n: usize) -> String {
    if l.len() <= n { l.join(", ") } else { format!("{} and {} more", l[..n].join(", "), l.len() - n) }
}
impl Parts<'_> {
    /// All programs that run, as big as what they use, by who goes before whom. A press on a job opens the jobs, on any other one
    /// what is changed (in the place of the orbit it is chosen, as it is there); the keyboard and a screen reader have a
    /// control for each.
    fn programs(&self, h: f32) -> Node {
        let (a, c) = (self.a, &self.c);
        let all: usize = c.levels.iter().map(|l| l.0).sum();
        let low = f(&status(a)["hold_state"]["low_priority"]) as usize;
        let [_, changed, raised, moved, slowed, paused] = &c.of;
        let jobs = c.jobs.iter().map(|j| j.1).sum::<usize>() + c.more_jobs;
        let none = if a.d.on && !a.d.tried { "no reading yet" } else { "no reading now" };
        // the line under it is the key of its colours: five columns of one width, so no number ever moves another one
        let wet = a.l.tile != Tile::Blocks;
        let one = |l: Level| {
            let (fill, _, edge) = if wet || l != Level::Paused { water::colours(l) } else { blocks::tones(l) };
            let mark = draw(9.0, move |c, r, _| {
                let round = if wet { 4.5 } else { 2.0 };
                c.round(r, round, fill);
                if let Some(e) = edge {
                    c.frame(r, round, e, 1.25);
                }
            }).w(9.0).from((l, wet));
            let n = c.levels[l as usize].0;
            col(vec![text(if all == 0 { "-".into() } else { n.to_string() }, MD, C::T1).strong().one().tab(), row(SP1, vec![mark.mid(), text(l.word(), XS, C::T2).one().star().mid()])]).id(format!("level-{}", l.word())).star()
        };
        let whole = if all == 0 { none.to_string() } else { format!("{}: {}", count2(all, "process", "processes"), Level::ALL.map(|l| format!("{} {}", c.levels[l as usize].0, l.word())).join(", ")) };
        let some = c.look.progs.iter().any(|p| p.job);
        let said = a.l.block.as_ref().map(|k| a.blocks.borrow().words(k)).filter(|w| !w.is_empty()).map_or(String::new(), |w| format!("{}. ", w.join(". ")));
        let mine = |job: bool| a.on_blocks().filter(|j| *j == job).map_or("", |_| &said);
        let (first, lowered) = (&c.levels[0].1, &c.levels[2].1);
        let list_: String = [(first, "First"), (lowered, "Lowered"), (slowed, "Slowed"), (paused, "Paused"), (moved, "Moved to other cores"), (raised, "Raised to a higher priority"), (changed, "Changed")].iter().filter(|x| !x.0.is_empty()).map(|x| format!(" {}: {}.", x.1, few(x.0, 40))).collect();
        let names = c.jobs.iter().map(|j| if j.1 > 1 { format!("{} {}", j.0, j.1) } else { j.0.clone() }).collect::<Vec<_>>().join(", ");
        let blocks_ = a.blocks.clone();
        let scene = a.scene.clone();
        let spot = |i: usize, name: String| draw(0.0, |_, _, _| {}).id(format!("tile-{i}")).name(name).tag("key").click(move |a| {
            if !pick(a, a.l.block.clone()) {
                open(a, i);
            }
        });
        let mut pic = draw(h, move |c, _, _| {
            if !scene.borrow().glides() {
                blocks_.borrow().paint(c, scene.borrow().now());
            }
        }).from(1).id(super::super::BLOCKS);
        pic.kids.push(spot(CHANGED, format!("{}Programs, {whole}.{list_} Open {}", mine(false), SHEETS[CHANGED].0)));
        pic.kids.push(spot(JOBS, if some {
            format!("{}Background jobs, {}{}: {names}{}. Open {}", mine(true), count(jobs, "job"), if low > 0 { format!(", {low} at low priority") } else { String::new() }, if c.more_jobs > 0 { format!(" and {} more", c.more_jobs) } else { String::new() }, SHEETS[JOBS].0)
        } else {
            // (the engine's list can have jobs that this reading of the programs does not have yet)
            let l = &status(a)["job_list"];
            let n = list(&l["jobs"]).iter().map(|j| f(&j["n"]) as usize).sum::<usize>() + list(&l["servers"]).len() + f(&l["more"]) as usize;
            format!("Background jobs: {}. Open {}", if !alive(a) || !l.is_object() { "not read now".into() } else if n > 0 { count(n, "job") } else { "none runs now".into() }, SHEETS[JOBS].0)
        }));
        let look = ctl(Look::Link, "programs-look", &format!("{} \u{25be}", a.l.tile.name()), |a| {
            let (t, p) = (Tile::ALL.iter().position(|x| x.0 == a.l.tile), Page::ALL.iter().position(|x| x.0 == a.l.layout));
            let l = vec![(Tile::ALL.iter().map(|x| format!("Programs: {}", x.2)).collect(), t.unwrap_or(0)), (Page::ALL.iter().map(|x| format!("Layout: {}", x.2)).collect(), p.unwrap_or(0))];
            a.choose_of("programs-look", l, |a, list, i| if list == 0 { a.set_tile(Tile::ALL[i].0) } else { a.set_layout(Page::ALL[i].0) });
        }).name(format!("Programs shown as {}, layout {}. Choose another look or layout", a.l.tile.name(), a.l.layout.name()));
        let head = row(0.0, vec![text("Programs", MD, C::T1).strong().one().hug().mid(), look.mid(), col(vec![]).star(), text(if all == 0 { none.into() } else { count2(all, "process", "processes") }, XS, C::T2).one().tab().hug().mid()]).top(SP1);
        col(vec![pic, head, row(0.0, Level::ALL.map(one).into())]).bg(C::S1).rad(8.0).pad(SP3, SP3, SP3, SP2).id(super::super::PROGRAMS).click(|a| {
            let at = a.now.mouse.and_then(|(x, y)| a.blocks.borrow().hit(x, y));
            if pick(a, at.clone()) {
                return;
            }
            let job = at.is_some_and(|k| a.blocks.borrow().is_job(&k));
            open(a, if job { JOBS } else { CHANGED });
        }).hits(|_, _| true)
    }
}
/// In the place of the orbit a press on a program shows what can be done with it. True: it did.
fn pick(a: &mut App, block: Option<String>) -> bool {
    let Some(p) = block.filter(|_| a.l.layout == Page::Sea).and_then(|k| a.blocks.borrow().program(&k)) else { return false };
    a.l.act = None;
    choose(a, &p);
    true
}
/// The CPU over the last hour, a mark where Paceline helped, a dot for now.
fn last_hour(a: &App, h: f32) -> Node {
    let now = a.time();
    let p: Vec<(f32, f32)> = a.d.hour.iter().map(|s| (((s.t0 - now + 3600.0) / 3600.0) as f32, (s.avg / 100.0) as f32)).filter(|x| x.0 >= 0.0).collect();
    let marks: Vec<f32> = a.d.full.iter().filter(|e| helps(e) && e.ts as f64 > now - 3600.0).map(|e| ((e.ts as f64 - now + 3600.0) / 3600.0) as f32).collect();
    let dot = load_now(a).map(|v| (v / 100.0) as f32);
    let of = number_of((p.iter().map(|x| ((x.0 * 300.0) as i32, (x.1 * 60.0) as i32)).collect::<Vec<_>>(), marks.iter().map(|x| (x * 300.0) as i32).collect::<Vec<_>>(), dot.map(|v| (v * 60.0) as i32)));
    draw(h, move |c, r, _| {
        let y = |v: f32| r.bottom() - v.clamp(0.0, 1.0) * r.h;
        c.fill(R::new(r.x, r.bottom() - 1.0, r.w, 1.0), C::Line);
        // a stretch without samples stays empty
        for part in p.chunk_by(|a, b| b.0 - a.0 < 90.0 / 3600.0).filter(|p| p.len() > 1) {
            let mut l = vec![(r.x + part[0].0 * r.w, r.bottom())];
            l.extend(part.iter().map(|q| (r.x + q.0 * r.w, y(q.1))));
            l.push((r.x + part[part.len() - 1].0 * r.w, r.bottom()));
            c.area(&l, C::Disc, 1.0);
        }
        for m in &marks {
            let x = within(r.x + m * r.w, r.x + 4.0, r.right() - 4.0);
            c.area(&[(x, r.bottom() - 8.0), (x - 4.0, r.bottom()), (x + 4.0, r.bottom())], C::Acc, 1.0);
        }
        if let Some(v) = dot {
            c.dot(r.right() - 3.0, within(y(v), r.y + 3.0, r.bottom() - 3.0), 3.0, C::T1);
        }
    }).from(of)
}
/// All of the memory as one bar: games, your jobs, apps, Windows, what else is in use; the rest is free.
fn memory(a: &App, h: f32) -> Node {
    let ram = &status(a)["ram"];
    let games = busy::game_names(a);
    let (used, total) = (num(&ram["used_mb"]).unwrap_or(0.0), num(&ram["total_mb"]).unwrap_or(0.0));
    let mut v = [0.0; 5];
    for g in &a.d.procs.groups {
        v[match busy::kind_of(g, &games).as_str() { "games" => 0, "jobs" => 1, "apps" => 2, _ => 3 }] += g.ram_mb;
    }
    let sum: f64 = v.iter().sum();
    // (what the programs hold can add up to more than Windows counts in use: they share some of it)
    if sum > used {
        v.iter_mut().for_each(|x| *x *= used / sum.max(1.0));
    }
    v[4] = (used - v.iter().sum::<f64>()).max(0.0);
    let part = v.map(|x| if total > 0.0 { (x / total) as f32 } else { 0.0 });
    draw(h, move |c, r, _| {
        let b = R::new(r.x, r.y + (r.h - 20.0) / 2.0, r.w, 20.0);
        c.round(b, 4.0, C::S3);
        let dark = c.dark;
        let mut x = b.x;
        for (p, role) in part.iter().zip([C::T1, C::Pc, blend(C::Pc, C::Ctrl, 0.6, dark), C::Ctrl, C::Disc]) {
            let w = p * b.w;
            if w >= 1.0 {
                c.round(R::new(x, b.y, (w - 1.0).max(1.0), b.h), 2.0, role);
            }
            x += w;
        }
    }).from(part.map(|x| (x * 200.0) as i32))
}
/// How often the PC was full or programs waited in each hour of the day; the hour that runs is amber.
fn columns(day: [Hour; 24], now: usize, h: f32) -> Node {
    draw(h, move |c, r, _| {
        let most = day.iter().map(|h| h.full + h.waited).max().unwrap_or(0).max(4) as f32;
        let w = r.w / 24.0;
        for (i, x) in day.iter().enumerate() {
            let at = r.x + i as f32 * w;
            c.fill(R::new(at, r.bottom() - 1.0, (w - 2.0).max(1.0), 1.0), C::Line);
            if x.full + x.waited > 0 {
                let t = ((x.full + x.waited) as f32 / most * (r.h - 3.0)).max(3.0);
                c.round(R::new(at, r.bottom() - 1.0 - t, (w - 2.0).max(1.0), t), 1.0, if i == now { C::Warn } else { C::Pc });
            }
        }
    }).from((day, now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Reply;
    use serde_json::json;
    use std::cell::RefCell;
    thread_local! { static ASKED: RefCell<(Vec<String>, usize)> = const { RefCell::new((vec![], usize::MAX)) }; }
    /// paceline.exe as a test sees it: what was asked, and from which one on it fails.
    fn cli(w: &[&str]) -> Reply {
        ASKED.with(|a| {
            let mut a = a.borrow_mut();
            a.0.push(w[1..].join(" "));
            let n = a.0.len();
            Reply { ok: n != a.1, err: if n == a.1 { "refused".into() } else { String::new() }, ..Default::default() }
        })
    }
    fn asked(fail_at: usize) -> Vec<String> {
        ASKED.with(|a| std::mem::replace(&mut *a.borrow_mut(), (vec![], fail_at)).0)
    }
    fn app() -> App {
        let mut a = super::super::super::render::orbit_app(1040.0);
        a.paceline = cli;
        asked(usize::MAX);
        a.build();
        a
    }
    fn all(n: &Node, o: &mut String) {
        *o += &(n.words() + "\n");
        n.kids.iter().for_each(|k| all(k, o));
    }
    fn read(a: &App) -> String {
        let mut o = String::new();
        all(&a.root, &mut o);
        o
    }
    fn on_ring(a: &App, key: &str) -> usize {
        ring_now(a, key)
    }
    /// The middle of a ring, on the page.
    fn at(a: &App, ring: usize) -> (f32, f32) {
        let r = a.scene.borrow().r;
        (r.x + r.w / 2.0 + (r.w.min(r.h) / 2.0 - 4.0) / 3.42 * orbit::RINGS[ring].0, r.y + r.h / 2.0)
    }
    fn pull(a: &mut App, key: &str, ring: usize, drop: bool) -> (bool, String) {
        let p = a.scene.borrow().place(key).unwrap();
        a.hold(key, (p.x, p.y));
        assert!(!drag_to(a, p.x + 2.0, p.y), "a press is no pull");
        let (x, y) = at(a, ring);
        assert!(drag_to(a, x, y));
        let said = a.scene.borrow().drag.as_ref().map(|d| (d.ok, d.words.clone())).unwrap();
        assert!(drag_end(a, drop) && !drag_end(a, drop));
        a.build();
        said
    }

    /// A pull sets the rule with the words "Your rules" has, says so before, and Undo gives back what was there.
    #[test]
    fn a_pull_sets_a_rule_and_undo_takes_it_back() {
        let mut a = app();
        assert_eq!(on_ring(&a, "python.exe"), NORMAL);
        // let go outside, or stopped with Escape: nothing
        let (ok, words) = pull(&mut a, "python.exe", SLOWED, false);
        assert!(ok && words == "Python will run slowed from now on: its priority goes below the others.", "{words}");
        pull(&mut a, "python.exe", NORMAL, true);
        assert!(asked(usize::MAX).is_empty() && a.l.back.is_none());
        pull(&mut a, "python.exe", SLOWED, true);
        assert_eq!(asked(usize::MAX), ["never python.exe", "edit python.exe --priority below_normal --never-slowed no"]);
        assert_eq!(on_ring(&a, "python.exe"), SLOWED);
        assert!(a.rect("orb-undo").is_some() && read(&a).contains("Python runs slowed from now on"));
        a.press("orb-undo");
        assert_eq!(asked(usize::MAX), ["remove python.exe"]);
        assert!(on_ring(&a, "python.exe") == NORMAL && a.rect("orb-undo").is_none(), "nothing to undo, no button");
        // a rule that does more keeps the rest, and gets its own priority back
        a.d.rules.as_mut().unwrap()["rules"].as_array_mut().unwrap().push(json!({"name": "node.exe", "kind": "custom", "from": "imported", "gets": ["Normal priority", "cores 0,1"], "priority": "normal", "cpu_set": "LIST:0,1", "never_slowed": false}));
        rules::move_to(&mut a, "node.exe", SLOWED);
        rules::take_back(&mut a);
        assert_eq!(asked(usize::MAX), ["edit node.exe --priority below_normal --never-slowed no", "edit node.exe --priority normal"]);
        assert_eq!(a.d.rules.as_ref().unwrap()["rules"].as_array().unwrap().iter().find(|r| r["name"] == "node.exe").unwrap()["cpu_set"], "LIST:0,1");
    }
    /// Half of a change never stays, and an Undo never writes over a newer rule.
    #[test]
    fn a_refused_step_leaves_nothing_behind() {
        let mut a = app();
        asked(2);
        rules::move_to(&mut a, "python.exe", SLOWED);
        assert_eq!(asked(usize::MAX), ["never python.exe", "edit python.exe --priority below_normal --never-slowed no", "remove python.exe"]);
        assert!(a.l.back.is_none() && a.l.say == "Not saved: refused" && on_ring(&a, "python.exe") == NORMAL);
        rules::move_to(&mut a, "python.exe", SLOWED);
        asked(1);
        rules::take_back(&mut a);
        assert!(a.l.back.is_some() && a.l.say.contains("Not undone: refused"), "it can be tried again");
        asked(usize::MAX);
        a.d.rules.as_mut().unwrap()["rules"].as_array_mut().unwrap().iter_mut().for_each(|r| r["priority"] = "high".into());
        rules::take_back(&mut a);
        assert!(asked(usize::MAX).is_empty() && a.l.say.contains("was changed since"), "{}", a.l.say);
    }
    /// Who must not be slowed stays, says why, and nothing is asked of paceline.exe; the button is not there either.
    #[test]
    fn a_program_that_must_not_be_slowed_stays_and_says_why() {
        let mut a = app();
        let st = |a: &mut App, k: &str, v: Value| a.d.reply["status"][k] = v;
        for (e, why) in [("MsMpEng.exe", "part of Windows"), ("System", "part of Windows"), ("ctfmon.exe", "type or click"), ("steam.exe", "the games it starts"), ("obs64.exe", "a recording"), ("paceline-fans.exe", "Paceline itself"), ("music.exe", "marked it Never touch")] {
            let w = rules::plan(&a, e, SLOWED).unwrap_err();
            assert!(w.contains(why) && w.contains("stays normal"), "{e}: {w}");
            rules::move_to(&mut a, e, SLOWED);
        }
        let (ok, words) = pull(&mut a, "msmpeng.exe", SLOWED, true);
        assert!(!ok && words.contains("part of Windows") && a.l.say == words);
        // Paused is Paceline's own
        assert!(!pull(&mut a, "python.exe", PAUSED, true).0);
        st(&mut a, "games", json!(["python.exe"]));
        assert!(rules::plan(&a, "python.exe", SLOWED).unwrap_err().contains("it is a game"));
        st(&mut a, "games", json!([]));
        let rule = |never: bool| json!([{"name": "pyth*.exe", "kind": "custom", "from": "app", "gets": [], "priority": null, "cpu_set": null, "never_slowed": never}]);
        a.d.rules.as_mut().unwrap()["rules"] = rule(true);
        assert!(rules::plan(&a, "python.exe", SLOWED).unwrap_err().contains("never slowed"), "a rule for a pattern counts too");
        a.d.rules.as_mut().unwrap()["rules"] = rule(false);
        assert!(rules::plan(&a, "python.exe", SLOWED).is_ok());
        // the rules are switched off: one would do nothing
        a.d.rules.as_mut().unwrap()["goals"][2]["on"] = false.into();
        assert!(rules::plan(&a, "python.exe", SLOWED).unwrap_err().contains("switched off"));
        a.d.rules = None;
        assert!(rules::plan(&a, "python.exe", SLOWED).unwrap_err().contains("not read yet"));
        assert!(asked(usize::MAX).is_empty());
    }
    /// The programs Paceline slowed keep their whole name.
    #[test]
    fn a_name_with_spaces_is_one_program() {
        let mut a = app();
        let calmed = json!(["Docker Desktop.exe (3 processes): 31% CPU", "Tool (x86) 2.1.exe: 20% CPU"]);
        a.d.reply["status"]["choke"]["now"] = json!({"ts": 1, "kinds": ["cpu"], "words": "the CPU is full (90%)", "calmed": calmed});
        a.d.reply["status"]["cpu_total"] = 90.0.into();
        a.d.reply["status"]["choke"]["active"] = json!(["cpu"]);
        let m = model(&a, R::new(0.0, 0.0, 600.0, 600.0));
        assert_eq!(words(&a, &m).1, "The CPU is full (90%). Paceline slowed Docker Desktop and Tool (x86) 2.1.");
    }
    fn lay(a: &mut App, exe: &str, more: Value) {
        let mut p = a.d.procs.to_json();
        let g = p["groups"].as_array_mut().unwrap().iter_mut().find(|g| g["name"] == exe).unwrap();
        more.as_object().unwrap().iter().for_each(|(k, v)| g[k] = v.clone());
        a.d.procs = std::sync::Arc::new(super::super::super::procs::Usage::from_json(&p));
        a.build();
    }
    /// A program Paceline cannot open stays and says why; a rule it has already does not put it on Slowed either.
    #[test]
    fn a_program_with_more_rights_is_never_slowed() {
        let slow = json!({"name": "python.exe", "kind": "custom", "from": "app", "gets": ["Below normal priority"], "priority": "below_normal", "cpu_set": null, "never_slowed": false});
        // Windows hides its path, or tells it and still lets nobody change it
        for more in [json!({"path_why": "Path unknown: Windows denied Paceline a look (the program runs as administrator or as another user)"}), json!({"count": 2, "locked": 2})] {
            let mut a = app();
            lay(&mut a, "python.exe", more.clone());
            let (ok, words) = pull(&mut a, "python.exe", SLOWED, true);
            assert!(!ok && words.contains("stays normal: it runs as administrator or as another user") && a.l.say == words, "{words}");
            a.press("orb-python.exe");
            assert!(a.rect("orb-move").is_none() && read(&a).contains("runs as administrator"));
            a.d.rules.as_mut().unwrap()["rules"].as_array_mut().unwrap().push(slow.clone());
            a.build();
            assert_eq!(on_ring(&a, "python.exe"), NORMAL);
            assert!(!read(&a).contains("Slowed. "));
            assert!(asked(usize::MAX).is_empty());
            // it was started again with more rights after the pull: the card says so
            let mut a = app();
            rules::move_to(&mut a, "python.exe", SLOWED);
            lay(&mut a, "python.exe", more);
            let o = read(&a);
            assert!(on_ring(&a, "python.exe") == NORMAL && o.contains("The rule for Python is saved") && o.contains("runs as administrator") && !o.contains("from now on"), "{o}");
        }
        // only some of them: the rest is slowed, and that is said
        let mut a = app();
        lay(&mut a, "python.exe", json!({"count": 3, "locked": 1}));
        let (ok, words) = pull(&mut a, "python.exe", SLOWED, true);
        assert!(ok && words.contains("1 of its 3 processes stay as they are") && on_ring(&a, "python.exe") == SLOWED, "{words}");
    }
    /// The engine tried the rule and was refused, for any reason: the ring follows what it wrote, not the rule.
    #[test]
    fn a_rule_the_engine_could_not_carry_out_slows_nobody() {
        for (kind, pid, ring) in [("failed", 5, NORMAL), ("denied", 5, NORMAL), ("failed", 6, SLOWED), ("live", 5, SLOWED)] {
            let mut a = app();
            rules::move_to(&mut a, "python.exe", SLOWED);
            let mut p = (*a.d.procs).clone();
            p.groups.iter_mut().find(|g| g.name == "python.exe").unwrap().pids = vec![5];
            a.d.procs = std::sync::Arc::new(p);
            let d = paceline::util::test_dir("around-refused");
            std::fs::create_dir_all(d.join("store")).unwrap();
            let now = a.time();
            std::fs::write(d.join("store").join(format!("journal-{}.jsonl", paceline::util::day_string(now as u64 - 5))), json!({"id": 1, "ts": now as u64 - 5, "pid": pid, "exe": "python.exe", "kind": kind, "feature": "rules", "reason": "rule python.exe", "action": {"priority": "below_normal"}, "undo_of": null}).to_string() + "\n").unwrap();
            a.d.ov = std::sync::Arc::new(super::super::super::history::Store::default().overview(&d, now));
            a.build();
            let o = read(&a);
            assert_eq!((on_ring(&a, "python.exe"), o.contains("was refused"), o.contains("from now on")), (ring, ring == NORMAL, ring == SLOWED), "{kind} {pid}: {o}");
        }
    }
    /// Undo gives a rule its old note back, with the day it was added.
    #[test]
    fn undo_keeps_the_note_of_a_rule() {
        let note = "added in the app on 2026-12-20: below normal priority";
        for cores in [Value::Null, "LIST:0,1".into()] {
            let mut a = app();
            let was = json!({"name": "python.exe", "kind": "custom", "from": "app", "gets": ["Below normal priority"], "priority": "below_normal", "cpu_set": cores, "never_slowed": false, "note": note});
            a.d.rules.as_mut().unwrap()["rules"].as_array_mut().unwrap().push(was.clone());
            rules::move_to(&mut a, "python.exe", NORMAL);
            asked(usize::MAX);
            rules::take_back(&mut a);
            let last = asked(usize::MAX).pop().unwrap();
            assert!(last.contains("--priority below_normal") && last.ends_with(&format!("--note {note}")), "{last}");
            assert!(a.d.rules.as_ref().unwrap()["rules"].as_array().unwrap().contains(&was));
        }
    }
    /// From the ring Slowed back to Normal: a rule that slows goes; what Paceline slows is never slowed again.
    #[test]
    fn back_to_normal_takes_the_rule_or_makes_it_never_slowed() {
        let mut a = app();
        let slow = |e: &str| super::super::super::history::open_row(&json!({"ts": 1, "exe": e, "pid": 5, "feature": "calm", "action": {"restrain": "calm"}}));
        let mut ov = (*a.d.ov).clone();
        ov.open = vec![slow("Chat.exe")];
        a.d.ov = std::sync::Arc::new(ov);
        a.build();
        assert_eq!(on_ring(&a, "chat.exe"), SLOWED);
        assert!(pull(&mut a, "chat.exe", NORMAL, true).1.contains("will never be slowed"));
        a.press("orb-undo");
        assert_eq!(asked(usize::MAX), ["never chat.exe", "remove chat.exe"]);
        // by its rule, and by the keyboard: press it, then its button
        rules::move_to(&mut a, "python.exe", SLOWED);
        a.l.back = None;
        a.build();
        asked(usize::MAX);
        a.press("orb-python.exe");
        a.press("orb-move");
        a.press("orb-undo");
        assert_eq!(asked(usize::MAX), ["remove python.exe", "never python.exe", "edit python.exe --priority below_normal --never-slowed no"]);
        assert_eq!(on_ring(&a, "python.exe"), SLOWED);
    }
    /// The biggest ones by name, the others as one dot a ring with their number; none is left out, none is there twice.
    #[test]
    fn many_programs_are_a_few_and_a_number() {
        let mut a = app();
        let o = a.d.reply["states"]["many"].clone();
        a.d.procs = std::sync::Arc::new(super::super::super::procs::Usage::from_json(&o["procs"]));
        for w in [380.0, 632.0] {
            let r = R::new(0.0, 0.0, w, w);
            let m = model(&a, r);
            assert!(m.progs.len() <= orbit::room(r), "{}", m.progs.len());
            let n: usize = m.progs.iter().map(|p| p.more.max(1)).sum();
            assert_eq!(n, a.d.procs.groups.len() - 1, "all but the one in the middle");
            assert!(!m.progs.iter().any(|p| p.key == "editor.exe") && m.who == "Editor");
            let sum: f32 = m.progs.iter().map(|p| p.share).sum();
            let real = a.d.procs.groups.iter().filter(|g| g.name != "editor.exe").map(|g| g.cores).sum::<f64>() / 16.0;
            assert!((sum as f64 - real).abs() < 1e-4, "the sizes are the real shares: {sum} {real}");
        }
    }
    /// What the page listed before is behind the tiles, each with its way back; and the tab closes it.
    #[test]
    fn all_of_the_old_page_is_behind_the_tiles() {
        let mut a = app();
        let want: [&[&str]; 8] = [&["What uses the CPU now", "Cores", "What uses the memory now", "Live 6m", "7d"], &["What holds the most memory"], &["Did your PC choke today?"], &["Your background jobs", "Never pause this"], &["What's impacted now", "Changes and undos, last 24 h"], &["Needs your action", "Needs your attention"], &["Your rules and goals", "What it's doing now", "Health at a glance", "What the colours mean", "Changes in place now"], &["Restart Explorer"]];
        for (i, w) in want.iter().enumerate() {
            a.press(&format!("tile-{i}"));
            let o = read(&a);
            w.iter().for_each(|w| assert!(o.contains(w), "{i}: {w}"));
            if i % 2 == 0 { a.press("sheet-close") } else { a.press("tab-0") }
            assert!(a.l.sheet.is_none() && a.rect(STAGE).is_some());
        }
    }
    /// All eight tiles are in sight in a window of the usual size, whatever the card over them says.
    #[test]
    fn no_tile_is_cut_off_at_the_usual_size() {
        let mut a = app();
        for state in ["", "full", "helped", "many", "bare", "pressed", "undo"] {
            let mut b = app();
            if let Some(o) = a.d.reply["states"][state]["status"].as_object() {
                o.iter().for_each(|(k, v)| b.d.reply["status"][k] = v.clone());
            }
            match state {
                "pressed" => b.press("orb-python.exe"),
                "undo" => rules::move_to(&mut b, "python.exe", SLOWED),
                _ => {}
            }
            b.build();
            for i in 0..8 {
                let r = b.rect(&format!("tile-{i}")).unwrap();
                assert!(r.bottom() <= b.shown_h() && r.right() <= b.w, "{state}: tile {i} ends at {}", r.bottom());
            }
            assert!(b.height <= b.shown_h() + 0.5, "{state}: {} high", b.height);
        }
        // no empty room for an Undo that is not there
        a.build();
        assert!(a.rect("orb-undo").is_none() && a.rect("orb-felt").is_none() && !read(&a).contains("Nothing to undo"));
    }
    fn open_rows(a: &mut App, rows: Vec<Value>) {
        let mut ov = (*a.d.ov).clone();
        ov.open = rows.iter().map(super::super::super::history::open_row).collect();
        a.d.ov = std::sync::Arc::new(ov);
        a.build();
    }
    /// What a rule cannot end stays where it is and says why: a pause, and the low priority of a background job, which is how it
    /// always runs.
    #[test]
    fn what_no_rule_ends_is_refused() {
        let mut a = app();
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "python.exe", "pid": 5, "feature": "hold", "action": "suspend"}), json!({"ts": 1, "exe": "node.exe", "pid": 6, "feature": "jobs", "action": {"restrain": "full"}})]);
        assert_eq!((on_ring(&a, "python.exe"), on_ring(&a, "node.exe")), (PAUSED, NORMAL));
        for (key, ring, why) in [("python.exe", NORMAL, "is paused now"), ("python.exe", SLOWED, "is paused now"), ("node.exe", SLOWED, "one of your background jobs")] {
            let (ok, words) = pull(&mut a, key, ring, true);
            assert!(!ok && words.contains(why) && a.l.say == words && a.l.back.is_none(), "{key}: {words}");
        }
        assert!(asked(usize::MAX).is_empty());
        a.press("orb-python.exe");
        assert!(a.rect("orb-move").is_none() && a.rect("orb-close").is_some() && read(&a).contains("is paused now"));
    }
    /// No word that a rule works while none does: every way Paceline can stand still, for a pull, the button, the ring a saved
    /// rule puts a program on, and the card of a pull that was made before it stopped.
    #[test]
    fn a_pull_promises_only_what_happens_now() {
        type Set = fn(&mut App);
        let states: [(&str, Set, Option<&str>, &str); 8] = [
            ("works", |_| {}, None, "runs slowed from now on"),
            ("off", |a| (a.d.on, a.d.up, a.d.tried) = (false, false, true), Some("Paceline is off"), "once Paceline is on"),
            ("turning off", |a| (a.d.on, a.d.up, a.d.tried) = (false, true, true), Some("Paceline is off"), "once Paceline is on"),
            ("not running", |a| (a.d.on, a.d.up, a.d.tried) = (true, false, true), Some("Paceline is not running"), "once Paceline runs again"),
            ("not asked yet", |a| (a.d.on, a.d.up, a.d.tried) = (true, false, false), Some("Paceline is starting"), "once Paceline has started"),
            ("starting", |a| a.d.reply["status"]["modes"] = Value::Null, Some("Paceline is starting"), "once Paceline has started"),
            ("only watching", |a| a.d.reply["status"]["modes"]["rules"] = "shadow".into(), Some("only watches now"), "once Paceline acts by your rules again"),
            ("the goal is off", |a| a.d.rules.as_mut().unwrap()["goals"][2]["on"] = false.into(), Some("switched off"), "once Paceline acts by your rules again"),
        ];
        for (n, set, why, card) in states {
            // pulled, pressed, and asked for from the other side
            let mut a = app();
            set(&mut a);
            a.build();
            let (ok, words) = pull(&mut a, "python.exe", SLOWED, true);
            assert_eq!((ok, asked(usize::MAX).is_empty(), a.l.back.is_none()), (why.is_none(), why.is_some(), why.is_some()), "{n}: {words}");
            if let Some(w) = why {
                assert!(words.contains(w) && a.l.say == words && !read(&a).contains("from now on"), "{n}: {words}");
                a.press("orb-python.exe");
                assert!(a.rect("orb-move").is_none() && a.rect("orb-close").is_some() && read(&a).contains(w), "{n}");
                assert!(alive(&a) || rules::plan(&a, "python.exe", NORMAL).unwrap_err().contains(w), "{n}");
            }
            // it stopped after the pull; then it works again
            let mut a = app();
            let ok = (a.d.on, a.d.up, a.d.tried, a.d.reply["status"]["modes"].clone());
            rules::move_to(&mut a, "python.exe", SLOWED);
            asked(usize::MAX);
            set(&mut a);
            a.build();
            assert_eq!(on_ring(&a, "python.exe"), if why.is_some() { NORMAL } else { SLOWED }, "{n}");
            let o = read(&a);
            assert!(o.contains(card) && a.rect("orb-undo").is_some() && (why.is_none() || !o.contains("from now on")), "{n}: {o}");
            (a.d.on, a.d.up, a.d.tried, a.d.reply["status"]["modes"]) = ok;
            a.d.rules.as_mut().unwrap()["goals"][2]["on"] = true.into();
            a.build();
            assert!(on_ring(&a, "python.exe") == SLOWED && read(&a).contains("runs slowed from now on"), "{n}");
            a.press("orb-undo");
            assert_eq!(asked(usize::MAX), ["remove python.exe"], "{n}");
        }
    }
    /// The card of each kind of pull, in each way Paceline can stop after it: it names a rule only when there is one, and
    /// waits for Paceline only when Paceline has something to do.
    #[test]
    fn the_card_of_a_pull_stays_true_when_paceline_stops() {
        type Set = fn(&mut App);
        let stops: [Set; 7] = [
            |_| {},
            |a| (a.d.on, a.d.up) = (false, false),
            |a| (a.d.on, a.d.up) = (false, true),
            |a| (a.d.on, a.d.up, a.d.tried) = (true, false, true),
            |a| a.d.reply["status"]["modes"] = Value::Null,
            |a| a.d.reply["status"]["modes"]["rules"] = "shadow".into(),
            |a| a.d.rules.as_mut().unwrap()["goals"][2]["on"] = false.into(),
        ];
        let rule = |gets: Value, cores: Value| json!({"name": "python.exe", "kind": "custom", "from": "app", "gets": gets, "priority": "below_normal", "cpu_set": cores, "never_slowed": false});
        let (only, more) = (rule(json!(["Below normal priority"]), Value::Null), rule(json!(["Below normal priority", "cores 0,1"]), "LIST:0,1".into()));
        // (its rule before, slowed by Paceline, the ring it goes to, the card's words, is a rule left, does it wait for Paceline)
        for (was, calm, ring, title, left, waits) in [
            (None, false, SLOWED, "Python runs slowed from now on", true, true),
            (Some(only), false, NORMAL, "Python runs as Windows sets it again", false, false),
            (Some(more), false, NORMAL, "Python runs as Windows sets it again", true, false),
            (None, true, NORMAL, "Python is never slowed from now on", true, false),
        ] {
            for (i, stop) in stops.iter().enumerate() {
                let mut a = app();
                a.d.tried = true;
                a.d.rules.as_mut().unwrap()["rules"].as_array_mut().unwrap().extend(was.clone());
                if calm {
                    open_rows(&mut a, vec![json!({"ts": 1, "exe": "python.exe", "pid": 5, "feature": "calm", "action": {"restrain": "calm"}})]);
                }
                rules::move_to(&mut a, "python.exe", ring);
                assert_eq!(a.d.rules.as_ref().unwrap()["rules"].as_array().unwrap().iter().any(|r| r["name"] == "python.exe"), left, "{title}");
                stop(&mut a);
                a.build();
                let o = read(&a);
                let wait = waits && i > 0;
                assert_eq!((o.contains(title), o.contains("The rule for Python is saved"), o.contains("It works")), (!wait, wait, wait), "{title}, stop {i}: {o}");
                assert_eq!((o.contains("It is in Your rules now."), o.contains("Its rule is gone from Your rules.")), (left && !wait, !left), "{title}, stop {i}: {o}");
                assert!(a.rect("orb-undo").is_some());
            }
        }
    }
    /// The pressed one ends, or the one the pointer rests on: the circle goes on.
    #[test]
    fn a_program_that_ends_lets_the_circle_go() {
        for press in [true, false] {
            let mut a = app();
            if press { a.press("orb-python.exe") } else { a.look("orb-python.exe", "") }
            a.scene.borrow_mut().hold = !press;
            a.build();
            assert!(a.scene.borrow().wait(1.0).is_none(), "it waits");
            let mut p = (*a.d.procs).clone();
            p.groups.retain(|g| g.name != "python.exe");
            a.d.procs = std::sync::Arc::new(p);
            a.build();
            (0..100).for_each(|_| a.scene.borrow_mut().step(0.1));
            assert!(a.l.sel.is_empty() && a.scene.borrow().wait(1.0).is_some(), "{press}");
        }
    }
    /// "History" shows the program it was pressed on, however little it uses; closed again it is one of the rest.
    #[test]
    fn history_opens_the_row_of_its_program() {
        let mut a = app();
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "helper0.exe", "pid": 5, "feature": "calm", "action": {"restrain": "calm"}})]);
        a.press("orb-helper0.exe");
        a.press("orb-more");
        assert!(a.now.focus == "row-proc:helper0.exe" && a.rect("row-proc:helper0.exe").is_some() && read(&a).contains("Paceline's change in place now"));
        a.press("row-proc:helper0.exe");
        assert!(a.rect("row-proc:helper0.exe").is_none());
    }
    /// A reading that is missing is no good news.
    #[test]
    fn nothing_is_said_that_was_not_read_or_counted() {
        let mut a = app();
        a.d.reply["status"]["choke"]["late_ms"] = Value::Null;
        a.d.reply["status"]["job_list"] = Value::Null;
        a.build();
        let o = read(&a);
        assert!(o.contains("Calm") && o.contains("as they like") && !o.contains("Nothing waits") && !o.contains("No jobs") && !o.contains("none runs now"), "{o}");
        a.d.reply["status"]["cpu_total"] = Value::Null;
        a.d.procs = Default::default();
        a.build();
        let o = read(&a);
        assert!(!o.contains("Calm") && o.contains("How long programs wait is not read now."), "{o}");
    }
    /// The tile "Programs": its line counts every program once, a job's low priority is no change, a press on a job opens the
    /// jobs and on another block what is changed, and the keyboard reaches both with the words of each block.
    #[test]
    fn the_programs_tile_says_and_opens_what_the_two_did() {
        let mut a = app();
        // (its blocks are looked for by their places: the look with blocks)
        a.l.tile = Tile::Blocks;
        let n: usize = a.d.procs.groups.iter().map(|g| g.count).sum();
        a.d.reply["status"]["hold_state"]["low_priority"] = 29.into();
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "node.exe", "pid": 6, "n": 16, "feature": "jobs", "action": {"restrain": "full"}})]);
        let says = |a: &App, slow: usize, still: usize| {
            let (l, o) = (levels(a), format!("{} {}", named(a, "tile-4"), named(a, "tile-3")));
            assert!(l.len() == 5 && l.iter().map(|x| x.0).sum::<usize>() == n && (l[3].0, l[4].0) == (slow, still) && l[0].0 > 0 && l[2].0 > 0, "{l:?}");
            assert!(o.contains(&format!("{n} processes: {} first, {} normal, {} lowered, {slow} slowed, {still} paused", l[0].0, l[1].0, l[2].0)) && o.contains("29 at low priority") && !o.contains("jobs at low priority"), "{o}");
        };
        says(&a, 0, 0);
        let places = |a: &App| levels(a).iter().map(|l| (l.1.x, l.1.w)).collect::<Vec<_>>();
        let was = places(&a);
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "chat.exe", "pid": 5, "feature": "calm", "reason": "game.exe runs and goes first", "action": {"restrain": "calm"}}), json!({"ts": 1, "exe": "browser.exe", "pid": 5, "feature": "restraint", "action": {"cpu_sets": [256, 257]}})]);
        says(&a, 1, 0);
        assert!(a.blocks.borrow().boxes().iter().any(|b| b.0.starts_with("browser.exe") && b.2 == Kind::Moved), "moved is normal, with an edge");
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "python.exe", "pid": 5, "feature": "hold", "reason": "game running (game.exe)", "action": "suspend"})]);
        says(&a, 0, 1);
        assert!(was == places(&a) && was.iter().all(|x| (x.1 - was[0].1).abs() < 0.6), "five equal columns, and no number moves another one: {was:?}");
        // (what is pointed at, pressed and read out is what is seen: the change is over first)
        let over = a.scene.borrow().now() + 2.0;
        a.scene.borrow_mut().fixed = Some(over);
        a.sync();
        let key = |a: &App, exe: &str| a.blocks.borrow().boxes().iter().find(|b| b.0.starts_with(&format!("{exe}/")) || b.0 == exe).unwrap().0.clone();
        let words = a.blocks.borrow().words(&key(&a, "python.exe")).join(" | ");
        assert!(words.contains("of the CPU over the last minute") && words.contains("Paused: a game was running"), "{words}");
        for (exe, sheet) in [("node.exe", JOBS), ("chat.exe", CHANGED)] {
            let r = a.blocks.borrow().place(&key(&a, exe)).unwrap();
            a.now.mouse = Some((r.x + r.w / 2.0, r.y + r.h / 2.0));
            a.press(super::super::super::PROGRAMS);
            assert_eq!(a.l.sheet, Some(sheet), "{exe}");
            a.press("sheet-close");
        }
        // the keyboard: a control for each, the arrows go through its blocks
        for (id, job) in [("tile-3", true), ("tile-4", false)] {
            assert!(a.stops().iter().any(|s| s == id));
            a.look("", id);
            assert!(key_(&mut a, 0x27) && key_(&mut a, 0x27));
            let k = a.l.block.clone().unwrap();
            assert_eq!(a.blocks.borrow().is_job(&k), job, "{k}");
            a.build();
            let mut name = String::new();
            a.root.walk(&mut |n| {
                if n.id == id {
                    name = n.name.clone();
                }
                true
            });
            assert!(name.contains("over the last minute") && name.contains("Open "), "{name}");
            assert!(key_(&mut a, 0x1B) && a.l.block.is_none());
        }
    }
    /// What a screen reader says of a control.
    fn named(a: &App, id: &str) -> String {
        let mut t = String::new();
        a.root.walk(&mut |n| {
            if n.id == id {
                t = n.name.clone();
            }
            true
        });
        t
    }
    /// The five columns under the programs: their number and their place.
    fn levels(a: &App) -> Vec<(usize, R)> {
        Level::ALL.map(|l| {
            let mut v = (0, R::default());
            a.root.walk(&mut |n| {
                if n.id == format!("level-{}", l.word()) {
                    v = (n.kids[0].words().parse().unwrap(), n.r);
                }
                true
            });
            v
        }).into()
    }
    /// The same in the water: a press on a bubble or a speck, and the keyboard; who goes first and who is lowered is said.
    #[test]
    fn the_water_says_and_opens_the_same() {
        for tile in [Tile::Quiet, Tile::Floor] {
            let mut a = app();
            a.l.tile = tile;
            open_rows(&mut a, vec![json!({"ts": 1, "exe": "node.exe", "pid": 6, "n": 16, "feature": "jobs", "action": {"restrain": "full"}})]);
            let o = format!("{} {}", named(&a, "tile-4"), named(&a, "tile-3"));
            assert!(o.contains(" First: ") && o.contains(" Lowered: ") && o.contains("Editor") && o.contains("Node 16"), "{o}");
            let keys: Vec<(String, bool)> = [false, true].into_iter().flat_map(|job| {
                let k = a.blocks.borrow().beside(job, None, 1).unwrap();
                [(k, job)]
            }).collect();
            for (k, job) in keys {
                assert!(a.blocks.borrow().is_job(&k) == job && a.blocks.borrow().program(&k).is_some(), "{k}");
                let r = a.blocks.borrow().place(&k).unwrap();
                a.now.mouse = Some((r.x + r.w / 2.0, r.y + r.h / 2.0));
                a.press(super::super::super::PROGRAMS);
                assert_eq!(a.l.sheet, Some(if job { JOBS } else { CHANGED }), "{tile:?} {k}");
                a.press("sheet-close");
                let id = if job { "tile-3" } else { "tile-4" };
                a.look("", id);
                assert!(key_(&mut a, 0x27) && a.l.block.is_some());
                a.build();
                assert!(named(&a, id).contains("over the last minute"));
                assert!(key_(&mut a, 0x1B) && a.l.block.is_none());
            }
        }
    }
    /// Every text of the page with its place.
    fn texts(a: &App) -> Vec<(String, R)> {
        let mut v = vec![];
        a.root.walk(&mut |n| {
            if n.kids.is_empty() && n.tag != "key" && !n.words().is_empty() && n.r.h > 0.0 {
                v.push((n.words(), n.r));
            }
            true
        });
        v
    }
    /// Every layout with every ring in every usual window: no text is on another one or beside the page, every tile is there
    /// and apart from the others, each number is there once, the programs have their least height, and in the owner's window
    /// nothing scrolls.
    #[test]
    fn every_layout_fits_every_window() {
        for (page, ..) in Page::ALL {
            for (w, h) in super::super::super::render::WINDOWS {
                for ring in super::super::super::ring::ALL.map(|x| x.0) {
                    for state in ["", "full", "pressed", "undo"] {
                        let mut a = super::super::super::render::orbit_app(w);
                        a.paceline = cli;
                        (a.view_h, a.l.layout, a.l.ring) = (h, page, ring);
                        a.d.disk = Some(12.0);
                        let what = format!("{page:?} {w} {ring:?} {state}");
                        if state == "full" {
                            let o = a.d.reply["states"]["full"]["status"].clone();
                            o.as_object().unwrap().iter().for_each(|(k, v)| a.d.reply["status"][k] = v.clone());
                        }
                        a.build();
                        match state {
                            "pressed" => choose(&mut a, "python.exe"),
                            "undo" => rules::move_to(&mut a, "python.exe", SLOWED),
                            _ => {}
                        }
                        a.build();
                        let t = texts(&a);
                        for (i, (s, r)) in t.iter().enumerate() {
                            assert!(r.x >= -0.5 && r.right() <= w + 0.5, "{what}: {s} {r:?}");
                            for (o, q) in &t[i + 1..] {
                                assert!(!r.grown(-0.6).meets(&q.grown(-0.6)), "{what}: {s} is on {o}");
                            }
                        }
                        let tiles: Vec<R> = [LOAD, MEMORY, FULL, NEEDS, PARTS, EXPLORER].map(|i| a.rect(&format!("tile-{i}")).unwrap_or_else(|| panic!("{what}: no {i}"))).into_iter().chain([a.rect(super::super::super::PROGRAMS).unwrap()]).collect();
                        for (i, r) in tiles.iter().enumerate() {
                            assert!(r.w > 100.0 && tiles[i + 1..].iter().all(|q| !r.meets(q)), "{what}: tile {i} {r:?}");
                        }
                        assert!(a.rect("tile-3").is_some() && a.rect("tile-4").is_some() && a.rect("programs-look").is_some(), "{what}");
                        let pic = a.blocks.borrow().next.as_ref().map(|_| a.rect(super::super::super::BLOCKS).unwrap()).or(a.rect(super::super::super::BLOCKS)).unwrap();
                        assert!(pic.h >= SEA, "{what}: {}", pic.h);
                        if w < 420.0 {
                            assert_eq!(pic.h, SEA, "{what}");
                        }
                        assert_eq!(a.rect(STAGE).is_some(), page != Page::Sea, "{what}");
                        if state.is_empty() && w >= BESIDE {
                            assert!(a.height <= h + 0.5, "{what}: {} of {h}", a.height);
                        }
                        // each number once, on a gauge or in a tile
                        let mut said: Vec<String> = t.iter().map(|x| x.0.clone()).collect();
                        if page != Page::Sea {
                            said.extend(outer(&a).dials.iter().map(|d| d.said.clone()));
                        }
                        let st = status(&a);
                        let one = |k: &str| f(&st[k]);
                        for v in [format!("{:.0}%", one("cpu_total")), format!("{:.0}%", f(&st["ram"]["pct"])), format!("{:.0}%", one("gpu")), "12%".into(), format!("{:.0} °C", one("temp_cpu")), format!("{:.0} °C", one("temp_gpu"))] {
                            if state.is_empty() {
                                let n = said.iter().filter(|s| s.split([' ', ',']).collect::<Vec<_>>().join(" ").split("  ").any(|p| p.trim() == v)).count();
                                assert_eq!(n, 1, "{what}: {v} in {said:?}");
                            }
                        }
                    }
                }
            }
        }
    }
    /// What can be done with a program is there without the orbit too: a press on it in the picture shows its card.
    #[test]
    fn big_sea_keeps_every_way() {
        let mut a = app();
        a.l.layout = Page::Sea;
        a.build();
        for (i, w) in [(LOAD, "What uses the CPU now"), (MEMORY, "What holds the most memory"), (FULL, "Did your PC choke today?"), (JOBS, "Your background jobs"), (CHANGED, "What's impacted now"), (NEEDS, "Needs your action"), (PARTS, "Your rules and goals"), (EXPLORER, "Restart Explorer")] {
            a.press(&format!("tile-{i}"));
            assert!(read(&a).contains(w), "{i}");
            a.press("sheet-close");
        }
        for id in ["now-cpu", "now-graphics", "now-disk", "now-answer"] {
            a.press(id);
            assert_eq!(a.l.sheet, Some(LOAD), "{id}");
            a.press("sheet-close");
        }
        let k = {
            let b = a.blocks.borrow();
            let l: Vec<String> = [false, true].into_iter().flat_map(|job| {
                let b = &b;
                (0..60).scan(None::<String>, move |k, _| {
                    *k = b.beside(job, k.as_deref(), 1);
                    k.clone()
                })
            }).collect();
            l.into_iter().find(|k| b.program(k).as_deref() == Some("python.exe")).unwrap()
        };
        let r = a.blocks.borrow().place(&k).unwrap();
        a.now.mouse = Some((r.x + r.w / 2.0, r.y + r.h / 2.0));
        a.press(super::super::super::PROGRAMS);
        assert!(a.l.sheet.is_none() && a.l.sel == "python.exe" && a.rect("orb-move").is_some());
        asked(usize::MAX);
        a.press("orb-move");
        assert!(asked(usize::MAX)[0].contains("python.exe") && a.rect("orb-undo").is_some());
        a.press("orb-undo");
        // the keyboard: the arrows go to it, Enter is the press
        a.look("", "tile-4");
        a.l.block = Some(k);
        a.press("tile-4");
        assert_eq!(a.l.sel, "python.exe");
    }
    /// The keyboard goes through a layout as it is read: from the top down, the left part before the right one.
    #[test]
    fn the_keyboard_follows_the_layout() {
        for (page, first, then) in [(Page::Tidy, "orbit-ring", "tile-0"), (Page::Wide, "tile-0", "tile-4"), (Page::Sea, "tile-4", "now-cpu")] {
            let mut a = app();
            a.l.layout = page;
            a.build();
            let l = a.stops();
            let at = |id: &str| l.iter().position(|s| s == id).unwrap_or_else(|| panic!("{page:?}: {id} in {l:?}"));
            assert!(at(first) < at(then) && at("tile-0") < at("tile-2") && at("tile-2") < at("tile-5"), "{page:?}: {l:?}");
        }
    }
    fn key_(a: &mut App, k: u16) -> bool {
        key(a, k)
    }
    /// Each choice around the orbit works out its own and nothing of the others, and says what it does not know.
    #[test]
    fn only_the_chosen_ring_is_worked_out() {
        let mut a = app();
        a.d.disk = Some(97.0);
        let of = |a: &mut App, r: Ring| {
            a.set_ring(r);
            a.build();
            outer(a)
        };
        let g = of(&mut a, Ring::Gauges);
        assert_eq!(g.dials.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Graphics", "Graphics heat", "CPU heat", "Disk"]);
        assert!(g.acts.is_empty() && g.dials[3].role == C::Warn && g.dials[3].said == "97%" && g.dials[2].role == C::Cool && g.dials[1].role == C::Cool);
        // one heat has one colour, on the ring and in the numbers
        for (t, role) in [(59.5, C::Cool), (61.0, C::Cool), (74.5, C::Warn), (79.0, C::Bad), (48.0, C::Cool)] {
            a.d.reply["status"]["temp_cpu"] = t.into();
            a.build();
            assert_eq!((outer(&a).dials[2].role, charts::temp_role(Sensor::Cpu, t)), (role, role), "{t}");
            assert!(outer(&a).dials[2].said == format!("{t:.0} °C") && !read(&a).contains(" °C"), "{t}: the gauge says it, the column not again");
        }
        of(&mut a, Ring::Nothing);
        assert!(read(&a).contains("48 °C"), "no gauge says it: it is in the column");
        of(&mut a, Ring::Gauges);
        let f_ = of(&mut a, Ring::Fullest);
        assert!(f_.acts.is_empty() && f_.dials.len() == 1 && f_.dials[0].name == "Disk is busiest");
        // an alike one does not take its place, a clearly fuller one does
        a.d.disk = Some(80.0);
        a.d.reply["status"]["cpu_total"] = 83.0.into();
        a.build();
        assert_eq!(outer(&a).dials[0].name, "Disk is busiest");
        a.d.reply["status"]["cpu_total"] = 88.0.into();
        a.build();
        assert_eq!(outer(&a).dials[0].name, "CPU is fullest");
        assert_eq!(of(&mut a, Ring::Nothing), Outer { ring: Ring::Nothing, ..Default::default() });
        // no reading is no zero
        a.d.disk = None;
        a.d.reply["status"]["temp_gpu"] = Value::Null;
        let g = of(&mut a, Ring::Gauges);
        assert!(g.dials[1].value.is_none() && g.dials[1].said == "no reading" && g.dials[3].said == "no reading" && g.dials[0].value.is_some());
    }
    /// The last actions: at most eight, the newest first, one for all processes of a program; a press opens it, and
    /// "Never slow" is there while it is in place.
    #[test]
    fn the_last_actions_are_read_and_opened() {
        let mut a = app();
        let now = a.time();
        let row = |id: i64, ago: f64, exe: &str, kind: &str, action: Value| std::sync::Arc::new(super::super::super::history::JRow { id, ts: now - ago, pid: 100 + id as u32, n: 1, what: std::sync::Arc::new(super::super::super::history::What { kind: kind.into(), feature: "calm".into(), exe: exe.into(), reason: "game.exe runs and goes first".into(), action: std::sync::Arc::new(action), by_handle: false, who: exe.to_lowercase().into() }) });
        let slow = || json!({"restrain": "calm"});
        let mut ov = (*a.d.ov).clone();
        ov.rows = (0..12).map(|i| row(i, 4000.0 - 60.0 * i as f64, &format!("old{i}.exe"), "live", slow())).collect();
        ov.rows.extend([row(20, 200.0, "Chat.exe", "live", slow()), row(21, 199.0, "Chat.exe", "live", slow()), row(22, 90.0, "node.exe", "live", json!("suspend")), row(23, 20.0, "node.exe", "undo", json!("suspend"))]);
        ov.open = vec![super::super::super::history::open_row(&json!({"ts": now - 200.0, "exe": "Chat.exe", "pid": 5, "feature": "calm", "action": slow()}))];
        a.d.ov = std::sync::Arc::new(ov);
        a.set_ring(Ring::Actions);
        a.build();
        let l = outer(&a).acts;
        let said: Vec<String> = l.iter().map(|x| format!("{} {} {}", x.name, x.what, x.when)).collect();
        assert_eq!(said[..4], ["Node normal now", "Node paused 1 min", "Chat slowed 3 min", "old11 slowed 55 min"].map(|s| s.replace("old11", "Old11")));
        assert_eq!(l.len(), 8);
        // every one of them is a control with its words, where it is drawn
        let r = a.rect("orb-act:2").unwrap();
        assert!(r.w > 90.0 && a.stops().iter().filter(|s| s.starts_with("orb-act:")).count() == 8);
        a.press("orb-act:2");
        let o = read(&a);
        assert!(o.contains("Chat was slowed") && o.contains("game.exe runs and goes first") && a.rect("orb-act-never").is_some(), "{o}");
        asked(usize::MAX);
        a.press("orb-act-never");
        assert_eq!(asked(usize::MAX), ["never chat.exe"]);
        assert!(a.rect("orb-undo").is_some() && a.l.act.is_none());
        a.press("orb-undo");
        a.press("orb-act:0");
        assert!(read(&a).contains("Node was put back to normal") && a.rect("orb-act-never").is_none());
        assert!(key(&mut a, 0x1B) && a.l.act.is_none());
    }
    /// Other cores and a higher priority are told apart, on the ring, in its card and in the tile; the card says who takes it back,
    /// and changes no rule.
    #[test]
    fn a_change_that_slows_nobody_is_named_and_left() {
        let cores = || json!({"cpu_sets": [256, 257, 258]});
        for (feature, action, title, said, why) in [
            ("rules", cores(), "was moved to other cores", "Moved to other cores: Browser", "Your rule does this."),
            ("rules", json!({"priority": "high"}), "got a higher priority", "Raised to a higher priority: Browser", "Your rule does this."),
            ("rules", json!({"priority": "normal"}), "was changed", "Changed: Browser", "Your rule does this."),
            ("restraint", cores(), "was moved to other cores", "Moved to other cores: Browser", "Paceline takes it back by itself"),
            ("recording", json!({"priority": "above_normal"}), "got a higher priority", "Raised to a higher priority: Browser", "when the recording ends"),
            ("learner", json!({"priority": "above_normal"}), "got a higher priority", "Raised to a higher priority: Browser", "when the game closes"),
        ] {
            let mut a = app();
            journal(&mut a, &[(200.0, "browser.exe", "live", feature, action)], &[0]);
            let name = |a: &App, id: &str| {
                let mut t = String::new();
                a.root.walk(&mut |n| {
                    if n.id == id {
                        t = n.name.clone();
                    }
                    true
                });
                t
            };
            assert!(name(&a, "tile-4").contains(said) && name(&a, "orb-browser.exe").contains("normal"), "{}", name(&a, "tile-4"));
            let o = only_says(&mut a, 0);
            assert!(o.contains(&format!("Browser {title}")) && o.contains(why) && !o.contains("It is over"), "{o}");
            // it is not in place any more
            open_rows(&mut a, vec![]);
            assert!(only_says(&mut a, 0).contains("nothing of it is in place now"));
        }
    }
    /// One state on the whole page: the orbit's ring and the tile's colour and count, also when a program's processes are in
    /// several, and when your rule slows it before there is a row of that.
    #[test]
    fn a_program_has_one_state_on_the_page() {
        let row = |feature: &str, action: Value, n: u32| json!({"ts": 1, "exe": "node.exe", "pid": 6, "n": n, "feature": feature, "reason": "x", "action": action});
        let calm = || json!({"restrain": "calm"});
        for (rows, ring, kind) in [
            (vec![row("jobs", json!({"restrain": "full"}), 16)], NORMAL, Kind::Left),
            (vec![row("jobs", json!({"priority": "normal"}), 1)], NORMAL, Kind::Left),
            (vec![row("jobs", json!({"restrain": "full"}), 16), row("calm", calm(), 16)], SLOWED, Kind::Slowed),
            (vec![row("rules", json!({"io_priority": "low"}), 16)], NORMAL, Kind::Changed),
            (vec![row("calm", calm(), 5), row("hold", json!("suspend"), 2)], SLOWED, Kind::Slowed),
            (vec![row("calm", calm(), 2), row("hold", json!("suspend"), 5)], PAUSED, Kind::Paused),
            (vec![row("rules", json!({"cpu_sets": [256]}), 16), row("rules", json!({"priority": "high"}), 16)], NORMAL, Kind::Moved),
        ] {
            let mut a = app();
            let what = format!("{rows:?}");
            open_rows(&mut a, rows);
            let c = crowd(&a);
            let p = c.look.progs.iter().find(|p| p.key == "node.exe").unwrap();
            assert_eq!((on_ring(&a, "node.exe"), p.state, c.of[kind as usize].contains(&p.name)), (ring, Some(kind), true), "{what}");
        }
        let mut a = app();
        rules::move_to(&mut a, "python.exe", SLOWED);
        a.build();
        let c = crowd(&a);
        let p = c.look.progs.iter().find(|p| p.key == "python.exe").unwrap();
        assert!(on_ring(&a, "python.exe") == SLOWED && p.state == Some(Kind::Slowed) && p.blocks.iter().all(|b| b.kind == Kind::Slowed) && p.done == ["Slowed: your rule"]);
    }
    /// The journal as it was written, (seconds ago, program, kind, feature, action) with the newest last; the ones in `open` are
    /// in place now. The page has the last actions around the orbit.
    fn journal(a: &mut App, rows: &[(f64, &str, &str, &str, Value)], open: &[usize]) {
        let now = a.time();
        let l: Vec<_> = rows.iter().enumerate().map(|(i, (ago, exe, kind, feature, action))| std::sync::Arc::new(super::super::super::history::JRow { id: i as i64, ts: now - ago, pid: 90 + i as u32, n: 1, what: std::sync::Arc::new(super::super::super::history::What { kind: (*kind).into(), feature: (*feature).into(), exe: (*exe).into(), reason: "the CPU is full".into(), action: std::sync::Arc::new(action.clone()), by_handle: false, who: exe.to_lowercase().into() }) })).collect();
        let mut ov = (*a.d.ov).clone();
        ov.open = open.iter().map(|i| l[*i].clone()).collect();
        ov.rows = l;
        a.d.ov = std::sync::Arc::new(ov);
        a.set_ring(Ring::Actions);
        a.build();
    }
    fn add_rule(a: &mut App, r: Value) {
        a.d.rules.as_mut().unwrap()["rules"].as_array_mut().unwrap().push(r);
        a.build();
    }
    /// The words of the pressed action; it has nothing to press but History and Close, and nothing is asked of paceline.exe.
    fn only_says(a: &mut App, i: usize) -> String {
        a.press(&format!("orb-act:{i}"));
        let mut l = vec![];
        a.root.walk(&mut |n| {
            if n.id.starts_with("orb-act-") {
                l.push(n.id.clone());
            }
            true
        });
        assert_eq!(l, ["orb-act-more", "orb-act-close"], "{}", read(a));
        assert!(asked(usize::MAX).is_empty());
        let o = read(a);
        a.press("orb-act-close");
        o
    }
    /// Slowed, put back, slowed again: the card of the taking back says what it was, and offers nothing.
    #[test]
    fn the_card_of_a_take_back_offers_nothing() {
        let mut a = app();
        let calm = || json!({"restrain": "calm"});
        journal(&mut a, &[(300.0, "Chat.exe", "live", "calm", calm()), (150.0, "Chat.exe", "undo", "calm", calm()), (20.0, "Chat.exe", "live", "calm", calm())], &[2]);
        let o = only_says(&mut a, 1);
        assert!(o.contains("Chat was put back to normal") && !o.contains("It is over"), "{o}");
        assert!(only_says(&mut a, 2).contains("It is over: nothing of it is in place now."), "the first one was put back");
    }
    /// An action that is over stays over when a rule of the user slows the program now, and that rule is never touched from here.
    #[test]
    fn an_action_that_is_over_leaves_the_users_rule_alone() {
        let mut a = app();
        add_rule(&mut a, json!({"name": "chat.exe", "kind": "custom", "from": "app", "gets": ["Below normal priority"], "priority": "below_normal", "cpu_set": null, "never_slowed": false}));
        let calm = || json!({"restrain": "calm"});
        journal(&mut a, &[(7200.0, "Chat.exe", "live", "calm", calm()), (7000.0, "Chat.exe", "undo", "calm", calm()), (100.0, "Chat.exe", "live", "rules", json!({"priority": "below_normal"}))], &[2]);
        assert_eq!(on_ring(&a, "chat.exe"), SLOWED);
        assert!(only_says(&mut a, 2).contains("It is over: nothing of it is in place now."));
        assert!(only_says(&mut a, 0).contains("Your rule does this. Your rules can change it."));
        // Paceline slows one that has a rule of yours, its own or for a pattern: a new rule would change what yours does
        for name in ["chat.exe", "ch*.exe"] {
            let mut a = app();
            add_rule(&mut a, json!({"name": name, "kind": "custom", "from": "imported", "gets": ["High priority"], "priority": "high", "cpu_set": null, "never_slowed": false}));
            journal(&mut a, &[(20.0, "Chat.exe", "live", "restraint", calm())], &[0]);
            assert!(only_says(&mut a, 0).contains(&format!("Your rule for {name} counts here. Your rules can change it.")));
        }
    }
    /// A rule that lowers only the disk priority slows nobody: it is named for what it is, and the program's card leads to it.
    #[test]
    fn a_low_disk_priority_is_no_slowing_and_its_rule_can_be_reached() {
        for (name, prio) in [("chat.exe", Value::Null), ("chat.exe", "high".into()), ("ch*.exe", Value::Null)] {
            let mut a = app();
            add_rule(&mut a, json!({"name": name, "kind": "custom", "from": "imported", "gets": ["low disk priority"], "priority": prio, "cpu_set": null, "never_slowed": false}));
            journal(&mut a, &[(200.0, "Chat.exe", "live", "rules", json!({"io_priority": "low"}))], &[0]);
            let c = crowd(&a);
            assert!(on_ring(&a, "chat.exe") == NORMAL && c.of[Kind::Slowed as usize].is_empty() && c.of[Kind::Changed as usize] == ["Chat"], "{name}");
            let o = only_says(&mut a, 0);
            assert!(o.contains("Chat was changed") && o.contains("Set to low disk priority") && !o.contains("Chat was slowed"), "{o}");
            a.press("orb-chat.exe");
            let o = read(&a);
            assert!(o.contains("Normal. ") && o.to_lowercase().contains("low disk priority"), "{o}");
            a.press("orb-rules");
            assert_eq!(a.page, RULES);
        }
        // never slowed as well: the rule keeps its other part, in words too
        let mut a = app();
        add_rule(&mut a, json!({"name": "chat.exe", "kind": "custom", "from": "imported", "gets": ["low disk priority"], "priority": null, "cpu_set": null, "never_slowed": false}));
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "Chat.exe", "pid": 5, "feature": "calm", "action": {"restrain": "calm"}})]);
        rules::move_to(&mut a, "chat.exe", NORMAL);
        a.build();
        a.press("orb-chat.exe");
        assert!(read(&a).contains("Low disk priority, never slowed.") && a.rect("orb-rules").is_some(), "{}", read(&a));
    }
    /// What Paceline itself slows now: the one button says that a rule is written, and the page says where it is.
    #[test]
    fn a_slowed_program_is_never_slowed_again_only_by_a_button_that_says_so() {
        let mut a = app();
        journal(&mut a, &[(100.0, "Chat.exe", "live", "calm", json!({"restrain": "calm"})), (99.0, "Chat.exe", "live", "calm", json!({"cpu_sets": [256, 257]}))], &[0, 1]);
        a.press("orb-act:1");
        let mut l = vec![];
        a.root.walk(&mut |n| {
            if n.id == "orb-act-never" {
                l.push((n.name.clone(), n.words()));
            }
            true
        });
        assert!(l.len() == 1 && l[0].0 == "Never slow Chat" && l[0].1.contains("Never slow Chat") && !read(&a).contains("Undo"), "{l:?}");
        a.press("orb-act-never");
        assert_eq!(asked(usize::MAX), ["never chat.exe"]);
        let o = read(&a);
        assert!(o.contains("Chat is never slowed from now on") && o.contains("It is in Your rules now. You can take it back there."), "{o}");
        a.press("orb-undo");
        assert_eq!(asked(usize::MAX), ["remove chat.exe"]);
        // moved to other cores only, paused, slowed for a part no rule ends, a background job: no such button
        for (rows, why) in [
            (vec![("calm", json!({"cpu_sets": [256, 257]}))], "Paceline takes it back by itself"),
            (vec![("hold", json!("suspend"))], "a rule does not end a pause"),
            (vec![("learner", json!({"priority": "below_normal"}))], "when the game closes"),
            (vec![("learner", json!({"priority": "normal"})), ("calm", json!({"restrain": "calm"}))], "more than slow it"),
            (vec![("jobs", json!({"restrain": "full"})), ("calm", json!({"restrain": "calm"}))], "one of your background jobs"),
        ] {
            let mut a = app();
            let n = rows.len();
            journal(&mut a, &rows.into_iter().map(|(f, x)| (50.0, "Chat.exe", "live", f, x)).collect::<Vec<_>>(), &(0..n).collect::<Vec<_>>());
            let o = only_says(&mut a, 0);
            assert!(o.contains(why), "{why}: {o}");
        }
    }
    /// A process that was just slowed and is not in the list of processes yet: one is slowed, for the reason it has, and no rule is
    /// named that nobody made.
    #[test]
    fn a_process_the_list_does_not_know_yet_is_one() {
        for exe in ["python.exe", "helper0.exe"] {
            let mut a = app();
            let mut p = (*a.d.procs).clone();
            let g = p.groups.iter_mut().find(|g| g.name == exe).unwrap();
            (g.pids, g.each) = ((0..g.count as u32).map(|i| 700 + i).collect(), vec![0.1; g.count]);
            a.d.procs = std::sync::Arc::new(p);
            let row = |pid: u32| json!({"ts": 1, "exe": exe, "pid": pid, "feature": "calm", "reason": "the CPU is full", "action": {"restrain": "calm"}});
            for rows in [vec![row(9999)], vec![row(9998), row(9999)], vec![row(9999), row(700)]] {
                open_rows(&mut a, rows);
                let c = crowd(&a);
                let p = c.look.progs.iter().find(|p| p.key == exe).unwrap();
                assert_eq!((p.blocks.iter().filter(|b| b.kind == Kind::Slowed).count(), p.done.as_slice()), (1, &["Slowed down a little: the CPU was full".to_string()][..]), "{exe}");
                assert!(!rules::slows(&a, exe) && on_ring(&a, exe) == SLOWED);
            }
        }
    }
    /// However many ways lead to it (the program in the middle, a rule of yours), the page has one count of the slowed ones.
    #[test]
    fn the_page_has_one_count_of_slowed_programs() {
        for full in [false, true] {
            let mut a = app();
            a.d.reply["status"]["choke"]["held"] = 9.into();
            if full {
                a.d.reply["status"]["choke"]["now"] = json!({"ts": 5, "kinds": ["cpu"], "words": "the CPU is full (90%)", "calmed": ["editor.exe (6 processes): 31% CPU", "chat.exe: 20% CPU", "gone.exe: 9% CPU", "old.exe: 9% CPU"], "paused": 0});
            }
            if full {
                a.d.reply["status"]["cpu_total"] = 90.0.into();
                a.d.reply["status"]["choke"]["active"] = json!(["cpu"]);
            }
            add_rule(&mut a, json!({"name": "python.exe", "kind": "custom", "from": "app", "gets": ["Below normal priority"], "priority": "below_normal", "cpu_set": null, "never_slowed": false}));
            let row = |exe: &str| json!({"ts": 1, "exe": exe, "pid": 5, "feature": "calm", "action": {"restrain": "calm"}});
            open_rows(&mut a, vec![row("editor.exe"), row("chat.exe"), row("ended.exe")]);
            let o = read(&a);
            assert!(o.contains("3 programs run slowed") && !o.contains("Slowed 4") && !o.contains("2 more") && !o.contains("2 programs") && !o.contains("4 programs"), "{o}");
        }
    }
    /// The colours of a page's tinted texts: the state's word, then the numbers.
    fn tints(a: &mut App) -> Vec<(String, C)> {
        a.build();
        let mut v = Vec::new();
        a.root.walk(&mut |n| {
            if let (true, K::Text { font, .. }) = (n.tag.starts_with(super::super::super::TINT), &n.k) {
                v.push((n.words(), font.role));
            }
            true
        });
        v
    }
    /// Owner 2027-01-01: the word and the numbers say how high they are, in every layout, by the number as shown.
    #[test]
    fn the_state_word_and_the_numbers_are_colour_coded() {
        for layout in [Page::Tidy, Page::Wide, Page::Sea] {
            for w in [368.0, 1040.0] {
                let mut a = app();
                a.l.layout = layout;
                a.w = w;
                let mut set = |cpu: f64, ram: f64, full: &[&str]| {
                    a.d.reply["status"]["cpu_total"] = cpu.into();
                    a.d.reply["status"]["ram"] = json!({"pct": ram, "used_mb": ram * 320.0, "total_mb": 32000});
                    a.d.reply["status"]["choke"] = json!({"now": if full.is_empty() { Value::Null } else { json!({"ts": 5, "words": "full", "kinds": full, "calmed": []}) }});
                    let v = tints(&mut a);
                    let ink = |p: &dyn Fn(&str) -> bool| v.iter().find(|x| p(&x.0)).unwrap_or_else(|| panic!("{layout:?} {w} {v:?}")).1;
                    (v[0].0.clone(), v[0].1, ink(&|t| t == format!("{:.0}%", cpu)), ink(&|t| t == format!("{:.0}%", ram)))
                };
                let (t1, cool, warn, bad) = (C::T1, C::Cool, C::Warn, C::Bad);
                assert_eq!(set(24.0, 61.0, &[]), ("Calm".into(), t1, cool, t1), "{layout:?} {w}");
                assert_eq!(set(49.4, 49.3, &[]), ("Calm".into(), t1, cool, cool), "{layout:?} {w}");
                assert_eq!(set(49.6, 50.6, &[]), ("Calm".into(), t1, t1, t1), "{layout:?} {w}: shown as 50%");
                assert_eq!(set(69.4, 84.4, &[]), ("Calm".into(), t1, t1, t1), "{layout:?} {w}");
                // (shown as 70% and 85%: from the line)
                assert_eq!(set(69.5001, 84.5001, &[]), ("Busy".into(), warn, warn, warn), "{layout:?} {w}");
                assert_eq!(set(40.0, 94.6, &[]), ("Calm".into(), t1, cool, bad), "{layout:?} {w}");
                assert_eq!(set(90.0, 70.0, &["cpu"]), ("Full".into(), bad, bad, t1), "{layout:?} {w}");
                // (full of memory: a CPU that is not busy is not red)
                assert_eq!(set(20.0, 90.0, &["memory"]), ("Full".into(), bad, cool, warn), "{layout:?} {w}");
            }
        }
        assert_eq!((word_ink(Mood::Helped, Some(90.0)), word_ink(Mood::Off, None), word_ink(Mood::Down, Some(90.0)), word_ink(Mood::Calm, None)), (C::Acc, C::T2, C::T2, C::T2));
    }
    /// Owner 2027-01-01, a PC after a freeze: "The CPU is full (100%)" and "Full" beside a red 26%. The overload is on record until
    /// it was quiet for a while, with the most it read; the word, the sentence, the colour and the number are of this moment.
    #[test]
    fn the_word_the_sentence_and_the_colour_are_of_the_number_beside_them() {
        for layout in [Page::Tidy, Page::Wide, Page::Sea] {
            for held in [0, 9] {
                let mut a = app();
                a.l.layout = layout;
                a.d.reply["status"]["job_list"] = Value::Null;
                let mut set = |cpu: f64, pressing: Value, late: f64| {
                    let st = &mut a.d.reply["status"];
                    st["cpu_total"] = cpu.into();
                    st["choke"] = json!({"on": true, "active": ["cpu"], "pressing": pressing, "full_at": 85.0, "cpu": 100, "late_ms": late, "held": held, "disk_queue": 109, "free_mb": 3072, "pageins": 2345, "today": {"times": 1, "acted": 0},
                        "now": {"ts": 1_800_000_000, "kinds": ["cpu", "memory"], "words": "the CPU is full (100%)", "calmed": []}});
                    let mut p = (*a.d.procs).clone();
                    (p.total_pct, p.cores) = (cpu, 16);
                    a.d.procs = std::sync::Arc::new(p);
                    let v = tints(&mut a);
                    let number = v.iter().find(|x| x.0 == format!("{cpu:.0}%")).unwrap_or_else(|| panic!("{layout:?} {v:?}")).1;
                    let m = model(&a, R::new(0.0, 0.0, 600.0, 600.0));
                    let said = words(&a, &m);
                    let mut all = read(&a);
                    for sheet in [LOAD, FULL, PARTS] {
                        a.l.sheet = Some(sheet);
                        a.build();
                        all += &read(&a);
                        a.root.walk(&mut |n| {
                            if let K::Text { runs, font, .. } = &n.k {
                                assert!(runs.iter().filter(|r| r.text == format!("{cpu:.0}%")).all(|r| (r.role.unwrap_or(font.role) == C::Bad) == (cpu >= 84.5)), "{sheet} {cpu}: {}", n.words());
                            }
                            true
                        });
                    }
                    a.l.sheet = None;
                    (v[0].clone(), said.1, number, all)
                };
                // recovering: the peak is no reading of now
                let ((word, ink), said, number, all) = set(26.0, json!([]), 3.0);
                assert!(word != "Full" && ink != C::Bad && number == C::Cool, "{layout:?} {held}: {word} {ink:?} {number:?}");
                assert!(!said.contains("is full") && !said.contains("100%") && said.contains("was full"), "{said}");
                assert!(!all.contains("CPU is full (") && !all.contains("is choking now") && !all.contains("still does") && all.contains("the CPU was full (100%)"), "{all}");
                // full now: the sentence has the very number beside it, not the engine's other reading
                let ((word, ink), said, number, all) = set(96.6, json!([]), 3.0);
                assert!(word == "Full" && ink == C::Bad && number == C::Bad && said.starts_with("The CPU is full (97%)."), "{layout:?}: {word} {ink:?} {number:?} {said}");
                assert!(all.contains("is choking now") && all.contains("still does"), "{all}");
                // full by the number as it is shown
                assert_eq!((set(84.4, json!([]), 3.0).2, set(84.6, json!([]), 3.0).2), (C::Warn, C::Bad));
                // the small cores are full and the whole CPU is not: programs wait, and the number is not red
                let ((word, ink), said, number, _) = set(43.0, json!(["waits"]), 500.0);
                assert_eq!((word.as_str(), ink, number, said.as_str()), ("Waiting", C::Bad, C::Cool, "Programs wait 500 ms for the CPU (43% of it in use)."));
                let ((word, _), said, number, _) = set(9.0, json!(["disk", "memory"]), 3.0);
                assert_eq!((word.as_str(), number), ("Full", C::Cool));
                assert!(said.starts_with("The disk is stuck (109 requests waiting), memory ran out (3.0 GB free, 2,345 pages a second read back from disk)."), "{said}");
            }
        }
    }
    /// The overloads of the last 24 hours, from the raw answer and the raw list: the one that runs, and was Paceline of help.
    fn overloads(a: &App) -> Vec<(bool, bool)> {
        let (c, from) = (&a.d.reply["status"]["choke"], hours_from(a.time()));
        let of = |v: &Value, runs: bool| (runs, !list(&v["calmed"]).is_empty() || f(&v["paused"]) > 0.0);
        let mut l: Vec<(bool, bool)> = a.d.full.iter().filter(|e| e.end as f64 >= from && ts(&c["now"]) as u64 != e.ts).map(|e| (false, helps(e))).collect();
        l.extend(list(&c["past"]).iter().filter(|v| f(&v["end"]) >= from).map(|v| of(v, false)));
        l.extend(c["now"].is_object().then(|| of(&c["now"], true)));
        l
    }
    /// Each sentence of the window that says that something did not happen or is not so, and was once found beside a record or a
    /// reading that says it did: whether it may stand now, by the raw answers. "" = never again.
    fn denials(a: &App) -> Vec<(&'static str, bool)> {
        let (st, now) = (if a.d.up { &a.d.reply["status"] } else { &Value::Null }, a.time());
        let all = overloads(a);
        let (none, no_help) = (all.is_empty(), all.iter().all(|x| !x.1));
        let c = &st["choke"];
        let left = overview::open_now(a).is_empty();
        let same = left && !a.d.ov.unread && f(&c["held"]) == 0.0 && overview::paused_groups(st).is_empty();
        let kinds = |k: &[&str], secs: f64| a.d.ov.rows.iter().any(|r| r.ts >= now - secs && k.contains(&&*r.kind));
        let jobs = list(&st["job_list"]["jobs"]).len() + list(&st["job_list"]["servers"]).len();
        let calm = num(&st["cpu_total"]).is_none_or(|v| v < 9.5);
        vec![
            ("was not full", none),
            ("No help was needed", none),
            ("Never full", none),
            ("No record yet", none),
            ("no record yet", none),
            ("othing choked your PC", !c["now"].is_object() && f(&c["today"]["times"]) == 0.0),
            ("nothing has choked your PC", !c["now"].is_object() && f(&c["today"]["times"]) == 0.0),
            ("helped never", no_help),
            ("nothing was slowed for it", all.iter().any(|x| !x.1)),
            ("nothing was slowed for it so far", all.iter().any(|x| x.0 && !x.1)),
            ("Nothing was slowed", no_help),
            ("Nothing waits", false),
            ("No running program waits", num(&c["late_ms"]).is_some_and(|v| v < 15.0) && list(&c["pressing"]).is_empty()),
            ("Nothing is on record of today", false),
            ("Nothing on your PC is changed", left && !a.d.ov.unread),
            ("watched or changed", left && !a.d.ov.unread),
            ("othing changed right now", same),
            ("Nothing is changed right now", same),
            ("every change it made is undone", same),
            ("No changes in place", same),
            ("No actions in the last hour", !a.d.ov.unread && !kinds(&["live"], 3600.0)),
            ("No changes or undos", !a.d.ov.unread && !kinds(&["live", "undo"], 86_400.0)),
            ("Nothing stands out", calm),
            ("No game sessions", s(&st["game"]).is_empty()),
            ("not done anything", false),
            ("none runs now", st["job_list"].is_object() && jobs == 0),
            ("No background job runs now", st["job_list"].is_object() && jobs == 0),
            ("No decisions yet", false),
            ("No decisions since", list(&a.d.reply["recent"]).is_empty()),
            ("Not seen in the last", false),
            ("Not applied yet", false),
            ("nothing was done to it", false),
        ]
    }
    /// All the words of the page, with what a screen reader says.
    fn told(a: &App) -> String {
        let mut t = String::new();
        a.root.walk(&mut |n| {
            t += &format!("{}\n{}\n", n.words(), n.name);
            true
        });
        t
    }
    fn stored(l: &[Value]) -> std::sync::Arc<Vec<Episode>> {
        std::sync::Arc::new(Episode::read(l.iter().map(|v| v.to_string())))
    }
    /// A PC with one hour on record and nothing in it, at `cpu` percent, with this overload on record now.
    fn plain_pc(cpu: f64, now: Value) -> App {
        let mut a = app();
        let st = &mut a.d.reply["status"];
        st["cpu_total"] = cpu.into();
        st["choke"] = json!({"on": true, "active": if now.is_object() { now["kinds"].clone() } else { json!([]) }, "pressing": [], "full_at": 85.0, "cpu": 77, "late_ms": 3.0, "held": 0, "now": now, "past": [], "for_game": [], "today": {"times": 0, "acted": 0}});
        (a.d.day, a.d.full) = ([Hour::default(); 24], stored(&[]));
        a.d.day[local(a.time()).h as usize % 24].seen = true;
        a
    }
    /// An overload that began `ago` seconds before now.
    fn load_of(a: &App, ago: f64, lasts: f64, words: &str, calmed: Value) -> Value {
        let t = (a.time() - ago) as u64;
        json!({"ts": t, "end": t + lasts as u64, "kinds": ["cpu"], "words": words, "calmed": calmed, "paused": 0})
    }
    const PEAK: &str = "the CPU is full (100%)";
    const WAITS: &str = "programs waited up to 500 ms for the CPU (47% of it in use)";
    /// The card under the orbit counts the overloads that the tile beside it counts, and says when it was and that nothing was
    /// slowed: while it runs, while the PC recovers, and after it, whether the store has it already or not.
    #[test]
    fn the_card_says_when_it_was_full_and_nothing_was_slowed() {
        let t = app();
        let (now, at) = (t.time(), |ago: f64| hm((t.time() - ago).floor()));
        let none = || json!([]);
        let card = |a: &mut App| {
            a.build();
            let o = read(a);
            (["Your PC has been full since", "Your PC was full", "Programs have waited", "Programs waited for the CPU", "It was full", "They waited", "Your PC was not full"].iter().filter_map(|w| o.lines().rev().find(|l| l.starts_with(w))).next().unwrap_or("").to_string(), o)
        };
        let _ = now;
        for held in [false, true] {
            let run = |ago: f64, cpu: f64, words: &str, pressing: Value| {
                let c = load_of(&t, ago, ago, words, none());
                let mut a = plain_pc(cpu, c.clone());
                a.d.reply["status"]["choke"]["pressing"] = pressing;
                if held {
                    a.d.full = stored(&[c]);
                    a.d.day[local(a.time() - ago).h as usize % 24] = Hour { seen: true, full: (words == PEAK) as u32, waited: (words != PEAK) as u32, helped: 0 };
                }
                a
            };
            let (c, o) = card(&mut run(60.0, 97.3, PEAK, none()));
            assert_eq!(c, format!("Your PC has been full since {}, and nothing was slowed for it so far.", at(60.0)), "{held}");
            assert!(o.contains("Full once") && o.contains("helped never") && !o.contains("Full 2 times") && !o.contains("not full"), "{o}");
            let (c, o) = card(&mut run(60.0, 26.3, PEAK, none()));
            assert_eq!(c, format!("Your PC was full from {} on, and nothing was slowed for it.", at(60.0)), "{held}");
            assert!(o.contains("Full once") && !o.contains("not full"), "{o}");
            let (c, o) = card(&mut run(60.0, 43.2, WAITS, json!(["waits"])));
            assert_eq!(c, format!("Programs have waited for the CPU since {}, and nothing was slowed for it so far.", at(60.0)), "{held}");
            assert!(o.contains("Waited once") && !o.contains("Full "), "{o}");
            let (c, _) = card(&mut run(60.0, 43.2, WAITS, none()));
            assert_eq!(c, format!("Programs waited for the CPU from {} on, and nothing was slowed for it.", at(60.0)), "{held}");
        }
        // it began before the 24 hours
        let c = load_of(&t, 90_000.0, 90_000.0, PEAK, none());
        let (c, o) = card(&mut plain_pc(97.3, c));
        assert!(c.starts_with("Your PC has been full since") && o.contains("Full once") && !o.contains("Never full"), "{o}");
        // over: in the store, or only in the engine's answer
        let c = load_of(&t, 1800.0, 60.0, PEAK, none());
        for in_store in [false, true] {
            let mut a = plain_pc(13.0, Value::Null);
            if in_store {
                a.d.full = stored(&[c.clone()]);
                a.d.day[local(a.time() - 1800.0).h as usize % 24] = Hour { seen: true, full: 1, waited: 0, helped: 0 };
            } else {
                a.d.reply["status"]["choke"]["past"] = json!([c.clone()]);
            }
            let (c, o) = card(&mut a);
            assert_eq!(c, format!("Your PC was full at {} for 1m00s, and nothing was slowed for it.", at(1800.0)), "{in_store}");
            assert!(o.contains("Full once") && o.contains("helped never"), "{o}");
        }
        // it found everything slowed already: that is no "nothing was slowed"
        let mut c = load_of(&t, 60.0, 60.0, PEAK, json!(["node.exe (9 processes): 40% CPU"]));
        c["already"] = true.into();
        let (c, _) = card(&mut plain_pc(97.3, c));
        assert!(c.ends_with("The programs that used the most were slowed before."), "{c}");
        // the store has it as it was before the help
        let c = load_of(&t, 60.0, 60.0, PEAK, json!(["node.exe (9 processes): 40% CPU"]));
        let mut a = plain_pc(97.3, c);
        a.d.full = stored(&[load_of(&t, 60.0, 30.0, PEAK, none())]);
        a.d.day[local(a.time() - 60.0).h as usize % 24] = Hour { seen: true, full: 1, waited: 0, helped: 0 };
        let (_, o) = card(&mut a);
        assert!(o.contains("Full once") && o.contains("helped once"), "{o}");
        // never full: as before
        let (c, o) = card(&mut plain_pc(13.0, Value::Null));
        assert!(c == "Your PC was not full in 1 hour on record." && o.contains("No help was needed") && o.contains("Never full"), "{o}");
    }
    /// The CPU has one reading and one rule: each layout, ring, look, theme and width of the first page, each tile's page and each
    /// other page, while it rises, is full, falls, recovers, keeps programs waiting, and is not read. Every other number the
    /// window could take for it (its own count of the programs, the engine's last look, the bus, the most of the overload)
    /// is another one here, and shows nowhere. And no sentence says that something did not happen, or is not so, beside a record
    /// or a reading that says it did (`denials`): in these states, and in those where what is known lags or is missing.
    #[test]
    fn every_page_says_one_thing_about_the_cpu() {
        struct At {
            what: &'static str,
            cpu: Option<f64>,
            /// the overload on record, and what presses at this look
            words: Option<&'static str>,
            pressing: &'static [&'static str],
            ink: C,
            word: &'static str,
        }
        const FULL_: Option<&str> = Some("the CPU is full (100%)");
        const WAITED: Option<&str> = Some("programs waited up to 500 ms for the CPU (47% of it in use)");
        let at = |what, cpu, words, pressing, ink, word| At { what, cpu, words, pressing, ink, word };
        let all_ = [
            at("low", Some(13.2), None, &[][..], C::Cool, "Calm"),
            at("rising, not on record yet", Some(96.4), None, &[], C::Warn, "Busy"),
            at("full", Some(97.3), FULL_, &[], C::Bad, "Full"),
            at("full, falling", Some(87.1), FULL_, &[], C::Bad, "Full"),
            at("full as it is shown", Some(84.6), FULL_, &[], C::Bad, "Full"),
            at("just under it", Some(84.4), FULL_, &[], C::Warn, "Busy"),
            at("recovering", Some(26.3), FULL_, &[], C::Cool, "Calm"),
            at("waiting", Some(43.2), WAITED, &["waits"], C::Cool, "Waiting"),
            at("waited", Some(44.1), WAITED, &[], C::Cool, "Calm"),
            at("no reading", None, FULL_, &[], C::T1, "No reading"),
            at("no reading, programs wait", None, WAITED, &["waits"], C::T1, "Waiting"),
        ];
        let (mut bad, mut views) = (std::collections::BTreeSet::new(), 0);
        for x in &all_ {
            let mut a = app();
            let st = &mut a.d.reply["status"];
            st["cpu_total"] = x.cpu.map_or(Value::Null, |v| v.into());
            (st["gpu"], st["temp_cpu"], st["temp_gpu"]) = (5.into(), 51.into(), 52.into());
            st["ram"] = json!({"pct": 41.0, "used_mb": 13120, "total_mb": 32000});
            let now = x.words.map_or(Value::Null, |w| json!({"ts": 1_800_000_000, "kinds": ["cpu"], "words": w, "calmed": []}));
            st["choke"] = json!({"on": true, "active": if x.words.is_some() { json!(["cpu"]) } else { json!([]) }, "pressing": x.pressing, "full_at": 85.0, "cpu": 77, "late_ms": if x.pressing.is_empty() { 3.0 } else { 500.0 }, "held": 0, "now": now,
                "today": {"times": 1, "acted": 0}, "past": [{"ts": 1_799_990_000, "end": 1_799_990_060, "kinds": ["cpu"], "words": "the CPU is full (99%)", "calmed": []}]});
            a.d.disk = Some(7.0);
            a.d.bus = Some(json!({"signals": {"load": {"value": 33.0, "from": "process", "age_s": 1}}, "plugins": {"process": {"age_s": 1}}}));
            let mut p = (*a.d.procs).clone();
            (p.total_pct, p.core_pct, p.cores) = (61.0, vec![8.0; 16], if x.cpu.is_some() { 16 } else { 0 });
            a.d.procs = std::sync::Arc::new(p);
            let pct = x.cpu.map(|v| format!("{v:.0}%"));
            let full = x.ink == C::Bad;
            // (layout, ring, look, width, dark), a sheet or another page
            let mut l: Vec<(usize, Option<usize>, Page, Ring, Tile, f32, bool)> = Vec::new();
            for (layout, ..) in Page::ALL {
                for (ring, ..) in super::super::super::ring::ALL {
                    l.extend(Tile::ALL.iter().enumerate().flat_map(|(i, t)| [(0, None, layout, ring, t.0, 1040.0, i % 2 == 0), (0, None, layout, ring, t.0, 368.0, i % 2 == 1)]));
                }
            }
            for dark in [false, true] {
                for w in [368.0, 1040.0] {
                    l.extend((0..SHEETS.len()).map(|i| (0, Some(i), Page::Tidy, Ring::Gauges, Tile::Quiet, w, dark)));
                    l.extend((1..super::super::super::PAGES.len()).map(|i| (i, None, Page::Tidy, Ring::Gauges, Tile::Quiet, w, dark)));
                }
            }
            for v in l {
                (a.page, a.l.sheet, a.l.layout, a.l.ring, a.l.tile, a.w, a.dark) = v;
                views += 1;
                a.build();
                let at = format!("{}: {v:?}", x.what);
                let mut no = |t: String| {
                    bad.insert(format!("{at}: {t}"));
                };
                let words_ = told(&a);
                for (w, may) in denials(&a) {
                    if words_.contains(w) && !may {
                        no(format!("says {w:?}"));
                    }
                }
                let (mut seen, mut told, limits) = (0, String::new(), a.page == super::super::super::SETTINGS);
                a.root.walk(&mut |n| {
                    told += &format!("{}\n{}\n", n.words(), n.name);
                    if let K::Text { runs, font, .. } = &n.k {
                        for r in runs.iter().filter(|r| pct.as_ref() == Some(&r.text)) {
                            seen += 1;
                            let role = r.role.unwrap_or(font.role);
                            if role != x.ink && !limits {
                                no(format!("{} is {role:?} in {:?}", r.text, n.words()));
                            }
                        }
                    }
                    true
                });
                // the log has dated rows of what was, and Settings the limits: nothing there is of now
                if matches!(a.page, super::super::super::LOG | super::super::super::SETTINGS) {
                    continue;
                }
                for other in ["61%", "77%", "33%", "is full (100%)", "is full (99%)", "0% of it"] {
                    if told.contains(other) && !told.contains(&format!("1{other}")) {
                        no(format!("has {other:?}: {:?}", told.lines().find(|t| t.contains(other))));
                    }
                }
                for w in ["CPU is full (", "PC full", "is choking now", "still does since"] {
                    let may = if w.starts_with('i') || w.starts_with('s') { full || x.word == "Waiting" } else { full };
                    if told.contains(w) && !may {
                        no(format!("has {w:?}"));
                    }
                }
                if told.contains("PC was full from") != (x.words == FULL_ && !full && v.0 == 0 && v.1.is_none()) {
                    no("was full, or was not".into());
                }
                let want = match (v.0, v.1) {
                    (0, None) => {
                        let m = model(&a, R::new(0.0, 0.0, 600.0, 600.0));
                        let (word, said) = words(&a, &m);
                        if word != x.word || full != said.starts_with("The CPU is full (") || full && !said.contains(pct.as_deref().unwrap_or("-")) {
                            no(format!("{word}: {said}"));
                        }
                        if x.pressing.is_empty() && x.words == WAITED && !said.contains("Programs waited for the CPU from") {
                            no(format!("waited: {said}"));
                        }
                        if (m.load * 100.0 - x.cpu.unwrap_or(0.0) as f32).abs() > 0.01 {
                            no(format!("the orbit turns by {}", m.load));
                        }
                        for d in m.outer.dials.iter().filter(|d| d.name.starts_with("CPU is") || d.name == "CPU") {
                            seen += 1;
                            if (d.role, Some(&d.said), d.name == "CPU is full") != (x.ink, pct.as_ref(), full) {
                                no(format!("the gauge: {d:?}"));
                            }
                        }
                        true
                    }
                    (0, Some(LOAD)) => {
                        if let Some(p) = &pct {
                            if !told.contains(&format!("CPU {p}")) {
                                no("the chart has another number".into());
                            }
                            if !told.contains(if full { "PC full (" } else if x.ink == C::Warn { "PC busy (" } else { "PC lightly used (" }) {
                                no("another word".into());
                            }
                        }
                        true
                    }
                    (super::super::super::PLUGINS, _) => true,
                    _ => false,
                };
                if want && pct.is_some() && seen == 0 {
                    no("its number is nowhere".into());
                }
            }
        }
        let t = app();
        let none = || json!([]);
        let (full, waits) = (|ago: f64| load_of(&t, ago, ago, PEAK, none()), load_of(&t, 60.0, 60.0, WAITS, none()));
        let (slow, row) = (json!({"restrain": "calm"}), |kind: &str, feature: &str, ago: f64| json!({"kind": kind, "ts": t.time() - ago, "exe": "python.exe", "pid": 5, "feature": feature, "action": {"restrain": "calm"}}));
        let ov = |a: &mut App, open: Vec<Value>, rows: Vec<Value>| {
            let mut o = (*a.d.ov).clone();
            o.open = open.iter().map(super::super::super::history::open_row).collect();
            o.rows = rows.iter().map(super::super::super::history::open_row).collect();
            a.d.ov = std::sync::Arc::new(o);
        };
        let change = || json!({"ts": t.time() - 50.0, "exe": "python.exe", "pid": 5, "feature": "calm", "action": slow.clone()});
        let gone = |a: &mut App| {
            (a.d.up, a.d.ever) = (false, false);
            ov(a, vec![change()], vec![]);
        };
        // (what is on record or read, the words that have to be there)
        let mut states: Vec<(&str, App, &str)> = vec![
            ("full", plain_pc(97.3, full(60.0)), "nothing was slowed for it so far"),
            ("recovers", plain_pc(26.3, full(60.0)), "nothing was slowed for it"),
            ("full for more than a day", plain_pc(97.3, full(90_000.0)), "nothing was slowed for it so far"),
            ("waits", plain_pc(43.2, waits.clone()), "nothing was slowed for it so far"),
            ("waited", plain_pc(43.2, waits), "nothing was slowed for it"),
            ("helped", plain_pc(97.3, load_of(&t, 60.0, 60.0, PEAK, json!(["node.exe (9 processes): 40% CPU"]))), "helped once"),
            ("never full", plain_pc(13.0, Value::Null), "Your PC was not full"),
        ];
        states[3].1.d.reply["status"]["choke"]["pressing"] = json!(["waits"]);
        let mut more = |what, words, set: &dyn Fn(&mut App)| {
            let mut a = plain_pc(13.0, Value::Null);
            set(&mut a);
            states.push((what, a, words));
        };
        more("was full, in the store", "nothing was slowed for it", &|a| {
            a.d.full = stored(&[load_of(&t, 1800.0, 60.0, PEAK, json!([]))]);
            a.d.day[local(a.time() - 1800.0).h as usize % 24].full = 1;
        });
        more("was full, not in the store", "nothing was slowed for it", &|a| a.d.reply["status"]["choke"]["past"] = json!([load_of(&t, 1800.0, 60.0, PEAK, json!([]))]));
        more("the engine is gone, changes stay", "1 app is still changed from the last run.", &gone);
        more("off, changes stay", "1 app is still changed from the last run.", &|a| {
            gone(a);
            a.d.on = false;
        });
        more("off, not read", "Reading what is still changed.", &|a| {
            (a.d.up, a.d.ever, a.d.on) = (false, false, false);
            a.d.ov = std::sync::Arc::new(super::super::super::history::Overview { unread: true, ..Default::default() });
        });
        more("off", "Nothing on your PC is changed.", &|a| {
            (a.d.up, a.d.ever, a.d.on) = (false, false, false);
            ov(a, vec![], vec![]);
        });
        more("not read", "Reading what was done", &|a| {
            a.d.ov = std::sync::Arc::new(super::super::super::history::Overview { unread: true, ..Default::default() });
            assert!(crowd(a).look.progs.iter().any(|p| p.note == "What was done to it is not read yet"));
        });
        more("slowed, no row of it yet", "Reading what is changed right now.", &|a| {
            a.d.reply["status"]["choke"]["held"] = 9.into();
            ov(a, vec![], vec![]);
        });
        more("nothing is changed", "Nothing is changed right now.", &|a| ov(a, vec![], vec![]));
        more("a program was ended", "1 done in the last hour", &|a| ov(a, vec![], vec![row("ended", "calm", 600.0)]));
        more("a game runs", "A game runs now.", &|a| {
            a.d.reply["status"]["game"] = "game.exe".into();
            let mut o = (*a.d.ov).clone();
            o.sessions.clear();
            a.d.ov = std::sync::Arc::new(o);
        });
        more("the jobs are not read", "Background jobs: not read now", &|a| a.d.reply["status"]["job_list"] = Value::Null);
        more("a job that is not in the list of programs", "Background jobs: 2 jobs", &|a| a.d.reply["status"]["job_list"] = json!({"jobs": [{"exe": "new.exe", "n": 2}], "servers": [], "more": 0}));
        more("no job", "Background jobs: none runs now", &|a| a.d.reply["status"]["job_list"] = json!({"jobs": [], "servers": [], "more": 0}));
        more("the list of programs is older than the load", "What uses the most is not read yet.", &|a| {
            a.d.reply["status"]["cpu_total"] = 60.0.into();
            let mut p = (*a.d.procs).clone();
            (p.total_pct, p.cores) = (0.0, 16);
            a.d.procs = std::sync::Arc::new(p);
        });
        more("no decision since it started", "No decisions since Paceline started.", &|a| a.d.reply["recent"] = json!([]));
        for (what, mut a, words) in states {
            let mut l: Vec<(usize, Option<usize>, Page, f32)> = Page::ALL.iter().flat_map(|p| [(0, None, p.0, 1040.0), (0, None, p.0, 368.0)]).collect();
            l.extend((0..SHEETS.len()).map(|i| (0, Some(i), Page::Tidy, 1040.0)));
            l.extend((1..super::super::super::PAGES.len()).map(|i| (i, None, Page::Tidy, 1040.0)));
            let mut has = false;
            for v in l {
                (a.page, a.l.sheet, a.l.layout, a.w) = v;
                views += 1;
                a.build();
                let t = told(&a);
                has |= t.contains(words);
                for (w, may) in denials(&a) {
                    if t.contains(w) && !may {
                        bad.insert(format!("{what}: {v:?}: says {w:?}: {:?}", t.lines().find(|l| l.contains(w))));
                    }
                }
            }
            if !has {
                bad.insert(format!("{what}: nowhere {words:?}"));
            }
        }
        assert!(views > 1000 && bad.is_empty(), "{views} views, {} wrong: {:#?}", bad.len(), bad.iter().take(40).collect::<Vec<_>>());
    }
    /// After a time when programs only waited nothing says that the PC was full.
    #[test]
    fn a_time_of_waiting_is_not_called_full() {
        let mut a = app();
        a.d.reply["status"]["choke"]["past"] = Value::Null;
        a.d.day = [Hour { seen: true, ..Default::default() }; 24];
        a.d.day[3] = Hour { seen: true, full: 0, waited: 2, helped: 1 };
        a.build();
        let o = read(&a);
        assert!(o.contains("Waited 2 times") && o.contains("helped once") && !o.contains("Never full") && !o.contains("Full "), "{o}");
        a.d.day[4].full = 3;
        a.build();
        assert!(read(&a).contains("Full 3 times") && read(&a).contains("waited 2, helped once"));
    }
    /// Every page, every layout and every sheet of the Overview with low, middle and high readings: each temperature and each
    /// percentage that is seen has its colour, and no name, label or sentence has the blue.
    #[test]
    fn every_reading_on_every_page_has_its_colour() {
        // (the limits themselves, and the engine's own sentence about when it was full)
        let limit = |t: &str| ["or more", "or less", "under ", "over ", " to ", " budget", " was full ("].iter().any(|w| t.contains(w));
        let mut bad = Vec::new();
        let mut seen = [0; 2];
        for (name, v, role) in [("temps.cpu", 41.0, C::Cool), ("temps.gpu", 70.0, C::T1), ("temps.gpu", 82.0, C::Bad), ("load", 12.0, C::Cool), ("load", 75.0, C::Warn)] {
            let t = super::super::plugins::signal(name, &json!(v)).unwrap().1;
            assert_eq!(super::super::super::ui::pieces(&t)[0].role, Some(role), "{name} {v}");
        }
        for (cpu, ram, gpu, hot) in [(12.0, 21.0, 5.0, 41.0), (56.0, 57.0, 58.0, 55.0), (91.0, 92.0, 93.0, 82.0)] {
            let mut a = app();
            let st = &mut a.d.reply["status"];
            for (k, v) in [("cpu_total", cpu), ("gpu", gpu), ("temp_cpu", hot), ("temp_gpu", hot + 1.0)] {
                st[k] = v.into();
            }
            st["ram"] = json!({"pct": ram, "used_mb": ram * 320.0, "total_mb": 32000});
            a.d.disk = Some(gpu);
            a.d.bus = Some(json!({"plugins": {"fans": {"age_s": 1, "signals": {"temps.cpu": hot, "load": cpu}}}}));
            let mut p = (*a.d.procs).clone();
            (p.total_pct, p.core_pct) = (cpu, vec![cpu; 16]);
            a.d.procs = std::sync::Arc::new(p);
            let mut views: Vec<(usize, Option<usize>, Page)> = [Page::Tidy, Page::Wide, Page::Sea].map(|l| (0, None, l)).into();
            views.extend((0..SHEETS.len()).map(|i| (0, Some(i), Page::Tidy)));
            views.extend((1..super::super::super::PAGES.len()).map(|i| (i, None, Page::Tidy)));
            for (page, sheet, layout) in views {
                (a.page, a.l.sheet, a.l.layout) = (page, sheet, layout);
                a.build();
                a.root.walk(&mut |n| {
                    let K::Text { runs, font, .. } = &n.k else { return true };
                    for r in runs {
                        let role = r.role.unwrap_or(font.role);
                        let number = |t: &str| t.trim().parse::<f64>().ok();
                        let what = format!("{page} {sheet:?} {layout:?}: {:?} in {:?}", r.text, n.words());
                        if let Some(v) = r.text.strip_suffix(" \u{b0}C").and_then(number) {
                            seen[0] += 1;
                            if ![Sensor::Cpu, Sensor::Gpu].iter().any(|s| role == charts::temp_role(*s, v)) {
                                bad.push(format!("{what} is {role:?}"));
                            }
                        } else if let Some(v) = r.text.strip_suffix('%').filter(|_| !n.words().contains(&format!("{} of the time", r.text))).and_then(number) {
                            seen[1] += 1;
                            let low = [charts::load_ink(v), charts::level_ink(v, 70), charts::ram_ink(v), charts::level_ink(v, 85), if v >= 90.0 { C::Bad } else { charts::ram_ink(v) }];
                            if !low.contains(&role) {
                                bad.push(format!("{what} is {role:?}"));
                            }
                        } else if role == C::Cool && !r.text.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                            bad.push(format!("{what} is blue and no number"));
                        } else if r.role.is_none() && !limit(&r.text) && (r.text.contains("% ") || r.text.contains("%)") || r.text.contains(" \u{b0}C")) {
                            bad.push(format!("{what} has a number in it"));
                        }
                    }
                    true
                });
            }
        }
        bad.sort();
        bad.dedup();
        assert!(seen[0] >= 6 && seen[1] > 40 && bad.is_empty(), "{seen:?} {} {bad:#?}", bad.len());
    }
    /// Owner 2027-01-01: one rule for the same reading on every page (the busy page had orange from 30%).
    #[test]
    fn the_busy_page_and_the_overview_colour_a_percent_alike() {
        for (v, role, m, of) in [(30.0, C::Cool, 75.0, C::T1), (45.0, C::Cool, 86.0, C::Warn), (49.0, C::Cool, 47.0, C::Cool), (60.0, C::T1, 72.0, C::T1), (75.0, C::Warn, 96.0, C::Bad)] {
            let mut a = app();
            let st = &mut a.d.reply["status"];
            st["cpu_total"] = v.into();
            st["ram"] = json!({"pct": m, "used_mb": m * 320.0, "total_mb": 32000});
            let mut p = (*a.d.procs).clone();
            (p.total_pct, p.core_pct, p.cores) = (v, vec![v; 16], 16);
            a.d.procs = std::sync::Arc::new(p);
            for page in [None, Some(LOAD)] {
                a.l.sheet = page;
                a.build();
                for (v, role) in [(v, role), (m, of)] {
                    let (mut seen, want) = (Vec::new(), format!("{v:.0}%"));
                    a.root.walk(&mut |n| {
                        if let K::Text { runs, font, .. } = &n.k {
                            seen.extend(runs.iter().filter(|r| r.text == want).map(|r| r.role.unwrap_or(font.role)));
                        }
                        true
                    });
                    assert!(!seen.is_empty() && seen.iter().all(|r| *r == role), "sheet {page:?}, {v}%: {seen:?}");
                }
            }
        }
    }
    /// Each of these colours is read on the page and on a tile, also pointed at and pressed.
    #[test]
    fn the_colours_can_be_read_on_both_themes() {
        let light = |c: u32| {
            let l = |s: u32| {
                let v = (c >> s & 255) as f64 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * l(16) + 0.7152 * l(8) + 0.0722 * l(0)
        };
        for dark in [false, true] {
            for ink in [C::T1, C::T2, C::Cool, C::Warn, C::Bad, C::Acc] {
                for bg in [C::Bg, C::S1, C::S2, C::S3] {
                    let (x, y) = (light(ink.rgb(dark)), light(bg.rgb(dark)));
                    let ratio = (x.max(y) + 0.05) / (x.min(y) + 0.05);
                    assert!(ratio >= 4.5, "{ink:?} on {bg:?}, dark {dark}: {ratio:.2}");
                }
            }
        }
    }
    /// Nothing is made up without readings.
    #[test]
    fn no_reading_is_no_number() {
        let mut a = App::new(true, true, 1040.0);
        for (on, tried, words) in [(true, false, "Starting"), (true, true, "Not running"), (false, true, "Paceline is off")] {
            (a.d.on, a.d.tried) = (on, tried);
            a.build();
            let o = read(&a);
            assert!(o.contains(words) && !o.contains('%') && !o.contains(" ms") && !o.contains(" GB"), "{o}");
            assert!(a.scene.borrow().wait(1.0).is_none(), "nothing moves");
        }
    }
}
