//! Small Win32 helpers shared by the windows Wixen-Shell draws (bar, panels, launcher,
//! overview, notifications...).

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_SYSTEMBACKDROP_TYPE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, IsWindowVisible, LoadCursorW, RegisterClassExW, SetWindowPos, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, WNDCLASSEXW, WNDPROC, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// `s` as a null-terminated UTF-16 string, for the `PCWSTR` parameters of Win32.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Register the window class `class` (arrow cursor, this executable). Registering it again is
/// harmless: Windows refuses the duplicate and the first registration stays.
pub fn register_class(class: PCWSTR, wndproc: WNDPROC) {
    // SAFETY: `class` is a static string (`w!`), the structure is fully initialised and only
    // read during the call.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: wndproc,
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

/// A hidden, topmost popup without taskbar button (launcher, overview, panels), of a class
/// registered with [`register_class`]. Positioned and sized when shown.
pub fn create_tool_popup(class: PCWSTR, title: PCWSTR) -> Option<HWND> {
    // SAFETY: plain window creation; the strings are static and the class is registered.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class,
            title,
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            GetModuleHandleW(None).ok().map(|h| h.into()),
            None,
        )
        .ok()
    }
}

/// Show popup `h` at `x`, `y` (`w` × `ht`), always on top and inactive. Shown from hidden, it
/// stays cloaked until its first frame is painted: no empty backdrop flashes before the content.
pub fn show_topmost(h: HWND, x: i32, y: i32, w: i32, ht: i32) {
    // SAFETY: plain window calls on a window of this thread.
    unsafe {
        let hidden = !IsWindowVisible(h).as_bool();
        if hidden {
            dwm_set(h, DWMWA_CLOAK, &1u32);
        }
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, ht, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        if hidden {
            let _ = InvalidateRect(Some(h), None, false);
            let _ = UpdateWindow(h);
            dwm_set(h, DWMWA_CLOAK, &0u32);
        }
    }
}

/// Behind the window: acrylic (the desktop blurred, `blur`) or nothing. The client area must
/// then be drawn with premultiplied alpha.
pub fn set_backdrop(h: HWND, blur: bool) {
    // 3 = transient window (acrylic), 1 = none.
    dwm_set(h, DWMWA_SYSTEMBACKDROP_TYPE, &(if blur { 3u32 } else { 1u32 }));
    // The whole window is "frame", so the backdrop shows through the transparent pixels.
    let margins = if blur {
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    } else {
        MARGINS::default()
    };
    // SAFETY: `margins` outlives the call.
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(h, &margins);
    }
}

/// Set the DWM attribute `attr` of `h` to `value` (dark mode, corners, border colour, backdrop).
pub fn dwm_set<T>(h: HWND, attr: DWMWINDOWATTRIBUTE, value: &T) {
    // SAFETY: the pointer and size describe `value`, which outlives the call.
    unsafe {
        let _ = DwmSetWindowAttribute(
            h,
            attr,
            value as *const T as *const c_void,
            std::mem::size_of::<T>() as u32,
        );
    }
}
