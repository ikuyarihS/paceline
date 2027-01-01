//! What the tiles of the Overview open (around.rs): what Paceline is doing, what is affected, what needs the owner. A status
//! card with four counts, "Did your PC choke today?", the restart of Explorer, what is paused, Needs your action and Needs your attention, a tile per part and plugin, what is
//! changed now, the last day's changes and undos, and Paceline's own cost. Data: the engine's status while it answers, and
//! the files on disk always, so the page says what is true while Paceline is off. The load card is busy.rs.
use super::super::charts::*;
use super::super::history::{total, JRow};
use super::*;
use crate::base::{f, s};
use crate::plugins::{all, is_on};
use paceline::pressure::past as was;
use std::sync::Arc;

type Do = Box<dyn Fn(&mut App)>;
pub struct Item {
    title: String,
    detail: String,
    button: Option<(String, Do)>,
    primary: bool,
    /// a second, smaller thing to do
    also: Option<(String, Do)>,
    /// what it is about, for its dismiss x (app.json "dismissed"): a new cause has a new key and shows again
    key: Option<String>,
}
impl Item {
    fn new(title: impl Into<String>, detail: impl Into<String>, button: &str, act: impl Fn(&mut App) + 'static) -> Item {
        Item { title: title.into(), detail: detail.into(), button: (!button.is_empty()).then(|| (button.to_string(), Box::new(act) as Do)), primary: false, also: None, key: None }
    }
    fn first(mut self) -> Item {
        self.primary = true;
        self
    }
    fn also(mut self, words: &str, act: impl Fn(&mut App) + 'static) -> Item {
        self.also = Some((words.to_string(), Box::new(act)));
        self
    }
    fn key(mut self, k: impl Into<String>) -> Item {
        self.key = Some(k.into());
        self
    }
}
const DAY_KINDS: [&str; 4] = ["live", "undo", "failed", "unrestorable"];

fn open_config(_: &mut App) {
    crate::hub::tell(crate::hub::WM_SETTINGS);
}
pub fn anti_cheat(st: &Value) -> Vec<String> {
    names(&st["kernel_anti_cheat"])
}
/// Changes in place now; with no engine a pause made by handle is over, though its row is closed only at the next start.
pub fn open_now(a: &App) -> Vec<Arc<JRow>> {
    a.d.ov.open.iter().filter(|r| a.d.up || !r.by_handle).cloned().collect()
}

/// Nothing is known to be changed, and that is not an answer: the log is not read, or the engine says that it changed something
/// that the log read here does not have yet.
fn unsure(a: &App, open: usize) -> bool {
    let st = status(a);
    open == 0 && (a.d.ov.unread || f(&st["choke"]["held"]) > 0.0 || !paused_groups(st).is_empty())
}
/// What a run before this one left changed, while none runs: nothing says then that nothing is changed.
pub fn left(a: &App) -> Option<String> {
    match groups(&open_now(a)).len() {
        0 if a.d.ov.unread => Some("Reading what is still changed.".into()),
        0 => None,
        n => Some(format!("{} still changed from the last run.", count2(n, "app is", "apps are"))),
    }
}

// ---------- the status card ----------

pub fn hero(a: &App, acts: &[Item], notes: &[Item]) -> Node {
    let (d, st) = (&a.d, status(a));
    let modes = &st["modes"];
    let live = modes.as_object().is_some_and(|m| m.values().any(|v| v == "live"));
    let (role, title) = if !d.on {
        (C::Ctrl, if d.up { "Paceline is turning off" } else { "Paceline is off: nothing is being changed" })
    } else if !d.up {
        if d.tried { (C::Bad, "Paceline is on, but its engine is not running") } else { (C::Warn, "Asking Paceline for its data") }
    } else if modes.is_null() {
        (C::Warn, "Paceline is starting")
    } else if live {
        (C::Acc, "Paceline is on and acting")
    } else {
        (C::Pc, "Paceline is on, watching only: nothing is changed")
    };
    let sub = if d.on && d.up && !modes.is_null() {
        let parts = parts_now(modes);
        let n = parts.iter().filter(|k| modes[**k] == "live" && !(**k == "learner" && yes(&st["learning_off"]))).count();
        let mut t = match n {
            n if n == parts.len() => format!("All {n} parts acting."),
            0 => "Every part is watching only.".into(),
            n => format!("{n} of {} parts acting, the rest watching only.", parts.len()),
        };
        t += &format!(" Game in front: {}. App in front: {}.", or(&st["game"], "none"), or(&st["foreground"], "-"));
        let ac = anti_cheat(st);
        if !ac.is_empty() {
            t += &format!(" Anti-cheat running ({}): games are left untouched.", ac.join(", "));
        }
        if let Some(b) = d.bus.as_ref().filter(|_| plugins::runs(a, "fans")).map(|b| &b["signals"]["fans.control"]["value"]).filter(|v| v.is_object()) {
            if let Some((_, w)) = plugins::signal("fans.control", b) {
                let mut c = w.chars();
                t += &format!(" Fan speed set by {}{}", c.next().map(|x| x.to_lowercase().to_string()).unwrap_or_default(), c.as_str());
            }
        }
        t
    } else if !d.on {
        "Every change Paceline made is undone when it turns off. It stays in the tray and keeps this page up to date.".into()
    } else if !d.up {
        "No live data: what shows below comes from what Paceline saved on disk.".into()
    } else {
        "The first sample arrives within a few seconds.".into()
    };
    let open = open_now(a);
    // calmed apps are changed as a whole, all their processes together
    let apps = groups(&open).len();
    let since = a.time() - 86400.0;
    let day = |k: &str| total(a.d.ov.since(since).iter().filter(|r| &*r.kind == k));
    let kpi = |n: usize, label: &str, role: C, sub: String| {
        col(vec![text(n.to_string(), XL, role).strong().tab(), text(label, SM, C::T1).strong(), text(sub, XS, C::T2)]).bg(C::S2).rad(8.0).pad(SP3, SP3, SP3, SP3)
    };
    // the log is still being read: a 0 would say that nothing was done
    let waits = |label: &str| col(vec![text("...", XL, C::T2).strong(), text(label, SM, C::T1).strong(), text("reading what was done", XS, C::T2)]).bg(C::S2).rad(8.0).pad(SP3, SP3, SP3, SP3).name(format!("{label}: reading what was done"));
    let first = |i: &[Item], none: &str| i.first().map_or(none.to_string(), |x| x.title.clone());
    let cur = &st["choke"]["now"];
    let k = tiles(150.0, SP3, vec![
        if unsure(a, open.len()) { waits("Changes in place now") } else { kpi(open.len(), "Changes in place now", if open.is_empty() { C::T1 } else { C::Acc }, if open.is_empty() { "nothing changed right now".into() } else { format!("on {}", count(apps, "app")) }) },
        kpi(acts.len(), "Need your action", if acts.is_empty() { C::T1 } else { C::Warn }, first(acts, "nothing to do")),
        kpi(notes.len(), "Need your attention", C::T1, first(notes, "all clear")),
        // how often it stepped in, not how many processes that took: one slow-down of a browser is a hundred changes
        match (num(&status(a)["choke"]["today"]["acted"]), num(&status(a)["choke"]["today"]["times"]).unwrap_or(0.0) as usize) {
            (Some(n), full) => {
                // (the one that runs is one, whatever was counted)
                let full = full.max(cur.is_object() as usize);
                let games = num(&status(a)["choke"]["today"]["games"]).unwrap_or(0.0) as usize;
                let choked = match full {
                    0 => "nothing choked your PC".into(),
                    1 => "your PC choked once".into(),
                    n => format!("your PC choked {n} times"),
                };
                let played = match games {
                    0 => String::new(),
                    1 => ", a game ran once".into(),
                    n => format!(", a game ran {n} times"),
                };
                let still = if cur.is_object() && around::Pressing::now(a).any() { format!(", and still does since {}", hm(ts(cur))) } else { String::new() };
                kpi(n as usize + games, "Times it acted today", C::T1, choked + &still + &played)
            }
            _ => kpi(day("live"), "Changes in the last 24 h", C::T1, format!("{} undone", day("undo"))),
        },
    ]);
    let mut v = vec![row(SP3, vec![dot(role, 12.0).mid(), text(title, LG, C::T1).strong().head(1).live().star()]).bot(SP1), text(sub, SM, C::T2)];
    if !a.l.ov_say.is_empty() {
        v.push(text(a.l.ov_say.clone(), SM, C::T1).live().top(SP2));
    }
    v.push(k.top(SP3));
    card("", v)
}

// ---------- what needs the owner ----------

/// The changes only the owner can put back (`Enforcer::needs_owner`), a program once: what is wrong, and in one line what to
/// do. No button: Paceline was refused, so no button of its own could do it.
pub fn stuck(st: &Value) -> Vec<(String, String)> {
    stuck_and_many(st).0
}
/// The same, and whether the first line is about several programs.
fn stuck_and_many(st: &Value) -> (Vec<(String, String)>, bool) {
    // (program, its line) of the settings; each of the others is a line of its own
    let (mut slow, mut v): (Vec<(String, String)>, Vec<(String, String)>) = (vec![], vec![]);
    for o in list(&st["could_not_undo"]) {
        let (exe, fix) = (or(&o["exe"], "-").to_string(), s(&o["fix"]));
        let mut c = fix.chars();
        let line = c.next().map(|x| x.to_uppercase().to_string()).unwrap_or_default() + c.as_str() + ".";
        let other = if o["action"] == "suspend" { Some(format!("{exe} is still paused")) } else if o["action"].get("power_plan").is_some() { Some("The power plan is still changed".into()) } else { None };
        match (other, slow.iter_mut().find(|x| x.0.eq_ignore_ascii_case(&exe))) {
            (Some(t), _) => {
                if !v.iter().any(|x| x.0 == t) {
                    v.push((t, line));
                }
            }
            (None, Some(x)) => {
                if x.1 != line {
                    x.1 = format!("Restart {exe}: that resets all of it.");
                }
            }
            (None, None) => slow.push((exe, line)),
        }
    }
    let many = slow.len() > 1;
    if many {
        let names: Vec<&str> = slow.iter().map(|x| x.0.as_str()).collect();
        v.insert(0, (format!("{} still run with changed settings", count(slow.len(), "program")), format!("Restart them to reset them: {}.", names.join(", "))));
    } else if let Some((exe, line)) = slow.pop() {
        v.insert(0, (format!("{exe} still runs with changed settings"), line));
    }
    (v, many)
}
/// The cards of it: (title, text).
fn stuck_cards(st: &Value) -> Vec<(String, String)> {
    let (v, many) = stuck_and_many(st);
    v.into_iter().enumerate().map(|(i, (t, w))| (t, format!("Paceline cannot set {} back. {w}", if many && i == 0 { "them" } else { "it" }))).collect()
}
/// Only the owner can do these.
pub fn actions(a: &App) -> Vec<Item> {
    let (d, st) = (&a.d, status(a));
    let mut v = Vec::new();
    if !d.on {
        v.push(Item::new("Paceline is off", "Paceline watches and changes nothing until you turn it on.", "Turn Paceline on", |a| set_paceline(a, true)).first());
    } else if d.tried && !d.up {
        v.push(if let Some(o) = &d.other { Item::new("Another Paceline runs on this PC", format!("This one shares its port with {}, so it shows no data. Turn that one off, then start this one.", engine::other_words(o)), "Start Paceline", |a| set_paceline(a, true)) } else { Item::new("Paceline is on, but its engine is not running", "Paceline watches and changes nothing until it starts.", "Start Paceline", |a| set_paceline(a, true)) }.first());
    }
    // (without an engine nobody knows what still runs changed: the items above start one, and it settles or tries again)
    v.extend(stuck_cards(st).into_iter().map(|(t, w)| Item::new(t, w, "", |_| {})));
    if d.boot == Some(false) {
        v.push(Item::new("Start with Windows is off", "Paceline does not start when you sign in, so nothing is watched until you open it.", "Turn on Start with Windows", |a| set_boot(a, true)));
    }
    for p in all().into_iter().filter(|p| !p.is_engine()) {
        if d.bus.is_some() && is_on(&p) && !plugins::live(a, &p.name) {
            // the tray program starts it again by itself, after a wait that grows; a look now ends the wait
            v.push(Item::new(format!("{} is not responding", p.title), "It is switched on but has sent nothing for a while. Paceline starts it again by itself.", "Open Plugins", |a| a.show_page(PLUGINS)));
        }
    }
    let u = &d.upd;
    if u.is_ready() {
        let waits = u.waits();
        v.push(Item::new(if u.state == "waiting_jobs" { format!("Update {} waits until your paused jobs go on", u.version) } else if u.state == "game_closed" { format!("Update {} follows as soon as your paused programs run again", u.version) } else if waits { format!("Update {} waits until your game closes", u.version) } else { format!("Update {} is ready", u.version) }, "Downloaded and checked. It installs on Restart to update, or by itself the next time Paceline starts.", if waits { "" } else { "Restart to update" }, |a| ask_update(a, "apply")));
    }
    let p = &st["promotion"];
    if st["modes"]["restraint"] == "shadow" && p.is_object() && !yes(&p["auto"]) && !yes(&p["forced_live"]) {
        v.push(Item::new("Background calming is watching only", "It is turned off in the settings file (enforce), so it only logs which apps it would slow (watch mode, nothing done).", "Open the settings file", open_config));
    }
    v
}
/// Only what can be acted on; each is worked out from its cause at every look, so it clears when the cause is gone.
pub fn notes(a: &App) -> Vec<Item> {
    let (d, st, now) = (&a.d, status(a), a.time());
    let mut v = Vec::new();
    if yes(&st["over_budget"]) {
        v.push(Item::new("Paceline is over its own budget now", "It already samples less often to get back under.", "See what Paceline costs", |a| a.show_page(DETAILS)).key("budget"));
    }
    // the game hold paused your jobs for a program that is not a game: mark it Never a game (gone once marked)
    let bare = |x: &str| x.to_lowercase().trim_end_matches(".exe").to_string();
    let never: Vec<String> = d.games.as_ref().map(|g| names(&g["never"]).iter().map(|x| bare(x)).collect()).unwrap_or_default();
    for x in d.ov.sessions.iter().filter(|x| x.b >= now - 86400.0) {
        let held = d.ov.rows.iter().any(|r| &*r.feature == "hold" && &*r.kind == "live" && r.ts >= x.a && r.ts <= x.b);
        let Some(exe) = x.ours.iter().find(|e| !never.contains(&bare(e))).filter(|_| held).cloned() else { continue };
        let e = exe.clone();
        v.push(Item::new(format!("Your jobs were paused for {exe}"), format!("{}, {}: Paceline took {exe} as a game. If it is not one, mark it so and it never pauses your jobs again.", day_hm(x.a), dur(x.b - x.a)), &format!("{exe} is not a game"), move |a| rules::game_act(a, &e, "never")).key(format!("session:{exe}:{}", x.a as i64)));
    }
    let open = open_now(a);
    if d.tried && !d.up && d.on && !open.is_empty() {
        v.push(Item::new(format!("{} from the last run still in place", count(open.len(), "change")), "Paceline's engine stopped before it undid them. It undoes them as soon as it runs.", "Start Paceline", |a| set_paceline(a, true)).key("open-from-last-run"));
    }
    // the memory rule: a job shell that keeps growing, one that was ended, RAM low with nothing to pause (the newest each)
    let mut seen: Vec<&str> = Vec::new();
    for r in d.ov.since(now - 86400.0).iter().rev().filter(|r| &*r.feature == "hold-memory" && matches!(&*r.kind, "reported" | "ended")) {
        let who = if r.pid == 0 { "" } else { &r.exe };
        if seen.contains(&who) {
            continue;
        }
        seen.push(who);
        let t = if &*r.kind == "ended" { format!("Paceline ended {}", r.exe) } else if r.pid == 0 { "RAM is running out".into() } else { format!("{} keeps growing", r.exe) };
        v.push(Item::new(t, format!("{}: {}.", day_hm(r.ts), plain_why(&r.feature, &r.reason)), "See the Decisions log", |a| a.show_page(LOG)).key(format!("memory:{}:{}:{}", r.kind, r.exe, r.id)));
    }
    // programs that take more and more: told, never touched
    for l in care::leaks(st) {
        let (t, w, (button, tool)) = care::leak_words(&l, now);
        let who = l.who();
        v.push(Item::new(t, w, button, move |_| care::open_tool(tool)).key(format!("leak:{who}:{}", l.since)).also("Ignore this program", move |a| care::ignore(a, &who, true)));
    }
    if let Some(b) = &d.bus {
        let on = all().iter().any(|p| p.name == "fans" && is_on(p));
        for w in fan_warnings(b, on) {
            v.push(Item::new("Fans", w, "Open Plugins", |a| a.show_page(PLUGINS)).key(format!("fans:{w}")));
        }
    }
    // the standby list cleaner of old is not needed once Paceline's Memory plugin runs
    if plugins::memory_live(a) && d.procs.groups.iter().any(|g| g.name.to_lowercase().starts_with("intelligent standby list cleaner") || g.name.eq_ignore_ascii_case("ISLC.exe")) {
        v.push(Item::new("ISLC still running", "Paceline's Memory plugin now does its job. To retire it: untick \"Start ISLC minimized and auto-Start\" in ISLC, close it from its tray icon, then delete its folder.", "Open Plugins", |a| a.show_page(PLUGINS)).key("islc"));
    }
    v.retain(|i| i.key.as_ref().is_none_or(|k| !a.l.hide_notes && !d.dismissed.contains(k)));
    v
}
/// The fan app's own warnings: none once the plugin is off or has stopped, as the bus keeps the last thing it sent.
fn fan_warnings(bus: &Value, on: bool) -> Vec<&str> {
    let v = paceline::bus::fresh(bus, "fans.warnings", 90.0).filter(|_| on);
    v.and_then(|v| v.as_array()).into_iter().flatten().filter_map(|x| x["message"].as_str()).collect()
}
fn dismiss(a: &mut App, key: &str) {
    a.d.dismissed.push(key.to_string());
    let k = key.to_string();
    a.act("dismiss", move || {
        crate::base::update_app_json(|o| {
            let mut l = names(&o["dismissed"]);
            if l.contains(&k) {
                return false;
            }
            l.push(k);
            let from = l.len().saturating_sub(200);
            o["dismissed"] = l[from..].to_vec().into();
            true
        })
    }, |_, _| {});
}
pub fn items(v: Vec<Item>, act: bool) -> Node {
    if v.is_empty() {
        return row(SP3, vec![check_icon(true), text(if act { "Nothing needs your action. Paceline handles the rest." } else { "Nothing needs your attention." }, MD, C::T1).star()]).m(0.0, SP1, 0.0, SP1);
    }
    let more = v.len().saturating_sub(6);
    let mut out: Vec<Node> = v.into_iter().take(6).map(|i| {
        let (role, sign) = if act { (C::Warn, "!") } else { (C::Pc, "i") };
        let disc = draw(20.0, move |c, r, _| {
            c.dot(r.x + 10.0, r.y + 10.0, 10.0, role);
            let (w, h) = measure(c.g, sign, SM, true);
            c.text(sign, r.x + 10.0 - w / 2.0, r.y + 10.0 - h / 2.0, SM, C::S1, true);
        }).w(20.0);
        let mut b = vec![text(i.title.clone(), MD, C::T1).strong(), text(i.detail, SM, C::T2)];
        if let Some((w, f)) = i.button {
            let id = format!("item-{}", i.title);
            let one = if i.primary { primary(&id, &w, f) } else { secondary(&id, &w, f) };
            b.push(match i.also {
                Some((w, f)) => wrap(SP2, SP1, vec![one, link(&format!("also-{}", i.title), &w, f).name(format!("{w}: {}", i.title)).m(0.0, 3.0, 0.0, 0.0)]),
                None => one,
            }.top(SP2));
        }
        let mut r = vec![disc, col(b).star()];
        if let Some(k) = i.key {
            let cross = draw(28.0, |c, r, _| {
                let (x, y) = (r.x + 14.0, r.y + 14.0);
                c.line((x - 4.0, y - 4.0), (x + 4.0, y + 4.0), C::T2, 1.5, &[]);
                c.line((x + 4.0, y - 4.0), (x - 4.0, y + 4.0), C::T2, 1.5, &[]);
            }).w(28.0);
            r.push(node(K::Ctl { look: Look::Plain, text: String::new(), on: false }, vec![cross]).id(format!("dismiss-{k}")).name(format!("Dismiss: {}", i.title)).tip("Dismiss").click(move |a| dismiss(a, &k)).w(28.0));
        }
        row(SP3, r).bg(C::S2).rad(8.0).pad(SP3, SP3, SP3, SP3).bot(SP2)
    }).collect();
    if more > 0 {
        out.push(text(format!("{}.", count(more, "more item")), SM, C::T2));
    }
    col(out)
}
/// Met: a check in a filled disc; not met: a dashed open circle (shape, not only colour).
pub fn check_icon(met: bool) -> Node {
    draw(18.0, move |c, r, _| {
        if met {
            c.dot(r.x + 9.0, r.y + 9.0, 9.0, C::Acc);
            c.poly(&[(r.x + 5.0, r.y + 9.3), (r.x + 7.8, r.y + 12.0), (r.x + 13.0, r.y + 6.3)], C::OnAcc, 2.0);
        } else {
            c.circle(r.x + 9.0, r.y + 9.0, 7.5, C::T2, 1.5, &[2.0, 1.6]);
        }
    }).w(18.0).m(0.0, 1.0, 0.0, 0.0)
}

// ---------- did your PC choke today ----------

/// "msedge.exe (23 processes): 12% CPU" -> "msedge.exe"; the first two by name, the rest as a number.
fn apps_of(l: &[String]) -> String {
    let mut n: Vec<&str> = Vec::new();
    for x in l {
        let b = x.split(" (").next().unwrap_or(x).split(": ").next().unwrap_or(x);
        if !n.iter().any(|y| y.eq_ignore_ascii_case(b)) {
            n.push(b);
        }
    }
    if n.len() <= 2 { n.join(" and ") } else { format!("{}, {} and {}", n[0], n[1], count(n.len() - 2, "more app")) }
}
/// A delay in the colour of how much it is felt.
fn late(v: f64) -> String {
    ink(delay_ink(v), ms(v))
}
fn did_words(e: &Value) -> String {
    let (c, p) = (names(&e["calmed"]), f(&e["paused"]) as usize);
    if c.is_empty() {
        return format!("Nothing: {}.", or(&e["nothing"], "no reason was stored"));
    }
    format!("{} {}{}.", if yes(&e["already"]) { "Already slowed for your game:" } else { "Slowed" }, apps_of(&c), if p > 0 { format!(", then paused {}", count2(p, "of your job", "of your jobs")) } else { String::new() })
}
/// What is full now, with the readings of this moment, and what was seen since it began.
fn full_now(a: &App, c: &Value, cur: &Value) -> String {
    let began = format!("Seen so far: {}.", was(s(&cur["words"])));
    let p = around::Pressing::now(a);
    let on = [("cpu", p.cpu || p.waits), ("disk", p.disk), ("memory", p.memory)];
    let v: Vec<String> = on.iter().filter(|k| k.1).map(|k| match k.0 {
        "cpu" => format!("the CPU{}", around::load_now(a).map_or(String::new(), |x| format!(" ({} in use)", ink(around::cpu_ink(a), format!("{x:.0}%"))))),
        "disk" => format!("the disk{}", num(&c["disk_queue"]).map_or(String::new(), |q| format!(" ({})", count2(q as usize, "request waits", "requests wait")))),
        _ => format!("memory{}", num(&c["free_mb"]).map_or(String::new(), |m| format!(" ({} free, {} pages a second read back from disk)", gb(m), many_of(num(&c["pageins"]).unwrap_or(0.0) as usize)))),
    }).collect();
    if v.is_empty() { began } else { format!("Under pressure now: {}. {began}", v.join(" and ")) }
}
/// How many programs run slowed now and did since it began. An engine from before 0.4.14 does not say.
fn slowed_words(c: &Value, cur: &Value) -> Option<String> {
    let (held, all) = (num(&c["held"])?, num(&cur["slowed"])?);
    if all == 0.0 && held == 0.0 {
        return None;
    }
    let (held, all) = (held as usize, (all as usize).max(held as usize));
    Some(format!("{} now, {} since it began.", if held == 1 { "1 program runs slowed".into() } else { format!("{} programs run slowed", many_of(held)) }, many_of(all)))
}
/// How often, what Paceline did, and the measured delay before and after: the engine's own figures (src/pressure.rs), so
/// no benefit is claimed that was not measured. An engine from before this part: no card, never a made-up "no".
pub fn choke(a: &App, st: &Value) -> Option<Node> {
    let c = &st["choke"];
    if !c.is_object() || !a.d.on {
        return None;
    }
    let (now, cur, t) = (a.time(), &c["now"], &c["today"]);
    let game = names(&c["for_game"]);
    let (times, acted, none) = (f(&t["times"]) as usize, f(&t["acted"]) as usize, f(&t["nothing"]) as usize);
    let (already, held) = (f(&t["already"]) as usize, f(&t["held"]) as usize);
    let acted = acted.saturating_sub(held);
    let (before, after) = (num(&t["late_before"]), num(&t["late_after"]));
    // (it is on record until it was quiet for a while: what presses now is another question)
    let chokes = cur.is_object() && around::Pressing::now(a).any();
    let role = if chokes { C::Bad } else if cur.is_object() || times > 0 { C::Warn } else { C::Acc };
    let lead = if cur.is_object() && !chokes { format!("Your PC choked from {} on and has room now.", hm(ts(cur))) } else if cur.is_object() { format!("Your PC is choking now, since {} ({}).", hm(ts(cur)), dur((now - ts(cur)).max(0.0))) } else if times == 0 { "No, nothing has choked your PC so far today.".into() } else { format!("Yes, {} today.", if times == 1 { "once".into() } else { format!("{times} times") }) };
    let mut did = if !yes(&c["on"]) {
        "Paceline only watches: background calming is switched off in the settings file (restraint or pressure, enabled), so it slows nothing.".to_string()
    } else if cur.is_object() {
        format!("{} {}", full_now(a, c, cur), did_words(cur))
    } else if times > 0 {
        let mut w = if already + held > 0 {
            let n = |n: usize| if n == 1 { "once".to_string() } else { format!("{n} times") };
            let mut v = Vec::new();
            v.extend((acted > 0).then(|| format!("slowed background apps {}", n(acted))));
            v.extend((held > 0).then(|| format!("paused your jobs {}", n(held))));
            v.extend((already > 0).then(|| format!("found background apps already slowed for your game {}", n(already))));
            v.extend((none > 0).then(|| format!("did nothing {}", n(none))));
            let last = v.pop().unwrap_or_default();
            format!("Paceline {}.", if v.is_empty() { last } else { format!("{} and {last}", v.join(", ")) })
        } else if acted == 0 {
            format!("Paceline did nothing{}: the list says why.", if times > 1 { format!(", all {times} times") } else { String::new() })
        } else if none == 0 {
            format!("Paceline slowed background apps{}.", if times > 1 { " each time" } else { "" })
        } else {
            let n = |n: usize| if n == 1 { "once".to_string() } else { format!("{n} times") };
            format!("Paceline slowed background apps {} and did nothing {}.", n(acted), n(none))
        };
        // how long apps stayed slowed, not how long the PC choked: slowing goes on after the PC is fast again
        let slowed = f(&t["slowed_secs"]);
        if slowed > 0.0 {
            w += &format!(" Apps stayed slowed for {}{}.", dur(slowed), if times > 1 { " in all" } else { "" });
        }
        if acted > 0 {
            w += &match (before, after) {
                (Some(b), Some(x)) if x <= b * 0.8 => format!(" The wait fell: a normal program waited up to {} for its turn before, and {} after.", late(b), late(x)),
                (Some(b), Some(x)) if b < 15.0 && x < 15.0 => format!(" There was little to gain: a normal program got its turn within {} before and after.", late(b.max(x))),
                (Some(b), Some(x)) => format!(" The wait did not fall: a normal program waited up to {} for its turn before, and {} after.", late(b), late(x)),
                _ => " Whether it helped was not measured.".into(),
            };
        }
        w
    } else {
        String::new()
    };
    if !cur.is_object() && !game.is_empty() {
        did += &format!("{}{} runs, so {} {} slowed until it closes.", if did.is_empty() { "" } else { " " }, or(&st["game"], "Your game"), apps_of(&game), if game.len() == 1 { "is" } else { "are" });
    }
    let mut v = vec![row(SP2, vec![dot(role, 10.0).m(0.0, SP2, 0.0, 0.0), text(lead, LG, C::T1).strong().live().star()])];
    v.extend(slowed_words(c, cur).map(|w| text(w, MD, C::T1).strong().top(SP1)));
    if !did.is_empty() {
        v.push(text(did, MD, C::T1).top(SP1));
    }
    let past = list(&c["past"]);
    if !past.is_empty() {
        let narrow = a.narrow();
        let line = |c: [String; 4], head: bool| {
            if narrow {
                let [w, x, d, y] = c;
                return col(vec![text(w, SM, C::T1).strong(), text(x, SM, C::T1), text(d, SM, C::T1), text(format!("Delay: {y}"), SM, C::T1)]).pad(0.0, SP2, 0.0, SP2).under(true);
            }
            let role = if head { C::T2 } else { C::T1 };
            let cell = |t: String, sh: f32, right: bool| {
                let n = text(t, SM, role).share(sh).pad(0.0, SP1, if right { 0.0 } else { SP3 }, SP1);
                let n = if head { n.strong() } else { n };
                if right { n.al(Al::Right).tab() } else { n }
            };
            let [w, x, d, y] = c;
            row(0.0, vec![cell(w, 0.17, false), cell(x, 0.33, false), cell(d, 0.33, false), cell(y, 0.17, true)]).min(32.0).under(true)
        };
        let mut l = Vec::new();
        if !narrow {
            l.push(line(["When", "What choked", "What Paceline did", "Delay before and after"].map(String::from), true));
        }
        for e in past.iter().take(4) {
            let (t0, end) = (ts(e), num(&e["end"]).unwrap_or(ts(e)));
            let same = now - t0 < 86400.0 && local(t0).day == local(now).day;
            let cut = if yes(&e["cut"]) { " until Paceline ended" } else { "" };
            let when = format!("{}{}, {}{cut}", if same { String::new() } else { format!("{} ", weekday(t0)) }, hm(t0), dur((end - t0).max(1.0)));
            let delay = num(&e["late_before"]).zip(num(&e["late_after"])).map_or("not measured".into(), |(b, x)| format!("{} to {}", late(b), late(x)));
            l.push(line([when, cap(&was(s(&e["words"]))), did_words(e), delay], false));
        }
        v.push(col(l).top(SP3));
    }
    v.push(text("Choking means the CPU is full or keeps programs waiting, disk requests wait, or memory ran out and is read back from disk. The delay is how late a normal program gets its turn (19 of 20 turns come sooner).", SM, C::T2).top(SP3));
    Some(card("Did your PC choke today?", v))
}

// ---------- an app in front that does not respond ----------

/// Seen, not done: when an app in front did not respond, for how long, and how it went on. No card on a day without one.
pub fn stuck_card(a: &App, st: &Value) -> Option<Node> {
    let (now, x) = (a.time(), &st["stuck"]);
    let today = |e: &&Value| local(ts(e)).day == local(now).day || num(&e["end"]).is_some_and(|t| local(t).day == local(now).day);
    let all = list(&x["past"]);
    let past: Vec<&Value> = all.iter().filter(today).collect();
    let cur = x["now"].is_object().then(|| &x["now"]);
    // the list holds the newest only: when all of it is of today, the engine's count knows of more. Its count is of the
    // day it last spoke, so a list with an older one in it is counted here (the engine off, the window open past midnight)
    let n = if past.len() == all.len() { (num(&x["today"]).unwrap_or(0.0) as usize).max(past.len()) } else { past.len() };
    if !a.d.on || past.is_empty() && cur.is_none() {
        return None;
    }
    let who = |e: &Value| or(&e["exe"], "An app Windows did not name").to_string();
    let short = |e: &Value, runs: bool| {
        let k: Vec<String> = names(&e["full"]).iter().map(|k| if k == "cpu" { "CPU".into() } else { k.clone() }).collect();
        if k.is_empty() { String::new() } else { format!(" The PC {} short of {} {}.", if runs { "is" } else { "was" }, k.join(" and "), if runs { "too" } else { "then" }) }
    };
    let lead = match cur {
        Some(e) => format!("{} in front does not respond, since {} ({}).", who(e), hms(ts(e)), dur((now - ts(e)).max(0.0))),
        None => format!("Yes, {} today.", if n == 1 { "once".into() } else { format!("{n} times") }),
    };
    let mut v = vec![row(SP2, vec![dot(if cur.is_some() { C::Bad } else { C::Warn }, 10.0).m(0.0, SP2, 0.0, 0.0), text(lead, LG, C::T1).strong().live().star()])];
    if let Some(w) = cur.map(|e| short(e, true)).filter(|w| !w.is_empty()) {
        v.push(text(w.trim().to_string(), MD, C::T1).top(SP1));
    }
    if cur.is_some() && !past.is_empty() {
        v.push(text("Earlier today", SM, C::T2).strong().top(SP3));
    }
    for e in past.iter().take(4) {
        let how = num(&e["end"]).map_or("Its end was not seen: Paceline ended first.".into(), |t| format!("{}: {}.", dur((t - ts(e)).max(1.0)), s(&e["words"])));
        v.push(col(vec![text(format!("{}, {}", hms(ts(e)), who(e)), SM, C::T1).strong(), text(format!("{how}{}", short(e, false)), SM, C::T1)]).pad(0.0, SP2, 0.0, SP2).under(true));
    }
    if n > 4 {
        v.push(text(format!("{} in the Decisions log.", count(n - past.len().min(4), "earlier one")), SM, C::T2).top(SP2));
    }
    v.push(text("Paceline only saw this and changed nothing. Windows calls an app stuck when its window has not answered for 5 seconds.", SM, C::T2).top(SP3));
    Some(card("Did an app stop responding today?", v))
}

// ---------- restart Explorer ----------

/// The same code as `paceline explorer restart` (src/explorer.rs). The first click asks, in place (no dialog).
pub fn explorer(a: &App) -> Node {
    let runs = a.busy("explorer");
    if a.l.explorer_ask && !runs {
        let copy = if a.headless { a.l.explorer_copy } else { paceline::explorer::copying() };
        let mut v = vec![text("Restart Explorer now?", MD, C::T1).strong().live()];
        if copy {
            v.push(text("Explorer is copying, moving or deleting files right now. A restart stops that half way.", MD, C::Warn).strong().live().top(SP1));
        }
        v.push(text("The taskbar disappears for a few seconds and open folder windows close. A file copy that is running in Explorer stops.", MD, C::T1).top(SP1));
        v.push(wrap(SP2, SP2, vec![primary("explorer-now", "Restart now", restart_explorer), secondary("explorer-cancel", "Cancel", |a| a.l.explorer_ask = false)]).top(SP3));
        return card("Taskbar and folder windows", v);
    }
    let words = if runs {
        "Explorer is restarting. The taskbar comes back in a few seconds."
    } else if !a.l.explorer_say.is_empty() {
        a.l.explorer_say.as_str()
    } else {
        "When the taskbar, the desktop or folder windows are slow, a restart of Explorer can help. Your other programs stay open."
    };
    let words = text(words, MD, C::T1).live();
    let button = secondary("explorer-ask", if runs { "Restarting Explorer" } else { "Restart Explorer" }, |a| a.l.explorer_ask = true).off(runs);
    card("Taskbar and folder windows", vec![if a.narrow() { col(vec![words, button.top(SP3)]) } else { row(SP4, vec![words.star().mid(), button.mid()]) }])
}
fn restart_explorer(a: &mut App) {
    a.l.explorer_ask = false;
    let go = a.explorer;
    a.act("explorer", go, |a, r| a.l.explorer_say = r.unwrap_or_else(|e| e));
}

// ---------- what is paused ----------

pub fn paused_groups(st: &Value) -> &[Value] {
    list(&st["hold_state"]["paused"])
}
pub fn paused_apps(g: &Value) -> String {
    let mut v: Vec<(usize, &String)> = g["apps"].as_object().into_iter().flatten().map(|(k, n)| (num(n).unwrap_or(1.0) as usize, k)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    v.iter().map(|(n, k)| if *n > 1 { format!("{k} ({n})") } else { k.to_string() }).collect::<Vec<_>>().join(", ")
}
pub fn paused_why(g: &Value) -> String {
    let w = s(&g["why"]);
    let t = if w.starts_with("quiet window") { "what it waited for has ended, and a quiet minute comes first".into() } else { plain_why(s(&g["part"]), w).replace("a game was running", "a game is running").replace("a recording was on", "a recording is on") };
    format!("{}.", cap(&t))
}
pub fn paused(a: &App, st: &Value) -> Option<Node> {
    let g = paused_groups(st);
    if g.is_empty() {
        return None;
    }
    let v = g.iter().map(|g| {
        let again = match s(&g["part"]) {
            "hold-disk" => "They run again after 30 seconds at the latest, sooner when the disk has caught up.",
            "hold-choke" => "They run again a few at a time once the PC has room, and after a minute at the latest.",
            "hold-memory" => "They run again one by one once 3 GB of RAM is free.",
            "hold-start" => "Each starts once there is RAM for it, after 45 seconds or so at the latest.",
            _ if s(&g["why"]).contains("pause file") => "They run again a minute or more after that file is gone, a few at a time.",
            _ => "They run again a minute or more after the game or recording ends, a few at a time.",
        };
        let mut v = vec![text(format!("{} paused {}", count(f(&g["count"]) as usize, "job"), since(num(&g["since"]).unwrap_or(a.time()), a.time())), MD, C::T1).strong(), text(paused_why(g), SM, C::T1), text(paused_apps(g), SM, C::T2), text(again, SM, C::T2)];
        // the memory they gave back (src/unload.rs)
        let freed = s(&st["hold_state"]["freed"]["words"]);
        if s(&g["part"]) == "hold" && !freed.is_empty() {
            v.insert(2, text(format!("{freed}."), SM, C::T1).live());
        }
        col(v)
    }).collect();
    Some(card("Paused right now", vec![colg(SP4, v)]))
}

// ---------- what it is doing ----------

/// The rows that say that something was done, and what was done cannot always be undone.
pub const DONE: [&str; 3] = ["live", "ended", "freed"];
pub fn doing(a: &App, st: &Value) -> Node {
    let (d, now) = (&a.d, a.time());
    let modes = &st["modes"];
    let mut v = Vec::new();
    for k in parts_now(modes) {
        let rows: Vec<&Arc<JRow>> = d.ov.since(now - 3600.0).iter().filter(|r| &*r.feature == k || k == "learner" && &*r.feature == "learner-kept").collect();
        let n = |kind: &str| total(rows.iter().copied().filter(|r| &*r.kind == kind));
        // (a program it ended or memory it freed is done too)
        let (live, would) = (DONE.iter().map(|k| n(k)).sum::<usize>(), n("shadow"));
        // the rules part acts only on the owner's rules, and only with "Prioritize my games and listed apps" on
        let rd = d.rules.as_ref();
        let no_rules = k == "rules" && rd.is_some_and(|r| r["rules"].as_array().is_some_and(|l| l.is_empty()));
        let goal_off = k == "rules" && rd.is_some_and(|r| list(&r["goals"]).iter().any(|g| g["key"] == "prioritize" && g["on"] == false));
        let mode = s(&modes[k]);
        let (role, word) = if !d.on {
            (C::Ctrl, "Off")
        } else if !d.up {
            (C::Warn, "Not running")
        } else if mode.is_empty() {
            (C::Warn, "Starting")
        } else if goal_off || mode == "off" || k == "learner" && yes(&st["learning_off"]) {
            (C::Ctrl, "Off")
        } else if no_rules {
            (C::Ctrl, "No rules yet")
        } else if mode == "live" {
            (C::Acc, "Acting")
        } else {
            (C::Watch, "Watching only")
        };
        let line = if live > 0 { format!("{live} done in the last hour{}", if would > 0 { format!(", {would} only logged") } else { String::new() }) } else if would > 0 { format!("{would} only logged in the last hour (watch mode), nothing done") } else { if d.ov.unread { "Reading what was done" } else { "No actions in the last hour" }.into() };
        let extra = (k == "learner").then(|| crate::base::json(&a.d.dir.join("learner.json"))).flatten().and_then(|l| {
            let m = l["models"].as_object()?;
            let mut g: Vec<String> = m.keys().map(|k| k.split('|').next().unwrap_or("").to_lowercase()).collect();
            g.sort();
            g.dedup();
            Some(format!("Learning on {}, {} kept", count(g.len(), "game"), count(m.values().filter(|x| !x["kept"].is_null()).count(), "setting")))
        });
        let slots = (0..12).map(|i| total(rows.iter().copied().filter(|r| (&*r.kind == "shadow" || DONE.contains(&&*r.kind)) && ((r.ts - now + 3600.0) / 300.0) as i32 == i))).collect();
        let (name, desc) = part(k).unwrap();
        v.push(tile(name, desc, role, word, strip(slots, if role == C::Acc { C::Acc } else { C::Pc }, format!("{name}: actions per 5 minutes over the last hour")).bot(SP1), line, extra));
    }
    for p in all().into_iter().filter(|p| !p.is_engine()) {
        let up = plugins::live(a, &p.name);
        let (role, word) = if !is_on(&p) { (C::Ctrl, "Off") } else if up { (C::Watch, "Watching only") } else { (C::Warn, "Not responding") };
        let n = d.bus.as_ref().map_or(0, |b| b["signals"].as_object().into_iter().flatten().filter(|(_, x)| x["from"] == p.name.as_str()).count());
        let desc = p.description.split(". ").next().unwrap_or("").trim_end_matches('.').to_string();
        v.push(tile(&p.title, &desc, role, word, text("Plugin: reads only", XS, C::T3).min(24.0).bot(SP1), if up { format!("{} on the bus, changes nothing", count(n, "reading")) } else { "Changes nothing".into() }, None));
    }
    card("What it's doing now", vec![tiles(210.0, SP3, v), said("Watching only:", WATCH_HINT, SM, C::T2).top(SP3)])
}
fn tile(name: &str, desc: &str, role: C, word: &str, mid: Node, line: String, extra: Option<String>) -> Node {
    let mut v = vec![text(name, MD, C::T1).strong(), chip(role, word).hug().m(0.0, SP1, 0.0, SP2), text(desc, XS, C::T2).min(32.0).bot(SP2), mid, text(line, SM, C::T1)];
    v.extend(extra.map(|e| text(e, XS, C::T2)));
    col(v).bg(C::S1).line(if role == C::Acc { C::Acc } else { C::Line }).rad(8.0).pad(SP3, SP3, SP3, SP3)
}

// ---------- what is changed ----------

type Group = (String, i64, Vec<Arc<JRow>>);
/// Open changes by program, newest first; an app calmed as a whole is one entry.
fn groups(open: &[Arc<JRow>]) -> Vec<Group> {
    let mut v: Vec<Group> = Vec::new();
    for r in open {
        let pid = if &*r.feature == "calm" { 0 } else { r.pid as i64 };
        match v.iter_mut().find(|g| g.0 == *r.exe && g.1 == pid) {
            Some(g) => g.2.push(r.clone()),
            None => v.push((r.exe.to_string(), pid, vec![r.clone()])),
        }
    }
    let newest = |g: &Group| g.2.iter().map(|r| r.ts).fold(0.0, f64::max);
    v.sort_by(|a, b| newest(b).total_cmp(&newest(a)));
    v
}
pub fn impacted(a: &App) -> Node {
    let (d, now) = (&a.d, a.time());
    let g = groups(&open_now(a));
    let sub = if unsure(a, g.len()) {
        "Reading what is changed right now.".into()
    } else if g.is_empty() {
        if d.on { "Nothing is changed right now. Your apps run as Windows sets them.".into() } else { "Nothing: Paceline is off and every change it made is undone.".into() }
    } else if d.up {
        format!("{} changed right now. Each change is undone when Paceline turns off or the app closes.", count(g.len(), "app"))
    } else {
        format!("{} still changed from the last run. Paceline undoes them the next time it runs.", count(g.len(), "app"))
    };
    let mut v = vec![text(sub, SM, C::T2).m(0.0, -SP2, 0.0, SP3)];
    if g.is_empty() && !unsure(a, 0) {
        v.push(empty("No changes in place", if d.on { "When Paceline changes an app, it shows here with what and since when." } else { "Turn Paceline on to let it act again." }));
    }
    for (i, (_, _, rows)) in g.iter().take(8).enumerate() {
        let first = &rows[0];
        // one chip for a change all of an app's processes have
        let mut chips: Vec<(String, usize)> = Vec::new();
        for r in rows {
            let w = format!("{}, by {}", what(&r.action), part_name(&r.feature));
            match chips.iter_mut().find(|c| c.0 == w) {
                Some(c) => c.1 += 1,
                None => chips.push((w, 1)),
            }
        }
        let mut b = vec![
            row(SP2, vec![text(first.app(), MD, C::T1).strong().one().star().tip(format!("{} (process {})", first.app(), first.pid)), text(since(first.ts, now), SM, C::T2).one().tab()]),
            wrap(SP2, SP1, chips.into_iter().map(|(w, n)| col(vec![text(if n > 1 { format!("{w} ({n} processes)") } else { w }, XS, C::T1)]).bg(C::S2).line(C::Line).rad(4.0).pad(SP2, 2.0, SP2, 3.0)).collect()).top(SP1),
        ];
        b.extend((first.pid != 0).then(|| rules::actions(a, &first.exe, "imp")).flatten().map(|n| n.m(-SP2, SP1, 0.0, 0.0)));
        v.push(col(b).pad(0.0, SP2, 0.0, SP2).under(i + 1 < g.len().min(8)));
    }
    if g.len() > 8 {
        v.push(text(format!("{} on the Decisions log.", count(g.len() - 8, "more app")), SM, C::T2));
    }
    card("What's impacted now", v)
}
/// Counts of DAY_KINDS by outcome, in the order they are stacked.
fn mix(h: &[usize; DAY_KINDS.len()]) -> Vec<(C, usize)> {
    let mut n: Vec<(&str, usize)> = DAY_KINDS.iter().zip(h).filter(|x| *x.1 > 0).map(|(k, n)| (*k, *n)).collect();
    n.sort_by_key(|x| OUTCOMES.iter().position(|o| *o == x.0).unwrap_or(99));
    n.into_iter().map(|(k, n)| (fill(k), n)).collect()
}
pub fn day_card(a: &App) -> Node {
    let from = a.time() - 86400.0;
    // counted in one pass: a bad day has a hundred thousand rows, and this is made at every look
    let mut hours = [[0usize; DAY_KINDS.len()]; 24];
    for r in a.d.ov.since(from) {
        let h = ((r.ts - from) / 3600.0) as usize;
        if let (Some(k), true) = (DAY_KINDS.iter().position(|k| **k == *r.kind), h < 24) {
            hours[h][k] += r.n as usize;
        }
    }
    let n = |k: &str| DAY_KINDS.iter().position(|x| *x == k).map_or(0, |i| hours.iter().map(|h| h[i]).sum::<usize>());
    if a.d.ov.unread {
        return card("Changes and undos, last 24 h", vec![text("Reading what was done.", SM, C::T2).m(0.0, -SP2, 0.0, 0.0)]);
    }
    if DAY_KINDS.iter().all(|k| n(k) == 0) {
        return card("Changes and undos, last 24 h", vec![text("No changes or undos in the last 24 h.", SM, C::T2).m(0.0, -SP2, 0.0, 0.0)]);
    }
    let bad = n("failed") + n("unrestorable");
    let sub = format!("{} and {} undone in the last 24 h, one for each process and setting{}. One column per hour.", count(n("live"), "change"), n("undo"), if bad > 0 { format!(", {bad} failed or could not be undone") } else { String::new() });
    let b = hours.iter().map(|h| mix(h)).collect();
    card("Changes and undos, last 24 h", vec![
        text(sub.clone(), SM, C::T2).m(0.0, -SP2, 0.0, SP3),
        columns(b, 86400.0, 150.0, format!("Changes and undos per hour over the last 24 hours: {sub}")),
        wrap(SP4, SP1, DAY_KINDS.iter().filter(|k| n(k) > 0).map(|k| key(fill(k), &out(k).1)).collect()).top(SP2),
    ])
}

// ---------- Paceline's own cost ----------

pub const BUDGET_CPU: f64 = 0.5;
pub const BUDGET_RAM: f64 = 80.0;
pub fn health(a: &App) -> Node {
    let m = &a.d.ov.meter;
    let on = a.d.on;
    let sub = match m.last() {
        Some((_, c, r)) => {
            let over = m.iter().filter(|x| x.1 > BUDGET_CPU || x.2 > BUDGET_RAM).count();
            format!("Paceline itself uses {} CPU and {} MB, against a budget of 0.5% and 80 MB. {}", ink(budget_ink(*c, BUDGET_CPU), format!("{c:.2}%")), ink(budget_ink(*r, BUDGET_RAM), format!("{r:.0}")), if over == 0 { "Inside its budget for the last hour.".into() } else { format!("Over budget in {} of the last hour.", count(over, "reading")) })
        }
        None if on => "Paceline's own cost shows here once it has run for a minute.".into(),
        None => "Paceline is off, so it costs nothing.".into(),
    };
    let none = if on { "No readings in the last hour yet." } else { "No readings: Paceline is off." };
    let line = |pick: fn(&(f64, f64, f64)) -> (f64, f64), max, budget, label| Line { points: m.iter().map(pick).collect(), max, height: 72.0, role: C::Acc, budget: Some(budget), empty: none.into(), label };
    let cpu = line(|x| (x.0, x.1), 1.0, BUDGET_CPU, |v| format!("{v:.2}%")).node("Paceline's own CPU, 1-minute average, last hour, against its 0.5 percent budget".into()); // drawn with budget_ink (Line)
    let ram = line(|x| (x.0, x.2), 120.0, BUDGET_RAM, |v| format!("{v:.0} MB")).node("Paceline's own memory, last hour, against its 80 MB budget".into());
    card("Health at a glance", vec![text(sub, SM, C::T2).m(0.0, -SP2, 0.0, SP3), two(0.5, col(vec![text("CPU, 1-minute average", SM, C::T2), cpu]), col(vec![text("Memory", SM, C::T2), ram])).gap(SP4, 520.0)])
}

// ---------- the legend ----------

/// A legend's mark: a box, a dot, a dash, or the up and down marks of the charts.
pub fn swatch(role: C, word: &str, shape: &'static str) -> Node {
    let w = if matches!(shape, "dash" | "dots" | "far dots") { 14.0 } else { 12.0 };
    row(SP2, vec![draw(12.0, move |c, r, _| match shape {
        "dot" => c.dot(r.x + 6.0, r.y + 6.0, 5.0, role),
        "dash" => c.fill(R::new(r.x, r.y + 4.5, 14.0, 3.0), role),
        "dots" => (0..3).for_each(|i| c.fill(R::new(r.x + 5.0 * i as f32, r.y + 4.5, 3.0, 3.0), role)),
        "far dots" => (0..2).for_each(|i| c.fill(R::new(r.x + 1.0 + 8.0 * i as f32, r.y + 4.5, 3.0, 3.0), role)),
        "up" => c.area(&[(r.x + 6.0, r.y + 1.0), (r.x + 1.0, r.y + 10.0), (r.x + 11.0, r.y + 10.0)], role, 1.0),
        "down" => c.area(&[(r.x + 1.0, r.y + 1.0), (r.x + 11.0, r.y + 1.0), (r.x + 6.0, r.y + 10.0)], role, 1.0),
        _ => c.round(r, 2.0, role),
    }).w(w).mid(), text(word, SM, C::T2).star().mid()])
}
pub fn legend() -> Node {
    let (busy, full) = (charts::LOAD.get().1, charts::RAM.get().1);
    let load = [format!("Light or medium: under {busy}%"), format!("Busy: {}", charts::LOAD.from())]; // plain: the limits themselves
    // (a limit of 50 or less leaves nothing plain between blue and orange, one of 95 nothing orange under red)
    let mut ram = vec![(C::Cool, format!("Low: under {}%", full.min(50)))]; // plain: the limits themselves
    ram.extend((full > 50).then(|| (C::T1, format!("Fine: 50 to {full}%")))); // plain: the limits themselves
    ram.extend((full < 95).then(|| (C::Warn, format!("Nearly full: {}", charts::RAM.from()))));
    ram.push((C::Bad, "Full: 95% or more".to_string()));
    let groups: Vec<(&str, Vec<(C, &str, &'static str)>)> = vec![
        ("Parts and plugins", vec![(C::Acc, "Acting: changes how apps run", "dot"), (C::Pc, "Watching only: logs, changes nothing", "dot"), (C::Warn, "Not running or not responding", "dot"), (C::Ctrl, "Off", "dot")]),
        ("Lists", vec![(C::Warn, "Needs your action (!)", "dot"), (C::Pc, "Needs your attention (i)", "dot"), (C::Acc, "Fine (check mark)", "dot")]),
        ("How busy", vec![(C::Calm, &load[0], "box"), (C::Warn, &load[1], "box"), (C::Bad, "Red number: the CPU is full", "box"), (C::Cool, "Blue number: little to do", "box")]),
        ("Temperatures, by your fan app's limits", vec![(C::Cool, "Cool: 10 degrees or more under the limit", "box"), (C::T1, "Normal: to 5 degrees under it", "box"), (C::Warn, "Warm: from 5 degrees under it", "box"), (C::Bad, "Hot: from 3 degrees over it, or at the safety temperature", "box")]),
        ("Memory in use", ram.iter().map(|(r, w)| (*r, w.as_str(), "box")).collect()),
        ("One program's part of the PC", vec![(C::T1, "Small: under 10%", "box"), (C::Warn, "Large: 10 to 30%", "box"), (C::Bad, "Very large: 30% or more", "box")]),
        ("Delay before a turn", vec![(C::T1, "Not felt: under 15 ms", "box"), (C::Warn, "Felt: 15 to 100 ms", "box"), (C::Bad, "Stuck: 100 ms or more", "box")]),
        ("Paceline's own cost", vec![(C::Cool, "Under half of its budget", "box"), (C::T1, "Inside its budget", "box"), (C::Warn, "Close to it: from 80%", "box"), (C::Bad, "Over it", "box")]),
        ("Kinds of process", CATS.iter().map(|c| (c.1, c.2, "box")).collect()),
        ("On the timelines", vec![(C::CatSystem, "RAM in use", "dash"), (C::Gpu, "GPU", "dots"), (C::Gpu2, "Second GPU", "far dots"), (C::CatGames, "Game running", "box"), (C::Acc, "Paceline change (done)", "up"), (C::T3, "Paceline undo", "down"), (C::Pc, LOGGED_LONG, "box")]),
    ];
    card("What the colours mean", vec![tiles(280.0, SP4, groups.into_iter().map(|(h, l)| {
        let mut v = vec![text(h, SM, C::T2).strong().bot(SP2)];
        v.extend(l.into_iter().map(|(r, w, s)| swatch(r, w, s).bot(SP1)));
        col(v)
    }).collect())])
}

#[cfg(test)]
mod tests {
    use super::*;
    /// What only the owner can put back: one line that says what to do, no button, on every page; nothing when the list is empty.
    #[test]
    fn what_needs_the_owner_is_one_line_without_a_trip() {
        let of = |v: Value| stuck(&serde_json::json!({"could_not_undo": v}));
        let row = |exe: &str, action: Value, fix: &str| serde_json::json!({"exe": exe, "action": action, "fix": fix});
        assert!(of(serde_json::json!([])).is_empty() && stuck(&Value::Null).is_empty());
        let (prio, cores) = (row("a.exe", serde_json::json!({"restrain": "calm"}), "restart a.exe (its priority resets)"), row("a.exe", serde_json::json!({"cpu_sets": [1]}), "restart a.exe (its core choice resets)"));
        assert_eq!(of(serde_json::json!([prio, prio])), [("a.exe still runs with changed settings".to_string(), "Restart a.exe (its priority resets).".to_string())]);
        assert_eq!(of(serde_json::json!([prio, cores]))[0].1, "Restart a.exe: that resets all of it.");
        let b = row("b.exe", serde_json::json!({"priority": "low"}), "restart b.exe (its priority resets)");
        let p = row("c.exe", serde_json::json!("suspend"), "resume c.exe by hand or end it");
        let v = of(serde_json::json!([prio, cores, b, p]));
        assert_eq!(v, [("2 programs still run with changed settings".to_string(), "Restart them to reset them: a.exe, b.exe.".to_string()), ("c.exe is still paused".to_string(), "Resume c.exe by hand or end it.".to_string())]);
        // what the page says of several programs, and of one
        let cards = |v: Value| stuck_cards(&serde_json::json!({"could_not_undo": v})).into_iter().map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(cards(serde_json::json!([prio, b, p])), ["Paceline cannot set them back. Restart them to reset them: a.exe, b.exe.", "Paceline cannot set it back. Resume c.exe by hand or end it."]);
        assert_eq!(cards(serde_json::json!([prio, p]))[0], "Paceline cannot set it back. Restart a.exe (its priority resets).");
    }
    /// One question, then one restart, however often it is clicked while that runs.
    #[test]
    fn explorer_is_asked_for_once_and_restarted_once() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        static RAN: AtomicUsize = AtomicUsize::new(0);
        fn all(n: &Node, o: &mut String) {
            *o += &(n.words() + "\n");
            n.kids.iter().for_each(|k| all(k, o));
        }
        let read = |a: &App| {
            let mut o = String::new();
            all(&a.root, &mut o);
            o
        };
        for w in [366.0, 1040.0] {
            let was = RAN.load(SeqCst);
            let mut a = App::new(true, false, w);
            a.explorer = || {
                RAN.fetch_add(1, SeqCst);
                Ok("back".into())
            };
            a.l.sheet = Some(around::EXPLORER);
            a.build();
            assert!(a.rect("explorer-now").is_none());
            a.press("explorer-ask");
            assert!(read(&a).contains("open folder windows close") && !read(&a).contains("right now. A restart stops that"));
            a.press("explorer-cancel");
            assert!(a.rect("explorer-now").is_none() && !a.busy("explorer"));
            a.press("explorer-ask");
            a.l.explorer_copy = true;
            a.build();
            assert!(read(&a).contains("Explorer is copying, moving or deleting files right now"));
            assert_eq!(RAN.load(SeqCst), was, "asked, nothing done yet");
            a.press("explorer-now");
            assert!(a.busy("explorer") && read(&a).contains("Explorer is restarting."));
            // the button is off, and a click that was on its way does nothing twice
            a.press("explorer-ask");
            assert!(!a.l.explorer_ask);
            restart_explorer(&mut a);
            let t = std::time::Instant::now();
            while RAN.load(SeqCst) == was && t.elapsed().as_secs() < 10 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert_eq!(RAN.load(SeqCst), was + 1);
        }
    }
    /// Pausing jobs while a game runs is a choice: switched off, it asks for nothing. Calming that is off is still told.
    #[test]
    fn a_game_hold_switched_off_is_no_task() {
        let o = words_of(serde_json::json!({"modes": {"hold": "shadow", "restraint": "shadow"}, "promotion": {"auto": false, "forced_live": false}}), false);
        assert!(o.contains("Background calming is watching only") && !o.contains("Game hold is watching only"), "{o}");
    }
    fn words_of(status: Value, unread: bool) -> String {
        fn all(n: &Node, o: &mut String) {
            *o += &(n.words() + "\n");
            n.kids.iter().for_each(|k| all(k, o));
        }
        let mut a = App::new(true, false, 1040.0);
        (a.d.tried, a.d.up, a.d.ever, a.d.now) = (true, true, true, Some(1_800_000_000.0));
        a.d.reply = serde_json::json!({"status": status});
        a.d.ov = Arc::new(super::super::super::history::Overview { unread, ..Default::default() });
        // the orbit, and all that its tiles open
        let mut o = String::new();
        for i in std::iter::once(None).chain((0..around::SHEETS.len()).map(Some)) {
            a.l.sheet = i;
            a.build();
            all(&a.root, &mut o);
        }
        o
    }
    fn overloaded(kinds: &[&str]) -> Value {
        let t = 1_800_000_000 - 7_200;
        serde_json::json!({"modes": {"calm": "live", "restraint": "live", "hold": "live"}, "ts": 1_800_000_000, "cpu_total": 91, "choke": {"on": true, "active": ["cpu", "memory"], "cpu": 91, "free_mb": 3072, "pageins": 2345, "disk_queue": 0, "held": 412, "held_apps": 7, "for_game": [], "past": [],
            "now": {"ts": t, "end": 1_800_000_000, "kinds": kinds, "words": "the CPU is full (92%)", "calmed": ["node.exe (9 processes): 40% CPU"], "slowed": 14_350, "nothing": "", "paused": 0},
            "today": {"times": 1, "acted": 1, "nothing": 0, "held": 0, "already": 0, "games": 0, "secs": 7200, "slowed_secs": 7200, "late_before": null, "late_after": null}}})
    }
    /// An overload that lasts for hours: since when, what is short now, how many programs run slowed and did since it began.
    #[test]
    fn an_overload_that_lasts_is_told_with_its_numbers() {
        let o = words_of(overloaded(&["cpu", "memory"]), false);
        for w in ["Your PC is choking now, since ", "(2h00m).", "the CPU (91% in use) and memory (3.0 GB free, 2,345 pages a second read back from disk)", "Seen so far: the CPU was full (92%).", "412 programs run slowed now, 14,350 since it began", "your PC choked once, and still does since"] {
            assert!(o.contains(w), "{w}: {o}");
        }
        // it has room now and is on record still; then a full moment that is on no record: neither is a choke since a time
        let mut st = overloaded(&["cpu", "memory"]);
        st["cpu_total"] = 26.0.into();
        st["choke"]["pressing"] = serde_json::json!([]);
        let o = words_of(st.clone(), false);
        assert!(o.contains("and has room now.") && o.contains("your PC choked once") && !o.contains("still does since") && !o.contains("is choking now"), "{o}");
        st["cpu_total"] = 97.0.into();
        st["choke"]["now"] = Value::Null;
        let o = words_of(st, false);
        assert!(o.contains("Yes, once today.") && !o.contains("still does since") && !o.contains("is choking now"), "{o}");
        // an engine from before this one: no made-up number
        let mut st = overloaded(&["cpu"]);
        st["choke"]["now"].as_object_mut().unwrap().remove("slowed");
        let o = words_of(st, false);
        assert!(o.contains("Your PC is choking now, since") && !o.contains("since it began"));
    }
    /// What the log of a program says when it has no row, and when its rows are no changes of the usual kind.
    #[test]
    fn a_program_without_a_row_is_not_called_untouched() {
        let row = |kind: &str| super::super::super::history::open_row(&serde_json::json!({"kind": kind, "ts": 1_799_999_000, "exe": "a.exe", "pid": 5, "feature": "calm", "action": {"restrain": "calm"}}));
        let g = super::super::super::procs::Group { name: "a.exe".into(), ..Default::default() };
        let says = |unread: bool, rows: Vec<Arc<JRow>>, open: Vec<Arc<JRow>>, only: bool| {
            let mut a = App::new(true, false, 1040.0);
            a.d.now = Some(1_800_000_000.0);
            a.l.changes_only = only;
            a.d.ov = Arc::new(super::super::super::history::Overview { unread, rows, ..Default::default() });
            fn all(n: &Node) -> String {
                n.words() + "\n" + &n.kids.iter().map(all).collect::<String>()
            }
            all(&busy::timeline(&a, &g, &open, ""))
        };
        assert!(says(true, vec![], vec![], false).contains("Reading what was done."));
        assert!(says(false, vec![], vec![row("live")], false).contains("The change was made more than 8 days ago."));
        assert!(says(false, vec![], vec![], false).contains("Nothing done to a.exe is on record in the last 8 days."));
        let o = says(false, vec![row("ended")], vec![], true);
        assert!(o.contains("1 action, 1 change ") && !o.contains("No changes"), "{o}");
        assert!(says(false, vec![row("shadow")], vec![], true).contains("No changes: everything here was only logged"));
    }
    /// The files are not read yet: no "0" and no "nothing" for what is not known.
    #[test]
    fn nothing_is_called_none_before_the_files_are_read() {
        let none = ["nothing changed right now", "No actions in the last hour", "No changes in place", "No changes or undos in the last 24 h", "Nothing is changed right now", "Paceline: 0 changes"];
        let mut st = overloaded(&["cpu"]);
        // (412 programs run slowed, and no row says so yet)
        let held = words_of(st.clone(), false);
        for w in [none[0], none[2], none[4]] {
            assert!(!held.contains(w), "{w}");
        }
        st["choke"]["held"] = 0.into();
        let (before, after) = (words_of(st.clone(), true), words_of(st, false));
        for w in none {
            assert!(!before.contains(w) && after.contains(w), "{w}");
        }
    }
    #[test]
    fn a_stuck_app_is_told_as_seen() {
        let t = 1_800_000_000;
        let mut st = overloaded(&["memory"]);
        assert!(!words_of(st.clone(), false).contains("stop responding"));
        st["stuck"] = serde_json::json!({"now": {"ts": t - 12, "end": null, "exe": "one.exe", "pid": 5, "full": ["memory"], "words": null}, "past": [
            {"ts": t - 60, "end": t - 31, "exe": "", "pid": 0, "full": [], "how": "answered", "words": "it answered again"},
            {"ts": t - 90, "end": null, "exe": "two.exe", "pid": 6, "full": [], "how": "", "words": null},
            {"ts": t - 9 * 86_400, "end": t - 9 * 86_400 + 9, "exe": "old.exe", "pid": 7, "full": [], "words": "it was closed"}]});
        let o = words_of(st.clone(), false);
        for w in ["one.exe in front does not respond, since ", "(12s).", "The PC is short of memory too.", "Earlier today", "An app Windows did not name", "29s: it answered again.", "Its end was not seen", "changed nothing"] {
            assert!(o.contains(w), "{w}: {o}");
        }
        assert!(!o.contains("old.exe"));
        st["stuck"]["now"] = Value::Null;
        assert!(words_of(st.clone(), false).contains("Yes, 2 times today."));
        // more than the list holds: the engine's own count
        st["stuck"]["today"] = 45.into();
        st["stuck"]["past"] = (1..=20).map(|i| serde_json::json!({"ts": t - i * 30, "end": t - i * 30 + 9, "exe": "a.exe", "pid": i, "full": [], "words": "it was closed"})).collect::<Vec<_>>().into();
        let o = words_of(st.clone(), false);
        assert!(o.contains("Yes, 45 times today.") && o.contains("41 earlier ones in the Decisions log."), "{o}");
        // the engine's count is of yesterday, and one app went over midnight
        st["stuck"]["past"] = serde_json::json!([{"ts": t - 60, "end": t - 31, "exe": "a.exe", "pid": 1, "full": [], "words": "it was closed"}, {"ts": t - 2 * 86_400, "end": t - 2 * 86_400 + 9, "exe": "b.exe", "pid": 2, "full": [], "words": "it was closed"}]);
        assert!(words_of(st, false).contains("Yes, once today."));
    }
    #[test]
    fn an_old_fan_warning_goes_with_its_plugin() {
        let bus = |age: f64| serde_json::json!({"signals": {"fans.warnings": {"value": [{"level": "warn", "message": "hot"}], "from": "fans", "age_s": age}}});
        assert_eq!(fan_warnings(&bus(5.0), true), ["hot"]);
        assert!(fan_warnings(&bus(5.0), false).is_empty(), "the plugin is off");
        assert!(fan_warnings(&bus(91.0), true).is_empty(), "the plugin has stopped");
        assert!(fan_warnings(&serde_json::json!({"signals": {}}), true).is_empty());
    }
}
