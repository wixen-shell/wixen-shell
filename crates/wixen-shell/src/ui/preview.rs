//! Drop preview: while a tiled window is moved with the mouse, a translucent rectangle shows the
//! slot it will get if released now. Click-through, never activated, placed right below the
//! moved window so it does not tint it.

use std::cell::Cell;
use std::sync::Once;
use std::time::Instant;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use crate::sys::win::Win;

/// Opacity of the whole preview (0-255).
const ALPHA: u8 = 70;
/// Width of the outline.
const BORDER: i32 = 3;

/// Fades: in when it appears, out when it goes, and a quick dip when the target slot changes.
const FADE_IN_MS: f32 = 120.0;
const FADE_OUT_MS: f32 = 150.0;
/// Opacity the preview restarts from when the slot changes (fraction of `ALPHA`).
const DIP: f32 = 0.3;
const TIMER_FADE: usize = 1;

thread_local! {
    /// Colour (0xRRGGBB) the preview paints with.
    static COLOR: Cell<u32> = const { Cell::new(0x89B4FA) };
    /// Running fade: (from, to, start, duration ms) in window opacity (0-255), and the current one.
    static FADE: Cell<(f32, f32, Option<Instant>, f32)> = const { Cell::new((0.0, 0.0, None, 0.0)) };
    static CURRENT: Cell<f32> = const { Cell::new(0.0) };
}

/// Fade the preview window `h` from its current opacity (or `from`) to `to`.
unsafe fn fade(h: HWND, from: Option<f32>, to: f32, ms: f32) {
    let from = from.unwrap_or_else(|| CURRENT.with(|c| c.get()));
    CURRENT.with(|c| c.set(from));
    let _ = SetLayeredWindowAttributes(h, COLORREF(0), from.round() as u8, LWA_ALPHA);
    FADE.with(|f| f.set((from, to, Some(Instant::now()), ms)));
    SetTimer(Some(h), TIMER_FADE, 15, None);
}

/// One fade step; at the end of a fade out the window is hidden.
unsafe fn fade_step(h: HWND) {
    let (from, to, start, ms) = FADE.with(|f| f.get());
    let t = start
        .map(|s| (s.elapsed().as_secs_f32() * 1000.0 / ms.max(1.0)).min(1.0))
        .unwrap_or(1.0);
    // Ease out.
    let e = 1.0 - (1.0 - t) * (1.0 - t);
    let a = from + (to - from) * e;
    CURRENT.with(|c| c.set(a));
    let _ = SetLayeredWindowAttributes(h, COLORREF(0), a.round() as u8, LWA_ALPHA);
    if t >= 1.0 {
        let _ = KillTimer(Some(h), TIMER_FADE);
        if to <= 0.0 {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF))
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wp.0 == TIMER_FADE => {
            fade_step(h);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            let rgb = COLOR.with(|c| c.get());
            // Darker fill, the colour itself on the outline.
            let dim = |v: u32| v * 45 / 100;
            let fill = (dim((rgb >> 16) & 0xFF) << 16) | (dim((rgb >> 8) & 0xFF) << 8) | dim(rgb & 0xFF);
            let br = CreateSolidBrush(colorref(fill));
            FillRect(dc, &rc, br);
            let _ = DeleteObject(br.into());
            let edge = CreateSolidBrush(colorref(rgb));
            for r in [
                RECT {
                    left: 0,
                    top: 0,
                    right: rc.right,
                    bottom: BORDER,
                },
                RECT {
                    left: 0,
                    top: rc.bottom - BORDER,
                    right: rc.right,
                    bottom: rc.bottom,
                },
                RECT {
                    left: 0,
                    top: 0,
                    right: BORDER,
                    bottom: rc.bottom,
                },
                RECT {
                    left: rc.right - BORDER,
                    top: 0,
                    right: rc.right,
                    bottom: rc.bottom,
                },
            ] {
                FillRect(dc, &r, edge);
            }
            let _ = DeleteObject(edge.into());
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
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
            lpszClassName: w!("WixenDropPreview"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Is `w` the drop preview (never drawn in the animations)?
pub fn is_preview(class: &str) -> bool {
    class == "WixenDropPreview"
}

#[derive(Default)]
pub struct DropPreview {
    hwnd: Option<HWND>,
    shown: Option<Rect>,
}

impl DropPreview {
    /// Show the preview over `r` (screen frame rect), right below `moved` in the z-order.
    pub fn show(&mut self, r: Rect, moved: Win, rgb: u32) {
        register();
        COLOR.with(|c| c.set(rgb));
        let h = match self.hwnd {
            Some(h) => h,
            None => {
                let Ok(h) = (unsafe {
                    CreateWindowExW(
                        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                        w!("WixenDropPreview"),
                        w!("Wixen-Shell drop preview"),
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
                }) else {
                    return;
                };
                unsafe {
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA);
                }
                CURRENT.with(|c| c.set(0.0));
                self.hwnd = Some(h);
                h
            }
        };
        if self.shown == Some(r) {
            return;
        }
        let appearing = self.shown.is_none();
        let resized = self.shown.is_none_or(|s| (s.w, s.h) != (r.w, r.h));
        self.shown = Some(r);
        unsafe {
            // Fade in from where it is (0, or part-way through a fade out); a new slot dips first.
            let from = if appearing { None } else { Some(ALPHA as f32 * DIP) };
            fade(h, from, ALPHA as f32, FADE_IN_MS);
            let _ = SetWindowPos(
                h,
                Some(moved.hwnd()),
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            if resized {
                let _ = InvalidateRect(Some(h), None, false);
            }
            // Painted now (not at the next turn of the loop): no frame without its content.
            let _ = UpdateWindow(h);
        }
    }

    /// Put the preview on top of the (non-topmost) windows; the moved window is raised above
    /// it right after.
    pub fn to_top(&self) {
        if let (Some(h), Some(_)) = (self.hwnd, self.shown) {
            unsafe {
                let _ = SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    /// Fade out (the window is hidden at the end of the fade).
    pub fn hide(&mut self) {
        if self.shown.take().is_some() {
            if let Some(h) = self.hwnd {
                unsafe {
                    fade(h, None, 0.0, FADE_OUT_MS);
                }
            }
        }
    }
}

impl Drop for DropPreview {
    fn drop(&mut self) {
        if let Some(h) = self.hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }
}
