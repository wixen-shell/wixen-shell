//! The windows of a dock application, above its hovered icon (beside it with the dock on a side
//! of the screen): one card per window with its title
//! and a live thumbnail (its last picture while minimized, else its application's icon). A click
//! goes to that window, its close button (on the hovered card) or a middle click closes it
//! ([`drain`]). The cards fade in and out (the whole window, its backdrop included), stay
//! while the mouse is over them, and go a moment after the mouse leaves them and the icon.
//! A click on the icon ([`expand`]) opens the view, over the whole work area: the screen darkens
//! and blurs, as behind a floating window ([`set_dim`]: not the bar nor the dock, above it), the
//! cards' panel dissolves and their pictures fly one after the other to rows in the middle
//! (as in GNOME's activities: the windows' relative sizes kept, the rows centred), titled above,
//! with a square "+" at the end (a new window, unless the application is known to be
//! single-instance); the hovered picture grows a little. The view stays until a window is picked,
//! a click outside the pictures, Escape, or the focus going elsewhere. Drawn like the dock (the
//! bar's colours and font); activated only as that view. Main thread only.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::POINT;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    PAINTSTRUCT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::{Direction, Rect};

use crate::sys::win::Win;
use crate::sys::win32;
use crate::ui::dim::VeilLook;
use crate::ui::gfx::{self, Canvas, Surface};
use crate::ui::label::Anchor;
use crate::ui::pane::{self, Look};

const CLASS: PCWSTR = w!("WixenPeek");
const TIMER_HIDE: usize = 1;
const TIMER_FADE: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The view lost the focus (handled outside `WM_ACTIVATE`: the state may be borrowed).
const WM_PEEK_INACTIVE: u32 = WM_APP + 72;
/// Time to go from the icon to the cards (or back) before they hide.
const HIDE_MS: u32 = 300;
const FADE_MS: f32 = 120.0;
/// How long a window closed from the view counts as just closed (`State::closed`).
const CLOSE_FOCUS: Duration = Duration::from_secs(1);
/// "ChromeClose" in Segoe Fluent Icons.
const CLOSE_GLYPH: &str = "\u{E8BB}";
/// "Add" in Segoe Fluent Icons.
const ADD_GLYPH: &str = "\u{E710}";

// Cards above the icon, in DIPs (scaled by the monitor DPI).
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

// The view, in DIPs.
/// Its pictures, to the windows' size (at most: they shrink to fit the screen).
const VIEW_SCALE: f32 = 0.6;
/// Part of the work area the pictures may take.
const VIEW_FILL: (f32, f32) = (0.92, 0.86);
const V_GAP: f32 = 32.0;
/// The title strip above each picture, and its close button.
pub(crate) const V_TITLE: f32 = 24.0;
pub(crate) const V_CLOSE: f32 = 20.0;
/// Opacity of the cards of a view.
const V_CARD: f32 = 0.8;
/// The "+" square.
const V_PLUS: f32 = 64.0;
/// Each picture flies to its place in `GROW_MS`, `STAGGER_MS` after the one before.
const GROW_MS: f32 = 300.0;
const STAGGER_MS: f32 = 35.0;
/// The hovered picture grows this much, in `HOVER_MS`.
const LIFT: f32 = 0.03;
const HOVER_MS: f32 = 140.0;
/// Margin of a card of the view around its title and picture.
const V_MARGIN: f32 = 10.0;
/// The wheel goes to the next application: its pictures slide this far (DIPs) out, in
/// `LEAVE_MS`, the next one's slide in from the other side.
const SLIDE: f32 = 160.0;
const LEAVE_MS: f32 = 160.0;
/// One notch of the wheel.
const WHEEL_DELTA: i32 = 120;

/// Where the view's pictures come from.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Entry {
    /// Their cards above the dock icon (opened again: where they are).
    Cards,
    /// Sliding in, fading in, from the right (`1`: the next application), the left (`-1`) or
    /// below (`0`: `appview`).
    Slide(i32),
}

/// What a card asks for.
pub enum PeekCmd {
    /// Go to that window.
    Go(u64),
    /// Close it.
    Close(u64),
    /// The "+" of the view: a new window of that dock application.
    New(String),
}

struct Formats {
    text: IDWriteTextFormat,
    /// The view's titles.
    small: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    add: IDWriteTextFormat,
}

struct State {
    hwnd: HWND,
    gfx: Option<Surface<Formats>>,
    /// Screen position and size.
    pos: (i32, i32),
    size: (i32, i32),
    /// Shown, or fading in (false while fading out).
    shown: bool,
    /// Where it was asked for: the dock application, the point, the area, the look.
    app: String,
    at: Anchor,
    area: Rect,
    bar: BarConfig,
    dpi: u32,
    /// The view over the work area (until hidden), with its "+" or not; the window styled for it
    /// (transparent) or for the cards (their backdrop).
    expanded: bool,
    plus: bool,
    styled_view: bool,
    /// Since when the view darkens the screen.
    veil_at: Instant,
    /// Where the focus goes back when the view is dismissed.
    prev_fg: HWND,
    /// The windows shown, their titles, DWM thumbnails (0: none) and their source sizes.
    windows: Vec<u64>,
    titles: Vec<String>,
    thumbs: Vec<isize>,
    srcs: Vec<(i32, i32)>,
    /// Their executables (the icon of a card without picture), and those icons.
    exes: Vec<String>,
    bitmaps: HashMap<String, ID2D1Bitmap>,
    /// The hovered card ("+" is the last), and whether on its close button; the one hovered
    /// before (shrinking back in the view), and when the hover changed.
    hover: Option<(usize, bool)>,
    unhover: Option<usize>,
    hover_at: Instant,
    /// The view's flight, since `grow_at` (client pixels): the cards' panel dissolving from
    /// `panel_from` to `panel_to`, the pictures from `pics_from` to `pics_to`, and the "+".
    grow_at: Instant,
    panel_from: D2D_RECT_F,
    panel_to: D2D_RECT_F,
    pics_from: Vec<D2D_RECT_F>,
    pics_to: Vec<D2D_RECT_F>,
    plus_at: Option<D2D_RECT_F>,
    /// The cards' panel dissolves (coming from the cards); the pictures fade in (sliding in).
    panel: bool,
    entering: bool,
    /// Going to another application with the wheel: the way, since when the pictures slide
    /// out, the application next; and the wheel's rest (smaller than a notch).
    leaving: Option<(i32, Instant, String)>,
    wheel: i32,
    /// The window's opacity (0..1), eased from `from` to `to` since `since`.
    from: f32,
    to: f32,
    since: Instant,
    /// The window last closed from here, and when: it or a window of its application may take
    /// the focus as it goes (Teams, Arke), which does not close the view.
    closed: Option<(u64, Instant)>,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    static OUT: RefCell<Vec<PeekCmd>> = const { RefCell::new(Vec::new()) };
    static DIM: Cell<VeilLook> = const { Cell::new(VeilLook { dark: 0, blur: 0 }) };
}

/// How the screen darkens and blurs behind the view (from its next opening, or image).
pub fn set_dim(look: VeilLook) {
    DIM.set(look);
}

/// Run `f` on the state unless it is already borrowed (re-entrant window messages).
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// What the cards asked for since the last call.
pub fn drain() -> Vec<PeekCmd> {
    OUT.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

fn ms_since(at: Instant) -> f32 {
    at.elapsed().as_secs_f32() * 1000.0
}

fn ease(ms: f32, since: Instant) -> (f32, bool) {
    let t = (ms_since(since) / ms).min(1.0);
    (1.0 - (1.0 - t).powi(3), t >= 1.0)
}

/// Ease out with a little overshoot (`t` in 0..1): a picture landing.
fn ease_back(t: f32) -> f32 {
    let (c1, u) = (1.2, t - 1.0);
    1.0 + (c1 + 1.0) * u * u * u + c1 * u * u
}

fn scale(st: &State) -> f32 {
    st.dpi as f32 / 96.0
}

/// The window's opacity now, and whether the fade is over.
fn alpha(st: &State) -> (f32, bool) {
    let t = (ms_since(st.since) / FADE_MS).min(1.0);
    (st.from + (st.to - st.from) * (1.0 - (1.0 - t) * (1.0 - t)), t >= 1.0)
}

fn lerp_rect(a: D2D_RECT_F, b: D2D_RECT_F, e: f32) -> D2D_RECT_F {
    let l = |x: f32, y: f32| x + (y - x) * e;
    gfx::rect(
        l(a.left, b.left),
        l(a.top, b.top),
        l(a.right, b.right),
        l(a.bottom, b.bottom),
    )
}

fn shift(r: D2D_RECT_F, dx: f32, dy: f32) -> D2D_RECT_F {
    gfx::rect(r.left + dx, r.top + dy, r.right + dx, r.bottom + dy)
}

/// `r` grown by `g` around its centre.
fn grown(r: D2D_RECT_F, g: f32) -> D2D_RECT_F {
    let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
    gfx::rect(
        cx + (r.left - cx) * g,
        cy + (r.top - cy) * g,
        cx + (r.right - cx) * g,
        cy + (r.bottom - cy) * g,
    )
}

fn to_rect(r: D2D_RECT_F) -> Rect {
    let (l, t) = (r.left.round() as i32, r.top.round() as i32);
    Rect::new(l, t, r.right.round() as i32 - l, r.bottom.round() as i32 - t)
}

/// Whether the view's pictures have all landed.
fn landed(st: &State) -> bool {
    ms_since(st.grow_at) >= GROW_MS + STAGGER_MS * st.windows.len() as f32
}

/// Growth of the view's picture `i` (1: none): the hovered one grows, the one before shrinks back.
fn lift(st: &State, i: usize) -> f32 {
    let e = ease(HOVER_MS, st.hover_at).0;
    let on = match (st.hover.map(|h| h.0), st.unhover) {
        (Some(h), _) if h == i => e,
        (_, Some(u)) if u == i => 1.0 - e,
        _ => 0.0,
    };
    1.0 + LIFT * on
}

/// The view's picture `i` now (client pixels): on its way (after the one before it), then with
/// its hover growth.
fn pic(st: &State, i: usize) -> D2D_RECT_F {
    let r = grown(
        lerp_rect(st.pics_from[i], st.pics_to[i], ease_back(travel(st, i))),
        lift(st, i),
    );
    shift(r, slid(st).0, 0.0)
}

/// How far the view's picture `i` is on its way (0..1): after the one before it.
fn travel(st: &State, i: usize) -> f32 {
    ((ms_since(st.grow_at) - i as f32 * STAGGER_MS) / GROW_MS).clamp(0.0, 1.0)
}

/// Going to another application: how far (pixels) the pictures slid out, and their opacity.
fn slid(st: &State) -> (f32, f32) {
    match &st.leaving {
        Some((dir, since, _)) => {
            let e = ease(LEAVE_MS, *since).0;
            (-*dir as f32 * SLIDE * scale(st) * e, 1.0 - e)
        }
        None => (0.0, 1.0),
    }
}

/// Opacity of the view's picture `i` (and its title): fading in or out.
fn pic_alpha(st: &State, i: usize) -> f32 {
    let entering = if st.entering { travel(st, i) } else { 1.0 };
    entering * slid(st).1
}

/// The view's "+" now and its opacity: in once the pictures land, out with them.
fn plus_now(st: &State) -> Option<(D2D_RECT_F, f32)> {
    let (dx, a) = slid(st);
    let r = st.plus_at?;
    Some((shift(r, dx, 0.0), a * ease(GROW_MS, st.grow_at).0))
}

/// Animate (fade, flight, hover) at the next ticks.
fn run(st: &State) {
    // SAFETY: a timer of our own window.
    unsafe {
        let _ = SetTimer(Some(st.hwnd), TIMER_FADE, 15, None);
    }
}

/// Fade the window to `to` from where it is.
fn fade(st: &mut State, to: f32) {
    st.from = alpha(st).0;
    st.to = to;
    st.since = Instant::now();
    run(st);
}

/// Left edge of card `i` (DIPs).
fn card_left(i: usize) -> f32 {
    PAD + i as f32 * (CARD_W + PAD)
}

/// The close button of card `i` (DIPs: left, top).
fn close_at(i: usize) -> (f32, f32) {
    (card_left(i) + CARD_W - PAD / 2.0 - CLOSE, PAD + (TITLE_H - CLOSE) / 2.0)
}

/// The close button of the view's picture `p` (client pixels, `s` per DIP), in its title strip.
pub(crate) fn view_close(p: D2D_RECT_F, s: f32) -> D2D_RECT_F {
    let (c, top) = (V_CLOSE * s, p.top - (V_TITLE * s + V_CLOSE * s) / 2.0);
    gfx::rect(p.right - c, top, p.right, top + c)
}

/// The card of picture `p` of a view (`s` pixels per DIP): its title strip and the picture, with a
/// margin.
pub(crate) fn view_card(p: D2D_RECT_F, s: f32) -> D2D_RECT_F {
    let m = V_MARGIN * s;
    gfx::rect(p.left - m, p.top - V_TITLE * s - m / 2.0, p.right + m, p.bottom + m)
}

/// The card or picture under the client point ("+" is the last), and whether on its close button.
fn card_at(st: &State, x: i32, y: i32) -> Option<(usize, bool)> {
    let s = scale(st);
    let (x, y) = (x as f32, y as f32);
    let inside = |r: D2D_RECT_F| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y);
    if st.expanded {
        let hit = (0..st.windows.len())
            .map(|i| (i, pic(st, i)))
            .find(|&(_, p)| inside(view_card(p, s)));
        if let Some((i, p)) = hit {
            return Some((i, inside(view_close(p, s))));
        }
        return plus_now(st)
            .filter(|(r, _)| inside(*r))
            .map(|_| (st.windows.len(), false));
    }
    let (x, y) = (x / s, y / s);
    let i = (0..st.windows.len())
        .find(|&i| (card_left(i)..card_left(i) + CARD_W).contains(&x) && (PAD..PAD + TITLE_H + THUMB_H).contains(&y))?;
    let (cx, cy) = close_at(i);
    Some((i, (cx..cx + CLOSE).contains(&x) && (cy..cy + CLOSE).contains(&y)))
}

/// `n` cards at `s` pixels per DIP, at `at`, inside `area`.
fn frame(n: usize, s: f32, at: Anchor, area: Rect) -> Rect {
    let (w, h) = (
        (card_left(n) * s).round() as i32,
        ((PAD * 2.0 + TITLE_H + THUMB_H) * s).round() as i32,
    );
    at.place(w, h, area)
}

/// Card `i`'s picture (client pixels at `s` per DIP): its window's thumbnail (source `src`
/// pixels) in the window's proportions, or (no thumbnail) the whole picture place.
fn card_pic(i: usize, src: (i32, i32), s: f32) -> D2D_RECT_F {
    let (bw, bh) = ((CARD_W - 2.0 * PAD) * s, (THUMB_H - PAD) * s);
    let (left, top) = ((card_left(i) + PAD) * s, (PAD + TITLE_H) * s);
    if src.0 <= 0 || src.1 <= 0 {
        return gfx::rect(left, top, left + bw, top + bh);
    }
    let k = (bw / src.0 as f32).min(bh / src.1 as f32);
    let (tw, th) = (src.0 as f32 * k, src.1 as f32 * k);
    let (l, t) = (left + (bw - tw) / 2.0, top + (bh - th) / 2.0);
    gfx::rect(l, t, l + tw, t + th)
}

/// The view of windows whose thumbnails are `srcs` pixels ((0, 0): none), with "+" or not, at
/// `s` pixels per DIP, over a `w` × `h` work area: each picture and the "+" square. As in
/// GNOME's activities: the windows keep their relative sizes (at most `max` of theirs;
/// one without picture as big as the first with one), in order on the number of rows that shows
/// them biggest (rows balanced by width), each row centred, its pictures centred on its line,
/// "+" at the end of the last.
pub(crate) fn view_layout(
    srcs: &[(i32, i32)],
    plus: bool,
    max: f32,
    s: f32,
    w: f32,
    h: f32,
) -> (Vec<D2D_RECT_F>, Option<D2D_RECT_F>) {
    let sized = |&(sw, sh): &(i32, i32)| (sw > 0 && sh > 0).then_some((sw as f32, sh as f32));
    let fallback = srcs.iter().find_map(sized).unwrap_or((w, w * 0.625));
    let sizes: Vec<(f32, f32)> = srcs.iter().map(|src| sized(src).unwrap_or(fallback)).collect();
    let (gap, title, side) = (V_GAP * s, V_TITLE * s, V_PLUS * s);
    let (avail_w, avail_h) = (w * VIEW_FILL.0, h * VIEW_FILL.1);
    let total: f32 = sizes.iter().map(|z| z.0).sum::<f32>().max(1.0);
    let tallest = |row: &[usize]| row.iter().map(|&i| sizes[i].1).fold(0.0, f32::max);
    // `r` rows, and the scale they allow.
    let arrange = |r: usize| {
        let mut rows: Vec<Vec<usize>> = vec![Vec::new(); r];
        let mut before = 0.0;
        for (i, z) in sizes.iter().enumerate() {
            rows[(((before + z.0 / 2.0) / total * r as f32) as usize).min(r - 1)].push(i);
            before += z.0;
        }
        rows.retain(|row| !row.is_empty());
        let last = rows.len().saturating_sub(1);
        let mut f = max;
        for (k, row) in rows.iter().enumerate() {
            let fixed = gap * (row.len() - 1) as f32 + if plus && k == last { gap + side } else { 0.0 };
            let width: f32 = row.iter().map(|&i| sizes[i].0).sum();
            f = f.min((avail_w - fixed) / width);
        }
        let heights: f32 = rows.iter().map(|row| tallest(row)).sum();
        let fixed = rows.len() as f32 * title + gap * last as f32;
        (rows, f.min((avail_h - fixed) / heights.max(1.0)).max(0.02))
    };
    // More rows only for pictures clearly bigger.
    let (rows, f) =
        (2..=sizes.len().max(1)).map(arrange).fold(
            arrange(1),
            |best, next| {
                if next.1 > best.1 * 1.05 {
                    next
                } else {
                    best
                }
            },
        );
    let last = rows.len().saturating_sub(1);
    let band = |k: usize, row: &[usize]| {
        let t = tallest(row) * f;
        if plus && k == last {
            t.max(side)
        } else {
            t
        }
    };
    let block: f32 = rows
        .iter()
        .enumerate()
        .map(|(k, row)| title + band(k, row))
        .sum::<f32>()
        + gap * last as f32;
    let mut y = (h - block) / 2.0;
    let mut pics = vec![gfx::rect(0.0, 0.0, 0.0, 0.0); sizes.len()];
    let mut plus_at = None;
    for (k, row) in rows.iter().enumerate() {
        let with_plus = plus && k == last;
        let width = row.iter().map(|&i| sizes[i].0 * f).sum::<f32>()
            + gap * (row.len() - 1) as f32
            + if with_plus { gap + side } else { 0.0 };
        let mut x = (w - width) / 2.0;
        let mid = y + title + band(k, row) / 2.0;
        for &i in row {
            let (pw, ph) = (sizes[i].0 * f, sizes[i].1 * f);
            pics[i] = gfx::rect(x, mid - ph / 2.0, x + pw, mid + ph / 2.0);
            x += pw + gap;
        }
        if with_plus {
            plus_at = Some(gfx::rect(x, mid - side / 2.0, x + side, mid + side / 2.0));
        }
        y += title + band(k, row) + gap;
    }
    (pics, plus_at)
}

/// `w` was closed from here a moment ago (`State::closed`).
fn just_closed(st: &State, w: u64) -> bool {
    st.closed.is_some_and(|(c, t)| c == w && t.elapsed() < CLOSE_FOCUS)
}

/// The thumbnails where their cards or pictures are now.
fn update_thumbs(st: &State) {
    let s = scale(st);
    for (i, (&t, &src)) in st
        .thumbs
        .iter()
        .zip(&st.srcs)
        .enumerate()
        .filter(|(_, (t, _))| **t != 0)
    {
        let (r, a) = match st.expanded {
            true => (pic(st, i), pic_alpha(st, i)),
            false => (card_pic(i, src, s), 1.0),
        };
        // The window just closed: its application may paint it (Teams: white, its logo) while
        // its card goes.
        let a = if just_closed(st, st.windows[i]) { 0.0 } else { a };
        // SAFETY: a thumbnail we registered.
        unsafe {
            let _ = DwmUpdateThumbnailProperties(t, &crate::ui::alert::thumb_props(to_rect(r), a * 255.0));
        }
    }
}

/// The whole monitor of work area `area`, or of a bar.
pub(super) fn monitor_of(area: Rect) -> Rect {
    let centre = POINT {
        x: area.x + area.w / 2,
        y: area.y + area.h / 2,
    };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `mi` outlives the call.
    let ok = unsafe { GetMonitorInfoW(MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() };
    if ok {
        crate::sys::win::rect_from(mi.rcMonitor)
    } else {
        area
    }
}

/// Unregister the thumbnails.
fn release(st: &mut State) {
    st.srcs.clear();
    for t in st.thumbs.drain(..).filter(|t| *t != 0) {
        // SAFETY: a thumbnail we registered.
        unsafe {
            let _ = DwmUnregisterThumbnail(t);
        }
    }
}

/// Show the cards of dock application `app`'s `windows` at `at`, kept inside `area`; or keep them if they are already shown. Not while the
/// view is open: the hovered icons leave it as it is.
pub fn show(app: &str, windows: &[u64], at: Anchor, area: Rect, bar: &BarConfig, dpi: u32) {
    open(app, windows, at, area, bar, dpi, None, Entry::Cards);
}

/// The icon was clicked: the view of `app`'s `windows` over `area`, flying from their cards
/// above the icon, with "+" if `plus`. It takes the focus (Escape, a click elsewhere).
#[allow(clippy::too_many_arguments)]
pub fn expand(app: &str, windows: &[u64], at: Anchor, area: Rect, bar: &BarConfig, dpi: u32, plus: bool) {
    // (The view open: it slides to that application, as with the wheel.)
    if view_app().is_some() {
        view_to(app);
        return;
    }
    open(app, windows, at, area, bar, dpi, Some(plus), Entry::Cards);
}

/// `appview`: the view of `app`'s `windows` over `area` (rising into place), with "+" if
/// `plus`; or, open, close it.
pub fn toggle_view(app: &str, windows: &[u64], area: Rect, bar: &BarConfig, dpi: u32, plus: bool) {
    if with(|st| st.expanded && st.shown) == Some(true) {
        dismiss(true);
        return;
    }
    let at = Anchor {
        x: area.x + area.w / 2,
        y: area.bottom(),
        toward: Direction::Up,
    };
    open(app, windows, at, area, bar, dpi, Some(plus), Entry::Slide(0));
}

/// The application whose windows the view shows (or is going to), while open (the dock marks
/// its icon).
pub fn view_app() -> Option<String> {
    with(|st| (st.expanded && st.shown).then(|| st.leaving.as_ref().map_or_else(|| st.app.clone(), |l| l.2.clone())))
        .flatten()
}

/// The wheel in the view: to the next application (`dir` 1) or the previous one (-1), in dock
/// order, round the ends.
fn switch(dir: i32) {
    let apps = crate::ui::dock::apps();
    slide_to(|from| Some((crate::ui::dock::neighbour(&apps, from, dir)?.0, dir)));
}

/// A dock icon clicked while the view is open: on to its application's windows, sliding the
/// way the icon is from the one shown.
fn view_to(app: &str) {
    let apps = crate::ui::dock::apps();
    let pos = |a: &str| apps.iter().position(|x| x.0 == a);
    slide_to(|from| Some((app.to_string(), if pos(app)? < pos(from).unwrap_or(0) { -1 } else { 1 })));
}

/// While the view is open, slide its pictures out towards the application `pick` gives (from
/// the one shown or going to be), and that one's in.
fn slide_to(pick: impl FnOnce(&str) -> Option<(String, i32)>) {
    let moved = with(|st| {
        if !(st.expanded && st.shown) {
            return false;
        }
        let from = st.leaving.as_ref().map_or(&st.app, |l| &l.2);
        let Some((next, dir)) = pick(from) else {
            return false;
        };
        if next == *from {
            // (Already there, or its only application.)
            return false;
        }
        match &mut st.leaving {
            // (Faster than the slide: on to the one after.)
            Some(l) => (l.0, l.2) = (dir, next),
            None => st.leaving = Some((dir, Instant::now(), next)),
        }
        (st.hover, st.unhover) = (None, None);
        run(st);
        true
    });
    if moved == Some(true) {
        crate::ui::dock::repaint();
    }
}

/// The cards above the icon, or (`view`: with "+" or not) the view over the area, its pictures
/// coming from `entry`.
#[allow(clippy::too_many_arguments)]
fn open(
    app: &str,
    windows: &[u64],
    at: Anchor,
    area: Rect,
    bar: &BarConfig,
    dpi: u32,
    view: Option<bool>,
    entry: Entry,
) {
    if ST.with(|s| s.borrow().is_none()) {
        win32::register_class(CLASS, Some(wndproc));
        let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell peek")) else {
            return;
        };
        let now = Instant::now();
        let none = gfx::rect(0.0, 0.0, 0.0, 0.0);
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                gfx: None,
                pos: (0, 0),
                size: (0, 0),
                shown: false,
                app: String::new(),
                at,
                area,
                bar: bar.clone(),
                dpi,
                expanded: false,
                plus: false,
                styled_view: false,
                veil_at: now,
                prev_fg: HWND::default(),
                windows: Vec::new(),
                titles: Vec::new(),
                thumbs: Vec::new(),
                srcs: Vec::new(),
                exes: Vec::new(),
                bitmaps: HashMap::new(),
                hover: None,
                unhover: None,
                hover_at: now,
                grow_at: now,
                panel_from: none,
                panel_to: none,
                pics_from: Vec::new(),
                pics_to: Vec::new(),
                plus_at: None,
                panel: false,
                entering: false,
                leaving: None,
                wheel: 0,
                from: 0.0,
                to: 0.0,
                since: now,
                closed: None,
            })
        });
        pane::style_window(h, true);
        crate::ui::fade::set_layered(h, true);
    }
    let placed = with(|st| {
        // SAFETY: a timer of our own window.
        unsafe {
            let _ = KillTimer(Some(st.hwnd), TIMER_HIDE);
        }
        if view.is_none() && st.expanded && st.shown {
            return None;
        }
        let ds = dpi as f32 / 96.0;
        let plus = view == Some(true);
        // shortcut: as many cards as fit in the work area; past that, a scroll would be needed.
        let wide = match at.toward {
            Direction::Up | Direction::Down => area.w,
            Direction::Right => area.right() - at.x,
            Direction::Left => at.x - area.x,
        };
        let fit = (((wide as f32 / ds - PAD) / (CARD_W + PAD)).floor() as usize).max(1);
        let windows: Vec<u64> = windows.iter().copied().take(fit).collect();
        // (Slid out, the pictures come back in: to another application and back, before they were out.)
        let same = st.app == app && st.windows == windows && st.expanded == view.is_some() && st.plus == plus;
        if st.shown && same && entry == Entry::Cards {
            return None;
        }
        Surface::ensure(&mut st.gfx, ds, &bar.font, |dw, font, s| {
            Some(Formats {
                text: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 12.5 * s, true)?,
                small: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 11.0 * s, true)?,
                glyph: gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 10.0 * s, false)?,
                add: gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 24.0 * s, false)?,
            })
        })?;
        release(st);
        // (The icons are cached by `launcher::icon`: a failed one is tried again next time.)
        st.bitmaps.clear();
        st.titles = windows.iter().map(|&w| Win::from_id(w).title()).collect();
        st.exes = windows.iter().map(|&w| Win::from_id(w).exe_path()).collect();
        st.windows = windows;
        (st.hover, st.unhover) = (None, None);
        // The live pictures.
        for &id in &st.windows {
            let w = Win::from_id(id);
            // SAFETY: a thumbnail of a live window into our own window.
            let (t, src) = unsafe {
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
                    (0, (0, 0))
                } else {
                    (t, (src.cx, src.cy))
                }
            };
            st.thumbs.push(t);
            st.srcs.push(src);
        }
        let was = std::mem::replace(&mut st.expanded, view.is_some());
        st.plus = plus;
        let cards = frame(st.windows.len(), ds, at, area);
        let r = if view.is_some() {
            // Over the whole monitor (the bar's margins darkened too), laid out in the work area.
            let screen = monitor_of(area);
            // Centred in what the dock leaves of the area, over which it shows.
            // shortcut: the dock's band is kept even where it does not show (classic taskbar).
            let room = crate::ui::dock::room(area);
            let (pics, plus_at) = view_layout(&st.srcs, plus, VIEW_SCALE, ds, room.w as f32, room.h as f32);
            let (ox, oy) = ((room.x - screen.x) as f32, (room.y - screen.y) as f32);
            let pics: Vec<D2D_RECT_F> = pics.into_iter().map(|r| shift(r, ox, oy)).collect();
            let plus_at = plus_at.map(|r| shift(r, ox, oy));
            // From the cards above the icon (opened again for another application: in place).
            let (dx, dy) = ((cards.x - screen.x) as f32, (cards.y - screen.y) as f32);
            st.panel_from = gfx::rect(dx, dy, dx + cards.w as f32, dy + cards.h as f32);
            let m = V_GAP * ds;
            st.panel_to =
                pics.iter()
                    .chain(&plus_at)
                    .fold(gfx::rect(f32::MAX, f32::MAX, f32::MIN, f32::MIN), |b, r| {
                        gfx::rect(
                            b.left.min(r.left - m),
                            b.top.min(r.top - m - V_TITLE * ds),
                            b.right.max(r.right + m),
                            b.bottom.max(r.bottom + m),
                        )
                    });
            let slide = SLIDE * ds;
            st.pics_from = match entry {
                Entry::Cards if was => pics.clone(),
                Entry::Cards => st
                    .srcs
                    .iter()
                    .enumerate()
                    .map(|(i, &src)| shift(card_pic(i, src, ds), dx, dy))
                    .collect(),
                Entry::Slide(0) => pics.iter().map(|&r| shift(r, 0.0, slide)).collect(),
                Entry::Slide(dir) => pics.iter().map(|&r| shift(r, dir as f32 * slide, 0.0)).collect(),
            };
            (st.panel, st.entering) = (entry == Entry::Cards && !was, entry != Entry::Cards);
            (st.pics_to, st.plus_at) = (pics, plus_at);
            screen
        } else {
            (st.pics_from, st.pics_to, st.plus_at) = (Vec::new(), Vec::new(), None);
            cards
        };
        (st.leaving, st.wheel) = (None, 0);
        st.grow_at = match was && entry == Entry::Cards {
            // (Already there: no flight, no panel.)
            true => Instant::now() - Duration::from_secs(10),
            false => Instant::now(),
        };
        (st.pos, st.size) = ((r.x, r.y), (r.w, r.h));
        let restyle = st.styled_view != view.is_some();
        st.styled_view = view.is_some();
        (st.app, st.at, st.area, st.bar, st.dpi) = (app.to_string(), at, area, bar.clone(), dpi);
        let opened = view.is_some() && !was;
        if opened {
            st.veil_at = Instant::now();
            // SAFETY: no arguments.
            st.prev_fg = unsafe { GetForegroundWindow() };
        }
        if !st.shown {
            st.shown = true;
            fade(st, 1.0);
        } else {
            run(st);
        }
        Some((st.hwnd, restyle, r, opened))
    })
    .flatten();
    let Some((h, restyle, r, opened)) = placed else {
        return;
    };
    if restyle {
        // (The view's shows the screen, as it is.)
        pane::style_window(h, view.is_none());
    }
    // SAFETY: plain window calls on our own windows.
    unsafe {
        if IsWindowVisible(h).as_bool() {
            let mut flags = SWP_NOACTIVATE;
            if view.is_some() && !opened {
                // Another application's: it stays under the bar and the dock, not even for a frame
                // over them.
                flags |= SWP_NOZORDER;
            }
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), r.x, r.y, r.w, r.h, flags);
            let _ = InvalidateRect(Some(h), None, false);
        } else {
            crate::ui::fade::set_opacity(h, 0.0);
            win32::show_topmost(h, r.x, r.y, r.w, r.h);
            // (From there on: its first frame may take longer to paint than the fade.)
            with(|st| st.since = Instant::now());
        }
    }
    // (Once the window is in place: the thumbnails are placed in it.)
    with(|st| update_thumbs(st));
    if opened {
        crate::sys::win::focus_window(Win::from_hwnd(h));
    }
    if view.is_some() {
        raise_panels();
        // (Its icon marked.)
        crate::ui::dock::repaint();
    }
}

/// The dock and the bar above the view, as they are: after it takes the focus (activated, it comes
/// to the top).
fn raise_panels() {
    crate::ui::dock::raise();
    crate::ui::bar::raise();
}

/// Dock application `app`'s windows changed (`None`: it has none left): the cards (or the
/// view) follow, if they are its.
pub fn update(app: &str, windows: Option<&[u64]>) {
    let Some(Some((at, area, bar, dpi, view))) = with(|st| {
        (st.shown && st.app == app).then(|| (st.at, st.area, st.bar.clone(), st.dpi, st.expanded.then_some(st.plus)))
    }) else {
        return;
    };
    match windows.filter(|w| !w.is_empty()) {
        Some(windows) => open(app, windows, at, area, &bar, dpi, view, Entry::Cards),
        None => dismiss(true),
    }
}

/// The dock application whose cards are shown.
pub fn app() -> Option<String> {
    with(|st| st.shown.then(|| st.app.clone())).flatten()
}

/// Fade the cards out now (not the view: it stays until dismissed).
pub fn hide_now() {
    if with(|st| st.expanded && st.shown) != Some(true) {
        dismiss(false);
    }
}

/// Fade the cards or the view out now; `restore`: the focus goes back to the window that had it
/// before the view.
fn dismiss(restore: bool) {
    let Some(Some((h, prev))) = with(|st| {
        // SAFETY: a timer of our own window.
        unsafe {
            let _ = KillTimer(Some(st.hwnd), TIMER_HIDE);
        }
        if !std::mem::take(&mut st.shown) {
            return None;
        }
        fade(st, 0.0);
        Some((st.hwnd, std::mem::take(&mut st.prev_fg)))
    }) else {
        return;
    };
    crate::ui::dock::repaint();
    // SAFETY: plain window calls.
    unsafe {
        if restore && GetForegroundWindow() == h && !prev.is_invalid() && IsWindow(Some(prev)).as_bool() {
            crate::sys::win::focus_window(Win::from_hwnd(prev));
        }
    }
}

/// Hide the cards in a moment, unless the mouse gets to them (or the dock shows them again).
pub fn hide_soon() {
    if let Some(h) = with(|st| (st.shown && !st.expanded).then_some(st.hwnd)).flatten() {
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

/// Where the view is, while open (the dock shows on its monitor).
pub fn view_area() -> Option<Rect> {
    with(|st| (st.expanded && st.shown).then(|| Rect::new(st.pos.0, st.pos.1, st.size.0, st.size.1))).flatten()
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

/// A tick of the animations; at the end of a fade out the window is hidden.
fn tick(h: HWND) {
    let Some((gone, next)) = with(|st| {
        let (a, faded) = alpha(st);
        crate::ui::fade::set_opacity(h, a * 255.0);
        update_thumbs(st);
        let gone = faded && !st.shown;
        // The pictures slid out: the next application's come in.
        let next = match &st.leaving {
            Some((dir, since, app)) if st.shown && ease(LEAVE_MS, *since).1 => Some((*dir, app.clone())),
            _ => None,
        };
        let still = !st.expanded
            || (landed(st) && st.leaving.is_none() && ease(HOVER_MS, st.hover_at).1 && ease(GROW_MS, st.veil_at).1);
        if gone || (faded && still) {
            // SAFETY: a timer of our own window.
            unsafe {
                let _ = KillTimer(Some(h), TIMER_FADE);
            }
        }
        if gone {
            release(st);
            st.windows.clear();
            st.titles.clear();
            (st.expanded, st.plus, st.leaving) = (false, false, None);
        }
        (gone, next)
    }) else {
        return;
    };
    if let Some((dir, app)) = next {
        let windows = crate::ui::dock::apps().into_iter().find(|a| a.0 == app).map(|a| a.1);
        let place = with(|st| (st.at, st.area, st.bar.clone(), st.dpi));
        match (windows, place) {
            (Some(windows), Some((at, area, bar, dpi))) => {
                let plus = !crate::ui::dock::is_single(&app);
                open(&app, &windows, at, area, &bar, dpi, Some(plus), Entry::Slide(dir));
            }
            // (Its windows closed meanwhile.)
            _ => dismiss(true),
        }
        return;
    }
    // SAFETY: plain window calls on our own window.
    unsafe {
        if gone {
            let _ = ShowWindow(h, SW_HIDE);
        } else {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

/// A window without picture (minimized): its application's icon in `place`, and why.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn no_picture(
    p: &Canvas,
    rt: &ID2D1RenderTarget,
    bitmaps: &mut HashMap<String, ID2D1Bitmap>,
    exe: &str,
    minimized: bool,
    place: D2D_RECT_F,
    fmt: &IDWriteTextFormat,
    s: f32,
    c: &BarConfig,
) {
    p.fill(place, 6.0 * s, c.text, 0.06);
    let width = place.right - place.left;
    let note = minimized
        .then(|| p.layout(crate::i18n::tr().peek_minimized, fmt, width))
        .flatten();
    let note_h = note.as_ref().map_or(0.0, |(_, m)| m.height + 6.0 * s);
    let size = (ICON * s).round();
    let icon_top = (place.top + (place.bottom - place.top - size - note_h) / 2.0).round();
    let left = (place.left + (width - size) / 2.0).round();
    let bitmap = bitmaps.get(exe).cloned().or_else(|| {
        let there = || {
            win32::redraw(CLASS);
            win32::redraw(crate::ui::shelf::CLASS);
        };
        let icon = crate::ui::launcher::icon_soon(exe, size as u32, there)??;
        let b = gfx::bitmap(rt, icon.size, &icon.bgra)?;
        bitmaps.insert(exe.to_string(), b.clone());
        Some(b)
    });
    if let Some(b) = bitmap {
        let r = gfx::rect(left, icon_top, left + size, icon_top + size);
        rt.DrawBitmap(&b, Some(&r), p.opacity(), D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
    }
    if let Some((layout, m)) = note {
        let at = (
            (place.left + (width - m.width) / 2.0).round(),
            icon_top + size + 6.0 * s,
        );
        p.draw_text(&layout, at, c.text, 0.6);
    }
}

/// Behind picture `r` of a view and its title: a card, for them to be readable over any window or
/// wallpaper, lighter under the mouse.
pub(crate) fn view_card_back(p: &Canvas, r: D2D_RECT_F, hovered: bool, s: f32, c: &BarConfig) {
    let card = view_card(r, s);
    p.fill(card, 8.0 * s, c.background, V_CARD);
    if hovered {
        p.fill(card, 8.0 * s, c.text, 0.12);
    }
}

/// A close button at `r`: red under the mouse, as in Windows.
pub(crate) fn close_button(p: &Canvas, r: D2D_RECT_F, on: bool, fmt: &IDWriteTextFormat, s: f32, c: &BarConfig) {
    if on {
        p.fill(r, 4.0 * s, c.warning, 1.0);
    }
    let side = r.right - r.left;
    if let Some((layout, m)) = p.layout(CLOSE_GLYPH, fmt, side) {
        let at = (
            (r.left + (side - m.width) / 2.0).round(),
            (r.top + (side - m.height) / 2.0).round(),
        );
        p.draw_text(&layout, at, if on { c.background } else { c.text }, 1.0);
    }
}

fn paint() {
    with(|st| {
        let (size, hwnd) = (st.size, st.hwnd);
        let (e, _) = ease(GROW_MS, st.grow_at);
        let veil = ease(GROW_MS, st.veil_at).0;
        // The view's pictures, where they are now and how opaque, and its "+".
        let pics: Vec<(D2D_RECT_F, f32)> = match st.expanded {
            true => (0..st.windows.len()).map(|i| (pic(st, i), pic_alpha(st, i))).collect(),
            false => Vec::new(),
        };
        let plus = plus_now(st);
        let dim = DIM.get();
        let look = match st.expanded {
            true => Look {
                blur: dim.blur,
                ..Look::default()
            },
            false => Look::new(&st.bar, st.bar.panels, false),
        };
        let Some(g) = st.gfx.as_mut() else { return };
        let Some((rt, fresh)) = g.target(hwnd, size, look) else {
            return;
        };
        if fresh {
            // Bitmaps belonged to the previous target.
            st.bitmaps.clear();
        }
        // (Coming with the darkness: opened from the cards, the window shows already.)
        g.fade_blur(if st.expanded { veil } else { 1.0 });
        let p = Canvas::new(rt.clone(), &g.dw);
        let s = g.scale;
        let c = &st.bar;
        let opacity = c.panels.opacity;
        let whole = gfx::rect(0.0, 0.0, size.0 as f32, size.1 as f32);
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let ok = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            if st.expanded {
                // The screen darkening, the cards' panel dissolving on its way to the pictures.
                p.fill(whole, 0.0, 0x000000, dim.dark as f32 / 255.0 * veil);
                if st.panel && e < 1.0 {
                    let panel = lerp_rect(st.panel_from, st.panel_to, e);
                    p.fill(panel, 8.0 * s, c.background, opacity * (1.0 - e));
                }
                for (i, (title, &(r, pa))) in st.titles.iter().zip(&pics).enumerate() {
                    let p = Canvas::new(rt.clone(), &g.dw).with_opacity(pa);
                    let hovered = st.hover.filter(|h| h.0 == i);
                    let strip = gfx::rect(r.left, r.top - V_TITLE * s, r.right, r.top);
                    view_card_back(&p, r, hovered.is_some(), s, c);
                    // (Room left for the close button.)
                    let width = (strip.right - strip.left - (V_CLOSE + 4.0) * s).max(0.0);
                    if let Some((layout, m)) = p.layout(title, &g.small, width) {
                        let at = (strip.left.round(), (strip.top + (V_TITLE * s - m.height) / 2.0).round());
                        p.draw_text(&layout, at, c.text, 0.9);
                    }
                    if let Some((_, on_close)) = hovered {
                        close_button(&p, view_close(r, s), on_close, &g.glyph, s, c);
                    }
                    if st.thumbs.get(i) == Some(&0) {
                        let minimized = st.windows.get(i).is_some_and(|&w| Win::from_id(w).is_minimized());
                        let exe = st.exes.get(i).cloned().unwrap_or_default();
                        no_picture(&p, &rt, &mut st.bitmaps, &exe, minimized, r, &g.text, s, c);
                    }
                }
                // "+": a new window, in the accent colour (brighter under the mouse), coming in
                // once the pictures land.
                if let Some((r, pa)) = plus {
                    let on = st.hover.is_some_and(|h| h.0 == st.windows.len());
                    let (rgb, ink) = (c.accent, 1.0);
                    let (fill, edge) = if on { (0.4, 1.0) } else { (0.2, 0.7) };
                    let q = Canvas::new(rt.clone(), &g.dw).with_opacity(pa);
                    q.fill(r, 10.0 * s, c.background, V_CARD);
                    q.fill(r, 10.0 * s, rgb, fill);
                    q.stroke(r, 10.0 * s, 1.5 * s, rgb, edge);
                    let side = r.right - r.left;
                    if let Some((layout, m)) = q.layout(ADD_GLYPH, &g.add, side) {
                        let at = (
                            (r.left + (side - m.width) / 2.0).round(),
                            (r.top + (side - m.height) / 2.0).round(),
                        );
                        q.draw_text(&layout, at, rgb, ink);
                    }
                }
            } else {
                p.fill(whole, 0.0, c.background, opacity);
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
                    if let Some((_, on_close)) = hovered {
                        let (cx, cy) = close_at(i);
                        let r = gfx::rect(cx * s, cy * s, (cx + CLOSE) * s, (cy + CLOSE) * s);
                        close_button(&p, r, on_close, &g.glyph, s, c);
                    }
                    if st.thumbs.get(i) == Some(&0) {
                        let minimized = st.windows.get(i).is_some_and(|&w| Win::from_id(w).is_minimized());
                        let exe = st.exes.get(i).cloned().unwrap_or_default();
                        let place = card_pic(i, (0, 0), s);
                        no_picture(&p, &rt, &mut st.bitmaps, &exe, minimized, place, &g.text, s, c);
                    }
                }
            }
            rt.EndDraw(None, None).is_ok()
        };
        // (Device lost: recreated at the next paint.)
        g.show(ok);
    });
}

fn client_point(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

/// The hovered card is now `hover`: whether it changed (to repaint). Another picture of the view
/// starts its hover growth.
fn set_hover(st: &mut State, hover: Option<(usize, bool)>) -> bool {
    let old = std::mem::replace(&mut st.hover, hover);
    if old.map(|o| o.0) != hover.map(|h| h.0) {
        st.unhover = old.map(|o| o.0);
        st.hover_at = Instant::now();
        if st.expanded {
            run(st);
        }
    }
    old != hover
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
            if with(|st| set_hover(st, card_at(st, x, y))) == Some(true) {
                let _ = InvalidateRect(Some(h), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(|st| set_hover(st, None));
            let _ = InvalidateRect(Some(h), None, false);
            hide_soon();
            LRESULT(0)
        }
        // A click goes to the window, or closes it on its button; a middle click closes it. On
        // "+", a new window; elsewhere in the view, the view goes.
        WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => {
            let (x, y) = client_point(lp);
            let Some((hit, app, expanded)) = with(|st| {
                (
                    card_at(st, x, y).map(|(i, c)| (st.windows.get(i).copied(), c)),
                    st.app.clone(),
                    st.expanded,
                )
            }) else {
                return LRESULT(0);
            };
            match hit {
                Some((Some(w), on_close)) if on_close || msg == WM_MBUTTONUP => {
                    // (The cards follow at once: the dock leaves out a window asked to close.)
                    OUT.with(|o| o.borrow_mut().push(PeekCmd::Close(w)));
                    with(|st| {
                        st.closed = Some((w, Instant::now()));
                        update_thumbs(st);
                    });
                }
                Some((Some(w), _)) if msg == WM_LBUTTONUP => {
                    OUT.with(|o| o.borrow_mut().push(PeekCmd::Go(w)));
                    dismiss(false);
                }
                Some((None, _)) if msg == WM_LBUTTONUP => {
                    OUT.with(|o| o.borrow_mut().push(PeekCmd::New(app)));
                    dismiss(true);
                }
                None if expanded => dismiss(true),
                _ => {}
            }
            LRESULT(0)
        }
        // In the view: the next (down) or previous (up) application.
        WM_MOUSEWHEEL => {
            let delta = (wp.0 >> 16) as u16 as i16 as i32;
            let steps = with(|st| {
                st.wheel += delta;
                let n = st.wheel / WHEEL_DELTA;
                st.wheel -= n * WHEEL_DELTA;
                n
            });
            for _ in 0..steps.unwrap_or(0).abs() {
                switch(-steps.unwrap_or(0).signum());
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wp.0 == 0x1B => {
            // Escape.
            dismiss(true);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let _ = PostMessageW(Some(h), WM_PEEK_INACTIVE, WPARAM(0), LPARAM(0));
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_PEEK_INACTIVE => {
            // The focus went elsewhere: the view goes. Not to the window just closed or another
            // of the view's (its application's next): the view takes it back.
            let fg = GetForegroundWindow();
            if fg != h && with(|st| st.expanded) == Some(true) {
                let id = Win::from_hwnd(fg).id();
                let ours = with(|st| {
                    st.closed
                        .is_some_and(|(w, t)| t.elapsed() < CLOSE_FOCUS && (w == id || st.windows.contains(&id)))
                });
                if ours == Some(true) {
                    crate::sys::win::focus_window(Win::from_hwnd(h));
                    raise_panels();
                } else {
                    dismiss(false);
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
        // Kept inside the area.
        let at = |x, y, toward| Anchor { x, y, toward };
        let d = frame(2, 1.0, at(100, 1000, Direction::Up), Rect::new(0, 0, 1920, 1080));
        assert_eq!((d.x, d.bottom()), (0, 1000));
        // Beside a dock on the left, on the right.
        let l = frame(2, 1.0, at(80, 540, Direction::Right), Rect::new(0, 0, 1920, 1080));
        assert_eq!((l.x, l.y + l.h / 2), (80, 540));
        let r = frame(2, 1.0, at(1840, 1070, Direction::Left), Rect::new(0, 0, 1920, 1080));
        assert_eq!((r.right(), r.bottom()), (1840, 1080));
    }

    /// (Nothing shows: its window stays transparent without its timer.)
    #[test]
    fn two_quick_notches_lead_back_to_the_view() {
        let (at, area) = (
            Anchor {
                x: 500,
                y: 900,
                toward: Direction::Up,
            },
            Rect::new(0, 0, 1000, 900),
        );
        let to = |view, entry| open("a", &[1], at, area, &BarConfig::default(), 96, view, entry);
        let leaving = || with(|st| st.leaving.is_some()).unwrap();
        to(None, Entry::Cards);
        with(|st| {
            st.expanded = true;
            st.leaving = Some((1, Instant::now(), "a".into()));
        });
        // The dock counts its windows meanwhile: the slide goes on.
        to(Some(false), Entry::Cards);
        assert!(leaving());
        // It ends where it started: the pictures come back in.
        to(Some(false), Entry::Slide(1));
        assert!(!leaving());
        release_graphics();
    }

    #[test]
    fn a_card_of_the_view_holds_title_and_close() {
        let p = gfx::rect(100.0, 100.0, 400.0, 300.0);
        let k = view_card(p, 1.0);
        let c = view_close(p, 1.0);
        assert!(k.left < p.left && k.right > p.right && k.bottom > p.bottom);
        assert!(c.top >= k.top && c.right <= k.right && c.bottom <= p.top);
    }

    fn overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    }

    #[test]
    fn view() {
        let (w, h) = (2560.0, 1400.0);
        // One window: `VIEW_SCALE` of its size, in the middle; "+" square, after it.
        let (pics, plus) = view_layout(&[(1600, 1000)], true, VIEW_SCALE, 1.0, w, h);
        assert!((pics[0].right - pics[0].left - 1600.0 * VIEW_SCALE).abs() < 0.01);
        let plus = plus.unwrap();
        assert_eq!(plus.right - plus.left, plus.bottom - plus.top);
        assert!(plus.left > pics[0].right && ((pics[0].left + plus.right) / 2.0 - w / 2.0).abs() < 1.0);
        // Many: on several rows, inside the area, none over another, titles included.
        let srcs = [
            (1920, 1080),
            (1280, 1000),
            (0, 0),
            (800, 600),
            (1920, 1080),
            (1000, 1300),
        ];
        let (pics, plus) = view_layout(&srcs, true, VIEW_SCALE, 1.0, w, h);
        let tops: Vec<i32> = pics.iter().map(|p| p.top as i32).collect();
        assert!(tops.iter().any(|t| *t != tops[0]), "one row: {tops:?}");
        let all: Vec<D2D_RECT_F> = pics.iter().map(|&p| view_card(p, 1.0)).chain(plus).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(a.left >= 0.0 && a.top >= 0.0 && a.right <= w && a.bottom <= h);
            assert!(all[i + 1..].iter().all(|b| !overlap(*a, *b)));
        }
    }

    #[test]
    fn landing_overshoots_a_little() {
        assert_eq!((ease_back(0.0), ease_back(1.0)), (0.0, 1.0));
        let top = (0..=100).map(|t| ease_back(t as f32 / 100.0)).fold(0.0, f32::max);
        assert!(top > 1.0 && top < 1.1);
    }
}
