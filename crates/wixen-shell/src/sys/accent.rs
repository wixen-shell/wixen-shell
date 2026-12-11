//! Windows' accent colour while Wixen-Shell runs: taken from the wallpaper
//! (`wixen:auto_accent_color`) and shown on title bars and window borders
//! (`wixen:accent_title_bars`).
//!
//! Both are registry values. What they were is saved in a file before they change, and put back
//! on exit, or by the next start after a hard kill. Going back to a colour chosen by hand puts that
//! colour back too (Windows keeps the last automatic one otherwise). Windows takes a new automatic
//! colour only when the wallpaper changes: turned on here, it shows from the next wallpaper.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_VALUE_TYPE, RRF_RT_ANY,
};
use wixen_core::config::Config;

use crate::sys::win32::{broadcast_setting, get_dword, set_dword};

const DESKTOP: PCWSTR = w!(r"Control Panel\Desktop");
const DWM: PCWSTR = w!(r"Software\Microsoft\Windows\DWM");
const ACCENT: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent");

/// The registry values saved and put back (indices below).
const VALUES: [(PCWSTR, PCWSTR); 8] = [
    (DESKTOP, w!("AutoColorization")),
    (DWM, w!("ColorPrevalence")),
    // Where Windows keeps the accent colour (from the wallpaper or chosen by hand).
    (DWM, w!("AccentColor")),
    (DWM, w!("ColorizationColor")),
    (DWM, w!("ColorizationAfterglow")),
    (ACCENT, w!("AccentColorMenu")),
    (ACCENT, w!("StartColorMenu")),
    (ACCENT, w!("AccentPalette")),
];

/// A setting: the value turned on (1), then the values saved with it.
const AUTO_COLOR: &[usize] = &[0, 2, 3, 4, 5, 6, 7];
const TITLE_BARS: &[usize] = &[1];

/// A registry value as read: its type and bytes (None: it did not exist).
type Raw = Option<(u32, Vec<u8>)>;

/// The values changed, as they were: (index in VALUES, value).
static SAVED: Mutex<Vec<(usize, Raw)>> = Mutex::new(Vec::new());

fn saved_file() -> PathBuf {
    crate::conf::default_path().with_file_name("accent.saved")
}

fn read(i: usize) -> Raw {
    let (key, name) = VALUES[i];
    let mut data = [0u8; 64];
    let mut size = data.len() as u32;
    let mut ty = REG_VALUE_TYPE(0);
    // SAFETY: the pointers and size describe `ty` and `data`, which outlive the call.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_ANY,
            Some(&mut ty),
            Some(data.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok();
    ok.then(|| (ty.0, data[..size as usize].to_vec()))
}

fn write(i: usize, v: &Raw) {
    let (key, name) = VALUES[i];
    // SAFETY: the pointer and size describe the bytes of `v`, which outlive the call.
    unsafe {
        let _ = match v {
            Some((ty, bytes)) => RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                name,
                *ty,
                Some(bytes.as_ptr() as *const c_void),
                bytes.len() as u32,
            ),
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name),
        };
    }
}

/// One line per value: `index=type:hex`, or `index=absent`.
fn format_saved(saved: &[(usize, Raw)]) -> String {
    saved
        .iter()
        .map(|(i, v)| match v {
            Some((ty, bytes)) => {
                let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
                format!("{i}={ty}:{hex}\n")
            }
            None => format!("{i}=absent\n"),
        })
        .collect()
}

/// The lines of [`format_saved`] that can be read back (others are skipped).
fn parse_saved(text: &str) -> Vec<(usize, Raw)> {
    text.lines()
        .filter_map(|line| {
            let (i, v) = line.split_once('=')?;
            let i: usize = i.trim().parse().ok().filter(|&i| i < VALUES.len())?;
            if v.trim() == "absent" {
                return Some((i, None));
            }
            let (ty, hex) = v.trim().split_once(':')?;
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|k| u8::from_str_radix(hex.get(k..k + 2)?, 16).ok())
                .collect::<Option<Vec<u8>>>()?;
            Some((i, Some((ty.parse().ok()?, bytes))))
        })
        .collect()
}

fn save_file(saved: &[(usize, Raw)]) {
    if saved.is_empty() {
        let _ = std::fs::remove_file(saved_file());
    } else if let Err(e) = crate::conf::write_atomic(&saved_file(), format_saved(saved)) {
        tracing::warn!("accent: cannot save the original settings: {e}");
    }
}

/// Turn `setting` on (its values saved first), or put it back as it was. True if it changed.
fn set(setting: &[usize], on: bool, saved: &mut Vec<(usize, Raw)>) -> bool {
    let (key, name) = VALUES[setting[0]];
    let changed_by_us = saved.iter().any(|(i, _)| *i == setting[0]);
    if on && !changed_by_us && get_dword(key, name) != Some(1) {
        saved.extend(setting.iter().map(|&i| (i, read(i))));
        // Saved before changing anything, for a start after a hard kill.
        save_file(saved);
        set_dword(key, name, Some(1));
        return true;
    }
    if !on && changed_by_us {
        saved.retain(|(i, v)| {
            let mine = setting.contains(i);
            if mine {
                write(*i, v);
            }
            !mine
        });
        save_file(saved);
        return true;
    }
    false
}

/// The accent settings as `cfg` asks: turned on, or put back as they were.
pub fn apply(cfg: &Config) {
    let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    let auto = set(AUTO_COLOR, cfg.auto_accent_color, &mut saved);
    let bars = set(TITLE_BARS, cfg.accent_title_bars, &mut saved);
    if auto || bars {
        broadcast_setting(w!("ImmersiveColorSet"));
        tracing::info!(
            "accent: automatic colour {}, on title bars {}",
            cfg.auto_accent_color,
            cfg.accent_title_bars
        );
    }
}

/// Put back everything `apply` changed.
pub fn restore() {
    let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    if saved.is_empty() {
        return;
    }
    for (i, v) in saved.drain(..) {
        write(i, &v);
    }
    save_file(&saved);
    broadcast_setting(w!("ImmersiveColorSet"));
}

/// Settings left changed by a Wixen-Shell that did not stop cleanly: put them back.
pub fn recover() {
    let Ok(text) = std::fs::read_to_string(saved_file()) else {
        return;
    };
    for (i, v) in parse_saved(&text) {
        write(i, &v);
    }
    let _ = std::fs::remove_file(saved_file());
    broadcast_setting(w!("ImmersiveColorSet"));
    tracing::info!("accent: settings put back after an unclean exit");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn originals_survive_the_file() {
        let saved = vec![
            (0, Some((4, vec![0, 0, 0, 0]))),
            (7, Some((3, vec![0xf6, 0xc8, 0x79, 0, 0x88]))),
            (2, None),
        ];
        assert_eq!(parse_saved(&format_saved(&saved)), saved);
        // Unreadable lines and unknown indices are not put back.
        assert_eq!(parse_saved("0=4:0g\n9=4:00\nx=absent\n1=4:010\n"), vec![]);
    }
}
