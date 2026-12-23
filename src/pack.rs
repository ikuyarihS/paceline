//! Collective learning, language-neutral format (docs/PACK-FORMAT.md), shared with auto-fan-curve.
//! Stats records go up (opt-in; backend is a documented interface only), signed priors packs come
//! down. Aggregation: one record per install, outliers beyond 3 MAD rejected, median, and a prior
//! exists only with >= 3 distinct installs. Packs are ed25519-signed like releases.
use crate::util::{median, unhex};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const PACK_FORMAT: &str = "paceline-pack/1";
pub const STATS_FORMAT: &str = "paceline-stats/1";
pub const MIN_INSTALLS: usize = 3;
pub const PRODUCERS: &[&str] = &["paceline", "auto-fan-curve"];
/// App names that may leave the machine; anything else is sent as "other" and never aggregated.
pub const PUBLIC_APPS: &[&str] = &[
    "cyberpunk2077.exe", "eldenring.exe", "cs2.exe", "valorant-win64-shipping.exe", "fortniteclient-win64-shipping.exe",
    "r5apex.exe", "bg3.exe", "starfield.exe", "witcher3.exe", "rdr2.exe", "helldivers2.exe", "chrome.exe", "msedge.exe",
    "firefox.exe", "code.exe", "discord.exe", "obs64.exe", "steam.exe", "fan-curve",
];

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StatsRecord {
    pub format: String,
    pub producer: String,
    pub install_id: String,
    pub day: String,
    pub hw_class: String,
    pub app: String,
    pub context: String,
    /// "dimension=value", e.g. "cpu_set=PCORE" or "curve=quiet".
    pub arm: String,
    pub trials: u32,
    /// (baseline - arm) / baseline of the metric; positive = better.
    pub median_reward_delta: f64,
    pub app_major: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Prior {
    pub producer: String,
    pub hw_class: String,
    pub app: String,
    pub context: String,
    pub arm: String,
    pub median_reward_delta: f64,
    pub installs: u32,
    pub trials: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    pub format: String,
    pub seq: u64,
    pub created: String,
    pub priors: Vec<Prior>,
}

pub fn check_record(r: &StatsRecord) -> Result<(), String> {
    if r.format != STATS_FORMAT {
        return Err(format!("format '{}'", r.format));
    }
    if !PRODUCERS.contains(&r.producer.as_str()) {
        return Err(format!("producer '{}'", r.producer));
    }
    if r.install_id.len() < 16 || r.install_id.len() > 64 || unhex(&r.install_id).is_err() {
        return Err("install_id must be 16-64 hex chars".into());
    }
    if r.trials == 0 || !r.median_reward_delta.is_finite() || r.median_reward_delta.abs() > 1.0 {
        return Err("out of range".into());
    }
    if !r.arm.contains('=') || crate::util::parse_day(&r.day).is_none() {
        return Err("arm or day malformed".into());
    }
    Ok(())
}

/// What leaves the machine: allowlisted app names only.
pub fn sanitize(mut r: StatsRecord) -> StatsRecord {
    r.app = r.app.to_ascii_lowercase();
    if !PUBLIC_APPS.contains(&r.app.as_str()) {
        r.app = "other".into();
    }
    r
}

/// Robust aggregate. Returns priors and the reasons records were rejected.
pub fn aggregate(records: &[StatsRecord]) -> (Vec<Prior>, Vec<String>) {
    let mut rejected = Vec::new();
    type K = (String, String, String, String, String);
    let mut latest: BTreeMap<(String, K), &StatsRecord> = BTreeMap::new();
    for r in records {
        if let Err(e) = check_record(r) {
            rejected.push(format!("{}: {e}", r.install_id));
            continue;
        }
        if r.app == "other" {
            continue;
        }
        let k: K = (r.producer.clone(), r.hw_class.clone(), r.app.clone(), r.context.clone(), r.arm.clone());
        let slot = latest.entry((r.install_id.clone(), k)).or_insert(r);
        if r.day > slot.day {
            *slot = r;
        }
    }
    let mut groups: BTreeMap<K, Vec<&StatsRecord>> = BTreeMap::new();
    for ((_, k), r) in latest {
        groups.entry(k).or_default().push(r);
    }
    let mut out = Vec::new();
    for (k, rs) in groups {
        if rs.len() < MIN_INSTALLS {
            continue;
        }
        let d: Vec<f64> = rs.iter().map(|r| r.median_reward_delta).collect();
        let m = median(&d).unwrap();
        let dev: Vec<f64> = d.iter().map(|x| (x - m).abs()).collect();
        let lim = (3.0 * median(&dev).unwrap()).max(1e-9);
        let kept: Vec<&&StatsRecord> = rs.iter().filter(|r| (r.median_reward_delta - m).abs() <= lim).collect();
        for r in rs.iter().filter(|r| (r.median_reward_delta - m).abs() > lim) {
            rejected.push(format!("{}: outlier {} for {}", r.install_id, r.median_reward_delta, k.2));
        }
        if kept.len() < MIN_INSTALLS {
            continue;
        }
        let kd: Vec<f64> = kept.iter().map(|r| r.median_reward_delta).collect();
        out.push(Prior {
            producer: k.0,
            hw_class: k.1,
            app: k.2,
            context: k.3,
            arm: k.4,
            median_reward_delta: median(&kd).unwrap(),
            installs: kept.len() as u32,
            trials: kept.iter().map(|r| r.trials).sum(),
        });
    }
    (out, rejected)
}

pub fn public_key_hex(seed: &[u8; 32]) -> String {
    crate::util::hex(SigningKey::from_bytes(seed).verifying_key().as_bytes())
}

pub fn sign_bytes(bytes: &[u8], seed: &[u8; 32]) -> String {
    crate::util::hex(&SigningKey::from_bytes(seed).sign(bytes).to_bytes())
}

pub fn verify_sig(bytes: &[u8], sig_hex: &str, pubkey_hex: &str) -> Result<(), String> {
    if pubkey_hex.trim().is_empty() {
        return Err("no public key configured: unsigned content is refused".into());
    }
    let pk: [u8; 32] = unhex(pubkey_hex)?.try_into().map_err(|_| "public key must be 32 bytes")?;
    let vk = VerifyingKey::from_bytes(&pk).map_err(|e| e.to_string())?;
    let sig = Signature::from_slice(&unhex(sig_hex)?).map_err(|e| e.to_string())?;
    vk.verify_strict(bytes, &sig).map_err(|_| "signature does not verify".to_string())
}

/// Verify a downloaded pack (exact file bytes + detached hex signature).
pub fn verify_pack(bytes: &[u8], sig_hex: &str, pubkey_hex: &str, last_seq: u64) -> Result<Pack, String> {
    verify_sig(bytes, sig_hex, pubkey_hex)?;
    let p: Pack = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if p.format != PACK_FORMAT {
        return Err(format!("pack format '{}'", p.format));
    }
    if p.seq <= last_seq {
        return Err(format!("pack seq {} is not newer than {last_seq} (replay refused)", p.seq));
    }
    for x in &p.priors {
        if (x.installs as usize) < MIN_INSTALLS || !x.median_reward_delta.is_finite() || x.median_reward_delta.abs() > 1.0 {
            return Err(format!("prior for {} breaks the pack rules", x.app));
        }
    }
    Ok(p)
}

/// Priors for one app/context/dimension: arm value -> median reward delta.
pub fn priors_for(p: &Pack, producer: &str, app: &str, hw_class: &str, context: &str, dim: &str) -> BTreeMap<String, f64> {
    p.priors
        .iter()
        .filter(|x| x.producer == producer && x.app.eq_ignore_ascii_case(app) && x.hw_class == hw_class && x.context == context)
        .filter_map(|x| x.arm.strip_prefix(&format!("{dim}=")).map(|v| (v.to_string(), x.median_reward_delta)))
        .collect()
}

/// Upload side (Phase 5): interface only, no backend yet.
pub trait Uploader {
    fn upload(&mut self, invite_token: &str, recs: &[StatsRecord]) -> Result<(), String>;
}

pub struct NoBackend;

impl Uploader for NoBackend {
    fn upload(&mut self, _t: &str, _r: &[StatsRecord]) -> Result<(), String> {
        Err("no upload backend yet (documented interface: docs/PACK-FORMAT.md)".into())
    }
}

/// One upload per install per day.
pub fn may_upload(last_day: &str, today: &str) -> bool {
    last_day != today
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(install: u8, app: &str, d: f64) -> StatsRecord {
        StatsRecord {
            format: STATS_FORMAT.into(),
            producer: "paceline".into(),
            install_id: format!("{install:02x}").repeat(8),
            day: "2026-12-20".into(),
            hw_class: "hybrid-6p8e-20t".into(),
            app: app.into(),
            context: "ac".into(),
            arm: "cpu_set=PCORE".into(),
            trials: 5,
            median_reward_delta: d,
            app_major: 2,
        }
    }

    #[test]
    fn poisoned_upload_leaves_median_unchanged_and_needs_three_installs() {
        let honest = vec![rec(1, "cs2.exe", 0.05), rec(2, "cs2.exe", 0.04), rec(3, "cs2.exe", 0.06)];
        let (p, _) = aggregate(&honest);
        assert_eq!(p.len(), 1);
        let base = p[0].median_reward_delta;
        let mut poisoned = honest.clone();
        poisoned.push(rec(4, "cs2.exe", -0.9));
        let (p2, rej) = aggregate(&poisoned);
        assert_eq!(p2[0].median_reward_delta, base);
        assert!(rej.iter().any(|r| r.contains("outlier")));
        let mut bad = honest.clone();
        bad.push(rec(5, "cs2.exe", 7.0));
        assert!(aggregate(&bad).1.iter().any(|r| r.contains("out of range")));
        let (p3, _) = aggregate(&honest[..2]);
        assert!(p3.is_empty(), "fewer than 3 installs: no prior");
        let mut dup = honest[..2].to_vec();
        dup.push(rec(1, "cs2.exe", 0.05));
        assert!(aggregate(&dup).0.is_empty(), "one install counts once");
        assert_eq!(sanitize(rec(1, "MySecretTool.exe", 0.1)).app, "other");
    }

    #[test]
    fn signed_pack_round_trip_tamper_replay_and_unsigned() {
        let seed = [7u8; 32];
        let pk = public_key_hex(&seed);
        let (priors, _) = aggregate(&[rec(1, "cs2.exe", 0.05), rec(2, "cs2.exe", 0.04), rec(3, "cs2.exe", 0.06)]);
        let pack = Pack { format: PACK_FORMAT.into(), seq: 3, created: "2026-12-20".into(), priors };
        let bytes = serde_json::to_vec_pretty(&pack).unwrap();
        let sig = sign_bytes(&bytes, &seed);
        let p = verify_pack(&bytes, &sig, &pk, 2).unwrap();
        let pr = priors_for(&p, "paceline", "CS2.exe", "hybrid-6p8e-20t", "ac", "cpu_set");
        assert_eq!(pr.get("PCORE"), Some(&0.05));
        let mut t = bytes.clone();
        t[10] ^= 1;
        assert!(verify_pack(&t, &sig, &pk, 2).is_err());
        assert!(verify_pack(&bytes, &sig, &pk, 3).unwrap_err().contains("replay"));
        assert!(verify_pack(&bytes, &sig, "", 0).unwrap_err().contains("unsigned"));
        assert!(verify_pack(&bytes, &sig, &public_key_hex(&[8u8; 32]), 0).is_err());
        assert!(NoBackend.upload("t", &[]).is_err());
        assert!(may_upload("2026-12-19", "2026-12-20") && !may_upload("2026-12-20", "2026-12-20"));
    }
}
