//! The window's drawing and layout: a page is a tree of `Node`s, built again from the data at every refresh, laid out for a
//! width and painted with Direct2D and DirectWrite (Windows' own drawing: no toolkit, no browser). Sizes are in device
//! independent pixels, the same tokens the web view and DESIGN.md use.
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::core::{Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;

pub const XS: f32 = 12.0;
pub const SM: f32 = 13.0;
pub const MD: f32 = 14.0;
pub const LG: f32 = 20.0;
pub const XL: f32 = 28.0;
pub const SP1: f32 = 4.0;
pub const SP2: f32 = 8.0;
pub const SP3: f32 = 12.0;
pub const SP4: f32 = 16.0;
pub const SP5: f32 = 24.0;
pub const PAGE_MAX: f32 = 1200.0;
pub const TWO_COL_MIN: f32 = 760.0;

/// The colour roles (scripts/palette.json app-light and app-dark, DESIGN.md Desktop app).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[rustfmt::skip]
pub enum C { Bg, S1, S2, S3, Line, Ctrl, T1, T2, T3, Acc, OnAcc, Watch, Warn, Bad, Pc, Calm, Cool, Gpu, Gpu2, CatSystem, CatSecurity, CatJobs, CatGames,
    /// a core the pressed program may run on, and quiet areas; the middle while the PC is full, and while Paceline helps; a mixed colour
    Disc, DiscAcc, HeartWarn, HeartAcc,
    /// the state of a program, on the orbit and in the tile "Programs": normal, slowed or held back, and what is written on
    /// them; paused, what is written on it, and the thin line around it
    Run, Slow, OnRun, Held, OnHeld, Edge,
    /// the tile "Programs": what goes first with what is written on it and its edge, what is lowered with its edge, the
    /// specks of what is normal and lowered, the water at the top and at the bottom, its surface, the sand with its edge, the
    /// lines to the anchors, the air, and a paused program as a stone with its edge
    First, OnFirst, FirstEdge, Low, LowEdge, DotRun, DotLow, WaterTop, WaterDeep, Wave, Sand, SandEdge, Rope, Air, Stone, StoneEdge, Rgb(u32) }
impl C {
    #[rustfmt::skip]
    pub fn rgb(self, dark: bool) -> u32 {
        let (l, d) = match self {
            C::Bg => (0xf4f6f7, 0x0f1214), C::S1 => (0xffffff, 0x161a1e), C::S2 => (0xeef1f3, 0x1d2226), C::S3 => (0xe3e8eb, 0x252b30),
            C::Line => (0xd6dce0, 0x2c3339), C::Ctrl => (0x8a959e, 0x5f6b75), C::T1 => (0x13181c, 0xe8ebee), C::T2 => (0x4a5560, 0xa7b0b9),
            C::T3 => (0x5f6a74, 0x8a949e), C::Acc => (0x0b62a4, 0x6db8f2), C::OnAcc => (0xffffff, 0x08222f), C::Watch => (0x2f3a46, 0xd0d8e8),
            C::Warn => (0x7a5200, 0xf0b84a), C::Bad => (0xc2185b, 0xf56b6b), C::Pc => (0x6b7883, 0x8f9daa), C::Calm => (0x7d93a8, 0xb4c4d3),
            // calm as words, and the lines of the graphics card and of a second one
            C::Cool => (0x3c5468, 0xd3dee8), C::Gpu => (0xa33a93, 0xe39bd6), C::Gpu2 => (0x6a45c2, 0xb397ff),
            C::CatSystem => (0x5886cd, 0x4287c6), C::CatSecurity => (0xb3781b, 0xd29559), C::CatJobs => (0x6e3015, 0xb05424), C::CatGames => (0x572b83, 0xbebde8),
            C::Disc => (0xd3dbe2, 0x39434c), C::DiscAcc => (0xb9d8f1, 0x1b3f5b), C::HeartWarn => (0xf7dfb0, 0x4a3312), C::HeartAcc => (0xcfe5f7, 0x1b3447),
            C::Run => (0x5490c4, 0x3c78ac), C::Slow => (0x76828b, 0x5e6973), C::OnRun => (0x13181c, 0xffffff), C::Held => (0x39434c, 0x1d2226), C::OnHeld => (0xffffff, 0xffffff), C::Edge => (0x5f6a74, 0x7f8c97), 
            C::First => (0x8cc4f2, 0x5fa9e6), C::OnFirst => (0x13181c, 0x08222f), C::FirstEdge => (0x0b4f86, 0xffffff), C::Low => (0x2f5a80, 0x23435f), C::LowEdge => (0x1f3f5c, 0x5d8db5),
            C::DotRun => (0x3a75a8, 0x5c9bd1), C::DotLow => (0x274d70, 0x5585ae), C::WaterTop => (0xd6e8f6, 0x1d3f5a), C::WaterDeep => (0xbcd4e6, 0x0f171e), C::Wave => (0x5490c4, 0x5490c4),
            C::Sand => (0xe2dccf, 0x33383a), C::SandEdge => (0xb9ae98, 0x5a6164), C::Rope => (0x4a6a84, 0x6f94b3), C::Air => (0x3f7cb0, 0xbfe3ff),
            C::Stone => (0x1d2226, 0x1d2226), C::StoneEdge => (0x8a959e, 0x8a959e), C::Rgb(v) => (v, v),
        };
        if dark { d } else { l }
    }
}

/// Between two colours; blue and amber meet in grey, never in green.
pub fn blend(a: C, b: C, k: f32, dark: bool) -> C {
    let (x, y, k) = (a.rgb(dark), b.rgb(dark), k.clamp(0.0, 1.0));
    if k == 0.0 || k == 1.0 {
        return if k == 0.0 { a } else { b };
    }
    let m = |s: u32| ((x >> s & 255) as f32 + ((y >> s & 255) as f32 - (x >> s & 255) as f32) * k).round() as u32;
    let (r, g, b) = (m(16), m(8), m(0));
    C::Rgb(r << 16 | g.min(r.max(b)) << 8 | b)
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn meets(&self, o: &R) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn grown(&self, by: f32) -> R {
        R::new(self.x - by, self.y - by, self.w + 2.0 * by, self.h + 2.0 * by)
    }
    fn f(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

// ---------- text ----------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Al {
    Left,
    Center,
    Right,
}
#[derive(Clone, Copy, Debug)]
pub struct Font {
    pub size: f32,
    pub role: C,
    pub strong: bool,
    pub wrap: bool,
    pub al: Al,
    /// numbers in columns: digits of one width
    pub tab: bool,
}

pub struct Gfx {
    pub d2: ID2D1Factory,
    dw: IDWriteFactory,
    family: HSTRING,
    formats: RefCell<HashMap<(u32, bool), IDWriteTextFormat>>,
    /// what is drawn with, by scale and whether it keeps what is see-through: made once, not at every picture
    targets: RefCell<HashMap<(u32, bool), ID2D1DCRenderTarget>>,
}
impl Gfx {
    pub fn new() -> windows::core::Result<Gfx> {
        unsafe {
            let d2: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fonts = None;
            dw.GetSystemFontCollection(&mut fonts, false)?;
            let (mut i, mut there) = (0u32, false.into());
            let var = HSTRING::from("Segoe UI Variable Text");
            if let Some(f) = fonts {
                f.FindFamilyName(&var, &mut i, &mut there)?;
            }
            Ok(Gfx { d2, dw, family: if there.as_bool() { var } else { HSTRING::from("Segoe UI") }, formats: Default::default(), targets: Default::default() })
        }
    }
    fn format(&self, size: f32, strong: bool) -> IDWriteTextFormat {
        self.formats
            .borrow_mut()
            .entry((size.to_bits(), strong))
            .or_insert_with(|| unsafe {
                self.dw.CreateTextFormat(&self.family, None, if strong { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL }, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, windows::core::w!("en-us")).expect("text format")
            })
            .clone()
    }
    /// The text laid out for a width (`f32::INFINITY`: on one line).
    pub fn lay(&self, runs: &[Run], f: &Font, w: f32) -> IDWriteTextLayout {
        let u: Vec<u16> = runs.iter().flat_map(|r| r.text.encode_utf16()).collect();
        unsafe {
            let l = self.dw.CreateTextLayout(&u, &self.format(f.size, f.strong), if w.is_finite() { w.max(0.0) } else { 100_000.0 }, 100_000.0).expect("text layout");
            if !f.wrap || !w.is_finite() {
                let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            } else {
                // a name longer than its column breaks inside the word instead of running out of it
                let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK);
            }
            if !f.wrap && w.is_finite() {
                let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                if let Ok(dots) = self.dw.CreateEllipsisTrimmingSign(&l) {
                    let _ = l.SetTrimming(&t, &dots);
                }
            }
            if f.size >= LG {
                let _ = l.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, (f.size * 1.25).round(), (f.size * 1.0).round());
            }
            let _ = l.SetTextAlignment(match f.al {
                Al::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Al::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Al::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let mut at = 0;
            for r in runs {
                let n = r.text.encode_utf16().count() as u32;
                if r.strong && !f.strong {
                    let _ = l.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_RANGE { startPosition: at, length: n });
                }
                at += n;
            }
            if f.tab {
                if let Ok(t) = self.dw.CreateTypography() {
                    let _ = t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 });
                    let _ = l.SetTypography(&t, DWRITE_TEXT_RANGE { startPosition: 0, length: at });
                }
            }
            l
        }
    }
    pub fn size(l: &IDWriteTextLayout) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = l.GetMetrics(&mut m);
        }
        (m.widthIncludingTrailingWhitespace, m.height)
    }
}
#[derive(Clone, Debug)]
pub struct Run {
    pub text: String,
    pub strong: bool,
    pub role: Option<C>,
}

// ---------- drawing ----------

pub struct Canvas<'a> {
    pub g: &'a Gfx,
    pub rt: ID2D1RenderTarget,
    pub dark: bool,
    brush: ID2D1SolidColorBrush,
    /// words beside the pointer, drawn last: over everything
    tips: RefCell<Option<(Vec<String>, (f32, f32))>>,
}
impl<'a> Canvas<'a> {
    /// Draws into a device context (a bitmap of the window's size); software, so no graphics driver is loaded.
    pub fn on(g: &'a Gfx, dc: HDC, w: i32, h: i32, dpi: f32, dark: bool) -> windows::core::Result<Canvas<'a>> {
        Canvas::over(g, dc, w, h, dpi, dark, false)
    }
    /// `clear`: a picture to lay over another one, see-through where nothing is drawn.
    pub fn over(g: &'a Gfx, dc: HDC, w: i32, h: i32, dpi: f32, dark: bool, clear: bool) -> windows::core::Result<Canvas<'a>> {
        unsafe {
            let k = (dpi.to_bits(), clear);
            let had = g.targets.borrow().get(&k).cloned();
            let t = match had {
                Some(t) => t,
                None => {
                    let p = D2D1_RENDER_TARGET_PROPERTIES { r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE, pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: if clear { D2D1_ALPHA_MODE_PREMULTIPLIED } else { D2D1_ALPHA_MODE_IGNORE } }, dpiX: dpi, dpiY: dpi, ..Default::default() };
                    let t = g.d2.CreateDCRenderTarget(&p)?;
                    g.targets.borrow_mut().insert(k, t.clone());
                    t
                }
            };
            t.BindDC(dc, &RECT { left: 0, top: 0, right: w, bottom: h })?;
            let rt: ID2D1RenderTarget = t.cast()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.SetTransform(&Matrix3x2::identity());
            if clear {
                rt.Clear(None);
            }
            let brush = rt.CreateSolidColorBrush(&Default::default(), None)?;
            Ok(Canvas { g, rt, dark, brush, tips: Default::default() })
        }
    }
    /// Lines of words beside the point (page coordinates), the first one strong.
    pub fn tips(&self, lines: Vec<String>, at: (f32, f32)) {
        *self.tips.borrow_mut() = Some((lines, at));
    }
    /// Draws them inside what is shown (`view`), beside the pointer and never under it.
    pub fn tips_now(&self, view: R) {
        let Some((lines, (x, y))) = self.tips.borrow_mut().take() else { return };
        let mut n = col(lines.into_iter().enumerate().map(|(i, l)| if i == 0 { text(l, XS, C::T1).strong() } else { text(l, XS, C::T1) }).collect()).pad(SP2, SP1, SP2, 6.0).bg(C::S1).line(C::Ctrl).rad(4.0);
        let w = n.nat(self.g).min(440.0).min(view.w - 2.0 * SP2);
        let h = n.lay(self.g, 0.0, 0.0, w);
        let (left, right) = (x - 14.0 - w, x + 14.0);
        let (bx, by) = if right + w <= view.right() - SP1 || left >= view.x + SP1 {
            (if right + w <= view.right() - SP1 { right } else { left }, y - h / 2.0)
        } else {
            // no room beside it: over it, or under it
            ((x - w / 2.0).clamp(view.x + SP2, view.right() - SP2 - w), if y - h - 14.0 >= view.y { y - h - 14.0 } else { y + 18.0 })
        };
        n.shift(bx, by.min(view.bottom() - h - SP1).max(view.y + SP1));
        n.paint(self, view, &Now::default());
    }
    pub fn end(&self) {
        // (a target that is lost is made anew the next time)
        if unsafe { self.rt.EndDraw(None, None) }.is_err() {
            self.g.targets.borrow_mut().clear();
        }
    }
    pub fn origin(&self, y: f32) {
        unsafe { self.rt.SetTransform(&Matrix3x2::translation(0.0, y)) };
    }
    pub fn move_by(&self, x: f32, y: f32) {
        unsafe { self.rt.SetTransform(&Matrix3x2::translation(x, y)) };
    }
    fn b(&self, c: C, a: f32) -> &ID2D1SolidColorBrush {
        let v = c.rgb(self.dark);
        let k = |s: u32| (v >> s & 255) as f32 / 255.0;
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: k(16), g: k(8), b: k(0), a }) };
        &self.brush
    }
    pub fn clear(&self, c: C) {
        let v = c.rgb(self.dark);
        let k = |s: u32| (v >> s & 255) as f32 / 255.0;
        unsafe { self.rt.Clear(Some(&D2D1_COLOR_F { r: k(16), g: k(8), b: k(0), a: 1.0 })) };
    }
    pub fn fill(&self, r: R, c: C) {
        self.fill_a(r, c, 1.0);
    }
    pub fn fill_a(&self, r: R, c: C, a: f32) {
        unsafe { self.rt.FillRectangle(&r.f(), self.b(c, a)) };
    }
    pub fn round(&self, r: R, rad: f32, c: C) {
        self.round_a(r, rad, c, 1.0);
    }
    pub fn round_a(&self, r: R, rad: f32, c: C, a: f32) {
        unsafe { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.f(), radiusX: rad, radiusY: rad }, self.b(c, a)) };
    }
    /// A line around the inside of `r`.
    pub fn frame(&self, r: R, rad: f32, c: C, w: f32) {
        let i = R::new(r.x + w / 2.0, r.y + w / 2.0, r.w - w, r.h - w);
        unsafe { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: i.f(), radiusX: rad, radiusY: rad }, self.b(c, 1.0), w, None) };
    }
    /// The same, see-through by `a`.
    pub fn frame_a(&self, r: R, rad: f32, c: C, w: f32, a: f32) {
        let i = R::new(r.x + w / 2.0, r.y + w / 2.0, (r.w - w).max(0.0), (r.h - w).max(0.0));
        unsafe { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: i.f(), radiusX: rad, radiusY: rad }, self.b(c, a), w, None) };
    }
    fn dash(&self, d: &[f32]) -> Option<ID2D1StrokeStyle> {
        let p = D2D1_STROKE_STYLE_PROPERTIES { startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_FLAT, lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 10.0, dashStyle: if d.is_empty() { D2D1_DASH_STYLE_SOLID } else { D2D1_DASH_STYLE_CUSTOM }, dashOffset: 0.0 };
        unsafe { self.g.d2.CreateStrokeStyle(&p, if d.is_empty() { None } else { Some(d) }).ok() }
    }
    pub fn line(&self, a: (f32, f32), b: (f32, f32), c: C, w: f32, dash: &[f32]) {
        let s = if dash.is_empty() { None } else { self.dash(dash) };
        unsafe { self.rt.DrawLine(D2D_POINT_2F { x: a.0, y: a.1 }, D2D_POINT_2F { x: b.0, y: b.1 }, self.b(c, 1.0), w, s.as_ref()) };
    }
    pub fn dot(&self, x: f32, y: f32, r: f32, c: C) {
        unsafe { self.rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: r, radiusY: r }, self.b(c, 1.0)) };
    }
    pub fn circle(&self, x: f32, y: f32, r: f32, c: C, w: f32, dash: &[f32]) {
        let s = if dash.is_empty() { None } else { self.dash(dash) };
        unsafe { self.rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: r, radiusY: r }, self.b(c, 1.0), w, s.as_ref()) };
    }
    fn path(&self, p: &[(f32, f32)], closed: bool) -> Option<ID2D1PathGeometry> {
        unsafe {
            let g = self.g.d2.CreatePathGeometry().ok()?;
            let s = g.Open().ok()?;
            let pt = |a: (f32, f32)| D2D_POINT_2F { x: a.0, y: a.1 };
            s.BeginFigure(pt(*p.first()?), if closed { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
            s.AddLines(&p[1..].iter().map(|a| pt(*a)).collect::<Vec<_>>());
            s.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            s.Close().ok()?;
            Some(g)
        }
    }
    /// A circle's line, see-through by `a`.
    pub fn circle_a(&self, x: f32, y: f32, r: f32, c: C, w: f32, a: f32) {
        unsafe { self.rt.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: r, radiusY: r }, self.b(c, a), w, None) };
    }
    pub fn line_a(&self, a: (f32, f32), b: (f32, f32), c: C, w: f32, k: f32) {
        unsafe { self.rt.DrawLine(D2D_POINT_2F { x: a.0, y: a.1 }, D2D_POINT_2F { x: b.0, y: b.1 }, self.b(c, k), w, None) };
    }
    pub fn poly(&self, p: &[(f32, f32)], c: C, w: f32) {
        if let Some(g) = self.path(p, false) {
            unsafe { self.rt.DrawGeometry(&g, self.b(c, 1.0), w, self.dash(&[]).as_ref()) };
        }
    }
    pub fn area(&self, p: &[(f32, f32)], c: C, a: f32) {
        if let Some(g) = self.path(p, true) {
            unsafe { self.rt.FillGeometry(&g, self.b(c, a), None) };
        }
    }
    /// A ring's part from `a0` to `a1` (turns, 0 = top, clockwise).
    pub fn arc(&self, x: f32, y: f32, r: f32, a0: f32, a1: f32, c: C, w: f32) {
        let n = ((a1 - a0).abs() * 96.0).ceil().max(2.0) as usize;
        let at = |i: usize| {
            let t = (a0 + (a1 - a0) * i as f32 / n as f32) * std::f32::consts::TAU;
            (x + r * t.sin(), y - r * t.cos())
        };
        let Some(g) = self.path(&(0..=n).map(at).collect::<Vec<_>>(), false) else { return };
        unsafe { self.rt.DrawGeometry(&g, self.b(c, 1.0), w, None) };
    }
    /// A box whose colour goes from `from` at its top to `to` at its bottom, with round lower corners.
    pub fn shade(&self, r: R, rad: f32, from: C, to: C, a: f32) {
        let color = |c: C| {
            let v = c.rgb(self.dark);
            let k = |s: u32| (v >> s & 255) as f32 / 255.0;
            D2D1_COLOR_F { r: k(16), g: k(8), b: k(0), a }
        };
        unsafe {
            let stops = [D2D1_GRADIENT_STOP { position: 0.0, color: color(from) }, D2D1_GRADIENT_STOP { position: 1.0, color: color(to) }];
            let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: 0.0, y: r.y }, endPoint: D2D_POINT_2F { x: 0.0, y: r.bottom() } };
            let Ok(s) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let Ok(b) = self.rt.CreateLinearGradientBrush(&line, None, &s) else { return };
            self.clip(r, || self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: R::new(r.x, r.y - 2.0 * rad, r.w, r.h + 2.0 * rad).f(), radiusX: rad, radiusY: rad }, &b));
        }
    }
    /// Draws a picture that has its (0, 0) at `at`, turned (degrees) and sized about it, see-through by `a`. `area`: its own
    /// box; `clip`: what is seen of the page.
    #[allow(clippy::too_many_arguments)]
    pub fn put(&self, at: (f32, f32), turn: f32, size: f32, a: f32, clip: Option<R>, area: R, f: &dyn Fn(&Canvas)) {
        unsafe {
            let mut was = Matrix3x2::default();
            self.rt.GetTransform(&mut was);
            if let Some(r) = clip {
                self.rt.PushAxisAlignedClip(&r.f(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            let (s, c) = turn.to_radians().sin_cos();
            let m = Matrix3x2 { M11: size * c, M12: size * s, M21: -size * s, M22: size * c, M31: at.0, M32: at.1 };
            self.rt.SetTransform(&(m * was));
            let layer = if a < 0.996 { self.rt.CreateLayer(None).ok() } else { None };
            if let Some(l) = &layer {
                self.rt.PushLayer(&D2D1_LAYER_PARAMETERS { contentBounds: area.f(), geometricMask: std::mem::ManuallyDrop::new(None), maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, maskTransform: Matrix3x2::identity(), opacity: a, opacityBrush: std::mem::ManuallyDrop::new(None), layerOptions: D2D1_LAYER_OPTIONS_NONE }, l);
            }
            f(self);
            if layer.is_some() {
                self.rt.PopLayer();
            }
            self.rt.SetTransform(&was);
            if clip.is_some() {
                self.rt.PopAxisAlignedClip();
            }
        }
    }
    pub fn clip(&self, r: R, f: impl FnOnce()) {
        unsafe { self.rt.PushAxisAlignedClip(&r.f(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        f();
        unsafe { self.rt.PopAxisAlignedClip() };
    }
    /// One line of text, for charts. (x, y) is its top left.
    pub fn text(&self, s: &str, x: f32, y: f32, size: f32, c: C, strong: bool) {
        let l = self.word(s, size, strong);
        self.layout(&l, x, y, c);
    }
    pub fn word(&self, s: &str, size: f32, strong: bool) -> IDWriteTextLayout {
        let f = Font { size, role: C::T1, strong, wrap: false, al: Al::Left, tab: true };
        self.g.lay(&[Run { text: s.into(), strong: false, role: None }], &f, f32::INFINITY)
    }
    pub fn layout(&self, l: &IDWriteTextLayout, x: f32, y: f32, c: C) {
        self.layout_a(l, x, y, c, 1.0);
    }
    pub fn layout_a(&self, l: &IDWriteTextLayout, x: f32, y: f32, c: C, a: f32) {
        unsafe { self.rt.DrawTextLayout(D2D_POINT_2F { x, y }, l, self.b(c, a), D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }
}
/// `v` between two bounds that are worked out. Where the most is less than the least, for lack of room or by rounding, it is
/// the least. (`f32::clamp` ends the program then: it is only for bounds that are fixed numbers.)
pub fn within(v: f32, least: f32, most: f32) -> f32 {
    v.min(most).max(least)
}
/// The width and height of one line of text (for charts that plan before they draw).
pub fn measure(g: &Gfx, s: &str, size: f32, strong: bool) -> (f32, f32) {
    let f = Font { size, role: C::T1, strong, wrap: false, al: Al::Left, tab: true };
    Gfx::size(&g.lay(&[Run { text: s.into(), strong: false, role: None }], &f, f32::INFINITY))
}

// ---------- the tree ----------

pub type Act = Rc<dyn Fn(&mut super::App)>;
/// Draws into its box; the pointer when it is over it (box coordinates).
pub type Paint = Rc<dyn Fn(&Canvas, R, Option<(f32, f32)>)>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum W {
    /// as wide as its content (in a row), all there is (in a column)
    Auto,
    Px(f32),
    /// a share of what is left in a row
    Star(f32),
}
/// What a control looks like and says it is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    Primary,
    Secondary,
    Switch,
    /// a choice among a few (a page tab, a range, a channel)
    Pill,
    Tab,
    /// a whole row or a bare text that can be clicked
    Plain,
    /// opens a list of choices
    Combo,
    Input,
    /// a text that acts, on a row
    Link,
    /// a box to tick, with its words
    Check,
}
pub enum K {
    Col(f32),
    Row(f32),
    Wrap(f32, f32),
    /// two panels side by side with one bottom edge, stacked under a width: (share or width of the first, gap, stack under)
    Two { ratio: f32, first: f32, gap: f32, under: f32 },
    /// Two, whose list (the node tagged "fit") shows only as many rows as fit beside the first panel
    Fit { ratio: f32, min_rows: usize, stacked_rows: usize, under: f32 },
    /// equal columns, as many as fit (each at least this wide), a row's tiles of one height: (least width, gap)
    Tiles(f32, f32),
    Text { runs: Vec<Run>, font: Font, lay: Option<IDWriteTextLayout>, asked: f32 },
    Draw { h: f32, w: f32, f: Paint },
    Ctl { look: Look, text: String, on: bool },
}
pub struct Node {
    pub k: K,
    pub kids: Vec<Node>,
    pub r: R,
    m: [f32; 4],
    p: [f32; 4],
    pub w: W,
    min_h: f32,
    max_w: f32,
    pub bg: Option<C>,
    line: Option<C>,
    rad: f32,
    under: bool,
    vc: bool,
    hug: bool,
    pub id: String,
    pub name: String,
    pub tip: String,
    pub act: Option<Act>,
    /// a drawing only parts of which can be clicked: is this point (page coordinates) one? The keyboard has another way there
    pub hit: Option<Hit>,
    pub off: bool,
    pub level: u8,
    pub live: bool,
    pub tag: &'static str,
    pub hover: bool,
    /// a drawing: what it is drawn from, as a number. The same one again is not drawn again; 0 = not known
    pub same: u64,
    /// what a drawing says of itself in the text dump of a picture (src/app/window/mod.rs dump): (its box, what it is drawn on)
    pub tell: Option<Tell>,
}
/// (its box, the point)
pub type Hit = Rc<dyn Fn(R, (f32, f32)) -> bool>;
pub type Tell = Rc<dyn Fn(&Gfx, R, C, bool) -> String>;

pub fn node(k: K, kids: Vec<Node>) -> Node {
    Node { k, kids, r: R::default(), m: [0.0; 4], p: [0.0; 4], w: W::Auto, min_h: 0.0, max_w: f32::INFINITY, bg: None, line: None, rad: 0.0, under: false, vc: false, hug: false, id: String::new(), name: String::new(), tip: String::new(), act: None, hit: None, off: false, level: 0, live: false, tag: "", hover: false, same: 0, tell: None }
}
pub fn col(kids: Vec<Node>) -> Node {
    node(K::Col(0.0), kids)
}
pub fn colg(gap: f32, kids: Vec<Node>) -> Node {
    node(K::Col(gap), kids)
}
pub fn row(gap: f32, kids: Vec<Node>) -> Node {
    node(K::Row(gap), kids)
}
pub fn wrap(gx: f32, gy: f32, kids: Vec<Node>) -> Node {
    node(K::Wrap(gx, gy), kids)
}
pub fn tiles(min: f32, gap: f32, kids: Vec<Node>) -> Node {
    node(K::Tiles(min, gap), kids)
}
pub fn two(ratio: f32, a: Node, b: Node) -> Node {
    node(K::Two { ratio, first: 0.0, gap: SP4, under: TWO_COL_MIN }, vec![a, b])
}
pub fn text(s: impl Into<String>, size: f32, role: C) -> Node {
    runs(vec![Run { text: s.into(), strong: false, role: None }], size, role)
}
/// Words in a colour of their own inside a text: text(format!("RAM {}", ink(C::Bad, "91%")), ..). Names and tips drop it.
pub fn ink(role: C, t: impl std::fmt::Display) -> String {
    let k = match role { C::Cool => 'c', C::Warn => 'w', C::Bad => 'b', _ => return t.to_string() };
    format!("\u{2}{k}{t}\u{3}")
}
fn inked(r: Run) -> Vec<Run> {
    if !r.text.contains('\u{2}') {
        return vec![r];
    }
    let mut v = Vec::new();
    for (i, p) in r.text.split('\u{2}').enumerate() {
        let (role, on, rest) = match p.split_once('\u{3}').filter(|_| i > 0) {
            Some((on, rest)) => (match on.chars().next() { Some('c') => C::Cool, Some('w') => C::Warn, _ => C::Bad }, on.get(1..).unwrap_or(""), rest),
            None => (C::T1, "", p),
        };
        v.extend([(on, Some(role)), (rest, r.role)].into_iter().filter(|x| !x.0.is_empty()).map(|(t, role)| Run { text: t.into(), strong: r.strong, role }));
    }
    v
}
/// The runs of a text with inked words.
pub fn pieces(t: &str) -> Vec<Run> {
    inked(Run { text: t.into(), strong: false, role: None })
}
/// The same text without its colours: for names, tips and screen readers.
pub fn plain(t: String) -> String {
    if t.contains('\u{2}') { pieces(&t).into_iter().map(|r| r.text).collect() } else { t }
}
pub fn runs(runs: Vec<Run>, size: f32, role: C) -> Node {
    let runs = runs.into_iter().flat_map(inked).collect();
    node(K::Text { runs, font: Font { size, role, strong: false, wrap: true, al: Al::Left, tab: false }, lay: None, asked: -1.0 }, vec![])
}
/// "**Bold** rest", as the notes under a panel are.
pub fn said(bold: &str, rest: &str, size: f32, role: C) -> Node {
    runs(vec![Run { text: format!("{bold} "), strong: true, role: None }, Run { text: rest.into(), strong: false, role: None }], size, role)
}
pub fn draw(h: f32, f: impl Fn(&Canvas, R, Option<(f32, f32)>) + 'static) -> Node {
    node(K::Draw { h, w: 0.0, f: Rc::new(f) }, vec![])
}
pub fn dot(c: C, d: f32) -> Node {
    draw(d, move |k, r, _| k.dot(r.x + d / 2.0, r.y + d / 2.0, d / 2.0, c)).w(d)
}
pub fn ctl(look: Look, id: &str, words: &str, act: impl Fn(&mut super::App) + 'static) -> Node {
    let mut n = node(K::Ctl { look, text: words.into(), on: false }, vec![]);
    (n.id, n.name, n.act, n.hug, n.vc) = (id.into(), words.into(), Some(Rc::new(act) as Act), true, true);
    n
}
pub fn primary(id: &str, t: &str, act: impl Fn(&mut super::App) + 'static) -> Node {
    ctl(Look::Primary, id, t, act)
}
pub fn secondary(id: &str, t: &str, act: impl Fn(&mut super::App) + 'static) -> Node {
    ctl(Look::Secondary, id, t, act)
}
pub fn link(id: &str, t: &str, act: impl Fn(&mut super::App) + 'static) -> Node {
    ctl(Look::Link, id, t, act)
}
pub fn hair() -> Node {
    draw(1.0, |c, r, _| c.fill(r, C::Line))
}

impl Node {
    pub fn m(mut self, l: f32, t: f32, r: f32, b: f32) -> Node {
        self.m = [l, t, r, b];
        self
    }
    pub fn top(self, t: f32) -> Node {
        let m = self.m;
        self.m(m[0], t, m[2], m[3])
    }
    pub fn bot(self, b: f32) -> Node {
        let m = self.m;
        self.m(m[0], m[1], m[2], b)
    }
    pub fn pad(mut self, l: f32, t: f32, r: f32, b: f32) -> Node {
        self.p = [l, t, r, b];
        self
    }
    pub fn w(mut self, w: f32) -> Node {
        self.w = W::Px(w);
        if let K::Draw { w: dw, .. } = &mut self.k {
            *dw = w;
        }
        self
    }
    pub fn star(mut self) -> Node {
        self.w = W::Star(1.0);
        self
    }
    pub fn share(mut self, s: f32) -> Node {
        self.w = W::Star(s);
        self
    }
    pub fn min(mut self, h: f32) -> Node {
        self.min_h = h;
        self
    }
    pub fn max(mut self, w: f32) -> Node {
        self.max_w = w;
        self
    }
    pub fn bg(mut self, c: C) -> Node {
        self.bg = Some(c);
        self
    }
    pub fn line(mut self, c: C) -> Node {
        self.line = Some(c);
        self
    }
    pub fn rad(mut self, r: f32) -> Node {
        self.rad = r;
        self
    }
    /// A hairline under it.
    pub fn under(mut self, yes: bool) -> Node {
        self.under = yes;
        self
    }
    /// In a row: in the middle of its height.
    pub fn mid(mut self) -> Node {
        self.vc = true;
        self
    }
    /// In a column: only as wide as its content.
    pub fn hug(mut self) -> Node {
        self.hug = true;
        self
    }
    /// A row whose last text takes only its own width (a legend's entry, in a wrap).
    pub fn hug_text(mut self) -> Node {
        self.kids.iter_mut().for_each(|k| k.w = if matches!(k.w, W::Star(_)) { W::Auto } else { k.w });
        self
    }
    /// In a column: as wide as the column, whatever it is.
    pub fn wide(mut self) -> Node {
        self.hug = false;
        self
    }
    pub fn id(mut self, id: impl Into<String>) -> Node {
        self.id = id.into();
        self
    }
    pub fn name(mut self, n: impl Into<String>) -> Node {
        self.name = plain(n.into());
        self
    }
    pub fn tip(mut self, t: impl Into<String>) -> Node {
        self.tip = plain(t.into());
        self
    }
    pub fn click(mut self, act: impl Fn(&mut super::App) + 'static) -> Node {
        self.act = Some(Rc::new(act));
        self
    }
    pub fn hits(mut self, f: impl Fn(R, (f32, f32)) -> bool + 'static) -> Node {
        self.hit = Some(Rc::new(f));
        self
    }
    pub fn off(mut self, off: bool) -> Node {
        self.off = off;
        self
    }
    pub fn on(mut self, yes: bool) -> Node {
        if let K::Ctl { on, .. } = &mut self.k {
            *on = yes;
        }
        self
    }
    pub fn head(mut self, level: u8) -> Node {
        self.level = level;
        self
    }
    pub fn live(mut self) -> Node {
        self.live = true;
        self
    }
    pub fn tag(mut self, t: &'static str) -> Node {
        self.tag = t;
        self
    }
    pub fn tells(mut self, f: impl Fn(&Gfx, R, C, bool) -> String + 'static) -> Node {
        self.tell = Some(Rc::new(f));
        self
    }
    /// What a drawing is drawn from: while that stays, it is not drawn again.
    pub fn from(mut self, of: impl std::hash::Hash) -> Node {
        self.same = number_of(of) | 1;
        self
    }
    pub fn hovers(mut self) -> Node {
        self.hover = true;
        self
    }
    fn font(mut self, f: impl FnOnce(&mut Font)) -> Node {
        if let K::Text { font, .. } = &mut self.k {
            f(font);
        }
        self
    }
    pub fn strong(self) -> Node {
        self.font(|f| f.strong = true)
    }
    pub fn one(self) -> Node {
        self.font(|f| f.wrap = false)
    }
    pub fn al(self, a: Al) -> Node {
        self.font(|f| f.al = a)
    }
    pub fn tab(self) -> Node {
        self.font(|f| f.tab = true)
    }
    pub fn gap(mut self, g: f32, under: f32) -> Node {
        if let K::Two { gap, under: u, .. } = &mut self.k {
            (*gap, *u) = (g, under);
        }
        self
    }
    /// Two: the first panel keeps this width.
    pub fn first(mut self, w: f32) -> Node {
        if let K::Two { first, .. } = &mut self.k {
            *first = w;
        }
        self
    }

    fn out_w(&self) -> f32 {
        self.m[0] + self.m[2]
    }
    fn in_w(&self) -> f32 {
        self.p[0] + self.p[2]
    }
    /// The width its content asks for (margins included).
    pub fn nat(&mut self, g: &Gfx) -> f32 {
        if let W::Px(w) = self.w {
            return w + self.out_w();
        }
        let inner = match &mut self.k {
            K::Text { runs, font, .. } => (Gfx::size(&g.lay(runs, font, f32::INFINITY)).0 + 0.01).ceil(),
            K::Draw { w, .. } => *w,
            K::Ctl { look, text, .. } => match look {
                Look::Switch => 40.0,
                Look::Primary => measure(g, text, MD, true).0.ceil() + 32.0,
                Look::Secondary => measure(g, text, MD, false).0.ceil() + 34.0,
                Look::Pill => measure(g, text, SM, true).0.ceil() + 26.0,
                Look::Tab => measure(g, text, MD, true).0.ceil() + 24.0,
                Look::Combo => measure(g, text, SM, false).0.ceil() + 46.0,
                Look::Input => 220.0,
                Look::Link => measure(g, text, SM, true).0.ceil() + 18.0,
                Look::Check => measure(g, text, MD, false).0.ceil() + 30.0,
                Look::Plain => self.kids.iter_mut().map(|k| k.nat(g)).fold(0.0, f32::max),
            },
            K::Row(gap) | K::Wrap(gap, _) => {
                let gap = *gap;
                let n = self.kids.len().max(1) as f32 - 1.0;
                self.kids.iter_mut().map(|k| k.nat(g)).sum::<f32>() + gap * n
            }
            K::Two { gap, .. } => {
                let gap = *gap;
                self.kids.iter_mut().map(|k| k.nat(g)).sum::<f32>() + gap
            }
            _ => self.kids.iter_mut().map(|k| k.nat(g)).fold(0.0, f32::max),
        };
        (inner + self.in_w()).min(self.max_w) + self.out_w()
    }
    /// Lays it out at (x, y) for the width `w` (margins included); returns its height (margins included).
    pub fn lay(&mut self, g: &Gfx, x: f32, y: f32, w: f32) -> f32 {
        let mut iw = (w - self.out_w()).max(0.0).min(self.max_w);
        if let W::Px(p) = self.w {
            iw = iw.min(p);
        } else if self.hug {
            iw = iw.min(self.nat(g) - self.out_w());
        }
        let (x, y) = (x + self.m[0], y + self.m[1]);
        let (cx, cy, cw) = (x + self.p[0], y + self.p[1], (iw - self.in_w()).max(0.0));
        let ch = match &mut self.k {
            K::Text { runs, font, lay, asked } => {
                if *asked != cw || lay.is_none() {
                    *lay = Some(g.lay(runs, font, cw));
                    *asked = cw;
                }
                if runs.iter().all(|r| r.text.is_empty()) { 0.0 } else { Gfx::size(lay.as_ref().unwrap()).1 }
            }
            K::Draw { h, .. } => *h,
            K::Ctl { look, .. } if *look != Look::Plain => match look {
                Look::Pill => 30.0,
                Look::Tab => 40.0,
                Look::Link | Look::Check => 28.0,
                _ => 36.0,
            },
            K::Col(gap) => {
                let gap = *gap;
                stack(&mut self.kids, g, cx, cy, cw, gap)
            }
            K::Ctl { .. } => stack(&mut self.kids, g, cx, cy, cw, 0.0),
            K::Row(gap) => {
                let gap = *gap;
                lay_row(&mut self.kids, g, cx, cy, cw, gap)
            }
            K::Wrap(gx, gy) => {
                let (gx, gy, mut px, mut py, mut rh) = (*gx, *gy, 0.0f32, 0.0f32, 0.0f32);
                for k in &mut self.kids {
                    let n = k.nat(g).min(cw);
                    if px > 0.0 && px + n > cw + 0.5 {
                        (px, py, rh) = (0.0, py + rh + gy, 0.0);
                    }
                    rh = rh.max(k.lay(g, cx + px, cy + py, n));
                    px += n + gx;
                }
                py + rh
            }
            K::Two { ratio, first, gap, under } => {
                let (ratio, first, gap, under) = (*ratio, *first, *gap, *under);
                if self.kids.len() < 2 || cw < under {
                    stack(&mut self.kids, g, cx, cy, cw, gap)
                } else {
                    let a = if first > 0.0 { first } else { ((cw - gap) * ratio).floor() };
                    pair(&mut self.kids, g, cx, cy, a, cw - gap - a, gap)
                }
            }
            K::Tiles(min, gap) => {
                let (min, gap) = (*min, *gap);
                let n = (((cw + gap) / (min + gap)).floor() as usize).clamp(1, self.kids.len().max(1));
                let tw = ((cw - gap * (n - 1) as f32) / n as f32).max(0.0);
                let mut py = 0.0;
                for (i, r) in self.kids.chunks_mut(n).enumerate() {
                    if i > 0 {
                        py += gap;
                    }
                    let h = r.iter_mut().enumerate().map(|(c, k)| k.lay(g, cx + c as f32 * (tw + gap), cy + py, tw)).fold(0.0, f32::max);
                    r.iter_mut().filter(|k| k.bg.is_some()).for_each(|k| k.r.h = h);
                    py += h;
                }
                py
            }
            K::Fit { ratio, min_rows, stacked_rows, under } => {
                let (ratio, least, most) = (*ratio, *min_rows, *stacked_rows);
                if cw < *under {
                    cut(&mut self.kids, most);
                    stack(&mut self.kids, g, cx, cy, cw, SP4)
                } else {
                    let a = ((cw - SP4) * ratio).floor();
                    let b = cw - SP4 - a;
                    let want = self.kids[0].lay(g, cx, cy, a);
                    let mut n = fit_len(&self.kids);
                    while n > least && self.kids[1].lay(g, cx + a + SP4, cy, b) > want + 1.0 {
                        n -= 1;
                        cut(&mut self.kids, n);
                    }
                    pair(&mut self.kids, g, cx, cy, a, b, SP4)
                }
            }
        };
        let h = (ch + self.p[1] + self.p[3] + if self.under { 1.0 } else { 0.0 }).max(self.min_h);
        self.r = R::new(x, y, iw, h);
        // a row's or a control's content sits in the middle of a taller box
        if h > ch + self.p[1] + self.p[3] + 1.5 && matches!(self.k, K::Row(_)) {
            let d = ((h - self.p[1] - self.p[3] - ch) / 2.0).floor();
            self.kids.iter_mut().for_each(|k| k.shift(0.0, d));
        }
        h + self.m[1] + self.m[3]
    }
    pub fn shift(&mut self, dx: f32, dy: f32) {
        self.r.x += dx;
        self.r.y += dy;
        self.kids.iter_mut().for_each(|k| k.shift(dx, dy));
    }
    /// Every node, parents first; `f` returns false to leave a branch out.
    pub fn walk<'n>(&'n self, f: &mut dyn FnMut(&'n Node) -> bool) {
        if f(self) {
            self.kids.iter().for_each(|k| k.walk(f));
        }
    }
    pub fn words(&self) -> String {
        match &self.k {
            K::Text { runs, .. } => runs.iter().map(|r| r.text.as_str()).collect(),
            K::Ctl { text, .. } => text.clone(),
            _ => String::new(),
        }
    }
    /// The width a one-line text needs, when it is cut.
    pub fn cut_by(&self, g: &Gfx) -> Option<f32> {
        match &self.k {
            K::Text { runs, font, .. } if !font.wrap => {
                let need = Gfx::size(&g.lay(runs, font, f32::INFINITY)).0;
                (need > self.r.w + 0.6).then_some(need)
            }
            K::Ctl { text, look, .. } if !matches!(look, Look::Switch | Look::Plain | Look::Input) => {
                let need = measure(g, text, MD, false).0;
                (need > self.r.w).then_some(need)
            }
            _ => None,
        }
    }
}
fn fit_list(kids: &mut [Node]) -> Option<&mut Node> {
    kids.iter_mut().find_map(|k| if k.tag == "fit" { Some(k) } else { fit_list(&mut k.kids) })
}
fn fit_len(kids: &[Node]) -> usize {
    kids.iter().map(|k| if k.tag == "fit" { k.kids.len() } else { fit_len(&k.kids) }).sum()
}
fn cut(kids: &mut [Node], n: usize) {
    if let Some(l) = fit_list(kids) {
        l.kids.truncate(n);
        if let Some(k) = l.kids.last_mut() {
            k.under = false;
        }
    }
}
fn stack(kids: &mut [Node], g: &Gfx, x: f32, y: f32, w: f32, gap: f32) -> f32 {
    let mut h = 0.0;
    for (i, k) in kids.iter_mut().enumerate() {
        if i > 0 {
            h += gap;
        }
        h += k.lay(g, x, y + h, w);
    }
    h
}
/// Side by side, both as tall as the taller one.
fn pair(kids: &mut [Node], g: &Gfx, x: f32, y: f32, a: f32, b: f32, gap: f32) -> f32 {
    let h = kids[0].lay(g, x, y, a).max(kids[1].lay(g, x + a + gap, y, b));
    for k in &mut kids[..2] {
        if k.bg.is_some() {
            k.r.h = h - k.m[1] - k.m[3];
        }
    }
    h
}
fn lay_row(kids: &mut [Node], g: &Gfx, x: f32, y: f32, w: f32, gap: f32) -> f32 {
    let gaps = gap * (kids.len().max(1) - 1) as f32;
    let mut ws: Vec<f32> = kids.iter_mut().map(|k| if matches!(k.w, W::Star(_)) { 0.0 } else { k.nat(g) }).collect();
    let stars: f32 = kids.iter().map(|k| if let W::Star(s) = k.w { s } else { 0.0 }).sum();
    let left = w - gaps - ws.iter().sum::<f32>();
    if stars > 0.0 {
        for (k, kw) in kids.iter().zip(&mut ws) {
            if let W::Star(s) = k.w {
                *kw = (left * s / stars).max(0.0);
            }
        }
    } else if left < 0.0 {
        // too narrow: the widest one gives way
        if let Some(i) = (0..ws.len()).max_by(|a, b| ws[*a].total_cmp(&ws[*b])) {
            ws[i] = (ws[i] + left).max(0.0);
        }
    }
    let (mut px, mut h) = (x, 0.0f32);
    let mut hs = Vec::new();
    for (k, kw) in kids.iter_mut().zip(&ws) {
        let kh = k.lay(g, px, y, *kw);
        hs.push(kh);
        h = h.max(kh);
        px += kw + gap;
    }
    for (k, kh) in kids.iter_mut().zip(hs) {
        if k.vc && kh < h {
            k.shift(0.0, ((h - kh) / 2.0).floor());
        }
    }
    h
}

// ---------- painting ----------

/// What the pointer and the keyboard are on.
#[derive(Default, Clone)]
pub struct Now {
    pub hover: String,
    pub down: String,
    pub focus: String,
    pub mouse: Option<(f32, f32)>,
    /// the marked text of the field typed in: from, and the cursor (in characters)
    pub sel: (usize, usize),
}
/// The first `n` characters.
pub fn head(t: &str, n: usize) -> &str {
    t.char_indices().nth(n).map_or(t, |(i, _)| &t[..i])
}
pub fn number_of(of: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}
impl Node {
    /// Every box that shows something, and a number for what it shows: two pages differ where these do.
    /// None: it cannot be told (a drawing that does not say what it is drawn from).
    pub fn looks(&self, out: &mut Vec<(R, Option<u64>)>) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut shows = self.bg.is_some() || self.line.is_some() || self.under;
        (self.bg, self.line, self.rad.to_bits(), self.under).hash(&mut h);
        match &self.k {
            K::Text { runs, font, .. } => {
                shows = true;
                runs.iter().for_each(|r| (&r.text, r.strong, r.role).hash(&mut h));
                (font.size.to_bits(), font.role, font.strong, font.wrap, font.al as u8, font.tab, self.p[0].to_bits(), self.p[1].to_bits()).hash(&mut h);
            }
            K::Ctl { look, text, on } => {
                shows = true;
                (*look as u8, text, on, self.off).hash(&mut h);
            }
            K::Draw { .. } => {
                shows = true;
                self.same.hash(&mut h);
            }
            _ => {}
        }
        if shows && self.tag != "orb" && self.tag != "key" {
            out.push((self.r, if matches!(self.k, K::Draw { .. }) && self.same == 0 { None } else { Some(h.finish()) }));
        }
        self.kids.iter().for_each(|k| k.looks(out));
    }
    pub fn walk_mut(&mut self, f: &mut dyn FnMut(&mut Node)) {
        f(self);
        self.kids.iter_mut().for_each(|k| k.walk_mut(f));
    }
    pub fn paint(&self, c: &Canvas, view: R, now: &Now) {
        // (what moves is laid over the page: src/app/window/orbit.rs)
        if self.tag == "orb" || self.tag == "key" || !self.r.meets(&view.grown(6.0)) && self.r.h > 0.0 {
            return;
        }
        let r = self.r;
        if let Some(b) = self.bg {
            // a whole box that can be pressed
            let b = if self.act.is_some() && matches!(self.k, K::Col(_)) && !self.id.is_empty() && !self.off { if now.down == self.id { C::S3 } else if now.hover == self.id { C::S2 } else { b } } else { b };
            if self.rad > 0.0 { c.round(r, self.rad, b) } else { c.fill(r, b) }
        }
        let (over, down) = (!self.id.is_empty() && now.hover == self.id && !self.off, !self.id.is_empty() && now.down == self.id && !self.off);
        match &self.k {
            K::Text { runs, font, lay: Some(l), .. } => {
                if runs.iter().any(|x| x.role.is_some()) {
                    let mut at = 0;
                    for x in runs {
                        let n = x.text.encode_utf16().count() as u32;
                        if let Some(role) = x.role {
                            let b = c.b(role, 1.0).clone();
                            // (a run's own colour needs its own brush: the shared one changes with the next call)
                            unsafe {
                                if let Ok(own) = c.rt.CreateSolidColorBrush(&b.GetColor(), None) {
                                    let _ = l.SetDrawingEffect(&own, DWRITE_TEXT_RANGE { startPosition: at, length: n });
                                }
                            }
                        }
                        at += n;
                    }
                }
                c.layout(l, r.x + self.p[0], r.y + self.p[1], font.role);
            }
            K::Draw { f, .. } => {
                let at = now.mouse.filter(|_| self.hover).filter(|(x, y)| r.has(*x, *y)).map(|(x, y)| (x - r.x, y - r.y));
                f(c, r, at);
            }
            K::Ctl { look: Look::Input, text, .. } if now.focus == self.id => {
                // the cursor stays in sight in a long text
                let at = |n: usize| 12.0 + measure(c.g, head(text, n), MD, false).0;
                let shift = (at(now.sel.1) - (r.w - 14.0)).max(0.0);
                self.control(c, Look::Input, text, false, over, down, shift);
                let (a, b) = (at(now.sel.0.min(now.sel.1)), at(now.sel.0.max(now.sel.1)));
                c.clip(R::new(r.x + 1.0, r.y, r.w - 2.0, r.h), || {
                    if b > a {
                        c.fill_a(R::new(r.x + a - shift, r.y + 6.0, b - a, r.h - 12.0), C::Acc, 0.3);
                    }
                    c.fill(R::new((r.x + at(now.sel.1) - shift).round(), r.y + 7.0, 1.0, r.h - 14.0), C::T1);
                });
            }
            K::Ctl { look, text, on } => self.control(c, *look, text, *on, over, down, 0.0),
            _ => {}
        }
        for k in &self.kids {
            k.paint(c, view, now);
        }
        if let Some(l) = self.line {
            c.frame(r, self.rad, l, 1.0);
        }
        if self.under {
            c.fill(R::new(r.x, r.bottom() - 1.0, r.w, 1.0), C::Line);
        }
        if self.act.is_some() && !self.id.is_empty() && now.focus == self.id {
            let o = R::new(r.x - 3.0, r.y - 3.0, r.w + 6.0, r.h + 6.0);
            let o = if let K::Ctl { look: Look::Switch, .. } = self.k { R::new(r.x - 3.0, r.y + 5.0, 46.0, 26.0) } else { o };
            c.frame(o, if self.rad > 0.0 { self.rad + 3.0 } else { 7.0 }, C::Acc, 2.0);
        }
    }
    fn control(&self, c: &Canvas, look: Look, t: &str, on: bool, over: bool, down: bool, shift: f32) {
        let r = self.r;
        let mid = |t: &str, size: f32, role: C, strong: bool, dx: f32| {
            let l = c.word(t, size, strong);
            let (w, h) = Gfx::size(&l);
            c.layout(&l, (r.x + (r.w - w) / 2.0 + dx).max(r.x + 2.0), r.y + (r.h - h) / 2.0, role);
        };
        match look {
            Look::Primary => {
                let b = if down { R::new(r.x + r.w * 0.01, r.y + 0.4, r.w * 0.98, r.h - 0.8) } else { r };
                c.round_a(b, 4.0, if self.off { C::S3 } else { C::Acc }, if over { 0.9 } else { 1.0 });
                mid(t, MD, if self.off { C::T2 } else { C::OnAcc }, true, 0.0);
            }
            Look::Secondary | Look::Combo | Look::Input => {
                c.round(r, 4.0, if look == Look::Input { C::S1 } else if over { C::S3 } else { C::S2 });
                c.frame(r, 4.0, C::Ctrl, 1.0);
                let role = if self.off { C::T2 } else { C::T1 };
                match look {
                    Look::Secondary => mid(t, MD, role, false, 0.0),
                    _ => {
                        let l = c.word(t, if look == Look::Combo { SM } else { MD }, false);
                        c.clip(R::new(r.x, r.y, r.w - if look == Look::Combo { 26.0 } else { 6.0 }, r.h), || c.layout(&l, r.x + 12.0 - shift, r.y + (r.h - Gfx::size(&l).1) / 2.0, role));
                        if look == Look::Combo {
                            let (x, y) = (r.right() - 18.0, r.y + r.h / 2.0 - 2.0);
                            c.poly(&[(x - 4.0, y), (x, y + 4.0), (x + 4.0, y)], C::T2, 1.5);
                        }
                    }
                }
            }
            Look::Switch => {
                let t = R::new(r.x, r.y + (r.h - 20.0) / 2.0, 40.0, 20.0);
                c.round(t, 10.0, if on && !self.off { C::Acc } else { C::S1 });
                c.frame(t, 10.0, if self.off { C::Line } else if on { C::Acc } else if over { C::T2 } else { C::Ctrl }, 1.0);
                c.dot(if on { t.right() - 10.0 } else { t.x + 10.0 }, t.y + 10.0, 6.0, if self.off { C::Ctrl } else if on { C::OnAcc } else { C::T2 });
            }
            Look::Pill => {
                c.round(r, 4.0, if on { C::Acc } else { C::S2 });
                c.frame(r, 4.0, if on { C::Acc } else if over { C::T2 } else { C::Ctrl }, 1.0);
                mid(t, SM, if on { C::OnAcc } else { C::T1 }, true, 0.0);
            }
            Look::Tab => {
                if over || on {
                    c.round(R::new(r.x, r.y + 4.0, r.w, r.h - 8.0), 4.0, C::S2);
                }
                mid(t, MD, if on || over { C::T1 } else { C::T2 }, on, 0.0);
            }
            Look::Link => {
                if over {
                    c.round(r, 4.0, C::S2);
                }
                mid(t, SM, if self.off { C::T2 } else { C::Acc }, true, 0.0);
            }
            Look::Check => {
                let b = R::new(r.x, r.y + (r.h - 18.0) / 2.0, 18.0, 18.0);
                c.round(b, 3.0, if on { C::Acc } else { C::S1 });
                c.frame(b, 3.0, if on { C::Acc } else if over { C::T2 } else { C::Ctrl }, 1.0);
                if on {
                    c.poly(&[(b.x + 4.5, b.y + 9.3), (b.x + 7.6, b.y + 12.2), (b.x + 13.5, b.y + 6.0)], C::OnAcc, 2.0);
                }
                let l = c.word(t, MD, false);
                c.layout(&l, r.x + 28.0, r.y + (r.h - Gfx::size(&l).1) / 2.0, C::T1);
            }
            Look::Plain => {
                if over {
                    c.round(R::new(r.x - 4.0, r.y, r.w + 8.0, r.h), 4.0, C::S2);
                }
            }
        }
    }
}

// ---------- the pieces every page uses ----------

/// A card: white panel, its heading, its parts.
pub fn card(title: &str, body: Vec<Node>) -> Node {
    let mut v = Vec::new();
    if !title.is_empty() {
        v.push(text(title, MD, C::T1).strong().head(2).bot(SP3));
    }
    v.extend(body);
    col(v).bg(C::S1).rad(8.0).pad(SP5, SP4, SP5, SP5)
}
/// A status in one word with its dot.
pub fn state_tag(role: C, word: &str) -> Node {
    let t = if matches!(role, C::Acc | C::Bad | C::Warn) { role } else { C::T1 };
    row(SP2, vec![dot(if role == C::Watch { C::Pc } else { role }, 8.0).mid().m(0.0, 2.0, 0.0, 0.0), text(word, SM, t).strong().one().mid()])
}
/// A status in a rounded tag.
pub fn chip(role: C, word: &str) -> Node {
    state_tag(role, word).pad(8.0, 2.0, 8.0, 2.0).bg(C::S2).rad(10.0)
}
pub fn empty(head: &str, body: &str) -> Node {
    col(vec![text(head, MD, C::T1).strong(), text(body, SM, C::T2)]).m(0.0, SP2, 0.0, SP2)
}
/// Name, what it does, and its switch at the right.
pub fn setting(id: &str, name: &str, desc: &str, on: bool, off: bool, act: impl Fn(&mut super::App, bool) + 'static) -> Node {
    let sw = ctl(Look::Switch, id, name, move |a| act(a, !on)).on(on).off(off);
    row(SP4, vec![col(vec![text(name, MD, C::T1).strong(), text(desc, SM, C::T2)]).star().mid(), sw]).bot(SP3)
}
