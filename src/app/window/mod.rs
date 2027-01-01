//! The Paceline window: its own process, there while it is open. It shows what the web view (src/view.html) shows, in the
//! same words. Closing it ends the process; the tray program goes on (src/app/hub.rs). It reads by itself (the engine's
//! /api/status, the bus, the files on disk), so nothing is lost when it closes.
//!
//! One thread draws and takes the mouse and the keyboard; the reader thread (data.rs) hands it what it read; an action
//! (a button) runs on a thread of its own, and a window that is closed meanwhile only goes away once that is done.
mod access;
pub mod acted;
pub mod blocks;
mod charts;
pub mod choice;
pub mod data;
pub mod fmt;
pub mod glide;
mod heat;
pub mod history;
pub mod orbit;
mod pages;
pub mod procs;
pub mod render;
pub mod ring;
pub mod seen;
pub mod ui;
mod water;

use crate::base::*;
use data::Data;
use seen::{Area, Px};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, AtomicIsize, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};
use ui::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const PAGES: [&str; 7] = ["Overview", "Your rules", "Games", "Details", "Plugins", "Settings", "Decisions log"];
pub const OVERVIEW: usize = 0;
pub const RULES: usize = 1;
pub const GAMES: usize = 2;
pub const DETAILS: usize = 3;
pub const PLUGINS: usize = 4;
pub const SETTINGS: usize = 5;
pub const LOG: usize = 6;

pub const WIN_W: f32 = 1040.0;
const WIN_H: f32 = 860.0;
/// What is left of that inside the frame.
const SHOWN_H: f32 = 821.0;
const MIN_W: f32 = 400.0;
const MIN_H: f32 = 360.0;

const WM_DO: u32 = WM_APP + 30;
/// The timer of what moves.
const STEP: usize = 3;
/// The orbit's box on the page, the picture of the tile "Programs" and that tile.
pub const STAGE: &str = "stage";
/// A text whose colour fades has a tag that begins so and goes on with its value: each has its own memory.
pub const TINT: &str = "tint ";
pub const BLOCKS: &str = "blocks";
pub const PROGRAMS: &str = "programs";
/// Without a compositor it is asked for again after this many seconds.
const ASK_AGAIN: f64 = 30.0;

/// The places where a page is not what it was: (its boxes before, and now).
fn changes(was: &[(R, Option<u64>)], now: &[(R, Option<u64>)]) -> Vec<R> {
    let key = |x: &(R, Option<u64>)| Some(([x.0.x, x.0.y, x.0.w, x.0.h].map(f32::to_bits), x.1?));
    let mut left: std::collections::HashMap<_, i32> = Default::default();
    was.iter().filter_map(key).for_each(|k| *left.entry(k).or_default() += 1);
    let mut v = Vec::new();
    for x in now {
        match key(x).and_then(|k| left.get_mut(&k)).filter(|n| **n > 0) {
            Some(n) => *n -= 1,
            None => v.push(x.0),
        }
    }
    v.extend(was.iter().filter(|x| key(x).is_none_or(|k| match left.get_mut(&k) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    })).map(|x| x.0));
    v
}

/// What the owner has open, typed and chosen: the pages are built from this and the data.
#[derive(Default)]
pub struct Local {
    /// words under the header after an action
    pub say: String,
    pub said: Option<Instant>,
    pub busy: Vec<String>,
    pub range: usize,
    pub open: std::collections::HashSet<String>,
    pub changes_only: bool,
    pub notes_all: bool,
    pub back_armed: Option<Instant>,
    /// what is typed in each field (its id)
    pub text: std::collections::HashMap<String, String>,
    pub edit: Option<pages::rules::Edit>,
    /// the preview of an import, or why there is none
    pub import: Option<Result<serde_json::Value, String>>,
    pub rule_say: String,
    pub game_say: String,
    pub mem_say: String,
    pub ov_say: String,
    /// "Restart Explorer" was clicked: it is asked once; a render: a copy runs meanwhile
    pub explorer_ask: bool,
    pub explorer_copy: bool,
    pub explorer_say: String,
    /// the Decisions log: what it shows, and how
    pub acted: acted::Acted,
    /// a render: every note dismissed
    pub hide_notes: bool,
    /// the Overview: what is open instead of the orbit (pages/overview.rs SHEETS), the program that was pressed, where it may
    /// run, and how the last change of a rule is taken back
    pub sheet: Option<usize>,
    pub sel: String,
    pub lit: Option<Vec<bool>>,
    pub back: Option<pages::rules::Back>,
    /// the block of the tile "Programs" the pointer or the keyboard is on
    pub block: Option<String>,
    /// what stands around the orbit, and the action of it that was pressed
    pub ring: ring::Ring,
    pub act: Option<ring::Act>,
    /// how the tile "Programs" shows them, and how the first page is laid out
    pub tile: choice::Tile,
    pub layout: choice::Page,
}

/// What must run outside the drawing thread's borrow: a menu or a dialog has a message loop of its own.
type Later = Box<dyn FnOnce() -> Option<Box<dyn FnOnce(&mut App)>>>;

pub struct App {
    pub g: Gfx,
    hwnd: isize,
    pub dark: bool,
    dpi: f32,
    size: (i32, i32),
    /// the page's width and the shown height, in device independent pixels
    pub w: f32,
    view_h: f32,
    scroll: f32,
    height: f32,
    pub page: usize,
    pub d: Data,
    pub l: Local,
    root: Node,
    now: Now,
    tip: Option<(String, Instant, (f32, f32))>,
    later: Vec<Later>,
    access: Option<access::Access>,
    pub headless: bool,
    /// restarts Windows' Explorer; without a window (a picture, a test) never the real one
    pub explorer: fn() -> Result<String, String>,
    /// the page as it is drawn, and the same with what moves laid over it: what the window shows
    back: Option<Back>,
    front: Option<Back>,
    /// what of the page, and of what is shown, is still to be drawn: what cannot be seen waits here
    dirty: Area,
    stale: Area,
    /// the part of the window that can be seen
    seen: Area,
    hidden: bool,
    pub scene: Rc<RefCell<orbit::Scene>>,
    pub blocks: Rc<RefCell<blocks::Blocks>>,
    /// Windows' compositor, which moves the pictures of the Overview; None: this program does it itself. How one is made, when
    /// it is asked for again, and since when this one is there
    stage: Option<Box<dyn glide::Stage>>,
    make: fn(isize) -> Result<Box<dyn glide::Stage>, String>,
    again: f64,
    made: f64,
    /// what the compositor was given last, for a page moved down by so much; whether it moves, and whether it needs new ways,
    /// or the held program a new place
    /// (the first `orbs` of them are the orbit's, the others the tile's "Programs" and the words over it; each of the two goes on
    /// while it is seen itself: `live`, `tile_live`. `retile`: only the tile's are to be made again)
    shown: Vec<glide::Layer>,
    orbs: usize,
    down: f32,
    live: bool,
    tile_live: bool,
    retile: bool,
    /// the places, the scale and the theme they were made for
    laid_for: u64,
    fresh: bool,
    nudge: bool,
    planned: f64,
    /// on battery: even steps, at most 60 a second
    saving: fn(Option<glide::Steps>) -> Option<glide::Steps>,
    steps: Option<glide::Steps>,
    /// the blocks are on their way to a new picture, or what follows from its end is still to be done
    film: bool,
    /// where this program drew the words of a block last
    tipped: std::cell::Cell<Option<R>>,
    /// another ring came around the orbit: what was there before, until when it fades
    swap: Option<(f64, Vec<glide::Layer>)>,
    /// the same for another look of the tile "Programs"; and for another layout of the page: all of the window as it was, for
    /// a page moved down by so much
    tile_swap: Option<(f64, Vec<glide::Layer>)>,
    veil: Option<(f64, Vec<glide::Layer>, f32)>,
    /// the old colours of single values that fade now, each since its own moment
    tones: Vec<(f64, glide::Layer, f32)>,
    /// the tinted texts of the window as it was drawn last: each by its own name, where it stands and its colours
    tints: Vec<(&'static str, R, Vec<C>)>,
    /// the size and the scale of the window the tile was laid out for
    framed: ((i32, i32), u32),
    /// the orbit is on the page
    stands: bool,
    /// the next step of the water is to be drawn by this program
    ripple: bool,
    /// when this program drew the last step of the water
    rippled: f64,
    /// how full each room of the Details page is drawn (pages/details.rs `rooms`)
    pub levels: Rc<RefCell<Vec<f32>>>,
    moved: Vec<orbit::Mover>,
    laid: Vec<R>,
    looks: Vec<(R, Option<u64>)>,
    stepped: Option<Instant>,
    /// where the mouse went down
    from: Option<(f32, f32)>,
    /// how many pixels of the page and of the window were drawn so far
    pub drawn: (i64, i64),
    /// paceline.exe with these words; without a window never the real one
    pub paceline: fn(&[&str]) -> crate::rules::Reply,
}
/// The bitmap the window is drawn in before it is shown (no flicker).
pub struct Back {
    pub dc: HDC,
    bmp: HBITMAP,
    was: HGDIOBJ,
    pub size: (i32, i32),
}
impl Drop for Back {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.was);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}
impl Back {
    pub fn new(w: i32, h: i32) -> Back {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w.max(1), biHeight: -h.max(1), biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            Back { dc, bmp, was: SelectObject(dc, bmp), size: (w, h) }
        }
    }
    /// The same picture once more, with nothing to see through.
    fn copy(&self) -> Back {
        let b = Back::new(self.size.0, self.size.1);
        let n = (self.size.0.max(1) * self.size.1.max(1)) as usize;
        unsafe {
            BitBlt(b.dc, 0, 0, self.size.0, self.size.1, self.dc, 0, 0, SRCCOPY);
            GdiFlush();
            let mut m: BITMAP = std::mem::zeroed();
            if GetObjectW(b.bmp, std::mem::size_of::<BITMAP>() as i32, &mut m as *mut _ as _) != 0 && !m.bmBits.is_null() {
                std::slice::from_raw_parts_mut(m.bmBits as *mut u8, n * 4).chunks_exact_mut(4).for_each(|p| p[3] = 255);
            }
        }
        b
    }
    /// What is drawn in it: BGRX, the top line first.
    fn pixels(&self) -> Vec<u8> {
        let (w, h) = self.size;
        let mut px = vec![0u8; (w * h * 4) as usize];
        unsafe {
            GdiFlush();
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            SelectObject(self.dc, self.was);
            GetDIBits(self.dc, self.bmp, 0, h as u32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
            SelectObject(self.dc, self.bmp);
        }
        px
    }
}

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }
static HWND_: AtomicIsize = AtomicIsize::new(0);
/// Actions that run now: the process stays until they are done.
static ACTIONS: AtomicUsize = AtomicUsize::new(0);

/// The exit code for "open me again at once".
pub const AGAIN: i32 = 3;
static CODE: AtomicI32 = AtomicI32::new(0);

type Do = Box<dyn FnOnce(&mut App) + Send>;
/// Runs `f` on the window's thread, then draws again.
pub fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let b: Box<Do> = Box::new(Box::new(f));
    let p = Box::into_raw(b);
    if unsafe { PostMessageW(HWND_.load(SeqCst) as HWND, WM_DO, 0, p as isize) } == 0 {
        drop(unsafe { Box::from_raw(p) });
    }
}
fn with(f: impl FnOnce(&mut App)) -> bool {
    APP.with(|a| match a.try_borrow_mut() {
        Ok(mut g) => match g.as_mut() {
            Some(x) => {
                f(x);
                true
            }
            None => false,
        },
        Err(_) => false,
    })
}

pub fn system_dark() -> bool {
    use windows_sys::Win32::System::Registry::*;
    let (mut v, mut n) = (1u32, 4u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, ids(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize").as_ptr(), ids("AppsUseLightTheme").as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), &mut v as *mut _ as _, &mut n) };
    r == 0 && v == 0
}

impl App {
    pub fn new(headless: bool, dark: bool, w: f32) -> App {
        let g = Gfx::new().expect("Windows' drawing (Direct2D) did not start");
        // a window opens before its reader has read the files (data.rs)
        let ov = std::sync::Arc::new(history::Overview { unread: !headless, ..Default::default() });
        App { g, hwnd: 0, dark, dpi: 96.0, size: (0, 0), w, view_h: SHOWN_H, scroll: 0.0, height: 0.0, page: 0, d: Data { ov, ..Default::default() }, l: Local { range: 1, ..Default::default() }, root: col(vec![]), now: Now::default(), tip: None, later: vec![], access: None, headless, explorer: if headless { || Err("no window, no restart".into()) } else { || paceline::explorer::restart(&root(), "button") }, back: None, front: None, dirty: Area::default(), stale: Area::default(), seen: Area::default(), hidden: false, scene: Default::default(), blocks: Default::default(), stage: None, make: if headless { |_| Err("no window".into()) } else { glide::dwm }, again: 0.0, made: f64::MIN, shown: vec![], orbs: 0, down: 0.0, live: false, tile_live: false, retile: false, laid_for: 0, fresh: true, nudge: false, planned: 0.0, saving: if headless { |_| None } else { glide::saving }, steps: None, film: false, tipped: Default::default(), swap: None, tile_swap: None, veil: None, tones: vec![], tints: vec![], framed: ((0, 0), 0), stands: false, ripple: false, rippled: f64::MIN, levels: Default::default(), moved: vec![], laid: vec![], looks: vec![], stepped: None, from: None, drawn: (0, 0), paceline: if headless { |_| crate::rules::Reply { err: "no window, no change".into(), ..Default::default() } } else { crate::rules::run } }
    }
    /// The width of a card's content on this page.
    pub fn inner(&self) -> f32 {
        (self.w - 2.0 * SP4).min(PAGE_MAX) - 2.0 * SP5
    }
    /// Tables turn into two-line rows under this width.
    pub fn narrow(&self) -> bool {
        self.inner() < 640.0
    }
    pub fn time(&self) -> f64 {
        self.d.now.unwrap_or_else(|| paceline::util::now_ms() as f64 / 1000.0)
    }
    /// Builds the page from the data and lays it out.
    pub fn build(&mut self) {
        if self.page == LOG {
            acted::ask(self);
        }
        // a pressed program that ended is not looked at any more
        if !self.l.sel.is_empty() && !self.d.procs.groups.iter().any(|g| g.name.eq_ignore_ascii_case(&self.l.sel)) {
            self.l.sel.clear();
        }
        let mut root = pages::page(self);
        self.height = root.lay(&self.g, 0.0, 0.0, self.w);
        self.root = root;
        self.take_blocks();
        self.take_scene();
        if self.levels.borrow().len() != self.d.cores.len() {
            *self.levels.borrow_mut() = self.d.cores.clone();
        }
        if !self.headless {
            data::show_load(self.page == OVERVIEW && self.l.sheet == Some(pages::LOAD_SHEET));
        }
        if self.filling() {
            self.stepped = Some(Instant::now());
            self.pace();
        }
        // only what is not as it was is drawn again
        let mut looks = Vec::new();
        self.root.looks(&mut looks);
        let mouse = self.now.mouse;
        let mut pointed = false;
        self.root.walk(&mut |n| {
            pointed |= n.hover && mouse.is_some_and(|(x, y)| n.r.has(x, y));
            true
        });
        if pointed {
            self.redraw();
        } else {
            changes(&self.looks, &looks).into_iter().for_each(|r| self.dirt(r));
        }
        self.looks = looks;
        if self.headless {
            return;
        }
        self.scroll_to(self.scroll);
        // the focused control is gone: the focus goes to nothing, never to another control
        if !self.now.focus.is_empty() && !self.stops().iter().any(|s| *s == self.now.focus) {
            self.now.focus.clear();
        }
        self.tell_reader();
        self.wake();
    }
    /// The tile "Programs" takes what the page was built from.
    fn take_blocks(&mut self) {
        let Some(r) = self.rect(BLOCKS) else { return };
        let (t, still) = (self.scene.borrow().now(), self.scene.borrow().still);
        let Some(l) = self.blocks.borrow_mut().next.take() else { return };
        self.blocks.borrow_mut().k = self.dpi / 96.0;
        // (a card came or went: the picture is as high as the room it has now)
        let was = self.blocks.borrow().r;
        let as_drawn = self.front.as_ref().is_some_and(|f| f.size == self.size) && self.framed == (self.size, self.dpi.to_bits());
        if was.w > 0.0 && was != r && self.veil.is_none() && as_drawn {
            self.cover();
        }
        self.tint(as_drawn);
        self.framed = (self.size, self.dpi.to_bits());
        // another look comes in over the one that is there
        if self.scene.borrow().glides() && self.on_orbit() && self.veil.is_none() && l.tile != self.blocks.borrow().tile() {
            let old = self.shown.iter().skip(self.orbs).filter(|x| x.key.starts_with("blocks ")).map(|x| x.held(t)).collect::<Vec<_>>();
            self.tile_swap = (!old.is_empty()).then_some((t, old));
        }
        if self.blocks.borrow_mut().take(&self.g, l, r, t, still) {
            self.film = self.blocks.borrow().runs(t);
            if !self.scene.borrow().glides() {
                self.dirt(r);
            }
            if !self.film {
                self.point_again();
            }
        }
        self.fresh = true;
    }
    /// The orbit takes what the page was built from.
    fn take_scene(&mut self) {
        let r = self.rect(STAGE);
        self.stands = r.is_some();
        let Some(r) = r else {
            // (a layout without the orbit)
            let mut s = self.scene.borrow_mut();
            (s.next, s.r, s.hold) = (None, R::default(), false);
            drop(s);
            self.fresh = true;
            return self.place();
        };
        self.fresh = true;
        let due = {
            let mut s = self.scene.borrow_mut();
            s.k = self.dpi / 96.0;
            let Some(m) = s.next.take() else { return };
            s.take(&self.g, m, r);
            // the one the pointer rested on is gone: nothing holds the circle any more
            s.hold = s.hold && self.now.hover.strip_prefix("orb-").is_some_and(|k| s.shows(k));
            s.due()
        };
        self.place();
        due.into_iter().for_each(|r| self.dirt(r));
        self.stepped.get_or_insert(Instant::now());
        self.pace();
    }
    /// The controls of what moves go with it.
    fn place(&mut self) {
        let s = self.scene.clone();
        let s = s.borrow();
        self.root.walk_mut(&mut |n| {
            if n.tag == "key" {
                n.r = if n.id == "tile-3" { self.blocks.borrow().jobs_box() } else { self.blocks.borrow().r };
            }
            if n.tag == "orb" {
                n.r = if n.id == orbit::HEART { s.heart() } else { s.place(&n.id[4..]).unwrap_or_default() };
            }
        });
    }
    /// Every control of the orbit, and every block, is where its picture is seen at this moment.
    fn sync(&mut self) {
        let t = self.scene.borrow().now();
        self.blocks.borrow_mut().at = t;
        if self.scene.borrow().glides() && self.on_orbit() {
            self.scene.borrow_mut().sync();
            self.place();
        }
    }
    fn tell_reader(&mut self) {
        self.sync();
        let Some(mut a) = self.access.take() else { return };
        a.update(self);
        self.access = Some(a);
    }
    /// All of the window is drawn again.
    pub fn redraw(&mut self) {
        self.dirty = Area::of([0, 0, self.size.0, self.size.1]);
        self.fresh = true;
        self.wake();
    }
    /// A place of the page, in the window's pixels.
    fn px(&self, r: R) -> Px {
        let k = self.dpi / 96.0;
        let y = r.y - self.scroll;
        [((r.x * k).floor() as i32).max(0), ((y * k).floor() as i32).max(0), ((r.right() * k).ceil() as i32).min(self.size.0), (((y + r.h) * k).ceil() as i32).min(self.size.1)]
    }
    /// This place of the page is drawn again.
    pub fn dirt(&mut self, r: R) {
        let r = self.px(r.grown(1.0));
        self.dirty.add(r);
        self.wake();
    }
    /// A control looks different now (pointed at, pressed, with the keyboard's frame).
    fn mark(&mut self, id: &str) {
        self.fresh = true;
        if let Some(i) = id.strip_prefix("orb-act:") {
            let on = |id: &str| id.strip_prefix("orb-act:").and_then(|i| i.parse().ok());
            let r = self.scene.borrow().place(&format!("{}{i}", orbit::ACT));
            self.scene.borrow_mut().on = (on(&self.now.hover), on(&self.now.focus));
            if let Some(r) = r.filter(|_| !self.scene.borrow().glides()) {
                self.dirt(r);
            }
            return self.wake();
        }
        if id == orbit::HEART {
            let r = self.scene.borrow().r;
            let r = self.px(r.grown(4.0));
            self.stale.add(r);
            self.wake();
        } else if let Some(r) = self.rect(id).filter(|_| !id.starts_with("orb-")) {
            self.dirt(r.grown(7.0));
        } else {
            self.wake();
        }
    }
    /// Windows asks for a picture soon.
    fn wake(&self) {
        if !self.headless {
            unsafe { InvalidateRect(self.hwnd as HWND, &RECT { left: 0, top: 0, right: 1, bottom: 1 }, 0) };
        }
    }
    pub fn show_page(&mut self, i: usize) {
        // the Overview's own tab goes back to the orbit
        pages::close_sheet(self);
        if i != self.page {
            if self.page == LOG {
                acted::close(self);
            }
            (self.page, self.scroll) = (i, 0.0);
            self.l.explorer_ask = false;
            self.redraw();
            self.l.say.clear();
            self.l.said = None;
            data::look_now(i);
        }
    }
    /// Runs `work` off this thread, then `done` here with its result. `what` is off until then; a second click does nothing.
    pub fn act<T: Send + 'static>(&mut self, what: &str, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(&mut App, T) + Send + 'static) {
        if self.busy(what) {
            return;
        }
        self.l.busy.push(what.to_string());
        ACTIONS.fetch_add(1, SeqCst);
        let key = what.to_string();
        std::thread::spawn(move || {
            let r = work();
            post(move |a| {
                a.l.busy.retain(|b| *b != key);
                done(a, r);
                data::look_now(a.page);
            });
            ACTIONS.fetch_sub(1, SeqCst);
        });
    }
    pub fn busy(&self, what: &str) -> bool {
        self.l.busy.iter().any(|b| b == what)
    }
    /// Where a control or a drawing is on the page.
    pub fn rect(&self, id: &str) -> Option<R> {
        let mut r = None;
        self.root.walk(&mut |n| {
            if n.id == id {
                r = Some(n.r);
            }
            true
        });
        r
    }
    /// A list of choices at the control; `pick` gets the chosen number.
    pub fn choose(&mut self, at: &str, items: Vec<String>, now: usize, pick: impl Fn(&mut App, usize) + 'static) {
        let r = self.rect(at).unwrap_or_default();
        let k = self.dpi / 96.0;
        let (h, x, y) = (self.hwnd, (r.x * k) as i32, ((r.bottom() + 2.0 - self.scroll) * k) as i32);
        self.later.push(Box::new(move || unsafe {
            let m = CreatePopupMenu();
            for (i, t) in items.iter().enumerate() {
                AppendMenuW(m, MF_STRING | if i == now { MF_CHECKED } else { 0 }, i + 1, ids(t).as_ptr());
            }
            let mut p = POINT { x, y };
            ClientToScreen(h as HWND, &mut p);
            let id = TrackPopupMenuEx(m, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, h as HWND, std::ptr::null());
            DestroyMenu(m);
            (id > 0).then(|| Box::new(move |a: &mut App| pick(a, id as usize - 1)) as Box<dyn FnOnce(&mut App)>)
        }));
    }
    /// The same for a few lists in one, each with its own choice; `pick` gets the list and the number in it.
    pub fn choose_of(&mut self, at: &str, lists: Vec<(Vec<String>, usize)>, pick: impl Fn(&mut App, usize, usize) + 'static) {
        let r = self.rect(at).unwrap_or_default();
        let k = self.dpi / 96.0;
        let (h, x, y) = (self.hwnd, (r.x * k) as i32, ((r.bottom() + 2.0 - self.scroll) * k) as i32);
        self.later.push(Box::new(move || unsafe {
            let m = CreatePopupMenu();
            for (j, (items, now)) in lists.iter().enumerate() {
                if j > 0 {
                    AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
                }
                for (i, t) in items.iter().enumerate() {
                    AppendMenuW(m, MF_STRING | if i == *now { MF_CHECKED } else { 0 }, j * 100 + i + 1, ids(t).as_ptr());
                }
            }
            let mut p = POINT { x, y };
            ClientToScreen(h as HWND, &mut p);
            let id = TrackPopupMenuEx(m, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, h as HWND, std::ptr::null());
            DestroyMenu(m);
            (id > 0).then(|| Box::new(move |a: &mut App| pick(a, (id as usize - 1) / 100, (id as usize - 1) % 100)) as Box<dyn FnOnce(&mut App)>)
        }));
    }
    /// The open-file dialog; `pick` gets the file.
    pub fn open_file(&mut self, title: &str, filter: &str, pick: impl Fn(&mut App, String) + 'static) {
        self.ask_file(title, filter, None, pick)
    }
    /// The save-file dialog, with a name to start from and the ending a name without one gets; it asks before a file is
    /// written over. `pick` gets the file.
    pub fn save_file(&mut self, title: &str, filter: &str, name: &str, ending: &str, pick: impl Fn(&mut App, String) + 'static) {
        self.ask_file(title, filter, Some((name.to_string(), ids(ending))), pick)
    }
    fn ask_file(&mut self, title: &str, filter: &str, save: Option<(String, Vec<u16>)>, pick: impl Fn(&mut App, String) + 'static) {
        let (h, title, filter) = (self.hwnd, ids(title), ids(&filter.replace('|', "\0")));
        self.later.push(Box::new(move || unsafe {
            use windows_sys::Win32::UI::Controls::Dialogs::*;
            let mut f2 = filter.clone();
            f2.push(0);
            let mut buf = [0u16; 2048];
            let mut o: OPENFILENAMEW = std::mem::zeroed();
            o.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
            (o.hwndOwner, o.lpstrFilter, o.lpstrFile, o.nMaxFile, o.lpstrTitle) = (h as HWND, f2.as_ptr(), buf.as_mut_ptr(), buf.len() as u32, title.as_ptr());
            o.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
            let got = match &save {
                Some((name, ending)) => {
                    name.encode_utf16().take(buf.len() - 1).enumerate().for_each(|(i, c)| buf[i] = c);
                    (o.lpstrDefExt, o.lpstrFile) = (ending.as_ptr(), buf.as_mut_ptr());
                    o.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY;
                    GetSaveFileNameW(&mut o)
                }
                None => GetOpenFileNameW(&mut o),
            };
            if got == 0 {
                return None;
            }
            let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
            let path = String::from_utf16_lossy(&buf[..n]);
            Some(Box::new(move |a: &mut App| pick(a, path)) as Box<dyn FnOnce(&mut App)>)
        }));
    }

    // ---------- drawing ----------

    /// Draws what is due and can be seen into `out`. The rest stays due.
    fn show(&mut self, out: HDC) {
        let (w, h) = self.size;
        if w <= 0 || h <= 0 {
            return;
        }
        if self.back.as_ref().is_none_or(|b| b.size != (w, h)) {
            self.front = None;
            self.back = None;
            (self.back, self.front) = (Some(Back::new(w, h)), Some(Back::new(w, h)));
            self.dirty = Area::of([0, 0, w, h]);
            self.stale = self.dirty.clone();
        }
        let k = self.dpi / 96.0;
        self.mark_tile();
        // the page itself
        let mut now = self.dirty.shared(&self.seen);
        if !now.is_empty() {
            // a few boxes one by one, many of them as the one around them
            if now.boxes().len() > 6 {
                now = Area::of(now.around().unwrap()).shared(&self.seen);
            }
            self.dirty = self.dirty.without(&now);
            self.stale.add_all(&now);
            self.drawn.0 += now.size();
            let back = self.back.as_ref().unwrap();
            if let Ok(c) = Canvas::on(&self.g, windows::Win32::Graphics::Gdi::HDC(back.dc), w, h, self.dpi, self.dark) {
                let view = R::new(0.0, self.scroll, self.w, h as f32 / k);
                for b in now.boxes() {
                    let r = R::new(b[0] as f32 / k, b[1] as f32 / k, (b[2] - b[0]) as f32 / k, (b[3] - b[1]) as f32 / k);
                    c.origin(0.0);
                    c.clip(r, || {
                        c.clear(C::Bg);
                        c.origin(-self.scroll);
                        self.root.paint(&c, R::new(r.x, r.y + self.scroll, r.w, r.h), &self.now);
                        if self.on_orbit() && !self.scene.borrow().glides() {
                            self.paint_blocks(&c);
                        }
                        c.tips_now(view);
                        c.origin(0.0);
                        self.paint_tip(&c);
                    });
                }
                c.end();
            }
        }
        // what moves: where it was and where it is now
        let s = self.scene.clone();
        let mut s = s.borrow_mut();
        let on = self.on_orbit() && self.stands;
        let movers = if on && !s.glides() { s.movers(&self.g, self.dpi, self.dark, self.scroll, &self.now) } else { vec![] };
        for (a, b) in [(&self.moved, &movers), (&movers, &self.moved)] {
            for m in a.iter().filter(|m| !b.contains(m)) {
                self.stale.add([m.r[0].max(0), m.r[1].max(0), m.r[2].min(w), m.r[3].min(h)]);
            }
        }
        self.moved = movers;
        let over = if on { s.over(&self.now) } else { vec![] };
        for r in self.laid.iter().chain(&over) {
            let r = self.px(r.grown(4.0));
            self.stale.add(r);
        }
        self.laid = over;
        let go = self.stale.shared(&self.seen);
        if go.is_empty() {
            return;
        }
        self.stale = self.stale.without(&go);
        self.drawn.1 += go.size();
        let (back, front) = (self.back.as_ref().unwrap(), self.front.as_ref().unwrap());
        unsafe {
            for b in go.boxes() {
                BitBlt(front.dc, b[0], b[1], b[2] - b[0], b[3] - b[1], back.dc, b[0], b[1], SRCCOPY);
            }
            if !self.laid.is_empty() {
                if let Ok(c) = Canvas::on(&self.g, windows::Win32::Graphics::Gdi::HDC(front.dc), w, h, self.dpi, self.dark) {
                    for b in go.boxes() {
                        c.origin(0.0);
                        c.clip(R::new(b[0] as f32 / k, b[1] as f32 / k, (b[2] - b[0]) as f32 / k, (b[3] - b[1]) as f32 / k), || {
                            c.origin(-self.scroll);
                            s.draw_over(&c, &self.now);
                        });
                    }
                    c.end();
                }
            }
            for b in go.boxes() {
                let clip = CreateRectRgn(b[0], b[1], b[2], b[3]);
                SelectClipRgn(front.dc, clip);
                self.moved.iter().filter(|m| m.r[0] < b[2] && b[0] < m.r[2] && m.r[1] < b[3] && b[1] < m.r[3]).for_each(|m| s.lay(m, front.dc));
                SelectClipRgn(front.dc, std::ptr::null_mut());
                DeleteObject(clip);
                if !out.is_null() {
                    BitBlt(out, b[0], b[1], b[2] - b[0], b[3] - b[1], front.dc, b[0], b[1], SRCCOPY);
                }
            }
        }
    }
    /// The words at a control the pointer rests on.
    fn paint_tip(&self, c: &Canvas) {
        // (over the compositor's pictures it is one of them)
        if self.on_orbit() && self.scene.borrow().glides() {
            return;
        }
        if let Some((n, _)) = self.tip_node() {
            n.paint(c, R::new(0.0, 0.0, self.w, self.view_h), &Now::default());
        }
    }
    /// Those words and their box in the window.
    fn tip_node(&self) -> Option<(Node, R)> {
        let (t, since, (x, y)) = self.tip.as_ref()?;
        if since.elapsed() < Duration::from_millis(500) {
            return None;
        }
        let mut n = text(t.clone(), SM, C::T1).max(320.0).hug().pad(10.0, 6.0, 10.0, 7.0).bg(C::S1).line(C::Ctrl).rad(4.0);
        let need = n.nat(&self.g).min(340.0);
        let th = n.lay(&self.g, x.min(self.w - need - 8.0).max(4.0), y + 20.0, need);
        if y + 20.0 + th > self.view_h {
            n.shift(0.0, -th - 26.0);
        }
        let r = n.r;
        Some((n, r))
    }
    /// What the tile "Programs" has over its blocks: the one that is pointed at with its words, and the keyboard's frame.
    fn paint_blocks(&self, c: &Canvas) {
        self.blocks.borrow().paint_mark(c, self.l.block.as_deref(), self.on_blocks());
        let tip = self.block_tip();
        self.tipped.set(tip.as_ref().map(|x| x.1));
        if let Some((n, r)) = tip {
            n.paint(c, r, &Now::default());
        }
    }
    /// The keyboard is on the tile "Programs": on its jobs (true), or on the others.
    fn on_blocks(&self) -> Option<bool> {
        self.root_tag(&self.now.focus).filter(|t| *t == "key").map(|_| self.now.focus == "tile-3")
    }
    fn root_tag(&self, id: &str) -> Option<&'static str> {
        let mut t = None;
        self.root.walk(&mut |n| {
            if !id.is_empty() && n.id == id {
                t = Some(n.tag);
            }
            true
        });
        t
    }
    /// The words of the block that is pointed at, over the tile or under it: they never cover the block.
    fn block_tip(&self) -> Option<(Node, R)> {
        let b = self.blocks.borrow();
        let k = self.l.block.as_ref()?;
        let at = b.rests(k)?;
        let mut n = col(b.words(k).into_iter().enumerate().map(|(i, l)| if i == 0 { text(l, XS, C::T1).strong() } else { text(l, XS, C::T1) }).collect()).pad(SP2, SP1, SP2, 6.0).bg(C::S1).line(C::Ctrl).rad(4.0);
        let w = n.nat(&self.g).min(320.0).min(self.w - 2.0 * SP2);
        let x = (at.x + at.w / 2.0 - w / 2.0).clamp(SP2, (self.w - SP2 - w).max(SP2));
        let h = n.lay(&self.g, 0.0, 0.0, w);
        let y = if b.r.y - h - 6.0 >= self.scroll { b.r.y - h - 6.0 } else { b.r.bottom() + 6.0 };
        n.shift(x, y);
        Some((n, R::new(x, y, w, h)))
    }
    /// Another block is pointed at, or none.
    pub fn point_block(&mut self, k: Option<String>) {
        if k == self.l.block {
            return;
        }
        self.l.block = k;
        self.retile = true;
        if !self.scene.borrow().glides() {
            self.tile_places().into_iter().for_each(|r| self.dirt(r));
        }
        self.wake();
    }
    /// What this program draws of the tile: its blocks with their frame, the words of one where they were and where they are.
    fn tile_places(&self) -> Vec<R> {
        let r = self.blocks.borrow().r.grown(6.0);
        [Some(r), self.tipped.get(), self.block_tip().map(|x| x.1)].into_iter().flatten().collect()
    }
    /// The blocks lie elsewhere now: the pointer is on another one, and one that is gone is pointed at no more.
    fn point_again(&mut self) {
        let mouse = self.now.mouse.filter(|_| self.now.hover == PROGRAMS && self.on_blocks().is_none());
        let k = match mouse {
            Some((x, y)) => self.blocks.borrow().hit(x, y),
            None => self.l.block.clone().filter(|k| self.blocks.borrow().place(k).is_some()),
        };
        self.point_block(k);
    }
    /// The blocks go on to their new picture. This program draws the next step of it, all of it once it is over; the compositor
    /// needs new pictures only for the frame of the one that is pointed at, and when it is over.
    fn film(&mut self) {
        let t = self.scene.borrow().now();
        let mine = self.on_orbit() && !self.scene.borrow().glides();
        let step = std::mem::take(&mut self.ripple) && mine;
        // (between two steps of its own the water stands: what is drawn of it for another reason fits to the rest)
        if step || self.film || !mine || !self.ripples() || self.wave_in(t) <= 0.0 {
            self.blocks.borrow_mut().at = t;
            self.rippled = t;
        }
        if step {
            self.tile_places().into_iter().for_each(|r| self.dirty.add(self.px(r.grown(1.0))));
        }
        if !self.film {
            return;
        }
        self.film = self.on_orbit() && self.blocks.borrow().runs(t);
        if self.scene.borrow().glides() {
            // (in the water the marks go with the bubbles)
            self.retile |= !self.film || self.marks_block() && !self.blocks.borrow().wet();
        } else if self.on_orbit() {
            // (it is drawn in this very step: Windows is not asked for another one)
            self.tile_places().into_iter().for_each(|r| self.dirty.add(self.px(r.grown(1.0))));
        }
        if !self.film {
            self.point_again();
        }
    }
    /// Seconds until the next step of the water, where this program draws it.
    fn wave_in(&self, t: f64) -> f64 {
        let gone = t - self.rippled;
        if gone < 0.0 { 0.0 } else { (water::STEP - gone).max(0.0) }
    }
    /// The pointer or the keyboard is on the blocks.
    fn marks_block(&self) -> bool {
        self.l.block.is_some() || self.on_blocks().is_some()
    }

    // ---------- the compositor ----------

    /// Who moves the pictures: Windows' compositor, when there is one. One that is lost is made again at once, and while there
    /// is none (no graphics card, a remote desktop, "less motion") this program draws all of it itself.
    fn ready(&mut self) {
        let (t, still) = (self.scene.borrow().now(), self.scene.borrow().still);
        if self.stage.as_ref().is_some_and(|s| !s.alive()) {
            self.lose("it stopped", t);
        }
        if still {
            self.stage = None;
        } else if self.stage.is_none() && !self.hidden && self.on_orbit() && t >= self.again {
            match (self.make)(self.hwnd) {
                Ok(s) => (self.stage, self.made, self.fresh, self.shown) = (Some(s), t, true, vec![]),
                Err(e) => {
                    if self.again == 0.0 && !self.headless {
                        log(&format!("the window moves its pictures itself: {e}"));
                    }
                    self.again = t + ASK_AGAIN;
                }
            }
        }
        let on = self.stage.is_some();
        if self.scene.borrow().glides() != on {
            self.scene.borrow_mut().glide_on(on);
            (self.live, self.tile_live, self.nudge, self.swap, self.tile_swap, self.veil) = (false, false, false, None, None, None);
            self.tones.clear();
            self.shown.clear();
            self.redraw();
        }
    }
    /// Another ring around the orbit: chosen, kept, and faded in over what is there now.
    pub fn set_ring(&mut self, r: ring::Ring) {
        if r == self.l.ring {
            return;
        }
        if !self.headless && !crate::base::update_app_json(|o| {
            o[ring::KEY] = ring::ALL.iter().find(|x| x.0 == r).map_or("", |x| x.1).into();
            true
        }) {
            pages::say(self, "Could not save what is around the orbit: app.json cannot be read or written.");
            return;
        }
        (self.l.ring, self.l.act) = (r, None);
        let t = self.scene.borrow().now();
        if self.scene.borrow().glides() && self.on_orbit() {
            let old = self.shown.iter().take(self.orbs).filter(|l| !l.key.starts_with("tip ")).map(|l| l.held(t)).collect();
            self.swap = Some((t, old));
        }
        if !self.headless {
                data::look_now(self.page);
        }
    }
    /// Another look of the tile "Programs": chosen, kept, and faded in over the one that is there.
    pub fn set_tile(&mut self, x: choice::Tile) {
        if x == self.l.tile || !self.keep(choice::Tile::KEY, x.key(), "the look of the programs") {
            return;
        }
        (self.l.tile, self.l.block) = (x, None);
    }
    /// Another layout of the Overview. The window as it was fades out over the new one.
    pub fn set_layout(&mut self, x: choice::Page) {
        if x == self.l.layout || !self.keep(choice::Page::KEY, x.key(), "the layout") {
            return;
        }
        (self.l.layout, self.l.block) = (x, None);
        self.cover();
        self.redraw();
    }
    /// The window as it is now stays over what comes, and fades.
    fn cover(&mut self) {
        if self.scene.borrow().glides() && self.on_orbit() && !self.hidden && !self.shown.is_empty() {
            let t = self.scene.borrow().now();
            let mut old: Vec<glide::Layer> = self.front.as_ref().map(|f| {
                let copy = Rc::new(f.copy());
                let still = glide::Track::still;
                let of = number_of(("veil", t.to_bits()));
                let y = (self.scroll * self.dpi / 96.0).round();
                glide::Layer { key: format!("veil {of:x}"), pic: glide::Pic { of, make: Rc::new(move |_| copy.copy()) }, mid: (0.0, 0.0), x: still(0.0), y: still(y), turn: still(0.0), size: still(1.0), a: still(1.0), cut: None, clip: None }
            }).into_iter().collect();
            old.extend(self.shown.iter().filter(|l| !l.key.starts_with("tip ") && !l.key.starts_with("block tip") && (!l.key.starts_with("veil") || l.key.starts_with("veil tint"))).map(|l| l.held(t)));
            self.tones.clear();
            old.iter_mut().for_each(|l| l.key = format!("veil {}", l.key));
            (self.veil, self.swap, self.tile_swap) = (Some((t, old, self.scroll)), None, None);
        }
    }
    /// A tinted text has another colour: what stood there fades out over it. Only those boxes, so what moves is not held.
    fn tint(&mut self, as_drawn: bool) {
        let mut now = Vec::new();
        self.root.walk(&mut |n| {
            if let (true, ui::K::Text { runs, font, .. }) = (n.tag.starts_with(TINT), &n.k) {
                now.push((n.tag, n.r, runs.iter().map(|r| r.role.unwrap_or(font.role)).collect()));
            }
            true
        });
        let was = std::mem::replace(&mut self.tints, now);
        // (without a compositor, and with "less motion", a colour changes at once; while the whole window fades it goes along)
        if !as_drawn || self.hidden || self.veil.is_some() || self.shown.is_empty() || !self.scene.borrow().glides() || !self.on_orbit() {
            return;
        }
        let Some(front) = &self.front else { return };
        let changed: Vec<(&str, R, R)> = self.tints.iter().filter_map(|b| was.iter().find(|a| a.0 == b.0 && a.2 != b.2).map(|a| (a.0, a.1, b.1))).collect();
        if changed.is_empty() {
            return;
        }
        let (t, k) = (self.scene.borrow().now(), self.dpi / 96.0);
        let copy = Rc::new(front.copy());
        let of = number_of(("veil tint", t.to_bits()));
        let y = (self.scroll * k).round();
        let still = glide::Track::still;
        // (one that changes again while it fades: the first colour goes on fading over the second)
        let new: Vec<_> = changed.into_iter().map(|(tag, a, b)| {
            let clip = Some([(a.x.min(b.x) * k).floor(), (a.y.min(b.y) * k).floor(), (a.right().max(b.right()) * k).ceil(), (a.bottom().max(b.bottom()) * k).ceil()]);
            let copy = copy.clone();
            (t, glide::Layer { key: format!("veil {tag} {of:x}"), pic: glide::Pic { of, make: Rc::new(move |_| copy.copy()) }, mid: (0.0, 0.0), x: still(0.0), y: still(y), turn: still(0.0), size: still(1.0), a: still(1.0), cut: None, clip }, self.scroll)
        }).collect();
        self.tones.splice(0..0, new);
    }
    /// Writes a choice into app.json. False: it could not be, and that is said.
    fn keep(&mut self, key: &str, v: &str, what: &str) -> bool {
        if !self.headless && !crate::base::update_app_json(|o| {
            o[key] = v.into();
            true
        }) {
            pages::say(self, format!("Could not save {what}: app.json cannot be read or written."));
            return false;
        }
        true
    }
    /// What the pointer and the keyboard are on in the tile "Programs", and the colour under it.
    fn mark_tile(&self) {
        let bg = if self.now.down == PROGRAMS { C::S3 } else if self.now.hover == PROGRAMS { C::S2 } else { C::S1 };
        let marks = water::Marks { on: self.l.block.clone(), jobs: self.on_blocks() == Some(true) };
        let mut b = self.blocks.borrow_mut();
        (b.bg, b.marks) = (Some(bg), marks);
    }
    /// The compositor is gone. (One that is lost as soon as it is made is not asked for all the time.)
    fn lose(&mut self, why: &str, t: f64) {
        self.stage = None;
        self.again = if t - self.made < 5.0 { t + ASK_AGAIN } else { t };
        if !self.headless {
            log(&format!("Windows' compositor was lost: {why}"));
        }
    }
    /// Hands the compositor the pictures and their ways when there are new ones. False: it is lost.
    fn compose(&mut self) -> bool {
        if self.stage.is_none() {
            return true;
        }
        let on = self.on_orbit();
        let open = on && !self.hidden;
        // the orbit and the tile are seen each for itself: the one that is covered or scrolled away waits, the other goes on.
        // (What lies over the tile can be anywhere in the window)
        let words = self.tip.is_some() || self.shown.iter().skip(self.orbs).any(|l| !l.key.starts_with("blocks "));
        self.mark_tile();
        let (go, tile) = (open && self.stage_seen(), open && (self.tile_seen() || words));
        let scene = self.scene.clone();
        let (a, b) = (scene.borrow().r, self.blocks.borrow().r);
        let at = number_of(([a.x, a.y, a.w, a.h, b.x, b.y, b.w, b.h, self.dpi].map(f32::to_bits), self.dark, self.stands, scene.borrow().state(), self.blocks.borrow().state()));
        let other = std::mem::replace(&mut self.laid_for, at) != at || self.shown.is_empty();
        let mut s = scene.borrow_mut();
        let t = s.now();
        let k = self.dpi / 96.0;
        s.k = k;
        let down = -(self.scroll * k).round();
        // what nobody sees is handed over as it will be, and it goes on from there: nothing half there stays while the window
        // is covered, and nothing of before fades when it is seen again
        if !(go && self.live) {
            self.swap = None;
        }
        if !(tile && self.tile_live) {
            self.tile_swap = None;
        }
        if self.hidden {
            self.veil = None;
            self.tones.clear();
        }
        if !on {
            // (what faded there is over: no timer waits for it)
            (self.swap, self.tile_swap, self.veil) = (None, None, None);
            self.tones.clear();
            if self.shown.is_empty() {
                return true;
            }
            self.shown.clear();
            if self.live {
                s.plan(t, false);
            }
            self.fresh = true;
        } else {
            let over = go && s.left(t).is_some_and(|l| l <= 0.0);
            let orbit = if go { self.fresh || over || !self.live || self.nudge && t - self.planned > 0.1 } else { self.live || other };
            // (a new plan of the water before the last one is over, and what fades is gone)
            let gone = self.tile_swap.as_ref().is_some_and(|x| t >= x.0 + glide::SWAP) || self.veil.as_ref().is_some_and(|x| t >= x.0 + glide::SWAP) || self.tones.iter().any(|x| t >= x.0 + glide::SWAP);
            let due = gone || self.blocks.borrow().due(t).is_some_and(|l| l <= 0.0);
            let blocks = if tile { self.fresh || self.retile || due || !self.tile_live } else { gone || self.tile_live || other || self.fresh && (self.veil.is_some() || !self.tones.is_empty()) };
            let follow = self.nudge && go && !orbit;
            if !orbit && !blocks && !follow && down == self.down {
                return true;
            }
            if orbit || blocks {
                self.steps = (self.saving)(self.steps);
            }
            // (on battery nothing goes at every refresh)
            let steps = self.steps;
            let even = |l: Vec<glide::Layer>| match &steps {
                Some(s) => l.into_iter().map(|x| x.stepped(s)).collect(),
                None => l,
            };
            let mut rest = self.shown.split_off(self.orbs.min(self.shown.len()));
            if orbit {
                if !(go && self.live) {
                    s.rest();
                }
                s.plan(t, go);
                let mut l = if self.stands { s.layers(&self.g, self.dpi, self.dark, &self.now) } else { vec![] };
                if let Some((from, old)) = self.swap.as_ref().filter(|x| go && t < x.0 + glide::SWAP) {
                    l = glide::over(old, l, *from);
                } else {
                    self.swap = None;
                }
                self.shown = even(l);
                (self.orbs, self.nudge, self.planned) = (self.shown.len(), false, t);
            } else if follow {
                s.follow(&mut self.shown);
            }
            if blocks {
                if !(tile && self.tile_live) {
                    self.blocks.borrow_mut().rest();
                }
                self.tile_swap = self.tile_swap.take().filter(|x| tile && t < x.0 + glide::SWAP);
                self.veil = self.veil.take().filter(|x| t < x.0 + glide::SWAP);
                self.tones.retain(|x| t < x.0 + glide::SWAP);
                rest = even(self.over_blocks(t, tile));
                self.retile = false;
            }
            self.shown.extend(rest);
            // (when nobody sees either of them, what is new waits until one shows)
            self.fresh &= !go && !tile;
        }
        drop(s);
        (self.live, self.tile_live, self.down) = (go, tile, down);
        let r = self.stage.as_mut().map_or(Ok(()), |x| x.show(&self.g, &self.shown, down));
        if let Err(e) = r {
            self.lose(&e, t);
            return false;
        }
        true
    }
    /// The tile "Programs" as pictures: the blocks, what is over them, the words of one.
    fn over_blocks(&self, t: f64, go: bool) -> Vec<glide::Layer> {
        let b = self.blocks.borrow();
        let mut v = b.layers(&self.g, self.dpi, self.dark, b.bg.unwrap_or(C::S1), t, go);
        if let Some((from, old)) = &self.tile_swap {
            v = glide::over(old, v, *from);
        }
        let flat = |key: String, (pic, mid): (glide::Pic, (f32, f32))| glide::Layer { key, pic, mid, x: glide::Track::still(0.0), y: glide::Track::still(0.0), turn: glide::Track::still(0.0), size: glide::Track::still(1.0), a: glide::Track::still(1.0), cut: None, clip: None };
        let (on, focus) = (self.l.block.clone(), self.on_blocks());
        if b.r.w > 0.0 && (on.is_some() && !b.wet() || focus.is_some()) {
            let at = on.as_ref().and_then(|k| b.place(k)).unwrap_or_default();
            let of = number_of(("mark", &on, focus, [at.x, at.y, at.w, at.h, b.r.x, b.r.y].map(f32::to_bits), self.dark, self.dpi.to_bits(), t.to_bits()));
            let me = self.blocks.clone();
            v.push(flat(format!("blocks mark {of:x}"), orbit::face(of, self.dpi, self.dark, b.r.grown(6.0), move |c| me.borrow().paint_mark(c, on.as_deref(), focus))));
        }
        drop(b);
        if let Some((n, r)) = self.block_tip() {
            let words = self.l.block.as_ref().map(|k| self.blocks.borrow().words(k)).unwrap_or_default();
            let of = number_of(("block tip", words, [r.x, r.y, r.w, r.h].map(f32::to_bits), self.dark, self.dpi.to_bits()));
            v.push(flat(format!("block tip {of:x}"), orbit::face(of, self.dpi, self.dark, r, move |c| n.paint(c, r, &Now::default()))));
        }
        if let Some((mut n, r)) = self.tip_node() {
            // (it is placed in the window, the pictures on the page)
            n.shift(0.0, self.scroll);
            let r = R::new(r.x, r.y + self.scroll, r.w, r.h);
            let of = number_of(("tip", self.tip.as_ref().map(|t| t.0.clone()), [r.x, r.y, r.w, r.h].map(f32::to_bits), self.dark, self.dpi.to_bits()));
            v.push(flat(format!("tip {of:x}"), orbit::face(of, self.dpi, self.dark, r, move |c| n.paint(c, r, &Now::default()))));
        }
        // (they stay where they were in the window)
        let down = |scroll: f32| ((self.scroll - scroll) * self.dpi / 96.0).round();
        for (from, old, scroll) in &self.tones {
            v.extend(glide::fading(std::slice::from_ref(old), *from, down(*scroll)));
        }
        if let Some((from, old, scroll)) = &self.veil {
            v.extend(glide::fading(old, *from, down(*scroll)));
        }
        v
    }
    /// One picture of the window: what it draws itself, then what the compositor moves over it. A compositor that is lost
    /// meanwhile leaves no hole: the same picture is made again, by a new one or without.
    fn present(&mut self, out: HDC) {
        for _ in 0..3 {
            self.ready();
            self.film();
            if !self.hidden {
                self.show(out);
            }
            if self.compose() {
                return;
            }
        }
    }
    /// The orbit was changed by hand: what that needs is drawn.
    pub fn scene_moved(&mut self) {
        if self.scene.borrow().begins() { self.fresh = true } else { self.nudge = true }
        let due = self.scene.borrow_mut().due();
        due.into_iter().for_each(|r| self.dirt(r));
        self.wake();
        self.stepped = Some(Instant::now());
        self.pace();
    }
    pub fn from(&self) -> Option<(f32, f32)> {
        self.from
    }
    /// The height a page has without scrolling.
    pub fn shown_h(&self) -> f32 {
        self.view_h
    }
    /// Another page in the same place: from its top on.
    pub fn top(&mut self) {
        self.scroll = 0.0;
        self.now.focus.clear();
        self.redraw();
    }
    fn on_orbit(&self) -> bool {
        self.page == OVERVIEW && self.l.sheet.is_none()
    }
    /// What can be seen of the window now. Hidden: the reader rests too, as in a minimised window.
    fn see(&mut self) {
        self.seen = seen::now(self.hwnd, self.size);
        let hidden = self.seen.is_empty();
        if hidden != self.hidden {
            self.hidden = hidden;
            self.stepped = None;
        }
        data::shown(!hidden);
    }
    /// Draws what is due now, and says when to look again.
    fn flush(&mut self) {
        if self.headless {
            return;
        }
        self.see();
        unsafe {
            let dc = GetDC(self.hwnd as HWND);
            self.present(dc);
            ReleaseDC(self.hwnd as HWND, dc);
        }
        self.pace();
    }
    /// What is under a pointer that rests: a program can come to it, and go on.
    fn look_under(&mut self) {
        let Some((x, y)) = self.now.mouse.filter(|_| self.now.down.is_empty()) else { return };
        let (id, _) = self.at(x, y);
        if id != self.now.hover {
            let was = std::mem::replace(&mut self.now.hover, id.clone());
            self.mark(&was);
            self.mark(&id);
        }
    }
    /// The next step of what moves.
    fn tick(&mut self) {
        if self.scene.borrow().glides() && self.on_orbit() {
            // the compositor moves it: here is only looked at what else follows from that
            self.sync();
            self.look_under();
            if self.access.as_ref().is_some_and(|a| a.listens()) {
                self.tell_reader();
            }
            return self.flush();
        }
        let dt = self.stepped.map_or(0.0, |t| t.elapsed().as_secs_f32());
        self.see();
        self.step(dt);
        self.flush();
    }
    /// What moves goes on by `dt` seconds, where this program draws it itself.
    fn step(&mut self, dt: f32) {
        // (whatever else is drawn more often: the water keeps to its own steps. The timer can be a little early)
        self.ripple = !self.hidden && self.ripples() && self.tile_seen() && self.wave_in(self.scene.borrow().now()) < 0.01;
        if !self.hidden && self.on_orbit() && self.stage_seen() {
            self.stepped = Some(Instant::now());
            let due = {
                let mut s = self.scene.borrow_mut();
                s.step(dt);
                s.due()
            };
            due.into_iter().for_each(|r| self.dirt(r));
            self.place();
        } else if !self.hidden && self.filling() {
            self.stepped = Some(Instant::now());
            let k = if self.scene.borrow().still { 1.0 } else { 1.0 - (-dt.min(0.25) * 6.0).exp() };
            for (v, to) in self.levels.borrow_mut().iter_mut().zip(&self.d.cores) {
                *v = if (*to - *v).abs() < 1.5 { *to } else { *v + (*to - *v) * k };
            }
            if let Some(r) = self.rect(pages::ROOMS) {
                self.dirt(r);
            }
        }
    }
    /// The rooms of the Details page are on their way to the last reading.
    fn filling(&self) -> bool {
        self.page == DETAILS && *self.levels.borrow() != self.d.cores
    }
    /// The tile "Programs" is water that moves.
    fn ripples(&self) -> bool {
        self.on_orbit() && self.blocks.borrow().wet() && !self.scene.borrow().still
    }
    fn stage_seen(&self) -> bool {
        self.stands && self.seen.meets(&self.px(self.scene.borrow().r))
    }
    fn tile_seen(&self) -> bool {
        let r = self.blocks.borrow().r;
        r.w > 0.0 && self.seen.meets(&self.px(r.grown(6.0)))
    }
    /// Milliseconds until there is something to do while the compositor moves the pictures: a new way before the last one is
    /// over, a program that comes under the resting pointer, the held one's names, and twice a second a look whether the
    /// window is still seen. None: nothing moves.
    fn glide_wait(&self) -> Option<u32> {
        let s = self.scene.borrow();
        let t = s.now();
        let mut w = s.left(t)?.min(0.5);
        if let Some((x, y)) = self.now.mouse.filter(|_| self.now.down.is_empty()) {
            w = w.min(s.next_under(x, y, t).unwrap_or(w));
        }
        if s.drag.is_some() || self.access.as_ref().is_some_and(|a| a.listens()) {
            w = w.min(0.1);
        }
        Some((w * 1000.0) as u32 + 1)
    }
    /// The timer that draws: as often as something moves by a pixel, a few times a second while a covered part waits to be
    /// drawn, twice a second to see whether a hidden window shows again, and not at all else.
    fn pace(&mut self) {
        if self.headless {
            return;
        }
        unsafe {
            match self.next() {
                Some(ms) => drop(SetTimer(self.hwnd as HWND, STEP, ms, None)),
                None => drop(KillTimer(self.hwnd as HWND, STEP)),
            }
        }
    }
    /// Milliseconds until that timer fires. None: not at all.
    fn next(&self) -> Option<u32> {
        let ms = if self.hidden {
            // (Windows itself says when the window, the screen or the lock comes back)
            let told = unsafe { IsIconic(self.hwnd as HWND) != 0 } || seen::SCREEN_OFF.load(SeqCst) || seen::LOCKED.load(SeqCst);
            if told { None } else { Some(500) }
        } else {
            let step = if self.filling() { Some(if self.scene.borrow().still { 1000 } else { 80 }) } else if self.on_orbit() && self.scene.borrow().glides() { if self.live { self.glide_wait() } else { Some(500) } } else if self.on_orbit() && self.stage_seen() { self.scene.borrow().wait(self.dpi / 96.0).map(|s| (s * 1000.0) as u32) } else { None };
            // (the tile changes whether the orbit is seen or not)
            let film = self.film.then(|| {
                let left = (self.blocks.borrow().left(self.scene.borrow().now()) * 1000.0) as u32 + 10;
                match (self.tile_seen(), self.scene.borrow().glides()) {
                    (false, _) => left.max(250),
                    (true, false) => 33,
                    (true, true) => if self.marks_block() { 50 } else { left },
                }
            });
            // the water: the compositor needs its next plan, or this program draws the next step
            let water = self.ripples().then(|| {
                let t = self.scene.borrow().now();
                match (self.tile_seen(), self.scene.borrow().glides()) {
                    (true, true) => (self.blocks.borrow().due(t).unwrap_or(0.0).min(0.5) * 1000.0) as u32 + 1,
                    (true, false) => (self.wave_in(t) * 1000.0) as u32 + 1,
                    _ => 500,
                }
            });
            let fades = self.tile_swap.as_ref().map(|x| x.0).into_iter().chain(self.veil.as_ref().map(|x| x.0)).chain(self.tones.iter().map(|x| x.0)).map(|from| ((from + glide::SWAP - self.scene.borrow().now()).max(0.0) * 1000.0) as u32 + 5).min();
            let due = (!self.dirty.is_empty() || !self.stale.is_empty()).then_some(250);
            step.into_iter().chain(film).chain(water).chain(fades).chain(due).min()
        };
        ms.map(|ms| ms.max(15))
    }

    // ---------- scrolling ----------
    fn scroll_to(&mut self, y: f32) {
        let was = self.scroll;
        let (all, page) = bar(self.height, self.view_h);
        self.scroll = y.clamp(0.0, if all > page { (self.height - self.view_h).ceil() } else { 0.0 }).round();
        let si = SCROLLINFO { cbSize: std::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_POS, nMin: 0, nMax: all - 1, nPage: page as u32, nPos: self.scroll as i32, nTrackPos: 0 };
        unsafe { windows_sys::Win32::UI::Controls::SetScrollInfo(self.hwnd as HWND, SB_VERT, &si, 1) };
        if self.scroll != was {
            self.redraw();
        }
    }

    // ---------- mouse and keyboard ----------
    fn at(&self, x: f32, y: f32) -> (String, String) {
        let (mut id, mut tip) = (String::new(), String::new());
        self.root.walk(&mut |n| {
            // (these two are for the keyboard and a screen reader: the mouse has the blocks)
            if n.tag == "key" {
                return false;
            }
            if !n.r.has(x, y) && n.r.h > 0.0 {
                return false;
            }
            if n.r.has(x, y) {
                if n.act.is_some() && n.hit.as_ref().is_none_or(|h| h(n.r, (x, y))) {
                    id = n.id.clone();
                }
                if !n.tip.is_empty() {
                    tip = n.tip.clone();
                }
            }
            true
        });
        (id, tip)
    }
    fn mouse(&mut self, x: f32, y: f32) {
        self.sync();
        let y = y + self.scroll;
        if self.now.down == acted::BAR {
            return acted::drag(self, y);
        }
        if pages::drag_to(self, x, y) {
            return;
        }
        let (id, tip) = self.at(x, y);
        let mut drawn = false;
        self.root.walk(&mut |n| {
            drawn |= n.hover && (n.r.has(x, y) || self.now.mouse.is_some_and(|(a, b)| n.r.has(a, b)));
            true
        });
        self.now.mouse = Some((x, y));
        if self.tip.as_ref().map(|t| t.0.as_str()).unwrap_or("") != tip {
            let shown = self.tip.as_ref().is_some_and(|t| t.1.elapsed() >= Duration::from_millis(500));
            self.tip = (!tip.is_empty()).then(|| (tip, Instant::now(), (x, y - self.scroll)));
            unsafe { SetTimer(self.hwnd as HWND, 2, 520, None) };
            drawn |= shown;
        }
        if id != self.now.hover {
            let was = std::mem::replace(&mut self.now.hover, id.clone());
            self.mark(&was);
            self.mark(&id);
        }
        // a program that is pointed at waits to be pressed
        let hold = id.starts_with("orb-") && id != orbit::HEART && !id.starts_with("orb-act:") && self.root_tag(&id) == Some("orb");
        if std::mem::replace(&mut self.scene.borrow_mut().hold, hold) != hold {
            self.fresh = true;
        }
        let block = (id == PROGRAMS).then(|| self.blocks.borrow().hit(x, y)).flatten();
        self.point_block(block);
        if drawn {
            self.redraw();
        }
    }
    fn press(&mut self, id: &str) {
        self.sync();
        let mut act = None;
        self.root.walk(&mut |n| {
            if n.id == id && !n.off {
                act = n.act.clone();
            }
            true
        });
        if let Some(a) = act {
            a(self);
            self.build();
        }
    }
    /// The controls Tab goes through, in reading order.
    fn stops(&self) -> Vec<String> {
        let mut v = Vec::new();
        self.root.walk(&mut |n| {
            if n.act.is_some() && n.hit.is_none() && !n.off && !n.id.is_empty() {
                v.push(n.id.clone());
            }
            true
        });
        v
    }
    fn focus(&mut self, id: &str) {
        self.point_block(None);
        let was = std::mem::replace(&mut self.now.focus, id.to_string());
        self.mark(&was);
        self.mark(id);
        // the keyboard comes in with all of the text marked, as everywhere in Windows
        self.now.sel = (0, if self.input() { self.typed().chars().count() } else { 0 });
        let mut r = None;
        self.root.walk(&mut |n| {
            if n.id == id {
                r = Some(n.r);
            }
            true
        });
        if let Some(r) = r {
            if r.y - 12.0 < self.scroll {
                self.scroll_to(r.y - 12.0);
            } else if r.bottom() + 12.0 > self.scroll + self.view_h {
                self.scroll_to(r.bottom() + 12.0 - self.view_h);
            }
        }
        self.tell_reader();
    }
    /// The text field that is typed in.
    fn input(&self) -> bool {
        self.now.focus.starts_with("in-")
    }
    fn typed(&mut self) -> &mut String {
        self.l.text.entry(self.now.focus.clone()).or_default()
    }
    /// Puts `new` in place of the marked text.
    fn write(&mut self, new: &str) {
        let (a, b) = (self.now.sel.0.min(self.now.sel.1), self.now.sel.0.max(self.now.sel.1));
        let t = self.typed();
        *t = t.chars().take(a).chain(new.chars()).chain(t.chars().skip(b)).collect();
        let n = a + new.chars().count();
        self.now.sel = (n, n);
        self.build();
    }
    /// A screen reader or a voice tool puts a whole text into a field.
    pub fn fill_in(&mut self, id: &str, t: &str) {
        if id.starts_with("in-") {
            self.focus(id);
            self.write(&t.chars().filter(|c| !c.is_control()).collect::<String>());
        }
    }
    /// A key in the text field; false = not one of its own.
    fn text_key(&mut self, k: u16, ctrl: bool, shift: bool) -> bool {
        let n = self.typed().chars().count();
        let (a, c) = (self.now.sel.0.min(n), self.now.sel.1.min(n));
        self.now.sel = (a, c);
        let (lo, hi) = (a.min(c), a.max(c));
        let go = |s: &mut App, to: usize| {
            s.now.sel = (if shift { a } else { to }, to);
            s.redraw();
        };
        match k {
            VK_LEFT => go(self, if shift || a == c { c.saturating_sub(1) } else { lo }),
            VK_RIGHT => go(self, if shift || a == c { (c + 1).min(n) } else { hi }),
            VK_HOME => go(self, 0),
            VK_END => go(self, n),
            VK_BACK | VK_DELETE => {
                if a == c {
                    self.now.sel = if k == VK_BACK { (c.saturating_sub(1), c) } else { (c, (c + 1).min(n)) };
                }
                self.write("");
            }
            _ if ctrl && k == b'A' as u16 => {
                self.now.sel = (0, n);
                self.redraw();
            }
            _ if ctrl && (k == b'C' as u16 || k == b'X' as u16) => {
                if hi > lo {
                    let t: String = self.typed().chars().skip(lo).take(hi - lo).collect();
                    copy(&t);
                    if k == b'X' as u16 {
                        self.write("");
                    }
                }
            }
            _ if ctrl && k == b'V' as u16 => {
                if let Some(t) = clipboard() {
                    self.write(&t.chars().filter(|c| !c.is_control()).collect::<String>());
                }
            }
            _ => return false,
        }
        true
    }
    /// The cursor goes where the text field was clicked.
    fn cursor_at(&mut self, x: f32) {
        let (id, mut left) = (self.now.focus.clone(), 0.0);
        self.root.walk(&mut |n| {
            if n.id == id {
                left = n.r.x + 12.0;
            }
            true
        });
        let t = self.typed().clone();
        let at = (0..=t.chars().count()).min_by(|a, b| {
            let far = |n: usize| (left + measure(&self.g, head(&t, n), MD, false).0 - x).abs();
            far(*a).total_cmp(&far(*b))
        });
        self.now.sel = (at.unwrap_or(0), at.unwrap_or(0));
    }
    fn key(&mut self, k: u16) -> bool {
        self.sync();
        let down = |v: u16| unsafe { GetKeyState(v as i32) } < 0;
        let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
        if ctrl && (b'1' as u16..=b'7' as u16).contains(&k) {
            self.show_page((k - b'1' as u16) as usize);
            self.build();
            return true;
        }
        if self.input() && self.text_key(k, ctrl, shift) {
            return true;
        }
        if self.now.focus == acted::BAR {
            let page = self.l.acted.seen.get().saturating_sub(1).max(1) as i64;
            let by = match k {
                VK_DOWN => 1,
                VK_UP => -1,
                VK_NEXT | VK_SPACE => page,
                VK_PRIOR => -page,
                VK_HOME => i64::MIN / 4,
                VK_END => i64::MAX / 4,
                _ => 0,
            };
            if by != 0 {
                acted::scroll(self, by);
                return true;
            }
        }
        if self.on_orbit() && pages::orbit_key(self, k) {
            self.build();
            return true;
        }
        if k == VK_ESCAPE && self.page == OVERVIEW && self.l.sheet.is_some() {
            pages::close_sheet(self);
            self.build();
            return true;
        }
        match k {
            VK_TAB => {
                let v = self.stops();
                if v.is_empty() {
                    return true;
                }
                let i = v.iter().position(|s| *s == self.now.focus);
                let n = match (i, shift) {
                    (None, false) => 0,
                    (None, true) => v.len() - 1,
                    (Some(i), false) => (i + 1) % v.len(),
                    (Some(i), true) => (i + v.len() - 1) % v.len(),
                };
                self.focus(&v[n].clone());
            }
            VK_RETURN if self.input() => self.press(if self.now.focus == "in-ini" { "ini-preview" } else { "add-always" }),
            VK_SPACE if self.input() => return false,
            VK_RETURN | VK_SPACE if !self.now.focus.is_empty() => self.press(&self.now.focus.clone()),
            VK_DOWN => self.scroll_to(self.scroll + 48.0),
            VK_UP => self.scroll_to(self.scroll - 48.0),
            VK_NEXT | VK_SPACE => self.scroll_to(self.scroll + self.view_h - 60.0),
            VK_PRIOR => self.scroll_to(self.scroll - self.view_h + 60.0),
            VK_HOME => self.scroll_to(0.0),
            VK_END => self.scroll_to(f32::MAX),
            _ => return false,
        }
        true
    }
    fn frame(&self) {
        let v = self.dark as i32;
        // the title bar in the page's colour (Windows 11; older ones keep their own)
        let bg = C::Bg.rgb(self.dark);
        let bar = (bg & 255) << 16 | bg & 0xff00 | bg >> 16;
        unsafe {
            DwmSetWindowAttribute(self.hwnd as HWND, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &v as *const _ as _, 4);
            DwmSetWindowAttribute(self.hwnd as HWND, DWMWA_CAPTION_COLOR as u32, &bar as *const _ as _, 4);
            windows_sys::Win32::UI::Controls::SetWindowTheme(self.hwnd as HWND, ids(if self.dark { "DarkMode_Explorer" } else { "Explorer" }).as_ptr(), std::ptr::null());
        }
    }
    fn sized(&mut self, w: i32, h: i32) {
        self.size = (w, h);
        let k = self.dpi / 96.0;
        (self.w, self.view_h) = (w as f32 / k, h as f32 / k);
        self.build();
    }
}
/// Text on its way to the clipboard; without a place for it, only its length. A zero would end the text there for every
/// program that pastes it: a space stands in for it.
struct Wide {
    to: *mut u16,
    room: usize,
    n: usize,
}
impl std::io::Write for Wide {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        for c in String::from_utf8_lossy(b).encode_utf16() {
            if !self.to.is_null() && self.n < self.room {
                unsafe { *self.to.add(self.n) = if c == 0 { 32 } else { c } };
            }
            self.n += 1;
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
/// Copies a text of any length that `write` writes (whole texts at a time), twice: for its length, then into the clipboard's
/// own memory, so it is held once.
pub fn copy_long<T>(write: impl Fn(&mut dyn std::io::Write) -> std::io::Result<T>) -> Result<T, String> {
    use windows_sys::Win32::{Foundation::GlobalFree, System::{DataExchange::*, Memory::*}};
    let mut w = Wide { to: std::ptr::null_mut(), room: 0, n: 0 };
    write(&mut w).map_err(|e| e.to_string())?;
    let room = w.n;
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, (room + 1) * 2);
        let to = if h.is_null() { std::ptr::null_mut() } else { GlobalLock(h) as *mut u16 };
        if to.is_null() {
            GlobalFree(h);
            return Err(format!("it needs {} MB of memory, which is not free", room * 2 / 1_048_576 + 1));
        }
        let mut w = Wide { to, room, n: 0 };
        let r = write(&mut w).map_err(|e| e.to_string());
        *to.add(room) = 0;
        GlobalUnlock(h);
        let there = r.is_ok() && w.n == room && OpenClipboard(std::ptr::null_mut()) != 0;
        let mut given = false;
        if there {
            EmptyClipboard();
            given = !SetClipboardData(13, h).is_null(); // CF_UNICODETEXT; the memory is Windows' from here on
            CloseClipboard();
        }
        if !given {
            GlobalFree(h);
        }
        r.and_then(|n| if given { Ok(n) } else { Err("another program holds the clipboard".into()) })
    }
}
/// false = it is not on the clipboard.
fn copy(t: &str) -> bool {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    let w = ids(t);
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        let mut there = false;
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        let p = if h.is_null() { std::ptr::null_mut() } else { GlobalLock(h) as *mut u16 };
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            GlobalUnlock(h);
            EmptyClipboard();
            there = !SetClipboardData(13, h).is_null(); // CF_UNICODETEXT; the memory is Windows' from here on
        }
        CloseClipboard();
        there
    }
}
fn clipboard() -> Option<String> {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let h = GetClipboardData(13); // CF_UNICODETEXT
        let p = if h.is_null() { std::ptr::null() } else { GlobalLock(h) as *const u16 };
        let t = (!p.is_null()).then(|| {
            let n = (0..4096).take_while(|i| *p.add(*i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
        });
        if !p.is_null() {
            GlobalUnlock(h);
        }
        CloseClipboard();
        t
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let xy = || ((lp & 0xffff) as i16 as f32, (lp >> 16 & 0xffff) as i16 as f32);
    let mut done = true;
    match m {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            BeginPaint(h, &mut ps);
            EndPaint(h, &ps);
            let r = ps.rcPaint;
            with(|a| {
                a.stale.add([r.left, r.top, r.right, r.bottom]);
                a.flush();
            });
        }
        WM_ERASEBKGND => return 1,
        WM_SIZE if wp != SIZE_MINIMIZED as usize => {
            with(|a| {
                a.sized((lp & 0xffff) as i32, (lp >> 16 & 0xffff) as i32);
                a.flush();
            });
        }
        WM_SIZE => {
            with(|a| a.flush());
        }
        // the lock and the screen: nothing is drawn behind them
        WM_WTSSESSION_CHANGE if wp as u32 == WTS_SESSION_LOCK || wp as u32 == WTS_SESSION_UNLOCK => {
            seen::LOCKED.store(wp as u32 == WTS_SESSION_LOCK, SeqCst);
            with(|a| a.flush());
        }
        // another screen, a remote desktop that comes or goes, mains or battery: asked again who moves the pictures, and how
        WM_WTSSESSION_CHANGE | WM_DISPLAYCHANGE | WM_POWERBROADCAST if m != WM_POWERBROADCAST || wp as u32 == PBT_APMPOWERSTATUSCHANGE => {
            with(|a| {
                (a.again, a.fresh) = (a.again.min(0.001), true);
                a.flush();
            });
            return 1;
        }
        WM_POWERBROADCAST if wp as u32 == PBT_POWERSETTINGCHANGE => {
            let p = &*(lp as *const windows_sys::Win32::System::Power::POWERBROADCAST_SETTING);
            if p.DataLength >= 1 {
                seen::SCREEN_OFF.store(p.Data[0] == 0, SeqCst);
                with(|a| a.flush());
            }
            return 1;
        }
        WM_CAPTURECHANGED => {
            with(|a| {
                if pages::drag_end(a, false) {
                    a.build();
                }
            });
        }
        WM_GETMINMAXINFO => {
            let k = GetDpiForWindow(h) as f32 / 96.0;
            (*(lp as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: (MIN_W * k) as i32, y: (MIN_H * k) as i32 };
        }
        WM_DPICHANGED => {
            with(|a| a.dpi = (wp & 0xffff) as f32);
            let r = &*(lp as *const RECT);
            SetWindowPos(h, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        WM_SETTINGCHANGE => {
            let dark = system_dark();
            with(|a| {
                let still = less_motion();
                if a.scene.borrow().still != still {
                    a.scene.borrow_mut().still = still;
                    a.build();
                }
                if a.dark != dark {
                    a.dark = dark;
                    a.frame();
                    a.build();
                    a.redraw();
                }
            });
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            with(|a| a.mouse(xy().0 * 96.0 / a.dpi, xy().1 * 96.0 / a.dpi));
        }
        0x02A3 => {
            // WM_MOUSELEAVE
            with(|a| {
                // what was pointed at, and the words beside the pointer
                let mut all = a.tip.take().is_some_and(|t| t.1.elapsed() >= Duration::from_millis(500));
                let (was, at) = (std::mem::take(&mut a.now.hover), a.now.mouse.take());
                a.root.walk(&mut |n| {
                    all |= n.hover && at.is_some_and(|(x, y)| n.r.has(x, y));
                    true
                });
                a.mark(&was);
                a.scene.borrow_mut().hold = false;
                a.point_block(None);
                if all {
                    a.redraw();
                }
                a.pace();
            });
        }
        WM_LBUTTONDOWN => {
            SetCapture(h);
            with(|a| {
                // what is under the pointer now, not when it moved last: it can have moved on since
                a.mouse(xy().0 * 96.0 / a.dpi, xy().1 * 96.0 / a.dpi);
                a.now.down = a.now.hover.clone();
                // a click takes the focus ring away; the text field keeps it, to be typed in
                let was = std::mem::replace(&mut a.now.focus, if a.now.down.starts_with("in-") { a.now.down.clone() } else { String::new() });
                a.mark(&was);
                a.mark(&a.now.down.clone());
                a.from = a.now.mouse;
                if a.tip.take().is_some_and(|t| t.1.elapsed() >= Duration::from_millis(500)) {
                    a.redraw();
                }
                if a.now.down == acted::BAR {
                    acted::drag(a, xy().1 * 96.0 / a.dpi + a.scroll);
                }
                if a.input() {
                    a.cursor_at(xy().0 * 96.0 / a.dpi);
                }
            });
        }
        WM_LBUTTONUP => {
            with(|a| {
                let id = std::mem::take(&mut a.now.down);
                a.from = None;
                if pages::drag_end(a, true) {
                    a.build();
                } else if !id.is_empty() && id == a.now.hover {
                    a.press(&id);
                }
                a.mark(&id);
            });
            ReleaseCapture();
        }
        WM_MOUSEWHEEL => {
            let d = (wp >> 16 & 0xffff) as i16 as f32 / 120.0;
            let mut lines = 3u32;
            SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, &mut lines as *mut _ as _, 0);
            with(|a| {
                // over the list of the Decisions log the list moves, until its end
                let mut list = false;
                if let Some((x, y)) = a.now.mouse.filter(|_| a.page == LOG) {
                    a.root.walk(&mut |n| {
                        list |= n.tag == "acted-rows" && n.r.has(x, y);
                        true
                    });
                }
                let rows = if lines > 100 { a.l.acted.seen.get().max(2) as f32 - 1.0 } else { lines as f32 };
                if !list || !acted::scroll(a, -(d * rows).round() as i64) {
                    a.scroll_to(a.scroll - d * if lines > 100 { a.view_h * 0.9 } else { lines as f32 * 32.0 });
                }
            });
        }
        WM_VSCROLL => {
            with(|a| {
                let y = match (wp & 0xffff) as i32 {
                    SB_LINEUP => a.scroll - 48.0,
                    SB_LINEDOWN => a.scroll + 48.0,
                    SB_PAGEUP => a.scroll - a.view_h * 0.9,
                    SB_PAGEDOWN => a.scroll + a.view_h * 0.9,
                    SB_TOP => 0.0,
                    SB_BOTTOM => f32::MAX,
                    SB_THUMBTRACK | SB_THUMBPOSITION => {
                        let mut si: SCROLLINFO = std::mem::zeroed();
                        (si.cbSize, si.fMask) = (std::mem::size_of::<SCROLLINFO>() as u32, SIF_TRACKPOS);
                        GetScrollInfo(a.hwnd as HWND, SB_VERT, &mut si);
                        si.nTrackPos as f32
                    }
                    _ => return,
                };
                a.scroll_to(y);
            });
        }
        WM_SETCURSOR if (lp & 0xffff) as u32 == HTCLIENT => {
            let mut c = IDC_ARROW;
            with(|a| {
                if a.now.hover.starts_with("in-") {
                    c = IDC_IBEAM;
                } else if !a.now.hover.is_empty() {
                    c = IDC_HAND;
                }
            });
            SetCursor(LoadCursorW(std::ptr::null_mut(), c));
            return 1;
        }
        WM_KEYDOWN => {
            done = false;
            with(|a| done = a.key(wp as u16));
        }
        WM_CHAR => {
            with(|a| {
                if let Some(c) = char::from_u32(wp as u32).filter(|c| a.input() && !c.is_control()) {
                    a.write(&c.to_string());
                }
            });
        }
        WM_TIMER => {
            if wp == STEP {
                with(|a| a.tick());
                return 0;
            }
            KillTimer(h, wp);
            with(|a| if a.tip.is_some() { a.redraw() });
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            with(|a| {
                if let Some(x) = &mut a.access {
                    x.window_focus(m == WM_SETFOCUS);
                }
            });
        }
        WM_GETOBJECT => {
            let mut r = None;
            with(|a| {
                a.sync();
                let Some(mut x) = a.access.take() else { return };
                r = x.object(a, wp, lp);
                a.access = Some(x);
            });
            // (its answer is worked out by Windows, which can call this window again: outside the borrow)
            return match r {
                Some(x) => x.reply(),
                None => DefWindowProcW(h, m, wp, lp),
            };
        }
        WM_DO => {
            let f = Box::from_raw(lp as *mut Do);
            // another message is being worked on (a menu or a dialog is open over one): tried again right after it
            let ready = APP.with(|a| a.try_borrow_mut().is_ok());
            if !ready {
                PostMessageW(h, WM_DO, 0, Box::into_raw(f) as isize);
                return 0;
            }
            with(|a| {
                f(a);
                a.build();
            });
        }
        crate::hub::WM_FRONT => {
            if IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            }
            ShowWindow(h, SW_SHOW);
            SetForegroundWindow(h);
        }
        WM_CLOSE => {
            // an action that runs is finished first, unseen
            KillTimer(h, STEP);
            ShowWindow(h, SW_HIDE);
            data::shown(false);
            let t = Instant::now();
            while ACTIONS.load(SeqCst) > 0 && t.elapsed().as_secs() < 90 {
                std::thread::sleep(Duration::from_millis(50));
            }
            // the owner clicked the tray icon meanwhile
            let mut m: MSG = std::mem::zeroed();
            CODE.store(if PeekMessageW(&mut m, h, crate::hub::WM_FRONT, crate::hub::WM_FRONT, PM_REMOVE) != 0 { AGAIN } else { 0 }, SeqCst);
            DestroyWindow(h);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => done = false,
    }
    if done {
        // what has a message loop of its own runs now, with nothing held
        let mut next: Vec<Later> = Vec::new();
        with(|a| next = std::mem::take(&mut a.later));
        for l in next {
            if let Some(f) = l() {
                with(|a| {
                    f(a);
                    a.build();
                });
            }
        }
        return 0;
    }
    DefWindowProcW(h, m, wp, lp)
}

/// Windows is set to show no animations.
fn less_motion() -> bool {
    let mut on = 1i32;
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut _ as _, 0) != 0 && on == 0 }
}
/// The PC is locked at this moment (told by a message from then on).
fn locked() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::*;
    let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
    unsafe {
        if WTSQuerySessionInformationW(std::ptr::null_mut(), WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut p, &mut n) == 0 || p.is_null() {
            return false;
        }
        let i = &*(p as *const WTSINFOEXW);
        let r = i.Level == 1 && i.Data.WTSInfoExLevel1.SessionFlags as u32 == WTS_SESSIONSTATE_LOCK;
        WTSFreeMemory(p as _);
        r
    }
}

/// The window's process: until it is closed. 0 = closed by the owner.
pub fn run() -> i32 {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(std::ptr::null());
        let class = ids(&crate::hub::window_class());
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: class.as_ptr(), style: CS_DBLCLKS & 0, cbClsExtra: 0, cbWndExtra: 0, hIcon: crate::icon::mark(32), hCursor: std::ptr::null_mut(), hbrBackground: std::ptr::null_mut(), lpszMenuName: std::ptr::null() };
        RegisterClassW(&wc);
        let h = CreateWindowExW(0, class.as_ptr(), ids("Paceline").as_ptr(), WS_OVERLAPPEDWINDOW | WS_VSCROLL, CW_USEDEFAULT, CW_USEDEFAULT, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), inst, std::ptr::null());
        if h.is_null() {
            log("the window could not be made");
            return 1;
        }
        HWND_.store(h as isize, SeqCst);
        let dpi = GetDpiForWindow(h) as f32;
        pages::read_limits();
        let mut a = App::new(false, system_dark(), WIN_W);
        (a.hwnd, a.dpi) = (h as isize, dpi);
        a.access = Some(access::Access::new(h as isize));
        a.frame();
        a.scene.borrow_mut().still = less_motion();
        a.l.ring = ring::Ring::read(crate::base::app_json().as_ref());
            (a.l.tile, a.l.layout) = (choice::Tile::read(crate::base::app_json().as_ref()), choice::Page::read(crate::base::app_json().as_ref()));
        // asked before it is looked at: a lock in between is told by its message
        windows_sys::Win32::System::RemoteDesktop::WTSRegisterSessionNotification(h, 0);
        seen::LOCKED.store(locked(), SeqCst);
        // GUID_SESSION_DISPLAY_STATUS; Windows says at once how it is now
        let screen = windows_sys::core::GUID { data1: 0x2b84c20e, data2: 0xad23, data3: 0x4ddf, data4: [0x93, 0xdb, 0x05, 0xff, 0xbd, 0x7e, 0xfc, 0xa5] };
        windows_sys::Win32::System::Power::RegisterPowerSettingNotification(h as HANDLE, &screen, 0);
        APP.with(|x| *x.borrow_mut() = Some(a));
        // its size on the screen it opens on, never larger than that screen's free part
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi);
        let (fw, fh) = (mi.rcWork.right - mi.rcWork.left, mi.rcWork.bottom - mi.rcWork.top);
        let (w, hh) = (((WIN_W * dpi / 96.0) as i32).min(fw), ((WIN_H * dpi / 96.0) as i32).min(fh));
        SetWindowPos(h, std::ptr::null_mut(), mi.rcWork.left + (fw - w) / 2, mi.rcWork.top + (fh - hh) / 2, w, hh, SWP_NOZORDER | SWP_NOACTIVATE);
        data::start();
        ShowWindow(h, SW_SHOW);
        log(&format!("window open after {} ms", paceline::util::now_ms().saturating_sub(paceline::util::process_start_ms())));
        SetForegroundWindow(h);
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        // while the drawing's own threads still run: let go later, in the exit itself, it waits for them for ever
        let a = APP.with(|x| x.borrow_mut().take());
        drop(a);
    }
    CODE.load(SeqCst)
}

// ---------- pictures without a window ----------

/// The page as it is now, drawn to a PNG at a scale; its texts and their boxes too when PACELINE_RENDER_TEXT=1.
pub fn picture(a: &mut App, dpi: f32, png: &str) -> Result<(), String> {
    a.build();
    let k = dpi / 96.0;
    let (w, h) = ((a.w * k).ceil() as i32, (a.height.ceil() * k).ceil() as i32);
    // the way the window itself is drawn, all of it seen
    (a.dpi, a.size, a.seen) = (dpi, (w, h), Area::of([0, 0, w, h]));
    a.show(std::ptr::null_mut());
    let Some(b) = &a.front else { return Err("nothing to draw".into()) };
    let px = b.pixels();
    std::fs::write(png, png_of(&px, w as usize, h as usize)).map_err(|e| e.to_string())?;
    println!("rendered {png} {w}x{h}");
    if std::env::var("PACELINE_RENDER_TEXT").as_deref() == Ok("1") {
        std::fs::write(format!("{png}.txt"), a.dump()).map_err(|e| e.to_string())?;
    }
    Ok(())
}
impl App {
    /// Every shown text with its box: CUT when a one-line text is wider than its box or runs out of the box it sits in. What
    /// a drawing tells of itself, and the boxes tagged "box ..." with the height of what is in them.
    fn dump(&self) -> String {
        fn go(n: &Node, right: f32, on: C, g: &Gfx, dark: bool, out: &mut String) {
            let on = n.bg.unwrap_or(on);
            let edge = right.min(if n.r.w > 0.0 { n.r.right() + 0.6 } else { right });
            let t = n.words();
            if !t.is_empty() && n.r.w > 0.0 {
                let cut = n.cut_by(g).is_some() || n.r.right() > right + 0.6;
                out.push_str(&format!("{}{:.0},{:.0} w{:.0} h{:.0} | {t}\n", if cut { "CUT " } else { "" }, n.r.x, n.r.y, n.r.w, n.r.h));
            } else if !n.name.is_empty() {
                out.push_str(&format!("NAMED {:.0},{:.0} w{:.0} h{:.0} | {}\n", n.r.x, n.r.y, n.r.w, n.r.h, n.name));
            }
            if let Some(t) = n.tell.as_ref().filter(|_| n.r.w > 0.0) {
                out.push_str(&t(g, n.r, on, dark));
            }
            if let Some(t) = n.tag.strip_prefix("box ") {
                let h = n.kids.iter().map(|k| k.r.bottom()).fold(n.r.y, f32::max) - n.r.y;
                out.push_str(&format!("BOX {t} {:.0},{:.0} w{:.0} h{h:.0}\n", n.r.x, n.r.y, n.r.w));
            }
            n.kids.iter().for_each(|k| go(k, edge, on, g, dark, out));
        }
        let mut s = String::new();
        go(&self.root, self.w, C::Bg, &self.g, self.dark, &mut s);
        s
    }
    pub fn look(&mut self, hover: &str, focus: &str) {
        (self.now.hover, self.now.focus) = (hover.into(), focus.into());
    }
    /// The mouse went down on a program of the orbit at a place of the page.
    pub fn hold(&mut self, key: &str, at: (f32, f32)) {
        (self.now.down, self.from) = (format!("orb-{key}"), Some(at));
    }
    /// The pointer on a place of a drawing, by its share of the box.
    pub fn point(&mut self, id: &str, x: f32, y: f32) {
        self.build();
        self.now.mouse = self.rect(id).map(|r| (r.x + r.w * x, r.y + r.h * y));
    }
}
/// A PNG of BGRX pixels. Runs of one colour are packed (deflate, fixed codes): a page is mostly those.
fn png_of(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * 3 + 1) * h);
    for y in 0..h {
        raw.push(if y == 0 { 0 } else { 2 }); // up: the difference to the line above
        for x in 0..w {
            for c in [2, 1, 0] {
                let v = px[(y * w + x) * 4 + c];
                raw.push(if y == 0 { v } else { v.wrapping_sub(px[((y - 1) * w + x) * 4 + c]) });
            }
        }
    }
    let crc_t: Vec<u32> = (0..256u32).map(|n| (0..8).fold(n, |c, _| if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 })).collect();
    let chunk = |k: &[u8], d: &[u8], out: &mut Vec<u8>| {
        out.extend((d.len() as u32).to_be_bytes());
        let at = out.len();
        out.extend(k);
        out.extend(d);
        let c = out[at..].iter().fold(!0u32, |c, b| crc_t[((c ^ *b as u32) & 255) as usize] ^ (c >> 8));
        out.extend((!c).to_be_bytes());
    };
    let mut o = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = [(w as u32).to_be_bytes(), (h as u32).to_be_bytes()].concat();
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr, &mut o);
    chunk(b"IDAT", &zlib(&raw), &mut o);
    chunk(b"IEND", &[], &mut o);
    o
}
fn zlib(d: &[u8]) -> Vec<u8> {
    let mut o = vec![0x78, 0x01];
    let (mut bits, mut n) = (0u32, 0u32);
    let put = |v: u32, c: u32, o: &mut Vec<u8>, bits: &mut u32, n: &mut u32| {
        *bits |= v << *n;
        *n += c;
        while *n >= 8 {
            o.push(*bits as u8);
            *bits >>= 8;
            *n -= 8;
        }
    };
    let rev = |v: u32, c: u32| v.reverse_bits() >> (32 - c);
    let lit = |b: u32| match b {
        0..=143 => (rev(0x30 + b, 8), 8),
        144..=255 => (rev(0x190 + b - 144, 9), 9),
        256..=279 => (rev(b - 256, 7), 7),
        _ => (rev(0xc0 + b - 280, 8), 8),
    };
    put(3, 3, &mut o, &mut bits, &mut n);
    let mut i = 0;
    while i < d.len() {
        // the same byte again and again: a copy of the one before it
        let run = if i > 0 { d[i..].iter().take(258).take_while(|b| **b == d[i - 1]).count() } else { 0 };
        if run >= 3 {
            const BASE: [usize; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
            const EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
            let k = (0..29).rev().find(|k| BASE[*k] <= run).unwrap();
            let (c, l) = lit(257 + k as u32);
            put(c, l, &mut o, &mut bits, &mut n);
            if EXTRA[k] > 0 {
                put((run - BASE[k]) as u32, EXTRA[k], &mut o, &mut bits, &mut n);
            }
            put(0, 5, &mut o, &mut bits, &mut n);
            i += run;
        } else {
            let (c, l) = lit(d[i] as u32);
            put(c, l, &mut o, &mut bits, &mut n);
            i += 1;
        }
    }
    put(0, 7, &mut o, &mut bits, &mut n);
    if n > 0 {
        o.push(bits as u8);
    }
    let (a, b) = d.iter().fold((1u32, 0u32), |(a, b), x| ((a + *x as u32) % 65521, (b + (a + *x as u32) % 65521) % 65521));
    o.extend((b << 16 | a).to_be_bytes());
    o
}

/// What Windows is told for the scroll bar: (the page's height, the window's height). A page less than one unit taller than
/// the window has nothing to scroll to: at 125 or 150% a page that fills the window exactly is a fraction off.
fn bar(height: f32, view: f32) -> (i32, i32) {
    let page = view.max(1.0) as i32;
    if height - view < 1.0 { (page, page) } else { (height.ceil() as i32, page) }
}
#[cfg(test)]
mod tests {
    use super::*;
    const W: i32 = 1040;
    const H: i32 = 821;
    /// The window's own drawing without a window: the orbit's fixture, nothing seen yet.
    fn window() -> App {
        let mut a = render::orbit_app(W as f32);
        (a.dpi, a.size) = (96.0, (W, H));
        // (the water moves by the clock: it stands where a test puts it)
        go_to(&a, 100.0);
        a.build();
        a.redraw();
        a
    }
    fn px(a: &App) -> Vec<u8> {
        a.front.as_ref().unwrap().pixels()
    }
    /// The same page drawn in one go.
    fn afresh(a: &mut App) -> Vec<u8> {
        let was = (a.seen.clone(), a.drawn);
        a.seen = Area::of([0, 0, W, H]);
        a.redraw();
        a.show(std::ptr::null_mut());
        let v = px(a);
        (a.seen, a.drawn) = was;
        v
    }
    fn differ(a: &[u8], b: &[u8], r: Px) -> usize {
        (r[1]..r[3]).flat_map(|y| (r[0]..r[2]).map(move |x| ((y * W + x) * 4) as usize)).filter(|i| a[*i..i + 3].iter().zip(&b[*i..i + 3]).any(|(p, q)| p.abs_diff(*q) > 2)).count()
    }
    /// Covered half: only the open half is drawn, also while it moves. Covered whole: nothing. Uncovered: what is missing, and
    /// then the window shows exactly what it would have shown uncovered all the time.
    #[test]
    fn only_what_can_be_seen_is_drawn_and_the_rest_follows() {
        let mut a = window();
        let (left, right) = ([0, 0, W / 2, H], [W / 2, 0, W, H]);
        a.seen = seen::left_of([0, 0, W, H], &[seen::Cover { r: right, round: 0 }]);
        a.show(std::ptr::null_mut());
        assert_eq!(a.drawn, ((W / 2 * H) as i64, (W / 2 * H) as i64), "the open half, once");
        assert!(px(&a).chunks(4).enumerate().all(|(i, p)| (i as i32 % W) < W / 2 || p[..3] == [0, 0, 0]), "nothing under the cover");
        // it moves on: a few small places, all of them open
        a.drawn = (0, 0);
        for _ in 0..20 {
            a.scene.borrow_mut().step(0.2);
            a.show(std::ptr::null_mut());
        }
        assert!(a.drawn.0 == 0 && a.drawn.1 > 0 && a.drawn.1 < 20 * 50_000, "{:?}", a.drawn);
        assert!(px(&a).chunks(4).enumerate().all(|(i, p)| (i as i32 % W) < W / 2 || p[..3] == [0, 0, 0]));
        // covered whole, minimised, locked: not one pixel, whatever comes in
        a.seen = Area::default();
        a.drawn = (0, 0);
        a.d.reply["status"]["cpu_total"] = 55.0.into();
        a.build();
        a.scene.borrow_mut().step(1.0);
        a.show(std::ptr::null_mut());
        assert_eq!(a.drawn, (0, 0));
        // uncovered again
        a.seen = Area::of([0, 0, W, H]);
        a.show(std::ptr::null_mut());
        assert!(a.drawn.1 >= (W / 2 * H) as i64);
        let shown = px(&a);
        assert!(a.dirty.is_empty() && a.stale.is_empty(), "nothing is left to draw");
        let whole = afresh(&mut a);
        assert_eq!((differ(&shown, &whole, left), differ(&shown, &whole, right)), (0, 0));
    }
    /// New readings draw only what they change, and what is drawn that way is what all of it drawn anew would be.
    #[test]
    fn a_reading_draws_only_what_it_changes() {
        let mut a = window();
        a.seen = Area::of([0, 0, W, H]);
        a.show(std::ptr::null_mut());
        a.drawn = (0, 0);
        a.build();
        a.show(std::ptr::null_mut());
        assert_eq!(a.drawn.0, 0, "the same readings: nothing");
        a.d.reply["status"]["cpu_total"] = 33.0.into();
        a.d.reply["status"]["choke"]["late_ms"] = 3.into();
        a.build();
        a.show(std::ptr::null_mut());
        let all = (W * H) as i64;
        assert!(a.drawn.0 > 0 && a.drawn.0 < all / 4, "{:?} of {all}", a.drawn);
        let shown = px(&a);
        let whole = afresh(&mut a);
        assert_eq!(differ(&shown, &whole, [0, 0, W, H]), 0);
        // the pointer on a tile, then beside it: that tile
        a.drawn = (0, 0);
        let r = a.rect("tile-0").unwrap();
        a.mouse(r.x + 5.0, r.y + 5.0);
        a.show(std::ptr::null_mut());
        assert!(a.now.hover == "tile-0" && a.drawn.0 > 0 && a.drawn.0 < 40_000, "{:?}", a.drawn);
    }
    /// A press lights the cores in the picture that is shown, and the next press puts them out.
    #[test]
    fn a_press_lights_the_cores_at_once() {
        let mut a = window();
        a.seen = Area::of([0, 0, W, H]);
        a.show(std::ptr::null_mut());
        a.l.lit = Some((0..16).map(|i| i >= 12).collect());
        let h = a.scene.borrow().heart().grown(30.0);
        let ring = [h.x as i32, h.y as i32, h.right() as i32, h.bottom() as i32];
        let before = px(&a);
        for on in [true, false] {
            a.press("orb-python.exe");
            for _ in 0..60 {
                a.scene.borrow_mut().step(0.05);
                let due = a.scene.borrow_mut().due();
                due.into_iter().for_each(|r| a.dirt(r));
                a.show(std::ptr::null_mut());
            }
            let shown = px(&a);
            assert_eq!(differ(&shown, &before, ring) > 2000, on, "(the programs near it moved on meanwhile)");
            let whole = afresh(&mut a);
            assert_eq!(differ(&shown, &whole, ring), 0, "{on}");
        }
    }

    // ---------- the compositor ----------

    use glide::{Layer, Stage, Steps};
    /// A compositor on paper: it only counts. (made, how many more times it is lost while it is given something, whether it
    /// works, why none can be made)
    #[derive(Default)]
    struct Paper {
        made: usize,
        shown: usize,
        fails: usize,
        dead: bool,
        none: bool,
    }
    thread_local! { static PAPER: RefCell<Paper> = RefCell::default(); }
    fn on_paper<T>(f: impl FnOnce(&mut Paper) -> T) -> T {
        PAPER.with(|p| f(&mut p.borrow_mut()))
    }
    struct Sheet;
    impl Stage for Sheet {
        fn show(&mut self, _: &Gfx, _: &[Layer], _: f32) -> Result<(), String> {
            on_paper(|p| {
                p.shown += 1;
                if p.fails == 0 {
                    return Ok(());
                }
                p.fails -= 1;
                Err("the device is gone".into())
            })
        }
        fn alive(&self) -> bool {
            on_paper(|p| !p.dead)
        }
    }
    fn sheet(_: isize) -> Result<Box<dyn Stage>, String> {
        on_paper(|p| {
            if p.none {
                return Err("no graphics card".into());
            }
            (p.made, p.dead) = (p.made + 1, false);
            Ok(Box::new(Sheet) as Box<dyn Stage>)
        })
    }
    /// A window whose pictures a compositor moves, at the time 100, on a PC with this load.
    fn gliding(load: f64) -> App {
        on_paper(|p| *p = Paper::default());
        let mut a = render::orbit_app(W as f32);
        (a.dpi, a.size, a.make) = (96.0, (W, H), sheet);
        a.seen = Area::of([0, 0, W, H]);
        a.d.reply["status"]["cpu_total"] = load.into();
        go_to(&a, 100.0);
        a.build();
        a.redraw();
        a.present(std::ptr::null_mut());
        assert!(a.scene.borrow().glides() && !a.shown.is_empty());
        a
    }
    fn go_to(a: &App, t: f64) {
        a.scene.borrow_mut().fixed = Some(t);
    }
    /// Where the compositor has a program at a time, in pixels; None: it is not seen then.
    fn seen_at(a: &App, key: &str, t: f64) -> Option<(f32, f32)> {
        a.shown.iter().filter(|l| l.key.starts_with(&format!("disc {key} ")) && l.a.at(t) > 0.02).last().map(|l| (l.x.at(t), l.y.at(t)))
    }
    fn names(a: &App) -> Vec<String> {
        a.scene.borrow().bodies().into_iter().map(|b| b.0).collect()
    }
    /// A new reading, a little different from the last one.
    fn reading(a: &mut App, i: usize) {
        a.d.cores = (0..16).map(|c| ((c * 37 + i * 53) % 90) as f32).collect();
        a.d.reply["status"]["ts"] = (1_798_349_820 + 3 * i as u64).into();
        a.d.reply["status"]["choke"]["late_ms"] = (1 + i % 3).into();
        let mut p = (*a.d.procs).clone();
        p.groups.iter_mut().enumerate().for_each(|(k, g)| g.cores *= 1.0 + 0.1 * ((k + i) % 3) as f64);
        a.d.procs = std::sync::Arc::new(p);
        a.build();
    }

    /// 5 seconds at 6 % load and at full load, a reading every 3 seconds, at 60 and 165 refreshes a second: every program is
    /// further along its ring at every single refresh, by the same way, and never by more than a part of a pixel in calm.
    #[test]
    fn the_circle_glides_evenly_at_every_refresh() {
        for (load, most) in [(6.0, 0.2), (100.0, 1.1)] {
            for (hz, ring) in [(60.0, ring::Ring::Gauges), (165.0, ring::Ring::Gauges), (165.0, ring::Ring::Fullest), (165.0, ring::Ring::Actions), (165.0, ring::Ring::Nothing)] {
                let mut a = gliding(load);
                a.set_ring(ring);
                a.build();
                a.swap = None;
                a.present(std::ptr::null_mut());
                let speed = (0.15 + 0.85 * load as f32 / 100.0) / 30.0 * std::f32::consts::TAU;
                let r = a.scene.borrow().r;
                let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                let mut far: Vec<(f32, f32)> = vec![];
                let mut was: Vec<Option<(f32, f32)>> = vec![None; names(&a).len()];
                let (mut wide, mut given) = (0.0f32, on_paper(|p| p.shown));
                for i in 0..(5.0 * hz) as usize {
                    let t = 100.0 + i as f64 / hz;
                    go_to(&a, t);
                    if i > 0 && i % (3.0 * hz) as usize == 0 {
                        reading(&mut a, i);
                    }
                    // (the timer's look, twice a second)
                    if i % (hz / 2.0) as usize == 0 {
                        a.present(std::ptr::null_mut());
                    }
                    for (n, key) in names(&a).iter().enumerate() {
                        let p = seen_at(&a, key, t).expect("it is seen all the time");
                        if let Some(o) = was[n] {
                            let step = (p.0 - o.0).hypot(p.1 - o.1);
                            // clockwise, by what its ring makes of the speed
                            let on = (o.0 - cx) * (p.1 - o.1) - (o.1 - cy) * (p.0 - o.0) > 0.0;
                            let want = speed * (o.0 - cx).hypot(o.1 - cy) / hz as f32;
                            assert!(on && step > 0.7 * want && step < 1.3 * want, "{key} at {i} of {hz}: {step} px, not {want}");
                            far.push((step, want));
                            wide = wide.max(step);
                        }
                        was[n] = Some(p);
                    }
                }
                given = on_paper(|p| p.shown) - given;
                println!("{ring:?}, {load}% load, {hz} Hz: largest gap {:.1} ms, largest step {wide:.3} px, {} places, handed over {given} times in 5 s", 1000.0 / hz, far.len());
                assert!(wide < most * 60.0 / hz as f32, "{wide}");
                assert!(given <= 3, "the program sleeps between two readings: {given}");
            }
        }
        // on battery: even steps, at most 60 a second and never under 30
        for hz in [60.0, 120.0, 144.0, 165.0, 240.0] {
            let mut a = gliding(100.0);
            let all: [fn(Option<Steps>) -> Option<Steps>; 5] = [|w| Some(Steps::of(60.0, 100.0, w)), |w| Some(Steps::of(120.0, 100.0, w)), |w| Some(Steps::of(144.0, 100.0, w)), |w| Some(Steps::of(165.0, 100.0, w)), |w| Some(Steps::of(240.0, 100.0, w))];
            a.saving = all[[60.0, 120.0, 144.0, 165.0, 240.0].iter().position(|x| *x == hz).unwrap()];
            a.fresh = true;
            a.present(std::ptr::null_mut());
            let key = names(&a)[0].clone();
            let mut at = vec![];
            for i in 1..(5.0 * hz) as usize {
                let t = 100.0 + i as f64 / hz;
                go_to(&a, t);
                if i == (3.0 * hz) as usize {
                    reading(&mut a, 1);
                    a.present(std::ptr::null_mut());
                }
                if seen_at(&a, &key, t) != seen_at(&a, &key, t - 1.0 / hz) {
                    at.push(i);
                }
            }
            let gaps: std::collections::BTreeSet<usize> = at.windows(2).map(|w| w[1] - w[0]).collect();
            let rate = at.len() as f64 / 5.0;
            assert!(gaps.len() == 1 && (30.0..=60.5).contains(&rate), "{hz}: gaps of {gaps:?} refreshes, {rate} a second");
        }
    }
    /// Another choice around the orbit fades in over the old one: at first all is as it was, then all is as it will be, and in
    /// between no step is a big one.
    #[test]
    fn another_ring_fades_in() {
        for to in [ring::Ring::Nothing, ring::Ring::Actions, ring::Ring::Fullest] {
            let mut a = gliding(20.0);
            // (a program is pointed at, so all stands: only the fade changes the picture)
            a.look("orb-python.exe", "");
            a.scene.borrow_mut().hold = true;
            a.build();
            go_to(&a, 101.0);
            a.present(std::ptr::null_mut());
            let was = composed(&a, 101.0, W, H);
            a.set_ring(to);
            a.build();
            a.present(std::ptr::null_mut());
            let r = a.scene.borrow().r;
            let r = [r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32];
            let at = |a: &App, t: f64| composed(a, t, W, H);
            assert!(differ(&at(&a, 101.0), &was, r) < 3000, "{to:?}: it begins as it was");
            let mut o = at(&a, 101.0);
            for i in 1..=6 {
                let n = at(&a, 101.0 + i as f64 * 0.07);
                let most = n.iter().zip(&o).map(|(p, q)| p.abs_diff(*q)).max().unwrap();
                assert!(most < 160, "{to:?}: a point changes by {most} at once at {i}");
                o = n;
            }
            go_to(&a, 102.0);
            a.fresh = true;
            a.present(std::ptr::null_mut());
            assert!(a.swap.is_none() && a.shown.iter().all(|l| !l.key.starts_with("was ")) && differ(&at(&a, 102.0), &o, r) < 40_000);
        }
    }
    /// Covered, locked, minimised: everything stands, and nothing is handed over. An hour later it goes on from there.
    #[test]
    fn it_comes_back_from_under_a_cover_without_a_jump() {
        let mut a = gliding(100.0);
        go_to(&a, 102.0);
        let l = names(&a);
        (a.hidden, a.seen) = (true, Area::default());
        a.present(std::ptr::null_mut());
        assert!(a.shown.iter().all(|l| !l.moves()), "nothing moves under a cover");
        let was: Vec<_> = l.iter().map(|k| seen_at(&a, k, 102.0).unwrap()).collect();
        let given = on_paper(|p| p.shown);
        go_to(&a, 2000.0);
        reading(&mut a, 1);
        a.present(std::ptr::null_mut());
        assert_eq!(on_paper(|p| p.shown), given, "not one picture");
        go_to(&a, 3702.0);
        (a.hidden, a.seen) = (false, Area::of([0, 0, W, H]));
        a.present(std::ptr::null_mut());
        for (k, was) in l.iter().zip(was) {
            let mut o = was;
            for i in 0..120 {
                let p = seen_at(&a, k, 3702.0 + i as f64 / 60.0).unwrap();
                assert!((p.0 - o.0).hypot(p.1 - o.1) < 1.3, "{k} at {i}: {o:?} {p:?}");
                o = p;
            }
            assert!((o.0 - was.0).hypot(o.1 - was.1) > 20.0, "and it goes on");
        }
    }
    /// Programs come, go and change their ring, and the next reading comes while they are on their way: no jump, nobody goes
    /// back on the circle, and nobody is on another one while both are seen.
    #[test]
    fn a_reading_in_the_middle_of_a_move_changes_nothing_at_once() {
        let mut a = gliding(30.0);
        let r = a.scene.borrow().r;
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let mut was: std::collections::HashMap<String, (f32, f32)> = Default::default();
        for i in 0..900 {
            let t = 100.0 + i as f64 / 120.0;
            go_to(&a, t);
            match i {
                60 => {
                    // one ends, one is slowed
                    let mut p = (*a.d.procs).clone();
                    p.groups.retain(|g| !g.name.eq_ignore_ascii_case("node.exe"));
                    a.d.procs = std::sync::Arc::new(p);
                    let mut ov = (*a.d.ov).clone();
                    ov.open = vec![history::open_row(&serde_json::json!({"ts": 1, "exe": "chat.exe", "pid": 5, "feature": "calm", "action": {"restrain": "calm"}}))];
                    a.d.ov = std::sync::Arc::new(ov);
                    a.build();
                }
                96 | 130 | 260 => {
                    // others come in the middle of that
                    let mut p = (*a.d.procs).clone();
                    let mut g = p.groups[0].clone();
                    (g.name, g.cores) = (format!("new{i}.exe"), 3.0);
                    p.groups.push(g);
                    a.d.procs = std::sync::Arc::new(p);
                    a.build();
                }
                _ => {}
            }
            a.present(std::ptr::null_mut());
            let l: Vec<_> = names(&a).into_iter().filter_map(|k| Some((seen_at(&a, &k, t)?, k))).collect();
            for (p, k) in &l {
                if let Some(o) = was.get(k) {
                    let step = (p.0 - o.0).hypot(p.1 - o.1);
                    assert!(step < 2.5, "{k} jumps {step} px at {i}");
                    let on = (o.0 - cx) * (p.1 - o.1) - (o.1 - cy) * (p.0 - o.0);
                    assert!(on > -0.02 * (o.0 - cx).hypot(o.1 - cy), "{k} goes back at {i}");
                }
            }
            for (n, (p, k)) in l.iter().enumerate() {
                assert!(l[n + 1..].iter().all(|(q, _)| (p.0 - q.0).hypot(p.1 - q.1) > 36.0), "{k} is on another one at {i}");
            }
            was = l.into_iter().map(|(p, k)| (k, p)).collect();
        }
        assert!(["new96.exe", "new130.exe", "new260.exe"].iter().all(|k| was.contains_key(*k)) && !was.contains_key("node.exe"));
        let far = |k: &str| (was[k].0 - cx).hypot(was[k].1 - cy);
        assert!(far("chat.exe") > far("new96.exe") + 20.0, "the slowed one is on its ring");
    }
    /// A press, the pointer, the keyboard's box and a screen reader's: all go by where a program is seen, not by where it was
    /// when the way was handed over.
    #[test]
    fn a_press_hits_what_is_seen() {
        let mut a = gliding(100.0);
        for (i, t) in [101.3, 103.1, 104.9].into_iter().enumerate() {
            let key = names(&a)[i].clone();
            let old = seen_at(&a, &key, a.planned).unwrap();
            go_to(&a, t);
            let p = seen_at(&a, &key, t).unwrap();
            assert!((p.0 - old.0).hypot(p.1 - old.1) > 15.0, "it went on since then");
            a.mouse(old.0, old.1);
            assert_ne!(a.now.hover, format!("orb-{key}"), "nothing is where it was");
            a.mouse(p.0 + 3.0, p.1 - 3.0);
            assert_eq!(a.now.hover, format!("orb-{key}"));
            // it waits for the press, and the press is on it
            a.present(std::ptr::null_mut());
            go_to(&a, t + 0.4);
            a.sync();
            assert!(a.rect(&format!("orb-{key}")).unwrap().has(p.0 + 3.0, p.1 - 3.0));
            a.press(&a.now.hover.clone());
            assert_eq!(a.l.sel, key);
            a.press(&format!("orb-{key}"));
            a.mouse(5.0, 5.0);
            a.present(std::ptr::null_mut());
            // the reader is told the place of this moment
            let mut n = 0;
            let (x, y) = seen_at(&a, &key, t + 0.4).unwrap();
            a.tell_reader();
            for (_, node) in access::tree(&a).nodes {
                if let Some(b) = node.bounds().filter(|_| node.label().is_some_and(|l| l.contains("Show what can be done"))) {
                    n += (b.x0 <= x as f64 && x as f64 <= b.x1 && b.y0 <= y as f64 && y as f64 <= b.y1) as usize;
                }
            }
            assert_eq!(n, 1, "one control is there");
        }
        // a pointer that rests: the program that comes to it lights up, and the circle goes on
        let key = names(&a)[0].clone();
        go_to(&a, 110.0);
        a.present(std::ptr::null_mut());
        let p = seen_at(&a, &key, 112.0).unwrap();
        a.mouse(p.0, p.1);
        let w = a.scene.borrow().next_under(p.0, p.1 + a.scroll, 110.0).expect("one comes");
        assert!(w < 2.0 && a.now.hover != format!("orb-{key}"), "{w}");
        go_to(&a, 112.0);
        a.sync();
        a.look_under();
        assert!(a.now.hover == format!("orb-{key}") && !a.scene.borrow().hold);
    }
    /// No compositor, and one that is lost: the window draws the whole picture itself, and asks for one again.
    #[test]
    fn without_a_compositor_nothing_is_missing() {
        let mut plain = window();
        plain.redraw();
        plain.seen = Area::of([0, 0, W, H]);
        plain.show(std::ptr::null_mut());
        let whole = px(&plain);
        on_paper(|p| *p = Paper { none: true, ..Default::default() });
        let mut a = window();
        (a.make, a.seen) = (sheet, Area::of([0, 0, W, H]));
        go_to(&a, 100.0);
        a.present(std::ptr::null_mut());
        assert!(!a.scene.borrow().glides() && px(&a) == whole, "the same picture as ever");
        assert!(a.scene.borrow().wait(1.0).is_some(), "and it moves as before");
        // half a minute later there is one
        on_paper(|p| p.none = false);
        go_to(&a, 110.0);
        a.present(std::ptr::null_mut());
        assert!(!a.scene.borrow().glides(), "it does not ask all the time");
        go_to(&a, 131.0);
        a.present(std::ptr::null_mut());
        assert!(a.scene.borrow().glides() && on_paper(|p| p.made) == 1);
        // Windows' "less motion" takes it away again
        a.scene.borrow_mut().still = true;
        a.present(std::ptr::null_mut());
        assert!(!a.scene.borrow().glides() && a.shown.is_empty());
    }
    #[test]
    fn a_lost_compositor_is_made_again() {
        let mut a = gliding(50.0);
        let key = names(&a)[2].clone();
        go_to(&a, 120.0);
        a.present(std::ptr::null_mut());
        let near = |a: &App, t: f64, p: (f32, f32)| seen_at(a, &key, t).is_some_and(|q| (p.0 - q.0).hypot(p.1 - q.1) < 1.0);
        // it says so itself: another one at once, from the same place
        go_to(&a, 121.0);
        let p = seen_at(&a, &key, 121.0).unwrap();
        on_paper(|x| x.dead = true);
        a.present(std::ptr::null_mut());
        assert!(on_paper(|x| x.made) == 2 && a.scene.borrow().glides() && near(&a, 121.0, p));
        // it is lost while it gets the pictures
        go_to(&a, 130.0);
        a.present(std::ptr::null_mut());
        go_to(&a, 131.0);
        let p = seen_at(&a, &key, 131.0).unwrap();
        on_paper(|x| x.fails = 1);
        a.fresh = true;
        a.present(std::ptr::null_mut());
        assert!(on_paper(|x| x.made) == 3 && a.scene.borrow().glides() && near(&a, 131.0, p));
        // and one that is lost again and again: the window draws it all itself in that same picture
        on_paper(|x| x.fails = 9);
        a.fresh = true;
        a.present(std::ptr::null_mut());
        assert!(!a.scene.borrow().glides() && on_paper(|x| x.made) <= 4);
        let shown = px(&a);
        let whole = afresh(&mut a);
        assert_eq!(differ(&shown, &whole, [0, 0, W, H]), 0);
        let h = a.scene.borrow().heart();
        let (x, y) = ((h.x + h.w / 2.0) as i32, (h.y + 6.0) as i32);
        let bg = C::Bg.rgb(true);
        assert_ne!(shown[((y * W + x) * 4) as usize], (bg & 255) as u8, "the middle is there");
    }
    /// What the compositor makes of the layers, worked out by hand: every picture turned, scaled and cut as it is told to.
    fn composed(a: &App, t: f64, w: i32, h: i32) -> Vec<u8> {
        let mut out: Vec<f32> = a.front.as_ref().unwrap().pixels().iter().map(|v| *v as f32).collect();
        for l in &a.shown {
            let b = (l.pic.make)(&a.g);
            let (px, (bw, bh)) = (b.pixels(), b.size);
            let (x, y, a, size) = (l.x.at(t), l.y.at(t), l.a.at(t), l.size.at(t));
            if a <= 0.0 {
                continue;
            }
            let (s, c) = l.turn.at(t).to_radians().sin_cos();
            let far = [(0.0, 0.0), (bw as f32, 0.0), (0.0, bh as f32), (bw as f32, bh as f32)].map(|p| (p.0 - l.mid.0).hypot(p.1 - l.mid.1)).into_iter().fold(0.0, f32::max) * size + 2.0;
            let at = |i: i32, j: i32, c: usize| if i < 0 || j < 0 || i >= bw || j >= bh { 0.0 } else { px[((j * bw + i) * 4) as usize + c] as f32 };
            for py in ((y - far).max(0.0) as i32)..((y + far).ceil() as i32).min(h) {
                for qx in ((x - far).max(0.0) as i32)..((x + far).ceil() as i32).min(w) {
                    let (dx, dy) = (qx as f32 + 0.5 - x, py as f32 + 0.5 - y);
                    let mut much = a;
                    if let Some(k) = l.clip {
                        let inside = |v: f32, lo: f32, hi: f32| (v + 0.5 - lo).clamp(0.0, 1.0) * (hi - v + 0.5).clamp(0.0, 1.0);
                        much *= inside(qx as f32 + 0.5, k[0], k[2]) * inside(py as f32 + 0.5, k[1], k[3]);
                    }
                    if let Some(k) = &l.cut {
                        let (s, c) = k.turn.at(t).to_radians().sin_cos();
                        much *= (0.5 - ((qx as f32 + 0.5 - k.x) * c + (py as f32 + 0.5 - k.y) * s)).clamp(0.0, 1.0);
                    }
                    if much <= 0.0 {
                        continue;
                    }
                    let (u, v) = ((dx * c + dy * s) / size + l.mid.0 - 0.5, (dy * c - dx * s) / size + l.mid.1 - 0.5);
                    let (i, j) = (u.floor(), v.floor());
                    let (fu, fv) = (u - i, v - j);
                    let of = |c: usize| (at(i as i32, j as i32, c) * (1.0 - fu) + at(i as i32 + 1, j as i32, c) * fu) * (1.0 - fv) + (at(i as i32, j as i32 + 1, c) * (1.0 - fu) + at(i as i32 + 1, j as i32 + 1, c) * fu) * fv;
                    let alpha = of(3) * much / 255.0;
                    let o = ((py * w + qx) * 4) as usize;
                    for c in 0..3 {
                        out[o + c] = of(c) * much + out[o + c] * (1.0 - alpha);
                    }
                }
            }
        }
        out.iter().map(|v| v.round().clamp(0.0, 255.0) as u8).collect()
    }
    /// Windows' own compositor, in a window on a desktop nobody sees: it puts every picture where the sums above put it, while
    /// all stands and while all moves. Not checked where there is none (no graphics card, a remote session).
    #[test]
    fn windows_puts_every_picture_where_it_belongs() {
        std::thread::spawn(|| unsafe {
            use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, SetThreadDesktop};
            use windows_sys::Win32::UI::{HiDpi::SetThreadDpiAwarenessContext, WindowsAndMessaging::*};
            #[link(name = "user32")]
            extern "system" {
                fn PrintWindow(h: *mut core::ffi::c_void, dc: *mut core::ffi::c_void, how: u32) -> i32;
            }
            let desk = CreateDesktopW(crate::base::ids(&format!("PacelineTest{}", std::process::id())).as_ptr(), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
            if desk.is_null() || SetThreadDesktop(desk) == 0 {
                return println!("not checked: no desktop of its own");
            }
            SetThreadDpiAwarenessContext(-4isize as _);
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, crate::base::ids("STATIC").as_ptr(), crate::base::ids("t").as_ptr(), WS_POPUP, 0, 0, W, H, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            ShowWindow(h, SW_SHOWNOACTIVATE);
            let pump = |ms: u64| {
                let t = std::time::Instant::now();
                let mut m = std::mem::zeroed();
                while t.elapsed().as_millis() < ms as u128 {
                    while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(Duration::from_millis(4));
                }
            };
            pump(50);
            // (with the screen off Windows makes no pictures to speak of, and moves none)
            let frames = || {
                use windows_sys::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
                let mut t: DWM_TIMING_INFO = std::mem::zeroed();
                t.cbSize = std::mem::size_of::<DWM_TIMING_INFO>() as u32;
                if DwmGetCompositionTimingInfo(std::ptr::null_mut(), &mut t) == 0 { t.cRefresh } else { 0 }
            };
            let was = frames();
            pump(500);
            if frames() < was + 10 {
                return println!("not checked: the screen is off");
            }
            for (load, stand, which) in [(20.0, true, ring::Ring::Gauges), (60.0, false, ring::Ring::Fullest)] {
                let mut stage = match glide::dwm(h as isize) {
                    Ok(s) => s,
                    Err(why) => return println!("not checked: {why}"),
                };
                let mut a = gliding(load);
                a.l.ring = which;
                if stand {
                    a.look("orb-python.exe", "");
                    a.scene.borrow_mut().hold = true;
                }
                a.build();
                // (first all is at its place, then it goes on by Windows' clock)
                a.scene.borrow_mut().fixed = Some(glide::clock());
                a.swap = None;
                a.fresh = true;
                a.present(std::ptr::null_mut());
                assert_eq!(stage.show(&a.g, &a.shown, a.down), Ok(()));
                // (both looks first: the sums below take longer than the way that was handed over)
                let looks = [300, 900].map(|wait| {
                    pump(wait);
                    let b = Back::new(W, H);
                    let (from, ok, to) = (glide::clock(), PrintWindow(h, b.dc as _, 2), glide::clock());
                    assert!(ok != 0 && stage.alive());
                    (from, to, b.pixels())
                });
                for (from, to, got) in looks {
                    // (only what the compositor shows: the bare window under it draws itself)
                    let on: Vec<R> = [STAGE, BLOCKS].iter().filter_map(|id| a.rect(id)).map(|r| r.grown(-3.0)).collect();
                    assert_eq!(on.len(), 2);
                    let far = |t: f64| {
                        let want = composed(&a, t, W, H);
                        (0..(W * H) as usize).filter(|i| on.iter().any(|r| r.has((*i as i32 % W) as f32, (*i as i32 / W) as f32))).filter(|i| (0..3).any(|c| got[4 * i + c].abs_diff(want[4 * i + c]) > 60)).count()
                    };
                    // (the picture shown is a refresh or two older than the clock)
                    let n = if stand { [from - 0.017, from].map(far).into_iter().min().unwrap() } else { [from - 0.034, from - 0.017, from, to].map(far).into_iter().min().unwrap() };
                    println!("{which:?} at {load} %, {}: {n} points differ", if stand { "standing" } else { "moving" });
                    assert!(stand || far(from - 0.25) > n + 500, "it does not move");
                    if n > 400 {
                        if let Ok(d) = std::env::var("PACELINE_PROBE_DIR") {
                            let _ = std::fs::write(std::path::Path::new(&d).join("windows.bgra"), &got);
                            let _ = std::fs::write(std::path::Path::new(&d).join("sums.bgra"), composed(&a, from, W, H));
                        }
                    }
                    assert!(n <= 400, "Windows shows something else");
                }
                drop(stage);
            }
            DestroyWindow(h);
            let _ = CloseDesktop(desk);
        })
        .join()
        .unwrap();
    }
    /// The page with the compositor's pictures over it is the page this program draws alone, at every scale; also while it
    /// moves, in the middle of a turn. With PACELINE_PROBE_DIR the pictures are kept.
    #[test]
    fn it_looks_the_same_with_and_without_the_compositor() {
        let keep = std::env::var("PACELINE_PROBE_DIR").ok();
        for dpi in [96.0, 120.0, 144.0] {
            for dark in [true, false] {
                for state in ["calm", "full", "helped", "fullest", "actions", "nothing"] {
                    // (every state at 100 %, the other scales with those that are laid out most unlike)
                    if dpi != 96.0 && (!dark || !matches!(state, "calm" | "actions")) {
                        continue;
                    }
                    let make = |on: bool| {
                        let mut a = render::orbit_app(W as f32);
                        a.d.disk = Some(12.0);
                        a.l.ring = match state { "fullest" => ring::Ring::Fullest, "actions" => ring::Ring::Actions, "nothing" => ring::Ring::Nothing, _ => ring::Ring::Gauges };
                        let k = dpi / 96.0;
                        (a.dpi, a.dark, a.size) = (dpi, dark, ((W as f32 * k) as i32, (H as f32 * k) as i32));
                        let o = a.d.reply["states"][state].clone();
                        o["status"].as_object().into_iter().flatten().for_each(|(k, v)| a.d.reply["status"][k] = v.clone());
                        a.seen = Area::of([0, 0, a.size.0, a.size.1]);
                        if on {
                            on_paper(|p| *p = Paper::default());
                            a.make = sheet;
                        }
                        go_to(&a, 100.0);
                        // (it stands still, as for a pointer on a program)
                        a.look("orb-python.exe", "");
                        a.scene.borrow_mut().hold = true;
                        a.build();
                        a.redraw();
                        a.present(std::ptr::null_mut());
                        a
                    };
                    let (mut alone, a) = (make(false), make(true));
                    // (seven seconds later: the orbit stands, the water went on)
                    go_to(&alone, 107.0);
                    alone.redraw();
                    alone.present(std::ptr::null_mut());
                    assert!(a.scene.borrow().glides() && !alone.scene.borrow().glides());
                    let (w, h) = a.size;
                    let (x, y) = (alone.front.as_ref().unwrap().pixels(), composed(&a, 107.0, w, h));
                    // (a name that goes with the current is between two points: this program draws its letters on whole ones, Windows
                    // shows them in between. There each point is like one beside it, in both ways)
                    let water = a.blocks.borrow().r;
                    let beside = |p: &[u8], q: &[u8], i: usize, c: usize| {
                        let (px, py) = (i as i32 % w, i as i32 / w);
                        let near = (-1..=1).flat_map(|v| (-1..=1).map(move |u| ((py + v).clamp(0, h - 1) * w + (px + u).clamp(0, w - 1)) as usize)).map(|n| q[n * 4 + c]);
                        let (lo, hi) = near.fold((255u8, 0u8), |e, v| (e.0.min(v), e.1.max(v)));
                        p[i * 4 + c].saturating_add(40) >= lo && p[i * 4 + c] <= hi.saturating_add(40)
                    };
                    let off = (0..(w * h) as usize).filter(|i| {
                        let soft = water.has((*i as i32 % w) as f32 * 96.0 / dpi, (*i as i32 / w) as f32 * 96.0 / dpi);
                        (0..3).any(|c| x[i * 4 + c].abs_diff(y[i * 4 + c]) > 40 && !(soft && beside(&x, &y, *i, c) && beside(&y, &x, *i, c)))
                    }).count();
                    if let Some(d) = &keep {
                        let name = |s: &str| format!("{d}/look-{state}-{}-{:.0}-{s}.png", if dark { "dark" } else { "light" }, dpi / 96.0 * 100.0);
                        std::fs::write(name("alone"), png_of(&x, w as usize, h as usize)).unwrap();
                        std::fs::write(name("compositor"), png_of(&y, w as usize, h as usize)).unwrap();
                    }
                    println!("{state} dark={dark} {dpi}: {off} of {} points differ", w * h);
                    // (at 125 and 150 % a line of text that ends on half a pixel can stand one pixel beside)
                    let much = if dpi != 96.0 { 200 } else { 1000 };
                    assert!(off * much < (w * h) as usize, "{state} {dark} {dpi}: {off} points differ");
                }
            }
        }
    }
    /// The same window with the programs as blocks.
    fn with_blocks(mut a: App) -> App {
        a.l.tile = choice::Tile::Blocks;
        a.build();
        (a.tile_swap, a.fresh) = (None, true);
        a.present(std::ptr::null_mut());
        a
    }
    /// Another look, and another layout: at first all is as it was, no step on the way is a big one, and at the end it is what
    /// a window that always had it shows.
    #[test]
    fn another_look_and_another_layout_fade_in() {
        type Set = fn(&mut App);
        let sets: [Set; 4] = [|a| a.set_tile(choice::Tile::Floor), |a| a.set_tile(choice::Tile::Blocks), |a| a.set_layout(choice::Page::Wide), |a| a.set_layout(choice::Page::Sea)];
        for (n, set) in sets.into_iter().enumerate() {
            let mut a = gliding(20.0);
            a.look("orb-python.exe", "");
            a.scene.borrow_mut().hold = true;
            a.build();
            go_to(&a, 101.0);
            a.present(std::ptr::null_mut());
            let at = |a: &App, t: f64| composed(a, t, W, H);
            let all = [0, 0, W, H];
            let was = at(&a, 101.0);
            set(&mut a);
            a.build();
            a.present(std::ptr::null_mut());
            let mut o = at(&a, 101.0);
            assert!(differ(&o, &was, all) < 3000, "{n}: it begins as it was: {}", differ(&o, &was, all));
            for i in 1..=6 {
                let p = at(&a, 101.0 + i as f64 * 0.07);
                let most = p.iter().zip(&o).map(|(p, q)| p.abs_diff(*q)).max().unwrap();
                assert!(most < 160, "{n}: a point changes by {most} at once at {i}");
                o = p;
            }
            go_to(&a, 102.0);
            a.present(std::ptr::null_mut());
            assert!(a.veil.is_none() && a.tile_swap.is_none() && a.shown.iter().all(|l| !l.key.starts_with("veil") && !l.key.starts_with("was ")), "{n}: what it was is gone");
        }
    }
    /// A number that gets another colour fades to it; with "less motion" it has it at once.
    #[test]
    fn a_new_colour_fades_in() {
        for less in [false, true] {
            let mut a = gliding(20.0);
            if less {
                a.scene.borrow_mut().still = true;
            }
            a.scene.borrow_mut().hold = true;
            go_to(&a, 101.0);
            a.build();
            a.present(std::ptr::null_mut());
            a.d.reply["status"]["ram"]["pct"] = 97.into();
            a.build();
            assert_eq!(a.tones.len() == 1 && a.tones.iter().all(|l| l.1.key.starts_with("veil tint memory") && l.1.clip.is_some()), !less, "less motion {less}");
            a.present(std::ptr::null_mut());
            go_to(&a, 102.0);
            a.present(std::ptr::null_mut());
            assert!(a.veil.is_none() && a.tones.is_empty() && a.shown.iter().all(|l| !l.key.starts_with("veil")), "it is over");
        }
    }
    /// Each value fades for itself: one that changes while another one fades, one that changes back at once, one whose reading
    /// is gone. At no moment is there a jump, and at the end nothing waits for anything.
    #[test]
    fn every_colour_has_its_own_memory() {
        let mut a = gliding(20.0);
        a.scene.borrow_mut().hold = true;
        a.l.ring = ring::Ring::Nothing;
        a.d.disk = Some(20.0);
        a.build();
        (a.veil, a.fresh) = (None, true);
        a.present(std::ptr::null_mut());
        let tags = |a: &App| a.tones.iter().map(|x| x.1.key.rsplit_once(' ').unwrap().0.to_string()).collect::<Vec<_>>();
        // (the same number: only its colour is looked at)
        let step = |a: &mut App, t: f64, change: &dyn Fn(&mut App), box_of: &str| {
            go_to(a, t);
            let r = a.tints.iter().find(|x| x.0 == box_of).unwrap().1;
            let area = [r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32];
            let was = composed(a, t, W, H);
            change(a);
            a.build();
            a.present(std::ptr::null_mut());
            let now = composed(a, t, W, H);
            let n = differ(&now, &was, area);
            assert!(n < 12, "{box_of} at {t}: {n} points change at once");
        };
        step(&mut a, 101.0, &|a| a.d.reply["status"]["ram"]["pct"] = 97.into(), "tint memory");
        assert_eq!(tags(&a), ["veil tint memory"]);
        step(&mut a, 101.2, &|a| a.d.disk = Some(95.0), "tint disk");
        assert_eq!(tags(&a), ["veil tint disk", "veil tint memory"], "the second one does not wait for the first");
        step(&mut a, 101.3, &|a| a.d.reply["status"]["ram"]["pct"] = 20.into(), "tint memory");
        assert_eq!(tags(&a), ["veil tint memory", "veil tint disk", "veil tint memory"]);
        // the disk is not read any more: its place is gone, the others are not taken for it
        go_to(&a, 103.0);
        a.d.disk = None;
        a.build();
        a.present(std::ptr::null_mut());
        assert!(!tags(&a).iter().any(|t| t.contains("memory") || t.contains("cpu")), "{:?}", tags(&a));
        go_to(&a, 105.0);
        a.present(std::ptr::null_mut());
        assert!(a.tones.is_empty() && a.veil.is_none() && a.shown.iter().all(|l| !l.key.starts_with("veil")), "it is over");
    }
    /// A card that comes or goes makes the tile another height: nothing jumps then either.
    #[test]
    fn a_card_that_comes_moves_nothing_at_once() {
        let mut a = gliding(20.0);
        go_to(&a, 101.0);
        a.present(std::ptr::null_mut());
        let was = composed(&a, 101.0, W, H);
        let h = a.blocks.borrow().r.h;
        a.press("orb-python.exe");
        a.present(std::ptr::null_mut());
        assert!(a.blocks.borrow().r.h < h, "it gives its room");
        let n = differ(&composed(&a, 101.0, W, H), &was, [0, 0, W, H]);
        assert!(n < 6000, "{n} points change at once");
    }
    /// The tile stands lower on the page by the height of a card: the water, and what a press on it gets, go with it.
    #[test]
    fn the_water_goes_with_its_tile() {
        let mut a = render::orbit_app(368.0);
        (a.dpi, a.size, a.view_h, a.make) = (96.0, (368, 692), 692.0, sheet);
        a.seen = Area::of([0, 0, 368, 692]);
        go_to(&a, 100.0);
        a.build();
        let r = a.rect(BLOCKS).unwrap();
        let k = a.blocks.borrow().beside(false, None, 1).unwrap();
        let was = a.blocks.borrow().place(&k).unwrap();
        a.press("orb-browser.exe");
        let n = a.rect(BLOCKS).unwrap();
        let p = a.blocks.borrow().place(&k).unwrap();
        assert!(n.h == r.h && n.y > r.y + 10.0 && (p.y - was.y - (n.y - r.y)).abs() <= 1.0, "{r:?} {n:?} {was:?} {p:?}");
    }
    /// Every look in every layout: hidden, nothing is handed over and nothing moves; with less motion it is a picture that stands.
    #[test]
    fn no_look_moves_when_hidden_or_with_less_motion() {
        for (page, ..) in choice::Page::ALL {
            for (tile, ..) in choice::Tile::ALL {
                let mut a = gliding(60.0);
                (a.l.layout, a.l.tile) = (page, tile);
                a.build();
                (a.veil, a.tile_swap, a.fresh) = (None, None, true);
                a.present(std::ptr::null_mut());
                let wet = tile != choice::Tile::Blocks;
                assert_eq!(a.shown.iter().skip(a.orbs).any(|l| l.moves()), wet, "{tile:?}: the water moves, the blocks stand");
                go_to(&a, 103.0);
                (a.hidden, a.seen) = (true, Area::default());
                a.present(std::ptr::null_mut());
                assert!(a.shown.iter().all(|l| !l.moves()), "{page:?} {tile:?}");
                let given = on_paper(|p| p.shown);
                go_to(&a, 900.0);
                reading(&mut a, 1);
                a.present(std::ptr::null_mut());
                assert_eq!(on_paper(|p| p.shown), given, "{page:?} {tile:?}: not one picture");
                // less motion
                (a.hidden, a.seen) = (false, Area::of([0, 0, W, H]));
                a.scene.borrow_mut().still = true;
                a.build();
                a.redraw();
                a.present(std::ptr::null_mut());
                let x = px(&a);
                go_to(&a, 930.0);
                a.redraw();
                a.present(std::ptr::null_mut());
                assert_eq!((a.ripples(), a.film, differ(&x, &px(&a), a.px(a.blocks.borrow().r))), (false, false, 0), "{page:?} {tile:?}: it stands");
            }
        }
    }
    /// What one step costs where no compositor moves the pictures (15 a second at most): a number to read, not a check.
    /// `cargo test --release what_a_step -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn what_a_step_costs_without_a_compositor() {
        for (page, tile) in [(choice::Page::Tidy, choice::Tile::Quiet), (choice::Page::Tidy, choice::Tile::Floor), (choice::Page::Tidy, choice::Tile::Blocks), (choice::Page::Sea, choice::Tile::Quiet), (choice::Page::Sea, choice::Tile::Floor)] {
            let mut a = window();
            a.seen = Area::of([0, 0, W, H]);
            (a.l.layout, a.l.tile) = (page, tile);
            a.build();
            a.redraw();
            a.present(std::ptr::null_mut());
            for (what, orbit, water) in [("the orbit", true, false), ("the water", false, true)] {
                let from = Instant::now();
                for i in 0..200 {
                    go_to(&a, 101.0 + i as f64 * 0.066);
                    if orbit {
                        let due = { let mut s = a.scene.borrow_mut(); s.step(0.066); s.due() };
                        due.into_iter().for_each(|r| a.dirt(r));
                    }
                    a.ripple = water && a.ripples();
                    a.present(std::ptr::null_mut());
                }
                println!("{page:?} {tile:?}, {what}: {:.2} ms a step", from.elapsed().as_secs_f64() * 5.0);
            }
        }
    }
    /// The page at every height a window can have, in every look and layout: it is always built, and the biggest program of
    /// every state is a bubble with its name. (In parts, so they run beside each other. The same height in points is the same
    /// page at every scale, and up to 560 points all heights are the same page: each is built once. The box of the picture is
    /// the same in every look: the page is built with the blocks, then each water is worked out in every box there is.)
    fn at_every_height(page: choice::Page, widths: &[f32]) {
        let from = Instant::now();
        let (mut boxes, mut n) = (std::collections::BTreeMap::new(), 0);
        let mut heights = std::collections::BTreeSet::new();
        for k in [1.0, 1.25, 1.5, 2.0] {
            heights.extend((300..=1600).map(|px| ((px as f32 / k).max(560.0) * 1000.0).round() as u32));
        }
        let mut progs = vec![];
        for w in widths {
            let mut a = render::orbit_app(*w);
            render::five(&mut a);
            (a.l.layout, a.l.tile) = (page, choice::Tile::Blocks);
            let mut at = |h: f32| {
                a.view_h = h;
                a.build();
                n += 1;
                let r = a.blocks.borrow().r;
                boxes.insert([r.w, r.h].map(f32::to_bits), (*w, h));
                (r, a.height)
            };
            // (these are the same page, and so is every height of a narrow window)
            let low = at(150.0);
            assert!([300.0, 450.0, 560.0].into_iter().all(|h| at(h) == low), "{page:?} {w}");
            if at(900.0) == low && at(1600.0) == low {
                assert!(*w < 860.0, "{page:?} {w}: the height changes nothing");
                [700.0, 1100.0, 1280.0].into_iter().for_each(|h| assert_eq!(at(h), low, "{page:?} {w} {h}"));
            } else {
                for h in &heights {
                    at(*h as f32 / 1000.0);
                }
            }
            progs = a.blocks.borrow().progs().to_vec();
        }
        let pages = from.elapsed().as_secs_f64();
        let g = Gfx::new().unwrap();
        for (b, (w, h)) in &boxes {
            let r = R::new(16.0, 200.0, f32::from_bits(b[0]), f32::from_bits(b[1]));
            for floor in [false, true] {
                let mut x = water::Water::default();
                x.take(&g, &progs, r, 1.0, 5.0, floor, false);
                x.big_ones(&progs).into_iter().for_each(|(who, name)| assert!(name.is_some(), "{page:?}, {w} x {h}, floor {floor}: {who} has no bubble with a name"));
            }
        }
        assert!(boxes.keys().all(|b| f32::from_bits(b[1]) >= 110.0), "{page:?}: too low for names");
        println!("{page:?} {widths:?}: {n} pages in {pages:.1} s, {} boxes in {:.1} s", boxes.len(), from.elapsed().as_secs_f64() - pages);
    }
    #[test]
    fn overview_tidy_holds_at_every_height() {
        at_every_height(choice::Page::Tidy, &[320.0, 368.0, 420.0, 720.0, 977.0, 993.0]);
    }
    #[test]
    fn overview_tidy_holds_at_every_height_when_large() {
        at_every_height(choice::Page::Tidy, &[1384.0, 1904.0]);
    }
    #[test]
    fn overview_wide_holds_at_every_height() {
        at_every_height(choice::Page::Wide, &[320.0, 368.0, 420.0, 720.0, 977.0, 993.0]);
    }
    #[test]
    fn overview_wide_holds_at_every_height_when_large() {
        at_every_height(choice::Page::Wide, &[1384.0, 1904.0]);
    }
    #[test]
    fn overview_sea_holds_at_every_height() {
        at_every_height(choice::Page::Sea, &[320.0, 368.0, 420.0, 720.0, 977.0]);
    }
    #[test]
    fn overview_sea_holds_at_every_height_when_large() {
        at_every_height(choice::Page::Sea, &[1384.0]);
    }
    #[test]
    fn overview_sea_holds_at_every_height_when_largest() {
        at_every_height(choice::Page::Sea, &[1904.0]);
    }
    #[test]
    fn overview_sea_holds_at_every_height_beside() {
        at_every_height(choice::Page::Sea, &[993.0]);
    }
    /// The heights a window went down at, with the page as it is there.
    #[test]
    fn the_overview_is_built_where_the_least_place_is_the_only_one() {
        for (page, w, heights, k) in [(choice::Page::Tidy, 993.0, 630..=640, 1.0), (choice::Page::Tidy, 993.0, 945..=956, 1.5), (choice::Page::Wide, 993.0, 668..=678, 1.0), (choice::Page::Wide, 1384.0, 668..=678, 1.0)] {
            for tile in [choice::Tile::Quiet, choice::Tile::Floor] {
                for px in heights.clone() {
                    let mut a = render::orbit_app(w);
                    render::five(&mut a);
                    (a.l.layout, a.l.tile, a.dpi, a.view_h) = (page, tile, 96.0 * k, px as f32 / k);
                    a.build();
                }
            }
        }
    }
    /// A page that fills the window has no scroll bar, at every size in points and every scale of Windows; a longer one has it.
    #[test]
    fn a_page_that_fits_has_no_scroll_bar() {
        let mut full = 0;
        for k in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.25] {
            for px in (690..1300).step_by(7) {
                let mut a = render::orbit_app(993.0);
                (a.dpi, a.view_h) = (96.0 * k, (px as f32 * k).round() / k + 1.0 / 3.0);
                a.build();
                let (all, page) = bar(a.height, a.view_h);
                let over = a.height - a.view_h;
                assert_eq!(all > page, over >= 1.0, "{k} {px}: {} in {}", a.height, a.view_h);
                assert!(over < 1.0 || over >= 8.0 || px < 760, "{k} {px}: {over} over");
                full += (over.abs() < 1.0) as usize;
            }
        }
        assert!(full > 200, "{full}");
        assert_eq!([bar(800.4, 800.4), bar(801.9, 800.4), bar(0.0, 0.0)], [(800, 800), (802, 800), (1, 1)]);
    }
    /// The biggest slowed program has a long name: it is a bubble with a name on the page, and the words about it have all of it.
    #[test]
    fn a_long_name_is_a_bubble_on_the_overview() {
        for w in [368.0, 977.0, 993.0] {
            for tile in [choice::Tile::Quiet, choice::Tile::Floor] {
                for name in [render::LONG[0], render::LONG[1], "a program with a name of more than forty letters.exe"] {
                    let mut a = render::orbit_app(w);
                    render::long(&mut a, name);
                    a.l.tile = tile;
                    a.build();
                    let b = a.blocks.borrow();
                    for (who, name) in b.water().big_ones(b.progs()) {
                        assert!(name.is_some(), "{w} {tile:?} {name:?}: {who} is only specks");
                    }
                    let k = water::id_of(&name.to_lowercase(), blocks::Level::Slowed);
                    let full = name.trim_end_matches(".exe").to_lowercase();
                    assert!(b.words(&k).join(" ").to_lowercase().contains(&full), "{:?}", b.words(&k));
                }
            }
        }
    }
    /// All five states with long names among them, in every narrow window: a stone with a long name leaves the biggest slowed
    /// program its bubble.
    #[test]
    fn the_overview_has_the_biggest_of_every_state_when_narrow() {
        for (page, ..) in choice::Page::ALL {
            for tile in [choice::Tile::Quiet, choice::Tile::Floor] {
                for w in (320..=420).step_by(4).chain([977]) {
                    let mut a = render::orbit_app(w as f32);
                    render::crowded(&mut a);
                    (a.l.layout, a.l.tile) = (page, tile);
                    a.build();
                    let b = a.blocks.borrow();
                    let big = b.water().big_ones(b.progs());
                    assert_eq!(big.len(), 5, "every state is there");
                    big.into_iter().for_each(|(who, name)| assert!(name.is_some(), "{page:?} {tile:?} {w}: {who} is only specks"));
                }
            }
        }
    }
    /// Two layers with one name are refused by the compositor: changes that follow each other in less than a second never
    /// give two of them, whatever else fades then.
    #[test]
    fn quick_changes_of_the_water_never_give_two_layers_one_name() {
        for (tile, step) in [(choice::Tile::Quiet, 0.3), (choice::Tile::Floor, 0.5), (choice::Tile::Quiet, 0.5), (choice::Tile::Floor, 0.3)] {
            let mut a = gliding(20.0);
            a.l.tile = tile;
            for i in 0..15 {
                go_to(&a, 101.0 + i as f64 * step);
                // (each time others are slowed: a dot turns back before it is there)
                let mut ov = (*a.d.ov).clone();
                ov.open = a.d.procs.groups.iter().enumerate().filter(|(k, _)| number_of((i, k)) % 5 < 2).map(|(_, g)| history::open_row(&serde_json::json!({"ts": 1, "exe": g.name, "pid": 6, "n": 40, "feature": "calm", "reason": "busy", "action": {"restrain": "calm"}}))).collect();
                a.d.ov = std::sync::Arc::new(ov);
                match i {
                    12 => a.set_layout(choice::Page::Wide),
                    13 => a.set_tile(if tile == choice::Tile::Quiet { choice::Tile::Floor } else { choice::Tile::Quiet }),
                    _ => {}
                }
                a.build();
                a.present(std::ptr::null_mut());
                let mut l: Vec<&str> = a.shown.iter().map(|l| l.key.as_str()).collect();
                l.sort();
                let two = l.windows(2).find(|x| x[0] == x[1]);
                assert!(two.is_none(), "{tile:?}, change {i} after {step} s: {two:?}");
            }
        }
    }
    /// What fades is over when the page is left, or when nobody sees the tile: no timer stays for it.
    #[test]
    fn a_fade_ends_when_the_overview_is_left() {
        type Do = fn(&mut App);
        let changes: [Do; 4] = [|a| a.set_tile(choice::Tile::Floor), |a| a.set_layout(choice::Page::Wide), |a| a.press("orb-python.exe"), |a| a.set_ring(ring::Ring::Fullest)];
        let leaves: [Do; 2] = [|a| a.show_page(DETAILS), |a| a.press("tile-0")];
        for (i, change) in changes.into_iter().enumerate() {
            for (j, leave) in leaves.into_iter().enumerate() {
                let mut a = gliding(20.0);
                go_to(&a, 101.0);
                change(&mut a);
                a.build();
                a.present(std::ptr::null_mut());
                assert!(a.veil.is_some() || a.tile_swap.is_some() || a.swap.is_some(), "{i}: it fades");
                go_to(&a, 101.1);
                leave(&mut a);
                a.d.cores = a.levels.borrow().clone();
                a.build();
                a.present(std::ptr::null_mut());
                assert!(!a.on_orbit() && a.veil.is_none() && a.tile_swap.is_none() && a.swap.is_none(), "{i} {j}: it is over");
                go_to(&a, 103.0);
                a.present(std::ptr::null_mut());
                assert!(a.next().is_none_or(|ms| ms >= 250), "{i} {j}: the timer goes every {:?} ms", a.next());
            }
        }
        // (another look, while the tile is covered)
        let mut a = gliding(20.0);
        let r = a.px(a.blocks.borrow().r);
        a.seen = Area::of([0, 0, r[0] - 20, H]);
        go_to(&a, 101.0);
        a.present(std::ptr::null_mut());
        a.set_tile(choice::Tile::Floor);
        a.build();
        for t in [101.0, 101.2, 101.7, 102.0] {
            go_to(&a, t);
            a.present(std::ptr::null_mut());
        }
        assert!(a.tile_swap.is_none() && a.next().is_none_or(|ms| ms >= 100), "covered: every {:?} ms", a.next());
    }
    /// Without a compositor the water is drawn a few times a second, whatever else is drawn more often.
    #[test]
    fn the_water_steps_seldom_without_a_compositor() {
        for tile in [choice::Tile::Quiet, choice::Tile::Floor] {
            let mut a = window();
            a.seen = Area::of([0, 0, W, H]);
            a.l.tile = tile;
            go_to(&a, 100.0);
            a.build();
            a.redraw();
            a.present(std::ptr::null_mut());
            let (mut t, mut steps, mut orbit) = (110.0, 0, 0);
            go_to(&a, t);
            a.present(std::ptr::null_mut());
            while t < 120.0 {
                let ms = a.next().expect("it moves");
                t += ms as f64 / 1000.0;
                go_to(&a, t);
                a.step(ms as f32 / 1000.0);
                (steps, orbit) = (steps + a.ripple as usize, orbit + 1);
                a.present(std::ptr::null_mut());
            }
            println!("{tile:?}: {steps} steps of the water in 10 s, the timer fired {orbit} times");
            assert!((30..=52).contains(&steps), "{tile:?}: {steps} steps in 10 s");
        }
    }
    /// On battery the water keeps to the even steps too.
    #[test]
    fn on_battery_the_water_keeps_to_the_steps() {
        for floor in [false, true] {
            let mut a = gliding(60.0);
            a.l.tile = if floor { choice::Tile::Floor } else { choice::Tile::Quiet };
            a.saving = |w| Some(Steps::of(165.0, 100.0, w));
            a.build();
            (a.tile_swap, a.fresh) = (None, true);
            a.present(std::ptr::null_mut());
            let at = |t: f64| a.shown.iter().skip(a.orbs).map(|l| [l.x.at(t), l.y.at(t), l.turn.at(t), l.a.at(t)].map(f32::to_bits)).collect::<Vec<_>>();
            let n = (1..165).filter(|i| at(101.0 + *i as f64 / 165.0) != at(101.0 + (*i - 1) as f64 / 165.0)).count();
            assert!((1..=62).contains(&n), "{floor}: {n} steps a second");
        }
    }
    /// So many programs of the list are slowed now, from the `skip`th on.
    fn slow(a: &mut App, skip: usize) {
        let mut ov = (*a.d.ov).clone();
        ov.open = a.d.procs.groups.iter().skip(skip).map(|g| history::open_row(&serde_json::json!({"ts": 1, "exe": g.name, "pid": 6, "n": 40, "feature": "calm", "reason": "busy", "action": {"restrain": "calm"}}))).collect();
        a.d.ov = std::sync::Arc::new(ov);
        a.build();
    }
    /// How many points of a box are clearly another colour.
    fn unlike(x: &[u8], y: &[u8], w: i32, r: Px) -> usize {
        (r[1].max(0)..r[3]).flat_map(|j| (r[0]..r[2]).map(move |i| ((j * w + i) * 4) as usize)).filter(|i| (0..3).any(|c| x[i + c].abs_diff(y[i + c]) > 25)).count()
    }
    fn tile_box(a: &App) -> Px {
        a.px(a.blocks.borrow().r)
    }
    /// The orbit is covered, or scrolled away in a narrow window: the tile beside or under it goes on, with the compositor and
    /// without one, and it stays on its place of the page.
    #[test]
    fn the_tile_goes_on_while_the_orbit_is_not_seen() {
        let mut a = with_blocks(gliding(20.0));
        let s = a.scene.borrow().r;
        a.seen = Area::of([s.right().ceil() as i32 + 4, 0, W, H]);
        go_to(&a, 108.0);
        slow(&mut a, 0);
        a.present(std::ptr::null_mut());
        assert!(!a.live && a.tile_live && a.shown.iter().take(a.orbs).all(|l| !l.moves()) && a.shown.iter().skip(a.orbs).any(|l| l.moves()), "the covered part stands, the tile fades");
        go_to(&a, 109.0);
        let k = a.blocks.borrow().boxes()[0].clone();
        a.now.hover = PROGRAMS.into();
        a.point_block(Some(k.0));
        a.present(std::ptr::null_mut());
        assert!(a.shown.iter().any(|l| l.key.starts_with("block tip")), "its words show");
        a.point_block(None);
        a.present(std::ptr::null_mut());
        let (x, r) = (composed(&a, 109.0, W, H), tile_box(&a));
        a.seen = Area::of([0, 0, W, H]);
        a.redraw();
        a.present(std::ptr::null_mut());
        assert!(a.live && unlike(&x, &composed(&a, 111.0, W, H), W, r) == 0, "nothing of it was old");
        // a narrow window, scrolled down
        for none in [false, true] {
            on_paper(|p| *p = Paper { none, ..Default::default() });
            let mut a = render::orbit_app(420.0);
            a.l.tile = choice::Tile::Blocks;
            (a.dpi, a.size, a.view_h, a.make) = (96.0, (420, 600), 600.0, sheet);
            a.seen = Area::of([0, 0, 420, 600]);
            go_to(&a, 100.0);
            a.build();
            a.redraw();
            a.present(std::ptr::null_mut());
            let to = (a.blocks.borrow().r.y - 200.0).round();
            for y in [to / 2.0, to - 40.0, to] {
                a.scroll = y.round();
                a.redraw();
                a.present(std::ptr::null_mut());
                assert!(none || a.down == -a.scroll, "it goes with the page");
            }
            assert!(!a.stage_seen() && a.tile_seen());
            go_to(&a, 108.0);
            slow(&mut a, 0);
            a.present(std::ptr::null_mut());
            assert!(a.film, "the timer has something to do");
            go_to(&a, 108.3);
            a.present(std::ptr::null_mut());
            go_to(&a, 111.0);
            a.present(std::ptr::null_mut());
            assert!(!a.film);
            let of = |a: &App| if none { px(a) } else { composed(a, 111.0, 420, 600) };
            let (x, r) = (of(&a), tile_box(&a));
            a.redraw();
            a.present(std::ptr::null_mut());
            assert_eq!(unlike(&x, &of(&a), 420, r), 0, "without a compositor: {none}");
        }
    }
    /// On battery the change of the tile and the fade to another ring keep to the even steps too.
    #[test]
    fn on_battery_no_change_goes_at_every_refresh() {
        for hz in [120.0, 165.0, 240.0] {
            let mut a = with_blocks(gliding(20.0));
            a.saving = if hz == 120.0 { |w| Some(Steps::of(120.0, 100.0, w)) } else if hz == 165.0 { |w| Some(Steps::of(165.0, 100.0, w)) } else { |w| Some(Steps::of(240.0, 100.0, w)) };
            let rate = |a: &App, from: f64, secs: f64, tile: bool| {
                let at = |t: f64| a.shown.iter().enumerate().filter(|(i, _)| (*i >= a.orbs) == tile).map(|(_, l)| (l.a.at(t) * 1e4) as i64).collect::<Vec<_>>();
                (1..(secs * hz) as usize).filter(|i| at(from + *i as f64 / hz) != at(from + (*i - 1) as f64 / hz)).count() as f64 / secs
            };
            go_to(&a, 101.0);
            slow(&mut a, 0);
            a.present(std::ptr::null_mut());
            let film = rate(&a, 101.02, 0.5, true);
            go_to(&a, 103.0);
            a.set_ring(ring::Ring::Fullest);
            a.build();
            a.present(std::ptr::null_mut());
            // (the column gets the numbers the gauges said: the whole window fades)
            let fade = rate(&a, 103.02, 0.3, a.veil.is_some());
            assert!((30.0..=62.0).contains(&film) && (30.0..=62.0).contains(&fade), "{hz}: {film} and {fade} steps a second");
        }
    }
    /// A second change in the middle of the first one, and a third: the tile goes on from what is seen, and ends at the last.
    #[test]
    fn a_change_of_the_tile_in_the_middle_of_another_is_no_jump() {
        let mut a = with_blocks(gliding(20.0));
        go_to(&a, 108.0);
        slow(&mut a, 0);
        a.present(std::ptr::null_mut());
        let r = tile_box(&a);
        for (i, t) in [108.3, 108.47].into_iter().enumerate() {
            go_to(&a, t);
            let was = composed(&a, t, W, H);
            slow(&mut a, 3 - i);
            a.present(std::ptr::null_mut());
            for j in 0..2 {
                let n = unlike(&was, &composed(&a, t + j as f64 / 60.0, W, H), W, r);
                assert!(n < 400, "{n} points jump at {t}");
            }
        }
        go_to(&a, 110.0);
        a.present(std::ptr::null_mut());
        let x = composed(&a, 110.0, W, H);
        assert_eq!(a.shown.iter().filter(|l| l.key.starts_with("blocks ")).count(), 1, "the pictures of the change are gone");
        a.redraw();
        a.present(std::ptr::null_mut());
        assert_eq!(unlike(&x, &composed(&a, 111.0, W, H), W, r), 0);
    }
    /// Windows keeps a picture by its number: the same number is the same picture, whatever is around the orbit, however the
    /// page is laid out and however large the window is. Else an old one is put where the new one belongs.
    #[test]
    fn one_number_is_one_picture() {
        let mut kept: std::collections::HashMap<u64, (String, (i32, i32), Vec<u8>)> = Default::default();
        let mut bad = std::collections::BTreeSet::new();
        let mut a = gliding(20.0);
        let mut t = 101.0;
        for (w, h) in [(W, H), (W, H + 120), (W - 200, H)] {
            a.size = (w, h);
            (a.w, a.view_h, a.seen) = (w as f32, h as f32, Area::of([0, 0, w, h]));
            for (page, ..) in choice::Page::ALL {
                for (r, ..) in ring::ALL {
                    for (tile, ..) in choice::Tile::ALL {
                        // (the middle says the same all the time)
                        go_to(&a, t);
                        a.set_layout(page);
                        a.set_ring(r);
                        a.set_tile(tile);
                        a.build();
                        a.present(std::ptr::null_mut());
                        t += 5.0;
                        go_to(&a, t);
                        a.present(std::ptr::null_mut());
                        for l in &a.shown {
                            let b = (l.pic.make)(&a.g);
                            let now = b.pixels();
                            let was = kept.entry(l.pic.of).or_insert_with(|| (format!("{page:?} {r:?} {tile:?}"), b.size, now.clone()));
                            if was.1 != b.size || was.2 != now {
                                let n = l.key.rsplit_once(' ').map_or(l.key.as_str(), |k| k.0);
                                bad.insert(format!("{n}: {:?} as with {}, now {:?}", was.1, was.0, b.size));
                            }
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} pictures are taken for others: {:#?}", bad.len(), bad.iter().take(12).collect::<Vec<_>>());
    }
    /// What is handed over, as it is seen at a time: of each thing its picture, how much of it is there and where it is. The
    /// programs of the orbit: how far out, and how far from the first one (the circle can stand elsewhere).
    fn looks_like(a: &App, t: f64) -> std::collections::BTreeMap<String, [f32; 4]> {
        let r = a.scene.borrow().r;
        let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let mut first = None;
        a.shown.iter().filter(|l| l.a.at(t) > 0.004 && !l.key.starts_with("blocks air")).map(|l| {
            let (x, y) = (l.x.at(t), l.y.at(t));
            let at = match l.key.split(' ').next() {
                Some("disc") => {
                    let turn = (x - cx).atan2(cy - y);
                    let by = turn - *first.get_or_insert(turn);
                    [(x - cx).hypot(y - cy), 50.0 * by.sin()]
                }
                Some("name" | "tail") => [0.0, 0.0],
                _ => [x, y],
            };
            (l.key.clone(), [l.a.at(t), at[0], at[1], l.size.at(t)])
        }).collect()
    }
    /// What of two windows differs.
    fn unlike_of(a: &std::collections::BTreeMap<String, [f32; 4]>, b: &std::collections::BTreeMap<String, [f32; 4]>) -> Vec<String> {
        let near = |p: &[f32; 4], q: &[f32; 4]| (p[0] - q[0]).abs() < 0.02 && (p[1] - q[1]).abs() < 1.6 && (p[2] - q[2]).abs() < 1.6 && (p[3] - q[3]).abs() < 0.02;
        let mut v: Vec<String> = a.iter().filter(|(k, p)| !b.get(*k).is_some_and(|q| near(p, q))).map(|(k, p)| format!("{k} {p:.2?}, not {:.2?}", b.get(k))).collect();
        v.extend(b.iter().filter(|(k, _)| !a.contains_key(*k)).map(|(k, p)| format!("{k} {p:.2?} is missing")));
        v
    }
    /// All that the water does comes again after so many seconds.
    const ALL_ROUND: f64 = 336.0;
    type Change = (&'static str, fn(&mut App));
    /// What can become another picture: the states, who is there, the size of the window, the look, the layout and the ring.
    const CHANGES: [Change; 9] = [
        ("slowed", |a| slow(a, 2)),
        ("more slowed", |a| slow(a, 0)),
        ("normal again", |a| slow(a, 99)),
        ("one ends", |a| {
            let mut p = (*a.d.procs).clone();
            p.groups.retain(|g| !g.name.eq_ignore_ascii_case("node.exe"));
            a.d.procs = std::sync::Arc::new(p);
            a.build();
        }),
        ("another in the middle", |a| {
            a.d.reply["status"]["choke"]["late_ms"] = 77.into();
            a.d.reply["status"]["ram"]["pct"] = 97.into();
            a.build();
        }),
        ("the size", |a| {
            a.sized(W - 160, H + 90);
            a.seen = if a.hidden { Area::default() } else { Area::of([0, 0, a.size.0, a.size.1]) };
        }),
        ("the look", |a| {
            a.set_tile(if a.l.tile == choice::Tile::Quiet { choice::Tile::Floor } else { choice::Tile::Quiet });
            a.build();
        }),
        ("the layout", |a| {
            a.set_layout(choice::Page::Wide);
            a.build();
        }),
        ("the ring", |a| {
            a.set_ring(ring::Ring::Nothing);
            a.build();
        }),
    ];
    /// A window with this look whose circle stands, everything in it at rest at the time 111.
    fn resting(tile: choice::Tile) -> App {
        let mut a = gliding(20.0);
        a.look("orb-python.exe", "");
        a.scene.borrow_mut().hold = true;
        a.l.tile = tile;
        a.build();
        for t in [100.0, 105.0, 111.0] {
            go_to(&a, t);
            a.present(std::ptr::null_mut());
        }
        a
    }
    fn hide(a: &mut App, yes: bool) {
        (a.hidden, a.seen) = (yes, if yes { Area::default() } else { Area::of([0, 0, a.size.0, a.size.1]) });
        a.present(std::ptr::null_mut());
    }
    /// Covered in the middle of a change, changed again under the cover, uncovered: what is handed over is at every moment what
    /// a window shows that was never covered and is at rest, with nothing half there and no picture from before.
    fn under_a_cover(tile: choice::Tile) {
        let mut bad = vec![];
        for (i, (one, first)) in CHANGES.iter().enumerate() {
            for (two, second) in [None, Some(&CHANGES[(i + 1) % CHANGES.len()]), Some(&CHANGES[(i + 4) % CHANGES.len()])].into_iter().map(|c| c.map_or(("", None), |c| (c.0, Some(c.1)))) {
                for after in if second.is_none() { &[0.0, 0.1, 0.3][..] } else { &[0.1] } {
                    let (mut a, mut b) = (resting(tile), resting(tile));
                    for x in [&mut a, &mut b] {
                        first(x);
                        if *after > 0.0 {
                            x.present(std::ptr::null_mut());
                        }
                    }
                    let what = format!("{tile:?}, {one}, covered after {after} s, {two}");
                    let mut t = 111.0 + after;
                    // (a window that was never covered, long after: the same moment of the water)
                    let rest = |b: &mut App, t: f64| {
                        go_to(b, t + ALL_ROUND - 20.0);
                        b.present(std::ptr::null_mut());
                        go_to(b, t + ALL_ROUND);
                        (b.fresh, b.retile) = (true, true);
                        b.present(std::ptr::null_mut());
                        looks_like(b, t + ALL_ROUND)
                    };
                    go_to(&a, t);
                    hide(&mut a, true);
                    if second.is_none() {
                        let want = rest(&mut b, t);
                        bad.extend(unlike_of(&looks_like(&a, t), &want).into_iter().take(3).map(|x| format!("{what}: covered: {x}")));
                        if let Some(l) = a.shown.iter().find(|l| l.moves()) {
                            bad.push(format!("{what}: {} moves under the cover", l.key));
                        }
                    }
                    if let Some(second) = second {
                        t += 0.05;
                        go_to(&a, t);
                        // (the first change is over there when the second one comes: under the cover it is so at once, and
                        // one that comes back then gets a new place)
                        go_to(&b, t + 20.0);
                        b.fresh = true;
                        b.present(std::ptr::null_mut());
                        second(&mut a);
                        second(&mut b);
                        a.present(std::ptr::null_mut());
                        b.present(std::ptr::null_mut());
                        let mut want = rest(&mut b, t);
                        let mut now = looks_like(&a, t);
                        // (new numbers alone are not handed over under a cover: they come when it is seen again)
                        if two == "another in the middle" {
                            [&mut want, &mut now].into_iter().for_each(|l| l.retain(|k, _| !k.starts_with("core ") && !k.starts_with("heart ") && !k.starts_with("say ") && !k.starts_with("dial ")));
                        }
                        bad.extend(unlike_of(&now, &want).into_iter().take(3).map(|x| format!("{what}: changed under the cover: {x}")));
                    }
                    // uncovered, covered and uncovered again, each a moment later
                    for (n, by) in [0.1, 0.05, 0.05].into_iter().enumerate() {
                        t += by;
                        go_to(&a, t);
                        hide(&mut a, n == 1);
                        let want = rest(&mut b, t);
                        for at in [t, t + 0.1] {
                            let want = if at == t { want.clone() } else { looks_like(&b, at + ALL_ROUND) };
                            if n != 1 {
                                bad.extend(unlike_of(&looks_like(&a, at), &want).into_iter().take(3).map(|x| format!("{what}: uncovered, look {n}: {x}")));
                            }
                        }
                    }
                }
            }
        }
        let n = bad.len();
        assert!(n == 0, "{n} differ: {:#?}", bad.iter().step_by((n / 40).max(1)).collect::<Vec<_>>());
    }
    #[test]
    fn under_a_cover_everything_is_as_it_will_be_quiet() {
        under_a_cover(choice::Tile::Quiet);
    }
    #[test]
    fn under_a_cover_everything_is_as_it_will_be_floor() {
        under_a_cover(choice::Tile::Floor);
    }
    #[test]
    fn under_a_cover_everything_is_as_it_will_be_blocks() {
        under_a_cover(choice::Tile::Blocks);
    }
    /// Text that goes, comes or moves: its old and its new place; the same boxes give none.
    #[test]
    fn a_page_differs_where_its_boxes_do() {
        let r = |x: f32| R::new(x, 0.0, 10.0, 10.0);
        let was = [(r(0.0), Some(1)), (r(20.0), Some(2)), (r(20.0), Some(2)), (r(40.0), None)];
        assert_eq!(changes(&was[..3], &was[..3]), []);
        assert_eq!(changes(&was, &was), [r(40.0), r(40.0)], "a drawing that does not say what it is drawn from");
        assert_eq!(changes(&was[..3], &[(r(0.0), Some(7)), (r(20.0), Some(2))]), [r(0.0), r(0.0), r(20.0)]);
    }
}
