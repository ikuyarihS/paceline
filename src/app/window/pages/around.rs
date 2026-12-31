//! The Overview: the orbit (src/app/window/orbit.rs) with what it says beside it, and eight tiles. A tile opens what the page
//! listed before (overview.rs, busy.rs, care.rs, rules.rs) in its place; Back returns. Pressing a program shows what can be
//! done with it, pulling it to another ring sets its rule (rules.rs `plan`), pressing an hour shows what is on record of it.
use super::super::history::{helps, hour_span, past, Past};
use super::super::orbit::{self, glyph_of, short_name, Glyph, Hour, Model, Mood, Prog, Scene, NORMAL, PAUSED, SLOWED};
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

/// The programs Paceline (or a rule of yours) slowed or paused: how many processes of each.
fn held(a: &App) -> BTreeMap<String, (usize, usize)> {
    let mut m: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for r in overview::open_now(a) {
        let (slow, still) = if *r.action == "suspend" { (0, 1) } else if r.action.get("restrain").is_some() || matches!(s(&r.action["priority"]), "idle" | "below_normal") { (1, 0) } else { continue };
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
    if a.l.hour.is_some() {
        Mood::Past
    } else if !a.d.on {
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

/// What the orbit shows, for an orbit in the box `r`.
pub fn model(a: &App, r: R) -> Model {
    let (st, now, p) = (status(a), a.time(), &a.d.procs);
    let mood = mood(a);
    let mut m = Model { mood, hours: a.d.day, now_h: local(now).h as usize % 24, hour: a.l.hour, chosen: a.l.sel.clone(), ..Default::default() };
    if let Some(h) = a.l.hour {
        return past_model(a, m, h, orbit::room(r));
    }
    let games = busy::game_names(a);
    let who = front(st);
    (m.who, m.glyph) = match mood {
        Mood::Off => ("Off".into(), Glyph::Off),
        Mood::Down => (if a.d.tried && !a.d.up { "Not running" } else { "Starting" }.into(), Glyph::Off),
        _ if who.is_empty() => ("Desktop".into(), Glyph::Window),
        _ => (short_name(who), glyph_of(who, if s(&st["game"]).is_empty() { busy::kind_of_name(a, who) } else { "games" })),
    };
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
/// An hour that is over, from its record alone.
fn past_model(a: &App, mut m: Model, h: usize, room: usize) -> Model {
    m.who = format!("{h}:00 to {}:00", (h + 1) % 24);
    m.glyph = Glyph::Clock;
    let Some(p) = a.l.past.as_ref().filter(|p| p.hour == h) else {
        (m.big, m.under) = ("...".into(), "reading".into());
        return m;
    };
    m.late = p.late;
    (m.big, m.under) = match p.late {
        Some(v) => (ms(v), "to answer then".into()),
        None if p.n == 0 => ("-".into(), "no record".into()),
        None => ("-".into(), "not measured then".into()),
    };
    let slowed = |e: &str| p.calmed.iter().any(|c| c.eq_ignore_ascii_case(e));
    let mut l: Vec<(String, f64)> = p.top.clone();
    l.extend(p.calmed.iter().filter(|c| !p.top.iter().any(|t| t.0.eq_ignore_ascii_case(c))).map(|c| (c.clone(), 0.0)));
    // each ring's small ones are one dot, as in the picture of now
    let rest = |l: &[(String, f64)], on: bool| l.iter().filter(|x| slowed(&x.0) == on).count();
    let mut k = l.len().min(room);
    while k > 0 && k + [false, true].iter().filter(|o| rest(&l[k..], **o) > 0).count() > room {
        k -= 1;
    }
    m.progs = l[..k].iter().map(|(e, v)| Prog { key: e.to_lowercase(), name: short_name(e), glyph: glyph_of(e, busy::kind_of_name(a, e)), ring: if slowed(e) { SLOWED } else { NORMAL }, share: (v / 100.0) as f32, more: 0 }).collect();
    for on in [false, true] {
        let n = rest(&l[k..], on);
        if n > 0 {
            let share = l[k..].iter().filter(|x| slowed(&x.0) == on).map(|x| x.1).sum::<f64>() / 100.0;
            m.progs.push(Prog { key: format!("more-{}", on as usize), name: if n == 1 { "small one" } else { "small ones" }.into(), ring: if on { SLOWED } else { NORMAL }, share: share as f32, more: n, ..Default::default() });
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
            _ => format!("{}, {} and {}", n[0], n[1], count(n.len() - 2, "more")).replace("mores", "more"),
        }
    };
    match m.mood {
        Mood::Off => two("Paceline is off", if a.d.up { "It undoes its changes now." } else { "Nothing on your PC is changed." }.into()),
        Mood::Down if a.d.tried && !a.d.up => two("Not running", "Nothing on your PC is watched or changed.".into()),
        Mood::Down => two("Starting", "The first readings come in a few seconds.".into()),
        Mood::Past => {
            let h = m.hour.unwrap_or(0);
            let (from, _) = hour_span(h, a.time());
            let day = if local(from).day == local(a.time()).day { "Today" } else { "Yesterday" };
            let sub = match a.l.past.as_ref().filter(|p| p.hour == h) {
                None => "Reading what is on record.".to_string(),
                Some(p) if p.n == 0 && p.full == 0 => "Nothing is on record: Paceline was off or the PC asleep.".into(),
                Some(p) if p.full == 0 => "The PC was never full.".into(),
                Some(p) => format!("Full {}, Paceline helped {}.", times(p.full), if p.helped == p.full { "each time".into() } else { times(p.helped) }),
            };
            (format!("{day}, {h}:00"), sub)
        }
        Mood::Full => {
            let c = full_now(st).unwrap_or(&Value::Null);
            let slowed: Vec<String> = names(&c["calmed"]).iter().map(|x| paceline::pressure::app_name(x).to_string()).collect();
            let did = if slowed.is_empty() { " Programs wait for their turn.".into() } else { format!(" Paceline slowed {}.", behind(slowed)) };
            two("Full", format!("{}.{did}", cap(s(&c["words"]))))
        }
        Mood::Helped => {
            let (slow, still) = (m.progs.iter().filter(|p| p.ring == SLOWED).map(|p| p.more.max(1)).sum::<usize>(), m.progs.iter().filter(|p| p.ring == PAUSED).map(|p| p.more.max(1)).sum::<usize>());
            let what = match (slow, still) {
                (0, 0) => "Some programs wait.".into(),
                (n, 0) => format!("{} slowed.", count2(n, "program runs", "programs run")),
                (0, n) => format!("{} paused.", count2(n, "program is", "programs are")),
                (n, k) => format!("{} slowed, {k} paused.", count2(n, "program runs", "programs run")),
            };
            two("Paceline made room", format!("{} goes first. {what}", m.who))
        }
        Mood::Calm => {
            let load = load_now(a);
            let busy = load.is_some_and(|v| charts::load_ink(v) == C::Bad);
            let slow = m.progs.iter().filter(|p| p.ring != NORMAL).map(|p| p.more.max(1)).sum::<usize>();
            let n = m.progs.iter().filter(|p| p.ring == NORMAL && p.more == 0).count() + m.progs.iter().filter(|p| p.ring == NORMAL).map(|p| p.more).sum::<usize>();
            // (without an answer time nothing is said about waiting, and without a load not that it is calm)
            let wait = match m.late {
                Some(v) if v >= 15.0 => Some(format!("Programs wait {} for their turn.", ms(v))),
                Some(_) => Some("Nothing waits.".into()),
                None => None,
            };
            let run = (n > 0).then(|| format!("{} as they like{}.", count2(n, "program runs", "programs run"), if slow > 0 { format!(", {slow} slowed") } else { String::new() }));
            let said: Vec<String> = wait.into_iter().chain(run).collect();
            two(if load.is_none() { "No reading" } else if busy { "Busy" } else { "Calm" }, if said.is_empty() { "How long programs wait is not read now.".into() } else { said.join(" ") })
        }
    }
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
    let h = if beside { (a.shown_h() - used - SP4).max(560.0) } else { (wide + 12.0).min(520.0) };
    let w = if beside { wide - SIDE - SP4 } else { wide };
    let m = model(a, R::new(0.0, 0.0, w, h));
    let (big, small) = words(a, &m);
    let scene = a.scene.clone();
    let mut kids = vec![spot(orbit::DAY, "The last 24 hours, one mark for each. Press one to see what is on record of it, the arrow keys go on from it".into(), |a| day_pressed(a)), spot(orbit::HEART, format!("In use: {}, {} {}. Show what uses the PC", m.who, m.big, m.under), |a| open(a, LOAD))];
    for p in &m.progs {
        let state = orbit::RINGS[p.ring].1.to_lowercase();
        let key = p.key.clone();
        if p.more > 0 {
            kids.push(spot(&format!("orb-{key}"), format!("{} more, {state}, {} of the CPU together. Show what uses the PC", p.more, share(p.share)), |a| open(a, LOAD)));
        } else {
            kids.push(spot(&format!("orb-{key}"), format!("{}, {state}, {} of the CPU. Show what can be done", p.name, share(p.share)), move |a| choose(a, &key)));
        }
    }
    let same = number_of((format!("{:?}{:?}{}{:?}", m.mood, m.hours, m.now_h, m.hour), m.progs.iter().map(|p| p.ring).collect::<Vec<_>>()));
    a.scene.borrow_mut().next = Some(m.clone());
    let mut stage = draw(h, move |c, r, _| scene.borrow().page(c, r)).id("").tag("stage").from(same).name(format!("{big}. {small} The program in use is in the middle, the others on the rings Normal, Slowed and Paused around it"));
    stage.kids = kids;
    let stage = stage.id(STAGE);
    // the pictures in the tiles take the room the words leave
    let pic = 44.0f32;
    let mut side = beside_it(a, &m, &big, &small, pic, beside);
    if beside {
        let over = side.lay(&a.g, 0.0, 0.0, SIDE) - h;
        side = beside_it(a, &m, &big, &small, (pic - over / 4.0).floor().clamp(24.0, 60.0), beside);
        return row(SP4, vec![stage.star(), side.w(SIDE)]);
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
    let mut v = vec![text(big, 30.0, C::T1).strong().head(1).live(), text(small, MD, C::T2).top(SP1), numbers(a, m).m(0.0, SP5, 0.0, SP4)];
    v.extend(event(a, m).map(|n| n.bot(SP3)));
    v.push(tiles(if beside { 150.0 } else { 140.0 }, SP2, (0..SHEETS.len()).map(|i| tile(a, i, pic)).collect()));
    col(v).pad(0.0, if beside { SP2 } else { 0.0 }, 0.0, 0.0)
}
/// CPU, graphics card and memory, of now or of the hour that is looked at. A missing one says so.
fn numbers(a: &App, m: &Model) -> Node {
    let st = status(a);
    let past = a.l.past.as_ref().filter(|p| m.mood == Mood::Past && Some(p.hour) == m.hour);
    let pct = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.0}%"));
    let temp = |k: &str, w: &str| num(&st[k]).map_or(w.to_string(), |t| format!("{w}, {}", if charts::temp_role(t) == C::Cool { format!("{t:.0} °C") } else { ink(charts::temp_role(t), format!("{t:.0} °C")) }));
    let one = |big: String, small: String| col(vec![text(big, LG, C::T1).strong().one().tab(), text(small, SM, C::T2).one()]).star();
    let v = match (m.mood, past) {
        (Mood::Past, p) => vec![one(pct(p.filter(|p| p.n > 0).map(|p| p.cpu)), "CPU on average".into()), one(pct(p.and_then(|p| p.gpu)), "GPU".into()), one(p.and_then(|p| p.ram_mb).map_or("-".into(), gb0), "Memory".into())],
        _ => vec![one(pct(load_now(a)), temp("temp_cpu", "CPU")), one(pct(num(&st["gpu"])), temp("temp_gpu", "GPU")), one(num(&st["ram"]["used_mb"]).map_or("-".into(), gb0), "Memory".into())],
    };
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
    if let Some(h) = m.hour {
        return Some(past_card(a, h));
    }
    if !a.l.sel.is_empty() {
        if let Some(n) = program_card(a, m) {
            return Some(n);
        }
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
        // (the programs by name: "slowed" counts their processes)
        let n = names(&c["calmed"]).len();
        let paused = f(&c["paused"]) as usize;
        let did = [(n > 0).then(|| format!("Slowed {}", count(n, "program"))), (paused > 0).then(|| if n > 0 { format!("paused {}", count(paused, "job")) } else { format!("Paused {}", count(paused, "job")) })].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let did = if did.is_empty() { "Slowed what filled the PC".into() } else { did };
        return Some(box_with(true, Glyph::Window, did, waited(c).unwrap_or(format!("Since {}, {}", hm(ts(c)), dur((a.time() - ts(c)).max(0.0)))), undo()));
    }
    if m.mood == Mood::Helped {
        let (slow, still) = held(a).values().fold((0, 0), |x, v| if v.1 >= v.0 { (x.0, x.1 + 1) } else { (x.0 + 1, x.1) });
        let did = [(slow > 0).then(|| format!("Slowed {}", count(slow, "program"))), (still > 0).then(|| if slow > 0 { format!("paused {still}") } else { format!("Paused {}", count(still, "program")) })].into_iter().flatten().collect::<Vec<_>>().join(", ");
        let back = if s(&st["game"]).is_empty() && list(&st["games"]).is_empty() { "They go on by themselves when there is room again." } else { "All of it goes back when the game closes." };
        return Some(box_with(true, Glyph::Window, if did.is_empty() { "Made room".into() } else { did }, back.into(), undo()));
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

fn past_card(a: &App, h: usize) -> Node {
    let (from, to) = hour_span(h, a.time());
    let p = a.l.past.as_ref().filter(|p| p.hour == h);
    let (title, sub) = match p {
        None => ("Reading".to_string(), String::new()),
        Some(p) if p.n == 0 && p.full == 0 => ("No record".into(), "Nothing is shown that was not stored.".into()),
        Some(p) => did_then(p),
    };
    let mut b = vec![primary("orb-now", "Now", |a| show_hour(a, None)).name("Back to now")];
    if p.is_some_and(|p| p.n > 0 || p.full > 0) {
        b.push(secondary("orb-acts", "Every action", move |a| {
            let now = a.time();
            a.l.hour = None;
            super::super::acted::open(a, super::super::acted::range_for(from, now), Some((from, to.min(now))), None, None);
        }).name("Every action of this hour, in the Decisions log"));
    }
    box_with(false, Glyph::Clock, title, sub, vec![wrap(SP2, SP2, b).top(SP3)])
}
fn did_then(p: &Past) -> (String, String) {
    let did: Vec<String> = [(!p.calmed.is_empty()).then(|| format!("slowed {}", count(p.calmed.len(), "program"))), (p.paused > 0).then(|| if p.pauses > 1 { format!("paused up to {} at a time", count(p.paused, "job")) } else { format!("paused {}", count(p.paused, "job")) })].into_iter().flatten().collect();
    let title = if !did.is_empty() { cap(&did.join(", ")) } else if p.full > 0 { "Paceline did not help".into() } else { "Paceline did not have to help".into() };
    let who = p.top.first().map_or(String::new(), |t| format!("{} took the most, {} of the CPU on average.", short_name(&t.0), share((t.1 / 100.0) as f32)));
    let wait = p.wait.map_or(String::new(), |(b, x)| if ms(b) == ms(x) { format!(" Answer time stayed at {}.", ms(x)) } else { format!(" Answer time went from {} to {}.", ms(b), ms(x)) });
    let who = if who.is_empty() && p.n > 0 { "Who took the load was not stored.".to_string() } else { who };
    (title, format!("{who}{wait}").trim().to_string())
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
    b.push(secondary("orb-close", "Close", |a| a.l.sel.clear()));
    let mut v = Vec::new();
    v.extend(why.map(|w| text(w, SM, C::T1).top(SP2)));
    v.push(wrap(SP2, SP2, b).top(SP3));
    // (one that is protected has no actions, and the line above says why)
    if !matches!(plan, Err(_)) || rules::has_actions(a, &g.name) {
        v.extend(rules::actions(a, &g.name, "orb").map(|n| n.m(-SP2, SP1, 0.0, 0.0)));
    }
    Some(box_with(false, glyph_of(&g.name, &g.cat), short_name(&g.name), sub, v))
}

// ---------- pressing, pulling, looking back ----------

fn choose(a: &mut App, key: &str) {
    // (what is on record of an hour is no program of now)
    if a.l.hour.is_some() {
        return;
    }
    a.l.sel = if a.l.sel == key { String::new() } else { key.to_string() };
}
/// An hour of the ring, or None = now.
pub fn show_hour(a: &mut App, h: Option<usize>) {
    a.l.sel.clear();
    a.l.hour = h;
    let Some(h) = h else {
        a.l.past = None;
        return;
    };
    if a.l.past.as_ref().is_some_and(|p| p.hour == h) {
        return;
    }
    a.l.past = None;
    let (dir, now) = (a.d.dir.clone(), a.time());
    if a.headless {
        a.l.past = Some(past(&dir, h, now));
        return;
    }
    a.act(&format!("hour-{h}"), move || past(&dir, h, now), |a, p| {
        // (another hour can be on show by now)
        if a.l.hour == Some(p.hour) {
            a.l.past = Some(p);
        }
    });
}
/// The day was pressed: with the mouse the hour under it, with the keyboard the last one the PC was full in.
fn day_pressed(a: &mut App) {
    let r = a.scene.borrow().r;
    let at = a.now.mouse.filter(|_| a.now.focus != orbit::DAY).and_then(|(x, y)| Scene::hour_at(r, x, y));
    let now = local(a.time()).h as usize;
    let h = at.unwrap_or_else(|| (0..24).map(|i| (now + 24 - i) % 24).find(|h| a.d.day[*h].full > 0).unwrap_or(now));
    show_hour(a, if a.l.hour == Some(h) { None } else { Some(h) });
}
/// Keys of the orbit: Escape goes one step back, the arrows go through the hours.
pub fn key(a: &mut App, k: u16) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_LEFT, VK_RIGHT};
    match k {
        VK_ESCAPE if a.scene.borrow().drag.is_some() => {
            a.now.down.clear();
            drag_end(a, false)
        }
        VK_ESCAPE if a.l.hour.is_some() => {
            show_hour(a, None);
            true
        }
        VK_ESCAPE if !a.l.sel.is_empty() => {
            a.l.sel.clear();
            true
        }
        VK_LEFT | VK_RIGHT if a.now.focus == orbit::DAY => {
            let h = a.l.hour.unwrap_or(local(a.time()).h as usize);
            show_hour(a, Some((h + if k == VK_RIGHT { 1 } else { 23 }) % 24));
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
    if a.l.hour.is_some() || id == orbit::HEART || id == orbit::DAY || key.starts_with("more-") || !a.scene.borrow().shows(&key) {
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
    let changed = {
        let mut who: std::collections::BTreeSet<String> = held(a).into_keys().collect();
        who.extend(overview::open_now(a).iter().map(|r| r.who.to_string()));
        who.len()
    };
    let known = day.iter().any(|h| h.seen);
    let hours = on_record(&day);
    let jobs = &st["job_list"];
    let listed = alive(a) && jobs.is_object();
    let (n, still) = list(&jobs["jobs"]).iter().fold((f(&jobs["more"]) as usize + list(&jobs["servers"]).len(), 0), |x, j| (x.0 + f(&j["n"]) as usize, x.1 + f(&j["paused"]) as usize));
    let slow = num(&st["hold_state"]["low_priority"]);
    let low = slow.unwrap_or(0.0) as usize;
    let acts = overview::actions(a).len();
    let goals = a.d.rules.as_ref().map(|d| list(&d["goals"]).iter().map(|g| yes(&g["on"])).collect::<Vec<_>>());
    let ram = &st["ram"];
    let none = if a.d.on && !a.d.tried { "no reading yet" } else { "no reading now" };
    let (title, sub): (String, String) = match i {
        LOAD => ("Last hour".into(), load_now(a).map_or(none.into(), |v| format!("CPU {v:.0}%"))),
        MEMORY => ("Memory".into(), num(&ram["used_mb"]).zip(num(&ram["total_mb"])).map_or(none.into(), |(u, t)| format!("{:.1} of {:.0} GB", u / 1024.0, t / 1024.0))),
        FULL => (if full > 0 { format!("Full {}", times(full)) } else if known { "Never full".into() } else { "When it was full".into() }, if full > 0 { format!("helped {}", times(helped)) } else if known { hours } else { "no record yet".into() }),
        JOBS => (if n > 0 { count(n, "job") } else if listed { "No jobs".into() } else { "Jobs".into() }, if !listed { none.into() } else if still > 0 { format!("{still} paused") } else if n == 0 { "none runs now".into() } else if low > 0 { "run at low priority".into() } else if slow.is_none() { "run now".into() } else { "none slowed".into() }),
        CHANGED => ("Changed now".into(), if a.d.ov.unread && changed == 0 { "reading".into() } else if changed == 0 { "nothing changed".into() } else { count(changed, "program") }),
        NEEDS => ("Needs you".into(), if acts == 0 && a.d.on && !a.d.tried { none.into() } else if acts == 0 { "nothing right now".into() } else { ink(C::Warn, count(acts, "thing")) }),
        PARTS => ("Rules and parts".into(), goals.as_ref().map_or("not read yet".into(), |g| format!("{} on", count(g.iter().filter(|x| **x).count(), "goal")))),
        _ => ("Restart Explorer".into(), if a.busy("explorer") { "restarting" } else { "if it is slow" }.into()),
    };
    let pic: Node = match i {
        LOAD => last_hour(a, h),
        MEMORY => memory(a, h),
        FULL => columns(day, local(a.time()).h as usize % 24, h),
        JOBS => draw(h, move |c, r, _| {
            let q = ((r.w / 11.0) as usize).max(1);
            for k in 0..n {
                let (x, y) = (r.x + 5.0 + (k % q) as f32 * 11.0, r.y + 6.0 + (k / q) as f32 * 11.0);
                if y > r.bottom() - 4.0 {
                    break;
                }
                if k < still { c.circle(x, y, 2.9, C::Acc, 1.4, &[]) } else { c.dot(x, y, 3.4, if k < still + low.min(n) { C::Acc } else { C::Ctrl }) }
            }
            if n == 0 {
                c.fill(R::new(r.x, r.y + r.h / 2.0, r.w, 1.0), C::Line);
            }
        }).from((n, still, low)),
        CHANGED => draw(h, move |c, r, _| (0..7).for_each(|k| {
            let (x, y) = (r.x + 7.0 + k as f32 * (r.w - 14.0) / 6.0, r.y + r.h / 2.0);
            if k < changed { c.dot(x, y, 5.5, C::Acc) } else { c.circle(x, y, 5.0, C::Ctrl, 1.5, &[]) }
        })).from(changed),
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
    /// The programs Paceline slowed keep their whole name, now and in an hour that is over.
    #[test]
    fn a_name_with_spaces_is_one_program() {
        let mut a = app();
        let calmed = json!(["Docker Desktop.exe (3 processes): 31% CPU", "Tool (x86) 2.1.exe: 20% CPU"]);
        a.d.reply["status"]["choke"]["now"] = json!({"ts": 1, "words": "the CPU is full (90%)", "calmed": calmed});
        let m = model(&a, R::new(0.0, 0.0, 600.0, 600.0));
        assert_eq!(words(&a, &m).1, "The CPU is full (90%). Paceline slowed Docker Desktop and Tool (x86) 2.1.");
        // from the stored hour to the ring
        let d = paceline::util::test_dir("around-names");
        std::fs::create_dir_all(d.join("store")).unwrap();
        let now = a.time();
        let (h, day) = (local(now).h as usize, paceline::util::day_string(now as u64));
        let t = hour_span(h, now).0 as u64;
        std::fs::write(d.join("store").join(format!("samples-{day}.jsonl")), json!({"ts": t, "total": 60, "top": [["Docker Desktop.exe", 31], ["python.exe", 20]]}).to_string() + "\n").unwrap();
        std::fs::write(d.join("store").join(format!("chokes-{day}.jsonl")), json!({"ts": t, "end": t + 5, "kinds": ["cpu"], "words": "w", "calmed": calmed}).to_string() + "\n").unwrap();
        (a.l.hour, a.l.past) = (Some(h), Some(past(&d, h, now)));
        let m = model(&a, R::new(0.0, 0.0, 600.0, 600.0));
        let got: Vec<_> = m.progs.iter().map(|p| (p.name.as_str(), p.ring, (p.share * 100.0).round())).collect();
        assert_eq!(got, [("Docker Desktop", SLOWED, 31.0), ("Python", NORMAL, 20.0), ("Tool (x86) 2.1", SLOWED, 0.0)]);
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
    /// An hour is told from its record; none says so; Now goes back; the arrows go through the day.
    #[test]
    fn an_hour_of_the_ring_and_back() {
        let mut a = app();
        let r = a.scene.borrow().r;
        let full = (0..24).max_by_key(|h| a.d.day[*h].full).unwrap();
        let empty = (0..24).find(|h| !a.d.day[*h].seen).unwrap();
        let press = |a: &mut App, h: usize| {
            let (t, far) = ((h as f32 + 0.5) / 24.0 * std::f32::consts::TAU, r.w.min(r.h) / 2.0 - 10.0);
            a.now.mouse = Some((r.x + r.w / 2.0 + far * t.sin(), r.y + r.h / 2.0 - far * t.cos()));
            a.press(orbit::DAY);
        };
        press(&mut a, full);
        let o = read(&a);
        assert!(a.l.hour == Some(full) && o.contains(&format!("Full {} times", a.d.day[full].full)) && o.contains("took the most") && a.rect("orb-now").is_some(), "{o}");
        a.press("orb-now");
        assert!(a.l.hour.is_none() && a.l.past.is_none() && read(&a).contains("Nothing waits."));
        press(&mut a, empty);
        let o = read(&a);
        assert!(o.contains("Nothing is on record") && !o.contains("0%") && !o.contains("took the most"), "{o}");
        a.look("", orbit::DAY);
        assert!(key(&mut a, 0x27) && a.l.hour == Some((empty + 1) % 24));
        assert!(key(&mut a, 0x1B) && a.l.hour.is_none() && !key(&mut a, 0x1B));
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
        for state in ["", "full", "helped", "many", "bare", "pressed", "undo", "hour"] {
            let mut b = app();
            if let Some(o) = a.d.reply["states"][state]["status"].as_object() {
                o.iter().for_each(|(k, v)| b.d.reply["status"][k] = v.clone());
            }
            match state {
                "pressed" => b.press("orb-python.exe"),
                "undo" => rules::move_to(&mut b, "python.exe", SLOWED),
                "hour" => show_hour(&mut b, Some(9)),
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
    /// What a rule cannot end stays where it is and says why: a pause, and the low priority of a background job.
    #[test]
    fn what_no_rule_ends_is_refused() {
        let mut a = app();
        open_rows(&mut a, vec![json!({"ts": 1, "exe": "python.exe", "pid": 5, "feature": "hold", "action": "suspend"}), json!({"ts": 1, "exe": "node.exe", "pid": 6, "feature": "jobs", "action": {"restrain": "full"}})]);
        assert_eq!((on_ring(&a, "python.exe"), on_ring(&a, "node.exe")), (PAUSED, SLOWED));
        for (key, ring, why) in [("python.exe", NORMAL, "is paused now"), ("python.exe", SLOWED, "is paused now"), ("node.exe", NORMAL, "one of your background jobs")] {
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
    /// A reading that is missing is no good news, and a program that was slowed five times is one program.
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
        let p = Past { n: 5, full: 5, helped: 5, calmed: vec!["python.exe".into()], paused: 2, pauses: 3, ..Default::default() };
        assert_eq!(did_then(&p).0, "Slowed 1 program, paused up to 2 jobs at a time");
        assert_eq!(did_then(&Past { n: 5, full: 2, ..Default::default() }).0, "Paceline did not help");
        assert_eq!(did_then(&Past { n: 5, ..Default::default() }).0, "Paceline did not have to help");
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
