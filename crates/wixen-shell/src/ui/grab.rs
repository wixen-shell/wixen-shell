//! While a window or a workspace is dragged with the mouse binds, the pointer says so: move, or
//! resize from the corner held. The button held is swallowed, so the windows under the cursor
//! would set their own pointer: a window covering every monitor, nearly transparent, sets it
//! instead (as AltSnap does).

use std::cell::Cell;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static WINDOW: Cell<Option<HWND>> = const { Cell::new(None) };
    static POINTER: Cell<PCWSTR> = const { Cell::new(IDC_ARROW) };
}

fn set_pointer() {
    // SAFETY: a system pointer, shared: never destroyed.
    unsafe {
        if let Ok(c) = LoadCursorW(None, POINTER.with(Cell::get)) {
            SetCursor(Some(c));
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SETCURSOR => {
            set_pointer();
            LRESULT(1)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // The drag's button is swallowed: a click reaching it means a drag left over (its release
        // missed). It must never stay over the screen.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let _ = ShowWindow(h, SW_HIDE);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// The pointer for a drag: `IDC_SIZEALL`, `IDC_SIZENWSE` or `IDC_SIZENESW`.
pub fn show(pointer: PCWSTR) {
    POINTER.with(|p| p.set(pointer));
    let h = match WINDOW.with(Cell::get) {
        Some(h) => h,
        None => {
            crate::sys::win32::register_class(w!("WixenGrab"), Some(wndproc));
            // SAFETY: plain window creation; a failure only leaves the pointer as it is.
            let Ok(h) = (unsafe {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                    w!("WixenGrab"),
                    w!("Wixen-Shell grab"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    GetModuleHandleW(None).ok().map(|h| h.into()),
                    None,
                )
            }) else {
                return;
            };
            // Not 0: a fully transparent layered window is not under the cursor for Windows.
            crate::ui::fade::set_opacity(h, 1.0);
            WINDOW.with(|c| c.set(Some(h)));
            h
        }
    };
    // SAFETY: our own window.
    unsafe {
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    // Now, not at the next move.
    set_pointer();
}

/// Back above the windows raised meanwhile (the one held, the overlay).
pub fn raise() {
    if let Some(h) = WINDOW.with(Cell::get) {
        // SAFETY: our own window.
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = SetWindowPos(
                    h,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }
}

pub fn hide() {
    if let Some(h) = WINDOW.with(Cell::get) {
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}
