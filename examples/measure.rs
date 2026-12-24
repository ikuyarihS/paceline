//! Measurements behind two defaults (docs/DEVELOPMENT.md "Core steering" and "Memory of idle apps"), on this PC with small
//! dummy loads only: at most 8 threads, on 3 cores, a quarter of a GB of RAM.
//!
//!   cargo run --release --example measure -- steer [rounds]   the time a task in front needs and how late it wakes,
//!                                                             beside a full background: low priority alone, with cores
//!                                                             kept free, with EcoQoS, with both
//!   cargo run --release --example measure -- trim             what trimming an idle app gives, and what it costs later
#[cfg(windows)]
mod win {
    use paceline::actuate::{Actuator, Ident, WinActuator};
    use paceline::collectors::{live, Topology};
    use paceline::safety::{Action, Restraint};
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    /// A fixed piece of work: arithmetic and a buffer that fits the second-level cache.
    fn work(buf: &mut [u64], rounds: usize) -> u64 {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..rounds {
            for v in buf.iter_mut() {
                x = x.rotate_left(5).wrapping_mul(0x2545_F491_4F6C_DD1D) ^ *v;
                *v = x;
            }
        }
        x
    }
    fn spawn(args: &[&str]) -> Child {
        use std::os::windows::process::CommandExt;
        let me = std::env::current_exe().unwrap();
        Command::new(me).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).creation_flags(0x0800_0000).spawn().unwrap()
    }
    fn act(w: &mut WinActuator, pid: u32, a: &Action) -> String {
        let (exe, created) = live::identity(pid).unwrap();
        w.change(pid, Ident { exe: &exe, created }, a, &mut |_| Ok(())).unwrap()
    }
    /// EcoQoS alone: the process power throttling the calming sets on a CPU with two kinds of cores.
    fn eco_qos(pid: u32) {
        extern "system" {
            fn OpenProcess(a: u32, i: i32, p: u32) -> isize;
            fn SetProcessInformation(h: isize, c: i32, d: *const u32, n: u32) -> i32;
        }
        let v = [1u32, 1, 1];
        assert!(unsafe { SetProcessInformation(OpenProcess(0x0200, 0, pid), 4, v.as_ptr(), 12) } != 0);
    }
    fn med(v: &mut [f64], p: f64) -> f64 {
        v.sort_by(f64::total_cmp);
        v[((v.len() as f64 * p) as usize).min(v.len() - 1)]
    }

    pub fn child(a: &[String]) {
        match a[0].as_str() {
            // background: threads that never rest
            "bg" => {
                for _ in 0..a[1].parse::<usize>().unwrap() {
                    let low = a[2] == "low";
                    std::thread::spawn(move || {
                        // two steps under the task in front, the gap between Normal and Below normal, by thread: the class
                        // of a process is fixed where a job object says so (a build job, a remote session)
                        if low {
                            extern "system" {
                                fn GetCurrentThread() -> isize;
                                fn SetThreadPriority(t: isize, p: i32) -> i32;
                            }
                            assert!(unsafe { SetThreadPriority(GetCurrentThread(), -2) } != 0);
                        }
                        let mut b = vec![1u64; 16 * 1024];
                        loop {
                            std::hint::black_box(work(&mut b, 50));
                        }
                    });
                }
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            // the app in front: 5 ms of rest, then a piece of work; how late it woke and how long the work took
            "fg" => {
                let mut b = vec![1u64; 16 * 1024];
                let end = Instant::now() + Duration::from_millis(a[1].parse().unwrap());
                let (mut late, mut took) = (vec![], vec![]);
                while Instant::now() < end {
                    let t = Instant::now();
                    std::thread::sleep(Duration::from_millis(5));
                    late.push((t.elapsed().as_secs_f64() * 1000.0 - 5.0).max(0.0));
                    let t = Instant::now();
                    std::hint::black_box(work(&mut b, 400));
                    took.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                println!("{} {} {} {}", med(&mut took, 0.5), med(&mut took, 0.99), med(&mut late, 0.5), med(&mut late, 0.99));
            }
            // an idle app that holds RAM: touches all of it when asked
            _ => {
                let n = a[1].parse::<usize>().unwrap() << 20;
                let mut v = vec![0u8; n];
                let mut s = 1u32;
                v.iter_mut().for_each(|x| { s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); *x = (s >> 24) as u8 });
                for _ in std::io::stdin().lock().lines() {
                    let t = Instant::now();
                    let sum: u64 = v.iter().step_by(4096).map(|x| *x as u64).sum();
                    println!("{} {sum}", t.elapsed().as_secs_f64() * 1000.0);
                    let _ = std::io::stdout().flush();
                }
            }
        }
    }

    pub fn steer(rounds: usize) {
        let topo = Topology { sets: live::cpu_sets() };
        // the last three cores stand for the whole CPU, so 8 threads fill it; one of the three is kept free
        let mut cores: Vec<u8> = topo.sets.iter().map(|s| s.core).collect();
        cores.dedup();
        let last = &cores[cores.len() - 3..];
        let ids = |c: &[u8]| topo.sets.iter().filter(|s| c.contains(&s.core)).map(|s| s.id).collect::<Vec<u32>>();
        let (all, some) = (ids(last), ids(&last[..2]));
        println!("{}: {} logical processors stand for the CPU, {} of them for the background when steered", topo.class_name(), all.len(), some.len());
        let names = ["nothing (normal priority)", "low priority", "low priority, cores kept free", "low priority, EcoQoS", "low priority, both"];
        let mut res: Vec<Vec<[f64; 4]>> = vec![vec![]; names.len()];
        let mut w = WinActuator::default();
        let mut done = 0;
        'rounds: for r in 0..rounds {
            for k in 0..names.len() {
                let arm = (k + r) % names.len();
                let mut bg = spawn(&["bg", "7", if arm > 0 { "low" } else { "same" }]);
                act(&mut w, bg.id(), &Action::CpuSets(if arm == 2 || arm == 4 { some.clone() } else { all.clone() }));
                let class = live::priorities(std::process::id()).map(|p| p.0);
                if arm >= 3 {
                    eco_qos(bg.id());
                }
                let fg = spawn(&["fg", "2500"]);
                act(&mut w, fg.id(), &Action::CpuSets(all.clone()));
                std::thread::sleep(Duration::from_millis(2_300));
                let (f, b) = (live::priorities(fg.id()).map(|p| p.0), live::priorities(bg.id()).map(|p| p.0));
                let as_set = f == class && b == class;
                let out = fg.wait_with_output().unwrap();
                let _ = bg.kill();
                let _ = bg.wait();
                let v: Vec<f64> = String::from_utf8_lossy(&out.stdout).split_whitespace().map(|x| x.parse().unwrap()).collect();
                if !as_set {
                    println!("round {r}: another program changed the priorities ({f:?} {b:?}), left out");
                    res.iter_mut().for_each(|x| x.truncate(done));
                    continue 'rounds;
                }
                res[arm].push([v[0], v[1], v[2], v[3]]);
            }
            done += 1;
        }
        let rounds = done;
        assert!(rounds >= 4, "too few rounds: not measured");
        println!("{rounds} paired rounds; ms: median [lowest to highest round]");
        println!("{:<32} {:>22} {:>22} {:>22}", "background", "work, median", "work, slowest 1%", "woke late, worst 1%");
        for (n, v) in names.iter().zip(&res) {
            let c = |i: usize| {
                let mut x: Vec<f64> = v.iter().map(|r| r[i]).collect();
                let m = med(&mut x, 0.5);
                format!("{m:.2} [{:.2} to {:.2}]", x[0], x[x.len() - 1])
            };
            println!("{n:<32} {:>22} {:>22} {:>22}", c(0), c(1), c(3));
        }
        for (a, b, what) in [(1, 2, "cores kept free against low priority alone"), (1, 3, "EcoQoS against low priority alone"), (2, 4, "EcoQoS on top of cores kept free")] {
            for (i, m) in [(0, "work, median"), (1, "work, slowest 1%"), (3, "woke late, worst 1%")] {
                let mut d: Vec<f64> = res[a].iter().zip(&res[b]).map(|(x, y)| (y[i] / x[i].max(0.01) - 1.0) * 100.0).collect();
                let better = d.iter().filter(|x| **x < 0.0).count();
                println!("{what}: {m} {:+.1}% (better in {better} of {rounds} rounds)", med(&mut d, 0.5));
            }
        }
    }

    pub fn trim() {
        extern "system" {
            fn K32EmptyWorkingSet(h: isize) -> i32;
            fn OpenProcess(a: u32, i: i32, p: u32) -> isize;
        }
        const MB: usize = 256;
        let faults = |pid: u32| live::snapshot().into_iter().find(|s| s.pid == pid).map(|s| (s.faults, s.private_ws >> 20)).unwrap_or_default();
        for (what, trimmed, wait) in [("left alone", false, 5), ("low memory priority", false, 5), ("trimmed, used again after 5 s", true, 5), ("trimmed, used again after 75 s", true, 75)] {
            let mut c = spawn(&["ram", &MB.to_string()]);
            let (mut to, mut from) = (c.stdin.take().unwrap(), BufReader::new(c.stdout.take().unwrap()));
            let mut touch = || {
                writeln!(to, "go").unwrap();
                let mut s = String::new();
                from.read_line(&mut s).unwrap();
                s.split(' ').next().unwrap().parse::<f64>().unwrap()
            };
            touch();
            let warm = touch();
            let free = live::free_ram_mb().unwrap();
            if trimmed {
                unsafe { K32EmptyWorkingSet(OpenProcess(0x1000 | 0x100, 0, c.id())) };
            } else if what.starts_with("low") {
                act(&mut WinActuator::default(), c.id(), &Action::Restrain(Restraint::Calm));
            }
            std::thread::sleep(Duration::from_secs(1));
            let (got, held) = (live::free_ram_mb().unwrap() - free, faults(c.id()).1);
            std::thread::sleep(Duration::from_secs(wait));
            let f0 = faults(c.id()).0;
            let again = touch();
            println!("{what:<32} holds {held:>4} of {MB} MB after 1 s, free RAM {got:+5.0} MB; used again in {again:7.1} ms (before: {warm:.1}), {} pages read back from disk", faults(c.id()).0 - f0);
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(windows)]
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("steer") => win::steer(a.get(1).and_then(|n| n.parse().ok()).unwrap_or(8)),
        Some("trim") => win::trim(),
        Some("bg" | "fg" | "ram") => win::child(&a),
        _ => println!("measure steer [rounds] | trim"),
    }
}
#[cfg(not(windows))]
fn main() {}
