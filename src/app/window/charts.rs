//! The drawn views: the load over a range, small line charts, columns, bars and the check ring. Each is a node with its own
//! drawing; what it shows is also said in words (its name), so a screen reader has it too.
use super::fmt::*;
use super::history::Step;
use super::ui::*;
use windows::Win32::Graphics::DirectWrite::IDWriteTextLayout;

pub const BUSY: f64 = 50.0;
pub const MAXED: f64 = 85.0;
pub fn load_role(p: f64) -> C {
    if p > MAXED { C::Bad } else if p >= BUSY { C::Warn } else { C::Calm }
}
pub fn load_word(p: f64) -> &'static str {
    if p > MAXED { "maxed out" } else if p >= BUSY { "busy" } else { "calm" }
}
/// A CPU's or graphics card's temperature: cool, warm from 50, hot from 85 degrees.
pub fn temp_role(t: f64) -> C {
    if t >= MAXED { C::Bad } else if t >= BUSY { C::Warn } else { C::Cool }
}
/// One colour and one word per kind of process: (key, colour, word, what it is).
pub const CATS: [(&str, C, &str, &str); 6] = [
    ("system", C::CatSystem, "Windows", "Windows and its services"),
    ("security", C::CatSecurity, "Security", "Windows Defender and other security tools"),
    ("jobs", C::CatJobs, "Your jobs", "agents, builds and scripts (what the game hold pauses)"),
    ("games", C::CatGames, "Games", "a game Paceline saw running"),
    ("apps", C::Pc, "Apps", "everything else you run"),
    ("other", C::Ctrl, "Short-lived and ended", "processes that started and ended between two looks (compilers, quick tools)"),
];
pub fn cat(k: &str) -> (C, &'static str) {
    CATS.iter().find(|c| c.0 == k).map_or((C::Pc, "Apps"), |c| (c.1, c.2))
}
pub fn cores(c: f64) -> String {
    if c >= 9.95 { format!("{c:.0}") } else if c >= 0.095 { format!("{c:.1}") } else if c > 0.0 { "under 0.1".into() } else { "0".into() }
}

const PAD_L: f32 = 34.0;
const PAD_R: f32 = 64.0;
const PAD_T: f32 = 8.0;
const PAD_B: f32 = 20.0;
const GAP: f32 = 6.0;

fn tip(c: &Canvas, r: R, t: &str, x: f32, y: f32) {
    let l = c.word(t, XS, false);
    let (w, h) = Gfx::size(&l);
    let (bw, bh) = (w + 2.0 * SP2, h + 2.0 * SP1);
    let b = R::new(r.x + (x - bw / 2.0).min(r.w - bw).max(0.0), r.y + (y - bh - SP2).max(0.0), bw, bh);
    c.round(b, 4.0, C::S1);
    c.frame(b, 4.0, C::Line, 1.0);
    c.layout(&l, b.x + SP2, b.y + SP1, C::T1);
}

/// A small line over time: (time, value) points, an optional dashed budget line, the last value at the line's end.
#[derive(Clone)]
pub struct Line {
    pub points: Vec<(f64, f64)>,
    pub max: f64,
    pub height: f32,
    pub role: C,
    pub budget: Option<f64>,
    pub empty: String,
    pub label: fn(f64) -> String,
}
impl Line {
    pub fn node(self, name: String) -> Node {
        if self.points.len() < 2 {
            return text(self.empty, SM, C::T2).al(Al::Center).pad(SP4, self.height / 2.0 - 12.0, SP4, self.height / 2.0 - 12.0);
        }
        draw(self.height, move |c, r, _| self.paint(c, r)).name(name)
    }
    fn paint(&self, c: &Canvas, r: R) {
        let (l, b) = (SP1, 6.0);
        let (p, t0) = (&self.points, self.points[0].0);
        let span = (p[p.len() - 1].0 - t0).max(1.0);
        let x = |t: f64| r.x + l + ((t - t0) / span) as f32 * (r.w - l - PAD_R);
        let y = |v: f64| r.y + PAD_T + (1.0 - (v.clamp(0.0, self.max) / self.max) as f32) * (r.h - PAD_T - b);
        let right = r.right() - PAD_R;
        if let Some(v) = self.budget {
            c.line((r.x + l, y(v)), (right, y(v)), C::Warn, 1.5, &[4.0, 3.0]);
            c.text("budget", right + GAP, y(v) - 8.0, XS, C::Warn, false);
        }
        c.poly(&p.iter().map(|q| (x(q.0), y(q.1))).collect::<Vec<_>>(), self.role, 2.0);
        let last = p[p.len() - 1];
        let (word, h) = ((self.label)(last.1), 16.0);
        let mut ly = y(last.1) - h / 2.0;
        if let Some(v) = self.budget {
            // never on the budget's own word
            if (y(last.1) - y(v)).abs() < h {
                ly = if y(last.1) < y(v) { y(v) - 1.5 * h - 1.0 } else { y(v) + h / 2.0 + 1.0 };
            }
        }
        c.text(&word, x(last.0) + GAP, ly.clamp(r.y, r.bottom() - h), XS, if self.role == C::Pc { C::T2 } else { self.role }, true);
    }
}

/// The checks as a ring of parts (met = accent) with "N" over "of M met".
pub fn ring(met: Vec<bool>) -> Node {
    let (n, k) = (met.len(), met.iter().filter(|m| **m).count());
    draw(132.0, move |c, r, _| {
        let (x, y, rad) = (r.x + 66.0, r.y + 66.0, 60.0);
        let gap = 6.0 / rad / std::f32::consts::TAU;
        for (i, m) in met.iter().enumerate() {
            c.arc(x, y, rad, i as f32 / n as f32 + gap / 2.0, (i + 1) as f32 / n as f32 - gap / 2.0, if *m { C::Acc } else { C::S3 }, 10.0);
        }
        let (a, b) = (c.word(&k.to_string(), XL, true), c.word(&format!("of {n} met"), XS, false));
        let ((aw, ah), (bw, bh)) = (Gfx::size(&a), Gfx::size(&b));
        c.layout(&a, x - aw / 2.0, y - (ah + bh) / 2.0, C::T1);
        c.layout(&b, x - bw / 2.0, y + (ah - bh) / 2.0, C::T2);
    })
    .w(132.0)
    .name(format!("{k} of {n} health checks met"))
}
/// A value against its budget: a tick marks the budget, over it the bar is red.
pub fn budget_bar(v: f64, max: f64, budget: f64, name: String) -> Node {
    draw(14.0, move |c, r, _| {
        c.round(R::new(r.x, r.y + 3.0, r.w, 8.0), 4.0, C::S3);
        if v > 0.0 {
            c.round(R::new(r.x, r.y + 3.0, ((v / max).min(1.0) as f32 * r.w).max(8.0), 8.0), 4.0, if v > budget { C::Bad } else { C::Acc });
        }
        c.fill(R::new((r.x + r.w * (budget / max) as f32).round() - 1.0, r.y, 2.0, 14.0), C::T2);
    })
    .name(name)
}
/// A bar of parts (colour, value) against `max` (0 = their sum), on a track.
pub fn share_bar(parts: Vec<(C, f64)>, max: f64, h: f32) -> Node {
    draw(h, move |c, r, _| {
        c.round(r, 2.0, C::Line);
        let max = if max > 0.0 { max } else { parts.iter().map(|p| p.1).sum() };
        let mut x = 0.0;
        for (role, v) in parts.iter().filter(|p| p.1 > 0.0 && max > 0.0) {
            let w = ((v / max) as f32 * r.w).max(2.0).min(r.w - x);
            if w <= 0.0 {
                break;
            }
            c.round(R::new(r.x + x, r.y, w, r.h), 2.0, *role);
            x += w + 1.0;
        }
    })
    // an empty track that vanishes into what it lies on makes a short bar look like a full one
    .tells(|_, r, on, dark| {
        let k = contrast(C::Line.rgb(dark), on.rgb(dark));
        format!("BAR{} {:.0},{:.0} w{:.0} track={:?} on={on:?} contrast={k:.2}\n", if k < 1.15 { " LOST" } else { "" }, r.x, r.y, r.w, C::Line)
    })
}
pub fn contrast(a: u32, b: u32) -> f64 {
    let ch = |v: u32| {
        let s = (v & 255) as f64 / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    let l = |c: u32| 0.2126 * ch(c >> 16) + 0.7152 * ch(c >> 8) + 0.0722 * ch(c);
    (l(a).max(l(b)) + 0.05) / (l(a).min(l(b)) + 0.05)
}
/// The number just above `v` that reads well on an axis.
fn nice(v: usize) -> usize {
    let mut m = 1;
    loop {
        for k in [1, 2, 5] {
            if k * m >= v.max(2) {
                return k * m;
            }
        }
        m *= 10;
    }
}
/// Columns per time slot, stacked by outcome; `span` seconds up to now.
pub fn columns(buckets: Vec<Vec<(C, usize)>>, span: f64, h: f32, name: String) -> Node {
    draw(h, move |c, r, _| {
        let max = nice(buckets.iter().map(|b| b.iter().map(|p| p.1).sum()).max().unwrap_or(0));
        let (l, right, ph) = (r.x + PAD_L, r.right() - SP2, r.h - PAD_T - PAD_B);
        let y = |v: usize| r.y + PAD_T + (1.0 - v as f32 / max as f32) * ph;
        for g in [0, max / 2, max] {
            let gy = y(g).round();
            c.fill(R::new(l, gy, right - l, 1.0), C::Line);
            let w = measure(c.g, &g.to_string(), XS, false);
            c.text(&g.to_string(), l - GAP - w.0, gy - w.1 / 2.0, XS, C::T3, false);
        }
        let slot = (right - l) / buckets.len() as f32;
        let cw = (slot - (slot * 0.3).min(6.0)).max(2.0);
        for (i, b) in buckets.iter().enumerate() {
            let mut at = 0;
            for (role, n) in b.iter().filter(|p| p.1 > 0) {
                let (y0, y1) = (y(at + n), y(at));
                c.fill(R::new(l + i as f32 * slot + (slot - cw) / 2.0, y0, cw, (y1 - y0 - 1.0).max(1.0)), *role);
                at += n;
            }
        }
        c.text(&format!("{} ago", dur(span)), l, r.bottom() - 16.0, XS, C::T3, false);
        c.text("now", right - measure(c.g, "now", XS, false).0, r.bottom() - 16.0, XS, C::T3, false);
    })
    .name(name)
}
/// The last hour's actions of one part: 12 bars of 5 minutes (an empty one is a hairline).
pub fn strip(counts: Vec<usize>, role: C, name: String) -> Node {
    draw(24.0, move |c, r, _| {
        let (slot, max) = (r.w / counts.len() as f32, counts.iter().copied().max().unwrap_or(0).max(1));
        for (i, n) in counts.iter().enumerate() {
            let h = if *n == 0 { 1.0 } else { (24.0 * *n as f32 / max as f32).max(3.0) };
            c.round(R::new(r.x + i as f32 * slot, r.bottom() - h, (slot - 3.0).max(2.0), h), 1.0, if *n == 0 { C::Line } else { role });
        }
    })
    .name(name)
}
/// One bar per logical core, coloured by its load.
pub fn core_bars(pct: Vec<f64>, name: String) -> Node {
    draw(64.0, move |c, r, _| {
        let n = pct.len().max(1) as f32;
        let gap = if n > 32.0 { 1.0 } else { 3.0 };
        let w = ((r.w - gap * (n - 1.0)) / n).max(1.0);
        for (i, p) in pct.iter().enumerate() {
            let (x, h) = (r.x + i as f32 * (w + gap), (64.0 * p.clamp(0.0, 100.0) as f32 / 100.0).max(2.0));
            c.round(R::new(x, r.y, w, 64.0), 2.0, C::S2);
            c.round(R::new(x, r.bottom() - h, w, h), 2.0, load_role(*p));
        }
    })
    .name(name)
}
/// A small coloured box and its word, for a legend.
pub fn key(role: C, word: &str) -> Node {
    row(6.0, vec![draw(10.0, move |c, r, _| c.round(r, 2.0, role)).w(10.0).mid(), text(word, XS, C::T2).one().mid()])
}

/// The load over a range: calm, busy and maxed-out zones, game time, the lowest to highest sample of each step as a shade
/// with the average as the line (broken where there are no samples, each gap with its reason), RAM dashed, each GPU dotted,
/// Paceline's changes and undos under the axis, and the readings of this moment (with the temperatures) at the right end.
#[derive(Clone, Default)]
pub struct Range {
    pub steps: Vec<Step>,
    pub from: f64,
    pub to: f64,
    pub step: f64,
    pub live: bool,
    pub games: Vec<(f64, f64)>,
    pub changes: Vec<f64>,
    pub undos: Vec<f64>,
    /// CPU, RAM and graphics now, from the engine's status: never a stored step, which reaches the disk a minute late
    pub now: [Option<f64>; 3],
    /// CPU and graphics card temperature now, from the fan app; none = not said
    pub temps: [Option<f64>; 2],
    /// two graphics cards: what each is called and its load now, the one the temperature belongs to first; empty with one
    pub cards: Vec<(String, Option<f64>)>,
    /// samples older than the range are there: a gap at its start is "Paceline was not running"
    pub older: bool,
    pub empty: String,
}
const RANGE_H: f32 = 230.0;
/// room for "GPU 100% 100 °C", and for "NVIDIA 100% 100 °C" with two cards
const RANGE_R: f32 = 116.0;
const RANGE_R2: f32 = 140.0;
/// the colour of each card's line and the space between its dots
pub const CARDS: [(C, f32); 2] = [(C::Gpu, 2.0), (C::Gpu2, 4.5)];
/// One reading at the right end: its words, its temperature, its dot, and the y of its value and of its box.
#[derive(Clone, Debug)]
pub struct End {
    pub words: String,
    pub temp: Option<(String, C)>,
    pub role: C,
    pub y: f32,
    pub top: f32,
}
impl End {
    pub fn all(&self) -> String {
        self.temp.as_ref().map_or(self.words.clone(), |t| format!("{} {}", self.words, t.0))
    }
}
impl Range {
    fn room(&self) -> f32 {
        if self.cards.is_empty() { RANGE_R } else { RANGE_R2 }
    }
    /// The graphics lines of a step: one, or one for each of two cards.
    fn gpus(&self, s: &Step) -> [Option<f64>; 2] {
        if self.cards.is_empty() { [s.gpu, None] } else { s.cards }
    }
    fn gap_secs(&self) -> f64 {
        if self.live { 15.0 } else { self.step * 1.5 }
    }
    /// Where the line breaks, and why. Live samples come from one engine run, so a gap there is the PC asleep (its awake
    /// time stood still) or the engine getting no turn; a stored range cannot tell these from Paceline switched off.
    pub fn gaps(&self) -> Vec<(f64, f64, &'static str)> {
        const STORED: &str = "no reading, Paceline was off or the PC asleep or too busy";
        let end = |s: &Step| if self.live { s.t0 } else { s.t0 + self.step };
        let mut v = Vec::new();
        let mut add = |a: f64, b: f64, w| {
            let (a, b) = (a.max(self.from), b.min(self.to));
            if b > a {
                v.push((a, b, w));
            }
        };
        for p in self.steps.windows(2) {
            let d = p[1].t0 - p[0].t0;
            if d > self.gap_secs() {
                let awake = p[1].awake.zip(p[0].awake).map(|(b, a)| b - a).filter(|x| *x >= 0.0);
                add(end(&p[0]), p[1].t0, match awake {
                    _ if !self.live => STORED,
                    None => "no reading",
                    Some(x) if d - x > d / 2.0 => "no reading, PC asleep",
                    _ => "no reading, PC too busy",
                });
            }
        }
        // up to now: stored samples reach the disk minutes late, so only a longer silence is a gap
        if let Some(l) = self.steps.last() {
            if self.to - end(l) > if self.live { 30.0 } else { self.gap_secs().max(900.0) } {
                add(end(l), self.to, if self.live { "no reading yet" } else { STORED });
            }
        }
        v
    }
    /// The gaps in words, for the line under the chart.
    pub fn gap_words(&self) -> String {
        let g = self.gaps();
        if g.is_empty() {
            return String::new();
        }
        if !self.live {
            return format!(" {} (shaded): {}.", count(g.len(), "gap"), g[0].2);
        }
        let mut why: Vec<&str> = Vec::new();
        g.iter().for_each(|x| if !why.contains(&x.2) { why.push(x.2) });
        why.iter().map(|w| {
            let no: Vec<String> = g.iter().enumerate().filter(|(_, x)| x.2 == *w).map(|(i, _)| (i + 1).to_string()).collect();
            format!(" {} {}: {w}.", if no.len() == 1 { "Gap" } else { "Gaps" }, no.join(", "))
        }).collect()
    }
    /// The end labels. Never on each other, never out of the plot.
    pub fn ends(&self) -> Vec<End> {
        const H: f32 = 16.0;
        let y = |v: f64| 8.0 + (1.0 - (v.clamp(0.0, 100.0) / 100.0) as f32) * (self.plot() - 8.0);
        let mut all = vec![("CPU", self.now[0], self.temps[0], None), ("RAM", self.now[1], None, Some(C::CatSystem))];
        if self.cards.is_empty() {
            all.push(("GPU", self.now[2], self.temps[1], Some(C::Gpu)));
        }
        // the fan app reads the stronger card's temperature
        all.extend(self.cards.iter().zip(CARDS).enumerate().map(|(i, (c, k))| (c.0.as_str(), c.1, self.temps[1].filter(|_| i == 0), Some(k.0))));
        let mut e: Vec<End> = all
            .into_iter()
            .filter_map(|(n, v, t, role)| {
                let v = v?;
                let role = role.unwrap_or(load_role(v));
                Some(End { words: format!("{n} {v:.0}%"), temp: t.map(|t| (format!("{t:.0} °C"), temp_role(t.round()))), role, y: y(v), top: 0.0 })
            })
            .collect();
        if e.is_empty() {
            return vec![End { words: "no live reading".into(), temp: None, role: C::S1, y: 16.0, top: 8.0 }];
        }
        e.sort_by(|a, b| a.y.total_cmp(&b.y));
        // from the highest value down, each beside its dot, or 2 px under the one above when they would touch; what then runs
        // out at the bottom moves the ones above it up
        for i in 0..e.len() {
            e[i].top = (e[i].y - H / 2.0).max(if i == 0 { 0.0 } else { e[i - 1].top + H + 2.0 });
        }
        for i in (0..e.len()).rev() {
            let floor = if i + 1 == e.len() { self.plot() } else { e[i + 1].top - 2.0 };
            e[i].top = e[i].top.min(floor - H);
        }
        e
    }
    fn plot(&self) -> f32 {
        RANGE_H - 34.0
    }
    pub fn node(self, name: String) -> Node {
        let me = std::rc::Rc::new(self);
        let it = me.clone();
        draw(RANGE_H, move |c, r, m| it.paint(c, r, m)).name(name).hovers().tells(move |g, r, _, _| me.tell(g, r))
    }
    /// The words of each gap that fit into its shade: (gap, its words laid out, words, its box, their inset). Each gap says why it
    /// is there, only inside its own shade; the line under the chart says every reason in full.
    fn gap_labels(&self, g: &Gfx, gaps: &[(f64, f64, &'static str)], x: impl Fn(f64) -> f32, top: f32) -> Vec<(usize, IDWriteTextLayout, String, R, f32)> {
        let mut v = Vec::new();
        for (i, gap) in gaps.iter().enumerate() {
            let (a, b) = (x(gap.0), x(gap.1));
            let words = if self.live { [format!("{}: {}", i + 1, gap.2), (i + 1).to_string()] } else { [gap.2.to_string(), "no reading".into()] };
            for w in words {
                let pad = if w.len() < 3 { 0.0 } else { 4.0 };
                let room = b - a - 2.0 * pad;
                if w.split(' ').any(|p| measure(g, p, XS, false).0 > room) {
                    continue;
                }
                let wide = room.min(measure(g, &w, XS, false).0.ceil() + 1.0);
                let l = g.lay(&[Run { text: w.clone(), strong: false, role: None }], &Font { size: XS, role: C::T2, strong: false, wrap: true, al: Al::Center, tab: false }, wide);
                let h = Gfx::size(&l).1;
                if h <= 56.0 {
                    let bw = wide + 2.0 * pad;
                    v.push((i, l, w, R::new((a + b - bw) / 2.0, top, bw, h + 2.0), pad));
                    break;
                }
            }
        }
        v
    }
    /// The end labels and the gaps' labels as they are drawn: OVERLAP, CUT and OUTSIDE name a fault.
    fn tell(&self, g: &Gfx, r: R) -> String {
        let e: Vec<(String, R)> = self.ends().into_iter().map(|e| {
            let s = measure(g, &e.all(), XS, true);
            (e.all(), R::new(r.right() - self.room() + GAP, r.y + e.top, s.0, s.1))
        }).collect();
        let mut o = String::new();
        for (i, (w, b)) in e.iter().enumerate() {
            let over = e.iter().enumerate().any(|(j, x)| j != i && x.1.meets(b));
            let out = b.right() > r.right() + 0.5 || b.y < r.y - 0.5 || b.bottom() > r.bottom() + 0.5;
            o += &format!("CHART-LABEL{}{} {:.0},{:.0} w{:.0} h{:.0} | {w}\n", if over { " OVERLAP" } else { "" }, if out { " CUT" } else { "" }, b.x, b.y, b.w, b.h);
        }
        let gaps = self.gaps();
        let x = |t: f64| self.x(r, t);
        for (i, _, w, b, _) in self.gap_labels(g, &gaps, x, r.y + 26.0) {
            let out = b.x < x(gaps[i].0) - 0.5 || b.right() > x(gaps[i].1) + 0.5;
            o += &format!("CHART-GAP{} {:.0},{:.0} w{:.0} h{:.0} | {w}\n", if out { " OUTSIDE" } else { "" }, b.x, b.y, b.w, b.h);
        }
        o
    }
    fn x(&self, r: R, t: f64) -> f32 {
        let (x0, x1) = (r.x + PAD_L, r.right() - self.room());
        x0 + ((t - self.from) / (self.to - self.from).max(1.0)) as f32 * (x1 - x0)
    }
    fn paint(&self, c: &Canvas, r: R, mouse: Option<(f32, f32)>) {
        let (x0, x1, pt, pb) = (r.x + PAD_L, r.right() - self.room(), r.y + 8.0, r.y + self.plot());
        if x1 - x0 < 40.0 {
            return;
        }
        let x = |t: f64| self.x(r, t);
        let y = |v: f64| pt + (1.0 - (v.clamp(0.0, 100.0) / 100.0) as f32) * (pb - pt);
        let mid = |s: &Step| if self.live { s.t0 } else { (s.t0 + self.step / 2.0).min(self.to) };
        for (a, b, role) in [(BUSY, 0.0, C::Calm), (MAXED, BUSY, C::Warn), (100.0, MAXED, C::Bad)] {
            c.fill_a(R::new(x0, y(a), x1 - x0, y(b) - y(a)), role, 0.1);
        }
        for g in [0.0, BUSY, MAXED, 100.0] {
            let gy = y(g).round();
            c.fill(R::new(x0, gy, x1 - x0, 1.0), C::Line);
            let w = measure(c.g, &format!("{g:.0}%"), XS, false);
            c.text(&format!("{g:.0}%"), x0 - GAP - w.0, gy - w.1 / 2.0, XS, C::T3, false);
        }
        for (a, b) in &self.games {
            let (a, b) = (a.max(self.from), b.min(self.to));
            if b > a {
                let (xa, xb) = (x(a), x(b).max(x(a) + 2.0));
                c.fill_a(R::new(xa, pt, xb - xa, pb - pt), C::CatGames, 0.22);
                if xb - xa > 44.0 {
                    c.text("game", xa + 4.0, pt + 2.0, XS, C::T2, false);
                }
            }
        }
        // before the first sample
        let first = self.steps.first().map(|s| s.t0);
        if first.is_none_or(|f| f > self.from + self.step * 1.5) {
            let xe = first.map_or(x1, x);
            c.fill_a(R::new(x0, pt, xe - x0, pb - pt), C::S3, 0.75);
            let w = if first.is_none() { self.empty.as_str() } else if self.older { "Paceline was not running" } else { "no data yet" };
            if xe - x0 > 90.0 && !w.is_empty() {
                let f = Font { size: SM, role: C::T2, strong: false, wrap: true, al: Al::Center, tab: false };
                let l = c.g.lay(&[Run { text: w.into(), strong: false, role: None }], &f, xe - x0 - 16.0);
                c.layout(&l, x0 + 8.0, (pt + pb - Gfx::size(&l).1) / 2.0, C::T2);
            }
        }
        let gaps = self.gaps();
        gaps.iter().for_each(|g| c.fill_a(R::new(x(g.0), pt, x(g.1) - x(g.0), pb - pt), C::S3, 0.75));
        // the shade and the lines, in runs without gaps, clipped to the plot
        c.clip(R::new(x0, r.y, x1 - x0, r.h), || {
            for run in self.steps.chunk_by(|a, b| b.t0 - a.t0 <= self.gap_secs()) {
                if !self.live && run.iter().any(|s| s.max > s.min) {
                    if run.len() == 1 {
                        c.fill_a(R::new(x(mid(&run[0])) - 2.0, y(run[0].max), 4.0, (y(run[0].min) - y(run[0].max)).max(1.0)), C::Pc, 0.28);
                    } else {
                        c.area(&run.iter().map(|s| (x(mid(s)), y(s.max))).chain(run.iter().rev().map(|s| (x(mid(s)), y(s.min)))).collect::<Vec<_>>(), C::Pc, 0.28);
                    }
                }
                for (i, (role, off)) in CARDS.into_iter().enumerate().rev() {
                    let v = |s: &Step| self.gpus(s)[i];
                    for gpu in run.chunk_by(|a, b| v(a).is_some() == v(b).is_some()).filter(|r| r.len() > 1 && v(&r[0]).is_some()) {
                        dashes(&gpu.iter().map(|s| (x(mid(s)), y(v(s).unwrap()))).collect::<Vec<_>>(), 2.0, off).iter().for_each(|d| c.poly(d, role, 1.75));
                    }
                }
                if run.len() == 1 {
                    c.dot(x(mid(&run[0])), y(run[0].avg), 2.0, C::T1);
                } else {
                    c.poly(&run.iter().map(|s| (x(mid(s)), y(s.avg))).collect::<Vec<_>>(), C::T1, 1.75);
                }
                for ram in run.chunk_by(|a, b| a.ram.is_some() == b.ram.is_some()).filter(|v| v.len() > 1 && v[0].ram.is_some()) {
                    // dashed by length, whatever the steps' distance
                    dashes(&ram.iter().map(|s| (x(mid(s)), y(s.ram.unwrap()))).collect::<Vec<_>>(), 4.5, 3.0).iter().for_each(|d| c.poly(d, C::CatSystem, 1.5));
                }
            }
        });
        for (_, l, _, b, pad) in self.gap_labels(c.g, &gaps, x, pt + 18.0) {
            c.round_a(b, 2.0, C::S1, 0.9);
            c.layout(&l, b.x + pad, b.y + 1.0, C::T2);
        }
        // the readings now
        for e in self.ends() {
            if e.role != C::S1 {
                c.dot(x1, r.y + e.y, 4.5, C::S1);
                c.dot(x1, r.y + e.y, 3.5, e.role);
            }
            c.text(&e.words, x1 + GAP, r.y + e.top, XS, if matches!(e.role, C::Warn | C::Bad) { e.role } else if e.role == C::S1 { C::T2 } else { C::T1 }, true);
            if let Some((t, role)) = &e.temp {
                let all = measure(c.g, &e.all(), XS, true).0;
                c.text(t, x1 + GAP + all - measure(c.g, t, XS, true).0, r.y + e.top, XS, *role, true);
            }
        }
        // Paceline's changes (up) and undos (down) under the axis
        let my = pb + 3.0;
        for (l, up) in [(&self.changes, true), (&self.undos, false)] {
            let mut last = f32::MIN;
            for t in l.iter().filter(|t| **t >= self.from && **t <= self.to) {
                let tx = x(*t);
                if tx - last < 3.0 {
                    continue;
                }
                last = tx;
                let p = if up { [(tx, my), (tx - 3.5, my + 6.0), (tx + 3.5, my + 6.0)] } else { [(tx, my + 13.0), (tx - 3.5, my + 7.0), (tx + 3.5, my + 7.0)] };
                c.area(&p, if up { C::Acc } else { C::T3 }, 1.0);
            }
        }
        let (n, span) = (if r.w >= 640.0 { 5 } else { 3 }, self.to - self.from);
        for i in 0..n {
            let t = self.from + span * i as f64 / (n - 1) as f64;
            let w = if i == n - 1 { "now".into() } else if span > 172_800.0 { format!("{} {}", weekday(t), local(t).d) } else { hm(t) };
            let tw = measure(c.g, &w, XS, false).0;
            c.text(&w, (x(t) - tw / 2.0).min(x1 - tw).max(x0 - 4.0), r.bottom() - 16.0, XS, C::T3, false);
        }
        // the step under the pointer
        let Some((mx, _)) = mouse else { return };
        let Some(s) = self.steps.iter().filter(|s| mid(s) >= self.from).min_by(|a, b| (x(mid(a)) - r.x - mx).abs().total_cmp(&(x(mid(b)) - r.x - mx).abs())) else { return };
        if (x(mid(s)) - r.x - mx).abs() > 24.0 {
            return;
        }
        c.fill(R::new(x(mid(s)) - 0.5, pt, 1.0, pb - pt), C::T3);
        let when = if span > 172_800.0 { format!("{} {}", weekday(s.t0), hm(s.t0)) } else { hm(s.t0) };
        let mut t = if self.live { format!("{when}: CPU {:.0}%", s.avg) } else { format!("{when}: CPU average {:.0}%, low {:.0} to high {:.0}%", s.avg, s.min, s.max) };
        if let Some(v) = s.ram {
            t += &format!(", RAM {v:.0}% in use");
        }
        for (i, v) in self.gpus(s).iter().enumerate() {
            if let Some(v) = v {
                t += &format!(", {} {v:.0}%", self.cards.get(i).map_or("GPU", |c| c.0.as_str()));
            }
        }
        tip(c, r, &t, x(mid(s)) - r.x, y(s.max) - r.y);
    }
}
/// A line cut into dashes of one length.
fn dashes(p: &[(f32, f32)], on: f32, off: f32) -> Vec<Vec<(f32, f32)>> {
    let (mut out, mut cur, mut left, mut draw) = (Vec::new(), vec![p[0]], on, true);
    for w in p.windows(2) {
        let (mut a, b) = (w[0], w[1]);
        loop {
            let d = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
            if d <= left {
                left -= d;
                if draw {
                    cur.push(b);
                }
                break;
            }
            let k = left / d;
            a = (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
            if draw {
                cur.push(a);
                out.push(std::mem::take(&mut cur));
            } else {
                cur = vec![a];
            }
            draw = !draw;
            left = if draw { on } else { off };
        }
    }
    if draw && cur.len() > 1 {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(t0: f64, awake: Option<f64>) -> Step {
        Step { t0, avg: 10.0, min: 5.0, max: 20.0, sat: 0.0, ram: None, gpu: None, cards: [None; 2], awake, n: 1 }
    }
    #[test]
    fn the_end_labels_never_touch_or_leave_the_plot() {
        for now in [[100.0, 100.0, 100.0], [0.0, 0.0, 0.0], [50.0, 51.0, 52.0], [3.0, 90.0, 4.0], [85.4, 85.6, 7.0]] {
            let e = Range { now: now.map(Some), temps: [Some(70.4), Some(100.0)], ..Default::default() }.ends();
            assert_eq!(e.len(), 3);
            for w in e.windows(2) {
                assert!(w[1].top - w[0].top >= 18.0 - 0.01, "{now:?} {e:?}");
            }
            assert!(e[0].top >= 0.0 && e[2].top + 16.0 <= 196.0, "{now:?} {e:?}");
        }
        assert_eq!(Range::default().ends()[0].words, "no live reading");
        assert_eq!(Range { now: [Some(12.4), None, None], ..Default::default() }.ends()[0].all(), "CPU 12%", "no fan app: no temperature");
        let e = Range { now: [Some(12.4), Some(60.0), Some(0.0)], temps: [Some(70.4), Some(40.6)], ..Default::default() }.ends();
        assert_eq!(e.iter().map(End::all).collect::<Vec<_>>(), ["RAM 60%", "CPU 12% 70 °C", "GPU 0% 41 °C"]);
        let two = |a, b| Range { now: [Some(12.4), Some(60.0), Some(19.0)], temps: [Some(70.4), Some(45.0)], cards: vec![("NVIDIA".into(), Some(a)), ("Intel".into(), Some(b))], ..Default::default() }.ends();
        assert_eq!(two(10.0, 9.0).iter().map(End::all).collect::<Vec<_>>(), ["RAM 60%", "CPU 12% 70 °C", "NVIDIA 10% 45 °C", "Intel 9%"], "each card by name, the temperature with its own");
        for (a, b) in [(0.0, 0.0), (100.0, 100.0), (60.0, 60.0), (12.0, 12.0)] {
            let e = two(a, b);
            assert!(e.len() == 4 && e[0].top >= 0.0 && e[3].top + 16.0 <= 196.0 && e.windows(2).all(|w| w[1].top - w[0].top >= 18.0 - 0.01), "{e:?}");
        }
        let hot = Range { now: [Some(1.0), None, None], temps: [Some(84.6), None], ..Default::default() }.ends();
        assert_eq!(hot[0].temp, Some(("85 °C".into(), C::Bad)), "the colour goes by the number shown");
        assert_eq!([49.9, 50.0, 84.9, 85.0].map(temp_role), [C::Cool, C::Warn, C::Warn, C::Bad]);
        for dark in [false, true] {
            assert!([C::Cool, C::Warn, C::Bad].iter().all(|r| contrast(r.rgb(dark), C::S1.rgb(dark)) >= 4.5), "the temperature reads as text");
            assert!(CARDS.iter().all(|k| contrast(k.0.rgb(dark), C::S1.rgb(dark)) >= 3.0));
        }
    }
    #[test]
    fn a_gap_says_why() {
        let r = Range { live: true, from: 0.0, to: 200.0, steps: vec![at(0.0, Some(0.0)), at(2.0, Some(2.0)), at(100.0, Some(4.0)), at(140.0, Some(44.0)), at(160.0, None)], ..Default::default() };
        let g: Vec<_> = r.gaps().iter().map(|g| g.2).collect();
        assert_eq!(g, ["no reading, PC asleep", "no reading, PC too busy", "no reading", "no reading yet"]);
        assert!(r.gap_words().contains("Gap 1: no reading, PC asleep."));
        let r = Range { from: 0.0, to: 2000.0, step: 20.0, steps: vec![at(0.0, None), at(200.0, None), at(1500.0, None)], ..Default::default() };
        assert_eq!(r.gaps().len(), 2, "a stored range is only late, not silent, for 15 minutes");
        assert!(r.gap_words().starts_with(" 2 gaps (shaded)"));
    }
    #[test]
    fn dashes_have_one_length() {
        let d = dashes(&[(0.0, 0.0), (1.0, 0.0), (20.0, 0.0)], 4.0, 2.0);
        assert_eq!(d.len(), 4);
        assert!(d[..3].iter().all(|x| (x[x.len() - 1].0 - x[0].0 - 4.0).abs() < 0.01), "{d:?}");
        assert_eq!((nice(3), nice(7), nice(0), nice(11), nice(100)), (5, 10, 2, 20, 100));
    }
}
