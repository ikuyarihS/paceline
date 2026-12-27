//! The pages. Each is a function from what the window knows (App) to a tree of nodes; the words are the web view's.
mod acted;
mod busy;
mod care;
mod details;
mod overview;
pub mod plugins;
pub mod rules;
mod settings;
pub use settings::read_limits;

use super::fmt::*;
use super::ui::*;
use super::*;
use crate::{engine, switch};
use serde_json::Value;

/// The whole page: the header, the tabs, what is wrong, and the page in front.
pub fn page(a: &App) -> Node {
    let mut v = vec![header(a), tabs(a)];
    v.extend(banners(a));
    if !a.l.say.is_empty() && a.page != OVERVIEW {
        v.push(text(a.l.say.clone(), SM, C::T1).live().bot(SP3));
    }
    v.push(match a.page {
        RULES => rules::page(a),
        GAMES => rules::games_page(a),
        PLUGINS => plugins::page(a),
        SETTINGS => settings::page(a),
        OVERVIEW => overview::page(a),
        DETAILS => details::page(a),
        _ => acted::page(a),
    });
    row(0.0, vec![col(vec![]).star(), col(v).max(PAGE_MAX).w((a.w - 2.0 * SP4).min(PAGE_MAX)), col(vec![]).star()]).pad(SP4, SP4, SP4, SP4)
}

/// The connection in a word, with its colour, and how old the data is.
fn connection(a: &App) -> (C, String, String) {
    let d = &a.d;
    let age = if let Some(t) = d.last_ok { format!("updated {} ago", dur(t.elapsed().as_secs_f64())) } else if d.now.is_some() && d.ever { "updated 1s ago".into() } else { String::new() };
    if !d.on {
        return (C::Ctrl, if d.up { "Turning off" } else { "Off" }.into(), age);
    }
    if d.up {
        return if d.st()["modes"].is_object() { (C::Acc, "Running".into(), age) } else { (C::Warn, "Starting".into(), age) };
    }
    if d.tried { (C::Bad, "Not reachable".into(), age) } else { (C::Warn, "Connecting".into(), String::new()) }
}

/// How long the Overview's header shows what a click did.
const SAID: std::time::Duration = std::time::Duration::from_secs(20);
/// The Overview's header counts what needs the owner, where it has the room.
fn says_acts(a: &App) -> bool {
    a.page == OVERVIEW && a.w >= 760.0
}
fn header(a: &App) -> Node {
    let (role, word, age) = connection(a);
    let mark = draw(24.0, |c, r, _| {
        c.round(r, 5.2, C::Acc);
        let p = |x: f32, y: f32| (r.x + x * 1.5, r.y + y * 1.5);
        c.poly(&[p(2.6, 10.2), p(5.6, 10.2), p(8.0, 3.6), p(10.4, 10.2), p(13.4, 10.2)], C::OnAcc, 3.0);
    })
    .w(24.0)
    .mid();
    // the cards that say it stand under the busy card
    let acts = if says_acts(a) { overview::actions(a).len() } else { 0 };
    let mut tail = vec![text(age, SM, C::T3).one().mid()];
    if says_acts(a) && a.l.said.is_some_and(|t| t.elapsed() < SAID) {
        // what a click did, for a while beside the switch: its card is far below. The header's height holds
        // two lines; longer words show their start, and all of them in the status card and the tooltip
        let room = (a.w - 2.0 * SP4).min(PAGE_MAX) - 430.0;
        let words = text(a.l.say.clone(), SM, C::T1).live().star().mid();
        tail = vec![if measure(&a.g, &a.l.say, SM, false).0 > 1.7 * room { words.one().tip(&a.l.say) } else { words }];
    } else if acts > 0 {
        tail.push(text(format!("{} your action", if acts == 1 { "1 thing needs".into() } else { format!("{acts} things need") }), SM, C::Warn).strong().one().mid());
    }
    let mut left = vec![mark, text("Paceline", LG, C::T1).strong().one().mid(), row(SP2, vec![dot(role, 8.0).mid(), text(word, SM, C::T2).one().live().mid()]).mid().m(SP1, 0.0, 0.0, 0.0)];
    left.extend(tail);
    let left = row(SP3, left).min(42.0);
    let busy = a.busy("switch");
    let on = a.d.on;
    let word = if busy { if on { "Turning on" } else { "Turning off" } } else if on { "Paceline on" } else { "Paceline off" };
    let sw = ctl(Look::Switch, "on-off", "Paceline on or off", move |a| set_paceline(a, !on)).on(on).off(busy).tip("Off undoes every change Paceline made and stops it acting. The app stays in the tray and keeps showing status.");
    let right = row(SP3, vec![text(word, MD, C::T1).strong().one().mid(), sw]).pad(SP4, 2.0, SP3, 2.0).bg(C::S1).line(C::Line).rad(20.0).hug();
    if a.w < 600.0 {
        return colg(SP3, vec![left, right]).bot(SP4);
    }
    row(SP4, vec![left.star().mid(), right.mid()]).bot(SP4)
}

fn tabs(a: &App) -> Node {
    let t = PAGES.iter().enumerate().map(|(i, n)| ctl(Look::Tab, &format!("tab-{i}"), n, move |a| a.show_page(i)).on(a.page == i).tip(format!("{n} (Ctrl+{})", i + 1))).collect();
    col(vec![wrap(0.0, 0.0, t)]).under(true).bot(SP4)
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
            None => ("Paceline is not running, so nothing on your PC is watched or changed.".into(), true),
        };
        v.push(banner(C::Bad, words, start.then(|| start_button(a, "banner-start", "Start Paceline"))));
    }
    let n = list(&d.st()["could_not_undo"]).len();
    // a banner would push the chart down; the header and a card say it there
    if n > 0 && !says_acts(a) {
        v.push(banner(C::Warn, format!("{} could not be undone by Paceline. {}", count(n, "change"), if a.page == DETAILS { "Each one below says how to fix it by hand." } else { "Details says how to fix each one by hand." }), (a.page != DETAILS).then(|| secondary("banner-stuck", "See how to fix", |a| a.show_page(DETAILS)))));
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
