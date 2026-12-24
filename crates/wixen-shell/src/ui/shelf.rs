//! The minimized windows' shelf: a shown workspace with no window on screen, kept only by
//! minimized ones, shows their pictures in the middle of its monitor's desktop, as a reminder
//! (laid out as the dock's view, each on a card with its title). A click restores that window
//! (the workspace is then no longer empty: the shelf goes); its close button (on the hovered
//! card) or a middle click closes it. Right above the desktop, below every window, never
//! activated; one per monitor; fades in and out. Main thread only.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWMWA_CLOAK,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, UpdateWindow, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::{BarConfig, VAlign};
use wixen_core::geom::Rect;

use crate::sys::win::Win;
use crate::sys::win32;
use crate::ui::gfx::{self, Canvas, Surface};
use crate::ui::pane;
use crate::ui::peek::{self, PeekCmd, MIN_THUMB_H, V_TITLE};

const CLASS: PCWSTR = w!("WixenShelf");
const TIMER_FADE: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const FADE_MS: f32 = 180.0;
/// The pictures, to the windows' size at most: small, a reminder.
const SCALE: f32 = 0.2;
/// Distance from the top of the work area (`top`) or the dock (`bottom`), in DIPs.
const EDGE: f32 = 32.0;
/// Margin of each card around its title and picture (DIPs).
const MARGIN: f32 = 10.0;

struct Formats {
    text: IDWriteTextFormat,
    small: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
}

struct Shelf {
    hwnd: HWND,
    gfx: Option<Surface<Formats>>,
    /// Screen position and size.
    pos: (i32, i32),
    size: (i32, i32),
    /// Where it was asked for (work area, DPI) and the look (the bar's).
    area: Rect,
    dpi: u32,
    bar: BarConfig,
    align: VAlign,
    /// The windows shown, their titles, executables (the icon of one without picture), DWM
    /// thumbnails (0: none) and pictures (client pixels).
    windows: Vec<u64>,
    titles: Vec<String>,
    exes: Vec<String>,
    thumbs: Vec<isize>,
    pics: Vec<D2D_RECT_F>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
    /// The hovered card, and whether on its close button.
    hover: Option<(usize, bool)>,
    /// Shown, or fading in (false while fading out); content opacity eased from `from` to `to`.
    shown: bool,
    from: f32,
    to: f32,
    since: Instant,
}

thread_local! {
    /// One per monitor, in the window manager's order.
    static SHELVES: RefCell<Vec<Shelf>> = const { RefCell::new(Vec::new()) };
    static OUT: RefCell<Vec<PeekCmd>> = const { RefCell::new(Vec::new()) };
}

/// Run `f` on the shelf of window `h` unless the shelves are already borrowed (re-entrant
/// window messages).
fn with<R>(h: HWND, f: impl FnOnce(&mut Shelf) -> R) -> Option<R> {
    SHELVES.with(|s| {
        s.try_borrow_mut()
            .ok()
            .and_then(|mut v| v.iter_mut().find(|x| x.hwnd == h).map(f))
    })
}

/// What the shelves asked for since the last call.
pub fn drain() -> Vec<PeekCmd> {
    OUT.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

fn scale(sh: &Shelf) -> f32 {
    sh.dpi as f32 / 96.0
}

/// Content opacity now, and whether the fade is over.
fn alpha(sh: &Shelf) -> (f32, bool) {
    let t = (sh.since.elapsed().as_secs_f32() * 1000.0 / FADE_MS).min(1.0);
    (sh.from + (sh.to - sh.from) * (1.0 - (1.0 - t) * (1.0 - t)), t >= 1.0)
}

fn fade(sh: &mut Shelf, to: f32) {
    sh.from = alpha(sh).0;
    sh.to = to;
    sh.since = Instant::now();
    // SAFETY: a timer of our own window.
    unsafe {
        let _ = SetTimer(Some(sh.hwnd), TIMER_FADE, 15, None);
    }
}

/// The card of picture `p` (`s` pixels per DIP): its title strip and the picture, with a margin.
fn card(p: D2D_RECT_F, s: f32) -> D2D_RECT_F {
    let m = MARGIN * s;
    gfx::rect(p.left - m, p.top - V_TITLE * s - m / 2.0, p.right + m, p.bottom + m)
}

/// The card under the client point, and whether on its close button.
fn card_at(sh: &Shelf, x: i32, y: i32) -> Option<(usize, bool)> {
    let s = scale(sh);
    let (x, y) = (x as f32, y as f32);
    let inside = |r: D2D_RECT_F| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
    let i = sh.pics.iter().position(|&p| inside(card(p, s)))?;
    Some((i, inside(peek::view_close(sh.pics[i], s))))
}

fn release(sh: &mut Shelf) {
    for t in sh.thumbs.drain(..).filter(|t| *t != 0) {
        // SAFETY: a thumbnail we registered.
        unsafe {
            let _ = DwmUnregisterThumbnail(t);
        }
    }
}

fn update_thumbs(sh: &Shelf, a: f32) {
    for (&t, &p) in sh.thumbs.iter().zip(&sh.pics).filter(|(t, _)| **t != 0) {
        let (l, top) = (p.left.round() as i32, p.top.round() as i32);
        let r = Rect::new(l, top, p.right.round() as i32 - l, p.bottom.round() as i32 - top);
        // SAFETY: a thumbnail we registered.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(t, &crate::ui::alert::thumb_props(r, a * 255.0));
        }
    }
}

fn create() -> Option<Shelf> {
    win32::register_class(CLASS, Some(wndproc));
    // SAFETY: plain window creation; the class is registered.
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Wixen-Shell shelf"),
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
        .ok()?
    };
    pane::style_window(h, false);
    let now = Instant::now();
    Some(Shelf {
        hwnd: h,
        gfx: None,
        pos: (0, 0),
        size: (0, 0),
        area: Rect::new(0, 0, 0, 0),
        dpi: 96,
        bar: BarConfig::default(),
        align: VAlign::Top,
        windows: Vec::new(),
        titles: Vec::new(),
        exes: Vec::new(),
        thumbs: Vec::new(),
        pics: Vec::new(),
        bitmaps: HashMap::new(),
        hover: None,
        shown: false,
        from: 0.0,
        to: 0.0,
        since: now,
    })
}

/// Right above the desktop (Explorer's Progman and its WorkerW): the window to place the shelf
/// after, or None if it is already there.
fn above_desktop(me: HWND) -> Option<HWND> {
    // SAFETY: plain window queries.
    unsafe {
        let mut desk = GetShellWindow();
        if desk.is_invalid() {
            return Some(HWND_BOTTOM);
        }
        loop {
            let prev = GetWindow(desk, GW_HWNDPREV).unwrap_or_default();
            if prev == me {
                return None;
            }
            if prev.is_invalid() {
                return Some(HWND_TOP);
            }
            if !matches!(Win::from_hwnd(prev).class().as_str(), "Progman" | "WorkerW") {
                return Some(prev);
            }
            desk = prev;
        }
    }
}

/// Per monitor (index of the window manager's), the minimized windows to show over its work
/// area at that DPI, or None: no shelf there; vertically placed as `align` says.
pub fn update(want: &[Option<(Vec<u64>, Rect, u32)>], bar: &BarConfig, align: VAlign) {
    SHELVES.with(|s| {
        let Ok(mut v) = s.try_borrow_mut() else { return };
        while v.len() < want.len() {
            match create() {
                Some(sh) => v.push(sh),
                None => return,
            }
        }
    });
    let n = SHELVES.with(|s| s.borrow().len());
    for i in 0..n {
        match want.get(i).cloned().flatten() {
            Some((windows, area, dpi)) => show(i, &windows, area, dpi, bar, align),
            None => hide(i),
        }
    }
}

/// Fade every shelf out (classic Windows mode).
pub fn hide_all() {
    let n = SHELVES.with(|s| s.borrow().len());
    (0..n).for_each(hide);
}

fn nth<R>(i: usize, f: impl FnOnce(&mut Shelf) -> R) -> Option<R> {
    SHELVES.with(|s| s.try_borrow_mut().ok().and_then(|mut v| v.get_mut(i).map(f)))
}

fn hide(i: usize) {
    nth(i, |sh| {
        if std::mem::take(&mut sh.shown) {
            sh.hover = None;
            fade(sh, 0.0);
        }
    });
}

fn show(i: usize, windows: &[u64], area: Rect, dpi: u32, bar: &BarConfig, align: VAlign) {
    let placed = nth(i, |sh| {
        if sh.shown && sh.windows == windows && sh.area == area && sh.dpi == dpi && sh.bar == *bar && sh.align == align
        {
            // Titles change without events.
            let titles: Vec<String> = windows.iter().map(|&w| Win::from_id(w).title()).collect();
            if titles != sh.titles {
                sh.titles = titles;
                // SAFETY: our own window.
                unsafe {
                    let _ = InvalidateRect(Some(sh.hwnd), None, false);
                }
            }
            return None;
        }
        let s = dpi as f32 / 96.0;
        Surface::ensure(&mut sh.gfx, s, &bar.font, |dw, font, s| {
            Some(Formats {
                text: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 12.5 * s, true)?,
                small: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 11.0 * s, true)?,
                glyph: gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 10.0 * s, false)?,
            })
        })?;
        release(sh);
        sh.bitmaps.clear();
        sh.windows = windows.to_vec();
        sh.titles = windows.iter().map(|&w| Win::from_id(w).title()).collect();
        sh.exes = windows.iter().map(|&w| Win::from_id(w).exe_path()).collect();
        sh.hover = None;
        let mut srcs = Vec::new();
        for &id in windows {
            let w = Win::from_id(id);
            // SAFETY: a thumbnail of a live window into our own window.
            let (t, src) = unsafe {
                let t = DwmRegisterThumbnail(sh.hwnd, w.hwnd()).unwrap_or(0);
                let src = if t != 0 {
                    DwmQueryThumbnailSourceSize(t).unwrap_or_default()
                } else {
                    Default::default()
                };
                // Only its collapsed caption: its icon is drawn instead.
                if t != 0 && src.cy < MIN_THUMB_H {
                    let _ = DwmUnregisterThumbnail(t);
                    (0, (0, 0))
                } else {
                    (t, (src.cx, src.cy))
                }
            };
            sh.thumbs.push(t);
            srcs.push(src);
        }
        // In what the dock leaves of the area, as the dock's view (centred there), at `align`.
        let room = crate::ui::dock::room(area);
        let (pics, _) = peek::view_layout(&srcs, false, SCALE, s, room.w as f32, room.h as f32);
        let bound = pics
            .iter()
            .map(|&p| card(p, s))
            .fold(gfx::rect(f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, r| {
                gfx::rect(
                    b.left.min(r.left),
                    b.top.min(r.top),
                    b.right.max(r.right),
                    b.bottom.max(r.bottom),
                )
            });
        let (bx, by) = (bound.left.floor(), bound.top.floor());
        let height = bound.bottom - by;
        let y = match align {
            VAlign::Top => (EDGE * s).round(),
            VAlign::Center => by,
            VAlign::Bottom => (room.h as f32 - height - EDGE * s).round().max(0.0),
        };
        sh.pics = pics
            .into_iter()
            .map(|p| gfx::rect(p.left - bx, p.top - by, p.right - bx, p.bottom - by))
            .collect();
        sh.pos = (room.x + bx as i32, room.y + y as i32);
        sh.size = ((bound.right - bx).ceil() as i32, height.ceil() as i32);
        (sh.area, sh.dpi, sh.bar, sh.align) = (area, dpi, bar.clone(), align);
        if !sh.shown {
            sh.shown = true;
            fade(sh, 1.0);
        }
        Some((sh.hwnd, Rect::new(sh.pos.0, sh.pos.1, sh.size.0, sh.size.1)))
    })
    .flatten();
    let Some((h, r)) = placed else { return };
    // SAFETY: plain window calls on our own window, outside the borrow (they send messages).
    unsafe {
        let hidden = !IsWindowVisible(h).as_bool();
        if hidden {
            // Its first frame painted before it shows: no black flash.
            win32::dwm_set(h, DWMWA_CLOAK, &1u32);
        }
        let flags = SWP_SHOWWINDOW | SWP_NOACTIVATE;
        let _ = match above_desktop(h) {
            Some(after) => SetWindowPos(h, Some(after), r.x, r.y, r.w, r.h, flags),
            None => SetWindowPos(h, None, r.x, r.y, r.w, r.h, flags | SWP_NOZORDER),
        };
        let _ = InvalidateRect(Some(h), None, false);
        if hidden {
            let _ = UpdateWindow(h);
            win32::dwm_set(h, DWMWA_CLOAK, &0u32);
        }
    }
    with(h, |sh| update_thumbs(sh, alpha(sh).0));
}

/// Drop the Direct2D objects and thumbnails before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    SHELVES.with(|s| {
        for mut sh in s.borrow_mut().drain(..) {
            release(&mut sh);
        }
    });
}

fn tick(h: HWND) {
    let gone = with(h, |sh| {
        let (a, faded) = alpha(sh);
        update_thumbs(sh, a);
        if faded {
            // SAFETY: a timer of our own window.
            unsafe {
                let _ = KillTimer(Some(h), TIMER_FADE);
            }
        }
        let gone = faded && !sh.shown;
        if gone {
            release(sh);
            sh.windows.clear();
            sh.titles.clear();
            sh.pics.clear();
        }
        gone
    });
    // SAFETY: plain window calls on our own window.
    unsafe {
        if gone == Some(true) {
            let _ = ShowWindow(h, SW_HIDE);
        } else {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

fn paint(h: HWND) {
    with(h, |sh| {
        let a = alpha(sh).0;
        let (size, hover) = (sh.size, sh.hover);
        let Some(g) = sh.gfx.as_mut() else { return };
        let Some((rt, fresh)) = g.target(h, size, pane::Look::default()) else {
            return;
        };
        if fresh {
            sh.bitmaps.clear();
        }
        let p = Canvas::new(rt.clone(), &g.dw).with_opacity(a);
        let s = g.scale;
        let c = &sh.bar;
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let ok = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            for (i, (title, &r)) in sh.titles.iter().zip(&sh.pics).enumerate() {
                let hovered = hover.filter(|h| h.0 == i);
                // A card readable over any wallpaper; lighter under the mouse.
                let k = card(r, s);
                p.fill(k, 8.0 * s, c.background, 0.8);
                if hovered.is_some() {
                    p.fill(k, 8.0 * s, c.text, 0.12);
                }
                let strip = gfx::rect(r.left, r.top - V_TITLE * s, r.right, r.top);
                // (Room left for the close button.)
                let width = (strip.right - strip.left - (peek::V_CLOSE + 4.0) * s).max(0.0);
                if let Some((layout, m)) = p.layout(title, &g.small, width) {
                    let at = (strip.left.round(), (strip.top + (V_TITLE * s - m.height) / 2.0).round());
                    p.draw_text(&layout, at, c.text, 0.9);
                }
                if let Some((_, on_close)) = hovered {
                    peek::close_button(&p, peek::view_close(r, s), on_close, &g.glyph, s, c);
                }
                if sh.thumbs.get(i) == Some(&0) {
                    let exe = sh.exes.get(i).cloned().unwrap_or_default();
                    peek::no_picture(&p, &rt, &mut sh.bitmaps, &exe, true, r, &g.text, s, c);
                }
            }
            rt.EndDraw(None, None).is_ok()
        };
        g.show(ok);
    });
}

fn client_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint(h);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER if wp.0 == TIMER_FADE => {
            tick(h);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = client_point(lp);
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            let changed = with(h, |sh| {
                let hover = if sh.shown { card_at(sh, x, y) } else { None };
                std::mem::replace(&mut sh.hover, hover) != hover
            });
            if changed == Some(true) {
                let _ = InvalidateRect(Some(h), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(h, |sh| sh.hover = None);
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        // A click restores the window, or closes it on its button; a middle click closes it.
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let (x, y) = client_point(lp);
            let hit = with(h, |sh| {
                sh.shown
                    .then(|| card_at(sh, x, y))
                    .flatten()
                    .and_then(|(i, c)| Some((*sh.windows.get(i)?, c)))
            })
            .flatten();
            match hit {
                Some((w, on_close)) if on_close || msg == WM_MBUTTONUP => {
                    OUT.with(|o| o.borrow_mut().push(PeekCmd::Close(w)));
                }
                Some((w, _)) => OUT.with(|o| o.borrow_mut().push(PeekCmd::Go(w))),
                None => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_holds_title_and_close() {
        let p = gfx::rect(100.0, 100.0, 400.0, 300.0);
        let k = card(p, 1.0);
        let c = peek::view_close(p, 1.0);
        assert!(k.left < p.left && k.right > p.right && k.bottom > p.bottom);
        assert!(c.top >= k.top && c.right <= k.right && c.bottom <= p.top);
    }
}
