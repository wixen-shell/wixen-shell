//! Small panels that open under a bar icon, in Wixen-Shell's style (translucent, bar colours):
//! network (connection, Internet, VPN, links to Windows' settings), sound (volume slider,
//! mute, output device), power (battery, brightness, power mode, screen kept on), the media mini
//! player (cover, progress, controls) and the user's (picture, names, role, lock / sleep / sign
//! out / restart / shut down). Windows' own flyouts open at its (hidden) taskbar's edge instead.
//! The dashboard ([`dashboard`]) has tabs, and opens on a left click on the bar's section with its
//! module.
//! The bar's menus are panels too ([`crate::ui::menu`]): a submenu takes the place of the menu it is
//! in, with a line to go back. Windows draws them with `bar:joined_panels` off.
//! The windows panel ([`window_list`]) is a menu of its own: the open windows, which the app keeps up
//! to date.
//! A panel or a menu that takes the place of another one glides there ([`Glide`]).
//!
//! A panel comes out of the bar, joined to it: the ground of both is one ([`crate::ui::joint`]), and
//! the panel's window shows its contents only. With `bar:joined_panels` off,
//! it is a round window of its own a little below, which fades in.
//!
//! Main thread; one panel at a time. A right click on an icon opens its panel, a click on a title
//! its menu; the same click again closes it, as does one anywhere else (the panel loses the
//! activation) or Escape. The mini player opens on hover, without taking the activation, and closes
//! once the mouse has left it and its module.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, UpdateWindow, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Matrix3x2;
use wixen_core::actions::Action;
use wixen_core::config::{BarConfig, MenuIcon};
use wixen_core::geom::Rect;

use crate::i18n::tr;
use crate::sys::apps::By;
use crate::sys::net::Link;
use crate::sys::power::{self, Mode};
use crate::sys::win32;
use crate::ui::bar::Tween;
use crate::ui::fade::{self, Fade};
use crate::ui::gfx::{self, glyph, Canvas, Surface};
use crate::ui::joint::{self, Out, Shape};
use crate::ui::menu::{self, Entry, Source, Then, WindowCmd};
use crate::ui::pane::{self, Look};

mod dashboard;
mod window_list;

pub use window_list::{window_actions, Space, Window, WindowList};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Network,
    Volume,
    Power,
    Media,
    User,
    /// A menu of the bar's menus face, by its place there.
    Menu(usize),
    /// The `wallpaper` module's menu.
    Wallpaper,
    /// The `layout` module's menu.
    Layout,
    /// The calendar and how busy the computer is, on tabs.
    Dashboard,
    /// The open windows of the monitor.
    Windows,
}

impl Kind {
    /// A menu, or used as one.
    fn is_menu(self) -> bool {
        matches!(self, Kind::Menu(_) | Kind::Wallpaper | Kind::Layout | Kind::Windows)
    }
}

enum Row {
    Header(String),
    Info {
        glyph: char,
        back: Option<char>,
        accent: bool,
        warn: bool,
        title: String,
        sub: String,
        right: String,
    },
    Slider {
        level: f32,
        muted: bool,
    },
    /// The brightness slider (0..1).
    Brightness(f32),
    Label(String),
    /// A choice or a state: its glyph (a check mark once `selected`), its name and, dimmed on the
    /// right, its value; clickable with a `hit`.
    Line {
        glyph: char,
        name: String,
        right: String,
        selected: bool,
        hit: Option<Hit>,
    },
    /// A line that opens a Windows page (`Hit::Open`, with a chevron) or runs a system action.
    Button {
        glyph: char,
        label: String,
        hit: Hit,
    },
    /// The signed-in user: picture, display name, account, role; opens the account settings.
    Profile {
        name: String,
        account: String,
        role: String,
    },
    Sep,
    /// The mini player: what plays, its progress and its controls; the application's volume
    /// (level, muted) while it has an audio session.
    Player(Box<crate::sys::media::Media>, Option<(f32, bool)>),
    /// A line of a menu; greyed when it does nothing.
    Item {
        label: String,
        keys: String,
        icon: Option<MenuIcon>,
        then: Option<Then>,
    },
    /// The title of a submenu: back to the menu it is in.
    Back(String),
    Dashboard(dashboard::Block),
    Windows(window_list::Line),
}

impl Row {
    /// A line of a menu that can be chosen. (The workspaces of the windows panel with the mouse only.)
    fn chosen(&self) -> bool {
        matches!(self, Row::Item { then: Some(_), .. } | Row::Back(_)) || self.window().is_some()
    }

    /// The window of a line of the windows panel.
    fn window(&self) -> Option<u64> {
        match self {
            Row::Windows(window_list::Line::Window { window, .. }) => Some(window.id),
            _ => None,
        }
    }

    fn height(&self) -> f32 {
        match self {
            Row::Header(_) => 40.0,
            Row::Info { .. } => 54.0,
            Row::Slider { .. } | Row::Brightness(_) => 52.0,
            Row::Label(_) => 26.0,
            Row::Line { .. } | Row::Button { .. } => 36.0,
            Row::Profile { .. } => 88.0,
            Row::Sep => 9.0,
            Row::Player(..) => 178.0,
            Row::Item { .. } | Row::Back(_) => 32.0,
            Row::Dashboard(block) => block.height(),
            Row::Windows(line) => line.height(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Mute,
    Slider,
    Device(String),
    Mode(Mode),
    /// Keep the screen on, or no longer.
    Awake,
    Open(&'static str),
    Toggle,
    Previous,
    Next,
    /// Bring the application playing to the front.
    App,
    System(crate::ui::launcher::items::Sys),
    /// The line of a menu, by its place in the rows.
    Item(usize),
    /// A button of a line of the windows panel, and what it does.
    Button(usize, WindowCmd),
    /// A tab of the dashboard; in its calendar, that many months further (0: back to this one).
    Tab(dashboard::Tab),
    Month(i64),
    /// The dashboard's applications in that order; the window of one of them, to the front.
    Sort(By),
    Window(u64),
}

/// Clickable areas of a drawing.
type Hits = Vec<(D2D_RECT_F, Hit)>;

const WIDTH: f32 = 340.0;
/// A menu is as wide as its longest line, between those.
const MENU_WIDTH: (f32, f32) = (200.0, 480.0);
const PAD: f32 = 8.0;
/// Where the text of a line begins, after its icon; and the size of a program's icon in a menu.
const TEXT_X: f32 = PAD + 44.0;
const MENU_ICON: f32 = 18.0;
/// Room between the label of a menu's line and its key, or its chevron.
const KEYS_GAP: f32 = 28.0;
const CHEVRON: f32 = 20.0;
const CLASS: PCWSTR = w!("WixenPanel");
const WM_PANEL_HIDE: u32 = WM_APP + 80;
/// Something the dashboard shows was read again.
const WM_PANEL_READ: u32 = WM_APP + 81;
const TIMER_REFRESH: usize = 1;
/// Checks whether the mouse is still over the hover panel (or its module).
const TIMER_LEAVE: usize = 2;
const TIMER_FADE: usize = 3;
const TIMER_GLIDE: usize = 4;
/// Something in the dashboard goes to its new place, or value.
const TIMER_EASE: usize = 5;
/// How long a panel joined to the bar takes to come out of it, and to go back.
const OUT_MS: f32 = 220.0;
const IN_MS: f32 = 140.0;
/// A panel taking the place of another: how long the ground takes to go from one to the other, the
/// text of the former to fade out, then its own to fade in.
const GLIDE_MS: f32 = 200.0;
const LEAVE_MS: f32 = 60.0;
const COME_MS: f32 = 140.0;
/// The mini player's refresh: its progress line moves.
const PLAYER_MS: u32 = 500;

struct Gfx {
    /// The dashboard's clock, and the figures of its dials.
    big: IDWriteTextFormat,
    figure: IDWriteTextFormat,
    header: IDWriteTextFormat,
    text: IDWriteTextFormat,
    small: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    /// The buttons of the windows panel, as on a title bar.
    button: IDWriteTextFormat,
}

/// A menu shown, or the one a submenu was opened from.
struct Level {
    title: String,
    source: Source,
    /// Once a submenu of it is open: the line of that one, and how far the menu was scrolled.
    at: usize,
    scroll: f32,
}

/// The ground of a panel joined to the bar, and its text. When the panel takes the place of another
/// one, its ground goes there from the other's, whose text fades out where it is; then the window
/// moves, and its own text fades in, in its place too.
struct Glide {
    /// Left edge on the screen, width and height of the ground.
    ground: [Tween; 3],
    /// Opacity of the text.
    text: Tween,
    /// The text is still the former's: so is the place of the window.
    waits: bool,
    /// It has been hidden since the last step: the window can move without being seen.
    bare: bool,
}

impl Glide {
    /// At rest at `r`.
    fn at(r: Rect) -> Glide {
        Glide {
            ground: [r.x, r.w, r.h].map(|v| Tween::fixed(v as f32)),
            text: Tween::fixed(1.0),
            waits: false,
            bare: false,
        }
    }

    /// Go to `r`, from where it is now.
    fn to(&mut self, r: Rect) {
        self.stretch(r);
        if !self.waits {
            self.text.set(0.0, COME_MS);
            self.waits = true;
        }
    }

    /// The same for the ground alone: the text stays.
    fn stretch(&mut self, r: Rect) {
        for (tween, v) in self.ground.iter_mut().zip([r.x, r.w, r.h]) {
            tween.set(v as f32, GLIDE_MS);
        }
    }

    /// Left edge, width and height of the ground now.
    fn ground(&self) -> (i32, i32, f32) {
        let [x, w, h] = self.ground.map(|t| t.value(GLIDE_MS));
        let left = x.round() as i32;
        (left, (x + w).round() as i32 - left, h)
    }

    /// Opacity of the text now.
    fn text(&self) -> f32 {
        self.text.value(if self.waits { LEAVE_MS } else { COME_MS })
    }

    /// A step: whether the text of the former panel is gone since the last one, and the window can
    /// move for the next text to come in.
    fn step(&mut self) -> bool {
        if self.waits && self.bare {
            (self.waits, self.text) = (false, Tween::fixed(0.0));
            return true;
        }
        self.bare = self.waits && self.text.done(LEAVE_MS);
        false
    }

    fn done(&self) -> bool {
        !self.waits && self.text.done(COME_MS) && self.ground.iter().all(|t| t.done(GLIDE_MS))
    }
}

struct State {
    hwnd: HWND,
    kind: Option<Kind>,
    bar: BarConfig,
    rows: Vec<Row>,
    hits: Vec<(D2D_RECT_F, Hit)>,
    hover: Option<Hit>,
    dragging: bool,
    /// Slider track (x0, x1), for dragging.
    track: (f32, f32),
    gfx: Option<Surface<Gfx>>,
    scale: f32,
    /// The place of the window for its rows, on the screen: around a panel joined to the bar, there
    /// is room for its ears. And where the window is: the same but at the start of a glide.
    goal: Rect,
    placed: Rect,
    glide: Glide,
    /// Its bar.
    on: HWND,
    /// Where it opens: the screen x its icon spans, its bar's screen rect, and the lowest it goes.
    icon: (i32, i32),
    bar_rect: Rect,
    bottom: i32,
    /// The menu, then the submenus open in it.
    levels: Vec<Level>,
    /// How far a menu too long for the screen is scrolled (pixels at 100 %).
    scroll: f32,
    /// The submenu was opened with the mouse: the line under it is highlighted once drawn.
    by_mouse: bool,
    /// The mouse, last seen: Windows tells it moved when only the windows did.
    mouse: POINT,
    /// What is drawn shows moved by that much in the window: beside an ear, and up in the bar while
    /// it comes out.
    origin: (f32, f32),
    opened: Instant,
    /// Opened on hover: the screen rect (left, top, right, bottom) of its module down to the
    /// panel, where the mouse may go without closing it. None for a panel opened by a click.
    keep: Option<(i32, i32, i32, i32)>,
    /// Checks in a row that found the mouse away.
    away: u8,
    /// The window that had the keyboard before the panel.
    prev_fg: HWND,
    /// Its opacity; joined to the bar, how far it is out of it.
    fade: Fade,
}

impl State {
    /// What is out of its bar now, joined to it; None: a window of its own.
    fn out(&self) -> Option<Out> {
        let (left, width, height) = self.glide.ground();
        let out = (height * self.fade.value() / 255.0).round() as i32;
        self.bar.joined_panels.then(|| Out {
            left,
            shape: Shape::new(width, out, self.scale),
            room: self.goal.h,
        })
    }

    /// It can go from one place to another little by little.
    fn glides(&self) -> bool {
        // SAFETY: a plain query.
        self.bar.joined_panels && self.bar.animate && unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    /// Find the place of the window for its rows, under its icon.
    fn fit(&mut self) {
        let width = match self.kind {
            Some(Kind::Dashboard) => dashboard::WIDTH,
            _ => self.menu_width().unwrap_or(WIDTH),
        };
        let (w, h) = panel_size(&self.rows, width, self.bar.joined_panels, self.scale);
        let (x, y) = place(w, self.icon, self.bar_rect, &self.bar, self.scale);
        self.goal = Rect::new(x, y, w, h.min(self.bottom - y));
        self.scroll = self.scroll.clamp(0.0, self.hidden());
    }

    /// The width its longest line needs, at 100 %. None: not a menu.
    fn menu_width(&mut self) -> Option<f32> {
        self.kind.filter(|k| k.is_menu())?;
        if self.rows.iter().any(|row| matches!(row, Row::Windows(_))) {
            return Some(window_list::WIDTH);
        }
        let g = Surface::ensure(&mut self.gfx, self.scale, &self.bar.font, make_gfx)?;
        let text = |s: &str, format: &IDWriteTextFormat| {
            let layout = gfx::layout(&g.dw, s, format, 4000.0);
            layout.map_or(0.0, |l| gfx::metrics(&l).widthIncludingTrailingWhitespace) / g.scale
        };
        let line = |row: &Row| match row {
            Row::Item { label, keys, then, .. } => {
                let right = match then {
                    Some(Then::Open(_)) => KEYS_GAP + CHEVRON,
                    _ if keys.is_empty() => 0.0,
                    _ => KEYS_GAP + text(keys, &g.small),
                };
                text(label, &g.text) + right
            }
            Row::Back(title) => text(title, &g.header),
            _ => 0.0,
        };
        // (And some for the rounding.)
        let widest = self.rows.iter().map(line).fold(0.0, f32::max) + 2.0;
        Some((TEXT_X + widest + PAD + 10.0).clamp(MENU_WIDTH.0, MENU_WIDTH.1))
    }

    /// The line of the menu highlighted.
    fn line(&self) -> Option<usize> {
        match self.hover {
            Some(Hit::Item(i) | Hit::Button(i, _)) => Some(i),
            _ => None,
        }
    }

    /// How much of its rows has no room on the screen (pixels at 100 %).
    fn hidden(&self) -> f32 {
        let all = 2.0 * PAD + self.rows.iter().map(Row::height).sum::<f32>();
        // (Not for a rounding.)
        Some(all - self.goal.h as f32 / self.scale)
            .filter(|h| *h >= 1.0)
            .unwrap_or(0.0)
    }

    /// Scroll as little as it takes for line `i` to show.
    fn reveal(&mut self, i: usize) {
        let top: f32 = self.rows[..i].iter().map(Row::height).sum();
        let bottom = top + self.rows[i].height() + 2.0 * PAD - self.goal.h as f32 / self.scale;
        self.scroll = self.scroll.min(top).max(bottom).clamp(0.0, self.hidden());
    }
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// A window of class `class` is a panel.
pub fn is_panel(class: &str) -> bool {
    class == "WixenPanel"
}

/// The panel's window, for the threads that load its icons (0: none yet).
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// The panel shown, if any.
pub fn open_kind() -> Option<Kind> {
    with(|s| s.kind).flatten()
}

fn build(kind: Kind) -> Vec<Row> {
    let t = tr();
    match kind {
        Kind::Network => {
            let st = crate::sys::net::state().unwrap_or_default();
            let mut rows = vec![Row::Header(t.network.into())];
            let (glyph, back, right) = match st.link {
                Link::None => (glyph::OFFLINE, None, String::new()),
                Link::Ethernet => (glyph::ETHERNET, None, String::new()),
                Link::Wifi(q) => (glyph::wifi(q), Some(glyph::WIFI[3]), format!("{q} %")),
            };
            let (title, sub) = if st.link == Link::None {
                (t.not_connected.to_string(), t.no_network_connection.to_string())
            } else {
                let net = if st.internet {
                    t.internet_access
                } else {
                    t.no_internet_access
                };
                let name = if st.name.is_empty() {
                    t.connected.to_string()
                } else {
                    st.name.clone()
                };
                (
                    name,
                    if st.ip.is_empty() {
                        net.to_string()
                    } else {
                        format!("{net} · {}", st.ip)
                    },
                )
            };
            rows.push(Row::Info {
                glyph,
                back,
                accent: false,
                warn: !st.internet,
                title,
                sub,
                right,
            });
            if st.vpn {
                rows.push(Row::Info {
                    glyph: glyph::VPN,
                    back: None,
                    accent: true,
                    warn: false,
                    title: if st.vpn_name.is_empty() {
                        "VPN".into()
                    } else {
                        st.vpn_name.clone()
                    },
                    sub: t.vpn_connected.into(),
                    right: String::new(),
                });
            }
            rows.push(Row::Sep);
            rows.push(Row::Button {
                glyph: glyph::WIFI[3],
                label: t.wifi_networks.into(),
                hit: Hit::Open("ms-availablenetworks:"),
            });
            rows.push(Row::Button {
                glyph: glyph::VPN,
                label: "VPN".into(),
                hit: Hit::Open("ms-settings:network-vpn"),
            });
            rows.push(Row::Button {
                glyph: glyph::SETTINGS,
                label: t.network_settings.into(),
                hit: Hit::Open("ms-settings:network-status"),
            });
            rows
        }
        Kind::Volume => {
            let (level, muted) = crate::sys::audio::state().unwrap_or((0.0, true));
            let mut rows = vec![Row::Header(t.sound.into()), Row::Slider { level, muted }];
            let devices = crate::sys::audio::devices();
            if !devices.is_empty() {
                rows.push(Row::Sep);
                rows.push(Row::Label(t.output.into()));
                rows.extend(devices.into_iter().map(|d| Row::Line {
                    glyph: glyph::SPEAKER,
                    name: d.name,
                    right: String::new(),
                    selected: d.default,
                    hit: Some(Hit::Device(d.id)),
                }));
            }
            rows.push(Row::Sep);
            rows.push(Row::Button {
                glyph: glyph::MIXER,
                label: t.volume_mixer.into(),
                hit: Hit::Open("ms-settings:apps-volume"),
            });
            rows.push(Row::Button {
                glyph: glyph::SETTINGS,
                label: t.sound_settings.into(),
                hit: Hit::Open("ms-settings:sound"),
            });
            rows
        }
        Kind::Power => power_rows(),
        Kind::Media => {
            let m = crate::sys::media::state().unwrap_or_default();
            let volume = crate::sys::audio::app_state(&m.app);
            vec![Row::Player(Box::new(m), volume)]
        }
        Kind::User => {
            use crate::ui::launcher::items::{glyph as g, Sys};
            let mut rows = vec![match crate::sys::user::info() {
                Some(i) => Row::Profile {
                    name: i.name.clone(),
                    account: i.account.clone(),
                    role: if i.admin { t.administrator } else { t.standard_user }.into(),
                },
                // Until the names are read (a moment, on a thread).
                None => Row::Profile {
                    name: std::env::var("USERNAME").unwrap_or_default(),
                    account: String::new(),
                    role: String::new(),
                },
            }];
            rows.push(Row::Sep);
            for (glyph, label, sys) in [
                (g::LOCK, t.lock.0, Sys::Lock),
                (g::SLEEP, t.sleep.0, Sys::Sleep),
                (g::SIGNOUT, t.sign_out.0, Sys::Logoff),
                (g::RESTART, t.restart.0, Sys::Restart),
                (g::POWER, t.shut_down.0, Sys::Shutdown),
            ] {
                rows.push(Row::Button {
                    glyph,
                    label: label.into(),
                    hit: Hit::System(sys),
                });
            }
            rows
        }
        Kind::Menu(_) | Kind::Wallpaper | Kind::Layout | Kind::Windows => {
            with(|st| menu_rows(&st.levels)).unwrap_or_default()
        }
        Kind::Dashboard => {
            let time_format = with(|st| st.bar.time_format.clone());
            dashboard::rows(&time_format.unwrap_or_default())
        }
    }
}

/// The lines of the last of the menus open.
fn menu_rows(levels: &[Level]) -> Vec<Row> {
    let Some(level) = levels.last() else { return Vec::new() };
    if level.source == Source::Windows {
        return window_list::rows();
    }
    let back = (levels.len() > 1).then(|| [Row::Back(level.title.clone()), Row::Sep]);
    let lines = level.source.entries().into_iter().map(|entry| match entry {
        Entry::Separator => Row::Sep,
        Entry::Note(text) => Row::Item {
            label: text.into(),
            keys: String::new(),
            icon: None,
            then: None,
        },
        Entry::Item(item) => Row::Item {
            icon: item.picture(),
            label: menu::plain(&item.label),
            keys: item.keys,
            then: Some(item.then),
        },
    });
    back.into_iter().flatten().chain(lines).collect()
}

/// The next line that can be chosen after (`down`) or before line `from`, round the ends; from none,
/// the first or the last.
fn next_line(rows: &[Row], from: Option<usize>, down: bool) -> Option<usize> {
    let n = rows.len();
    let from = from.unwrap_or(if down { n.saturating_sub(1) } else { 0 });
    let at = |k: usize| if down { from + k } else { from + n - k };
    (1..=n).map(|k| at(k) % n).find(|i| rows[*i].chosen())
}

/// The next line after `from` that begins with `letter`, round the end.
fn line_with(rows: &[Row], from: Option<usize>, letter: char) -> Option<usize> {
    let n = rows.len();
    let begins = |row: &Row| match row {
        Row::Item { label, .. } => label.chars().flat_map(char::to_lowercase).next(),
        Row::Windows(window_list::Line::Window { window, .. }) => {
            window.app.chars().flat_map(char::to_lowercase).next()
        }
        _ => None,
    };
    let letter = letter.to_lowercase().next();
    (1..=n)
        .map(|k| (from.unwrap_or(n - 1) + k) % n)
        .find(|i| rows[*i].chosen() && begins(&rows[*i]) == letter)
}

/// The power panel. What this computer or its Windows does not have is left out.
fn power_rows() -> Vec<Row> {
    let t = tr();
    let mut rows = vec![Row::Header(t.power.into())];
    let battery = power::state();
    let plugged = battery.is_none_or(|b| b.plugged());
    if let Some(b) = battery {
        rows.push(Row::Info {
            glyph: glyph::battery(b.percent, b.plugged(), b.saver),
            back: None,
            accent: false,
            warn: b.warn(),
            title: format!("{} %", b.percent),
            sub: (t.battery_status)(&b),
            right: b.rate.map(t.watts).unwrap_or_default(),
        });
    }
    if let Some(level) = power::brightness() {
        rows.push(Row::Brightness(level as f32 / 100.0));
    }
    // Windows has one mode plugged in and one on battery: the one in use now.
    if let Some(mode) = power::mode(plugged) {
        rows.push(Row::Sep);
        rows.push(Row::Label((t.power_mode)(plugged)));
        for ((m, name), glyph) in Mode::ALL.into_iter().zip(t.power_modes).zip(glyph::MODES) {
            rows.push(Row::Line {
                glyph,
                name: name.into(),
                right: String::new(),
                selected: m == mode,
                hit: Some(Hit::Mode(m)),
            });
        }
    }
    rows.push(Row::Sep);
    let awake = power::awake();
    rows.push(Row::Line {
        glyph: glyph::CUP,
        name: t.keep_screen_on.into(),
        right: if awake { t.on } else { t.off }.into(),
        selected: awake,
        hit: Some(Hit::Awake),
    });
    if battery.is_some_and(|b| b.saver) {
        rows.push(Row::Line {
            glyph: glyph::LEAF,
            name: t.energy_saver.into(),
            right: t.on.into(),
            selected: false,
            hit: None,
        });
    }
    if let Some(health) = power::health() {
        rows.push(Row::Line {
            glyph: glyph::HEALTH,
            name: t.battery_health.into(),
            right: (t.battery_health_value)(health),
            selected: false,
            hit: None,
        });
    }
    rows.push(Row::Button {
        glyph: glyph::SETTINGS,
        label: t.power_settings.into(),
        hit: Hit::Open(crate::ui::bar::POWER_SETTINGS),
    });
    rows
}

/// The room on each side of a panel's rows for its ears.
fn sides(joined: bool, scale: f32) -> i32 {
    if joined {
        joint::ear(scale)
    } else {
        0
    }
}

/// The size of the window of a panel `width` wide (at 100 %) with these rows.
fn panel_size(rows: &[Row], width: f32, joined: bool, scale: f32) -> (i32, i32) {
    let h: f32 = PAD * 2.0 + rows.iter().map(Row::height).sum::<f32>();
    let w = (width * scale).round() as i32 + 2 * sides(joined, scale);
    (w, (h * scale).round() as i32)
}

/// Where the window of a panel, `width` wide, goes under the bar at `bar_rect`: in the middle of
/// `icon_span` as far as the bar allows (screen x, y).
fn place(width: i32, icon_span: (i32, i32), bar_rect: Rect, bar: &BarConfig, scale: f32) -> (i32, i32) {
    let (edge, below) = if !bar.joined_panels {
        (6, (6.0 * scale) as i32)
    } else if bar.margin == (0, 0) {
        (0, 0)
    } else {
        // The bar's edge is straight between its round corners only.
        ((pane::CORNER * scale).ceil() as i32, 0)
    };
    let left = bar_rect.x + edge;
    let middle = (icon_span.0 + icon_span.1) / 2;
    let x = (middle - width / 2).clamp(left, (bar_rect.right() - width - edge).max(left));
    (x, bar_rect.bottom() + below)
}

/// A bar's icon: its bar (the window, its screen rect, its config, its DPI) and the screen x it
/// spans there.
pub struct Icon<'a> {
    pub on: HWND,
    pub bar_rect: Rect,
    pub bar: &'a BarConfig,
    pub dpi: u32,
    pub span: (i32, i32),
}

/// Open `kind` under `icon`; close it if it is already open.
pub fn toggle(kind: Kind, icon: &Icon) {
    if open_kind() == Some(kind) {
        hide();
        return;
    }
    open(kind, icon, false);
}

/// Open `kind` for the mouse hovering its module (see `toggle`), unless a panel is open.
pub fn hover(kind: Kind, icon: &Icon) {
    if open_kind().is_none() {
        open(kind, icon, true);
    }
}

/// Open `kind` under `icon`, in place of the panel open.
pub fn show(kind: Kind, icon: &Icon) {
    open(kind, icon, false);
}

/// Another menu than `i` is open under bar `on`, and the mouse has moved since: over the title of
/// that one, it opens it.
pub fn other_menu(on: HWND, i: usize) -> bool {
    let other = with(|st| st.on == on && matches!(st.kind, Some(Kind::Menu(k)) if k != i));
    other == Some(true) && mouse_moved()
}

/// The mouse is not where it was the last time.
fn mouse_moved() -> bool {
    let mut pt = POINT::default();
    // SAFETY: a plain query filling a local struct.
    let _ = unsafe { GetCursorPos(&mut pt) };
    with(|st| std::mem::replace(&mut st.mouse, pt) != pt) == Some(true)
}

fn open(kind: Kind, icon: &Icon, hovered: bool) {
    let Icon { bar, bar_rect, .. } = *icon;
    if with(|_| ()).is_none() {
        win32::register_class(CLASS, Some(wndproc));
        let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell panel")) else {
            return;
        };
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                kind: None,
                bar: bar.clone(),
                rows: Vec::new(),
                hits: Vec::new(),
                hover: None,
                dragging: false,
                track: (0.0, 0.0),
                gfx: None,
                scale: 1.0,
                goal: Rect::default(),
                placed: Rect::default(),
                glide: Glide::at(Rect::default()),
                on: HWND::default(),
                icon: (0, 0),
                bar_rect: Rect::default(),
                bottom: 0,
                levels: Vec::new(),
                scroll: 0.0,
                by_mouse: false,
                mouse: POINT::default(),
                origin: (0.0, 0.0),
                opened: Instant::now(),
                keep: None,
                away: 0,
                prev_fg: HWND::default(),
                fade: Fade::default(),
            })
        });
    }
    match kind {
        Kind::Network => crate::sys::net::refresh_now(),
        Kind::Dashboard => dashboard::opened(),
        _ => dashboard::left(),
    }
    let source = match kind {
        Kind::Menu(i) => bar.menus.get(i).map(|m| Source::Menu(m.items.clone())),
        Kind::Wallpaper => Some(Source::Wallpaper),
        Kind::Layout => Some(Source::Layout(crate::ui::bar::mode_on(icon.on))),
        Kind::Windows => Some(Source::Windows),
        _ => None,
    };
    let menu = source.map(|source| Level {
        title: String::new(),
        source,
        at: 0,
        scroll: 0.0,
    });
    with(|st| (st.levels, st.bar) = (Vec::from_iter(menu), bar.clone()));
    mouse_moved();
    let rows = build(kind);
    let screen = crate::ui::peek::monitor_of(bar_rect);
    // SAFETY: no arguments.
    let fg = unsafe { GetForegroundWindow() };
    let Some((h, r, fade, moves, glides)) = with(|st| {
        // (Another panel open: the window before it.)
        if fg != st.hwnd {
            st.prev_fg = fg;
        }
        let scale = icon.dpi as f32 / 96.0;
        st.scale = scale;
        // In place of another one open under the same bar.
        let glides = st.kind.replace(kind).is_some() && st.on == icon.on && st.glides();
        st.rows = rows;
        st.hover = None;
        st.dragging = false;
        st.opened = Instant::now();
        (st.scroll, st.by_mouse) = (0.0, false);
        (st.on, st.icon, st.bar_rect) = (icon.on, icon.span, bar_rect);
        st.bottom = screen.bottom() - (12.0 * scale) as i32;
        st.fit();
        let (r, moves) = (st.goal, st.goal != st.placed && !glides);
        if glides {
            st.glide.to(r);
        } else {
            (st.placed, st.glide) = (r, Glide::at(r));
        }
        st.keep = hovered.then_some((icon.span.0, bar_rect.y, icon.span.1, r.y));
        st.away = 0;
        st.fade.pace();
        (st.hwnd, r, st.fade, moves, glides)
    }) else {
        return;
    };
    if moves {
        blank();
    }
    let menu = if let Kind::Menu(i) = kind { Some(i) } else { None };
    crate::ui::bar::set_open_menu(icon.on, menu);
    let refresh_ms = if kind == Kind::Media { PLAYER_MS } else { 1000 };
    // Joined to the bar, it draws its shape itself, and comes out of the bar without fading.
    pane::style_window(h, !bar.joined_panels);
    fade::set_layered(h, !bar.joined_panels);
    let ms = match (bar.joined_panels, bar.animate) {
        (true, true) => OUT_MS,
        (true, false) => 0.0,
        (false, _) => fade::OPEN_MS,
    };
    let fade = fade.open(h, TIMER_FADE, ms, || {
        if !glides {
            win32::show_topmost(h, r.x, r.y, r.w, r.h);
        }
    });
    with(|st| st.fade = fade);
    unsafe {
        if hovered {
            let _ = SetTimer(Some(h), TIMER_LEAVE, 100, None);
        } else {
            // (In place of one opened on hover.)
            let _ = KillTimer(Some(h), TIMER_LEAVE);
            crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
        }
        // (What a menu holds does not change while it is open, or the app tells: `update_windows`.)
        if kind.is_menu() {
            let _ = KillTimer(Some(h), TIMER_REFRESH);
        } else {
            let _ = SetTimer(Some(h), TIMER_REFRESH, refresh_ms, None);
        }
        if glides {
            let _ = SetTimer(Some(h), TIMER_GLIDE, 15, None);
        } else {
            let _ = InvalidateRect(Some(h), None, false);
            // (Under another icon, drawn there before its ground is.)
            let _ = UpdateWindow(h);
        }
    }
    join_bar();
}

/// A step of the glide of window `h`.
fn glide(h: HWND) {
    // (Seen before the last step, for that one to be made at rest.)
    let done = with(|st| st.glide.done()) != Some(false);
    // (Not once closed: it goes back into the bar from where it is.)
    if with(|st| st.kind.is_some() && st.glide.step()) == Some(true) {
        settle();
        with(|st| {
            st.glide.bare = false;
            st.glide.text.set(1.0, COME_MS);
        });
    } else {
        join_bar();
    }
    // SAFETY: plain calls about our own window.
    unsafe {
        if done || !IsWindowVisible(h).as_bool() {
            let _ = KillTimer(Some(h), TIMER_GLIDE);
        }
    }
}

/// A hover panel: close it once the mouse has been away from it and its module for 300 ms.
fn check_away() {
    let Some((h, keep)) = with(|st| (st.hwnd, st.keep)) else {
        return;
    };
    let mut pt = windows::Win32::Foundation::POINT::default();
    let mut r = windows::Win32::Foundation::RECT::default();
    // SAFETY: plain queries filling local structs.
    let over = unsafe { GetCursorPos(&mut pt).is_ok() && GetWindowRect(h, &mut r).is_ok() } && {
        let inside = |(l, t, rr, b): (i32, i32, i32, i32)| pt.x >= l && pt.x < rr && pt.y >= t && pt.y < b;
        inside((r.left, r.top, r.right, r.bottom)) || keep.is_some_and(inside)
    };
    let away = with(|st| {
        st.away = if over { 0 } else { st.away + 1 };
        st.away
    });
    if away >= Some(3) {
        hide();
    }
}

/// The window of a panel joined to the bar is about to move, or to change size: Windows does so at
/// once, and what it shows would be seen off its ground until the next [`join_bar`]. It shows
/// nothing meanwhile, an image or two.
fn blank() {
    let blank = with(|st| {
        // SAFETY: a plain query.
        let shown = st.bar.joined_panels && unsafe { IsWindowVisible(st.hwnd) }.as_bool();
        st.gfx.as_ref().filter(|_| shown).map(|g| g.veil(0.0, None)).is_some()
    });
    if blank == Some(true) && pane::commit().is_ok() {
        // SAFETY: no arguments; waits for that to be on the screen.
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
    }
}

/// Have the ground of the bar go as far as the panel is now out of it. What the panel shows hangs
/// from its lower edge while it comes out: moved, not drawn again, in the same image.
fn join_bar() {
    let Some((on, out)) = with(|st| {
        st.fade.pace();
        let out = st.out();
        let height = st.placed.h as f32;
        let up = out.map_or(0.0, |_| (height * st.fade.value() / 255.0).round() - height);
        st.origin.1 = up;
        if let Some(g) = &st.gfx {
            // On its way to another place, its text shows on its ground only, inside its border.
            let ground = out.filter(|_| !st.glide.done()).map(|out| {
                let ((left, width, _), side) = (st.glide.ground(), joint::ear(st.scale) + 1);
                let x = |x: i32| (x - st.placed.x) as f32;
                gfx::rect(
                    x(left + side),
                    0.0,
                    x(left + width - side),
                    out.shape.height() - up - 1.0,
                )
            });
            g.slide((0.0, up));
            g.veil(st.glide.text(), ground);
        }
        // SAFETY: a plain query.
        let shown = unsafe { IsWindowVisible(st.hwnd) }.as_bool();
        (st.on, out.filter(|o| shown && o.shape.shows()))
    }) else {
        return;
    };
    crate::ui::bar::join(on, out);
}

/// Back above the other topmost windows with the bars, while it shows: it is one with them.
pub fn raise() {
    with(|st| st.hwnd).map(win32::raise_shown);
}

/// Bar `on` goes away or moves: its panel closes.
pub fn leave(on: HWND) {
    if with(|st| st.on) == Some(on) {
        close_now();
    }
}

/// Close the panel, or end its closing, without an animation: the bar has its own ground back.
pub fn close_now() {
    hide();
    if let Some(h) = with(|st| {
        st.fade = Fade::default();
        st.hwnd
    }) {
        // SAFETY: plain calls about our own window.
        unsafe {
            let _ = KillTimer(Some(h), TIMER_FADE);
            let _ = KillTimer(Some(h), TIMER_GLIDE);
            let _ = ShowWindow(h, SW_HIDE);
        }
        join_bar();
    }
}

/// Drop the Direct2D objects before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    ST.with(|s| s.borrow_mut().take());
}

/// Back into the bar, or fade out; the keyboard goes back at once to the window that had it.
pub fn hide() {
    let Some((h, on, prev, fade, ms)) = with(|st| {
        st.kind.take()?;
        st.dragging = false;
        st.fade.pace();
        let ms = if st.bar.animate { IN_MS } else { 0.0 };
        Some((st.hwnd, st.on, st.prev_fg, st.fade, st.bar.joined_panels.then_some(ms)))
    })
    .flatten() else {
        return;
    };
    unsafe {
        let _ = KillTimer(Some(h), TIMER_REFRESH);
        let _ = KillTimer(Some(h), TIMER_LEAVE);
        let _ = ReleaseCapture();
    }
    dashboard::left();
    crate::ui::bar::set_open_menu(on, None);
    let fade = match ms {
        Some(ms) => fade.close_in(h, TIMER_FADE, ms, prev),
        None => fade.close(h, TIMER_FADE, prev),
    };
    with(|st| st.fade = fade);
    // (Hidden at once if no window takes the keyboard back.)
    join_bar();
}

/// Rebuild the rows (data changed) and resize if needed.
fn refresh() {
    let Some(kind) = open_kind().filter(|k| !k.is_menu()) else {
        return;
    };
    let rows = build(kind);
    with(|st| st.rows = rows);
    lay(false);
    crate::ui::bar::refresh_soon();
}

/// Its rows changed: go to the place they take, little by little (`glide`) or at once.
fn lay(glide: bool) {
    let Some((h, glides, waits, moves)) = with(|st| {
        st.fit();
        let at = |r: Rect| (r.x, r.y, r.w);
        let moves = st.goal != st.placed;
        // (On its way already: there instead.)
        let glides = st.glide.waits || glide && st.glides();
        // Another tab of the dashboard, in the same place: its tabs stay, and what is below fades in
        // by itself. So does the list of the windows when one comes or goes. The window has its new
        // height at once, only the ground goes to it.
        let same = matches!(st.kind, Some(Kind::Dashboard | Kind::Windows));
        let stays = !st.glide.waits && same && at(st.goal) == at(st.placed);
        if glides && stays {
            st.glide.stretch(st.goal);
        } else if glides {
            st.glide.to(st.goal);
        } else if moves {
            st.glide = Glide::at(st.goal);
        }
        (st.hwnd, glides, st.glide.waits, moves)
    }) else {
        return;
    };
    if glides {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(Some(h), TIMER_GLIDE, 15, None) };
    } else if moves {
        // (Waits for the screen: the ground would stop on its way.)
        blank();
    }
    if !waits {
        settle();
        join_bar();
    }
}

/// The window goes to the place of its rows, which are drawn there.
fn settle() {
    let Some((h, r, moves)) = with(|st| (st.hwnd, st.goal, std::mem::replace(&mut st.placed, st.goal) != st.goal))
    else {
        return;
    };
    // SAFETY: plain calls about our own window, outside any borrow: it paints.
    unsafe {
        if moves {
            let _ = SetWindowPos(h, None, r.x, r.y, r.w, r.h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let _ = InvalidateRect(Some(h), None, false);
        // (Now, for the lines under the mouse to be known.)
        let _ = UpdateWindow(h);
    }
    if with(|st| std::mem::take(&mut st.by_mouse)) == Some(true) {
        point_at_mouse();
    }
}

/// Show the last of the menus open, scrolled by `scroll`, its line `at` highlighted; the one under
/// the mouse if there is one there and it was opened with it (`mouse`).
fn show_level(at: Option<usize>, scroll: f32, mouse: bool) {
    with(|st| {
        st.rows = menu_rows(&st.levels);
        (st.scroll, st.by_mouse) = (scroll, mouse);
        st.hover = at.filter(|i| *i < st.rows.len()).map(Hit::Item);
    });
    lay(true);
}

/// The open windows are now those of `list`, for the windows panel to open, or to show if it is.
pub fn update_windows(list: WindowList) {
    if !window_list::set(list) || open_kind() != Some(Kind::Windows) {
        return;
    }
    let under_mouse = match mouse_hit() {
        Some(Hit::Item(i) | Hit::Button(i, _)) => Some(i),
        _ => None,
    };
    let moves = with(|st| {
        let mut was = st.line();
        let window = was.and_then(|i| st.rows.get(i)?.window());
        // On the line under the mouse, whichever it is now, or on the same one chosen with the keys.
        st.by_mouse |= was.is_some() && was == under_mouse;
        // (The window whose menu is open is gone: back to the list.)
        if matches!(st.levels.last(), Some(Level { source: Source::Window(id), .. }) if !window_list::has(*id)) {
            st.levels.truncate(1);
            (st.scroll, was) = (st.levels[0].scroll, None);
        }
        st.rows = menu_rows(&st.levels);
        let line = was.and_then(|i| window_list::same_line(&st.rows, window, i));
        st.hover = line.map(|i| match st.hover {
            // (Still on its button: it does not go out for an image.)
            Some(Hit::Button(_, cmd)) if st.rows[i].window() == window => Hit::Button(i, cmd),
            _ => Hit::Item(i),
        });
        st.fit();
        st.glide.waits || st.goal != st.placed
    });
    // (Often a title alone: nothing moves for it.)
    if moves == Some(true) {
        lay(true);
    } else {
        settle();
    }
}

/// The monitor whose windows are listed, while they are.
pub fn windows_monitor() -> Option<usize> {
    open_kind()
        .filter(|k| *k == Kind::Windows)
        .map(|_| window_list::monitor())
}

/// The window the keyboard goes to once the panel closes.
pub fn focus_on_close(w: crate::sys::win::Win) {
    with(|st| st.prev_fg = w.hwnd());
}

/// What the dashboard shows was read again, on another thread.
fn read_again() {
    let h = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    // SAFETY: a message to our own window.
    unsafe {
        let _ = PostMessageW(Some(h), WM_PANEL_READ, WPARAM(0), LPARAM(0));
    }
}

/// Show another tab of the dashboard.
fn show_tab(tab: dashboard::Tab) {
    if !dashboard::show(tab) {
        return;
    }
    let rows = build(Kind::Dashboard);
    with(|st| (st.rows, st.hover, st.by_mouse) = (rows, None, true));
    lay(true);
}

/// Go `by` months further in the dashboard's calendar (0: back to this one).
fn turn_month(by: i64) {
    if dashboard::turn(by) {
        refresh();
    }
}

/// A key pressed in the dashboard, by its virtual code.
fn dashboard_key(vk: usize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    match VIRTUAL_KEY(vk as u16) {
        VK_LEFT => show_tab(dashboard::next(-1)),
        VK_RIGHT => show_tab(dashboard::next(1)),
        VK_UP | VK_PRIOR => turn_month(-1),
        VK_DOWN | VK_NEXT => turn_month(1),
        VK_HOME => turn_month(0),
        VK_ESCAPE => hide(),
        _ => {}
    }
}

/// Highlight what is under the mouse, once what is there has changed.
fn point_at_mouse() {
    set_hover(mouse_hit());
}

/// What is under the mouse.
fn mouse_hit() -> Option<Hit> {
    let h = with(|st| st.hwnd)?;
    let mut pt = POINT::default();
    // SAFETY: plain calls about our own window, filling a local struct.
    let inside =
        unsafe { GetCursorPos(&mut pt).is_ok() && windows::Win32::Graphics::Gdi::ScreenToClient(h, &mut pt).as_bool() };
    let (x, y) = with(|st| st.origin).unwrap_or_default();
    hit_at(pt.x as f32 - x, pt.y as f32 - y).filter(|_| inside)
}

fn set_hover(hit: Option<Hit>) {
    let h = with(|st| (std::mem::replace(&mut st.hover, hit.clone()) != hit).then_some(st.hwnd)).flatten();
    if let Some(h) = h {
        // SAFETY: a plain call on our own window.
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

/// Highlight line `i` of the menu, scrolled to if needed.
fn point_at_line(i: Option<usize>) {
    let Some(i) = i else { return };
    if let Some(h) = with(|st| {
        st.reveal(i);
        st.hover = Some(Hit::Item(i));
        st.hwnd
    }) {
        // SAFETY: a plain call on our own window.
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

/// Scroll the menu by `dy` pixels (at 100 %).
fn scroll_menu(dy: f32) {
    let Some(h) = with(|st| {
        let to = (st.scroll + dy).clamp(0.0, st.hidden());
        (std::mem::replace(&mut st.scroll, to) != to).then_some(st.hwnd)
    })
    .flatten() else {
        return;
    };
    // SAFETY: plain calls on our own window, outside any borrow: it paints.
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
        let _ = UpdateWindow(h);
    }
    point_at_mouse();
}

/// Do what line `i` of the menu is for, chosen with the mouse (`mouse`) or a key.
fn choose(i: usize, mouse: bool) {
    enum Do {
        Back,
        Open(Level),
        Run(HWND, Action),
        Window(u64, WindowCmd),
        ShowWindow(u64),
        ShowWorkspace(usize),
    }
    let what = with(|st| match st.rows.get(i)? {
        Row::Back(_) => Some(Do::Back),
        Row::Item { label, then, .. } => match then.clone()? {
            Then::Run(action) => Some(Do::Run(st.on, action)),
            Then::Open(source) => Some(Do::Open(Level {
                title: label.clone(),
                source,
                at: 0,
                scroll: 0.0,
            })),
            Then::Window(id, cmd) => Some(Do::Window(id, cmd)),
        },
        Row::Windows(window_list::Line::Window { window, .. }) => Some(Do::ShowWindow(window.id)),
        Row::Windows(window_list::Line::Space { number, .. }) => Some(Do::ShowWorkspace(*number)),
        _ => None,
    })
    .flatten();
    match what {
        Some(Do::Back) => go_back(mouse),
        Some(Do::Open(level)) => open_level(i, level, mouse),
        Some(Do::Run(on, action)) => {
            // The keyboard goes back first: an action is for the window that had it.
            hide();
            crate::ui::bar::menu_chosen(on, action);
        }
        // Back to the list, which shows what it did.
        Some(Do::Window(id, cmd)) => {
            crate::ui::bar::window_chosen(id, cmd);
            go_back(mouse);
        }
        Some(Do::ShowWindow(id)) => {
            hide();
            crate::ui::bar::show_window(id);
        }
        Some(Do::ShowWorkspace(number)) => {
            hide();
            crate::ui::bar::show_workspace(window_list::monitor(), number);
        }
        None => {}
    }
}

/// Open menu `level` from line `i` of the one shown.
fn open_level(i: usize, level: Level, mouse: bool) {
    with(|st| {
        if let Some(from) = st.levels.last_mut() {
            (from.at, from.scroll) = (i, st.scroll);
        }
        st.levels.push(level);
    });
    // (Its first line, after its title and a separator.)
    show_level((!mouse).then_some(2), 0.0, mouse);
}

/// Line `i` is a window's: open the menu of what can be done with it.
fn open_window_menu(i: usize, mouse: bool) {
    let Some(id) = with(|st| st.rows.get(i)?.window()).flatten() else {
        return;
    };
    let level = Level {
        title: window_list::menu_title(id),
        source: Source::Window(id),
        at: 0,
        scroll: 0.0,
    };
    open_level(i, level, mouse);
}

/// Line `i` is a window's: do `cmd` with it.
fn window_cmd(i: usize, cmd: WindowCmd) {
    if let Some(id) = with(|st| st.rows.get(i)?.window()).flatten() {
        crate::ui::bar::window_chosen(id, cmd);
    }
}

/// From a submenu back to the menu it is in, on its line there.
fn go_back(mouse: bool) {
    let from = with(|st| {
        st.levels.pop();
        st.levels.last().map(|l| (l.at, l.scroll))
    })
    .flatten();
    if let Some((at, scroll)) = from {
        show_level(Some(at), scroll, mouse);
    }
}

/// A key pressed in a menu, by its virtual code.
fn menu_key(vk: usize) {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let Some((kind, on, line, deep, menus)) = with(|st| {
        let (deep, menus) = (st.levels.len() > 1, st.bar.menus.len());
        (st.kind, st.on, st.line(), deep, menus)
    }) else {
        return;
    };
    if let Some(i) = line.filter(|i| with(|st| st.rows[*i].window().is_some()) == Some(true)) {
        match VIRTUAL_KEY(vk as u16) {
            VK_DELETE => return window_cmd(i, WindowCmd::Close),
            VK_RIGHT | VK_APPS => return open_window_menu(i, false),
            _ => {}
        }
    }
    let opens = with(|st| {
        matches!(
            line.map(|i| &st.rows[i]),
            Some(Row::Item {
                then: Some(Then::Open(_)),
                ..
            })
        )
    });
    let go = |from: Option<usize>, down: bool| point_at_line(with(|st| next_line(&st.rows, from, down)).flatten());
    // The next menu of the bar, or the one before.
    let turn = |by: usize| {
        if let Some(Kind::Menu(i)) = kind {
            crate::ui::bar::show_menu(on, (i + by) % menus.max(1));
        }
    };
    match (VIRTUAL_KEY(vk as u16), line) {
        (VK_DOWN, _) => go(line, true),
        (VK_UP, _) => go(line, false),
        (VK_HOME, _) => go(None, true),
        (VK_END, _) => go(None, false),
        (VK_RETURN, Some(i)) => choose(i, false),
        (VK_RIGHT, Some(i)) if opens == Some(true) => choose(i, false),
        (VK_LEFT | VK_BACK | VK_ESCAPE, _) if deep => go_back(false),
        (VK_ESCAPE, _) => hide(),
        (VK_RIGHT, _) => turn(1),
        (VK_LEFT, _) => turn(menus.saturating_sub(1)),
        _ => {}
    }
}

/// The sound panel's slider follows the volume changed elsewhere (keys, mixer).
fn refresh_level() {
    let Some((level, muted)) = crate::sys::audio::state() else {
        return;
    };
    let h = with(|st| {
        for row in &mut st.rows {
            if let Row::Slider { level: l, muted: m } = row {
                (*l, *m) = (level, muted);
            }
        }
        st.hwnd
    });
    if let Some(h) = h {
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

fn hit_at(x: f32, y: f32) -> Option<Hit> {
    with(|st| {
        // (Those are the former panel's until its own rows are drawn.)
        let hits = if st.glide.waits { &[][..] } else { &st.hits };
        hits.iter()
            .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
            .map(|(_, h)| h.clone())
    })
    .flatten()
}

/// The application whose volume the slider sets, in the mini player; None: the master volume.
fn media_app() -> Option<String> {
    with(|st| {
        st.rows.iter().find_map(|r| match r {
            Row::Player(m, _) => Some(m.app.clone()),
            _ => None,
        })
    })
    .flatten()
}

/// Slider dragged or clicked: only the slider changes (no `refresh`, which lists the audio
/// devices again, on every mouse move).
fn set_from_x(x: f32) {
    let Some((h, level)) = with(|st| {
        let (x0, x1) = st.track;
        if x1 <= x0 {
            return None;
        }
        let level = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        for row in &mut st.rows {
            // `audio::set` and `set_app` unmute.
            match row {
                Row::Slider { level: l, muted } | Row::Player(_, Some((l, muted))) => (*l, *muted) = (level, false),
                Row::Brightness(l) => *l = level,
                _ => {}
            }
        }
        Some((st.hwnd, level))
    })
    .flatten() else {
        return;
    };
    match media_app() {
        _ if open_kind() == Some(Kind::Power) => power::set_brightness(level),
        Some(app) => crate::sys::audio::set_app(&app, level),
        None => crate::sys::audio::set(level),
    }
    unsafe {
        let _ = InvalidateRect(Some(h), None, false);
    }
    crate::ui::bar::refresh_soon();
}

/// A menu is open.
fn in_menu() -> bool {
    open_kind().is_some_and(Kind::is_menu)
}

/// Where the mouse is in what is drawn.
fn lparam_xy(lp: LPARAM) -> (f32, f32) {
    let (x, y) = with(|st| st.origin).unwrap_or_default();
    (
        (lp.0 & 0xFFFF) as i16 as f32 - x,
        ((lp.0 >> 16) & 0xFFFF) as i16 as f32 - y,
    )
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint();
            let _ = EndPaint(h, &ps);
            join_bar();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        // On its way out, it takes no click (on "Shut down"...).
        WM_NCHITTEST if open_kind().is_none() => LRESULT(HTTRANSPARENT as isize),
        WM_TIMER if wp.0 == TIMER_GLIDE => {
            glide(h);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_EASE => {
            // (Drawn again as long as something moves: it asks for the next one.)
            let _ = KillTimer(Some(h), TIMER_EASE);
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FADE => {
            let fade = with(|st| {
                st.fade.pace();
                st.fade
            });
            if let Some(fade) = fade {
                fade.tick(h, TIMER_FADE);
            }
            join_bar();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_xy(lp);
            match hit_at(x, y) {
                Some(Hit::Slider) => {
                    with(|st| st.dragging = true);
                    SetCapture(h);
                    set_from_x(x);
                }
                Some(Hit::Mute) => {
                    match media_app() {
                        Some(app) => crate::sys::audio::toggle_app_mute(&app),
                        None => crate::sys::audio::toggle_mute(),
                    }
                    refresh();
                }
                Some(Hit::Device(id)) => {
                    if !crate::sys::audio::set_default(&id) {
                        tracing::warn!("panel: cannot switch the output device");
                    }
                    refresh();
                }
                Some(Hit::Mode(mode)) => {
                    power::set_mode(power::state().is_none_or(|b| b.plugged()), mode);
                    refresh();
                }
                Some(Hit::Awake) => {
                    power::toggle_awake();
                    refresh();
                }
                Some(Hit::Open(uri)) => {
                    hide();
                    crate::ui::bar::open_uri(uri);
                }
                Some(c @ (Hit::Toggle | Hit::Previous | Hit::Next)) => {
                    match c {
                        Hit::Toggle => crate::sys::media::toggle(),
                        Hit::Previous => crate::sys::media::previous(),
                        _ => crate::sys::media::next(),
                    }
                    // Shown as soon as the application reports it.
                    let _ = SetTimer(Some(h), TIMER_REFRESH, 300, None);
                }
                Some(Hit::App) => {
                    hide();
                    crate::sys::media::show_app();
                }
                Some(Hit::System(sys)) => {
                    hide();
                    sys.run();
                }
                Some(Hit::Tab(tab)) => show_tab(tab),
                Some(Hit::Month(by)) => turn_month(by),
                Some(Hit::Sort(by)) => {
                    dashboard::sort(by);
                    refresh();
                }
                Some(Hit::Window(id)) => {
                    hide();
                    crate::ui::bar::show_window(id);
                }
                // Once released, as in any menu.
                Some(Hit::Item(_) | Hit::Button(..)) | None => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            // For it to tell when the mouse leaves.
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            // The line chosen with the keys stays while the mouse rests.
            if !mouse_moved() && in_menu() {
                return LRESULT(0);
            }
            let (x, y) = lparam_xy(lp);
            if with(|st| st.dragging) == Some(true) {
                set_from_x(x);
            } else {
                set_hover(hit_at(x, y));
            }
            LRESULT(0)
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            // (Not when it is another window that comes under the mouse.)
            if with(|st| st.dragging) != Some(true) && (mouse_moved() || !in_menu()) {
                set_hover(None);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = lparam_xy(lp);
            match hit_at(x, y) {
                Some(Hit::Item(i)) => {
                    choose(i, true);
                    return LRESULT(0);
                }
                Some(Hit::Button(i, cmd)) => {
                    if window_list::steady() {
                        window_cmd(i, cmd);
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
            if with(|st| std::mem::replace(&mut st.dragging, false)) == Some(true) {
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        // A window of the list: what can be done with it, or close it.
        WM_RBUTTONUP | WM_MBUTTONUP if in_menu() => {
            let (x, y) = lparam_xy(lp);
            if let Some(Hit::Item(i) | Hit::Button(i, _)) = hit_at(x, y) {
                if msg == WM_RBUTTONUP {
                    open_window_menu(i, true);
                } else if window_list::steady() {
                    window_cmd(i, WindowCmd::Close);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
            let step = if delta > 0 { 0.02 } else { -0.02 };
            match open_kind() {
                Some(Kind::Volume) => crate::sys::audio::step(step),
                Some(Kind::Power) => power::step_brightness(delta as f32 / WHEEL_DELTA as f32),
                Some(Kind::Media) => match media_app() {
                    Some(app) => crate::sys::audio::step_app(&app, step),
                    None => return LRESULT(0),
                },
                Some(Kind::Dashboard) => {
                    match dashboard::wheel(delta.into()) {
                        0 => {}
                        by => turn_month(by),
                    }
                    return LRESULT(0);
                }
                Some(k) if k.is_menu() => {
                    // Three lines a notch.
                    scroll_menu(-3.0 * 32.0 * delta as f32 / WHEEL_DELTA as f32);
                    return LRESULT(0);
                }
                _ => return LRESULT(0),
            }
            refresh();
            LRESULT(0)
        }
        WM_KEYDOWN if in_menu() => {
            menu_key(wp.0);
            LRESULT(0)
        }
        WM_KEYDOWN if open_kind() == Some(Kind::Dashboard) => {
            dashboard_key(wp.0);
            LRESULT(0)
        }
        WM_CHAR if in_menu() => {
            if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                let line = with(|st| line_with(&st.rows, st.line(), c));
                point_at_line(line.flatten());
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            const VK_ESCAPE: usize = 0x1B;
            const VK_LEFT: usize = 0x25;
            const VK_UP: usize = 0x26;
            const VK_RIGHT: usize = 0x27;
            const VK_DOWN: usize = 0x28;
            match wp.0 {
                VK_ESCAPE => hide(),
                VK_UP | VK_RIGHT | VK_DOWN | VK_LEFT if open_kind() == Some(Kind::Volume) => {
                    crate::sys::audio::step(if matches!(wp.0, VK_UP | VK_RIGHT) { 0.02 } else { -0.02 });
                    refresh();
                }
                VK_UP | VK_RIGHT | VK_DOWN | VK_LEFT if open_kind() == Some(Kind::Power) => {
                    power::step_brightness(if matches!(wp.0, VK_UP | VK_RIGHT) { 1.0 } else { -1.0 });
                    refresh();
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let _ = PostMessageW(Some(h), WM_PANEL_HIDE, WPARAM(0), LPARAM(0));
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_PANEL_READ => {
            if open_kind() == Some(Kind::Dashboard) {
                refresh();
            }
            LRESULT(0)
        }
        WM_PANEL_HIDE => {
            if GetForegroundWindow() != h && with(|st| st.dragging) != Some(true) {
                hide();
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_LEAVE => {
            check_away();
            LRESULT(0)
        }
        WM_TIMER => {
            // Sound: only the level, cheap; the devices (slow to list, Bluetooth) are listed on
            // opening and after a click.
            match open_kind() {
                Some(Kind::Volume) => refresh_level(),
                Some(Kind::Media) => {
                    refresh();
                    // Back to its pace after the quick one following a click.
                    let _ = SetTimer(Some(h), TIMER_REFRESH, PLAYER_MS, None);
                }
                _ => refresh(),
            }
            LRESULT(0)
        }
        // A hover panel never takes the activation: the window under it keeps the keyboard.
        WM_MOUSEACTIVATE if with(|st| st.keep.is_some()) == Some(true) => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────────

fn make_gfx(dw: &IDWriteFactory, font: &str, scale: f32) -> Option<Gfx> {
    let format =
        |family: &str, weight: DWRITE_FONT_WEIGHT, size: f32| gfx::text_format(dw, family, weight, size * scale, true);
    Some(Gfx {
        big: format(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 30.0)?,
        figure: format(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 22.0)?,
        header: format(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
        text: format(font, DWRITE_FONT_WEIGHT_NORMAL, 13.5)?,
        small: format(font, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
        glyph: format(gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 16.0)?,
        button: format(gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 10.0)?,
    })
}

/// The shared canvas, plus what the panel draws often: icon glyphs and right-aligned text.
struct Painter<'a> {
    canvas: Canvas<'a>,
    glyph_format: &'a IDWriteTextFormat,
}

impl<'a> std::ops::Deref for Painter<'a> {
    type Target = Canvas<'a>;
    fn deref(&self) -> &Canvas<'a> {
        &self.canvas
    }
}

impl Painter<'_> {
    /// The same, for what is drawn at `opacity` times its own.
    fn faded(&self, opacity: f32) -> Painter<'_> {
        Painter {
            canvas: self.canvas.faded(opacity),
            glyph_format: self.glyph_format,
        }
    }

    /// Text right-aligned on `right`, vertically centred on `cy`; returns its width.
    fn text_right(&self, text: &str, format: &IDWriteTextFormat, right: f32, cy: f32, rgb: u32, alpha: f32) -> f32 {
        let Some((_, metrics)) = self.layout(text, format, 1000.0) else {
            return 0.0;
        };
        let width = metrics.widthIncludingTrailingWhitespace;
        self.text_centered(text, format, (right - width, cy), 1000.0, rgb, alpha)
    }

    /// Text centred on `at`, at most `max_width` wide.
    fn text_mid(&self, text: &str, format: &IDWriteTextFormat, at: (f32, f32), max_width: f32, rgb: u32, alpha: f32) {
        if let Some((layout, metrics)) = self.layout(text, format, max_width) {
            let left = at.0 - metrics.widthIncludingTrailingWhitespace.min(max_width) / 2.0;
            let top = (at.1 - metrics.height / 2.0).round();
            self.draw_text(&layout, (left, top), rgb, alpha);
        }
    }

    /// Icon glyph centred in a `size` box at (x, cy); `back` dimmed behind it.
    fn glyph(&self, front: char, back: Option<char>, x: f32, cy: f32, size: f32, rgb: u32) {
        let layers = back
            .filter(|b| *b != front)
            .map(|b| (b, 0.3))
            .into_iter()
            .chain(std::iter::once((front, 1.0)));
        for (ch, alpha) in layers {
            let ch = ch.to_string();
            if let Some((_, metrics)) = self.layout(&ch, self.glyph_format, size) {
                let left = (x + (size - metrics.width) / 2.0).round();
                self.text_centered(&ch, self.glyph_format, (left, cy), size, rgb, alpha);
            }
        }
    }
}

fn paint() {
    with(|st| {
        let joined = st.bar.joined_panels;
        // (Closed, it is still seen on its way back into the bar.)
        if st.kind.is_none() && !joined {
            return;
        }
        // (Its rows are drawn once the former panel's have faded out.)
        if st.glide.waits {
            return;
        }
        let look = if joined {
            Look::default()
        } else {
            Look::new(&st.bar, st.bar.panels, false)
        };
        let surface = Surface::ensure(&mut st.gfx, st.scale, &st.bar.font, make_gfx);
        let Some((rt, _)) = surface.and_then(|g| g.target(st.hwnd, (st.goal.w, st.goal.h), look)) else {
            return;
        };
        let Some(mut g) = st.gfx.take() else { return };
        if !g.show(unsafe { draw(st, &rt, &g) }) {
            // Device lost (sleep, driver update): recreated and drawn again right away.
            let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
        }
        st.gfx = Some(g);
        if st.kind == Some(Kind::Dashboard) && dashboard::moves() {
            // SAFETY: a timer on our own window.
            unsafe { SetTimer(Some(st.hwnd), TIMER_EASE, 15, None) };
        }
    });
}

/// The volume or brightness row: glyph (the mute button of the volume), track, thumb and percentage.
struct SliderRow {
    /// The glyph, and the one dimmed behind it.
    glyph: (char, Option<char>),
    level: f32,
    muted: bool,
    /// The glyph is a mute button.
    mute: bool,
    mute_hovered: bool,
    thumb_hovered: bool,
}

impl SliderRow {
    /// Draw it in the row centred on `cy`, from `x` to `right`. Returns the track (x0, x1)
    /// and the clickable areas.
    fn draw(
        &self,
        p: &Painter,
        g: &Gfx,
        c: &BarConfig,
        (x, cy, right): (f32, f32, f32),
        s: f32,
    ) -> ((f32, f32), Vec<(D2D_RECT_F, Hit)>) {
        let mut hits = Vec::new();
        let button = gfx::rect(x - 4.0 * s, cy - 18.0 * s, x + 32.0 * s, cy + 18.0 * s);
        if self.mute_hovered {
            p.fill(button, 6.0 * s, c.text, 0.09);
        }
        let (front, back) = self.glyph;
        let text_color = if self.muted { c.dim } else { c.text };
        p.glyph(front, back, x - 4.0 * s, cy, 36.0 * s, text_color);
        if self.mute {
            hits.push((button, Hit::Mute));
        }

        // Percentage on the right, track and thumb in between.
        let percent = format!("{:.0} %", self.level * 100.0);
        let percent_w = p.text_right(&percent, &g.text, right, cy, text_color, 1.0);
        let (x0, x1) = (x + 46.0 * s, right - percent_w - 16.0 * s);
        let thickness = 4.0 * s;
        let track = |to: f32| gfx::rect(x0, cy - thickness / 2.0, to, cy + thickness / 2.0);
        p.fill(track(x1), thickness / 2.0, c.text, 0.22);
        let thumb_x = x0 + (x1 - x0) * self.level.clamp(0.0, 1.0);
        let fill_color = if self.muted { c.dim } else { c.accent };
        p.fill(track(thumb_x), thickness / 2.0, fill_color, 1.0);
        p.fill_circle((thumb_x, cy), 9.0 * s, c.background, 1.0);
        let thumb_radius = if self.thumb_hovered { 6.0 } else { 5.0 } * s;
        p.fill_circle((thumb_x, cy), thumb_radius, fill_color, 1.0);
        let grab = gfx::rect(x0 - 8.0 * s, cy - 14.0 * s, x1 + 8.0 * s, cy + 14.0 * s);
        hits.push((grab, Hit::Slider));
        ((x0, x1), hits)
    }
}

/// "1:05", "1:02:03".
fn clock(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// The mini player: cover, title, artist and album, the application, the progress with its
/// times, and the previous / play-pause / next buttons.
struct Player<'a> {
    media: &'a crate::sys::media::Media,
    volume: Option<(f32, bool)>,
    hover: Option<&'a Hit>,
    dragging: bool,
}

impl Player<'_> {
    /// Draw it in the row starting at `top`, from `x` to `right`; returns the volume's track
    /// (x0, x1) and the clickable areas.
    fn draw(
        &self,
        p: &Painter,
        g: &Gfx,
        c: &BarConfig,
        (x, top, right): (f32, f32, f32),
        s: f32,
    ) -> (Option<(f32, f32)>, Hits) {
        let m = self.media;
        let hovered = |h: &Hit| self.hover == Some(h);
        let mut hits = Vec::new();
        let top = top + 6.0 * s;

        // Cover (a note on a tile without one).
        let cs = 72.0 * s;
        let cover = gfx::rect(x, top, x + cs, top + cs);
        let size = crate::sys::media::ART_BIG;
        match m.art_big.as_ref().and_then(|px| gfx::bitmap(&p.rt, size, px)) {
            // SAFETY: drawing a bitmap of this render target.
            Some(b) => unsafe {
                p.rt.DrawBitmap(&b, Some(&cover), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None)
            },
            None => {
                p.fill(cover, 10.0 * s, c.text, 0.08);
                p.glyph(glyph::MUSIC, None, x, top + cs / 2.0, cs, c.dim);
            }
        }

        // Title, artist — album, and the application (a button that shows it).
        let tx = x + cs + 14.0 * s;
        let tw = right - tx;
        p.text_centered(&m.title, &g.header, (tx, top + 12.0 * s), tw, c.text, 1.0);
        let by = [m.artist.trim(), m.album.trim()]
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" — ");
        p.text_centered(&by, &g.small, (tx, top + 32.0 * s), tw, c.dim, 1.0);
        // The application's volume, small, on the right of its row: speaker (mute) and track.
        let cy = top + 58.0 * s;
        let mut track = None;
        let mut vol_w = 0.0;
        if let Some((level, muted)) = self.volume {
            let (x1, x0) = (right - 4.0 * s, right - 76.0 * s);
            vol_w = right - x0 + 30.0 * s;
            let button = gfx::rect(x0 - 28.0 * s, cy - 12.0 * s, x0 - 4.0 * s, cy + 12.0 * s);
            if hovered(&Hit::Mute) {
                p.fill(button, 6.0 * s, c.text, 0.09);
            }
            let (front, back) = if muted {
                (glyph::MUTE, None)
            } else {
                (glyph::volume(level), Some(glyph::VOLUME[3]))
            };
            let col = if muted { c.dim } else { c.text };
            p.glyph(front, back, x0 - 26.0 * s, cy, 20.0 * s, col);
            hits.push((button, Hit::Mute));
            let thick = 3.0 * s;
            let bar = |to: f32| gfx::rect(x0, cy - thick / 2.0, to, cy + thick / 2.0);
            p.fill(bar(x1), thick / 2.0, c.text, 0.22);
            let at = x0 + (x1 - x0) * level.clamp(0.0, 1.0);
            let fill = if muted { c.dim } else { c.accent };
            p.fill(bar(at), thick / 2.0, fill, 1.0);
            let on = self.dragging || hovered(&Hit::Slider);
            p.fill_circle((at, cy), if on { 5.5 } else { 4.5 } * s, fill, 1.0);
            hits.push((
                gfx::rect(x0 - 6.0 * s, cy - 10.0 * s, x1 + 6.0 * s, cy + 10.0 * s),
                Hit::Slider,
            ));
            track = Some((x0, x1));
        }
        let app = m.app_name();
        if !app.is_empty() {
            let tw = tw - vol_w;
            let label_w = p
                .layout(&app, &g.small, tw - 24.0 * s)
                .map_or(0.0, |(_, mt)| mt.widthIncludingTrailingWhitespace);
            let button = gfx::rect(tx - 6.0 * s, cy - 12.0 * s, tx + 26.0 * s + label_w, cy + 12.0 * s);
            let on = hovered(&Hit::App);
            if on {
                p.fill(button, 6.0 * s, c.text, 0.09);
            }
            let col = if on { c.text } else { c.dim };
            p.glyph(glyph::OPEN, None, tx - 2.0 * s, cy, 20.0 * s, col);
            p.text_centered(&app, &g.small, (tx + 22.0 * s, cy), tw - 24.0 * s, col, 1.0);
            hits.push((button, Hit::App));
        }

        // Progress, with the time played and the length.
        let py = top + cs + 18.0 * s;
        if let Some((pos, dur)) = m.times() {
            let thick = 4.0 * s;
            let track = |to: f32| gfx::rect(x, py - thick / 2.0, to, py + thick / 2.0);
            p.fill(track(right), thick / 2.0, c.text, 0.22);
            let fill = x + (right - x) * (pos / dur).clamp(0.0, 1.0) as f32;
            if fill - x >= 1.0 {
                p.fill(track(fill), thick / 2.0, c.accent, 1.0);
            }
            p.text_centered(&clock(pos), &g.small, (x, py + 16.0 * s), tw, c.dim, 1.0);
            p.text_right(&clock(dur), &g.small, right, py + 16.0 * s, c.dim, 1.0);
        }

        // Previous, play / pause (a disc of the accent), next.
        let cy = py + 50.0 * s;
        let cx = (x + right) / 2.0;
        let round = |at: f32, r: f32| gfx::rect(at - r, cy - r, at + r, cy + r);
        let play = if m.playing { glyph::PAUSE } else { glyph::PLAY };
        let r = 21.0 * s;
        p.fill_circle((cx, cy), r, c.accent, if hovered(&Hit::Toggle) { 0.85 } else { 1.0 });
        p.glyph(play, None, cx - r, cy, 2.0 * r, c.background);
        hits.push((round(cx, r), Hit::Toggle));
        for (dx, gl, hit) in [(-64.0, glyph::PREVIOUS, Hit::Previous), (64.0, glyph::NEXT, Hit::Next)] {
            let at = cx + dx * s;
            let r = 19.0 * s;
            if hovered(&hit) {
                p.fill_circle((at, cy), r, c.text, 0.09);
            }
            p.glyph(gl, None, at - r, cy, 2.0 * r, c.text);
            hits.push((round(at, r), hit));
        }
        (track, hits)
    }
}

/// The icon of `file`, `size` pixels wide; None while it loads, or nothing if it has none.
unsafe fn icon(p: &Painter, file: &str, size: f32) -> Option<Option<ID2D1Bitmap>> {
    let icon = crate::ui::launcher::icon_soon(file, size.round() as u32, || {
        let h = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
        let _ = InvalidateRect(Some(h), None, false);
    });
    icon.map(|icon| icon.and_then(|i| gfx::bitmap(&p.rt, i.size, &i.bgra)))
}

/// Draw `icon` around `center`.
unsafe fn draw_icon(p: &Painter, icon: &ID2D1Bitmap, center: (f32, f32)) {
    let d = icon.GetPixelSize().width as f32;
    let (left, top) = ((center.0 - d / 2.0).round(), (center.1 - d / 2.0).round());
    let to = gfx::rect(left, top, left + d, top + d);
    p.rt.DrawBitmap(
        icon,
        Some(&to),
        p.opacity(),
        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        None,
    );
}

/// A line of a menu, `row`, between x `at.0` and `at.2`, vertically centred on `at.1`.
unsafe fn draw_line(p: &Painter, g: &Gfx, c: &BarConfig, row: &Row, at: (f32, f32, f32), s: f32) {
    let (x, cy, right) = at;
    let text_x = x + (TEXT_X - PAD - 10.0) * s;
    let Row::Item {
        label,
        keys,
        icon,
        then,
    } = row
    else {
        if let Row::Back(title) = row {
            p.glyph(glyph::CHEVRON_LEFT, None, x, cy, 24.0 * s, c.dim);
            p.text_centered(title, &g.header, (text_x, cy), right - text_x, c.text, 1.0);
        }
        return;
    };
    match icon {
        Some(MenuIcon::Glyph(icon)) => p.glyph(*icon, None, x, cy, 24.0 * s, c.text),
        Some(MenuIcon::File(file)) => {
            if let Some(icon) = self::icon(p, file, MENU_ICON * s).flatten() {
                draw_icon(p, &icon, (x + 12.0 * s, cy));
            }
        }
        None => {}
    }
    let taken = match then {
        Some(Then::Open(_)) => {
            p.glyph(glyph::CHEVRON_RIGHT, None, right - CHEVRON * s, cy, CHEVRON * s, c.dim);
            (KEYS_GAP + CHEVRON) * s
        }
        _ if keys.is_empty() => 0.0,
        _ => KEYS_GAP * s + p.text_right(keys, &g.small, right, cy, c.dim, 1.0),
    };
    let alpha = if then.is_some() { 1.0 } else { 0.45 };
    p.text_centered(label, &g.text, (text_x, cy), right - text_x - taken, c.text, alpha);
}

/// Draw the panel, on its own ground unless it shares the bar's.
unsafe fn draw(st: &mut State, rt: &ID2D1RenderTarget, g: &Surface<Gfx>) -> bool {
    let s = g.scale;
    let c = st.bar.clone();
    let mut p = Painter {
        canvas: Canvas::new(rt.clone(), &g.dw),
        glyph_format: &g.glyph,
    };
    let side = sides(c.joined_panels, s) as f32;
    let (w, h) = (st.goal.w as f32 - 2.0 * side, st.goal.h as f32);
    rt.BeginDraw();
    rt.Clear(Some(&gfx::color(0, 0.0)));
    if !c.joined_panels {
        p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, c.background, c.panels.opacity);
    }
    st.origin.0 = side;
    rt.SetTransform(&Matrix3x2::translation(side, 0.0));
    let mut hits = Vec::new();
    let pad = PAD * s;
    let inner = |y: f32, rh: f32| gfx::rect(pad, y, w - pad, y + rh);
    // The lines of a menu too long for the screen go under its edges.
    let hidden = st.hidden();
    let view = gfx::rect(0.0, pad / 2.0, w, h - pad / 2.0);
    if hidden > 0.0 {
        rt.PushAxisAlignedClip(&view, D2D1_ANTIALIAS_MODE_ALIASED);
    }
    let names = window_list::names(&p, &g.text, s, &st.rows);
    let mut y = pad - (st.scroll * s).round();
    for (i, row) in st.rows.iter().enumerate() {
        let rh = row.height() * s;
        if y + rh < view.top || y > view.bottom {
            y += rh;
            continue;
        }
        let cy = y + rh / 2.0;
        let x = pad + 10.0 * s;
        match row {
            Row::Header(t) => {
                p.text_centered(t, &g.header, (x, cy), w - 2.0 * x, c.text, 1.0);
            }
            Row::Info {
                glyph,
                back,
                accent,
                warn,
                title,
                sub,
                right,
            } => {
                let icon_color = if *warn {
                    c.warning
                } else if *accent {
                    c.accent
                } else {
                    c.text
                };
                let icon_box = gfx::rect(x, cy - 16.0 * s, x + 32.0 * s, cy + 16.0 * s);
                p.fill(icon_box, 8.0 * s, if *accent { c.accent } else { c.text }, 0.08);
                p.glyph(*glyph, *back, x, cy, 32.0 * s, icon_color);
                let text_x = x + 44.0 * s;
                let right_w = if right.is_empty() {
                    0.0
                } else {
                    p.text_right(right, &g.small, w - x, cy, c.dim, 1.0) + 10.0 * s
                };
                let available = w - x - text_x - right_w;
                let sub_color = if *warn { c.warning } else { c.dim };
                p.text_centered(title, &g.text, (text_x, cy - 9.0 * s), available, c.text, 1.0);
                p.text_centered(sub, &g.small, (text_x, cy + 10.0 * s), available, sub_color, 1.0);
            }
            Row::Slider { .. } | Row::Brightness(_) => {
                let (level, muted, mute, glyph) = match row {
                    Row::Slider { level, muted: true } => (*level, true, true, (glyph::MUTE, None)),
                    // The speaker with as many waves as the level (all of them dimmed behind).
                    Row::Slider { level, .. } => (*level, false, true, (glyph::volume(*level), Some(glyph::VOLUME[3]))),
                    Row::Brightness(level) => (*level, false, false, (glyph::BRIGHTNESS, None)),
                    _ => unreachable!(),
                };
                let slider = SliderRow {
                    glyph,
                    level,
                    muted,
                    mute,
                    mute_hovered: st.hover == Some(Hit::Mute),
                    thumb_hovered: st.dragging || st.hover == Some(Hit::Slider),
                };
                let (track, slider_hits) = slider.draw(&p, g, &c, (x, cy, w - x), s);
                st.track = track;
                hits.extend(slider_hits);
            }
            Row::Label(t) => {
                p.text_centered(t, &g.small, (x, cy + 2.0 * s), w - 2.0 * x, c.dim, 1.0);
            }
            Row::Line {
                glyph,
                name,
                right,
                selected,
                hit,
            } => {
                let r = inner(y, rh);
                if hit.is_some() && st.hover == *hit {
                    p.fill(r, 6.0 * s, c.text, 0.07);
                }
                if *selected {
                    p.glyph(glyph::CHECK, None, x, cy, 24.0 * s, c.accent);
                } else {
                    p.glyph(*glyph, None, x, cy, 24.0 * s, c.dim);
                }
                let right_w = if right.is_empty() {
                    0.0
                } else {
                    p.text_right(right, &g.small, w - x, cy, c.dim, 1.0) + 10.0 * s
                };
                p.text_centered(
                    name,
                    &g.text,
                    (x + 34.0 * s, cy),
                    w - x - 34.0 * s - x - right_w,
                    c.text,
                    if *selected { 1.0 } else { 0.85 },
                );
                hits.extend(hit.clone().map(|hit| (r, hit)));
            }
            Row::Button { glyph: gl, label, hit } => {
                let r = inner(y, rh);
                if st.hover.as_ref() == Some(hit) {
                    p.fill(r, 6.0 * s, c.text, 0.07);
                }
                let glyph_color = if matches!(hit, Hit::System(_)) {
                    c.accent
                } else {
                    c.text
                };
                p.glyph(*gl, None, x, cy, 24.0 * s, glyph_color);
                p.text_centered(
                    label,
                    &g.text,
                    (x + 34.0 * s, cy),
                    w - x - 34.0 * s - 40.0 * s,
                    c.text,
                    1.0,
                );
                if matches!(hit, Hit::Open(_)) {
                    p.glyph(glyph::CHEVRON_RIGHT, None, w - x - 20.0 * s, cy, 20.0 * s, c.dim);
                }
                hits.push((r, hit.clone()));
            }
            Row::Profile { name, account, role } => {
                let r = inner(y, rh);
                let hit = Hit::Open("ms-settings:yourinfo");
                if st.hover.as_ref() == Some(&hit) {
                    p.fill(r, 6.0 * s, c.text, 0.07);
                }
                let px = (64.0 * s).round() as u32;
                let d = px as f32;
                let top = (cy - d / 2.0).round();
                let left = x.round();
                // An accent ring around the picture.
                p.fill_circle((left + d / 2.0, top + d / 2.0), d / 2.0 + 2.0 * s, c.accent, 1.0);
                match crate::sys::user::picture(px).and_then(|(_, b)| gfx::bitmap(&p.rt, px, &b)) {
                    Some(b) => p.rt.DrawBitmap(
                        &b,
                        Some(&gfx::rect(left, top, left + d, top + d)),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    ),
                    None => {
                        p.fill_circle((left + d / 2.0, cy), d / 2.0, c.text, 0.08);
                        p.glyph(glyph::PERSON, None, left, cy, d, c.dim);
                    }
                }
                let tx = left + d + 16.0 * s;
                let tw = w - x - tx;
                p.text_centered(name, &g.header, (tx, cy - 18.0 * s), tw, c.text, 1.0);
                p.text_centered(account, &g.small, (tx, cy + 1.0 * s), tw, c.dim, 1.0);
                p.text_centered(role, &g.small, (tx, cy + 18.0 * s), tw, c.dim, 1.0);
                hits.push((r, hit));
            }
            Row::Sep => {
                p.fill(gfx::rect(pad, cy, w - pad, cy + 1.0), 0.0, c.text, 0.08);
            }
            Row::Player(m, volume) => {
                let player = Player {
                    media: m,
                    volume: *volume,
                    hover: st.hover.as_ref(),
                    dragging: st.dragging,
                };
                let (track, player_hits) = player.draw(&p, g, &c, (x, y, w - x), s);
                if let Some(t) = track {
                    st.track = t;
                }
                hits.extend(player_hits);
            }
            Row::Dashboard(block) => {
                let pen = dashboard::Pen {
                    p: &p,
                    g,
                    c: &c,
                    hover: st.hover.as_ref(),
                    s,
                };
                hits.extend(block.draw(pen, (x, y, w - x)));
                // What is below the tabs comes in when another one is shown.
                if let Some(come) = block.leads(pen) {
                    p.canvas = p.canvas.faded(come);
                }
            }
            Row::Windows(line) => {
                let pen = dashboard::Pen {
                    p: &p,
                    g,
                    c: &c,
                    hover: st.hover.as_ref(),
                    s,
                };
                let seen = |r: D2D_RECT_F| gfx::rect(r.left, r.top.max(view.top), r.right, r.bottom.min(view.bottom));
                let line_hits = line.draw(pen, i, inner(y, rh), names);
                hits.extend(line_hits.into_iter().map(|(r, hit)| (seen(r), hit)));
            }
            Row::Item { .. } | Row::Back(_) => {
                let r = inner(y, rh);
                if row.chosen() {
                    if st.hover == Some(Hit::Item(i)) {
                        p.fill(r, 6.0 * s, c.text, 0.07);
                    }
                    let seen = gfx::rect(r.left, r.top.max(view.top), r.right, r.bottom.min(view.bottom));
                    hits.push((seen, Hit::Item(i)));
                }
                draw_line(&p, g, &c, row, (x, cy, w - x), s);
            }
        }
        y += rh;
    }
    if hidden > 0.0 {
        rt.PopAxisAlignedClip();
        // How far it is scrolled.
        let (room, thick) = (h - 2.0 * pad, 3.0 * s);
        let all = room + hidden * s;
        let top = pad + room * st.scroll * s / all;
        let right = w - 3.0 * s;
        let thumb = gfx::rect(right - thick, top, right, top + room * room / all);
        p.fill(thumb, thick / 2.0, c.text, 0.25);
    }
    st.hits = hits;
    rt.SetTransform(&Matrix3x2::identity());
    rt.EndDraw(None, None).is_ok()
}

#[cfg(test)]
#[test]
fn a_panel_stays_under_the_straight_part_of_its_bar() {
    let bar_rect = Rect::new(10, 5, 1900, 32);
    let mut bar = BarConfig::default();
    let at = |bar: &BarConfig, icon: (i32, i32)| place(364, icon, bar_rect, bar, 1.0);
    // Joined: against the bar, in the middle of its icon, clear of the round corners.
    assert_eq!(at(&bar, (990, 1010)), (818, 37));
    assert_eq!(at(&bar, (1880, 1904)), (1910 - 8 - 364, 37));
    assert_eq!(at(&bar, (12, 30)), (18, 37));
    // A bar against the screen's edges is straight all along.
    bar.margin = (0, 0);
    assert_eq!(at(&bar, (1880, 1904)), (1910 - 364, 37));
    // On its own: a little below.
    bar.joined_panels = false;
    assert_eq!(at(&bar, (1880, 1904)), (1910 - 6 - 364, 43));
    // Its ears have their room on both sides of the rows.
    let row = [Row::Sep];
    let (alone, joined) = (panel_size(&row, WIDTH, false, 1.5), panel_size(&row, WIDTH, true, 1.5));
    assert_eq!((joined.0 - alone.0, joined.1), (2 * 18, alone.1));
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    fn item(label: &str) -> Row {
        Row::Item {
            label: label.into(),
            keys: String::new(),
            icon: None,
            then: Some(Then::Open(Source::Wallpaper)),
        }
    }

    fn note(text: &str) -> Row {
        Row::Item {
            label: text.into(),
            keys: String::new(),
            icon: None,
            then: None,
        }
    }

    #[test]
    fn a_panel_glides_to_the_place_of_the_next() {
        let wait = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
        let (a, b, c) = (
            Rect::new(100, 40, 200, 300),
            Rect::new(400, 40, 260, 100),
            Rect::new(0, 40, 300, 500),
        );
        let mut glide = Glide::at(a);
        assert!(glide.done() && glide.ground() == (100, 200, 300.0) && glide.text() == 1.0);
        // The ground leaves at once, the window once the former text is gone.
        glide.to(b);
        assert!(!glide.done() && !glide.step() && glide.ground().0 < 250);
        wait(LEAVE_MS as u64 + 5);
        // (Hidden for a step first.)
        assert!(!glide.step() && glide.text() == 0.0 && !glide.done());
        // Elsewhere meanwhile: from where it is, without waiting again.
        let before = glide.ground();
        glide.to(c);
        let after = glide.ground();
        assert!(
            before.0 > 100 && (after.0 - before.0).abs() < 60,
            "{before:?} {after:?}"
        );
        assert!(glide.step() && glide.text() == 0.0);
        glide.text.set(1.0, COME_MS);
        assert!(!glide.step() && !glide.done());
        wait(GLIDE_MS as u64 + 5);
        assert!(glide.done() && glide.ground() == (0, 300, 500.0) && glide.text() == 1.0);
        // Taller in the same place: its text stays, and the window need not wait.
        let (mut glide, taller) = (Glide::at(a), Rect::new(100, 40, 200, 500));
        glide.stretch(taller);
        assert!(!glide.done() && !glide.waits && glide.text() == 1.0 && glide.ground().2 < 400.0);
        wait(GLIDE_MS as u64 + 5);
        assert!(!glide.step() && glide.done() && glide.ground() == (100, 200, 500.0));
    }

    #[test]
    fn the_arrows_go_from_line_to_line_round_the_ends() {
        let rows = [Row::Sep, item("a"), Row::Sep, note("-"), item("b")];
        assert_eq!(next_line(&rows, None, true), Some(1));
        assert_eq!(next_line(&rows, Some(1), true), Some(4));
        assert_eq!(next_line(&rows, Some(4), true), Some(1));
        assert_eq!(next_line(&rows, None, false), Some(4));
        assert_eq!(next_line(&rows, Some(4), false), Some(1));
        assert_eq!(next_line(&rows, Some(1), false), Some(4));
        // Nothing to choose, or nothing at all.
        assert_eq!(next_line(&[note("-"), Row::Sep], None, true), None);
        assert_eq!(next_line(&[], None, false), None);
    }

    #[test]
    fn a_letter_goes_to_the_next_line_that_begins_with_it() {
        let rows = [item("Services"), note("Son"), item("Éditeur"), item("système")];
        assert_eq!(line_with(&rows, None, 's'), Some(0));
        assert_eq!(line_with(&rows, Some(0), 'S'), Some(3));
        assert_eq!(line_with(&rows, Some(3), 's'), Some(0));
        assert_eq!(line_with(&rows, None, 'é'), Some(2));
        assert_eq!(line_with(&rows, None, 'x'), None);
        assert_eq!(line_with(&[], None, 'x'), None);
    }

    #[test]
    fn a_submenu_begins_with_the_way_back() {
        let level = |title: &str| Level {
            title: title.into(),
            source: Source::Wallpaper,
            at: 0,
            scroll: 0.0,
        };
        let one = menu_rows(&[level("")]);
        let two = menu_rows(&[level(""), level("Sub")]);
        assert_eq!(two.len(), one.len() + 2);
        assert!(matches!(&two[0], Row::Back(t) if t == "Sub"));
        // Its first line, chosen when it is opened with a key.
        assert!(matches!(two[1], Row::Sep) && two[2].chosen());
        assert!(menu_rows(&[]).is_empty());
    }
}
