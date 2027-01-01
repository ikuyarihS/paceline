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
    // (another change of the rules: the one before it is no longer the last one)
    a.l.back = None;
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
    let applied = if never { String::new() } else { num(&r["last_applied"]).map_or(format!("  |  Not applied in the last 7 days{}", if running { "" } else { ": it acts when the app starts" }), |t| format!("  |  Last applied {}", ago(t, a.time()))) };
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
/// A program row has something to press: it is no protected one.
pub fn has_actions(a: &App, exe: &str) -> bool {
    exe.contains('.') && (rule_of(a, exe).is_some() || !a.d.rules.as_ref().is_some_and(|d| list(&d["protected"]).iter().any(|x| s(x).eq_ignore_ascii_case(exe))))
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

// ---------- a program pulled to another ring of the orbit ----------

/// How the last such change is taken back.
#[derive(Clone, Debug)]
pub struct Back {
    pub exe: String,
    pub title: String,
    pub sub: String,
    cmds: Vec<Vec<String>>,
    /// the rule before it, and as it was set
    was: Option<Value>,
    now: Option<Value>,
}
/// What a pull does, with paceline.exe's own words for "Your rules" and nothing else.
#[derive(Clone, Debug)]
pub struct Plan {
    /// one line before it is done, and one after
    pub will: String,
    done: String,
    pub cmds: Vec<Vec<String>>,
    pub undo: Vec<Vec<String>>,
    now: Option<Value>,
}
const LOWER: &str = "below_normal";
fn rule_of<'a>(a: &'a App, exe: &str) -> Option<&'a Value> {
    a.d.rules.as_ref().and_then(|d| list(&d["rules"]).iter().find(|r| s(&r["name"]).eq_ignore_ascii_case(exe)))
}
/// The rule the engine takes for it: its own, else the first whose pattern has its name.
fn acts_on<'a>(a: &'a App, exe: &str) -> Option<&'a Value> {
    rule_of(a, exe).or_else(|| a.d.rules.as_ref().and_then(|d| list(&d["rules"]).iter().find(|r| paceline::config::name_matches(s(&r["name"]), exe))))
}
fn lower(r: &Value) -> bool {
    r["kind"] != "never" && matches!(s(&r["priority"]), "idle" | "below_normal")
}
fn rules_act(a: &App) -> bool {
    status(a)["modes"]["rules"].as_str().is_none_or(|m| m == "live") && a.d.rules.as_ref().and_then(|d| goal_of(d, "prioritize")).is_none_or(|g| yes(&g["on"]))
}
/// Why no rule does anything now, and when it will: Paceline is off, or its engine does not run. None = they work.
pub fn rests(a: &App) -> Option<(&'static str, &'static str)> {
    Some(if alive(a) {
        return None;
    } else if !a.d.on {
        ("Paceline is off, so a rule would change nothing now. Turn it on first.", "It works once Paceline is on.")
    } else if a.d.tried && !a.d.up {
        ("Paceline is not running, so a rule would change nothing now. Start it first.", "It works once Paceline runs again.")
    } else {
        ("Paceline is starting. Try again in a few seconds.", "It works in a few seconds, once Paceline has started.")
    })
}
/// The card of a pull that slowed a program, while its rule does nothing: when it will, or why it cannot. Only that card
/// promises an act of Paceline: the others (a rule that is gone, or keeps it from being slowed) stay true while nothing runs.
pub fn waits(a: &App, b: &Back) -> Option<String> {
    b.now.as_ref().filter(|r| lower(r))?;
    rests(a).map(|r| r.1).or((!rules_act(a)).then_some("It works once Paceline acts by your rules again.")).map(String::from).or_else(|| shut(a, &b.exe, &super::super::orbit::short_name(&b.exe)))
}
/// A rule of the owner keeps it slowed now: the engine acts by it, and is able to.
pub fn slows(a: &App, exe: &str) -> bool {
    alive(a) && rules_act(a) && acts_on(a, exe).is_some_and(lower) && !guarded(a, exe) && shut(a, exe, "").is_none()
}
/// A part of Windows, an anti-cheat, or read-only in config.json.
fn guarded(a: &App, exe: &str) -> bool {
    a.d.rules.as_ref().is_some_and(|d| list(&d["protected"]).iter().any(|x| s(x).eq_ignore_ascii_case(exe))) || paceline::safety::readonly_reason(exe, &[]).is_some()
}
fn group<'a>(a: &'a App, exe: &str) -> Option<&'a super::super::procs::Group> {
    a.d.procs.groups.iter().find(|g| g.name.eq_ignore_ascii_case(exe))
}
/// Why the engine cannot carry out a rule for it: Windows gives Paceline no right to it, or the engine tried and was refused
/// (it tries a rule once for each process, and writes down what came of it).
fn shut(a: &App, exe: &str, name: &str) -> Option<String> {
    let g = group(a, exe)?;
    if g.shut() {
        return Some(format!("{name} stays normal: it runs as administrator or as another user, and Windows does not let Paceline change it."));
    }
    let no = |r: &std::sync::Arc<super::super::history::JRow>| &*r.feature == "rules" && matches!(&*r.kind, "failed" | "denied") && r.action.get("priority").is_some() && g.pids.contains(&r.pid) && r.exe.eq_ignore_ascii_case(exe);
    let done = |r: &std::sync::Arc<super::super::history::JRow>| &*r.feature == "rules" && r.exe.eq_ignore_ascii_case(exe);
    (a.d.ov.rows.iter().any(no) && !super::overview::open_now(a).iter().any(done)).then(|| format!("{name} stays normal: Paceline tried to change it and was refused. The Decisions log says why."))
}
/// Some of its processes only have more rights than Paceline: what stays as it is, in one sentence.
fn partly(a: &App, exe: &str) -> String {
    group(a, exe).filter(|g| g.locked > 0 && !g.shut()).map_or(String::new(), |g| format!(" {} of its {} processes stay as they are: Windows does not let Paceline change them.", g.locked, g.count))
}
/// Why it must not be slowed; None = it may.
fn spared(a: &App, exe: &str, name: &str) -> Option<String> {
    let front = |v: &Value| s(v).eq_ignore_ascii_case(exe);
    let st = status(a);
    Some(if !exe.contains('.') || guarded(a, exe) {
        format!("{name} stays normal: it is a part of Windows or of an anti-cheat, and Paceline never changes those.")
    } else if exe.to_lowercase().starts_with("paceline") {
        format!("{name} stays normal: it is Paceline itself.")
    } else if paceline::safety::input_program(exe) {
        format!("{name} stays normal: what you type or click goes through it.")
    } else if paceline::pressure::hands_off(exe) {
        format!("{name} stays normal: your screen, a recording or your fans need it in time.")
    } else if paceline::pressure::starts_games(exe) {
        format!("{name} stays normal: the games it starts would run slowed too.")
    } else if front(&st["game"]) || list(&st["games"]).iter().any(front) || busy::game_names(a).iter().any(|g| g.eq_ignore_ascii_case(exe)) {
        format!("{name} stays normal: it is a game.")
    } else if let Some(w) = shut(a, exe, name) {
        w
    } else {
        match acts_on(a, exe) {
            Some(r) if r["kind"] == "never" => format!("{name} stays normal: you marked it Never touch. Your rules can change that."),
            Some(r) if yes(&r["never_slowed"]) => format!("{name} stays normal: your rule says it is never slowed. Your rules can change that."),
            _ => return None,
        }
    })
}
/// What pulling `exe` to a ring does, or why it cannot go there.
pub fn plan(a: &App, exe: &str, ring: usize) -> Result<Plan, String> {
    use super::super::orbit::{short_name, NORMAL, PAUSED};
    let name = short_name(exe);
    let v = |w: &[&str]| w.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    if let Some((why, _)) = rests(a) {
        return Err(why.into());
    }
    if a.d.rules.is_none() {
        return Err("Your rules are not read yet. Try again in a few seconds.".into());
    }
    if ring == PAUSED {
        return Err("Paceline pauses programs by itself, when a game or a full PC needs the room.".into());
    }
    // what no rule ends: a pause, and the low priority of a background job (src/engine.rs `never_jobs`, `keeps`)
    if around::ring_now(a, exe) == PAUSED {
        return Err(no_pause(exe));
    }
    // (a rule for it would even take it out of the lowest priority)
    if super::overview::open_now(a).iter().any(|r| &*r.feature == paceline::jobs::LOW && r.exe.eq_ignore_ascii_case(exe)) {
        return Err(format!("{name} is one of your background jobs: they run at low priority, and a rule here does not change that."));
    }
    let own = rule_of(a, exe);
    let old = own.map(|r| s(&r["priority"]).to_string()).unwrap_or_default();
    let back_to = if old.is_empty() { "none" } else { &old };
    let as_noted = |w: Vec<String>| with_note(own, w);
    let row = |r: Option<&Value>, prio: Option<&str>, never: bool| as_rule(exe, r, prio, never);
    if ring != NORMAL {
        if let Some(w) = spared(a, exe, &name) {
            return Err(w);
        }
        if status(a)["modes"]["rules"].as_str().is_some_and(|m| m != "live") {
            return Err("Paceline only watches now and changes nothing by your rules. Details says what each part does.".into());
        }
        if !rules_act(a) {
            return Err("Your rules are switched off. Turn on \"Prioritize my games and listed apps\" in Your rules first.".into());
        }
        if own.is_some_and(lower) {
            return Err(format!("{name} has a rule for that already."));
        }
        let mut cmds = vec![v(&["rules", "edit", exe, "--priority", LOWER, "--never-slowed", "no"])];
        let undo = if own.is_some() {
            vec![as_noted(v(&["rules", "edit", exe, "--priority", back_to]))]
        } else {
            // (a rule has to be there before it can be edited; this one changes nothing by itself)
            cmds.insert(0, v(&["rules", "never", exe]));
            vec![v(&["rules", "remove", exe])]
        };
        return Ok(Plan { will: format!("{name} will run slowed from now on: its priority goes below the others.{}", partly(a, exe)), done: format!("{name} runs slowed from now on"), cmds, undo, now: Some(row(own, Some(LOWER), false)) });
    }
    if let Some(r) = acts_on(a, exe).filter(|r| lower(r)) {
        if own.is_none() {
            return Err(format!("{name} is slowed by your rule for {}. Your rules can change that.", s(&r["name"])));
        }
        // a rule that only slows it goes; one that does more keeps the rest
        let only = names(&r["gets"]).len() <= 1 && s(&r["cpu_set"]).is_empty() && r["from"] == "app";
        let (cmds, undo, now) = if only {
            (vec![v(&["rules", "remove", exe])], vec![v(&["rules", "never", exe]), as_noted(v(&["rules", "edit", exe, "--priority", back_to, "--never-slowed", "no"]))], None)
        } else {
            (vec![v(&["rules", "edit", exe, "--priority", "none"])], vec![as_noted(v(&["rules", "edit", exe, "--priority", back_to]))], Some(row(own, None, yes(&r["never_slowed"]))))
        };
        return Ok(Plan { will: format!("{name} will run as Windows sets it again."), done: format!("{name} runs as Windows sets it again"), cmds, undo, now });
    }
    if around::ring_now(a, exe) == NORMAL {
        return Err(format!("{name} runs normally already."));
    }
    spare(exe, &name, own)
}
/// Undo gives the rule its old note too, with the day in it.
fn with_note(own: Option<&Value>, mut w: Vec<String>) -> Vec<String> {
    w.extend(own.map(|r| s(&r["note"])).filter(|n| !n.is_empty()).into_iter().flat_map(|n| ["--note".to_string(), n.to_string()]));
    w
}
/// The rule as it will be: `r` with this priority, slowed never or not.
fn as_rule(exe: &str, r: Option<&Value>, prio: Option<&str>, never: bool) -> Value {
    let mut r = r.cloned().unwrap_or_else(|| serde_json::json!({"name": exe, "from": "app", "added": null, "last_applied": null, "running": true, "cpu_set": null}));
    r["priority"] = prio.map_or(Value::Null, |p| p.into());
    r["never_slowed"] = never.into();
    r["kind"] = "custom".into();
    // (paceline.exe writes a new one, and the list that follows has it)
    r.as_object_mut().map(|o| o.remove("note"));
    let rest: Vec<String> = names(&r["gets"]).into_iter().filter(|g| g.contains("disk priority") || !g.ends_with(" priority") && g != "never slowed" && g != "no rule changes it").collect();
    r["gets"] = serde_json::json!(prio.map(|p| format!("{} priority", cap(&p.replace('_', " ")))).into_iter().chain(rest).chain(never.then(|| "never slowed".to_string())).collect::<Vec<_>>());
    r
}
/// Paceline does nothing to it by itself any more.
fn spare(exe: &str, name: &str, own: Option<&Value>) -> Result<Plan, String> {
    let v = |w: &[&str]| w.iter().map(|x| x.to_string()).collect::<Vec<String>>();
    if own.is_some_and(|r| r["kind"] == "never" || yes(&r["never_slowed"])) {
        return Err(format!("{name} has a rule for that already. Paceline lets it go in a moment."));
    }
    let (cmds, undo, now) = if let Some(r) = own {
        (vec![v(&["rules", "edit", exe, "--never-slowed", "yes"])], vec![with_note(own, v(&["rules", "edit", exe, "--never-slowed", "no"]))], as_rule(exe, own, Some(s(&r["priority"])).filter(|p| !p.is_empty()), true))
    } else {
        let mut r = as_rule(exe, None, None, true);
        r["kind"] = "never".into();
        (vec![v(&["rules", "never", exe])], vec![v(&["rules", "remove", exe])], r)
    };
    Ok(Plan { will: format!("{name} will never be slowed by Paceline from now on."), done: format!("{name} is never slowed from now on"), cmds, undo, now: Some(now) })
}
/// "Never slow" of a last action: a new rule, or why there is none to offer. Only for what Paceline does by itself and such a rule
/// ends as a whole. (With a rule of yours for it, for its name or a pattern, the new one would change what yours does.)
pub fn never_slow(a: &App, exe: &str) -> Result<Plan, String> {
    if let Some(r) = acts_on(a, exe).filter(|r| rests(a).is_none() && r["kind"] != "never" && !yes(&r["never_slowed"])) {
        return Err(format!("Your rule for {} counts here. Your rules can change it.", s(&r["name"])));
    }
    let p = plan(a, exe, super::super::orbit::NORMAL)?;
    if acts_on(a, exe).is_some() {
        return spare(exe, &super::super::orbit::short_name(exe), acts_on(a, exe));
    }
    if super::overview::open_now(a).iter().any(|r| r.exe.eq_ignore_ascii_case(exe) && !matches!(&*r.feature, "calm" | "restraint")) {
        return Err("Paceline did more than slow it, and takes all of it back by itself.".into());
    }
    Ok(p)
}
/// Who takes back a change that is in place and that "Never slow" does not end.
pub fn stays(a: &App, exe: &str, kind: super::super::blocks::Kind, feature: &str) -> String {
    if let Some((why, _)) = rests(a) {
        return why.into();
    }
    match feature {
        _ if kind == super::super::blocks::Kind::Paused => no_pause(exe),
        "rules" => "Your rule does this. Your rules can change it.".into(),
        "recording" => "It goes first while a recording runs. Paceline takes this back when the recording ends.".into(),
        "calm" | "restraint" => "It is in place now. Paceline takes it back by itself once there is room.".into(),
        _ => "Paceline does this for the game you play, and takes it back when the game closes.".into(),
    }
}
fn no_pause(exe: &str) -> String {
    format!("{} is paused now, and a rule does not end a pause. It runs again by itself once there is room.", super::super::orbit::short_name(exe))
}
/// A rule of yours gives it a low disk priority: which one.
pub fn low_disk(a: &App, exe: &str) -> Option<String> {
    let r = acts_on(a, exe).filter(|r| r["kind"] != "never")?;
    let what = names(&r["gets"]).into_iter().find(|g| g.contains("low disk priority"))?;
    Some(format!("Your rule for {} sets a {what}.", s(&r["name"])))
}
/// All of them, one after the other. One that fails takes back what went before it, so no half of a change stays.
fn run_all(run: fn(&[&str]) -> rules::Reply, cmds: &[Vec<String>], undo: &[Vec<String>]) -> Result<(), String> {
    let one = |c: &Vec<String>| run(&c.iter().map(|x| x.as_str()).collect::<Vec<_>>());
    for (i, c) in cmds.iter().enumerate() {
        let r = one(c);
        if !r.ok {
            if i > 0 {
                undo.iter().for_each(|u| drop(one(u)));
            }
            return Err(r.message());
        }
    }
    Ok(())
}
/// Off the window's thread; without a window (a test) at once.
fn do_it<T: Send + 'static>(a: &mut App, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
    if a.headless {
        let r = work();
        return done(a, r);
    }
    a.act("rules", work, done);
}
/// The rule as it is known here: shown at once, the list from paceline.exe follows.
fn put_rule(a: &mut App, exe: &str, row: Option<Value>) {
    if let Some(l) = a.d.rules.as_mut().and_then(|d| d["rules"].as_array_mut()) {
        l.retain(|r| !s(&r["name"]).eq_ignore_ascii_case(exe));
        l.extend(row);
    }
}
pub fn move_to(a: &mut App, exe: &str, ring: usize) {
    let p = match plan(a, exe, ring) {
        Ok(p) => p,
        Err(w) => return say(a, w),
    };
    carry_out(a, exe, p);
}
pub fn carry_out(a: &mut App, exe: &str, p: Plan) {
    if a.busy("rules") {
        return say(a, "The change before this one is still being saved.");
    }
    let (exe, was, run) = (exe.to_string(), rule_of(a, exe).cloned(), a.paceline);
    let (cmds, undo) = (p.cmds.clone(), p.undo.clone());
    a.l.back = None;
    do_it(a, move || run_all(run, &cmds, &undo), move |a, r| match r {
        Ok(()) => {
            put_rule(a, &exe, p.now.clone());
            a.l.sel.clear();
            a.l.said = None;
            a.l.back = Some(Back { exe, title: p.done, sub: if p.now.as_ref().is_some_and(|r| yes(&r["never_slowed"])) { "It is in Your rules now. You can take it back there." } else if p.now.is_some() { "It is in Your rules now." } else { "Its rule is gone from Your rules." }.into(), cmds: p.undo, was, now: p.now });
            data::lists_now();
        }
        Err(e) => say(a, format!("Not saved: {e}")),
    });
}
/// Undo after a pull: the rule is as it was before.
pub fn take_back(a: &mut App) {
    let Some(b) = a.l.back.take() else { return };
    let name = super::super::orbit::short_name(&b.exe);
    let set = |r: Option<&Value>| r.map(|r| (s(&r["priority"]).to_string(), s(&r["cpu_set"]).to_string(), yes(&r["never_slowed"])));
    let same = |x: Option<&Value>, y: Option<&Value>| set(x) == set(y);
    if !same(rule_of(a, &b.exe), b.now.as_ref()) {
        return say(a, format!("The rule for {name} was changed since, so it stays. Your rules shows it."));
    }
    let run = a.paceline;
    let (cmds, again) = (b.cmds.clone(), b.clone());
    do_it(a, move || run_all(run, &cmds, &[]), move |a, r| match r {
        Ok(()) => {
            put_rule(a, &b.exe, b.was);
            say(a, format!("Undone: {name} is as it was before."));
            data::lists_now();
        }
        Err(e) => {
            say(a, format!("Not undone: {e}"));
            a.l.back = Some(again);
        }
    });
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
