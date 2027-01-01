//! The wallpapers' button on the desktop: it fades in when the mouse comes near its corner of the main
//! monitor (`wallpaper:corner`), and a click brings five others out around it: the previous picture, the
//! next one, a favorite or not, never shown again, and the gallery. All of it goes once the mouse has
//! left.
//!
//! One window, right above the desktop and below every other, cut to its button while the others are
//! not out: the rest of the desktop stays free for the mouse. Main thread only.

use std::cell::RefCell;
use std::f32::consts::FRAC_PI_8;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL};
use windows::Win32::Graphics::Gdi::{BeginPaint, CreateRectRgn, EndPaint, InvalidateRect, SetWindowRgn, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::actions::WallpaperCmd;
use wixen_core::config::{BarConfig, ScreenCorner};
use wixen_core::geom::{Direction, Rect};

use crate::i18n::tr;
use crate::sys::wallpaper;
use crate::sys::win::Win;
use crate::sys::win32;
use crate::ui::gallery::{ease, mark, WHITE};
use crate::ui::gfx::{self, glyph, Canvas, Surface};
use crate::ui::label::{self, Anchor};
use crate::ui::launcher::items::glyph as more;
use crate::ui::{dock, pane, scene, shelf};

const CLASS: PCWSTR = w!("WixenCorner");
const TIMER_FRAME: usize = 1;
const TIMER_LEAVE: usize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The picture shown changed, or is a favorite or not.
const WM_ALBUM: u32 = WM_APP + 1;

/// How long all of it stays once the mouse is no longer near (ms).
const STAY: u32 = 600;
/// How long the button takes to fade in, and the others to come out (seconds).
const FADE_TIME: f32 = 0.25;
const OPEN_TIME: f32 = 0.2;

// (Sizes in DIPs.)
/// Side of the window, and how far the middle of the button is from both edges of the screen.
const SIDE: f32 = 160.0;
const INSET: f32 = 32.0;
/// How near to the button the mouse is for it to show.
const NEAR: f32 = 160.0;
/// From the button to those around it, and to their names.
const AROUND: f32 = 104.0;
const NAMES: f32 = 136.0;
/// Those around the button.
const OTHERS: usize = 5;

struct Corner {
    hwnd: HWND,
    /// The formats of the button's sign, and of the others'.
    gfx: Option<Surface<(IDWriteTextFormat, IDWriteTextFormat)>>,
    /// The monitor, and the window's place in its corner.
    screen: Rect,
    rect: Rect,
    corner: ScreenCorner,
    dpi: u32,
    bar: BarConfig,
    /// Of the buttons' ground.
    opacity: f32,
    /// The mouse is near, or left less than [`STAY`] ago (`leaving`).
    near: bool,
    leaving: bool,
    /// The others are out.
    open: bool,
    /// How much the button shows, and how far out the others are (0 to 1).
    shown: f32,
    out: f32,
    /// The one under the mouse: 0 for the button, then those around it.
    hit: Option<usize>,
    /// The last step of what moves (None: nothing does).
    stepped: Option<Instant>,
}

thread_local! {
    static ST: RefCell<Option<Corner>> = const { RefCell::new(None) };
}

/// Its window, once there is one; the same while it shows.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static SHOWN: AtomicIsize = AtomicIsize::new(0);

/// Run `f` on it unless there is none, or it is already borrowed (re-entrant messages).
fn with<R>(f: impl FnOnce(&mut Corner) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// The window, while it shows: what the desktop looks like.
pub fn window() -> Option<Win> {
    Some(SHOWN.load(Ordering::Relaxed)).filter(|h| *h != 0).map(Win)
}

/// What button `i`, one of those around, does.
fn command(i: usize) -> WallpaperCmd {
    match i {
        1 => WallpaperCmd::Previous,
        2 => WallpaperCmd::Next,
        3 => WallpaperCmd::Favorite(None),
        4 => WallpaperCmd::Ban(None),
        _ => WallpaperCmd::Gallery,
    }
}

/// The picture on the desktop is a favorite.
fn favorite() -> bool {
    wallpaper::shown().is_some_and(|(p, _)| p.favorite)
}

impl Corner {
    fn new(hwnd: HWND) -> Corner {
        Corner {
            hwnd,
            gfx: None,
            screen: Rect::new(0, 0, 0, 0),
            rect: Rect::new(0, 0, 0, 0),
            corner: ScreenCorner::BottomRight,
            dpi: 96,
            bar: BarConfig::default(),
            opacity: 1.0,
            near: false,
            leaving: false,
            open: false,
            shown: 0.0,
            out: 0.0,
            hit: None,
            stepped: None,
        }
    }

    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    /// The corner is on the right, and at the bottom.
    fn sides(&self) -> (bool, bool) {
        use ScreenCorner::*;
        (
            matches!(self.corner, TopRight | BottomRight),
            matches!(self.corner, BottomLeft | BottomRight),
        )
    }

    /// In the window, `away` from the button towards `i`: from along the edge of the screen above or
    /// below it, the first one, to along the other edge, the last one.
    fn spot(&self, i: usize, away: f32) -> (f32, f32) {
        let turn = i.saturating_sub(1) as f32 * FRAC_PI_8;
        let away = if i == 0 { 0.0 } else { away };
        let at = |end: bool, d: f32| self.scale() * if end { SIDE - INSET - d } else { INSET + d };
        let (right, bottom) = self.sides();
        (at(right, away * turn.cos()), at(bottom, away * turn.sin()))
    }

    fn radius(&self, i: usize) -> f32 {
        self.scale() * if i == 0 { 20.0 } else { 18.0 }
    }

    /// The button at a point of the window.
    fn under(&self, (x, y): (i32, i32)) -> Option<usize> {
        let there = if self.open { OTHERS } else { 0 };
        (0..=there).find(|&i| {
            let (cx, cy) = self.spot(i, AROUND);
            (x as f32 - cx).hypot(y as f32 - cy) <= self.radius(i)
        })
    }

    fn on_screen(&self, (x, y): (f32, f32)) -> (i32, i32) {
        (self.rect.x + x as i32, self.rect.y + y as i32)
    }

    /// Everything that moves, `dt` seconds later. False: nothing does any more.
    fn step(&mut self, dt: f32) -> bool {
        let goal = |on: bool| if on { 1.0 } else { 0.0 };
        let (shown, out) = (goal(self.near), goal(self.open));
        let (fade, spread) = (dt / FADE_TIME, dt / OPEN_TIME);
        self.shown += (shown - self.shown).clamp(-fade, fade);
        self.out += (out - self.out).clamp(-spread, spread);
        (self.shown, self.out) != (shown, out)
    }

    fn draw(&self, p: &Canvas, (big, small): &(IDWriteTextFormat, IDWriteTextFormat)) {
        let p = p.faded(ease(self.shown));
        let out = ease(self.out);
        let star = if favorite() { more::STAR_FILL } else { more::STAR };
        let signs = [
            glyph::PHOTO,
            glyph::PREVIOUS,
            glyph::NEXT,
            star,
            glyph::BLOCKED,
            glyph::TILES,
        ];
        // (The button last, over those that come out of it.)
        for (i, sign) in signs.into_iter().enumerate().rev() {
            let p = if i == 0 { p.faded(1.0) } else { p.faded(out) };
            let (at, on) = (self.spot(i, AROUND * out), self.hit == Some(i));
            p.fill_circle(at, self.radius(i), 0, self.opacity);
            if on {
                p.fill_circle(at, self.radius(i), WHITE, 0.18);
            }
            let format = if i == 0 { big } else { small };
            mark(&p, &sign.to_string(), format, at, WHITE, if on { 1.0 } else { 0.9 });
        }
    }
}

fn create() -> Option<HWND> {
    win32::register_class(CLASS, Some(wndproc));
    // SAFETY: plain window creation; the class is registered.
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Wixen-Shell wallpapers button"),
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
    Some(h)
}

/// The picture shown changed, or is a favorite or not. From any thread.
pub fn refresh() {
    let h = WINDOW.load(Ordering::Relaxed);
    if h != 0 {
        // SAFETY: a message to our own window, which is dropped if it is gone.
        let _ = unsafe { PostMessageW(Some(HWND(h as _)), WM_ALBUM, WPARAM(0), LPARAM(0)) };
    }
}

/// In that corner of the main monitor: its rectangle, its work area and its DPI (None: nowhere), with
/// the bar's look and the dock's `opacity` (not its blur: it would not show on so small a place). Called
/// again whenever something may have changed.
pub fn update(on: Option<(Rect, Rect, u32)>, corner: Option<ScreenCorner>, bar: &BarConfig, opacity: f32) {
    let Some(((screen, work, dpi), corner)) = on.zip(corner).filter(|_| wallpaper::enabled()) else {
        return hide();
    };
    if ST.with(|s| s.try_borrow().is_ok_and(|c| c.is_none())) {
        let Some(h) = create() else { return };
        ST.with(|s| *s.borrow_mut() = Some(Corner::new(h)));
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
    }
    let moved = with(|c| {
        (c.screen, c.corner, c.dpi, c.opacity) = (screen, corner, dpi, opacity);
        if c.bar != *bar {
            c.bar = bar.clone();
        }
        let (side, (right, bottom)) = ((SIDE * c.scale()) as i32, c.sides());
        let at = |r: Rect| {
            let x = if right { r.right() - side } else { r.x };
            let y = if bottom { r.bottom() - side } else { r.y };
            Rect::new(x, y, side, side)
        };
        // (Beside the dock only if it goes that far.)
        let rect = Some(at(work)).filter(|r| !dock::covers(*r));
        let rect = rect.unwrap_or_else(|| at(dock::room(work)));
        (std::mem::replace(&mut c.rect, rect) != rect && window().is_some()).then_some(c.hwnd)
    });
    if let Some(h) = moved.flatten() {
        place(h);
        wake(h);
    }
}

/// Not there any more (turned off, classic Windows).
pub fn hide() {
    let h = with(|c| {
        (c.near, c.leaving, c.open, c.hit) = (false, false, false, None);
        (c.shown, c.out) = (0.0, 0.0);
        // (The mouse finds nothing there.)
        c.rect = Rect::new(0, 0, 0, 0);
        c.hwnd
    });
    if let Some(h) = h.filter(|_| window().is_some()) {
        place(h);
    }
}

/// Drop the Direct2D objects before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    ST.with(|s| s.borrow_mut().take());
}

/// The mouse is there on the screen.
pub fn mouse(x: i32, y: i32) {
    let Some((h, was, near, middle)) = with(|c| {
        let (cx, cy) = c.on_screen(c.spot(0, 0.0));
        let far = ((x - cx) as f32).hypot((y - cy) as f32);
        let near = c.rect.w > 0 && c.screen.contains(x, y) && far <= NEAR * c.scale();
        (c.hwnd, c.near, near, (cx, cy))
    }) else {
        return;
    };
    // SAFETY: timers of our own window.
    unsafe {
        if near && !was && desktop_at(middle) {
            with(|c| c.near = true);
            place(h);
            wake(h);
        } else if was && with(|c| std::mem::replace(&mut c.leaving, !near)) == Some(near) {
            if near {
                let _ = KillTimer(Some(h), TIMER_LEAVE);
            } else {
                SetTimer(Some(h), TIMER_LEAVE, STAY, None);
            }
        }
    }
}

/// Nothing covers the desktop there.
fn desktop_at((x, y): (i32, i32)) -> bool {
    // SAFETY: plain window queries.
    let root = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
    // (Ours may still fade out.)
    matches!(
        Win::from_hwnd(root).class().as_str(),
        "Progman" | "WorkerW" | "WixenCorner"
    )
}

/// Put the window at its place, right above the desktop, cut to its button unless the others are out.
fn place(h: HWND) {
    let Some((r, there, cut)) = with(|c| {
        let ((x, y), half) = (c.spot(0, 0.0), c.radius(0) + 2.0);
        let cut = [x - half, y - half, x + half, y + half].map(|v| v.round() as i32);
        let all = c.open || c.out > 0.0;
        (c.rect, c.near || c.shown > 0.0, (!all).then_some(cut))
    }) else {
        return;
    };
    SHOWN.store(if there { h.0 as isize } else { 0 }, Ordering::Relaxed);
    // SAFETY: plain calls on our own window, outside the borrow (they send messages); the region is
    // Windows' once given.
    unsafe {
        if !there {
            let _ = ShowWindow(h, SW_HIDE);
            return;
        }
        SetWindowRgn(h, cut.map(|[a, b, c, d]| CreateRectRgn(a, b, c, d)), false);
        let flags = SWP_SHOWWINDOW | SWP_NOACTIVATE;
        let _ = match shelf::above_desktop(h) {
            Some(after) => SetWindowPos(h, Some(after), r.x, r.y, r.w, r.h, flags),
            None => SetWindowPos(h, None, r.x, r.y, r.w, r.h, flags | SWP_NOZORDER),
        };
    }
}

/// Something changed: draw it, and what moves from there on.
fn wake(h: HWND) {
    with(|c| _ = c.stepped.get_or_insert_with(Instant::now));
    // SAFETY: plain calls on our own window.
    unsafe {
        SetTimer(Some(h), TIMER_FRAME, 15, None);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

fn frame(h: HWND) {
    let Some((moves, less)) = with(|c| {
        let last = c.stepped.replace(Instant::now());
        // (Without animations, all of it at once.)
        let dt = if c.bar.animate {
            last.map_or(0.0, |t| t.elapsed().as_secs_f32().min(0.1))
        } else {
            60.0
        };
        let was = (c.shown > 0.0, c.out > 0.0);
        let moves = c.step(dt);
        if !moves {
            c.stepped = None;
        }
        (moves, was.0 && c.shown == 0.0 || was.1 && c.out == 0.0)
    }) else {
        return;
    };
    // SAFETY: plain calls on our own window.
    unsafe {
        if !moves {
            let _ = KillTimer(Some(h), TIMER_FRAME);
        }
        let _ = InvalidateRect(Some(h), None, false);
    }
    if less {
        place(h);
    }
}

/// The mouse is at `at` in the window (None: it left): the button there stands out, with its name.
fn hover(h: HWND, at: Option<(i32, i32)>) {
    let changed = with(|c| {
        let hit = at.and_then(|at| c.under(at));
        std::mem::replace(&mut c.hit, hit) != hit
    });
    if changed == Some(true) {
        name();
        wake(h);
    }
}

/// The name of the button under the mouse, beyond it.
fn name() {
    let what = with(|c| {
        let i = c.hit.filter(|&i| i > 0 && c.open)?;
        let (x, y) = c.on_screen(c.spot(i, NAMES));
        let toward = if c.sides().0 { Direction::Left } else { Direction::Right };
        Some((i, Anchor { x, y, toward }, c.screen, c.bar.clone(), c.dpi))
    });
    match what.flatten() {
        Some((i, at, area, bar, dpi)) => {
            let text = (tr().wallpaper_item)(&command(i), favorite());
            label::show(text, at, area, &bar, dpi);
        }
        None => label::hide(),
    }
}

/// The others come out of the button, or go back.
fn open(h: HWND, on: bool) {
    with(|c| c.open = on);
    name();
    place(h);
    wake(h);
}

fn click(h: HWND, at: (i32, i32)) {
    let Some((hit, was)) = with(|c| (c.under(at), c.open)) else {
        return;
    };
    let Some(i) = hit.filter(|i| *i > 0) else {
        return open(h, hit.is_some() && !was);
    };
    let what = command(i);
    match what {
        WallpaperCmd::Gallery => open(h, false),
        WallpaperCmd::Favorite(_) => {}
        // The next picture comes in from there.
        _ => _ = with(|c| scene::next_from(c.on_screen(c.spot(i, AROUND)))),
    }
    wallpaper::command(what);
}

fn paint(h: HWND) {
    with(|c| {
        let mut gfx = c.gfx.take();
        let surface = Surface::ensure(&mut gfx, c.scale(), &c.bar.font, |dw, _, s| {
            let sign = |size: f32| gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, size * s, false);
            Some((sign(20.0)?, sign(15.0)?))
        })?;
        let (rt, _) = surface.target(h, (c.rect.w, c.rect.h), pane::Look::default())?;
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let ok = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            c.draw(&Canvas::new(rt.clone(), &surface.dw), surface);
            rt.EndDraw(None, None).is_ok()
        };
        surface.show(ok);
        c.gfx = gfx;
        Some(())
    });
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let point = || ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint(h);
            let _ = EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        // As part of the desktop, it leaves the keyboard where it is.
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ALBUM => {
            if with(|c| c.hit.is_some()) == Some(true) {
                name();
            }
            let _ = InvalidateRect(Some(h), None, false);
        }
        WM_TIMER if wp.0 == TIMER_FRAME => frame(h),
        WM_TIMER => {
            let _ = KillTimer(Some(h), TIMER_LEAVE);
            with(|c| (c.near, c.leaving, c.hit) = (false, false, None));
            open(h, false);
        }
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            hover(h, Some(point()));
        }
        WM_MOUSELEAVE => hover(h, None),
        WM_LBUTTONUP => click(h, point()),
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_go_around_their_corner() {
        use ScreenCorner::*;
        for corner in [TopLeft, TopRight, BottomLeft, BottomRight] {
            let mut c = Corner::new(HWND::default());
            (c.corner, c.dpi) = (corner, 144);
            let side = SIDE * c.scale();
            let spots: Vec<_> = (0..=OTHERS).map(|i| (c.spot(i, AROUND), c.radius(i))).collect();
            for (i, &((x, y), r)) in spots.iter().enumerate() {
                let inside = |v: f32| v - r >= 0.0 && v + r <= side;
                assert!(inside(x) && inside(y), "{corner:?} {i}: {x} {y}");
                for &((x2, y2), r2) in &spots[i + 1..] {
                    assert!((x - x2).hypot(y - y2) > r + r2, "{corner:?} {i}");
                }
                // Those around it only once they are out.
                c.open = false;
                assert_eq!(c.under((x as i32, y as i32)), (i == 0).then_some(0));
                c.open = true;
                assert_eq!(c.under((x as i32, y as i32)), Some(i));
            }
            let (x, y) = c.spot(0, 0.0);
            assert_eq!((x > side / 2.0, y > side / 2.0), c.sides());
        }
    }

    #[test]
    fn comes_and_goes_little_by_little() {
        let mut c = Corner::new(HWND::default());
        assert!(!c.step(0.1));
        (c.near, c.open) = (true, true);
        assert!(c.step(0.1) && c.shown > 0.0 && c.shown < 1.0 && c.out < 1.0);
        while c.step(0.1) {}
        assert_eq!((c.shown, c.out), (1.0, 1.0));
        (c.near, c.open) = (false, false);
        while c.step(0.1) {}
        assert_eq!((c.shown, c.out), (0.0, 0.0));
    }
}
