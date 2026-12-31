//! The Overview: the orbit (src/app/window/orbit.rs) with what it says beside it, and eight tiles. A tile opens what the page
//! listed before (overview.rs, busy.rs, care.rs, rules.rs) in its place; Back returns. Pressing a program shows what can be
//! done with it, and pulling it to another ring sets its rule (rules.rs `plan`). The last 24 hours are behind the tile "Last hour".
use super::super::blocks::{self, Kind};
use super::super::history::helps;
use super::super::ring::{Act, Dial, Outer, Ring};
use super::super::orbit::{self, glyph_of, short_name, Glyph, Hour, Model, Mood, Prog, NORMAL, PAUSED, SLOWED};
use super::super::procs::Group;
use super::*;
use crate::base::{f, s};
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
    ("When your PC was full", "What filled it, what Paceline did, and what waits now."),
    ("Your background jobs", "They wait first when the PC is full or a game runs."),
    ("What is changed now", "Each change goes back when Paceline turns off or the program closes."),
    ("What needs you", "Only what Paceline cannot do by itself."),
    ("Rules and parts", "What each part of Paceline does now, your goals, and what it costs."),
    ("Taskbar and folder windows", "A restart of Explorer helps when they are slow."),
];
/// The orbit and the column beside it stand under each other below this width.
const BESIDE: f32 = 860.0;
const SIDE: f32 = 336.0;
/// The picture of the wide tile, in heights of the others' pictures. Below this width of the window all tiles stand under each
/// other.
const WIDE: f32 = 2.7;
const ONE_COL: f32 = 480.0;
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
                v.push(small(if alive(a) { "Nothing is on record of today yet." } else { "This shows while Paceline runs." }));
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
/// The time that is full now, or None.
fn full_now(st: &Value) -> Option<&Value> {
    Some(&st["choke"]["now"]).filter(|c| c.is_object())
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
    } else if full_now(st).is_some() {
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
fn load_now(a: &App) -> Option<f64> {
    num(&status(a)["cpu_total"]).or((a.d.procs.cores > 0).then_some(a.d.procs.total_pct))
}

/// What stands around the orbit: only what was chosen is worked out.
fn outer(a: &App) -> Outer {
    let st = status(a);
    let (busy, full) = (charts::LOAD.get().1, charts::RAM.get().1);
    let disk = a.d.disk;
    match a.l.ring {
        Ring::Nothing => Outer { ring: Ring::Nothing, ..Default::default() },
        Ring::Gauges => Outer { ring: Ring::Gauges, dials: vec![Dial::percent("Graphics", num(&st["gpu"]), busy), Dial::heat("Graphics heat", num(&st["temp_gpu"])), Dial::heat("CPU heat", num(&st["temp_cpu"])), Dial::percent("Disk", disk, busy)], ..Default::default() },
        Ring::Fullest => {
            let l = [("CPU", load_now(a), busy), ("Memory", num(&st["ram"]["pct"]), full), ("Graphics", num(&st["gpu"]), busy), ("Disk", disk, busy)];
            // the one that is on show stays until another one is clearly fuller: two alike ones do not take turns
            let was = a.scene.borrow().fullest();
            let most = l.iter().filter_map(|x| Some((x.1? + if was.as_deref().is_some_and(|w| w.starts_with(x.0)) { 5.0 } else { 0.0 }, x))).max_by(|x, y| x.0.total_cmp(&y.0));
            let mut d = most.map_or(Dial::percent("Nothing is read now", None, 0), |(_, x)| Dial::percent(x.0, x.1, x.2));
            if d.value.is_some() {
                // (a disk is never full of work in these words: they would say that it has no room left)
                d.name += if d.name == "Disk" { " is busiest" } else if d.value >= Some(0.9) { " is full" } else { " is fullest" };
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
        let why = if back { format!("Its change was taken back: {}", plain_why(&r.feature, &r.reason)) } else { format!("{}: {}", cap(&did(&r.action)), plain_why(&r.feature, &r.reason)) };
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
    m.cores = if a.d.cores.is_empty() { p.core_pct.iter().map(|c| *c as f32).collect() } else { a.d.cores.clone() };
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
    match m.mood {
        Mood::Off => two("Paceline is off", if a.d.up { "It undoes its changes now." } else { "Nothing on your PC is changed." }.into()),
        Mood::Down if a.d.tried && !a.d.up => two("Not running", "Nothing on your PC is watched or changed.".into()),
        Mood::Down => two("Starting", "The first readings come in a few seconds.".into()),
        Mood::Full => {
            let c = full_now(st).unwrap_or(&Value::Null);
            let slowed: Vec<String> = names(&c["calmed"]).iter().map(|x| paceline::pressure::app_name(x).to_string()).collect();
            let did = if slowed.is_empty() { " Programs wait for their turn.".into() } else { format!(" Paceline slowed {}.", behind(slowed)) };
            two("Full", format!("{}.{did}", cap(s(&c["words"]))))
        }
        Mood::Helped => {
            let what = slow_or_still(a).map_or("Some programs wait.".into(), |w| w + ".");
            two("Paceline made room", format!("{} goes first. {what}", m.who))
        }
        Mood::Calm => {
            let load = load_now(a);
            let busy = load.is_some_and(|v| charts::load_ink(v) == C::Bad);
            // (the numbers of the tile Programs, the program in the middle among them)
            let of = crowd(a).of.map(|l| l.len());
            let (slowed, paused) = (of[Kind::Slowed as usize], of[Kind::Paused as usize]);
            let n = of.iter().sum::<usize>() - slowed - paused;
            let rest: String = [(slowed, "slowed"), (paused, "paused")].iter().filter(|x| x.0 > 0).map(|x| format!(", {} {}", x.0, x.1)).collect();
            // (without an answer time nothing is said about waiting, and without a load not that it is calm)
            let wait = match m.late {
                Some(v) if v >= 15.0 => Some(format!("Programs wait {} for their turn.", ms(v))),
                Some(_) => Some("Nothing waits.".into()),
                None => None,
            };
            let run = (n > 0).then(|| format!("{} as they like{rest}.", count2(n, "program runs", "programs run")));
            let said: Vec<String> = wait.into_iter().chain(run).collect();
            two(if load.is_none() { "No reading" } else if busy { "Busy" } else { "Calm" }, if said.is_empty() { "How long programs wait is not read now.".into() } else { said.join(" ") })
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

/// `used`: the height of what stands over it.
fn orbit_page(a: &App, used: f32) -> Node {
    let wide = (a.w - 2.0 * SP4).min(PAGE_MAX);
    let beside = a.w >= BESIDE;
    // all of it is in sight in a window of the usual size
    let all = if beside { (a.shown_h() - used - SP4).max(560.0) } else { (wide + 12.0).min(520.0) };
    let w = if beside { wide - SIDE - SP4 } else { wide };
    // the choice of what is around it stands under it, where that takes no room from it
    let pick = beside && all - PICK >= w;
    let h = if pick { all - PICK } else { all };
    let m = model(a, R::new(0.0, 0.0, w, h));
    let (big, small) = words(a, &m);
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
    a.scene.borrow_mut().next = Some(m.clone());
    let mut stage = draw(h, move |c, _, _| scene.borrow().page(c)).id("").tag("stage").from(same).name(format!("{big}. {small} The program in use is in the middle, the others on the rings Normal, Slowed and Paused around it"));
    stage.kids = kids;
    let stage = stage.id(STAGE);
    // the pictures in the tiles take the room the words leave
    let pic = 44.0f32;
    let mut side = beside_it(a, &m, &big, &small, pic, beside);
    if beside {
        let over = side.lay(&a.g, 0.0, 0.0, SIDE) - all;
        side = beside_it(a, &m, &big, &small, (pic - over / (3.0 + WIDE)).floor().clamp(24.0, 60.0), beside);
        let left = if pick {
            let b = ctl(Look::Combo, "orbit-ring", a.l.ring.name(), |a| {
                let now = super::super::ring::ALL.iter().position(|x| x.0 == a.l.ring).unwrap_or(0);
                a.choose("orbit-ring", super::super::ring::ALL.iter().map(|x| x.2.to_string()).collect(), now, |a, i| a.set_ring(super::super::ring::ALL[i].0));
            }).name(format!("Around the orbit: {}. Choose what is there", a.l.ring.name()));
            col(vec![stage, row(0.0, vec![col(vec![]).star(), b.hug(), col(vec![]).star()]).top(2.0)])
        } else {
            stage
        };
        return row(SP4, vec![left.star(), side.w(SIDE)]);
    }
    colg(SP3, vec![stage, side])
}
fn share(v: f32) -> String {
    let p = v as f64 * 100.0;
    if p >= 0.95 { format!("{p:.0}%") } else if p > 0.0 { "under 1%".into() } else { "0%".into() }
}
/// A control of the orbit: where it is follows the picture (mod.rs `place`).
fn spot(id: &str, name: String, act: impl Fn(&mut App) + 'static) -> Node {
    draw(0.0, |_, _, _| {}).id(id).name(name).tag("orb").click(act)
}
fn beside_it(a: &App, m: &Model, big: &str, small: &str, pic: f32, beside: bool) -> Node {
    let mut v = vec![text(big, 30.0, C::T1).strong().head(1).live(), text(small, MD, C::T2).top(SP1), numbers(a).m(0.0, SP5, 0.0, SP4)];
    v.extend(event(a, m).map(|n| n.bot(SP3)));
    let least = if a.w < ONE_COL { 4000.0 } else if beside { 150.0 } else { 140.0 };
    let two = |l: [usize; 2]| tiles(least, SP2, l.map(|i| tile(a, i, pic)).into());
    v.push(colg(SP2, vec![two([LOAD, MEMORY]), programs(a, (pic * WIDE).round()), two([FULL, NEEDS]), two([PARTS, EXPLORER])]));
    col(v).pad(0.0, if beside { SP2 } else { 0.0 }, 0.0, 0.0)
}
/// CPU, graphics card and memory. A missing one says so.
fn numbers(a: &App) -> Node {
    let st = status(a);
    let pct = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.0}%"));
    let temp = |k: &str, w: &str| num(&st[k]).map_or(w.to_string(), |t| format!("{w}, {}", if charts::temp_role(t) == C::Cool { format!("{t:.0} °C") } else { ink(charts::temp_role(t), format!("{t:.0} °C")) }));
    let one = |big: String, small: String| col(vec![text(big, LG, C::T1).strong().one().tab(), text(small, SM, C::T2).one()]).star();
    let v = vec![one(pct(load_now(a)), temp("temp_cpu", "CPU")), one(pct(num(&st["gpu"])), temp("temp_gpu", "GPU")), one(num(&st["ram"]["used_mb"]).map_or("-".into(), gb0), "Memory".into())];
    row(SP3, v)
}
fn gb0(mb: f64) -> String {
    format!("{:.0} GB", mb / 1024.0)
}

// ---------- the card: what happened, and what can be taken back ----------

fn box_with(hot: bool, icon: Glyph, title: String, sub: String, more: Vec<Node>) -> Node {
    let disc = draw(28.0, move |c, r, _| {
        c.dot(r.x + 14.0, r.y + 14.0, 14.0, if hot { C::Acc } else { C::S3 });
        orbit::glyph(c, icon, r.x + 14.0, r.y + 14.0, 17.0, if hot { C::OnAcc } else { C::T2 }, 2.0);
    }).w(28.0).from((hot, icon));
    let mut w = vec![text(title, MD, C::T1).strong().live()];
    if !sub.is_empty() {
        w.push(text(sub, SM, if hot { C::T1 } else { C::T2 }));
    }
    let mut v = vec![row(SP3, vec![disc, col(w).star().mid()])];
    v.extend(more);
    col(v).bg(if hot { C::HeartAcc } else { C::S1 }).rad(8.0).pad(SP3, SP3, SP3, SP3)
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
        return Some(box_with(true, Glyph::Window, title, sub, vec![primary("orb-undo", "Undo", rules::take_back).name(format!("Undo: {}", b.title)).off(a.busy("rules")).wide().top(SP3)]));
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
        one.then(|| primary("orb-felt", "Undo", felt_worse).name("Felt worse: undo the last change").off(a.busy("felt")).wide().top(SP3)).into_iter().collect::<Vec<_>>()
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
        return Some(box_with(true, Glyph::Window, did, waited(c).unwrap_or(format!("Since {}, {}", hm(ts(c)), dur((a.time() - ts(c)).max(0.0)))), undo()));
    }
    if m.mood == Mood::Helped {
        let back = if s(&st["game"]).is_empty() && list(&st["games"]).is_empty() { "What Paceline slowed or paused goes on by itself when there is room again." } else { "What Paceline changed goes back when the game closes." };
        return Some(box_with(true, Glyph::Window, slow_or_still(a).unwrap_or("Made room".into()), back.into(), undo()));
    }
    // the last help on record
    let last = a.d.full.iter().rev().find(|e| helps(e) && full.is_none_or(|c| ts(c) as u64 != e.ts));
    Some(match last {
        Some(e) => {
            let v = serde_json::to_value(e).unwrap_or_default();
            let n = e.calmed.len();
            let what = format!("{}{}", cap(&e.words.split(" (").next().unwrap_or("").replacen(" is ", " was ", 1)), if n > 0 { format!(", {} slowed for {}", count(n, "program"), dur(e.end.saturating_sub(e.ts).max(1) as f64)) } else { String::new() });
            box_with(false, Glyph::Clock, format!("Last help {}", ago(e.ts as f64, a.time())), waited(&v).map_or(what.clone(), |w| format!("{what}. {w}")), vec![])
        }
        None if a.d.ov.unread => box_with(false, Glyph::Clock, "Reading what was done".into(), String::new(), vec![]),
        None if !a.d.day.iter().any(|h| h.seen) => box_with(false, Glyph::Clock, "No record yet".into(), "What Paceline does shows here.".into(), vec![]),
        None => box_with(false, Glyph::Clock, "No help was needed".into(), format!("Your PC was not full {}.", on_record(&a.d.day)), vec![]),
    })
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

fn tile(a: &App, i: usize, h: f32) -> Node {
    let st = status(a);
    let day = a.d.day;
    let (full, helped) = day.iter().fold((0, 0), |x, h| (x.0 + h.full as usize, x.1 + h.helped as usize));
    let known = day.iter().any(|h| h.seen);
    let hours = on_record(&day);
    let acts = overview::actions(a).len();
    let goals = a.d.rules.as_ref().map(|d| list(&d["goals"]).iter().map(|g| yes(&g["on"])).collect::<Vec<_>>());
    let ram = &st["ram"];
    let none = if a.d.on && !a.d.tried { "no reading yet" } else { "no reading now" };
    let (title, sub): (String, String) = match i {
        LOAD => ("Last hour".into(), load_now(a).map_or(none.into(), |v| format!("CPU {v:.0}%"))),
        MEMORY => ("Memory".into(), num(&ram["used_mb"]).zip(num(&ram["total_mb"])).map_or(none.into(), |(u, t)| format!("{:.1} of {:.0} GB", u / 1024.0, t / 1024.0))),
        FULL => (if full > 0 { format!("Full {}", times(full)) } else if known { "Never full".into() } else { "When it was full".into() }, if full > 0 { format!("helped {}", times(helped)) } else if known { hours } else { "no record yet".into() }),
        NEEDS => ("Needs you".into(), if acts == 0 && a.d.on && !a.d.tried { none.into() } else if acts == 0 { "nothing right now".into() } else { ink(C::Warn, count(acts, "thing")) }),
        PARTS => ("Rules and parts".into(), goals.as_ref().map_or("not read yet".into(), |g| format!("{} on", count(g.iter().filter(|x| **x).count(), "goal")))),
        _ => ("Restart Explorer".into(), if a.busy("explorer") { "restarting" } else { "if it is slow" }.into()),
    };
    let pic: Node = match i {
        LOAD => last_hour(a, h),
        MEMORY => memory(a, h),
        FULL => columns(day, local(a.time()).h as usize % 24, h),
        NEEDS => draw(h, move |c, r, _| {
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            if acts == 0 {
                c.circle(x, y, 12.0, C::Ctrl, 2.0, &[]);
                c.poly(&[(x - 5.5, y), (x - 1.5, y + 4.5), (x + 6.0, y - 4.5)], C::T2, 2.2);
            } else {
                c.dot(x, y, 12.0, C::Warn);
                let s = measure(c.g, "!", MD, true);
                c.text("!", x - s.0 / 2.0, y - s.1 / 2.0, MD, C::S1, true);
            }
        }).from(acts),
        PARTS => {
            let g = goals.clone().unwrap_or_default();
            let k = g.clone();
            draw(h, move |c, r, _| (0..3).for_each(|i| {
                let on = g.get(i).copied();
                let step = (r.h / 3.0).min(13.0);
                let (x, y) = (r.x + r.w / 2.0 - 13.0, r.y + (r.h - 3.0 * step) / 2.0 + i as f32 * step);
                let b = R::new(x, y + 1.0, 26.0, step - 3.0);
                if on == Some(true) { c.round(b, b.h / 2.0, C::Ctrl) } else { c.frame(b, b.h / 2.0, C::Ctrl, 1.2) }
                if let Some(on) = on {
                    c.dot(if on { b.right() - b.h / 2.0 } else { b.x + b.h / 2.0 }, b.y + b.h / 2.0, b.h / 2.0 - 2.0, if on { C::T1 } else { C::Ctrl });
                }
            })).from(k)
        }
        _ => draw(h, |c, r, _| {
            let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
            let b = R::new(x - 24.0, y - 14.0, 48.0, 28.0);
            c.round(b, 3.0, C::S3);
            c.round(R::new(b.x, b.bottom() - 7.0, b.w, 7.0), 2.0, C::Ctrl);
            c.arc(x, y - 4.0, 5.5, 0.12, 0.92, C::T2, 1.8);
            c.area(&[(x + 1.0, y - 12.5), (x + 6.5, y - 9.6), (x + 1.4, y - 6.4)], C::T2, 1.0);
        }).from(0),
    };
    col(vec![pic, text(title.clone(), MD, C::T1).strong().one().top(SP1), text(sub.clone(), XS, C::T2).one()]).bg(C::S1).rad(8.0).pad(SP3, SP2, SP3, SP2).id(format!("tile-{i}")).name(format!("{title}, {}. Open {}", plain(sub), SHEETS[i].0)).click(move |a| open(a, i))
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
    let mut c = Crowd { look: blocks::Look { ts: p.ts, secs: p.secs, progs: vec![] }, of: Default::default(), jobs: vec![], more_jobs: f(&l["more"]) as usize };
    for g in &p.groups {
        let key = g.name.to_lowercase();
        let n = g.count.max(1);
        let known = g.pids.len() == n && g.each.len() == n;
        let mut b: Vec<blocks::Block> = (0..n).map(|i| {
            let (id, load) = if known { (g.pids[i], g.each[i]) } else { (i as u32, g.cores as f32 / n as f32) };
            blocks::Block { key: format!("{key}/{id}"), load: load / all, kind: Kind::Left }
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
            let why = plain_why(&r.feature, &r.reason);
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
        c.of[state as usize].push(name.clone());
        c.jobs.extend(job.map(|j| (name.clone(), j.1)));
        let note = match job {
            Some(j) if j.1 < n => format!("{} of the {n} are background jobs{}", j.1, if low { ", at low priority as always" } else { "" }),
            Some(_) => format!("A background job{}", if low { ", at low priority as always" } else { "" }),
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
/// One tile over both columns: all programs that run, as big as what they use, in the colour of their state. A press
/// on a job opens the jobs, on any other one what is changed; the keyboard and a screen reader have a control for each.
fn programs(a: &App, h: f32) -> Node {
    let st = status(a);
    let c = crowd(a);
    let all = c.look.progs.len();
    let [_, changed, raised, moved, slowed, paused] = &c.of;
    let low = f(&st["hold_state"]["low_priority"]) as usize;
    let jobs = c.jobs.iter().map(|j| j.1).sum::<usize>() + c.more_jobs;
    // the line under it is the key of its colours: each number has its place, so none ever moves another one
    let counts = [(Kind::Left, all - slowed.len() - paused.len(), "normal"), (Kind::Slowed, slowed.len(), "slowed"), (Kind::Paused, paused.len(), "paused")];
    let digits = all.to_string().len().max(3);
    let (line, whole) = if all == 0 {
        let t = if a.d.on && !a.d.tried { "no reading yet" } else { "no reading now" };
        (text(t, XS, C::T2).one(), t.to_string())
    } else {
        let one = |(k, n, w): &(Kind, usize, &str)| {
            let (fill, _, edge) = blocks::colours(*k);
            let t = format!("{n} {w}");
            let room = measure(&a.g, &format!("{} {w}", "0".repeat(digits)), XS, false).0.ceil() + 1.0;
            let mark = draw(9.0, move |c, r, _| {
                c.round(r, 2.0, fill);
                if let Some(e) = edge {
                    c.frame(r, 2.0, e, 1.25);
                }
            }).w(9.0).from(*k);
            row(SP1, vec![mark.mid(), text(t, XS, C::T2).one().tab().mid()]).w(9.0 + SP1 + room)
        };
        (row(SP2, counts.iter().map(one).collect()), counts.iter().map(|x| format!("{} {}", x.1, x.2)).collect::<Vec<_>>().join(", "))
    };
    let some = c.look.progs.iter().any(|p| p.job);
    let said = a.l.block.as_ref().map(|k| a.blocks.borrow().words(k)).filter(|w| !w.is_empty()).map_or(String::new(), |w| format!("{}. ", w.join(". ")));
    let mine = |job: bool| a.on_blocks().filter(|j| *j == job).map_or("", |_| &said);
    let list_: String = [(slowed, "Slowed"), (paused, "Paused"), (moved, "Moved to other cores"), (raised, "Raised to a higher priority"), (changed, "Changed")].iter().filter(|x| !x.0.is_empty()).map(|x| format!(" {}: {}.", x.1, few(x.0, 40))).collect();
    let names = c.jobs.iter().map(|j| if j.1 > 1 { format!("{} {}", j.0, j.1) } else { j.0.clone() }).collect::<Vec<_>>().join(", ");
    let blocks_ = a.blocks.clone();
    let scene = a.scene.clone();
    let spot = |i: usize, name: String| draw(0.0, |_, _, _| {}).id(format!("tile-{i}")).name(name).tag("key").click(move |a| open(a, i));
    let mut pic = draw(h, move |c, _, _| {
        if !scene.borrow().glides() {
            blocks_.borrow().paint(c, scene.borrow().now());
        }
    }).from(1).id(super::super::BLOCKS);
    pic.kids.push(spot(CHANGED, format!("{}Programs, {whole}.{list_} Open {}", mine(false), SHEETS[CHANGED].0)));
    if some {
        pic.kids.push(spot(JOBS, format!("{}Background jobs, {}: {names}{}. Open {}", mine(true), count(jobs, "job"), if c.more_jobs > 0 { format!(" and {} more", c.more_jobs) } else { String::new() }, SHEETS[JOBS].0)));
    }
    a.blocks.borrow_mut().next = Some(c.look);
    // (no job runs: what the jobs have to say is still a press away)
    let title = text("Programs", MD, C::T1).strong().one().star().mid();
    let right = if some {
        text(if low > 0 { format!("{} at low priority", count(low, "job")) } else { count(jobs, "job") }, XS, C::T2).one().hug().mid()
    } else {
        text("Background jobs", XS, C::T2).hug().pad(SP1, SP1, SP1, SP1).id(format!("tile-{JOBS}")).name(format!("Background jobs: none runs now. Open {}", SHEETS[JOBS].0)).click(|a| open(a, JOBS)).mid()
    };
    let head = row(SP2, vec![title, right]).top(SP1);
    col(vec![pic, head, line]).bg(C::S1).rad(8.0).pad(SP3, SP2, SP3, SP2).id(super::super::PROGRAMS).click(|a| {
        let at = a.now.mouse.and_then(|(x, y)| a.blocks.borrow().hit(x, y));
        let job = at.is_some_and(|k| a.blocks.borrow().is_job(&k));
        open(a, if job { JOBS } else { CHANGED });
    }).hits(|_, _| true)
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
            let x = (r.x + m * r.w).clamp(r.x + 4.0, r.right() - 4.0);
            c.area(&[(x, r.bottom() - 8.0), (x - 4.0, r.bottom()), (x + 4.0, r.bottom())], C::Acc, 1.0);
        }
        if let Some(v) = dot {
            c.dot(r.right() - 3.0, y(v).clamp(r.y + 3.0, r.bottom() - 3.0), 3.0, C::T1);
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
/// How often the PC was full in each hour of the day; the hour that runs is amber.
fn columns(day: [Hour; 24], now: usize, h: f32) -> Node {
    draw(h, move |c, r, _| {
        let most = day.iter().map(|h| h.full).max().unwrap_or(0).max(4) as f32;
        let w = r.w / 24.0;
        for (i, x) in day.iter().enumerate() {
            let at = r.x + i as f32 * w;
            c.fill(R::new(at, r.bottom() - 1.0, (w - 2.0).max(1.0), 1.0), C::Line);
            if x.full > 0 {
                let t = (x.full as f32 / most * (r.h - 3.0)).max(3.0);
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
        a.d.reply["status"]["choke"]["now"] = json!({"ts": 1, "words": "the CPU is full (90%)", "calmed": calmed});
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
        let n = a.d.procs.groups.len();
        a.d.reply["status"]["hold_state"]["low_priority"] = 29.into();
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "node.exe", "pid": 6, "n": 16, "feature": "jobs", "action": {"restrain": "full"}})]);
        let says = |a: &App, slow: usize, still: usize| {
            let o = read(a);
            assert!(o.contains(&format!("{} normal", n - slow - still)) && o.contains(&format!("{slow} slowed")) && o.contains(&format!("{still} paused")) && o.contains("29 jobs at low priority"), "{o}");
        };
        says(&a, 0, 0);
        let places = |a: &App| {
            let mut v = vec![];
            a.root.walk(&mut |n| {
                if n.words().ends_with(" normal") || n.words().ends_with(" slowed") || n.words().ends_with(" paused") {
                    v.push(n.r.x);
                }
                true
            });
            v
        };
        let was = places(&a);
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "chat.exe", "pid": 5, "feature": "calm", "reason": "game.exe runs and goes first", "action": {"restrain": "calm"}}), json!({"ts": 1, "exe": "browser.exe", "pid": 5, "feature": "restraint", "action": {"cpu_sets": [256, 257]}})]);
        says(&a, 1, 0);
        assert!(a.blocks.borrow().boxes().iter().any(|b| b.0.starts_with("browser.exe") && b.2 == Kind::Moved), "moved is normal, with an edge");
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "python.exe", "pid": 5, "feature": "hold", "reason": "game running (game.exe)", "action": "suspend"})]);
        says(&a, 0, 1);
        assert!(was.len() == 3 && was == places(&a), "no number moves another one");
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
        assert!(g.acts.is_empty() && g.dials[3].role == C::Warn && g.dials[3].said == "97%" && g.dials[2].role == C::Warn && g.dials[1].role == C::Cool);
        // one heat has one colour, on the ring and in the numbers
        for (t, role) in [(59.5, C::Warn), (61.0, C::Warn), (74.5, C::Warn), (79.0, C::Bad), (48.0, C::Cool)] {
            a.d.reply["status"]["temp_cpu"] = t.into();
            a.build();
            assert_eq!((outer(&a).dials[2].role, charts::temp_role(t)), (role, role), "{t}");
            assert!(read(&a).contains(&format!("CPU, {t:.0} °C")), "{t}");
        }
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
                assert_eq!((p.blocks.iter().filter(|b| b.kind == Kind::Slowed).count(), p.done.as_slice()), (1, &["Slowed down a little: the CPU is full".to_string()][..]), "{exe}");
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
                a.d.reply["status"]["choke"]["now"] = json!({"ts": 5, "words": "the CPU is full (90%)", "calmed": ["editor.exe (6 processes): 31% CPU", "chat.exe: 20% CPU", "gone.exe: 9% CPU", "old.exe: 9% CPU"], "paused": 0});
            }
            add_rule(&mut a, json!({"name": "python.exe", "kind": "custom", "from": "app", "gets": ["Below normal priority"], "priority": "below_normal", "cpu_set": null, "never_slowed": false}));
            let row = |exe: &str| json!({"ts": 1, "exe": exe, "pid": 5, "feature": "calm", "action": {"restrain": "calm"}});
            open_rows(&mut a, vec![row("editor.exe"), row("chat.exe"), row("ended.exe")]);
            let o = read(&a);
            assert!(o.contains("3 slowed") && o.contains("3 programs run slowed") && !o.contains("Slowed 4") && !o.contains("2 more") && !o.contains("2 programs") && !o.contains("4 programs"), "{o}");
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
