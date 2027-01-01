//! Windows' taskbar, always hidden while Wixen-Shell runs: a single one, on the main monitor,
//! auto-hidden and hidden outright; everything put back on exit.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, IsWindowVisible, ShowWindow, ShowWindowAsync, SW_HIDE, SW_SHOWNA, WS_EX_TOPMOST,
};
use wixen_core::geom::{Insets, Rect};

use crate::sys::win::Win;
use crate::sys::win32::{get_dword, set_dword, tell_explorer_tray};

// ── Taskbars on several monitors ───────────────────────────────────────────────────────────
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
        set_dword(ADVANCED, MM_ENABLED, enabled);
        set_dword(ADVANCED, MM_MODE, mode);
        tell_explorer_tray();
    }
    if let Some(st) = autohide {
        // (Not the taskbar windows it was hiding too: they stay hidden from now on.)
        set_appbar_state(st);
    }
    let _ = std::fs::remove_file(saved_file());
    tracing::info!("taskbar: settings put back after an unclean exit");
}

// ── Hiding Windows' taskbar ─────────────────────────────────────────────────────────────────
// Auto-hide gives the screen space back (official setting, remembered and restored); the taskbar
// windows are then hidden outright so they never slide in, and hidden again whenever Explorer
// shows them (restart, display change...). `toggletaskbar` shows it, auto-hide off, until the next one.

/// Hiding is on.
static HIDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Shown by `toggletaskbar`.
static PEEK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Explorer is sliding it in or out (`slide`).
static SLIDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Auto-hide state before we changed it (ABM_GETSTATE).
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

/// While Wixen-Shell starts: see `hide_at_once`.
pub struct Starting {
    going: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Hide the taskbars as soon as Explorer shows them, from a thread of its own until the value returned
/// is dropped: when Windows starts, they would show for the seconds Wixen-Shell takes to get to
/// `hide_taskbars` and to follow Explorer's events. Auto-hide, and the screen space it gives back, are
/// left for then: Explorer is still setting them up.
pub fn hide_at_once() -> Starting {
    HIDING.store(true, Ordering::Relaxed);
    let going = Arc::new(AtomicBool::new(true));
    let on = going.clone();
    let run = move || {
        let start = Instant::now();
        let mut seen: Option<Instant> = None;
        // (`restore_taskbars`, after a crash, has the last word.)
        while on.load(Ordering::Relaxed) && HIDING.load(Ordering::Relaxed) {
            // SAFETY (both): plain calls on a window handle, harmless if it is gone.
            let shown: Vec<HWND> = taskbars()
                .into_iter()
                .filter(|h| unsafe { IsWindowVisible(*h) }.as_bool())
                .collect();
            for h in &shown {
                let _ = unsafe { ShowWindowAsync(*h, SW_HIDE) };
            }
            match seen {
                None if !shown.is_empty() => seen = Some(Instant::now()),
                Some(t) if shown.is_empty() => {
                    let (at, ms) = ((t - start).as_millis(), t.elapsed().as_millis());
                    tracing::info!("taskbar: shown by Explorer at {at} ms, hidden {ms} ms later");
                    seen = None;
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let thread = std::thread::Builder::new().name("wixen-taskbar".into()).spawn(run).ok();
    Starting { going, thread }
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.going.store(false, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Hide the taskbars (and keep them hidden until `restore_taskbars`).
pub fn hide_taskbars() {
    if let Some(st) = appbar_state() {
        // (Already on too: `toggle_peek` turns it off.)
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
        if st & ABS_AUTOHIDE == 0 {
            set_appbar_state(st | ABS_AUTOHIDE);
        }
    }
    HIDING.store(true, std::sync::atomic::Ordering::Relaxed);
    PEEK.store(false, std::sync::atomic::Ordering::Relaxed);
    for h in taskbars() {
        unsafe {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
    }
}

/// A taskbar window was shown (by Explorer): hide it again, unless the user asked to see it (or
/// `slide` is at it, and will).
pub fn on_taskbar_shown(h: HWND) {
    if HIDING.load(std::sync::atomic::Ordering::Relaxed) && !is_peeking() && !is_sliding() {
        unsafe {
            let _ = ShowWindowAsync(h, SW_HIDE);
        }
        // Explorer may have dropped auto-hide meanwhile (taskbar settings changed).
        hide_taskbars();
    }
}

/// The taskbar is shown by `toggletaskbar`.
pub fn is_peeking() -> bool {
    PEEK.load(std::sync::atomic::Ordering::Relaxed)
}

/// `toggletaskbar`: the hidden taskbar is to show, or to hide again, at the next `slide`. False when
/// Wixen-Shell does not hide it.
pub fn toggle_peek() -> bool {
    let hiding = HIDING.load(std::sync::atomic::Ordering::Relaxed);
    if hiding {
        PEEK.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
    }
    hiding
}

/// Explorer slides the taskbar in or out, as `toggle_peek` left it, while a thread waits for it: it
/// answers once done, up to half a second later.
pub fn slide() {
    use std::sync::atomic::Ordering::Relaxed;
    std::thread::spawn(|| {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
        let Some(h) = main_taskbar().filter(|_| HIDING.load(Relaxed)) else {
            return;
        };
        SLIDING.store(true, Relaxed);
        // (As last asked: `toggletaskbar` may have been pressed again meanwhile.)
        let show = is_peeking();
        if show {
            // Shown first, still retracted: hidden, it would come in at once, and later.
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNA);
            }
        }
        crate::sys::systray::set_autohide(!show);
        if !show && !is_peeking() && HIDING.load(Relaxed) {
            // (Waiting for it: asynchronous, it could come after the next `slide` shows it.)
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
        SLIDING.store(false, Relaxed);
    });
}

/// Explorer slides the taskbar: busy, it may not answer meanwhile.
pub fn is_sliding() -> bool {
    SLIDING.load(std::sync::atomic::Ordering::Relaxed)
}

/// The taskbar, once `toggletaskbar` shows it and until it has slid out: the animations go below.
pub fn shown() -> Option<HWND> {
    let hiding = HIDING.load(std::sync::atomic::Ordering::Relaxed);
    main_taskbar().filter(|h| {
        let w = Win::from_hwnd(*h);
        // (Below a window not always-on-top, they would not be either.)
        hiding && (is_peeking() || w.is_visible()) && w.ex_style().contains(WS_EX_TOPMOST)
    })
}

/// What the taskbar takes of the main monitor `mon` while `toggletaskbar` shows it.
pub fn band(mon: Rect) -> Insets {
    main_taskbar()
        .filter(|_| is_peeking())
        .map_or(Insets::default(), |h| band_of(Win::from_hwnd(h).window_rect(), mon))
}

/// What a taskbar at `r`, retracted or not, takes of `mon`. (Nothing more at the top: Windows
/// refuses auto-hide there, its place is always kept.)
fn band_of(r: Rect, mon: Rect) -> Insets {
    let ((x, y), (cx, cy)) = (r.center(), mon.center());
    let mut band = Insets::default();
    if r.w < r.h {
        *(if x < cx { &mut band.l } else { &mut band.r }) = r.w;
    } else if y > cy {
        band.b = r.h;
    }
    band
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
fn where_window_open_status() -> (Option<u32>, Option<u32>) {
    (get_dword(ADVANCED, MM_ENABLED), get_dword(ADVANCED, MM_MODE))
}

/// Set MMTaskbarEnabled, remembering the user's multi-monitor values.
fn apply_mm(enabled: u32) -> bool {
    let (cur_enabled, cur_mode) = where_window_open_status();
    if cur_enabled == Some(enabled) {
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
    set_dword(ADVANCED, MM_ENABLED, Some(enabled));
    tell_explorer_tray();
    true
}

/// A single taskbar, on the main monitor (as little of it as possible).
pub fn single_taskbar() {
    let before = where_window_open_status();
    if apply_mm(0) {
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
        set_dword(ADVANCED, MM_ENABLED, enabled);
        set_dword(ADVANCED, MM_MODE, mode);
        tell_explorer_tray();
        save_originals();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_band_is_at_the_taskbars_edge_shown_or_retracted() {
        let mon = Rect::new(0, 0, 1920, 1080);
        let ltrb = |r| {
            let b = band_of(r, mon);
            (b.l, b.t, b.r, b.b)
        };
        assert_eq!(ltrb(Rect::new(0, 1032, 1920, 48)), (0, 0, 0, 48));
        assert_eq!(ltrb(Rect::new(0, 1078, 1920, 48)), (0, 0, 0, 48));
        assert_eq!(ltrb(Rect::new(-60, 0, 62, 1080)), (62, 0, 0, 0));
        assert_eq!(ltrb(Rect::new(1918, 0, 62, 1080)), (0, 0, 62, 0));
        assert_eq!(ltrb(Rect::new(0, 0, 1920, 48)), (0, 0, 0, 0));
    }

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
