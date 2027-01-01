//! What uses the CPU right now. Two snapshots of every process through NtQuerySystemInformation (protected and system ones
//! included, with no per-process handle that could fail), the PC's busy share from GetSystemTimes and each core's. Processes
//! are grouped by exe name; whatever ran but is not in both snapshots is the "Short-lived and ended" row, so the rows add up
//! to the total. A path is read with query-only rights; Windows hides it for protected processes.
//! `PacelineApp.exe --sample-procs <file> [--secs N]` writes one result as JSON (probes/s12-cpu-breakdown.ps1, fixtures).
use crate::base::{f, ids, s};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::Threading::*;

#[derive(Default, Clone, Debug)]
pub struct Group {
    pub name: String,
    pub path: Option<String>,
    pub path_why: String,
    pub priority: String,
    pub cat: String,
    pub count: usize,
    /// how many of its processes Paceline has no right to change
    pub locked: usize,
    pub cores: f64,
    pub ram_mb: f64,
    /// its processes now, and the cores each of them uses (never saved; a fixture can name them, all alike)
    pub pids: Vec<u32>,
    pub each: Vec<f32>,
    /// the base priority Windows gives each of them (8 = normal), from the same list: protected ones included
    pub base: Vec<i32>,
}
/// Windows' answer about a program with more rights (`why_words`).
const MORE_RIGHTS: &str = "the program runs as administrator or as another user";
impl Group {
    /// Paceline can change none of its processes.
    pub fn shut(&self) -> bool {
        self.locked > 0 && self.locked >= self.count || self.path_why.contains(MORE_RIGHTS)
    }
}
#[derive(Default, Clone, Debug)]
pub struct Usage {
    pub ts: f64,
    pub secs: f64,
    pub total_pct: f64,
    pub cores: usize,
    pub core_pct: Vec<f64>,
    /// the core each logical processor is a part of; empty = not known
    pub core_of: Vec<u8>,
    pub groups: Vec<Group>,
    pub other_cores: f64,
}
impl Usage {
    pub fn to_json(&self) -> Value {
        let r = |v: f64, k: f64| (v * k).round() / k;
        json!({"ts": self.ts, "secs": r(self.secs, 1000.0), "total_pct": r(self.total_pct, 100.0), "cores": self.cores,
            "core_pct": self.core_pct.iter().map(|c| r(*c, 10.0)).collect::<Vec<_>>(), "core_of": self.core_of, "other_cores": r(self.other_cores, 1000.0),
            "groups": self.groups.iter().map(|g| json!({"name": g.name, "path": g.path, "path_why": g.path_why, "priority": g.priority, "cat": g.cat, "count": g.count, "locked": g.locked, "cores": r(g.cores, 1000.0), "ram_mb": r(g.ram_mb, 10.0)})).collect::<Vec<_>>()})
    }
    pub fn from_json(o: &Value) -> Usage {
        let groups = super::fmt::list(&o["groups"]).iter().map(|g| Group { name: s(&g["name"]).into(), path: g["path"].as_str().map(String::from), path_why: s(&g["path_why"]).into(), priority: s(&g["priority"]).into(), cat: super::fmt::or(&g["cat"], "apps").into(), count: f(&g["count"]) as usize, locked: f(&g["locked"]) as usize, cores: f(&g["cores"]), ram_mb: f(&g["ram_mb"]), pids: super::fmt::list(&g["pids"]).iter().map(|p| f(p) as u32).collect(), each: if g["each"].is_array() { super::fmt::list(&g["each"]).iter().map(|c| f(c) as f32).collect() } else { super::fmt::list(&g["pids"]).iter().map(|_| (f(&g["cores"]) / f(&g["count"]).max(1.0)) as f32).collect() }, base: super::fmt::list(&g["base"]).iter().map(|p| f(p) as i32).collect() }).collect();
        Usage { ts: f(&o["ts"]), secs: f(&o["secs"]), total_pct: f(&o["total_pct"]), cores: f(&o["cores"]) as usize, core_pct: super::fmt::list(&o["core_pct"]).iter().map(f).collect(), core_of: super::fmt::list(&o["core_of"]).iter().map(|v| f(v) as u8).collect(), groups, other_cores: f(&o["other_cores"]) }
    }
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: i32, buf: *mut u8, len: u32, ret: *mut u32) -> i32;
    fn NtQueryInformationProcess(h: HANDLE, class: i32, buf: *mut u8, len: u32, ret: *mut u32) -> i32;
}

struct P {
    cpu: i64,
    name: String,
    base: i32,
    ram_mb: f64,
}
type Key = (u32, i64);
struct Snap {
    at: Instant,
    /// the wall clock at the snapshot (100 ns since 1601), to tell what started since
    wall: i64,
    idle: i64,
    busy: i64,
    cores: Vec<(i64, i64)>,
    procs: HashMap<Key, P>,
}
fn i64_at(b: &[u8], o: usize) -> i64 {
    i64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn take() -> Snap {
    let ft = |t: FILETIME| ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64;
    let mut sn = Snap { at: Instant::now(), wall: 0, idle: 0, busy: 0, cores: vec![], procs: HashMap::new() };
    unsafe {
        let (mut i, mut k, mut u): (FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
        GetSystemTimes(&mut i, &mut k, &mut u);
        (sn.idle, sn.busy) = (ft(i), ft(k) + ft(u) - ft(i));
        let mut now: FILETIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime(&mut now);
        sn.wall = ft(now);
        let n = paceline::collectors::live::logical_cpus() as usize;
        let mut b = vec![0u8; 48 * n];
        let mut ret = 0;
        if NtQuerySystemInformation(8, b.as_mut_ptr(), b.len() as u32, &mut ret) == 0 {
            sn.cores = (0..n).map(|c| (i64_at(&b, c * 48), i64_at(&b, c * 48 + 8) + i64_at(&b, c * 48 + 16))).collect();
        }
        let mut len = 1usize << 20;
        for _ in 0..6 {
            // (u64s: the entries are aligned to 8)
            let mut b = vec![0u64; len / 8];
            let st = NtQuerySystemInformation(5, b.as_mut_ptr() as *mut u8, len as u32, &mut ret);
            if st as u32 == 0xC000_0004 {
                len = (len * 2).max(ret as usize + 65536) / 8 * 8;
                continue;
            }
            if st != 0 {
                break;
            }
            let b = std::slice::from_raw_parts(b.as_ptr() as *const u8, len);
            let mut o = 0;
            loop {
                let pid = i64_at(b, o + 80) as u32;
                if pid != 0 {
                    let (nl, np) = (u16::from_le_bytes([b[o + 56], b[o + 57]]) as usize / 2, i64_at(b, o + 64) as *const u16);
                    let name = if np.is_null() || nl == 0 { if pid == 4 { "System".into() } else { format!("pid {pid}") } } else { String::from_utf16_lossy(std::slice::from_raw_parts(np, nl)) };
                    sn.procs.insert((pid, i64_at(b, o + 32)), P { cpu: i64_at(b, o + 40) + i64_at(b, o + 48), name, base: i32::from_le_bytes(b[o + 72..o + 76].try_into().unwrap()), ram_mb: i64_at(b, o + 8) as f64 / 1_048_576.0 });
                }
                let next = u32::from_le_bytes(b[o..o + 4].try_into().unwrap()) as usize;
                if next == 0 {
                    break;
                }
                o += next;
            }
            break;
        }
    }
    sn
}

/// The core each logical processor belongs to: two threads of one core stand together in the pictures. Empty = not told.
pub fn core_of(n: usize) -> Vec<u8> {
    static SETS: OnceLock<Vec<paceline::collectors::CpuSet>> = OnceLock::new();
    let sets = SETS.get_or_init(paceline::collectors::live::cpu_sets);
    let v: Vec<u8> = (0..n).filter_map(|i| sets.iter().find(|s| s.group == 0 && s.logical as usize == i).map(|s| s.core)).collect();
    if v.len() == n && sets.len() == n { v } else { vec![] }
}
/// The logical processors of a list of Windows' cpu set numbers, as in a stored change.
pub fn of_sets(ids: &[u32], n: usize) -> Vec<bool> {
    let sets = paceline::collectors::live::cpu_sets();
    (0..n).map(|i| sets.iter().any(|s| s.group == 0 && s.logical as usize == i && ids.contains(&s.id))).collect()
}
/// Where these processes may run: the cores they were given, else those Windows lets them use. None: it does not say.
pub fn may_run_on(pids: &[u32], n: usize) -> Option<Vec<bool>> {
    let mut v = vec![false; n];
    let mut told = false;
    for p in pids {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, *p);
            if h.is_null() {
                continue;
            }
            let (mut ids, mut len) = ([0u32; 256], 0u32);
            let given = GetProcessDefaultCpuSets(h, ids.as_mut_ptr(), 256, &mut len) != 0 && len > 0;
            let (mut mine, mut all) = (0usize, 0usize);
            if given {
                of_sets(&ids[..len as usize], n).into_iter().enumerate().for_each(|(i, on)| v[i] |= on);
                told = true;
            } else if GetProcessAffinityMask(h, &mut mine, &mut all) != 0 {
                // (0: it runs in several groups of processors)
                (0..n).for_each(|i| v[i] |= mine == 0 || i >= 64 || mine >> i & 1 == 1);
                told = true;
            }
            CloseHandle(h);
        }
    }
    told.then_some(v)
}
/// Each logical processor's load since the last call, in percent.
pub fn cores_now(prev: &mut Vec<(i64, i64)>) -> Vec<f32> {
    let n = paceline::collectors::live::logical_cpus() as usize;
    let (mut b, mut ret) = (vec![0u8; 48 * n], 0);
    if unsafe { NtQuerySystemInformation(8, b.as_mut_ptr(), b.len() as u32, &mut ret) } != 0 {
        prev.clear();
        return vec![];
    }
    let now: Vec<(i64, i64)> = (0..n).map(|c| (i64_at(&b, c * 48), i64_at(&b, c * 48 + 8) + i64_at(&b, c * 48 + 16))).collect();
    let v = if prev.len() == n { prev.iter().zip(&now).map(|(a, b)| if b.1 > a.1 { (100.0 * (1.0 - (b.0 - a.0) as f32 / (b.1 - a.1) as f32)).clamp(0.0, 100.0) } else { 0.0 }).collect() } else { vec![] };
    *prev = now;
    v
}

fn has(l: &[&str], n: &str) -> bool {
    l.iter().any(|x| x.eq_ignore_ascii_case(n))
}
/// Processes that always run protected and host no service, and Defender's own should the service manager not answer.
const PROTECTED: [&str; 15] = ["MsMpEng.exe", "NisSrv.exe", "MpDefenderCoreService.exe", "MsSense.exe", "SenseCE.exe", "SenseNdr.exe", "SgrmBroker.exe", "csrss.exe", "smss.exe", "services.exe", "wininit.exe", "LsaIso.exe", "Secure System", "Registry", "Memory Compression"];
const SECURITY: [&str; 11] = ["MsMpEng.exe", "NisSrv.exe", "MpDefenderCoreService.exe", "SecurityHealthService.exe", "SecurityHealthSystray.exe", "smartscreen.exe", "MpCmdRun.exe", "MsSense.exe", "SenseCE.exe", "SenseNdr.exe", "SgrmBroker.exe"];
#[rustfmt::skip]
const SYSTEM: [&str; 35] = ["System", "Registry", "Memory Compression", "Secure System", "smss.exe", "csrss.exe", "wininit.exe", "services.exe", "lsass.exe", "svchost.exe", "dwm.exe", "winlogon.exe", "fontdrvhost.exe", "LsaIso.exe", "explorer.exe", "audiodg.exe", "spoolsv.exe", "WmiPrvSE.exe", "conhost.exe", "dllhost.exe", "sihost.exe", "taskhostw.exe", "RuntimeBroker.exe", "SearchIndexer.exe", "TiWorker.exe", "TrustedInstaller.exe", "ctfmon.exe", "rdpclip.exe", "TextInputHost.exe", "StartMenuExperienceHost.exe", "ShellExperienceHost.exe", "SearchHost.exe", "LockApp.exe", "wudfhost.exe", "WUDFHost.exe"];
/// The owner's own jobs: agent, build and script tools.
const JOBS: [&str; 22] = ["node.exe", "claude.exe", "python.exe", "pythonw.exe", "cargo.exe", "rustc.exe", "rust-analyzer.exe", "cl.exe", "link.exe", "dotnet.exe", "MSBuild.exe", "VBCSCompiler.exe", "git.exe", "bash.exe", "sh.exe", "powershell.exe", "pwsh.exe", "cmd.exe", "uv.exe", "ffmpeg.exe", "llama-server.exe", "ollama.exe"];
pub fn is_job(name: &str) -> bool {
    static GPU: OnceLock<regex::Regex> = OnceLock::new();
    has(&JOBS, name) || GPU.get_or_init(|| regex::Regex::new(r"(?i)^(python[0-9.]*(-64|-32)?|pythonw[0-9.]*(-64|-32)?|py|llama-server|ollama|ollama_llama_server)(\.exe)?$").unwrap()).is_match(name)
}
fn category(name: &str, path: Option<&str>) -> &'static str {
    let p = path.unwrap_or("").to_lowercase();
    let win = std::env::var("SystemRoot").unwrap_or_default().to_lowercase() + "\\";
    if is_job(name) {
        "jobs"
    } else if has(&SECURITY, name) || p.contains("windows defender") {
        "security"
    } else if has(&SYSTEM, name) || win.len() > 1 && p.starts_with(&win) || name.starts_with("pid ") {
        "system"
    } else {
        "apps"
    }
}
fn priority_word(b: i32) -> &'static str {
    match b {
        ..=4 => "Low",
        5..=6 => "Below normal",
        7..=8 => "Normal",
        9..=10 => "Above normal",
        11..=15 => "High",
        _ => "Realtime",
    }
}

/// Processes of running services that Windows starts protected; None = the service manager did not answer.
fn protected_services(known: &mut HashMap<String, bool>) -> Option<HashSet<u32>> {
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE);
        if scm.is_null() {
            return None;
        }
        let (mut pids, mut resume, mut ok) = (HashSet::new(), 0u32, false);
        for _ in 0..16 {
            let mut b = vec![0u64; 32 * 1024];
            let (mut need, mut count) = (0, 0);
            let r = EnumServicesStatusExW(scm, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_ACTIVE, b.as_mut_ptr() as *mut u8, (b.len() * 8) as u32, &mut need, &mut count, &mut resume, std::ptr::null());
            if r == 0 && GetLastError() != ERROR_MORE_DATA {
                break;
            }
            for sv in std::slice::from_raw_parts(b.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW, count as usize) {
                let pid = sv.ServiceStatusProcess.dwProcessId;
                let n = (0..).take_while(|i| *sv.lpServiceName.add(*i) != 0).count();
                let name = String::from_utf16_lossy(std::slice::from_raw_parts(sv.lpServiceName, n));
                let prot = *known.entry(name).or_insert_with(|| {
                    let h = OpenServiceW(scm, sv.lpServiceName, SERVICE_QUERY_CONFIG);
                    let (mut lp, mut n) = (0u32, 0);
                    let yes = !h.is_null() && QueryServiceConfig2W(h, SERVICE_CONFIG_LAUNCH_PROTECTED, &mut lp as *mut u32 as *mut u8, 4, &mut n) != 0 && lp != 0;
                    if !h.is_null() {
                        CloseServiceHandle(h);
                    }
                    yes
                });
                if prot && pid != 0 {
                    pids.insert(pid);
                }
            }
            if r != 0 {
                ok = true;
                break;
            }
        }
        CloseServiceHandle(scm);
        ok.then_some(pids)
    }
}
/// LSA protection (lsass.exe is no service): on when the Lsa key says so. Read once.
fn lsass_protected() -> bool {
    static R: OnceLock<bool> = OnceLock::new();
    *R.get_or_init(|| {
        use windows_sys::Win32::System::Registry::*;
        ["RunAsPPL", "RunAsPPLBoot"].iter().any(|n| {
            let (mut v, mut len) = (0u32, 4u32);
            let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, ids(r"SYSTEM\CurrentControlSet\Control\Lsa").as_ptr(), ids(n).as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut v as *mut _ as _, &mut len) };
            r == 0 && (v == 1 || v == 2)
        })
    })
}
fn why_words(pid: u32, err: u32, protected: bool) -> String {
    match err {
        _ if pid <= 4 => "Part of Windows itself (no program file)".into(),
        5 if protected => "Path unknown: a protected Windows process (Windows lets no program look inside it)".into(),
        5 => format!("Path unknown: Windows denied Paceline a look ({MORE_RIGHTS})"),
        87 | 299 => "Path unknown: the program ended before Paceline could read it".into(),
        0 => "Path unknown".into(),
        e => format!("Path unknown (Windows error {e})"),
    }
}

#[derive(Default)]
pub struct Sampler {
    prev: Option<Snap>,
    /// path, Windows' error, and whether the process itself says it is protected
    paths: HashMap<Key, (Option<String>, u32, Option<bool>)>,
    services: HashMap<String, bool>,
    /// the processes Paceline has no right to change, each asked once
    locked: HashMap<Key, bool>,
}
impl Sampler {
    fn path(&mut self, k: Key) -> (Option<String>, u32, Option<bool>) {
        if self.paths.len() > 4000 {
            self.paths.clear();
        }
        self.paths
            .entry(k)
            .or_insert_with(|| unsafe {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, k.0);
                if h.is_null() {
                    return (None, GetLastError(), None);
                }
                let (mut b, mut n) = ([0u16; 1024], 1024u32);
                let r = if QueryFullProcessImageNameW(h, 0, b.as_mut_ptr(), &mut n) != 0 {
                    (Some(String::from_utf16_lossy(&b[..n as usize])), 0, None)
                } else {
                    let e = GetLastError();
                    let (mut p, mut l) = (0u8, 0);
                    (None, e, (NtQueryInformationProcess(h, 61, &mut p, 1, &mut l) == 0).then_some(p & 7 != 0))
                };
                CloseHandle(h);
                r
            })
            .clone()
    }
    /// Not asked of Windows' own, an anti-cheat and what lies in a game folder: those are never slowed, and left alone here.
    fn locked(&mut self, k: Key, name: &str) -> bool {
        if let Some(v) = self.locked.get(&k) {
            return *v;
        }
        if self.locked.len() > 4000 {
            self.locked.clear();
        }
        let spared = k.0 <= 4 || paceline::safety::readonly_reason(name, &[]).is_some() || self.path(k).0.is_some_and(|p| paceline::safety::game_library(&p).is_some());
        let v = !spared && paceline::collectors::live::may_change(k.0) == Some(false);
        self.locked.insert(k, v);
        v
    }
    /// What used the CPU since the last look; the first look waits for its second snapshot.
    pub fn look(&mut self) -> Usage {
        self.look_for(Duration::from_millis(600))
    }
    pub fn look_for(&mut self, first: Duration) -> Usage {
        let a = self.prev.take().unwrap_or_else(take);
        if a.at.elapsed() < first {
            std::thread::sleep(first - a.at.elapsed());
        }
        let b = take();
        let n = paceline::collectors::live::logical_cpus() as usize;
        let wall = (b.at - a.at).as_secs_f64().max(1e-6) * 1e7;
        let pct = |busy: i64, all: i64| if all <= 0 { 0.0 } else { (100.0 * busy as f64 / all as f64).clamp(0.0, 100.0) };
        let (busy, idle) = (b.busy - a.busy, b.idle - a.idle);
        let total = pct(busy, busy + idle);
        let core_pct = a.cores.iter().zip(&b.cores).map(|(x, y)| pct((y.1 - x.1) - (y.0 - x.0), y.1 - x.1)).collect();
        // a process in both snapshots by its difference, one started since by all its time
        let mut by: HashMap<String, Vec<(Key, f64)>> = HashMap::new();
        for (k, p) in &b.procs {
            let d = a.procs.get(k).map(|o| p.cpu - o.cpu).unwrap_or(if k.1 >= a.wall { p.cpu } else { 0 });
            by.entry(p.name.to_lowercase()).or_default().push((*k, d.max(0) as f64 / wall));
        }
        let sum: f64 = by.values().flatten().map(|x| x.1).sum();
        let all = total * n as f64 / 100.0;
        // when the sum runs over the total (rounding between the two clocks), it is scaled down to it
        let scale = if sum > all && sum > 0.0 { all / sum } else { 1.0 };
        let mut asked: Option<Option<HashSet<u32>>> = None;
        let mut groups: Vec<Group> = Vec::new();
        for mut v in by.into_values() {
            v.sort_by(|x, y| y.1.total_cmp(&x.1));
            let top = v[0].0;
            let name = b.procs[&top].name.clone();
            let (mut path, err, own) = self.path(top);
            for (k, _) in v.iter().skip(1).take(8) {
                if path.is_some() {
                    break;
                }
                path = self.path(*k).0;
            }
            let mut path_why = String::new();
            if path.is_none() {
                let prot = err == 5 && own.unwrap_or_else(|| {
                    let sv = asked.get_or_insert_with(|| protected_services(&mut self.services));
                    sv.as_ref().is_some_and(|s| s.contains(&top.0)) || if name.eq_ignore_ascii_case("lsass.exe") { lsass_protected() } else { has(&PROTECTED, &name) }
                });
                path_why = why_words(top.0, err, prot);
            }
            let mut pr: Vec<&str> = Vec::new();
            for (k, _) in &v {
                let w = priority_word(b.procs[k].base);
                if !pr.contains(&w) {
                    pr.push(w);
                }
            }
            groups.push(Group { cat: category(&name, path.as_deref()).into(), path_why, priority: if pr.len() == 1 { pr[0].into() } else { format!("Mixed: {}", pr.join(", ")) }, count: v.len(), locked: v.iter().filter(|x| self.locked(x.0, &name)).count(), cores: v.iter().map(|x| x.1).sum::<f64>() * scale, ram_mb: v.iter().map(|x| b.procs[&x.0].ram_mb).sum(), pids: v.iter().map(|x| x.0 .0).collect(), each: v.iter().map(|x| (x.1 * scale) as f32).collect(), base: v.iter().map(|x| b.procs[&x.0].base).collect(), name, path });
        }
        groups.sort_by(|x, y| y.cores.total_cmp(&x.cores).then(y.ram_mb.total_cmp(&x.ram_mb)));
        self.prev = Some(b);
        Usage { ts: paceline::util::now_ms() as f64 / 1000.0, secs: wall / 1e7, total_pct: total, cores: n, core_pct, core_of: core_of(n), groups, other_cores: (all - sum).max(0.0) }
    }
}

/// `--sample-procs <file> [--secs N]`
pub fn cli(file: &str, secs: f64) -> i32 {
    let r = Sampler::default().look_for(Duration::from_secs_f64(secs));
    if let Err(e) = std::fs::write(file, serde_json::to_string_pretty(&r.to_json()).unwrap()) {
        eprintln!("error: {e}");
        return 1;
    }
    println!("sampled {} exe groups over {:.2} s: total {:.1}%", r.groups.len(), r.secs, r.total_pct); // plain: a line in a console
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_rows_add_up_to_the_pc() {
        let u = Sampler::default().look_for(Duration::from_millis(300));
        let sum: f64 = u.groups.iter().map(|g| g.cores).sum::<f64>() + u.other_cores;
        assert!((sum - u.total_pct * u.cores as f64 / 100.0).abs() < 0.05, "{sum} of {}", u.total_pct);
        assert!(u.groups.iter().any(|g| g.name == "System" && g.path_why.contains("Part of Windows")));
        assert_eq!(u.core_pct.len(), u.cores);
        let back = Usage::from_json(&u.to_json());
        assert_eq!(back.groups.len(), u.groups.len());
        // each process has its priority, the protected ones too: nobody had to be opened for it
        assert!(u.groups.iter().all(|g| g.base.len() == g.pids.len() && g.each.len() == g.pids.len()));
        assert!(u.groups.iter().any(|g| g.name == "csrss.exe" && g.base.iter().all(|b| *b > 8)));
    }
    #[test]
    fn a_program_says_where_it_may_run() {
        let n = paceline::collectors::live::logical_cpus() as usize;
        let v = may_run_on(&[std::process::id()], n).expect("this process");
        assert!(v.len() == n && v.iter().any(|x| *x));
        assert_eq!(may_run_on(&[], n), None);
        let mut prev = vec![];
        assert!(cores_now(&mut prev).is_empty(), "one look says nothing yet");
        std::thread::sleep(Duration::from_millis(50));
        let c = cores_now(&mut prev);
        assert!(c.len() == n && c.iter().all(|x| (0.0..=100.0).contains(x)));
    }
    #[test]
    fn programs_have_their_kind() {
        assert!(is_job("Python3.12.exe") && is_job("node.exe") && !is_job("notepad.exe"));
        assert_eq!((category("MsMpEng.exe", None), category("svchost.exe", None), category("pid 9", None), category("game.exe", Some("C:\\Games\\g\\game.exe"))), ("security", "system", "system", "apps"));
        assert_eq!((priority_word(4), priority_word(8), priority_word(13), priority_word(24)), ("Low", "Normal", "High", "Realtime"));
    }
}
