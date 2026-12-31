//! paceline: CLI (launcher, MCP server, import, validate, status, update, install, signing).
use paceline::config::{ConfigStore, Source};
use paceline::updater::{self, FileEntry, Launch, Manifest, Version};
use paceline::util::{data_dir, install_root, sha256_hex};
use std::path::{Path, PathBuf};

const USAGE: &str = "paceline <command>
  run                         launcher: starts the engine, restores N-1 if a new version never turns healthy
  engine                      run the engine in this process
  stop                        ask the engine to undo its changes and stop
  status                      engine state, modes and last self-meter sample
  mcp                         stdio MCP server for Claude Code (config edits)
  validate <config.json>      validate a config file
  import <rules.ini> [--apply] [--json]   import process control rules from an ini file (dry run unless --apply)
  rules [--json]              your rules, the Never touch list and the three goals (the app's Your rules page)
  rules always <exe>          Always prioritize: High priority, never slowed, the best cores of this CPU
  rules never <exe>           Never touch: never slowed, its rule removed
  rules remove <exe>          remove the rule (and the Never touch entry) of that app
  rules edit <exe> [--priority normal|above_normal|high|none] [--cores ROLE|none] [--never-slowed yes|no] [--note TEXT, the last one]
  goal smooth|cores|prioritize on|off   the three goal switches
  games [--json]              every process Paceline treats as a game, why, when last seen, your overrides
  games always|never|auto <exe>   Always a game / Never a game / let detection decide
  jobs                        the limit on heavy starts, its test, and the servers marked never pause
  jobs limit on|off           new heavy jobs wait at their start while RAM is short
  jobs test <minutes>|off     test it: on and off in turns of that many minutes (scripts/limit-report.mjs reads the result)
  jobs never-pause <id> <name> | jobs may-pause <id>   a server that is never paused (the ids: Overview, Your background jobs)
  leaks ignore|watch <program>   do not tell / tell again when that program keeps growing
  explorer restart            restart Windows Explorer now, without asking: the taskbar is gone for a few seconds, folder
                              windows close, a file copy that runs in Explorer stops
  update check                check GitHub releases now; a newer one is downloaded and verified, not applied
  update apply                make the downloaded update current (it starts at the next engine start)
  update rollback             go back to N-1
  update auto on|off          check for updates when Paceline starts (default on)
  update channel stable|beta  the update channel (overrides the config's update.channel)
  update status               the hub's update state line (state/update-status.json) as JSON
  install                     copy into the install root, turn on Start with Windows (user Run key)
  uninstall                   turn off Start with Windows (files stay)
  startup [on|off]            Start with Windows: show, turn on, turn off
  keygen <keyfile>            new release signing key, sealed with a passphrase you type twice (not shown); never overwrites a file
  sign-release <keyfile> <version> <stable|beta> <base-url> <out-dir> <exe>...
  sign-file <keyfile> <file>  detached signature (priors packs) -> <file>.sig
  aggregate <stats.jsonl> <seq> <out pack.json>   build a priors pack from stats records";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = install_root();
    // whatever a command starts ends with it; only the launcher's engine is on its own (src/kin.rs)
    if args.first().is_none_or(|a| a != "run") {
        paceline::kin::children_end_with_me();
    }
    let r = match args.first().map(|s| s.as_str()) {
        Some("run") => launcher(&root),
        Some("engine") if !paceline::util::single_instance(paceline::util::ENGINE_MUTEX) => Err("another Paceline engine already runs in this session".into()),
        Some("engine") => run_engine(&root).map(|c| println!("engine exited {c}")),
        Some("stop") => {
            // state/stop is the request (the engine removes it when its undo is saved); state/stop-asked stays, with a new
            // text for every stop: the app compares it with the text it found at its start (src/app/engine.rs ensure)
            let d = root.join("state");
            let _ = std::fs::create_dir_all(&d);
            let asked = || std::fs::write(d.join("stop-asked"), format!("{} {}", paceline::util::now_ms(), std::process::id())).is_ok();
            let said = asked();
            let r = std::fs::write(d.join("stop"), "stop").map_err(|e| e.to_string());
            // another program holds stop-asked just now: tried on for up to 3 s, so the app hears of this stop too
            let t = std::time::Instant::now();
            while !said && t.elapsed().as_secs() < 3 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                if asked() {
                    break;
                }
            }
            r
        }
        Some("status") => status(&root),
        Some("mcp") => keep_job_roots(&root).and_then(|_| paceline::mcp::serve_stdio(&mut ConfigStore::new(&data_dir(&root))).map_err(|e| e.to_string())),
        Some("validate") if args.len() == 2 => validate(&args[1]),
        Some("import") if args.len() >= 2 => import(&root, &args[1], args.iter().any(|a| a == "--apply"), args.iter().any(|a| a == "--json")),
        Some("rules") => rules_cmd(&root, &args[1..]),
        Some("games") => games_cmd(&root, &args[1..]),
        Some("goal") if args.len() == 3 && (args[2] == "on" || args[2] == "off") => goal_cmd(&root, &args[1], args[2] == "on"),
        // the Memory plugin's switch on the Plugins page: config.json memory.enabled
        Some("memory") if args.len() == 2 && (args[1] == "on" || args[1] == "off") => {
            let on = args[1] == "on";
            edit_config(
                &root,
                |c| {
                    let mut n = c.clone();
                    n.memory.switch(on, paceline::collectors::live::ram_mb().map_or(0.0, |m| m.1));
                    Ok(n)
                },
                &format!("memory {}", args[1]),
            )
        }
        Some("jobs" | "leaks") => choose_cmd(&root, &args),
        Some("explorer") if args.len() == 2 && args[1] == "restart" => paceline::explorer::restart_command(&root).map(|w| println!("{w}")),
        Some("explorer") => Err("usage: paceline explorer restart".into()),
        Some("update") if args.get(1).map(|s| s.as_str()) == Some("check") => update_check(&root),
        Some("update") if args.get(1).map(|s| s.as_str()) == Some("apply") => {
            updater::apply_ready(&root).map(|v| match v {
                Some(v) => {
                    settle_status(&root);
                    println!("{v} is now current; it starts the next time the engine starts")
                }
                None => println!("no downloaded update waiting"),
            })
        }
        Some("update") if args.get(1).map(|s| s.as_str()) == Some("rollback") => {
            // an engine that crashed may have left changes the older version cannot read: undone first. Going back is never
            // refused for it (the version that is left may not start at all)
            let st = updater::load_state(&root);
            if !st.previous.is_empty() {
                if let Err(e) = paceline::engine::undo_left(&root, &st.current, || ()) {
                    eprintln!("the changes of a crashed engine could not be undone first: {e}");
                }
            }
            updater::go_back(&root).map(|v| {
                settle_status(&root);
                println!("rolled back to {v}; restart the launcher")
            })
        }
        // the app, at its start, when it is newer than the version in use (a zip unpacked over the install)
        Some("update") if args.len() == 3 && args[1] == "adopt" => {
            let ver = env!("CARGO_PKG_VERSION");
            if args[2] != ver {
                Err(format!("{}this paceline.exe is {ver}, not {}", updater::NOT_TAKEN, args[2]))
            } else {
                std::env::current_exe().map_err(|e| e.to_string()).and_then(|me| take_over(&root, me.parent().unwrap_or(&root), ver, false)).map(|_| {
                    settle_status(&root);
                    println!("{ver} is now the version in use")
                })
            }
        }
        Some("update") if args.get(1).map(|s| s.as_str()) == Some("auto") && matches!(args.get(2).map(|s| s.as_str()), Some("on" | "off")) => {
            let _held = updater::lock_state(&root);
            let mut st = updater::load_state(&root);
            st.auto_off = args[2] == "off";
            updater::save_state(&root, &st).map(|_| println!("check for updates when Paceline starts: {}", args[2]))
        }
        Some("update") if args.get(1).map(|s| s.as_str()) == Some("channel") && matches!(args.get(2).map(|s| s.as_str()), Some("stable" | "beta")) => {
            let _held = updater::lock_state(&root);
            let mut st = updater::load_state(&root);
            st.channel = args[2].clone();
            updater::save_state(&root, &st).map(|_| println!("update channel: {}", args[2]))
        }
        Some("update") if args.get(1).map(|s| s.as_str()) == Some("status") => {
            println!("{}", serde_json::to_string_pretty(&updater::read_status(&root)).unwrap());
            Ok(())
        }
        Some("install") => install(&root),
        Some("uninstall") => paceline::startup::set(false, &root).map(|_| println!("Start with Windows removed")),
        Some("startup") => match args.get(1).map(|s| s.as_str()) {
            Some("on") => paceline::startup::set(true, &root).map(|_| println!("on: {}", paceline::startup::command_for(&root))),
            Some("off") => paceline::startup::set(false, &root).map(|_| println!("off")),
            _ => paceline::startup::is_on_for(&root).map(|on| println!("{}", if on { "on" } else { "off" })),
        },
        Some("keygen") if args.len() == 2 => keygen(&args[1]),
        Some("sign-release") if args.len() >= 7 => sign_release(&args[1..]),
        Some("sign-file") if args.len() == 3 => sign_file(&args[1], &args[2]),
        Some("aggregate") if args.len() == 4 => aggregate(&args[1], &args[2], &args[3]),
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        // the app tells a refusal (put the version in use back) from a failure that may pass (src/app/updates.rs adopt)
        std::process::exit(if e.starts_with(updater::NOT_TAKEN) { 3 } else if e.starts_with(updater::NOT_NEWER) { 4 } else { 1 });
    }
}

/// The files in `from` become the version in use. Its engine is started once first (to say its version), except when the
/// app only asks and the answer is no anyway.
fn take_over(root: &Path, from: &Path, ver: &str, asked: bool) -> Result<(), String> {
    paceline::util::no_error_boxes();
    let st = updater::load_state(root);
    let newer = Version::parse(ver)? > Version::parse(&st.current).unwrap_or(Version::parse("0.0.0")?);
    if asked || newer && !st.bad.iter().any(|b| b == ver) {
        updater::engine_answers(&from.join("paceline-engine.exe"), ver)?;
    }
    updater::adopt(root, from, ver, asked)
}

/// After a switch made without the engine: the hub's line must not speak of the version before.
fn settle_status(root: &Path) {
    let key = ConfigStore::new(&data_dir(root)).load().map(|c| updater::release_key(&c.update)).unwrap_or_else(|_| updater::release_key(&Default::default()));
    if let Some(s) = updater::start_status(&updater::load_state(root), &updater::read_status(root), &key, paceline::util::now_secs()) {
        updater::write_status(root, &s);
    }
}

fn run_engine(root: &Path) -> Result<i32, String> {
    let r = paceline::engine::run(root);
    updater::stop_checks(root);
    r
}

fn launcher(root: &Path) -> Result<(), String> {
    paceline::util::no_error_boxes();
    let (beat, mine) = (paceline::kin::Beat::new(paceline::kin::ENGINE_BEAT), paceline::kin::Beat::new(paceline::kin::LAUNCHER_BEAT));
    let (mut hub, mut pause, mut rest) = (paceline::kin::HubWatch::new(root), paceline::kin::Pause::default(), paceline::kin::Rest::default());
    // one launcher per session: a second chain (two starters, or the app starting one while this
    // session runs) leaves supervising, and the stop file, to the running one
    if !paceline::util::single_instance(paceline::util::SESSION_MUTEX) {
        return Ok(());
    }
    // a stop file left from before this session (Exit or `paceline stop` while no Paceline ran)
    // is judged ONCE, here, against the session's start (the starter's creation time when the
    // starter started this launcher, else this launcher's). Never again in this session: every engine below is told
    // so (SESSION_ENV) and obeys any stop file it finds, so a stop asked while an engine starts or
    // in a restart gap is obeyed whatever the clock did meanwhile. An engine still running from an
    // ended launcher owns the stop file: not judged then.
    let session_t0 = paceline::util::launcher_session_t0(root);
    let mut session = paceline::util::SESSION_JUDGED;
    if !paceline::util::mutex_exists(paceline::util::ENGINE_MUTEX) && paceline::engine::discard_stale_stop(&root.join("state").join("stop"), session_t0) {
        session = paceline::util::SESSION_STALE_DROPPED;
    }
    {
        let _held = updater::lock_state(root);
        updater::clean_replaced(root);
    }
    loop {
        let held = updater::lock_state(root);
        let mut st = updater::load_state(root);
        if st.current.is_empty() {
            st.current = env!("CARGO_PKG_VERSION").into();
        }
        let launch = st.on_launch();
        updater::save_state(root, &st)?;
        drop(held);
        let ver = match &launch {
            Launch::Normal(v) | Launch::Probation(v) => v.clone(),
            Launch::RolledBack { to, .. } => to.clone(),
        };
        let mut exe = updater::app_dir(root, &ver).join("paceline-engine.exe");
        if !exe.exists() {
            exe = std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("paceline-engine.exe");
        }
        let probation = matches!(launch, Launch::Probation(_));
        // an older version comes back: what a crashed newer one left is undone before it, by one that can read it
        let own = env!("CARGO_PKG_VERSION");
        let left = match &launch {
            Launch::RolledBack { from, .. } => Some(from.as_str()),
            _ if matches!((Version::parse(&ver), Version::parse(own)), (Ok(a), Ok(b)) if a < b) => Some(own),
            _ => None,
        };
        if let Some(Err(e)) = left.map(|from| paceline::engine::undo_left(root, from, || mine.set())) {
            engine_event(root, &format!("the changes of a crashed engine could not be undone before going back: {e}"));
        }
        let started = std::time::SystemTime::now();
        let child = paceline::util::hidden(&exe.to_string_lossy()).env("PACELINE_ROOT", root).env(paceline::util::SESSION_ENV, session).spawn();
        let mut child = match child {
            Ok(c) => c,
            // an update that cannot be started at all (damaged, blocked by an antivirus) is a failed launch too:
            // counted by on_launch, and the previous version comes back after MAX_ATTEMPTS
            Err(_) if probation => {
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        session = paceline::util::SESSION_JUDGED;
        let mut marked = false;
        let born = paceline::util::awake_secs();
        let (mut quiet, mut spoke) = (paceline::kin::Silence::default(), false);
        beat.take();
        let code = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break s.code().unwrap_or(1);
            }
            mine.set();
            hub.tick(paceline::util::awake_secs());
            rest.look();
            // an engine that gives no sign of life any more is ended; the next one undoes what it left (its first start
            // reads the store and can take longer; an older engine never gives a sign and is not judged)
            let alive = beat.take();
            spoke |= alive;
            if quiet.look(paceline::util::awake_secs(), alive, paceline::kin::HUNG_SECS) && spoke {
                engine_event(root, "the engine gave no sign of life for 3 minutes: ended and started again");
                let _ = child.kill();
                let _ = child.wait();
                break -1;
            }
            if !marked {
                let h = updater::health_path(root, &ver);
                if std::fs::metadata(&h).and_then(|m| m.modified()).map(|m| m >= started).unwrap_or(false) {
                    let _held = updater::lock_state(root);
                    let mut s = updater::load_state(root);
                    s.on_healthy(&ver);
                    updater::save_state(root, &s)?;
                    marked = true;
                }
            }
            // a build on probation that never writes its health file within the window is a
            // failed launch: stop the child we started, relaunch (N-1 after MAX_ATTEMPTS)
            let waited = started.elapsed().map(|d| d.as_secs()).unwrap_or(0);
            if updater::probation_failed(probation, marked, false, waited) {
                let _ = child.kill();
                let _ = child.wait();
                break -1;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        };
        if !marked && std::fs::metadata(updater::health_path(root, &ver)).and_then(|m| m.modified()).map(|m| m >= started).unwrap_or(false) {
            let _held = updater::lock_state(root);
            let mut s = updater::load_state(root);
            s.on_healthy(&ver);
            updater::save_state(root, &s)?;
            marked = true;
        }
        if code == paceline::engine::EXIT_ALREADY_RUNNING || code == paceline::engine::EXIT_STOPPED {
            // another engine already runs in this session, or the engine stopped on a stop request
            // (Exit, `paceline stop`) after undoing its changes: nothing more to supervise, and a
            // stop is never counted as a failed probation launch (a health file the engine wrote is marked
            // first, above, so a stop during probation never leaves it unmarked; on_stopped takes the try back)
            if probation && !marked {
                let _held = updater::lock_state(root);
                let mut s = updater::load_state(root);
                s.on_stopped(&ver);
                updater::save_state(root, &s)?;
            }
            return Ok(());
        }
        // on probation, an exit before the health file (code 0 included) is a failed launch too
        if updater::probation_failed(probation, marked, true, 0) {
            continue;
        }
        match code {
            0 => return Ok(()),
            paceline::engine::EXIT_UPDATE => continue,
            // the first wait is 10 s, each one after it longer: an engine that cannot run is not started in a loop
            _ => {
                let now = paceline::util::awake_secs();
                let wait = pause.ended(now, now - born);
                let until = now + wait;
                // a stop asked meanwhile ends the session: the engine that starts next would only obey it
                while paceline::util::awake_secs() < until && !root.join("state").join("stop").exists() {
                    mine.set();
                    hub.tick(paceline::util::awake_secs());
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
        }
    }
}

/// A row for the launcher's own acts, next to the engine's events.
fn engine_event(root: &Path, what: &str) {
    let mut s = paceline::storage::Store::new(&data_dir(root).join("store"), 30, u64::MAX);
    let now = paceline::util::now_secs();
    s.push("events", &serde_json::json!({"ts": now, "event": what}));
    let _ = s.flush(now);
}

fn status(root: &Path) -> Result<(), String> {
    let d = data_dir(root);
    let st: paceline::engine::EngineState = paceline::engine::load_json(&d.join("state.json"));
    let up = updater::load_state(root);
    let cfg = ConfigStore::new(&d).load().map_err(|e| e.join("; "))?;
    // the engine's own budget verdict (its last self-meter sample), as the engine derives it;
    // no sample = budget unproven (the health report shows it unmet)
    let store = paceline::storage::Store::new(&d.join("store"), 30, u64::MAX);
    let last_meter = store.read_stored("meter").last().cloned();
    // the ONE health report evidence the engine uses too
    let ev = paceline::engine::promotion_evidence(&store, &st, paceline::util::now_secs(), cfg.enforce.baseline_days, &mut Default::default());
    println!("root {}\nversion {} (pending {:?}, previous {})", root.display(), up.current, up.pending, up.previous);
    println!("baseline data {:.1} days, rules live for {:.1} days, learning {}", ev.baseline_days, ev.rules_live_days, if st.learning_off { "off" } else { "on" });
    use paceline::shadow::{mode_for, promotion_conditions, Feature};
    for (n, f) in [("rules", Feature::Rules), ("restraint", Feature::Restraint), ("power", Feature::Power), ("hold", Feature::Hold), ("learner", Feature::Learner)] {
        println!("{n}: {:?}", mode_for(f, &cfg, &ev));
    }
    // your background jobs: what is set up, and what is paused now (the journal's open rows)
    let h = &cfg.hold;
    let on = |b: bool| if b && h.enabled && !h.roots().is_empty() { "on" } else { "off" };
    let file = if h.pause_file.is_empty() { "none" } else if paceline::engine::pause_file_name(&h.pause_file).is_some() { "there: jobs are held" } else { "not there" };
    let log = if h.log_file.is_empty() { "none" } else { &h.log_file };
    println!("your jobs: {} job patterns, busy-disk hold {}, memory rule {}, low priority {}, jobs under claude.exe {}, pause file {file}, log {log}", h.roots().len(), on(h.disk), on(h.memory), on(h.low_priority), if h.claude_jobs { "held too" } else { "left out" });
    println!("paused jobs leave memory: {}", on(h.free_memory));
    let (c, warning) = paceline::config::Choices::load_checked(&d, None);
    println!("heavy jobs wait for RAM: {}{}{}", on(c.start_limit), if c.test_minutes(paceline::util::now_secs()) > 0 { format!(", tested in blocks of {} minutes", c.start_test_minutes) } else { String::new() }, warning.map(|w| format!(" (warning: {w})")).unwrap_or_default());
    let journal = paceline::shadow::read_rows(store.read_stored("journal"));
    let closed: std::collections::HashSet<u64> = journal.iter().filter_map(|e| e.undo_of).collect();
    let open: Vec<_> = journal
        .iter()
        .filter(|e| e.kind == "live" && !closed.contains(&e.id))
        // a pause made by handle ends with its engine, whatever the journal still says
        .filter(|e| e.before != paceline::actuate::PAUSED_BY_HANDLE || paceline::util::mutex_exists(paceline::util::ENGINE_MUTEX))
        .cloned()
        .collect();
    let q = &cfg.pressure;
    println!("when the PC chokes: {}", if !q.enabled || !cfg.restraint.enabled { "nothing (pressure.enabled or restraint.enabled is false)".to_string() } else { format!("background apps are slowed{}{}", if q.games { ", and for as long as a game runs" } else { "" }, if q.pause && h.enabled && !h.roots().is_empty() { format!(", your jobs paused after {} s when that is not enough", q.pause_after_secs) } else { String::new() }) });
    let paused = paceline::jobs::paused(&open);
    for g in paused.as_array().into_iter().flatten() {
        println!("paused now: {} processes for {} s ({}): {}", g["count"], paceline::util::now_secs().saturating_sub(g["since"].as_u64().unwrap_or(0)), g["part"].as_str().unwrap_or(""), g["why"].as_str().unwrap_or(""));
    }
    if paused.as_array().is_none_or(|a| a.is_empty()) {
        println!("paused now: nothing");
    }
    let conds = promotion_conditions(&cfg, &ev);
    let met = conds.iter().filter(|c| c.met).count();
    println!("health checks: {met} of {} met (a report only: every part acts from day 1, none waits on these)", conds.len());
    for c in &conds {
        println!("  [{}] {} - {}", if c.met { "met" } else { "unmet" }, c.label, c.detail);
    }
    match &last_meter {
        Some(m) => println!("last self-meter: {m}"),
        None => println!("last self-meter: none yet (budget unproven)"),
    }
    // changes Paceline could not undo, of programs that still run: those the page lists, with what to do, and those that wait
    let act = paceline::actuate::WinActuator::default();
    let left: Vec<_> = paceline::shadow::left_in_place(&journal).into_iter().map(|x| x.0).filter(|e| !paceline::shadow::gone(&act, e)).collect();
    let page = paceline::bus::http(cfg.view.port, "GET", "/api/status", "", 2).ok().and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()).map(|r| r["status"].clone());
    // (another folder's engine can answer on the port)
    let page = page.filter(|s| s["root"].as_str().is_some_and(|r| Path::new(r) == root || std::fs::canonicalize(r).ok().is_some_and(|r| std::fs::canonicalize(root).ok() == Some(r))));
    let (need, wait) = paceline::shadow::stuck_lines(&left, page.as_ref());
    println!("changes that need your action: {}", need.len());
    need.iter().for_each(|l| println!("  {l}"));
    println!("changes that wait, nothing for you to do: {}{}", wait.len(), if wait.is_empty() { "" } else if page.is_some() { " (Paceline tries again by itself)" } else { " (Paceline is off or does not answer; it goes on with them when it runs)" });
    wait.iter().for_each(|l| println!("  {l}"));
    println!("store {} bytes", store.total_bytes());
    Ok(())
}

fn validate(path: &str) -> Result<(), String> {
    let t = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    paceline::config::parse(&t).map_err(|e| e.join("\n"))?;
    println!("valid");
    Ok(())
}

/// One edit of the app ("Your rules" page, row actions, goal switches): a whole new config through
/// ConfigStore::apply_owner (validate, backup, write; no probation) as Source::User, under the
/// config lock (no lost update when two edits run at once); prints the diff it wrote.
/// The Games view's list and its overrides: `games [--json]`, `games always|never|auto <exe>`.
fn games_cmd(root: &Path, a: &[String]) -> Result<(), String> {
    let arg = |i: usize| a.get(i).map(|s| s.as_str()).unwrap_or("");
    match arg(0) {
        "" | "--json" => {
            let d = data_dir(root);
            let cfg = ConfigStore::new(&d).load().map_err(|e| e.join("; "))?;
            let st: paceline::engine::EngineState = paceline::engine::load_json(&d.join("state.json"));
            let running: Vec<String> = paceline::collectors::live::processes().into_iter().map(|p| p.exe).collect();
            let v = paceline::engine::games_list(&st, &cfg.games, &running);
            if arg(0) == "--json" {
                println!("{v}");
            } else {
                for g in v["games"].as_array().into_iter().flatten() {
                    println!("{:<32} {:<10} {}", g["exe"].as_str().unwrap_or(""), g["override"].as_str().unwrap_or("detected"), g["why"].as_str().unwrap_or(""));
                }
            }
            Ok(())
        }
        how @ ("always" | "never" | "auto") if a.len() == 2 => {
            let exe = arg(1).to_string();
            edit_config(
                root,
                |c| {
                    let mut n = c.clone();
                    n.games.set(&exe, how)?;
                    Ok(n)
                },
                &format!("{exe}: {}", match how { "always" => "always a game", "never" => "never a game", _ => "detection decides" }),
            )
        }
        _ => Err("usage: paceline games [--json] | games always|never|auto <exe>".into()),
    }
}

/// Before a config write: an older install's job patterns (engine::keep_job_roots).
fn keep_job_roots(root: &Path) -> Result<(), String> {
    paceline::engine::keep_job_roots(&data_dir(root), paceline::collectors::governor2_root).map(|_| ())
}

fn edit_config(root: &Path, f: impl Fn(&paceline::config::Config) -> Result<paceline::config::Config, String>, what: &str) -> Result<(), String> {
    keep_job_roots(root)?;
    let d = data_dir(root);
    let mut store = ConfigStore::new(&d);
    store.hold_lock(std::time::Duration::from_secs(15))?;
    let base = store.load().map_err(|e| e.join("; "))?;
    let new = f(&base)?;
    // refused (a protected name, an invalid value): nothing written; else the config and the backups a rollback
    // restores get the edit as one step, so a rollback never drops it and a killed edit never half lands
    let rep = paceline::rules::save(&mut store, &base, &new).map_err(|e| e.join("\n"))?;
    for l in &rep.diff {
        println!("{l}");
    }
    println!("{what}: {}", if rep.applied { "saved" } else { "nothing to change" });
    Ok(())
}

/// What the owner chooses in the window (data/choices.json).
fn choose_cmd(root: &Path, a: &[String]) -> Result<(), String> {
    use paceline::config::Choices;
    let (d, now) = (data_dir(root), paceline::util::now_secs());
    let w: Vec<&str> = a.iter().map(|x| x.as_str()).collect();
    let edit = |f: &dyn Fn(&mut Choices), what: String| Choices::edit(&d, f).map(|new| println!("{what}: {}", if new { "saved" } else { "nothing to change" }));
    match &w[..] {
        ["jobs"] => {
            let c = Choices::read(&d)?;
            println!("heavy jobs wait for RAM: {} ({} s at most), test: {}", if c.start_limit { "on" } else { "off" }, c.start_wait_secs, if c.test_minutes(now) == 0 { "none".into() } else { format!("blocks of {} minutes, ends by itself {}", c.start_test_minutes, paceline::leaks::when(c.start_test_ends, now)) });
            c.never_pause.iter().for_each(|(id, n)| println!("never paused: {id} {n}"));
            Ok(())
        }
        ["jobs", "limit", x @ ("on" | "off")] => edit(&|c| c.set_limit(*x == "on"), format!("heavy jobs wait for RAM {x}")),
        ["jobs", "test", "off"] => edit(&|c| c.set_test(0, now), "test off".into()),
        ["jobs", "test", n] => match n.parse::<u64>() {
            Ok(m) if (5..=720).contains(&m) => edit(&|c| c.set_test(m, now), format!("test in blocks of {m} minutes, for {} days at most", Choices::TEST_DAYS)),
            _ => Err(format!("{n}: 5 to 720 minutes, or off")),
        },
        ["jobs", "never-pause", id, name] if id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit()) => edit(&|c| drop(c.never_pause.insert(id.to_string(), name.chars().take(80).collect())), format!("never pause {name}")),
        ["jobs", "may-pause", id] => edit(&|c| drop(c.never_pause.remove(*id)), "may be paused in games again".into()),
        ["leaks", how @ ("ignore" | "watch"), who] if !who.trim().is_empty() => edit(&|c| {
            c.ignore_leaks.retain(|x| !x.eq_ignore_ascii_case(who));
            c.ignore_leaks.extend((*how == "ignore").then(|| who.to_string()));
        }, format!("{how} {who}")),
        _ => Err("usage: paceline jobs [limit on|off | test <minutes>|off | never-pause <id> <name> | may-pause <id>] | leaks ignore|watch <program>".into()),
    }
}

/// A goal switch: "smooth" is restraint.enabled in config.json; "cores" and "prioritize" are in
/// data/goals.json (never config.json keys, so the previous version still reads the config).
fn goal_cmd(root: &Path, which: &str, on: bool) -> Result<(), String> {
    let d = data_dir(root);
    let what = format!("goal {which} {}", if on { "on" } else { "off" });
    // an unreadable goals.json is never rewritten from the defaults: the edit is refused
    let read_goals = || paceline::config::GoalsCfg::read(&d).map(|g| g.unwrap_or_default()).map_err(|e| format!("{e}; nothing changed"));
    if which == "smooth" {
        let g = read_goals()?;
        return edit_config(root, |c| paceline::rules::goal(c, &g, which, on).map(|x| x.0), &what);
    }
    let _lock = paceline::config::ConfigLock::take(&d, std::time::Duration::from_secs(15))?;
    let cfg = ConfigStore::new(&d).load().map_err(|e| e.join("; "))?;
    let g = read_goals()?;
    let (_, ng) = paceline::rules::goal(&cfg, &g, which, on)?;
    let changed = ng != g;
    if changed {
        ng.save(&d).map_err(|e| e.to_string())?;
    }
    println!("{what}: {}", if changed { "saved" } else { "nothing to change" });
    Ok(())
}

fn note_of(a: &[String]) -> (&[String], Option<&str>) {
    match a {
        [head @ .., k, text] if k == "--note" => (head, Some(text.as_str())),
        _ => (a, None),
    }
}
fn rules_cmd(root: &Path, a: &[String]) -> Result<(), String> {
    let arg = |i: usize| a.get(i).map(|s| s.as_str()).unwrap_or("");
    // (the note is free text, so it is the last one and no other is looked for in it)
    let (a, note) = note_of(a);
    let opt = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).map(|s| s.as_str());
    let today = paceline::util::local_day_string(paceline::util::now_secs());
    match arg(0) {
        "" | "--json" => rules_list(root, arg(0) == "--json"),
        "always" if a.len() == 2 => {
            let topo = paceline::collectors::Topology { sets: paceline::collectors::live::cpu_sets() };
            let best = paceline::rules::best_cpu_set(&topo, &paceline::rules::cpu_brand());
            edit_config(root, |c| paceline::rules::always(c, arg(1), best, &today), &format!("always prioritize {} (High priority, never slowed, {best})", arg(1)))
        }
        "never" if a.len() == 2 => edit_config(root, |c| paceline::rules::never(c, arg(1), &today), &format!("never touch {}", arg(1))),
        "remove" if a.len() == 2 => edit_config(root, |c| paceline::rules::remove(c, arg(1)), &format!("remove {}", arg(1))),
        "edit" if a.len() >= 2 => {
            let pr = opt("--priority").map(|p| if p == "none" { "" } else { p });
            let cores = opt("--cores").map(|p| if p == "none" { "" } else { p });
            let calm = match opt("--never-slowed") {
                Some("yes") => Some(true),
                Some("no") => Some(false),
                None => None,
                Some(x) => return Err(format!("--never-slowed {x}: yes or no")),
            };
            let new = |c: &paceline::config::Config| {
                let n = paceline::rules::edit(c, arg(1), pr, cores, calm)?;
                note.map_or(Ok(n.clone()), |t| paceline::rules::set_note(&n, arg(1), t))
            };
            edit_config(root, new, &format!("edit {}", arg(1)))
        }
        _ => Err("usage: paceline rules [--json] | rules always|never|remove <exe> | rules edit <exe> [--priority P] [--cores ROLE] [--never-slowed yes|no] [--note TEXT]".into()),
    }
}

fn rules_list(root: &Path, as_json: bool) -> Result<(), String> {
    let d = data_dir(root);
    let cfg = ConfigStore::new(&d).load().map_err(|e| e.join("; "))?;
    let store = paceline::storage::Store::new(&d.join("store"), 30, u64::MAX);
    // the last week of the journal: enough for the last hour and a recent "last applied", and the
    // page's read stays small however long the store keeps journals
    let now = paceline::util::now_secs();
    let week = paceline::util::parse_day(&paceline::util::day_string(now)).map(|t| t - 7).unwrap_or(i64::MIN);
    let journal = paceline::shadow::read_rows(store.read_stored_since("journal", week));
    let running: Vec<String> = paceline::collectors::live::processes().into_iter().map(|p| p.exe).collect();
    let topo = paceline::collectors::Topology { sets: paceline::collectors::live::cpu_sets() };
    let best = paceline::rules::best_cpu_set(&topo, &paceline::rules::cpu_brand());
    let (goals, goals_warning) = paceline::config::GoalsCfg::load_checked(&d, None);
    let mut v = paceline::rules::list(&cfg, &goals, &journal, &running, now, best, topo.hybrid());
    // the app shows this above the goal switches (an unreadable goals.json never reads as "on")
    let pressure_warning = paceline::config::load_pressure(&d, None).1;
    let warnings: Vec<String> = goals_warning.into_iter().chain(pressure_warning).collect();
    v["goals_warning"] = serde_json::json!(if warnings.is_empty() { None } else { Some(warnings.join(". ")) });
    let (c, warning) = paceline::config::Choices::load_checked(&d, None);
    v["choices"] = serde_json::json!({"start_limit": c.start_limit, "start_wait_secs": c.start_wait_secs, "start_test_minutes": c.start_test_minutes, "start_test_ends": c.start_test_ends, "warning": warning});
    for w in &warnings {
        if !as_json {
            println!("warning: {w}");
        }
    }
    if as_json {
        println!("{v}");
        return Ok(());
    }
    for g in v["goals"].as_array().into_iter().flatten() {
        println!("[{}] {}: {}", if g["on"] == true { "on " } else { "off" }, g["name"].as_str().unwrap_or(""), g["did"].as_str().unwrap_or(""));
    }
    for r in v["rules"].as_array().into_iter().flatten() {
        let gets: Vec<&str> = r["gets"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        println!("{} ({}): {}{}", r["name"].as_str().unwrap_or(""), r["from"].as_str().unwrap_or(""), gets.join(", "), if r["running"] == true { "; running now" } else { "" });
    }
    Ok(())
}

fn import(root: &Path, ini: &str, apply: bool, as_json: bool) -> Result<(), String> {
    let t = paceline::import::read_text(Path::new(ini))?;
    if apply {
        keep_job_roots(root)?;
    }
    let d = data_dir(root);
    let mut store = ConfigStore::new(&d);
    if apply {
        store.hold_lock(std::time::Duration::from_secs(15))?;
    }
    let base = store.load().map_err(|e| e.join("; "))?;
    // a rule the import adds carries the day it was added in its note (the app's "since")
    let today = paceline::util::local_day_string(paceline::util::now_secs());
    let run = |base: &paceline::config::Config| {
        let mut r = paceline::import::import(&t, base);
        for rule in r.config.rules.iter_mut() {
            if rule.note == paceline::rules::IMPORT_NOTE && !base.rules.iter().any(|b| b.name.eq_ignore_ascii_case(&rule.name)) {
                rule.note = format!("{} on {today}", paceline::rules::IMPORT_NOTE);
            }
        }
        r
    };
    let r = run(&base);
    if as_json {
        // the app's Import rules from .ini file preview (dry run) and apply: the rules it adds or changes
        let changed: Vec<serde_json::Value> = r
            .config
            .rules
            .iter()
            .filter(|n| !base.rules.iter().any(|b| b == *n))
            .map(|n| serde_json::json!({"name": n.name, "gets": paceline::rules::gets(n), "new": !base.rules.iter().any(|b| b.name.eq_ignore_ascii_case(&n.name))}))
            .collect();
        let excl: Vec<&String> = r.config.exclusions.iter().filter(|x| !base.exclusions.contains(x)).collect();
        let mut applied = false;
        let mut errors: Vec<String> = Vec::new();
        if apply && (!changed.is_empty() || !excl.is_empty()) {
            // the app's import is the owner's own edit: never on probation, and in the backups a
            // rollback restores too (only once it validates)
            match paceline::rules::save_as(&mut store, &base, &r.config, Source::Import) {
                Ok(rep) => applied = rep.applied,
                Err(e) => errors = e,
            }
        }
        println!(
            "{}",
            serde_json::json!({"file": ini, "rules": changed, "never_touch": excl, "notes": r.notes, "imported": r.imported, "applied": applied, "errors": errors,
                "skipped_never_touch": r.never_touch_skipped, "listed_twice": r.twice})
        );
        return if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) };
    }
    for n in &r.notes {
        println!("note: {n}");
    }
    for n in &r.never_touch_skipped {
        println!("{n}: Skipped: you set Never touch");
    }
    for n in &r.twice {
        println!("{n}: listed twice, last one used");
    }
    let new_exclusions = r.config.exclusions.len().saturating_sub(base.exclusions.len());
    if r.imported == 0 && new_exclusions == 0 {
        return Err(format!("nothing imported from {ini}: no process rules or exclusions found (see the notes above)"));
    }
    let rep = store.apply(&serde_json::to_string_pretty(&r.config).unwrap(), Source::Import, !apply).map_err(|e| e.join("\n"))?;
    for l in &rep.diff {
        println!("{l}");
    }
    println!("{} processes imported; {}", r.imported, if rep.applied { "applied" } else { "dry run (add --apply to write)" });
    Ok(())
}

fn update_check(root: &Path) -> Result<(), String> {
    let cfg = ConfigStore::new(&data_dir(root)).load().map_err(|e| e.join("; "))?;
    // the version in use, not this program's own: right after an update this may still be the old paceline.exe
    let cur = Version::parse(&updater::load_state(root).current).or_else(|_| Version::parse(env!("CARGO_PKG_VERSION")))?;
    let now = paceline::util::now_secs();
    let r = updater::check_and_download(root, &cfg.update, &cur, &mut updater::Curl(root), now, &mut |s| updater::write_status(root, s));
    match r? {
        Some(v) => println!("{v} downloaded and verified; it is applied on Restart to update in the app, or at the next start (the previous version comes back by itself if {v} never turns healthy)"),
        None => println!("up to date ({cur})"),
    }
    Ok(())
}

fn install(root: &Path) -> Result<(), String> {
    let ver = env!("CARGO_PKG_VERSION");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    take_over(root, me.parent().ok_or("no folder")?, ver, true)?;
    settle_status(root);
    let launcher = root.join("paceline.exe");
    if me != launcher {
        std::fs::copy(&me, &launcher).map_err(|e| e.to_string())?;
    }
    // logon task target: the GUI-subsystem engine exe in "run" mode starts this console
    // launcher hidden, so no console window opens at logon
    let starter = root.join("paceline-engine.exe");
    let engine_src = me.with_file_name("paceline-engine.exe");
    if engine_src != starter {
        std::fs::copy(&engine_src, &starter).map_err(|e| format!("paceline-engine.exe: {e}"))?;
    }
    // Start with Windows: the user's Run key (no scheduled task, no admin), like auto-fan-curve;
    // the view and `paceline startup on|off` turn it on and off
    // a value that starts another folder (another install) is left alone, as the app does
    match paceline::startup::set(true, root) {
        Ok(()) => println!("installed {ver} under {}; starts when you sign in", root.display()),
        Err(e) => println!("installed {ver} under {}; Start with Windows not changed: {e}", root.display()),
    }
    Ok(())
}

/// A passphrase: PACELINE_KEY_PASS (a script's), else one line typed without being shown.
fn passphrase(ask: &str) -> Result<String, String> {
    if let Ok(p) = std::env::var("PACELINE_KEY_PASS") {
        return Ok(p);
    }
    let mut s = String::new();
    let hidden = paceline::util::HiddenInput::start()?;
    eprint!("{ask}: ");
    let n = std::io::stdin().read_line(&mut s).map_err(|e| e.to_string())?;
    drop(hidden);
    eprintln!();
    if n == 0 {
        return Err("no passphrase typed".into());
    }
    Ok(s.trim_end_matches(['\r', '\n']).to_string())
}

fn open_key(keyfile: &str) -> Result<[u8; 32], String> {
    let k = std::fs::read_to_string(keyfile).map_err(|e| e.to_string())?;
    updater::open_key(&k, &passphrase("passphrase (not shown)")?)
}

/// A new key's passphrase: typed twice, asked again until both are the same and long enough.
fn new_passphrase() -> Result<String, String> {
    let given = std::env::var("PACELINE_KEY_PASS").is_ok();
    loop {
        let p = passphrase("new passphrase, 12 characters or more (not shown)")?;
        if p.len() < 12 {
            if given {
                return Err("passphrase must be at least 12 characters".into());
            }
            eprintln!("too short: 12 characters or more");
        } else if given || passphrase("the same passphrase again")? == p {
            return Ok(p);
        } else {
            eprintln!("the two are not the same: type it again");
        }
    }
}

fn keygen(out: &str) -> Result<(), String> {
    use std::io::Write;
    let refuse = || format!("{out} exists; refusing to overwrite a key");
    if Path::new(out).exists() {
        return Err(refuse());
    }
    let seed: [u8; 32] = paceline::util::random_bytes();
    let text = updater::seal_key(&seed, &new_passphrase()?);
    // create_new: a file made while the passphrase was typed is not overwritten either
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(out).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { refuse() } else { e.to_string() })?;
    f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| e.to_string())?;
    println!("public key (put in config update.public_key): {}", paceline::pack::public_key_hex(&seed));
    Ok(())
}

fn sign_release(a: &[String]) -> Result<(), String> {
    let (keyfile, version, channel, base, out) = (&a[0], &a[1], &a[2], a[3].trim_end_matches('/'), PathBuf::from(&a[4]));
    Version::parse(version)?;
    let mut files = Vec::new();
    for exe in &a[5..] {
        let b = std::fs::read(exe).map_err(|e| format!("{exe}: {e}"))?;
        let name = Path::new(exe).file_name().unwrap().to_string_lossy().to_string();
        files.push(FileEntry { url: format!("{base}/{name}"), name, sha256: sha256_hex(&b) });
    }
    let mut m = Manifest { format: updater::MANIFEST_FORMAT.into(), version: version.clone(), channel: channel.clone(), files, sig: String::new() };
    let seed = open_key(keyfile)?;
    updater::sign_manifest(&mut m, &seed);
    updater::verify_manifest(&m, &paceline::pack::public_key_hex(&seed))?;
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    std::fs::write(out.join("release.json"), serde_json::to_string_pretty(&m).unwrap()).map_err(|e| e.to_string())?;
    println!("wrote {}", out.join("release.json").display());
    Ok(())
}

fn sign_file(keyfile: &str, file: &str) -> Result<(), String> {
    let b = std::fs::read(file).map_err(|e| e.to_string())?;
    let seed = open_key(keyfile)?;
    std::fs::write(format!("{file}.sig"), paceline::pack::sign_bytes(&b, &seed)).map_err(|e| e.to_string())?;
    println!("wrote {file}.sig");
    Ok(())
}

fn aggregate(stats: &str, seq: &str, out: &str) -> Result<(), String> {
    let t = paceline::util::read_lines(std::path::Path::new(stats)).map_err(|e| e.to_string())?;
    let recs: Vec<paceline::pack::StatsRecord> = t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let (priors, rejected) = paceline::pack::aggregate(&recs);
    for r in &rejected {
        println!("rejected: {r}");
    }
    let p = paceline::pack::Pack { format: paceline::pack::PACK_FORMAT.into(), seq: seq.parse().map_err(|_| "seq must be a number")?, created: paceline::util::day_string(paceline::util::now_secs()), priors };
    std::fs::write(out, serde_json::to_string_pretty(&p).unwrap()).map_err(|e| e.to_string())?;
    println!("{} priors written to {out}; review the diff, then sign-file it", p.priors.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_note_is_free_text() {
        let of = |w: &[&str]| w.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let a = of(&["edit", "a.exe", "--priority", "none", "--note", "--cores"]);
        assert_eq!(note_of(&a), (&a[..4], Some("--cores")));
        assert_eq!(note_of(&a[..4]), (&a[..4], None));
    }
}
