//! The only code that changes a process or the power plan. Every call already passed
//! `safety::check`; raw priority values pass `safety::guard_class` again here.
use crate::safety::{guard_class, Action, Restraint};

/// The process a change or an undo is meant for: exe file name + creation time (100 ns).
#[derive(Clone, Copy, Debug)]
pub struct Ident<'a> {
    pub exe: &'a str,
    pub created: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ActError {
    /// The pid is not (or no longer) that process, or its identity cannot be read: nothing written.
    NotSame(String),
    /// The durable journal row could not be written: nothing changed.
    Journal(String),
    /// Refused (protected, anti-cheat) or the OS failed the open, the read or the write.
    Os(String),
}

impl std::fmt::Display for ActError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ActError::NotSame(x) | ActError::Journal(x) | ActError::Os(x) => f.write_str(x),
        }
    }
}

/// no check-then-reopen. Each call opens the process ONCE, verifies its identity
/// (exe + creation time) ON THAT HANDLE, and acts through the same handle. `change` also reads
/// the "before" value on it and hands it to `journal` (the durable row) BEFORE it writes; a
/// journal error writes nothing.
pub trait Actuator {
    fn change(&mut self, pid: u32, who: Ident, a: &Action, journal: &mut dyn FnMut(&str) -> Result<(), String>) -> Result<String, ActError>;
    fn undo(&mut self, pid: u32, who: Ident, a: &Action, before: &str) -> Result<(), ActError>;
    /// Ends the process (Action::End); `journal` is written first, as for a change.
    fn end(&mut self, pid: u32, who: Ident, journal: &mut dyn FnMut() -> Result<(), String>) -> Result<(), ActError>;
    /// Whether `pid` still is `who`, changed at `since` (Unix seconds). Some(false) only when it is certain that it ended or
    /// that the pid is another process now; None = cannot be told, which never counts as ended.
    fn still(&self, _pid: u32, _who: Ident, _since: u64) -> Option<bool> {
        None
    }
    /// Whether that process stands still, paused by whomever; None = cannot be told.
    fn paused(&self, _pid: u32) -> Option<bool> {
        None
    }
    /// This PC has two kinds of cores, so the strong restraints set the efficiency mode too (`writes`).
    fn hybrid(&self) -> bool {
        false
    }
    /// The efficiency mode of that process now (`eco_of`); None = cannot be told.
    fn eco(&self, _pid: u32) -> Option<u32> {
        None
    }
    /// A new look begins: `still` and `paused` read the list of all processes again, at most once until the next one.
    fn new_look(&mut self) {}
}

/// The journal's "before" of a pause made by handle: Windows itself lets the process run again the moment
/// Paceline's process ends, however it ends, so nothing stays paused and a later engine has nothing to resume.
pub const PAUSED_BY_HANDLE: &str = "handle";

/// One thing an action sets.
#[derive(Clone, Debug, PartialEq)]
pub enum Write {
    /// The CPU priority class.
    Class(u32),
    /// The disk priority.
    Io(u32),
    Memory(u32),
    /// The efficiency mode, on.
    Eco,
    Cores(Vec<u32>),
    Pause,
    Plan(String),
}
/// Everything `a` sets: the one list. The change writes it, the undo puts it back, and the look whether anything of a change
/// is still in place (`Enforcer::still_slowed`) goes through it, each with a match that knows every kind: a new one does not
/// compile until all three do it. A restraint only ever lowers: what is lower by itself stays (`lowers`).
pub fn writes(a: &Action, hybrid: bool) -> Vec<Write> {
    let eco = hybrid.then_some(Write::Eco);
    match a {
        Action::Priority(p) => vec![Write::Class(p.class())],
        Action::IoPriority(p) => vec![Write::Io(p.value())],
        Action::CpuSets(ids) => vec![Write::Cores(ids.clone())],
        // Never the disk priority of an app: beside other disk use Windows lets a lowered one read back
        // its paged-out memory 300 times slower (227 reads a second for 76,000), and on 2026-12-24 a
        // laptop short of memory stood still for it with 8 GB free again. Only our own jobs (Full) get it.
        Action::Restrain(Restraint::Light) => vec![Write::Class(0x4000)],
        Action::Restrain(Restraint::Calm) => [Write::Class(0x4000), Write::Memory(crate::pressure::CALM_MEMORY)].into_iter().chain(eco).collect(),
        Action::Restrain(Restraint::Full) => [Write::Class(0x40), Write::Io(0), Write::Memory(crate::jobs::LOW_MEMORY)].into_iter().chain(eco).collect(),
        Action::Suspend => vec![Write::Pause],
        Action::PowerPlan(p) => vec![Write::Plan(p.clone())],
        Action::End | Action::Report => vec![],
    }
}
pub fn lowers(a: &Action) -> bool {
    matches!(a, Action::Restrain(_))
}
/// A priority class by its rank: Windows' own numbers are in no order.
pub fn rank(class: u32) -> u32 {
    [0x40, 0x4000, 0x20, 0x8000, 0x80, 0x100].iter().position(|c| *c == class).unwrap_or(2) as u32
}
/// The efficiency mode as one number, from `live::throttling`: 0 = Windows decides, 1 = the program turned it off, 3 = on.
pub fn eco_of(v: (u32, u32)) -> u32 {
    if v.0 & 1 == 0 { 0 } else { 1 | (v.1 & 1) << 1 }
}
pub const ECO_ON: u32 = 3;

/// The values of a program that a restraint touches: its "before" in the journal, "class,io[,memory[,efficiency mode]]". The
/// last two are there only when the program had its own; versions up to 0.4.15 read the first three.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Own {
    pub class: u32,
    pub io: u32,
    pub memory: u32,
    pub eco: u32,
}
impl Own {
    pub fn decode(s: &str) -> Option<Own> {
        let (class, io) = decode_restraint_before(s)?;
        let eco = s.split(',').nth(3).and_then(|m| m.parse().ok()).unwrap_or(0);
        Some(Own { class, io, memory: restraint_memory(s), eco })
    }
    pub fn encode(&self) -> String {
        let b = encode_restraint_before(self.class, self.io);
        match (self.memory, self.eco) {
            (5, 0) => b,
            (m, 0) => format!("{b},{m}"),
            (m, e) => format!("{b},{m},{e}"),
        }
    }
}
/// The "before" to note: the one that is `given` (what a program started slowed had by itself), else the one just `read`. The
/// efficiency mode is never handed on to a started program, so that one is always as read.
pub fn before_of(given: Option<&str>, read: &str) -> String {
    match given {
        Some(g) => match (Own::decode(g), Own::decode(read).filter(|_| read.starts_with("0x"))) {
            (Some(own), Some(r)) if own.eco == 0 && r.eco != 0 => Own { eco: r.eco, ..own }.encode(),
            _ => g.to_string(),
        },
        None => read.to_string(),
    }
}

/// Records calls; used by tests and by `paceline` dry tooling.
#[derive(Default, Debug)]
pub struct FakeActuator {
    /// Process identities (pid -> exe, creation time); None = every pid is still its process.
    pub procs: Option<std::collections::HashMap<u32, (String, u64)>>,
    pub applied: Vec<(u32, Action)>,
    pub undone: Vec<(u32, Action, String)>,
    pub fail: bool,
    /// What `change` reads as the value before (None: "before-N").
    pub before: Option<String>,
    pub ended: Vec<u32>,
    /// Every undo is refused (as the anti-cheat guard refuses one).
    pub fail_undo: bool,
    /// Processes that run but cannot be opened, not even to ask who they are.
    pub shut: std::collections::HashSet<u32>,
    /// Identities checked, in order, by the same call that wrote (tests assert no separate check).
    pub verified: Vec<(u32, String, u64)>,
}

impl FakeActuator {
    fn verify(&mut self, pid: u32, who: Ident) -> Result<(), ActError> {
        self.verified.push((pid, who.exe.to_string(), who.created));
        if self.shut.contains(&pid) {
            return Err(ActError::NotSame(format!("pid {pid} is gone or not openable")));
        }
        match &self.procs {
            None => Ok(()),
            Some(m) if m.get(&pid).is_some_and(|(x, c)| x.eq_ignore_ascii_case(who.exe) && *c == who.created) => Ok(()),
            Some(_) => Err(ActError::NotSame(format!("pid {pid} is not {} (exe or creation time differ)", who.exe))),
        }
    }
}

impl Actuator for FakeActuator {
    fn change(&mut self, pid: u32, who: Ident, a: &Action, journal: &mut dyn FnMut(&str) -> Result<(), String>) -> Result<String, ActError> {
        if !matches!(a, Action::PowerPlan(_)) {
            self.verify(pid, who)?;
        }
        if self.fail {
            return Err(ActError::Os("access denied".into()));
        }
        if let Action::Priority(p) = a {
            guard_class(p.class()).map_err(ActError::Os)?;
        }
        let before = self.before.clone().unwrap_or_else(|| format!("before-{}", self.applied.len() + 1));
        journal(&before).map_err(ActError::Journal)?;
        self.applied.push((pid, a.clone()));
        Ok(before)
    }
    fn undo(&mut self, pid: u32, who: Ident, a: &Action, before: &str) -> Result<(), ActError> {
        if !matches!(a, Action::PowerPlan(_)) {
            self.verify(pid, who)?;
        }
        if self.fail_undo {
            return Err(ActError::Os("refused: never opened for write".into()));
        }
        self.undone.push((pid, a.clone(), before.to_string()));
        Ok(())
    }
    fn end(&mut self, pid: u32, who: Ident, journal: &mut dyn FnMut() -> Result<(), String>) -> Result<(), ActError> {
        self.verify(pid, who)?;
        if self.fail {
            return Err(ActError::Os("access denied".into()));
        }
        journal().map_err(ActError::Journal)?;
        self.ended.push(pid);
        Ok(())
    }
    fn still(&self, pid: u32, who: Ident, _since: u64) -> Option<bool> {
        let procs = self.procs.as_ref().filter(|_| !self.shut.contains(&pid))?;
        let same = procs.get(&pid).is_some_and(|(x, c)| x.eq_ignore_ascii_case(who.exe) && (*c == who.created || who.created == 0));
        if same && who.created == 0 { None } else { Some(same) }
    }
}

pub const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

pub fn plan_guid(name: &str) -> Option<&'static str> {
    match name {
        "balanced" => Some(BALANCED),
        "high_performance" => Some(HIGH_PERFORMANCE),
        _ => None,
    }
}

pub fn plan_name(guid: &str) -> Option<&'static str> {
    match guid.to_ascii_lowercase().as_str() {
        BALANCED => Some("balanced"),
        HIGH_PERFORMANCE => Some("high_performance"),
        _ => None,
    }
}

/// `powercfg /getactivescheme` output -> GUID.
pub fn parse_active_scheme(out: &str) -> Option<String> {
    let i = out.find("GUID:")?;
    out[i + 5..].split_whitespace().next().map(|s| s.to_ascii_lowercase())
}

/// Encoded "before" of a restraint: priority class and io priority, then the memory priority when the program had set
/// its own (`restraint_memory`).
pub fn encode_restraint_before(class: u32, io: u32) -> String {
    format!("{class:#x},{io}")
}

pub fn decode_restraint_before(s: &str) -> Option<(u32, u32)> {
    let mut v = s.split(',');
    Some((u32::from_str_radix(v.next()?.trim_start_matches("0x"), 16).ok()?, v.next()?.parse().ok()?))
}
/// The memory priority an undone restraint leaves: the program's own from before, else 5 (normal).
pub fn restraint_memory(before: &str) -> u32 {
    before.split(',').nth(2).and_then(|m| m.parse().ok()).unwrap_or(5)
}

#[cfg(windows)]
pub use win::{empty_memory, not_lowered, RamLimits, WinActuator};
#[cfg(windows)]
pub(crate) use win::WRITE_ACCESS;
#[cfg(test)]
pub(crate) use win::raw_own;

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, DuplicateHandle, HANDLE};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetPriorityClass, OpenProcess, SetPriorityClass, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
        PROCESS_SUSPEND_RESUME, PROCESS_TERMINATE,
    };

    thread_local! {
        /// Write-access handles this thread obtained for another process (tests assert that
        /// shadow mode and target checks never add one). Per thread: tests run in
        /// parallel threads.
        static WRITE_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn write_opens() -> usize {
        WRITE_OPENS.with(|c| c.get())
    }
    pub(crate) const WRITE_ACCESS: u32 = PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SUSPEND_RESUME;

    type NtOne = unsafe extern "system" fn(*mut c_void) -> i32;
    type NtSet = unsafe extern "system" fn(*mut c_void, u32, *const c_void, u32) -> i32;
    type NtQuery = unsafe extern "system" fn(*mut c_void, u32, *mut c_void, u32, *mut u32) -> i32;
    type CpuSetsFn = unsafe extern "system" fn(*mut c_void, *const u32, u32) -> i32;
    type SetInfoFn = unsafe extern "system" fn(*mut c_void, i32, *const c_void, u32) -> i32;

    const PROCESS_IO_PRIORITY: u32 = 33;
    const PROCESS_MEMORY_PRIORITY: i32 = 0;
    const PROCESS_POWER_THROTTLING: i32 = 4;

    unsafe fn sym(dll: &str, name: &[u8]) -> Result<unsafe extern "system" fn() -> isize, String> {
        let w: Vec<u16> = dll.encode_utf16().chain(Some(0)).collect();
        let m = GetModuleHandleW(w.as_ptr());
        if m as isize == 0 {
            return Err(format!("{dll} not loaded"));
        }
        GetProcAddress(m, name.as_ptr()).ok_or_else(|| format!("{} missing", String::from_utf8_lossy(name)))
    }

    #[derive(Default)]
    pub struct WinActuator {
        /// EcoQoS only on hybrid CPUs (plan: full restraint = ... + EcoQoS on hybrid).
        pub hybrid: bool,
        /// The kernel anti-cheat guard: what it refuses is never
        /// opened for write, for a change or its undo. The engine refreshes it every loop.
        pub ac: crate::safety::AcGuard,
        /// The pauses this engine holds by handle (pid, creation time). Dropping one lets its process run.
        pub(crate) paused: std::collections::HashMap<(u32, u64), H>,
        /// Every process, read when the first one asks in a look (`Actuator::new_look`): 12 ms, so not once for each change.
        pub(crate) all: std::cell::OnceCell<Vec<crate::collectors::live::Snap>>,
    }

    pub(crate) struct H(HANDLE);
    impl Drop for H {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    impl H {
        fn p(&self) -> *mut c_void {
            self.0 as *mut c_void
        }
    }

    /// The ONE write-access open. In order:
    /// 1. the expected exe on the built-in protected/anti-cheat list: refused, nothing opened;
    /// 2. one QUERY-only handle; identity (exe + creation time) read ON IT must equal `who`, and
    ///    the real path must pass `ac_guard` (names + anti-cheat install markers) and must not be
    ///    refused by the anti-cheat guard `ac` (safety::AcGuard: a game, a game library exe, a
    ///    known game or a process too new to tell, while a kernel anti-cheat is there);
    /// 3. write rights on that SAME process object: the query handle is duplicated with write
    ///    access. The query handle pins the process, so its pid cannot be reused meanwhile; if the
    ///    OS refuses the duplicate, the pid is opened again WHILE pinned (so it is the same
    ///    process) and the identity is read again on the write handle itself.
    fn open_verified(pid: u32, who: Ident, ac: &crate::safety::AcGuard) -> Result<H, ActError> {
        if let Some(why) = crate::safety::readonly_reason(who.exe, &[]) {
            return Err(ActError::Os(format!("{why}: not opened for write")));
        }
        if who.created == 0 {
            return Err(ActError::NotSame(format!("pid {pid}: no creation time recorded, identity cannot be verified: not opened for write")));
        }
        let q = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if q as isize == 0 {
            return Err(ActError::NotSame(format!("pid {pid} is gone or not openable")));
        }
        let q = H(q);
        let (path, created) = unsafe { crate::collectors::live::handle_identity(q.0) }.ok_or_else(|| ActError::NotSame(format!("pid {pid}: identity unreadable")))?;
        let exe = crate::collectors::live::exe_name(&path);
        if created != who.created || !exe.eq_ignore_ascii_case(who.exe) {
            return Err(ActError::NotSame(format!("pid {pid} is now {exe}, not {} (exe or creation time differ)", who.exe)));
        }
        if let Some(why) = crate::safety::ac_guard_now(&path) {
            return Err(ActError::Os(why));
        }
        if let Some(why) = ac.refuse(pid, &path, created, crate::util::now_secs()) {
            return Err(ActError::Os(why));
        }
        let mut w: HANDLE = std::ptr::null_mut();
        let me = unsafe { GetCurrentProcess() };
        let dup = unsafe { DuplicateHandle(me, q.0, me, &mut w, WRITE_ACCESS, 0, 0) } != 0 && w as isize != 0;
        if !dup {
            w = unsafe { OpenProcess(WRITE_ACCESS, 0, pid) };
            if w as isize == 0 {
                return Err(ActError::Os(format!("cannot open pid {pid} for set-information (protected or refused)")));
            }
        }
        WRITE_OPENS.with(|c| c.set(c.get() + 1));
        let w = H(w);
        match unsafe { crate::collectors::live::handle_identity(w.0) } {
            Some((p, c)) if c == created && p.eq_ignore_ascii_case(&path) => Ok(w),
            _ => Err(ActError::NotSame(format!("pid {pid}: the write handle is not {} (closed unused)", who.exe))),
        }
    }

    /// A process state change object (Windows 11): a pause made through it lasts as long as the object, so
    /// Windows ends it when this process is gone, killed ones included. It counts like any other suspend, so
    /// another program's own suspend of the same process stays its own. None: an older Windows, where
    /// NtSuspendProcess is used and the next engine start undoes what a crash left (engine::startup_replay).
    fn state_change(h: &H) -> Option<H> {
        type Create = unsafe extern "system" fn(*mut HANDLE, u32, *const c_void, *mut c_void, u64) -> i32;
        const ALL_ACCESS: u32 = 0x001F_0001;
        unsafe {
            let f: Create = std::mem::transmute(sym("ntdll.dll", b"NtCreateProcessStateChange\0").ok()?);
            let mut s: HANDLE = std::ptr::null_mut();
            (f(&mut s, ALL_ACCESS, std::ptr::null(), h.p(), 0) >= 0).then_some(H(s))
        }
    }
    fn pause_through(state: &H, h: &H) -> Result<(), String> {
        type Change = unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *const c_void, usize, u64) -> i32;
        unsafe {
            let f: Change = std::mem::transmute(sym("ntdll.dll", b"NtChangeProcessState\0")?);
            let s = f(state.p(), h.p(), 0, std::ptr::null(), 0, 0);
            if s < 0 {
                return Err(format!("NtChangeProcessState failed {s:#x}"));
            }
        }
        Ok(())
    }

    fn set_class(h: &H, c: u32) -> Result<(), String> {
        let c = guard_class(c)?;
        if unsafe { SetPriorityClass(h.0, c) } == 0 {
            return Err("SetPriorityClass failed".into());
        }
        Ok(())
    }

    fn get_class(h: &H) -> u32 {
        unsafe { GetPriorityClass(h.0) }
    }

    /// The efficiency mode (`eco_of`); what else a program chose about its power stays.
    fn set_eco(h: &H, v: u32) -> Result<(), String> {
        let (set, on) = crate::collectors::live::throttling(h.0).unwrap_or_default();
        set_info(h, PROCESS_POWER_THROTTLING, &[1, set & !1 | v & 1, on & !1 | v >> 1])
    }

    fn get_io(h: &H) -> Result<u32, String> {
        unsafe {
            let f: NtQuery = std::mem::transmute(sym("ntdll.dll", b"NtQueryInformationProcess\0")?);
            let mut v = 0u32;
            let mut ret = 0u32;
            let s = f(h.p(), PROCESS_IO_PRIORITY, &mut v as *mut u32 as *mut c_void, 4, &mut ret);
            if s < 0 {
                return Err(format!("query io priority failed {s:#x}"));
            }
            Ok(v)
        }
    }

    fn set_io(h: &H, v: u32) -> Result<(), String> {
        if v > 2 {
            return Err("io priority above normal is not allowed".into());
        }
        unsafe {
            let f: NtSet = std::mem::transmute(sym("ntdll.dll", b"NtSetInformationProcess\0")?);
            let s = f(h.p(), PROCESS_IO_PRIORITY, &v as *const u32 as *const c_void, 4);
            if s < 0 {
                return Err(format!("set io priority failed {s:#x}"));
            }
        }
        Ok(())
    }

    /// The process's default CPU sets ("" when it has none, i.e. all cores).
    fn get_cpusets(h: &H) -> Result<Vec<u32>, String> {
        type GetCpuSetsFn = unsafe extern "system" fn(*mut c_void, *mut u32, u32, *mut u32) -> i32;
        unsafe {
            let f: GetCpuSetsFn = std::mem::transmute(sym("kernel32.dll", b"GetProcessDefaultCpuSets\0")?);
            let mut buf = vec![0u32; 64];
            loop {
                let mut need = 0u32;
                if f(h.p(), buf.as_mut_ptr(), buf.len() as u32, &mut need) != 0 {
                    buf.truncate(need as usize);
                    return Ok(buf);
                }
                if need as usize <= buf.len() {
                    return Err("GetProcessDefaultCpuSets failed".into());
                }
                buf.resize(need as usize, 0);
            }
        }
    }

    /// Every CPU set id of the machine (tests pick real ids from it).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn system_cpuset_ids() -> Vec<u32> {
        type SysCpuSetFn = unsafe extern "system" fn(*mut u8, u32, *mut u32, *mut c_void, u32) -> i32;
        unsafe {
            let Ok(p) = sym("kernel32.dll", b"GetSystemCpuSetInformation\0") else { return vec![] };
            let f: SysCpuSetFn = std::mem::transmute(p);
            let mut len = 0u32;
            f(std::ptr::null_mut(), 0, &mut len, std::ptr::null_mut(), 0);
            if len == 0 {
                return vec![];
            }
            let mut buf = vec![0u8; len as usize];
            if f(buf.as_mut_ptr(), len, &mut len, std::ptr::null_mut(), 0) == 0 {
                return vec![];
            }
            let rd = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
            let (mut ids, mut off) = (vec![], 0usize);
            while off + 12 <= len as usize {
                let size = rd(off) as usize;
                if rd(off + 4) == 0 {
                    ids.push(rd(off + 8));
                }
                if size == 0 {
                    break;
                }
                off += size;
            }
            ids
        }
    }

    /// The ONE reader of the "before" value: `apply` and `Actuator::before` both call it, so the
    /// value journaled before a change is the value `apply` would have returned. Exhaustive on
    /// purpose: a new Action variant cannot compile without its undo value.
    fn read_before(h: &H, a: &Action, hybrid: bool) -> Result<String, String> {
        Ok(match a {
            Action::Priority(_) => format!("{:#x}", get_class(h)),
            Action::IoPriority(_) => get_io(h)?.to_string(),
            Action::CpuSets(_) => encode_cpusets(&get_cpusets(h)?),
            Action::Restrain(_) => {
                let (class, io) = (get_class(h), get_io(h).unwrap_or(2));
                // 5 is normal; a calmed app's is from us, and a job's together with the other two of its values (Task
                // Scheduler starts its programs at low memory priority too, those keep it)
                let memory = match crate::collectors::live::memory_priority(h.0) {
                    crate::pressure::CALM_MEMORY => 5,
                    crate::jobs::LOW_MEMORY if (class, io) == (0x40, 0) => 5,
                    m => m,
                };
                // (on over a slowed one it is ours, and noted: it is what the change below this one left)
                let eco = if hybrid { crate::collectors::live::throttling(h.0).map_or(0, eco_of) } else { 0 };
                Own { class, io, memory, eco }.encode()
            }
            // how it is paused (PAUSED_BY_HANDLE), "" = the older way; resume needs no value
            Action::Suspend => state_change(h).map(|_| PAUSED_BY_HANDLE).unwrap_or_default().into(),
            Action::PowerPlan(_) => return Err("power plan has no process handle".into()),
            Action::End | Action::Report => return Err("not a change".into()),
        })
    }

    fn set_info(h: &H, class: i32, data: &[u32]) -> Result<(), String> {
        unsafe {
            let f: SetInfoFn = std::mem::transmute(sym("kernel32.dll", b"SetProcessInformation\0")?);
            if f(h.p(), class, data.as_ptr() as *const c_void, (data.len() * 4) as u32) == 0 {
                return Err("SetProcessInformation failed".into());
            }
        }
        Ok(())
    }

    fn set_cpusets(h: &H, ids: &[u32]) -> Result<(), String> {
        unsafe {
            let f: CpuSetsFn = std::mem::transmute(sym("kernel32.dll", b"SetProcessDefaultCpuSets\0")?);
            let p = if ids.is_empty() { std::ptr::null() } else { ids.as_ptr() };
            if f(h.p(), p, ids.len() as u32) == 0 {
                return Err("SetProcessDefaultCpuSets failed".into());
            }
        }
        Ok(())
    }

    /// Paceline's own process at normal CPU, disk and memory priority again when something lowered it: a job that
    /// started it, or governor2. Every journal row is synced before its change, and at very low disk priority one such
    /// write can take seconds beside a build, so a pause or a put-back came that late. True: it was low.
    pub fn not_lowered(own_pid: u32) -> bool {
        let Some((class, io, _)) = crate::collectors::live::priorities(own_pid) else { return false };
        if class != 0x40 && class != 0x4000 && io >= 2 {
            return false;
        }
        let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION, 0, own_pid) };
        if h as isize == 0 {
            return false;
        }
        let h = H(h);
        if class == 0x40 || class == 0x4000 {
            let _ = set_class(&h, 0x20);
        }
        let _ = set_io(&h, 2);
        let _ = set_info(&h, PROCESS_MEMORY_PRIORITY, &[5]);
        true
    }
    /// Test only: a program that sets its own memory priority.
    #[cfg(test)]
    pub(crate) fn raw_memory_priority(pid: u32, v: u32) -> Result<(), String> {
        let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION, 0, pid) };
        if h as isize == 0 {
            return Err("open failed".into());
        }
        set_info(&H(h), PROCESS_MEMORY_PRIORITY, &[v])
    }
    /// Test only: a program that sets its own CPU, disk and memory priority and efficiency mode.
    #[cfg(test)]
    pub(crate) fn raw_own(pid: u32, o: super::Own) {
        let h = unsafe { OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        assert!(h as isize != 0, "open failed");
        let h = H(h);
        set_class(&h, o.class).and(set_io(&h, o.io)).and(set_info(&h, PROCESS_MEMORY_PRIORITY, &[o.memory])).and(set_info(&h, PROCESS_POWER_THROTTLING, &[1, 4 | o.eco & 1, 4 | o.eco >> 1])).unwrap();
    }
    /// Test only: suspend/resume a pid with no name check, as an OLDER binary (whose built-in
    /// list lacked the name) would have done. Production writes always go through `open`.
    #[cfg(test)]
    pub(crate) fn raw_suspend_resume(pid: u32, suspend: bool) -> Result<(), String> {
        let h = unsafe { OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid) };
        if h as isize == 0 {
            return Err("open failed".into());
        }
        let h = H(h);
        nt_one(&h, if suspend { b"NtSuspendProcess\0" } else { b"NtResumeProcess\0" })
    }
    fn nt_one(h: &H, name: &[u8]) -> Result<(), String> {
        unsafe {
            let f: NtOne = std::mem::transmute(sym("ntdll.dll", name)?);
            let s = f(h.p());
            if s < 0 {
                return Err(format!("{} failed {s:#x}", String::from_utf8_lossy(name)));
            }
        }
        Ok(())
    }

    /// The power plan through Windows' own calls: powercfg.exe, started twice per switch, is read from the disk on the
    /// sampling thread (21 of 176 gaps in the samples of 21 to 23 Dec 2026 had a power plan row, the longest 35 s).
    fn active_plan() -> Result<String, String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::System::Power::PowerGetActiveScheme;
        unsafe {
            let mut g: *mut windows_sys::core::GUID = std::ptr::null_mut();
            let e = PowerGetActiveScheme(std::ptr::null_mut(), &mut g);
            if e != 0 || g.is_null() {
                return Err(format!("no active scheme ({e})"));
            }
            let v = *g;
            LocalFree(g as _);
            let d = v.data4;
            Ok(format!("{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}", v.data1, v.data2, v.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]))
        }
    }
    fn set_plan(guid: &str) -> Result<(), String> {
        let h: String = guid.trim().chars().filter(|c| *c != '-').collect();
        let n = u128::from_str_radix(&h, 16).ok().filter(|_| h.len() == 32).ok_or_else(|| format!("'{guid}' is no power plan"))?;
        let e = unsafe { windows_sys::Win32::System::Power::PowerSetActiveScheme(std::ptr::null_mut(), &windows_sys::core::GUID::from_u128(n)) };
        if e == 0 { Ok(()) } else { Err(format!("the power plan was not switched ({e})")) }
    }

    /// The limits of a program's memory in RAM as Windows had them: least, most, flags.
    pub type RamLimits = (usize, usize, u32);
    /// Takes a paused program's pages out of RAM; Windows reads them back when it runs again. Its bytes in RAM (before, after),
    /// and whether there is more: of one much larger than `part` bytes only that much goes at once. For that Windows is told
    /// a soft limit below what the program holds: it takes the rest out at once and binds nothing later, the program grows
    /// past it. Never a hard one: that would stay for good if the engine died just then. `was` keeps its own limits from the
    /// first part; the last part puts them back (sooner would take all of it out).
    pub fn empty_memory(pid: u32, who: Ident, ac: &crate::safety::AcGuard, part: u64, was: &mut Option<RamLimits>) -> Result<(u64, u64, bool), ActError> {
        use windows_sys::Win32::System::ProcessStatus::{K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Memory::{GetProcessWorkingSetSizeEx, SetProcessWorkingSetSizeEx, QUOTA_LIMITS_HARDWS_MAX_DISABLE, QUOTA_LIMITS_HARDWS_MAX_ENABLE, QUOTA_LIMITS_HARDWS_MIN_DISABLE, QUOTA_LIMITS_HARDWS_MIN_ENABLE};
        const SOFT: u32 = QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE;
        use windows_sys::Win32::System::Threading::PROCESS_SET_QUOTA;
        // the verified handle pins the process, so the pid opened again below is the same one
        let _pin = open_verified(pid, who, ac)?;
        let h = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h as isize == 0 {
            return Err(ActError::Os(format!("cannot open pid {pid} to empty its memory")));
        }
        let h = H(h);
        let held = || unsafe {
            let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            (K32GetProcessMemoryInfo(h.0, &mut m, m.cb) != 0).then_some(m.WorkingSetSize as u64).ok_or_else(|| ActError::Os(format!("the memory of pid {pid} cannot be read")))
        };
        let refused = || ActError::Os(format!("Windows did not empty the memory of pid {pid}"));
        let before = held()?;
        if before > part + part / 2 {
            let mut l: RamLimits = (0, 0, 0);
            // (one that has a hard limit of its own keeps it and is left alone)
            if unsafe { GetProcessWorkingSetSizeEx(h.0, &mut l.0, &mut l.1, &mut l.2) } == 0 || l.2 & (QUOTA_LIMITS_HARDWS_MAX_ENABLE | QUOTA_LIMITS_HARDWS_MIN_ENABLE) != 0 {
                return Err(refused());
            }
            let l = *was.get_or_insert(l);
            if unsafe { SetProcessWorkingSetSizeEx(h.0, l.0, (before - part) as usize, SOFT) } == 0 {
                return Err(refused());
            }
            return Ok((before, held()?, true));
        }
        if unsafe { K32EmptyWorkingSet(h.0) } == 0 {
            return Err(refused());
        }
        let after = held()?;
        if let Some(l) = was.take() {
            unsafe { SetProcessWorkingSetSizeEx(h.0, l.0, l.1, SOFT) };
        }
        Ok((before, after, false))
    }

    impl WinActuator {
        fn all(&self) -> &[crate::collectors::live::Snap] {
            self.all.get_or_init(crate::collectors::live::snapshot)
        }
        fn apply_on(&self, h: &H, a: &Action) -> Result<(), String> {
            let low = lowers(a);
            for w in writes(a, self.hybrid) {
                match w {
                    // (one that runs lower by itself is not raised by a restraint)
                    Write::Class(c) if low && rank(get_class(h)) <= rank(c) => {}
                    Write::Class(c) => set_class(h, c)?,
                    Write::Io(v) if low => {
                        if get_io(h).is_ok_and(|now| now > v) {
                            let _ = set_io(h, v);
                        }
                    }
                    Write::Io(v) => set_io(h, v)?,
                    Write::Memory(m) => {
                        if crate::collectors::live::memory_priority(h.0) > m {
                            let _ = set_info(h, PROCESS_MEMORY_PRIORITY, &[m]);
                        }
                    }
                    Write::Eco => drop(set_eco(h, ECO_ON)),
                    Write::Cores(ids) => set_cpusets(h, &ids)?,
                    Write::Pause => nt_one(h, b"NtSuspendProcess\0")?,
                    Write::Plan(_) => return Err("power plan has no process handle".into()),
                }
            }
            if matches!(a, Action::End | Action::Report) { Err("not a change".into()) } else { Ok(()) }
        }
        /// Forgets the pauses of processes that have exited.
        pub fn forget_exited(&mut self) {
            self.paused.retain(|(pid, created), _| crate::collectors::live::liveness(*pid).is_none_or(|c| c == *created));
        }

        fn undo_on(&self, h: &H, a: &Action, before: &str) -> Result<(), String> {
            let own = if lowers(a) { Some(Own::decode(before).ok_or("bad before")?) } else { None };
            for w in writes(a, self.hybrid) {
                match (w, own) {
                    (Write::Class(_), Some(o)) => set_class(h, o.class)?,
                    (Write::Class(_), None) => set_class(h, u32::from_str_radix(before.trim_start_matches("0x"), 16).map_err(|e| e.to_string())?)?,
                    // (below, for every restraint)
                    (Write::Io(_), Some(_)) => {}
                    (Write::Io(_), None) => set_io(h, before.parse().map_err(|_| "bad before")?)?,
                    (Write::Memory(_), o) => drop(set_info(h, PROCESS_MEMORY_PRIORITY, &[o.map_or(5, |o| o.memory)])),
                    // (one that is off by now was turned off by the program, or never ours)
                    (Write::Eco, o) => {
                        if crate::collectors::live::throttling(h.0).is_none_or(|v| eco_of(v) == ECO_ON) {
                            let _ = set_eco(h, o.map_or(0, |o| o.eco));
                        }
                    }
                    // restore the CPU sets the process had ("" = none = all cores)
                    (Write::Cores(_), _) => set_cpusets(h, &decode_cpusets(before)?)?,
                    (Write::Pause, _) => nt_one(h, b"NtResumeProcess\0")?,
                    (Write::Plan(_), _) => {}
                }
            }
            // (a row of 0.4.0 lowered it with every restraint)
            if let Some(o) = own {
                let _ = set_io(h, o.io);
            }
            Ok(())
        }

        /// Test only: the current "before" value of a pid, read through a verified handle.
        #[cfg(test)]
        pub(crate) fn state(&self, pid: u32, a: &Action) -> Result<String, String> {
            let (exe, created) = crate::collectors::live::identity(pid).ok_or("gone")?;
            let h = open_verified(pid, Ident { exe: &exe, created }, &self.ac).map_err(|e| e.to_string())?;
            read_before(&h, a, self.hybrid)
        }
    }

    impl Actuator for WinActuator {
        fn still(&self, pid: u32, who: Ident, since: u64) -> Option<bool> {
            use crate::collectors::live;
            let (born, exe) = match live::liveness(pid) {
                Some(0) => return Some(false),
                Some(t) => (t, live::identity(pid).map(|x| x.0)),
                // it may not be opened (after a restart of the PC the pid is often a service's): the list of all processes
                // tells when it started without that
                None => {
                    let all = self.all();
                    match all.iter().find(|p| p.pid == pid) {
                        Some(p) => (p.created, Some(p.exe.clone())),
                        None => return (!all.is_empty()).then_some(false),
                    }
                }
            };
            if born == 0 {
                return None;
            }
            if who.created != 0 {
                return Some(born == who.created);
            }
            // no creation time on record: another program, or one that started after the change (a minute for a clock that
            // was set), is another process; the same name proves nothing
            let other = crate::safety::filetime_secs(born) > since + 60 || exe.is_some_and(|x| !x.eq_ignore_ascii_case(who.exe));
            other.then_some(false)
        }
        fn paused(&self, pid: u32) -> Option<bool> {
            self.all().iter().find(|p| p.pid == pid).map(|p| p.asleep)
        }
        fn hybrid(&self) -> bool {
            self.hybrid
        }
        fn eco(&self, pid: u32) -> Option<u32> {
            crate::collectors::live::eco(pid)
        }
        fn new_look(&mut self) {
            self.all.take();
        }
        fn change(&mut self, pid: u32, who: Ident, a: &Action, journal: &mut dyn FnMut(&str) -> Result<(), String>) -> Result<String, ActError> {
            if let Action::PowerPlan(p) = a {
                let guid = plan_guid(p).ok_or_else(|| ActError::Os("unknown plan".into()))?;
                let before = active_plan().map_err(ActError::Os)?;
                journal(&before).map_err(ActError::Journal)?;
                set_plan(guid).map_err(ActError::Os)?;
                return Ok(before);
            }
            // one handle: identity verified on it, the before read on it, the change written through it
            let h = open_verified(pid, who, &self.ac)?;
            if let Some(state) = matches!(a, Action::Suspend).then(|| state_change(&h)).flatten() {
                journal(PAUSED_BY_HANDLE).map_err(ActError::Journal)?;
                pause_through(&state, &h).map_err(ActError::Os)?;
                self.paused.insert((pid, who.created), state);
                return Ok(PAUSED_BY_HANDLE.into());
            }
            let before = read_before(&h, a, self.hybrid).map_err(ActError::Os)?;
            journal(&before).map_err(ActError::Journal)?;
            self.apply_on(&h, a).map_err(ActError::Os)?;
            Ok(before)
        }

        fn undo(&mut self, pid: u32, who: Ident, a: &Action, before: &str) -> Result<(), ActError> {
            if let Action::PowerPlan(_) = a {
                set_plan(before).map_err(ActError::Os)?;
                return Ok(());
            }
            if matches!(a, Action::Suspend) && before == PAUSED_BY_HANDLE {
                // ours: closing the object lets it run; a former engine's: Windows did that when that engine ended
                drop(self.paused.remove(&(pid, who.created)));
                return match crate::collectors::live::identity(pid) {
                    Some((exe, c)) if c == who.created && exe.eq_ignore_ascii_case(who.exe) => Ok(()),
                    _ => Err(ActError::NotSame(format!("pid {pid} is gone"))),
                };
            }
            let h = open_verified(pid, who, &self.ac)?;
            self.undo_on(&h, a, before).map_err(ActError::Os)
        }

        fn end(&mut self, pid: u32, who: Ident, journal: &mut dyn FnMut() -> Result<(), String>) -> Result<(), ActError> {
            // the verified handle pins the process, so the pid opened again below is the same one
            let pin = open_verified(pid, who, &self.ac)?;
            let h = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
            if h as isize == 0 {
                return Err(ActError::Os(format!("cannot open pid {pid} to end it")));
            }
            let h = H(h);
            journal().map_err(ActError::Journal)?;
            let ok = unsafe { TerminateProcess(h.0, 1) } != 0;
            drop(pin);
            if ok { Ok(()) } else { Err(ActError::Os("TerminateProcess failed".into())) }
        }
    }
}
/// CPU set ids as the journal's "before" text: decimal ids joined by ",", "" = no default sets.
pub fn encode_cpusets(ids: &[u32]) -> String {
    ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")
}

pub fn decode_cpusets(s: &str) -> Result<Vec<u32>, String> {
    if s.trim().is_empty() {
        return Ok(vec![]);
    }
    s.split(',').map(|x| x.trim().parse::<u32>().map_err(|_| format!("bad cpu set before '{s}'"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpuset_before_roundtrip() {
        assert_eq!(encode_cpusets(&[]), "");
        assert_eq!(decode_cpusets("").unwrap(), Vec::<u32>::new());
        assert_eq!(decode_cpusets(&encode_cpusets(&[256, 258])).unwrap(), vec![256, 258]);
        assert!(decode_cpusets("x").is_err());
    }

    /// for every process Action, on a process whose state is already non-default,
    /// before() equals apply()'s returned before, and undo with it restores that state.
    #[cfg(windows)]
    #[test]
    fn before_equals_apply_and_undo_restores_every_variant() {
        use crate::safety::{IoPriority, Priority};
        struct Kill(std::process::Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let ids = win::system_cpuset_ids();
        assert!(!ids.is_empty(), "no system cpu sets");
        let child = crate::util::hidden("ping.exe")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn ping");
        let k = Kill(child);
        let pid = k.0.id();
        let mut w = WinActuator::default();
        let (exe, created) = crate::collectors::live::identity(pid).expect("identity");
        let who = Ident { exe: &exe, created };
        let (first, last) = (ids[0], *ids.last().unwrap());
        let cases: Vec<(Action, Action)> = vec![
            (Action::CpuSets(vec![first]), Action::CpuSets(vec![last])),
            (Action::Priority(Priority::BelowNormal), Action::Priority(Priority::AboveNormal)),
            (Action::IoPriority(IoPriority::Low), Action::IoPriority(IoPriority::Normal)),
            (Action::Priority(Priority::AboveNormal), Action::Restrain(Restraint::Light)),
            (Action::Priority(Priority::AboveNormal), Action::Restrain(Restraint::Calm)),
            (Action::Priority(Priority::Normal), Action::Suspend),
        ];
        // A Paceline (or governor2) that runs on the test machine may take this child for one of its jobs and lower it
        // between any two calls: CPU, disk and memory priority at once, and it lowers it again when it is raised. So every
        // attempt starts from values this test has just set, all of them, and the comparisons need one attempt nobody
        // interfered with, over up to 6 s. journaled == returned is one read and is checked strictly every time.
        let fresh = |w: &mut WinActuator| {
            for a in [Action::Priority(Priority::Normal), Action::IoPriority(IoPriority::Normal)] {
                w.change(pid, who, &a, &mut |_| Ok(())).unwrap_or_else(|e| panic!("reset {a:?}: {e}"));
            }
            win::raw_memory_priority(pid, 5).unwrap();
        };
        const TRIES: u64 = 40;
        let pause = |n: u64| std::thread::sleep(std::time::Duration::from_millis(if n < 5 { 0 } else { 170 }));
        for (setup, act) in &cases {
            let mut last = String::new();
            for attempt in 0..TRIES {
                pause(attempt);
                fresh(&mut w);
                w.change(pid, who, setup, &mut |_| Ok(())).unwrap_or_else(|e| panic!("setup {setup:?}: {e}"));
                let b = w.state(pid, act).unwrap_or_else(|e| panic!("before {act:?}: {e}"));
                let mut journaled = String::new();
                let r = w.change(pid, who, act, &mut |x| {
                    journaled = x.to_string();
                    Ok(())
                });
                let r = r.unwrap_or_else(|e| panic!("change {act:?}: {e}"));
                assert_eq!(journaled, r, "{act:?}: the journaled before is not the returned before");
                w.undo(pid, who, act, &r).unwrap_or_else(|e| panic!("undo {act:?}: {e}"));
                let after = w.state(pid, act).unwrap();
                if b == r && after == r {
                    if let Action::CpuSets(_) = act {
                        assert_eq!(b, first.to_string(), "the existing CPU set is the undo value, not empty");
                    }
                    last.clear();
                    break;
                }
                last = format!("{act:?} attempt {attempt}: state before {b}, returned before {r}, state after undo {after}");
            }
            assert!(last.is_empty(), "before, apply and undo disagree: {last}");
        }
        // a slowed app keeps its disk priority, and has all of its own back after
        for (level, memory) in [(Restraint::Light, 5), (Restraint::Calm, crate::pressure::CALM_MEMORY)] {
            let act = Action::Restrain(level);
            let ok = (0..TRIES).any(|n| {
                pause(n);
                fresh(&mut w);
                w.change(pid, who, &Action::IoPriority(IoPriority::Normal), &mut |_| Ok(())).unwrap();
                w.change(pid, who, &Action::Priority(Priority::Normal), &mut |_| Ok(())).unwrap();
                let b = w.change(pid, who, &act, &mut |_| Ok(())).unwrap();
                let slowed = crate::collectors::live::priorities(pid);
                // slowed twice (it inherited it): our memory priority is not taken for its own
                let again = w.change(pid, who, &act, &mut |_| Ok(())).unwrap();
                w.undo(pid, who, &act, &b).unwrap();
                slowed == Some((0x4000, 2, memory)) && restraint_memory(&again) == 5 && crate::collectors::live::priorities(pid) == Some((0x20, 2, 5))
            });
            assert!(ok, "{level:?}: {:?}", crate::collectors::live::priorities(pid));
        }
        // what Task Scheduler starts runs low by itself: slowing raises nothing, and it has its own values back after
        for class in [Priority::BelowNormal, Priority::Idle] {
            let own = (class.class(), 1, 2);
            let calm = Action::Restrain(Restraint::Calm);
            let ok = (0..TRIES).any(|n| {
                pause(n);
                fresh(&mut w);
                w.change(pid, who, &Action::Priority(class), &mut |_| Ok(())).unwrap();
                w.change(pid, who, &Action::IoPriority(IoPriority::Low), &mut |_| Ok(())).unwrap();
                win::raw_memory_priority(pid, 2).unwrap();
                let b = w.change(pid, who, &calm, &mut |_| Ok(())).unwrap();
                let slowed = crate::collectors::live::priorities(pid);
                w.undo(pid, who, &calm, &b).unwrap();
                slowed == Some(own) && crate::collectors::live::priorities(pid) == Some(own)
            });
            assert!(ok, "{class:?} {:?}", crate::collectors::live::priorities(pid));
        }
        w.change(pid, who, &Action::IoPriority(IoPriority::Normal), &mut |_| Ok(())).unwrap();
        w.change(pid, who, &Action::Priority(Priority::Normal), &mut |_| Ok(())).unwrap();
        // the memory priority a program set itself comes back after a full restraint, else normal
        let mem = || crate::collectors::live::priorities(pid).unwrap().2;
        let full = Action::Restrain(Restraint::Full);
        for own in [3, 5] {
            let ok = (0..TRIES).any(|n| {
                pause(n);
                fresh(&mut w);
                win::raw_memory_priority(pid, own).unwrap();
                let b = w.change(pid, who, &full, &mut |_| Ok(())).unwrap();
                let low = mem();
                w.undo(pid, who, &full, &b).unwrap();
                (low, mem(), restraint_memory(&b)) == (crate::jobs::LOW_MEMORY, own, own) && decode_restraint_before(&b).is_some()
            });
            assert!(ok, "memory priority {own} is not restored");
        }
        // the engine's own way back to normal; a higher class stays (here on the test's child, as if it were the engine)
        for (class, want) in [(Priority::Idle, 0x20), (Priority::BelowNormal, 0x20), (Priority::AboveNormal, 0x8000)] {
            let ok = (0..TRIES).any(|n| {
                pause(n);
                fresh(&mut w);
                w.change(pid, who, &Action::Restrain(Restraint::Full), &mut |_| Ok(())).unwrap();
                w.change(pid, who, &Action::Priority(class), &mut |_| Ok(())).unwrap();
                not_lowered(pid) && crate::collectors::live::priorities(pid) == Some((want, 2, 5)) && !not_lowered(pid)
            });
            assert!(ok, "{class:?} is not put right");
        }
        // a journal write that fails writes nothing
        let ok = (0..TRIES).any(|n| {
            pause(n);
            fresh(&mut w);
            let before = w.state(pid, &Action::Priority(Priority::High)).unwrap();
            let r = w.change(pid, who, &Action::Priority(Priority::High), &mut |_| Err("disk full".into()));
            assert_eq!(r, Err(ActError::Journal("disk full".into())));
            let after = w.state(pid, &Action::Priority(Priority::High)).unwrap();
            assert_ne!(after, "0x80", "it was written");
            before == "0x20" && after == before
        });
        assert!(ok, "a change that was not journaled changed something");
    }

    /// A pause made by handle holds, stays apart from another program's suspend, ends when the engine's side of
    /// it is gone (here: the actuator dropped, as Windows does for a killed process), and a later engine's undo
    /// of its row writes nothing. Then: a shell is ended through a verified handle, its row first.
    #[cfg(windows)]
    #[test]
    fn a_pause_ends_with_the_engine_that_made_it() {
        use crate::collectors::live::{identity, usage};
        let mut child = crate::util::hidden("cmd.exe").args(["/d", "/c", "for /L %i in (1,1,2000000000) do @rem"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().expect("spawn");
        let pid = child.id();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let (exe, created) = identity(pid).unwrap();
        let who = Ident { exe: &exe, created };
        let runs = || {
            let a = usage(pid).unwrap().cpu_100ns;
            std::thread::sleep(std::time::Duration::from_millis(500));
            usage(pid).unwrap().cpu_100ns > a
        };
        let mut said = vec![runs()];
        let mut w = WinActuator::default();
        let before = w.change(pid, who, &Action::Suspend, &mut |_| Ok(())).unwrap();
        said.push(runs());
        w.undo(pid, who, &Action::Suspend, &before).unwrap();
        said.push(runs());
        w.change(pid, who, &Action::Suspend, &mut |_| Ok(())).unwrap();
        win::raw_suspend_resume(pid, true).unwrap(); // governor2 pauses it too
        drop(w); // the engine is gone
        said.push(runs());
        let mut next = WinActuator::default();
        let late = next.undo(pid, who, &Action::Suspend, &before); // the next engine closes the row
        said.push(runs());
        win::raw_suspend_resume(pid, false).unwrap(); // governor2 lets go
        said.push(runs());
        let mut rows = 0;
        let ended = next.end(pid, Ident { exe: &exe, created: created + 1 }, &mut || { rows += 1; Ok(()) });
        let alive = child.try_wait().unwrap().is_none();
        let done = next.end(pid, who, &mut || { rows += 1; Ok(()) });
        let _ = child.wait();
        assert_eq!(before, PAUSED_BY_HANDLE, "this Windows has process state change objects");
        assert_eq!(said, vec![true, false, true, false, false, true]);
        assert!(late.is_ok(), "{late:?}");
        assert!(matches!(ended, Err(ActError::NotSame(_))) && alive, "another process of that pid is never ended");
        assert_eq!((done, rows), (Ok(()), 1));
    }

    /// The memory of a paused program is taken out of RAM through a verified handle: never that of another process with its
    /// pid, nor of one on the protected list. It still runs afterwards. And a launcher that wakes its children during a hold
    /// does not undo the pause.
    #[cfg(windows)]
    #[test]
    fn a_paused_program_leaves_memory_and_no_other_program_wakes_it() {
        use crate::collectors::live::{identity, is_console, snapshot, usage};
        let mut child = crate::util::hidden("cmd.exe").args(["/d", "/c", "for /L %i in (1,1,2000000000) do @rem"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().expect("spawn");
        let pid = child.id();
        std::thread::sleep(std::time::Duration::from_millis(400));
        let (exe, created) = identity(pid).unwrap();
        let who = Ident { exe: &exe, created };
        // (it used CPU time, it is seen asleep)
        let look = || {
            let a = usage(pid).unwrap().cpu_100ns;
            std::thread::sleep(std::time::Duration::from_millis(500));
            (usage(pid).unwrap().cpu_100ns > a, snapshot().iter().find(|s| s.pid == pid).unwrap().asleep)
        };
        let mut said = vec![look()];
        let mut w = WinActuator::default();
        let ac = crate::safety::AcGuard::default();
        let before = w.change(pid, who, &Action::Suspend, &mut |_| Ok(())).unwrap();
        said.push(look());
        let whole = |who: Ident| empty_memory(pid, who, &ac, 1 << 30, &mut None);
        let (other, protected) = (whole(Ident { created: created + 1, ..who }), whole(Ident { exe: "lsass.exe", ..who }));
        let held = usage(pid).unwrap().working_set;
        let freed = whole(who);
        let after = usage(pid).unwrap().working_set;
        for _ in 0..3 {
            win::raw_suspend_resume(pid, false).unwrap();
        }
        said.push(look());
        w.undo(pid, who, &Action::Suspend, &before).unwrap();
        said.push(look());
        let cui = is_console(pid);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(before, PAUSED_BY_HANDLE, "this Windows has process state change objects");
        assert_eq!(said, [(true, false), (false, true), (false, true), (true, false)], "it runs, is paused, stays so, goes on");
        assert!(matches!(other, Err(ActError::NotSame(_))) && matches!(protected, Err(ActError::Os(_))), "{other:?} {protected:?}");
        let (b, a, more) = freed.unwrap();
        assert!(!more && b == held && a < b / 4 && after < held / 4, "{b} {a} {held} {after}");
        assert!(matches!(whole(who), Err(ActError::NotSame(_))), "gone");
        assert!(cui);
    }
    /// A paused program of 400 MB leaves RAM in parts of 100 MB, never all of it at once, and has its own limits afterwards.
    #[cfg(windows)]
    #[test]
    fn a_large_program_leaves_memory_in_parts() {
        use crate::collectors::live::{identity, usage};
        use windows_sys::Win32::System::Memory::GetProcessWorkingSetSizeEx;
        const MB: u64 = 1 << 20;
        let mut child = crate::util::hidden("powershell.exe")
            .args(["-NoProfile", "-Command", "$b = New-Object byte[] 400MB; for ($i = 0; $i -lt $b.Length; $i += 1MB) { [Array]::Copy([byte[]](,7 * 1MB), 0, $b, $i, 1MB) }; Start-Sleep 60"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn");
        let pid = child.id();
        let limits = |c: &std::process::Child| {
            let mut l: RamLimits = (0, 0, 0);
            unsafe { GetProcessWorkingSetSizeEx(std::os::windows::io::AsRawHandle::as_raw_handle(c) as _, &mut l.0, &mut l.1, &mut l.2) };
            l
        };
        for _ in 0..200 {
            if usage(pid).unwrap().working_set > 420 * MB {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let (exe, created) = identity(pid).unwrap();
        let who = Ident { exe: &exe, created };
        let mut w = WinActuator::default();
        let before = w.change(pid, who, &Action::Suspend, &mut |_| Ok(()));
        let (own, mut was, mut steps) = (limits(&child), None, vec![]);
        while steps.len() < 9 {
            let r = empty_memory(pid, who, &crate::safety::AcGuard::default(), 100 * MB, &mut was);
            let more = matches!(r, Ok((_, _, true)));
            steps.push((r, usage(pid).unwrap().working_set, limits(&child)));
            if !more {
                break;
            }
        }
        let end = limits(&child);
        let _ = w.undo(pid, who, &Action::Suspend, &before.unwrap_or_default());
        let _ = child.kill();
        let _ = child.wait();
        assert!((3..9).contains(&steps.len()), "{steps:?}");
        for (r, now, l) in &steps {
            let (b, a, more) = r.as_ref().unwrap();
            assert!(b - a <= 160 * MB && now <= a, "{steps:?}");
            assert!(!more || b - a >= 90 * MB, "{steps:?}");
            assert!(l.2 & 5 == 0, "never a hard limit: {steps:?}");
        }
        assert!(steps.last().unwrap().1 < 40 * MB, "{steps:?}");
        assert_eq!((end, was), (own, None));
    }

    /// identity is verified on the handle the write goes through. A caller that
    /// names the right pid with another creation time (the pid reused) or another exe gets
    /// NotSame and NOTHING is written, for a change and for an undo; no separate check exists.
    #[cfg(windows)]
    #[test]
    fn identity_is_verified_on_the_writing_handle() {
        use crate::safety::Priority;
        let mut child = crate::util::hidden("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn ping");
        let pid = child.id();
        let mut w = WinActuator::default();
        let (exe, created) = crate::collectors::live::identity(pid).expect("identity");
        let normal = w.state(pid, &Action::Priority(Priority::High)).unwrap();
        let wrong_time = Ident { exe: &exe, created: created + 1 };
        let wrong_exe = Ident { exe: "other.exe", created };
        let unknown = Ident { exe: &exe, created: 0 };
        let mut journaled = 0;
        for who in [wrong_time, wrong_exe, unknown] {
            let c = w.change(pid, who, &Action::Priority(Priority::BelowNormal), &mut |_| {
                journaled += 1;
                Ok(())
            });
            assert!(matches!(c, Err(ActError::NotSame(_))), "{who:?}: {c:?}");
            let u = w.undo(pid, who, &Action::Priority(Priority::BelowNormal), "0x4000");
            assert!(matches!(u, Err(ActError::NotSame(_))), "{who:?}: {u:?}");
        }
        let after = w.state(pid, &Action::Priority(Priority::High)).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(journaled, 0, "no journal row for a process that is not the one meant");
        assert_eq!(after, normal, "nothing written to a pid whose identity differs");
        // the process is gone: NotSame, nothing written
        let gone = w.undo(pid, Ident { exe: &exe, created }, &Action::Priority(Priority::BelowNormal), "0x20");
        assert!(matches!(gone, Err(ActError::NotSame(_))), "{gone:?}");
    }

    /// a kernel anti-cheat runs, no game is detected yet
    /// (`pids` empty: a rule acts at first sight, before the game draws 3D). A new process is
    /// refused before any write open, so no change exists whose undo the guard would refuse later.
    #[cfg(windows)]
    #[test]
    fn first_sight_change_under_a_kernel_anti_cheat_is_refused() {
        use crate::safety::{AcGuard, Priority};
        let mut child = crate::util::hidden("ping.exe").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().expect("spawn");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let pid = child.id();
        let (exe, created) = crate::collectors::live::identity(pid).unwrap();
        let who = Ident { exe: &exe, created };
        let mut w = WinActuator { ac: AcGuard { installed: vec!["vgk".into()], running: vec!["vgk".into()], ..Default::default() }, ..Default::default() };
        let w0 = win::write_opens();
        let r = w.change(pid, who, &Action::Priority(Priority::BelowNormal), &mut |_| Ok(()));
        let w1 = win::write_opens();
        // the same process once it is old enough and is not a game: acted on normally
        w.ac.installed.clear();
        w.ac.running.clear();
        let ok = w.change(pid, who, &Action::Priority(Priority::BelowNormal), &mut |_| Ok(()));
        let _ = child.kill();
        let _ = child.wait();
        assert!(r.as_ref().is_err_and(|e| e.to_string().contains("kernel anti-cheat is installed")), "{r:?}");
        assert_eq!(w1, w0, "refused before any write open");
        assert!(ok.is_ok(), "{ok:?}");
    }

    /// target checks (shadow and live) use query rights only; only a live change
    /// asks for write rights; an exe with an anti-cheat install marker next to it is never opened
    /// for write, nor a game while a kernel anti-cheat runs (ac.pids).
    #[cfg(windows)]
    #[test]
    fn shadow_checks_never_open_for_write_and_ac_guarded_games_are_refused() {
        use crate::safety::Priority;
        let d = crate::util::test_dir("ac-guarded");
        let bin = d.join("Game").join("Binaries");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(d.join("Game").join("BattlEye")).unwrap();
        let g = bin.join("shooter.exe");
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &g).expect("copy ping as shooter.exe");
        let spawn = |exe: &str| {
            crate::util::hidden(exe).args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().expect("spawn")
        };
        let mut guarded = spawn(&g.to_string_lossy());
        let mut plain = spawn("ping.exe");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let (gp, pp) = (guarded.id(), plain.id());
        let w0 = win::write_opens();
        let q_guarded = crate::collectors::live::query_check(gp);
        let q_plain = crate::collectors::live::query_check(pp);
        let w1 = win::write_opens();
        let mut w = WinActuator::default();
        let (ge, gc) = crate::collectors::live::identity(gp).unwrap();
        let c_guarded = w.change(gp, Ident { exe: &ge, created: gc }, &Action::Priority(Priority::BelowNormal), &mut |_| Ok(()));
        let w2 = win::write_opens();
        let (pe, pc) = crate::collectors::live::identity(pp).unwrap();
        w.ac.pids.insert(pp);
        let c_kernel_ac = w.change(pp, Ident { exe: &pe, created: pc }, &Action::Priority(Priority::BelowNormal), &mut |_| Ok(()));
        let w3 = win::write_opens();
        w.ac.pids.clear();
        let c_plain = w.change(pp, Ident { exe: &pe, created: pc }, &Action::Priority(Priority::BelowNormal), &mut |_| Ok(()));
        let w4 = win::write_opens();
        for c in [&mut guarded, &mut plain] {
            let _ = c.kill();
            let _ = c.wait();
        }
        assert!(q_guarded.as_ref().is_err_and(|e| e.contains("BattlEye")), "{q_guarded:?}");
        assert!(q_plain.is_ok(), "{q_plain:?}");
        assert_eq!(w1, w0, "a target check (shadow) never takes write rights");
        // the rights the target check really asked for are query rights only
        assert_eq!(crate::collectors::live::query_access(), 0x1000, "query_check opens with PROCESS_QUERY_LIMITED_INFORMATION only");
        assert!(matches!(&c_guarded, Err(ActError::Os(e)) if e.contains("BattlEye")), "{c_guarded:?}");
        assert_eq!(w2, w1, "an anti-cheat guarded game is never opened for write");
        assert!(matches!(&c_kernel_ac, Err(ActError::Os(e)) if e.contains("kernel anti-cheat")), "{c_kernel_ac:?}");
        assert_eq!(w3, w2, "a game under a running kernel anti-cheat is never opened for write");
        assert!(c_plain.is_ok(), "{c_plain:?}");
        assert!(w4 >= w3 + 1, "the live change took write rights");
    }
    /// an anti-cheat exe is never opened with write access, by any path.
    #[cfg(windows)]
    #[test]
    fn anti_cheat_process_is_never_opened_for_write() {
        let d = crate::util::test_dir("ac-open");
        let ac = d.join("vgc.exe");
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &ac).expect("copy ping as vgc.exe");
        let mut child = crate::util::hidden(&ac.to_string_lossy())
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn vgc.exe");
        let pid = child.id();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let mut w = WinActuator::default();
        let (exe, created) = crate::collectors::live::identity(pid).expect("identity");
        let who = Ident { exe: &exe, created };
        let w0 = win::write_opens();
        let b = w.change(pid, who, &Action::Priority(crate::safety::Priority::High), &mut |_| Ok(()));
        let a = w.change(pid, who, &Action::Suspend, &mut |_| Ok(()));
        let u = w.undo(pid, who, &Action::Priority(crate::safety::Priority::High), "0x20");
        let wr = crate::collectors::live::query_check(pid);
        let w1 = win::write_opens();
        let _ = child.kill();
        let _ = child.wait();
        assert!(b.as_ref().is_err_and(|e| e.to_string().contains("anti-cheat")), "{b:?}");
        assert!(a.as_ref().is_err_and(|e| e.to_string().contains("anti-cheat")), "{a:?}");
        assert!(u.as_ref().is_err_and(|e| e.to_string().contains("anti-cheat")), "{u:?}");
        assert!(wr.is_err(), "query_check refuses an anti-cheat process");
        assert_eq!(w0, w1, "no write-access handle was ever taken");
    }

    /// PROBE rt-3 item 2, on a REAL process: an older binary suspended "vgc.exe" (now on the
    /// built-in anti-cheat list); this binary's replay leaves it suspended (decision 3: no
    /// write-access open) and reports it as stranded. The freeze is measured by CPU time: the
    /// child is a busy loop (cmd.exe copied as vgc.exe), so its CPU time only stops while suspended.
    /// Run: cargo test --lib probe_stranded_suspend_real_process -- --nocapture
    #[cfg(windows)]
    #[test]
    fn probe_stranded_suspend_real_process() {
        use crate::collectors::live::{identity, usage};
        use crate::shadow::{stranded_suspends, Enforcer, Entry};
        let d = crate::util::test_dir("probe-stranded");
        let ac = d.join("vgc.exe");
        std::fs::copy(r"C:\Windows\System32\cmd.exe", &ac).expect("copy cmd as vgc.exe");
        let mut child = crate::util::hidden(&ac.to_string_lossy())
            .args(["/d", "/c", "for /L %i in (1,1,2000000000) do @rem"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn vgc.exe");
        let pid = child.id();
        let cpu = || usage(pid).map(|u| u.cpu_100ns).unwrap_or(0);
        let wait = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
        wait(300);
        let c0 = cpu();
        wait(700);
        let running = cpu() - c0;
        // the older binary suspended it and journaled the row
        win::raw_suspend_resume(pid, true).expect("older-binary suspend");
        let (exe, created) = identity(pid).expect("identity");
        let row = Entry { id: 1, ts: 1, kind: "live".into(), feature: "hold".into(), pid, exe, action: Action::Suspend, reason: "older binary".into(), before: String::new(), undo_of: None, created };
        let mut enf = Enforcer::new(WinActuator::default(), 2);
        let res = enf.replay(&[row], 2);
        wait(200);
        let c1 = cpu();
        wait(1500);
        let frozen_delta = cpu() - c1;
        let stranded: Vec<u32> = stranded_suspends(&res).iter().map(|e| e.pid).collect();
        println!("pid {pid}: cpu 100ns in 0.7 s before suspend={running}; replay kinds={:?} reason={:?}", res.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), res.first().map(|e| e.reason.clone()));
        println!("pid {pid}: cpu 100ns in 1.5 s after replay={frozen_delta} (still suspended={}); stranded_suspends={stranded:?}", frozen_delta == 0);
        // cleanup: the probe resumes and ends its own child
        let _ = win::raw_suspend_resume(pid, false);
        let _ = child.kill();
        let _ = child.wait();
        assert!(running > 0, "the busy loop ran before the suspend");
        assert_eq!(res.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["dropped"]);
        assert_eq!(frozen_delta, 0, "the process stays suspended after replay (decision 3: no resume)");
        assert_eq!(stranded, vec![pid], "the left-suspended process is reported");
    }
    /// On real processes: one that ended, a pid that is another process now (also one that may not be opened, as a service's
    /// after a restart of the PC), one that runs. A child of this test only; nothing is changed on any process.
    #[cfg(windows)]
    #[test]
    fn who_still_runs_is_told_without_a_write() {
        use crate::collectors::live;
        let mut child = crate::util::hidden("ping.exe").args(["-n", "60", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().expect("ping");
        let pid = child.id();
        let (exe, created) = live::identity(pid).expect("identity");
        let (w, w0) = (WinActuator::default(), win::write_opens());
        let now = crate::util::now_secs();
        let still = |pid, exe: &str, created, since| w.still(pid, Ident { exe, created }, since);
        let runs = still(pid, &exe, created, now);
        let reused = still(pid, &exe, created - 1, now);
        // a row without a creation time: the same name proves nothing, another name or a later start does
        let unsure = (still(pid, &exe, 0, now), still(pid, "sleep.exe", 0, now), still(pid, &exe, 0, now - 3600));
        let asleep = w.paused(pid);
        // processes of others that this test may not even ask who they are
        let shut: Vec<_> = live::snapshot().into_iter().filter(|p| p.pid > 4 && p.created != 0 && live::liveness(p.pid).is_none()).take(3).collect();
        let shut: Vec<_> = shut.iter().map(|p| (still(p.pid, &p.exe, p.created, now), still(p.pid, "sleep.exe", 7, now))).collect();
        let _ = child.kill();
        let _ = child.wait();
        let ended = still(pid, &exe, created, now);
        drop(child);
        assert_eq!((runs, reused, unsure, asleep, ended), (Some(true), Some(false), (None, Some(false), Some(false)), Some(false), Some(false)));
        println!("{} processes that cannot be opened", shut.len());
        assert!(shut.iter().all(|x| *x == (Some(true), Some(false)) || *x == (Some(false), Some(false))), "{shut:?}");
        assert_eq!(win::write_opens(), w0);
    }
    /// However many changes are left, one look reads the list of all processes once, and the next look reads it anew. Nothing
    /// is changed: the rows name other processes than the ones that have these pids.
    #[cfg(windows)]
    #[test]
    fn a_look_reads_the_list_of_all_processes_once() {
        use crate::collectors::live;
        use crate::shadow::{Enforcer, Entry};
        let row = |id: u64, pid: u32, exe: &str, created: u64, action: Action| Entry { id, ts: crate::util::now_secs(), kind: "live".into(), feature: "calm".into(), pid, exe: exe.into(), action, reason: "r".into(), before: "0x20,2".into(), undo_of: None, created };
        // a pause of a protected name is only looked at: this test's own process stands for it, and it runs
        let (_, me) = live::identity(std::process::id()).expect("identity");
        let mut log: Vec<Entry> = (0..20).map(|i| row(1 + i, std::process::id(), "vgc.exe", me, Action::Suspend)).collect();
        let shut: Vec<_> = live::snapshot().into_iter().filter(|p| p.pid > 4 && p.created != 0 && live::liveness(p.pid).is_none()).take(20).collect();
        log.extend(shut.iter().zip(100..).map(|(p, id)| row(id, p.pid, "sleep.exe", 7, Action::Restrain(Restraint::Calm))));
        let closed: Vec<Entry> = log.iter().map(|e| Entry { id: 1000 + e.id, kind: if e.action == Action::Suspend { "dropped" } else { crate::shadow::UNRESTORABLE }.into(), undo_of: Some(e.id), ..e.clone() }).collect();
        log.extend(closed);
        let mut e = Enforcer::new(WinActuator::default(), 5000);
        e.replay(&log, 100);
        let (n, w) = (live::snapshots(), win::write_opens());
        assert_eq!(e.give_back_refused(200, false, &live::priorities).len(), 20 + shut.len());
        println!("{} processes that cannot be opened, {} lists", shut.len(), live::snapshots() - n);
        assert_eq!((live::snapshots() - n, win::write_opens()), (1, w));
        let w = WinActuator::default();
        assert!(w.paused(std::process::id()) == Some(false) && w.paused(std::process::id()) == Some(false));
        assert_eq!(live::snapshots() - n, 2);
        let mut w = w;
        w.new_look();
        w.paused(std::process::id());
        assert_eq!(live::snapshots() - n, 3, "never older than the look");
    }
    #[test]
    fn helpers() {
        assert_eq!(parse_active_scheme("Power Scheme GUID: 381B4222-F694-41F0-9685-FF5BB260DF2E  (Balanced)").as_deref(), Some(BALANCED));
        assert_eq!(plan_name(HIGH_PERFORMANCE), Some("high_performance"));
        assert_eq!(decode_restraint_before(&encode_restraint_before(0x20, 2)), Some((0x20, 2)));
    }
}
