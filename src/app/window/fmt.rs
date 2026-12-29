//! The words and number formats of the web view (src/view.html), so both surfaces say the same thing.
use super::ui::C;
use crate::base::{f, s};
use serde_json::Value;

/// A part's name and what it does.
pub fn part(k: &str) -> Option<(&'static str, &'static str)> {
    Some(match k {
        "rules" => ("Your app rules", "Priority and cores you set per app"),
        "restraint" => ("Background calming", "Slows busy background apps while you work"),
        "power" => ("Power plan", "High performance only when it pays off"),
        "hold" => ("Game hold", "Pauses our own jobs while you play"),
        "learner" => ("Learning", "Tries one setting at a time per game, keeps what wins"),
        "jobs" => ("Low priority for your jobs", "Your background jobs run when nothing else needs the PC"),
        "hold-disk" => ("Busy-disk pause", "Pauses disk-heavy jobs while the disk is slow"),
        "hold-start" => ("Wait for RAM", "New heavy jobs wait at their start while RAM is short"),
        "hold-memory" => ("Low-memory pause", "Pauses jobs that keep growing while RAM runs out"),
        "calm" => ("Choke relief", "Slows background apps when the PC chokes or a game runs"),
        "hold-choke" => ("Choke pause", "Pauses your jobs when slowing background apps was not enough"),
        _ => return None,
    })
}
/// The parts for your own background jobs: shown only where they are switched on (src/jobs.rs).
pub const JOB_PARTS: [&str; 5] = ["jobs", "hold-start", "hold-disk", "hold-memory", "hold-choke"];
pub const PART_ORDER: [&str; 6] = ["rules", "restraint", "calm", "power", "hold", "learner"];
/// The parts a page lists and counts now.
pub fn parts_now(modes: &Value) -> Vec<&'static str> {
    PART_ORDER.into_iter().chain(JOB_PARTS.into_iter().filter(|p| modes[*p] == "live")).collect()
}
pub fn part_name(feature: &str) -> String {
    part(feature).map(|p| p.0).unwrap_or(if feature == "learner-kept" { "Learning" } else { feature }).to_string()
}
/// The stacking and legend order of outcomes.
pub const OUTCOMES: [&str; 7] = ["live", "shadow", "denied", "failed", "unrestorable", "undo", "dropped"];
/// Decision kind -> (state role, word).
pub fn out(kind: &str) -> (C, String) {
    let (r, w) = match kind {
        "shadow" => (C::Watch, "Only logged"),
        "live" => (C::Acc, "Done"),
        "denied" => (C::Warn, "Blocked"),
        "failed" => (C::Bad, "Failed"),
        "undo" => (C::T2, "Undone"),
        "dropped" => (C::T3, "Skipped"),
        "unrestorable" => (C::Bad, "Could not undo"),
        "ended" => (C::Bad, "Ended"),
        "reported" => (C::Warn, "Reported"),
        "freed" => (C::Acc, "Done"),
        k => (C::Ctrl, k),
    };
    (r, w.to_string())
}
/// Its bar's fill: would-do in the neutral chart grey, so what was changed, blocked or failed stands out.
pub fn fill(kind: &str) -> C {
    match kind {
        "shadow" => C::Pc,
        "dropped" => C::Ctrl,
        k => out(k).0,
    }
}
pub fn next(check: &str) -> Option<&'static str> {
    Some(match check {
        "days" => "Leave Paceline running: this check needs more days of real data.",
        "budget" => "Nothing to do: the budget check passes once 7 clean days are on record.",
        "games" => "Play a game with Paceline running, so it can check that it spots games correctly.",
        "presentmon" => "Put PresentMon in Paceline's tools folder and play once, so the cost of frame-time capture gets measured.",
        _ => return None,
    })
}
fn prio(v: &str) -> &str {
    match v {
        "idle" => "lowest",
        "below_normal" => "below normal",
        "above_normal" => "above normal",
        v => v,
    }
}
fn prio_rank(v: &str) -> Option<u8> {
    ["idle", "below_normal", "normal", "above_normal", "high"].iter().position(|x| *x == v).map(|i| i as u8 + 1)
}
fn before(v: &str) -> Option<(&'static str, u8)> {
    Some(match v {
        "0x40" => ("Low", 1),
        "0x4000" => ("Below normal", 2),
        "0x20" => ("Normal", 3),
        "0x8000" => ("Above normal", 4),
        "0x80" => ("High", 5),
        _ => return None,
    })
}
pub fn cap(t: &str) -> String {
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}
/// The one key and value of an action object: {"priority":"idle"}.
fn one(a: &Value) -> Option<(&str, &Value, &str)> {
    a.as_object()?.iter().next().map(|(k, v)| (k.as_str(), v, v.as_str().unwrap_or("")))
}
fn cores(v: &Value) -> usize {
    v.as_array().map_or(0, |a| a.len())
}
pub fn what(a: &Value) -> String {
    if let Some(t) = a.as_str() {
        return if t == "suspend" { "Pause".into() } else { cap(t) };
    }
    let Some((k, v, t)) = one(a) else { return "-".into() };
    match k {
        "priority" => format!("Priority: {}", prio(t)),
        "io_priority" => format!("Disk priority: {}", t.replace('_', " ")),
        "cpu_sets" if cores(v) > 0 => format!("Run on {} chosen cores", cores(v)),
        "cpu_sets" => "Run on all cores".into(),
        "restrain" => format!("Calm down: {}", if t == "full" { "strong" } else { "light" }),
        "power_plan" => format!("Power plan: {}", t.replace('_', " ")),
        k => k.into(),
    }
}
pub const LOGGED_LONG: &str = "Only logged (watch mode, not done)";
pub const WATCH_HINT: &str = "A part in watch mode writes down what it would have done, without doing it. Learning turns on in Settings; Background calming and Game hold turn on in the settings file.";
/// "would lower llama-server.exe to Below normal": what a part in watch mode wrote down.
pub fn would(a: &Value, exe: &str, was: Option<&str>) -> String {
    let app = if exe.is_empty() || exe == "system" { "the whole PC" } else { exe };
    if let Some(t) = a.as_str() {
        return if t == "suspend" { format!("would pause {app}") } else { format!("would {t} {app}") };
    }
    let Some((k, v, t)) = one(a) else { return format!("would act on {app}") };
    match k {
        "priority" => {
            let to = cap(if prio(t) == "lowest" { "low" } else { prio(t) });
            let rank = prio_rank(t);
            if let (Some(r), Some((word, b))) = (rank, was.and_then(before)) {
                if r != b {
                    return format!("would {} {app} from {word} to {to}", if r < b { "lower" } else { "raise" });
                }
            }
            format!("would {} {app} to {to}", match rank { Some(r) if r < 3 => "lower", Some(r) if r > 3 => "raise", _ => "set" })
        }
        "io_priority" => format!("would set {app}'s disk priority to {}", t.replace('_', " ")),
        "cpu_sets" if cores(v) > 0 => format!("would run {app} on {} chosen cores", cores(v)),
        "cpu_sets" => format!("would let {app} run on all cores"),
        "restrain" => format!("would slow {app} {}", if t == "full" { "strongly" } else { "a little" }),
        "power_plan" => format!("would switch the power plan to {}", t.replace('_', " ")),
        k => format!("would {} {app}", k.replace('_', " ")),
    }
}
/// What an action did, in the past tense.
pub fn did(a: &Value) -> String {
    if let Some(t) = a.as_str() {
        return match t {
            "suspend" => "paused".into(),
            "end" => "ended".into(),
            t => t.replace('_', " "),
        };
    }
    let Some((k, v, t)) = one(a) else { return "acted".into() };
    match k {
        "priority" => format!("set to {} priority", if prio(t) == "lowest" { "low" } else { prio(t) }),
        "io_priority" => format!("set to {} disk priority", t.replace('_', " ")),
        "cpu_sets" if cores(v) > 0 => format!("moved to {} chosen cores", cores(v)),
        "cpu_sets" => "let run on all cores".into(),
        "restrain" => format!("slowed down {}", if t == "full" { "strongly" } else { "a little" }),
        "power_plan" => format!("switched the power plan to {}", t.replace('_', " ")),
        k => k.replace('_', " "),
    }
}
fn short(r: &str, n: usize) -> String {
    if r.chars().count() > n { format!("{}...", r.chars().take(n - 3).collect::<String>()) } else { r.into() }
}
/// Why, in plain words: the engine's reason without its part prefixes and nested brackets.
pub fn plain_why(feature: &str, reason: &str) -> String {
    let mut r = reason.trim();
    for pre in ["would do: ", "shadow: "] {
        if r.get(..pre.len()).is_some_and(|h| h.eq_ignore_ascii_case(pre)) {
            r = &r[pre.len()..];
        }
    }
    let low = r.to_lowercase();
    // the job parts' reasons are written to be read as they are (src/jobs.rs)
    if feature == "calm" || JOB_PARTS.contains(&feature) {
        return short(r, 160);
    }
    if r.contains("your pause file") {
        return if r.starts_with("your pause file is there") { "your pause file is there" } else { "your pause file was taken away" }.into();
    }
    if feature == "hold" || low.contains("game") || r.contains("RecBox") {
        if low.starts_with("quiet window") {
            return "the game had ended".into();
        }
        if low.contains("switched off") {
            return "the game hold was switched off".into();
        }
        if r.contains("RecBox") {
            return "a recording was on".into();
        }
        if low.contains("game") {
            let name = r.split_once('(').and_then(|(_, b)| b.split_once(')')).map(|(n, _)| n.trim()).filter(|n| n.to_lowercase().ends_with(".exe"));
            return name.map_or("a game was running".into(), |n| format!("a game was running ({n})"));
        }
    }
    if r.is_empty() {
        return part(feature).map_or("no reason given".into(), |p| p.0.to_lowercase());
    }
    // the first clause only, no brackets
    let cut = r.find(['(', ';']).filter(|i| *i > 0).map_or(r, |i| r[..i].trim_end_matches([' ', ':', ',']));
    short(cut, 90)
}
pub fn sentence(kind: &str, feature: &str, action: &Value, reason: &str) -> String {
    let (d, why) = (did(action), plain_why(feature, reason));
    match kind {
        "shadow" => format!("Would have {d}: {why} (watch mode, nothing done)"),
        "undo" => format!("Put back: {why}"),
        "denied" => format!("Blocked, not {d}: {why}"),
        "failed" => format!("Could not be {d}: {why}"),
        "unrestorable" => format!("Could not be put back: {why}"),
        "dropped" => format!("Skipped: {why}"),
        "ended" => format!("Ended: {why}"),
        "reported" => format!("Reported: {why}"),
        // the whole line is the reason
        "freed" => why,
        _ => format!("{}: {why}", cap(&d)),
    }
}

pub fn dur(secs: f64) -> String {
    let t = secs.round().max(0.0) as u64;
    let (d, h, m, x) = (t / 86400, t % 86400 / 3600, t % 3600 / 60, t % 60);
    match (d, h, m) {
        (1.., ..) => format!("{d}d{h:02}h"),
        (0, 1.., _) => format!("{h}h{m:02}m"),
        (0, 0, 1..) => format!("{m}m{x:02}s"),
        _ => format!("{x}s"),
    }
}
/// Local date and time of a moment.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Local {
    pub day: i64,
    pub y: i64,
    pub mo: u32,
    pub d: u32,
    pub h: u32,
    pub mi: u32,
    pub s: u32,
}
pub fn local(ts: f64) -> Local {
    let ts = ts.max(0.0) as i64;
    let t = ts + paceline::util::local_offset_secs(ts as u64);
    let (day, x) = (t.div_euclid(86400), t.rem_euclid(86400) as u32);
    let (y, mo, d) = paceline::util::civil(day);
    Local { day, y, mo, d, h: x / 3600, mi: x / 60 % 60, s: x % 60 }
}
pub fn hm(ts: f64) -> String {
    let l = local(ts);
    format!("{:02}:{:02}", l.h, l.mi)
}
pub fn hms(ts: f64) -> String {
    let l = local(ts);
    format!("{:02}:{:02}:{:02}", l.h, l.mi, l.s)
}
pub fn weekday(ts: f64) -> &'static str {
    ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][local(ts).day.rem_euclid(7) as usize]
}
pub fn month_day(ts: f64) -> String {
    let l = local(ts);
    format!("{} {}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(l.mo as usize + 11) % 12], l.d)
}
pub fn day_hm(ts: f64) -> String {
    format!("{}, {}", month_day(ts), hm(ts))
}
pub fn ago(ts: f64, now: f64) -> String {
    match now - ts {
        s if s < 45.0 => "just now".into(),
        s if s < 3600.0 => format!("{} ago", dur(s)),
        _ => day_hm(ts),
    }
}
pub fn since(ts: f64, now: f64) -> String {
    if now - ts < 86400.0 { format!("since {} ({})", hm(ts), dur(now - ts)) } else { format!("since {}", day_hm(ts)) }
}
pub fn count(n: usize, w: &str) -> String {
    format!("{n} {w}{}", if n == 1 { "" } else { "s" })
}
pub fn count2(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}
/// 160000 -> "160,000"
pub fn many_of(n: usize) -> String {
    let t = n.to_string();
    t.chars().enumerate().flat_map(|(i, c)| (i > 0 && (t.len() - i) % 3 == 0).then_some(',').into_iter().chain([c])).collect()
}
pub fn ms(v: f64) -> String {
    if v >= 1000.0 { format!("{:.1} s", v / 1000.0) } else { format!("{} ms", v.round().max(1.0)) }
}
pub fn gb(mb: f64) -> String {
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{:.0} MB", mb) }
}

// ---------- small JSON readers ----------
pub fn list(v: &Value) -> &[Value] {
    v.as_array().map(|a| a.as_slice()).unwrap_or(&[])
}
pub fn yes(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}
pub fn num(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite())
}
pub fn names(v: &Value) -> Vec<String> {
    list(v).iter().filter_map(|x| x.as_str().map(String::from)).collect()
}
pub fn ts(v: &Value) -> f64 {
    f(&v["ts"])
}
pub fn or<'a>(v: &'a Value, none: &'a str) -> &'a str {
    if s(v).is_empty() { none } else { s(v) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn words_read_as_the_old_window_said_them() {
        assert_eq!(dur(59.6), "1m00s");
        assert_eq!((dur(3700.0), dur(90000.0), dur(5.0)), ("1h01m".into(), "1d01h".into(), "5s".into()));
        assert_eq!(would(&json!({"priority": "below_normal"}), "a.exe", Some("0x20")), "would lower a.exe from Normal to Below normal");
        assert_eq!(would(&json!({"priority": "idle"}), "a.exe", None), "would lower a.exe to Low");
        assert_eq!(would(&json!("suspend"), "system", None), "would pause the whole PC");
        assert_eq!(did(&json!({"cpu_sets": [1, 2]})), "moved to 2 chosen cores");
        assert_eq!(what(&json!({"restrain": "full"})), "Calm down: strong");
        assert_eq!(plain_why("hold", "would do: game running (Game.exe): our jobs held (no timed release)"), "a game was running (Game.exe)");
        assert_eq!(plain_why("hold", "quiet window 60 s"), "the game had ended");
        assert_eq!(sentence("freed", "hold", &json!("report"), "Freed 2.9 GB from 91 paused jobs, 2 could not be reached"), "Freed 2.9 GB from 91 paused jobs, 2 could not be reached");
        assert_eq!(plain_why("restraint", "busy background app (12% CPU); more"), "busy background app");
        assert_eq!(sentence("live", "restraint", &json!({"restrain": "light"}), "busy"), "Slowed down a little: busy");
        assert_eq!([0, 999, 1000, 1234567].map(many_of), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!((count(1, "job"), count(3, "job")), ("1 job".into(), "3 jobs".into()));
        assert_eq!((ms(1540.0), ms(3.2), ms(0.1)), ("1.5 s".into(), "3 ms".into(), "1 ms".into()));
    }
}
