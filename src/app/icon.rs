//! The Paceline mark (ui/app.ico, built by ui/build-icon.mjs) for the tray and the window; with a dot while an update waits.
use std::sync::OnceLock;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static ICO: &[u8] = include_bytes!("../../ui/app.ico");

/// The picture nearest to `px` in the file, as an icon of that size.
pub fn mark(px: i32) -> HICON {
    let n = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
    let at = |i: usize| {
        let e = &ICO[6 + i * 16..22 + i * 16];
        let w = if e[0] == 0 { 256 } else { e[0] as i32 };
        (w, u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize, u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize)
    };
    // the smallest one that is not smaller, else the largest
    let (_, len, off) = (0..n).map(at).filter(|x| x.0 >= px).min_by_key(|x| x.0).or_else(|| (0..n).map(at).max_by_key(|x| x.0)).unwrap();
    unsafe { CreateIconFromResourceEx(ICO[off..].as_ptr(), len as u32, 1, 0x0003_0000, px, px, LR_DEFAULTCOLOR) }
}

/// The tray's two icons, made once each.
pub fn tray(dot: bool) -> HICON {
    static PLAIN: OnceLock<usize> = OnceLock::new();
    static DOT: OnceLock<usize> = OnceLock::new();
    let px = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) * 2; // twice: Windows scales it down, also on a second screen
    let plain = *PLAIN.get_or_init(|| mark(px) as usize) as HICON;
    if !dot {
        return plain;
    }
    *DOT.get_or_init(|| unsafe { with_dot(plain, px) as usize }) as HICON
}

/// The tray's icon at 32 px on a light and on a dark taskbar, side by side: BGRX pixels, their width and height (for --render).
pub fn picture(dot: bool) -> (Vec<u8>, usize, usize) {
    const T: i32 = 48;
    let mut px = vec![0u8; (T * T * 8) as usize];
    for (i, back) in [0xeeeeeeu32, 0x202020].into_iter().enumerate() {
        let mut tile = [back; (T * T) as usize];
        unsafe {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: T, biHeight: -T, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if !bmp.is_null() {
                let was = SelectObject(dc, bmp);
                let buf = std::slice::from_raw_parts_mut(bits as *mut u32, tile.len());
                buf.copy_from_slice(&tile);
                DrawIconEx(dc, 8, 8, tray(dot), 32, 32, 0, std::ptr::null_mut(), DI_NORMAL);
                GdiFlush();
                tile.copy_from_slice(buf);
                SelectObject(dc, was);
                DeleteObject(bmp);
            }
            DeleteDC(dc);
        }
        for (k, v) in tile.iter().enumerate() {
            let at = ((k as i32 / T * 2 + i as i32) * T + k as i32 % T) as usize * 4;
            px[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    (px, (2 * T) as usize, T as usize)
}

/// A dot with a white ring in the lower right corner.
unsafe fn with_dot(plain: HICON, px: i32) -> HICON {
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: px, biHeight: -px, biPlanes: 1, biBitCount: 32, ..std::mem::zeroed() };
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
    if bmp.is_null() {
        DeleteDC(dc);
        return plain;
    }
    let was = SelectObject(dc, bmp);
    DrawIconEx(dc, 0, 0, plain, px, px, 0, std::ptr::null_mut(), DI_NORMAL);
    GdiFlush();
    let buf = std::slice::from_raw_parts_mut(bits as *mut u32, (px * px) as usize);
    let (c, k) = (px as f64 * 24.5 / 32.0, px as f64 / 32.0);
    for (i, p) in buf.iter_mut().enumerate() {
        let d = (((i as i32 % px) as f64 + 0.5 - c).powi(2) + ((i as i32 / px) as f64 + 0.5 - c).powi(2)).sqrt();
        for (r, rgb) in [(7.5 * k, 0xffffffu32), (5.5 * k, 0xc2185b)] {
            let a = (r - d + 0.5).clamp(0.0, 1.0);
            let mix = |s: u32| ((*p >> s & 255) as f64 * (1.0 - a) + if s == 24 { 255.0 } else { (rgb >> s & 255) as f64 } * a).round() as u32;
            *p = mix(24) << 24 | mix(16) << 16 | mix(8) << 8 | mix(0);
        }
    }
    SelectObject(dc, was);
    let mask = CreateBitmap(px, px, 1, 1, std::ptr::null());
    let ii = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: bmp };
    let ic = CreateIconIndirect(&ii);
    DeleteObject(mask);
    DeleteObject(bmp);
    DeleteDC(dc);
    if ic.is_null() { plain } else { ic }
}
