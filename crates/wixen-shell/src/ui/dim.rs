//! `decoration:dim_inactive`: a click-through, semi-transparent black veil placed right above
//! each inactive window in the z-order. (During animations the overlay draws the same effect.)

use std::collections::HashMap;
use std::sync::Once;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use crate::sys::win::Win;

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

#[derive(Default)]
pub struct Dimmer {
    veils: HashMap<Win, (HWND, Rect, u8)>,
}

impl Dimmer {
    /// Veil exactly `targets` (window, visible frame) with opacity `alpha` (0-255).
    pub fn update(&mut self, targets: &[(Win, Rect)], alpha: u8) {
        register();
        let keep: Vec<Win> = targets.iter().map(|(w, _)| *w).collect();
        let gone: Vec<Win> = self.veils.keys().filter(|w| !keep.contains(w)).copied().collect();
        for w in gone {
            if let Some((h, _, _)) = self.veils.remove(&w) {
                unsafe {
                    let _ = DestroyWindow(h);
                }
            }
        }
        for (w, r) in targets {
            let entry = self.veils.entry(*w).or_insert_with(|| unsafe {
                let h = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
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
                (h, Rect::default(), 0)
            });
            let h = entry.0;
            if h.is_invalid() {
                continue;
            }
            unsafe {
                if entry.2 != alpha {
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), alpha, LWA_ALPHA);
                    entry.2 = alpha;
                }
                entry.1 = *r;
                // Right above the target: "insert after" the window currently above it.
                let above = GetWindow(w.hwnd(), GW_HWNDPREV)
                    .ok()
                    .filter(|p| *p != h && !p.is_invalid());
                let after = above.unwrap_or(HWND_TOP);
                let _ = SetWindowPos(h, Some(after), r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }

    /// target window -> veil window, for the overlay to draw the veils during animations.
    pub fn veils(&self) -> HashMap<Win, Win> {
        self.veils
            .iter()
            .filter(|(_, v)| !v.0.is_invalid())
            .map(|(w, v)| (*w, Win::from_hwnd(v.0)))
            .collect()
    }

    pub fn clear(&mut self) {
        self.update(&[], 0);
    }
}

impl Drop for Dimmer {
    fn drop(&mut self) {
        self.clear();
    }
}
