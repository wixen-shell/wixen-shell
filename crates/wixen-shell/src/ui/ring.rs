//! A thicker border around the focused window (`general:active_border` above 1), a glow around it
//! (`general:active_border_glow`), or both: a
//! click-through layered window placed right above it in the z-order, drawing a ring around its
//! visible frame, concentric with its rounded corners. It fades in quickly on the next window when the focus
//! changes.
//!
//! It is painted once, as small as can be: Windows' compositor stretches it to the window's size.
//! (Painted at each new size, it made one frame out of three late on a slow computer.)

use std::time::{Duration, Instant};

use windows::core::{w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::{ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use super::gfx;
use super::pane::{Look, Pane};
use crate::sys::win::Win;
use crate::sys::win32;

/// Colour (0xRRGGBB), thickness, inner corner radius and width of the glow around it (0: none),
/// in physical pixels.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Style {
    pub color: u32,
    pub thickness: i32,
    pub radius: i32,
    pub glow: i32,
}

impl Style {
    /// How far the picture goes past the window's frame.
    fn margin(&self) -> i32 {
        self.thickness + self.glow
    }

    /// Side of the picture's corners: past them, its sides are straight.
    fn corner(&self) -> i32 {
        self.margin() + self.radius + 1
    }
}

/// Opacity of the glow against the ring; it fades to 0 at its outer edge.
const GLOW: f64 = 0.6;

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
    /// Shows the ring in the style last painted (None: it cannot).
    pane: Option<Pane>,
    painted: Option<Style>,
    target: Option<Win>,
    /// When the ring's fade in on its window started (None: done).
    fade_start: Option<Instant>,
    /// Frame rect, opacity and style last shown (None: hidden).
    shown: Option<(Rect, u8, Style)>,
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
        }) = target.filter(|t| style.margin() > 0 && !t.frame.is_empty())
        else {
            self.hide();
            return false;
        };
        if self.target != Some(window) {
            self.target = Some(window);
            self.fade_start = Some(Instant::now());
            // It could not be drawn (a driver update?): tried again.
            if self.pane.is_none() {
                self.painted = None;
            }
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
        self.paint(hwnd, style);
        if self.shown == Some((frame, alpha, style)) {
            return;
        }
        let m = style.margin();
        let (x, y, w, h) = (frame.x - m, frame.y - m, frame.w + 2 * m, frame.h + 2 * m);
        super::fade::set_opacity(hwnd, alpha as f32);
        unsafe {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(hwnd, None, x, y, w, h, flags);
        }
        self.shown = Some((frame, alpha, style));
    }

    /// Have the window show the ring in `style`.
    fn paint(&mut self, hwnd: HWND, style: Style) {
        let gone = self.pane.as_ref().is_some_and(Pane::gone);
        if self.painted == Some(style) && !gone {
            return;
        }
        // Another colour: in its place.
        let color = style.color;
        let same_shape = self.painted.is_some_and(|s| Style { color, ..s } == style);
        if let Some(pane) = self.pane.as_ref().filter(|_| same_shape && !gone) {
            if fill(pane, style).is_ok() {
                self.painted = Some(style);
                return;
            }
        }
        // (Before the next one: a window has one at a time.)
        if let Some(p) = self.pane.take() {
            p.lost();
        }
        self.pane = draw(hwnd, style)
            .inspect_err(|e| tracing::warn!("ring: cannot draw it: {e}"))
            .ok();
        self.painted = Some(style);
    }

    fn window(&mut self) -> Option<HWND> {
        if self.hwnd.is_none() {
            win32::register_class(w!("WixenRing"), Some(wndproc));
            let ex =
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
            let title = w!("Wixen-Shell focus ring");
            self.hwnd = win32::popup(ex, w!("WixenRing"), title, Rect::new(0, 0, 1, 1)).ok();
        }
        self.hwnd
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // (Before its window.)
        self.pane = None;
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
/// rounded rect (radius + thickness), outside the inner one (the window's frame); past the outer
/// one, the glow.
fn coverage(x: i32, y: i32, w: i32, h: i32, s: Style) -> f64 {
    let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
    // Distance to the picture's rect shrunk by `d` on each side.
    let distance = |d: i32, r: i32| {
        let d = d as f64;
        rounded_rect_distance(px - d, py - d, w as f64 - 2.0 * d, h as f64 - 2.0 * d, r as f64)
    };
    let outer = distance(s.glow, s.radius + s.thickness);
    let inner = distance(s.margin(), s.radius);
    let within = (0.5 - outer).clamp(0.0, 1.0);
    let ring = (within - (0.5 - inner).clamp(0.0, 1.0)).max(0.0);
    if s.glow == 0 {
        return ring;
    }
    let fall = (1.0 - outer.max(0.0) / s.glow as f64).max(0.0);
    ring + (1.0 - within) * GLOW * fall * fall
}

/// The smallest ring in `s`, `size` pixels a side (premultiplied BGRA): its four corners, and one
/// pixel of each side between them.
fn picture(s: Style) -> (i32, Vec<u8>) {
    let size = 2 * s.corner() + 1;
    let mut px = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let a = coverage(x, y, size, size, s);
            let ch = |shift: u32| (((s.color >> shift) & 0xFF) as f64 * a).round() as u8;
            px.extend([ch(0), ch(8), ch(16), (255.0 * a).round() as u8]);
        }
    }
    (size, px)
}

/// The ring in `style` on `hwnd`, at any size.
fn draw(hwnd: HWND, style: Style) -> Result<Pane> {
    let size = 2 * style.corner() + 1;
    let pane = Pane::new(hwnd, (size, size), Look::default())?;
    fill(&pane, style)?;
    pane.stretch(style.corner())?;
    Ok(pane)
}

/// The picture of the ring in `style` on its `pane`.
fn fill(pane: &Pane, style: Style) -> Result<()> {
    let (size, px) = picture(style);
    let rt: ID2D1RenderTarget = pane.rt.clone().into();
    // SAFETY: drawing calls on our own target.
    unsafe {
        rt.BeginDraw();
        rt.Clear(None);
        if let Some(b) = gfx::bitmap(&rt, size as u32, &px) {
            rt.DrawBitmap(&b, None, 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
        }
        rt.EndDraw(None, None)?;
    }
    pane.present()
}

/// The quick fade in of the focused window's border (this ring, or Windows' 1 px border turning
/// to the accent colour): eased progress since `start`, and whether it is over.
pub fn fade_progress(start: Instant) -> (f64, bool) {
    let t = (start.elapsed().as_secs_f64() / FADE.as_secs_f64()).min(1.0);
    // Ease out: most of the fade at once.
    (1.0 - (1.0 - t) * (1.0 - t), t >= 1.0)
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
            glow: 0,
        };
        let (w, h) = (100, 60);
        // The middle of each side: solid ring, then the window.
        assert_eq!(coverage(1, 30, w, h, s), 1.0);
        assert_eq!(coverage(50, 1, w, h, s), 1.0);
        assert_eq!(coverage(3, 30, w, h, s), 0.0);
        assert_eq!(coverage(50, 50, w, h, s), 0.0);
        // The very corner of the picture is outside the rounded ring.
        assert_eq!(coverage(0, 0, w, h, s), 0.0);
    }

    #[test]
    fn the_small_picture_can_be_stretched_to_any_size() {
        for (thickness, radius, glow) in [(3, 8, 0), (3, 8, 12), (0, 0, 10), (5, 4, 60)] {
            let s = Style {
                color: 0xFF8000,
                thickness,
                radius,
                glow,
            };
            let (size, px) = picture(s);
            let at = |x: i32, y: i32| &px[((y * size + x) * 4) as usize..][..4];
            let c = s.corner();
            // What is stretched has the same on either side.
            assert!((0..size).all(|i| at(c - 1, i) == at(c, i) && at(c + 1, i) == at(c, i)));
            assert!((0..size).all(|i| at(i, c - 1) == at(i, c) && at(i, c + 1) == at(i, c)));
            // The same corner as that of a ring at its full size, then the window.
            for y in 0..c {
                for x in 0..c {
                    let full = coverage(x, y, 900, 700, s);
                    assert_eq!(at(x, y)[3], (255.0 * full).round() as u8);
                }
            }
            assert_eq!(at(c, c), [0; 4]);
        }
        let (size, px) = picture(Style {
            color: 0xFF8000,
            thickness: 3,
            radius: 8,
            glow: 0,
        });
        assert_eq!(px[((size / 2 * size + 1) * 4) as usize..][..4], [0, 0x80, 0xFF, 0xFF]);
    }

    #[test]
    fn another_colour_is_painted_in_its_place() {
        use windows::core::Interface;
        // (Never shown.)
        let mut ring = Ring::default();
        let h = ring.window().unwrap();
        let style = |color, thickness| Style {
            color,
            thickness,
            radius: 8,
            glow: 12,
        };
        let pane = |ring: &Ring| ring.pane.as_ref().unwrap().rt.as_raw();
        ring.paint(h, style(0xFF0000, 2));
        let first = pane(&ring);
        ring.paint(h, style(0x00FF00, 2));
        assert_eq!((pane(&ring), ring.painted), (first, Some(style(0x00FF00, 2))));
        // Another shape: afresh.
        ring.paint(h, style(0x00FF00, 5));
        assert_eq!(ring.painted, Some(style(0x00FF00, 5)));
        assert!(ring.pane.is_some());
    }

    #[test]
    fn glow_fades_outwards_and_stays_out_of_the_window() {
        let s = Style {
            color: 0xFF0000,
            thickness: 3,
            radius: 8,
            glow: 10,
        };
        let (w, h) = (120, 80);
        let row: Vec<f64> = (0..20).map(|x| coverage(x, 40, w, h, s)).collect();
        assert!(row[0] > 0.0 && row[0] < 0.01);
        assert!(row[..11].windows(2).all(|p| p[0] < p[1]));
        assert_eq!(row[10..13], [1.0; 3]);
        assert!(row[13..].iter().all(|a| *a == 0.0));
        // Without a ring, it starts at the window's edge.
        let s = Style { thickness: 0, ..s };
        let row: Vec<f64> = (0..20).map(|x| coverage(x, 40, w, h, s)).collect();
        assert!(row[..10].windows(2).all(|p| p[0] < p[1]));
        assert!(row[9] > 0.5 && row[9] < GLOW);
        assert!(row[10..].iter().all(|a| *a == 0.0));
    }
}
