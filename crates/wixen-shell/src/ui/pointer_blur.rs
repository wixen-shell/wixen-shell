//! A motion blur for the mouse pointer (`wixen:pointer_blur`): while it moves fast, fading copies
//! of the current pointer are drawn along its recent path, in a click-through layered window.
//!
//! Ported from the Windhawk mod Pointer Afterimage Motion Blur by sidlikesgrapess (Unlicense):
//! the same copy spacing and alpha math. Not ported: hiding the real pointer when very fast (it
//! swaps the system cursors, which would undo the Breeze ones) and the window above the Start menu.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetObjectW, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateEventW, SetEvent, INFINITE};
use windows::Win32::UI::WindowsAndMessaging::*;

/// How far back in time the blur reaches.
const TRAIL: Duration = Duration::from_millis(25);
/// Opacity right behind the pointer.
const PEAK: f64 = 0.5;
/// The most copies spread along the path in one frame: enough to keep them a pixel or two apart
/// on a long jump (a warp), where sparser ones show as separate sharp pointers.
const MAX_COPIES: f64 = 1000.0;
/// How many pixels of path a copy covers, for a 32 px pointer (the overlap correction).
const COVER_PX: f64 = 10.0;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// `wixen:pointer_blur_sensitivity`: the path, in pointer widths, travelled within the trail
/// below which no blur shows (an f64's bits).
static MIN_PATH: AtomicU64 = AtomicU64::new(0);
/// The render thread waits for a move (the hook then wakes it).
static IDLE: AtomicBool = AtomicBool::new(false);
/// Its wake-up event (a HANDLE).
static WAKE: AtomicIsize = AtomicIsize::new(0);
/// Recent pointer positions, oldest first.
static PATH: Mutex<VecDeque<(i32, i32, Instant)>> = Mutex::new(VecDeque::new());

pub fn set_enabled(on: bool, min_path: f64) {
    MIN_PATH.store(min_path.to_bits(), Ordering::Relaxed);
    ENABLED.store(on, Ordering::Relaxed);
    if on {
        static START: Once = Once::new();
        START.call_once(|| {
            let _ = std::thread::Builder::new().name("wixen-pointer-blur".into()).spawn(run);
        });
    } else {
        path().clear();
    }
}

/// From the mouse hook: the pointer moved to (`x`, `y`).
pub fn moved(x: i32, y: i32) {
    add(&[(x, y, Instant::now())], false);
}

/// Wixen-Shell put the pointer from `from` to `to` (`wixen:warp_cursor`): drawn as a very fast
/// swipe, the trail starting at `from`.
pub fn warped(from: (i32, i32), to: (i32, i32)) {
    let now = Instant::now();
    let start = now.checked_sub(TRAIL * 4 / 5).unwrap_or(now);
    add(&[(from.0, from.1, start), (to.0, to.1, now)], true);
}

/// Append `samples` to the path (after emptying it when `fresh`) and wake the render thread.
fn add(samples: &[(i32, i32, Instant)], fresh: bool) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    {
        let mut p = path();
        if fresh {
            p.clear();
        }
        p.extend(samples);
        while p.len() > 512 {
            p.pop_front();
        }
    }
    if IDLE.swap(false, Ordering::AcqRel) {
        unsafe {
            let _ = SetEvent(HANDLE(WAKE.load(Ordering::Acquire) as _));
        }
    }
}

fn path() -> std::sync::MutexGuard<'static, VecDeque<(i32, i32, Instant)>> {
    PATH.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(h, msg, wp, lp)
}

/// The pointer's picture, premultiplied BGRA, with its hot spot.
struct Sprite {
    w: i32,
    h: i32,
    hx: i32,
    hy: i32,
    px: Vec<u32>,
}

/// A grow-only 32-bit DIB selected in a memory DC, `w` pixels a row.
pub(crate) struct Canvas {
    pub(crate) dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub(crate) w: i32,
    pub(crate) h: i32,
}

impl Canvas {
    pub(crate) unsafe fn new(w: i32, h: i32) -> Option<Canvas> {
        let dc = CreateCompatibleDC(None);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let old = SelectObject(dc, bmp.into());
        Some(Canvas {
            dc,
            bmp,
            old,
            bits: bits as *mut u32,
            w,
            h,
        })
    }

    pub(crate) fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The picture of cursor `c`: drawn on black and on white, which gives its alpha (inverting
/// cursors come out white).
unsafe fn grab(c: HCURSOR) -> Option<Sprite> {
    let icon = HICON(c.0);
    let mut ii = ICONINFO::default();
    GetIconInfo(icon, &mut ii).ok()?;
    let mut bm = BITMAP::default();
    let colour = !ii.hbmColor.is_invalid();
    let src = if colour { ii.hbmColor } else { ii.hbmMask };
    GetObjectW(
        src.into(),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut _ as _),
    );
    for b in [ii.hbmColor, ii.hbmMask] {
        if !b.is_invalid() {
            let _ = DeleteObject(b.into());
        }
    }
    let (w, h) = (bm.bmWidth, if colour { bm.bmHeight } else { bm.bmHeight / 2 });
    if !(1..=256).contains(&w) || !(1..=256).contains(&h) {
        return None;
    }
    let mut canvas = Canvas::new(w, h)?;
    let mut draw = |bg: u32| {
        canvas.pixels().fill(bg);
        let _ = DrawIconEx(canvas.dc, 0, 0, icon, w, h, 0, None, DI_NORMAL);
        canvas.pixels().to_vec()
    };
    let (black, white) = (draw(0), draw(0x00FF_FFFF));
    let px = black
        .iter()
        .zip(&white)
        .map(|(&b, &wh)| {
            let ch = |p: u32, s: u32| (p >> s) & 0xFF;
            let a = [0, 8, 16]
                .iter()
                .map(|&s| 255 - (ch(wh, s) as i32 - ch(b, s) as i32).clamp(0, 255))
                .sum::<i32>() as u32
                / 3;
            // On black, the colour is already premultiplied.
            (a << 24) | (ch(b, 16).min(a) << 16) | (ch(b, 8).min(a) << 8) | ch(b, 0).min(a)
        })
        .collect();
    Some(Sprite {
        w,
        h,
        hx: ii.xHotspot as i32,
        hy: ii.yHotspot as i32,
        px,
    })
}

/// Each byte of `p` times `f` / 256 (`f` up to 256).
pub(crate) fn mul(p: u32, f: u32) -> u32 {
    ((((p & 0x00FF_00FF) * f) >> 8) & 0x00FF_00FF) | ((((p >> 8) & 0x00FF_00FF) * f) & 0xFF00_FF00)
}

/// Where the copies go (top-left corner of each, screen) and their alpha, along `pts` (oldest
/// first) at `now`. Empty when the pointer is too slow: the blur would sit under it.
fn copies(pts: &[(i32, i32, Instant)], now: Instant, sp: &Sprite, min_path: f64) -> Vec<(i32, i32, f64)> {
    let dist = |a: &(i32, i32, Instant), b: &(i32, i32, Instant)| {
        (((b.0 - a.0) as f64).powi(2) + ((b.1 - a.1) as f64).powi(2)).sqrt()
    };
    let total: f64 = pts.windows(2).map(|p| dist(&p[0], &p[1])).sum();
    if total < sp.w as f64 * min_path {
        return Vec::new();
    }
    // Dense, faint copies read as a smooth blur; about cover / step of them overlap at each
    // point, and layered they add up to the target opacity when each has 1 - (1 - target)^(1 / overlap).
    let step = (total / MAX_COPIES).max(1.0);
    let overlap = COVER_PX * sp.w as f64 / 32.0 / step;
    let trail = TRAIL.as_secs_f64();
    let mut out = Vec::new();
    for p in pts.windows(2) {
        let (a, b) = (&p[0], &p[1]);
        let d = dist(a, b);
        if d < 0.5 {
            continue;
        }
        let k = ((d / step) as i32).max(1);
        for c in 0..k {
            let t = c as f64 / k as f64;
            let at =
                now.saturating_duration_since(a.2).as_secs_f64() - b.2.saturating_duration_since(a.2).as_secs_f64() * t;
            let age = at / trail;
            if age >= 1.0 {
                continue;
            }
            let target = PEAK * (1.0 - age * age);
            let alpha = if overlap > 1.0 {
                1.0 - (1.0 - target).powf(1.0 / overlap)
            } else {
                target
            };
            if alpha * 255.0 >= 0.5 {
                let x = (a.0 as f64 + (b.0 - a.0) as f64 * t).round() as i32 - sp.hx;
                let y = (a.1 as f64 + (b.1 - a.1) as f64 * t).round() as i32 - sp.hy;
                out.push((x, y, alpha.min(1.0)));
            }
        }
    }
    out
}

/// Blend the copies into `canvas` (grown as needed) and show them in `hwnd`. False when there
/// is nothing to show.
unsafe fn draw(hwnd: HWND, canvas: &mut Option<Canvas>, sp: &Sprite, cs: &[(i32, i32, f64)]) -> bool {
    if cs.is_empty() {
        return false;
    }
    let (x0, y0) = cs
        .iter()
        .fold((i32::MAX, i32::MAX), |m, c| (m.0.min(c.0), m.1.min(c.1)));
    let (x1, y1) = cs
        .iter()
        .fold((i32::MIN, i32::MIN), |m, c| (m.0.max(c.0), m.1.max(c.1)));
    let (w, h) = (x1 - x0 + sp.w, y1 - y0 + sp.h);
    if w > 4096 || h > 4096 {
        return false;
    }
    if canvas.as_ref().is_none_or(|c| c.w < w || c.h < h) {
        let (cw, ch) = canvas.as_ref().map_or((0, 0), |c| (c.w, c.h));
        let grow = |v: i32, had: i32| had.max((v + 127) / 128 * 128);
        *canvas = Canvas::new(grow(w, cw), grow(h, ch));
    }
    let Some(cv) = canvas.as_mut() else {
        return false;
    };
    let stride = cv.w as usize;
    let px = cv.pixels();
    for row in px.chunks_mut(stride).take(h as usize) {
        row[..w as usize].fill(0);
    }
    for &(cx, cy, alpha) in cs {
        let f = (alpha * 256.0) as u32;
        let (ox, oy) = ((cx - x0) as usize, (cy - y0) as usize);
        for sy in 0..sp.h as usize {
            let src = &sp.px[sy * sp.w as usize..][..sp.w as usize];
            let dst = &mut px[(oy + sy) * stride + ox..][..sp.w as usize];
            for (d, &s) in dst.iter_mut().zip(src) {
                if s != 0 {
                    let s = mul(s, f);
                    let sa = s >> 24;
                    *d = s + mul(*d, 256 - sa - (sa >> 7));
                }
            }
        }
    }
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    UpdateLayeredWindow(
        hwnd,
        None,
        Some(&POINT { x: x0, y: y0 }),
        Some(&SIZE { cx: w, cy: h }),
        Some(cv.dc),
        Some(&POINT::default()),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    )
    .is_ok()
}

fn run() {
    unsafe {
        let Ok(wake) = CreateEventW(None, false, false, None) else {
            return;
        };
        WAKE.store(wake.0 as isize, Ordering::Release);
        let inst = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            lpszClassName: w!("WixenPointerBlur"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            w!("WixenPointerBlur"),
            w!("Wixen-Shell pointer blur"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(inst),
            None,
        ) else {
            return;
        };
        let mut canvas: Option<Canvas> = None;
        // The last pointer picture, forgotten after each burst (SetSystemCursor changes the
        // picture of a cursor, not its handle).
        let mut sprite: Option<(isize, Sprite)> = None;
        let (mut shown, mut paused) = (false, false);
        loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let now = Instant::now();
            let pts: Vec<_> = {
                let mut p = path();
                while p.front().is_some_and(|s| now.duration_since(s.2) > TRAIL) {
                    p.pop_front();
                }
                p.iter().copied().collect()
            };
            if pts.is_empty() {
                if shown {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    shown = false;
                }
                sprite = None;
                IDLE.store(true, Ordering::Release);
                if path().is_empty() {
                    MsgWaitForMultipleObjects(Some(&[wake]), false, INFINITE, QS_ALLINPUT);
                }
                IDLE.store(false, Ordering::Release);
                paused = crate::sys::win::foreground().is_some_and(|w| w.covers_monitor_fullscreen());
                continue;
            }
            let mut ci = CURSORINFO {
                cbSize: std::mem::size_of::<CURSORINFO>() as u32,
                ..Default::default()
            };
            let cursor = (!paused
                && GetCursorInfo(&mut ci).is_ok()
                && ci.flags.0 & CURSOR_SHOWING.0 != 0
                && !ci.hCursor.is_invalid())
            .then_some(ci.hCursor);
            if let Some(c) = cursor {
                if sprite.as_ref().is_none_or(|s| s.0 != c.0 as isize) {
                    sprite = grab(c).map(|s| (c.0 as isize, s));
                }
            }
            let on = match (cursor, &sprite) {
                (Some(_), Some((_, sp))) => draw(
                    hwnd,
                    &mut canvas,
                    sp,
                    &copies(&pts, now, sp, f64::from_bits(MIN_PATH.load(Ordering::Relaxed))),
                ),
                _ => false,
            };
            if on && !shown {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            } else if !on && shown {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            shown = on;
            crate::compositor::wait_vblank();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite() -> Sprite {
        Sprite {
            w: 32,
            h: 32,
            hx: 0,
            hy: 0,
            px: vec![0xFF00_0000; 32 * 32],
        }
    }

    #[test]
    fn slow_pointer_draws_only_when_sensitive() {
        let t = Instant::now();
        let pts = [(0, 0, t), (20, 0, t + Duration::from_millis(10))];
        let at = t + Duration::from_millis(10);
        assert!(copies(&pts, at, &sprite(), 1.0).is_empty());
        assert!(!copies(&pts, at, &sprite(), 0.35).is_empty());
    }

    #[test]
    fn fast_pointer_fades_toward_the_tail() {
        let t = Instant::now();
        let pts = [(0, 0, t), (200, 0, t + Duration::from_millis(20))];
        let cs = copies(&pts, t + Duration::from_millis(20), &sprite(), 1.0);
        assert!(cs.len() > 10);
        assert!(cs.iter().all(|c| c.2 > 0.0 && c.2 <= PEAK));
        assert!(cs.first().unwrap().2 < cs.last().unwrap().2);
    }

    #[test]
    fn mul_scales_each_byte() {
        assert_eq!(mul(0xFF80_4020, 256), 0xFF80_4020);
        assert_eq!(mul(0xFF80_4020, 128), 0x7F40_2010);
        assert_eq!(mul(0xFFFF_FFFF, 0), 0);
    }
}
