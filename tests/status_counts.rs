//! `paceline status`, run as it is, beside a page that a made-up engine answers for: the counts of the two fit.
#![cfg(windows)]
use std::io::{Read, Write};

/// What `paceline status` prints in `root`, and the numbers it gives: (needs the owner, waits).
fn counts(root: &std::path::Path) -> (String, [Option<u32>; 2]) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_paceline")).arg("status").env("PACELINE_ROOT", root).output().expect("paceline status");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let n = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.split([':', ' ']).find_map(|x| x.parse().ok()));
    let v = [n("changes that need your action"), n("changes that wait, nothing for you to do")];
    (text, v)
}

/// Three changes are left in place, one of them needs the owner: the page lists one, and so does the command.
#[test]
fn the_command_counts_what_the_page_lists_and_the_rest_apart() {
    let root = std::env::temp_dir().join(format!("paceline-status-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("data/store")).unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::fs::write(root.join("data/config.json"), serde_json::json!({"view": {"port": port}}).to_string()).unwrap();
    // changes of this very process, which runs: nothing is written to it by a command that only tells
    let (exe, created) = paceline::collectors::live::identity(std::process::id()).unwrap();
    let now = paceline::util::now_secs();
    let row = |id: u64, kind: &str, of: Option<u64>| serde_json::json!({"id": id, "ts": now, "kind": kind, "feature": "calm", "pid": std::process::id(), "exe": exe, "action": {"restrain": "calm"}, "reason": "r", "before": "0x20,2", "undo_of": of, "created": created});
    let rows: Vec<String> = (1..=3).flat_map(|i| [row(i, "live", None), row(10 + i, "unrestorable", Some(i))]).map(|r| r.to_string() + "\n").collect();
    std::fs::write(root.join(format!("data/store/journal-{}.jsonl", paceline::util::day_string(now))), rows.concat()).unwrap();

    // no engine: nobody tries, so nothing is asked of the owner, as on the page
    drop(l);
    let (text, n) = counts(&root);
    assert_eq!(n, [Some(0), Some(3)], "{text}");
    // the engine of this folder says that one of them needs the owner; then one of another folder answers
    let l = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let mut said = vec![];
    for at in [root.clone(), root.join("elsewhere")] {
        let body = serde_json::json!({"status": {"root": at.to_string_lossy(), "could_not_undo": [{"id": 2, "of": 2, "pid": std::process::id(), "exe": exe, "action": {"restrain": "calm"}, "fix": "restart it"}]}}).to_string();
        let l = l.try_clone().unwrap();
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let _ = c.read(&mut [0; 4096]);
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        said.push(counts(&root));
        // (a command that never asked leaves the thread waiting: one connection lets it end)
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        t.join().unwrap();
    }
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(said[0].1, [Some(1), Some(2)], "{}", said[0].0);
    assert!(said[0].0.contains("restart it"), "{}", said[0].0);
    assert_eq!(said[1].1, [Some(0), Some(3)], "{}", said[1].0);
}
