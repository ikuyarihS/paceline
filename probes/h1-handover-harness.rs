// Differential harness (SAME SITE AGAIN): base (ec69bde, extracted by probes/h1-handover-harness.ps1 with
// git show) vs this tree vs the TASK's behaviour (the oracle), over the input space of governor2_line_kind /
// governor2_log_state / governor2_holding, paceline_holds (the engine's hand-over), detect_games and GameJudge
// (games, judged; blips at each sustain threshold, engine::known_game, governor::Release against
// governor2.ps1's staged release) and helper_install::prune (remove_helper_dirs before). Enumerated cases plus
// seeded random trials.
// A difference between base and oracle is "ordered" when the TASK names its cause (listed per class); every
// difference between THIS tree and the oracle is unordered and counts. Prints HARNESS ... divergences=<unordered>.
#![allow(dead_code)]
mod base;
use paceline::collectors::{self, GameInputs, GameJudge, GameOverrides};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
    fn below(&mut self, n: u64) -> u64 { self.next() % n.max(1) }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T { &v[self.below(v.len() as u64) as usize] }
    fn chance(&mut self, pct: u64) -> bool { self.below(100) < pct }
}

#[derive(Default)]
struct Tally { trials: u64, unordered: BTreeMap<String, u64>, ordered: BTreeMap<String, u64> }
impl Tally {
    fn bad(&mut self, k: String) { *self.unordered.entry(k).or_insert(0) += 1; }
    fn ord(&mut self, k: &str) { *self.ordered.entry(k.to_string()).or_insert(0) += 1; }
}

// ---------- governor2: its log grammar (governor2.ps1) and its state machine ----------
#[derive(Clone, Copy, PartialEq, Debug)]
enum K { Start, Hold, Again, Over, Release, Light, LightResume, Stop, Noise }
const NAMES: &[&str] = &["git", "cp", "node#3", "procs", "GAME", "over,", "over", "RELEASE", "start", "governor", "stop", "pid=9", "v2.4", "SUSPEND", "RESUME", "(flag=False", "game=X"];
fn tick(r: &mut Rng) -> String { format!("{:02}:{:02}:{:02}", r.below(24), r.below(60), r.below(60)) }
fn game_name(r: &mut Rng) -> String { r.pick(&["PathOfExile", "", "Game.exe", "eldenring", "x y"]).to_string() }
fn line(r: &mut Rng, k: K) -> (String, Option<String>) {
    let t = tick(r);
    let n = 1 + r.below(300);
    match k {
        K::Start => (format!("{t} governor v2.{} start pid={}", r.below(9), 100 + r.below(9000)), None),
        K::Hold => { let g = game_name(r); (format!("{t} SUSPEND {n} procs GAME (flag={} game={} gpu3d={}.{}%) quiet=60s", r.pick(&["False", "True"]), g.split(' ').next().unwrap(), r.below(99), r.below(9)), Some(g)) }
        K::Again => { let g = game_name(r); (format!("{t} SUSPEND {n} procs GAME again during staged release (flag=False game={} gpu3d={}.0% disk0idle=0%)", g.split(' ').next().unwrap(), r.below(99)), Some(g)) }
        K::Over => (format!("{t} RESUME {n} procs GAME over, staged {}s (disk0 idle 40%, held 600s)", r.below(300)), None),
        K::Release => (format!("{t} RELEASE start {n} procs staged, 2 disk tools last (disk0 idle 22%, held {}s)", r.below(9000)), None),
        K::Light => {
            let k = 1 + r.below(4);
            let parts: Vec<String> = (0..k).map(|_| format!("{} {} <=30s", 1000 + r.below(9000), r.pick(NAMES))).collect();
            (format!("{t} SUSPEND disk0 idle {}%: {}", r.below(30), parts.join(", ")), None)
        }
        K::LightResume => (format!("{t} RESUME {} procs (disk0 idle {}%, held {}s, 0 still held)", n, r.below(99), r.below(99)), None),
        K::Stop => (format!("{t} governor stop"), None),
        K::Noise => (r.pick(&["", "procs GAME (flag=False game=Cut gpu3d=9%) quiet=60s", "garbage line", "12:00:00", "12:00:00 note: SUSPEND 3 procs GAME (x)", "SUSPEND 4 procs GAME (flag=False game=NoTime gpu3d=9%)", "12:00:00 RESUME x procs GAME over"]).to_string(), None),
    }
}
// the oracle: (game line seen, holding, game name) after replaying the lines in order
fn truth(ks: &[(K, Option<String>, String)]) -> (bool, bool, String) {
    let (mut seen, mut hold, mut name) = (false, false, String::new());
    for (k, g, text) in ks {
        // a line with no time is governor2's (cut) first line or not governor2's at all: the tail reader keeps only
        // whole lines, so the grammar is "time, then the fixed words"; Noise lines change nothing (except a
        // timeless whole line that still reads as a governor2 hold: governor2 never writes one)
        let _ = text;
        match k {
            K::Start | K::Over | K::Release | K::Stop => { seen = true; hold = false; name.clear(); }
            K::Hold | K::Again => { seen = true; hold = true; name = g.clone().unwrap_or_default().split(' ').next().unwrap().to_string(); }
            _ => {}
        }
    }
    (seen, hold, name)
}
fn exe_of(name: &str) -> Option<String> {
    if name.is_empty() { None } else if name.to_ascii_lowercase().ends_with(".exe") { Some(name.to_string()) } else { Some(format!("{name}.exe")) }
}
fn gov2(r: &mut Rng, t: &mut Tally, ks: Vec<(K, Option<String>, String)>, crlf: bool) {
    t.trials += 1;
    let text = ks.iter().map(|x| x.2.as_str()).collect::<Vec<_>>().join(if crlf { "\r\n" } else { "\n" });
    let (seen, hold, name) = truth(&ks);
    let want_state: Option<Option<String>> = if !seen { None } else if hold { Some(exe_of(&name)) } else { Some(None) };
    let cur_state = collectors::governor2_log_state(&text);
    let cur_hold = collectors::governor2_holding(&text);
    let base_state = base::governor2_log_state(&text);
    // the line kinds, line by line
    for (k, _, l) in &ks {
        let want = match k { K::Hold | K::Again => collectors::Gov2Line::GameHold, K::Start | K::Over | K::Release | K::Stop => collectors::Gov2Line::GameEnd, _ => collectors::Gov2Line::Other };
        let got = collectors::governor2_line_kind(l);
        if got != want { t.bad(format!("line kind {k:?}: want {want:?} got {got:?} for {l:?}")); }
    }
    // governor2 writes every line as "HH:mm:ss <text>": a timeless line is not its line (the tail reader keeps whole lines)
    let timeless_hold = false;
    if !timeless_hold {
        if cur_state != want_state { t.bad(format!("log_state newest={:?} want={want_state:?} got={cur_state:?}", ks.last().map(|x| x.0))); }
        if cur_hold != hold { t.bad(format!("holding newest={:?} want={hold} got={cur_hold}", ks.last().map(|x| x.0))); }
    }
    if base_state != want_state && !timeless_hold {
        let has = |k: K| ks.iter().any(|x| x.0 == k);
        let tricky = ks.iter().any(|x| x.0 == K::Light && (x.2.contains(" GAME") || x.2.contains("RELEASE") || x.2.contains("governor")));
        if has(K::Again) { t.ord("base: misses SUSPEND ... GAME again during staged release"); }
        else if has(K::Stop) { t.ord("base: misses governor stop (hand-over: never neither)"); }
        else if tricky { t.ord("base: reads a light disk line's process names"); }
        // the same class: base matches governor2's words anywhere in a line, so a line governor2 never writes (a note,
        // a malformed count) that holds them reads as a hold or its end (hand-over: never neither)
        else if ks.iter().any(|x| x.0 == K::Noise && (x.2.contains(" GAME over") || x.2.contains(" RELEASE start") || (x.2.contains("SUSPEND") && x.2.contains(" GAME (")))) {
            t.ord("base: reads governor2's words anywhere in a line not governor2's");
        }
        else { t.bad(format!("base differs, no ordered cause: {:?}", ks.iter().map(|x| x.0).collect::<Vec<_>>())); }
    }
    // the engine's hand-over on this log: wants (a game runs), governor2's PowerShell present or not
    for wants in [false, true] {
        for present in [false, true] {
            let alive = cur_hold && present; // engine.rs: gov2_alive = gov2_holding && a PowerShell names governor2
            let pace = collectors::paceline_holds(wants, alive, cur_hold);
            let gov2_holds = present && hold;
            if pace && gov2_holds { t.bad(format!("both hold: wants={wants} present={present}")); }
            if wants && !pace && !gov2_holds { t.bad(format!("neither holds: wants={wants} present={present}")); }
            if !wants && pace { t.bad("Paceline holds with no game".into()); }
            // base: Paceline's hold acted on every game, governor2 or not
            if wants && gov2_holds { t.ord("base: both hold while governor2 holds (hand-over is the TASK)"); }
        }
    }
    let _ = r;
}

// ---------- games and judged: GameJudge over seeded sequences, against the TASK's rule ----------
struct Proc { pid: u32, exe: &'static str }
const EXES: &[&str] = &["PathOfExile.exe", "eldenring.exe", "chrome.exe", "python.exe", "python3-64.exe", "pythonista_game.exe", "Code.exe", "paceline.exe", "llama-server.exe", "Game.exe", "msedge.exe"];
#[derive(Default)]
struct Oracle { conf: HashMap<u32, &'static str>, hist: Vec<(u64, Vec<u32>)>, front: Vec<HashSet<u32>> }
fn judged(r: &mut Rng, t: &mut Tally) {
    let n = 2 + r.below(4) as usize;
    let procs: Vec<Proc> = (0..n).map(|i| Proc { pid: 100 + i as u32, exe: EXES[r.below(EXES.len() as u64) as usize] }).collect();
    let always: Vec<String> = if r.chance(20) { vec![procs[0].exe.to_string()] } else { vec![] };
    let never: Vec<String> = if r.chance(20) { vec![procs[n - 1].exe.to_string()] } else { vec![] };
    let ov = GameOverrides { always: always.clone(), never: never.clone() };
    let known: HashSet<String> = if r.chance(30) { [procs[1].exe.to_ascii_lowercase()].into() } else { HashSet::new() };
    let jobs: HashSet<u32> = if r.chance(30) { [procs[n - 1].pid].into() } else { HashSet::new() };
    let mut judge = GameJudge::default();
    let mut o = Oracle::default();
    let mut alive: HashSet<u32> = procs.iter().map(|p| p.pid).collect();
    let mut now = 1_000u64;
    let steps = 5 + r.below(40);
    for _ in 0..steps {
        t.trials += 1;
        now += 1 + r.below(12);
        if r.chance(3) { let p = procs[r.below(n as u64) as usize].pid; alive.remove(&p); }
        let mut per3d = BTreeMap::new();
        for p in procs.iter().filter(|p| alive.contains(&p.pid)) {
            if r.chance(55) { per3d.insert(p.pid, *r.pick(&[0.5, 2.94, 2.95, 3.0, 8.7, 50.0])); }
        }
        let fg: HashSet<u32> = if r.chance(40) { [procs[r.below(n as u64) as usize].pid].into() } else { HashSet::new() };
        let fullscreen = r.chance(30);
        let running: Vec<u32> = alive.iter().copied().collect();
        let exe_of = |p: u32| procs.iter().find(|x| x.pid == p && alive.contains(&p)).map(|x| x.exe.to_string());
        let kn = |e: &str| known.contains(&e.to_ascii_lowercase()) && !ov.not_game(e);
        let got = judge.sample(now, &GameInputs { per3d: &per3d, exe_of: &exe_of, threshold: 3.0, jobs: &jobs, fg_tree: &fg, fullscreen, known: &kn, overrides: &ov, running: &running });
        let got: Vec<u32> = got.iter().map(|g| g.0).collect();
        // oracle (TASK): a candidate draws 3D at 3% as governor2 rounds it, outside our jobs and outside the never-a-game
        // lists (the owner's Never first, his Always overriding the built-in list); it is a game when he marked it one,
        // when it is fullscreen in front, when it is a known game, when its 3D run has lasted 60 s, or when it was
        // confirmed in this run (dips up to 15 s keep the run); a marked game is one while it runs (not in our jobs)
        let cand: Vec<u32> = per3d.iter().filter(|(p, v)| (**v * 10.0).round_ties_even() / 10.0 >= 3.0 && !jobs.contains(p))
            .filter(|(p, _)| exe_of(**p).is_some_and(|e| !ov.not_game(&e))).map(|(p, _)| *p).collect();
        // "sustained 3D" (TASK: detection needs real evidence) = the 3D run, read back
        // from the sample history, has lasted 60 s with no gap over 6 s between 3D samples
        // (seconds, not samples), and 3D on >= 85% of its samples; only a
        // CONFIRMED game keeps a dip of up to 15 s
        o.hist.push((now, cand.clone()));
        o.front.push(fg.clone());
        let idx = o.hist.len() - 1;
        let last_seen = |p: u32| o.hist.iter().rev().find(|h| h.1.contains(&p)).map(|h| h.0);
        let gone: Vec<u32> = o.conf.keys().copied().filter(|p| exe_of(*p).is_none() || last_seen(*p).is_none_or(|l| now - l > 15)).collect();
        for p in gone { o.conf.remove(&p); }
        let run = |p: u32| {
            let (mut j, mut start, mut hits) = (idx, idx, 1u64);
            while let Some(k) = (0..j).rev().find(|k| o.hist[*k].1.contains(&p)) {
                if o.hist[j].0 - o.hist[k].0 > 6 { break; }
                start = k; hits += 1; j = k;
            }
            // ...and in front while drawing for 60 s up to this reading, away for 25 s at most (15 s plus a late reading)
            let shown: Vec<u64> = (start..=idx).rev().filter(|k| o.hist[*k].1.contains(&p) && o.front[*k].contains(&p)).map(|k| o.hist[k].0).collect();
            let mut since = now;
            for s in &shown { if since - s > 25 { break; } since = *s; }
            shown.first() == Some(&now) && now - since >= 60 && hits * 100 >= 85 * (idx - start + 1) as u64
        };
        let mut want: Vec<u32> = Vec::new();
        for p in &cand {
            let e = exe_of(*p).unwrap();
            let why = if ov.verdict(&e) == Some(true) { Some("m") } else if fullscreen && fg.contains(p) { Some("f") } else if kn(&e) { Some("k") } else if o.conf.contains_key(p) { o.conf.get(p).copied() } else if run(*p) { Some("s") } else { None };
            if let Some(w) = why { o.conf.entry(*p).or_insert(w); want.push(*p); }
        }
        // base (ec69bde) had no judge: every 3D sample at the threshold was a game
        let base_g: Vec<u32> = { let mut b = cand.iter().copied().filter(|p| exe_of(*p).is_some_and(|e| !collectors::not_game(&e))).collect::<Vec<_>>(); b.sort(); b };
        for p in o.conf.keys() { if !want.contains(p) { want.push(*p); } }
        for p in &running { if !want.contains(p) && !jobs.contains(p) && exe_of(*p).is_some_and(|e| ov.verdict(&e) == Some(true)) { want.push(*p); } }
        want.sort();
        if got != want { t.bad(format!("judged: want {want:?} got {got:?}")); }
        if base_g != want { t.ord("judged: base took 3D alone as a game / had no games list or dip keep (TASK: real evidence plus the games list)"); }
        // games (detect_games, governor2's method): the candidates by the built-in list only
        let mut dg = collectors::detect_games(&per3d, &exe_of, 3.0, &jobs);
        dg.sort();
        let mut wd: Vec<u32> = per3d.iter().filter(|(p, v)| (**v * 10.0).round_ties_even() / 10.0 >= 3.0 && !jobs.contains(p)).filter(|(p, _)| exe_of(**p).is_some_and(|e| !collectors::not_game(&e))).map(|(p, _)| *p).collect();
        wd.sort();
        if dg != wd { t.bad(format!("detect_games: want {wd:?} got {dg:?}")); }
    }
}
// ---------- blips: one pid, samples every 1, 2 or 5 s, patterns at and around each threshold ----------
// (the program is in front all the time here; in front or not: collectors' own tests)
fn blips(t: &mut Tally) {
    let exe = |p: u32| Some(if p == 7 { "someapp.exe" } else { "x.exe" }.to_string());
    let ov = GameOverrides::default();
    let empty: HashSet<u32> = HashSet::new();
    let front: HashSet<u32> = HashSet::from([7]);
    let mut pats: Vec<(String, Box<dyn Fn(u64) -> bool>)> = Vec::new();
    for e in 2..=20u64 { pats.push((format!("blip every {e}s"), Box::new(move |s| s % e == 0))); }
    for len in [58u64, 59, 60, 61, 62] { pats.push((format!("steady {len}s"), Box::new(move |s| s < len))); }
    for off in [1u64, 2, 3] { for per in [3u64, 4, 5, 8] { pats.push((format!("{off} off every {per}"), Box::new(move |s| s % per >= off))); } }
    for dip in [13u64, 14, 15, 16, 17] { pats.push((format!("90 on, {dip} off, 40 on"), Box::new(move |s| s < 90 || s >= 90 + dip))); }
    for gap in 4..=9u64 { pats.push((format!("57 on, {gap} off"), Box::new(move |s| s % (57 + gap) < 57))); }
    for (name, on) in pats.iter().flat_map(|p| [1u64, 2, 5].map(|st| (format!("{} sampled every {st}s", p.0), st, &p.1))).map(|(n, st, f)| (n, (st, f))) {
        let (step, on) = on;
        let mut j = GameJudge::default();
        let mut o = Oracle::default();
        for s in (0..300u64).step_by(step as usize) {
            t.trials += 1;
            let m: BTreeMap<u32, f64> = if on(s) { [(7u32, 10.0)].into_iter().collect() } else { BTreeMap::new() };
            let got = !j.sample(s, &GameInputs { per3d: &m, exe_of: &exe, threshold: 3.0, jobs: &empty, fg_tree: &front, fullscreen: false, known: &|_| false, overrides: &ov, running: &[7] }).is_empty();
            let cand: Vec<u32> = m.keys().copied().collect();
            o.hist.push((s, cand.clone()));
            let idx = o.hist.len() - 1;
            if o.conf.contains_key(&7) && o.hist.iter().rev().find(|h| h.1.contains(&7)).is_none_or(|h| s - h.0 > 15) { o.conf.remove(&7); }
            let mut want = o.conf.contains_key(&7);
            if !cand.is_empty() && !want {
                let (mut jj, mut start, mut hits) = (idx, idx, 1u64);
                while let Some(k) = (0..jj).rev().find(|k| o.hist[*k].1.contains(&7)) {
                    if o.hist[jj].0 - o.hist[k].0 > 6 { break; }
                    start = k; hits += 1; jj = k;
                }
                if s - o.hist[start].0 >= 60 && hits * 100 >= 85 * (idx - start + 1) as u64 { o.conf.insert(7, "s"); want = true; }
            }
            if got != want { t.bad(format!("blips {name} at {s}s: want {want} got {got}")); }
            if on(s) != want { t.ord("blips: base took every 3D sample as a game, none between (TASK: sustained 3D)"); }
        }
    }
}

// ---------- the hold's staged release (governor::Release) against governor2.ps1:66-76 ----------
fn release(r: &mut Rng, t: &mut Tally) {
    use paceline::governor::{Release, RELEASE_TICK_SECS};
    let names = ["job.exe", "git.exe", "GIT.EXE", "cp.exe", "python.exe", "python3.exe", "pythonw.exe", "7z.exe", "xcopy.exe", "Robocopy.exe", "node.exe", "tar", "gitk.exe", "du.exe"];
    let n = *r.pick(&[0usize, 1, 2, 5, 14, 15, 16, 30, 277]);
    let held: Vec<(u32, String)> = (0..n).map(|_| (1000 + r.below(n as u64 * 2 + 1) as u32, r.pick(&names).to_string())).collect();
    let mut rel = Release::default();
    let mut now = 5_000u64;
    rel.start(&held, now);
    // governor2: relQ = non disk tools, then disk tools ($diskTool -match on ProcessName, whole name, any case), each once
    let tool = |e: &str| { let l = e.to_ascii_lowercase(); let s = l.strip_suffix(".exe").unwrap_or(&l).to_string(); ["cp", "git", "python", "python3", "du", "find", "robocopy", "rsync", "tar", "7z", "xcopy"].contains(&s.as_str()) };
    let mut q: Vec<u32> = Vec::new();
    for h in held.iter().filter(|h| !tool(&h.1)).chain(held.iter().filter(|h| tool(&h.1))) { if !q.contains(&h.0) { q.push(h.0); } }
    let mut dead: HashSet<u32> = HashSet::new();
    let (mut last_batch, mut released): (u64, Vec<u32>) = (now, Vec::new());
    let cancel_at = if r.chance(20) { Some(r.below(12)) } else { None };
    let base_all_at_once = q.len() > 1;
    for step in 0..400u64 {
        t.trials += 1;
        now += *r.pick(&[1u64, 1, 2, 4, 5, 6, 9]);
        if r.chance(5) && !q.is_empty() { dead.insert(*r.pick(&q)); }
        if cancel_at == Some(step) { rel.cancel(); q.clear(); }
        let idle = *r.pick(&[None, Some(0.0), Some(24.0), Some(25.0), Some(49.0), Some(50.0), Some(100.0)]);
        let got = rel.tick(now, idle, |p| !dead.contains(&p));
        let mut want = Vec::new();
        if !q.is_empty() && now >= last_batch + RELEASE_TICK_SECS {
            last_batch = now;
            let mut k = match idle { Some(d) if d >= 50.0 => 15, Some(d) if d >= 25.0 => 5, _ => 1 };
            while k > 0 && !q.is_empty() { let p = q.remove(0); if !dead.contains(&p) { want.push(p); k -= 1; } }
        }
        if got != want { t.bad(format!("release n={n} step {step}: want {want:?} got {got:?}")); }
        released.extend(got);
        if rel.active() != !q.is_empty() { t.bad(format!("release n={n}: active {} but governor2 queue {}", rel.active(), q.len())); }
    }
    let mut uniq = released.clone(); uniq.sort(); uniq.dedup();
    if uniq.len() != released.len() { t.bad(format!("release n={n}: a job resumed twice")); }
    if base_all_at_once { t.ord("release: base resumed every held job in one tick (governor2 v2.3 staged release)"); }
}

// ---------- update gate x hold x staged release, engine tick order ----------
// engine.rs: hold step (release.start on Some(false)) -> release block -> update gate
// (engine::update_waits + updater::apply_gate) -> restart_into_update (undo_all). Oracle (TASK +
// governor2 v2.3): the update never restarts the engine while a game runs, the hold holds or the
// release still has jobs queued; no tick resumes more than that tick's batch (15 / 5 / 1 by disk0
// idle), the restart's undo_all included; an asked update applies once all is quiet.
fn update_gate(r: &mut Rng, t: &mut Tally) {
    use paceline::actuate::FakeActuator;
    use paceline::governor::{Hold, Release};
    use paceline::safety::{Action, Target};
    use paceline::shadow::{Enforcer, Mode};
    let n = *r.pick(&[0u32, 1, 5, 15, 16, 30, 277]);
    let jobs: Vec<u32> = (1000..1000 + n).collect();
    let g1 = (10 + r.below(20), 0u64);
    let g1 = (g1.0, g1.0 + 1 + r.below(120));
    // a second game: none, during the quiet window, during the release, or long after
    let g2 = match r.below(4) { 0 => None, k => { let s = g1.1 + [0, 20, 70, 400][k as usize] + r.below(30); Some((s, s + 1 + r.below(60))) } };
    let game_on = |now: u64| (g1.0..g1.1).contains(&now) || g2.is_some_and(|g| (g.0..g.1).contains(&now));
    let click = match r.below(6) { 0 => None, 1 => Some(r.below(g1.0)), 2 => Some(g1.0 + r.below(g1.1 - g1.0)), 3 => Some(g1.1 + r.below(70)), k => Some(g1.1 + 60 + r.below(if k == 4 { 30 } else { 300 })) };
    let idle_pick = [None, Some(0.0), Some(24.0), Some(25.0), Some(49.0), Some(50.0), Some(100.0)];
    let mut enf = Enforcer::new(FakeActuator::default(), 1);
    let (mut hold, mut rel) = (Hold::default(), Release::default());
    let mut asked = false;
    let mut restarted = None;
    let mut quiet_since: Option<u64> = None;
    for now in 0..2000u64 {
        t.trials += 1;
        let on = game_on(now);
        asked |= click == Some(now);
        let step = hold.update_with(if on { vec![7u32] } else { vec![] }, false, |p| p == 7 && on, n > 0, now);
        let mut resumed = 0usize;
        match step {
            Some(false) => {
                let held: Vec<(u32, String)> = enf.open().iter().filter(|e| e.feature == "hold").map(|e| (e.pid, e.exe.clone())).collect();
                rel.start(&held, now);
            }
            _ if hold.holding => {
                for p in &jobs {
                    if !enf.open().iter().any(|e| e.pid == *p && e.feature == "hold") {
                        let tg = Target { pid: *p, exe: "job.exe".into(), same_user: true, own_job: true, writable: true, ..Default::default() };
                        enf.act(Mode::Live, "hold", &tg, Action::Suspend, "game", &[], now);
                    }
                }
            }
            _ => {}
        }
        let mut batch = 0usize;
        if rel.active() {
            if hold.holding {
                rel.cancel();
            } else if now >= rel.next_at {
                let idle = *r.pick(&idle_pick);
                batch = paceline::governor::release_batch(idle);
                for p in rel.tick(now, idle, |_| true) {
                    resumed += enf.undo_where(now, "staged", |e| e.pid == p && e.feature == "hold").len();
                }
                if !rel.active() {
                    resumed += enf.undo_where(now, "staged", |e| e.feature == "hold").len();
                }
            }
        }
        let queued = rel.queue.len();
        let base_gaming = on || hold.holding;
        let gaming = paceline::engine::update_waits(on, hold.holding, rel.active());
        if !on && !hold.holding && !rel.active() { quiet_since.get_or_insert(now); } else { quiet_since = None; }
        if asked && paceline::updater::apply_gate(true, true, gaming) == paceline::updater::Gate::Apply {
            let out = enf.undo_all(now, "restarting into the new version");
            if on || hold.holding || queued > 0 { t.bad(format!("update: restarted at {now} with game={on} holding={} queued={queued}", hold.holding)); }
            if !out.is_empty() { t.bad(format!("update: the restart at {now} resumed {} held jobs at once", out.len())); }
            restarted = Some(now);
        } else if asked && paceline::updater::apply_gate(true, true, base_gaming) == paceline::updater::Gate::Apply && queued > 1 {
            t.ord("update: base restarted into the update mid-release (undo_all resumed the queue at once)");
        }
        if resumed > batch {
            t.bad(format!("update: {resumed} jobs resumed in one tick at {now} (batch {batch})"));
        }
        if restarted.is_some() { break; }
        if asked && quiet_since.is_some_and(|q| now > q) { t.bad(format!("update: asked, all quiet since {:?}, not applied at {now}", quiet_since)); break; }
    }
    if asked && restarted.is_none() && !game_on(1999) { t.bad("update: asked and never applied".into()); }
}

// ---------- crash mid-hold: startup replay hands the hold to the staged release ----------
fn replay(r: &mut Rng, t: &mut Tally) {
    use paceline::actuate::FakeActuator;
    use paceline::shadow::{Enforcer, Entry};
    let n = *r.pick(&[0u32, 1, 2, 15, 16, 277]);
    let m = r.below(4) as u32;
    let now = 1_797_000_000u64;
    let row = |id: u64, pid: u32, f: &str, a: serde_json::Value| -> Entry {
        serde_json::from_value(serde_json::json!({"id": id, "ts": 1, "kind": "live", "feature": f, "pid": pid, "exe": "job.exe", "action": a, "reason": "r", "before": "0x20", "created": 5})).unwrap()
    };
    let mut journal: Vec<Entry> = (0..n).map(|i| row(1 + i as u64, 1000 + i, "hold", serde_json::json!("suspend"))).collect();
    for i in 0..m { journal.push(row(5000 + i as u64, 5000 + i, "rules", serde_json::json!({"priority": "high"}))); }
    // the reopened hold already closed by an undo row in the journal (half of the time, for one row)
    if n > 0 && r.chance(50) { let mut u = row(9000, 1000, "hold", serde_json::json!("suspend")); u.kind = "undo".into(); u.undo_of = Some(1); journal.push(u); }
    let closed = journal.iter().filter(|e| e.kind == "undo").count();
    let ac: Vec<String> = if r.chance(30) { vec!["vgk".into()] } else { vec![] };
    let running: Vec<String> = if !ac.is_empty() && r.chance(50) { ac.clone() } else { vec![] };
    let mut enf = Enforcer::new(FakeActuator::default(), 10);
    t.trials += 1;
    let (out, pending, held) = paceline::engine::startup_replay(&mut enf, &journal, &ac, &running, &Default::default(), now, |_, _| {});
    let want_held = n as usize - closed;
    if out.iter().any(|e| e.feature == "hold") { t.bad(format!("replay: {} hold rows undone at start", out.iter().filter(|e| e.feature == "hold").count())); }
    if held.len() != want_held { t.bad(format!("replay: {} held handed to the release, want {want_held}", held.len())); }
    let rules = out.len() + pending.as_ref().map_or(0, |p| p.1.len());
    if rules != m as usize { t.bad(format!("replay: {rules} rule rows replayed or deferred, want {m}")); }
    if want_held > 1 { t.ord("replay: base undid every hold row at start, all at once"); }
    let mut rel = paceline::governor::Release::default();
    rel.start(&held, now);
    let mut s = now;
    while rel.active() && s < now + 100_000 {
        s += 1;
        t.trials += 1;
        if s >= rel.next_at {
            let idle = *r.pick(&[None, Some(10.0), Some(30.0), Some(80.0)]);
            let k = paceline::governor::release_batch(idle);
            let mut got = 0;
            for p in rel.tick(s, idle, |_| true) { got += enf.undo_where(s, "staged", |e| e.pid == p && e.feature == "hold").len(); }
            if got > k { t.bad(format!("replay: {got} resumed in one tick (batch {k})")); }
        }
    }
    let left = enf.open().iter().filter(|e| e.feature == "hold").count();
    if left != 0 { t.bad(format!("replay: {left} hold rows still open after the release")); }
}

// ---------- one "same exe" rule: games list write, verdict, games view, known games, disk tools ----------
// Oracle (TASK: "Always a game" / "Never a game" per process, overrides persist in config and win over
// detection; names case-insensitive, ".exe" optional): after any sequence of `games always|never|auto <spelling>`,
// each exe is on at most one list once, its verdict and the games view's override are the LAST choice made under
// any spelling of it, Paceline's own names are never a game, and every reader treats all spellings alike.
fn exe_names(r: &mut Rng, t: &mut Tally) {
    use paceline::config::GamesCfg;
    use paceline::collectors::{exe_key, same_exe, GameOverrides};
    let sp = ["foo", "Foo", "FOO", "foo.exe", "Foo.EXE", "FOO.exe", "foo.Exe", " foo.exe ", "foo.exe ", " FOO"];
    let other = ["bar.exe", "BAR", "foo.ex", "fo.exe", "foo.exe.exe", "foobar.exe", "paceline.exe", "PacelineApp.EXE"];
    let bad = ["", " ", "a\\foo.exe", "c:/Apps/x.exe", "*.exe", "fo?.exe"];
    let stem_of = |s: &str| { let l = s.trim().to_ascii_lowercase(); l.strip_suffix(".exe").map(|x| x.to_string()).unwrap_or(l) };
    // seeded: random op sequences over spellings of two exes and look-alikes
    let mut g = GamesCfg::default();
    let mut last: HashMap<String, &str> = HashMap::new();
    let steps = 1 + r.below(12);
    for _ in 0..steps {
        t.trials += 1;
        let pick_bad = r.chance(8);
        let name = if pick_bad { r.pick(&bad).to_string() } else if r.chance(60) { r.pick(&sp).to_string() } else { r.pick(&other).to_string() };
        let how = *r.pick(&["always", "never", "auto"]);
        let res = g.set(&name, how);
        let want_err = name.trim().is_empty() || name.contains(['\\', '/', '*', '?']);
        if res.is_err() != want_err { t.bad(format!("games set {how} {name:?}: err={} want err={want_err}", res.is_err())); continue; }
        if res.is_ok() { last.insert(stem_of(&name), how); }
        // each exe at most once over both lists
        let mut seen: HashSet<String> = HashSet::new();
        for n in g.always.iter().chain(g.never.iter()) {
            if !seen.insert(stem_of(n)) { t.bad(format!("games: {n:?} listed twice after {how} {name:?}: always={:?} never={:?}", g.always, g.never)); }
        }
        let ov = GameOverrides { always: g.always.clone(), never: g.never.clone() };
        let mut st = paceline::engine::EngineState::default();
        let list = paceline::engine::games_list(&st, &g, &[]);
        for s in sp.iter().chain(other.iter()) {
            let stem = stem_of(s);
            let own = stem.starts_with("paceline");
            let want = if own { Some(false) } else { match last.get(&stem).copied() { Some("always") => Some(true), Some("never") => Some(false), _ => None } };
            let got = ov.verdict(s);
            if got != want { t.bad(format!("verdict({s:?}) want {want:?} got {got:?} (always={:?} never={:?})", g.always, g.never)); }
            if own { continue; }
            let row = list["games"].as_array().unwrap().iter().find(|x| stem_of(x["exe"].as_str().unwrap_or("")) == stem).map(|x| x["override"].clone());
            let wrow = match want { Some(true) => serde_json::json!("always"), Some(false) => serde_json::json!("never"), None => serde_json::Value::Null };
            if row.clone().unwrap_or(serde_json::Value::Null) != wrow { t.bad(format!("games view {s:?}: override {row:?} want {wrow}")); }
        }
        // known games: noted under one spelling, known under every spelling of it
        let a = *r.pick(&sp);
        paceline::engine::note_games(&mut st.games_seen, &[(a.to_string(), "sustained 3D")], 5);
        for s in sp { if !paceline::engine::known_game(&st.games_seen, s) { t.bad(format!("known_game({s:?}) after noting {a:?}")); } }
        for s in ["bar.exe", "foo.ex", "foo.exe.exe"] { if paceline::engine::known_game(&st.games_seen, s) { t.bad(format!("known_game({s:?}) after noting {a:?}")); } }
        if st.games_seen.len() != 1 { t.bad(format!("note_games: {} keys for one exe", st.games_seen.len())); }
    }
    // enumerated: same_exe / exe_key / disk tools over every pair of spellings
    for a in sp.iter().chain(other.iter()) {
        for b in sp.iter().chain(other.iter()) {
            t.trials += 1;
            let want = stem_of(a) == stem_of(b);
            if same_exe(a, b) != want { t.bad(format!("same_exe({a:?}, {b:?}) want {want}")); }
            if (exe_key(a) == exe_key(b)) != want { t.bad(format!("exe_key({a:?}) vs ({b:?}) want equal={want}")); }
        }
    }
    for (n, want) in [("git", true), ("GIT.EXE", true), (" git.exe ", true), ("Robocopy.exe", true), ("gitk.exe", false), ("git.exe.exe", false), ("python3.EXE", true)] {
        t.trials += 1;
        if paceline::governor::is_disk_tool(n) != want { t.bad(format!("is_disk_tool({n:?}) want {want}")); }
    }
    // session compare: ours and governor2's name for the same game agree whatever the spelling
    for (o, gv) in [("Foo.EXE", "foo.exe"), ("foo.exe", "FOO.exe"), (" foo.exe", "foo.exe")] {
        t.trials += 1;
        let mut c = collectors::SessionCompare::with_min_secs(0);
        for s in 0..5u64 { c.sample(s, &[o.to_string()], Some(gv)); }
        let row = c.finish(10).unwrap();
        if row["disagree"].as_u64() != Some(0) { t.bad(format!("session compare {o:?} vs {gv:?}: disagree {}", row["disagree"])); }
    }
    t.ord("games: base had no games list (TASK: Always a game / Never a game overrides)");
}

// ---------- known_game: what counts as "a known game" for GameJudge ----------
fn known(t: &mut Tally) {
    use paceline::engine::{known_game, GameSeen};
    let mut seen = std::collections::BTreeMap::new();
    let g = |why: &str| GameSeen { exe: "X".into(), why: why.into(), first: 1, last: 2 };
    seen.insert("pathofexile.exe".to_string(), g("sustained 3D"));
    seen.insert("eldenring.exe".to_string(), g("fullscreen in front, drawing 3D"));
    seen.insert("marked.exe".to_string(), g("you marked it a game"));
    seen.insert("again.exe".to_string(), g("a known game, drawing 3D"));
    for (e, want) in [("PathOfExile.exe", true), ("pathofexile.exe", true), ("eldenring.exe", true), ("marked.exe", false), ("again.exe", true), ("someapp.exe", false), ("", false)] {
        t.trials += 1;
        if known_game(&seen, e) != want { t.bad(format!("known_game({e}) want {want}")); }
    }
    t.trials += 1;
    if known_game(&std::collections::BTreeMap::new(), "pathofexile.exe") { t.bad("known_game on an empty list".into()); }
}

// python's names (governor2 notGame python[0-9.]* plus the py launcher's -64 / -32): our jobs, never games
fn names(t: &mut Tally) {
    let cases: &[(&str, bool)] = &[("python.exe", true), ("python3.exe", true), ("python3.13.exe", true), ("python3-64.exe", true), ("pythonw3.13-32.exe", true), ("pythonw.exe", true),
        ("pythonista_game.exe", false), ("python_game.exe", false), ("PathOfExile.exe", false), ("py.exe", true), ("paceline.exe", true), ("", true)];
    for (n, want) in cases {
        t.trials += 1;
        let got = collectors::not_game(n);
        if got != *want && !n.is_empty() { t.bad(format!("not_game({n}) want {want} got {got}")); }
    }
}

// ---------- helper folders: prune(base, keep) (memsvc remove_helper_dirs before; a new file: the TASK is the oracle) ----------
fn junction(link: &Path, target: &Path) -> bool {
    std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}
fn prune(r: &mut Rng, t: &mut Tally, root: &Path, i: u64, with_links: bool) {
    t.trials += 1;
    let base = root.join(format!("b{i}"));
    let outside = root.join(format!("o{i}"));
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("precious.txt"), "x").unwrap();
    let pre = paceline::util::HELPER_DIR_PREFIX;
    let mut helper_dirs: Vec<PathBuf> = Vec::new();
    let mut stays: Vec<PathBuf> = Vec::new();
    let k = r.below(5);
    for j in 0..k {
        let p = base.join(format!("{pre}{:016x}", r.next() ^ j));
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("paceline-memsvc.exe"), "exe").unwrap();
        if r.chance(50) { std::fs::create_dir_all(p.join("sub").join("deep")).unwrap(); std::fs::write(p.join("sub").join("deep").join("f"), "y").unwrap(); }
        helper_dirs.push(p);
    }
    for other in ["Other", "PacelineHelperX", "pacelinehelper-lower", "Windows"] { if r.chance(40) { let p = base.join(other); std::fs::create_dir_all(&p).unwrap(); stays.push(p); } }
    if r.chance(30) { let p = base.join(format!("{pre}file.txt")); std::fs::write(&p, "f").unwrap(); stays.push(p); }
    let mut link = None;
    if with_links && r.chance(70) {
        let l = base.join(format!("{pre}link{i}"));
        if junction(&l, &outside) { link = Some(l); }
    }
    // keep: none, one of the helper folders (as the service config spells it: same, other case, trailing
    // separator, forward slashes), or a folder that is not there
    let keep: Option<PathBuf> = match r.below(6) {
        0 => None,
        1 => Some(base.join(format!("{pre}0000000000000000"))),
        _ if !helper_dirs.is_empty() => {
            let h = helper_dirs[r.below(helper_dirs.len() as u64) as usize].clone();
            let s = h.to_string_lossy().to_string();
            Some(PathBuf::from(match r.below(4) { 0 => s, 1 => s.to_uppercase(), 2 => format!("{s}\\"), _ => s.replace('\\', "/") }))
        }
        _ => None,
    };
    paceline::helper_install::prune(&base, keep.as_deref());
    let same = |a: &Path, b: &Path| a.to_string_lossy().replace('/', "\\").trim_end_matches('\\').eq_ignore_ascii_case(b.to_string_lossy().replace('/', "\\").trim_end_matches('\\'));
    for h in &helper_dirs {
        let kept = keep.as_deref().is_some_and(|k| same(k, h));
        let exists = h.join("paceline-memsvc.exe").exists();
        if kept && !exists { t.bad(format!("prune removed the folder the service starts ({:?})", keep)); }
        if !kept && h.exists() { t.bad("prune left an old helper folder".into()); }
    }
    for s in &stays { if !s.exists() { t.bad(format!("prune removed {}", s.file_name().unwrap().to_string_lossy())); } }
    if !outside.join("precious.txt").exists() { t.bad("prune followed a link and emptied its target".into()); }
    if let Some(l) = link { if std::fs::symlink_metadata(&l).is_ok() && keep.as_deref().is_none_or(|k| !same(k, &l)) { t.bad("prune left a helper-named link".into()); } }
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&outside);
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let scratch = PathBuf::from(a.get(1).cloned().unwrap_or_else(|| std::env::temp_dir().join("h1").to_string_lossy().into()));
    let seed = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0x9E3779B97F4A7C15u64);
    let mut r = Rng(seed);
    let mut t = Tally::default();
    // enumerated: empty, one line of each kind, each kind after a hold, each kind after a release
    let kinds = [K::Start, K::Hold, K::Again, K::Over, K::Release, K::Light, K::LightResume, K::Stop, K::Noise];
    gov2(&mut r, &mut t, vec![], false);
    for a in kinds { for b in kinds { for c in kinds {
        let mut v = Vec::new();
        for k in [a, b, c] { let (l, g) = line(&mut r, k); v.push((k, g, l)); }
        let crlf = r.chance(50);
        gov2(&mut r, &mut t, v, crlf);
    } } }
    // random: valid governor2 sequences (its branch guards) and free ones
    for i in 0..20_000u64 {
        let n = r.below(14) as usize;
        let mut v = Vec::new();
        let mut st = 0u8;
        for _ in 0..n {
            let k = if i % 2 == 0 { *r.pick(&kinds) } else {
                *r.pick(match st { 0 => &[K::Hold, K::Light, K::LightResume, K::Start, K::Stop, K::Noise][..], 1 => &[K::Release, K::Start, K::Stop, K::Light][..], _ => &[K::Again, K::Over, K::Start, K::Stop][..] })
            };
            st = match k { K::Hold | K::Again => 1, K::Release => 2, K::Over | K::Start | K::Stop => 0, _ => st };
            let (l, g) = line(&mut r, k);
            v.push((k, g, l));
        }
        let crlf = r.chance(30);
        gov2(&mut r, &mut t, v, crlf);
    }
    names(&mut t);
    for _ in 0..3000 { judged(&mut r, &mut t); }
    blips(&mut t);
    for _ in 0..3000 { release(&mut r, &mut t); }
    for _ in 0..3000 { update_gate(&mut r, &mut t); }
    for _ in 0..600 { replay(&mut r, &mut t); }
    for _ in 0..3000 { exe_names(&mut r, &mut t); }
    known(&mut t);
    std::fs::create_dir_all(&scratch).unwrap();
    for i in 0..400u64 { prune(&mut r, &mut t, &scratch, i, i < 40); }
    let unordered: u64 = t.unordered.values().sum();
    for (k, v) in &t.ordered { println!("ordered  {v:>7}  {k}"); }
    for (k, v) in t.unordered.iter().take(25) { println!("UNORDERED {v:>6}  {k}"); }
    println!("HARNESS probes/h1-handover-harness.ps1 trials={} divergences={unordered}", t.trials);
    std::process::exit(if unordered == 0 { 0 } else { 1 });
}