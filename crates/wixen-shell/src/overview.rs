//! Workspace overview (`overview` dispatcher): every workspace of a monitor side by side as live
//! miniatures, to show one, focus a window, drag a window to another workspace or close it.
//!
//! One popup covering the monitor. Direct2D draws its own content: the (acrylic) backdrop, the
//! labels, the card rings, the "new workspace" card. DWM thumbnails, which always sit above a
//! window's own content (and in the order they were registered), draw the miniatures: the
//! wallpaper, the windows (live, parked ones included) and the bar of each workspace. The hovered
//! window lifts (grows, in front of its card). It zooms out of the shown workspace when it opens and into the
//! chosen one when it closes, so it starts and ends on exactly what the screen shows.
//!
//! Like the launcher, everything runs on the main thread and what the user does is queued
//! ([`drain`]) for the app, which keeps the model up to date ([`update`]).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::Once;
use std::time::Instant;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmRegisterThumbnail, DwmSetWindowAttribute, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWMWINDOWATTRIBUTE, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, UpdateWindow, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;
use wixen_core::anim::AnimSpec;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::win::{to_rect, Win};

// ── What the app gives and gets ──────────────────────────────────────────────────────────────

/// One workspace: its windows' visible frames where they are (or would be) shown, bottom to top.
#[derive(Clone, Debug, PartialEq)]
pub struct WsModel {
    pub id: i32,
    pub windows: Vec<(u64, Rect)>,
    /// No window at all, minimized ones included.
    pub empty: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub monitor: usize,
    /// What the overview covers and each miniature shows: the monitor's work area. The bar, the
    /// taskbar and their panels stay on screen, above it.
    pub area: Rect,
    pub dpi: u32,
    /// Index of the shown workspace in `workspaces` (the monitor's channel, in order).
    pub active: usize,
    pub workspaces: Vec<WsModel>,
}

pub struct Style {
    pub bar: BarConfig,
    pub blur: bool,
    pub spec: AnimSpec,
}

#[derive(Debug)]
pub enum Event {
    /// Show the `index`-th (1-based) workspace of `monitor`; past the end: a new one.
    Workspace {
        monitor: usize,
        index: usize,
    },
    /// Focus this window (showing its workspace).
    Focus(u64),
    /// `win` dropped on workspace `ws` of `monitor` (None: a new workspace).
    Send {
        win: u64,
        ws: Option<i32>,
        monitor: usize,
    },
    Close(u64),
    /// Left without choosing (Escape, the bind again, a click on the background).
    Dismissed,
}

// ── State ────────────────────────────────────────────────────────────────────────────────────

const CLASS: PCWSTR = w!("WixenOverview");
const WM_OV_INACTIVE: u32 = WM_APP + 71;
/// Card key of the "new workspace" card.
const NEW: i32 = i32::MIN;
/// The hovered window grows by this much, in front of its card's other windows.
const LIFT: f64 = 1.05;
/// Longest hover animation (ms): it follows the mouse.
const QUICK_MS: f64 = 160.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Key {
    Wall(i32),
    Win(u64),
}

#[derive(Clone, Copy, Debug)]
struct Anim {
    from: Rect,
    to: Rect,
    af: f32,
    at: f32,
    start: Instant,
    /// Hover: shorter than the overview's own animation.
    quick: bool,
}

impl Anim {
    /// (rect, opacity, eased progress, finished) at `t`.
    fn at(&self, spec: &AnimSpec, t: Instant) -> (Rect, f32, f64, bool) {
        let quick = AnimSpec {
            duration_ms: spec.duration_ms.min(QUICK_MS),
            ..*spec
        };
        let spec = if self.quick { &quick } else { spec };
        let (e, done) = spec.progress(t.saturating_duration_since(self.start).as_secs_f64() * 1000.0);
        let ea = e.clamp(0.0, 1.0) as f32;
        (
            Rect::lerp(&self.from, &self.to, e),
            self.af + (self.at - self.af) * ea,
            e,
            done,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Open,
    /// Zooming into this card, then hidden.
    Closing(i32),
}

#[derive(Clone, Copy, Debug)]
struct Card {
    /// Workspace id, or NEW.
    ws: i32,
    rect: Rect,
}

struct Press {
    at: (i32, i32),
    win: Option<u64>,
    card: Option<usize>,
}

struct Drag {
    win: u64,
    /// Cursor position inside the dragged miniature when it was grabbed.
    grab: (i32, i32),
    rect: Rect,
}

struct Thumb {
    key: Key,
    id: isize,
    /// Source rect (wallpaper: the monitor's part of it).
    src: Option<Rect>,
    last: Rect,
    last_src: Option<Rect>,
    alpha: u8,
}

/// The part of window `w` its miniature shows in `dest`: its visible frame, or when `dest` has
/// other proportions (its slot changed while it is hidden: off-screen, it neither repaints nor
/// takes its new size), the frame's top-left part with `dest`'s proportions, so the picture is
/// cropped instead of stretched. In source coordinates (from the window rect's corner).
fn window_source(w: Win, dest: Rect) -> Option<Rect> {
    let (wr, fr) = (w.window_rect(), w.frame_rect());
    if fr.is_empty() || dest.is_empty() {
        return None;
    }
    let (fa, da) = (fr.w as f64 / fr.h as f64, dest.w as f64 / dest.h as f64);
    let (cw, ch) = if (da / fa - 1.0).abs() < 0.02 {
        (fr.w, fr.h)
    } else if da > fa {
        (fr.w, ((fr.w as f64 / da).round() as i32).max(1))
    } else {
        (((fr.h as f64 * da).round() as i32).max(1), fr.h)
    };
    Some(Rect::new(fr.x - wr.x, fr.y - wr.y, cw, ch))
}

struct Gfx {
    scale: f32,
    font: String,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    label: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
}

/// The desktop as Explorer draws it (wallpaper of every monitor), captured once: each card's
/// background, drawn by Direct2D.
struct Desk {
    /// Screen rect the pixels cover (the desktop window).
    rect: Rect,
    /// BGRA, `rect.w` × `rect.h`, until it becomes a bitmap of the render target.
    pixels: Option<Vec<u8>>,
    bitmap: Option<ID2D1Bitmap>,
    at: Instant,
}

/// Recapture the desktop after this long (slideshows, Windows Spotlight).
const DESK_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(30 * 60);

struct State {
    hwnd: HWND,
    shown: bool,
    model: Model,
    style: Style,
    cards: Vec<Card>,
    cols: usize,
    card_anim: HashMap<i32, Anim>,
    win_anim: HashMap<u64, Anim>,
    /// Card each window belongs to.
    win_card: HashMap<u64, i32>,
    /// Windows travelling to another card: drawn above every card until they land.
    flying: Vec<u64>,
    thumbs: Vec<Thumb>,
    phase: Phase,
    /// Selected card (keyboard, hover).
    sel: usize,
    hover: Option<u64>,
    press: Option<Press>,
    drag: Option<Drag>,
    /// Who gets the focus when it hides (set by the app).
    focus_after: Option<Win>,
    gfx: Option<Gfx>,
    target: Option<ID2D1HwndRenderTarget>,
    size: (i32, i32),
    animating: bool,
    /// Last cursor position seen (None until the first move since it opened).
    last_mouse: Option<(i32, i32)>,
    /// None: not captured (or it failed): the wallpaper is then a DWM thumbnail.
    desk: Option<Desk>,
    /// The wallpaper or the monitors changed: capture again at the next opening.
    desk_stale: bool,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    static OUT: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}

/// Run `f` on the state unless it is already borrowed (re-entrant window messages).
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn emit(e: Event) {
    OUT.with(|o| o.borrow_mut().push_back(e));
    unsafe {
        let _ = PostThreadMessageW(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            WM_APP,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

// ── Public API ───────────────────────────────────────────────────────────────────────────────

/// What the user did since the last call.
pub fn drain() -> Vec<Event> {
    OUT.with(|o| o.borrow_mut().drain(..).collect())
}

pub fn is_open() -> bool {
    with(|st| st.shown).unwrap_or(false)
}

/// Monitor shown, while open.
pub fn monitor() -> Option<usize> {
    with(|st| st.shown.then_some(st.model.monitor)).flatten()
}

/// Something moves: the app loop renders a frame per refresh ([`frame`]).
pub fn animating() -> bool {
    with(|st| st.shown && st.animating).unwrap_or(false)
}

/// Render one frame if open; returns whether it is still animating.
pub fn frame() -> bool {
    with(|st| {
        if st.shown {
            render(st);
        }
        st.shown && st.animating
    })
    .unwrap_or(false)
}

/// The window to focus when the overview hides (just before, so Windows never activates
/// another one meanwhile).
pub fn focus_on_close(w: Win) {
    with(|st| st.focus_after = Some(w));
}

/// Back above everything (floating windows made always-on-top meanwhile).
pub fn raise() {
    if let Some(h) = with(|st| st.shown.then_some(st.hwnd)).flatten() {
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

/// Leave as with Escape (the bind pressed again).
pub fn dismiss() {
    with(|st| {
        if st.shown && st.phase == Phase::Open {
            emit(Event::Dismissed);
            let active = active_ws(st);
            close(st, active);
        }
    });
}

/// Hide at once, no animation (monitors changed, classic mode).
pub fn hide_now() {
    with(|st| {
        if st.shown {
            teardown(st, false);
        }
    });
}

/// New state of the workspaces (called often: nothing happens when it did not change).
pub fn update(model: Model) {
    with(|st| {
        if !st.shown || st.phase != Phase::Open || st.model == model || st.model.monitor != model.monitor {
            return;
        }
        st.model = model;
        if st
            .hover
            .is_some_and(|h| !st.model.workspaces.iter().any(|w| w.windows.iter().any(|x| x.0 == h)))
        {
            st.hover = None;
        }
        if let Some(d) = &st.drag {
            if !st
                .model
                .workspaces
                .iter()
                .any(|w| w.windows.iter().any(|x| x.0 == d.win))
            {
                st.drag = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
        }
        retarget(st, Instant::now(), false, false);
        render(st);
    });
}

/// Open on `model.monitor` (zooming out of its shown workspace), or close if open.
pub fn open(model: Model, style: Style) {
    if is_open() {
        dismiss();
        return;
    }
    let t0 = Instant::now();
    init(&model, &style);
    let shown = with(|st| {
        let full = model.area;
        let restyle = st.style.bar != style.bar || st.style.blur != style.blur || st.size == (0, 0);
        if st.style.bar.font != style.bar.font || st.model.dpi != model.dpi {
            st.gfx = None;
        }
        st.style = style;
        st.model = model;
        st.phase = Phase::Open;
        st.card_anim.clear();
        st.win_anim.clear();
        st.win_card.clear();
        st.flying.clear();
        st.sel = st.model.active;
        st.hover = None;
        st.press = None;
        st.drag = None;
        st.focus_after = None;
        st.last_mouse = None;
        st.size = (full.w, full.h);
        refresh_desk(st);
        unsafe {
            if restyle {
                style_window(st.hwnd, st.style.blur);
            }
            // Placed (hidden) first: the thumbnails are laid out in its client area.
            let _ = SetWindowPos(
                st.hwnd,
                Some(HWND_TOPMOST),
                full.x,
                full.y,
                full.w,
                full.h,
                SWP_NOACTIVATE | SWP_HIDEWINDOW,
            );
        }
        let now = Instant::now();
        retarget(st, now, true, false);
        st.shown = true;
        render(st);
        st.hwnd
    });
    let Some(h) = shown else { return };
    let t_prep = t0.elapsed();
    unsafe {
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        // Painted now, not at the next turn of the loop: no frame without the miniatures' backdrop.
        let _ = UpdateWindow(h);
        crate::win::focus_window(Win::from_hwnd(h));
    }
    tracing::debug!(
        "overview: open in {:.1} ms (prepare {:.1} ms)",
        t0.elapsed().as_secs_f32() * 1000.0,
        t_prep.as_secs_f32() * 1000.0
    );
    // The animation starts once it is on screen.
    with(|st| {
        let now = Instant::now();
        for a in st.card_anim.values_mut().chain(st.win_anim.values_mut()) {
            a.start = now;
        }
        st.animating = true;
    });
}

/// Create the window, the text formats and the render target ahead of the first use (Direct2D
/// and DirectWrite take ~100 ms to set up): `model` gives the monitor size and DPI.
pub fn prewarm(model: Model, style: Style) {
    if with(|_| ()).is_some() {
        return;
    }
    let t0 = Instant::now();
    init(&model, &style);
    with(|st| {
        st.size = (model.area.w, model.area.h);
        unsafe {
            style_window(st.hwnd, st.style.blur);
            let _ = SetWindowPos(
                st.hwnd,
                None,
                model.area.x,
                model.area.y,
                model.area.w,
                model.area.h,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_HIDEWINDOW,
            );
        }
        refresh_desk(st);
        if let Some(t) = ensure_target(st) {
            desk_bitmap(st, &t.into());
        }
    });
    tracing::debug!("overview: ready in {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0);
}

/// The window and the state, created once.
fn init(model: &Model, style: &Style) {
    if with(|_| ()).is_none() {
        let Some(h) = create_window() else {
            tracing::warn!("overview: cannot create the window");
            return;
        };
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                shown: false,
                model: model.clone(),
                style: Style {
                    bar: style.bar.clone(),
                    blur: style.blur,
                    spec: style.spec,
                },
                cards: Vec::new(),
                cols: 1,
                card_anim: HashMap::new(),
                win_anim: HashMap::new(),
                win_card: HashMap::new(),
                flying: Vec::new(),
                thumbs: Vec::new(),
                phase: Phase::Open,
                sel: 0,
                hover: None,
                press: None,
                drag: None,
                focus_after: None,
                gfx: None,
                target: None,
                size: (0, 0),
                animating: false,
                last_mouse: None,
                desk: None,
                desk_stale: true,
            })
        });
    }
}

// ── Desktop capture ──────────────────────────────────────────────────────────────────────────

/// Capture the desktop again if it changed, is old, or was never captured.
fn refresh_desk(st: &mut State) {
    let progman = unsafe { FindWindowW(w!("Progman"), None) }.ok();
    let rect = progman.map(|p| Win::from_hwnd(p).window_rect()).unwrap_or_default();
    let fresh = st
        .desk
        .as_ref()
        .is_some_and(|d| d.rect == rect && d.at.elapsed() < DESK_MAX_AGE);
    if fresh && !st.desk_stale {
        return;
    }
    st.desk_stale = false;
    let t0 = Instant::now();
    st.desk = progman.and_then(|p| capture_desk(p, rect));
    tracing::debug!(
        "overview: desktop {} in {:.1} ms",
        if st.desk.is_some() {
            "captured"
        } else {
            "not captured (wallpaper thumbnail instead)"
        },
        t0.elapsed().as_secs_f32() * 1000.0
    );
}

/// The desktop window drawn into memory by DWM.
fn capture_desk(progman: HWND, rect: Rect) -> Option<Desk> {
    let px = print_window(progman, rect.w, rect.h)?;
    // All black: nothing was drawn.
    let drawn = px
        .as_chunks::<4>()
        .0
        .iter()
        .step_by(997)
        .any(|p| p[0] | p[1] | p[2] != 0);
    drawn.then(|| Desk {
        rect,
        pixels: Some(px),
        bitmap: None,
        at: Instant::now(),
    })
}

/// The captured desktop as a bitmap of this render target (made once, the pixels then go).
fn desk_bitmap(st: &mut State, rt: &ID2D1RenderTarget) -> Option<ID2D1Bitmap> {
    let d = st.desk.as_mut()?;
    if d.bitmap.is_none() {
        let px = d.pixels.take()?;
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U {
            width: d.rect.w as u32,
            height: d.rect.h as u32,
        };
        d.bitmap =
            unsafe { rt.CreateBitmap(size, Some(px.as_ptr() as *const c_void), d.rect.w as u32 * 4, &props) }.ok();
        if d.bitmap.is_none() {
            st.desk = None;
            return None;
        }
    }
    d.bitmap.clone()
}

/// `h` drawn into memory by DWM (PrintWindow, PW_RENDERFULLCONTENT): BGRA, `w` × `hgt`.
fn print_window(h: HWND, w: i32, hgt: i32) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    const PW_RENDERFULLCONTENT: u32 = 2;
    // Direct2D bitmaps are limited to 16384 px a side.
    if w <= 0 || hgt <= 0 || w > 16384 || hgt > 16384 {
        return None;
    }
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -hgt,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let out = match CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bmp) if !bits.is_null() => {
                let old = SelectObject(dc, bmp.into());
                let ok = PrintWindow(h, dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
                let px = std::slice::from_raw_parts(bits as *const u8, w as usize * hgt as usize * 4).to_vec();
                SelectObject(dc, old);
                let _ = DeleteObject(bmp.into());
                ok.then_some(px)
            }
            _ => None,
        };
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        out
    }
}

// ── Layout ───────────────────────────────────────────────────────────────────────────────────

/// Card rects (screen coordinates) for `n` cards on a monitor `full`, and the number of columns:
/// the largest cards with the monitor's proportions that fit, rows centred.
fn grid(full: Rect, n: usize, s: f32) -> (Vec<Rect>, usize) {
    let n = n.max(1);
    let (fw, fh) = (full.w.max(1) as f32, full.h.max(1) as f32);
    let aspect = fw / fh;
    let label = 40.0 * s;
    let gap = 36.0 * s;
    let (side, top, bottom) = (fw * 0.06, fh * 0.07, fh * 0.07 + 32.0 * s);
    let (aw, ah) = ((fw - 2.0 * side).max(1.0), (fh - top - bottom).max(1.0));
    let mut best = (0.0f32, 1usize);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let cw = (aw - (cols - 1) as f32 * gap) / cols as f32;
        let ch = (ah - rows as f32 * label - (rows - 1) as f32 * gap) / rows as f32;
        let w = cw.min(ch * aspect);
        if w > best.0 + 0.5 {
            best = (w, cols);
        }
    }
    let cols = best.1;
    let cw = best.0.min(fw * 0.4).max(16.0);
    let ch = cw / aspect;
    let rows = n.div_ceil(cols);
    let total_h = rows as f32 * (ch + label) + (rows - 1) as f32 * gap;
    let y0 = top + (ah - total_h) / 2.0;
    let rects = (0..n)
        .map(|i| {
            let (r, c) = (i / cols, i % cols);
            let in_row = if r == rows - 1 { n - r * cols } else { cols };
            let row_w = in_row as f32 * cw + (in_row - 1) as f32 * gap;
            let x = (fw - row_w) / 2.0 + c as f32 * (cw + gap);
            let y = y0 + r as f32 * (ch + label + gap);
            Rect::new(
                full.x + x.round() as i32,
                full.y + y.round() as i32,
                cw.round() as i32,
                ch.round() as i32,
            )
        })
        .collect();
    (rects, cols)
}

/// `r` (screen) in the area `full` drawn into `card`.
fn map(r: Rect, card: Rect, full: Rect) -> Rect {
    let sx = card.w as f64 / full.w.max(1) as f64;
    let sy = card.h as f64 / full.h.max(1) as f64;
    let l = (card.x as f64 + (r.x - full.x) as f64 * sx).round() as i32;
    let t = (card.y as f64 + (r.y - full.y) as f64 * sy).round() as i32;
    let rr = (card.x as f64 + (r.right() - full.x) as f64 * sx).round() as i32;
    let b = (card.y as f64 + (r.bottom() - full.y) as f64 * sy).round() as i32;
    Rect::from_ltrb(l, t, rr.max(l + 1), b.max(t + 1))
}

fn scale(st: &State) -> f32 {
    st.model.dpi.max(96) as f32 / 96.0
}

fn active_ws(st: &State) -> i32 {
    st.model.workspaces.get(st.model.active).map(|w| w.id).unwrap_or(NEW)
}

/// Where every card and window goes now (phase, model, hover), and from where the new ones come.
/// `quick`: only the hover changed (short animation).
fn retarget(st: &mut State, now: Instant, opening: bool, quick: bool) {
    let s = scale(st);
    let full = st.model.area;
    // No "new workspace" card while one is empty: that one is the new workspace (Wixen-Shell creates
    // a workspace only when the current one is not empty).
    let new = !st.model.workspaces.iter().any(|w| w.empty);
    let n = st.model.workspaces.len() + new as usize;
    let (rects, cols) = grid(full, n, s);
    st.cols = cols;
    st.cards = st
        .model
        .workspaces
        .iter()
        .map(|w| w.id)
        .chain(new.then_some(NEW))
        .zip(rects)
        .map(|(ws, rect)| Card { ws, rect })
        .collect();
    st.sel = st.sel.min(st.cards.len().saturating_sub(1));
    let active = active_ws(st);
    let closing = match st.phase {
        Phase::Closing(c) => Some(c),
        Phase::Open => None,
    };
    let lifted = lifted(st);
    // Cards: (rect, opacity).
    let mut cards: HashMap<i32, (Rect, f32)> = HashMap::new();
    for c in &st.cards {
        let t = match closing {
            Some(z) if z == c.ws => (full, 1.0),
            Some(_) => (c.rect, 0.0),
            None => (c.rect, 1.0),
        };
        cards.insert(c.ws, t);
    }
    // Windows: (rect, opacity, card).
    let mut wins: HashMap<u64, (Rect, f32, i32)> = HashMap::new();
    for ws in &st.model.workspaces {
        let (card, alpha) = cards.get(&ws.id).copied().unwrap_or((full, 0.0));
        for (w, r) in &ws.windows {
            let mut to = map(*r, card, full);
            if lifted == Some(*w) {
                to = to.scale_center(LIFT);
            }
            wins.insert(*w, (to, if alpha > 0.0 { 1.0 } else { 0.0 }, ws.id));
        }
    }
    let spec = st.style.spec;
    let t = now;
    st.card_anim.retain(|k, _| cards.contains_key(k));
    for (k, (r, a)) in &cards {
        match st.card_anim.get(k).copied() {
            Some(an) if an.to == *r && an.at == *a => {}
            Some(an) => {
                let (cur, ca, _, _) = an.at(&spec, t);
                st.card_anim.insert(
                    *k,
                    Anim {
                        from: cur,
                        to: *r,
                        af: ca,
                        at: *a,
                        start: now,
                        quick: false,
                    },
                );
            }
            None => {
                let an = if opening && *k == active {
                    Anim {
                        from: full,
                        to: *r,
                        af: 1.0,
                        at: *a,
                        start: now,
                        quick: false,
                    }
                } else {
                    Anim {
                        from: *r,
                        to: *r,
                        af: 0.0,
                        at: *a,
                        start: now,
                        quick: false,
                    }
                };
                st.card_anim.insert(*k, an);
            }
        }
    }
    st.win_anim.retain(|k, _| wins.contains_key(k));
    st.win_card.retain(|k, _| wins.contains_key(k));
    st.flying.retain(|k| wins.contains_key(k));
    for (k, (r, a, card)) in &wins {
        if st.win_card.insert(*k, *card).is_some_and(|old| old != *card) && !st.flying.contains(k) {
            st.flying.push(*k);
        }
        match st.win_anim.get(k).copied() {
            Some(an) if an.to == *r && an.at == *a => {}
            Some(an) => {
                // A window let go after a drag starts from where it was dropped.
                let (cur, ca) = match &st.drag {
                    Some(d) if d.win == *k => (d.rect, 1.0),
                    _ => {
                        let (cur, ca, _, _) = an.at(&spec, t);
                        (cur, ca)
                    }
                };
                st.win_anim.insert(
                    *k,
                    Anim {
                        from: cur,
                        to: *r,
                        af: ca,
                        at: *a,
                        start: now,
                        quick,
                    },
                );
            }
            None => {
                let an = if opening && *card == active {
                    // Exactly where the real window is.
                    let real = st
                        .model
                        .workspaces
                        .iter()
                        .flat_map(|w| w.windows.iter())
                        .find(|x| x.0 == *k)
                        .map(|x| x.1);
                    Anim {
                        from: real.unwrap_or(*r),
                        to: *r,
                        af: 1.0,
                        at: *a,
                        start: now,
                        quick: false,
                    }
                } else {
                    Anim {
                        from: *r,
                        to: *r,
                        af: 0.0,
                        at: *a,
                        start: now,
                        quick: false,
                    }
                };
                st.win_anim.insert(*k, an);
            }
        }
    }
    st.animating = true;
}

/// The window drawn lifted: the hovered one, while nothing else goes on.
fn lifted(st: &State) -> Option<u64> {
    if st.phase == Phase::Open && st.drag.is_none() {
        st.hover
    } else {
        None
    }
}

/// Thumbnails bottom to top: each card (the one zooming in last) with its lifted window on top,
/// then the windows travelling between cards, then the dragged one.
fn wanted_keys(st: &State) -> Vec<Key> {
    let top = match st.phase {
        Phase::Closing(c) => c,
        Phase::Open => active_ws(st),
    };
    let dragged = st.drag.as_ref().map(|d| d.win);
    let above: Vec<u64> = st
        .flying
        .iter()
        .copied()
        .filter(|w| Some(*w) != dragged)
        .chain(dragged)
        .collect();
    let lifted = lifted(st);
    let mut order: Vec<i32> = st.cards.iter().map(|c| c.ws).filter(|c| *c != top).collect();
    if st.cards.iter().any(|c| c.ws == top) {
        order.push(top);
    }
    let mut keys = Vec::new();
    for c in order {
        // The wallpaper is drawn from the captured desktop; a thumbnail of it only without one.
        if st.desk.is_none() {
            keys.push(Key::Wall(c));
        }
        let Some(ws) = st.model.workspaces.iter().find(|w| w.id == c) else {
            continue;
        };
        for (w, _) in &ws.windows {
            if !above.contains(w) && lifted != Some(*w) {
                keys.push(Key::Win(*w));
            }
        }
        if let Some(l) = lifted.filter(|l| ws.windows.iter().any(|x| x.0 == *l) && !above.contains(l)) {
            keys.push(Key::Win(l));
        }
    }
    for w in above {
        keys.push(Key::Win(w));
    }
    keys
}

/// (Re)register the thumbnails when their set or order changed (new ones before the old go).
fn sync_thumbs(st: &mut State) {
    let want = wanted_keys(st);
    if st.thumbs.len() == want.len() && st.thumbs.iter().zip(&want).all(|(t, k)| t.key == *k) {
        return;
    }
    let old = std::mem::take(&mut st.thumbs);
    let progman = unsafe { FindWindowW(w!("Progman"), None) }.ok();
    let wall_src = progman.map(|p| {
        let pr = Win::from_hwnd(p).window_rect();
        st.model.area.translate(-pr.x, -pr.y)
    });
    for key in want {
        let (src, rect) = match key {
            Key::Wall(_) => (progman, wall_src),
            Key::Win(w) => (Some(Win::from_id(w).hwnd()), None),
        };
        let id = src
            .and_then(|s| unsafe { DwmRegisterThumbnail(st.hwnd, s) }.ok())
            .unwrap_or(0);
        st.thumbs.push(Thumb {
            key,
            id,
            src: rect,
            last: Rect::default(),
            last_src: None,
            alpha: 0,
        });
    }
    // Give the new ones their place before the old ones disappear.
    place_thumbs(st, present_time());
    for t in old {
        if t.id != 0 {
            unsafe {
                let _ = DwmUnregisterThumbnail(t.id);
            }
        }
    }
}

fn present_time() -> Instant {
    crate::compositor::next_present()
}

/// Displayed card rects: (card, rect, opacity, eased progress, finished).
fn shown_cards(st: &State, t: Instant) -> Vec<(Card, Rect, f32, f64, bool)> {
    st.cards
        .iter()
        .map(|c| match st.card_anim.get(&c.ws) {
            Some(a) => {
                let (r, al, e, done) = a.at(&st.style.spec, t);
                (*c, r, al, e, done)
            }
            None => (*c, c.rect, 1.0, 1.0, true),
        })
        .collect()
}

fn shown_window(st: &State, w: u64, t: Instant) -> Option<(Rect, f32)> {
    if let Some(d) = st.drag.as_ref().filter(|d| d.win == w) {
        return Some((d.rect, 1.0));
    }
    let (r, a, _, _) = st.win_anim.get(&w)?.at(&st.style.spec, t);
    Some((r, a))
}

/// Move every thumbnail to where it is at `t`.
fn place_thumbs(st: &mut State, t: Instant) {
    let full = st.model.area;
    let cards = shown_cards(st, t);
    let card = |ws: i32| cards.iter().find(|c| c.0.ws == ws).copied();
    let closing_new = st.phase == Phase::Closing(NEW);
    let mut sets: Vec<(usize, Rect, Option<Rect>, u8)> = Vec::new();
    for (i, th) in st.thumbs.iter().enumerate() {
        let (r, a, src) = match th.key {
            Key::Wall(ws) => match card(ws) {
                // The new-workspace card has no wallpaper until it is chosen.
                Some((_, r, a, e, _)) if ws == NEW => {
                    (r, if closing_new { a * e.clamp(0.0, 1.0) as f32 } else { 0.0 }, th.src)
                }
                Some((_, r, a, _, _)) => (r, a, th.src),
                None => (Rect::default(), 0.0, th.src),
            },
            Key::Win(w) => {
                let (r, a) = shown_window(st, w, t).unwrap_or_default();
                (r, a, window_source(Win::from_id(w), r))
            }
        };
        let alpha = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        sets.push((i, r, src, alpha));
    }
    for (i, r, src, alpha) in sets {
        let th = &mut st.thumbs[i];
        if th.id == 0 || (th.last == r && th.alpha == alpha && th.last_src == src) {
            continue;
        }
        th.last = r;
        th.alpha = alpha;
        th.last_src = src;
        let dest = r.translate(-full.x, -full.y);
        let mut flags = DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY;
        if src.is_some() {
            flags |= DWM_TNP_RECTSOURCE;
        }
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: flags,
            rcDestination: to_rect(dest),
            rcSource: src.map(to_rect).unwrap_or_default(),
            opacity: alpha,
            fVisible: BOOL((alpha > 0 && !r.is_empty()) as i32),
            fSourceClientAreaOnly: BOOL(0),
        };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(th.id, &p);
        }
    }
}

/// Update the thumbnails and redraw; at the end of the closing zoom, hide.
fn render(st: &mut State) {
    let t = present_time();
    sync_thumbs(st);
    place_thumbs(st, t);
    let spec = st.style.spec;
    let cards_done = st.card_anim.values().all(|a| a.at(&spec, t).3);
    let wins_done: HashSet<u64> = st
        .win_anim
        .iter()
        .filter(|(_, a)| a.at(&spec, t).3)
        .map(|(w, _)| *w)
        .collect();
    let all_done = cards_done && wins_done.len() == st.win_anim.len();
    // Landed: back in their card's place in the z-order.
    let before = st.flying.len();
    st.flying.retain(|w| !wins_done.contains(w));
    if st.flying.len() != before {
        sync_thumbs(st);
        place_thumbs(st, t);
    }
    if let Phase::Closing(_) = st.phase {
        if all_done {
            teardown(st, true);
            return;
        }
    }
    st.animating = !all_done;
    paint(st, t);
}

/// Hide (giving the focus to the chosen window first if `focus`), then forget the thumbnails:
/// in that order, no frame ever shows the overview without its miniatures.
fn teardown(st: &mut State, focus: bool) {
    st.shown = false;
    st.animating = false;
    st.drag = None;
    st.press = None;
    let after = st.focus_after.take();
    unsafe {
        // Focused while the overview still covers everything: Windows never activates another
        // window in between.
        if let Some(w) = after.filter(|_| focus) {
            crate::win::focus_window(w);
        }
        let _ = ShowWindow(st.hwnd, SW_HIDE);
    }
    for t in st.thumbs.drain(..) {
        if t.id != 0 {
            unsafe {
                let _ = DwmUnregisterThumbnail(t.id);
            }
        }
    }
}

/// Start zooming into card `ws` (then hide).
fn close(st: &mut State, ws: i32) {
    if st.drag.take().is_some() {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
    st.press = None;
    st.hover = None;
    st.phase = Phase::Closing(ws);
    if !st.cards.iter().any(|c| c.ws == ws) {
        st.phase = Phase::Closing(active_ws(st));
    }
    retarget(st, Instant::now(), false, false);
    render(st);
}

/// Show card `i`.
fn choose(st: &mut State, i: usize) {
    let Some(c) = st.cards.get(i).copied() else { return };
    if c.ws == active_ws(st) {
        emit(Event::Dismissed);
    } else {
        emit(Event::Workspace {
            monitor: st.model.monitor,
            index: i + 1,
        });
    }
    close(st, c.ws);
}

// ── Input ────────────────────────────────────────────────────────────────────────────────────

fn card_at(st: &State, x: i32, y: i32) -> Option<usize> {
    let s = scale(st);
    // The label below a card belongs to it too.
    let below = (34.0 * s) as i32;
    st.cards
        .iter()
        .position(|c| Rect::new(c.rect.x, c.rect.y, c.rect.w, c.rect.h + below).contains(x, y))
}

fn window_at(st: &State, x: i32, y: i32) -> Option<u64> {
    let c = st.cards.get(card_at(st, x, y)?)?;
    let ws = st.model.workspaces.iter().find(|w| w.id == c.ws)?;
    ws.windows
        .iter()
        .rev()
        .find(|(_, r)| map(*r, c.rect, st.model.area).contains(x, y))
        .map(|(w, _)| *w)
}

fn on_mouse_move(st: &mut State, x: i32, y: i32) {
    if st.phase != Phase::Open {
        return;
    }
    let s = scale(st);
    if st.drag.is_none() {
        if let Some(p) = &st.press {
            let thr = (6.0 * s) as i32;
            if let (Some(w), true) = (p.win, (x - p.at.0).abs() > thr || (y - p.at.1).abs() > thr) {
                if let Some((r, _)) = shown_window(st, w, Instant::now()) {
                    st.drag = Some(Drag {
                        win: w,
                        grab: (p.at.0 - r.x, p.at.1 - r.y),
                        rect: r,
                    });
                    st.hover = None;
                    unsafe {
                        SetCapture(st.hwnd);
                    }
                }
            }
        }
    }
    if let Some(d) = &mut st.drag {
        d.rect = Rect::new(x - d.grab.0, y - d.grab.1, d.rect.w, d.rect.h);
        if let Some(i) = card_at(st, x, y) {
            st.sel = i;
        }
        render(st);
        return;
    }
    let hover = window_at(st, x, y);
    let sel = card_at(st, x, y).unwrap_or(st.sel);
    // Windows reports a "move" when the overview appears under the cursor: not a real one.
    if st.last_mouse.replace((x, y)).is_none_or(|p| p == (x, y)) {
        return;
    }
    if hover != st.hover || sel != st.sel {
        let lift = hover != st.hover;
        st.hover = hover;
        st.sel = sel;
        if lift {
            retarget(st, Instant::now(), false, true);
        }
        render(st);
    }
}

fn on_left_up(st: &mut State, x: i32, y: i32) {
    let press = st.press.take();
    if st.phase != Phase::Open {
        return;
    }
    if let Some(d) = st.drag.take() {
        unsafe {
            let _ = ReleaseCapture();
        }
        let from = st.win_card.get(&d.win).copied();
        let target = card_at(st, x, y).and_then(|i| st.cards.get(i).copied());
        // Flies from where it was dropped: to its new card once the app moved it, else back.
        if let Some(a) = st.win_anim.get_mut(&d.win) {
            *a = Anim {
                from: d.rect,
                to: a.to,
                af: 1.0,
                at: a.at,
                start: Instant::now(),
                quick: false,
            };
        }
        if let Some(c) = target.filter(|c| Some(c.ws) != from) {
            emit(Event::Send {
                win: d.win,
                ws: (c.ws != NEW).then_some(c.ws),
                monitor: st.model.monitor,
            });
        }
        st.hover = None;
        retarget(st, Instant::now(), false, false);
        render(st);
        return;
    }
    let Some(p) = press else { return };
    match (p.win, window_at(st, x, y)) {
        (Some(a), Some(b)) if a == b => {
            emit(Event::Focus(a));
            let ws = st.win_card.get(&a).copied().unwrap_or(active_ws(st));
            close(st, ws);
        }
        _ => match (p.card, card_at(st, x, y)) {
            (Some(a), Some(b)) if a == b => choose(st, a),
            (None, None) => {
                emit(Event::Dismissed);
                let active = active_ws(st);
                close(st, active);
            }
            _ => {}
        },
    }
}

fn on_key(st: &mut State, vk: u32) -> bool {
    const VK_TAB: u32 = 0x09;
    const VK_RETURN: u32 = 0x0D;
    const VK_ESCAPE: u32 = 0x1B;
    const VK_SPACE: u32 = 0x20;
    const VK_LEFT: u32 = 0x25;
    const VK_UP: u32 = 0x26;
    const VK_RIGHT: u32 = 0x27;
    const VK_DOWN: u32 = 0x28;
    const VK_DELETE: u32 = 0x2E;
    if st.phase != Phase::Open {
        return true;
    }
    let n = st.cards.len().max(1);
    let cols = st.cols.max(1);
    let sel = st.sel.min(n - 1);
    let moved = match vk {
        VK_ESCAPE => {
            emit(Event::Dismissed);
            let active = active_ws(st);
            close(st, active);
            return true;
        }
        VK_RETURN | VK_SPACE => {
            choose(st, sel);
            return true;
        }
        VK_DELETE => {
            if let Some(w) = st.hover {
                emit(Event::Close(w));
            }
            return true;
        }
        // 1..9 (top row and numeric keypad): that card.
        0x31..=0x39 | 0x61..=0x69 => {
            let i = (vk - if vk >= 0x61 { 0x61 } else { 0x31 }) as usize;
            if i < n {
                choose(st, i);
            }
            return true;
        }
        VK_LEFT => sel.saturating_sub(1),
        VK_RIGHT => (sel + 1).min(n - 1),
        VK_UP => {
            if sel >= cols {
                sel - cols
            } else {
                sel
            }
        }
        VK_DOWN => {
            if sel + cols < n {
                sel + cols
            } else {
                sel
            }
        }
        VK_TAB => {
            if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 {
                (sel + n - 1) % n
            } else {
                (sel + 1) % n
            }
        }
        _ => return false,
    };
    if moved != st.sel {
        st.sel = moved;
        render(st);
    }
    true
}

fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Client coordinates -> screen coordinates.
    let screen = |lp: LPARAM| {
        let (x, y) = lparam_xy(lp);
        with(|st| (x + st.model.area.x, y + st.model.area.y)).unwrap_or((x, y))
    };
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            with(|st| {
                if st.shown {
                    paint(st, present_time());
                }
            });
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if with(|st| on_key(st, wp.0 as u32)).unwrap_or(false) {
                LRESULT(0)
            } else {
                DefWindowProcW(h, msg, wp, lp)
            }
        }
        WM_CHAR | WM_SYSCHAR => LRESULT(0),
        WM_MOUSEMOVE => {
            let (x, y) = screen(lp);
            with(|st| on_mouse_move(st, x, y));
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = screen(lp);
            with(|st| {
                if st.phase == Phase::Open {
                    st.press = Some(Press {
                        at: (x, y),
                        win: window_at(st, x, y),
                        card: card_at(st, x, y),
                    });
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = screen(lp);
            with(|st| on_left_up(st, x, y));
            LRESULT(0)
        }
        WM_MBUTTONUP => {
            let (x, y) = screen(lp);
            with(|st| {
                if st.phase == Phase::Open {
                    if let Some(w) = window_at(st, x, y) {
                        emit(Event::Close(w));
                    }
                }
            });
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            // Capture taken away (not by us letting go): the dragged window goes back.
            with(|st| {
                if let Some(d) = st.drag.take() {
                    if let Some(a) = st.win_anim.get_mut(&d.win) {
                        *a = Anim {
                            from: d.rect,
                            to: a.to,
                            af: 1.0,
                            at: a.at,
                            start: Instant::now(),
                            quick: false,
                        };
                    }
                    retarget(st, Instant::now(), false, false);
                    render(st);
                }
            });
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Not from inside this message (the state may be borrowed): a moment later.
                let _ = PostMessageW(Some(h), WM_OV_INACTIVE, WPARAM(0), LPARAM(0));
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_OV_INACTIVE => {
            // Another window took the foreground (Alt+Tab, a notification...): leave quietly.
            if GetForegroundWindow() != h {
                with(|st| {
                    if st.shown && st.phase == Phase::Open {
                        let active = active_ws(st);
                        close(st, active);
                    }
                });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            dismiss();
            LRESULT(0)
        }
        // New wallpaper, monitors changed: capture the desktop again at the next opening.
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            const SPI_SETDESKWALLPAPER: usize = 0x0014;
            if msg != WM_SETTINGCHANGE || wp.0 == SPI_SETDESKWALLPAPER {
                with(|st| st.desk_stale = true);
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

// ── Windows ──────────────────────────────────────────────────────────────────────────────────

fn create_window() -> Option<HWND> {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
    let h = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("Wixen-Shell overview"),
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
    // Shown and hidden at once: no Windows fade.
    crate::win::set_transitions_disabled(Win::from_hwnd(h), true);
    Some(h)
}

unsafe fn dwm_set<T>(h: HWND, attr: i32, v: &T) {
    let _ = DwmSetWindowAttribute(
        h,
        DWMWINDOWATTRIBUTE(attr),
        v as *const T as *const c_void,
        std::mem::size_of::<T>() as u32,
    );
}

/// Dark, square, borderless; acrylic behind (or a plain backdrop).
unsafe fn style_window(h: HWND, blur: bool) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE: i32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
    const DWMWA_BORDER_COLOR: i32 = 34;
    const DWMWA_SYSTEMBACKDROP_TYPE: i32 = 38;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    dwm_set(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &1u32);
    dwm_set(h, DWMWA_WINDOW_CORNER_PREFERENCE, &1u32);
    dwm_set(h, DWMWA_BORDER_COLOR, &DWMWA_COLOR_NONE);
    dwm_set(h, DWMWA_SYSTEMBACKDROP_TYPE, &(if blur { 3u32 } else { 1u32 }));
    let m = if blur {
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    } else {
        MARGINS::default()
    };
    let _ = DwmExtendFrameIntoClientArea(h, &m);
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────────

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn make_gfx(font: &str, scale: f32) -> Option<Gfx> {
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let fmt = |family: &str, weight: DWRITE_FONT_WEIGHT, size: f32| -> Option<IDWriteTextFormat> {
            let fam = wide(family);
            let f = dw
                .CreateTextFormat(
                    PCWSTR(fam.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * scale,
                    w!(""),
                )
                .ok()?;
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(sign) = dw.CreateEllipsisTrimmingSign(&f) {
                let t = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = f.SetTrimming(&t, &sign);
            }
            Some(f)
        };
        Some(Gfx {
            scale,
            font: font.to_string(),
            label: fmt(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 13.5)?,
            sub: fmt(font, DWRITE_FONT_WEIGHT_NORMAL, 12.5)?,
            glyph: fmt("Segoe Fluent Icons", DWRITE_FONT_WEIGHT_NORMAL, 30.0)?,
            d2d,
            dw,
        })
    }
}

fn ensure_target(st: &mut State) -> Option<ID2D1HwndRenderTarget> {
    let scale = scale(st);
    if st
        .gfx
        .as_ref()
        .is_none_or(|g| g.scale != scale || g.font != st.style.bar.font)
    {
        st.gfx = make_gfx(&st.style.bar.font, scale);
        st.target = None;
    }
    let g = st.gfx.as_ref()?;
    let size = D2D_SIZE_U {
        width: st.size.0.max(1) as u32,
        height: st.size.1.max(1) as u32,
    };
    if st.target.is_none() {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: st.hwnd,
            pixelSize: size,
            presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
        };
        st.target = unsafe { g.d2d.CreateHwndRenderTarget(&props, &hprops).ok() };
        // The desktop bitmap belonged to the old target: captured again.
        if st.desk.as_ref().is_some_and(|d| d.pixels.is_none()) {
            st.desk = None;
            st.desk_stale = true;
        }
    } else if let Some(t) = &st.target {
        let cur = unsafe { t.GetPixelSize() };
        if cur.width != size.width || cur.height != size.height {
            let _ = unsafe { t.Resize(&size) };
        }
    }
    st.target.clone()
}

struct Painter<'a> {
    rt: ID2D1RenderTarget,
    g: &'a Gfx,
}

impl Painter<'_> {
    fn brush(&self, rgb: u32, a: f32) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.rt.CreateSolidColorBrush(&color(rgb, a), None).ok() }
    }

    fn fill(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        if a <= 0.0 {
            return;
        }
        if let Some(b) = self.brush(rgb, a) {
            unsafe {
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &b,
                )
            };
        }
    }

    fn stroke(&self, r: D2D_RECT_F, radius: f32, width: f32, rgb: u32, a: f32) {
        if a <= 0.0 {
            return;
        }
        if let Some(b) = self.brush(rgb, a) {
            unsafe {
                self.rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &b,
                    width,
                    None,
                )
            };
        }
    }

    fn layout(&self, s: &str, fmt: &IDWriteTextFormat, max_w: f32) -> Option<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        let t: Vec<u16> = s.encode_utf16().collect();
        let l = unsafe { self.g.dw.CreateTextLayout(&t, fmt, max_w.max(1.0), 1000.0).ok()? };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = l.GetMetrics(&mut m);
        }
        Some((l, m))
    }

    fn text(&self, l: &IDWriteTextLayout, x: f32, y: f32, rgb: u32, a: f32) {
        if a <= 0.0 {
            return;
        }
        if let Some(b) = self.brush(rgb, a) {
            unsafe {
                self.rt.DrawTextLayout(
                    Vector2 {
                        X: x.round(),
                        Y: y.round(),
                    },
                    l,
                    &b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                )
            };
        }
    }
}

fn rf(r: Rect, full: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: (r.x - full.x) as f32,
        top: (r.y - full.y) as f32,
        right: (r.right() - full.x) as f32,
        bottom: (r.bottom() - full.y) as f32,
    }
}

fn grow(r: D2D_RECT_F, by: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left - by,
        top: r.top - by,
        right: r.right + by,
        bottom: r.bottom + by,
    }
}

fn paint(st: &mut State, t: Instant) {
    let Some(target) = ensure_target(st) else { return };
    let rt: ID2D1RenderTarget = target.clone().into();
    let desk = desk_bitmap(st, &rt);
    let Some(g) = st.gfx.take() else { return };
    let ok = unsafe { draw(st, &rt, &g, t, desk.as_ref()) };
    st.gfx = Some(g);
    if !ok {
        // Device lost (sleep, driver update): recreated at the next frame.
        st.target = None;
        st.animating = true;
    }
}

/// Returns false when the device was lost.
unsafe fn draw(st: &State, rt: &ID2D1RenderTarget, g: &Gfx, t: Instant, desk: Option<&ID2D1Bitmap>) -> bool {
    let s = g.scale;
    let c = &st.style.bar;
    let full = st.model.area;
    let p = Painter { rt: rt.clone(), g };
    let (w, h) = (full.w as f32, full.h as f32);
    let cards = shown_cards(st, t);
    // Labels and hints fade in with the zoom out, and out with the zoom in.
    let top = match st.phase {
        Phase::Closing(c) => c,
        Phase::Open => active_ws(st),
    };
    let e = cards
        .iter()
        .find(|x| x.0.ws == top)
        .map(|x| x.3.clamp(0.0, 1.0) as f32)
        .unwrap_or(1.0);
    let ui = if st.phase == Phase::Open { e } else { 1.0 - e };
    let active = active_ws(st);

    rt.BeginDraw();
    rt.Clear(Some(&D2D1_COLOR_F {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    }));
    p.fill(
        D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: w,
            bottom: h,
        },
        0.0,
        c.background,
        if st.style.blur { 0.55 } else { 0.97 },
    );

    // The card zooming in (or out) is drawn last, above the others.
    let mut order: Vec<usize> = (0..cards.len()).filter(|i| cards[*i].0.ws != top).collect();
    order.extend((0..cards.len()).filter(|i| cards[*i].0.ws == top));

    let radius = 8.0 * s;
    for i in order {
        let (card, r, a, e, _) = cards[i];
        let rr = rf(r, full);
        let zooming = st.phase == Phase::Closing(card.ws);
        // Square corners once it covers the screen (it then gives way to the real one).
        let fill = ((full.w - r.w) as f32 / (full.w as f32 * 0.3)).clamp(0.0, 1.0);
        let cr = radius * fill;
        // Soft shadow (only its edge shows around the miniature).
        if !zooming {
            for k in 1..=4 {
                p.fill(
                    grow(rr, k as f32 * 3.0 * s),
                    cr + k as f32 * 3.0 * s,
                    0x000000,
                    0.07 * a * fill,
                );
            }
        }
        let la = a * if zooming { ui } else { 1.0 };
        // Wallpaper opacity: the new-workspace card gets one only when it is chosen.
        let wall = if card.ws == NEW {
            if zooming {
                a * e.clamp(0.0, 1.0) as f32
            } else {
                0.0
            }
        } else {
            a
        };
        if card.ws == NEW {
            // "New workspace": an empty frame with a plus.
            p.fill(rr, radius, c.text, 0.05 * a);
            p.stroke(grow(rr, -0.5 * s), radius, 1.5 * s, c.text, 0.22 * a);
            if let Some((l, m)) = p.layout("\u{E710}", &g.glyph, r.w as f32) {
                p.text(
                    &l,
                    rr.left + (rr.right - rr.left - m.width) / 2.0,
                    rr.top + (rr.bottom - rr.top - m.height) / 2.0,
                    c.dim,
                    la,
                );
            }
        } else if desk.is_none() {
            p.fill(rr, radius, 0x000000, 0.5 * a);
        }
        if let (Some(bmp), Some(d)) = (desk, st.desk.as_ref()) {
            if wall > 0.0 {
                // The monitor's part of the captured desktop, scaled into the card.
                if let Ok(brush) = rt.CreateBitmapBrush(bmp, None, None) {
                    let (sx, sy) = (
                        (rr.right - rr.left) / full.w as f32,
                        (rr.bottom - rr.top) / full.h as f32,
                    );
                    let (ox, oy) = ((full.x - d.rect.x) as f32, (full.y - d.rect.y) as f32);
                    brush.SetTransform(&windows_numerics::Matrix3x2 {
                        M11: sx,
                        M12: 0.0,
                        M21: 0.0,
                        M22: sy,
                        M31: rr.left - ox * sx,
                        M32: rr.top - oy * sy,
                    });
                    brush.SetOpacity(wall);
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: rr,
                            radiusX: cr,
                            radiusY: cr,
                        },
                        &brush,
                    );
                }
            }
        }
        // Rings: the selected card (keyboard, hover, drop target), and the shown workspace.
        if st.phase == Phase::Open {
            if i == st.sel {
                p.stroke(grow(rr, 5.0 * s), radius + 4.0 * s, 3.0 * s, c.accent, a);
            } else if card.ws == active {
                p.stroke(grow(rr, 4.0 * s), radius + 3.0 * s, 1.5 * s, c.accent, 0.55 * a);
            }
        }
        // Label below: "Espace N · n fenêtres".
        let (title, sub) = if card.ws == NEW {
            ("Nouvel espace".to_string(), String::new())
        } else {
            let n = st
                .model
                .workspaces
                .iter()
                .find(|x| x.id == card.ws)
                .map(|x| x.windows.len())
                .unwrap_or(0);
            let sub = match n {
                0 => "vide".to_string(),
                1 => "1 fenêtre".to_string(),
                n => format!("{n} fenêtres"),
            };
            (format!("Espace {}", i + 1), sub)
        };
        let ly = rr.bottom + 12.0 * s;
        let max_w = (rr.right - rr.left).max(40.0 * s);
        let tl = p.layout(&title, &g.label, max_w);
        let sl = (!sub.is_empty())
            .then(|| p.layout(&format!("  ·  {sub}"), &g.sub, max_w))
            .flatten();
        let tw = tl.as_ref().map(|x| x.1.width).unwrap_or(0.0) + sl.as_ref().map(|x| x.1.width).unwrap_or(0.0);
        let mut x = rr.left + ((rr.right - rr.left) - tw) / 2.0;
        if let Some((l, m)) = &tl {
            let col = if card.ws == active { c.accent } else { c.text };
            p.text(l, x, ly, col, la);
            x += m.width;
            if let Some((sl, sm)) = &sl {
                p.text(sl, x, ly + (m.height - sm.height) / 2.0, c.dim, la);
            }
        }
    }

    // Hints at the bottom.
    let hint =
        "Clic : afficher  ·  Glisser une fenêtre : la déplacer  ·  Clic molette / Suppr : fermer  ·  Échap : revenir";
    if let Some((l, m)) = p.layout(hint, &g.sub, w - 40.0 * s) {
        p.text(&l, (w - m.width) / 2.0, h - 26.0 * s - m.height, c.dim, ui);
    }
    rt.EndDraw(None, None).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_fits_and_keeps_proportions() {
        let full = Rect::new(-1920, 0, 1920, 1080);
        for n in 1..=12 {
            let (rects, cols) = grid(full, n, 1.0);
            assert_eq!(rects.len(), n);
            assert!(cols >= 1 && cols <= n);
            for (i, r) in rects.iter().enumerate() {
                assert!(
                    r.x >= full.x && r.right() <= full.right() && r.y >= full.y && r.bottom() <= full.bottom(),
                    "n={n} {r:?}"
                );
                assert!(((r.w as f32 / r.h as f32) - 16.0 / 9.0).abs() < 0.05, "n={n} {r:?}");
                for o in &rects[i + 1..] {
                    assert!(!r.intersects(o), "n={n} {r:?} {o:?}");
                }
            }
        }
    }

    #[test]
    fn map_scales_into_the_card() {
        let full = Rect::new(1920, 0, 1920, 1080);
        let card = Rect::new(2000, 100, 480, 270);
        assert_eq!(map(full, card, full), card);
        assert_eq!(
            map(Rect::new(1920 + 960, 540, 960, 540), card, full),
            Rect::new(2240, 235, 240, 135)
        );
    }
}
