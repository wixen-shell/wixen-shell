//! Small Win32 helpers shared by the windows Wixen-Shell draws (bar, panels, launcher,
//! overview, notifications...) and by the settings it changes (registry, broadcasts).

use std::collections::BTreeSet;
use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CLOAK, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{InvalidateRect, UpdateWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, FindWindowExW, GetShellWindow, GetWindowThreadProcessId, IsWindow, IsWindowVisible, LoadCursorW,
    RegisterClassExW, SendMessageTimeoutW, SetWindowPos, IDC_ARROW, SMTO_ABORTIFHUNG, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, WINDOW_EX_STYLE, WM_SETTINGCHANGE, WNDCLASSEXW, WNDPROC, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use wixen_core::geom::Rect;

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

/// Tell Explorer to re-read its taskbar settings, as the Settings app does. Explorer only: the windows of the
/// other programs have no use for it, and those slow to answer held Wixen-Shell for 10 s when it stopped for
/// an update, until the setup killed it.
pub fn tell_explorer_tray() {
    let mut explorer = 0;
    // SAFETY: plain queries; without Explorer, 0 stays, which is no window's process.
    unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut explorer)) };
    tell_setting(w!("TraySettings"), Some(explorer), 1000);
}

/// Tell every window that the settings `area` changed (WM_SETTINGCHANGE), as the Settings app does.
/// `patience`: how long to wait for a program that does not answer, in ms; it then does not get it.
pub fn broadcast_setting(area: PCWSTR, patience: u32) {
    tell_setting(area, None, patience);
}

/// Have the top-level windows of `class` drawn again, from any thread.
pub fn redraw(class: PCWSTR) {
    let mut after = None;
    // SAFETY: `class` is a static, null-terminated string (`w!`); a window gone meanwhile is refused.
    while let Ok(h) = unsafe { FindWindowExW(None, after, class, None) } {
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
        after = Some(h);
    }
}

/// WM_SETTINGCHANGE to the windows of the process `only`, or to all of them. Not HWND_BROADCAST, which waits
/// for each window of a program that does not answer: here, once for all those of a thread. (It cannot be
/// sent without waiting: the text it points to would be gone.)
fn tell_setting(area: PCWSTR, only: Option<u32>, patience: u32) {
    // SAFETY: `area` is a static, null-terminated string (`w!`); a window gone meanwhile is refused.
    unsafe {
        let mut windows = Vec::new();
        while let Ok(h) = FindWindowExW(None, windows.last().copied(), None, None) {
            // (Their order may change meanwhile.)
            if h.is_invalid() || windows.contains(&h) {
                break;
            }
            windows.push(h);
        }
        let mut mute = BTreeSet::new();
        for h in windows {
            let mut pid = 0;
            let thread = GetWindowThreadProcessId(h, Some(&mut pid));
            if mute.contains(&thread) || only.is_some_and(|only| only != pid) {
                continue;
            }
            let text = LPARAM(area.as_ptr() as isize);
            let sent = SendMessageTimeoutW(h, WM_SETTINGCHANGE, WPARAM(0), text, SMTO_ABORTIFHUNG, patience, None);
            if sent.0 == 0 && IsWindow(Some(h)).as_bool() {
                mute.insert(thread);
            }
        }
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
/// registered with [`register_class`], drawn by a [`Pane`](crate::ui::pane::Pane). Positioned and
/// sized when shown.
pub fn create_tool_popup(class: PCWSTR, title: PCWSTR) -> Option<HWND> {
    let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOREDIRECTIONBITMAP;
    popup(ex, class, title, Rect::new(0, 0, 10, 10)).ok()
}

/// A hidden window at `r`, without a frame, of a class registered with [`register_class`].
pub fn popup(ex: WINDOW_EX_STYLE, class: PCWSTR, title: PCWSTR, r: Rect) -> windows::core::Result<HWND> {
    // SAFETY: plain window creation; the strings are static and the class is registered.
    unsafe {
        let program = GetModuleHandleW(None)?.into();
        CreateWindowExW(
            ex,
            class,
            title,
            WS_POPUP,
            r.x,
            r.y,
            r.w,
            r.h,
            None,
            None,
            Some(program),
            None,
        )
    }
}

/// Have `h` told once the mouse leaves it (WM_MOUSELEAVE). To ask again at each move.
pub fn track_leave(h: HWND) {
    let mut track = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: h,
        dwHoverTime: 0,
    };
    // SAFETY: the structure is alive for the call.
    let _ = unsafe { TrackMouseEvent(&mut track) };
}

/// The point of a mouse message, in its window.
pub fn client_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

/// Show popup `h` at `x`, `y` (`w` × `ht`), always on top (but under a window being moved) and inactive. Shown from hidden, it
/// stays cloaked until its first frame is painted: no empty backdrop flashes before the content.
pub fn show_topmost(h: HWND, x: i32, y: i32, w: i32, ht: i32) {
    // SAFETY: plain window calls on a window of this thread.
    unsafe {
        let hidden = !IsWindowVisible(h).as_bool();
        if hidden {
            dwm_set(h, DWMWA_CLOAK, &1u32);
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

/// Put `h` back above the other topmost windows (the animation overlays) while it shows; false: it
/// does not.
pub fn raise_shown(h: HWND) -> bool {
    // SAFETY: plain window calls; a bad handle only fails.
    unsafe {
        if !IsWindowVisible(h).as_bool() {
            return false;
        }
        let after = crate::sys::win::panels_after();
        let _ = SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    true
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, PeekMessageW, MSG, PM_REMOVE};

    use super::*;

    static TOLD: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn count(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_SETTINGCHANGE {
            TOLD.fetch_add(1, Ordering::SeqCst);
        }
        DefWindowProcW(h, msg, wp, lp)
    }

    /// `n` invisible windows, of a thread that answers until the sender returned is dropped, or never.
    fn windows(n: usize, answers: bool) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        let (stop, stopped) = channel::<()>();
        let (made, ready) = channel();
        let thread = std::thread::spawn(move || unsafe {
            let class = w!("wixen-test-settings");
            register_class(class, Some(count));
            for _ in 0..n {
                CreateWindowExW(
                    Default::default(),
                    class,
                    None,
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
            }
            made.send(()).unwrap();
            let wait = Duration::from_millis(if answers { 2 } else { 60_000 });
            while stopped.recv_timeout(wait) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE);
            }
        });
        ready.recv().unwrap();
        (stop, thread)
    }

    #[test]
    fn a_program_that_does_not_answer_is_waited_for_once() {
        let mute = windows(10, false);
        let others = windows(3, true);
        let begun = Instant::now();
        // (This process only: the others are left alone.)
        tell_setting(w!("WixenTest"), Some(std::process::id()), 300);
        let took = begun.elapsed();
        assert_eq!(TOLD.load(Ordering::SeqCst), 3, "the windows that answer are told");
        assert!(took >= Duration::from_millis(250), "the mute ones were asked: {took:?}");
        assert!(took < Duration::from_millis(1500), "not one after the other: {took:?}");
        // Another process: none of ours is asked.
        let begun = Instant::now();
        tell_setting(w!("WixenTest"), Some(0), 300);
        assert!(begun.elapsed() < Duration::from_millis(200));
        for (stop, thread) in [mute, others] {
            drop(stop);
            thread.join().unwrap();
        }
    }
}
