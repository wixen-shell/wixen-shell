//! `decoration:dim_inactive` / `dim_behind_floating`: a click-through, semi-transparent black veil placed right above
//! each inactive window in the z-order. (During animations the overlay draws the same effect.)
//! With `dim_blur`, it also blurs that window.

use std::collections::HashMap;
use std::sync::Once;
use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use crate::sys::win::Win;
use crate::ui::pane::Backdrop;

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: w!("WixenDim"),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// A veil, fading to `to` from `from` since `start` (None: from its next frame).
struct Veil {
    h: HWND,
    corners: u32,
    from: u8,
    to: u8,
    shown: u8,
    start: Option<Instant>,
    rect: Rect,
    /// What it shows if it blurs: the window under it, blurred and darkened.
    back: Option<Backdrop>,
}

#[derive(Default)]
pub struct Dimmer {
    veils: HashMap<Win, Veil>,
    look: VeilLook,
}

/// How dark (0-255) a veil makes its window, and how blurred (pixels at 100 % scaling, 0: not).
#[derive(Clone, Copy, Default, PartialEq)]
pub struct VeilLook {
    pub dark: u8,
    pub blur: i32,
}

impl VeilLook {
    /// The opacity of the veil's window, once there: one that blurs hides the window under it, and
    /// is dark by itself.
    fn opacity(self) -> u8 {
        if self.blur > 0 {
            255
        } else {
            self.dark
        }
    }
}

impl Dimmer {
    /// Veil exactly `targets` (window, visible frame, its DWM corner preference: 0 Windows',
    /// 1 square, 2 round, 3 small round) with that `look`, fading in; the other veils
    /// fade out, at once if their window is no longer there (closed, minimized, parked, or about
    /// to be: `shown` false, its workspace hidden).
    pub fn update(&mut self, targets: &[(Win, Rect, u32)], look: VeilLook, shown: impl Fn(Win) -> bool) {
        register();
        if self.look != look {
            // (The configuration changed: other windows, or other visuals.)
            if self.look.blur > 0 || look.blur > 0 {
                self.veils.drain().for_each(|(_, v)| destroy(v));
            }
            self.look = look;
        }
        let keep: Vec<Win> = targets.iter().map(|(w, _, _)| *w).collect();
        let gone: Vec<Win> = self.veils.keys().filter(|w| !keep.contains(w)).copied().collect();
        for w in gone {
            let v = &self.veils[&w];
            let there =
                shown(w) && w.exists() && w.is_visible() && !w.is_minimized() && w.frame_rect().intersects(&v.rect);
            if there {
                self.fade(w, 0);
            } else if let Some(v) = self.veils.remove(&w) {
                destroy(v);
            }
        }
        for (w, r, corners) in targets {
            let v = self.veils.entry(*w).or_insert_with(|| unsafe {
                let mut ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                if look.blur > 0 {
                    ex |= WS_EX_NOREDIRECTIONBITMAP;
                }
                let h = CreateWindowExW(
                    ex,
                    w!("WixenDim"),
                    w!("Wixen-Shell dim"),
                    WS_POPUP,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    None,
                    None,
                    GetModuleHandleW(None).ok().map(|h| h.into()),
                    None,
                )
                .unwrap_or_default();
                // (A layered window shows nothing until its opacity is set.)
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA);
                let back = (look.blur > 0 && !h.is_invalid())
                    .then(|| Backdrop::new(h).and_then(|b| b.darken(look.dark as f32 / 255.0).map(|_| b)));
                Veil {
                    h,
                    corners: u32::MAX,
                    from: 0,
                    to: 0,
                    shown: 0,
                    start: None,
                    rect: Rect::default(),
                    back: back.and_then(|b| b.inspect_err(|e| tracing::warn!("dim: cannot blur: {e}")).ok()),
                }
            });
            let h = v.h;
            if h.is_invalid() {
                continue;
            }
            // The corners of the window under it: Windows' own are round for a window, square for
            // a popup like the veil.
            let corners = if *corners == 0 { 2 } else { *corners };
            if v.corners != corners {
                crate::sys::win::set_corner_preference(Win::from_hwnd(h), corners);
                v.corners = corners;
            }
            if let Some(b) = &mut v.back {
                // (Again on a monitor of another scaling.)
                let _ = b.set_blur(look.blur);
            }
            v.rect = *r;
            unsafe {
                // Right above the target: "insert after" the window currently above it.
                let above = GetWindow(w.hwnd(), GW_HWNDPREV)
                    .ok()
                    .filter(|p| *p != h && !p.is_invalid());
                let after = above.unwrap_or(HWND_TOP);
                let _ = SetWindowPos(h, Some(after), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            self.fade(*w, look.opacity());
        }
    }

    /// Start `w`'s veil fading to `to` from where it is (unless already going there).
    fn fade(&mut self, w: Win, to: u8) {
        if let Some(v) = self.veils.get_mut(&w).filter(|v| v.to != to) {
            v.from = v.shown;
            v.to = to;
            v.start = None;
        }
    }

    /// Some veil is fading (frames to draw).
    pub fn fading(&self) -> bool {
        self.veils.values().any(|v| v.shown != v.to)
    }

    /// Advance the fades (one animation frame); veils faded out are destroyed.
    pub fn tick(&mut self) {
        let mut out = Vec::new();
        for (w, v) in self.veils.iter_mut().filter(|(_, v)| v.shown != v.to) {
            let (progress, done) = super::ring::fade_progress(*v.start.get_or_insert_with(Instant::now));
            v.shown = if done {
                v.to
            } else {
                (v.from as f64 + (v.to as f64 - v.from as f64) * progress).round() as u8
            };
            if v.shown == 0 && v.to == 0 {
                out.push(*w);
                continue;
            }
            unsafe {
                let _ = SetLayeredWindowAttributes(v.h, COLORREF(0), v.shown, LWA_ALPHA);
            }
        }
        for v in out.iter().filter_map(|w| self.veils.remove(w)) {
            destroy(v);
        }
    }

    /// target window -> (veil window, its opacity now), for the overlay to draw the veils during
    /// animations.
    pub fn veils(&self) -> HashMap<Win, (Win, u8)> {
        self.veils
            .iter()
            .filter(|(_, v)| !v.h.is_invalid())
            .map(|(w, v)| (*w, (Win::from_hwnd(v.h), v.shown)))
            .collect()
    }
}

fn destroy(veil: Veil) {
    // (Before its window.)
    drop(veil.back);
    if !veil.h.is_invalid() {
        unsafe {
            let _ = DestroyWindow(veil.h);
        }
    }
}

impl Drop for Dimmer {
    fn drop(&mut self) {
        for (_, v) in self.veils.drain() {
            destroy(v);
        }
    }
}
