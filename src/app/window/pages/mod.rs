//! The pages. Each is a function from what the window knows (App) to a tree of nodes; the words are the web view's.
mod acted;
pub mod around;
mod busy;
mod care;
mod details;
mod overview;
pub mod plugins;
pub mod rules;
mod settings;
pub use around::{close as close_sheet, drag_end, drag_to, key as orbit_key, LOAD as LOAD_SHEET};
pub use details::ROOMS;
pub use settings::read_limits;

use super::fmt::*;
use super::ui::*;
use super::*;
use crate::{engine, switch};
use serde_json::Value;

/// The whole page: the header, the tabs, what is wrong, and the page in front.
pub fn page(a: &App) -> Node {
    // (the pages at the top stand at one place on every page, however wide each is)
    let mid = |n: Node, w: f32| row(0.0, vec![col(vec![]).star(), n.w((a.w - 2.0 * SP4).min(w)), col(vec![]).star()]);
    let mut top = col(nav(a));
    let over = if a.page == OVERVIEW { top.lay(&a.g, 0.0, 0.0, (a.w - 2.0 * SP4).min(around::MOST)) } else { 0.0 };
    let mut v: Vec<Node> = Vec::new();
    v.extend(banners(a).into_iter().map(|n| if a.page == OVERVIEW { n.top(SP2) } else { n }));
    if !a.l.say.is_empty() && a.page != OVERVIEW {
        v.push(text(a.l.say.clone(), SM, C::T1).live().bot(SP3));
    }
    let used = if a.page == OVERVIEW { SP2 + over + v.iter_mut().map(|n| n.lay(&a.g, 0.0, 0.0, around::wide(a))).sum::<f32>() } else { 0.0 };
    v.push(match a.page {
        RULES => rules::page(a),
        GAMES => rules::games_page(a),
        PLUGINS => plugins::page(a),
        SETTINGS => settings::page(a),
        OVERVIEW => around::page(a, used),
        DETAILS => details::page(a),
        _ => acted::page(a),
    });
    let w = if a.page == OVERVIEW { around::wide(a) } else { PAGE_MAX };
    col(vec![mid(top, around::MOST), mid(col(v), w)]).pad(SP4, SP2, SP4, SP4)
}

/// The connection in a word, with its colour, and how old the data is.
fn connection(a: &App) -> (C, String, String) {
    let d = &a.d;
    let age = if let Some(t) = d.last_ok { format!("updated {} ago", dur(t.elapsed().as_secs_f64())) } else if d.now.is_some() && d.ever { "updated 1s ago".into() } else { String::new() };
    if !d.on {
        return (C::Ctrl, if d.up { "Turning off" } else { "Off" }.into(), age);
    }
    if d.up {
        return if d.st()["modes"].is_object() { (C::Acc, "Live".into(), age) } else { (C::Warn, "Starting".into(), age) };
    }
    if d.tried { (C::Bad, "Not reachable".into(), age) } else { (C::Warn, "Connecting".into(), String::new()) }
}

/// How long the Overview shows what a click did.
const SAID: std::time::Duration = std::time::Duration::from_secs(20);
/// The pages at the left, how fresh the data is and the switch at the right; under each other where that is too much for one line.
fn nav(a: &App) -> Vec<Node> {
    let (role, word, age) = connection(a);
    let state = row(SP2, vec![dot(role, 8.0).from(role).mid(), text(if age.is_empty() { word } else { format!("{word}, {age}") }, SM, C::T2).one().live().mid()]);
    let busy = a.busy("switch");
    let on = a.d.on;
    let word = if busy { if on { "Turning on" } else { "Turning off" } } else if on { "Paceline on" } else { "Paceline off" };
    let sw = ctl(Look::Switch, "on-off", "Paceline on or off", move |a| set_paceline(a, !on)).on(on).off(busy).tip("Off undoes every change Paceline made and stops it acting. The app stays in the tray and keeps showing status.");
    let right = row(SP3, vec![text(word, MD, C::T1).strong().one().mid(), sw]);
    let t = PAGES.iter().enumerate().map(|(i, n)| ctl(Look::Tab, &format!("tab-{i}"), n, move |a| a.show_page(i)).on(a.page == i).tip(format!("{n} (Ctrl+{})", i + 1))).collect();
    let tabs = wrap(SP1, 0.0, t);
    if a.w >= 960.0 {
        return vec![row(SP4, vec![tabs.star().mid(), state.mid(), right.mid()]).bot(if a.page == OVERVIEW { 0.0 } else { SP3 })];
    }
    vec![row(SP4, vec![state.star().mid(), right.mid()]), tabs.bot(SP3)]
}

fn banner(role: C, words: String, button: Option<Node>) -> Node {
    let mark = draw(20.0, move |c, r, _| {
        c.dot(r.x + 10.0, r.y + 10.0, 10.0, role);
        let (w, h) = measure(c.g, "!", MD, true);
        c.text("!", r.x + 10.0 - w / 2.0, r.y + 10.0 - h / 2.0, MD, C::S1, true);
    })
    .w(20.0)
    .mid();
    let mut v = vec![mark, text(words, MD, C::T1).star().mid().live()];
    v.extend(button);
    row(SP3, v).pad(SP4, SP3, SP4, SP3).bg(C::S1).line(role).rad(8.0).bot(SP4)
}
/// Is another program's engine answering on our port?
fn start_button(a: &App, id: &str, words: &str) -> Node {
    primary(id, words, |a| set_paceline(a, true)).off(a.busy("switch"))
}
fn banners(a: &App) -> Vec<Node> {
    let d = &a.d;
    let mut v = Vec::new();
    // the Overview's own status card says it already
    if !d.on {
        if a.page != OVERVIEW {
            v.push(banner(C::Ctrl, if d.up { "Paceline is turning off: it is undoing its changes." } else { "Paceline is off: nothing is being changed. Turn it on here or with the switch at the top." }.into(), Some(start_button(a, "banner-on", "Turn Paceline on"))));
        }
    } else if d.tried && !d.up {
        let (words, start) = match d.last_ok {
            Some(t) => (format!("Lost contact with Paceline {} ago. Showing the last data it sent.", dur(t.elapsed().as_secs_f64())), !d.engine_runs),
            None => (overview::left(a).map_or("Paceline is not running, so nothing on your PC is watched or changed.".into(), |l| format!("Paceline is not running, so nothing on your PC is watched. {l}")), true),
        };
        v.push(banner(C::Bad, words, start.then(|| start_button(a, "banner-start", "Start Paceline"))));
    }
    // (the Overview says it on a tile, "Needs you")
    let stuck = if a.page == OVERVIEW { vec![] } else { overview::stuck(d.st()) };
    if !stuck.is_empty() {
        v.push(banner(C::Warn, stuck.into_iter().map(|(t, w)| format!("{t}. {w}")).collect::<Vec<_>>().join(" "), None));
    }
    v
}

/// The Paceline switch, from every place that has one.
pub fn set_paceline(a: &mut App, on: bool) {
    if a.busy("switch") {
        return;
    }
    a.d.on = on;
    say(a, if on { "Turning Paceline on." } else { "Turning Paceline off: it undoes every change it made." });
    a.act("switch", move || if on { switch::turn_on() } else { switch::turn_off() }, |a, (_, words)| {
        say(a, words);
        crate::hub::tell(crate::hub::WM_NUDGE);
    });
}

/// A label and its value, as the plugin cards write their readings.
pub fn row2(k: &str, v: String) -> Node {
    row(0.0, vec![text(k, SM, C::T2).w(140.0), text(v, SM, C::T1).star()]).bot(SP1)
}
/// An action's words under the header, and on the page it belongs to.
pub fn say(a: &mut App, words: impl Into<String>) {
    a.l.say = words.into();
    a.l.ov_say = a.l.say.clone();
    a.l.said = Some(std::time::Instant::now());
}
pub fn set_boot(a: &mut App, on: bool) {
    a.act("boot", move || crate::hub::set_boot(on), |a, (now, words)| {
        if now.is_some() {
            a.d.boot = now;
        }
        say(a, words);
        crate::hub::tell(crate::hub::WM_NUDGE);
    });
}
pub fn ask_update(a: &mut App, what: &'static str) {
    if what == "check" {
        (a.d.upd.state, a.d.upd.ts) = ("checking".into(), a.time());
    }
    a.act("update", move || crate::hub::asked_words(what, crate::updates::ask(what)), |a, words| say(a, words));
}
pub fn felt_worse(a: &mut App) {
    a.act("felt", crate::hub::felt_worse, |a, t| say(a, t));
}
/// Ctl with the state of Paceline: some settings only work while it runs.
pub fn alive(a: &App) -> bool {
    a.d.on && a.d.up && a.d.st()["modes"].is_object()
}
pub fn status<'a>(a: &'a App) -> &'a Value {
    a.d.st()
}
