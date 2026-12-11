//! Never leave windows stranded off-screen: parked windows are tracked globally and
//! restored on exit, Ctrl+C, panic, and (after a hard kill) on the next start.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use windows::core::{w, BOOL};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, ShowWindowAsync, SystemParametersInfoW, SPI_GETACTIVEWINDOWTRACKING, SPI_GETWINARRANGING,
    SPI_SETACTIVEWINDOWTRACKING, SPI_SETWINARRANGING, SW_HIDE, SW_SHOWNA, SYSTEM_PARAMETERS_INFO_ACTION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOW_STYLE, WS_CAPTION, WS_THICKFRAME,
};
use wixen_core::geom::Rect;

use crate::sys::monitor::Monitor;
use crate::sys::win::{enum_windows, set_window_rects, Win};

static PARKED: Mutex<Option<HashMap<Win, Rect>>> = Mutex::new(None);
/// Original "window arranging" (Snap) setting to put back, if we changed it.
static SNAP_ORIG: Mutex<Option<bool>> = Mutex::new(None);

fn set_spi(set: SYSTEM_PARAMETERS_INFO_ACTION, on: bool) {
    unsafe {
        let _ = SystemParametersInfoW(
            set,
            0,
            Some(on as usize as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
}

/// Turn off the boolean system parameter `get` / `set` for this session (not persisted) if it is
/// on, remembering that in `orig`. True when it was turned off.
fn disable_spi(
    get: SYSTEM_PARAMETERS_INFO_ACTION,
    set: SYSTEM_PARAMETERS_INFO_ACTION,
    orig: &Mutex<Option<bool>>,
) -> bool {
    let mut cur = BOOL(0);
    let ok = unsafe {
        SystemParametersInfoW(
            get,
            0,
            Some(&mut cur as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    let mut orig = orig.lock().unwrap_or_else(PoisonError::into_inner);
    if ok && cur.as_bool() && orig.is_none() {
        *orig = Some(true);
        set_spi(set, false);
        return true;
    }
    false
}

/// Put back the system parameter `set` that [`disable_spi`] turned off.
fn restore_spi(set: SYSTEM_PARAMETERS_INFO_ACTION, orig: &Mutex<Option<bool>>) {
    let orig = orig.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(on) = orig {
        set_spi(set, on);
    }
}

/// Turn off Windows Snap for this session (not persisted), remembering the old value.
pub fn disable_snap() {
    if disable_spi(SPI_GETWINARRANGING, SPI_SETWINARRANGING, &SNAP_ORIG) {
        tracing::info!("Windows Snap disabled while Wixen-Shell runs");
    }
}

/// Original Windows "activate window on hover" setting, if we changed it.
static TRACKING_ORIG: Mutex<Option<bool>> = Mutex::new(None);

/// Turn off Windows' own focus-follows-mouse for this session (Wixen-Shell does it faster).
pub fn disable_focus_tracking() {
    if disable_spi(SPI_GETACTIVEWINDOWTRACKING, SPI_SETACTIVEWINDOWTRACKING, &TRACKING_ORIG) {
        tracing::info!("Windows focus tracking disabled while Wixen-Shell runs");
    }
}

pub fn restore_focus_tracking() {
    restore_spi(SPI_SETACTIVEWINDOWTRACKING, &TRACKING_ORIG);
}

/// Windows whose taskbar button we removed (given back on exit or crash).
static HIDDEN_TABS: Mutex<BTreeSet<Win>> = Mutex::new(BTreeSet::new());

pub fn tab_hidden(w: Win) {
    HIDDEN_TABS.lock().unwrap_or_else(PoisonError::into_inner).insert(w);
}

pub fn tab_shown(w: Win) {
    HIDDEN_TABS.lock().unwrap_or_else(PoisonError::into_inner).remove(&w);
}

/// Give back every taskbar button we removed.
pub fn restore_tabs() {
    let set = std::mem::take(&mut *HIDDEN_TABS.lock().unwrap_or_else(PoisonError::into_inner));
    for w in set.into_iter().filter(|w| w.exists()) {
        crate::sys::taskbar::show_tab(w);
    }
}

pub fn has_hidden_tab(w: Win) -> bool {
    HIDDEN_TABS.lock().unwrap_or_else(PoisonError::into_inner).contains(&w)
}

/// Floating windows we made always-on-top (cleared on exit or crash).
static TOPMOST: Mutex<BTreeSet<Win>> = Mutex::new(BTreeSet::new());

pub fn topmost_set(w: Win) {
    TOPMOST.lock().unwrap_or_else(PoisonError::into_inner).insert(w);
}

pub fn topmost_cleared(w: Win) {
    TOPMOST.lock().unwrap_or_else(PoisonError::into_inner).remove(&w);
}

fn restore_topmost() {
    let set = std::mem::take(&mut *TOPMOST.lock().unwrap_or_else(PoisonError::into_inner));
    for w in set.into_iter().filter(|w| w.exists()) {
        crate::sys::win::set_topmost(w, false, true);
    }
}

/// Windows we cloaked through the shell (`sys::veil`): shown again on exit or crash, and kept
/// on disk (`hwnd pid` lines) for a start after a hard kill: they would stay invisible.
static SHELL_CLOAKED: Mutex<BTreeSet<Win>> = Mutex::new(BTreeSet::new());

pub fn shell_cloaked(w: Win, cloaked: bool) {
    let mut set = SHELL_CLOAKED.lock().unwrap_or_else(PoisonError::into_inner);
    let changed = if cloaked { set.insert(w) } else { set.remove(&w) };
    if changed {
        save_cloaks(&set);
    }
}

fn cloaks_file() -> std::path::PathBuf {
    // Test runs keep their own: they must never show (or forget) the real session's windows.
    let test = std::env::args().any(|a| a == "--test");
    crate::conf::default_path().with_file_name(if test { "cloaks-test.saved" } else { "cloaks.saved" })
}

fn save_cloaks(set: &BTreeSet<Win>) {
    if set.is_empty() {
        let _ = std::fs::remove_file(cloaks_file());
        return;
    }
    let text: String = set.iter().map(|w| format!("{} {}\n", w.0, w.pid())).collect();
    if let Err(e) = crate::conf::write_atomic(&cloaks_file(), text) {
        tracing::warn!("veil: cannot save the cloaked windows: {e}");
    }
}

fn restore_shell_cloaks() {
    crate::sys::veil::disable();
    let set = std::mem::take(&mut *SHELL_CLOAKED.lock().unwrap_or_else(PoisonError::into_inner));
    save_cloaks(&BTreeSet::new());
    for w in set.into_iter().filter(|w| w.exists()) {
        crate::sys::shellcloak::set(w, false);
    }
}

/// Windows left cloaked by a Wixen-Shell that was killed: shown again (same handle and same
/// process: a reused handle is left alone).
pub fn recover_shell_cloaks() {
    let Ok(text) = std::fs::read_to_string(cloaks_file()) else {
        return;
    };
    let mut n = 0;
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(Ok(h)), Some(Ok(pid))) = (f.next().map(str::parse::<isize>), f.next().map(str::parse::<u32>)) else {
            continue;
        };
        let w = Win(h);
        if w.exists() && w.pid() == pid {
            crate::sys::shellcloak::set(w, false);
            n += 1;
        }
    }
    let _ = std::fs::remove_file(cloaks_file());
    tracing::info!("veil: {n} window(s) left cloaked by an unclean exit shown again");
}

static DECORATED: Mutex<BTreeSet<Win>> = Mutex::new(BTreeSet::new());

/// Remember that we changed `w`'s border colour / corners (reset on exit or crash).
pub fn decorated(w: Win) {
    DECORATED.lock().unwrap_or_else(PoisonError::into_inner).insert(w);
}

/// `w` is destroyed: its handle may be reused by a window that is not ours to reset.
pub fn destroyed(w: Win) {
    DECORATED.lock().unwrap_or_else(PoisonError::into_inner).remove(&w);
    SHELL_CLOAKED.lock().unwrap_or_else(PoisonError::into_inner).remove(&w);
}

fn restore_decorations() {
    let set = std::mem::take(&mut *DECORATED.lock().unwrap_or_else(PoisonError::into_inner));
    for w in set.into_iter().filter(|w| w.exists()) {
        crate::sys::win::set_border_color(w, crate::sys::win::BorderColor::Default);
        crate::sys::win::set_corner_preference(w, 0);
        crate::sys::win::set_transitions_disabled(w, false);
    }
}

/// Windows whose title bar a `notitle` rule took away, with the style bits removed (title bar
/// and resize frame), given back on exit or crash.
static NO_TITLE: Mutex<BTreeMap<Win, WINDOW_STYLE>> = Mutex::new(BTreeMap::new());

/// Take `w`'s title bar away, and its resize frame: without a title bar, Windows still draws the
/// frame's top edge as a strip. Remembered to give them back.
pub fn remove_title(w: Win) {
    let removed = w.style() & (WS_CAPTION | WS_THICKFRAME);
    {
        let mut map = NO_TITLE.lock().unwrap_or_else(PoisonError::into_inner);
        if map.contains_key(&w) {
            return;
        }
        map.insert(w, removed);
        save_titles(&map);
    }
    // (Lock released: the call waits for the app, and restore_all may run meanwhile.)
    crate::sys::win::set_style(w, removed, false);
}

/// The style bits `remove_title` took from `w` (none if it did not).
pub fn removed_style(w: Win) -> WINDOW_STYLE {
    let map = NO_TITLE.lock().unwrap_or_else(PoisonError::into_inner);
    map.get(&w).copied().unwrap_or_default()
}

/// Give `w` its title bar back if we took it (no longer managed, or gone).
pub fn give_title_back(w: Win) {
    let removed = {
        let mut map = NO_TITLE.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = map.remove(&w);
        if removed.is_some() {
            save_titles(&map);
        }
        removed
    };
    if let Some(bits) = removed.filter(|_| w.exists()) {
        crate::sys::win::set_style(w, bits, true);
    }
}

fn restore_titles() {
    let map = std::mem::take(&mut *NO_TITLE.lock().unwrap_or_else(PoisonError::into_inner));
    save_titles(&map);
    for (w, bits) in map.into_iter().filter(|(w, _)| w.exists()) {
        crate::sys::win::set_style(w, bits, true);
    }
}

fn titles_file() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("titles.saved")
}

/// Kept on disk for a start after a hard kill: `hwnd pid bits` per window, no file when none.
fn save_titles(map: &BTreeMap<Win, WINDOW_STYLE>) {
    if map.is_empty() {
        let _ = std::fs::remove_file(titles_file());
        return;
    }
    let text: String = map
        .iter()
        .map(|(w, bits)| format!("{} {} {}\n", w.0, w.pid(), bits.0))
        .collect();
    if let Err(e) = crate::conf::write_atomic(&titles_file(), text) {
        tracing::warn!("notitle: cannot save the removed title bars: {e}");
    }
}

/// `hwnd pid bits` lines; only title bar and resize frame bits are ever given back.
fn parse_titles(text: &str) -> Vec<(isize, u32, WINDOW_STYLE)> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let h = f.next()?.parse().ok()?;
            let pid = f.next()?.parse().ok()?;
            let bits = WINDOW_STYLE(f.next()?.parse().ok()?) & (WS_CAPTION | WS_THICKFRAME);
            Some((h, pid, bits))
        })
        .collect()
}

/// Title bars left removed by a Wixen-Shell that was killed: given back to the windows still
/// there (same handle and same process: a reused handle is left alone).
pub fn recover_titles() {
    let Ok(text) = std::fs::read_to_string(titles_file()) else {
        return;
    };
    for (h, pid, bits) in parse_titles(&text) {
        let w = Win(h);
        if w.exists() && w.pid() == pid {
            crate::sys::win::set_style(w, bits, true);
        }
    }
    let _ = std::fs::remove_file(titles_file());
    tracing::info!("notitle: title bars given back after an unclean exit");
}

pub fn restore_snap() {
    restore_spi(SPI_SETWINARRANGING, &SNAP_ORIG);
}

/// Explorer's desktop icons: its `SysListView32`, under Progman or, on some builds, a WorkerW.
fn desktop_icons() -> Option<HWND> {
    for class in [w!("Progman"), w!("WorkerW")] {
        let mut after = None;
        while let Ok(top) = unsafe { FindWindowExW(None, after, class, None) } {
            if let Ok(view) = unsafe { FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), None) } {
                return unsafe { FindWindowExW(Some(view), None, w!("SysListView32"), None) }.ok();
            }
            after = Some(top);
        }
    }
    None
}

fn show_desktop_icons(show: bool) {
    if let Some(icons) = desktop_icons() {
        // Async: Explorer may hang, and this runs on exit too.
        let _ = unsafe { ShowWindowAsync(icons, if show { SW_SHOWNA } else { SW_HIDE }) };
    }
}

/// Hide the desktop icons for this session (Windows' own setting is left as it is).
pub fn hide_desktop_icons() {
    show_desktop_icons(false);
}

/// Back to Windows' own "Show desktop icons" setting (also after a hard kill: it is read, not
/// remembered).
pub fn restore_desktop_icons() {
    let hidden = crate::sys::win32::get_dword(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
        w!("HideIcons"),
    ) == Some(1);
    show_desktop_icons(!hidden);
}

pub fn park(w: Win, restore: Rect) {
    PARKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(w, restore);
}

pub fn unpark(w: Win) {
    if let Some(m) = PARKED.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        m.remove(&w);
    }
}

/// Put every parked window back where it was before being parked, and restore Snap.
pub fn restore_all() {
    // The windows first: the calls below wait for Explorer, which may hang.
    let parked = PARKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .unwrap_or_default();
    // A window parked from a monitor unplugged since comes back on the primary one.
    let mons = crate::sys::monitor::enumerate();
    let items: Vec<(Win, Rect)> = parked
        .into_iter()
        .filter(|(w, _)| w.exists())
        .map(|(w, r)| (w, on_screen(r, &mons)))
        .collect();
    set_window_rects(&items, true);
    restore_shell_cloaks();
    restore_topmost();
    crate::ui::bar::remove_all_appbars();
    restore_tabs();
    crate::sys::taskbar::restore_where_window_open();
    crate::sys::taskbar::restore_taskbars();
    restore_snap();
    restore_desktop_icons();
    restore_focus_tracking();
    crate::sys::effects::restore();
    crate::sys::cursors::restore();
    restore_decorations();
    restore_titles();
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
    fn saved_title_bars_give_back_only_title_and_frame() {
        let all = WS_CAPTION | WS_THICKFRAME;
        let text = format!("12 34 {}\nbad line\n56 78 {}\n", all.0, u32::MAX);
        // The second asked for every style bit (edited file): only these two are given back.
        assert_eq!(parse_titles(&text), vec![(12, 34, all), (56, 78, all)]);
    }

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
