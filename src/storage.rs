//! Bounded data store: JSONL files per kind and day (`<kind>-YYYY-MM-DD.jsonl`). Bulk writes
//! (samples, meter, events) are batched in RAM and flushed every 60 s, every 120 s while a game
//! runs (samples keep flowing during a game, at a lighter rate; the chart shows
//! the game session); RAM buffer capped (oldest bulk samples dropped first). The undo journal is NOT
//! batched: `offload::JournalFile` writes each row at once, game or not, before the change
//! it records is applied. Purge (`purge`, also run as `rotate`) keeps each kind for its own
//! window (`WINDOWS`, never longer than `keep_days`), record by record, in RAM and on disk, plus
//! a total size cap. Every write and the purge take one lock (`STORE_LOCK`), so a record appended
//! while a purge runs waits for it and is never lost.
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const RAM_CAP: usize = 8 * 1024 * 1024;
pub const FLUSH_SECS: u64 = 60;
/// The lighter cadence while a game runs (one small append every 2 minutes).
pub const FLUSH_GAME_SECS: u64 = 120;
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FlushPlan {
    Nothing,
    FlushOnly,
    FlushAndPurge,
}
/// The step in which the on-disk purge moves each kind's window start (8 hours: a day file the
/// window sweeps is rewritten at most twice in that day, then deleted whole; probe
/// per-tick-rewrite-of-retained-data).
pub const TRIM_SECS: u64 = 8 * 3600;

/// How long each kind of record is kept, in days (capped by the store's `keep_days`). The app
/// reads 7 days of charts and timelines; the learner's health report reads 7 days of meter rows;
/// the Games view reads when a game was last seen.
pub const WINDOWS: &[(&str, u32)] = &[("samples", 30), ("meter", 14), ("presentmon", 7), ("events", 30), ("journal", 30), ("sessions", 90), ("stats-outbox", 30), ("chokes", 90), ("covers", 90), ("cleans", 30), ("limits", 90)];

/// One lock for every store write and the purge (gate note: "journal kept fully in memory";
/// a purge rewrites the boundary day's file, and an append in between must not be lost).
static STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn store_lock() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The time of a record: `ts`, else `end` (a game session), else `start`. None for a line that
/// is not a JSON object with one of them.
pub fn record_ts(line: &str) -> Option<f64> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    ["ts", "end", "start"].iter().find_map(|k| v.get(*k).and_then(|x| x.as_f64()))
}

/// The kind of a store file name (`<kind>-YYYY-MM-DD.jsonl`).
pub fn kind_of(p: &Path) -> Option<String> {
    let n = p.file_name()?.to_str()?;
    let stem = n.strip_suffix(".jsonl")?;
    if stem.len() < 12 || !stem.is_char_boundary(stem.len() - 11) {
        return None;
    }
    Some(stem[..stem.len() - 11].to_string())
}

pub struct Store {
    pub dir: PathBuf,
    pub keep_days: u32,
    pub max_bytes: u64,
    buf: BTreeMap<String, VecDeque<String>>,
    buf_bytes: usize,
    pub last_flush: u64,
    pub dropped: u64,
    /// Boundary files already trimmed to a cutoff: (cutoff, size after); the purge does not read
    /// them again until the cutoff moves one step or the file changes size.
    trimmed: std::sync::Mutex<std::collections::HashMap<PathBuf, (u64, u64)>>,
}

impl Store {
    pub fn new(dir: &Path, keep_days: u32, max_bytes: u64) -> Self {
        Store { dir: dir.to_path_buf(), keep_days, max_bytes, buf: BTreeMap::new(), buf_bytes: 0, last_flush: 0, dropped: 0, trimmed: Default::default() }
    }
    pub fn pending_bytes(&self) -> usize {
        self.buf_bytes
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    /// This kind's window in seconds: its `WINDOWS` entry, never longer than `keep_days`.
    pub fn window_secs(&self, kind: &str) -> u64 {
        let days = WINDOWS.iter().find(|w| w.0 == kind).map(|w| w.1).unwrap_or(self.keep_days).min(self.keep_days);
        days as u64 * 86400
    }
    pub fn push<T: Serialize>(&mut self, kind: &str, rec: &T) {
        let line = match serde_json::to_string(rec) {
            Ok(l) => l,
            Err(_) => return,
        };
        self.buf_bytes += line.len() + 1;
        self.buf.entry(kind.to_string()).or_default().push_back(line);
        while self.buf_bytes > RAM_CAP {
            let victim = self
                .buf
                .iter()
                .filter(|(k, v)| k.as_str() != "journal" && !v.is_empty())
                .max_by_key(|(_, v)| v.len())
                .map(|(k, _)| k.clone());
            let popped = victim.and_then(|k| self.buf.get_mut(&k).and_then(|v| v.pop_front()));
            match popped {
                Some(l) => {
                    self.buf_bytes -= l.len() + 1;
                    self.dropped += 1;
                }
                None => break,
            }
        }
    }
    /// Bulk data only: every 60 s, every 120 s while a game runs (an earlier
    /// "no flush while a game holds the GPU" kept a whole 79-minute session off disk, so the
    /// chart and every reader saw samples stop at the game's start). Journal rows never wait
    /// for this: see `offload::JournalFile`.
    pub fn due(&self, now: u64, gaming: bool) -> bool {
        self.buf_bytes > 0 && now >= self.last_flush + if gaming { FLUSH_GAME_SECS } else { FLUSH_SECS }
    }
    /// What the engine's loop does with the store this sample: nothing, a flush only (a game
    /// runs: the purge and the evidence re-read wait for its end) or a flush with the purge.
    pub fn flush_plan(&self, now: u64, gaming: bool) -> FlushPlan {
        match (self.due(now, gaming), gaming) {
            (false, _) => FlushPlan::Nothing,
            (true, true) => FlushPlan::FlushOnly,
            (true, false) => FlushPlan::FlushAndPurge,
        }
    }
    /// Everything buffered as (file, text), for a thread that may wait for the disk (offload::Writer).
    pub fn take(&mut self, now: u64) -> Vec<(PathBuf, String)> {
        let day = crate::util::day_string(now);
        let mut out = vec![];
        for (kind, lines) in self.buf.iter_mut() {
            if lines.is_empty() {
                continue;
            }
            let mut s = String::new();
            for l in lines.drain(..) {
                s.push_str(&l);
                s.push('\n');
            }
            out.push((self.dir.join(format!("{kind}-{day}.jsonl")), s));
        }
        self.buf_bytes = 0;
        self.last_flush = now;
        out
    }
    pub fn flush(&mut self, now: u64) -> std::io::Result<usize> {
        fs::create_dir_all(&self.dir)?;
        append_all(&self.take(now))
    }
    /// One record as (its file, its line), for `offload::Writer`: on disk in a moment, not at the next flush.
    pub fn one<T: Serialize>(&self, kind: &str, now: u64, rec: &T) -> Vec<(PathBuf, String)> {
        serde_json::to_string(rec).map(|l| (self.dir.join(format!("{kind}-{}.jsonl", crate::util::day_string(now))), l + "\n")).into_iter().collect()
    }
    /// (day number, path, size) of every store file.
    pub fn files(&self) -> Vec<(i64, PathBuf, u64)> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let p = e.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            let Some(stem) = name.strip_suffix(".jsonl") else { continue };
            if stem.len() < 12 || !stem.is_char_boundary(stem.len() - 11) || &stem[stem.len() - 11..stem.len() - 10] != "-" {
                continue;
            }
            if let Some(d) = crate::util::parse_day(&stem[stem.len() - 10..]) {
                out.push((d, p.clone(), e.metadata().map(|m| m.len()).unwrap_or(0)));
            }
        }
        out.sort();
        out
    }
    pub fn total_bytes(&self) -> u64 {
        self.files().iter().map(|f| f.2).sum()
    }
    /// The purge (run after every flush): every record older than its kind's window goes, from
    /// the RAM buffer and from disk; a record inside its window stays. A day file wholly older
    /// is removed; the day file the window starts in is rewritten with only its records inside
    /// the window (a line with no time counts as the start of its file's day). Then the oldest
    /// files go until the store is under max_bytes. Returns the removed or rewritten paths.
    /// A journal file that holds a change still applied (a `live` row no later row closes
    /// with `undo_of`) is NEVER removed nor rewritten, whatever its age or the size cap:
    /// replay after a crash needs that row to undo the change. The store lock is held
    /// throughout, so an append made meanwhile (`append_durable`, `flush`) lands after it.
    pub fn purge(&mut self, now: u64) -> Vec<PathBuf> {
        // memory first: buffered rows past their window never reach the disk
        let mut freed = 0usize;
        let cutoffs: Vec<f64> = self.buf.keys().map(|k| now.saturating_sub(self.window_secs(k)) as f64).collect();
        for ((_, lines), cutoff) in self.buf.iter_mut().zip(cutoffs) {
            lines.retain(|l| {
                let keep = record_ts(l).map_or(true, |t| t >= cutoff);
                if !keep {
                    freed += l.len() + 1;
                }
                keep
            });
        }
        self.buf_bytes -= freed.min(self.buf_bytes);
        self.purge_files(now)
    }

    /// Kept for callers of the old name: the same purge, on disk only.
    pub fn rotate(&self, now: u64) -> Vec<PathBuf> {
        self.purge_files(now)
    }
    fn purge_files(&self, now: u64) -> Vec<PathBuf> {
        let _g = store_lock();
        let mut removed = Vec::new();
        let mut kept = Vec::new();
        let mut pins: Option<std::collections::HashSet<PathBuf>> = None;
        let mut pinned = |p: &PathBuf| -> bool {
            let is_journal = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("journal-") && n.len() == "journal-".len() + 16);
            is_journal && pins.get_or_insert_with(|| self.journal_pins()).contains(p)
        };
        for (d, p, s) in self.files() {
            let kind = kind_of(&p).unwrap_or_default();
            // rt gate blocker 4: on disk the window's start moves in TRIM_SECS steps, so the
            // boundary day's file is rewritten at most 86400 / TRIM_SECS times a day (not on every
            // 60 s flush); a record stays on disk at most TRIM_SECS past its window
            let cutoff = now.saturating_sub(self.window_secs(&kind)) / TRIM_SECS * TRIM_SECS;
            let (start, end) = (d.max(0) as u64 * 86400, (d.max(0) as u64 + 1) * 86400);
            if end <= cutoff && !pinned(&p) {
                if fs::remove_file(&p).is_ok() {
                    removed.push(p);
                } else {
                    kept.push((d, p, s));
                }
            } else if start < cutoff && !pinned(&p) {
                // the window starts inside this day: keep only its records inside the window
                let mut memo = self.trimmed.lock().unwrap_or_else(|e| e.into_inner());
                if memo.get(&p) == Some(&(cutoff, s)) {
                    kept.push((d, p, s));
                    continue;
                }
                let Ok(t) = crate::util::read_lines(&p) else {
                    kept.push((d, p, s));
                    continue;
                };
                let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).collect();
                let keep: Vec<&str> = lines.iter().copied().filter(|l| record_ts(l).unwrap_or(start as f64) >= cutoff as f64).collect();
                if keep.len() == lines.len() {
                    memo.insert(p.clone(), (cutoff, s));
                    kept.push((d, p, s));
                } else if keep.is_empty() {
                    if fs::remove_file(&p).is_ok() {
                        removed.push(p);
                    } else {
                        kept.push((d, p, s));
                    }
                } else {
                    let body: String = keep.iter().map(|l| format!("{l}\n")).collect();
                    let tmp = p.with_extension("jsonl.purge");
                    if fs::write(&tmp, &body).is_ok() && fs::rename(&tmp, &p).is_ok() {
                        memo.insert(p.clone(), (cutoff, body.len() as u64));
                        removed.push(p.clone());
                        kept.push((d, p, body.len() as u64));
                    } else {
                        let _ = fs::remove_file(&tmp);
                        kept.push((d, p, s));
                    }
                }
            } else {
                kept.push((d, p, s));
            }
        }
        let mut total: u64 = kept.iter().map(|f| f.2).sum();
        for (_, p, s) in kept {
            if total <= self.max_bytes {
                break;
            }
            if pinned(&p) {
                continue;
            }
            if fs::remove_file(&p).is_ok() {
                total -= s;
                removed.push(p);
            }
        }
        removed
    }

    /// Journal files holding at least one change still applied (a `live` row whose id no row in
    /// the whole stored journal names as `undo_of`), plus every file holding the closing row of
    /// another live row in such a pinned file, transitively (closers of live rows in those files
    /// too, until nothing is added): otherwise replay would see that closed change as open again
    /// and undo it a second time.
    pub fn journal_pins(&self) -> std::collections::HashSet<PathBuf> {
        let mut closed = std::collections::HashMap::new();
        let mut live: Vec<(u64, PathBuf)> = Vec::new();
        for (_, p, _) in self.files() {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !(n.starts_with("journal-") && n.len() == "journal-".len() + 16) {
                continue;
            }
            let Ok(t) = crate::util::read_lines(&p) else { continue };
            for l in t.lines() {
                // many rows in one line
                if let Some(m) = crate::shadow::Many::read(l) {
                    live.extend(m.lives().map(|e| (e.id, p.clone())));
                    closed.extend(m.ends().map(|e| (e.1, p.clone())));
                    continue;
                }
                let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else { continue };
                if let Some(u) = v["undo_of"].as_u64() {
                    closed.insert(u, p.clone());
                }
                if v["kind"] == "live" {
                    if let Some(id) = v["id"].as_u64() {
                        live.push((id, p.clone()));
                    }
                }
            }
        }
        let mut pins: std::collections::HashSet<PathBuf> = live.iter().filter(|(id, _)| !closed.contains_key(id)).map(|x| x.1.clone()).collect();
        // follow the chain to a fixed point: a kept closer file can itself hold a live
        // row whose closer sits in a further file, and so on
        loop {
            let add: Vec<PathBuf> = live.iter().filter(|(_, f)| pins.contains(f)).filter_map(|(id, _)| closed.get(id).cloned()).filter(|p| !pins.contains(p)).collect();
            if add.is_empty() {
                break;
            }
            pins.extend(add);
        }
        pins
    }
    /// Every stored line of a kind, oldest first, plus what is still buffered.
    pub fn read_all(&self, kind: &str) -> Vec<String> {
        let mut out = self.read_stored(kind);
        if let Some(b) = self.buf.get(kind) {
            out.extend(b.iter().cloned());
        }
        out
    }
    /// The last line of a kind that is on disk (never the RAM buffer): what any fresh reader,
    /// such as `paceline status`, sees too.
    pub fn last_stored(&self, kind: &str) -> Option<String> {
        let prefix = format!("{kind}-");
        self.files().into_iter().rev().filter(|f| f.1.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.len() == prefix.len() + 16)).find_map(|f| {
            crate::util::read_lines(&f.1).ok().and_then(|t| t.lines().rev().find(|l| !l.trim().is_empty()).map(String::from))
        })
    }
    /// Every line of a kind that is on disk, oldest first (the RAM buffer excluded).
    pub fn read_stored(&self, kind: &str) -> Vec<String> {
        self.read_stored_since(kind, i64::MIN)
    }
    /// The stored lines of a kind from day files of `min_day` (a day number) or later, oldest first.
    pub fn read_stored_since(&self, kind: &str, min_day: i64) -> Vec<String> {
        let prefix = format!("{kind}-");
        let mut out = Vec::new();
        for (day, p, _) in self.files() {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if day >= min_day && n.starts_with(&prefix) && n.len() == prefix.len() + 16 {
                if let Ok(t) = crate::util::read_lines(&p) {
                    out.extend(t.lines().filter(|l| !l.trim().is_empty()).map(String::from));
                }
            }
        }
        out
    }
}

/// A file of lines, opened to add to its end. A half line that a power cut or a full disk left there is closed first, so
/// that it takes no whole line with it.
pub fn open_append(p: &Path) -> std::io::Result<fs::File> {
    let mut f = fs::OpenOptions::new().create(true).read(true).append(true).open(p)?;
    let mut last = [b'\n'];
    if f.seek(SeekFrom::End(0))? > 0 {
        f.seek(SeekFrom::End(-1))?;
        f.read_exact(&mut last)?;
    }
    if last != [b'\n'] {
        f.write_all(b"\n")?;
    }
    Ok(f)
}

/// Appends each text to its file.
pub fn append_all(files: &[(PathBuf, String)]) -> std::io::Result<usize> {
    let _g = store_lock();
    let mut written = 0;
    for (p, s) in files {
        if let Some(d) = p.parent() {
            fs::create_dir_all(d)?;
        }
        open_append(p)?.write_all(s.as_bytes())?;
        written += s.len();
    }
    Ok(written)
}

/// One record appended to `<kind>-<day of ts>.jsonl` and synced to disk before this returns.
/// For a row that must outlast a power cut and may wait for the disk; the undo journal has its own way
/// (offload::JournalFile), never the batched buffer.
pub fn append_durable<T: Serialize>(dir: &Path, kind: &str, ts: u64, rec: &T) -> std::io::Result<()> {
    let _g = store_lock();
    fs::create_dir_all(dir)?;
    let mut line = serde_json::to_string(rec).map_err(std::io::Error::other)?;
    line.push('\n');
    let mut f = open_append(&dir.join(format!("{kind}-{}.jsonl", crate::util::day_string(ts))))?;
    f.write_all(line.as_bytes())?;
    f.sync_data()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_rows_are_on_disk_at_once_even_while_gaming() {
        let d = crate::util::test_dir("durable");
        let s = Store::new(&d, 30, u64::MAX);
        let now = 20_000 * 86400 + 60;
        append_durable(&d, "journal", now, &serde_json::json!({"id": 1, "kind": "live"})).unwrap();
        // no flush happened (a game holds the GPU): a fresh reader after a crash still sees it
        assert!(!s.due(now, true));
        assert_eq!(s.pending_bytes(), 0);
        let after_crash = Store::new(&d, 30, u64::MAX);
        assert_eq!(after_crash.read_all("journal").len(), 1);
    }

    /// A power cut leaves half a line: the next line written is whole, by each way that adds to a file.
    #[test]
    fn a_half_line_takes_no_other_with_it() {
        let d = crate::util::test_dir("halfline");
        let now = 20_000 * 86400 + 60;
        let day = crate::util::day_string(now);
        for (kind, by) in [("events", 0), ("chokes", 1), ("journal", 2)] {
            let p = d.join(format!("{kind}-{day}.jsonl"));
            fs::write(&p, "{\"id\": 1}\n{\"id\": 2, \"ki").unwrap();
            for id in [3, 4] {
                let r = serde_json::json!({ "id": id });
                match by {
                    0 => drop(append_all(&[(p.clone(), format!("{r}\n"))]).unwrap()),
                    1 => append_durable(&d, kind, now, &r).unwrap(),
                    _ => crate::offload::JournalFile::at(&d).append(now, &r).unwrap(),
                }
            }
            assert_eq!(fs::read_to_string(&p).unwrap(), "{\"id\": 1}\n{\"id\": 2, \"ki\n{\"id\":3}\n{\"id\":4}\n", "{kind}");
        }
    }

    /// The half line ends in the middle of a letter: the other lines of that day are read all the same.
    #[test]
    fn a_half_letter_hides_no_other_line() {
        let d = crate::util::test_dir("halfletter");
        let now = 20_000 * 86400 + 60;
        let p = d.join(format!("events-{}.jsonl", crate::util::day_string(now)));
        let mut b = "{\"id\":1,\"exe\":\"Trò.exe\"}\n{\"id\":2,\"exe\":\"Tr".as_bytes().to_vec();
        b.push("ò".as_bytes()[0]);
        fs::write(&p, b).unwrap();
        append_all(&[(p, "{\"id\":3}\n".into())]).unwrap();
        let ids: Vec<u64> = Store::new(&d, 30, u64::MAX).read_stored_since("events", 20_000).iter().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()?["id"].as_u64()).collect();
        assert_eq!(ids, [1, 3]);
    }

    /// A journal file with a change that is still applied stays, half a letter in it or not; the last line is found, and a
    /// day at the edge of its time is trimmed.
    #[test]
    fn half_a_letter_costs_no_journal_and_no_trim() {
        let d = crate::util::test_dir("halfpins");
        let now = 20_000 * 86400 + 9 * 3600;
        let day = |kind: &str, back: u64| d.join(format!("{kind}-{}.jsonl", crate::util::day_string(now - back * 86400)));
        let half = |rows: &str| [rows.as_bytes(), "{\"id\":9,\"exe\":\"Tr".as_bytes(), &"ò".as_bytes()[..1], b"\n"].concat();
        let (applied, closed) = (day("journal", 40), day("journal", 41));
        fs::write(&applied, half("{\"id\":1,\"kind\":\"live\"}\n")).unwrap();
        fs::write(&closed, half("{\"id\":2,\"kind\":\"live\"}\n{\"id\":3,\"kind\":\"undo\",\"undo_of\":2}\n")).unwrap();
        let (edge, start) = (day("events", 30), 19_970 * 86400);
        fs::write(&edge, half(&format!("{{\"ts\":{start},\"n\":1}}\n{{\"ts\":{},\"n\":2}}\n", start + 86000))).unwrap();
        fs::write(day("events", 0), half("{\"n\":3}\n")).unwrap();
        append_all(&[(day("events", 0), "{\"n\":4}\n".into())]).unwrap();
        let mut s = Store::new(&d, 30, u64::MAX);
        assert_eq!(s.journal_pins(), [applied.clone()].into());
        assert_eq!(s.last_stored("events").as_deref(), Some("{\"n\":4}"));
        s.purge(now);
        assert!(applied.exists() && !closed.exists());
        let t = crate::util::read_lines(&edge).unwrap();
        assert!(t.contains("\"n\":2") && !t.contains("\"n\":1"), "{t}");
    }

    #[test]
    fn rotation_by_age_and_size() {
        let d = crate::util::test_dir("rotate");
        // 9 h into the day: past the first TRIM_SECS step, so the 30-days-back file is trimmed
        let now = 20_000 * 86400 + 9 * 3600;
        for back in [40u64, 31, 30, 29, 1, 0] {
            let day = crate::util::day_string(now - back * 86400);
            fs::write(d.join(format!("samples-{day}.jsonl")), vec![b'x'; 100]).unwrap();
        }
        fs::write(d.join("notes.txt"), "keep").unwrap();
        let s = Store::new(&d, 30, 10_000);
        assert_eq!(s.rotate(now).len(), 3);
        assert_eq!(s.files().len(), 3);
        assert!(d.join("notes.txt").exists());
        let small = Store::new(&d, 30, 150);
        small.rotate(now);
        assert_eq!(small.files().len(), 1);
        assert!(small.total_bytes() <= 150);
        assert_eq!(small.files()[0].0, (now / 86400) as i64);
    }

    /// a live change on a process older than the 30-day window (or under the size
    /// cap) keeps its journal row until it is undone; closed journal files rotate as before.
    #[test]
    fn journal_row_of_a_change_still_applied_never_rotates() {
        let d = crate::util::test_dir("rotate-journal");
        let now = 20_000 * 86400 + 3600;
        let day = |back: u64| crate::util::day_string(now - back * 86400);
        let row = |id: u64, kind: &str, undo_of: Option<u64>| serde_json::json!({"id": id, "ts": 1, "kind": kind, "feature": "hold", "pid": 9, "exe": "job.exe", "action": "suspend", "reason": "", "before": "", "undo_of": undo_of, "created": 5}).to_string();
        // 40 days ago: a change still applied (id 1); 35 days ago: a change undone the next day (id 2)
        fs::write(d.join(format!("journal-{}.jsonl", day(40))), row(1, "live", None) + "\n").unwrap();
        fs::write(d.join(format!("journal-{}.jsonl", day(35))), row(2, "live", None) + "\n").unwrap();
        fs::write(d.join(format!("journal-{}.jsonl", day(34))), row(3, "undo", Some(2)) + "\n" + &row(4, "shadow", None) + "\n").unwrap();
        fs::write(d.join(format!("samples-{}.jsonl", day(40))), "x\n").unwrap();
        let s = Store::new(&d, 30, u64::MAX);
        let removed = s.rotate(now);
        let names: Vec<String> = removed.iter().map(|p| p.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert!(d.join(format!("journal-{}.jsonl", day(40))).exists(), "the open change's undo row was rotated away: {names:?}");
        assert_eq!(names.len(), 3, "closed journal files and old samples still rotate: {names:?}");
        // a closed change sharing a pinned file keeps its closing row too (no second undo)
        let d2 = crate::util::test_dir("rotate-journal-closer");
        fs::write(d2.join(format!("journal-{}.jsonl", day(40))), row(1, "live", None) + "\n" + &row(2, "live", None) + "\n").unwrap();
        fs::write(d2.join(format!("journal-{}.jsonl", day(39))), row(3, "undo", Some(2)) + "\n").unwrap();
        Store::new(&d2, 30, u64::MAX).rotate(now);
        let rows = Store::new(&d2, 30, u64::MAX).read_all("journal");
        assert_eq!(rows.len(), 3, "the closer of row 2 must stay while its file is pinned: {rows:?}");
        // the size cap never takes it either
        let tiny = Store::new(&d, 30, 1);
        tiny.rotate(now);
        assert!(d.join(format!("journal-{}.jsonl", day(40))).exists());
        assert_eq!(Store::new(&d, 30, 1).read_all("journal").len(), 1);
        // once undone, it rotates
        append_durable(&d, "journal", now, &serde_json::from_str::<serde_json::Value>(&row(5, "undo", Some(1))).unwrap()).unwrap();
        Store::new(&d, 30, u64::MAX).rotate(now);
        assert!(!d.join(format!("journal-{}.jsonl", day(40))).exists());
    }

    /// the pin follows the chain of closing rows. File A
    /// holds open row 1 and row 2; row 2 closes in file B, which also holds row 4; row 4 closes in
    /// file C. All three are kept, so replay never undoes row 4 a second time.
    /// A line of many rows keeps its file as long as one of them is still in place, and the file with the ends of the others.
    #[test]
    fn a_line_of_many_pins_its_file_while_one_change_is_in_place() {
        let d = crate::util::test_dir("pins-many");
        let day = |n: &str, more: &str| {
            let p = d.join(format!("journal-{n}.jsonl"));
            fs::write(&p, format!("{{\"id\":8,\"ts\":5,\"kind\":\"many\",\"feature\":\"calm\",\"pid\":0,\"exe\":\"\",\"action\":\"report\",\"reason\":\"r\",\"before\":\"\",{more}}}\n")).unwrap();
            p
        };
        let a = day("2026-01-01", "\"act\":{\"restrain\":\"calm\"},\"new\":[[7,100,5,\"a.exe\"],[8,101,5,\"b.exe\"]]");
        let b = day("2026-01-02", "\"gone\":{\"a.exe\":[[7,7]]}");
        let c = day("2026-01-03", "\"gone\":{\"z.exe\":[[3,3]]}");
        let s = Store::new(&d, 30, 1 << 30);
        assert_eq!(s.journal_pins(), [a, b].into());
        fs::write(&c, fs::read_to_string(&c).unwrap().replace("[3,3]", "[8,8]")).unwrap();
        assert!(s.journal_pins().is_empty(), "all of them are closed");
    }
    #[test]
    fn journal_pins_follow_the_whole_chain_of_closing_rows() {
        let d = crate::util::test_dir("rotate-journal-chain");
        let now = 20_000 * 86400 + 3600;
        let day = |back: u64| crate::util::day_string(now - back * 86400);
        let row = |id: u64, kind: &str, pid: u32, undo_of: Option<u64>| serde_json::json!({"id": id, "ts": 1, "kind": kind, "feature": "rules", "pid": pid, "exe": "x.exe", "action": {"priority": "below_normal"}, "reason": "", "before": "0x20", "undo_of": undo_of, "created": 5}).to_string();
        fs::write(d.join(format!("journal-{}.jsonl", day(40))), row(1, "live", 100, None) + "\n" + &row(2, "live", 200, None) + "\n").unwrap();
        fs::write(d.join(format!("journal-{}.jsonl", day(39))), row(3, "undo", 200, Some(2)) + "\n" + &row(4, "live", 300, None) + "\n").unwrap();
        fs::write(d.join(format!("journal-{}.jsonl", day(38))), row(5, "undo", 300, Some(4)) + "\n").unwrap();
        let removed = Store::new(&d, 30, u64::MAX).rotate(now);
        assert!(removed.is_empty(), "nothing of the chain may go: {removed:?}");
        let rows: Vec<crate::shadow::Entry> = Store::new(&d, 30, u64::MAX).read_all("journal").iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let mut e = crate::shadow::Enforcer::new(crate::actuate::FakeActuator::default(), 10);
        e.replay(&rows, now);
        let pids: Vec<u32> = e.act.undone.iter().map(|u| u.0).collect();
        assert_eq!(pids, vec![100], "only the change still applied is undone, never row 4 again");
        // the size cap keeps the chain too
        Store::new(&d, 30, 1).rotate(now);
        assert_eq!(Store::new(&d, 30, 1).read_all("journal").len(), 5);
    }

    /// Gate note "journal kept fully in memory": the purge takes every record past its kind's
    /// window out of the RAM buffer and the store, keeps every record inside it (the window's
    /// first day file is rewritten, not dropped), and a record appended meanwhile is kept.
    #[test]
    fn purge_drops_each_kind_past_its_window_in_memory_and_on_disk() {
        let d = crate::util::test_dir("purge-windows");
        // on a TRIM_SECS step, so the on-disk cutoff is the window's start itself
        let now = 20_000 * 86400 + 2 * TRIM_SECS;
        let mut s = Store::new(&d, 90, u64::MAX);
        let meter_w = s.window_secs("meter");
        assert_eq!(meter_w, 14 * 86400);
        let old = now - meter_w - 60;
        let inside = now - meter_w + 60;
        // the same day file holds one record on each side of the window's start
        assert_eq!(crate::util::day_string(old), crate::util::day_string(inside));
        let day = crate::util::day_string(old);
        fs::write(d.join(format!("meter-{day}.jsonl")), format!("{{\"ts\":{old}}}\n{{\"ts\":{inside}.5}}\n")).unwrap();
        fs::write(d.join(format!("meter-{}.jsonl", crate::util::day_string(old - 86400))), format!("{{\"ts\":{}}}\n", old - 86400)).unwrap();
        // samples keep 30 days: the same times stay
        fs::write(d.join(format!("samples-{day}.jsonl")), format!("{{\"ts\":{old}}}\n")).unwrap();
        // in memory: one buffered row past the window, one inside
        s.push("meter", &serde_json::json!({"ts": old}));
        s.push("meter", &serde_json::json!({"ts": inside}));
        s.push("sessions", &serde_json::json!({"start": now - 100, "end": now}));
        s.purge(now);
        let ts: Vec<f64> = s.read_all("meter").iter().filter_map(|l| record_ts(l)).collect();
        assert_eq!(ts, vec![inside as f64 + 0.5, inside as f64], "only the records inside the window are left: {ts:?}");
        assert_eq!(s.read_all("samples").len(), 1, "another kind keeps its own window");
        assert_eq!(s.read_all("sessions").len(), 1);
        s.flush(now).unwrap();
        assert_eq!(Store::new(&d, 90, u64::MAX).read_all("meter").len(), 2);
        // a record appended while purges run is never lost (the boundary day's file is rewritten)
        let d2 = d.clone();
        let writer = std::thread::spawn(move || {
            for i in 0..200u64 {
                append_durable(&d2, "meter", inside + i, &serde_json::json!({"ts": inside + i, "i": i})).unwrap();
            }
        });
        for _ in 0..200 {
            Store::new(&d, 90, u64::MAX).purge(now);
        }
        writer.join().unwrap();
        Store::new(&d, 90, u64::MAX).purge(now);
        let rows = Store::new(&d, 90, u64::MAX).read_all("meter");
        assert_eq!(rows.len(), 2 + 200, "appends made during the purge are all there");
        assert!(rows.iter().all(|l| record_ts(l).unwrap() >= (now - meter_w) as f64));
    }

    /// rt gate blocker 4: a purge after every 60 s flush rewrites the boundary day's file at most
    /// once per TRIM_SECS step, never on every tick, and still drops what passed the window.
    #[test]
    fn purge_rewrites_the_boundary_file_at_most_once_per_step() {
        let d = crate::util::test_dir("purge-churn");
        let s0 = Store::new(&d, 90, u64::MAX);
        let w = s0.window_secs("meter");
        let day = 20_000u64;
        let p = d.join(format!("meter-{}.jsonl", crate::util::day_string(day * 86400)));
        let body: String = (0..1440u64).map(|i| format!("{{\"ts\":{}}}\n", day * 86400 + i * 60)).collect();
        fs::write(&p, &body).unwrap();
        let mut s = Store::new(&d, 90, u64::MAX);
        let (mut rewrites, mut last) = (0, fs::metadata(&p).unwrap().len());
        let mut now = day * 86400 + w;
        while now < (day + 1) * 86400 + w {
            s.purge(now);
            let len = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            if len != last {
                rewrites += 1;
                last = len;
            }
            now += 60;
        }
        assert!(rewrites <= 2, "{rewrites} rewrites in one day (at most 2, then the file goes whole)");
        assert!(rewrites >= 2, "the window still moves on disk: {rewrites}");
        let left: Vec<f64> = Store::new(&d, 90, u64::MAX).read_stored("meter").iter().filter_map(|l| record_ts(l)).collect();
        assert!(left.iter().all(|t| *t >= (now - w - TRIM_SECS) as f64), "nothing older than one step past the window");
    }

    #[test]
    fn batched_flush_lighter_while_gaming_and_ram_cap() {
        let d = crate::util::test_dir("flush");
        let mut s = Store::new(&d, 30, u64::MAX);
        s.push("journal", &serde_json::json!({"a": 1}));
        assert!(s.due(100, false));
        s.flush(100).unwrap();
        assert!(!s.due(130, false), "batched every 60 s");
        assert_eq!(s.read_all("journal").len(), 1);
        // samples keep reaching the disk during a game, at a lighter rate
        s.push("samples", &serde_json::json!({"ts": 101, "games": ["PathOfExile.exe"]}));
        assert!(!s.due(160, true), "in a game: not every 60 s");
        assert_eq!(s.flush_plan(160, true), FlushPlan::Nothing, "in a game, 60 s after a flush: nothing yet");
        assert_eq!(s.flush_plan(160, false), FlushPlan::FlushAndPurge);
        assert!(s.due(220, true), "in a game: every 120 s, never held for the whole game");
        assert_eq!(s.flush_plan(220, true), FlushPlan::FlushOnly, "in a game: no purge");
        s.flush(220).unwrap();
        assert_eq!(s.read_all("samples").len(), 1);
        let big = "y".repeat(1000);
        for _ in 0..10_000 {
            s.push("samples", &big);
        }
        assert!(s.pending_bytes() <= RAM_CAP);
        assert!(s.dropped > 0);
        s.push("journal", &serde_json::json!({"b": 2}));
        assert_eq!(s.read_all("journal").len(), 2, "journal lines are never dropped");
    }
}
