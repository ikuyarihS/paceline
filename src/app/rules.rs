//! paceline.exe from the app: your rules, games, goals, the memory switch, choices about your jobs, imports and update choices. The CLI builds the
//! new config and writes it through the validated path (src/rules.rs, ConfigStore::apply); this app never writes config.json.
use crate::base::*;
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[derive(Default, Clone, Debug)]
pub struct Reply {
    pub ok: bool,
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}
impl Reply {
    pub fn message(&self) -> String {
        if self.ok || self.err.is_empty() { &self.out } else { &self.err }.trim().to_string()
    }
}
/// paceline.exe next to the app, or PACELINE_CLI (a dev build or a probe).
fn cli() -> PathBuf {
    std::env::var("PACELINE_CLI").ok().filter(|c| !c.is_empty()).map(PathBuf::from).unwrap_or_else(|| dir().join("paceline.exe"))
}
pub fn run(args: &[&str]) -> Reply {
    run_for(args, 20)
}
/// Runs it hidden, reads both its outputs, ends it when it does not answer in time (and with this app, whatever happens).
pub fn run_for(args: &[&str], secs: u64) -> Reply {
    let fail = |e: String| Reply { err: e, ..Default::default() };
    let exe = cli();
    if !exe.exists() {
        return fail("paceline.exe is not next to PacelineApp.exe".into());
    }
    let mut c = match paceline::util::hidden(&exe.to_string_lossy()).args(args).current_dir(dir()).env("PACELINE_ROOT", root()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return fail(e.to_string()),
    };
    crate::plugins::kin().adopt(&c);
    let read = |p: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let out = read(c.stdout.take().map(|o| Box::new(o) as _));
    let err = read(c.stderr.take().map(|o| Box::new(o) as _));
    let t = Instant::now();
    let code = loop {
        match c.try_wait() {
            Ok(Some(s)) => break s.code(),
            Ok(None) if t.elapsed().as_secs() < secs => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = c.kill();
                let _ = c.wait();
                return fail(format!("paceline.exe did not answer in {secs} s"));
            }
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    let e = err.trim();
    Reply { ok: code == Some(0), code, out, err: e.strip_prefix("error: ").unwrap_or(e).to_string() }
}

pub fn json_of(args: &[&str]) -> Option<Value> {
    let r = run(args);
    r.ok.then(|| serde_json::from_str(&r.out).ok()).flatten()
}
/// The import preview (dry run) or the import itself: the reply {rules, never_touch, notes, imported, applied, errors}.
pub fn import(ini: &str, apply: bool) -> (Option<Value>, Option<String>) {
    let r = if apply { run(&["import", ini, "--json", "--apply"]) } else { run(&["import", ini, "--json"]) };
    let o: Option<Value> = serde_json::from_str(&r.out).ok();
    let why = if r.ok && o.is_some() { None } else { Some(r.message()).map(|m| if m.is_empty() { "the import did not answer".into() } else { m }) };
    (o, why)
}
