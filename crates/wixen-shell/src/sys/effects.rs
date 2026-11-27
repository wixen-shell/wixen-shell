//! The Windows settings that suit Wixen-Shell, applied while it runs (not an option: each one
//! either fights its animations or is done by Wixen-Shell itself).
//!
//! System parameters are changed for the session only (never written to the user's profile)
//! and put back on exit, Ctrl+C or panic. The two taskbar settings are registry values: their
//! original values are saved in a file first, so that after a hard kill the next start puts
//! them back. Animations inside applications (menus, tooltips, lists) are left as they are.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::sys::win32::{broadcast_tray, get_dword, set_dword};

/// A boolean system parameter and the value Wixen-Shell wants.
struct Spi {
    get: SYSTEM_PARAMETERS_INFO_ACTION,
    set: SYSTEM_PARAMETERS_INFO_ACTION,
    want: bool,
    /// The value is passed in uiParam (not pvParam).
    by_ui: bool,
    name: &'static str,
}

const SETTINGS: [Spi; 2] = [
    // Not in the DWM thumbnails the animations show: they would pop in when the real window
    // comes back at the end.
    Spi {
        get: SPI_GETDROPSHADOW,
        set: SPI_SETDROPSHADOW,
        want: false,
        by_ui: false,
        name: "window shadows",
    },
    // Off, Windows moves / resizes a window only once the title bar or border is released:
    // no live lift, drop preview or neighbours following the border.
    Spi {
        get: SPI_GETDRAGFULLWINDOWS,
        set: SPI_SETDRAGFULLWINDOWS,
        want: true,
        by_ui: true,
        name: "window contents while dragging",
    },
];

/// Registry values about the taskbar (hidden by Wixen-Shell): (key, value).
const TASKBAR: [(PCWSTR, PCWSTR); 2] = [
    (
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
        w!("TaskbarAnimations"),
    ),
    (w!("Software\\Microsoft\\Windows\\DWM"), w!("EnableAeroPeek")),
];

#[derive(Default)]
struct Saved {
    /// Minimize / maximize animation was on.
    min_anim: Option<bool>,
    /// Boolean parameters we changed: (index in SETTINGS, original value).
    spi: Vec<(usize, bool)>,
    /// Registry values we changed: (index in TASKBAR, original value, None = absent).
    reg: Vec<(usize, Option<u32>)>,
}

static SAVED: Mutex<Option<Saved>> = Mutex::new(None);

fn saved_file() -> PathBuf {
    crate::conf::default_path().with_file_name("windows-effects.saved")
}

fn get_bool(get: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<bool> {
    let mut v = BOOL(0);
    unsafe {
        SystemParametersInfoW(
            get,
            0,
            Some(&mut v as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()
    .map(|_| v.as_bool())
}

/// Session only (no SPIF_UPDATEINIFILE), but announced to the running applications.
fn set_bool(s: &Spi, on: bool) {
    unsafe {
        let _ = if s.by_ui {
            SystemParametersInfoW(s.set, on as u32, None, SPIF_SENDCHANGE)
        } else {
            SystemParametersInfoW(s.set, 0, Some(on as usize as *mut c_void), SPIF_SENDCHANGE)
        };
    }
}

fn get_min_anim() -> Option<bool> {
    let mut ai = ANIMATIONINFO {
        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: 0,
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            ai.cbSize,
            Some(&mut ai as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()
    .map(|_| ai.iMinAnimate != 0)
}

fn set_min_anim(on: bool) {
    let mut ai = ANIMATIONINFO {
        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: on as i32,
    };
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETANIMATION,
            ai.cbSize,
            Some(&mut ai as *mut _ as *mut c_void),
            SPIF_SENDCHANGE,
        );
    }
}

fn write_saved_file(reg: &[(usize, Option<u32>)]) {
    let text: String = reg
        .iter()
        .map(|(i, v)| {
            format!(
                "{}={}\n",
                i,
                v.map(|d| d.to_string()).unwrap_or_else(|| "absent".into())
            )
        })
        .collect();
    if let Err(e) = crate::conf::write_atomic(&saved_file(), text) {
        tracing::warn!("windows effects: cannot save the original taskbar settings: {e}");
    }
}

/// Taskbar registry values left changed by a Wixen-Shell that did not exit cleanly: put them back.
pub fn recover() {
    let Ok(text) = std::fs::read_to_string(saved_file()) else {
        return;
    };
    for line in text.lines() {
        let Some((i, v)) = line.split_once('=') else { continue };
        let Ok(i) = i.trim().parse::<usize>() else { continue };
        if let Some(&(key, value)) = TASKBAR.get(i) {
            set_dword(key, value, v.trim().parse::<u32>().ok());
        }
    }
    let _ = std::fs::remove_file(saved_file());
    broadcast_tray();
    tracing::info!("windows effects: taskbar settings put back after an unclean exit");
}

/// Apply them (once: what an earlier call changed is put back first).
pub fn apply() {
    restore();
    let mut saved = Saved::default();
    if get_min_anim() == Some(true) {
        saved.min_anim = Some(true);
        set_min_anim(false);
    }
    for (i, &(key, value)) in TASKBAR.iter().enumerate() {
        let cur = get_dword(key, value);
        if cur != Some(0) {
            saved.reg.push((i, cur));
        }
    }
    if !saved.reg.is_empty() {
        // Saved before changing anything, for a start after a hard kill.
        write_saved_file(&saved.reg);
        for &(i, _) in &saved.reg {
            let (key, value) = TASKBAR[i];
            set_dword(key, value, Some(0));
        }
        broadcast_tray();
    }
    for (i, s) in SETTINGS.iter().enumerate() {
        if get_bool(s.get) == Some(!s.want) {
            set_bool(s, s.want);
            saved.spi.push((i, !s.want));
            tracing::debug!("windows effects: {} {}", s.name, if s.want { "on" } else { "off" });
        }
    }
    tracing::info!(
        "windows effects: {} changed while Wixen-Shell runs",
        saved.min_anim.iter().count() + saved.reg.len() + saved.spi.len()
    );
    *SAVED.lock().unwrap_or_else(|p| p.into_inner()) = Some(saved);
}

/// Put back everything `apply` changed.
pub fn restore() {
    let saved = SAVED.lock().unwrap_or_else(|p| p.into_inner()).take();
    let Some(saved) = saved else { return };
    if let Some(on) = saved.min_anim {
        set_min_anim(on);
    }
    for (i, was) in saved.spi {
        set_bool(&SETTINGS[i], was);
    }
    if !saved.reg.is_empty() {
        for &(i, v) in &saved.reg {
            let (key, value) = TASKBAR[i];
            set_dword(key, value, v);
        }
        let _ = std::fs::remove_file(saved_file());
        broadcast_tray();
    }
}
