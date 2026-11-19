//! Windows' taskbar: buttons of windows on hidden workspaces (`wixen:taskbar_per_workspace`,
//! through the shell's ITaskbarList), its multi-monitor mode, and hiding it altogether
//! (`wixen:hide_taskbar`).

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, SendMessageTimeoutW, ShowWindow, ShowWindowAsync, HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_HIDE,
    SW_SHOW, SW_SHOWNA, WM_SETTINGCHANGE,
};

use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList, SHAppBarMessage, TaskbarList, ABM_GETSTATE, ABM_SETSTATE, APPBARDATA};

use crate::sys::win::Win;

thread_local! {
    static TASKBAR: RefCell<Option<ITaskbarList>> = const { RefCell::new(None) };
}

fn with_taskbar(f: impl FnOnce(&ITaskbarList)) {
    TASKBAR.with(|t| {
        let mut t = t.borrow_mut();
        if t.is_none() {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                if let Ok(tb) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
                    if tb.HrInit().is_ok() {
                        *t = Some(tb);
                    }
                }
            }
        }
        if let Some(tb) = t.as_ref() {
            f(tb);
        }
    });
}

/// Remove the taskbar button of `w`.
pub fn hide_tab(w: Win) {
    with_taskbar(|tb| unsafe {
        let _ = tb.DeleteTab(w.hwnd());
    });
}

/// Give `w` its taskbar button back.
pub fn show_tab(w: Win) {
    with_taskbar(|tb| unsafe {
        let _ = tb.AddTab(w.hwnd());
    });
}

// ── "Show my taskbar apps on: taskbar where window is open" ─────────────────────────────────
// HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced
//   MMTaskbarEnabled = 1  (taskbar on all displays)
//   MMTaskbarMode    = 2  (0 all taskbars, 1 main + where open, 2 where open)

const ADVANCED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
const MM_ENABLED: PCWSTR = w!("MMTaskbarEnabled");
const MM_MODE: PCWSTR = w!("MMTaskbarMode");

/// Values before we changed them (None inside = the value did not exist).
static MM_ORIG: Mutex<Option<(Option<u32>, Option<u32>)>> = Mutex::new(None);

// These settings outlive the process (registry, Explorer's auto-hide): their originals are also
// kept in a file, so that the next start puts them back after a hard kill or a logoff.

fn saved_file() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("taskbar.saved")
}

type Originals = (Option<(Option<u32>, Option<u32>)>, Option<u32>);

fn format_saved((mm, autohide): Originals) -> String {
    let v = |x: Option<u32>| x.map_or("absent".to_string(), |d| d.to_string());
    let mut text = String::new();
    if let Some((enabled, mode)) = mm {
        text += &format!("MMTaskbarEnabled={}\nMMTaskbarMode={}\n", v(enabled), v(mode));
    }
    if let Some(st) = autohide {
        text += &format!("autohide={st}\n");
    }
    text
}

fn parse_saved(text: &str) -> Originals {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
    };
    // Some(None): the value did not exist; None: unreadable.
    let value = |s: &str| {
        if s == "absent" {
            Some(None)
        } else {
            s.parse().ok().map(Some)
        }
    };
    let mm = get("MMTaskbarEnabled")
        .and_then(value)
        .zip(get("MMTaskbarMode").and_then(value));
    (mm, get("autohide").and_then(|s| s.parse().ok()))
}

/// Write the originals still to put back, or remove the file when there are none.
fn save_originals() {
    let mm = *MM_ORIG.lock().unwrap_or_else(|p| p.into_inner());
    let autohide = *AUTOHIDE_ORIG.lock().unwrap_or_else(|p| p.into_inner());
    if mm.is_none() && autohide.is_none() {
        let _ = std::fs::remove_file(saved_file());
    } else if let Err(e) = crate::conf::write_atomic(&saved_file(), format_saved((mm, autohide))) {
        tracing::warn!("taskbar: cannot save the original settings: {e}");
    }
}

/// Taskbar settings left changed by a Wixen-Shell that did not stop cleanly: put them back.
pub fn recover() {
    let Ok(text) = std::fs::read_to_string(saved_file()) else {
        return;
    };
    let (mm, autohide) = parse_saved(&text);
    if let Some((enabled, mode)) = mm {
        write_dword(MM_ENABLED, enabled);
        write_dword(MM_MODE, mode);
        notify_taskbar();
    }
    if let Some(st) = autohide {
        set_appbar_state(st);
        // It was hiding the taskbar windows too (hidden again right after if the config says so).
        for h in taskbars() {
            unsafe {
                let _ = ShowWindowAsync(h, SW_SHOWNA);
            }
        }
    }
    let _ = std::fs::remove_file(saved_file());
    tracing::info!("taskbar: settings put back after an unclean exit");
}

fn read_dword(name: PCWSTR) -> Option<u32> {
    let mut v = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            ADVANCED,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut c_void),
            Some(&mut size),
        )
        .ok()
        .ok()
        .map(|_| v)
    }
}

fn write_dword(name: PCWSTR, v: Option<u32>) {
    unsafe {
        match v {
            Some(v) => {
                let _ = RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    ADVANCED,
                    name,
                    REG_DWORD.0,
                    Some(&v as *const _ as *const c_void),
                    4,
                );
            }
            None => {
                let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, ADVANCED, name);
            }
        }
    }
}

/// Tell Explorer to re-read its taskbar settings (what the Settings app does).
fn notify_taskbar() {
    let s: Vec<u16> = "TraySettings\0".encode_utf16().collect();
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(s.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
}

// ── Hiding Windows' taskbar (`wixen:hide_taskbar`) ─────────────────────────────────────────
// Auto-hide gives the screen space back (official setting, remembered and restored); the taskbar
// windows are then hidden outright so they never slide in, and hidden again whenever Explorer
// shows them (restart, display change...). `toggletaskbar` shows it for a moment (tray icons).

/// Hiding is on.
static HIDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Shown for a moment by `toggletaskbar`.
static PEEK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Auto-hide state before we turned it on (ABM_GETSTATE).
static AUTOHIDE_ORIG: Mutex<Option<u32>> = Mutex::new(None);

const ABS_AUTOHIDE: u32 = 1;

pub fn is_taskbar_class(class: &str) -> bool {
    matches!(class, "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

/// Every taskbar window of Explorer (main + one per secondary monitor; not Wixen-Shell's own
/// `Shell_TrayWnd`, see `systray`).
fn taskbars() -> Vec<HWND> {
    let me = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
    let mut v = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut after: Option<HWND> = None;
        while let Ok(h) = unsafe { FindWindowExW(None, after, class, None) } {
            if h.is_invalid() {
                break;
            }
            let mut pid = 0u32;
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, Some(&mut pid)) };
            if pid != me {
                v.push(h);
            }
            after = Some(h);
        }
    }
    v
}

fn main_taskbar() -> Option<HWND> {
    crate::sys::systray::real_taskbar()
}

fn appbar_state() -> Option<u32> {
    let h = main_taskbar()?;
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        ..Default::default()
    };
    Some(unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) } as u32)
}

fn set_appbar_state(state: u32) {
    let Some(h) = main_taskbar() else { return };
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        lParam: LPARAM(state as isize),
        ..Default::default()
    };
    unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

/// Hide the taskbars (and keep them hidden until `restore_taskbars`).
pub fn hide_taskbars() {
    if let Some(st) = appbar_state() {
        if st & ABS_AUTOHIDE == 0 {
            let first = {
                let mut orig = AUTOHIDE_ORIG.lock().unwrap();
                let first = orig.is_none();
                if first {
                    *orig = Some(st);
                }
                first
            };
            if first {
                // Saved before changing anything.
                save_originals();
            }
            set_appbar_state(st | ABS_AUTOHIDE);
        }
    }
    if !HIDING.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::info!("taskbar: hidden");
    }
    PEEK.store(false, std::sync::atomic::Ordering::Relaxed);
    for h in taskbars() {
        unsafe {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
    }
}

/// A taskbar window was shown (by Explorer): hide it again, unless the user asked to see it.
pub fn on_taskbar_shown(h: HWND) {
    if HIDING.load(std::sync::atomic::Ordering::Relaxed) && !PEEK.load(std::sync::atomic::Ordering::Relaxed) {
        unsafe {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
        // Explorer may have dropped auto-hide meanwhile (taskbar settings changed).
        hide_taskbars();
    }
}

/// The foreground changed: a taskbar shown with `toggletaskbar` goes away once left.
pub fn on_foreground(class: &str) {
    if PEEK.load(std::sync::atomic::Ordering::Relaxed)
        && !is_taskbar_class(class)
        // Its own popups: overflow of the notification area, jump lists, tray menus.
        && !matches!(class, "TopLevelWindowForOverflowXamlIsland" | "NotifyIconOverflowWindow" | "Xaml_WindowedPopupClass" | "#32768")
    {
        hide_taskbars();
    }
}

/// `toggletaskbar`: show the hidden taskbar (to reach the notification area), or hide it again.
pub fn toggle_peek() {
    if !HIDING.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if PEEK.swap(true, std::sync::atomic::Ordering::Relaxed) {
        hide_taskbars();
        return;
    }
    if let Some(h) = main_taskbar() {
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
        }
        // An auto-hidden taskbar slides in while it has the focus.
        crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
    }
}

/// Show the taskbars again and put auto-hide back as it was.
pub fn restore_taskbars() {
    if !HIDING.swap(false, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    PEEK.store(false, std::sync::atomic::Ordering::Relaxed);
    let orig = match AUTOHIDE_ORIG.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    if let Some(st) = orig {
        set_appbar_state(st);
        save_originals();
    }
    for h in taskbars() {
        unsafe {
            let _ = ShowWindowAsync(h, SW_SHOWNA);
        }
    }
}

/// Current (MMTaskbarEnabled, MMTaskbarMode).
pub fn where_window_open_status() -> (Option<u32>, Option<u32>) {
    (read_dword(MM_ENABLED), read_dword(MM_MODE))
}

/// Set the multi-monitor taskbar values (None = leave as is), remembering the user's ones.
fn apply_mm(enabled: u32, mode: Option<u32>) -> bool {
    let (cur_enabled, cur_mode) = where_window_open_status();
    if cur_enabled == Some(enabled) && (mode.is_none() || cur_mode == mode) {
        return false;
    }
    let first = {
        let mut orig = MM_ORIG.lock().unwrap();
        let first = orig.is_none();
        if first {
            *orig = Some((cur_enabled, cur_mode));
        }
        first
    };
    if first {
        // Saved before changing anything.
        save_originals();
    }
    write_dword(MM_ENABLED, Some(enabled));
    if mode.is_some() {
        write_dword(MM_MODE, mode);
    }
    notify_taskbar();
    true
}

/// Turn "taskbar where window is open" on, remembering the previous values.
pub fn enable_where_window_open() {
    let before = where_window_open_status();
    if apply_mm(1, Some(2)) {
        tracing::info!("taskbar: apps shown on the taskbar where the window is open (was {before:?})");
    }
}

/// A single taskbar, on the main monitor (hide_taskbar: as little of it as possible).
pub fn single_taskbar() {
    let before = where_window_open_status();
    if apply_mm(0, None) {
        tracing::info!("taskbar: main monitor only (was {before:?})");
    }
}

/// Is Windows' taskbar on the top edge? (There, Windows refuses auto-hide: its space stays
/// reserved even when hidden.)
pub fn is_on_top() -> bool {
    unsafe {
        let mut buf = [0u8; 64];
        let mut size = buf.len() as u32;
        let ok = windows::Win32::System::Registry::RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StuckRects3"),
            w!("Settings"),
            windows::Win32::System::Registry::RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
        .is_ok();
        // Byte 12: edge (0 left, 1 top, 2 right, 3 bottom).
        ok && size > 12 && buf[12] == 1
    }
}

/// Put the user's previous setting back, if we changed it.
pub fn restore_where_window_open() {
    let orig = match MM_ORIG.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    if let Some((enabled, mode)) = orig {
        write_dword(MM_ENABLED, enabled);
        write_dword(MM_MODE, mode);
        notify_taskbar();
        save_originals();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn originals_survive_the_file() {
        for o in [
            (Some((Some(1), None)), Some(2)),
            (Some((None, Some(0))), None),
            (None, Some(0)),
            (None, None),
        ] {
            assert_eq!(parse_saved(&format_saved(o)), o);
        }
        // Unreadable values are not put back.
        assert_eq!(
            parse_saved("MMTaskbarEnabled=x\nMMTaskbarMode=2\nautohide=?"),
            (None, None)
        );
    }
}
