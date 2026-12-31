//! Your rules: the app's "Your rules" page, its row actions and the three goal switches. Every edit here builds a whole new config and
//! hands it to `ConfigStore::apply_owner` with `Source::User` (validate, diff, backup, write): the
//! same validated path hand edits, the MCP server and the rules ini import take, but never on
//! probation (the owner's own rule is never undone by a later p99 judgment). The engine picks the
//! new config up on its reload; a removed or changed rule is undone there (`engine::rules_to_undo`).
//! The day a rule was added lives in its note ("... on YYYY-MM-DD"), never in a new config key:
//! the previous version refuses unknown keys. The goals live in data/goals.json for the same reason.
use crate::collectors::Topology;
use crate::config::{name_matches, ApplyReport, Config, ConfigStore, GoalsCfg, Rule, Source};
use crate::safety::Action;
use crate::shadow::Entry;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// The note the rules ini import writes on a rule (import.rs): the app labels it "imported". A rule an
/// older version imported carries another "imported from ..." note and is labeled the same.
pub const IMPORT_NOTE: &str = "imported from rules ini";
/// The start of the note on a rule the app wrote.
pub const APP_NOTE: &str = "added in the app";
/// The start of the note on the app's "Never touch" rule.
pub const NEVER_NOTE: &str = "never touch";

pub fn app_note(day: &str) -> String {
    format!("{APP_NOTE} on {day}: always prioritize")
}
pub fn never_note(day: &str) -> String {
    format!("{NEVER_NOTE}, {APP_NOTE} on {day}")
}

/// The note of a rule the app wrote: the day, and what the rule does.
fn own_note(r: &Rule, day: &str) -> String {
    if is_never(r) {
        never_note(day)
    } else if r.priority.as_deref() == Some("high") && r.exclude_restraint && r.cpu_set.is_some() {
        app_note(day)
    } else {
        let g = gets(r).join(", ").to_lowercase();
        format!("{APP_NOTE} on {day}: {}", if g.is_empty() { "nothing set yet" } else { &g })
    }
}
/// The day in the note, when the note is the app's own and nobody wrote into it: it follows what the rule does.
fn own_day(r: &Rule) -> Option<String> {
    since(r).filter(|d| r.note == never_note(d) || r.note == app_note(d) || r.note == own_note(r, d))
}
/// The note of a rule as it was (the window's Undo).
pub fn set_note(c: &Config, raw: &str, note: &str) -> Result<Config, String> {
    let name = exe_name(raw)?;
    let mut n = c.clone();
    n.rules.iter_mut().find(|r| same(&r.name, &name)).ok_or(format!("no rule for {name}"))?.note = note.into();
    Ok(n)
}

/// The day a rule was added, from its note ("... on YYYY-MM-DD ..."); None for a hand-written rule.
pub fn since(r: &Rule) -> Option<String> {
    r.note.match_indices(" on ").find_map(|(i, _)| {
        let d = r.note.get(i + 4..i + 14)?;
        crate::util::parse_day(d).map(|_| d.to_string())
    })
}

/// A rule that only keeps its app out of every change: no action, never slowed (the app's "Never touch").
pub fn is_never(r: &Rule) -> bool {
    r.exclude_restraint && r.priority.is_none() && r.io_priority.is_none() && r.cpu_set.is_none() && r.power_plan.is_none() && r.action.is_none()
}

/// The cpu set an "Always prioritize" rule gets on this CPU: the performance cores on a CPU with
/// two kinds of cores (Intel hybrid), the cache CCD on an AMD X3D with more than one CCD (one
/// last-level cache per CCD), else all cores.
pub fn best_cpu_set(topo: &Topology, brand: &str) -> &'static str {
    let llcs: BTreeSet<u8> = topo.sets.iter().map(|s| s.llc).collect();
    if topo.hybrid() {
        "PCORE"
    } else if brand.to_ascii_uppercase().contains("X3D") && llcs.len() > 1 {
        "CACHE_CCD"
    } else {
        "ALL"
    }
}

/// The CPU's name (HKLM ProcessorNameString, read only), "" when it cannot be read.
pub fn cpu_brand() -> String {
    let out = crate::util::hidden("reg").args(["query", r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0", "/v", "ProcessorNameString"]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    text.lines().find_map(|l| l.split_once("REG_SZ").map(|(_, v)| v.trim().to_string())).unwrap_or_default()
}

/// An exe name as a rule name: trimmed, no folder, ".exe" added to a bare word.
pub fn exe_name(raw: &str) -> Result<String, String> {
    let t = raw.trim().trim_matches('"');
    let t = t.rsplit(['\\', '/']).next().unwrap_or(t).trim();
    if t.is_empty() {
        return Err("no app name given".into());
    }
    if t.chars().any(|c| c.is_control() || c == ',' || c == ':') {
        return Err(format!("'{t}' is not an app name"));
    }
    if !t.contains('.') && !t.contains('*') && !t.contains('?') {
        return Ok(format!("{t}.exe"));
    }
    Ok(t.to_string())
}

/// Unrelated app names: a pattern that matches two of them is not one app (or one family) but
/// nearly every app ("*", "*.exe", "*e*", "*.e*", "?*.exe").
const CANARIES: &[&str] = &["a.exe", "z.exe", "q7.exe", "svchost.exe", "chrome.exe", "notepad.exe", "explorer.exe", "code.exe", "discord.exe", "steam.exe", "lol.exe", "x.com"];

/// The app adds a rule for one app (or one family, like steam*.exe): a name that matches nearly
/// every app would put every process on High or out of every change, so it is refused.
fn one_app(name: &str) -> Result<(), String> {
    let core: String = name.chars().filter(|c| !matches!(c, '*' | '?' | '.')).collect();
    let hits = CANARIES.iter().filter(|c| name_matches(name, c)).count();
    if core.is_empty() || core.eq_ignore_ascii_case("exe") || hits >= 2 {
        return Err(format!("'{name}' matches nearly every app; name one app, like game.exe"));
    }
    Ok(())
}

/// Takes the rule of that name out, with the place it had, if there is one.
fn take(n: &mut Config, name: &str) -> Option<(usize, Rule)> {
    n.rules.iter().position(|r| same(&r.name, name)).map(|i| (i, n.rules.remove(i)))
}

fn is_pattern(name: &str) -> bool {
    name.contains('*') || name.contains('?')
}

/// Puts a rule the app wrote where it wins for its own app(s) without taking any other rule's:
/// before the first other rule that matches its name (a wildcard that would shadow it), and after
/// every exact-name rule its own pattern matches (it never shadows an app's own rule). Within that
/// room it keeps its old place; a new rule goes as early as it may. The engine uses the first rule
/// that matches, so an exact name always wins over a pattern, whatever order the edits came in.
///
/// A pattern goes before the first other rule that matches any app it names (a wildcard ahead of
/// it would take those apps, and the list would promise what the engine never does), and the
/// exact-name rules it matches that sit behind that point move up with it, in their order, so
/// they still come first.
fn put(n: &mut Config, r: Rule, old: Option<usize>) {
    if !is_pattern(&r.name) {
        let hi = n.rules.iter().position(|s| name_matches(&s.name, &r.name)).unwrap_or(n.rules.len());
        n.rules.insert(old.unwrap_or(0).min(hi), r);
        return;
    }
    let covered = |t: &Rule| !is_pattern(&t.name) && name_matches(&r.name, &t.name);
    let hi = n.rules.iter().position(|s| !covered(s) && overlap(&s.name, &r.name)).unwrap_or(n.rules.len());
    let mut moved = Vec::new();
    let mut i = hi;
    while i < n.rules.len() {
        if covered(&n.rules[i]) {
            moved.push(n.rules.remove(i));
        } else {
            i += 1;
        }
    }
    let lo = n.rules.iter().rposition(|t| covered(t)).map(|i| i + 1).unwrap_or(0);
    let at = old.unwrap_or(0).clamp(lo, hi);
    let k = moved.len();
    for (j, m) in moved.into_iter().enumerate() {
        n.rules.insert(at + j, m);
    }
    n.rules.insert(at + k, r);
}

/// Whether some exe name matches both names ('*' any run, '?' one character, ASCII case ignored).
fn overlap(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_lowercase().into_bytes(), b.to_ascii_lowercase().into_bytes());
    let (la, lb) = (a.len(), b.len());
    // f[i][j]: some name matches both a[i..] and b[j..]
    let mut f = vec![vec![false; lb + 1]; la + 1];
    for i in (0..=la).rev() {
        for j in (0..=lb).rev() {
            f[i][j] = if i == la && j == lb {
                true
            } else if i < la && a[i] == b'*' {
                f[i + 1][j] || (j < lb && f[i][j + 1])
            } else if j < lb && b[j] == b'*' {
                f[i][j + 1] || (i < la && f[i + 1][j])
            } else if i == la || j == lb {
                false
            } else {
                (a[i] == b'?' || b[j] == b'?' || a[i] == b[j]) && f[i + 1][j + 1]
            };
        }
    }
    f[0][0]
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// "Always prioritize": High priority, never slowed, the best cores for this CPU. An existing
/// rule of that name gets the same three; the name leaves the "Never touch" list. The rule goes
/// first (an existing one moves there), so no wildcard rule before it wins: the engine uses the
/// first rule that matches.
pub fn always(c: &Config, raw: &str, cpu: &str, today: &str) -> Result<Config, String> {
    let name = exe_name(raw)?;
    one_app(&name)?;
    let mut n = c.clone();
    n.exclusions.retain(|x| !same(x, &name));
    let (old, r) = match take(&mut n, &name) {
        Some((i, mut r)) => {
            if r.note.is_empty() || r.note.starts_with(NEVER_NOTE) || own_day(&r).is_some() {
                r.note = app_note(&since(&r).unwrap_or_else(|| today.to_string()));
            }
            r.priority = Some("high".into());
            r.exclude_restraint = true;
            r.cpu_set = Some(cpu.into());
            (Some(i), r)
        }
        None => (None, Rule { name, priority: Some("high".into()), cpu_set: Some(cpu.into()), exclude_restraint: true, note: app_note(today), ..Default::default() }),
    };
    put(&mut n, r, old);
    Ok(n)
}

/// "Never touch": a rule with no action, placed so no other rule (a wildcard's included) changes the
/// app, and never slowed. The engine undoes what an earlier rule left on it (`engine::rules_to_undo`).
/// It covers rules and calming; a learner trial on a game and the hold of the owner's own jobs are
/// their own switches, so the page says "no rule changes it", not "never touched".
pub fn never(c: &Config, raw: &str, today: &str) -> Result<Config, String> {
    let name = exe_name(raw)?;
    one_app(&name)?;
    let mut n = c.clone();
    let old = take(&mut n, &name);
    let name = old.as_ref().map(|r| r.1.name.clone()).unwrap_or(name);
    let day = old.as_ref().and_then(|r| since(&r.1)).unwrap_or_else(|| today.to_string());
    put(&mut n, Rule { name, exclude_restraint: true, note: never_note(&day), ..Default::default() }, old.map(|r| r.0));
    Ok(n)
}

/// "Remove rule": the rule of that name and its "Never touch" entry go.
pub fn remove(c: &Config, raw: &str) -> Result<Config, String> {
    let name = exe_name(raw)?;
    let mut n = c.clone();
    n.rules.retain(|r| !same(&r.name, &name));
    n.exclusions.retain(|x| !same(x, &name));
    if n == *c {
        return Err(format!("no rule for {name}"));
    }
    Ok(n)
}

/// Edit a rule: priority ("normal", "above_normal", "high"; "" = leave as Windows sets it),
/// cores ("" = leave the cores alone, else a role or LIST:), never slowed.
pub fn edit(c: &Config, raw: &str, priority: Option<&str>, cores: Option<&str>, never_slowed: Option<bool>) -> Result<Config, String> {
    let name = exe_name(raw)?;
    let mut n = c.clone();
    let (old, mut r) = take(&mut n, &name).ok_or(format!("no rule for {name}"))?;
    let day = own_day(&r);
    if let Some(p) = priority {
        r.priority = (!p.is_empty()).then(|| p.to_string());
    }
    if let Some(s) = cores {
        r.cpu_set = (!s.is_empty()).then(|| s.to_string());
    }
    if let Some(b) = never_slowed {
        r.exclude_restraint = b;
    }
    if let Some(d) = day {
        r.note = own_note(&r, &d);
    }
    // the edited rule wins for its app(s), never over another app's own rule
    put(&mut n, r, Some(old));
    Ok(n)
}

pub const GOALS: &[(&str, &str)] = &[("smooth", "Keep the app in front smooth"), ("cores", "Use cores efficiently"), ("prioritize", "Prioritize my games and listed apps")];

/// One of the three goal switches on or off: "smooth" is restraint.enabled in config.json, the
/// other two are in data/goals.json.
pub fn goal(c: &Config, g: &GoalsCfg, which: &str, on: bool) -> Result<(Config, GoalsCfg), String> {
    let (mut n, mut ng) = (c.clone(), g.clone());
    match which {
        "smooth" => n.restraint.enabled = on,
        "cores" => ng.efficient_cores = on,
        "prioritize" => ng.prioritize = on,
        x => return Err(format!("unknown goal '{x}' (smooth, cores, prioritize)")),
    }
    Ok((n, ng))
}

pub fn goal_on(c: &Config, g: &GoalsCfg, which: &str) -> bool {
    match which {
        "smooth" => c.restraint.enabled,
        "cores" => g.efficient_cores,
        _ => g.prioritize,
    }
}

/// Write the owner's edit (`base` -> `new`) through the one validated apply path, as the owner's edit (no
/// probation), and into every backup a rollback restores (`replay`), as one step (`ConfigStore::apply_owner_rebased`).
pub fn save(store: &mut ConfigStore, base: &Config, new: &Config) -> Result<ApplyReport, Vec<String>> {
    save_as(store, base, new, Source::User)
}
pub fn save_as(store: &mut ConfigStore, base: &Config, new: &Config, src: Source) -> Result<ApplyReport, Vec<String>> {
    store.apply_owner_rebased(new, src, &|b| replay(b, base, new))
}

/// The owner's edit (`before` -> `after`) brought into a backup `b`: what the owner set is set there too, whatever
/// `b` holds. Each rule whose content changed, or that now acts first where another did, is set to its new state
/// (or taken out when the owner removed it), placed as the app places it (`put`); the "Never touch" list entries
/// the owner added or removed, and "Keep the app in front smooth" (restraint.enabled), likewise. Rules the owner did
/// not touch stay as `b` has them, so a rollback still undoes the MCP apply or import that `b` is from. An edit of
/// a rule that apply created now lands too: the owner adopted it.
pub fn replay(b: &Config, before: &Config, after: &Config) -> Config {
    let mut n = b.clone();
    let lower = |c: &Config| c.rules.iter().map(|r| r.name.to_ascii_lowercase()).collect::<Vec<_>>();
    let (lb, la) = (lower(before), lower(after));
    let names: BTreeSet<String> = lb.iter().chain(la.iter()).cloned().collect();
    // first rule per name, as the engine sees it
    let index = |l: &[String]| {
        let mut m = std::collections::HashMap::new();
        for (i, k) in l.iter().enumerate() {
            m.entry(k.clone()).or_insert(i);
        }
        m
    };
    let (ib, ia) = (index(&lb), index(&la));
    let unchanged = |k: &String| match (ib.get(k), ia.get(k)) {
        (Some(&i), Some(&j)) => before.rules[i] == after.rules[j],
        _ => false,
    };
    // the rules both sides share keep their order: a first match can only move through a changed rule, and those get replayed below
    let kept = |l: &[String], m: &std::collections::HashMap<String, usize>| {
        l.iter().enumerate().filter(|(i, k)| m.get(*k) == Some(i) && unchanged(k)).map(|(_, k)| k.clone()).collect::<Vec<_>>()
    };
    let order_kept = kept(&lb, &ib) == kept(&la, &ia);
    let first = |c: &Config, name: &str| c.rules.iter().find(|r| name_matches(&r.name, name)).map(|r| r.name.to_ascii_lowercase());
    for k in names {
        let y = ia.get(&k).copied();
        if unchanged(&k) && (order_kept || first(before, &k) == first(after, &k)) {
            continue;
        }
        let old = take(&mut n, &k);
        if let Some(i) = y {
            put(&mut n, after.rules[i].clone(), old.map(|o| o.0).or(Some(i)));
        }
    }
    for x in &after.exclusions {
        if !before.exclusions.iter().any(|y| same(x, y)) && !n.exclusions.iter().any(|y| same(x, y)) {
            n.exclusions.push(x.clone());
        }
    }
    for x in &before.exclusions {
        if !after.exclusions.iter().any(|y| same(x, y)) {
            n.exclusions.retain(|y| !same(x, y));
        }
    }
    if before.restraint.enabled != after.restraint.enabled {
        n.restraint.enabled = after.restraint.enabled;
    }
    n
}

fn priority_words(p: &str) -> String {
    match p {
        "idle" => "Lowest priority".into(),
        "below_normal" => "Below normal priority".into(),
        "normal" => "Normal priority".into(),
        "above_normal" => "Above normal priority".into(),
        "high" => "High priority".into(),
        x => format!("{x} priority"),
    }
}

fn cores_words(s: &str) -> String {
    match s {
        "PCORE" => "fast cores".into(),
        "ECORE" => "efficiency cores".into(),
        "PCORE_PLUS_ECORE" => "fast cores plus some efficiency cores".into(),
        "CACHE_CCD" => "the cache cores".into(),
        "NO_SMT_SIBLING" => "one thread per core".into(),
        "ALL" => "all cores".into(),
        x => format!("cores {}", x.trim_start_matches("LIST:")),
    }
}

/// What a rule gives its app, in plain words.
pub fn gets(r: &Rule) -> Vec<String> {
    let mut g = Vec::new();
    if let Some(p) = &r.priority {
        g.push(priority_words(p));
    }
    if let Some(s) = &r.cpu_set {
        g.push(cores_words(s));
    }
    if r.exclude_restraint {
        g.push("never slowed".into());
    }
    if let Some(io) = &r.io_priority {
        g.push(format!("{} disk priority", io.replace('_', " ")));
    }
    if r.power_plan.as_deref() == Some("high_performance") {
        g.push("high performance power plan".into());
    }
    if r.action.is_some() {
        g.push("logged only".into());
    }
    g
}

pub fn origin(r: &Rule) -> &'static str {
    if r.note == IMPORT_NOTE || r.note.starts_with("imported from ") {
        "imported"
    } else if r.note.starts_with(APP_NOTE) || r.note.starts_with(NEVER_NOTE) {
        "app"
    } else {
        "hand"
    }
}

fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// The "Your rules" page data: each rule and "Never touch" entry as a plain row, the three goals
/// with what each did in the last hour (from the journal), this CPU's best cores and the running
/// process names (the picker).
pub fn list(c: &Config, gl: &GoalsCfg, journal: &[Entry], running: &[String], now: u64, best: &str, hybrid: bool) -> Value {
    let live: Vec<&Entry> = journal.iter().filter(|e| e.kind == "live").collect();
    let is_running = |pat: &str| running.iter().any(|p| name_matches(pat, p));
    let mut rows = Vec::new();
    for r in &c.rules {
        let why = format!("rule {}", r.name);
        let last = live.iter().filter(|e| e.reason == why).map(|e| e.ts).max();
        let always = r.priority.as_deref() == Some("high") && r.exclude_restraint;
        // (its name is on the Never touch list too: the engine passes the rule over, governor::acting_rule)
        let out = c.exclusions.iter().any(|x| name_matches(x, &r.name));
        let (kind, got) = if out || is_never(r) { ("never", vec!["no rule changes it".to_string(), "never slowed".into()]) } else { (if always { "always" } else { "custom" }, gets(r)) };
        rows.push(json!({
            "name": r.name, "kind": kind, "from": origin(r),
            "gets": got, "priority": r.priority, "cpu_set": r.cpu_set, "never_slowed": out || r.exclude_restraint, "note": r.note,
            "added": since(r), "last_applied": last, "running": is_running(&r.name),
        }));
    }
    for x in c.exclusions.iter().filter(|x| !c.rules.iter().any(|r| same(&r.name, x))) {
        rows.push(json!({
            "name": x, "kind": "never", "from": "list", "gets": ["never slowed"],
            "priority": null, "cpu_set": null, "never_slowed": true, "added": null, "last_applied": null, "running": is_running(x),
        }));
    }
    let hour: Vec<&&Entry> = live.iter().filter(|e| e.ts + 3600 >= now).collect();
    let apps = |f: &dyn Fn(&Entry) -> bool| hour.iter().filter(|e| f(e)).map(|e| (e.pid, e.created)).collect::<BTreeSet<_>>().len();
    let calmed = apps(&|e| e.feature == "restraint" && matches!(e.action, Action::Restrain(_)));
    let placed = apps(&|e| matches!(e.action, Action::CpuSets(_)));
    let ruled = apps(&|e| e.feature == "rules");
    let acting = c.rules.iter().filter(|r| !is_never(r)).count();
    let goals: Vec<Value> = GOALS
        .iter()
        .map(|(k, name)| {
            let on = goal_on(c, gl, k);
            let did = match (*k, on) {
                ("smooth", false) => "Off: busy background apps are not slowed.".to_string(),
                ("smooth", true) if calmed == 0 => "Nothing needed calming in the last hour.".into(),
                ("smooth", true) => format!("Calmed {} in the last hour, each undone when it settled or came to the front.", plural(calmed, "busy background app")),
                ("cores", false) => "Off: no app is moved between cores.".into(),
                ("cores", true) if placed == 0 && !hybrid => "This CPU has one kind of core: your prioritized apps get the cores their rule names.".into(),
                ("cores", true) if placed == 0 => "No app was moved between cores in the last hour.".into(),
                ("cores", true) => format!("Placed {} on the right cores in the last hour.", plural(placed, "app")),
                (_, false) => "Off: your rules do not act and none is in place.".into(),
                (_, true) if acting == 0 => "No rules yet. Add an app below or use Always prioritize on a process.".into(),
                (_, true) if ruled == 0 => format!("{} ready; none of their apps started in the last hour.", plural(acting, "rule")),
                (_, true) => format!("Applied your rules to {} in the last hour.", plural(ruled, "app")),
            };
            json!({"key": k, "name": name, "on": on, "did": did})
        })
        .collect();
    let mut names: Vec<String> = running.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>().into_iter().collect();
    // the picker offers only what a rule may name; protected and anti-cheat processes are listed apart, so a process
    // row shows why it has no rule actions instead of offering one the validator refuses
    names.retain(|n| !n.is_empty() && n.contains('.'));
    let (protected, names): (Vec<String>, Vec<String>) = names.into_iter().partition(|n| crate::safety::readonly_reason(n, &c.readonly).is_some());
    json!({"ts": now, "best_cpu_set": best, "best_cores": cores_words(best), "hybrid": hybrid, "rules": rows, "goals": goals, "running": names, "protected": protected})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collectors::CpuSet;
    use crate::config::validate;

    fn topo(hybrid: bool, llcs: &[u8]) -> Topology {
        let mut sets = Vec::new();
        for (i, l) in llcs.iter().enumerate() {
            sets.push(CpuSet { id: 256 + i as u32, group: 0, logical: i as u8, core: i as u8, llc: *l, numa: 0, efficiency: if hybrid && i % 2 == 1 { 0 } else { 1 }, parked: false, allocated: false });
        }
        Topology { sets }
    }

    #[test]
    fn a_pattern_is_never_behind_a_wildcard_that_takes_its_apps() {
        assert!(overlap("mygame*.exe", "*game*.exe") && overlap("*.exe", "a?c.exe") && !overlap("mygame*.exe", "steam*.exe") && !overlap("a?.exe", "abc.exe"));
        // an imported "*game*.exe" ahead of the exact "mygame.exe" it shadows; the owner adds "mygame*.exe"
        let rule = |n: &str, p: &str| Rule { name: n.into(), priority: Some(p.into()), ..Default::default() };
        let base = Config { rules: vec![rule("*game*.exe", "normal"), rule("mygame.exe", "high"), rule("steam*.exe", "idle")], ..Default::default() };
        let a = always(&base, "mygame*.exe", "ALL", "2026-12-21").unwrap();
        let names: Vec<_> = a.rules.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["mygame.exe", "mygame*.exe", "*game*.exe", "steam*.exe"]);
        let first = |exe: &str| a.rules.iter().find(|r| name_matches(&r.name, exe)).map(|r| r.name.as_str());
        assert_eq!(first("mygame2.exe"), Some("mygame*.exe"), "the list's promise is what the engine does");
        assert_eq!(first("mygame.exe"), Some("mygame.exe"), "the exact rule still wins for its app");
        assert_eq!(first("othergame.exe"), Some("*game*.exe"));
    }

    /// `overlap` against brute force: every pair of short patterns over {a, b, *, ?}, every name over {a, b, c} up to
    /// the length two patterns can need.
    #[test]
    fn overlap_is_exactly_some_name_matches_both() {
        let alpha = [b'a', b'b', b'*', b'?'];
        let mut pats = vec![String::new()];
        for len in 1..=4 {
            let mut v = vec![String::new()];
            for _ in 0..len {
                v = v.iter().flat_map(|s| alpha.iter().map(move |c| format!("{s}{}", *c as char))).collect();
            }
            pats.extend(v);
        }
        let mut names = vec![String::new()];
        let mut layer = vec![String::new()];
        for _ in 0..8 {
            layer = layer.iter().flat_map(|s| ["a", "b", "c"].iter().map(move |c| format!("{s}{c}"))).collect();
            names.extend(layer.iter().cloned());
        }
        let hits: Vec<Vec<bool>> = pats.iter().map(|p| names.iter().map(|n| name_matches(p, n)).collect()).collect();
        for (i, a) in pats.iter().enumerate() {
            for (j, b) in pats.iter().enumerate().skip(i) {
                let brute = hits[i].iter().zip(&hits[j]).any(|(x, y)| *x && *y);
                assert_eq!(overlap(a, b), brute, "{a:?} vs {b:?}");
                assert_eq!(overlap(b, a), brute, "{b:?} vs {a:?}");
            }
        }
        assert!(overlap("MyGame*.EXE", "*game*.exe"), "case ignored");
    }

    #[test]
    fn best_cores_per_cpu_kind() {
        assert_eq!(best_cpu_set(&topo(true, &[0, 0, 0, 0]), "13th Gen Intel(R) Core(TM) i7-13700H"), "PCORE");
        assert_eq!(best_cpu_set(&topo(false, &[0, 0, 1, 1]), "AMD Ryzen 9 7950X3D 16-Core Processor"), "CACHE_CCD");
        assert_eq!(best_cpu_set(&topo(false, &[0, 0, 0, 0]), "AMD Ryzen 7 7800X3D 8-Core Processor"), "ALL", "one CCD: every core has the cache");
        assert_eq!(best_cpu_set(&topo(false, &[0, 0, 1, 1]), "AMD Ryzen 9 7950X 16-Core Processor"), "ALL", "no X3D: no cache CCD");
    }

    #[test]
    fn always_never_remove_round_trip_and_validate() {
        let base = Config { rules: vec![Rule { name: "*.exe".into(), priority: Some("normal".into()), ..Default::default() }], exclusions: vec!["Game.exe".into()], ..Default::default() };
        let a = always(&base, r"C:\Games\Game.exe", "PCORE", "2026-12-21").unwrap();
        assert!(validate(&a).is_empty(), "{:?}", validate(&a));
        assert_eq!(a.rules[0].name, "Game.exe", "new rule first, before the wildcard");
        assert_eq!(a.rules[0].priority.as_deref(), Some("high"));
        assert_eq!(a.rules[0].cpu_set.as_deref(), Some("PCORE"));
        assert!(a.rules[0].exclude_restraint && a.exclusions.is_empty(), "leaves the Never touch list");
        assert_eq!(since(&a.rules[0]).as_deref(), Some("2026-12-21"));
        assert_eq!(crate::governor::match_rule(&a.rules, "game.exe").unwrap().name, "Game.exe");
        let again = always(&a, "game", "PCORE", "2026-12-22").unwrap();
        assert_eq!(again.rules.len(), 2, "no duplicate");
        assert_eq!(since(&again.rules[0]).as_deref(), Some("2026-12-21"), "keeps its day");
        // an existing exact rule behind a wildcard moves first, so the wildcard cannot shadow it
        let shadowed = Config {
            rules: vec![Rule { name: "gam*.exe".into(), priority: Some("below_normal".into()), ..Default::default() }, Rule { name: "game.exe".into(), priority: Some("above_normal".into()), note: "mine".into(), ..Default::default() }],
            ..Default::default()
        };
        let s = always(&shadowed, "game.exe", "ALL", "2026-12-21").unwrap();
        let m = crate::governor::match_rule(&s.rules, "game.exe").unwrap();
        assert_eq!((m.name.as_str(), m.priority.as_deref(), m.note.as_str()), ("game.exe", Some("high"), "mine"), "the hand note stays");
        let s = edit(&shadowed, "game.exe", Some("high"), None, None).unwrap();
        assert_eq!(crate::governor::match_rule(&s.rules, "game.exe").unwrap().priority.as_deref(), Some("high"), "an edit goes first too");
        // Never touch: a first rule with no action, so the wildcard no longer acts on it
        let n = never(&shadowed, "game.exe", "2026-12-21").unwrap();
        assert!(validate(&n).is_empty(), "{:?}", validate(&n));
        let m = crate::governor::match_rule(&n.rules, "game.exe").unwrap();
        assert!(is_never(m) && crate::governor::rule_actions(m, &topo(false, &[0])).0.is_empty());
        assert_eq!(origin(m), "app");
        let n = never(&a, "game.exe", "2026-12-21").unwrap();
        assert!(is_never(&n.rules[0]) && n.rules.len() == 2);
        let back = always(&n, "game.exe", "PCORE", "2026-12-23").unwrap();
        assert!(back.rules[0].note.starts_with(APP_NOTE) && since(&back.rules[0]).as_deref() == Some("2026-12-21"));
        let r = remove(&n, "GAME.EXE").unwrap();
        assert!(r.exclusions.is_empty() && r.rules.len() == 1);
        assert!(remove(&r, "game.exe").is_err());
        let e = edit(&a, "game.exe", Some("above_normal"), Some(""), Some(false)).unwrap();
        assert_eq!(e.rules[0].priority.as_deref(), Some("above_normal"));
        assert!(e.rules[0].cpu_set.is_none() && !e.rules[0].exclude_restraint);
        // a name that matches every app is refused
        for star in ["*", "*.exe", "*.*", "?*.EXE", "*.**"] {
            assert!(always(&base, star, "ALL", "2026-12-21").is_err(), "{star}");
            assert!(never(&base, star, "2026-12-21").is_err(), "{star}");
        }
        for broad in ["*e*", "*.e*", "*x*", "?*", "*.EXE", "*?.exe"] {
            assert!(always(&base, broad, "ALL", "2026-12-21").is_err(), "{broad}");
        }
        assert!(always(&base, "steam*.exe", "ALL", "2026-12-21").is_ok());
        assert!(always(&base, "*game*.exe", "ALL", "2026-12-21").is_ok());
        // an edit (or always / never) of a pattern never goes ahead of an app's own rule
        let owned = Config {
            rules: vec![Rule { name: "mygame.exe".into(), priority: Some("high".into()), exclude_restraint: true, ..Default::default() }, Rule { name: "*game*.exe".into(), priority: Some("normal".into()), ..Default::default() }],
            ..Default::default()
        };
        let first = |c: &Config, exe: &str| crate::governor::match_rule(&c.rules, exe).map(|r| r.name.clone()).unwrap_or_default();
        for c in [
            edit(&owned, "*game*.exe", Some("below_normal"), Some(""), Some(false)).unwrap(),
            always(&owned, "*game*.exe", "ALL", "2026-12-21").unwrap(),
            never(&owned, "*game*.exe", "2026-12-21").unwrap(),
        ] {
            assert!(validate(&c).is_empty());
            assert_eq!(first(&c, "mygame.exe"), "mygame.exe", "{:?}", c.rules.iter().map(|r| &r.name).collect::<Vec<_>>());
            assert_eq!(first(&c, "othergame.exe"), "*game*.exe");
        }
        // a pattern rule the owner added before an exact one: the exact one still wins for its app
        let p = always(&Config::default(), "*game*.exe", "ALL", "2026-12-21").unwrap();
        let p = always(&p, "mygame.exe", "PCORE", "2026-12-21").unwrap();
        let p = edit(&p, "*game*.exe", Some("above_normal"), None, None).unwrap();
        assert_eq!((first(&p, "mygame.exe"), first(&p, "xgame.exe")), ("mygame.exe".into(), "*game*.exe".into()));
        // an edit that needs no move keeps the rule's place
        let three = Config { rules: vec![Rule { name: "a1.exe".into(), priority: Some("high".into()), ..Default::default() }, Rule { name: "b2.exe".into(), priority: Some("high".into()), ..Default::default() }], ..Default::default() };
        let e2 = edit(&three, "b2.exe", Some("normal"), None, None).unwrap();
        assert_eq!(e2.rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["a1.exe", "b2.exe"]);
        // a protected or anti-cheat name is refused by the shared validator
        assert!(!validate(&always(&base, "lsass.exe", "ALL", "2026-12-21").unwrap()).is_empty());
        assert!(exe_name("  ").is_err());
    }

    /// The app's own note follows what the rule does, with its day; a note of the owner or of an import stays; `set_note`
    /// gives back any note exactly.
    #[test]
    fn a_note_says_what_its_rule_does() {
        let note = |c: &Config| c.rules[0].note.clone();
        let n = never(&Config::default(), "a.exe", "2026-12-21").unwrap();
        let slow = edit(&n, "a.exe", Some("below_normal"), None, Some(false)).unwrap();
        assert_eq!(note(&slow), "added in the app on 2026-12-21: below normal priority");
        assert!(origin(&slow.rules[0]) == "app" && since(&slow.rules[0]).as_deref() == Some("2026-12-21"));
        assert_eq!(note(&edit(&slow, "a.exe", Some(""), None, Some(true)).unwrap()), note(&n));
        assert_eq!(note(&always(&slow, "a.exe", "ALL", "2026-12-30").unwrap()), app_note("2026-12-21"));
        let a = always(&Config::default(), "a.exe", "ALL", "2026-12-21").unwrap();
        assert_eq!(note(&edit(&a, "a.exe", Some("normal"), None, None).unwrap()), "added in the app on 2026-12-21: normal priority, all cores, never slowed");
        for own in ["mine", "imported from rules ini on 2026-12-21", "never touch, added in the app on 2026-12-21, for the kids", ""] {
            let c = set_note(&n, "A.exe", own).unwrap();
            assert_eq!(note(&edit(&c, "a.exe", Some("below_normal"), None, Some(false)).unwrap()), own);
        }
        // taken away and put back by Undo on another day
        let back = edit(&never(&remove(&slow, "a.exe").unwrap(), "a.exe", "2026-12-31").unwrap(), "a.exe", Some("below_normal"), None, Some(false)).unwrap();
        assert!(back != slow && set_note(&back, "a.exe", &note(&slow)).unwrap() == slow);
        assert!(set_note(&back, "b.exe", "x").is_err());
    }
    /// A rule whose program is on the Never touch list too: the engine passes it over, so the list calls it that.
    #[test]
    fn a_rule_the_engine_passes_over_is_listed_so() {
        let c = Config { rules: vec![Rule { name: "tool1.exe".into(), priority: Some("below_normal".into()), note: "mine".into(), ..Default::default() }], exclusions: vec!["tool*.exe".into()], ..Default::default() };
        assert!(crate::governor::acting_rule(&c, "tool1.exe").is_none());
        let v = list(&c, &GoalsCfg::default(), &[], &[], 1, "ALL", false);
        assert_eq!((v["rules"][0]["kind"].as_str(), v["rules"][0]["never_slowed"].as_bool(), v["rules"][0]["note"].as_str()), (Some("never"), Some(true), Some("mine")));
    }

    #[test]
    fn goals_switch_the_three_parts() {
        let (c, g) = (Config::default(), GoalsCfg::default());
        assert!(GOALS.iter().all(|(k, _)| goal_on(&c, &g, k)), "the three goals default on");
        let (c1, g1) = goal(&c, &g, "smooth", false).unwrap();
        let (c2, g2) = goal(&c1, &g1, "cores", false).unwrap();
        let (c3, g3) = goal(&c2, &g2, "prioritize", false).unwrap();
        assert!(!c3.restraint.enabled && !g3.efficient_cores && !g3.prioritize);
        assert_eq!(c3.rules, c.rules);
        assert!(goal(&c, &g, "x", true).is_err());
        // the goals file: missing = default, round trip, never a config.json key
        let d = crate::util::test_dir("goalsfile");
        assert_eq!(GoalsCfg::load(&d), GoalsCfg::default());
        g3.save(&d).unwrap();
        assert_eq!(GoalsCfg::load(&d), g3);
        assert!(!serde_json::to_string(&c3).unwrap().contains("efficient_cores"));
    }

    #[test]
    fn list_rows_and_last_hour() {
        let c = always(&Config::default(), "game.exe", "PCORE", "2026-12-21").unwrap();
        let mut c = never(&c, "obs64.exe", "2026-12-20").unwrap();
        c.exclusions.push("obs64.exe".into());
        c.rules.push(Rule { name: "imported.exe".into(), priority: Some("above_normal".into()), note: IMPORT_NOTE.into(), ..Default::default() });
        let e = |ts: u64, feature: &str, pid: u32, action: Action, reason: &str| Entry { id: ts, ts, kind: "live".into(), feature: feature.into(), pid, exe: "game.exe".into(), action, reason: reason.into(), before: String::new(), undo_of: None, created: pid as u64 };
        let j = vec![
            e(9_000, "rules", 7, Action::Priority(crate::safety::Priority::High), "rule game.exe"),
            e(9_500, "rules", 7, Action::CpuSets(vec![256]), "rule game.exe"),
            e(9_600, "restraint", 9, Action::Restrain(crate::safety::Restraint::Light), "busy"),
            e(1_000, "restraint", 8, Action::Restrain(crate::safety::Restraint::Light), "old"),
        ];
        let v = list(&c, &GoalsCfg::default(), &j, &["game.exe".into(), "explorer.exe".into()], 10_000, "PCORE", true);
        let rows = v["rules"].as_array().unwrap();
        let g = rows.iter().find(|r| r["name"] == "game.exe").unwrap();
        assert_eq!(g["kind"], "always");
        assert_eq!(g["from"], "app");
        assert_eq!(g["gets"], json!(["High priority", "fast cores", "never slowed"]));
        assert_eq!(g["last_applied"], 9_500);
        assert_eq!(g["running"], true);
        assert_eq!(rows.iter().find(|r| r["name"] == "imported.exe").unwrap()["from"], "imported");
        let obs: Vec<&Value> = rows.iter().filter(|r| r["name"] == "obs64.exe").collect();
        assert_eq!(obs.len(), 1, "a Never touch rule and its old list entry are one row");
        assert_eq!((obs[0]["kind"].as_str(), obs[0]["from"].as_str(), obs[0]["added"].as_str()), (Some("never"), Some("app"), Some("2026-12-20")));
        assert_eq!(g["added"], "2026-12-21");
        let goals = v["goals"].as_array().unwrap();
        assert_eq!(goals[0]["did"], "Calmed 1 busy background app in the last hour, each undone when it settled or came to the front.");
        assert_eq!(goals[1]["did"], "Placed 1 app on the right cores in the last hour.");
        assert_eq!(goals[2]["did"], "Applied your rules to 1 app in the last hour.");
        assert_eq!(v["running"], json!(["explorer.exe", "game.exe"]));
        let v = list(&c, &GoalsCfg::default(), &j, &["lsass.exe".into(), "game.exe".into()], 10_000, "PCORE", true);
        assert_eq!(v["running"], json!(["game.exe"]), "the picker never offers a protected process");
        assert_eq!(v["protected"], json!(["lsass.exe"]));
    }
}