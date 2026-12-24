//! The signal bus the tray program runs on 127.0.0.1:<bus.port>. Plugins only publish their signals and read everyone's;
//! they never call each other (src/bus.rs is the client).
//!   POST /publish  {"plugin","pid","signals":{name:value},"cost":{"cpu_pct","ram_mb"}}   needs the X-Paceline header
//!   GET  /signals  {"signals":{name:{"value","from","age_s"}},"plugins":{name:{"pid","cpu_pct","ram_mb","age_s"}}}
//! Host must be 127.0.0.1 or localhost (the engine view's DNS-rebinding guard).
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Data {
    signals: BTreeMap<String, (Value, String, Instant)>,
    plugins: BTreeMap<String, (u64, f64, f64, Instant)>,
    /// the adapters that run now (name -> pid), for the window
    running: Value,
}
static DATA: OnceLock<Mutex<Data>> = OnceLock::new();
fn data() -> std::sync::MutexGuard<'static, Data> {
    DATA.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
/// Connections served at once: one more is dropped, so a client that hangs can never pile threads up.
const MOST: usize = 16;
static OPEN: AtomicUsize = AtomicUsize::new(0);

pub fn start(port: u16) -> Result<(), String> {
    let l = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let run = move || loop {
        let Ok((c, _)) = l.accept() else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        if OPEN.fetch_add(1, Ordering::SeqCst) >= MOST {
            OPEN.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let t = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
            let _ = serve(c);
            OPEN.fetch_sub(1, Ordering::SeqCst);
        });
        if t.is_err() {
            OPEN.fetch_sub(1, Ordering::SeqCst);
        }
    };
    std::thread::Builder::new().name("bus".into()).stack_size(128 * 1024).spawn(run).map(|_| ()).map_err(|e| e.to_string())
}

fn serve(mut c: TcpStream) -> std::io::Result<()> {
    c.set_read_timeout(Some(Duration::from_secs(2)))?;
    c.set_write_timeout(Some(Duration::from_secs(2)))?;
    let end = Instant::now() + Duration::from_secs(5); // a client that sends byte by byte
    let (mut buf, mut one) = (Vec::new(), [0u8; 4096]);
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = c.read(&mut one)?;
        if n == 0 || buf.len() > 65536 || Instant::now() > end {
            return Ok(());
        }
        buf.extend_from_slice(&one[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let field = |k: &str| head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(n, _)| n.trim().eq_ignore_ascii_case(k)).map(|(_, v)| v.trim());
    let len = field("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(1 << 20);
    while buf.len() < head_end + 4 + len && Instant::now() < end {
        let n = c.read(&mut one)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&one[..n]);
    }
    let body = &buf[head_end + 4..buf.len().min(head_end + 4 + len)];
    let (code, reply) = route(method, path, field("host").is_some_and(paceline::web::host_ok), field("x-paceline").is_some(), body);
    c.write_all(format!("HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", if code == 200 { "OK" } else { "Error" }, reply.len()).as_bytes())
}

fn route(method: &str, path: &str, host_ok: bool, token: bool, body: &[u8]) -> (u16, String) {
    let no = |code, e: &str| (code, json!({"error": e}).to_string());
    match (method, path) {
        _ if !host_ok => no(403, "forbidden host"),
        ("GET", "/signals") => (200, snapshot().to_string()),
        ("POST", "/publish") if !token => no(403, "missing X-Paceline header"),
        ("POST", "/publish") => match serde_json::from_slice(body).map_err(|e| e.to_string()).and_then(|o| publish(&o)) {
            Ok(()) => (200, "{\"ok\":true}".into()),
            Err(e) => no(400, &e),
        },
        _ => no(404, "not found"),
    }
}

/// Names a client may have on the bus at once: a client that makes up names can never grow it without end.
const MOST_NAMES: usize = 500;
fn publish(o: &Value) -> Result<(), String> {
    let from = o["plugin"].as_str().ok_or("no plugin name")?.to_string();
    let (now, mut d) = (Instant::now(), data());
    for (k, v) in o["signals"].as_object().into_iter().flatten() {
        if d.signals.contains_key(k) || d.signals.len() < MOST_NAMES {
            d.signals.insert(k.clone(), (v.clone(), from.clone(), now));
        }
    }
    if d.plugins.contains_key(&from) || d.plugins.len() < MOST_NAMES {
        d.plugins.insert(from, (o["pid"].as_u64().unwrap_or(0), o["cost"]["cpu_pct"].as_f64().unwrap_or(0.0), o["cost"]["ram_mb"].as_f64().unwrap_or(0.0), now));
    }
    Ok(())
}
pub fn set_running(v: Value) {
    data().running = v;
}
/// Seconds since this plugin last published.
pub fn heard(plugin: &str) -> Option<f64> {
    data().plugins.get(plugin).map(|p| p.3.elapsed().as_secs_f64())
}
fn snapshot() -> Value {
    let d = data();
    let age = |t: &Instant| (t.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let sig: Map<String, Value> = d.signals.iter().map(|(k, (v, from, t))| (k.clone(), json!({"value": v, "from": from, "age_s": age(t)}))).collect();
    let plug: Map<String, Value> = d.plugins.iter().map(|(k, (pid, cpu, ram, t))| (k.clone(), json!({"pid": pid, "cpu_pct": cpu, "ram_mb": ram, "age_s": age(t)}))).collect();
    json!({"signals": sig, "plugins": plug, "running": d.running})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_published_signal_is_read_back_and_strangers_are_refused() {
        let p = r#"{"plugin":"fans","pid":7,"signals":{"temps.cpu":71.6},"cost":{"cpu_pct":0.1,"ram_mb":4.5}}"#.as_bytes();
        assert_eq!(route("POST", "/publish", true, false, p).0, 403);
        assert_eq!(route("POST", "/publish", false, true, p).0, 403);
        assert_eq!(route("POST", "/publish", true, true, b"{}").0, 400);
        assert_eq!(route("POST", "/publish", true, true, b"nonsense").0, 400);
        assert_eq!(route("POST", "/publish", true, true, p).0, 200);
        let r: Value = serde_json::from_str(&route("GET", "/signals", true, false, b"").1).unwrap();
        assert_eq!(r["signals"]["temps.cpu"]["value"], 71.6);
        assert_eq!(r["signals"]["temps.cpu"]["from"], "fans");
        assert_eq!(r["plugins"]["fans"]["pid"], 7);
        assert!(heard("fans").unwrap() < 5.0 && heard("nobody").is_none());
        assert_eq!(route("GET", "/x", true, true, b"").0, 404);
        for i in 0..600 {
            let _ = publish(&json!({"plugin": "x", "signals": {format!("s{i}"): 1}}));
        }
        assert!(data().signals.len() <= MOST_NAMES);
    }
}
