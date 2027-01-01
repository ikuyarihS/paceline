//! `PacelineApp.exe --render <dir> [--fixture <status.json>]`: the window's pages drawn to PNG files, no window made. A
//! `status-orbit` draws the Overview's orbit in all its states at 100, 125 and 150 %. A
//! fixture is a saved /api/status reply; next to it lie the other saved replies (bus.json, rules.json, games.json,
//! memory.json, procs.json, choke.json, update\*.json, data\). `--fixture live` reads the running Paceline. No fixture: the
//! not-running view. With PACELINE_RENDER_TEXT=1 every text's box goes to <png>.txt, CUT when it does not fit.
use super::data::{self, RANGES};
use super::history::Store;
use super::pages::{around, plugins, rules};
use super::procs::Usage;
use super::*;
use crate::updates::Info;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const NARROW: f32 = 420.0;
/// The page's width in the smallest window: less the frame and the scroll bar.
const SMALLEST: f32 = MIN_W - 34.0;

struct Set {
    out: PathBuf,
    stem: String,
    reply: Option<Value>,
    dir: PathBuf,
    bus: Option<Value>,
    rules: Option<Value>,
    games: Option<Value>,
    memory: Option<Value>,
    procs: Usage,
    import: Option<Value>,
    n: usize,
    bad: usize,
    store: Store,
}
fn read(p: &Path) -> Option<Value> {
    serde_json::from_str(paceline::util::strip_bom(&std::fs::read_to_string(p).ok()?)).ok()
}

/// What a picture shows besides the data.
type Tweak<'t> = &'t dyn Fn(&mut App);
/// The Overview is the orbit; its other pictures are what a tile opens, by the first words of their name: a check
/// (probes/*.ps1) finds what it reads under the name it had when all of it was one page.
fn sheet_of(name: &str) -> Option<usize> {
    let own = [("overview-explorer", around::EXPLORER), ("choke-", around::FULL), ("overview-sheet-full", around::FULL), ("overview-parts", around::PARTS), ("overview-off", around::PARTS), ("overview-rules-empty", around::PARTS), ("overview-attention", around::NEEDS), ("overview-needs", around::NEEDS), ("overview-jobs", around::JOBS), ("overview-no-jobs", around::JOBS), ("overview-sheet-memory", around::MEMORY), ("overview-changed", around::CHANGED)];
    if matches!(name, "overview" | "overview-switched") || name.starts_with("orbit") {
        return None;
    }
    Some(own.iter().find(|x| name.starts_with(x.0)).map_or(around::LOAD, |x| x.1))
}
struct Shot<'t> {
    name: &'t str,
    page: usize,
    dark: bool,
    w: f32,
    dpi: f32,
    range: usize,
    off: bool,
    tweak: Option<Tweak<'t>>,
}
impl Set {
    fn app(&mut self, s: &Shot) -> App {
        let mut a = App::new(true, s.dark, s.w);
        a.page = s.page;
        a.l.range = s.range;
        a.d.dir = self.dir.clone();
        (a.d.tried, a.d.on, a.d.boot) = (true, !s.off, Some(true));
        let now = self.reply.as_ref().and_then(|r| r["status"]["ts"].as_f64());
        a.d.now = now;
        (a.d.bus, a.d.rules, a.d.games, a.d.memory) = (self.bus.clone(), self.rules.clone(), self.games.clone(), self.memory.clone());
        a.l.import = self.import.clone().map(Ok);
        if let Some(r) = self.reply.clone().filter(|_| !s.off) {
            (a.d.reply, a.d.up, a.d.ever) = (r, true, true);
        }
        if let Some(t) = now {
            a.d.ov = Arc::new(self.store.overview(&self.dir, t));
            a.d.load = Arc::new(data::load(&mut self.store, &self.dir, s.range, t, &a.d.reply));
            a.d.procs = Arc::new(self.procs.clone());
            a.d.hour = Arc::new(self.store.range(&self.dir, t - 3600.0, t, 20, &a.d.reply["status"]["steps"]));
            (a.d.day, a.d.full) = (self.store.hours(&self.dir, t), self.store.episodes(&self.dir, t));
        }
        a.l.sheet = if s.page == OVERVIEW { sheet_of(s.name) } else { None };
        a.d.disk = self.reply.as_ref().and_then(|r| r["disk"].as_f64());
        a
    }
    fn shot(&mut self, s: Shot) {
        // (only some of them, for who looks at one thing: PACELINE_RENDER_ONLY is how their name begins)
        if std::env::var("PACELINE_RENDER_ONLY").is_ok_and(|o| !o.split(',').any(|o| s.name.starts_with(o))) {
            return;
        }
        let mut a = self.app(&s);
        if let Some(t) = s.tweak {
            t(&mut a);
        }
        let png = self.out.join(format!("{}-{}-{}-{:.0}{}.png", self.stem, s.name, if s.dark { "dark" } else { "light" }, s.w, if s.dpi > 130.0 { "@150" } else if s.dpi > 96.0 { "@125" } else { "" }));
        match picture(&mut a, s.dpi, &png.to_string_lossy()) {
            Ok(()) => self.n += 1,
            Err(e) => {
                eprintln!("error: {}: {e}", png.display());
                self.bad += 1;
            }
        }
    }
    /// Light and dark, wide and narrow.
    fn four(&mut self, name: &str, page: usize, tweak: Tweak) {
        for dark in [false, true] {
            for w in [WIN_W, NARROW] {
                self.shot(Shot { name, page, dark, w, dpi: 96.0, range: 1, off: false, tweak: Some(tweak) });
            }
        }
    }
}

pub fn all(out: &Path, fixture: Option<&str>) -> i32 {
    let live = fixture == Some("live");
    let file = fixture.filter(|_| !live).map(PathBuf::from);
    let reply = if live { crate::engine::status().ok() } else { file.as_ref().and_then(|f| read(f)) };
    if fixture.is_some() && reply.is_none() {
        eprintln!("error: no status to draw from {}", fixture.unwrap_or(""));
        return 1;
    }
    if let Err(e) = std::fs::create_dir_all(out) {
        eprintln!("error: {}: {e}", out.display());
        return 1;
    }
    let fdir = file.as_ref().and_then(|f| f.parent()).map(|p| p.to_path_buf()).unwrap_or_default();
    let near = |n: &str| file.as_ref().and_then(|_| read(&fdir.join(n)));
    let stem = file.as_ref().and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or(if live { "live" } else { "offline" }.into());
    let mut s = Set {
        out: out.to_path_buf(),
        reply,
        dir: if live { data::data_dir() } else { fdir.join("data") },
        bus: if live { paceline::bus::read(crate::base::bus_port()).ok() } else { near("bus.json") },
        rules: if live { crate::rules::json_of(&["rules", "--json"]) } else { near("rules.json") },
        games: if live { crate::rules::json_of(&["games", "--json"]) } else { near("games.json") },
        memory: if live { crate::base::json(&data::data_dir().join("memory.json")) } else { near("memory.json") },
        procs: if live { super::procs::Sampler::default().look_for(Duration::from_secs(2)) } else { near("procs.json").map(|v| Usage::from_json(&v)).unwrap_or_default() },
        import: near("import-preview.json"),
        stem: stem.clone(),
        n: 0,
        bad: 0,
        store: Store::default(),
    };
    let titles: Vec<String> = PAGES.iter().map(|p| p.to_lowercase().replace(' ', "-")).collect();
    let plain = |name, page, dark, w, dpi| Shot { name, page, dark, w, dpi, range: 1, off: false, tweak: None };
    // every page of the main fixture; the Overview of every other one
    let pages = if s.reply.is_some() && (stem == "status" || live) { PAGES.len() } else { 1 };
    for (p, name) in titles.iter().enumerate().take(pages) {
        for dark in [false, true] {
            for (w, dpi) in [(WIN_W, 96.0), (NARROW, 96.0), (WIN_W, 144.0)] {
                s.shot(plain(name, p, dark, w, dpi));
            }
        }
    }
    if s.reply.is_some() && !matches!(stem.as_str(), "status-acted" | "status-orbit") {
        for name in ["overview-load", "overview-sheet-memory", "overview-sheet-full", "overview-jobs", "overview-changed", "overview-needs", "overview-parts", "overview-explorer"] {
            for (dark, w) in [(true, WIN_W), (false, WIN_W), (true, NARROW), (false, NARROW)] {
                s.shot(plain(name, OVERVIEW, dark, w, 96.0));
            }
        }
    }
    if s.reply.is_none() || live {
        println!("rendered {} views into {}", s.n, out.display());
        return (s.bad > 0) as i32;
    }
    match stem.as_str() {
        "status-jobs" => {
            // something is paused: the smallest window too, and the Details page (its Right now card)
            s.shot(plain("overview", OVERVIEW, false, SMALLEST, 96.0));
            for w in [WIN_W, SMALLEST] {
                s.shot(plain("details", DETAILS, false, w, 96.0));
            }
        }
        "status-care" => care_states(&mut s),
        "status-ram-close" => {
            // CPU and RAM a few points apart at the end: the end labels must not touch
            for dark in [false, true] {
                for w in [WIN_W, NARROW] {
                    s.shot(Shot { range: 0, ..plain("overview-live6m", OVERVIEW, dark, w, 96.0) });
                }
            }
            for w in [640.0, 700.0, 760.0, 820.0, 860.0, 900.0, 940.0] {
                s.shot(plain("widths", OVERVIEW, false, w, 96.0));
            }
            if let Some(m) = s.memory.clone() {
                memory_states(&mut s, m);
            }
        }
        "status-day" => {
            for dark in [false, true] {
                for w in [WIN_W, NARROW] {
                    s.shot(Shot { off: true, ..plain("overview-off", OVERVIEW, dark, w, 96.0) });
                    for (r, n) in [(0, "overview-live6m"), (2, "overview-24h"), (3, "overview-7d")] {
                        s.shot(Shot { range: r, ..plain(n, OVERVIEW, dark, w, 96.0) });
                    }
                }
            }
            choke_states(&mut s, near("choke.json"), read(&fdir.join("ram-close").join("memory.json")));
            old_labels(&mut s);
            for only in [false, true] {
                let node = move |a: &mut App| {
                    a.l.open.insert("proc:node.exe".into());
                    a.l.changes_only = only;
                };
                s.four(if only { "overview-cpu-node-changes" } else { "overview-cpu-node" }, OVERVIEW, &node);
            }
        }
        "status" => main_states(&mut s, &fdir),
        "status-acted" => acted_states(&mut s),
        "status-orbit" => orbit_states(&mut s),
        _ => {}
    }
    println!("rendered {} views into {}", s.n, out.display());
    (s.bad > 0) as i32
}

/// The orbit in each of its states (ui/fixtures/orbit): the saved reply is a calm PC, the others are laid over it.
fn orbit_states(s: &mut Set) {
    let own = |k: &'static str| move |a: &mut App| {
        let o = a.d.reply["states"][k].clone();
        a.d.disk = o["disk"].as_f64();
        o["status"].as_object().into_iter().flatten().for_each(|(k, v)| a.d.reply["status"][k] = v.clone());
        if o["procs"].is_object() {
            a.d.procs = Arc::new(Usage::from_json(&o["procs"]));
        }
        if let Some(l) = o["open"].as_array() {
            let mut ov = (*a.d.ov).clone();
            ov.open = l.iter().map(super::history::open_row).collect();
            a.d.ov = Arc::new(ov);
        }
    };
    let (full, helped, many, bare) = (own("full"), own("helped"), own("many"), own("bare"));
    let states: Vec<(&str, Box<dyn Fn(&mut App)>)> = vec![
        ("orbit-calm", Box::new(|_| {})),
        ("orbit-busy", Box::new(|a| {
            a.d.reply["status"]["cpu_total"] = 82.4.into();
            a.d.reply["status"]["ram"]["pct"] = 88.into();
        })),
        ("orbit-full", Box::new(full)),
        ("orbit-helped", Box::new(helped)),
        ("orbit-many", Box::new(many)),
        ("orbit-no-answer-time", Box::new(bare)),
        ("orbit-off", Box::new(|a| {
            (a.d.on, a.d.up, a.d.reply) = (false, false, Value::Null);
            a.d.procs = Default::default();
        })),
        ("orbit-not-running", Box::new(|a| {
            (a.d.up, a.d.reply) = (false, Value::Null);
            a.d.procs = Default::default();
        })),
        ("orbit-off-pressed", Box::new(|a| {
            (a.d.on, a.d.up, a.d.reply) = (false, false, Value::Null);
            a.l.sel = "python.exe".into();
        })),
        ("orbit-pressed", Box::new(|a| (a.l.sel, a.l.lit) = ("python.exe".into(), Some((0..16).map(|i| i >= 12).collect())))),
        ("orbit-pressed-spared", Box::new(|a| (a.l.sel, a.l.lit) = ("msmpeng.exe".into(), Some(vec![true; 16])))),
        ("orbit-pulled", Box::new(|a| pull(a, "python.exe", orbit::SLOWED))),
        ("orbit-pulled-spared", Box::new(|a| pull(a, "msmpeng.exe", orbit::SLOWED))),
        ("orbit-after-pull", Box::new(|a| {
            a.paceline = |_| crate::rules::Reply { ok: true, ..Default::default() };
            rules::move_to(a, "python.exe", orbit::SLOWED);
        })),
        ("orbit-ring-fullest", Box::new(|a| a.l.ring = ring::Ring::Fullest)),
        ("orbit-ring-fullest-full", Box::new(|a| {
            own("full")(a);
            a.l.ring = ring::Ring::Fullest;
        })),
        ("orbit-ring-actions", Box::new(done)),
        ("orbit-ring-actions-none", Box::new(|a| a.l.ring = ring::Ring::Actions)),
        ("orbit-ring-action-pressed", Box::new(|a| {
            done(a);
            a.build();
            a.press("orb-act:1");
        })),
        ("orbit-ring-nothing", Box::new(|a| a.l.ring = ring::Ring::Nothing)),
        ("orbit-programs-0", Box::new(|a| crowd(a, 129, 0))),
        ("orbit-programs-14", Box::new(|a| crowd(a, 129, 14))),
        ("orbit-programs-60", Box::new(|a| crowd(a, 129, 60))),
        ("orbit-programs-all", Box::new(|a| crowd(a, 129, 129))),
        ("orbit-programs-400", Box::new(|a| crowd(a, 400, 30))),
        ("orbit-programs-3", Box::new(|a| crowd(a, 3, 1))),
        ("orbit-programs-pointed", Box::new(|a| {
            crowd(a, 129, 14);
            a.build();
            let k = a.blocks.borrow().beside(false, None, 1);
            a.l.block = k;
        })),
        ("orbit-programs-keyboard", Box::new(|a| {
            crowd(a, 129, 14);
            a.look("", "tile-3");
        })),
        ("orbit-keyboard", Box::new(|a| a.look("tile-0", "orb-python.exe"))),
    ];
    for (n, t) in &states {
        for (dark, w, dpi) in [(true, WIN_W, 96.0), (true, WIN_W, 120.0), (true, WIN_W, 144.0), (true, NARROW, 96.0), (true, SMALLEST, 96.0), (true, 720.0, 96.0), (true, 900.0, 96.0), (true, 1400.0, 96.0), (false, WIN_W, 96.0), (false, NARROW, 96.0)] {
            let main = matches!(*n, "orbit-calm" | "orbit-busy" | "orbit-full" | "orbit-helped" | "orbit-off" | "orbit-not-running");
            // (the tile "Programs" at its narrowest and at every scale too)
            let main = main || *n == "orbit-programs-14" || *n == "orbit-programs-400" || n.starts_with("orbit-ring-");
            if main || w == WIN_W && dpi == 96.0 && dark || w == NARROW && dark {
                s.shot(Shot { name: n, page: OVERVIEW, dark, w, dpi, range: 1, off: false, tweak: Some(t.as_ref()) });
            }
        }
    }
    looks(s);
    long_names(s);
    // the two waters while the PC is calm, busy, full and while a game runs
    for k in ["calm", "busy", "full", "helped"] {
        for tile in [choice::Tile::Quiet, choice::Tile::Floor] {
            for (w, h) in [(977.0, 764.0), (368.0, 692.0)] {
                for (dark, dpi) in [(true, 96.0), (false, 96.0), (true, 144.0)] {
                    let t = move |a: &mut App| {
                        own(k)(a);
                        (a.l.tile, a.view_h) = (tile, h);
                    };
                    s.shot(Shot { name: &format!("orbit-water-{k}-{}", if tile == choice::Tile::Floor { "floor" } else { "quiet" }), page: OVERVIEW, dark, w, dpi, range: 1, off: false, tweak: Some(&t) });
                }
            }
        }
    }
    let rooms = |a: &mut App| own("helped")(a);
    for (n, t) in [("details-rooms", None), ("details-rooms-helped", Some(&rooms as Tweak))] {
        for (dark, w, dpi) in [(true, WIN_W, 96.0), (true, WIN_W, 144.0), (true, NARROW, 96.0), (false, WIN_W, 96.0)] {
            s.shot(Shot { name: n, page: DETAILS, dark, w, dpi, range: 1, off: false, tweak: t });
        }
    }
}
/// The windows a layout is drawn in: the width and the height of the page.
pub const WINDOWS: [(f32, f32); 5] = [(368.0, 692.0), (NARROW, 760.0), (977.0, 764.0), (1384.0, 861.0), (1904.0, 1041.0)];
/// Every layout with every look of the programs, in all five states, in the usual windows.
fn looks(s: &mut Set) {
    for (page, pk, ..) in choice::Page::ALL {
        for (tile, tk, ..) in choice::Tile::ALL {
            for (w, h) in WINDOWS {
                for (dark, later) in [(true, 0.0), (true, 1.7), (false, 0.0)] {
                    let t = move |a: &mut App| {
                        five(a);
                        (a.l.layout, a.l.tile, a.view_h) = (page, tile, h);
                        if later > 0.0 {
                            a.build();
                            a.scene.borrow_mut().fixed = Some(LATER + later);
                        }
                    };
                    // (the second moment: of the waters, in one window)
                    if later == 0.0 || w == 977.0 && tile != choice::Tile::Blocks {
                        s.shot(Shot { name: &format!("orbit-look-{pk}-{tk}{}", if later > 0.0 { "-later" } else { "" }), page: OVERVIEW, dark, w, dpi: 96.0, range: 1, off: false, tweak: Some(&t) });
                    }
                }
            }
        }
    }
}
/// A long name among the slowed programs.
fn long_names(s: &mut Set) {
    for (tile, tk, ..) in choice::Tile::ALL {
        for (w, h) in WINDOWS.into_iter().filter(|x| x.0 == 368.0 || x.0 == 977.0) {
            for dark in [true, false] {
                let t = move |a: &mut App| {
                    long(a, LONG[0]);
                    (a.l.tile, a.view_h) = (tile, h);
                };
                s.shot(Shot { name: &format!("orbit-long-{tk}"), page: OVERVIEW, dark, w, dpi: 96.0, range: 1, off: false, tweak: Some(&t) });
                // (the biggest of every state beside a stone with a long name)
                let t = move |a: &mut App| {
                    crowded(a);
                    (a.l.tile, a.view_h) = (tile, h);
                };
                s.shot(Shot { name: &format!("orbit-crowded-{tk}"), page: OVERVIEW, dark, w, dpi: 96.0, range: 1, off: false, tweak: Some(&t) });
            }
        }
    }
}
const LATER: f64 = 5.0;
/// Programs in all five states: some go first and some are lowered by themselves, Paceline slows one and pauses one.
pub fn five(a: &mut App) {
    let row = |exe: &str, n: usize, f: &str, action: Value| super::history::open_row(&json!({"ts": a.time() - 100.0, "exe": exe, "pid": 77, "n": n, "feature": f, "reason": "game.exe runs and goes first", "action": action}));
    let l = vec![row("python.exe", 3, "calm", json!({"restrain": "calm"})), row("helper2.exe", 1, "calm", json!({"restrain": "calm"})), row("chat.exe", 6, "hold", json!("suspend"))];
    let mut ov = (*a.d.ov).clone();
    ov.open = l;
    a.d.ov = Arc::new(ov);
}
/// Long names of programs that do not exist.
pub const LONG: [&str; 4] = ["LanternMenuExperienceHost.exe", "Harbor Desktop Service.exe", "HarborSecurityConsole.exe", "LanternBridgeService.exe"];
/// A program of the list has another name. All else about it stays, its base priorities too.
fn rename(a: &mut App, from: &str, to: &str) {
    let mut p = (*a.d.procs).clone();
    p.groups.iter_mut().filter(|g| g.name.eq_ignore_ascii_case(from)).for_each(|g| g.name = to.into());
    a.d.procs = Arc::new(p);
}
/// These programs are slowed or paused, and nothing else is.
fn held(a: &mut App, l: &[(&str, usize, bool)]) {
    let mut ov = (*a.d.ov).clone();
    ov.open = l.iter().map(|(exe, n, paused)| super::history::open_row(&json!({"ts": a.time() - 100.0, "exe": exe, "pid": 77, "n": n, "feature": if *paused { "hold" } else { "calm" }, "reason": "game.exe runs and goes first", "action": if *paused { json!("suspend") } else { json!({"restrain": "calm"}) }}))).collect();
    a.d.ov = Arc::new(ov);
}
/// The same with this name for the biggest slowed program.
pub fn long(a: &mut App, name: &str) {
    rename(a, "python.exe", name);
    held(a, &[(name, 3, false), ("helper2.exe", 1, false), ("chat.exe", 6, true)]);
}
/// All five states, and the slowed one and the paused one have long names.
pub fn crowded(a: &mut App) {
    rename(a, "helper0.exe", LONG[3]);
    rename(a, "python.exe", LONG[2]);
    held(a, &[(LONG[3], 1, false), (LONG[2], 3, true)]);
}
/// The last things Paceline did, around the orbit.
fn done(a: &mut App) {
    a.l.ring = ring::Ring::Actions;
    let now = a.time();
    let l = [("Browser.exe", "undo", 20.0), ("Python.exe", "live", 100.0), ("Antimalware service.exe", "live", 400.0), ("Music.exe", "undo", 900.0), ("Node.exe", "live", 1500.0), ("Chat.exe", "undo", 2100.0), ("Editor.exe", "live", 3500.0), ("Sync.exe", "live", 9000.0), ("Mail.exe", "live", 20_000.0)];
    let mut ov = (*a.d.ov).clone();
    ov.rows = l.iter().enumerate().map(|(i, (e, k, ago))| Arc::new(super::history::JRow { id: 100 - i as i64, ts: now - ago, pid: 9, n: 1, what: Arc::new(super::history::What { kind: (*k).into(), feature: "calm".into(), exe: (*e).into(), reason: "game.exe runs and goes first".into(), action: Arc::new(if i % 4 == 2 { json!("suspend") } else if i == 6 { json!({"cpu_sets": [256, 257]}) } else { json!({"restrain": "calm"}) }), by_handle: false, who: e.to_lowercase().into() }) })).collect();
    ov.open = vec![super::history::open_row(&json!({"ts": now - 100.0, "exe": "python.exe", "pid": 9, "feature": "calm", "reason": "game.exe runs and goes first", "action": {"restrain": "calm"}}))];
    a.d.ov = Arc::new(ov);
}
/// So many programs at once, some of them with many processes, and so many of them changed.
fn crowd(a: &mut App, n: usize, changed: usize) {
    let names = ["browser.exe", "node.exe", "editor.exe", "cargo.exe", "chat.exe", "python.exe", "music.exe", "msmpeng.exe", "mail.exe", "sync.exe"];
    let groups: Vec<Value> = (0..n).map(|i| json!({"name": if i < 10 { names[i].to_string() } else { format!("app{i}.exe") }, "path": null, "path_why": "", "priority": "Normal", "cat": "apps", "count": match i { 0 => 14, 1 => 31, 5 => 7, i if i % 9 == 8 => 3, _ => 1 }, "locked": 0, "cores": 2.4 / (1.0 + i as f64).powf(1.2), "ram_mb": 200})).collect();
    let mut p = a.d.procs.to_json();
    p["groups"] = groups.into();
    a.d.procs = Arc::new(Usage::from_json(&p));
    let kinds = [json!({"restrain": "calm"}), json!({"restrain": "calm"}), json!({"cpu_sets": [256, 257, 258]}), json!("suspend")];
    let mut ov = (*a.d.ov).clone();
    ov.open = (0..changed).map(|k| super::history::open_row(&json!({"ts": 1, "exe": a.d.procs.groups[(k * 7 + 2) % n].name, "pid": 9, "n": 1 + k % 5, "feature": if k % 4 == 3 { "hold" } else { "calm" }, "reason": "a game runs and goes first", "action": kinds[k % 4]}))).collect();
    a.d.ov = Arc::new(ov);
    a.d.reply["status"]["hold_state"]["low_priority"] = 53.into();
}
/// A program held over a ring, as with the mouse.
fn pull(a: &mut App, key: &str, ring: usize) {
    a.build();
    let r = a.scene.borrow().r;
    let u = (r.w.min(r.h) / 2.0 - 4.0) / 3.42 * orbit::RINGS[ring].0;
    a.hold(key, (r.x + r.w / 2.0, r.y + r.h / 2.0));
    around::drag_to(a, r.x + r.w / 2.0 - u * 0.8, r.y + r.h / 2.0 + u * 0.6);
}

/// The time of ui/fixtures/acted.
#[cfg(test)]
pub const ACTED_NOW: f64 = 1_798_275_600.0;
/// Everything Paceline did (the Decisions log): at every width, grouped, as plain data, pointed at, narrowed to a moment,
/// empty, still reading; and the marks of the two charts that lead there.
fn acted_states(s: &mut Set) {
    let hour = |a: &mut App| a.l.range = 1;
    let states: Vec<(&str, usize, Box<dyn Fn(&mut App)>)> = vec![
        ("log", LOG, Box::new(|_| {})),
        ("log-by-program", LOG, Box::new(|a| (a.l.acted.group, a.l.acted.pick_cols) = (1, true))),
        ("log-by-why-scrolled", LOG, Box::new(|a| {
            a.l.acted.group = 3;
            a.build();
            acted::scroll(a, 30);
        })),
        ("log-all-columns", LOG, Box::new(|a| (a.l.acted.cols, a.l.acted.sort, a.l.acted.range) = (0x1ff, 5, 4))),
        ("log-data", LOG, Box::new(|a| a.l.acted.data = true)),
        ("log-data-chokes", LOG, Box::new(|a| (a.l.acted.data, a.l.acted.log) = (true, 2))),
        ("log-column-pointed", LOG, Box::new(|a| a.point("acted-pic", 0.75, 0.25))),
        ("log-line-pointed", LOG, Box::new(|a| a.point("acted-pic", 0.97, 0.45))),
        ("log-no-picture", LOG, Box::new(|a| (a.l.acted.hide_pic, a.l.acted.group) = (true, 5))),
        ("log-nothing", LOG, Box::new(|a| {
            a.l.text.insert(acted::FIND.into(), "no such program".into());
        })),
        ("log-reading", LOG, Box::new(|a| {
            a.build();
            (a.l.acted.view, a.l.acted.progress) = (None, 0.42);
        })),
        ("log-moment", LOG, Box::new(|a| {
            let t = a.time() - 1330.0;
            acted::open(a, 0, Some((t, t)), None, None);
        })),
        ("log-moment-column", LOG, Box::new(|a| {
            let t = a.time() - 1330.0;
            acted::open(a, 0, Some((t, t)), None, None);
            let m = (t / 60.0) as u32 * 60;
            a.l.acted.pick((m, m + 59), t - 3600.0);
        })),
        ("overview-mark", OVERVIEW, Box::new(move |a| {
            hour(a);
            a.build();
            // on the mark of the last choke
            let r = a.rect(charts::LOAD_ID).unwrap_or_default();
            a.point(charts::LOAD_ID, (34.0 + (r.w - 150.0) * (3600.0 - 1330.0) / 3600.0) / r.w.max(1.0), 0.87);
        })),
        ("details-column", DETAILS, Box::new(|a| a.point("decisions-time", 0.12, 0.5))),
    ];
    for (n, page, t) in &states {
        for w in [340.0, NARROW, 720.0, 1000.0, 1400.0] {
            for dark in [true, false] {
                if dark || matches!(*n, "log" | "log-by-program" | "log-moment" | "overview-mark") {
                    s.shot(Shot { name: n, page: *page, dark, w, dpi: 96.0, range: 1, off: false, tweak: Some(t.as_ref()) });
                }
            }
        }
    }
    s.shot(Shot { name: "log", page: LOG, dark: true, w: WIN_W, dpi: 144.0, range: 1, off: false, tweak: None });
}

/// Your jobs with their servers, the limit on heavy starts, what holds the memory and what leaks: at every width, and the
/// cleaner as a new install has it, an update that waits for paused jobs, the switch off and in a test.
fn care_states(s: &mut Set) {
    let full = s.reply.clone();
    for w in [340.0, NARROW, 720.0, 1000.0, 1400.0] {
        for dark in [true, false] {
            s.shot(Shot { name: "overview", page: OVERVIEW, dark, w, dpi: 96.0, range: 1, off: false, tweak: None });
            s.shot(Shot { name: "rules", page: RULES, dark, w, dpi: 96.0, range: 1, off: false, tweak: None });
            s.shot(Shot { name: "plugins-new-install", page: PLUGINS, dark, w, dpi: 96.0, range: 1, off: false, tweak: Some(&|a| {
                a.d.memory = Some(json!({"ts": a.time(), "enabled_off": true, "threshold_mb": 2023, "standby_min_mb": 1024, "poll_secs": 5}));
            }) });
            s.shot(Shot { name: "settings-waiting-jobs", page: SETTINGS, dark, w, dpi: 96.0, range: 1, off: false, tweak: Some(&|a| {
                a.d.upd = Info::from(&json!({"state": "waiting_jobs", "version": "0.4.12", "progress": 100}), &json!({"current": "0.4.11", "previous": "0.4.10", "ready": "0.4.12"}), "stable", a.time());
            }) });
        }
    }
    let states: Vec<(&str, Box<dyn Fn(&mut Value, &mut Value)>)> = vec![
        ("off", Box::new(|_, r| r["choices"]["start_limit"] = false.into())),
        ("no-jobs", Box::new(|st, _| {
            st["start_limit"]["on"] = false.into();
            st["job_list"] = json!({"servers": [], "jobs": [], "marks": [], "more": 0});
            st["leaks"]["list"] = json!([]);
            st["leaks"]["ignored"] = json!([]);
        })),
        ("test", Box::new(|st, _| st["start_limit"]["test"] = json!({"on": false, "minutes": 30, "since": 0}))),
        ("bad-file", Box::new(|_, r| r["choices"]["warning"] = "choices.json is not valid: expected value at line 1 column 1; while Paceline runs it keeps the choices from before, but after a start no job waits and no \"never pause\" mark is known until the file is right".into())),
    ];
    let rules = s.rules.clone();
    for (n, f) in &states {
        let (mut st, mut r) = (full.clone().unwrap_or_default(), rules.clone().unwrap_or_default());
        f(&mut st["status"], &mut r);
        (s.reply, s.rules) = (Some(st), Some(r));
        for w in [340.0, 1000.0] {
            s.shot(Shot { name: &format!("rules-{n}"), page: RULES, dark: false, w, dpi: 96.0, range: 1, off: false, tweak: None });
            if *n == "no-jobs" {
                s.shot(Shot { name: "overview-no-jobs", page: OVERVIEW, dark: false, w, dpi: 96.0, range: 1, off: false, tweak: None });
            }
        }
    }
    (s.reply, s.rules) = (full, rules);
}

/// The Memory plugin: measuring, an older helper, not set up, off, not heard from, its count lost, its last try failed.
fn memory_states(s: &mut Set, full: Value) {
    let ts = full["ts"].as_f64().unwrap_or(0.0);
    let with = |f: &dyn Fn(&mut Value)| {
        let mut m = full.clone();
        f(&mut m);
        m
    };
    let drop = |m: &mut Value, keys: &[&str]| {
        if let Some(h) = m["helper_status"].as_object_mut() {
            keys.iter().for_each(|k| {
                h.remove(*k);
            });
        }
    };
    let old = |m: &mut Value| drop(m, &["measures", "released_mb", "released_days", "released_since", "measured_purges", "last_released_mb"]);
    let states: Vec<(&str, Value)> = vec![
        ("measuring", full.clone()),
        ("older-helper", with(&|m| old(m))),
        ("setup", with(&|m| {
            m["helper"] = false.into();
            m["helper_status"] = Value::Null;
        })),
        ("off", json!({"ts": ts, "enabled_off": true})),
        ("stale", with(&|m| m["ts"] = (ts - 900.0).into())),
        ("lost", with(&|m| ["purges", "auto", "manual", "last_ts"].iter().for_each(|k| m["helper_status"][*k] = 0.into()))),
        ("failed", with(&|m| {
            old(m);
            let h = &mut m["helper_status"];
            (h["last_ok"], h["last_error"], h["last_ts"]) = (false.into(), "refused".into(), (ts - 120.0).into());
        })),
    ];
    for (n, m) in states {
        s.memory = Some(m);
        for w in [WIN_W, NARROW] {
            for (p, pn) in [(OVERVIEW, "overview"), (PLUGINS, "plugins")] {
                s.shot(Shot { name: &format!("memory-{n}-{pn}"), page: p, dark: false, w, dpi: 96.0, range: 1, off: false, tweak: None });
            }
        }
        // "Set up." just said: gone once the helper answers, still there while it does not
        if n == "measuring" || n == "setup" {
            s.shot(Shot { name: &format!("memory-{n}-after-setup-plugins"), page: PLUGINS, dark: false, w: WIN_W, dpi: 96.0, range: 1, off: false, tweak: Some(&|a| a.l.mem_say = plugins::SETUP_DONE.into()) });
        }
    }
    s.memory = Some(full);
}

/// "Did your PC choke today?" in each of its states (choke.json, laid over the day's status).
fn choke_states(s: &mut Set, states: Option<Value>, memory: Option<Value>) {
    let (Some(st), Some(base)) = (states, s.reply.clone()) else { return };
    let t = base["status"]["ts"].as_f64().unwrap_or(0.0);
    // times in that file count back from the status's own
    let shift = |e: &mut Value| ["ts", "end"].iter().for_each(|k| if let Some(v) = e[*k].as_f64() { e[*k] = (t + v).into() });
    for (n, x) in st.as_object().into_iter().flatten() {
        let mut d = base.clone();
        x.as_object().into_iter().flatten().for_each(|(k, v)| d["status"][k] = v.clone());
        if d["status"]["choke"]["now"].is_object() {
            shift(&mut d["status"]["choke"]["now"]);
        }
        d["status"]["choke"]["past"].as_array_mut().into_iter().flatten().for_each(shift);
        if d["status"]["stuck"]["now"].is_object() {
            shift(&mut d["status"]["stuck"]["now"]);
        }
        d["status"]["stuck"]["past"].as_array_mut().into_iter().flatten().for_each(shift);
        s.reply = Some(d);
        for dark in [false, true] {
            for (w, dpi) in [(WIN_W, 96.0), (NARROW, 96.0), (WIN_W, 144.0)] {
                if !dark || n == "now" || n == "long" {
                    s.shot(Shot { name: &format!("choke-{n}"), page: OVERVIEW, dark, w, dpi, range: 1, off: false, tweak: None });
                }
            }
        }
        if let Some(m) = memory.clone().filter(|_| n == "now") {
            s.shot(Shot { name: "choke-cleaner-plugins", page: PLUGINS, dark: false, w: WIN_W, dpi: 96.0, range: 1, off: false, tweak: Some(&move |a| {
                let mut m = m.clone();
                m["ts"] = t.into();
                a.d.memory = Some(m);
            }) });
        }
    }
    s.reply = Some(base);
}
/// The end labels when the newest stored sample is 1, 3 and 10 minutes old, and with no live reading at all.
fn old_labels(s: &mut Set) {
    let Some(base) = s.reply.clone() else { return };
    for age in [60.0, 180.0, 600.0] {
        for live in [true, false] {
            let mut d = base.clone();
            let t = d["status"]["ts"].as_f64().unwrap_or(0.0) + age;
            let st = d["status"].as_object_mut().unwrap();
            st.insert("ts".into(), t.into());
            if live {
                st.insert("gpu".into(), 7.into());
                st.insert("cpu_total".into(), 40.2.into());
                st["ram"]["pct"] = 85.4.into();
                let t0 = (t / 20.0).floor() * 20.0;
                st.insert("steps".into(), (0..45).rev().map(|i| json!([t0 - i as f64 * 20.0, 40 + i % 5, 30, 55, 85, 7, 10, 0])).collect::<Vec<_>>().into());
            } else {
                st.remove("cpu_total");
                st.remove("ram");
            }
            s.reply = Some(d);
            for r in if live { vec![1, 2, 3] } else { vec![1] } {
                s.shot(Shot { name: &format!("labels-{age}s-old-{}-{}", if live { "live" } else { "none" }, RANGES[r].0), page: OVERVIEW, dark: false, w: WIN_W, dpi: 96.0, range: r, off: false, tweak: None });
            }
        }
    }
    s.reply = Some(base);
}

/// A copy of a data folder whose journal has no row of the rules part.
fn without_rules(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let (p, t) = (e.path(), to.join(e.file_name()));
        if p.is_dir() {
            without_rules(&p, &t)?;
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            let keep: String = paceline::util::read_lines(&p)?.lines().filter(|l| serde_json::from_str::<Value>(l).map_or(true, |v| v["feature"] != "rules")).map(|l| format!("{l}\n")).collect();
            std::fs::write(t, keep)?;
        } else {
            std::fs::copy(&p, t)?;
        }
    }
    Ok(())
}
fn main_states(s: &mut Set, fdir: &Path) {
    // a process row opened: its rule actions and what Paceline did to it
    let guarded = s.rules.as_ref().map(|r| fmt::names(&r["protected"])).unwrap_or_default();
    let first = s.procs.groups.iter().find(|g| g.name.contains('.') && !guarded.iter().any(|x| x.eq_ignore_ascii_case(&g.name))).map(|g| g.name.to_lowercase()).unwrap_or_default();
    s.four("overview-row-open", OVERVIEW, &|a| {
        a.l.open.insert(format!("proc:{first}"));
    });
    s.four("overview-cpu-python", OVERVIEW, &|a| {
        a.l.open.insert("proc:python.exe".into());
    });
    s.four("overview-attention-clear", OVERVIEW, &|a| a.l.hide_notes = true);
    s.four("overview-switched", OVERVIEW, &|a| super::pages::say(a, "Paceline is on: it watches your PC and acts again. Data shows here in a few seconds."));
    // the restart of Explorer: asked, asked while a copy runs, running, done, failed
    s.four("overview-explorer-ask", OVERVIEW, &|a| a.l.explorer_ask = true);
    s.four("overview-explorer-ask-copy", OVERVIEW, &|a| (a.l.explorer_ask, a.l.explorer_copy) = (true, true));
    s.four("overview-explorer-runs", OVERVIEW, &|a| a.l.busy.push("explorer".into()));
    s.four("overview-explorer-done", OVERVIEW, &|a| a.l.explorer_say = "Explorer is back after 7 s. Windows had not started it again after 5 s, so Paceline did. Before and now: handles 9120 and 2480, threads 212 and 96, RAM 812 MB and 164 MB.".into());
    s.four("overview-explorer-failed", OVERVIEW, &|a| a.l.explorer_say = "Explorer did not come back. Press Ctrl+Shift+Esc, choose Run new task, type explorer and press Enter.".into());
    // every range pill in each of its looks: chosen, under the pointer, with the keyboard, plain
    for r in 0..4 {
        let looks = move |a: &mut App| a.look(&format!("range-{}", (r + 1) % 4), &format!("range-{}", (r + 2) % 4));
        s.shot(Shot { name: &format!("overview-pills-{r}"), page: OVERVIEW, dark: false, w: WIN_W, dpi: 96.0, range: r, off: false, tweak: Some(&looks) });
    }
    // the keyboard on each kind of control
    for (n, p, id) in [("tab", SETTINGS, "tab-2"), ("switch", SETTINGS, "boot"), ("button", SETTINGS, "check-update"), ("row", OVERVIEW, &*format!("row-proc:{first}"))] {
        for dark in [false, true] {
            s.shot(Shot { name: &format!("focus-{n}"), page: p, dark, w: WIN_W, dpi: 96.0, range: 1, off: false, tweak: Some(&|a| a.look("", id)) });
        }
    }
    let full = (s.rules.clone(), s.import.take(), s.games.clone(), s.memory.clone());
    s.four("your-rules-no-import", RULES, &|_| {});
    s.four("your-rules-edit", RULES, &|a| {
        let r = a.d.rules.as_ref().and_then(|d| fmt::list(&d["rules"]).iter().find(|r| r["kind"] != "never").cloned()).unwrap_or_default();
        a.l.edit = Some(rules::Edit { name: r["name"].as_str().unwrap_or("").into(), priority: "high".into(), cores: true, never_slowed: true, own_cores: String::new() });
    });
    if let Some(no) = read(&fdir.join("rule-refused.json")) {
        s.four("your-rules-refused", RULES, &|a| {
            a.l.text.insert("in-add".into(), no["exe"].as_str().unwrap_or("").into());
            a.l.rule_say = rules::words(no["verb"].as_str().unwrap_or(""), no["exe"].as_str().unwrap_or(""), false, no["message"].as_str().unwrap_or(""));
        });
    }
    s.four("your-rules-import-error", RULES, &|a| a.l.import = Some(Err("No file at C:\\Apps\\none.ini. Choose your rules .ini file.".into())));
    if let Some(e) = read(&fdir.join("rules-empty.json")) {
        s.rules = Some(e);
        s.four("your-rules-empty", RULES, &|_| {});
        // (no rules: no change of theirs in the stored journal either)
        let (dir, bare) = (s.dir.clone(), s.out.join("no-rules"));
        if without_rules(&dir, &bare).is_ok() {
            s.dir = bare.clone();
        }
        s.four("overview-rules-empty", OVERVIEW, &|_| {});
        s.four("overview-changed-rules-empty", OVERVIEW, &|_| {});
        s.dir = dir;
        let _ = std::fs::remove_dir_all(&bare);
    }
    s.rules = None;
    s.four("your-rules-unread", RULES, &|_| {});
    s.rules = full.0;
    if let Some(e) = read(&fdir.join("games-empty.json")) {
        s.games = Some(e);
        s.four("games-empty", GAMES, &|_| {});
    }
    s.games = None;
    s.four("games-unread", GAMES, &|_| {});
    s.games = full.2;
    if let Some(no) = read(&fdir.join("games-refused.json")) {
        s.four("games-refused", GAMES, &|a| a.l.game_say = rules::game_words(false, no["how"].as_str().unwrap_or(""), no["exe"].as_str().unwrap_or(""), no["message"].as_str().unwrap_or("")));
    }
    if let Some(m) = &mut s.memory {
        m["helper"] = false.into();
        m["helper_status"] = Value::Null;
        s.four("plugins-memory-setup", PLUGINS, &|_| {});
    }
    s.memory = full.3;
    s.four("plugins-no-bus", PLUGINS, &|a| a.d.bus = None);
    // Settings > Updates in every state (update\<state>.json: a saved update-status.json and update.json pair)
    let mut up: Vec<PathBuf> = std::fs::read_dir(fdir.join("update")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    up.sort();
    for p in up {
        let (Some(o), name) = (read(&p), p.file_stem().unwrap_or_default().to_string_lossy().into_owned()) else { continue };
        let now = s.reply.as_ref().and_then(|r| r["status"]["ts"].as_f64()).unwrap_or(0.0);
        let u = Info::from(&o["status"], &o["state"], "stable", now);
        let items: HashMap<bool, &str> = HashMap::from([(true, ""), (false, " (disabled)")]);
        let item = u.is_ready().then(|| (u.tray_words().to_string(), u.state == "ready"));
        let tray: Vec<String> = std::iter::once(format!("icon: {}", if u.is_ready() { "with the update dot" } else { "plain" })).chain(crate::hub::menu_items(&item, true, true, true, true).into_iter().map(|(id, t, _, can)| if id == 0 { "----".into() } else { format!("{t}{}", items[&can]) })).collect();
        let _ = std::fs::write(s.out.join(format!("{}-update-{name}-tray.txt", s.stem)), tray.join("\r\n") + "\r\n");
        let (px, w, h) = crate::icon::picture(u.is_ready());
        let _ = std::fs::write(s.out.join(format!("{}-update-{name}-tray.png", s.stem)), super::png_of(&px, w, h));
        let set = |a: &mut App| a.d.upd = u.clone();
        for (dark, w, dpi) in [(false, WIN_W, 96.0), (false, NARROW, 96.0), (true, WIN_W, 96.0), (true, NARROW, 96.0), (false, WIN_W, 144.0), (false, SMALLEST, 96.0)] {
            s.shot(Shot { name: &format!("update-{name}"), page: SETTINGS, dark, w, dpi, range: 1, off: false, tweak: Some(&set) });
        }
        if u.notes.lines().count() > 8 {
            let all = |a: &mut App| {
                set(a);
                a.l.notes_all = true;
            };
            s.four(&format!("update-{name}-all"), SETTINGS, &all);
            s.shot(Shot { name: &format!("update-{name}-all"), page: SETTINGS, dark: true, w: SMALLEST, dpi: 96.0, range: 1, off: false, tweak: Some(&all) });
        }
    }
    s.import = full.1;
    let first_tip = |a: &mut App| a.look("on-off", "");
    s.shot(Shot { name: "hover-switch", page: SETTINGS, dark: false, w: WIN_W, dpi: 96.0, range: 1, off: false, tweak: Some(&first_tip) });
}

/// The orbit's calm PC, as its pictures draw it.
#[cfg(test)]
pub fn orbit_app(w: f32) -> App {
    // the zone other tests set too: set while one runs, it would move its hours
    std::env::set_var("PACELINE_UTC_OFFSET_SECS", "0");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/fixtures/orbit");
    let mut s = Set { out: PathBuf::new(), stem: String::new(), reply: read(&dir.join("status-orbit.json")), dir: dir.join("data"), bus: None, rules: read(&dir.join("rules.json")), games: None, memory: None, procs: Usage::from_json(&read(&dir.join("procs.json")).expect("procs.json")), import: None, n: 0, bad: 0, store: Store::default() };
    s.app(&Shot { name: "orbit", page: OVERVIEW, dark: true, w, dpi: 96.0, range: 1, off: false, tweak: None })
}
#[cfg(test)]
mod tests {
    use super::*;
    /// The top of the load chart.
    fn chart(n: &Node, found: &mut Option<f32>) {
        if found.is_none() && n.name.starts_with("Whole PC CPU load") {
            *found = Some(n.r.y);
        }
        n.kids.iter().for_each(|k| chart(k, found));
    }
    /// Alike rows kept as one still count as the rows they stand for.
    #[test]
    fn the_overview_counts_every_row_of_a_merged_one() {
        let row = |id, kind: &str, n| Arc::new(super::super::history::JRow { id, ts: 1000.0, pid: 9, n, what: Arc::new(super::super::history::What { kind: kind.into(), feature: "calm".into(), exe: "a.exe".into(), reason: "x; do this".into(), action: Arc::new(Value::Null), by_handle: false, who: "a.exe".into() }) });
        let mut s = Set { out: PathBuf::new(), stem: String::new(), reply: None, dir: PathBuf::new(), bus: None, rules: None, games: None, memory: None, procs: Usage::default(), import: None, n: 0, bad: 0, store: Store::default() };
        let mut a = s.app(&Shot { name: "overview-load", page: 0, dark: false, w: WIN_W, dpi: 96.0, range: 1, off: false, tweak: None });
        a.d.now = Some(1010.0);
        a.d.ov = Arc::new(super::super::history::Overview { rows: vec![row(1, "live", 40), row(41, "live", 2), row(43, "undo", 7), row(50, "unrestorable", 3)], ..Default::default() });
        a.build();
        let mut all = String::new();
        fn read_all(n: &Node, all: &mut String) {
            *all += &(n.words() + "\n");
            n.kids.iter().for_each(|k| read_all(k, all));
        }
        read_all(&a.root, &mut all);
        assert!(all.contains("Paceline: 42 changes, 7 undos."), "{all}");
        // a change that could not be undone then: without an engine nobody knows whether its program still runs
        assert!(!all.contains("could not undo") && !all.contains("changed settings"), "{all}");
    }
    #[test]
    fn the_busy_chart_comes_first_and_never_moves() {
        let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/fixtures");
        let look = |f: &str, choke: bool, w: f32, range: usize| {
            let file = ui.join(f);
            let dir = file.parent().unwrap().to_path_buf();
            let mut reply = read(&file).expect("the fixture");
            if choke {
                reply["status"]["choke"] = read(&ui.join("choke.json")).expect("choke.json")["now"]["choke"].clone();
            }
            let mut s = Set { out: PathBuf::new(), stem: String::new(), reply: Some(reply), dir: dir.join("data"), bus: None, rules: None, games: None, memory: None, procs: Usage::default(), import: None, n: 0, bad: 0, store: Store::default() };
            let mut a = s.app(&Shot { name: "overview-load", page: 0, dark: false, w, dpi: 96.0, range, off: false, tweak: None });
            let mut y = None;
            // whatever a click on the switch said
            for n in if choke { 0..25 } else { 0..1 } {
                if n > 0 {
                    super::pages::say(&mut a, "word ".repeat(2 * n));
                }
                a.build();
                let was = y.take();
                chart(&a.root, &mut y);
                assert!(was.is_none() || was == y, "at {w} {n} the switch's words move the chart: {was:?} {y:?}");
            }
            y.unwrap_or_else(|| panic!("{f}: no chart"))
        };
        for w in [NARROW, 760.0, 850.0, WIN_W, 1600.0] {
            for range in 0..RANGES.len() {
                let y = look("status.json", false, w, range);
                assert_eq!(y, look("status.json", false, w, 0), "at {w} another range moves the chart");
                assert!(y < 360.0, "at {w} the chart starts at {y}: something stands above its card");
                for (f, choke) in [("status.json", true), ("status-day.json", false), ("ram-close/status-ram-close.json", false), ("jobs/status-jobs.json", false), ("status-stuck.json", false)] {
                    let z = look(f, choke, w, range);
                    assert!((z - y).abs() < 0.5, "{f} at {w}: the chart moved from {y} to {z}");
                }
            }
        }
    }
}
