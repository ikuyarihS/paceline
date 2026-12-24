//! PacelineApp: Paceline's desktop app. The engine does the work; this app shows its data, sends its buttons to it, and
//! starts it when it is not running. It is two processes of one exe: the tray program (src/app/hub.rs), which always runs,
//! and the window (src/app/window), which runs while it is open.
//!
//! PacelineApp.exe            the window (and the tray icon); starts the engine if it is not running
//! PacelineApp.exe --tray     tray icon only, no window (the Start with Windows entry: src/startup.rs)
//! PacelineApp.exe ... --after <pid>   started by an updated copy of this app: waits for <pid> to quit first
//! PacelineApp.exe --switch on|off   Paceline on or off without a window (off undoes every change)
//! PacelineApp.exe --rule always|never|remove <exe>   a process row's rule action without a window
//! PacelineApp.exe --sample-procs <file> [--secs N]   what uses the CPU, as JSON (src/app/window/procs.rs)
//! PacelineApp.exe --render <dir> [--fixture <status.json>]   the pages as PNG files, no window (src/app/window/render.rs)
//! PacelineApp.exe --window   the window's process, started by the tray program
#![allow(non_snake_case)]
#![cfg_attr(windows, windows_subsystem = "windows")]

mod base;
mod bus;
mod engine;
mod hub;
mod icon;
mod plugins;
mod rules;
mod signin;
mod switch;
mod updates;
mod window;

use base::*;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::*;

/// The start step that runs now, one app.log line each: when the app vanishes again, the last line names where.
static STEP: Mutex<String> = Mutex::new(String::new());
pub fn step(s: &str) {
    *STEP.lock().unwrap_or_else(|e| e.into_inner()) = s.into();
    log(&format!("start: {s}"));
}

const USAGE: &str = "PacelineApp.exe [--tray] | --switch on|off | --rule always|never|remove <exe> | --sample-procs <file> [--secs N] | --render <dir> [--fixture <status.json>]";

fn main() {
    std::panic::set_hook(Box::new(|i| {
        let s = STEP.lock().map(|s| s.clone()).unwrap_or_default();
        log(&format!("{} stopped{}: {i}", if std::env::args().any(|a| a == "--window") { "the window" } else { "the app" }, if s.is_empty() || s == "done" { String::new() } else { format!(" at start step \"{s}\"") }));
        // a thread that ends here would leave the program half working: it ends, and what watches it starts it again
        std::process::exit(101);
    }));
    paceline::util::no_error_boxes();
    std::process::exit(run(std::env::args().skip(1).collect()));
}

fn usage(what: &str) -> i32 {
    eprintln!("{what}");
    2
}

fn run(mut a: Vec<String>) -> i32 {
    if let Some(i) = a.iter().position(|x| x == "--after") {
        if let Some(old) = a.get(i + 1).and_then(|p| p.parse().ok()).and_then(paceline::kin::Owner::of) {
            old.wait(20_000);
        }
        a.drain(i..(i + 2).min(a.len()));
    }
    let arg = |i: usize| a.get(i).map(|s| s.as_str()).unwrap_or("");
    match arg(0) {
        "" => tray(true),
        m if m.eq_ignore_ascii_case("--tray") => tray(false),
        // the on/off switch without a window (the same path as the header switch): exit 0 when done
        "--switch" => {
            let (ok, say) = match arg(1) {
                "on" => switch::turn_on(),
                "off" => switch::turn_off(),
                _ => return usage("usage: PacelineApp.exe --switch on|off"),
            };
            println!("{say}");
            !ok as i32
        }
        // a row action without a window: paceline.exe writes through the validated config path; exit 0 when saved
        "--rule" => {
            if !matches!(arg(1), "always" | "never" | "remove") || arg(2).is_empty() {
                return usage("usage: PacelineApp.exe --rule always|never|remove <exe>");
            }
            let r = rules::run(&["rules", arg(1), arg(2)]);
            println!("{}", r.message());
            !r.ok as i32
        }
        "--window" => window::run(),
        "--render" => {
            if arg(1).is_empty() {
                return usage("usage: PacelineApp.exe --render <dir> [--fixture <status.json>]");
            }
            let f = a.iter().position(|x| x == "--fixture").and_then(|i| a.get(i + 1)).map(|s| s.as_str());
            window::render::all(std::path::Path::new(arg(1)), f)
        }
        "--sample-procs" => {
            let secs = a.iter().position(|x| x == "--secs").map_or(Some(2.0), |i| a.get(i + 1).and_then(|s| s.parse::<f64>().ok())).filter(|s| *s > 0.0 && *s < 3600.0);
            match secs {
                Some(s) if !arg(1).is_empty() => window::procs::cli(arg(1), s),
                _ => usage("usage: PacelineApp.exe --sample-procs <file> [--secs N]"),
            }
        }
        m => usage(&format!("unknown option {m}: usage {USAGE}")),
    }
}

/// Set from this copy's Exit until its process ends.
pub fn mark_exiting() {
    let n = ids(&format!("{}.Exiting", paceline::kin::app_mutex(&dir())));
    unsafe { CreateEventW(std::ptr::null(), 1, 1, n.as_ptr()) };
}
fn exiting(ms: u64) -> bool {
    let n = format!("{}.Exiting", paceline::kin::app_mutex(&dir()));
    let t = std::time::Instant::now();
    loop {
        if paceline::kin::exists_exact(&n) {
            return true;
        }
        if t.elapsed().as_millis() as u64 >= ms {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn tray(open: bool) -> i32 {
    // one app per install folder (a dev build or a probe's scratch install is another folder)
    let name = paceline::kin::app_mutex(&dir());
    // the running copy owns the mutex for its whole life. That it exists says nothing: a second launch that is just ending has
    // it open too, and an app started by an update at that moment must not take it for a running one (nobody would be left)
    let take = |ms: u32| unsafe {
        let m = CreateMutexW(std::ptr::null(), 0, ids(&name).as_ptr());
        let r = WaitForSingleObject(m, ms);
        if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
            return true; // (kept open: it is this process's until it ends)
        }
        CloseHandle(m);
        false
    };
    let first = take(0);
    let show = unsafe { CreateEventW(std::ptr::null(), 0, 0, ids(&format!("{name}.Show")).as_ptr()) };
    // a second launch asks the running copy to show its window, then exits (one tray icon only). A copy that is exiting (its
    // stop is not done yet) shows nothing any more: this launch waits until it is gone, then starts
    if !first {
        if open {
            // (the running copy may bring its window to the front: this launch is the one the owner clicked)
            if let Some((_, pid)) = paceline::kin::window_of(&paceline::kin::hub_class(&dir())) {
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid) };
            }
            unsafe { SetEvent(show) };
        }
        if !exiting(500) {
            return 0;
        }
        if !take(120_000) {
            const STUCK: &str = "Paceline is still closing, so it was not started again. If this stays, end PacelineApp.exe in Task Manager and open Paceline again.";
            log(STUCK);
            if !is_test() {
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(std::ptr::null_mut(), ids(STUCK).as_ptr(), ids("Paceline").as_ptr(), 0) };
            }
            return 1;
        }
        unsafe { ResetEvent(show) };
    }
    step(&format!("version {VERSION}{}, looking for an update to finish", if open { "" } else { ", to the tray" }));
    // a stop asked from here on is one of this app's time
    engine::want();
    // the install folder follows the current version (an update applied or a rollback while this app was closed); a new
    // PacelineApp.exe starts in this one's place (only when this app's version is not the current one)
    updates::clean_old();
    updates::adopt();
    if updates::adopt_error().is_none() && (updates::switched() || updates::sync_left()) && updates::sync_install().iter().any(|n| n.eq_ignore_ascii_case("PacelineApp.exe")) {
        return match updates::relaunch(!open) {
            Ok(()) => 0,
            Err(e) => {
                log(&format!("update: could not start the new app: {e}"));
                1
            }
        };
    }
    // Start with Windows: an "on" choice puts a missing Run value back. The sign-in check: was this start its own?
    step("start with Windows");
    let on = paceline::startup::choice(&root()).unwrap_or_else(|| paceline::startup::is_install(&dir()));
    signin::check(on, !open);
    match paceline::startup::heal(&root(), &dir()) {
        Ok(Some(did)) => log(&format!("start with windows: {did}")),
        Ok(None) => {}
        Err(e) => log(&format!("start with windows: {e}")),
    }
    step("tray icon");
    hub::run(open, show)
}
