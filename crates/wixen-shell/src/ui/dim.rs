//! Click-through, semi-transparent black veils. `decoration:dim_inactive`: one right above each
//! inactive window in the z-order. `dim_behind_floating`: one over a whole monitor, right above its
//! highest tiled window, that also blurs what is under it (`dim_blur`). (During animations the
//! overlay draws them.)

use std::collections::{HashMap, HashSet};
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
    look: VeilLook,
    /// What it shows if it blurs: what is under it, blurred and darkened.
    back: Option<Backdrop>,
}

/// What a veil covers: a window, or a whole monitor (its index).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum On {
    Window(Win),
    Monitor(usize),
}

/// A veil to show.
pub struct Target {
    pub on: On,
    /// The window it goes right above.
    pub above: Win,
    pub rect: Rect,
    /// DWM corner preference: 0 Windows', 1 square, 2 round, 3 small round.
    pub corners: u32,
    pub look: VeilLook,
}

#[derive(Default)]
pub struct Dimmer {
    veils: HashMap<On, Veil>,
}

/// How dark (0-255) a veil makes what is under it, and how blurred (pixels at 100 % scaling, 0: not).
#[derive(Clone, Copy, Default, PartialEq)]
pub struct VeilLook {
    pub dark: u8,
    pub blur: i32,
}

impl VeilLook {
    /// `strength`: 0 (no change) to 1 (black).
    pub fn new(strength: f64, blur: i32) -> Self {
        VeilLook {
            dark: (strength * 255.0).round() as u8,
            blur,
        }
    }

    /// The opacity of the veil's window, once there: one that blurs hides what is under it, and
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
    /// Show exactly the veils of `targets`, fading in; the others fade out, at once if their window
    /// is no longer there (closed, minimized, parked, or about to be: `shown` false, its workspace
    /// hidden).
    pub fn update(&mut self, targets: &[Target], shown: impl Fn(Win) -> bool) {
        register();
        let gone: Vec<On> = self
            .veils
            .keys()
            .filter(|on| !targets.iter().any(|t| t.on == **on))
            .copied()
            .collect();
        for on in gone {
            let there = match on {
                On::Window(w) => {
                    shown(w)
                        && w.exists()
                        && w.is_visible()
                        && !w.is_minimized()
                        && w.frame_rect().intersects(&self.veils[&on].rect)
                }
                On::Monitor(_) => true,
            };
            if there {
                self.fade(on, 0);
            } else if let Some(v) = self.veils.remove(&on) {
                destroy(v);
            }
        }
        for t in targets {
            let (r, look) = (t.rect, t.look);
            // (The configuration changed: another window, or other visuals.)
            let stale = |v: &Veil| v.look != look && (v.look.blur > 0 || look.blur > 0);
            if self.veils.get(&t.on).is_some_and(stale) {
                self.veils.remove(&t.on).into_iter().for_each(destroy);
            }
            let v = self.veils.entry(t.on).or_insert_with(|| unsafe {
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
                crate::sys::win::never_fullscreen(Win::from_hwnd(h));
                let back = (look.blur > 0 && !h.is_invalid()).then(|| {
                    Backdrop::new(h).and_then(|mut b| b.set_ground(Some((0, look.dark as f32 / 255.0))).map(|_| b))
                });
                Veil {
                    h,
                    corners: u32::MAX,
                    from: 0,
                    to: 0,
                    shown: 0,
                    start: None,
                    rect: Rect::default(),
                    look,
                    back: back.and_then(|b| b.inspect_err(|e| tracing::warn!("dim: cannot blur: {e}")).ok()),
                }
            });
            let h = v.h;
            if h.is_invalid() {
                continue;
            }
            // The corners of the window under it: Windows' own are round for a window, square for
            // a popup like the veil.
            let corners = if t.corners == 0 { 2 } else { t.corners };
            if v.corners != corners {
                crate::sys::win::set_corner_preference(Win::from_hwnd(h), corners);
                v.corners = corners;
            }
            if let Some(b) = &mut v.back {
                // (Again on a monitor of another scaling.)
                let _ = b.set_blur(look.blur, None);
            }
            v.rect = r;
            v.look = look;
            unsafe {
                // Right above its window: "insert after" the one currently above it (unless that
                // is the veil: in its place already).
                let above = GetWindow(t.above.hwnd(), GW_HWNDPREV).ok().filter(|p| !p.is_invalid());
                let mut flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                if above == Some(h) {
                    flags |= SWP_NOZORDER;
                }
                let _ = SetWindowPos(h, Some(above.unwrap_or(HWND_TOP)), r.x, r.y, r.w, r.h, flags);
            }
            self.fade(t.on, look.opacity());
        }
    }

    /// Start a veil fading to `to` from where it is (unless already going there).
    fn fade(&mut self, on: On, to: u8) {
        if let Some(v) = self.veils.get_mut(&on).filter(|v| v.to != to) {
            v.from = v.shown;
            v.to = to;
            v.start = None;
        }
    }

    /// The monitors veiled, those whose veil is fading out left out.
    pub fn monitors(&self) -> HashSet<usize> {
        self.veils
            .iter()
            .filter(|(_, v)| v.to > 0)
            .filter_map(|(on, _)| match on {
                On::Monitor(m) => Some(*m),
                On::Window(_) => None,
            })
            .collect()
    }

    /// Some veil is fading (frames to draw).
    pub fn fading(&self) -> bool {
        self.veils.values().any(|v| v.shown != v.to)
    }

    /// Advance the fades (one animation frame); veils faded out are destroyed.
    pub fn tick(&mut self) {
        let mut out = Vec::new();
        for (on, v) in self.veils.iter_mut().filter(|(_, v)| v.shown != v.to) {
            let (progress, done) = super::ring::fade_progress(*v.start.get_or_insert_with(Instant::now));
            v.shown = if done {
                v.to
            } else {
                (v.from as f64 + (v.to as f64 - v.from as f64) * progress).round() as u8
            };
            if v.shown == 0 && v.to == 0 {
                out.push(*on);
                continue;
            }
            unsafe {
                let _ = SetLayeredWindowAttributes(v.h, COLORREF(0), v.shown, LWA_ALPHA);
            }
        }
        for v in out.iter().filter_map(|on| self.veils.remove(on)) {
            destroy(v);
        }
    }

    /// What each veil is on, its window and its opacity now, for the overlay to draw the veils
    /// during animations.
    pub fn veils(&self) -> impl Iterator<Item = (On, Win, u8)> + '_ {
        self.veils
            .iter()
            .filter(|(_, v)| !v.h.is_invalid())
            .map(|(on, v)| (*on, Win::from_hwnd(v.h), v.shown))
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
