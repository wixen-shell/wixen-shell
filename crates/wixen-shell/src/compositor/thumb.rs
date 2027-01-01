//! Backend based on DWM thumbnails: zero-copy live window images composed by DWM itself.
//!
//! The overlay is an opaque, topmost, non-activating popup covering a monitor's work area.
//! While visible it shows the wallpaper plus every window of that area as thumbnails,
//! so the real windows can be moved/resized underneath without the user seeing the relayout.
//! It lets the mouse through (layered + transparent): the real windows are already at their
//! final place, so a click during an animation reaches the window that ends up there.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, Once, PoisonError};

use anyhow::{Context, Result};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::{Insets, Rect};

use super::ghost::{edge, FOOT, STRIP};
use crate::sys::win::{to_rect, Win};

const CLASS: windows::core::PCWSTR = w!("WixenOverlay");

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: CLASS,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// The thumbnails the overlays draw, and of which window each (for `hidden`).
static DRAWN: Mutex<Vec<(Win, isize)>> = Mutex::new(Vec::new());
/// How many times `hidden` took some off the screen.
static HIDDEN: AtomicU32 = AtomicU32::new(0);

fn with_drawn<R>(f: impl FnOnce(&mut Vec<(Win, isize)>) -> R) -> R {
    f(&mut DRAWN.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Whether Windows has no image of `w` left: hidden by its application, as when it closes. (It keeps
/// the last one of a minimized window.) Its thumbnail becomes the icon of the application on a grey
/// background.
pub fn no_image(w: Win) -> bool {
    !w.is_visible() && !w.is_minimized()
}

/// `w` was just hidden: the overlays no longer draw it (see `no_image`), from now on. For the thread that
/// learns it first: the main loop may be a few images late.
pub fn hidden(w: Win) {
    if !no_image(w) {
        return;
    }
    with_drawn(|drawn| {
        for (_, id) in drawn.iter().filter(|d| d.0 == w) {
            let _ = unsafe { DwmUpdateThumbnailProperties(*id, &props(Shown::default())) };
            HIDDEN.fetch_add(1, Ordering::Relaxed);
        }
    });
}

/// What a thumbnail shows: this part of its window (none: all of it), where, at which opacity.
type Shown = (Option<Rect>, Rect, u8);

struct Piece {
    id: isize,
    last: Shown,
}

struct Thumb {
    /// The window, then what is drawn right above it (`Over`), empty if not there: in one piece, or
    /// in those of `pieces`.
    drawn: [Vec<Piece>; 3],
    /// Size of the window at the last frame (`Over::true_size`).
    size: (i32, i32),
    /// See `ghost::edge`.
    edge: i32,
    /// Invisible borders of the source window (window rect -> visible frame).
    inset: Insets,
    /// `HIDDEN` when it was last placed.
    hidden: u32,
}

/// Drawn right above a window, at its place.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Over {
    /// Its picture from before it changed size: this part of a ghost window (`ghost::freeze`). At its
    /// true size whatever that of the window on the way, never stretched: see `pieces`.
    pub kept: Option<(Win, Rect)>,
    /// Its dim veil (`dim_inactive`).
    pub veil: Option<Win>,
    /// Whether the window is not stretched either (it has such a picture).
    pub true_size: bool,
}

pub struct ThumbOverlay {
    hwnd: HWND,
    /// Screen rect covered by the overlay.
    area: Rect,
    /// No wallpaper nor black behind the windows: what is under the overlay shows.
    clear: bool,
    /// The desktop, the wallpaper coming in over it, and the wallpapers' button on it.
    bg: Vec<isize>,
    thumbs: Vec<Thumb>,
    wins: Vec<(Win, Over)>,
    visible: bool,
}

fn props((part, dest, opacity): Shown) -> DWM_THUMBNAIL_PROPERTIES {
    let source = if part.is_some() { DWM_TNP_RECTSOURCE } else { 0 };
    DWM_THUMBNAIL_PROPERTIES {
        dwFlags: source | DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: to_rect(dest),
        rcSource: to_rect(part.unwrap_or_default()),
        opacity,
        fVisible: BOOL((opacity > 0) as i32),
        fSourceClientAreaOnly: BOOL(0),
    }
}

const PIECES: usize = 11;
/// Those of `pieces` that show the background.
const BACKGROUNDS: [usize; 5] = [0, 1, 2, 3, 5];

/// A picture (`part` of its window) drawn at its true size in `frame`, smaller or larger, as a window
/// being resized that its application does not draw again: the pieces to cut it into, and where they
/// go. What it holds stays at the top left, cut or followed by its background; its buttons, its right
/// edge (`edge`) and its bottom corners stay at those of the frame. The background is that of the
/// edges of its picture from before (`kept`: see `ghost::STRIP`), made longer, never smaller: Windows
/// would blur all of the picture. (Not a line of them: until it is found, for an image or two, the edges
/// go on as they are.) A picture (not `live`) fades out: its pieces do not overlap.
fn pieces(part: Rect, kept: Rect, frame: Rect, edge: i32, live: bool) -> [(Rect, Rect); PIECES] {
    // Along an axis: what stays at the edge (0: same size, nothing to cut), and what is left before it.
    let cut = |of: i32, to: i32, edge: i32| if of == to { (0, of) } else { (edge, of.min(to) - edge) };
    let (right, w) = cut(part.w, frame.w, edge);
    let (buttons, title_w) = cut(part.w, frame.w, 8 * edge);
    let (bottom, h) = cut(part.h, frame.h, edge / 2);
    let (title, corner) = (2 * edge, right.max(bottom));
    // Taller, it goes on over the background below, down to the last line of a status bar.
    let content_h = h - title + (frame.h - bottom - h).min(bottom / 2);
    // (A picture from before may be less high, or less wide.)
    let side_h = content_h.min(kept.h - title);
    let below_y = (title + content_h).min(kept.h);
    let below = frame.h - bottom - below_y;
    let across = (kept.w - edge).max(1);
    let below_w = w.min(across);
    let (rows, line, room) = (below.min(FOOT / 2), frame.w - bottom - corner, frame.w - right - w);
    // The window itself is cut from its corner on (what is over it hides its buttons there): cut from
    // lower down, some of what it holds (an image, in an application of Windows) is drawn as much too low.
    let top = if live { 0 } else { title };
    let content = (0, top, w, title + content_h - top);
    let at = |(x, y, w, h), r: Rect| Rect::new(r.x + x, r.y + y, w, h);
    let foot = |x: i32, y: i32, w: i32, h: i32| at((x, kept.h + y, w, h), kept);
    let side = |x: i32, y: i32, w: i32, h: i32| at((kept.w + x, y, w, h), kept);
    let own = |x: i32, y: i32, w: i32, h: i32| at((x, y, w, h), part);
    [
        (foot(0, 0, below_w, rows), (0, below_y, below_w, below)),
        (
            foot(below_w - 1, 0, 1, rows),
            (below_w, below_y, frame.w - below_w, below),
        ),
        (
            foot(0, FOOT - bottom, line.min(across), bottom),
            (bottom, frame.h - bottom, line, bottom),
        ),
        (side(0, title, room.min(STRIP), side_h), (w, title, room, side_h)),
        (at(content, part), content),
        (
            side(STRIP / 2, 0, 1, title),
            (title_w, 0, frame.w - buttons - title_w, title),
        ),
        (own(0, 0, title_w, top), (0, 0, title_w, top)),
        (
            own(part.w - buttons, 0, buttons, title),
            (frame.w - buttons, 0, buttons, title),
        ),
        (
            own(part.w - right, title, right, content_h),
            (frame.w - right, title, right, content_h),
        ),
        (
            own(0, part.h - bottom, bottom, bottom),
            (0, frame.h - bottom, bottom, bottom),
        ),
        (
            own(part.w - corner, part.h - bottom, corner, bottom),
            (frame.w - corner, frame.h - bottom, corner, bottom),
        ),
    ]
    .map(|(from, to)| (from, at(to, frame)))
}

/// Nothing was ever drawn in `w` (`id`: its thumbnail): a layered window Windows does not show, such
/// as the one Tauri and winit applications get their events with. Its thumbnail would be a white
/// placeholder, of its own size. (Minimized, a window has not the size of its thumbnail either.)
fn never_painted(id: isize, w: Win) -> bool {
    if !w.ex_style().contains(WS_EX_LAYERED)
        || w.is_minimized()
        || unsafe { GetLayeredWindowAttributes(w.hwnd(), None, None, None) }.is_ok()
    {
        return false;
    }
    let r = w.window_rect();
    unsafe { DwmQueryThumbnailSourceSize(id) }.is_ok_and(|s| (s.cx, s.cy) != (r.w, r.h))
}

/// Each window of `scene`, with what is drawn over it.
fn listed<'a>(scene: &'a [(Win, Rect)], over: &'a [Over]) -> impl Iterator<Item = (Win, Over)> + 'a {
    let over = |i: usize| over.get(i).copied().unwrap_or_default();
    scene.iter().enumerate().map(move |(i, (w, _))| (*w, over(i)))
}

impl ThumbOverlay {
    pub fn new(area: Rect, clear: bool) -> Result<Self> {
        register_class();
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let hwnd = unsafe {
            CreateWindowExW(
                if clear { ex | WS_EX_NOREDIRECTIONBITMAP } else { ex },
                CLASS,
                w!("Wixen-Shell overlay"),
                WS_POPUP,
                area.x,
                area.y,
                area.w,
                area.h,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )
        }
        .context("CreateWindowExW(overlay)")?;
        // Layered (needed for the click-through) but fully opaque.
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
        }
        crate::sys::win::never_fullscreen(Win::from_hwnd(hwnd));
        Ok(Self {
            hwnd,
            area,
            clear,
            bg: Vec::new(),
            thumbs: Vec::new(),
            wins: Vec::new(),
            visible: false,
        })
    }

    pub fn hwnd(&self) -> Win {
        Win::from_hwnd(self.hwnd)
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    /// Cover `area` from the next `show` on (hidden, after `end`).
    pub fn set_area(&mut self, area: Rect) {
        self.area = area;
    }

    /// Show the wallpaper plus `scene` (bottom-to-top, screen-space window rects); `over[i]` is
    /// what is drawn over item i, `alphas[i]` their opacities. Safe to call while visible: what
    /// was drawn goes once the new thumbnails are all in place over it, and an unchanged list
    /// only updates them.
    pub fn begin(&mut self, scene: &[(Win, Rect)], over: &[Over], alphas: &[[u8; 3]]) -> Result<()> {
        if self.has(scene, over) && (!self.bg.is_empty() || self.clear) {
            self.place(scene, alphas);
            return Ok(());
        }
        let old_thumbs = std::mem::take(&mut self.thumbs);
        let old_bg = std::mem::take(&mut self.bg);
        self.wins = listed(scene, over).collect();
        unsafe {
            let progman = FindWindowW(w!("Progman"), None).ok().map(Win::from_hwnd);
            let on_it = [crate::ui::scene::window(), crate::ui::corner::window()];
            let desktop = progman.into_iter().chain(on_it.into_iter().flatten());
            for desk in desktop.filter(|_| !self.clear) {
                let pr = desk.window_rect();
                let shown = pr.intersection(&self.area);
                // (The button, on another monitor.)
                if shown.is_empty() {
                    continue;
                }
                if let Ok(id) = DwmRegisterThumbnail(self.hwnd, desk.hwnd()) {
                    let p = DWM_THUMBNAIL_PROPERTIES {
                        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                        rcDestination: to_rect(shown.translate(-self.area.x, -self.area.y)),
                        rcSource: to_rect(shown.translate(-pr.x, -pr.y)),
                        opacity: 255,
                        fVisible: BOOL(0),
                        fSourceClientAreaOnly: BOOL(0),
                    };
                    let _ = DwmUpdateThumbnailProperties(id, &p);
                    self.bg.push(id);
                }
            }
            for (w, over) in &self.wins {
                let register = |w: Win, n: usize| -> Vec<Piece> {
                    let ids = (0..n).filter_map(|i| {
                        // In pieces, its background is that of its picture kept.
                        let background = n > 1 && BACKGROUNDS.contains(&i);
                        let w = over.kept.filter(|_| background).map_or(w, |k| k.0);
                        DwmRegisterThumbnail(self.hwnd, w.hwnd())
                            .inspect(|id| with_drawn(|drawn| drawn.push((w, *id))))
                            .inspect_err(|e| tracing::debug!("DwmRegisterThumbnail({w:?}) failed: {e}"))
                            .ok()
                    });
                    ids.map(|id| Piece {
                        id,
                        last: Default::default(),
                    })
                    .collect()
                };
                let n = if over.true_size { PIECES } else { 1 };
                // Registration order = z-order: what is over a window goes right above it.
                let mut window = register(*w, n);
                match window.last() {
                    Some(own) if window.len() == n && !never_painted(own.id, *w) => {
                        if tracing::enabled!(tracing::Level::TRACE) {
                            if let Ok(sz) = DwmQueryThumbnailSourceSize(own.id) {
                                tracing::trace!(
                                    "thumb src {}x{} window={:?} '{}'",
                                    sz.cx,
                                    sz.cy,
                                    w.window_rect(),
                                    w.title()
                                );
                            }
                        }
                    }
                    // (Or it is gone.)
                    _ => unregister(window.drain(..)),
                }
                let kept = over.kept.map_or(Vec::new(), |(ghost, _)| register(ghost, PIECES));
                let veil = over.veil.map_or(Vec::new(), |veil| register(veil, 1));
                self.thumbs.push(Thumb {
                    drawn: [window, kept, veil],
                    size: (i32::MAX, i32::MAX),
                    edge: edge(*w),
                    inset: w.invisible_borders(),
                    hidden: 0,
                });
            }
            self.place(scene, alphas);
            // Only now: over what was drawn, the wallpaper would show alone until then.
            for id in &self.bg {
                let p = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_VISIBLE,
                    fVisible: BOOL(1),
                    ..Default::default()
                };
                let _ = DwmUpdateThumbnailProperties(*id, &p);
            }
            for id in old_bg {
                let _ = DwmUnregisterThumbnail(id);
            }
            unregister(old_thumbs.into_iter().flat_map(|t| t.drawn).flatten());
        }
        Ok(())
    }

    /// Whether the windows it shows are those of `scene`, in this order, with `over` over them.
    pub fn has(&self, scene: &[(Win, Rect)], over: &[Over]) -> bool {
        listed(scene, over).eq(self.wins.iter().copied())
    }

    fn place(&mut self, scene: &[(Win, Rect)], alphas: &[[u8; 3]]) {
        for (i, ((_, r), opacity)) in std::iter::zip(scene, alphas).enumerate() {
            self.set(i, *r, *opacity);
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Place scene item `i` (same order as `begin`), the window and what is over it at `opacity`.
    /// Returns whether that changes it.
    pub fn set(&mut self, i: usize, r: Rect, opacity: [u8; 3]) -> bool {
        let area = self.area;
        let (Some(t), Some((_, over))) = (self.thumbs.get_mut(i), self.wins.get(i)) else {
            return false;
        };
        // The thumbnail only contains the visible frame, not the invisible resize borders; so does
        // its picture kept, and its veil is a plain popup exactly the size of that frame.
        let dest = r.inset(t.inset).translate(-area.x, -area.y);
        let mut parts = [None, over.kept.map(|(_, part)| part), None];
        let kept = parts[1].unwrap_or_default();
        if let (true, Some(own)) = (over.true_size && opacity[0] > 0, t.drawn[0].last()) {
            let now = unsafe { DwmQueryThumbnailSourceSize(own.id) }.unwrap_or_default();
            // Windows draws a window at its new size one image later: what it has in both. (Not shown,
            // its invisible borders still count in where its parts are.)
            let (w, h) = (now.cx.min(t.size.0), now.cy.min(t.size.1));
            parts[0] = Some(Rect::new(t.inset.l, t.inset.t, w, h));
            t.size = (now.cx, now.cy);
        }
        // (One taken off by `hidden`, then shown again by its application: placed again.)
        let hidden = HIDDEN.load(Ordering::Relaxed);
        let again = std::mem::replace(&mut t.hidden, hidden) != hidden;
        let mut changed = false;
        for (i, ((drawn, part), opacity)) in std::iter::zip(std::iter::zip(&mut t.drawn, parts), opacity).enumerate() {
            let shown = match part {
                Some(part) => pieces(part, kept, dest, t.edge, i == 0).map(|(part, dest)| (Some(part), dest)),
                None => [(None, dest); PIECES],
            };
            for (piece, (part, dest)) in std::iter::zip(drawn, shown) {
                let shown = if opacity == 0 || dest.is_empty() {
                    Shown::default()
                } else {
                    (part, dest, opacity)
                };
                if piece.last != shown || again {
                    piece.last = shown;
                    let _ = unsafe { DwmUpdateThumbnailProperties(piece.id, &props(shown)) };
                    changed = true;
                }
            }
        }
        changed
    }

    /// `opacity` for item `i`, or one less (not seen) if it has it already: Windows draws it again.
    pub fn redrawn(&self, i: usize, opacity: u8) -> u8 {
        match self.thumbs.get(i).and_then(|t| t.drawn[0].first()) {
            Some(p) if p.last.2 == opacity => opacity.saturating_sub(1),
            _ => opacity,
        }
    }

    /// Show it right below window `after` (or `HWND_TOPMOST`).
    pub fn show(&mut self, after: HWND) {
        if self.visible {
            return;
        }
        self.visible = true;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(after),
                self.area.x,
                self.area.y,
                self.area.w,
                self.area.h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            // Windows composes a newly shown window only once it has painted: paint now, not
            // at the next turn of the message loop (two frames later, during which the windows
            // under it, such as a window just opened, would show).
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(self.hwnd);
        }
    }

    /// Put it right below window `after` (or `HWND_TOPMOST`).
    pub fn raise(&mut self, after: HWND) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Unregister all thumbnails.
    pub fn end(&mut self) {
        self.wins.clear();
        unsafe {
            for id in self.bg.drain(..) {
                let _ = DwmUnregisterThumbnail(id);
            }
        }
        unregister(self.thumbs.drain(..).flat_map(|t| t.drawn).flatten());
    }
}

fn unregister(pieces: impl Iterator<Item = Piece>) {
    for p in pieces {
        with_drawn(|drawn| drawn.retain(|d| d.1 != p.id));
        let _ = unsafe { DwmUnregisterThumbnail(p.id) };
    }
}

impl Drop for ThumbOverlay {
    fn drop(&mut self) {
        self.end();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::ghost;

    #[test]
    fn a_window_never_painted_is_not_drawn() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut ov = ThumbOverlay::new(r, false).unwrap();
        ov.show(HWND_TOPMOST);
        // Queried right after it is painted, as when a window closes.
        let painted = ghost::capture(ov.hwnd(), r, r.x, r.y).unwrap();
        let blank = unsafe {
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let style = WS_POPUP | WS_VISIBLE;
            CreateWindowExW(ex, CLASS, None, style, r.x, r.y, 16, 16, None, None, None, None)
        }
        .unwrap();
        let scene = [(painted, r), (Win::from_hwnd(blank), Rect::new(r.x, r.y, 16, 16))];
        ov.begin(&scene, &[], &[]).unwrap();
        let drawn: Vec<bool> = ov.thumbs.iter().map(|t| !t.drawn[0].is_empty()).collect();
        unsafe {
            let _ = DestroyWindow(painted.hwnd());
            let _ = DestroyWindow(blank);
        }
        assert_eq!(drawn, [true, false]);
    }

    #[test]
    fn a_picture_at_its_true_size_fills_a_frame_of_any_size() {
        let picture = Rect::new(500, 0, 800, 600);
        for (w, h) in [
            (800, 600),
            (1200, 600),
            (800, 900),
            (1200, 1700),
            (500, 400),
            (500, 900),
            (1200, 599),
            (803, 607),
        ] {
            // The background of a window is that of its picture from before, larger or not.
            let sizes = [(800, 600), (1900, 200), (300, 1000)].map(|(w, h)| (Rect::new(500, 0, w, h), true));
            for (kept, live) in sizes.into_iter().chain([(picture, false)]) {
                let frame = Rect::new(-40, 30, w, h);
                let cut = pieces(picture, kept, frame, 18, live);
                for (i, (from, to)) in cut.iter().enumerate().filter(|(_, (_, to))| !to.is_empty()) {
                    // (The pictures of other windows are next to it.) Only its background is made larger.
                    let source = match i {
                        0..3 => Rect::new(kept.x, kept.h, kept.w - 18, FOOT),
                        3 | 5 => Rect::new(kept.right(), 0, STRIP, kept.h),
                        _ => picture,
                    };
                    assert_eq!((from.intersection(&source), to.intersection(&frame)), (*from, *to));
                    assert!(
                        (from.w, from.h) == (to.w, to.h)
                            || BACKGROUNDS.contains(&i) && from.w <= to.w && from.h <= to.h,
                        "{from:?} in {w}x{h}"
                    );
                }
                let bad = (0..w * h).step_by(7).map(|i| (i % w, i / w)).find(|(x, y)| {
                    let times = cut
                        .iter()
                        .filter(|(_, to)| to.contains(frame.x + x, frame.y + y))
                        .count();
                    times == 0 || times > 1 && !live
                });
                assert_eq!(bad, None, "{w}x{h}");
                assert!(!live || (cut[4].0.x, cut[4].0.y) == (picture.x, picture.y));
            }
        }
    }

    #[test]
    fn an_item_drawn_again_changes_at_each_frame() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut ov = ThumbOverlay::new(r, false).unwrap();
        let shown = ThumbOverlay::new(r, false).unwrap();
        ov.begin(&[(shown.hwnd(), r)], &[], &[]).unwrap();
        assert!(ov.set(0, r, [255, 0, 0]));
        // (Placed again each time another test hides a window meanwhile: `HIDDEN`.)
        assert!((0..50).any(|_| !ov.set(0, r, [255, 0, 0])));
        for opacity in [254, 255, 254] {
            assert_eq!(ov.redrawn(0, 255), opacity);
            assert!(ov.set(0, r, [opacity, 0, 0]));
        }
    }
}
