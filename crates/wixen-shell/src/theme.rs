//! Colours follow Windows: the accent colour (Settings > Personalisation > Colours) and the
//! light / dark mode. They replace the colours of the config (bar, borders) and are read again
//! when Windows changes them.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD};
use wixen_core::config::{BarConfig, Config};

const PERSONALIZE: PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const ACCENT: PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent");
const DWM: PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\DWM");

/// What Windows says, as read from the registry (also used to notice changes).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Source {
    /// Shell (taskbar, Start) in light mode.
    light: bool,
    /// "Show accent colour on Start and taskbar".
    accent_taskbar: bool,
    /// Accent palette, light to dark: light3, light2, light1, base, dark1, dark2, dark3 (0xRRGGBB).
    palette: [u32; 7],
}

fn dword(key: PCWSTR, value: &str) -> Option<u32> {
    let name: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut data = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut _ as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(data)
}

fn palette() -> Option<[u32; 7]> {
    let name: Vec<u16> = "AccentPalette\0".encode_utf16().collect();
    let mut data = [0u8; 32];
    let mut size = 32u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            ACCENT,
            PCWSTR(name.as_ptr()),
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
    let light = dword(PERSONALIZE, "SystemUsesLightTheme").is_some_and(|v| v != 0);
    let accent_taskbar = dword(PERSONALIZE, "ColorPrevalence").is_some_and(|v| v != 0);
    let palette = palette().unwrap_or_else(|| {
        // DWM's AccentColor is 0xAABBGGRR.
        let abgr = dword(DWM, "AccentColor").unwrap_or(0xFFD77800);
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
        bar.dim = 0x6E6E6E;
        bar.warning = 0xC42B1C;
    } else {
        bar.background = if s.accent_taskbar { s.palette[5] } else { 0x1C1C1C };
        bar.text = 0xFFFFFF;
        bar.dim = 0x9D9D9D;
        bar.warning = 0xFF99A4;
    }
    bar.accent = accent;
}

/// All the colours of `cfg` from Windows.
pub fn apply(cfg: &mut Config, s: &Source) {
    apply_bar(&mut cfg.bar, s);
    cfg.active_border = Some(s.palette[3]);
    cfg.inactive_border = Some(if s.light { 0xAAAAAA } else { 0x595959 });
}
