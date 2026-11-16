//! Small click-through banner at the top of the primary monitor (config errors, reloads,
//! monitors added / removed), like Hyprland's error bar. It uses the bar's font and colours,
//! follows the monitor's scale, and fades in and out.

use std::cell::RefCell;
use std::sync::Once;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Error,
    Info,
}

/// Look of the banner, from the bar's config.
#[derive(Clone)]
struct Style {
    font: String,
    /// Points.
    size: f32,
    background: u32,
    text: u32,
    accent: u32,
    warning: u32,
}

impl Default for Style {
    fn default() -> Self {
        let b = BarConfig::default();
        Self {
            font: b.font,
            size: b.font_size,
            background: b.background,
            text: b.text,
            accent: b.accent,
            warning: b.warning,
        }
    }
}

struct State {
    text: String,
    kind: Kind,
    hwnd: Option<HWND>,
    style: Style,
    /// Font for the current window's scale.
    font: Option<HFONT>,
    /// Fade: (from, to, start); fading out ends with the window destroyed.
    fade: (f32, f32, Instant),
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.get_or_insert_with(|| State {
            text: String::new(),
            kind: Kind::Info,
            hwnd: None,
            style: Style::default(),
            font: None,
            fade: (0.0, 0.0, Instant::now()),
        });
        f(st)
    })
}

/// Use the bar's font and colours (call when the config is (re)loaded).
pub fn set_style(bar: &BarConfig) {
    with(|st| {
        st.style = Style {
            font: bar.font.clone(),
            size: bar.font_size,
            background: bar.background,
            text: bar.text,
            accent: bar.accent,
            warning: bar.warning,
        };
    });
}

const TIMER_HIDE: usize = 1;
const TIMER_FADE: usize = 2;
/// Opacity when fully shown.
const OPACITY: f32 = 245.0;
const FADE_IN_MS: f32 = 150.0;
const FADE_OUT_MS: f32 = 250.0;
/// At 96 dpi.
const PAD: i32 = 12;
const ACCENT_W: i32 = 4;

fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF))
}

fn scale(h: HWND) -> f32 {
    unsafe { GetDpiForWindow(h) }.max(96) as f32 / 96.0
}

unsafe fn make_font(style: &Style, scale: f32) -> HFONT {
    let face: Vec<u16> = style.font.encode_utf16().chain(std::iter::once(0)).collect();
    // Points -> pixels at this scale (negative: character height).
    let px = -(style.size * 96.0 / 72.0 * scale).round() as i32;
    CreateFontW(
        px,
        0,
        0,
        0,
        FW_NORMAL.0 as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        CLEARTYPE_QUALITY,
        (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
        PCWSTR(face.as_ptr()),
    )
}

/// Line height of `font`, in pixels.
unsafe fn line_height(h: HWND, font: HFONT) -> i32 {
    let dc = GetDC(Some(h));
    let old = SelectObject(dc, font.into());
    let mut tm = TEXTMETRICW::default();
    let _ = GetTextMetricsW(dc, &mut tm);
    SelectObject(dc, old);
    ReleaseDC(Some(h), dc);
    (tm.tmHeight + tm.tmExternalLeading).max(1)
}

unsafe fn set_opacity(h: HWND, a: f32) {
    let _ = SetLayeredWindowAttributes(h, COLORREF(0), a.clamp(0.0, 255.0).round() as u8, LWA_ALPHA);
}

unsafe fn start_fade(h: HWND, from: f32, to: f32) {
    with(|st| st.fade = (from, to, Instant::now()));
    set_opacity(h, from);
    SetTimer(Some(h), TIMER_FADE, 15, None);
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(h, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            let (text, kind, style, font) = with(|st| (st.text.clone(), st.kind, st.style.clone(), st.font));
            let s = scale(h);
            let accent = if kind == Kind::Error {
                style.warning
            } else {
                style.accent
            };
            let br = CreateSolidBrush(colorref(style.background));
            FillRect(hdc, &rc, br);
            let _ = DeleteObject(br.into());
            let acc = CreateSolidBrush(colorref(accent));
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: (ACCENT_W as f32 * s).round() as i32,
                    bottom: rc.bottom,
                },
                acc,
            );
            let _ = DeleteObject(acc.into());
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, colorref(style.text));
            let old = font.map(|f| SelectObject(hdc, f.into()));
            let pad = (PAD as f32 * s).round() as i32;
            let mut tr = RECT {
                left: pad + (ACCENT_W as f32 * s).round() as i32,
                top: pad,
                right: rc.right - pad,
                bottom: rc.bottom - pad,
            };
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(hdc, &mut wide, &mut tr, DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS);
            if let Some(o) = old {
                SelectObject(hdc, o);
            }
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_HIDE => {
            let _ = KillTimer(Some(h), TIMER_HIDE);
            let cur = with(|st| {
                let (from, to, t0) = st.fade;
                let t = (t0.elapsed().as_secs_f32() * 1000.0 / FADE_IN_MS).min(1.0);
                from + (to - from) * t
            });
            start_fade(h, cur, 0.0);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FADE => {
            let (from, to, t0) = with(|st| st.fade);
            let ms = if to > from { FADE_IN_MS } else { FADE_OUT_MS };
            let t = (t0.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0);
            let e = 1.0 - (1.0 - t) * (1.0 - t);
            set_opacity(h, from + (to - from) * e);
            if t >= 1.0 {
                let _ = KillTimer(Some(h), TIMER_FADE);
                if to <= 0.0 {
                    let _ = DestroyWindow(h);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            with(|st| {
                if st.hwnd == Some(h) {
                    st.hwnd = None;
                }
            });
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: w!("WixenNotify"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Show `lines` for `secs` seconds at the top of `area` (replaces any banner already shown).
/// Must be called from the thread running the message loop.
pub fn show(lines: &[String], kind: Kind, area: Rect, secs: u32) {
    register();
    let text = lines.join("\n");
    let prev = with(|st| {
        st.text = text;
        st.kind = kind;
        st.hwnd.take()
    });
    unsafe {
        // A new message replaces the previous one at once (no fade between the two).
        if let Some(h) = prev {
            let _ = DestroyWindow(h);
        }
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("WixenNotify"),
            w!("Wixen-Shell"),
            WS_POPUP,
            area.x,
            area.y,
            10,
            10,
            None,
            None,
            Some(GetModuleHandleW(None).unwrap_or_default().into()),
            None,
        ) else {
            return;
        };
        // Sized for the monitor it is on (its scale is known once it exists).
        let s = scale(hwnd);
        let font = with(|st| {
            if let Some(f) = st.font.take() {
                let _ = DeleteObject(f.into());
            }
            let f = make_font(&st.style, s);
            st.font = Some(f);
            st.hwnd = Some(hwnd);
            f
        });
        let line = line_height(hwnd, font);
        let pad = (PAD as f32 * s).round() as i32;
        let margin = (40.0 * s).round() as i32;
        let w = (area.w - 2 * margin).min((1100.0 * s).round() as i32);
        let h = 2 * pad + line * lines.len().max(1) as i32;
        let x = area.x + (area.w - w) / 2;
        let y = area.y + (12.0 * s).round() as i32;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
        set_opacity(hwnd, 0.0);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Painted before it is composed (no empty frame), then faded in.
        let _ = UpdateWindow(hwnd);
        start_fade(hwnd, 0.0, OPACITY);
        SetTimer(Some(hwnd), TIMER_HIDE, secs * 1000, None);
    }
}
