// Builds ui/app.ico (16..256 px): the Paceline mark. A teal rounded tile holding one white pace line: flat, one
// sharp peak, flat again (a load spike that Paceline smooths back to an even pace). One bold shape, so it reads at
// 16 px on a light and a dark taskbar. PacelineApp.exe carries it (ApplicationIcon); the window and the tray take the
// exe's icon (MainWindow.MakeIcon), and src/web.rs FAVICON plus the view's inline icon draw the same geometry as SVG
// (written to ui/obj/favicon.svg by this script).
// node ui/build-icon.mjs   writes ui/app.ico, ui/obj/favicon.svg and a look-at sheet ui/obj/icon-preview.png
import { mkdirSync, writeFileSync } from "node:fs";
import { deflateSync } from "node:zlib";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ui = dirname(fileURLToPath(import.meta.url));
const SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256];
const TILE = [0x0a, 0x6f, 0x6a]; // the view's light accent; white on it = 6.0:1, and it stands off #202020 and #f3f3f3
const LINE = [0xff, 0xff, 0xff];
// geometry in a 16-unit box (the favicon's viewBox): tile inset, corner radius, the pace line's points and width
const INSET = 0.5, RADIUS = 3.5;
const PTS = [[2.6, 10.2], [5.6, 10.2], [8, 3.6], [10.4, 10.2], [13.4, 10.2]];
const width = (size) => (size <= 20 ? 2.4 : size <= 32 ? 2.1 : 1.8);

function inTile(x, y) {
  const lo = INSET, hi = 16 - INSET, r = RADIUS;
  if (x < lo || x > hi || y < lo || y > hi) return false;
  const cx = Math.min(Math.max(x, lo + r), hi - r), cy = Math.min(Math.max(y, lo + r), hi - r);
  return Math.hypot(x - cx, y - cy) <= r;
}
function distLine(x, y) {
  let best = 1e9;
  for (let i = 0; i + 1 < PTS.length; i++) {
    const [ax, ay] = PTS[i], [bx, by] = PTS[i + 1], dx = bx - ax, dy = by - ay;
    const t = Math.max(0, Math.min(1, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)));
    best = Math.min(best, Math.hypot(x - ax - t * dx, y - ay - t * dy));
  }
  return best;
}
// 0 outside, 1 tile, 2 line (round caps and joins: distance to the polyline)
function shade(x, y, size) {
  if (!inTile(x, y)) return 0;
  return distLine(x, y) <= width(size) / 2 ? 2 : 1;
}

function render(size) {
  const S = size <= 64 ? 8 : 4, px = new Uint8Array(size * size * 4);
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    let r = 0, g = 0, b = 0, n = 0;
    for (let sy = 0; sy < S; sy++) for (let sx = 0; sx < S; sx++) {
      const k = shade(((x + (sx + 0.5) / S) / size) * 16, ((y + (sy + 0.5) / S) / size) * 16, size);
      if (!k) continue;
      const c = k === 2 ? LINE : TILE;
      r += c[0]; g += c[1]; b += c[2]; n++;
    }
    const o = (y * size + x) * 4;
    if (n) { px[o] = Math.round(r / n); px[o + 1] = Math.round(g / n); px[o + 2] = Math.round(b / n); }
    px[o + 3] = Math.round((255 * n) / (S * S));
  }
  return px;
}

const CRC = new Int32Array(256).map((_, n) => { let c = n; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; return c; });
const crc32 = (b) => { let c = -1; for (const x of b) c = CRC[(c ^ x) & 255] ^ (c >>> 8); return (c ^ -1) >>> 0; };
function chunk(type, data) {
  const out = Buffer.alloc(12 + data.length), t = Buffer.from(type, "ascii");
  out.writeUInt32BE(data.length, 0); t.copy(out, 4); data.copy(out, 8);
  out.writeUInt32BE(crc32(Buffer.concat([t, data])), 8 + data.length);
  return out;
}
function png(w, h, px) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0); ihdr.writeUInt32BE(h, 4); ihdr[8] = 8; ihdr[9] = 6;
  const raw = Buffer.alloc(h * (w * 4 + 1));
  for (let y = 0; y < h; y++) Buffer.from(px.buffer, px.byteOffset + y * w * 4, w * 4).copy(raw, y * (w * 4 + 1) + 1);
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(raw, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}
// 32 bpp DIB frame: header, bottom-up BGRA, AND mask (1 = transparent)
function dib(size, px) {
  const maskRow = Math.ceil(size / 32) * 4, xor = size * size * 4, out = Buffer.alloc(40 + xor + maskRow * size);
  out.writeUInt32LE(40, 0); out.writeInt32LE(size, 4); out.writeInt32LE(size * 2, 8); out.writeUInt16LE(1, 12); out.writeUInt16LE(32, 14);
  out.writeUInt32LE(xor + maskRow * size, 20);
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const s = (y * size + x) * 4, d = 40 + ((size - 1 - y) * size + x) * 4;
    out[d] = px[s + 2]; out[d + 1] = px[s + 1]; out[d + 2] = px[s]; out[d + 3] = px[s + 3];
    if (px[s + 3] === 0) out[40 + xor + (size - 1 - y) * maskRow + (x >> 3)] |= 0x80 >> (x & 7);
  }
  return out;
}

const frames = SIZES.map((s) => ({ s, px: render(s) }));
const blobs = frames.map(({ s, px }) => (s >= 128 ? png(s, s, px) : dib(s, px)));
const head = Buffer.alloc(6 + 16 * SIZES.length);
head.writeUInt16LE(0, 0); head.writeUInt16LE(1, 2); head.writeUInt16LE(SIZES.length, 4);
let off = head.length;
SIZES.forEach((s, i) => {
  const e = 6 + 16 * i;
  head[e] = s >= 256 ? 0 : s; head[e + 1] = s >= 256 ? 0 : s;
  head.writeUInt16LE(1, e + 4); head.writeUInt16LE(32, e + 6);
  head.writeUInt32LE(blobs[i].length, e + 8); head.writeUInt32LE(off, e + 12);
  off += blobs[i].length;
});
writeFileSync(join(ui, "app.ico"), Buffer.concat([head, ...blobs]));

// the same art as SVG (16-unit box) for the web view's favicon
const hex = (c) => "#" + c.map((v) => v.toString(16).padStart(2, "0")).join("");
const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect x="${INSET}" y="${INSET}" width="${16 - 2 * INSET}" height="${16 - 2 * INSET}" rx="${RADIUS}" fill="${hex(TILE)}"/><path d="M${PTS.map((p) => p.join(" ")).join("L")}" stroke="${hex(LINE)}" stroke-width="${width(16)}" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>`;
mkdirSync(join(ui, "obj"), { recursive: true });
writeFileSync(join(ui, "obj", "favicon.svg"), svg);

// look-at sheet: 16 px x16, 32 px x8, 256 px x1; top row on #f3f3f3 (light taskbar), bottom row on #202020 (dark)
const W = 768, H = 512, sheet = new Uint8Array(W * H * 4);
for (let y = 0; y < H; y++) for (let x = 0; x < W; x++) {
  const o = (y * W + x) * 4, bg = y < 256 ? 0xf3 : 0x20, col = Math.floor(x / 256);
  const f = frames.find((q) => q.s === [16, 32, 256][col]), sc = 256 / f.s;
  const s = (Math.floor((y % 256) / sc) * f.s + Math.floor((x % 256) / sc)) * 4, a = f.px[s + 3] / 255;
  for (let c = 0; c < 3; c++) sheet[o + c] = Math.round(f.px[s + c] * a + bg * (1 - a));
  sheet[o + 3] = 255;
}
writeFileSync(join(ui, "obj", "icon-preview.png"), png(W, H, sheet));
console.log(`app.ico ${SIZES.join(",")} px, ${off} bytes`);
console.log(svg);
