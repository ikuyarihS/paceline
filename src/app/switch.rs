//! Paceline on/off: one switch in the window header and in the tray menu. Off = the engine undoes every change it made and
//! stops, the same request as `paceline.exe stop`; the app stays in the tray. On = the engine starts again. The choice is
//! app.json "pacelineOn" (on when not stored), so an app start with Off saved starts in Off.
//! `PacelineApp.exe --switch on|off` runs the same path without a window (probes/s11-on-off-switch.ps1).
use crate::{base::*, engine, plugins};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// The last answer: 0 not known, 1 off, 2 on. An unreadable file is never read as "no choice" (on).
static LAST: AtomicU8 = AtomicU8::new(0);
pub fn is_on() -> bool {
    match app_json() {
        None => LAST.load(Ordering::Relaxed) != 1,
        Some(o) => {
            let on = o["pacelineOn"].as_bool().unwrap_or(true);
            LAST.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
    }
}
pub fn save(on: bool) {
    update_app_json(|o| {
        o["pacelineOn"] = on.into();
        true
    });
}
fn process_plugin() -> Option<plugins::Plugin> {
    plugins::all().into_iter().find(|p| p.is_engine())
}
/// Both switches: Paceline itself, and the Process plugin (the engine).
pub fn engine_wanted() -> bool {
    is_on() && process_plugin().is_none_or(|p| plugins::is_on(&p))
}

/// Off: store the choice first (no app start brings it back), then the engine's own stop undoes every change.
pub fn turn_off() -> (bool, String) {
    save(false);
    let was = engine::ours_up();
    if was {
        engine::stop();
    }
    let t = Instant::now();
    while was && t.elapsed().as_secs() < 30 && engine::ours_up() {
        std::thread::sleep(Duration::from_millis(300));
    }
    let still = engine::ours_up();
    // the Process plugin shows Off on the Plugins page too; On switches it back on
    if let Some(p) = process_plugin().filter(|p| !still && plugins::is_on(p)) {
        plugins::save(&p, false);
    }
    // another folder's engine is not ours to stop, and it goes on: the one on our port, or one beside it
    let other = if still { None } else { engine::asked().1.or_else(engine::other_running) };
    if let Some(o) = other {
        return (true, format!("Paceline in this folder is off{}, but {} still runs and can change things. Turn it off there.", if was { " and its changes are undone" } else { "" }, engine::other_words(&o)));
    }
    if !was {
        return (true, "Paceline is off: nothing is being changed.".into());
    }
    if still {
        return (false, "Paceline is turning off: it is still undoing its changes. This window shows when it is done.".into());
    }
    (true, "Paceline is off: every change it made is undone and nothing is being changed.".into())
}

/// On: store the choice, switch the Process plugin back on when it was off, start the engine.
pub fn turn_on() -> (bool, String) {
    save(true);
    if let Some(p) = process_plugin().filter(|p| !plugins::is_on(p)) {
        plugins::save(&p, true);
    }
    // a stop still running (Off just before) is waited for, so On never meets an engine that is ending
    engine::want();
    if let Some(why) = engine::ensure(engine_wanted) {
        return (false, format!("Could not turn Paceline on: {why}."));
    }
    if let (true, Some(o)) = engine::asked() {
        return (true, format!("Paceline is on, but {} uses the same port, so this window cannot show its data. Turn that one off, or give one of them another view port.", engine::other_words(&o)));
    }
    if let Some(o) = engine::other_running() {
        return (true, format!("Paceline is on, but {} runs too, and both can change the same programs. Turn that one off.", engine::other_words(&o)));
    }
    (true, "Paceline is on: it watches your PC and acts again. Data shows here in a few seconds.".into())
}
