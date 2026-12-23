//! The memory helper's install and uninstall steps (src/bin/memsvc.rs runs them against the
//! Windows service manager; the tests run them against a fake that fails or dies at each step).
//! The helper's exe lives in a NEW private folder `<base>\PacelineHelper-<random>`
//! (util::create_private_dir); the service starts that exe.
use std::path::{Path, PathBuf};

pub const EXE_NAME: &str = "paceline-memsvc.exe";
/// The helper's purge counts, next to its exe (it is their one writer).
pub const STATE_NAME: &str = "memsvc.json";

/// The service manager as the install sees it.
pub trait ServiceControl {
    /// The exe the service starts now; None when there is no service.
    fn configured_exe(&mut self) -> Option<PathBuf>;
    /// Stops the service and waits until it has stopped (no-op without a service).
    fn stop(&mut self);
    /// Creates the service, or changes it, to start `exe`.
    fn point_at(&mut self, exe: &Path) -> Result<(), String>;
    fn start(&mut self);
    /// Removes the service.
    fn delete(&mut self) -> Result<(), String>;
    /// Called after each step; the tests' fake returns Err to stop the install there, as a
    /// killed installer would (nothing after it runs).
    fn checkpoint(&mut self, _step: &str) -> Result<(), String> {
        Ok(())
    }
    /// A new helper folder under `base`: private (new_helper_dir) for the real service; the
    /// tests' fake makes a plain one, as it runs unelevated.
    fn make_dir(&mut self, base: &Path) -> Result<PathBuf, String> {
        new_helper_dir(base)
    }
}

/// A new private helper folder under `base` (a fresh random name until one is free).
pub fn new_helper_dir(base: &Path) -> Result<PathBuf, String> {
    for _ in 0..8 {
        let d = base.join(format!("{}{}", crate::util::HELPER_DIR_PREFIX, crate::util::hex(&crate::util::random_bytes::<8>())));
        match crate::util::create_private_dir(&d) {
            Ok(()) => return Ok(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("could not make the helper folder {}: {e}", d.display())),
        }
    }
    Err("could not make a new helper folder".into())
}

/// Removes every `PacelineHelper-*` folder under `base` but `keep` (a link named so is removed
/// as a link, never followed).
pub fn prune(base: &Path, keep: Option<&Path>) {
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let p = e.path();
        let named = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(crate::util::HELPER_DIR_PREFIX));
        if named && !keep.is_some_and(|k| same_path(k, &p)) {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

/// Windows paths: one folder however the service config spells it (case, `/` or `\`, a
/// trailing separator). Harness probes/h1-handover-harness.ps1: an exact compare removed the
/// folder the service starts when its path came back in other case.
pub fn same_path(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    n(a) == n(b)
}

/// Installs (or updates) the helper from `src` under `base`; returns the new exe. Order:
/// the new folder and its exe are complete before the service is touched; the old
/// helper's purge counts are carried over once it has stopped; the service is pointed at the new
/// exe and only when that worked are other helper folders removed, never the one the service
/// starts. Counts that cannot be carried over, or a refused change, restart the old helper and remove only the new folder. Killed at
/// any step, the service still starts an exe that is there (the next install removes leftovers).
pub fn install(sc: &mut dyn ServiceControl, base: &Path, src: &Path) -> Result<PathBuf, String> {
    let old = sc.configured_exe();
    let dir = sc.make_dir(base)?;
    let exe = dir.join(EXE_NAME);
    if let Err(e) = std::fs::copy(src, &exe) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("could not copy the helper to {}: {e}", dir.display()));
    }
    sc.checkpoint("copied")?;
    sc.stop();
    sc.checkpoint("stopped")?;
    // the counts shown in Plugins > Memory: the stopped helper's last word, into the new folder
    if let Some(prev) = old.as_ref().and_then(|e| e.parent()).map(|d| d.join(STATE_NAME)) {
        if prev.is_file() {
            if let Err(e) = std::fs::copy(&prev, dir.join(STATE_NAME)) {
                sc.start();
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("could not carry the purge counts over from {}: {e}; the old helper runs on", prev.display()));
            }
        }
    }
    sc.checkpoint("state")?;
    if let Err(e) = sc.point_at(&exe) {
        sc.start();
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("could not point the service at the new helper ({e}); the old one runs on"));
    }
    sc.checkpoint("pointed")?;
    sc.start();
    sc.checkpoint("started")?;
    let now = sc.configured_exe();
    prune(base, now.as_deref().and_then(|e| e.parent()));
    Ok(exe)
}

/// Removes the service, then its folders; a refused delete keeps the folder the service still
/// starts.
pub fn uninstall(sc: &mut dyn ServiceControl, base: &Path) -> Result<(), String> {
    sc.stop();
    match sc.delete() {
        Ok(()) => {
            prune(base, None);
            Ok(())
        }
        Err(e) => {
            let now = sc.configured_exe();
            prune(base, now.as_deref().and_then(|e| e.parent()));
            sc.start();
            Err(format!("could not remove the service: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service manager in memory: `fail_point` makes point_at fail (a service marked for
    /// delete), `die_at` stops the install at that checkpoint (a killed installer).
    #[derive(Default)]
    struct Fake {
        exe: Option<PathBuf>,
        running: bool,
        fail_point: bool,
        fail_delete: bool,
        die_at: Option<&'static str>,
    }
    impl ServiceControl for Fake {
        fn configured_exe(&mut self) -> Option<PathBuf> {
            self.exe.clone()
        }
        fn stop(&mut self) {
            self.running = false;
        }
        fn point_at(&mut self, exe: &Path) -> Result<(), String> {
            if self.fail_point {
                return Err("the service is marked for deletion".into());
            }
            self.exe = Some(exe.to_path_buf());
            Ok(())
        }
        fn start(&mut self) {
            self.running = self.exe.as_ref().is_some_and(|e| e.is_file());
        }
        fn delete(&mut self) -> Result<(), String> {
            if self.fail_delete {
                return Err("delete refused".into());
            }
            self.exe = None;
            Ok(())
        }
        fn checkpoint(&mut self, step: &str) -> Result<(), String> {
            if self.die_at == Some(step) {
                Err(format!("killed after {step}"))
            } else {
                Ok(())
            }
        }
        fn make_dir(&mut self, base: &Path) -> Result<PathBuf, String> {
            let d = base.join(format!("{}{}", crate::util::HELPER_DIR_PREFIX, crate::util::hex(&crate::util::random_bytes::<8>())));
            std::fs::create_dir(&d).map_err(|e| e.to_string())?;
            Ok(d)
        }
    }

    const STEPS: &[&str] = &["copied", "stopped", "state", "pointed", "started"];

    /// A first install, then a second one; the old helper had counted 37 purges.
    fn installed(name: &str) -> (PathBuf, PathBuf, Fake) {
        let base = crate::util::test_dir(name);
        let src = base.join("src.exe");
        std::fs::write(&src, b"helper").unwrap();
        let mut f = Fake::default();
        let exe = install(&mut f, &base, &src).unwrap();
        f.running = true;
        std::fs::write(exe.with_file_name(STATE_NAME), r#"{"purges":37,"manual":2,"auto":35}"#).unwrap();
        (base, src, f)
    }

    /// (probes/s24): whatever step an update dies at or fails at, the service
    /// still points at an exe that is there.
    #[test]
    fn helper_install_the_service_always_points_at_an_exe_that_is_there() {
        let mut bad = 0;
        for die in STEPS.iter().map(|s| Some(*s)).chain([None]) {
            for fail_point in [false, true] {
                let (base, src, mut f) = installed(&format!("hi-dur-{}-{fail_point}", die.unwrap_or("none")));
                f.die_at = die;
                f.fail_point = fail_point;
                let r = install(&mut f, &base, &src);
                let ok = f.exe.as_ref().is_some_and(|e| e.is_file());
                println!("install {} point_at {}: {} -> service exe there: {ok}", die.map(|d| format!("killed after {d}")).unwrap_or("not killed".into()), if fail_point { "fails" } else { "works" }, if r.is_ok() { "ok" } else { "err" });
                if !ok {
                    bad += 1;
                }
                let _ = std::fs::remove_dir_all(&base);
            }
        }
        for fail_delete in [false, true] {
            let (base, _src, mut f) = installed(&format!("hi-dur-un-{fail_delete}"));
            f.fail_delete = fail_delete;
            let r = uninstall(&mut f, &base);
            let ok = f.exe.as_ref().map_or(true, |e| e.is_file());
            println!("uninstall delete {}: {} -> no service, or its exe there: {ok}", if fail_delete { "refused" } else { "works" }, if r.is_ok() { "ok" } else { "err" });
            if !ok {
                bad += 1;
            }
            let _ = std::fs::remove_dir_all(&base);
        }
        println!("broken services: {bad}");
        assert_eq!(bad, 0);
    }

    /// (probes/s25): setting the helper up again keeps its purge counts.
    #[test]
    fn helper_install_prune_keeps_the_started_folder_however_it_is_spelled() {
        let base = crate::util::test_dir("helper-prune-case");
        let _ = std::fs::remove_dir_all(&base);
        let keep = base.join(format!("{}00aa", crate::util::HELPER_DIR_PREFIX));
        let old = base.join(format!("{}00bb", crate::util::HELPER_DIR_PREFIX));
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::create_dir_all(&old).unwrap();
        let spelled = std::path::PathBuf::from(keep.to_string_lossy().to_uppercase().replace('\\', "/") + "/");
        prune(&base, Some(&spelled));
        assert!(keep.exists(), "the folder the service starts stays (harness h1)");
        assert!(!old.exists());
    }
    #[test]
    fn helper_install_keeps_the_purge_counts() {
        let (base, src, mut f) = installed("hi-counts");
        let exe = install(&mut f, &base, &src).unwrap();
        let t = std::fs::read_to_string(exe.with_file_name(STATE_NAME)).unwrap_or_default();
        let purges = serde_json::from_str::<serde_json::Value>(&t).ok().and_then(|v| v["purges"].as_u64());
        println!("purges before Set up again: 37, after: {purges:?}");
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(purges, Some(37));
    }
    /// counts that cannot be copied stop the install; the old helper runs on with them
    #[cfg(windows)]
    #[test]
    fn helper_install_does_not_swallow_a_failed_count_copy() {
        use std::os::windows::fs::OpenOptionsExt;
        let (base, src, mut f) = installed("hi-copy-fails");
        let old = f.exe.clone().unwrap();
        let state = old.with_file_name(STATE_NAME);
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&state).unwrap();
        let r = install(&mut f, &base, &src);
        drop(lock);
        assert!(r.is_err_and(|e| e.contains("purge counts")));
        assert!(f.running && f.exe.as_deref() == Some(old.as_path()) && old.is_file(), "the old helper runs on");
        assert!(std::fs::read_to_string(&state).unwrap().contains("37"));
        let helpers = std::fs::read_dir(&base).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(crate::util::HELPER_DIR_PREFIX)).count();
        assert_eq!(helpers, 1, "the new folder is gone");
        let _ = std::fs::remove_dir_all(&base);
    }
}