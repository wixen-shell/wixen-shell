//! Small panels that open under a bar icon, in Wixen-Shell's style (translucent, bar colours):
//! network (connection, Internet, VPN, links to Windows' settings), sound (volume slider,
//! mute, output device), power (battery, brightness, power mode, screen kept on), the media mini
//! player (cover, progress, controls) and the user's (picture, names, role, lock / sleep / sign
//! out / restart / shut down). Windows' own flyouts open at its (hidden) taskbar's edge instead.
//!
//! Main thread; one panel at a time. A click on the same icon closes it, as does a click
//! anywhere else (the panel loses the activation) or Escape. The mini player opens on hover,
//! without taking the activation, and closes once the mouse has left it and its module.

use std::cell::RefCell;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::i18n::tr;
use crate::sys::net::Link;
use crate::sys::power::{self, Mode};
use crate::sys::win32;
use crate::ui::fade::{self, Fade};
use crate::ui::gfx::{self, glyph, Canvas, Surface};
use crate::ui::pane::{self, Look};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Network,
    Volume,
    Power,
    Media,
    User,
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
}

impl Row {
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
}

/// Clickable areas of a drawing.
type Hits = Vec<(D2D_RECT_F, Hit)>;

const WIDTH: f32 = 340.0;
const PAD: f32 = 8.0;
const CLASS: PCWSTR = w!("WixenPanel");
const WM_PANEL_HIDE: u32 = WM_APP + 80;
const TIMER_REFRESH: usize = 1;
/// Checks whether the mouse is still over the hover panel (or its module).
const TIMER_LEAVE: usize = 2;
const TIMER_FADE: usize = 3;
/// The mini player's refresh: its progress line moves.
const PLAYER_MS: u32 = 500;

struct Gfx {
    header: IDWriteTextFormat,
    text: IDWriteTextFormat,
    small: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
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
    size: (i32, i32),
    opened: Instant,
    /// Opened on hover: the screen rect (left, top, right, bottom) of its module down to the
    /// panel, where the mouse may go without closing it. None for a panel opened by a click.
    keep: Option<(i32, i32, i32, i32)>,
    /// Checks in a row that found the mouse away.
    away: u8,
    /// The window that had the keyboard before the panel.
    prev_fg: HWND,
    fade: Fade,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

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
    }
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

fn panel_size(rows: &[Row], scale: f32) -> (i32, i32) {
    let h: f32 = PAD * 2.0 + rows.iter().map(Row::height).sum::<f32>();
    ((WIDTH * scale).round() as i32, (h * scale).round() as i32)
}

/// Open `kind` under the icon spanning screen x `icon_span.0..icon_span.1` of the bar at screen
/// rect `bar_rect`; close it if it is already open.
pub fn toggle(kind: Kind, icon_span: (i32, i32), bar_rect: Rect, bar: &BarConfig, dpi: u32) {
    if open_kind() == Some(kind) {
        hide();
        return;
    }
    open(kind, icon_span, bar_rect, bar, dpi, false);
}

/// Open `kind` for the mouse hovering its module (see `toggle`), unless a panel is open.
pub fn hover(kind: Kind, icon_span: (i32, i32), bar_rect: Rect, bar: &BarConfig, dpi: u32) {
    if open_kind().is_none() {
        open(kind, icon_span, bar_rect, bar, dpi, true);
    }
}

fn open(kind: Kind, icon_span: (i32, i32), bar_rect: Rect, bar: &BarConfig, dpi: u32, hovered: bool) {
    let (bar_left, bar_right, bar_bottom) = (bar_rect.x, bar_rect.right(), bar_rect.bottom());
    if with(|_| ()).is_none() {
        win32::register_class(CLASS, Some(wndproc));
        let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell panel")) else {
            return;
        };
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
                size: (0, 0),
                opened: Instant::now(),
                keep: None,
                away: 0,
                prev_fg: HWND::default(),
                fade: Fade::default(),
            })
        });
        pane::style_window(h, true);
        fade::set_layered(h, true);
    }
    if kind == Kind::Network {
        crate::sys::net::refresh_now();
    }
    let rows = build(kind);
    // SAFETY: no arguments.
    let fg = unsafe { GetForegroundWindow() };
    let Some((h, x, y, w, hgt, fade)) = with(|st| {
        // (Another panel open: the window before it.)
        if fg != st.hwnd {
            st.prev_fg = fg;
        }
        st.bar = bar.clone();
        let scale = dpi as f32 / 96.0;
        st.scale = scale;
        st.kind = Some(kind);
        st.rows = rows;
        st.hover = None;
        st.dragging = false;
        st.opened = Instant::now();
        let (w, hgt) = panel_size(&st.rows, scale);
        st.size = (w, hgt);
        let cx = (icon_span.0 + icon_span.1) / 2;
        let x = (cx - w / 2).clamp(bar_left + 6, (bar_right - w - 6).max(bar_left + 6));
        let y = bar_bottom + (6.0 * scale) as i32;
        st.keep = hovered.then_some((icon_span.0, bar_rect.y, icon_span.1, y));
        st.away = 0;
        (st.hwnd, x, y, w, hgt, st.fade)
    }) else {
        return;
    };
    let refresh_ms = if kind == Kind::Media { PLAYER_MS } else { 1000 };
    let fade = fade.open(h, TIMER_FADE, fade::OPEN_MS, || win32::show_topmost(h, x, y, w, hgt));
    with(|st| st.fade = fade);
    unsafe {
        if hovered {
            let _ = SetTimer(Some(h), TIMER_LEAVE, 100, None);
        } else {
            crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
        }
        let _ = SetTimer(Some(h), TIMER_REFRESH, refresh_ms, None);
        let _ = InvalidateRect(Some(h), None, false);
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
/// Drop the Direct2D objects before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    ST.with(|s| s.borrow_mut().take());
}

/// Fade out; the keyboard goes back at once to the window that had it.
pub fn hide() {
    let Some((h, prev, fade)) = with(|st| {
        st.kind.take()?;
        st.dragging = false;
        Some((st.hwnd, st.prev_fg, st.fade))
    })
    .flatten() else {
        return;
    };
    unsafe {
        let _ = KillTimer(Some(h), TIMER_REFRESH);
        let _ = KillTimer(Some(h), TIMER_LEAVE);
        let _ = ReleaseCapture();
    }
    let fade = fade.close(h, TIMER_FADE, prev);
    with(|st| st.fade = fade);
}

/// Rebuild the rows (data changed) and resize if needed.
fn refresh() {
    let Some(kind) = open_kind() else { return };
    let rows = build(kind);
    let Some((h, size, changed)) = with(|st| {
        st.rows = rows;
        let size = panel_size(&st.rows, st.scale);
        let changed = size != st.size;
        st.size = size;
        (st.hwnd, size, changed)
    }) else {
        return;
    };
    unsafe {
        if changed {
            let _ = SetWindowPos(
                h,
                None,
                0,
                0,
                size.0,
                size.1,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let _ = InvalidateRect(Some(h), None, false);
    }
    crate::ui::bar::refresh_soon();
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
        st.hits
            .iter()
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

fn lparam_xy(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint();
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        // Fading out, it takes no click (on "Shut down"...).
        WM_NCHITTEST if open_kind().is_none() => LRESULT(HTTRANSPARENT as isize),
        WM_TIMER if wp.0 == TIMER_FADE => {
            if let Some(fade) = with(|st| st.fade) {
                fade.tick(h, TIMER_FADE);
            }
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
                None => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = lparam_xy(lp);
            if with(|st| st.dragging) == Some(true) {
                set_from_x(x);
            } else {
                let hit = hit_at(x, y);
                if with(|st| std::mem::replace(&mut st.hover, hit.clone()) != hit) == Some(true) {
                    let _ = InvalidateRect(Some(h), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if with(|st| std::mem::replace(&mut st.dragging, false)) == Some(true) {
                let _ = ReleaseCapture();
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
                _ => return LRESULT(0),
            }
            refresh();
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
        header: format(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
        text: format(font, DWRITE_FONT_WEIGHT_NORMAL, 13.5)?,
        small: format(font, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
        glyph: format(gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 16.0)?,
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
    /// Text right-aligned on `right`, vertically centred on `cy`; returns its width.
    fn text_right(&self, text: &str, format: &IDWriteTextFormat, right: f32, cy: f32, rgb: u32, alpha: f32) -> f32 {
        let Some((_, metrics)) = self.layout(text, format, 1000.0) else {
            return 0.0;
        };
        let width = metrics.widthIncludingTrailingWhitespace;
        self.text_centered(text, format, (right - width, cy), 1000.0, rgb, alpha)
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
        if st.kind.is_none() {
            return;
        }
        let surface = Surface::ensure(&mut st.gfx, st.scale, &st.bar.font, make_gfx);
        let look = Look::new(&st.bar, st.bar.panels, false);
        let Some((rt, _)) = surface.and_then(|g| g.target(st.hwnd, st.size, look)) else {
            return;
        };
        let Some(mut g) = st.gfx.take() else { return };
        if !g.show(unsafe { draw(st, &rt, &g) }) {
            // Device lost (sleep, driver update): recreated and drawn again right away.
            let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
        }
        st.gfx = Some(g);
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

unsafe fn draw(st: &mut State, rt: &ID2D1RenderTarget, g: &Surface<Gfx>) -> bool {
    let s = g.scale;
    let c = st.bar.clone();
    let p = Painter {
        canvas: Canvas::new(rt.clone(), &g.dw),
        glyph_format: &g.glyph,
    };
    let (w, h) = (st.size.0 as f32, st.size.1 as f32);
    rt.BeginDraw();
    rt.Clear(Some(&gfx::color(0, 0.0)));
    p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, c.background, c.panels.opacity);
    let mut hits = Vec::new();
    let pad = PAD * s;
    let inner = |y: f32, rh: f32| gfx::rect(pad, y, w - pad, y + rh);
    let mut y = pad;
    for row in &st.rows {
        let rh = row.height() * s;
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
        }
        y += rh;
    }
    st.hits = hits;
    rt.EndDraw(None, None).is_ok()
}
