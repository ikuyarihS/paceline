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
pub mod data;
pub mod fmt;
pub mod glide;
pub mod history;
pub mod orbit;
mod pages;
pub mod procs;
pub mod render;
pub mod ring;
pub mod seen;
pub mod ui;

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
        App { g, hwnd: 0, dark, dpi: 96.0, size: (0, 0), w, view_h: SHOWN_H, scroll: 0.0, height: 0.0, page: 0, d: Data { ov, ..Default::default() }, l: Local { range: 1, ..Default::default() }, root: col(vec![]), now: Now::default(), tip: None, later: vec![], access: None, headless, explorer: if headless { || Err("no window, no restart".into()) } else { || paceline::explorer::restart(&root(), "button") }, back: None, front: None, dirty: Area::default(), stale: Area::default(), seen: Area::default(), hidden: false, scene: Default::default(), blocks: Default::default(), stage: None, make: if headless { |_| Err("no window".into()) } else { glide::dwm }, again: 0.0, made: f64::MIN, shown: vec![], orbs: 0, down: 0.0, live: false, tile_live: false, retile: false, laid_for: 0, fresh: true, nudge: false, planned: 0.0, saving: if headless { |_| None } else { glide::saving }, steps: None, film: false, tipped: Default::default(), swap: None, levels: Default::default(), moved: vec![], laid: vec![], looks: vec![], stepped: None, from: None, drawn: (0, 0), paceline: if headless { |_| crate::rules::Reply { err: "no window, no change".into(), ..Default::default() } } else { crate::rules::run } }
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
        let Some(r) = self.rect(STAGE) else { return };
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
        let on = self.on_orbit();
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
        let at = b.place(k)?;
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
        self.blocks.borrow_mut().at = t;
        if !self.film {
            return;
        }
        self.film = self.on_orbit() && self.blocks.borrow().runs(t);
        if self.scene.borrow().glides() {
            self.retile |= !self.film || self.marks_block();
        } else if self.on_orbit() {
            // (it is drawn in this very step: Windows is not asked for another one)
            self.tile_places().into_iter().for_each(|r| self.dirty.add(self.px(r.grown(1.0))));
        }
        if !self.film {
            self.point_again();
        }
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
            (self.live, self.tile_live, self.nudge, self.swap) = (false, false, false, None);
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
            ring::show(r);
            data::look_now(self.page);
        }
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
        let (go, tile) = (open && self.stage_seen(), open && (self.tile_seen() || words));
        let scene = self.scene.clone();
        let (a, b) = (scene.borrow().r, self.blocks.borrow().r);
        let at = number_of(([a.x, a.y, a.w, a.h, b.x, b.y, b.w, b.h, self.dpi].map(f32::to_bits), self.dark));
        let other = std::mem::replace(&mut self.laid_for, at) != at || self.shown.is_empty();
        let mut s = scene.borrow_mut();
        let t = s.now();
        let k = self.dpi / 96.0;
        s.k = k;
        let down = -(self.scroll * k).round();
        if !on {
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
            let blocks = if tile { self.fresh || self.retile || !self.tile_live } else { self.tile_live || other };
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
                s.plan(t, go);
                let mut l = s.layers(&self.g, self.dpi, self.dark, &self.now);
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
        let bg = if self.now.down == PROGRAMS { C::S3 } else if self.now.hover == PROGRAMS { C::S2 } else { C::S1 };
        let mut v = b.layers(self.dpi, self.dark, bg, t, go);
        let flat = |key: String, (pic, mid): (glide::Pic, (f32, f32))| glide::Layer { key, pic, mid, x: glide::Track::still(0.0), y: glide::Track::still(0.0), turn: glide::Track::still(0.0), size: glide::Track::still(1.0), a: glide::Track::still(1.0), cut: None };
        let (on, focus) = (self.l.block.clone(), self.on_blocks());
        if b.r.w > 0.0 && (on.is_some() || focus.is_some()) {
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
        self.flush();
    }
    /// The rooms of the Details page are on their way to the last reading.
    fn filling(&self) -> bool {
        self.page == DETAILS && *self.levels.borrow() != self.d.cores
    }
    fn stage_seen(&self) -> bool {
        self.seen.meets(&self.px(self.scene.borrow().r))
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
            let due = (!self.dirty.is_empty() || !self.stale.is_empty()).then_some(250);
            step.into_iter().chain(film).chain(due).min()
        };
        unsafe {
            match ms {
                Some(ms) => drop(SetTimer(self.hwnd as HWND, STEP, ms.max(15), None)),
                None => drop(KillTimer(self.hwnd as HWND, STEP)),
            }
        }
    }

    // ---------- scrolling ----------
    fn scroll_to(&mut self, y: f32) {
        let was = self.scroll;
        self.scroll = y.clamp(0.0, (self.height - self.view_h).max(0.0)).round();
        let si = SCROLLINFO { cbSize: std::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_POS, nMin: 0, nMax: self.height.ceil() as i32 - 1, nPage: self.view_h.max(1.0) as u32, nPos: self.scroll as i32, nTrackPos: 0 };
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
        ring::show(a.l.ring);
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

#[cfg(test)]
mod tests {
    use super::*;
    const W: i32 = 1040;
    const H: i32 = 821;
    /// The window's own drawing without a window: the orbit's fixture, nothing seen yet.
    fn window() -> App {
        let mut a = render::orbit_app(W as f32);
        (a.dpi, a.size) = (96.0, (W, H));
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
                    let n = if stand { far(from) } else { [from - 0.034, from - 0.017, from, to].map(far).into_iter().min().unwrap() };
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
                    let (alone, a) = (make(false), make(true));
                    assert!(a.scene.borrow().glides() && !alone.scene.borrow().glides());
                    let (w, h) = a.size;
                    let (x, y) = (alone.front.as_ref().unwrap().pixels(), composed(&a, 107.0, w, h));
                    let off = (0..(w * h) as usize).filter(|i| (0..3).any(|c| x[i * 4 + c].abs_diff(y[i * 4 + c]) > 40)).count();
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
        let mut a = gliding(20.0);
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
            let mut a = gliding(20.0);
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
            let fade = rate(&a, 103.02, 0.3, false);
            assert!((30.0..=62.0).contains(&film) && (30.0..=62.0).contains(&fade), "{hz}: {film} and {fade} steps a second");
        }
    }
    /// A second change in the middle of the first one, and a third: the tile goes on from what is seen, and ends at the last.
    #[test]
    fn a_change_of_the_tile_in_the_middle_of_another_is_no_jump() {
        let mut a = gliding(20.0);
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
