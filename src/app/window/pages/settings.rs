//! Settings: Start with Windows, Learning, Exit; and the Updates card: what the updater does now, what is new, restart to
//! update, check now, the version, the automatic checks, the channel, and going back to the previous version.
use super::*;
use crate::updates::{self, Info};
use std::time::{Duration, Instant};

pub fn page(a: &App) -> Node {
    let live = alive(a);
    let why = if live { "" } else if a.d.on { "These settings work while Paceline runs." } else { "These settings work while Paceline is on." };
    let learning = !yes(&status(a)["learning_off"]);
    let mut v = vec![
        setting("boot", "Start with Windows", "Paceline opens in the tray when you sign in, and starts its engine.", a.d.boot == Some(true), a.busy("boot"), set_boot),
        setting("learning", "Learning", "Tries one setting at a time per game and keeps what wins. Off stops running trials and undoes them.", learning, !live || a.busy("learning"), |a, on| {
            a.act("learning", move || crate::hub::set_learning(on), move |a, (ok, words)| {
                if ok {
                    a.d.reply["status"]["learning_off"] = (!on).into();
                }
                say(a, words);
                crate::hub::tell(crate::hub::WM_NUDGE);
            })
        }),
    ];
    if !why.is_empty() {
        v.push(text(why, SM, C::T2).bot(SP2));
    }
    v.push(secondary("exit", "Exit Paceline", |_| {
        crate::hub::tell(crate::hub::WM_EXIT);
    }).top(SP3));
    v.push(text("Exit undoes every change Paceline made, stops its engine and closes this app. Closing the window keeps Paceline running in the tray.", SM, C::T2).top(SP2));
    colg(SP4, vec![card("Settings", v), look_card(a), ring_card(a), limits_card(), updates_card(a)])
}

/// How the Overview is laid out and how it shows the programs. A press acts and is saved at once.
fn look_card(a: &App) -> Node {
    use choice::{Page, Tile};
    let page = |x: &(Page, &str, &str, &str)| {
        let r = x.0;
        ctl(Look::Pill, &format!("layout-{}", x.1), x.2, move |a| a.set_layout(r)).on(a.l.layout == r).name(format!("Layout: {}. {}", x.2, x.3))
    };
    let tile = |x: &(Tile, &str, &str, &str)| {
        let r = x.0;
        ctl(Look::Pill, &format!("programs-{}", x.1), x.2, move |a| a.set_tile(r)).on(a.l.tile == r).name(format!("Programs: {}. {}", x.2, x.3))
    };
    let part = |head: &str, l: Vec<Node>, says: &str| col(vec![text(head, SM, C::T2).bot(SP2), wrap(SP2, SP2, l), text(says, SM, C::T1).live().top(SP2)]);
    card("Overview", vec![
        part("Layout", Page::ALL.iter().map(page).collect(), a.l.layout.says()),
        part("Programs", Tile::ALL.iter().map(tile).collect(), a.l.tile.says()).top(SP4),
    ])
}

/// What stands around the orbit on the Overview. A press acts and is saved at once.
fn ring_card(a: &App) -> Node {
    let one = |x: &(ring::Ring, &str, &str, &str)| {
        let r = x.0;
        ctl(Look::Pill, &format!("ring-{}", x.1), x.2, move |a| a.set_ring(r)).on(a.l.ring == r).name(format!("Around the orbit: {}. {}", x.2, x.3))
    };
    card("Around the orbit", vec![
        text("What the Overview shows around your programs. Only the one you choose is read and drawn.", SM, C::T2).m(0.0, -SP2, 0.0, SP3),
        wrap(SP2, SP2, ring::ALL.iter().map(one).collect()),
        text(a.l.ring.says(), SM, C::T1).live().top(SP3),
    ])
}

/// Where a number changes its colour: one limit each for load and memory (temperatures go by the fan app's). A press acts and is saved at once.
fn limits_card() -> Node {
    use charts::{Band, LOAD, RAM};
    fn put(a: &mut App, b: &'static Band, v: (u32, u32)) {
        let was = b.get();
        b.set(v);
        if !crate::base::update_app_json(|o| {
            if !o["colourLimits"].is_object() {
                o["colourLimits"] = serde_json::json!({});
            }
            o["colourLimits"][b.key] = serde_json::json!([v.0, v.1]);
            true
        }) {
            b.set(was);
            say(a, "Could not save the colour limit: app.json cannot be read or written.");
        }
    }
    let one = |b: &'static Band, word: &str| {
        let v = b.get();
        let n = v.1;
        let press = |up: bool| {
            let to = b.moved(v, up);
            ctl(Look::Secondary, &format!("limit-{}-{up}", b.key), if up { "+" } else { "\u{2212}" }, move |a| {
                if let Some(v) = to {
                    put(a, b, v);
                }
            }).off(to.is_none()).name(format!("{word} {n}{}: {}", b.unit, if up { "higher" } else { "lower" }))
        };
        row(SP2, vec![text(word, SM, C::T2).one().w(92.0).mid(), press(false).mid(), text(ink(C::Warn, format!("{n}{}", b.unit)), MD, C::T1).strong().one().tab().al(Al::Center).w(56.0).mid().live(), press(true).mid()])
    };
    let line = |b: &'static Band, name: &str, desc: &str, high: &str| col(vec![text(name, MD, C::T1).strong(), text(desc, SM, C::T2), wrap(SP5, SP2, vec![one(b, high)]).top(SP2)]).bot(SP4);
    let all: [&'static Band; 2] = [&LOAD, &RAM];
    let std = all.iter().all(|b| b.get().1 == b.std.1);
    card("Colour limits", vec![
        text("Numbers are blue while low, then plain, then orange from the limit. Only the colours change, not what Paceline does.", SM, C::T2).m(0.0, -SP2, 0.0, SP4),
        col(vec![text("Temperatures", MD, C::T1).strong(), text("The same colours as in your fan app, by the limits set there: blue while well under them, orange close to them, red over them. Without a fan app: its standard limits.", SM, C::T2)]).bot(SP4),
        line(&LOAD, "Load", "CPU, cores and graphics cards. The chart's zones move too.", "Busy from"),
        line(&RAM, "Memory in use", "Part of the PC's memory. Red from 95%.", "Full from"),
        secondary("limits-std", "Use the standard limits", move |a| all.iter().for_each(|b| put(a, b, b.std))).off(std),
    ])
}
/// The saved limits, when the window opens.
pub fn read_limits() {
    if let Some(o) = crate::base::app_json() {
        for b in [&charts::LOAD, &charts::RAM] {
            b.set(b.read(&o));
        }
    }
}

/// What's new: its first lines while it is longer; nothing is dropped without the button that shows it.
fn first_lines(notes: &str) -> String {
    let l: Vec<&str> = notes.split('\n').collect();
    let (mut n, mut len) = (0, 0);
    while n < l.len() && n < 6 && (n == 0 || len + l[n].len() <= 500) {
        len += l[n].len();
        n += 1;
    }
    while n > 1 && l[n - 1].trim().is_empty() {
        n -= 1;
    }
    // two lines more are shown at once: no button for that
    if l.len() - n <= 2 && l[n..].iter().map(|x| x.len()).sum::<usize>() <= 250 {
        return notes.into();
    }
    l[..n].join("\n")
}

/// The state in one line, its colour, and what it means.
fn state_words(u: &Info) -> (C, String, String) {
    let cur = if u.current.is_empty() { crate::base::VERSION } else { &u.current };
    let v = &u.version;
    let t = |a: C, b: String, c: &str| (a, b, c.to_string());
    match u.state.as_str() {
        "checking" => t(C::Acc, "Checking for updates".into(), "Asking GitHub for the newest Paceline release."),
        "up_to_date" if !u.given_up.is_empty() => (C::Calm, "No update to install".into(), format!("This PC stays on version {cur}. Paceline went back from version {}, so it does not offer that one again.", u.given_up)),
        "up_to_date" => (C::Calm, "Up to date".into(), format!("Version {cur} is the newest on the {} channel.", u.channel)),
        "downloading" => t(C::Acc, format!("Downloading version {v}: {}", pct(u.progress)), "In the background, so you can keep working. Paceline says when it is ready."),
        "ready" => t(C::Acc, format!("Update ready: version {v}"), "Downloaded and checked. Restart to update now, or it updates by itself the next time Paceline starts."),
        "waiting_game" => (C::Warn, "Waiting until your game closes".into(), format!("Paceline never switches versions while you play. It restarts into version {v} when the game closes.")),
        "game_closed" => (C::Warn, "Your game is closed, the update follows".into(), format!("Paceline lets your paused programs run again first, a few at a time. As soon as all of them run, it restarts into version {v}.")),
        "waiting_jobs" => (C::Warn, "Waiting until your paused jobs go on".into(), format!("Some of your background jobs are paused now. Paceline lets them go on a few at a time first, then it restarts into version {v}, within a few minutes.")),
        "applying" => t(C::Acc, format!("Restarting into version {v}"), "The engine and plugins restart. Your rules, data and settings stay."),
        "error" => t(C::Bad, if u.error.is_empty() { "The update check failed".into() } else { u.error.clone() }, "Paceline tries again at the next check. Check now tries at once."),
        "no_key" => t(C::Pc, "Updates start with the first signed release.".into(), "This is a test build."),
        _ if u.last_check > 0.0 => t(C::Pc, "Not checked since the last change".into(), if u.auto_off { "Automatic checks are off: use Check now." } else { "Paceline checks again when it starts, then every 6 hours." }),
        _ => t(C::Pc, "Not checked yet".into(), if u.auto_off { "Automatic checks are off: use Check now." } else { "Paceline checks for updates when it starts." }),
    }
}
fn pct(p: f64) -> String {
    format!("{:.0}%", p.clamp(0.0, 100.0).floor()) // plain: how far the download is
}

const ARMED: Duration = Duration::from_secs(8);
fn updates_card(a: &App) -> Node {
    let u = &a.d.upd;
    let (role, line, sub) = state_words(u);
    let asking = a.busy("update");
    let cur = if u.current.is_empty() { crate::base::VERSION.to_string() } else { u.current.clone() };
    let mut v = vec![row(SP2, vec![dot(role, 8.0).mid(), text(line, MD, C::T1).strong().live().star()]), text(sub, SM, C::T2).m(SP4, SP1, 0.0, 0.0)];
    if u.state == "downloading" {
        let p = u.progress.clamp(0.0, 100.0) as f32;
        let bar = draw(6.0, move |c, r, _| {
            c.round(r, 3.0, C::S3);
            c.round(R::new(r.x, r.y, (r.w * p / 100.0).max(6.0), r.h), 3.0, C::Acc);
        })
        .name(format!("Download progress {}", pct(u.progress)));
        v.push(row(SP3, vec![bar.star().mid(), text(pct(u.progress), SM, C::T2).one().tab().al(Al::Right).w(36.0).mid()]).m(SP4, SP3, 0.0, 0.0));
    }
    let of = if u.state == "up_to_date" { cur.clone() } else { u.version.clone() };
    if !u.notes.is_empty() && !of.is_empty() {
        let first = first_lines(&u.notes);
        let all = a.l.notes_all;
        let mut n = vec![text(format!("What's new in version {of}"), SM, C::T1).strong(), text(if all { u.notes.clone() } else { first.clone() }, SM, C::T2).top(SP1)];
        if first.len() < u.notes.len() {
            let w = if all { "Show less" } else { "Show all" };
            n.push(secondary("notes", w, |a| a.l.notes_all = !a.l.notes_all).name(format!("{w} of what's new")).top(SP2));
        }
        v.push(col(n).m(SP4, SP3, 0.0, 0.0));
    }
    // without a release key no check can help: no Check now, no last check, no automatic check switch
    let key = u.state != "no_key";
    if key {
        let mut b = Vec::new();
        if u.is_ready() || u.state == "applying" {
            let w = match u.state.as_str() {
                "waiting_game" => "Waiting until your game closes",
                "waiting_jobs" => "Waiting for your jobs",
                "game_closed" => "Waiting for paused programs",
                "applying" => "Restarting",
                _ => "Restart to update",
            };
            b.push(primary("restart-update", w, |a| ask_update(a, "apply")).off(u.state != "ready" || asking));
        }
        let working = matches!(u.state.as_str(), "checking" | "downloading" | "applying");
        b.push(secondary("check-update", if u.state == "checking" { "Checking" } else { "Check now" }, |a| ask_update(a, "check")).off(working || u.waits() || asking));
        b.push(text(if u.last_check > 0.0 { format!("Last checked {}", ago(u.last_check, a.time())) } else { "Never checked".into() }, SM, C::T3).one().pad(SP1, 9.0, 0.0, 9.0));
        v.push(wrap(SP2, SP2, b).m(SP4, SP4, 0.0, SP2));
    }
    v.push(hair().m(0.0, SP3, 0.0, SP4));
    let more = format!("  on the {} channel{}", u.channel, if u.previous.is_empty() { String::new() } else { format!(", previous version {} kept", u.previous) });
    v.push(runs_of(&[(&format!("Version {cur}"), true), (&more, false)], SM, C::T1).bot(SP3));
    if key {
        v.push(setting("auto-update", "Check for updates when Paceline starts", "Then every 6 hours, never while a game is in front. Updates download in the background and wait for you.", !u.auto_off, a.busy("auto"), |a, on| {
            a.act("auto", move || updates::set_auto(on), move |a, r| {
                a.d.upd.auto_off = if r.is_ok() { !on } else { on };
                say(a, match r {
                    Ok(()) if on => "Paceline checks for updates when it starts.".into(),
                    Ok(()) => "Paceline no longer checks for updates by itself. Check now still works.".into(),
                    Err(e) => format!("Could not change it: {e}."),
                })
            })
        }));
    }
    let ch = |id: &'static str, w: &str, name: &'static str| {
        ctl(Look::Pill, id, w, move |a| {
            a.act("channel", move || updates::set_channel(name), move |a, r| {
                if r.is_ok() {
                    a.d.upd.channel = name.into();
                }
                say(a, match r {
                    Ok(()) => format!("Update channel: {}.", if name == "beta" { "Beta" } else { "Stable" }),
                    Err(e) => format!("Could not change the channel: {e}."),
                })
            })
        })
        .on(u.channel == name || name == "stable" && u.channel != "beta")
        .name(format!("{w} update channel"))
    };
    v.push(row(SP4, vec![col(vec![text("Channel", MD, C::T1).strong(), text("Stable gets tested releases. Beta gets new versions first.", SM, C::T2)]).star().mid(), row(SP1, vec![ch("ch-stable", "Stable", "stable"), ch("ch-beta", "Beta", "beta")]).mid()]).bot(SP3));
    if !u.previous.is_empty() {
        let armed = a.l.back_armed.is_some_and(|t| t.elapsed() < ARMED);
        let w = if armed { format!("Go back to {} now", u.previous) } else { format!("Go back to version {}", u.previous) };
        v.push(secondary("go-back", &w, |a| {
            if a.l.back_armed.take().is_some_and(|t| t.elapsed() < ARMED) {
                ask_update(a, "rollback");
            } else {
                a.l.back_armed = Some(Instant::now());
            }
        }).off(u.state == "applying" || u.going_back() || asking));
        v.push(text(if armed { "Click again to go back: Paceline restarts and never offers this version again. Your rules, data and settings stay." } else { "Paceline also goes back by itself when a new version does not start properly." }, SM, C::T2).live().top(SP2));
    }
    card("Updates", v)
}
fn runs_of(r: &[(&str, bool)], size: f32, role: C) -> Node {
    super::super::ui::runs(r.iter().map(|(t, s)| Run { text: t.to_string(), strong: *s, role: None }).collect(), size, role)
}
