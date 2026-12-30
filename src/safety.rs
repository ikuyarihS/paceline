//! Hard safety limits (plan section "Safety rules, engine-enforced, not configurable").
//! Nothing here is read from config: the config can only ADD read-only names, never remove these.
use serde::{Deserialize, Serialize};

pub const REALTIME_REFUSED: &str =
    "Realtime priority is refused by the engine (hard limit): it can block disk cache flushing and freeze the mouse";
pub const REALTIME_CLASS: u32 = 0x100;

/// Allowed priority classes. Realtime has no variant: it cannot be represented.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
}

fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

const ALL_PRIORITIES: [Priority; 5] =
    [Priority::Idle, Priority::BelowNormal, Priority::Normal, Priority::AboveNormal, Priority::High];

impl Priority {
    pub fn parse(s: &str) -> Result<Priority, String> {
        match key(s).as_str() {
            "idle" => Ok(Priority::Idle),
            "belownormal" => Ok(Priority::BelowNormal),
            "normal" => Ok(Priority::Normal),
            "abovenormal" => Ok(Priority::AboveNormal),
            "high" => Ok(Priority::High),
            "realtime" | "realtimepriority" | "rt" => Err(REALTIME_REFUSED.to_string()),
            _ => Err(format!("unknown priority '{s}' (allowed: idle, below_normal, normal, above_normal, high)")),
        }
    }
    pub fn class(self) -> u32 {
        match self {
            Priority::Idle => 0x40,
            Priority::BelowNormal => 0x4000,
            Priority::Normal => 0x20,
            Priority::AboveNormal => 0x8000,
            Priority::High => 0x80,
        }
    }
    pub fn from_class(c: u32) -> Option<Priority> {
        ALL_PRIORITIES.into_iter().find(|p| p.class() == c)
    }
    pub fn name(self) -> &'static str {
        match self {
            Priority::Idle => "idle",
            Priority::BelowNormal => "below_normal",
            Priority::Normal => "normal",
            Priority::AboveNormal => "above_normal",
            Priority::High => "high",
        }
    }
}

/// Last gate before any raw SetPriorityClass call (also guards undo values read back from the OS).
pub fn guard_class(c: u32) -> Result<u32, String> {
    if c == REALTIME_CLASS {
        return Err(REALTIME_REFUSED.into());
    }
    Priority::from_class(c).map(|p| p.class()).ok_or_else(|| format!("priority class 0x{c:x} is not allowed"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IoPriority {
    VeryLow,
    Low,
    Normal,
}

impl IoPriority {
    pub fn parse(s: &str) -> Result<IoPriority, String> {
        match key(s).as_str() {
            "verylow" => Ok(IoPriority::VeryLow),
            "low" => Ok(IoPriority::Low),
            "normal" => Ok(IoPriority::Normal),
            _ => Err(format!("unknown io priority '{s}' (allowed: very_low, low, normal)")),
        }
    }
    pub fn value(self) -> u32 {
        match self {
            IoPriority::VeryLow => 0,
            IoPriority::Low => 1,
            IoPriority::Normal => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Restraint {
    /// Below Normal + low I/O.
    Light,
    /// Idle + very low I/O + low memory priority + EcoQoS on hybrid CPUs.
    Full,
    /// Light, and low memory priority too (EcoQoS on hybrid CPUs): what a choke calms (pressure::Choke).
    Calm,
}

/// Every change the engine can make. No rule and no hold ends a process; `End` is the memory rule's one case
/// (`hold.memory`): a runaway shell of our own jobs (`check`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Priority(Priority),
    IoPriority(IoPriority),
    CpuSets(Vec<u32>),
    Restrain(Restraint),
    Suspend,
    PowerPlan(String),
    /// End a job shell (jobs::MemHold). It has no undo: it is never an open change.
    End,
    /// Nothing done, only told: a journal row for the app.
    Report,
}

/// What the engine knows about a process when it decides.
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub pid: u32,
    pub exe: String,
    /// Same interactive session as the engine's user.
    pub same_user: bool,
    /// The foreground app or one of its children.
    pub foreground_tree: bool,
    /// Session 0 (services).
    pub service: bool,
    /// Inside a job tree we started (governor2 hold roots).
    pub own_job: bool,
    /// Openable with QUERY rights and not refused by name, anti-cheat install marker or a running
    /// kernel anti-cheat. Write rights are requested only by the actuator, at the
    /// moment of a live action, never to compute this.
    pub writable: bool,
    /// Why the process may not be opened for write (anti-cheat marker, kernel anti-cheat game).
    pub refused: Option<String>,
    /// Process creation time (100 ns, 0 = unknown): pid + exe + creation time identify the
    /// process an undo may write to.
    pub created: u64,
    /// What is typed or clicked goes through it: by its name (`input_program`), or because Windows lets it drive the
    /// input of other programs (live::ui_access).
    pub input: bool,
}

/// Keyboard, mouse and typing programs, by the start of their name: never slowed and never paused, whatever chokes.
const INPUT: &[&str] = &[
    // makers of keyboards, mice and pens
    "razer", "rz", "lghub", "logi_", "logibolt", "logicapture", "logioptions", "logipluginservice", "logitech", "lcore.exe", "setpoint", "khalmnpr", "corsair", "icue", "steelseries",
    "hyperx", "ngenuity", "roccat", "wootility", "glorious core", "armourycrate", "wacom", "tabletdriver", "opentabletdriver", "syntp", "etdctrl",
    // typing
    "unikey", "evkey", "openkey", "gotiengviet", "vietkey", "ctfmon", "textinputhost", "tabtip", "osk.exe", "chsime", "chtime", "imebroker", "imecfmui", "googleime", "googlejapaneseinput", "mozc", "weasel", "sogou",
    // remaps, macros, one keyboard for two PCs
    "powertoys", "autohotkey", "kanata", "espanso", "phraseexpress", "textexpander", "sharpkeys", "xmousebuttoncontrol", "synergy", "barrier", "deskflow", "input-leap",
];
/// ...but not these of the same makers: a game booster and a browser.
const NOT_INPUT: &[&str] = &["razercortex", "sogouexplorer"];
pub fn input_program(exe: &str) -> bool {
    let e = exe.to_ascii_lowercase();
    INPUT.iter().any(|i| e.starts_with(i)) && !NOT_INPUT.iter().any(|i| e.starts_with(i))
}

/// Checked BEFORE any OpenProcess with write rights (PROCESS_SET_INFORMATION / SUSPEND_RESUME):
/// a protected, anti-cheat or config read-only process is never opened for write, in any mode.
pub fn may_open_for_write(exe: &str, extra: &[String]) -> bool {
    readonly_reason(exe, extra).is_none()
}

pub const PROTECTED: &[&str] = &[
    "system", "registry", "secure system", "memory compression", "idle", "smss.exe", "csrss.exe",
    "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "lsaiso.exe", "svchost.exe", "dwm.exe",
    "audiodg.exe", "fontdrvhost.exe", "msmpeng.exe", "mssense.exe", "sgrmbroker.exe", "paceline.exe",
    "paceline-engine.exe",
];

pub const ANTI_CHEAT: &[&str] = &[
    "easyanticheat.exe", "easyanticheat_eos.exe", "easyanticheat_eos_setup.exe", "beservice.exe",
    "beservice_x64.exe", "bedaisy.exe", "vgc.exe", "vgtray.exe", "vgk.sys", "faceit.exe", "faceitservice.exe",
    "faceitclient.exe", "eaanticheat.gameservice.exe", "eaanticheat.installer.exe", "gameguard.exe",
    "nprotect.exe", "xigncode.exe", "mhyprot2.sys", "ace-base.exe", "sguard64.exe", "nexon game security.exe",
];

/// Files or folders that a kernel anti-cheat installs next to the game it protects (EAC,
/// BattlEye, GameGuard, XIGNCODE, ACE, miHoYo). Checked in the exe's folder and its parent.
pub const AC_MARKERS: &[&str] = &[
    "easyanticheat", "easyanticheat_eos", "easyanticheat_x64.dll", "easyanticheat_eos_setup.exe", "start_protected_game.exe",
    "battleye", "beclient_x64.dll", "beclient.dll", "beservice_x64.exe", "gameguard", "gameguard.des", "npgg.erl",
    "xigncode", "x3.xem", "anticheatexpert", "ace-base64.dll", "mhypbase.dll", "eaanticheat.gameservicelauncher.exe",
];

/// Kernel anti-cheat drivers/services: while one of them RUNS, the game it guards (every detected
/// game and its children) is never opened for write.
pub const KERNEL_AC_SERVICES: &[&str] = &[
    "vgk", "vgc", "EasyAntiCheat", "EasyAntiCheat_EOS", "BEService", "BEDaisy", "FACEIT", "FACEITService",
    "ESEADriver2", "mhyprot2", "mhyprot3", "ACE-BASE", "AntiCheatExpert Service", "EAAntiCheatService", "xhunter1", "npggsvc",
];

/// Folders game launchers install games into. While a kernel anti-cheat runs, an exe under one of
/// these is treated as a game even before it draws 3D.
pub const GAME_LIBRARY_MARKERS: &[&str] = &[
    "\\steamapps\\common\\", "\\riot games\\", "\\epic games\\", "\\gog galaxy\\games\\", "\\ea games\\",
    "\\ubisoft game launcher\\games\\", "\\xboxgames\\", "\\battle.net\\", "\\origin games\\", "\\games\\",
];

/// The game-library folder marker in a full exe path, if any (case-insensitive, either slash).
pub fn game_library(path: &str) -> Option<&'static str> {
    let p = path.replace('/', "\\").to_ascii_lowercase();
    GAME_LIBRARY_MARKERS.iter().copied().find(|m| p.contains(m))
}

/// A new process is not opened for write for this long while a kernel anti-cheat is installed:
/// game detection needs the game to draw 3D first, and the anti-cheat service may start with the
/// game; the engine re-reads the services every 30 s, so this must stay above 30 s.
pub const AC_GRACE_SECS: u64 = 60;

/// How a refusal for youth reads.
pub const JUST_STARTED: &str = "started less than";

/// A refusal that ends by itself: the program is too new, or a kernel anti-cheat runs now (every `AcGuard::refuse`).
pub fn passes(why: &str) -> bool {
    why.contains("a kernel anti-cheat")
}

/// Unix seconds of a raw FILETIME (100 ns since 1601), 0 for 0.
pub fn filetime_secs(ft: u64) -> u64 {
    (ft / 10_000_000).saturating_sub(11_644_473_600)
}

/// the ONE predicate for "never take write rights on this process because of a
/// kernel anti-cheat". The engine's target check and the actuator's write open
/// both call `refuse`, for a change and for its undo alike. Default (all empty) refuses nothing.
#[derive(Default, Clone, Debug)]
pub struct AcGuard {
    /// kernel anti-cheat services installed on this PC (any state)
    pub installed: Vec<String>,
    /// those running now
    pub running: Vec<String>,
    /// detected games and their children, while one runs
    pub pids: std::collections::HashSet<u32>,
    /// exe names (lower case) detected as a game on this PC before
    pub known_games: std::collections::HashSet<String>,
    /// Paceline's own job processes (job roots): known not to be games
    pub own: std::collections::HashSet<u32>,
}

impl AcGuard {
    /// Started less than AC_GRACE_SECS ago while a kernel anti-cheat is installed (own jobs and
    /// unknown creation times excluded).
    pub fn young(&self, pid: u32, created: u64, now: u64) -> bool {
        !self.installed.is_empty() && !self.own.contains(&pid) && created != 0 && now < filetime_secs(created) + AC_GRACE_SECS
    }
    /// A new program whose name says it is no game (collectors::plain_program), that was never seen as one and does not
    /// lie in a game library: it does not wait. Without its full path nobody knows where it lies, so it waits.
    fn plain(&self, path: &str, name: &str) -> bool {
        path.len() > name.len() && game_library(path).is_none() && self.plain_name(name)
    }
    fn plain_name(&self, name: &str) -> bool {
        crate::collectors::plain_program(name) && !self.known_games.contains(&crate::collectors::exe_key(name))
    }
    /// `young`, for the undo of a change: as `refuse` will see it, by the path it has now. One that is gone needs no wait.
    pub fn young_row(&self, pid: u32, exe: &str, created: u64, now: u64) -> bool {
        use crate::collectors::live;
        self.young(pid, created, now)
            && match live::exe_path(pid) {
                Some(path) if live::created(pid) == created => !self.plain(&path, exe),
                None if live::created(pid) == created => true,
                _ => !self.plain_name(exe),
            }
    }
    /// Why `pid` (full exe `path`, raw FILETIME `created`) must not be opened for write, if so.
    pub fn refuse(&self, pid: u32, path: &str, created: u64, now: u64) -> Option<String> {
        let name = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
        if self.pids.contains(&pid) {
            return Some(format!("{name} is a game while a kernel anti-cheat runs ({}): never opened for write", self.running.join(", ")));
        }
        if self.young(pid, created, now) && !self.plain(path, name) {
            return Some(format!(
                "{name} {JUST_STARTED} {AC_GRACE_SECS} s ago and a kernel anti-cheat is installed ({}): not opened for write until it is known not to be a game",
                self.installed.join(", ")
            ));
        }
        if self.running.is_empty() || self.own.contains(&pid) {
            return None;
        }
        if self.known_games.contains(&crate::collectors::exe_key(name)) {
            return Some(format!("{name} was a game on this PC before and a kernel anti-cheat runs ({}): never opened for write", self.running.join(", ")));
        }
        game_library(path).map(|m| format!("{name} is in a game library folder ({}) while a kernel anti-cheat runs ({}): never opened for write", m.trim_matches('\\'), self.running.join(", ")))
    }
}

/// The anti-cheat marker among the entry names of the exe's folder and of its parent, if any.
pub fn ac_marker(entries: &[String]) -> Option<String> {
    entries.iter().find(|n| AC_MARKERS.contains(&n.to_ascii_lowercase().as_str())).cloned()
}

/// Write-open refusal for a full exe path: built-in name lists, then anti-cheat install markers
/// next to the exe (file system only: reading a guarded game's module list would itself touch it).
pub fn ac_guard(path: &str) -> Option<String> {
    let p = std::path::Path::new(path);
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or(path);
    if let Some(why) = readonly_reason(name, &[]) {
        return Some(why);
    }
    let mut dirs = vec![];
    if let Some(d) = p.parent() {
        dirs.push(d.to_path_buf());
        if let Some(pp) = d.parent() {
            dirs.push(pp.to_path_buf());
        }
    }
    for d in dirs {
        let entries: Vec<String> = std::fs::read_dir(&d).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str().map(String::from)).collect();
        if let Some(m) = ac_marker(&entries) {
            return Some(format!("{name} is guarded by an anti-cheat ({m} in {}): never opened for write", d.display()));
        }
    }
    None
}

/// `ac_guard` answers read ahead by the engine's reader thread. The check lists two folders per program, and on a stuck
/// disk each of those reads can take seconds, just when many programs are to be slowed.
static AHEAD: std::sync::Mutex<Option<std::collections::HashMap<String, (Option<String>, std::time::Instant)>>> = std::sync::Mutex::new(None);
/// An answer read ahead is used this long; the reader renews it well before (engine, REREAD_SECS).
const AHEAD_SECS: u64 = 900;
/// Reads the answer for `path` now and keeps it. A program in a game folder is never kept: it is checked at every write.
pub fn ac_guard_ahead(path: &str) {
    if game_library(path).is_some() {
        return;
    }
    let v = (ac_guard(path), std::time::Instant::now());
    let mut g = AHEAD.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(Default::default);
    m.retain(|_, x| x.1.elapsed().as_secs() < AHEAD_SECS);
    m.insert(path.to_ascii_lowercase(), v);
}
/// `ac_guard`, from the answer read ahead when there is a fresh one.
pub fn ac_guard_now(path: &str) -> Option<String> {
    let known = AHEAD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&path.to_ascii_lowercase()).filter(|x| x.1.elapsed().as_secs() < AHEAD_SECS).map(|x| x.0.clone()));
    known.unwrap_or_else(|| ac_guard(path))
}

pub fn readonly_reason(exe: &str, extra: &[String]) -> Option<String> {
    let e = exe.to_ascii_lowercase();
    if PROTECTED.contains(&e.as_str()) {
        Some(format!("{exe} is a protected system process (read-only)"))
    } else if ANTI_CHEAT.contains(&e.as_str()) {
        Some(format!("{exe} is an anti-cheat process (read-only)"))
    } else if extra.iter().any(|x| crate::config::name_matches(x, &e)) {
        Some(format!("{exe} is read-only by config"))
    } else {
        None
    }
}

/// The shells a job runs in: the only programs the memory rule may end.
pub const SHELLS: &[&str] = &["bash", "sh", "zsh", "dash", "cmd", "powershell", "pwsh"];
pub fn is_shell(exe: &str) -> bool {
    SHELLS.iter().any(|s| crate::collectors::same_exe(s, exe))
}

/// The one gate every action passes, in shadow and live mode alike.
pub fn check(a: &Action, t: &Target, extra_readonly: &[String]) -> Result<(), String> {
    if let Action::PowerPlan(p) = a {
        return match p.as_str() {
            "balanced" | "high_performance" => Ok(()),
            _ => Err(format!("power plan '{p}' is not allowed (balanced, high_performance)")),
        };
    }
    if *a == Action::Report {
        return Ok(());
    }
    if t.pid <= 4 {
        return Err("system process (pid 0-4) is read-only".into());
    }
    if let Some(why) = readonly_reason(&t.exe, extra_readonly) {
        return Err(why);
    }
    if let Some(why) = &t.refused {
        return Err(why.clone());
    }
    if !t.writable {
        return Err("protected process: limited query rights only".into());
    }
    match a {
        Action::Suspend => {
            // a hold never suspends claude.exe (engine::hold_targets also
            // leaves its whole session tree out)
            if crate::engine::is_claude(&t.exe) {
                return Err("claude.exe is never suspended".into());
            }
            if !t.own_job || !t.same_user {
                return Err("never suspend a process we did not start or another user's process".into());
            }
        }
        Action::End => {
            if crate::engine::is_claude(&t.exe) || !is_shell(&t.exe) || !t.own_job || !t.same_user {
                return Err("only a shell of our own jobs is ever ended".into());
            }
        }
        Action::Restrain(_) => {
            if t.foreground_tree {
                return Err("the foreground app and its children are never restrained".into());
            }
            if t.service {
                return Err("services are excluded from restraint".into());
            }
        }
        Action::Priority(p) => {
            guard_class(p.class())?;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// a rule acts at first sight of a pid, before game detection can see it. While a
    /// kernel anti-cheat is installed a new process waits; while one runs, a game library folder
    /// or a name seen as a game before is refused as well as a detected game.
    #[test]
    fn ac_guard_refuses_games_before_they_are_detected() {
        use super::{AcGuard, AC_GRACE_SECS};
        let now = 1_800_000_000u64;
        let ft = |unix: u64| (unix + 11_644_473_600) * 10_000_000;
        let valorant = r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe";
        let tool = r"C:\Program Files\Tool\tool.exe";
        let none = AcGuard::default();
        assert_eq!(none.refuse(9, valorant, ft(now), now), None, "no anti-cheat on the PC: nothing changes");
        let mut g = AcGuard { installed: vec!["vgk".into()], ..Default::default() };
        assert!(g.refuse(9, tool, ft(now - 2), now).is_some_and(|w| w.contains("started less than")), "a new process waits while one is installed");
        assert_eq!(g.refuse(9, tool, ft(now - AC_GRACE_SECS), now), None);
        // a program known to be no game is slowed at once, but not from a game's folder, nor without its path
        let node = r"C:\Program Files\nodejs\node.exe";
        assert_eq!(g.refuse(9, node, ft(now - 2), now), None);
        assert_eq!(g.refuse(9, r"C:\Apps\rust\bin\rustc.exe", ft(now - 2), now), None);
        assert!(!g.young_row(9, "node.exe", ft(now - 2), now) && g.young_row(9, "tool.exe", ft(now - 2), now), "its change is undone at once too");
        for held in [r"C:\Apps\SteamLibrary\steamapps\common\Some Game\node.exe", "node.exe", r"C:\Program Files\Java\bin\javaw.exe", r"C:\Apps\dotnet.exe"] {
            assert!(g.refuse(9, held, ft(now - 2), now).is_some(), "{held}");
        }
        g.known_games.insert("node.exe".into());
        assert!(g.refuse(9, node, ft(now - 2), now).is_some() && g.young_row(9, "node.exe", ft(now - 2), now), "seen as a game before: it waits");
        g.known_games.clear();
        g.own.insert(9);
        assert_eq!(g.refuse(9, tool, ft(now - 2), now), None, "own jobs never wait (the game hold must hold them at once)");
        g.own.clear();
        assert_eq!(g.refuse(9, valorant, ft(now - 600), now), None, "installed but not running: an old process is not refused");
        g.running = vec!["vgk".into()];
        assert!(g.refuse(9, valorant, ft(now - 600), now).is_some_and(|w| w.contains("game library")), "library folder while it runs");
        assert_eq!(g.refuse(9, tool, ft(now - 600), now), None);
        g.known_games.insert("tool.exe".into());
        assert!(g.refuse(9, tool, ft(now - 600), now).is_some_and(|w| w.contains("was a game")));
        g.known_games.clear();
        g.pids.insert(9);
        assert!(g.refuse(9, tool, ft(now - 600), now).is_some_and(|w| w.contains("is a game while")));
    }

    #[test]
    fn keyboard_mouse_and_typing_programs_are_known_by_name() {
        for e in ["RazerAppEngine.exe", "Razer Central.exe", "RzEngineMon.exe", "lghub_agent.exe", "LogiOptionsPlus.exe", "logioptionsplus_agent.exe", "iCUE.exe", "Corsair.Service.exe", "SteelSeriesGG.exe", "UniKeyNT.exe", "EVKey64.exe",
            "OpenKey.exe", "PowerToys.KeyboardManagerEngine.exe", "AutoHotkey64.exe", "AutoHotkeyU32.exe", "ctfmon.exe", "TextInputHost.exe"] {
            assert!(super::input_program(e) && crate::pressure::hands_off(e), "{e}");
        }
        for e in ["Telegram.exe", "chrome.exe", "login.exe", "node.exe", "code.exe", "logitheque.exe"] {
            assert!(!super::input_program(e) && !crate::pressure::hands_off(e), "{e}");
        }
    }

    use super::*;
    fn t(exe: &str) -> Target {
        Target { pid: 1000, exe: exe.into(), same_user: true, writable: true, ..Default::default() }
    }
    /// a game installed with a kernel anti-cheat (marker next to its exe or one
    /// folder up) is refused for write by path, whatever its exe name; a refused target is
    /// denied in shadow and live alike.
    #[test]
    fn anti_cheat_install_marker_refuses_write() {
        let d = crate::util::test_dir("ac-marker");
        let game = d.join("Game").join("Binaries");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(d.join("Game").join("EasyAntiCheat")).unwrap();
        let exe = game.join("shooter.exe");
        std::fs::write(&exe, b"x").unwrap();
        let why = ac_guard(&exe.to_string_lossy()).expect("EAC folder one level up must refuse");
        assert!(why.contains("EasyAntiCheat"), "{why}");
        let clean = d.join("Clean");
        std::fs::create_dir_all(&clean).unwrap();
        std::fs::write(clean.join("tool.exe"), b"x").unwrap();
        assert_eq!(ac_guard(&clean.join("tool.exe").to_string_lossy()), None);
        assert!(ac_guard(r"C:\Apps\vgc.exe").is_some(), "the name list applies to paths too");
        assert_eq!(ac_marker(&["BEClient_x64.dll".to_string()]).as_deref(), Some("BEClient_x64.dll"));
        let mut g = t("shooter.exe");
        g.refused = Some(why);
        assert!(check(&Action::Priority(Priority::AboveNormal), &g, &[]).is_err_and(|e| e.contains("anti-cheat")));
    }
    #[test]
    fn realtime_is_refused_everywhere() {
        let e = Priority::parse("Realtime").unwrap_err();
        assert!(e.contains("Realtime priority is refused"));
        assert!(guard_class(REALTIME_CLASS).is_err());
        assert!(guard_class(0x1234).is_err());
        assert_eq!(guard_class(0x4000), Ok(0x4000));
        assert_eq!(Priority::parse("below normal"), Ok(Priority::BelowNormal));
    }
    #[test]
    fn protected_and_anticheat_never_opened_for_write() {
        for exe in ["EasyAntiCheat.exe", "vgc.exe", "lsass.exe", "csrss.exe", "BEService_x64.exe"] {
            assert!(!may_open_for_write(exe, &[]), "{exe}");
        }
        assert!(!may_open_for_write("game.exe", &["game*.exe".into()]));
        assert!(may_open_for_write("game.exe", &[]));
    }
    #[test]
    fn suspend_only_own_jobs_of_same_user() {
        let mut x = t("cargo.exe");
        assert!(check(&Action::Suspend, &x, &[]).is_err());
        x.own_job = true;
        x.same_user = false;
        assert!(check(&Action::Suspend, &x, &[]).is_err());
        x.same_user = true;
        assert!(check(&Action::Suspend, &x, &[]).is_ok());
        let mut c = t("Claude.exe");
        c.own_job = true;
        c.same_user = true;
        assert!(check(&Action::Suspend, &c, &[]).unwrap_err().contains("claude.exe"), "claude.exe is never suspended");
    }
    #[test]
    fn only_a_shell_of_our_own_jobs_is_ever_ended() {
        let own = |exe: &str| Target { own_job: true, ..t(exe) };
        assert!(check(&Action::End, &own("bash.exe"), &[]).is_ok());
        for x in [t("bash.exe"), own("node.exe"), own("claude.exe"), Target { same_user: false, ..own("bash.exe") }, Target { pid: 4, ..own("bash.exe") }] {
            assert!(check(&Action::End, &x, &[]).is_err(), "{x:?}");
        }
        assert!(check(&Action::End, &own("bash.exe"), &["bash.exe".into()]).is_err(), "read-only by config");
    }
    #[test]
    fn protected_anticheat_foreground_and_readonly_config() {
        assert!(check(&Action::Priority(Priority::High), &t("lsass.exe"), &[]).is_err());
        assert!(check(&Action::Priority(Priority::High), &t("EasyAntiCheat.exe"), &[]).is_err());
        assert!(check(&Action::Priority(Priority::High), &t("game.exe"), &["game*.exe".into()]).is_err());
        let mut fg = t("chrome.exe");
        fg.foreground_tree = true;
        assert!(check(&Action::Restrain(Restraint::Light), &fg, &[]).is_err());
        let mut locked = t("game.exe");
        locked.writable = false;
        assert!(check(&Action::Priority(Priority::High), &locked, &[]).is_err());
        assert!(check(&Action::Priority(Priority::AboveNormal), &t("game.exe"), &[]).is_ok());
        assert!(check(&Action::PowerPlan("ultimate".into()), &t("x"), &[]).is_err());
    }
}
