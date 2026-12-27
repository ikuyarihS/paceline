// Render the SERVED view (src/view.html as src/web.rs serves it) with live data, for the design
// receipt: node scripts/render-view.mjs <out dir>
// - a throwaway engine: PACELINE_ROOT = "<out>-root" (fresh), own mutex names and bus port, auto update off, restraint, power plan, hold and learning off, one
//   app rule on a ping.exe it starts itself; one journal row of the round-1 shape (no creation
//   time) names that ping, so the "could not undo" table has a real row from the real replay
// - ONE headless Edge (fresh --user-data-dir inside <out>-root), closed in a finally block
// - PNGs: starting and collecting (desktop 1280 light, mobile 375 dark); then live: desktop
//   1280 and mobile 375, light and dark, plus desktop dark with reduced motion
// - starting: the engine answers /api/status with {"status":null,...} only until its first
//   sample (about 14 ms here), shorter than a page load. This script polls /api/status from the
//   moment the engine starts, keeps that first real answer, and CDP Fetch hands exactly that
//   body to the page for the starting shots (printed as "starting body"). Collecting and live
//   are the engine's answers as they happen.
// Exit 0 = rendered with zero console errors, 1 = console errors or no page, 2 = setup missing.
// Env: PACELINE_BIN (default <temp folder>/paceline-target/release), PACELINE_EDGE, PACELINE_RENDER_PORT.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

// the out dir: the argument, else a caller's <NAME>_UI_OUT variable
const outArg = process.argv.at(2) || Object.entries(process.env).find(([k, v]) => k.endsWith('_UI_OUT') && v)?.[1];
const out = path.resolve(outArg || '');
if (!outArg) { console.error('usage: node scripts/render-view.mjs <out dir>'); process.exit(2); }
const bin = process.env.PACELINE_BIN || path.join(os.tmpdir(), 'paceline-target', 'release');
const edgeExe = process.env.PACELINE_EDGE || 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
const port = Number(process.env.PACELINE_RENDER_PORT || 47651), cdp = port + 1;
for (const f of [path.join(bin, 'paceline-engine.exe'), path.join(bin, 'paceline.exe'), edgeExe]) if (!fs.existsSync(f)) { console.error(`missing ${f}`); process.exit(2); }
const root = out + '-root';
fs.rmSync(root, { recursive: true, force: true });
fs.mkdirSync(path.join(root, 'data', 'store'), { recursive: true });
fs.mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// own mutex names and bus port: the owner's running Paceline holds the default ones (a second engine exits 4)
const env = { ...process.env, PACELINE_ROOT: root, PACELINE_INSTANCE: `render-${port}`, PACELINE_BUS_PORT: String(port + 2) };
const killTree = (pid) => { if (pid) spawnSync('taskkill', ['/PID', String(pid), '/T', '/F'], { windowsHide: true, stdio: 'ignore' }); };
const alive = (p) => p && p.exitCode === null && p.signalCode === null;

let ping = null, engine = null, edge = null, ws = null;
const errs = [];
// every console error or warning counts
let code = 0;
// the engine's first /api/status answer (status null), handed to the page by CDP Fetch
let replay = null;
try {
  fs.writeFileSync(path.join(root, 'data', 'config.json'), JSON.stringify({ rules: [{ name: 'PING.EXE', priority: 'below_normal' }], view: { port }, update: { auto: false }, collective: { download_packs: false }, bus: { port: port + 2 }, restraint: { enabled: false }, power: { enabled: false }, hold: { enabled: false }, learner: { enabled: false } }));
  ping = spawn('ping.exe', ['-n', '300', '127.0.0.1'], { windowsHide: true, stdio: 'ignore' });
  const ts = Math.floor(Date.now() / 1000) - 3600, day = new Date(ts * 1000).toISOString().slice(0, 10);
  fs.writeFileSync(path.join(root, 'data', 'store', `journal-${day}.jsonl`), JSON.stringify({ id: 7, ts, kind: 'live', feature: 'rules', pid: ping.pid, exe: 'PING.EXE', action: { priority: 'below_normal' }, reason: 'rule PING.EXE', before: '0x20' }) + '\n');
  const prof = path.join(root, 'edge-profile');
  edge = spawn(edgeExe, ['--headless=new', '--disable-features=msWindowTabManagerPublic', '--disable-gpu', `--user-data-dir=${prof}`, `--remote-debugging-port=${cdp}`, '--no-first-run', 'about:blank'], { windowsHide: true, stdio: 'ignore' });
  let list = null;
  for (let i = 0; i < 60 && !list; i++) { try { list = await (await fetch(`http://127.0.0.1:${cdp}/json/list`)).json(); } catch { await sleep(250); } }
  const page = list && list.find((t) => t.type === 'page');
  if (!page) throw new Error('no Edge page target');
  ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0; const pend = {};
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (d.id && pend[d.id]) { pend[d.id](d.result ?? d.error); delete pend[d.id]; }
    if (d.method === 'Runtime.consoleAPICalled' && ['error', 'warning'].includes(d.params.type)) errs.push(d.params.type + ': ' + d.params.args.map((a) => a.value ?? a.description).join(' '));
    if (d.method === 'Runtime.exceptionThrown') errs.push('exception: ' + d.params.exceptionDetails.text);
    if (d.method === 'Log.entryAdded' && ['error', 'warning'].includes(d.params.entry.level)) errs.push('log: ' + d.params.entry.text);
    if (d.method === 'Fetch.requestPaused') {
      const p = replay !== null
        ? { method: 'Fetch.fulfillRequest', params: { requestId: d.params.requestId, responseCode: 200, responseHeaders: [{ name: 'Content-Type', value: 'application/json' }], body: Buffer.from(replay).toString('base64') } }
        : { method: 'Fetch.continueRequest', params: { requestId: d.params.requestId } };
      ws.send(JSON.stringify({ id: ++id, ...p }));
    }
  };
  const cmd = (method, params = {}) => new Promise((r) => { const i = ++id; pend[i] = r; ws.send(JSON.stringify({ id: i, method, params })); });
  await cmd('Runtime.enable'); await cmd('Log.enable'); await cmd('Page.enable');
  const info = async () => (await cmd('Runtime.evaluate', { returnByValue: true, expression: `JSON.stringify({w:document.documentElement.scrollWidth,lead:document.getElementById('leadTitle').textContent,facts:document.getElementById('facts').textContent,chartEmpty:(document.querySelector('#cpuBox .chart-empty')||{}).textContent||'',checks:document.querySelectorAll('#conds .cond').length,cannotUndo:document.querySelectorAll('#stuck tbody tr').length,decisions:document.querySelectorAll('#log tr').length,chart:!!document.querySelector('#cpuBox svg')})` })).result.value;
  // one screenshot of the page as it is now (no reload), full content height
  const shoot = async (name, w, h, mobile, scheme, motion) => {
    await cmd('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile });
    await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }, { name: 'prefers-reduced-motion', value: motion }] });
    const m = await cmd('Page.getLayoutMetrics');
    const full = Math.min(Math.ceil((m.cssContentSize || m.contentSize).height), 6000);
    await cmd('Emulation.setDeviceMetricsOverride', { width: w, height: full, deviceScaleFactor: 1, mobile });
    await sleep(300);
    const shot = await cmd('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(path.join(out, `${name}-01.png`), Buffer.from(shot.data, 'base64'));
    console.log(`${name}-01.png ${w}x${full} ${await info()}`);
  };
  // states before live data: the engine starts and its first /api/status answer is kept
  // (starting); then the page's own tick() is called every 50 ms (real fetches) until the
  // collecting state has passed
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'light' }, { name: 'prefers-reduced-motion', value: 'reduce' }] });
  engine = spawn(path.join(bin, 'paceline-engine.exe'), [], { env, windowsHide: true, stdio: 'ignore' });
  const t0 = Date.now();
  let first = null;
  while (first === null && Date.now() - t0 < 30000) { try { first = await (await fetch(`http://127.0.0.1:${port}/api/status`)).text(); } catch { await sleep(1); } }
  if (first === null) throw new Error('engine view did not come up');
  console.log(`starting body (engine, ${Date.now() - t0} ms after start): ${first.slice(0, 120)}`);
  const seen = { starting: false, collecting: false };
  if (JSON.parse(first).status === null) {
    replay = first;
    await cmd('Fetch.enable', { patterns: [{ urlPattern: '*/api/status*', requestStage: 'Request' }] });
    await cmd('Page.navigate', { url: `http://127.0.0.1:${port}/` });
    for (let i = 0; i < 100 && !seen.starting; i++) {
      await sleep(50);
      const r = await cmd('Runtime.evaluate', { returnByValue: true, expression: "(document.getElementById('leadTitle')||{}).textContent" });
      if (r.result && r.result.value === 'Paceline is starting') {
        seen.starting = true;
        await shoot('starting-desktop-light', 1280, 900, false, 'light', 'reduce');
        await shoot('starting-mobile-dark', 375, 812, true, 'dark', 'reduce');
      }
    }
    replay = null;
    await cmd('Fetch.disable');
  }
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
  await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'light' }, { name: 'prefers-reduced-motion', value: 'reduce' }] });
  await cmd('Page.navigate', { url: `http://127.0.0.1:${port}/` });
  while (Date.now() - t0 < 30000 && !seen.collecting) {
    const r = await cmd('Runtime.evaluate', { awaitPromise: true, returnByValue: true, expression: `(typeof tick==='function'?tick():Promise.resolve()).then(()=>JSON.stringify({lead:(document.getElementById('leadTitle')||{}).textContent,collecting:((document.querySelector('#cpuBox .chart-empty')||{}).textContent||'').startsWith('Collecting'),live:!!document.querySelector('#cpuBox svg')}))` });
    const s = JSON.parse((r.result && r.result.value) || '{}');
    if (!seen.collecting && s.collecting && s.lead !== 'Paceline is starting' && s.lead !== 'Paceline is not reachable') {
      seen.collecting = true;
      await shoot('collecting-desktop-light', 1280, 900, false, 'light', 'reduce');
      await shoot('collecting-mobile-dark', 375, 812, true, 'dark', 'reduce');
    } else if (s.live) {
      break;
    }
    await sleep(50);
  }
  console.log(`transient states seen: starting=${seen.starting} collecting=${seen.collecting}`);
  if (!seen.starting || !seen.collecting) code = 1;
  await sleep(Math.max(0, 24000 - (Date.now() - t0))); // samples for the CPU chart, the self-cost line and the decision log
  const shots = [['desktop-light', 1280, 900, false, 'light', 'no-preference'], ['desktop-dark', 1280, 900, false, 'dark', 'no-preference'], ['mobile-light', 375, 812, true, 'light', 'no-preference'], ['mobile-dark', 375, 812, true, 'dark', 'no-preference'], ['desktop-dark-reduced-motion', 1280, 900, false, 'dark', 'reduce']];
  for (const [name, w, h, mobile, scheme, motion] of shots) {
    await cmd('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile });
    await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }, { name: 'prefers-reduced-motion', value: motion }] });
    await cmd('Page.navigate', { url: `http://127.0.0.1:${port}/` });
    await sleep(5000);
    const m = await cmd('Page.getLayoutMetrics');
    const full = Math.min(Math.ceil((m.cssContentSize || m.contentSize).height), 6000);
    await cmd('Emulation.setDeviceMetricsOverride', { width: w, height: full, deviceScaleFactor: 1, mobile });
    await sleep(500);
    const shot = await cmd('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(path.join(out, `${name}-01.png`), Buffer.from(shot.data, 'base64'));
    const info = await cmd('Runtime.evaluate', { expression: `JSON.stringify({w:document.documentElement.scrollWidth,lead:document.getElementById('leadTitle').textContent,checks:document.querySelectorAll('#conds .cond').length,cannotUndo:document.querySelectorAll('#stuck tbody tr').length,decisions:document.querySelectorAll('#log tr').length,chart:!!document.querySelector('#cpuBox svg')})` });
    console.log(`${name}-01.png ${w}x${full} ${info.result && info.result.value}`);
  }
  console.log(`console errors/warnings: ${errs.length ? errs.join(' | ') : 'none'}`);
  if (errs.length) code = 1;
} catch (e) {
  console.error(`render-view: ${e.message}`);
  code = code || 1;
} finally {
  try { if (ws) ws.close(); } catch {}
  // Edge forks renderer and GPU children; killing only the root leaves them,
  // so the whole tree started from our root pid is ended (the pid is ours, never an image name)
  if (edge) { killTree(edge.pid); await sleep(800); }
  if (engine) { spawnSync(path.join(bin, 'paceline.exe'), ['stop'], { env, windowsHide: true, stdio: 'ignore' }); await sleep(3000); if (alive(engine)) killTree(engine.pid); }
  if (ping && alive(ping)) killTree(ping.pid);
}
process.exit(code);
