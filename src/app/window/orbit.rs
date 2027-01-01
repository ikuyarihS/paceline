//! The orbit on the Overview: the program in use in the middle with its answer time, the cores around it, the other programs
//! on the rings Normal, Slowed and Paused.
//!
//! Everything shown is a reading: the size of a program and the length of its trail are its share of the CPU, all of it turns
//! as fast as the PC is busy, the ring in the middle beats once for each new answer time, a wave goes out when Paceline
//! helps. All programs turn together, each in its own part of the circle, so none ever passes another or hides its name.
//!
//! What stands still is drawn on the page (`page`). What moves is a small picture of its own, and who moves it is one of two:
//! Windows' compositor, which gets the way of each picture over the next seconds (`plan`, `layers`, glide.rs), or, where
//! there is none, this program, which lays them over the page itself (`movers`) as often as `wait` says.
//!
//! A program's state is its colour: blue is normal, gray is slowed or held back, dark with a pause mark is paused. No name
//! moves on its own: a program's name hangs under it at one place. That none lies on another one is settled once for the
//! whole turn (`arrange`), when the programs or the size of the window change.
use super::fmt::*;
use super::glide::{self, Cut, Layer, Pic, Track, TICK};
use super::ring::{self, Geo, Outer, Ring};
use super::ui::*;
use super::Back;
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::rc::Rc;
use windows_sys::Win32::Graphics::Gdi::*;

/// The rings, in parts of the core ring's size.
pub const NORMAL: usize = 0;
pub const SLOWED: usize = 1;
pub const PAUSED: usize = 2;
pub const RINGS: [(f32, &str); 3] = [(1.72, "Normal"), (2.18, "Slowed"), (2.62, "Paused")];
/// The outer edge of the cores.
const CORE_EDGE: f32 = 1.15;
/// The longest name under a program, its box's height, and the part of the circle each program keeps to itself.
const NAME_W: f32 = 98.0;
const NAME_H: f32 = 16.0;
const SLOT_W: f32 = 108.0;
/// Every name has room for this much of it, whatever the size of its program ("Python" whole).
const NAME_LEAST: f32 = 52.0;
/// A change is drawn at the full rate this long, seconds.
const LIVELY: f32 = 2.0;
/// The whole circle turns once in this many seconds while the CPU is full. With less load it is slower, down to this part of
/// that speed: slower still, and nobody sees that it turns.
const TURN_SECS: f32 = 30.0;
const CALM: f32 = 0.15;
/// The compositor gets the way of this many ticks (seconds: `glide::TICK`), a new one with every reading. A change shows
/// this many ticks after it: until then runs what was handed over before, so nothing jumps while it is on its way.
const SPAN: usize = 480;
const LEAD: usize = 2;
/// A new way is due when less than this is left of it, seconds.
const REST: f64 = 2.5;
/// One picture fades into the next one, seconds.
const FADE: f64 = 0.2;
/// How eagerly programs make room for a new one: slowly, they are on their way anyway.
const SLIDE: f32 = 2.5;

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
}

/// One hour of the last 24 (the hour of the day is its place).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Hour {
    /// there are samples of it
    pub seen: bool,
    /// how often the PC was full, how often programs only waited for a CPU that was not, and how often Paceline did something then
    pub full: u32,
    pub waited: u32,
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
    /// what stands around it
    pub outer: Outer,
}

/// How fast a program's place, ring, size and the room to its name change.
#[derive(Clone, Copy, Default, Debug)]
struct Speed {
    at: f32,
    ring: f32,
    size: f32,
    d: f32,
}
struct Body {
    id: u32,
    p: Prog,
    /// the width of its name's box: with the whole name, and what there is room for
    nat: f32,
    w: f32,
    /// the width of its number ("+13"), for small ones together
    num: f32,
    /// its place in the turn and where it goes, its ring in core sizes, its size, how much of it is there
    at: f32,
    to: f32,
    ring: f32,
    size: f32,
    to_size: f32,
    a: f32,
    gone: bool,
    /// how far under its middle its name hangs, and where that goes
    d: f32,
    to_d: f32,
    v: Speed,
    /// the place it goes to now: the new one once those that left are gone
    goal: f32,
    /// what it is moved by to stand on whole pixels while nothing turns
    q: (f32, f32),
    vq: (f32, f32),
}
/// Where everything is at one tick.
#[derive(Clone)]
struct Snap {
    turn: f32,
    spin: f32,
    wave: f32,
    beat: f32,
    bodies: Vec<One>,
    cores: Vec<(f32, f32)>,
    dials: [(f32, f32); 4],
}
/// A program at one tick: its middle on the page, its half width, and the rest of its state.
#[derive(Clone, Copy)]
struct One {
    id: u32,
    x: f32,
    y: f32,
    r: f32,
    at: f32,
    ring: f32,
    size: f32,
    a: f32,
    d: f32,
    v: Speed,
    goal: f32,
    q: (f32, f32),
    vq: (f32, f32),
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
    /// the action around the orbit that is pointed at, and the one the keyboard is on
    pub on: (Option<usize>, Option<usize>),
    /// the smallest and the largest program there is room for, in points; how far out the normal ones stand while the PC is
    /// full, in core sizes
    dots: (f32, f32),
    press: f32,
    sprites: HashMap<String, Sprite>,
    due: Vec<R>,
    begun: bool,
    /// what the page was just built from, until it is laid out
    pub next: Option<Model>,
    /// Windows' compositor moves the pictures
    glide: bool,
    /// pixels per point
    pub k: f32,
    /// the time a test sets
    pub fixed: Option<f64>,
    ids: u32,
    /// turns a second now
    spin: f32,
    fast: Vec<f32>,
    /// how far each gauge is, and how fast it changes
    dials: [(f32, f32); 4],
    /// the way that was handed over, from the time `t0` on
    path: Vec<Snap>,
    t0: f64,
    planned: f64,
    /// a wave, a beat that begins with the next way
    fresh: (bool, bool),
    shown: HashMap<String, Shown>,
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

/// The rings in core sizes, in an orbit whose core ring is `u` large. In a small window they stand further out, so a name fits
/// between a program and the cores.
fn rings(u: f32) -> [f32; 3] {
    let mut v = RINGS.map(|r| r.0);
    let need = CORE_EDGE * u + 0.5 + (NAME_LEAST / 2.0).hypot((size_of(0.0) * u).max(8.0) + 2.0 + NAME_H);
    v[0] = v[0].max(need / u);
    for i in 1..3 {
        v[i] = v[i].max(v[i - 1] + 18.5 / u);
    }
    v
}
fn center(g: &Geo) -> R {
    let r = CORE_EDGE * g.u + 4.0;
    R::new(g.cx - r, g.cy - r, 2.0 * r, 2.0 * r)
}
/// How many programs have room on the smallest ring of an orbit in this box.
pub fn room(r: R) -> usize {
    ((TAU * RINGS[0].0 * Geo::of(r, Ring::Gauges).u / SLOT_W) as usize).clamp(4, 9)
}

impl Scene {
    fn geo(&self) -> Geo {
        Geo::of(self.r, self.m.outer.ring)
    }
    /// What the one gauge shows now.
    pub fn fullest(&self) -> Option<String> {
        self.m.outer.dials.first().map(|d| d.name.clone())
    }
    fn dial_to(&self, i: usize) -> f32 {
        self.m.outer.dials.get(i).and_then(|d| d.value).unwrap_or(0.0)
    }
    /// The page was built from new readings. True: something happened that is worth the full rate.
    pub fn take(&mut self, g: &Gfx, m: Model, r: R) {
        // what moves goes on from where it is seen now
        self.sync();
        let first = !self.begun;
        // (another ring around it is another size of all that is inside)
        let other = self.r != r || self.m.outer.ring != m.outer.ring;
        let mut set = first || other;
        if other {
            self.path.clear();
        }
        self.r = r;
        self.begun = true;
        let was = std::mem::replace(&mut self.m, m);
        let m = &self.m;
        let mut lively = false;
        for b in &mut self.bodies {
            match m.progs.iter().find(|p| p.key == b.p.key) {
                Some(p) => {
                    let other = p.ring != b.p.ring || b.gone;
                    lively |= other;
                    set |= other || b.p.name != p.name;
                    if b.p.name != p.name {
                        b.nat = name_w(g, &p.name);
                    }
                    if b.p.more != p.more {
                        let num = number_w(g, p.more);
                        set |= num != b.num;
                        b.num = num;
                    }
                    (b.p, b.gone) = (p.clone(), false);
                }
                None => {
                    set |= !b.gone;
                    b.gone = true;
                }
            }
        }
        let u = self.geo().u;
        for p in &m.progs {
            if !self.bodies.iter().any(|b| b.p.key == p.key) {
                set = true;
                self.ids += 1;
                let nat = name_w(g, &p.name);
                self.bodies.push(Body { id: self.ids, p: p.clone(), nat, w: nat, num: number_w(g, p.more), at: -1.0, to: 0.0, ring: rings(u)[p.ring], size: -1.0, to_size: 0.0, a: 0.0, gone: false, d: 0.0, to_d: 0.0, v: Speed::default(), goal: 0.0, q: (0.0, 0.0), vq: (0.0, 0.0) });
            }
        }
        self.places(set);
        self.arrange(set || (was.mood == Mood::Full) != (self.m.mood == Mood::Full));
        for b in self.bodies.iter_mut().filter(|b| b.size < 0.0) {
            (b.size, b.d) = (b.to_size, b.to_d);
        }
        let shown = |m: &Model| (m.mood, m.chosen.clone(), m.lit.clone(), m.who.clone());
        lively |= shown(&was) != shown(&self.m);
        if first {
            (self.since, self.wave, self.beat, self.turn) = (LIVELY, 9.0, 9.0, 0.03);
            self.settle();
            return;
        }
        if lively {
            self.since = 0.0;
        }
        if self.m.help != was.help && self.m.help != 0 && was.mood != Mood::Down {
            (self.wave, self.fresh.0) = (0.0, true);
        }
        if self.m.beat != was.beat && self.m.late.is_some() {
            (self.beat, self.fresh.1) = (0.0, true);
        }
        if self.glide {
            // the middle and how busy each core is are pictures of their own: the page has only the empty ring
            let ring = |m: &Model| (m.lit.clone(), m.core_of.clone(), m.cores.len());
            if ring(&was) != ring(&self.m) {
                self.due.push(center(&self.geo()));
            }
            (self.wt, self.made) = self.want();
            if other {
                // the other picture fades in as it is, nothing travels for it
                self.settle();
                self.shown.clear();
            }
            return;
        }
        self.dials = [0, 1, 2, 3].map(|i| (self.dial_to(i), 0.0));
        if was.outer != self.m.outer {
            self.due.push(self.r);
        }
        if other {
            self.settle();
            self.due.push(self.r);
        }
        // (all the cores and the middle are drawn from, apart from the loads: those are below)
        let mid = |m: &Model| (m.big.clone(), m.under.clone(), m.who.clone(), m.glyph, m.lit.clone(), m.kept.clone(), m.core_of.clone());
        if mid(&was) != mid(&self.m) {
            self.due.push(center(&self.geo()));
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
                self.due.push(center(&self.geo()));
            }
            let u = self.geo().u;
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
    }
    /// Each program's place in the row: who comes stands at its end, who goes leaves no hole.
    fn places(&mut self, set: bool) {
        let n = self.bodies.iter().filter(|b| !b.gone).count().max(1) as f32;
        // nobody ever goes back for a new one: all of them make room forwards
        let on = if !self.glide { 0.0 } else if !set { return } else {
            self.bodies.iter().filter(|b| !b.gone).enumerate().filter(|(_, b)| b.at >= 0.0).map(|(i, b)| b.at + b.v.at / SLIDE - i as f32 / n).fold(f32::MIN, f32::max)
        };
        let on = if on == f32::MIN { 0.0 } else { on };
        let mut i = 0.0;
        for b in &mut self.bodies {
            if b.gone {
                b.to = b.at;
                continue;
            }
            b.to = on + i / n;
            if b.at < 0.0 {
                (b.at, b.goal) = (b.to, b.to);
            }
            i += 1.0;
        }
    }
    /// How large the programs and how long their names can be, so that none ever lies on another one, on another's name or on
    /// the cores, wherever the circle stands. Two of them keep their distance while they turn, and only the direction between
    /// them changes: all is well when the furthest corner of a name is nearer than that. `set`: other programs, or another
    /// size of the window; else only one that outgrew its place gets a new one.
    fn arrange(&mut self, set: bool) {
        let u = self.geo().u;
        let (out, core) = (rings(u), CORE_EDGE * u + 0.5);
        let l: Vec<usize> = (0..self.bodies.len()).filter(|i| !self.bodies[*i].gone).collect();
        let n = l.len().max(1) as f32;
        let apart = |i: usize, j: usize, a: f32, b: f32| {
            let t = (i as f32 - j as f32).abs() / n * TAU;
            (a * a + b * b - 2.0 * a * b * t.cos()).max(0.0).sqrt()
        };
        if set {
            let far: Vec<f32> = l.iter().map(|i| out[self.bodies[*i].p.ring] * u).collect();
            let near = (0..l.len()).flat_map(|i| (i + 1..l.len()).map(move |j| (i, j))).map(|(i, j)| apart(i, j, far[i], far[j])).fold(f32::MAX, f32::min);
            let room = out[NORMAL] * u - core;
            let mut hi = (size_of(1.0) * u).min((room * room - (NAME_LEAST / 2.0).powi(2)).max(0.0).sqrt() - 2.0 - NAME_H).max(8.0);
            while hi > 8.0 && 18.0f32.hypot(hi + 2.0 + NAME_H) + hi + 1.0 > near {
                hi -= 0.5;
            }
            self.dots = ((size_of(0.0) * u).max(8.0).min(hi), hi.max(8.0));
        }
        let nat: Vec<f32> = l.iter().map(|i| &self.bodies[*i]).map(|b| if self.tiny(b) { b.num + 8.0 } else { b.nat }).collect();
        let mut again = set;
        // (on whole pixels: a name is as sharp as on the page)
        let k = if self.k > 0.0 { self.k } else { 1.0 };
        for i in &l {
            let to = self.dot(self.bodies[*i].p.share);
            let b = &mut self.bodies[*i];
            // (a change nobody sees is none)
            if set || (to - b.to_size).abs() > 0.012 {
                b.to_size = to;
            }
            let r = (b.to_size * u).max(8.0);
            if set || r + 1.0 > b.to_d || r + 7.0 < b.to_d {
                (b.to_d, again) = (((r + 2.0) * k).ceil() / k, true);
            }
        }
        if !again {
            return;
        }
        let within = |far: f32, deep: f32| (far * far - deep * deep).max(0.0).sqrt();
        // while the PC is full they press in on the cores, as far as their names stay as they are
        let most = l.iter().zip(&nat).map(|(i, nat)| (&self.bodies[*i], nat)).filter(|(b, _)| b.p.ring == NORMAL).map(|(b, nat)| (nat / 2.0).min(within(out[NORMAL] * u - core, b.to_d + NAME_H)).hypot(b.to_d + NAME_H)).fold(0.0, f32::max);
        self.press = ((core + most) / u).max(1.5).min(out[NORMAL]);
        let far: Vec<f32> = l.iter().map(|i| self.ring_of(&self.bodies[*i]) * u).collect();
        let deep: Vec<f32> = l.iter().map(|i| self.bodies[*i].to_d + NAME_H).collect();
        // half of each name: what the cores, the other programs and the edge of the window leave of it (the page has a margin
        // of SP4 beside the orbit)
        let edge = self.r.w / 2.0 + SP4 - 2.0;
        let mut half: Vec<f32> = (0..l.len()).map(|i| {
            let others = (0..l.len()).filter(|j| *j != i).map(|j| within(apart(i, j, far[i], far[j]) - self.bodies[l[j]].to_d + 1.0, deep[i])).fold(f32::MAX, f32::min);
            (nat[i] / 2.0).min(within(far[i] - core, deep[i])).min(others).min(edge - far[i]).max(9.0)
        }).collect();
        for _ in 0..3 {
            for i in 0..l.len() {
                for j in i + 1..l.len() {
                    let sum = within(apart(i, j, far[i], far[j]), (deep[i] - deep[j]).abs() + NAME_H + 1.0) - 1.0;
                    if half[i] + half[j] > sum {
                        let (a, b) = (half[i].min(half[j]), half[i].max(half[j]));
                        let (a, b) = if a > sum / 2.0 { (sum / 2.0, sum / 2.0) } else { (a, b.min(sum - a)) };
                        (half[i], half[j]) = if half[i] <= half[j] { (a, b) } else { (b, a) };
                    }
                }
            }
        }
        for ((i, h), nat) in l.iter().zip(half).zip(nat) {
            self.bodies[*i].w = (2.0 * h).floor().clamp(12.0, nat);
        }
    }
    /// The dot of the small ones is too small for their number in this window: the number stands under it, as its name.
    fn tiny(&self, b: &Body) -> bool {
        // (the pause mark over the number takes its room too)
        b.p.more > 0 && (b.num + 3.0 > 2.0 * self.dots.0 || b.p.ring == PAUSED && self.dots.0 < 14.0)
    }
    /// What stands under it.
    fn label(&self, b: &Body) -> String {
        if self.tiny(b) {
            format!("+{}", b.p.more)
        } else if b.p.more > 0 && b.w < b.nat {
            "small".into()
        } else {
            b.p.name.clone()
        }
    }
    /// A program's size here for its share of the CPU, in core sizes.
    fn dot(&self, share: f32) -> f32 {
        let (lo, hi) = self.dots;
        let k = (size_of(share) - size_of(0.0)) / (size_of(1.0) - size_of(0.0));
        (lo + (hi - lo) * k) / self.geo().u
    }
    fn want(&self) -> (f32, f32) {
        match self.m.mood {
            Mood::Full => (1.0, 0.0),
            Mood::Helped => (0.0, 1.0),
            // (as a picture of its own it goes in steps: not another one for every ms)
            Mood::Calm if self.glide => ((smooth(8.0, 30.0, self.m.late.unwrap_or(0.0) as f32) * 8.0).round() / 8.0, 0.0),
            Mood::Calm => (smooth(8.0, 30.0, self.m.late.unwrap_or(0.0) as f32), 0.0),
            _ => (0.0, 0.0),
        }
    }
    /// Everything at its place at once.
    fn settle(&mut self) {
        (self.wt, self.made) = self.want();
        self.cores = self.m.cores.clone();
        self.fast = vec![0.0; self.cores.len()];
        self.dials = [0, 1, 2, 3].map(|i| (self.dial_to(i), 0.0));
        self.bodies.retain(|b| !b.gone);
        let t: Vec<f32> = self.bodies.iter().map(|b| self.ring_of(b)).collect();
        for (b, t) in self.bodies.iter_mut().zip(t) {
            (b.at, b.size, b.a, b.ring, b.d) = (b.to, b.to_size, 1.0, t, b.to_d);
            (b.goal, b.v, b.q, b.vq) = (b.to, Speed::default(), (0.0, 0.0), (0.0, 0.0));
        }
    }
    /// Nobody saw how it came to this: everything is as it will be, and nothing of before fades. (The circle stays where it is.)
    pub fn rest(&mut self) {
        self.sync();
        self.settle();
        (self.wave, self.beat, self.fresh) = (99.0, 99.0, (false, false));
        if self.pace() == 0.0 {
            // (while nothing turns each stands on whole pixels)
            self.spin = 0.0;
            let (g, k) = (self.geo(), if self.k > 0.0 { self.k } else { 1.0 });
            for b in &mut self.bodies {
                let (x, y) = g.at(self.turn + b.at, b.ring * g.u);
                b.q = ((x * k).round() / k - x, (y * k).round() / k - y);
            }
        }
        self.path.clear();
        self.shown.clear();
    }
    /// What another picture under a cover would be for: who is there and where, not each new number.
    pub fn state(&self) -> u64 {
        let m = &self.m;
        number_of((format!("{:?} {:?}", m.mood, m.outer.ring), &m.who, &m.chosen, m.progs.iter().map(|p| (&p.key, p.ring)).collect::<Vec<_>>()))
    }
    /// How far out a program belongs now.
    fn ring_of(&self, b: &Body) -> f32 {
        if b.p.ring == NORMAL && self.m.mood == Mood::Full { self.press } else { rings(self.geo().u)[b.p.ring] }
    }
    fn load(&self) -> f32 {
        if self.still || self.hold || self.drag.is_some() || !self.m.chosen.is_empty() || self.m.mood == Mood::Off { 0.0 } else { self.m.load.clamp(0.0, 1.0) }
    }
    /// Turns a second: the higher the load, the faster.
    fn pace(&self) -> f32 {
        let l = self.load();
        if l > 0.0 { (CALM + (1.0 - CALM) * l) / TURN_SECS } else { 0.0 }
    }
    /// `dt` seconds on. What of the page itself is to be drawn again: `due`.
    pub fn step(&mut self, dt: f32) {
        let g = self.geo();
        // (after a pause nothing jumps: the circle goes on where it stood)
        self.turn = wrap1(self.turn + dt.min(0.25) * self.pace());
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
            self.due.push(center(&g));
        }
        let to: Vec<f32> = self.bodies.iter().map(|b| self.ring_of(b)).collect();
        for (b, ring) in self.bodies.iter_mut().zip(to) {
            for (v, to, k, near) in [(&mut b.at, b.to, 5.0, 0.0004), (&mut b.ring, ring, 6.0, 0.004), (&mut b.size, b.to_size, 6.0, 0.002), (&mut b.d, b.to_d, 6.0, 0.2), (&mut b.a, if b.gone { 0.0 } else { 1.0 }, 6.0, 0.02)] {
                *v = if (to - *v).abs() < near { to } else { mix(*v, to, e(k)) };
            }
        }
        self.bodies.retain(|b| !b.gone || b.a > 0.0);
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
    }
    pub fn held(&mut self, d: Option<Drag>) {
        self.sync();
        self.path.clear();
        if let Some(o) = self.drag.take().filter(|_| d.is_none()) {
            let g = self.geo();
            let t = self.turn;
            if let Some(b) = self.bodies.iter_mut().find(|b| b.p.key == o.key) {
                b.ring = ((o.x - g.cx).hypot(o.y - g.cy) / g.u.max(1.0)).clamp(CORE_EDGE, 3.2);
                b.at = b.to + apart(wrap1(b.to + t), wrap1((o.x - g.cx).atan2(g.cy - o.y) / TAU));
                (b.v, b.q, b.vq) = (Speed::default(), (0.0, 0.0), (0.0, 0.0));
            }
            self.since = 0.0;
        }
        self.drag = d;
        self.due.push(self.r);
    }
    fn on_its_way(&self) -> bool {
        self.cores != self.m.cores || (self.wt, self.made) != self.want() || self.bodies.iter().any(|b| b.gone || b.at != b.to || b.size != b.to_size || b.d != b.to_d || b.a != 1.0 || b.ring != self.ring_of(b))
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
        let far = self.bodies.iter().map(|b| b.ring).fold(0.0, f32::max) * self.geo().u * scale * TAU;
        let pixels = far * self.pace();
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
        let g = self.geo();
        let (x, y) = g.at(self.turn + b.at, b.ring * g.u);
        (x + b.q.0, y + b.q.1)
    }
    /// Its name's box.
    fn name_of(b: &Body, (x, y): (f32, f32)) -> R {
        R::new(x - b.w / 2.0, y + b.d, b.w, NAME_H)
    }
    /// A program's box on the page, its name with it; or the one of an action around the orbit.
    pub fn place(&self, key: &str) -> Option<R> {
        if let Some(i) = key.strip_prefix(ACT) {
            return self.geo().acts().get(i.parse::<usize>().ok()?).copied();
        }
        let b = self.bodies.iter().find(|b| b.p.key == key && !b.gone)?;
        Some(self.box_of(b))
    }
    fn box_of(&self, b: &Body) -> R {
        let ((x, y), r) = (self.at(b), b.size * self.geo().u);
        let n = Self::name_of(b, (x, y));
        let (l, t) = ((x - r).min(n.x), y - r);
        R::new(l, t, (x + r).max(n.right()) - l, (y + r).max(n.bottom()) - t)
    }
    pub fn heart(&self) -> R {
        let g = self.geo();
        R::new(g.cx - 0.84 * g.u, g.cy - 0.84 * g.u, 1.68 * g.u, 1.68 * g.u)
    }
    /// The ring a place belongs to.
    pub fn ring_at(&self, x: f32, y: f32) -> usize {
        let g = self.geo();
        let far = (x - g.cx).hypot(y - g.cy) / g.u;
        let r = rings(g.u);
        if far < (r[0] + r[1]) / 2.0 { NORMAL } else if far < (r[1] + r[2]) / 2.0 { SLOWED } else { PAUSED }
    }
    // ---------- the page's part ----------

    /// What stands still, as it is now. `hot`: how far the rings where Paceline holds something stand out.
    fn ground(&self, hot: f32) -> Ground {
        let m = &self.m;
        Ground {
            g: self.geo(),
            ring: m.outer.ring,
            hot: [0, 1, 2].map(|i| if i > 0 && m.progs.iter().any(|p| p.ring == i) { hot } else { 0.0 }),
            aim: self.drag.as_ref().map(|d| (d.ring, d.ok)),
            slots: self.slots().into_iter().map(|s| (s.a, s.b, s.r, s.w, m.lit.as_ref().is_some_and(|l| l.get(s.cpu).copied().unwrap_or(false)))).collect(),
        }
    }
    /// The page's part. The compositor has all of it as pictures of its own: then the page has nothing here.
    pub fn page(&self, c: &Canvas) {
        if self.glide {
            return;
        }
        let (g, m) = (self.geo(), &self.m);
        self.ground(quarter(self.made)).draw(c);
        for s in self.slots() {
            let role = self.core_role(s.cpu, self.wt, self.made, c.dark);
            c.arc(g.cx, g.cy, s.r * g.u, s.a, s.a + (s.b - s.a) * full(self.cores[s.cpu]), role, s.w * g.u);
        }
        middle(c, &g, m, self.wt, self.made, false);
        for (i, (d, (a, b, r, w))) in m.outer.dials.iter().zip(g.dials(m.outer.ring)).enumerate() {
            if d.value.is_some_and(|v| v > 0.0) {
                c.arc(g.cx, g.cy, r, a, a + (b - a) * self.dials[i].0, ring::ink(d), w);
            }
            ring::say(c, &g, m.outer.ring, i, d);
        }
        if m.outer.none() {
            ring::tell_none(c, &g);
        }
        for (i, (x, r)) in m.outer.acts.iter().zip(g.acts()).enumerate() {
            ring::tell(c, r, x, self.on.0 == Some(i), self.on.1 == Some(i));
        }
    }
    /// The slots of the core ring.
    fn slots(&self) -> Vec<Slot> {
        let m = &self.m;
        let mut of: Vec<(u8, Vec<usize>)> = Vec::new();
        for i in 0..self.cores.len() {
            let k = m.core_of.get(i).copied().unwrap_or(i as u8);
            match of.iter_mut().find(|x| x.0 == k) {
                Some(x) => x.1.push(i),
                None => of.push((k, vec![i])),
            }
        }
        let n = of.len();
        let gap = (0.0072f32).min(0.12 / n.max(1) as f32);
        let mut v = Vec::new();
        for (i, (_, l)) in of.iter().enumerate() {
            let (a, b) = (i as f32 / n as f32 + gap, (i + 1) as f32 / n as f32 - gap);
            for (t, cpu) in l.iter().take(2).enumerate() {
                let (r, w) = if l.len() == 1 { (1.0525, 0.18) } else { (1.0 + t as f32 * 0.105, 0.075) };
                v.push(Slot { cpu: *cpu, a, b, r, w });
            }
        }
        v
    }
    /// The colour of a core's line.
    fn core_role(&self, cpu: usize, wt: f32, made: f32, dark: bool) -> C {
        let m = &self.m;
        let lit = m.lit.as_ref().map(|x| x.get(cpu).copied().unwrap_or(false));
        let mine = m.kept.get(cpu).copied().unwrap_or(false);
        let calm = blend(C::Pc, C::Warn, wt, dark);
        match lit {
            Some(true) => C::Acc,
            Some(false) => C::Ctrl,
            None => blend(calm, if mine { C::Acc } else { C::T1 }, made * if mine || !m.kept.is_empty() { 1.0 } else { 0.4 }, dark),
        }
    }
    /// Each core is a part of the ring, each of its threads a line in it, as long as it is busy.
    // ---------- what moves ----------

    /// Each moving picture at its place; what changed of one is drawn anew. `now`: what is pointed at and held.
    pub fn movers(&mut self, g: &Gfx, dpi: f32, dark: bool, scroll: f32, now: &Now) -> Vec<Mover> {
        let k = dpi / 96.0;
        let o = self.geo();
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
            let n = (-w / 2.0, (b.d * k).round() / k);
            let turn = self.turn + b.at;
            // the trail behind it bends with its place: a new picture every 6 degrees
            let bend = (wrap1(turn) * 60.0).round() / 60.0;
            let id = format!("orb-{}", b.p.key);
            let held = drag.as_deref() == Some(b.p.key.as_str());
            let full = self.wt > 0.25 && b.p.ring == NORMAL && b.p.more == 0 && !held;
            let trail = if held || self.still || full || b.p.ring == PAUSED { 0.0 } else { self.trail(b.p.share, b.ring) };
            let look = Look1 {
                r, name: n, w, tiny: self.tiny(b), trail: trail.round(), full, bend, orbit: (b.ring * o.u).round(), ring: b.p.ring, edge: CORE_EDGE * o.u,
                over: now.hover == id || held, focus: now.focus == id, chosen: self.m.chosen == b.p.key,
            };
            let p = Prog { name: self.label(b), ..b.p.clone() };
            let of = number_of((&p.name, p.glyph, p.more, dark, dpi.to_bits(), format!("{look:?}")));
            if self.sprites.get(&b.p.key).is_none_or(|s| s.of != of) {
                let s = picture(g, dpi, dark, look.area(), of, |c| look.draw(c, &p));
                self.sprites.insert(b.p.key.clone(), s);
            }
            let s = &self.sprites[&b.p.key];
            let (px, py) = ((x * k).round() as i32 + s.off.0, ((y - scroll) * k).round() as i32 + s.off.1);
            out.push(Mover { key: b.p.key.clone(), r: [px, py, px + s.b.size.0, py + s.b.size.1], of, a: (b.a * 255.0) as u8 });
        }
        if let Some((n, of, x, y, w, h)) = self.tip(g, dpi, dark) {
            if self.sprites.get("tip").is_none_or(|s| s.of != of) {
                let s = picture(g, dpi, dark, R::new(0.0, 0.0, w, h), of, |c| n.paint(c, R::new(0.0, 0.0, w, h), &Now::default()));
                self.sprites.insert("tip".into(), s);
            }
            let s = &self.sprites["tip"];
            let (px, py) = ((x * k).round() as i32, ((y - scroll) * k).round() as i32);
            out.push(Mover { key: "tip".into(), r: [px, py, px + s.b.size.0, py + s.b.size.1], of, a: 255 });
        }
        let keep: Vec<String> = out.iter().map(|m| m.key.clone()).collect();
        self.sprites.retain(|k, _| keep.contains(k));
        out
    }
    fn trail(&self, share: f32, ring: f32) -> f32 {
        (6.0 + 70.0 * share.clamp(0.0, 1.0).sqrt()).min(0.42 * TAU * ring * self.geo().u / self.bodies.len().max(1) as f32)
    }
    /// What will happen to the held one: over the circle, where it hides nothing the hand goes to.
    fn tip(&self, g: &Gfx, dpi: f32, dark: bool) -> Option<(Node, u64, f32, f32, f32, f32)> {
        let d = self.drag.as_ref()?;
        let most = (self.r.w - 8.0).max(120.0);
        let mut n = tip_node(RINGS[d.ring].1, &d.words, d.ok, most);
        let w = n.nat(g).min(most);
        let h = n.lay(g, 0.0, 0.0, w);
        let of = number_of((d.ring, &d.words, d.ok, dark, dpi.to_bits(), w.to_bits()));
        Some((n, of, self.r.x + (self.r.w - w) / 2.0, self.r.y + ((self.r.h / 2.0 - self.geo().rr - h) / 2.0).max(0.0), w, h))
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
        if self.wave < 1.1 && !self.still && !self.glide {
            v.push(self.r);
        } else if self.beat < 0.6 && !self.still && !self.glide && self.drag.is_none() {
            v.push(self.heart());
        }
        if now.focus == HEART && !self.glide {
            v.push(self.heart());
        }
        v
    }
    pub fn draw_over(&self, c: &Canvas, now: &Now) {
        let g = self.geo();
        if self.glide {
            return;
        }
        if self.wave < 1.1 && !self.still {
            let e = 1.0 - (1.0 - self.wave / 1.1).powi(3);
            c.circle_a(g.cx, g.cy, mix(1.1, 3.2, e) * g.u, C::Acc, mix(26.0, 3.0, e) * g.u / 98.0, (1.0 - self.wave / 1.1) * 0.85);
        } else if self.beat < 0.6 && !self.still {
            let k = self.beat / 0.6;
            c.circle_a(g.cx, g.cy, mix(0.66, 0.83, 1.0 - (1.0 - k).powi(3)) * g.u, blend(C::T2, C::Warn, self.wt, c.dark), mix(2.0, 5.0, self.wt), (1.0 - k) * 0.8);
        }
        if now.focus == HEART {
            c.circle(g.cx, g.cy, 0.84 * g.u - 1.0, C::Acc, 2.0, &[]);
        }
    }
    #[cfg(test)]
    pub fn bodies(&self) -> Vec<(String, (f32, f32, f32), R)> {
        let g = self.geo();
        self.bodies.iter().map(|b| {
            let ((x, y), r) = (self.at(b), b.size * g.u);
            (b.p.key.clone(), (x, y, r), Self::name_of(b, (x, y)))
        }).collect()
    }
    #[cfg(test)]
    pub fn turned(&self) -> f32 {
        self.turn
    }
    #[cfg(test)]
    pub fn turn_to(&mut self, t: f32) {
        self.turn = t;
    }
    #[cfg(test)]
    pub fn core_edge(&self) -> (f32, f32, f32) {
        let g = self.geo();
        (g.cx, g.cy, CORE_EDGE * g.u)
    }
    #[cfg(test)]
    pub fn waves(&self) -> bool {
        self.wave < 1.1
    }
}

// ---------- the way, for Windows' compositor ----------

/// A picture with its middle (`Layer::mid`) and the size it was drawn for.
#[derive(Clone)]
struct Face {
    pic: Pic,
    mid: (f32, f32),
    r: f32,
}
/// What is shown of one thing, and what it was before, while the one fades into the other from `since` on.
struct Shown {
    face: Option<Face>,
    old: Option<Face>,
    since: f64,
}
/// The way of one thing: its middle in pixels, its angle, its size in points and how much of it is seen, tick by tick.
struct Way {
    x: Track,
    y: Track,
    turn: Track,
    r: Vec<f32>,
    a: Vec<f32>,
    cut: Option<Cut>,
}
/// Puts the layers together, from the back to the front.
struct Mix {
    was: HashMap<String, Shown>,
    now: HashMap<String, Shown>,
    out: Vec<Layer>,
    /// the time of the first tick, how many there are, and when a change begins to show
    t0: f64,
    n: usize,
    at: f64,
}
impl Mix {
    /// `solid`: nothing is seen through it, so the new picture comes in over the old one.
    fn put(&mut self, key: String, face: Option<Face>, solid: bool, w: Way) {
        let of = |f: &Option<Face>| f.as_ref().map(|f| f.pic.of);
        let s = match self.was.remove(&key) {
            None => Shown { face, old: None, since: f64::MIN },
            Some(s) if of(&s.face) == of(&face) => Shown { face, old: s.old.filter(|_| self.t0 < s.since + FADE), since: s.since },
            Some(s) => Shown { face, old: s.face, since: self.at },
        };
        let up = |i: usize| ((self.t0 + i as f64 * TICK - s.since) / FADE).clamp(0.0, 1.0) as f32;
        for (f, new) in [(&s.old, false), (&s.face, true)] {
            let Some(f) = f else { continue };
            let a: Vec<f32> = (0..self.n).map(|i| w.a[i.min(w.a.len() - 1)] * match (new, solid && s.face.is_some()) {
                (true, _) => up(i),
                (false, true) => if up(i) < 1.0 { 1.0 } else { 0.0 },
                (false, false) => 1.0 - up(i),
            }).collect();
            if a.iter().all(|a| *a <= 0.0) {
                continue;
            }
            let size = if w.r.is_empty() { Track::still(1.0) } else { Track::fit(self.t0, &w.r.iter().map(|r| r / f.r).collect::<Vec<_>>(), 0.0005) };
            let size = if !size.moves() && (size.last - 1.0).abs() < 1e-3 { Track::still(1.0) } else { size };
            self.out.push(Layer { key: format!("{key} {:x}", f.pic.of), pic: f.pic.clone(), mid: f.mid, x: w.x.clone(), y: w.y.clone(), turn: w.turn.clone(), size, a: Track::fit(self.t0, &a, 0.004), cut: w.cut.clone(), clip: None });
        }
        self.now.insert(key, s);
    }
}
/// A picture of the box `a`, drawn by `f` when it is needed, and where the point (0, 0) of that drawing lies in it.
pub fn face(of: u64, dpi: f32, dark: bool, a: R, f: impl Fn(&Canvas) + 'static) -> (Pic, (f32, f32)) {
    let k = dpi / 96.0;
    let mid = (-(a.x * k).floor(), -(a.y * k).floor());
    (Pic { of, make: Rc::new(move |g| picture(g, dpi, dark, a, of, |c| f(c)).b) }, mid)
}

impl Scene {
    pub fn now(&self) -> f64 {
        self.fixed.unwrap_or_else(glide::clock)
    }
    pub fn glides(&self) -> bool {
        self.glide
    }
    /// Nothing is handed over yet: it begins from where everything is now.
    pub fn begins(&self) -> bool {
        self.path.is_empty()
    }
    /// From here on the compositor moves the pictures (or this program does again). They go on from where they are.
    pub fn glide_on(&mut self, on: bool) {
        if self.glide == on {
            return;
        }
        self.sync();
        self.path.clear();
        self.shown.clear();
        self.glide = on;
        if on {
            self.spin = self.pace();
            self.cores = self.m.cores.clone();
            self.fast = vec![0.0; self.cores.len()];
            for b in &mut self.bodies {
                (b.goal, b.v, b.q, b.vq) = (b.to, Speed::default(), (0.0, 0.0), (0.0, 0.0));
            }
        } else {
            // the row starts at its first place again: what it went on by goes into the turn
            let on = self.bodies.iter().find(|b| !b.gone).map_or(0.0, |b| b.to);
            self.turn = wrap1(self.turn + on);
            for b in &mut self.bodies {
                b.at -= on;
                b.to -= on;
                (b.q, b.vq) = ((0.0, 0.0), (0.0, 0.0));
            }
            self.since = 0.0;
        }
        (self.wt, self.made) = self.want();
    }
    fn snap(&self) -> Snap {
        let u = self.geo().u;
        Snap {
            turn: self.turn,
            spin: self.spin,
            wave: self.wave,
            beat: self.beat,
            bodies: self.bodies.iter().map(|b| {
                let (x, y) = self.at(b);
                // (at rest it is as large as its picture, to the pixel)
                let r = b.size * u + self.exact(b.to_size * u) - b.to_size * u;
                One { id: b.id, x, y, r, at: b.at, ring: b.ring, size: b.size, a: b.a, d: b.d, v: b.v, goal: b.goal, q: b.q, vq: b.vq }
            }).collect(),
            cores: self.cores.iter().copied().zip(self.fast.iter().copied()).collect(),
            dials: self.dials,
        }
    }
    /// A size in points that is half a pixel exactly.
    fn exact(&self, r: f32) -> f32 {
        ((r * self.k * 2.0).round() / 2.0 / self.k).max(8.0)
    }
    /// Everything is where it is at this tick, and `f` of the way to the next one.
    fn load_snap(&mut self, a: &Snap, b: &Snap, f: f32) {
        self.turn = mix(a.turn, b.turn, f);
        self.spin = mix(a.spin, b.spin, f);
        (self.wave, self.beat) = (mix(a.wave, b.wave, f), mix(a.beat, b.beat, f));
        for x in &mut self.bodies {
            let (Some(p), Some(q)) = (a.bodies.iter().find(|o| o.id == x.id), b.bodies.iter().find(|o| o.id == x.id)) else { continue };
            (x.at, x.ring, x.size, x.a, x.d) = (mix(p.at, q.at, f), mix(p.ring, q.ring, f), mix(p.size, q.size, f), mix(p.a, q.a, f), mix(p.d, q.d, f));
            (x.v, x.goal, x.vq) = (p.v, p.goal, p.vq);
            x.q = (mix(p.q.0, q.q.0, f), mix(p.q.1, q.q.1, f));
        }
        if a.cores.len() == self.m.cores.len() {
            self.cores = a.cores.iter().zip(&b.cores).map(|(a, b)| mix(a.0, b.0, f)).collect();
            self.fast = a.cores.iter().map(|c| c.1).collect();
        }
        self.dials = [0, 1, 2, 3].map(|i| (mix(a.dials[i].0, b.dials[i].0, f), a.dials[i].1));
    }
    /// Everything is where it is SEEN now: a press, a pull and a screen reader go by that.
    pub fn sync(&mut self) {
        if self.glide && !self.path.is_empty() {
            self.look_at(self.now());
        }
    }
    fn look_at(&mut self, t: f64) {
        let path = std::mem::take(&mut self.path);
        let x = ((t - self.t0) / TICK).clamp(0.0, (path.len() - 1) as f64);
        let i = x as usize;
        self.load_snap(&path[i], &path[(i + 1).min(path.len() - 1)], (x - i as f64) as f32);
        self.path = path;
    }
    /// One tick on, for the compositor: everything starts and ends softly.
    fn tick(&mut self) {
        use glide::spring;
        let dt = TICK as f32;
        let to = self.pace();
        let was = self.spin;
        // (it stops at once for the hand, and gets going slowly)
        self.spin = if (to - was).abs() < 1e-6 { to } else { mix(was, to, 1.0 - (-dt * if to == 0.0 { 14.0 } else { 2.0 }).exp()) };
        self.turn += dt * (was + self.spin) / 2.0;
        for t in [&mut self.wave, &mut self.beat] {
            *t = (*t + dt).min(99.0);
        }
        let n = self.bodies.iter().filter(|b| !b.gone).count().max(1) as f32;
        // one after the other: who leaves fades, then the others make room, then the new ones come in where there is room
        let leaving = self.bodies.iter().any(|b| b.gone && b.a > 0.0);
        let rings: Vec<f32> = self.bodies.iter().map(|b| self.ring_of(b)).collect();
        let room: Vec<bool> = self.bodies.iter().map(|b| b.a > 0.0 || !leaving && self.bodies.iter().all(|o| o.id == b.id || o.gone || o.a <= 0.0 || apart(wrap1(b.at), wrap1(o.at)).abs() * n >= 0.85)).collect();
        for ((b, ring), room) in self.bodies.iter_mut().zip(rings).zip(room) {
            if !leaving && !b.gone {
                b.goal = b.to;
            }
            spring(&mut b.at, &mut b.v.at, b.goal, SLIDE, dt, 1e-6);
            spring(&mut b.ring, &mut b.v.ring, ring, 5.0, dt, 1e-5);
            spring(&mut b.size, &mut b.v.size, b.to_size, 6.0, dt, 1e-5);
            spring(&mut b.d, &mut b.v.d, b.to_d, 6.0, dt, 1e-3);
            let by = dt / FADE as f32;
            b.a = if b.gone { (b.a - by).max(0.0) } else if room { (b.a + by).min(1.0) } else { b.a };
        }
        // while nothing turns each stands on whole pixels, sharp as on the page
        let rest = to == 0.0 && self.spin == 0.0;
        let g = self.geo();
        let (turn, k) = (self.turn, self.k);
        for b in &mut self.bodies {
            let (x, y) = g.at(turn + b.at, b.ring * g.u);
            let q = |v: f32| if rest { (v * k).round() / k - v } else { 0.0 };
            let w = if rest { 10.0 } else { 3.0 };
            spring(&mut b.q.0, &mut b.vq.0, q(x), w, dt, 1e-3);
            spring(&mut b.q.1, &mut b.vq.1, q(y), w, dt, 1e-3);
        }
        if self.cores.len() != self.m.cores.len() {
            self.cores = self.m.cores.clone();
        }
        self.fast.resize(self.cores.len(), 0.0);
        for ((c, v), to) in self.cores.iter_mut().zip(&mut self.fast).zip(&self.m.cores) {
            spring(c, v, *to, 7.0, dt, 0.02);
        }
        for i in 0..4 {
            let to = self.dial_to(i);
            spring(&mut self.dials[i].0, &mut self.dials[i].1, to, 4.0, dt, 1e-4);
        }
    }
    /// Works out the way of everything from the time `t` on. `go` false: all of it stands still where it is (nobody sees it).
    pub fn plan(&mut self, t: f64, go: bool) {
        if self.fast.len() != self.cores.len() {
            self.fast = vec![0.0; self.cores.len()];
        }
        self.planned = t;
        if !go {
            if !self.path.is_empty() {
                self.look_at(t);
            }
            (self.path, self.t0) = (vec![self.snap()], t);
            return;
        }
        // what is shown until the new way is there stays as it was handed over
        let mut path: Vec<Snap> = Vec::with_capacity(SPAN + LEAD + 4);
        let end = self.t0 + (self.path.len().max(1) - 1) as f64 * TICK;
        if self.path.len() > 1 && t < end {
            let i = ((t - self.t0) / TICK).max(0.0) as usize;
            let from = i.saturating_sub(2);
            path.extend(self.path[from..(i + 1 + LEAD).min(self.path.len())].iter().cloned());
            self.t0 += from as f64 * TICK;
            let last = path[path.len() - 1].clone();
            self.load_snap(&last, &last, 0.0);
        } else {
            // it stood still, or the way was over: it goes on from there
            if let Some(last) = self.path.last().cloned() {
                self.load_snap(&last, &last, 0.0);
            }
            self.t0 = t;
        }
        if std::mem::take(&mut self.fresh.0) {
            self.wave = 0.0;
        }
        if std::mem::take(&mut self.fresh.1) {
            self.beat = 0.0;
        }
        self.bodies.retain(|b| !b.gone || b.a > 0.0);
        // whole turns say nothing: the numbers stay small
        let whole = self.turn.floor();
        self.turn -= whole;
        path.iter_mut().for_each(|s| s.turn -= whole);
        let low = self.bodies.iter().map(|b| b.at.min(b.to).min(b.goal)).fold(f32::MAX, f32::min);
        if low >= 1.0 && low < f32::MAX {
            let low = low.floor();
            for b in &mut self.bodies {
                (b.at, b.to, b.goal) = (b.at - low, b.to - low, b.goal - low);
            }
            path.iter_mut().flat_map(|s| &mut s.bodies).for_each(|b| (b.at, b.goal) = (b.at - low, b.goal - low));
        }
        if path.is_empty() {
            path.push(self.snap());
        }
        while path.len() < SPAN {
            self.tick();
            path.push(self.snap());
        }
        self.path = path;
        self.look_at(t);
    }
    /// Seconds until a new way must be handed over; None: nothing moves.
    pub fn left(&self, t: f64) -> Option<f64> {
        let (a, b) = (self.path.last()?, self.path.get(self.path.len().max(2) - 2)?);
        let moves = a.turn != b.turn || a.bodies.iter().zip(&b.bodies).any(|(a, b)| a.x != b.x || a.y != b.y);
        moves.then(|| (self.t0 + (self.path.len() - 1) as f64 * TICK - t - REST).max(0.0))
    }
    /// When another program than now (or none) will be under this place of the page, in seconds.
    pub fn next_under(&self, x: f32, y: f32, t: f64) -> Option<f64> {
        let on = |s: &Snap| s.bodies.iter().rev().find(|o| self.bodies.iter().any(|b| b.id == o.id && !b.gone && {
            let (l, w) = (o.r.max(b.w / 2.0), y - o.y);
            (o.x - x).abs() <= l && w >= -o.r && w <= o.d + NAME_H
        })).map(|o| o.id);
        let i = ((t - self.t0) / TICK).max(0.0) as usize;
        let now = on(self.path.get(i)?);
        self.path[i..].iter().position(|s| on(s) != now).map(|n| n as f64 * TICK)
    }
    /// The held one follows the hand: nothing else is worked out for it.
    pub fn follow(&self, l: &mut [Layer]) {
        let Some(d) = &self.drag else { return };
        let Some(b) = self.bodies.iter().find(|b| b.p.key == d.key) else { return };
        let (disc, name) = (format!("disc {} ", d.key), format!("name {} ", d.key));
        for x in l.iter_mut().filter(|x| x.key.starts_with(&disc) || x.key.starts_with(&name)) {
            let y = if x.key.starts_with(&name) { d.y + b.d } else { d.y };
            (x.x, x.y) = (Track::still((d.x * self.k).round()), Track::still((y * self.k).round()));
        }
    }
    /// Every moving picture with its way, from the back to the front.
    pub fn layers(&mut self, g: &Gfx, dpi: f32, dark: bool, now: &Now) -> Vec<Layer> {
        if self.path.is_empty() {
            return vec![];
        }
        let k = dpi / 96.0;
        let (o, m) = (self.geo(), Rc::new(self.m.clone()));
        let (cx, cy, u) = (o.cx, o.cy, o.u);
        let (wt, made) = self.want();
        // (the ring around it says how large all that is inside is)
        let base = number_of((dark, dpi.to_bits(), format!("{:?}", m.outer.ring), [self.r.x, self.r.y, self.r.w, self.r.h].map(f32::to_bits)));
        let mut mix_ = Mix { was: std::mem::take(&mut self.shown), now: HashMap::new(), out: vec![], t0: self.t0, n: self.path.len(), at: self.planned.max(self.t0) + LEAD as f64 * TICK };
        let fit = |f: &dyn Fn(&Snap) -> f32, near: f32| Track::fit(self.t0, &self.path.iter().map(f).collect::<Vec<_>>(), near);
        // what lies where it was drawn on the page
        let here = |a: Vec<f32>| Way { x: Track::still(0.0), y: Track::still(0.0), turn: Track::still(0.0), r: vec![], a, cut: None };
        let flat = |(pic, mid): (Pic, (f32, f32))| Some(Face { pic, mid, r: 1.0 });

        // the ground: on a colour of its own, so another one comes in over it as a whole
        let ground = self.ground(if made > 0.0 && self.drag.is_none() { 1.0 } else { 0.0 });
        {
            let (of, r) = (number_of((base, "ground", ground.of())), self.r);
            mix_.put("ground".into(), flat(face(of, dpi, dark, r, move |c| {
                c.fill(r.grown(1.0), C::Bg);
                ground.draw(c);
            })), true, here(vec![1.0]));
        }
        // how busy each core is, and the gauges: the whole line, and how far of it is seen. (A long one goes in quarters of the
        // circle: what is cut off is always less than half of it)
        type Seen = Box<dyn Fn(&Snap) -> f32>;
        let mut lines: Vec<(String, f32, f32, f32, f32, C, Seen)> = self.slots().into_iter().map(|s| {
            let cpu = s.cpu;
            (format!("core {cpu}"), s.a, s.b, s.r * u, s.w * u, self.core_role(cpu, wt, made, dark), Box::new(move |p: &Snap| full(p.cores.get(cpu).map_or(0.0, |c| c.0))) as Seen)
        }).collect();
        for (i, (d, (a, b, r, w))) in m.outer.dials.iter().zip(o.dials(m.outer.ring)).enumerate() {
            if d.value.is_some() {
                lines.push((format!("dial {i}"), a, b, r, w, ring::ink(d), Box::new(move |p: &Snap| p.dials[i].0)));
            }
            let (d, ring_) = (d.clone(), m.outer.ring);
            let f = face(number_of((base, "say", i, &d.name, &d.said, d.role)), dpi, dark, o.said(ring_, i).0.grown(2.0), move |c| ring::say(c, &o, ring_, i, &d));
            // (its ground is the page's: the old number goes while the new one comes)
            mix_.put(format!("say {i}"), flat(f), false, here(vec![1.0]));
        }
        if m.outer.none() {
            let f = face(number_of((base, "no acts")), dpi, dark, o.acts()[0].grown(1.0), move |c| ring::tell_none(c, &o));
            mix_.put("act none".into(), flat(f), false, here(vec![1.0]));
        }
        for (i, (x, r)) in m.outer.acts.iter().zip(o.acts()).enumerate() {
            let (x, over, focus) = (x.clone(), self.on.0 == Some(i), self.on.1 == Some(i));
            let f = face(number_of((base, "act", i, &x.name, &x.what, &x.when, x.kind, over, focus)), dpi, dark, r.grown(1.0), move |c| ring::tell(c, r, &x, over, focus));
            mix_.put(format!("act {i}"), flat(f), false, here(vec![1.0]));
        }
        for (name, from, to, r, w, role, seen) in lines {
            let parts = ((to - from) / 0.2501).ceil().max(1.0) as usize;
            let one = (to - from) / parts as f32;
            for j in 0..parts {
                let a = from + j as f32 * one;
                let (mut l, mut t, mut e, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for i in 0..=12 {
                    let (x, y) = o.at(a + one * i as f32 / 12.0, r);
                    (l, t, e, b) = (l.min(x), t.min(y), e.max(x), b.max(y));
                }
                let area = R::new(l, t, e - l, b - t).grown(w / 2.0 + 2.0);
                let f = face(number_of((base, "line", role, [a, one, r, w].map(f32::to_bits))), dpi, dark, area, move |c| c.arc(cx, cy, r, a, a + one, role, w));
                let turn = fit(&|p| 360.0 * (a + ((to - from) * seen(p) - j as f32 * one).clamp(0.0, one)), 0.01);
                mix_.put(format!("{name} {j}"), flat(f), false, Way { cut: Some(Cut { x: cx * k, y: cy * k, turn }), ..here(vec![1.0]) });
            }
        }
        {
            let (m, focus) = (m.clone(), now.focus == HEART);
            let w = 0.84 * u + 2.0;
            let of = number_of((base, "heart", &m.who, &m.big, &m.under, m.glyph, wt.to_bits(), made.to_bits(), focus));
            let f = face(of, dpi, dark, R::new(cx - w, cy - w, 2.0 * w, 2.0 * w), move |c| middle(c, &o, &m, wt, made, focus));
            mix_.put("heart".into(), flat(f), true, here(vec![1.0]));
        }
        // one circle for a new answer time
        let at_middle = |r: Vec<f32>, a: Vec<f32>| Way { x: Track::still(cx * k), y: Track::still(cy * k), turn: Track::still(0.0), r, a, cut: None };
        if self.drag.is_none() && self.path.iter().any(|s| s.beat < 0.6) {
            let p = |s: &Snap| (s.beat / 0.6).clamp(0.0, 1.0);
            let r = 0.745 * u;
            let (pic, mid) = face(number_of((base, "beat", wt.to_bits())), dpi, dark, R::new(-r, -r, 2.0 * r, 2.0 * r).grown(4.0), move |c| c.circle(0.0, 0.0, r, blend(C::T2, C::Warn, wt, c.dark), mix(2.0, 5.0, wt), &[]));
            let way = at_middle(self.path.iter().map(|s| mix(0.66, 0.83, 1.0 - (1.0 - p(s)).powi(3)) * u).collect(), self.path.iter().map(|s| (1.0 - p(s)) * 0.8).collect());
            mix_.put("beat".into(), Some(Face { pic, mid, r }), false, way);
        }
        // the wave of a help: its line gets thinner on its way out, so it is a few circles that fade into each other
        if self.path.iter().any(|s| s.wave < 1.1) {
            const AT: [f32; 5] = [0.0, 0.2, 0.45, 0.72, 1.0];
            let out = |e: f32| (mix(1.1, 3.2, e) * u, mix(26.0, 3.0, e) * u / 98.0);
            let e = |s: &Snap| 1.0 - (1.0 - (s.wave / 1.1).clamp(0.0, 1.0)).powi(3);
            for (j, to) in AT.iter().enumerate() {
                let (r, w) = out(*to);
                let (pic, mid) = face(number_of((base, "wave", j)), dpi, dark, R::new(-r, -r, 2.0 * r, 2.0 * r).grown(w / 2.0 + 2.0), move |c| c.circle(0.0, 0.0, r, C::Acc, w, &[]));
                let near = |e: f32| {
                    let low = if j == 0 { 1.0 } else { (e - AT[j - 1]) / (to - AT[j - 1]) };
                    let high = if j == 4 { 1.0 } else { (AT[j + 1] - e) / (AT[j + 1] - to) };
                    low.min(high).clamp(0.0, 1.0)
                };
                let way = at_middle(self.path.iter().map(|s| out(e(s)).0).collect(), self.path.iter().map(|s| near(e(s)) * (1.0 - s.wave / 1.1).max(0.0) * 0.85).collect());
                mix_.put(format!("wave {j}"), Some(Face { pic, mid, r }), false, way);
            }
        }
        // the programs: the trail or the line to the cores, the disc, the name. The held one lies over the others
        let drag = self.drag.as_ref().map(|d| d.key.clone());
        let mut l: Vec<&Body> = self.bodies.iter().collect();
        l.sort_by_key(|b| Some(&b.p.key) == drag.as_ref());
        for b in l {
            let mut all: Vec<One> = Vec::with_capacity(self.path.len());
            let first = self.path.iter().find_map(|s| s.bodies.iter().find(|o| o.id == b.id));
            let Some(first) = first else { continue };
            for s in &self.path {
                let one = s.bodies.iter().find(|o| o.id == b.id).copied();
                all.push(one.unwrap_or(One { a: 0.0, ..*first }));
            }
            let col = |f: &dyn Fn(&One) -> f32, near: f32| Track::fit(self.t0, &all.iter().map(f).collect::<Vec<_>>(), near);
            let (x, y) = (col(&|o| o.x * k, 0.02), col(&|o| o.y * k, 0.02));
            let a: Vec<f32> = all.iter().map(|o| o.a).collect();
            let key = &b.p.key;
            let id = format!("orb-{key}");
            let held = drag.as_ref() == Some(key);
            let r = self.exact(b.to_size * u);
            let ring = self.ring_of(b);
            let tied = m.mood == Mood::Full && b.p.ring == NORMAL && b.p.more == 0 && !held;
            let trail = if held || tied || b.p.ring == PAUSED { 0.0 } else { (self.trail(b.p.share, ring) / 4.0).round() * 4.0 };
            let look = Look1 { r, name: (-b.w / 2.0, 0.0), w: b.w, tiny: self.tiny(b), trail, full: tied, bend: 0.0, orbit: (ring * u).round(), ring: b.p.ring, edge: CORE_EDGE * u, over: now.hover == id || held, focus: now.focus == id, chosen: m.chosen == *key };
            // drawn as at the top of the ring, and turned with its place
            let tail = (trail >= 1.0 || tied).then(|| {
                let of = number_of((base, "tail", format!("{:?}", (r, trail, tied, look.orbit, look.ring == SLOWED))));
                let mut a = R::new(0.0, 0.0, 0.0, 0.0);
                for (x, y) in look.tail().into_iter().chain(tied.then(|| look.tie())) {
                    let (e, b) = (a.right().max(x), a.bottom().max(y));
                    (a.x, a.y) = (a.x.min(x), a.y.min(y));
                    (a.w, a.h) = (e - a.x, b - a.y);
                }
                face(of, dpi, dark, a.grown(3.0), move |c| look.draw_tail(c))
            });
            let turn = Track::fit(self.t0, &self.path.iter().zip(&all).map(|(s, o)| 360.0 * (s.turn + o.at)).collect::<Vec<_>>(), 0.01);
            mix_.put(format!("tail {key}"), tail.and_then(flat), false, Way { x: x.clone(), y: y.clone(), turn, r: vec![], a: a.clone(), cut: None });
            let p = b.p.clone();
            let of = number_of((base, "disc", p.glyph, p.more, format!("{:?}", (r, look.tiny, look.ring, look.over, look.focus, look.chosen))));
            let (pic, mid) = face(of, dpi, dark, R::new(-r, -r, 2.0 * r, 2.0 * r).grown(6.0), move |c| look.draw_disc(c, &p));
            mix_.put(format!("disc {key}"), Some(Face { pic, mid, r }), true, Way { x: x.clone(), y, turn: Track::still(0.0), r: all.iter().map(|o| o.r.max(1.0)).collect(), a: a.clone(), cut: None });
            let (name, w) = (self.label(b), b.w);
            let f = face(number_of((base, "name", &name, w.to_bits())), dpi, dark, R::new(-w / 2.0 - 1.0, -1.0, w + 2.0, NAME_H + 2.0), move |c| draw_name(c, &name, (-w / 2.0, 0.0), w));
            mix_.put(format!("name {key}"), flat(f), false, Way { x, y: col(&|o| (o.y + o.d) * k, 0.02), turn: Track::still(0.0), r: vec![], a, cut: None });
        }
        if let Some((_, of, x, y, w, h)) = self.tip(g, dpi, dark) {
            let (ring, words, ok, most) = self.drag.as_ref().map(|d| (d.ring, d.words.clone(), d.ok, (self.r.w - 8.0).max(120.0))).unwrap_or_default();
            let f = face(of, dpi, dark, R::new(0.0, 0.0, w, h), move |c| {
                let mut n = tip_node(RINGS[ring].1, &words, ok, most);
                n.lay(c.g, 0.0, 0.0, w);
                n.paint(c, R::new(0.0, 0.0, w, h), &Now::default());
            });
            mix_.put("tip".into(), flat(f), false, Way { x: Track::still((x * k).round()), y: Track::still((y * k).round()), ..here(vec![1.0]) });
        }
        self.shown = mix_.now;
        mix_.out
    }
}
/// The line that says what will happen to the held one, with the name of the ring under it.
fn tip_node(ring: &str, words: &str, ok: bool, most: f32) -> Node {
    let ink = if ok { C::Acc } else { C::Warn };
    let said = runs(vec![Run { text: format!("{ring}  "), strong: true, role: None }, Run { text: words.into(), strong: false, role: None }], SM, C::T1);
    row(SP2, vec![dot(ink, 8.0).mid(), said.max(most - 40.0).mid()]).pad(SP3, SP1, SP3, 6.0).bg(C::S3).line(ink).rad(6.0)
}
/// An action around the orbit: "act:" and its number.
pub const ACT: &str = "act:";
/// The control of the orbit that is no program: the middle.
pub const HEART: &str = "orb-heart";

fn quarter(x: f32) -> f32 {
    (x * 4.0).round() / 4.0
}
/// All that stands still in the orbit.
struct Ground {
    g: Geo,
    ring: Ring,
    hot: [f32; 3],
    /// the ring a held program is over, and whether it goes there
    aim: Option<(usize, bool)>,
    /// each thread's line: from, to, how far out, how wide, and whether the pressed program may run there
    slots: Vec<(f32, f32, f32, f32, bool)>,
}
impl Ground {
    fn of(&self) -> u64 {
        let l: Vec<_> = self.slots.iter().map(|s| ([s.0, s.1].map(f32::to_bits), s.4)).collect();
        number_of((self.ring, self.hot.map(f32::to_bits), self.aim, l, [self.g.rr, self.g.u].map(f32::to_bits)))
    }
    fn draw(&self, c: &Canvas) {
        let (cx, cy, u) = (self.g.cx, self.g.cy, self.g.u);
        ring::ground(c, &self.g, self.ring);
        for (i, at) in rings(u).iter().enumerate() {
            let aim = self.aim.filter(|a| a.0 == i);
            let role = match aim {
                Some((_, ok)) => if ok { C::Acc } else { C::Warn },
                None => blend(C::Line, C::Pc, self.hot[i] * 0.6, c.dark),
            };
            c.circle(cx, cy, at * u, role, if aim.is_some() { 3.0 } else { 1.5 }, if i == PAUSED { &[3.0, 4.0] } else { &[] });
        }
        if self.slots.is_empty() {
            // no reading: the empty ring says so
            c.circle(cx, cy, 1.05 * u, C::S2, 0.18 * u, &[]);
        }
        for (a, b, r, w, lit) in &self.slots {
            c.arc(cx, cy, r * u, *a, *b, if *lit { C::DiscAcc } else { C::S3 }, w * u);
        }
    }
}
/// How much of its line a core at this many percent fills.
fn full(pct: f32) -> f32 {
    (pct / 100.0).clamp(0.0, 1.0).max(0.02)
}
/// The line of one thread in the core ring: from `a` to `b` of the turn, its ring and its width in core sizes.
struct Slot {
    cpu: usize,
    a: f32,
    b: f32,
    r: f32,
    w: f32,
}
/// The program in use with its answer time. `focus`: the keyboard is on it, and this draws its frame too.
fn middle(c: &Canvas, g: &Geo, m: &Model, wt: f32, made: f32, focus: bool) {
    let (cx, cy, u, dark) = (g.cx, g.cy, g.u, c.dark);
    let heart = blend(blend(C::S2, C::HeartWarn, wt, dark), C::HeartAcc, made, dark);
    c.dot(cx, cy, 0.84 * u, heart);
    if wt > 0.3 {
        c.circle_a(cx, cy, 0.84 * u - 2.0, C::Warn, 3.0, 0.5 * wt);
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
    mid(&m.big, cy + 0.11 * u, size, blend(C::T1, C::Warn, wt, dark), true, 1.5 * u);
    mid(&m.under, cy + 0.42 * u, (0.135 * u).clamp(11.0, 13.0), C::T2, false, 1.3 * u);
    if focus {
        c.circle(cx, cy, 0.84 * u - 1.0, C::Acc, 2.0, &[]);
    }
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
    /// no room for a number in it
    tiny: bool,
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
        self.draw_tail(c);
        self.draw_disc(c, p);
        draw_name(c, &p.name, self.name, self.w);
    }
    fn draw_tail(&self, c: &Canvas) {
        if self.full {
            c.line_a((0.0, 0.0), self.tie(), C::Warn, 2.0, 0.75);
        }
        let tail = self.tail();
        for (i, w) in tail.windows(2).enumerate() {
            c.line_a(w[0], w[1], if self.ring == SLOWED { C::Pc } else { C::Acc }, 3.0, 0.7 - 0.1 * i as f32);
        }
    }
    fn draw_disc(&self, c: &Canvas, p: &Prog) {
        c.dot(0.0, 0.0, self.r + 3.0, C::Bg);
        let still = self.ring == PAUSED;
        let role = if self.ring == SLOWED { C::Slow } else if still { C::Held } else { C::Run };
        let ink = if still { C::OnHeld } else { C::OnRun };
        // (pointed at it goes away from its picture's colour, never towards it)
        c.dot(0.0, 0.0, self.r, if self.over { blend(role, if still { C::Edge } else { C::Bg }, 0.18, c.dark) } else { role });
        if still {
            c.circle(0.0, 0.0, self.r - 0.75, C::Edge, 1.5, &[]);
        }
        if self.chosen {
            c.circle(0.0, 0.0, self.r + 1.5, C::Acc, 2.0, &[]);
        }
        if self.tiny && !still {
            [-1.0, 0.0, 1.0].iter().for_each(|i| c.dot(i * self.r * 0.45, 0.0, self.r * 0.15, ink));
        } else if p.more > 0 && !self.tiny {
            let w = format!("+{}", p.more);
            let size = number_size(p.more);
            let s = measure(c.g, &w, size, true);
            // (a number has its pause mark over it)
            c.text(&w, -s.0 / 2.0, -s.1 / 2.0 + if still { self.r * 0.28 } else { 0.0 }, size, ink, true);
            if still {
                pause(c, 0.0, -self.r * 0.45, self.r * 0.45);
            }
        } else if still {
            pause(c, 0.0, 0.0, self.r);
        } else {
            glyph(c, p.glyph, 0.0, 0.0, self.r * 1.05, ink, 1.6);
        }
        if self.focus {
            c.circle(0.0, 0.0, self.r + 4.0, C::Acc, 2.0, &[]);
        }
    }
}
/// The mark of what is paused, for a dot of the size `r`.
fn pause(c: &Canvas, x: f32, y: f32, r: f32) {
    pause_a(c, x, y, r, 1.0);
}
/// The same, see-through by `a`.
pub fn pause_a(c: &Canvas, x: f32, y: f32, r: f32, a: f32) {
    let k = r / 20.0;
    for at in [-6.0, 2.0] {
        c.round_a(R::new(x + at * k, y - 7.0 * k, 4.0 * k, 14.0 * k), k.min(1.0), C::OnHeld, a);
    }
}
fn draw_name(c: &Canvas, name: &str, (x, y): (f32, f32), w: f32) {
    c.round_a(R::new(x, y, w, NAME_H), 4.0, C::Bg, 0.85);
    let f = Font { size: XS, role: C::T1, strong: true, wrap: false, al: Al::Center, tab: false };
    let l = c.g.lay(&[Run { text: name.into(), strong: false, role: None }], &f, w - 4.0);
    c.layout(&l, x + 2.0, y + (NAME_H - Gfx::size(&l).1) / 2.0, C::T1);
}

fn number_size(more: usize) -> f32 {
    if more > 99 { XS } else { SM }
}
/// The width of the number of small ones, as wide as any with as many digits: a new count moves nothing.
fn number_w(g: &Gfx, more: usize) -> f32 {
    if more == 0 { 0.0 } else { measure(g, &format!("+{}", "8".repeat(more.to_string().len())), number_size(more), true).0.ceil() }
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
    /// All the way round, in every size of window, calm, full, slowed and paused: no program or name lies on another one or on
    /// the cores.
    #[test]
    fn nothing_ever_lies_on_a_name() {
        let g = Gfx::new().unwrap();
        for (w, h) in [(632.0, 745.0), (380.0, 380.0), (300.0, 320.0), (900.0, 1000.0), (334.0, 400.0)] {
            let r = R::new(20.0, 60.0, w, h);
            for (mood, ring) in [(Mood::Calm, NORMAL), (Mood::Full, NORMAL), (Mood::Helped, SLOWED), (Mood::Helped, PAUSED)] {
                let mut s = Scene::default();
                s.take(&g, Model { mood, progs: progs(room(r), ring), cores: vec![40.0; 16], ..Default::default() }, r);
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
                }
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
    /// Three to twelve programs with long names in a narrow, a middle and a wide window, one whole turn in small steps: every
    /// name keeps its place under its program and its length, and none ever lies on another one or on another program.
    #[test]
    fn names_keep_their_place_all_the_way_round() {
        let g = Gfx::new().unwrap();
        // (the box of the orbit in windows of 340, 700 and 1280 points: pages/around.rs `orbit_page`)
        for (w, h) in [(308.0, 320.0), (668.0, 520.0), (848.0, 745.0)] {
            for n in [3, 8, 12] {
                for (mood, ring) in [(Mood::Calm, NORMAL), (Mood::Helped, SLOWED), (Mood::Helped, PAUSED), (Mood::Full, NORMAL)] {
                    let mut l = progs(n, ring);
                    l.iter_mut().enumerate().for_each(|(i, p)| p.name = ["Backup and sync service", "Antimalware executable", "Heroes of the long name", "Python"][i % 4].into());
                    let mut s = Scene::default();
                    s.take(&g, Model { mood, load: 0.5, progs: l, cores: vec![40.0; 16], ..Default::default() }, R::new(16.0, 90.0, w, h));
                    let place = |s: &Scene| s.bodies().iter().map(|b| ((b.2.x - b.1 .0) * 16.0, (b.2.y - b.1 .1) * 16.0, b.2.w, b.2.h)).map(|x| [x.0.round() as i32, x.1.round() as i32, x.2 as i32, x.3 as i32]).collect::<Vec<_>>();
                    let was = place(&s);
                    for t in 0..2000 {
                        s.turn_to(t as f32 / 2000.0);
                        let at = format!("at {t} in {w}x{h}, {n} programs, {mood:?} {ring}");
                        assert_eq!(place(&s), was, "{at}");
                        let b = s.bodies();
                        for (i, x) in b.iter().enumerate() {
                            assert!(b[i + 1..].iter().all(|y| !x.2.meets(&y.2)), "a name on a name {at}");
                            assert!(b.iter().enumerate().all(|(j, y)| i == j || !hits(&x.2, y.1)), "a name on a program {at}");
                        }
                    }
                    assert!(s.bodies().iter().all(|b| b.2.w >= 26.0), "a name is still one: {:?}", s.bodies().iter().map(|b| b.2.w).collect::<Vec<_>>());
                }
            }
        }
    }
    /// A long name on the outermost ring never goes past the edge of the window, whatever stands around the orbit.
    #[test]
    fn no_name_is_cut_at_the_edge_of_the_window() {
        let g = Gfx::new().unwrap();
        for (w, h) in [(308.0, 320.0), (388.0, 400.0), (668.0, 520.0), (632.0, 707.0), (832.0, 707.0)] {
            for ring in [Ring::Nothing, Ring::Gauges, Ring::Fullest, Ring::Actions] {
                for at in [NORMAL, SLOWED, PAUSED] {
                    let mut l = progs(5, NORMAL);
                    (l[1].ring, l[1].name) = (at, "Antimalware executable".into());
                    let mut s = Scene::default();
                    s.take(&g, Model { progs: l, outer: Outer { ring, ..Default::default() }, ..calm(0.2) }, R::new(SP4, 90.0, w, h));
                    for t in 0..360 {
                        s.turn_to(t as f32 / 360.0);
                        for b in s.bodies() {
                            assert!(b.2.x >= 0.0 && b.2.right() <= w + 2.0 * SP4, "{} is cut in {w}x{h}, {ring:?}: {:?}", b.0, b.2);
                            assert!(b.2.w >= 26.0, "{} in {w}x{h}, {ring:?}: {:?}", b.0, b.2);
                        }
                    }
                }
            }
        }
    }
    /// The number of the small ones is never wider than their dot: where the dot is too small it stands under it, whole.
    #[test]
    fn the_number_of_small_ones_has_room() {
        let g = Gfx::new().unwrap();
        for (w, h) in [(308.0, 320.0), (388.0, 400.0), (668.0, 520.0), (632.0, 745.0), (848.0, 745.0)] {
            for more in [2, 13, 376] {
                let mut l = progs(4, NORMAL);
                l.extend([NORMAL, SLOWED, PAUSED].map(|ring| Prog { key: format!("more-{ring}"), name: "small ones".into(), ring, more, ..Default::default() }));
                let mut s = Scene::default();
                s.take(&g, Model { progs: l, ..calm(0.2) }, R::new(16.0, 90.0, w, h));
                for b in s.bodies.iter().filter(|b| b.p.more > 0) {
                    let r = b.to_size * s.geo().u;
                    if s.tiny(b) {
                        assert_eq!(s.label(b), format!("+{more}"));
                        assert!(measure(&g, &s.label(b), XS, true).0 <= b.w - 4.0 + 0.5, "{w}x{h} {more}: {}", b.w);
                    } else {
                        assert!(measure(&g, &format!("+{more}"), number_size(more), true).0 <= 2.0 * r - 2.0, "{w}x{h} {more}: {r}");
                    }
                }
            }
        }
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
        assert!((slow - 10.0 * (CALM + (1.0 - CALM) * 0.2) / TURN_SECS).abs() < 0.001, "{slow}");
        let w = s.wait(1.0).unwrap();
        assert!(w > 0.05 && w < 0.5, "a calm PC without a compositor: a few steps a second, not {w}");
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
        assert!(w == s.wait(1.0) && w.is_none_or(|w| w > 0.1), "{w:?}, {:?}", s.wait(1.0));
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

}
