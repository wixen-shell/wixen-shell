//! Top bar: one AppBar window per monitor (the shell reserves the space, so the work area and the
//! tiles start below it), drawn with Direct2D / DirectWrite.
//!
//! Modules: workspaces (click / scroll), title, clock, date, cpu, ram, disks, media, power...

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::sys::win32::{self, wide};
use crate::ui::gfx::{self, color, glyph, Canvas};
use crate::ui::joint::{self, Out, Sheet};
use crate::ui::menu::{self, Entry, Source, Then};
use crate::ui::pane::{self, Look, Pane};
use crate::ui::panel::{self, Kind};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS, TIME_FORMAT_FLAGS};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1Factory, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_ELLIPSE,
    D2D1_ROUNDED_RECT,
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
use wixen_core::actions::WallpaperCmd;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;
use wixen_core::layout::Mode;

use crate::sys::autostart;
use crate::sys::monitor::Monitor;
use crate::sys::stats::Stats;
use crate::sys::win::Win;

/// What the bar of one monitor shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BarState {
    /// (shown, has windows, has a window asking for attention) for each workspace of the
    /// monitor, in order.
    pub workspaces: Vec<(bool, bool, bool)>,
    /// The title of the focused window; without one here, how many windows are open on this monitor
    /// (nothing: none).
    pub title: String,
    /// Executable path of the window whose title is shown (for its icon).
    pub title_exe: String,
    /// Id of that window (0: none): another one cross-fades the title.
    pub title_win: u64,
    /// This monitor is the focused one.
    pub focused: bool,
    /// A window is in real fullscreen on this monitor: hide the bar.
    pub fullscreen: bool,
    /// The mode of the shown workspace, and how many windows its `focus` mode keeps minimized.
    pub mode: Mode,
    pub put_away: usize,
    /// The main monitor (its bar has the `primary` modules).
    pub primary: bool,
    /// Minimized windows of the shown workspace: (window id, executable path for the icon).
    pub minimized: Vec<(u64, String)>,
    /// The pinned ones among them, by id (shown in a container, first).
    pub pinned: Vec<u64>,
    /// Windows asking for attention (flashing), by id.
    pub urgent: Vec<u64>,
    /// Snapshots (`savesnapshot`), in order: (number, its workspaces are the ones shown).
    pub snapshots: Vec<(u8, bool)>,
}

#[derive(Clone, Debug)]
pub enum BarEvent {
    /// Click on the N-th workspace (1-based) of a monitor.
    Workspace { monitor: usize, index: i32 },
    /// Wheel on the bar of a monitor: +1 next, -1 previous.
    Scroll { monitor: usize, delta: i32 },
    /// Click on a minimized window's icon: restore it.
    Restore(u64),
    /// Middle click on it: close it.
    Close(u64),
    /// Bring a window to the front (the application playing), on its workspace.
    Show(u64),
    /// Click on the title, on `bar`, where it spans screen x `span`: list the windows of that monitor
    /// ([`open_windows`]).
    Windows {
        monitor: usize,
        bar: isize,
        span: (i32, i32),
    },
    /// Something to do with a window, chosen in that list.
    Window { id: u64, cmd: menu::WindowCmd },
    /// Click on a snapshot's pill: show it again (`forget`: right click, forget it).
    Snapshot { monitor: usize, n: u8, forget: bool },
    /// An item chosen in a menu of the menus face: its action, on that monitor.
    Menu {
        monitor: usize,
        action: wixen_core::actions::Action,
    },
}

const WM_APPBAR: u32 = WM_APP + 60;
/// A fullscreen window is being dragged: the bars show, even over a fullscreen window.
static HELD: AtomicBool = AtomicBool::new(false);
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
    /// A snapshot's pill, by number.
    Snapshot(u8),
    /// The title of the N-th menu (0-based) of the menus face.
    Menu(usize),
}

struct Bar {
    monitor: usize,
    rect: Rect,
    state: BarState,
    pane: Option<Pane>,
    /// Clickable areas: (x0, x1, what).
    hits: Vec<HitZone>,
    /// What its sections (left, centre, right) span: (x0, x1).
    sections: [(f32, f32); 3],
    hidden: bool,
    /// The shell reports a fullscreen app (game, video...) on this monitor.
    app_fullscreen: bool,
    /// Window icons for this bar's render target (by executable path).
    icons: HashMap<String, Option<ID2D1Bitmap>>,
    /// Width of each workspace pill (it grows / shrinks when the workspace is shown / left).
    pills: Vec<Tween>,
    /// How unfolded the tray accordion is (0..1).
    tray: Tween,
    /// Minimized windows' icons, with those fading out (see `sync_fades`).
    mins: Vec<MinFade>,
    /// Titles: the shown one last, those of the windows focused before fading out.
    titles: Vec<TitleFade>,
    /// How shown the `media` module is (0..1): it fades in and out with the playback.
    media: Tween,
    /// The ground it shares with the panel out of it, once there was one.
    sheet: Option<Sheet>,
    /// Fingerprint of what is on screen (None: draw at the next paint).
    drawn: Option<u64>,
    /// Explorer's taskbar the bar is registered with: a new one (Explorer restarted) forgot it.
    taskbar: isize,
    /// A right click turned the bar to its menus face: the section with the `menus` module shows them.
    menus_on: bool,
    /// How far the bar has turned to its menus face (0: modules, 1: menus).
    face: Tween,
    /// The menu whose popup is open (its title is highlighted).
    open_menu: Option<usize>,
    /// How far the bar has slid down into its place (0: whole above the monitor's top).
    shown: Tween,
    /// `rect` is where it goes, but the window is not there yet (`Bars::take_moves`).
    to_move: bool,
    /// The shell does not know yet that `rect` is its place (`tell_shell`).
    to_tell: bool,
}

impl Bar {
    /// Its pane no longer draws: the next painting makes another.
    fn lose_pane(&mut self) {
        self.drawn = None;
        // (The next one has its own ground, until the panel joins it again.)
        self.sheet = None;
        if let Some(pane) = self.pane.take() {
            pane.lost();
        }
    }

    /// Bar `h` shares its ground with panel `out` of it; None: it has its own.
    fn join(&mut self, h: HWND, cfg: &BarConfig, out: Option<Out>) -> windows::core::Result<()> {
        let Some(pane) = &mut self.pane else { return Ok(()) };
        let Some(out) = out else {
            return match &mut self.sheet {
                Some(sheet) if sheet.shows() => {
                    pane.bare(false)?;
                    sheet.show(false)
                }
                _ => Ok(()),
            };
        };
        let sheet = match &mut self.sheet {
            Some(sheet) => sheet,
            none => none.insert(Sheet::new(self.rect)?),
        };
        // SAFETY: a plain query.
        let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(h) }.max(96) as f32 / 96.0;
        let corner = if square(cfg) { 0.0 } else { pane::CORNER * scale };
        sheet.lay(h, self.rect, corner, look(cfg), out)?;
        pane.bare(true)?;
        sheet.show(true)
    }
}

/// A bar against the screen's edges has square corners and no border.
fn square(cfg: &BarConfig) -> bool {
    cfg.margin == (0, 0)
}

/// How a bar looks around its picture.
fn look(cfg: &BarConfig) -> Look {
    Look {
        ground: Some((cfg.background, cfg.glass.opacity)),
        ..Look::new(cfg, cfg.glass, square(cfg))
    }
}

/// Length of the bar's animations.
const ANIM_MS: f32 = 220.0;

/// A value easing towards its target (cubic ease-out).
#[derive(Clone, Copy, Debug)]
pub(super) struct Tween {
    from: f32,
    to: f32,
    start: Instant,
}

impl Tween {
    pub(super) fn fixed(v: f32) -> Self {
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

    pub(super) fn value(&self, ms: f32) -> f32 {
        let t = self.progress(ms);
        let e = 1.0 - (1.0 - t).powi(3);
        self.from + (self.to - self.from) * e
    }

    /// It is at `v`, or on its way there.
    pub(super) fn goes_to(&self, v: f32) -> bool {
        self.to == v
    }

    pub(super) fn done(&self, ms: f32) -> bool {
        self.progress(ms) >= 1.0 || self.from == self.to
    }

    /// New target; starts from where the value is now (`ms` 0: there at once).
    pub(super) fn set(&mut self, to: f32, ms: f32) {
        if ms <= 0.0 {
            *self = Self::fixed(to);
        } else if to != self.to {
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
    /// Minimized windows' icons: (window id, executable path, pinned, opacity).
    mins: Vec<(u64, String, bool, f32)>,
    /// Titles: (title, executable path, monitor focused, opacity).
    titles: Vec<(String, String, bool, f32)>,
    media: f32,
}

/// A minimized window's icon, fading in (shown) or out (restored, or its workspace left).
#[derive(Clone, Debug)]
struct MinFade {
    id: u64,
    path: String,
    pinned: bool,
    fade: Tween,
}

/// The title of a focused window, fading in, or out once another window is focused.
#[derive(Clone, Debug)]
struct TitleFade {
    win: u64,
    title: String,
    exe: String,
    focused: bool,
    fade: Tween,
}

/// Point the fades at what `st` shows: new minimized icons and a new title fade in, the others
/// fade out (an icon in its place) and are dropped once gone.
fn sync_fades(mins: &mut Vec<MinFade>, titles: &mut Vec<TitleFade>, st: &BarState, ms: f32) {
    let mut next: Vec<MinFade> = Vec::new();
    for (id, path) in &st.minimized {
        let mut m = mins.iter().find(|m| m.id == *id).cloned().unwrap_or(MinFade {
            id: *id,
            path: String::new(),
            pinned: false,
            fade: Tween::fixed(0.0),
        });
        m.path.clone_from(path);
        m.pinned = st.pinned.contains(id);
        m.fade.set(1.0, ms);
        next.push(m);
    }
    for (i, m) in mins.iter().enumerate() {
        if next.iter().any(|n| n.id == m.id) {
            continue;
        }
        let mut m = m.clone();
        m.fade.set(0.0, ms);
        if m.fade.done(ms) {
            continue;
        }
        // Right after the icon it followed.
        let at = i
            .checked_sub(1)
            .and_then(|p| next.iter().position(|n| n.id == mins[p].id))
            .map_or(0, |p| p + 1);
        next.insert(at, m);
    }
    *mins = next;

    let shown = (!st.title.is_empty()).then_some(st.title_win);
    // (Dimmed too when it is no window's: how many are open.)
    let focused = st.focused && st.title_win != 0;
    match titles.last_mut() {
        // Same window: its title changes in place.
        Some(t) if Some(t.win) == shown && t.fade.to == 1.0 => {
            t.title.clone_from(&st.title);
            t.exe.clone_from(&st.title_exe);
            t.focused = focused;
            t.fade.set(1.0, ms);
        }
        _ => {
            for t in titles.iter_mut() {
                t.fade.set(0.0, ms);
            }
            if let Some(win) = shown {
                let mut fade = Tween::fixed(0.0);
                fade.set(1.0, ms);
                titles.push(TitleFade {
                    win,
                    title: st.title.clone(),
                    exe: st.title_exe.clone(),
                    focused,
                    fade,
                });
            }
        }
    }
    titles.retain(|t| t.fade.to > 0.0 || !t.fade.done(ms));
}

/// Background of a group of icons (pinned windows, tray): the bar's colour a little lighter
/// on a dark bar, a little darker on a light one.
fn container_color(bg: u32) -> u32 {
    let ch = |s: u32| ((bg >> s) & 0xFF) as f32;
    let luma = (0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)) / 255.0;
    let (target, t) = if luma < 0.5 { (255.0, 0.08) } else { (0.0, 0.06) };
    let mix = |s: u32| ((ch(s) + (target - ch(s)) * t).round() as u32) << s;
    mix(16) | mix(8) | mix(0)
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
    give_back(&APPBARS);
}

/// Give back the space reserved by the windows of `appbars`.
pub(super) fn give_back(appbars: &Mutex<Vec<isize>>) {
    let hs: Vec<isize> = match appbars.lock() {
        Ok(mut g) => g.drain(..).collect(),
        Err(p) => p.into_inner().drain(..).collect(),
    };
    for h in hs {
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: HWND(h as *mut _),
            ..Default::default()
        };
        // SAFETY: a plain shell call about our own window.
        unsafe {
            SHAppBarMessage(ABM_REMOVE, &mut abd);
        }
    }
}

/// The time, or the date, as `picture` says.
pub fn format_now(time: bool, picture: &str) -> String {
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
    /// Items at this opacity (0..1), in this fraction of their width (centred in it).
    Fade(f32, Vec<Item>),
    /// Layers drawn on top of each other at their opacity (a cross-fade), as wide as the widest,
    /// each placed in it at this fraction of the room left (0 left, 0.5 centred, 1 right).
    Layers(f32, Vec<(f32, Vec<Item>)>),
    /// Items on a rounded container (`container_color`), shown by this fraction (0..1).
    Group(f32, Vec<Item>),
    /// The playing track's cover: (stamp, premultiplied BGRA `media::ART` square).
    Art(u64, Vec<u8>),
    /// The account picture as a disc: (stamp, premultiplied BGRA `AVATAR` square).
    Avatar(u64, Vec<u8>),
    /// Items over a thin progress line filled to this fraction (0..1).
    Underline(f32, Vec<Item>),
    /// An arc around the middle of the items, turned by this fraction of a turn: they wait.
    Ring(f32, Vec<Item>),
    /// A snapshot's pill: its number, filled with the accent when its workspaces are shown.
    Snapshot(u8, bool),
}

/// Size of a minimized window's icon in the bar.
const WIN_ICON: f32 = 18.0;
const WIN_ICON_GAP: f32 = 8.0;
/// Size of the account picture (`user` module).
const AVATAR: f32 = 22.0;
const TRAY_GAP: f32 = 8.0;
/// Space between a container's edge and its icons, and its corner radius.
const GROUP_PAD: f32 = 8.0;
const GROUP_RADIUS: f32 = 8.0;

/// The `tray` accordion is unfolded.
static TRAY_OPEN: AtomicBool = AtomicBool::new(false);

const PILL_GAP: f32 = 6.0;
const SNAPSHOT_H: f32 = 18.0;
const DOT: f32 = 8.0;
const PILL_ACTIVE: f32 = 26.0;
/// Usage meters: rings of this diameter and stroke.
const METER_W: f32 = 14.0;
const METER_STROKE: f32 = 2.5;
const MODULE_GAP: f32 = 18.0;
/// Radius of the ring around an icon that waits, and how long it does before that shows.
const RING_R: f32 = 13.0;
const RING_DELAY: Duration = Duration::from_millis(300);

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
/// `align`: where the section holding it lays out (0 left, 0.5 centre, 1 right).
fn module_items(name: &str, st: &BarState, sh: &Shared, anim: &Anim, align: f32) -> Vec<Item> {
    let c = &sh.cfg;
    match name {
        "workspaces" => workspace_items(st, anim),
        "snapshots" => st
            .snapshots
            .iter()
            .enumerate()
            .flat_map(|(i, (n, on))| {
                let gap = (i > 0).then_some(Item::Space(PILL_GAP));
                gap.into_iter().chain([Item::Snapshot(*n, *on)])
            })
            .collect(),
        "layout" => vec![Item::icon(glyph::layout(st.mode), c.accent)],
        "title" => title_items(c, anim, align),
        "clock" => vec![Item::Text(format_now(true, &c.time_format), true, c.text)],
        "date" => vec![Item::Text(format_now(false, &c.date_format), false, c.dim)],
        "cpu" => stat_items(c, "CPU".into(), sh.stats.cpu),
        "ram" => stat_items(c, "RAM".into(), sh.stats.ram),
        "tray" => tray_items(c, anim),
        "minimized" => minimized_items(st, anim),
        "volume" => volume_items(c, sh.volume),
        "network" => network_items(c),
        "power" => power_items(c),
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
        "media" => media_items(c, anim.media),
        // This screen shared (`&` in the launcher): with whom, dimmed until they accept.
        "share" => match crate::sys::share::status() {
            Some((name, live)) => vec![
                Item::icon(glyph::SCREEN, if live { c.warning } else { c.dim }),
                Item::Space(6.0),
                Item::Text(name, false, if live { c.text } else { c.dim }),
            ],
            None => vec![],
        },
        "user" => vec![match crate::sys::user::picture(AVATAR as u32) {
            Some((stamp, px)) => Item::Avatar(stamp, px),
            None => Item::icon(glyph::PERSON, c.text),
        }],
        // Accent: a favorite; dimmed: the changes are paused. Nothing while turned off.
        "wallpaper" if crate::sys::wallpaper::enabled() => {
            let color = match crate::sys::wallpaper::shown() {
                Some((p, _)) if p.favorite => c.accent,
                Some((_, true)) => c.dim,
                _ => c.text,
            };
            let icon = vec![Item::icon(glyph::PHOTO, color)];
            match crate::sys::wallpaper::awaited().filter(|t| *t >= RING_DELAY) {
                // A turn a second, in steps: no more than 30 pictures of the bar for it.
                Some(t) if c.animate => vec![Item::Ring((t.as_millis() * 30 / 1000 % 30) as f32 / 30.0, icon)],
                Some(_) => vec![Item::Ring(0.0, icon)],
                None => icon,
            }
        }
        // Zero wide: the module gaps around it make one more gap.
        "space" => vec![Item::Space(0.0)],
        // Nothing: they mark the section a right click turns to the menus, and the one the dashboard
        // comes out of on a left click.
        _ => vec![],
    }
}

/// A usage statistic: its label (in the warning colour above 85 %) and a meter of `frac`; the
/// figure is in the module's tooltip.
fn stat_items(c: &BarConfig, label: String, frac: f64) -> Vec<Item> {
    let color = if frac > 0.85 { c.warning } else { c.dim };
    vec![Item::Text(label, false, color), Item::Space(6.0), Item::Meter(frac)]
}

/// The tooltip of a statistics module: its figures, one per line.
fn stat_tip(module: &str, stats: &crate::sys::stats::Stats) -> Option<String> {
    let pct = |name: &str, f: f64| format!("{name}  {:.0} %", f * 100.0);
    match module {
        "cpu" => Some(pct("CPU", stats.cpu)),
        "ram" => Some(pct("RAM", stats.ram)),
        "disks" => Some(
            stats
                .disks
                .iter()
                .map(|d| pct(&d.name, d.used))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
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

/// `title` module: the focused window's application icon and title, cut at 70 characters, or how many
/// windows are open, cross-fading with the previous one.
fn title_items(c: &BarConfig, anim: &Anim, align: f32) -> Vec<Item> {
    if anim.titles.is_empty() {
        return vec![];
    }
    let row = |full: &str, exe: &str, focused: bool| {
        let mut title: String = full.chars().take(70).collect();
        if full.chars().count() > 70 {
            title.push('…');
        }
        let mut items = Vec::new();
        if !exe.is_empty() {
            items.push(Item::AppIcon(exe.to_string()));
            items.push(Item::Space(WIN_ICON_GAP));
        }
        items.push(Item::Text(title, false, if focused { c.text } else { c.dim }));
        items
    };
    vec![Item::Layers(
        align,
        anim.titles
            .iter()
            .map(|(title, exe, focused, f)| (*f, row(title, exe, *focused)))
            .collect(),
    )]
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
    vec![Item::Group(1.0, items)]
}

/// `minimized` module: the icon of each minimized window, with its badge, fading in and out;
/// the pinned ones first, in a container.
fn minimized_items(st: &BarState, anim: &Anim) -> Vec<Item> {
    let row = |pinned: bool| -> (Vec<Item>, f32) {
        let mut items = Vec::new();
        let mut prev: Option<f32> = None;
        for (id, path, _, f) in anim.mins.iter().filter(|m| m.2 == pinned) {
            // The gap comes and goes with the icons on either side.
            if let Some(p) = prev {
                items.push(Item::Space(WIN_ICON_GAP * p.min(*f)));
            }
            let icon = Item::WinIcon(
                *id,
                path.clone(),
                crate::sys::systray::overlay(*id as isize),
                st.urgent.contains(id),
            );
            items.push(Item::Fade(*f, vec![icon]));
            prev = Some(*f);
        }
        let shown = anim
            .mins
            .iter()
            .filter(|m| m.2 == pinned)
            .map(|m| m.3)
            .fold(0.0, f32::max);
        (items, shown)
    };
    let (pinned, pinned_shown) = row(true);
    let (others, others_shown) = row(false);
    let mut items = Vec::new();
    if !pinned.is_empty() {
        items.push(Item::Group(pinned_shown, pinned));
        if !others.is_empty() {
            items.push(Item::Space(WIN_ICON_GAP * pinned_shown.min(others_shown)));
        }
    }
    items.extend(others);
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

/// `power` module: the battery, in the warning colour when it is low or losing charge while plugged
/// in, in the accent colour while the screen is kept on. Nothing without a battery.
fn power_items(c: &BarConfig) -> Vec<Item> {
    let Some(b) = crate::sys::power::state() else {
        return vec![];
    };
    let color = if b.warn() {
        c.warning
    } else if crate::sys::power::awake() {
        c.accent
    } else {
        c.text
    };
    vec![Item::icon(glyph::battery(b.percent, b.plugged(), b.saver), color)]
}

/// The `power` module's tooltip: the charge and where it goes, and the screen kept on.
fn power_tip() -> Option<String> {
    let b = crate::sys::power::state()?;
    let t = crate::i18n::tr();
    let mut tip = format!("{} % · {}", b.percent, (t.battery_status)(&b));
    if crate::sys::power::awake() {
        tip = format!("{tip}\n{}", t.screen_kept_on);
    }
    Some(tip)
}

/// `media` module, shown by `shown` (0..1): the cover, the title and the artist over the
/// track's progress; dimmed with a pause mark while paused.
fn media_items(c: &BarConfig, shown: f32) -> Vec<Item> {
    let Some(m) = crate::sys::media::state().filter(|_| shown > 0.001) else {
        return vec![];
    };
    let cut = |s: &str, n: usize| {
        let mut t: String = s.chars().take(n).collect();
        if s.chars().count() > n {
            t.push('…');
        }
        t
    };
    let (main, sub) = if m.playing { (c.text, c.dim) } else { (c.dim, c.dim) };
    let mut row = Vec::new();
    match &m.art {
        // Paused: the cover at half opacity (a layer keeps its width, unlike a fade).
        Some((stamp, px)) => row.push(Item::Layers(
            0.5,
            vec![(if m.playing { 1.0 } else { 0.5 }, vec![Item::Art(*stamp, px.clone())])],
        )),
        None => row.push(Item::icon(glyph::MUSIC, sub)),
    }
    row.push(Item::Space(8.0));
    if !m.playing {
        row.push(Item::icon(glyph::PAUSE, sub));
        row.push(Item::Space(4.0));
    }
    let mut text = vec![Item::Text(cut(&m.title, 32), false, main)];
    if !m.artist.trim().is_empty() {
        text.push(Item::Space(6.0));
        text.push(Item::Text(cut(&m.artist, 24), false, sub));
    }
    match m.progress() {
        Some(f) => row.push(Item::Underline(f, text)),
        None => row.extend(text),
    }
    vec![Item::Fade(shown, row)]
}

/// `disks` module: the usage of each disk.
fn disk_items(sh: &Shared) -> Vec<Item> {
    let c = &sh.cfg;
    let mut items = Vec::new();
    for (i, disk) in sh.stats.disks.iter().enumerate() {
        if i > 0 {
            items.push(Item::Space(14.0));
        }
        items.extend(stat_items(c, disk.name.clone(), disk.used));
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

/// A snapshot's pill: its number with some room, at least square.
fn snapshot_width(sh: &Shared, n: u8) -> f32 {
    (text_width(sh, &n.to_string(), true) + 10.0).max(SNAPSHOT_H).round()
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
            Item::Reveal(f, inner) | Item::Fade(f, inner) => items_width(sh, inner) * f,
            Item::Layers(_, layers) => layers
                .iter()
                .map(|(_, inner)| items_width(sh, inner))
                .fold(0.0, f32::max),
            Item::Group(f, inner) => items_width(sh, inner) + 2.0 * GROUP_PAD * f,
            Item::Meter(_) => METER_W,
            Item::Space(s) => *s,
            Item::Art(..) => crate::sys::media::ART as f32,
            Item::Avatar(..) => AVATAR,
            Item::Underline(_, inner) | Item::Ring(_, inner) => items_width(sh, inner),
            Item::Snapshot(n, _) => snapshot_width(sh, *n),
        })
        .sum()
}

/// Program icons loaded so far: the bars draw again when one comes.
static ICONS_LOADED: AtomicU32 = AtomicU32::new(0);

/// Icon of an executable as a bitmap of this render target (cached); None while it loads.
unsafe fn win_icon(
    rt: &ID2D1RenderTarget,
    icons: &mut HashMap<String, Option<ID2D1Bitmap>>,
    path: &str,
) -> Option<Option<ID2D1Bitmap>> {
    if let Some(b) = icons.get(path) {
        return Some(b.clone());
    }
    let icon = crate::ui::launcher::icon_soon(path, WIN_ICON as u32, || {
        ICONS_LOADED.fetch_add(1, Ordering::Relaxed);
        // (Not `wake`: it samples too, on the thread that animates the windows.)
        for h in APPBARS.lock().unwrap().iter() {
            let _ = InvalidateRect(Some(HWND(*h as *mut _)), None, false);
        }
    })?;
    let bmp = icon.and_then(|ic| gfx::bitmap(rt, ic.size, &ic.bgra));
    if bmp.is_some() {
        icons.insert(path.to_string(), bmp.clone());
    }
    Some(bmp)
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
            Item::Fade(f, inner) | Item::Group(f, inner) => {
                (12u8, matches!(it, Item::Group(..)), f.to_bits()).hash(hs);
                hash_items(hs, inner);
                4u8.hash(hs);
            }
            Item::Layers(align, layers) => {
                (13u8, align.to_bits()).hash(hs);
                for (f, inner) in layers {
                    f.to_bits().hash(hs);
                    hash_items(hs, inner);
                    4u8.hash(hs);
                }
            }
            Item::Art(stamp, _) => (14u8, stamp).hash(hs),
            Item::Avatar(stamp, _) => (17u8, stamp).hash(hs),
            Item::Snapshot(n, on) => (16u8, n, on).hash(hs),
            Item::Underline(f, inner) | Item::Ring(f, inner) => {
                (15u8, matches!(it, Item::Ring(..)), f.to_bits()).hash(hs);
                hash_items(hs, inner);
                4u8.hash(hs);
            }
        }
    }
}

/// Draw `s` with its left edge at `x`, centred on the bar's height, at opacity `alpha`; returns
/// its width.
fn draw_text(p: &Canvas, sh: &Shared, s: &str, bold: bool, col: u32, (x, h): (f32, f32), alpha: f32) -> f32 {
    let wdt = text_width(sh, s, bold);
    let top = (h / 2.0 - if bold { sh.bold_off } else { sh.normal_off }).round();
    // Clipped one pixel past its width.
    if let Some((layout, _)) = p.layout(s, if bold { &sh.bold } else { &sh.normal }, wdt + 1.0) {
        p.draw_text(&layout, (x, top), col, alpha);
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
        backdrop: sh.cfg.background,
    };
    let mut hits = Vec::new();
    // Module being drawn: (name, start x).
    let mut module: Option<(&'static str, f32)> = None;
    for it in items {
        x = match it {
            Item::Mark(name) => {
                close_module(&mut module, x - MODULE_GAP, &mut hits);
                // "" = a module that is not clickable.
                module = (!name.is_empty()).then_some((*name, x));
                x
            }
            _ => painter.item(it, x, &mut hits),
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
/// height, the opacity of what is drawn and the colour behind it (the bar's, or a container's).
///
/// Each `Item` kind has its method: it draws the item with its left edge at `x`, pushes its
/// clickable areas to `hits`, and returns the x where the next item starts.
struct Painter<'a> {
    canvas: Canvas<'a>,
    sh: &'a Shared,
    icons: &'a mut HashMap<String, Option<ID2D1Bitmap>>,
    height: f32,
    alpha: f32,
    backdrop: u32,
}

impl Painter<'_> {
    /// Draw `it` (not a module start) at `x`; returns where the next item starts.
    unsafe fn item(&mut self, it: &Item, x: f32, hits: &mut Vec<HitZone>) -> f32 {
        match it {
            Item::WinIcon(id, path, badge, urgent) => self.window_icon(x, *id, path, badge.as_ref(), *urgent, hits),
            Item::AppIcon(path) => {
                self.app_icon(x, path);
                x + WIN_ICON
            }
            Item::Reveal(frac, inner) => self.reveal(x, *frac, inner, hits),
            Item::TrayIcon(key, stamp, px) => self.tray_icon(x, key, *stamp, px, hits),
            Item::Glyph { front, back, color } => self.glyph(x, *front, *back, *color),
            Item::Text(s, bold, col) => {
                x + draw_text(&self.canvas, self.sh, s, *bold, *col, (x, self.height), self.alpha)
            }
            Item::Num { text, widest, color } => self.number(x, text, widest, *color),
            Item::Pills(pills) => self.pills(x, pills, hits),
            Item::Meter(frac) => self.meter(x, *frac),
            Item::Space(s) => x + s,
            Item::Mark(_) => x,
            Item::Fade(frac, inner) => {
                let full = items_width(self.sh, inner);
                let slot = full * frac;
                // Centred in what is left of its width.
                self.faded(*frac, inner, x + (slot - full) / 2.0, hits);
                x + slot
            }
            Item::Layers(align, layers) => {
                let full = items_width(self.sh, std::slice::from_ref(it));
                // Each aligned in the widest as its section is: no jump once a wider one has
                // faded out.
                for (alpha, inner) in layers {
                    let left = x + ((full - items_width(self.sh, inner)) * align).round();
                    self.faded(*alpha, inner, left, hits);
                }
                x + full
            }
            Item::Group(frac, inner) => self.group(x, *frac, inner, hits),
            Item::Art(stamp, px) => self.picture(x, "media:", crate::sys::media::ART, *stamp, px),
            Item::Avatar(stamp, px) => self.picture(x, "user:", AVATAR as u32, *stamp, px),
            Item::Underline(frac, inner) => self.underline(x, *frac, inner, hits),
            Item::Ring(turn, inner) => {
                let end = self.run(inner, x, hits);
                let (at, r) = (
                    ((x + end) / 2.0, self.height / 2.0),
                    RING_R.min(self.height / 2.0 - 2.0),
                );
                self.canvas
                    .arc(at, r, (*turn, 0.3), 2.0, self.sh.cfg.accent, self.alpha);
                end
            }
            Item::Snapshot(n, on) => self.snapshot(x, *n, *on, hits),
        }
    }

    /// A `size` square picture (the playing track's cover, the account picture), centred on the
    /// bar's height and cached under `prefix`.
    unsafe fn picture(&mut self, x: f32, prefix: &str, size: u32, stamp: u64, px: &[u8]) -> f32 {
        let s = size as f32;
        if let Some(b) = cached_bitmap(&self.canvas.rt, self.icons, prefix, stamp, size, px) {
            let top = ((self.height - s) / 2.0).round();
            let r = gfx::rect(x.round(), top, x.round() + s, top + s);
            self.canvas
                .rt
                .DrawBitmap(&b, Some(&r), self.alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        }
        x + s
    }

    /// `inner`, with a thin line under it: a dim track, filled with the accent to `frac`.
    unsafe fn underline(&mut self, x: f32, frac: f32, inner: &[Item], hits: &mut Vec<HitZone>) -> f32 {
        let end = self.run(inner, x, hits);
        let c = &self.sh.cfg;
        // Under the descenders, clear of the bar's edge.
        let font_px = c.font_size * 96.0 / 72.0;
        let y = (self.height / 2.0 + font_px * 0.7).round().min(self.height - 3.0);
        self.canvas
            .fill(gfx::rect(x, y, end, y + 2.0), 1.0, c.dim, 0.3 * self.alpha);
        let fill = x + (end - x) * frac.clamp(0.0, 1.0);
        if fill - x >= 1.0 {
            self.canvas
                .fill(gfx::rect(x, y, fill, y + 2.0), 1.0, c.accent, self.alpha);
        }
        end
    }

    /// Draw `items` from `x`; returns where the next item starts.
    unsafe fn run(&mut self, items: &[Item], mut x: f32, hits: &mut Vec<HitZone>) -> f32 {
        for it in items {
            x = self.item(it, x, hits);
        }
        x
    }

    /// `items` from `x`, at `alpha` times the current opacity.
    unsafe fn faded(&mut self, alpha: f32, items: &[Item], x: f32, hits: &mut Vec<HitZone>) -> f32 {
        let saved = self.alpha;
        self.alpha *= alpha;
        let end = self.run(items, x, hits);
        self.alpha = saved;
        end
    }

    /// `inner` on a rounded container, which grows its margins and fades in with `frac`.
    unsafe fn group(&mut self, x: f32, frac: f32, inner: &[Item], hits: &mut Vec<HitZone>) -> f32 {
        let fill = container_color(self.sh.cfg.background);
        let pad = GROUP_PAD * frac;
        let width = items_width(self.sh, inner) + 2.0 * pad;
        let h = (self.height - 6.0).min(WIN_ICON + 8.0);
        let top = ((self.height - h) / 2.0).round();
        self.canvas.fill(
            gfx::rect(x, top, x + width, top + h),
            GROUP_RADIUS,
            fill,
            frac * self.alpha,
        );
        let saved = self.backdrop;
        self.backdrop = fill;
        self.run(inner, x + pad, hits);
        self.backdrop = saved;
        x + width
    }

    /// The icon of executable `path` at `x` (a grey square without one, nothing while it loads);
    /// returns where it went.
    unsafe fn app_icon(&mut self, x: f32, path: &str) -> D2D_RECT_F {
        let top = ((self.height - WIN_ICON) / 2.0).round();
        let r = gfx::rect(x.round(), top, x.round() + WIN_ICON, top + WIN_ICON);
        let bitmap = if path.is_empty() {
            Some(None)
        } else {
            win_icon(&self.canvas.rt, self.icons, path)
        };
        match bitmap {
            None => {}
            Some(Some(b)) => {
                let opacity = 0.9 * self.alpha;
                self.canvas
                    .rt
                    .DrawBitmap(&b, Some(&r), opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None)
            }
            Some(None) => self.canvas.fill(r, 4.0, self.sh.cfg.dim, 0.8 * self.alpha),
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
            .fill_circle(center, s / 2.0 + 1.5, self.backdrop, self.alpha);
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
            let mut sub = Vec::new();
            self.faded(frac, inner, left, &mut sub);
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
        self.canvas.draw_text(&layout, (x, top), rgb, opacity * self.alpha);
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
            ((x + full - width).round(), self.height),
            self.alpha,
        );
        x + full
    }

    /// A snapshot's pill, with its hit box.
    unsafe fn snapshot(&mut self, x: f32, n: u8, on: bool, hits: &mut Vec<HitZone>) -> f32 {
        let c = &self.sh.cfg;
        let (w, label) = (snapshot_width(self.sh, n), n.to_string());
        let top = ((self.height - SNAPSHOT_H) / 2.0).round();
        let (fill, text) = if on {
            (c.accent, c.background)
        } else {
            (container_color(c.background), c.dim)
        };
        let pill = gfx::rect(x, top, x + w, top + SNAPSHOT_H);
        self.canvas.fill(pill, 4.0, fill, self.alpha);
        let tw = text_width(self.sh, &label, true);
        let at = ((x + (w - tw) / 2.0).round(), self.height);
        draw_text(&self.canvas, self.sh, &label, true, text, at, self.alpha);
        hits.push(HitZone {
            left: x - PILL_GAP / 2.0,
            right: x + w + PILL_GAP / 2.0,
            hit: Hit::Snapshot(n),
        });
        x + w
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
        if frac > 0.0 {
            let color = if frac > 0.85 { c.warning } else { c.accent };
            self.canvas.arc((cx, cy), r, (-0.25, frac), METER_STROKE, color, 1.0);
        }
        x + METER_W
    }
}

/// `at_once`: everything where it goes, without its animation.
unsafe fn paint(h: HWND, at_once: bool) {
    let hk = h.0 as isize;
    SHARED.with(|s| {
        let s = s.borrow();
        let Some(sh) = s.as_ref() else { return };
        BARS.with(|b| {
            let mut b = b.borrow_mut();
            let Some(bar) = b.get_mut(&hk) else { return };
            let look = look(&sh.cfg);
            let size = (bar.rect.w, bar.rect.h);
            if bar.pane.as_mut().is_some_and(|p| p.fit(size, look).is_err()) {
                bar.lose_pane();
            }
            if bar.pane.is_none() {
                bar.pane = Pane::new(h, size, look)
                    .inspect_err(|e| tracing::warn!("bar: cannot draw it: {e}"))
                    .ok();
                // Bitmaps belong to the previous target; nothing drawn on this one yet.
                bar.icons.clear();
                bar.drawn = None;
            }
            let Some(pane) = &bar.pane else { return };
            let rt: ID2D1RenderTarget = pane.rt.clone().into();
            let (wdt, hgt) = (bar.rect.w as f32, bar.rect.h as f32);
            let pad = 12.0;
            // Animations: pills grow / shrink to their new width, the accordion unfolds.
            let ms = if sh.cfg.animate && !at_once && !crate::compositor::moving() {
                ANIM_MS
            } else {
                0.0
            };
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
            sync_fades(&mut bar.mins, &mut bar.titles, &bar.state, ms);
            let playing = crate::sys::media::state().is_some_and(|m| m.active);
            let here = bar.state.focused || !sh.cfg.media_follows_focus();
            bar.media.set(if playing && here { 1.0 } else { 0.0 }, ms);
            let section = sh.cfg.menus_section(bar.state.primary);
            let menus = bar.menus_on && section.is_some();
            bar.face.set(if menus { 1.0 } else { 0.0 }, ms);
            let face = bar.face.value(ms);
            let anim = Anim {
                pills: bar.pills.iter().map(|t| t.value(ms)).collect(),
                tray: bar.tray.value(ms),
                mins: bar
                    .mins
                    .iter()
                    .map(|m| (m.id, m.path.clone(), m.pinned, m.fade.value(ms)))
                    .collect(),
                titles: bar
                    .titles
                    .iter()
                    .map(|t| (t.title.clone(), t.exe.clone(), t.focused, t.fade.value(ms)))
                    .collect(),
                media: bar.media.value(ms),
            };
            let fading = bar
                .mins
                .iter()
                .map(|m| &m.fade)
                .chain(bar.titles.iter().map(|t| &t.fade));
            let waiting = sh.cfg.uses("wallpaper") && crate::sys::wallpaper::awaited().is_some();
            let moving = !bar.tray.done(ms) || !bar.media.done(ms) || !bar.face.done(ms) || waiting;
            if bar.pills.iter().chain(fading).any(|t| !t.done(ms)) || moving {
                SetTimer(Some(h), TIMER_ANIM, 15, None);
            } else {
                let _ = KillTimer(Some(h), TIMER_ANIM);
            }
            let build = |mods: &[String], align: f32| -> Vec<Item> {
                let mut v = Vec::new();
                for (i, m) in mods.iter().enumerate() {
                    let items = module_items(m, &bar.state, sh, &anim, align);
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
            let [l, c, r] = sh.cfg.modules(bar.state.primary);
            let [left, center, right] = [build(l, 0.0), build(c, 0.5), build(r, 1.0)];
            // Same content as on screen (most ticks: the clock shows minutes, the stats change
            // every other second): nothing to draw, the window keeps its picture.
            let sig = {
                let mut hs = std::collections::hash_map::DefaultHasher::new();
                (bar.rect.w, bar.rect.h).hash(&mut hs);
                for part in [&left, &center, &right] {
                    hash_items(&mut hs, part);
                    0xFFu8.hash(&mut hs);
                }
                (
                    face.to_bits(),
                    ICONS_LOADED.load(Ordering::Relaxed),
                    bar.open_menu,
                    &sh.cfg.menus.iter().map(|m| &m.title).collect::<Vec<_>>(),
                )
                    .hash(&mut hs);
                hs.finish()
            };
            if bar.drawn == Some(sig) {
                return;
            }
            bar.drawn = Some(sig);
            rt.BeginDraw();
            rt.Clear(Some(&color(0, 0.0)));
            // Left edge of a section `w` wide: left, centred, right.
            let place = |i: usize, w: f32| match i {
                0 => pad,
                1 => ((wdt - w) / 2.0).max(pad),
                _ => (wdt - pad - w).max(pad),
            };
            let mut hits = Vec::new();
            for (i, part) in [&left, &center, &right].into_iter().enumerate() {
                // The section with the menus rolls up: its modules leave by the top, the menus
                // come from the bottom; clicks go to the face it turns to.
                let turning = section == Some(i);
                let shift = if turning { (face * hgt).round() } else { 0.0 };
                if !turning || face < 1.0 {
                    rt.SetTransform(&translation(-shift));
                    let w = items_width(sh, part);
                    let x = place(i, w);
                    bar.sections[i] = (x, x + w);
                    let part_hits = draw_items(&rt, sh, part, x, hgt, &mut bar.icons, 1.0);
                    if !(turning && menus) {
                        hits.extend(part_hits);
                    }
                }
                if turning && face > 0.0 {
                    rt.SetTransform(&translation(hgt - shift));
                    let w = menus_width(sh);
                    let x = place(i, w);
                    let menu_hits = draw_menus(&rt, sh, x, hgt, bar.open_menu);
                    if menus {
                        bar.sections[i] = (x, x + w);
                        hits.extend(menu_hits);
                    }
                }
            }
            rt.SetTransform(&translation(0.0));
            bar.hits = hits;
            // The next wallpaper opens from its icon.
            let icon = bar.hits.iter().find(|z| z.hit == Hit::Module("wallpaper"));
            if let Some(z) = icon.filter(|_| bar.state.primary) {
                let middle = ((z.left + z.right) / 2.0) as i32;
                crate::ui::scene::come_from((bar.rect.x + middle, bar.rect.center().1));
            }
            let drawn = rt.EndDraw(None, None).is_ok();
            if !drawn || bar.pane.as_ref().is_some_and(|p| p.present().is_err()) {
                // Device lost (sleep, driver update): recreated and drawn again right away,
                // not at the next tick (the bar would stay blank until then).
                bar.lose_pane();
                let _ = InvalidateRect(Some(h), None, false);
            }
        });
    });
}

/// A vertical move by `dy`, for `SetTransform`.
fn translation(dy: f32) -> windows_numerics::Matrix3x2 {
    windows_numerics::Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: 0.0,
        M32: dy,
    }
}

/// Room around a menu's title (its highlight, its hit zone).
const MENU_PAD: f32 = 8.0;

/// Width of the menus' titles in a row, from the first's text to the last's.
fn menus_width(sh: &Shared) -> f32 {
    let titles = sh.cfg.menus.iter().enumerate();
    let w: f32 = titles.map(|(i, m)| text_width(sh, &m.title, i == 0)).sum();
    w + 2.0 * MENU_PAD * sh.cfg.menus.len().saturating_sub(1) as f32
}

/// The menus face: the menus' titles from `x`, the first in bold, the `open` one on a container;
/// returns their hit zones.
unsafe fn draw_menus(rt: &ID2D1RenderTarget, sh: &Shared, mut x: f32, h: f32, open: Option<usize>) -> Vec<HitZone> {
    let canvas = Canvas::new(rt.clone(), &sh.dw);
    let c = &sh.cfg;
    let mut hits = Vec::new();
    for (i, menu) in c.menus.iter().enumerate() {
        let bold = i == 0;
        let w = text_width(sh, &menu.title, bold);
        let (left, right) = (x - MENU_PAD, x + w + MENU_PAD);
        if open == Some(i) {
            let hh = (h - 6.0).min(WIN_ICON + 8.0);
            let top = ((h - hh) / 2.0).round();
            canvas.fill(
                gfx::rect(left, top, right, top + hh),
                GROUP_RADIUS,
                container_color(c.background),
                1.0,
            );
        }
        draw_text(&canvas, sh, &menu.title, bold, c.text, (x, h), 1.0);
        hits.push(HitZone {
            left,
            right,
            hit: Hit::Menu(i),
        });
        x = right + MENU_PAD;
    }
    hits
}

/// Modules with a hit zone: they react to clicks, or show a tooltip.
const CLICKABLE: [&str; 14] = [
    "layout",
    "title",
    "volume",
    "power",
    "network",
    "notifications",
    "tray",
    "cpu",
    "ram",
    "disks",
    "media",
    "user",
    "wallpaper",
    "share",
];
const TIMER_SOON: usize = 2;
/// Animation frames (~60 per second) while a pill or the accordion moves.
const TIMER_ANIM: usize = 3;
/// Folds the tray accordion back, a second after the mouse left it.
const TIMER_TRAY: usize = 4;
static TRAY_FOLDING: AtomicBool = AtomicBool::new(false);
/// Opens the media mini player, once the mouse has rested on its module.
const TIMER_MEDIA: usize = 5;
static MEDIA_PENDING: AtomicBool = AtomicBool::new(false);
/// Turns the bar back to its modules, a few seconds after the mouse left its menus face.
const TIMER_FACE: usize = 6;
/// Moves the bar while it slides in or out (see `slide`).
const TIMER_SLIDE: usize = 7;

thread_local! {
    /// The tray icon whose name is shown, or the statistics tooltip shown.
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
    label_under(h, tip, span);
}

/// Show the figures of statistics module `module` at screen span `span` under bar `h`.
fn stat_label(h: HWND, module: &str, span: (i32, i32)) {
    let tip = SHARED.with(|s| s.borrow().as_ref().and_then(|sh| stat_tip(module, &sh.stats)));
    text_label(h, tip, span);
}

/// Show `tip` under screen span `span` of bar `h`, unless already shown there.
fn text_label(h: HWND, tip: Option<String>, span: (i32, i32)) {
    // Keyed by its text: moving over the module refreshes the figures, or the window's title.
    let key = tip.clone().map(|t| format!("text:{span:?}:{t}"));
    if LABELLED.with(|l| l.replace(key.clone())) == key {
        return;
    }
    label_under(h, tip, span);
}

/// Why the wallpaper asked for did not come, under its module of bar `h` for a few seconds.
fn wallpaper_note(h: HWND) {
    thread_local! {
        static NOTED: Cell<bool> = const { Cell::new(false) };
    }
    let why = crate::sys::wallpaper::missed();
    if why.is_some() == NOTED.get() {
        return;
    }
    let at = BARS.with(|b| {
        let bars = b.borrow();
        let zone = bars
            .get(&(h.0 as isize))?
            .hits
            .iter()
            .find(|z| z.hit == Hit::Module("wallpaper"))?;
        Some((zone.left + zone.right) / 2.0)
    });
    if let Some((.., span)) = at.and_then(|x| hit_span(h, x)) {
        NOTED.set(why.is_some());
        text_label(h, why.map(str::to_string), span);
    }
}

/// Show `tip` centred under screen span `span` of bar `h` (hide the label without it).
fn label_under(h: HWND, tip: Option<String>, span: (i32, i32)) {
    let rect = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect));
    let cfg = SHARED.with(|s| s.borrow().as_ref().map(|sh| sh.cfg.clone()));
    let (Some(tip), Some(rect), Some(cfg)) = (tip, rect, cfg) else {
        return crate::ui::label::hide();
    };
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(h) }.max(96);
    let at = crate::ui::label::Anchor {
        x: (span.0 + span.1) / 2,
        y: rect.bottom() + (6 * dpi / 96) as i32,
        toward: wixen_core::geom::Direction::Down,
    };
    crate::ui::label::show(&tip, at, rect, &cfg, dpi);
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

/// Call `f` with the icon spanning screen x `span` of bar `h`.
fn with_icon(h: HWND, span: (i32, i32), f: impl FnOnce(&panel::Icon)) {
    let Some(bar_rect) = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect)) else {
        return;
    };
    let Some(cfg) = SHARED.with(|s| s.borrow().as_ref().map(|sh| sh.cfg.clone())) else {
        return;
    };
    f(&panel::Icon {
        on: h,
        bar_rect,
        bar: &cfg,
        // SAFETY: a plain query.
        dpi: unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(h) }.max(96),
        span,
    });
}

/// Panel `out` is out of bar `h` (None: nothing is): a single ground is behind both. The other bars
/// have their own. What changed since on the panel shows in the same image.
pub fn join(h: HWND, out: Option<Out>) {
    SHARED.with(|s| {
        BARS.with(|b| {
            // (Bars being changed: at the panel's next image.)
            let (Ok(s), Ok(mut b)) = (s.try_borrow(), b.try_borrow_mut()) else {
                return;
            };
            let Some(sh) = s.as_ref() else { return };
            for (k, x) in b.iter_mut() {
                let bar = HWND(*k as *mut _);
                if let Err(e) = x.join(bar, &sh.cfg, out.filter(|_| bar == h)) {
                    tracing::warn!("bar: cannot join its panel: {e}");
                    x.sheet = None;
                    let _ = x.pane.as_mut().map(|p| p.bare(false));
                }
            }
        })
    });
    let _ = pane::commit();
}

fn uses_module(name: &str) -> bool {
    SHARED.with(|s| s.borrow().as_ref().is_some_and(|sh| sh.cfg.uses(name)))
}

/// What the bar last read of the computer.
pub fn stats() -> Option<Stats> {
    SHARED.with(|s| s.borrow().as_ref().map(|sh| sh.stats.clone()))
}

/// Bring window `id` to the front, its workspace shown.
pub fn show_window(id: u64) {
    push(BarEvent::Show(id));
}

/// Show the `index`-th workspace (from 1) of `monitor`.
pub fn show_workspace(monitor: usize, index: usize) {
    push(BarEvent::Workspace {
        monitor,
        index: index as i32,
    });
}

/// Do `cmd` with window `id`, whichever has the focus: chosen in the windows panel, which stays open.
pub fn window_chosen(id: u64, cmd: menu::WindowCmd) {
    push(BarEvent::Window { id, cmd });
}

/// Open the windows panel out of `bar`, under what spans screen x `span` there.
pub fn open_windows(bar: isize, span: (i32, i32)) {
    with_icon(HWND(bar as *mut _), span, |icon| panel::show(Kind::Windows, icon));
}

/// Open a Windows settings / shell page (never elevated).
pub(crate) fn open_uri(uri: &str) {
    if let Err(e) = autostart::launch(&autostart::quoted(uri)) {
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

/// Windows' power settings.
pub(crate) const POWER_SETTINGS: &str = "ms-settings:powersleep";

/// The clicks on a module that open no panel ([`panel_of`]).
fn module_click(module: &str, msg: u32) {
    let right = msg == WM_RBUTTONUP;
    match module {
        "volume" if msg == WM_MBUTTONUP => {
            crate::sys::audio::toggle_mute();
            refresh_soon();
        }
        "notifications" if !right => toggle_panel(Panel::Notifications, "ms-actioncenter:"),
        // The chevron of the tray accordion (icons have their own hits).
        "tray" => {
            TRAY_OPEN.fetch_xor(true, Ordering::Relaxed);
            refresh_soon();
        }
        "notifications" => open_uri("ms-settings:notifications"),
        // Right click: the application playing comes to the front.
        "media" if right => crate::sys::media::show_app(),
        "media" => crate::sys::media::toggle(),
        "share" if msg == WM_LBUTTONUP => crate::sys::share::stop(),
        "user" if msg == WM_MBUTTONUP => crate::ui::launcher::items::Sys::Lock.run(),
        "wallpaper" if msg == WM_MBUTTONUP => crate::sys::wallpaper::command(WallpaperCmd::Favorite(None)),
        "wallpaper" => crate::sys::wallpaper::command(WallpaperCmd::Next),
        _ => {}
    }
}

/// The mode of the workspace shown on the monitor of bar `h`.
pub fn mode_on(h: HWND) -> Mode {
    BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.state.mode))
        .unwrap_or_default()
}

/// The menu of a module, drawn by Windows, under its span `span` of bar `h`.
fn module_menu(h: HWND, span: (i32, i32), source: &Source) {
    let Some(bottom) = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect.bottom())) else {
        return;
    };
    let mut choices = Vec::new();
    // SAFETY: a menu of our own, gone before returning; the foreground goes back as it was.
    let cmd = unsafe {
        let Ok(popup) = CreatePopupMenu() else { return };
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(h).max(96);
        let icon_size = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16) as u32;
        menu_entries(popup, source, 0, icon_size, &mut choices);
        let previous = GetForegroundWindow();
        win32::dark_menus(h);
        let _ = SetForegroundWindow(h);
        let cmd = TrackPopupMenu(
            popup,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
            span.0,
            bottom + 4 * dpi as i32 / 96,
            Some(0),
            h,
            None,
        );
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(popup);
        if !previous.is_invalid() {
            let _ = SetForegroundWindow(previous);
        }
        cmd.0 as usize
    };
    if let Some(action) = cmd.checked_sub(1).and_then(|k| choices.get(k).cloned()) {
        menu_chosen(h, action);
    }
}

/// The mouse is over the `media` module of bar `h`: its mini player opens if it stays a moment.
fn media_hover(h: HWND) {
    if !MEDIA_PENDING.swap(true, Ordering::Relaxed) {
        unsafe { SetTimer(Some(h), TIMER_MEDIA, 350, None) };
    }
}

/// The mini player's delay ran out: open it if the mouse is still over the module.
fn media_hovered(h: HWND) {
    MEDIA_PENDING.store(false, Ordering::Relaxed);
    let mut pt = windows::Win32::Foundation::POINT::default();
    // SAFETY: plain queries filling a local struct.
    let inside =
        unsafe { GetCursorPos(&mut pt).is_ok() && windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt).as_bool() };
    let height = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map_or(0, |x| x.rect.h));
    if !inside || pt.y < 0 || pt.y >= height {
        return;
    }
    if let Some((_, Hit::Module("media"), span)) = hit_span(h, pt.x as f32) {
        with_icon(h, span, |icon| panel::hover(Kind::Media, icon));
    }
}

/// Sample and repaint the bars, from any thread (what plays changed).
pub fn wake() {
    let Ok(hs) = APPBARS.lock() else { return };
    for h in hs.iter() {
        // SAFETY: posting to our own window; a destroyed one just drops it.
        unsafe {
            let _ = PostMessageW(Some(HWND(*h as *mut _)), WM_TIMER, WPARAM(TIMER_SOON), LPARAM(0));
        }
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
/// A fullscreen window is dragged (`on`) or dropped: the bars show meanwhile.
pub fn set_held(on: bool) {
    if HELD.swap(on, Ordering::Relaxed) == on {
        return;
    }
    // At once, not posted: the drop's animation, which follows, must not draw a bar about to
    // slide out (see `steady`). The bars live on this thread.
    let bars: Vec<isize> = APPBARS.lock().unwrap().clone();
    for h in bars {
        update_hidden(HWND(h as *mut _));
    }
}

/// Bar `h` stands at its place: neither sliding nor hidden (true for a window that is not a
/// bar of this thread).
pub fn steady(h: HWND) -> bool {
    BARS.with(|b| {
        b.borrow()
            .get(&(h.0 as isize))
            .is_none_or(|x| !x.hidden && x.shown.to == 1.0 && x.shown.done(ANIM_MS))
    })
}

/// The animation draws the bars on their way to their new place: they stay under its overlays.
static DRAWN: AtomicBool = AtomicBool::new(false);

pub fn set_drawn(on: bool) {
    let was = DRAWN.swap(on, Ordering::Relaxed);
    if on && !was {
        // (Drawn with their own ground, not the one shared with a panel.)
        panel::close_now();
    } else if was && !on {
        raise();
    }
}

pub fn drawn() -> bool {
    DRAWN.load(Ordering::Relaxed)
}

/// What the animation overlays go right below: the launcher and the bars, first put back above
/// everything, so that an overlay never covers them, not even for a frame. (Always on top, or they
/// would not be.) Windows' taskbar, under them, when it shows, or their ground shared with a panel.
pub fn overlays_after() -> HWND {
    // (The first one raised is the lowest.)
    let launcher = crate::ui::launcher::raise();
    raise();
    let first = APPBARS.lock().unwrap().first().map(|h| HWND(*h as *mut _));
    let under = crate::sys::taskbar::shown().or(launcher).or(joint::shown()).or(first);
    // (The bars drawn in the overlays stay under them.)
    under.filter(|_| !drawn()).or(launcher).unwrap_or(HWND_TOPMOST)
}

/// Draw the bars now, as they will be, before an animation: `icon_center` knows the icons just added,
/// and nothing is left to draw on the way.
pub fn draw_now() {
    let shown = |b: &RefCell<HashMap<isize, Bar>>| -> Vec<isize> {
        b.borrow().iter().filter(|(_, x)| !x.hidden).map(|(h, _)| *h).collect()
    };
    for h in BARS.with(shown) {
        // SAFETY: draws our own window.
        unsafe { paint(HWND(h as *mut _), true) };
    }
}

/// The middle (screen) of the icon of minimized window `id`, as last drawn on a bar that shows.
pub fn icon_center(id: u64) -> Option<(i32, i32)> {
    BARS.with(|b| {
        b.borrow().values().filter(|x| !x.hidden).find_map(|x| {
            let zone = x.hits.iter().find(|z| z.hit == Hit::Window(id))?;
            let middle = ((zone.left + zone.right) / 2.0) as i32;
            Some((x.rect.x + middle, x.rect.center().1))
        })
    })
}

/// `w` is a bar.
pub fn is_bar(w: Win) -> bool {
    APPBARS.lock().unwrap().contains(&w.0)
}

/// Draw the bars of `moved` (windows just put at these places) at their new size now, not a few
/// frames later.
pub fn paint_moved(moved: &[(Win, Rect)]) {
    for (w, _) in moved.iter().filter(|(w, _)| is_bar(*w)) {
        // SAFETY: repaints our own window.
        unsafe {
            let _ = InvalidateRect(Some(w.hwnd()), None, false);
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(w.hwnd());
        }
    }
}

pub fn raise() {
    if drawn() {
        return;
    }
    let bars: Vec<HWND> = APPBARS.lock().unwrap().iter().map(|h| HWND(*h as *mut _)).collect();
    // SAFETY: plain window call on our own window; a hidden one stays hidden.
    let put = |h, after| unsafe {
        let _ = SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    };
    let after = crate::sys::win::panels_after();
    for h in &bars {
        put(*h, after);
    }
    // (The first one raised is the lowest.)
    if let (Some(ground), Some(lowest)) = (joint::shown(), bars.first()) {
        put(ground, *lowest);
    }
    panel::raise();
}

/// The bar's margin (top, sides) of the current config (from `general:gaps`).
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
    let after = crate::sys::win::panels_after();
    let _ = SetWindowPos(h, Some(after), got.x, got.y, got.w, got.h, SWP_NOACTIVATE);
    set_corners(h);
    got
}

/// A bar has a new place the shell does not know yet.
pub fn to_tell() -> bool {
    BARS.with(|b| b.borrow().values().any(|x| x.to_tell))
}

/// The shell is about to move the appbars around its taskbar: answer it once the animation is over.
pub fn tell_later() {
    BARS.with(|b| b.borrow_mut().values_mut().for_each(|x| x.to_tell = true));
}

/// Keep the space of the bars at their new place (see `App::tell_shell`).
pub fn tell_shell() {
    let due: Vec<(isize, Rect)> = BARS.with(|b| {
        let mut b = b.borrow_mut();
        let due = b.iter_mut().filter(|(_, x)| x.to_tell && !x.to_move);
        due.map(|(h, x)| {
            x.to_tell = false;
            (*h, x.rect)
        })
        .collect()
    });
    for (h, r) in due {
        // SAFETY: shell and window calls about our own window.
        let got = unsafe { set_appbar_pos(HWND(h as *mut _), r) };
        set_rect(h, got);
        tracing::info!("bar: now at {got:?}");
    }
}

/// Bar `h` is at `r`, or on its way there.
fn set_rect(h: isize, r: Rect) {
    BARS.with(|b| {
        if let Some(x) = b.borrow_mut().get_mut(&h) {
            x.rect = Rect::new(r.x, r.y, r.w.max(1), r.h.max(1));
        }
    });
}

/// Rounded when it floats, square against the screen's edges.
fn set_corners(h: HWND) {
    crate::ui::pane::style_window(h, margin() != (0, 0));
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
                Some((_, Hit::Module(m @ ("cpu" | "ram" | "disks")), span)) => stat_label(h, m, span),
                Some((_, Hit::Module("power"), span)) => text_label(h, power_tip(), span),
                Some((_, Hit::Module("layout"), span)) => {
                    let tip = BARS.with(|b| {
                        let b = b.borrow();
                        let st = &b.get(&(h.0 as isize))?.state;
                        Some((crate::i18n::tr().layout_tip)(st.mode, st.put_away))
                    });
                    text_label(h, tip, span)
                }
                Some((_, Hit::Module("media"), _)) => {
                    tray_label(h, None);
                    media_hover(h);
                }
                Some((_, Hit::Snapshot(n), span)) => text_label(h, Some((crate::i18n::tr().snapshot_tip)(n)), span),
                Some((_, Hit::Module("share"), span)) => {
                    let tip = crate::sys::share::status().map(|(name, _)| (crate::i18n::tr().share_stop)(&name));
                    text_label(h, tip, span)
                }
                Some((_, Hit::Module("wallpaper"), span)) => {
                    let tip = crate::sys::wallpaper::shown().map(|(p, paused)| match paused {
                        true => format!("{}\n{}", p.caption(), crate::i18n::tr().wallpaper_paused),
                        false => p.caption(),
                    });
                    text_label(h, crate::sys::wallpaper::missed().map(str::to_string).or(tip), span)
                }
                Some((_, Hit::Window(id), span)) => {
                    let title = crate::sys::win::Win::from_id(id).title();
                    text_label(h, Some(title).filter(|t| !t.trim().is_empty()), span)
                }
                Some((_, Hit::Menu(i), _)) => {
                    tray_label(h, None);
                    if panel::other_menu(h, i) {
                        show_menu(h, i);
                    }
                }
                _ => tray_label(h, None),
            }
            let menus = menus_on(h);
            if menus {
                let _ = KillTimer(Some(h), TIMER_FACE);
            }
            // To fold the accordion, hide a label, or turn back to the modules when the mouse
            // leaves the bar.
            if TRAY_OPEN.load(Ordering::Relaxed) || LABELLED.with(|l| l.borrow().is_some()) || menus {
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
            if menus_on(h) {
                SetTimer(Some(h), TIMER_FACE, 3000, None);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            PRESSED.set(h.0 as isize);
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
    paint(h, false);
    let dt = t0.elapsed();
    if dt > std::time::Duration::from_millis(4) {
        tracing::debug!("bar: slow paint {:.1} ms", dt.as_secs_f32() * 1000.0);
    }
    let _ = EndPaint(h, &ps);
}

/// `WM_TIMER`: an animation frame, or a tick (sample the stats and the volume, then redraw).
unsafe fn on_timer(h: HWND, timer: usize) {
    if timer == TIMER_SLIDE {
        slide(h, true);
        return;
    }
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
    if timer == TIMER_MEDIA {
        let _ = KillTimer(Some(h), TIMER_MEDIA);
        media_hovered(h);
        return;
    }
    if timer == TIMER_FACE {
        // Not while a menu is open or the mouse is back over the bar: the timer goes on.
        let mut pt = windows::Win32::Foundation::POINT::default();
        let over = GetCursorPos(&mut pt).is_ok()
            && BARS.with(|b| {
                b.borrow().get(&(h.0 as isize)).is_some_and(|x| {
                    x.open_menu.is_some()
                        || (pt.x >= x.rect.x && pt.x < x.rect.right() && pt.y >= x.rect.y && pt.y < x.rect.bottom())
                })
            });
        if !over {
            show_menus(h, false);
        }
        return;
    }
    // (At the next one: this takes 5 ms, up to 40 at times, and drawing what changed as much.)
    if crate::compositor::moving() {
        return;
    }
    if timer == TIMER_SOON {
        let _ = KillTimer(Some(h), TIMER_SOON);
    }
    wallpaper_note(h);
    // The window playing, found by the media thread (which woke the bars).
    if let Some(id) = crate::sys::media::take_shown() {
        push(BarEvent::Show(id));
    }
    let tb = taskbar_now();
    let seen = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.taskbar));
    if tb != 0 && seen.is_some_and(|s| s != tb) {
        on_taskbar_created(h, tb);
    }
    let wants_volume = uses_module("volume");
    let wants_power = uses_module("power");
    if uses_module("tray") || uses_module("minimized") {
        crate::sys::systray::keep_in_front();
    }
    SHARED.with(|s| {
        if let Some(sh) = s.borrow_mut().as_mut() {
            if sh.last_sample.is_none_or(|t| t.elapsed().as_millis() >= 1900) {
                sh.stats.sample();
                if wants_power {
                    crate::sys::power::sample();
                }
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

thread_local! {
    /// The bar the left button was pressed on: a release alone (of something dragged there from
    /// elsewhere) does not open the dashboard.
    static PRESSED: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

/// A left click there opens the dashboard, in its section: next to the modules, or on those that only
/// show something. Not on those with a panel of their own, whichever button opens it.
fn free_for_dashboard(hit: Option<&Hit>) -> bool {
    matches!(hit, None | Some(Hit::Module("cpu" | "ram" | "disks")))
}

/// A right click there turns the section to its menus, or back: where it does nothing else, and not
/// on a module with a panel of its own.
fn free_for_menus(hit: Option<&Hit>) -> bool {
    !matches!(
        hit,
        Some(
            Hit::Tray(_)
                | Hit::Snapshot(_)
                | Hit::Module(
                    "volume"
                        | "network"
                        | "power"
                        | "user"
                        | "notifications"
                        | "tray"
                        | "media"
                        | "wallpaper"
                        | "title"
                        | "layout"
                )
        )
    )
}

/// The panel a click (`msg`) on `hit` opens, or closes. `joined`: the menus are panels too (Windows
/// draws them otherwise).
fn panel_of(hit: &Hit, msg: u32, joined: bool) -> Option<Kind> {
    match (hit, msg) {
        (Hit::Module("network"), WM_RBUTTONUP) => Some(Kind::Network),
        (Hit::Module("volume"), WM_RBUTTONUP) => Some(Kind::Volume),
        (Hit::Module("power"), WM_RBUTTONUP) => Some(Kind::Power),
        (Hit::Module("user"), WM_LBUTTONUP) => Some(Kind::User),
        (Hit::Module("title"), WM_LBUTTONUP) => Some(Kind::Windows),
        (Hit::Module("wallpaper"), WM_RBUTTONUP) if joined => Some(Kind::Wallpaper),
        (Hit::Module("layout"), WM_LBUTTONUP) if joined => Some(Kind::Layout),
        (Hit::Menu(i), WM_LBUTTONUP) if joined => Some(Kind::Menu(*i)),
        _ => None,
    }
}

/// How wide a section is at least for the mouse: it may hold nothing but modules that show nothing.
const SECTION_MIN: f32 = 80.0;

/// `x` is on section `i` of a bar, by what its sections span: from its first module to its last, and a
/// little around them, but not over another section.
fn on_section(sections: &[(f32, f32); 3], i: usize, x: f32) -> bool {
    let within = |(x0, x1): (f32, f32), room: f32| (x0 - room..=x1 + room).contains(&x);
    let (x0, x1) = sections[i];
    let room = MENU_PAD.max((SECTION_MIN - (x1 - x0)) / 2.0);
    let others = || (0..3).any(|j| j != i && within(sections[j], 0.0));
    within(sections[i], 0.0) || within(sections[i], room) && !others()
}

/// The part of the screen (x0, x1) that `section` of bar `h` spans, if `x` is on it. None too where the
/// bar has no such section.
fn section_under(h: HWND, x: f32, section: fn(&BarConfig, bool) -> Option<usize>) -> Option<(i32, i32)> {
    let (rect, primary, sections) = BARS.with(|b| {
        let b = b.borrow();
        let bar = b.get(&(h.0 as isize))?;
        Some((bar.rect, bar.state.primary, bar.sections))
    })?;
    let i = SHARED.with(|s| section(&s.borrow().as_ref()?.cfg, primary))?;
    let (x0, x1) = sections[i];
    on_section(&sections, i, x).then_some((rect.x + x0 as i32, rect.x + x1 as i32))
}

/// `WM_xBUTTONUP` (`msg`): act on what the click lands on.
fn on_button_up(h: HWND, msg: u32, lp: LPARAM) {
    let pressed = msg == WM_LBUTTONUP && PRESSED.take() == h.0 as isize;
    let x = (lp.0 & 0xFFFF) as i16 as f32;
    let hit = hit_span(h, x);
    let joined = SHARED.with(|s| s.borrow().as_ref().is_some_and(|sh| sh.cfg.joined_panels));
    if let Some((monitor, on, span)) = &hit {
        if let Some(kind) = panel_of(on, msg, joined) {
            if kind == Kind::Windows && panel::windows_monitor() != Some(*monitor) {
                // It opens once the app has told which ones are open: `open_windows`. (In place of
                // another monitor's too.)
                return push(BarEvent::Windows {
                    monitor: *monitor,
                    bar: h.0 as isize,
                    span: *span,
                });
            }
            return with_icon(h, *span, |icon| panel::toggle(kind, icon));
        }
    }
    // A left click on the section with the `dashboard` module opens the dashboard, or closes it. (A panel
    // opened by a click is only closed; the mini player opens by itself.)
    let on = hit.as_ref().map(|(_, hit, _)| hit);
    let takes_over = matches!(panel::open_kind(), None | Some(Kind::Media | Kind::Dashboard));
    if msg == WM_LBUTTONUP && pressed && takes_over && free_for_dashboard(on) {
        if let Some(span) = section_under(h, x, BarConfig::dashboard_section) {
            return with_icon(h, span, |icon| panel::toggle(Kind::Dashboard, icon));
        }
    }
    // A click elsewhere on the bar closes an open panel.
    if !matches!(&hit, Some((_, Hit::Module("media"), _))) {
        panel::hide();
    }
    // A right click on the section with the `menus` module turns it to the menus, or back.
    if msg == WM_RBUTTONUP && free_for_menus(on) && section_under(h, x, BarConfig::menus_section).is_some() {
        return show_menus(h, !menus_on(h));
    }
    match hit {
        Some((monitor, Hit::Workspace(index), _)) if msg == WM_LBUTTONUP => {
            push(BarEvent::Workspace { monitor, index })
        }
        Some((_, Hit::Module("layout"), span)) if msg == WM_LBUTTONUP => {
            module_menu(h, span, &Source::Layout(mode_on(h)))
        }
        Some((monitor, Hit::Snapshot(n), _)) if msg != WM_MBUTTONUP => push(BarEvent::Snapshot {
            monitor,
            n,
            forget: msg == WM_RBUTTONUP,
        }),
        Some((_, Hit::Window(id), _)) if msg == WM_LBUTTONUP => push(BarEvent::Restore(id)),
        Some((_, Hit::Window(id), _)) if msg == WM_MBUTTONUP => push(BarEvent::Close(id)),
        Some((_, Hit::Module("wallpaper"), span)) if msg == WM_RBUTTONUP => module_menu(h, span, &Source::Wallpaper),
        Some((_, Hit::Module(m), _)) => module_click(m, msg),
        Some((_, Hit::Tray(key), span)) => tray_click(h, msg, &key, span),
        // The release of the press on the open menu's title that closed it.
        Some((_, Hit::Menu(i), _))
            if msg == WM_LBUTTONUP
                && MENU_CLOSED
                    .take()
                    .is_some_and(|(j, t)| j == i && t.elapsed().as_millis() < 500) => {}
        Some((_, Hit::Menu(i), span)) if msg == WM_LBUTTONUP => open_menu(h, i, span),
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

/// `WM_MOUSEWHEEL`: the volume over the volume module, the brightness over the power one, the track
/// over the media one, the workspaces anywhere else.
unsafe fn on_wheel(h: HWND, wp: WPARAM, lp: LPARAM) {
    let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
    let notches = delta as f32 / WHEEL_DELTA as f32;
    // Wheel coordinates are on the screen.
    let mut pt = windows::Win32::Foundation::POINT {
        x: (lp.0 & 0xFFFF) as i16 as i32,
        y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32,
    };
    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt);
    match hit_at(h, pt.x as f32) {
        Some((_, Hit::Module("volume"))) => {
            crate::sys::audio::wheel(notches, None);
            refresh_soon();
        }
        Some((_, Hit::Module("power"))) => {
            crate::sys::power::step_brightness(notches);
            // In place of the battery's tooltip, until the mouse moves.
            let tip = crate::sys::power::brightness().map(crate::i18n::tr().brightness_tip);
            if let (Some(tip), Some((_, _, span))) = (tip, hit_span(h, pt.x as f32)) {
                text_label(h, Some(tip), span);
            }
        }
        // One track per notch, not one per event of a touchpad's burst.
        Some((_, Hit::Module("media"))) if crate::sys::input::wheel_burst(GetMessageTime() as u32) => {}
        Some((_, Hit::Module("media"))) if delta > 0 => crate::sys::media::previous(),
        Some((_, Hit::Module("media"))) => crate::sys::media::next(),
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

/// Bar `h` shows its menus face.
fn menus_on(h: HWND) -> bool {
    BARS.with(|b| b.borrow().get(&(h.0 as isize)).is_some_and(|x| x.menus_on))
}

/// Turn bar `h` to its menus face, or back to its modules.
fn show_menus(h: HWND, on: bool) {
    BARS.with(|b| {
        if let Some(bar) = b.borrow_mut().get_mut(&(h.0 as isize)) {
            bar.menus_on = on;
        }
    });
    // SAFETY: plain calls on our own window.
    unsafe {
        let _ = KillTimer(Some(h), TIMER_FACE);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

/// The title of bar `h` whose menu is open: highlighted, and no other.
pub fn set_open_menu(h: HWND, open: Option<usize>) {
    BARS.with(|b| {
        // (Bars being changed: they are drawn afterwards.)
        let Ok(mut b) = b.try_borrow_mut() else { return };
        for (k, bar) in b.iter_mut() {
            let open = open.filter(|_| *k == h.0 as isize);
            if std::mem::replace(&mut bar.open_menu, open) != open {
                // SAFETY: a plain call on our own window.
                let _ = unsafe { InvalidateRect(Some(HWND(*k as *mut _)), None, false) };
            }
        }
    });
}

/// Open menu `i` of the menus face of bar `h` in a panel, in place of the one open there.
pub fn show_menu(h: HWND, i: usize) {
    let span = BARS.with(|b| {
        let b = b.borrow();
        let bar = b.get(&(h.0 as isize))?;
        let zone = bar.hits.iter().find(|z| z.hit == Hit::Menu(i))?;
        Some((bar.rect.x + zone.left as i32, bar.rect.x + zone.right as i32))
    });
    if let Some(span) = span {
        with_icon(h, span, |icon| panel::show(Kind::Menu(i), icon));
    }
}

thread_local! {
    /// While a menu of the menus face is open: (bar, its menu), for `menu_hook`.
    static MENU_OPEN: std::cell::Cell<Option<(isize, usize)>> = const { std::cell::Cell::new(None) };
    /// The menu to open next, its title hovered while another was open: (menu, screen span).
    static MENU_NEXT: std::cell::Cell<Option<(usize, (i32, i32))>> = const { std::cell::Cell::new(None) };
    /// A menu closed with the mouse on its own title, and when: the release of that press (Windows
    /// passes it on to the bar) must not open it again.
    static MENU_CLOSED: std::cell::Cell<Option<(usize, Instant)>> = const { std::cell::Cell::new(None) };
}

/// Messages of an open menu's modal loop: the mouse over another title of the bar closes the
/// menu, to open that one (as a menu bar does).
unsafe extern "system" fn menu_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: for MSGF_MENU, `lp` is the message being processed.
    let msg = (code == MSGF_MENU as i32).then(|| *(lp.0 as *const MSG));
    let mouse = msg.filter(|m| m.message == WM_MOUSEMOVE);
    if let (Some(msg), Some((bar, open))) = (mouse, MENU_OPEN.get()) {
        let h = HWND(bar as *mut _);
        let mut pt = msg.pt;
        let height = BARS.with(|b| b.borrow().get(&bar).map_or(0, |x| x.rect.h));
        let inside = windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt).as_bool() && pt.y >= 0 && pt.y < height;
        match hit_span(h, pt.x as f32).filter(|_| inside) {
            Some((_, Hit::Menu(i), span)) if i != open && MENU_NEXT.get().is_none() => {
                MENU_NEXT.set(Some((i, span)));
                let _ = EndMenu();
            }
            _ => {}
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

thread_local! {
    /// Menu items' icons, by icon, action, light / dark mode and size (None: none found).
    // shortcut: kept for the process's life (a few dozen); a program installed later needs a restart.
    static ITEM_ICONS: RefCell<HashMap<(String, u32), Option<isize>>> = RefCell::new(HashMap::new());
}

/// A `size` square top-down 32-bit DIB, and its pixels (premultiplied BGRA, as menus blend them).
unsafe fn menu_dib(size: u32) -> Option<(windows::Win32::Graphics::Gdi::HBITMAP, *mut u8)> {
    use windows::Win32::Graphics::Gdi::{CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
    let bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    Some((bmp, bits as *mut u8))
}

/// Glyph `c` of the icon font in `rgb`, centred in a `size` square bitmap.
unsafe fn glyph_bitmap(c: char, size: u32, rgb: u32) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
    use windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_PROPERTIES;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GdiFlush, SelectObject};
    let (d2d, dw) = SHARED.with(|s| s.borrow().as_ref().map(|sh| (sh.d2d.clone(), sh.dw.clone())))?;
    let format = gfx::text_format(&dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, size as f32, false)?;
    let (bmp, _) = menu_dib(size)?;
    let dc = CreateCompatibleDC(None);
    let old = SelectObject(dc, bmp.into());
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        // In pixels, whatever the screen's scale.
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    let side = size as i32;
    let drawn = d2d.CreateDCRenderTarget(&props).ok().is_some_and(|rt| {
        if rt
            .BindDC(
                dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: side,
                    bottom: side,
                },
            )
            .is_err()
        {
            return false;
        }
        rt.BeginDraw();
        rt.Clear(Some(&color(0, 0.0)));
        let canvas = Canvas::new(rt.clone().into(), &dw);
        if let Some((layout, m)) = canvas.layout(&c.to_string(), &format, size as f32 * 2.0) {
            let at = ((size as f32 - m.width) / 2.0, (size as f32 - m.height) / 2.0);
            canvas.draw_text(&layout, at, rgb, 1.0);
        }
        rt.EndDraw(None, None).is_ok()
    });
    let _ = GdiFlush();
    SelectObject(dc, old);
    let _ = DeleteDC(dc);
    if !drawn {
        let _ = DeleteObject(bmp.into());
    }
    drawn.then_some(bmp)
}

/// The icon of `item` as a 32-bit bitmap for its menu, `size` pixels square (a glyph in the menus'
/// text colour).
fn item_icon(item: &menu::Item, size: u32) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    use wixen_core::config::MenuIcon;
    // The menus follow the apps' light / dark mode (see `dark_menus`).
    let dark = crate::sys::win32::get_dword(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("AppsUseLightTheme"),
    ) == Some(0);
    let action = match &item.then {
        Then::Run(action) => Some(action),
        Then::Open(_) | Then::Window(..) => None,
    };
    let key = (format!("{:?} {action:?} {dark}", item.icon), size);
    if let Some(hit) = ITEM_ICONS.with(|c| c.borrow().get(&key).copied()) {
        return hit.map(|b| windows::Win32::Graphics::Gdi::HBITMAP(b as *mut _));
    }
    let bmp = match item.picture() {
        // SAFETY: a bitmap of our own, kept with the others.
        Some(MenuIcon::Glyph(c)) => unsafe { glyph_bitmap(c, size, if dark { 0xFFFFFF } else { 0x000000 }) },
        Some(MenuIcon::File(f)) => crate::ui::launcher::icon(&f, size).and_then(|ic| icon_dib(ic.size, &ic.bgra)),
        None => None,
    };
    ITEM_ICONS.with(|c| c.borrow_mut().insert(key, bmp.map(|b| b.0 as isize)));
    bmp
}

/// A shell icon as a bitmap for a menu.
fn icon_dib(size: u32, bgra: &[u8]) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
    // SAFETY: the DIB has `size` × `size` × 4 bytes; no more is copied.
    unsafe {
        let (bmp, bits) = menu_dib(size)?;
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits, bgra.len().min((size * size * 4) as usize));
        Some(bmp)
    }
}

/// `s` with its `%VARIABLES%` expanded.
pub(crate) fn expand_env(s: &str) -> String {
    let src = wide(s);
    let mut buf = [0u16; 1024];
    // SAFETY: plain call filling a local buffer.
    let n =
        unsafe { windows::Win32::System::Environment::ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), Some(&mut buf)) }
            as usize;
    match n {
        // Its length counts the final null.
        1..=1024 => String::from_utf16_lossy(&buf[..n - 1]),
        _ => s.to_string(),
    }
}

/// The menu whose title of bar `h` is under the mouse.
fn title_under_cursor(h: HWND) -> Option<usize> {
    let mut pt = windows::Win32::Foundation::POINT::default();
    let height = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map_or(0, |x| x.rect.h));
    // SAFETY: plain queries filling a local struct.
    let inside =
        unsafe { GetCursorPos(&mut pt).is_ok() && windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt).as_bool() };
    match hit_at(h, pt.x as f32) {
        Some((_, Hit::Menu(i))) if inside && pt.y >= 0 && pt.y < height => Some(i),
        _ => None,
    }
}

/// Open menu `i` of the menus face of bar `h`, drawn by Windows, under its title, at screen span
/// `span`; hovering another title meanwhile opens that one instead.
fn open_menu(h: HWND, i: usize, span: (i32, i32)) {
    let Some(bottom) = BARS.with(|b| b.borrow().get(&(h.0 as isize)).map(|x| x.rect.bottom())) else {
        return;
    };
    // The menu closes on a click elsewhere only if its window is in the foreground: give the
    // foreground back afterwards, before the action (it acts on the focused window).
    // SAFETY: plain window queries.
    let previous = unsafe { GetForegroundWindow() };
    let mut next = Some((i, span));
    let mut chosen = None;
    // The actions that can be chosen, the command of each its index + 1.
    let mut choices = Vec::new();
    while let Some((i, span)) = next.take() {
        let Some(menu) = SHARED.with(|s| s.borrow().as_ref().and_then(|sh| sh.cfg.menus.get(i).cloned())) else {
            break;
        };
        // SAFETY: a menu and a hook of our own, both gone before the next round; the bars are
        // not borrowed during the menu's modal loop (which paints them).
        let cmd = unsafe {
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(h).max(96);
            let icon_size = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16) as u32;
            let Ok(popup) = CreatePopupMenu() else { break };
            choices.clear();
            menu_entries(popup, &Source::Menu(menu.items), 0, icon_size, &mut choices);
            set_open_menu(h, Some(i));
            // (Before the menu's modal loop.)
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(h);
            win32::dark_menus(h);
            let _ = SetForegroundWindow(h);
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(h).max(96) as i32;
            MENU_OPEN.set(Some((h.0 as isize, i)));
            let thread = windows::Win32::System::Threading::GetCurrentThreadId();
            let hook = SetWindowsHookExW(WH_MSGFILTER, Some(menu_hook), None, thread).ok();
            let cmd = TrackPopupMenu(
                popup,
                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                span.0,
                bottom + 4 * dpi / 96,
                Some(0),
                h,
                None,
            );
            if let Some(hook) = hook {
                let _ = UnhookWindowsHookEx(hook);
            }
            MENU_OPEN.set(None);
            let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(popup);
            cmd.0 as usize
        };
        next = MENU_NEXT.take();
        chosen = cmd.checked_sub(1).and_then(|k| choices.get(k).cloned());
        if next.is_none() && chosen.is_none() && title_under_cursor(h) == Some(i) {
            MENU_CLOSED.set(Some((i, Instant::now())));
        }
    }
    if !previous.is_invalid() {
        // SAFETY: plain window call.
        let _ = unsafe { SetForegroundWindow(previous) };
    }
    set_open_menu(h, None);
    if let Some(action) = chosen {
        menu_chosen(h, action);
    }
}

/// `action` was chosen in a menu of bar `h`: it goes to the window manager, and the bar shows its
/// modules again.
pub fn menu_chosen(h: HWND, action: wixen_core::actions::Action) {
    if let wixen_core::actions::Action::Wallpaper(c) = action {
        crate::sys::wallpaper::command(c);
    } else if let Some(monitor) = bar_monitor(h) {
        push(BarEvent::Menu { monitor, action });
    }
    show_menus(h, false);
}

/// Append `text` to `popup` (`id`: its command, or the submenu of an `MF_POPUP`), with `icon`.
unsafe fn menu_append(
    popup: HMENU,
    flags: MENU_ITEM_FLAGS,
    id: usize,
    text: &str,
    icon: Option<windows::Win32::Graphics::Gdi::HBITMAP>,
) {
    let text = wide(text);
    let _ = AppendMenuW(popup, flags, id, PCWSTR(text.as_ptr()));
    if let Some(bmp) = icon {
        let info = MENUITEMINFOW {
            cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_BITMAP,
            hbmpItem: bmp,
            ..Default::default()
        };
        // By position: a submenu has no command.
        let last = GetMenuItemCount(Some(popup)) - 1;
        let _ = SetMenuItemInfoW(popup, last as u32, true, &info);
    }
}

/// Fill `popup` with the lines of `source` (a folder `depth` deep in the one of the configuration),
/// `choices` getting the actions that can be chosen (the command of each its index + 1).
unsafe fn menu_entries(
    popup: HMENU,
    source: &Source,
    depth: usize,
    icon_size: u32,
    choices: &mut Vec<wixen_core::actions::Action>,
) {
    // All of it is read before the menu shows: a large tree would hold the bar.
    const MAX_DEPTH: usize = 4;
    for entry in source.entries() {
        let item = match entry {
            Entry::Separator => {
                let _ = AppendMenuW(popup, MF_SEPARATOR, 0, None);
                continue;
            }
            Entry::Note(text) => {
                menu_append(popup, MF_STRING | MF_GRAYED, 0, text, None);
                continue;
            }
            Entry::Item(item) => item,
        };
        let icon = item_icon(&item, icon_size);
        let action = match item.then {
            Then::Run(action) => action,
            Then::Open(Source::Folder(path, _)) if depth >= MAX_DEPTH => menu::open_file(&path),
            Then::Open(source) => {
                let depth = depth + matches!(source, Source::Folder(..)) as usize;
                let Ok(sub) = CreatePopupMenu() else { continue };
                menu_entries(sub, &source, depth, icon_size, choices);
                menu_append(popup, MF_POPUP, sub.0 as usize, &item.label, icon);
                continue;
            }
            // (In the windows panel only, which Windows never draws.)
            Then::Window(..) => continue,
        };
        // After a tab: right-aligned, as Windows shows the shortcuts in its menus.
        let text = match item.keys.as_str() {
            "" => item.label,
            keys => format!("{}\t{keys}", item.label),
        };
        choices.push(action);
        menu_append(popup, MF_STRING, choices.len(), &text, icon);
    }
    menu_style(popup);
}

/// The icons in the check marks' column, not in one of their own.
unsafe fn menu_style(popup: HMENU) {
    let style = MENUINFO {
        cbSize: std::mem::size_of::<MENUINFO>() as u32,
        fMask: MIM_STYLE,
        dwStyle: MNS_CHECKORBMP,
        ..Default::default()
    };
    let _ = SetMenuInfo(popup, &style);
}

/// `WM_APPBAR`: a notification of the shell about the appbars.
unsafe fn on_appbar(h: HWND, wp: WPARAM, lp: LPARAM) {
    match wp.0 as u32 {
        ABN_POSCHANGED => {
            // (Not on its way to a new place: the shell is told of it afterwards.)
            let r = BARS.with(|b| {
                let b = b.borrow();
                b.get(&(h.0 as isize)).filter(|x| !x.to_tell).map(|x| x.rect)
            });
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
/// the shell reports (game, video). Either alone must not show it back. It slides up out of
/// the screen and back down, as the dock does from the bottom.
fn update_hidden(h: HWND) {
    let changed = BARS.with(|b| {
        b.borrow_mut().get_mut(&(h.0 as isize)).and_then(|x| {
            let hidden = (x.state.fullscreen || x.app_fullscreen) && !HELD.load(Ordering::Relaxed);
            let c = x.hidden != hidden;
            x.hidden = hidden;
            if c {
                x.shown.set(if hidden { 0.0 } else { 1.0 }, ANIM_MS);
            }
            c.then_some(hidden)
        })
    });
    if let Some(hidden) = changed {
        if hidden {
            panel::leave(h);
        }
        // SAFETY: plain window calls on our own window.
        unsafe {
            if !hidden {
                // Above the screen first, then uncloaked: it comes down from there.
                slide(h, false);
                win32::dwm_set(h, windows::Win32::Graphics::Dwm::DWMWA_CLOAK, &0u32);
            }
            SetTimer(Some(h), TIMER_SLIDE, 10, None);
        }
    }
}

/// Move bar `h` to where its slide is now, `shown` 0 putting it whole above the monitor's top
/// (its margin too). Once done, the timer stops and a bar slid out is cloaked: not hidden, it
/// keeps its picture (shown again at once, never an empty outline waiting for a paint), and
/// the animations leave a cloaked window out.
/// shortcut: with a monitor right above, the slide shows on it; clip it if that setup matters.
unsafe fn slide(h: HWND, start: bool) {
    let Some((r, v, done, hidden)) = BARS.with(|b| {
        b.borrow_mut().get_mut(&(h.0 as isize)).map(|x| {
            // A new bar's slide starts at its first frame: the thread is busy until then
            // (painting the other bars, taking the windows), which would eat the slide.
            if start && !x.hidden && x.shown.to == 0.0 {
                x.shown.set(1.0, ANIM_MS);
            }
            (x.rect, x.shown.value(ANIM_MS), x.shown.done(ANIM_MS), x.hidden)
        })
    }) else {
        return;
    };
    let dy = ((1.0 - v) * (r.h + margin().0) as f32).round() as i32;
    let _ = SetWindowPos(h, None, r.x, r.y - dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    if done {
        let _ = KillTimer(Some(h), TIMER_SLIDE);
        if hidden {
            win32::dwm_set(h, windows::Win32::Graphics::Dwm::DWMWA_CLOAK, &1u32);
        }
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
        if cfg.uses("network") {
            crate::sys::net::start();
        }
        if cfg.uses("power") {
            crate::sys::power::sample();
        }
        let volume = if cfg.uses("volume") {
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
            d2d: d2d.into(),
            dw,
        })
    }
}

/// Release Direct2D / DirectWrite objects while the libraries are still loaded (call at exit).
pub fn release_graphics() {
    panel::release_graphics();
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
        let bands: Vec<i32> = mons.iter().map(|m| self.band(&m.key)).collect();
        let font_changed = SHARED.with(|s| {
            s.borrow()
                .as_ref()
                .is_none_or(|sh| sh.cfg.font != cfg.font || sh.cfg.font_size != cfg.font_size)
        });
        if cfg.uses("network") {
            crate::sys::net::start();
        }
        if cfg.enabled && cfg.uses("media") {
            crate::sys::media::start();
        }
        // Capture the notification-area icons only while the module is shown.
        // (also for the badges of the minimized windows' icons, which come the same way)
        if cfg.enabled && cfg.uses("notifications") {
            crate::sys::notifications::start();
        }
        if cfg.enabled && (cfg.uses("tray") || cfg.uses("minimized")) {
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
        // The visible bar on monitor `m`: work area extents (minus side taskbars, but over a dock
        // on a side), on the top edge.
        let (top, side) = cfg.margin;
        let place = |m: &Monitor| {
            let a = crate::ui::dock::widen(&m.key, m.work);
            Rect::new(a.x + side, m.rect.y + top, a.w - 2 * side, cfg.height)
        };
        if wanted == current {
            // Same monitors: follow the config (height, margin) and the work area's left/right
            // edges (taskbar moved / resized), with the next layout (`take_moves`).
            let mut moved = false;
            for (((_, _, h), m), band) in self.bars.iter().zip(mons).zip(bands) {
                let cur = BARS.with(|b| b.borrow().get(h).map(|x| x.rect));
                let Some(cur) = cur else { continue };
                // (Below another application's bar, if there is one.)
                let want = Rect {
                    y: m.work.y - band + top,
                    ..place(m)
                };
                if cur.x == want.x && cur.w == want.w && cur.h == want.h && !margin_changed {
                    continue;
                }
                panel::leave(HWND(*h as *mut _));
                set_rect(*h, want);
                BARS.with(|b| {
                    if let Some(x) = b.borrow_mut().get_mut(h) {
                        (x.to_move, x.to_tell) = (true, true);
                    }
                });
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
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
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
                            pane: None,
                            hits: Vec::new(),
                            sections: [(0.0, 0.0); 3],
                            hidden: false,
                            app_fullscreen: false,
                            icons: HashMap::new(),
                            pills: Vec::new(),
                            tray: Tween::fixed(if TRAY_OPEN.load(Ordering::Relaxed) { 1.0 } else { 0.0 }),
                            mins: Vec::new(),
                            titles: Vec::new(),
                            media: Tween::fixed(0.0),
                            sheet: None,
                            drawn: None,
                            taskbar: taskbar_now(),
                            menus_on: false,
                            face: Tween::fixed(0.0),
                            open_menu: None,
                            shown: Tween::fixed(0.0),
                            to_move: false,
                            to_tell: false,
                        },
                    )
                });
                let got = set_appbar_pos(h, r);
                BARS.with(|b| {
                    if let Some(x) = b.borrow_mut().get_mut(&(h.0 as isize)) {
                        x.rect = Rect::new(got.x, got.y, got.w.max(1), got.h.max(1));
                    }
                });
                // Made above the screen (startup, back from classic mode, monitors): it slides
                // in from its first frame.
                slide(h, false);
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                // First paint now (Direct2D device, fonts, icons: 100-200 ms), at startup, rather
                // than during the first animation.
                let _ = windows::Win32::Graphics::Gdi::UpdateWindow(h);
                SetTimer(Some(h), TIMER_SLIDE, 10, None);
                SetTimer(Some(h), TIMER_TICK, 1000, None);
                self.bars.push((m.key.clone(), m.rect, h.0 as isize));
            }
        }
        tracing::info!("bar: {} bar(s)", self.bars.len());
        true
    }

    /// The bars whose place changed since the last layout (window, where it is, where it goes):
    /// theirs to put there.
    pub fn take_moves(&self) -> Vec<(Win, Rect, Rect)> {
        let moves: Vec<(Win, Rect, Rect)> = BARS.with(|b| {
            b.borrow_mut()
                .iter_mut()
                .filter_map(|(h, x)| std::mem::take(&mut x.to_move).then(|| (Win(*h), Win(*h).window_rect(), x.rect)))
                .filter(|(_, from, to)| from != to)
                .collect()
        });
        for (w, ..) in &moves {
            set_corners(w.hwnd());
        }
        moves
    }

    /// An application is fullscreen on monitor `key`, as the shell reports.
    pub fn app_fullscreen(&self, key: &str) -> bool {
        let bar = self.bars.iter().find(|(k, ..)| k == key);
        bar.is_some_and(|(_, _, h)| BARS.with(|b| b.borrow().get(h).is_some_and(|x| x.app_fullscreen)))
    }

    /// The space the bar of monitor `key` keeps at its top (0: no bar there).
    pub fn band(&self, key: &str) -> i32 {
        let bar = self.bars.iter().find(|(k, ..)| k == key);
        bar.and_then(|(_, _, h)| BARS.with(|b| b.borrow().get(h).map(|x| x.rect.h + margin().0)))
            .unwrap_or(0)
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
            panel::leave(hwnd);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_of_a_section_are_for_what_has_none() {
        let own = [
            "volume",
            "network",
            "power",
            "user",
            "notifications",
            "tray",
            "media",
            "wallpaper",
            "title",
            "layout",
        ];
        // (Module, left click for the dashboard, right click for the menus.)
        for m in CLICKABLE {
            let dashboard = matches!(m, "cpu" | "ram" | "disks");
            assert_eq!(free_for_dashboard(Some(&Hit::Module(m))), dashboard, "{m}");
            assert_eq!(free_for_menus(Some(&Hit::Module(m))), !own.contains(&m), "{m}");
        }
        assert!(own.iter().all(|m| CLICKABLE.contains(m)));
        for (hit, menus) in [
            (Hit::Workspace(0), true),
            (Hit::Window(1), true),
            // (On their titles: back to the modules.)
            (Hit::Menu(0), true),
            (Hit::Snapshot(1), false),
        ] {
            assert!(!free_for_dashboard(Some(&hit)));
            assert_eq!(free_for_menus(Some(&hit)), menus);
        }
        assert!(free_for_dashboard(None) && free_for_menus(None));
    }

    #[test]
    fn a_section_takes_the_clicks_on_it_only() {
        let bar = [(10.0, 700.0), (900.0, 1020.0), (1600.0, 1910.0)];
        let on = |sections, x| [0, 1, 2].map(|i| on_section(sections, i, x));
        // From its first module to its last, and a little around.
        for x in [900.0, 960.0, 1020.0, 893.0, 1027.0] {
            assert_eq!(on(&bar, x), [false, true, false], "{x}");
        }
        for x in [720.0, 880.0, 1040.0, 1580.0] {
            assert_eq!(on(&bar, x), [false; 3], "{x}");
        }
        // Against the next one: each its own.
        let close = [(10.0, 895.0), (900.0, 1020.0), (1600.0, 1910.0)];
        assert_eq!(on(&close, 894.0), [true, false, false]);
        assert_eq!(on(&close, 901.0), [false, true, false]);
        // With nothing to show, it can still be clicked.
        let empty = [(10.0, 10.0), (960.0, 960.0), (1910.0, 1910.0)];
        for (x, i) in [(0.0, 0), (45.0, 0), (925.0, 1), (995.0, 1), (1880.0, 2)] {
            assert!(on_section(&empty, i, x), "{x}");
        }
        assert_eq!(on(&empty, 1100.0), [false; 3]);
    }

    #[test]
    fn one_button_opens_the_panel_of_a_module() {
        let (left, right) = (WM_LBUTTONUP, WM_RBUTTONUP);
        for (m, msg, kind) in [
            ("network", right, Kind::Network),
            ("volume", right, Kind::Volume),
            ("power", right, Kind::Power),
            ("user", left, Kind::User),
            ("title", left, Kind::Windows),
        ] {
            for button in [left, right, WM_MBUTTONUP] {
                let opens = (button == msg).then_some(kind);
                assert_eq!(panel_of(&Hit::Module(m), button, true), opens, "{m}");
                assert_eq!(panel_of(&Hit::Module(m), button, false), opens, "{m}");
            }
        }
        // Windows draws the menus that do not come out of the bar.
        assert_eq!(panel_of(&Hit::Menu(2), left, true), Some(Kind::Menu(2)));
        assert_eq!(panel_of(&Hit::Menu(2), left, false), None);
        assert_eq!(panel_of(&Hit::Module("wallpaper"), right, false), None);
        assert_eq!(panel_of(&Hit::Module("layout"), left, true), Some(Kind::Layout));
        assert_eq!(panel_of(&Hit::Module("layout"), left, false), None);
    }

    #[test]
    fn a_change_made_at_once_leaves_no_fade_behind() {
        let state = |win| BarState {
            title: "title".into(),
            title_win: win,
            minimized: vec![(win, String::new())],
            ..Default::default()
        };
        let (mut mins, mut titles) = (Vec::new(), Vec::new());
        let mut shown = |win, ms| {
            sync_fades(&mut mins, &mut titles, &state(win), ms);
            // As drawn next, the windows no longer moving.
            let mins = mins.iter().map(|m| (m.id, m.fade.value(ANIM_MS)));
            let titles = titles.iter().map(|t| (t.win, t.fade.value(ANIM_MS)));
            mins.chain(titles).collect::<Vec<_>>()
        };
        assert!(shown(1, ANIM_MS)[0].1 < 1.0);
        assert_eq!(shown(1, 0.0), [(1, 1.0), (1, 1.0)]);
        assert_eq!(shown(2, 0.0), [(2, 1.0), (2, 1.0)]);
    }

    #[test]
    fn windows_draws_the_same_menus() {
        let text = "bind = SUPER, Q, killactive\nmenubar {\nmenu = M\nitem = Close, killactive,\nitem = ---\n\
                    submenu {\ntitle = Sub\nitem = Lock, exec, x\n}\nmenu = Empty\n}\n";
        let read = |_: &std::path::Path| Err(std::io::ErrorKind::NotFound.into());
        let parsed = wixen_core::config::parse(text, std::path::Path::new("test.conf"), &read);
        let menus = parsed.config.bar.menus;
        let filled = |i: usize| {
            let mut choices = Vec::new();
            // SAFETY: menus of our own, gone before returning.
            unsafe {
                let popup = CreatePopupMenu().unwrap();
                menu_entries(popup, &Source::Menu(menus[i].items.clone()), 0, 16, &mut choices);
                let text = |menu: HMENU, at: u32| {
                    let mut buf = [0u16; 64];
                    let n = GetMenuStringW(menu, at, Some(&mut buf), MF_BYPOSITION);
                    String::from_utf16_lossy(&buf[..n as usize])
                };
                let mut lines: Vec<_> = (0..GetMenuItemCount(Some(popup)))
                    .map(|at| (text(popup, at as u32), GetMenuItemID(popup, at)))
                    .collect();
                let sub = GetSubMenu(popup, 2);
                if !sub.is_invalid() {
                    lines.push((text(sub, 0), GetMenuItemID(sub, 0)));
                }
                let _ = DestroyMenu(popup);
                (lines, choices.len())
            }
        };
        let (lines, choices) = filled(0);
        // The command of a line that can be chosen: its place in the choices, from 1.
        assert_eq!(choices, 2, "{:?}", parsed.diags);
        assert_eq!(lines[0], ("Close\tWin+Q".into(), 1));
        assert_eq!(lines[1], (String::new(), 0));
        assert_eq!(lines[2], ("Sub".into(), u32::MAX));
        assert_eq!(lines[3], ("Lock".into(), 2));
        assert_eq!(filled(1), (vec![(crate::i18n::tr().folder_empty.into(), 0)], 0));
    }

    #[test]
    fn a_container_is_lighter_on_a_dark_bar_and_darker_on_a_light_one() {
        assert_eq!(container_color(0x000000), 0x141414);
        assert_eq!(container_color(0xFFFFFF), 0xF0F0F0);
    }

    #[test]
    fn a_restored_window_fades_out_in_its_place_and_a_new_title_cross_fades() {
        let st = |ids: &[u64], title: &str, win: u64| BarState {
            minimized: ids.iter().map(|i| (*i, String::new())).collect(),
            title: title.into(),
            title_win: win,
            ..Default::default()
        };
        let (mut mins, mut titles) = (Vec::new(), Vec::new());
        sync_fades(&mut mins, &mut titles, &st(&[1, 2, 3], "a", 7), 1000.0);
        sync_fades(&mut mins, &mut titles, &st(&[1, 3], "b", 8), 1000.0);
        assert_eq!(mins.iter().map(|m| m.id).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(mins[1].fade.to, 0.0);
        assert_eq!(
            titles.iter().map(|t| (t.win, t.fade.to)).collect::<Vec<_>>(),
            [(7, 0.0), (8, 1.0)]
        );
        // Animations off: gone at once.
        sync_fades(&mut mins, &mut titles, &st(&[3], "", 0), 0.0);
        assert_eq!(mins.iter().map(|m| m.id).collect::<Vec<_>>(), [3]);
        assert!(titles.is_empty());
    }
}
