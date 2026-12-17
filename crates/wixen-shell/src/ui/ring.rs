//! A thicker border around the focused window (`general:active_border` above 1): a
//! click-through layered window placed right above it in the z-order, drawing a ring around its
//! visible frame, concentric with its rounded corners. It fades in quickly on the next window when the focus
//! changes.

use std::sync::Once;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use super::pointer_blur::Canvas;
use crate::sys::win::Win;

/// Colour (0xRRGGBB), thickness and inner corner radius, in physical pixels.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Style {
    pub color: u32,
    pub thickness: i32,
    pub radius: i32,
}

/// How long the ring takes to fade in on a new window.
const FADE: Duration = Duration::from_millis(120);

/// What to ring: `window`'s visible `frame`, drawn right above `above` in the z-order (the
/// window itself, or the overlay drawing it during an animation) at `opacity`.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub window: Win,
    pub frame: Rect,
    pub above: Win,
    pub opacity: u8,
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

#[derive(Default)]
pub struct Ring {
    hwnd: Option<HWND>,
    canvas: Option<Canvas>,
    target: Option<Win>,
    /// When the ring's fade in on its window started (None: done).
    fade_start: Option<Instant>,
    /// Frame rect, opacity and style last shown (None: hidden).
    shown: Option<(Rect, u8, Style)>,
    /// Canvas content: the ring of that size and style.
    painted: Option<(i32, i32, Style)>,
    /// Always on top (above an always-on-top window or an overlay).
    topmost: bool,
}

impl Ring {
    /// Ring `target` in `style`, or hide it; on a new window the ring fades in. Returns true
    /// while it is fading.
    pub fn update(&mut self, target: Option<Target>, style: Style) -> bool {
        let Some(Target {
            window,
            frame,
            above,
            opacity,
        }) = target.filter(|t| style.thickness > 0 && !t.frame.is_empty())
        else {
            self.hide();
            return false;
        };
        if self.target != Some(window) {
            self.target = Some(window);
            self.fade_start = Some(Instant::now());
        }
        let (eased, done) = self.fade_start.map_or((1.0, true), fade_progress);
        if done {
            self.fade_start = None;
        }
        self.show(above, frame, (eased * opacity as f64).round() as u8, style);
        !done
    }

    pub fn hide(&mut self) {
        self.target = None;
        self.fade_start = None;
        if self.shown.take().is_some() {
            if let Some(h) = self.hwnd {
                unsafe {
                    let _ = ShowWindow(h, SW_HIDE);
                }
            }
        }
    }

    fn show(&mut self, anchor: Win, frame: Rect, alpha: u8, style: Style) {
        let Some(hwnd) = self.window() else {
            return;
        };
        unsafe {
            // In the same band as its anchor: placed after a window of the other band, it would
            // not leave its own (or would take that band's place for good).
            let topmost = anchor.ex_style().contains(WS_EX_TOPMOST);
            if topmost != self.topmost {
                let band = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
                let _ = SetWindowPos(hwnd, Some(band), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                self.topmost = topmost;
            }
            // Right above its anchor: "insert after" the window currently above it.
            let above = GetWindow(anchor.hwnd(), GW_HWNDPREV).ok().filter(|p| !p.is_invalid());
            if above != Some(hwnd) {
                let _ = SetWindowPos(
                    hwnd,
                    Some(above.unwrap_or(HWND_TOP)),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        if self.shown == Some((frame, alpha, style)) {
            return;
        }
        let t = style.thickness;
        let (x, y, w, h) = (frame.x - t, frame.y - t, frame.w + 2 * t, frame.h + 2 * t);
        if w > 16384 || h > 16384 {
            return;
        }
        let repaint = self.painted != Some((w, h, style));
        if repaint {
            if self.canvas.as_ref().is_none_or(|c| c.w < w || c.h < h) {
                let (cw, ch) = self.canvas.as_ref().map_or((0, 0), |c| (c.w, c.h));
                let grow = |v: i32, had: i32| had.max((v + 127) / 128 * 128);
                self.canvas = unsafe { Canvas::new(grow(w, cw), grow(h, ch)) };
            }
            let Some(cv) = self.canvas.as_mut() else {
                return;
            };
            let stride = cv.w as usize;
            paint(&mut cv.pixels()[..stride * h as usize], stride, w, h, style);
            self.painted = Some((w, h, style));
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let src = self.canvas.as_ref().filter(|_| repaint).map(|c| c.dc);
        let ok = unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&POINT { x, y }),
                Some(&SIZE { cx: w, cy: h }),
                src,
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        };
        if !ok {
            self.painted = None;
            return;
        }
        if self.shown.is_none() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.shown = Some((frame, alpha, style));
    }

    fn window(&mut self) -> Option<HWND> {
        if self.hwnd.is_none() {
            static REGISTER: Once = Once::new();
            unsafe {
                let inst = GetModuleHandleW(None).unwrap_or_default().into();
                REGISTER.call_once(|| {
                    let wc = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(wndproc),
                        hInstance: inst,
                        lpszClassName: w!("WixenRing"),
                        ..Default::default()
                    };
                    RegisterClassExW(&wc);
                });
                self.hwnd = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("WixenRing"),
                    w!("Wixen-Shell focus ring"),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    Some(inst),
                    None,
                )
                .ok();
            }
        }
        self.hwnd
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        if let Some(h) = self.hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }
}

/// Signed distance from (`px`, `py`) to a rounded rect (`w` x `h` at the origin, corner radius
/// `r`): negative inside.
fn rounded_rect_distance(px: f64, py: f64, w: f64, h: f64, r: f64) -> f64 {
    let (hw, hh) = (w / 2.0, h / 2.0);
    let qx = (px - hw).abs() - hw + r;
    let qy = (py - hh).abs() - hh + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Ring coverage (0 to 1) of the pixel at (`x`, `y`) of a `w` x `h` picture: inside the outer
/// rounded rect (radius + thickness), outside the inner one (the window's frame).
fn coverage(x: i32, y: i32, w: i32, h: i32, s: Style) -> f64 {
    let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
    let t = s.thickness as f64;
    let r = s.radius as f64;
    let outer = rounded_rect_distance(px, py, w as f64, h as f64, r + t);
    let inner = rounded_rect_distance(px - t, py - t, w as f64 - 2.0 * t, h as f64 - 2.0 * t, r);
    ((0.5 - outer).clamp(0.0, 1.0) - (0.5 - inner).clamp(0.0, 1.0)).max(0.0)
}

/// The pixels of a `w` x `h` ring (x, y, premultiplied BGRA), the transparent ones left out:
/// only its band is computed.
fn ring_pixels(w: i32, h: i32, s: Style, mut put: impl FnMut(i32, i32, u32)) {
    let corner = s.thickness + s.radius + 1;
    let band = s.thickness + 1;
    for y in 0..h {
        let edge_row = y < corner || y >= h - corner;
        for x in 0..w {
            if !edge_row && x >= band && x < w - band {
                continue;
            }
            let a = coverage(x, y, w, h, s);
            if a > 0.0 {
                let ch = |shift: u32| (((s.color >> shift) & 0xFF) as f64 * a).round() as u32;
                put(
                    x,
                    y,
                    ((a * 255.0).round() as u32) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0),
                );
            }
        }
    }
}

/// The quick fade in of the focused window's border (this ring, or Windows' 1 px border turning
/// to the accent colour): eased progress since `start`, and whether it is over.
pub fn fade_progress(start: Instant) -> (f64, bool) {
    let t = (start.elapsed().as_secs_f64() / FADE.as_secs_f64()).min(1.0);
    // Ease out: most of the fade at once.
    (1.0 - (1.0 - t) * (1.0 - t), t >= 1.0)
}

/// Paint the ring in `px` (premultiplied BGRA, `stride` pixels a row), the rest cleared.
fn paint(px: &mut [u32], stride: usize, w: i32, h: i32, s: Style) {
    for row in px.chunks_mut(stride).take(h as usize) {
        row[..w as usize].fill(0);
    }
    ring_pixels(w, h, s, |x, y, p| px[y as usize * stride + x as usize] = p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_is_solid_outside_the_frame_and_empty_inside() {
        let s = Style {
            color: 0xFF0000,
            thickness: 3,
            radius: 8,
        };
        let (w, h) = (100, 60);
        // The middle of each side: solid ring, then the window.
        assert_eq!(coverage(1, 30, w, h, s), 1.0);
        assert_eq!(coverage(50, 1, w, h, s), 1.0);
        assert_eq!(coverage(3, 30, w, h, s), 0.0);
        assert_eq!(coverage(50, 50, w, h, s), 0.0);
        // The very corner of the picture is outside the rounded ring.
        assert_eq!(coverage(0, 0, w, h, s), 0.0);
        let mut px = vec![0xFFFF_FFFFu32; (w * h) as usize];
        paint(&mut px, w as usize, w, h, s);
        assert_eq!(px[(30 * w + 1) as usize], 0xFFFF_0000);
        assert_eq!(px[(30 * w + 50) as usize], 0);
    }
}
