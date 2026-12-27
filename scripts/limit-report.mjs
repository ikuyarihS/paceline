#!/usr/bin/env node
// The on/off test of the limit on heavy starts, read from the store: node scripts/limit-report.mjs <data folder or store folder>
// (or PACELINE_ROOT set to the folder Paceline is in)
// Start the test with "paceline.exe jobs test 30", end it with "paceline.exe jobs test off". Blocks run on, off, off, on or the other way round; each
// leaves one row in data\store\limits-<day>.jsonl (src/startlimit.rs, Block). Blocks that were cut short, or in which the
// engine looked for less than half of the time (the PC slept), are left out. Figures are per hour of measured time.
// Exit code 0 = printed, 1 = no store, 2 = no block to compare yet.
import fs from "node:fs";
import path from "node:path";

const given = process.argv[2] || (process.env.PACELINE_ROOT && path.join(process.env.PACELINE_ROOT, "data"));
if (!given) { console.error("usage: node scripts/limit-report.mjs <Paceline's data folder>"); process.exit(1); }
const dir = fs.existsSync(path.join(given, "store")) ? path.join(given, "store") : given;
if (!fs.existsSync(dir)) { console.error(`no such folder: ${dir}`); process.exit(1); }
const rows = fs.readdirSync(dir).filter((f) => /^limits-\d{4}-\d\d-\d\d\.jsonl$/.test(f)).sort()
  .flatMap((f) => fs.readFileSync(path.join(dir, f), "utf8").split(/\r?\n/))
  .flatMap((l) => { try { const r = JSON.parse(l); return typeof r.on === "boolean" && r.secs > 0 ? [r] : []; } catch { return []; } });
const used = rows.filter((r) => r.whole && r.secs >= r.minutes * 30);
const arm = (on) => used.filter((r) => r.on === on), on = arm(true), off = arm(false);
console.log(`${rows.length} blocks stored, ${used.length} whole ones used: ${on.length} with the limit, ${off.length} without it.`);
if (!on.length || !off.length) { console.log("Not enough yet: at least one whole block of each is needed."); process.exit(2); }

const sum = (v, f) => v.reduce((a, r) => a + (f(r) || 0), 0), hours = (v) => sum(v, (r) => r.secs) / 3600;
const median = (v) => { const s = v.filter((x) => typeof x === "number").sort((a, b) => a - b); return s.length ? (s[(s.length - 1) >> 1] + s[s.length >> 1]) / 2 : null; };
const show = (x, d = 1) => x === null || !Number.isFinite(x) ? "-" : x.toFixed(d);
const lines = [
  ["hours measured", (v) => hours(v), 1],
  ["seconds with RAM short, per hour", (v) => sum(v, (r) => r.ram_short_secs) / hours(v), 1],
  ["pages read back from disk, per hour", (v) => sum(v, (r) => r.pages_read) / hours(v), 0],
  ["wake delay, median of the blocks (ms)", (v) => median(v.map((r) => r.late_ms)), 1],
  ["worst wake delay, median of the blocks (ms)", (v) => median(v.map((r) => r.late_worst_ms)), 1],
  ["starts that waited, per hour", (v) => sum(v, (r) => r.waits) / hours(v), 1],
  ["time waited, seconds per hour", (v) => sum(v, (r) => r.waited_secs) / hours(v), 1],
  ["heavy jobs finished, per hour", (v) => sum(v, (r) => r.heavy_done) / hours(v), 1],
  ["share of the time a game ran (%)", (v) => 100 * sum(v, (r) => r.game_secs) / (hours(v) * 3600), 0],
];
const pad = (t, n) => String(t).padEnd(n), left = (t, n) => String(t).padStart(n);
console.log(`\n${pad("", 46)}${left("with", 12)}${left("without", 12)}`);
for (const [name, f, d] of lines) console.log(`${pad(name, 46)}${left(show(f(on), d), 12)}${left(show(f(off), d), 12)}`);

// one block says little: how often does a block with the limit beat its neighbour without it?
const pairs = [];
for (let i = 1; i < used.length; i++) {
  const [a, b] = [used[i - 1], used[i]];
  if (a.on !== b.on && b.ts - a.end < 120) pairs.push(a.on ? [a, b] : [b, a]);
}
const per = (r, k) => r[k] / r.secs, better = pairs.filter(([x, y]) => per(x, "ram_short_secs") < per(y, "ram_short_secs")).length, worse = pairs.filter(([x, y]) => per(x, "ram_short_secs") > per(y, "ram_short_secs")).length;
console.log(`\nNeighbours compared: ${pairs.length}. RAM was short for less time with the limit in ${better}, for more in ${worse}, the same in ${pairs.length - better - worse}.`);
const enough = better + worse >= 8;
console.log(!enough ? "Too few pairs that differ for a verdict (8 are needed): let the test run on." : better >= 2 * worse ? "The limit helps on this PC." : worse >= 2 * better ? "The limit makes it worse on this PC: switch it off." : "No clear difference on this PC.");
