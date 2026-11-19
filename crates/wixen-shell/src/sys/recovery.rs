//! Never leave windows stranded off-screen: parked windows are tracked globally and
//! restored on exit, Ctrl+C, panic, and (after a hard kill) on the next start.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::BOOL;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETACTIVEWINDOWTRACKING, SPI_GETWINARRANGING, SPI_SETACTIVEWINDOWTRACKING,
    SPI_SETWINARRANGING, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};
use wixen_core::geom::Rect;

use crate::sys::monitor::Monitor;
use crate::sys::win::{enum_windows, set_window_rects, Win};

static PARKED: Mutex<Option<HashMap<Win, Rect>>> = Mutex::new(None);
/// Original "window arranging" (Snap) setting to put back, if we changed it.
static SNAP_ORIG: Mutex<Option<bool>> = Mutex::new(None);

fn set_snap(on: bool) {
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETWINARRANGING,
            0,
            Some(on as usize as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
}

/// Turn off Windows Snap for this session (not persisted), remembering the old value.
pub fn disable_snap() {
    let mut cur = BOOL(0);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWINARRANGING,
            0,
            Some(&mut cur as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok && cur.as_bool() && SNAP_ORIG.lock().unwrap().is_none() {
        *SNAP_ORIG.lock().unwrap() = Some(true);
        set_snap(false);
        tracing::info!("Windows Snap disabled while Wixen-Shell runs");
    }
}

/// Original Windows "activate window on hover" setting, if we changed it.
static TRACKING_ORIG: Mutex<Option<bool>> = Mutex::new(None);

fn set_tracking(on: bool) {
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETACTIVEWINDOWTRACKING,
            0,
            Some(on as usize as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
}

/// Turn off Windows' own focus-follows-mouse for this session (Wixen-Shell does it faster).
pub fn disable_focus_tracking() {
    let mut cur = BOOL(0);
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETACTIVEWINDOWTRACKING,
            0,
            Some(&mut cur as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    if ok && cur.as_bool() && TRACKING_ORIG.lock().unwrap().is_none() {
        *TRACKING_ORIG.lock().unwrap() = Some(true);
        set_tracking(false);
        tracing::info!("Windows focus tracking disabled while Wixen-Shell runs");
    }
}

pub fn restore_focus_tracking() {
    let orig = match TRACKING_ORIG.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    if let Some(on) = orig {
        set_tracking(on);
    }
}

/// Windows whose taskbar button we removed (given back on exit or crash).
static HIDDEN_TABS: Mutex<Option<std::collections::HashSet<Win>>> = Mutex::new(None);

pub fn tab_hidden(w: Win) {
    HIDDEN_TABS
        .lock()
        .unwrap()
        .get_or_insert_with(Default::default)
        .insert(w);
}

pub fn tab_shown(w: Win) {
    if let Some(s) = HIDDEN_TABS.lock().unwrap().as_mut() {
        s.remove(&w);
    }
}

/// Give back every taskbar button we removed.
pub fn restore_tabs() {
    let set = match HIDDEN_TABS.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    for w in set.into_iter().flatten().filter(|w| w.exists()) {
        crate::sys::taskbar::show_tab(w);
    }
}

pub fn has_hidden_tab(w: Win) -> bool {
    HIDDEN_TABS
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|s| s.contains(&w)))
}

/// Floating windows we made always-on-top (cleared on exit or crash).
static TOPMOST: Mutex<Option<std::collections::HashSet<Win>>> = Mutex::new(None);

pub fn topmost_set(w: Win) {
    TOPMOST.lock().unwrap().get_or_insert_with(Default::default).insert(w);
}

pub fn topmost_cleared(w: Win) {
    if let Some(s) = TOPMOST.lock().unwrap().as_mut() {
        s.remove(&w);
    }
}

fn restore_topmost() {
    let set = match TOPMOST.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    for w in set.into_iter().flatten().filter(|w| w.exists()) {
        crate::sys::win::set_topmost(w, false);
    }
}

static DECORATED: Mutex<Option<std::collections::HashSet<Win>>> = Mutex::new(None);

/// Remember that we changed `w`'s border colour / corners (reset on exit or crash).
pub fn decorated(w: Win) {
    DECORATED.lock().unwrap().get_or_insert_with(Default::default).insert(w);
}

fn restore_decorations() {
    let set = match DECORATED.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    for w in set.into_iter().flatten().filter(|w| w.exists()) {
        crate::sys::win::set_border_color(w, crate::sys::win::BorderColor::Default);
        crate::sys::win::set_corner_preference(w, 0);
        crate::sys::win::set_transitions_disabled(w, false);
    }
}

pub fn restore_snap() {
    let orig = match SNAP_ORIG.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    if let Some(on) = orig {
        set_snap(on);
    }
}

pub fn park(w: Win, restore: Rect) {
    PARKED
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(w, restore);
}

pub fn unpark(w: Win) {
    if let Some(m) = PARKED.lock().unwrap().as_mut() {
        m.remove(&w);
    }
}

/// Put every parked window back where it was before being parked, and restore Snap.
pub fn restore_all() {
    // The windows first: the calls below wait for Explorer, which may hang.
    let items: Vec<(Win, Rect)> = match PARKED.lock() {
        Ok(mut g) => g.take().map(|m| m.into_iter().collect()).unwrap_or_default(),
        Err(p) => p
            .into_inner()
            .take()
            .map(|m| m.into_iter().collect())
            .unwrap_or_default(),
    };
    // A window parked from a monitor unplugged since comes back on the primary one.
    let mons = crate::sys::monitor::enumerate();
    let items: Vec<(Win, Rect)> = items
        .into_iter()
        .filter(|(w, _)| w.exists())
        .map(|(w, r)| (w, on_screen(r, &mons)))
        .collect();
    set_window_rects(&items, true);
    restore_topmost();
    crate::ui::bar::remove_all_appbars();
    restore_tabs();
    crate::sys::taskbar::restore_where_window_open();
    crate::sys::taskbar::restore_taskbars();
    restore_snap();
    restore_focus_tracking();
    crate::sys::effects::restore();
    restore_decorations();
}

unsafe extern "system" fn ctrl_handler(_ctrl: u32) -> BOOL {
    restore_all();
    BOOL(0)
}

pub fn install() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_all();
        prev(info);
        // Everything is put back: a panic on any thread must not leave the window manager running
        // without its parked windows and settings.
        std::process::abort();
    }));
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
}

/// Bring back app windows lying completely outside every monitor (left over by a crash).
pub fn rescue_offscreen(mons: &[Monitor]) {
    let items: Vec<(Win, Rect)> = enum_windows()
        .into_iter()
        .filter(|w| w.is_manageable())
        .filter_map(|w| {
            let r = w.window_rect();
            let to = on_screen(r, mons);
            (to != r).then_some((w, to))
        })
        .collect();
    if !items.is_empty() {
        tracing::warn!("rescuing {} off-screen window(s)", items.len());
        set_window_rects(&items, true);
        // Left parked by a crash: their taskbar button may have been removed too.
        for (w, _) in &items {
            crate::sys::taskbar::show_tab(*w);
        }
    }
}

/// `r` if a monitor shows part of it, else the same size (at most the work area) centred on the
/// primary monitor.
fn on_screen(r: Rect, mons: &[Monitor]) -> Rect {
    let Some(primary) = mons.iter().find(|m| m.primary).or(mons.first()) else {
        return r;
    };
    if mons.iter().any(|m| m.rect.intersects(&r)) {
        return r;
    }
    let wk = primary.work;
    let (wd, ht) = (r.w.min(wk.w), r.h.min(wk.h));
    Rect::new(wk.x + (wk.w - wd) / 2, wk.y + (wk.h - ht) / 2, wd, ht)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_screen_brings_back_windows_of_an_unplugged_monitor() {
        let mon = |x, primary| Monitor {
            device: String::new(),
            key: String::new(),
            rect: Rect::new(x, 0, 1920, 1080),
            work: Rect::new(x, 0, 1920, 1040),
            dpi: 96,
            primary,
            refresh_hz: 60,
        };
        let mons = [mon(0, false), mon(1920, true)];
        // Partly on a monitor: left as it is.
        let r = Rect::new(-100, 100, 800, 600);
        assert_eq!(on_screen(r, &mons), r);
        // On a monitor that is gone: centred on the primary one, no bigger than its work area.
        assert_eq!(
            on_screen(Rect::new(-2000, 0, 800, 600), &mons),
            Rect::new(2480, 220, 800, 600)
        );
        assert_eq!(
            on_screen(Rect::new(5000, 0, 3000, 2000), &mons),
            Rect::new(1920, 0, 1920, 1040)
        );
    }
}
