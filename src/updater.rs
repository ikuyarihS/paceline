//! Auto update from public GitHub releases: ed25519-signed manifest (file names + SHA-256),
//! beta and stable channels, previous version (N-1) kept, automatic rollback when a new version
//! never reports healthy, bad versions never re-installed. Layout under the install root:
//! `app/<version>/` binaries, `state/update.json`, `state/health-<version>`; data lives in `data/`.
use crate::pack::{sign_bytes, verify_sig};
use crate::util::{hex, random_bytes, sha256, sha256_hex, unhex};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST_FORMAT: &str = "paceline-release/1";
pub const MAX_ATTEMPTS: u32 = 2;
/// A build on probation must write its health file within this window (seconds).
pub const HEALTH_WINDOW_SECS: u64 = 120;

/// Launcher verdict for a build on probation: a failed launch when it exits before its health
/// file (any exit code, 0 included) or runs past the window without writing it. Failed launches
/// count toward MAX_ATTEMPTS, after which `on_launch` rolls back to N-1 and marks it bad.
pub fn probation_failed(probation: bool, healthy: bool, exited: bool, waited_secs: u64) -> bool {
    probation && !healthy && (exited || waited_secs >= HEALTH_WINDOW_SECS)
}
pub const KDF_ROUNDS: u32 = 200_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Version {
    pub fn parse(s: &str) -> Result<Version, String> {
        let s = s.trim().trim_start_matches('v');
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
            Some(_) => return Err(format!("bad version '{s}'")),
            None => (s, None),
        };
        let p: Vec<&str> = core.split('.').collect();
        if p.len() != 3 {
            return Err(format!("bad version '{s}'"));
        }
        let n = |x: &str| x.parse::<u64>().map_err(|_| format!("bad version '{s}'"));
        Ok(Version { major: n(p[0])?, minor: n(p[1])?, patch: n(p[2])?, pre })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(p) = &self.pre {
            write!(f, "-{p}")?;
        }
        Ok(())
    }
}

fn cmp_pre(a: &str, b: &str) -> Ordering {
    let (pa, pb): (Vec<&str>, Vec<&str>) = (a.split('.').collect(), b.split('.').collect());
    for (x, y) in pa.iter().zip(pb.iter()) {
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(i), Ok(j)) => i.cmp(&j),
            _ => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    pa.len().cmp(&pb.len())
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(o.major, o.minor, o.patch)).then_with(|| match (&self.pre, &o.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => cmp_pre(a, b),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub name: String,
    pub sha256: String,
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub version: String,
    pub channel: String,
    pub files: Vec<FileEntry>,
    #[serde(default)]
    pub sig: String,
}

impl Manifest {
    /// The signed text: format, version, channel, then "name sha256" per file. URLs are not
    /// signed (any mirror works; the hash binds the content).
    pub fn signed_text(&self) -> String {
        let mut s = format!("{MANIFEST_FORMAT}\n{}\n{}\n", self.version, self.channel);
        for f in &self.files {
            s.push_str(&format!("{} {}\n", f.name, f.sha256.to_ascii_lowercase()));
        }
        s
    }
}

pub fn sign_manifest(m: &mut Manifest, seed: &[u8; 32]) {
    m.sig = sign_bytes(m.signed_text().as_bytes(), seed);
}

pub fn verify_manifest(m: &Manifest, pubkey: &str) -> Result<Version, String> {
    if m.format != MANIFEST_FORMAT {
        return Err(format!("manifest format '{}'", m.format));
    }
    if m.channel != "stable" && m.channel != "beta" {
        return Err(format!("manifest channel '{}'", m.channel));
    }
    if m.files.is_empty() {
        return Err("manifest lists no files".into());
    }
    for f in &m.files {
        let safe = !f.name.is_empty()
            && !f.name.contains(['/', '\\', ':'])
            && !f.name.contains("..")
            && f.name.to_ascii_lowercase().ends_with(".exe");
        if !safe {
            return Err(format!("unsafe file name '{}'", f.name));
        }
        if unhex(&f.sha256).map(|h| h.len()) != Ok(32) {
            return Err(format!("bad sha256 for {}", f.name));
        }
    }
    verify_sig(m.signed_text().as_bytes(), &m.sig, pubkey)?;
    Version::parse(&m.version)
}

pub fn verify_file(bytes: &[u8], e: &FileEntry) -> Result<(), String> {
    if sha256_hex(bytes) != e.sha256.to_ascii_lowercase() {
        return Err(format!("hash mismatch for {}", e.name));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub prerelease: bool,
    pub manifest_url: String,
    /// The release text on GitHub, shown as "What's new" (display only: the manifest signature
    /// binds the files, not this text).
    pub notes: String,
    /// Asset sizes by file name, as GitHub reports them: the download progress.
    pub sizes: Vec<(String, u64)>,
}

/// GitHub `GET /repos/{repo}/releases` -> releases that carry a `release.json` asset.
pub fn parse_github_releases(json: &str) -> Vec<Release> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut out = Vec::new();
    for r in v.as_array().into_iter().flatten() {
        if r["draft"].as_bool() == Some(true) {
            continue;
        }
        let Ok(version) = Version::parse(r["tag_name"].as_str().unwrap_or("")) else { continue };
        let assets: Vec<&serde_json::Value> = r["assets"].as_array().into_iter().flatten().collect();
        let url = assets.iter().find(|a| a["name"] == "release.json").and_then(|a| a["browser_download_url"].as_str());
        if let Some(u) = url {
            let sizes = assets.iter().filter_map(|a| Some((a["name"].as_str()?.to_string(), a["size"].as_u64()?))).collect();
            let notes = r["body"].as_str().unwrap_or("").to_string();
            out.push(Release { version, prerelease: r["prerelease"].as_bool().unwrap_or(false), manifest_url: u.to_string(), notes, sizes });
        }
    }
    out
}

/// Newest release above `current` on the channel (stable never takes prereleases), skipping bad ones.
pub fn choose(current: &Version, channel: &str, rel: &[Release], bad: &[String]) -> Option<Release> {
    rel.iter()
        .filter(|r| r.version > *current && (channel == "beta" || !r.prerelease) && !bad.contains(&r.version.to_string()))
        .max_by(|a, b| a.version.cmp(&b.version))
        .cloned()
}

/// Markdown marks inside one line dropped: **bold**, __bold__, *italic*, `code`, [text](url) (the address stays when it
/// says more than the text), \* escapes. A lone * or _ (2 * 3, file_name) stays.
fn plain_line(l: &str) -> String {
    use std::sync::OnceLock;
    static MARKS: OnceLock<Vec<(regex::Regex, &str)>> = OnceLock::new();
    let marks = MARKS.get_or_init(|| {
        [
            (r"!\[([^\]]*)\]\([^)\s]*(?:\s[^)]*)?\)", "$1"),
            (r"<(https?://[^>\s]+)>", "$1"),
            (r"<!--.*?-->|</?[a-zA-Z][^<>]*>", ""),
            (r"\[(https?://[^\]\s]+)\]\([^)]*\)", "$1"),
            (r"\[([^\]]+)\]\((https?://[^)\s]+)(?:\s[^)]*)?\)", "$1 ($2)"),
            (r"\[([^\]]+)\]\([^)]*\)", "$1"),
            (r"\*\*(\S(?:.*?\S)?)\*\*", "$1"),
            (r"\b__(\S(?:.*?\S)?)__\b", "$1"),
            (r"~~(\S(?:.*?\S)?)~~", "$1"),
            (r"(^|[^\w*])\*(\S(?:[^*]*?\S)?)\*($|[^\w*])", "$1$2$3"),
            (r"(^|[^\w])_(\S(?:[^_]*?\S)?)_($|[^\w])", "$1$2$3"),
        ]
        .map(|(r, to)| (regex::Regex::new(r).expect("markdown mark"), to))
        .into()
    });
    // what stands in `code` is shown as it is: a * or _ there is no mark
    let mut out = String::new();
    let parts: Vec<&str> = l.split('`').collect();
    for (i, part) in parts.iter().enumerate() {
        if i % 2 == 1 && i + 1 < parts.len() {
            out.push_str(part);
            continue;
        }
        let mut t = part.to_string();
        for (r, to) in marks {
            t = r.replace_all(&t, *to).into_owned();
        }
        let mut c = t.chars().peekable();
        while let Some(x) = c.next() {
            if x == '\\' && c.peek().is_some_and(|n| "\\`*_{}[]()#+-.!|>~".contains(*n)) {
                continue;
            }
            out.push(x);
        }
    }
    out.trim_end().to_string()
}

/// "What's new": the whole release text without markdown marks, one line per line, an empty one before a heading. The app
/// shows its first lines and the rest under "Show all" (src/app/window/pages/settings.rs).
pub fn plain_notes(body: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut code = false;
    for l in body.lines() {
        let t = l.trim();
        if t.starts_with("```") || t.starts_with("~~~") {
            code = !code;
            continue;
        }
        if code {
            out.push(format!("  {}", l.trim_end()));
            continue;
        }
        let rule = t.len() >= 3 && ["-", "*", "_", "="].iter().any(|c| t.replace(' ', "").trim_matches(|x| x == c.chars().next().unwrap()).is_empty());
        let table_rule = t.starts_with('|') && t.chars().all(|c| "|-: ".contains(c));
        if t.is_empty() || rule || table_rule {
            continue;
        }
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push(plain_line(t[hashes..].trim().trim_end_matches('#').trim_end()));
            continue;
        }
        let t = t.trim_start_matches("> ").trim_start_matches('>');
        // a list item under another one keeps its step to the right
        let step = " ".repeat((l.len() - l.trim_start().len()).min(8) / 2 * 2);
        let line = match ["* ", "- ", "+ "].iter().find_map(|m| t.strip_prefix(m)) {
            Some(rest) => {
                let rest = rest.trim();
                let rest = rest.strip_prefix("[ ] ").or_else(|| rest.strip_prefix("[x] ")).unwrap_or(rest);
                format!("{step}- {}", plain_line(rest))
            }
            None if t.starts_with('|') => t.trim_matches('|').split('|').map(|c| plain_line(c.trim())).collect::<Vec<_>>().join(" | "),
            None => plain_line(t),
        };
        if !line.trim().is_empty() {
            out.push(line);
        }
    }
    // a release text is a few KB; what the state files hold stays bounded
    out.join("\n").chars().take(20_000).collect()
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct UpdateState {
    pub current: String,
    pub previous: String,
    pub pending: Option<String>,
    pub attempts: u32,
    pub bad: Vec<String>,
    pub last_check: u64,
    /// Downloaded and verified, not applied yet: applied on Restart to update, or at the next
    /// engine start (sign-in, app restart), never while a game runs.
    pub ready: Option<String>,
    pub ready_notes: String,
    /// The owner's switch "Check for updates when Paceline starts" turned off (the hub's Updates card).
    pub auto_off: bool,
    /// The owner's channel pick in the hub; empty = the config's update.channel.
    pub channel: String,
}

#[derive(Debug, PartialEq)]
pub enum Launch {
    Normal(String),
    Probation(String),
    RolledBack { from: String, to: String },
}

impl UpdateState {
    pub fn stage(&mut self, v: &str) {
        if self.current != v {
            self.previous = std::mem::replace(&mut self.current, v.to_string());
        }
        self.pending = Some(v.to_string());
        self.attempts = 0;
        if self.ready.as_deref() == Some(v) {
            self.ready = None;
            self.ready_notes.clear();
        }
    }
    /// Called by the launcher before each start of the engine.
    pub fn on_launch(&mut self) -> Launch {
        if let Some(p) = self.pending.clone() {
            self.attempts += 1;
            if self.attempts > MAX_ATTEMPTS && !self.previous.is_empty() {
                let from = self.current.clone();
                self.rollback().ok();
                return Launch::RolledBack { from, to: self.current.clone() };
            }
            return Launch::Probation(p);
        }
        Launch::Normal(self.current.clone())
    }
    pub fn on_healthy(&mut self, v: &str) {
        if self.pending.as_deref() == Some(v) {
            self.pending = None;
            self.attempts = 0;
        }
    }
    /// Back to N-1; the abandoned version is marked bad and never offered again.
    pub fn rollback(&mut self) -> Result<String, String> {
        if self.previous.is_empty() {
            return Err("no previous version kept".into());
        }
        let bad = std::mem::replace(&mut self.current, std::mem::take(&mut self.previous));
        // a waiting update is dropped too: the next start would apply it, and going back would end on it. A newer one is
        // offered again by the next check
        self.ready = None;
        self.ready_notes.clear();
        if !self.bad.contains(&bad) {
            self.bad.push(bad);
        }
        self.pending = None;
        self.attempts = 0;
        Ok(self.current.clone())
    }
    /// A version above the one in use was given up (it failed, or the owner went back from it).
    pub fn gave_up_newer(&self) -> bool {
        let cur = Version::parse(&self.current);
        cur.is_ok_and(|c| self.bad.iter().any(|b| Version::parse(b).is_ok_and(|b| b > c)))
    }
    /// The launcher's engine ended on a stop request: that start was no failed try of the version on trial.
    pub fn on_stopped(&mut self, v: &str) {
        if self.pending.as_deref() == Some(v) {
            self.attempts = self.attempts.saturating_sub(1);
        }
    }
    /// What stays on disk: current, N-1 and a downloaded update waiting to be applied.
    pub fn keep(&self) -> Vec<String> {
        [Some(&self.current), Some(&self.previous), self.ready.as_ref()].into_iter().flatten().filter(|s| !s.is_empty()).map(|s| s.to_string()).collect()
    }
    /// The channel in use: the owner's pick in the hub, else the config's.
    pub fn channel<'a>(&'a self, cfg: &'a crate::config::UpdateCfg) -> &'a str {
        if self.channel == "stable" || self.channel == "beta" {
            &self.channel
        } else {
            &cfg.channel
        }
    }
}

/// Every exe of a release.
pub const EXES: [&str; 6] = ["paceline.exe", "paceline-engine.exe", "paceline-fans.exe", "paceline-recbox.exe", "paceline-memsvc.exe", "PacelineApp.exe"];

/// Before an update: app\<current>\ gets the exes of the install folder it does not hold yet (an install made
/// by hand or by an older `paceline install` kept only two there), so going back brings back all of them.
fn complete_current(root: &Path, current: &str) -> Result<(), String> {
    let dir = app_dir(root, current);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for name in EXES {
        let (from, to) = (root.join(name), dir.join(name));
        if from.is_file() && !to.exists() {
            let part = dir.join(format!("{name}.part"));
            fs::copy(&from, &part).and_then(|_| fs::rename(&part, &to)).map_err(|e| format!("keeping {name} of {current}: {e}"))?;
        }
    }
    Ok(())
}

pub fn app_dir(root: &Path, v: &str) -> PathBuf {
    root.join("app").join(v)
}
pub fn state_path(root: &Path) -> PathBuf {
    root.join("state").join("update.json")
}
pub fn health_path(root: &Path, v: &str) -> PathBuf {
    root.join("state").join(format!("health-{v}"))
}
pub fn load_state(root: &Path) -> UpdateState {
    fs::read_to_string(state_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}
/// Held while update.json is read, changed and saved: the engine, its check thread, the launcher and a console all write
/// it. Only for local work (never a download); a holder that hangs is passed after 10 s.
#[must_use]
pub fn lock_state(root: &Path) -> Option<fs::File> {
    let _ = fs::create_dir_all(root.join("state"));
    let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(root.join("state").join("update-state.lock")).ok()?;
    for _ in 0..400 {
        if f.try_lock().is_ok() {
            return Some(f);
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    None
}
pub fn save_state(root: &Path, s: &UpdateState) -> Result<(), String> {
    crate::config::write_atomic(&state_path(root), &serde_json::to_string_pretty(s).unwrap()).map_err(|e| e.to_string())
}

/// Remove version dirs other than current, N-1 and a waiting update (our own install tree only).
pub fn prune(root: &Path, s: &UpdateState) -> Vec<String> {
    let keep = s.keep();
    let mut removed = Vec::new();
    for e in fs::read_dir(root.join("app")).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if e.path().is_dir() && !keep.contains(&n) && Version::parse(&n).is_ok() && fs::remove_dir_all(e.path()).is_ok() {
            removed.push(n);
        }
    }
    removed
}

// ---------- the update status the hub shows (state/update-status.json) ----------

pub const CHECKING: &str = "checking";
pub const UP_TO_DATE: &str = "up_to_date";
pub const DOWNLOADING: &str = "downloading";
pub const READY: &str = "ready";
pub const WAITING_GAME: &str = "waiting_game";
/// No game, but some of your jobs are paused: they go on first (engine::Leaving).
pub const WAITING_JOBS: &str = "waiting_jobs";
pub const APPLYING: &str = "applying";
pub const ERROR: &str = "error";
/// This copy has no release key (a test build): no check can ever help, so the hub offers none.
pub const NO_KEY: &str = "no_key";
/// The owner-facing errors (the hub shows them as written).
pub const SAY_UNREACHABLE: &str = "Could not reach the update server";
pub const SAY_REFUSED: &str = "The update did not pass its signature check, so it was not installed";
pub const SAY_BETA: &str = "That version is a beta and this copy follows the stable channel, so it was not installed";
pub const SAY_DISK: &str = "The update could not be saved. Check that the drive Paceline is on has free space";
pub const SAY_INSTALLED: &str = "That version is already on this PC";
pub const SAY_MOVED: &str = "Paceline changed its version during the download, so the download was dropped. The next check looks again";
const INSTALLED: &str = "already installed: ";
const MOVED: &str = "the version in use changed during the download of ";
/// Every failure to save a download starts with this.
pub const DISK_ERR: &str = "could not save the update";
/// Every network failure starts with this (curl and the fixture feed alike).
pub const NET_ERR: &str = "download failed";

/// One state line for the hub: what the updater is doing now. Written by whoever runs the check
/// (the engine's update thread, or `paceline update check` while the engine is off).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Status {
    /// checking | up_to_date | downloading | ready | waiting_game | waiting_jobs | applying | error | no_key
    pub state: String,
    /// With waiting_game: the game is closed, but what its hold had paused still waits for the quiet minute or is let go a
    /// few at a time. No state of its own: a window older than this engine takes one it does not know for "ready".
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub game_closed: bool,
    /// The update's version (downloading, ready, waiting_game, waiting_jobs, applying).
    pub version: String,
    /// 0 to 100 while downloading.
    pub progress: f64,
    /// "What's new" (plain_notes of the release text).
    pub notes: String,
    pub error: String,
    pub ts: u64,
}

pub fn status_path(root: &Path) -> PathBuf {
    root.join("state").join("update-status.json")
}
pub fn read_status(root: &Path) -> Status {
    fs::read_to_string(status_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}
pub fn write_status(root: &Path, s: &Status) {
    let _ = fs::create_dir_all(root.join("state"));
    let _ = crate::config::write_atomic(&status_path(root), &serde_json::to_string_pretty(s).unwrap());
}

/// The status a downloaded update waits in: ready, or waiting for the game to close.
pub fn ready_status(st: &UpdateState, gaming: bool, now: u64) -> Option<Status> {
    let v = st.ready.clone()?;
    Some(Status { state: if gaming { WAITING_GAME } else { READY }.into(), version: v, progress: 100.0, notes: st.ready_notes.clone(), ts: now, ..Default::default() })
}

/// The status to write at an engine start, if the saved one no longer holds: a waiting update is
/// ready; a copy without a release key says so (also with automatic checks off); a no_key line left
/// by an earlier copy goes once this one has a key; a line about a version is kept (up to date, with its notes) only when
/// that version is the one in use, and none newer was given up (after going back there is one, so nothing is claimed).
pub fn start_status(st: &UpdateState, said: &Status, key: &str, now: u64) -> Option<Status> {
    let state = |s: &str| Status { state: s.into(), ts: now, ..Default::default() };
    if let Some(s) = ready_status(st, false, now) {
        return Some(s);
    }
    if key.is_empty() {
        return Some(state(NO_KEY));
    }
    match said.state.as_str() {
        NO_KEY => Some(state("")),
        // a check that ended with the engine before this one (Restart to update or Go back do not wait for it)
        CHECKING | DOWNLOADING => Some(state("")),
        UP_TO_DATE if said.version == st.current => None,
        APPLYING | WAITING_GAME | WAITING_JOBS | READY if said.version == st.current && !st.gave_up_newer() => Some(Status { version: said.version.clone(), notes: said.notes.clone(), ..state(UP_TO_DATE) }),
        APPLYING | WAITING_GAME | WAITING_JOBS | READY | UP_TO_DATE => Some(state("")),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Gate {
    /// Nothing to apply, or nobody asked.
    Idle,
    /// Asked (Restart to update, or this start), but the owner is gaming: wait for the game to close.
    Wait,
    Apply,
}

/// An update is applied only when one is downloaded, it was asked for (Restart to update, or the
/// next engine start), and no game runs (engine::update_waits: a game in front, the game hold
/// holding, or its staged release still letting jobs go).
pub fn apply_gate(ready: bool, asked: bool, gaming: bool) -> Gate {
    match (ready && asked, gaming) {
        (false, _) => Gate::Idle,
        (true, true) => Gate::Wait,
        (true, false) => Gate::Apply,
    }
}

/// Switch to the downloaded update: it becomes current (N-1 kept), on probation for the launcher.
pub fn apply_ready(root: &Path) -> Result<Option<String>, String> {
    let _held = lock_state(root);
    let mut st = load_state(root);
    let Some(v) = st.ready.clone() else { return Ok(None) };
    if !app_dir(root, &v).is_dir() {
        st.ready = None;
        save_state(root, &st)?;
        return Err(format!("the downloaded update {v} is gone; check for updates again"));
    }
    if !st.current.is_empty() && st.current != v {
        complete_current(root, &st.current)?;
    }
    st.stage(&v);
    save_state(root, &st)?;
    prune(root, &st);
    Ok(Some(v))
}

/// Where releases are listed: GitHub's release API for update.repo, or PACELINE_UPDATE_FEED (a
/// file:// or https URL of the same JSON: probes and the fixture feed). Either way every file is
/// checked against the signed manifest and the pinned key.
pub fn feed_url(cfg: &crate::config::UpdateCfg) -> String {
    match std::env::var("PACELINE_UPDATE_FEED") {
        Ok(u) if !u.trim().is_empty() => u.trim().to_string(),
        _ => format!("https://api.github.com/repos/{}/releases?per_page=30", cfg.repo),
    }
}

/// The release public key: update.public_key when set, else the key built into this copy
/// (PACELINE_RELEASE_PUBKEY at build time: scripts/release.ps1).
pub fn release_key(cfg: &crate::config::UpdateCfg) -> String {
    if !cfg.public_key.is_empty() {
        return cfg.public_key.clone();
    }
    option_env!("PACELINE_RELEASE_PUBKEY").unwrap_or("").trim().to_string()
}

/// The network: GitHub (curl.exe) in the app, a fake feed in tests.
pub trait Net {
    fn get(&mut self, url: &str) -> Result<Vec<u8>, String>;
    /// A file download; `progress(bytes so far)` while it runs.
    fn get_file(&mut self, url: &str, progress: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
        let b = self.get(url)?;
        progress(b.len() as u64);
        Ok(b)
    }
}

/// A plain function as the network (tests).
pub struct FnNet<'a>(pub &'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>);
impl Net for FnNet<'_> {
    fn get(&mut self, url: &str) -> Result<Vec<u8>, String> {
        (self.0)(url)
    }
}

/// HTTPS (and file://) through the Windows curl.exe, hidden (no console window).
/// A file on its way is state\dl-<id> of the install.
pub struct Curl<'a>(pub &'a Path);

/// Checks running in this process, and the word to end them (the engine stops, or restarts into another version).
static CHECKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static STOPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Ends this engine's own check: its curl is stopped and what it had downloaded so far is removed. Waits 2 s at most.
pub fn stop_checks(root: &Path) {
    use std::sync::atomic::Ordering::SeqCst;
    STOPPING.store(true, SeqCst);
    if CHECKS.load(SeqCst) == 0 {
        return;
    }
    for _ in 0..40 {
        if CHECKS.load(SeqCst) == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let s = read_status(root);
    if s.state == CHECKING || s.state == DOWNLOADING {
        write_status(root, &Status { ts: s.ts, ..Default::default() });
    }
}
/// The engine's own check, in the background (main thread: stop_checks ends it).
pub fn engine_check(root: &Path, cfg: &crate::config::UpdateCfg, current: &Version, now: u64) -> Result<Option<Version>, String> {
    use std::sync::atomic::Ordering::SeqCst;
    CHECKS.fetch_add(1, SeqCst);
    let r = check_and_download(root, cfg, current, &mut Curl(root), now, &mut |s| {
        // once it is told to end, the line belongs to the engine (applying, stopped)
        if !STOPPING.load(SeqCst) {
            write_status(root, s)
        }
    });
    CHECKS.fetch_sub(1, SeqCst);
    r
}
/// A version folder that was replaced while its engine ran (`paceline install` of the same version). At the launcher's
/// start, with the state lock held.
pub fn clean_replaced(root: &Path) {
    for e in fs::read_dir(root.join("app")).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(".staging-old-") {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}
/// What a check that was killed left behind. Only with the one-check lock held.
fn clean_downloads(root: &Path) {
    let _held = lock_state(root); // no adopt is at work in .adopt-
    for (dir, start) in [(root.join("state"), "dl-"), (root.join("app"), ".staging-"), (root.join("app"), ".adopt-")] {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with(start) {
                let _ = if e.path().is_dir() { fs::remove_dir_all(e.path()) } else { fs::remove_file(e.path()) };
            }
        }
    }
}
/// curl's exit code when it cannot write the file: the drive is full, or the folder refuses it. The network is fine then.
const CURL_CANNOT_WRITE: i32 = 23;
impl Net for Curl<'_> {
    fn get(&mut self, url: &str) -> Result<Vec<u8>, String> {
        self.fetch(url, "300", &mut |_| {})
    }
    fn get_file(&mut self, url: &str, progress: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
        self.fetch(url, "900", progress)
    }
}
impl Curl<'_> {
    /// Also while the server has not answered yet: stop_checks ends the curl.
    fn fetch(&self, url: &str, max_secs: &str, progress: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
        let tmp = self.0.join("state").join(format!("dl-{}-{}", std::process::id(), hex(&random_bytes::<6>())));
        let mut child = crate::util::hidden("curl.exe")
            .args(["-fsSL", "--max-time", max_secs, "-A", "paceline-updater", "-o"])
            .arg(&tmp)
            .arg(url)
            .spawn()
            .map_err(|e| format!("{NET_ERR}: curl: {e}"))?;
        let code = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s.code(),
                Ok(None) if STOPPING.load(std::sync::atomic::Ordering::SeqCst) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => {}
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(format!("{NET_ERR}: {e}"));
                }
            }
            progress(fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0));
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        let b = match code {
            Some(0) => fs::read(&tmp).map_err(|e| format!("{DISK_ERR}: {e}")),
            Some(CURL_CANNOT_WRITE) => Err(format!("{DISK_ERR}: {url}")),
            _ => Err(format!("{NET_ERR}: {url}")),
        };
        let _ = fs::remove_file(&tmp);
        if let Ok(b) = &b {
            progress(b.len() as u64);
        }
        b
    }
}

pub fn curl_fetch(url: &str) -> Result<Vec<u8>, String> {
    let o = crate::util::hidden("curl.exe")
        .args(["-fsSL", "--max-time", "300", "-A", "paceline-updater", url])
        .output()
        .map_err(|e| format!("{NET_ERR}: curl: {e}"))?;
    if !o.status.success() {
        return Err(format!("{NET_ERR}: {url}"));
    }
    Ok(o.stdout)
}

/// `adopt` says no: these files stay out of use, and the app puts the version in use back into the install folder.
/// Any other error (a file another program holds) may pass, so nothing is put back.
pub const NOT_TAKEN: &str = "not taken over: ";
/// The app is older than the version in use (an update applied while it was closed): nothing to tell anyone.
pub const NOT_NEWER: &str = "not newer than the version in use: ";

/// The engine put in by hand answers with its version. This exe also starts the launcher, so one that does not run at all
/// would leave nobody to go back to the version before.
pub fn engine_answers(exe: &Path, ver: &str) -> Result<(), String> {
    let no = |why: String| Err(format!("{NOT_TAKEN}the engine of {ver} {why}"));
    let mut child = match crate::util::hidden(&exe.to_string_lossy()).arg("version").stdout(std::process::Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) if matches!(e.raw_os_error(), Some(2 | 3)) => return no("is missing (not unpacked, or removed by an antivirus)".into()),
        // held by another program: may pass
        Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => return Err(format!("paceline-engine.exe: {e}")),
        Err(e) => return no(format!("does not start: {e}")),
    };
    for _ in 0..300 {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            let out = child.wait_with_output().map_err(|e| e.to_string())?;
            let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return if said == ver { Ok(()) } else { no("does not start, or its file is of another version".into()) };
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    no("does not answer".into())
}

/// `tmp` takes the place of `dir` (app\<version>\) whole, or nothing changes: a folder that cannot be moved (its exe
/// runs) stays as it was.
fn swap_in(root: &Path, tmp: &Path, dir: &Path) -> std::io::Result<()> {
    let old = root.join("app").join(format!(".staging-old-{}", hex(&random_bytes::<6>())));
    let had = dir.exists();
    if had {
        fs::rename(dir, &old)?;
    }
    if let Err(e) = fs::rename(tmp, dir) {
        if had {
            let _ = fs::rename(&old, dir);
        }
        return Err(e);
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

/// Files of version `ver` put into the install folder by hand (a newer zip unpacked over it, `paceline install`): kept in
/// app\<ver>\ and made the version in use, on trial like a downloaded one; the one before stays as the previous version.
/// `asked` = by `paceline install`: any version. Not asked (the app found itself newer than the version in use): only a
/// newer one, and never one that was given up, whose exes can still be there when Paceline went back while the app was
/// closed.
pub fn adopt(root: &Path, from: &Path, ver: &str, asked: bool) -> Result<(), String> {
    let _held = lock_state(root);
    let mut st = load_state(root);
    if !asked && Version::parse(ver)? <= Version::parse(&st.current)? {
        return Err(format!("{NOT_NEWER}{ver}"));
    }
    if !asked && st.bad.iter().any(|b| b == ver) {
        return Err(format!("{NOT_TAKEN}version {ver} was given up before"));
    }
    let (dir, tmp) = (app_dir(root, ver), root.join("app").join(format!(".adopt-{ver}")));
    if from != dir {
        let _ = fs::remove_dir_all(&tmp);
        let r = take_files(root, from, &dir, &tmp, ver, &st.current).and_then(|_| swap_in(root, &tmp, &dir).map_err(|e| format!("{}: {e}", dir.display())));
        if let Err(e) = r {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
    }
    if st.current != ver {
        let old = std::mem::replace(&mut st.current, ver.to_string());
        st.previous = if !old.is_empty() && app_dir(root, &old).is_dir() { old } else { String::new() };
        st.pending = if st.previous.is_empty() { None } else { Some(ver.to_string()) };
        st.attempts = 0;
        st.ready = None;
        st.ready_notes.clear();
    }
    st.bad.retain(|b| b != ver);
    save_state(root, &st)?;
    prune(root, &st);
    Ok(())
}
/// The exes for app\<ver>\ gathered in `tmp`. The two an install needs must be there; the app and the plugins are kept
/// when they came along (else the ones this version already has), so going back brings all of them back.
fn take_files(root: &Path, from: &Path, dir: &Path, tmp: &Path, ver: &str, current: &str) -> Result<(), String> {
    fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
    for name in EXES {
        let needed = name == "paceline.exe" || name == "paceline-engine.exe";
        let src = [from.join(name), dir.join(name)].into_iter().find(|p| p.exists());
        match src {
            Some(p) => drop(fs::copy(&p, tmp.join(name)).map_err(|e| format!("{name}: {e}"))?),
            None if needed => return Err(format!("{NOT_TAKEN}{name} is missing in {}", from.display())),
            None => {}
        }
    }
    // the engine's exe holds its version: the same bytes as in the version in use = two versions mixed in this folder
    let engine = |d: &Path| fs::read(d.join("paceline-engine.exe")).ok();
    if !current.is_empty() && current != ver && engine(&app_dir(root, current)) == engine(tmp) {
        return Err(format!("{NOT_TAKEN}paceline-engine.exe here is the one of {current}, not {ver}; unpack the whole zip again"));
    }
    Ok(())
}

/// Go back to the previous version (UpdateState::rollback), saved.
pub fn go_back(root: &Path) -> Result<String, String> {
    let _held = lock_state(root);
    let mut st = load_state(root);
    let v = st.rollback()?;
    save_state(root, &st)?;
    Ok(v)
}

/// Verify the manifest, fetch and hash-check every file into a staging dir, then keep it as the
/// waiting update (`ready`). The current install is never touched: any failure leaves it as it was.
/// `from` = the version in use when the update was chosen: when it is another one at the end (applied or gone back
/// meanwhile), the download is dropped, or the next start would apply it over the owner's choice.
#[allow(clippy::too_many_arguments)]
pub fn download(root: &Path, from: &str, m: &Manifest, pubkey: &str, net: &mut dyn Net, sizes: &[(String, u64)], notes: &str, progress: &mut dyn FnMut(f64)) -> Result<Version, String> {
    let v = verify_manifest(m, pubkey)?;
    let tmp = root.join("app").join(format!(".staging-{v}"));
    let disk = |e: std::io::Error| format!("{DISK_ERR}: {e}");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(disk)?;
    let size = |n: &str| sizes.iter().find(|(a, _)| a == n).map(|(_, s)| *s).unwrap_or(0);
    let total: u64 = if m.files.iter().all(|f| size(&f.name) > 0) { m.files.iter().map(|f| size(&f.name)).sum() } else { 0 };
    let count = m.files.len() as f64;
    let mut done = 0u64;
    for (i, f) in m.files.iter().enumerate() {
        let mut each = |b: u64| {
            let p = if total > 0 { (done + b.min(size(&f.name))) as f64 / total as f64 } else { i as f64 / count };
            progress((p * 100.0).clamp(0.0, 99.0));
        };
        let r = net.get_file(&f.url, &mut each).and_then(|b| verify_file(&b, f).map(|_| b)).and_then(|b| fs::write(tmp.join(&f.name), b).map_err(disk));
        if let Err(e) = r {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
        done += size(&f.name);
    }
    let dir = app_dir(root, &v.to_string());
    let _held = lock_state(root);
    let mut st = load_state(root);
    if !from.is_empty() && st.current != from {
        let _ = fs::remove_dir_all(&tmp);
        return Err(format!("{MOVED}{v}"));
    }
    if st.current == v.to_string() {
        // already in use: never replaced
        let _ = fs::remove_dir_all(&tmp);
        return Err(format!("{INSTALLED}{v}"));
    }
    if let Err(e) = swap_in(root, &tmp, &dir) {
        let _ = fs::remove_dir_all(&tmp);
        return Err(disk(e));
    }
    if st.previous == v.to_string() {
        // an older version was put in by hand over this one: the one before is now the update that waits
        st.previous.clear();
    }
    st.ready = Some(v.to_string());
    st.ready_notes = plain_notes(notes);
    save_state(root, &st)?;
    prune(root, &st);
    progress(100.0);
    Ok(v)
}

/// Download, verify and switch at once (the CLI's tests and an install with no engine).
pub fn install(root: &Path, m: &Manifest, pubkey: &str, fetch: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Result<Version, String> {
    let v = download(root, &load_state(root).current, m, pubkey, &mut FnNet(fetch), &[], "", &mut |_| {})?;
    apply_ready(root)?;
    Ok(v)
}

/// The plain words for a failed check or download.
pub fn say_error(e: &str) -> &'static str {
    if e.starts_with(NET_ERR) {
        SAY_UNREACHABLE
    } else if e.starts_with(DISK_ERR) {
        SAY_DISK
    } else if e.starts_with(INSTALLED) {
        SAY_INSTALLED
    } else if e.starts_with(MOVED) {
        SAY_MOVED
    } else {
        SAY_REFUSED
    }
}

/// Check the feed and download the newest release on the channel, without applying it. Every
/// step is told to `emit` (the hub's state line): checking, then up to date, downloading n% and
/// ready, or error; without a release key only no_key. Returns the version now waiting, if any.
pub fn check_and_download(root: &Path, cfg: &crate::config::UpdateCfg, current: &Version, net: &mut dyn Net, now: u64, emit: &mut dyn FnMut(&Status)) -> Result<Option<Version>, String> {
    let said = read_status(root);
    let mut s = Status { state: CHECKING.into(), ts: now, ..Default::default() };
    let key = release_key(cfg);
    if key.is_empty() {
        s.state = NO_KEY.into();
        emit(&s);
        return Err("no release public key configured: updates are refused".into());
    }
    // one check at a time in an install (the engine's own and one typed in a console use the same folders): the second
    // waits here, then finds the download ready. Windows drops the lock when its process ends
    let _ = fs::create_dir_all(root.join("state"));
    let one = fs::OpenOptions::new().create(true).truncate(false).write(true).open(root.join("state").join("update-check.lock"));
    if let Ok(f) = &one {
        if f.lock().is_ok() {
            clean_downloads(root);
        }
    }
    emit(&s);
    let fail = |s: &mut Status, say: &str, e: String, emit: &mut dyn FnMut(&Status)| {
        s.state = ERROR.into();
        s.error = say.to_string();
        emit(s);
        Err(e)
    };
    let body = match net.get(&feed_url(cfg)) {
        Ok(b) => b,
        Err(e) => return fail(&mut s, SAY_UNREACHABLE, e, emit),
    };
    let rel = parse_github_releases(&String::from_utf8_lossy(&body));
    let st = {
        let _held = lock_state(root);
        let mut st = load_state(root);
        st.last_check = now;
        save_state(root, &st)?;
        st
    };
    let Some(r) = choose(current, st.channel(cfg), &rel, &st.bad) else {
        s.state = UP_TO_DATE.into();
        s.version = st.current.clone();
        // what is new in the version in use: whole, also when an older version that kept a few lines downloaded it
        s.notes = rel.iter().find(|r| r.version.to_string() == st.current).map(|r| plain_notes(&r.notes)).unwrap_or_else(|| if said.version == st.current { said.notes.clone() } else { String::new() });
        emit(&s);
        return Ok(None);
    };
    s.version = r.version.to_string();
    s.notes = plain_notes(&r.notes);
    if st.ready.as_deref() == Some(s.version.as_str()) && app_dir(root, &s.version).is_dir() {
        s.state = READY.into();
        s.progress = 100.0;
        emit(&s);
        return Ok(Some(r.version));
    }
    s.state = DOWNLOADING.into();
    emit(&s);
    let m: Manifest = match net.get(&r.manifest_url) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(m) => m,
            Err(e) => return fail(&mut s, SAY_REFUSED, format!("release.json: {e}"), emit),
        },
        Err(e) => return fail(&mut s, SAY_UNREACHABLE, e, emit),
    };
    if m.channel == "beta" && st.channel(cfg) != "beta" {
        // signed as beta, but the release page does not say prerelease: the signature decides
        return fail(&mut s, SAY_BETA, format!("{} is a beta and this copy follows stable", m.version), emit);
    }
    if Version::parse(&m.version).ok() != Some(r.version.clone()) {
        return fail(&mut s, SAY_REFUSED, "manifest version does not match the release tag".into(), emit);
    }
    let mut last = -1.0f64;
    let r2 = download(root, &st.current, &m, &key, net, &r.sizes, &r.notes, &mut |p| {
        if p.floor() != last {
            last = p.floor();
            s.progress = last;
            emit(&s);
        }
    });
    match r2 {
        Ok(v) => {
            s.state = READY.into();
            s.progress = 100.0;
            emit(&s);
            Ok(Some(v))
        }
        Err(e) => fail(&mut s, say_error(&e), e, emit),
    }
}

/// Signing key file sealed with the owner's passphrase (the owner types it; never stored).
#[derive(Serialize, Deserialize)]
pub struct KeyFile {
    pub format: String,
    pub salt: String,
    pub check: String,
    pub sealed: String,
    pub public_key: String,
}

fn stream(pass: &str, salt: &[u8]) -> [u8; 32] {
    let mut h = sha256(&[salt, pass.as_bytes()].concat());
    for _ in 0..KDF_ROUNDS {
        h = sha256(&[&h[..], pass.as_bytes()].concat());
    }
    h
}

pub fn seal_key(seed: &[u8; 32], pass: &str) -> String {
    let salt: [u8; 16] = random_bytes();
    let s = stream(pass, &salt);
    let sealed: Vec<u8> = seed.iter().zip(s.iter()).map(|(a, b)| a ^ b).collect();
    let k = KeyFile {
        format: "paceline-key/1".into(),
        salt: hex(&salt),
        check: hex(&sha256(seed)[..8]),
        sealed: hex(&sealed),
        public_key: crate::pack::public_key_hex(seed),
    };
    serde_json::to_string_pretty(&k).unwrap()
}

pub fn open_key(json: &str, pass: &str) -> Result<[u8; 32], String> {
    let k: KeyFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let s = stream(pass, &unhex(&k.salt)?);
    let sealed = unhex(&k.sealed)?;
    if sealed.len() != 32 {
        return Err("bad key file".into());
    }
    let mut seed = [0u8; 32];
    for i in 0..32 {
        seed[i] = sealed[i] ^ s[i];
    }
    if hex(&sha256(&seed)[..8]) != k.check {
        return Err("wrong passphrase".into());
    }
    // release.ps1 reads only the public half: it must be this key's
    if crate::pack::public_key_hex(&seed) != k.public_key {
        return Err("bad key file: its public_key is not this key's".into());
    }
    Ok(seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn version_order_and_channels() {
        assert!(v("1.0.0") > v("1.0.0-beta.10"));
        assert!(v("1.0.0-beta.10") > v("1.0.0-beta.2"));
        assert!(v("v1.2.0") > v("1.1.9"));
        assert!(Version::parse("1.2").is_err() && Version::parse("1.2.x").is_err() && Version::parse("1.0.0-").is_err());
        assert_eq!(v("1.2.3-rc.1").to_string(), "1.2.3-rc.1");
        let json = r#"[{"tag_name":"v1.1.0","prerelease":false,"draft":false,"assets":[{"name":"release.json","browser_download_url":"https://x/1.1.0"}]},
            {"tag_name":"v1.2.0-beta.1","prerelease":true,"assets":[{"name":"release.json","browser_download_url":"https://x/b"}]},
            {"tag_name":"v9.0.0","draft":true,"assets":[{"name":"release.json","browser_download_url":"https://x/d"}]},
            {"tag_name":"v1.3.0","prerelease":false,"assets":[]}]"#;
        let rel = parse_github_releases(json);
        assert_eq!(rel.len(), 2);
        assert_eq!(choose(&v("1.0.0"), "stable", &rel, &[]).unwrap().version, v("1.1.0"));
        assert_eq!(choose(&v("1.0.0"), "beta", &rel, &[]).unwrap().version, v("1.2.0-beta.1"));
        assert!(choose(&v("1.0.0"), "stable", &rel, &["1.1.0".into()]).is_none(), "bad versions are never offered");
        assert!(choose(&v("1.1.0"), "stable", &rel, &[]).is_none());
    }

    /// The whole release text, readable: nothing cut, no markdown mark left, what only looks like a mark kept.
    #[test]
    fn plain_notes_keep_every_line_without_marks() {
        let body = "# Paceline 0.2.0\r\n\r\nFirst **release** of *Paceline*: _process_ control.\r\n\r\n* Games page: see `*.exe` names\r\n- Plugins\r\n  - Memory (__frees__ standby)\r\n+ Updates itself\r\n1. one\r\n7\r\n8\r\n\r\n## Install ##\r\n\r\n```\r\npaceline.exe install  # once\r\n```\r\n> See [the guide](https://x.org/a_b_c) or <https://x.org>\r\n\r\n---\r\n\r\n### Known limits\r\n| a | b |\r\n|---|:-:|\r\n| 1 | **2** |\r\n2 * 3 * 4, file_name_x, 5 \\* 6 #7<br>\r\n- [x] done";
        let want = "Paceline 0.2.0\nFirst release of Paceline: process control.\n- Games page: see *.exe names\n- Plugins\n  - Memory (frees standby)\n- Updates itself\n1. one\n7\n8\n\nInstall\n  paceline.exe install  # once\nSee the guide (https://x.org/a_b_c) or https://x.org\n\nKnown limits\na | b\n1 | 2\n2 * 3 * 4, file_name_x, 5 * 6 #7\n- done";
        assert_eq!(plain_notes(body), want);
        assert_eq!((plain_notes(""), plain_notes("**")), (String::new(), "**".into()));
        assert_eq!(plain_notes(&"line\n".repeat(300)).lines().count(), 300, "no line is dropped");
    }

    fn manifest(seed: &[u8; 32], body: &[u8]) -> Manifest {
        let mut m = Manifest {
            format: MANIFEST_FORMAT.into(),
            version: "1.1.0".into(),
            channel: "stable".into(),
            files: vec![FileEntry { name: "paceline-engine.exe".into(), sha256: sha256_hex(body), url: "https://x/e".into() }],
            sig: String::new(),
        };
        sign_manifest(&mut m, seed);
        m
    }

    #[test]
    fn signed_install_and_forced_bad_update_rolls_back() {
        let root = crate::util::test_dir("updater");
        let seed = [3u8; 32];
        let pk = crate::pack::public_key_hex(&seed);
        let mut st = UpdateState { current: "1.0.0".into(), ..Default::default() };
        save_state(&root, &st).unwrap();
        fs::create_dir_all(app_dir(&root, "1.0.0")).unwrap();
        fs::create_dir_all(app_dir(&root, "0.9.0")).unwrap();
        let body = b"new engine".to_vec();
        let m = manifest(&seed, &body);
        // tampered manifest, wrong key, bad hash, unsafe name: all refused, install untouched
        let mut t = m.clone();
        t.version = "1.1.1".into();
        assert!(install(&root, &t, &pk, &mut |_| Ok(body.clone())).is_err());
        assert!(install(&root, &m, &crate::pack::public_key_hex(&[4u8; 32]), &mut |_| Ok(body.clone())).is_err());
        assert!(install(&root, &m, &pk, &mut |_| Ok(b"evil".to_vec())).unwrap_err().contains("hash mismatch"));
        let mut u = manifest(&seed, &body);
        u.files[0].name = "..\\x.exe".into();
        sign_manifest(&mut u, &seed);
        assert!(install(&root, &u, &pk, &mut |_| Ok(body.clone())).unwrap_err().contains("unsafe"));
        assert_eq!(load_state(&root).current, "1.0.0");
        assert!(!app_dir(&root, "1.1.0").exists());
        // good update installs, N-1 kept, older pruned
        assert_eq!(install(&root, &m, &pk, &mut |_| Ok(body.clone())).unwrap(), v("1.1.0"));
        assert_eq!(fs::read(app_dir(&root, "1.1.0").join("paceline-engine.exe")).unwrap(), body);
        assert!(app_dir(&root, "1.0.0").exists() && !app_dir(&root, "0.9.0").exists());
        st = load_state(&root);
        assert_eq!((st.current.as_str(), st.previous.as_str()), ("1.1.0", "1.0.0"));
        // forced-bad update: never reports healthy -> after MAX_ATTEMPTS launches, back to N-1
        assert_eq!(st.on_launch(), Launch::Probation("1.1.0".into()));
        assert_eq!(st.on_launch(), Launch::Probation("1.1.0".into()));
        assert_eq!(st.on_launch(), Launch::RolledBack { from: "1.1.0".into(), to: "1.0.0".into() });
        assert_eq!(st.bad, vec!["1.1.0".to_string()]);
        assert_eq!(st.on_launch(), Launch::Normal("1.0.0".into()));
        // a healthy update leaves probation
        let mut ok = UpdateState { current: "1.0.0".into(), ..Default::default() };
        ok.stage("1.2.0");
        assert_eq!(ok.on_launch(), Launch::Probation("1.2.0".into()));
        ok.on_healthy("1.2.0");
        assert_eq!(ok.on_launch(), Launch::Normal("1.2.0".into()));
        assert!(UpdateState::default().rollback().is_err());
    }

    #[test]
    fn launcher_fails_a_probation_build_that_exits_0_early_or_never_turns_healthy() {
        assert!(probation_failed(true, false, true, 3), "exit 0 before the health file");
        assert!(probation_failed(true, false, false, HEALTH_WINDOW_SECS), "no health file within the window");
        assert!(!probation_failed(true, false, false, HEALTH_WINDOW_SECS - 1));
        assert!(!probation_failed(true, true, true, 3), "healthy, then stopped: fine");
        assert!(!probation_failed(false, false, true, 3), "not on probation: a normal stop");
        // two such failed launches -> N-1, marked bad
        let mut st = UpdateState { current: "1.0.0".into(), ..Default::default() };
        st.stage("1.1.0");
        let mut last = st.on_launch();
        for _ in 0..5 {
            if !probation_failed(matches!(last, Launch::Probation(_)), false, true, 0) {
                break;
            }
            last = st.on_launch();
        }
        assert_eq!(last, Launch::RolledBack { from: "1.1.0".into(), to: "1.0.0".into() });
        assert_eq!(st.bad, vec!["1.1.0".to_string()]);
    }

    /// A local fake feed (GitHub's release list, release.json and the exe) drives every state the
    /// hub's Updates card shows: checking, up to date, downloading n%, ready, error (no server, a
    /// tampered file), waiting until the game closes; a download is never applied by itself.
    #[test]
    fn fake_feed_drives_every_state() {
        struct Fake {
            feed: String,
            m: Vec<u8>,
            body: Vec<u8>,
            up: bool,
            gets: u32,
        }
        impl Net for Fake {
            fn get(&mut self, url: &str) -> Result<Vec<u8>, String> {
                self.gets += 1;
                if !self.up {
                    return Err(format!("{NET_ERR}: {url}"));
                }
                match url {
                    "https://x/m" => Ok(self.m.clone()),
                    "https://x/e" => Ok(self.body.clone()),
                    u if u.contains("/releases") => Ok(self.feed.clone().into_bytes()),
                    _ => Err(format!("{NET_ERR}: {url}")),
                }
            }
            fn get_file(&mut self, url: &str, progress: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
                let b = self.get(url)?;
                progress(b.len() as u64 / 2);
                progress(b.len() as u64);
                Ok(b)
            }
        }
        let root = crate::util::test_dir("updater-states");
        let seed = [5u8; 32];
        let cfg = crate::config::UpdateCfg { public_key: crate::pack::public_key_hex(&seed), ..Default::default() };
        save_state(&root, &UpdateState { current: "1.0.0".into(), ..Default::default() }).unwrap();
        fs::create_dir_all(app_dir(&root, "1.0.0")).unwrap();
        let body = vec![7u8; 4096];
        let m = manifest(&seed, &body);
        let feed = r###"[{"tag_name":"v1.1.0","prerelease":false,"body":"## Faster start\n* fixes the **tray**","assets":[{"name":"release.json","size":10,"browser_download_url":"https://x/m"},{"name":"paceline-engine.exe","size":4096,"browser_download_url":"https://x/e"}]}]"###;
        let mut net = Fake { feed: feed.into(), m: serde_json::to_vec(&m).unwrap(), body: b"evil".to_vec(), up: false, gets: 0 };
        let run = |net: &mut Fake, cur: &str| {
            let mut seen: Vec<Status> = Vec::new();
            let r = check_and_download(&root, &cfg, &v(cur), net, 1000, &mut |s| seen.push(s.clone()));
            (r, seen)
        };
        let states = |seen: &[Status]| seen.iter().map(|s| s.state.clone()).collect::<Vec<_>>();
        // the version in use, up to date: its whole notes, also over a cut text an older version left
        {
            let own = crate::util::test_dir("updater-own-notes");
            save_state(&own, &UpdateState { current: "1.1.0".into(), ..Default::default() }).unwrap();
            write_status(&own, &Status { state: UP_TO_DATE.into(), version: "1.1.0".into(), notes: "Faster start\n...".into(), ..Default::default() });
            let (mut last, mut up) = (Status::default(), Fake { feed: net.feed.clone(), m: vec![], body: vec![], up: true, gets: 0 });
            let mut check = |net: &mut Fake| {
                check_and_download(&own, &cfg, &v("1.1.0"), net, 5, &mut |s| { last = s.clone(); write_status(&own, s) }).unwrap();
                (last.state.clone(), last.notes.clone())
            };
            assert_eq!(check(&mut up), (UP_TO_DATE.to_string(), "Faster start\n- fixes the tray".to_string()));
            up.feed = "[]".into();
            assert_eq!(check(&mut up).1, "Faster start\n- fixes the tray", "a feed without it keeps them");
        }
        // no server: checking, then the error in plain words
        let (r, seen) = run(&mut net, "1.0.0");
        assert!(r.is_err());
        assert_eq!(states(&seen), vec![CHECKING, ERROR]);
        assert_eq!(seen[1].error, SAY_UNREACHABLE);
        // nothing newer: up to date
        net.up = true;
        let (r, seen) = run(&mut net, "1.1.0");
        assert_eq!(r, Ok(None));
        assert_eq!(states(&seen), vec![CHECKING, UP_TO_DATE]);
        assert_eq!(load_state(&root).last_check, 1000);
        // a tampered exe: downloading, then refused; the install is untouched
        let (r, seen) = run(&mut net, "1.0.0");
        assert!(r.unwrap_err().contains("hash mismatch"));
        assert_eq!(seen.last().unwrap().state, ERROR);
        assert_eq!(seen.last().unwrap().error, SAY_REFUSED);
        assert!(seen.iter().any(|s| s.state == DOWNLOADING));
        assert_eq!(load_state(&root).ready, None);
        assert!(!app_dir(&root, "1.1.0").exists());
        // signed as beta on a release page that does not say prerelease: a stable copy refuses it
        let mut beta = m.clone();
        beta.channel = "beta".into();
        sign_manifest(&mut beta, &seed);
        let good = std::mem::replace(&mut net.m, serde_json::to_vec(&beta).unwrap());
        let (r, seen) = run(&mut net, "1.0.0");
        assert!(r.unwrap_err().contains("is a beta"));
        assert_eq!(seen.last().unwrap().error, SAY_BETA);
        assert_eq!(load_state(&root).ready, None);
        net.m = good;
        // the real file: downloading 0%, 50%, then ready with What's new; NOT applied
        net.body = body.clone();
        let (r, seen) = run(&mut net, "1.0.0");
        assert_eq!(r, Ok(Some(v("1.1.0"))));
        assert_eq!(states(&seen).first().map(|s| s.as_str()), Some(CHECKING));
        let pcts: Vec<f64> = seen.iter().filter(|s| s.state == DOWNLOADING).map(|s| s.progress).collect();
        assert!(pcts.contains(&0.0) && pcts.contains(&50.0), "progress {pcts:?}");
        let last = seen.last().unwrap();
        assert_eq!((last.state.as_str(), last.version.as_str(), last.progress), (READY, "1.1.0", 100.0));
        assert_eq!(last.notes, "Faster start\n- fixes the tray");
        let st = load_state(&root);
        assert_eq!((st.current.as_str(), st.ready.as_deref()), ("1.0.0", Some("1.1.0")), "downloaded, not applied");
        assert_eq!(fs::read(app_dir(&root, "1.1.0").join("paceline-engine.exe")).unwrap(), body);
        // checked again: ready at once, nothing downloaded twice
        let before = net.gets;
        let (_, seen) = run(&mut net, "1.0.0");
        assert_eq!(states(&seen), vec![CHECKING, READY]);
        assert_eq!(net.gets, before + 1, "only the release list is read");
        // gaming: Restart to update waits until the game closes
        assert_eq!(ready_status(&st, true, 5).unwrap().state, WAITING_GAME);
        assert_eq!(ready_status(&st, false, 5).unwrap().state, READY);
        assert_eq!(apply_gate(true, true, true), Gate::Wait);
        assert_eq!(apply_gate(true, true, false), Gate::Apply);
        assert_eq!(apply_gate(true, false, false), Gate::Idle, "never applied unasked");
        assert_eq!(apply_gate(false, true, false), Gate::Idle);
        // applied: current, on probation for the launcher, N-1 kept
        assert_eq!(apply_ready(&root), Ok(Some("1.1.0".into())));
        let st = load_state(&root);
        assert_eq!((st.current.as_str(), st.previous.as_str(), st.pending.as_deref(), st.ready.as_deref()), ("1.1.0", "1.0.0", Some("1.1.0"), None));
        assert_eq!(apply_ready(&root), Ok(None));
        // the owner's channel pick wins over the config's
        let mut pick = UpdateState::default();
        assert_eq!(pick.channel(&cfg), "stable");
        pick.channel = "beta".into();
        assert_eq!(pick.channel(&cfg), "beta");
    }

    /// Going back from an update brings back every exe of the old version, also in an install whose
    /// app\<current>\ held only the engine and the launcher.
    #[test]
    fn going_back_has_every_old_exe() {
        let root = crate::util::test_dir("updater-back");
        for d in [root.clone(), app_dir(&root, "1.1.0")] {
            fs::create_dir_all(&d).unwrap();
            for name in EXES {
                fs::write(d.join(name), if d == root { "old" } else { "new" }).unwrap();
            }
        }
        let old = app_dir(&root, "1.0.0");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("paceline-engine.exe"), "kept as it is").unwrap();
        save_state(&root, &UpdateState { current: "1.0.0".into(), ready: Some("1.1.0".into()), ..Default::default() }).unwrap();
        assert_eq!(apply_ready(&root), Ok(Some("1.1.0".into())));
        for name in EXES {
            let want = if name == "paceline-engine.exe" { "kept as it is" } else { "old" };
            assert_eq!(fs::read_to_string(old.join(name)).unwrap(), want, "{name}");
        }
        assert_eq!(load_state(&root).rollback(), Ok("1.0.0".into()));
        assert_eq!(fs::read_dir(&old).unwrap().count(), EXES.len(), "nothing half copied stays");
    }

    /// Go back with a newer update waiting ends on the previous version, also when that update's download ends after it.
    #[test]
    fn going_back_never_ends_on_a_waiting_update() {
        let root = crate::util::test_dir("updater-back-ready");
        let seed = [5u8; 32];
        let body = vec![7u8; 64];
        let m = manifest(&seed, &body);
        let key = crate::pack::public_key_hex(&seed);
        let on = UpdateState { current: "1.0.5".into(), previous: "1.0.0".into(), ..Default::default() };
        save_state(&root, &UpdateState { ready: Some("1.1.0".into()), ready_notes: "n".into(), ..on.clone() }).unwrap();
        assert_eq!(go_back(&root), Ok("1.0.0".into()));
        let st = load_state(&root);
        assert_eq!((st.current.as_str(), st.ready.clone(), st.ready_notes.as_str(), st.bad.clone()), ("1.0.0", None, "", vec!["1.0.5".to_string()]));
        assert_eq!(apply_ready(&root), Ok(None), "the next start has nothing to apply");
        // the download was running when the owner went back
        save_state(&root, &on).unwrap();
        let mut get = |_: &str| {
            go_back(&root).unwrap();
            Ok(body.clone())
        };
        let e = download(&root, "1.0.5", &m, &key, &mut FnNet(&mut get), &[], "", &mut |_| {}).unwrap_err();
        assert_eq!(say_error(&e), SAY_MOVED);
        assert_eq!(load_state(&root).ready, None);
        assert_eq!(apply_ready(&root), Ok(None));
        // the next check takes it again
        assert!(download(&root, "1.0.0", &m, &key, &mut FnNet(&mut |_: &str| Ok(body.clone())), &[], "", &mut |_| {}).is_ok());
        assert_eq!(load_state(&root).ready.as_deref(), Some("1.1.0"));
        let line = |s: &str| start_status(&UpdateState::default(), &Status { state: s.into(), ..Default::default() }, "k", 5).map(|s| s.state);
        assert_eq!((line(CHECKING).as_deref(), line(DOWNLOADING).as_deref()), (Some(""), Some("")), "a check that ended with its engine");
    }

    /// An older version put in by hand over a newer one: the check offers the newer one again, downloaded once.
    #[test]
    fn an_older_version_by_hand_gets_the_update_again() {
        let root = crate::util::test_dir("updater-older-by-hand");
        let seed = [5u8; 32];
        let cfg = crate::config::UpdateCfg { public_key: crate::pack::public_key_hex(&seed), ..Default::default() };
        for (d, text) in [(root.clone(), "older"), (app_dir(&root, "1.1.0"), "newer")] {
            fs::create_dir_all(&d).unwrap();
            for name in EXES {
                fs::write(d.join(name), text).unwrap();
            }
        }
        save_state(&root, &UpdateState { current: "1.1.0".into(), ..Default::default() }).unwrap();
        adopt(&root, &root, "1.0.0", true).unwrap();
        assert_eq!(load_state(&root).previous, "1.1.0");
        let body = vec![7u8; 4096];
        let m = serde_json::to_vec(&manifest(&seed, &body)).unwrap();
        let mut files = 0;
        for _ in 0..3 {
            let mut get = |url: &str| match url {
                "https://x/m" => Ok(m.clone()),
                "https://x/e" => {
                    files += 1;
                    Ok(body.clone())
                }
                _ => Ok(br#"[{"tag_name":"v1.1.0","prerelease":false,"body":"n","assets":[{"name":"release.json","browser_download_url":"https://x/m"}]}]"#.to_vec()),
            };
            assert_eq!(check_and_download(&root, &cfg, &v("1.0.0"), &mut FnNet(&mut get), 1, &mut |_| {}), Ok(Some(v("1.1.0"))));
        }
        assert_eq!(files, 1);
        assert_eq!(apply_ready(&root), Ok(Some("1.1.0".into())));
        let st = load_state(&root);
        assert_eq!((st.current.as_str(), st.previous.as_str()), ("1.1.0", "1.0.0"));
        assert_eq!(fs::read_dir(root.join("app")).unwrap().count(), 2, "nothing else is left in app");
    }

    /// A download curl cannot save (a full drive) is a disk error, not an unreachable server.
    #[test]
    fn a_file_that_cannot_be_saved_is_not_a_network_error() {
        let root = crate::util::test_dir("updater-cannot-save");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("feed"), "x").unwrap();
        let url = |f: &str| format!("file:///{}", root.join(f).to_string_lossy().replace('\\', "/"));
        // no state folder: curl has nowhere to write
        assert_eq!(say_error(&Curl(&root).get(&url("feed")).unwrap_err()), SAY_DISK);
        fs::create_dir_all(root.join("state")).unwrap();
        assert_eq!(Curl(&root).get(&url("feed")), Ok(b"x".to_vec()));
        assert_eq!(say_error(&Curl(&root).get(&url("none")).unwrap_err()), SAY_UNREACHABLE);
    }

    /// A version put in by hand becomes the one in use; the app's own start takes only a newer one that was not given up.
    #[test]
    fn a_version_put_in_by_hand_is_used() {
        let root = crate::util::test_dir("updater-by-hand");
        for (d, text) in [(root.clone(), "new"), (app_dir(&root, "1.0.0"), "old"), (app_dir(&root, "0.9.0"), "older")] {
            fs::create_dir_all(&d).unwrap();
            for name in EXES {
                fs::write(d.join(name), text).unwrap();
            }
        }
        let old = UpdateState { current: "1.0.0".into(), previous: "0.9.0".into(), ready: Some("1.0.5".into()), ..Default::default() };
        save_state(&root, &old).unwrap();
        for v in ["1.0.0", "0.9.5"] {
            assert!(adopt(&root, &root, v, false).unwrap_err().starts_with(NOT_NEWER), "{v} is not newer");
        }
        save_state(&root, &UpdateState { bad: vec!["1.2.0".into()], ..old.clone() }).unwrap();
        assert!(adopt(&root, &root, "1.2.0", false).unwrap_err().starts_with(NOT_TAKEN), "given up: not taken again by itself");
        assert_eq!(load_state(&root).current, "1.0.0");
        adopt(&root, &root, "1.2.0", true).unwrap();
        let st = load_state(&root);
        assert_eq!((st.current.as_str(), st.previous.as_str(), st.ready.clone(), st.bad.len()), ("1.2.0", "1.0.0", None, 0));
        assert_eq!(st.pending.as_deref(), Some("1.2.0"), "on trial: goes back by itself when its engine does not start");
        for name in EXES {
            assert_eq!(fs::read_to_string(app_dir(&root, "1.2.0").join(name)).unwrap(), "new");
            assert_eq!(fs::read_to_string(app_dir(&root, "1.0.0").join(name)).unwrap(), "old");
        }
        assert!(!app_dir(&root, "0.9.0").exists());
        assert_eq!(go_back(&root), Ok("1.0.0".into()));
        // one exe missing or of the version in use: nothing is taken, and app\1.3.0 is not left half made
        fs::write(root.join("paceline-engine.exe"), "old").unwrap();
        let before = load_state(&root);
        assert!(adopt(&root, &root, "1.3.0", false).unwrap_err().starts_with(NOT_TAKEN), "two versions mixed");
        fs::remove_file(root.join("paceline-engine.exe")).unwrap();
        assert!(adopt(&root, &root, "1.3.0", false).unwrap_err().starts_with(NOT_TAKEN), "no engine");
        assert!(engine_answers(&root.join("paceline-engine.exe"), "1.3.0").unwrap_err().starts_with(NOT_TAKEN), "the version in use is put back");
        assert_eq!(load_state(&root), before);
        assert!(!app_dir(&root, "1.3.0").exists() && !root.join("app").join(".adopt-1.3.0").exists());
        // an engine file that is no program, or a program that is not this version's engine
        fs::write(root.join("paceline-engine.exe"), "not a program").unwrap();
        assert!(engine_answers(&root.join("paceline-engine.exe"), "1.3.0").unwrap_err().starts_with(NOT_TAKEN));
        assert!(engine_answers(Path::new(r"C:\Windows\System32\where.exe"), "1.3.0").unwrap_err().starts_with(NOT_TAKEN));
        // a check that was killed leaves files; the next one removes them
        fs::create_dir_all(root.join("app").join(".staging-9.9.9")).unwrap();
        fs::write(root.join("state").join("dl-1-ab"), "x").unwrap();
        clean_downloads(&root);
        assert!(!root.join("app").join(".staging-9.9.9").exists() && !root.join("state").join("dl-1-ab").exists());
        assert!(state_path(&root).exists() && app_dir(&root, "1.0.0").exists());
    }

    /// The engine's check and one typed in a console at the same moment: one download, both end at ready.
    #[test]
    fn two_checks_at_once_download_once() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        let root = crate::util::test_dir("updater-two-checks");
        let seed = [5u8; 32];
        let cfg = crate::config::UpdateCfg { public_key: crate::pack::public_key_hex(&seed), ..Default::default() };
        save_state(&root, &UpdateState { current: "1.0.0".into(), ..Default::default() }).unwrap();
        let body = vec![7u8; 4096];
        let m = serde_json::to_vec(&manifest(&seed, &body)).unwrap();
        let feed = r#"[{"tag_name":"v1.1.0","prerelease":false,"body":"n","assets":[{"name":"release.json","browser_download_url":"https://x/m"}]}]"#;
        let (files, go) = (AtomicU32::new(0), std::sync::Barrier::new(4));
        std::thread::scope(|t| {
            for _ in 0..4 {
                t.spawn(|| {
                    let mut get = |url: &str| match url {
                        "https://x/m" => Ok(m.clone()),
                        "https://x/e" => {
                            files.fetch_add(1, SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(200));
                            Ok(body.clone())
                        }
                        _ => Ok(feed.as_bytes().to_vec()),
                    };
                    let mut last = Status::default();
                    go.wait();
                    let r = check_and_download(&root, &cfg, &v("1.0.0"), &mut FnNet(&mut get), 1, &mut |s| last = s.clone());
                    assert_eq!(r, Ok(Some(v("1.1.0"))));
                    assert_eq!(last.state, READY);
                });
            }
        });
        assert_eq!(files.load(SeqCst), 1);
        assert_eq!(say_error(&format!("{DISK_ERR}: os error 112")), SAY_DISK);
    }

    /// No release key is its own state, never an error to try again; it goes once a copy has a key.
    #[test]
    fn no_release_key_is_its_own_state() {
        let root = crate::util::test_dir("updater-no-key");
        if option_env!("PACELINE_RELEASE_PUBKEY").is_none() {
            let (mut seen, mut gets) = (Vec::new(), 0);
            let mut feed = |_: &str| {
                gets += 1;
                Err(NET_ERR.to_string())
            };
            let r = check_and_download(&root, &crate::config::UpdateCfg::default(), &v("1.0.0"), &mut FnNet(&mut feed), 1, &mut |s| seen.push(s.clone()));
            assert!(r.is_err());
            assert_eq!(seen, vec![Status { state: NO_KEY.into(), ts: 1, ..Default::default() }]);
            assert_eq!(gets, 0, "nothing is asked of the server");
        }
        let said = |s: &str| Status { state: s.into(), notes: "n".into(), ..Default::default() };
        let at = |st: &UpdateState, s: &str, key: &str| start_status(st, &said(s), key, 5).map(|s| s.state);
        let none = UpdateState::default();
        for s in ["", ERROR, UP_TO_DATE, APPLYING, NO_KEY] {
            assert_eq!(at(&none, s, "").as_deref(), Some(NO_KEY), "no key at start, saved {s:?}");
        }
        assert_eq!(at(&none, NO_KEY, "k").as_deref(), Some(""), "a keyed copy starts as not checked yet");
        assert_eq!(start_status(&none, &said(APPLYING), "k", 5), Some(Status { state: UP_TO_DATE.into(), notes: "n".into(), ts: 5, ..Default::default() }));
        assert_eq!(at(&none, ERROR, "k"), None);
        // a line about a version stays only when that version is the one in use
        let on = |cur: &str, s: &str| start_status(&UpdateState { current: cur.into(), ..Default::default() }, &Status { version: "1.1.0".into(), ..said(s) }, "k", 5).map(|s| (s.state, s.notes));
        for s in [READY, WAITING_GAME, WAITING_JOBS, APPLYING, UP_TO_DATE] {
            assert_eq!(on("1.0.0", s), Some(("".into(), "".into())), "{s} of another version");
        }
        for s in [READY, APPLYING] {
            assert_eq!(on("1.1.0", s), Some((UP_TO_DATE.into(), "n".into())), "{s}, now in use");
        }
        assert_eq!(on("1.1.0", UP_TO_DATE), None);
        let back = UpdateState { current: "1.1.0".into(), bad: vec!["1.2.0".into()], ..Default::default() };
        assert_eq!(start_status(&back, &Status { version: "1.1.0".into(), ..said(APPLYING) }, "k", 5).unwrap().state, "", "gone back: not called up to date");
        // stopped on request, however often, is not a failed try
        let mut st = UpdateState { current: "1.0.0".into(), ..Default::default() };
        st.stage("1.1.0");
        for _ in 0..5 {
            assert_eq!(st.on_launch(), Launch::Probation("1.1.0".into()));
            st.on_stopped("1.1.0");
        }
        let ready = UpdateState { ready: Some("1.1.0".into()), ..Default::default() };
        assert_eq!(at(&ready, NO_KEY, "").as_deref(), Some(READY));
    }

    #[test]
    fn old_state_files_still_load() {
        let root = crate::util::test_dir("updater-old-state");
        fs::create_dir_all(root.join("state")).unwrap();
        fs::write(state_path(&root), r#"{"current":"0.1.0","previous":"","pending":null,"attempts":0,"bad":[],"last_check":5}"#).unwrap();
        let st = load_state(&root);
        assert_eq!((st.current.as_str(), st.last_check, st.ready.clone(), st.auto_off), ("0.1.0", 5, None, false));
    }

    #[test]
    fn key_file_needs_the_passphrase() {
        let seed = [9u8; 32];
        let k = seal_key(&seed, "correct horse");
        assert!(!k.contains(&hex(&seed)));
        assert_eq!(open_key(&k, "correct horse").unwrap(), seed);
        assert_eq!(open_key(&k, "wrong").unwrap_err(), "wrong passphrase");
    }
}
