//! Collectors: pure parsers (unit-tested) plus the live Windows readers (`live`, windows only).
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Percent of the whole machine: process time over wall time times logical cpus.
pub fn cpu_percent(proc_100ns: u64, wall_100ns: u64, ncpu: u32) -> f64 {
    if wall_100ns == 0 || ncpu == 0 {
        return 0.0;
    }
    proc_100ns as f64 / (wall_100ns as f64 * ncpu as f64) * 100.0
}

pub fn filetime(low: u32, high: u32) -> u64 {
    ((high as u64) << 32) | low as u64
}

pub fn wide_to_string(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// GPU Engine counter instance: `pid_1234_luid_0x0_0xD1B2_phys_0_eng_0_engtype_3D` -> (1234, is_3d).
pub fn parse_gpu_instance(name: &str) -> Option<(u32, bool)> {
    let lower = name.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("pid_")?;
    let end = rest.find('_').unwrap_or(rest.len());
    let pid = rest[..end].parse().ok()?;
    Some((pid, lower.ends_with("engtype_3d")))
}

/// Sum of 3D utilisation per pid over all engine instances.
pub fn sum_3d(samples: &[(String, f64)]) -> BTreeMap<u32, f64> {
    let mut m = BTreeMap::new();
    for (n, v) in samples {
        if let Some((pid, true)) = parse_gpu_instance(n) {
            if v.is_finite() && *v > 0.0 {
                *m.entry(pid).or_insert(0.0) += v;
            }
        }
    }
    m
}

/// A graphics card Windows has now (live::gpu_cards).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct GpuCard {
    pub luid: u64,
    pub vendor: u32,
    pub name: String,
    pub vram: u64,
}
impl GpuCard {
    /// "Intel(R) Iris(R) Xe Graphics" -> "Intel Iris Xe", "NVIDIA GeForce RTX 3060 Laptop GPU" -> "NVIDIA GeForce RTX 3060".
    pub fn short(&self) -> String {
        let n = self.name.replace("(R)", "").replace("(TM)", "");
        let w: Vec<&str> = n.split_whitespace().collect();
        let end = w.iter().rposition(|x| !matches!(*x, "Laptop" | "GPU" | "Graphics")).map_or(w.len(), |i| i + 1);
        // "AMD Radeon Graphics" and "Intel UHD Graphics" would say too little without it
        w[..if end < 3 { w.len() } else { end }].join(" ")
    }
    fn maker(&self) -> &'static str {
        match self.vendor {
            0x10de => "NVIDIA",
            0x8086 => "Intel",
            0x1002 | 0x1022 => "AMD",
            _ => "",
        }
    }
}
/// The two cards worth a line each, the one with the most memory of its own first (the other is most often the one
/// built into the CPU). None: one card, so one number says it all. Windows' own software renderer (Microsoft) is no card.
pub fn two_cards(mut v: Vec<GpuCard>) -> Option<[GpuCard; 2]> {
    v.retain(|c| c.vendor != 0x1414 && c.luid != 0);
    v.sort_by(|a, b| b.vram.cmp(&a.vram).then(a.luid.cmp(&b.luid)));
    let mut i = v.into_iter();
    Some([i.next()?, i.next()?])
}
/// What each of two cards is called on the chart: its maker, or a number when that does not tell them apart.
pub fn card_labels(c: &[GpuCard; 2]) -> [&'static str; 2] {
    let m = [c[0].maker(), c[1].maker()];
    if m[0] == m[1] || m.contains(&"") { ["GPU 1", "GPU 2"] } else { m }
}
/// The card of a GPU Engine counter instance: `pid_1_luid_0x00000000_0x00013DDA_phys_0_...` -> 0x13dda.
pub fn gpu_luid(name: &str) -> Option<u64> {
    let l = name.to_ascii_lowercase();
    let mut p = l.split_once("luid_")?.1.split('_').map(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16));
    Some(p.next()?.ok()? << 32 | p.next()?.ok()?)
}
/// Loads put together, 0 to 100%. Not `sum()`: that of no load at all is -0.0, which reads "-0%".
pub fn load_sum(v: impl Iterator<Item = f64>) -> f64 {
    v.fold(0.0, |a, b| a + b).clamp(0.0, 100.0)
}
/// 3D use of one card, 0 to 100%.
pub fn card_3d(samples: &[(String, f64)], luid: u64) -> f64 {
    load_sum(samples.iter().filter(|(n, v)| v.is_finite() && *v > 0.0 && parse_gpu_instance(n).is_some_and(|p| p.1) && gpu_luid(n) == Some(luid)).map(|s| s.1))
}

/// governor2 v2.4's `$notGame` regex, copied exactly (governor2.ps1, live 2026-12-21 14:53):
/// matched case-insensitively against the process name without ".exe", as governor2's
/// `-notmatch`. Desktop shell, browsers playing video, Discord, editors, Windows Settings,
/// shells, and our own GPU jobs (python in any version, py, llama-server, ollama).
pub const GOV2_NOT_GAME: &str = r"^(dwm|explorer|SystemSettings|ApplicationFrameHost|csrss|System|Idle|claude|Claude|Discord|brave|chrome|msedge|firefox|Code|Code - Insiders|WindowsTerminal|ShellExperienceHost|StartMenuExperienceHost|SearchHost|TextInputHost|LockApp|Widgets|steamwebhelper|remoting_desktop|Battle\.net|Agent|powershell|node|llama-server|python[0-9.]*|pythonw[0-9.]*|py|ollama|ollama_llama_server)$";

fn gov2_not_game_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::RegexBuilder::new(GOV2_NOT_GAME).case_insensitive(true).build().expect("governor2 notGame regex"))
}

/// Paceline's own processes: never a game (governor2 likewise never counts its own tree). Any
/// name starting with "paceline" is ours (paceline.exe, paceline-engine.exe, PacelineApp.exe).
pub const OWN_PREFIX: &str = "paceline";

/// Desktop apps that are never a game, on top of governor2's list (on an iGPU
/// any GPU-drawn app in front, a chat animation or a WPF chart, crosses 3% 3D for seconds).
/// The fan app, browsers, chat apps, terminals and editors not already in NOT_GAME (Discord,
/// Explorer, Claude, chrome, msedge, firefox, brave, Windows Terminal, PowerShell and VS Code
/// are there). Names without ".exe".
pub const DESKTOP_APPS: &[&str] = &[
    // the fan app, and the recorder (governor2 took its 3D for a game on 2026-12-23)
    "FanCurveApp", "RecBox",
    // a VPN and a download manager whose windows draw 3D all the time (each held a PC for a game, 2026-12-23 and 24)
    "Cloudflare WARP", "fdm",
    // browsers (and the WebView2 host desktop apps draw with)
    "opera", "opera_gx", "vivaldi", "arc", "iexplore", "msedgewebview2",
    // chat apps
    "Telegram", "DiscordPTB", "DiscordCanary", "Slack", "Teams", "ms-teams", "WhatsApp", "Signal", "Zalo", "Zoom", "Skype",
    // terminals
    "wt", "OpenConsole", "conhost", "cmd", "pwsh", "powershell_ise", "mintty", "alacritty", "wezterm-gui",
    // editors
    "Cursor", "Windsurf", "devenv", "notepad", "Notepad++", "sublime_text", "zed", "idea64", "rider64", "pycharm64", "clion64",
];

/// A process name without its ".exe" (case-insensitive), trimmed.
/// THE "same exe" rule (the games list, its verdict, the games view, known games and
/// the disk tools each had their own): names compare case-insensitively, trimmed, with one
/// ".exe" (any case) optional. `exe_key` is the form stored and looked up ("foo.exe").
pub fn same_exe(a: &str, b: &str) -> bool {
    exe_stem(a).eq_ignore_ascii_case(exe_stem(b))
}
/// The lower-case key of an exe name under `same_exe`: "Foo.EXE", "foo" and " foo.exe " all give "foo.exe".
pub fn exe_key(exe: &str) -> String {
    format!("{}.exe", exe_stem(exe).to_ascii_lowercase())
}
pub fn exe_stem(exe: &str) -> &str {
    let e = exe.trim();
    match e.len().checked_sub(4) {
        Some(i) if e.is_char_boundary(i) && e[i..].eq_ignore_ascii_case(".exe") => &e[..i],
        _ => e,
    }
}

/// True for a governor2 notGame name, a desktop app (DESKTOP_APPS) or a Paceline process
/// (case-insensitive, with or without ".exe"). The ONE list both game verdicts use
/// (detect_games and the governor2 rule copy, governor2_game).
pub fn not_game(exe: &str) -> bool {
    not_game_why(exe).is_some()
}
/// python3-64, pythonw3.13-32: python's names with a bitness suffix (the py launcher installs
/// them), which governor2's `python[0-9.]*` does not cover. Not "pythonista_game".
fn is_python_launcher_name(stem: &str) -> bool {
    let l = stem.to_ascii_lowercase();
    let Some(r) = l.strip_prefix("python") else { return false };
    let r = r.strip_prefix('w').unwrap_or(r);
    let r = r.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    r == "-64" || r == "-32"
}
/// What a build, a script or a download runs: hundreds of short processes, none of them a game. Not java, dotnet or
/// a script engine that games are shipped with under their own name.
const WORK_TOOLS: &[&str] = &[
    "cargo", "rustc", "rustdoc", "clippy-driver", "build-script-build", "cl", "link", "lld", "lld-link", "rust-lld", "clang", "clang-cl", "clang++", "gcc", "g++", "cc1", "cc1plus", "ld",
    "make", "ninja", "cmake", "MSBuild", "csc", "VBCSCompiler", "go", "gradle", "esbuild", "bun", "deno", "npm", "git", "git-remote-https", "gh", "bash", "sh", "rg",
    "ffmpeg", "7z", "7zG", "tar", "robocopy", "curl", "chromedriver", "msedgedriver", "chrome-headless-shell", "uv", "pip", "docker", "tsc",
];
/// Known by its name to be no game (`not_game`) or a work tool: nothing has to be waited for before it may be slowed.
pub fn plain_program(exe: &str) -> bool {
    let stem = exe_stem(exe);
    not_game(exe) || WORK_TOOLS.iter().any(|n| n.eq_ignore_ascii_case(stem))
}
/// Why a name is never a game by default (None: it can be one): Paceline's own, one of our jobs
/// or a desktop app (governor2's notGame), or a desktop app (DESKTOP_APPS).
pub fn not_game_why(exe: &str) -> Option<&'static str> {
    let stem = exe_stem(exe);
    if is_own(stem) {
        Some("Paceline itself")
    } else if gov2_not_game_re().is_match(stem) {
        let l = stem.to_ascii_lowercase();
        if l.starts_with("python") || l == "py" || l.starts_with("llama") || l.starts_with("ollama") || l == "node" || l.starts_with("claude") || l == "powershell" {
            Some("one of our jobs")
        } else {
            Some("a desktop app")
        }
    } else if is_python_launcher_name(stem) {
        // python3-64, pythonw3.13-64 (the py launcher's names) pass governor2's regex, but python
        // is never a game (TASK)
        Some("one of our jobs")
    } else if DESKTOP_APPS.iter().any(|n| n.eq_ignore_ascii_case(stem)) {
        Some("a desktop app")
    } else {
        None
    }
}
fn is_own(stem: &str) -> bool {
    stem.len() >= OWN_PREFIX.len() && stem.is_char_boundary(OWN_PREFIX.len()) && stem[..OWN_PREFIX.len()].eq_ignore_ascii_case(OWN_PREFIX)
}

/// The owner's games list overrides (config `games`): "Always a game" and "Never a game", by exe
/// name (case-insensitive, ".exe" optional). They win over detection; Paceline's own processes
/// are never a game whatever the list says.
#[derive(Clone, Debug, Default)]
pub struct GameOverrides {
    pub always: Vec<String>,
    pub never: Vec<String>,
}
impl GameOverrides {
    /// Some(true) "Always a game", Some(false) "Never a game", None: detection decides.
    pub fn verdict(&self, exe: &str) -> Option<bool> {
        let stem = exe_stem(exe);
        let hit = |l: &Vec<String>| l.iter().any(|n| same_exe(n, exe));
        if is_own(stem) {
            Some(false)
        } else if hit(&self.never) {
            Some(false)
        } else if hit(&self.always) {
            Some(true)
        } else {
            None
        }
    }
    /// Not a game: the owner's "Never a game", else the built-in lists (unless "Always a game").
    pub fn not_game(&self, exe: &str) -> bool {
        match self.verdict(exe) {
            Some(v) => !v,
            None => not_game(exe),
        }
    }
}

/// 3D alone must last this long before a process is a game (unless it is fullscreen in front,
/// a known game or on the owner's "Always a game" list): a desktop app drawing a few seconds
/// of 3D is no game (the laptop's 61 false sessions lasted 1 to 58 s, most under 9 s).
pub const SUSTAIN_SECS: u64 = 60;
/// A CONFIRMED game's 3D may dip under the threshold this long without ending it (a loading
/// screen, a one-sample dip): no session fragments.
pub const DIP_SECS: u64 = 15;
/// Before a process is confirmed, its 3D run ends once more than this many seconds pass without
/// 3D (1-second blips every 15 s were bridged by DIP_SECS and became "sustained 3D").
/// Counted in seconds, not samples, so the rule is the same at every sampling
/// rate (selfmeter::interval_secs: 1 s, 2 s, 5 s): at 2 s two missed readings in a row are
/// tolerated, at 5 s none. 6 is the most the laptop record allows: two of its false sessions
/// (39 s and 58 s of 3D) are 7 s apart.
/// timer slip is no time without 3D. The engine sleeps its interval AFTER each
/// sample's work, so its readings come late: at 5 s (over its self-meter budget, when that work
/// is heavy) 6 to 8 s apart, each of them a gap over PRE_GAP_SECS on the wall clock. So (this
/// gap and DIP_SECS alike) two readings in a row that both show 3D never end a run: no reading
/// between them saw the 3D stop, however late the second came (up to SLIP_MAX_SECS past the
/// gap). Once a reading WITHOUT 3D came, the wall clock counts, lateness included (seconds, not samples; forgiving
/// even 1 s there would merge the laptop's two false
/// sessions 7 s apart).
pub const PRE_GAP_SECS: u64 = 6;
/// Two 3D readings in a row further apart than the gap plus this (a stall, a sleep, a clock
/// jump) end the run all the same.
pub const SLIP_MAX_SECS: u64 = 10;
/// ...and "sustained" means 3D on at least this share of the run's samples (percent).
/// 85, not 75: with a gap counted in seconds, 75% let random 1 to 12 s bursts with under 60% 3D
/// overall confirm by chance (33 of 3000 at 1 s sampling; 0 at 85).
pub const SUSTAIN_SHARE_PCT: u64 = 85;

/// Game detection with real evidence.
/// A process is a game
/// when it is on the owner's "Always a game" list and running, or when it draws 3D at the
/// threshold (outside our jobs and the never-a-game lists) AND either its window fills the screen
/// in front (fullscreen or borderless), or it is a known game (seen before as one), or its 3D has
/// lasted SUSTAIN_SECS with it in front all that time (away for DIP_SECS at most, plus a late reading: an app that draws behind the one
/// you use is no game; Cloudflare WARP's window did, 2026-12-24) (never more than PRE_GAP_SECS without 3D, and 3D on at least
/// SUSTAIN_SHARE_PCT of the run's samples). A confirmed game stays one through 3D dips of up to
/// DIP_SECS; an unconfirmed run only through gaps of PRE_GAP_SECS.
#[derive(Debug, Default)]
pub struct GameJudge {
    /// pid -> its current 3D run
    runs: HashMap<u32, Run>,
    /// pid -> why it is a game (once confirmed, kept while its run lives)
    confirmed: HashMap<u32, &'static str>,
    /// samples seen (one per `sample` call)
    tick: u64,
}
#[derive(Debug, Clone, Copy)]
struct Run {
    last: u64,
    /// `tick` at the last 3D reading
    last_tick: u64,
    first_tick: u64,
    hits: u64,
    /// since when it is in front while drawing, and the last such reading
    front: Option<(u64, u64)>,
}
/// One sample's inputs for GameJudge.
pub struct GameInputs<'a> {
    pub per3d: &'a BTreeMap<u32, f64>,
    pub exe_of: &'a dyn Fn(u32) -> Option<String>,
    pub threshold: f64,
    pub jobs: &'a HashSet<u32>,
    /// what is in front (`game_front`)
    pub fg_tree: &'a HashSet<u32>,
    pub fullscreen: bool,
    pub known: &'a dyn Fn(&str) -> bool,
    pub overrides: &'a GameOverrides,
    /// every running pid (for "Always a game")
    pub running: &'a [u32],
}
impl GameJudge {
    /// The games of this sample, each with why it is one, by pid.
    pub fn sample(&mut self, now: u64, i: &GameInputs) -> Vec<(u32, &'static str)> {
        let cand: Vec<u32> = detect_games(i.per3d, &|p| (i.exe_of)(p).filter(|e| !i.overrides.not_game(e)), i.threshold, i.jobs);
        self.tick += 1;
        let tick = self.tick;
        // a run ends when its process is gone, or when it went without 3D longer than allowed:
        // DIP_SECS for a confirmed game, PRE_GAP_SECS before that (seconds, whatever the sampling
        // rate; a late reading after a 3D reading is no gap, PRE_GAP_SECS says). `hit`: this
        // reading shows 3D.
        let confirmed = &self.confirmed;
        let alive = |r: &Run, p: u32, hit: bool| {
            let gap = if confirmed.contains_key(&p) { DIP_SECS } else { PRE_GAP_SECS };
            let wall = now.saturating_sub(r.last);
            if hit && r.last_tick + 1 == tick {
                wall <= gap + SLIP_MAX_SECS
            } else {
                wall <= gap
            }
        };
        for p in &cand {
            let fresh = Run { last: now, last_tick: tick, first_tick: tick, hits: 0, front: None };
            let r = self.runs.entry(*p).or_insert(fresh);
            if !alive(r, *p, true) {
                *r = fresh;
            }
            r.last = now;
            r.last_tick = tick;
            r.hits += 1;
            if i.fg_tree.contains(p) {
                let since = r.front.filter(|f| now.saturating_sub(f.1) <= DIP_SECS + SLIP_MAX_SECS).map_or(now, |f| f.0);
                r.front = Some((since, now));
            }
        }
        self.runs.retain(|p, r| alive(r, *p, r.last_tick == tick) && (i.exe_of)(*p).is_some());
        // (one just marked "Never a game" is none at once, not after the dip)
        self.confirmed.retain(|p, _| self.runs.contains_key(p) && !(i.exe_of)(*p).is_some_and(|e| i.overrides.not_game(&e)));
        let mut out: Vec<(u32, &'static str)> = Vec::new();
        for p in &cand {
            let exe = (i.exe_of)(*p).unwrap_or_default();
            let run = self.runs.get(p).copied();
            let sustained = run.is_some_and(|r| r.front.is_some_and(|f| f.1 == now && now.saturating_sub(f.0) >= SUSTAIN_SECS) && r.hits * 100 >= SUSTAIN_SHARE_PCT * (tick - r.first_tick + 1));
            let why = if i.overrides.verdict(&exe) == Some(true) {
                Some("you marked it a game")
            } else if i.fullscreen && i.fg_tree.contains(p) {
                Some("fullscreen in front, drawing 3D")
            } else if (i.known)(&exe) {
                Some("a known game, drawing 3D")
            } else if sustained {
                Some("sustained 3D")
            } else {
                self.confirmed.get(p).copied()
            };
            if let Some(w) = why {
                self.confirmed.entry(*p).or_insert(w);
                out.push((*p, self.confirmed[p]));
            }
        }
        // a confirmed game in a short 3D dip stays a game (no fragments)
        for (p, w) in &self.confirmed {
            if !out.iter().any(|o| o.0 == *p) {
                out.push((*p, w));
            }
        }
        // "Always a game": running is enough
        for p in i.running {
            if out.iter().any(|o| o.0 == *p) || i.jobs.contains(p) {
                continue;
            }
            if (i.exe_of)(*p).is_some_and(|e| i.overrides.verdict(&e) == Some(true)) {
                out.push((*p, "you marked it a game"));
            }
        }
        out.sort();
        out
    }
}
/// A 3D share as governor2.ps1 compares it: `[math]::Round($top, 1)`. .NET Math.Round(double, 1)
/// scales by 10 and rounds half to even, so 2.95 <= share < 3 reads as 3.0. The ONE
/// rounding every governor2-method verdict uses (detect_games and governor2_game).
pub fn gov2_share(v: f64) -> f64 {
    (v * 10.0).round_ties_even() / 10.0
}

/// governor2 method: a process outside governor2's notGame set and outside our own job tree
/// (`ours`, governor2's `$t`) with a summed 3D share, rounded as governor2 rounds it
/// (gov2_share), at or above the threshold (3% by default, as governor2) is a game.
pub fn detect_games(per_pid: &BTreeMap<u32, f64>, exe_of: &dyn Fn(u32) -> Option<String>, threshold: f64, ours: &HashSet<u32>) -> Vec<u32> {
    per_pid
        .iter()
        .filter(|(_, v)| gov2_share(**v) >= threshold)
        .filter(|(pid, _)| !ours.contains(pid))
        .filter(|(pid, _)| match exe_of(**pid) {
            Some(e) => !not_game(&e),
            None => false,
        })
        .map(|(p, _)| *p)
        .collect()
}

/// governor2's game threshold ($gaming = $g -ge 3).
pub const GOV2_GAME_PCT: f64 = 3.0;

/// governor2's OWN game verdict, re-run on the same per-pid 3D sample (governor2.ps1 `gpu3d`):
/// the top 3D process outside its job tree whose name is not a game by `not_game`; a game when
/// that share, rounded to one decimal the way governor2 rounds it, is >= 3%.
/// Differs from governor2.ps1 in one way: this copy also skips DESKTOP_APPS and Paceline's own processes (governor2.ps1 counts them).
/// The engine compares it with its own detection on every game session.
pub fn governor2_game(per_pid: &BTreeMap<u32, f64>, exe_of: &dyn Fn(u32) -> Option<String>, tree: &HashSet<u32>) -> Option<u32> {
    let (mut top, mut who) = (0.0f64, None);
    for (pid, v) in per_pid {
        if tree.contains(pid) || *v <= top {
            continue;
        }
        if let Some(e) = exe_of(*pid) {
            if !not_game(&e) {
                top = *v;
                who = Some(*pid);
            }
        }
    }
    // governor2.ps1 returns [math]::Round($top, 1) and then tests -ge 3
    if gov2_share(top) >= GOV2_GAME_PCT {
        who
    } else {
        None
    }
}

/// Where governor2 is: `<fixed drive>:\<folder>\<folder>\programs` with its log (`governor.log`) or its script
/// (`tools\governor2.ps1`) in it. The drives are listed once per process, so a PC without governor2 is not
/// listed again and again. The script alone is enough: a log it starts later is read with no new listing.
fn gov2_dirs() -> &'static [std::path::PathBuf] {
    static DIRS: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIRS.get_or_init(|| gov2_dirs_under(&crate::util::fixed_drives()))
}
fn gov2_dirs_under(roots: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let list = |d: std::path::PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path());
    let programs = roots.iter().cloned().flat_map(list).flat_map(list).map(|d| d.join("programs"));
    programs.filter(|p| p.join("governor.log").is_file() || gov2_script(p).is_file()).collect()
}
fn gov2_script(programs: &std::path::Path) -> std::path::PathBuf {
    programs.join("tools").join("governor2.ps1")
}
fn newest(files: impl Iterator<Item = std::path::PathBuf>) -> Option<std::path::PathBuf> {
    files.filter(|p| p.is_file()).max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}
/// governor2's real log (governor2.ps1 `$L`; lines are `HH:mm:ss <text>`, no date): PACELINE_GOV2_LOG, else
/// the newest `governor.log` in gov2_dirs.
fn gov2_log_path() -> Option<std::path::PathBuf> {
    match std::env::var("PACELINE_GOV2_LOG") {
        Ok(p) => Some(p.into()),
        _ => newest(gov2_dirs().iter().map(|d| d.join("governor.log"))),
    }
}
/// governor2 writes into this file too (`hold.log_file` may name another one: then the two never meet).
pub fn is_gov2_log(file: &std::path::Path) -> bool {
    let plain = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into()).to_string_lossy().replace('/', "\\").to_lowercase();
    gov2_log_path().is_some_and(|g| plain(&g) == plain(file))
}
/// The job patterns of this PC's governor2 (its `$root = '<regex>'` line): what the hold used before its
/// default became empty (engine::keep_job_roots). None without governor2.
pub fn governor2_root() -> Option<String> {
    let script = match std::env::var("PACELINE_GOV2_LOG") {
        Ok(p) => gov2_script(std::path::Path::new(&p).parent()?),
        _ => newest(gov2_dirs().iter().map(|d| gov2_script(d)))?,
    };
    governor2_root_of(&String::from_utf8_lossy(&std::fs::read(script).ok()?))
}
fn governor2_root_of(script: &str) -> Option<String> {
    let line = script.lines().find_map(|l| l.trim_start().strip_prefix("$root")?.trim_start().strip_prefix('='))?;
    line.trim_start().strip_prefix('\'')?.split_once('\'').map(|r| r.0.to_string()).filter(|r| !r.is_empty())
}

/// governor2's own verdict from its log text: its newest hold line decides. `Some(Some(game))`
/// while that line is a `SUSPEND ... GAME (... game=<name> ...)` (`<name>.exe`), `Some(None)` when
/// the hold names no game (pause flag only: `game=` empty), after `RELEASE start` or
/// `RESUME ... GAME over`, or after a governor2 restart (`governor v2.3 start pid=N`: it starts
/// with no hold and writes no "GAME over"); `None` when the text has no such line (then the copy
/// of its rule, governor2_game, decides).
pub fn governor2_log_state(text: &str) -> Option<Option<String>> {
    match governor2_game_hold_line(text)? {
        None => Some(None),
        Some(l) => {
            let name = l.split("game=").nth(1).map(|r| r.split(' ').next().unwrap_or("")).unwrap_or("");
            if name.is_empty() {
                return Some(None);
            }
            let exe = if name.to_ascii_lowercase().ends_with(".exe") { name.to_string() } else { format!("{name}.exe") };
            Some(Some(exe))
        }
    }
}

/// governor2 holds because of its pause flag (`flag=True`), not because it saw a game: that line may name no game, or
/// one the owner left long ago, and it stays the newest line until the flag goes. It is no verdict on what runs.
pub fn governor2_by_flag(text: &str) -> bool {
    matches!(governor2_game_hold_line(text), Some(Some(l)) if l.contains("(flag=True "))
}

/// The one reader of governor2's game hold, shared by governor2_log_state and governor2_holding
/// (rt gate blocker 3: a second copy counted the light disk hold `SUSPEND disk0 idle ...` as the
/// game hold; the `GAME again during staged release` line was missed). Newest game
/// line wins (governor2_line_kind): `Some(Some(line))` while it is a game hold, `Some(None)`
/// after its end, `None` with no such line. Light disk lines neither start nor end it: they
/// pause a few disk tools for 30 s, never the job tree.
fn governor2_game_hold_line(text: &str) -> Option<Option<&str>> {
    for l in text.lines().rev() {
        match governor2_line_kind(l) {
            Gov2Line::GameHold => return Some(Some(l)),
            Gov2Line::GameEnd => return Some(None),
            Gov2Line::Other => {}
        }
    }
    None
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Gov2Line {
    /// the whole job tree held: `SUSPEND N procs GAME (...)` (governor2.ps1:64) or
    /// `SUSPEND N procs GAME again during staged release (...)` (:71)
    GameHold,
    /// that hold over: `RESUME N procs GAME over, ...` (:76), `RELEASE start ...` (:86, the
    /// staged release), `governor vX start pid=N` (:52, a restart holds nothing) or
    /// `governor stop` (:115, everything resumed)
    GameEnd,
    /// anything else, the light disk hold included (`SUSPEND disk0 idle N%: <pid> <name> ...`,
    /// :100, and its `RESUME N procs (disk0 idle ...)`, :107)
    Other,
}

/// What one governor2 log line means for the job tree, read by its fixed words at the start of
/// the line, never by a word anywhere in it: a light disk line lists process names, and a name
/// may hold any words ("x GAME over", "procs GAME"). governor2.ps1 writes every line as
/// `HH:mm:ss <text>`; a line without that time is not one of its lines (harness
/// probes/h1-handover-harness.ps1: a timeless "SUSPEND 4 procs GAME (...)" read as a hold made
/// Paceline step aside while governor2 held nothing).
pub fn governor2_line_kind(line: &str) -> Gov2Line {
    let mut t = line.split_whitespace();
    let is_time = |s: &str| s.len() == 8 && s.chars().enumerate().all(|(i, c)| if i == 2 || i == 5 { c == ':' } else { c.is_ascii_digit() });
    if !is_time(t.next().unwrap_or("")) {
        return Gov2Line::Other;
    }
    let first = t.next().unwrap_or("");
    let w: Vec<&str> = t.take(4).collect();
    let count = |s: Option<&&str>| s.is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()));
    match first {
        "SUSPEND" if count(w.first()) && w.get(1) == Some(&"procs") && w.get(2) == Some(&"GAME") => Gov2Line::GameHold,
        "RESUME" if count(w.first()) && w.get(1) == Some(&"procs") && w.get(2) == Some(&"GAME") && w.get(3).is_some_and(|s| s.trim_end_matches(',') == "over") => Gov2Line::GameEnd,
        "RELEASE" if w.first() == Some(&"start") => Gov2Line::GameEnd,
        "governor" if w.first() == Some(&"stop") && w.len() == 1 => Gov2Line::GameEnd,
        "governor" if w.first().is_some_and(|v| v.starts_with('v')) && w.get(1) == Some(&"start") && w.get(2).is_some_and(|p| p.starts_with("pid=")) => Gov2Line::GameEnd,
        _ => Gov2Line::Other,
    }
}

/// governor2 beside Paceline's busy-disk hold and memory rule, which pause single jobs. While governor2 runs, the
/// disk is its own job (`running`: Paceline's disk hold stands down, or both would pick the same process at the
/// same moment), and the memory rule leaves alone what its light disk hold may still pause (`light`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gov2Light {
    pub running: bool,
    pub light: HashSet<u32>,
    /// Its game hold ended and it lets the jobs go batch by batch: from `RELEASE start` to `GAME over` it still holds
    /// some of them, and its log does not say which.
    pub releasing: bool,
}
impl Gov2Light {
    /// governor2 may still pause this job, so Paceline does not pause it too.
    pub fn may_hold(&self, pid: u32) -> bool {
        self.releasing || self.light.contains(&pid)
    }
    pub fn read(log_tail: Option<&str>, alive: impl FnOnce() -> bool) -> Self {
        let Some(text) = log_tail else { return Self::default() };
        let mut g = Self::default();
        for l in text.lines() {
            let Some(rest) = l.split_once(' ').filter(|x| x.0.len() == 8 && x.0.as_bytes()[2] == b':').map(|x| x.1.trim_end()) else { continue };
            g.running = rest != "governor stop";
            if governor2_line_kind(l) != Gov2Line::Other {
                // a game hold lets the light ones go first, a stop or a start holds nothing
                g.light.clear();
                g.releasing = rest.starts_with("RELEASE start");
            } else if let Some(list) = rest.strip_prefix("SUSPEND disk0 ").and_then(|r| r.split_once(": ")) {
                g.light.extend(list.1.split(", ").filter_map(|x| x.split(' ').next()?.parse::<u32>().ok()));
            } else if rest.starts_with("RESUME ") && rest.ends_with(" 0 still held)") {
                g.light.clear();
            }
        }
        if g.running && alive() { g } else { Self::default() }
    }
}

/// Hand-over with governor2 (docs/DEVELOPMENT.md "governor2 hand-over"): true while governor2
/// holds the job tree for a game (or its pause flag): its newest game line is a
/// `SUSPEND N procs GAME ...` (first hold or "again during staged release") that no `GAME over`,
/// `RELEASE start`, `governor stop` or governor2 restart ended.
/// Its light disk hold (`SUSPEND disk0 idle ...`) is not a hold of our jobs.
pub fn governor2_holding(text: &str) -> bool {
    matches!(governor2_game_hold_line(text), Some(Some(_)))
}

/// Who holds our jobs while a game runs: Paceline's hold acts only when governor2 does not hold
/// (its process alive and its log in a SUSPEND), so the two never both hold, and when governor2
/// is gone or not holding, Paceline's own hold covers it: never neither.
pub fn paceline_holds(paceline_wants: bool, gov2_alive: bool, gov2_holding: bool) -> bool {
    paceline_wants && !(gov2_alive && gov2_holding)
}

/// governor2's state as the engine last read it (its log tail, its PowerShell process). Read with
/// the bus every 5 s, and again at the moment Paceline is about to suspend a job (
/// a 5 s old read let both hold for up to 5 s at a game start).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gov2Seen {
    /// its log's newest game line is a SUSPEND of our jobs (governor2_holding)
    pub holding: bool,
    /// holding, and a PowerShell command line names governor2
    pub alive: bool,
    /// the sample (engine seconds) of the last read
    pub at: Option<u64>,
}
impl Gov2Seen {
    /// One read: `holding` from its log, `alive` asked only when it holds.
    pub fn read(now: u64, log_tail: Option<&str>, alive: impl FnOnce() -> bool) -> Self {
        let holding = log_tail.is_some_and(governor2_holding);
        Gov2Seen { holding, alive: holding && alive(), at: Some(now) }
    }
    /// Paceline is about to suspend a job: read governor2 again, unless this sample already did or
    /// the last read saw it hold (Paceline steps aside then; the 5 s read sees it let go). True
    /// when it read.
    pub fn fresh_before_hold(&mut self, now: u64, about_to_suspend: bool, read: impl FnOnce() -> Self) -> bool {
        if about_to_suspend && self.at != Some(now) && !self.holds() {
            *self = read();
            true
        } else {
            false
        }
    }
    /// governor2 holds our jobs now (paceline_holds steps aside)
    pub fn holds(&self) -> bool {
        self.alive && self.holding
    }
}

/// The newest 64 KB of governor2's log (gov2_log_path) when it was written in
/// the last 24 hours; None when there is no such log (governor2 not used on this PC).
pub fn governor2_log_tail() -> Option<String> {
    governor2_log_text(Some(86_400))
}
/// The same, however old it is, for Gov2Light: a governor2 that had nothing to hold for a day writes nothing, and it
/// still runs (its process is asked too).
pub fn governor2_log_any_age() -> Option<String> {
    governor2_log_text(None)
}
fn governor2_log_text(max_age_secs: Option<u64>) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(gov2_log_path()?).ok()?;
    let m = f.metadata().ok()?;
    if m.modified().ok()?.elapsed().is_ok_and(|e| max_age_secs.is_some_and(|max| e.as_secs() > max)) {
        return None;
    }
    let from = m.len().saturating_sub(65_536);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut b = Vec::new();
    f.read_to_end(&mut b).ok()?;
    // read from the middle of the file: its first line is cut (a cut line could lose its time or
    // its words), so whole lines only
    if from > 0 {
        let cut = b.iter().position(|c| *c == b'\n').map_or(b.len(), |i| i + 1);
        b.drain(..cut);
    }
    // Paceline may write its own pauses into the same log (hold.log_file)
    crate::holdlog::without_ours(&String::from_utf8_lossy(&b))
}
/// A game session needs at least this long of game 3D, sample after sample.
/// Measured on the laptop: its 61 false sessions (desktop apps on an Intel iGPU) lasted 1 to 58 s,
/// most 1 to 8 s, the longest a 58 s Telegram run; 120 s is twice that, and a real game runs
/// minutes. Shorter runs are not sessions: never stored, never shown, never counted by the
/// health report.
pub const MIN_GAME_SESSION_SECS: u64 = 120;

/// A session's length: its `secs`, else `end - start` (older rows).
pub fn session_secs(row: &serde_json::Value) -> u64 {
    // float seconds (a row written by hand or by another tool) count too (gate note: 125.5 read as 0)
    let n = |k: &str| row[k].as_f64().filter(|v| v.is_finite() && *v >= 0.0);
    n("secs").unwrap_or_else(|| (n("end").unwrap_or(0.0) - n("start").unwrap_or(0.0)).max(0.0)) as u64
}

/// True when a stored session row is a game session: it lasted MIN_GAME_SESSION_SECS or more
/// (rows an older engine stored for a few seconds of 3D are not). The health report's reader
/// (engine::promotion_evidence); the app's Overview reads the same way (src/app/window/data.rs).
pub fn is_game_session(row: &serde_json::Value) -> bool {
    session_secs(row) >= MIN_GAME_SESSION_SECS
}

/// Shadow comparison of Paceline's game detection with governor2's verdict, one stored row per
/// game session (a session = consecutive samples where either side sees a game, lasting at
/// least `min_secs`, MIN_GAME_SESSION_SECS by default). A sample agrees when both say "no
/// game", or both say "game" and governor2's game is one of ours.
#[derive(Debug, Clone)]
pub struct SessionCompare {
    cur: Option<CmpSession>,
    min_secs: u64,
    /// governor2 holds by its pause flag now (governor2_by_flag): its log says nothing about games
    pub by_flag: bool,
}

impl Default for SessionCompare {
    fn default() -> Self {
        SessionCompare { cur: None, min_secs: MIN_GAME_SESSION_SECS, by_flag: false }
    }
}

#[derive(Debug, Clone)]
struct CmpSession {
    start: u64,
    last: u64,
    ours: std::collections::BTreeSet<String>,
    gov2: std::collections::BTreeSet<String>,
    samples: u32,
    disagree: u32,
    /// governor2's log as the source: one-sided samples are edges (see `sample_log`)
    edges_ok: bool,
    edges: u32,
    /// samples while governor2 held by its flag: not compared
    flag: u32,
}

impl SessionCompare {
    /// A comparison with another minimum session length (tests: 0 replays the old rule).
    pub fn with_min_secs(min_secs: u64) -> Self {
        SessionCompare { cur: None, min_secs, by_flag: false }
    }
    /// One sample (our game names, governor2's game name). Returns the finished session row
    /// when a session ends (neither side sees a game any more) and lasted `min_secs` or more.
    pub fn sample(&mut self, now: u64, ours: &[String], gov2: Option<&str>) -> Option<serde_json::Value> {
        self.sample_as(now, ours, gov2, false)
    }
    /// Like `sample`, for governor2's real log (decision 2026-12-21): the log
    /// changes only when governor2 acts, and governor2 ends a hold a quiet window (60 to 600 s) plus
    /// a staged release after the game exits, so a sample where only ONE side sees a game is an
    /// edge (timing), not a disagreement. A sample disagrees when both see a game and governor2's
    /// is none of ours; a session where one side never saw a game at all disagrees once.
    pub fn sample_log(&mut self, now: u64, ours: &[String], gov2: Option<&str>) -> Option<serde_json::Value> {
        self.sample_as(now, ours, gov2, true)
    }
    fn sample_as(&mut self, now: u64, ours: &[String], gov2: Option<&str>, edges_ok: bool) -> Option<serde_json::Value> {
        let flag = edges_ok && self.by_flag;
        // the flag alone starts and keeps no session: only a game Paceline sees does
        let gov2 = if flag { None } else { gov2 };
        if ours.is_empty() && gov2.is_none() {
            return self.finish(now);
        }
        let both = !ours.is_empty() && gov2.is_some();
        let agree = both && gov2.is_some_and(|g| ours.iter().any(|o| same_exe(o, g)));
        let s = self.cur.get_or_insert_with(|| CmpSession { start: now, last: now, ours: Default::default(), gov2: Default::default(), samples: 0, disagree: 0, edges_ok, edges: 0, flag: 0 });
        s.last = now;
        s.samples += 1;
        // the log names a game only when a hold starts, so a name that matched earlier in this session is just old
        let old_name = edges_ok && gov2.is_some_and(|g| s.ours.iter().any(|o| same_exe(o, g)));
        if flag {
            s.flag += 1;
        } else if edges_ok && !both || !agree && old_name {
            s.edges += 1;
        } else if !agree {
            s.disagree += 1;
        }
        s.ours.extend(ours.iter().map(|o| o.to_ascii_lowercase()));
        s.gov2.extend(gov2.map(|g| g.to_ascii_lowercase()));
        None
    }
    /// Ends the running session (engine stop, or the first sample with no game) and returns its
    /// row; None when there is none or it was shorter than `min_secs` (not a session). Its
    /// length is `secs_at(now)`, the one `running(now)` reports (gate note: finish counted up to
    /// `now`, running only up to the last sample, and the two disagreed).
    /// `judged`: written by the evidence-based game detection (GameJudge), so the UI can tell
    /// these from rows of the older detection.
    pub fn finish(&mut self, now: u64) -> Option<serde_json::Value> {
        let secs = self.secs_at(now)?;
        let mut s = self.cur.take()?;
        if secs < self.min_secs {
            return None;
        }
        // compared: governor2 gave a verdict for at least the shortest session's share of it
        let compared = s.flag == 0 || (s.samples - s.flag) as u64 * secs >= self.min_secs.max(1) * s.samples as u64 && !s.gov2.is_empty();
        if s.edges_ok && compared && (s.ours.is_empty() || s.gov2.is_empty()) {
            s.disagree += 1; // only one side ever saw a game in this session
        }
        Some(serde_json::json!({"start": s.start, "end": s.start + secs, "secs": secs, "ours": s.ours, "governor2": s.gov2,
            "samples": s.samples, "disagree": s.disagree, "edges": s.edges, "flag": s.flag, "compared": compared, "agree": s.disagree == 0, "judged": true}))
    }
    /// The running session's length at `now`: up to `now` (the sample that ends it), or its last
    /// sample when that is later.
    fn secs_at(&self, now: u64) -> Option<u64> {
        self.cur.as_ref().map(|s| now.max(s.last) - s.start)
    }
    /// A game session is running at `now`: either side has seen a game for `min_secs` or more,
    /// counted as `finish(now)` would store it.
    pub fn running(&self, now: u64) -> bool {
        self.secs_at(now).is_some_and(|secs| secs >= self.min_secs)
    }
}

/// Did both sides agree on a stored session? None: it cannot be compared (governor2 held by its flag). Rows from before
/// the flag was told apart are read again: no name in governor2's log is no verdict, and a name that was one of
/// Paceline's in that session agreed (all three sessions of the evening of 2026-12-23 were judged wrong this way).
pub fn session_agrees(row: &serde_json::Value) -> Option<bool> {
    let agree = row["agree"].as_bool() == Some(true);
    if row["compared"].is_boolean() {
        return row["compared"].as_bool().filter(|c| *c).map(|_| agree);
    }
    if agree || row["source"].as_str() != Some("governor2 log") {
        return Some(agree);
    }
    let names = |k: &str| row[k].as_array().into_iter().flatten().filter_map(|n| n.as_str()).map(String::from).collect::<Vec<_>>();
    let (ours, theirs) = (names("ours"), names("governor2"));
    if theirs.is_empty() {
        return None;
    }
    Some(theirs.iter().any(|t| ours.iter().any(|o| same_exe(o, t))))
}

/// One engine sample of the session comparison: governor2's verdict (its real log's game when
/// `gov2_log` is Some, else the copy of its rule on the same 3D sample) against `games`
/// (detect_games). A game name in governor2's log that `not_game` excludes counts as no game
/// (governor2.ps1 does not know Paceline's desktop app list). Returns the finished session row,
/// with its source, to store.
pub fn session_sample(
    cmp: &mut SessionCompare,
    now: u64,
    per3d: &BTreeMap<u32, f64>,
    exe_of: &dyn Fn(u32) -> Option<String>,
    games: &[u32],
    jobs: &HashSet<u32>,
    gov2_log: Option<&Option<String>>,
) -> Option<serde_json::Value> {
    let g2 = match gov2_log {
        Some(v) => v.clone().filter(|g| !not_game(g)),
        None => governor2_game(per3d, exe_of, jobs).and_then(exe_of),
    };
    let ours: Vec<String> = games.iter().filter_map(|g| exe_of(*g)).collect();
    let row = if gov2_log.is_some() { cmp.sample_log(now, &ours, g2.as_deref()) } else { cmp.sample(now, &ours, g2.as_deref()) };
    row.map(|mut r| {
        r["source"] = serde_json::json!(if gov2_log.is_some() { "governor2 log" } else { "governor2 rule copy" });
        r
    })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CpuSet {
    pub id: u32,
    pub group: u16,
    pub logical: u8,
    pub core: u8,
    pub llc: u8,
    pub numa: u8,
    pub efficiency: u8,
    pub parked: bool,
    pub allocated: bool,
}

/// Parse the GetSystemCpuSetInformation buffer (SYSTEM_CPU_SET_INFORMATION records, Type 0 = CpuSet).
pub fn parse_cpu_sets(buf: &[u8]) -> Vec<CpuSet> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 8 <= buf.len() {
        let size = u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
        let ty = u32::from_le_bytes(buf[off + 4..off + 8].try_into().unwrap());
        if size < 8 || off + size > buf.len() {
            break;
        }
        if ty == 0 && size >= 20 {
            let b = &buf[off..off + size];
            out.push(CpuSet {
                id: u32::from_le_bytes(b[8..12].try_into().unwrap()),
                group: u16::from_le_bytes(b[12..14].try_into().unwrap()),
                logical: b[14],
                core: b[15],
                llc: b[16],
                numa: b[17],
                efficiency: b[18],
                parked: b[19] & 1 != 0,
                allocated: b[19] & 2 != 0,
            });
        }
        off += size;
    }
    out
}

/// Core map of one machine; rules are written as roles and resolved here.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Topology {
    pub sets: Vec<CpuSet>,
}

impl Topology {
    fn max_eff(&self) -> u8 {
        self.sets.iter().map(|s| s.efficiency).max().unwrap_or(0)
    }
    pub fn hybrid(&self) -> bool {
        self.sets.iter().any(|s| s.efficiency != self.max_eff())
    }
    pub fn smt(&self) -> bool {
        let cores: HashSet<(u16, u8)> = self.sets.iter().map(|s| (s.group, s.core)).collect();
        cores.len() < self.sets.len()
    }
    pub fn class_name(&self) -> String {
        let cores: HashSet<(u16, u8)> = self.sets.iter().map(|s| (s.group, s.core)).collect();
        if self.hybrid() {
            let p: HashSet<(u16, u8)> =
                self.sets.iter().filter(|s| s.efficiency == self.max_eff()).map(|s| (s.group, s.core)).collect();
            format!("hybrid-{}p{}e-{}t", p.len(), cores.len() - p.len(), self.sets.len())
        } else {
            format!("uniform-{}c{}t", cores.len(), self.sets.len())
        }
    }
    pub fn resolve(&self, role: &str) -> Result<Vec<u32>, String> {
        let me = self.max_eff();
        let ids = |f: &dyn Fn(&CpuSet) -> bool| self.sets.iter().filter(|s| f(s)).map(|s| s.id).collect::<Vec<u32>>();
        let v = match role {
            "ALL" => ids(&|_| true),
            "PCORE" => ids(&|s| s.efficiency == me),
            "ECORE" => {
                if self.hybrid() {
                    ids(&|s| s.efficiency < me)
                } else {
                    vec![]
                }
            }
            "PCORE_PLUS_ECORE" => {
                let mut p = ids(&|s| s.efficiency == me);
                let e = ids(&|s| s.efficiency < me);
                p.extend(e.iter().take(e.len().div_ceil(2)));
                p
            }
            "NO_SMT_SIBLING" => {
                let mut seen = HashSet::new();
                self.sets.iter().filter(|s| seen.insert((s.group, s.core))).map(|s| s.id).collect()
            }
            "CACHE_CCD" => {
                let llc = self.sets.iter().map(|s| s.llc).min().unwrap_or(0);
                ids(&|s| s.llc == llc)
            }
            other => match other.strip_prefix("LIST:") {
                Some(l) => {
                    let want: Vec<u8> = l.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    ids(&|s| s.group == 0 && want.contains(&s.logical))
                }
                None => return Err(format!("unknown cpu set role '{other}'")),
            },
        };
        if v.is_empty() {
            Err(format!("role '{role}' resolves to no cpu on this machine ({})", self.class_name()))
        } else {
            Ok(v)
        }
    }
}

/// PresentMon CSV, streamed line by line: header first, then one frame per line.
/// Reads `msBetweenPresents` (v1 metrics) or `FrameTime` (v2), case-insensitive.
#[derive(Default)]
pub struct FrameParser {
    col: Option<usize>,
}

impl FrameParser {
    pub fn line(&mut self, l: &str) -> Option<f64> {
        let cells: Vec<&str> = l.trim().split(',').collect();
        match self.col {
            None => {
                self.col = cells.iter().position(|c| {
                    let c = c.trim().to_ascii_lowercase();
                    c == "msbetweenpresents" || c == "frametime"
                });
                None
            }
            Some(i) => cells.get(i).and_then(|c| c.trim().parse::<f64>().ok()).filter(|v| v.is_finite() && *v > 0.0),
        }
    }
}

pub fn parse_presentmon_csv(text: &str) -> Vec<f64> {
    let mut p = FrameParser::default();
    text.lines().filter_map(|l| p.line(l)).collect()
}

/// Frames longer than twice the median.
pub fn stutters(frames: &[f64]) -> usize {
    match crate::util::median(frames) {
        Some(m) => frames.iter().filter(|f| **f > 2.0 * m).count(),
        None => 0,
    }
}

/// Every pid whose parent chain reaches one of `roots`.
pub fn descendants(procs: &[(u32, u32)], roots: &HashSet<u32>) -> HashSet<u32> {
    let mut set: HashSet<u32> = roots.clone();
    loop {
        let before = set.len();
        for (pid, ppid) in procs {
            if *pid != *ppid && set.contains(ppid) && *pid > 4 {
                set.insert(*pid);
            }
        }
        if set.len() == before {
            return set;
        }
    }
}

/// What counts as in front for the game judge: the program in front and what it started, but only itself when it is no
/// game (Explorer, Steam's window, a terminal or a browser started nearly everything, also what draws behind it).
/// `pairs`: real parents only (`real_children`).
pub fn game_front(front: u32, pairs: &[(u32, u32)], exe_of: &dyn Fn(u32) -> Option<String>, overrides: &GameOverrides) -> HashSet<u32> {
    let own = HashSet::from([front]);
    match exe_of(front) {
        Some(e) if !overrides.not_game(&e) => descendants(pairs, &own),
        _ => own,
    }
}

/// `pairs` (pid, parent pid) with every parent that is not the real one taken out (0): Windows reuses process ids, so
/// a dead parent's id can belong to a younger process (governor2 v2.5: without this the owner's own programs counted as
/// our jobs). An unknown start time is no real parent.
pub fn real_children(pairs: &[(u32, u32)], born: &dyn Fn(u32) -> Option<u64>) -> Vec<(u32, u32)> {
    pairs.iter().map(|(p, pp)| (*p, if matches!((born(*pp), born(*p)), (Some(a), Some(b)) if a != 0 && b >= a) { *pp } else { 0 })).collect()
}

#[cfg(windows)]
pub mod live;

#[cfg(test)]
mod undo_tests {
    use super::*;

    /// governor2's verdict is re-run on the same sample and compared per session;
    /// one disagreeing sample marks the whole session as a disagreement.
    #[test]
    fn governor2s_log_is_known_by_any_spelling() {
        let Some(g) = gov2_log_path() else { return };
        let s = g.to_string_lossy().to_uppercase().replace('\\', "/");
        assert!(is_gov2_log(&g) && is_gov2_log(std::path::Path::new(&s)) && !is_gov2_log(&g.with_file_name("holds.log")));
    }

    #[test]
    fn governor2_verdict_and_session_comparison() {
        let names: BTreeMap<u32, &str> = [(1, "game.exe"), (2, "chrome.exe"), (3, "job.exe"), (4, "paceline.exe"), (5, "slow.exe")].into_iter().collect();
        let exe_of = |p: u32| names.get(&p).map(|s| s.to_string());
        let tree: HashSet<u32> = [3].into_iter().collect();
        let s = |v: &[(u32, f64)]| v.iter().copied().collect::<BTreeMap<u32, f64>>();
        assert_eq!(governor2_game(&s(&[(1, 5.0), (2, 40.0), (3, 90.0)]), &exe_of, &tree), Some(1), "browser and our tree never count");
        assert_eq!(governor2_game(&s(&[(5, 2.9)]), &exe_of, &tree), None, "under 3%");
        // governor2 rounds to one decimal (half to even) before -ge 3
        for (v, game) in [(2.94, false), (2.949, false), (2.95, true), (2.96, true), (2.99, true), (3.0, true)] {
            assert_eq!(governor2_game(&s(&[(5, v)]), &exe_of, &tree).is_some(), game, "3D {v}%: governor2 says gaming = {game}");
            assert_eq!(!detect_games(&s(&[(5, v)]), &exe_of, GOV2_GAME_PCT, &tree).is_empty(), game, "3D {v}%: Paceline's own detection must agree");
        }
        // the one difference from governor2.ps1: the copy skips Paceline's own processes and desktop apps
        assert_eq!(governor2_game(&s(&[(4, 9.0)]), &exe_of, &tree), None, "Paceline's own process is never governor2's game");
        // its real log (the lines governor2.ps1 writes, 2026-12-20)
        let log = "21:31:12 SUSPEND 71 procs GAME (flag=False game=PathOfExile gpu3d=8.3% disk0idle=7%) quiet=60s\n01:36:53 SUSPEND disk0 idle 7%: 33336 powershell#11 <=30s\n";
        assert_eq!(governor2_log_state(log), Some(Some("PathOfExile.exe".into())), "a disk SUSPEND is not a GAME line");
        let log = format!("{log}01:32:03 RESUME 80 procs GAME over, staged 131s (disk0 idle 89%, held 9,325s)\n01:37:22 RESUME 16 procs (disk0 idle 72%)\n");
        assert_eq!(governor2_log_state(&log), Some(None));
        assert_eq!(governor2_log_state("01:37:22 RESUME 16 procs (disk0 idle 72%)\n"), None, "no GAME line: the rule copy decides");
        // a pause-flag-only hold names no game; RELEASE start and a governor2 restart end the hold
        assert_eq!(governor2_log_state("22:45:16 SUSPEND 108 procs GAME (flag=True game= gpu3d=0% disk0idle=0%) quiet=60s\n"), Some(None));
        assert_eq!(governor2_log_state("00:06:14 SUSPEND 2 procs GAME (flag=True game=HeroesOfTheStorm_x64 gpu3d=20.8% disk0idle=79%) quiet=60s\n"), Some(Some("HeroesOfTheStorm_x64.exe".into())));
        assert_eq!(governor2_log_state("17:33:06 SUSPEND 86 procs GAME (flag=False game=PathOfExile gpu3d=50.6% disk0idle=0%) quiet=60s\n17:43:42 RELEASE start 96 procs staged, 2 disk tools last (disk0 idle 22%, held 636s)\n"), Some(None));
        assert_eq!(governor2_log_state("21:31:12 SUSPEND 71 procs GAME (flag=False game=PathOfExile gpu3d=8.3% disk0idle=7%) quiet=60s\n22:53:10 governor v2.3 start pid=14832\n"), Some(None), "restart: no GAME over line");
        // session mechanics without the minimum length (MIN_GAME_SESSION_SECS, tested below)
        let mut c = SessionCompare::with_min_secs(0);
        assert!(c.sample(10, &[], None).is_none() && !c.running(10));
        assert!(c.sample(11, &["game.exe".into()], Some("game.exe")).is_none());
        assert!(c.sample(12, &["GAME.EXE".into()], Some("game.exe")).is_none());
        let row = c.sample(13, &[], None).expect("session row");
        assert_eq!((row["agree"].as_bool(), row["samples"].as_u64(), row["secs"].as_u64()), (Some(true), Some(2), Some(2)));
        c.sample(20, &["game.exe".into()], Some("game.exe"));
        c.sample(21, &[], Some("slow.exe"));
        let row = c.finish(22).unwrap();
        assert_eq!((row["agree"].as_bool(), row["disagree"].as_u64()), (Some(false), Some(1)));
    }

    /// governor2's real log lags Paceline (its hold ends a quiet window plus a
    /// staged release after the game exits: 116 s and 131 s in a real log), so with the log as
    /// the source a one-sided sample is an edge, never a disagreement; a different game is.
    /// The evening of 2026-12-23, by its own log lines: governor2 held by the owner's pause flag the whole time.
    #[test]
    fn time_held_by_governor2s_flag_is_no_disagreement() {
        let by_flag = "20:36:15 SUSPEND 2 procs GAME (flag=True game= gpu3d=0% disk0idle=95%) quiet=60s\n";
        let named = "23:02:06 SUSPEND 2 procs GAME (flag=True game=HeroesOfTheStorm_x64 gpu3d=4.8% disk0idle=0%) quiet=60s\n";
        assert!(governor2_by_flag(by_flag) && governor2_by_flag(named));
        assert!(!governor2_by_flag("21:31:12 SUSPEND 71 procs GAME (flag=False game=PathOfExile gpu3d=8.3% disk0idle=7%) quiet=60s\n"));
        assert!(!governor2_by_flag(&format!("{named}00:44:57 RESUME 18 procs GAME over, staged 14s (disk0 idle 91%, held 6,157s)\n")));
        let (poe, hots) = (vec!["PathOfExile.exe".to_string()], vec!["HeroesOfTheStorm_x64.exe".to_string()]);
        for log in [by_flag, named] {
            let mut c = SessionCompare { by_flag: governor2_by_flag(log), ..Default::default() };
            let g = governor2_log_state(log).unwrap();
            for t in 0..6_000 {
                assert!(c.sample_log(t, if t < 3_000 { &hots } else { &poe }, g.as_deref()).is_none());
            }
            let row = c.sample_log(6_000, &[], g.as_deref()).expect("Paceline's own game ended, so the session did, flag or not");
            assert_eq!((row["disagree"].as_u64(), row["compared"].as_bool(), session_agrees(&row)), (Some(0), Some(false), None), "{row}");
            for t in 0..600 {
                assert!(c.sample_log(7_000 + t, &[], g.as_deref()).is_none(), "the flag alone is no session");
            }
            assert!(!c.running(7_600));
        }
        // no flag, two games one after the other: the log still names the first
        let mut c = SessionCompare::default();
        (0..300).for_each(|t| { c.sample_log(t, &hots, Some("HeroesOfTheStorm_x64.exe")); });
        (300..600).for_each(|t| { c.sample_log(t, &poe, Some("HeroesOfTheStorm_x64.exe")); });
        assert_eq!(session_agrees(&c.finish(600).unwrap()), Some(true));
        // and a real disagreement stays one
        let mut c = SessionCompare::default();
        (0..300).for_each(|t| { c.sample_log(t, &poe, Some("Other.exe")); });
        assert_eq!(session_agrees(&c.finish(300).unwrap()), Some(false));
        let mut c = SessionCompare::default();
        (0..300).for_each(|t| { c.sample_log(t, &poe, None); });
        assert_eq!(session_agrees(&c.finish(300).unwrap()), Some(false), "governor2 ran, held nothing and saw no game");
        // part of a session by the flag: the rest is compared
        let mut c = SessionCompare::default();
        (0..300).for_each(|t| { c.sample_log(t, &poe, Some("PathOfExile.exe")); });
        c.by_flag = true;
        (300..600).for_each(|t| { c.sample_log(t, &poe, Some("HeroesOfTheStorm_x64.exe")); });
        assert_eq!(session_agrees(&c.finish(600).unwrap()), Some(true));
        // the rows of that evening, as 0.3.0 stored them
        let old = |ours: &[&str], theirs: &[&str], n: u32| session_agrees(&serde_json::json!({"ours": ours, "governor2": theirs, "disagree": n, "agree": n == 0, "judged": true, "source": "governor2 log"}));
        assert_eq!(old(&["pathofexile.exe"], &[], 1), None);
        assert_eq!(old(&["heroesofthestorm_x64.exe", "pathofexile.exe"], &["heroesofthestorm_x64.exe"], 4120), Some(true));
        assert_eq!(old(&["a.exe"], &["b.exe"], 9), Some(false));
        assert_eq!(session_agrees(&serde_json::json!({"ours": ["a.exe"], "governor2": [], "agree": false})), Some(false), "a row of the rule copy is judged as before");
        assert!(not_game("RecBox.exe"), "the recorder draws 3D and is no game");
    }

    #[test]
    fn governor2_log_lag_is_not_a_disagreement() {
        let g = || vec!["PathOfExile.exe".to_string()];
        let mut c = SessionCompare::default();
        for t in 0..3 { c.sample_log(t, &g(), None); } // Paceline first, governor2 polls later
        for t in 3..363 { c.sample_log(t, &g(), Some("PathOfExile.exe")); }
        for t in 363..388 { c.sample_log(t, &[], Some("PathOfExile.exe")); } // quiet window + staged release
        let row = c.sample_log(388, &[], None).expect("row");
        assert_eq!((row["agree"].as_bool(), row["disagree"].as_u64(), row["edges"].as_u64()), (Some(true), Some(0), Some(28)), "{row}");
        // the rule copy keeps the strict per-sample check
        let mut c = SessionCompare::with_min_secs(0);
        c.sample(0, &g(), Some("PathOfExile.exe"));
        c.sample(1, &[], Some("PathOfExile.exe"));
        assert_eq!(c.finish(2).unwrap()["agree"].as_bool(), Some(false));
        // a different game is a disagreement; a session only one side ever saw is one
        let mut c = SessionCompare::with_min_secs(0);
        c.sample_log(0, &g(), Some("Other.exe"));
        assert_eq!(c.finish(1).unwrap()["disagree"].as_u64(), Some(1));
        let mut c = SessionCompare::with_min_secs(0);
        for t in 0..50 { c.sample_log(t, &[], Some("PathOfExile.exe")); }
        assert_eq!(c.finish(50).unwrap()["agree"].as_bool(), Some(false), "governor2 held for a game Paceline never saw");
    }

    /// Replays a sample stream through the engine's own path (engine.rs: detect_games at the
    /// configured threshold, then session_sample with the rule copy) and returns the stored rows.
    /// One sample = (time, [(exe, 3D %)]); each exe gets one pid. The engine stops one second
    /// after the last sample (SessionCompare::finish).
    fn replay(cmp: &mut SessionCompare, samples: &[(u64, Vec<(String, f64)>)]) -> Vec<serde_json::Value> {
        let mut rows = replay_open(cmp, samples);
        rows.extend(cmp.finish(samples.last().map(|s| s.0 + 1).unwrap_or(0)));
        rows
    }
    /// `replay` without the engine stop: the session stays open.
    fn replay_open(cmp: &mut SessionCompare, samples: &[(u64, Vec<(String, f64)>)]) -> Vec<serde_json::Value> {
        let threshold = crate::config::Config::default().hold.gpu_3d_pct;
        let mut pids: BTreeMap<String, u32> = BTreeMap::new();
        let mut rows = Vec::new();
        for (t, procs) in samples {
            for (e, _) in procs {
                let n = pids.len() as u32;
                pids.entry(e.clone()).or_insert(1000 + n);
            }
            let names: BTreeMap<u32, String> = pids.iter().map(|(e, p)| (*p, e.clone())).collect();
            let exe_of = |p: u32| names.get(&p).cloned();
            let per3d: BTreeMap<u32, f64> = procs.iter().map(|(e, v)| (pids[e], *v)).collect();
            let games = detect_games(&per3d, &exe_of, threshold, &HashSet::new());
            rows.extend(session_sample(cmp, *t, &per3d, &exe_of, &games, &HashSet::new(), None));
        }
        rows
    }

    /// The 61 session rows the laptop (i7-12800H, Intel iGPU) stored on 2026-12-21, copied from
    /// its data\store\sessions-2026-12-21.jsonl, as samples: every second from `start` to `end`
    /// each named exe at 10% 3D (over the 3% threshold, as it was), then one sample with none.
    /// `rename` maps each exe name (to test the minimum length on its own).
    fn laptop_samples(rename: &dyn Fn(&str) -> String) -> (Vec<serde_json::Value>, Vec<(u64, Vec<(String, f64)>)>) {
        let rows: Vec<serde_json::Value> = include_str!("../tests/fixtures/laptop-sessions-false.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let mut samples = Vec::new();
        for r in &rows {
            let (start, end) = (r["start"].as_u64().unwrap(), r["end"].as_u64().unwrap());
            let names: Vec<(String, f64)> = r["ours"].as_array().unwrap().iter().map(|n| (rename(n.as_str().unwrap()), 10.0)).collect();
            for t in start..end {
                samples.push((t, names.clone()));
            }
            samples.push((end, vec![]));
        }
        (rows, samples)
    }

    /// No game was played there: the 61 stored
    /// laptop rows (telegram.exe 49, pacelineapp.exe 10, both 1, fancurveapp.exe 1; 1 to 58 s
    /// each, most under 9 s) replay to 0 game sessions. Each half of the fix drops all 61 on its own.
    #[test]
    fn laptop_desktop_apps_replay_to_zero_game_sessions() {
        let (rows, samples) = laptop_samples(&|n| n.to_string());
        assert_eq!(rows.len(), 61);
        assert!(rows.iter().all(|r| r["source"] == "governor2 rule copy" && r["agree"] == true && (1..=58).contains(&session_secs(r))), "the stored laptop rows");
        assert_eq!(rows.iter().map(session_secs).max(), Some(58), "the longest false run: telegram.exe, 58 s");
        // the replay is faithful: under the old rule (any name, no minimum) it stores the same 61 rows
        let mut old = SessionCompare::with_min_secs(0);
        let got = replay(&mut old, &laptop_samples(&|_| "someapp.exe".to_string()).1);
        let span = |v: &[serde_json::Value]| v.iter().map(|r| (r["start"].as_u64(), r["end"].as_u64(), r["secs"].as_u64())).collect::<Vec<_>>();
        assert_eq!(span(&got), span(&rows), "the replay rebuilds every stored row");
        // the fix: 0 game sessions
        assert_eq!(replay(&mut SessionCompare::default(), &samples).len(), 0, "61 laptop rows: 0 game sessions");
        // desktop apps alone: none of telegram, pacelineapp, fancurveapp is a game, at any length
        assert_eq!(replay(&mut SessionCompare::with_min_secs(0), &samples).len(), 0, "desktop apps are never games");
        for n in ["telegram.exe", "pacelineapp.exe", "PacelineApp.exe", "paceline-engine.exe", "paceline-fans.exe", "fancurveapp.exe", "Slack.exe", "ms-teams.exe", "Teams.exe", "explorer.exe", "claude.exe", "WindowsTerminal.exe", "pwsh.exe", "Code.exe", "notepad++.exe", "opera.exe", "Discord.exe"] {
            assert!(not_game(n), "{n} is never a game");
        }
        // the minimum alone: an unknown app's 1 to 58 s of 3D is not a session
        let unknown = laptop_samples(&|_| "someapp.exe".to_string()).1;
        assert_eq!(replay(&mut SessionCompare::default(), &unknown).len(), 0, "shorter than {MIN_GAME_SESSION_SECS} s: not a session");
        // and the health report counts none of the stored rows
        assert!(rows.iter().all(|r| !is_game_session(r)));
    }

    /// A fullscreen game in front for 5 minutes (PathOfExile_x64.exe at 18 to 55% 3D, every
    /// second), with Telegram, Paceline's own window, the fan app and dwm drawing 3 to 6% around
    /// it before, during and after: exactly 1 game session, that game, agreeing with governor2.
    #[test]
    fn fullscreen_game_fixture_is_one_session() {
        let lines: Vec<serde_json::Value> = include_str!("../tests/fixtures/game-fullscreen.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let samples: Vec<(u64, Vec<(String, f64)>)> = lines
            .iter()
            .map(|l| (l["t"].as_u64().unwrap(), l["gpu3d"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect()))
            .collect();
        let game_secs = lines.iter().filter(|l| l["fg"] == "PathOfExile_x64.exe").count() as u64;
        assert_eq!(game_secs, 300);
        let mut c = SessionCompare::default();
        let rows = replay(&mut c, &samples);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let r = &rows[0];
        assert_eq!(r["ours"], serde_json::json!(["pathofexile_x64.exe"]));
        assert_eq!(r["governor2"], serde_json::json!(["pathofexile_x64.exe"]));
        assert_eq!((r["agree"].as_bool(), r["secs"].as_u64(), r["start"].as_u64()), (Some(true), Some(game_secs), lines.iter().find(|l| l["fg"] == "PathOfExile_x64.exe").and_then(|l| l["t"].as_u64())));
        assert_eq!(r["source"], "governor2 rule copy");
        assert!(is_game_session(r));
        // the status flag (game_session): a game session runs once the game has lasted the minimum
        let mut c = SessionCompare::default();
        assert!(replay_open(&mut c, &samples[..30 + MIN_GAME_SESSION_SECS as usize]).is_empty());
        assert!(!c.running(samples[29 + MIN_GAME_SESSION_SECS as usize].0), "1 s short of the minimum: not a session yet");
        replay_open(&mut c, &samples[30 + MIN_GAME_SESSION_SECS as usize..31 + MIN_GAME_SESSION_SECS as usize]);
        assert!(c.running(samples[30 + MIN_GAME_SESSION_SECS as usize].0), "at the minimum: a game session");
    }

    /// A game run shorter than the minimum is never stored, from the sample path or at engine
    /// stop; governor2's log naming a desktop app is no game.
    #[test]
    fn short_runs_and_desktop_apps_in_governor2_log_are_not_sessions() {
        let m = MIN_GAME_SESSION_SECS;
        let g = || vec!["game.exe".to_string()];
        let mut c = SessionCompare::default();
        for t in 0..m - 1 { assert!(c.sample(t, &g(), Some("game.exe")).is_none()); }
        assert!(!c.running(m - 2));
        // running(now) and finish(now) count the same length (gate note: they disagreed by a sample)
        assert_eq!(c.running(m - 1), c.clone().finish(m - 1).is_some(), "running and finish agree at m - 1");
        assert!(c.running(m) && c.clone().finish(m).is_some(), "at the minimum both say a session");
        assert!(c.sample(m - 1, &[], None).is_none(), "1 s short: not stored");
        let s = 1000;
        for t in s..s + m - 1 { c.sample(t, &g(), Some("game.exe")); }
        assert!(c.finish(s + m - 1).is_none(), "engine stop 1 s short: not stored");
        let s = 2000;
        for t in s..s + m { c.sample(t, &g(), Some("game.exe")); }
        assert_eq!(c.sample(s + m, &[], None).map(|r| r["secs"].as_u64()), Some(Some(m)), "the minimum: a session");
        let s = 3000;
        for t in s..=s + m { c.sample(t, &g(), Some("game.exe")); }
        assert!(c.running(s + m));
        assert_eq!(c.finish(s + m + 1).map(|r| r["secs"].as_u64()), Some(Some(m + 1)), "engine stop after the minimum: stored");
        // governor2's real log holding for Telegram (governor2.ps1 counts it): no game here
        let mut c = SessionCompare::with_min_secs(0);
        let none = BTreeMap::new();
        let log = Some(Some("Telegram.exe".to_string()));
        for t in 0..120 {
            assert!(session_sample(&mut c, t, &none, &|_| None, &[], &HashSet::new(), log.as_ref()).is_none());
        }
        assert!(c.finish(120).is_none(), "a desktop app in governor2's log is no game session");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: u32, logical: u8, core: u8, llc: u8, eff: u8) -> Vec<u8> {
        let mut b = vec![0u8; 32];
        b[0..4].copy_from_slice(&32u32.to_le_bytes());
        b[8..12].copy_from_slice(&id.to_le_bytes());
        b[14] = logical;
        b[15] = core;
        b[16] = llc;
        b[18] = eff;
        b[19] = 0b10;
        b
    }

    #[test]
    fn gpu_instances_and_game_detection() {
        assert_eq!(parse_gpu_instance("pid_1234_luid_0x00000000_0x0000D1B2_phys_0_eng_0_engtype_3D"), Some((1234, true)));
        // two cards, as a laptop lists them
        let card = |luid, vendor, name: &str, vram| GpuCard { luid, vendor, name: name.into(), vram };
        let all = vec![card(0x13d3e, 0x1414, "Microsoft Basic Render Driver", 0), card(0x132de, 0x8086, "Intel(R) Iris(R) Xe Graphics", 128 << 20), card(0x13dda, 0x10de, "NVIDIA GeForce RTX 3060 Laptop GPU", 6 << 30)];
        let two = two_cards(all.clone()).unwrap();
        assert_eq!(two.each_ref().map(GpuCard::short), ["NVIDIA GeForce RTX 3060", "Intel Iris Xe"]);
        assert_eq!(card_labels(&two), ["NVIDIA", "Intel"]);
        assert_eq!(two_cards(all[..2].to_vec()), None, "one card and the software renderer");
        let amd = two_cards(vec![card(1, 0x1002, "AMD Radeon(TM) Graphics", 1), card(2, 0x1002, "AMD Radeon RX 7800 XT", 9)]).unwrap();
        assert_eq!((card_labels(&amd), amd[1].short()), (["GPU 1", "GPU 2"], "AMD Radeon Graphics".into()));
        let use3d = [("pid_4_luid_0x00000000_0x00013DDA_phys_0_eng_0_engtype_3D".to_string(), 1.5), ("pid_5_luid_0x00000000_0x000132DE_phys_0_eng_0_engtype_3D".to_string(), 9.0),
            ("pid_6_luid_0x00000000_0x000132DE_phys_0_eng_0_engtype_3D".to_string(), 95.0), ("pid_5_luid_0x00000000_0x00013DDA_phys_0_eng_2_engtype_VideoDecode".to_string(), 50.0)];
        assert_eq!(two.each_ref().map(|c| card_3d(&use3d, c.luid)), [1.5, 100.0], "3D only, each card its own, never over 100");
        for idle in [&use3d[1..3], &[("pid_4_luid_0x00000000_0x00013DDA_phys_0_eng_0_engtype_3D".to_string(), 0.0)], &[]] {
            assert_eq!(format!("{:.0}% {:.0}%", card_3d(idle, two[0].luid), load_sum(sum_3d(&[]).into_values())), "0% 0%", "an idle or sleeping card is never -0%");
        }
        assert_eq!((gpu_luid("pid_4_luid_0x00000001_0x00000002_phys_0"), gpu_luid("pid_4")), (Some(0x1_0000_0002), None));
        assert_eq!(parse_gpu_instance("pid_99_luid_0x0_0x1_phys_0_eng_3_engtype_VideoDecode"), Some((99, false)));
        assert_eq!(parse_gpu_instance("_Total"), None);
        let s = vec![
            ("pid_10_luid_0_0_phys_0_eng_0_engtype_3D".to_string(), 2.0),
            ("pid_10_luid_0_0_phys_0_eng_1_engtype_3D".to_string(), 1.5),
            ("pid_20_luid_0_0_phys_0_eng_0_engtype_3D".to_string(), 40.0),
            ("pid_30_luid_0_0_phys_0_eng_0_engtype_Copy".to_string(), 90.0),
            ("pid_40_luid_0_0_phys_0_eng_0_engtype_3D".to_string(), 2.9),
        ];
        let m = sum_3d(&s);
        assert_eq!(m.get(&10), Some(&3.5));
        let exe = |p: u32| Some(if p == 20 { "dwm.exe".to_string() } else { format!("g{p}.exe") });
        assert_eq!(detect_games(&m, &exe, 3.0, &HashSet::new()), vec![10]);
    }

    /// Python on the GPU is never a game (governor2 v2.4: python[0-9.]*,
    /// pythonw[0-9.]*, py, llama-server, ollama, ollama_llama_server), at any 3D share, for
    /// any length, fullscreen or not; a game name like "pyramid.exe" still can be one.
    #[test]
    fn a_one_sample_3d_dip_keeps_one_game_session() {
        // gate note: a 1-sample 3D dip split a game into fragments under 120 s; the judge's dip
        // tolerance keeps the game through it, so the session comparison sees one session
        let exe = |p: u32| Some(if p == 1 { "game.exe" } else { "x.exe" }.to_string());
        let fg: HashSet<u32> = [1u32].into_iter().collect();
        let (mut j, mut c) = (GameJudge::default(), SessionCompare::default());
        let mut rows = vec![];
        for t in 0..400u64 {
            let busy = t % 90 != 45; // one sample with no 3D every 90 s
            let m: BTreeMap<u32, f64> = if busy { [(1u32, 40.0)].into_iter().collect() } else { BTreeMap::new() };
            let g: Vec<String> = j
                .sample(t, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &HashSet::new(), fg_tree: &fg, fullscreen: true, known: &|_| false, overrides: &GameOverrides::default(), running: &[1] })
                .into_iter()
                .filter_map(|x| exe(x.0))
                .collect();
            rows.extend(c.sample(t, &g, None));
        }
        rows.extend(c.finish(400));
        assert_eq!(rows.len(), 1, "one session, no fragments: {rows:?}");
        assert!(session_secs(&rows[0]) >= 390);
    }
    #[test]
    fn governor2_hand_over_never_both_never_neither() {
        let hold = "17:33:06 SUSPEND 86 procs GAME (flag=False game=PathOfExile gpu3d=50.6% disk0idle=0%) quiet=60s\n";
        assert!(governor2_holding(hold));
        assert!(governor2_holding("09:00:00 SUSPEND 12 procs GAME (flag=True game= gpu3d=0%) quiet=60s\n"), "the pause flag holds too");
        assert!(!governor2_holding(&format!("{hold}17:43:42 RELEASE start 96 procs staged\n")));
        assert!(!governor2_holding(&format!("{hold}01:32:03 RESUME 80 procs GAME over, staged 131s\n")));
        assert!(!governor2_holding(&format!("{hold}22:53:10 governor v2.4 start pid=14832\n")), "a restart starts with no hold");
        assert!(!governor2_holding(""));
        // rt gate blocker 3: the light disk hold is not a hold of the job tree, before or during a game
        let light = "17:40:01 governor v2.4 start pid=1\n17:41:10 SUSPEND disk0 idle 9%: 4242 cp <=30s, 5151 git <=30s\n";
        assert!(!governor2_holding(light), "a light disk SUSPEND holds no jobs");
        assert!(!governor2_holding("17:41:10 SUSPEND disk0 idle 9%: 4242 cp <=30s\n17:41:40 RESUME 1 procs (disk0 idle 72%)\n"));
        assert!(governor2_holding(&format!("{hold}17:41:10 SUSPEND disk0 idle 9%: 4242 cp <=30s\n")), "a disk line inside a game hold keeps it");
        assert!(governor2_holding(&format!("{hold}17:41:40 RESUME 16 procs (disk0 idle 72%)\n")), "a light RESUME does not end the game hold");
        // governor2.ps1:71 holds the whole tree again during a staged release
        let again = format!("{hold}17:43:42 RELEASE start 96 procs staged, 2 disk tools last (disk0 idle 22%, held 636s)\n17:43:50 SUSPEND 96 procs GAME again during staged release (flag=False game=PathOfExile gpu3d=92.9% disk0idle=0%)\n");
        assert!(governor2_holding(&again), "GAME again during staged release holds");
        assert_eq!(governor2_log_state(&again), Some(Some("PathOfExile.exe".into())));
        assert!(!paceline_holds(true, true, governor2_holding(&again)), "never both");
        assert!(!governor2_holding(&format!("{hold}18:00:00 governor stop\n")), "governor stop resumes everything");
        // harness h1: governor2 writes "HH:mm:ss <text>"; a line without the time is not its line
        assert_eq!(governor2_line_kind("SUSPEND 4 procs GAME (flag=False game=X gpu3d=9%) quiet=60s"), Gov2Line::Other);
        assert_eq!(governor2_line_kind("12:00:00 note: SUSPEND 3 procs GAME (x)"), Gov2Line::Other);
        assert_eq!(governor2_line_kind("12:00:00 RESUME x procs GAME over"), Gov2Line::Other);
        assert!(!governor2_holding("SUSPEND 4 procs GAME (flag=False game=X gpu3d=9%) quiet=60s\n"));
        // a light line naming processes with game words never starts or ends the game hold
        assert!(!governor2_holding("17:41:10 SUSPEND disk0 idle 9%: 4242 x procs GAME (y <=30s\n"));
        assert!(governor2_holding(&format!("{hold}17:41:10 SUSPEND disk0 idle 9%: 4242 a GAME over b <=30s\n")));
        assert!(governor2_holding(&format!("{hold}17:41:10 SUSPEND disk0 idle 9%: 4242 RELEASE start <=30s\n")));
        assert!(paceline_holds(true, true, governor2_holding(light)), "Paceline keeps its hold while governor2 holds only disk tools");
        // every case where some side wants a hold: exactly one side holds
        for (pw, alive, gh) in [(true, true, true), (true, true, false), (true, false, true), (true, false, false), (false, true, true)] {
            let g2 = alive && gh;
            let p = paceline_holds(pw, alive, gh);
            assert!(!(p && g2), "never both: {pw} {alive} {gh}");
            assert!(p || g2, "never neither: {pw} {alive} {gh}");
        }
        assert!(!paceline_holds(false, false, false), "no game: nobody holds");
        // a game starts at t=2, between two 5 s bus reads, and governor2 holds at
        // once; the engine's loop: bus read every 5 s, then the hold step (fresh read when about
        // to suspend). Paceline never suspends what governor2 holds; with only the 5 s read (the
        // old loop) both held from t=2 to t=4.
        let at_start = |fresh: bool, gov2_runs: bool| {
            let (mut gov, mut held, mut both, mut reads) = (Gov2Seen::default(), false, 0, 0);
            for t in 0..12u64 {
                let log = if t >= 2 && gov2_runs { hold } else { "" };
                let wants = t >= 2;
                if t % 5 == 0 {
                    gov = Gov2Seen::read(t, Some(log), || gov2_runs);
                }
                if fresh && gov.fresh_before_hold(t, wants && !held, || Gov2Seen::read(t, Some(log), || gov2_runs)) {
                    reads += 1;
                }
                held = paceline_holds(wants, gov.alive, gov.holding);
                let g2_now = governor2_holding(log) && gov2_runs;
                both += (held && g2_now) as u32;
                assert!(!wants || held || g2_now, "never neither at t={t}");
            }
            (both, reads)
        };
        assert_eq!(at_start(true, true), (0, 1), "fresh read before the hold: never both, one extra read");
        assert_eq!(at_start(false, true).0, 3, "the old 5 s read: both held at t=2, 3, 4");
        // governor2 not running: Paceline holds from the first game sample, read once more per hold
        assert_eq!(at_start(true, false), (0, 1));
    }
    /// governor2 runs: the disk is its job, and what its light hold may still pause is known by pid; stopped, dead or
    /// not there: Paceline's own holds act.
    #[test]
    fn governor2_beside_the_disk_and_memory_holds() {
        let read = |t: &str, alive: bool| Gov2Light::read(Some(t), || alive);
        let l1 = "08:42:10 SUSPEND disk0 idle 0%: 41648 node#61 <=30s, 38940 node#56 <=30s\n";
        let g = read(l1, true);
        assert!(g.running && g.light == [41648, 38940].into_iter().collect(), "{g:?}");
        let part = read(&format!("{l1}08:42:40 RESUME 1 procs (disk0 idle 4%, held 30s, 1 still held)\n"), true);
        assert_eq!(part.light.len(), 2, "one is still held and the line does not say which");
        assert!(read(&format!("{l1}08:42:46 RESUME 2 procs (disk0 idle 92%, held 36s, 0 still held)\r\n"), true).light.is_empty());
        assert!(read(&format!("{l1}08:43:00 SUSPEND 9 procs GAME (flag=True game= gpu3d=0%) quiet=60s\n"), true).light.is_empty());
        assert_eq!(read(&format!("{l1}08:43:00 governor stop\n"), true), Gov2Light::default());
        assert!(read("08:43:00 governor stop\n08:44:00 governor v2.6 start pid=9\n", true).running);
        assert_eq!(read(l1, false), Gov2Light::default(), "its process is gone");
        assert_eq!(Gov2Light::read(None, || true), Gov2Light::default());
        assert!(!read("", true).running);
        // its staged release: any job may still be paused by it until the last batch went
        let rel = "08:43:00 SUSPEND 9 procs GAME (flag=True game= gpu3d=0%) quiet=60s\n08:50:00 RELEASE start 9 procs staged, 0 disk tools last (disk0 idle 60%, held 420s)\n";
        assert!(read(rel, true).may_hold(7) && !read(rel, false).may_hold(7));
        assert!(!read(&rel[..rel.find("08:50").unwrap()], true).releasing, "its hold itself is Gov2Seen's");
        for end in ["08:50:20 RESUME 9 procs GAME over, staged 20s (disk0 idle 60%, held 420s)", "08:50:05 SUSPEND 9 procs GAME again during staged release (flag=True)", "08:50:05 governor v2.6 start pid=9", "08:50:05 governor stop"] {
            assert!(!read(&format!("{rel}{end}\n"), true).may_hold(7), "{end}");
        }
        assert!(read(l1, true).may_hold(41648) && !read(l1, true).may_hold(7));
    }
    /// A parent id Windows gave to a younger process is no parent; an unknown start is none either.
    #[test]
    fn a_reused_parent_id_makes_no_job() {
        let born = |p: u32| [(10, 500u64), (11, 600), (12, 400), (13, 700)].iter().find(|x| x.0 == p).map(|x| x.1);
        let pairs = real_children(&[(10, 1), (11, 10), (12, 10), (13, 14), (15, 10)], &born);
        assert_eq!(pairs, vec![(10, 0), (11, 10), (12, 0), (13, 0), (15, 0)]);
        assert_eq!(descendants(&pairs, &[10].into_iter().collect()), [10, 11].into_iter().collect());
    }
    #[test]
    fn session_secs_reads_float_seconds() {
        assert_eq!(session_secs(&serde_json::json!({"secs": 125.5})), 125);
        assert_eq!(session_secs(&serde_json::json!({"start": 10.5, "end": 140.0})), 129);
        assert_eq!(session_secs(&serde_json::json!({"start": 200, "end": 100})), 0);
        assert!(is_game_session(&serde_json::json!({"secs": 120.0})));
    }
    #[test]
    fn python_and_our_gpu_jobs_are_never_games() {
        let names = ["python.exe", "python3.exe", "python3.12.exe", "PYTHONW.EXE", "pythonw3.11.exe", "py.exe", "llama-server.exe", "ollama.exe", "ollama_llama_server.exe", "pyramid.exe"];
        for n in &names[..9] {
            assert!(not_game(n), "{n}");
            assert_eq!(not_game_why(n), Some("one of our jobs"), "{n}");
        }
        assert!(!not_game("pyramid.exe") && !not_game("pythonista_game.exe") && !not_game("python_game.exe"));
        // rt gate S1: the py launcher's bitness names are python too
        for n in ["python3-64.exe", "python3.13-64.exe", "python3.14-64.exe", "pythonw3-64.exe", "pythonw3.13-64.exe", "pythonw3.14-64.exe", "python3.12-32.exe"] {
            assert_eq!(not_game_why(n), Some("one of our jobs"), "{n}");
        }
        let m: BTreeMap<u32, f64> = (0..names.len() as u32).map(|i| (10 + i, 95.0)).collect();
        let exe = |p: u32| names.get((p - 10) as usize).map(|s| s.to_string());
        let fg: HashSet<u32> = m.keys().copied().collect();
        let mut j = GameJudge::default();
        let ov = GameOverrides::default();
        let mut last = vec![];
        for t in 0..600u64 {
            let running: Vec<u32> = m.keys().copied().collect();
            last = j.sample(t, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &HashSet::new(), fg_tree: &fg, fullscreen: true, known: &|_| false, overrides: &ov, running: &running });
        }
        assert_eq!(last.iter().map(|x| x.0).collect::<Vec<_>>(), vec![19], "only pyramid.exe: {last:?}");
    }

    /// The games list: "Never a game" wins over every evidence, "Always a game" makes a running
    /// process a game with no 3D at all, Paceline's own processes stay out whatever the list says.
    /// 3D alone needs SUSTAIN_SECS; fullscreen in front or a known game is a game at once; a dip
    /// shorter than DIP_SECS keeps it.
    #[test]
    fn games_list_overrides_and_evidence() {
        let exe = |p: u32| Some(match p { 1 => "game.exe", 2 => "telegram.exe", 3 => "mytool.exe", 4 => "PacelineApp.exe", 5 => "other.exe", _ => "x.exe" }.to_string());
        let run = |j: &mut GameJudge, t: u64, m: &BTreeMap<u32, f64>, fs: bool, fg: &[u32], known: &dyn Fn(&str) -> bool, ov: &GameOverrides| {
            let fgs: HashSet<u32> = fg.iter().copied().collect();
            j.sample(t, &GameInputs { per3d: m, exe_of: &exe, threshold: 3.0, jobs: &HashSet::new(), fg_tree: &fgs, fullscreen: fs, known, overrides: ov, running: &[1, 2, 3, 4, 5] })
                .into_iter()
                .map(|x| x.0)
                .collect::<Vec<_>>()
        };
        let none = GameOverrides::default();
        let m: BTreeMap<u32, f64> = [(1u32, 20.0), (5, 20.0)].into_iter().collect();
        // 3D alone: not yet a game, then one after SUSTAIN_SECS
        let mut j = GameJudge::default();
        for t in 0..SUSTAIN_SECS {
            assert!(run(&mut j, t, &m, false, &[1, 5], &|_| false, &none).is_empty(), "{t} s of 3D alone is no game yet");
        }
        assert_eq!(run(&mut j, SUSTAIN_SECS, &m, false, &[1, 5], &|_| false, &none), vec![1, 5]);
        // a dip under DIP_SECS keeps it; a longer gap ends it
        let empty = BTreeMap::new();
        assert_eq!(run(&mut j, SUSTAIN_SECS + DIP_SECS, &empty, false, &[], &|_| false, &none), vec![1, 5]);
        assert_eq!(run(&mut j, SUSTAIN_SECS + DIP_SECS + 1, &m, false, &[], &|_| false, &none), vec![1, 5], "back after the dip: the same game");
        assert!(run(&mut j, SUSTAIN_SECS + 2 * DIP_SECS + 2, &empty, false, &[], &|_| false, &none).is_empty());
        // drawing behind the app you use, for as long as it likes: no game (Cloudflare WARP on the laptop, 2026-12-24)
        let mut j = GameJudge::default();
        for t in 0..3600 {
            assert!(run(&mut j, t, &m, false, &[2], &|_| false, &none).is_empty(), "{t} s of 3D in the background");
        }
        // looked at for a moment now and then: still none; used for a minute, with a short look elsewhere: a game
        for t in 3600..5400 {
            assert!(run(&mut j, t, &m, false, if t % 60 < 20 { &[1] } else { &[2] }, &|_| false, &none).is_empty(), "{t} s, 20 s a minute in front");
        }
        for t in 5400..5460 {
            assert!(run(&mut j, t, &m, false, if (5420..5430).contains(&t) { &[2] } else { &[5] }, &|_| false, &none).is_empty());
        }
        assert_eq!(run(&mut j, 5460, &m, false, &[5], &|_| false, &none), vec![5]);
        assert_eq!(run(&mut j, 5461, &m, false, &[2], &|_| false, &none), vec![5], "a game in the background stays one");
        // marked "Never a game" while it runs: none at once
        assert!(run(&mut j, 5462, &m, false, &[2], &|_| false, &GameOverrides { always: vec![], never: vec!["other.exe".into()] }).is_empty());
        // fullscreen in front: at once (only the one in front)
        let mut j = GameJudge::default();
        assert_eq!(run(&mut j, 0, &m, true, &[1], &|_| false, &none), vec![1]);
        // a known game: at once
        let mut j = GameJudge::default();
        assert_eq!(run(&mut j, 0, &m, false, &[], &|e| e == "other.exe", &none), vec![5]);
        // Never a game beats fullscreen and known
        let never = GameOverrides { always: vec![], never: vec!["GAME".into()] };
        let mut j = GameJudge::default();
        assert!(run(&mut j, 0, &m, true, &[1], &|_| true, &never).iter().all(|p| *p != 1));
        // Always a game: running is enough (mytool.exe has no 3D); never Paceline itself
        let always = GameOverrides { always: vec!["mytool".into(), "PacelineApp.exe".into(), "telegram.exe".into()], never: vec![] };
        let mut j = GameJudge::default();
        assert_eq!(run(&mut j, 0, &empty, false, &[], &|_| false, &always), vec![2, 3], "telegram (the games list wins over the desktop list) and mytool; never PacelineApp");
    }

    #[test]
    fn governor2_is_found_two_folders_down() {
        let d = crate::util::test_dir("gov2-dirs");
        assert!(gov2_dirs_under(&[d.clone(), d.join("no-such-drive")]).is_empty());
        let (a, b) = (d.join("jobs").join("one").join("programs"), d.join("work").join("two").join("programs"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("governor.log"), "").unwrap();
        // the script alone: governor2 has not written its log yet
        std::fs::create_dir_all(b.join("tools")).unwrap();
        std::fs::write(gov2_script(&b), "").unwrap();
        std::fs::create_dir_all(d.join("work").join("other").join("programs")).unwrap();
        let mut got = gov2_dirs_under(&[d.join("no-such-drive"), d.clone()]);
        got.sort();
        assert_eq!(got, vec![a.clone(), b.clone()]);
        let log = || newest(got.iter().map(|p| p.join("governor.log")));
        assert_eq!(log(), Some(a.join("governor.log")));
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(b.join("governor.log"), "").unwrap();
        assert_eq!(log(), Some(b.join("governor.log")), "a log that starts later is read with no new listing");
        std::fs::remove_file(b.join("governor.log")).unwrap();
        assert_eq!(log(), Some(a.join("governor.log")));
    }
    #[test]
    fn governor2s_job_patterns_are_read_from_its_script() {
        let s = "# x\r\n$skip = 'a'\r\n$root = 'build[0-9]*\\.sh|D:[\\/]Apps[\\/][^ \"]*run'\r\n";
        assert_eq!(governor2_root_of(s).as_deref(), Some(r#"build[0-9]*\.sh|D:[\/]Apps[\/][^ "]*run"#));
        for none in ["", "$rootdir = 'x'", "$root = ''", "$root = $x"] {
            assert_eq!(governor2_root_of(none), None, "{none}");
        }
    }
    /// The hold follows the games list: a fullscreen game marked "Never a game" holds nothing; an app marked
    /// "Always a game" holds our jobs while it runs, with no 3D at all; python at 90% 3D never.
    #[test]
    fn hold_honours_the_games_list() {
        let exe = |p: u32| Some(match p { 1 => "game.exe", 2 => "python.exe", 3 => "emulator.exe", _ => "x.exe" }.to_string());
        let hold_for = |ov: &GameOverrides, m: &BTreeMap<u32, f64>, running: &[u32]| {
            let (mut j, mut h) = (GameJudge::default(), crate::governor::Hold::default());
            let fg: HashSet<u32> = [1u32, 2].into_iter().collect();
            for t in 0..120u64 {
                let g: Vec<u32> = j.sample(t, &GameInputs { per3d: m, exe_of: &exe, threshold: 3.0, jobs: &HashSet::new(), fg_tree: &fg, fullscreen: true, known: &|_| false, overrides: ov, running }).into_iter().map(|x| x.0).collect();
                h.update(g, |_| true, true, t);
            }
            h.holding
        };
        let m: BTreeMap<u32, f64> = [(1u32, 40.0), (2, 90.0)].into_iter().collect();
        assert!(hold_for(&GameOverrides::default(), &m, &[1, 2]), "a fullscreen game holds");
        assert!(!hold_for(&GameOverrides { always: vec![], never: vec!["game.exe".into()] }, &m, &[1, 2]), "Never a game: no hold");
        let py: BTreeMap<u32, f64> = [(2u32, 90.0)].into_iter().collect();
        assert!(!hold_for(&GameOverrides::default(), &py, &[2]), "python on the GPU never holds");
        assert!(hold_for(&GameOverrides { always: vec!["emulator.exe".into()], never: vec![] }, &BTreeMap::new(), &[3]), "Always a game holds while it runs");
    }

    #[test]
    fn governor2_not_game_set_is_never_a_game() {
        let names = [
            "chrome.exe", "Discord.exe", "Code.exe", "SystemSettings.exe", "llama-server.exe", "Code - Insiders.exe", "steamwebhelper.exe",
            "node.exe", "msedge.exe", "WindowsTerminal.exe", "Widgets.exe", "Battle.net.exe", "Agent.exe", "powershell.exe", "System", "Idle",
            "CLAUDE.EXE", "remoting_desktop.exe", "HeroesOfTheStorm_x64.exe", "opera.exe",
        ];
        let m: BTreeMap<u32, f64> = (0..names.len() as u32).map(|i| (100 + i, 5.0)).collect();
        let exe = |p: u32| names.get((p - 100) as usize).map(|s| s.to_string());
        // opera is not in governor2's set but is a browser (DESKTOP_APPS): no game here
        assert_eq!(detect_games(&m, &exe, 3.0, &HashSet::new()), vec![118], "only names outside governor2's notGame and the desktop apps are games");
        let below: BTreeMap<u32, f64> = [(118u32, 2.9)].into_iter().collect();
        assert!(detect_games(&below, &exe, 3.0, &HashSet::new()).is_empty(), "governor2 threshold: under 3% is no game");
        // governor2 never counts its own tree ($t) as a game
        assert!(detect_games(&m, &exe, 3.0, &[118u32].into_iter().collect()).is_empty());
        // the exact governor2 list, nothing more, nothing less
        // governor2 v2.4 (live 2026-12-21 14:53), its `$notGame` line verbatim
        let gov2 = r"dwm|explorer|SystemSettings|ApplicationFrameHost|csrss|System|Idle|claude|Claude|Discord|brave|chrome|msedge|firefox|Code|Code - Insiders|WindowsTerminal|ShellExperienceHost|StartMenuExperienceHost|SearchHost|TextInputHost|LockApp|Widgets|steamwebhelper|remoting_desktop|Battle\.net|Agent|powershell|node|llama-server|python[0-9.]*|pythonw[0-9.]*|py|ollama|ollama_llama_server";
        assert_eq!(GOV2_NOT_GAME, format!("^({gov2})$"));
    }

    #[test]
    fn cpu_sets_and_roles() {
        // laptop-like: 2 P cores with SMT (eff 1) + 2 E cores (eff 0)
        let mut buf = Vec::new();
        for (i, (core, eff)) in [(0u8, 1u8), (0, 1), (1, 1), (1, 1), (2, 0), (3, 0)].iter().enumerate() {
            buf.extend(rec(256 + i as u32, i as u8, *core, 0, *eff));
        }
        buf.extend([4u8, 0, 0, 0]); // trailing junk is ignored
        let sets = parse_cpu_sets(&buf);
        assert_eq!(sets.len(), 6);
        assert!(sets[0].allocated && !sets[0].parked);
        let t = Topology { sets };
        assert!(t.hybrid() && t.smt());
        assert_eq!(t.class_name(), "hybrid-2p2e-6t");
        assert_eq!(t.resolve("PCORE").unwrap(), vec![256, 257, 258, 259]);
        assert_eq!(t.resolve("ECORE").unwrap(), vec![260, 261]);
        assert_eq!(t.resolve("PCORE_PLUS_ECORE").unwrap(), vec![256, 257, 258, 259, 260]);
        assert_eq!(t.resolve("NO_SMT_SIBLING").unwrap(), vec![256, 258, 260, 261]);
        assert_eq!(t.resolve("LIST:0,5").unwrap(), vec![256, 261]);
        let uni = Topology { sets: (0..4).map(|i| CpuSet { id: i, group: 0, logical: i as u8, core: i as u8 / 2, llc: 0, numa: 0, efficiency: 0, parked: false, allocated: false }).collect() };
        assert!(!uni.hybrid());
        assert!(uni.resolve("ECORE").is_err());
        assert!(uni.resolve("BOGUS").is_err());
    }

    #[test]
    fn presentmon_csv_and_math() {
        let csv = "Application,ProcessID,MsBetweenPresents,Dropped\ngame.exe,1,16.6,0\ngame.exe,1,bad,0\ngame.exe,1,40.0,0\n";
        assert_eq!(parse_presentmon_csv(csv), vec![16.6, 40.0]);
        let v2 = "Application,FrameTime\ng,8.0\ng,8.2\ng,30\n";
        assert_eq!(parse_presentmon_csv(v2).len(), 3);
        assert_eq!(stutters(&[8.0, 8.2, 30.0]), 1);
        assert!((cpu_percent(10_000_000, 10_000_000, 4) - 25.0).abs() < 1e-9);
        assert_eq!(filetime(1, 1), (1u64 << 32) + 1);
        assert_eq!(wide_to_string(&[0x61, 0x62, 0, 0x63]), "ab");
        let d = descendants(&[(10, 1), (11, 10), (12, 11), (13, 2), (14, 14)], &[10].into_iter().collect());
        assert_eq!(d.len(), 3);
    }
}

#[cfg(test)]
mod rt4_tests {
    use super::*;

    /// The desktop, a launcher or a terminal in front started nearly every program: what draws behind it is no game,
    /// not after a minute and not with the front filling the screen. The game in front is one, and so is the child that
    /// draws for a program that can be a game.
    #[test]
    fn what_the_shell_started_is_not_in_front() {
        let exe = |p: u32| Some(match p { 1 => "explorer.exe", 12 => "tailscale-ipn.exe", 13 => "newgame.exe", 14 => "render.exe", 5 => "WindowsTerminal.exe", 6 => "tool3d.exe", _ => return None }.to_string());
        let pairs = [(12, 1), (13, 1), (14, 13), (5, 1), (6, 5)];
        let none = GameOverrides::default();
        let games = |front: u32, fullscreen: bool, draws: &[u32], ov: &GameOverrides| {
            let (mut j, m, jobs) = (GameJudge::default(), draws.iter().map(|p| (*p, 20.0)).collect::<BTreeMap<u32, f64>>(), HashSet::new());
            let fg = game_front(front, &pairs, &exe, ov);
            let mut g = vec![];
            for t in 0..600 {
                g = j.sample(t, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &jobs, fg_tree: &fg, fullscreen, known: &|_| false, overrides: ov, running: &[1, 5, 6, 12, 13, 14] });
            }
            g.into_iter().map(|x| x.0).collect::<Vec<_>>()
        };
        for fullscreen in [false, true] {
            assert!(games(1, fullscreen, &[12, 13, 6], &none).is_empty(), "the desktop in front");
            assert!(games(5, fullscreen, &[12, 6], &none).is_empty(), "a terminal in front");
            assert!(games(99, fullscreen, &[12, 13], &none).is_empty(), "an unknown program in front");
            assert_eq!(games(13, fullscreen, &[12, 13], &none), vec![13], "the game in front");
            assert_eq!(games(13, fullscreen, &[12, 14], &none), vec![14], "its child draws");
        }
        let always = GameOverrides { always: vec!["tailscale-ipn.exe".into()], never: vec![] };
        assert_eq!(games(1, false, &[12], &always), vec![12], "the owner's word wins");
        let never = GameOverrides { always: vec![], never: vec!["newgame".into()] };
        assert!(games(13, true, &[14], &never).is_empty(), "a front marked never counts for itself only");
    }

    /// One pid (someapp.exe, an unlisted app), not fullscreen, not known: judged-game seconds over
    /// `total` seconds of 1-second samples where `on(t)` says whether it draws 10% 3D.
    fn judged_secs(total: u64, on: impl Fn(u64) -> bool) -> (u64, Option<u64>) {
        judged_secs_every(1, total, on)
    }

    /// The same with one sample every `step` seconds (judged seconds = judged samples x step).
    fn judged_secs_every(step: u64, total: u64, on: impl Fn(u64) -> bool) -> (u64, Option<u64>) {
        let exe = |p: u32| Some(if p == 7 { "someapp.exe" } else { "x.exe" }.to_string());
        let (mut j, none, empty, front) = (GameJudge::default(), GameOverrides::default(), HashSet::new(), HashSet::from([7]));
        let (mut n, mut first) = (0u64, None);
        for t in (0..total).step_by(step as usize) {
            let m: BTreeMap<u32, f64> = if on(t) { [(7u32, 10.0)].into_iter().collect() } else { BTreeMap::new() };
            let g = j.sample(t, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &empty, fg_tree: &front, fullscreen: false, known: &|_| false, overrides: &none, running: &[7] });
            if !g.is_empty() {
                n += step;
                first.get_or_insert(t);
            }
        }
        (n, first)
    }

    /// short 3D blips are no "sustained 3D"; a real run still is.
    #[test]
    fn blips_are_not_sustained_3d_and_a_steady_run_is() {
        for every in [2u64, 3, 5, 10, 14, 15, 16, 20] {
            assert_eq!(judged_secs(600, |t| t % every == 0).0, 0, "a blip every {every} s is no game");
        }
        // steady 3D: a game once it has lasted SUSTAIN_SECS
        assert_eq!(judged_secs(600, |_| true).1, Some(SUSTAIN_SECS));
        assert_eq!(judged_secs(SUSTAIN_SECS, |_| true).0, 0, "59 s of 3D: not yet");
        // one missed reading every 8 samples (87.5% 3D): still sustained; one in 4 (75%) is not
        assert!(judged_secs(600, |t| t % 8 != 7).0 > 0);
        assert_eq!(judged_secs(600, |t| t % 4 != 3).0, 0, "75% 3D is under SUSTAIN_SHARE_PCT");
        // the gap is counted in seconds: 57 s on, 5 s off (a 6 s gap) keeps the run...
        assert!(judged_secs(600, |t| t % 62 < 57).0 > 0, "a 6 s gap is within PRE_GAP_SECS");
        // ...57 s on, 6 s off (a 7 s gap) ends it before it reaches SUSTAIN_SECS
        assert_eq!(judged_secs(600, |t| t % 63 < 57).0, 0, "57 on, 6 off: the run restarts");
        // alternating on and off (50%): never sustained
        assert_eq!(judged_secs(600, |t| t % 2 == 0).0, 0);
        // a confirmed game keeps its dip tolerance: 90 s on, 14 s off, 30 s on: one game throughout
        let (n, first) = judged_secs(134, |t| !(90..104).contains(&t));
        assert_eq!((first, n), (Some(SUSTAIN_SECS), 134 - SUSTAIN_SECS));
    }

    /// one "same exe" rule for the games list's write and every reader. The grader's
    /// sequence: never Foo.EXE, always foo.exe, auto foo.
    #[test]
    fn a_later_spelling_replaces_the_older_override() {
        let mut g = crate::config::GamesCfg { always: vec!["Helldivers2.exe".into()], never: vec!["python.exe".into()] };
        g.set("Foo.EXE", "never").unwrap();
        g.set("foo.exe", "always").unwrap();
        assert_eq!((g.always.clone(), g.never.clone()), (vec!["Helldivers2.exe".to_string(), "foo.exe".to_string()], vec!["python.exe".to_string()]));
        let ov = GameOverrides { always: g.always.clone(), never: g.never.clone() };
        for s in ["Foo.EXE", "foo", " FOO ", "foo.Exe"] {
            assert_eq!(ov.verdict(s), Some(true), "{s}");
        }
        g.set("foo", "auto").unwrap();
        assert_eq!((g.always.clone(), g.never.clone()), (vec!["Helldivers2.exe".to_string()], vec!["python.exe".to_string()]));
        // one ".exe" only: foo.exe.exe is another name
        assert!(same_exe("FOO", " foo.exe ") && !same_exe("foo.exe.exe", "foo") && !same_exe("foo.ex", "foo"));
        assert_eq!(GameOverrides { always: vec![], never: vec!["foo".into()] }.verdict("foo.exe.exe"), None);
        assert_eq!(exe_key("Foo.EXE"), "foo.exe");
    }

    /// The miss tolerance counts seconds, not samples. The same 3D patterns
    /// sampled every 1, 2 or 5 s (the engine's rates) judge the same.
    #[test]
    fn miss_tolerance_is_seconds_at_1s_and_5s_sampling() {
        for step in [1u64, 2, 5] {
            // steady 3D: a game once it has lasted SUSTAIN_SECS, at either rate
            assert_eq!(judged_secs_every(step, 600, |_| true).1, Some(SUSTAIN_SECS), "steady at {step} s");
            assert_eq!(judged_secs_every(step, SUSTAIN_SECS, |_| true).0, 0, "under {SUSTAIN_SECS} s at {step} s");
            // a reading with 3D every 15, 20 or 30 s: each gap is over PRE_GAP_SECS, never a game
            for every in [15u64, 20, 30] {
                assert_eq!(judged_secs_every(step, 900, |t| t % every == 0).0, 0, "blip every {every} s at {step} s");
            }
            // 3D every 10 s or every 4 s: gaps over PRE_GAP_SECS or under the share, never a game
            assert_eq!(judged_secs_every(step, 900, |t| t % 10 == 0).0, 0, "every 10 s at {step} s");
            assert_eq!(judged_secs_every(step, 900, |t| t % 4 == 0).0, 0, "every 4 s at {step} s");
            // 50 s on, 10 s off: the 10 s or more gap restarts the run, never a game
            assert_eq!(judged_secs_every(step, 900, |t| t % 60 < 50).0, 0, "50 on, 10 off at {step} s");
        }
        // at 2 s sampling two missed readings in a row (a 6 s gap) are tolerated, three are not
        assert!(judged_secs_every(2, 600, |t| (t / 2) % 20 < 18).0 > 0, "two misses in twenty at 2 s");
        assert_eq!(judged_secs_every(2, 900, |t| (t / 2) % 13 < 10).0, 0, "three misses in a row at 2 s");
        // at 5 s sampling one missed reading is 10 s without 3D: the run restarts
        assert_eq!(judged_secs_every(5, 900, |t| (t / 5) % 5 != 4).0, 0, "one miss in five at 5 s");
        // a confirmed game keeps DIP_SECS at 5 s too: 90 s on, 10 s off, 30 s on is one game
        let (n, first) = judged_secs_every(5, 130, |t| !(90..100).contains(&t));
        assert_eq!((first, n), (Some(SUSTAIN_SECS), 130 - SUSTAIN_SECS));
    }

    /// the known-game loop as the engine runs it (engine.rs: GameJudge with
    /// `known` = engine::known_game over games_seen, then note_games of the judged games): a blip
    /// app is never judged, so it never becomes "known", so one later 3D sample is still no game.
    #[test]
    fn a_blip_app_never_becomes_a_known_game() {
        let exe = |p: u32| Some(if p == 7 { "someapp.exe" } else { "x.exe" }.to_string());
        let (mut j, none, empty) = (GameJudge::default(), GameOverrides::default(), HashSet::new());
        let mut seen = std::collections::BTreeMap::new();
        for t in 0..900u64 {
            let m: BTreeMap<u32, f64> = if t % 15 == 0 { [(7u32, 10.0)].into_iter().collect() } else { BTreeMap::new() };
            let g = j.sample(t, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &empty, fg_tree: &empty, fullscreen: false, known: &|e: &str| crate::engine::known_game(&seen, e), overrides: &none, running: &[7] });
            assert!(g.is_empty(), "blip at {t}: judged {g:?}");
            let now: Vec<(String, &str)> = g.iter().map(|(p, w)| (exe(*p).unwrap(), *w)).collect();
            crate::engine::note_games(&mut seen, &now, t);
        }
        assert!(seen.is_empty() && !crate::engine::known_game(&seen, "someapp.exe"));
        // the same app judged on real evidence once (fullscreen in front) is known afterwards
        let fg: HashSet<u32> = [7].into();
        let m: BTreeMap<u32, f64> = [(7u32, 10.0)].into_iter().collect();
        let g = j.sample(1000, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &empty, fg_tree: &fg, fullscreen: true, known: &|_| false, overrides: &none, running: &[7] });
        let now: Vec<(String, &str)> = g.iter().map(|(p, w)| (exe(*p).unwrap(), *w)).collect();
        crate::engine::note_games(&mut seen, &now, 1000);
        assert!(crate::engine::known_game(&seen, "someapp.exe"));
    }

    /// The laptop fixture's 61 false sessions (3D runs of 1 to 58 s), renamed to an unlisted
    /// app and run through GameJudge itself: no game, no hold.
    #[test]
    fn laptop_false_sessions_through_the_judge_are_no_game() {
        let rows: Vec<serde_json::Value> = include_str!("../tests/fixtures/laptop-sessions-false.jsonl").lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let mut on: HashSet<u64> = HashSet::new();
        for r in &rows {
            on.extend(r["start"].as_u64().unwrap()..r["end"].as_u64().unwrap());
        }
        let t0 = *on.iter().min().unwrap();
        let t1 = *on.iter().max().unwrap();
        // at every sampling rate the engine uses, and every phase of the sampling grid
        for step in [1u64, 2, 5] {
            for phase in 0..step {
                let (n, _) = judged_secs_every(step, t1 - t0 + 30, |t| on.contains(&(t + t0 + phase)));
                assert_eq!(n, 0, "sampled every {step} s, phase {phase}");
            }
        }
        // ...and with the engine's real slip: a reading 0 or 1 s late (its whole-second clock; the
        // engine waits out the rest of each interval, selfmeter::sleep_after). Not covered: readings
        // 7 s or more apart (a sample whose work takes over 2 s at 5 s), which can step over a 6 s
        // hole unseen, whatever the rule.
        for step in [1u64, 2, 5] {
            for k in 0..4u64 {
                let (n, _) = judged_slip(step, |i| (i * 7 + k) % 2, (t1 - t0 + 30) / step, |_, t| on.contains(&(t + t0)));
                assert_eq!(n, 0, "sampled every {step} s with slip, pattern {k}");
            }
        }
    }

    /// One pid (someapp.exe, unlisted, not fullscreen, not known) sampled `samples` times, the
    /// engine meaning to wait `step` s each time and the timer taking `slip(i)` s more (the wall
    /// clock goes step + slip per sample); `on(i, wall)` says whether reading i draws 3D. Returns (judged
    /// samples, the wall time of the first judged one).
    fn judged_slip(step: u64, slip: impl Fn(u64) -> u64, samples: u64, on: impl Fn(u64, u64) -> bool) -> (u64, Option<u64>) {
        let exe = |p: u32| Some(if p == 7 { "someapp.exe" } else { "x.exe" }.to_string());
        let (mut j, none, empty, front) = (GameJudge::default(), GameOverrides::default(), HashSet::new(), HashSet::from([7]));
        let (mut n, mut first, mut t) = (0u64, None, 0u64);
        for i in 0..samples {
            let m: BTreeMap<u32, f64> = if on(i, t) { [(7u32, 10.0)].into_iter().collect() } else { BTreeMap::new() };
            let g = j.sample(t, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &empty, fg_tree: &front, fullscreen: false, known: &|_| false, overrides: &none, running: &[7] });
            if !g.is_empty() {
                n += 1;
                first.get_or_insert(t);
            }
            t += step + slip(i);
        }
        (n, first)
    }

    /// the engine sleeps its interval AFTER each sample's work, so its readings
    /// come late; over its self-meter budget (5 s sampling) 6 to 8 s apart. A late reading is no
    /// time without 3D: a borderless game (not fullscreen, not known) drawing steady 3D still
    /// confirms by "sustained 3D" at every sampling rate, and the miss rules still hold.
    #[test]
    fn timer_slip_is_no_gap_at_every_sampling_rate() {
        // slip patterns: none, 1 s each time, 0 to 3 s, every reading 3 s late (5 s meant, 8 s taken)
        let slips: [fn(u64) -> u64; 4] = [|_| 0, |_| 1, |i| (i * 7) % 4, |_| 3];
        for step in [1u64, 2, 5] {
            for (k, slip) in slips.iter().enumerate() {
                // steady 3D: a game once it has lasted SUSTAIN_SECS on the wall clock, never before
                let (n, first) = judged_slip(step, slip, 120, |_, _| true);
                let first = first.unwrap_or_else(|| panic!("steady 3D at {step} s, slip pattern {k}: never a game"));
                assert!(n > 0 && first >= SUSTAIN_SECS && first <= SUSTAIN_SECS + step + 3, "steady at {step} s, slip {k}: first {first}");
                // a missed reading at 5 s is still 10 s without 3D: the run restarts, never a game
                if step == 5 {
                    assert_eq!(judged_slip(5, slip, 300, |i, _| i % 5 != 4).0, 0, "one miss in five at 5 s, slip {k}");
                }
                // blips (3D once every 15 or 30 s): never a game, late readings or not
                for every in [15u64, 30] {
                    assert_eq!(judged_slip(step, slip, 900 / step, |_, t| t % every < step).0, 0, "blip every {every} s at {step} s, slip {k}");
                }
            }
        }
        // once a reading without 3D came, the wall clock counts, lateness included (seconds, not
        // samples): at 2 s two missed readings are 6 s, tolerated; with every reading 1 s late
        // they are 9 s, and so are three misses: the run restarts
        let two = |i: u64| i % 20 == 18 || i % 20 == 19;
        let three = |i: u64| i % 13 >= 10;
        let by_index = |miss: fn(u64) -> bool, slip: fn(u64) -> u64| judged_slip(2, slip, 300, |i, _| !miss(i)).0;
        assert!(by_index(two, |_| 0) > 0, "two misses in twenty at 2 s, on time");
        assert_eq!(by_index(two, |_| 1), 0, "two misses in twenty at 2 s, every reading 1 s late");
        assert_eq!(by_index(three, |_| 1), 0, "three misses in a row at 2 s, every reading 1 s late");
        // a real stall (one 30 s pause at 1 s sampling, before the run is confirmed) restarts it
        let (_, first) = judged_slip(1, |i| if i == 30 { 29 } else { 0 }, 200, |_, _| true);
        assert_eq!(first, Some(60 + SUSTAIN_SECS), "the run restarts after the stall");
    }
}