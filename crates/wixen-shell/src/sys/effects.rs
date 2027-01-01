//! The Windows settings changed while Wixen-Shell runs: those that suit it (not an option: each one
//! either fights its animations or is done by Wixen-Shell itself), Snap and focus tracking.
//!
//! System parameters are changed for the session only (never written to the user's profile)
//! and put back on exit, Ctrl+C or panic; the two taskbar settings are registry values. The
//! original values are saved in a file first, so that after a hard kill the next start puts
//! them back. Animations inside applications (menus, tooltips, lists) are left as they are.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::sys::win32::{get_dword, set_dword, tell_explorer_tray};

enum Kind {
    /// A registry value about the taskbar (hidden by Wixen-Shell): (key, value).
    Taskbar(PCWSTR, PCWSTR),
    /// The minimize / maximize animation.
    MinAnim,
    /// A boolean system parameter.
    Spi {
        get: SYSTEM_PARAMETERS_INFO_ACTION,
        set: SYSTEM_PARAMETERS_INFO_ACTION,
        /// The value is passed in uiParam (not pvParam).
        by_ui: bool,
        /// Announced to the running applications (SPIF_SENDCHANGE).
        flags: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    },
}

/// A setting and the value Wixen-Shell wants.
struct Setting {
    name: &'static str,
    want: u32,
    kind: Kind,
}

/// Their places are their numbers in the saved file: a new one goes at the end.
const SETTINGS: [Setting; 7] = [
    Setting {
        name: "taskbar animations",
        want: 0,
        kind: Kind::Taskbar(
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            w!("TaskbarAnimations"),
        ),
    },
    Setting {
        name: "taskbar peek",
        want: 0,
        kind: Kind::Taskbar(w!("Software\\Microsoft\\Windows\\DWM"), w!("EnableAeroPeek")),
    },
    Setting {
        name: "minimize animation",
        want: 0,
        kind: Kind::MinAnim,
    },
    // Not in the DWM thumbnails the animations show: they would pop in when the real window
    // comes back at the end.
    Setting {
        name: "window shadows",
        want: 0,
        kind: Kind::Spi {
            get: SPI_GETDROPSHADOW,
            set: SPI_SETDROPSHADOW,
            by_ui: false,
            flags: SPIF_SENDCHANGE,
        },
    },
    // Off, Windows moves / resizes a window only once the title bar or border is released:
    // no live lift, drop preview or neighbours following the border.
    Setting {
        name: "window contents while dragging",
        want: 1,
        kind: Kind::Spi {
            get: SPI_GETDRAGFULLWINDOWS,
            set: SPI_SETDRAGFULLWINDOWS,
            by_ui: true,
            flags: SPIF_SENDCHANGE,
        },
    },
    Setting {
        name: "Snap",
        want: 0,
        kind: Kind::Spi {
            get: SPI_GETWINARRANGING,
            set: SPI_SETWINARRANGING,
            // (Documented in pvParam, which can only turn it off.)
            by_ui: true,
            flags: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        },
    },
    // Windows' own focus-follows-mouse: Wixen-Shell does it faster.
    Setting {
        name: "focus tracking",
        want: 0,
        kind: Kind::Spi {
            get: SPI_GETACTIVEWINDOWTRACKING,
            set: SPI_SETACTIVEWINDOWTRACKING,
            by_ui: false,
            flags: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        },
    },
];

/// For [`change`] and [`restore`].
pub const EFFECTS: &[usize] = &[0, 1, 2, 3, 4];
pub const SNAP: &[usize] = &[5];
pub const FOCUS_TRACKING: &[usize] = &[6];

/// The original value (None: absent) of each setting changed, by number.
type Originals = BTreeMap<usize, Option<u32>>;

static ORIGINALS: Mutex<Originals> = Mutex::new(BTreeMap::new());

fn originals() -> MutexGuard<'static, Originals> {
    ORIGINALS.lock().unwrap_or_else(PoisonError::into_inner)
}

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

/// The value of a setting now (None: it cannot be read).
fn read(s: &Setting) -> Option<Option<u32>> {
    match s.kind {
        Kind::Taskbar(key, value) => Some(get_dword(key, value)),
        Kind::MinAnim => get_min_anim().map(|on| Some(on.into())),
        Kind::Spi { get, .. } => get_bool(get).map(|on| Some(on.into())),
    }
}

/// System parameters: for the session only (no SPIF_UPDATEINIFILE).
fn write(s: &Setting, v: Option<u32>) {
    let on = v.unwrap_or(0);
    match s.kind {
        Kind::Taskbar(key, value) => set_dword(key, value, v),
        Kind::MinAnim => set_min_anim(on != 0),
        Kind::Spi { set, by_ui, flags, .. } => unsafe {
            let _ = if by_ui {
                SystemParametersInfoW(set, on, None, flags)
            } else {
                SystemParametersInfoW(set, 0, Some(on as usize as *mut c_void), flags)
            };
        },
    }
}

/// Give each of `values` to its setting, and tell Explorer about its own.
fn write_all(values: &Originals) {
    for (&i, &v) in values {
        write(&SETTINGS[i], v);
    }
    if values.keys().any(|&i| matches!(SETTINGS[i].kind, Kind::Taskbar(..))) {
        tell_explorer_tray();
    }
}

fn to_text(o: &Originals) -> String {
    o.iter()
        .map(|(i, v)| format!("{i}={}\n", v.map_or("absent".into(), |d| d.to_string())))
        .collect()
}

fn parse(text: &str) -> Originals {
    text.lines()
        .filter_map(|l| {
            let (i, v) = l.split_once('=')?;
            let i = i.trim().parse().ok().filter(|&i| i < SETTINGS.len())?;
            Some((i, v.trim().parse().ok()))
        })
        .collect()
}

fn save(o: &Originals) {
    if o.is_empty() {
        let _ = std::fs::remove_file(saved_file());
    } else if let Err(e) = crate::conf::write_atomic(&saved_file(), to_text(o)) {
        tracing::warn!("windows settings: cannot save the original ones: {e}");
    }
}

/// Settings left changed by a Wixen-Shell that did not exit cleanly: put them back.
pub fn recover() {
    let Ok(text) = std::fs::read_to_string(saved_file()) else {
        return;
    };
    write_all(&parse(&text));
    let _ = std::fs::remove_file(saved_file());
    tracing::info!("windows settings: put back after an unclean exit");
}

/// Give `which` settings the value Wixen-Shell wants (those that have it, or that are changed
/// already, are left alone).
pub fn change(which: &[usize]) {
    let mut o = originals();
    let new: Originals = which
        .iter()
        .filter(|i| !o.contains_key(i))
        .filter_map(|&i| Some((i, read(&SETTINGS[i])?)))
        .filter(|&(i, v)| v != Some(SETTINGS[i].want))
        .collect();
    if new.is_empty() {
        return;
    }
    o.extend(&new);
    // Saved before changing anything, for a start after a hard kill.
    save(&o);
    drop(o);
    for &i in new.keys() {
        let on = if SETTINGS[i].want == 0 { "off" } else { "on" };
        tracing::info!("windows settings: {} {on} while Wixen-Shell runs", SETTINGS[i].name);
    }
    write_all(&new.into_keys().map(|i| (i, Some(SETTINGS[i].want))).collect());
}

/// Put back those of `which` that `change` changed.
pub fn restore(which: &[usize]) {
    let old: Originals = originals()
        .iter()
        .filter(|(i, _)| which.contains(i))
        .map(|(&i, &v)| (i, v))
        .collect();
    if old.is_empty() {
        return;
    }
    write_all(&old);
    let mut o = originals();
    o.retain(|i, _| !old.contains_key(i));
    save(&o);
}

/// Put back everything `change` changed.
pub fn restore_all() {
    restore(&Vec::from_iter(0..SETTINGS.len()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_file_keeps_the_originals() {
        let o = Originals::from([(0, None), (1, Some(1)), (5, Some(1))]);
        assert_eq!(to_text(&o), "0=absent\n1=1\n5=1\n");
        assert_eq!(parse(&to_text(&o)), o);
        // Damaged, or from a later version: what is known is still put back.
        assert_eq!(parse("5=1\n99=1\n\nx=1\n6"), Originals::from([(5, Some(1))]));
        // The numbers other versions wrote.
        let name = |which: &[usize]| SETTINGS[which[0]].name;
        assert_eq!((name(SNAP), name(FOCUS_TRACKING)), ("Snap", "focus tracking"));
    }
}
