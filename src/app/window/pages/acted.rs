//! The Decisions log: everything Paceline did, one row per action and no row folded away; the same rows as a picture over
//! time, and the plain lines as they are stored. What is read, filtered and sorted is acted.rs; only the rows on screen are
//! made here.
use super::super::acted::*;
use super::super::charts::nice;
use super::*;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// CATS' colours: the kinds of process', which are told apart by everyone, and red for what did not work.
const INK: [C; 7] = [C::CatSystem, C::CatSecurity, C::CatJobs, C::CatGames, C::Pc, C::Ctrl, C::Bad];
/// Its box: full = done; hollow = blocked or failed, as red alone looks like another one to some eyes.
fn box_of(c: &Canvas, r: R, i: usize) {
    if i == 6 && r.w > 3.0 && r.h > 3.0 { c.frame(r, 0.0, INK[i], 1.5) } else { c.fill(r, INK[i]) }
}
const SPAN: [&str; 5] = ["the last hour", "the last 6 hours", "the last 24 hours", "the last 7 days", "all days kept on disk"];

fn when(t: f64, days: bool) -> String {
    if days { format!("{}, {}", month_day(t), hms(t)) } else { hms(t) }
}
/// From one second to another, both included.
fn span_words(a: u32, b: u32) -> String {
    let (x, y) = (a as f64, b as f64);
    if a == b {
        return format!("{}, {}", month_day(x), hms(x));
    }
    let same = local(x).day == local(y).day;
    // a whole slot of the picture ends with the last second before the next one
    let f = |t: f64| if a % 60 == 0 && (b + 1) % 60 == 0 { hm(t) } else { hms(t) };
    let end = if (b + 1) % 60 == 0 && a % 60 == 0 { y + 1.0 } else { y };
    format!("{}, {} to {}{}", month_day(x), f(x), if same { String::new() } else { format!("{}, ", month_day(end)) }, f(end))
}
fn of_all(n: usize) -> String {
    format!("{} {}", many_of(n), if n == 1 { "action" } else { "actions" })
}

pub fn page(a: &App) -> Node {
    let l = &a.l.acted;
    let find = a.l.text.get(FIND).map(|t| t.as_str()).unwrap_or("");
    let other = l.data && l.log > 0;
    let mut v = vec![lead(a, find)];
    if let Some(x) = l.view.as_ref().filter(|x| !x.notes.is_empty()) {
        v.push(col(x.notes.iter().map(|n| row(SP2, vec![dot(C::Warn, 8.0).m(0.0, 5.0, 0.0, 0.0), said("Left out:", n, SM, C::T1).star()]).bot(SP1)).collect()).bot(SP2));
    }
    let pills: Vec<Node> = RANGES.iter().enumerate().map(|(i, r)| ctl(Look::Pill, &format!("acted-range-{i}"), r.0, move |a| {
        a.l.acted.range = i;
        a.l.acted.any_time();
    }).on(l.range == i).name(format!("Show {}", SPAN[i]))).collect();
    let mut views: Vec<Node> = Vec::new();
    for (d, w) in [(false, "Table"), (true, "Plain data")] {
        views.push(ctl(Look::Pill, if d { "acted-data" } else { "acted-table" }, w, move |a| a.l.acted.data = d).on(l.data == d).name(if d { "Show the lines of the log as they are stored" } else { "Show the actions as a table" }));
    }
    v.push(wrap(SP4, SP2, vec![wrap(SP1, SP1, pills), wrap(SP1, SP1, views)]).bot(SP3));
    v.push(filters(a, find, other));
    if let Some(x) = l.view.as_ref().filter(|_| !other) {
        let (w, hidden) = (format!("Actions per {}", per(x.pic.slot)), l.hide_pic);
        v.push(row(SP3, vec![text(w, SM, C::T1).strong().star().mid(), link("acted-pic-hide", if hidden { "Show the picture" } else { "Hide the picture" }, |a| a.l.acted.hide_pic = !a.l.acted.hide_pic)]));
        if !hidden {
            v.push(picture(a, x.clone()).bot(SP4));
        }
    }
    v.push(tools(a));
    if !l.say.is_empty() {
        v.push(text(l.say.clone(), SM, C::T1).live().bot(SP2));
    }
    v.push(list_(a));
    v.extend((l.data && !other).then(|| text("Each line is listed by its own time: of a change that began before this time only the line of its end is here.", XS, C::T3).top(SP3)));
    v.extend((!other).then(|| text("A change made before this time range that is still in place is not listed: pick a longer range to see it. Memory cleans are here when their effect was measured; Plugins, Memory counts them all.", XS, C::T3).top(SP3)));
    card("Everything Paceline did", v)
}

fn lead(a: &App, find: &str) -> Node {
    let l = &a.l.acted;
    let reads = if l.progress > 0.0 { format!("Reading the log: {:.0}%.", l.progress * 100.0) } else { "Reading the log.".into() }; // plain: how far the reading is
    let Some(v) = &l.view else { return text(reads, MD, C::T1).strong().live().m(0.0, -SP2, 0.0, SP3) };
    // where "all" begins is said: an older file that is gone leaves no other trace
    let span = if v.ask.range + 1 == SPAN.len() { format!("{}, from {}", SPAN[v.ask.range], day_hm(v.from)) } else { SPAN[v.ask.range].into() };
    // what was only seen is no action
    let seen = |n: usize| if n > 0 { format!(" Also seen: an app in front did not respond{}.", if n == 1 { String::new() } else { format!(", {} times", many_of(n)) }) } else { String::new() };
    let all = format!("{} in {span}.", of_all(v.all - v.seen.1));
    let n = if v.ask.data && v.ask.log > 0 {
        format!("{} of \"{}\" in {span}.", count2(v.raw.len(), "line", "lines"), LOGS[v.ask.log].1)
    } else if l.filtered(find) {
        format!("{} of {all}{}", many_of(v.n - v.seen.0), seen(v.seen.0))
    } else {
        all + &seen(v.seen.1)
    };
    let more = if l.waits() { reads } else if v.ask.data && v.ask.log > 0 { "As they are stored.".into() } else if v.ask.data { format!("{} as they are stored.", count2(v.raw.len(), "line", "lines").replacen(&v.raw.len().to_string(), &many_of(v.raw.len()), 1)) } else { "Each action is its own row; when and how it ended is on the same row.".into() };
    said(&n, &more, MD, C::T1).live().m(0.0, -SP2, 0.0, SP3)
}

// ---------- the filters ----------

fn filters(a: &App, find: &str, other: bool) -> Node {
    let l = &a.l.acted;
    let mut v = vec![text(if other { "Search in the lines" } else { "Search a program, process number, what was done or why" }, SM, C::T1).strong().bot(SP1)];
    let mut line = vec![ctl(Look::Input, FIND, find, |_| {}).name("Search the actions").w(if a.narrow() { 220.0 } else { 280.0 })];
    if !other {
        let now = l.ended;
        line.push(ctl(Look::Combo, "acted-ended", &format!("Ending: {}", ENDED[now].to_lowercase()), move |a| a.choose("acted-ended", ENDED.iter().map(|x| x.to_string()).collect(), now, |a, i| a.l.acted.ended = i)));
    }
    if l.filtered(find) {
        line.push(link("acted-clear", "Clear all filters", |a| {
            a.l.text.remove(FIND);
            let l = &mut a.l.acted;
            l.any_time();
            (l.exe, l.part, l.hide, l.ended) = (None, None, 0, 0);
        }));
    }
    v.push(wrap(SP2, SP2, line).bot(SP2));
    // what a click on a picture or a page chose: each goes with a click
    let mut chips: Vec<Node> = Vec::new();
    if l.window.is_some() {
        let t: Vec<String> = l.times().iter().map(|(x, y)| span_words(*x, *y)).collect();
        chips.push(chip_x("acted-x-time", format!("Time: {}", t.join(", and in ")), |a| a.l.acted.any_time()));
    }
    if let Some(x) = l.exe.as_ref().filter(|_| !other) {
        chips.push(chip_x("acted-x-exe", format!("Program: {}", if x == "system" { "Whole PC" } else { x }), |a| a.l.acted.exe = None));
    }
    if let Some(x) = l.part.as_ref().filter(|_| !other) {
        chips.push(chip_x("acted-x-part", format!("Part: {x}"), |a| a.l.acted.part = None));
    }
    if !chips.is_empty() {
        v.push(wrap(SP2, SP2, chips).bot(SP2));
    }
    if !other {
        let n = l.view.as_ref().map(|v| v.cats);
        v.push(wrap(SP4, 0.0, CATS.iter().enumerate().map(|(i, w)| {
            let words = n.map_or(w.to_string(), |n| format!("{w} ({})", many_of(n[i])));
            let key = draw(10.0, move |c, r, _| box_of(c, r, i)).w(10.0).mid();
            row(6.0, vec![key, ctl(Look::Check, &format!("acted-cat-{i}"), &words, move |a| a.l.acted.hide ^= 1 << i).on(l.hide >> i & 1 == 0).name(format!("Show: {words}"))])
        }).collect()).bot(SP3));
    }
    col(v)
}
/// A filter that is on; a click takes it off.
fn chip_x(id: &str, words: String, off: impl Fn(&mut App) + 'static) -> Node {
    let x = draw(12.0, |c, r, _| {
        c.line((r.x + 2.0, r.y + 2.0), (r.x + 10.0, r.y + 10.0), C::T2, 1.5, &[]);
        c.line((r.x + 10.0, r.y + 2.0), (r.x + 2.0, r.y + 10.0), C::T2, 1.5, &[]);
    }).w(12.0).mid();
    let b = row(SP2, vec![text(words.clone(), SM, C::T1).strong().mid(), x]).pad(SP3, 5.0, SP2, 6.0).bg(C::S2).line(C::Ctrl).rad(4.0);
    node(K::Ctl { look: Look::Plain, text: String::new(), on: true }, vec![b]).id(id).name(format!("{words}. Remove this filter")).tip("Remove this filter").click(off)
}

// ---------- the picture ----------

const COL_H: f32 = 64.0;
const AXIS: f32 = 20.0;
/// Where the picture's parts are, inside its box.
#[derive(Clone, Copy)]
struct Geo {
    left: f32,
    lane: f32,
    /// a program's name stands over its line
    over: bool,
}
enum Spot {
    /// a column
    Slot(usize),
    /// a program's line at a moment
    Line(usize, f64),
    Name(usize),
}
impl Geo {
    fn x(&self, r: R, p: &Pic, t: f64) -> f32 {
        r.x + self.left + ((t - p.t0) / (p.t1 - p.t0)).clamp(0.0, 1.0) as f32 * (r.w - self.left - SP2)
    }
    fn t(&self, r: R, p: &Pic, x: f32) -> f64 {
        p.t0 + ((x - r.x - self.left) / (r.w - self.left - SP2)).clamp(0.0, 1.0) as f64 * (p.t1 - p.t0)
    }
    fn top(&self, r: R, i: usize) -> f32 {
        r.y + SP2 + COL_H + AXIS + i as f32 * self.lane
    }
    fn height(&self, p: &Pic) -> f32 {
        SP2 + COL_H + AXIS + p.lanes.len() as f32 * self.lane + SP1
    }
    fn spot(&self, r: R, p: &Pic, (x, y): (f32, f32)) -> Option<Spot> {
        let inside = x >= r.x + self.left && x <= r.right() - SP2;
        if y < r.y + SP2 + COL_H + 2.0 {
            let i = ((self.t(r, p, x) - p.c0) / p.slot) as usize;
            return (inside && i < p.cols.len()).then_some(Spot::Slot(i));
        }
        let i = (y - self.top(r, 0)) / self.lane;
        if i < 0.0 || i as usize >= p.lanes.len() {
            return None;
        }
        let i = i as usize;
        let name = if self.over { y < self.top(r, i) + 16.0 } else { x < r.x + self.left };
        if name { p.lanes[i].exe.is_some().then_some(Spot::Name(i)) } else { inside.then(|| Spot::Line(i, self.t(r, p, x))) }
    }
}
/// The first and last second of a column.
fn slot(p: &Pic, i: usize) -> (u32, u32) {
    let a = p.c0 + i as f64 * p.slot;
    (a.max(0.0) as u32, (a + p.slot - 1.0).max(0.0) as u32)
}
fn in_slot(v: &View, r: &Row, (a, b): (u32, u32)) -> bool {
    (v.pic.t0.max(a as f64)..b as f64 + 1.0).contains(&v.at(r))
}
/// Is this row on this line of the picture?
fn on_lane(v: &View, i: usize, r: &Row) -> bool {
    let (p, e) = (&v.pic, &v.what(r).exe);
    match &p.lanes[i].exe {
        Some(x) => x.eq_ignore_ascii_case(e),
        None => !p.lanes.iter().any(|y| y.exe.as_ref().is_some_and(|y| y.eq_ignore_ascii_case(e))),
    }
}
/// Does a click on this line list something of this column?
fn counted(v: &View, i: usize, s: (u32, u32)) -> bool {
    v.rows().any(|r| in_slot(v, r, s) && on_lane(v, i, r))
}
fn per(s: f64) -> String {
    match s as u64 {
        3600 => "hour".into(),
        86400 => "day".into(),
        60 => "minute".into(),
        s if s < 60 => format!("{s} seconds"),
        s if s < 3600 => format!("{} minutes", s / 60),
        s => format!("{} hours", s / 3600),
    }
}
fn picture(a: &App, v: Arc<View>) -> Node {
    let p = &v.pic;
    let narrow = a.narrow();
    let widest = p.lanes.iter().map(|l| measure(&a.g, &l.name, XS, false).0).fold(0.0, f32::max);
    let over = narrow || widest > 220.0;
    let geo = Geo { left: if over { 34.0 } else { (widest + SP3).max(34.0) }, lane: if over { 34.0 } else { 20.0 }, over };
    let sums: Vec<String> = CATS.iter().zip(v.cats).enumerate().filter(|(i, x)| x.1 > 0 && v.ask.hide >> i & 1 == 0).map(|(_, (w, n))| format!("{} {}", many_of(n), w.to_lowercase())).collect();
    let name = format!("{} over time: {}. {}", of_all(v.n), sums.join(", "), p.lanes.iter().map(|l| format!("{}: {}", l.name, many_of(l.n))).collect::<Vec<_>>().join(", "));
    let (x, y, z) = (v.clone(), v.clone(), v.clone());
    let pic = draw(geo.height(p), move |c, r, m| paint(c, r, m, geo, &x)).id("acted-pic").name(name).hovers().hits(move |r, at| geo.spot(r, &y.pic, at).is_some()).click(move |a| {
        let (Some(r), Some(at)) = (a.rect("acted-pic"), a.now.mouse) else { return };
        let p = &z.pic;
        let l = &mut a.l.acted;
        match geo.spot(r, p, at) {
            Some(Spot::Slot(i)) => l.pick(slot(p, i), p.t0),
            Some(Spot::Name(i)) => l.exe = p.lanes[i].exe.clone(),
            Some(Spot::Line(i, t)) => {
                // where the line only goes on, nothing of it is counted: then all of the program's
                let s = slot(p, ((t - p.c0) / p.slot) as usize);
                if counted(&z, i, s) {
                    l.pick(s, p.t0);
                }
                l.exe = p.lanes[i].exe.clone().or(l.exe.take());
            }
            None => {}
        }
    });
    col(vec![
        text("Below, a line for each program: a full mark where an action began, a thin bar while it was in place. Point at it to see which, click to list only those.", XS, C::T2).bot(SP1),
        if v.n == 0 { text("Nothing to draw: no action fits.", SM, C::T2).pad(0.0, SP3, 0.0, SP3) } else { pic },
    ])
}
fn paint(c: &Canvas, r: R, mouse: Option<(f32, f32)>, g: Geo, v: &View) {
    let p = &v.pic;
    let (x0, x1) = (r.x + g.left, r.right() - SP2);
    let (y0, y1) = (r.y + SP2, r.y + SP2 + COL_H);
    let foot = g.top(r, p.lanes.len());
    let at = mouse.map(|(x, y)| (x + r.x, y + r.y));
    let spot = at.and_then(|m| g.spot(r, p, m));
    // the chosen time, when the picture shows more than it
    if let Some((a, b)) = v.ask.window.filter(|(a, b)| ((b - a) as f64) < (p.t1 - p.t0) * 0.9) {
        let (a, b) = (g.x(r, p, a as f64), g.x(r, p, b as f64 + 1.0));
        c.fill_a(R::new(a - 1.0, y0, (b - a).max(1.0) + 2.0, foot - y0), C::Acc, 0.16);
    }
    if let Some(Spot::Slot(i)) = &spot {
        let (a, b) = slot(p, *i);
        let (a, b) = (g.x(r, p, a as f64), g.x(r, p, b as f64 + 1.0));
        c.fill(R::new(a, y0, b - a, COL_H), C::S3);
    }
    let max = nice(p.cols.iter().map(|b| b.iter().sum::<u32>() as usize).max().unwrap_or(0));
    let y = |n: u32| y1 - n as f32 / max as f32 * COL_H;
    for n in [0, max as u32 / 2, max as u32] {
        c.fill(R::new(x0, y(n).round(), x1 - x0, 1.0), C::Line);
        let t = if n >= 10_000 { format!("{}k", n / 1000) } else { n.to_string() };
        let w = measure(c.g, &t, XS, false);
        c.text(&t, x0 - 6.0 - w.0, y(n) - w.1 / 2.0, XS, C::T3, false);
    }
    for (i, b) in p.cols.iter().enumerate() {
        let (a, e) = slot(p, i);
        let (a, e) = (g.x(r, p, a as f64), g.x(r, p, e as f64 + 1.0));
        let gap = ((e - a) * 0.25).min(4.0);
        let mut from = 0;
        for (k, n) in b.iter().enumerate().filter(|x| *x.1 > 0) {
            let (t, u) = (y(from + n), y(from));
            box_of(c, R::new(a + gap / 2.0, t, (e - a - gap).max(1.0), (u - t).max(1.0)), k);
            from += n;
        }
    }
    // the clock
    let span = p.t1 - p.t0;
    let ticks = if x1 - x0 >= 560.0 { 5 } else { 3 };
    for i in 0..ticks {
        let t = p.t0 + span * i as f64 / (ticks - 1) as f64;
        let w = if i == ticks - 1 && v.ask.window.is_none() { "now".into() } else if span > 93_600.0 { month_day(t) } else if span < 1200.0 { hms(t) } else { hm(t) };
        let tw = measure(c.g, &w, XS, false).0;
        c.text(&w, (g.x(r, p, t) - tw / 2.0).min(x1 - tw).max(x0), y1 + 3.0, XS, C::T3, false);
    }
    // the programs
    for (i, l) in p.lanes.iter().enumerate() {
        let top = g.top(r, i);
        let on = matches!(spot, Some(Spot::Line(k, _) | Spot::Name(k)) if k == i);
        if on {
            c.round(R::new(r.x, top, r.w, g.lane), 4.0, C::S2);
        }
        let f = Font { size: XS, role: C::T1, strong: false, wrap: false, al: Al::Left, tab: false };
        let t = c.g.lay(&[Run { text: l.name.clone(), strong: false, role: None }], &f, if g.over { r.w } else { g.left - SP2 });
        c.layout(&t, r.x, if g.over { top } else { top + 2.0 }, if on { C::T1 } else { C::T2 });
        let mid = top + g.lane - if g.over { 9.0 } else { 10.0 };
        c.fill(R::new(x0, mid.round(), x1 - x0, 1.0), C::Line);
        let bw = (x1 - x0) / l.held.len() as f32;
        let mut k = 0;
        for run in l.held.chunk_by(|a, b| a == b) {
            if run[0] > 0 {
                c.fill(R::new(x0 + k as f32 * bw, mid - 2.0, run.len() as f32 * bw, 5.0), INK[run[0] as usize - 1]);
            }
            k += run.len();
        }
        for (k, b) in l.began.iter().enumerate() {
            let n = b.iter().sum::<u32>() as f32;
            let mut from = mid - 7.0;
            for (j, m) in b.iter().enumerate().filter(|x| *x.1 > 0) {
                let h = 15.0 * *m as f32 / n;
                // what was not done stands lower than what was
                let low = if j == 6 { h * 0.5 } else { 0.0 };
                c.fill(R::new(x0 + k as f32 * bw, from + low, (bw - 0.5).max(2.0), h - low), INK[j]);
                from += h;
            }
        }
    }
    let (Some(s), Some(at)) = (spot, at) else { return };
    if let Some(l) = tells(v, &s, ((x1 - x0) as f64 / span).max(1e-9)) {
        c.tips(l, at);
    }
}
/// What the pointer is on, in words, with the rows by name.
fn tells(v: &View, s: &Spot, px: f64) -> Option<Vec<String>> {
    let p = &v.pic;
    let days = p.t1 - p.t0 > 86_400.0;
    match s {
        Spot::Slot(i) => {
            let (a, b) = slot(p, *i);
            let rows: Vec<&Row> = v.rows().filter(|r| in_slot(v, r, (a, b))).collect();
            let mut l = vec![format!("{}: {}", span_words(a, b), of_all(rows.len()))];
            if rows.is_empty() {
                return Some(l);
            }
            l.extend(p.cols[*i].iter().enumerate().filter(|x| *x.1 > 0).map(|(k, n)| format!("{}: {}", CATS[k], many_of(*n as usize))));
            let mut n: HashMap<&str, usize> = HashMap::new();
            rows.iter().for_each(|r| *n.entry(v.what(r).app()).or_default() += 1);
            let mut n: Vec<(&str, usize)> = n.into_iter().collect();
            n.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            let more = if n.len() > 6 { format!(", and {}", count(n.len() - 6, "more program")) } else { String::new() };
            l.push(format!("On {}{more}", n.iter().take(6).map(|x| format!("{} ({})", x.0, many_of(x.1))).collect::<Vec<_>>().join(", ")));
            l.push("Click to list only these.".into());
            Some(l)
        }
        Spot::Name(i) => Some(vec![format!("{}: {}", p.lanes[*i].name, of_all(p.lanes[*i].n)), "Click to list only these.".into()]),
        Spot::Line(i, t) => {
            let l = &p.lanes[*i];
            let mine = |r: &&Row| on_lane(v, *i, r);
            // what began within a few pixels of the pointer; else what was in place there
            let near = 4.0 / px;
            let mut rows: Vec<&Row> = v.rows().filter(mine).filter(|r| (v.at(r) - t).abs() <= near).collect();
            let began = !rows.is_empty();
            if !began {
                rows = v.rows().filter(mine).filter(|r| (r.ts as f64) <= *t && match v.ended(r) { 5 => false, 1 => true, _ => r.end as f64 >= *t }).collect();
            }
            if rows.is_empty() {
                return Some(vec![format!("{}: nothing at {}", l.name, when(*t, days))]);
            }
            rows.sort_by_key(|r| (r.ts, r.id));
            let mut w = vec![if began { format!("{}: {} around {}", l.name, of_all(rows.len()), when(*t, days)) } else { format!("{}: {} in place at {}", l.name, of_all(rows.len()), when(*t, days)) }];
            for r in rows.iter().take(6) {
                let x = v.what(r);
                let (a, b) = lasted(v, r, true);
                w.push(format!("{} {}{}: {}, {a}{}", when(r.ts as f64, days), x.app(), if r.pid > 0 { format!(" (process {})", r.pid) } else { String::new() }, v.done(r).to_lowercase(), if b.is_empty() { String::new() } else { format!(", {b}") }));
            }
            if rows.len() > 6 {
                w.push(format!("and {} more", many_of(rows.len() - 6)));
            }
            match (counted(v, *i, slot(p, ((t - p.c0) / p.slot) as usize)), l.exe.is_some()) {
                (true, true) => w.push(format!("Click to list only its actions counted in this {}.", per(p.slot))),
                (true, false) => w.push(format!("Click to list all actions counted in this {}.", per(p.slot))),
                (false, true) => w.push("Click to list all its actions.".into()),
                _ => {}
            }
            Some(w)
        }
    }
}

// ---------- the table ----------

/// (closed: the program itself)
const HOW: [&str; 3] = ["put back", "closed", "not put back"];
/// How long it lasted, and when and how it ended.
fn lasted(v: &View, r: &Row, engine_up: bool) -> (String, String) {
    let long = |b: f64| if b - r.ts as f64 >= 1.0 { dur(b - r.ts as f64) } else { "under 1s".into() };
    let end = v.end(r);
    let w = v.what(r);
    match v.ended(r) {
        _ if w.seen() => end.map_or(("not known".into(), String::new()), |e| (long(r.end as f64), e.reason.to_lowercase())),
        1 if w.by_handle && !engine_up => ("until Paceline stopped".into(), "Windows let it go on".into()),
        1 => (long(v.now), "still in place".into()),
        // the end alone: its beginning is not on disk
        2..=4 if end.is_none() => ("not known".into(), format!("{} {}", HOW[v.ended(r) - 2], hms(r.ts as f64))),
        k @ 2..=4 => {
            let far = local(r.end as f64).day != local(r.ts as f64).day;
            (long(r.end as f64), format!("{} {}", HOW[k - 2], when(r.end as f64, far)))
        }
        _ => ("-".into(), String::new()),
    }
}
/// Fixed columns in px, the others by share.
const WIDE: [(f32, f32); 9] = [(62.0, 0.0), (0.0, 1.25), (46.0, 0.0), (0.0, 1.1), (0.0, 1.7), (112.0, 0.0), (112.0, 0.0), (0.0, 1.4), (70.0, 0.0)];
/// The columns to show, and whether they have the room to stand side by side.
fn columns(a: &App) -> (Vec<usize>, bool) {
    let c: Vec<usize> = (0..COLS.len()).filter(|i| a.l.acted.cols >> i & 1 == 1).collect();
    let px: f32 = c.iter().map(|i| WIDE[*i].0).sum::<f32>() + SP3 * c.len() as f32 + 18.0;
    let share: f32 = c.iter().map(|i| WIDE[*i].1).sum();
    (c, a.inner() - px >= share * 104.0)
}
fn cells(v: Vec<(usize, Node)>) -> Node {
    row(SP3, v.into_iter().map(|(i, n)| match WIDE[i] {
        (px, _) if px > 0.0 => n.w(px),
        (_, s) => n.share(s),
    }).collect())
}
fn sort_words(i: usize) -> [&'static str; 2] {
    match i {
        0 => ["oldest first", "newest first"],
        2 | 8 => ["lowest first", "highest first"],
        5 => ["shortest first", "longest first"],
        _ => ["A to Z", "Z to A"],
    }
}
fn heads(a: &App, c: &[usize]) -> Node {
    let l = &a.l.acted;
    let v = c.iter().map(|&i| {
        let (on, desc) = (l.sort == i, l.desc);
        let mut k = vec![text(COLS[i], XS, if on { C::T1 } else { C::T2 }).strong().one().mid()];
        if on {
            k.push(draw(8.0, move |c, r, _| {
                let (x, y) = (r.x + 4.0, r.y);
                c.area(&if desc { [(x - 4.0, y + 1.0), (x + 4.0, y + 1.0), (x, y + 7.0)] } else { [(x - 4.0, y + 7.0), (x + 4.0, y + 7.0), (x, y + 1.0)] }, C::T1, 1.0);
            }).w(8.0).mid());
        }
        let n = node(K::Ctl { look: Look::Plain, text: String::new(), on }, vec![row(SP1, k).min(28.0)]).id(format!("acted-col-{i}")).name(format!("Sort by {}{}", COLS[i].to_lowercase(), if on { format!(", now {}", sort_words(i)[desc as usize]) } else { String::new() })).click(move |a| {
            let l = &mut a.l.acted;
            (l.desc, l.sort) = (if l.sort == i { !l.desc } else { matches!(i, 0 | 5 | 8) }, i);
        });
        (i, n)
    }).collect();
    cells(v).under(true)
}
fn tools(a: &App) -> Node {
    let l = &a.l.acted;
    let combo = |id: &'static str, words: String, items: Vec<String>, now: usize, pick: fn(&mut App, usize)| ctl(Look::Combo, id, &words, move |a| a.choose(id, items.clone(), now, pick));
    if l.data {
        let rows = l.view.as_ref().filter(|_| !l.waits()).map_or(0, |v| v.raw.len());
        return wrap(SP2, SP2, vec![
            combo("acted-log", format!("Log: {}", LOGS[l.log].1), LOGS.iter().map(|x| x.1.to_string()).collect(), l.log, |a, i| a.l.acted.log = i),
            combo("acted-order", format!("Order: {}", if l.desc || l.sort != 0 { "newest first" } else { "oldest first" }), vec!["Newest first".into(), "Oldest first".into()], (!l.desc && l.sort == 0) as usize, |a, i| (a.l.acted.sort, a.l.acted.desc) = (0, i == 0)),
            secondary("acted-copy", "Copy as CSV", copy_all).off(rows == 0 || a.busy("acted-csv")).tip("Every line that fits the filters, not only the ones on screen"),
            secondary("acted-save", "Save as CSV", save_all).off(rows == 0 || a.busy("acted-csv")).tip("Every line that fits the filters, not only the ones on screen"),
        ]).bot(SP2);
    }
    let sorts = (0..COLS.len()).flat_map(|i| [1, 0].map(|d| format!("{}, {}", COLS[i], sort_words(i)[d]))).collect();
    let mut v = vec![wrap(SP2, SP2, vec![
        combo("acted-group", format!("Group by: {}", GROUPS[l.group]), GROUPS.iter().map(|x| cap(x)).collect(), l.group, |a, i| a.l.acted.group = i),
        combo("acted-sort", format!("Sort by: {}, {}", COLS[l.sort].to_lowercase(), sort_words(l.sort)[l.desc as usize]), sorts, l.sort * 2 + !l.desc as usize, |a, i| (a.l.acted.sort, a.l.acted.desc) = (i / 2, i % 2 == 0)),
        secondary("acted-cols", if l.pick_cols { "Hide the column list" } else { "Choose columns" }, |a| a.l.acted.pick_cols = !a.l.acted.pick_cols),
    ])];
    if l.pick_cols {
        let last = l.cols.count_ones() == 1;
        v.push(wrap(SP4, 0.0, COLS.iter().enumerate().map(|(i, w)| ctl(Look::Check, &format!("acted-has-{i}"), w, move |a| a.l.acted.cols ^= 1 << i).on(l.cols >> i & 1 == 1).off(last && l.cols >> i & 1 == 1).name(format!("Column {w}"))).collect()).top(SP2));
    }
    col(v).bot(SP2)
}
fn copy_all(a: &mut App) {
    let Some(v) = a.l.acted.view.clone() else { return };
    a.l.acted.say = "Copying.".into();
    a.act("acted-csv", move || copy_long(|w| csv(&v, w)), |a, r| {
        a.l.acted.say = match r {
            Ok(n) => format!("Copied {} as CSV.", count2(n, "line", "lines")),
            Err(e) => format!("Nothing was copied: {e}."),
        }
    });
}
fn save_all(a: &mut App) {
    let Some(v) = a.l.acted.view.clone() else { return };
    let l = local(a.time());
    a.save_file("Save as CSV", "CSV file (*.csv)|*.csv|All files|*.*", &format!("paceline-{}-{}-{:02}-{:02}.csv", LOGS[v.ask.log].0, l.y, l.mo, l.d), "csv", move |a, to| {
        a.l.acted.say = "Saving.".into();
        let (v, p) = (v.clone(), to.clone());
        a.act("acted-csv", move || save(&v, std::path::Path::new(&p)), move |a, r| {
            a.l.acted.say = match r {
                Ok(n) => format!("Saved {} to {to}.", count2(n, "line", "lines")),
                Err(e) => format!("Not saved: {e}. Nothing was written to {to}."),
            }
        });
    });
}

/// The rows on screen: from the first one on, as many as fit; its own scroll bar beside them.
fn list_(a: &App) -> Node {
    let l = &a.l.acted;
    let Some(v) = &l.view else { return col(vec![]).min(280.0) };
    l.seen.set(0);
    if v.len() == 0 {
        let f = l.filtered(a.l.text.get(FIND).map(|t| t.as_str()).unwrap_or(""));
        return if l.waits() { text("Reading the log.", SM, C::T2) } else if f { empty("Nothing fits these filters", "Clear a filter, or pick a longer time.") } else { empty("Nothing in this time", "Paceline did nothing that is stored here. Pick a longer time.") };
    }
    let days = v.now - v.from > 86_400.0 || local(v.from).day != local(v.now).day;
    let (c, wide) = columns(a);
    let room = (a.view_h - 220.0).clamp(280.0, 1000.0);
    let w = a.inner() - 18.0;
    let made = |i: usize| {
        let mut n = if v.ask.data { data_line(a, i) } else {
            match v.item(i) {
                Item::Head(g) => head(g, false),
                Item::Act(r) if wide => wide_row(a, v, r, &c, days),
                Item::Act(r) => narrow_row(a, v, r, &c, days),
            }
        };
        let h = n.lay(&a.g, 0.0, 0.0, w);
        (n, h)
    };
    let mut top = first(a).min(v.len() - 1);
    let (mut rows, mut h) = (VecDeque::new(), 0.0);
    // a group that began above says its name at the top
    let mut pinned = if v.ask.data || !matches!(v.item(top), Item::Act(_)) { None } else { v.head_of(top).map(|g| head(g, true)) };
    if let Some(n) = &mut pinned {
        h += n.lay(&a.g, 0.0, 0.0, w);
    }
    let mut i = top;
    while i < v.len() {
        let (n, x) = made(i);
        if h + x > room && !rows.is_empty() {
            break;
        }
        rows.push_back(n);
        (h, i) = (h + x, i + 1);
    }
    // the end of the list: filled up from above
    while i == v.len() && top > 0 {
        let (n, x) = made(top - 1);
        if h + x > room {
            break;
        }
        rows.push_front(n);
        (h, top) = (h + x, top - 1);
        if matches!((v.ask.data, &pinned), (false, Some(_))) && matches!(v.item(top), Item::Head(_)) {
            pinned = None;
        }
    }
    l.top.set(top);
    l.seen.set(i - top);
    let (seen, len) = (i - top, v.len());
    let mut body: Vec<Node> = pinned.into_iter().collect();
    body.extend(rows);
    let all = top == 0 && i == len;
    let body = col(body).tag("acted-rows");
    let mut out = Vec::new();
    if wide && !v.ask.data {
        out.push(heads(a, &c).m(0.0, 0.0, 18.0, 0.0));
    }
    if all {
        out.push(body.m(0.0, 0.0, 18.0, 0.0));
    } else {
        let bar = draw(room, move |c, r, m| {
            c.round(R::new(r.x + 2.0, r.y, 8.0, r.h), 4.0, C::S2);
            let h = thumb(r.h, seen, len - seen);
            let y = (r.h - h) * top as f32 / (len - seen).max(1) as f32;
            c.round(R::new(r.x + 2.0, r.y + y, 8.0, h), 4.0, if m.is_some() { C::T2 } else { C::Ctrl });
        }).w(12.0).hovers().id(BAR).click(|_| {}).name(format!("Lines {} to {} of {}. Arrow keys, Page Up, Page Down, Home and End move the list", top + 1, i, len));
        out.push(row(6.0, vec![body.star().min(room), bar]));
    }
    let what = if v.ask.data { "Lines" } else if v.ask.group > 0 { "Rows and headings" } else { "Rows" };
    out.push(text(if all { format!("All {}.", count2(len, "line", "lines")) } else { format!("{what} {} to {} of {}. Turn the wheel over the list, or use its bar, to see the others.", many_of(top + 1), many_of(i), many_of(len)) }, XS, C::T2).top(SP2));
    col(out)
}
fn head(g: &Group, more: bool) -> Node {
    let mix: Vec<String> = g.cats.iter().enumerate().filter(|x| *x.1 > 0).map(|(i, n)| format!("{} {}", many_of(*n), CATS[i].to_lowercase())).collect();
    col(vec![said(&format!("{}:", g.name), &format!("{}{}", of_all(g.n), if more { ", continued" } else { "" }), SM, C::T1), text(mix.join(", "), XS, C::T2)]).bg(C::S2).rad(4.0).pad(SP3, 6.0, SP3, 6.0).m(0.0, SP2, 0.0, 0.0)
}
/// The program; a click lists only it.
fn program(v: &View, r: &Row) -> Node {
    let w = v.what(r);
    let exe = w.exe.to_string();
    node(K::Ctl { look: Look::Plain, text: String::new(), on: false }, vec![text(w.app(), SM, C::T1).strong()]).id(format!("acted-exe-{}", r.id)).name(format!("{}: list only its actions", w.app())).tip("List only this program").click(move |a| a.l.acted.exe = Some(exe.clone()))
}
fn done(v: &View, r: &Row) -> Node {
    let i = v.cat(r);
    let mark = draw(10.0, move |c, r, _| box_of(c, r, i)).w(10.0).m(0.0, 4.0, 0.0, 0.0);
    row(6.0, vec![mark, text(v.done(r), SM, C::T1).star()])
}
fn end_role(v: &View, r: &Row) -> C {
    match v.ended(r) {
        1 => C::Acc,
        4 => C::Warn,
        _ => C::T2,
    }
}
fn why(v: &View, r: &Row) -> String {
    let w = &v.what(r).reason;
    // written down as done, then it failed: the reason it failed
    match v.end(r).filter(|e| &*e.kind == "failed") {
        Some(e) => e.reason.to_string(),
        None if w.is_empty() => "-".into(),
        None => cap(w),
    }
}
fn wide_row(a: &App, v: &View, r: &Row, c: &[usize], days: bool) -> Node {
    let t = |x: String, role: C| text(x, SM, role);
    let k = c.iter().map(|&i| (i, match i {
        0 if days => col(vec![t(hms(r.ts as f64), C::T1).tab(), text(month_day(r.ts as f64), XS, C::T2)]),
        0 => t(hms(r.ts as f64), C::T1).tab(),
        1 => program(v, r),
        2 => t(if r.pid > 0 { r.pid.to_string() } else { "-".into() }, C::T2).tab(),
        3 => done(v, r),
        4 => t(why(v, r), C::T1),
        5 => {
            let (x, y) = lasted(v, r, a.d.up);
            col(vec![t(x, C::T1).tab(), t(y, end_role(v, r)).tab()])
        }
        6 => t(v.what(r).part(), C::T2),
        7 => t(v.end(r).map_or("-".into(), |e| cap(&e.reason)), C::T2),
        _ => t(View::number(r), C::T2).tab(),
    })).collect();
    cells(k).pad(0.0, 5.0, 0.0, 6.0).under(true)
}
fn narrow_row(a: &App, v: &View, r: &Row, c: &[usize], days: bool) -> Node {
    let has = |i: usize| c.contains(&i);
    let mut n = Vec::new();
    let mut top = Vec::new();
    top.extend(has(0).then(|| text(when(r.ts as f64, days), SM, C::T2).tab().one().mid()));
    top.extend(has(1).then(|| program(v, r).mid()));
    top.extend((has(2) && r.pid > 0).then(|| text(format!("process {}", r.pid), SM, C::T2).tab().one().mid()));
    n.push(wrap(SP2, 0.0, top));
    n.extend(has(3).then(|| done(v, r)));
    n.extend(has(4).then(|| text(why(v, r), SM, C::T1)));
    let (x, y) = lasted(v, r, a.d.up);
    // how long, how it ended and which part, on one line
    let mut foot = Vec::new();
    if has(5) && x != "-" {
        foot.extend([(cap(&x), None), (y, Some(end_role(v, r)))]);
    }
    foot.extend(has(6).then(|| (format!("by {}", v.what(r).part()), None)));
    foot.extend(has(8).then(|| (format!("log number {}", View::number(r)), None)));
    let k = foot.len();
    if k > 0 {
        n.push(runs(foot.into_iter().enumerate().map(|(i, (t, role))| Run { text: format!("{}{}", if i == 0 { cap(&t) } else { t }, if i + 1 < k { ", " } else { "" }), strong: false, role }).collect(), SM, C::T2));
    }
    n.extend(v.end(r).filter(|_| has(7)).map(|e| text(format!("Why it ended: {}", e.reason), SM, C::T2)));
    col(n).pad(0.0, 6.0, 0.0, 7.0).under(true)
}
fn data_line(a: &App, i: usize) -> Node {
    text(a.l.acted.line(i).unwrap_or("Reading this line."), XS, C::T1).tab().pad(0.0, 4.0, 0.0, 5.0).under(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn words(n: &Node, o: &mut Vec<String>) {
        o.push(n.words());
        n.kids.iter().for_each(|k| words(k, o));
    }
    /// The page of the fixture with many actions, at a width.
    fn app(w: f32) -> App {
        let mut a = App::new(true, true, w);
        a.d.dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/fixtures/acted/data");
        a.d.now = Some(crate::window::render::ACTED_NOW);
        a.page = LOG;
        a
    }
    fn all(a: &App) -> String {
        let mut o = Vec::new();
        words(&a.root, &mut o);
        o.join("\n")
    }
    #[test]
    fn the_list_scrolls_to_both_ends_with_every_row_reached_once() {
        for w in [340.0, 420.0, 720.0, 1000.0, 1400.0] {
            let mut a = app(w);
            a.l.acted.range = 1;
            a.build();
            let n = a.l.acted.view.as_ref().unwrap().len();
            assert!(n > 200, "{n}");
            let (mut next, mut turns) = (0, 0);
            loop {
                let (top, seen) = (a.l.acted.top.get(), a.l.acted.seen.get());
                assert!(top <= next && seen > 0, "at {w}: a gap before {top}, seen up to {next}");
                next = top + seen;
                turns += 1;
                if !super::super::super::acted::scroll(&mut a, seen as i64) {
                    break;
                }
            }
            assert_eq!(next, n, "at {w}, after {turns} pages");
            assert!(!super::super::super::acted::scroll(&mut a, 1), "at the end the page scrolls instead");
            assert!(super::super::super::acted::scroll(&mut a, -(n as i64)) && a.l.acted.top.get() == 0);
        }
    }
    #[test]
    fn a_click_in_the_picture_filters_the_table_and_a_filter_the_picture() {
        let mut a = app(1000.0);
        a.build();
        let v = a.l.acted.view.clone().unwrap();
        let r = a.rect("acted-pic").unwrap();
        let mine = v.pic.lanes[0].exe.clone();
        // the first program's name, then the fullest column
        a.now.mouse = Some((r.x + 4.0, r.y + SP2 + COL_H + AXIS + 8.0));
        a.press("acted-pic");
        let one = a.l.acted.view.clone().unwrap();
        assert_eq!((a.l.acted.exe.clone(), one.n, one.pic.lanes.len()), (mine, v.pic.lanes[0].n, 1));
        a.l.acted.exe = None;
        a.build();
        let k = (0..v.pic.cols.len()).max_by_key(|i| v.pic.cols[*i].iter().sum::<u32>()).unwrap();
        let geo_x = |t: f64| {
            let left = a.rect("acted-pic").unwrap();
            let widest = v.pic.lanes.iter().map(|l| measure(&a.g, &l.name, XS, false).0).fold(0.0, f32::max);
            Geo { left: (widest + SP3).max(34.0), lane: 20.0, over: false }.x(left, &v.pic, t)
        };
        let (s, e) = slot(&v.pic, k);
        a.now.mouse = Some((geo_x((s as f64 + e as f64) / 2.0), r.y + 20.0));
        a.press("acted-pic");
        assert_eq!(a.l.acted.window, Some((s, e)));
        let w = a.l.acted.view.clone().unwrap();
        // the words over a column count the same in both views, and so does what a click lists
        for data in [false, true] {
            a.l.acted.data = data;
            a.build();
            let v = a.l.acted.view.clone().unwrap();
            for (i, c) in v.pic.cols.iter().enumerate() {
                let n = c.iter().sum::<u32>() as usize;
                let t = tells(&v, &Spot::Slot(i), 1.0).unwrap();
                assert!(t[0].ends_with(&format!(": {}", of_all(n))), "{t:?} but {n}");
            }
        }
        a.l.acted.data = false;
        a.build();
        assert!(w.n == v.pic.cols[k].iter().sum::<u32>() as usize && w.n < v.n, "{} of {}", w.n, v.n);
        assert!(all(&a).contains("Time: "));
        a.press("acted-clear");
        assert_eq!(a.l.acted.view.as_ref().unwrap().n, v.n);
    }
    /// All lines go, however many; a zero in one does not end the text. The clipboard itself only with
    /// PACELINE_OWN_CLIPBOARD=1, for a run started in a window station of its own: never the one of who runs the tests.
    #[test]
    fn a_long_copy_is_whole() {
        let line = "a\0b \u{e9} \u{1f600}\r\n";
        let want = line.replace('\0', " ");
        let mut to = vec![0u16; 64];
        let mut w = Wide { to: to.as_mut_ptr(), room: 60, n: 0 };
        std::io::Write::write_all(&mut w, line.as_bytes()).unwrap();
        assert_eq!(String::from_utf16(&to[..w.n]).unwrap(), want);
        assert_eq!(copy_long(|_| Err::<(), _>(std::io::Error::other("gone"))), Err("gone".into()));
        if std::env::var("PACELINE_OWN_CLIPBOARD").as_deref() != Ok("1") {
            return;
        }
        let n = 3_000_000;
        assert_eq!(copy_long(|w| (0..n).try_for_each(|_| w.write_all(line.as_bytes())).map(|_| n)), Ok(n));
        use windows_sys::Win32::System::{DataExchange::*, Memory::*};
        let t = unsafe {
            assert!(OpenClipboard(std::ptr::null_mut()) != 0);
            let p = GlobalLock(GetClipboardData(13)) as *const u16;
            let t = String::from_utf16(std::slice::from_raw_parts(p, (0..).take_while(|i| *p.add(*i) != 0).count())).unwrap();
            CloseClipboard();
            t
        };
        assert!(t == want.repeat(n), "{} letters", t.len());
        println!("the clipboard held {} letters", t.len());
    }
    #[test]
    fn a_page_left_keeps_nothing() {
        let mut a = app(1000.0);
        a.build();
        assert!(a.l.acted.view.is_some());
        a.page = LOG;
        a.show_page(OVERVIEW);
        assert!(a.l.acted.view.is_none() && a.l.acted.line(0).is_none());
    }
    #[test]
    fn the_time_of_a_slot_reads_as_a_clock() {
        let t = 1_800_000_000 / 3600 * 3600;
        let h = |x: u32| hm(x as f64);
        assert_eq!(span_words(t, t + 3599), format!("{}, {} to {}{}", month_day(t as f64), h(t), if local(t as f64).day == local(t as f64 + 3599.0).day { String::new() } else { format!("{}, ", month_day(t as f64 + 3600.0)) }, h(t + 3600)));
        assert_eq!(span_words(t + 5, t + 5), format!("{}, {}", month_day(t as f64), hms(t as f64 + 5.0)));
    }
}
