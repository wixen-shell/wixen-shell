//! Small panels that open under a bar icon, in Wixen-Shell's style (acrylic, bar colours):
//! network (connection, Internet, VPN, links to Windows' settings) and sound (volume slider,
//! mute, output device). Windows' own flyouts open at its (hidden) taskbar's edge instead.
//!
//! Main thread; one panel at a time. A click on the same icon closes it, as does a click
//! anywhere else (the panel loses the activation) or Escape.

use std::cell::RefCell;
use std::sync::Once;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::i18n::tr;
use crate::net::Link;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Network,
    Volume,
}

/// Segoe Fluent Icons.
mod glyph {
    pub const WIFI: [char; 4] = ['\u{E872}', '\u{E873}', '\u{E874}', '\u{E701}'];
    pub const ETHERNET: char = '\u{E839}';
    pub const OFFLINE: char = '\u{F384}';
    pub const VPN: char = '\u{E705}';
    pub const VOLUME: [char; 4] = ['\u{E992}', '\u{E993}', '\u{E994}', '\u{E995}'];
    pub const MUTE: char = '\u{E74F}';
    pub const SETTINGS: char = '\u{E713}';
    pub const MIXER: char = '\u{E9E9}';
    pub const CHECK: char = '\u{E73E}';
    pub const CHEVRON: char = '\u{E76C}';
    pub const SPEAKER: char = '\u{E7F5}';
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
    Label(String),
    Device {
        id: String,
        name: String,
        selected: bool,
    },
    Button {
        glyph: char,
        label: String,
        uri: &'static str,
    },
    Sep,
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Row::Header(_) => 40.0,
            Row::Info { .. } => 54.0,
            Row::Slider { .. } => 52.0,
            Row::Label(_) => 26.0,
            Row::Device { .. } | Row::Button { .. } => 36.0,
            Row::Sep => 9.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Mute,
    Slider,
    Device(String),
    Open(&'static str),
}

const WIDTH: f32 = 340.0;
const PAD: f32 = 8.0;
const CLASS: PCWSTR = w!("WixenPanel");
const WM_PANEL_HIDE: u32 = WM_APP + 80;
const TIMER_REFRESH: usize = 1;

struct Gfx {
    scale: f32,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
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
    target: Option<ID2D1HwndRenderTarget>,
    gfx: Option<Gfx>,
    scale: f32,
    size: (i32, i32),
    opened: Instant,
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

fn build(kind: Kind) -> Vec<Row> {
    let t = tr();
    match kind {
        Kind::Network => {
            let st = crate::net::state().unwrap_or_default();
            let mut rows = vec![Row::Header(t.network.into())];
            let (glyph, back, right) = match st.link {
                Link::None => (glyph::OFFLINE, None, String::new()),
                Link::Ethernet => (glyph::ETHERNET, None, String::new()),
                Link::Wifi(q) => (
                    glyph::WIFI[(q as usize * 4 / 101).min(3)],
                    Some(glyph::WIFI[3]),
                    format!("{q} %"),
                ),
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
                uri: "ms-availablenetworks:",
            });
            rows.push(Row::Button {
                glyph: glyph::VPN,
                label: "VPN".into(),
                uri: "ms-settings:network-vpn",
            });
            rows.push(Row::Button {
                glyph: glyph::SETTINGS,
                label: t.network_settings.into(),
                uri: "ms-settings:network-status",
            });
            rows
        }
        Kind::Volume => {
            let (level, muted) = crate::audio::state().unwrap_or((0.0, true));
            let mut rows = vec![Row::Header(t.sound.into()), Row::Slider { level, muted }];
            let devices = crate::audio::devices();
            if !devices.is_empty() {
                rows.push(Row::Sep);
                rows.push(Row::Label(t.output.into()));
                rows.extend(devices.into_iter().map(|d| Row::Device {
                    id: d.id,
                    name: d.name,
                    selected: d.default,
                }));
            }
            rows.push(Row::Sep);
            rows.push(Row::Button {
                glyph: glyph::MIXER,
                label: t.volume_mixer.into(),
                uri: "ms-settings:apps-volume",
            });
            rows.push(Row::Button {
                glyph: glyph::SETTINGS,
                label: t.sound_settings.into(),
                uri: "ms-settings:sound",
            });
            rows
        }
    }
}

fn panel_size(rows: &[Row], scale: f32) -> (i32, i32) {
    let h: f32 = PAD * 2.0 + rows.iter().map(Row::height).sum::<f32>();
    ((WIDTH * scale).round() as i32, (h * scale).round() as i32)
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Open `kind` under the icon spanning screen x `icon_span.0..icon_span.1` of the bar at screen
/// rect `bar_rect`; close it if it is already open.
pub fn toggle(kind: Kind, icon_span: (i32, i32), bar_rect: Rect, bar: &BarConfig, dpi: u32) {
    let (bar_left, bar_right, bar_bottom) = (bar_rect.x, bar_rect.right(), bar_rect.bottom());
    if open_kind() == Some(kind) {
        hide();
        return;
    }
    if with(|_| ()).is_none() {
        register_class();
        let Ok(h) = (unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS,
                w!("Wixen-Shell panel"),
                WS_POPUP,
                0,
                0,
                10,
                10,
                None,
                None,
                GetModuleHandleW(None).ok().map(|h| h.into()),
                None,
            )
        }) else {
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
                target: None,
                gfx: None,
                scale: 1.0,
                size: (0, 0),
                opened: Instant::now(),
            })
        });
        unsafe { crate::launcher::style_window(h, bar, true) };
    }
    if kind == Kind::Network {
        crate::net::refresh_now();
    }
    let rows = build(kind);
    let Some((h, x, y, w, hgt)) = with(|st| {
        if st.bar != *bar {
            st.bar = bar.clone();
            unsafe { crate::launcher::style_window(st.hwnd, bar, true) };
        }
        let scale = dpi as f32 / 96.0;
        if st.scale != scale {
            st.gfx = None;
            st.target = None;
        }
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
        (st.hwnd, x, bar_bottom + (6.0 * scale) as i32, w, hgt)
    }) else {
        return;
    };
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, hgt, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        crate::win::focus_window(crate::win::Win::from_hwnd(h));
        let _ = SetTimer(Some(h), TIMER_REFRESH, 1000, None);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

pub fn hide() {
    let Some(h) = with(|st| {
        st.kind.take()?;
        st.dragging = false;
        Some(st.hwnd)
    })
    .flatten() else {
        return;
    };
    unsafe {
        let _ = KillTimer(Some(h), TIMER_REFRESH);
        let _ = ReleaseCapture();
        let _ = ShowWindow(h, SW_HIDE);
    }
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
    crate::bar::refresh_soon();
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

fn set_from_x(x: f32) {
    if let Some((x0, x1)) = with(|st| st.track) {
        if x1 > x0 {
            crate::audio::set((x - x0) / (x1 - x0));
            refresh();
        }
    }
}

fn open_uri(uri: &str) {
    if let Err(e) = crate::autostart::launch(&format!("\"{uri}\"")) {
        tracing::warn!("panel: cannot open {uri}: {e:#}");
    }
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
        WM_LBUTTONDOWN => {
            let (x, y) = lparam_xy(lp);
            match hit_at(x, y) {
                Some(Hit::Slider) => {
                    with(|st| st.dragging = true);
                    SetCapture(h);
                    set_from_x(x);
                }
                Some(Hit::Mute) => {
                    crate::audio::toggle_mute();
                    refresh();
                }
                Some(Hit::Device(id)) => {
                    if !crate::audio::set_default(&id) {
                        tracing::warn!("panel: cannot switch the output device");
                    }
                    refresh();
                }
                Some(Hit::Open(uri)) => {
                    hide();
                    open_uri(uri);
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
            if open_kind() == Some(Kind::Volume) {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
                crate::audio::step(if delta > 0 { 0.02 } else { -0.02 });
                refresh();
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
                    crate::audio::step(if matches!(wp.0, VK_UP | VK_RIGHT) { 0.02 } else { -0.02 });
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
        WM_TIMER => {
            refresh();
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────────

fn make_gfx(font: &str, scale: f32) -> Option<Gfx> {
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let fmt = |family: &str, weight: DWRITE_FONT_WEIGHT, size: f32| -> Option<IDWriteTextFormat> {
            let fam = wide(family);
            let f = dw
                .CreateTextFormat(
                    PCWSTR(fam.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * scale,
                    w!(""),
                )
                .ok()?;
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(sign) = dw.CreateEllipsisTrimmingSign(&f) {
                let t = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = f.SetTrimming(&t, &sign);
            }
            Some(f)
        };
        Some(Gfx {
            scale,
            header: fmt(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
            text: fmt(font, DWRITE_FONT_WEIGHT_NORMAL, 13.5)?,
            small: fmt(font, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
            glyph: fmt("Segoe Fluent Icons", DWRITE_FONT_WEIGHT_NORMAL, 16.0)?,
            d2d,
            dw,
        })
    }
}

struct Painter<'a> {
    rt: ID2D1RenderTarget,
    g: &'a Gfx,
}

impl Painter<'_> {
    fn fill(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        unsafe {
            if let Ok(b) = self.rt.CreateSolidColorBrush(&color(rgb, a), None) {
                if radius > 0.0 {
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: radius,
                            radiusY: radius,
                        },
                        &b,
                    );
                } else {
                    self.rt.FillRectangle(&r, &b);
                }
            }
        }
    }

    fn circle(&self, cx: f32, cy: f32, radius: f32, rgb: u32, a: f32) {
        unsafe {
            if let Ok(b) = self.rt.CreateSolidColorBrush(&color(rgb, a), None) {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { X: cx, Y: cy },
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &b,
                );
            }
        }
    }

    fn layout(&self, s: &str, fmt: &IDWriteTextFormat, max_w: f32) -> Option<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        let t: Vec<u16> = s.encode_utf16().collect();
        let l = unsafe { self.g.dw.CreateTextLayout(&t, fmt, max_w.max(1.0), 1000.0).ok()? };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = l.GetMetrics(&mut m);
        }
        Some((l, m))
    }

    /// Text vertically centred on `cy`, from `x`; returns its width.
    // TODO: take one colour value (rgb + alpha) once the painters share a drawing module.
    #[allow(clippy::too_many_arguments)]
    fn text(&self, s: &str, fmt: &IDWriteTextFormat, x: f32, cy: f32, max_w: f32, rgb: u32, a: f32) -> f32 {
        let Some((l, m)) = self.layout(s, fmt, max_w) else {
            return 0.0;
        };
        unsafe {
            if let Ok(b) = self.rt.CreateSolidColorBrush(&color(rgb, a), None) {
                self.rt.DrawTextLayout(
                    Vector2 {
                        X: x,
                        Y: (cy - m.height / 2.0).round(),
                    },
                    &l,
                    &b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
        m.widthIncludingTrailingWhitespace
    }

    /// Text right-aligned on `right`.
    fn text_right(&self, s: &str, fmt: &IDWriteTextFormat, right: f32, cy: f32, rgb: u32, a: f32) -> f32 {
        let Some((_, m)) = self.layout(s, fmt, 1000.0) else {
            return 0.0;
        };
        self.text(s, fmt, right - m.widthIncludingTrailingWhitespace, cy, 1000.0, rgb, a)
    }

    /// Icon glyph centred in a `size` box at (x, cy); `back` dimmed behind it.
    fn glyph(&self, front: char, back: Option<char>, x: f32, cy: f32, size: f32, rgb: u32) {
        for (ch, a) in back
            .filter(|b| *b != front)
            .map(|b| (b, 0.3))
            .into_iter()
            .chain(std::iter::once((front, 1.0)))
        {
            if let Some((_, m)) = self.layout(&ch.to_string(), &self.g.glyph, size) {
                self.text(
                    &ch.to_string(),
                    &self.g.glyph,
                    (x + (size - m.width) / 2.0).round(),
                    cy,
                    size,
                    rgb,
                    a,
                );
            }
        }
    }
}

fn paint() {
    with(|st| {
        if st.kind.is_none() {
            return;
        }
        if st.gfx.as_ref().is_none_or(|g| g.scale != st.scale) {
            st.gfx = make_gfx(&st.bar.font, st.scale);
            st.target = None;
        }
        let Some(g) = st.gfx.take() else { return };
        let size = D2D_SIZE_U {
            width: st.size.0.max(1) as u32,
            height: st.size.1.max(1) as u32,
        };
        if st.target.is_none() {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: st.hwnd,
                pixelSize: size,
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            };
            st.target = unsafe { g.d2d.CreateHwndRenderTarget(&props, &hp).ok() };
        } else if let Some(t) = &st.target {
            let cur = unsafe { t.GetPixelSize() };
            if cur.width != size.width || cur.height != size.height {
                let _ = unsafe { t.Resize(&size) };
            }
        }
        if let Some(t) = st.target.clone() {
            let ok = unsafe { draw(st, &t.into(), &g) };
            if !ok {
                // Device lost (sleep, driver update): recreated and drawn again right away.
                st.target = None;
                let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
            }
        }
        st.gfx = Some(g);
    });
}

unsafe fn draw(st: &mut State, rt: &ID2D1RenderTarget, g: &Gfx) -> bool {
    let s = g.scale;
    let c = st.bar.clone();
    let p = Painter { rt: rt.clone(), g };
    let (w, h) = (st.size.0 as f32, st.size.1 as f32);
    rt.BeginDraw();
    rt.Clear(Some(&D2D1_COLOR_F {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    }));
    p.fill(
        D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: w,
            bottom: h,
        },
        0.0,
        c.background,
        0.74,
    );
    let mut hits = Vec::new();
    let pad = PAD * s;
    let inner = |y: f32, rh: f32| D2D_RECT_F {
        left: pad,
        top: y,
        right: w - pad,
        bottom: y + rh,
    };
    let mut y = pad;
    for row in &st.rows {
        let rh = row.height() * s;
        let cy = y + rh / 2.0;
        let x = pad + 10.0 * s;
        match row {
            Row::Header(t) => {
                p.text(t, &g.header, x, cy, w - 2.0 * x, c.text, 1.0);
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
                let col = if *warn {
                    c.warning
                } else if *accent {
                    c.accent
                } else {
                    c.text
                };
                let box_r = D2D_RECT_F {
                    left: x,
                    top: cy - 16.0 * s,
                    right: x + 32.0 * s,
                    bottom: cy + 16.0 * s,
                };
                p.fill(box_r, 8.0 * s, if *accent { c.accent } else { c.text }, 0.08);
                p.glyph(*glyph, *back, x, cy, 32.0 * s, col);
                let tx = x + 44.0 * s;
                let rw = if right.is_empty() {
                    0.0
                } else {
                    p.text_right(right, &g.small, w - x, cy, c.dim, 1.0) + 10.0 * s
                };
                let avail = w - x - tx - rw;
                p.text(title, &g.text, tx, cy - 9.0 * s, avail, c.text, 1.0);
                p.text(
                    sub,
                    &g.small,
                    tx,
                    cy + 10.0 * s,
                    avail,
                    if *warn { c.warning } else { c.dim },
                    1.0,
                );
            }
            Row::Slider { level, muted } => {
                // Mute button.
                let b = D2D_RECT_F {
                    left: x - 4.0 * s,
                    top: cy - 18.0 * s,
                    right: x + 32.0 * s,
                    bottom: cy + 18.0 * s,
                };
                if st.hover == Some(Hit::Mute) {
                    p.fill(b, 6.0 * s, c.text, 0.09);
                }
                let (front, back) = if *muted {
                    (glyph::MUTE, None)
                } else {
                    let i = if *level <= 0.001 {
                        0
                    } else {
                        ((level * 3.0).ceil() as usize).clamp(1, 3)
                    };
                    (glyph::VOLUME[i], Some(glyph::VOLUME[3]))
                };
                p.glyph(
                    front,
                    back,
                    x - 4.0 * s,
                    cy,
                    36.0 * s,
                    if *muted { c.dim } else { c.text },
                );
                hits.push((b, Hit::Mute));
                // Track and thumb.
                let pct = format!("{:.0} %", level * 100.0);
                let right = w - x;
                let pw = p.text_right(&pct, &g.text, right, cy, if *muted { c.dim } else { c.text }, 1.0);
                let (x0, x1) = (x + 46.0 * s, right - pw - 16.0 * s);
                st.track = (x0, x1);
                let th = 4.0 * s;
                p.fill(
                    D2D_RECT_F {
                        left: x0,
                        top: cy - th / 2.0,
                        right: x1,
                        bottom: cy + th / 2.0,
                    },
                    th / 2.0,
                    c.text,
                    0.22,
                );
                let fx = x0 + (x1 - x0) * level.clamp(0.0, 1.0);
                let fill_col = if *muted { c.dim } else { c.accent };
                p.fill(
                    D2D_RECT_F {
                        left: x0,
                        top: cy - th / 2.0,
                        right: fx,
                        bottom: cy + th / 2.0,
                    },
                    th / 2.0,
                    fill_col,
                    1.0,
                );
                p.circle(fx, cy, 9.0 * s, c.background, 1.0);
                p.circle(
                    fx,
                    cy,
                    if st.dragging || st.hover == Some(Hit::Slider) {
                        6.0 * s
                    } else {
                        5.0 * s
                    },
                    fill_col,
                    1.0,
                );
                hits.push((
                    D2D_RECT_F {
                        left: x0 - 8.0 * s,
                        top: cy - 14.0 * s,
                        right: x1 + 8.0 * s,
                        bottom: cy + 14.0 * s,
                    },
                    Hit::Slider,
                ));
            }
            Row::Label(t) => {
                p.text(t, &g.small, x, cy + 2.0 * s, w - 2.0 * x, c.dim, 1.0);
            }
            Row::Device { id, name, selected } => {
                let r = inner(y, rh);
                let hit = Hit::Device(id.clone());
                if st.hover.as_ref() == Some(&hit) {
                    p.fill(r, 6.0 * s, c.text, 0.07);
                }
                if *selected {
                    p.glyph(glyph::CHECK, None, x, cy, 24.0 * s, c.accent);
                } else {
                    p.glyph(glyph::SPEAKER, None, x, cy, 24.0 * s, c.dim);
                }
                p.text(
                    name,
                    &g.text,
                    x + 34.0 * s,
                    cy,
                    w - x - 34.0 * s - x,
                    c.text,
                    if *selected { 1.0 } else { 0.85 },
                );
                hits.push((r, hit));
            }
            Row::Button { glyph: gl, label, uri } => {
                let r = inner(y, rh);
                let hit = Hit::Open(uri);
                if st.hover.as_ref() == Some(&hit) {
                    p.fill(r, 6.0 * s, c.text, 0.07);
                }
                p.glyph(*gl, None, x, cy, 24.0 * s, c.text);
                p.text(
                    label,
                    &g.text,
                    x + 34.0 * s,
                    cy,
                    w - x - 34.0 * s - 40.0 * s,
                    c.text,
                    1.0,
                );
                p.glyph(glyph::CHEVRON, None, w - x - 20.0 * s, cy, 20.0 * s, c.dim);
                hits.push((r, hit));
            }
            Row::Sep => {
                p.fill(
                    D2D_RECT_F {
                        left: pad,
                        top: cy,
                        right: w - pad,
                        bottom: cy + 1.0,
                    },
                    0.0,
                    c.text,
                    0.08,
                );
            }
        }
        y += rh;
    }
    st.hits = hits;
    rt.EndDraw(None, None).is_ok()
}
