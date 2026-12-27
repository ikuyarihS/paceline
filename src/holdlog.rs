//! Paceline's pauses of your own jobs, written as plain lines into a log file that other tools read (`hold.log_file`), in the
//! form governor2 used, so a tool that waits on a job can tell "paused" from "hung". One start line says the lines
//! after it are Paceline's; every line but that one and the stop line carries `(paceline`.
use crate::{jobs, shadow::Entry};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Readers look at the newest 64 to 512 KB only: the start line is written again after this much, or half a day.
const MARK_BYTES: usize = 40_000;
const MARK_SECS: u64 = 43_200;
/// One reader looks back 10 minutes: jobs paused for longer are named again.
const AGAIN_SECS: u64 = 300;
/// Lines that could not be written yet (another program holds the file) wait, up to this much.
const WAITING_MAX: usize = 64_000;

#[derive(Default)]
pub struct HoldLog {
    /// Some = started: our start line is out.
    file: Option<PathBuf>,
    game: BTreeMap<(u32, u64), u64>,
    /// paused since, last named at
    named: BTreeMap<(u32, u64), (u64, u64)>,
    marked_at: u64,
    bytes: usize,
    waiting: String,
    /// The file's length after our last look: any other means that somebody else wrote.
    len: u64,
    /// The end lines of a stop that could not be written.
    left: Option<(PathBuf, String)>,
    ask_at: u64,
    pub error: Option<String>,
}

/// What the lines say besides the journal's open rows.
pub struct Why<'a> {
    pub by_file: bool,
    pub game: &'a str,
}

/// One word: a space, a comma, a colon or a # in a program's name would break the readers' patterns.
fn word(exe: &str) -> String {
    let n = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe);
    let w: String = n.chars().map(|c| if c.is_ascii_graphic() && !",#:()=".contains(c) { c } else { '_' }).collect();
    if w.is_empty() { "unknown".into() } else { w }
}

/// `text` without Paceline's own lines; None when the log is Paceline's now (its start line is the newest `governor`
/// line): whoever wrote before it is gone. Paceline's stop line proves nothing: governor2 may have started just before it.
pub fn without_ours(text: &str) -> Option<String> {
    let said = |l: &str| l.split_once(' ').map(|x| x.1.trim_end().to_string()).unwrap_or_default();
    if text.lines().rev().map(said).find(|l| l.starts_with("governor ") && l != "governor paceline stop").is_some_and(|l| l.starts_with("governor paceline")) {
        return None;
    }
    Some(text.lines().filter(|l| !said(l).starts_with("governor paceline") && !l.contains(" (paceline")).map(|l| format!("{l}\n")).collect())
}

/// Somebody else's `governor` line is the newest one, or the file is gone: the readers no longer count our lines.
fn taken(f: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut b = Vec::new();
    let read = std::fs::File::open(f).and_then(|mut f| {
        let from = f.metadata()?.len().saturating_sub(65_536);
        f.seek(SeekFrom::Start(from))?;
        f.read_to_end(&mut b)
    });
    read.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) || read.is_ok() && without_ours(&String::from_utf8_lossy(&b)).is_some()
}

fn append(f: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).create(true).open(f)?.write_all(text.as_bytes())
}

impl HoldLog {
    /// Once per sample. `file` None = switched off: everything is closed. `governor2` = it runs beside us and writes this
    /// log itself: nothing is written, and its own start line has closed what was open. `runs` asks for its process, once
    /// before the first line.
    pub fn tick(&mut self, now: u64, file: Option<&Path>, governor2: bool, runs: impl FnOnce() -> bool, open: &[Entry], why: Why) {
        if self.file.is_some() && self.file.as_deref() != file {
            self.stop(now);
        }
        if let Some((f, text)) = self.left.take() {
            if taken(&f) || append(&f, &text).is_ok() {
                self.error = None;
            } else {
                let same = file == Some(f.as_path());
                self.left = Some((f, text));
                if same {
                    return;
                }
            }
        }
        let Some(file) = file else { return };
        // governor2 came, and maybe went, between two samples: start afresh, every open pause is named again
        if self.lost(file) {
            *self = HoldLog::default();
        }
        if governor2 {
            *self = HoldLog { ask_at: now + 30, ..Default::default() };
            return;
        }
        if self.file.is_none() {
            if now < self.ask_at {
                return;
            }
            if runs() {
                self.ask_at = now + 30;
                return;
            }
            self.file = Some(file.into());
            self.len = std::fs::metadata(file).map_or(0, |m| m.len());
            self.mark(now);
        }
        let paused = |game: bool| open.iter().filter(move |e| e.action == crate::safety::Action::Suspend && (e.feature == "hold") == game);
        let key = |e: &Entry| (e.pid, e.created);
        // what ended first, then what began: a job may go from one kind of pause to the other in one sample
        let before = self.named.len();
        let longest = self.named.iter().filter(|(k, _)| !paused(false).any(|e| key(e) == **k)).map(|x| x.1.0).min();
        self.named.retain(|k, _| paused(false).any(|e| key(e) == *k));
        if let Some(t) = longest {
            self.line(now, &format!("RESUME {} procs (paceline, held {}s, {} still held)", before - self.named.len(), now.saturating_sub(t), self.named.len()));
        }
        if !self.game.is_empty() && paused(true).next().is_none() {
            self.game_over(now);
        }
        let fresh = self.game.is_empty();
        for e in paused(true) {
            self.game.entry(key(e)).or_insert(now);
        }
        if fresh && !self.game.is_empty() {
            let game = if why.game.is_empty() { String::new() } else { word(why.game) + ".exe" };
            self.line(now, &format!("SUSPEND {} procs GAME (paceline flag={} game={game})", self.game.len(), if why.by_file { "True" } else { "False" }));
        }
        // each job by its own clock: other jobs' short pauses must not put off a long one's
        let new: Vec<&Entry> = paused(false).filter(|e| self.named.get(&key(e)).is_none_or(|t| now >= t.1 + AGAIN_SECS)).collect();
        if !new.is_empty() {
            let mut kinds: Vec<&str> = new.iter().map(|e| if e.feature == jobs::DISK { "busy disk" } else if e.feature == jobs::MEMORY || e.feature == crate::startlimit::START { "low memory" } else { "busy PC" }).collect();
            kinds.sort_unstable();
            kinds.dedup();
            let list: Vec<String> = new.iter().map(|e| format!("{} {} <={}s", e.pid, word(&e.exe), if e.feature == jobs::DISK { jobs::DISK_PAUSE_MS / 1000 } else if e.feature == crate::startlimit::START { 90 } else { 600 })).collect();
            self.line(now, &format!("SUSPEND disk0 (paceline, {}): {}", kinds.join(" and "), list.join(", ")));
            for e in new {
                self.named.entry(key(e)).or_insert((now, now)).1 = now;
            }
        }
        // a start line closes every open pause for the readers, so only while nothing is paused
        if self.game.is_empty() && self.named.is_empty() && (now >= self.marked_at + MARK_SECS || self.bytes >= MARK_BYTES) {
            self.mark(now);
        }
        self.write();
    }

    /// Everything was let go: the engine stops, restarts into an update, or the hold was switched off.
    pub fn stop(&mut self, now: u64) {
        let Some(file) = self.file.clone() else { return };
        if self.lost(&file) {
            *self = HoldLog::default();
            return;
        }
        if !self.named.is_empty() {
            let t = self.named.values().map(|t| t.0).min().unwrap_or(now);
            self.line(now, &format!("RESUME {} procs (paceline, held {}s, 0 still held)", self.named.len(), now.saturating_sub(t)));
        }
        if !self.game.is_empty() {
            self.game_over(now);
        }
        self.line(now, "governor paceline stop");
        self.write();
        for _ in 0..3 {
            if self.waiting.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            self.write();
        }
        let left = Some((file, std::mem::take(&mut self.waiting))).filter(|x| !x.1.is_empty());
        *self = HoldLog { left, error: self.error.take(), ..Default::default() };
    }

    /// Somebody else wrote since our last look, and the log is theirs now.
    fn lost(&mut self, file: &Path) -> bool {
        let len = std::fs::metadata(file).map_or(0, |m| m.len());
        if self.file.is_none() || len == self.len {
            return false;
        }
        self.len = len;
        taken(file)
    }

    fn game_over(&mut self, now: u64) {
        let t = self.game.values().min().copied().unwrap_or(now);
        self.line(now, &format!("RESUME {} procs GAME over (paceline, held {}s)", self.game.len(), now.saturating_sub(t)));
        self.game.clear();
    }
    fn mark(&mut self, now: u64) {
        self.line(now, &format!("governor paceline {} start pid={}", env!("CARGO_PKG_VERSION"), std::process::id()));
        (self.marked_at, self.bytes) = (now, 0);
    }
    fn line(&mut self, now: u64, what: &str) {
        let s = (now as i64 + crate::util::local_offset_secs(now)).rem_euclid(86_400);
        let l = format!("{:02}:{:02}:{:02} {what}\r\n", s / 3600, s / 60 % 60, s % 60);
        self.bytes += l.len();
        self.waiting += &l;
    }
    /// All waiting lines in one write; what cannot be written now is tried again with the next sample.
    fn write(&mut self) {
        let Some(f) = self.file.as_ref().filter(|_| !self.waiting.is_empty()) else { return };
        match append(f, &self.waiting) {
            Ok(()) => {
                self.len += self.waiting.len() as u64;
                self.waiting.clear();
                self.error = None;
            }
            Err(e) => {
                self.error = Some(format!("{}: {e}", f.display()));
                if self.waiting.len() > WAITING_MAX {
                    // lines are missing now: the readers start afresh from a new start line, then every pause is named again
                    let (file, error) = (self.file.take(), self.error.take());
                    *self = HoldLog { file, error, ..Default::default() };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::Action;

    fn row(pid: u32, exe: &str, feature: &str) -> Entry {
        Entry { id: pid as u64, ts: 0, kind: "live".into(), feature: feature.into(), pid, exe: exe.into(), action: Action::Suspend, reason: String::new(), before: String::new(), undo_of: None, created: 7 }
    }
    struct Log(PathBuf);
    impl Log {
        fn new(n: &str) -> Self {
            let f = std::env::temp_dir().join(format!("pl-holdlog-{n}-{}.log", std::process::id()));
            let _ = std::fs::remove_file(&f);
            Log(f)
        }
        /// the lines without their time
        fn said(&self) -> Vec<String> {
            std::fs::read_to_string(&self.0).unwrap_or_default().lines().map(|l| {
                assert!(l.is_ascii() && l.as_bytes()[2] == b':' && l.as_bytes()[5] == b':' && l.as_bytes()[8] == b' ', "{l}");
                l[9..].to_string()
            }).collect()
        }
    }
    impl Drop for Log {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    const NO: Why = Why { by_file: false, game: "" };
    fn start() -> String {
        format!("governor paceline {} start pid={}", env!("CARGO_PKG_VERSION"), std::process::id())
    }

    #[test]
    fn a_game_and_a_busy_disk_are_written_as_the_readers_expect() {
        let l = Log::new("lines");
        let mut h = HoldLog::default();
        let f = Some(l.0.as_path());
        h.tick(1000, f, false, || false, &[], NO);
        let (a, b) = (row(12, "My Tool, v#2.exe", jobs::DISK), row(13, "git.exe", jobs::DISK));
        h.tick(1010, f, false, || panic!("asked once only"), &[a.clone(), b.clone()], NO);
        h.tick(1011, f, false, || false, &[a.clone(), b.clone()], NO);
        h.tick(1030, f, false, || false, &[b], NO);
        // the last one goes from the disk hold to the game hold in one sample
        let g = [row(13, "git.exe", "hold"), row(14, "node.exe", "hold")];
        h.tick(1040, f, false, || false, &g, Why { by_file: false, game: "Path Of Exile.exe" });
        h.tick(1050, f, false, || false, &g[..1], NO);
        h.tick(1169, f, false, || false, &[], NO);
        h.tick(1200, f, false, || false, &g, Why { by_file: true, game: "" });
        h.stop(1210);
        h.stop(1211);
        assert_eq!(l.said(), [
            start().as_str(),
            "SUSPEND disk0 (paceline, busy disk): 12 My_Tool__v_2 <=30s, 13 git <=30s",
            "RESUME 1 procs (paceline, held 20s, 1 still held)",
            "RESUME 1 procs (paceline, held 30s, 0 still held)",
            "SUSPEND 2 procs GAME (paceline flag=False game=Path_Of_Exile.exe)",
            "RESUME 2 procs GAME over (paceline, held 129s)",
            "SUSPEND 2 procs GAME (paceline flag=True game=)",
            "RESUME 2 procs GAME over (paceline, held 10s)",
            "governor paceline stop",
        ]);
    }

    #[test]
    fn the_start_line_comes_again_only_while_nothing_is_paused() {
        let l = Log::new("mark");
        let mut h = HoldLog::default();
        let f = Some(l.0.as_path());
        let job = [row(5, "cp.exe", jobs::MEMORY)];
        h.tick(1000, f, false, || false, &job, NO);
        h.tick(1000 + MARK_SECS, f, false, || false, &job, NO);
        assert_eq!(l.said(), [start().as_str(), "SUSPEND disk0 (paceline, low memory): 5 cp <=600s", "SUSPEND disk0 (paceline, low memory): 5 cp <=600s"], "a long pause is named again, no start line in it");
        h.tick(1001 + MARK_SECS, f, false, || false, &[], NO);
        assert_eq!(l.said()[3..], [format!("RESUME 1 procs (paceline, held {}s, 0 still held)", MARK_SECS + 1), start()]);
    }

    #[test]
    fn governor2_beside_us_or_switched_off_or_a_locked_file() {
        let l = Log::new("other");
        let mut h = HoldLog::default();
        let f = Some(l.0.as_path());
        let job = [row(5, "cp.exe", jobs::DISK)];
        h.tick(1000, None, false, || false, &job, NO);
        h.tick(1000, f, false, || true, &job, NO);
        h.tick(1001, f, false, || panic!("asked every 30 s at most"), &job, NO);
        assert!(!l.0.exists(), "nothing is written while governor2 runs or no file is set");
        h.tick(1030, f, false, || false, &job, NO);
        h.tick(1031, f, true, || true, &job, NO);
        h.tick(1070, f, false, || false, &[], NO);
        h.tick(1071, None, false, || false, &[], NO);
        assert_eq!(l.said(), [start().as_str(), "SUSPEND disk0 (paceline, busy disk): 5 cp <=30s", start().as_str(), "governor paceline stop"]);
        // no such folder yet: the lines wait and come out in order
        let d = std::env::temp_dir().join(format!("pl-holdlog-dir-{}", std::process::id()));
        let g = d.join("x.log");
        let mut h = HoldLog::default();
        h.tick(1000, Some(&g), false, || false, &job, NO);
        assert!(h.error.is_some());
        std::fs::create_dir_all(&d).unwrap();
        h.tick(1010, Some(&g), false, || false, &[], NO);
        let n = std::fs::read_to_string(&g).unwrap().lines().count();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(n == 3 && h.error.is_none(), "{n} {:?}", h.error);
    }

    #[test]
    fn our_own_lines_are_never_governor2s() {
        let g2 = "10:00:00 governor v2.6 start pid=4\r\n10:00:01 SUSPEND disk0 idle 5%: 12 paceline <=30s\r\n";
        let ours = "10:01:00 governor paceline 0.4.6 start pid=5\r\n10:01:01 SUSPEND 2 procs GAME (paceline flag=False game=x.exe)\r\n";
        assert_eq!(without_ours(g2).unwrap(), g2.replace('\r', ""));
        assert_eq!(without_ours(&format!("{g2}{ours}")), None);
        assert_eq!(without_ours(&format!("{ours}10:02:00 governor paceline stop\r\n")), None);
        let back = without_ours(&format!("{ours}{g2}")).unwrap();
        assert!(!back.contains("GAME") && back.contains("12 paceline <=30s"), "{back}");
    }

    #[test]
    fn a_long_pause_is_named_again_beside_short_ones() {
        let l = Log::new("long");
        let mut h = HoldLog::default();
        let f = Some(l.0.as_path());
        let (long, short) = (row(15, "cp.exe", jobs::MEMORY), row(16, "git.exe", jobs::DISK));
        for t in 0..1500u64 {
            let open = if t % 240 < 30 { vec![long.clone(), short.clone()] } else { vec![long.clone()] };
            h.tick(1000 + t, f, false, || false, &open, NO);
        }
        let named = l.said().iter().filter(|x| x.contains("15 cp <=600s")).count();
        assert_eq!(named, 5, "at 0, 300, 600, 900 and 1200 s: {:?}", l.said());
    }

    #[test]
    fn governor2_that_came_and_went_between_two_samples() {
        let l = Log::new("blink");
        let mut h = HoldLog::default();
        let f = Some(l.0.as_path());
        let g = [row(14, "node.exe", "hold")];
        h.tick(1000, f, false, || false, &g, NO);
        append(&l.0, "10:00:00 somebody's note\r\n").unwrap();
        h.tick(1001, f, false, || panic!("a note is not a governor"), &g, NO);
        append(&l.0, "10:00:00 governor v2.6 start pid=4\r\n10:00:00 governor stop\r\n").unwrap();
        h.tick(1002, f, false, || false, &g, NO);
        let held = "SUSPEND 1 procs GAME (paceline flag=False game=)";
        assert_eq!(l.said()[5..], [start().as_str(), held]);
        // deleted: begun again
        std::fs::remove_file(&l.0).unwrap();
        h.tick(1003, f, false, || false, &g, NO);
        assert_eq!(l.said(), [start().as_str(), held]);
        // it stays: nothing of ours comes after its start line, not even at our stop
        append(&l.0, "10:00:00 governor v2.6 start pid=4\r\n").unwrap();
        h.stop(1004);
        assert!(l.said().last().unwrap().contains("v2.6 start"));
        assert!(without_ours("10:00:00 governor paceline 0.4.6 start pid=5\n10:00:01 governor v2.6 start pid=4\n10:00:02 governor paceline stop\n").is_some());
    }

    #[test]
    fn the_end_of_a_pause_outlives_a_locked_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let l = Log::new("locked");
        let mut h = HoldLog::default();
        let f = Some(l.0.as_path());
        let g = [row(14, "node.exe", "hold")];
        h.tick(1000, f, false, || false, &g, NO);
        let lock = std::fs::OpenOptions::new().read(true).share_mode(1).open(&l.0).unwrap();
        h.tick(1001, None, false, || false, &[], NO);
        h.tick(1002, f, false, || false, &g, NO);
        assert!(h.error.is_some() && l.said().len() == 2);
        drop(lock);
        h.tick(1003, None, false, || false, &[], NO);
        assert_eq!(l.said()[2..], ["RESUME 1 procs GAME over (paceline, held 1s)", "governor paceline stop"]);
        assert!(h.error.is_none());
        // governor2 took the log while they waited: they are dropped
        h.tick(1010, f, false, || false, &g, NO);
        let lock = std::fs::OpenOptions::new().read(true).share_mode(1).open(&l.0).unwrap();
        h.tick(1011, None, false, || false, &[], NO);
        drop(lock);
        append(&l.0, "10:00:00 governor v2.6 start pid=4\r\n").unwrap();
        h.tick(1012, None, false, || false, &[], NO);
        assert!(l.said().last().unwrap().contains("v2.6 start") && h.left.is_none());
    }
}
