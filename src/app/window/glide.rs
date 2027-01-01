//! How the Overview moves: ready-made pictures, and for each of them its way over the next seconds as smooth curves. Windows'
//! own compositor (DirectComposition) takes both and moves the pictures by itself, once per refresh of the screen and
//! finer than a pixel, while this program sleeps until the next reading.
//!
//! The curves are worked out in orbit.rs (`Scene::plan`, `Scene::layers`). Here is what they are made of, and the hand-over
//! (`Dwm`). Without a compositor or a graphics card (remote desktop, basic display driver) there is no `Stage`: the window
//! draws the moving parts itself, as it does for Windows' "less motion" (src/app/window/mod.rs `ready`).
use super::ui::Gfx;
use super::Back;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use windows::core::{Interface, GUID, HRESULT};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX};
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIFactory1};

/// The ways are worked out this often a second; between two of these places runs a curve.
pub const TICK: f64 = 1.0 / 60.0;

/// The clock Windows' compositor goes by, in seconds.
pub fn clock() -> f64 {
    use windows_sys::Win32::System::Performance::QueryPerformanceCounter;
    let mut t = 0i64;
    unsafe { QueryPerformanceCounter(&mut t) };
    t as f64 / rate()
}
fn rate() -> f64 {
    static F: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *F.get_or_init(|| {
        let mut f = 0i64;
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut f) };
        f.max(1) as f64
    })
}

/// A value on its way to `to`: it starts and ends softly and never swings past it, from any speed it has. `near`: there.
pub fn spring(v: &mut f32, speed: &mut f32, to: f32, w: f32, dt: f32, near: f32) {
    let x = *v - to;
    if x.abs() < near && speed.abs() < near * w {
        (*v, *speed) = (to, 0.0);
        return;
    }
    let (q, e) = ((*speed + w * x) * dt, (-w * dt).exp());
    (*v, *speed) = (to + (x + q) * e, (*speed - w * q) * e);
}

// ---------- a way ----------

/// From `at` seconds after the start on: c0 + c1 t + c2 t2 + c3 t3, t from there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub at: f64,
    pub c: [f32; 4],
}
/// One value over time. After its end it stands still at `last`.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// its start (`clock`) and how long it goes
    pub from: f64,
    pub secs: f64,
    pub pieces: Vec<Piece>,
    pub last: f32,
}
impl Track {
    pub fn still(v: f32) -> Track {
        Track { from: 0.0, secs: 0.0, pieces: vec![], last: v }
    }
    pub fn moves(&self) -> bool {
        !self.pieces.is_empty()
    }
    /// The value at a time: what the compositor shows then.
    pub fn at(&self, t: f64) -> f32 {
        let t = (t - self.from).max(0.0);
        if t >= self.secs {
            return self.last;
        }
        let i = self.pieces.partition_point(|p| p.at <= t).saturating_sub(1);
        let (p, t) = (&self.pieces[i], (t - self.pieces[i].at) as f32);
        p.c[0] + t * (p.c[1] + t * (p.c[2] + t * p.c[3]))
    }
    /// The way through the places `v`, a TICK apart: as few curves as stay within `near` of all of them.
    pub fn fit(from: f64, v: &[f32], near: f32) -> Track {
        Track::fit_by(from, TICK, v, near)
    }
    /// The same for places that are `tick` seconds apart.
    pub fn fit_by(from: f64, tick: f64, v: &[f32], near: f32) -> Track {
        let last = v.last().copied().unwrap_or(0.0);
        if v.iter().all(|x| (x - last).abs() < 1e-4) {
            return Track::still(last);
        }
        let end = v.len() - 1;
        let slope = |i: usize| {
            let (a, b) = (i.saturating_sub(1), (i + 1).min(end));
            (v[b] as f64 - v[a] as f64) / ((b - a) as f64 * tick)
        };
        let curve = |i: usize, j: usize| {
            let (t, d, a, b) = ((j - i) as f64 * tick, v[j] as f64 - v[i] as f64, slope(i), slope(j));
            [v[i] as f64, a, (3.0 * d / t - 2.0 * a - b) / t, (a + b - 2.0 * d / t) / (t * t)]
        };
        let fits = |c: &[f64; 4], i: usize, j: usize| {
            (i + 1..j).step_by(if j - i > 96 { 4 } else { 1 }).all(|m| {
                let t = (m - i) as f64 * tick;
                (c[0] + t * (c[1] + t * (c[2] + t * c[3])) - v[m] as f64).abs() <= near as f64
            })
        };
        let (mut i, mut pieces) = (0, Vec::new());
        while i < end {
            let mut n = end - i;
            let mut c = curve(i, i + n);
            while n > 1 && !fits(&c, i, i + n) {
                n = (n / 2).max(1);
                c = curve(i, i + n);
            }
            pieces.push(Piece { at: i as f64 * tick, c: c.map(|x| x as f32) });
            i += n;
        }
        Track { from, secs: end as f64 * tick, pieces, last }
    }
    /// The same way in even steps: it stands between them.
    pub fn stepped(&self, s: &Steps) -> Track {
        if !self.moves() {
            return self.clone();
        }
        let mut pieces = vec![Piece { at: 0.0, c: [self.at(self.from), 0.0, 0.0, 0.0] }];
        let mut k = ((self.from - s.mark) / s.every).floor() + 1.0;
        loop {
            let t = s.mark + k * s.every;
            if t - self.from >= self.secs {
                break;
            }
            let v = self.at(t);
            if v != pieces[pieces.len() - 1].c[0] {
                pieces.push(Piece { at: t - self.from, c: [v, 0.0, 0.0, 0.0] });
            }
            k += 1.0;
        }
        Track { pieces, ..self.clone() }
    }
}

// ---------- the screen's beat ----------

/// Even steps: one of them is at `mark`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    pub mark: f64,
    pub every: f64,
}
impl Steps {
    /// At most 60 steps a second on a screen with `hz` refreshes a second, one of them at `beat`: every one, or every second,
    /// third or fourth of them, so all are the same time apart. The steps go on from `was`.
    pub fn of(hz: f64, beat: f64, was: Option<Steps>) -> Steps {
        let n = (hz / 61.0).ceil().max(1.0);
        let s = Steps { mark: beat - 0.5 / hz, every: n / hz };
        let Some(o) = was.filter(|o| (o.every / s.every - 1.0).abs() < 0.02) else { return s };
        let off = |m: f64| {
            let x = (m - o.mark) / o.every;
            (x - x.round()).abs()
        };
        let mark = (0..n as i64).map(|j| s.mark + j as f64 / hz).min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or(s.mark);
        Steps { mark, ..s }
    }
}
/// On battery at most 60 steps a second; on mains the compositor makes one at every refresh.
pub fn saving(was: Option<Steps>) -> Option<Steps> {
    use windows_sys::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    unsafe {
        let mut p: SYSTEM_POWER_STATUS = std::mem::zeroed();
        if GetSystemPowerStatus(&mut p) == 0 || p.ACLineStatus != 0 {
            return None;
        }
        let mut t: DWM_TIMING_INFO = std::mem::zeroed();
        t.cbSize = std::mem::size_of::<DWM_TIMING_INFO>() as u32;
        let ok = DwmGetCompositionTimingInfo(std::ptr::null_mut(), &mut t) == 0;
        let (one, beat) = (t.qpcRefreshPeriod as f64 / rate(), t.qpcVBlank as f64 / rate());
        Some(if ok && one > 0.001 && one < 0.1 { Steps::of(1.0 / one, beat, was) } else { Steps::of(60.0, clock(), was) })
    }
}

// ---------- the pictures and their ways ----------

/// A picture: another number is another picture. It is drawn when the compositor has not got it yet.
#[derive(Clone)]
pub struct Pic {
    pub of: u64,
    pub make: Rc<dyn Fn(&Gfx) -> Back>,
}
/// Only what lies before the line that turns about (x, y) is seen (degrees from the top, clockwise): how full a core is.
#[derive(Clone, PartialEq)]
pub struct Cut {
    pub x: f32,
    pub y: f32,
    pub turn: Track,
}
/// One picture on its way, in pixels of the page.
#[derive(Clone)]
pub struct Layer {
    /// the same as long as it is the same thing with the same picture
    pub key: String,
    pub pic: Pic,
    /// the point of the picture that lies at (x, y); it turns (degrees) and grows about it
    pub mid: (f32, f32),
    pub x: Track,
    pub y: Track,
    pub turn: Track,
    pub size: Track,
    pub a: Track,
    pub cut: Option<Cut>,
    /// only what lies in this box is seen (left, top, right, bottom); not together with `cut`
    pub clip: Option<[f32; 4]>,
}
impl Layer {
    fn same(&self, o: &Layer) -> bool {
        self.mid == o.mid && self.x == o.x && self.y == o.y && self.turn == o.turn && self.size == o.size && self.a == o.a && self.cut == o.cut && self.clip == o.clip
    }
    /// The same in even steps.
    pub fn stepped(mut self, s: &Steps) -> Layer {
        for t in [&mut self.x, &mut self.y, &mut self.turn, &mut self.size, &mut self.a].into_iter().chain(self.cut.as_mut().map(|c| &mut c.turn)) {
            *t = t.stepped(s);
        }
        self
    }
    /// The same where it is at a time, standing still.
    pub fn held(&self, t: f64) -> Layer {
        let s = |x: &Track| Track::still(x.at(t));
        Layer { key: format!("was {}", self.key), x: s(&self.x), y: s(&self.y), turn: s(&self.turn), size: s(&self.size), a: s(&self.a), cut: self.cut.as_ref().map(|c| Cut { turn: s(&c.turn), ..c.clone() }), ..self.clone() }
    }
    #[cfg(test)]
    pub fn moves(&self) -> bool {
        [&self.x, &self.y, &self.turn, &self.size, &self.a].iter().any(|t| t.moves()) || self.cut.as_ref().is_some_and(|c| c.turn.moves())
    }
}

/// How long one whole picture fades into another one, seconds.
pub const SWAP: f64 = 0.4;
/// The new layers come in over the old ones, from the time `from` on. (The lowest of the new ones is seen through nowhere: it
/// covers the old ones as it comes.)
pub fn over(old: &[Layer], new: Vec<Layer>, from: f64) -> Vec<Layer> {
    let n = (SWAP / TICK) as usize + 2;
    let by = |f: &dyn Fn(f64, f32) -> f32, secs: f64, a: &Track, near: f32| {
        let n = n.max((secs / TICK) as usize + 1);
        Track::fit(from, &(0..n).map(|i| (from + i as f64 * TICK, i)).map(|(t, _)| f(a.at(t) as f64, ((t - from) / SWAP).clamp(0.0, 1.0) as f32)).collect::<Vec<_>>(), near)
    };
    let mut v: Vec<Layer> = old.iter().filter(|l| l.a.last > 0.0).map(|l| Layer { a: by(&|a, k| if k < 1.0 { a as f32 } else { 0.0 }, 0.0, &l.a, 0.01), ..l.clone() }).collect();
    v.extend(new.into_iter().map(|l| Layer { a: by(&|a, k| a as f32 * k * k * (3.0 - 2.0 * k), l.a.from + l.a.secs - from, &l.a, 0.004), ..l }));
    v
}

/// The old layers go, from the time `from` on, moved down by `down` pixels.
pub fn fading(old: &[Layer], from: f64, down: f32) -> Vec<Layer> {
    let n = (SWAP / TICK) as usize + 2;
    old.iter().map(|l| {
        let k = |i: usize| (i as f64 * TICK / SWAP).min(1.0) as f32;
        Layer { a: Track::fit(from, &(0..n).map(|i| l.a.last * (1.0 - k(i) * k(i) * (3.0 - 2.0 * k(i)))).collect::<Vec<_>>(), 0.004), y: Track::still(l.y.last + down), clip: l.clip.map(|c| [c[0], c[1] + down, c[2], c[3] + down]), ..l.clone() }
    }).collect()
}

/// Who shows the layers over the page.
pub trait Stage {
    /// From the back to the front; the page is moved down by `down` pixels. An error: it is lost, and another one must be made.
    fn show(&mut self, g: &Gfx, l: &[Layer], down: f32) -> Result<(), String>;
    /// It still works.
    fn alive(&self) -> bool;
}

// ---------- Windows' compositor ----------

/// A picture in the compositor's tree. One that is cut lies in a frame of its own.
struct Visual {
    v: IDCompositionVisual,
    frame: Option<IDCompositionVisual>,
    fade: Option<IDCompositionEffectGroup>,
    is: Option<Layer>,
}
pub struct Dwm {
    // (the device that brings the pictures over: the processor's own. No graphics driver is loaded for it, and none can be lost
    // with it)
    d3: ID3D11Device,
    copy: ID3D11DeviceContext,
    dc: IDCompositionDevice,
    target: IDCompositionTarget,
    root: IDCompositionVisual,
    pics: HashMap<u64, IDCompositionSurface>,
    vis: HashMap<String, Visual>,
    order: Vec<String>,
    down: f32,
}

type MakeD3 = unsafe extern "system" fn(*mut c_void, i32, *mut c_void, u32, *const i32, u32, u32, *mut *mut c_void, *mut i32, *mut *mut c_void) -> HRESULT;
type MakeDc = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
/// A function of a system file that is only loaded for it: the tray program never needs it.
unsafe fn load(dll: &str, name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
    let h = LoadLibraryExW(crate::base::ids(dll).as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    if h.is_null() { None } else { GetProcAddress(h, name.as_ptr()) }
}
/// The window is shown over a remote connection: each step would go through the line.
fn remote() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
    unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

/// The compositor for a window, or why there is none.
pub fn dwm(h: isize) -> Result<Box<dyn Stage>, String> {
    if remote() {
        return Err("a remote desktop".into());
    }
    let why = |e: windows::core::Error| e.to_string();
    unsafe {
        let d3: MakeD3 = std::mem::transmute(load("d3d11.dll", b"D3D11CreateDevice\0").ok_or("no d3d11.dll")?);
        let dc: MakeDc = std::mem::transmute(load("dcomp.dll", b"DCompositionCreateDevice\0").ok_or("no dcomp.dll")?);
        let (mut a, mut b) = (std::ptr::null_mut(), std::ptr::null_mut());
        // D3D_DRIVER_TYPE_WARP, for one thread, with the colour order of the pictures; version 7
        d3(std::ptr::null_mut(), 5, std::ptr::null_mut(), 0x21, std::ptr::null(), 0, 7, &mut a, std::ptr::null_mut(), &mut b).ok().map_err(why)?;
        if a.is_null() || b.is_null() {
            return Err("no drawing device".into());
        }
        let (d3, copy) = (ID3D11Device::from_raw(a), ID3D11DeviceContext::from_raw(b));
        let dx: IDXGIDevice = d3.cast().map_err(why)?;
        let all: IDXGIFactory1 = dx.GetAdapter().and_then(|a| a.GetParent()).map_err(why)?;
        // a card of its own: not only Windows' stand-in for one (bit 2 of the flags: software)
        if !(0..16).map_while(|i| all.EnumAdapters1(i).ok()).any(|a| a.GetDesc1().is_ok_and(|d| d.Flags & 2 == 0)) {
            return Err("no graphics card".into());
        }
        let mut c = std::ptr::null_mut();
        dc(dx.as_raw(), &IDCompositionDevice::IID, &mut c).ok().map_err(why)?;
        if c.is_null() {
            return Err("no compositor".into());
        }
        let dc = IDCompositionDevice::from_raw(c);
        let make = || -> windows::core::Result<Dwm> {
            let target = dc.CreateTargetForHwnd(HWND(h as _), false)?;
            let root = dc.CreateVisual()?;
            root.SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)?;
            root.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
            target.SetRoot(&root)?;
            Ok(Dwm { d3: d3.clone(), copy: copy.clone(), dc: dc.clone(), target, root, pics: HashMap::new(), vis: HashMap::new(), order: vec![], down: 0.0 })
        };
        Ok(Box::new(make().map_err(why)?))
    }
}
impl Drop for Dwm {
    fn drop(&mut self) {
        // what it showed goes with it: the window draws it itself from here on
        // (and every picture is let go by hand: the compositor keeps those that still hang in its tree)
        unsafe {
            for (_, x) in self.vis.drain() {
                let _ = x.v.SetContent(None);
                let _ = x.frame.map(|f| f.RemoveAllVisuals());
            }
            let _ = self.root.RemoveAllVisuals();
            let _ = self.target.SetRoot(None);
            self.pics.clear();
            let _ = self.dc.Commit();
            self.copy.ClearState();
            self.copy.Flush();
        }
    }
}
impl Dwm {
    fn way(&self, t: &Track) -> windows::core::Result<IDCompositionAnimation> {
        unsafe {
            let a = self.dc.CreateAnimation()?;
            a.SetAbsoluteBeginTime((t.from * rate()).round() as i64)?;
            for p in &t.pieces {
                a.AddCubic(p.at, p.c[0], p.c[1], p.c[2], p.c[3])?;
            }
            a.End(t.secs, t.last)?;
            Ok(a)
        }
    }
    fn picture(&mut self, g: &Gfx, p: &Pic) -> windows::core::Result<IDCompositionSurface> {
        if let Some(s) = self.pics.get(&p.of) {
            return Ok(s.clone());
        }
        let b = (p.make)(g);
        let (w, h) = (b.size.0.max(1) as u32, b.size.1.max(1) as u32);
        let px = b.pixels();
        unsafe {
            let s = self.dc.CreateSurface(w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_ALPHA_MODE_PREMULTIPLIED)?;
            let mut o = POINT::default();
            let t: ID3D11Texture2D = s.BeginDraw(None, &mut o)?;
            let to = D3D11_BOX { left: o.x as u32, top: o.y as u32, front: 0, right: o.x as u32 + w, bottom: o.y as u32 + h, back: 1 };
            self.copy.UpdateSubresource(&t, 0, Some(&to), px.as_ptr() as _, w * 4, 0);
            s.EndDraw()?;
            self.pics.insert(p.of, s.clone());
            Ok(s)
        }
    }
    /// Hands over what is new of one layer.
    fn set(&self, x: &mut Visual, l: &Layer) -> windows::core::Result<()> {
        let was = x.is.as_ref();
        if was.is_some_and(|w| w.same(l)) {
            return Ok(());
        }
        let set = |t: &Track, by: f32, moving: &dyn Fn(&IDCompositionAnimation) -> windows::core::Result<()>, still: &dyn Fn(f32) -> windows::core::Result<()>| {
            if !t.moves() {
                return still(t.last + by);
            }
            let mut t = t.clone();
            t.last += by;
            t.pieces.iter_mut().for_each(|p| p.c[0] += by);
            moving(&self.way(&t)?)
        };
        unsafe {
            let (ox, oy) = l.cut.as_ref().map_or((0.0, 0.0), |c| (c.x, c.y));
            set(&l.x, -l.mid.0 - ox, &|a| x.v.SetOffsetX(a), &|v| x.v.SetOffsetX2(v))?;
            set(&l.y, -l.mid.1 - oy, &|a| x.v.SetOffsetY(a), &|v| x.v.SetOffsetY2(v))?;
            if let (Some(f), None, Some(c)) = (&x.frame, &l.cut, &l.clip) {
                f.SetClip2(&D2D_RECT_F { left: c[0], top: c[1], right: c[2], bottom: c[3] })?;
            }
            if let (Some(f), Some(c)) = (&x.frame, &l.cut) {
                // the frame turns with the line, what is in it stands still
                f.SetOffsetX2(c.x)?;
                f.SetOffsetY2(c.y)?;
                let r = self.dc.CreateRotateTransform()?;
                set(&c.turn, 0.0, &|a| r.SetAngle(a), &|v| r.SetAngle2(v))?;
                f.SetTransform(&r)?;
                f.SetClip2(&D2D_RECT_F { left: -4000.0, top: -4000.0, right: 0.0, bottom: 4000.0 })?;
                let mut back = c.turn.clone();
                back.last = -back.last;
                back.pieces.iter_mut().for_each(|p| p.c = p.c.map(|v| -v));
                let r = self.dc.CreateRotateTransform()?;
                // (about the frame's own point, seen from the picture's corner; what is cut stands still)
                r.SetCenterX2(c.x - l.x.last + l.mid.0)?;
                r.SetCenterY2(c.y - l.y.last + l.mid.1)?;
                set(&back, 0.0, &|a| r.SetAngle(a), &|v| r.SetAngle2(v))?;
                x.v.SetTransform(&r)?;
            } else if l.turn.moves() || l.turn.last != 0.0 {
                let r = self.dc.CreateRotateTransform()?;
                r.SetCenterX2(l.mid.0)?;
                r.SetCenterY2(l.mid.1)?;
                set(&l.turn, 0.0, &|a| r.SetAngle(a), &|v| r.SetAngle2(v))?;
                x.v.SetTransform(&r)?;
            } else if l.size.moves() || l.size.last != 1.0 {
                let r = self.dc.CreateScaleTransform()?;
                r.SetCenterX2(l.mid.0)?;
                r.SetCenterY2(l.mid.1)?;
                let a = if l.size.moves() { Some(self.way(&l.size)?) } else { None };
                match &a {
                    Some(a) => (r.SetScaleX(a)?, r.SetScaleY(a)?),
                    None => (r.SetScaleX2(l.size.last)?, r.SetScaleY2(l.size.last)?),
                };
                x.v.SetTransform(&r)?;
            } else {
                x.v.SetTransform(None)?;
            }
            if l.a.moves() || l.a.last != 1.0 || x.fade.is_some() {
                // (a value that stands and is the one that was set before the way, or the 1 of a new one, is no change for Windows:
                // the picture would stay as it was last drawn, half there when the window was covered on the way)
                if x.fade.is_none() || was.is_some_and(|w| w.a.moves()) && !l.a.moves() {
                    let e = self.dc.CreateEffectGroup()?;
                    x.v.SetEffect(&e)?;
                    x.fade = Some(e);
                }
                if let Some(e) = &x.fade {
                    set(&l.a, 0.0, &|a| e.SetOpacity(a), &|v| e.SetOpacity2(v))?;
                }
            }
        }
        x.is = Some(l.clone());
        Ok(())
    }
    fn hand_over(&mut self, g: &Gfx, l: &[Layer], down: f32) -> windows::core::Result<()> {
        unsafe {
            if down != self.down {
                self.root.SetOffsetY2(down)?;
                self.down = down;
            }
            for x in l {
                let mut v = match self.vis.remove(&x.key) {
                    Some(v) => v,
                    None => {
                        let v = self.dc.CreateVisual()?;
                        v.SetContent(&self.picture(g, &x.pic)?)?;
                        let frame = if x.cut.is_some() || x.clip.is_some() {
                            let f = self.dc.CreateVisual()?;
                            f.AddVisual(&v, false, None)?;
                            Some(f)
                        } else {
                            None
                        };
                        Visual { v, frame, fade: None, is: None }
                    }
                };
                let r = self.set(&mut v, x);
                self.vis.insert(x.key.clone(), v);
                r?;
            }
            if self.order.len() != l.len() || self.order.iter().zip(l).any(|(a, b)| *a != b.key) {
                self.root.RemoveAllVisuals()?;
                let mut under: Option<&IDCompositionVisual> = None;
                for x in l {
                    let v = &self.vis[&x.key];
                    let v = v.frame.as_ref().unwrap_or(&v.v);
                    self.root.AddVisual(v, under.is_some(), under)?;
                    under = Some(v);
                }
                self.order = l.iter().map(|x| x.key.clone()).collect();
                self.vis.retain(|k, _| l.iter().any(|x| x.key == *k));
                self.pics.retain(|k, _| l.iter().any(|x| x.pic.of == *k));
            }
            self.dc.Commit()
        }
    }
}
impl Stage for Dwm {
    fn show(&mut self, g: &Gfx, l: &[Layer], down: f32) -> Result<(), String> {
        self.hand_over(g, l, down).map_err(|e| e.to_string())
    }
    fn alive(&self) -> bool {
        unsafe { self.d3.GetDeviceRemovedReason().is_ok() && self.dc.CheckDeviceState().is_ok_and(|x| x.as_bool()) && !remote() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Few curves, all of them within a hair of the way; the value and its speed go on over the joints.
    #[test]
    fn a_way_is_a_few_smooth_curves() {
        let v: Vec<f32> = (0..480).map(|i| 400.0 + 250.0 * (i as f32 / 60.0 * 0.21).sin()).collect();
        let t = Track::fit(10.0, &v, 0.02);
        assert!(t.pieces.len() <= 6, "{}", t.pieces.len());
        for (i, x) in v.iter().enumerate() {
            assert!((t.at(10.0 + i as f64 * TICK) - x).abs() < 0.03, "{i}");
        }
        for w in t.pieces.windows(2) {
            let j = 10.0 + w[1].at;
            assert!((t.at(j - 1e-6) - t.at(j)).abs() < 1e-2, "no gap at a joint");
        }
        assert_eq!((t.at(0.0), t.at(99.0)), (v[0], v[479]), "it stands before and after");
        assert!(!Track::fit(0.0, &[3.0; 50], 0.02).moves());
    }
    #[test]
    fn a_spring_starts_and_ends_softly_and_never_swings_past() {
        let (mut v, mut s, mut was) = (0.0f32, 0.0f32, 0.0f32);
        for i in 0..240 {
            spring(&mut v, &mut s, 100.0, 5.0, 1.0 / 60.0, 0.01);
            assert!(v >= was && v <= 100.0, "{i}: {v}");
            assert!(i > 0 || v < 0.6, "the first step is small: {v}");
            was = v;
        }
        assert_eq!((v, s), (100.0, 0.0));
    }
    /// On battery: at most 60 steps a second, never under 30, each the same number of refreshes after the one before, and the
    /// next plan goes on in the same beat.
    #[test]
    fn steps_on_battery_are_even_on_every_screen() {
        for hz in [59.94, 60.0, 75.0, 90.0, 120.0, 144.0, 165.0, 240.0] {
            let s = Steps::of(hz, 100.0, None);
            let n = s.every * hz;
            assert!((n - n.round()).abs() < 1e-9 && 1.0 / s.every <= 60.5 && 1.0 / s.every >= 30.0, "{hz}: {s:?}");
            // three seconds later, at another refresh
            for j in 0..8 {
                let next = Steps::of(hz, 100.0 + ((3.0 * hz).round() + j as f64) / hz, Some(s));
                let x = (next.mark - s.mark) / s.every;
                assert!((x - x.round()).abs() < 1e-6, "{hz} {j}: {x}");
            }
            let v: Vec<f32> = (0..300).map(|i| i as f32).collect();
            let t = Track::fit(100.0, &v, 0.02).stepped(&s);
            let seen: Vec<f32> = (0..(4.0 * hz) as usize).map(|i| t.at(100.0 + i as f64 / hz)).collect();
            let at: Vec<usize> = (1..seen.len()).filter(|i| seen[*i] != seen[i - 1]).collect();
            assert!(at.windows(2).all(|w| w[1] - w[0] == n.round() as usize), "{hz}: uneven");
        }
    }
    /// A way that is cut short by a value that stands: Windows shows that value from then on, whatever it is, also when that is
    /// handed over while the window is hidden or covered. (On a desktop nobody sees. Not checked where there is no compositor or the screen is off.)
    #[test]
    fn a_value_that_stands_ends_the_way_before_it() {
        std::thread::spawn(|| unsafe {
            use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, SetThreadDesktop};
            use windows_sys::Win32::UI::{HiDpi::SetThreadDpiAwarenessContext, WindowsAndMessaging::*};
            #[link(name = "user32")]
            extern "system" {
                fn PrintWindow(h: *mut c_void, dc: *mut c_void, how: u32) -> i32;
            }
            let desk = CreateDesktopW(crate::base::ids(&format!("PacelineWay{}", std::process::id())).as_ptr(), std::ptr::null(), std::ptr::null(), 0, 0x1000_0000, std::ptr::null());
            if desk.is_null() || SetThreadDesktop(desk) == 0 {
                return println!("not checked: no desktop of its own");
            }
            SetThreadDpiAwarenessContext(-4isize as _);
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, crate::base::ids("STATIC").as_ptr(), crate::base::ids("t").as_ptr(), WS_POPUP, 0, 0, 400, 100, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            ShowWindow(h, SW_SHOWNOACTIVATE);
            let pump = |ms: u64| {
                let t = std::time::Instant::now();
                let mut m = std::mem::zeroed();
                while t.elapsed().as_millis() < ms as u128 {
                    while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&m);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(4));
                }
            };
            pump(50);
            let g = Gfx::new().unwrap();
            let black = Pic { of: 1, make: Rc::new(|_| Back::new(400, 100).copy()) };
            let blue = Pic { of: 2, make: Rc::new(|g| {
                let b = Back::new(80, 80);
                let c = crate::window::ui::Canvas::over(g, windows::Win32::Graphics::Gdi::HDC(b.dc), 80, 80, 96.0, true, true).unwrap();
                c.fill(crate::window::ui::R::new(0.0, 0.0, 80.0, 80.0), crate::window::ui::C::T1);
                c.end();
                b
            }) };
            let still = Track::still;
            let one = |key: &str, pic: &Pic, x: Track, a: Track| Layer { key: key.into(), pic: pic.clone(), mid: (0.0, 0.0), x, y: still(0.0), turn: still(0.0), size: still(1.0), a, cut: None, clip: None };
            for how in ["seen", "hidden", "covered"] {
                let mut stage = match dwm(h as isize) {
                    Ok(s) => s,
                    Err(why) => return println!("not checked: {why}"),
                };
                // (a picture that is there, and goes at once half a second from now; one that comes meanwhile; one that moves to the right)
                let t = clock();
                let way = |f: &dyn Fn(f32) -> f32| Track::fit(t, &(0..60).map(|i| f(i as f32 / 30.0)).collect::<Vec<_>>(), 0.004);
                let ground = one("ground", &black, still(0.0), still(1.0));
                let moving = [ground.clone(), one("new", &blue, still(310.0), way(&|k| k.min(1.0))), one("goes", &blue, still(0.0), way(&|k| if k < 1.0 { 1.0 } else { 0.0 })), one("comes", &blue, still(100.0), way(&|k| k.min(1.0))), one("moves", &blue, way(&|k| 200.0 + 100.0 * k.min(1.0)), still(1.0))];
                let stands = [ground.clone(), one("new", &blue, still(310.0), still(1.0)), one("goes", &blue, still(0.0), still(1.0)), one("comes", &blue, still(100.0), still(0.25)), one("moves", &blue, still(200.0), still(1.0))];
                // (it stood there before, with the same values: that it stands there again is new all the same)
                stage.show(&g, &stands[2..], 0.0).unwrap();
                pump(50);
                stage.show(&g, &moving, 0.0).unwrap();
                pump(100);
                let over = (how == "covered").then(|| {
                    let o = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, crate::base::ids("STATIC").as_ptr(), crate::base::ids("o").as_ptr(), WS_POPUP, 0, 0, 500, 200, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
                    ShowWindow(o, SW_SHOWNOACTIVATE);
                    o
                });
                if how == "hidden" {
                    ShowWindow(h, SW_HIDE);
                }
                stage.show(&g, &stands, 0.0).unwrap();
                pump(700);
                if let Some(o) = over {
                    DestroyWindow(o);
                }
                ShowWindow(h, SW_SHOWNOACTIVATE);
                pump(150);
                let b = Back::new(400, 100);
                assert!(PrintWindow(h, b.dc as _, 2) != 0 && stage.alive());
                let px = b.pixels();
                let at = |x: usize| px[(40 * 400 + x) * 4];
                let seen = [at(40), at(140), at(205), at(290), at(380)];
                println!("{how}: goes, comes, moves from, to, new: {seen:?}");
                drop(stage);
                if seen == [0; 5] {
                    return println!("not checked: the screen is off");
                }
                assert!(seen[0] > 200 && (50..70).contains(&seen[1]) && seen[2] > 200 && seen[3] == 0 && seen[4] > 200, "{how}: {seen:?}");
            }
            DestroyWindow(h);
            let _ = CloseDesktop(desk);
        })
        .join()
        .unwrap();
    }
    /// A compositor that is lost takes its pictures with it. (In a program of its own, without a window that is shown: the other
    /// tests use memory at the same time.)
    #[test]
    fn a_lost_compositor_leaves_no_pictures_behind() {
        use std::os::windows::process::CommandExt;
        const ALONE: &str = "PACELINE_TEST_ALONE";
        if std::env::var_os(ALONE).is_none() {
            let me = format!("{}::a_lost_compositor_leaves_no_pictures_behind", module_path!().split_once("::").unwrap().1);
            let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", &me, "--nocapture"]).env(ALONE, "1").creation_flags(0x0800_0000).output().unwrap();
            let said = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
            println!("{said}");
            return assert!(o.status.success() && said.contains("1 passed"), "{said}");
        }
        let used = || unsafe {
            use windows_sys::Win32::System::ProcessStatus::*;
            let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            m.cb = std::mem::size_of_val(&m) as u32;
            K32GetProcessMemoryInfo(windows_sys::Win32::System::Threading::GetCurrentProcess(), &mut m as *mut _ as *mut _, m.cb);
            m.PrivateUsage as f64 / 1048576.0
        };
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, crate::base::ids("STATIC").as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 800, 600, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            let g = Gfx::new().unwrap();
            let still = Track::still;
            let l: Vec<Layer> = (0..10).map(|i| Layer { key: format!("p{i}"), pic: Pic { of: i, make: Rc::new(|_| Back::new(400, 300)) }, mid: (0.0, 0.0), x: still(0.0), y: still(0.0), turn: still(0.0), size: still(1.0), a: still(1.0), cut: (i % 2 == 0).then(|| Cut { x: 9.0, y: 9.0, turn: still(40.0) }), clip: None }).collect();
            let mut at = vec![];
            for _ in 0..14 {
                let mut s = match dwm(h as isize) {
                    Ok(s) => s,
                    Err(why) => return println!("not checked: {why}"),
                };
                s.show(&g, &l, 0.0).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(60));
                drop(s);
                std::thread::sleep(std::time::Duration::from_millis(60));
                at.push(used());
            }
            DestroyWindow(h);
            let each = (at[13] - at[3]) / 10.0;
            println!("MB in use after each: {at:.1?}; {each:.2} MB stay of each");
            assert!(each < 0.5, "{each:.2} MB stay of each lost compositor");
        }
    }
}
