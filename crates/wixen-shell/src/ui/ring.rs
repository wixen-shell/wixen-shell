//! A thicker border around the focused window (`general:border_size`): a click-through layered
//! window placed right above it in the z-order, drawing a ring around its visible frame,
//! concentric with its rounded corners. It slides to the next window when the focus changes,
//! with a motion blur (`general:border_blur`): fading copies along its recent path, as
//! `pointer_blur` does for the pointer.

use std::collections::VecDeque;
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::anim::AnimSpec;
use wixen_core::geom::Rect;

use super::pointer_blur::Canvas;
use crate::sys::win::Win;

/// Colour (0xRRGGBB), thickness and inner corner radius, in physical pixels.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Style {
    pub color: u32,
    pub thickness: i32,
    pub radius: i32,
    /// Motion blur: how far, in thicknesses, the ring must travel within the trail for it to
    /// show (0: no blur).
    pub blur: f64,
}

/// A row run of a ring picture: row, first and past-the-end column, alpha (0..=255).
type Run = (i32, i32, i32, u32);
/// A ring picture's width, height and style, and its opaque pixels as runs.
type Sprite = ((i32, i32, Style), Vec<Run>);

/// How far back in time the blur reaches.
const TRAIL: Duration = Duration::from_millis(40);
/// Opacity of the copy right behind the ring.
const PEAK: f64 = 0.6;
/// How much the ring fades halfway through a slide to the next window (0 to 1).
const SLIDE_DIP: f64 = 1.0;
/// The most copies drawn in one frame: past it they spread apart and show as separate rings.
const MAX_COPIES: f64 = 512.0;
/// Fixed-point unit of the optical depth the copies add up (see `smear`).
const DEPTH_ONE: f64 = 1024.0;
/// The depth past which no light gets through (opaque).
const DEPTH_MAX: i32 = 8 * 1024;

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

/// Where the ring comes from when its window changed: the rect it was shown at (slide), or
/// nowhere (fade in).
struct Motion {
    from: Option<Rect>,
    start: Instant,
}

#[derive(Default)]
pub struct Ring {
    hwnd: Option<HWND>,
    canvas: Option<Canvas>,
    target: Option<Win>,
    motion: Option<Motion>,
    /// Frame rect, opacity and style last shown (None: hidden).
    shown: Option<(Rect, u8, Style)>,
    /// Canvas content: the ring of that size and style.
    painted: Option<(i32, i32, Style)>,
    /// Always on top (above an always-on-top window or an overlay).
    topmost: bool,
    /// Recent frame rects (motion blur), oldest first.
    trail: VecDeque<(Rect, Instant)>,
    /// The last picture shown had blur copies: the next one is painted again.
    blurred: bool,
    /// The ring's opaque pixels for one size and style: the blur copies are drawn from them.
    sprite: Option<Sprite>,
    /// `smear`'s depth buffer, kept between frames.
    acc: Vec<i32>,
}

impl Ring {
    /// Ring `target` in `style`, or hide it. A new window: the ring slides there from where it
    /// was shown, or fades in. Returns true while it is moving.
    pub fn update(&mut self, target: Option<Target>, style: Style, spec: AnimSpec) -> bool {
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
            self.motion = Some(Motion {
                from: self.shown.map(|s| s.0),
                start: Instant::now(),
            });
        }
        let (rect, alpha, done) = match &self.motion {
            Some(m) => {
                let elapsed = m.start.elapsed().as_secs_f64() * 1000.0;
                let (p, done) = spec.progress(elapsed);
                match m.from {
                    // Faintest halfway through the slide's time (not its path: an ease-out curve
                    // covers most of it at once), opaque again on arrival.
                    Some(from) => {
                        let time = if done {
                            1.0
                        } else {
                            (elapsed / spec.duration_ms).clamp(0.0, 1.0)
                        };
                        let dip = 1.0 - SLIDE_DIP * (time * std::f64::consts::PI).sin();
                        (Rect::lerp(&from, &frame, p), (dip * 255.0).round() as u8, done)
                    }
                    None => (frame, (p.clamp(0.0, 1.0) * 255.0).round() as u8, done),
                }
            }
            None => (frame, 255, true),
        };
        if done {
            self.motion = None;
        }
        let alpha = (alpha as u32 * opacity as u32 / 255) as u8;
        self.show(above, rect, alpha, style);
        // (The trail fades out after the ring stops.)
        !done || self.blurred
    }

    pub fn hide(&mut self) {
        self.target = None;
        self.motion = None;
        self.trail.clear();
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
        let now = Instant::now();
        if style.blur > 0.0 {
            if self.trail.back().is_none_or(|(r, _)| *r != frame) {
                self.trail.push_back((frame, now));
            }
            while self.trail.len() > 1 && self.trail.front().is_some_and(|(_, at)| now - *at > TRAIL) {
                self.trail.pop_front();
            }
        } else {
            self.trail.clear();
        }
        let copies = copies(&self.trail, now, style.thickness, style.blur);
        if copies.is_empty() && !self.blurred && self.shown == Some((frame, alpha, style)) {
            return;
        }
        let t = style.thickness;
        let (x, y, w, h) = (frame.x - t, frame.y - t, frame.w + 2 * t, frame.h + 2 * t);
        if w > 16384 || h > 16384 {
            return;
        }
        if !copies.is_empty() {
            self.show_blurred(hwnd, Rect::new(x, y, w, h), &copies, alpha, style);
            self.shown = Some((frame, alpha, style));
            return;
        }
        let repaint = self.painted != Some((w, h, style)) || self.blurred;
        self.blurred = false;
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

    /// Show the ring at `outer` (its whole picture) over its fading `copies` (centres, opacity).
    fn show_blurred(&mut self, hwnd: HWND, outer: Rect, copies: &[(f64, f64, f64)], alpha: u8, style: Style) {
        let (w, h) = (outer.w, outer.h);
        if self.sprite.as_ref().is_none_or(|(key, _)| *key != (w, h, style)) {
            let mut runs: Vec<Run> = Vec::new();
            ring_pixels(w, h, style, |x, y, p| match runs.last_mut() {
                Some(r) if r.0 == y && r.2 == x && r.3 == p >> 24 => r.2 = x + 1,
                _ => runs.push((y, x, x + 1, p >> 24)),
            });
            self.sprite = Some(((w, h, style), runs));
        }
        // Each copy's top-left corner, then the picture holding them all.
        let corners: Vec<(i32, i32, u32)> = copies
            .iter()
            .map(|&(cx, cy, f)| {
                let x = (cx - w as f64 / 2.0).round() as i32;
                let y = (cy - h as f64 / 2.0).round() as i32;
                (x, y, (f * 256.0) as u32)
            })
            .chain([(outer.x, outer.y, 256)])
            .collect();
        let (x0, y0) = corners
            .iter()
            .fold((i32::MAX, i32::MAX), |m, c| (m.0.min(c.0), m.1.min(c.1)));
        let (x1, y1) = corners
            .iter()
            .fold((i32::MIN, i32::MIN), |m, c| (m.0.max(c.0), m.1.max(c.1)));
        let (bw, bh) = (x1 - x0 + w, y1 - y0 + h);
        if bw > 16384 || bh > 16384 {
            return;
        }
        if self.canvas.as_ref().is_none_or(|c| c.w < bw || c.h < bh) {
            let (cw, ch) = self.canvas.as_ref().map_or((0, 0), |c| (c.w, c.h));
            let grow = |v: i32, had: i32| had.max((v + 127) / 128 * 128);
            self.canvas = unsafe { Canvas::new(grow(bw, cw), grow(bh, ch)) };
        }
        let (Some(cv), Some((_, sprite))) = (self.canvas.as_mut(), self.sprite.as_ref()) else {
            return;
        };
        let corners: Vec<(i32, i32, u32)> = corners.iter().map(|&(x, y, f)| (x - x0, y - y0, f)).collect();
        let stride = cv.w as usize;
        smear(
            cv.pixels(),
            stride,
            bw,
            bh,
            &mut self.acc,
            sprite,
            &corners,
            style.color,
        );
        self.painted = None;
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&POINT { x: x0, y: y0 }),
                Some(&SIZE { cx: bw, cy: bh }),
                Some(cv.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        };
        if ok && self.shown.is_none() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.blurred = true;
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

/// -ln(1 - k / 65280) in `DEPTH_ONE` units, for k = a copy's opacity (0..=256) x a pixel's
/// alpha (0..=255): the optical depth that pixel of that copy adds.
fn depth_table() -> &'static [i32] {
    static TABLE: OnceLock<Vec<i32>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=65280)
            .map(|k| {
                let through = 1.0 - k as f64 / 65280.0;
                (-through.ln() * DEPTH_ONE).round().min(DEPTH_MAX as f64) as i32
            })
            .collect()
    })
}

/// Draw `copies` of a ring (its `runs`, at each top-left corner with an opacity in 1/256) in
/// `px` (`w` x `h`, `stride` pixels a row, all of it overwritten), as layering them one over the
/// other would. Being of one colour, they only add up their optical depth (-ln of the light let
/// through): one add and one subtract per run in `acc`, then a running sum along each row. Dense
/// copies cost little this way, where blending each pixel of each copy took 20 ms a frame.
#[allow(clippy::too_many_arguments)]
fn smear(
    px: &mut [u32],
    stride: usize,
    w: i32,
    h: i32,
    acc: &mut Vec<i32>,
    runs: &[Run],
    copies: &[(i32, i32, u32)],
    color: u32,
) {
    let (w, h) = (w as usize, h as usize);
    let aw = w + 1;
    acc.clear();
    acc.resize(aw * h, 0);
    let table = depth_table();
    for &(ox, oy, f) in copies {
        for &(y, x0, x1, a) in runs {
            let d = table[(f.min(256) * a) as usize];
            if d > 0 {
                let row = (oy + y) as usize * aw;
                acc[row + (ox + x0) as usize] += d;
                acc[row + (ox + x1) as usize] -= d;
            }
        }
    }
    // The premultiplied pixel for each depth.
    let pixel: Vec<u32> = (0..=DEPTH_MAX)
        .map(|d| {
            let a = if d >= DEPTH_MAX {
                1.0
            } else {
                1.0 - (-(d as f64) / DEPTH_ONE).exp()
            };
            let ch = |shift: u32| (((color >> shift) & 0xFF) as f64 * a).round() as u32;
            ((a * 255.0).round() as u32) << 24 | ch(16) << 16 | ch(8) << 8 | ch(0)
        })
        .collect();
    for (row, sums) in px.chunks_mut(stride).zip(acc.chunks(aw)).take(h) {
        let mut depth = 0;
        for (p, &d) in row[..w].iter_mut().zip(sums) {
            depth += d;
            *p = pixel[depth.clamp(0, DEPTH_MAX) as usize];
        }
    }
}

/// Paint the ring in `px` (premultiplied BGRA, `stride` pixels a row), the rest cleared.
fn paint(px: &mut [u32], stride: usize, w: i32, h: i32, s: Style) {
    for row in px.chunks_mut(stride).take(h as usize) {
        row[..w as usize].fill(0);
    }
    ring_pixels(w, h, s, |x, y, p| px[y as usize * stride + x as usize] = p);
}

/// The blur copies along `trail` (frame rects, oldest first) at `now`: centre and opacity of each,
/// oldest first, half a thickness apart so that they merge into a smear, each faint enough for the
/// overlapping ones to add up to the fading opacity. None while the ring has travelled less than
/// `min_path` thicknesses.
fn copies(trail: &VecDeque<(Rect, Instant)>, now: Instant, thickness: i32, min_path: f64) -> Vec<(f64, f64, f64)> {
    let centre = |r: &Rect| (r.x as f64 + r.w as f64 / 2.0, r.y as f64 + r.h as f64 / 2.0);
    // Newest first: (centre, age in ms).
    let pts: Vec<((f64, f64), f64)> = trail
        .iter()
        .rev()
        .map(|(r, at)| (centre(r), (now - *at).as_secs_f64() * 1000.0))
        .collect();
    let len: f64 = pts
        .windows(2)
        .map(|p| (p[1].0 .0 - p[0].0 .0).hypot(p[1].0 .1 - p[0].0 .1))
        .sum();
    let t = thickness.max(1) as f64;
    if len < min_path * t {
        return Vec::new();
    }
    let step = (t / 2.0).max(1.0).max(len / MAX_COPIES);
    // How many copies cover a point of a side across the motion.
    let overlap = t / step;
    let trail_ms = TRAIL.as_secs_f64() * 1000.0;
    let mut out = Vec::new();
    let mut d = step;
    let mut walked = 0.0;
    for seg in pts.windows(2) {
        let ((ax, ay), a_age) = seg[0];
        let ((bx, by), b_age) = seg[1];
        let seg_len = (bx - ax).hypot(by - ay);
        while seg_len > 0.0 && d <= walked + seg_len {
            let k = (d - walked) / seg_len;
            let age = a_age + (b_age - a_age) * k;
            let target = PEAK * (1.0 - age / trail_ms).clamp(0.0, 1.0);
            let f = if overlap > 1.0 {
                1.0 - (1.0 - target).powf(1.0 / overlap)
            } else {
                target
            };
            if f * 256.0 >= 1.0 {
                out.push((ax + (bx - ax) * k, ay + (by - ay) * k, f));
            }
            d += step;
        }
        walked += seg_len;
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::pointer_blur::mul;

    #[test]
    fn ring_is_solid_outside_the_frame_and_empty_inside() {
        let s = Style {
            color: 0xFF0000,
            thickness: 3,
            radius: 8,
            blur: 0.0,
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

    #[test]
    fn blur_copies_fade_along_the_path_and_only_when_moving() {
        let now = Instant::now();
        let at = |ms: u64| now - Duration::from_millis(ms);
        let r = |x: i32| Rect::new(x, 0, 100, 60);
        // Barely moved: no copies.
        let still: VecDeque<_> = [(r(0), at(20)), (r(4), at(0))].into();
        assert!(copies(&still, now, 3, 2.0).is_empty());
        // ...unless the blur is as sensitive as can be.
        assert!(!copies(&still, now, 3, 1.0).is_empty());
        // 60 px in 20 ms: copies behind the ring, oldest (faintest) first.
        let fast: VecDeque<_> = [(r(0), at(20)), (r(60), at(0))].into();
        let c = copies(&fast, now, 3, 2.0);
        assert!(c.len() >= 20);
        assert!(c.windows(2).all(|p| p[0].2 <= p[1].2 && p[0].0 < p[1].0));
        assert!(c.iter().all(|p| p.0 < 110.0 && p.2 <= PEAK));
    }

    #[test]
    fn smear_matches_layering_the_copies() {
        let s = Style {
            color: 0x3080FF,
            thickness: 3,
            radius: 4,
            blur: 2.0,
        };
        let (w, h) = (40, 30);
        let mut pixels = Vec::new();
        ring_pixels(w, h, s, |x, y, p| pixels.push((x, y, p)));
        let runs: Vec<Run> = pixels.iter().map(|&(x, y, p)| (y, x, x + 1, p >> 24)).collect();
        let copies = [(0, 0, 40), (2, 1, 90), (4, 2, 256)];
        let (bw, bh) = (w + 4, h + 2);
        let mut got = vec![0u32; (bw * bh) as usize];
        smear(&mut got, bw as usize, bw, bh, &mut Vec::new(), &runs, &copies, s.color);
        let mut want = vec![0u32; (bw * bh) as usize];
        for &(ox, oy, f) in &copies {
            for &(x, y, p) in &pixels {
                let p = if f >= 256 { p } else { mul(p, f) };
                let d = &mut want[((oy + y) * bw + ox + x) as usize];
                let sa = p >> 24;
                *d = p + mul(*d, 256 - sa - (sa >> 7));
            }
        }
        for (g, w) in got.iter().zip(&want) {
            for shift in [0, 8, 16, 24] {
                let (a, b) = ((g >> shift) & 0xFF, (w >> shift) & 0xFF);
                assert!(a.abs_diff(b) <= 3, "{g:08x} vs {w:08x}");
            }
        }
    }
}
