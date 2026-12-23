//! Small Win32 helpers shared by the windows Wixen-Shell draws (bar, panels, launcher,
//! overview, notifications...) and by the settings it changes (registry, broadcasts).

use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_SYSTEMBACKDROP_TYPE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, LoadCursorW, RegisterClassExW, SendMessageTimeoutW, SetWindowPos,
    HWND_BROADCAST, IDC_ARROW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_SHOWWINDOW, WM_NCACTIVATE, WM_SETTINGCHANGE,
    WNDCLASSEXW, WNDPROC, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Let the next popup menu of `owner` (tray, dock) follow the system's dark mode, as Explorer's
/// menus do. Call it before each menu: it picks up a theme changed meanwhile.
/// shortcut: undocumented uxtheme exports by ordinal (Windows 10 1903+: 133
/// AllowDarkModeForWindow, 135 SetPreferredAppMode, 136 FlushMenuThemes); where they are
/// missing, the menus stay light.
pub fn dark_menus(owner: HWND) {
    use windows::core::PCSTR;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    // SAFETY: the exports have had these signatures since 1903; a missing one is skipped.
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        let export = |ordinal: usize| GetProcAddress(ux, PCSTR(ordinal as *const u8));
        if let Some(f) = export(135) {
            let set_app_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            // 1 = AllowDark: dark when the system's apps are.
            set_app_mode(1);
        }
        if let Some(f) = export(133) {
            let allow_for_window: unsafe extern "system" fn(HWND, i32) -> i32 = std::mem::transmute(f);
            allow_for_window(owner, 1);
        }
        if let Some(f) = export(136) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

/// `s` as a null-terminated UTF-16 string, for the `PCWSTR` parameters of Win32.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The DWORD `value` of `HKEY_CURRENT_USER\key`, `None` when absent.
pub fn get_dword(key: PCWSTR, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: the pointer and size describe `data`, which outlives the call.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut _ as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(data)
}

/// Set the DWORD `value` of `HKEY_CURRENT_USER\key` to `v`, or delete it (`None`).
pub fn set_dword(key: PCWSTR, value: PCWSTR, v: Option<u32>) {
    // SAFETY: the pointer and size describe `d`, which outlives the call.
    unsafe {
        let _ = match v {
            Some(d) => RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                value,
                REG_DWORD.0,
                Some(&d as *const _ as *const c_void),
                4,
            ),
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, key, value),
        };
    }
}

/// Tell Explorer to re-read its taskbar settings (what the Settings app does).
pub fn broadcast_tray() {
    broadcast_setting(w!("TraySettings"));
}

/// Tell every window that the settings `area` changed (WM_SETTINGCHANGE), as the Settings app does.
pub fn broadcast_setting(area: PCWSTR) {
    // SAFETY: `area` is a static, null-terminated string (`w!`).
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(area.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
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

/// Show popup `h` at `x`, `y` (`w` × `ht`), always on top (but under a window being moved) and inactive. Shown from hidden, it
/// stays cloaked until its first frame is painted: no empty backdrop flashes before the content.
pub fn show_topmost(h: HWND, x: i32, y: i32, w: i32, ht: i32) {
    // SAFETY: plain window calls on a window of this thread.
    unsafe {
        let hidden = !IsWindowVisible(h).as_bool();
        if hidden {
            dwm_set(h, DWMWA_CLOAK, &1u32);
            draw_active(h);
        }
        let after = crate::sys::win::panels_after();
        let _ = SetWindowPos(h, Some(after), x, y, w, ht, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        if hidden {
            let _ = InvalidateRect(Some(h), None, false);
            let _ = UpdateWindow(h);
            dwm_set(h, DWMWA_CLOAK, &0u32);
        }
    }
}

/// Have the hidden window `h` drawn as an active one once shown, focus or not: DWM paints the
/// acrylic of an inactive window a solid grey, and only looks again when it is shown or resized.
pub fn draw_active(h: HWND) {
    // SAFETY: a plain message to our own window (-1: no title bar to repaint).
    unsafe { DefWindowProcW(h, WM_NCACTIVATE, WPARAM(1), LPARAM(-1)) };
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

/// The acrylic of a window with square corners, or none (`on`), instead of [`set_backdrop`]'s: DWM
/// takes a square window on that one for opaque at times and draws nothing under it, which leaves
/// its acrylic a plain grey, here and there, as what is around is drawn again.
/// shortcut: undocumented user32 export (Windows 10 1803+), the acrylic of the shell's own
/// windows; where it is missing, the window is opaque.
pub fn set_square_acrylic(h: HWND, on: bool, dark: bool) {
    use windows::Win32::System::LibraryLoader::GetProcAddress;
    #[repr(C)]
    struct Policy {
        state: u32,
        flags: u32,
        tint: u32,
        animation: u32,
    }
    #[repr(C)]
    struct Data {
        attribute: u32,
        policy: *mut Policy,
        size: usize,
    }
    let mut policy = Policy {
        // 4 = ACCENT_ENABLE_ACRYLICBLURBEHIND, 0 = none.
        state: if on { 4 } else { 0 },
        flags: 0,
        // (AABBGGRR; measured: with it, greys show as on the acrylic of `set_backdrop`.)
        tint: if dark { 0x8E4F_4F4F } else { 0x8EE0_E0E0 },
        animation: 0,
    };
    let mut data = Data {
        // WCA_ACCENT_POLICY
        attribute: 19,
        policy: &mut policy,
        size: std::mem::size_of::<Policy>(),
    };
    // SAFETY: the export has had this signature since Windows 7; `data` and `policy` outlive the call.
    unsafe {
        let user32 = GetModuleHandleW(w!("user32.dll")).ok();
        if let Some(f) = user32.and_then(|m| GetProcAddress(m, windows::core::s!("SetWindowCompositionAttribute"))) {
            let set: unsafe extern "system" fn(HWND, *mut Data) -> i32 = std::mem::transmute(f);
            set(h, &mut data);
        }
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
