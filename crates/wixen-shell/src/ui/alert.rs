//! A hidden window asking for attention (flashing: Teams, Outlook...) shows for a few seconds in a
//! corner of the focused monitor: its icon, its title and a live thumbnail (none while minimized).
//! A click goes to the window, on its workspace; a right click dismisses it. Like the banner, it
//! uses the bar's font and colours and fades in and out; it is never activated.

use std::cell::RefCell;
use std::time::Instant;

use windows::core::{w, BOOL};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY,
    DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::ScreenCorner;
use wixen_core::geom::Rect;

use crate::sys::win::{to_rect, Win};
use crate::ui::notify;

const TIMER_HIDE: usize = 1;
const TIMER_FADE: usize = 2;
/// Shown this long (counted again while the mouse is over it).
const SHOW_MS: u32 = 8000;
const FADE_IN_MS: f32 = 150.0;
const FADE_OUT_MS: f32 = 250.0;
/// At 96 dpi.
const WIDTH: f32 = 300.0;
const THUMB_MAX_H: f32 = 190.0;
const PAD: f32 = 10.0;
const ICON: f32 = 20.0;
const ACCENT_W: f32 = 4.0;
const MARGIN: f32 = 16.0;

#[derive(Default)]
struct State {
    hwnd: Option<HWND>,
    /// The window shown.
    win: Option<Win>,
    title: String,
    icon: Option<HICON>,
    /// DWM thumbnail of the window (0: none) and where it goes in the popup.
    thumb: isize,
    thumb_rect: Rect,
    font: Option<HFONT>,
    /// Fade: (from, to, start) in opacity (0-255); fading out ends with the popup destroyed.
    fade: (f32, f32, Option<Instant>),
    /// Windows clicked, for the main loop.
    clicked: Vec<Win>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// Windows whose popup was clicked since the last call: go to them.
pub fn drain() -> Vec<Win> {
    with(|st| std::mem::take(&mut st.clicked))
}

/// The window's own icon (not owned: never destroyed), if it has one.
fn window_icon(w: Win) -> Option<HICON> {
    unsafe {
        let mut got = 0usize;
        // A hung application must not hang the shell.
        let _ = SendMessageTimeoutW(
            w.hwnd(),
            WM_GETICON,
            WPARAM(ICON_BIG as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut got),
        );
        if got == 0 {
            got = GetClassLongPtrW(w.hwnd(), GCLP_HICON);
        }
        (got != 0).then_some(HICON(got as *mut _))
    }
}

unsafe fn set_opacity(h: HWND, a: f32) {
    let a = a.clamp(0.0, 255.0).round() as u8;
    let _ = SetLayeredWindowAttributes(h, COLORREF(0), a, LWA_ALPHA);
}

unsafe fn start_fade(h: HWND, to: f32) {
    let from = current_opacity();
    with(|st| st.fade = (from, to, Some(Instant::now())));
    SetTimer(Some(h), TIMER_FADE, 15, None);
}

/// Opacity now, part-way through a fade.
fn current_opacity() -> f32 {
    let (from, to, t0) = with(|st| st.fade);
    let Some(t0) = t0 else { return to };
    let ms = if to > from { FADE_IN_MS } else { FADE_OUT_MS };
    let t = (t0.elapsed().as_secs_f32() * 1000.0 / ms).min(1.0);
    from + (to - from) * (1.0 - (1.0 - t) * (1.0 - t))
}

/// Fade out (the popup is destroyed at the end).
unsafe fn fade_out(h: HWND) {
    let _ = KillTimer(Some(h), TIMER_HIDE);
    start_fade(h, 0.0);
}

unsafe fn paint(h: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(h, &mut ps);
    let mut rc = RECT::default();
    let _ = GetClientRect(h, &mut rc);
    let (title, icon, font) = with(|st| (st.title.clone(), st.icon, st.font));
    let style = notify::style();
    let s = notify::scale(h);
    let px = |v: f32| (v * s).round() as i32;
    let fill = |r: &RECT, rgb: u32| {
        let br = CreateSolidBrush(crate::ui::gfx::colorref(rgb));
        FillRect(hdc, r, br);
        let _ = DeleteObject(br.into());
    };
    fill(&rc, style.background);
    fill(
        &RECT {
            right: px(ACCENT_W),
            ..rc
        },
        style.warning,
    );
    let left = px(ACCENT_W + PAD);
    let (top, size) = (px(PAD), px(ICON));
    let mut text_left = left;
    if let Some(icon) = icon {
        let _ = DrawIconEx(hdc, left, top, icon, size, size, 0, None, DI_NORMAL);
        text_left += size + px(8.0);
    }
    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, crate::ui::gfx::colorref(style.text));
    let old = font.map(|f| SelectObject(hdc, f.into()));
    let mut tr = RECT {
        left: text_left,
        top,
        right: rc.right - px(PAD),
        bottom: top + size,
    };
    let mut wide: Vec<u16> = title.encode_utf16().collect();
    DrawTextW(
        hdc,
        &mut wide,
        &mut tr,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
    if let Some(o) = old {
        SelectObject(hdc, o);
    }
    let _ = EndPaint(h, &ps);
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(h);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                SetCursor(Some(c));
            }
            LRESULT(1)
        }
        // While the mouse is over it, it stays (and comes back if it was fading out).
        WM_MOUSEMOVE => {
            if with(|st| st.fade.1) < 255.0 {
                start_fade(h, 255.0);
            }
            SetTimer(Some(h), TIMER_HIDE, SHOW_MS, None);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with(|st| {
                if let Some(w) = st.win {
                    st.clicked.push(w);
                }
            });
            fade_out(h);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            fade_out(h);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_HIDE => {
            fade_out(h);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FADE => {
            let a = current_opacity();
            set_opacity(h, a);
            let (thumb, to, done) = with(|st| {
                let done = st.fade.2.is_none_or(|t0| {
                    let ms = if st.fade.1 > st.fade.0 { FADE_IN_MS } else { FADE_OUT_MS };
                    t0.elapsed().as_secs_f32() * 1000.0 >= ms
                });
                (st.thumb, st.fade.1, done)
            });
            if thumb != 0 {
                let _ = DwmUpdateThumbnailProperties(thumb, &thumb_props(with(|st| st.thumb_rect), a));
            }
            if done {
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
                    release(st);
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn thumb_props(dest: Rect, opacity: f32) -> DWM_THUMBNAIL_PROPERTIES {
    let opacity = opacity.clamp(0.0, 255.0).round() as u8;
    DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: to_rect(dest),
        opacity,
        fVisible: BOOL(1),
        fSourceClientAreaOnly: BOOL(0),
        ..Default::default()
    }
}

/// Forget the popup (its window is gone or going).
fn release(st: &mut State) {
    if st.thumb != 0 {
        unsafe {
            let _ = DwmUnregisterThumbnail(std::mem::take(&mut st.thumb));
        }
    }
    st.hwnd = None;
    st.win = None;
}

/// Show `w` in `corner` of `area` (a work area), replacing any popup already shown.
/// Must be called from the thread running the message loop.
pub fn show(w: Win, area: Rect, corner: ScreenCorner) {
    crate::sys::win32::register_class(w!("WixenAlert"), Some(wndproc));
    let prev = with(|st| {
        let prev = st.hwnd;
        release(st);
        prev
    });
    unsafe {
        if let Some(h) = prev {
            let _ = DestroyWindow(h);
        }
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            w!("WixenAlert"),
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
        let s = notify::scale(hwnd);
        let px = |v: f32| (v * s).round() as i32;
        let width = px(WIDTH);
        let header = px(PAD + ICON);
        // The live picture, as wide as the popup's content and in the window's proportions.
        let thumb = if w.is_minimized() {
            0
        } else {
            DwmRegisterThumbnail(hwnd, w.hwnd()).unwrap_or(0)
        };
        let mut thumb_rect = Rect::default();
        if thumb != 0 {
            let src = DwmQueryThumbnailSourceSize(thumb).unwrap_or_default();
            let max_w = width - px(ACCENT_W + 2.0 * PAD);
            let (tw, th) = if src.cx > 0 && src.cy > 0 {
                let th = (max_w as f32 * src.cy as f32 / src.cx as f32).min(THUMB_MAX_H * s);
                ((th * src.cx as f32 / src.cy as f32).round() as i32, th.round() as i32)
            } else {
                (max_w, px(THUMB_MAX_H))
            };
            let left = px(ACCENT_W + PAD) + (max_w - tw) / 2;
            thumb_rect = Rect::new(left, header + px(PAD), tw, th);
        }
        let height = if thumb != 0 {
            thumb_rect.bottom() + px(PAD)
        } else {
            header + px(PAD)
        };
        let margin = px(MARGIN);
        let x = match corner {
            ScreenCorner::TopLeft | ScreenCorner::BottomLeft => area.x + margin,
            ScreenCorner::TopRight | ScreenCorner::BottomRight => area.right() - margin - width,
        };
        let y = match corner {
            ScreenCorner::TopLeft | ScreenCorner::TopRight => area.y + margin,
            ScreenCorner::BottomLeft | ScreenCorner::BottomRight => area.bottom() - margin - height,
        };
        let font = notify::make_font(&notify::style(), s);
        with(|st| {
            if let Some(f) = st.font.replace(font) {
                let _ = DeleteObject(f.into());
            }
            st.hwnd = Some(hwnd);
            st.win = Some(w);
            st.title = w.title();
            st.icon = window_icon(w);
            st.thumb = thumb;
            st.thumb_rect = thumb_rect;
            st.fade = (0.0, 0.0, None);
        });
        if thumb != 0 {
            let _ = DwmUpdateThumbnailProperties(thumb, &thumb_props(thumb_rect, 0.0));
        }
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE);
        set_opacity(hwnd, 0.0);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Painted before it is composed (no empty frame), then faded in.
        let _ = UpdateWindow(hwnd);
        start_fade(hwnd, 255.0);
        SetTimer(Some(hwnd), TIMER_HIDE, SHOW_MS, None);
    }
}

/// `w` got the focus or went away: its popup goes.
pub fn dismiss(w: Win) {
    if let Some(h) = with(|st| st.hwnd.filter(|_| st.win == Some(w))) {
        unsafe { fade_out(h) };
    }
}

/// Back above the other topmost windows (the animation overlay, the bar).
pub fn raise() {
    if let Some(h) = with(|st| st.hwnd) {
        unsafe {
            let _ = SetWindowPos(
                h,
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
