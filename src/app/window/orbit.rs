//! The orbit on the Overview: the program in use in the middle with its answer time, the cores around it, the other programs
//! on the rings Normal, Slowed and Paused, and the last 24 hours as the outer ring.
//!
//! Everything shown is a reading: the size of a program and the length of its trail are its share of the CPU, all of it turns
//! as fast as the PC is busy, the ring in the middle beats once for each new answer time, a wave goes out when Paceline
//! helps. All programs turn together, each in its own part of the circle, so none ever passes another or hides its name.
//!
//! What stands still is drawn on the page (`page`); what moves is a small picture of its own laid over it (`movers`), so a
//! step costs only the places it leaves and reaches. How often there is a step: `wait`.
use super::fmt::*;
use super::ui::*;
use super::Back;
use std::collections::HashMap;
use std::f32::consts::TAU;
use windows_sys::Win32::Graphics::Gdi::*;

/// The rings, in parts of the core ring's size.
pub const NORMAL: usize = 0;
pub const SLOWED: usize = 1;
pub const PAUSED: usize = 2;
pub const RINGS: [(f32, &str); 3] = [(1.72, "Normal"), (2.18, "Slowed"), (2.62, "Paused")];
/// The outer edge of the cores.
const CORE_EDGE: f32 = 1.15;
/// The longest name beside a program, its box's height, and the part of the circle each program keeps to itself.
const NAME_W: f32 = 98.0;
const NAME_H: f32 = 17.0;
const SLOT_W: f32 = 108.0;
/// A change is drawn at the full rate this long, seconds.
const LIVELY: f32 = 2.0;
/// The whole circle turns once in this many seconds while the CPU is full; at half the load it takes twice as long.
const TURN_SECS: f32 = 30.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Glyph { Pad, Globe, Code, Chat, Note, Term, Shield, Box, #[default] Window, Gear, Lock, Clock, Off }

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Mood {
    Off,
    /// no engine, or it does not answer yet
    #[default]
    Down,
    Calm,
    /// full, and programs wait for it
    Full,
    /// slowed or paused by Paceline now
    Helped,
    /// an hour of the ring that is over
    Past,
}

/// One hour of the last 24 (the hour of the day is its place).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Hour {
    /// there are samples of it
    pub seen: bool,
    /// how often the PC was full, and how often Paceline did something then
    pub full: u32,
    pub helped: u32,
}

/// A program, or `more` small ones together.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Prog {
    /// its exe name in lower case; "more-0" to "more-2": the rest of a ring
    pub key: String,
    pub name: String,
    pub glyph: Glyph,
    pub ring: usize,
    /// its part of the whole CPU, 0 to 1
    pub share: f32,
    pub more: usize,
}

/// What the orbit shows, worked out from the readings (pages/overview.rs `model`).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Model {
    pub mood: Mood,
    pub glyph: Glyph,
    /// who is in the middle, the big number, the words under it
    pub who: String,
    pub big: String,
    pub under: String,
    /// the answer time in ms: how amber the middle is
    pub late: Option<f64>,
    /// a number that is another one with each new reading, and with each new help (0 = none)
    pub beat: u64,
    pub help: u64,
    /// the whole CPU now, 0 to 1; 0 = nothing turns
    pub load: f32,
    /// each logical processor in percent, and the core it is a part of
    pub cores: Vec<f32>,
    pub core_of: Vec<u8>,
    /// where the slowed programs may run, when Paceline gave them cores of their own
    pub kept: Vec<bool>,
    /// where the chosen program may run
    pub lit: Option<Vec<bool>>,
    pub progs: Vec<Prog>,
    pub chosen: String,
    pub hours: [Hour; 24],
    pub now_h: usize,
    pub hour: Option<usize>,
}

struct Body {
    p: Prog,
    /// the width of its name's box
    w: f32,
    /// where that stands, from its middle
    name: (f32, f32),
    /// its place in the turn and where it goes, its ring in core sizes, its size, how much of it is there
    at: f32,
    to: f32,
    ring: f32,
    size: f32,
    to_size: f32,
    a: f32,
    gone: bool,
}
/// A program that is held with the mouse.
pub struct Drag {
    pub key: String,
    /// the pointer, on the page
    pub x: f32,
    pub y: f32,
    pub ring: usize,
    /// one line: what will happen, or why not
    pub words: String,
    pub ok: bool,
}
struct Sprite {
    of: u64,
    b: Back,
    /// where it lies from the middle of what it shows, in pixels
    off: (i32, i32),
}
/// A moving picture at its place now, in pixels of the window.
#[derive(Clone, PartialEq, Debug)]
pub struct Mover {
    pub key: String,
    pub r: super::seen::Px,
    pub of: u64,
    pub a: u8,
}

#[derive(Default)]
pub struct Scene {
    m: Model,
    /// its box on the page
    pub r: R,
    bodies: Vec<Body>,
    turn: f32,
    /// 0 to 1: how full, how much Paceline helps
    wt: f32,
    made: f32,
    cores: Vec<f32>,
    /// seconds since something changed, since the wave went out, since the last beat
    since: f32,
    wave: f32,
    beat: f32,
    pub drag: Option<Drag>,
    pub still: bool,
    /// a program is pointed at: it waits to be pressed
    pub hold: bool,
    /// where the rings' names stand, as parts of the turn
    words_at: [f32; 3],
    sprites: HashMap<String, Sprite>,
    due: Vec<R>,
    begun: bool,
    /// what the page was just built from, until it is laid out
    pub next: Option<Model>,
}

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
fn wrap1(x: f32) -> f32 {
    x - x.floor()
}
/// How far apart two places of the turn are, -0.5 to 0.5.
fn apart(a: f32, b: f32) -> f32 {
    wrap1(b - a + 0.5) - 0.5
}
/// A program's size in core sizes: its area grows with its share of the CPU. The smallest still shows its picture.
pub fn size_of(share: f32) -> f32 {
    0.19 + 0.13 * (share.clamp(0.0, 1.0) / 0.5).sqrt().min(1.0)
}

/// Where a name stands beside its program at (x, y) from the middle: its left top corner from the program's middle. Under
/// it, or over it; moved sideways where it would touch the cores, the day, another program (`discs`) or its name (`taken`).
fn name_at(u: f32, day: f32, (x, y, r): (f32, f32, f32), w: f32, discs: &[(f32, f32, f32)], taken: &[R]) -> (f32, f32) {
    let inner = CORE_EDGE * u + 3.0;
    let mut best = (f32::MAX, (0.0, 0.0));
    for (top, cost) in [(r + 3.0, 0.0), (-r - 3.0 - NAME_H, 14.0)] {
        for i in -16..=16 {
            let dx = i as f32 * 4.0;
            let (l, t) = (x + dx - w / 2.0, y + top);
            let near = (0.0f32.clamp(l, l + w).powi(2) + 0.0f32.clamp(t, t + NAME_H).powi(2)).sqrt();
            let far = (l.abs().max((l + w).abs()).powi(2) + t.abs().max((t + NAME_H).abs()).powi(2)).sqrt();
            let me = R::new(l, t, w, NAME_H);
            let on = discs.iter().filter(|d| (d.0.clamp(me.x, me.right()) - d.0).hypot(d.1.clamp(me.y, me.bottom()) - d.1) < d.2 + 3.0).count() + taken.iter().filter(|o| o.meets(&me.grown(1.0))).count();
            let c = cost + dx.abs() * 0.6 + (inner - near).max(0.0) * 40.0 + (far - day).max(0.0) * 3.0 + on as f32 * 200.0;
            if c < best.0 {
                best = (c, (dx - w / 2.0, top));
            }
        }
    }
    best.1
}

struct Geo {
    cx: f32,
    cy: f32,
    /// the day ring's outside, and the core ring's size
    rr: f32,
    u: f32,
}
fn geo(r: R) -> Geo {
    let rr = (r.w.min(r.h) / 2.0 - 4.0).max(60.0);
    Geo { cx: r.x + r.w / 2.0, cy: r.y + r.h / 2.0, rr, u: rr / 3.42 }
}
impl Geo {
    fn at(&self, turn: f32, r: f32) -> (f32, f32) {
        (self.cx + r * (turn * TAU).sin(), self.cy - r * (turn * TAU).cos())
    }
    /// The inner edge of the day.
    fn day(&self) -> f32 {
        self.rr - 8.0 - 17.0 * self.u / 98.0
    }
    fn center(&self) -> R {
        let r = CORE_EDGE * self.u + 4.0;
        R::new(self.cx - r, self.cy - r, 2.0 * r, 2.0 * r)
    }
}
/// How many programs have room on the smallest ring of an orbit in this box.
pub fn room(r: R) -> usize {
    ((TAU * RINGS[0].0 * geo(r).u / SLOT_W) as usize).clamp(4, 9)
}

impl Scene {
    /// The page was built from new readings. True: something happened that is worth the full rate.
    pub fn take(&mut self, g: &Gfx, m: Model, r: R) {
        let first = !self.begun;
        self.r = r;
        self.begun = true;
        let was = std::mem::replace(&mut self.m, m);
        let m = &self.m;
        let mut lively = false;
        for b in &mut self.bodies {
            match m.progs.iter().find(|p| p.key == b.p.key) {
                Some(p) => {
                    lively |= p.ring != b.p.ring || b.gone;
                    let s = size_of(p.share);
                    // (a change nobody sees is none)
                    if (s - b.to_size).abs() > 0.012 {
                        b.to_size = s;
                    }
                    if b.p.name != p.name {
                        b.w = name_w(g, &p.name);
                    }
                    (b.p, b.gone) = (p.clone(), false);
                }
                None => b.gone = true,
            }
        }
        for p in &m.progs {
            if !self.bodies.iter().any(|b| b.p.key == p.key) {
                let s = size_of(p.share);
                self.bodies.push(Body { p: p.clone(), w: name_w(g, &p.name), name: (0.0, 0.0), at: -1.0, to: 0.0, ring: RINGS[p.ring].0, size: s, to_size: s, a: 0.0, gone: false });
            }
        }
        // each keeps its place in the row: who comes stands at its end, who goes leaves no hole
        let n = self.bodies.iter().filter(|b| !b.gone).count().max(1) as f32;
        let mut i = 0.0;
        for b in &mut self.bodies {
            if b.gone {
                b.to = b.at;
                continue;
            }
            b.to = i / n;
            if b.at < 0.0 {
                b.at = b.to;
            }
            i += 1.0;
        }
        let shown = |m: &Model| (m.mood, m.hour, m.chosen.clone(), m.lit.clone(), m.who.clone());
        lively |= shown(&was) != shown(&self.m);
        if first {
            (self.since, self.wave, self.beat, self.turn) = (LIVELY, 9.0, 9.0, 0.03);
            self.settle();
            return;
        }
        if lively {
            self.since = 0.0;
        }
        if self.m.help != was.help && self.m.help != 0 && !matches!(self.m.mood, Mood::Past) && !matches!(was.mood, Mood::Past | Mood::Down) {
            self.wave = 0.0;
        }
        if self.m.beat != was.beat && self.m.late.is_some() && self.m.mood != Mood::Past {
            self.beat = 0.0;
        }
        // (all the cores and the middle are drawn from, apart from the loads: those are below)
        let mid = |m: &Model| (m.big.clone(), m.under.clone(), m.who.clone(), m.glyph, m.lit.clone(), m.kept.clone(), m.core_of.clone());
        if mid(&was) != mid(&self.m) {
            self.due.push(geo(self.r).center());
        }
        // while nothing happened a new reading is shown at once: easing it would keep the PC drawing for nothing
        if self.since >= LIVELY {
            let (w, d) = self.want();
            let near = (w - self.wt).abs() < 0.2 && (d - self.made).abs() < 0.2;
            if self.cores != self.m.cores || near && (self.wt, self.made) != (w, d) {
                self.cores = self.m.cores.clone();
                if near {
                    (self.wt, self.made) = (w, d);
                }
                self.due.push(geo(self.r).center());
            }
            let u = geo(self.r).u;
            for b in &mut self.bodies {
                if (b.to_size - b.size).abs() * u < 4.0 {
                    b.size = b.to_size;
                }
            }
        }
        if self.still {
            self.settle();
            self.due.push(self.r);
        }
        self.set_out();
    }
    fn want(&self) -> (f32, f32) {
        match self.m.mood {
            Mood::Full => (1.0, 0.0),
            Mood::Helped => (0.0, 1.0),
            Mood::Calm => (smooth(8.0, 30.0, self.m.late.unwrap_or(0.0) as f32), 0.0),
            _ => (0.0, 0.0),
        }
    }
    /// Everything at its place at once.
    fn settle(&mut self) {
        (self.wt, self.made) = self.want();
        self.cores = self.m.cores.clone();
        self.bodies.retain(|b| !b.gone);
        let t: Vec<f32> = self.bodies.iter().map(|b| self.ring_of(b)).collect();
        for (b, t) in self.bodies.iter_mut().zip(t) {
            (b.at, b.size, b.a, b.ring) = (b.to, b.to_size, 1.0, t);
        }
        self.place_words();
    }
    /// How far out a program belongs now. While the PC is full they press in on the cores, as far as their names have room.
    fn ring_of(&self, b: &Body) -> f32 {
        let out = RINGS[b.p.ring].0;
        if b.p.ring != NORMAL || self.m.mood != Mood::Full {
            return out;
        }
        let u = geo(self.r).u.max(1.0);
        let n = self.bodies.iter().filter(|b| !b.gone).count() as f32;
        let big = self.bodies.iter().map(|b| b.to_size).fold(0.0, f32::max) * u;
        let wide = self.bodies.iter().map(|b| b.w).fold(0.0, f32::max);
        (n * (wide + 12.0).max(2.0 * big + 26.0) / TAU / u).max(1.5).min(out)
    }
    fn load(&self) -> f32 {
        if self.still || self.hold || self.drag.is_some() || !self.m.chosen.is_empty() || matches!(self.m.mood, Mood::Past | Mood::Off) { 0.0 } else { self.m.load.clamp(0.0, 1.0) }
    }
    /// `dt` seconds on. What of the page itself is to be drawn again: `due`.
    pub fn step(&mut self, dt: f32) {
        let g = geo(self.r);
        // (after a pause nothing jumps: the circle goes on where it stood)
        self.turn = wrap1(self.turn + dt.min(0.25) * self.load() / TURN_SECS);
        for t in [&mut self.since, &mut self.wave, &mut self.beat] {
            *t = (*t + dt).min(99.0);
        }
        let e = |k: f32| if self.still { 1.0 } else { 1.0 - (-dt * k).exp() };
        let (w, d) = self.want();
        let was = (self.wt, self.made);
        for (v, to) in [(&mut self.wt, w), (&mut self.made, d)] {
            *v = if (to - *v).abs() < 0.01 { to } else { mix(*v, to, e(4.0)) };
        }
        let mut mid = was != (self.wt, self.made);
        if self.cores.len() != self.m.cores.len() {
            self.cores = self.m.cores.clone();
        }
        for (c, to) in self.cores.iter_mut().zip(&self.m.cores) {
            if c != to {
                *c = if (*to - *c).abs() < 1.5 { *to } else { mix(*c, *to, e(7.0)) };
                mid = true;
            }
        }
        // the rings' colour goes in four steps: all of the page's part is drawn for it
        if quarter(was.1) != quarter(self.made) {
            self.due.push(self.r);
        } else if mid {
            self.due.push(g.center());
        }
        let to: Vec<f32> = self.bodies.iter().map(|b| self.ring_of(b)).collect();
        for (b, ring) in self.bodies.iter_mut().zip(to) {
            for (v, to, k, near) in [(&mut b.at, b.to, 5.0, 0.0004), (&mut b.ring, ring, 6.0, 0.004), (&mut b.size, b.to_size, 6.0, 0.002), (&mut b.a, if b.gone { 0.0 } else { 1.0 }, 6.0, 0.02)] {
                *v = if (to - *v).abs() < near { to } else { mix(*v, to, e(k)) };
            }
        }
        self.bodies.retain(|b| !b.gone || b.a > 0.0);
        self.place_words();
    }
    /// It is shown as one of its own now.
    pub fn shows(&self, key: &str) -> bool {
        self.bodies.iter().any(|b| b.p.key == key && !b.gone)
    }
    /// A program is held at (x, y); where it is dropped it goes home from there.
    pub fn pointer(&mut self, x: f32, y: f32) {
        if let Some(d) = &mut self.drag {
            (d.x, d.y) = (x, y);
        }
        self.set_out();
    }
    pub fn held(&mut self, d: Option<Drag>) {
        if let Some(o) = self.drag.take().filter(|_| d.is_none()) {
            let g = geo(self.r);
            let t = self.turn;
            if let Some(b) = self.bodies.iter_mut().find(|b| b.p.key == o.key) {
                b.ring = ((o.x - g.cx).hypot(o.y - g.cy) / g.u.max(1.0)).clamp(CORE_EDGE, 3.2);
                b.at = b.to + apart(wrap1(b.to + t), wrap1((o.x - g.cx).atan2(g.cy - o.y) / TAU));
            }
            self.since = 0.0;
        }
        self.drag = d;
        self.set_out();
        self.due.push(self.r);
    }
    fn on_its_way(&self) -> bool {
        self.cores != self.m.cores || (self.wt, self.made) != self.want() || self.bodies.iter().any(|b| b.gone || b.at != b.to || b.size != b.to_size || b.a != 1.0 || b.ring != self.ring_of(b))
    }
    /// Seconds until the next step is worth drawing; None: nothing moves until there is a new reading. `scale`: pixels.
    pub fn wait(&self, scale: f32) -> Option<f32> {
        if !self.begun {
            return None;
        }
        let way = self.on_its_way();
        if self.still {
            // Windows' "less motion": once a second at most, and nothing travels
            return way.then_some(1.0);
        }
        if self.drag.is_some() || self.wave < 1.1 || way && self.since < LIVELY {
            return Some(1.0 / 30.0);
        }
        if way || self.beat < 0.6 {
            return Some(1.0 / 12.0);
        }
        // the time the outermost program needs for one pixel
        let far = self.bodies.iter().map(|b| b.ring).fold(0.0, f32::max) * geo(self.r).u * scale * TAU;
        let pixels = far * self.load() / TURN_SECS;
        (pixels > 0.05).then(|| (1.0 / pixels).clamp(1.0 / 15.0, 5.0))
    }
    /// What of the page is to be drawn again since the last time.
    pub fn due(&mut self) -> Vec<R> {
        std::mem::take(&mut self.due)
    }

    // ---------- where things are ----------

    fn at(&self, b: &Body) -> (f32, f32) {
        if let Some(d) = self.drag.as_ref().filter(|d| d.key == b.p.key) {
            return (d.x, d.y);
        }
        let g = geo(self.r);
        g.at(self.turn + b.at, b.ring * g.u)
    }
    /// Each program's place, its size, and where its name stands: worked out together, so no name lies on another one.
    fn set_out(&mut self) {
        let g = geo(self.r);
        let discs: Vec<(f32, f32, f32)> = self.bodies.iter().map(|b| {
            let (x, y) = self.at(b);
            (x - g.cx, y - g.cy, b.size * g.u)
        }).collect();
        let mut names: Vec<R> = Vec::with_capacity(discs.len());
        for (i, d) in discs.iter().enumerate() {
            let others: Vec<_> = discs.iter().enumerate().filter(|(j, _)| *j != i).map(|x| *x.1).collect();
            let n = name_at(g.u, g.day(), *d, self.bodies[i].w, &others, &names);
            names.push(R::new(d.0 + n.0, d.1 + n.1, self.bodies[i].w, NAME_H));
            self.bodies[i].name = n;
        }
    }
    /// A program's box on the page, its name with it.
    pub fn place(&self, key: &str) -> Option<R> {
        let b = self.bodies.iter().find(|b| b.p.key == key && !b.gone)?;
        Some(self.box_of(b))
    }
    fn box_of(&self, b: &Body) -> R {
        let ((x, y), r, n) = (self.at(b), b.size * geo(self.r).u, b.name);
        let (l, t) = ((x - r).min(x + n.0), (y - r).min(y + n.1));
        R::new(l, t, (x + r).max(x + n.0 + b.w) - l, (y + r).max(y + n.1 + NAME_H) - t)
    }
    pub fn heart(&self) -> R {
        let g = geo(self.r);
        R::new(g.cx - 0.84 * g.u, g.cy - 0.84 * g.u, 1.68 * g.u, 1.68 * g.u)
    }
    /// The hour of the outer ring at a point of the page.
    pub fn hour_at(r: R, x: f32, y: f32) -> Option<usize> {
        let g = geo(r);
        let (dx, dy) = (x - g.cx, y - g.cy);
        let far = dx.hypot(dy);
        (far > g.day() - 6.0 && far < g.rr + 6.0).then(|| ((wrap1(dx.atan2(-dy) / TAU) * 24.0) as usize).min(23))
    }
    /// The ring a place belongs to.
    pub fn ring_at(&self, x: f32, y: f32) -> usize {
        let g = geo(self.r);
        let far = (x - g.cx).hypot(y - g.cy) / g.u;
        if far < (RINGS[0].0 + RINGS[1].0) / 2.0 { NORMAL } else if far < (RINGS[1].0 + RINGS[2].0) / 2.0 { SLOWED } else { PAUSED }
    }
    /// The rings' names stand together in a gap between two programs, as near to the top as there is one.
    fn place_words(&mut self) {
        self.set_out();
        let g = geo(self.r);
        let boxes: Vec<R> = self.bodies.iter().map(|b| self.box_of(b).grown(3.0)).collect();
        let free = |i: usize, t: f32| {
            let w = self.word_box(&g, i, t);
            boxes.iter().all(|b| !b.meets(&w))
        };
        if !self.begun || (0..3).all(|i| free(i, self.words_at[i])) {
            return;
        }
        // from the top to both sides; where no gap has room for all three, each finds its own
        let near = || (0..96).map(|i| if i % 2 == 0 { i as f32 / 192.0 } else { -(i as f32 + 1.0) / 192.0 });
        let at = match near().take(48).find(|t| (0..3).all(|i| free(i, *t))) {
            Some(t) => [t; 3],
            None => [0, 1, 2].map(|i| near().find(|t| free(i, *t)).unwrap_or(self.words_at[i])),
        };
        for i in 0..3 {
            if at[i] != self.words_at[i] {
                let old = std::mem::replace(&mut self.words_at[i], at[i]);
                for t in [old, at[i]] {
                    let b = self.word_box(&g, i, t).grown(2.0);
                    self.due.push(b);
                }
            }
        }
    }
    fn word_box(&self, g: &Geo, i: usize, t: f32) -> R {
        let (x, y) = g.at(t, RINGS[i].0 * g.u);
        R::new(x - 25.0, y - 9.0, 50.0, 18.0)
    }

    // ---------- the page's part ----------

    /// What stands still: the day, the rings with their names, the cores, the middle.
    pub fn page(&self, c: &Canvas, r: R) {
        let (g, m, dark) = (geo(r), &self.m, c.dark);
        let (cx, cy, u, k) = (g.cx, g.cy, g.u, g.u / 98.0);
        let past = m.mood == Mood::Past;
        let most = m.hours.iter().map(|h| h.full).max().unwrap_or(0).max(8) as f32;
        for (i, h) in m.hours.iter().enumerate() {
            let (a, b) = (i as f32 / 24.0 + 0.0032, (i + 1) as f32 / 24.0 - 0.0032);
            let on = m.hour == Some(i);
            // an hour of yesterday is darker, one without a record is only a thin line
            let role = if on { C::Acc } else if i == m.now_h && !past { C::T1 } else if !h.seen { C::S2 } else if i > m.now_h { C::Line } else { blend(C::Line, C::Ctrl, 0.45, dark) };
            c.arc(cx, cy, g.rr - 4.0, a, b, role, if h.seen || on { 4.0 } else { 2.0 });
            if h.full > 0 {
                let w = (17.0 * k * (h.full as f32 / most)).max(2.0);
                c.arc(cx, cy, g.rr - 8.0 - w / 2.0, a + 0.004, b - 0.004, if on { C::Acc } else if i > m.now_h { C::Ctrl } else { C::Pc }, w);
            }
        }
        if u > 70.0 {
            for h in [0, 6, 12, 18] {
                let (x, y) = g.at(h as f32 / 24.0, g.day() - 12.0);
                let w = format!("{h} h");
                let s = measure(c.g, &w, XS, false);
                c.text(&w, x - s.0 / 2.0, y - s.1 / 2.0, XS, C::T3, false);
            }
        }
        let hot = quarter(self.made);
        for (i, (at, word)) in RINGS.iter().enumerate() {
            let used = m.progs.iter().any(|p| p.ring == i);
            let aim = self.drag.as_ref().filter(|d| d.ring == i);
            let role = match aim {
                Some(d) => if d.ok { C::Acc } else { C::Warn },
                None if i > 0 && used && hot > 0.0 => blend(C::Line, C::Acc, hot * 0.6, dark),
                _ => C::Line,
            };
            c.circle(cx, cy, at * u, role, if aim.is_some() { 3.0 } else { 1.5 }, if i == PAUSED { &[3.0, 4.0] } else { &[] });
            let b = self.word_box(&g, i, self.words_at[i]);
            c.round(b, 4.0, C::Bg);
            let s = measure(c.g, word, XS, aim.is_some());
            c.text(word, b.x + (b.w - s.0) / 2.0, b.y + (b.h - s.1) / 2.0, XS, if aim.is_some() { role } else if i > 0 && used && hot > 0.4 { C::Acc } else { C::T2 }, aim.is_some());
        }
        self.cores(c, &g);
        // the middle
        let heart = blend(blend(C::S2, C::HeartWarn, self.wt, dark), C::HeartAcc, self.made, dark);
        c.dot(cx, cy, 0.84 * u, heart);
        if self.wt > 0.3 {
            c.circle_a(cx, cy, 0.84 * u - 2.0, C::Warn, 3.0, 0.5 * self.wt);
        }
        glyph(c, m.glyph, cx, cy - 0.5 * u, 0.36 * u, C::T1, 1.6);
        let mid = |t: &str, y: f32, size: f32, role: C, strong: bool, wide: f32| {
            let f = Font { size, role, strong, wrap: false, al: Al::Center, tab: true };
            let l = c.g.lay(&[Run { text: t.into(), strong: false, role: None }], &f, wide);
            let h = Gfx::size(&l).1;
            c.layout(&l, cx - wide / 2.0, y - h / 2.0, role);
        };
        mid(&m.who, cy - 0.2 * u, (0.15 * u).clamp(11.0, 15.0), C::T1, true, 1.36 * u);
        let size = (0.36 * u).clamp(18.0, 40.0).min(1.5 * 1.36 * u / m.big.chars().count().max(1) as f32);
        mid(&m.big, cy + 0.11 * u, size, blend(C::T1, C::Warn, self.wt, dark), true, 1.5 * u);
        mid(&m.under, cy + 0.42 * u, (0.135 * u).clamp(11.0, 13.0), C::T2, false, 1.3 * u);
    }
    /// Each core is a part of the ring, each of its threads a line in it, as long as it is busy.
    fn cores(&self, c: &Canvas, g: &Geo) {
        let (m, u, dark) = (&self.m, g.u, c.dark);
        let mut of: Vec<(u8, Vec<usize>)> = Vec::new();
        for i in 0..self.cores.len() {
            let k = m.core_of.get(i).copied().unwrap_or(i as u8);
            match of.iter_mut().find(|x| x.0 == k) {
                Some(x) => x.1.push(i),
                None => of.push((k, vec![i])),
            }
        }
        let n = of.len();
        if n == 0 {
            // no reading: the empty ring says so
            c.circle(g.cx, g.cy, 1.05 * u, C::S2, 0.18 * u, &[]);
            return;
        }
        let gap = (0.0072f32).min(0.12 / n as f32);
        for (i, (_, l)) in of.iter().enumerate() {
            let (a, b) = (i as f32 / n as f32 + gap, (i + 1) as f32 / n as f32 - gap);
            for (t, cpu) in l.iter().take(2).enumerate() {
                let (r, w) = if l.len() == 1 { (1.0525, 0.18) } else { (1.0 + t as f32 * 0.105, 0.075) };
                let lit = m.lit.as_ref().map(|x| x.get(*cpu).copied().unwrap_or(false));
                let mine = m.kept.get(*cpu).copied().unwrap_or(false);
                let calm = blend(C::Pc, C::Warn, self.wt, dark);
                let role = match lit {
                    Some(true) => C::Acc,
                    Some(false) => C::Ctrl,
                    None => blend(calm, if mine { C::Acc } else { C::T1 }, self.made * if mine || !m.kept.is_empty() { 1.0 } else { 0.4 }, dark),
                };
                c.arc(g.cx, g.cy, r * u, a, b, if lit == Some(true) { C::DiscAcc } else { C::S3 }, w * u);
                let v = (self.cores[*cpu] / 100.0).clamp(0.0, 1.0);
                c.arc(g.cx, g.cy, r * u, a, a + (b - a) * v.max(0.02), role, w * u);
            }
        }
    }

    // ---------- what moves ----------

    /// Each moving picture at its place; what changed of one is drawn anew. `now`: what is pointed at and held.
    pub fn movers(&mut self, g: &Gfx, dpi: f32, dark: bool, scroll: f32, now: &Now) -> Vec<Mover> {
        let k = dpi / 96.0;
        let o = geo(self.r);
        let mut out = Vec::new();
        let drag = self.drag.as_ref().map(|d| d.key.clone());
        let mut keys: Vec<usize> = (0..self.bodies.len()).collect();
        // the held one lies over the others
        keys.sort_by_key(|i| Some(&self.bodies[*i].p.key) == drag.as_ref());
        for i in keys {
            let b = &self.bodies[i];
            let (x, y) = self.at(b);
            let r = ((b.size * o.u * k * 2.0).round() / 2.0 / k).max(8.0);
            let w = b.w;
            let n = b.name;
            let turn = self.turn + b.at;
            // the trail behind it bends with its place: a new picture every 6 degrees
            let bend = (wrap1(turn) * 60.0).round() / 60.0;
            let id = format!("orb-{}", b.p.key);
            let held = drag.as_deref() == Some(b.p.key.as_str());
            let full = self.wt > 0.25 && b.p.ring == NORMAL && b.p.more == 0 && !held;
            let trail = if held || self.still || full || b.p.ring == PAUSED || self.m.mood == Mood::Past { 0.0 } else { (6.0 + 70.0 * b.p.share.clamp(0.0, 1.0).sqrt()).min(0.42 * TAU * b.ring * o.u / self.bodies.len().max(1) as f32) };
            let look = Look1 {
                r, name: n, w, trail: trail.round(), full, bend, orbit: (b.ring * o.u).round(), ring: b.p.ring, edge: CORE_EDGE * o.u,
                over: now.hover == id || held, focus: now.focus == id, chosen: self.m.chosen == b.p.key,
            };
            let of = number_of((&b.p.name, b.p.glyph, b.p.more, dark, dpi.to_bits(), format!("{look:?}")));
            if self.sprites.get(&b.p.key).is_none_or(|s| s.of != of) {
                let p = b.p.clone();
                let s = picture(g, dpi, dark, look.area(), of, |c| look.draw(c, &p));
                self.sprites.insert(b.p.key.clone(), s);
            }
            let s = &self.sprites[&b.p.key];
            let (px, py) = ((x * k).round() as i32 + s.off.0, ((y - scroll) * k).round() as i32 + s.off.1);
            out.push(Mover { key: b.p.key.clone(), r: [px, py, px + s.b.size.0, py + s.b.size.1], of, a: (b.a * 255.0) as u8 });
        }
        if let Some(d) = &self.drag {
            let (t, ok) = (d.words.clone(), d.ok);
            let most = (self.r.w - 8.0).max(120.0);
            let mut n = row(SP2, vec![dot(if ok { C::Acc } else { C::Warn }, 8.0).mid(), text(t.clone(), SM, C::T1).max(most - 40.0).mid()]).pad(SP3, SP1, SP3, 6.0).bg(C::S3).line(if ok { C::Acc } else { C::Warn }).rad(6.0);
            let w = n.nat(g).min(most);
            let h = n.lay(g, 0.0, 0.0, w);
            let of = number_of((&t, ok, dark, dpi.to_bits(), w.to_bits()));
            if self.sprites.get("tip").is_none_or(|s| s.of != of) {
                let s = picture(g, dpi, dark, R::new(0.0, 0.0, w, h), of, |c| n.paint(c, R::new(0.0, 0.0, w, h), &Now::default()));
                self.sprites.insert("tip".into(), s);
            }
            // over the circle, where it hides nothing the hand goes to
            let x = self.r.x + (self.r.w - w) / 2.0;
            let y = self.r.y + ((self.r.h / 2.0 - geo(self.r).rr - h) / 2.0).max(0.0);
            let s = &self.sprites["tip"];
            let (px, py) = ((x * k).round() as i32, ((y - scroll) * k).round() as i32);
            out.push(Mover { key: "tip".into(), r: [px, py, px + s.b.size.0, py + s.b.size.1], of, a: 255 });
        }
        let keep: Vec<String> = out.iter().map(|m| m.key.clone()).collect();
        self.sprites.retain(|k, _| keep.contains(k));
        out
    }
    /// Lays one over the picture that is shown.
    pub fn lay(&self, m: &Mover, dc: HDC) {
        let Some(s) = self.sprites.get(&m.key) else { return };
        let f = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: m.a, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe { GdiAlphaBlend(dc, m.r[0], m.r[1], s.b.size.0, s.b.size.1, s.b.dc, 0, 0, s.b.size.0, s.b.size.1, f) };
    }
    /// What is drawn over the page in one go while it lasts: the wave, a beat, the keyboard's frame. Its box, or none.
    pub fn over(&self, now: &Now) -> Vec<R> {
        let mut v = Vec::new();
        if self.wave < 1.1 && !self.still {
            v.push(self.r);
        } else if self.beat < 0.6 && !self.still && self.drag.is_none() {
            v.push(self.heart());
        }
        if now.focus == HEART || now.focus == DAY {
            v.push(if now.focus == DAY { self.r } else { self.heart() });
        }
        v
    }
    pub fn draw_over(&self, c: &Canvas, now: &Now) {
        let g = geo(self.r);
        if self.wave < 1.1 && !self.still {
            let e = 1.0 - (1.0 - self.wave / 1.1).powi(3);
            c.circle_a(g.cx, g.cy, mix(1.1, 3.2, e) * g.u, C::Acc, mix(26.0, 3.0, e) * g.u / 98.0, (1.0 - self.wave / 1.1) * 0.85);
        } else if self.beat < 0.6 && !self.still {
            let k = self.beat / 0.6;
            c.circle_a(g.cx, g.cy, mix(0.66, 0.83, 1.0 - (1.0 - k).powi(3)) * g.u, blend(C::T2, C::Warn, self.wt, c.dark), mix(2.0, 5.0, self.wt), (1.0 - k) * 0.8);
        }
        if now.focus == HEART {
            c.circle(g.cx, g.cy, 0.84 * g.u - 1.0, C::Acc, 2.0, &[]);
        } else if now.focus == DAY {
            c.circle(g.cx, g.cy, g.rr + 1.5, C::Acc, 2.0, &[]);
            c.circle(g.cx, g.cy, g.day() - 1.0, C::Acc, 2.0, &[]);
        }
    }
    #[cfg(test)]
    pub fn bodies(&self) -> Vec<(String, (f32, f32, f32), R)> {
        let g = geo(self.r);
        self.bodies.iter().map(|b| {
            let ((x, y), r) = (self.at(b), b.size * g.u);
            let n = b.name;
            (b.p.key.clone(), (x, y, r), R::new(x + n.0, y + n.1, b.w, NAME_H))
        }).collect()
    }
    #[cfg(test)]
    pub fn turned(&self) -> f32 {
        self.turn
    }
    #[cfg(test)]
    pub fn turn_to(&mut self, t: f32) {
        self.turn = t;
        self.place_words();
    }
    #[cfg(test)]
    pub fn core_edge(&self) -> (f32, f32, f32) {
        let g = geo(self.r);
        (g.cx, g.cy, CORE_EDGE * g.u)
    }
    #[cfg(test)]
    pub fn words(&self) -> Vec<R> {
        let g = geo(self.r);
        (0..3).map(|i| self.word_box(&g, i, self.words_at[i])).collect()
    }
    #[cfg(test)]
    pub fn waves(&self) -> bool {
        self.wave < 1.1
    }
}
/// The controls of the orbit that are no program: the middle, and the day.
pub const HEART: &str = "orb-heart";
pub const DAY: &str = "orb-day";

fn quarter(x: f32) -> f32 {
    (x * 4.0).round() / 4.0
}

/// A picture with nothing behind it, drawn around a middle.
fn picture(g: &Gfx, dpi: f32, dark: bool, a: R, of: u64, f: impl FnOnce(&Canvas)) -> Sprite {
    let k = dpi / 96.0;
    let (l, t) = ((a.x * k).floor() as i32, (a.y * k).floor() as i32);
    let (w, h) = ((a.right() * k).ceil() as i32 - l, (a.bottom() * k).ceil() as i32 - t);
    let b = Back::new(w, h);
    if let Ok(c) = Canvas::over(g, windows::Win32::Graphics::Gdi::HDC(b.dc), w, h, dpi, dark, true) {
        c.move_by(-l as f32 / k, -t as f32 / k);
        f(&c);
        c.end();
        unsafe { GdiFlush() };
    }
    Sprite { of, b, off: (l, t) }
}

/// Everything a program's picture is drawn from, around its middle.
#[derive(Debug, Clone, Copy)]
struct Look1 {
    r: f32,
    name: (f32, f32),
    w: f32,
    trail: f32,
    full: bool,
    bend: f32,
    orbit: f32,
    ring: usize,
    edge: f32,
    over: bool,
    focus: bool,
    chosen: bool,
}
impl Look1 {
    /// The trail's points: along its ring, behind it.
    fn tail(&self) -> Vec<(f32, f32)> {
        if self.trail < 1.0 {
            return vec![];
        }
        let (s, c) = (self.bend * TAU).sin_cos();
        let at = |far: f32| {
            let t = self.bend * TAU - far / self.orbit;
            (self.orbit * (t.sin() - s), -self.orbit * (t.cos() - c))
        };
        (0..=6).map(|i| at(self.r + 2.0 + self.trail * i as f32 / 6.0)).collect()
    }
    fn area(&self) -> R {
        let e = self.r + 6.0;
        let (mut l, mut t, mut r, mut b) = ((-e).min(self.name.0 - 1.0), (-e).min(self.name.1 - 1.0), e.max(self.name.0 + self.w + 1.0), e.max(self.name.1 + NAME_H + 1.0));
        for (x, y) in self.tail().into_iter().chain(self.full.then(|| self.tie())) {
            (l, t, r, b) = (l.min(x - 3.0), t.min(y - 3.0), r.max(x + 3.0), b.max(y + 3.0));
        }
        R::new(l, t, r - l, b - t)
    }
    /// Where the line to the cores it waits for ends.
    fn tie(&self) -> (f32, f32) {
        let far = (self.orbit - self.edge - 1.0).max(0.0);
        (-(self.bend * TAU).sin() * far, (self.bend * TAU).cos() * far)
    }
    fn draw(&self, c: &Canvas, p: &Prog) {
        if self.full {
            c.line_a((0.0, 0.0), self.tie(), C::Warn, 2.0, 0.75);
        }
        let tail = self.tail();
        for (i, w) in tail.windows(2).enumerate() {
            c.line_a(w[0], w[1], if self.ring == SLOWED { C::Acc } else { C::Pc }, 3.0, 0.7 - 0.1 * i as f32);
        }
        c.dot(0.0, 0.0, self.r + 3.0, C::Bg);
        let role = if self.ring == SLOWED { C::DiscAcc } else if self.ring == PAUSED { C::S2 } else { C::Disc };
        c.dot(0.0, 0.0, self.r, if self.over { blend(role, C::T1, 0.14, c.dark) } else { role });
        if self.ring == PAUSED || self.chosen {
            c.circle(0.0, 0.0, self.r - 1.0, C::Acc, 2.0, &[]);
        }
        if p.more > 0 {
            let w = format!("+{}", p.more);
            let size = if w.len() > 3 { XS } else { SM };
            let s = measure(c.g, &w, size, true);
            c.text(&w, -s.0 / 2.0, -s.1 / 2.0, size, C::T1, true);
        } else if self.ring == PAUSED {
            let k = self.r / 20.0;
            c.round(R::new(-6.0 * k, -7.0 * k, 4.0 * k, 14.0 * k), 1.0, C::T1);
            c.round(R::new(2.0 * k, -7.0 * k, 4.0 * k, 14.0 * k), 1.0, C::T1);
        } else {
            glyph(c, p.glyph, 0.0, 0.0, self.r * 1.05, C::T1, 1.6);
        }
        if self.focus {
            c.circle(0.0, 0.0, self.r + 4.0, C::Acc, 2.0, &[]);
        }
        c.round_a(R::new(self.name.0, self.name.1, self.w, NAME_H), 4.0, C::Bg, 0.85);
        let f = Font { size: XS, role: C::T1, strong: true, wrap: false, al: Al::Center, tab: false };
        let l = c.g.lay(&[Run { text: p.name.clone(), strong: false, role: None }], &f, self.w - 4.0);
        c.layout(&l, self.name.0 + 2.0, self.name.1 + (NAME_H - Gfx::size(&l).1) / 2.0, C::T1);
    }
}

/// The width of a name's box.
fn name_w(g: &Gfx, n: &str) -> f32 {
    measure(g, n, XS, true).0.ceil().min(NAME_W - 8.0) + 8.0
}

// ---------- the small pictures ----------

/// A line picture in a box of `z`, around (x, y).
pub fn glyph(c: &Canvas, g: Glyph, x: f32, y: f32, z: f32, role: C, w: f32) {
    let k = z / 24.0;
    let w = w * k.max(0.8);
    let p = |a: f32, b: f32| (x + (a - 12.0) * k, y + (b - 12.0) * k);
    let l = |v: &[(f32, f32)]| c.poly(&v.iter().map(|q| p(q.0, q.1)).collect::<Vec<_>>(), role, w);
    let o = |a: f32, b: f32, r: f32| {
        let q = p(a, b);
        c.circle(q.0, q.1, r * k, role, w, &[]);
    };
    let spot = |a: f32, b: f32, r: f32| {
        let q = p(a, b);
        c.dot(q.0, q.1, r * k, role);
    };
    match g {
        Glyph::Pad => {
            l(&[(7.0, 8.0), (17.0, 8.0), (19.6, 8.9), (21.0, 12.0), (21.0, 14.4), (19.8, 16.6), (17.4, 16.9), (15.0, 15.0), (9.0, 15.0), (6.6, 16.9), (4.2, 16.6), (3.0, 14.4), (3.0, 12.0), (4.4, 8.9), (7.0, 8.0)]);
            l(&[(8.0, 10.0), (8.0, 13.0)]);
            l(&[(6.5, 11.5), (9.5, 11.5)]);
            spot(15.4, 10.7, 0.9);
            spot(17.4, 12.4, 0.9);
        }
        Glyph::Globe => {
            o(12.0, 12.0, 8.0);
            l(&[(4.0, 12.0), (20.0, 12.0)]);
            l(&[(12.0, 4.0), (14.3, 7.0), (15.2, 12.0), (14.3, 17.0), (12.0, 20.0), (9.7, 17.0), (8.8, 12.0), (9.7, 7.0), (12.0, 4.0)]);
        }
        Glyph::Code => {
            l(&[(9.0, 7.0), (4.0, 12.0), (9.0, 17.0)]);
            l(&[(15.0, 7.0), (20.0, 12.0), (15.0, 17.0)]);
        }
        Glyph::Chat => l(&[(5.0, 6.0), (19.0, 6.0), (19.0, 15.0), (12.0, 15.0), (8.0, 19.0), (8.0, 15.0), (5.0, 15.0), (5.0, 6.0)]),
        Glyph::Note => {
            l(&[(9.0, 17.0), (9.0, 6.0), (18.0, 4.0), (18.0, 15.0)]);
            o(7.0, 17.0, 2.0);
            o(16.0, 15.0, 2.0);
        }
        Glyph::Term => {
            l(&[(5.0, 8.0), (9.0, 12.0), (5.0, 16.0)]);
            l(&[(12.0, 16.0), (19.0, 16.0)]);
        }
        Glyph::Shield => l(&[(12.0, 4.0), (19.0, 6.5), (19.0, 11.5), (17.6, 15.6), (12.0, 20.0), (6.4, 15.6), (5.0, 11.5), (5.0, 6.5), (12.0, 4.0)]),
        Glyph::Box => {
            l(&[(12.0, 4.0), (19.0, 8.0), (19.0, 16.0), (12.0, 20.0), (5.0, 16.0), (5.0, 8.0), (12.0, 4.0)]);
            l(&[(5.0, 8.0), (12.0, 12.0), (19.0, 8.0)]);
            l(&[(12.0, 12.0), (12.0, 20.0)]);
        }
        Glyph::Window => {
            l(&[(4.0, 6.0), (20.0, 6.0), (20.0, 18.0), (4.0, 18.0), (4.0, 6.0)]);
            l(&[(4.0, 10.0), (20.0, 10.0)]);
        }
        Glyph::Gear => {
            o(12.0, 12.0, 3.4);
            for i in 0..8 {
                let (s, q) = (i as f32 / 8.0 * TAU).sin_cos();
                l(&[(12.0 + s * 5.6, 12.0 + q * 5.6), (12.0 + s * 8.2, 12.0 + q * 8.2)]);
            }
        }
        Glyph::Lock => {
            l(&[(6.0, 11.0), (18.0, 11.0), (18.0, 19.0), (6.0, 19.0), (6.0, 11.0)]);
            l(&[(8.5, 11.0), (8.5, 7.6), (10.0, 5.4), (12.0, 4.8), (14.0, 5.4), (15.5, 7.6), (15.5, 11.0)]);
        }
        Glyph::Clock => {
            o(12.0, 12.0, 8.0);
            l(&[(12.0, 7.0), (12.0, 12.0), (15.6, 14.2)]);
        }
        Glyph::Off => {
            l(&[(12.0, 4.0), (12.0, 11.0)]);
            l(&[(8.0, 6.6), (5.6, 9.4), (5.0, 13.0), (6.6, 17.0), (10.0, 19.4), (14.0, 19.4), (17.4, 17.0), (19.0, 13.0), (18.4, 9.4), (16.0, 6.6)]);
        }
    }
}

/// A program's name as people say it.
pub fn short_name(exe: &str) -> String {
    let e = exe.to_lowercase();
    let known = match e.as_str() {
        "msedge.exe" => "Edge",
        "code.exe" => "VS Code",
        "msmpeng.exe" => "Defender",
        "mssense.exe" => "Defender",
        "dwm.exe" => "Desktop",
        "system" => "Windows",
        "svchost.exe" => "Services",
        "explorer.exe" => "Explorer",
        "searchindexer.exe" | "searchhost.exe" => "Search",
        "tiworker.exe" => "Windows Update",
        "memory compression" => "Memory",
        "taskmgr.exe" => "Task Manager",
        "lockapp.exe" => "Lock screen",
        "powershell.exe" | "pwsh.exe" => "PowerShell",
        "cmd.exe" => "Command",
        "conhost.exe" => "Console",
        "pythonw.exe" => "Python",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let mut n = if e.ends_with(".exe") { &exe[..exe.len() - 4] } else { exe };
    for end in ["-Win64-Shipping", "_x64", "-x64", "_x86", "64", "Win64"] {
        if n.len() > end.len() + 2 && n.is_char_boundary(n.len() - end.len()) && n[n.len() - end.len()..].eq_ignore_ascii_case(end) {
            n = &n[..n.len() - end.len()];
            break;
        }
    }
    cap(&n.replace('_', " "))
}
/// The picture for a program, by its name and kind.
pub fn glyph_of(exe: &str, cat: &str) -> Glyph {
    let e = exe.to_lowercase();
    let any = |l: &[&str]| l.iter().any(|x| e.starts_with(x));
    if cat == "games" {
        Glyph::Pad
    } else if e == "lockapp.exe" {
        Glyph::Lock
    } else if any(&["msedge", "chrome", "firefox", "brave", "opera", "vivaldi", "iexplore", "arc.exe", "browser"]) {
        Glyph::Globe
    } else if any(&["code", "devenv", "idea", "rider", "pycharm", "sublime", "notepad", "cursor", "claude", "rust-analyzer", "editor"]) {
        Glyph::Code
    } else if any(&["discord", "telegram", "slack", "teams", "ms-teams", "whatsapp", "zalo", "signal", "skype", "messenger", "viber", "chat"]) {
        Glyph::Chat
    } else if any(&["spotify", "vlc", "foobar", "itunes", "musicbee", "aimp", "music", "obs"]) {
        Glyph::Note
    } else if any(&["python", "py.exe", "powershell", "pwsh", "cmd", "bash", "sh.exe", "conhost", "windowsterminal", "git", "env.exe"]) {
        Glyph::Term
    } else if cat == "security" {
        Glyph::Shield
    } else if cat == "jobs" {
        Glyph::Box
    } else if cat == "system" {
        Glyph::Gear
    } else {
        Glyph::Window
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn progs(n: usize, ring: usize) -> Vec<Prog> {
        let names = ["Python", "steamwebhelper", "Defender", "Node", "A name far too long for its place", "Discord", "Edge", "Spotify", "more"];
        (0..n).map(|i| Prog { key: format!("p{i}"), name: names[i % 9].into(), ring: if i % 3 == 2 { ring } else { NORMAL }, share: [0.5, 0.0, 0.2, 0.01][i % 4], more: if i == 8 { 41 } else { 0 }, ..Default::default() }).collect()
    }
    fn hits(b: &R, (cx, cy, r): (f32, f32, f32)) -> bool {
        (cx.clamp(b.x, b.right()) - cx).hypot(cy.clamp(b.y, b.bottom()) - cy) < r
    }
    /// All the way round, in every size of window, calm, full, slowed and paused: no program or name lies on another one, on the
    /// cores, or on the name of a ring.
    #[test]
    fn nothing_ever_lies_on_a_name() {
        let g = Gfx::new().unwrap();
        for (w, h) in [(632.0, 745.0), (380.0, 380.0), (300.0, 320.0), (900.0, 1000.0), (334.0, 400.0)] {
            let r = R::new(20.0, 60.0, w, h);
            for (mood, ring) in [(Mood::Calm, NORMAL), (Mood::Full, NORMAL), (Mood::Helped, SLOWED), (Mood::Helped, PAUSED)] {
                let mut s = Scene::default();
                s.take(&g, Model { mood, progs: progs(room(r), ring), cores: vec![40.0; 16], ..Default::default() }, r);
                let mut hidden = 0;
                for t in 0..360 {
                    s.turn_to(t as f32 / 360.0);
                    let b = s.bodies();
                    for (i, x) in b.iter().enumerate() {
                        let (c, at) = (s.core_edge(), format!("at {t} in {w}x{h} {mood:?} {ring}"));
                        assert!(!hits(&x.2, c) && (x.1 .0 - c.0).hypot(x.1 .1 - c.1) >= c.2 + x.1 .2, "{} on the cores {at}: {:?}", x.0, x.2);
                        for y in &b[i + 1..] {
                            assert!(!x.2.meets(&y.2) && !hits(&x.2, y.1) && !hits(&y.2, x.1), "{} on the name of {} {at}: {:?} {:?}", x.0, y.0, x, y);
                            assert!((x.1 .0 - y.1 .0).hypot(x.1 .1 - y.1 .1) >= x.1 .2 + y.1 .2, "{} on {} {at}", x.0, y.0);
                        }
                    }
                    hidden += s.words().iter().filter(|w| b.iter().any(|b| b.2.meets(w) || hits(w, b.1))).count();
                }
                assert!(hidden * 20 < 360 * 3, "the rings' names are covered in {hidden} of 1080 places in {w}x{h} {mood:?} {ring}");
            }
        }
    }
    #[test]
    fn the_size_is_the_share_of_the_cpu() {
        let v = [0.0, 0.01, 0.05, 0.2, 0.5].map(size_of);
        assert!(v.windows(2).all(|x| x[1] > x[0]), "{v:?}");
        // the area above the smallest one grows as the share does
        assert!((((v[3] - v[0]) / (v[2] - v[0])).powi(2) - 4.0).abs() < 0.01);
        assert_eq!(size_of(0.9), size_of(0.5));
    }
    fn calm(load: f32) -> Model {
        Model { mood: Mood::Calm, load, late: Some(1.0), progs: progs(7, NORMAL), cores: vec![5.0; 16], ..Default::default() }
    }
    /// It turns with the load; it stands still when nothing runs, while a program is pointed at, and with less motion; after a
    /// pause it goes on from where it stood.
    #[test]
    fn it_turns_only_with_the_load() {
        let r = R::new(0.0, 0.0, 632.0, 745.0);
        let g = Gfx::new().unwrap();
        let run = |s: &mut Scene, secs: usize| (0..secs * 10).for_each(|_| s.step(0.1));
        let mut s = Scene::default();
        s.take(&g, calm(0.0), r);
        let t = s.turned();
        run(&mut s, 20);
        assert!(s.turned() == t && s.wait(1.0).is_none(), "no load, no picture");
        s.take(&g, calm(0.2), r);
        run(&mut s, 10);
        let slow = s.turned() - t;
        assert!((slow - 10.0 * 0.2 / TURN_SECS).abs() < 0.001, "{slow}");
        let w = s.wait(1.0).unwrap();
        assert!(w > 0.1 && w < 0.5, "a calm PC: a few steps a second, not {w}");
        s.hold = true;
        assert!(s.wait(1.0).is_none());
        s.hold = false;
        let t = s.turned();
        s.step(3600.0);
        assert!(s.turned() - t < 0.01, "an hour asleep is no jump");
        s.still = true;
        assert!(s.wait(1.0).is_none(), "less motion: nothing turns");
        s.take(&g, Model { mood: Mood::Full, ..calm(0.9) }, r);
        assert!(s.wait(1.0).is_none_or(|w| w >= 1.0));
    }
    /// The full rate lasts about two seconds after a change, and a wave goes out only when Paceline helps.
    #[test]
    fn a_change_is_short() {
        let g = Gfx::new().unwrap();
        let r = R::new(0.0, 0.0, 632.0, 745.0);
        let mut s = Scene::default();
        s.take(&g, calm(0.02), r);
        assert!(!s.waves());
        s.take(&g, Model { mood: Mood::Full, ..calm(0.02) }, r);
        assert!(!s.waves() && s.wait(1.0).unwrap() < 0.04);
        let helped = || Model { mood: Mood::Helped, help: 7, progs: progs(7, SLOWED), ..calm(0.02) };
        s.take(&g, helped(), r);
        assert!(s.waves());
        let mut secs = 0.0;
        while s.wait(1.0).is_some_and(|w| w < 0.05) {
            s.step(1.0 / 30.0);
            secs += 1.0 / 30.0;
        }
        assert!((1.0..2.6).contains(&secs), "{secs}");
        s.take(&g, helped(), r);
        assert!(!s.waves(), "the same help again is no new one");
        // the way back is no help
        s.take(&g, calm(0.02), r);
        assert!(!s.waves());
        // new readings of a calm PC are shown at once: no picture more than its turning needs
        (0..100).for_each(|_| s.step(0.1));
        let w = s.wait(1.0);
        s.take(&g, Model { cores: (0..16).map(|i| i as f32 * 6.0).collect(), late: Some(12.0), ..calm(0.02) }, r);
        assert!(w == s.wait(1.0) && w.is_none_or(|w| w > 0.5), "{w:?}, {:?}", s.wait(1.0));
        assert!(!s.due().is_empty(), "and they are shown");
    }
    #[test]
    fn amber_and_blue_never_meet_in_green() {
        for dark in [true, false] {
            for (a, b) in [(C::Warn, C::Acc), (C::HeartWarn, C::HeartAcc), (C::Acc, C::Warn)] {
                for i in 0..=100 {
                    let v = blend(a, b, i as f32 / 100.0, dark).rgb(dark);
                    let (r, g, b) = (v >> 16, v >> 8 & 255, v & 255);
                    assert!(g <= r.max(b), "{i}: {v:06x}");
                }
            }
        }
    }
    #[test]
    fn a_name_is_what_people_say() {
        for (e, n) in [("msedge.exe", "Edge"), ("node.exe", "Node"), ("HeroesOfTheStorm_x64.exe", "HeroesOfTheStorm"), ("obs64.exe", "Obs"), ("System", "Windows"), ("x64.exe", "X64")] {
            assert_eq!(short_name(e), n);
        }
        assert_eq!((glyph_of("game.exe", "games"), glyph_of("msmpeng.exe", "security"), glyph_of("node.exe", "jobs"), glyph_of("any.exe", "apps")), (Glyph::Pad, Glyph::Shield, Glyph::Box, Glyph::Window));
    }
    #[test]
    fn a_press_on_the_outer_ring_is_an_hour() {
        let r = R::new(0.0, 0.0, 700.0, 700.0);
        for h in 0..24 {
            let g = geo(r);
            let (x, y) = g.at((h as f32 + 0.5) / 24.0, g.rr - 6.0);
            assert_eq!(Scene::hour_at(r, x, y), Some(h));
        }
        assert_eq!((Scene::hour_at(r, 350.0, 350.0), Scene::hour_at(r, 2.0, 2.0)), (None, None));
    }
}
