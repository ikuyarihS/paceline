//! The plugins: one manifest per plugin (repo: plugins/), each its own process. Paceline's own manifests are built into the
//! app; <app folder>\plugins\*.json adds others (the built-in one of a name wins). Kind "engine" = the Process plugin (the
//! engine chain); kind "adapter" = a reader (Fans, RecBox) that changes nothing, started by the tray program with
//! PACELINE_BUS_PORT and PACELINE_HUB_PID, in its job: it ends when the tray program ends.
//! On/off per plugin: <root>\data\plugins.json {"<name>": true|false}, on when not stored.
use crate::base::*;
use paceline::kin::{Kin, Pause, Silence, HUNG_SECS};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default)]
pub struct Plugin {
    pub name: String,
    pub title: String,
    pub description: String,
    pub kind: String,
    pub exe: String,
    pub changes: String,
    pub undo: String,
    pub args: Vec<String>,
    pub publishes: Vec<String>,
}
impl Plugin {
    fn parse(text: &str) -> Result<Plugin, String> {
        let o: Value = serde_json::from_str(paceline::util::strip_bom(text)).map_err(|e| e.to_string())?;
        let t = |k: &str| s(&o[k]).to_string();
        let l = |k: &str| o[k].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>();
        let or = |a: String, b: &str| if a.is_empty() { b.to_string() } else { a };
        let p = Plugin { title: or(t("title"), &t("name")), name: t("name"), description: t("description"), kind: or(t("kind"), "adapter"), exe: t("exe"), changes: t("changes"), undo: t("undo"), args: l("args"), publishes: l("publishes") };
        if p.name.is_empty() || p.exe.is_empty() || p.exe.contains(['\\', '/']) {
            return Err("a manifest needs name and an exe in the app folder".into());
        }
        Ok(p)
    }
    pub fn is_engine(&self) -> bool {
        self.kind == "engine"
    }
}

pub fn all() -> Vec<Plugin> {
    static ALL: OnceLock<Vec<Plugin>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut texts: Vec<(String, String)> = [("fans", include_str!("../../plugins/fans.json")), ("process", include_str!("../../plugins/process.json")), ("recbox", include_str!("../../plugins/recbox.json"))].map(|(n, t)| (n.to_string(), t.to_string())).to_vec();
        let mut more: Vec<_> = std::fs::read_dir(dir().join("plugins")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
        more.sort();
        texts.extend(more.into_iter().filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), std::fs::read_to_string(&p).ok()?))));
        let mut l: Vec<Plugin> = Vec::new();
        for (from, t) in texts {
            match Plugin::parse(&t) {
                Ok(p) if !l.iter().any(|x| x.name == p.name) => l.push(p),
                Ok(_) => {}
                Err(e) => log(&format!("plugin manifest {from} skipped: {e}")),
            }
        }
        // the Process plugin first
        l.sort_by_key(|p| (!p.is_engine(), p.name.clone()));
        l
    })
    .clone()
}

fn state() -> Value {
    json(&root().join("data").join("plugins.json")).filter(|v| v.is_object()).unwrap_or_else(|| json!({}))
}
/// plugins.json as it is now, for a page that asks for several plugins: read once.
pub struct Switches(Value);
pub fn switches() -> Switches {
    Switches(state())
}
impl Switches {
    pub fn is_on(&self, p: &Plugin) -> bool {
        self.0[&p.name].as_bool().unwrap_or(true)
    }
}
pub fn is_on(p: &Plugin) -> bool {
    switches().is_on(p)
}
/// Stores the choice (temp file, then rename: a crash never leaves a half file that would turn every plugin back on). The
/// tray program starts or ends an adapter by it.
pub fn save(p: &Plugin, on: bool) -> bool {
    let mut o = state();
    o[&p.name] = on.into();
    let f = root().join("data").join("plugins.json");
    let tmp = f.with_extension(format!("json.{}.tmp", std::process::id()));
    let r = std::fs::create_dir_all(f.parent().unwrap()).and_then(|_| std::fs::write(&tmp, serde_json::to_string_pretty(&o).unwrap())).and_then(|_| paceline::util::rename_retry(&tmp, &f));
    if let Err(e) = &r {
        log(&format!("plugins.json: {e}"));
        let _ = std::fs::remove_file(&tmp);
    }
    r.is_ok()
}

/// What this program starts and what must end with it: plugins, the window, paceline.exe calls.
pub fn kin() -> &'static Kin {
    static K: OnceLock<Kin> = OnceLock::new();
    K.get_or_init(Kin::new)
}

struct Running {
    child: std::process::Child,
    born: f64,
    quiet: Silence,
}
/// The adapters the tray program runs.
#[derive(Default)]
pub struct Host {
    on: HashMap<String, Running>,
    pause: HashMap<String, Pause>,
}
impl Host {
    /// Starts every adapter that is on and not running, ends the ones switched off, and ends one that has published
    /// nothing for HUNG_SECS; one that ends by itself is started again after a growing pause.
    /// `heard`: seconds since a plugin's last publish.
    pub fn tick(&mut self, now: f64, bus: Option<u16>, heard: impl Fn(&str) -> Option<f64>) {
        let Some(bus) = bus else { return };
        for p in all().into_iter().filter(|p| !p.is_engine()) {
            let want = is_on(&p);
            if let Some(r) = self.on.get_mut(&p.name) {
                let gone = !matches!(r.child.try_wait(), Ok(None));
                let hung = r.quiet.look(now, heard(&p.name).is_some_and(|a| a < 15.0), HUNG_SECS);
                if want && !gone && !hung {
                    continue;
                }
                let _ = r.child.kill();
                let _ = r.child.wait();
                let ran = now - r.born;
                self.on.remove(&p.name);
                if want {
                    let wait = self.pause.entry(p.name.clone()).or_default().ended(now, ran);
                    log(&format!("plugin {} {}: started again in {wait:.0} s", p.name, if hung { "did not answer and was ended" } else { "ended by itself" }));
                } else {
                    self.pause.remove(&p.name);
                    log(&format!("plugin {} stopped", p.name));
                }
            }
            if want && self.pause.get(&p.name).is_none_or(|x| x.ready(now)) {
                self.start(&p, now, bus);
            }
        }
    }
    fn start(&mut self, p: &Plugin, now: f64, bus: u16) {
        let exe = dir().join(&p.exe);
        let r = paceline::util::hidden(&exe.to_string_lossy()).args(&p.args).current_dir(dir()).env("PACELINE_BUS_PORT", bus.to_string()).env("PACELINE_HUB_PID", std::process::id().to_string()).spawn();
        match r {
            Ok(child) => {
                kin().adopt(&child);
                log(&format!("plugin {} started (pid {})", p.name, child.id()));
                self.on.insert(p.name.clone(), Running { child, born: now, quiet: Silence::default() });
            }
            Err(e) => {
                let wait = self.pause.entry(p.name.clone()).or_default().ended(now, 0.0);
                log(&format!("plugin {} did not start ({}): tried again in {wait:.0} s", p.name, if exe.exists() { e.to_string() } else { format!("{} is not next to PacelineApp.exe", p.exe) }));
            }
        }
    }
    pub fn pids(&mut self) -> Value {
        Value::Object(self.on.iter_mut().filter_map(|(n, r)| matches!(r.child.try_wait(), Ok(None)).then(|| (n.clone(), json!(r.child.id())))).collect())
    }
    pub fn stop_all(&mut self) {
        for (n, mut r) in self.on.drain() {
            let _ = r.child.kill();
            let _ = r.child.wait();
            log(&format!("plugin {n} stopped"));
        }
        self.pause.clear();
    }
}
