//! Never leave windows stranded off-screen: parked windows are tracked globally and
//! restored on exit, Ctrl+C, panic, and (after a hard kill) on the next start.

use std::collections::HashMap;
use std::sync::Mutex;

use hypr_core::geom::Rect;
use windows::core::BOOL;
use windows::Win32::System::Console::SetConsoleCtrlHandler;

use crate::monitor::Monitor;
use crate::win::{enum_windows, set_window_rects, Win};

static PARKED: Mutex<Option<HashMap<Win, Rect>>> = Mutex::new(None);

pub fn park(w: Win, restore: Rect) {
    PARKED.lock().unwrap().get_or_insert_with(HashMap::new).insert(w, restore);
}

pub fn unpark(w: Win) {
    if let Some(m) = PARKED.lock().unwrap().as_mut() {
        m.remove(&w);
    }
}

/// Put every parked window back where it was before being parked.
pub fn restore_all() {
    let items: Vec<(Win, Rect)> = match PARKED.lock() {
        Ok(mut g) => g.take().map(|m| m.into_iter().collect()).unwrap_or_default(),
        Err(p) => p.into_inner().take().map(|m| m.into_iter().collect()).unwrap_or_default(),
    };
    let items: Vec<(Win, Rect)> = items.into_iter().filter(|(w, _)| w.exists()).collect();
    set_window_rects(&items, false);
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
    }));
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
}

/// Bring back app windows lying completely outside every monitor (left over by a crash).
pub fn rescue_offscreen(mons: &[Monitor]) {
    let Some(primary) = mons.iter().find(|m| m.primary).or(mons.first()) else { return };
    let items: Vec<(Win, Rect)> = enum_windows()
        .into_iter()
        .filter(|w| w.is_manageable())
        .filter_map(|w| {
            let r = w.window_rect();
            if mons.iter().any(|m| m.rect.intersects(&r)) {
                return None;
            }
            let wk = primary.work;
            let (wd, ht) = (r.w.min(wk.w), r.h.min(wk.h));
            Some((w, Rect::new(wk.x + (wk.w - wd) / 2, wk.y + (wk.h - ht) / 2, wd, ht)))
        })
        .collect();
    if !items.is_empty() {
        tracing::warn!("rescuing {} off-screen window(s)", items.len());
        set_window_rects(&items, false);
    }
}
