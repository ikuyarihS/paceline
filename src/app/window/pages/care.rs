//! Your background jobs (the servers among them, and the limit on heavy starts), and what holds the memory: the biggest
//! programs, and the ones that take more and more. Data: the engine's status (job_list, start_limit, leaks), and
//! data\choices.json through paceline.exe for what the owner chose.
use super::super::charts::*;
use super::*;
use crate::base::{f, s};
use crate::rules::run;
use paceline::leaks::{when, Leak, What};
use serde_json::json;

/// Runs one of paceline.exe's own commands and says how it went; `then` puts the choice into what is shown at once.
fn choose(a: &mut App, args: Vec<String>, done: String, then: impl FnOnce(&mut App) + Send + 'static) {
    a.act("care", move || run(&args.iter().map(|x| x.as_str()).collect::<Vec<_>>()), move |a, r| {
        if r.ok {
            then(a);
        }
        say(a, if r.ok { done } else { format!("Not saved: {}", r.message()) });
        data::lists_now();
    });
}

// ---------- your jobs ----------

fn mark(a: &mut App, id: String, name: String, keep: bool) {
    let args = if keep { vec!["jobs".into(), "never-pause".into(), id.clone(), name.clone()] } else { vec!["jobs".into(), "may-pause".into(), id.clone()] };
    let done = if keep { format!("{name} is never paused from now on, also not while you play.") } else { format!("{name} is paused again while you play.") };
    choose(a, args, done, move |a| {
        let l = &mut a.d.reply["status"]["job_list"];
        if let Some(x) = l["servers"].as_array_mut().into_iter().flatten().find(|x| x["id"] == id.as_str()) {
            x["kept"] = keep.into();
        }
        if let Some(m) = l["marks"].as_array_mut() {
            m.retain(|x| x["id"] != id.as_str());
        }
    });
}
/// The jobs that run now: each server on its own line with its port, the others by program.
pub fn jobs_card(a: &App, st: &Value) -> Option<Node> {
    let l = &st["job_list"];
    let (servers, jobs, marks) = (list(&l["servers"]), list(&l["jobs"]), list(&l["marks"]));
    if servers.is_empty() && jobs.is_empty() && marks.is_empty() {
        return None;
    }
    let mut v = Vec::new();
    for x in servers {
        let (id, kept, paused) = (s(&x["id"]).to_string(), yes(&x["kept"]), yes(&x["paused"]));
        let name = s(&x["name"]).to_string();
        let full = if s(&x["exe"]).to_lowercase().starts_with(&name.to_lowercase()) { s(&x["exe"]).to_string() } else { format!("{name} ({})", s(&x["exe"])) };
        let port = num(&x["port"]).map_or("no port yet".into(), |p| format!("port {p:.0}"));
        let sub = match (kept, paused) {
            (true, _) => "Never paused, also not while you play.",
            (_, true) => "Paused while your game runs. It is among the first to go on after it.",
            _ => "Paused only while a game runs, and among the first to go on after it.",
        };
        let n = full.clone();
        let button = secondary(&format!("serve-{id}"), if kept { "Pause it in games again" } else { "Never pause this" }, move |a| mark(a, id.clone(), n.clone(), !kept)).name(format!("{}: {full}", if kept { "Pause it in games again" } else { "Never pause this" })).off(a.busy("care"));
        let words = col(vec![wrap(SP2, SP1, vec![text(full, MD, C::T1).strong(), chip(if paused { C::Warn } else { C::Acc }, &format!("Server, {port}"))]), text(sub, SM, C::T2).top(SP1)]);
        v.push(if a.narrow() { col(vec![words, button.top(SP2)]) } else { row(SP4, vec![words.star().mid(), button.mid()]) }.pad(0.0, SP2, 0.0, SP2).under(true));
    }
    for x in marks {
        let (id, name) = (s(&x["id"]).to_string(), s(&x["name"]).to_string());
        let n = name.clone();
        let button = secondary(&format!("serve-{id}"), "Take the mark back", move |a| mark(a, id.clone(), n.clone(), false)).name(format!("Take the mark back: {name}")).off(a.busy("care"));
        let words = col(vec![text(name, MD, C::T1).strong(), text("Marked never pause. It does not run now.", SM, C::T2).top(SP1)]);
        v.push(if a.narrow() { col(vec![words, button.top(SP2)]) } else { row(SP4, vec![words.star().mid(), button.mid()]) }.pad(0.0, SP2, 0.0, SP2).under(true));
    }
    if !jobs.is_empty() {
        let n = jobs.iter().map(|j| f(&j["n"]) as usize).sum::<usize>() + f(&l["more"]) as usize;
        let paused = jobs.iter().map(|j| f(&j["paused"]) as usize).sum::<usize>();
        let names: Vec<String> = jobs.iter().map(|j| format!("{}{}", s(&j["exe"]), match f(&j["n"]) as usize { 1 => String::new(), n => format!(" ({n})") })).collect();
        let more = f(&l["more"]) as usize;
        v.push(said(&format!("{}{}:", count(n, if servers.is_empty() { "job" } else { "other job" }), if paused > 0 { format!(", {paused} paused now") } else { String::new() }), &format!("{}{}.", names.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() }), SM, C::T1).top(SP2));
    }
    if !servers.is_empty() {
        v.push(text("A server is a program that keeps a page open for you, such as a localhost app. It never waits for RAM and is not paused when the PC is busy.", XS, C::T3).top(SP2));
    }
    Some(card("Your background jobs", v))
}

/// The switch of the limit on heavy starts, for the page Your rules. None: an older paceline.exe that knows nothing of it.
pub fn limit_card(a: &App) -> Option<Node> {
    let c = a.d.rules.as_ref().map(|d| &d["choices"]).filter(|c| c.is_object())?;
    let on = yes(&c["start_limit"]);
    let l = &status(a)["start_limit"];
    // a test has the say while it runs, whatever the switch says
    let tested = l["test"].is_object();
    let secs = num(&c["start_wait_secs"]).unwrap_or(45.0);
    let now = if let Some(w) = c["warning"].as_str() {
        format!("Warning: {w}.")
    } else if !on && !tested {
        "Off. Every job starts at once, however little RAM is free.".into()
    } else if !l.is_object() {
        "On.".into()
    } else if !yes(&l["on"]) {
        "On, with nothing to do: no background jobs are set up on this PC.".into()
    } else {
        let (n, w) = (f(&l["waits"]) as usize, f(&l["waiting"]) as usize);
        let told = if n == 0 { "No job had to wait since Paceline started.".into() } else { format!("{} waited since Paceline started, {} in all.", count(n, "start"), dur(f(&l["waited_secs"]))) };
        let test = &l["test"];
        let test = if tested { format!(" Being tested: on and off in turns of {:.0} minutes, {} now. After the test it is {}, and the switch ends the test.", f(&test["minutes"]), if yes(&test["on"]) { "on" } else { "off" }, if on { "on" } else { "off" }) } else { String::new() };
        format!("{}{told}{}{test}", if on { "On. " } else { "Only for the test now. " }, if w > 0 { format!(" {} now.", count2(w, "waits", "wait")) } else { String::new() })
    };
    let desc = format!("When RAM is short, a new heavy job (a build, a test run, a browser without a window) waits at its start until there is room, {secs:.0} seconds at most. One heavy job always runs, a job that runs is never paused for this, and your own programs never wait.");
    Some(card("Your background jobs", vec![
        setting("start-limit", "Heavy jobs wait for RAM", &desc, on, a.busy("care"), |a, on| {
            choose(a, vec!["jobs".into(), "limit".into(), if on { "on" } else { "off" }.into()], if on { "Heavy jobs wait for RAM from now on." } else { "Heavy jobs no longer wait. The ones that wait now go on." }.into(), move |a| {
                if let Some(d) = &mut a.d.rules {
                    d["choices"]["start_limit"] = on.into();
                }
            })
        }),
        text(now, SM, C::T1).live(),
    ]))
}

// ---------- the memory ----------

/// The leaks to show: what still grows and is not ignored.
pub fn leaks(st: &Value) -> Vec<Leak> {
    let no = names(&st["leaks"]["ignored"]);
    list(&st["leaks"]["list"]).iter().filter_map(|l| serde_json::from_value::<Leak>(l.clone()).ok()).filter(|l| !no.iter().any(|n| n.eq_ignore_ascii_case(&l.who()))).collect()
}
/// Title, what it does, where to act: (words, program to open).
pub fn leak_words(l: &Leak, now: f64) -> (String, String, (&'static str, &'static str)) {
    let place = if l.service && l.what != What::Processes { ("Open Services", "services.msc") } else { ("Open Task Manager", "taskmgr.exe") };
    (cap(&format!("{} keeps growing", l.name())), format!("{} {}", l.words(&when(l.since, now as u64)), l.advice()), place)
}
pub fn ignore(a: &mut App, who: &str, yes: bool) {
    let w = who.to_string();
    choose(a, vec!["leaks".into(), if yes { "ignore" } else { "watch" }.into(), w.clone()], if yes { format!("Paceline tells you no more when {w} grows. Undo it under What holds the most memory.") } else { format!("Paceline tells you again when {w} keeps growing.") }, move |a| {
        let l = &mut a.d.reply["status"]["leaks"]["ignored"];
        let mut v = names(l);
        v.retain(|x| !x.eq_ignore_ascii_case(&w));
        if yes {
            v.push(w);
        }
        *l = json!(v);
    });
}
/// Opens one of Windows' own tools, where the owner acts himself.
pub fn open_tool(what: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let (verb, file) = (crate::base::ids("open"), crate::base::ids(what));
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
}
/// The biggest programs in memory, each with everything it started; and the programs nothing is told of.
pub fn ram_card(a: &App, st: &Value) -> Option<Node> {
    let l = &st["leaks"];
    let (top, no) = (list(&l["top"]), names(&l["ignored"]));
    if top.is_empty() && no.is_empty() {
        return None;
    }
    let total = num(&st["ram"]["total_mb"]).unwrap_or(0.0);
    let max = top.first().map_or(1.0, |x| f(&x[1]));
    let grows: Vec<Leak> = leaks(st);
    let mut v = vec![text("Each program with everything it started, looked at once a minute.", SM, C::T2).m(0.0, -SP2, 0.0, SP3)];
    for x in top {
        let (name, mb, n) = (s(&x[0]).to_string(), f(&x[1]), f(&x[2]) as usize);
        let mut r = vec![Run { text: name.clone(), strong: true, role: None }];
        if n > 1 {
            r.push(Run { text: format!(" {}", count(n, "process").replace("processs", "processes")), strong: false, role: Some(C::T2) });
        }
        if grows.iter().any(|g| g.exe.eq_ignore_ascii_case(&name)) {
            r.push(Run { text: "  keeps growing".into(), strong: true, role: Some(C::Warn) });
        }
        let bar = share_bar(vec![(C::CatSystem, mb)], max, 6.0).name(format!("{name}: {}", gb(mb)));
        let size = text(ink(part_ink(mb, total), gb(mb)), SM, C::T1).one().tab().al(Al::Right).w(64.0).mid();
        v.push(if a.narrow() {
            // the name needs the width: its bar stands under it
            col(vec![row(SP3, vec![runs(r, SM, C::T1).star().mid(), size]), bar.top(SP1)]).pad(0.0, SP1, 0.0, SP1)
        } else {
            row(SP3, vec![runs(r, SM, C::T1).star().mid(), bar.w(160.0).mid(), size]).min(26.0)
        });
    }
    for w in no {
        let k = w.clone();
        v.push(row(SP3, vec![text(format!("Not told of any more: {w}"), SM, C::T2).star().mid(), link(&format!("leak-watch-{w}"), "Tell me again", move |a| ignore(a, &k, false)).off(a.busy("care")).mid()]).top(SP2));
    }
    Some(card("What holds the most memory", v))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_leak_says_what_how_much_since_when_how_fast_and_what_to_do() {
        std::env::set_var("PACELINE_UTC_OFFSET_SECS", "0");
        let st = json!({"leaks": {"ignored": ["old.exe"], "list": [
            {"exe": "svchost.exe", "pid": 900, "created": 5, "what": "memory", "services": ["AppXSvc"], "service": true, "since": 1_798_280_000u64, "from": 900.0, "now": 11_000.0, "per_hour": 450.0},
            {"exe": "Old.exe", "pid": 9, "what": "handles", "since": 5, "from": 1.0, "now": 9000.0, "per_hour": 900.0},
            {"exe": "tool.exe", "pid": 0, "what": "processes", "since": 1_798_280_000u64, "from": 8.0, "now": 40.0, "per_hour": 6.0},
            {"broken": 1}]}});
        let l = leaks(&st);
        assert_eq!(l.len(), 2, "the ignored one and the unreadable one are not shown");
        let (t, w, p) = leak_words(&l[0], 1_798_290_000.0);
        assert_eq!(t, "The Windows service AppXSvc (svchost.exe) keeps growing");
        assert!(w.contains("10.7 GB now, 900 MB at 10:13, about 450 MB more every hour") && w.contains("Restart that service"), "{w}");
        assert_eq!((p.1, leak_words(&l[1], 0.0).2 .1), ("services.msc", "taskmgr.exe"));
    }
}
