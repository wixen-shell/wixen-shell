//! Top bar: one AppBar window per monitor (the shell reserves the space, so the work area and the
//! tiles start below it), drawn with Direct2D / DirectWrite.
//!
//! Modules: workspaces (click / scroll), title, clock, date, cpu, ram, disks.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, Once};
use std::time::Instant;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS, TIME_FORMAT_FLAGS};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_METRICS, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::monitor::Monitor;
use crate::stats::Stats;
use crate::win::Win;

/// What the bar of one monitor shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BarState {
    /// (shown, has windows) for each workspace of the monitor, in order.
    pub workspaces: Vec<(bool, bool)>,
    pub title: String,
    /// This monitor is the focused one.
    pub focused: bool,
    /// A window is in real fullscreen on this monitor: hide the bar.
    pub fullscreen: bool,
    /// The main monitor (the only one with the network / volume / notifications modules).
    pub primary: bool,
    /// Minimized windows of the shown workspace: (window id, executable path for the icon).
    pub minimized: Vec<(u64, String)>,
}

#[derive(Clone, Copy, Debug)]
pub enum BarEvent {
    /// Click on the N-th workspace (1-based) of a monitor.
    Workspace { monitor: usize, index: i32 },
    /// Wheel on the bar of a monitor: +1 next, -1 previous.
    Scroll { monitor: usize, delta: i32 },
    /// Click on a minimized window's icon: restore it.
    Restore(u64),
    /// Middle click on it: close it.
    Close(u64),
}

const WM_APPBAR: u32 = WM_APP + 60;
const TIMER_TICK: usize = 1;
const ABN_POSCHANGED: u32 = 1;
const ABN_FULLSCREENAPP: u32 = 2;

/// What a click on the bar lands on.
#[derive(Clone, Debug, PartialEq)]
enum Hit {
    /// N-th workspace pill (1-based).
    Workspace(i32),
    /// A module (`volume`, `network`...).
    Module(&'static str),
    /// A minimized window's icon.
    Window(u64),
    /// A notification-area icon (systray key).
    Tray(String),
}

struct Bar {
    monitor: usize,
    rect: Rect,
    state: BarState,
    target: Option<ID2D1HwndRenderTarget>,
    /// Clickable areas: (x0, x1, what).
    hits: Vec<(f32, f32, Hit)>,
    hidden: bool,
    /// Window icons for this bar's render target (by executable path).
    icons: HashMap<String, Option<ID2D1Bitmap>>,
    /// Width of each workspace pill (it grows / shrinks when the workspace is shown / left).
    pills: Vec<Tween>,
    /// How unfolded the tray accordion is (0..1).
    tray: Tween,
    /// Fingerprint of what is on screen (None: draw at the next paint).
    drawn: Option<u64>,
}

/// Length of the bar's animations.
const ANIM_MS: f32 = 220.0;

/// A value easing towards its target (cubic ease-out).
#[derive(Clone, Copy, Debug)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
}

impl Tween {
    fn fixed(v: f32) -> Self {
        Self {
            from: v,
            to: v,
            start: Instant::now(),
        }
    }

    fn progress(&self, ms: f32) -> f32 {
        if ms <= 0.0 {
            return 1.0;
        }
        (self.start.elapsed().as_secs_f32() * 1000.0 / ms).clamp(0.0, 1.0)
    }

    fn value(&self, ms: f32) -> f32 {
        let t = self.progress(ms);
        let e = 1.0 - (1.0 - t).powi(3);
        self.from + (self.to - self.from) * e
    }

    fn done(&self, ms: f32) -> bool {
        self.progress(ms) >= 1.0 || self.from == self.to
    }

    /// New target; starts from where the value is now.
    fn set(&mut self, to: f32, ms: f32) {
        if to != self.to {
            *self = Self {
                from: self.value(ms),
                to,
                start: Instant::now(),
            };
        }
    }
}

/// The animated values a paint uses.
struct Anim {
    pills: Vec<f32>,
    tray: f32,
}

struct Shared {
    cfg: BarConfig,
    stats: Stats,
    last_sample: Option<Instant>,
    d2d: ID2D1Factory,
    normal: IDWriteTextFormat,
    bold: IDWriteTextFormat,
    /// Segoe Fluent Icons, for the system modules.
    glyph: Option<IDWriteTextFormat>,
    /// Master volume (level, muted), sampled with the other stats.
    volume: Option<(f32, bool)>,
    dw: IDWriteFactory,
    /// Line top -> visual centre of the text, per format (see `center_offset`).
    normal_off: f32,
    bold_off: f32,
}

thread_local! {
    static BARS: RefCell<HashMap<isize, Bar>> = RefCell::new(HashMap::new());
    static SHARED: RefCell<Option<Shared>> = const { RefCell::new(None) };
    static EVENTS: RefCell<VecDeque<BarEvent>> = const { RefCell::new(VecDeque::new()) };
}

/// Bar windows, for the crash handler (the reserved space must be given back).
static APPBARS: Mutex<Vec<isize>> = Mutex::new(Vec::new());

pub fn drain() -> Vec<BarEvent> {
    EVENTS.with(|e| e.borrow_mut().drain(..).collect())
}

fn push(e: BarEvent) {
    EVENTS.with(|q| q.borrow_mut().push_back(e));
    unsafe {
        let _ = PostThreadMessageW(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            WM_APP,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

/// Give back the space reserved by every bar (exit / crash).
pub fn remove_all_appbars() {
    let hs: Vec<isize> = match APPBARS.lock() {
        Ok(mut g) => g.drain(..).collect(),
        Err(p) => p.into_inner().drain(..).collect(),
    };
    for h in hs {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: HWND(h as *mut _),
            ..Default::default()
        };
        unsafe {
            SHAppBarMessage(ABM_REMOVE, &mut abd);
        }
    }
}

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn format_now(time: bool, picture: &str) -> String {
    let pic = wide(picture);
    let mut buf = [0u16; 128];
    let n = unsafe {
        if time {
            GetTimeFormatEx(
                PCWSTR::null(),
                TIME_FORMAT_FLAGS(0),
                None,
                PCWSTR(pic.as_ptr()),
                Some(&mut buf),
            )
        } else {
            GetDateFormatEx(
                PCWSTR::null(),
                ENUM_DATE_FORMATS_FLAGS(0),
                None,
                PCWSTR(pic.as_ptr()),
                Some(&mut buf),
                PCWSTR::null(),
            )
        }
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

/// Something drawn by a module, laid out left to right.
enum Item {
    Text(String, bool, u32),
    /// A changing number: right-aligned in the width of `widest` (its longest value), so that
    /// "9%" becoming "12%" does not shift the modules around it.
    Num {
        text: String,
        widest: String,
        color: u32,
    },
    /// Workspace pills (current width, has windows): `PILL_ACTIVE` wide when shown, `DOT` else.
    Pills(Vec<(f32, bool)>),
    /// Items unfolded by this fraction (0..1), sliding out from their right edge.
    Reveal(f32, Vec<Item>),
    /// Small usage meter (0..1).
    Meter(f64),
    Space(f32),
    /// Icon glyph; `back` is drawn dimmed behind it (the empty bars of a Wi-Fi / volume icon).
    Glyph {
        front: char,
        back: Option<char>,
        color: u32,
    },
    /// Start of a clickable module (zero width).
    Mark(&'static str),
    /// A minimized window: its application icon (executable path), its badge, clickable.
    WinIcon(u64, String, Option<crate::systray::Overlay>),
    /// A notification-area icon: (key, picture stamp, premultiplied BGRA pixels).
    TrayIcon(String, u64, Vec<u8>),
}

/// Size of a minimized window's icon in the bar.
const WIN_ICON: f32 = 18.0;
const WIN_ICON_GAP: f32 = 8.0;
const TRAY_GAP: f32 = 8.0;

/// Segoe Fluent Icons.
mod glyph {
    pub const WIFI: [char; 4] = ['\u{E872}', '\u{E873}', '\u{E874}', '\u{E701}'];
    pub const ETHERNET: char = '\u{E839}';
    pub const OFFLINE: char = '\u{F384}';
    pub const VPN: char = '\u{E705}';
    pub const VOLUME: [char; 4] = ['\u{E992}', '\u{E993}', '\u{E994}', '\u{E995}'];
    pub const MUTE: char = '\u{E74F}';
    pub const BELL: char = '\u{EA8F}';
    pub const CHEVRON_LEFT: char = '\u{E76B}';
    pub const CHEVRON_RIGHT: char = '\u{E76C}';
}

/// The `tray` accordion is unfolded.
static TRAY_OPEN: AtomicBool = AtomicBool::new(false);

const PILL_GAP: f32 = 6.0;
const DOT: f32 = 8.0;
const PILL_ACTIVE: f32 = 26.0;
const METER_W: f32 = 34.0;
const METER_H: f32 = 6.0;
const MODULE_GAP: f32 = 18.0;

/// Space after a pill: a pill appearing (narrower than a dot) brings its gap in with it.
fn pill_gap(w: f32) -> f32 {
    PILL_GAP * (w / DOT).clamp(0.0, 1.0)
}

fn module_items(name: &str, st: &BarState, sh: &Shared, anim: &Anim) -> Vec<Item> {
    let c = &sh.cfg;
    let usage = |frac: f64| if frac > 0.85 { c.warning } else { c.text };
    match name {
        "workspaces" => vec![Item::Pills(
            st.workspaces
                .iter()
                .enumerate()
                .map(|(i, (active, occupied))| {
                    (
                        anim.pills
                            .get(i)
                            .copied()
                            .unwrap_or(if *active { PILL_ACTIVE } else { DOT }),
                        *occupied,
                    )
                })
                .collect(),
        )],
        "title" => {
            if st.title.is_empty() {
                return vec![];
            }
            let mut t: String = st.title.chars().take(70).collect();
            if st.title.chars().count() > 70 {
                t.push('…');
            }
            vec![Item::Text(t, false, if st.focused { c.text } else { c.dim })]
        }
        "clock" => vec![Item::Text(format_now(true, &c.time_format), true, c.text)],
        "date" => vec![Item::Text(format_now(false, &c.date_format), false, c.dim)],
        "cpu" => vec![
            Item::Text("CPU".into(), false, c.dim),
            Item::Space(6.0),
            Item::Num {
                text: format!("{:.0}%", sh.stats.cpu * 100.0),
                widest: "100%".into(),
                color: usage(sh.stats.cpu),
            },
            Item::Space(6.0),
            Item::Meter(sh.stats.cpu),
        ],
        "ram" => vec![
            Item::Text("RAM".into(), false, c.dim),
            Item::Space(6.0),
            Item::Num {
                text: format!("{:.1}/{:.0} Go", sh.stats.ram_used_gb, sh.stats.ram_total_gb),
                widest: format!("{:.1}/{:.0} Go", sh.stats.ram_total_gb, sh.stats.ram_total_gb),
                color: usage(sh.stats.ram),
            },
            Item::Space(6.0),
            Item::Meter(sh.stats.ram),
        ],
        // System modules: on the main monitor only.
        "volume" | "network" | "notifications" | "tray" if !st.primary => vec![],
        "tray" => {
            // Accordion: a chevron that unfolds the icons to its left.
            let icons = crate::systray::icons();
            if icons.is_empty() {
                return vec![];
            }
            let open = TRAY_OPEN.load(Ordering::Relaxed);
            let mut v = Vec::new();
            if anim.tray > 0.001 {
                let mut inner = Vec::new();
                for icon in icons {
                    let key = icon.key();
                    inner.push(Item::TrayIcon(key, icon.stamp, icon.pixels.unwrap_or_default()));
                    inner.push(Item::Space(TRAY_GAP));
                }
                v.push(Item::Reveal(anim.tray, inner));
            }
            v.push(Item::Glyph {
                front: if open {
                    glyph::CHEVRON_RIGHT
                } else {
                    glyph::CHEVRON_LEFT
                },
                back: None,
                color: c.dim,
            });
            v
        }
        "minimized" => {
            let mut v = Vec::new();
            for (i, (id, path)) in st.minimized.iter().enumerate() {
                if i > 0 {
                    v.push(Item::Space(WIN_ICON_GAP));
                }
                v.push(Item::WinIcon(*id, path.clone(), crate::systray::overlay(*id as isize)));
            }
            v
        }
        "volume" => {
            let mut v = Vec::new();
            match sh.volume {
                Some((_, true)) => {
                    v.push(Item::Glyph {
                        front: glyph::MUTE,
                        back: None,
                        color: c.dim,
                    });
                }
                Some((level, false)) => {
                    let i = if level <= 0.001 {
                        0
                    } else {
                        ((level * 3.0).ceil() as usize).clamp(1, 3)
                    };
                    v.push(Item::Glyph {
                        front: glyph::VOLUME[i],
                        back: Some(glyph::VOLUME[3]),
                        color: c.text,
                    });
                    v.push(Item::Space(5.0));
                    v.push(Item::Num {
                        text: format!("{:.0}%", level * 100.0),
                        widest: "100%".into(),
                        color: c.text,
                    });
                }
                None => v.push(Item::Glyph {
                    front: glyph::MUTE,
                    back: None,
                    color: c.dim,
                }),
            }
            v
        }
        "network" => {
            let mut v = Vec::new();
            let st = crate::net::state().unwrap_or_default();
            let color = if st.internet { c.text } else { c.warning };
            match st.link {
                crate::net::Link::None => v.push(Item::Glyph {
                    front: glyph::OFFLINE,
                    back: None,
                    color: c.warning,
                }),
                crate::net::Link::Ethernet => v.push(Item::Glyph {
                    front: glyph::ETHERNET,
                    back: None,
                    color,
                }),
                crate::net::Link::Wifi(q) => {
                    let i = match q {
                        0..=24 => 0,
                        25..=49 => 1,
                        50..=74 => 2,
                        _ => 3,
                    };
                    v.push(Item::Glyph {
                        front: glyph::WIFI[i],
                        back: Some(glyph::WIFI[3]),
                        color,
                    });
                }
            }
            if st.vpn {
                v.push(Item::Space(6.0));
                v.push(Item::Glyph {
                    front: glyph::VPN,
                    back: None,
                    color: c.accent,
                });
            }
            v
        }
        "notifications" => vec![Item::Glyph {
            front: glyph::BELL,
            back: None,
            color: c.text,
        }],
        "disks" => {
            let mut v = Vec::new();
            for (i, d) in sh.stats.disks.iter().enumerate() {
                if i > 0 {
                    v.push(Item::Space(14.0));
                }
                v.push(Item::Text(d.name.clone(), false, c.dim));
                v.push(Item::Space(6.0));
                v.push(Item::Num {
                    text: format!("{:.0}%", d.used * 100.0),
                    widest: "100%".into(),
                    color: usage(d.used),
                });
                v.push(Item::Space(6.0));
                v.push(Item::Meter(d.used));
            }
            v
        }
        _ => vec![],
    }
}

fn text_width(sh: &Shared, s: &str, bold: bool) -> f32 {
    let t: Vec<u16> = s.encode_utf16().collect();
    let fmt = if bold { &sh.bold } else { &sh.normal };
    unsafe {
        let Ok(layout) = sh.dw.CreateTextLayout(&t, fmt, 4000.0, 100.0) else {
            return 0.0;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut m).is_ok() {
            m.widthIncludingTrailingWhitespace
        } else {
            0.0
        }
    }
}

/// Layout of one icon glyph (None without the icon font).
fn glyph_layout(sh: &Shared, ch: char) -> Option<windows::Win32::Graphics::DirectWrite::IDWriteTextLayout> {
    let fmt = sh.glyph.as_ref()?;
    let t: Vec<u16> = ch.to_string().encode_utf16().collect();
    unsafe { sh.dw.CreateTextLayout(&t, fmt, 200.0, 100.0).ok() }
}

fn glyph_metrics(sh: &Shared, ch: char) -> (f32, f32) {
    let Some(l) = glyph_layout(sh, ch) else {
        return (0.0, 0.0);
    };
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = l.GetMetrics(&mut m);
    }
    (m.widthIncludingTrailingWhitespace, m.height)
}

fn items_width(sh: &Shared, items: &[Item]) -> f32 {
    items
        .iter()
        .map(|it| match it {
            Item::Text(s, b, _) => text_width(sh, s, *b),
            Item::Num { text, widest, .. } => text_width(sh, text, false).max(text_width(sh, widest, false)),
            Item::Glyph { front, back, .. } => glyph_metrics(sh, *front)
                .0
                .max(back.map(|b| glyph_metrics(sh, b).0).unwrap_or(0.0)),
            Item::Mark(_) => 0.0,
            Item::WinIcon(..) => WIN_ICON,
            Item::TrayIcon(..) => crate::systray::ICON as f32,
            Item::Pills(p) => {
                let n = p.len();
                p.iter()
                    .enumerate()
                    .map(|(i, (w, _))| w + if i + 1 < n { pill_gap(*w) } else { 0.0 })
                    .sum::<f32>()
            }
            Item::Reveal(f, inner) => items_width(sh, inner) * f,
            Item::Meter(_) => METER_W,
            Item::Space(s) => *s,
        })
        .sum()
}

/// Icon of an executable as a bitmap of this render target (cached).
unsafe fn win_icon(
    rt: &ID2D1RenderTarget,
    icons: &mut HashMap<String, Option<ID2D1Bitmap>>,
    path: &str,
) -> Option<ID2D1Bitmap> {
    use windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_PREMULTIPLIED;
    use windows::Win32::Graphics::Direct2D::D2D1_BITMAP_PROPERTIES;
    if let Some(b) = icons.get(path) {
        return b.clone();
    }
    let bmp = crate::launcher::icon(path, WIN_ICON as u32).and_then(|ic| {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: ic.size,
                height: ic.size,
            },
            Some(ic.bgra.as_ptr() as *const _),
            ic.size * 4,
            &props,
        )
        .ok()
    });
    icons.insert(path.to_string(), bmp.clone());
    bmp
}

/// A premultiplied BGRA `size` × `size` picture as a bitmap of this render target, cached under
/// `prefix` + `stamp` (older pictures with the same prefix are dropped).
unsafe fn cached_bitmap(
    rt: &ID2D1RenderTarget,
    icons: &mut HashMap<String, Option<ID2D1Bitmap>>,
    prefix: &str,
    stamp: u64,
    size: u32,
    px: &[u8],
) -> Option<ID2D1Bitmap> {
    use windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_PREMULTIPLIED;
    use windows::Win32::Graphics::Direct2D::D2D1_BITMAP_PROPERTIES;
    let key = format!("{prefix}{stamp}");
    if let Some(b) = icons.get(&key) {
        return b.clone();
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let b = (px.len() == (size * size * 4) as usize)
        .then(|| {
            rt.CreateBitmap(
                D2D_SIZE_U {
                    width: size,
                    height: size,
                },
                Some(px.as_ptr() as *const _),
                size * 4,
                &props,
            )
            .ok()
        })
        .flatten();
    icons.retain(|k, _| !k.starts_with(prefix));
    icons.insert(key, b.clone());
    b
}

/// Feed what `items` show into `hs` (pictures by their stamp, not their pixels).
fn hash_items(hs: &mut std::collections::hash_map::DefaultHasher, items: &[Item]) {
    for it in items {
        match it {
            Item::Text(s, b, c) => (0u8, s, b, c).hash(hs),
            Item::Num { text, widest, color } => (1u8, text, widest, color).hash(hs),
            Item::Pills(p) => {
                2u8.hash(hs);
                for (w, o) in p {
                    (w.to_bits(), o).hash(hs);
                }
            }
            Item::Reveal(f, inner) => {
                (3u8, f.to_bits()).hash(hs);
                hash_items(hs, inner);
                4u8.hash(hs);
            }
            Item::Meter(f) => (5u8, f.to_bits()).hash(hs),
            Item::Space(s) => (6u8, s.to_bits()).hash(hs),
            Item::Glyph { front, back, color } => (7u8, front, back, color).hash(hs),
            Item::Mark(m) => (8u8, m).hash(hs),
            Item::WinIcon(id, path, badge) => (9u8, id, path, badge.as_ref().map(|o| o.stamp)).hash(hs),
            Item::TrayIcon(key, stamp, _) => (10u8, key, stamp).hash(hs),
        }
    }
}

/// Draw `s` with its left edge at `x`, centred on the bar's height; returns its width.
unsafe fn draw_text(rt: &ID2D1RenderTarget, sh: &Shared, s: &str, bold: bool, col: u32, x: f32, h: f32) -> f32 {
    let t: Vec<u16> = s.encode_utf16().collect();
    let wdt = text_width(sh, s, bold);
    if let Ok(br) = rt.CreateSolidColorBrush(&color(col, 1.0), None) {
        let top = (h / 2.0 - if bold { sh.bold_off } else { sh.normal_off }).round();
        let r = D2D_RECT_F {
            left: x,
            top,
            right: x + wdt + 1.0,
            bottom: top + h,
        };
        rt.DrawText(
            &t,
            if bold { &sh.bold } else { &sh.normal },
            &r,
            &br,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    wdt
}

/// Draw `items` from `x`; returns the clickable areas (pills, modules, window icons).
/// `alpha`: opacity of the pictures (accordion fading in).
unsafe fn draw_items(
    rt: &ID2D1RenderTarget,
    sh: &Shared,
    items: &[Item],
    mut x: f32,
    h: f32,
    icons: &mut HashMap<String, Option<ID2D1Bitmap>>,
    alpha: f32,
) -> Vec<(f32, f32, Hit)> {
    let c = &sh.cfg;
    let mut hits = Vec::new();
    // Module being drawn: (name, start x).
    let mut module: Option<(&'static str, f32)> = None;
    let close = |module: &mut Option<(&'static str, f32)>, x: f32, hits: &mut Vec<(f32, f32, Hit)>| {
        if let Some((name, x0)) = module.take() {
            // A little slack around small icons.
            hits.push((x0 - 6.0, x + 6.0, Hit::Module(name)));
        }
    };
    let brush = |rgb: u32, a: f32| rt.CreateSolidColorBrush(&color(rgb, a), None).ok();
    for it in items {
        match it {
            Item::WinIcon(id, path, badge) => {
                let top = ((h - WIN_ICON) / 2.0).round();
                let r = D2D_RECT_F {
                    left: x.round(),
                    top,
                    right: x.round() + WIN_ICON,
                    bottom: top + WIN_ICON,
                };
                match (!path.is_empty()).then(|| win_icon(rt, icons, path)).flatten() {
                    Some(b) => rt.DrawBitmap(&b, Some(&r), 0.9 * alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                    None => {
                        if let Some(br) = brush(c.dim, 0.8 * alpha) {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: r,
                                    radiusX: 4.0,
                                    radiusY: 4.0,
                                },
                                &br,
                            );
                        }
                    }
                }
                // The application's badge (unread count...), on the bottom-right corner, cut out
                // of the icon by a ring of the bar's colour, like the taskbar.
                if let Some(o) = badge {
                    let s = crate::systray::BADGE;
                    if let Some(b) = cached_bitmap(rt, icons, &format!("badge:{id}:"), o.stamp, s, &o.pixels) {
                        let s = s as f32;
                        let (bx, by) = (r.right - s + 4.0, r.bottom - s + 4.0);
                        if let Some(br) = brush(c.background, 1.0) {
                            let e = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                                point: windows_numerics::Vector2 {
                                    X: bx + s / 2.0,
                                    Y: by + s / 2.0,
                                },
                                radiusX: s / 2.0 + 1.5,
                                radiusY: s / 2.0 + 1.5,
                            };
                            rt.FillEllipse(&e, &br);
                        }
                        let br = D2D_RECT_F {
                            left: bx,
                            top: by,
                            right: bx + s,
                            bottom: by + s,
                        };
                        rt.DrawBitmap(&b, Some(&br), alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                    }
                }
                hits.push((
                    x - WIN_ICON_GAP / 2.0,
                    x + WIN_ICON + WIN_ICON_GAP / 2.0,
                    Hit::Window(*id),
                ));
                x += WIN_ICON;
            }
            Item::Reveal(frac, inner) => {
                let full = items_width(sh, inner);
                let shown = full * frac;
                if shown >= 0.5 {
                    use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
                    rt.PushAxisAlignedClip(
                        &D2D_RECT_F {
                            left: x,
                            top: 0.0,
                            right: x + shown,
                            bottom: h,
                        },
                        D2D1_ANTIALIAS_MODE_ALIASED,
                    );
                    // Anchored on the right (the chevron): the icons slide out from under it.
                    let sub = draw_items(rt, sh, inner, x + shown - full, h, icons, alpha * frac);
                    rt.PopAxisAlignedClip();
                    // Clickable once unfolded.
                    if *frac >= 0.999 {
                        hits.extend(sub);
                    }
                }
                x += shown;
            }
            Item::TrayIcon(key, stamp, px) => {
                let s = crate::systray::ICON;
                let bmp = cached_bitmap(rt, icons, &format!("tray:{key}:"), *stamp, s, px);
                let top = ((h - s as f32) / 2.0).round();
                let r = D2D_RECT_F {
                    left: x.round(),
                    top,
                    right: x.round() + s as f32,
                    bottom: top + s as f32,
                };
                if let Some(b) = bmp {
                    rt.DrawBitmap(&b, Some(&r), alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
                hits.push((
                    x - TRAY_GAP / 2.0,
                    x + s as f32 + TRAY_GAP / 2.0,
                    Hit::Tray(key.clone()),
                ));
                x += s as f32;
            }
            Item::Mark(name) => {
                close(&mut module, x - MODULE_GAP, &mut hits);
                // "" = a module that is not clickable.
                module = (!name.is_empty()).then_some((*name, x));
            }
            Item::Glyph {
                front,
                back,
                color: col,
            } => {
                let draw = |ch: char, a: f32| {
                    let (Some(l), Some(br)) = (glyph_layout(sh, ch), brush(*col, a)) else {
                        return 0.0;
                    };
                    let mut m = DWRITE_TEXT_METRICS::default();
                    let _ = l.GetMetrics(&mut m);
                    let top = ((h - m.height) / 2.0).round();
                    rt.DrawTextLayout(
                        windows_numerics::Vector2 { X: x, Y: top },
                        &l,
                        &br,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                    m.widthIncludingTrailingWhitespace
                };
                let wb = back.filter(|b| b != front).map(|b| draw(b, 0.3)).unwrap_or(0.0);
                let wf = draw(*front, 1.0);
                x += wf.max(wb);
            }
            Item::Text(s, b, col) => {
                x += draw_text(rt, sh, s, *b, *col, x, h);
            }
            Item::Num { text, widest, color } => {
                let wdt = text_width(sh, text, false);
                let full = wdt.max(text_width(sh, widest, false));
                // Right-aligned, on a whole pixel (no blur as the value changes).
                draw_text(rt, sh, text, false, *color, (x + full - wdt).round(), h);
                x += full;
            }
            Item::Pills(p) => {
                let n = p.len();
                for (i, (wdt, occupied)) in p.iter().enumerate() {
                    let wdt = *wdt;
                    // Colour follows the width: dot colour → accent as the pill grows.
                    let t = ((wdt - DOT) / (PILL_ACTIVE - DOT)).clamp(0.0, 1.0);
                    let (rgb, a) = if *occupied { (c.text, 0.85) } else { (c.dim, 0.7) };
                    let (from, to) = (color(rgb, a), color(c.accent, 1.0));
                    let mix = D2D1_COLOR_F {
                        r: from.r + (to.r - from.r) * t,
                        g: from.g + (to.g - from.g) * t,
                        b: from.b + (to.b - from.b) * t,
                        a: from.a + (to.a - from.a) * t,
                    };
                    if wdt > 0.3 {
                        if let Ok(br) = rt.CreateSolidColorBrush(&mix, None) {
                            // A pill appearing grows from a point: also shrink its height.
                            let ph = DOT * (wdt / DOT).min(1.0);
                            let y = (h - ph) / 2.0;
                            let rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: x,
                                    top: y,
                                    right: x + wdt,
                                    bottom: y + ph,
                                },
                                radiusX: ph / 2.0,
                                radiusY: ph / 2.0,
                            };
                            rt.FillRoundedRectangle(&rr, &br);
                        }
                    }
                    // Generous hit box around each pill.
                    hits.push((
                        x - PILL_GAP / 2.0,
                        x + wdt + PILL_GAP / 2.0,
                        Hit::Workspace(i as i32 + 1),
                    ));
                    x += wdt + if i + 1 < n { pill_gap(wdt) } else { 0.0 };
                }
            }
            Item::Meter(f) => {
                let y = (h - METER_H) / 2.0;
                let bg = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x,
                        top: y,
                        right: x + METER_W,
                        bottom: y + METER_H,
                    },
                    radiusX: METER_H / 2.0,
                    radiusY: METER_H / 2.0,
                };
                if let Some(br) = brush(c.dim, 0.45) {
                    rt.FillRoundedRectangle(&bg, &br);
                }
                let fill = (METER_W * f.clamp(0.0, 1.0) as f32).max(METER_H);
                let fg = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        right: x + fill,
                        ..bg.rect
                    },
                    ..bg
                };
                if let Some(br) = brush(if *f > 0.85 { c.warning } else { c.accent }, 1.0) {
                    rt.FillRoundedRectangle(&fg, &br);
                }
                x += METER_W;
            }
            Item::Space(s) => x += s,
        }
    }
    close(&mut module, x, &mut hits);
    hits
}

unsafe fn paint(h: HWND) {
    let hk = h.0 as isize;
    SHARED.with(|s| {
        let s = s.borrow();
        let Some(sh) = s.as_ref() else { return };
        BARS.with(|b| {
            let mut b = b.borrow_mut();
            let Some(bar) = b.get_mut(&hk) else { return };
            if bar.target.is_none() {
                let props = D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    // Physical pixels (the process is per-monitor DPI aware).
                    dpiX: 96.0,
                    dpiY: 96.0,
                    ..Default::default()
                };
                let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: h,
                    pixelSize: D2D_SIZE_U {
                        width: bar.rect.w as u32,
                        height: bar.rect.h as u32,
                    },
                    presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
                };
                bar.target = sh.d2d.CreateHwndRenderTarget(&props, &hprops).ok();
                // Bitmaps belong to the previous target; nothing drawn on this one yet.
                bar.icons.clear();
                bar.drawn = None;
            }
            let Some(target) = bar.target.clone() else { return };
            let rt: ID2D1RenderTarget = target.clone().into();
            let (wdt, hgt) = (bar.rect.w as f32, bar.rect.h as f32);
            let pad = 12.0;
            // Animations: pills grow / shrink to their new width, the accordion unfolds.
            let ms = if sh.cfg.animate { ANIM_MS } else { 0.0 };
            let targets: Vec<f32> = bar
                .state
                .workspaces
                .iter()
                .map(|(a, _)| if *a { PILL_ACTIVE } else { DOT })
                .collect();
            if bar.pills.is_empty() {
                bar.pills = targets.iter().map(|t| Tween::fixed(*t)).collect();
            } else {
                bar.pills.truncate(targets.len());
                // New workspaces appear from nothing.
                while bar.pills.len() < targets.len() {
                    bar.pills.push(Tween::fixed(0.0));
                }
                for (tw, t) in bar.pills.iter_mut().zip(&targets) {
                    tw.set(*t, ms);
                }
            }
            bar.tray
                .set(if TRAY_OPEN.load(Ordering::Relaxed) { 1.0 } else { 0.0 }, ms);
            let anim = Anim {
                pills: bar.pills.iter().map(|t| t.value(ms)).collect(),
                tray: bar.tray.value(ms),
            };
            if bar.pills.iter().any(|t| !t.done(ms)) || !bar.tray.done(ms) {
                SetTimer(Some(h), TIMER_ANIM, 15, None);
            } else {
                let _ = KillTimer(Some(h), TIMER_ANIM);
            }
            let build = |mods: &[String]| -> Vec<Item> {
                let mut v = Vec::new();
                for (i, m) in mods.iter().enumerate() {
                    let items = module_items(m, &bar.state, sh, &anim);
                    if items.is_empty() {
                        continue;
                    }
                    if i > 0 && !v.is_empty() {
                        v.push(Item::Space(MODULE_GAP));
                    }
                    v.push(Item::Mark(
                        CLICKABLE.iter().find(|c| **c == m.as_str()).copied().unwrap_or(""),
                    ));
                    v.extend(items);
                }
                v
            };
            let left = build(&sh.cfg.modules_left);
            let center = build(&sh.cfg.modules_center);
            let right = build(&sh.cfg.modules_right);
            // Same content as on screen (most ticks: the clock shows minutes, the stats change
            // every other second): nothing to draw, the window keeps its picture.
            let sig = {
                let mut hs = std::collections::hash_map::DefaultHasher::new();
                (bar.rect.w, bar.rect.h).hash(&mut hs);
                for part in [&left, &center, &right] {
                    hash_items(&mut hs, part);
                    0xFFu8.hash(&mut hs);
                }
                hs.finish()
            };
            if bar.drawn == Some(sig) {
                return;
            }
            bar.drawn = Some(sig);
            rt.BeginDraw();
            rt.Clear(Some(&color(sh.cfg.background, 1.0)));
            let icons = &mut bar.icons;
            let mut hits = draw_items(&rt, sh, &left, pad, hgt, icons, 1.0);
            let cw = items_width(sh, &center);
            hits.extend(draw_items(
                &rt,
                sh,
                &center,
                ((wdt - cw) / 2.0).max(pad),
                hgt,
                icons,
                1.0,
            ));
            let rw = items_width(sh, &right);
            hits.extend(draw_items(&rt, sh, &right, (wdt - pad - rw).max(pad), hgt, icons, 1.0));
            bar.hits = hits;
            if rt.EndDraw(None, None).is_err() {
                // Device lost (sleep, driver update): recreated and drawn again right away,
                // not at the next tick (the bar would stay blank until then).
                bar.target = None;
                bar.drawn = None;
                let _ = InvalidateRect(Some(h), None, false);
            }
        });
    });
}

/// Modules that react to clicks.
const CLICKABLE: [&str; 4] = ["volume", "network", "notifications", "tray"];
const TIMER_SOON: usize = 2;
/// Animation frames (~60 per second) while a pill or the accordion moves.
const TIMER_ANIM: usize = 3;

fn hit_at(h: HWND, x: f32) -> Option<(usize, Hit)> {
    hit_span(h, x).map(|(m, hit, _)| (m, hit))
}

/// The hit under `x`, with its span on the screen (x0, x1).
fn hit_span(h: HWND, x: f32) -> Option<(usize, Hit, (i32, i32))> {
    BARS.with(|b| {
        b.borrow().get(&(h.0 as isize)).and_then(|bar| {
            bar.hits
                .iter()
                .find(|(x0, x1, _)| x >= *x0 && x <= *x1)
                .map(|(x0, x1, hit)| {
                    (
                        bar.monitor,
                        hit.clone(),
                        (bar.rect.x + *x0 as i32, bar.rect.x + *x1 as i32),
                    )
                })
        })
    })
}

/// Open (or close) a panel under the module at screen span `span` of bar `h`.
fn toggle_panel_under(h: HWND, kind: crate::panel::Kind, span: (i32, i32)) {
    let Some(rect) = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect)) else {
        return;
    };
    let Some(cfg) = SHARED.with(|s| s.borrow().as_ref().map(|sh| sh.cfg.clone())) else {
        return;
    };
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(h) }.max(96);
    crate::panel::toggle(kind, span, rect, &cfg, dpi);
}

fn uses_module(name: &str) -> bool {
    SHARED.with(|s| {
        s.borrow().as_ref().is_some_and(|sh| {
            [&sh.cfg.modules_left, &sh.cfg.modules_center, &sh.cfg.modules_right]
                .iter()
                .any(|v| v.iter().any(|m| m == name))
        })
    })
}

/// Open a Windows settings / shell page (never elevated).
fn open_uri(uri: &str) {
    if let Err(e) = crate::autostart::launch(&format!("\"{uri}\"")) {
        tracing::warn!("bar: cannot open {uri}: {e:#}");
    }
}

/// Windows' own flyouts the modules open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    /// "Paramètres rapides" (network list, volume...).
    QuickSettings,
    /// Notification centre.
    Notifications,
}

/// The Windows flyout in front, if any (it stays the foreground window: the bar never
/// takes the activation).
fn panel_open() -> Option<Panel> {
    let fg = Win::from_hwnd(unsafe { GetForegroundWindow() });
    match fg.class().as_str() {
        "ControlCenterWindow" => Some(Panel::QuickSettings),
        "Windows.UI.Core.CoreWindow" if fg.exe().eq_ignore_ascii_case("ShellExperienceHost.exe") => {
            Some(Panel::Notifications)
        }
        _ => None,
    }
}

/// Close the flyout in front (Escape, like the keyboard).
fn close_panel() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_ESCAPE,
    };
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_ESCAPE,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(
            &[key(Default::default()), key(KEYEVENTF_KEYUP)],
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

/// Open a flyout, or close it when it is already open (a second click hides it).
fn toggle_panel(panel: Panel, uri: &str) {
    let open = panel_open();
    if open.is_some() {
        close_panel();
    }
    if open != Some(panel) {
        open_uri(uri);
    }
}

/// Clicks other than the left one on network / volume (which open Wixen-Shell's panels):
/// middle click mutes, right click opens the matching Windows settings.
fn module_click(module: &str, msg: u32) {
    let right = msg == WM_RBUTTONUP;
    match module {
        "volume" if msg == WM_MBUTTONUP => {
            crate::audio::toggle_mute();
            refresh_soon();
        }
        "volume" => open_uri("ms-settings:sound"),
        "network" => open_uri("ms-settings:network-status"),
        "notifications" if !right => toggle_panel(Panel::Notifications, "ms-actioncenter:"),
        // The chevron of the tray accordion (icons have their own hits).
        "tray" => {
            TRAY_OPEN.fetch_xor(true, Ordering::Relaxed);
            refresh_soon();
        }
        "notifications" => open_uri("ms-settings:notifications"),
        _ => {}
    }
}

/// Sample and repaint the bars in a moment (volume just changed, by us or the volume keys).
pub fn refresh_soon() {
    BARS.with(|b| {
        for h in b.borrow().keys() {
            unsafe {
                SetTimer(Some(HWND(*h as *mut _)), TIMER_SOON, 60, None);
            }
        }
    });
}

fn bar_monitor(h: HWND) -> Option<usize> {
    BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.monitor))
}

unsafe fn set_appbar_pos(h: HWND, r: Rect) -> Rect {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        uEdge: ABE_TOP,
        rc: RECT {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
        },
        ..Default::default()
    };
    SHAppBarMessage(ABM_QUERYPOS, &mut abd);
    abd.rc.bottom = abd.rc.top + r.h;
    SHAppBarMessage(ABM_SETPOS, &mut abd);
    let got = Rect::from_ltrb(abd.rc.left, abd.rc.top, abd.rc.right, abd.rc.bottom);
    let _ = SetWindowPos(h, Some(HWND_TOPMOST), got.x, got.y, got.w, got.h, SWP_NOACTIVATE);
    got
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let t0 = Instant::now();
            paint(h);
            let dt = t0.elapsed();
            if dt > std::time::Duration::from_millis(4) {
                tracing::debug!("bar: slow paint {:.1} ms", dt.as_secs_f32() * 1000.0);
            }
            if std::env::var_os("WIXEN_BAR_TRACE").is_some() {
                let drew = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.drawn));
                tracing::debug!(
                    "bar paint {:.2} ms, fingerprint {:?}",
                    dt.as_secs_f32() * 1000.0,
                    drew.flatten()
                );
            }
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            if wp.0 == TIMER_ANIM {
                // Animation frame: just redraw (paint stops the timer when done).
                let _ = InvalidateRect(Some(h), None, false);
                return LRESULT(0);
            }
            if wp.0 == TIMER_SOON {
                let _ = KillTimer(Some(h), TIMER_SOON);
            }
            let wants_volume = uses_module("volume");
            if uses_module("tray") || uses_module("minimized") {
                crate::systray::keep_in_front();
            }
            SHARED.with(|s| {
                if let Some(sh) = s.borrow_mut().as_mut() {
                    if sh.last_sample.is_none_or(|t| t.elapsed().as_millis() >= 1900) {
                        sh.stats.sample();
                        sh.last_sample = Some(Instant::now());
                    }
                    if wants_volume {
                        sh.volume = crate::audio::state();
                    }
                }
            });
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            let x = (lp.0 & 0xFFFF) as i16 as f32;
            let hit = hit_span(h, x);
            // A click elsewhere on the bar closes an open panel.
            let panel = match &hit {
                Some((_, Hit::Module("network"), _)) => Some(crate::panel::Kind::Network),
                Some((_, Hit::Module("volume"), _)) => Some(crate::panel::Kind::Volume),
                _ => None,
            };
            if msg != WM_LBUTTONUP || panel.is_none() {
                crate::panel::hide();
            }
            match hit {
                Some((monitor, Hit::Workspace(index), _)) if msg == WM_LBUTTONUP => {
                    push(BarEvent::Workspace { monitor, index })
                }
                Some((_, Hit::Window(id), _)) if msg == WM_LBUTTONUP => push(BarEvent::Restore(id)),
                Some((_, Hit::Window(id), _)) if msg == WM_MBUTTONUP => push(BarEvent::Close(id)),
                Some((_, Hit::Module(_), span)) if msg == WM_LBUTTONUP && panel.is_some() => {
                    toggle_panel_under(h, panel.unwrap(), span)
                }
                Some((_, Hit::Module(m), _)) => module_click(m, msg),
                Some((_, Hit::Tray(key), span)) => {
                    let button = match msg {
                        WM_LBUTTONUP => crate::systray::Button::Left,
                        WM_RBUTTONUP => crate::systray::Button::Right,
                        _ => crate::systray::Button::Middle,
                    };
                    let bottom = BARS
                        .with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect.bottom()))
                        .unwrap_or(0);
                    crate::systray::click(&key, button, (span.0 + span.1) / 2, bottom);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
            // Wheel coordinates are on the screen.
            let mut pt = windows::Win32::Foundation::POINT {
                x: (lp.0 & 0xFFFF) as i16 as i32,
                y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt);
            match hit_at(h, pt.x as f32) {
                Some((_, Hit::Module("volume"))) => {
                    crate::audio::step(if delta > 0 { 0.02 } else { -0.02 });
                    refresh_soon();
                }
                _ => {
                    if let Some(monitor) = bar_monitor(h) {
                        push(BarEvent::Scroll {
                            monitor,
                            delta: if delta < 0 { 1 } else { -1 },
                        });
                    }
                }
            }
            LRESULT(0)
        }
        WM_APPBAR => {
            match wp.0 as u32 {
                ABN_POSCHANGED => {
                    let r = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect));
                    if let Some(r) = r {
                        set_appbar_pos(h, r);
                    }
                }
                ABN_FULLSCREENAPP => {
                    // A fullscreen app (game, video...) on this monitor: step aside.
                    let full = lp.0 != 0 && {
                        let fg = GetForegroundWindow();
                        let r = Win::from_hwnd(fg).window_rect();
                        BARS.with(|b| {
                            b.borrow()
                                .get(&(h.0 as isize))
                                .is_some_and(|x| r.contains(x.rect.x + 1, x.rect.y + 1))
                        })
                    };
                    set_hidden(h, full);
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ if msg != 0 && msg == TASKBAR_CREATED.load(Ordering::Relaxed) => {
            // Explorer (re)started: it forgot the appbars, register again to get the space back.
            let r = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect));
            if let Some(r) = r {
                register_appbar(h);
                set_appbar_pos(h, r);
                tracing::info!("bar: space reserved again after an Explorer start");
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// "TaskbarCreated": broadcast by Explorer when its taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Make `h` an appbar (the shell reserves its space). Elevated, Windows (UIPI) would drop the
/// shell's notifications to it unless they are allowed.
unsafe fn register_appbar(h: HWND) {
    for m in [WM_APPBAR, TASKBAR_CREATED.load(Ordering::Relaxed)] {
        if m != 0 {
            let _ = ChangeWindowMessageFilterEx(h, m, MSGFLT_ALLOW, None);
        }
    }
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        uCallbackMessage: WM_APPBAR,
        ..Default::default()
    };
    SHAppBarMessage(ABM_NEW, &mut abd);
}

fn set_hidden(h: HWND, hidden: bool) {
    let changed = BARS.with(|b| {
        b.borrow_mut().get_mut(&(h.0 as isize)).is_some_and(|x| {
            let c = x.hidden != hidden;
            x.hidden = hidden;
            c
        })
    });
    if changed {
        unsafe {
            let _ = ShowWindow(h, if hidden { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
    }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: w!("WixenBar"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Distance from the top of a text line to the middle of its capitals/digits, so that text is
/// centred on what you see (not on the line box, which has more room above than below).
unsafe fn center_offset(
    dw: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    family: &[u16],
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> f32 {
    // Baseline of a laid-out line.
    let zero: Vec<u16> = "0".encode_utf16().collect();
    let mut baseline = size * 0.93;
    if let Ok(layout) = dw.CreateTextLayout(&zero, fmt, 1000.0, 1000.0) {
        let mut lm = [DWRITE_LINE_METRICS::default(); 1];
        let mut n = 0u32;
        if layout.GetLineMetrics(Some(&mut lm), &mut n).is_ok() && n > 0 {
            baseline = lm[0].baseline;
        }
    }
    // Cap height from the font's design metrics (≈ 0.7 em if unavailable).
    let mut cap = size * 0.7;
    let mut coll: Option<IDWriteFontCollection> = None;
    if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
        if let Some(coll) = coll {
            let (mut idx, mut exists) = (0u32, BOOL(0));
            if coll
                .FindFamilyName(PCWSTR(family.as_ptr()), &mut idx, &mut exists)
                .is_ok()
                && exists.as_bool()
            {
                if let Ok(fam) = coll.GetFontFamily(idx) {
                    if let Ok(font) =
                        fam.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                    {
                        let mut m = DWRITE_FONT_METRICS::default();
                        font.GetMetrics(&mut m);
                        if m.designUnitsPerEm > 0 && m.capHeight > 0 {
                            cap = m.capHeight as f32 * size / m.designUnitsPerEm as f32;
                        }
                    }
                }
            }
        }
    }
    baseline - cap / 2.0
}

fn make_shared(cfg: &BarConfig) -> Option<Shared> {
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let family = wide(&cfg.font);
        let fmt = |weight| -> Option<IDWriteTextFormat> {
            let f = dw
                .CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    cfg.font_size * 96.0 / 72.0,
                    w!(""),
                )
                .ok()?;
            // Top-aligned: we position the line ourselves (see `center_offset`).
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            Some(f)
        };
        let size = cfg.font_size * 96.0 / 72.0;
        let normal = fmt(DWRITE_FONT_WEIGHT_NORMAL)?;
        let bold = fmt(DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let normal_off = center_offset(&dw, &normal, &family, DWRITE_FONT_WEIGHT_NORMAL, size);
        let bold_off = center_offset(&dw, &bold, &family, DWRITE_FONT_WEIGHT_SEMI_BOLD, size);
        let mut stats = Stats::default();
        stats.sample();
        // Icons a bit larger than the text, like the Windows taskbar.
        let glyph = {
            let fam = wide("Segoe Fluent Icons");
            dw.CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size * 0.95,
                w!(""),
            )
            .ok()
            .inspect(|f| {
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            })
        };
        let mods = [&cfg.modules_left, &cfg.modules_center, &cfg.modules_right];
        if mods.iter().any(|v| v.iter().any(|m| m == "network")) {
            crate::net::start();
        }
        let volume = if mods.iter().any(|v| v.iter().any(|m| m == "volume")) {
            crate::audio::state()
        } else {
            None
        };
        Some(Shared {
            cfg: cfg.clone(),
            stats,
            last_sample: Some(Instant::now()),
            normal,
            bold,
            glyph,
            volume,
            normal_off,
            bold_off,
            d2d,
            dw,
        })
    }
}

/// Release Direct2D / DirectWrite objects while the libraries are still loaded (call at exit).
pub fn release_graphics() {
    BARS.with(|b| b.borrow_mut().clear());
    SHARED.with(|s| *s.borrow_mut() = None);
}

/// The set of bars, one per monitor.
#[derive(Default)]
pub struct Bars {
    /// (monitor key, monitor rect, bar hwnd)
    bars: Vec<(String, Rect, isize)>,
}

impl Bars {
    /// Create / remove / rebuild bars for this config and these monitors.
    /// Returns true if the reserved screen space changed (work areas will change).
    pub fn configure(&mut self, cfg: &BarConfig, mons: &[Monitor]) -> bool {
        let font_changed = SHARED.with(|s| {
            s.borrow()
                .as_ref()
                .is_none_or(|sh| sh.cfg.font != cfg.font || sh.cfg.font_size != cfg.font_size)
        });
        let mods = [&cfg.modules_left, &cfg.modules_center, &cfg.modules_right];
        if mods.iter().any(|v| v.iter().any(|m| m == "network")) {
            crate::net::start();
        }
        // Capture the notification-area icons only while the module is shown.
        // (also for the badges of the minimized windows' icons, which come the same way)
        if cfg.enabled && mods.iter().any(|v| v.iter().any(|m| m == "tray" || m == "minimized")) {
            crate::systray::start();
        } else {
            crate::systray::stop();
        }
        if !cfg.enabled {
            let had = !self.bars.is_empty();
            self.remove();
            return had;
        }
        if font_changed {
            let sh = make_shared(cfg);
            if sh.is_none() {
                tracing::warn!("bar: Direct2D / DirectWrite unavailable");
            }
            SHARED.with(|s| *s.borrow_mut() = sh);
            // Text formats changed: render targets are kept, layouts are recomputed at paint.
        } else {
            SHARED.with(|s| {
                if let Some(sh) = s.borrow_mut().as_mut() {
                    sh.cfg = cfg.clone();
                }
            });
        }
        let wanted: Vec<(String, Rect)> = mons.iter().map(|m| (m.key.clone(), m.rect)).collect();
        let current: Vec<(String, Rect)> = self.bars.iter().map(|(k, r, _)| (k.clone(), *r)).collect();
        let height_changed = BARS.with(|b| b.borrow().values().any(|x| x.rect.h != cfg.height));
        if wanted == current && !height_changed {
            // Same monitors: follow the work area's left/right edges (taskbar moved / resized).
            let mut moved = false;
            for ((_, _, h), m) in self.bars.iter().zip(mons) {
                let hwnd = HWND(*h as *mut _);
                let cur = BARS.with(|b| b.borrow().get(h).map(|x| x.rect));
                let Some(cur) = cur else { continue };
                if cur.x == m.work.x && cur.w == m.work.w {
                    continue;
                }
                let want = Rect::new(m.work.x, m.rect.y, m.work.w, cfg.height);
                let got = unsafe { set_appbar_pos(hwnd, want) };
                BARS.with(|b| {
                    if let Some(x) = b.borrow_mut().get_mut(h) {
                        x.rect = Rect::new(got.x, got.y, got.w.max(1), got.h.max(1));
                        if let Some(t) = &x.target {
                            let _ = unsafe {
                                t.Resize(&D2D_SIZE_U {
                                    width: x.rect.w as u32,
                                    height: x.rect.h as u32,
                                })
                            };
                        }
                    }
                });
                tracing::info!("bar: monitor {} work area moved, bar now {:?}", m.device, got);
                moved = true;
            }
            self.repaint();
            return moved;
        }
        self.remove();
        register_class();
        for (i, m) in mons.iter().enumerate() {
            // Full monitor width minus side taskbars (work area extents), on the top edge.
            let r = Rect::new(m.work.x, m.rect.y, m.work.w, cfg.height);
            unsafe {
                let Ok(h) = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                    w!("WixenBar"),
                    w!("Wixen-Shell bar"),
                    WS_POPUP,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    None,
                    None,
                    GetModuleHandleW(None).ok().map(|h| h.into()),
                    None,
                ) else {
                    continue;
                };
                register_appbar(h);
                APPBARS.lock().unwrap().push(h.0 as isize);
                BARS.with(|b| {
                    b.borrow_mut().insert(
                        h.0 as isize,
                        Bar {
                            monitor: i,
                            rect: r,
                            state: BarState::default(),
                            target: None,
                            hits: Vec::new(),
                            hidden: false,
                            icons: HashMap::new(),
                            pills: Vec::new(),
                            tray: Tween::fixed(if TRAY_OPEN.load(Ordering::Relaxed) { 1.0 } else { 0.0 }),
                            drawn: None,
                        },
                    )
                });
                let got = set_appbar_pos(h, r);
                BARS.with(|b| {
                    if let Some(x) = b.borrow_mut().get_mut(&(h.0 as isize)) {
                        x.rect = Rect::new(got.x, got.y, got.w.max(1), got.h.max(1));
                    }
                });
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                // First paint now (Direct2D device, fonts, icons: 100-200 ms), at startup, rather
                // than during the first animation.
                let _ = windows::Win32::Graphics::Gdi::UpdateWindow(h);
                SetTimer(Some(h), TIMER_TICK, 1000, None);
                self.bars.push((m.key.clone(), m.rect, h.0 as isize));
            }
        }
        tracing::info!("bar: {} bar(s)", self.bars.len());
        true
    }

    /// New state for each monitor (same order as the monitors given to `configure`).
    pub fn update(&self, states: &[BarState]) {
        for (i, (_, _, h)) in self.bars.iter().enumerate() {
            let Some(st) = states.get(i) else { continue };
            let changed = BARS.with(|b| {
                b.borrow_mut().get_mut(h).is_some_and(|x| {
                    let c = x.state != *st;
                    x.state = st.clone();
                    c
                })
            });
            set_hidden(HWND(*h as *mut _), st.fullscreen);
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(HWND(*h as *mut _)), None, false);
                }
            }
        }
    }

    /// Draw every bar again (config changed: colours or fonts, which the content fingerprint
    /// does not see).
    fn repaint(&self) {
        BARS.with(|b| {
            for x in b.borrow_mut().values_mut() {
                x.drawn = None;
            }
        });
        for (_, _, h) in &self.bars {
            unsafe {
                let _ = InvalidateRect(Some(HWND(*h as *mut _)), None, false);
            }
        }
    }

    pub fn remove(&mut self) {
        for (_, _, h) in self.bars.drain(..) {
            let hwnd = HWND(h as *mut _);
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: hwnd,
                ..Default::default()
            };
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
                let _ = DestroyWindow(hwnd);
            }
            APPBARS.lock().unwrap().retain(|x| *x != h);
            BARS.with(|b| b.borrow_mut().remove(&h));
        }
    }
}

impl Drop for Bars {
    fn drop(&mut self) {
        self.remove();
    }
}
