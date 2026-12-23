//! Memory plugin: the
//! standby list cleaner's default behaviour. Every `poll_secs` the engine reads the standby list
//! and free memory (PDH counters, no admin needed); when the standby list is over
//! `standby_min_mb` (1024 MB) AND free memory is under `free_below_mb` (0 = half of RAM, as the
//! cleaner suggests) it asks the elevated helper to purge the standby list. Purging needs
//! SeProfileSingleProcessPrivilege (NtSetSystemInformation, SystemMemoryListInformation,
//! MemoryPurgeStandbyList), so admin: a tiny helper service (`paceline-memsvc.exe`, installed
//! once with one UAC prompt; no scheduled task) does only that, on 127.0.0.1, and keeps the
//! purge counter (it is the one writer of that count). Without the helper the plugin says
//! "needs one-time admin setup" and does nothing. Cost guard: the check meters its own time and
//! backs off (poll interval doubled, up to 60 s) while it runs over `cpu_budget_pct`.
//! Timer resolution, the cleaner's other switch, is not copied: Windows 11 ignores a global
//! timer request from a background process.
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// The helper service's port on 127.0.0.1 (the hub's bus is 47611).
pub const HELPER_PORT: u16 = 47613;
pub const SERVICE_NAME: &str = "PacelineMemory";
pub const MAX_POLL_SECS: u64 = 60;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct MemoryCfg {
    pub enabled: bool,
    /// purge only when the standby list holds more than this (MB)
    pub standby_min_mb: u64,
    /// ... and free memory is under this (MB); 0 = half of the installed RAM
    pub free_below_mb: u64,
    pub poll_secs: u64,
    /// at least this long between two automatic purges
    pub min_gap_secs: u64,
    /// the plugin's own CPU budget, percent of one core; over it, it polls less often
    pub cpu_budget_pct: f64,
}
impl MemoryCfg {
    pub fn is_default(&self) -> bool {
        *self == MemoryCfg::default()
    }
}
impl Default for MemoryCfg {
    fn default() -> Self {
        MemoryCfg { enabled: true, standby_min_mb: 1024, free_below_mb: 0, poll_secs: 5, min_gap_secs: 30, cpu_budget_pct: 0.5 }
    }
}

/// One reading of memory, MB.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct MemReading {
    pub standby_mb: f64,
    pub free_mb: f64,
    pub total_mb: f64,
    /// RAM in use (total minus available, as Task Manager's "In use")
    #[serde(default)]
    pub used_mb: f64,
}

/// The Overview's RAM reading (RAM used / total, standby and free, live, next
/// to CPU): MB rounded, the share in use to 0.1 %. None without a total.
pub fn ram_json(m: &MemReading, ts: u64) -> Option<serde_json::Value> {
    (m.total_mb > 0.0).then(|| {
        serde_json::json!({"ts": ts, "used_mb": m.used_mb.round(), "total_mb": m.total_mb.round(), "standby_mb": m.standby_mb.round(), "free_mb": m.free_mb.round(), "pct": ram_pct(m)})
    })
}

/// RAM in use as a share of all RAM, 0.1 % steps (the history chart's RAM line).
pub fn ram_pct(m: &MemReading) -> f64 {
    if m.total_mb > 0.0 {
        (m.used_mb / m.total_mb * 1000.0).round().clamp(0.0, 1000.0) / 10.0
    } else {
        0.0
    }
}

/// The free-memory threshold in MB: the configured one, else half of RAM.
pub fn free_threshold(cfg: &MemoryCfg, total_mb: f64) -> f64 {
    if cfg.free_below_mb > 0 {
        cfg.free_below_mb as f64
    } else {
        total_mb / 2.0
    }
}

/// The cleaner's rule: standby over its minimum AND free under the threshold, and not within
/// `min_gap_secs` of the last purge.
pub fn should_purge(cfg: &MemoryCfg, m: &MemReading, last_purge: u64, now: u64) -> bool {
    cfg.enabled && m.total_mb > 0.0 && m.standby_mb > cfg.standby_min_mb as f64 && m.free_mb < free_threshold(cfg, m.total_mb) && now >= last_purge.saturating_add(cfg.min_gap_secs)
}

/// The self-meter of the plugin: the time each check took against the poll interval. Over
/// budget, the interval doubles (up to MAX_POLL_SECS); back under half of it, it returns to
/// the configured one step by step.
#[derive(Debug, Default, Clone)]
pub struct Backoff {
    pub poll_secs: u64,
    pub cost_pct: f64,
}
impl Backoff {
    pub fn new(cfg: &MemoryCfg) -> Self {
        Backoff { poll_secs: cfg.poll_secs.max(1), cost_pct: 0.0 }
    }
    /// One check cost `busy_ms` of CPU time; returns the next interval.
    pub fn note(&mut self, cfg: &MemoryCfg, busy_ms: f64) -> u64 {
        let pct = busy_ms / (self.poll_secs as f64 * 1000.0) * 100.0;
        self.cost_pct = if self.cost_pct == 0.0 { pct } else { self.cost_pct * 0.7 + pct * 0.3 };
        if self.cost_pct > cfg.cpu_budget_pct {
            self.poll_secs = (self.poll_secs * 2).min(MAX_POLL_SECS);
        } else if self.cost_pct < cfg.cpu_budget_pct / 2.0 && self.poll_secs > cfg.poll_secs.max(1) {
            self.poll_secs = (self.poll_secs / 2).max(cfg.poll_secs.max(1));
        }
        self.poll_secs
    }
}

/// The helper's answer: purge counts (it keeps them) and the last result.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct HelperStatus {
    pub purges: u64,
    pub auto: u64,
    pub manual: u64,
    /// the last purge that worked; a failed try moves only last_try_ts (an older helper, without
    /// last_try_ts, moved last_ts on a failed try too)
    pub last_ts: u64,
    pub last_try_ts: u64,
    pub last_ok: bool,
    pub last_error: String,
    /// the helper's own working set, MB (the Memory card's "Costs N% CPU and N MB of memory")
    pub ram_mb: f64,
    /// this helper measures what each
    /// purge releases (the standby list before minus after, never below 0). An older helper leaves
    /// it false (serde default): it only counts purges, so the app says amounts need Set up again.
    pub measures: bool,
    /// standby list released by the measured purges, MB, in total and per local day (YYYY-MM-DD;
    /// the last RELEASE_DAYS days kept); kept in memsvc.json, so across restarts and re-installs
    pub released_mb: f64,
    pub released_days: std::collections::BTreeMap<String, f64>,
    /// the first measured purge (0 = none yet): purges before it have no amount ("since <date>")
    pub released_since: u64,
    /// how many purges were measured, and what the last one released (MB)
    pub measured_purges: u64,
    pub last_released_mb: f64,
}

/// Days of per-day released amounts kept in memsvc.json.
pub const RELEASE_DAYS: usize = 62;

impl HelperStatus {
    /// One try at `now`: only a purge that worked counts and moves `last_ts`.
    pub fn note_try(&mut self, r: Result<(), String>, manual: bool, now: u64) {
        self.last_try_ts = now;
        self.last_ok = r.is_ok();
        self.last_error = r.err().unwrap_or_default();
        if self.last_ok {
            self.purges += 1;
            *(if manual { &mut self.manual } else { &mut self.auto }) += 1;
            self.last_ts = now;
        }
    }
    /// One purge done: the standby list before and after it (MB; None = not read). Only a purge
    /// with both readings is measured; its amount is before minus after, never below 0 (Windows
    /// may refill the list between the two reads), added to the total and to its local `day`.
    pub fn note_release(&mut self, before: Option<f64>, after: Option<f64>, now: u64, day: &str) {
        self.measures = true;
        let (Some(b), Some(a)) = (before, after) else { return };
        if !(b.is_finite() && a.is_finite()) {
            return;
        }
        let mb = ((b - a).max(0.0) * 10.0).round() / 10.0;
        self.released_mb = ((self.released_mb + mb) * 10.0).round() / 10.0;
        let d = self.released_days.entry(day.to_string()).or_insert(0.0);
        *d = ((*d + mb) * 10.0).round() / 10.0;
        while self.released_days.len() > RELEASE_DAYS {
            let first = self.released_days.keys().next().cloned().unwrap_or_default();
            self.released_days.remove(&first);
        }
        if self.released_since == 0 {
            self.released_since = now;
        }
        self.measured_purges += 1;
        self.last_released_mb = mb;
    }
}

/// HelperStatus's released fields and purge counts. The helper also keeps them in its service's registry key
/// (LEDGER_VALUE under ledger_key(): SYSTEM and Administrators write, no older helper or installer
/// touches it, uninstall removes it with the service), because a helper from before 2026-12-22 reads
/// memsvc.json into its own fields and writes it back without these at its next purge.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct ReleaseLedger {
    pub released_mb: f64,
    pub released_days: std::collections::BTreeMap<String, f64>,
    pub released_since: u64,
    pub measured_purges: u64,
    pub last_released_mb: f64,
    pub purges: u64,
    pub auto: u64,
    pub manual: u64,
    pub last_ts: u64,
}

/// The registry value that keeps the ledger, under ledger_key() in HKEY_LOCAL_MACHINE.
pub const LEDGER_VALUE: &str = "ReleaseLedger";
pub fn ledger_key() -> String {
    format!(r"SYSTEM\CurrentControlSet\Services\{SERVICE_NAME}\Parameters")
}

impl HelperStatus {
    pub fn ledger(&self) -> ReleaseLedger {
        ReleaseLedger {
            released_mb: self.released_mb,
            released_days: self.released_days.clone(),
            released_since: self.released_since,
            measured_purges: self.measured_purges,
            last_released_mb: self.last_released_mb,
            purges: self.purges,
            auto: self.auto,
            manual: self.manual,
            last_ts: self.last_ts,
        }
    }

    /// The helper's state when it starts: memsvc.json (`file`), with the released fields taken from
    /// the kept ledger (`kept`, JSON) when that holds more measured purges than the file (an older
    /// helper ran in between and wrote the file back without them). The purge counts come from the one
    /// that counted more: the file after an older helper's purges (counted with no amount), the kept
    /// ledger when the file is lost; never fewer than the measured purges.
    pub fn at_start(file: Option<&str>, kept: Option<&str>) -> HelperStatus {
        let mut s: HelperStatus = file.and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
        // an older helper (no last_try_ts) moved last_ts on a failed try too: that is no purge's time
        if !s.last_ok && !s.last_error.is_empty() && s.last_try_ts == 0 {
            (s.last_try_ts, s.last_ts) = (s.last_ts, 0);
        }
        if let Some(k) = kept.and_then(|t| serde_json::from_str::<ReleaseLedger>(t).ok()) {
            if k.measured_purges > s.measured_purges {
                s.released_mb = k.released_mb;
                s.released_days = k.released_days;
                s.released_since = k.released_since;
                s.measured_purges = k.measured_purges;
                s.last_released_mb = k.last_released_mb;
            }
            // the same count with no time: the file's time was a failed try's (above)
            if k.purges > s.purges || (s.last_ts == 0 && k.purges == s.purges) {
                (s.purges, s.auto, s.manual, s.last_ts) = (k.purges, k.auto, k.manual, k.last_ts);
            }
        }
        s.purges = s.purges.max(s.measured_purges);
        s
    }
}

#[cfg(windows)]
fn wz(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A REG_SZ value; None when the key or value is missing or not a string.
#[cfg(windows)]
pub fn reg_read_str(root: windows_sys::Win32::System::Registry::HKEY, subkey: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    let (k, v) = (wz(subkey), wz(value));
    let mut size: u32 = 0;
    if unsafe { RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) } != 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    if unsafe { RegGetValueW(root, k.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) } != 0 {
        return None;
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Writes a REG_SZ value, making the key when it is missing; false when Windows refuses.
#[cfg(windows)]
pub fn reg_write_str(root: windows_sys::Win32::System::Registry::HKEY, subkey: &str, value: &str, data: &str) -> bool {
    use windows_sys::Win32::System::Registry::{RegSetKeyValueW, REG_SZ};
    let (k, v, d) = (wz(subkey), wz(value), wz(data));
    unsafe { RegSetKeyValueW(root, k.as_ptr(), v.as_ptr(), REG_SZ, d.as_ptr().cast(), (d.len() * 2) as u32) == 0 }
}

/// The ledger the helper kept (JSON), or None.
#[cfg(windows)]
pub fn ledger_read() -> Option<String> {
    reg_read_str(windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE, &ledger_key(), LEDGER_VALUE)
}
#[cfg(not(windows))]
pub fn ledger_read() -> Option<String> {
    None
}
/// Keeps the ledger (the helper, LocalSystem, after each purge); false when it could not.
#[cfg(windows)]
pub fn ledger_write(l: &ReleaseLedger) -> bool {
    serde_json::to_string(l).map(|t| reg_write_str(windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE, &ledger_key(), LEDGER_VALUE, &t)).unwrap_or(false)
}
#[cfg(not(windows))]
pub fn ledger_write(_l: &ReleaseLedger) -> bool {
    false
}
/// The standby list now, MB (PDH, as the engine reads it); None when the counters do not answer.
#[cfg(windows)]
pub fn standby_now() -> Option<f64> {
    MemCounters::new()?.read().map(|m| m.standby_mb)
}
#[cfg(not(windows))]
pub fn standby_now() -> Option<f64> {
    None
}

/// A request to the helper: `GET /status` or `POST /purge?why=auto|manual`. None when no
/// helper answers (not installed or not running).
pub fn helper_call(method: &str, path: &str) -> Option<HelperStatus> {
    let addr = SocketAddr::from(([127, 0, 0, 1], HELPER_PORT));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let req = format!("{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nX-Paceline: 1\r\nContent-Length: 0\r\n\r\n");
    s.write_all(req.as_bytes()).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    let body = out.split("\r\n\r\n").nth(1)?;
    serde_json::from_str(body).ok()
}

/// The helper's request parser: (method, path) of a request that carries `X-Paceline: 1`
/// (a page in a browser cannot send that header without a preflight the helper never answers).
pub fn parse_request(head: &str) -> Option<(String, String)> {
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split(' ');
    let (m, p) = (parts.next()?.to_string(), parts.next()?.to_string());
    let ok = lines.any(|l| l.split_once(':').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("x-paceline") && v.trim() == "1"));
    ok.then_some((m, p))
}

/// The standby list purge itself (the helper runs it as LocalSystem): enables
/// SeProfileSingleProcessPrivilege on its token, then NtSetSystemInformation
/// (SystemMemoryListInformation = 80, MemoryPurgeStandbyList = 4).
#[cfg(windows)]
pub fn purge_standby() -> Result<(), String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, LUID};
    use windows_sys::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    #[link(name = "ntdll")]
    extern "system" {
        fn NtSetSystemInformation(class: i32, info: *const std::ffi::c_void, len: u32) -> i32;
    }
    unsafe {
        let mut tok: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut tok) == 0 {
            return Err(format!("OpenProcessToken failed ({})", GetLastError()));
        }
        let name: Vec<u16> = "SeProfileSingleProcessPrivilege\0".encode_utf16().collect();
        let mut luid = LUID { LowPart: 0, HighPart: 0 };
        let ok = LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0;
        let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        let adj = ok && AdjustTokenPrivileges(tok, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut()) != 0 && GetLastError() == 0;
        CloseHandle(tok);
        if !adj {
            return Err("this needs administrator rights (SeProfileSingleProcessPrivilege)".into());
        }
        let cmd: i32 = 4; // MemoryPurgeStandbyList
        let st = NtSetSystemInformation(80, &cmd as *const i32 as *const _, 4);
        if st < 0 {
            return Err(format!("NtSetSystemInformation failed (0x{:08x})", st as u32));
        }
        Ok(())
    }
}
#[cfg(not(windows))]
pub fn purge_standby() -> Result<(), String> {
    Err("Windows only".into())
}

/// Memory now from PDH (no admin): the standby list (its three priority bands) and the free
/// and zero page list; total from GlobalMemoryStatusEx.
#[cfg(windows)]
pub struct MemCounters {
    q: isize,
    c: [isize; 4],
}
#[cfg(windows)]
impl MemCounters {
    pub fn new() -> Option<Self> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCollectQueryData, PdhOpenQueryW};
        let paths = ["\\Memory\\Standby Cache Core Bytes", "\\Memory\\Standby Cache Normal Priority Bytes", "\\Memory\\Standby Cache Reserve Bytes", "\\Memory\\Free & Zero Page List Bytes"];
        unsafe {
            let mut q = 0isize;
            if PdhOpenQueryW(std::ptr::null(), 0, &mut q as *mut isize as *mut _) != 0 {
                return None;
            }
            let mut c = [0isize; 4];
            for (i, p) in paths.iter().enumerate() {
                let w: Vec<u16> = p.encode_utf16().chain(std::iter::once(0)).collect();
                if PdhAddEnglishCounterW(q as _, w.as_ptr(), 0, &mut c[i] as *mut isize as *mut _) != 0 {
                    return None;
                }
            }
            PdhCollectQueryData(q as _);
            Some(MemCounters { q, c })
        }
    }
    pub fn read(&mut self) -> Option<MemReading> {
        use windows_sys::Win32::System::Performance::{PdhCollectQueryData, PdhGetFormattedCounterValue, PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE};
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        unsafe {
            if PdhCollectQueryData(self.q as _) != 0 {
                return None;
            }
            let mut v = [0f64; 4];
            for (i, c) in self.c.iter().enumerate() {
                let mut val: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
                if PdhGetFormattedCounterValue(*c as _, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut val) != 0 {
                    return None;
                }
                v[i] = val.Anonymous.doubleValue / 1048576.0;
            }
            let mut ms: MEMORYSTATUSEX = std::mem::zeroed();
            ms.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            let ok = GlobalMemoryStatusEx(&mut ms) != 0;
            let total = if ok { ms.ullTotalPhys as f64 / 1048576.0 } else { 0.0 };
            let used = if ok { ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys) as f64 / 1048576.0 } else { 0.0 };
            Some(MemReading { standby_mb: v[0] + v[1] + v[2], free_mb: v[3], total_mb: total, used_mb: used })
        }
    }
}
#[cfg(windows)]
impl Drop for MemCounters {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Performance::PdhCloseQuery(self.q as _);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cleaner's defaults: standby over 1024 MB AND free under half of RAM; neither alone.
    /// the Overview's RAM reading and the chart's share in use
    #[test]
    fn ram_reading_for_the_overview() {
        let m = MemReading { standby_mb: 8123.4, free_mb: 2048.6, total_mb: 32768.0, used_mb: 21504.4 };
        let v = ram_json(&m, 7).unwrap();
        assert_eq!(v["used_mb"], serde_json::json!(21504.0));
        assert_eq!(v["total_mb"], serde_json::json!(32768.0));
        assert_eq!(v["standby_mb"], serde_json::json!(8123.0));
        assert_eq!(v["free_mb"], serde_json::json!(2049.0));
        assert_eq!(ram_pct(&m), 65.6);
        assert!(ram_json(&MemReading::default(), 7).is_none(), "no total: no reading, never 0 of 0");
        assert_eq!(ram_pct(&MemReading { used_mb: 99999.0, total_mb: 100.0, ..Default::default() }), 100.0);
    }
    /// released memory per purge = standby before minus after, never below 0,
    /// per local day and in total; a purge without both readings has no amount; the first
    /// measured purge sets "since"; an older helper's memsvc.json (no such fields) reads as not
    /// measuring and keeps its counts.
    #[test]
    fn release_history_survives_an_older_helper() {
        // the helper before 2026-12-22 (4f349ff, src/memory.rs HelperStatus): these fields only,
        // serde(default), unknown fields ignored on read and so dropped at its next write
        #[derive(Serialize, Deserialize, Default)]
        #[serde(default)]
        struct OlderHelper {
            purges: u64,
            auto: u64,
            manual: u64,
            last_ts: u64,
            last_ok: bool,
            last_error: String,
            ram_mb: f64,
        }
        let mut s = HelperStatus { purges: 12, auto: 12, ..Default::default() };
        s.note_release(Some(5000.0), Some(1200.0), 1_797_642_089, "2026-12-19");
        s.note_release(Some(4100.0), Some(900.0), 1_797_818_489, "2026-12-21");
        s.purges += 2;
        s.auto += 2;
        let file = serde_json::to_string_pretty(&s).unwrap();
        // what the helper keeps in its service's registry key after each purge (ledger_write)
        let kept = serde_json::to_string(&s.ledger()).unwrap();
        // rolled back: the older helper reads memsvc.json, purges once, writes it back (its purge())
        let mut old: OlderHelper = serde_json::from_str(&file).unwrap();
        old.purges += 1;
        old.auto += 1;
        let rewritten = serde_json::to_string_pretty(&old).unwrap();
        println!("older helper wrote back released_mb: {}", rewritten.contains("released_mb"));
        // Set up again with this version: the new helper starts on that file
        let back = HelperStatus::at_start(Some(&rewritten), Some(&kept));
        println!("released before rollback {} MB over {} measured purges since {}; after {} MB over {} since {}; purges {}", s.released_mb, s.measured_purges, s.released_since, back.released_mb, back.measured_purges, back.released_since, back.purges);
        let released = |s: &HelperStatus| ReleaseLedger { purges: 0, auto: 0, manual: 0, last_ts: 0, ..s.ledger() };
        assert_eq!(released(&back), released(&s), "the release history survives the older helper");
        assert_eq!((back.purges, back.auto), (15, 15), "the older helper's purge is counted, with no amount");
        // a file that has measured more than the kept copy (a write to the registry failed) wins
        let mut more = s.clone();
        more.note_release(Some(3000.0), Some(1000.0), 1_797_818_600, "2026-12-21");
        let ahead = HelperStatus::at_start(Some(&serde_json::to_string(&more).unwrap()), Some(&kept));
        assert_eq!(ahead.ledger(), more.ledger());
        // nothing kept, or nothing readable: the file as it is
        assert_eq!(HelperStatus::at_start(Some(&file), None), s);
        assert_eq!(HelperStatus::at_start(Some(&file), Some("not json")), s);
        assert_eq!(HelperStatus::at_start(None, None), HelperStatus::default());
        // memsvc.json lost: the counts come back with the amounts; a ledger from
        // before it kept counts gives at least the measured purges, never 0 beside a released total
        let lost = HelperStatus::at_start(None, Some(&kept));
        assert_eq!((lost.purges, lost.auto, lost.released_mb), (14, 14, s.released_mb));
        let old_kept = HelperStatus::at_start(None, Some(r#"{"released_mb":7000.0,"released_since":1797642089,"measured_purges":2}"#));
        assert_eq!((old_kept.purges, old_kept.last_ts, old_kept.released_mb), (2, 0, 7000.0));
    }
    /// rt gate N1: Set up again after an older helper's failed try: its time is no purge's time
    #[test]
    fn an_older_helpers_failed_try_is_not_the_last_purge() {
        let old = r#"{"purges":49,"auto":49,"manual":0,"last_ts":5000,"last_ok":false,"last_error":"refused"}"#;
        let s = HelperStatus::at_start(Some(old), None);
        assert_eq!((s.purges, s.last_ts, s.last_try_ts), (49, 0, 5000));
        let kept = r#"{"purges":49,"auto":49,"last_ts":4000}"#;
        assert_eq!(HelperStatus::at_start(Some(old), Some(kept)).last_ts, 4000, "the ledger knows the time");
        let mut s = HelperStatus::default();
        s.note_try(Ok(()), false, 4000);
        s.note_try(Err("refused".into()), false, 5000);
        let again = HelperStatus::at_start(Some(&serde_json::to_string(&s).unwrap()), None);
        assert_eq!((again.last_ts, again.last_try_ts), (4000, 5000), "this helper's own file is read as it is");
    }
    /// a failed try never moves the time of the last purge
    #[test]
    fn a_failed_purge_keeps_the_last_purge_time() {
        let mut s = HelperStatus::default();
        s.note_try(Ok(()), true, 1000);
        s.note_try(Ok(()), false, 2000);
        s.note_try(Err("refused".into()), false, 3000);
        assert_eq!((s.purges, s.manual, s.auto, s.last_ts, s.last_try_ts, s.last_ok, s.last_error.as_str()), (2, 1, 1, 2000, 3000, false, "refused"));
        s.note_try(Ok(()), false, 4000);
        assert_eq!((s.purges, s.last_ts, s.last_ok, s.last_error.as_str()), (3, 4000, true, ""));
    }

    #[cfg(windows)]
    #[test]
    fn release_ledger_registry_round_trip() {
        // the helper's own registry read and write (ledger_read/ledger_write use them on HKLM, which
        // needs admin): here on a throwaway key of this user's
        use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
        let key = format!(r"Software\paceline-test-ledger-{}", std::process::id());
        let mut s = HelperStatus::default();
        s.note_release(Some(5000.0), Some(1200.4), 1_797_642_089, "2026-12-19");
        s.note_try(Ok(()), false, 1_797_642_089);
        let t = serde_json::to_string(&s.ledger()).unwrap();
        let wrote = reg_write_str(HKEY_CURRENT_USER, &key, LEDGER_VALUE, &t);
        let read = reg_read_str(HKEY_CURRENT_USER, &key, LEDGER_VALUE);
        let missing = reg_read_str(HKEY_CURRENT_USER, &key, "no-such-value");
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wz(&key).as_ptr()) };
        println!("wrote {wrote}, read back equal {}", read.as_deref() == Some(t.as_str()));
        assert!(wrote);
        assert_eq!(read.as_deref(), Some(t.as_str()));
        assert_eq!(missing, None);
        assert_eq!(HelperStatus::at_start(None, read.as_deref()).ledger(), s.ledger());
    }

    #[test]
    fn released_is_before_minus_after_never_below_zero_per_day() {
        let mut s: HelperStatus = serde_json::from_str(r#"{"purges":37,"manual":2,"auto":35,"last_ts":5,"last_ok":true}"#).unwrap();
        assert!(!s.measures && s.released_mb == 0.0 && s.released_since == 0, "an older helper measures nothing");
        assert_eq!(s.purges, 37);
        s.note_release(Some(5210.0), Some(310.0), 1000, "2026-12-21");
        assert!(s.measures);
        assert_eq!((s.released_mb, s.last_released_mb, s.released_since, s.measured_purges), (4900.0, 4900.0, 1000, 1));
        s.note_release(Some(300.0), Some(450.0), 2000, "2026-12-22");
        assert_eq!((s.released_mb, s.last_released_mb, s.measured_purges), (4900.0, 0.0, 2), "refilled between the reads: 0, never negative");
        s.note_release(Some(2000.0), Some(500.0), 3000, "2026-12-22");
        s.note_release(None, Some(500.0), 4000, "2026-12-22");
        s.note_release(Some(f64::NAN), Some(1.0), 4000, "2026-12-22");
        assert_eq!((s.released_mb, s.measured_purges, s.released_since), (6400.0, 3, 1000), "unread purges add nothing");
        assert_eq!(s.released_days.get("2026-12-21"), Some(&4900.0));
        assert_eq!(s.released_days.get("2026-12-22"), Some(&1500.0));
        // kept across a restart: written and read back as memsvc.json
        let back: HelperStatus = serde_json::from_str(&serde_json::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        for d in 0..100u64 {
            s.note_release(Some(10.0), Some(0.0), 5000 + d, &format!("2027-{:02}-{:02}", 1 + d / 28, 1 + d % 28));
        }
        assert_eq!(s.released_days.len(), RELEASE_DAYS);
        assert_eq!(s.released_mb, 7400.0, "the total keeps what the trimmed days held");
    }    #[test]
    fn purges_only_when_both_conditions_hold() {
        let c = MemoryCfg::default();
        let m = |standby: f64, free: f64| MemReading { standby_mb: standby, free_mb: free, total_mb: 16384.0, used_mb: 8000.0 };
        assert!(should_purge(&c, &m(4000.0, 2000.0), 0, 100));
        assert!(!should_purge(&c, &m(1000.0, 2000.0), 0, 100), "standby under 1024 MB");
        assert!(!should_purge(&c, &m(4000.0, 9000.0), 0, 100), "free over half of RAM");
        assert!(!should_purge(&c, &m(4000.0, 2000.0), 90, 100), "within the minimum gap");
        assert!(!should_purge(&MemoryCfg { enabled: false, ..c.clone() }, &m(4000.0, 2000.0), 0, 100));
        assert!(should_purge(&MemoryCfg { free_below_mb: 3000, ..c.clone() }, &m(4000.0, 2500.0), 0, 100));
        assert!(!should_purge(&MemoryCfg { free_below_mb: 3000, ..c }, &m(4000.0, 3500.0), 0, 100));
    }

    /// The plugin's cost guard: over its budget it polls less often, under half of it it comes
    /// back to the configured interval.
    #[test]
    fn backs_off_over_its_own_budget() {
        let c = MemoryCfg::default();
        let mut b = Backoff::new(&c);
        assert_eq!(b.poll_secs, 5);
        // 100 ms per 5 s check = 2% of a core: over the 0.5% budget
        let mut last = 0;
        for _ in 0..10 {
            last = b.note(&c, 100.0);
        }
        assert_eq!(last, MAX_POLL_SECS);
        for _ in 0..40 {
            last = b.note(&c, 1.0);
        }
        assert_eq!(last, 5);
    }

    #[test]
    fn helper_requests_need_the_header() {
        assert_eq!(parse_request("POST /purge?why=manual HTTP/1.0\r\nX-Paceline: 1\r\n"), Some(("POST".into(), "/purge?why=manual".into())));
        assert_eq!(parse_request("POST /purge HTTP/1.0\r\nOrigin: http://evil\r\n"), None);
    }
}