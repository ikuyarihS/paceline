//! Plugins: one card per plugin (on/off, what it sees now, what it costs, what it changes and how that is undone), the
//! Memory plugin's card, and the bus's signals live. Data: the tray program's own bus, so the page works while the engine
//! is stopped; data\memory.json for the memory card.
use super::*;
use crate::base::{f, s};
use crate::{plugins, rules};

/// One plugin's own signal in words: "CPU temperature", "83 C". None: not shown.
pub fn signal(name: &str, v: &Value) -> Option<(String, String)> {
    let n0 = || num(v).map_or("-".into(), |x| format!("{x:.0}"));
    let is = |y: &str, n: &str| v.as_bool().map_or("-".into(), |b| if b { y.to_string() } else { n.to_string() });
    let known = |t: String| if v.is_null() { "Not known".into() } else { t };
    let (k, t) = match name {
        "temps.cpu" => ("CPU temperature", known(num(v).map_or("-".into(), |t| ink(charts::temp_role(charts::Sensor::Cpu, t), format!("{t:.0} °C"))))),
        "temps.gpu" => ("GPU temperature", known(num(v).map_or("-".into(), |t| ink(charts::temp_role(charts::Sensor::Gpu, t), format!("{t:.0} °C"))))),
        "fans.profile" => ("Fan profile", or(v, "Not known").into()),
        "fans.speeds" => ("Fan speeds", v.as_object().filter(|o| !o.is_empty()).map_or("None reported".into(), |o| o.iter().map(|(k, x)| format!("{k} {} rpm", num(x).map_or("-".into(), |r| format!("{r:.0}")))).collect::<Vec<_>>().join(", "))),
        "fans.warnings" if v.is_null() => ("Fan app warnings", "Nothing to read from the fan app".into()),
        "fans.warnings" => {
            let w: Vec<&str> = list(v).iter().filter_map(|x| x["message"].as_str()).collect();
            ("Fan app warnings", match w.len() {
                0 => "None".into(),
                1 => w[0].into(),
                n => format!("{n}: {}", w[0]),
            })
        }
        "fans.app_running" if v.is_null() => ("Fan app", "Not found. Start the fan app, or turn on its \"Start with Windows\".".into()),
        "fans.app_running" => ("Fan app", is("Running", "Wrote nothing in the last 2 minutes")),
        "fans.control" => ("Fan speed set by", fan_control(v).unwrap_or("Not known".into())),
        "game.active" => ("Game in front", or(v, "None").into()),
        "load" => ("PC load", num(v).map_or("-%".into(), charts::load_pct)),
        "recording.active" => ("Recording", is("Yes", "No")),
        "recording.write_kbps" => ("Writing to disk", if v.is_null() { "-".into() } else { format!("{} KB/s", n0()) }),
        "recbox.running" => ("RecBox", is("Running", "Not running")),
        "recording.pid" => return None,
        _ => return Some((name.into(), if v.is_null() { "-".into() } else { v.to_string() })),
    };
    Some((k.into(), t))
}
/// The same on this page: the PC's load is the number and the colour that every page has, not the one the bus heard a moment ago.
fn told(a: &App, name: &str, v: &Value) -> Option<(String, String)> {
    let (k, t) = signal(name, v)?;
    if name != "load" {
        return Some((k, t));
    }
    Some((k, around::load_now(a).map_or("No reading now".into(), |p| ink(around::cpu_ink(a), format!("{p:.0}%")))))
}
/// Who runs the fan, in one plain sentence; None when the fan app left no log.
fn fan_control(v: &Value) -> Option<String> {
    v.as_object()?;
    if v["by"] == "firmware" {
        return Some("The firmware: the fan app sets no fan speed here, so the PC runs the fan itself.".into());
    }
    let Some(rpm) = num(&v["rpm"]).map(|r| format!("{r:.0} rpm")) else { return Some("The fan app: each fan by its own curve.".into()) };
    Some(if yes(&v["pinned"]) { format!("The fan app: pinned at {rpm}.") } else { format!("The fan app: {rpm} now.") })
}
/// It published within the last 15 seconds.
pub fn live(a: &App, name: &str) -> bool {
    a.d.bus.as_ref().and_then(|b| num(&b["plugins"][name]["age_s"])).is_some_and(|x| x < 15.0)
}
/// Switched on and published lately: the bus keeps the last values of one that is off or has stopped.
pub fn runs(a: &App, name: &str) -> bool {
    live(a, name) && plugins::all().iter().any(|p| p.name == name && plugins::is_on(p))
}

pub fn page(a: &App) -> Node {
    let none = Value::Null;
    let bus = a.d.bus.as_ref().unwrap_or(&none);
    let all = plugins::all();
    let running = all.iter().filter(|p| live(a, &p.name)).count();
    // one read of plugins.json for the whole page
    let switches = plugins::switches();
    let mut v = vec![card("Plugins", vec![text(format!("Each plugin is its own program. {running} of {} running. They only publish and read signals on Paceline's bus (127.0.0.1:{}); none calls another, and each works alone.", count(all.len(), "plugin"), crate::base::bus_port()), SM, C::T2)])];
    for p in &all {
        let (on, up) = (switches.is_on(p), live(a, &p.name));
        let tag = if !on {
            state_tag(C::Watch, "Off")
        } else if up {
            state_tag(C::Acc, "Running")
        } else if p.is_engine() && a.d.up {
            state_tag(C::Warn, "Running, not on the bus")
        } else {
            state_tag(C::Warn, "Not responding")
        };
        let mut sees: Vec<Node> = p.publishes.iter().filter(|k| on && up && bus["signals"][k.as_str()]["from"] == p.name.as_str()).filter_map(|k| told(a, k, &bus["signals"][k.as_str()]["value"])).map(|(k, t)| row2(&k, t)).collect();
        if sees.is_empty() {
            sees.push(text(if !on { "Nothing: it is off." } else if up { "Nothing yet." } else { "Nothing: no word from it lately." }, SM, C::T2));
        }
        let me = &bus["plugins"][p.name.as_str()];
        let cost = if up { format!("Costs {} CPU and {} of memory.", num(&me["cpu_pct"]).map_or("-".into(), |x| ink(charts::budget_ink(x, overview::BUDGET_CPU), format!("{x:.2}%"))), num(&me["ram_mb"]).map_or("-".into(), |x| ink(charts::budget_ink(x, overview::BUDGET_RAM), format!("{x:.0} MB")))) } else { "Costs nothing while it is not running.".into() };
        let (q, key) = (p.clone(), format!("plug-{}", p.name));
        v.push(plugin_card(&p.title, tag, ctl(Look::Switch, &key.clone(), &p.title, move |a| set_plugin(a, &key, q.clone(), !on)).on(on).off(a.busy(&format!("plug-{}", p.name))), vec![], &p.description, sees, cost, &format!("{}.", p.changes), &format!("{}.", p.undo), vec![]));
    }
    v.push(memory_card(a));
    // a program without a plugin file may publish too: it is listed
    let quiet: Vec<&str> = all.iter().filter(|p| !(live(a, &p.name) && switches.is_on(p))).map(|p| p.name.as_str()).collect();
    let mut sig: Vec<Node> = bus["signals"].as_object().into_iter().flatten().filter(|(_, x)| !quiet.iter().any(|n| x["from"] == *n)).filter_map(|(k, x)| Some((k, x, told(a, k, &x["value"])?))).map(|(k, x, (label, t))| col(vec![said(&label, &t, MD, C::T1), text(format!("{k} from {}, {} ago", or(&x["from"], "?"), dur(f(&x["age_s"]))), SM, C::T3)]).bot(SP2)).collect();
    if sig.is_empty() {
        sig.push(text("No signal yet: plugins publish within a few seconds of starting.", SM, C::T2));
    }
    v.push(card("Signals on the bus, live", sig));
    colg(SP4, v)
}

#[allow(clippy::too_many_arguments)]
fn plugin_card(title: &str, tag: Node, sw: Node, state: Vec<Node>, desc: &str, sees: Vec<Node>, cost: String, changes: &str, undo: &str, more: Vec<Node>) -> Node {
    let mut v = vec![row(SP4, vec![row(SP3, vec![text(title, MD, C::T1).strong().one().head(2).mid(), tag.mid()]).star().mid(), sw])];
    v.extend(state);
    v.push(text(desc, SM, C::T2).m(0.0, SP1, 0.0, SP3));
    v.push(text("Sees now", SM, C::T2).strong().bot(SP1));
    v.push(col(sees).bot(SP3));
    if !cost.is_empty() {
        v.push(text(cost, SM, C::T2).bot(SP2));
    }
    v.push(said("Changes:", changes, SM, C::T2));
    v.push(said("Undo:", undo, SM, C::T2).m(0.0, SP1, 0.0, SP2));
    v.extend(more);
    card("", v)
}

fn set_plugin(a: &mut App, key: &str, p: plugins::Plugin, on: bool) {
    let title = p.title.clone();
    a.act(key, move || {
        // the Process plugin is the engine: its switch is the Paceline on/off switch too
        if p.is_engine() {
            let (ok, words) = if on { switch::turn_on() } else { switch::turn_off() };
            return (!ok).then_some(words);
        }
        let ok = plugins::save(&p, on);
        crate::hub::tell(crate::hub::WM_NUDGE);
        (!ok).then(|| "its setting could not be saved".to_string())
    }, move |a, why| {
        let words = match why {
            Some(w) => format!("Could not turn {title} {}: {}.", if on { "on" } else { "off" }, w.trim_end_matches('.')),
            None if on => format!("{title} turned on."),
            None => format!("{title} turned off."),
        };
        say(a, words)
    });
}

// ---------- the Memory plugin ----------

pub const SETUP_DONE: &str = "Set up. The Memory plugin starts within a few seconds.";
/// The engine wrote memory.json with its helper set up.
fn set_up(m: &Value) -> bool {
    yes(&m["helper"])
}
/// The engine has not written memory.json for 5 minutes: what it last said may be old; never a reason to set up again.
/// The Memory plugin works now.
pub fn memory_live(a: &App) -> bool {
    a.d.memory.as_ref().is_some_and(|m| set_up(m) && !stale(m, a.time()))
}
fn stale(m: &Value, now: f64) -> bool {
    now - ts(m) >= 300.0
}
fn stale_words(m: &Value, now: f64) -> String {
    format!("Paceline's engine last reported {}: nothing is purged until it runs again.", ago(ts(m), now))
}
fn mb(v: f64) -> String {
    gb(v)
}
/// What the helper's purges released (cached file data dropped, never "memory saved").
struct Released {
    measures: bool,
    today: f64,
    total: f64,
    since: f64,
    purges: usize,
    last: f64,
}
impl Released {
    fn of(m: &Value, now: f64) -> Released {
        let h = &m["helper_status"];
        // an older helper moved last_ts on a failed try too: then the last purge that worked is not known
        let failed = h["last_ok"] == false && num(&h["last_try_ts"]).is_none();
        let l = local(now);
        Released { measures: yes(&h["measures"]), today: f(&h["released_days"][format!("{:04}-{:02}-{:02}", l.y, l.mo, l.d)]), total: f(&h["released_mb"]), since: f(&h["released_since"]), purges: f(&h["purges"]) as usize, last: if failed { 0.0 } else { f(&h["last_ts"]) } }
    }
    /// Amounts with no purge count: the helper's count was lost, its amounts were not.
    fn lost(&self) -> bool {
        self.purges == 0 && self.since > 0.0
    }
}
fn rule(m: &Value) -> String {
    // no figure from the engine yet: no guess
    let free = num(&m["threshold_mb"]).filter(|t| *t > 0.0).map_or("low".into(), |t| format!("under {}", mb(t)));
    format!("Frees the standby list when it is over {} and free memory is {free}, checked every {:.0} s, so games do not stutter when Windows' file cache fills memory.", mb(num(&m["standby_min_mb"]).unwrap_or(1024.0)), num(&m["poll_secs"]).unwrap_or(5.0))
}
/// The Overview's line about it, under "What uses the memory now".
pub fn memory_line(a: &App) -> String {
    let (Some(m), now) = (&a.d.memory, a.time()) else { return "Memory plugin: waiting for Paceline's engine.".into() };
    if yes(&m["enabled_off"]) {
        return "Memory plugin is off: it drops no cached file data.".into();
    }
    if !set_up(m) {
        return "Memory plugin needs its one-time admin setup (Plugins > Memory): it drops nothing until then.".into();
    }
    if stale(m, now) {
        return format!("Memory plugin: {}", stale_words(m, now));
    }
    let r = Released::of(m, now);
    let last = if r.last <= 0.0 { String::new() } else { format!(", the last {}{}", if now - r.last < 3600.0 { "" } else { "on " }, ago(r.last, now)) };
    let purges = if r.lost() { String::new() } else if r.purges == 0 { "No purges yet.".into() } else { format!("{}{last}.", count(r.purges, "purge")) };
    if !r.measures {
        return format!("{purges} How much they released is not measured by this helper version: Set up again on Plugins > Memory.");
    }
    let rel = if r.since > 0.0 { format!("Released {} today, {} since {} (cached file data dropped). ", mb(r.today), mb(r.total), month_day(r.since)) } else { "Released: nothing measured yet. ".into() };
    (rel + &purges).trim_end().to_string()
}

fn memory_card(a: &App) -> Node {
    let (none, now) = (Value::Null, a.time());
    let m = a.d.memory.as_ref().unwrap_or(&none);
    let (there, off) = (m.is_object(), yes(&m["enabled_off"]));
    let old = there && set_up(m) && stale(m, now);
    let helper = there && set_up(m) && !old;
    let h = &m["helper_status"];
    let r = Released::of(m, now);
    let old_helper = helper && !r.measures;
    let tag = if off {
        state_tag(C::Watch, "Off")
    } else if helper {
        state_tag(C::Acc, "Running")
    } else if !there || old {
        state_tag(C::Warn, "Not responding")
    } else {
        state_tag(C::Warn, "Needs setup")
    };
    // the state in a sentence only when it says more than the tag
    let state = if off || helper { vec![] } else { vec![text(if !there { "Waiting for Paceline's engine.".into() } else if old { stale_words(m, now) } else { "Needs one-time admin setup: does nothing until then.".into() }, SM, C::T1).top(SP1)] };
    let mut sees = Vec::new();
    if !off {
        if let Some(x) = num(&m["standby_mb"]) {
            sees.push(row2("Standby list", mb(x)));
        }
        if let Some(x) = num(&m["free_mb"]) {
            sees.push(row2("Free memory", num(&m["total_mb"]).filter(|t| *t > 0.0).map_or(mb(x), |t| format!("{} of {}", ink(num(&m["used_mb"]).map_or(C::T1, |u| charts::ram_ink(u / t * 100.0)), mb(x)), mb(t)))));
        }
        if helper {
            let man = f(&h["manual"]) as usize;
            sees.push(row2("Purges", if r.lost() { "Not known, the count was lost".into() } else { format!("{} so far{}", r.purges, if man + f(&h["auto"]) as usize == r.purges { format!(" ({man} by hand)") } else { String::new() }) }));
            sees.push(row2("Last purge", if r.last > 0.0 { ago(r.last, now) } else if r.purges == 0 && !r.lost() { "None yet".into() } else { "Not known".into() }));
            if r.measures {
                sees.push(row2("Released today", if r.since > 0.0 { format!("{} of cached file data", mb(r.today)) } else { "Nothing yet".into() }));
                sees.push(row2("Released in total", if r.since > 0.0 { format!("{} since {}", mb(r.total), month_day(r.since)) } else { "Nothing yet".into() }));
            } else {
                sees.push(row2("Released", "Not measured by this helper version. Set up again to measure it.".into()));
            }
            if h["last_ok"] == false && !s(&h["last_error"]).is_empty() {
                sees.push(row2("Last try", format!("Failed: {}", s(&h["last_error"]))));
            }
            // does a clean help on this PC (src/memory.rs CleanStudy)
            let c = &status(a)["cleaner"];
            if c.is_object() {
                if let Some(t) = c["result"]["text"].as_str() {
                    sees.push(row2("Does cleaning help?", t.into()));
                }
                sees.push(row2("Measurement", if !yes(&c["on"]) { "Off (settings file: pressure, measure_cleaner)." } else if yes(&c["measuring"]) { "Running now: RAM is over 80% full, so one clean in ten is left out at random to compare." } else { "Waits until RAM is over 80% full. Then one clean in ten is left out to compare." }.into()));
            }
        }
    }
    if sees.is_empty() {
        sees.push(text(if off { "Nothing: it is off." } else { "Nothing yet." }, SM, C::T2));
    }
    let cost = if !there || off { String::new() } else { format!("Costs {} CPU and {} of memory. Budget: {:.2}% CPU; it checks less often if it goes over.{}", ink(charts::budget_ink(f(&m["cost_pct"]), num(&m["budget_pct"]).unwrap_or(0.5)), format!("{:.2}%", f(&m["cost_pct"]))), { let x = if helper { f(&h["ram_mb"]) } else { 0.0 }; ink(charts::budget_ink(x, overview::BUDGET_RAM), format!("{x:.0} MB")) }, num(&m["budget_pct"]).unwrap_or(0.5), if yes(&m["paused_by_learner"]) { " Paused now: Learning is testing this game without it." } else { "" }) };
    let mut btns = Vec::new();
    // an older helper answers but does not measure what it releases: setting up again installs this version
    if !(helper && !old_helper || old) {
        btns.push(primary("mem-setup", if old_helper { "Set up again (admin, once)" } else { "Set up (admin, once)" }, setup).off(a.busy("mem-setup")));
    }
    btns.push(secondary("mem-free", "Free memory now", free_now).off(!helper || a.busy("mem-free")));
    let mut more = vec![wrap(SP2, SP2, btns).m(0.0, SP2, 0.0, SP2)];
    // "Set up." has done its work once the helper answers
    if !a.l.mem_say.is_empty() && !(helper && a.l.mem_say == SETUP_DONE) {
        more.push(text(a.l.mem_say.clone(), SM, C::T1).live().bot(SP2));
    }
    more.push(text("Not copied: the timer resolution switch. Windows 11 ignores a timer request made for the whole PC by a background program, so it would do nothing.", XS, C::T3));
    let sw = ctl(Look::Switch, "mem-switch", "Memory", move |a| {
        let on = off;
        a.act("mem-switch", move || rules::run(&["memory", if on { "on" } else { "off" }]), move |a, r| {
            a.l.mem_say = if !r.ok { format!("Not changed: {}", r.message()) } else if on { "Memory turned on.".into() } else { "Memory turned off: it frees nothing until you turn it on.".into() };
            if r.ok {
                if let Some(m) = &mut a.d.memory {
                    m["enabled_off"] = (!on).into();
                }
            }
        })
    })
    .on(!off)
    .off(a.busy("mem-switch"));
    let about = format!("{}{}", rule(m), if off { " Off unless you switch it on: on the PC it was tested on it caused more reads from the disk." } else { "" });
    plugin_card("Memory", tag, sw, state, &about, sees, cost, "purges Windows' standby list (file data cached in memory) through its helper service, when the rule above is met or you press Free memory now.", "nothing to undo: a purge only drops cached file data, which Windows reads from disk again when it is next needed. Switch it off to stop purging.", more)
}
fn setup(a: &mut App) {
    a.act("mem-setup", || {
        let exe = crate::base::dir().join("paceline-memsvc.exe");
        if !exe.exists() {
            return "paceline-memsvc.exe is not next to PacelineApp.exe.".to_string();
        }
        match run_as_admin(&exe.to_string_lossy(), "install") {
            Ok(Some(0)) => SETUP_DONE.into(),
            Ok(_) => "Setup did not finish.".into(),
            Err(()) => "Setup cancelled: Windows asked for admin rights and they were not given.".into(),
        }
    }, |a, t| a.l.mem_say = t);
}
/// Runs a program through Windows' admin question and waits up to a minute: its exit code; Err when it was refused.
fn run_as_admin(exe: &str, args: &str) -> Result<Option<u32>, ()> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    let (verb, file, par) = (crate::base::ids("runas"), crate::base::ids(exe), crate::base::ids(args));
    unsafe {
        let mut e: SHELLEXECUTEINFOW = std::mem::zeroed();
        e.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        (e.fMask, e.lpVerb, e.lpFile, e.lpParameters) = (SEE_MASK_NOCLOSEPROCESS, verb.as_ptr(), file.as_ptr(), par.as_ptr());
        if ShellExecuteExW(&mut e) == 0 {
            return Err(());
        }
        if e.hProcess.is_null() {
            return Ok(None);
        }
        let mut code = 1;
        let done = WaitForSingleObject(e.hProcess, 60_000) == WAIT_OBJECT_0 && GetExitCodeProcess(e.hProcess, &mut code) != 0;
        CloseHandle(e.hProcess);
        Ok(done.then_some(code))
    }
}
fn free_now(a: &mut App) {
    a.act("mem-free", || {
        let Ok(r) = paceline::bus::http(paceline::memory::HELPER_PORT, "POST", "/purge?why=manual", "", 15) else { return "The memory helper did not answer. Set it up first.".to_string() };
        let o: Value = serde_json::from_str(&r).unwrap_or_default();
        if yes(&o["last_ok"]) { format!("Standby list freed. {} so far.", count(f(&o["purges"]) as usize, "purge")) } else { format!("Not freed: {}.", or(&o["last_error"], "the helper did not say why")) }
    }, |a, t| a.l.mem_say = t);
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A fan app that is not found: what to do, and no good news from what was not read.
    #[test]
    fn a_fan_app_that_is_not_found_says_what_to_do() {
        let v = paceline::plugins::fans::not_found();
        let t = |k: &str| signal(k, v.get(k).unwrap()).unwrap().1;
        let (app, warn) = (t("fans.app_running"), t("fans.warnings"));
        assert!(app.contains("Start the fan app") && app.contains("\"Start with Windows\""), "{app}");
        assert!(warn != "None" && warn.contains("othing to read"), "{warn}");
        // found, and it has no status file: not read either
        let v = paceline::plugins::fans::signals(None, None, None, None, false);
        assert_eq!(signal("fans.warnings", &v["fans.warnings"]).unwrap().1, warn);
        assert_eq!(signal("fans.warnings", &serde_json::json!([])).unwrap().1, "None", "read, and there is none");
    }
    #[test]
    fn the_cleaner_names_its_own_limit_and_never_half_of_the_ram() {
        let r = |v: Value| rule(&v);
        assert!(r(serde_json::json!({"threshold_mb": 2023, "standby_min_mb": 1024, "poll_secs": 5})).contains("free memory is under 2.0 GB"));
        assert!(r(Value::Null).contains("free memory is low") && !r(Value::Null).contains("half"));
    }
}
