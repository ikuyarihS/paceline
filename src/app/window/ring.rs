//! What stands around the orbit. The user chooses (Settings, or the control under the orbit), the choice is kept in
//! data\app.json, and only the chosen one is worked out, read and drawn:
//!
//! - nothing: all inside is larger;
//! - four gauges for what the page does not show elsewhere: the graphics card, its heat, the CPU's heat, the disk;
//! - one gauge for whatever is fullest now, with its name;
//! - the last things Paceline did, in words, the newest at the top.
use super::blocks::Kind;
use super::ui::*;
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Ring {
    Nothing,
    #[default]
    Gauges,
    Fullest,
    Actions,
}
/// Each choice: its name in app.json, what it is called, and what it shows.
pub const ALL: [(Ring, &str, &str, &str); 4] = [
    (Ring::Gauges, "gauges", "Four gauges", "Graphics, disk and both temperatures. Amber when high, a hot one red."),
    (Ring::Fullest, "fullest", "The fullest part", "One gauge for whatever is fullest now: CPU, memory, graphics or disk."),
    (Ring::Actions, "actions", "Last actions", "What Paceline did last, in words, the newest at the top. Press one to see why."),
    (Ring::Nothing, "nothing", "Nothing", "No outer ring. Everything inside is larger."),
];
pub const KEY: &str = "orbitRing";
impl Ring {
    fn at(self) -> usize {
        ALL.iter().position(|x| x.0 == self).unwrap_or(0)
    }
    pub fn name(self) -> &'static str {
        ALL[self.at()].2
    }
    pub fn says(self) -> &'static str {
        ALL[self.at()].3
    }
    /// From app.json; anything else is the first choice.
    pub fn read(o: Option<&serde_json::Value>) -> Ring {
        o.and_then(|o| o[KEY].as_str()).and_then(|k| ALL.iter().find(|x| x.1 == k)).map_or(Ring::default(), |x| x.0)
    }
    /// It has a gauge of the disk: only then is it read.
    pub fn needs_disk(self) -> bool {
        matches!(self, Ring::Gauges | Ring::Fullest)
    }
}
/// The choice that is on show, for the reader thread (data.rs).
static NOW: AtomicU8 = AtomicU8::new(0);
pub fn show(r: Ring) {
    NOW.store(r.at() as u8, SeqCst);
}
pub fn shown() -> Ring {
    ALL[NOW.load(SeqCst) as usize % ALL.len()].0
}

/// One gauge. No `value`: the PC does not say.
#[derive(Clone, PartialEq, Debug)]
pub struct Dial {
    pub name: String,
    /// 0 to 1 of its line
    pub value: Option<f32>,
    pub said: String,
    /// its colour, as anywhere else on the page (charts.rs): Cool = nothing to say
    pub role: C,
}
impl Dial {
    pub fn percent(name: &str, v: Option<f64>, high: u32) -> Dial {
        Dial { name: name.into(), value: v.map(|v| (v / 100.0).clamp(0.0, 1.0) as f32), said: v.map_or("no reading".into(), |v| format!("{v:.0}%")), role: if v.is_some_and(|v| v.round() >= high as f64) { C::Warn } else { C::Cool } }
    }
    /// A temperature: its line goes from 30 to 95 degrees.
    pub fn heat(name: &str, v: Option<f64>) -> Dial {
        Dial { name: name.into(), value: v.map(|v| ((v - 30.0) / 65.0).clamp(0.0, 1.0) as f32), said: v.map_or("no reading".into(), |v| format!("{v:.0} °C")), role: v.map_or(C::Cool, super::charts::temp_role) }
    }
}
/// Something Paceline did to a program.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Act {
    /// the program, and the time of it
    pub exe: String,
    pub ts: f64,
    pub name: String,
    /// "slowed", and "3 min" beside it
    pub what: String,
    pub when: String,
    pub kind: Kind,
    /// what is said when it is opened
    pub why: String,
}
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Outer {
    pub ring: Ring,
    pub dials: Vec<Dial>,
    pub acts: Vec<Act>,
}

impl Outer {
    /// Paceline did nothing yet, as far as there is a record.
    pub fn none(&self) -> bool {
        self.ring == Ring::Actions && self.acts.is_empty()
    }
}

/// Where all of it lies.
#[derive(Clone, Copy, Debug)]
pub struct Geo {
    pub cx: f32,
    pub cy: f32,
    /// the outside of the ring, and the core ring's size
    pub rr: f32,
    pub u: f32,
    /// half of the box the words stand in the corners of
    hx: f32,
    hy: f32,
    small: bool,
    /// there is room for words under it
    under: bool,
}
/// The room of the words in a corner: of a gauge, of an action.
fn word_box(ring: Ring, small: bool) -> (f32, f32) {
    match (ring, small) {
        (Ring::Actions, true) => (104.0, 34.0),
        (Ring::Actions, false) => (132.0, 40.0),
        (Ring::Fullest, true) => (112.0, 36.0),
        (_, true) => (78.0, 36.0),
        (Ring::Fullest, false) => (150.0, 48.0),
        (_, false) => (96.0, 48.0),
    }
}
/// The most actions that are listed.
pub const ACTS: usize = 8;
impl Geo {
    pub fn of(r: R, ring: Ring) -> Geo {
        let (w, h) = (r.w / 2.0, r.h / 2.0);
        let all = (w.min(h) - 4.0).max(60.0);
        let small = all < 230.0;
        // (in a large box the words stand at the ring's own corners, in a small one at the box's)
        let (hx, hy) = if small || ring == Ring::Actions { (w - 2.0, h.min(all + 40.0) - 2.0) } else { (all, all) };
        let (a, b) = word_box(ring, small);
        let free = (hx - a).max(0.0).hypot((hy - b).max(0.0)) - 6.0;
        let under = h - all >= 28.0;
        let (rr, u) = match ring {
            Ring::Nothing => (all, (all / 3.42 * 1.25).min((w - 20.0) / 2.62).min((h - 32.0) / 2.62).max(all / 3.42)),
            Ring::Fullest if under => (all, all / 3.42),
            _ => (all.min(free).max(60.0), all.min(free).max(60.0) / 3.42),
        };
        Geo { cx: r.x + w, cy: r.y + h, rr, u, hx, hy, small, under }
    }
    pub fn at(&self, turn: f32, r: f32) -> (f32, f32) {
        let t = turn * std::f32::consts::TAU;
        (self.cx + r * t.sin(), self.cy - r * t.cos())
    }
    /// The box in a corner: 0 = top right, then clockwise; `row` boxes away from it.
    fn corner(&self, i: usize, (w, h): (f32, f32), row: usize) -> R {
        let (right, top) = (i < 2, i == 0 || i == 3);
        let far = row as f32 * h;
        R::new(if right { self.cx + self.hx - w } else { self.cx - self.hx }, if top { self.cy - self.hy + far } else { self.cy + self.hy - h - far }, w, h)
    }
    /// Where the gauges run: from, to, how far out and how wide.
    pub fn dials(&self, ring: Ring) -> Vec<(f32, f32, f32, f32)> {
        let k = self.rr / 312.0;
        match ring {
            Ring::Gauges => (0..4).map(|i| (i as f32 / 4.0 + 0.0143, (i + 1) as f32 / 4.0 - 0.0143, (13.0 * k).max(6.0))).map(|(a, b, w)| (a, b, self.rr - w / 2.0 - 1.0, w)).collect(),
            Ring::Fullest => {
                let w = (18.0 * k).max(8.0);
                vec![(-0.375, 0.375, self.rr - w / 2.0 - 1.0, w)]
            }
            _ => vec![],
        }
    }
    /// Where the words of a gauge stand, and whether to its right end (1), its left (0) or its middle (0.5).
    pub fn said(&self, ring: Ring, i: usize) -> (R, f32) {
        let b = word_box(ring, self.small);
        if ring == Ring::Fullest && self.under {
            return (R::new(self.cx - 100.0, self.cy + self.rr - 22.0, 200.0, b.1), 0.5);
        }
        let at = if ring == Ring::Fullest { 3 } else { i };
        (self.corner(at, b, 0), if at < 2 { 1.0 } else { 0.0 })
    }
    /// The boxes of the actions, the newest first: from the top to the bottom, left before right, as many as have room.
    pub fn acts(&self) -> Vec<R> {
        let b = word_box(Ring::Actions, self.small);
        let rows = (0..ACTS / 4).take_while(|j| (self.hx - b.0).max(0.0).hypot((self.hy - (j + 1) as f32 * b.1).max(0.0)) >= self.rr + 5.0).count().max(1);
        let top = (0..rows).flat_map(|j| [(3, j), (0, j)]);
        let low = (0..rows).rev().flat_map(|j| [(2, j), (1, j)]);
        top.chain(low).map(|(i, j)| self.corner(i, b, j)).collect()
    }
}

/// The empty lines of the gauges, or the ring the actions stand around.
pub fn ground(c: &Canvas, g: &Geo, ring: Ring) {
    for (a, b, r, w) in g.dials(ring) {
        c.arc(g.cx, g.cy, r, a, b, C::S3, w);
    }
    if ring == Ring::Actions {
        c.circle(g.cx, g.cy, g.rr - 2.0, C::Line, 1.5, &[]);
    }
}
pub fn ink(d: &Dial) -> C {
    if d.role == C::Cool { C::Pc } else { d.role }
}
/// The number of a gauge with its name, in its box.
pub fn say(c: &Canvas, g: &Geo, ring: Ring, i: usize, d: &Dial) {
    let (r, side) = g.said(ring, i);
    let none = d.value.is_none();
    let (big, small) = match (none, g.small) { (true, true) => (XS, XS), (true, false) => (MD, SM), (_, true) => (17.0, XS), _ => (24.0, SM) };
    let one = |t: &str, y: f32, size: f32, role: C, strong: bool| {
        let l = c.word(t, size, strong);
        let s = Gfx::size(&l);
        c.layout(&l, r.x + (r.w - s.0) * side, y, role);
        s.1
    };
    let h = one(&d.said, r.y, big, if none { C::T2 } else if d.role == C::Cool { C::T1 } else { d.role }, !none);
    one(&d.name, r.y + h, small, C::T2, false);
}
/// In place of the actions, when there is none.
pub fn tell_none(c: &Canvas, g: &Geo) {
    let r = g.acts()[0];
    let l = c.word("No action", XS, true);
    c.layout(&l, r.x + 2.0, r.y + 1.0, C::T1);
    c.text("in 24 hours", r.x + 2.0, r.y + 1.0 + Gfx::size(&l).1, XS, C::T2, false);
}
/// An action in its box: the mark of the state it led to, the program, what was done and when.
pub fn tell(c: &Canvas, r: R, a: &Act, over: bool, focus: bool) {
    if over || focus {
        c.round(R::new(r.x, r.y, r.w, r.h - 2.0), 5.0, C::S2);
    }
    if focus {
        c.frame(R::new(r.x, r.y, r.w, r.h - 2.0), 5.0, C::Acc, 2.0);
    }
    let (fill, _, edge) = super::blocks::colours(a.kind);
    let m = R::new(r.x + 4.0, r.y + 5.0, 9.0, 9.0);
    c.round(m, 2.0, fill);
    if let Some(e) = edge {
        c.frame(super::blocks::rim(a.kind, m), 2.0, e, 1.25);
    }
    let w = r.w - 19.0;
    let line = |t: String, y: f32, size: f32, role: C, strong: bool| {
        let f = Font { size, role, strong, wrap: false, al: Al::Left, tab: false };
        let l = c.g.lay(&[Run { text: t, strong: false, role: None }], &f, w);
        c.layout(&l, r.x + 18.0, y, role);
        Gfx::size(&l).1
    };
    let h = line(a.name.clone(), r.y + 1.0, XS, C::T1, true);
    line(format!("{}, {}", a.what, a.when), r.y + h, XS, C::T2, false);
}

#[cfg(test)]
mod tests {
    use super::*;
    /// (the orbit's box in the smallest window, in windows of 340, 420, 700, 1040 and 1400 points)
    const BOXES: [(f32, f32); 6] = [(334.0, 346.0), (308.0, 320.0), (388.0, 400.0), (668.0, 520.0), (632.0, 707.0), (832.0, 707.0)];
    /// No words around the orbit lie on each other, on the ring or outside the box, in any size of window.
    #[test]
    fn the_words_around_the_orbit_have_room() {
        let g = Gfx::new().unwrap();
        for (w, h) in BOXES {
            let r = R::new(10.0, 20.0, w, h);
            for ring in [Ring::Gauges, Ring::Fullest, Ring::Actions] {
                let o = Geo::of(r, ring);
                let l: Vec<R> = match ring {
                    Ring::Gauges => (0..4).map(|i| o.said(ring, i).0).collect(),
                    Ring::Fullest => vec![o.said(ring, 0).0],
                    _ => o.acts(),
                };
                assert!(ring != Ring::Actions || (4..=ACTS).contains(&l.len()), "{} in {w}x{h}", l.len());
                assert!(ring != Ring::Actions || l.windows(2).all(|x| x[1].y >= x[0].y), "the newest at the top");
                for (i, a) in l.iter().enumerate() {
                    assert!(a.x >= r.x && a.right() <= r.right() && a.y >= r.y && a.bottom() <= r.bottom() + 0.1, "{ring:?} {i} in {w}x{h}: {a:?}");
                    assert!(l[i + 1..].iter().all(|b| !a.meets(b)), "{ring:?} {i} in {w}x{h}");
                    if ring != Ring::Fullest || !o.under {
                        let near = (a.x.max(o.cx.min(a.right())) - o.cx).hypot(a.y.max(o.cy.min(a.bottom())) - o.cy);
                        assert!(near >= o.rr, "{ring:?} {i} lies on the ring in {w}x{h}: {near} of {}", o.rr);
                    }
                }
                // what is written fits its box
                let b = word_box(ring, o.small).0;
                let size = if o.small { XS } else { SM };
                assert!(measure(&g, "Graphics heat", size, false).0 <= b && measure(&g, "no reading", size, false).0 <= b);
                assert!(ring != Ring::Fullest || ["Graphics is fullest", "Disk is busiest", "Nothing is read now"].iter().all(|t| measure(&g, t, size, false).0 <= o.said(ring, 0).0.w), "{w}x{h}");
                assert!(ring != Ring::Actions || measure(&g, "normal, 59 min", XS, false).0 <= b - 19.0, "{w}x{h}: {}", measure(&g, "normal, 59 min", XS, false).0);
            }
        }
    }
    #[test]
    fn a_choice_is_read_back_and_anything_else_is_the_gauges() {
        for (r, k, ..) in ALL {
            assert_eq!(Ring::read(Some(&serde_json::json!({KEY: k}))), r);
        }
        for o in [serde_json::json!({}), serde_json::json!({KEY: "clock"}), serde_json::json!({KEY: 3}), serde_json::json!([])] {
            assert_eq!(Ring::read(Some(&o)), Ring::Gauges);
        }
        assert_eq!(Ring::read(None), Ring::Gauges);
        // without a ring all inside is about a quarter larger
        let r = R::new(0.0, 0.0, 632.0, 707.0);
        let k = Geo::of(r, Ring::Nothing).u / Geo::of(r, Ring::Gauges).u;
        assert!((1.2..=1.25).contains(&k), "{k}");
    }
    #[test]
    fn a_reading_that_is_missing_is_no_zero() {
        let d = Dial::percent("Disk", None, 70);
        assert!(d.value.is_none() && d.said == "no reading" && d.role == C::Cool);
        let d = Dial::heat("CPU heat", Some(30.0));
        assert_eq!((d.value, d.said.as_str(), d.role), (Some(0.0), "30 °C", C::Cool));
        assert!(Dial::heat("CPU heat", Some(75.0)).role == C::Bad && Dial::percent("Disk", Some(140.0), 70).value == Some(1.0));
    }
}
