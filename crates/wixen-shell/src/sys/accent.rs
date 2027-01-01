//! Windows' accent colour while Wixen-Shell runs: taken from the wallpaper
//! (`wixen:auto_accent_color`) and shown on title bars and window borders
//! (`wixen:accent_title_bars`).
//!
//! Both are registry values. What they were is saved in a file before they change, and put back
//! on exit, or by the next start after a hard kill. Going back to a colour chosen by hand puts that
//! colour back too (Windows keeps the last automatic one otherwise). Windows takes a new automatic
//! colour only when the wallpaper changes: the one there was is kept in another file when it goes,
//! and put back at the next start if the wallpaper is still the same. Without it (the first start,
//! another wallpaper since), it shows from the next wallpaper.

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
const VALUES: [(PCWSTR, PCWSTR); 10] = [
    (DESKTOP, w!("AutoColorization")),
    (DWM, w!("ColorPrevalence")),
    // Where Windows keeps the accent colour (from the wallpaper or chosen by hand).
    (DWM, w!("AccentColor")),
    (DWM, w!("ColorizationColor")),
    (DWM, w!("ColorizationAfterglow")),
    (ACCENT, w!("AccentColorMenu")),
    (ACCENT, w!("StartColorMenu")),
    (ACCENT, w!("AccentPalette")),
    // Never changed: the wallpaper, and the colour Windows found in it.
    (DESKTOP, w!("WallPaper")),
    (DESKTOP, w!("ImageColor")),
];

/// A setting: the value turned on (1), then the values saved with it.
const AUTO_COLOR: &[usize] = &[0, 2, 3, 4, 5, 6, 7];
const TITLE_BARS: &[usize] = &[1];
/// The accent colour, and the wallpaper it was taken from.
const COLORS: &[usize] = &[2, 3, 4, 5, 6, 7];
const PALETTE: usize = 7;
const WALLPAPER: &[usize] = &[8, 9];

/// A registry value as read: its type and bytes (None: it did not exist).
type Raw = Option<(u32, Vec<u8>)>;

/// The values changed, as they were: (index in VALUES, value).
static SAVED: Mutex<Vec<(usize, Raw)>> = Mutex::new(Vec::new());

fn saved_file() -> PathBuf {
    crate::conf::default_path().with_file_name("accent.saved")
}

/// The automatic colour as it last was, and its wallpaper.
fn auto_file() -> PathBuf {
    crate::conf::default_path().with_file_name("accent-auto.saved")
}

fn read(i: usize) -> Raw {
    let (key, name) = VALUES[i];
    // (Room for the path of the wallpaper.)
    let mut data = [0u8; 1024];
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

/// Write the values of `saved` back. The automatic colour they replace is kept first, for
/// [`bring_back_auto`]: not the colour from before, still there when Windows has taken none from the
/// wallpaper, nor one chosen by hand since.
fn put_back(saved: &[(usize, Raw)]) {
    let (key, name) = VALUES[AUTO_COLOR[0]];
    let replaced = saved.iter().any(|(i, v)| *i == PALETTE && read(*i) != *v);
    if replaced && get_dword(key, name) == Some(1) {
        let auto: Vec<(usize, Raw)> = COLORS.iter().chain(WALLPAPER).map(|&i| (i, read(i))).collect();
        if let Err(e) = crate::conf::write_atomic(&auto_file(), format_saved(&auto)) {
            tracing::warn!("accent: cannot keep the automatic colour: {e}");
        }
    }
    for (i, v) in saved {
        write(*i, v);
    }
}

/// The colours of `kept` if they were taken from the wallpaper there is (`now`), else none.
fn colors_for(kept: Vec<(usize, Raw)>, now: impl Fn(usize) -> Raw) -> Vec<(usize, Raw)> {
    let same = WALLPAPER.iter().all(|&i| kept.contains(&(i, now(i))));
    kept.into_iter().filter(|(i, _)| same && COLORS.contains(i)).collect()
}

/// The automatic colour just turned on: Windows waits for another wallpaper to take one, so the
/// one kept for this wallpaper comes back.
fn bring_back_auto() {
    let Ok(text) = std::fs::read_to_string(auto_file()) else {
        return;
    };
    let colors = colors_for(parse_saved(&text), read);
    for (i, v) in &colors {
        write(*i, v);
    }
    if !colors.is_empty() {
        tracing::info!("accent: the colour of this wallpaper is back");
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
        if setting == AUTO_COLOR {
            bring_back_auto();
        }
        return true;
    }
    if !on && changed_by_us {
        let (mine, others): (Vec<_>, Vec<_>) = std::mem::take(saved)
            .into_iter()
            .partition(|(i, _)| setting.contains(i));
        put_back(&mine);
        *saved = others;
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
        broadcast_setting(w!("ImmersiveColorSet"), 1000);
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
    put_back(&saved);
    saved.clear();
    save_file(&saved);
    // (Wixen-Shell stops: not held by the programs that do not answer.)
    broadcast_setting(w!("ImmersiveColorSet"), 200);
}

/// Settings left changed by a Wixen-Shell that did not stop cleanly: put them back.
pub fn recover() {
    let Ok(text) = std::fs::read_to_string(saved_file()) else {
        return;
    };
    put_back(&parse_saved(&text));
    let _ = std::fs::remove_file(saved_file());
    broadcast_setting(w!("ImmersiveColorSet"), 1000);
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
        assert_eq!(parse_saved("0=4:0g\n10=4:00\nx=absent\n1=4:010\n"), vec![]);
    }

    #[test]
    fn the_automatic_colour_comes_back_for_its_wallpaper_only() {
        let (picture, color) = (Some((1, vec![b'a', 0, 0, 0])), Some((4, vec![8, 0x55, 0xc0, 0xaf])));
        let colors = vec![(2, Some((4, vec![1, 2, 3, 0xff]))), (7, None)];
        let mut kept = colors.clone();
        kept.extend([(8, picture.clone()), (9, color.clone())]);
        let now = |picture: &Raw, color: &Raw| {
            let (picture, color) = (picture.clone(), color.clone());
            move |i| if i == 8 { picture.clone() } else { color.clone() }
        };
        // Through the file, and without the wallpaper: it is never written.
        let kept = parse_saved(&format_saved(&kept));
        assert_eq!(colors_for(kept.clone(), now(&picture, &color)), colors);
        // Another picture, or the same file with something else in it.
        assert_eq!(colors_for(kept.clone(), now(&None, &color)), vec![]);
        assert_eq!(colors_for(kept, now(&picture, &None)), vec![]);
        // A file without its wallpaper is not trusted.
        assert_eq!(colors_for(colors, now(&picture, &color)), vec![]);
    }
}
