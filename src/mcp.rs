//! Local stdio MCP server (Claude Code): get/validate/diff/apply (dry run by default)/rollback.
//! Every edit is Source::Llm: the engine validator plus the LLM limits (locked sections,
//! terminate/restart, read-only removals). Applied edits stay on probation: while the same game
//! stays in front, the engine judges p99 after the apply and calls ConfigStore::rollback() on a
//! regression (engine.rs, config probation).
//! A partial config object merges into the current config: omitted sections stay unchanged.
use crate::config::{ConfigStore, Source, SCHEMA_TEXT};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub fn tools() -> Value {
    let cfg_arg = json!({"type": "object", "properties": {"config": {"type": "object", "description": "the config, full or partial: a partial object merges into the current config (omitted sections unchanged, arrays replaced whole)"}}, "required": ["config"]});
    json!([
        {"name": "get_config", "description": "Current Paceline config (JSON).", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "get_schema", "description": "JSON Schema 2020-12 of the config.", "inputSchema": {"type": "object", "properties": {}}},
        {"name": "validate_config", "description": "Validate a config (full, or partial: merged into the current one) with the engine validator and the LLM edit limits.", "inputSchema": cfg_arg},
        {"name": "diff_config", "description": "Diff a proposed config (full, or partial: merged into the current one) against the current one.", "inputSchema": cfg_arg},
        {"name": "apply_config", "description": "Apply a config (full, or partial: omitted sections stay unchanged). dry_run defaults to true. With dry_run false the old config is backed up and the change stays on probation: the engine reverts it automatically on regression.",
         "inputSchema": {"type": "object", "properties": {"config": {"type": "object", "description": "full or partial config; a partial object merges into the current config"}, "dry_run": {"type": "boolean", "default": true}}, "required": ["config"]}},
        {"name": "rollback_config", "description": "Restore the previous config.", "inputSchema": {"type": "object", "properties": {}}}
    ])
}

fn text(s: String, err: bool) -> Value {
    json!({"content": [{"type": "text", "text": s}], "isError": err})
}

/// Objects merge recursively; arrays and values replace what they name.
pub fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// A config object (full or partial) is merged into the current config, so omitted sections and
/// fields stay unchanged; a string is taken as the full config text.
fn config_text(store: &ConfigStore, args: &Value) -> Result<String, String> {
    match args.get("config") {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(v @ Value::Object(_)) => {
            let cur = store.load().map_err(|e| format!("current config does not load, partial edit refused: {}", e.join("; ")))?;
            let mut base = serde_json::to_value(cur).map_err(|e| e.to_string())?;
            merge(&mut base, v);
            Ok(base.to_string())
        }
        _ => Err("argument 'config' (a config object, full or partial) is required".into()),
    }
}

pub fn call(store: &mut ConfigStore, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or("");
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    match name {
        "get_config" => match store.load() {
            Ok(c) => text(serde_json::to_string_pretty(&c).unwrap(), false),
            Err(e) => text(e.join("\n"), true),
        },
        "get_schema" => text(SCHEMA_TEXT.into(), false),
        "validate_config" | "diff_config" | "apply_config" => {
            let t = match config_text(store, &args) {
                Ok(t) => t,
                Err(e) => return text(e, true),
            };
            let dry = name != "apply_config" || args.get("dry_run").and_then(|v| v.as_bool()).unwrap_or(true);
            match store.apply(&t, Source::Llm, dry) {
                Err(e) => text(format!("refused:\n{}", e.join("\n")), true),
                Ok(_) if name == "validate_config" => text("valid".into(), false),
                Ok(r) if r.diff.is_empty() => text("no changes".into(), false),
                Ok(r) if !r.applied => text(format!("dry run, nothing written ({} changes):\n{}", r.diff.len(), r.diff.join("\n")), false),
                Ok(r) => text(
                    format!(
                        "applied ({} changes); backup {}; on probation: reverted automatically on regression\n{}",
                        r.diff.len(),
                        r.backup.map(|b| b.display().to_string()).unwrap_or_default(),
                        r.diff.join("\n")
                    ),
                    false,
                ),
            }
        }
        "rollback_config" => match store.rollback() {
            Ok(d) => text(format!("rolled back:\n{}", d.join("\n")), false),
            Err(e) => text(e, true),
        },
        _ => text(format!("unknown tool '{name}'"), true),
    }
}

/// One JSON-RPC message -> optional response (notifications get none).
pub fn handle(store: &mut ConfigStore, req: &Value) -> Option<Value> {
    let id = match req.get("id") {
        Some(i) if !i.is_null() => i.clone(),
        _ => return None,
    };
    let method = req["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2024-11-05"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "paceline", "version": env!("CARGO_PKG_VERSION")}
        }),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => call(store, &req["params"]),
        "ping" => json!({}),
        _ => return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {method}")}})),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

pub fn serve_stdio(store: &mut ConfigStore) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(v) => handle(store, &v),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}})),
        };
        if let Some(r) = resp {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn call_tool(s: &mut ConfigStore, name: &str, args: Value) -> (String, bool) {
        let r = handle(s, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})).unwrap();
        (r["result"]["content"][0]["text"].as_str().unwrap().to_string(), r["result"]["isError"].as_bool().unwrap())
    }

    #[test]
    fn llm_edit_round_trip_realtime_refused_and_rollback() {
        let d = crate::util::test_dir("mcp");
        let mut s = ConfigStore::new(&d);
        let init = handle(&mut s, &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "paceline");
        assert!(handle(&mut s, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());
        let list = handle(&mut s, &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 6);
        let mut c = serde_json::to_value(Config::default()).unwrap();
        c["rules"] = json!([{"name": "game.exe", "priority": "above_normal"}]);
        let (t, err) = call_tool(&mut s, "apply_config", json!({"config": c}));
        assert!(!err && t.starts_with("dry run"), "{t}");
        assert!(!s.path().exists(), "dry run is the default");
        let (t, err) = call_tool(&mut s, "apply_config", json!({"config": c, "dry_run": false}));
        assert!(!err && t.starts_with("applied"), "{t}");
        let (t, _) = call_tool(&mut s, "get_config", json!({}));
        assert!(t.contains("above_normal"));
        let mut rt = c.clone();
        rt["rules"][0]["priority"] = json!("realtime");
        let (t, err) = call_tool(&mut s, "apply_config", json!({"config": rt, "dry_run": false}));
        assert!(err && t.contains("Realtime priority is refused"), "{t}");
        let mut locked = c.clone();
        locked["enforce"]["baseline_days"] = json!(3);
        let (t, err) = call_tool(&mut s, "validate_config", json!({"config": locked}));
        assert!(err && t.contains("cannot edit 'enforce'"));
        let (t, err) = call_tool(&mut s, "diff_config", json!({"config": Config::default()}));
        assert!(!err && t.contains("- rules[0].name"), "{t}");
        let (_, err) = call_tool(&mut s, "rollback_config", json!({}));
        assert!(!err);
        assert_eq!(s.load().unwrap(), Config::default());
        let (_, err) = call_tool(&mut s, "nope", json!({}));
        assert!(err);
        // a partial object merges; omitted sections stay as they are
        let mut full = serde_json::to_value(Config::default()).unwrap();
        full["rules"] = json!([{"name": "game.exe", "priority": "above_normal"}]);
        let (t, err) = call_tool(&mut s, "apply_config", json!({"config": full, "dry_run": false}));
        assert!(!err, "{t}");
        let flip = !Config::default().restraint.enabled;
        let (t, err) = call_tool(&mut s, "apply_config", json!({"config": {"restraint": {"enabled": flip}}, "dry_run": false}));
        assert!(!err, "{t}");
        let now = s.load().unwrap();
        assert_eq!(now.restraint.enabled, flip);
        assert_eq!(now.rules.len(), 1, "omitted rules stay unchanged");
        assert_eq!(now.rules[0].name, "game.exe");
        // the LLM cannot switch the hold (on by default) off or name job roots
        let (t, err) = call_tool(&mut s, "apply_config", json!({"config": {"hold": {"enabled": false, "job_roots": ["node.exe"]}}, "dry_run": false}));
        assert!(err && t.contains("cannot edit 'hold'"), "{t}");
        assert!(s.load().unwrap().hold.enabled);
        let e = handle(&mut s, &json!({"jsonrpc": "2.0", "id": 9, "method": "x/y"})).unwrap();
        assert_eq!(e["error"]["code"], -32601);
    }
}
