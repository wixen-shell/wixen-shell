//! The wallpapers' gallery: the pictures already shown, the one on the desktop and those to come, in a
//! strip laid on the wallpaper itself, without a frame. An icon in the bottom right corner of the
//! desktop opens it when the mouse stays there, and it folds once the mouse has left; the `wallpaper
//! gallery` dispatcher opens it above the windows, with the keyboard.
//!
//! One window on the main monitor. Folded, it is right above the desktop and below every other, cut to
//! its icon: the rest of the desktop stays free for the mouse. Open, it is above them all, the floating
//! ones too. Main thread only, but for the pictures, read on a thread of their own.
// shortcut: on the main monitor only; one window per monitor, as the shelf, if it is asked for.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BRUSH_PROPERTIES,
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, CreateRectRgn, EndPaint, InvalidateRect, SetWindowRgn, PAINTSTRUCT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::{Matrix3x2, Vector2};
use wixen_core::actions::WallpaperCmd;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::i18n::tr;
use crate::sys::wallpaper::{self, Album, Picture};
use crate::sys::win::{self, Win};
use crate::sys::win32;
use crate::ui::gfx::{self, glyph, Canvas, Surface};
use crate::ui::launcher::items::glyph as more;
use crate::ui::{dock, fade, launcher, pane, scene, shelf};

const CLASS: PCWSTR = w!("WixenGallery");
const TIMER_FRAME: usize = 1;
const TIMER_OPEN: usize = 2;
const TIMER_FOLD: usize = 3;
const WM_MOUSELEAVE: u32 = 0x02A3;
/// A picture was read.
const WM_READ: u32 = WM_APP + 1;
/// It lost the keyboard.
const WM_LEFT: u32 = WM_APP + 2;
/// The pictures there are changed.
const WM_ALBUM: u32 = WM_APP + 3;

/// How long the mouse stays on the icon before the strip opens, and away before it folds (ms).
const OPEN_DELAY: u32 = 150;
const FOLD_DELAY: u32 = 600;
/// How long it takes to open or fold, and a picture to appear once read (seconds).
const OPEN_TIME: f32 = 0.25;
const APPEAR_TIME: f32 = 0.2;

// (Sizes in DIPs, from top to bottom.)
/// Where the wallpaper darkens little by little, above the strip.
const SHADE: f32 = 90.0;
const FILTERS_H: f32 = 34.0;
/// Height of the pictures, and how much larger the one in the middle is.
const TILE_H: f32 = 112.0;
const BIG: f32 = 1.35;
const TITLE_H: f32 = 50.0;
const MARGIN: f32 = 10.0;
const GAP: f32 = 14.0;
const RADIUS: f32 = 10.0;
/// Side of the buttons over a picture, and of the place of the folded gallery's icon.
const BUTTON: f32 = 28.0;
const ICON: f32 = 44.0;
/// Pictures kept in memory on each side of the middle one while folded.
const KEPT: usize = 8;

const WHITE: u32 = 0xFF_FFFF;
const ALL: usize = 0;
const FAVORITES: usize = 1;

struct Formats {
    title: IDWriteTextFormat,
    text: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    icon: IDWriteTextFormat,
}

struct Tile {
    /// None: the one being downloaded.
    picture: Option<Picture>,
    /// Not shown yet.
    ahead: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Icon,
    Filter(usize),
    Tile(usize),
    /// Its buttons: a favorite or not; never shown again, or back.
    Star(usize),
    Ban(usize),
}

struct Gallery {
    hwnd: HWND,
    gfx: Option<Surface<Formats>>,
    /// Its place on the screen, down to the bottom, and in it that of its contents, beside the dock.
    rect: Rect,
    room: Rect,
    /// The place of its icon while folded, in the window.
    icon: Rect,
    /// Width of a picture for its height: the screen's.
    aspect: f32,
    scale: f32,
    bar: BarConfig,
    album: Arc<Album>,
    /// Index of what it shows among [`crate::i18n::Tr::wallpaper_filters`].
    filter: usize,
    tiles: Vec<Tile>,
    /// The tile that goes to the middle, and what is there now on the way.
    goal: usize,
    at: f32,
    /// By id, and when they came; None: being read, or not a picture.
    pictures: HashMap<String, Option<(ID2D1Bitmap, Instant)>>,
    /// Where the filters were last drawn.
    filters: [D2D_RECT_F; 3],
    /// The mouse, in the window.
    mouse: Option<(i32, i32)>,
    wheel: i32,
    open: bool,
    /// From 0, folded, to 1.
    shown: f32,
    /// Open with the keyboard, which `before` had.
    over: bool,
    before: HWND,
    /// Windows are under the strip.
    covers: bool,
    /// The last step of what moves (None: nothing does).
    stepped: Option<Instant>,
}

thread_local! {
    static ST: RefCell<Option<Gallery>> = const { RefCell::new(None) };
}

/// Its window, once there is one; the same while it is part of the desktop.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static BELOW: AtomicIsize = AtomicIsize::new(0);

/// Run `f` on the gallery unless there is none, or it is already borrowed (re-entrant messages).
fn with<R>(f: impl FnOnce(&mut Gallery) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// The window, while it is part of the desktop: what the desktop looks like.
pub fn window() -> Option<Win> {
    Some(BELOW.load(Ordering::Relaxed)).filter(|h| *h != 0).map(Win)
}

// ── The pictures, read on a thread ───────────────────────────────────────────────────────────

#[derive(Default)]
struct Reading {
    /// Id and file of those to read, the next one last.
    wanted: Vec<(String, String)>,
    read: Vec<(String, launcher::Preview)>,
    running: bool,
}

static READING: Mutex<Reading> = Mutex::new(Reading {
    wanted: Vec::new(),
    read: Vec::new(),
    running: false,
});

fn reading() -> MutexGuard<'static, Reading> {
    READING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Read `pictures`, at most `size` pixels wide and high, the last one first: window `h` gets `WM_READ`.
fn read(h: HWND, pictures: Vec<(String, String)>, size: u32) {
    let mut r = reading();
    r.wanted.extend(pictures);
    if r.wanted.is_empty() || std::mem::replace(&mut r.running, true) {
        return;
    }
    let h = h.0 as isize;
    let work = move || {
        // SAFETY: COM is set up for this thread only, and released before it ends; a message to our
        // own window, which is dropped if it is gone.
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            loop {
                let mut r = reading();
                let Some((id, file)) = r.wanted.pop() else {
                    r.running = false;
                    break;
                };
                drop(r);
                if let Some(px) = launcher::preview(&file, size) {
                    reading().read.push((id, px));
                    let _ = PostMessageW(Some(HWND(h as _)), WM_READ, WPARAM(0), LPARAM(0));
                }
            }
            if init {
                CoUninitialize();
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("gallery".into()).spawn(work) {
        tracing::warn!("gallery: cannot read the pictures: {e}");
        r.running = false;
    }
}

// ── What it holds, and where ─────────────────────────────────────────────────────────────────

fn inside(r: D2D_RECT_F, (x, y): (i32, i32)) -> bool {
    (r.left..r.right).contains(&(x as f32)) && (r.top..r.bottom).contains(&(y as f32))
}

/// `t` (0 to 1) slower and slower.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// Middle of a picture `d` places from the middle of the strip, from there, and its size, the others
/// being `w` wide with `gap` between them: always that gap, also on the way.
fn spot(d: f32, w: f32, gap: f32) -> (f32, f32) {
    let more = BIG - 1.0;
    let size = 1.0 + more * (1.0 - d.abs()).max(0.0);
    (d * (w + gap) + d.clamp(-1.0, 1.0) * w * more / 2.0, size)
}

impl Gallery {
    fn new(hwnd: HWND) -> Gallery {
        Gallery {
            hwnd,
            gfx: None,
            rect: Rect::new(0, 0, 0, 0),
            room: Rect::new(0, 0, 0, 0),
            icon: Rect::new(0, 0, 0, 0),
            aspect: 1.0,
            scale: 1.0,
            bar: BarConfig::default(),
            album: Arc::default(),
            filter: ALL,
            tiles: Vec::new(),
            goal: 0,
            at: 0.0,
            pictures: HashMap::new(),
            filters: Default::default(),
            mouse: None,
            wheel: 0,
            open: false,
            shown: 0.0,
            over: false,
            before: HWND::default(),
            covers: false,
            stepped: None,
        }
    }

    /// The pictures of its filter.
    fn list(&self) -> Vec<Tile> {
        let a = &self.album;
        let tile = |ahead| {
            move |p: &Picture| Tile {
                picture: Some(p.clone()),
                ahead,
            }
        };
        let all = a.history.iter().map(tile(false)).chain(a.ahead.iter().map(tile(true)));
        match self.filter {
            ALL => {
                let next = a.fetching.then_some(Tile {
                    picture: None,
                    ahead: true,
                });
                all.chain(next).collect()
            }
            FAVORITES => all.filter(|t| t.picture.as_ref().is_some_and(|p| p.favorite)).collect(),
            _ => a.banned.iter().map(tile(false)).collect(),
        }
    }

    fn id(&self, i: usize) -> Option<&str> {
        Some(&self.tiles.get(i)?.picture.as_ref()?.id)
    }

    /// The one on the desktop.
    fn current(&self) -> Option<usize> {
        let id = &self.album.history.get(self.album.pos)?.id;
        (0..self.tiles.len()).find(|&i| self.id(i) == Some(id))
    }

    fn last(&self) -> usize {
        self.tiles.len().saturating_sub(1)
    }

    /// The pictures there are now: the one in the middle stays there, however many came or went before
    /// it, unless the one on the desktop changed.
    fn fill(&mut self, album: Arc<Album>) {
        let on_desktop = |a: &Album| a.history.get(a.pos).map(|p| p.id.clone());
        let new = on_desktop(&album) != on_desktop(&self.album);
        let middle = self.id(self.goal).map(str::to_string);
        self.album = album;
        self.tiles = self.list();
        if let Some(i) = middle.and_then(|id| (0..self.tiles.len()).find(|&i| self.id(i) == Some(&id))) {
            self.at += i as f32 - self.goal as f32;
            self.goal = i;
        }
        if new || !self.open {
            self.goal = self.current().unwrap_or(self.goal);
        }
        self.goal = self.goal.min(self.last());
        self.at = self.at.clamp(0.0, self.last() as f32);
    }

    fn show_filter(&mut self, filter: usize) {
        self.filter = filter;
        self.tiles = self.list();
        self.goal = self.current().unwrap_or(self.last());
        self.at = self.goal as f32;
    }

    fn go(&mut self, by: isize) {
        self.goal = self.goal.saturating_add_signed(by).min(self.last());
    }

    /// The bottom of the pictures' place, lower while it opens.
    fn bottom(&self) -> f32 {
        let slide = 24.0 * (1.0 - ease(self.shown));
        self.room.bottom() as f32 + (slide - MARGIN - TITLE_H) * self.scale
    }

    /// Where picture `i` is in the window.
    fn tile(&self, i: usize) -> D2D_RECT_F {
        let s = self.scale;
        let (h, w) = (TILE_H * s, TILE_H * s * self.aspect);
        let (x, size) = spot(i as f32 - self.at, w, GAP * s);
        let x = self.room.x as f32 + self.room.w as f32 / 2.0 + x;
        let y = self.bottom() - TILE_H * BIG * s / 2.0;
        let (w, h) = (w * size / 2.0, h * size / 2.0);
        gfx::rect(x - w, y - h, x + w, y + h)
    }

    /// The buttons over a picture there.
    fn buttons(&self, r: D2D_RECT_F) -> [D2D_RECT_F; 2] {
        let (side, edge) = (BUTTON * self.scale, 5.0 * self.scale);
        [2.0, 1.0].map(|n| {
            let left = r.right - edge - n * side;
            gfx::rect(left, r.top + edge, left + side, r.top + edge + side)
        })
    }

    /// Only its icon shows.
    fn folded(&self) -> bool {
        !self.open && self.shown == 0.0
    }

    /// What is under the mouse.
    fn hit(&self) -> Option<Hit> {
        let at = self.mouse?;
        if !self.open {
            return self.icon.contains(at.0, at.1).then_some(Hit::Icon);
        }
        if let Some(i) = self.filters.iter().position(|r| inside(*r, at)) {
            return Some(Hit::Filter(i));
        }
        let i = (0..self.tiles.len()).find(|&i| inside(self.tile(i), at))?;
        let p = self.tiles[i].picture.as_ref()?;
        let [star, ban] = self.buttons(self.tile(i));
        Some(match () {
            _ if inside(ban, at) => Hit::Ban(i),
            _ if inside(star, at) && !p.banned => Hit::Star(i),
            _ => Hit::Tile(i),
        })
    }

    /// Everything that moves, `dt` seconds later. False: nothing does any more.
    fn step(&mut self, dt: f32) -> bool {
        let (to, by) = (if self.open { 1.0 } else { 0.0 }, dt / OPEN_TIME);
        self.shown += (to - self.shown).clamp(-by, by);
        let goal = self.goal as f32;
        self.at = goal + (self.at - goal) * (-dt * 11.0).exp();
        if (self.at - goal).abs() < 0.002 {
            self.at = goal;
        }
        let appears = self.pictures.values().flatten().any(|(_, t)| t.elapsed() < APPEAR);
        // (The ring turns.)
        let waits = self.open && self.tiles.last().is_some_and(|t| t.picture.is_none());
        self.shown != to || self.at != goal || appears || waits
    }
}

/// Longer than it takes: the last image shows them as they stay.
const APPEAR: Duration = Duration::from_millis((APPEAR_TIME * 1000.0) as u64 + 50);

// ── The window ───────────────────────────────────────────────────────────────────────────────

fn create() -> Option<HWND> {
    win32::register_class(CLASS, Some(wndproc));
    // SAFETY: plain window creation; the class is registered.
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            w!("Wixen-Shell gallery"),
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

/// The pictures there are changed. From any thread.
pub fn refresh() {
    let h = WINDOW.load(Ordering::Relaxed);
    if h != 0 {
        // SAFETY: a message to our own window, which is dropped if it is gone.
        let _ = unsafe { PostMessageW(Some(HWND(h as _)), WM_ALBUM, WPARAM(0), LPARAM(0)) };
    }
}

/// On the main monitor: its rectangle, its work area and its DPI (None: nowhere), with the bar's
/// look. Called again whenever something may have changed.
pub fn update(on: Option<(Rect, Rect, u32)>, bar: &BarConfig) {
    let Some((screen, work, dpi)) = on.filter(|_| wallpaper::enabled()) else {
        return hide();
    };
    if ST.with(|s| s.try_borrow().is_ok_and(|g| g.is_none())) {
        let Some(h) = create() else { return };
        ST.with(|s| *s.borrow_mut() = Some(Gallery::new(h)));
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
    }
    let s = dpi as f32 / 96.0;
    let room = dock::room(work);
    let height = SHADE + FILTERS_H + TILE_H * BIG + TITLE_H + MARGIN;
    let top = (room.bottom() - (height * s) as i32).max(screen.y);
    let rect = Rect::new(screen.x, top, screen.w, screen.bottom() - top);
    let (side, edge) = ((ICON * s) as i32, (MARGIN * s) as i32);
    let corner = |r: Rect| Rect::new(r.right() - edge - side, r.bottom() - edge - side, side, side);
    // (Above the dock only if it goes that far.)
    let icon = Some(corner(work)).filter(|r| !dock::covers(*r)).unwrap_or(corner(room));
    let (room, icon) = (room.translate(-rect.x, -rect.y), icon.translate(-rect.x, -rect.y));
    let album = wallpaper::album();
    let Some((h, moved, changed)) = with(|g| {
        let moved = (g.rect, g.room, g.icon, g.scale) != (rect, room, icon, s);
        (g.rect, g.room, g.icon, g.scale) = (rect, room, icon, s);
        g.aspect = screen.w as f32 / screen.h.max(1) as f32;
        let same = Arc::ptr_eq(&g.album, &album) && g.bar == *bar;
        if !same {
            g.bar = bar.clone();
            g.fill(album);
        }
        (g.hwnd, moved, !same)
    }) else {
        return;
    };
    if moved {
        place();
    }
    if moved || changed {
        wake(h);
    }
}

/// Not there any more (turned off, classic Windows).
pub fn hide() {
    let h = with(|g| {
        (g.open, g.over, g.shown, g.mouse) = (false, false, 0.0, None);
        // (Placed again when it comes back.)
        let there = std::mem::replace(&mut g.rect, Rect::new(0, 0, 0, 0)).w != 0;
        there.then_some(g.hwnd)
    });
    if let Some(h) = h.flatten() {
        BELOW.store(0, Ordering::Relaxed);
        // SAFETY: a plain call on our own window.
        let _ = unsafe { ShowWindow(h, SW_HIDE) };
    }
}

/// Drop the Direct2D objects before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    ST.with(|s| s.borrow_mut().take());
}

/// Back above the windows and the animation overlays while it is open (see `dock::raise`).
pub fn raise() {
    if let Some(h) = with(|g| (!g.folded()).then_some(g.hwnd)).flatten() {
        win32::raise_shown(h);
    }
}

/// Put the window at its place: folded, right above the desktop and cut to its icon; else above the
/// windows, under the dock and the bar.
fn place() {
    let Some((h, r, icon)) = with(|g| (g.hwnd, g.rect, g.folded().then_some(g.icon))) else {
        return;
    };
    BELOW.store(if icon.is_some() { h.0 as isize } else { 0 }, Ordering::Relaxed);
    // SAFETY: plain calls on our own window, outside the borrow (they send messages); the region is
    // Windows' once given.
    unsafe {
        let region = icon.map(|r| CreateRectRgn(r.x, r.y, r.right(), r.bottom()));
        SetWindowRgn(h, region, false);
        let flags = SWP_SHOWWINDOW | SWP_NOACTIVATE;
        let after = if icon.is_some() {
            shelf::above_desktop(h)
        } else {
            Some(win::panels_after())
        };
        let _ = match after {
            Some(after) => SetWindowPos(h, Some(after), r.x, r.y, r.w, r.h, flags),
            None => SetWindowPos(h, None, r.x, r.y, r.w, r.h, flags | SWP_NOZORDER),
        };
    }
    if icon.is_none() {
        dock::raise();
        crate::ui::bar::raise();
    }
}

/// Something changed: draw it, and what moves from there on.
fn wake(h: HWND) {
    with(|g| _ = g.stepped.get_or_insert_with(Instant::now));
    // SAFETY: plain calls on our own window.
    unsafe {
        SetTimer(Some(h), TIMER_FRAME, 15, None);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

fn frame(h: HWND) {
    let Some((moves, folded)) = with(|g| {
        let last = g.stepped.replace(Instant::now());
        // (Without animations, all of it at once.)
        let dt = if g.bar.animate {
            last.map_or(0.0, |t| t.elapsed().as_secs_f32().min(0.1))
        } else {
            60.0
        };
        let was = g.shown;
        let moves = g.step(dt);
        if !moves {
            g.stepped = None;
        }
        (moves, was > 0.0 && g.shown == 0.0)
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
    if folded {
        with(|g| {
            g.over = false;
            // Only what shows first the next time.
            let near = g.goal.saturating_sub(KEPT)..=g.goal + KEPT;
            let kept: Vec<&str> = near
                .filter_map(|i| Some(&*g.tiles.get(i)?.picture.as_ref()?.id))
                .collect();
            g.pictures
                .retain(|id, picture| picture.is_some() && kept.contains(&&**id));
        });
        place();
    }
}

fn open(h: HWND) {
    let rect = with(|g| g.rect).unwrap_or_default();
    // shortcut: those there when it opens; look again while it is open if one coming then matters.
    let under = |w: Win| w.window_rect().intersects(&rect) && w.is_app_window() && !w.is_minimized();
    let covers = win::enum_windows().into_iter().any(under);
    with(|g| {
        (g.open, g.covers) = (true, covers);
        if g.shown == 0.0 {
            g.show_filter(ALL);
        }
    });
    place();
    if with(|g| g.over) == Some(true) {
        win::focus_window(Win::from_hwnd(h));
    }
    wake(h);
}

/// Fold it; the keyboard goes back at once to the window that had it.
fn fold(h: HWND) {
    // SAFETY: timers of our own window.
    unsafe {
        let _ = KillTimer(Some(h), TIMER_OPEN);
        let _ = KillTimer(Some(h), TIMER_FOLD);
    }
    let Some(before) = with(|g| std::mem::take(&mut g.open).then_some(g.over.then_some(g.before))).flatten() else {
        return;
    };
    if let Some(before) = before {
        // (Hidden at once if no window takes it: `place` shows it again, folded.)
        fade::give_back(h, before);
    }
    wake(h);
}

/// `wallpaper gallery`: open it above the windows, or fold it.
pub fn toggle() {
    let Some((h, there)) = with(|g| (g.hwnd, g.open && g.over)).filter(|_| wallpaper::enabled()) else {
        return;
    };
    if there {
        return fold(h);
    }
    // SAFETY: a plain query.
    let before = unsafe { GetForegroundWindow() };
    with(|g| (g.over, g.before) = (true, before));
    open(h);
}

/// Do what is at `hit`.
fn act(h: HWND, hit: Option<Hit>) {
    let picture = |i: usize| with(|g| g.tiles.get(i)?.picture.clone()).flatten();
    let command = match hit {
        Some(Hit::Icon) => return open(h),
        None => return fold(h),
        Some(Hit::Filter(i)) => {
            with(|g| g.show_filter(i));
            None
        }
        Some(Hit::Star(i)) => picture(i).map(|p| WallpaperCmd::Favorite(Some(p.id))),
        Some(Hit::Ban(i)) => picture(i).map(|p| match p.banned {
            true => WallpaperCmd::Restore(p.id),
            false => WallpaperCmd::Ban(Some(p.id)),
        }),
        Some(Hit::Tile(i)) => {
            // Shown from there, while the strip takes it to its middle.
            let from = with(|g| {
                g.goal = i.min(g.last());
                let r = g.tile(i);
                let (x, y) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                (g.current() != Some(i)).then_some((g.rect.x + x as i32, g.rect.y + y as i32))
            });
            let new = from.flatten().zip(picture(i).filter(|p| !p.banned));
            new.map(|(from, p)| {
                scene::next_from(from);
                WallpaperCmd::Show(p.id)
            })
        }
    };
    if let Some(c) = command {
        wallpaper::command(c);
    }
    wake(h);
}

/// A key, while it has the keyboard.
fn key(h: HWND, vk: VIRTUAL_KEY) {
    let Some((goal, last, filter)) = with(|g| (g.goal, g.last(), g.filter)) else {
        return;
    };
    let hit = match vk {
        VK_ESCAPE => None,
        VK_RETURN => Some(Hit::Tile(goal)),
        VK_SPACE => Some(Hit::Star(goal)),
        VK_DELETE => Some(Hit::Ban(goal)),
        VK_DOWN | VK_TAB => Some(Hit::Filter((filter + 1) % 3)),
        VK_UP => Some(Hit::Filter((filter + 2) % 3)),
        _ => {
            let by = match vk {
                VK_LEFT => -1,
                VK_RIGHT => 1,
                VK_PRIOR => -5,
                VK_NEXT => 5,
                VK_HOME => -(goal as isize),
                VK_END => (last - goal) as isize,
                _ => return,
            };
            with(|g| g.go(by));
            return wake(h);
        }
    };
    act(h, hit);
}

/// Pictures read since the last time.
fn take(h: HWND) {
    let read = std::mem::take(&mut reading().read);
    with(|g| {
        let Some(gfx) = g.gfx.as_mut() else { return };
        let Some((rt, false)) = gfx.target(g.hwnd, (g.rect.w, g.rect.h), pane::Look::default()) else {
            return;
        };
        for (id, (px, width, height)) in read {
            let bitmap = gfx::picture(&rt, (width, height), &px);
            g.pictures.insert(id, bitmap.map(|b| (b, Instant::now())));
        }
    });
    wake(h);
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────────

/// The wallpaper darkens down to the bottom of the window (`size`); windows (`covers`) do more, for what
/// they hold not to be read through the strip.
fn shade(p: &Canvas, size: (i32, i32), covers: bool) {
    let stop = |position, alpha: f32| D2D1_GRADIENT_STOP {
        position,
        color: gfx::color(0, alpha * p.opacity()),
    };
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: Vector2 { X: 0.0, Y: 0.0 },
        endPoint: Vector2 {
            X: 0.0,
            Y: size.1 as f32,
        },
    };
    // SAFETY: drawing calls with initialised arguments, alive for the calls.
    unsafe {
        let [a, b, c] = if covers { [0.9, 0.95, 0.96] } else { [0.42, 0.6, 0.68] };
        let stops = [stop(0.0, 0.0), stop(0.28, a), stop(0.7, b), stop(1.0, c)];
        let stops =
            p.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP);
        let brush = stops.and_then(|s| p.rt.CreateLinearGradientBrush(&props, None, &s));
        if let Ok(brush) = brush {
            p.rt.FillRectangle(&gfx::rect(0.0, 0.0, size.0 as f32, size.1 as f32), &brush);
        }
    }
}

/// `bitmap` over `to`, as it is cut on the desktop, with round corners.
fn draw_picture(p: &Canvas, bitmap: &ID2D1Bitmap, to: D2D_RECT_F, radius: f32, opacity: f32) {
    // SAFETY: drawing calls with initialised arguments, alive for the calls.
    unsafe {
        let size = bitmap.GetSize();
        let part = scene::part_shown((size.width, size.height), (to.right - to.left, to.bottom - to.top));
        let scale = (to.right - to.left) / (part.right - part.left);
        let edges = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        let there = D2D1_BRUSH_PROPERTIES {
            opacity: opacity * p.opacity(),
            transform: Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: to.left - part.left * scale,
                M32: to.top - part.top * scale,
            },
        };
        let shape = D2D1_ROUNDED_RECT {
            rect: to,
            radiusX: radius,
            radiusY: radius,
        };
        if let Ok(brush) = p.rt.CreateBitmapBrush(bitmap, Some(&edges), Some(&there)) {
            p.rt.FillRoundedRectangle(&shape, &brush);
        }
    }
}

/// `text` centred on `at`, with a dark outline: readable on any picture.
fn mark(p: &Canvas, text: &str, format: &IDWriteTextFormat, at: (f32, f32), rgb: u32, alpha: f32) {
    let Some((layout, m)) = p.layout(text, format, 1000.0) else {
        return;
    };
    let (x, y) = ((at.0 - m.width / 2.0).round(), (at.1 - m.height / 2.0).round());
    let d = (m.height / 18.0).round().max(1.0);
    for (dx, dy) in [
        (-d, 0.0),
        (d, 0.0),
        (0.0, -d),
        (0.0, d),
        (-d, -d),
        (d, -d),
        (-d, d),
        (d, d),
    ] {
        p.draw_text(&layout, (x + dx, y + dy), 0, alpha * 0.3);
    }
    p.draw_text(&layout, (x, y), rgb, alpha);
}

fn paint(h: HWND) {
    let missing = with(|g| {
        let s = g.scale;
        let mut gfx = g.gfx.take();
        Surface::ensure(&mut gfx, s, &g.bar.font, |dw, font, s| {
            Some(Formats {
                title: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 15.0 * s, true)?,
                text: gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 12.0 * s, true)?,
                glyph: gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 13.0 * s, false)?,
                icon: gfx::text_format(dw, gfx::ICON_FONT, DWRITE_FONT_WEIGHT_NORMAL, 20.0 * s, false)?,
            })
        })?;
        let size = (g.rect.w, g.rect.h);
        let surface = gfx.as_mut()?;
        let (rt, fresh) = surface.target(h, size, pane::Look::default())?;
        if fresh {
            g.pictures.clear();
        }
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let (ok, missing) = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            let p = Canvas::new(rt.clone(), &surface.dw);
            let shown = ease(g.shown);
            if shown < 1.0 {
                let (r, on) = (g.icon, g.hit() == Some(Hit::Icon));
                let at = (r.x as f32 + r.w as f32 / 2.0, r.y as f32 + r.h as f32 / 2.0);
                let alpha = if on { 1.0 } else { 0.8 };
                let icon = glyph::PHOTO.to_string();
                mark(&p.faded(1.0 - shown), &icon, &surface.icon, at, WHITE, alpha);
            }
            let missing = if shown > 0.0 {
                g.draw(&p.faded(shown), surface, size)
            } else {
                Vec::new()
            };
            (rt.EndDraw(None, None).is_ok(), missing)
        };
        surface.show(ok);
        g.gfx = gfx;
        // (Whole, a little larger than the one in the middle: a wide picture still fills it.)
        let side = TILE_H * BIG * s * g.aspect.max(1.0) * 1.4;
        Some((missing, side as u32))
    });
    if let Some((missing, side)) = missing.flatten() {
        read(h, missing, side);
    }
}

impl Gallery {
    /// Draw the strip. Returns the pictures to read, the most urgent one last.
    fn draw(&mut self, p: &Canvas, f: &Surface<Formats>, size: (i32, i32)) -> Vec<(String, String)> {
        let (s, t, accent) = (self.scale, tr(), self.bar.accent);
        let hit = self.hit();
        let hovered = match hit {
            Some(Hit::Tile(i) | Hit::Star(i) | Hit::Ban(i)) => Some(i),
            _ => None,
        };
        let current = self.current();
        let middle = self.room.x as f32 + self.room.w as f32 / 2.0;
        shade(p, size, self.covers);

        let mut missing = Vec::new();
        for (i, tile) in self.tiles.iter().enumerate() {
            let r = self.tile(i);
            // Fading towards both ends.
            let far = ((r.left + r.right) / 2.0 - middle).abs() / (self.room.w as f32 / 2.0);
            let far = ((far - 0.45) / 0.55).clamp(0.0, 1.0);
            if far >= 1.0 {
                continue;
            }
            let p = p.faded(1.0 - far * far * (3.0 - 2.0 * far));
            let radius = RADIUS * s;
            let Some(picture) = &tile.picture else {
                p.fill(r, radius, WHITE, 0.1);
                let turn = BORN.with(|b| b.elapsed().as_secs_f32()) % 1.0;
                let at = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                p.arc(at, 13.0 * s, (0.0, 1.0), 2.0 * s, WHITE, 0.15);
                p.arc(at, 13.0 * s, (turn, 0.3), 2.0 * s, accent, 1.0);
                continue;
            };
            let bitmap = self.pictures.entry(picture.id.clone()).or_insert_with(|| {
                let file = picture.path().display().to_string();
                missing.push((i.abs_diff(self.goal), (picture.id.clone(), file)));
                None
            });
            let there = bitmap.as_ref().map_or(0.0, |(_, since)| match self.bar.animate {
                true => (since.elapsed().as_secs_f32() / APPEAR_TIME).min(1.0),
                false => 1.0,
            });
            if there < 1.0 {
                p.fill(r, radius, WHITE, 0.1 * (1.0 - there));
            }
            if let Some((bitmap, _)) = bitmap {
                let clear = hovered == Some(i) || i == self.goal || current == Some(i);
                draw_picture(&p, bitmap, r, radius, if clear { there } else { 0.8 * there });
            }
            if current == Some(i) {
                p.stroke(r, radius, 2.0 * s, accent, 1.0);
            }
            let [star, ban] = self.buttons(r);
            let center = |r: D2D_RECT_F| ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            let star_glyph = if picture.favorite { more::STAR_FILL } else { more::STAR };
            if hovered != Some(i) {
                if picture.favorite {
                    mark(&p, &star_glyph.to_string(), &f.glyph, center(ban), WHITE, 0.9);
                }
                continue;
            }
            let ban_glyph = if picture.banned { glyph::UNDO } else { glyph::BLOCKED };
            let buttons = [(star, star_glyph, Hit::Star(i)), (ban, ban_glyph, Hit::Ban(i))];
            for (r, sign, button) in buttons.into_iter().skip(picture.banned.into()) {
                let on = hit == Some(button);
                p.fill_circle(center(r), (BUTTON / 2.0 - 1.0) * s, 0, if on { 0.85 } else { 0.55 });
                mark(
                    &p,
                    &sign.to_string(),
                    &f.glyph,
                    center(r),
                    WHITE,
                    if on { 1.0 } else { 0.85 },
                );
            }
        }

        // The title of the picture under the mouse, else of the one in the middle.
        let named = hovered.unwrap_or(self.goal);
        let (left, right) = (self.room.x as f32 + 16.0 * s, self.room.right() as f32 - 16.0 * s);
        let write = |text: &str, format, center: f32, top: f32, alpha| {
            if let Some((layout, m)) = p.layout(text, format, right - left) {
                let x = (center - m.width / 2.0).min(right - m.width).max(left);
                p.draw_text(&layout, (x.round(), top.round()), WHITE, alpha);
            }
        };
        let top = self.bottom() + 8.0 * s;
        if let Some(Tile {
            picture: Some(picture),
            ahead,
        }) = self.tiles.get(named)
        {
            let r = self.tile(named);
            let center = (r.left + r.right) / 2.0;
            let title = if picture.title.is_empty() {
                &picture.id
            } else {
                &picture.title
            };
            write(title, &f.title, center, top, 1.0);
            let ahead = if *ahead { t.wallpaper_upcoming } else { "" };
            let about: Vec<&str> = [ahead, &picture.place, &picture.copyright]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect();
            write(&about.join(" · "), &f.text, center, top + 21.0 * s, 0.75);
        } else if self.tiles.is_empty() {
            let y = self.bottom() - TILE_H * BIG * s / 2.0;
            write(t.folder_empty, &f.text, middle, y, 0.75);
        }

        // The filters.
        let a = &self.album;
        let stars = a.history.iter().chain(&a.ahead).filter(|p| p.favorite).count();
        let counts = [a.history.len() + a.ahead.len(), stars, a.banned.len()];
        let texts: Vec<_> = (0..3)
            .filter_map(|i| {
                p.layout(
                    &format!("{}  {}", t.wallpaper_filters[i], counts[i]),
                    &f.text,
                    300.0 * s,
                )
            })
            .collect();
        let gap = 24.0 * s;
        let width: f32 = texts.iter().map(|(_, m)| m.width + gap).sum::<f32>() - gap;
        let (mut x, y) = (middle - width / 2.0, self.bottom() - (TILE_H * BIG + FILTERS_H) * s);
        for (i, (layout, m)) in texts.iter().enumerate() {
            let alpha = match (self.filter == i, hit == Some(Hit::Filter(i))) {
                (true, _) => 1.0,
                (_, true) => 0.9,
                _ => 0.7,
            };
            p.draw_text(layout, (x.round(), y.round() + 1.0), 0, 0.5);
            p.draw_text(layout, (x.round(), y.round()), WHITE, alpha);
            if self.filter == i {
                let line = gfx::rect(x, y + m.height + 3.0 * s, x + m.width, y + m.height + 5.0 * s);
                p.fill(line, s, accent, 1.0);
            }
            self.filters[i] = gfx::rect(
                x - gap / 2.0,
                y - 8.0 * s,
                x + m.width + gap / 2.0,
                y + m.height + 8.0 * s,
            );
            x += m.width + gap;
        }

        missing.sort_by_key(|(far, _)| std::cmp::Reverse(*far));
        missing.into_iter().map(|(_, wanted)| wanted).collect()
    }
}

thread_local! {
    /// Where the ring starts from.
    static BORN: Instant = Instant::now();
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
        WM_MOUSEACTIVATE if with(|g| g.over) == Some(true) => return LRESULT(MA_ACTIVATE as isize),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ACTIVATE if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            let _ = PostMessageW(Some(h), WM_LEFT, WPARAM(0), LPARAM(0));
        }
        WM_LEFT => {
            if GetForegroundWindow() != h && with(|g| g.over) == Some(true) {
                fold(h);
            }
        }
        WM_READ => take(h),
        WM_ALBUM => {
            let album = wallpaper::album();
            with(|g| g.fill(album));
            wake(h);
        }
        WM_TIMER => match wp.0 {
            TIMER_FRAME => frame(h),
            TIMER_OPEN => {
                let _ = KillTimer(Some(h), TIMER_OPEN);
                if with(|g| g.hit()).flatten() == Some(Hit::Icon) {
                    open(h);
                }
            }
            _ => fold(h),
        },
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            let _ = KillTimer(Some(h), TIMER_FOLD);
            let hits = with(|g| {
                let before = g.hit();
                g.mouse = Some(point());
                (before, g.hit())
            });
            if let Some((before, now)) = hits.filter(|(before, now)| before != now) {
                if now == Some(Hit::Icon) {
                    SetTimer(Some(h), TIMER_OPEN, OPEN_DELAY, None);
                } else if before == Some(Hit::Icon) {
                    let _ = KillTimer(Some(h), TIMER_OPEN);
                }
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
        WM_MOUSELEAVE => {
            let _ = KillTimer(Some(h), TIMER_OPEN);
            if with(|g| (g.mouse, g.wheel) = (None, 0)).and(with(|g| g.open)) == Some(true) {
                SetTimer(Some(h), TIMER_FOLD, FOLD_DELAY, None);
            }
            let _ = InvalidateRect(Some(h), None, false);
        }
        WM_LBUTTONUP => {
            let hit = with(|g| {
                g.mouse = Some(point());
                g.hit()
            });
            act(h, hit.flatten());
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
            with(|g| {
                g.wheel += if msg == WM_MOUSEWHEEL { -delta } else { delta };
                let notches = g.wheel / WHEEL_DELTA as i32;
                g.wheel -= notches * WHEEL_DELTA as i32;
                g.go(notches as isize);
            });
            wake(h);
        }
        WM_KEYDOWN => key(h, VIRTUAL_KEY(wp.0 as u16)),
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(shown: &[&str], pos: usize, ahead: &[&str]) -> Arc<Album> {
        let list = |ids: &[&str]| {
            let picture = |id: &&str| Picture {
                id: id.to_string(),
                favorite: id.starts_with('f'),
                ..Default::default()
            };
            ids.iter().map(picture).collect()
        };
        Arc::new(Album {
            history: list(shown),
            pos,
            ahead: list(ahead),
            fetching: true,
            ..Default::default()
        })
    }

    #[test]
    fn pictures_keep_their_distance_on_the_way() {
        for step in 0..=20 {
            let at = step as f32 / 10.0;
            let spots = [-1.0, 0.0, 1.0, 2.0].map(|i| spot(i - at, 200.0, 14.0));
            for pair in spots.windows(2) {
                let ((a, big), (b, small)) = (pair[0], pair[1]);
                assert!((b - a - (big + small) * 100.0 - 14.0).abs() < 0.01, "{at}: {spots:?}");
            }
        }
        assert_eq!(spot(0.0, 200.0, 14.0), (0.0, BIG));
    }

    #[test]
    fn the_middle_stays_unless_the_wallpaper_changes() {
        let mut g = Gallery::new(HWND::default());
        g.fill(album(&["a", "f", "c"], 2, &["d"]));
        g.open = true;
        // The one on the desktop first; the one being downloaded at the end.
        assert_eq!((g.goal, g.tiles.len(), g.id(4)), (2, 5, None));
        g.go(-1);
        g.at = 1.0;
        // One less before it.
        g.fill(album(&["f", "c"], 1, &["d"]));
        assert_eq!((g.goal, g.at, g.id(g.goal)), (0, 0.0, Some("f")));
        // The next one is shown: the strip glides there.
        g.fill(album(&["f", "c", "d"], 2, &[]));
        assert_eq!((g.goal, g.at), (2, 0.0));
        while g.step(0.05) && g.at != 2.0 {}
        assert_eq!(g.at, 2.0);
        // It goes away, and all of them.
        g.fill(album(&["f"], 0, &[]));
        assert_eq!((g.goal, g.current()), (0, Some(0)));
        g.show_filter(FAVORITES);
        assert_eq!((g.tiles.len(), g.id(0)), (1, Some("f")));
        g.fill(Arc::default());
        assert_eq!((g.goal, g.at, g.tiles.len(), g.hit()), (0, 0.0, 0, None));
        g.go(-1);
        g.go(1);
        assert_eq!(g.goal, 0);
    }

    #[test]
    fn finds_what_is_under_the_mouse() {
        let mut g = Gallery::new(HWND::default());
        (g.rect, g.aspect) = (Rect::new(0, 700, 1920, 380), 16.0 / 9.0);
        g.room = Rect::new(0, -700, 1920, 1000);
        g.fill(album(&["a", "b", "c"], 1, &[]));
        let middle = |r: D2D_RECT_F| (((r.left + r.right) / 2.0) as i32, ((r.top + r.bottom) / 2.0) as i32);
        g.icon = Rect::new(1866, 326, 44, 44);
        g.mouse = Some((1870, 330));
        assert_eq!(g.hit(), Some(Hit::Icon));
        (g.open, g.shown) = (true, 1.0);
        g.at = 1.0;
        for i in 0..3 {
            g.mouse = Some(middle(g.tile(i)));
            assert_eq!(g.hit(), Some(Hit::Tile(i)));
            let [star, ban] = g.buttons(g.tile(i));
            g.mouse = Some(middle(star));
            assert_eq!(g.hit(), Some(Hit::Star(i)));
            g.mouse = Some(middle(ban));
            assert_eq!(g.hit(), Some(Hit::Ban(i)));
        }
        // The one being downloaded has nothing to click.
        g.mouse = Some(middle(g.tile(3)));
        assert_eq!(g.hit(), None);
    }
}
