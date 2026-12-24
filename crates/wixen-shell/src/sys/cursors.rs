//! KDE's Breeze mouse pointers (LGPL-3.0-or-later: see assets/cursors/COPYING-ICONS), light or
//! dark, their outline in Windows' accent colour or not (`wixen:breeze_*_cursor`).
//!
//! They are rendered from the SVG sources at the pointer size, written as .cur / .ani files next
//! to the config, and set with SetSystemCursor: for the session only, never in the user's profile.
//! SPI_SETCURSORS puts the user's own pointers back (on exit, and on the next start after a kill).

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{anyhow, Context, Result};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use windows::core::{w, HSTRING};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::{Config, CursorTheme};

use crate::sys::theme::Source;
use crate::sys::win32::get_dword;

macro_rules! svg {
    ($t:literal, $n:expr) => {
        include_str!(concat!("../../../../assets/cursors/", $t, "/", $n, ".svg"))
    };
}

macro_rules! frames {
    ($t:literal, $n:literal) => {
        frames!($t, $n; "01" "02" "03" "04" "05" "06" "07" "08" "09" "10" "11" "12" "13" "14" "15"
            "16" "17" "18" "19" "20" "21" "22" "23")
    };
    ($t:literal, $n:literal; $($i:literal)*) => {
        [$(svg!($t, concat!($n, "-", $i))),*]
    };
}

/// Windows' pointer roles, in the order of [`Pointers::stat`].
const IDS: [SYSTEM_CURSOR_ID; 13] = [
    OCR_NORMAL,
    OCR_IBEAM,
    OCR_CROSS,
    OCR_UP,
    OCR_SIZENWSE,
    OCR_SIZENESW,
    OCR_SIZEWE,
    OCR_SIZENS,
    OCR_SIZEALL,
    OCR_NO,
    OCR_HAND,
    OCR_HELP,
    // OCR_PEN (handwriting): not in the windows crate.
    SYSTEM_CURSOR_ID(32631),
];

/// One Breeze theme: the SVG of each pointer.
struct Pointers {
    stat: [&'static str; 13],
    wait: [&'static str; 23],
    progress: [&'static str; 23],
}

macro_rules! pointers {
    ($t:literal) => {
        Pointers {
            stat: [
                svg!($t, "default"),
                svg!($t, "text"),
                svg!($t, "crosshair"),
                svg!($t, "up-arrow"),
                svg!($t, "size_fdiag"),
                svg!($t, "size_bdiag"),
                svg!($t, "size_hor"),
                svg!($t, "size_ver"),
                svg!($t, "fleur"),
                svg!($t, "not-allowed"),
                svg!($t, "pointer"),
                svg!($t, "help"),
                svg!($t, "pencil"),
            ],
            wait: frames!($t, "wait"),
            progress: frames!($t, "progress"),
        }
    };
}

const BREEZE: Pointers = pointers!("Breeze");
const BREEZE_LIGHT: Pointers = pointers!("Breeze_Light");

/// Breeze's frame time is 30 ms; .ani counts in 1/60 s.
const JIFFIES_PER_FRAME: u32 = 2;

/// Our pointers are set (SPI_SETCURSORS is needed to put the user's back).
static APPLIED: AtomicBool = AtomicBool::new(false);

/// Breeze's outline: white in the dark theme, black at 60 % in the light one.
const OUTLINE_DARK: &str = "fill=\"#fff\"";
const OUTLINE_LIGHT: &str = "opacity=\".6\"";
/// The two colours of the busy ring and of the resize dots.
const SPOTS: [&str; 2] = ["\"#46a7ac\"", "\"#d4497f\""];
/// The help disc.
const BLUE: &str = "\"#3daee9\"";
/// Breeze's dark fill.
const DARK: u32 = 0x232629;

fn hex(rgb: u32) -> String {
    format!("\"#{rgb:06x}\"")
}

/// Breeze's own colours for an accent one: how a theme's SVGs are recoloured.
struct Paint {
    outline: &'static str,
    accent: u32,
    blue: u32,
    /// The resize dots.
    dots: [u32; 2],
    /// The busy ring.
    ring: [u32; 2],
}

impl Paint {
    fn new(light: bool, s: &Source) -> Self {
        let accent = s.palette[3];
        if light {
            // A white disc in an accent rim: the ring in the accent and its dark shade; the help
            // disc in the accent under its dark question mark.
            Paint {
                outline: OUTLINE_LIGHT,
                accent,
                blue: accent,
                dots: [accent; 2],
                ring: [accent, s.palette[5]],
            }
        } else {
            // An accent disc: the ring in the dark fill and a light accent; the help disc dark
            // under its question mark, which takes the accent with the outlines.
            Paint {
                outline: OUTLINE_DARK,
                accent,
                blue: DARK,
                dots: [accent; 2],
                ring: [DARK, s.palette[0]],
            }
        }
    }

    /// `svg` recoloured; `ring`: a frame of the busy ring (else the dots take the spot colours).
    fn svg(&self, svg: &str, ring: bool) -> String {
        let mut s = svg
            .replace(self.outline, &format!("fill={}", hex(self.accent)))
            .replace(BLUE, &hex(self.blue));
        let spots = if ring { self.ring } else { self.dots };
        for (from, to) in SPOTS.iter().zip(spots) {
            s = s.replace(from, &hex(to));
        }
        s
    }
}

/// The pointer at `size` px (straight-alpha BGRA, top row first) and its hotspot.
fn render(svg: &str, size: u32) -> Result<(Vec<u8>, (u16, u16))> {
    let opt = usvg::Options::default();
    let tree = usvg::Tree::from_str(svg, &opt)?;
    let scale = size as f32 / tree.size().width();
    let mut pix = Pixmap::new(size, size).ok_or_else(|| anyhow!("pointer size {size}"))?;
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut pix.as_mut());
    // The hotspot is a hidden 1 px square: parsed again with it shown, to get where it lands.
    let shown = usvg::Tree::from_str(&svg.replace("display=\"none\"", ""), &opt)?;
    let spot = shown
        .node_by_id("hotspot")
        .and_then(|n| n.abs_bounding_box())
        .ok_or_else(|| anyhow!("no hotspot"))?;
    let at = |c: f32| ((c * scale) as u16).min(size as u16 - 1);
    let hot = (at(spot.x() + spot.width() / 2.0), at(spot.y() + spot.height() / 2.0));
    let bgra = pix
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.blue(), c.green(), c.red(), c.alpha()]
        })
        .collect();
    Ok((bgra, hot))
}

/// A .cur file holding one 32-bit image.
fn cur_file(bgra: &[u8], size: u32, hot: (u16, u16)) -> Vec<u8> {
    let mask_row = size.div_ceil(32) * 4;
    let image_len = 40 + bgra.len() as u32 + mask_row * size;
    let mut f = Vec::with_capacity(22 + image_len as usize);
    // ICONDIR (type 2: cursor), then its one entry (a size of 256 is written 0).
    for v in [0u16, 2, 1] {
        f.extend(v.to_le_bytes());
    }
    f.extend([size as u8, size as u8, 0, 0]);
    f.extend(hot.0.to_le_bytes());
    f.extend(hot.1.to_le_bytes());
    f.extend(image_len.to_le_bytes());
    f.extend(22u32.to_le_bytes());
    // BITMAPINFOHEADER: the height counts the colour image and the AND mask.
    for v in [40u32, size, size * 2] {
        f.extend(v.to_le_bytes());
    }
    f.extend(1u16.to_le_bytes());
    f.extend(32u16.to_le_bytes());
    f.extend([0u8; 24]);
    // Bottom row first.
    for row in bgra.chunks_exact(size as usize * 4).rev() {
        f.extend(row);
    }
    // AND mask all clear: the alpha channel does the shape.
    f.resize(f.len() + (mask_row * size) as usize, 0);
    f
}

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut c = id.to_vec();
    c.extend((data.len() as u32).to_le_bytes());
    c.extend(data);
    if data.len() % 2 == 1 {
        c.push(0);
    }
    c
}

/// An .ani file: `frames` (.cur files) shown in turn, looping.
fn ani_file(frames: &[Vec<u8>]) -> Vec<u8> {
    let n = frames.len() as u32;
    // ANIHEADER: size, frames, steps, 4 unused (cx, cy, bit count, planes), rate, AF_ICON.
    let anih: Vec<u8> = [36, n, n, 0, 0, 0, 0, JIFFIES_PER_FRAME, 1]
        .iter()
        .flat_map(|v: &u32| v.to_le_bytes())
        .collect();
    let mut fram = b"fram".to_vec();
    for f in frames {
        fram.extend(chunk(b"icon", f));
    }
    let mut acon = b"ACON".to_vec();
    acon.extend(chunk(b"anih", &anih));
    acon.extend(chunk(b"LIST", &fram));
    chunk(b"RIFF", &acon)
}

/// The pointer size Windows uses: its "pointer size" setting at the system DPI.
// shortcut: one size, at the system DPI; a monitor at another scale gets it stretched by Windows.
// Upgrade to multi-size .cur files if that looks blurry.
fn pointer_size() -> u32 {
    let base = get_dword(w!(r"Control Panel\Cursors"), w!("CursorBaseSize")).unwrap_or(32);
    let dpi = unsafe { GetDpiForSystem() }.max(96);
    (base * dpi / 96).clamp(16, 256)
}

fn set_cursor(file: &Path, data: &[u8], id: SYSTEM_CURSOR_ID) -> Result<()> {
    crate::conf::create_new(file)
        .and_then(|mut f| f.write_all(data))
        .with_context(|| file.display().to_string())?;
    unsafe {
        let cur = LoadCursorFromFileW(&HSTRING::from(file.as_os_str()))?;
        // SetSystemCursor takes the cursor (and destroys it).
        SetSystemCursor(cur, id)?;
    }
    Ok(())
}

/// Breeze's pointers as `cfg` asks, for Windows' colours `s`.
pub fn apply(s: &Source, cfg: &Config) {
    if let Err(e) = try_apply(s, cfg) {
        tracing::warn!("breeze pointers: {e:#}");
    }
}

fn try_apply(s: &Source, cfg: &Config) -> Result<()> {
    let light = match cfg.breeze_theme_cursor {
        CursorTheme::Auto => s.light,
        CursorTheme::Light => true,
        CursorTheme::Dark => false,
    };
    let set = if light { &BREEZE_LIGHT } else { &BREEZE };
    let paint = cfg.breeze_accent_cursor.then(|| Paint::new(light, s));
    let svg = |svg: &str, ring| paint.as_ref().map_or(svg.to_string(), |p| p.svg(svg, ring));
    let size = pointer_size();
    let dir = crate::conf::default_path().with_file_name("cursors");
    std::fs::create_dir_all(&dir)?;
    APPLIED.store(true, Ordering::SeqCst);
    for (id, src) in IDS.into_iter().zip(set.stat) {
        let (bgra, hot) = render(&svg(src, false), size)?;
        set_cursor(&dir.join(format!("{}.cur", id.0)), &cur_file(&bgra, size, hot), id)?;
    }
    for (id, frames, name) in [
        (OCR_WAIT, &set.wait, "wait"),
        (OCR_APPSTARTING, &set.progress, "progress"),
    ] {
        let curs = frames
            .iter()
            .map(|src| {
                let (bgra, hot) = render(&svg(src, true), size)?;
                Ok(cur_file(&bgra, size, hot))
            })
            .collect::<Result<Vec<_>>>()?;
        set_cursor(&dir.join(format!("{name}.ani")), &ani_file(&curs), id)?;
    }
    let accent = paint.map(|p| format!(", #{:06x}", p.accent)).unwrap_or_default();
    tracing::info!(
        "breeze pointers set ({}, {size} px{accent})",
        if light { "light" } else { "dark" }
    );
    Ok(())
}

/// The user's own pointers back, if ours are set.
pub fn restore() {
    if APPLIED.swap(false, Ordering::SeqCst) {
        recover();
    }
}

/// The user's own pointers back, whatever is set (ours may be left by a Wixen-Shell killed).
pub fn recover() {
    unsafe {
        let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, None, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pointer_renders_with_its_hotspot_inside() {
        let mut s = Source::default();
        s.palette = [0x99ebff, 0x4cc2ff, 0x0091f8, 0x0078d4, 0x0067c0, 0x003e92, 0x001a68];
        for (light, set) in [(false, &BREEZE), (true, &BREEZE_LIGHT)] {
            let paint = Paint::new(light, &s);
            let frames = set.wait.iter().chain(&set.progress).map(|f| (*f, true));
            for (svg, ring) in set.stat.iter().map(|f| (*f, false)).chain(frames) {
                let painted = paint.svg(svg, ring);
                assert!(painted.contains("#0078d4"), "outline not recoloured");
                let (bgra, hot) = render(&painted, 48).unwrap();
                assert_eq!(bgra.len(), 48 * 48 * 4);
                assert!(bgra.chunks(4).any(|p| p[3] > 0), "empty pointer");
                assert!(hot.0 < 48 && hot.1 < 48);
            }
            // The arrow's tip.
            assert_eq!(render(set.stat[0], 32).unwrap().1, (4, 4));
        }
    }

    #[test]
    fn cur_and_ani_layout() {
        let cur = cur_file(&[0; 32 * 32 * 4], 32, (4, 5));
        assert_eq!(cur.len(), 22 + 40 + 32 * 32 * 4 + 4 * 32);
        assert_eq!(&cur[10..14], &[4, 0, 5, 0]);
        let ani = ani_file(&[cur.clone(), cur]);
        assert_eq!(&ani[..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(ani[4..8].try_into().unwrap()) as usize,
            ani.len() - 8
        );
    }
}
