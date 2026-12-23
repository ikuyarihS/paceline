//! Local data view on 127.0.0.1 (engine-served): status, budget, recent decisions,
//! "felt worse" and learning on/off. Host header must be localhost (DNS-rebinding guard);
//! POSTs need the X-Paceline header (a cross-site form cannot set it).
use serde::Serialize;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PAGE: &str = include_str!("view.html");
/// Served at /favicon.ico and /favicon.svg (the page also links an inline data: icon), so a
/// page load makes no failing request and logs no console error.
/// The Paceline mark: the same art as the desktop app's icon (ui/build-icon.mjs writes it as
/// ui/obj/favicon.svg).
pub const FAVICON: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><rect x=\"0.5\" y=\"0.5\" width=\"15\" height=\"15\" rx=\"3.5\" fill=\"#0a6f6a\"/><path d=\"M2.6 10.2L5.6 10.2L8 3.6L10.4 10.2L13.4 10.2\" stroke=\"#ffffff\" stroke-width=\"2.4\" stroke-linecap=\"round\" stroke-linejoin=\"round\" fill=\"none\"/></svg>";

#[derive(Default, Clone, Serialize)]
pub struct ViewState {
    pub status: Value,
    pub recent: Vec<Value>,
    /// The last HISTORY_CAP loop samples for the view's charts: {ts, cpu (whole PC %), self (the
    /// engine's 1-minute CPU %), ram (engine MB), awake (util::awake_secs, tells a
    /// gap while the PC slept from one while it was too busy)}. Real samples only; empty until the first loop.
    pub history: std::collections::VecDeque<Value>,
    #[serde(skip)]
    pub felt_worse: bool,
    #[serde(skip)]
    pub learning_request: Option<bool>,
    /// The hub's Updates card: "check", "apply" (Restart to update) or "rollback" (Go back to the
    /// previous version); the engine's loop takes it (state/update-status.json says how it went).
    #[serde(skip)]
    pub update_request: Option<String>,
    /// Install root, for the "Start with Windows" Run value (set by the engine at start).
    #[serde(skip)]
    pub root: Option<std::path::PathBuf>,
}

pub type Shared = Arc<Mutex<ViewState>>;

/// About 5 minutes of loop samples (one every 1-2 s).
pub const HISTORY_CAP: usize = 180;

impl ViewState {
    pub fn push_history(&mut self, v: Value) {
        self.history.push_back(v);
        while self.history.len() > HISTORY_CAP {
            self.history.pop_front();
        }
    }
}

pub fn host_ok(host: &str) -> bool {
    let h = host.trim();
    let name = match h.rsplit_once(':') {
        Some((n, p)) if p.chars().all(|c| c.is_ascii_digit()) => n,
        _ => h,
    };
    name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost")
}

pub fn route(method: &str, path: &str, host_ok: bool, token_ok: bool, s: &Shared) -> (u16, &'static str, String) {
    if !host_ok {
        return (403, "text/plain", "forbidden host".into());
    }
    let ok = || (200, "application/json", "{\"ok\":true}".to_string());
    match (method, path) {
        ("GET", "/") => (200, "text/html; charset=utf-8", PAGE.into()),
        ("GET", "/favicon.ico") | ("GET", "/favicon.svg") => (200, "image/svg+xml", FAVICON.into()),
        ("GET", "/favicon.png") => (200, "image/svg+xml", FAVICON.into()),
        ("GET", "/api/status") => (200, "application/json", serde_json::to_string(&*s.lock().unwrap()).unwrap()),
        ("POST", _) if !token_ok => (403, "text/plain", "missing X-Paceline header".into()),
        ("POST", "/api/felt-worse") => {
            s.lock().unwrap().felt_worse = true;
            ok()
        }
        ("POST", "/api/learning/on") => {
            s.lock().unwrap().learning_request = Some(true);
            ok()
        }
        ("POST", "/api/learning/off") => {
            s.lock().unwrap().learning_request = Some(false);
            ok()
        }
        ("POST", "/api/update/check") | ("POST", "/api/update/apply") | ("POST", "/api/update/rollback") => {
            s.lock().unwrap().update_request = Some(path.rsplit('/').next().unwrap_or("").to_string());
            ok()
        }
        ("GET", "/api/startup") => startup_state(s.lock().unwrap().root.clone()),
        ("POST", "/api/startup/on") | ("POST", "/api/startup/off") => {
            let root = s.lock().unwrap().root.clone();
            match root {
                None => (503, "text/plain", "install root unknown".into()),
                Some(r) => match crate::startup::set(path.ends_with("/on"), &r) {
                    Ok(()) => startup_state(Some(r)),
                    Err(e) => (500, "text/plain", e),
                },
            }
        }
        _ => (404, "text/plain", "not found".into()),
    }
}

/// On = the Run value starts THIS install (startup::is_on_for); a value of another folder reads as off.
fn startup_state(root: Option<std::path::PathBuf>) -> (u16, &'static str, String) {
    let Some(root) = root else { return (503, "text/plain", "install root unknown".into()) };
    match crate::startup::is_on_for(&root) {
        Ok(on) => (200, "application/json", serde_json::json!({ "on": on }).to_string()),
        Err(e) => (500, "text/plain", e),
    }
}

/// The request's head. Its body (no route uses one) is read and dropped: closing a socket with unread
/// bytes in it makes Windows reset the connection, and the caller loses the answer.
/// At most 2 s and 64 KB in all, so one caller cannot hold the view.
fn read_request(st: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let end = Instant::now() + Duration::from_secs(2);
    let (mut got, mut buf, mut want) = (Vec::new(), [0u8; 8192], None);
    let mut head = 0;
    while got.len() < want.unwrap_or(65536).min(65536) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        st.set_read_timeout(Some(left))?;
        match st.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(_) if want.is_some() => break,
            Err(e) => return Err(e),
        }
        if want.is_none() {
            if let Some(p) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                head = p + 4;
                let body = String::from_utf8_lossy(&got[..head])
                    .lines()
                    .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                    .unwrap_or(0);
                want = Some(head.saturating_add(body));
            }
        }
    }
    if want.is_none() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    got.truncate(head);
    Ok(got)
}

fn serve(mut st: TcpStream, s: &Shared) -> std::io::Result<()> {
    let head = read_request(&mut st)?;
    let req = String::from_utf8_lossy(&head);
    let mut lines = req.lines();
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let (mut hok, mut tok) = (false, false);
    for l in lines {
        let lower = l.to_ascii_lowercase();
        if let Some(h) = lower.strip_prefix("host:") {
            hok = host_ok(h);
        }
        if lower.starts_with("x-paceline:") {
            tok = true;
        }
    }
    let (code, ctype, body) = route(method, path, hok, tok, s);
    let reason = match code {
        200 => "OK",
        403 => "Forbidden",
        _ => "Not Found",
    };
    write!(
        st,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub fn spawn(port: u16, s: Shared) -> std::io::Result<()> {
    let l = TcpListener::bind(("127.0.0.1", port))?;
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let _ = serve(c, &s);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_request_with_a_body_gets_its_answer() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let s: Shared = Arc::default();
        let s2 = s.clone();
        std::thread::spawn(move || l.incoming().flatten().for_each(|c| drop(serve(c, &s2))));
        // Head and body in pieces, the way PowerShell and curl send them.
        for parts in [vec!["{}"], vec!["{", "}"], vec![]] {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let len: usize = parts.iter().map(|p| p.len()).sum();
            c.write_all(b"POST /api/update/rollback HTTP/1.1\r\nHost: 127.0.0.1\r\n").unwrap();
            std::thread::sleep(Duration::from_millis(50));
            c.write_all(format!("X-Paceline: 1\r\nContent-Length: {len}\r\n\r\n").as_bytes()).unwrap();
            for p in parts {
                std::thread::sleep(Duration::from_millis(50));
                c.write_all(p.as_bytes()).unwrap();
            }
            let mut out = String::new();
            c.read_to_string(&mut out).unwrap();
            assert!(out.starts_with("HTTP/1.1 200") && out.ends_with("{\"ok\":true}"), "{out}");
            assert_eq!(s.lock().unwrap().update_request.take().as_deref(), Some("rollback"));
        }
    }
    #[test]
    fn routes_and_guards() {
        let s: Shared = Arc::default();
        assert!(host_ok("127.0.0.1:47610") && host_ok("localhost") && !host_ok("localhost.evil.com") && !host_ok("evil.com:47610"));
        assert_eq!(route("GET", "/", false, false, &s).0, 403);
        assert!(route("GET", "/", true, false, &s).2.contains("Felt worse"));
        assert_eq!(route("POST", "/api/felt-worse", true, false, &s).0, 403);
        assert_eq!(route("POST", "/api/felt-worse", true, true, &s).0, 200);
        assert!(s.lock().unwrap().felt_worse);
        route("POST", "/api/learning/off", true, true, &s);
        // the hub's Updates card: Check now, Restart to update, Go back; header required like every POST
        assert_eq!(route("POST", "/api/update/apply", true, false, &s).0, 403);
        assert_eq!(s.lock().unwrap().update_request, None);
        for what in ["check", "apply", "rollback"] {
            assert_eq!(route("POST", &format!("/api/update/{what}"), true, true, &s).0, 200);
            assert_eq!(s.lock().unwrap().update_request.take().as_deref(), Some(what));
        }
        assert_eq!(s.lock().unwrap().learning_request, Some(false));
        assert_eq!(route("GET", "/nope", true, false, &s).0, 404);
        let fav = route("GET", "/favicon.ico", true, false, &s);
        assert_eq!((fav.0, fav.1), (200, "image/svg+xml"), "the browser's favicon request must not 404");
        assert!(PAGE.contains("rel=\"icon\""), "the page links its own icon");
    }
}
