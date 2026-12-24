//! "Start with Windows": one value in the user's Run key, the same way auto-fan-curve does it.
//! No scheduled task. The value starts the desktop app in the tray (`PacelineApp.exe --tray`),
//! which starts the GUI-subsystem engine exe (`paceline-engine.exe run`) when no engine runs, so
//! no console window opens at sign-in and the tray icon is the app's (the engine draws none).
//! An install without the app falls back to starting the engine starter directly.
use std::path::Path;

pub const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
/// The Run key Paceline reads and writes: RUN_KEY, or PACELINE_RUN_KEY (an HKCU path) so the
/// sign-in probe (probes/s7-signin-run-value.ps1) never touches the owner's real Run key.
/// The desktop app writes through the same code.
pub fn run_key() -> String {
    match std::env::var("PACELINE_RUN_KEY") {
        Ok(k) if k.to_ascii_uppercase().starts_with("HKCU\\") => k,
        _ => RUN_KEY.to_string(),
    }
}
pub const VALUE: &str = "Paceline";
/// Explorer's per-value startup approval (what Task Manager's Startup apps tab writes): a
/// REG_BINARY named like the Run value, first byte 02 = enabled, 03 = disabled by the owner.
pub const APPROVED_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// The enabled value as Task Manager writes it: 02 then 11 zero bytes.
pub const APPROVED_ON: &str = "020000000000000000000000";
/// The approval key Paceline reads and writes: APPROVED_KEY, or PACELINE_APPROVED_KEY (an HKCU
/// path). A test Run key (PACELINE_RUN_KEY) without one gets its own sibling `<run key>Approved`,
/// so a probe never touches the owner's StartupApproved key. The desktop app does the same.
pub fn approved_key() -> String {
    match std::env::var("PACELINE_APPROVED_KEY") {
        Ok(k) if k.to_ascii_uppercase().starts_with("HKCU\\") => k,
        _ if run_key() != RUN_KEY => format!("{}Approved", run_key()),
        _ => APPROVED_KEY.to_string(),
    }
}
/// The desktop app (src/app) in the install root.
pub const APP_EXE: &str = "PacelineApp.exe";

/// The Run value data for an install root: `"<root>\PacelineApp.exe" --tray` when the app is
/// there, else `"<root>\paceline-engine.exe" run`.
pub fn command_for(root: &Path) -> String {
    let app = root.join(APP_EXE);
    if app.exists() {
        format!("\"{}\" --tray", app.display())
    } else {
        legacy_command(root)
    }
}

/// The Run value's data as `reg query` prints it (`    Paceline    REG_SZ    <data>`; REG_EXPAND_SZ too).
pub fn parse_query(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let t = l.trim_start();
        let rest = t.strip_prefix(VALUE)?.trim_start();
        let data = rest.strip_prefix("REG_EXPAND_SZ").or_else(|| rest.strip_prefix("REG_SZ"))?;
        Some(data.trim().to_string())
    })
}

/// The Paceline Run value's data, None when there is none.
pub fn current() -> Result<Option<String>, String> {
    let o = crate::util::hidden("reg.exe").args(["query", &run_key(), "/v", VALUE]).output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Ok(None);
    }
    Ok(parse_query(&String::from_utf8_lossy(&o.stdout)))
}

/// True when the Run key holds the Paceline value (of any type, so `startup off` removes it).
pub fn is_on() -> Result<bool, String> {
    let o = crate::util::hidden("reg.exe").args(["query", &run_key(), "/v", VALUE]).output().map_err(|e| e.to_string())?;
    Ok(o.status.success())
}

/// The owner's Start with Windows choice, shared with the desktop app (it reads and
/// writes the same key): `<root>\data\app.json` "startWithWindows". an off
/// from the view or the CLI must also be the app's choice, or the app's start writes the value back.
pub fn choice_path(root: &Path) -> std::path::PathBuf {
    root.join("data").join("app.json")
}

/// Stores the choice (other keys of app.json kept, also when a hand edit or PowerShell wrote it with
/// a UTF-8 BOM; temp file then rename, so a crash never leaves a half file).
/// rt gate blocker 2: the app, the engine and a 0.3.0 app (ui/AppJson.cs) all write this file. Each takes the
/// same named mutex (`Local\PacelineAppJson`) around the whole read-modify-write, read strictly
/// (a file that is there but cannot be read now is retried, never taken as empty), write a
/// unique temp file and retry the rename while a reader holds the file, so none loses the
/// others' keys (the app's pacelineOn, dismissed, updateNotified).
pub fn save_choice(on: bool, root: &Path) -> Result<(), String> {
    update_app_json(root, |o| {
        o["startWithWindows"] = serde_json::json!(on);
        true
    })
    .map(|_| ())
}
/// One read-modify-write of app.json, as described above; `change` returns whether to write.
pub fn update_app_json(root: &Path, change: impl FnOnce(&mut serde_json::Value) -> bool) -> Result<bool, String> {
    let p = choice_path(root);
    crate::util::with_named_mutex(APP_JSON_MUTEX, std::time::Duration::from_secs(5), || {
        sweep_stale_temps(&p);
        let mut o = read_app_json(&p)?;
        if !change(&mut o) {
            return Ok(false);
        }
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = p.with_extension(format!("json.{}.{}.tmp", std::process::id(), crate::util::now_secs()));
        std::fs::write(&tmp, serde_json::to_string_pretty(&o).unwrap()).map_err(|e| e.to_string())?;
        crate::util::rename_retry(&tmp, &p).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        Ok(true)
    })
}

/// a writer killed between its temp write and the rename leaves
/// `app.json.<pid>.<...>.tmp`. Every write (under the mutex) removes the ones older than
/// `STALE_TMP_SECS`; a younger one may belong to a writer at work and is kept. Twin of
/// ui/AppJson.cs SweepStaleTemps.
pub const STALE_TMP_SECS: u64 = 30;
fn sweep_stale_temps(p: &Path) {
    let (Some(dir), Some(name)) = (p.parent(), p.file_name().and_then(|n| n.to_str())) else { return };
    let prefix = format!("{name}.");
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !(n.starts_with(&prefix) && n.ends_with(".tmp")) {
            continue;
        }
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() >= STALE_TMP_SECS);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The mutex every writer of app.json holds (ui/AppJson.cs of 0.3.0 uses the same name).
pub const APP_JSON_MUTEX: &str = "Local\\PacelineAppJson";

/// app.json as an object: missing = `{}`; there but unreadable for 1 s (held, being replaced) =
/// an error, never `{}` (writing `{}` back would drop every other key); not JSON = `{}` (a
/// broken hand edit, the old behaviour).
pub fn read_app_json(p: &Path) -> Result<serde_json::Value, String> {
    let mut last = String::new();
    for _ in 0..40 {
        match std::fs::read_to_string(p) {
            Ok(s) => {
                return Ok(serde_json::from_str::<serde_json::Value>(crate::util::strip_bom(&s)).ok().filter(|v| v.is_object()).unwrap_or_else(|| serde_json::json!({})));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(serde_json::json!({})),
            Err(e) => {
                last = e.to_string();
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
    Err(format!("app.json could not be read ({last}); nothing written"))
}

/// The owner's switch (view, CLI, install, uninstall): stores the choice for the app, then writes
/// (on) or removes (off) this root's Run value. For the app too (set_app): on never
/// overwrites a value that starts another folder, and off removes only this root's value.
/// Turning on also marks the value enabled in StartupApproved\Run (02, as Task Manager does; a
/// 03 the owner set in Task Manager goes back to 02, since turning it on here is the newer
/// choice); off removes that entry with this root's Run value. Other values are never touched.
pub fn set(on: bool, root: &Path) -> Result<(), String> {
    save_choice(on, root)?;
    if on {
        if let Some(cur) = current()? {
            if !owns(Some(&cur), root) {
                return Err(format!("left alone: the Run value starts another folder ({cur})"));
            }
        }
        write_value(true, root)?;
        approve_at(&approved_key())
    } else {
        // the approval entry goes only with this root's own value (or when no value is left):
        // another folder's value keeps its approval
        let cur = current()?;
        if cur.is_some() && !owns(cur.as_deref(), root) {
            return Ok(());
        }
        write_value(false, root)?;
        unapprove_at(&approved_key())
    }
}

/// The approval bytes as `reg query` prints them (`    Paceline    REG_BINARY    0300...`), upper case hex.
pub fn parse_approval(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let rest = l.trim_start().strip_prefix(VALUE)?.trim_start();
        Some(rest.strip_prefix("REG_BINARY")?.trim().to_ascii_uppercase())
    })
}

/// The Paceline approval entry under `key`, None when there is none.
pub fn approval_at(key: &str) -> Result<Option<String>, String> {
    let o = crate::util::hidden("reg.exe").args(["query", key, "/v", VALUE]).output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Ok(None);
    }
    Ok(parse_approval(&String::from_utf8_lossy(&o.stdout)))
}

/// Writes the enabled approval (02 + 11 zero bytes) for the Paceline value under `key`.
pub fn approve_at(key: &str) -> Result<(), String> {
    let o = crate::util::hidden("reg.exe").args(["add", key, "/v", VALUE, "/t", "REG_BINARY", "/d", APPROVED_ON, "/f"]).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("startup approval not written: {}", String::from_utf8_lossy(&o.stderr).trim()))
    }
}

/// Removes the Paceline approval entry under `key`; none there is not an error.
pub fn unapprove_at(key: &str) -> Result<(), String> {
    if approval_at(key)?.is_none() {
        return Ok(());
    }
    let o = crate::util::hidden("reg.exe").args(["delete", key, "/v", VALUE, "/f"]).output().map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("startup approval not removed: {}", String::from_utf8_lossy(&o.stderr).trim()))
    }
}

/// An install: paceline.exe and paceline-engine.exe are next to the app.
pub fn is_install(dir: &Path) -> bool {
    dir.join("paceline.exe").exists() && dir.join("paceline-engine.exe").exists()
}
/// The owner's stored choice; None when there is none, or when the file cannot be read now.
pub fn choice(root: &Path) -> Option<bool> {
    read_app_json(&choice_path(root)).ok()?["startWithWindows"].as_bool()
}
/// The app's switch: the choice is stored in `root`, the value starts the app in `dir`. Returns whether it is on now
/// (another folder's value is left alone: then it stays as it was).
pub fn set_app(on: bool, root: &Path, dir: &Path) -> Result<bool, String> {
    save_choice(on, root)?;
    let cur = current()?;
    if cur.is_none() || owns(cur.as_deref(), dir) {
        write_value(on, dir)?;
        if on { approve_at(&approved_key())? } else { unapprove_at(&approved_key())? }
    }
    is_on_for(dir)
}
/// At app start: an "on" choice (or no choice, in an install) makes sure the value is there. Returns what it did, for
/// the log line; None when nothing was needed. A 03 in the approval (disabled in Task Manager) is the owner's: left.
pub fn heal(root: &Path, dir: &Path) -> Result<Option<String>, String> {
    let known = read_app_json(&choice_path(root))?;
    if !known["startWithWindows"].as_bool().unwrap_or_else(|| is_install(dir)) {
        return Ok(None);
    }
    let cur = current()?;
    if cur.is_some() && !owns(cur.as_deref(), dir) {
        return Ok(Some(format!("left alone: the Run value starts another folder ({})", cur.unwrap_or_default())));
    }
    let mut did = Vec::new();
    if !cur.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&command_for(dir))) {
        write_value(true, dir)?;
        did.push(if cur.is_none() { "written (it was missing)".to_string() } else { "pointed at the app (it started the engine starter)".to_string() });
    }
    match approval_at(&approved_key())? {
        None => {
            approve_at(&approved_key())?;
            did.push("startup approval written (enabled; there was no entry)".into());
        }
        Some(a) if u8::from_str_radix(a.get(..2).unwrap_or(""), 16).is_ok_and(|b| b & 1 == 1) => {
            did.push(format!("disabled in Task Manager (StartupApproved {}): left as it is; turn it on in Paceline to enable it", &a[..2]));
        }
        Some(_) => {}
    }
    Ok((!did.is_empty()).then(|| did.join("; ")))
}

/// Writes (on) or removes (off) the Run value. Removing a value that is not there is not an error.
fn write_value(on: bool, root: &Path) -> Result<(), String> {
    let o = if on {
        let cmd = command_for(root);
        crate::util::hidden("reg.exe").args(["add", &run_key(), "/v", VALUE, "/t", "REG_SZ", "/d", &cmd, "/f"]).output()
    } else {
        // only this root's own value is removed: an engine, CLI or probe of another folder (a
        // scratch root, a dev build) never turns off the owner's Start with Windows
        if !is_on()? || !owns(current()?.as_deref(), root) {
            return Ok(());
        }
        crate::util::hidden("reg.exe").args(["delete", &run_key(), "/v", VALUE, "/f"]).output()
    }
    .map_err(|e| e.to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&o.stderr).trim().to_string())
    }
}

/// True when the Run value starts this root's app or engine starter (either form, any case).
pub fn owns(current: Option<&str>, root: &Path) -> bool {
    let Some(cur) = current else { return false };
    let cur = cur.trim().trim_start_matches('"').to_ascii_lowercase();
    [root.join(APP_EXE), root.join("paceline-engine.exe")].iter().any(|p| cur.starts_with(&p.display().to_string().to_ascii_lowercase()))
}

/// On for this root: the Run value exists and starts this root's app or engine starter.
pub fn is_on_for(root: &Path) -> Result<bool, String> {
    Ok(owns(current()?.as_deref(), root))
}

/// The command an install of this root wrote before the desktop app existed.
pub fn legacy_command(root: &Path) -> String {
    format!("\"{}\" run", root.join("paceline-engine.exe").display())
}

/// True only when the Run value is this root's own legacy engine-starter command and this root
/// now has the app: a value naming any other root or command (another install, a hand edit, a
/// test engine on a scratch root) is never touched.
pub fn should_repoint(current: Option<&str>, root: &Path) -> bool {
    match current {
        Some(cur) => cur.eq_ignore_ascii_case(&legacy_command(root)) && root.join(APP_EXE).exists(),
        None => false,
    }
}

/// At engine start: this root's own legacy value (`"<root>\paceline-engine.exe" run`) is pointed
/// at the app once the app is in the root (should_repoint). Off stays off. Returns true when it
/// rewrote the value.
pub fn refresh(root: &Path) -> Result<bool, String> {
    let cur = current()?;
    if should_repoint(cur.as_deref(), root) {
        write_value(true, root).map(|_| true)
    } else {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// (probes/s26-appjson-temp-sweep.ps1): a writer killed between its temp
    /// write and the rename leaves app.json.<pid>.<...>.tmp; the next write removes the ones older
    /// than 30 s and keeps a fresh one (a writer at work), and keeps every key.
    #[test]
    fn a_killed_writers_temp_files_are_swept() {
        let root = crate::util::test_dir("startup-tmp-sweep");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("app.json"), r#"{"pacelineOn":false,"dismissed":["k"]}"#).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        for n in ["app.json.111.aaa.tmp", "app.json.222.bbb.tmp"] {
            std::fs::write(data.join(n), "{}").unwrap();
            std::fs::OpenOptions::new().write(true).open(data.join(n)).unwrap().set_modified(old).unwrap();
        }
        std::fs::write(data.join("app.json.333.ccc.tmp"), "{}").unwrap();
        save_choice(true, &root).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&data)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|n| n.starts_with("app.json.") && n.ends_with(".tmp"))
            .collect();
        left.sort();
        let o: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("app.json")).unwrap()).unwrap();
        let keys = o["pacelineOn"] == serde_json::json!(false) && o["dismissed"] == serde_json::json!(["k"]) && o["startWithWindows"] == serde_json::json!(true);
        println!("rust temp files left: {} | keys kept: {keys}", left.join(", "));
        assert_eq!(left, vec!["app.json.333.ccc.tmp".to_string()]);
        assert!(keys);
    }
    #[test]
    fn command_starts_the_app_in_the_tray_when_it_is_installed() {
        let root = crate::util::test_dir("startup-cmd");
        std::fs::create_dir_all(&root).unwrap();
        // no app in the root: the engine starter, as before
        assert_eq!(command_for(&root), format!("\"{}\" run", root.join("paceline-engine.exe").display()));
        std::fs::write(root.join(APP_EXE), b"").unwrap();
        assert_eq!(command_for(&root), format!("\"{}\" --tray", root.join(APP_EXE).display()));
    }
    #[test]
    fn command_quotes_engine_path() {
        let c = command_for(Path::new(r"D:\Apps\Pace line\no-such-dir"));
        assert_eq!(c, "\"D:\\Apps\\Pace line\\no-such-dir\\paceline-engine.exe\" run");
    }
    #[test]
    fn reads_the_value_reg_query_prints() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\r\n    Paceline    REG_SZ    \"D:\\Apps\\Paceline\\PacelineApp.exe\" --tray\r\n\r\n";
        assert_eq!(parse_query(out).as_deref(), Some("\"D:\\Apps\\Paceline\\PacelineApp.exe\" --tray"));
        assert_eq!(parse_query("    Paceline    REG_EXPAND_SZ    \"%USERPROFILE%\\x.exe\" --tray\r\n").as_deref(), Some("\"%USERPROFILE%\\x.exe\" --tray"));
        assert_eq!(parse_query("    Other    REG_SZ    x\r\n"), None);
        assert_eq!(parse_query(""), None);
    }
    #[test]
    fn reads_the_approval_bytes_reg_query_prints() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run\r\n    Paceline    REG_BINARY    03000000A1B2C3D4E5F60718\r\n\r\n";
        assert_eq!(parse_approval(out).as_deref(), Some("03000000A1B2C3D4E5F60718"));
        assert_eq!(parse_approval("    Paceline    REG_SZ    x\r\n"), None, "not a binary value");
        assert_eq!(parse_approval("    PacelineOther    REG_BINARY    02\r\n"), None, "another value");
    }
    /// The approval write on a scratch HKCU key (never the owner's StartupApproved key): on writes
    /// 02 + 11 zero bytes, an owner's 03 (disabled in Task Manager) goes back to 02, off removes
    /// only Paceline's entry and leaves another app's entry as it is.
    #[test]
    fn approval_on_writes_enabled_and_off_removes_only_pacelines_entry() {
        let tag = format!("{}-{}", std::process::id(), crate::util::now_ms());
        let parent = format!("HKCU\\Software\\PacelineTestApproval-{tag}");
        let key = format!("{parent}\\RunApproved");
        let reg = |a: &[&str]| crate::util::hidden("reg.exe").args(a).output().unwrap().status.success();
        assert!(reg(&["add", &key, "/v", "Other", "/t", "REG_BINARY", "/d", "030000001122334455667788", "/f"]));
        assert_eq!(approval_at(&key).unwrap(), None, "no Paceline entry yet");
        approve_at(&key).unwrap();
        assert_eq!(approval_at(&key).unwrap().as_deref(), Some(APPROVED_ON));
        // the owner disabled it in Task Manager (03 + a time stamp), then turns it on in Paceline
        assert!(reg(&["add", &key, "/v", VALUE, "/t", "REG_BINARY", "/d", "03000000AABBCCDDEEFF0011", "/f"]));
        approve_at(&key).unwrap();
        assert_eq!(approval_at(&key).unwrap().as_deref(), Some(APPROVED_ON), "03 goes back to 02");
        unapprove_at(&key).unwrap();
        assert_eq!(approval_at(&key).unwrap(), None);
        unapprove_at(&key).unwrap();
        let other = crate::util::hidden("reg.exe").args(["query", &key, "/v", "Other"]).output().unwrap();
        assert!(String::from_utf8_lossy(&other.stdout).contains("030000001122334455667788"), "another value is never touched");
        assert!(reg(&["delete", &parent, "/f"]));
    }
    #[test]
    fn only_this_roots_value_counts_as_its_own() {
        let root = std::path::PathBuf::from(r"D:\Apps\Paceline");
        assert!(owns(Some("\"D:\\Apps\\Paceline\\PacelineApp.exe\" --tray"), &root));
        assert!(owns(Some("\"d:\\apps\\paceline\\paceline-engine.exe\" run"), &root), "the legacy form, any case");
        assert!(owns(Some("D:\\Apps\\Paceline\\PacelineApp.exe --tray"), &root), "unquoted");
        assert!(!owns(Some("\"D:\\Apps\\PacelineApp.exe\" --tray"), &root), "another root");
        assert!(!owns(Some("\"D:\\Apps\\Paceline2\\PacelineApp.exe\" --tray"), &root), "a sibling folder with the same prefix");
        assert!(!owns(None, &root));
    }
    #[test]
    fn refresh_repoints_only_this_roots_own_legacy_value() {
        let root = crate::util::test_dir("startup-repoint");
        std::fs::create_dir_all(&root).unwrap();
        let legacy = legacy_command(&root);
        // no app in the root yet: never repointed
        assert!(!should_repoint(Some(&legacy), &root));
        std::fs::write(root.join(APP_EXE), b"").unwrap();
        assert!(should_repoint(Some(&legacy), &root));
        assert!(should_repoint(Some(&legacy.to_uppercase()), &root), "reg paths compare without case");
        // the owner's value for another install (the rt gate's construction: a scratch-root engine
        // must not take over D:\Apps\Paceline's Start with Windows), a hand edit, the app form, off
        assert!(!should_repoint(Some("\"D:\\Apps\\Paceline\\PacelineApp.exe\" --tray"), &root));
        assert!(!should_repoint(Some("D:\\Apps\\Paceline\\PacelineApp.exe --tray"), &root));
        assert!(!should_repoint(Some("\"D:\\Apps\\Paceline\\paceline-engine.exe\" run"), &root));
        assert!(!should_repoint(Some(&command_for(&root)), &root));
        assert!(!should_repoint(None, &root));
    }
}