//! Colours follow Windows: the accent colour (Settings > Personalisation > Colours) and the
//! light / dark mode. They replace the colours of the config (bar, borders) and are read again
//! when Windows changes them.

use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY};
use wixen_core::config::{BarConfig, Config, Glass};

use crate::sys::win32::get_dword;

const PERSONALIZE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const ACCENT: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent");
const DWM: PCWSTR = w!("Software\\Microsoft\\Windows\\DWM");

/// What Windows says, as read from the registry (also used to notice changes).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Source {
    /// Shell (taskbar, Start) in light mode.
    pub(crate) light: bool,
    /// "Show accent colour on Start and taskbar".
    accent_taskbar: bool,
    /// Accent palette, light to dark: light3, light2, light1, base, dark1, dark2, dark3 (0xRRGGBB).
    pub(crate) palette: [u32; 7],
}

fn palette() -> Option<[u32; 7]> {
    let mut data = [0u8; 32];
    let mut size = 32u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            ACCENT,
            w!("AccentPalette"),
            RRF_RT_REG_BINARY,
            None,
            Some(data.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok();
    if !ok || size < 28 {
        return None;
    }
    let mut p = [0u32; 7];
    for (i, c) in p.iter_mut().enumerate() {
        let b = &data[i * 4..i * 4 + 3];
        *c = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
    }
    Some(p)
}

/// Shades of one colour (when Windows gives no palette): lighter first.
fn shades(base: u32) -> [u32; 7] {
    let mix = |to: u32, t: f32| {
        let ch = |s: u32| {
            let (a, b) = (((base >> s) & 0xFF) as f32, ((to >> s) & 0xFF) as f32);
            ((a + (b - a) * t).round() as u32) << s
        };
        ch(16) | ch(8) | ch(0)
    };
    [
        mix(0xFFFFFF, 0.6),
        mix(0xFFFFFF, 0.4),
        mix(0xFFFFFF, 0.2),
        base,
        mix(0, 0.2),
        mix(0, 0.4),
        mix(0, 0.6),
    ]
}

pub fn read() -> Source {
    let light = get_dword(PERSONALIZE, w!("SystemUsesLightTheme")).is_some_and(|v| v != 0);
    let accent_taskbar = get_dword(PERSONALIZE, w!("ColorPrevalence")).is_some_and(|v| v != 0);
    let palette = palette().unwrap_or_else(|| {
        // DWM's AccentColor is 0xAABBGGRR.
        let abgr = get_dword(DWM, w!("AccentColor")).unwrap_or(0xFFD77800);
        shades(((abgr & 0xFF) << 16) | (abgr & 0xFF00) | ((abgr >> 16) & 0xFF))
    });
    Source {
        light,
        accent_taskbar,
        palette,
    }
}

/// The bar's (and launcher's, panels', banner's) colours for this Windows look.
pub fn apply_bar(bar: &mut BarConfig, s: &Source) {
    let accent = s.palette[3];
    if s.light {
        bar.background = if s.accent_taskbar { s.palette[1] } else { 0xEEEEEE };
        bar.text = 0x1A1A1A;
        bar.dim = 0x4A4A4A;
        bar.warning = 0xC42B1C;
    } else {
        bar.background = if s.accent_taskbar { s.palette[5] } else { 0x1C1C1C };
        bar.text = 0xFFFFFF;
        bar.dim = 0x9D9D9D;
        bar.warning = 0xFF99A4;
    }
    bar.accent = accent;
}

/// All the colours of `cfg` from Windows, and how opaque its panels are, from `set`: the
/// configuration as written.
pub fn apply(cfg: &mut Config, set: &Config, s: &Source) {
    apply_bar(&mut cfg.bar, s);
    // The palette goes from light to dark, the accent itself in the middle.
    cfg.active_border = Some(s.palette[(3 - cfg.active_border_accent.clamp(-1, 1)) as usize]);
    cfg.inactive_border = Some(if s.light { 0xAAAAAA } else { 0x595959 });
    // (A light colour hides more of what is behind it. Opaque stays opaque.)
    let shown = |mut g: Glass| {
        if s.light && g.opacity < 1.0 {
            g.opacity *= set.panels_light_factor;
        }
        g
    };
    cfg.bar.panels = shown(set.bar.panels);
    cfg.bar.glass = shown(set.bar.glass);
    cfg.launcher.glass = shown(set.launcher.glass);
    cfg.dock_glass = shown(set.dock_glass);
    cfg.overview_glass = shown(set.overview_glass);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_mode_lowers_the_opacities_and_the_dark_one_gives_them_back() {
        let text = "general {\n panels_opacity = 0.5\n panels_light_factor = 0.8\n}\n\
                    dock:opacity = 0.25\nbar:opacity = 1\n";
        let parsed = wixen_core::config::parse(text, "test.conf".as_ref(), &|_| unreachable!());
        assert!(parsed.diags.is_empty(), "{:?}", parsed.diags);
        let set = parsed.config;
        let of = |c: &Config| {
            [
                c.bar.panels,
                c.launcher.glass,
                c.overview_glass,
                c.dock_glass,
                c.bar.glass,
            ]
            .map(|g| g.opacity)
        };
        let mut cfg = set.clone();
        for (light, opacities) in [
            (true, [0.4, 0.4, 0.4, 0.2, 1.0]),
            // (Another accent colour: not lowered twice.)
            (true, [0.4, 0.4, 0.4, 0.2, 1.0]),
            (false, [0.5, 0.5, 0.5, 0.25, 1.0]),
        ] {
            let s = Source {
                light,
                ..Default::default()
            };
            apply(&mut cfg, &set, &s);
            assert_eq!(of(&cfg), opacities);
        }
    }
}
