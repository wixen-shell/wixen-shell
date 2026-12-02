//! Top bar: one AppBar window per monitor (the shell reserves the space, so the work area and the
//! tiles start below it), drawn with Direct2D / DirectWrite.
//!
//! Modules: workspaces (click / scroll), title, clock, date, cpu, ram, disks.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use crate::sys::win32::{self, wide};
use crate::ui::gfx::{self, color, glyph, Canvas};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS, TIME_FORMAT_FLAGS};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat, DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_LINE_METRICS,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::sys::monitor::Monitor;
use crate::sys::stats::Stats;
use crate::sys::win::Win;

/// What the bar of one monitor shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BarState {
    /// (shown, has windows, has a window asking for attention) for each workspace of the
    /// monitor, in order.
    pub workspaces: Vec<(bool, bool, bool)>,
    pub title: String,
    /// Executable path of the window whose title is shown (for its icon).
    pub title_exe: String,
    /// This monitor is the focused one.
    pub focused: bool,
    /// A window is in real fullscreen on this monitor: hide the bar.
    pub fullscreen: bool,
    /// The main monitor (the only one with the network / volume / notifications modules).
    pub primary: bool,
    /// Minimized windows of the shown workspace: (window id, executable path for the icon).
    pub minimized: Vec<(u64, String)>,
    /// Windows asking for attention (flashing), by id.
    pub urgent: Vec<u64>,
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
    hits: Vec<HitZone>,
    hidden: bool,
    /// The shell reports a fullscreen app (game, video...) on this monitor.
    app_fullscreen: bool,
    /// Window icons for this bar's render target (by executable path).
    icons: HashMap<String, Option<ID2D1Bitmap>>,
    /// Width of each workspace pill (it grows / shrinks when the workspace is shown / left).
    pills: Vec<Tween>,
    /// How unfolded the tray accordion is (0..1).
    tray: Tween,
    /// Fingerprint of what is on screen (None: draw at the next paint).
    drawn: Option<u64>,
    /// Explorer's taskbar the bar is registered with: a new one (Explorer restarted) forgot it.
    taskbar: isize,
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
    /// When `volume` was read (once per tick for all the bars, not once per bar).
    volume_at: Instant,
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
    /// Workspace pills (current width, has windows, asks for attention): `PILL_ACTIVE` wide when
    /// shown, `DOT` else.
    Pills(Vec<(f32, bool, bool)>),
    /// Items unfolded by this fraction (0..1), sliding out from their right edge.
    Reveal(f32, Vec<Item>),
    /// Small usage ring (0..1).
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
    /// A minimized window: its application icon (executable path), its badge, whether it asks
    /// for attention; clickable.
    WinIcon(u64, String, Option<crate::sys::systray::Overlay>, bool),
    /// An application icon (executable path), not clickable.
    AppIcon(String),
    /// A notification-area icon: (key, picture stamp, premultiplied BGRA pixels).
    TrayIcon(String, u64, Vec<u8>),
}

/// Size of a minimized window's icon in the bar.
const WIN_ICON: f32 = 18.0;
const WIN_ICON_GAP: f32 = 8.0;
const TRAY_GAP: f32 = 8.0;

/// The `tray` accordion is unfolded.
static TRAY_OPEN: AtomicBool = AtomicBool::new(false);

const PILL_GAP: f32 = 6.0;
const DOT: f32 = 8.0;
const PILL_ACTIVE: f32 = 26.0;
/// Usage meters: rings of this diameter and stroke.
const METER_W: f32 = 14.0;
const METER_STROKE: f32 = 2.5;
const MODULE_GAP: f32 = 18.0;

/// Space after a pill: a pill appearing (narrower than a dot) brings its gap in with it.
fn pill_gap(w: f32) -> f32 {
    PILL_GAP * (w / DOT).clamp(0.0, 1.0)
}

impl Item {
    /// A single icon glyph, with nothing behind it.
    fn icon(front: char, color: u32) -> Self {
        Item::Glyph {
            front,
            back: None,
            color,
        }
    }
}

/// The items of the bar module `name` (none for an unknown or empty module).
fn module_items(name: &str, st: &BarState, sh: &Shared, anim: &Anim) -> Vec<Item> {
    let c = &sh.cfg;
    match name {
        "workspaces" => workspace_items(st, anim),
        "title" => title_items(st, c),
        "clock" => vec![Item::Text(format_now(true, &c.time_format), true, c.text)],
        "date" => vec![Item::Text(format_now(false, &c.date_format), false, c.dim)],
        "cpu" => stat_items(
            c,
            "CPU".into(),
            format!("{:.0}%", sh.stats.cpu * 100.0),
            "100%".into(),
            sh.stats.cpu,
        ),
        "ram" => stat_items(
            c,
            "RAM".into(),
            format!("{:.0}%", sh.stats.ram * 100.0),
            "100%".into(),
            sh.stats.ram,
        ),
        // System modules: on the main monitor only.
        "volume" | "network" | "notifications" | "tray" if !st.primary => vec![],
        "tray" => tray_items(c, anim),
        "minimized" => minimized_items(st),
        "volume" => volume_items(c, sh.volume),
        "network" => network_items(c),
        // Filled while the notification centre holds some.
        "notifications" => {
            let (bell, color) = if crate::sys::notifications::count() > 0 {
                (glyph::BELL_SOLID, c.accent)
            } else {
                (glyph::BELL, c.text)
            };
            vec![Item::icon(bell, color)]
        }
        "disks" => disk_items(sh),
        _ => vec![],
    }
}

/// Colour of a usage figure: the warning colour above 85 %.
fn usage_color(c: &BarConfig, frac: f64) -> u32 {
    if frac > 0.85 {
        c.warning
    } else {
        c.text
    }
}

/// A usage statistic: its label, its value (`text`, as wide as `widest`) and a meter of `frac`.
fn stat_items(c: &BarConfig, label: String, text: String, widest: String, frac: f64) -> Vec<Item> {
    vec![
        Item::Text(label, false, c.dim),
        Item::Space(3.0),
        Item::Num {
            text,
            widest,
            color: usage_color(c, frac),
        },
        Item::Space(6.0),
        Item::Meter(frac),
    ]
}

/// `workspaces` module: one pill per workspace, at its animated width.
fn workspace_items(st: &BarState, anim: &Anim) -> Vec<Item> {
    vec![Item::Pills(
        st.workspaces
            .iter()
            .enumerate()
            .map(|(i, (active, occupied, urgent))| {
                (
                    anim.pills
                        .get(i)
                        .copied()
                        .unwrap_or(if *active { PILL_ACTIVE } else { DOT }),
                    *occupied,
                    *urgent,
                )
            })
            .collect(),
    )]
}

/// `title` module: the focused window's application icon and title, cut at 70 characters.
fn title_items(st: &BarState, c: &BarConfig) -> Vec<Item> {
    if st.title.is_empty() {
        return vec![];
    }
    let mut title: String = st.title.chars().take(70).collect();
    if st.title.chars().count() > 70 {
        title.push('…');
    }
    let mut items = Vec::new();
    if !st.title_exe.is_empty() {
        items.push(Item::AppIcon(st.title_exe.clone()));
        items.push(Item::Space(WIN_ICON_GAP));
    }
    items.push(Item::Text(title, false, if st.focused { c.text } else { c.dim }));
    items
}

/// `tray` module, an accordion: a chevron that unfolds the icons to its left.
fn tray_items(c: &BarConfig, anim: &Anim) -> Vec<Item> {
    let icons = crate::sys::systray::icons();
    if icons.is_empty() {
        return vec![];
    }
    let open = TRAY_OPEN.load(Ordering::Relaxed);
    let mut items = Vec::new();
    if anim.tray > 0.001 {
        let mut inner = Vec::new();
        for icon in icons {
            let key = icon.key();
            inner.push(Item::TrayIcon(key, icon.stamp, icon.pixels.unwrap_or_default()));
            inner.push(Item::Space(TRAY_GAP));
        }
        items.push(Item::Reveal(anim.tray, inner));
    }
    let chevron = if open {
        glyph::CHEVRON_RIGHT
    } else {
        glyph::CHEVRON_LEFT
    };
    items.push(Item::icon(chevron, c.dim));
    items
}

/// `minimized` module: the icon of each minimized window, with its badge.
fn minimized_items(st: &BarState) -> Vec<Item> {
    let mut items = Vec::new();
    for (i, (id, path)) in st.minimized.iter().enumerate() {
        if i > 0 {
            items.push(Item::Space(WIN_ICON_GAP));
        }
        items.push(Item::WinIcon(
            *id,
            path.clone(),
            crate::sys::systray::overlay(*id as isize),
            st.urgent.contains(id),
        ));
    }
    items
}

/// `volume` module: a speaker with as many waves as the level, and the level in percent
/// (a muted speaker when muted or unknown).
fn volume_items(c: &BarConfig, volume: Option<(f32, bool)>) -> Vec<Item> {
    let mut items = Vec::new();
    match volume {
        Some((_, true)) => {
            items.push(Item::icon(glyph::MUTE, c.dim));
        }
        Some((level, false)) => {
            items.push(Item::Glyph {
                front: glyph::volume(level),
                back: Some(glyph::VOLUME[3]),
                color: c.text,
            });
            items.push(Item::Space(5.0));
            items.push(Item::Num {
                text: format!("{:.0}%", level * 100.0),
                widest: "100%".into(),
                color: c.text,
            });
        }
        None => items.push(Item::icon(glyph::MUTE, c.dim)),
    }
    items
}

/// `network` module: the link (offline, Ethernet or Wi-Fi with its signal), in the warning colour
/// without Internet, and a VPN mark.
fn network_items(c: &BarConfig) -> Vec<Item> {
    let mut items = Vec::new();
    let net = crate::sys::net::state().unwrap_or_default();
    let color = if net.internet { c.text } else { c.warning };
    match net.link {
        crate::sys::net::Link::None => items.push(Item::icon(glyph::OFFLINE, c.warning)),
        crate::sys::net::Link::Ethernet => items.push(Item::icon(glyph::ETHERNET, color)),
        crate::sys::net::Link::Wifi(quality) => {
            items.push(Item::Glyph {
                front: glyph::wifi(quality),
                back: Some(glyph::WIFI[3]),
                color,
            });
        }
    }
    if net.vpn {
        items.push(Item::Space(6.0));
        items.push(Item::icon(glyph::VPN, c.accent));
    }
    items
}

/// `disks` module: the usage of each disk.
fn disk_items(sh: &Shared) -> Vec<Item> {
    let c = &sh.cfg;
    let mut items = Vec::new();
    for (i, disk) in sh.stats.disks.iter().enumerate() {
        if i > 0 {
            items.push(Item::Space(14.0));
        }
        items.extend(stat_items(
            c,
            disk.name.clone(),
            format!("{:.0}%", disk.used * 100.0),
            "100%".into(),
            disk.used,
        ));
    }
    items
}

fn text_width(sh: &Shared, s: &str, bold: bool) -> f32 {
    let fmt = if bold { &sh.bold } else { &sh.normal };
    gfx::layout(&sh.dw, s, fmt, 4000.0).map_or(0.0, |l| gfx::metrics(&l).widthIncludingTrailingWhitespace)
}

/// Layout of one icon glyph (None without the icon font).
fn glyph_layout(sh: &Shared, ch: char) -> Option<windows::Win32::Graphics::DirectWrite::IDWriteTextLayout> {
    gfx::layout(&sh.dw, &ch.to_string(), sh.glyph.as_ref()?, 200.0)
}

fn glyph_metrics(sh: &Shared, ch: char) -> (f32, f32) {
    let Some(l) = glyph_layout(sh, ch) else {
        return (0.0, 0.0);
    };
    let m = gfx::metrics(&l);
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
            Item::WinIcon(..) | Item::AppIcon(_) => WIN_ICON,
            Item::TrayIcon(..) => crate::sys::systray::ICON as f32,
            Item::Pills(p) => {
                let n = p.len();
                p.iter()
                    .enumerate()
                    .map(|(i, (w, ..))| w + if i + 1 < n { pill_gap(*w) } else { 0.0 })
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
    if let Some(b) = icons.get(path) {
        return b.clone();
    }
    let bmp = crate::ui::launcher::icon(path, WIN_ICON as u32).and_then(|ic| gfx::bitmap(rt, ic.size, &ic.bgra));
    if bmp.is_some() {
        icons.insert(path.to_string(), bmp.clone());
    }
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
    let key = format!("{prefix}{stamp}");
    if let Some(b) = icons.get(&key) {
        return b.clone();
    }
    let b = gfx::bitmap(rt, size, px);
    icons.retain(|k, _| !k.starts_with(prefix));
    // shortcut: icons of windows and tray icons long gone pile up; past 256 the cache starts over
    // (rebuilt on the next paints), track the keys each paint uses if that ever shows.
    if icons.len() > 256 {
        icons.clear();
    }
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
                for (w, o, u) in p {
                    (w.to_bits(), o, u).hash(hs);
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
            Item::WinIcon(id, path, badge, urgent) => (9u8, id, path, badge.as_ref().map(|o| o.stamp), urgent).hash(hs),
            Item::TrayIcon(key, stamp, _) => (10u8, key, stamp).hash(hs),
            Item::AppIcon(path) => (11u8, path).hash(hs),
        }
    }
}

/// Draw `s` with its left edge at `x`, centred on the bar's height; returns its width.
fn draw_text(p: &Canvas, sh: &Shared, s: &str, bold: bool, col: u32, x: f32, h: f32) -> f32 {
    let wdt = text_width(sh, s, bold);
    let top = (h / 2.0 - if bold { sh.bold_off } else { sh.normal_off }).round();
    // Clipped one pixel past its width.
    if let Some((layout, _)) = p.layout(s, if bold { &sh.bold } else { &sh.normal }, wdt + 1.0) {
        p.draw_text(&layout, (x, top), col, 1.0);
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
) -> Vec<HitZone> {
    let mut painter = Painter {
        canvas: Canvas::new(rt.clone(), &sh.dw),
        sh,
        icons,
        height: h,
        alpha,
    };
    let mut hits = Vec::new();
    // Module being drawn: (name, start x).
    let mut module: Option<(&'static str, f32)> = None;
    for it in items {
        x = match it {
            Item::WinIcon(id, path, badge, urgent) => {
                painter.window_icon(x, *id, path, badge.as_ref(), *urgent, &mut hits)
            }
            Item::AppIcon(path) => {
                painter.app_icon(x, path);
                x + WIN_ICON
            }
            Item::Reveal(frac, inner) => painter.reveal(x, *frac, inner, &mut hits),
            Item::TrayIcon(key, stamp, px) => painter.tray_icon(x, key, *stamp, px, &mut hits),
            Item::Mark(name) => {
                close_module(&mut module, x - MODULE_GAP, &mut hits);
                // "" = a module that is not clickable.
                module = (!name.is_empty()).then_some((*name, x));
                x
            }
            Item::Glyph { front, back, color } => painter.glyph(x, *front, *back, *color),
            Item::Text(s, bold, col) => x + draw_text(&painter.canvas, sh, s, *bold, *col, x, h),
            Item::Num { text, widest, color } => painter.number(x, text, widest, *color),
            Item::Pills(pills) => painter.pills(x, pills, &mut hits),
            Item::Meter(frac) => painter.meter(x, *frac),
            Item::Space(s) => x + s,
        };
    }
    close_module(&mut module, x, &mut hits);
    hits
}

/// End the module opened by the last `Item::Mark` at `right`: it becomes a clickable span.
fn close_module(module: &mut Option<(&'static str, f32)>, right: f32, hits: &mut Vec<HitZone>) {
    if let Some((name, left)) = module.take() {
        // A little slack around small icons.
        hits.push(HitZone {
            left: left - 6.0,
            right: right + 6.0,
            hit: Hit::Module(name),
        });
    }
}

/// Colour of a workspace pill: it follows the width, from the dot colour (the warning colour if a
/// window there asks for attention) to the accent as the pill grows.
fn pill_color(c: &BarConfig, width: f32, occupied: bool, urgent: bool) -> D2D1_COLOR_F {
    let t = ((width - DOT) / (PILL_ACTIVE - DOT)).clamp(0.0, 1.0);
    let (rgb, a) = match (urgent, occupied) {
        (true, _) => (c.warning, 1.0),
        (false, true) => (c.text, 0.85),
        (false, false) => (c.dim, 0.7),
    };
    let (from, to) = (color(rgb, a), color(c.accent, 1.0));
    D2D1_COLOR_F {
        r: from.r + (to.r - from.r) * t,
        g: from.g + (to.g - from.g) * t,
        b: from.b + (to.b - from.b) * t,
        a: from.a + (to.a - from.a) * t,
    }
}

/// What `draw_items` draws with: the canvas, the shared resources, the bitmap cache, the bar's
/// height and the opacity of the pictures (only they fade: the canvas stays at full opacity).
///
/// Each `Item` kind has its method: it draws the item with its left edge at `x`, pushes its
/// clickable areas to `hits`, and returns the x where the next item starts.
struct Painter<'a> {
    canvas: Canvas<'a>,
    sh: &'a Shared,
    icons: &'a mut HashMap<String, Option<ID2D1Bitmap>>,
    height: f32,
    alpha: f32,
}

impl Painter<'_> {
    /// The icon of executable `path` at `x` (a grey square without one); returns where it went.
    unsafe fn app_icon(&mut self, x: f32, path: &str) -> D2D_RECT_F {
        let top = ((self.height - WIN_ICON) / 2.0).round();
        let r = gfx::rect(x.round(), top, x.round() + WIN_ICON, top + WIN_ICON);
        let bitmap = if path.is_empty() {
            None
        } else {
            win_icon(&self.canvas.rt, self.icons, path)
        };
        match bitmap {
            Some(b) => {
                let opacity = 0.9 * self.alpha;
                self.canvas
                    .rt
                    .DrawBitmap(&b, Some(&r), opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None)
            }
            None => self.canvas.fill(r, 4.0, self.sh.cfg.dim, 0.8 * self.alpha),
        }
        r
    }

    /// A minimized window: its application icon (a grey square without one) and its badge.
    unsafe fn window_icon(
        &mut self,
        x: f32,
        id: u64,
        path: &str,
        badge: Option<&crate::sys::systray::Overlay>,
        urgent: bool,
        hits: &mut Vec<HitZone>,
    ) -> f32 {
        let c = &self.sh.cfg;
        let r = self.app_icon(x, path);
        if let Some(overlay) = badge {
            self.badge(id, overlay, &r);
        }
        // Asking for attention: underlined in the warning colour.
        if urgent {
            let y = r.bottom + 2.0;
            let line = gfx::rect(r.left + 2.0, y, r.right - 2.0, y + 2.5);
            self.canvas.fill(line, 1.25, c.warning, self.alpha);
        }
        hits.push(HitZone {
            left: x - WIN_ICON_GAP / 2.0,
            right: x + WIN_ICON + WIN_ICON_GAP / 2.0,
            hit: Hit::Window(id),
        });
        x + WIN_ICON
    }

    /// The application's badge (unread count...) of window `id`, on the bottom-right corner of
    /// its icon `icon`, cut out of the icon by a ring of the bar's colour, like the taskbar.
    unsafe fn badge(&mut self, id: u64, overlay: &crate::sys::systray::Overlay, icon: &D2D_RECT_F) {
        let size = crate::sys::systray::BADGE;
        let prefix = format!("badge:{id}:");
        let Some(b) = cached_bitmap(
            &self.canvas.rt,
            self.icons,
            &prefix,
            overlay.stamp,
            size,
            &overlay.pixels,
        ) else {
            return;
        };
        let s = size as f32;
        let (bx, by) = (icon.right - s + 4.0, icon.bottom - s + 4.0);
        let center = (bx + s / 2.0, by + s / 2.0);
        self.canvas
            .fill_circle(center, s / 2.0 + 1.5, self.sh.cfg.background, 1.0);
        let r = gfx::rect(bx, by, bx + s, by + s);
        self.canvas
            .rt
            .DrawBitmap(&b, Some(&r), self.alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
    }

    /// The tray accordion: `inner` unfolded by `frac`, clipped to the part shown.
    unsafe fn reveal(&mut self, x: f32, frac: f32, inner: &[Item], hits: &mut Vec<HitZone>) -> f32 {
        let full = items_width(self.sh, inner);
        let shown = full * frac;
        if shown >= 0.5 {
            use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
            let clip = gfx::rect(x, 0.0, x + shown, self.height);
            self.canvas.rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            // Anchored on the right (the chevron): the icons slide out from under it.
            let left = x + shown - full;
            let sub = draw_items(
                &self.canvas.rt,
                self.sh,
                inner,
                left,
                self.height,
                self.icons,
                self.alpha * frac,
            );
            self.canvas.rt.PopAxisAlignedClip();
            // Clickable once unfolded.
            if frac >= 0.999 {
                hits.extend(sub);
            }
        }
        x + shown
    }

    /// A notification-area icon (key, picture stamp, premultiplied BGRA pixels).
    unsafe fn tray_icon(&mut self, x: f32, key: &str, stamp: u64, px: &[u8], hits: &mut Vec<HitZone>) -> f32 {
        let size = crate::sys::systray::ICON;
        let bmp = cached_bitmap(&self.canvas.rt, self.icons, &format!("tray:{key}:"), stamp, size, px);
        let s = size as f32;
        let top = ((self.height - s) / 2.0).round();
        let r = gfx::rect(x.round(), top, x.round() + s, top + s);
        if let Some(b) = bmp {
            self.canvas
                .rt
                .DrawBitmap(&b, Some(&r), self.alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        }
        hits.push(HitZone {
            left: x - TRAY_GAP / 2.0,
            right: x + s + TRAY_GAP / 2.0,
            hit: Hit::Tray(key.to_string()),
        });
        x + s
    }

    /// An icon glyph, with `back` dimmed behind it.
    unsafe fn glyph(&self, x: f32, front: char, back: Option<char>, rgb: u32) -> f32 {
        let back_width = back
            .filter(|b| *b != front)
            .map(|b| self.glyph_char(x, b, rgb, 0.3))
            .unwrap_or(0.0);
        let front_width = self.glyph_char(x, front, rgb, 1.0);
        x + front_width.max(back_width)
    }

    /// Draw one glyph `ch` at `x`, centred on the bar's height; returns its width.
    unsafe fn glyph_char(&self, x: f32, ch: char, rgb: u32, opacity: f32) -> f32 {
        let Some(layout) = glyph_layout(self.sh, ch) else {
            return 0.0;
        };
        let m = gfx::metrics(&layout);
        let top = ((self.height - m.height) / 2.0).round();
        self.canvas.draw_text(&layout, (x, top), rgb, opacity);
        m.widthIncludingTrailingWhitespace
    }

    /// A changing number, right-aligned in the width of `widest`.
    unsafe fn number(&self, x: f32, text: &str, widest: &str, rgb: u32) -> f32 {
        let width = text_width(self.sh, text, false);
        let full = width.max(text_width(self.sh, widest, false));
        // Right-aligned, on a whole pixel (no blur as the value changes).
        draw_text(
            &self.canvas,
            self.sh,
            text,
            false,
            rgb,
            (x + full - width).round(),
            self.height,
        );
        x + full
    }

    /// The workspace pills, each with its hit box.
    unsafe fn pills(&self, mut x: f32, pills: &[(f32, bool, bool)], hits: &mut Vec<HitZone>) -> f32 {
        let c = &self.sh.cfg;
        let count = pills.len();
        for (i, (width, occupied, urgent)) in pills.iter().enumerate() {
            let width = *width;
            let mix = pill_color(c, width, *occupied, *urgent);
            if width > 0.3 {
                if let Ok(br) = self.canvas.rt.CreateSolidColorBrush(&mix, None) {
                    // A pill appearing grows from a point: also shrink its height.
                    let pill_h = DOT * (width / DOT).min(1.0);
                    let y = (self.height - pill_h) / 2.0;
                    let pill = D2D1_ROUNDED_RECT {
                        rect: gfx::rect(x, y, x + width, y + pill_h),
                        radiusX: pill_h / 2.0,
                        radiusY: pill_h / 2.0,
                    };
                    self.canvas.rt.FillRoundedRectangle(&pill, &br);
                }
            }
            // Generous hit box around each pill.
            hits.push(HitZone {
                left: x - PILL_GAP / 2.0,
                right: x + width + PILL_GAP / 2.0,
                hit: Hit::Workspace(i as i32 + 1),
            });
            x += width + if i + 1 < count { pill_gap(width) } else { 0.0 };
        }
        x
    }

    /// A small usage meter filled to `frac` (in the warning colour above 85 %).
    /// A ring filled clockwise from the top by `frac`.
    unsafe fn meter(&self, x: f32, frac: f64) -> f32 {
        let c = &self.sh.cfg;
        let r = (METER_W - METER_STROKE) / 2.0;
        let (cx, cy) = (x + METER_W / 2.0, self.height / 2.0);
        let ring = D2D1_ELLIPSE {
            point: Vector2 { X: cx, Y: cy },
            radiusX: r,
            radiusY: r,
        };
        if let Some(br) = self.canvas.brush(c.dim, 0.45) {
            self.canvas.rt.DrawEllipse(&ring, &br, METER_STROKE, None);
        }
        let frac = frac.clamp(0.0, 1.0) as f32;
        let Some(br) = self.canvas.brush(if frac > 0.85 { c.warning } else { c.accent }, 1.0) else {
            return x + METER_W;
        };
        if frac >= 0.999 {
            self.canvas.rt.DrawEllipse(&ring, &br, METER_STROKE, None);
        } else if frac > 0.0 {
            let end = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac;
            let caps = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                ..Default::default()
            };
            let style = self.sh.d2d.CreateStrokeStyle(&caps, None).ok();
            let Ok(path) = self.sh.d2d.CreatePathGeometry() else {
                return x + METER_W;
            };
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(Vector2 { X: cx, Y: cy - r }, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: Vector2 {
                        X: cx + r * end.cos(),
                        Y: cy + r * end.sin(),
                    },
                    size: D2D_SIZE_F { width: r, height: r },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: if frac > 0.5 {
                        D2D1_ARC_SIZE_LARGE
                    } else {
                        D2D1_ARC_SIZE_SMALL
                    },
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                if sink.Close().is_ok() {
                    self.canvas.rt.DrawGeometry(&path, &br, METER_STROKE, style.as_ref());
                }
            }
        }
        x + METER_W
    }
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
                // Opaque: the bar paints every pixel.
                bar.target = gfx::hwnd_target(&sh.d2d, h, (bar.rect.w, bar.rect.h), false);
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
                .map(|(a, ..)| if *a { PILL_ACTIVE } else { DOT })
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
/// Folds the tray accordion back, a second after the mouse left it.
const TIMER_TRAY: usize = 4;
static TRAY_FOLDING: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The tray icon whose name is shown.
    static LABELLED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Show the name (tooltip) of tray icon `key` at screen span `span` under bar `h`, or hide it.
fn tray_label(h: HWND, icon: Option<(String, (i32, i32))>) {
    let key = icon.as_ref().map(|(k, _)| k.clone());
    if LABELLED.with(|l| l.replace(key.clone())) == key {
        return;
    }
    let Some((key, span)) = icon else {
        return crate::ui::label::hide();
    };
    // No tooltip (Electron drops it when it registers its icon again): the program's name.
    // shortcut: the file name ("claude"), not the product name; read the version info if that looks poor.
    let tip = crate::sys::systray::icons()
        .into_iter()
        .find(|i| i.key() == key)
        .map(|i| match i.tip.trim() {
            "" => {
                let exe = crate::sys::win::Win(i.hwnd).exe_path();
                let stem = std::path::Path::new(&exe)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned());
                let stem = stem.unwrap_or_default();
                let mut c = stem.chars();
                c.next()
                    .map(|f| f.to_uppercase().chain(c).collect())
                    .unwrap_or_default()
            }
            t => t.to_string(),
        });
    let rect = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect));
    let cfg = SHARED.with(|s| s.borrow().as_ref().map(|sh| sh.cfg.clone()));
    let (Some(tip), Some(rect), Some(cfg)) = (tip, rect, cfg) else {
        return crate::ui::label::hide();
    };
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(h) }.max(96);
    let top = rect.bottom() + (6 * dpi / 96) as i32;
    crate::ui::label::show(&tip, ((span.0 + span.1) / 2, top), false, rect, &cfg, false, dpi);
}

/// The mouse is (not) `over` the tray accordion of bar `h`: cancel or start its folding.
fn tray_hover(h: HWND, over: bool) {
    if over {
        if TRAY_FOLDING.swap(false, Ordering::Relaxed) {
            BARS.with(|b| {
                for k in b.borrow().keys() {
                    let _ = unsafe { KillTimer(Some(HWND(*k as *mut _)), TIMER_TRAY) };
                }
            });
        }
    } else if TRAY_OPEN.load(Ordering::Relaxed) && !TRAY_FOLDING.swap(true, Ordering::Relaxed) {
        unsafe { SetTimer(Some(h), TIMER_TRAY, 1000, None) };
    }
}

/// A clickable span of a bar, in client x.
struct HitZone {
    left: f32,
    right: f32,
    hit: Hit,
}

fn hit_at(h: HWND, x: f32) -> Option<(usize, Hit)> {
    hit_span(h, x).map(|(m, hit, _)| (m, hit))
}

/// The hit under `x`, with its span on the screen (x0, x1).
fn hit_span(h: HWND, x: f32) -> Option<(usize, Hit, (i32, i32))> {
    BARS.with(|b| {
        b.borrow().get(&(h.0 as isize)).and_then(|bar| {
            bar.hits
                .iter()
                .find(|zone| x >= zone.left && x <= zone.right)
                .map(|zone| {
                    let span = (bar.rect.x + zone.left as i32, bar.rect.x + zone.right as i32);
                    (bar.monitor, zone.hit.clone(), span)
                })
        })
    })
}

/// Open (or close) a panel under the module at screen span `span` of bar `h`.
fn toggle_panel_under(h: HWND, kind: crate::ui::panel::Kind, span: (i32, i32)) {
    let Some(rect) = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect)) else {
        return;
    };
    let Some(cfg) = SHARED.with(|s| s.borrow().as_ref().map(|sh| sh.cfg.clone())) else {
        return;
    };
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(h) }.max(96);
    crate::ui::panel::toggle(kind, span, rect, &cfg, dpi);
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
pub(crate) fn open_uri(uri: &str) {
    if let Err(e) = crate::sys::autostart::launch(&format!("\"{uri}\"")) {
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
    crate::sys::win::tap_key(windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0);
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
            crate::sys::audio::toggle_mute();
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
        // Reached from tray messages, which may arrive while the bars are being changed (then
        // they repaint anyway): skip rather than panic.
        let Ok(bars) = b.try_borrow() else { return };
        for h in bars.keys() {
            unsafe {
                SetTimer(Some(HWND(*h as *mut _)), TIMER_SOON, 60, None);
            }
        }
    });
}

fn bar_monitor(h: HWND) -> Option<usize> {
    BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.monitor))
}

/// Put the bars back above the overlays and the overview (which cover a floating bar's gap).
pub fn raise() {
    for h in APPBARS.lock().unwrap().iter() {
        // SAFETY: plain window call on our own window; a hidden bar stays hidden.
        unsafe {
            let _ = SetWindowPos(
                HWND(*h as *mut _),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

/// `bar:margin` of the current config.
fn margin() -> (i32, i32) {
    SHARED.with(|s| s.borrow().as_ref().map_or((0, 0), |sh| sh.cfg.margin))
}

/// Place bar `h` at `r` (the visible bar). With a margin, the space reserved for it also
/// covers the gap above, and the window floats inside it.
unsafe fn set_appbar_pos(h: HWND, r: Rect) -> Rect {
    let (m, side) = margin();
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        uEdge: ABE_TOP,
        rc: RECT {
            left: r.x - side,
            top: r.y - m,
            right: r.right() + side,
            bottom: r.bottom(),
        },
        ..Default::default()
    };
    SHAppBarMessage(ABM_QUERYPOS, &mut abd);
    abd.rc.bottom = abd.rc.top + r.h + m;
    SHAppBarMessage(ABM_SETPOS, &mut abd);
    let got = Rect::from_ltrb(abd.rc.left + side, abd.rc.top + m, abd.rc.right - side, abd.rc.bottom);
    let _ = SetWindowPos(h, Some(HWND_TOPMOST), got.x, got.y, got.w, got.h, SWP_NOACTIVATE);
    // 2 = rounded, 1 = square.
    win32::dwm_set(
        h,
        windows::Win32::Graphics::Dwm::DWMWA_WINDOW_CORNER_PREFERENCE,
        &(if (m, side) != (0, 0) { 2u32 } else { 1u32 }),
    );
    got
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            on_paint(h);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            on_timer(h, wp.0);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let x = (lp.0 & 0xFFFF) as i16 as f32;
            let hit = hit_span(h, x);
            let over = matches!(hit, Some((_, Hit::Tray(_) | Hit::Module("tray"), _)));
            tray_hover(h, over);
            match hit {
                Some((_, Hit::Tray(key), span)) => tray_label(h, Some((key, span))),
                _ => tray_label(h, None),
            }
            if TRAY_OPEN.load(Ordering::Relaxed) {
                use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
                let mut t = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut t);
            }
            LRESULT(0)
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            tray_hover(h, false);
            tray_label(h, None);
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            // The icon's menu or window takes over (no label again until another icon).
            crate::ui::label::hide();
            on_button_up(h, msg, lp);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            on_wheel(h, wp, lp);
            LRESULT(0)
        }
        WM_APPBAR => {
            on_appbar(h, wp, lp);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// `WM_PAINT`: draw the bar, timing slow paints.
unsafe fn on_paint(h: HWND) {
    let mut ps = PAINTSTRUCT::default();
    BeginPaint(h, &mut ps);
    let t0 = Instant::now();
    paint(h);
    let dt = t0.elapsed();
    if dt > std::time::Duration::from_millis(4) {
        tracing::debug!("bar: slow paint {:.1} ms", dt.as_secs_f32() * 1000.0);
    }
    let _ = EndPaint(h, &ps);
}

/// `WM_TIMER`: an animation frame, or a tick (sample the stats and the volume, then redraw).
unsafe fn on_timer(h: HWND, timer: usize) {
    if timer == TIMER_ANIM {
        // Animation frame: just redraw (paint stops the timer when done).
        let _ = InvalidateRect(Some(h), None, false);
        return;
    }
    if timer == TIMER_TRAY {
        let _ = KillTimer(Some(h), TIMER_TRAY);
        TRAY_FOLDING.store(false, Ordering::Relaxed);
        // An icon's menu or flyout is open: wait until it closes.
        if tray_popup_open() {
            tray_hover(h, false);
        } else {
            TRAY_OPEN.store(false, Ordering::Relaxed);
            refresh_soon();
        }
        return;
    }
    if timer == TIMER_SOON {
        let _ = KillTimer(Some(h), TIMER_SOON);
    }
    let tb = taskbar_now();
    let seen = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.taskbar));
    if tb != 0 && seen.is_some_and(|s| s != tb) {
        on_taskbar_created(h, tb);
    }
    let wants_volume = uses_module("volume");
    if uses_module("tray") || uses_module("minimized") {
        crate::sys::systray::keep_in_front();
    }
    SHARED.with(|s| {
        if let Some(sh) = s.borrow_mut().as_mut() {
            if sh.last_sample.is_none_or(|t| t.elapsed().as_millis() >= 1900) {
                sh.stats.sample();
                sh.last_sample = Some(Instant::now());
            }
            // `refresh_soon` (volume key, slider) reads it again at once, for the first bar only.
            let max_age = if timer == TIMER_SOON { 50 } else { 900 };
            if wants_volume && sh.volume_at.elapsed().as_millis() >= max_age {
                sh.volume = crate::sys::audio::state();
                sh.volume_at = Instant::now();
            }
        }
    });
    let _ = InvalidateRect(Some(h), None, false);
}

/// `WM_xBUTTONUP` (`msg`): act on what the click lands on.
fn on_button_up(h: HWND, msg: u32, lp: LPARAM) {
    let x = (lp.0 & 0xFFFF) as i16 as f32;
    let hit = hit_span(h, x);
    // A click elsewhere on the bar closes an open panel.
    let panel = match &hit {
        Some((_, Hit::Module("network"), _)) => Some(crate::ui::panel::Kind::Network),
        Some((_, Hit::Module("volume"), _)) => Some(crate::ui::panel::Kind::Volume),
        _ => None,
    };
    if msg != WM_LBUTTONUP || panel.is_none() {
        crate::ui::panel::hide();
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
        Some((_, Hit::Tray(key), span)) => tray_click(h, msg, &key, span),
        _ => {}
    }
}

/// A click (`msg`) on the notification-area icon `key`, at screen span `span` of bar `h`: passed
/// on to its application, as if under the bar's bottom edge.
fn tray_click(h: HWND, msg: u32, key: &str, span: (i32, i32)) {
    let button = match msg {
        WM_LBUTTONUP => crate::sys::systray::Button::Left,
        WM_RBUTTONUP => crate::sys::systray::Button::Right,
        _ => crate::sys::systray::Button::Middle,
    };
    let bottom = BARS
        .with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect.bottom()))
        .unwrap_or(0);
    if let Some(i) = crate::sys::systray::icons().into_iter().find(|i| i.key() == key) {
        TRAY_CLICKED.store(crate::sys::win::Win(i.hwnd).pid(), Ordering::Relaxed);
    }
    crate::sys::systray::click(key, button, (span.0 + span.1) / 2, bottom);
}

/// Process of the last clicked tray icon.
static TRAY_CLICKED: AtomicU32 = AtomicU32::new(0);

/// A menu is open (any visible one: Windows keeps hidden menu windows around), or the foreground
/// window is a caption-less popup of the last clicked tray icon's application (OneDrive's flyout).
fn tray_popup_open() -> bool {
    // SAFETY: plain window queries.
    unsafe {
        let mut after = None;
        while let Ok(m) = FindWindowExW(None, after, w!("#32768"), None) {
            if m.is_invalid() {
                break;
            }
            if IsWindowVisible(m).as_bool() {
                return true;
            }
            after = Some(m);
        }
        let fg = GetForegroundWindow();
        let popup = (GetWindowLongW(fg, GWL_STYLE) as u32 & WS_CAPTION.0) != WS_CAPTION.0;
        popup && !fg.is_invalid() && crate::sys::win::Win(fg.0 as isize).pid() == TRAY_CLICKED.load(Ordering::Relaxed)
    }
}

/// `WM_MOUSEWHEEL`: the volume over the volume module, the workspaces anywhere else.
unsafe fn on_wheel(h: HWND, wp: WPARAM, lp: LPARAM) {
    let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
    // Wheel coordinates are on the screen.
    let mut pt = windows::Win32::Foundation::POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    };
    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt);
    match hit_at(h, pt.x as f32) {
        Some((_, Hit::Module("volume"))) => {
            crate::sys::audio::step(if delta > 0 { 0.02 } else { -0.02 });
            refresh_soon();
        }
        _ if crate::sys::input::wheel_burst(GetMessageTime() as u32) => {}
        _ => {
            if let Some(monitor) = bar_monitor(h) {
                push(BarEvent::Scroll {
                    monitor,
                    delta: if delta < 0 { 1 } else { -1 },
                });
            }
        }
    }
}

/// `WM_APPBAR`: a notification of the shell about the appbars.
unsafe fn on_appbar(h: HWND, wp: WPARAM, lp: LPARAM) {
    match wp.0 as u32 {
        ABN_POSCHANGED => {
            let r = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect));
            if let Some(r) = r {
                set_appbar_pos(h, r);
            }
        }
        ABN_FULLSCREENAPP => {
            // A fullscreen app (game, video...) on this monitor: step aside.
            let fg = Win::from_hwnd(GetForegroundWindow());
            // Our overlays and overview (over a floating bar's gap) or the desktop: not an app.
            let ours = fg.pid() == windows::Win32::System::Threading::GetCurrentProcessId();
            if lp.0 != 0 && (ours || crate::sys::win::is_shell_class(&fg.class())) {
                return;
            }
            let full = lp.0 != 0 && {
                let r = fg.window_rect();
                BARS.with(|b| {
                    b.borrow()
                        .get(&(h.0 as isize))
                        .is_some_and(|x| r.contains(x.rect.x + 1, x.rect.y + 1))
                })
            };
            BARS.with(|b| {
                if let Some(x) = b.borrow_mut().get_mut(&(h.0 as isize)) {
                    x.app_fullscreen = full;
                }
            });
            update_hidden(h);
        }
        _ => {}
    }
}

/// Explorer's taskbar window now (0: none, Explorer is not running).
fn taskbar_now() -> isize {
    crate::sys::systray::real_taskbar().map_or(0, |t| t.0 as isize)
}

/// Explorer restarted (its taskbar `tb` is new): it forgot the appbars, register again to get the
/// space back. Its "TaskbarCreated" broadcast does not reach us elevated, hence the polling.
/// Until the new taskbar accepts us, the next tick tries again.
unsafe fn on_taskbar_created(h: HWND, tb: isize) {
    let r = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect));
    if let Some(r) = r {
        if !register_appbar(h) {
            return;
        }
        set_appbar_pos(h, r);
        BARS.with(|b| {
            if let Some(x) = b.borrow_mut().get_mut(&(h.0 as isize)) {
                x.taskbar = tb;
            }
        });
        tracing::info!("bar: space reserved again after an Explorer start");
    }
}

/// Make `h` an appbar (the shell reserves its space). Elevated, Windows (UIPI) would drop the
/// shell's notifications to it unless they are allowed.
unsafe fn register_appbar(h: HWND) -> bool {
    let _ = ChangeWindowMessageFilterEx(h, WM_APPBAR, MSGFLT_ALLOW, None);
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        uCallbackMessage: WM_APPBAR,
        ..Default::default()
    };
    SHAppBarMessage(ABM_NEW, &mut abd) != 0
}

/// Hide bar `h` while a window is fullscreen on its monitor: one of ours (its state) or an app
/// the shell reports (game, video). Either alone must not show it back.
fn update_hidden(h: HWND) {
    let changed = BARS.with(|b| {
        b.borrow_mut().get_mut(&(h.0 as isize)).and_then(|x| {
            let hidden = x.state.fullscreen || x.app_fullscreen;
            let c = x.hidden != hidden;
            x.hidden = hidden;
            c.then_some(hidden)
        })
    });
    if let Some(hidden) = changed {
        // Cloaked, not hidden: it keeps its picture (shown again at once, never an empty outline
        // waiting for a paint), and the animations leave a cloaked window out.
        win32::dwm_set(h, windows::Win32::Graphics::Dwm::DWMWA_CLOAK, &(hidden as u32));
    }
}

fn register_class() {
    win32::register_class(w!("WixenBar"), Some(wndproc));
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
        let (d2d, dw) = gfx::factories()?;
        let family = wide(&cfg.font);
        // Points to pixels. Top-aligned: we position the line ourselves (see `center_offset`).
        let size = cfg.font_size * 96.0 / 72.0;
        let fmt = |weight| gfx::text_format(&dw, &cfg.font, weight, size, false);
        let normal = fmt(DWRITE_FONT_WEIGHT_NORMAL)?;
        let bold = fmt(DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let normal_off = center_offset(&dw, &normal, &family, DWRITE_FONT_WEIGHT_NORMAL, size);
        let bold_off = center_offset(&dw, &bold, &family, DWRITE_FONT_WEIGHT_SEMI_BOLD, size);
        let mut stats = Stats::default();
        stats.sample();
        // Icons a bit larger than the text, like the Windows taskbar.
        let glyph = gfx::text_format(&dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, size * 0.95, false);
        let mods = [&cfg.modules_left, &cfg.modules_center, &cfg.modules_right];
        if mods.iter().any(|v| v.iter().any(|m| m == "network")) {
            crate::sys::net::start();
        }
        let volume = if mods.iter().any(|v| v.iter().any(|m| m == "volume")) {
            crate::sys::audio::state()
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
            volume_at: Instant::now(),
            normal_off,
            bold_off,
            d2d,
            dw,
        })
    }
}

/// Release Direct2D / DirectWrite objects while the libraries are still loaded (call at exit).
pub fn release_graphics() {
    crate::ui::panel::release_graphics();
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
        let margin_changed = margin() != cfg.margin;
        let font_changed = SHARED.with(|s| {
            s.borrow()
                .as_ref()
                .is_none_or(|sh| sh.cfg.font != cfg.font || sh.cfg.font_size != cfg.font_size)
        });
        let mods = [&cfg.modules_left, &cfg.modules_center, &cfg.modules_right];
        if mods.iter().any(|v| v.iter().any(|m| m == "network")) {
            crate::sys::net::start();
        }
        // Capture the notification-area icons only while the module is shown.
        // (also for the badges of the minimized windows' icons, which come the same way)
        if cfg.enabled && mods.iter().any(|v| v.iter().any(|m| m == "notifications")) {
            crate::sys::notifications::start();
        }
        if cfg.enabled && mods.iter().any(|v| v.iter().any(|m| m == "tray" || m == "minimized")) {
            crate::sys::systray::start();
        } else {
            crate::sys::systray::stop();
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
        // The visible bar on monitor `m`: work area extents (minus side taskbars), on the top edge.
        let (top, side) = cfg.margin;
        let place = |m: &Monitor| Rect::new(m.work.x + side, m.rect.y + top, m.work.w - 2 * side, cfg.height);
        if wanted == current && !height_changed && !margin_changed {
            // Same monitors: follow the work area's left/right edges (taskbar moved / resized).
            let mut moved = false;
            for ((_, _, h), m) in self.bars.iter().zip(mons) {
                let hwnd = HWND(*h as *mut _);
                let cur = BARS.with(|b| b.borrow().get(h).map(|x| x.rect));
                let Some(cur) = cur else { continue };
                let want = place(m);
                if cur.x == want.x && cur.w == want.w {
                    continue;
                }
                let got = unsafe { set_appbar_pos(hwnd, want) };
                BARS.with(|b| {
                    if let Some(x) = b.borrow_mut().get_mut(h) {
                        x.rect = Rect::new(got.x, got.y, got.w.max(1), got.h.max(1));
                        if let Some(t) = &x.target {
                            gfx::fit_target(t, (x.rect.w, x.rect.h));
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
            let r = place(m);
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
                            app_fullscreen: false,
                            icons: HashMap::new(),
                            pills: Vec::new(),
                            tray: Tween::fixed(if TRAY_OPEN.load(Ordering::Relaxed) { 1.0 } else { 0.0 }),
                            drawn: None,
                            taskbar: taskbar_now(),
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
            update_hidden(HWND(*h as *mut _));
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
