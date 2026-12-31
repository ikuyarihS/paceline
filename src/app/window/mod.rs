//! The Paceline window: its own process, there while it is open. It shows what the web view (src/view.html) shows, in the
//! same words. Closing it ends the process; the tray program goes on (src/app/hub.rs). It reads by itself (the engine's
//! /api/status, the bus, the files on disk), so nothing is lost when it closes.
//!
//! One thread draws and takes the mouse and the keyboard; the reader thread (data.rs) hands it what it read; an action
//! (a button) runs on a thread of its own, and a window that is closed meanwhile only goes away once that is done.
mod access;
pub mod acted;
mod charts;
pub mod data;
pub mod fmt;
pub mod history;
pub mod orbit;
mod pages;
pub mod procs;
pub mod render;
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
/// The orbit's box on the page.
pub const STAGE: &str = "stage";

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
    /// run, the hour that is looked at with its record, and how the last change of a rule is taken back
    pub sheet: Option<usize>,
    pub sel: String,
    pub lit: Option<Vec<bool>>,
    pub hour: Option<usize>,
    pub past: Option<history::Past>,
    pub back: Option<pages::rules::Back>,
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
        App { g, hwnd: 0, dark, dpi: 96.0, size: (0, 0), w, view_h: SHOWN_H, scroll: 0.0, height: 0.0, page: 0, d: Data { ov, ..Default::default() }, l: Local { range: 1, ..Default::default() }, root: col(vec![]), now: Now::default(), tip: None, later: vec![], access: None, headless, explorer: if headless { || Err("no window, no restart".into()) } else { || paceline::explorer::restart(&root(), "button") }, back: None, front: None, dirty: Area::default(), stale: Area::default(), seen: Area::default(), hidden: false, scene: Default::default(), levels: Default::default(), moved: vec![], laid: vec![], looks: vec![], stepped: None, from: None, drawn: (0, 0), paceline: if headless { |_| crate::rules::Reply { err: "no window, no change".into(), ..Default::default() } } else { crate::rules::run } }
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
    /// The orbit takes what the page was built from.
    fn take_scene(&mut self) {
        let Some(r) = self.rect(STAGE) else { return };
        let due = {
            let mut s = self.scene.borrow_mut();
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
            if n.tag == "orb" {
                n.r = if n.id == orbit::DAY { s.r } else if n.id == orbit::HEART { s.heart() } else { s.place(&n.id[4..]).unwrap_or_default() };
            }
        });
    }
    fn tell_reader(&mut self) {
        let Some(mut a) = self.access.take() else { return };
        a.update(self);
        self.access = Some(a);
    }
    /// All of the window is drawn again.
    pub fn redraw(&mut self) {
        self.dirty = Area::of([0, 0, self.size.0, self.size.1]);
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
        if id == orbit::HEART || id == orbit::DAY {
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
        let movers = if on { s.movers(&self.g, self.dpi, self.dark, self.scroll, &self.now) } else { vec![] };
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
        let Some((t, since, (x, y))) = &self.tip else { return };
        if since.elapsed() < Duration::from_millis(500) {
            return;
        }
        let mut n = text(t.clone(), SM, C::T1).max(320.0).hug().pad(10.0, 6.0, 10.0, 7.0).bg(C::S1).line(C::Ctrl).rad(4.0);
        let need = n.nat(&self.g).min(340.0);
        let th = n.lay(&self.g, x.min(self.w - need - 8.0).max(4.0), y + 20.0, need);
        if y + 20.0 + th > self.view_h {
            n.shift(0.0, -th - 26.0);
        }
        n.paint(c, R::new(0.0, 0.0, self.w, self.view_h), &Now::default());
    }
    /// The orbit was changed by hand: what that needs is drawn.
    pub fn scene_moved(&mut self) {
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
        if !self.hidden {
            unsafe {
                let dc = GetDC(self.hwnd as HWND);
                self.show(dc);
                ReleaseDC(self.hwnd as HWND, dc);
            }
        }
        self.pace();
    }
    /// The next step of what moves.
    fn tick(&mut self) {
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
            let step = if self.filling() { Some(if self.scene.borrow().still { 1000 } else { 80 }) } else if self.on_orbit() && self.stage_seen() { self.scene.borrow().wait(self.dpi / 96.0).map(|s| (s * 1000.0) as u32) } else { None };
            let due = (!self.dirty.is_empty() || !self.stale.is_empty()).then_some(250);
            step.into_iter().chain(due).min()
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
            if !n.r.has(x, y) && n.r.h > 0.0 {
                return false;
            }
            if n.r.has(x, y) && (n.id != orbit::DAY || orbit::Scene::hour_at(n.r, x, y).is_some()) {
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
            // a program that is pointed at waits to be pressed
            self.scene.borrow_mut().hold = id.starts_with("orb-") && id != orbit::DAY && id != orbit::HEART;
        }
        if drawn {
            self.redraw();
        }
    }
    fn press(&mut self, id: &str) {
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
                if all {
                    a.redraw();
                }
                a.pace();
            });
        }
        WM_LBUTTONDOWN => {
            SetCapture(h);
            with(|a| {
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
        assert!(a.drawn.0 == 0 && a.drawn.1 > 0 && a.drawn.1 < 20 * 40_000, "{:?}", a.drawn);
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
        let r = a.rect("tile-3").unwrap();
        a.mouse(r.x + 5.0, r.y + 5.0);
        a.show(std::ptr::null_mut());
        assert!(a.now.hover == "tile-3" && a.drawn.0 > 0 && a.drawn.0 < 40_000, "{:?}", a.drawn);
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
