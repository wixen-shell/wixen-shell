//! The launcher: a keyboard-first search box over applications, files, open windows, Wixen-Shell commands,
//! system actions, a calculator and the web (`bind = SUPER, SPACE, launcher`).
//!
//! One popup window, created on first use and then shown / hidden, drawn with Direct2D over a
//! translucent backdrop, or out of the dock, on one ground with it ([`joined`]). Everything runs on
//! the main thread; what the user picks is queued ([`drain`]) and carried out by the app
//! (workspaces, focus, launching unelevated...).

mod apps;
mod files;
pub mod items;
mod joined;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::i18n::tr;
use crate::sys::win32;
use crate::ui::bar::Tween;
use crate::ui::dock;
use crate::ui::fade::{self, Fade};
use crate::ui::gfx::{self, Canvas, Surface};
use crate::ui::joint::Ground;
use crate::ui::pane::{self, Look};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, ID2D1RenderTarget, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS, DWRITE_TEXT_RANGE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRectRgn, EndPaint, InvalidateRect, SetWindowRgn, UpdateWindow, PAINTSTRUCT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::{BarConfig, LauncherConfig};
use wixen_core::geom::Rect;
use wixen_core::keys::Bind;
use wixen_core::launcher::History;

pub use apps::refresh as refresh_apps;
/// Icons of shell items (also for the bar's minimized windows).
pub(crate) use apps::{apps as app_list, downscale, icon, icon_soon, parsing_name, preview, thumbnail, App, Preview};
use items::{Do, IconSrc, Item, WinInfo};
use joined::Place;

/// What the app needs to open the launcher.
pub struct OpenCtx {
    /// Text typed in advance (`launcher, =` opens the calculator).
    pub initial: String,
    pub windows: Vec<WinInfo>,
    /// Work area and DPI of the focused monitor.
    pub work: Rect,
    pub dpi: u32,
    pub bar: BarConfig,
    pub cfg: LauncherConfig,
    /// The key binds (`#` lists them).
    pub binds: Vec<Bind>,
    /// Workspaces of the focused monitor (Tab cycles through them).
    pub workspaces: usize,
    /// The dock it comes out of ([`dock::invite`]); None: a window of its own.
    pub dock: Option<HWND>,
}

/// Where to launch: the N-th workspace of the focused monitor, or a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsChoice {
    Index(i32),
    New,
}

/// An entry the user chose.
#[derive(Debug)]
pub struct Launch {
    pub act: Do,
    /// Ctrl+Enter: as administrator.
    pub admin: bool,
    pub ws: Option<WsChoice>,
    /// Alt+Enter: show the file in Explorer instead.
    pub reveal: bool,
}

const CLASS: PCWSTR = w!("WixenLauncher");
const WM_LAUNCHER_HIDE: u32 = WM_APP + 70;
/// The files were read again.
const WM_LAUNCHER_FILES: u32 = WM_APP + 71;
const TIMER_CARET: usize = 1;
const TIMER_ANIM: usize = 2;
const TIMER_FADE: usize = 3;
const ANIM_MS: f32 = 150.0;
/// Joined to a dock: how long it takes to come out of it, to go back in, and to change its height.
const OUT_MS: f32 = 220.0;
const IN_MS: f32 = 140.0;
const GLIDE_MS: f32 = 150.0;

// Layout, in DIPs (scaled by the monitor DPI).
const WIDTH: f32 = 680.0;
const PAD: f32 = 12.0;
const INPUT_H: f32 = 58.0;
const ROW_H: f32 = 52.0;
const LIST_PAD: f32 = 6.0;
const FOOTER_H: f32 = 32.0;
const ICON: f32 = 32.0;
/// The dock star at the right of application rows.
const STAR_W: f32 = 28.0;

struct Gfx {
    input: IDWriteTextFormat,
    title: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    small: IDWriteTextFormat,
    chip: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    glyph_big: IDWriteTextFormat,
}

struct State {
    hwnd: HWND,
    shown: bool,
    ctx: OpenCtx,
    text: Vec<char>,
    caret: usize,
    all_selected: bool,
    items: Vec<Item>,
    sel: usize,
    top: usize,
    hover: Option<usize>,
    ws: Option<WsChoice>,
    /// Key of the destructive entry waiting for a second Enter.
    confirm: Option<String>,
    history: History,
    prev_fg: HWND,
    fade: Fade,
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
    gfx: Option<Surface<Gfx>>,
    opened: Instant,
    caret_on: bool,
    /// Final position (the window slides in from slightly below).
    pos: (i32, i32),
    size: (i32, i32),
    last_mouse: (i32, i32),
    /// The part of a notch the wheel has turned (touchpad).
    wheel: f32,
    joined: Option<Joined>,
}

/// The launcher joined to a dock: its window is always as high as it gets, and shows only what is on
/// their common ground, which changes little by little.
struct Joined {
    dock: HWND,
    place: Place,
    /// How far it is out of the dock (0 to 1), and how high.
    out: Tween,
    height: Tween,
    /// How long it takes to go where `out` goes.
    ms: f32,
    /// The dock is on its way, on its own ground: the launcher comes out once it is there.
    waits: bool,
    /// What it shows: moved by that much, and only that part of it.
    slide: (f32, f32),
    part: D2D_RECT_F,
    /// The window takes the mouse on that part only.
    cut: bool,
}

impl Joined {
    /// Come out of the dock (1), or go back in (0), from where it is, in `ms`.
    fn go(&mut self, to: f32, ms: f32) {
        self.out = Tween::fixed(self.out.value(self.ms));
        self.out.set(to, ms);
        self.ms = ms;
    }
}

/// Its window (0: none yet), for the dock to tell it something at any time ([`follow`]).
static WINDOW: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    static OUT: RefCell<VecDeque<Launch>> = const { RefCell::new(VecDeque::new()) };
    /// First half of a character beyond U+FFFF (emoji): WM_CHAR brings it in two halves.
    static HIGH_SURROGATE: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

/// Run `f` on the state unless it is already borrowed (re-entrant window messages).
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Entries chosen since the last call.
pub fn drain() -> Vec<Launch> {
    OUT.with(|o| o.borrow_mut().drain(..).collect())
}

pub fn is_open() -> bool {
    with(|s| s.shown).unwrap_or(false)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn history_path() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("launcher-history.tsv")
}

/// Read the files of `folders` (`launcher:files`) again, unless it was just done.
pub fn refresh_files(folders: &[String]) {
    files::refresh(folders, || {
        if let Some(h) = window() {
            // SAFETY: a message without pointers.
            let _ = unsafe { PostMessageW(Some(h), WM_LAUNCHER_FILES, WPARAM(0), LPARAM(0)) };
        }
    });
}

/// Draw it again, from any thread.
fn redraw() {
    if let Some(h) = window() {
        // SAFETY: plain call, no pointers.
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

/// Its window, from any thread; None before the first use.
fn window() -> Option<HWND> {
    let h = WINDOW.load(Ordering::Relaxed);
    (h != 0).then_some(HWND(h as *mut _))
}

fn create_window() -> Option<HWND> {
    win32::register_class(CLASS, Some(wndproc));
    // Icons come from shell items (COM) on this thread.
    // SAFETY: COM initialisation of the current thread, no pointers.
    let _ = unsafe {
        windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED)
    };
    let h = win32::create_tool_popup(CLASS, w!("Wixen-Shell launcher"))?;
    pane::style_window(h, true);
    fade::set_layered(h, true);
    WINDOW.store(h.0 as isize, Ordering::Relaxed);
    Some(h)
}

/// Show the launcher (or hide it if it is open: the same bind toggles it).
pub fn open(ctx: OpenCtx) {
    if is_open() {
        hide();
        return;
    }
    let exists = with(|_| ()).is_some();
    if !exists {
        let Some(h) = create_window() else {
            tracing::warn!("launcher: cannot create the window");
            return;
        };
        let history = History::parse(&crate::conf::read_own(&history_path()));
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                shown: false,
                ctx: OpenCtx {
                    initial: String::new(),
                    windows: Vec::new(),
                    work: ctx.work,
                    dpi: ctx.dpi,
                    bar: ctx.bar.clone(),
                    cfg: ctx.cfg.clone(),
                    binds: Vec::new(),
                    workspaces: 0,
                    dock: None,
                },
                text: Vec::new(),
                caret: 0,
                all_selected: false,
                items: Vec::new(),
                sel: 0,
                top: 0,
                hover: None,
                ws: None,
                confirm: None,
                history,
                prev_fg: HWND::default(),
                fade: Fade::default(),
                bitmaps: HashMap::new(),
                gfx: None,
                opened: Instant::now(),
                caret_on: true,
                pos: (0, 0),
                size: (0, 0),
                last_mouse: (i32::MIN, i32::MIN),
                wheel: 0.0,
                joined: None,
            })
        });
    }
    if with(|st| st.joined.as_ref().map(|j| j.dock)).flatten() != ctx.dock {
        // (Still on its way back into another dock, or fading out.)
        hide_now();
    }
    apps::refresh(Duration::from_secs(120));
    refresh_files(&ctx.cfg.files);
    let prev = unsafe { GetForegroundWindow() };
    with(|st| {
        st.text = ctx.initial.chars().collect();
        st.caret = st.text.len();
        st.all_selected = false;
        st.ws = None;
        st.confirm = None;
        st.hover = None;
        st.prev_fg = prev;
        st.ctx = ctx;
        st.shown = true;
        st.opened = Instant::now();
        st.caret_on = true;
        st.last_mouse = (i32::MIN, i32::MIN);
        refresh(st);
    });
    if come_out() {
        return;
    }
    let Some((h, (x, y), (cw, ch), fade)) = with(|st| {
        let (w, hgt) = window_size(st);
        let work = st.ctx.work;
        let x = work.x + (work.w - w) / 2;
        let y = work.y + (work.h as f32 * 0.18) as i32;
        st.pos = (x, y);
        st.size = (w, hgt);
        (st.hwnd, (x, y), (w, hgt), st.fade)
    }) else {
        return;
    };
    unsafe {
        let dy = (10.0 * scale()) as i32;
        let fade = fade.open(h, TIMER_FADE, ANIM_MS, || {
            win32::show_topmost(h, x, y + dy, cw, ch);
        });
        with(|st| (st.fade, st.opened) = (fade, Instant::now()));
        crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
        let _ = SetTimer(Some(h), TIMER_CARET, 530, None);
        let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

// ── Joined to a dock ─────────────────────────────────────────────────────────────────────────

/// Open the launcher out of its dock, if it has one. False: it is a window of its own.
fn come_out() -> bool {
    let at = with(|st| st.ctx.dock)
        .flatten()
        .and_then(|d| Some((d, dock::stand(d)?)));
    let Some((h, place, new)) = with(|st| {
        let Some((dock, at)) = at else {
            // (Its style is that of the window it is again.)
            pane::style_window(st.hwnd, true);
            fade::set_layered(st.hwnd, true);
            return None;
        };
        let place = Place::new(at.side, at.rect, st.ctx.work, st.scale(), st.ctx.cfg.max_results);
        // (Closed a moment ago, it comes out again from where it is.)
        let new = st.joined.is_none();
        let j = st.joined.get_or_insert(Joined {
            dock,
            place,
            out: Tween::fixed(0.0),
            height: Tween::fixed(0.0),
            ms: 0.0,
            waits: true,
            slide: (0.0, 0.0),
            part: D2D_RECT_F::default(),
            cut: false,
        });
        (j.place, j.waits) = (place, true);
        st.size = (place.window.w, place.window.h);
        (st.sel, st.top) = (0, 0);
        let height = st.content_height() as f32;
        let ms = st.glide_ms();
        if let Some(j) = &mut st.joined {
            if new {
                j.height = Tween::fixed(height);
            } else {
                j.height.set(height, ms);
            }
        }
        Some((st.hwnd, place, new))
    })
    .flatten() else {
        return false;
    };
    let r = place.window;
    if new {
        // It draws nothing behind it, and comes out of the dock without fading.
        pane::style_window(h, false);
        fade::set_layered(h, false);
    }
    uncut();
    win32::show_topmost(h, r.x, r.y, r.w, r.h);
    crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
    // SAFETY: plain calls about our own window, outside any borrow: it paints.
    unsafe {
        let _ = SetTimer(Some(h), TIMER_CARET, 530, None);
        let _ = InvalidateRect(Some(h), None, false);
        let _ = UpdateWindow(h);
    }
    follow();
    step();
    true
}

/// The dock the launcher is out of, or one of them is to move: a step of it soon. (At any time, even
/// from within the launcher.)
pub fn follow() {
    let h = WINDOW.load(Ordering::Relaxed);
    if h != 0 {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(Some(HWND(h as *mut _)), TIMER_ANIM, 10, None) };
    }
}

/// The dock it is out of, while it is open.
pub fn joined_to() -> Option<HWND> {
    with(|st| st.joined.as_ref().filter(|_| st.shown).map(|j| j.dock)).flatten()
}

/// Dock `h` goes away for good, or elsewhere: the launcher out of it closes at once.
pub fn leave(h: HWND) {
    if with(|st| st.joined.as_ref().map(|j| j.dock)).flatten() == Some(h) {
        hide_now();
    }
}

/// The whole window takes the mouse again: what shows of it is about to change.
fn uncut() {
    if let Some(Some(h)) = with(|st| {
        let j = st.joined.as_mut()?;
        std::mem::take(&mut j.cut).then_some(st.hwnd)
    }) {
        // SAFETY: plain window call on our own window.
        unsafe { SetWindowRgn(h, None, false) };
    }
}

/// A step of the launcher joined to a dock: their ground, and what shows of the launcher on it, as
/// they are now, in one image.
fn step() {
    let Some((h, dock, shown)) = with(|st| Some((st.hwnd, st.joined.as_ref()?.dock, st.shown))).flatten() else {
        return;
    };
    let Some(at) = dock::stand(dock) else {
        hide_now();
        return;
    };
    if shown && at.leaves {
        // (An application went fullscreen over it...)
        hide();
        return;
    }
    let Some((window, ground, room, look, rest)) = with(|st| {
        let (scale, animate, rows) = (st.scale(), st.ctx.bar.animate, st.ctx.cfg.max_results);
        let place = Place::new(at.side, at.rect, st.ctx.work, scale, rows);
        let before = st.joined.as_mut().map(|j| std::mem::replace(&mut j.place, place))?;
        // (The dock got longer, or moved.)
        let window = (before.window != place.window).then_some(place.window);
        if window.is_some() {
            st.size = (place.window.w, place.window.h);
            ensure_visible(st);
            let height = st.content_height() as f32;
            st.joined.as_mut()?.height = Tween::fixed(height);
        }
        let j = st.joined.as_mut()?;
        if j.waits && (at.joined || !at.moving) {
            j.waits = false;
            if st.shown {
                j.go(1.0, if animate { OUT_MS } else { 0.0 });
            }
        }
        let glide = if animate { GLIDE_MS } else { 0.0 };
        let (out, height) = (j.out.value(j.ms), j.height.value(glide));
        let (base, part) = place.ground(out, height);
        j.slide = place.slide(out, height);
        // On its ground only, inside its border.
        let line = scale.floor();
        let (x, y) = (
            (part.x - place.window.x) as f32 - j.slide.0,
            (part.y - place.window.y) as f32 - j.slide.1,
        );
        j.part = gfx::rect(
            x + line,
            y + line,
            x + (part.w as f32 - line).max(line),
            y + (part.h as f32 - line).max(line),
        );
        (j.slide.0, j.slide.1) = (j.slide.0 + at.away.0 as f32, j.slide.1 + at.away.1 as f32);
        pose(st.joined.as_ref(), st.gfx.as_ref());
        // Its own look once out, the dock's before.
        let glass = st.ctx.cfg.glass;
        let opacity = at.glass.opacity + (glass.opacity - at.glass.opacity) * out;
        let look = Look {
            ground: Some((st.ctx.bar.background, opacity)),
            ..Look::new(&st.ctx.bar, glass, at.corner == 0.0)
        };
        let moved = |r: Rect| r.translate(at.away.0, at.away.1);
        let ground = Ground {
            side: at.side,
            dock: moved(base),
            out: moved(part),
            corner: at.corner,
            scale,
        };
        let j = st.joined.as_ref()?;
        let rest = !j.waits && !at.moving && j.out.done(j.ms) && j.height.done(glide);
        // (The dock on its own ground until it is there.)
        let ground = (!j.waits || at.joined).then_some(ground);
        Some((
            window,
            ground,
            place.dock.union(&at.edge).union(&place.window),
            look,
            rest,
        ))
    })
    .flatten() else {
        return;
    };
    if let Some(r) = window {
        uncut();
        // SAFETY: plain window calls on our own window.
        unsafe {
            let _ = SetWindowPos(h, None, r.x, r.y, r.w, r.h, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
    if rest && !shown {
        back_in();
        return;
    }
    if let Some(ground) = ground {
        dock::join(dock, Some((room, look, ground)));
        // (The first time, or the dock put above the launcher.)
        if window.is_some() || !at.joined {
            raise();
        }
    }
    if rest {
        // SAFETY: a timer on our own window.
        let _ = unsafe { KillTimer(Some(h), TIMER_ANIM) };
        cut();
    }
}

/// At rest, the window takes the mouse where the launcher shows only: around it, a click goes to the
/// window there.
fn cut() {
    let Some(Some((h, r))) = with(|st| {
        let height = st.content_height();
        let (w, whole) = st.size;
        let j = st.joined.as_mut().filter(|j| !j.cut && height < whole)?;
        j.cut = true;
        let top = if j.place.flipped() { whole - height } else { 0 };
        Some((st.hwnd, Rect::new(0, top, w, height)))
    }) else {
        return;
    };
    // SAFETY: plain calls; the window owns the region once it took it.
    unsafe { SetWindowRgn(h, Some(CreateRectRgn(r.x, r.y, r.right(), r.bottom())), false) };
}

/// The launcher is back in its dock: they are apart again.
fn back_in() {
    uncut();
    let Some((h, Some(joined))) = with(|st| (st.hwnd, st.joined.take())) else {
        return;
    };
    // SAFETY: plain calls about our own window.
    unsafe {
        let _ = KillTimer(Some(h), TIMER_ANIM);
        let _ = ShowWindow(h, SW_HIDE);
    }
    dock::join(joined.dock, None);
}

/// What a launcher joined to a dock shows is where its last step put it.
fn pose(joined: Option<&Joined>, gfx: Option<&Surface<Gfx>>) {
    if let Some(g) = gfx {
        g.slide(joined.map_or((0.0, 0.0), |j| j.slide));
        g.veil(1.0, joined.map(|j| j.part));
    }
}

fn scale() -> f32 {
    with(|st| st.ctx.dpi as f32 / 96.0).unwrap_or(1.0)
}
/// Drop the Direct2D objects before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    ST.with(|s| s.borrow_mut().take());
}

/// Fade out; the keyboard goes back at once to the window that had it.
pub fn hide() {
    let Some((h, prev, fade)) = with(|st| {
        if !st.shown {
            return None;
        }
        st.shown = false;
        st.hover = None;
        Some((st.hwnd, st.prev_fg, st.fade))
    })
    .flatten() else {
        return;
    };
    unsafe {
        let _ = KillTimer(Some(h), TIMER_CARET);
        let _ = KillTimer(Some(h), TIMER_ANIM);
    }
    if with(|st| st.joined.is_some()) == Some(true) {
        // Back into its dock (at once if no window takes the keyboard back).
        if !fade::give_back(h, prev) {
            back_in();
            return;
        }
        uncut();
        with(|st| {
            let ms = if st.ctx.bar.animate { IN_MS } else { 0.0 };
            if let Some(j) = &mut st.joined {
                j.go(0.0, ms);
            }
        });
        follow();
        step();
        return;
    }
    let fade = fade.close(h, TIMER_FADE, prev);
    with(|st| st.fade = fade);
}

/// Hide at once, even while fading out: something else takes the whole screen.
pub fn hide_now() {
    hide();
    back_in();
    if let Some(h) = with(|st| {
        st.fade = Fade::default();
        st.hwnd
    }) {
        // SAFETY: plain calls about our own window.
        unsafe {
            let _ = KillTimer(Some(h), TIMER_FADE);
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// Back above the other topmost windows (the animation overlays), while it shows, with the dock it is
/// out of: the lowest of their windows then.
pub fn raise() -> Option<HWND> {
    let h = with(|st| st.hwnd).filter(|h| win32::raise_shown(*h))?;
    let dock = with(|st| st.joined.as_ref().map(|j| j.dock)).flatten();
    Some(dock.map_or(h, |d| dock::raise_under(d, h)))
}

fn visible_rows(st: &State) -> usize {
    let room = st.joined.as_ref().map_or(usize::MAX, |j| j.place.rows);
    st.items.len().min(st.ctx.cfg.max_results).min(room)
}

/// Height of a launcher with `rows` rows.
fn height(rows: usize, scale: f32) -> i32 {
    let list = if rows > 0 {
        1.0 + LIST_PAD * 2.0 + rows as f32 * ROW_H
    } else {
        0.0
    };
    ((INPUT_H + list + FOOTER_H) * scale).round() as i32
}

fn window_size(st: &State) -> (i32, i32) {
    match &st.joined {
        Some(j) => (j.place.window.w, j.place.window.h),
        None => ((WIDTH * st.scale()).round() as i32, st.content_height()),
    }
}

/// Where the parts of the launcher are in its window (pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Parts {
    /// Top of the field, of its first row, and from a row to the next: they go up from a field at the
    /// bottom.
    input: f32,
    first: f32,
    step: f32,
    footer: f32,
}

impl Parts {
    /// In a launcher `height` high that starts at `top` of its window.
    fn new(top: f32, height: f32, flipped: bool, s: f32) -> Parts {
        let bottom = top + height;
        if flipped {
            let input = bottom - INPUT_H * s;
            Parts {
                input,
                first: input - 1.0 - (LIST_PAD + ROW_H) * s,
                step: -ROW_H * s,
                footer: top,
            }
        } else {
            Parts {
                input: top,
                first: top + (INPUT_H + LIST_PAD) * s + 1.0,
                step: ROW_H * s,
                footer: bottom - FOOTER_H * s,
            }
        }
    }

    /// The row (0..`rows`) at `y`.
    fn row_at(&self, y: f32, rows: usize) -> Option<usize> {
        (0..rows).find(|i| {
            let top = self.first + *i as f32 * self.step;
            (top..top + self.step.abs()).contains(&y)
        })
    }
}

impl State {
    /// Scaling of its monitor.
    fn scale(&self) -> f32 {
        self.ctx.dpi as f32 / 96.0
    }

    /// Its height for its rows.
    fn content_height(&self) -> i32 {
        let h = height(visible_rows(self), self.scale());
        self.joined.as_ref().map_or(h, |j| j.place.fit(h))
    }

    /// Its field is at the bottom, against the dock: the rows go up from there.
    fn flipped(&self) -> bool {
        self.joined.as_ref().is_some_and(|j| j.place.flipped())
    }

    /// Which result is below another one: the next (1), or the one before (-1).
    fn down(&self) -> i32 {
        if self.flipped() {
            -1
        } else {
            1
        }
    }

    fn parts(&self) -> Parts {
        let height = self.content_height();
        let top = if self.flipped() { self.size.1 - height } else { 0 };
        Parts::new(top as f32, height as f32, self.flipped(), self.scale())
    }

    /// How long its height takes to change, joined to a dock.
    fn glide_ms(&self) -> f32 {
        if self.ctx.bar.animate {
            GLIDE_MS
        } else {
            0.0
        }
    }
}

/// Search again after the text changed.
fn refresh(st: &mut State) {
    let text: String = st.text.iter().collect();
    let ctx = items::Ctx {
        windows: &st.ctx.windows,
        entries: &st.ctx.cfg.entries,
        binds: &st.ctx.binds,
        history: &st.history,
        now: now_secs(),
    };
    st.items = items::search(&text, &ctx);
    st.sel = 0;
    st.top = 0;
    st.confirm = None;
}

/// Resize to the number of rows and repaint.
fn relayout() {
    let Some((h, size, changed, glides)) = with(|st| {
        let size = window_size(st);
        let changed = size != st.size;
        st.size = size;
        let (height, ms) = (st.content_height() as f32, st.glide_ms());
        let glides = st.joined.as_mut().is_some_and(|j| {
            let new = !j.height.goes_to(height);
            if new {
                j.height.set(height, ms);
            }
            new
        });
        (st.hwnd, size, changed, glides)
    }) else {
        return;
    };
    if glides {
        uncut();
        follow();
    }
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
}

fn ensure_visible(st: &mut State) {
    let rows = visible_rows(st).max(1);
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + rows {
        st.top = st.sel + 1 - rows;
    }
}

fn move_sel(delta: i32) {
    with(|st| {
        let n = st.items.len() as i32;
        if n == 0 {
            return;
        }
        let cur = st.sel as i32;
        let next = if delta.abs() == 1 {
            (cur + delta).rem_euclid(n)
        } else {
            (cur + delta).clamp(0, n - 1)
        };
        st.sel = next as usize;
        st.confirm = None;
        ensure_visible(st);
    });
    relayout();
}

fn edit(f: impl FnOnce(&mut State)) {
    with(|st| {
        f(st);
        st.caret = st.caret.min(st.text.len());
        st.caret_on = true;
        refresh(st);
    });
    relayout();
}

fn insert(st: &mut State, s: &str) {
    if st.all_selected {
        st.text.clear();
        st.caret = 0;
        st.all_selected = false;
    }
    // (All of it is compared with each entry. No command is longer.)
    const MOST: usize = 8191;
    let room = MOST.saturating_sub(st.text.len());
    for c in s.chars().filter(|c| !c.is_control()).take(room) {
        st.text.insert(st.caret, c);
        st.caret += 1;
    }
}

fn word_left(text: &[char], mut i: usize) -> usize {
    while i > 0 && text[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !text[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

fn word_right(text: &[char], mut i: usize) -> usize {
    while i < text.len() && !text[i].is_whitespace() {
        i += 1;
    }
    while i < text.len() && text[i].is_whitespace() {
        i += 1;
    }
    i
}

fn cycle_ws(back: bool) {
    with(|st| {
        let n = st.ctx.workspaces.max(1) as i32;
        // None → 1 … n → New → None
        let order: Vec<Option<WsChoice>> = std::iter::once(None)
            .chain((1..=n).map(|i| Some(WsChoice::Index(i))))
            .chain(std::iter::once(Some(WsChoice::New)))
            .collect();
        let pos = order.iter().position(|x| *x == st.ws).unwrap_or(0) as i32;
        let len = order.len() as i32;
        st.ws = order[(pos + if back { -1 } else { 1 }).rem_euclid(len) as usize];
    });
    relayout();
}

unsafe fn set_clipboard(h: HWND, text: &str) {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let w = win32::wide(text);
    if OpenClipboard(Some(h)).is_err() {
        return;
    }
    let _ = EmptyClipboard();
    if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
        let p = GlobalLock(g);
        let given = !p.is_null() && {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p as *mut u16, w.len());
            let _ = GlobalUnlock(g);
            SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0))).is_ok()
        };
        // The clipboard owns the memory only once it took it.
        if !given {
            let _ = windows::Win32::Foundation::GlobalFree(Some(g));
        }
    }
    let _ = CloseClipboard();
}

unsafe fn get_clipboard(h: HWND) -> Option<String> {
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    OpenClipboard(Some(h)).ok()?;
    let out = GetClipboardData(CF_UNICODETEXT).ok().and_then(|d| {
        let g = HGLOBAL(d.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        // Within the block, whether or not the text ends with a NUL.
        let max = (GlobalSize(g) / 2).min(1 << 20);
        let mut n = 0;
        while n < max && *p.add(n) != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
        let _ = GlobalUnlock(g);
        Some(s)
    });
    let _ = CloseClipboard();
    out
}

/// What Ctrl+C copies for an entry.
fn copy_text(it: &Item) -> String {
    match &it.act {
        Do::Copy(s) | Do::Open(s) | Do::Shell(s) => s.clone(),
        Do::App { target: Some(t), .. } => t.clone(),
        _ => it.title.clone(),
    }
}

/// The application a row can pin to the dock.
fn pin_id(it: &Item) -> Option<&str> {
    match &it.act {
        Do::App { id, .. } => Some(id),
        _ => None,
    }
}

/// Pin row `index`'s application to the dock, or unpin it.
fn toggle_star(index: usize) {
    let pinnable = with(|st| (st.items.get(index).and_then(pin_id).map(str::to_string), st.ctx.work));
    if let Some((Some(id), work)) = pinnable {
        if !crate::ui::dock::toggle_pin(&id) {
            crate::ui::notify::show(&[tr().dock_full.into()], crate::ui::notify::Kind::Info, work, 3);
        }
        relayout();
    }
}

/// Is client x on the dock star of a row?
fn on_star(x: i32) -> bool {
    with(|st| {
        let s = st.ctx.dpi as f32 / 96.0;
        x as f32 >= st.size.0 as f32 - (PAD + 10.0 + STAR_W) * s
    })
    .unwrap_or(false)
}

fn key_down(vk: u16) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

/// Carry out the selected entry.
fn execute(ctrl: bool, shift: bool, alt: bool) {
    enum Next {
        Nothing,
        Redraw,
        Complete(String),
        Copy(HWND, String),
        Launch(Launch),
    }
    let next = with(|st| {
        let Some(it) = st.items.get(st.sel).cloned() else {
            return Next::Nothing;
        };
        if let Do::Complete(t) = &it.act {
            return Next::Complete(t.clone());
        }
        if it.confirm && st.confirm.as_deref() != Some(it.key.as_str()) {
            st.confirm = Some(it.key.clone());
            return Next::Redraw;
        }
        // Only applications are remembered, not commands.
        if matches!(it.act, Do::App { .. }) {
            st.history.record(&it.key, now_secs());
            let _ = crate::conf::write_atomic(&history_path(), st.history.serialize());
        }
        if let Do::Copy(s) = &it.act {
            return Next::Copy(st.hwnd, s.clone());
        }
        let ws = if shift { Some(WsChoice::New) } else { st.ws };
        Next::Launch(Launch {
            act: it.act,
            admin: ctrl,
            ws,
            reveal: alt,
        })
    });
    match next {
        None | Some(Next::Nothing) => {}
        Some(Next::Redraw) => relayout(),
        Some(Next::Complete(t)) => edit(|st| {
            st.text = t.chars().collect();
            st.caret = st.text.len();
            st.all_selected = false;
        }),
        Some(Next::Copy(h, s)) => {
            unsafe { set_clipboard(h, &s) };
            hide();
        }
        Some(Next::Launch(l)) => {
            // A window to switch to is activated first and the launcher hidden after (by the
            // app): hiding the active launcher activates the previous window, after (and over)
            // the chosen one.
            let later = matches!(l.act, Do::Window(_));
            OUT.with(|o| o.borrow_mut().push_back(l));
            if !later {
                hide();
            }
            unsafe {
                let _ = PostThreadMessageW(
                    windows::Win32::System::Threading::GetCurrentThreadId(),
                    WM_APP,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

fn on_key(vk: u32) -> bool {
    let (ctrl, shift, alt) = (key_down(VK_CONTROL.0), key_down(VK_SHIFT.0), key_down(VK_MENU.0));
    const VK_A: u32 = 0x41;
    const VK_C: u32 = 0x43;
    const VK_D: u32 = 0x44;
    const VK_V: u32 = 0x56;
    const VK_BACK: u32 = 0x08;
    const VK_TAB: u32 = 0x09;
    const VK_RETURN: u32 = 0x0D;
    const VK_ESCAPE: u32 = 0x1B;
    const VK_PRIOR: u32 = 0x21;
    const VK_NEXT: u32 = 0x22;
    const VK_END: u32 = 0x23;
    const VK_HOME: u32 = 0x24;
    const VK_LEFT: u32 = 0x25;
    const VK_UP: u32 = 0x26;
    const VK_RIGHT: u32 = 0x27;
    const VK_DOWN: u32 = 0x28;
    const VK_DELETE: u32 = 0x2E;
    const VK_F4: u32 = 0x73;
    let (page, down) = with(|st| (visible_rows(st).max(1) as i32, st.down())).unwrap_or((1, 1));
    match vk {
        VK_ESCAPE => hide(),
        VK_F4 if alt => hide(),
        VK_RETURN => execute(ctrl, shift, alt),
        VK_UP => move_sel(-down),
        VK_DOWN => move_sel(down),
        VK_PRIOR => move_sel(-page * down),
        VK_NEXT => move_sel(page * down),
        VK_TAB => cycle_ws(shift),
        VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
            with(|st| {
                let len = st.text.len();
                st.caret = match vk {
                    VK_HOME => 0,
                    VK_END => len,
                    VK_LEFT if st.all_selected => 0,
                    VK_RIGHT if st.all_selected => len,
                    VK_LEFT if ctrl => word_left(&st.text, st.caret),
                    VK_RIGHT if ctrl => word_right(&st.text, st.caret),
                    VK_LEFT => st.caret.saturating_sub(1),
                    _ => (st.caret + 1).min(len),
                };
                st.all_selected = false;
                st.caret_on = true;
            });
            relayout();
        }
        VK_BACK => edit(|st| {
            if st.all_selected {
                st.text.clear();
                st.all_selected = false;
            } else if ctrl {
                let to = word_left(&st.text, st.caret);
                st.text.drain(to..st.caret);
                st.caret = to;
            } else if st.caret > 0 {
                st.caret -= 1;
                st.text.remove(st.caret);
            }
        }),
        VK_DELETE => edit(|st| {
            if st.all_selected {
                st.text.clear();
                st.all_selected = false;
            } else if st.caret < st.text.len() {
                st.text.remove(st.caret);
            }
        }),
        VK_D if ctrl => toggle_star(with(|st| st.sel).unwrap_or(0)),
        VK_A if ctrl => {
            with(|st| st.all_selected = !st.text.is_empty());
            relayout();
        }
        VK_V if ctrl => {
            let h = with(|st| st.hwnd);
            if let Some(t) = h.and_then(|h| unsafe { get_clipboard(h) }) {
                let line = t.lines().next().unwrap_or("").to_string();
                edit(|st| insert(st, &line));
            }
        }
        VK_C if ctrl => {
            if let Some((h, t)) = with(|st| {
                let t = if st.all_selected {
                    st.text.iter().collect()
                } else {
                    st.items.get(st.sel).map(copy_text).unwrap_or_default()
                };
                (st.hwnd, t)
            }) {
                if !t.is_empty() {
                    unsafe { set_clipboard(h, &t) };
                }
            }
        }
        _ => return false,
    }
    true
}

fn row_at(y: i32) -> Option<usize> {
    with(|st| {
        let i = st.parts().row_at(y as f32, visible_rows(st))?;
        Some(st.top + i)
    })
    .flatten()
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
        // Fading out, it takes no click.
        WM_NCHITTEST if !is_open() => LRESULT(HTTRANSPARENT as isize),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if on_key(wp.0 as u32) {
                LRESULT(0)
            } else {
                DefWindowProcW(h, msg, wp, lp)
            }
        }
        WM_CHAR => {
            let unit = wp.0 as u16;
            if (0xD800..0xDC00).contains(&unit) {
                HIGH_SURROGATE.set(Some(unit));
                return LRESULT(0);
            }
            let units = HIGH_SURROGATE.take().into_iter().chain([unit]);
            let s: String = char::decode_utf16(units)
                .filter_map(Result::ok)
                .filter(|c| !c.is_control())
                .collect();
            if !s.is_empty() {
                edit(|st| insert(st, &s));
            }
            LRESULT(0)
        }
        // Alt+key would beep.
        WM_SYSCHAR => LRESULT(0),
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Not from inside this message (the state may be borrowed): a moment later.
                let _ = PostMessageW(Some(h), WM_LAUNCHER_HIDE, WPARAM(0), LPARAM(0));
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_LAUNCHER_HIDE => {
            if GetForegroundWindow() != h {
                hide();
            }
            LRESULT(0)
        }
        WM_LAUNCHER_FILES => {
            // (Not under the eyes of someone who already goes through the results.)
            let again = with(|st| {
                let again = st.shown && !st.text.is_empty() && st.sel == 0 && st.confirm.is_none();
                if again {
                    refresh(st);
                }
                again
            });
            if again == Some(true) {
                relayout();
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            hide();
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_CARET => {
                    with(|st| st.caret_on = !st.caret_on);
                    let _ = InvalidateRect(Some(h), None, false);
                }
                TIMER_FADE => {
                    if let Some(fade) = with(|st| st.fade) {
                        fade.tick(h, TIMER_FADE);
                    }
                }
                TIMER_ANIM if with(|st| st.joined.is_some()) == Some(true) => step(),
                TIMER_ANIM => {
                    let step = with(|st| {
                        let t = (st.opened.elapsed().as_secs_f32() * 1000.0 / ANIM_MS).min(1.0);
                        let ease = 1.0 - (1.0 - t).powi(3);
                        let dy = ((1.0 - ease) * 10.0 * st.ctx.dpi as f32 / 96.0).round() as i32;
                        (st.pos, dy, t >= 1.0)
                    });
                    if let Some(((x, y), dy, done)) = step {
                        let _ = SetWindowPos(h, None, x, y + dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                        if done {
                            let _ = KillTimer(Some(h), TIMER_ANIM);
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
            let row = row_at(y);
            let changed = with(|st| {
                // Ignore the "move" Windows reports when the window appears under the cursor.
                let moved = st.last_mouse != (i32::MIN, i32::MIN) && st.last_mouse != (x, y);
                st.last_mouse = (x, y);
                if moved && st.hover != row {
                    st.hover = row;
                    true
                } else {
                    false
                }
            });
            if changed == Some(true) {
                let _ = InvalidateRect(Some(h), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
            let pinnable = |r: usize| with(|st| st.items.get(r).is_some_and(|it| pin_id(it).is_some())) == Some(true);
            if let Some(r) = row_at(y).filter(|&r| on_star(x) && pinnable(r)) {
                toggle_star(r);
            } else if let Some(r) = row_at(y) {
                with(|st| st.sel = r);
                execute(key_down(VK_CONTROL.0), key_down(VK_SHIFT.0), key_down(VK_MENU.0));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
            let notches = -f32::from(delta) / WHEEL_DELTA as f32;
            let by = with(|st| crate::sys::power::whole_steps(&mut st.wheel, notches) * st.down());
            if let Some(by) = by.filter(|by| *by != 0) {
                move_sel(by);
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────────

fn make_gfx(dw: &IDWriteFactory, font: &str, scale: f32) -> Option<Gfx> {
    let format = |family: &str, weight: DWRITE_FONT_WEIGHT, size: f32, ellipsis: bool| {
        gfx::text_format(dw, family, weight, size * scale, ellipsis)
    };
    Some(Gfx {
        input: format(font, DWRITE_FONT_WEIGHT_NORMAL, 20.0, false)?,
        title: format(font, DWRITE_FONT_WEIGHT_NORMAL, 15.0, true)?,
        sub: format(font, DWRITE_FONT_WEIGHT_NORMAL, 12.0, true)?,
        small: format(font, DWRITE_FONT_WEIGHT_NORMAL, 12.0, false)?,
        chip: format(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 11.5, false)?,
        glyph: format(gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 16.0, false)?,
        glyph_big: format(gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 18.0, false)?,
    })
}

/// Picture `src` (`load` gives it), or nothing if it has none; None while it loads.
fn icon_bitmap(
    st: &mut State,
    rt: &ID2D1RenderTarget,
    src: &str,
    px: u32,
    load: fn(&str, u32) -> Option<Option<apps::Icon>>,
) -> Option<Option<ID2D1Bitmap>> {
    if let Some(b) = st.bitmaps.get(src) {
        return Some(b.clone());
    }
    let bmp = load(src, px)?.and_then(|ic| gfx::bitmap(rt, ic.size, &ic.bgra));
    if bmp.is_some() {
        st.bitmaps.insert(src.to_string(), bmp.clone());
    }
    Some(bmp)
}

fn paint() {
    with(|st| {
        if !st.shown {
            return;
        }
        let scale = st.ctx.dpi as f32 / 96.0;
        let surface = Surface::ensure(&mut st.gfx, scale, &st.ctx.bar.font, make_gfx);
        let look = match st.joined {
            // (Its ground is the one it shares with the dock.)
            Some(_) => Look::default(),
            None => Look::new(&st.ctx.bar, st.ctx.cfg.glass, false),
        };
        let Some((rt, fresh)) = surface.and_then(|g| g.target(st.hwnd, st.size, look)) else {
            return;
        };
        pose(st.joined.as_ref(), st.gfx.as_ref());
        let _ = pane::commit();
        if fresh {
            // Bitmaps belonged to the previous target.
            st.bitmaps.clear();
        }
        let Some(mut g) = st.gfx.take() else { return };
        if !g.show(unsafe { draw(st, &rt, &g) }) {
            // Device lost (sleep, driver update): recreated and drawn again right away.
            let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
        }
        st.gfx = Some(g);
    });
}

/// What every part of the launcher draws with.
struct Frame<'a> {
    canvas: Canvas<'a>,
    gfx: &'a Gfx,
    colors: &'a BarConfig,
    /// Screen scaling (1.0 at 96 DPI).
    scale: f32,
    width: f32,
    /// Side padding, scaled.
    pad: f32,
}

/// Returns false when the device was lost (the target is recreated).
unsafe fn draw(st: &mut State, rt: &ID2D1RenderTarget, g: &Surface<Gfx>) -> bool {
    let colors = st.ctx.bar.clone();
    let frame = Frame {
        canvas: Canvas::new(rt.clone(), &g.dw),
        gfx: g,
        colors: &colors,
        scale: g.scale,
        width: st.size.0 as f32,
        pad: PAD * g.scale,
    };
    rt.BeginDraw();
    rt.Clear(Some(&gfx::color(0, 0.0)));
    if st.joined.is_none() {
        let background = gfx::rect(0.0, 0.0, frame.width, st.size.1 as f32);
        frame
            .canvas
            .fill(background, 0.0, colors.background, st.ctx.cfg.glass.opacity);
    }

    let text: String = st.text.iter().collect();
    let parts = st.parts();
    draw_input(st, &frame, rt, &text, parts.input);
    let rows = visible_rows(st);
    draw_results(st, &frame, rt, rows, parts);
    draw_footer(st, &frame, parts, rows, &text);
    rt.EndDraw(None, None).is_ok()
}

/// The search box: icon, typed text with its caret and selection, mode and target chips.
unsafe fn draw_input(st: &State, frame: &Frame, rt: &ID2D1RenderTarget, text: &str, y: f32) {
    let (p, g, c, s) = (&frame.canvas, frame.gfx, frame.colors, frame.scale);
    let pad = frame.pad;
    let cy = y + INPUT_H * s / 2.0;
    let icon_color = if text.is_empty() { c.dim } else { c.accent };
    let search_glyph = items::glyph::SEARCH.to_string();
    p.text_centered(
        &search_glyph,
        &g.glyph_big,
        (pad + 6.0 * s, cy),
        40.0 * s,
        icon_color,
        1.0,
    );
    let text_x = pad + 40.0 * s;

    // Chips on the right: mode, launch target.
    let mut chips: Vec<String> = Vec::new();
    if let Some(mode) = items::mode_label(text) {
        chips.push(mode.to_string());
    }
    match st.ws {
        Some(WsChoice::Index(i)) => chips.push((tr().to_workspace)(i as usize)),
        Some(WsChoice::New) => chips.push(tr().to_new_workspace.into()),
        None => {}
    }
    let mut right = frame.width - pad;
    for chip in chips.iter().rev() {
        let Some((layout, m)) = p.layout(chip, &g.chip, 300.0 * s) else {
            continue;
        };
        let (chip_w, chip_h) = (m.width + 18.0 * s, 24.0 * s);
        let r = gfx::rect(right - chip_w, cy - chip_h / 2.0, right, cy + chip_h / 2.0);
        p.fill(r, chip_h / 2.0, c.accent, 0.18);
        p.draw_text(
            &layout,
            (r.left + 9.0 * s, (cy - m.height / 2.0).round()),
            c.accent,
            1.0,
        );
        right -= chip_w + 8.0 * s;
    }

    let input_w = right - text_x - 8.0 * s;
    let caret_at = |x: f32| gfx::rect(x, cy - 12.0 * s, x + 2.0 * s, cy + 12.0 * s);
    if text.is_empty() {
        p.text_centered(tr().search_placeholder, &g.input, (text_x, cy), input_w, c.dim, 0.9);
        if st.caret_on {
            p.fill(caret_at(text_x), 1.0 * s, c.accent, 1.0);
        }
        return;
    }
    let Some((layout, m)) = p.layout(text, &g.input, 10_000.0) else {
        return;
    };
    // Caret position in the laid-out text (DirectWrite counts UTF-16 units).
    let caret_utf16: u32 = st.text[..st.caret].iter().map(|ch| ch.len_utf16() as u32).sum();
    let (mut caret_x, mut _caret_y) = (0.0f32, 0.0f32);
    let mut hit = DWRITE_HIT_TEST_METRICS::default();
    let _ = layout.HitTestTextPosition(caret_utf16, false, &mut caret_x, &mut _caret_y, &mut hit);
    // Scroll the text to keep the caret in view.
    let shift = (caret_x - input_w + 4.0 * s).max(0.0);
    let top = (cy - m.height / 2.0).round();
    rt.PushAxisAlignedClip(
        &gfx::rect(text_x - 2.0, y, text_x + input_w, y + INPUT_H * s),
        Default::default(),
    );
    if st.all_selected {
        let selection = gfx::rect(text_x - shift, top, text_x - shift + m.width, top + m.height);
        p.fill(selection, 3.0 * s, c.accent, 0.30);
    }
    p.draw_text(&layout, (text_x - shift, top), c.text, 1.0);
    if st.caret_on && !st.all_selected {
        p.fill(caret_at(text_x - shift + caret_x), 1.0 * s, c.accent, 1.0);
    }
    rt.PopAxisAlignedClip();
}

/// The visible result rows, parted from the field by a line.
unsafe fn draw_results(st: &mut State, frame: &Frame, rt: &ID2D1RenderTarget, rows: usize, parts: Parts) {
    if rows == 0 {
        return;
    }
    let line = if st.flipped() {
        parts.input - 1.0
    } else {
        parts.input + INPUT_H * frame.scale
    };
    let separator = gfx::rect(0.0, line, frame.width, line + 1.0);
    frame.canvas.fill(separator, 0.0, frame.colors.text, 0.08);
    for i in 0..rows {
        let Some(item) = st.items.get(st.top + i).cloned() else {
            break;
        };
        draw_row(st, frame, rt, st.top + i, &item, parts.first + i as f32 * parts.step);
    }
}

/// One result: highlight, icon, badge or Enter hint, title (matched letters in bold) and
/// subtitle.
unsafe fn draw_row(st: &mut State, frame: &Frame, rt: &ID2D1RenderTarget, index: usize, item: &Item, y: f32) {
    let (p, g, c, s) = (&frame.canvas, frame.gfx, frame.colors, frame.scale);
    let pad = frame.pad;
    let row_h = ROW_H * s;
    let row = gfx::rect(pad / 2.0, y, frame.width - pad / 2.0, y + row_h);
    let selected = index == st.sel;
    if selected {
        p.fill(row, 8.0 * s, c.text, 0.09);
        // Accent bar on the left.
        let bar_h = row_h * 0.42;
        let bar = gfx::rect(
            row.left + 2.0 * s,
            y + (row_h - bar_h) / 2.0,
            row.left + 5.0 * s,
            y + (row_h + bar_h) / 2.0,
        );
        p.fill(bar, 1.5 * s, c.accent, 1.0);
    } else if st.hover == Some(index) {
        p.fill(row, 8.0 * s, c.text, 0.045);
    }

    // Icon, on whole pixels: the bitmap is exactly this size, drawn 1:1 (no resampling blur).
    let icon_x = (pad + 10.0 * s).round();
    let icon_size = (ICON * s).round();
    let icon_y = (y + (row_h - icon_size) / 2.0).round();
    let icon_rect = gfx::rect(icon_x, icon_y, icon_x + icon_size, icon_y + icon_size);
    let bitmap = match &item.icon {
        IconSrc::Shell(src) | IconSrc::File(src) => icon_bitmap(st, rt, src, icon_size as u32, |src, px| {
            apps::icon_soon(src, px, redraw)
        }),
        IconSrc::Thumb(src) => icon_bitmap(st, rt, src, icon_size as u32, |src, px| Some(apps::thumbnail(src, px))),
        IconSrc::Glyph(_) => Some(None),
    };
    if let Some(Some(bitmap)) = bitmap {
        rt.DrawBitmap(
            &bitmap,
            Some(&icon_rect),
            p.opacity(),
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            None,
        );
    } else if bitmap.is_some() {
        // (Not while it loads: it would show for an instant.)
        let glyph = match &item.icon {
            IconSrc::Glyph(ch) => *ch,
            IconSrc::Shell(_) if matches!(item.act, Do::Window(_)) => items::glyph::WINDOW,
            IconSrc::Shell(_) => items::glyph::APP,
            IconSrc::Thumb(_) => items::glyph::PHOTO,
            IconSrc::File(_) => items::glyph::DOC,
        };
        p.fill(icon_rect, 8.0 * s, c.accent, 0.16);
        if let Some((layout, m)) = p.layout(&glyph.to_string(), &g.glyph, ICON * s) {
            let at = (
                (icon_rect.left + (ICON * s - m.width) / 2.0).round(),
                (icon_rect.top + (ICON * s - m.height) / 2.0).round(),
            );
            p.draw_text(&layout, at, c.accent, 1.0);
        }
    }

    // Badge on the right (the window's workspace...), or the Enter hint on the selected row.
    let text_x = icon_x + ICON * s + 12.0 * s;
    let mut text_right = frame.width - pad - 10.0 * s;
    // Dock star: filled when pinned, outlined on the row under the mouse or selected.
    if let Some(id) = pin_id(item) {
        let pinned = crate::ui::dock::is_pinned(id);
        if pinned || selected || st.hover == Some(index) {
            let (glyph, color) = if pinned {
                (items::glyph::STAR_FILL, c.accent)
            } else {
                (items::glyph::STAR, c.dim)
            };
            if let Some((layout, m)) = p.layout(&glyph.to_string(), &g.glyph, STAR_W * s) {
                let at = (
                    (text_right - (STAR_W * s + m.width) / 2.0).round(),
                    (y + (row_h - m.height) / 2.0).round(),
                );
                p.draw_text(&layout, at, color, 1.0);
            }
        }
        text_right -= STAR_W * s;
    }
    if !item.badge.is_empty() {
        if let Some((layout, m)) = p.layout(&item.badge, &g.small, 260.0 * s) {
            let (badge_w, badge_h) = (m.width + 16.0 * s, 22.0 * s);
            let badge = gfx::rect(
                text_right - badge_w,
                y + (row_h - badge_h) / 2.0,
                text_right,
                y + (row_h + badge_h) / 2.0,
            );
            p.fill(badge, badge_h / 2.0, c.text, 0.07);
            let at = (badge.left + 8.0 * s, (y + (row_h - m.height) / 2.0).round());
            p.draw_text(&layout, at, c.dim, 1.0);
            text_right = badge.left - 10.0 * s;
        }
    } else if selected {
        // Segoe Fluent "return key".
        let at = (text_right - 16.0 * s, y + row_h / 2.0);
        let width = p.text_centered("\u{E751}", &g.glyph, at, 30.0 * s, c.dim, 1.0);
        text_right -= width + 20.0 * s;
    }

    let available = (text_right - text_x).max(10.0);
    if let Some((layout, _)) = p.layout(&item.title, &g.title, available) {
        highlight_matches(p, &layout, item, c.accent);
        p.draw_text(&layout, (text_x, y + 7.0 * s), c.text, 1.0);
    }
    let confirming = !item.key.is_empty() && st.confirm.as_deref() == Some(item.key.as_str());
    let (subtitle, subtitle_color) = if confirming {
        (tr().press_enter_to_confirm.to_string(), c.warning)
    } else {
        (item.subtitle.clone(), c.dim)
    };
    if let Some((layout, _)) = p.layout(&subtitle, &g.sub, available) {
        p.draw_text(&layout, (text_x, y + 28.0 * s), subtitle_color, 1.0);
    }
}

/// The letters of `item`'s title the search matched, in bold and the accent colour.
unsafe fn highlight_matches(p: &Canvas, layout: &IDWriteTextLayout, item: &Item, accent: u32) {
    if item.positions.is_empty() {
        return;
    }
    let accent = p.brush(accent, 1.0);
    // DirectWrite ranges count UTF-16 units: (start, length) of each character.
    let mut utf16_ranges = Vec::with_capacity(item.title.len());
    let mut offset = 0u32;
    for ch in item.title.chars() {
        utf16_ranges.push((offset, ch.len_utf16() as u32));
        offset += ch.len_utf16() as u32;
    }
    for &position in &item.positions {
        let Some(&(start, length)) = utf16_ranges.get(position) else {
            continue;
        };
        let range = DWRITE_TEXT_RANGE {
            startPosition: start,
            length,
        };
        let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
        if let Some(brush) = &accent {
            let _ = layout.SetDrawingEffect(brush, range);
        }
    }
}

/// Footer: how to list the modes (nothing typed) or the keys for the selected result, and the number of
/// results.
fn draw_footer(st: &State, frame: &Frame, parts: Parts, rows: usize, text: &str) {
    let (p, g, c, s) = (&frame.canvas, frame.gfx, frame.colors, frame.scale);
    let y = parts.footer;
    let line = if st.flipped() { y + FOOTER_H * s - 1.0 } else { y };
    p.fill(gfx::rect(0.0, line, frame.width, line + 1.0), 0.0, c.text, 0.08);
    let cy = y + FOOTER_H * s / 2.0;
    let t = tr();
    let hints = match st.items.get(st.sel) {
        _ if text.is_empty() => vec![("?", t.all_modes)],
        Some(item) => items::key_hints(&item.act),
        None => Vec::new(),
    };
    let mut x = frame.pad + 4.0 * s;
    for (key, label) in hints {
        x += p.text_centered(key, &g.chip, (x, cy), 200.0 * s, c.text, 0.85) + 5.0 * s;
        x += p.text_centered(label, &g.small, (x, cy), 200.0 * s, c.dim, 1.0) + 16.0 * s;
    }
    if !text.is_empty() && st.items.len() > rows {
        let count = (t.results)(st.items.len());
        if let Some((layout, m)) = p.layout(&count, &g.small, 200.0 * s) {
            let at = (
                frame.width - frame.pad - m.width - 4.0 * s,
                (cy - m.height / 2.0).round(),
            );
            p.draw_text(&layout, at, c.dim, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_rows_go_up_from_a_field_at_the_bottom() {
        for (rows, s) in [(1, 1.0), (3, 1.0), (8, 1.0), (8, 1.25), (5, 2.0)] {
            let h = height(rows, s) as f32;
            let down = Parts::new(0.0, h, false, s);
            // In a window higher than it: it is at its bottom.
            let up = Parts::new(100.0, h, true, s);
            let (row, pad) = (ROW_H * s, LIST_PAD * s);
            // (A height is a whole number of pixels.)
            let near = |a: f32, b: f32| assert!((a - b).abs() < 2.0, "{rows} rows at {s}: {a} {b}");
            assert_eq!((down.input, up.input), (0.0, 100.0 + h - INPUT_H * s));
            assert_eq!(down.first, INPUT_H * s + 1.0 + pad);
            assert_eq!(up.first + row + pad + 1.0, up.input);
            // The last row is by the footer, at the other end from the field.
            near(down.footer, down.first + rows as f32 * row + pad);
            near(up.footer + FOOTER_H * s, up.first - (rows - 1) as f32 * row - pad);
            assert_eq!((down.footer + FOOTER_H * s, up.footer), (h, 100.0));
            for parts in [down, up] {
                for i in 0..rows {
                    let top = parts.first + i as f32 * parts.step;
                    assert_eq!(parts.row_at(top + 0.5, rows), Some(i));
                    assert_eq!(parts.row_at(top + row - 0.5, rows), Some(i));
                }
                // Neither on the field nor on the footer.
                assert_eq!(parts.row_at(parts.input + 5.0, rows), None);
                assert_eq!(parts.row_at(parts.footer + 5.0, rows), None);
            }
        }
    }
}
