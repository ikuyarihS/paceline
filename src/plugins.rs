//! The two adapter plugins (their own processes: src/bin/fans.rs, src/bin/recbox.rs). Each only
//! READS another app and publishes what it sees on the hub's bus (src/bus.rs); neither changes
//! anything, so neither has anything to undo. Their manifests: plugins/fans.json, plugins/recbox.json.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The loop every adapter runs: every `every_secs`, compute the signals, publish them with this
/// process's own cost. Ends when the hub that started it (PACELINE_HUB_PID) is gone.
pub fn run_adapter(name: &str, every_secs: u64, mut signals: impl FnMut() -> Value) {
    let port = crate::bus::port(crate::config::BusCfg::default().port);
    let hub: Option<u32> = std::env::var("PACELINE_HUB_PID").ok().and_then(|s| s.parse().ok());
    let mut cost = crate::bus::Cost::default();
    crate::kin::children_end_with_me();
    // (held open: another program that gets the hub's number later is not the hub)
    #[cfg(windows)]
    let (owner, mut rest) = (hub.map(crate::kin::Owner::of), crate::kin::Rest::default());
    loop {
        #[cfg(windows)]
        if owner.as_ref().is_some_and(|o| o.as_ref().is_none_or(|o| o.gone())) {
            return;
        }
        let s = signals();
        let (cpu, ram) = cost.sample();
        let _ = crate::bus::publish(port, name, &s, cpu, ram);
        #[cfg(windows)]
        rest.look();
        std::thread::sleep(std::time::Duration::from_secs(every_secs));
    }
}

pub mod fans {
    use super::*;

    /// The fan app's folder: PACELINE_FANS_DIR, else the folder of its own Start with Windows
    /// value (HKCU Run "FanCurveApp"), else its install folder under a fixed drive's Program Files.
    pub fn find_dir() -> Option<PathBuf> {
        if let Ok(d) = std::env::var("PACELINE_FANS_DIR") {
            return Some(PathBuf::from(d));
        }
        let o = crate::util::hidden("reg.exe").args(["query", crate::startup::RUN_KEY, "/v", "FanCurveApp"]).output().ok()?;
        let out = String::from_utf8_lossy(&o.stdout).to_string();
        let from_run = out.lines().find_map(|l| l.trim_start().strip_prefix("FanCurveApp").map(|r| r.trim_start().trim_start_matches("REG_SZ").trim().to_string())).and_then(|v| dir_of_command(&v)).map(home);
        // a value left behind by a fan app that was moved or deleted names no folder
        from_run.filter(|d| d.exists()).or_else(|| crate::util::fixed_drives().into_iter().flat_map(|d| ["Program Files (x86)", "Program Files"].map(|f| d.join(f).join("auto-fan-curve"))).find(|p| p.exists()))
    }

    /// The Rust fan app sits in a folder of its own (`rust`) inside the one with the settings and status files.
    pub fn home(dir: PathBuf) -> PathBuf {
        let up = dir.parent().filter(|p| !dir.join("fan-curve.json").exists() && p.join("fan-curve.json").exists()).map(Path::to_path_buf);
        up.unwrap_or(dir)
    }

    /// Where the fan app is. Not there: looked for again every 30 s (a look starts reg.exe), so one that is installed, or
    /// set to start with Windows, while the plugin runs is found without switching the plugin off and on.
    #[derive(Default)]
    pub struct Finder {
        dir: Option<PathBuf>,
        wait: u32,
    }
    impl Finder {
        /// Called at every publish (5 s).
        pub fn dir(&mut self, look: impl FnOnce() -> Option<PathBuf>) -> Option<&Path> {
            if self.dir.as_ref().is_some_and(|d| !d.exists()) {
                (self.dir, self.wait) = (None, 0);
            }
            if self.dir.is_none() {
                if self.wait == 0 {
                    (self.dir, self.wait) = (look().filter(|d| d.exists()), 6);
                }
                self.wait -= 1;
            }
            self.dir.as_deref()
        }
    }

    /// `"<dir>\FanCurveApp.exe" --tray` -> `<dir>`.
    pub fn dir_of_command(cmd: &str) -> Option<PathBuf> {
        let c = cmd.trim();
        let exe = if let Some(r) = c.strip_prefix('"') { r.split('"').next()? } else { c.split(' ').next()? };
        Path::new(exe).parent().map(|p| p.to_path_buf())
    }

    fn round1(v: f64) -> f64 {
        (v * 10.0).round() / 10.0
    }

    /// The `temps` array of fan-status.json (or fan-live.json): `[{"key":"cpu","value":82.8},...]`.
    fn temp_of(doc: &Value, key: &str) -> Option<f64> {
        doc.get("temps")?.as_array()?.iter().find(|t| t["key"] == key).and_then(|t| t["value"].as_f64()).map(round1)
    }

    /// The signals from the fan app's files (contents, so tests feed real shapes):
    /// temps.cpu / temps.gpu (C), fans.speeds (header name -> rpm, headers in use), fans.profile,
    /// fans.warnings (the fan app's own health messages), fans.app_running (its status file, log or csv fresh).
    /// Temps come from fan-live.json when present, else fan-status.json, else the newest
    /// thermal-log.csv row; a status file that is not fresh gives none (read() leaves out the other two when old).
    pub fn signals(status: Option<&str>, auto: Option<&str>, live: Option<&str>, csv: Option<&str>, status_fresh: bool) -> Value {
        let parse = |s: Option<&str>| s.and_then(|x| serde_json::from_str::<Value>(crate::util::strip_bom(x)).ok());
        let (st, au, lv) = (parse(status), parse(auto), parse(live));
        let mut cpu = lv.as_ref().and_then(|d| temp_of(d, "cpu")).or_else(|| st.as_ref().filter(|_| status_fresh).and_then(|d| temp_of(d, "cpu")));
        let mut gpu = lv.as_ref().and_then(|d| temp_of(d, "gpu")).or_else(|| st.as_ref().filter(|_| status_fresh).and_then(|d| temp_of(d, "gpu")));
        if cpu.is_none() || gpu.is_none() {
            if let Some((h, row)) = csv.map(crate::util::strip_bom).and_then(|c| Some((c.lines().next()?, c.lines().rev().find(|l| !l.trim().is_empty())?))) {
                let cols: Vec<&str> = h.split(',').collect();
                let vals: Vec<&str> = row.split(',').collect();
                let col = |n: &str| cols.iter().position(|c| *c == n).and_then(|i| vals.get(i)).and_then(|v| v.parse::<f64>().ok()).map(round1);
                if !std::ptr::eq(h, row) {
                    cpu = cpu.or_else(|| col("cpu"));
                    gpu = gpu.or_else(|| col("gpu"));
                }
            }
        }
        let speeds: serde_json::Map<String, Value> = st
            .as_ref()
            .and_then(|d| d.get("headers")?.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|h| h["role"].as_str().map(|r| r != "empty").unwrap_or(false))
            .filter_map(|h| Some((h["name"].as_str()?.to_string(), json!(h["rpm"].as_f64()?.round() as i64))))
            .collect();
        let profile = au.as_ref().and_then(|d| d["profile"].as_str()).or_else(|| st.as_ref().and_then(|d| d["profile"].as_str())).map(String::from);
        let health = st.as_ref().map(|d| d["health"].clone()).unwrap_or(Value::Null);
        let items: Vec<Value> = match health {
            Value::Array(a) => a,
            Value::Object(_) => vec![health],
            _ => vec![],
        };
        let warnings: Vec<Value> = items.iter().filter_map(|h| Some(json!({"level": h["level"].as_str().unwrap_or("info"), "message": h["message"].as_str()?}))).collect();
        json!({"temps.cpu": cpu, "temps.gpu": gpu, "fans.speeds": speeds, "fans.profile": profile, "fans.warnings": warnings, "fans.app_running": status_fresh})
    }

    /// Who sets the fan speed: `{"by":"app","rpm":N}` when the fan app wrote a target in its
    /// log's last line (fresh: it or the csv written in the last 2 minutes) or pinned one in fan-control.json,
    /// `{"by":"firmware"}` when it wrote none, or only watches: `target=4100 monitor-only fan=- | ...` (the PC's firmware
    /// then runs the fan), null when there is no fan app log at all. Log lines look like
    /// `... avg=46.3 -> 2200 rpm | ...` or `... target=2300 unchanged | ...`. A PC whose fan app drives single fans has
    /// `headers: CPU Fan -> 70% (cpu 71.4 C)` too, for long stretches nothing else: the fan app then, with the last
    /// target when there is one.
    pub fn control(log_tail: Option<&str>, log_fresh: bool, control: Option<&str>) -> Value {
        // of this run of the fan app only: before its start another one may have driven, or watched
        let run = || log_tail.unwrap_or("").lines().rev().take_while(|l| !l.contains(" start pid="));
        let drives = run().any(|l| l.contains(" headers: ") && !l.contains("dry-run") && l.split_once(" -> ").is_some_and(|(_, s)| s.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with('%')));
        let target = run().find_map(|l| {
            let head = l.split('|').next().unwrap_or(l);
            let after = |key: &str| head.find(key).map(|i| &head[i + key.len()..]);
            let num = |s: &str| s.trim_start().split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<i64>().ok());
            let rpm = after("-> ").filter(|s| s.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(" rpm")).and_then(num).or_else(|| after("target=").and_then(num))?;
            Some((rpm, head.contains(" monitor-only")))
        });
        if matches!(target, Some((_, true))) && !drives {
            return json!({"by": "firmware"});
        }
        let pin = control
            .and_then(|c| serde_json::from_str::<Value>(crate::util::strip_bom(c)).ok())
            .and_then(|c| c["pinRpm"].as_f64().or_else(|| c["pin"].as_f64()));
        if let Some(rpm) = pin {
            return json!({"by": "app", "rpm": rpm.round() as i64, "pinned": true});
        }
        if log_tail.is_none() {
            return Value::Null;
        }
        match target {
            Some((r, false)) if log_fresh => json!({"by": "app", "rpm": r}),
            _ if log_fresh && drives => json!({"by": "app"}),
            _ => json!({"by": "firmware"}),
        }
    }

    /// Reads the files of `dir` now. Never writes there.
    pub fn read(dir: &Path) -> Value {
        let rd = |n: &str| std::fs::read_to_string(dir.join(n)).ok();
        // each file by its own age: they keep the last values after the app stopped, and the log can be quiet for
        // minutes while the app runs (it gets a line only when something changes, the csv one every few seconds)
        let new = |n: &str| std::fs::metadata(dir.join(n)).and_then(|m| m.modified()).is_ok_and(|m| m.elapsed().map_or(true, |e| e.as_secs() < 120));
        let (fresh, csv_fresh) = (new("fan-status.json"), new("thermal-log.csv"));
        // the csv grows to MBs: only its header and its last 4 KB
        let csv = std::fs::File::open(dir.join("thermal-log.csv")).ok().filter(|_| csv_fresh).and_then(|mut f| {
            use std::io::{Read, Seek, SeekFrom};
            let mut head = String::new();
            let mut first = [0u8; 256];
            let n = f.read(&mut first).ok()?;
            head.push_str(String::from_utf8_lossy(&first[..n]).lines().next()?);
            let len = f.metadata().ok()?.len();
            f.seek(SeekFrom::Start(len.saturating_sub(4096))).ok()?;
            let mut tail = Vec::new();
            f.read_to_end(&mut tail).ok()?;
            let last = String::from_utf8_lossy(&tail).lines().rev().find(|l| !l.trim().is_empty())?.to_string();
            Some(format!("{head}\n{last}"))
        });
        let mut s = signals(rd("fan-status.json").as_deref(), rd("fan-auto.json").as_deref(), rd("fan-live.json").filter(|_| new("fan-live.json")).as_deref(), csv.as_deref(), fresh);
        // the log grows too: its last 32 KB (single fans fill 8 KB in minutes, with no target among their lines)
        let log = dir.join("fan-curve.log");
        let log_fresh = new("fan-curve.log");
        let tail = std::fs::File::open(&log).ok().and_then(|mut f| {
            use std::io::{Read, Seek, SeekFrom};
            let len = f.metadata().ok()?.len();
            f.seek(SeekFrom::Start(len.saturating_sub(32768))).ok()?;
            let mut b = Vec::new();
            f.read_to_end(&mut b).ok()?;
            Some(String::from_utf8_lossy(&b).into_owned())
        });
        s["fans.control"] = control(tail.as_deref(), log_fresh || csv_fresh, rd("fan-control.json").as_deref());
        // a fan app that writes only its logs (no fan-status.json, as on a laptop) is running too
        if log_fresh || csv_fresh {
            s["fans.app_running"] = json!(true);
        }
        s
    }
}

pub mod recbox {
    use super::*;
    use std::collections::HashMap;

    /// RecBox's process image (lower case): a cheap first filter; the exe path decides (is_recbox).
    pub const NAMES: &[&str] = &["recbox.exe"];
    /// RecBox's installed exe: a Squirrel install under %LOCALAPPDATA%\RecBox (Update.exe,
    /// current\, packages\; the RecBox.exe at the install's top is Squirrel's stub, which starts
    /// current\RecBox.exe and exits). There is no source repo. PACELINE_RECBOX_EXE (a full path)
    /// replaces it for the probes' stand-in RecBox.
    pub fn exe_path() -> Option<std::path::PathBuf> {
        if let Ok(p) = std::env::var("PACELINE_RECBOX_EXE") {
            if !p.trim().is_empty() {
                return Some(std::path::PathBuf::from(p.trim()));
            }
        }
        std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join("RecBox").join("current").join("RecBox.exe"))
    }
    /// True when `path` (a process's full image path) is the RecBox exe `want` (any case).
    pub fn path_is(path: &str, want: &Path) -> bool {
        let norm = |s: &str| s.trim().trim_start_matches(r"\\?\").replace('/', "\\").to_ascii_lowercase();
        !path.trim().is_empty() && norm(path) == norm(&want.display().to_string())
    }
    /// True when `path` is the installed RecBox (exe_path).
    pub fn is_recbox(path: &str) -> bool {
        exe_path().is_some_and(|w| path_is(path, &w))
    }
    /// A RecBox process writing at least this much per second is recording (audio to disk).
    pub const WRITE_KBPS: f64 = 16.0;

    /// recording.active from RecBox's process and its disk writes between two steps.
    #[derive(Default)]
    pub struct Detector {
        prev: HashMap<u32, (u64, u64)>,
    }
    impl Detector {
        /// `procs`: (pid, full exe path, bytes written so far) of every RecBox process
        /// (snapshot keeps only the installed RecBox, by its exe path).
        pub fn step(&mut self, now_ms: u64, procs: &[(u32, String, u64)]) -> Value {
            let mine: Vec<&(u32, String, u64)> = procs.iter().collect();
            let mut rec: Option<(u32, f64)> = None;
            let mut next = HashMap::new();
            for (pid, _, w) in mine.iter().map(|p| (p.0, &p.1, p.2)) {
                if let Some((t, pw)) = self.prev.get(&pid) {
                    if now_ms > *t {
                        let kbps = w.saturating_sub(*pw) as f64 / 1024.0 / ((now_ms - t) as f64 / 1000.0);
                        if kbps >= WRITE_KBPS && rec.map(|r| kbps > r.1).unwrap_or(true) {
                            rec = Some((pid, kbps));
                        }
                    }
                }
                next.insert(pid, (now_ms, w));
            }
            self.prev = next;
            json!({"recording.active": rec.is_some(), "recording.pid": rec.map(|r| r.0), "recording.write_kbps": rec.map(|r| r.1.round()), "recbox.running": !mine.is_empty()})
        }
    }

    /// The installed RecBox's processes (exe_path) with their written bytes now; other
    /// processes are skipped by name first, then a RecBox.exe at any other path (Squirrel's
    /// stub, a copy elsewhere) by its full image path.
    #[cfg(windows)]
    pub fn snapshot() -> Vec<(u32, String, u64)> {
        let Some(want) = exe_path() else { return vec![] };
        crate::collectors::live::processes()
            .into_iter()
            .filter(|p| NAMES.iter().any(|n| p.exe.eq_ignore_ascii_case(n)))
            .filter_map(|p| Some((p.pid, crate::collectors::live::exe_path(p.pid)?)))
            .filter(|(_, path)| path_is(path, &want))
            .filter_map(|(pid, path)| crate::collectors::live::usage(pid).map(|u| (pid, path, u.write_bytes)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // the shapes the fan app writes (2026-12-21), cut down
    const STATUS: &str = r#"{"version":1,"profile":"Balanced","headers":[
        {"name":"CPU Fan","role":"empty","rpm":0},{"name":"System Fan #1","role":"case","rpm":1570},
        {"name":"System Fan #4 / Pump","role":"pump","rpm":1318.4}],
        "health":{"id":"thermal:cpu","kind":"thermal","message":"The CPU runs 6.8 C hotter than it used to.","level":"warn"},
        "temps":[{"key":"cpu","name":"CPU","value":82.84},{"key":"gpu","name":"GPU","value":42.8}]}"#;
    const AUTO: &str = r#"{"version":1,"profile":"Game","profiles":["Quiet","Balanced","Cool","Game"]}"#;
    const CSV: &str = "time,profile,ceiling,cpu,gpu,cpuW,gpuLoad,fans,cpuMHz,cpuMaxMHz\n2026-12-21 01:37:15,Balanced,0,79.0,42.6,71.0,2,\"x\",3317,4891\n";

    #[test]
    fn fans_reads_the_fan_apps_real_shapes() {
        let s = fans::signals(Some(STATUS), Some(AUTO), None, Some(CSV), true);
        assert_eq!(s["temps.cpu"], 82.8);
        assert_eq!(s["temps.gpu"], 42.8);
        assert_eq!(s["fans.profile"], "Game", "fan-auto.json's profile wins");
        assert_eq!(s["fans.speeds"], json!({"System Fan #1": 1570, "System Fan #4 / Pump": 1318}), "headers in use only, whole rpm");
        assert_eq!(s["fans.warnings"][0]["level"], "warn");
        assert!(s["fans.warnings"][0]["message"].as_str().unwrap().contains("hotter"));
        assert_eq!(s["fans.app_running"], true);
        // the same files written with a UTF-8 BOM (PowerShell 5.1) read the same
        let (st, au, csv) = (format!("\u{feff}{STATUS}"), format!("\u{feff}{AUTO}"), format!("\u{feff}{CSV}"));
        assert_eq!(fans::signals(Some(&st), Some(&au), None, Some(&csv), true), s);
        assert_eq!(fans::signals(Some(&st), None, None, None, true)["temps.cpu"], 82.8, "a BOM status file still gives the temperature");
    }
    #[test]
    fn fans_live_file_first_then_status_then_the_csv() {
        let live = r#"{"temps":[{"key":"cpu","value":60.04},{"key":"gpu","value":50}]}"#;
        let s = fans::signals(Some(STATUS), None, Some(live), Some(CSV), true);
        assert_eq!((s["temps.cpu"].clone(), s["temps.gpu"].clone()), (json!(60.0), json!(50.0)));
        let s = fans::signals(None, None, None, Some(CSV), false);
        assert_eq!((s["temps.cpu"].clone(), s["temps.gpu"].clone()), (json!(79.0), json!(42.6)), "csv's last row");
        assert_eq!(s["fans.app_running"], false);
        let s = fans::signals(None, None, None, None, false);
        assert!(s["temps.cpu"].is_null() && s["fans.warnings"].as_array().unwrap().is_empty());
    }
    #[test]
    fn fans_temperatures_come_only_from_files_written_lately() {
        let d = std::env::temp_dir().join(format!("paceline-fans-age-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let put = |n: &str, t: &str, age: u64| {
            std::fs::write(d.join(n), t).unwrap();
            let f = std::fs::File::options().write(true).open(d.join(n)).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age)).unwrap();
        };
        let see = || {
            let s = fans::read(&d);
            (s["temps.cpu"].as_f64(), s["temps.gpu"].as_f64(), s["fans.app_running"] == true)
        };
        assert_eq!(see(), (None, None, false), "no fan app");
        // a laptop: only the two logs, and the fan's target has not changed for 5 minutes
        put("fan-curve.log", "2026-12-21 16:05:04 cpu=95 -> 5000 rpm | final=5000\n", 300);
        put("thermal-log.csv", CSV, 5);
        assert_eq!(see(), (Some(79.0), Some(42.6), true), "a quiet log is not a stopped app");
        assert_eq!(fans::read(&d)["fans.control"], json!({"by": "app", "rpm": 5000}), "its last target still stands");
        put("thermal-log.csv", CSV, 300);
        assert_eq!(see(), (None, None, false), "stopped");
        // a log that goes on beside an old csv gives no old temperature
        put("fan-curve.log", "x\n", 5);
        assert_eq!(see(), (None, None, true));
        // a desktop
        put("fan-status.json", STATUS, 5);
        assert_eq!(see(), (Some(82.8), Some(42.8), true));
        put("fan-status.json", STATUS, 300);
        put("fan-live.json", STATUS, 300);
        assert_eq!(see(), (None, None, true));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn fans_control_says_when_the_firmware_runs_the_fan() {
        let log = "2026-12-21 16:05:01 cpu=43 gpu=44 avg=44.0 target=2300 unchanged | curve=2200 final=2300\n\
                   2026-12-21 16:05:04 cpu=53 gpu=44 avg=46.3 -> 2200 rpm | curve=2200 final=2200 profile=Balanced\n\
                   2026-12-21 16:08:09 ambient: outdoor=16.3 C\n";
        let free = r#"{"pin":null,"learning":true,"pins":{},"pinRpm":null}"#;
        assert_eq!(fans::control(Some(log), true, Some(free)), json!({"by": "app", "rpm": 2200}), "newest target line wins, ambient lines skipped");
        assert_eq!(fans::control(Some(log), false, Some(free)), json!({"by": "firmware"}), "a stale log sets nothing now");
        assert_eq!(fans::control(Some("2026-12-21 ambient: outdoor=16 C\n"), true, None), json!({"by": "firmware"}), "a log with no target");
        assert_eq!(fans::control(None, false, Some(r#"{"pinRpm":1800}"#))["rpm"], 1800, "a pinned speed is a target");
        assert!(fans::control(None, false, None).is_null(), "no fan app log: nothing to say");
        // a fan app that only watches names the speed it would set: nobody set it, pinned or not
        let watch = "2026-12-26 10:42:45 cpu=66 gpu= avg=66.3 target=4000 monitor-only fan=- | curve=3700 final=4000 profile=Balanced monitor-only\n\
                     2026-12-26 10:42:51 learn: fan (Balanced): 4.0 C under target: -1% (quieter)\n";
        assert_eq!(fans::control(Some(watch), true, Some(free)), json!({"by": "firmware"}));
        assert_eq!(fans::control(Some(watch), true, Some(r#"{"pinRpm":1800}"#)), json!({"by": "firmware"}));
        let drives = format!("{watch}2026-12-26 11:00:00 cpu=66 gpu= avg=66.3 -> 4100 rpm | curve=4100\n");
        assert_eq!(fans::control(Some(&drives), true, Some(free)), json!({"by": "app", "rpm": 4100}), "it drives again");
        // the percent of a single fan is no rpm, however many of these lines came since
        let many = format!("{log}{}", "2026-12-26 10:42:22 headers: CPU Optional Fan -> 70% (cpu 71.4 C)\n".repeat(30));
        assert_eq!(fans::control(Some(&many), true, Some(free)), json!({"by": "app", "rpm": 2200}));
        let one = "2026-12-26 10:42:22 headers: CPU Optional Fan -> 70% (cpu 71.4 C)\n";
        assert_eq!(fans::control(Some(&one.repeat(30)), true, Some(free)), json!({"by": "app"}), "single fans only: the fan app, no made-up rpm");
        assert_eq!(fans::control(Some(one), false, Some(free)), json!({"by": "firmware"}), "stopped");
        assert_eq!(fans::control(Some(&format!("{watch}{one}")), true, Some(free)), json!({"by": "app"}), "watches one fan, drives the others");
        assert_eq!(fans::control(Some(&format!("{one}{watch}")), true, Some(free)), json!({"by": "app"}), "in either order");
        let dry = one.replace("(cpu 71.4 C)", "(cpu 71.4 C) (dry-run, not written)");
        assert_eq!(fans::control(Some(&format!("{watch}{dry}")), true, Some(free)), json!({"by": "firmware"}));
        let again = format!("{one}{log}2026-12-26 10:42:40 start pid=5 admin=True dryRun=False\n");
        assert_eq!(fans::control(Some(&format!("{again}{watch}")), true, Some(free)), json!({"by": "firmware"}), "it drove before its restart");
    }
    #[test]
    fn fans_app_set_up_later_is_found() {
        let d = std::env::temp_dir().join(format!("paceline-fans-later-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (mut f, mut looks) = (fans::Finder::default(), 0);
        for _ in 0..12 {
            assert!(f.dir(|| { looks += 1; None }).is_none());
        }
        assert_eq!(looks, 2, "one look every 6 publishes");
        assert_eq!(f.dir(|| Some(d.clone())), Some(d.as_path()));
        assert_eq!(f.dir(|| panic!("found: no more looks")), Some(d.as_path()));
        std::fs::remove_dir_all(&d).unwrap();
        // its Start with Windows value still names the folder
        looks = 0;
        for _ in 0..12 {
            assert!(f.dir(|| { looks += 1; Some(d.clone()) }).is_none());
        }
        assert_eq!(looks, 2, "taken away: looked for at once, then every 6 publishes");
    }
    #[test]
    fn fans_dir_comes_from_the_fan_apps_run_value() {
        assert_eq!(fans::dir_of_command(r#""C:\Program Files (x86)\auto-fan-curve\FanCurveApp.exe" --tray"#), Some(PathBuf::from(r"C:\Program Files (x86)\auto-fan-curve")));
        assert_eq!(fans::dir_of_command(r"D:\Apps\FanCurveApp.exe --tray"), Some(PathBuf::from(r"D:\Apps")));
        // the Rust app's folder has no settings file, the one above has
        let d = std::env::temp_dir().join(format!("paceline-fans-home-{}", std::process::id()));
        std::fs::create_dir_all(d.join("rust")).unwrap();
        assert_eq!(fans::home(d.join("rust")), d.join("rust"), "none there either: as it is");
        std::fs::write(d.join("fan-curve.json"), "{}").unwrap();
        assert_eq!(fans::home(d.join("rust")), d);
        assert_eq!(fans::home(d.clone()), d);
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn recbox_records_while_it_writes_to_disk() {
        let mut d = recbox::Detector::default();
        let p = |w: u64| vec![(10u32, r"C:\Users\u\AppData\Local\RecBox\current\RecBox.exe".to_string(), w)];
        let s = d.step(0, &p(0));
        assert_eq!((s["recording.active"].clone(), s["recbox.running"].clone()), (json!(false), json!(true)), "first sight: no rate yet");
        let s = d.step(5000, &p(5 * 64 * 1024));
        assert_eq!((s["recording.active"].clone(), s["recording.pid"].clone()), (json!(true), json!(10)), "64 KB/s");
        let s = d.step(10_000, &p(5 * 64 * 1024 + 1024));
        assert_eq!(s["recording.active"], false, "idle RecBox (0.2 KB/s) is not recording");
        let s = d.step(15_000, &[]);
        assert_eq!((s["recording.active"].clone(), s["recbox.running"].clone()), (json!(false), json!(false)));
    }
    /// RecBox is the Squirrel install's current\RecBox.exe, told by its full path
    #[test]
    fn recbox_is_the_installed_exe_by_its_path() {
        let want = Path::new(r"C:\Users\u\AppData\Local\RecBox\current\RecBox.exe");
        assert!(recbox::path_is(r"C:\Users\u\AppData\Local\RecBox\current\RecBox.exe", want));
        assert!(recbox::path_is(r"c:\users\u\appdata\local\recbox\current\recbox.exe", want), "any case");
        assert!(recbox::path_is(r"\\?\C:\Users\u\AppData\Local\RecBox\current\RecBox.exe", want), "long path form");
        assert!(!recbox::path_is(r"C:\Users\u\AppData\Local\RecBox\RecBox.exe", want), "Squirrel's stub at the install top");
        assert!(!recbox::path_is(r"D:\Apps\RecBox.exe", want), "a RecBox.exe copied elsewhere");
        assert!(!recbox::path_is("", want));
        assert!(!recbox::path_is("RecBox.exe", want), "a bare name is not the installed exe");
    }
}