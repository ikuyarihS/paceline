// Probe ("close the edge space"): one differential harness over the config write paths this change touched
// (src/config.rs apply / rollback / backups / lock, src/rules.rs always / never / remove / edit / goal / since / list,
// src/main.rs import). Every trial runs real CLI processes on scratch roots, never the owner's data.
//   shared trials: the base build (dffd236) and this build get the same sequence of the operations both have (an MCP
//     apply_config of a rules change, an MCP rollback_config, a hand edit of config.json, `import <ini> --apply`); after
//     every step config.json must be the same on both. The one ordered difference: the note of an imported rule, which
//     names no other tool and carries the day it was added (" on YYYY-MM-DD", the app's "since"
//     ); it is counted apart, never as a divergence.
//   owner trials: this build only, the same shared operations mixed with the app's owner edits (rules always / never /
//     remove / edit, goal on/off, the app's `import --json --apply`). The TASK is the oracle, checked after every step:
//     O1 config.json validates with the base build and has no key the base schema lacks (the N-1 engine starts)
//     O2 each owner rule holds: the first rule that matches the app is the owner's, with what the owner set (Always
//        prioritize = High, never slowed, a cpu set; Never touch = no action, never slowed; Edit = the values set;
//        Remove = no rule of that name), after any later import, MCP apply or MCP rollback
//     O3 a refused name (protected, anti-cheat, matches nearly every app, empty, a comma) exits non-zero, config unchanged
//     O4 a rollback undoes the newest MCP apply or import only: the MCP rules are as before that apply
//     O5 owner edits never add a probation backup (config-backups/config-*.json count = MCP applies + imports kept)
//     O6 `rules --json` answers; a row the page labels "always" or "never" is the rule the engine uses for that app
//     O7 the goals: goals.json and `rules --json` say what the owner set; no config.lock is held after a step
//     O8 an owner edit while another program holds a backup open: saved (or, when the backup cannot be
//        read, refused with the config unchanged); no rollback runs while the backup's update waits; after the release
//        the owner's rule holds through every rollback (O2)
//   held files: an MCP apply or rollback while the newest backup is held runs the same on both builds
//   edges: no config file, one rule, the 20-backup cap and one past it (21 applies, 22 rollbacks), each goal up and
//     down twice, names: bare word, other case, a folder path, a space, multibyte, wildcards that are and are not broad,
//     notes with and without a day (multibyte, " on " at the end, a bad day).
// Usage: node probes/s15-rules-differential.mjs [--base-bin <base paceline.exe>] [--mine-bin <paceline.exe>]
//        [--trials 200] [--seed 1] [--scratch <dir>]. Exit 0 = 0 divergences, 1 = divergences (listed), 2 = unmeasured.
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";

const arg = (k, d) => { const i = process.argv.indexOf(k); return i > 0 ? process.argv[i + 1] : d; };
const repo = path.resolve(path.dirname(new URL(import.meta.url).pathname.replace(/^\/(\w:)/, "$1")), "..");
const target = process.env.CARGO_TARGET_DIR || path.join(repo, "target");
const BASE_REF = "dffd23639a71b8e752c1a23c836cb11da55fc012";
const MINE = arg("--mine-bin", [path.join(target, "release", "paceline.exe"), path.join(target, "debug", "paceline.exe")].find((p) => fs.existsSync(p)));
let BASE = arg("--base-bin", path.join(target, `n1-${BASE_REF.slice(0, 12)}`, "debug", "paceline.exe"));
const TRIALS = Number(arg("--trials", "200"));
let seed = Number(arg("--seed", "1")) >>> 0;
const SCR = arg("--scratch", path.join(os.tmpdir(), `pl-s15-${process.pid}`));
const unmeasured = (m) => { console.log(`unmeasured: ${m}`); process.exit(2); };
if (!MINE || !fs.existsSync(MINE)) unmeasured(`no paceline.exe of this build (cargo build) under ${target}`);
if (!fs.existsSync(BASE)) {
  // build the base once from the base commit's tree (git archive: read only, no checkout)
  const src = path.join(target, `n1-src-${BASE_REF.slice(0, 12)}`);
  if (!fs.existsSync(path.join(src, "Cargo.toml"))) {
    fs.mkdirSync(src, { recursive: true });
    const tar = path.join(src, "..", `base-${process.pid}.tar`);
    if (spawnSync("git", ["-C", repo, "archive", "--format=tar", "-o", tar, BASE_REF], { windowsHide: true }).status !== 0) unmeasured("git archive of the base failed");
    if (spawnSync("tar", ["-xf", tar, "-C", src], { windowsHide: true }).status !== 0) unmeasured("untar of the base failed");
    fs.rmSync(tar, { force: true });
  }
  const b = spawnSync("cargo", ["build", "--quiet", "--bin", "paceline"], { cwd: src, env: { ...process.env, CARGO_TARGET_DIR: path.join(target, `n1-${BASE_REF.slice(0, 12)}`) }, windowsHide: true, encoding: "utf8" });
  if (b.status !== 0 || !fs.existsSync(BASE)) unmeasured(`base build failed: ${(b.stderr || "").slice(-300)}`);
}
const baseSchema = JSON.parse(spawnSync("git", ["-C", repo, "show", `${BASE_REF}:schema/config.schema.json`], { encoding: "utf8", windowsHide: true }).stdout || "null");
if (!baseSchema) unmeasured("no base schema");

// ---------- seeded random ----------
const rnd = () => { seed = (seed + 0x6d2b79f5) >>> 0; let t = seed; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
const pick = (a) => a[Math.floor(rnd() * a.length)];

// ---------- the TASK's rule semantics (the oracle): glob first match, the app's exe name ----------
const glob = (p, n) => new RegExp("^" + p.toLowerCase().replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".") + "$", "s").test(n.toLowerCase());
const firstRule = (rules, exe) => rules.find((r) => glob(r.name, exe));
const exeName = (raw) => { let t = raw.trim().replace(/^"|"$/g, ""); t = t.split(/[\\/]/).pop().trim(); return !t.includes(".") && !t.includes("*") && !t.includes("?") ? t + ".exe" : t; };
const isPattern = (n) => /[*?]/.test(n);
const noAction = (r) => !r.priority && !r.io_priority && !r.cpu_set && !r.power_plan && !r.action;

// ---------- running the CLI ----------
let n = 0;
function cli(bin, root, args, input) {
  n++;
  const r = spawnSync(bin, args, { input, encoding: "utf8", windowsHide: true, timeout: 60000, env: { ...process.env, PACELINE_ROOT: root, PACELINE_INSTANCE: `s15-${process.pid}` } });
  return { code: r.status, out: r.stdout || "", err: r.stderr || "" };
}
const cfgPath = (root) => path.join(root, "data", "config.json");
const readCfg = (root) => { try { return JSON.parse(fs.readFileSync(cfgPath(root), "utf8").replace(/^\uFEFF/, "")); } catch { return { rules: [] }; } };
const rawCfg = (root) => { try { return fs.readFileSync(cfgPath(root), "utf8"); } catch { return ""; } };
const topList = (root) => { try { return fs.readdirSync(path.join(root, "data", "config-backups")).filter((f) => /^config-\d+\.json$/.test(f)); } catch { return []; } };
const topBackups = (root) => topList(root).length;
const topSeq = (root) => Math.max(0, ...topList(root).map((f) => Number(f.slice(7, -5))));
function mcp(bin, root, tool, args) {
  const msg = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: tool, arguments: args } }) + "\n";
  const r = cli(bin, root, ["mcp"], msg);
  let res = null; try { res = JSON.parse(r.out.split("\n").find((l) => l.trim().startsWith("{"))); } catch {}
  return { ok: !!res && !res.error && !res.result?.isError, text: res?.result?.content?.[0]?.text || r.err };
}
// another program holding a file open: "ReadWrite" shares read and write but not delete (a rename onto it
// fails, as with Python's open()), "None" shares nothing (it cannot even be read). Returns the release.
const nap = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
let holds = 0;
function hold(file, share) {
  const flag = path.join(SCR, `hold-${process.pid}-${holds++}.flag`), ready = flag + ".ready";
  fs.writeFileSync(flag, "");
  const ps = `$h=[IO.File]::Open('${file}','Open','Read','${share}'); New-Item -ItemType File '${ready}' | Out-Null; while (Test-Path '${flag}') { Start-Sleep -Milliseconds 20 }; $h.Close(); Remove-Item '${ready}'`;
  spawn("powershell", ["-NoProfile", "-NonInteractive", "-Command", ps], { windowsHide: true, stdio: "ignore" });
  const t = Date.now();
  while (!fs.existsSync(ready)) { if (Date.now() - t > 20000) { fs.rmSync(flag, { force: true }); unmeasured(`could not hold ${file}`); } nap(20); }
  return () => { fs.rmSync(flag, { force: true }); const t2 = Date.now(); while (fs.existsSync(ready) && Date.now() - t2 < 20000) nap(20); };
}
const backupFile = (root, which) => { const l = topList(root).sort(); return l.length ? path.join(root, "data", "config-backups", which === "oldest" ? l[0] : l[l.length - 1]) : null; };
const markers = (root) => { try { return fs.readdirSync(path.join(root, "data", "config-backups")).filter((f) => f.includes("rebase")); } catch { return []; } };
function newRoot(tag) { const r = path.join(SCR, tag); fs.rmSync(r, { recursive: true, force: true }); fs.mkdirSync(path.join(r, "data", "store"), { recursive: true }); return r; }
const today = new Date().toISOString().slice(0, 10);

// ---------- pools ----------
const LLM = ["llmtool.exe", "helper.exe", "indexer.exe"];
const PRI = ["idle", "below_normal", "normal", "above_normal"];
const OWNER = ["game.exe", "mygame.exe", "valorant.exe", "steam.exe", "Game.EXE", "game", "C:\\Games\\mygame.exe", "x y.exe", "\u30b2\u30fc\u30e0.exe", "steam*.exe", "*game*.exe"];
const REFUSED = ["lsass.exe", "csrss.exe", "*", "*.exe", "*.*", "*e*", "*.e*", "*x*", "?*", "a,b.exe", "   "];
const NOTES = ["", " on ", "x on 2026-12-21", "on 2026-12-21", "\u30b2\u30fc\u30e0 on 2026-12-2", "imported from rules ini on 2026-13-45", "added in the app on 2026-12-01: always prioritize", "never touch, added in the app on 2026-12-02"];
const INIS = {
  wild: "[ProcessDefaults]\nDefaultPriorities=*game*.exe,normal\n",
  fixture: fs.readFileSync(path.join(repo, "probes", "fixtures", "rules.ini"), "utf8"),
  two: "[ProcessDefaults]\nDefaultPriorities=cs2.exe,above normal,helper2.exe,below normal\n",
};
const iniFile = (root, k) => { const p = path.join(root, `${k}.ini`); fs.writeFileSync(p, INIS[k]); return p; };

// ---------- divergences ----------
const div = []; let ordered = 0, trials = 0;
const fail = (trial, step, what) => { if (div.length < 60) console.log(`DIVERGE trial ${trial} step ${step}: ${what}`); div.push(what); };
// ordered: the import note names no other tool and carries the day it was added (the app's "since")
const norm = (c) => JSON.stringify({ ...c, rules: (c.rules || []).map((r) => ({ ...r, note: (r.note || "").replace(/^imported from .*/, "imported") })) });

// ---------- shared operations (both builds) ----------
function sharedOp(bin, root, op, model) {
  const c = readCfg(root);
  if (op.k === "llm") {
    const rules = (c.rules || []).map((r) => ({ ...r }));
    const i = rules.findIndex((r) => r.name === op.name);
    if (op.remove && i >= 0) rules.splice(i, 1); else if (i >= 0) rules[i].priority = op.pri; else rules.push({ name: op.name, priority: op.pri });
    const r = mcp(bin, root, "apply_config", { config: { rules }, dry_run: false });
    return { ok: r.ok, text: r.text };
  }
  if (op.k === "rollback") { const r = mcp(bin, root, "rollback_config", {}); return { ok: r.ok, text: r.text }; }
  if (op.k === "hand") {
    const rules = [...(c.rules || []).filter((r) => r.name !== op.name), { name: op.name, priority: op.pri, ...(op.note ? { note: op.note } : {}) }];
    fs.writeFileSync(cfgPath(root), JSON.stringify({ ...c, rules }, null, 2));
    return { ok: true };
  }
  if (op.k === "import") { const r = cli(bin, root, ["import", iniFile(root, op.ini), "--apply"]); return { ok: r.code === 0, text: r.out + r.err }; }
  // the same MCP apply or rollback while another program holds the newest backup open (read and write shared)
  if (op.k === "heldllm" || op.k === "heldrollback") {
    const f = backupFile(root, "newest"), release = f ? hold(f, "ReadWrite") : () => {};
    try { return sharedOp(bin, root, op.k === "heldllm" ? { ...op, k: "llm" } : { k: "rollback" }); } finally { release(); }
  }
  throw new Error(op.k);
}
const randShared = () => {
  const k = pick(["llm", "llm", "llm", "rollback", "rollback", "hand", "import", "heldllm", "heldrollback"]);
  return k === "llm" || k === "heldllm" ? { k, name: pick(LLM), pri: pick(PRI), remove: rnd() < 0.2 } : k === "hand" ? { k, name: pick(["hand1.exe", "hand2.exe"]), pri: pick(PRI), note: pick(NOTES) } : k === "import" ? { k, ini: pick(Object.keys(INIS)) } : { k };
};

function sharedTrial(t, ops) {
  trials++;
  const a = newRoot(`b${t}`), b = newRoot(`m${t}`);
  ops.forEach((op, s) => {
    const ra = sharedOp(BASE, a, op), rb = sharedOp(MINE, b, op);
    if (ra.ok !== rb.ok) fail(t, s, `${JSON.stringify(op)}: base ok=${ra.ok} mine ok=${rb.ok} (${(rb.text || "").slice(0, 120)})`);
    const ca = readCfg(a), cb = readCfg(b);
    if (JSON.stringify(ca) !== JSON.stringify(cb)) { if (norm(ca) === norm(cb)) ordered++; else fail(t, s, `${JSON.stringify(op)}: config differs\n  base ${JSON.stringify(ca.rules)}\n  mine ${JSON.stringify(cb.rules)}`); }
    if (topBackups(a) !== topBackups(b)) fail(t, s, `${JSON.stringify(op)}: probation backups base ${topBackups(a)} mine ${topBackups(b)}`);
  });
  fs.rmSync(a, { recursive: true, force: true }); fs.rmSync(b, { recursive: true, force: true });
}

// ---------- owner trials (this build; the TASK is the oracle) ----------
function keysOk(obj, schema, at, bad) {
  for (const [k, v] of Object.entries(obj || {})) {
    const s = schema?.properties?.[k];
    if (!s) { bad.push(at + k); continue; }
    if (v && typeof v === "object" && !Array.isArray(v)) keysOk(v, s, `${at}${k}.`, bad);
    if (Array.isArray(v) && s.items?.properties) v.forEach((x) => x && typeof x === "object" && keysOk(x, s.items, `${at}${k}[].`, bad));
  }
  return bad;
}
function ownerTrial(t, ops) {
  trials++;
  const root = newRoot(`o${t}`);
  const intent = new Map(); // lowercase name -> {name, kind: always|never|edit|removed, pri, cores, calm}
  const events = []; // probation backups: {kind, llm: Map before, dropped: [[k, intent]], added: [names]}
  let goals = { smooth: true, cores: true, prioritize: true };
  const llmState = () => new Map((readCfg(root).rules || []).filter((r) => LLM.includes(r.name)).map((r) => [r.name, r.priority]));
  ops.forEach((op, s) => {
    const before = rawCfg(root), beforeCfg = readCfg(root), backups0 = topBackups(root), seq0 = topSeq(root), llm0 = llmState();
    let r;
    if (["llm", "rollback", "hand", "import"].includes(op.k)) r = sharedOp(MINE, root, op);
    else if (op.k === "heldedit") {
      // O8 Always prioritize while another program holds a probation backup open. Shared read and write:
      // saved; while the backup's update waits no rollback runs (refused "busy", config unchanged); after the
      // release every later step finishes it (O2 then holds through rollbacks). Shared nothing (the edit cannot
      // read it): refused, config unchanged.
      const waiting = markers(root), f = backupFile(root, op.which), release = f ? hold(f, op.share) : () => {};
      try {
        const x = cli(MINE, root, ["rules", "always", op.name]); r = { ok: x.code === 0, text: x.out + x.err };
        const nm = exeName(op.name);
        if (waiting.length && !r.ok) {
          // an earlier edit's backup update still waits and this file blocks it: refused as busy, nothing changed
          if (!r.text.includes("busy") || rawCfg(root) !== before) fail(t, s, `O8 edit of '${nm}' refused while ${waiting.join(", ")} waited, but not as busy or the config changed (${r.text.slice(0, 120)})`);
          else console.log(`  O8 trial ${t} step ${s}: refused as busy while ${waiting.join(", ")} waited (expected)`);
        }
        else if (f && op.share === "None") { if (r.ok || rawCfg(root) !== before) fail(t, s, `O8 edit of '${nm}' with ${path.basename(f)} unreadable was not refused or changed the config (${r.text.slice(0, 120)})`); }
        else if (!r.ok) fail(t, s, `O8 edit of '${nm}' with ${f ? path.basename(f) + " held" : "no backup"} failed: ${r.text.slice(0, 160)}`);
        else {
          intent.set(nm.toLowerCase(), { name: nm, kind: "always" });
          if (op.rollbackWhileHeld && markers(root).length) {
            const cur = rawCfg(root), y = mcp(MINE, root, "rollback_config", {});
            if (y.ok || !y.text.includes("busy") || rawCfg(root) !== cur) fail(t, s, `O8 a rollback ran while ${path.basename(f)} was held and its update waited (ok=${y.ok}: ${y.text.slice(0, 120)})`);
          }
        }
      } finally { release(); }
    }
    else if (op.k === "goal") { const x = cli(MINE, root, ["goal", op.which, op.on ? "on" : "off"]); r = { ok: x.code === 0, text: x.err }; }
    else if (op.k === "appimport") { const x = cli(MINE, root, ["import", iniFile(root, op.ini), "--json", "--apply"]); r = { ok: x.code === 0, text: x.out + x.err }; }
    else {
      const args = op.k === "edit" ? ["rules", "edit", op.name, "--priority", op.pri, "--cores", op.cores, "--never-slowed", op.calm ? "yes" : "no"] : ["rules", op.k, op.name];
      const x = cli(MINE, root, args); r = { ok: x.code === 0, text: x.out + x.err };
    }
    const after = readCfg(root), raw = rawCfg(root), name = op.name !== undefined ? exeName(op.name) : null, key = name?.toLowerCase();
    // O3 refusals
    if (op.refused) { if (r.ok || raw !== before) fail(t, s, `O3 ${op.k} '${op.name}' was not refused or changed the config (${r.text.slice(0, 100)})`); }
    else if (["always", "never", "remove", "edit"].includes(op.k)) {
      const had = (beforeCfg.rules || []).some((x) => x.name.toLowerCase() === key) || (beforeCfg.exclusions || []).some((x) => x.toLowerCase() === key);
      if (!r.ok && !((op.k === "remove" || op.k === "edit") && !had)) fail(t, s, `${op.k} '${op.name}' failed: ${r.text.slice(0, 160)}`);
      if (r.ok) {
        if (op.k === "always") intent.set(key, { name, kind: "always" });
        if (op.k === "never") intent.set(key, { name, kind: "never" });
        if (op.k === "remove") intent.set(key, { name, kind: "removed" });
        if (op.k === "edit") intent.set(key, { name, kind: "edit", pri: op.pri, cores: op.cores, calm: op.calm });
      }
    }
    if (op.k === "goal" && r.ok) goals[op.which] = op.on;
    // the model of probation backups
    const added = (after.rules || []).filter((x) => !(beforeCfg.rules || []).some((y) => y.name.toLowerCase() === x.name.toLowerCase())).map((x) => x.name.toLowerCase());
    const changed = (after.rules || []).filter((x) => { const y = (beforeCfg.rules || []).find((y) => y.name.toLowerCase() === x.name.toLowerCase()); return y && JSON.stringify(y) !== JSON.stringify(x); }).map((x) => x.name.toLowerCase());
    if ((op.k === "llm" || op.k === "import") && r.ok && topSeq(root) > seq0) {
      const dropped = [...intent].filter(([k]) => changed.includes(k) || added.includes(k));
      dropped.forEach(([k]) => intent.delete(k));
      events.push({ llm: llm0, dropped, added });
      if (events.length > 20) events.shift();
    }
    // the owner's own import replaces what the owner set earlier for the rules it changes
    if (op.k === "appimport" && r.ok) [...intent].filter(([k]) => changed.includes(k) || added.includes(k)).forEach(([k]) => intent.delete(k));
    if (op.k === "rollback") {
      const e = events.pop();
      if (!e && r.ok) fail(t, s, "O4 a rollback with no MCP apply or import to undo succeeded");
      if (e && !r.ok) fail(t, s, `O4 rollback failed: ${r.text.slice(0, 120)}`);
      if (e && r.ok) {
        const now = llmState();
        if (JSON.stringify([...now].sort()) !== JSON.stringify([...e.llm].sort())) fail(t, s, `O4 rollback left the MCP rules ${JSON.stringify([...now])}, before the apply ${JSON.stringify([...e.llm])}`);
        e.dropped.forEach(([k, v]) => intent.set(k, v));
        e.added.forEach((k) => { if (intent.get(k)?.kind !== "removed") intent.delete(k); });
      }
    }
    if (op.k === "hand") { /* a hand rule never names an owner app */ }
    // O1 N-1
    const bad = keysOk(after, baseSchema, "", []);
    if (bad.length) fail(t, s, `O1 keys the base build refuses: ${bad.join(", ")}`);
    if (fs.existsSync(cfgPath(root)) && s % 3 === 0) { const v = cli(BASE, root, ["validate", cfgPath(root)]); if (v.code !== 0) fail(t, s, `O1 the base build refuses the config: ${(v.out + v.err).slice(0, 160)}`); }
    // O2 owner rules hold
    for (const [k, v] of intent) {
      const rules = after.rules || [];
      const own = rules.find((x) => x.name.toLowerCase() === k);
      if (v.kind === "removed") { if (own) fail(t, s, `O2 '${v.name}' was removed by the owner but has a rule`); continue; }
      if (!own) { fail(t, s, `O2 the owner's rule for '${v.name}' (${v.kind}) is gone after ${JSON.stringify(op)}`); continue; }
      const probe = isPattern(v.name) ? v.name.replace(/\*/g, "zq").replace(/\?/g, "q") : v.name;
      const first = firstRule(rules, probe);
      const exactOther = isPattern(v.name) && rules.some((x) => !isPattern(x.name) && glob(x.name, probe));
      if (!exactOther && first !== own) fail(t, s, `O2 '${probe}' gets '${first?.name}' first, not the owner's '${own.name}' (${v.kind}); order ${rules.map((x) => x.name).join(", ")}`);
      if (v.kind === "always" && !(own.priority === "high" && own.exclude_restraint && own.cpu_set)) fail(t, s, `O2 '${v.name}' always: ${JSON.stringify(own)}`);
      if (v.kind === "never" && !(noAction(own) && own.exclude_restraint)) fail(t, s, `O2 '${v.name}' never: ${JSON.stringify(own)}`);
      if (v.kind === "edit" && !(own.priority === (v.pri === "none" ? undefined : v.pri) && own.cpu_set === (v.cores === "none" ? undefined : v.cores) && !!own.exclude_restraint === v.calm)) fail(t, s, `O2 '${v.name}' edit ${JSON.stringify(v)}: ${JSON.stringify(own)}`);
    }
    // exact owner rules are never shadowed by an earlier pattern (O2 for every exact app the owner named)
    // O5 owner edits add no probation backup
    if (!["llm", "import", "rollback"].includes(op.k) && (topBackups(root) !== backups0 || topSeq(root) !== seq0)) fail(t, s, `O5 ${op.k} changed the probation backups ${backups0} -> ${topBackups(root)}`);
    if (topBackups(root) !== events.length) fail(t, s, `O5 probation backups ${topBackups(root)}, MCP applies and imports kept ${events.length}`);
    // O6 / O7
    if (s % 2 === 0 || s === ops.length - 1) {
      const l = cli(MINE, root, ["rules", "--json"]);
      let v = null; try { v = JSON.parse(l.out); } catch {}
      if (!v) fail(t, s, `O6 rules --json: exit ${l.code} ${l.err.slice(0, 120)}`);
      else {
        for (const row of v.rules) if (!isPattern(row.name) && (row.kind === "always" || row.kind === "never") && firstRule(after.rules || [], row.name)?.name !== row.name && !(after.rules || []).every((x) => x.name !== row.name)) fail(t, s, `O6 the page says '${row.name}' is ${row.kind} but '${firstRule(after.rules, row.name)?.name}' acts first`);
        const on = Object.fromEntries(v.goals.map((g) => [g.key, g.on]));
        if (on.cores !== goals.cores || on.prioritize !== goals.prioritize) fail(t, s, `O7 goals ${JSON.stringify(on)} vs set ${JSON.stringify(goals)}`);
      }
    }
    if (fs.existsSync(path.join(root, "data", "config.lock"))) { try { fs.renameSync(path.join(root, "data", "config.lock"), path.join(root, "data", "config.lock.t")); fs.renameSync(path.join(root, "data", "config.lock.t"), path.join(root, "data", "config.lock")); } catch { fail(t, s, "O7 config.lock is still held after the step"); } }
  });
  fs.rmSync(root, { recursive: true, force: true });
}
const randOwner = () => {
  const k = pick(["always", "always", "never", "remove", "edit", "edit", "goal", "llm", "llm", "rollback", "rollback", "import", "appimport", "hand", "refused", "heldedit"]);
  if (k === "heldedit") return { k, name: pick(OWNER), share: rnd() < 0.8 ? "ReadWrite" : "None", which: rnd() < 0.7 ? "newest" : "oldest", rollbackWhileHeld: rnd() < 0.5 };
  if (k === "refused") return { k: pick(["always", "never"]), name: pick(REFUSED), refused: true };
  if (["always", "never", "remove"].includes(k)) return { k, name: pick(OWNER) };
  if (k === "edit") return { k, name: pick(OWNER), pri: pick(["normal", "above_normal", "high", "none"]), cores: pick(["none", "ALL", "PCORE", "LIST:0,1"]), calm: rnd() < 0.5 };
  if (k === "goal") return { k, which: pick(["smooth", "cores", "prioritize"]), on: rnd() < 0.5 };
  if (k === "appimport") return { k, ini: pick(Object.keys(INIS)) };
  return randShared();
};

// ---------- edges ----------
const t0 = Date.now();
let t = 0;
sharedTrial(t++, [{ k: "rollback" }]); // no config file at all
sharedTrial(t++, [{ k: "llm", name: "llmtool.exe", pri: "normal" }, { k: "rollback" }, { k: "rollback" }]); // one rule, one past empty
sharedTrial(t++, [...Array.from({ length: 21 }, (_, i) => ({ k: "llm", name: LLM[i % 3], pri: PRI[i % 4] })), ...Array.from({ length: 22 }, () => ({ k: "rollback" }))]); // the 20-backup cap and past it
sharedTrial(t++, [{ k: "import", ini: "fixture" }, { k: "import", ini: "fixture" }, { k: "import", ini: "wild" }, { k: "rollback" }, { k: "rollback" }]);
sharedTrial(t++, NOTES.map((note, i) => ({ k: "hand", name: `hand${i % 2}.exe`, pri: "normal", note })));
ownerTrial(t++, ["smooth", "cores", "prioritize"].flatMap((w) => [false, true, false, true].map((on) => ({ k: "goal", which: w, on }))));
ownerTrial(t++, OWNER.map((name) => ({ k: "always", name })));
ownerTrial(t++, REFUSED.flatMap((name) => [{ k: "always", name, refused: true }, { k: "never", name, refused: true }]));
ownerTrial(t++, [{ k: "llm", name: "llmtool.exe", pri: "below_normal" }, { k: "always", name: "valorant.exe" }, { k: "always", name: "steam.exe" }, { k: "rollback" }]); // 
ownerTrial(t++, [{ k: "always", name: "mygame.exe" }, { k: "appimport", ini: "wild" }, { k: "edit", name: "*game*.exe", pri: "normal", cores: "none", calm: false }, { k: "never", name: "*game*.exe" }, { k: "always", name: "*game*.exe" }]); // 
ownerTrial(t++, [{ k: "appimport", ini: "wild" }, { k: "always", name: "mygame.exe" }, { k: "import", ini: "wild" }, { k: "llm", name: "helper.exe", pri: "idle" }, { k: "always", name: "steam*.exe" }, { k: "always", name: "steam.exe" }, { k: "rollback" }, { k: "rollback" }, { k: "rollback" }]);
ownerTrial(t++, [{ k: "never", name: "game.exe" }, { k: "always", name: "Game.EXE" }, { k: "remove", name: "game" }, { k: "remove", name: "game.exe" }, { k: "edit", name: "game.exe", pri: "high", cores: "none", calm: true }]);
// a backup held open by another program, with 0, 1, 2 and 21 backups (the cap and past it), newest and
// oldest, shared read and write or nothing, a rollback while held and after the release
const H = (o) => ({ k: "heldedit", name: "valorant.exe", share: "ReadWrite", which: "newest", rollbackWhileHeld: true, ...o });
ownerTrial(t++, [H({}), { k: "rollback" }]);
ownerTrial(t++, [{ k: "llm", name: "llmtool.exe", pri: "normal" }, H({}), { k: "rollback" }, { k: "rollback" }]);
ownerTrial(t++, [{ k: "llm", name: "llmtool.exe", pri: "normal" }, { k: "llm", name: "helper.exe", pri: "idle" }, H({ which: "oldest" }), { k: "llm", name: "indexer.exe", pri: "idle" }, { k: "rollback" }, { k: "rollback" }, { k: "rollback" }]);
ownerTrial(t++, [{ k: "llm", name: "llmtool.exe", pri: "normal" }, H({ share: "None" }), H({ share: "None", which: "oldest", name: "steam*.exe" }), { k: "rollback" }]);
ownerTrial(t++, [{ k: "llm", name: "llmtool.exe", pri: "normal" }, H({ rollbackWhileHeld: false }), { k: "always", name: "steam.exe" }, { k: "rollback" }]);
ownerTrial(t++, [...Array.from({ length: 21 }, (_, i) => ({ k: "llm", name: LLM[i % 3], pri: PRI[i % 4] })), H({ name: "*game*.exe" }), H({ name: "mygame.exe", which: "oldest" }), ...Array.from({ length: 21 }, () => ({ k: "rollback" }))]);
sharedTrial(t++, [{ k: "heldllm", name: "llmtool.exe", pri: "normal" }, { k: "heldllm", name: "helper.exe", pri: "idle" }, { k: "heldrollback" }, { k: "rollback" }, { k: "heldrollback" }, { k: "rollback" }]);
const edges = t;
// ---------- seeded random ----------
for (let i = 0; i < TRIALS; i++, t++) {
  const len = 4 + Math.floor(rnd() * 8);
  if (i % 3 === 0) sharedTrial(t, Array.from({ length: len }, randShared));
  else ownerTrial(t, Array.from({ length: len }, randOwner));
}
fs.rmSync(SCR, { recursive: true, force: true });
const secs = Math.round((Date.now() - t0) / 1000);
console.log(`HARNESS probes/s15-rules-differential.mjs trials=${trials} (edges ${edges}, random ${TRIALS}, seed ${arg("--seed", "1")}) cli_runs=${n} divergences=${div.length} ordered=${ordered} (import note day) wall=${Math.floor(secs / 60)}m${String(secs % 60).padStart(2, "0")}s`);
process.exit(div.length ? 1 : 0);