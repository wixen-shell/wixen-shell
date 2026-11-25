//! The windows of a dock application, above its hovered icon: one card per window with its title
//! and a live thumbnail (its last picture while minimized, else its application's icon). A click goes to that window ([`drain`]). It stays
//! while the mouse is over it, and goes a moment after the mouse leaves it and the icon. Drawn
//! like the dock (the bar's colours and font); never activated. Main thread only.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::sys::win::Win;
use crate::sys::win32;
use crate::ui::gfx::{self, Canvas, Surface};

const CLASS: PCWSTR = w!("WixenPeek");
const TIMER_HIDE: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Time to go from the icon to the cards (or back) before they hide.
const HIDE_MS: u32 = 300;

// Layout, in DIPs (scaled by the monitor DPI).
const CARD_W: f32 = 220.0;
const TITLE_H: f32 = 28.0;
const THUMB_H: f32 = 124.0;
const PAD: f32 = 8.0;
/// Application icon of a card without picture.
const ICON: f32 = 48.0;
/// A thumbnail source shorter than this (pixels) is a minimized window's collapsed caption.
pub(crate) const MIN_THUMB_H: i32 = 64;

struct State {
    hwnd: HWND,
    gfx: Option<Surface<IDWriteTextFormat>>,
    size: (i32, i32),
    /// Screen position.
    pos: (i32, i32),
    shown: bool,
    bar: BarConfig,
    blur: bool,
    /// The windows shown, their titles and DWM thumbnails (0: none, minimized).
    windows: Vec<u64>,
    titles: Vec<String>,
    thumbs: Vec<isize>,
    /// Their executables (the icon of a card without picture), and those icons.
    exes: Vec<String>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
    hover: Option<usize>,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    static CLICKED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// Run `f` on the state unless it is already borrowed (re-entrant window messages).
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Windows whose card was clicked since the last call: go to them.
pub fn drain() -> Vec<u64> {
    CLICKED.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

fn scale(st: &State) -> f32 {
    st.gfx.as_ref().map_or(1.0, |g| g.scale)
}

/// Left edge of card `i` (DIPs).
fn card_left(i: usize) -> f32 {
    PAD + i as f32 * (CARD_W + PAD)
}

/// The card under the client point.
fn card_at(st: &State, x: i32, y: i32) -> Option<usize> {
    let s = scale(st);
    let (x, y) = (x as f32 / s, y as f32 / s);
    (0..st.windows.len()).find(|&i| (card_left(i)..card_left(i) + CARD_W).contains(&x) && (PAD..PAD + TITLE_H + THUMB_H).contains(&y))
}

/// Unregister the thumbnails.
fn release(st: &mut State) {
    for t in st.thumbs.drain(..).filter(|t| *t != 0) {
        // SAFETY: a thumbnail we registered.
        unsafe {
            let _ = DwmUnregisterThumbnail(t);
        }
    }
}

/// Show the cards of `windows` centred on screen x `at.0`, their bottom at `at.1`, kept inside
/// `area`; or keep them if they are already shown.
pub fn show(windows: &[u64], at: (i32, i32), area: Rect, bar: &BarConfig, blur: bool, dpi: u32) {
    if ST.with(|s| s.borrow().is_none()) {
        win32::register_class(CLASS, Some(wndproc));
        let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell peek")) else {
            return;
        };
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                gfx: None,
                size: (0, 0),
                pos: (0, 0),
                shown: false,
                bar: bar.clone(),
                blur,
                windows: Vec::new(),
                titles: Vec::new(),
                thumbs: Vec::new(),
                exes: Vec::new(),
                bitmaps: HashMap::new(),
                hover: None,
            })
        });
        crate::ui::launcher::style_window(h, bar, blur);
    }
    let placed = with(|st| {
        // SAFETY: a timer of our own window.
        unsafe {
            let _ = KillTimer(Some(st.hwnd), TIMER_HIDE);
        }
        if st.shown && st.windows == windows {
            return None;
        }
        let ds = dpi as f32 / 96.0;
        Surface::ensure(&mut st.gfx, ds, &bar.font, |dw, font, s| {
            gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 12.5 * s, true)
        })?;
        release(st);
        // (The icons are cached by `launcher::icon`: a failed one is tried again next time.)
        st.bitmaps.clear();
        // shortcut: as many cards as fit in the work area; past that, a scroll would be needed.
        let fit = (((area.w as f32 / ds - PAD) / (CARD_W + PAD)).floor() as usize).max(1);
        st.windows = windows.iter().copied().take(fit).collect();
        st.titles = st.windows.iter().map(|&w| Win::from_id(w).title()).collect();
        st.exes = st.windows.iter().map(|&w| Win::from_id(w).exe_path()).collect();
        st.hover = None;
        let n = st.windows.len();
        let (w, h) = (
            ((card_left(n)) * ds).round() as i32,
            ((PAD * 2.0 + TITLE_H + THUMB_H) * ds).round() as i32,
        );
        st.size = (w, h);
        st.pos = ((at.0 - w / 2).clamp(area.x, (area.right() - w).max(area.x)), at.1 - h);
        let restyle = st.bar != *bar || st.blur != blur;
        (st.bar, st.blur) = (bar.clone(), blur);
        // The live pictures, fitted in their cards in the windows' proportions.
        let hwnd = st.hwnd;
        st.thumbs = st
            .windows
            .iter()
            .enumerate()
            .map(|(i, &id)| {
                let w = Win::from_id(id);
                // SAFETY: a thumbnail of a live window into our own window.
                unsafe {
                    let Ok(t) = DwmRegisterThumbnail(hwnd, w.hwnd()) else { return 0 };
                    let src = DwmQueryThumbnailSourceSize(t).unwrap_or_default();
                    // A minimized window may still give its last picture; if DWM only has its
                    // collapsed caption, its icon is drawn instead.
                    if w.is_minimized() && src.cy < MIN_THUMB_H {
                        let _ = DwmUnregisterThumbnail(t);
                        return 0;
                    }
                    let (bw, bh) = ((CARD_W - 2.0 * PAD) * ds, (THUMB_H - PAD) * ds);
                    let k = if src.cx > 0 && src.cy > 0 {
                        (bw / src.cx as f32).min(bh / src.cy as f32)
                    } else {
                        0.0
                    };
                    let (tw, th) = (src.cx as f32 * k, src.cy as f32 * k);
                    let left = (card_left(i) + PAD) * ds + (bw - tw) / 2.0;
                    let top = (PAD + TITLE_H) * ds + (bh - th) / 2.0;
                    let dest = Rect::new(left.round() as i32, top.round() as i32, tw.round() as i32, th.round() as i32);
                    let _ = DwmUpdateThumbnailProperties(t, &crate::ui::alert::thumb_props(dest, 255.0));
                    t
                }
            })
            .collect();
        st.shown = true;
        Some((st.hwnd, restyle, st.pos, st.size))
    })
    .flatten();
    let Some((h, restyle, (x, y), (w, ht))) = placed else {
        return;
    };
    if restyle {
        crate::ui::launcher::style_window(h, bar, blur);
    }
    // SAFETY: plain window calls on our own window.
    unsafe {
        if IsWindowVisible(h).as_bool() {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, ht, SWP_NOACTIVATE);
            let _ = InvalidateRect(Some(h), None, false);
        } else {
            win32::show_topmost(h, x, y, w, ht);
        }
    }
}

/// Hide the cards now.
pub fn hide_now() {
    if let Some(h) = with(|st| {
        st.shown = false;
        st.windows.clear();
        release(st);
        st.hwnd
    }) {
        // SAFETY: plain window calls on our own window.
        unsafe {
            let _ = KillTimer(Some(h), TIMER_HIDE);
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// Hide the cards in a moment, unless the mouse gets to them (or the dock shows them again).
pub fn hide_soon() {
    if let Some(h) = with(|st| st.shown.then_some(st.hwnd)).flatten() {
        // SAFETY: a timer of our own window.
        unsafe {
            let _ = SetTimer(Some(h), TIMER_HIDE, HIDE_MS, None);
        }
    }
}

/// Where the cards are, while shown (the dock stays up while the mouse is there).
pub fn area() -> Option<Rect> {
    with(|st| st.shown.then(|| Rect::new(st.pos.0, st.pos.1, st.size.0, st.size.1))).flatten()
}

/// Its window, once made (the dock raises it with itself).
pub fn window() -> Option<HWND> {
    with(|st| st.hwnd)
}

/// Drop the Direct2D objects and thumbnails before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    ST.with(|s| {
        if let Some(mut st) = s.borrow_mut().take() {
            release(&mut st);
        }
    });
}

fn paint() {
    with(|st| {
        let (size, hwnd) = (st.size, st.hwnd);
        let Some(g) = st.gfx.as_mut() else { return };
        let Some((rt, fresh)) = g.target(hwnd, size) else { return };
        if fresh {
            // Bitmaps belonged to the previous target.
            st.bitmaps.clear();
        }
        let p = Canvas::new(rt.clone(), &g.dw);
        let s = g.scale;
        let c = &st.bar;
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let ok = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            let opacity = if st.blur { 0.72 } else { 0.98 };
            p.fill(gfx::rect(0.0, 0.0, size.0 as f32, size.1 as f32), 0.0, c.background, opacity);
            for (i, title) in st.titles.iter().enumerate() {
                let x = card_left(i) * s;
                let card = gfx::rect(x, PAD * s, x + CARD_W * s, (PAD + TITLE_H + THUMB_H) * s);
                if st.hover == Some(i) {
                    p.fill(card, 8.0 * s, c.text, 0.09);
                }
                let width = (CARD_W - 2.0 * PAD) * s;
                if let Some((layout, m)) = p.layout(title, g, width) {
                    let at = ((x + PAD * s).round(), (PAD * s + (TITLE_H * s - m.height) / 2.0).round());
                    p.draw_text(&layout, at, c.text, 1.0);
                }
                // No picture (minimized): the application's icon in a frame, and why.
                if st.thumbs.get(i) == Some(&0) {
                    let (top, h) = ((PAD + TITLE_H) * s, (THUMB_H - PAD) * s);
                    p.fill(gfx::rect(x + PAD * s, top, x + (CARD_W - PAD) * s, top + h), 6.0 * s, c.text, 0.06);
                    let minimized = st.windows.get(i).is_some_and(|&w| Win::from_id(w).is_minimized());
                    let note = minimized
                        .then(|| p.layout(crate::i18n::tr().peek_minimized, g, width))
                        .flatten();
                    let note_h = note.as_ref().map_or(0.0, |(_, m)| m.height + 6.0 * s);
                    let size = (ICON * s).round();
                    let icon_top = (top + (h - size - note_h) / 2.0).round();
                    let left = (x + (CARD_W * s - size) / 2.0).round();
                    let exe = st.exes.get(i).cloned().unwrap_or_default();
                    let bitmap = st
                        .bitmaps
                        .entry(exe)
                        .or_insert_with_key(|exe| {
                            crate::ui::launcher::icon(exe, size as u32).and_then(|ic| gfx::bitmap(&rt, ic.size, &ic.bgra))
                        })
                        .clone();
                    if let Some(b) = bitmap {
                        let r = gfx::rect(left, icon_top, left + size, icon_top + size);
                        rt.DrawBitmap(&b, Some(&r), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                    }
                    if let Some((layout, m)) = note {
                        let at = ((x + (CARD_W * s - m.width) / 2.0).round(), icon_top + size + 6.0 * s);
                        p.draw_text(&layout, at, c.text, 0.6);
                    }
                }
            }
            rt.EndDraw(None, None).is_ok()
        };
        if !ok {
            // Device lost: recreated at the next paint.
            g.lost();
        }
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
            paint();
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            let (x, y) = client_point(lp);
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            let _ = KillTimer(Some(h), TIMER_HIDE);
            let changed = with(|st| {
                let hover = card_at(st, x, y);
                std::mem::replace(&mut st.hover, hover) != hover
            });
            if changed == Some(true) {
                let _ = InvalidateRect(Some(h), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|st| st.hover = None);
            let _ = InvalidateRect(Some(h), None, false);
            hide_soon();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = client_point(lp);
            if let Some(Some(w)) = with(|st| card_at(st, x, y).map(|i| st.windows[i])) {
                CLICKED.with(|c| c.borrow_mut().push(w));
                hide_now();
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_HIDE => {
            hide_now();
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards() {
        assert_eq!(card_left(0), PAD);
        assert_eq!(card_left(2), PAD + 2.0 * (CARD_W + PAD));
    }
}
