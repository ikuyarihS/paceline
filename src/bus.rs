//! Client of the tray program's signal bus (src/app/bus.rs serves it on 127.0.0.1:<bus.port>). Plugins only
//! publish their signals and read everyone's; they never call each other. Plain HTTP/1.1 over a
//! TcpStream with short timeouts: a bus that is down costs a plugin one failed connect, and every
//! plugin keeps working alone.
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// The bus port: PACELINE_BUS_PORT (the hub sets it for the plugins it starts), else `cfg_port`.
pub fn port(cfg_port: u16) -> u16 {
    std::env::var("PACELINE_BUS_PORT").ok().and_then(|s| s.parse().ok()).filter(|p| *p >= 1024).unwrap_or(cfg_port)
}

fn request(port: u16, method: &str, path: &str, body: &str) -> Result<String, String> {
    http(port, method, path, body, 1)
}
/// One request to a Paceline server on this PC: the reply's body, or why there is none. `secs`: how long it may take.
pub fn http(port: u16, method: &str, path: &str, body: &str, secs: u64) -> Result<String, String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(secs))).ok();
    s.set_write_timeout(Some(Duration::from_secs(secs))).ok();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Paceline: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut out = String::new();
    s.read_to_string(&mut out).map_err(|e| e.to_string())?;
    let (head, rest) = out.split_once("\r\n\r\n").ok_or("no reply")?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return Err(head.lines().next().unwrap_or("").to_string());
    }
    Ok(rest.to_string())
}

/// What a plugin sends: its name, pid, signals (name -> value) and its own cost.
pub fn publish_body(plugin: &str, pid: u32, signals: &Value, cpu_pct: f64, ram_mb: f64) -> String {
    serde_json::json!({"plugin": plugin, "pid": pid, "signals": signals,
        "cost": {"cpu_pct": (cpu_pct * 100.0).round() / 100.0, "ram_mb": (ram_mb * 10.0).round() / 10.0}})
    .to_string()
}

pub fn publish(port: u16, plugin: &str, signals: &Value, cpu_pct: f64, ram_mb: f64) -> Result<(), String> {
    request(port, "POST", "/publish", &publish_body(plugin, std::process::id(), signals, cpu_pct, ram_mb)).map(|_| ())
}

/// Every signal now: `{"signals": {name: {"value", "from", "age_s"}}, "plugins": {...}}`.
pub fn read(port: u16) -> Result<Value, String> {
    serde_json::from_str(&request(port, "GET", "/signals", "")?).map_err(|e| e.to_string())
}

/// A signal's value when it is fresh (younger than `max_age_s`), else None: a plugin that stopped
/// publishing never leaves a stale "recording" or "game" behind.
pub fn fresh<'a>(all: &'a Value, name: &str, max_age_s: f64) -> Option<&'a Value> {
    let s = all.get("signals")?.get(name)?;
    if s.get("age_s").and_then(|a| a.as_f64()).unwrap_or(f64::MAX) <= max_age_s {
        s.get("value")
    } else {
        None
    }
}

/// CPU % (of the whole PC) and working set MB of this process between two calls: a plugin's
/// own cost, reported to the hub with every publish.
#[derive(Default)]
pub struct Cost {
    prev: Option<(u64, u64)>,
}
impl Cost {
    pub fn sample(&mut self) -> (f64, f64) {
        #[cfg(windows)]
        {
            let Some(u) = crate::collectors::live::self_usage() else { return (0.0, 0.0) };
            let now = crate::util::now_ms();
            let ncpu = crate::collectors::live::logical_cpus().max(1) as f64;
            let cpu = match self.prev {
                Some((t, c)) if now > t => (u.cpu_100ns.saturating_sub(c) as f64 / 10_000.0) / ((now - t) as f64 * ncpu) * 100.0,
                _ => 0.0,
            };
            self.prev = Some((now, u.cpu_100ns));
            (cpu, u.working_set as f64 / 1_048_576.0)
        }
        #[cfg(not(windows))]
        {
            (0.0, 0.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_stale_or_missing_signal_reads_as_none() {
        let all = serde_json::json!({"signals": {"recording.active": {"value": true, "from": "recbox", "age_s": 3.0},
            "game.active": {"value": "game.exe", "from": "process", "age_s": 90.0}}});
        assert_eq!(fresh(&all, "recording.active", 30.0), Some(&Value::Bool(true)));
        assert_eq!(fresh(&all, "game.active", 30.0), None, "90 s old");
        assert_eq!(fresh(&all, "temps", 30.0), None);
        assert_eq!(fresh(&Value::Null, "temps", 30.0), None);
    }
    #[test]
    fn publish_body_rounds_the_cost() {
        let b: Value = serde_json::from_str(&publish_body("fans", 7, &serde_json::json!({"temps.cpu": 71.6}), 0.123456, 12.3456)).unwrap();
        assert_eq!(b["cost"]["cpu_pct"], 0.12);
        assert_eq!(b["cost"]["ram_mb"], 12.3);
        assert_eq!(b["plugin"], "fans");
        assert_eq!(b["pid"], 7);
    }
    #[test]
    fn a_bus_that_is_down_is_an_error_not_a_hang() {
        let t = std::time::Instant::now();
        assert!(publish(9, "x", &Value::Null, 0.0, 0.0).is_err());
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}