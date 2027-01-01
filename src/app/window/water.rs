//! The tile "Programs" as water, in two looks that share all of this: "Quiet water" and "Sea floor".
//!
//! A bubble is a program, as big as its CPU use over the last minute; how deep it is says whether it goes first, runs as it
//! likes, is lowered, slowed or paused (`Level`). The biggest of each depth are bubbles, every other process is a speck at its
//! depth. In "Sea floor" the first ones ride the waves, and the lowered and slowed ones hang on a line from an anchor. A
//! paused program is a dark stone at the bottom in both looks, with a pause mark, its name and the number of its processes.
//! Every bubble has its name clearly at it, shortened with three dots where all of it has no room; one with no room for that
//! either is shown as specks, but never the biggest of its depth.
//!
//! It stays calm: a program keeps its place from reading to reading and only makes room when it must. Everything goes by the
//! clock alone (`Way`: a soft way from any place and speed), so a new plan for Windows' compositor goes on exactly where the
//! last one was. The same parts (`Part`) are handed to the compositor or drawn by this program.
use super::blocks::{Block, Level, Prog};
use super::glide::{Layer, Track, TICK};
use super::ui::*;
use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;
use std::rc::Rc;

/// The parts of one reading are worked out for this long, seconds, and again when this much of it is left.
pub const PLAN: f64 = 12.0;
const REST: f64 = 2.5;
/// How fast things go to their places, and fade.
const GO: f32 = 5.0;
const FADE: f32 = 7.0;
/// One round of the bobbing, seconds.
const ROUND: f64 = 6.0;
/// The waves repeat after this many points; the front ones go this fast to the left, the ones behind to the right.
const LONG: f32 = 336.0;
const FRONT: f64 = 16.0;
const BEHIND: f64 = 9.0;
/// How far under the surface line the strip of the waves goes.
const UNDER: f32 = 10.0;
/// The most air bubbles.
const AIR: usize = 14;
/// Without a compositor this program draws the water itself, this many seconds apart: a step of it costs several times what
/// one of the orbit costs.
pub const STEP: f64 = 0.25;
/// How far a name is from every bubble that is not its own: it is seen whose it is.
const CLEAR: f32 = 7.0;
const NAME_H: f32 = 15.0;

fn mix(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}
fn soft(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}
/// A number from 0 to 1 that is always the same for the same thing.
fn chance(of: &str, i: u32) -> f32 {
    (number_of((of, i)) >> 40) as f32 / (1u64 << 24) as f32
}

/// A value on its way to `to`, from where it was at `t0` and as fast as it was then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Way {
    t0: f64,
    v: f32,
    s: f32,
    to: f32,
    w: f32,
}
impl Way {
    fn at_rest(v: f32, w: f32) -> Way {
        Way { t0: 0.0, v, s: 0.0, to: v, w }
    }
    fn at(&self, t: f64) -> f32 {
        if self.v == self.to && self.s == 0.0 {
            return self.to;
        }
        let dt = (t - self.t0).max(0.0) as f32;
        let d = self.v - self.to;
        self.to + (d + (self.s + self.w * d) * dt) * (-self.w * dt).exp()
    }
    fn speed(&self, t: f64) -> f32 {
        let dt = (t - self.t0).max(0.0) as f32;
        let d = self.v - self.to;
        (self.s - self.w * (self.s + self.w * d) * dt) * (-self.w * dt).exp()
    }
    /// It goes there from now on. `now`: it is there at once.
    fn go(&mut self, to: f32, t: f64, now: bool) {
        if now {
            *self = Way::at_rest(to, self.w);
        } else if to != self.to {
            *self = Way { t0: t, v: self.at(t), s: self.speed(t), to, w: self.w };
        }
    }
    fn left(&self, t: f64) -> f64 {
        if self.v == self.to && self.s == 0.0 { 0.0 } else { (self.t0 + 9.5 / self.w as f64 - t).max(0.0) }
    }
}

/// The water of a picture of this size.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct Sea {
    w: f32,
    h: f32,
    floor: bool,
    /// nothing moves
    still: bool,
    /// the surface, and the middle of each depth
    top: f32,
    deep: [f32; 5],
    /// how high the waves are
    swell: f32,
    /// how much larger than in the usual tile everything is
    big: f32,
    /// pixels per point
    k: f32,
}
/// Between the values for a height of 88, 140 and 196; above that they grow with it.
fn by_height(h: f32, v: [f32; 3]) -> f32 {
    if h >= 196.0 { v[2] * h / 196.0 } else if h >= 140.0 { mix(v[1], v[2], (h - 140.0) / 56.0) } else { mix(v[0], v[1], ((h - 88.0) / 52.0).max(-0.8)) }
}
impl Sea {
    fn of(w: f32, h: f32, floor: bool, still: bool, k: f32) -> Sea {
        let f = |v: [[f32; 3]; 5]| v.map(|v| by_height(h, v));
        let deep = if floor { f([[23.0, 41.0, 46.0], [46.0, 67.0, 88.0], [62.0, 98.0, 138.0], [66.0, 103.0, 146.0], [78.0, 127.0, 178.0]]) } else { f([[12.0, 16.0, 21.0], [44.0, 66.0, 80.0], [64.0, 97.0, 124.0], [74.0, 115.0, 153.0], [83.0, 131.0, 181.0]]) };
        Sea { w, h, floor, still, top: by_height(h, [23.0, 41.0, 46.0]), deep, swell: by_height(h.min(196.0), [0.5, 0.75, 1.0]) * if floor { 1.25 } else { 0.9 }, big: (h / 196.0).min(w / 380.0).clamp(1.0, 2.2), k }
    }
    /// No names under the bubbles and no words at the side: there is no room for them.
    fn low(&self) -> bool {
        self.h < 110.0
    }
    fn small(&self) -> bool {
        self.h < 170.0
    }
    /// Kept free at the right, for the words of the depths.
    fn side(&self) -> f32 {
        if self.floor || self.low() { 4.0 } else { 56.0 }
    }
    /// The biggest bubble's size for a part of the whole CPU.
    fn size(&self, load: f32) -> f32 {
        let (most, from, by) = if self.low() { (19.0, 1.6, 7.0) } else if self.small() { (25.0, 1.6, 14.0) } else { (33.0, 2.0, 12.0) };
        ((from + (load * 100.0 + 0.02).sqrt() * by) * self.big).min(most * self.big)
    }
    /// How many programs of a level are bubbles.
    fn most(&self, l: Level) -> usize {
        let n = match (self.floor, self.small(), l) {
            // (as many stones as lie beside each other)
            (_, _, Level::Paused) => return ((self.w / 40.0).round() as usize).max(6),
            (true, _, Level::First) => 4,
            (true, _, Level::Normal) => 7,
            (true, _, Level::Lowered) => 5,
            (true, _, Level::Slowed) => 2,
            (_, _, Level::First) => 3,
            (_, true, Level::Normal) => 4,
            (_, false, Level::Normal) => 5,
            (_, _, Level::Lowered) => 3,
            (_, _, Level::Slowed) => 2,
        };
        let room = (self.w * self.h / (380.0 * 196.0)).clamp(1.0, 2.5).sqrt();
        (n as f32 * room).round() as usize
    }
    /// The front waves over the surface line at `x`, the drawing of them moved by `on`.
    fn shape(&self, x: f32) -> f32 {
        let (a, b) = (std::f32::consts::TAU * x / 168.0, std::f32::consts::TAU * x / 67.2);
        self.swell * (1.7 * a.sin() + 0.9 * b.sin())
    }
    fn wave(&self, x: f32, t: f64) -> f32 {
        self.shape(x + if self.still { 0.0 } else { (FRONT * t).rem_euclid(LONG as f64) as f32 })
    }
    /// The highest a wave gets.
    fn crest(&self) -> f32 {
        2.6 * self.swell
    }
    /// The sand's edge.
    fn sand(&self, x: f32) -> f32 {
        let k = if self.small() { 0.75 } else { 1.0 };
        self.deep[4] + k * (3.0 * (x / 38.0).sin() + 1.5 * (x / 15.0).sin())
    }
    /// Where the middle of a stone is: it stands in the sand with its foot, or on the bottom of the picture.
    fn stands(&self, x: f32, r: f32) -> f32 {
        if self.floor { self.sand(x) - 0.8 * r } else { self.h - 3.0 - r }
    }
    /// Where the strip of the waves ends and the still water under it begins: on a whole pixel.
    fn seam(&self) -> f32 {
        ((self.top + UNDER) * self.k).round() / self.k
    }
}

/// How something moves about its place.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ride {
    Bob,
    Wave,
    Hang,
    Lie,
}
/// Where the name of a bubble is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Side {
    In,
    Under,
    Right,
    Above,
}
#[derive(Clone, PartialEq, Debug)]
struct Name {
    text: String,
    side: Side,
    w: f32,
}
/// A program (its processes of one level) as a bubble.
#[derive(Clone, Debug)]
struct Thing {
    /// the program and its level, `hit` and `place` go by it
    id: String,
    prog: String,
    level: Level,
    job: bool,
    load: f32,
    x: Way,
    y: Way,
    r: Way,
    a: Way,
    /// how big its use would make it when it got its place: there may have been less room
    due: f32,
    /// how far it bobs
    amp: Way,
    ph: f32,
    twice: bool,
    /// what it was before, and since when it is something else
    was: Option<(Level, f32)>,
    since: f64,
    name: Option<Name>,
    name_a: Way,
    old_name: Option<(Name, Way)>,
    /// since when its line stands, and the line it had
    line: f64,
    old_line: Option<(f32, f32, f64)>,
}
/// A process that is no bubble.
#[derive(Clone, Debug)]
struct Speck {
    /// its own number: one that fades and the one that comes for the same process are two
    n: u64,
    key: String,
    level: Level,
    job: bool,
    x: Way,
    y: Way,
    a: Way,
    group: u8,
}

/// Where a part is: its picture's (0, 0), its angle, its size and how much of it is there.
#[derive(Clone, Copy)]
struct Spot {
    x: f32,
    y: f32,
    turn: f32,
    size: f32,
    a: f32,
}
impl Spot {
    fn at(x: f32, y: f32, a: f32) -> Spot {
        Spot { x, y, turn: 0.0, size: 1.0, a }
    }
}
type Draws = Rc<dyn Fn(&Canvas)>;
/// One picture of the water with its way. `area`: its box around (0, 0).
struct Part {
    key: String,
    of: u64,
    area: R,
    draw: Draws,
    way: Box<dyn Fn(f64) -> Spot>,
    /// it is only seen inside the picture of the tile
    clip: bool,
}

/// What the pointer or the keyboard is on.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Marks {
    pub on: Option<String>,
    /// the keyboard is on the background jobs
    pub jobs: bool,
}

#[derive(Default)]
pub struct Water {
    sea: Sea,
    /// its corner on the page, on a whole pixel
    at: (f32, f32),
    things: Vec<Thing>,
    specks: Vec<Speck>,
    /// how many specks there have been
    dots: u64,
    begun: bool,
    /// the biggest of each level, and since when it is that
    lead: [Option<(String, f64)>; 5],
    /// how wide each name is
    wide: std::cell::RefCell<HashMap<String, f32>>,
    /// the time the last plan was made for
    planned: std::cell::Cell<Option<f64>>,
}

/// One program at one level, as the reading has it.
struct Want<'a> {
    p: &'a Prog,
    level: Level,
    load: f32,
    blocks: Vec<&'a Block>,
}
pub fn id_of(prog: &str, l: Level) -> String {
    format!("{prog}#{}", l as usize)
}

/// What of its name is written at a bubble that looks for a place: all of it, not more than so wide, or nothing.
#[derive(Clone, Copy, PartialEq)]
enum How {
    Full,
    Short(f32),
    /// the least that says who it is
    Least,
    Bare,
}
/// Where one that looks for a place would like to be: where it was, or as the so many'th of its level, or at this x.
#[derive(Clone, Copy)]
struct Wish {
    from: Option<(f32, f32)>,
    spread: usize,
    like: Option<f32>,
}
/// The place of a bubble, its size and its name, and all that it takes there.
#[derive(Clone, Debug)]
struct Place {
    x: f32,
    y: f32,
    r: f32,
    name: Option<Name>,
    room: Room,
}
/// The end of a shortened name.
const DOTS: &str = "...";
/// One that is the biggest of its level this long, seconds, is a bubble, however little bigger it is.
const LEADS: f64 = 5.0;

/// What a bubble takes: its circle and the box of its name, both with what they move, and the line it hangs on.
#[derive(Clone, Copy, Debug)]
struct Room {
    x: f32,
    y: f32,
    r: f32,
    name: Option<R>,
    line: Option<R>,
    /// all of that: left, top, right, bottom
    ends: [f32; 4],
}
impl Room {
    fn meets(&self, o: &Room) -> bool {
        // (most are far from each other: that is seen at once)
        let (a, b, far) = (&self.ends, &o.ends, CLEAR + 0.01);
        if a[2] + far < b[0] || b[2] + far < a[0] || a[3] + far < b[1] || b[3] + far < a[1] {
            return false;
        }
        let to = |c: &Room, b: &R, gap: f32| {
            let (dx, dy) = (c.x - within(c.x, b.x, b.right()), c.y - within(c.y, b.y, b.bottom()));
            dx.hypot(dy) < c.r + gap
        };
        let near = |c: &Room, b: &R| to(c, b, CLEAR);
        // the line of one that hangs goes through nobody
        let cuts = |a: &Room, b: &Room| a.line.is_some_and(|l| to(b, &l, 2.0) || b.name.is_some_and(|n| n.grown(2.0).meets(&l)));
        cuts(self, o) || cuts(o, self) || (self.x - o.x).hypot(self.y - o.y) < self.r + o.r + 1.5 || o.name.is_some_and(|b| near(self, &b)) || self.name.is_some_and(|b| near(o, &b)) || matches!((self.name, o.name), (Some(a), Some(b)) if R::new(a.x - 7.0, a.y - 5.0, a.w + 14.0, a.h + 10.0).meets(&b))
    }
}
impl Room {
    /// Where this one, worked out for x = 0, cannot be in its row because of `o`: from, to. `play`: how much higher and lower it
    /// can come to be. (The same as `meets`, a hair wider.)
    fn bars(&self, o: &Room, play: (f32, f32), s: &Sea, out: &mut Vec<(f32, f32)>) {
        let far = CLEAR + 0.01;
        let foot = if self.line.is_some() { s.deep[4] + 4.5 } else { self.ends[3] + play.1 };
        if self.ends[1] + play.0 - far > o.ends[3] || foot + far < o.ends[1] {
            return;
        }
        let mut bar = |from: f32, to: f32| out.push((from - 0.01, to + 0.01));
        // half of what a circle of this size takes at this distance over or under something
        let half = |r: f32, up: f32| (up < r).then(|| (r * r - up * up).sqrt());
        // from the top and the bottom of this one to those of the other
        let gap = |a: f32, b: f32, c: f32, d: f32| (c - b - play.1).max(a + play.0 - d).max(0.0);
        let (mut circle, r) = (|r: f32, x0: f32, x1: f32, up: f32| half(r, up).into_iter().for_each(|h| bar(x0 - h, x1 + h)), self.r);
        circle(r + o.r + 1.5, o.x, o.x, gap(self.y, self.y, o.y, o.y));
        if let Some(b) = &o.name {
            circle(r + CLEAR, b.x, b.right(), gap(self.y, self.y, b.y, b.bottom()));
        }
        if let Some(b) = &o.line {
            circle(r + 2.0, b.x, b.right(), gap(self.y, self.y, b.y, b.bottom()));
        }
        if let Some(a) = &self.name {
            circle(o.r + CLEAR, o.x - a.right(), o.x - a.x, gap(a.y, a.bottom(), o.y, o.y));
        }
        if let Some(a) = &self.line {
            circle(o.r + 2.0, o.x - a.right(), o.x - a.x, gap(a.y, foot, o.y, o.y));
        }
        let mut boxes = |a: R, to: f32, b: &R, wide: f32, high: f32| {
            if gap(a.y, to, b.y, b.bottom()) <= high {
                bar(b.x - a.right() - wide, b.right() - a.x + wide);
            }
        };
        if let (Some(a), Some(b)) = (self.name, &o.name) {
            boxes(a, a.bottom(), b, 7.0, 5.0);
        }
        if let (Some(a), Some(b)) = (self.name, &o.line) {
            boxes(a, a.bottom(), b, 2.0, 2.0);
        }
        if let (Some(a), Some(b)) = (self.line, &o.name) {
            boxes(a, foot, b, 2.0, 2.0);
        }
    }
}
/// The width of a line of text inside a circle of this size.
fn chord(r: f32) -> f32 {
    2.0 * (r * r - 42.0).max(0.0).sqrt()
}

impl Thing {
    fn ride(l: Level, floor: bool) -> Ride {
        match l {
            _ if !floor => Ride::Bob,
            Level::First => Ride::Wave,
            Level::Normal => Ride::Bob,
            Level::Lowered | Level::Slowed => Ride::Hang,
            Level::Paused => Ride::Lie,
        }
    }
    /// How far it moves about its place at the most.
    fn reach(l: Level, amp: f32, s: &Sea) -> f32 {
        match Thing::ride(l, s.floor) {
            Ride::Bob => amp,
            Ride::Wave => s.crest(),
            Ride::Hang => 1.6,
            Ride::Lie => 0.0,
        }
    }
    fn riding(&self, ride: Ride, t: f64, s: &Sea) -> (f32, f32) {
        let (x, y) = (self.x.at(t), self.y.at(t));
        if s.still {
            return (x, if ride == Ride::Wave { y + s.wave(x, 0.0) } else { y });
        }
        let o = |m: f64| ((t / ROUND * TAU * m).rem_euclid(TAU) as f32 + self.ph).sin();
        match ride {
            Ride::Bob => {
                let a = self.amp.at(t);
                (x + a * 0.5 * (((t / ROUND * TAU).rem_euclid(TAU)) as f32 + 2.0 * self.ph).sin(), y + a * o(if self.twice { 2.0 } else { 1.0 }))
            }
            Ride::Wave => (x, y + s.wave(x, t)),
            Ride::Hang => {
                let (len, turn) = ((s.sand(x) - y).max(1.0), self.lean(t, s).to_radians());
                (x + len * turn.sin(), s.sand(x) - len * turn.cos())
            }
            Ride::Lie => (x, y),
        }
    }
    /// How far its line leans, degrees.
    fn lean(&self, t: f64, s: &Sea) -> f32 {
        if s.still {
            return 0.0;
        }
        let len = (s.sand(self.x.to) - self.y.to).max(12.0);
        ((1.6 / len) * ((t / ROUND * TAU).rem_euclid(TAU) as f32 + self.ph).sin()).to_degrees()
    }
    /// Its middle at a time.
    fn spot(&self, t: f64, s: &Sea) -> (f32, f32) {
        let now = self.riding(Thing::ride(self.level, s.floor), t, s);
        let k = soft(((t - self.since) / 0.9) as f32);
        match self.was {
            Some((l, _)) if k < 1.0 && Thing::ride(l, s.floor) != Thing::ride(self.level, s.floor) => {
                let old = self.riding(Thing::ride(l, s.floor), t, s);
                (mix(old.0, now.0, k), mix(old.1, now.1, k))
            }
            _ => now,
        }
    }
    /// The box of a name beside a bubble at (x, y).
    fn name_box(n: &Name, x: f32, y: f32, r: f32) -> R {
        match n.side {
            Side::In => R::new(x - n.w / 2.0, y - NAME_H / 2.0, n.w, NAME_H),
            Side::Under => R::new(x - n.w / 2.0, y + r + 2.0, n.w, NAME_H),
            Side::Right => R::new(x + r + 4.0, y - NAME_H / 2.0, n.w, NAME_H),
            Side::Above => R::new(x - n.w / 2.0, y - r - 3.0 - NAME_H, n.w, NAME_H),
        }
    }
    /// What it takes at (x, y): the place of its name is beyond all that it moves.
    fn room(l: Level, x: f32, y: f32, r: f32, amp: f32, name: Option<&Name>, s: &Sea) -> Room {
        let reach = Thing::reach(l, amp, s);
        let line = (Thing::ride(l, s.floor) == Ride::Hang).then(|| R::new(x - 1.0, y, 2.0, (s.sand(x) - y).max(0.0)));
        let (r, name) = (r + reach, name.filter(|n| n.side != Side::In).map(|n| Thing::name_box(n, x, y, r + reach)));
        let mut ends = [x - r, y - r, x + r, y + r];
        for b in name.iter().chain(&line) {
            ends = [ends[0].min(b.x), ends[1].min(b.y), ends[2].max(b.right()), ends[3].max(b.bottom())];
        }
        Room { x, y, r, name, line, ends }
    }
    fn left(&self, t: f64) -> f64 {
        let mut l = [&self.x, &self.y, &self.r, &self.a, &self.amp, &self.name_a].map(|w| w.left(t)).into_iter().fold(0.0, f64::max);
        if let Some((_, w)) = &self.old_name {
            l = l.max(w.left(t));
        }
        if self.was.is_some() {
            l = l.max(self.since + 1.0 - t);
        }
        l.max(self.line + 1.6 - t)
    }
}

impl Water {
    /// It is worked out for this scale, and for things that move or stand.
    pub fn is_for(&self, k: f32, still: bool) -> bool {
        self.sea.k == k && self.sea.still == still
    }
    /// The same picture at another place of the page: on whole pixels.
    pub fn put(&mut self, r: R, k: f32) {
        let k = if k > 0.0 { k } else { 1.0 };
        self.at = ((r.x * k).round() / k, (r.y * k).round() / k);
    }
    /// The new reading is in: `progs` in their order, each load the average of the last minute.
    #[allow(clippy::too_many_arguments)]
    pub fn take(&mut self, g: &Gfx, progs: &[Prog], r: R, k: f32, t: f64, floor: bool, still: bool) {
        let k = if k > 0.0 { k } else { 1.0 };
        let sea = Sea::of(r.w, r.h, floor, still, k);
        let was = std::mem::replace(&mut self.sea, sea);
        self.put(r, k);
        self.planned.set(None);
        if !self.begun || was.floor != floor {
            self.things.clear();
            self.specks.clear();
            self.begun = false;
        }
        // (the specks of what is paused, as they were)
        let lay: HashSet<String> = self.specks.iter().filter(|x| x.a.to > 0.0 && x.level == Level::Paused).map(|x| x.key.clone()).collect();
        // another size of the tile: everything is where it was, seen from its corner, and at once
        let now = !self.begun || still || (was.w, was.h) != (sea.w, sea.h);
        if self.begun && (was.w, was.h) != (sea.w, sea.h) {
            let (fx, fy) = ((sea.w - sea.side()) / (was.w - was.side()).max(1.0), sea.h / was.h.max(1.0));
            for x in &mut self.things {
                (x.x, x.y) = (Way::at_rest(x.x.to * fx, GO), Way::at_rest(x.y.to * fy, GO));
            }
            self.specks.clear();
        }
        self.things.retain(|x| !still && (x.a.to > 0.0 || x.a.left(t) > 0.0) || still && x.a.to > 0.0);
        self.specks.retain(|x| !still && (x.a.to > 0.0 || x.a.left(t) > 0.0) || still && x.a.to > 0.0);

        let mut all: Vec<Want> = Vec::new();
        for p in progs {
            let mut by: [Vec<&Block>; 5] = Default::default();
            p.blocks.iter().for_each(|b| by[b.level() as usize].push(b));
            all.extend(by.into_iter().zip(Level::ALL).filter(|x| !x.0.is_empty()).map(|(blocks, level)| Want { p, level, load: blocks.iter().map(|b| b.load).sum(), blocks }));
        }
        // the biggest of each level; the first one of a level that is a bubble already gives its place only to one that
        // has been the biggest of all for a few readings. A level without a bubble gets its biggest at once, and one that was
        // paused just now is a stone at once if it is the biggest of these: somebody waits to see that
        let there: HashSet<String> = self.things.iter().filter(|x| x.a.to > 0.0).map(|x| x.id.clone()).collect();
        let paused_now = |w: &Want| w.level == Level::Paused && !w.blocks.iter().any(|b| lay.contains(&b.key));
        let (mut chosen, mut best): (Vec<usize>, Vec<usize>) = Default::default();
        for l in Level::ALL {
            let is = |i: usize| there.contains(&id_of(&all[i].p.key, l));
            let mut v: Vec<usize> = all.iter().enumerate().filter(|(_, w)| w.level == l && (l != Level::Normal || w.load > 0.00005)).map(|x| x.0).collect();
            let by = |v: &mut Vec<usize>, f: &dyn Fn(usize) -> f32| v.sort_by(|a, b| f(*b).total_cmp(&f(*a)).then(all[*a].p.key.cmp(&all[*b].p.key)));
            by(&mut v, &|i| all[i].load);
            let Some(top) = v.first().copied() else {
                self.lead[l as usize] = None;
                continue;
            };
            let lead = &mut self.lead[l as usize];
            if lead.as_ref().is_none_or(|x| x.0 != all[top].p.key || t < x.1) {
                *lead = Some((all[top].p.key.clone(), t));
            }
            let long = lead.as_ref().is_some_and(|x| t - x.1 >= LEADS);
            let first = if long || is(top) || paused_now(&all[top]) { top } else { v.iter().copied().find(|i| is(*i)).unwrap_or(top) };
            by(&mut v, &|i| if i == first { f32::MAX } else { (all[i].load + 1e-5) * if is(i) { 1.6 } else { 1.0 } });
            best.push(first);
            chosen.extend(v.into_iter().take(sea.most(l)));
        }
        self.bubbles(g, &all, &mut chosen, &best, t, now);
        let bubbles: HashSet<usize> = chosen.into_iter().collect();
        self.dust(all.iter().enumerate().filter(|(i, _)| !bubbles.contains(i)).flat_map(|(_, w)| w.blocks.iter().map(|b| (*b, w.p, w.level))).collect(), t, now);
        self.begun = true;
    }

    /// The bubbles: who stays, who changes its depth, who is new and who goes. Whoever finds no room leaves `chosen`, but never
    /// one of `best`, the biggest of each level: their places are reserved before anybody else gets one.
    fn bubbles(&mut self, g: &Gfx, all: &[Want], chosen: &mut Vec<usize>, best: &[usize], t: f64, now: bool) {
        let ids: HashSet<String> = chosen.iter().map(|i| id_of(&all[*i].p.key, all[*i].level)).collect();
        // a program that is seen at another depth now is the same bubble, on its way there
        let mut new: Vec<usize> = Vec::new();
        let mut mine: HashMap<usize, usize> = HashMap::new();
        for i in chosen.iter() {
            let id = id_of(&all[*i].p.key, all[*i].level);
            match self.things.iter().position(|x| x.id == id) {
                Some(j) => drop(mine.insert(j, *i)),
                None => new.push(*i),
            }
        }
        new.retain(|i| {
            let from = self.things.iter().enumerate().position(|(j, x)| x.prog == all[*i].p.key && x.a.to > 0.0 && !ids.contains(&x.id) && !mine.contains_key(&j));
            from.is_none_or(|j| {
                mine.insert(j, *i);
                false
            })
        });
        for (j, x) in self.things.iter_mut().enumerate() {
            if !mine.contains_key(&j) {
                x.a.go(0.0, t, now);
            }
        }
        // the biggest of each level and every stone first: the others make room for them
        let rank = |i: usize| match (best.contains(&i), all[i].level == Level::Paused) {
            (true, true) => 0,
            (true, false) => 1,
            (false, true) => 2,
            _ => 3,
        };
        let mut order: Vec<(Option<usize>, usize)> = mine.into_iter().map(|(j, i)| (Some(j), i)).collect();
        order.sort_by(|a, b| all[b.1].load.total_cmp(&all[a.1].load).then(a.0.cmp(&b.0)));
        order.extend(new.iter().map(|i| (None, *i)));
        // (then the second of each level, the third of each: where there is little room every level has some)
        let nth = |i: usize| chosen.iter().filter(|o| all[**o].level == all[i].level).position(|o| *o == i).unwrap_or(0);
        order.sort_by_key(|x| (rank(x.1), if rank(x.1) == 3 { nth(x.1) } else { 0 }));
        let mut taken: Vec<Room> = Vec::new();
        let mut out: Vec<usize> = Vec::new();
        let (big, order): (Vec<_>, Vec<_>) = order.into_iter().partition(|x| rank(x.1) < 2);
        for ((j, i), p) in big.iter().zip(self.reserve(g, &big, all)) {
            match p {
                Some(p) => {
                    taken.push(p.room);
                    self.settle(*j, &all[*i], p, t, now);
                }
                None => {
                    j.iter().for_each(|j| self.things[*j].a.go(0.0, t, now));
                    out.push(*i);
                }
            }
        }
        let (stones, order): (Vec<_>, Vec<_>) = order.into_iter().partition(|x| rank(x.1) == 2);
        for (j, i) in stones {
            if !j.is_some_and(|j| self.stays(g, j, &all[i], &mut taken, t, now)) && !self.finds(g, j, i, all, chosen, &mut taken, t, now) {
                out.push(i);
            }
        }
        // of the others whoever can stay where it is stays; then the rest look for a place
        let wait: Vec<_> = order.into_iter().filter(|(j, i)| !j.is_some_and(|j| self.stays(g, j, &all[*i], &mut taken, t, now))).collect();
        for (j, i) in wait {
            if !self.finds(g, j, i, all, chosen, &mut taken, t, now) {
                out.push(i);
            }
        }
        chosen.retain(|i| !out.contains(i));
        if self.sea.still {
            self.things.retain(|x| x.a.to > 0.0);
        }
    }
    /// The places of the biggest of each level, which are always there. Each first gets the least there is of it: a bubble, or a
    /// stone, with the first letters of its name, and these are fitted together before one of them gets more. Then one after the
    /// other gets as much of its size and of its name as the places of the others leave.
    fn reserve(&self, g: &Gfx, big: &[(Option<usize>, usize)], all: &[Want]) -> Vec<Option<Place>> {
        let n = big.len();
        let amp = |k: usize| big[k].0.map_or_else(|| self.amp(&all[big[k].1]), |j| self.bobs(&self.things[j], &all[big[k].1]));
        let size = |k: usize| big[k].0.map_or_else(|| self.first_size(&all[big[k].1]), |j| self.radius(&self.things[j], &all[big[k].1]));
        let from = |k: usize| big[k].0.map(|j| (self.things[j].x.to, self.things[j].y.to));
        let mut at: Vec<Option<Place>> = vec![None; n];
        let others = |at: &[Option<Place>], k: usize| at.iter().enumerate().filter(|x| x.0 != k).filter_map(|x| x.1.as_ref()).map(|p| p.room).collect::<Vec<Room>>();
        // whoever can stay as it is does
        for k in 0..n {
            at[k] = big[k].0.and_then(|j| self.stay(g, j, &all[big[k].1], &others(&at, k)));
        }
        let mut stays: Vec<bool> = at.iter().map(Option::is_some).collect();
        if stays.iter().all(|s| *s) {
            return at;
        }
        // the least of each of the rest beside those
        let least = |k: usize, size: f32, like: Option<f32>, at: &[Option<Place>]| {
            let w = &all[big[k].1];
            self.search(g, w, &[(size, if self.sea.low() { How::Bare } else { How::Least })], amp(k), Wish { from: from(k), spread: 0, like }, &others(at, k), &[])
        };
        for k in 0..n {
            if at[k].is_none() {
                at[k] = self.sizes(&all[big[k].1], size(k), 6).into_iter().find_map(|r| least(k, r, None, &at));
            }
        }
        // that is not enough room: the least of all of them, packed from the left, each as far left as it can be. So they take
        // no more than all of them in a row, and much less where they are at other depths
        for step in 0..12 {
            if at.iter().all(Option::is_some) {
                break;
            }
            let mut all_of: Vec<usize> = (0..n).collect();
            all_of.sort_by_key(|k| all[big[*k].1].level);
            (at, stays) = (vec![None; n], vec![false; n]);
            for k in all_of {
                let r = self.sizes(&all[big[k].1], size(k), 12);
                at[k] = least(k, r[step.min(r.len() - 1)], Some(0.0), &at);
            }
        }
        // now each gets what is left
        for k in (0..n).filter(|k| !stays[*k]) {
            let w = &all[big[k].1];
            let living: Vec<Room> = self.things.iter().enumerate().filter(|(j, o)| o.a.to > 0.0 && !big.iter().any(|b| b.0 == Some(*j))).map(|(_, o)| self.room_of(o)).collect();
            let more = self.search(g, w, &self.ways(g, w, size(k), true), amp(k), Wish { from: from(k), spread: 0, like: None }, &others(&at, k), &living);
            at[k] = more.or(at[k].take());
        }
        at
    }
    /// What one that is there takes.
    fn room_of(&self, o: &Thing) -> Room {
        Thing::room(o.level, o.x.to, o.y.to, o.r.to, o.amp.to, o.name.as_ref(), &self.sea)
    }
    /// It stays where it is, if nobody is in its way.
    fn stays(&mut self, g: &Gfx, j: usize, w: &Want, taken: &mut Vec<Room>, t: f64, now: bool) -> bool {
        let Some(p) = self.stay(g, j, w, taken) else { return false };
        taken.push(p.room);
        self.set(j, w, p, t, now);
        true
    }
    fn stay(&self, g: &Gfx, j: usize, w: &Want, taken: &[Room]) -> Option<Place> {
        let x = &self.things[j];
        if x.level != w.level {
            return None;
        }
        let r = self.radius(x, w);
        // (one that would grow over its neighbour stays as big as it is: neither of them has to go. One that uses much more
        // than when it got its place looks for another one)
        let little = r > x.r.to && r < 1.3 * x.due;
        if little {
            let y = self.height(w.level, x.x.to, x.y.to, r);
            let mine = Thing::room(x.level, x.x.to, y, r, self.bobs(x, w), x.name.as_ref(), &self.sea);
            if self.things.iter().enumerate().any(|(n, o)| n != j && o.a.to > 0.0 && self.room_of(o).meets(&mine)) {
                return self.keep(g, x, w, x.r.to, taken);
            }
        }
        self.keep(g, x, w, r, taken).or_else(|| if little { self.keep(g, x, w, x.r.to, taken) } else { None })
    }
    /// It looks for a place. False: there is none.
    #[allow(clippy::too_many_arguments)]
    fn finds(&mut self, g: &Gfx, j: Option<usize>, i: usize, all: &[Want], chosen: &[usize], taken: &mut Vec<Room>, t: f64, now: bool) -> bool {
        let w = &all[i];
        let r = j.map_or_else(|| self.first_size(w), |j| self.radius(&self.things[j], w));
        let amp = j.map_or_else(|| self.amp(w), |j| self.bobs(&self.things[j], w));
        let from = j.map(|j| (self.things[j].x.to, self.things[j].y.to));
        // (the first ones of a new picture spread over its width)
        let spread = (0..chosen.len()).filter(|n| all[chosen[*n]].level == w.level).position(|n| chosen[n] == i).unwrap_or(0);
        // (better a place where nobody has to go)
        let others: Vec<Room> = self.things.iter().enumerate().filter(|(n, o)| Some(*n) != j && o.a.to > 0.0).map(|(_, o)| self.room_of(o)).collect();
        match self.search(g, w, &self.ways(g, w, r, false), amp, Wish { from, spread, like: None }, taken, &others) {
            Some(p) => {
                taken.push(p.room);
                self.settle(j, w, p, t, now);
                true
            }
            None => {
                if let Some(j) = j {
                    self.things[j].a.go(0.0, t, now);
                }
                false
            }
        }
    }
    /// It gets this place, and is a bubble from now on if it was none.
    fn settle(&mut self, j: Option<usize>, w: &Want, p: Place, t: f64, now: bool) {
        let j = j.unwrap_or_else(|| {
            self.things.push(self.born(w, p.x, p.y, p.r));
            self.things.len() - 1
        });
        // (one that stays keeps the size it was meant to have when it came there)
        if self.things[j].x.to != p.x || self.things[j].a.to == 0.0 {
            self.things[j].due = self.first_size(w);
        }
        self.set(j, w, p, t, now);
    }
    fn first_size(&self, w: &Want) -> f32 {
        let s = &self.sea;
        let r = (s.size(w.load) * 2.0).round() / 2.0;
        // (a stone has its use from before, or none: never too small for its mark)
        if w.level == Level::Paused { within(r, 8.5 * s.big, 0.13 * s.h) } else { r }
    }
    /// Its size, the one it has as long as the new one is nearly the same.
    fn radius(&self, x: &Thing, w: &Want) -> f32 {
        let r = self.first_size(w);
        if (r - x.r.to).abs() < 0.04 * x.r.to + 0.6 { x.r.to } else { r }
    }
    /// The biggest it can be at its depth.
    fn cap(&self, l: Level, side: Option<Side>, r: f32) -> f32 {
        let s = &self.sea;
        let c = s.crest();
        match (s.floor, l, side) {
            (true, Level::First, Some(Side::Above)) => r.min((s.top - c - NAME_H - 4.0) / 1.45),
            (true, Level::First, _) => r.min((s.top - c - 2.0) / 1.45),
            (false, Level::First, Some(Side::Under)) => r.min((s.top - c - NAME_H - 6.0) / 2.0),
            (false, Level::First, _) => r.min((s.top - c - 5.0) / 2.0),
            _ => r,
        }
    }
    /// Where the middle of a bubble of this level can be: the least and the most.
    fn band(&self, l: Level, r: f32, amp: f32, side: Option<Side>) -> (f32, f32) {
        let s = &self.sea;
        let c = s.crest();
        let (above, under) = (if side == Some(Side::Above) { NAME_H + 3.0 } else { 0.0 }, if side == Some(Side::Under) { NAME_H + 2.0 } else { 0.0 });
        let least = s.top + c + 3.0 + r + amp + above;
        let bottom = if s.floor { s.deep[4] - 4.0 } else { s.h - 2.0 } - r - amp - under;
        let half = |a: usize, b: usize| (s.deep[a] + s.deep[b]) / 2.0;
        match (s.floor, l) {
            (true, Level::First) => (s.top - 0.45 * r, s.top - 0.45 * r),
            (_, Level::Paused) => (s.stands(0.0, r), s.stands(0.0, r)),
            (true, Level::Normal) => (least, bottom.min(half(1, 2).max(least))),
            (true, _) => (least.max(half(1, 2) - 2.0), (s.deep[4] - 9.0 - r - amp).min(s.deep[l as usize] + 6.0)),
            (false, Level::First) => (r + amp + 1.0, s.top - c - 2.0 - r - amp - under),
            (false, Level::Normal) => (least, bottom.min(half(1, 2).max(least))),
            (false, Level::Lowered) => (least.max(half(1, 2)), bottom.min(half(2, 3))),
            (false, Level::Slowed) => (least.max(half(2, 3)), bottom.min(half(3, 4))),
        }
    }
    fn amp(&self, w: &Want) -> f32 {
        let a = 0.7 + 1.7 * (w.load / 0.2).sqrt().min(1.0);
        let a = match w.level {
            Level::Paused => 0.0,
            Level::Slowed => 0.4,
            _ => a,
        };
        // (in steps, so it stays the same while the use is about the same)
        (a * if self.sea.small() { 0.75 } else { 1.0 } * 5.0).round() / 5.0
    }
    /// How far it bobs, as before as long as that is nearly the same.
    fn bobs(&self, x: &Thing, w: &Want) -> f32 {
        let a = self.amp(w);
        if x.level == w.level && (a - x.amp.to).abs() < 0.5 { x.amp.to } else { a }
    }
    /// The name of a bubble, at the first of these places it may have.
    fn sides(&self, l: Level) -> &'static [Side] {
        let s = &self.sea;
        match (s.floor, l) {
            // (in the middle of a stone is its mark)
            (_, Level::Paused) if s.low() => &[],
            (true, Level::Paused) => &[Side::Above, Side::Right],
            (false, Level::Paused) => &[Side::Right, Side::Above],
            _ if s.low() => &[Side::In],
            (true, Level::First) => &[Side::In, Side::Above],
            (true, Level::Normal) => &[Side::In, Side::Under, Side::Above],
            (true, _) => &[Side::In, Side::Above],
            (false, Level::First) => &[Side::In, Side::Right, Side::Under],
            // (never beside it: there it would be between two)
            (false, _) => &[Side::In, Side::Under, Side::Above],
        }
    }
    /// What is written at it: its name, at a stone with the number of its processes.
    fn title(w: &Want) -> String {
        w.p.name.clone() + &Water::number(w)
    }
    fn number(w: &Want) -> String {
        if w.level == Level::Paused && w.blocks.len() > 1 { format!(" {}", w.blocks.len()) } else { String::new() }
    }
    /// The most a name takes: a longer one would leave the biggest of the other depths no room.
    fn widest(&self) -> f32 {
        (0.45 * (self.sea.w - self.sea.side())).max(130.0)
    }
    /// The ways to shorten that, each with its width, from the shortest on: three or more letters, three dots, and the
    /// number.
    fn cuts(&self, g: &Gfx, w: &Want) -> Vec<(String, f32)> {
        let (full, tail) = (self.width(g, &Water::title(w)), Water::number(w));
        let ends = w.p.name.char_indices().map(|(i, c)| i + c.len_utf8());
        ends.take(40).skip(2).map(|i| format!("{}{DOTS}{tail}", w.p.name[..i].trim_end())).map(|t| (self.width(g, &t), t)).take_while(|x| x.0 < full).map(|(w, t)| (t, w)).collect()
    }
    /// Its name fits there. `spare`: more room than needed, for one that is not there yet.
    fn fits(side: Side, w: f32, r: f32, l: Level, floor: bool, spare: f32) -> bool {
        // (in the waves the lower part of a bubble is under water: the name stays over that)
        side != Side::In || chord(r) >= w + spare && !(floor && l == Level::First && r < 17.0)
    }
    fn width(&self, g: &Gfx, t: &str) -> f32 {
        if let Some(w) = self.wide.borrow().get(t) {
            return *w;
        }
        let w = measure(g, t, XS, true).0.ceil();
        let mut all = self.wide.borrow_mut();
        if all.len() > 8000 {
            all.clear();
        }
        all.insert(t.into(), w);
        w
    }
    /// It can stay where it is: its name as it is now, or None when somebody is in its way.
    fn keep(&self, g: &Gfx, x: &Thing, w: &Want, r: f32, taken: &[Room]) -> Option<Place> {
        let (s, amp) = (&self.sea, self.bobs(x, w));
        let size = r;
        let side = x.name.as_ref().map(|n| n.side);
        let r = self.cap(w.level, side, r);
        // (it got big enough for its name: the name goes inside, the bubble stays)
        let title = Water::title(w);
        let wide = self.width(g, &title);
        let inside = side != Some(Side::In) && self.sides(w.level).contains(&Side::In) && Water::fits(Side::In, wide, r, w.level, s.floor, if side.is_none() { 3.0 } else { 6.0 });
        // (a shortened name stays as it is, until all of it has room without anybody making way)
        let short = x.name.as_ref().filter(|n| !inside && n.text != title && n.text.contains(DOTS) && !w.p.name.contains(DOTS));
        if let Some(n) = short {
            let all = Name { text: title.clone(), side: n.side, w: wide };
            let others = || self.things.iter().filter(|o| !std::ptr::eq(*o, x) && o.a.to > 0.0).map(|o| self.room_of(o));
            if n.side != Side::In && wide <= self.widest() && self.sides(w.level).contains(&n.side) {
                if let Some(p) = self.still(x, w, r, amp, Some(all), taken).filter(|p| !others().any(|o| o.meets(&p.room))) {
                    return Some(p);
                }
            }
        }
        let name = match &x.name {
            _ if inside => Some(Name { text: title, side: Side::In, w: wide }),
            Some(n) if short.is_some() => {
                let (text, wide) = self.cuts(g, w).into_iter().rev().find(|c| c.1 <= n.w)?;
                (if n.side == Side::In { Water::fits(n.side, wide, r, w.level, s.floor, 0.0) } else { self.sides(w.level).contains(&n.side) }).then_some(Name { text, side: n.side, w: wide })
            }
            Some(n) => {
                let n = Name { text: title, side: n.side, w: wide };
                (if n.side == Side::In { Water::fits(n.side, n.w, r, w.level, s.floor, 0.0) } else { self.sides(w.level).contains(&n.side) }).then_some(n)
            }
            None => None,
        };
        // (one without its name looks for a place where it has it)
        if name.is_none() && !s.low() {
            return None;
        }
        // (its name went to another side: there it can be bigger or has to be smaller)
        let r = self.cap(w.level, name.as_ref().map(|n| n.side), size);
        self.still(x, w, r, amp, name, taken)
    }
    /// How high the middle of one of this size is: in the waves and at the bottom that follows from the size.
    fn height(&self, l: Level, x: f32, y: f32, r: f32) -> f32 {
        match Thing::ride(l, self.sea.floor) {
            Ride::Wave => self.sea.top - 0.45 * r,
            _ if l == Level::Paused => self.sea.stands(x, r),
            _ => y,
        }
    }
    /// What it takes where it is, with this name. None: it cannot be there.
    fn still(&self, x: &Thing, w: &Want, r: f32, amp: f32, name: Option<Name>, taken: &[Room]) -> Option<Place> {
        let (lo, hi) = self.band(w.level, r, amp, name.as_ref().map(|n| n.side));
        let (x, y) = (x.x.to, self.height(w.level, x.x.to, x.y.to, r));
        if w.level != Level::Paused && (y < lo - 0.6 || y > hi.max(lo) + 0.6) {
            return None;
        }
        let room = Thing::room(w.level, x, y, r, amp, name.as_ref(), &self.sea);
        (self.inside(&room) && !taken.iter().any(|o| o.meets(&room))).then_some(Place { x, y, r, name, room })
    }
    fn inside(&self, o: &Room) -> bool {
        let s = &self.sea;
        let right = s.w - s.side();
        o.x - o.r >= 1.0 && o.x + o.r <= right && o.name.is_none_or(|n| n.x >= 2.0 && n.right() <= right && n.y >= 0.0 && n.bottom() <= s.h - 1.0)
    }
    /// Its size and smaller ones, a few at most. (A stone is not made smaller than its mark needs.)
    fn sizes(&self, w: &Want, r: f32, n: i32) -> Vec<f32> {
        let least = if w.level == Level::Paused { 8.0 * self.sea.big } else { 4.0 };
        let mut v: Vec<f32> = (0..n).map(|i| (r * 0.82f32.powi(i)).max(least.min(r))).collect();
        v.dedup();
        v
    }
    /// What it tries for, the best first: all of its name at every size, then a shorter and shorter one, and at last, a stone or
    /// one in low water, none. `most`: more of these for the biggest of a level.
    fn ways(&self, g: &Gfx, w: &Want, r: f32, most: bool) -> Vec<(f32, How)> {
        let stone = w.level == Level::Paused;
        if self.sea.low() {
            return self.sizes(w, r, 5).into_iter().flat_map(|r| [(r, How::Full), (r, How::Short(64.0)), (r, How::Bare)]).filter(|x| most || !matches!(x.1, How::Short(_))).collect();
        }
        let full = self.width(g, &Water::title(w)) <= self.widest();
        let mut v: Vec<(f32, How)> = self.sizes(w, r, 5).into_iter().filter(|_| full).map(|r| (r, How::Full)).collect();
        if most || stone {
            v.extend(self.sizes(w, r, 8).into_iter().flat_map(|r| [How::Short(120.0), How::Short(90.0), How::Short(64.0), How::Least].map(|h| (r, h))));
        } else {
            v.extend(self.sizes(w, r, 3).into_iter().step_by(2).flat_map(|r| [90.0, 64.0, 44.0].map(|w| (r, How::Short(w)))));
        }
        if stone {
            v.push((r, How::Bare));
        }
        v
    }
    /// The best free place for the first of these ways that has one: near where it was, else near the middle of its depth.
    #[allow(clippy::too_many_arguments)]
    fn search(&self, g: &Gfx, w: &Want, ways: &[(f32, How)], amp: f32, wish: Wish, taken: &[Room], others: &[Room]) -> Option<Place> {
        let s = &self.sea;
        // (most of those that find nothing have no room for the least of these either: that is seen at once)
        let named = ways.iter().filter(|x| x.1 != How::Bare);
        if let Some(size) = named.map(|x| x.0).reduce(f32::min).filter(|_| ways.len() > 2 && !s.low()) {
            if self.search(g, w, &[(size, How::Least), (ways[0].0, How::Least)], amp, wish, taken, &[]).is_none() {
                let bare: Vec<(f32, How)> = ways.iter().filter(|x| x.1 == How::Bare).copied().collect();
                return if bare.is_empty() { None } else { self.search(g, w, &bare, amp, wish, taken, others) };
            }
        }
        let title = Water::title(w);
        let wide = self.width(g, &title);
        let right = s.w - s.side();
        let ride = Thing::ride(w.level, s.floor);
        // where it would like to be
        let like = wish.like.unwrap_or_else(|| match (wish.from, ride) {
            (Some(f), _) => f.0,
            (_, Ride::Wave) => 24.0 + (wish.spread as f32 * 0.618 + 0.21).fract() * (right - 48.0),
            (_, Ride::Hang) if w.level == Level::Slowed => right - 56.0,
            (_, Ride::Hang) => 34.0 + 74.0 * wish.spread as f32 * (right / 372.0).max(0.8),
            _ if w.level == Level::Paused => (0.7 + [0.0, -0.4, 0.2, -0.2, -0.6][wish.spread % 5]) * right,
            // (left and right of the middle in turns)
            _ => right / 2.0 + [0.0, -0.27, 0.27, -0.12, 0.14, -0.4, 0.4][wish.spread % 7] * right,
        });
        let y = wish.from.filter(|_| ride == Ride::Bob || ride == Ride::Hang).map_or(s.deep[w.level as usize], |f| f.1);
        let cuts = std::cell::OnceCell::new();
        for (size, how) in ways {
            let mut best: Option<(f32, Place)> = None;
            let sides: Vec<Option<Side>> = if *how == How::Bare { vec![None] } else { self.sides(w.level).iter().map(|x| Some(*x)).collect() };
            for (n, side) in sides.into_iter().enumerate() {
                let size = ((self.cap(w.level, side, *size)) * 2.0).floor() / 2.0;
                let full = || side.map(|side| Name { text: title.clone(), side, w: wide });
                let cuts = || cuts.get_or_init(|| self.cuts(g, w));
                let cut = |c: &(String, f32)| side.map(|side| Name { text: c.0.clone(), side, w: c.1 });
                let name = match how {
                    How::Full | How::Bare => full(),
                    How::Least => cuts().first().map_or_else(full, cut),
                    // (more of it under the bubble is better than a few letters inside)
                    How::Short(most) => {
                        let room = if side == Some(Side::In) { chord(size) - 2.0 } else { *most };
                        if room < 0.85 * most && !s.low() {
                            continue;
                        }
                        let Some(c) = cuts().iter().rev().find(|c| c.1 <= most.min(room)) else { continue };
                        cut(c)
                    }
                };
                if size < 3.0 || name.as_ref().is_some_and(|n| !Water::fits(n.side, n.w, size, w.level, s.floor, 2.0)) {
                    continue;
                }
                let less = best.as_ref().map_or(f32::INFINITY, |b| b.0);
                if let Some(b) = self.nearest(w.level, size, amp, name, (like, y, if wish.like.is_some() { 0.0 } else { 0.3 }), n as f32 * 1.5, less, taken, others) {
                    best = Some(b);
                }
                if side == Some(Side::In) && best.is_some() {
                    break;
                }
            }
            if let Some((_, p)) = best {
                return Some(p);
            }
        }
        None
    }
    /// The free place nearest to this one for a bubble of this size with this name, if it costs less than `less`. In each row
    /// those that are there already bar some parts of it: it goes to the next end of these to the left or to the right.
    /// `high`: what a point of height costs (one to the side costs 0.12).
    #[allow(clippy::too_many_arguments)]
    fn nearest(&self, l: Level, r: f32, amp: f32, name: Option<Name>, (like, want, high): (f32, f32, f32), cost: f32, less: f32, taken: &[Room], others: &[Room]) -> Option<(f32, Place)> {
        let s = &self.sea;
        let (lo, hi) = self.band(l, r, amp, name.as_ref().map(|n| n.side));
        if hi < lo - 0.01 {
            return None;
        }
        let stone = l == Level::Paused;
        let want = if stone { lo } else { within(want, lo, hi) };
        // (the rows from the wanted one on, up and down in turns)
        let step = 4.0 * s.big;
        let rows = ((hi - lo) / step).ceil() as i32 + 1;
        let ys = std::iter::once(want).chain((1..=rows).flat_map(|i| [want - i as f32 * step, want + i as f32 * step]).filter(|y| *y > lo - step && *y < hi + step && !stone));
        let mut best: Option<(f32, Place)> = None;
        let mut less = less;
        let mut bars: Vec<(f32, f32)> = Vec::new();
        for y in ys {
            let y = within(y.round(), lo, hi);
            let base = cost + if stone { 0.0 } else { (y - want).abs() * high };
            if base >= less {
                break;
            }
            // (on the sand a stone is higher here and lower there: what it takes in its row is as high as all of that)
            let (up, down) = if stone && s.floor { (s.deep[4] - 4.5 - 0.8 * r, s.deep[4] + 4.5 - 0.8 * r) } else { (y, y) };
            let me = Thing::room(l, 0.0, y, r, amp, name.as_ref(), s);
            let ends = (me.ends[0].min(me.name.map_or(0.0, |n| n.x - 1.0)), me.ends[2]);
            let (from, to) = ((1.0 - ends.0).ceil(), (s.w - s.side() - ends.1).floor());
            // at first where nobody has to go, then where only those that are sure are not in its way
            for (all, more) in [(true, 0.0), (false, 30.0)] {
                if !all && others.is_empty() || base + more >= less {
                    continue;
                }
                bars.clear();
                taken.iter().chain(others.iter().filter(|_| all)).for_each(|o| me.bars(o, (up - y, down - y), s, &mut bars));
                let start = within(like.round(), from, to);
                let go = |right: bool| {
                    let mut x = start;
                    while let Some(b) = bars.iter().find(|b| b.0 < x && x < b.1) {
                        x = if right { b.1.ceil() } else { b.0.floor() };
                    }
                    Some(x).filter(|x| *x >= from && *x <= to)
                };
                for x in [go(false), go(true)].into_iter().flatten() {
                    let y = if stone { s.stands(x, r) } else { y };
                    let room = Thing::room(l, x, y, r, amp, name.as_ref(), s);
                    let cost = base + (x - like).abs() * 0.12 + if all { 0.0 } else { 30.0 * others.iter().filter(|o| o.meets(&room)).count() as f32 };
                    if cost < less && self.inside(&room) && !taken.iter().any(|o| o.meets(&room)) {
                        less = cost;
                        best = Some((cost, Place { x, y, r, name: name.clone(), room }));
                    }
                }
            }
        }
        best
    }
    fn born(&self, w: &Want, x: f32, y: f32, r: f32) -> Thing {
        let id = id_of(&w.p.key, w.level);
        Thing {
            ph: chance(&w.p.key, 1) * std::f32::consts::TAU, twice: chance(&w.p.key, 2) > 0.5, id, prog: w.p.key.clone(), level: w.level, job: w.p.job, load: w.load,
            x: Way::at_rest(x, GO), y: Way::at_rest(y, GO), r: Way::at_rest(r, GO), a: Way::at_rest(0.0, FADE), due: self.first_size(w), amp: Way::at_rest(self.amp(w), GO),
            was: None, since: f64::MIN / 4.0, name: None, name_a: Way::at_rest(0.0, FADE), old_name: None, line: f64::MIN / 4.0, old_line: None,
        }
    }
    /// It goes to its place, gets its size, its colour and its name.
    fn set(&mut self, j: usize, w: &Want, p: Place, t: f64, now: bool) {
        let (s, amp, Place { x, y, r, name, .. }) = (self.sea, self.bobs(&self.things[j], w), p);
        let o = &mut self.things[j];
        let fresh = o.a.to == 0.0 && o.a.left(t) == 0.0;
        // (a line that stood goes, and a new one comes when the bubble is there)
        if s.floor && !now && !fresh && ((o.x.to - x).abs() > 0.4 || (o.y.to - y).abs() > 0.4 || o.level != w.level) {
            o.old_line = (Thing::ride(o.level, true) == Ride::Hang && t > o.line + 1.2).then_some((o.x.to, o.y.to, t));
            o.line = t;
        }
        if now {
            (o.old_line, o.line) = (None, f64::MIN / 4.0);
        }
        if o.level != w.level || (o.r.to - r).abs() > 0.01 {
            o.was = (!now && !fresh).then_some((o.level, o.r.to));
            o.since = if now || fresh { f64::MIN / 4.0 } else { t };
        }
        (o.id, o.level, o.job, o.load) = (id_of(&w.p.key, w.level), w.level, w.p.job, w.load);
        o.x.go(x, t, now || fresh);
        o.y.go(y, t, now || fresh);
        o.r.go(r, t, now || fresh);
        o.amp.go(amp, t, now || fresh);
        o.a.go(1.0, t, now);
        if o.name != name {
            o.old_name = o.name.take().filter(|_| !now).map(|n| {
                let mut a = o.name_a;
                a.go(0.0, t, false);
                (n, a)
            });
            o.name = name;
            o.name_a = Way::at_rest(0.0, FADE);
        }
        o.name_a.go(1.0, t, now);
        if now {
            (o.was, o.old_name) = (None, None);
        }
    }

    /// Every other process: a speck that keeps its place, and gives way to a bubble.
    fn dust(&mut self, all: Vec<(&Block, &Prog, Level)>, t: f64, now: bool) {
        let s = self.sea;
        let rooms: Vec<Room> = self.things.iter().filter(|x| x.a.to > 0.0).map(|x| Thing::room(x.level, x.x.to, x.y.to, x.r.to, x.amp.to, x.name.as_ref(), &s)).collect();
        let free = |x: f32, y: f32| !rooms.iter().any(|o| (o.x - x).hypot(o.y - y) < o.r + 3.5 || o.name.is_some_and(|n| n.grown(2.5).has(x, y)));
        let mut had: HashMap<String, usize> = self.specks.iter().enumerate().filter(|x| x.1.a.to > 0.0).map(|(i, x)| (x.key.clone(), i)).collect();
        let mut moving = 0;
        for (b, p, l) in all {
            let i = had.remove(&b.key);
            if let Some(o) = i.map(|i| &mut self.specks[i]) {
                o.job = p.job;
                if o.level == l && free(o.x.to, o.y.to) {
                    continue;
                }
            }
            // (where there is hardly any room left: the next free place beside one of the first few)
            let beside = || {
                let right = s.w - s.side() - 6.0;
                (1..(right / 2.0) as i32).flat_map(|i| [-2.0 * i as f32, 2.0 * i as f32]).find_map(|off| {
                    (0..8).map(|n| Water::lies(&s, &b.key, l, n)).map(|(x, y)| (x + off, if s.floor && l == Level::Paused { s.sand(x + off) - 1.0 } else { y })).find(|(x, y)| *x >= 4.0 && *x <= right && free(*x, *y))
                })
            };
            let (x, y) = (0..40).map(|n| Water::lies(&s, &b.key, l, n)).find(|(x, y)| free(*x, *y)).or_else(beside).unwrap_or_else(|| Water::lies(&s, &b.key, l, 0));
            // (a few of them are seen on their way; of many that change at once each fades to its new place)
            if let Some(i) = i.filter(|_| moving < 16 && !now) {
                moving += 1;
                let o = &mut self.specks[i];
                o.x.go(x, t, false);
                o.y.go(y, t, false);
                o.level = l;
                continue;
            }
            if let Some(i) = i {
                self.specks[i].a.go(0.0, t, now);
            }
            let mut a = Way::at_rest(0.0, FADE);
            a.go(1.0, t, now);
            self.dots += 1;
            self.specks.push(Speck { n: self.dots, key: b.key.clone(), level: l, job: p.job, x: Way::at_rest(x, GO), y: Way::at_rest(y, GO), a, group: (chance(&b.key, 3) * 3.0) as u8 % 3 });
        }
        for i in had.into_values() {
            self.specks[i].a.go(0.0, t, now);
        }
        self.specks.retain(|x| x.a.to > 0.0 || x.a.left(t) > 0.0);
    }
    /// The `n`th place for a speck of this level.
    fn lies(s: &Sea, key: &str, l: Level, n: u32) -> (f32, f32) {
        let x = 4.0 + chance(key, 10 + 3 * n) * (s.w - s.side() - 10.0);
        let deep = s.deep[l as usize];
        // how far they spread over and under the middle of their depth
        let to = |a: usize| (s.deep[a] - deep).abs() * 0.42;
        let (up, down) = match l {
            Level::First => (0.0, 0.0),
            Level::Normal => (deep - s.top - s.crest() - 5.0, to(2)),
            Level::Paused => (to(3), (s.h - deep - 3.5).max(1.0)),
            _ => (to(l as usize - 1).max(2.5), to(l as usize + 1).max(2.5)),
        };
        let off = chance(key, 11 + 3 * n) + chance(key, 12 + 3 * n) - 1.0;
        let y = match l {
            Level::First if s.floor => s.top - 2.0 - s.crest() - (off + 1.0) * 5.0,
            Level::First => (s.top - s.crest() - 4.0 - (off + 1.0) * 0.5 * (s.top - s.crest() - 8.0)).max(3.0),
            Level::Paused if s.floor => s.sand(x) - 1.0,
            _ => deep + if off < 0.0 { off * up } else { off * down },
        };
        (x.round(), (y * 2.0).round() / 2.0)
    }

    // ---------- where things are ----------

    /// Seconds until everything is at its place (it still bobs then).
    pub fn left(&self, t: f64) -> f64 {
        if self.sea.still {
            return 0.0;
        }
        self.things.iter().map(|x| x.left(t)).chain(self.specks.iter().map(|x| x.x.left(t).max(x.y.left(t)).max(x.a.left(t)))).fold(0.0, f64::max).max(0.0)
    }
    /// Seconds until the compositor needs the next plan. None: it has none, or nothing moves.
    pub fn due(&self, t: f64) -> Option<f64> {
        self.planned.get().filter(|_| !self.sea.still).map(|p| (p + PLAN - REST - t).max(0.0))
    }
    fn speck_at(&self, x: &Speck, t: f64) -> (f32, f32) {
        let (dx, dy) = Water::drift(x.group, t, &self.sea);
        (x.x.at(t) + dx, x.y.at(t) + dy)
    }
    fn drift(group: u8, t: f64, s: &Sea) -> (f32, f32) {
        if s.still {
            return (0.0, 0.0);
        }
        let a = ((t / (ROUND + 1.3 * group as f64) * TAU).rem_euclid(TAU)) as f32 + 2.1 * group as f32;
        (0.9 * a.cos(), 0.7 * a.sin())
    }
    /// The bubble or speck that is seen at a place of the page.
    pub fn hit(&self, x: f32, y: f32, t: f64) -> Option<String> {
        let (x, y) = (x - self.at.0, y - self.at.1);
        if x < 0.0 || y < 0.0 || x > self.sea.w || y > self.sea.h {
            return None;
        }
        let far = |x_: &Thing| {
            let (a, b) = x_.spot(t, &self.sea);
            (a - x).hypot(b - y) - x_.r.at(t)
        };
        let named = |x_: &Thing| x_.name.as_ref().is_some_and(|n| self.name_at(x_, n, t).has(x, y));
        if let Some(o) = self.things.iter().filter(|o| o.a.to > 0.0 && (far(o) < 2.0 || named(o))).min_by(|a, b| far(a).total_cmp(&far(b))) {
            return Some(o.id.clone());
        }
        let d = |o: &Speck| {
            let (a, b) = self.speck_at(o, t);
            (a - x).hypot(b - y)
        };
        self.specks.iter().filter(|o| o.a.to > 0.0).map(|o| (d(o), o)).filter(|o| o.0 < 6.0).min_by(|a, b| a.0.total_cmp(&b.0)).map(|o| o.1.key.clone())
    }
    /// The box of a bubble or a speck at a time, on the page.
    pub fn place(&self, key: &str, t: f64) -> Option<R> {
        let on = |(x, y): (f32, f32), r: f32| R::new(self.at.0 + x - r, self.at.1 + y - r, 2.0 * r, 2.0 * r);
        if let Some(o) = self.things.iter().find(|o| o.id == key && o.a.to > 0.0) {
            return Some(on(o.spot(t, &self.sea), o.r.at(t)));
        }
        self.specks.iter().find(|o| o.key == key && o.a.to > 0.0).map(|o| on(self.speck_at(o, t), 3.0))
    }
    /// The same where it is at rest: words about it stand still.
    pub fn rests(&self, key: &str) -> Option<R> {
        let on = |x: f32, y: f32, r: f32| R::new(self.at.0 + x - r, self.at.1 + y - r, 2.0 * r, 2.0 * r);
        if let Some(o) = self.things.iter().find(|o| o.id == key && o.a.to > 0.0) {
            return Some(on(o.x.to, o.y.to, o.r.to));
        }
        self.specks.iter().find(|o| o.key == key && o.a.to > 0.0).map(|o| on(o.x.to, o.y.to, 3.0))
    }
    /// All there are, the bubbles first, the biggest of them at the front: (its key, it is a background job).
    pub fn keys(&self) -> Vec<(String, bool)> {
        let mut b: Vec<&Thing> = self.things.iter().filter(|o| o.a.to > 0.0).collect();
        b.sort_by(|a, b| b.r.to.total_cmp(&a.r.to).then(a.id.cmp(&b.id)));
        b.into_iter().map(|o| (o.id.clone(), o.job)).chain(self.specks.iter().filter(|o| o.a.to > 0.0).map(|o| (o.key.clone(), o.job))).collect()
    }
    /// The program and the level of a bubble.
    pub fn bubble(&self, key: &str) -> Option<(&str, Level)> {
        self.things.iter().find(|o| o.id == key).map(|o| (o.prog.as_str(), o.level))
    }
    fn name_at(&self, o: &Thing, n: &Name, t: f64) -> R {
        let s = &self.sea;
        if n.side == Side::In {
            let (x, y) = o.spot(t, s);
            // (in the waves the lower half is under water)
            let up = if s.floor && o.level == Level::First { 2.0 } else { 0.0 };
            return Thing::name_box(n, x, y - up, o.r.at(t));
        }
        // it does not bob: it is read
        Thing::name_box(n, o.x.at(t), o.y.at(t), o.r.at(t) + Thing::reach(o.level, o.amp.at(t), s))
    }

    // ---------- drawing ----------

    /// Everything from the back to the front, from the time `t` on.
    fn parts(&self, g: &Gfx, bg: C, marks: &Marks, t: f64) -> Vec<Part> {
        let s = self.sea;
        let mut v: Vec<Part> = Vec::new();
        let base = number_of((s.floor, [s.w, s.h, s.k].map(f32::to_bits)));
        let fixed = |key: &str, of: u64, area: R, draw: Draws| Part { key: key.into(), of, area, draw, way: Box::new(|_| Spot::at(0.0, 0.0, 1.0)), clip: false };
        let all = R::new(0.0, 0.0, s.w, s.h);
        v.push(fixed("ground", number_of((base, "ground", bg)), all.grown(2.0), Rc::new(move |c| c.fill(all.grown(3.0), bg))));
        v.push(self.strip("behind", false, t, base));
        let clear = if s.floor { 0.86 } else { 1.0 };
        if s.floor {
            for o in self.things.iter().filter(|o| o.level == Level::First) {
                self.bubble_parts(o, t, marks, &mut v);
            }
        }
        v.push(fixed("water", number_of((base, "water")), R::new(0.0, s.seam(), s.w, s.h - s.seam()), Rc::new(move |c| {
            let y = s.seam();
            c.shade(R::new(0.0, y, s.w, s.h - y), 6.0, C::WaterTop, C::WaterDeep, clear);
        })));
        v.push(self.strip("front", true, t, base));
        self.speck_parts(t, base, &mut v);
        if s.floor {
            self.air(&mut v);
            for o in &self.things {
                self.line_parts(o, t, &mut v);
            }
        }
        for o in self.things.iter().filter(|o| !s.floor || o.level != Level::First) {
            self.bubble_parts(o, t, marks, &mut v);
        }
        if s.floor {
            v.push(fixed("sand", number_of((base, "sand")), R::new(0.0, s.deep[4] - 6.0, s.w, s.h - s.deep[4] + 6.0), Rc::new(move |c| {
                let edge: Vec<(f32, f32)> = (0..=(s.w / 4.0) as usize + 1).map(|i| (i as f32 * 4.0).min(s.w)).map(|x| (x, s.sand(x))).collect();
                let mut p = edge.clone();
                for i in 0..=6 {
                    let a = i as f32 / 6.0 * std::f32::consts::FRAC_PI_2;
                    p.push((s.w - 6.0 + 6.0 * a.cos(), s.h - 6.0 + 6.0 * a.sin()));
                }
                for i in 0..=6 {
                    let a = i as f32 / 6.0 * std::f32::consts::FRAC_PI_2;
                    p.push((6.0 - 6.0 * a.sin(), s.h - 6.0 + 6.0 * a.cos()));
                }
                c.area(&p, C::Sand, 1.0);
                c.poly(&edge, C::SandEdge, 1.0);
            })));
        }
        for o in &self.things {
            self.name_parts(g, o, t, &mut v);
        }
        if !s.floor && !s.low() {
            v.push(fixed("words", number_of((base, "words")), R::new(s.w - s.side(), 0.0, s.side(), s.h), Rc::new(move |c| {
                for l in Level::ALL {
                    let w = c.word(l.word(), XS, false);
                    let (tw, th) = Gfx::size(&w);
                    c.layout(&w, s.w - 5.0 - tw, (s.deep[l as usize] - th / 2.0).round(), C::T2);
                }
            })));
        }
        v
    }
    /// The surface: a strip of waves that is longer than the tile and goes on under it.
    fn strip(&self, key: &str, front: bool, t: f64, base: u64) -> Part {
        let s = self.sea;
        let speed = if s.still { 0.0 } else if front { FRONT } else { -BEHIND };
        let begin = (speed * t).rem_euclid(LONG as f64) + if front { 0.0 } else { LONG as f64 };
        let begin = if s.still { 0.0 } else { begin };
        let long = s.w + if s.still { 0.0 } else { (if front { LONG } else { 2.0 * LONG }) + (FRONT * PLAN) as f32 };
        let (top, seam, clear) = (s.crest() + 3.0, s.seam(), if s.floor { 0.86 } else { 1.0 });
        let draw = move |c: &Canvas| {
            let line: Vec<(f32, f32)> = (0..=(long / 5.0) as usize + 1).map(|i| i as f32 * 5.0).map(|x| (x, if front { s.top + s.shape(x) } else { s.top - 1.5 - 0.8 * s.shape(x + 61.0) })).collect();
            let mut p = line.clone();
            let end = line[line.len() - 1].0;
            p.extend([(end, seam), (0.0, seam)]);
            // (its lower edge is on a whole pixel: the still water begins there without a gap)
            c.area(&p, C::WaterTop, if front { clear } else { 0.45 });
            if front {
                c.poly(&line, C::Wave, 1.3);
            }
        };
        Part { key: key.into(), of: number_of((base, key)), area: R::new(0.0, s.top - top, long, seam - s.top + top), draw: Rc::new(draw), way: Box::new(move |x| Spot::at(-(begin + speed * (x - t)) as f32, 0.0, 1.0)), clip: true }
    }
    fn speck_parts(&self, t: f64, base: u64, v: &mut Vec<Part>) {
        let s = self.sea;
        type Dot = (f32, f32, Level);
        let draw = |dots: Vec<Dot>| -> Draws {
            Rc::new(move |c| dots.iter().for_each(|(x, y, l)| speck(c, *x, *y, *l, &s)))
        };
        // those at rest are one picture for each way they drift, those that come or go together one as well
        let mut sets: Vec<((u8, Option<Way>), Vec<Dot>)> = (0..3).map(|g| ((g, None), vec![])).collect();
        for o in &self.specks {
            let moves = o.x.left(t).max(o.y.left(t)) > 0.0;
            let a = (o.a.to == 0.0 || o.a.left(t) > 0.0).then_some(o.a);
            if moves {
                let (o, group) = (o.clone(), o.group);
                let of = number_of(("speck", o.level, s.small(), s.big.to_bits()));
                v.push(Part { key: format!("speck {}", o.n), of, area: R::new(-5.0, -5.0, 10.0, 10.0), draw: draw(vec![(0.0, 0.0, o.level)]), clip: false, way: Box::new(move |t| {
                    let (dx, dy) = Water::drift(group, t, &s);
                    Spot::at(o.x.at(t) + dx, o.y.at(t) + dy, o.a.at(t).clamp(0.0, 1.0))
                }) });
                continue;
            }
            let k = (o.group, a);
            match sets.iter_mut().find(|x| x.0 == k) {
                Some(x) => x.1.push((o.x.to, o.y.to, o.level)),
                None => sets.push((k, vec![(o.x.to, o.y.to, o.level)])),
            }
        }
        for (i, ((group, a), dots)) in sets.into_iter().enumerate().filter(|x| !x.1 .1.is_empty()) {
            let of = number_of((base, "specks", dots.iter().map(|d| (d.0.to_bits(), d.1.to_bits(), d.2)).collect::<Vec<_>>()));
            v.push(Part { key: format!("specks {i}"), of, area: R::new(0.0, 0.0, s.w, s.h), draw: draw(dots), clip: false, way: Box::new(move |t| {
                let (dx, dy) = Water::drift(group, t, &s);
                Spot::at(dx, dy, a.map_or(1.0, |a| a.at(t).clamp(0.0, 1.0)))
            }) });
        }
    }
    fn bubble_parts(&self, o: &Thing, t: f64, marks: &Marks, v: &mut Vec<Part>) {
        let s = self.sea;
        let of = |l: Level, r: f32| number_of(("bubble", l, r.to_bits()));
        let circle = |l: Level, r: f32, key: String, fade: Option<(f64, bool)>| {
            let o = o.clone();
            Part { key, of: of(l, r), area: R::new(-r, -r, 2.0 * r, 2.0 * r).grown(2.5), clip: false, draw: Rc::new(move |c| bubble(c, r, l)), way: Box::new(move |t| {
                let (x, y) = o.spot(t, &s);
                // the new one comes over the old one, which goes when it is hidden
                let k = fade.map_or(1.0, |(since, new)| {
                    let k = soft(((t - since) / 0.5) as f32);
                    if new { k } else if k < 1.0 { 1.0 } else { 0.0 }
                });
                Spot { x, y, turn: 0.0, size: (o.r.at(t) / r).max(0.01), a: o.a.at(t).clamp(0.0, 1.0) * k }
            }) }
        };
        let fades = o.was.filter(|_| t < o.since + 0.6);
        if let Some((l, r)) = fades {
            v.push(circle(l, r, format!("was {}", o.id), Some((o.since, false))));
        }
        v.push(circle(o.level, o.r.to, format!("bubble {}", o.id), fades.map(|_| (o.since, true))));
        let (on, job) = (marks.on.as_deref() == Some(&o.id), marks.jobs && o.job);
        if (on || job) && o.a.to > 0.0 {
            let (o, r, w) = (o.clone(), o.r.to, if on { 2.5 } else { 1.0 });
            v.push(Part { key: format!("mark {}", o.id), of: number_of(("mark", r.to_bits(), on)), area: R::new(-r, -r, 2.0 * r, 2.0 * r).grown(6.0), clip: false, draw: Rc::new(move |c| c.circle(0.0, 0.0, r + 2.5, C::T1, w, &[])), way: Box::new(move |t| {
                let (x, y) = o.spot(t, &s);
                Spot { x, y, turn: 0.0, size: (o.r.at(t) / r).max(0.01), a: o.a.at(t).clamp(0.0, 1.0) }
            }) });
        }
    }
    fn name_parts(&self, g: &Gfx, o: &Thing, t: f64, v: &mut Vec<Part>) {
        let s = self.sea;
        let _ = g;
        let old = o.old_name.as_ref().filter(|x| x.1.left(t) > 0.0).map(|x| (&x.0, x.1, "gone"));
        for (n, a, what) in old.into_iter().chain(o.name.as_ref().map(|n| (n, o.name_a, "name"))) {
            let ink = if n.side == Side::In { colours(o.level).1 } else { C::T1 };
            let (me, m) = (o.clone(), n.clone());
            let text = n.text.clone();
            let water = Water { sea: s, ..Default::default() };
            v.push(Part { key: format!("{what} {}", o.id), of: number_of(("name", &n.text, ink)), area: R::new(-1.0, -2.0, n.w + 3.0, NAME_H + 4.0), clip: false, draw: Rc::new(move |c| {
                let l = c.word(&text, XS, true);
                c.layout(&l, 0.0, (NAME_H - Gfx::size(&l).1) / 2.0, ink);
            }), way: Box::new(move |t| {
                let r = water.name_at(&me, &m, t);
                // (one that stands still is as sharp as on the page)
                let q = |v: f32| if m.side == Side::In { v } else { (v * s.k * 8.0).round() / 8.0 / s.k };
                let rest = m.side != Side::In && me.x.left(t) + me.y.left(t) + me.r.left(t) + me.amp.left(t) <= 0.0;
                let (x, y) = if rest || s.still { ((r.x * s.k).round() / s.k, (r.y * s.k).round() / s.k) } else { (q(r.x), q(r.y)) };
                Spot::at(x, y, (me.a.at(t) * a.at(t)).clamp(0.0, 1.0))
            }) });
        }
    }
    /// The line of one that hangs, with its anchor: it leans about it.
    fn line_parts(&self, o: &Thing, t: f64, v: &mut Vec<Part>) {
        let s = self.sea;
        let line = |x: f32, y: f32, key: String, a: Box<dyn Fn(f64) -> f32>| {
            let (len, me) = ((s.sand(x) - y).max(1.0), o.clone());
            Part { key, of: number_of(("line", len.to_bits())), area: R::new(-6.0, -len, 12.0, len + 6.0), clip: false, draw: Rc::new(move |c| {
                c.line((0.0, -len), (0.0, 0.0), C::Rope, 1.0, &[]);
                c.round(R::new(-3.5, -1.5, 7.0, 5.0), 1.5, C::Rope);
            }), way: Box::new(move |t| Spot { x, y: s.sand(x), turn: me.lean(t, &s), size: 1.0, a: a(t) * me.a.at(t).clamp(0.0, 1.0) }) }
        };
        if let Some((x, y, since)) = o.old_line.filter(|l| t < l.2 + 0.4) {
            v.push(line(x, y, format!("old line {}", o.id), Box::new(move |t| 1.0 - soft(((t - since) / 0.25) as f32))));
        }
        if Thing::ride(o.level, true) == Ride::Hang {
            let since = o.line;
            v.push(line(o.x.to, o.y.to, format!("line {}", o.id), Box::new(move |t| soft(((t - since - 0.9) / 0.5) as f32))));
        }
    }
    /// Air that rises from the busy ones, more from the busier ones.
    fn air(&self, v: &mut Vec<Part>) {
        let s = self.sea;
        if s.still {
            return;
        }
        let mut busy: Vec<&Thing> = self.things.iter().filter(|o| o.load > 0.0008 && matches!(o.level, Level::Normal | Level::Lowered | Level::Slowed)).collect();
        busy.sort_by(|a, b| b.load.total_cmp(&a.load).then(a.id.cmp(&b.id)));
        let each = |o: &Thing| if o.load > 0.05 { 4 } else if o.load > 0.015 { 3 } else if o.load > 0.004 { 2 } else { 1 };
        let mut n = 0;
        for o in busy {
            for i in 0..each(o) {
                if n >= AIR {
                    return;
                }
                n += 1;
                let secs = if o.level == Level::Normal { 3.4 } else { 6.0 } + chance(&o.prog, 20 + i) as f64;
                let (me, off, wide) = (o.clone(), i as f64 / each(o) as f64 + chance(&o.prog, 30) as f64, (chance(&o.prog, 40 + i) - 0.5) * 0.8);
                v.push(Part { key: format!("air {} {i}", o.id), of: number_of("air"), area: R::new(-3.0, -3.0, 6.0, 6.0), clip: false, draw: Rc::new(|c| c.circle(0.0, 0.0, 2.1, C::Air, 1.0, &[])), way: Box::new(move |t| {
                    let z = (t / secs + off).rem_euclid(1.0) as f32;
                    let r = me.r.at(t);
                    let (x, y) = (me.x.at(t) + wide * r, me.y.at(t) - r * 0.8);
                    let a = (std::f32::consts::PI * z).sin().max(0.0) * 0.8 * me.a.at(t).clamp(0.0, 1.0);
                    Spot { x: x + 3.0 * (12.0 * z + me.ph).sin(), y: mix(y, (s.top + 4.0).min(y), z), turn: 0.0, size: (1.0 + 1.1 * z) / 2.1, a }
                }) });
            }
        }
    }
    /// Draws it as it is at the time `t`.
    pub fn paint(&self, c: &Canvas, bg: C, marks: &Marks, t: f64) {
        let s = self.sea;
        let clip = R::new(self.at.0, self.at.1, s.w, s.h);
        for p in self.parts(c.g, bg, marks, t) {
            let o = (p.way)(t);
            if o.a > 0.004 {
                c.put((self.at.0 + o.x, self.at.1 + o.y), o.turn, o.size, o.a, p.clip.then_some(clip), p.area, &*p.draw);
            }
        }
    }
    /// The same as pictures for the compositor, with their ways over the next seconds.
    pub fn layers(&self, g: &Gfx, dpi: f32, dark: bool, bg: C, marks: &Marks, t: f64, go: bool) -> Vec<Layer> {
        let (s, k) = (self.sea, dpi / 96.0);
        let (ox, oy) = ((self.at.0 * k).round(), (self.at.1 * k).round());
        self.planned.set(Some(t).filter(|_| go));
        let n = if go && !s.still { (PLAN / TICK) as usize + 1 } else { 1 };
        self.parts(g, bg, marks, t).into_iter().filter_map(|p| {
            let v: Vec<Spot> = (0..n).map(|i| (p.way)(t + i as f64 * TICK)).collect();
            if v.iter().all(|o| o.a <= 0.0) {
                return None;
            }
            let fit = |f: &dyn Fn(&Spot) -> f32, near: f32| if n == 1 { Track::still(f(&v[0])) } else { Track::fit(t, &v.iter().map(f).collect::<Vec<_>>(), near) };
            let of = number_of((p.of, dark, dpi.to_bits()));
            let draw = p.draw.clone();
            let (pic, mid) = super::orbit::face(of, dpi, dark, p.area, move |c| draw(c));
            let clip = p.clip.then_some([ox, oy, ox + (s.w * k).round(), oy + s.h * k]);
            Some(Layer { key: format!("blocks {} {of:x}", p.key), pic, mid, x: fit(&|o| ox + o.x * k, 0.03), y: fit(&|o| oy + o.y * k, 0.03), turn: fit(&|o| o.turn, 0.02), size: fit(&|o| o.size, 0.002), a: fit(&|o| o.a, 0.006), cut: None, clip })
        }).collect()
    }
}
/// What a level looks like: its colour, what is written on it, and the line around it.
pub fn colours(l: Level) -> (C, C, Option<C>) {
    match l {
        Level::First => (C::First, C::OnFirst, Some(C::FirstEdge)),
        Level::Normal => (C::Run, C::OnRun, None),
        Level::Lowered => (C::Low, C::OnHeld, Some(C::LowEdge)),
        Level::Slowed => (C::Slow, C::OnRun, None),
        Level::Paused => (C::Stone, C::OnHeld, Some(C::StoneEdge)),
    }
}
fn bubble(c: &Canvas, r: f32, l: Level) {
    let (fill, _, edge) = colours(l);
    c.dot(0.0, 0.0, r, fill);
    if let Some(e) = edge {
        let w = match l {
            Level::First => 1.6,
            Level::Paused => 1.5,
            _ => 1.0,
        };
        c.circle(0.0, 0.0, r - w / 2.0, e, w, &[]);
    }
    if l == Level::Paused {
        super::orbit::pause_a(c, 0.0, 0.0, 1.2 * r, 1.0);
    }
}
fn speck(c: &Canvas, x: f32, y: f32, l: Level, s: &Sea) {
    let r = if s.small() { 1.4 } else { 1.7 } * s.big.sqrt();
    if l == Level::Paused {
        c.dot(x, y, r + 0.8, C::Stone);
        c.circle(x, y, r + 0.8, C::StoneEdge, 1.0, &[]);
    } else {
        c.dot(x, y, r, match l { Level::First => C::First, Level::Normal => C::DotRun, Level::Lowered => C::DotLow, _ => C::Slow });
    }
}

#[cfg(test)]
impl Water {
    /// The bubbles where they rest: (key, level, circle with all it moves, the box of its name when it is not inside).
    pub fn rooms(&self) -> Vec<(String, Level, (f32, f32, f32), Option<R>)> {
        self.things.iter().filter(|o| o.a.to > 0.0).map(|o| {
            let m = Thing::room(o.level, o.x.to, o.y.to, o.r.to, o.amp.to, o.name.as_ref(), &self.sea);
            (o.id.clone(), o.level, (m.x, m.y, m.r), m.name)
        }).collect()
    }
    pub fn dots(&self) -> Vec<(String, Level, f32, f32)> {
        self.specks.iter().filter(|o| o.a.to > 0.0).map(|o| (o.key.clone(), o.level, o.x.to, o.y.to)).collect()
    }
    /// The biggest program of each level that uses anything, or is paused, with the name at its bubble.
    pub fn big_ones(&self, progs: &[Prog]) -> Vec<(String, Option<String>)> {
        Level::ALL.into_iter().filter_map(|l| {
            let load = |p: &Prog| p.blocks.iter().filter(|b| b.level() == l).map(|b| b.load).sum::<f32>();
            let of = |p: &&Prog| p.blocks.iter().any(|b| b.level() == l) && (l != Level::Normal || load(p) > 0.00005);
            // (of the same size the first by name is it)
            let most = progs.iter().filter(of).max_by(|a, b| load(a).total_cmp(&load(b)).then(b.key.cmp(&a.key)))?;
            let id = id_of(&most.key, l);
            Some((id.clone(), self.things.iter().find(|o| o.id == id && o.a.to > 0.0).and_then(|o| o.name.as_ref()).map(|n| n.text.clone())))
        }).collect()
    }
    /// How far up and down the surface goes.
    pub fn surface(&self) -> (f32, f32) {
        (self.sea.top - self.sea.crest(), self.sea.top + self.sea.crest())
    }
}
#[cfg(test)]
mod tests {
    use super::super::blocks::Kind;
    use super::*;
    const SIZES: [(f32, f32); 8] = [(312.0, 140.0), (320.0, 88.0), (370.0, 170.0), (312.0, 290.0), (921.0, 155.0), (1816.0, 210.0), (569.0, 625.0), (1240.0, 900.0)];
    /// So many programs, one with 14 processes and one with 31, a part of each at another priority.
    fn some(n: usize, wobble: f32) -> Vec<Prog> {
        let names = ["Browser", "Node", "Editor", "Antimalware service", "Chat", "Python", "Music", "Defender", "Mail", "Sync"];
        (0..n).map(|i| {
            let count = match i { 0 => 14, 1 => 31, 5 => 7, i if i % 9 == 8 => 3, _ => 1 };
            let load = 0.15 / (1.0 + i as f32).powf(1.3) * (1.0 + wobble * (i as f32 * 1.7).sin());
            let blocks = (0..count).map(|k| Block { key: format!("p{i}/{k}"), load: load / count as f32, kind: if i % 7 == 5 { Kind::Slowed } else if i % 11 == 10 { Kind::Paused } else { Kind::Left }, base: [8, 13, 4, 8, 8][(i + k / 6) % 5] }).collect();
            Prog { key: format!("p{i}"), name: names.get(i).map_or(format!("App{i}"), |n| n.to_string()), job: i == 1, blocks, ..Default::default() }
        }).collect()
    }
    fn water(g: &Gfx, progs: &[Prog], (w, h): (f32, f32), floor: bool, still: bool) -> Water {
        let mut x = Water::default();
        x.take(g, progs, R::new(10.0, 20.0, w, h), 1.0, 5.0, floor, still);
        x
    }
    /// No bubble, no name and no speck is on another one, no name is on the line of the surface, and every process is there.
    #[test]
    fn nothing_is_over_anything_and_nobody_is_missing() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            for size in SIZES {
                for n in [0, 1, 3, 16, 60, 129, 400] {
                    let progs = some(n, 0.0);
                    let x = water(&g, &progs, size, floor, false);
                    let what = format!("floor {floor}, {size:?}, {n}");
                    let (rooms, dots, (up, down)) = (x.rooms(), x.dots(), x.surface());
                    let near = |c: &(f32, f32, f32), b: &R| (c.0 - c.0.clamp(b.x, b.right())).hypot(c.1 - c.1.clamp(b.y, b.bottom())) < c.2;
                    for (i, (id, level, c, name)) in rooms.iter().enumerate() {
                        for (other, _, d, title) in &rooms[i + 1..] {
                            assert!((c.0 - d.0).hypot(c.1 - d.1) >= c.2 + d.2, "{what}: {id} is on {other}");
                            assert!(!name.is_some_and(|b| near(d, &b)) && !title.is_some_and(|b| near(c, &b)), "{what}: a name of {id}, {other} is on a bubble");
                            assert!(!name.zip(*title).is_some_and(|(a, b)| a.meets(&b)), "{what}: the names of {id} and {other}");
                        }
                        if let Some(b) = name {
                            assert!(size.1 >= 110.0, "{what}: too low for names");
                            assert!(b.x >= 0.0 && b.right() <= size.0 && b.y >= 0.0 && b.bottom() <= size.1, "{what}: {id} {b:?}");
                            assert!(if *level == Level::First { b.bottom() <= up + 0.5 } else { b.y >= down - 0.5 }, "{what}: the name of {id} is on the surface: {b:?}, {up} to {down}");
                        }
                        assert!(dots.iter().all(|d| (d.2 - c.0).hypot(d.3 - c.1) >= c.2 && !name.is_some_and(|b| b.has(d.2, d.3))), "{what}: a speck is on {id}");
                    }
                    let shown: usize = rooms.iter().map(|r| progs.iter().find(|p| id_of(&p.key, r.1) == r.0).map_or(0, |p| p.blocks.iter().filter(|b| b.level() == r.1).count())).sum();
                    assert_eq!(shown + dots.len(), progs.iter().map(|p| p.blocks.len()).sum::<usize>(), "{what}: every process once");
                    if n >= 16 && size.1 >= 140.0 {
                        for (l, least) in [(Level::First, 2), (Level::Lowered, 1)] {
                            let named = x.things.iter().filter(|o| o.level == l && o.name.is_some()).count();
                            assert!(named >= least, "{what}: {named} names at {l:?}");
                        }
                    }
                    // the depths are in their order
                    let deep = |l: Level| rooms.iter().filter(|r| r.1 == l).map(|r| r.2 .1).collect::<Vec<_>>();
                    assert!(deep(Level::First).iter().all(|y| *y < down) && deep(Level::Normal).iter().chain(&deep(Level::Lowered)).chain(&deep(Level::Slowed)).all(|y| *y > up), "{what}");
                }
            }
        }
    }
    /// Every bubble has its name at it, far from all others; the biggest of each level is there; what is paused is a stone at the
    /// bottom, not smaller than its mark needs, with its name and the number of its processes.
    #[test]
    fn it_is_seen_whose_a_name_is_and_what_is_paused() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            for size in SIZES.into_iter().filter(|s| s.1 >= 110.0) {
                for n in [16, 60, 129] {
                    let mut progs = some(n, 0.0);
                    progs[4].blocks = (0..6).map(|k| Block { key: format!("p4/{k}"), load: 0.002, kind: Kind::Paused, base: 8 }).collect();
                    let x = water(&g, &progs, size, floor, false);
                    let what = format!("floor {floor}, {size:?}, {n}");
                    let rooms = x.rooms();
                    for (i, o) in x.things.iter().enumerate() {
                        assert!(o.name.is_some() || o.level == Level::Paused, "{what}: {} has no name", o.id);
                        for (k, r) in rooms.iter().enumerate().filter(|r| r.0 != i) {
                            let far = rooms[i].3.map_or(99.0, |b| (r.2 .0 - r.2 .0.clamp(b.x, b.right())).hypot(r.2 .1 - r.2 .1.clamp(b.y, b.bottom())) - r.2 .2);
                            assert!(far >= CLEAR - 0.01, "{what}: the name of {} is {far} from {}", o.id, rooms[k].0);
                        }
                    }
                    for l in Level::ALL {
                        let most = progs.iter().map(|p| (p.blocks.iter().filter(|b| b.level() == l).map(|b| b.load).sum::<f32>(), &p.key)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
                        assert!(most.0 == 0.0 || x.things.iter().any(|o| o.id == id_of(most.1, l) && o.name.is_some()), "{what}: the biggest of {l:?}, {}, has no name", most.1);
                    }
                    let chat = x.things.iter().find(|o| o.id == id_of("p4", Level::Paused)).unwrap();
                    assert_eq!(chat.name.as_ref().map(|n| n.text.as_str()), Some("Chat 6"), "{what}");
                    for o in x.things.iter().filter(|o| o.level == Level::Paused) {
                        let foot = if floor { x.sea.sand(o.x.to) } else { size.1 };
                        assert!(o.r.to >= 8.0 && o.y.to < foot - 0.5 * o.r.to && o.y.to + o.r.to >= foot - 3.5, "{what}: {} is no stone at the bottom", o.id);
                    }
                }
            }
        }
    }
    /// A name without room is shortened with three dots at its end, never cut without a sign; the biggest of each level is
    /// always a bubble with a name, a paused one a stone with a name and its number. It stays as it is from reading to reading.
    #[test]
    fn a_long_name_is_shortened_and_the_biggest_is_always_there() {
        let g = Gfx::new().unwrap();
        let long = ["LanternMenuExperienceHost.exe", "Harbor Desktop Service.exe", "a program with a name of forty-eight letters.exe", "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"];
        let mut short = 0;
        for floor in [false, true] {
            for size in SIZES.into_iter().chain([(340.0, 140.0), (593.0, 142.0), (312.0, 111.33)]).filter(|s| s.1 >= 110.0) {
                for name in long {
                    for all in [false, true] {
                        let mut progs = some(60, 0.0);
                        progs[4].blocks = (0..6).map(|k| Block { key: format!("p4/{k}"), load: 0.002, kind: Kind::Paused, base: 8 }).collect();
                        let ids: HashSet<String> = water(&g, &progs, size, floor, false).big_ones(&progs).into_iter().map(|x| x.0.split('#').next().unwrap().to_string()).collect();
                        progs.iter_mut().filter(|p| all || ids.contains(&p.key)).for_each(|p| p.name = name.into());
                        let mut x = water(&g, &progs, size, floor, false);
                        let what = format!("floor {floor}, {size:?}, {name}, all {all}");
                        for (who, n) in x.big_ones(&progs) {
                            assert!(n.is_some(), "{what}: {who} has no bubble with a name");
                        }
                        let texts = |x: &Water| x.things.iter().filter(|o| o.a.to > 0.0).map(|o| (o.id.clone(), o.name.clone())).collect::<Vec<_>>();
                        for (o, n) in texts(&x).into_iter().filter_map(|(o, n)| Some((o, n?))) {
                            let p = progs.iter().find(|p| o.starts_with(&format!("{}#", p.key))).unwrap();
                            let begin = n.text.split("...").next().unwrap();
                            assert!(n.text.starts_with(&p.name) || n.text.contains("...") && p.name.starts_with(begin) && !begin.is_empty(), "{what}: {}", n.text);
                            assert!(o != id_of("p4", Level::Paused) || n.text.ends_with(" 6"), "{what}: {}", n.text);
                            assert!(measure(&g, &n.text, XS, true).0 <= n.w, "{what}: {} is wider than its room", n.text);
                            short += n.text.contains("...") as usize;
                        }
                        let was = texts(&x);
                        x.take(&g, &progs, R::new(10.0, 20.0, size.0, size.1), 1.0, 30.0, floor, false);
                        assert_eq!(texts(&x), was, "{what}: it stays");
                    }
                }
            }
        }
        assert!(short > 100, "{short}");
    }
    /// No bubble, with all it moves, is on another one or on a name, no name is on a name, and all is inside the picture.
    fn apart(x: &Water, what: &str) {
        let rooms = x.rooms();
        let near = |c: &(f32, f32, f32), b: &R| (c.0 - within(c.0, b.x, b.right())).hypot(c.1 - within(c.1, b.y, b.bottom())) < c.2;
        for (i, (id, _, c, name)) in rooms.iter().enumerate() {
            assert!(c.0 - c.2 >= 0.0 && c.0 + c.2 <= x.sea.w, "{what}: {id} is cut");
            assert!(name.is_none_or(|b| b.x >= 0.0 && b.right() <= x.sea.w && b.y >= 0.0 && b.bottom() <= x.sea.h), "{what}: the name of {id} is cut");
            for (other, _, d, title) in &rooms[i + 1..] {
                let far = (c.0 - d.0).hypot(c.1 - d.1) - c.2 - d.2;
                assert!(far >= 0.0, "{what}: {id} is on {other} by {far}");
                assert!(!name.is_some_and(|b| near(d, &b)) && !title.is_some_and(|b| near(c, &b)), "{what}: a name of {id}, {other} is on a bubble");
                assert!(!name.zip(*title).is_some_and(|(a, b)| a.meets(&b)), "{what}: the names of {id} and {other}");
            }
        }
    }
    fn at_level(key: &str, name: &str, count: usize, load: f32, l: Level) -> Prog {
        let (kind, base) = [(Kind::Left, 13), (Kind::Left, 8), (Kind::Left, 4), (Kind::Slowed, 8), (Kind::Paused, 8)][l as usize];
        Prog { key: key.into(), name: name.into(), blocks: (0..count).map(|k| Block { key: format!("{key}/{k}"), load: load / count as f32, kind, base }).collect(), ..Default::default() }
    }
    /// Two or three programs with these names in all pairs and triples of states, beside others of which one or more always
    /// go first, run as they like and are lowered: the biggest of each state there is has a bubble or a stone with a name.
    fn every_state_in(widths: impl Iterator<Item = u32>, floor: bool) {
        let g = Gfx::new().unwrap();
        let names = ["LanternBridgeService", "WWWWWWWWWWWW WWWWWW", "Harbor", "Ab"];
        let mut all: Vec<Vec<(Level, usize)>> = Vec::new();
        for (i, a) in Level::ALL.into_iter().enumerate() {
            for (j, b) in Level::ALL.into_iter().enumerate().skip(i + 1) {
                for n in 0..16 {
                    all.push(vec![(a, n % 4), (b, n / 4)]);
                }
                for c in Level::ALL.into_iter().skip(j + 1) {
                    all.extend((0..64).map(|n| vec![(a, n % 4), (b, n / 4 % 4), (c, n / 16)]));
                }
            }
        }
        let mut wide = Default::default();
        for w in widths {
            for (n, l) in all.iter().enumerate() {
                // (one of them has many processes, so its number stands at the stone)
                let mut progs: Vec<Prog> = l.iter().enumerate().map(|(i, (l, name))| at_level(&format!("n{i}"), names[*name], if (n + i) % 3 == 0 { 14 } else { 1 }, [0.06, 0.02, 0.004][(n + i) % 3], *l)).collect();
                for (i, (name, count, load, l)) in [("Editor", 6, 0.05, Level::Normal), ("Browser", 20, 0.06, Level::Normal), ("Node", 12, 0.03, Level::Normal), ("Mail", 1, 0.001, Level::Normal), ("Editor", 1, 0.003, Level::First), ("Node", 8, 0.01, Level::Lowered)].into_iter().enumerate() {
                    if i < 4 || n % 2 == 0 {
                        progs.push(at_level(&format!("o{i}"), name, count, load, l));
                    }
                }
                let size = if w < 500 { (w as f32 - 56.0, 140.0) } else { [(312.0, 290.0), (921.0, 155.0), (1240.0, 900.0)][w as usize % 3] };
                // (the widths of the names are the same in each of them)
                let mut x = Water { wide, ..Default::default() };
                x.take(&g, &progs, R::new(10.0, 20.0, size.0, size.1), 1.0, 5.0, floor, false);
                let what = || format!("floor {floor}, {w}, {size:?}, {:?}", l.iter().map(|(l, n)| (l.word(), names[*n])).collect::<Vec<_>>());
                for (who, name) in x.big_ones(&progs) {
                    let name = name.unwrap_or_else(|| panic!("{}: {who} has no bubble with a name", what()));
                    let begin = name.split("...").next().unwrap();
                    assert!(!name.contains("...") || begin.chars().count() >= 3, "{}: {who} is called {name}", what());
                }
                apart(&x, &what());
                wide = x.wide;
            }
        }
    }
    #[test]
    fn every_state_has_its_biggest_in_quiet_water() {
        every_state_in((320..=420).step_by(2).chain([1000]), false);
    }
    #[test]
    fn every_state_has_its_biggest_in_quiet_water_too() {
        every_state_in((321..=420).step_by(2).chain([1001]), false);
    }
    #[test]
    fn every_state_has_its_biggest_on_the_sea_floor() {
        every_state_in((320..=420).step_by(2).chain([1000]), true);
    }
    #[test]
    fn every_state_has_its_biggest_on_the_sea_floor_too() {
        every_state_in((321..=420).step_by(2).chain([1001]), true);
    }
    /// One that gets the biggest of its state is a bubble after a few readings, also when it is hardly bigger; at once when its
    /// state has none. Two that change places again and again change nothing.
    #[test]
    fn the_biggest_is_a_bubble_of_the_water_after_five_seconds() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            let r = R::new(10.0, 20.0, 312.0, 290.0);
            let with = |c: f32| vec![at_level("a", "Anna", 1, 0.02, Level::Slowed), at_level("b", "Bert", 1, 0.02, Level::Slowed), at_level("c", "Carl", 1, c, Level::Slowed), at_level("m", "Mail", 1, 0.01, Level::Normal)];
            let is = |x: &Water, k: &str, l: Level| x.things.iter().any(|o| o.id == id_of(k, l) && o.a.to > 0.0 && o.name.is_some());
            let mut x = water(&g, &with(0.001), (r.w, r.h), floor, false);
            assert!(is(&x, "a", Level::Slowed) && !is(&x, "c", Level::Slowed), "two bubbles are the most there are");
            for i in 1..12 {
                x.take(&g, &with(if i % 2 == 0 { 0.019 } else { 0.021 }), r, 1.0, 10.0 + 3.0 * i as f64, floor, false);
                assert!(!is(&x, "c", Level::Slowed), "{floor}: it changes at {i}");
            }
            x.take(&g, &with(0.0), r, 1.0, 50.0, floor, false);
            for (t, yes) in [(60.0, false), (63.0, false), (66.0, true), (69.0, true)] {
                x.take(&g, &with(0.031), r, 1.0, t, floor, false);
                assert_eq!(is(&x, "c", Level::Slowed), yes, "{floor}: after {} s", t - 60.0);
            }
            // (nobody was lowered: the first one is a bubble at once)
            let mut p = with(0.031);
            p.push(at_level("d", "Dora", 1, 0.0001, Level::Lowered));
            x.take(&g, &p, r, 1.0, 70.0, floor, false);
            assert!(is(&x, "d", Level::Lowered) && is(&x, "c", Level::Slowed));
        }
    }
    /// Many programs change at once, again and again, and get bigger and smaller: no bubble of the water touches another one
    /// or a name.
    fn touch(floor: bool, from: u32, n: u32) {
        let g = Gfx::new().unwrap();
        let sizes = [(312.0, 140.0), (312.0, 290.0), (921.0, 155.0), (340.0, 230.0)];
        for run in from..from + n {
            let size = sizes[run as usize % 4];
            let mut x = water(&g, &some(40, 0.0), size, floor, false);
            for i in 1..10 {
                let mut p = some(40, 0.0);
                for (k, p) in p.iter_mut().enumerate() {
                    let z = |n: u32| chance(&format!("{run} {i} {k}"), n);
                    let (kind, base) = [(Kind::Left, 13), (Kind::Left, 8), (Kind::Left, 4), (Kind::Slowed, 8), (Kind::Paused, 8)][(z(0) * 4.99) as usize];
                    let load = 0.2 * z(1).powi(4) / p.blocks.len() as f32;
                    p.blocks.iter_mut().for_each(|b| (b.kind, b.base, b.load) = (kind, base, load));
                }
                x.take(&g, &p, R::new(10.0, 20.0, size.0, size.1), 1.0, 10.0 + 3.0 * i as f64, floor, false);
                apart(&x, &format!("floor {floor}, {size:?}, run {run}, change {i}"));
            }
        }
    }
    #[test]
    fn nothing_touches_on_the_sea_floor_after_many_changes() {
        touch(true, 2000, 60);
    }
    #[test]
    fn nothing_touches_on_the_sea_floor_after_more_changes() {
        touch(true, 4080, 60);
    }
    #[test]
    fn nothing_touches_in_quiet_water_after_many_changes() {
        touch(false, 0, 60);
    }
    /// A reading never makes the window stutter: 150 programs in all states in a large picture, some with long names, take far
    /// less than one picture of the screen (16 ms; this check is not optimised code and allows for that). The worst is told.
    #[test]
    fn a_reading_of_the_water_is_quick() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            for size in [(1240.0, 900.0), (1816.0, 300.0), (312.0, 140.0)] {
                let mut x = Water::default();
                let mut ms: Vec<f64> = Vec::new();
                for i in 0..12 {
                    let mut p = some(150, 0.0);
                    for (k, p) in p.iter_mut().enumerate() {
                        let z = |n: u32| chance(&format!("{} {k}", i / 2), n);
                        let (kind, base) = [(Kind::Left, 13), (Kind::Left, 8), (Kind::Left, 4), (Kind::Slowed, 8), (Kind::Paused, 8)][(z(0) * 4.99) as usize];
                        p.blocks.iter_mut().for_each(|b| (b.kind, b.base) = (kind, base));
                        if k % 3 == 0 {
                            p.name = format!("A long name of a program {k}");
                        }
                    }
                    let from = std::time::Instant::now();
                    x.take(&g, &p, R::new(10.0, 20.0, size.0, size.1), 1.0, 10.0 + 3.0 * i as f64, floor, false);
                    ms.push(from.elapsed().as_secs_f64() * 1000.0);
                }
                ms.sort_by(f64::total_cmp);
                println!("floor {floor}, {size:?}: {:.1} ms in the middle, {:.1} ms at most", ms[6], ms[11]);
                assert!(ms[6] < if cfg!(debug_assertions) { 100.0 } else { 16.0 }, "floor {floor}, {size:?}: {ms:.1?}");
            }
        }
    }
    /// Every height and width there can be, also those between two points: none of them ends the program.
    #[test]
    fn no_size_is_too_odd() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            for i in 0..260 {
                let size = ([312.0, 340.0, 593.0, 921.0][i % 4], 20.0 + i as f32 * 1.0037);
                water(&g, &some(60, i as f32 * 0.01), size, floor, false);
            }
            // (every third of a point where the depths are narrowest)
            for i in 0..240 {
                water(&g, &some([16, 60][i % 2], 0.0), (312.0, 100.0 + i as f32 / 3.0), floor, false);
            }
        }
    }
    /// One that is paused while the picture is full sinks and is a stone with its name; it stays there, and the way back is one too.
    #[test]
    fn a_paused_one_always_gets_its_place() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            for size in [SIZES[0], SIZES[4], SIZES[6]] {
                let r = R::new(10.0, 20.0, size.0, size.1);
                for who in 0..6 {
                    let mut x = water(&g, &some(60, 0.0), size, floor, false);
                    let mut p = some(60, 0.0);
                    p[who].blocks.iter_mut().for_each(|b| b.kind = Kind::Paused);
                    x.take(&g, &p, r, 1.0, 20.0, floor, false);
                    let id = id_of(&p[who].key, Level::Paused);
                    let at = |x: &Water| x.things.iter().find(|o| o.id == id && o.a.to > 0.0).map(|o| (o.x.to, o.y.to, o.name.clone())).unwrap_or_else(|| panic!("{floor} {size:?} {who}: no stone"));
                    let was = at(&x);
                    assert!(was.2.is_some(), "{floor} {size:?} {who}: no name");
                    x.take(&g, &p, r, 1.0, 30.0, floor, false);
                    assert_eq!(at(&x), was);
                    x.take(&g, &some(60, 0.0), r, 1.0, 40.0, floor, false);
                    assert!(!x.things.iter().any(|o| o.id == id && o.a.to > 0.0));
                }
            }
        }
    }
    /// Readings that say nearly the same move nobody; one that says something else moves it without a jump.
    #[test]
    fn places_are_steady_and_nothing_jumps() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            for size in [SIZES[0], SIZES[3], SIZES[6]] {
                let r = R::new(10.0, 20.0, size.0, size.1);
                let mut x = water(&g, &some(60, 0.0), size, floor, false);
                let at = |x: &Water| {
                    let mut v: Vec<(String, i32, i32)> = x.rooms().iter().map(|r| (r.0.clone(), r.2 .0 as i32, r.2 .1 as i32)).chain(x.dots().iter().map(|d| (d.0.clone(), d.2 as i32, d.3 as i32))).collect();
                    v.sort();
                    v
                };
                let was = at(&x);
                for i in 1..20 {
                    x.take(&g, &some(60, 0.04 * (i as f32).sin()), r, 1.0, 5.0 + 3.0 * i as f64, floor, false);
                    // (in the waves a bubble is as high as its size says)
                    let moved: Vec<_> = at(&x).into_iter().zip(&was).filter(|(a, b)| !(a.0 == b.0 && a.1 == b.1 && (a.2 - b.2).abs() <= 1)).take(4).collect();
                    assert!(moved.is_empty(), "{floor} {size:?}: somebody moved at {i}: {moved:?}");
                }
                // one is lowered, one is slowed, one ends, one comes, one gets busy
                let mut p = some(60, 0.0);
                p[0].blocks.iter_mut().for_each(|b| b.base = 4);
                p[2].blocks.iter_mut().for_each(|b| b.kind = Kind::Slowed);
                p[6].blocks.iter_mut().for_each(|b| b.load = 0.3);
                p.remove(3);
                let mut new = p[4].clone();
                (new.key, new.blocks[0].key, new.blocks[0].load) = ("new".into(), "new/0".into(), 0.1);
                p.push(new);
                let t = 70.0;
                let before: HashMap<String, (f32, f32)> = x.keys().iter().map(|k| (x.bubble(&k.0).map_or(k.0.clone(), |b| b.0.into()), x.place(&k.0, t).unwrap())).map(|(k, r)| (k, (r.x + r.w / 2.0, r.y + r.h / 2.0))).collect();
                x.take(&g, &p, r, 1.0, t, floor, false);
                assert!(x.left(t) > 0.2 && x.left(t) < 4.0, "it is on its way: {}", x.left(t));
                for (k, _) in x.keys() {
                    let mid = |t: f64| x.place(&k, t).map(|r| (r.x + r.w / 2.0, r.y + r.h / 2.0)).unwrap();
                    let mut o = mid(t);
                    // (one program can be several bubbles: only one that is alone is looked for by its name)
                    if let Some((prog, _)) = x.bubble(&k).filter(|b| x.things.iter().filter(|o| o.prog == b.0).count() == 1) {
                        if let Some(b) = before.get(prog) {
                            assert!((o.0 - b.0).hypot(o.1 - b.1) < 1.5, "{floor} {size:?}: {k} jumps at once from {b:?} to {o:?}");
                        }
                    }
                    for i in 1..240 {
                        let n = mid(t + i as f64 / 60.0);
                        assert!((n.0 - o.0).hypot(n.1 - o.1) < 0.02 * size.0.max(size.1) + 2.5, "{floor} {size:?}: {k} jumps at {i}: {o:?} {n:?}");
                        o = n;
                    }
                }
            }
        }
    }
    /// Changes that follow each other faster than what was there is gone: every part still has a name of its own.
    #[test]
    fn quick_changes_give_every_part_its_own_name() {
        let g = Gfx::new().unwrap();
        let mut twice = vec![];
        for floor in [false, true] {
            for step in [0.05, 0.3, 0.5, 0.8] {
                let mut x = water(&g, &some(60, 0.0), SIZES[0], floor, false);
                for i in 1..40 {
                    let t = 20.0 + i as f64 * step;
                    let mut p = some(60, 0.0);
                    for (k, p) in p.iter_mut().enumerate() {
                        let z = chance(&format!("{floor}{step}{i}"), k as u32);
                        for (n, b) in p.blocks.iter_mut().enumerate().filter(|b| b.0 % 3 == 0 || z < 0.3) {
                            (b.kind, b.base) = [(Kind::Left, 8), (Kind::Left, 13), (Kind::Left, 4), (Kind::Slowed, 8), (Kind::Paused, 8)][((z * 50.0) as usize + n / 3) % 5];
                        }
                    }
                    p.retain(|p| chance(&p.key, 100 + i as u32) > 0.1);
                    x.take(&g, &p, R::new(10.0, 20.0, SIZES[0].0, SIZES[0].1), 1.0, t, floor, false);
                    let mut l: Vec<String> = x.parts(&g, C::S1, &Marks::default(), t).iter().map(|p| format!("{} {:x}", p.key, p.of)).collect();
                    l.sort();
                    twice.extend(l.windows(2).find(|x| x[0] == x[1]).map(|two| format!("floor {floor}, every {step} s, change {i}: {}", two[0])));
                }
            }
        }
        assert!(twice.is_empty(), "{} times: {twice:#?}", twice.len());
    }
    /// With "less motion" all stands, and it is at its place at once.
    #[test]
    fn less_motion_is_a_still_picture() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            let mut x = water(&g, &some(60, 0.0), SIZES[3], floor, true);
            x.take(&g, &some(40, 0.5), R::new(10.0, 20.0, SIZES[3].0, SIZES[3].1), 1.0, 9.0, floor, true);
            assert!(x.left(9.0) == 0.0 && x.due(9.0).is_none());
            for (k, _) in x.keys() {
                let p = |t: f64| x.place(&k, t).map(|r| [r.x, r.y, r.w].map(f32::to_bits));
                assert!(p(9.0).is_some() && p(9.0) == p(13.7));
            }
        }
    }
    /// What is seen under the pointer is what a press gets, bubbles and specks.
    #[test]
    fn a_press_gets_what_is_there() {
        let g = Gfx::new().unwrap();
        for floor in [false, true] {
            let x = water(&g, &some(60, 0.0), SIZES[0], floor, false);
            for (k, _) in x.keys() {
                let r = x.place(&k, 8.3).unwrap();
                let got = x.hit(r.x + r.w / 2.0, r.y + r.h / 2.0, 8.3).unwrap();
                assert!(got == k || x.bubble(&k).is_none(), "{k}: {got}");
            }
            assert!(x.hit(5.0, 5.0, 8.3).is_none());
        }
    }
}
