//! The dock: the applications starred in the launcher, in a row at the bottom of a monitor, or
//! in a column on its left or right (`dock:position`).
//!
//! The app shows it while no window covers its place ([`spot`]) or with the mouse on that
//! screen edge ([`show`] / [`hide`]); or always, on the main monitor or on each one, its place
//! kept free of windows ([`set_fixed`]). A click on a pin opens a new window or instance of its application
//! ([`drain`]; a single-instance one shows its window), on an application not pinned the view
//! of its windows in the middle of the screen (`ui::peek::expand`), a drag reorders the icons, and an icon dragged out of the dock is unpinned. A mark under an icon
//! shows the application has windows ([`set_running`]), and a right click opens a menu (new
//! window, close its windows, file location, unpin). The other applications with windows
//! follow the pins, past a separator (a click or the menu, no drag; the menu pins them). The
//! hovered icon grows, and above it (or beside it, in a column) show its application's windows (`ui::peek`), or its name
//! when it has none (`ui::label`). Past the screen's width, the others scroll (the wheel). At
//! its end, past a separator, the buttons of `dock:button` (a dispatcher each).
//! The launcher comes out of it (`launcher:joined_dock`, [`invite`], [`join`]): they have a single
//! ground then, and the dock comes in and goes out with it.
//! The pins live in
//! `%APPDATA%\Wixen-Shell\dock-pins.txt`, one application id per line, in dock order.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_FULLSCREENAPP,
    ABN_POSCHANGED, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::{BarConfig, DockSide, Glass, MenuIcon};
use wixen_core::geom::{Direction, Insets, Rect};

use crate::sys::{autostart, win32};
use crate::ui::gfx::{self, Canvas, Surface};
use crate::ui::joint::{Ground, Sheet};
use crate::ui::label::Anchor;
use crate::ui::pane;

const CLASS: PCWSTR = w!("WixenDock");
const TIMER_ANIM: usize = 1;
/// The shell's notifications about the appbars, to a dock always shown.
const WM_APPBAR: u32 = WM_APP + 61;
const WM_MOUSELEAVE: u32 = 0x02A3;
const ANIM_MS: f32 = 160.0;
/// The same when its place or its shape changes, with the windows.
const CHANGE_MS: f32 = 240.0;
/// A clicked icon pulses this long (the application may take a while to show).
const PULSE_MS: f32 = 900.0;
/// An application asking for attention bounces this long (three hops, lower and lower).
const BOUNCE_MS: f32 = 1200.0;

// Layout, in DIPs (scaled by the monitor DPI), for icons of `ICON`: all of it scales with the
// configured size (`dock { size = ... }`).
const CELL: f32 = 56.0;
const ICON: f32 = 40.0;
const PAD: f32 = 8.0;
/// Room around the dock where the mouse keeps it shown, and above it below the views.
const MARGIN: f32 = 10.0;
/// How far a pressed icon moves before it is dragged.
const DRAG: f32 = 4.0;
/// Between the pins and the other applications, with a line in the middle.
const SEP: f32 = 13.0;
/// The hovered icon grows this much, bottom edge in place.
const MAG: f32 = 1.25;
/// Time constant of that growth.
const MAG_MS: f32 = 45.0;

// ── Pins ─────────────────────────────────────────────────────────────────────────────────────

fn pins_path() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("dock-pins.txt")
}

/// One per `dock N` bind (1 to 9, then 0).
const MAX_PINS: usize = 10;

/// One application id per line, without duplicates, at most `MAX_PINS`; after it, separated by
/// tabs, the AppUserModelIDs of the windows attached to it ([`attach`]).
fn parse(text: &str) -> Vec<Vec<String>> {
    let mut pins: Vec<Vec<String>> = Vec::new();
    for line in text.lines() {
        let ids: Vec<String> = line
            .split('\t')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        if ids.first().is_some_and(|id| !pins.iter().any(|p| p[0] == *id)) {
            pins.push(ids);
        }
    }
    pins.truncate(MAX_PINS);
    pins
}

/// `v` with its item `from` moved to index `to`.
fn moved<T>(mut v: Vec<T>, from: usize, to: usize) -> Vec<T> {
    if from < v.len() {
        let x = v.remove(from);
        v.insert(to.min(v.len()), x);
    }
    v
}

thread_local! {
    static PINS: RefCell<Option<Vec<Vec<String>>>> = const { RefCell::new(None) };
    /// The docks: the one that comes and goes, and those always shown (`fixed`).
    static ST: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
    /// Explorer's taskbar window when last looked for, and when.
    static TASKBAR: Cell<Option<(Instant, isize)>> = const { Cell::new(None) };
    /// The buttons at the end of the docks (`dock:button`): label, icon.
    static BUTTONS: RefCell<Vec<(String, MenuIcon)>> = const { RefCell::new(Vec::new()) };
    static OUT: RefCell<Vec<DockCmd>> = const { RefCell::new(Vec::new()) };
    /// Windows of docks gone, hidden, whose space is still to give back (`tell_shell`).
    static GONE: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

/// The pins, each with the AppUserModelIDs attached to it, in dock order.
fn entries() -> Vec<Vec<String>> {
    PINS.with(|p| {
        p.borrow_mut()
            .get_or_insert_with(|| parse(&crate::conf::read_own(&pins_path())))
            .clone()
    })
}

/// The pinned application ids, in dock order.
pub fn pins() -> Vec<String> {
    entries().iter().map(|p| p[0].clone()).collect()
}

/// Pinned application `id`, then the AppUserModelIDs of the windows attached to it: its
/// windows are those of these AppUserModelIDs (or of its executable, for windows without one).
pub fn pin_ids(id: &str) -> Vec<String> {
    entries()
        .into_iter()
        .find(|p| p[0] == id)
        .unwrap_or_else(|| vec![id.to_string()])
}

pub fn is_pinned(id: &str) -> bool {
    pins().iter().any(|p| p == id)
}

fn save(pins: Vec<Vec<String>>) {
    let text = pins.iter().map(|p| p.join("\t")).collect::<Vec<_>>().join("\n");
    if let Err(e) = crate::conf::write_atomic(&pins_path(), text) {
        tracing::warn!("dock: cannot save the pins: {e}");
    }
    PINS.with(|p| *p.borrow_mut() = Some(pins));
    relayout_all();
}

/// The pins `ids`, in that order, each keeping the windows attached to it.
fn set_pins(ids: Vec<String>) {
    let old = entries();
    save(
        ids.into_iter()
            .map(|id| old.iter().find(|p| p[0] == id).cloned().unwrap_or_else(|| vec![id]))
            .collect(),
    );
}

/// `pins` with the windows of AppUserModelID `aumid` attached to pin `pin` (only to it), or,
/// without `pin`, `pin`'s attached windows let go.
fn attached(mut pins: Vec<Vec<String>>, pin: &str, aumid: Option<&str>) -> Vec<Vec<String>> {
    for p in &mut pins {
        let id = p[0].clone();
        match aumid {
            Some(a) => {
                p.retain(|x| *x == id || !x.eq_ignore_ascii_case(a));
                if id == pin {
                    p.push(a.to_string());
                }
            }
            None if id == pin => p.truncate(1),
            None => {}
        }
    }
    pins
}

/// Pin `id` at the end of the dock, or unpin it. False when the dock is full (`id` not pinned).
pub fn toggle_pin(id: &str) -> bool {
    let mut pins = pins();
    match pins.iter().position(|p| p == id) {
        Some(i) => {
            pins.remove(i);
        }
        None if pins.len() >= MAX_PINS => return false,
        None => pins.push(id.to_string()),
    }
    set_pins(pins);
    true
}

// ── Single-instance applications ─────────────────────────────────────────────────────────────

/// Applications seen bringing back their window when opened again (no "+" in their view), one
/// id per line in `dock-single.txt`, next to the pins.
fn singles_path() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("dock-single.txt")
}

thread_local! {
    static SINGLES: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

pub fn is_single(id: &str) -> bool {
    SINGLES.with(|s| {
        s.borrow_mut()
            .get_or_insert_with(|| {
                let text = crate::conf::read_own(&singles_path());
                text.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(String::from)
                    .collect()
            })
            .iter()
            .any(|x| x == id)
    })
}

/// Application `id` is single-instance (it brought its window back), or not (it has two windows).
pub fn set_single(id: &str, on: bool) {
    if is_single(id) == on {
        return;
    }
    let list = SINGLES.with(|s| {
        let mut s = s.borrow_mut();
        let list = s.get_or_insert_with(Vec::new);
        match on {
            true => list.push(id.to_string()),
            false => list.retain(|x| x != id),
        }
        list.join("\n")
    });
    if let Err(e) = crate::conf::write_atomic(&singles_path(), list) {
        tracing::warn!("dock: cannot save the single-instance applications: {e}");
    }
}

/// How an application's windows stand: the mark under its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Open,
    /// One of them has the focus.
    Focused,
    /// One of them asks for attention (it flashes): the icon also bounces when it starts.
    Urgent,
}

/// An application with windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub mark: Mark,
    /// Its windows, shown above its icon when hovered (`ui::peek`).
    pub windows: Vec<u64>,
}

/// What the dock asks of the app, for a pinned application.
pub enum DockCmd {
    /// Button `.0` (of `dock:button`) clicked, on the dock of monitor `.1` (its key).
    Button(usize, String),
    /// Clicked (or "New window" in its menu): a new window or instance, on the monitor of that
    /// dock (its key).
    Open(String, String),
    /// From the menu: close all its windows.
    Close(String),
}

/// What the dock asked for since the last call.
pub fn drain() -> Vec<DockCmd> {
    OUT.with(|o| std::mem::take(&mut *o.borrow_mut()))
}

// ── Window ───────────────────────────────────────────────────────────────────────────────────

struct Gfx {
    glyph: IDWriteTextFormat,
    /// The position numbers.
    text: IDWriteTextFormat,
}

/// How a dock comes in and goes out.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Motion {
    /// From under the screen's edge.
    Slide,
    Fade,
    /// Fading over another one, of another shape at the same edge: together they stay opaque.
    Cross,
    /// From another place, that far from its own.
    Glide(i32, i32),
}

impl Motion {
    /// The usual one: at the bottom it slides, on a side it fades, the whole window with its
    /// backdrop (another monitor is often past that edge: a slide would show there).
    fn at(side: DockSide) -> Motion {
        match side {
            DockSide::Bottom => Motion::Slide,
            DockSide::Left | DockSide::Right => Motion::Fade,
        }
    }

    fn ms(self) -> f32 {
        match self {
            Motion::Slide | Motion::Fade => ANIM_MS,
            Motion::Cross | Motion::Glide(..) => CHANGE_MS,
        }
    }

    /// How far along at `t` (0..1) of its time, coming in or going out.
    fn eased(self, t: f32, coming: bool) -> f32 {
        match self {
            Motion::Slide | Motion::Glide(..) => 1.0 - (1.0 - t).powi(3),
            // (A fade slowing down would be over before it is seen.)
            Motion::Fade => t,
            Motion::Cross if coming => 1.0 - (1.0 - t).powi(2),
            Motion::Cross => t * t,
        }
    }
}

/// How the docks look: `dock:...`, and the bar's look.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub side: DockSide,
    /// Icon size (DIPs).
    pub icon: u32,
    pub extend: bool,
    pub per_monitor: bool,
    pub bar: &'a BarConfig,
    pub glass: Glass,
}

/// The band a dock always shown keeps at its monitor's edge (an appbar, as the bar).
#[derive(Clone, Copy, PartialEq)]
struct Reserve {
    side: DockSide,
    /// Asked of the shell, and given (what it should give, until it is `told`).
    want: Rect,
    got: Rect,
    told: bool,
    /// Never told (`Fixed::private`).
    private: bool,
    /// Explorer's taskbar it was registered with (0: not yet): a new one forgot it.
    taskbar: isize,
    /// An application is fullscreen over it (game, video), as the shell reports.
    covered: bool,
}

/// The places along and across a dock (its slots, the mouse) are as for one at the bottom: x
/// from its start, y growing to the screen edge; [`turn`] gives the window's pixels.
struct State {
    hwnd: HWND,
    side: DockSide,
    /// Its monitor (`Monitor::key`).
    key: String,
    /// Always shown, its band kept free of windows.
    fixed: Option<Reserve>,
    /// No longer wanted, or replaced: gone for good once it is out (`let_go`).
    leaving: bool,
    /// Work area and DPI of its monitor.
    work: Rect,
    /// Where it goes, at its edge: the work area, or the band kept for it.
    area: Rect,
    dpi: u32,
    /// Icon size (`dock:size`, DIPs).
    icon: u32,
    /// The bar's look, and its margin: the dock's too (`margins`).
    bar: BarConfig,
    glass: Glass,
    /// All along its edge of the work area (`dock:extend`).
    extend: bool,
    /// Its other applications are those of its monitor (`dock:per_monitor`).
    per_monitor: bool,
    /// Where the icons start in the window (centred in it, but at its start when extended).
    inset: i32,
    /// The others' room (from, to, past the pins and before the buttons:
    /// `others_room`).
    room: (f32, f32),
    /// How far the applications not pinned scroll at most (pixels), past the screen's edge;
    /// where they are, and where they ease to.
    max_scroll: f32,
    scroll: f32,
    scroll_to: f32,
    /// The application not pinned last brought into sight (it got the focus, or asks for it).
    followed: Option<String>,
    /// Shown fraction (0..1), animated from `from` to `to` by `motion` since `since` (None: from
    /// its next step on: drawing it the first time takes longer than the animation).
    from: f32,
    to: f32,
    since: Option<Instant>,
    motion: Motion,
    pos: (i32, i32),
    size: (i32, i32),
    hover: Option<usize>,
    /// Position numbers shown on the icons.
    numbers: bool,
    /// Icon pressed, and where.
    press: Option<(usize, i32, i32)>,
    /// The pressed icon is being dragged: the cursor.
    drag: Option<(i32, i32)>,
    gfx: Option<Surface<Gfx>>,
    /// By parsing name and pixel size.
    bitmaps: HashMap<(String, u32), ID2D1Bitmap>,
    /// The clicked application, pulsing since then.
    pulse: Option<(String, Instant)>,
    /// The slot whose name the label shows.
    label_slot: Option<usize>,
    /// Applications with windows, and how they stand.
    running: HashMap<String, Running>,
    /// Applications that started asking for attention, bouncing since then.
    bounce: HashMap<String, Instant>,
    /// The other applications with windows (id, name), after the pins.
    others: Vec<(String, String)>,
    /// Growth of each slot (1 = none), easing towards the hover, as of `mag_at`.
    mag: Vec<f32>,
    mag_at: Instant,
    /// Its icons moved since it was drawn.
    stale: bool,
    /// Its ground is the one it shares with the launcher, `sheet`. Its window stays in its place:
    /// what it shows comes in and goes out with that ground ([`away`]).
    joined: bool,
    sheet: Option<Sheet>,
}

/// Run `f` on dock `h`'s state unless it is already borrowed (re-entrant window messages).
fn with<R>(h: HWND, f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| {
        s.try_borrow_mut()
            .ok()
            .and_then(|mut g| g.iter_mut().find(|st| st.hwnd == h).map(f))
    })
}

/// Run `f` on the dock that comes and goes, if there is one.
fn roaming<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| {
        s.try_borrow_mut()
            .ok()
            .and_then(|mut g| g.iter_mut().find(|st| st.fixed.is_none() && !st.leaving).map(f))
    })
}

/// Every dock's window, but those leaving.
fn docks() -> Vec<HWND> {
    ST.with(|s| {
        s.try_borrow()
            .map(|g| g.iter().filter(|st| !st.leaving).map(|st| st.hwnd).collect())
            .unwrap_or_default()
    })
}

fn scale(st: &State) -> f32 {
    st.dpi as f32 / 96.0 * st.icon as f32 / ICON
}

/// How much of its animation's time has passed (0..1).
fn elapsed(st: &State) -> f32 {
    let since = st.since.map_or(0.0, |s| s.elapsed().as_secs_f32() * 1000.0);
    (since / st.motion.ms()).min(1.0)
}

fn visible(st: &State) -> f32 {
    st.from + (st.to - st.from) * st.motion.eased(elapsed(st), st.to > 0.0)
}

/// The same, but whole on its way from another place.
fn in_sight(st: &State) -> f32 {
    match st.motion {
        Motion::Glide(..) => st.to,
        _ => visible(st),
    }
}

/// `r`, in a dock `thick` across laid out as at the bottom, for one at `side` (turned to a
/// column; on the left the screen edge is on the other side).
fn turn(side: DockSide, thick: f32, r: D2D_RECT_F) -> D2D_RECT_F {
    match side {
        DockSide::Bottom => r,
        DockSide::Right => gfx::rect(r.top, r.left, r.bottom, r.right),
        DockSide::Left => gfx::rect(thick - r.bottom, r.left, thick - r.top, r.right),
    }
}

/// `r` with x and y swapped.
fn swapped(r: Rect) -> Rect {
    Rect::new(r.y, r.x, r.h, r.w)
}

/// The dock's margin (to its screen edge, at its ends when extended) in the bar's look: at the
/// bottom, as the bar at the top. On a side, all of the gaps: in line with the bar's sides and
/// with the tops and bottoms of the windows.
fn margins(side: DockSide, bar: &BarConfig) -> (i32, i32) {
    match side {
        DockSide::Bottom => bar.margin,
        DockSide::Left | DockSide::Right => (bar.margin.1, bar.margin.1),
    }
}

/// Its length, along its screen edge.
fn length(st: &State) -> i32 {
    match st.side {
        DockSide::Bottom => st.size.0,
        DockSide::Left | DockSide::Right => st.size.1,
    }
}

/// Left edge of slot `i` (DIPs, unscaled): the `np` pins, then the others past the separator.
fn left(np: usize, i: usize) -> f32 {
    PAD + i as f32 * CELL + if i >= np { SEP } else { 0.0 }
}

/// The application of slot `i`: a pin or one of the others.
fn item_id(st: &State, i: usize) -> Option<String> {
    let pins = pins();
    match i.checked_sub(pins.len()) {
        None => pins.get(i).cloned(),
        Some(j) => st.others.get(j).map(|o| o.0.clone()),
    }
}

/// Size and position for the current items, centred at the edge of its area.
fn place(st: &mut State) {
    let (r, inset, max_scroll) = rect_in(
        st.side,
        st.area,
        scale(st),
        (pins().len(), st.others.len(), buttons()),
        margins(st.side, &st.bar),
        st.extend,
    );
    (st.pos, st.size, st.inset) = ((r.x, r.y), (r.w, r.h), inset);
    st.room = others_room(
        length(st) as f32,
        inset as f32,
        scale(st),
        pins().len(),
        st.others.len(),
        buttons(),
    );
    st.max_scroll = max_scroll as f32;
    st.scroll = st.scroll.min(st.max_scroll);
    st.scroll_to = st.scroll_to.min(st.max_scroll);
}

/// Thickness of the dock at scale `s` (its height at the bottom).
fn thickness(s: f32) -> i32 {
    ((PAD * 2.0 + CELL) * s).round() as i32
}

/// How many buttons (`dock:button`) end the docks.
fn buttons() -> usize {
    BUTTONS.with(|b| b.borrow().len())
}

/// The buttons at the end of the docks: label, icon.
pub fn set_buttons(new: Vec<(String, MenuIcon)>) {
    if BUTTONS.with(|b| b.replace(new.clone())) != new {
        relayout_all();
    }
}

/// Width (DIPs) of `nb` buttons at the end of `n` icons, their separator included.
fn tail(n: usize, nb: usize) -> f32 {
    nb as f32 * CELL + if n > 0 && nb > 0 { SEP } else { 0.0 }
}

/// The dock at scale `s` with `pins` pins, `others` other applications and `nb` buttons,
/// centred at the edge `side` of `area` with `margin` (to that edge, at its ends) or all along
/// it (`extend`, its icons from its start); where its icons start in it, and how far the others
/// scroll when they do not all fit in the length.
fn rect_in(
    side: DockSide,
    area: Rect,
    s: f32,
    (pins, others, nb): (usize, usize, usize),
    margin: (i32, i32),
    extend: bool,
) -> (Rect, i32, i32) {
    // A column: laid out as at the bottom of the area turned.
    let work = match side {
        DockSide::Bottom => area,
        DockSide::Left | DockSide::Right => swapped(area),
    };
    let sep = if others == 0 { 0.0 } else { SEP };
    let end = tail(pins + others, nb);
    let all = ((PAD * 2.0 + (pins + others) as f32 * CELL + sep + end) * s).round() as i32;
    // (The pins always show, a few of the others, and the buttons.)
    let widest = (work.w - 2 * margin.1).max(((left(pins, pins + 2) + end) * s) as i32);
    let icons = all.min(widest);
    let (x, w) = if extend {
        (work.x + margin.1, widest)
    } else {
        (work.x + (work.w - icons) / 2, icons)
    };
    let h = thickness(s);
    let r = Rect::new(x, work.bottom() - margin.0 - h, w, h);
    (
        match side {
            DockSide::Bottom => r,
            DockSide::Right => swapped(r),
            DockSide::Left => Rect {
                x: area.x + margin.0,
                ..swapped(r)
            },
        },
        if extend { 0 } else { (w - icons) / 2 },
        all - icons,
    )
}

/// In a dock `w` long whose icons start at `inset` (scale `s`, `np` pins, `no` others, `nb`
/// buttons): the others' room, from past the pins to before the buttons; they start at its
/// start. (Extended, `inset` is 0: the buttons at the dock's end.)
fn others_room(w: f32, inset: f32, s: f32, np: usize, no: usize, nb: usize) -> (f32, f32) {
    (inset + left(np, np) * s, w - inset - (PAD + tail(np + no, nb)) * s)
}

/// The button (0..) at slot `i`, after the others.
fn button_at(st: &State, np: usize, i: usize) -> Option<usize> {
    i.checked_sub(np + st.others.len()).filter(|&b| b < buttons())
}

/// Where button `b` starts along the dock, at the end of the icons.
fn button_x(st: &State, b: usize) -> f32 {
    (length(st) - st.inset) as f32 - (PAD + (buttons() - b) as f32 * CELL) * scale(st)
}

/// Where slot `i` starts along the dock, the others scrolled (the buttons stay at the end).
fn slot_x(st: &State, np: usize, i: usize) -> f32 {
    if let Some(b) = button_at(st, np, i) {
        return button_x(st, b);
    }
    match i.checked_sub(np) {
        None => st.inset as f32 + left(np, i) * scale(st),
        Some(j) => st.room.0 + j as f32 * CELL * scale(st) - st.scroll,
    }
}

/// The range along the dock the others show in (past the separator, to the end of the icons or to the
/// buttons' separator).
fn others_clip(st: &State) -> (f32, f32) {
    let s = scale(st);
    let (l, r) = st.room;
    let r = match buttons() {
        0 => r + PAD * s,
        _ => r + SEP / 2.0 * s - 1.0,
    };
    (l - SEP / 2.0 * s + 1.0, r)
}

/// Scroll so that slot `i` (one of the others) is whole in sight.
fn reveal(st: &mut State, np: usize, i: usize) {
    let s = scale(st);
    let (l, r) = others_clip(st);
    let at = st.room.0 + (i - np) as f32 * CELL * s;
    // Its left edge at `l` at least, its right edge at `r` at most.
    let to = st.scroll_to.min(at - l - (SEP / 2.0 - 1.0) * s).max(at + CELL * s - r);
    st.scroll_to = to.clamp(0.0, st.max_scroll);
}

/// Where the dock goes at the edge of `work` (monitor DPI `dpi`), out to that edge, even while
/// it is hidden: a window there leaves it no room.
/// shortcut: while hidden, the other applications counted are those of its last showing.
pub fn spot(work: Rect, dpi: u32, look: Look) -> Rect {
    let s = dpi as f32 / 96.0 * look.icon as f32 / ICON;
    let n = (pins().len(), roaming(|st| st.others.len()).unwrap_or(0), buttons());
    let (r, ..) = rect_in(look.side, work, s, n, margins(look.side, look.bar), look.extend);
    to_edge(look.side, r, work)
}

/// `r` out to the edge `side` of `work`.
fn to_edge(side: DockSide, r: Rect, work: Rect) -> Rect {
    match side {
        DockSide::Bottom => Rect::from_ltrb(r.x, r.y, r.right(), work.bottom()),
        DockSide::Left => Rect::from_ltrb(work.x, r.y, r.right(), r.bottom()),
        DockSide::Right => Rect::from_ltrb(r.x, r.y, work.right(), r.bottom()),
    }
}

/// Pixels from its place (x, y) for the shown fraction `v`: it slides in whole from under the
/// work area.
/// shortcut: with a monitor right below, the slide shows on it; clip it if that setup matters.
fn offset(st: &State, v: f32) -> (i32, i32) {
    let left = |d: i32| ((1.0 - v) * d as f32).round() as i32;
    match st.motion {
        _ if st.joined => (0, 0),
        Motion::Slide => (0, left(st.size.1 + st.bar.margin.0)),
        Motion::Glide(x, y) => (left(x), left(y)),
        Motion::Fade | Motion::Cross => (0, 0),
    }
}

/// On its common ground with the launcher, how far from its place it shows: it comes from under its
/// screen edge, on any side (nothing is drawn past it).
fn away(st: &State) -> (i32, i32) {
    let margin = margins(st.side, &st.bar).0;
    let left = |d: i32| ((1.0 - visible(st)) * (d + margin) as f32).round() as i32;
    match st.side {
        _ if !st.joined => (0, 0),
        DockSide::Bottom => (0, left(st.size.1)),
        DockSide::Left => (-left(st.size.0), 0),
        DockSide::Right => (left(st.size.0), 0),
    }
}

/// How it comes in and goes out, if nothing else is said.
fn usual(st: &State) -> Motion {
    if st.joined {
        Motion::Slide
    } else {
        Motion::at(st.side)
    }
}

/// Its opacity (0 to 255) for the shown fraction `v`.
fn opacity(st: &State, v: f32) -> f32 {
    match st.motion {
        _ if st.joined => 255.0,
        Motion::Fade | Motion::Cross => v * 255.0,
        Motion::Slide | Motion::Glide(..) => 255.0,
    }
}

/// Its window for the shown fraction `v`.
fn window_rect(st: &State, v: f32) -> Rect {
    let (dx, dy) = offset(st, v);
    Rect::new(st.pos.0 + dx, st.pos.1 + dy, st.size.0, st.size.1)
}

/// With `look` it has another shape, or goes to another edge: a new dock replaces it. (Only
/// moved a little, by the margin, it goes there itself.)
fn reshaped(st: &State, look: &Look) -> bool {
    (st.side, st.icon, st.extend, st.per_monitor) != (look.side, look.icon, look.extend, look.per_monitor)
        || (look.extend && margins(st.side, &st.bar) != margins(look.side, look.bar))
}

/// A new dock window and its state (not shown yet).
fn create(key: &str, work: Rect, dpi: u32, look: Look) -> Option<HWND> {
    if ST.with(|s| s.borrow().is_empty()) {
        win32::register_class(CLASS, Some(wndproc));
    }
    let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell dock")) else {
        tracing::warn!("dock: cannot create the window");
        return None;
    };
    ST.with(|s| {
        s.borrow_mut().push(State {
            hwnd: h,
            side: look.side,
            key: key.to_string(),
            fixed: None,
            leaving: false,
            work,
            area: work,
            dpi,
            icon: look.icon,
            bar: look.bar.clone(),
            glass: look.glass,
            extend: look.extend,
            per_monitor: look.per_monitor,
            inset: 0,
            room: (0.0, 0.0),
            max_scroll: 0.0,
            scroll: 0.0,
            scroll_to: 0.0,
            followed: None,
            from: 0.0,
            to: 0.0,
            since: None,
            motion: Motion::at(look.side),
            pos: (0, 0),
            size: (0, 0),
            hover: None,
            numbers: false,
            press: None,
            drag: None,
            gfx: None,
            bitmaps: HashMap::new(),
            pulse: None,
            label_slot: None,
            running: HashMap::new(),
            bounce: HashMap::new(),
            others: Vec::new(),
            mag: Vec::new(),
            mag_at: Instant::now(),
            stale: false,
            joined: false,
            sheet: None,
        })
    });
    style(h, look);
    Some(h)
}

/// Square corners when attached to the screen edge.
fn style(h: HWND, look: Look) {
    crate::ui::pane::style_window(h, look.bar.margin != (0, 0));
    // (For its [`opacity`].)
    crate::ui::fade::set_layered(h, true);
}

/// Show dock `h` at the edge of `area` (sliding or fading in, `come` if given), or keep it
/// there; `key` and `work` are its monitor's.
fn present(h: HWND, key: &str, work: Rect, area: Rect, dpi: u32, look: Look, come: Option<Motion>) {
    let Some(Some(restyle)) = with(h, |st| {
        let elsewhere = st.area != area || st.dpi != dpi || st.icon != look.icon || st.side != look.side;
        let restyle = st.bar != *look.bar || st.glass != look.glass || st.extend != look.extend || st.side != look.side;
        if st.to == 1.0 && !elsewhere && !restyle {
            st.work = work;
            return None;
        }
        if st.dpi != dpi {
            st.gfx = None;
        }
        let v = visible(st);
        // In sight at this edge of this monitor: it glides from where it is.
        let was = (in_sight(st) > 0.0 && st.key == key && st.side == look.side).then(|| window_rect(st, v));
        st.key = key.to_string();
        (st.work, st.area, st.dpi, st.icon) = (work, area, dpi, look.icon);
        (st.bar, st.glass, st.extend, st.side) = (look.bar.clone(), look.glass, look.extend, look.side);
        st.per_monitor = look.per_monitor;
        place(st);
        // Elsewhere it appears afresh; otherwise it goes on from where it is.
        (st.from, st.motion) = match was {
            Some(_) if st.joined && (elsewhere || restyle) => (1.0, Motion::Slide),
            Some(r) if elsewhere || restyle => (0.0, Motion::Glide(r.x - st.pos.0, r.y - st.pos.1)),
            _ if elsewhere => (0.0, come.unwrap_or(usual(st))),
            _ => (v, come.unwrap_or(if st.joined { Motion::Slide } else { st.motion })),
        };
        (st.to, st.since) = (1.0, None);
        Some(restyle)
    }) else {
        return;
    };
    if restyle {
        style(h, look);
    }
    // The label's names come from the launcher's index of applications.
    crate::ui::launcher::refresh_apps(Duration::from_secs(120));
    update_label(h);
    let Some((r, alpha)) = with(h, |st| (window_rect(st, st.from), opacity(st, st.from))) else {
        return;
    };
    crate::ui::fade::set_opacity(h, alpha);
    // SAFETY: plain window calls on our own window.
    unsafe {
        // (First: hidden, it is drawn as it is shown.)
        let _ = InvalidateRect(Some(h), None, false);
        win32::show_topmost(h, r.x, r.y, r.w, r.h);
        let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
    }
    told(h);
}

/// The launcher out of dock `h`, if any, follows what changed on it.
fn told(h: HWND) {
    if with(h, |st| st.joined) == Some(true) {
        crate::ui::launcher::follow();
    }
}

/// A dock as the launcher out of it finds it.
#[derive(Clone, Copy, Debug)]
pub struct Stand {
    pub side: DockSide,
    /// Its place, and the same out to its screen edge.
    pub rect: Rect,
    pub edge: Rect,
    /// Radius of its corners (0: against the screen's edges).
    pub corner: f32,
    pub glass: Glass,
    /// How far from its place it shows, on their common ground.
    pub away: (i32, i32),
    /// It has that ground already.
    pub joined: bool,
    /// It is on its way in, or out.
    pub moving: bool,
    pub leaves: bool,
}

/// How dock `h` stands; None once it is gone.
pub fn stand(h: HWND) -> Option<Stand> {
    with(h, |st| {
        let rect = Rect::new(st.pos.0, st.pos.1, st.size.0, st.size.1);
        let square = st.bar.margin == (0, 0);
        Stand {
            side: st.side,
            rect,
            edge: to_edge(st.side, rect, st.area),
            corner: if square {
                0.0
            } else {
                pane::CORNER * st.dpi as f32 / 96.0
            },
            glass: st.glass,
            away: away(st),
            joined: st.joined,
            moving: st.from != st.to && elapsed(st) < 1.0,
            leaves: st.leaving || st.to == 0.0,
        }
    })
}

/// The monitor (its key) dock `h` is on.
pub fn monitor_of(h: HWND) -> Option<String> {
    with(h, |st| st.key.clone())
}

/// The dock the launcher comes out of on monitor `key`: the one always shown there, if it is in
/// sight; or the one that comes and goes, `come` being where it goes (work area, DPI): it comes in.
pub fn invite(key: &str, come: Option<(Rect, u32, Look)>) -> Option<HWND> {
    let Some((work, dpi, look)) = come else {
        return ST.with(|s| {
            let s = s.borrow();
            let mut there = s.iter().filter(|st| st.key == key && st.fixed.is_some());
            there.find(|st| !st.leaving && st.to == 1.0).map(|st| st.hwnd)
        });
    };
    let h = roaming(|st| st.hwnd).or_else(|| create(key, work, dpi, look))?;
    if with(h, |st| st.key != key && in_sight(st) > 0.0) == Some(true) {
        // From another monitor: it comes in afresh.
        crate::ui::launcher::leave(h);
        with(h, |st| (st.from, st.to, st.since) = (0.0, 0.0, None));
        // SAFETY: plain window call on our own window.
        let _ = unsafe { ShowWindow(h, SW_HIDE) };
    }
    // Out of sight, it comes in with the launcher.
    with(h, |st| st.joined |= in_sight(st) <= 0.0);
    show(key, work, dpi, look);
    roaming(|st| st.hwnd)
}

/// Dock `h` has a single ground with the launcher `out` of it, which stays within a rect of the
/// screen; None: it has its own again. What changed since on the launcher shows in the same image.
pub fn join(h: HWND, out: Option<(Rect, pane::Look, Ground)>) {
    let was = with(h, |st| {
        let was = st.joined;
        if let Err(e) = share(st, out) {
            tracing::warn!("dock: cannot join the launcher: {e}");
            (st.joined, st.sheet) = (false, None);
            if let Some(g) = &mut st.gfx {
                g.bare(false);
                g.slide((0.0, 0.0));
            }
        }
        was
    });
    let _ = pane::commit();
    // (No name nor view over the launcher.)
    if was != with(h, |st| st.joined) {
        update_label(h);
    }
}

fn share(st: &mut State, out: Option<(Rect, pane::Look, Ground)>) -> windows::core::Result<()> {
    let Some((room, look, ground)) = out else {
        if !st.joined {
            return Ok(());
        }
        // In its place, or out: not in between, where its window is not.
        (st.from, st.since) = (st.to, None);
        if st.to == 0.0 {
            // SAFETY: plain window call on our own window.
            let _ = unsafe { ShowWindow(st.hwnd, SW_HIDE) };
        }
        st.joined = false;
        if let Some(g) = &mut st.gfx {
            g.bare(false);
            g.slide((0.0, 0.0));
        }
        return st.sheet.as_mut().map_or(Ok(()), |s| s.show(false));
    };
    let sheet = match &mut st.sheet {
        Some(sheet) => sheet,
        none => none.insert(Sheet::new(room)?),
    };
    sheet.lay_dock(st.hwnd, room, look, ground)?;
    sheet.show(true)?;
    st.joined = true;
    pose(st);
    Ok(())
}

/// What a dock joined to the launcher shows is on their ground, wherever that is.
fn pose(st: &mut State) {
    let (x, y) = away(st);
    if let Some(g) = &mut st.gfx {
        g.bare(true);
        g.slide((x as f32, y as f32));
    }
}

/// The dock `h` the launcher is out of right below `launcher`, and their ground below both. Returns
/// the lowest of them.
pub fn raise_under(h: HWND, launcher: HWND) -> HWND {
    let sheet = with(h, |st| st.sheet.as_ref().filter(|s| s.shows()).map(Sheet::window)).flatten();
    let mut lowest = launcher;
    for w in std::iter::once(h).chain(sheet) {
        // SAFETY: plain window calls on our own windows.
        unsafe {
            if IsWindowVisible(w).as_bool() {
                let _ = SetWindowPos(w, Some(lowest), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                lowest = w;
            }
        }
    }
    lowest
}

/// Show the dock that comes and goes at the edge of `work` (monitor `key`), or keep it there.
pub fn show(key: &str, work: Rect, dpi: u32, look: Look) {
    // In sight there with another shape: a new one replaces it.
    let old = roaming(|st| (st.key == key && in_sight(st) > 0.0 && reshaped(st, &look)).then_some(st.hwnd)).flatten();
    let come = old.and_then(|h| let_go(h, Some(look.side)));
    let h = roaming(|st| st.hwnd).or_else(|| create(key, work, dpi, look));
    if let Some(h) = h {
        present(h, key, work, work, dpi, look, come);
    }
}

/// Dock `h` is no longer wanted: its space given back, it goes out, then for good. With a new
/// one at the edge `next` of its monitor: how that one comes in, if not the usual way.
fn let_go(h: HWND, next: Option<DockSide>) -> Option<Motion> {
    crate::ui::launcher::leave(h);
    let come = with(h, |st| {
        (st.fixed, st.leaving, st.press) = (None, true, None);
        (next == Some(st.side) && in_sight(st) > 0.0).then_some(Motion::Cross)
    })
    .flatten();
    slide_out(h);
    if let Some(m) = come {
        with(h, |st| st.motion = m);
    }
    if with(h, |st| visible(st) <= 0.0) == Some(true) {
        destroy(h);
    }
    come
}

/// A dock keeps, or gave back, a band the shell does not know yet.
pub fn to_tell() -> bool {
    ST.with(|s| s.borrow().iter().any(|st| st.fixed.is_some_and(|r| !r.told))) || !GONE.with(|g| g.borrow().is_empty())
}

/// A dock is on its way.
pub fn moving() -> bool {
    ST.with(|s| {
        s.borrow()
            .iter()
            .any(|st| st.leaving || st.from != st.to && elapsed(st) < 1.0)
    })
}

/// Give back the space of the docks gone (see `App::tell_shell`).
pub fn give_back() {
    for h in GONE.with(|g| std::mem::take(&mut *g.borrow_mut())) {
        unreserve(h);
        // SAFETY: our own window, on this thread.
        let _ = unsafe { DestroyWindow(h) };
    }
}

/// Keep the space of the docks always shown at their new place (see `App::tell_shell`).
pub fn tell_shell() {
    let due: Vec<(HWND, Reserve)> = ST.with(|s| {
        let s = s.borrow();
        let due = s.iter().filter_map(|st| Some((st.hwnd, st.fixed.filter(|r| !r.told)?)));
        due.collect()
    });
    if due.is_empty() {
        return;
    }
    let tb = taskbar_now();
    for (h, old) in due {
        // (Registered first with a new Explorer: it forgot the appbars.)
        // SAFETY: shell calls about our own window.
        let got = unsafe { reserve(h, old.side, old.want, old.taskbar != tb) };
        let moved = with(h, |st| {
            let r = st.fixed.as_mut()?;
            r.told = true;
            // (Not registered: tried again next time.)
            r.taskbar = if got.is_some() { tb } else { 0 };
            r.got = got.unwrap_or(old.got);
            Some(std::mem::replace(&mut st.area, r.got) != r.got)
        });
        if moved.flatten() == Some(true) {
            relayout(h);
        }
        if got.is_some() && old.taskbar != 0 && old.taskbar != tb {
            tracing::info!("dock: space kept again after an Explorer start");
        }
    }
}

/// Draw the docks that changed now, not once the messages are read.
pub fn paint_now() {
    for h in docks() {
        // SAFETY: repaints our own window.
        let _ = unsafe { windows::Win32::Graphics::Gdi::UpdateWindow(h) };
    }
}

/// Slide (or fade) dock `h` out (not while an icon is held).
fn slide_out(h: HWND) {
    let out = with(h, |st| {
        if st.to == 0.0 || st.press.is_some() {
            return false;
        }
        (st.from, st.motion) = (in_sight(st), usual(st));
        (st.to, st.since) = (0.0, None);
        st.hover = None;
        true
    });
    if out == Some(true) {
        // SAFETY: a timer on our own window.
        unsafe {
            let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
        }
        update_label(h);
        crate::ui::peek::hide_now();
        told(h);
    }
}

/// Slide (or fade) the dock that comes and goes out.
pub fn hide() {
    if let Some(h) = roaming(|st| st.hwnd) {
        slide_out(h);
    }
}

/// A dock always shown on a monitor (`dock:always_visible`).
pub struct Fixed {
    /// The monitor's key, whole rectangle, work area and DPI.
    pub key: String,
    pub rect: Rect,
    pub work: Rect,
    pub dpi: u32,
    /// A window is fullscreen there: the dock goes out of sight (its band stays kept).
    pub hidden: bool,
    /// Its band is kept by Wixen-Shell alone. The shell would tell every window of each change,
    /// a quarter of a second during which nothing else happens: too long for a dock that follows
    /// the focus.
    /// shortcut: a window Wixen-Shell does not manage, maximized, goes under that dock; tell the
    /// shell once the focus has stayed for a while if that matters.
    pub private: bool,
}

/// Dock windows always shown, for the crash handler (the space kept must be given back).
static APPBARS: Mutex<Vec<isize>> = Mutex::new(Vec::new());

/// Give back the space kept by every dock always shown (exit / crash).
pub fn remove_appbars() {
    super::bar::give_back(&APPBARS);
}

/// Explorer's taskbar window, looked for at most every 2 s (0: none, Explorer is not running).
fn taskbar_now() -> isize {
    TASKBAR.with(|t| match t.get() {
        Some((at, tb)) if at.elapsed() < Duration::from_secs(2) => tb,
        _ => {
            let tb = crate::sys::systray::real_taskbar().map_or(0, |h| h.0 as isize);
            t.set(Some((Instant::now(), tb)));
            tb
        }
    })
}

/// Keep band `want` at the edge `side` of its monitor for dock `h` (registered with the shell
/// first when `register`); the band the shell gives.
unsafe fn reserve(h: HWND, side: DockSide, want: Rect, register: bool) -> Option<Rect> {
    if register {
        // Elevated, Windows (UIPI) would drop the shell's notifications unless they are allowed.
        let _ = ChangeWindowMessageFilterEx(h, WM_APPBAR, MSGFLT_ALLOW, None);
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: h,
            uCallbackMessage: WM_APPBAR,
            ..Default::default()
        };
        if SHAppBarMessage(ABM_NEW, &mut abd) == 0 {
            return None;
        }
        if let Ok(mut g) = APPBARS.lock() {
            if !g.contains(&(h.0 as isize)) {
                g.push(h.0 as isize);
            }
        }
    }
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        uEdge: match side {
            DockSide::Bottom => ABE_BOTTOM,
            DockSide::Left => ABE_LEFT,
            DockSide::Right => ABE_RIGHT,
        },
        rc: windows::Win32::Foundation::RECT {
            left: want.x,
            top: want.y,
            right: want.right(),
            bottom: want.bottom(),
        },
        ..Default::default()
    };
    SHAppBarMessage(ABM_QUERYPOS, &mut abd);
    match side {
        DockSide::Bottom => abd.rc.top = abd.rc.bottom - want.h,
        DockSide::Left => abd.rc.right = abd.rc.left + want.w,
        DockSide::Right => abd.rc.left = abd.rc.right - want.w,
    }
    SHAppBarMessage(ABM_SETPOS, &mut abd);
    Some(Rect::from_ltrb(abd.rc.left, abd.rc.top, abd.rc.right, abd.rc.bottom))
}

/// Give back the space kept by dock `h`.
fn unreserve(h: HWND) {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: h,
        ..Default::default()
    };
    // (Not locked during the call: messages come in meanwhile.)
    let Ok(mut g) = APPBARS.lock() else { return };
    let kept = g.iter().position(|x| *x == h.0 as isize).map(|i| g.remove(i));
    drop(g);
    if kept.is_some() {
        // SAFETY: a plain shell call about our own window.
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut abd) };
    }
}

/// Dock `h` gone. Its window lasts until the shell is told, if it kept some space.
fn destroy(h: HWND) {
    if APPBARS.lock().is_ok_and(|g| g.contains(&(h.0 as isize))) {
        // SAFETY: plain window call on our own window.
        let _ = unsafe { ShowWindow(h, SW_HIDE) };
        GONE.with(|g| g.borrow_mut().push(h));
    } else {
        // SAFETY: our own window, on this thread.
        let _ = unsafe { DestroyWindow(h) };
    }
    ST.with(|s| s.borrow_mut().retain(|st| st.hwnd != h));
}

/// Keep docks always shown on `places`, and on those only: each keeps a band at the edge of its
/// monitor free of windows (an appbar, as the bar), its thickness and its margin to that edge.
/// True when the bands changed: the work areas follow.
pub fn set_fixed(places: &[Fixed], look: Look) -> bool {
    let side = look.side;
    // Their work areas without the bands of the docks as they are.
    let free: Vec<Rect> = places.iter().map(|p| p.work.outset(band(&p.key))).collect();
    // Those not wanted, or of another shape: a new one replaces them.
    let gone: Vec<(HWND, String)> = ST.with(|s| {
        s.borrow()
            .iter()
            .filter(|st| st.fixed.is_some())
            .filter(|st| {
                let same = |p: &Fixed| p.key == st.key && st.fixed.is_some_and(|r| r.private == p.private);
                !places.iter().any(same) || reshaped(st, &look)
            })
            .map(|st| (st.hwnd, st.key.clone()))
            .collect()
    });
    let mut changed = !gone.is_empty();
    let mut come: HashMap<String, Motion> = HashMap::new();
    for (h, key) in gone {
        let next = places.iter().any(|p| p.key == key).then_some(side);
        come.extend(let_go(h, next).map(|m| (key, m)));
    }
    if places.is_empty() {
        return changed;
    }
    let tb = taskbar_now();
    for (p, free) in places.iter().zip(free) {
        let s = p.dpi as f32 / 96.0 * look.icon as f32 / ICON;
        let band = thickness(s) + margins(side, look.bar).0;
        // At the monitor's edge; the shell gives the first free one (another application's bar
        // may be there).
        let at = |edge: Rect| match side {
            DockSide::Bottom => Rect::new(free.x, edge.bottom() - band, free.w, band),
            DockSide::Left => Rect::new(edge.x, free.y, band, free.h),
            DockSide::Right => Rect::new(edge.right() - band, free.y, band, free.h),
        };
        let (want, got) = (at(p.rect), at(free));
        let mine = ST.with(|s| {
            s.borrow()
                .iter()
                .find(|st| {
                    // (The one that comes and goes stays, if it is in sight there.)
                    let shown = !st.leaving && st.to == 1.0 && !reshaped(st, &look);
                    st.key == p.key && (st.fixed.is_some() || shown)
                })
                .map(|st| st.hwnd)
        });
        let Some(h) = mine.or_else(|| create(&p.key, p.work, p.dpi, look)) else {
            continue;
        };
        let none = Reserve {
            side,
            want: Rect::default(),
            got,
            told: true,
            private: p.private,
            taskbar: 0,
            covered: false,
        };
        let (new, old) = with(h, |st| (st.fixed.is_none(), *st.fixed.get_or_insert(none))).unwrap_or((false, none));
        // Asked again when it changed, or of a new Explorer (it forgot the appbars): by
        // `tell_shell`, a bit later.
        if old.want != want || (old.taskbar != tb && !p.private) {
            let got = if old.want != want { got } else { old.got };
            let now = Reserve {
                side,
                want,
                got,
                told: p.private,
                ..old
            };
            with(h, |st| st.fixed = Some(now));
            changed |= new || now.got != old.got;
        }
        let Some((area, covered)) = with(h, |st| st.fixed.map(|r| (r.got, r.covered))).flatten() else {
            continue;
        };
        if p.hidden || covered {
            slide_out(h);
        } else {
            present(h, &p.key, p.work, area, p.dpi, look, come.get(&p.key).copied());
        }
    }
    changed
}

/// The space a dock always shown keeps at the edges of monitor `key`.
pub fn band(key: &str) -> Insets {
    band_if(key, |_| true)
}

/// As `band`, when the shell does not know of it (`Fixed::private`).
pub fn private_band(key: &str) -> Insets {
    band_if(key, |r| r.private)
}

fn band_if(key: &str, wanted: impl Fn(&Reserve) -> bool) -> Insets {
    let kept = ST.with(|s| {
        let s = s.borrow();
        let mut kept = s.iter().filter(|st| st.key == key).filter_map(|st| st.fixed);
        kept.find(wanted)
    });
    let mut band = Insets::default();
    match kept {
        Some(r) if r.side == DockSide::Bottom => band.b = r.got.h,
        Some(r) if r.side == DockSide::Left => band.l = r.got.w,
        Some(r) => band.r = r.got.w,
        None => {}
    }
    band
}

/// `area` (the work area of monitor `key`) with the band a dock always shown keeps on a side: the
/// bar and the overview go over it, the launcher is centered on it.
pub fn widen(key: &str, area: Rect) -> Rect {
    ST.with(|s| {
        s.borrow()
            .iter()
            .filter(|st| st.key == key)
            .filter_map(|st| st.fixed)
            .filter(|r| r.side != DockSide::Bottom)
            .fold(area, |a, band| {
                let (left, right) = (a.x.min(band.got.x), a.right().max(band.got.right()));
                Rect::from_ltrb(left, a.y, right, a.bottom())
            })
    })
}

/// Back above everything (the animation overlays and the always-on-top floating windows) but the
/// window moved with the mouse.
pub fn raise() {
    // (Under the dock, which stays in sight.)
    crate::ui::gallery::raise();
    let after = crate::sys::win::panels_after();
    // (The cards, or the view over the whole monitor, under the dock: its icons stay in sight.)
    let leaving: Vec<HWND> = ST.with(|s| {
        s.try_borrow()
            .map(|g| g.iter().filter(|st| st.leaving).map(|st| st.hwnd).collect())
            .unwrap_or_default()
    });
    let ours = crate::ui::peek::window().into_iter().chain(leaving).chain(docks());
    for h in ours.chain(crate::ui::label::window()) {
        // SAFETY: plain window calls on our own windows.
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
    // (The launcher with the dock it is out of: their ground goes below both.)
    if ST.with(|s| s.try_borrow().is_ok_and(|g| g.iter().any(|st| st.joined))) {
        crate::ui::launcher::raise();
    }
}

/// `area` but what the dock takes of it, with its margin and room beside it: at least half of
/// it, and all of it before the dock was first shown.
/// (Docks always shown keep their band out of the work area: nothing to take.)
pub fn room(area: Rect) -> Rect {
    let taken = roaming(|st| {
        let s = scale(st);
        (
            st.side,
            thickness(s) + (MARGIN * s).round() as i32 + margins(st.side, &st.bar).0,
        )
    });
    let Some((side, band)) = taken else { return area };
    let w = (area.w - band).max(area.w / 2);
    match side {
        DockSide::Bottom => Rect {
            h: (area.h - band).max(area.h / 2),
            ..area
        },
        DockSide::Left => Rect {
            x: area.right() - w,
            w,
            ..area
        },
        DockSide::Right => Rect { w, ..area },
    }
}

/// The dock that comes and goes takes some of `r`, once shown, out to its edge.
pub fn covers(r: Rect) -> bool {
    let taken = |st: &mut State| to_edge(st.side, Rect::new(st.pos.0, st.pos.1, st.size.0, st.size.1), st.area);
    roaming(taken).is_some_and(|dock| dock.intersects(&r))
}

/// Where the mouse keeps the dock shown, or on its monitor: around it, out to its edge.
pub fn hot_area() -> Option<Rect> {
    ST.with(|s| {
        let s = s.borrow();
        let st = s.iter().find(|st| !st.leaving && st.to == 1.0)?;
        let m = (MARGIN * scale(st)).round() as i32;
        let r = Rect::new(st.pos.0, st.pos.1, st.size.0, st.size.1).shrink(-m);
        Some(to_edge(st.side, r, st.area))
    })
}

/// Drop the Direct2D objects before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    remove_appbars();
    ST.with(|s| s.borrow_mut().clear());
    crate::ui::label::release_graphics();
    crate::ui::peek::release_graphics();
}

/// The pins changed: resize and repaint every dock.
fn relayout_all() {
    for h in docks() {
        relayout(h);
    }
}

/// Dock `h`'s items or place changed: resize and repaint.
fn relayout(h: HWND) {
    let Some(r) = with(h, |st| {
        place(st);
        window_rect(st, visible(st))
    }) else {
        return;
    };
    // SAFETY: plain window calls on our own window.
    unsafe {
        let _ = SetWindowPos(h, None, r.x, r.y, r.w, r.h, SWP_NOZORDER | SWP_NOACTIVATE);
        let _ = InvalidateRect(Some(h), None, false);
    }
    with(h, |st| st.label_slot = None);
    update_label(h);
    told(h);
}

fn tick(h: HWND) {
    let Some((r, alpha, done, gone, leaving, draw)) = with(h, |st| {
        st.since.get_or_insert_with(Instant::now);
        let slid = elapsed(st) >= 1.0;
        let gone = st.to == 0.0;
        let (still, draw) = step(st, crate::compositor::moving());
        (
            window_rect(st, visible(st)),
            opacity(st, visible(st)),
            slid && (gone || still),
            gone,
            st.leaving,
            draw,
        )
    }) else {
        return;
    };
    if done && gone && leaving {
        destroy(h);
        return;
    }
    crate::ui::fade::set_opacity(h, alpha);
    // SAFETY: plain window calls on our own window.
    unsafe {
        let _ = SetWindowPos(h, None, r.x, r.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if done {
            let _ = KillTimer(Some(h), TIMER_ANIM);
            if gone {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
        if draw {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
    if done {
        update_label(h);
    }
}

/// A step of the icons' own movements (pulse, bounce, growth, scroll). Returns whether they are
/// over, and whether to draw the dock again: not for its slide or fade, which are its window's,
/// nor while windows move (`busy`), but once after.
fn step(st: &mut State, busy: bool) -> (bool, bool) {
    let lively = st.pulse.is_some() || !st.bounce.is_empty();
    let before = (st.mag.clone(), st.scroll);
    let ended = |t: &Instant, ms: f32| t.elapsed().as_secs_f32() * 1000.0 >= ms;
    st.pulse.take_if(|(_, t)| ended(t, PULSE_MS));
    st.bounce.retain(|_, t| !ended(t, BOUNCE_MS));
    let grown = grow(st);
    st.stale |= lively || before != (st.mag.clone(), st.scroll);
    let draw = st.stale && !busy;
    st.stale &= !draw;
    (st.pulse.is_none() && st.bounce.is_empty() && grown && !st.stale, draw)
}

/// How much slot `i` grows with the slot `hover` under the mouse: `MAG` for that one only.
fn mag_target(hover: Option<usize>, i: usize) -> f32 {
    if hover == Some(i) {
        MAG
    } else {
        1.0
    }
}

/// Ease the icons' growth towards the hover (none while dragging or hidden), and the others'
/// scroll. True once settled.
fn grow(st: &mut State) -> bool {
    let n = pins().len() + st.others.len() + buttons();
    let hover = st.hover.filter(|_| st.drag.is_none() && st.to == 1.0);
    // (Capped: the first step after a pause does not jump.)
    let dt = st.mag_at.elapsed().as_secs_f32().min(0.03) * 1000.0;
    st.mag_at = Instant::now();
    let k = 1.0 - (-dt / MAG_MS).exp();
    st.mag.resize(n, 1.0);
    let mut settled = true;
    for (i, m) in st.mag.iter_mut().enumerate() {
        let target = mag_target(hover, i);
        *m += (target - *m) * k;
        if (target - *m).abs() < 0.002 {
            *m = target;
        } else {
            settled = false;
        }
    }
    st.scroll += (st.scroll_to - st.scroll) * k;
    if (st.scroll_to - st.scroll).abs() < 0.5 {
        st.scroll = st.scroll_to;
    } else {
        settled = false;
    }
    settled
}

/// How far (DIPs) application `id`'s icon is off its place, away from the screen edge, while it
/// bounces.
fn hop(st: &State, id: &str) -> f32 {
    let Some(since) = st.bounce.get(id) else { return 0.0 };
    let t = (since.elapsed().as_secs_f32() * 1000.0 / BOUNCE_MS).min(1.0);
    8.0 * (1.0 - t) * (t * 3.0 * std::f32::consts::PI).sin().abs()
}

/// Icon scale of application `id`: 1, or less while it pulses (two beats).
fn zoom(st: &State, id: &str) -> f32 {
    match &st.pulse {
        Some((p, since)) if p == id => {
            let t = (since.elapsed().as_secs_f32() * 1000.0 / PULSE_MS).min(1.0);
            1.0 - 0.14 * (t * 2.0 * std::f32::consts::PI).sin().abs()
        }
        _ => 1.0,
    }
}

/// The name of application `id`, if the launcher's index knows it.
fn app_name(id: &str) -> Option<String> {
    crate::ui::launcher::app_list()
        .into_iter()
        .find(|a| a.id == id)
        .map(|a| a.name)
}

/// Where icon `i`'s label, windows and menu go: a little off the dock, centred on the icon.
fn beside(st: &State, i: usize) -> Anchor {
    let along = (slot_x(st, pins().len(), i) + CELL / 2.0 * scale(st)) as i32;
    let gap = (6.0 * st.dpi as f32 / 96.0) as i32;
    let (x, y) = st.pos;
    let (x, y, toward) = match st.side {
        DockSide::Bottom => (x + along, y - gap, Direction::Up),
        DockSide::Left => (x + st.size.0 + gap, y + along, Direction::Right),
        DockSide::Right => (x - gap, y + along, Direction::Left),
    };
    Anchor { x, y, toward }
}

/// The right-click menu of icon `i`, run to the chosen item.
unsafe fn show_menu(h: HWND, i: usize) {
    const ID_NEW: usize = 1;
    const ID_CLOSE: usize = 2;
    const ID_REVEAL: usize = 3;
    const ID_PIN: usize = 4;
    const ID_DETACH: usize = 5;
    /// Then `ID_ATTACH + k * MAX_PINS + j`: attach the k-th window's AppUserModelID to pin j.
    const ID_ATTACH: usize = 100;
    let pinned = i < pins().len();
    // The label would cover the menu.
    let Some((Some(id), at, work, key)) = with(h, |st| {
        st.hover = None;
        (item_id(st, i), beside(st, i), st.work, st.key.clone())
    }) else {
        return;
    };
    let windows = with(h, |st| st.running.get(&id).map(|r| r.windows.clone())).flatten();
    let running = windows.is_some();
    // Its windows that name another application than it (a web app run by its browser...):
    // each can be attached to a pin, whose windows they become.
    let mut attachable: Vec<(String, String)> = Vec::new();
    if !pinned {
        for w in windows
            .unwrap_or_default()
            .into_iter()
            .map(crate::sys::win::Win::from_id)
        {
            if let Some(a) = w.window_app_id().filter(|a| !a.eq_ignore_ascii_case(&id)) {
                if !attachable.iter().any(|x| x.0 == a) {
                    attachable.push((a, w.title().chars().take(40).collect()));
                }
            }
        }
    }
    let pin_list = pins();
    update_label(h);
    // (An application without a shortcut is its executable.)
    let target = match crate::ui::launcher::app_list().into_iter().find(|a| a.id == id) {
        Some(a) => a.target,
        None => id.to_lowercase().ends_with(".exe").then(|| id.clone()),
    };
    let Ok(menu) = CreatePopupMenu() else { return };
    let add = |menu: HMENU, cmd: usize, text: &str, on: bool| {
        let t = win32::wide(text);
        let _ = AppendMenuW(
            menu,
            MF_STRING | if on { MF_ENABLED } else { MF_GRAYED },
            cmd,
            PCWSTR(t.as_ptr()),
        );
    };
    let item = |cmd: usize, text: &str, on: bool| add(menu, cmd, text, on);
    let t = crate::i18n::tr();
    item(ID_NEW, t.dock_new_window, true);
    item(ID_CLOSE, t.dock_close_windows, running);
    // (Store apps have no file.)
    item(ID_REVEAL, t.dock_reveal, target.is_some());
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    for (k, (_, title)) in attachable.iter().enumerate() {
        let Ok(sub) = CreatePopupMenu() else { continue };
        for (j, p) in pin_list.iter().enumerate() {
            add(
                sub,
                ID_ATTACH + k * MAX_PINS + j,
                &app_name(p).unwrap_or_else(|| p.clone()),
                true,
            );
        }
        let text = win32::wide(&(t.dock_attach)(title));
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(text.as_ptr()));
    }
    if pinned && pin_ids(&id).len() > 1 {
        item(ID_DETACH, t.dock_detach, true);
    }
    item(ID_PIN, if pinned { t.dock_unpin } else { t.dock_pin }, true);
    // The menu closes on a click elsewhere only if its window is in the foreground: give the
    // foreground back afterwards.
    let previous = GetForegroundWindow();
    win32::dark_menus(h);
    let _ = SetForegroundWindow(h);
    let align = match at.toward {
        Direction::Up => TPM_CENTERALIGN | TPM_BOTTOMALIGN,
        Direction::Down => TPM_CENTERALIGN | TPM_TOPALIGN,
        Direction::Right => TPM_LEFTALIGN | TPM_VCENTERALIGN,
        Direction::Left => TPM_RIGHTALIGN | TPM_VCENTERALIGN,
    };
    let cmd = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY | align,
        at.x,
        at.y,
        Some(0),
        h,
        None,
    );
    let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
    if !previous.is_invalid() {
        let _ = SetForegroundWindow(previous);
    }
    match cmd.0 as usize {
        ID_NEW => OUT.with(|o| o.borrow_mut().push(DockCmd::Open(id, key))),
        ID_CLOSE => OUT.with(|o| o.borrow_mut().push(DockCmd::Close(id))),
        ID_REVEAL => {
            if let Some(t) = target {
                if let Err(e) = autostart::launch(&format!("explorer.exe /select,{}", autostart::quoted(&t))) {
                    tracing::warn!("dock: cannot show '{t}': {e:#}");
                }
            }
        }
        ID_DETACH => save(attached(entries(), &id, None)),
        c if c >= ID_ATTACH => {
            let (k, j) = ((c - ID_ATTACH) / MAX_PINS, (c - ID_ATTACH) % MAX_PINS);
            if let (Some((a, _)), Some(p)) = (attachable.get(k), pin_list.get(j)) {
                save(attached(entries(), p, Some(a)));
            }
        }
        ID_PIN if !toggle_pin(&id) => {
            let full = crate::i18n::tr().dock_full.into();
            crate::ui::notify::show(&[full], crate::ui::notify::Kind::Info, work, 3);
        }
        _ => {}
    }
}

/// Beside the hovered icon (once the dock stands still): its application's windows if it has
/// some (`ui::peek`), else its name; or nothing.
fn update_label(h: HWND) {
    let Some(what) = with(h, |st| {
        let still = st.to == 1.0 && visible(st) >= 1.0 && st.drag.is_none() && !st.joined;
        let slot = st.hover.filter(|_| still);
        if slot == st.label_slot {
            return None;
        }
        st.label_slot = slot;
        let np = pins().len();
        let what = slot.and_then(|i| {
            if let Some(b) = button_at(st, np, i) {
                let label = BUTTONS.with(|bs| bs.borrow().get(b).map(|b| b.0.clone()));
                return Some((None, label, beside(st, i)));
            }
            let id = item_id(st, i)?;
            let windows = st
                .running
                .get(&id)
                .map(|r| (id.clone(), r.windows.clone()))
                .filter(|(_, w)| !w.is_empty());
            let name = match (&windows, i.checked_sub(np)) {
                (Some(_), _) => None,
                (None, None) => app_name(&id),
                (None, Some(j)) => st.others.get(j).map(|o| o.1.clone()),
            };
            Some((windows, name, beside(st, i)))
        });
        Some(what.map(|(windows, name, at)| (windows, name, at, st.work, st.bar.clone(), st.dpi)))
    })
    .flatten() else {
        return;
    };
    match what {
        Some((Some((id, windows)), _, at, work, bar, dpi)) => {
            crate::ui::label::hide();
            crate::ui::peek::show(&id, &windows, at, work, &bar, dpi);
        }
        Some((None, Some(name), at, work, bar, dpi)) => {
            crate::ui::peek::hide_now();
            crate::ui::label::show(&name, at, work, &bar, dpi);
        }
        // (The mouse may be on its way to the windows: they stay a moment.)
        _ => {
            crate::ui::label::hide();
            crate::ui::peek::hide_soon();
        }
    }
}

/// Slot (0..n) at `x` along the dock, clamped to the row.
fn slot_at(st: &State, x: i32, n: usize) -> usize {
    let s = scale(st);
    ((((x - st.inset) as f32 - PAD * s) / (CELL * s)).floor().max(0.0) as usize).min(n.saturating_sub(1))
}

/// Icon (slot) at `x` along and `y` across the dock (one of the others only where they show).
fn icon_at(st: &State, x: i32, y: i32) -> Option<usize> {
    let (np, cell, x) = (pins().len(), CELL * scale(st), x as f32);
    if y < 0 || y >= thickness(scale(st)) {
        return None;
    }
    let (l, r) = others_clip(st);
    (0..np + st.others.len() + buttons()).find(|&i| {
        let at = slot_x(st, np, i);
        (at..at + cell).contains(&x) && (i < np || button_at(st, np, i).is_some() || (l..r).contains(&x))
    })
}

/// A dragged icon this far from the row is unpinned when dropped.
fn dragged_out(st: &State, y: i32) -> bool {
    (y - thickness(scale(st)) / 2).abs() as f32 > CELL * scale(st)
}

/// The point of a mouse message to dock `h`: along it, and across it (from either side: only
/// how far from its middle matters).
fn client_point(h: HWND, lp: LPARAM) -> (i32, i32) {
    let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
    match with(h, |st| st.side) {
        Some(DockSide::Left | DockSide::Right) => (y, x),
        _ => (x, y),
    }
}

/// Button released: a click on a pin opens a new window of it; on an application not pinned,
/// the view of its windows (`ui::peek::expand`); a drag (of a pin) moves or unpins it.
fn release(h: HWND, x: i32, y: i32) {
    let Some((press, drag, under, to, out, id, key, button)) = with(h, |st| {
        let n = pins().len();
        let press = st.press.take();
        (
            press,
            st.drag.take(),
            icon_at(st, x, y),
            slot_at(st, x, n),
            dragged_out(st, y),
            press.and_then(|(from, ..)| item_id(st, from)),
            st.key.clone(),
            press.and_then(|(from, ..)| button_at(st, n, from)),
        )
    }) else {
        return;
    };
    // SAFETY: releases our own capture (WM_CAPTURECHANGED finds nothing left to cancel).
    unsafe {
        let _ = ReleaseCapture();
    }
    // A button clicked.
    if let (Some((from, ..)), Some(b)) = (press, button) {
        if under == Some(from) {
            OUT.with(|o| o.borrow_mut().push(DockCmd::Button(b, key)));
        }
        return;
    }
    let (Some((from, ..)), Some(id)) = (press, id) else {
        return;
    };
    match drag {
        Some(_) if out => {
            toggle_pin(&id);
        }
        Some(_) if to != from => set_pins(moved(pins(), from, to)),
        Some(_) => {}
        None if under == Some(from) => {
            let pinned = from < pins().len();
            let view = with(h, |st| {
                let windows = st
                    .running
                    .get(&id)
                    .map(|r| r.windows.clone())
                    .filter(|w| !pinned && !w.is_empty())?;
                Some((windows, beside(st, from), st.work, st.bar.clone(), st.dpi))
            })
            .flatten();
            match view {
                Some((windows, at, work, bar, dpi)) => {
                    crate::ui::label::hide();
                    crate::ui::peek::expand(&id, &windows, at, work, &bar, dpi, !is_single(&id));
                }
                None => OUT.with(|o| o.borrow_mut().push(DockCmd::Open(id, key))),
            }
        }
        None => {}
    }
    update_label(h);
}

/// The applications with windows, in dock order (the pins, then the others), with their windows.
/// (Every dock's others: by monitor, each shows only some.)
pub fn apps() -> Vec<(String, Vec<u64>)> {
    ST.with(|s| {
        let Ok(g) = s.try_borrow() else { return Vec::new() };
        // (Every dock has the same applications with windows.)
        let Some(running) = g.first().map(|st| &st.running) else {
            return Vec::new();
        };
        let mut ids = pins();
        for o in g.iter().flat_map(|st| &st.others) {
            if !ids.contains(&o.0) {
                ids.push(o.0.clone());
            }
        }
        ids.into_iter()
            .filter_map(|id| {
                let windows = running.get(&id).map(|r| r.windows.clone()).filter(|w| !w.is_empty())?;
                Some((id, windows))
            })
            .collect()
    })
}

/// The application `dir` places after `app` (-1: before) among `apps`, round the ends; the
/// first if `app` is not there.
pub fn neighbour<T: Clone>(apps: &[(String, T)], app: &str, dir: i32) -> Option<(String, T)> {
    let n = apps.len() as i32;
    let at = apps
        .iter()
        .position(|a| a.0 == app)
        .map_or(0, |i| (i as i32 + dir).rem_euclid(n.max(1)));
    apps.get(at as usize).cloned()
}

/// The application of window `w`, if the dock shows it.
pub fn app_of(w: u64) -> Option<(String, Vec<u64>)> {
    apps().into_iter().find(|a| a.1.contains(&w))
}

/// Draw again (the view changed application).
pub fn repaint() {
    for h in docks() {
        // SAFETY: repaints our own window.
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

/// Pulse application `id`'s icon: it is being opened (click or `dock N`).
pub fn pulse(id: &str) {
    for h in docks() {
        with(h, |st| st.pulse = Some((id.to_string(), Instant::now())));
        // SAFETY: a timer on our own window.
        unsafe {
            let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
        }
    }
}

/// The applications that have windows (id → how they stand), and those of them not pinned
/// (id, name) to show after the pins on the dock of each monitor (by its key).
pub fn set_running(running: HashMap<String, Running>, others: impl Fn(&str) -> Vec<(String, String)>) {
    for (id, r) in &running {
        // Two windows: it can open more (wrongly learnt single-instance, or a new version).
        if r.windows.len() > 1 {
            set_single(id, false);
        }
    }
    let mut any = false;
    for h in docks() {
        let Some(key) = with(h, |st| st.key.clone()) else {
            continue;
        };
        let others = others(&key);
        let np = pins().len();
        let Some((changed, resized, bounce)) = with(h, |st| {
            let resized = st.others != others;
            let changed = resized || st.running != running;
            let mut bounce = false;
            for (id, r) in &running {
                if r.mark == Mark::Urgent && st.running.get(id).map(|r| r.mark) != Some(Mark::Urgent) {
                    st.bounce.insert(id.clone(), Instant::now());
                    bounce = true;
                }
            }
            (st.running, st.others) = (running.clone(), others);
            (changed, resized, bounce)
        }) else {
            continue;
        };
        any |= changed;
        if resized {
            relayout(h);
        }
        // The one not pinned that got the focus (or asks for attention) comes into sight.
        let moved = with(h, |st| {
            let wanted = st
                .others
                .iter()
                .position(|o| st.running.get(&o.0).is_some_and(|r| r.mark != Mark::Open));
            let id = wanted.map(|j| st.others[j].0.clone());
            if id == st.followed {
                return false;
            }
            st.followed = id;
            let before = st.scroll_to;
            if let Some(j) = wanted {
                reveal(st, np, np + j);
            }
            st.scroll_to != before
        });
        if bounce || moved == Some(true) {
            // SAFETY: a timer on our own window.
            unsafe {
                let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
            }
        }
        if changed && !resized {
            // SAFETY: repaints our own window.
            unsafe {
                let _ = InvalidateRect(Some(h), None, false);
            }
            // What the hovered icon shows may have changed.
            if with(h, |st| st.hover.is_some()) == Some(true) {
                with(h, |st| st.label_slot = None);
                update_label(h);
            }
        }
    }
    // The windows shown above an icon follow (the mouse may be on them, not on the icon); also
    // when the icon goes (the last window of an application not pinned closed).
    if any {
        if let Some(app) = crate::ui::peek::app() {
            let windows = running.get(&app).map(|r| r.windows.clone());
            crate::ui::peek::update(&app, windows.as_deref());
        }
    }
}

/// Show the position numbers on the icons (the `dock N` modifiers are held), or not.
pub fn set_numbers(on: bool) {
    for h in docks() {
        if with(h, |st| std::mem::replace(&mut st.numbers, on) == on).unwrap_or(true) {
            continue;
        }
        // SAFETY: repaints our own window.
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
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
        // Clicking the dock leaves the focus where it is.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER if wp.0 == TIMER_ANIM => {
            tick(h);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = client_point(h, lp);
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            let moved = with(h, |st| {
                // (Only the pins are dragged: the others follow the windows.)
                if let Some((_, px, py)) = st.press.filter(|p| p.0 < pins().len()) {
                    let far = (((x - px).pow(2) + (y - py).pow(2)) as f32).sqrt() > DRAG * scale(st);
                    if st.drag.is_some() || far {
                        st.drag = Some((x, y));
                    }
                }
                let hover = icon_at(st, x, y);
                std::mem::replace(&mut st.hover, hover) != hover || st.drag.is_some()
            });
            if moved == Some(true) {
                // The icons grow towards the hover.
                let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
                let _ = InvalidateRect(Some(h), None, false);
            }
            update_label(h);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with(h, |st| st.hover = None);
            let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
            update_label(h);
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = client_point(h, lp);
            if let Some(Some(i)) = with(h, |st| icon_at(st, x, y)) {
                with(h, |st| st.press = Some((i, x, y)));
                SetCapture(h);
                let _ = InvalidateRect(Some(h), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = client_point(h, lp);
            release(h, x, y);
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = client_point(h, lp);
            if let Some(Some(i)) = with(h, |st| icon_at(st, x, y).filter(|_| st.press.is_none())) {
                show_menu(h, i);
            }
            LRESULT(0)
        }
        // The others scroll (down or right: on), a notch an icon.
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let notches = ((wp.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            let dir = if msg == WM_MOUSEWHEEL { -1.0 } else { 1.0 };
            let moved = with(h, |st| {
                let before = st.scroll_to;
                st.scroll_to = (st.scroll_to + dir * notches * CELL * scale(st)).clamp(0.0, st.max_scroll);
                st.scroll_to != before
            });
            if moved == Some(true) {
                let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
            }
            LRESULT(0)
        }
        // An application went fullscreen over it (game, video): out of sight meanwhile (the app
        // shows it again at its next look, `set_fixed`).
        WM_APPBAR if wp.0 as u32 == ABN_FULLSCREENAPP => {
            let fg = crate::sys::win::Win::from_hwnd(GetForegroundWindow());
            // Our overlays and overview, or the desktop: not an application.
            let ours = fg.pid() == windows::Win32::System::Threading::GetCurrentProcessId();
            if lp.0 != 0 && (ours || crate::sys::win::is_shell_class(&fg.class())) {
                return LRESULT(0);
            }
            let r = fg.window_rect();
            let covered = with(h, |st| {
                let a = st.area;
                let covered = lp.0 != 0 && r.contains(a.x + 1, a.bottom() - 1);
                if let Some(f) = &mut st.fixed {
                    f.covered = covered;
                }
                covered
            });
            if covered == Some(true) {
                slide_out(h);
            }
            LRESULT(0)
        }
        // Another appbar moved: the band is asked again.
        WM_APPBAR if wp.0 as u32 == ABN_POSCHANGED => {
            // (Not on its way to a new place: the shell is told of it afterwards.)
            let kept = with(h, |st| st.fixed.filter(|r| r.told).map(|r| (r.side, r.want))).flatten();
            if let Some((side, want)) = kept {
                if let Some(got) = reserve(h, side, want, false) {
                    with(h, |st| {
                        if let Some(r) = &mut st.fixed {
                            r.got = got;
                        }
                        st.area = got;
                    });
                    relayout(h);
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            with(h, |st| {
                st.press = None;
                st.drag = None;
            });
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────────

fn paint(h: HWND) {
    with(h, |st| {
        if st.to == 0.0 && visible(st) <= 0.0 {
            return;
        }
        // The numbers follow the screen's DPI only (`show` drops the formats when it changes).
        let (s, dpi) = (scale(st), st.dpi as f32 / 96.0);
        let surface = Surface::ensure(&mut st.gfx, s, &st.bar.font, |dw, font, s| {
            Some(Gfx {
                glyph: gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 20.0 * s, false)?,
                text: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 12.5 * dpi, false)?,
            })
        });
        let look = pane::Look {
            ground: Some((st.bar.background, st.glass.opacity)),
            ..pane::Look::new(&st.bar, st.glass, st.bar.margin == (0, 0))
        };
        let Some((rt, fresh)) = surface.and_then(|g| g.target(st.hwnd, st.size, look)) else {
            return;
        };
        if fresh {
            // Bitmaps belonged to the previous target, and the common ground to its device.
            st.bitmaps.clear();
            st.sheet = None;
        }
        if st.joined {
            // (Its ground is laid at the launcher's next step.)
            if fresh {
                crate::ui::launcher::follow();
            }
            pose(st);
            let _ = pane::commit();
        }
        let Some(mut g) = st.gfx.take() else { return };
        if !g.show(unsafe { draw(st, &rt, &g) }) {
            // Device lost (sleep, driver update): recreated and drawn again right away.
            let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
        }
        st.gfx = Some(g);
    });
}

/// Returns false when the device was lost.
unsafe fn draw(st: &mut State, rt: &ID2D1RenderTarget, g: &Surface<Gfx>) -> bool {
    let s = g.scale;
    let c = st.bar.clone();
    let canvas = Canvas::new(rt.clone(), &g.dw);
    let (side, thick) = (st.side, thickness(s) as f32);
    let on = |l: f32, t: f32, r: f32, b: f32| turn(side, thick, gfx::rect(l, t, r, b));
    // The cell starting at `x`, and the line parting two sections there.
    let cell_at = |x: f32| {
        on(
            x + 2.0 * s,
            (PAD + 2.0) * s,
            x + (CELL - 2.0) * s,
            (PAD + CELL - 2.0) * s,
        )
    };
    let line_at = |x: f32| on(x, (PAD + 12.0) * s, x + s.max(1.0), (PAD + CELL - 12.0) * s);
    rt.BeginDraw();
    rt.Clear(Some(&gfx::color(0, 0.0)));
    let pins = pins();
    // While an icon is dragged, the others make room where it would land.
    let order: Vec<usize> = (0..pins.len()).collect();
    let (dragged, order) = match (st.press, st.drag) {
        (Some((from, ..)), Some((x, _))) => (Some(from), moved(order, from, slot_at(st, x, pins.len()))),
        _ => (None, order),
    };
    let np = pins.len();
    // The pins in their (dragged) order, then the others.
    let mut shown: Vec<(usize, String)> = order
        .iter()
        .enumerate()
        .filter(|(_, &i)| Some(i) != dragged)
        .map(|(slot, &i)| (slot, pins[i].clone()))
        .collect();
    shown.extend(st.others.iter().enumerate().map(|(j, o)| (np + j, o.0.clone())));
    let (clip_l, clip_r) = others_clip(st);
    let mut clipped = false;
    if !st.others.is_empty() {
        let x = (st.room.0 - SEP / 2.0 * s).round();
        canvas.fill(line_at(x), 0.0, c.text, 0.25);
    }
    // The application whose windows the view shows (`ui::peek`): in the accent colour.
    let viewed = crate::ui::peek::view_app();
    for (slot, id) in shown {
        let x = slot_x(st, np, slot);
        // The others show past the separator only, fading out where they are cut.
        let mut alpha = 1.0;
        if slot >= np {
            let center = x + CELL * s / 2.0;
            let fade = CELL * s / 2.0;
            alpha = ((center - clip_l) / fade).min((clip_r - center) / fade).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            if !clipped {
                rt.PushAxisAlignedClip(&on(clip_l, 0.0, clip_r, thick), D2D1_ANTIALIAS_MODE_ALIASED);
                clipped = true;
            }
        }
        if viewed.as_deref() == Some(id.as_str()) {
            let cell = cell_at(x);
            canvas.fill(cell, 10.0 * s, c.accent, 0.3);
            canvas.stroke(cell, 10.0 * s, 1.5 * s, c.accent, 0.9);
        } else if dragged.is_none() && st.hover == Some(slot) {
            let cell = cell_at(x);
            canvas.fill(cell, 10.0 * s, c.text, if st.press.is_some() { 0.16 } else { 0.09 });
        }
        let mag = st.mag.get(slot).copied().unwrap_or(1.0);
        draw_icon(st, rt, &canvas, g, &id, x, mag, alpha);
        // It has windows: a dot by the icon, on the screen edge's side, a longer mark when one has the focus (accent) or
        // asks for attention (warning colour, as in the bar).
        if let Some(mark) = st.running.get(&id).map(|r| r.mark) {
            let (cx, cy, r) = (x + CELL * s / 2.0, (PAD + CELL - 3.0) * s, 2.0 * s);
            let (half, color, mark_alpha) = match mark {
                Mark::Open => (r, c.text, 0.6),
                Mark::Focused => (3.0 * r, c.accent, 1.0),
                Mark::Urgent => (3.0 * r, c.warning, 1.0),
            };
            canvas.fill(on(cx - half, cy - r, cx + half, cy + r), r, color, alpha * mark_alpha);
        }
        // Its `dock N` number (1 to 9, then 0), on the corner of the icon.
        if st.numbers && dragged.is_none() && slot < np {
            let (r, cx, cy) = (9.0 * s, x + (CELL - 11.0) * s, (PAD + CELL - 11.0) * s);
            let badge = on(cx - r, cy - r, cx + r, cy + r);
            let center = ((badge.left + badge.right) / 2.0, (badge.top + badge.bottom) / 2.0);
            canvas.fill_circle(center, r, c.accent, 1.0);
            if let Some((layout, m)) = canvas.layout(&((slot + 1) % 10).to_string(), &g.text, 2.0 * r) {
                let at = ((center.0 - m.width / 2.0).round(), (center.1 - m.height / 2.0).round());
                canvas.draw_text(&layout, at, c.background, 1.0);
            }
        }
    }
    if clipped {
        rt.PopAxisAlignedClip();
    }
    let icons = BUTTONS.with(|b| b.borrow().iter().map(|b| b.1.clone()).collect::<Vec<_>>());
    for (b, icon) in icons.iter().enumerate() {
        let (x, slot) = (button_x(st, b), np + st.others.len() + b);
        // (Extended, the space before them parts them from the others.)
        if b == 0 && np + st.others.len() > 0 && !st.extend {
            let line = (x - SEP / 2.0 * s).round();
            canvas.fill(line_at(line), 0.0, c.text, 0.25);
        }
        if dragged.is_none() && st.hover == Some(slot) {
            let cell = cell_at(x);
            canvas.fill(cell, 10.0 * s, c.text, if st.press.is_some() { 0.16 } else { 0.09 });
        }
        let mag = st.mag.get(slot).copied().unwrap_or(1.0);
        draw_button(st, rt, &canvas, g, icon, x, mag);
    }
    // (get: the pins may have changed during the drag, from the launcher.)
    if let (Some(pin), Some((x, y))) = (dragged.and_then(|i| pins.get(i)), st.drag) {
        let cell = (x as f32 - CELL * s / 2.0).clamp(0.0, length(st) as f32 - CELL * s);
        // Dimmed while dropping it would unpin it.
        let alpha = if dragged_out(st, y) { 0.35 } else { 1.0 };
        draw_icon(st, rt, &canvas, g, pin, cell, 1.0, alpha);
    }
    rt.EndDraw(None, None).is_ok()
}

/// Icon `name`, `full` pixels wide, or nothing if it has none; None while it loads. `grown`: the
/// largest bitmap, to scale down (sharper than scaled up), or the other one until it is there.
unsafe fn icon_bitmap(
    st: &mut State,
    rt: &ID2D1RenderTarget,
    name: String,
    full: f32,
    grown: bool,
) -> Option<Option<ID2D1Bitmap>> {
    let px = if grown { (full * MAG).round() } else { full } as u32;
    let key = (name, px);
    if let Some(b) = st.bitmaps.get(&key) {
        return Some(Some(b.clone()));
    }
    let Some(icon) = crate::ui::launcher::icon_soon(&key.0, px, || win32::redraw(CLASS)) else {
        return st.bitmaps.get(&(key.0, full as u32)).map(|b| Some(b.clone()));
    };
    let b = icon.and_then(|ic| gfx::bitmap(rt, ic.size, &ic.bgra));
    if let Some(b) = &b {
        st.bitmaps.insert(key, b.clone());
    }
    Some(b)
}

/// Application `id`'s icon in the cell starting at `x`, grown by `mag` away from the screen
/// edge, on whole pixels (drawn 1:1 when not grown).
#[allow(clippy::too_many_arguments)]
unsafe fn draw_icon(
    st: &mut State,
    rt: &ID2D1RenderTarget,
    p: &Canvas,
    g: &Surface<Gfx>,
    id: &str,
    x: f32,
    mag: f32,
    alpha: f32,
) {
    let s = g.scale;
    let full = (ICON * s).round();
    // Smaller while it pulses.
    let size = (full * mag * zoom(st, id)).round();
    let bottom = (PAD * s + (CELL * s + full) / 2.0 - hop(st, id) * s).round();
    let left = (x + (CELL * s - size) / 2.0).round();
    let r = turn(
        st.side,
        thickness(s) as f32,
        gfx::rect(left, bottom - size, left + size, bottom),
    );
    match icon_bitmap(st, rt, crate::ui::launcher::parsing_name(id), full, size > full) {
        // (It comes.)
        None => {}
        Some(Some(b)) => rt.DrawBitmap(
            &b,
            Some(&r),
            p.opacity() * alpha,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        ),
        // Uninstalled application: a generic icon (drag it out to unpin it).
        Some(None) => {
            let c = &st.bar;
            p.fill(r, 10.0 * s, c.accent, 0.16 * alpha);
            let glyph = crate::ui::launcher::items::glyph::APP.to_string();
            if let Some((layout, m)) = p.layout(&glyph, &g.glyph, size) {
                let at = (
                    (r.left + (size - m.width) / 2.0).round(),
                    (r.top + (size - m.height) / 2.0).round(),
                );
                p.draw_text(&layout, at, c.accent, alpha);
            }
        }
    }
}

/// A button in the cell starting at `x`: a tile with its icon (a glyph in the accent colour),
/// grown by `mag` away from the screen edge as the icons.
unsafe fn draw_button(
    st: &mut State,
    rt: &ID2D1RenderTarget,
    p: &Canvas,
    g: &Surface<Gfx>,
    icon: &MenuIcon,
    x: f32,
    mag: f32,
) {
    let s = g.scale;
    let full = (ICON * s).round();
    let size = (full * mag).round();
    let bottom = (PAD * s + (CELL * s + full) / 2.0).round();
    let left = (x + (CELL * s - size) / 2.0).round();
    let r = turn(
        st.side,
        thickness(s) as f32,
        gfx::rect(left, bottom - size, left + size, bottom),
    );
    let accent = st.bar.accent;
    let c = match icon {
        MenuIcon::Glyph(c) => *c,
        MenuIcon::File(f) => {
            let Some(bitmap) = icon_bitmap(st, rt, crate::ui::bar::expand_env(f), full, size > full) else {
                return;
            };
            if let Some(b) = bitmap {
                rt.DrawBitmap(&b, Some(&r), p.opacity(), D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                return;
            }
            crate::ui::launcher::items::glyph::APP
        }
    };
    p.fill(r, 10.0 * s * mag, accent, 0.16);
    let Some((layout, m)) = p.layout(&c.to_string(), &g.glyph, full) else {
        return;
    };
    let (cx, cy) = (r.left + size / 2.0, r.top + size / 2.0);
    let scaled = |k: f32| windows_numerics::Matrix3x2 {
        M11: k,
        M12: 0.0,
        M21: 0.0,
        M22: k,
        M31: cx * (1.0 - k),
        M32: cy * (1.0 - k),
    };
    // The glyph grows with its tile, around its centre.
    rt.SetTransform(&scaled(mag));
    p.draw_text(
        &layout,
        ((cx - m.width / 2.0).round(), (cy - m.height / 2.0).round()),
        accent,
        1.0,
    );
    rt.SetTransform(&scaled(1.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_go_round() {
        let apps: Vec<(String, ())> = ["a", "b", "c"].iter().map(|s| (s.to_string(), ())).collect();
        let next = |app: &str, dir: i32| neighbour(&apps, app, dir).map(|a| a.0);
        assert_eq!(next("a", 1).as_deref(), Some("b"));
        assert_eq!(next("c", 1).as_deref(), Some("a"));
        assert_eq!(next("a", -1).as_deref(), Some("c"));
        // Gone from the dock: the first.
        assert_eq!(next("x", 1).as_deref(), Some("a"));
        assert_eq!(neighbour::<()>(&[], "a", 1), None);
    }

    /// (Its dock is transparent. Off-screen, it would not be drawn.)
    #[test]
    fn an_icon_shows_once_it_is_loaded() {
        let program = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        PINS.with(|p| *p.borrow_mut() = Some(vec![vec![program]]));
        let work = Rect::new(0, 0, 400, 100);
        let look = Look {
            side: DockSide::Bottom,
            icon: 40,
            extend: false,
            per_monitor: false,
            bar: &BarConfig::default(),
            glass: Glass::default(),
        };
        let h = create("", work, 96, look).unwrap();
        with(h, |st| (st.from, st.to, st.size) = (1.0, 1.0, (work.w, work.h)));
        crate::ui::fade::set_opacity(h, 0.0);
        win32::show_topmost(h, work.x, work.y, work.w, work.h);
        // Drawn without it first, then again with it, by itself.
        let start = Instant::now();
        while with(h, |st| st.bitmaps.is_empty()).unwrap() {
            assert!(start.elapsed().as_secs() < 10, "it never comes");
            // SAFETY: the messages of this thread's windows.
            unsafe {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&m);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        release_graphics();
    }

    #[test]
    fn pins_file() {
        assert_eq!(parse(" a\r\n\nb\na\n"), [["a"], ["b"]]);
        // Attached windows: after a tab, to one pin only, let go all at once.
        let pins = parse("a\tx\nb\n");
        assert_eq!(pins, [vec!["a", "x"], vec!["b"]]);
        assert_eq!(attached(pins.clone(), "b", Some("X")), [vec!["a"], vec!["b", "X"]]);
        assert_eq!(attached(pins, "a", None), [vec!["a"], vec!["b"]]);
        assert_eq!(
            parse(&(0..12).map(|i| format!("{i}\n")).collect::<String>()).len(),
            MAX_PINS
        );
        assert_eq!(moved(vec![1, 2, 3], 0, 2), [2, 3, 1]);
        assert_eq!(moved(vec![1, 2, 3], 2, 0), [3, 1, 2]);
        assert_eq!(moved(vec![1, 2, 3], 1, 9), [1, 3, 2]);
    }

    #[test]
    fn layout() {
        // Two pins, then the others past the separator.
        assert_eq!(left(2, 1), PAD + CELL);
        assert_eq!(left(2, 2), PAD + 2.0 * CELL + SEP);
        assert_eq!(mag_target(Some(3), 3), MAG);
        assert_eq!(mag_target(Some(3), 4), 1.0);
        assert_eq!(mag_target(None, 0), 1.0);
        // Centred at the bottom of the work area, its margin below; wider past the separator.
        let work = Rect::new(0, 0, 1000, 800);
        let (r, inset, scroll) = rect_in(DockSide::Bottom, work, 1.0, (2, 0, 0), (5, 10), false);
        assert_eq!((r.x * 2 + r.w, r.bottom(), inset, scroll), (1000, 795, 0, 0));
        assert_eq!(
            rect_in(DockSide::Bottom, work, 1.0, (2, 1, 0), (5, 10), false).0.w,
            r.w + (CELL + SEP) as i32
        );
        // The buttons past their separator; alone, without one.
        assert_eq!(
            rect_in(DockSide::Bottom, work, 1.0, (2, 0, 2), (5, 10), false).0.w,
            r.w + (2.0 * CELL + SEP) as i32
        );
        assert_eq!(
            rect_in(DockSide::Bottom, work, 1.0, (0, 0, 1), (5, 10), false).0.w,
            (PAD * 2.0 + CELL) as i32
        );
        // Extended: across the work area but its side margins, the icons centred in it.
        let (e, inset, _) = rect_in(DockSide::Bottom, work, 1.0, (2, 0, 0), (5, 10), true);
        assert_eq!((e.x, e.w, e.bottom(), inset), (10, 980, 795, 0));
        let (a, ..) = rect_in(DockSide::Bottom, work, 1.0, (2, 0, 0), (0, 0), true);
        assert_eq!((a.x, a.w, a.bottom()), (0, 1000, 800));
        // Too many for the width: as wide as it goes, the others scrolling the rest (the
        // buttons stay).
        let (wide, inset, scroll) = rect_in(DockSide::Bottom, work, 1.0, (2, 30, 1), (5, 10), false);
        let all = (PAD * 2.0 + 33.0 * CELL + 2.0 * SEP) as i32;
        assert_eq!((wide.x, wide.w, inset, scroll), (10, 980, 0, all - 980));
    }

    #[test]
    fn columns() {
        // Extended on a side, in line with the windows (10 px off the work area all round)...
        let work = Rect::new(-1920, 37, 1920, 1043);
        let windows = work.shrink(10);
        let bar = BarConfig {
            margin: (5, 10),
            ..Default::default()
        };
        let (thick, n) = (thickness(1.0), (2, 1, 1));
        let at = |side, extend| rect_in(side, work, 1.0, n, margins(side, &bar), extend).0;
        let (l, r) = (at(DockSide::Left, true), at(DockSide::Right, true));
        assert_eq!(
            (l.x, l.y, l.w, l.bottom()),
            (windows.x, windows.y, thick, windows.bottom())
        );
        assert_eq!((r.right(), r.y, r.w, r.h), (windows.right(), l.y, thick, l.h));
        // ...or centred along the edge, as long as at the bottom.
        let (c, b) = (at(DockSide::Left, false), at(DockSide::Bottom, false));
        assert_eq!((c.x, c.h, c.y - work.y), (windows.x, b.w, (work.h - c.h) / 2));
        // Turned: along the dock, and the screen edge's side on the edge.
        let mark = gfx::rect(10.0, 60.0, 14.0, 64.0);
        let ltrb = |r: D2D_RECT_F| (r.left, r.top, r.right, r.bottom);
        assert_eq!(ltrb(turn(DockSide::Right, 72.0, mark)), (60.0, 10.0, 64.0, 14.0));
        assert_eq!(ltrb(turn(DockSide::Left, 72.0, mark)), (8.0, 10.0, 12.0, 14.0));
        assert_eq!(to_edge(DockSide::Right, r, work).right(), 0);
        assert_eq!(to_edge(DockSide::Left, l, work).x, -1920);
    }

    #[test]
    fn drawn_again_only_when_its_icons_move() {
        let look = Look {
            side: DockSide::Bottom,
            icon: 40,
            extend: false,
            per_monitor: false,
            bar: &BarConfig::default(),
            glass: Glass::default(),
        };
        // (Its window stays hidden.)
        let h = create("", Rect::new(0, 0, 1000, 800), 96, look).unwrap();
        let pulse = |p: Option<&str>| with(h, |st| st.pulse = p.map(|id| (id.to_string(), Instant::now())));
        let drawn = |busy| with(h, |st| step(st, busy).1).unwrap();
        drawn(false);
        assert!(!drawn(false), "only sliding");
        pulse(Some("a"));
        assert!(drawn(false));
        assert!(!drawn(true), "windows move");
        pulse(None);
        assert!(!drawn(true));
        assert!(drawn(false), "its icon back in place once they have landed");
        assert!(!drawn(false));
        destroy(h);
    }

    #[test]
    fn others_room_is_between_the_pins_and_the_buttons() {
        let (l, r) = others_room(400.0, 0.0, 1.0, 2, 3, 1);
        assert_eq!((l, r), (left(2, 2), 400.0 - PAD - CELL - SEP));
        // No buttons: to the end of the icons.
        assert_eq!(others_room(400.0, 10.0, 1.0, 2, 3, 0).1, 390.0 - PAD);
    }
}
