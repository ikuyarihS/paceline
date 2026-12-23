// palette check: WCAG contrast (C-8 text 4.5, C-9 non-text 3) and colour-vision-deficiency separation of status colours
const hex = h => [1,3,5].map(i => parseInt(h.slice(i, i + 2), 16) / 255);
const lin = c => c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
const L = h => { const [r,g,b] = hex(h).map(lin); return 0.2126*r + 0.7152*g + 0.0722*b; };
const cr = (a, b) => { const x = L(a), y = L(b); return (Math.max(x,y) + 0.05) / (Math.min(x,y) + 0.05); };
// Machado 2009 severity 1.0 matrices (linear RGB)
const M = { deutan: [[0.367322,0.860646,-0.227968],[0.280085,0.672501,0.047413],[-0.011820,0.042940,0.968881]],
            protan: [[0.152286,1.052583,-0.204868],[0.114503,0.786281,0.099216],[-0.003882,-0.048116,1.051998]],
            tritan: [[1.255528,-0.076749,-0.178779],[-0.078411,0.930809,0.147602],[0.004733,0.691367,0.303900]] };
const oklab = rgb => { const [r,g,b] = rgb; const l = Math.cbrt(0.4122214708*r+0.5363325363*g+0.0514459929*b), m = Math.cbrt(0.2119034982*r+0.6806995451*g+0.1073969566*b), s = Math.cbrt(0.0883024619*r+0.2817188376*g+0.6299787005*b);
  return [0.2104542553*l+0.7936177850*m-0.0040720468*s, 1.9779984951*l-2.4285922050*m+0.4505937099*s, 0.0259040371*l+0.7827717662*m-0.8086757660*s]; };
const sim = (h, k) => { const v = hex(h).map(lin); if (!k) return v; return M[k].map(row => Math.min(1, Math.max(0, row[0]*v[0]+row[1]*v[1]+row[2]*v[2]))); };
const dE = (a, b, k) => { const x = oklab(sim(a,k)), y = oklab(sim(b,k)); return Math.hypot(x[0]-y[0], x[1]-y[1], x[2]-y[2]) * 100; };
const themes = JSON.parse((await import('fs')).readFileSync(process.argv.at(2) || new URL('./palette.json', import.meta.url), 'utf8'));
let bad = 0;
for (const [name, t] of Object.entries(themes)) {
  for (const [fg, bg, min] of t.pairs) { const r = cr(t.c[fg], t.c[bg]); const ok = r >= min; if (!ok) bad++; console.log(`${name} ${fg} on ${bg}: ${r.toFixed(2)} (min ${min}) ${ok ? 'ok' : 'FAIL'}`); }
  // status: colours that sit side by side as categories (lozenges, outcome dots); pc (the
  // neutral of both line charts and the meter fill) sits next to warn only, as the self-cost line
  // against its budget line, so that one pair is checked in `sep`
  // load: the busy chart's bands and the per-core bars (calm, busy, maxed out); cats: one colour per kind of
  // process in the top list, the category bar and the game bands (Windows, security, your jobs, games, apps,
  // short-lived); each group's colours sit side by side, so each pair is checked like status
  for (const [g, st] of [['status', t.status], ['load', t.load || []], ['cats', t.cats || []]]) {
    let lo = Infinity;
    for (let i = 0; i < st.length; i++) for (let j = i + 1; j < st.length; j++) for (const k of [null, 'deutan', 'protan', 'tritan']) {
      const d = dE(t.c[st[i]], t.c[st[j]], k); const ok = d >= 8; if (!ok) bad++; lo = Math.min(lo, d);
      if (!ok || !k) console.log(`${name} ${st[i]} vs ${st[j]} ${k || 'normal'}: dE ${d.toFixed(1)} ${ok ? 'ok' : 'FAIL'}`);
    }
    if (st.length) console.log(`${name} ${g} min dE over normal, deutan, protan, tritan: ${lo.toFixed(1)}`);
  }
  for (const [a, b2] of t.sep || []) {
    let m = Infinity;
    for (const k of [null, 'deutan', 'protan', 'tritan']) m = Math.min(m, dE(t.c[a], t.c[b2], k));
    const ok = m >= 8; if (!ok) bad++;
    console.log(`${name} ${a} vs ${b2} min dE over normal, deutan, protan, tritan: ${m.toFixed(1)} ${ok ? 'ok' : 'FAIL'}`);
  }
}
console.log(bad ? `palette: ${bad} failures` : 'palette: all checks pass');
process.exit(bad ? 1 : 0);
