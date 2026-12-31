//! What of the window can be seen. Windows draws every window into a picture of its own and never says which part of it is
//! covered, so it is worked out here: the window's place, less every window that lies over it. Nothing is drawn that cannot
//! be seen; what is due there stays due and is drawn once it shows again (src/app/window/mod.rs `flush`).
//!
//! In doubt a window over this one counts as see-through: drawing too much costs a little, drawing too little leaves an old
//! picture on the screen.
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::StationsAndDesktops::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// A box in pixels: left, top, right, bottom.
pub type Px = [i32; 4];
fn both(a: &Px, b: &Px) -> Option<Px> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}

/// A part of the window: boxes that never lie on each other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Area(Vec<Px>);
impl Area {
    pub fn of(r: Px) -> Area {
        Area(if r[0] < r[2] && r[1] < r[3] { vec![r] } else { vec![] })
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn boxes(&self) -> &[Px] {
        &self.0
    }
    /// How many pixels it has.
    pub fn size(&self) -> i64 {
        self.0.iter().map(|r| (r[2] - r[0]) as i64 * (r[3] - r[1]) as i64).sum()
    }
    /// The box around all of it.
    pub fn around(&self) -> Option<Px> {
        self.0.iter().copied().reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    }
    pub fn take_out(&mut self, r: &Px) {
        let mut v = Vec::with_capacity(self.0.len());
        for a in &self.0 {
            match both(a, r) {
                None => v.push(*a),
                Some(c) => v.extend([[a[0], a[1], a[2], c[1]], [a[0], c[3], a[2], a[3]], [a[0], c[1], c[0], c[3]], [c[2], c[1], a[2], c[3]]].into_iter().filter(|x| x[0] < x[2] && x[1] < x[3])),
            }
        }
        self.0 = v;
    }
    pub fn add(&mut self, r: Px) {
        if r[0] >= r[2] || r[1] >= r[3] {
            return;
        }
        self.take_out(&r);
        self.0.push(r);
        // many small ones cost more to go through than the box around them
        if self.0.len() > 48 {
            self.0 = self.around().into_iter().collect();
        }
    }
    pub fn add_all(&mut self, o: &Area) {
        o.0.iter().for_each(|r| self.add(*r));
    }
    pub fn without(&self, o: &Area) -> Area {
        let mut a = self.clone();
        o.0.iter().for_each(|r| a.take_out(r));
        a
    }
    pub fn shared(&self, o: &Area) -> Area {
        Area(self.0.iter().flat_map(|a| o.0.iter().filter_map(move |b| both(a, b))).collect())
    }
    pub fn meets(&self, r: &Px) -> bool {
        self.0.iter().any(|a| both(a, r).is_some())
    }
}

/// A window over this one, in the same pixels; `round`: how far its round corners let this one through.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cover {
    pub r: Px,
    pub round: i32,
}
/// What is left of `mine` under `above`.
pub fn left_of(mine: Px, above: &[Cover]) -> Area {
    let mut a = Area::of(mine);
    for c in above {
        let ([l, t, r, b], k) = (c.r, c.round);
        a.take_out(&[l + k, t, r - k, b]);
        if k > 0 {
            a.take_out(&[l, t + k, r, b - k]);
        }
        if a.is_empty() {
            break;
        }
    }
    a
}

/// The screen is off, the PC is locked: told by Windows' own messages.
pub static SCREEN_OFF: AtomicBool = AtomicBool::new(false);
pub static LOCKED: AtomicBool = AtomicBool::new(false);

/// The part of the window's inside that can be seen now, in its own pixels.
pub fn now(h: isize, size: (i32, i32)) -> Area {
    let h = h as HWND;
    // a probe measures what a window on the screen costs, on a desktop nobody sees and while the PC is locked
    if crate::base::is_test() && std::env::var("PACELINE_SEEN").as_deref() == Ok("1") {
        return if unsafe { IsWindowVisible(h) != 0 && IsIconic(h) == 0 } { Area::of([0, 0, size.0, size.1]) } else { Area::default() };
    }
    if SCREEN_OFF.load(SeqCst) || LOCKED.load(SeqCst) || cloaked(h) || !here() {
        return Area::default();
    }
    unsafe {
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
            return Area::default();
        }
        let mut o = POINT { x: 0, y: 0 };
        ClientToScreen(h, &mut o);
        // the screens as one box: what hangs over their edge is not seen
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let screens = [x, y, x + GetSystemMetrics(SM_CXVIRTUALSCREEN), y + GetSystemMetrics(SM_CYVIRTUALSCREEN)];
        let Some(mine) = both(&[o.x, o.y, o.x + size.0, o.y + size.1], &screens) else { return Area::default() };
        let mut above = Vec::new();
        let mut w = GetWindow(h, GW_HWNDPREV);
        // (the order can change while it is walked: never for ever)
        for _ in 0..2000 {
            if w.is_null() {
                break;
            }
            above.extend(cover(w, &mine));
            w = GetWindow(w, GW_HWNDPREV);
        }
        let mut a = left_of(mine, &above);
        a.0.iter_mut().for_each(|r| *r = [r[0] - o.x, r[1] - o.y, r[2] - o.x, r[3] - o.y]);
        a
    }
}
/// On another desktop of Task View, or hidden by Windows itself.
fn cloaked(h: HWND) -> bool {
    let mut v = 0u32;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut v as *mut u32 as _, 4) == 0 && v != 0 }
}
/// The desktop this window is on is the one on the screen: not the one Windows asks for a password on, nor a probe's own.
fn here() -> bool {
    fn name(d: HDESK) -> Option<String> {
        let (mut b, mut n) = ([0u16; 128], 0);
        (unsafe { GetUserObjectInformationW(d as HANDLE, UOI_NAME, b.as_mut_ptr() as _, 256, &mut n) } != 0).then(|| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]))
    }
    unsafe {
        let d = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if d.is_null() {
            return false;
        }
        let on = name(d);
        CloseDesktop(d);
        on.is_some() && on == name(GetThreadDesktop(windows_sys::Win32::System::Threading::GetCurrentThreadId()))
    }
}
/// Whether a window with these styles hides what is under it. A browser and every app built like one draws without Windows'
/// own bitmap, and so does an overlay that lets everything through: it counts when it has a title bar's frame as an app's
/// window has, or when it fills its screen (`screen`: a video, a page in full screen) and is no overlay that stays on top.
fn solid(style: u32, ex: u32, screen: bool) -> bool {
    let overlay = ex & (WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0;
    ex & WS_EX_TRANSPARENT == 0 && (ex & WS_EX_NOREDIRECTIONBITMAP == 0 || style & WS_CAPTION == WS_CAPTION || screen && !overlay)
}
/// A window over this one, when it hides what is under it.
unsafe fn cover(w: HWND, mine: &Px) -> Option<Cover> {
    if IsWindowVisible(w) == 0 || IsIconic(w) != 0 {
        return None;
    }
    let mut r: RECT = std::mem::zeroed();
    if GetWindowRect(w, &mut r) == 0 || both(&[r.left, r.top, r.right, r.bottom], mine).is_none() {
        return None;
    }
    let (style, ex) = (GetWindowLongPtrW(w, GWL_STYLE) as u32, GetWindowLongPtrW(w, GWL_EXSTYLE) as u32);
    let mut m: MONITORINFO = std::mem::zeroed();
    m.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let screen = GetMonitorInfoW(MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST), &mut m) != 0 && r.left <= m.rcMonitor.left && r.top <= m.rcMonitor.top && r.right >= m.rcMonitor.right && r.bottom >= m.rcMonitor.bottom;
    if !solid(style, ex, screen) || cloaked(w) {
        return None;
    }
    if ex & WS_EX_LAYERED != 0 {
        let (mut key, mut alpha, mut how) = (0u32, 0u8, 0u32);
        // (0: it draws its own see-through picture)
        if GetLayeredWindowAttributes(w, &mut key, &mut alpha, &mut how) == 0 || how & LWA_COLORKEY != 0 || how & LWA_ALPHA != 0 && alpha < 255 {
            return None;
        }
    }
    // without the shadow around it
    if DwmGetWindowAttribute(w, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut RECT as _, std::mem::size_of::<RECT>() as u32) != 0 {
        GetWindowRect(w, &mut r);
    }
    let own = CreateRectRgn(0, 0, 0, 0);
    let shape = GetWindowRgn(w, own);
    DeleteObject(own);
    // (no shape of its own: the whole box. Any other shape: see-through, to be safe)
    if shape != RGN_ERROR {
        return None;
    }
    let round = if screen || IsZoomed(w) != 0 { 0 } else { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(w) as i32 * 9 / 96 };
    Some(Cover { r: [r.left, r.top, r.right, r.bottom], round })
}

#[cfg(test)]
mod tests {
    use super::*;
    const MINE: Px = [100, 100, 1100, 900];
    fn over(r: Px) -> Cover {
        Cover { r, round: 0 }
    }
    #[test]
    fn covered_half_whole_and_uncovered_again() {
        let all = Area::of(MINE);
        assert_eq!(left_of(MINE, &[]), all);
        // Explorer over the right half
        let half = left_of(MINE, &[over([600, 0, 2000, 2000])]);
        assert_eq!(half.boxes(), [[100, 100, 600, 900]]);
        // two that cover it together, and one that covers it alone
        assert!(left_of(MINE, &[over([600, 0, 2000, 2000]), over([0, 0, 600, 2000])]).is_empty());
        assert!(left_of(MINE, &[over(MINE)]).is_empty());
        // beside it, or only at its edge: nothing is gone
        assert_eq!(left_of(MINE, &[over([1100, 100, 1500, 900]), over([0, 0, 2000, 100])]), all);
        assert_eq!(left_of(MINE, &[]).size(), 800_000);
    }
    #[test]
    fn a_window_in_the_middle_leaves_a_frame_and_boxes_never_overlap() {
        let a = left_of(MINE, &[over([300, 300, 500, 500]), over([400, 400, 700, 600])]);
        assert_eq!(a.size(), 800_000 - 200 * 200 - 300 * 200 + 100 * 100);
        for (i, x) in a.boxes().iter().enumerate() {
            assert!(a.boxes().iter().skip(i + 1).all(|y| both(x, y).is_none()), "{a:?}");
        }
        assert!(!a.meets(&[410, 410, 420, 420]) && a.meets(&[290, 290, 310, 310]));
    }
    /// (style, extended style) as Windows gives them on a PC: a browser-type window hides what is under it, an overlay does not.
    #[test]
    fn a_browser_covers_and_an_overlay_does_not() {
        for (style, ex) in [(0x14c70000, 0x280100), (0x14c70000, 0x200100), (0x14cf0000, 0x100)] {
            assert!(solid(style, ex, false), "{ex:x}");
        }
        assert!(solid(0x16000000, 0x200000, true), "a page in full screen");
        assert!(!solid(0x16000000, 0x200000, false), "a see-through picture of its own on the desktop");
        for ex in [0x08200080, 0x00200008, 0x00280028] {
            assert!(!solid(0x94000000, ex, true), "{ex:x}");
        }
    }
    #[test]
    fn round_corners_let_this_window_through() {
        let a = left_of(MINE, &[Cover { r: MINE, round: 8 }]);
        assert_eq!(a.size(), 4 * 64);
        assert!(a.meets(&[100, 100, 101, 101]) && !a.meets(&[108, 100, 1092, 900]));
    }
    #[test]
    fn what_is_due_under_a_cover_stays_due() {
        let (all, seen) = (Area::of([0, 0, 100, 100]), Area::of([0, 0, 50, 100]));
        let mut due = all.clone();
        let done = due.shared(&seen);
        due = due.without(&done);
        assert_eq!((done.size(), due.boxes().to_vec()), (5000, vec![[50, 0, 100, 100]]));
        due.add([40, 0, 60, 10]);
        assert_eq!(due.size(), 5000 + 100);
        assert_eq!(due.shared(&all).without(&due).size(), 0);
        // very many small ones become the box around them
        for i in 0..100 {
            due.add([i * 10, 200, i * 10 + 4, 204]);
        }
        assert!(due.boxes().len() <= 48 && due.meets(&[993, 203, 994, 204]));
    }
}
