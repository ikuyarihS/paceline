// Probe (design round 3, item 5): does the "Right now" panel (or its row neighbour "What each
// part is doing") stretch with a block of unused height under its content?
// Drives the real engine (served view) and ONE headless Edge at 1280 x 900.
//   node probes/panel-fill.mjs <scratch dir>
// Fails (exit 1) when a panel of that row has more unused height under its last content than
// one list row (--row + 2 x --sp-2, read from the page's CSS). Exit 0 = pass, 2 = setup missing.
// Env: PACELINE_BIN (default <temp folder>/paceline-target/release), PACELINE_EDGE, PACELINE_PROBE_PORT.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const dir = process.argv.at(2);
if (!dir) { console.error('usage: node probes/panel-fill.mjs <scratch dir>'); process.exit(2); }
const bin = process.env.PACELINE_BIN || path.join(os.tmpdir(), 'paceline-target', 'release');
const edgeExe = process.env.PACELINE_EDGE || 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const port = Number(process.env.PACELINE_PROBE_PORT || 47671), cdp = port + 1;
for (const f of [path.join(bin, 'paceline-engine.exe'), path.join(bin, 'paceline.exe'), edgeExe]) if (!fs.existsSync(f)) { console.error(`setup: missing ${f}`); process.exit(2); }
const root = path.resolve(dir, 'panel-fill-root');
fs.rmSync(root, { recursive: true, force: true });
fs.mkdirSync(path.join(root, 'data', 'store'), { recursive: true });
fs.writeFileSync(path.join(root, 'data', 'config.json'), JSON.stringify({ view: { port }, update: { auto: false }, collective: { download_packs: false } }));
const env = { ...process.env, PACELINE_ROOT: root };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const alive = (p) => p && p.exitCode === null && p.signalCode === null;
const killTree = (pid) => { if (pid) spawnSync('taskkill', ['/PID', String(pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' }); };

let engine = null, edge = null, ws = null, code = 2;
try {
  engine = spawn(path.join(bin, 'paceline-engine.exe'), [], { env, windowsHide: true, stdio: 'ignore' });
  let ready = false;
  for (let i = 0; i < 120 && !ready; i++) {
    try { const d = await (await fetch(`http://127.0.0.1:${port}/api/status`)).json(); ready = !!(d.status && d.status.modes); } catch {}
    if (!ready) await sleep(250);
  }
  if (!ready) throw new Error('setup: engine view never reported a sample');
  edge = spawn(edgeExe, ['--headless=new', '--disable-features=msWindowTabManagerPublic', '--disable-gpu', `--user-data-dir=${path.join(root, 'edge-profile')}`, `--remote-debugging-port=${cdp}`, '--no-first-run', 'about:blank'], { windowsHide: true, stdio: 'ignore' });
  let list = null;
  for (let i = 0; i < 60 && !list; i++) { try { list = await (await fetch(`http://127.0.0.1:${cdp}/json/list`)).json(); } catch { await sleep(250); } }
  const page = list && list.find((t) => t.type === 'page');
  if (!page) throw new Error('setup: no Edge page target');
  ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0; const pend = {};
  ws.onmessage = (m) => { const d = JSON.parse(m.data); if (d.id && pend[d.id]) { pend[d.id](d.result ?? d.error); delete pend[d.id]; } };
  const cmd = (method, params = {}) => new Promise((r) => { const i = ++id; pend[i] = r; ws.send(JSON.stringify({ id: i, method, params })); });
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
  await cmd('Page.enable');
  await cmd('Page.navigate', { url: `http://127.0.0.1:${port}/` });
  await sleep(5000);
  const r = await cmd('Runtime.evaluate', { returnByValue: true, expression: `(() => {
    const T = n => parseFloat(getComputedStyle(document.documentElement).getPropertyValue(n)) || 0;
    const allowed = T('--row') + 2 * T('--sp-2');
    const panels = [...document.querySelectorAll('section.panel.span-6')].map(s => {
      const r = s.getBoundingClientRect(), pb = parseFloat(getComputedStyle(s).paddingBottom), last = s.lastElementChild.getBoundingClientRect();
      return { panel: document.getElementById(s.getAttribute('aria-labelledby')).textContent, height: Math.round(r.height), unused: Math.round(r.bottom - pb - last.bottom), rows: s.lastElementChild.children.length };
    });
    return { allowed, panels };
  })()` });
  const v = r.result && r.result.value;
  if (!v || v.panels.length !== 2) throw new Error('setup: the two side-by-side panels were not found');
  let bad = 0;
  for (const p of v.panels) { const ok = p.unused <= v.allowed; if (!ok) bad++; console.log(`${p.panel}: height ${p.height} px, ${p.rows} rows, unused under content ${p.unused} px (max ${v.allowed}) ${ok ? 'ok' : 'FAIL'}`); }
  console.log(bad ? `panel-fill: FAIL (${bad} panel stretched past one list row)` : 'panel-fill: pass');
  code = bad ? 1 : 0;
} catch (e) {
  console.error(`panel-fill: ${e.message}`);
  code = 2;
} finally {
  try { if (ws) ws.close(); } catch {}
  if (edge) { edge.kill(); await sleep(800); if (alive(edge)) killTree(edge.pid); }
  if (engine) { spawnSync(path.join(bin, 'paceline.exe'), ['stop'], { env, windowsHide: true, stdio: 'ignore' }); await sleep(3000); if (alive(engine)) killTree(engine.pid); }
}
process.exit(code);
