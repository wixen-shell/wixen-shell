//! `wixen:windows_effects`: Windows visual effects turned off while Wixen-Shell runs.
//!
//! System parameters are changed for the session only (never written to the user's profile)
//! and put back on exit, Ctrl+C or panic. The two taskbar settings are registry values: their
//! original values are saved in a file first, so that after a hard kill the next start puts
//! them back.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::WindowsEffects;

/// A boolean system parameter: (get, set, name for the log).
struct Spi(
    SYSTEM_PARAMETERS_INFO_ACTION,
    SYSTEM_PARAMETERS_INFO_ACTION,
    &'static str,
);

/// Turned off by `minimal` (animations inside applications, window shadows).
const MINIMAL: [Spi; 7] = [
    Spi(
        SPI_GETCLIENTAREAANIMATION,
        SPI_SETCLIENTAREAANIMATION,
        "controls animation",
    ),
    Spi(SPI_GETMENUANIMATION, SPI_SETMENUANIMATION, "menu animation"),
    Spi(SPI_GETSELECTIONFADE, SPI_SETSELECTIONFADE, "menu selection fade"),
    Spi(SPI_GETTOOLTIPANIMATION, SPI_SETTOOLTIPANIMATION, "tooltip animation"),
    Spi(
        SPI_GETCOMBOBOXANIMATION,
        SPI_SETCOMBOBOXANIMATION,
        "combo box animation",
    ),
    Spi(
        SPI_GETLISTBOXSMOOTHSCROLLING,
        SPI_SETLISTBOXSMOOTHSCROLLING,
        "list smooth scrolling",
    ),
    Spi(SPI_GETDROPSHADOW, SPI_SETDROPSHADOW, "window shadows"),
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
    /// Boolean parameters we turned off (their set action).
    spi: Vec<SYSTEM_PARAMETERS_INFO_ACTION>,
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
fn set_bool(set: SYSTEM_PARAMETERS_INFO_ACTION, on: bool) {
    unsafe {
        let _ = SystemParametersInfoW(set, 0, Some(on as usize as *mut c_void), SPIF_SENDCHANGE);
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

fn reg_get(i: usize) -> Option<u32> {
    let (key, value) = TASKBAR[i];
    let mut data = 0u32;
    let mut size = 4u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut _ as *mut c_void),
            Some(&mut size),
        )
    };
    r.is_ok().then_some(data)
}

fn reg_set(i: usize, v: Option<u32>) {
    let (key, value) = TASKBAR[i];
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

/// Tell Explorer the taskbar settings changed.
fn broadcast_tray() {
    let area: Vec<u16> = "TraySettings\0".encode_utf16().collect();
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(area.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            200,
            None,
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
        if i < TASKBAR.len() {
            reg_set(i, v.trim().parse::<u32>().ok());
        }
    }
    let _ = std::fs::remove_file(saved_file());
    broadcast_tray();
    tracing::info!("windows effects: taskbar settings put back after an unclean exit");
}

/// Apply `level` (what an earlier level changed and this one does not is put back first).
pub fn apply(level: WindowsEffects) {
    restore();
    if level == WindowsEffects::Keep {
        return;
    }
    let mut saved = Saved::default();
    if get_min_anim() == Some(true) {
        saved.min_anim = Some(true);
        set_min_anim(false);
    }
    for (i, _) in TASKBAR.iter().enumerate() {
        let cur = reg_get(i);
        if cur != Some(0) {
            saved.reg.push((i, cur));
        }
    }
    if !saved.reg.is_empty() {
        // Saved before changing anything, for a start after a hard kill.
        write_saved_file(&saved.reg);
        for (i, _) in &saved.reg {
            reg_set(*i, Some(0));
        }
        broadcast_tray();
    }
    if level == WindowsEffects::Minimal {
        for s in &MINIMAL {
            if get_bool(s.0) == Some(true) {
                set_bool(s.1, false);
                saved.spi.push(s.1);
                tracing::debug!("windows effects: {} off", s.2);
            }
        }
    }
    tracing::info!(
        "windows effects ({level:?}): {} turned off while Wixen-Shell runs",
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
    for set in saved.spi {
        set_bool(set, true);
    }
    if !saved.reg.is_empty() {
        for (i, v) in &saved.reg {
            reg_set(*i, *v);
        }
        let _ = std::fs::remove_file(saved_file());
        broadcast_tray();
    }
}
