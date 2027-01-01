//! "How busy your PC is": the load over four ranges with game time and Paceline's own acts on it, what uses the CPU now (a
//! row opens what Paceline did to that program), each core, and what uses the memory.
use super::super::charts::*;
use super::super::data::RANGES;
use super::super::history::{total, JRow};
use super::super::procs::Group;
use super::*;
use std::sync::Arc;

const SUBS: [(&str, &str); 4] = [
    ("the last 6 minutes, live", "Last 6 minutes, live from Paceline: one point per sample."),
    ("the last hour", "Last hour: one point per 20 s; the shade is the low to high range in each step."),
    ("the last 24 hours", "Last 24 h: one point per 5 min; the shade is the low to high range in each step."),
    ("the last 7 days", "Last 7 days: one point per 30 min; the shade is the low to high range in each step."),
];
/// Side by side the program names would have too little room under this width.
const STACK_UNDER: f32 = 860.0;

fn mins(m: f64) -> String {
    if m < 0.5 { "0 min".into() } else if m < 60.0 { format!("{m:.0} min") } else { format!("{:.0} h {:02.0} min", (m / 60.0).floor(), m % 60.0) }
}
fn friendly(n: &str) -> &str {
    match n.to_lowercase().as_str() {
        "msmpeng.exe" => "Windows Defender (MsMpEng.exe)",
        "dwm.exe" => "the Windows desktop (dwm.exe)",
        "system" => "Windows itself (System)",
        "svchost.exe" => "Windows services (svchost.exe)",
        "explorer.exe" => "File Explorer",
        "remoting_desktop.exe" => "Chrome Remote Desktop",
        "msedge.exe" => "Edge",
        "chrome.exe" => "Chrome",
        "taskmgr.exe" => "Task Manager",
        "searchindexer.exe" => "Windows Search",
        "tiworker.exe" => "Windows Update",
        "mssense.exe" => "Defender for Endpoint",
        "memory compression" => "Windows memory compression",
        _ => n,
    }
}
fn nice(g: &Group) -> String {
    format!("{}{}", friendly(&g.name), if g.count > 1 { format!(" ({} copies)", g.count) } else { String::new() })
}
pub fn prio_words(p: &str) -> String {
    p.strip_prefix("Mixed: ").map_or(format!("{p} priority"), |m| format!("Mixed priority ({m})"))
}
fn prio_hint(p: &str) -> &'static str {
    match p {
        "Low" => "runs only when nothing else wants the CPU",
        "Below normal" => "gives way to normal apps",
        "Normal" => "the usual priority",
        "Above normal" | "High" => "goes before normal apps",
        "Realtime" => "goes before almost everything",
        _ => "its copies run at different priorities",
    }
}
/// A program's kind now: a game that runs is one whatever its name says, but never your own jobs.
pub fn kind_of(g: &Group, games: &[String]) -> String {
    if g.cat != "jobs" && games.iter().any(|x| x.eq_ignore_ascii_case(&g.name)) { "games".into() } else { g.cat.clone() }
}

/// The kind of a program of that name, when it runs.
pub fn kind_of_name<'a>(a: &'a App, exe: &str) -> &'a str {
    a.d.procs.groups.iter().find(|g| g.name.eq_ignore_ascii_case(exe)).map_or("apps", |g| g.cat.as_str())
}

pub fn page(a: &App) -> Node {
    let (d, now, st) = (&a.d, a.time(), status(a));
    let i = a.l.range;
    let (_, secs, step) = RANGES[i];
    let from = now - secs;
    let l = &d.load;
    let steps = if l.range == i { l.steps.clone() } else { vec![] };
    let mut games: Vec<(f64, f64)> = d.ov.sessions.iter().map(|x| (x.a, x.b)).collect();
    if i == 0 {
        games.extend(live_games(&d.reply["history"]));
    }
    let of = |k: &'static str| d.ov.since(from).iter().filter(move |r| &*r.kind == k && r.ts <= now);
    let at = |k| of(k).map(|r| r.ts).collect::<Vec<_>>();
    let c = Range {
        from,
        to: now,
        step: step.max(2) as f64,
        live: i == 0,
        games: games.clone(),
        changes: at("live"),
        undos: at("undo"),
        did: d.ov.clone(),
        now: [super::around::load_now(a), num(&st["ram"]["pct"]), num(&st["gpu"])],
        temps: [num(&st["temp_cpu"]), num(&st["temp_gpu"])],
        full: super::around::cpu_full(a),
        cards: list(&st["gpus"]).iter().take(2).map(|g| (g["label"].as_str().unwrap_or("GPU").to_string(), num(&g["pct"]))).collect(),
        older: i != 0 && l.older,
        empty: if i != 0 { "No samples stored for this range yet. Paceline stores one about every 2 seconds while it runs." } else if d.up { "Collecting: the chart fills in as Paceline takes samples, one every 1 to 2 seconds." } else { "No live samples: Paceline's engine is not running. Pick 1h, 24h or 7d to see what it stored." }.into(),
        steps,
    };
    // the range in words
    let n: f64 = c.steps.iter().map(|s| s.n as f64).sum();
    let inside: Vec<_> = games.iter().filter(|g| g.1 > from && g.0 < now).collect();
    let gm = inside.iter().map(|g| g.1.min(now) - g.0.max(from)).sum::<f64>() / 60.0;
    let tail = format!("{} {}", if inside.is_empty() { if s(&st["game"]).is_empty() { "No game sessions." } else { "A game runs now." }.into() } else { format!("{} ({}).", count(inside.len(), "game session"), mins(gm)) }, if d.ov.unread { "Paceline: reading what it did.".into() } else { format!("Paceline: {}, {}.", count(total(of("live")), "change"), count(total(of("undo")), "undo")) });
    let (bold, rest) = if n == 0.0 {
        (String::new(), format!("No load samples in {}. {tail}", SUBS[i].0))
    } else {
        let avg = c.steps.iter().map(|s| s.avg * s.n as f64).sum::<f64>() / n;
        let sat = c.steps.iter().map(|s| s.sat * s.n as f64).sum::<f64>() / n * 100.0;
        (format!("Average {} ({}),", load_pct(avg), load_word(avg)), format!("maxed out (85% or more) {} of the time. {tail}{}", ink(if sat >= 10.0 { C::Bad } else if sat.round() >= 1.0 { C::Warn } else { C::T1 }, format!("{sat:.0}%")), c.gap_words()))
    };
    let now_words = c.ends().iter().map(End::all).collect::<Vec<_>>().join(", ");
    let name = format!("Whole PC CPU load, RAM in use and GPU load over {}. {bold} {rest} Now: {now_words}.", SUBS[i].0);
    let pills = RANGES.iter().enumerate().map(|(k, r)| ctl(Look::Pill, &format!("range-{k}"), r.0, move |a| {
        a.l.range = k;
        data::set_range(k);
    }).on(k == i).name(format!("Show {}", SUBS[k].0))).collect();
    let busy = LOAD.get().1;
    let (l, h) = (format!("Light or medium (under {busy}%)"), format!("Busy ({})", LOAD.from())); // plain: the limits themselves
    let mut marks = vec![(C::Calm, l.as_str(), "box"), (C::Warn, h.as_str(), "box"), (C::Pc, "Low to high range", "box"), (C::CatSystem, "RAM in use", "dash"), (C::Gpu, "GPU", "dots"), (C::CatGames, "Game running", "box"), (C::Acc, "Paceline change", "up"), (C::T3, "Paceline undo", "down")];
    let names: Vec<String> = list(&st["gpus"]).iter().take(2).map(|g| g["name"].as_str().unwrap_or("GPU").to_string()).collect();
    if let [a, b] = &names[..] {
        marks.splice(4..5, [(CARDS[0].0, a.as_str(), "dots"), (CARDS[1].0, b.as_str(), "far dots")]);
    }
    let mut marks: Vec<Node> = marks.into_iter().map(|(r, w, s)| overview::swatch(r, w, s).hug_text()).collect();
    marks.push(link("acted-from-load", "See everything Paceline did", move |a| super::super::acted::open(a, [0, 0, 2, 3][i], None, None, None)).m(-SP2, -6.0, 0.0, -6.0));
    let mut v = vec![
        wrap(SP1, SP1, pills).bot(SP2),
        // two lines in a narrow window, whatever the range: the chart stays where it is
        text(SUBS[i].1, SM, C::T2).min(if a.w < 600.0 { 2.0 * measure(&a.g, "X", SM, false).1 } else { 0.0 }).bot(SP2),
        c.node(name),
        wrap(SP4, SP1, marks).m(0.0, SP2, 0.0, SP3),
        // under the chart, as its length changes all the time; with room for two lines, so what is below seldom moves
        text(reading(a), MD, C::T1).strong().live().min(2.0 * measure(&a.g, "X", MD, true).1).bot(SP2),
        if bold.is_empty() { text(rest, SM, C::T1) } else { said(&bold, &rest, SM, C::T1) }.bot(SP3),
    ];
    if i == 3 {
        v.push(days(a).bot(SP3));
    }
    v.push(hair().m(0.0, SP2, 0.0, SP4));
    v.push(node(K::Fit { ratio: 0.64, min_rows: 3, stacked_rows: 8, under: STACK_UNDER }, vec![programs(a), side(a)]));
    card("How busy your PC is", v)
}
/// Runs of the live samples marked with a game (gaps over 15 s break a run).
fn live_games(h: &Value) -> Vec<(f64, f64)> {
    let mut v: Vec<(f64, f64)> = Vec::new();
    let mut open = false;
    for x in list(h) {
        let t = ts(x);
        if yes(&x["game"]) {
            match v.last_mut().filter(|l| open && t - l.1 <= 15.0) {
                Some(l) => l.1 = t,
                None => v.push((t, t)),
            }
        }
        open = yes(&x["game"]);
    }
    v.retain(|x| x.1 > x.0);
    v
}
/// The CPU's load of this moment, the Overview's number in the Overview's colour: as it is, in cores, and in percent.
fn now_load(a: &App) -> (f64, String, String) {
    let (p, role) = (super::around::load_now(a).unwrap_or(a.d.procs.total_pct), super::around::cpu_ink(a));
    (p, ink(role, cores(p * a.d.procs.cores as f64 / 100.0)), ink(role, format!("{p:.0}%")))
}
/// What to make of it, in one line.
fn reading(a: &App) -> String {
    let p = &a.d.procs;
    if p.cores == 0 {
        return "Looking at what runs on your PC...".into();
    }
    let total = p.total_pct * p.cores as f64 / 100.0;
    let ((now, used, pct), press) = (now_load(a), super::around::Pressing::now(a));
    let state = if press.cpu { "PC full" } else { match load_word(now) { "busy" => "PC busy", "medium" => "PC at a medium load", _ if now.round_ties_even() >= 10.0 => "PC lightly used", _ => "PC mostly idle" } };
    let mine = |c: f64| ink(part_ink(c, p.cores as f64), cores(c));
    let mut t = format!("{state} ({pct}, {used} of {} cores). {}", p.cores, if press.waits { "Programs wait for the CPU. " } else { "" });
    let Some(top) = p.groups.first().filter(|_| total >= 0.05) else {
        // (the list is a few seconds older than the load)
        return t + if now.round_ties_even() >= 10.0 { "What uses the most is not read yet." } else { "Nothing stands out." };
    };
    if p.other_cores >= top.cores && p.other_cores >= 0.5 {
        t += &format!("{} short-lived processes that start and end within seconds, such as builds and compilers ({} cores); of the rest, {} uses the most ({} cores).", if p.other_cores >= total / 2.0 { "Most of it is" } else { "The largest share is" }, mine(p.other_cores), nice(top), mine(top.cores));
    } else {
        t += &format!("{} uses the most ({} of {} cores)", nice(top), mine(top.cores), p.cores);
        t += &p.groups.get(1).filter(|g| g.cores >= 0.1).map_or(".".into(), |g| format!(", then {} ({}).", nice(g), mine(g.cores)));
    }
    if let Some(r) = overview::open_now(a).iter().rev().find(|r| r.exe.eq_ignore_ascii_case(&top.name)) {
        t += &format!(" Paceline has {} at {} now.", top.name, what(&r.action).to_lowercase());
    }
    t
}

// ---------- what uses the CPU ----------

/// One line of the list: mark, name, share, cores, memory, priority. Narrow: mark, name and cores.
fn line(a: &App, role: C, name: Node, share: Option<Node>, cores: String, mem: String, prio: String, head: bool) -> Node {
    let cell = |t: String, w: f32, right: bool, strong: bool| {
        let n = text(t, if head { XS } else { SM }, if head { C::T3 } else if strong { C::T1 } else { C::T2 }).one().tab().w(w).m(SP2, 0.0, 0.0, 0.0).mid();
        let n = if strong && !head { n.strong() } else { n };
        if right { n.al(Al::Right) } else { n }
    };
    let mark = if head { col(vec![]).w(18.0) } else { col(vec![dot(role, 10.0)]).w(18.0).mid() };
    let mut v = vec![mark, name.star().mid()];
    if !a.narrow() {
        v.push(share.unwrap_or_else(|| col(vec![])).w(70.0).m(SP2, 0.0, 0.0, 0.0).mid());
    }
    // as wide as its longest text
    v.push(cell(cores, measure(&a.g, "under 0.1 of 256", SM, true).0.ceil() + 2.0, true, true));
    if !a.narrow() {
        v.push(cell(mem, 56.0, true, false));
        v.push(cell(prio, 80.0, false, false));
    }
    row(0.0, v).min(if head { 20.0 } else { 28.0 })
}
fn programs(a: &App) -> Node {
    let p = &a.d.procs;
    let mut v = vec![text("What uses the CPU now", MD, C::T1).strong().head(2)];
    if p.cores == 0 {
        v.push(text("Paceline looks at every process every few seconds while this page is open.", SM, C::T2).top(SP1));
        return col(v);
    }
    let (n, games) = (p.cores, game_names(a));
    let total = p.total_pct * n as f64 / 100.0;
    v.push(text(format!("Now {} of {n} cores are in use ({}). The list is of the last {:.0} s: programs are grouped by name with how many copies run. Click one to see what Paceline did to it.", now_load(a).1, now_load(a).2, p.secs.max(1.0)), SM, C::T2).m(0.0, SP1, 0.0, SP3));
    let kinds: Vec<(C, &str, f64)> = CATS.iter().map(|c| (c.1, c.2, if c.0 == "other" { p.other_cores } else { p.groups.iter().filter(|g| kind_of(g, &games) == c.0).map(|g| g.cores).sum() })).collect();
    v.push(share_bar(kinds.iter().map(|k| (k.0, k.2)).collect(), n as f64, 14.0).name("CPU in use by kind of process, out of all cores").bot(SP2));
    let mut keys: Vec<Node> = kinds.iter().filter(|k| k.2 >= 0.05).map(|k| overview::swatch(k.0, &format!("{}: {} cores", k.1, cores(k.2)), "box").hug_text()).collect();
    keys.push(overview::swatch(C::Line, &format!("Free in that time: {} cores", cores((n as f64 - total).max(0.0))), "box").hug_text());
    v.push(wrap(SP4, SP1, keys).bot(SP3));
    let mut show: Vec<&Group> = p.groups.iter().filter(|g| g.cores >= 0.01).take(12).collect();
    let lim = show.last().map(|g| cores(g.cores)).unwrap_or_default();
    // one that is open is listed however little it uses: its history was asked for (the orbit's "History")
    let (low, rest): (Vec<&Group>, Vec<&Group>) = p.groups[show.len()..].iter().partition(|g| a.l.open.contains(&format!("proc:{}", g.name.to_lowercase())));
    show.extend(low);
    let rest_cores: f64 = rest.iter().map(|g| g.cores).sum();
    let max = show.iter().map(|g| g.cores).chain([p.other_cores, rest_cores]).fold(0.01, f64::max);
    let small = |t: &str| text(t, XS, C::T3).one();
    v.push(line(a, C::Pc, small("Program"), Some(small("Share")), "Cores".into(), "Memory".into(), "Priority".into(), true).under(true).pad(0.0, 0.0, 0.0, SP1));
    let open = overview::open_now(a);
    for g in show.iter() {
        let kind = kind_of(g, &games);
        let (role, word) = cat(&kind);
        let changed = open.iter().any(|r| r.exe.eq_ignore_ascii_case(&g.name));
        let mut r = vec![Run { text: g.name.clone(), strong: true, role: None }];
        if g.count > 1 {
            r.push(Run { text: format!(" x{}", g.count), strong: false, role: None });
        }
        r.push(Run { text: format!("  {word}"), strong: false, role: Some(C::T3) });
        if changed {
            r.push(Run { text: "  changed now".into(), strong: true, role: Some(C::Acc) });
        }
        let mem = format!("{:.0} MB", g.ram_mb);
        let mem = ink(part_ink(g.ram_mb, num(&status(a)["ram"]["total_mb"]).unwrap_or(0.0)), mem);
        let where_ = g.path.clone().unwrap_or_else(|| if g.path_why.is_empty() { "Path unknown".into() } else { g.path_why.clone() });
        let is_open = a.l.open.contains(&format!("proc:{}", g.name.to_lowercase()));
        let mut inner = vec![line(a, role, runs(r, SM, C::T1).one(), Some(share_bar(vec![(role, g.cores)], max, 6.0)), format!("{} of {n}", ink(part_ink(g.cores, n as f64), cores(g.cores))), mem.clone(), if g.priority.starts_with("Mixed") { "Mixed".into() } else { g.priority.clone() }, false)];
        if a.narrow() {
            inner.push(text(format!("{}  |  {mem}", prio_words(&g.priority)), XS, C::T2).m(18.0, -SP1, 0.0, SP1));
        }
        let k = format!("proc:{}", g.name.to_lowercase());
        let b = node(K::Ctl { look: Look::Plain, text: String::new(), on: is_open }, inner).id(format!("row-{k}")).name(format!("{}, {word}, {} running, {} of {n} cores, {} priority, {mem}. {} what Paceline did to it", g.name, g.count, cores(g.cores), g.priority, if is_open { "Hide" } else { "Show" })).tip(format!("{where_}\n{}: {}.", prio_words(&g.priority), prio_hint(&g.priority))).click(move |a| {
            if !a.l.open.remove(&k) {
                a.l.open.insert(k.clone());
            }
        });
        if is_open {
            v.push(col(vec![b, timeline(a, g, &open, &where_)]).bg(C::S2).rad(4.0).m(-SP2, 0.0, -SP2, 0.0).pad(SP2, 0.0, SP2, 0.0));
        } else {
            v.push(b);
        }
    }
    let plain = |role, title: &str, sub: String, c: f64| {
        let name = runs(vec![Run { text: title.into(), strong: true, role: None }], SM, C::T1).one();
        col(vec![line(a, role, name, Some(share_bar(vec![(role, c)], max, 6.0)), format!("{} of {n}", ink(part_ink(c, n as f64), cores(c))), String::new(), String::new(), false), text(sub, XS, C::T3).m(18.0, -SP1, 0.0, SP1)])
    };
    if !rest.is_empty() {
        let each = if lim.is_empty() { String::new() } else { format!(", each {}{lim} cores", if lim.starts_with("under ") { "" } else { "under " }) };
        v.push(plain(C::Pc, &count(rest.len(), "more program"), format!("{} processes{each}", rest.iter().map(|g| g.count).sum::<usize>()), rest_cores));
    }
    v.push(plain(C::Ctrl, "Short-lived and ended", "processes that started and ended between two looks, such as compilers and quick tools, plus time Windows spends on hardware".into(), p.other_cores));
    col(v).tag("box cpu-list")
}
pub fn game_names(a: &App) -> Vec<String> {
    let mut v: Vec<String> = a.d.ov.sessions.iter().flat_map(|x| x.ours.clone()).collect();
    v.extend(status(a)["game"].as_str().map(String::from));
    v
}

// ---------- what Paceline did to a program ----------

const CHANGES: [&str; 7] = ["live", "ended", "freed", "undo", "failed", "denied", "unrestorable"];
const TIMELINE_MAX: usize = 40;
/// Newest first, by day, one line per action; the same sentence again on the same day is one line with its count.
pub fn timeline(a: &App, g: &Group, open: &[Arc<JRow>], where_: &str) -> Node {
    let now = a.time();
    let rows: Vec<&Arc<JRow>> = a.d.ov.rows.iter().rev().filter(|r| r.exe.eq_ignore_ascii_case(&g.name)).collect();
    let mine: Vec<String> = open.iter().filter(|r| r.exe.eq_ignore_ascii_case(&g.name)).map(|r| what(&r.action).to_lowercase()).collect();
    let mut v = vec![text(where_, XS, C::T3), said(&format!("{}:", prio_words(&g.priority)), &format!("{}.{}", prio_hint(&g.priority), if mine.is_empty() { String::new() } else { format!(" Paceline's change in place now: {}.", mine.join(", ")) }), SM, C::T1).top(SP1)];
    v.extend(rules::actions(a, &g.name, "row").map(|n| n.m(-SP2, SP1, 0.0, 0.0)));
    if rows.is_empty() {
        v.push(text(if a.d.ov.unread { "Reading what was done.".into() } else if mine.is_empty() { format!("Nothing done to {} is on record in the last 8 days.", g.name) } else { "The change was made more than 8 days ago.".into() }, SM, C::T2).top(SP2));
        return col(v).m(18.0, SP1, 0.0, SP3);
    }
    let only = a.l.changes_only;
    let changes = total(rows.iter().copied().filter(|r| CHANGES.contains(&&*r.kind)));
    v.push(row(SP3, vec![text(format!("{}, {} (done, undone, blocked or failed)", count(total(rows.iter().copied()), "action"), count(changes, "change")), SM, C::T2).strong().star().mid(), ctl(Look::Pill, &format!("only-{}", g.name), "Changes only", |a| a.l.changes_only = !a.l.changes_only).on(only).name("Show changes only, hide what was only logged")]).m(0.0, SP3, 0.0, SP1));
    let mut lines: Vec<(&Arc<JRow>, String, usize, i64)> = Vec::new();
    for r in rows.iter().filter(|r| !only || CHANGES.contains(&&*r.kind)) {
        let (t, day) = (sentence(&r.kind, &r.feature, &r.action, &r.reason), local(r.ts).day);
        match lines.last_mut().filter(|l| l.1 == t && l.3 == day && l.0.kind == r.kind) {
            Some(l) => l.2 += r.n as usize,
            None => lines.push((r, t, r.n as usize, day)),
        }
    }
    if lines.is_empty() {
        v.push(text("No changes: everything here was only logged (watch mode, nothing done).", SM, C::T2));
    }
    let today = local(now).day;
    for d in lines[..lines.len().min(TIMELINE_MAX)].chunk_by(|x, y| x.3 == y.3) {
        let day = d[0].3;
        let word = if day == today { "Today".into() } else if day == today - 1 { "Yesterday".into() } else { format!("{}, {}", weekday(d[0].0.ts), month_day(d[0].0.ts)) };
        // today and yesterday open; older days folded under one line with their count
        let (k, n) = (format!("day:{}:{day}", g.name), d.iter().map(|x| x.2).sum::<usize>());
        let shown = day >= today - 1 || a.l.open.contains(&k);
        if day < today - 1 {
            v.push(link(&k.clone(), &format!("{word}: {} ({})", count(n, "action"), if shown { "hide" } else { "show" }), move |a| {
                if !a.l.open.remove(&k) {
                    a.l.open.insert(k.clone());
                }
            }).m(-SP2, SP1, 0.0, 0.0));
        } else {
            v.push(text(word, XS, C::T3).strong().m(0.0, SP2, 0.0, SP1));
        }
        for (r, t, n, _) in d.iter().filter(|_| shown) {
            let (role, w) = out(&r.kind);
            let role = if role == C::Watch { C::T2 } else { role };
            let mut b = Vec::new();
            if a.narrow() {
                b.push(Run { text: format!("{w}: "), strong: true, role: Some(role) });
            }
            b.push(Run { text: t.clone(), strong: false, role: None });
            if *n > 1 {
                b.push(Run { text: format!("  x{n}"), strong: true, role: Some(C::T2) });
            }
            let mut l = vec![text(hm(r.ts), SM, C::T2).one().tab().w(44.0)];
            if !a.narrow() {
                l.push(text(w, SM, role).strong().one().w(104.0));
            }
            l.push(runs(b, SM, C::T1).star());
            v.push(row(0.0, l).m(0.0, 1.0, 0.0, 1.0));
        }
    }
    let older: usize = lines.iter().skip(TIMELINE_MAX).map(|x| x.2).sum();
    if older > 0 {
        v.push(text(format!("{} not shown. The Decisions log has them all.", count(older, "older action")), XS, C::T3).top(SP2));
    }
    col(v).m(18.0, SP1, 0.0, SP3)
}

// ---------- the cores and the memory ----------

/// The engine's RAM reading.
fn ram_words(ram: &Value, up: bool) -> String {
    let g = |v: f64| if v >= 10240.0 { format!("{:.0} GB", v / 1024.0) } else { format!("{:.1} GB", v / 1024.0) };
    let (Some(u), Some(t)) = (num(&ram["used_mb"]), num(&ram["total_mb"]).filter(|t| *t > 0.0)) else { return if up { "RAM: no reading yet.".into() } else { String::new() } };
    let role = ram_ink(u / t * 100.0);
    let mut w = format!("RAM: {} of {} in use ({})", ink(role, g(u)), g(t), ink(role, format!("{:.0}%", u / t * 100.0)));
    for (k, n) in [("standby_mb", "standby"), ("free_mb", "free")] {
        if let Some(v) = num(&ram[k]) {
            w += &format!(", {n} {}", g(v));
        }
    }
    w + "."
}
fn side(a: &App) -> Node {
    let p = &a.d.procs;
    let mut v = vec![text("Cores", MD, C::T1).strong().head(2)];
    if p.cores > 0 {
        let now: Vec<f64> = super::around::cores_now(a).into_iter().map(f64::from).collect();
        let (b, m) = (now.iter().filter(|c| load_word(**c) == "busy").count(), now.iter().filter(|c| maxed(**c)).count());
        let w = format!("{} of {} cores busy ({}), {} maxed out (85% or more).", ink(if b > 0 { C::Warn } else { C::T1 }, b), now.len(), LOAD.from(), ink(if m > 0 { C::Bad } else { C::T1 }, m));
        v.push(text(w.clone(), SM, C::T1).m(0.0, SP1, 0.0, SP3));
        v.push(core_bars(now, format!("Load of each core. {w}")));
        v.push(wrap(SP4, SP1, [(C::Calm, "Light or medium"), (C::Warn, "Busy")].into_iter().map(|(r, w)| overview::swatch(r, w, "box").hug_text()).collect()).top(SP2));
    }
    v.push(text("What uses the memory now", MD, C::T1).strong().head(2).top(SP5));
    v.extend(memory(a));
    col(v).tag("box cores-column")
}
/// How much is in use, by what kind of program, what the Memory plugin did, and the programs with the most.
pub fn memory(a: &App) -> Vec<Node> {
    let p = &a.d.procs;
    let mut v = Vec::new();
    let (ram, games) = (&status(a)["ram"], game_names(a));
    let w = ram_words(ram, a.d.up);
    if !w.is_empty() {
        v.push(text(w, SM, C::T1).live().m(0.0, SP1, 0.0, SP3));
    }
    if let (Some(used), Some(total)) = (num(&ram["used_mb"]), num(&ram["total_mb"]).filter(|t| *t > 0.0)) {
        // each kind = its programs' own memory; the rest of what Windows counts in use is its own part, so the kinds never
        // claim to add up to more than they do
        let mut parts: Vec<(C, f64)> = Vec::new();
        let mut keys = Vec::new();
        for c in CATS.iter().filter(|c| c.0 != "other") {
            let m: f64 = p.groups.iter().filter(|g| kind_of(g, &games) == c.0).map(|g| g.ram_mb).sum();
            parts.push((c.1, m));
            if m >= 1.0 {
                keys.push(overview::swatch(c.1, &format!("{}: {}", c.2, gb(m)), "box").hug_text());
            }
        }
        let rest = (used - parts.iter().map(|x| x.1).sum::<f64>()).max(0.0);
        parts.push((C::T3, rest));
        keys.push(overview::swatch(C::T3, &format!("{}: {}", if p.cores > 0 { "Other in use" } else { "In use" }, gb(rest)), "box").hug_text().tip("In use, but no program's own memory: Windows' kernel and drivers, memory programs share, cached file pages."));
        keys.push(overview::swatch(C::Line, &format!("Free and standby: {}", gb((total - used).max(0.0))), "box").hug_text());
        v.push(share_bar(parts, total, 14.0).name("Memory in use by kind of process, out of all memory").bot(SP2));
        v.push(wrap(SP4, SP1, keys).bot(SP2));
    }
    v.push(text(plugins::memory_line(a), SM, C::T2).bot(SP3));
    let mut top: Vec<&Group> = p.groups.iter().filter(|g| g.ram_mb >= 1.0).collect();
    top.sort_by(|x, y| y.ram_mb.total_cmp(&x.ram_mb));
    let max = top.first().map_or(1.0, |g| g.ram_mb);
    let l = top.iter().take(30).map(|g| {
        let role = cat(&kind_of(g, &games)).0;
        let mut r = vec![Run { text: g.name.clone(), strong: true, role: None }];
        if g.count > 1 {
            r.push(Run { text: format!(" x{}", g.count), strong: false, role: None });
        }
        row(0.0, vec![col(vec![dot(role, 10.0)]).w(18.0).mid(), runs(r, SM, C::T1).star().mid(), share_bar(vec![(role, g.ram_mb)], max, 6.0).w(48.0).m(SP2, 0.0, 0.0, 0.0).mid(), text(ink(part_ink(g.ram_mb, num(&ram["total_mb"]).unwrap_or(0.0)), gb(g.ram_mb)), SM, C::T2).one().tab().al(Al::Right).w(64.0).m(SP2, 0.0, 0.0, 0.0).mid()]).min(24.0)
    }).collect();
    v.push(col(l).tag("fit"));
    v
}

// ---------- 7 days ----------

/// One row per day; a day without samples says so.
fn days(a: &App) -> Node {
    let (narrow, now) = (a.narrow(), a.time());
    let today = local(now).day;
    let widths: &[f32] = if narrow { &[90.0, 0.0, 90.0] } else { &[110.0, 0.0, 120.0, 100.0, 120.0, 130.0] };
    let heads: &[&str] = if narrow { &["Day", "Average load", "Maxed out"] } else { &["Day", "Average load", "Busiest hour", "Maxed out", "Game sessions", "Paceline changes"] };
    let put = |cells: Vec<Node>| row(0.0, cells.into_iter().zip(widths).map(|(c, w)| if *w == 0.0 { c.star() } else { c.w(*w) }.mid()).collect()).min(30.0);
    let mut v = vec![put(heads.iter().map(|h| text(*h, XS, C::T3).strong().one()).collect())];
    let all = &a.d.load.days;
    for d in all.iter().rev() {
        let (t0, t1) = day_edges(d.day, now);
        let name = if d.day == today { "Today".into() } else if d.day == today - 1 { "Yesterday".into() } else { format!("{} {}", weekday(t0 + 43200.0), month_day(t0 + 43200.0)) };
        let mut c = vec![text(name, SM, C::T1).strong().one()];
        if d.n == 0 {
            // a day with no samples after a day with some: Paceline was not running, not "no data yet"
            c.push(text(if all.iter().any(|x| x.day < d.day && x.n > 0) { "Paceline was not running" } else { "no data yet" }, SM, C::T3));
            c.extend((2..heads.len()).map(|_| text("-", SM, C::T3)));
        } else {
            c.push(row(SP2, vec![share_bar(vec![(load_role(d.avg), d.avg)], 100.0, 10.0).name(format!("Average load {:.0} percent, {}", d.avg, load_word(d.avg))).star().mid(), text(load_pct(d.avg), SM, C::T1).strong().one().tab().al(Al::Right).w(36.0).mid()]).pad(0.0, 0.0, SP3, 0.0));
            if !narrow {
                c.push(text(if d.hour_avg < 0.0 { "-".into() } else { format!("{:02}:00 ({})", d.hour, load_pct(d.hour_avg)) }, SM, C::T1).one());
            }
            c.push(text(mins(d.maxed_min), SM, if d.maxed_min >= 60.0 { C::Bad } else if d.maxed_min >= 1.0 { C::Warn } else { C::T1 }).one());
            if !narrow {
                let g: Vec<_> = a.d.ov.sessions.iter().filter(|x| x.a >= t0 && x.a < t1).collect();
                c.push(text(if g.is_empty() { "none".into() } else { format!("{} ({})", g.len(), mins(g.iter().map(|x| x.b - x.a).sum::<f64>() / 60.0)) }, SM, C::T1).one());
                c.push(text(total(a.d.ov.rows.iter().filter(|r| &*r.kind == "live" && r.ts >= t0 && r.ts < t1)).to_string(), SM, C::T1).one());
            }
        }
        v.push(hair());
        v.push(put(c));
    }
    col(v)
}
/// A local day's first and last moment.
fn day_edges(day: i64, now: f64) -> (f64, f64) {
    let off = paceline::util::local_offset_secs(now as u64) as f64;
    (day as f64 * 86400.0 - off, (day + 1) as f64 * 86400.0 - off)
}
