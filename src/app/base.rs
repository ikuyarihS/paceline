//! What every part of the app uses: its folder and root, app.log, data\app.json, small JSON readers.
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The folder this exe is in (the install folder).
pub fn dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).unwrap_or_default()
}
/// Where data\ and state\ are: PACELINE_ROOT, else the exe's folder.
pub fn root() -> PathBuf {
    std::env::var("PACELINE_ROOT").ok().filter(|r| !r.is_empty()).map(PathBuf::from).unwrap_or_else(dir)
}
/// This app runs from the install root itself (an update may change the folder's exes).
pub fn is_root() -> bool {
    same_folder(&root(), &dir())
}
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    n(a) == n(b)
}
/// A probe's copy: it shows no message on the owner's screen.
pub fn is_test() -> bool {
    std::env::var("PACELINE_INSTANCE").is_ok_and(|s| !s.is_empty())
}

/// `YYYY-MM-DD HH:MM:SS`, local time.
pub fn stamp(secs: u64) -> String {
    let s = (secs as i64 + paceline::util::local_offset_secs(secs)).rem_euclid(86_400);
    format!("{} {:02}:{:02}:{:02}", paceline::util::local_day_string(secs), s / 3600, s / 60 % 60, s % 60)
}
/// One line per event in <root>\data\app.log. Kept under 1 MB: the older half goes.
pub fn log(line: &str) {
    let p = root().join("data").join("app.log");
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 1 << 20) {
        if let Ok(b) = std::fs::read(&p) {
            let cut = b.len() / 2 + b[b.len() / 2..].iter().position(|c| *c == b'\n').map_or(0, |i| i + 1);
            let _ = std::fs::write(&p, &b[cut..]);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(&p) {
        let _ = f.write_all(format!("{} {line}\r\n", stamp(paceline::util::now_secs())).as_bytes());
    }
}

/// A JSON file that may be held or half gone: None when it cannot be read as JSON now.
pub fn json(p: &Path) -> Option<Value> {
    serde_json::from_str(paceline::util::strip_bom(&std::fs::read_to_string(p).ok()?)).ok()
}
pub fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
pub fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// A port from data\config.json (`view` or `bus`), else the default.
pub fn port(part: &str, default: u16) -> u16 {
    json(&root().join("data").join("config.json")).and_then(|c| c[part]["port"].as_u64()).filter(|p| (1024..=65535).contains(p)).map_or(default, |p| p as u16)
}
pub fn view_port() -> u16 {
    port("view", 47610)
}
pub fn bus_port() -> u16 {
    port("bus", 47611)
}

/// data\app.json now; None = it is there and cannot be read (keep what you knew, never "no choice").
pub fn app_json() -> Option<Value> {
    paceline::startup::read_app_json(&paceline::startup::choice_path(&root())).ok()
}
/// Changes app.json under the mutex every writer takes; `change` returns whether to write.
pub fn update_app_json(change: impl FnOnce(&mut Value) -> bool) -> bool {
    match paceline::startup::update_app_json(&root(), change) {
        Ok(b) => b,
        Err(e) => {
            log(&format!("app.json: {e}"));
            false
        }
    }
}

/// `n`: "3 changes", "1 change".
pub fn ids(names: &str) -> Vec<u16> {
    paceline::kin::wide(names)
}
