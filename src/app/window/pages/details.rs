//! Details: the health checks, what Paceline itself costs, its decisions as pictures (each opens what it stands for in the
//! Decisions log, acted.rs), each part, right now, and what it could not undo.
use super::super::acted::{moment, open, part_of, range_for, Deed};
use super::super::charts::*;
use super::*;
use crate::base::{f, s};

/// The kinds of a list of decisions, in the order they are stacked, with their counts.
fn kinds(rows: &[&Value]) -> Vec<(String, usize)> {
    let mut v: Vec<(String, usize)> = Vec::new();
    for r in rows {
        let k = s(&r["kind"]);
        match v.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1 += 1,
            None => v.push((k.into(), 1)),
        }
    }
    v.sort_by_key(|x| OUTCOMES.iter().position(|o| *o == x.0).unwrap_or(99));
    v
}
fn mix_words(rows: &[&Value]) -> String {
    kinds(rows).iter().map(|(k, n)| format!("{n} {}", out(k).1.to_lowercase())).collect::<Vec<_>>().join(", ")
}
fn mix(rows: &[&Value]) -> Vec<(C, usize)> {
    kinds(rows).into_iter().map(|(k, n)| (fill(&k), n)).collect()
}
fn grouped<'v>(rows: &[&'v Value], key: impl Fn(&Value) -> String) -> Vec<(String, Vec<&'v Value>)> {
    let mut v: Vec<(String, Vec<&Value>)> = Vec::new();
    for r in rows {
        let k = key(r);
        match v.iter_mut().find(|x| x.0 == k) {
            Some(x) => x.1.push(r),
            None => v.push((k, vec![r])),
        }
    }
    v
}

pub fn page(a: &App) -> Node {
    let st = status(a);
    let modes = &st["modes"];
    // no engine data: every panel says the same one thing
    let none = if modes.is_object() { None } else if a.d.up { Some("Waiting for the first sample.") } else if a.d.on { Some("No data while Paceline is not running.") } else { Some("No data while Paceline is off.") };
    let mut v = vec![lead(a, st, none)];
    v.push(match none {
        Some(m) => card("What Paceline itself costs", vec![text(m, SM, C::T2)]),
        None => cost(a, st),
    });
    let rec: Vec<&Value> = if none.is_none() { list(&a.d.reply["recent"]).iter().collect() } else { vec![] };
    v.extend(decisions(a, &rec, none));
    v.push(two(0.5, parts(st, modes, none), right_now(a, st, none)));
    v.push(stuck(a, st, none));
    colg(SP4, v)
}

fn lead(a: &App, st: &Value, none: Option<&str>) -> Node {
    if none.is_some() {
        let (t, b) = if !a.d.on {
            ("Paceline is off", "Nothing on your PC is watched or changed. Every change Paceline made was undone when it was turned off.")
        } else if a.d.up {
            ("Paceline is starting", "The first sample arrives within a few seconds.")
        } else if a.d.tried {
            ("Paceline is not running", "This window shows live data while the Paceline engine runs. Start it with the button above; this window fills in by itself.")
        } else {
            ("Waiting for Paceline", "Asking the Paceline engine for its data.")
        };
        return card("", vec![text(t, LG, C::T1).strong().head(1), text(b, MD, C::T2).top(SP1)]);
    }
    let c = list(&st["promotion"]["conditions"]);
    let live = st["modes"].as_object().is_some_and(|m| m.values().any(|v| v == "live"));
    let sub = if live { format!("Rules, the power plan, the game hold and background calming act from the first run. Learning tries one mild change at a time and undoes it when games run worse. The {} health checks below are a report on this PC's data: nothing waits on them.", c.len()) } else { "Every part is switched off in the settings file, so nothing is changed. The health checks below still show how the data looks.".into() };
    let rows = c.iter().map(|c| {
        let met = yes(&c["met"]);
        let t = text(s(&c["label"]), MD, C::T1);
        row(10.0, vec![overview::check_icon(met), col(vec![if met { t } else { t.strong() }, text(format!("{}{}", if met { "Met: " } else { "Not yet: " }, s(&c["detail"])), SM, C::T2)]).star()]).bot(SP3)
    }).collect();
    let mut v = vec![text(if live { "Acting: Paceline is changing how apps run" } else { "Watching only: nothing on your PC is changed yet" }, LG, C::T1).strong().head(1), text(sub, MD, C::T2).m(0.0, SP1, 0.0, SP4)];
    if !c.is_empty() {
        v.push(two(0.5, ring(c.iter().map(|c| yes(&c["met"])).collect()), col(rows)).first(132.0).gap(SP5, 520.0));
        v.push(match c.iter().find(|c| !yes(&c["met"])) {
            Some(x) => said("Next:", next(s(&x["key"])).unwrap_or(s(&x["label"])), SM, C::T2),
            None => said("Nothing to do:", "every check is met.", SM, C::T2),
        });
    }
    card("", v)
}

fn series(h: &Value, k: &str) -> Vec<(f64, f64)> {
    list(h).iter().filter_map(|x| Some((num(&x["ts"])?, num(&x[k])?))).collect()
}
fn meter(label: &str, v: f64, max: f64, budget: f64, unit: &str, shown: String, bs: &str) -> Node {
    let name = format!("{label} {shown}{unit}, budget {bs}{unit}{}", if v > budget { ", over budget" } else { "" });
    col(vec![
        row(SP2, vec![text(label, SM, C::T2).star(), runs(vec![Run { text: format!("{shown}{unit}"), strong: true, role: Some(budget_ink(v, budget)) }, Run { text: format!(" of {bs}{unit} budget"), strong: false, role: None }], SM, C::T2).one().tab()]),
        budget_bar(v, max, budget, name).top(SP1),
    ]).bot(SP3)
}
fn cost(a: &App, st: &Value) -> Node {
    let (c, r) = (num(&st["cpu_pct_1m"]), num(&st["ram_mb"]));
    let mut v = Vec::new();
    match (c, r) {
        (Some(c), Some(r)) => {
            v.push(meter("CPU, 1-minute average", c, 1.0, overview::BUDGET_CPU, "%", format!("{c:.2}"), "0.5"));
            v.push(meter("Memory", r, 120.0, overview::BUDGET_RAM, " MB", format!("{r:.0}"), "80"));
        }
        _ => v.push(text("Measuring: the first reading of Paceline's own cost takes a few seconds.", SM, C::T2)),
    }
    let p = series(&a.d.reply["history"], "self");
    if p.len() > 1 {
        v.push(Line { points: p, max: 1.0, height: 72.0, role: C::Acc, budget: Some(overview::BUDGET_CPU), empty: String::new(), label: |v| format!("{v:.2}%") }.node("Paceline's own CPU, 1-minute average, against its 0.5 percent budget".into()).top(SP2));
    }
    if c.is_some() && r.is_some() {
        v.push(if yes(&st["over_budget"]) { said("Over budget:", "Paceline already samples less often to get back under. If this stays for hours, report it.", SM, C::T2) } else { said("Nothing to do:", "Paceline stays inside its budget.", SM, C::T2) }.top(SP3));
    }
    card("What Paceline itself costs", v)
}

// ---------- the decisions as pictures ----------

fn decisions(a: &App, rows: &[&Value], none: Option<&str>) -> Vec<Node> {
    let now = a.time();
    let felt = vec![
        said("Only logged (watch mode, not done):", WATCH_HINT, SM, C::T2).bot(SP3),
        said("Felt a game or app get worse?", "Felt worse undoes Paceline's last change on the app in front and avoids that setting from then on.", SM, C::T2).m(0.0, SP1, 0.0, SP3),
        primary("felt", "Felt worse: undo the last change", felt_worse).off(!runs_now(a) || a.busy("felt")),
    ];
    if rows.is_empty() {
        let m = none.unwrap_or("No decisions yet.");
        let mut d = vec![text(none.unwrap_or("No decisions yet. Each time Paceline would change an app, or does, it is counted here."), SM, C::T2).m(0.0, -SP2, 0.0, SP3)];
        d.extend(felt);
        let one = |t: &str, m: &str| card(t, vec![text(m, SM, C::T2)]);
        return vec![two(0.5, card("What Paceline decided", d), one("Decisions over time", none.unwrap_or("Fills in as Paceline makes decisions."))), two(0.5, one("Decisions by part", m), one("Apps Paceline acted on most", m))];
    }
    let first = rows.iter().map(|r| num(&r["ts"]).unwrap_or(now)).fold(f64::MAX, f64::min);
    let k = kinds(rows);
    let tiles_ = k.iter().map(|(k, n)| col(vec![text(n.to_string(), XL, C::T1).strong().tab(), key(fill(k), &out(k).1)])).collect();
    let mut d = vec![
        text(format!("The last {} Paceline kept, over {}.", count(rows.len(), "decision"), dur(now - first)), SM, C::T2).m(0.0, -SP2, 0.0, SP3),
        wrap(32.0, SP2, tiles_),
        bar(mix(rows), rows.len(), 16.0, format!("Decisions by outcome: {}", mix_words(rows))).m(0.0, SP3, 0.0, SP4),
    ];
    d.extend(felt);
    let from = range_for(first, now);
    d.insert(3, link("acted-from-details", "See every action, one row each", move |a| open(a, from, None, None, None)).m(-SP2, -SP2, 0.0, SP3));
    // 12 slots from the first kept decision to now
    let span = (now - first).max(60.0);
    let slot = span / 12.0;
    let slots: Vec<Vec<&Value>> = (0..12).map(|i| rows.iter().filter(|r| (((num(&r["ts"]).unwrap_or(now) - (now - span)) / slot) as i32).clamp(0, 11) == i).copied().collect()).collect();
    let words = slots.iter().map(|l| moment(&l.iter().map(|r| Deed { kind: s(&r["kind"]), exe: s(&r["exe"]), action: &r["action"], reason: s(&r["reason"]), n: 1, ts: num(&r["ts"]).unwrap_or(now) }).collect::<Vec<_>>(), 5)).collect();
    // a column opens from its first to its last decision
    let edges: Vec<(f64, f64)> = slots.iter().map(|l| l.iter().map(|r| num(&r["ts"]).unwrap_or(now)).fold((f64::MAX, 0.0f64), |(a, b), t| (a.min(t), b.max(t)))).collect();
    let b = slots.iter().map(|l| mix(l)).collect();
    let time = card("Decisions over time", vec![
        text(format!("Decisions per {}, stacked by outcome. Point at a column to see what was done, click it to see all of it.", dur(slot)), SM, C::T2).m(0.0, -SP2, 0.0, SP3),
        columns_open(columns(b, span, 140.0, format!("Decisions over time, by outcome: {}", mix_words(rows))), "decisions-time", words, move |a, i| open(a, range_for(edges[i].0, now), Some(edges[i]), None, None)),
        wrap(SP4, SP1, k.iter().map(|(k, _)| key(fill(k), &out(k).1)).collect()).top(SP2),
    ]);
    let mut p = grouped(rows, |r| part_of(s(&r["feature"])));
    p.sort_by_key(|g| std::cmp::Reverse(g.1.len()));
    let pmax = p.first().map_or(1, |g| g.1.len());
    let by_part = p.iter().map(|(n, g)| {
        let k = n.clone();
        bar_row(a, n, &mix_words(g), g, pmax, format!("{n}: {}", mix_words(g)), move |a| open(a, from, None, None, Some(&k)))
    }).collect();
    let mut x = grouped(rows, |r| or(&r["exe"], "-").to_string());
    x.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    let amax = x.first().map_or(1, |g| g.1.len());
    let mut by_app: Vec<Node> = x.iter().take(6).map(|(n, g)| {
        let mut w = grouped(g, |r| what(&r["action"]));
        w.sort_by_key(|x| std::cmp::Reverse(x.1.len()));
        let w = w.iter().map(|(k, v)| format!("{k} {}x", v.len())).collect::<Vec<_>>().join(", ");
        let k = if n == "-" { String::new() } else { n.clone() };
        bar_row(a, n, &w, g, amax, format!("{n}: {}; {w}", mix_words(g)), move |a| open(a, from, None, Some(&k), None))
    }).collect();
    if x.len() > 6 {
        by_app.push(text(format!("{} in the Decisions log.", count(x.len() - 6, "more app")), SM, C::T2));
    }
    vec![two(0.5, card("What Paceline decided", d), time), two(0.5, card("Decisions by part", by_part), card("Apps Paceline acted on most", by_app))]
}
fn runs_now(a: &App) -> bool {
    alive(a)
}
fn bar(parts: Vec<(C, usize)>, max: usize, h: f32, name: String) -> Node {
    share_bar(parts.into_iter().map(|(c, n)| (c, n as f64)).collect(), max as f64, h).name(name)
}
/// Name (and a second line), its bar, the count at the right; a click shows its actions.
fn bar_row(a: &App, name: &str, sub: &str, rows: &[&Value], max: usize, words: String, click: impl Fn(&mut App) + 'static) -> Node {
    let says = format!("{words}. Show its actions");
    let r = row(SP3, vec![
        col(vec![text(name, SM, C::T1).strong(), text(sub, XS, C::T2)]).w(if a.narrow() { 120.0 } else { 160.0 }).mid(),
        bar(mix(rows), max, 12.0, words).star().mid(),
        text(rows.len().to_string(), SM, C::T1).strong().one().tab().al(Al::Right).w(32.0).mid(),
    ]).min(32.0);
    node(K::Ctl { look: Look::Plain, text: String::new(), on: false }, vec![r]).id(format!("acted-by-{name}")).name(says).tip("Show its actions").click(click).bot(SP3)
}

// ---------- the parts, right now, and what could not be undone ----------

fn parts(st: &Value, modes: &Value, none: Option<&str>) -> Node {
    if let Some(m) = none {
        return card("What each part is doing", vec![text(m, SM, C::T2)]);
    }
    card("What each part is doing", parts_now(modes).into_iter().map(|k| {
        let (name, desc) = part(k).unwrap();
        let tag = if k == "learner" && yes(&st["learning_off"]) {
            state_tag(C::Warn, "Paused")
        } else {
            match s(&modes[k]) {
                "off" => state_tag(C::Ctrl, "Off"),
                "live" => state_tag(C::Acc, "Acting"),
                _ => state_tag(C::Watch, "Watching"),
            }
        };
        row(SP3, vec![col(vec![text(name, MD, C::T1).strong(), text(desc, SM, C::T2)]).star().mid(), tag.mid()]).min(40.0).bot(SP2)
    }).collect())
}
fn right_now(a: &App, st: &Value, none: Option<&str>) -> Node {
    let mut v: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, t: String| v.push((k.into(), t));
    if let Some(m) = none {
        add("Status", if a.d.up { "Started, waiting for the first sample".into() } else { m.into() });
    } else {
        add("Game in front", or(&st["game"], "None").into());
        add("App in front", or(&st["foreground"], "-").into());
        add("Power", if st["on_ac"] == false { "Battery" } else { "Plugged in" }.into());
        add("Data collected", count(f(&st["baseline_days"]).max(0.0) as usize, "day"));
        add("Paceline version", or(&st["version"], "-").into());
        let ac = overview::anti_cheat(st);
        if !ac.is_empty() {
            add("Anti-cheat running", format!("{}: games are left untouched", ac.join(", ")));
        }
        for g in overview::paused_groups(st) {
            add("Paused now", format!("{}: {}", overview::paused_apps(g), overview::paused_why(g)));
        }
    }
    card("Right now", v.into_iter().map(|(k, t)| {
        let n = text(t.clone(), MD, C::T1).tip(t);
        row(0.0, vec![text(k.clone(), SM, C::T2).w(140.0).mid(), if k == "Paused now" || k == "Anti-cheat running" { n } else { n.one() }.star()]).bot(SP3)
    }).collect())
}
fn stuck(a: &App, st: &Value, none: Option<&str>) -> Node {
    let l = list(&st["could_not_undo"]);
    let body = if let Some(m) = none {
        text(m, SM, C::T2)
    } else if l.is_empty() {
        empty("None", "Every change Paceline made was undone or is still tracked, so it can be undone.")
    } else {
        let rows = l.iter().rev().map(|e| (ts(e), vec![ago(ts(e), a.time()), or(&e["exe"], "-").into(), what(&e["action"]), or(&e["fix"], "-").into()])).collect();
        table(a, &["When", "App", "What changed", "How to fix it"], &[110.0, 160.0, 180.0, 0.0], rows)
    };
    card("Changes Paceline could not undo", vec![body])
}

/// A table: a header, rows of 40 px or more with a hairline between; a click on one opens its moment in the Decisions log.
/// Narrow: each row is two lines (app and when; then the rest), so nothing is cut off. `rows`: when, and the cells.
fn table(a: &App, head: &[&str], widths: &[f32], rows: Vec<(f64, Vec<String>)>) -> Node {
    let (n, now) = (rows.len(), a.time());
    let open = |i: usize, t: f64, c: &[String], k: Node| node(K::Ctl { look: Look::Plain, text: String::new(), on: false }, vec![k.under(i + 1 < n)]).id(format!("moment-{i}")).name(format!("{}, {}: {}. Show that moment in the Decisions log", c[1], c[0], c[2..].join(". "))).tip("Show that moment in the Decisions log").click(move |a| super::super::acted::open(a, super::super::acted::range_for(t, now), Some((t, t)), None, None));
    if a.narrow() {
        return col(rows.into_iter().enumerate().map(|(i, (t, c))| {
            let top = vec![text(c[1].clone(), MD, C::T1).strong().star().mid(), text(c[0].clone(), SM, C::T2).one().tab().mid()];
            open(i, t, &c, col(vec![row(SP3, top), text(format!("{}. {}", c[2], c[3]), SM, C::T2).top(SP1)]).pad(0.0, SP2, 0.0, SP2))
        }).collect());
    }
    let put = |cells: Vec<Node>, h: f32| row(SP3, cells.into_iter().zip(widths).map(|(c, w)| if *w == 0.0 { c.star() } else { c.w(*w - SP3) }.mid()).collect()).min(h);
    let mut v = vec![put(head.iter().map(|h| text(*h, XS, C::T2).strong()).collect(), 32.0).under(true)];
    for (i, (t, c)) in rows.into_iter().enumerate() {
        let last = c.len() - 1;
        let cells = c.iter().enumerate().map(|(k, t)| {
            let x = text(t.clone(), SM, if k == 0 || k == last { C::T2 } else { C::T1 }).pad(0.0, SP2, 0.0, SP2);
            if k == 0 { x.one().tab() } else { x }
        }).collect();
        v.push(open(i, t, &c, put(cells, 40.0)));
    }
    col(v)
}
