//! Load test of the limit on heavy starts (src/startlimit.rs): the same made-up jobs with the limit off and on.
//!
//!   cargo run --release --example limit_load [-- <jobs> <MB each>]      standard: 9 jobs of 350 MB
//!
//! Every job is a real process that takes its RAM over 1.5 s, works on it for 2 s and ends. All of them sit in one job object
//! that ends with this program and that Windows lets have 4 GB in all, whatever happens. Nothing short of RAM is made
//! on the PC: "free RAM" is a made-up figure, a small budget less what the jobs hold. The decisions and the pauses are
//! the engine's own (StartLimit, the Enforcer, a pause by handle). First the run without the limit, which is also where
//! the limit learns what such a job takes; then the same with it. Exit code 1: jobs were lost, or it did not help.
#[cfg(windows)]
mod win {
    use paceline::actuate::WinActuator;
    use paceline::collectors::live;
    use paceline::safety::{Action, Target};
    use paceline::shadow::{Enforcer, Mode};
    use paceline::startlimit::{Job, Learned, StartLimit, Step, START};
    use std::collections::{HashMap, HashSet};
    use std::os::windows::io::AsRawHandle;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::JobObjects::*;

    /// The most the jobs may have together, by Windows' own limit.
    const HARD_LIMIT_MB: usize = 4096;
    const LOW_MB: f64 = 2048.0;

    pub fn eat(mb: usize) {
        let mut held: Vec<Vec<u8>> = Vec::new();
        let steps = 30;
        for i in 0..steps {
            let mut v = vec![0u8; mb * 1_048_576 / steps];
            v.iter_mut().step_by(4096).for_each(|b| *b = i as u8 | 1);
            held.push(v);
            std::thread::sleep(Duration::from_millis(1500 / steps as u64));
        }
        // it works on its data for 2 s, a tenth of one core
        let (t, mut x) = (Instant::now(), 0u64);
        while t.elapsed() < Duration::from_millis(2000) {
            let w = Instant::now();
            while w.elapsed() < Duration::from_millis(5) {
                x = held.iter().fold(x, |a, v| a.wrapping_add(v[(a as usize) % v.len()] as u64 + 1));
            }
            std::thread::sleep(Duration::from_millis(45));
        }
        std::process::exit(if x > 0 { 0 } else { 2 });
    }

    #[derive(Debug, Default)]
    pub struct Run {
        done: usize,
        secs: f64,
        /// time in which the made-up free RAM was under the limit's own line
        short: f64,
        most_mb: f64,
        waits: u64,
        waited: f64,
        longest: f64,
    }
    fn run(on: bool, jobs: usize, mb: usize, learned: Learned) -> (Run, Learned) {
        // room for about three of them over the line; the line itself is Paceline's own (memory::low_ram_mb)
        let budget = LOW_MB + mb as f64 * 3.4;
        let me = std::env::current_exe().unwrap();
        let object = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_JOB_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        info.JobMemoryLimit = HARD_LIMIT_MB * 1_048_576;
        let ok = unsafe { SetInformationJobObject(object, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32) };
        assert!(ok != 0, "no memory limit, no test");

        let mut enf = Enforcer::new(WinActuator::default(), 1);
        let mut limit = StartLimit::new(learned);
        let (t, mut r) = (Instant::now(), Run::default());
        let mut kids: Vec<std::process::Child> = Vec::new();
        let mut since: HashMap<u32, Instant> = HashMap::new();
        let mut started = 0;
        let mut last = Instant::now();
        // the engine's first look: what runs then never waits
        limit.update(0, 0, Some(budget), 0.0, &[], None, 45_000);
        loop {
            // two new ones every quarter of a second, as a build starts them
            for _ in 0..2.min(jobs - started) {
                let c = paceline::util::hidden(&me.to_string_lossy()).args(["eat", &mb.to_string()]).spawn().unwrap();
                assert!(unsafe { AssignProcessToJobObject(object, c.as_raw_handle() as _) } != 0, "a job outside of the limit");
                kids.push(c);
                started += 1;
            }
            let ours: HashSet<u32> = kids.iter().map(|c| c.id()).collect();
            let paused: HashSet<u32> = enf.open().iter().filter(|e| e.action == Action::Suspend).map(|e| e.pid).collect();
            let snap: Vec<live::Snap> = live::snapshot().into_iter().filter(|s| ours.contains(&s.pid)).collect();
            let used: f64 = snap.iter().map(|s| s.private_ws as f64 / 1_048_576.0).sum();
            let free = budget - used;
            r.most_mb = r.most_mb.max(used);
            r.short += if free < LOW_MB { last.elapsed().as_secs_f64() } else { 0.0 };
            last = Instant::now();
            let now = paceline::util::now_ms() as f64 / 1000.0;
            let v: Vec<Job> = snap
                .iter()
                .map(|s| Job { pid: s.pid, created: s.created, parent: 0, exe: s.exe.clone(), cmd: Some(format!("{} eat", s.exe)), age_secs: now - (s.created as f64 / 1e7 - 11_644_473_600.0), ram_mb: s.private_ws as f64 / 1_048_576.0, cpu: if paused.contains(&s.pid) { 0.0 } else { 1.0 }, may_wait: true, paused: paused.contains(&s.pid), apart: false })
                .collect();
            let ms = t.elapsed().as_millis() as u64 + 1;
            for step in limit.update(ms, now as u64, Some(free), 0.0, &v, (!on).then_some("off"), 45_000) {
                match step {
                    Step::Wait(pid, why) => {
                        let s = snap.iter().find(|s| s.pid == pid).unwrap();
                        let target = Target { pid, exe: s.exe.clone(), same_user: true, own_job: true, writable: true, created: s.created, ..Default::default() };
                        let e = enf.act(Mode::Live, START, &target, Action::Suspend, &why, &[], now as u64);
                        assert_eq!(e.kind, "live", "{}", e.reason);
                        since.insert(pid, Instant::now());
                    }
                    Step::Go(pid, why) => {
                        enf.undo_where(now as u64, &why, |e| e.pid == pid);
                        r.longest = r.longest.max(since.remove(&pid).map_or(0.0, |s| s.elapsed().as_secs_f64()));
                    }
                }
            }
            let mut left = Vec::new();
            for mut c in kids {
                match c.try_wait().unwrap() {
                    Some(s) => r.done += s.success() as usize,
                    None => left.push(c),
                }
            }
            kids = left;
            if started == jobs && kids.is_empty() {
                break;
            }
            assert!(t.elapsed().as_secs() < 100, "a job hangs: {} left", kids.len());
            std::thread::sleep(Duration::from_millis(250));
        }
        r.secs = t.elapsed().as_secs_f64();
        limit.update(t.elapsed().as_millis() as u64 + 2, 1, Some(budget), 0.0, &[], None, 45_000);
        assert_eq!(limit.counts.done as usize, r.done, "each of them was a heavy job, counted at its end");
        (r.waits, r.waited) = (limit.counts.waits, limit.counts.waited_ms as f64 / 1000.0);
        unsafe { windows_sys::Win32::Foundation::CloseHandle(object) };
        (r, limit.learned)
    }

    pub fn main(a: &[String]) -> i32 {
        let n = |i: usize, d: usize| a.get(i).and_then(|x| x.parse().ok()).unwrap_or(d);
        let (jobs, mb) = (n(0, 10).clamp(4, 16), n(1, 350).clamp(320, 360));
        // never near the hard limit: that would end jobs instead of measuring them
        let jobs = jobs.min(HARD_LIMIT_MB * 85 / 100 / (mb + 20));
        let free = live::free_ram_mb().unwrap_or(0.0);
        if free < (jobs * mb) as f64 + 3072.0 {
            println!("not run: only {free:.0} MB of RAM are free on this PC now, and the test must not fill it");
            return 2;
        }
        println!("{jobs} jobs of {mb} MB, two every quarter of a second; made-up free RAM {:.0} MB at the start, short under {LOW_MB:.0} MB\n", LOW_MB + mb as f64 * 3.4);
        println!("limit | jobs done | seconds with RAM short | most RAM at once | waits | waited in all | longest wait | took");
        let show = |w: &str, r: &Run| println!("{w:<5} | {:>9} | {:>22.1} | {:>13.0} MB | {:>5} | {:>11.1} s | {:>10.1} s | {:.1} s", r.done, r.short, r.most_mb, r.waits, r.waited, r.longest, r.secs);
        let (off, learned) = run(false, jobs, mb, Learned::default());
        show("off", &off);
        println!("        learned from it: {:?}", learned.kinds.iter().map(|(k, t)| format!("{k} takes {} MB", t.mb)).collect::<Vec<_>>());
        let (on, _) = run(true, jobs, mb, learned);
        show("on", &on);
        let ok = off.done == jobs && on.done == jobs && on.short < off.short / 2.0 && on.most_mb < off.most_mb && on.waits > 0 && off.waits == 0 && on.longest <= 47.0;
        println!("\n{}", if ok { "The same jobs were done, with RAM short for less than half the time." } else { "NOT as it should be." });
        !ok as i32
    }
}

#[cfg(windows)]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().is_some_and(|x| x == "eat") {
        win::eat(a[1].parse().unwrap());
    }
    std::process::exit(win::main(&a));
}
#[cfg(not(windows))]
fn main() {}
