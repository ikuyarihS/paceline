//! Rules ini import (process control rule keys only). Output passes the same validator as
//! hand and LLM edits; anything refused (Realtime, high I/O, unknown values) is skipped and named.
//! Value spellings of the ini are not documented (unconfirmed): words
//! ("below normal") and digits (1 idle .. 5 high, 6 realtime) are both accepted.
use crate::config::{validate, Config, Rule};
use crate::safety::REALTIME_REFUSED;
use std::collections::BTreeMap;

pub struct ImportReport {
    pub config: Config,
    pub notes: Vec<String>,
    pub imported: usize,
    /// Names the import left alone because the owner set Never touch on them (a Never touch
    /// rule, or an entry of the Never touch list): an import never
    /// overrides Never touch. The preview shows each as "Skipped: you set Never touch".
    pub never_touch_skipped: Vec<String>,
    /// Names listed more than once under one ini key, as "<name> (<key>)": the last one is used.
    pub twice: Vec<String>,
}

/// The ini key names as the file writes them, for the preview.
fn key_word(key: &str) -> &str {
    match key {
        "defaultpriorities" => "DefaultPriorities",
        "defaultiopriorities" => "DefaultIOPriorities",
        "defaultaffinitiesex" => "DefaultAffinitiesEx",
        "cpusets" => "CPUSets",
        "defaultpowerschemes" => "DefaultPowerSchemes",
        _ => key,
    }
}

/// True when the owner set Never touch on `name`: a Never touch rule of that name, or an entry
/// of the Never touch list (exact name or pattern) that matches it.
pub fn is_never_touch(base: &Config, name: &str) -> bool {
    base.rules.iter().any(|r| r.name.eq_ignore_ascii_case(name) && crate::rules::is_never(r))
        || base.exclusions.iter().any(|x| x.eq_ignore_ascii_case(name) || crate::config::name_matches(x, name))
}

/// The cores of one `DefaultAffinitiesEx` entry. The real format (from a real file):
/// triples `exe,mask,cpulist`, e.g. `helldivers2.exe,0,2;4;6;8;10`. The mask field "0" means no
/// legacy mask (the list is used), the list is ";"-separated CPU numbers or ranges like 4-7.
/// The mask is never read as CPU 0: a nonzero mask is used only when there is no list, as a bit
/// mask. Values that do not start with a number field are read as a plain core list.
fn affinity_ex(vals: &[String]) -> Result<Vec<String>, String> {
    let num = |v: &str| -> Option<u64> {
        let v = v.trim();
        if let Some(h) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
            return u64::from_str_radix(h, 16).ok();
        }
        (!v.is_empty() && v.chars().all(|c| c.is_ascii_digit())).then(|| v.parse().ok()).flatten()
    };
    match vals {
        [] => Err("no cores given".into()),
        [mask, list @ ..] if num(mask).is_some() && !list.is_empty() => Ok(list.to_vec()),
        [mask] if num(mask).is_some() => match num(mask) {
            Some(0) | None => Err("mask 0 and no core list: no cores given".into()),
            Some(m) => Ok(vec![format!("0x{m:x}")]),
        },
        _ => Ok(vals.to_vec()),
    }
}

/// An ini file's text whatever its encoding: UTF-16 LE or BE (with a BOM, as the process control
/// tool writes its ini; or without one, told by its zero bytes), UTF-8 with or without a BOM.
/// A real ini (UTF-16) failed with "stream did not contain valid UTF-8" when read as UTF-8 only.
pub fn decode_text(b: &[u8]) -> Result<String, String> {
    let utf16 = |b: &[u8], le: bool| -> Result<String, String> {
        let u: Vec<u16> = b.chunks(2).filter(|c| c.len() == 2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
        String::from_utf16(&u).map_err(|e| format!("not valid UTF-16: {e}"))
    };
    if b.starts_with(&[0xff, 0xfe]) {
        return utf16(&b[2..], true);
    }
    if b.starts_with(&[0xfe, 0xff]) {
        return utf16(&b[2..], false);
    }
    if b.starts_with(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8(b[3..].to_vec()).map_err(|e| format!("not valid UTF-8: {e}"));
    }
    // no BOM: ASCII text in UTF-16 has a zero in every other byte
    let n = b.len().min(512) / 2 * 2;
    if n >= 4 {
        let (odd, even) = (b[..n].iter().skip(1).step_by(2).filter(|x| **x == 0).count(), b[..n].iter().step_by(2).filter(|x| **x == 0).count());
        if odd * 2 > n / 2 {
            return utf16(b, true);
        }
        if even * 2 > n / 2 {
            return utf16(b, false);
        }
    }
    String::from_utf8(b.to_vec()).map_err(|e| format!("not valid UTF-8 or UTF-16 text: {e}"))
}
pub fn read_text(p: &std::path::Path) -> Result<String, String> {
    decode_text(&std::fs::read(p).map_err(|e| e.to_string())?)
}

pub fn parse_ini(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut sec = String::new();
    for raw in text.lines() {
        let l = raw.trim().trim_start_matches('\u{feff}');
        if l.is_empty() || l.starts_with(';') || l.starts_with('#') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            sec = l[1..l.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            out.entry(sec.clone()).or_default().insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    out
}

/// Comma list where `\,` is a literal comma.
pub fn split_list(v: &str) -> Vec<String> {
    let (mut out, mut cur) = (Vec::new(), String::new());
    let mut it = v.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && it.peek() == Some(&',') {
            cur.push(',');
            it.next();
        } else if c == ',' {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out.retain(|s| !s.is_empty());
    out
}

fn is_name(t: &str) -> bool {
    let l = t.to_ascii_lowercase();
    l.ends_with(".exe") || l.contains('*') || l.contains('?')
}

/// `name,value[,value...],name,value` -> [(name, values)].
pub fn entries(v: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for t in split_list(v) {
        if is_name(&t) {
            out.push((t.to_ascii_lowercase(), vec![]));
        } else if let Some(last) = out.last_mut() {
            last.1.push(t);
        }
    }
    out
}

fn k(v: &str) -> String {
    v.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

fn pl_priority(v: &str) -> Result<String, String> {
    Ok(match k(v).as_str() {
        "1" | "idle" => "idle",
        "2" | "belownormal" => "below_normal",
        "3" | "normal" => "normal",
        "4" | "abovenormal" => "above_normal",
        "5" | "high" => "high",
        "6" | "realtime" => return Err(REALTIME_REFUSED.into()),
        _ => return Err(format!("unknown priority value '{v}'")),
    }
    .into())
}

fn pl_io(v: &str) -> Result<String, String> {
    Ok(match k(v).as_str() {
        "0" | "verylow" => "very_low",
        "1" | "low" => "low",
        "2" | "normal" => "normal",
        "3" | "high" | "critical" => return Err("I/O priority above normal is not supported".into()),
        _ => return Err(format!("unknown I/O priority value '{v}'")),
    }
    .into())
}

/// "0-3", "8", "0x0F" (mask), "2;4;6;8;10" (the ini's own list form) -> LIST:0,1,2,3,8.
pub fn cpu_list(vals: &[String]) -> Option<String> {
    let mut ids = std::collections::BTreeSet::new();
    for v in vals.iter().flat_map(|v| v.split(';')).map(str::trim).filter(|v| !v.is_empty()) {
        if let Some(h) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
            let m = u64::from_str_radix(h, 16).ok()?;
            (0..64).filter(|b| m >> b & 1 == 1).for_each(|b| {
                ids.insert(b as u32);
            });
        } else if let Some((a, b)) = v.split_once('-') {
            let (a, b): (u32, u32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            if a > b || b > 1023 {
                return None;
            }
            ids.extend(a..=b);
        } else {
            ids.insert(v.parse().ok()?);
        }
    }
    (!ids.is_empty()).then(|| format!("LIST:{}", ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",")))
}

fn upsert<'a>(rules: &'a mut Vec<Rule>, name: &str) -> &'a mut Rule {
    if let Some(i) = rules.iter().position(|r| r.name.eq_ignore_ascii_case(name)) {
        &mut rules[i]
    } else {
        rules.push(Rule { name: name.to_string(), note: crate::rules::IMPORT_NOTE.into(), ..Default::default() });
        rules.last_mut().unwrap()
    }
}

pub fn import(text: &str, base: &Config) -> ImportReport {
    let ini = parse_ini(text);
    let empty = BTreeMap::new();
    let pd = ini.get("processdefaults").unwrap_or(&empty);
    let get = |key: &str| pd.get(key).map(|s| s.as_str()).unwrap_or("");
    let mut rules = base.rules.clone();
    let mut notes = Vec::new();
    if !ini.contains_key("processdefaults") {
        let found: Vec<String> = ini.keys().filter(|k| !k.is_empty()).map(|k| format!("[{k}]")).collect();
        notes.push(format!(
            "no [ProcessDefaults] section in this file (found: {}); rule keys are read only from [ProcessDefaults], OocExclusions from [OutOfControlProcessRestraint]",
            if found.is_empty() { "none".to_string() } else { found.join(", ") }
        ));
    }
    let mut touched = std::collections::BTreeSet::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut twice: Vec<String> = Vec::new();
    // per key: a name listed twice is named in the preview ("listed twice, last one used"), and a
    // Never touch name is skipped and named; returns the entries the import uses
    let mut take = |key: &str, all: Vec<(String, Vec<String>)>| -> Vec<(String, Vec<String>)> {
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for (n, _) in &all {
            *seen.entry(n.clone()).or_default() += 1;
        }
        for (n, c) in &seen {
            if *c > 1 {
                twice.push(format!("{n} ({})", key_word(key)));
            }
        }
        let mut out = Vec::new();
        for (n, v) in all {
            if is_never_touch(base, &n) {
                if !skipped.contains(&n) {
                    skipped.push(n);
                }
                continue;
            }
            out.push((n, v));
        }
        out
    };
    let pri = take("defaultpriorities", entries(get("defaultpriorities")));
    let io = take("defaultiopriorities", entries(get("defaultiopriorities")));
    let aff = take("defaultaffinitiesex", entries(get("defaultaffinitiesex")));
    let sets = take("cpusets", entries(get("cpusets")));
    let plans = take("defaultpowerschemes", entries(get("defaultpowerschemes")));
    for (name, vals) in pri {
        match pl_priority(vals.first().map(|s| s.as_str()).unwrap_or("")) {
            Ok(p) => {
                upsert(&mut rules, &name).priority = Some(p);
                touched.insert(name);
            }
            Err(e) => notes.push(format!("DefaultPriorities {name}: {e} (skipped)")),
        }
    }
    for (name, vals) in io {
        match pl_io(vals.first().map(|s| s.as_str()).unwrap_or("")) {
            Ok(p) => {
                upsert(&mut rules, &name).io_priority = Some(p);
                touched.insert(name);
            }
            Err(e) => notes.push(format!("DefaultIOPriorities {name}: {e} (skipped)")),
        }
    }
    for (key, list) in [("defaultaffinitiesex", aff), ("cpusets", sets)] {
        for (name, vals) in list {
            let vals = if key == "defaultaffinitiesex" {
                match affinity_ex(&vals) {
                    Ok(v) => v,
                    Err(e) => {
                        notes.push(format!("{} {name}: {e} (skipped)", key_word(key)));
                        continue;
                    }
                }
            } else {
                vals
            };
            match cpu_list(&vals) {
                Some(l) => {
                    upsert(&mut rules, &name).cpu_set = Some(l);
                    touched.insert(name);
                }
                None => notes.push(format!("{} {name}: cpu list {vals:?} not understood (skipped)", key_word(key))),
            }
        }
    }
    for (name, vals) in plans {
        let g = vals.first().map(|s| s.trim_matches(|c| c == '{' || c == '}')).unwrap_or("");
        match crate::actuate::plan_name(g) {
            Some(p) => {
                upsert(&mut rules, &name).power_plan = Some(p.to_string());
                touched.insert(name);
            }
            None => notes.push(format!("DefaultPowerSchemes {name}: plan {g} is not balanced or high performance (skipped)")),
        }
    }
    let mut exclusions = base.exclusions.clone();
    if let Some(v) = ini.get("outofcontrolprocessrestraint").and_then(|s| s.get("oocexclusions")) {
        for n in split_list(v) {
            if !exclusions.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                exclusions.push(n.to_ascii_lowercase());
            }
        }
    }
    // each rule passes the shared validator alone; a bad rule is dropped and named
    rules.retain(|r| {
        let probe = Config { rules: vec![r.clone()], ..Default::default() };
        let e = validate(&probe);
        if !e.is_empty() {
            notes.push(format!("rule {}: {} (dropped)", r.name, e.join("; ")));
        }
        e.is_empty()
    });
    // count only names that survived the validator (a protected name is dropped and named)
    let imported = touched.iter().filter(|n| rules.iter().any(|r| r.name.eq_ignore_ascii_case(n))).count();
    let config = Config { rules, exclusions, ..base.clone() };
    ImportReport { config, notes, imported, never_touch_skipped: skipped, twice }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "\u{feff}[ProcessDefaults]\n\
DefaultPriorities=game.exe,above normal,bad.exe,realtime,tool\\,x.exe,2\n\
DefaultIOPriorities=backup.exe,very low,disk.exe,high\n\
DefaultAffinitiesEx=render.exe,0-3,8\n\
CPUSets=game.exe,0x0F\n\
DefaultPowerSchemes=game.exe,{8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c},odd.exe,{11111111-2222-3333-4444-555555555555}\n\
; comment\n\
[OutOfControlProcessRestraint]\n\
OocExclusions=Discord.exe,obs64.exe\n";

    /// A real ini is UTF-16 (BOM FF FE) and its core list is
    /// `DefaultAffinitiesEx=helldivers2.exe,0,2;4;6;8;10` (mask 0, then the list).
    #[test]
    fn utf16_ini_and_the_semicolon_core_list() {
        let text = "[ProcessDefaults]\r\nDefaultPriorities=game.exe,high\r\nDefaultAffinitiesEx=helldivers2.exe,0,2;4;6;8;10,tool.exe,15\r\n[OutOfControlProcessRestraint]\r\nOocExclusions=code - insiders.exe,rg.exe\r\n";
        let mut le = vec![0xff, 0xfe];
        le.extend(text.encode_utf16().flat_map(|u| u.to_le_bytes()));
        let mut be = vec![0xfe, 0xff];
        be.extend(text.encode_utf16().flat_map(|u| u.to_be_bytes()));
        let bare: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        for b in [le, be, bare, text.as_bytes().to_vec(), [&[0xef, 0xbb, 0xbf][..], text.as_bytes()].concat()] {
            let t = decode_text(&b).unwrap();
            let r = import(&t, &Config::default());
            let rule = |n: &str| r.config.rules.iter().find(|x| x.name == n).cloned().unwrap();
            assert_eq!(rule("helldivers2.exe").cpu_set.as_deref(), Some("LIST:2,4,6,8,10"));
            assert_eq!(rule("tool.exe").cpu_set.as_deref(), Some("LIST:0,1,2,3"), "a mask alone: 15 = cores 0 to 3");
            assert_eq!(rule("game.exe").priority.as_deref(), Some("high"));
            assert_eq!(r.imported, 3);
            assert!(r.config.exclusions.contains(&"code - insiders.exe".to_string()));
        }
        assert!(decode_text(&[0xff, 0xfe, 0x00, 0xd8]).is_err(), "a broken UTF-16 file says so");
    }

    #[test]
    fn never_touch_wins_over_an_import_and_twice_is_named() {
        // an import never overrides Never touch (rule form or list form)
        let never = Rule { name: "game.exe".into(), exclude_restraint: true, note: crate::rules::never_note("2026-12-21"), ..Default::default() };
        let base = Config { rules: vec![never.clone()], exclusions: vec!["obs64.exe".into(), "tool*.exe".into()], ..Default::default() };
        let text = "[ProcessDefaults]\r\nDefaultPriorities=game.exe,high,obs64.exe,idle,toolx.exe,high,dup.exe,high,dup.exe,idle\r\nDefaultAffinitiesEx=game.exe,0,2;4\r\n";
        let r = import(text, &base);
        assert_eq!(r.never_touch_skipped, vec!["game.exe", "obs64.exe", "toolx.exe"]);
        assert_eq!(r.twice, vec!["dup.exe (DefaultPriorities)"]);
        assert_eq!(r.config.rules.iter().find(|x| x.name == "game.exe"), Some(&never), "the Never touch rule is unchanged");
        assert!(!r.config.rules.iter().any(|x| x.name == "obs64.exe" || x.name == "toolx.exe"));
        assert_eq!(r.config.rules.iter().find(|x| x.name == "dup.exe").and_then(|x| x.priority.clone()), Some("idle".into()), "last one used");
    }
    #[test]
    fn affinity_triples_never_read_the_mask_as_cpu_0() {
        let text = "[ProcessDefaults]\r\nDefaultAffinitiesEx=a.exe,0,2;4;6;8;10,b.exe,0,4-7,c.exe,0,d.exe,15,e.exe,0x3,1\r\n";
        let r = import(text, &Config::default());
        let cores = |n: &str| r.config.rules.iter().find(|x| x.name == n).and_then(|x| x.cpu_set.clone());
        assert_eq!(cores("a.exe").as_deref(), Some("LIST:2,4,6,8,10"));
        assert_eq!(cores("b.exe").as_deref(), Some("LIST:4,5,6,7"));
        assert_eq!(cores("c.exe"), None, "mask 0, no list: no rule");
        assert!(r.notes.iter().any(|n| n.contains("c.exe") && n.contains("skipped")));
        assert_eq!(cores("d.exe").as_deref(), Some("LIST:0,1,2,3"), "a mask alone is a bit mask");
        assert_eq!(cores("e.exe").as_deref(), Some("LIST:1"), "the list wins over a nonzero mask");
    }
    #[test]
    fn imports_rule_keys_and_refuses_realtime() {
        let r = import(INI, &Config::default());
        let c = &r.config;
        assert!(validate(c).is_empty());
        let game = c.rules.iter().find(|r| r.name == "game.exe").unwrap();
        assert_eq!(game.priority.as_deref(), Some("above_normal"));
        assert_eq!(game.cpu_set.as_deref(), Some("LIST:0,1,2,3"));
        assert_eq!(game.power_plan.as_deref(), Some("high_performance"));
        assert!(c.rules.iter().any(|r| r.name == "tool,x.exe" && r.priority.as_deref() == Some("below_normal")));
        assert!(c.rules.iter().any(|r| r.name == "backup.exe" && r.io_priority.as_deref() == Some("very_low")));
        assert_eq!(c.rules.iter().find(|r| r.name == "render.exe").unwrap().cpu_set.as_deref(), Some("LIST:0,1,2,3,8"));
        assert!(!c.rules.iter().any(|r| r.name == "bad.exe"));
        let notes = r.notes.join("\n");
        assert!(notes.contains("Realtime priority is refused"), "{notes}");
        assert!(notes.contains("disk.exe") && notes.contains("odd.exe"));
        assert_eq!(c.exclusions, vec!["discord.exe", "obs64.exe"]);
        assert_eq!(r.imported, 4);
    }

    #[test]
    fn wrong_section_and_protected_names_are_named() {
        let r = import("[Default]\nDefaultPriorities=game.exe,high\nDefaultIOPriorities=game.exe,low\n", &Config::default());
        assert_eq!(r.imported, 0);
        assert!(r.config.rules.is_empty());
        let notes = r.notes.join("\n").to_ascii_lowercase();
        assert!(notes.contains("no [processdefaults] section") && notes.contains("[default]"), "{notes}");
        // names are exe tokens (lowercased by the parser); "System" itself is refused by the validator test
        let r = import("[ProcessDefaults]\nDefaultPriorities=lsass.exe,5,csrss.exe,1,game.exe,4\n", &Config::default());
        assert_eq!(r.imported, 1, "{:?}", r.notes);
        assert!(!r.config.rules.iter().any(|x| x.name == "lsass.exe" || x.name == "csrss.exe"));
        let notes = r.notes.join("\n");
        assert!(notes.contains("lsass.exe is a protected system process") && notes.contains("csrss.exe is a protected system process"), "{notes}");
        assert!(!notes.contains("no [ProcessDefaults]"), "{notes}");
    }

    #[test]
    fn list_parsing() {
        assert_eq!(split_list("a\\,b,c, ,d"), vec!["a,b", "c", "d"]);
        assert_eq!(cpu_list(&["5-2".into()]), None);
        assert_eq!(cpu_list(&["x".into()]), None);
        assert!(import("", &Config::default()).config.rules.is_empty());
    }
}
