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
mod pages;
pub mod procs;
pub mod render;
pub mod ui;

use crate::base::*;
use data::Data;
use std::cell::RefCell;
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
const MIN_W: f32 = 400.0;
const MIN_H: f32 = 360.0;

const WM_DO: u32 = WM_APP + 30;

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
    back: Option<Back>,
}
/// The bitmap the window is drawn in before it is shown (no flicker).
struct Back {
    dc: HDC,
    bmp: HBITMAP,
    was: HGDIOBJ,
    size: (i32, i32),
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
    fn new(w: i32, h: i32) -> Back {
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w.max(1), biHeight: -h.max(1), biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            Back { dc, bmp, was: SelectObject(dc, bmp), size: (w, h) }
        }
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
        App { g, hwnd: 0, dark, dpi: 96.0, size: (0, 0), w, view_h: WIN_H, scroll: 0.0, height: 0.0, page: 0, d: Data { ov, ..Default::default() }, l: Local { range: 1, ..Default::default() }, root: col(vec![]), now: Now::default(), tip: None, later: vec![], access: None, headless, explorer: if headless { || Err("no window, no restart".into()) } else { || paceline::explorer::restart(&root(), "button") }, back: None }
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
        let mut root = pages::page(self);
        self.height = root.lay(&self.g, 0.0, 0.0, self.w);
        self.root = root;
        if self.headless {
            return;
        }
        self.scroll_to(self.scroll);
        // the focused control is gone: the focus goes to nothing, never to another control
        if !self.now.focus.is_empty() && !self.stops().iter().any(|s| *s == self.now.focus) {
            self.now.focus.clear();
        }
        self.tell_reader();
        self.redraw();
    }
    fn tell_reader(&mut self) {
        let Some(mut a) = self.access.take() else { return };
        a.update(self);
        self.access = Some(a);
    }
    pub fn redraw(&self) {
        unsafe { InvalidateRect(self.hwnd as HWND, std::ptr::null(), 0) };
    }
    pub fn show_page(&mut self, i: usize) {
        if i != self.page {
            if self.page == LOG {
                acted::close(self);
            }
            (self.page, self.scroll) = (i, 0.0);
            self.l.explorer_ask = false;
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
    fn paint(&mut self, dc: HDC) {
        let (w, h) = self.size;
        if w <= 0 || h <= 0 {
            return;
        }
        if self.back.as_ref().is_none_or(|b| b.size != (w, h)) {
            self.back = Some(Back::new(w, h));
        }
        let back = self.back.as_ref().unwrap();
        if let Ok(c) = Canvas::on(&self.g, windows::Win32::Graphics::Gdi::HDC(back.dc), w, h, self.dpi, self.dark) {
            c.clear(C::Bg);
            c.origin(-self.scroll);
            self.root.paint(&c, R::new(0.0, self.scroll, self.w, self.view_h), &self.now);
            c.tips_now(R::new(0.0, self.scroll, self.w, self.view_h));
            c.origin(0.0);
            if let Some((t, since, (x, y))) = &self.tip {
                if since.elapsed() >= Duration::from_millis(500) {
                    let mut n = text(t.clone(), SM, C::T1).max(320.0).hug().pad(10.0, 6.0, 10.0, 7.0).bg(C::S1).line(C::Ctrl).rad(4.0);
                    let need = n.nat(&self.g).min(340.0);
                    let th = n.lay(&self.g, x.min(self.w - need - 8.0).max(4.0), y + 20.0, need);
                    if y + 20.0 + th > self.view_h {
                        n.shift(0.0, -th - 26.0);
                    }
                    n.paint(&c, R::new(0.0, 0.0, self.w, self.view_h), &Now::default());
                }
            }
            c.end();
        }
        unsafe { BitBlt(dc, 0, 0, w, h, back.dc, 0, 0, SRCCOPY) };
    }

    // ---------- scrolling ----------
    fn scroll_to(&mut self, y: f32) {
        self.scroll = y.clamp(0.0, (self.height - self.view_h).max(0.0)).round();
        let si = SCROLLINFO { cbSize: std::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_RANGE | SIF_PAGE | SIF_POS, nMin: 0, nMax: self.height.ceil() as i32 - 1, nPage: self.view_h.max(1.0) as u32, nPos: self.scroll as i32, nTrackPos: 0 };
        unsafe { windows_sys::Win32::UI::Controls::SetScrollInfo(self.hwnd as HWND, SB_VERT, &si, 1) };
        self.redraw();
    }

    // ---------- mouse and keyboard ----------
    fn at(&self, x: f32, y: f32) -> (String, String) {
        let (mut id, mut tip) = (String::new(), String::new());
        self.root.walk(&mut |n| {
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
        let y = y + self.scroll;
        if self.now.down == acted::BAR {
            return acted::drag(self, y);
        }
        let (id, tip) = self.at(x, y);
        let mut drawn = false;
        self.root.walk(&mut |n| {
            drawn |= n.hover && (n.r.has(x, y) || self.now.mouse.is_some_and(|(a, b)| n.r.has(a, b)));
            true
        });
        self.now.mouse = Some((x, y));
        if self.tip.as_ref().map(|t| t.0.as_str()).unwrap_or("") != tip {
            self.tip = (!tip.is_empty()).then(|| (tip, Instant::now(), (x, y - self.scroll)));
            unsafe { SetTimer(self.hwnd as HWND, 2, 520, None) };
            drawn = true;
        }
        if id != self.now.hover {
            self.now.hover = id;
            drawn = true;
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
        self.now.focus = id.to_string();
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
        self.redraw();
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
        unsafe {
            DwmSetWindowAttribute(self.hwnd as HWND, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, &v as *const _ as _, 4);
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
            let dc = BeginPaint(h, &mut ps);
            with(|a| a.paint(dc));
            EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return 1,
        WM_SIZE if wp != SIZE_MINIMIZED as usize => {
            with(|a| a.sized((lp & 0xffff) as i32, (lp >> 16 & 0xffff) as i32));
            data::shown(true);
        }
        WM_SIZE => data::shown(false),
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
                if a.dark != dark {
                    a.dark = dark;
                    a.frame();
                    a.build();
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
                (a.now.hover, a.now.mouse, a.tip) = (String::new(), None, None);
                a.redraw();
            });
        }
        WM_LBUTTONDOWN => {
            SetCapture(h);
            with(|a| {
                a.now.down = a.now.hover.clone();
                // a click takes the focus ring away; the text field keeps it, to be typed in
                a.now.focus = if a.now.down.starts_with("in-") { a.now.down.clone() } else { String::new() };
                a.tip = None;
                if a.now.down == acted::BAR {
                    acted::drag(a, xy().1 * 96.0 / a.dpi + a.scroll);
                }
                if a.input() {
                    a.cursor_at(xy().0 * 96.0 / a.dpi);
                }
                a.redraw();
            });
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
            with(|a| {
                let id = std::mem::take(&mut a.now.down);
                if !id.is_empty() && id == a.now.hover {
                    a.press(&id);
                }
                a.redraw();
            });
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
            if wp == 2 {
                KillTimer(h, 2);
            }
            with(|a| a.redraw());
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
    let b = Back::new(w, h);
    let c = Canvas::on(&a.g, windows::Win32::Graphics::Gdi::HDC(b.dc), w, h, dpi, a.dark).map_err(|e| e.to_string())?;
    c.clear(C::Bg);
    a.root.paint(&c, R::new(0.0, 0.0, a.w, a.height), &a.now);
    c.tips_now(R::new(0.0, 0.0, a.w, a.height));
    c.end();
    let mut px = vec![0u8; (w * h * 4) as usize];
    unsafe {
        GdiFlush();
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
        SelectObject(b.dc, b.was);
        GetDIBits(b.dc, b.bmp, 0, h as u32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS);
        SelectObject(b.dc, b.bmp);
    }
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
