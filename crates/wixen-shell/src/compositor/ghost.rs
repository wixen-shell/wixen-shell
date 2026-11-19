//! A still image of a window, shown by a window of ours parked off-screen: the overlay draws it
//! like any other window (DWM thumbnail) once the real one is gone. The close animation then
//! plays after the application really closed its window, never before a "save changes?".

use std::sync::Once;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use crate::sys::win::Win;

const CLASS: windows::core::PCWSTR = w!("WixenGhost");

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(h, msg, wp, lp)
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// The visible frame `frame` of `w` (screen), copied into a new ghost window at (`x`, `y`)
/// (off-screen). None if the window cannot be drawn into memory. Close it (WM_CLOSE) when done.
pub fn capture(w: Win, frame: Rect, x: i32, y: i32) -> Option<Win> {
    const PW_RENDERFULLCONTENT: u32 = 2;
    let wr = w.window_rect();
    if wr.w <= 0 || wr.h <= 0 || frame.w <= 0 || frame.h <= 0 || wr.w > 16384 || wr.h > 16384 {
        return None;
    }
    register_class();
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: wr.w,
                biHeight: -wr.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let mut ghost = None;
        if let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, bmp.into());
            if PrintWindow(w.hwnd(), dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool() {
                ghost = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
                    CLASS,
                    w!("Wixen-Shell ghost"),
                    WS_POPUP,
                    x,
                    y,
                    frame.w,
                    frame.h,
                    None,
                    None,
                    Some(GetModuleHandleW(None).unwrap_or_default().into()),
                    None,
                )
                .ok();
                if let Some(g) = ghost {
                    // Opaque: GDI-drawn content has no alpha. The frame part of the window rect only.
                    let _ = UpdateLayeredWindow(
                        g,
                        Some(screen),
                        Some(&POINT { x, y }),
                        Some(&SIZE {
                            cx: frame.w,
                            cy: frame.h,
                        }),
                        Some(dc),
                        Some(&POINT {
                            x: frame.x - wr.x,
                            y: frame.y - wr.y,
                        }),
                        windows::Win32::Foundation::COLORREF(0),
                        Some(&BLENDFUNCTION::default()),
                        ULW_OPAQUE,
                    );
                    let _ = ShowWindow(g, SW_SHOWNOACTIVATE);
                }
            }
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
        }
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        ghost.map(Win::from_hwnd)
    }
}
