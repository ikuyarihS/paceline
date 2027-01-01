//! The tile "Programs": one field that all running programs share by the CPU they use over the last minute, none ever too
//! small to see. A block is one process; those of one program stand together under its name and their number ("node 31").
//! A block's colour is the state of its program, as on the orbit: blue is normal, with a light edge when it was moved to other
//! cores; gray is slowed or held back; dark with a pause mark is paused.
//!
//! It stays calm: a block keeps its neighbours. The order changes only when a program starts, ends, or uses clearly more or
//! less than when it got its place (`Line`); until then the blocks only grow and shrink where they are (`Shape`). What
//! changes runs once, softly (`Film`): a few pictures that fade into each other, so Windows' compositor can play them alone.
use super::choice::Tile;
use super::glide::{Layer, Pic, Track, TICK};
use super::ui::*;
use super::water::{Marks, Water};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

/// The smallest block, the gap between two with it.
const SMALL: f32 = 6.0;
/// The least room a program gets, in smallest blocks: the first of these with which all of them fit (a block can be longer
/// than wide, so the exact size is too little).
const LEAST: [f32; 4] = [1.25, 1.6, 2.0, 2.5];
/// What a process counts even when it does nothing: this part of the whole CPU.
const IDLE: f32 = 0.0006;
/// The last block when there is no room for all: "+n".
const REST_W: f32 = 34.0;
/// How long a change takes, seconds, and the pictures it is made of.
const FILM: f64 = 0.6;
const FRAMES: usize = 10;
/// A process's use is its average over this many seconds.
const MINUTE: f64 = 60.0;

/// What Paceline did to it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub enum Kind {
    #[default]
    Left,
    /// something was set that neither slows it nor helps it
    Changed,
    /// it goes before others: a higher priority
    Raised,
    /// moved to other cores
    Moved,
    /// slowed or held back
    Slowed,
    Paused,
}
impl Kind {
    pub fn word(self) -> &'static str {
        ["normal", "changed", "raised", "moved", "slowed", "paused"][self as usize]
    }
}
/// Who goes before whom: what Windows was told about a process (its base priority), or what Paceline did to it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub enum Level {
    First,
    #[default]
    Normal,
    Lowered,
    Slowed,
    Paused,
}
impl Level {
    pub const ALL: [Level; 5] = [Level::First, Level::Normal, Level::Lowered, Level::Slowed, Level::Paused];
    pub fn word(self) -> &'static str {
        ["first", "normal", "lowered", "slowed", "paused"][self as usize]
    }
    /// Slowed and paused win over the priority. A base priority of 0 is one that could not be read: normal.
    pub fn of(kind: Kind, base: i32) -> Level {
        match (kind, base) {
            (Kind::Paused, _) => Level::Paused,
            (Kind::Slowed, _) => Level::Slowed,
            (_, 9..) => Level::First,
            (_, 1..=6) => Level::Lowered,
            _ => Level::Normal,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    /// the same as long as it runs
    pub key: String,
    /// its part of the whole CPU now, 0 to 1
    pub load: f32,
    pub kind: Kind,
    /// its base priority in Windows; 0: not known
    pub base: i32,
}
impl Block {
    pub fn level(&self) -> Level {
        Level::of(self.kind, self.base)
    }
}
/// A program with its processes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prog {
    pub key: String,
    pub name: String,
    /// one of the background jobs
    pub job: bool,
    /// what was done to it and why; what else is to be said about it
    pub done: Vec<String>,
    pub note: String,
    /// its state as a whole, as the orbit shows it; None: the strongest of its blocks
    pub state: Option<Kind>,
    pub blocks: Vec<Block>,
}
impl Prog {
    fn load(&self) -> f32 {
        self.blocks.iter().map(|b| b.load).sum()
    }
    fn weight(&self) -> f32 {
        self.load() + IDLE * self.blocks.len() as f32
    }
    fn kind(&self) -> Kind {
        self.state.or_else(|| self.blocks.iter().map(|b| b.kind).max()).unwrap_or_default()
    }
    /// The level of most of its processes, the stronger one of two.
    fn level(&self) -> Level {
        match self.kind() {
            k @ (Kind::Slowed | Kind::Paused) => Level::of(k, 0),
            _ => Level::ALL.into_iter().max_by_key(|l| (self.blocks.iter().filter(|b| b.level() == *l).count(), *l)).unwrap_or_default(),
        }
    }
}
impl Prog {
    /// What is to be said about some of its processes: how many, how much of the CPU, what was done to them, and whether they
    /// go first or after others.
    fn says(&self, some: &[&Block], level: Option<Level>) -> Vec<String> {
        let (n, m) = (self.blocks.len(), some.len());
        let mut v = vec![if n == 1 { self.name.clone() } else if m == n { format!("{}, {n} processes", self.name) } else if m == 1 { format!("{}, one of {n} processes", self.name) } else { format!("{}, {m} of {n} processes", self.name) }, use_words(some.iter().map(|b| b.load).sum())];
        let changed = |l: &[&Block]| l.iter().filter(|b| b.kind != Kind::Left).count();
        let (here, all) = (changed(some), self.blocks.iter().filter(|b| b.kind != Kind::Left).count());
        if here > 0 {
            v.extend(self.done.iter().cloned());
            if here < m {
                v.push(format!("{here} of the {m} changed"));
            }
        } else if all > 0 {
            v.push(format!("Not changed. {all} of the {n} are"));
        }
        // what Windows was told, when it is not the usual
        let count = |l: Level| some.iter().filter(|b| b.level() == l).count();
        for (l, words) in [(Level::First, "First: its priority is above normal"), (Level::Lowered, "Lowered: its priority is below normal")] {
            match count(l) {
                0 => {}
                x if x == m || level == Some(l) => v.push(words.into()),
                x => v.push(format!("{}, for {x} of the {m}", words)),
            }
        }
        v.extend((!self.note.is_empty()).then(|| self.note.clone()));
        if v.len() == 2 {
            v.push("Normal: nothing of it is changed now".into());
        }
        v
    }
}
/// What the tile shows, from one reading of the programs (`ts`, over `secs` seconds).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub ts: f64,
    pub secs: f64,
    pub progs: Vec<Prog>,
    pub tile: Tile,
}

/// An order that keeps still: each key with the use it had when it got its place.
#[derive(Default, Clone, Debug)]
struct Line(Vec<(String, f32)>);
impl Line {
    /// True: somebody came, went or changed places.
    fn settle(&mut self, now: &[(String, f32)]) -> bool {
        let was: Vec<String> = self.0.iter().map(|x| x.0.clone()).collect();
        let use_of: HashMap<&str, f32> = now.iter().map(|x| (x.0.as_str(), x.1)).collect();
        // (a clear step: nearly twice or half of it, and more than a rounding of nothing)
        let clear = |old: f32, new: f32| new > old * 1.8 + 0.006 || new < old / 1.8 - 0.006;
        self.0.retain(|(k, v)| use_of.get(k.as_str()).is_some_and(|n| !clear(*v, *n)));
        let there: HashSet<String> = self.0.iter().map(|x| x.0.clone()).collect();
        let mut new: Vec<&(String, f32)> = now.iter().filter(|x| !there.contains(&x.0)).collect();
        new.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        for (k, v) in new {
            let i = self.0.iter().position(|x| x.1 < *v).unwrap_or(self.0.len());
            self.0.insert(i, (k.clone(), *v));
        }
        was.len() != self.0.len() || was.iter().zip(&self.0).any(|(a, b)| *a != b.0)
    }
}

/// How an area is cut: rows of so many, each one down the left side (true) or along the top of what is left.
type Rows = Vec<(usize, bool)>;
/// Boxes of these sizes that fill `a` whole and are as square as they can be. `rows`: cut as before.
fn cut(a: R, size: &[f32], rows: Option<&Rows>) -> (Vec<R>, Rows) {
    let all: f32 = size.iter().sum::<f32>().max(1e-6);
    let k = a.w * a.h / all;
    let (mut r, mut out, mut made, mut i) = (a, Vec::with_capacity(size.len()), Rows::new(), 0);
    while i < size.len() {
        let (n, down) = match rows.and_then(|x| x.get(made.len())) {
            Some(x) => *x,
            None => {
                let side = r.w.min(r.h).max(0.01);
                let (mut n, mut best, mut sum, mut lo, mut hi) = (1, f32::MAX, 0.0, f32::MAX, 0.0f32);
                for (j, s) in size[i..].iter().enumerate() {
                    let s = (s * k).max(1e-6);
                    (sum, lo, hi) = (sum + s, lo.min(s), hi.max(s));
                    let worst = (side * side * hi / (sum * sum)).max(sum * sum / (side * side * lo));
                    if worst > best {
                        break;
                    }
                    (best, n) = (worst, j + 1);
                }
                (n, r.w >= r.h)
            }
        };
        let row = &size[i..(i + n).min(size.len())];
        let sum: f32 = row.iter().sum::<f32>().max(1e-6);
        let last = i + n >= size.len();
        let thick = if last { if down { r.w } else { r.h } } else { sum * k / if down { r.h } else { r.w }.max(0.01) };
        let mut at = 0.0;
        for s in row {
            let f = s / sum;
            out.push(if down { R::new(r.x, r.y + at * r.h, thick, f * r.h) } else { R::new(r.x + at * r.w, r.y, f * r.w, thick) });
            at += f;
        }
        r = if down { R::new(r.x + thick, r.y, (r.w - thick).max(0.0), r.h) } else { R::new(r.x, r.y + thick, r.w, (r.h - thick).max(0.0)) };
        made.push((n, down));
        i += n;
    }
    (out, made)
}

/// The cut, kept while the order is: how many programs are shown, how they lie, how the blocks of each lie in it (None: it is
/// too small for that and is one block), and which of them have their name on them.
#[derive(Clone, Default, Debug, PartialEq)]
struct Shape {
    shown: usize,
    least: f32,
    outer: Rows,
    inner: Vec<Option<Rows>>,
    named: Vec<bool>,
}
/// A block where it lies, from the left top corner of the picture; or the name that stands over the blocks of a program.
#[derive(Clone, Debug, PartialEq)]
struct Cell {
    key: String,
    /// its program: the place in `Blocks::progs`
    of: usize,
    r: R,
    kind: Kind,
    level: Level,
    /// what is written in it, all of it or nothing
    label: String,
    tag: bool,
    /// how much of its top the name of its program covers: its pause mark stands under that
    under: f32,
}
fn lerp(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}
fn soft(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// From one picture of the tile to the next.
#[derive(Clone)]
struct Film {
    was: Rc<Vec<Cell>>,
    /// the programs of that picture
    progs: Rc<Vec<Prog>>,
    /// it began in the middle of another change, that many seconds after the start of that one: it goes on from what was seen then
    before: Option<(Rc<Film>, f64)>,
    /// every block is where it was among the others: it grows in place. Else the old picture fades into the new one
    same: bool,
    since: f64,
}
/// The blocks as they are SEEN at one moment, with their programs. `from`: where each one comes from, and how far it is.
#[derive(Clone, Copy)]
struct View<'a> {
    cells: &'a [Cell],
    progs: &'a [Prog],
    from: Option<(&'a [Cell], f32)>,
}
impl<'a> View<'a> {
    /// `s` seconds after the film began.
    fn of(cells: &'a [Cell], progs: &'a [Prog], film: Option<&'a Film>, s: f64) -> View<'a> {
        let still = View { cells, progs, from: None };
        let Some(f) = film else { return still };
        let k = soft((s / FILM) as f32);
        if f.same {
            View { from: Some((&f.was, k)), ..still }
        } else if k >= 0.5 {
            still
        } else {
            // (the old picture is still the one that is seen)
            let (b, s) = f.before.as_ref().map_or((None, 0.0), |b| (Some(&*b.0), b.1));
            View::of(&f.was, &f.progs, b, s)
        }
    }
    fn r(&self, i: usize) -> R {
        let r = self.cells[i].r;
        self.from.map_or(r, |(was, k)| between(was[i].r, r, k))
    }
    fn find(&self, key: &str) -> Option<usize> {
        self.cells.iter().position(|c| c.key == key && !c.tag)
    }
    /// It is one of the background jobs.
    fn job(&self, i: usize) -> bool {
        self.cells[i].key != REST && self.progs.get(self.cells[i].of).is_some_and(|p| p.job)
    }
}
fn between(a: R, b: R, k: f32) -> R {
    R::new(lerp(a.x, b.x, k), lerp(a.y, b.y, k), lerp(a.w, b.w, k), lerp(a.h, b.h, k))
}

/// The last block: the programs there is no room for.
const REST: &str = "rest";

#[derive(Default)]
pub struct Blocks {
    /// what the page was just built from, until it is laid out
    pub next: Option<Look>,
    /// its box on the page
    pub r: R,
    /// the order of the programs, and of the blocks of each
    line: Line,
    lines: HashMap<String, Line>,
    /// (when, over how long, its use): the last minute of each block
    seen: HashMap<String, VecDeque<(f64, f64, f32)>>,
    progs: Vec<Prog>,
    shape: Option<Shape>,
    cells: Rc<Vec<Cell>>,
    film: Option<Film>,
    /// the moment it is looked at: what is pointed at, pressed and read out goes by what is seen then
    pub at: f64,
    begun: bool,
    last: Look,
    /// how wide each name is
    wide: std::cell::RefCell<HashMap<String, f32>>,
    /// pixels per point, the colour of the tile under it, and what the pointer and the keyboard are on
    pub k: f32,
    pub bg: Option<C>,
    pub marks: Marks,
    /// the two looks with water
    water: Water,
}

impl Blocks {
    /// The new reading is in, for a picture in the box `r`. `still`: no film. True: it looks different now.
    pub fn take(&mut self, g: &Gfx, look: Look, r: R, t: f64, still: bool) -> bool {
        let moved = (r.w, r.h) != (self.r.w, self.r.h);
        let went = (r.x, r.y) != (self.r.x, self.r.y);
        self.r = r;
        // ("less motion" was switched, or the window went to a screen of another scale)
        let other_way = look.tile != Tile::Blocks && !self.water.is_for(self.k, still);
        if self.begun && !moved && !other_way && look == self.last {
            self.water.put(r, self.k);
            return went && self.wet();
        }
        let tile = std::mem::replace(&mut self.last, look.clone()).tile;
        let other_look = self.begun && tile != look.tile;
        let progs = std::mem::replace(&mut self.progs, look.progs);
        self.average(look.ts, look.secs);
        if self.order() || moved {
            self.shape = None;
        }
        if look.tile != Tile::Blocks {
            if other_look && tile == Tile::Blocks {
                self.water = Water::default();
            }
            self.water.take(g, &self.progs, r, self.k, t, look.tile == Tile::Floor, still);
            (self.cells, self.film, self.shape, self.at, self.begun) = (Default::default(), None, None, t, true);
            return true;
        }
        let was = self.cells.clone();
        let (cells, kept) = self.lay(g, R::new(0.0, 0.0, r.w, r.h));
        let same = kept && was.len() == cells.len() && was.iter().zip(&cells).all(|(a, b)| a.key == b.key);
        let bare = |c: &Cell| (c.r, c.kind, c.level, c.label.clone());
        let other = was.len() != cells.len() || was.iter().zip(&cells).any(|(a, b)| a.key != b.key || bare(a) != bare(b));
        if other {
            let before = self.film.take().filter(|f| t < f.since + FILM).map(|f| {
                let s = (t - f.since).max(0.0);
                (Rc::new(f), s)
            });
            let same = same && before.is_none();
            self.film = (self.begun && !still && !moved && !other_look).then(|| Film { was, progs: Rc::new(progs), before, same, since: t });
        }
        self.cells = Rc::new(cells);
        self.at = t;
        self.begun = true;
        if self.wide.borrow().len() > 2000 {
            self.wide.borrow_mut().clear();
        }
        other
    }
    /// The use of each process, averaged over the last minute.
    fn average(&mut self, ts: f64, secs: f64) {
        let keys: HashSet<&str> = self.progs.iter().flat_map(|p| &p.blocks).map(|b| b.key.as_str()).collect();
        self.seen.retain(|k, _| keys.contains(k.as_str()));
        for b in self.progs.iter_mut().flat_map(|p| &mut p.blocks) {
            let q = self.seen.entry(b.key.clone()).or_default();
            // (one that is paused uses nothing: it keeps the size it had before)
            if b.kind != Kind::Paused || q.is_empty() {
                // (the clock went back: what is ahead of it counts no more)
                q.retain(|x| x.0 <= ts);
                match q.back_mut() {
                    Some(x) if x.0 == ts => x.2 = b.load,
                    _ => q.push_back((ts, secs.clamp(0.1, MINUTE), b.load)),
                }
                while q.len() > 1 && q.front().is_some_and(|x| ts - x.0 >= MINUTE) {
                    q.pop_front();
                }
            }
            let all: f64 = q.iter().map(|x| x.1).sum();
            b.load = (q.iter().map(|x| x.1 * x.2 as f64).sum::<f64>() / all) as f32;
        }
    }
    /// Puts the programs, and the processes of each, in their order. True: it is another one than before.
    fn order(&mut self) -> bool {
        let mut other = self.line.settle(&self.progs.iter().map(|p| (p.key.clone(), p.weight())).collect::<Vec<_>>());
        self.lines.retain(|k, _| self.progs.iter().any(|p| p.key == *k));
        let place = |l: &Line| l.0.iter().enumerate().map(|(i, x)| (x.0.clone(), i)).collect::<HashMap<_, _>>();
        for p in &mut self.progs {
            let l = self.lines.entry(p.key.clone()).or_default();
            other |= l.settle(&p.blocks.iter().map(|b| (b.key.clone(), b.load)).collect::<Vec<_>>());
            let at = place(l);
            p.blocks.sort_by_key(|b| at[&b.key]);
        }
        let at = place(&self.line);
        self.progs.sort_by_key(|p| at[&p.key]);
        other
    }
    /// All the blocks in the box `a`; None: they do not fit when they are cut as `shape` says.
    fn cut_up(&self, g: &Gfx, a: R, shape: &Shape, fresh: bool) -> Option<(Vec<Cell>, Shape)> {
        let n = shape.shown;
        let rest = self.progs.len() - n;
        let full = if rest > 0 { R::new(a.x, a.y, a.w - REST_W, a.h) } else { a };
        let l = &self.progs[..n];
        // a floor for each, the rest by its use: what does nothing stays in sight
        let floor = (shape.least * SMALL * SMALL).min(full.w * full.h / n.max(1) as f32);
        let (sum, left) = (l.iter().map(|p| p.weight()).sum::<f32>().max(1e-9), full.w * full.h - floor * n as f32);
        let size: Vec<f32> = l.iter().map(|p| floor + left * p.weight() / sum).collect();
        let bad = |r: &R| r.w < SMALL - 0.01 || r.h < SMALL - 0.01 || !fresh && (r.w / r.h).max(r.h / r.w) > 7.0;
        let (rs, outer) = cut(full, &size, (!fresh).then_some(&shape.outer));
        if rs.iter().any(bad) {
            return None;
        }
        let mut made = Shape { shown: n, least: shape.least, outer, ..Default::default() };
        let (mut out, mut tags) = (Vec::with_capacity(n + 8), Vec::new());
        for (i, (p, r)) in l.iter().zip(rs).enumerate() {
            // a wider gap around the blocks that belong together
            let q = R::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0);
            let each: Vec<f32> = p.blocks.iter().map(|b| b.load + IDLE).collect();
            let was = shape.inner.get(i).cloned().flatten();
            let inner = if p.blocks.len() < 2 || !fresh && was.is_none() { None } else {
                let (rs, rows) = cut(q, &each, was.as_ref().filter(|_| !fresh));
                match (rs.iter().any(bad), fresh) {
                    (false, _) => Some((rs, rows)),
                    (true, true) => None,
                    (true, false) => return None,
                }
            };
            // its name, when there is room for all of it. (One that went for lack of room comes back only when there is some to
            // spare)
            let label = if p.blocks.len() > 1 { format!("{} {}", p.name, p.blocks.len()) } else { p.name.clone() };
            let spare = if fresh || shape.named.get(i).copied().unwrap_or(false) { 0.0 } else { 6.0 };
            let w = *self.wide.borrow_mut().entry(label.clone()).or_insert_with(|| measure(g, &label, XS, true).0);
            let (w, h) = (w, if inner.is_some() { 24.0 } else { 19.0 });
            let named = w + if inner.is_some() { 14.0 } else { 10.0 } + spare <= r.w && h + spare / 2.0 <= r.h;
            made.named.push(named);
            match inner {
                Some((rs, rows)) => {
                    let over = R::new(q.x + 2.0, q.y + 2.0, w + 8.0, 17.0);
                    out.extend(p.blocks.iter().zip(rs).map(|(b, r)| Cell { key: b.key.clone(), of: i, r, kind: b.kind, level: b.level(), label: String::new(), tag: false, under: if named && r.x < over.right() && r.y < over.bottom() { over.bottom() - r.y } else { 0.0 } }));
                    if named {
                        tags.push(Cell { key: format!("name {}", p.key), of: i, r: over, kind: Kind::Left, level: Level::Normal, label, tag: true, under: 0.0 });
                    }
                    made.inner.push(Some(rows));
                }
                None => {
                    // (one process, or too small to show each of them)
                    let key = if let [b] = &p.blocks[..] { b.key.clone() } else { p.key.clone() };
                    out.push(Cell { key, of: i, r, kind: p.kind(), level: p.level(), label: if named { label } else { String::new() }, tag: false, under: 0.0 });
                    made.inner.push(None);
                }
            }
        }
        if rest > 0 {
            out.push(Cell { key: REST.into(), of: n, r: R::new(a.right() - REST_W, a.y, REST_W, a.h), kind: Kind::Left, level: Level::Normal, label: format!("+{rest}"), tag: false, under: 0.0 });
        }
        out.extend(tags);
        Some((out, made))
    }
    /// All of them, the smallest programs as one block when there is no room for each. True: cut as before.
    fn lay(&mut self, g: &Gfx, a: R) -> (Vec<Cell>, bool) {
        if self.progs.is_empty() || a.w < 2.0 * REST_W || a.h < 2.0 * SMALL {
            return (vec![], true);
        }
        if let Some(s) = self.shape.take() {
            if let Some((c, s)) = self.cut_up(g, a, &s, false) {
                self.shape = Some(s);
                return (c, true);
            }
        }
        let most = |w: f32| (w * a.h / (LEAST[0] * SMALL * SMALL)) as usize;
        let mut n = if self.progs.len() <= most(a.w) { self.progs.len() } else { most(a.w - REST_W).max(1) };
        loop {
            for least in LEAST {
                if let Some((c, s)) = self.cut_up(g, a, &Shape { shown: n, least, ..Default::default() }, true) {
                    self.shape = Some(s);
                    return (c, false);
                }
            }
            if n <= 1 {
                return (vec![], false);
            }
            n = (n * 19 / 20).min(n - 1).max(1);
        }
    }
    /// Nobody saw how it came to this: it is as it will be.
    pub fn rest(&mut self) {
        self.film = None;
        self.water.rest();
    }
    /// What another picture under a cover would be for: who is there and at which level, not each new number.
    pub fn state(&self) -> u64 {
        number_of((format!("{:?}", self.last.tile), self.progs.iter().map(|p| (&p.key, p.blocks.iter().map(|b| (&b.key, format!("{:?} {:?}", b.kind, b.level()))).collect::<std::collections::BTreeMap<_, _>>())).collect::<std::collections::BTreeMap<_, _>>()))
    }
    /// It changes now.
    pub fn runs(&self, t: f64) -> bool {
        self.left(t) > 0.0
    }
    /// Seconds until it stands.
    pub fn left(&self, t: f64) -> f64 {
        if self.wet() {
            return self.water.left(t);
        }
        self.film.as_ref().map_or(0.0, |f| (f.since + FILM - t).max(0.0))
    }
    #[cfg(test)]
    pub fn progs(&self) -> &[Prog] {
        &self.progs
    }
    #[cfg(test)]
    pub fn water(&self) -> &super::water::Water {
        &self.water
    }
    /// It is one of the looks with water.
    pub fn wet(&self) -> bool {
        self.begun && self.last.tile != Tile::Blocks
    }
    pub fn tile(&self) -> Tile {
        self.last.tile
    }
    /// Seconds until the compositor needs a new plan of the water. None: it needs none.
    pub fn due(&self, t: f64) -> Option<f64> {
        self.wet().then(|| self.water.due(t)).flatten()
    }
    fn view(&self) -> View<'_> {
        let f = self.film.as_ref().filter(|_| self.runs(self.at));
        View::of(&self.cells, &self.progs, f, f.map_or(0.0, |f| (self.at - f.since).max(0.0)))
    }
    /// The block that is seen at a place of the page.
    pub fn hit(&self, x: f32, y: f32) -> Option<String> {
        if self.wet() {
            return self.water.hit(x, y, self.at);
        }
        let v = self.view();
        (0..v.cells.len()).find(|i| !v.cells[*i].tag && v.r(*i).has(x - self.r.x, y - self.r.y)).map(|i| v.cells[i].key.clone())
    }
    /// The block `by` further than this one (from none: the first, or the last), as the keyboard goes through the jobs, or
    /// through all the others.
    pub fn beside(&self, job: bool, key: Option<&str>, by: i32) -> Option<String> {
        let v = self.view();
        let l: Vec<String> = if self.wet() { self.water.keys().into_iter().filter(|x| x.1 == job).map(|x| x.0).collect() } else { (0..v.cells.len()).filter(|i| !v.cells[*i].tag && v.job(*i) == job).map(|i| v.cells[i].key.clone()).collect() };
        if l.is_empty() {
            return None;
        }
        let i = match key.and_then(|k| l.iter().position(|x| x == k)) {
            Some(i) => (i as i32 + by).min(l.len() as i32 - 1).max(0) as usize,
            None => if by < 0 { l.len() - 1 } else { 0 },
        };
        Some(l[i].clone())
    }
    /// Where it is seen on the page.
    pub fn place(&self, key: &str) -> Option<R> {
        if self.wet() {
            return self.water.place(key, self.at);
        }
        let v = self.view();
        v.find(key).map(|i| v.r(i)).map(|r| R::new(r.x + self.r.x, r.y + self.r.y, r.w, r.h))
    }
    /// The same where it will stand still: for the words about it.
    pub fn rests(&self, key: &str) -> Option<R> {
        if self.wet() { self.water.rests(key) } else { self.place(key) }
    }
    /// The program a block, a bubble or a speck is of.
    pub fn program(&self, key: &str) -> Option<String> {
        if self.wet() {
            return self.water.bubble(key).map(|x| x.0.to_string()).or_else(|| self.progs.iter().find(|p| p.blocks.iter().any(|b| b.key == key)).map(|p| p.key.clone()));
        }
        let v = self.view();
        v.find(key).filter(|_| key != REST).and_then(|i| v.progs.get(v.cells[i].of)).map(|p| p.key.clone())
    }
    /// It is one of the background jobs.
    pub fn is_job(&self, key: &str) -> bool {
        if self.wet() {
            return self.water.keys().iter().any(|x| x.0 == key && x.1);
        }
        let v = self.view();
        v.find(key).is_some_and(|i| v.job(i))
    }
    /// Where the jobs are, or all of it when there are none.
    pub fn jobs_box(&self) -> R {
        let v = self.view();
        let l: Vec<R> = if self.wet() { self.water.keys().iter().filter(|x| x.1).filter_map(|x| self.water.rests(&x.0)).map(|r| R::new(r.x - self.r.x, r.y - self.r.y, r.w, r.h)).collect() } else { (0..v.cells.len()).filter(|i| !v.cells[*i].tag && v.job(*i)).map(|i| v.r(i)).collect() };
        let all = l.into_iter().reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            R::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
        });
        all.map_or(self.r, |a| R::new(a.x + self.r.x, a.y + self.r.y, a.w, a.h))
    }
    /// What it is, how much of the CPU it uses, and what was done to it and why.
    pub fn words(&self, key: &str) -> Vec<String> {
        if self.wet() {
            let (p, l) = match self.water.bubble(key) {
                Some((p, l)) => (self.progs.iter().find(|x| x.key == p), Some(l)),
                None => (self.progs.iter().find(|x| x.blocks.iter().any(|b| b.key == key)), None),
            };
            let Some(p) = p else { return vec![] };
            let some: Vec<&Block> = p.blocks.iter().filter(|b| l.map_or(b.key == key, |l| b.level() == l)).collect();
            return if some.is_empty() { vec![] } else { p.says(&some, l) };
        }
        let v = self.view();
        let Some(c) = v.find(key).map(|i| &v.cells[i]) else { return vec![] };
        let progs = v.progs;
        if key == REST {
            let l = &progs[c.of.min(progs.len())..];
            let changed = l.iter().filter(|p| p.kind() != Kind::Left).count();
            let mut v = vec![format!("{} smaller programs", l.len()), use_words(l.iter().map(|p| p.load()).sum())];
            v.extend((changed > 0).then(|| format!("{changed} of them changed")));
            return v;
        }
        let Some(p) = progs.get(c.of) else { return vec![] };
        match p.blocks.iter().find(|b| b.key == key) {
            Some(b) => p.says(&[b], None),
            None => p.says(&p.blocks.iter().collect::<Vec<_>>(), None),
        }
    }

    // ---------- drawing ----------

    /// The picture `s` seconds after the film began, from the left top corner (x, y); `a`: how much of it is there.
    fn frame(c: &Canvas, cells: &[Cell], film: Option<&Film>, s: f64, (x, y): (f32, f32), a: f32) {
        let k = soft((s / FILM) as f32);
        match film {
            Some(f) if f.same => f.was.iter().zip(cells).for_each(|(o, b)| b.draw(c, between(o.r, b.r, k), x, y, a, Some((o, k)))),
            Some(f) => {
                cells.iter().for_each(|b| b.draw(c, b.r, x, y, k * a, None));
                let (o, s) = f.before.as_ref().map_or((None, 0.0), |b| (Some(&*b.0), b.1));
                Self::frame(c, &f.was, o, s, (x, y), (1.0 - k) * a);
            }
            None => cells.iter().for_each(|b| b.draw(c, b.r, x, y, a, None)),
        }
    }
    /// Draws it as it is at the time `t`.
    pub fn paint(&self, c: &Canvas, t: f64) {
        if self.wet() {
            return self.water.paint(c, self.bg.unwrap_or(C::S1), &self.marks, t);
        }
        let f = self.film.as_ref().filter(|f| t < f.since + FILM);
        if self.cells.is_empty() {
            c.frame(self.r, 3.0, C::Line, 1.0);
        }
        Self::frame(c, &self.cells, f, f.map_or(0.0, |f| t - f.since), (self.r.x, self.r.y), 1.0);
    }
    /// The block that is pointed at, and what the keyboard is on: all of it, or the jobs in it (true).
    pub fn paint_mark(&self, c: &Canvas, on: Option<&str>, focus: Option<bool>) {
        // (in the water the marks go with the bubbles)
        if self.wet() {
            if focus.is_some() {
                c.frame(self.r.grown(4.0), 5.0, C::Acc, 2.0);
            }
            return;
        }
        let v = self.view();
        for r in (0..v.cells.len()).filter(|i| focus == Some(true) && !v.cells[*i].tag && v.job(*i)).map(|i| v.r(i)) {
            c.frame(R::new(r.x + self.r.x, r.y + self.r.y, r.w, r.h).grown(0.5), 3.0, C::T1, 1.0);
        }
        if focus.is_some() {
            c.frame(self.r.grown(4.0), 5.0, C::Acc, 2.0);
        }
        if let Some(r) = on.and_then(|k| self.place(k)) {
            c.frame(r.grown(1.0), 3.0, C::T1, 2.5);
        }
    }
    /// The same as pictures for the compositor, over a tile of the colour `bg`: the film is played by it alone.
    pub fn layers(&self, g: &Gfx, dpi: f32, dark: bool, bg: C, t: f64, go: bool) -> Vec<Layer> {
        let r = self.r;
        if r.w < 1.0 || r.h < 1.0 {
            return vec![];
        }
        if self.wet() {
            return self.water.layers(g, dpi, dark, bg, &self.marks, t, go);
        }
        let film = self.film.clone().filter(|f| go && t < f.since + FILM);
        let kinds: Vec<_> = self.cells.iter().map(|c| (&c.key, [c.r.x, c.r.y, c.r.w, c.r.h].map(f32::to_bits), (c.kind, c.level), &c.label)).collect();
        let own = number_of((kinds, dpi.to_bits(), dark, bg, [r.x, r.y, r.w, r.h].map(f32::to_bits)));
        let picture = |j: usize| {
            let (cells, film) = (self.cells.clone(), film.clone().filter(|_| j < FRAMES));
            let of = match &film {
                Some(f) => number_of((own, j, f.since.to_bits())),
                None => own,
            };
            super::orbit::face(of, dpi, dark, r, move |c| {
                c.fill(r.grown(2.0), bg);
                if cells.is_empty() {
                    c.frame(r, 3.0, C::Line, 1.0);
                }
                Self::frame(c, &cells, film.as_ref(), FILM * j as f64 / FRAMES as f64, (r.x, r.y), 1.0);
            })
        };
        let one = |j: usize, a: Track| {
            let (pic, mid): (Pic, (f32, f32)) = picture(j);
            Layer { key: format!("blocks {j} {:x}", pic.of), pic, mid, x: Track::still(0.0), y: Track::still(0.0), turn: Track::still(0.0), size: Track::still(1.0), a, cut: None, clip: None }
        };
        let Some(f) = &film else { return vec![one(FRAMES, Track::still(1.0))] };
        // each picture comes in over the one before it while the time between them goes by
        (0..=FRAMES).map(|j| {
            let step = FILM / FRAMES as f64;
            let from = f.since + (j as f64 - 1.0) * step;
            let a = if j == 0 {
                Track::still(1.0)
            } else {
                let n = (FILM / TICK) as usize + 2;
                Track::fit(f.since, &(0..n).map(|i| ((f.since + i as f64 * TICK - from) / step).clamp(0.0, 1.0) as f32).collect::<Vec<_>>(), 0.01)
            };
            one(j, a)
        }).collect()
    }
    #[cfg(test)]
    pub fn boxes(&self) -> Vec<(String, R, Kind)> {
        self.cells.iter().filter(|c| !c.tag).map(|c| (c.key.clone(), c.r, c.kind)).collect()
    }
    #[cfg(test)]
    pub fn labels(&self) -> Vec<(String, R, usize)> {
        self.cells.iter().filter(|c| !c.label.is_empty()).map(|c| (c.label.clone(), c.r, self.progs.get(c.of).map_or(0, |p| p.blocks.len()))).collect()
    }
}
fn use_words(load: f32) -> String {
    let p = load * 100.0;
    if p >= 0.95 { format!("{p:.0}% of the CPU over the last minute") } else if p >= 0.05 { "under 1% of the CPU over the last minute".into() } else { "no CPU use over the last minute".into() } // plain: a program's part, no reading of the PC
}
/// What a state looks like: its colour, what is written on it, and the line around it.
pub fn colours(k: Kind) -> (C, C, Option<C>) {
    match k {
        Kind::Left => (C::Run, C::OnRun, None),
        Kind::Changed | Kind::Raised | Kind::Moved => (C::Run, C::OnRun, Some(C::OnHeld)),
        Kind::Slowed => (C::Slow, C::OnRun, None),
        Kind::Paused => (C::Held, C::OnHeld, Some(C::Edge)),
    }
}
/// Where the line around it goes. A light one has some of the blue outside it: on a light page it is seen too.
pub fn rim(k: Kind, r: R) -> R {
    if matches!(k, Kind::Changed | Kind::Raised | Kind::Moved) && r.w.min(r.h) >= 9.0 { r.grown(-1.5) } else { r }
}
/// The colours of the blocks: those of the water, and nothing around the ones that are lowered. Paused is as on the orbit.
pub fn tones(l: Level) -> (C, C, Option<C>) {
    if l == Level::Paused {
        return colours(Kind::Paused);
    }
    let (a, b, c) = super::water::colours(l);
    (a, b, c.filter(|_| l != Level::Lowered))
}
impl Cell {
    /// `a`: how much of it is there; `was`: what it was before, and how far it is on the way from that.
    fn draw(&self, c: &Canvas, r: R, x: f32, y: f32, a: f32, was: Option<(&Cell, f32)>) {
        if a <= 0.0 {
            return;
        }
        let word = |t: &str| (!t.is_empty()).then(|| c.word(t, XS, self.key != REST));
        if self.tag {
            // on a ground of its own: it is read over every colour
            let r = R::new(r.x + x, r.y + y, r.w, r.h);
            c.round_a(r, 4.0, C::Bg, 0.85 * a);
            if let Some(l) = word(&self.label) {
                c.layout_a(&l, r.x + 4.0, r.y + (r.h - Gfx::size(&l).1) / 2.0, C::T1, a);
            }
            return;
        }
        // one point between two blocks
        let r = R::new(r.x + x + 0.5, r.y + y + 0.5, r.w - 1.0, r.h - 1.0);
        let (mut fill, mut ink, _) = tones(self.level);
        // (what it was goes as what it is comes: the line around it, the pause mark, the name)
        let mut states = [(self.level, 1.0), (Level::Normal, 0.0)];
        let mut names = [(&self.label, 1.0), (&self.label, 0.0)];
        if let Some((o, p)) = was {
            if o.level != self.level {
                let old = tones(o.level);
                (fill, ink) = (blend(old.0, fill, p, c.dark), blend(old.1, ink, p, c.dark));
                states = [(self.level, p), (o.level, 1.0 - p)];
            }
            if o.label != self.label {
                names = [(&self.label, p), (&o.label, 1.0 - p)];
            }
        }
        let round = (r.w.min(r.h) / 4.0).clamp(1.0, 3.0);
        c.round_a(r, round, fill, a);
        for (k, much) in states {
            if let Some(e) = tones(k).2.filter(|_| much > 0.0) {
                c.frame_a(r, round, e, 1.25, much * a);
            }
        }
        let mut room = R::new(r.x, r.y + self.under, r.w, r.h - self.under);
        for (t, much) in names {
            let Some(l) = word(t).filter(|_| much > 0.0) else { continue };
            let (w, h) = Gfx::size(&l);
            // (the number of the rest stands in its middle, a name in the corner)
            let at = if self.key == REST { (r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0) } else { (r.x + 5.0, r.y + 1.0) };
            c.layout_a(&l, at.0, at.1, ink, much * a);
            room = R::new(r.x, r.y + h, r.w, r.h - h);
        }
        // paused is said by its mark too, not by the colour alone
        let size = room.w.min(room.h);
        for (_, much) in states.iter().filter(|s| s.0 == Level::Paused && s.1 > 0.0 && size >= 8.0) {
            super::orbit::pause_a(c, room.x + room.w / 2.0, room.y + room.h / 2.0, (size * 0.62).min(14.0), much * a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const NAMES: [&str; 5] = ["Brave", "Node", "A program with a long name", "Windows", "X"];
    /// `n` programs, every tenth with many processes, `changed` of them changed; the use falls from the first to the last.
    fn crowd(n: usize, changed: usize, noise: impl Fn(usize) -> f32) -> Vec<Prog> {
        (0..n).map(|i| {
            let kind = if i * 7 % n.max(1) < changed { [Kind::Slowed, Kind::Moved, Kind::Paused][i % 3] } else { Kind::Left };
            let many = if i % 10 == 1 { 2 + i % 30 } else { 1 };
            let load = 0.12 / (1.0 + i as f32).powf(1.3) * noise(i) / many as f32;
            Prog { key: format!("p{i}"), name: NAMES[i % 5].into(), job: i % 10 == 1, blocks: (0..many).map(|j| Block { key: format!("p{i}/{j}"), load, kind, base: 8 }).collect(), ..Default::default() }
        }).collect()
    }
    fn blocks(g: &Gfx, progs: Vec<Prog>, w: f32, h: f32) -> Blocks {
        let mut b = Blocks::default();
        b.take(g, Look { ts: 1.0, secs: 8.0, progs, tile: Tile::Blocks }, R::new(10.0, 20.0, w, h), 0.0, false);
        b
    }
    fn check(b: &Blocks, what: &str) {
        let l = b.boxes();
        for (n, x) in l.iter().enumerate() {
            assert!(x.1.w - 1.0 >= 4.9 && x.1.h - 1.0 >= 4.9, "{what}: {} is {:?}", x.0, x.1);
            assert!(x.1.x >= -0.1 && x.1.right() <= b.r.w + 0.1 && x.1.y >= -0.1 && x.1.bottom() <= b.r.h + 0.1, "{what}: {} {:?} is outside", x.0, x.1);
            for y in &l[n + 1..] {
                let (w, h) = (x.1.right().min(y.1.right()) - x.1.x.max(y.1.x), x.1.bottom().min(y.1.bottom()) - x.1.y.max(y.1.y));
                assert!(w < 0.05 || h < 0.05, "{what}: {} lies on {}: {:?} {:?}", x.0, y.0, x.1, y.1);
            }
        }
    }
    /// 1 to 400 programs, none to all of them changed, in a wide and a narrow tile: they fill it, none lies on another one or
    /// is too small to see, and none is left out.
    #[test]
    fn the_blocks_fill_the_tile_and_never_overlap() {
        let g = Gfx::new().unwrap();
        for (w, h) in [(312.0, 74.0), (312.0, 44.0), (276.0, 96.0), (780.0, 74.0)] {
            for n in [0, 1, 3, 14, 129, 400] {
                for changed in [0, 1, 14, 60, n] {
                    let b = blocks(&g, crowd(n, changed.min(n), |_| 1.0), w, h);
                    let what = format!("{n} programs, {changed} changed in {w}x{h}");
                    check(&b, &what);
                    let there: HashSet<usize> = b.cells.iter().filter(|c| c.key != REST).map(|c| c.of).collect();
                    let hidden: usize = b.words(REST).first().map_or(0, |w| w.split(' ').next().unwrap().parse().unwrap());
                    assert_eq!(there.len() + hidden, n, "{what}");
                    assert!(n > 129 || hidden == 0 || h < 50.0, "{what}: {hidden} hidden");
                    // (but for the gap around the blocks that stand together)
                    let filled: f32 = b.boxes().iter().map(|x| x.1.w * x.1.h).sum();
                    assert!(n == 0 || filled > 0.9 * w * h && filled <= w * h + 1.0, "{what}: {filled} of {}", w * h);
                }
            }
        }
    }
    /// A name is there whole or not at all, says how many there are, and never covers the only block of its program.
    #[test]
    fn a_name_is_never_cut_and_never_hides_its_only_block() {
        let g = Gfx::new().unwrap();
        for (w, h) in [(312.0, 74.0), (276.0, 96.0), (780.0, 74.0)] {
            let b = blocks(&g, crowd(129, 14, |_| 1.0), w, h);
            let l = b.labels();
            assert!(!l.is_empty() && (w < 700.0 || l.len() >= 3 && l.iter().any(|x| x.0 == "Node 3")), "{l:?}");
            for c in b.cells.iter().filter(|c| !c.label.is_empty()) {
                assert!(measure(&g, &c.label, XS, true).0 + 5.0 <= c.r.w && c.r.right() <= w + 0.1 && c.r.bottom() <= h + 0.1, "{}: {:?}", c.label, c.r);
                if c.tag {
                    let mine: Vec<&Cell> = b.cells.iter().filter(|x| !x.tag && x.of == c.of).collect();
                    assert!(mine.len() > 1 && mine.iter().all(|x| c.r.right() <= mine.iter().map(|m| m.r.right()).fold(0.0, f32::max) + 0.1 || x.r.w > 0.0));
                    assert!(mine.iter().any(|x| !x.r.meets(&c.r) || x.r.bottom() > c.r.bottom() + 2.0), "{} hides all of it", c.label);
                }
            }
        }
    }
    #[test]
    fn a_block_is_as_big_as_its_use_and_shows_what_was_done() {
        let g = Gfx::new().unwrap();
        let area = |b: &Blocks, i: usize| b.cells.iter().filter(|c| !c.tag && c.of == i).map(|c| c.r.w * c.r.h).sum::<f32>();
        let b = blocks(&g, crowd(129, 0, |_| 1.0), 312.0, 74.0);
        assert!(area(&b, 0) > 1.7 * area(&b, 2) && area(&b, 2) > area(&b, 6) && area(&b, 100) >= 36.0);
        let lit = |n| blocks(&g, crowd(129, n, |_| 1.0), 312.0, 74.0).cells.iter().filter(|c| !c.tag && c.kind != Kind::Left).map(|c| c.of).collect::<HashSet<_>>().len();
        assert_eq!([0, 1, 7, 14, 60, 129].map(lit), [0, 1, 7, 14, 60, 129]);
        assert_eq!(b.words("p0/0"), ["Brave", "12% of the CPU over the last minute", "Normal: nothing of it is changed now"]);
        assert!(b.is_job("p1/0") && !b.is_job("p0/0"));
    }
    /// 60 readings with a use that jumps about by nearly half: no block changes places, and the sizes go softly. A program that
    /// works hard for good moves forward once, never back and forth.
    #[test]
    fn noisy_readings_move_no_block() {
        let g = Gfx::new().unwrap();
        let mut b = Blocks::default();
        let r = R::new(0.0, 0.0, 312.0, 74.0);
        let mut seed = 7u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16 & 0x7fff) as f32 / 32768.0
        };
        let mut take = |b: &mut Blocks, i: usize, more: f32| {
            let v: Vec<f32> = (0..129).map(|_| 0.6 + 0.8 * rnd()).collect();
            let mut l = crowd(129, 14, |i| v[i]);
            l[90].blocks[0].load += more;
            b.take(&g, Look { ts: 8.0 * i as f64, secs: 8.0, progs: l, tile: Tile::Blocks }, r, 8.0 * i as f64, false);
            b.boxes().into_iter().map(|x| x.0).collect::<Vec<_>>()
        };
        // (its first minute is still being averaged)
        (0..8).for_each(|i| drop(take(&mut b, i, 0.0)));
        let first = take(&mut b, 8, 0.0);
        let mut cuts = 0;
        for i in 9..69 {
            assert_eq!(take(&mut b, i, 0.0), first, "reading {i}");
            check(&b, "noise");
            cuts += b.film.as_ref().is_some_and(|f| !f.same && f.since == 8.0 * i as f64) as usize;
        }
        assert!(cuts <= 4, "the blocks were cut anew {cuts} times");
        let mut places = vec![];
        for i in 69..100 {
            take(&mut b, i, 0.3);
            places.push(b.progs.iter().position(|p| p.key == "p90").unwrap());
        }
        assert!(places.windows(2).all(|w| w[1] <= w[0]) && places[30] == 0 && places[8..].iter().all(|p| *p == 0), "{places:?}");
    }
    /// A pause of the window: the old minute counts no more. On and off in turns is half of it. A paused program keeps its size.
    #[test]
    fn the_last_minute_and_a_pause() {
        let g = Gfx::new().unwrap();
        let r = R::new(0.0, 0.0, 300.0, 74.0);
        let mut b = Blocks::default();
        let one = |load: f32, kind: Kind| vec![Prog { key: "a".into(), blocks: vec![Block { key: "a/1".into(), load, kind, base: 8 }], ..Default::default() }, Prog { key: "b".into(), blocks: vec![Block { key: "b/1".into(), load: 0.1, ..Default::default() }], ..Default::default() }];
        let use_ = |b: &Blocks| b.progs.iter().find(|p| p.key == "a").unwrap().load();
        let mut t = 0.0;
        let mut take = |b: &mut Blocks, step: f64, load: f32, kind: Kind| {
            t += step;
            b.take(&g, Look { ts: t, secs: step, progs: one(load, kind), tile: Tile::Blocks }, r, t, false);
        };
        (0..8).for_each(|_| take(&mut b, 8.0, 0.5, Kind::Left));
        take(&mut b, 3600.0, 0.0, Kind::Left);
        assert_eq!(use_(&b), 0.0);
        (0..20).for_each(|i| take(&mut b, 8.0, if i % 2 == 0 { 0.6 } else { 0.0 }, Kind::Left));
        assert!((use_(&b) - 0.3).abs() < 0.05, "{}", use_(&b));
        let (was, size) = (use_(&b), b.place("a/1").unwrap());
        (0..40).for_each(|_| take(&mut b, 8.0, 0.0, Kind::Paused));
        let now = b.place("a/1").unwrap();
        assert!(use_(&b) == was && (now.w * now.h - size.w * size.h).abs() < 60.0, "{size:?} {now:?}");
        (0..8).for_each(|_| take(&mut b, 8.0, 0.0, Kind::Left));
        assert_eq!(use_(&b), 0.0);
    }
    /// While it changes, what is pointed at and pressed is what is seen: the old blocks at first, then the new ones, each where it
    /// is on its way. A job that ended is still one as long as it is seen. A change in the middle of another goes on from there.
    #[test]
    fn what_is_seen_is_what_is_pressed() {
        let g = Gfx::new().unwrap();
        let mut b = Blocks::default();
        let r = R::new(0.0, 0.0, 312.0, 74.0);
        let look = |ts: f64, progs| Look { ts, secs: 60.0, progs, tile: Tile::Blocks };
        let all = || crowd(40, 0, |_| 1.0);
        b.take(&g, look(1.0, all()), r, 10.0, false);
        let at = |b: &mut Blocks, t: f64, k: &str| {
            b.at = t;
            b.place(k).map(|r| (b.hit(r.x + r.w / 2.0, r.y + r.h / 2.0), b.is_job(k), b.words(k)[0].clone()))
        };
        let job = at(&mut b, 10.0, "p1/0").unwrap();
        assert_eq!((job.0.as_deref(), job.1, job.2.as_str()), (Some("p1/0"), true, "Node, one of 3 processes"));
        // it ends
        b.take(&g, look(61.0, all().into_iter().filter(|p| p.key != "p1").collect()), r, 20.0, false);
        assert!(!b.film.as_ref().unwrap().same && at(&mut b, 20.1, "p1/0") == Some(job));
        assert!(at(&mut b, 20.5, "p1/0").is_none() && at(&mut b, 20.5, "p0/0").unwrap().0.as_deref() == Some("p0/0"));
        // the same blocks grow where they are
        let less = |k: f32| all().into_iter().filter(|p| p.key != "p1").map(|mut p| { if p.key == "p0" { p.blocks[0].load *= k; } p }).collect::<Vec<_>>();
        b.take(&g, look(121.0, less(0.8)), r, 30.0, false);
        assert!(b.film.as_ref().unwrap().same);
        let wide = |b: &mut Blocks, t: f64| {
            b.at = t;
            b.place("p0/0").map(|r| r.w * r.h).unwrap()
        };
        let v = [30.0, 30.3, 30.7].map(|t| wide(&mut b, t));
        assert!(v[0] > v[1] + 5.0 && v[1] > v[2] + 5.0, "{v:?}");
        // and once more before they are there
        b.take(&g, look(181.0, less(0.9)), r, 40.0, false);
        let there = wide(&mut b, 40.3);
        b.take(&g, look(241.0, less(0.6)), r, 40.3, false);
        let f = b.film.as_ref().unwrap();
        assert!(!f.same && f.before.as_ref().is_some_and(|x| (x.1 - 0.3).abs() < 1e-6));
        assert!((wide(&mut b, 40.3) - there).abs() < 0.01 && !b.runs(41.0));
    }
    /// The film: it starts as the old picture, ends as the new one, and is over after its time.
    #[test]
    fn a_change_runs_once_and_ends() {
        let g = Gfx::new().unwrap();
        let mut b = Blocks::default();
        let r = R::new(0.0, 0.0, 312.0, 74.0);
        let look = |ts: f64, changed| Look { ts, secs: 8.0, progs: crowd(40, changed, |_| 1.0), tile: Tile::Blocks };
        b.take(&g, look(1.0, 0), r, 10.0, false);
        assert!(!b.runs(10.0) && b.layers(&g, 96.0, true, C::S1, 10.0, true).len() == 1, "the first picture is just there");
        b.take(&g, look(9.0, 14), r, 20.0, false);
        assert!(b.runs(20.1) && !b.runs(21.0) && b.film.as_ref().unwrap().same, "each stays where it is");
        let l = b.layers(&g, 96.0, true, C::S1, 20.0, true);
        let sum = |t: f64| l.iter().skip(1).map(|x| x.a.at(t)).sum::<f32>();
        assert_eq!(l.len(), FRAMES + 1);
        assert!(sum(20.0) < 0.05 && (sum(20.0 + FILM + 0.05) - FRAMES as f32).abs() < 0.05);
        // even at 60 pictures a second every step is a small one
        assert!((0..60).all(|i| (sum(20.0 + i as f64 / 60.0) - sum(20.0 + (i + 1) as f64 / 60.0)).abs() < 0.45));
        assert_eq!(b.layers(&g, 96.0, true, C::S1, 21.0, true).len(), 1);
        b.take(&g, look(9.0, 14), r, 22.0, false);
        assert!(!b.runs(22.0), "the same reading again changes nothing");
        b.take(&g, look(17.0, 0), r, 30.0, true);
        assert!(!b.runs(30.0), "less motion: no film");
    }
}
