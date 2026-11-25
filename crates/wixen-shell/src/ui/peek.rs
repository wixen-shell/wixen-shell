//! The windows of a dock application, above its hovered icon: one card per window with its title
//! and a live thumbnail (its last picture while minimized, else its application's icon). A click
//! goes to that window, its close button (on the hovered card) or a middle click closes it
//! ([`drain`]). The cards fade in and out (their content: the acrylic backdrop cannot fade), stay
//! while the mouse is over them, and go a moment after the mouse leaves them and the icon. Drawn
//! like the dock (the bar's colours and font); never activated. Main thread only.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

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
const TIMER_FADE: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Time to go from the icon to the cards (or back) before they hide.
const HIDE_MS: u32 = 300;
const FADE_MS: f32 = 120.0;
/// "ChromeClose" in Segoe Fluent Icons.
const CLOSE_GLYPH: &str = "\u{E8BB}";

// Layout, in DIPs (scaled by the monitor DPI).
const CARD_W: f32 = 220.0;
const TITLE_H: f32 = 28.0;
const THUMB_H: f32 = 124.0;
const PAD: f32 = 8.0;
/// The close button, square, at the right of the title.
const CLOSE: f32 = 24.0;
/// Application icon of a card without picture.
const ICON: f32 = 48.0;
/// A thumbnail source shorter than this (pixels) is a minimized window's collapsed caption.
pub(crate) const MIN_THUMB_H: i32 = 64;

/// What a card asks for.
pub enum PeekCmd {
    /// Go to that window.
    Go(u64),
    /// Close it.
    Close(u64),
}

struct Formats {
    text: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
}

struct State {
    hwnd: HWND,
    gfx: Option<Surface<Formats>>,
    size: (i32, i32),
    /// Screen position.
    pos: (i32, i32),
    /// Shown, or fading in (false while fading out).
    shown: bool,
    /// Where it was asked for: the dock application, the point, the area, the look.
    app: String,
    at: (i32, i32),
    area: Rect,
    bar: BarConfig,
    blur: bool,
    dpi: u32,
    /// The windows shown, their titles, DWM thumbnails (0: none) and where those go.
    windows: Vec<u64>,
    titles: Vec<String>,
    thumbs: Vec<isize>,
    rects: Vec<Rect>,
    /// Their executables (the icon of a card without picture), and those icons.
    exes: Vec<String>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
    /// The hovered card, and whether on its close button.
    hover: Option<(usize, bool)>,
    /// Content opacity (0..1), eased from `from` to `to` since `since`.
    from: f32,
    to: f32,
    since: Instant,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    static OUT: RefCell<Vec<PeekCmd>> = const { RefCell::new(Vec::new()) };
}

/// Run `f` on the state unless it is already borrowed (re-entrant window messages).
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// What the cards asked for since the last call.
pub fn drain() -> Vec<PeekCmd> {
    OUT.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

fn scale(st: &State) -> f32 {
    st.gfx.as_ref().map_or(1.0, |g| g.scale)
}

/// Content opacity now, and whether the fade is over.
fn alpha(st: &State) -> (f32, bool) {
    let t = (st.since.elapsed().as_secs_f32() * 1000.0 / FADE_MS).min(1.0);
    (st.from + (st.to - st.from) * (1.0 - (1.0 - t) * (1.0 - t)), t >= 1.0)
}

/// Fade the content to `to` from where it is.
fn fade(st: &mut State, to: f32) {
    st.from = alpha(st).0;
    st.to = to;
    st.since = Instant::now();
    // SAFETY: a timer of our own window.
    unsafe {
        let _ = SetTimer(Some(st.hwnd), TIMER_FADE, 15, None);
    }
}

/// The thumbnails at the content's opacity.
fn update_thumbs(st: &State, a: f32) {
    for (&t, &r) in st.thumbs.iter().zip(&st.rects).filter(|(t, _)| **t != 0) {
        // SAFETY: a thumbnail we registered.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(t, &crate::ui::alert::thumb_props(r, a * 255.0));
        }
    }
}

/// Left edge of card `i` (DIPs).
fn card_left(i: usize) -> f32 {
    PAD + i as f32 * (CARD_W + PAD)
}

/// The close button of card `i` (DIPs: left, top).
fn close_at(i: usize) -> (f32, f32) {
    (card_left(i) + CARD_W - PAD / 2.0 - CLOSE, PAD + (TITLE_H - CLOSE) / 2.0)
}

/// The card under the client point, and whether on its close button.
fn card_at(st: &State, x: i32, y: i32) -> Option<(usize, bool)> {
    let s = scale(st);
    let (x, y) = (x as f32 / s, y as f32 / s);
    let i = (0..st.windows.len())
        .find(|&i| (card_left(i)..card_left(i) + CARD_W).contains(&x) && (PAD..PAD + TITLE_H + THUMB_H).contains(&y))?;
    let (cx, cy) = close_at(i);
    Some((i, (cx..cx + CLOSE).contains(&x) && (cy..cy + CLOSE).contains(&y)))
}

/// Unregister the thumbnails.
fn release(st: &mut State) {
    st.rects.clear();
    for t in st.thumbs.drain(..).filter(|t| *t != 0) {
        // SAFETY: a thumbnail we registered.
        unsafe {
            let _ = DwmUnregisterThumbnail(t);
        }
    }
}

/// Show the cards of dock application `app`'s `windows` centred on screen x `at.0`, their
/// bottom at `at.1`, kept inside `area`; or keep them if they are already shown.
pub fn show(app: &str, windows: &[u64], at: (i32, i32), area: Rect, bar: &BarConfig, blur: bool, dpi: u32) {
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
                app: String::new(),
                at,
                area,
                bar: bar.clone(),
                blur,
                dpi,
                windows: Vec::new(),
                titles: Vec::new(),
                thumbs: Vec::new(),
                rects: Vec::new(),
                exes: Vec::new(),
                bitmaps: HashMap::new(),
                hover: None,
                from: 0.0,
                to: 0.0,
                since: Instant::now(),
            })
        });
        crate::ui::launcher::style_window(h, bar, blur);
    }
    let placed = with(|st| {
        // SAFETY: a timer of our own window.
        unsafe {
            let _ = KillTimer(Some(st.hwnd), TIMER_HIDE);
        }
        if st.shown && st.app == app && st.windows == windows {
            return None;
        }
        let ds = dpi as f32 / 96.0;
        Surface::ensure(&mut st.gfx, ds, &bar.font, |dw, font, s| {
            Some(Formats {
                text: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 12.5 * s, true)?,
                glyph: gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 10.0 * s, false)?,
            })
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
            (card_left(n) * ds).round() as i32,
            ((PAD * 2.0 + TITLE_H + THUMB_H) * ds).round() as i32,
        );
        st.size = (w, h);
        st.pos = ((at.0 - w / 2).clamp(area.x, (area.right() - w).max(area.x)), at.1 - h);
        let restyle = st.bar != *bar || st.blur != blur;
        (st.app, st.at, st.area, st.bar, st.blur, st.dpi) = (app.to_string(), at, area, bar.clone(), blur, dpi);
        // The live pictures, fitted in their cards in the windows' proportions.
        for (i, &id) in st.windows.iter().enumerate() {
            let w = Win::from_id(id);
            // SAFETY: a thumbnail of a live window into our own window.
            let (t, r) = unsafe {
                let t = DwmRegisterThumbnail(st.hwnd, w.hwnd()).unwrap_or(0);
                let src = if t != 0 {
                    DwmQueryThumbnailSourceSize(t).unwrap_or_default()
                } else {
                    Default::default()
                };
                // A minimized window may still give its last picture; if DWM only has its
                // collapsed caption, its icon is drawn instead.
                if t != 0 && w.is_minimized() && src.cy < MIN_THUMB_H {
                    let _ = DwmUnregisterThumbnail(t);
                    (0, Rect::default())
                } else {
                    let (bw, bh) = ((CARD_W - 2.0 * PAD) * ds, (THUMB_H - PAD) * ds);
                    let k = if src.cx > 0 && src.cy > 0 {
                        (bw / src.cx as f32).min(bh / src.cy as f32)
                    } else {
                        0.0
                    };
                    let (tw, th) = (src.cx as f32 * k, src.cy as f32 * k);
                    let left = (card_left(i) + PAD) * ds + (bw - tw) / 2.0;
                    let top = (PAD + TITLE_H) * ds + (bh - th) / 2.0;
                    (
                        t,
                        Rect::new(
                            left.round() as i32,
                            top.round() as i32,
                            tw.round() as i32,
                            th.round() as i32,
                        ),
                    )
                }
            };
            st.thumbs.push(t);
            st.rects.push(r);
        }
        if !st.shown {
            st.shown = true;
            fade(st, 1.0);
        }
        update_thumbs(st, alpha(st).0);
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

/// Dock application `app`'s windows changed (`None`: it has none left): the cards follow, if
/// they are its.
pub fn update(app: &str, windows: Option<&[u64]>) {
    let Some(Some((at, area, bar, blur, dpi))) =
        with(|st| (st.shown && st.app == app).then(|| (st.at, st.area, st.bar.clone(), st.blur, st.dpi)))
    else {
        return;
    };
    match windows.filter(|w| !w.is_empty()) {
        Some(windows) => show(app, windows, at, area, &bar, blur, dpi),
        None => hide_now(),
    }
}

/// The dock application whose cards are shown.
pub fn app() -> Option<String> {
    with(|st| st.shown.then(|| st.app.clone())).flatten()
}

/// Fade the cards out now.
pub fn hide_now() {
    with(|st| {
        // SAFETY: a timer of our own window.
        unsafe {
            let _ = KillTimer(Some(st.hwnd), TIMER_HIDE);
        }
        if std::mem::take(&mut st.shown) {
            fade(st, 0.0);
        }
    });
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

/// A tick of the fade; at the end of a fade out the window is hidden.
fn tick(h: HWND) {
    let Some(gone) = with(|st| {
        let (a, done) = alpha(st);
        update_thumbs(st, a);
        if !done {
            return false;
        }
        // SAFETY: a timer of our own window.
        unsafe {
            let _ = KillTimer(Some(h), TIMER_FADE);
        }
        let gone = !st.shown;
        if gone {
            release(st);
            st.windows.clear();
            st.titles.clear();
        }
        gone
    }) else {
        return;
    };
    // SAFETY: plain window calls on our own window.
    unsafe {
        if gone {
            let _ = ShowWindow(h, SW_HIDE);
        } else {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

fn paint() {
    with(|st| {
        let (size, hwnd) = (st.size, st.hwnd);
        let a = alpha(st).0;
        let Some(g) = st.gfx.as_mut() else { return };
        let Some((rt, fresh)) = g.target(hwnd, size) else {
            return;
        };
        if fresh {
            // Bitmaps belonged to the previous target.
            st.bitmaps.clear();
        }
        // The backdrop is not faded (acrylic cannot be): only what is drawn on it.
        let back = Canvas::new(rt.clone(), &g.dw);
        let p = Canvas::new(rt.clone(), &g.dw).with_opacity(a);
        let s = g.scale;
        let c = &st.bar;
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let ok = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            let opacity = if st.blur { 0.72 } else { 0.98 };
            back.fill(
                gfx::rect(0.0, 0.0, size.0 as f32, size.1 as f32),
                0.0,
                c.background,
                opacity,
            );
            for (i, title) in st.titles.iter().enumerate() {
                let x = card_left(i) * s;
                let card = gfx::rect(x, PAD * s, x + CARD_W * s, (PAD + TITLE_H + THUMB_H) * s);
                let hovered = st.hover.filter(|h| h.0 == i);
                if hovered.is_some() {
                    p.fill(card, 8.0 * s, c.text, 0.09);
                }
                // (Room left for the close button.)
                let width = (CARD_W - 2.0 * PAD - CLOSE) * s;
                if let Some((layout, m)) = p.layout(title, &g.text, width) {
                    let at = (
                        (x + PAD * s).round(),
                        (PAD * s + (TITLE_H * s - m.height) / 2.0).round(),
                    );
                    p.draw_text(&layout, at, c.text, 1.0);
                }
                // The close button, on the hovered card: red under the mouse, as in Windows.
                if let Some((_, on_close)) = hovered {
                    let (cx, cy) = close_at(i);
                    let r = gfx::rect(cx * s, cy * s, (cx + CLOSE) * s, (cy + CLOSE) * s);
                    if on_close {
                        p.fill(r, 4.0 * s, c.warning, 1.0);
                    }
                    if let Some((layout, m)) = p.layout(CLOSE_GLYPH, &g.glyph, CLOSE * s) {
                        let at = (
                            (r.left + (CLOSE * s - m.width) / 2.0).round(),
                            (r.top + (CLOSE * s - m.height) / 2.0).round(),
                        );
                        p.draw_text(&layout, at, if on_close { c.background } else { c.text }, 1.0);
                    }
                }
                // No picture (minimized): the application's icon in a frame, and why.
                if st.thumbs.get(i) == Some(&0) {
                    let (top, h) = ((PAD + TITLE_H) * s, (THUMB_H - PAD) * s);
                    p.fill(
                        gfx::rect(x + PAD * s, top, x + (CARD_W - PAD) * s, top + h),
                        6.0 * s,
                        c.text,
                        0.06,
                    );
                    let minimized = st.windows.get(i).is_some_and(|&w| Win::from_id(w).is_minimized());
                    let note = minimized
                        .then(|| p.layout(crate::i18n::tr().peek_minimized, &g.text, width))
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
                            crate::ui::launcher::icon(exe, size as u32)
                                .and_then(|ic| gfx::bitmap(&rt, ic.size, &ic.bgra))
                        })
                        .clone();
                    if let Some(b) = bitmap {
                        let r = gfx::rect(left, icon_top, left + size, icon_top + size);
                        rt.DrawBitmap(&b, Some(&r), a, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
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
        WM_TIMER if wp.0 == TIMER_FADE => {
            tick(h);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_HIDE => {
            hide_now();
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
        // A click goes to the window, or closes it on its button; a middle click closes it.
        WM_LBUTTONUP | WM_MBUTTONUP => {
            let (x, y) = client_point(lp);
            if let Some(Some((w, on_close))) = with(|st| card_at(st, x, y).map(|(i, c)| (st.windows[i], c))) {
                if on_close || msg == WM_MBUTTONUP {
                    // (The cards follow once it is gone: see `update`.)
                    OUT.with(|o| o.borrow_mut().push(PeekCmd::Close(w)));
                } else {
                    OUT.with(|o| o.borrow_mut().push(PeekCmd::Go(w)));
                    hide_now();
                }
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
    fn cards() {
        assert_eq!(card_left(0), PAD);
        assert_eq!(card_left(2), PAD + 2.0 * (CARD_W + PAD));
        // The close button is inside its card's title row.
        let (cx, cy) = close_at(1);
        assert!(cx > card_left(1) && cx + CLOSE < card_left(1) + CARD_W);
        assert!(cy >= PAD && cy + CLOSE <= PAD + TITLE_H);
    }
}
