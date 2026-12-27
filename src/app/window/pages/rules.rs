//! Your rules: the owner's three goals as switches with what each did in the last hour, the rules as plain rows with add,
//! edit and remove, and the import from an .ini file with a preview. Process rows on the Overview carry the same one-click
//! actions. And the Games page, whose choices go the same way: through paceline.exe, so the validated config path writes them.
use super::*;
use crate::base::s;
use crate::rules;

/// The rule that is open for editing, and what is chosen in it.
#[derive(Clone, Debug, Default)]
pub struct Edit {
    pub name: String,
    pub priority: String,
    pub cores: bool,
    pub never_slowed: bool,
    /// the cores the rule has now (an imported list is kept while the box stays ticked)
    pub own_cores: String,
}
const GOALS: [(&str, &str, &str); 3] = [
    ("smooth", "Keep the app in front smooth", "When the PC is busy, Paceline calms the busiest background apps a little, and undoes it on its own when they settle or come to the front."),
    ("cores", "Use cores efficiently", "Your prioritized apps run on the fast cores; when the CPU has two kinds of cores, calmed background apps run on the efficiency cores."),
    ("prioritize", "Prioritize my games and listed apps", "Your rules below act: High priority, the best cores and never slowed. Off undoes them at once."),
];
const PRIOS: [(&str, &str); 4] = [("", "As Windows sets it"), ("normal", "Normal"), ("above_normal", "Above normal"), ("high", "High")];

fn origin(from: &str) -> &'static str {
    match from {
        "imported" => "imported",
        "app" => "added here",
        "list" => "Never touch list",
        _ => "from config.json",
    }
}
/// What the page says after a row or add action.
pub fn words(verb: &str, exe: &str, ok: bool, message: &str) -> String {
    match verb {
        _ if !ok => format!("Not saved: {message}"),
        "always" => format!("{exe} is always prioritized: High priority, the best cores, never slowed. It applies within seconds."),
        "never" => format!("No rule changes {exe} from now on, and Paceline never slows it."),
        _ => format!("Rule for {exe} removed. Paceline undoes what the rule set."),
    }
}
fn say_rules(a: &mut App, t: String) {
    a.l.rule_say = t.clone();
    a.l.ov_say = t;
    data::lists_now();
}
fn run_then(a: &mut App, args: Vec<String>, done: impl FnOnce(&mut App, rules::Reply) + Send + 'static) {
    a.act("rules", move || rules::run(&args.iter().map(|x| x.as_str()).collect::<Vec<_>>()), done);
}
pub fn rule_act(a: &mut App, verb: &'static str, exe: &str) {
    let exe = exe.trim().to_string();
    if exe.is_empty() {
        return say_rules(a, "Type an app name or pick one first.".into());
    }
    run_then(a, vec!["rules".into(), verb.into(), exe.clone()], move |a, r| {
        if r.ok && verb != "remove" {
            a.l.text.remove("in-add");
        }
        say_rules(a, words(verb, &exe, r.ok, &r.message()));
    });
}
fn set_goal(a: &mut App, key: &'static str, name: &'static str, on: bool) {
    run_then(a, vec!["goal".into(), key.into(), if on { "on" } else { "off" }.into()], move |a, r| {
        if r.ok {
            if let Some(g) = a.d.rules.as_mut().and_then(|d| d["goals"].as_array_mut()).and_then(|v| v.iter_mut().find(|g| g["key"] == key)) {
                g["on"] = on.into();
            }
        }
        say_rules(a, if r.ok { format!("{name}: {}.", if on { "on" } else { "off, and what it changed is undone" }) } else { format!("Not saved: {}", r.message()) });
    });
}
fn save_edit(a: &mut App) {
    let Some(e) = a.l.edit.clone() else { return };
    let cores = if !e.cores { "none".into() } else if !e.own_cores.is_empty() { e.own_cores.clone() } else { a.d.rules.as_ref().map(|d| or(&d["best_cpu_set"], "ALL").to_string()).unwrap_or("ALL".into()) };
    let args = ["rules", "edit", &e.name, "--priority", if e.priority.is_empty() { "none" } else { &e.priority }, "--cores", &cores, "--never-slowed", if e.never_slowed { "yes" } else { "no" }].map(String::from).to_vec();
    run_then(a, args, move |a, r| {
        if r.ok {
            a.l.edit = None;
        }
        say_rules(a, if r.ok { format!("Rule for {} saved.", e.name) } else { format!("Not saved: {}", r.message()) });
    });
}

fn goal_of<'a>(d: &'a Value, k: &str) -> Option<&'a Value> {
    list(&d["goals"]).iter().find(|g| g["key"] == k)
}
fn gets(r: &Value) -> String {
    cap(&names(&r["gets"]).join(", "))
}

pub fn page(a: &App) -> Node {
    let none = Value::Null;
    let d = a.d.rules.as_ref().unwrap_or(&none);
    let busy = a.busy("rules");
    let mut v = vec![text("Each switch acts at once. Off undoes what it changed.", SM, C::T2).m(0.0, -SP2, 0.0, SP3)];
    for (i, (key, name, desc)) in GOALS.into_iter().enumerate() {
        let g = goal_of(d, key);
        let on = g.is_some_and(|g| yes(&g["on"]));
        let mut did = g.map_or("Waiting for paceline.exe to read your settings.".to_string(), |g| s(&g["did"]).into());
        // an unreadable goals.json keeps the last good goals and says so (never silently on)
        if let Some(w) = d["goals_warning"].as_str().filter(|_| i == 0) {
            did += &format!(" Warning: {}.", cap(w));
        }
        let sw = ctl(Look::Switch, &format!("goal-{key}"), name, move |a| set_goal(a, key, name, !on)).on(on).off(g.is_none() || busy);
        let word = if g.is_none() { "" } else if on { "On." } else { "Off." };
        v.push(row(SP4, vec![col(vec![text(name, MD, C::T1).strong(), text(desc, SM, C::T2), said(word, &did, SM, C::T1).live().top(SP1)]).star(), sw.m(0.0, -SP2, 0.0, 0.0)]).bot(SP4));
    }
    let mut all = vec![card("Your three goals", v)];
    all.extend(care::limit_card(a));
    all.extend([rules_card(a, d), import_card(a)]);
    colg(SP4, all)
}

fn field(a: &App, id: &str, name: &str) -> Node {
    ctl(Look::Input, id, a.l.text.get(id).map(|t| t.as_str()).unwrap_or(""), |_| {}).name(name.to_string()).wide()
}
fn rules_card(a: &App, d: &Value) -> Node {
    let rows = list(&d["rules"]);
    let running = rows.iter().filter(|r| yes(&r["running"])).count();
    let imported = rows.iter().filter(|r| r["from"] == "imported").count();
    let busy = a.busy("rules");
    let sub = if d.is_null() {
        "Your rules could not be read: paceline.exe did not answer.".to_string()
    } else if rows.is_empty() {
        "No rules yet. Add an app, use Always prioritize on a process on the Overview, or import rules from an .ini file.".into()
    } else {
        format!("{}, {running} running now{}. Best cores on this PC: {}.", count(rows.len(), "rule"), if imported > 0 { format!(", {imported} imported") } else { String::new() }, s(&d["best_cores"]))
    };
    let typed = |a: &App| a.l.text.get("in-add").cloned().unwrap_or_default();
    // one filled button on the page: this one, or "Add N rules" while an import preview is open
    let look = if can_add(a) { Look::Secondary } else { Look::Primary };
    let list_now = names(&d["running"]);
    let mut v = vec![
        text(sub, SM, C::T2).m(0.0, -SP2, 0.0, SP3),
        text("Add an app", SM, C::T1).strong().bot(SP1),
        field(a, "in-add", "App to add: type its exe name or pick a running process"),
        wrap(SP2, SP2, vec![
            ctl(look, "add-always", "Always prioritize", move |a| rule_act(a, "always", &typed(a))).off(busy),
            secondary("add-never", "Never touch", move |a| rule_act(a, "never", &typed(a))).off(busy),
            secondary("add-pick", "Pick a running app", move |a| {
                let l = list_now.clone();
                a.choose("add-pick", l.clone(), usize::MAX, move |a, i| {
                    a.l.text.insert("in-add".into(), l[i].clone());
                });
            }).off(names(&d["running"]).is_empty()),
        ]).top(SP2),
        text("Type its exe name (game.exe) or pick one that runs now; game launchers and their services count too. Protected Windows and anti-cheat processes are refused, with the reason.", XS, C::T2).m(0.0, SP1, 0.0, SP3),
    ];
    if !a.l.rule_say.is_empty() {
        v.push(text(a.l.rule_say.clone(), SM, C::T1).strong().live().bot(SP3));
    }
    if d.is_null() {
        v.push(empty("Rules not read yet", "They show here once paceline.exe answers."));
    } else if rows.is_empty() {
        v.push(empty("No rules yet", "An app you always prioritize gets High priority, the best cores and is never slowed."));
    }
    for (i, r) in rows.iter().enumerate() {
        v.push(rule_row(a, d, r, i + 1 == rows.len()));
    }
    card("Your rules", v)
}
fn rule_row(a: &App, d: &Value, r: &Value, last: bool) -> Node {
    let (name, never, from) = (s(&r["name"]).to_string(), r["kind"] == "never", s(&r["from"]));
    let running = yes(&r["running"]);
    let run = state_tag(if !running { C::Ctrl } else if never { C::Pc } else { C::Acc }, if running { "Running now" } else { "Not running" });
    let what = if never { "Never touch: no rule changes it and Paceline never slows it".into() } else if names(&r["gets"]).is_empty() { "Nothing set yet".into() } else { gets(r) };
    let since = match r["added"].as_str().and_then(paceline::util::parse_day) {
        Some(day) => {
            let t = day as f64 * 86400.0 + 43200.0;
            format!("Since {}, {}", month_day(t), local(t).y)
        }
        None if from == "list" => "On the Never touch list".into(),
        None => "Written in config.json".into(),
    };
    let applied = if never { String::new() } else { num(&r["last_applied"]).map_or("  |  Not applied yet: it acts when the app starts".into(), |t| format!("  |  Last applied {}", ago(t, a.time()))) };
    let open = a.l.edit.as_ref().is_some_and(|e| e.name == name);
    let mut acts = Vec::new();
    if !never {
        let e = Edit { name: name.clone(), priority: s(&r["priority"]).into(), cores: !s(&r["cpu_set"]).is_empty(), never_slowed: yes(&r["never_slowed"]), own_cores: s(&r["cpu_set"]).into() };
        acts.push(link(&format!("edit-{name}"), if open { "Close editor" } else { "Edit" }, move |a| a.l.edit = if open { None } else { Some(e.clone()) }).name(if open { format!("Close the editor for {name}") } else { format!("Edit the rule for {name}") }));
    }
    let n = name.clone();
    acts.push(link(&format!("remove-{name}"), "Remove rule", move |a| rule_act(a, "remove", &n)).name(format!("Remove the rule for {name}")).off(a.busy("rules")));
    let mut v = vec![
        row(SP3, vec![wrap(SP2, SP1, vec![text(name, MD, C::T1).strong().one(), chip(if from == "imported" { C::Pc } else { C::Ctrl }, origin(from))]).star(), run]),
        text(what, SM, C::T1).top(SP1),
        text(since + &applied, XS, C::T2).top(SP1),
        wrap(SP1, SP1, acts).m(-SP2, SP2, 0.0, 0.0),
    ];
    if let Some(e) = a.l.edit.as_ref().filter(|_| open) {
        v.push(editor(a, d, e));
    }
    col(v).pad(0.0, SP3, 0.0, SP3).under(!last)
}
fn editor(a: &App, d: &Value, e: &Edit) -> Node {
    let mut opts: Vec<(String, String)> = PRIOS.iter().map(|(k, w)| (k.to_string(), w.to_string())).collect();
    if !opts.iter().any(|o| o.0 == e.priority) {
        opts.push((e.priority.clone(), e.priority.replace('_', " ")));
    }
    let now = opts.iter().position(|o| o.0 == e.priority).unwrap_or(0);
    let shown = opts[now].1.clone();
    let set = |f: fn(&mut Edit)| move |a: &mut App| if let Some(e) = &mut a.l.edit { f(e) };
    col(vec![
        text("Priority", SM, C::T1).strong().bot(SP1),
        ctl(Look::Combo, "edit-prio", &shown, move |a| {
            let o = opts.clone();
            a.choose("edit-prio", o.iter().map(|x| x.1.clone()).collect(), now, move |a, i| {
                if let Some(e) = &mut a.l.edit {
                    e.priority = o[i].0.clone();
                }
            });
        }).name(format!("Priority for {}", e.name)),
        ctl(Look::Check, "edit-cores", &format!("Run on the best cores ({})", or(&d["best_cores"], "all cores")), set(|e| e.cores = !e.cores)).on(e.cores).top(SP3),
        ctl(Look::Check, "edit-calm", "Never slowed by background calming", set(|e| e.never_slowed = !e.never_slowed)).on(e.never_slowed).top(SP2),
        wrap(SP2, SP2, vec![primary("edit-save", "Save", save_edit).off(a.busy("rules")), secondary("edit-cancel", "Cancel", |a| a.l.edit = None)]).top(SP3),
    ]).bg(C::S2).rad(8.0).pad(SP4, SP4, SP4, SP4).top(SP2)
}

/// The one-click actions on a process row of the Overview.
/// `at`: which list the row is in (a program can be in two at once).
pub fn actions(a: &App, exe: &str, at: &str) -> Option<Node> {
    if !exe.contains('.') {
        return None;
    }
    let none = Value::Null;
    let d = a.d.rules.as_ref().unwrap_or(&none);
    let same = |v: &Value| s(v).eq_ignore_ascii_case(exe);
    let r = list(&d["rules"]).iter().find(|r| same(&r["name"]));
    if r.is_none() && list(&d["protected"]).iter().any(same) {
        return Some(said("Protected:", "Windows or anti-cheat protects this process, so Paceline never changes it and no rule can name it.", XS, C::T2).top(SP2));
    }
    let kind = r.map(|r| s(&r["kind"])).unwrap_or("");
    let mut v = Vec::new();
    if let Some(r) = r {
        v.push(said("Your rule:", &if kind == "never" { "no rule changes it, never slowed.".into() } else { format!("{}.", gets(r)) }, XS, C::T1).pad(0.0, 6.0, SP2, 6.0));
    }
    let busy = a.busy("rules");
    let mut add = |verb: &'static str, w: &str, name: String| {
        let e = exe.to_string();
        v.push(link(&format!("{at}-{verb}-{exe}"), w, move |a| rule_act(a, verb, &e)).name(name).off(busy));
    };
    if kind != "always" {
        add("always", "Always prioritize", format!("Always prioritize {exe}"));
    }
    if kind != "never" {
        add("never", "Never touch", format!("Never touch {exe}"));
    }
    if r.is_some() {
        add("remove", "Remove rule", format!("Remove the rule for {exe}"));
    }
    Some(wrap(SP1, SP1, v).top(SP1))
}
/// The Overview's card: the three goals in one line each and the rules' count, with the way to the page.
pub fn overview_card(a: &App) -> Node {
    let none = Value::Null;
    let d = a.d.rules.as_ref().unwrap_or(&none);
    let mut v: Vec<Node> = GOALS.iter().map(|(k, name, _)| {
        let g = goal_of(d, k);
        let on = g.is_some_and(|g| yes(&g["on"]));
        let tag = if g.is_none() { state_tag(C::Warn, "Unknown") } else if on { state_tag(C::Acc, "On") } else { state_tag(C::Ctrl, "Off") };
        row(0.0, vec![col(vec![tag]).w(82.0), said(&format!("{name}:"), g.map_or("not read yet.", |g| s(&g["did"])), SM, C::T1).star()]).bot(SP2)
    }).collect();
    if !d.is_null() {
        let rows = list(&d["rules"]);
        let run = rows.iter().filter(|r| yes(&r["running"])).count();
        let t = if rows.is_empty() { "No rules yet. Open a process in the list above and pick Always prioritize.".into() } else { format!("{}: {}{}. {run} of these apps run now.", count(rows.len(), "rule"), rows.iter().take(4).map(|r| s(&r["name"])).collect::<Vec<_>>().join(", "), if rows.len() > 4 { " and more" } else { "" }) };
        v.push(text(t, SM, C::T2).top(SP1));
    }
    v.push(secondary("open-rules", "Open Your rules", |a| a.show_page(RULES)).top(SP3));
    card("Your rules and goals", v)
}

// ---------- the import ----------

fn can_add(a: &App) -> bool {
    matches!(&a.l.import, Some(Ok(p)) if !list(&p["rules"]).is_empty() || !list(&p["never_touch"]).is_empty())
}
fn ini(a: &App) -> String {
    a.l.text.get("in-ini").map(|t| t.trim().trim_matches('"').to_string()).unwrap_or_default()
}
fn import_run(a: &mut App, apply: bool) {
    let path = ini(a);
    if !std::path::Path::new(&path).is_file() {
        a.l.import = Some(Err(format!("No file at {path}. Choose your rules .ini file.")));
        return;
    }
    a.act("rules", move || rules::import(&path, apply), move |a, (d, err)| {
        a.l.import = match (err, d) {
            (Some(e), _) => Some(Err(e)),
            (None, Some(d)) if apply => {
                let (n, x) = (list(&d["rules"]).len(), list(&d["never_touch"]).len());
                say_rules(a, format!("Imported from the .ini file: {}{}. They are on your list, labeled imported.", count(n, "rule"), if x > 0 { format!(" and {}", count2(x, "Never touch entry", "Never touch entries")) } else { String::new() }));
                None
            }
            (None, d) => d.map(Ok),
        }
    });
}
fn import_card(a: &App) -> Node {
    let busy = a.busy("rules");
    let mut v = vec![
        text("Reads process control rules from an .ini file and shows the rules it would add. Nothing changes until you add them.", SM, C::T2).m(0.0, -SP2, 0.0, SP3),
        text("Rules file (.ini)", SM, C::T1).strong().bot(SP1),
        field(a, "in-ini", "Rules file (.ini)"),
        wrap(SP2, SP2, vec![secondary("ini-preview", "Preview", |a| import_run(a, false)).off(busy), secondary("ini-choose", "Choose file", |a| {
            a.open_file("Import rules from .ini file", "Rules file (*.ini)|*.ini|All files|*.*", |a, p| {
                a.l.text.insert("in-ini".into(), p);
                a.l.import = None;
            })
        })]).m(0.0, SP2, 0.0, SP3),
    ];
    match &a.l.import {
        Some(Err(e)) => v.push(col(vec![state_tag(C::Bad, "Could not read it"), text(e.clone(), SM, C::T1).live().top(SP1)]).line(C::Bad).rad(8.0).pad(SP3, SP3, SP3, SP3)),
        None => {
            let p = ini(a);
            v.push(text(if p.is_empty() { "Choose an .ini file of process control rules, then Preview shows what would be added." } else if std::path::Path::new(&p).is_file() { "Preview shows what would be added." } else { "No file at this path. Choose the .ini file." }, SM, C::T2));
        }
        Some(Ok(p)) => {
            let (rs, never) = (list(&p["rules"]), names(&p["never_touch"]));
            let entries = |n: usize| count2(n, "Never touch entry", "Never touch entries");
            v.push(if rs.is_empty() && never.is_empty() {
                said("Nothing to import.", "The file has no process rules Paceline can use, or they are all on your list already.", SM, C::T1)
            } else {
                said("Preview, nothing changed yet:", &format!("would add or change {}{}.", count(rs.len(), "rule"), if never.is_empty() { String::new() } else { format!(" and {}", entries(never.len())) }), SM, C::T1)
            });
            let mut l: Vec<Node> = rs.iter().take(30).map(|r| {
                let new = yes(&r["new"]);
                row(SP3, vec![said(&format!("{}:", s(&r["name"])), &gets(r), SM, C::T1).star().mid(), chip(if new { C::Acc } else { C::Warn }, if new { "New" } else { "Changes" })]).bot(SP1)
            }).collect();
            if rs.len() > 30 {
                l.push(text(format!("{}.", count(rs.len() - 30, "more rule")), SM, C::T2));
            }
            if !never.is_empty() {
                l.push(said("Never touch:", &never.join(", "), SM, C::T1));
            }
            // an import never overrides Never touch: each such name is named
            l.extend(names(&p["skipped_never_touch"]).iter().take(20).map(|x| said(&format!("{x}:"), "Skipped: you set Never touch", SM, C::T1)));
            l.extend(names(&p["listed_twice"]).iter().take(20).map(|x| said(&format!("{x}:"), "listed twice, last one used", SM, C::T2)));
            v.push(col(l).top(SP2));
            let notes = names(&p["notes"]);
            if !notes.is_empty() {
                v.push(text("Skipped, with the reason:", XS, C::T2).strong().top(SP2));
                v.extend(notes.iter().take(8).map(|n| text(n.clone(), XS, C::T2)));
            }
            if can_add(a) {
                v.push(wrap(SP2, SP2, vec![primary("ini-add", &if rs.is_empty() { "Add to Never touch".into() } else { format!("Add {}", count(rs.len(), "rule")) }, |a| import_run(a, true)).off(busy), secondary("ini-cancel", "Cancel", |a| a.l.import = None)]).top(SP3));
            }
        }
    }
    card("Import rules from .ini file", v)
}

// ---------- Games ----------

fn game_why(g: &Value, now: f64) -> String {
    let seen = cap(&if yes(&g["running"]) { "running now".into() } else { num(&g["last"]).map_or("not seen yet".to_string(), |l| format!("last seen {}", ago(l, now))) });
    match (s(&g["override"]), s(&g["never_by_default"])) {
        ("always", _) => format!("You marked it a game. {seen}."),
        ("never", _) => format!("You marked it not a game: Paceline never treats it as one. {seen}."),
        (_, "") => format!("{}. {seen}.", cap(s(&g["why"]))),
        (_, def) => format!("Never a game by default: {def}. Mark it Always a game to change that. {seen}."),
    }
}
pub fn game_words(ok: bool, how: &str, exe: &str, message: &str) -> String {
    match how {
        _ if !ok => format!("Not saved: {message}. Nothing changed."),
        "always" => format!("{exe} is always a game: while it runs, your jobs are paused."),
        "never" => format!("{exe} is never a game: it never pauses your jobs."),
        _ => format!("Paceline decides about {exe} again."),
    }
}
pub fn game_act(a: &mut App, exe: &str, how: &'static str) {
    let (x, e) = (exe.to_string(), exe.to_string());
    a.act("games", move || rules::run(&["games", how, &x]), move |a, r| {
        a.l.game_say = game_words(r.ok, how, &e, &r.message());
        say(a, a.l.game_say.clone());
        data::lists_now();
    });
}
pub fn games_page(a: &App) -> Node {
    let mut v = vec![text("While a game runs, Paceline pauses your background jobs and gives the game the best cores. A program counts as a game when it fills the screen in front while drawing 3D, draws 3D in front for a minute or more, or was a game before. Your choice here always wins.", SM, C::T2).m(0.0, -SP2, 0.0, SP3)];
    if !a.l.game_say.is_empty() {
        v.push(text(a.l.game_say.clone(), SM, C::T1).strong().live().bot(SP3));
    }
    match &a.d.games {
        None => v.push(text("The games list shows here once Paceline has read it (paceline.exe next to the app).", SM, C::T2)),
        Some(d) if list(&d["games"]).is_empty() => v.push(text("No game seen yet. When a game runs it shows up here, and you can mark any program Always a game or Never a game.", SM, C::T2)),
        Some(d) => {
            let rows = list(&d["games"]);
            for (i, g) in rows.iter().enumerate() {
                let (exe, ov) = (s(&g["exe"]), s(&g["override"]));
                let by_default = ov.is_empty() && !s(&g["never_by_default"]).is_empty();
                let tag = match ov {
                    "always" => chip(C::Acc, "Always a game"),
                    "never" => chip(C::T2, "Never a game"),
                    _ if by_default => chip(C::T2, "Not a game"),
                    _ => chip(C::CatGames, "Detected"),
                };
                let mut b = Vec::new();
                let mut add = |w: &str, how: &'static str| {
                    let e = exe.to_string();
                    b.push(secondary(&format!("game-{how}-{exe}"), w, move |a| game_act(a, &e, how)).name(format!("{w}: {exe}")).off(a.busy("games")));
                };
                if ov != "always" {
                    add("Always a game", "always");
                }
                if ov != "never" && !by_default {
                    add("Never a game", "never");
                }
                if !ov.is_empty() {
                    add("Let Paceline decide", "auto");
                }
                v.push(col(vec![row(SP3, vec![text(exe, MD, C::T1).strong().one().star().mid(), tag]), text(game_why(g, a.time()), SM, C::T2).m(0.0, 2.0, 0.0, SP2), wrap(SP2, SP2, b)]).pad(0.0, SP2, 0.0, SP3).under(i + 1 < rows.len()));
            }
        }
    }
    v.push(text("Never a game by default: Paceline itself, your jobs (python, py, node, llama-server, ollama, claude, PowerShell), browsers, chat apps, terminals and editors.", XS, C::T3).top(SP3));
    card("Games", v)
}
