//! A panel joined to the bar it opens under (`bar:joined_panels`): the bar seems to stretch down at
//! that place. The panel's sides leave the bar's lower edge by a curve (its ears), its lower corners
//! are round, and a single line goes around both.
//!
//! Two windows that each blur what is behind them do not match where they meet: a single one is
//! behind both, the [`Sheet`], with the blur, the colour and the line of the whole. The bar and the
//! panel show only their contents meanwhile. The compositor draws all of the sheet: it takes over
//! from the bar's own ground, and gives it back, within one image.
//!
//! The launcher comes out of the dock the same way (`launcher:joined_dock`, [`Ground`]), at the bottom of
//! the screen or on a side: a dock shorter than it grows to its size, out of a longer one it has ears.

use std::cell::Cell;

use windows::core::{implement, w, Error, Interface, Ref, Result, PCWSTR};
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl};
use windows::Win32::Foundation::{COLORREF, E_NOTIMPL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D_SIZE_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1Geometry, ID2D1GeometrySink, ID2D1PathGeometry1, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL,
    D2D1_SWEEP_DIRECTION, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Graphics::Direct2D::{IGeometrySource2DInterop, IGeometrySource2DInterop_Impl};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::{
    CompositionClip, CompositionGeometricClip, CompositionPath, CompositionPathGeometry, CompositionSpriteShape,
};
use windows_numerics::Vector2;
use wixen_core::config::DockSide;
use wixen_core::geom::Rect;

use crate::sys::win32;
use crate::ui::gfx;
use crate::ui::pane::{self, Backdrop, Look};

/// Radius of the ears and of the lower corners (pixels at 100 % scaling).
const RADIUS: f32 = 12.0;

/// That radius on a monitor scaled by `scale`: the room of an ear, on each side of the panel.
pub fn ear(scale: f32) -> i32 {
    (RADIUS * scale).round() as i32
}

/// What is out of the bar of a panel, in pixels of its window (the bar's lower edge at its top).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Its sides, between the ears.
    left: f32,
    right: f32,
    height: f32,
    /// Radius of its ears and lower corners: whole once there is room for both.
    radius: f32,
}

impl Shape {
    /// A panel whose window is `width` wide, its ears included, `height` of it out of the bar.
    pub fn new(width: i32, height: i32, scale: f32) -> Shape {
        let ear = ear(scale) as f32;
        // (No more than its border: nothing, there is no room for its corners.)
        let height = Some(height as f32).filter(|h| *h > scale.floor()).unwrap_or(0.0);
        Shape {
            left: ear,
            right: width as f32 - ear,
            height,
            radius: ear.min(height / 2.0),
        }
    }

    /// Something of it is out of the bar.
    pub fn shows(&self) -> bool {
        self.height > 0.0
    }

    /// How much of it is out of the bar.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// The edge of the bar and the panel together: a bar of `size`, with corners of radius `corner`,
    /// and the panel, whose window is `x` from its left. Moved inside by `inset`.
    fn with_bar(&self, size: (f32, f32), corner: f32, x: f32, inset: f32) -> Result<ID2D1PathGeometry1> {
        let (w, h) = size;
        let a = inset;
        let r = (corner - a).max(0.0);
        path(self.start((x, h), a), |sink| {
            use D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE as CCW;
            self.trace(sink, (x, h), a);
            to(sink, w - corner.max(a), h - a);
            arc(sink, w - a, h - corner.max(a), r, CCW);
            to(sink, w - a, corner.max(a));
            arc(sink, w - corner.max(a), a, r, CCW);
            to(sink, corner.max(a), a);
            arc(sink, a, corner.max(a), r, CCW);
            to(sink, a, h - corner.max(a));
            arc(sink, corner.max(a), h - a, r, CCW);
        })
    }

    /// Where [`Shape::trace`] starts from: the tip of the left ear.
    fn start(&self, at: (f32, f32), inset: f32) -> Vector2 {
        point(at.0 + self.left - self.radius, at.1 - inset)
    }

    /// Its edge, moved inside by `inset`, from the tip of the left ear to that of the right one,
    /// the window of the panel at `at`.
    fn trace(&self, sink: &ID2D1GeometrySink, at: (f32, f32), inset: f32) {
        use D2D1_SWEEP_DIRECTION_CLOCKWISE as CW;
        use D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE as CCW;
        let (left, right) = (at.0 + self.left, at.0 + self.right);
        let (top, bottom) = (at.1, at.1 + self.height);
        let r = self.radius;
        // (An ear is the outside of its circle, a corner the inside.)
        let (ear, corner) = (r + inset, (r - inset).max(0.0));
        arc(sink, left + inset, top + r, ear, CW);
        to(sink, left + inset, bottom - r);
        arc(sink, left + r, bottom - inset, corner, CCW);
        to(sink, right - r, bottom - inset);
        arc(sink, right - inset, bottom - r, corner, CCW);
        to(sink, right - inset, top + r);
        arc(sink, right + r, top - inset, ear, CW);
    }
}

fn point(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

fn to(sink: &ID2D1GeometrySink, x: f32, y: f32) {
    // SAFETY: a plain call on an open sink.
    unsafe { sink.AddLine(point(x, y)) };
}

fn arc(sink: &ID2D1GeometrySink, x: f32, y: f32, radius: f32, sweep: D2D1_SWEEP_DIRECTION) {
    if radius <= 0.0 {
        // (The compositor draws the line of such an arc anywhere.)
        return to(sink, x, y);
    }
    let arc = D2D1_ARC_SEGMENT {
        point: point(x, y),
        size: D2D_SIZE_F {
            width: radius,
            height: radius,
        },
        rotationAngle: 0.0,
        sweepDirection: sweep,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    // SAFETY: `arc` outlives the call.
    unsafe { sink.AddArc(&arc) };
}

/// The ground of a dock at `side` of the screen, and of the launcher out of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ground {
    pub side: DockSide,
    /// The dock's part, and the launcher's against it, within its length (empty: nothing is out).
    pub dock: Rect,
    pub out: Rect,
    /// Radius of the dock's corners (0: it is against the screen's edges).
    pub corner: f32,
    /// Scaling of the monitor.
    pub scale: f32,
}

/// What a part must leave of the length of what it comes out of, for an ear and a round corner at
/// both ends.
pub fn step(scale: f32) -> i32 {
    (4.0 * RADIUS * scale).ceil() as i32
}

/// A corner of an edge, its radius, and whether it is an ear (the outside of its circle).
type Turn = ((f32, f32), f32, bool);

impl Ground {
    /// The corners of its edge moved inside by `inset`, in pixels from `from`.
    fn turns(&self, from: (i32, i32), inset: f32) -> Vec<Turn> {
        let whole = self.points(from, 0.0);
        let points = self.points(from, inset);
        let n = whole.len();
        let far = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        (0..n)
            .map(|i| {
                let (at, r, ear) = whole[i];
                // (Whole once there is room for it, beside the next ones.)
                let room = far(at, whole[(i + 1) % n].0).min(far(at, whole[(i + n - 1) % n].0)) / 2.0;
                let r = r.min(room);
                (points[i].0, if ear { r + inset } else { (r - inset).max(0.0) }, ear)
            })
            .collect()
    }

    /// The same, with radii as large as they get.
    fn points(&self, from: (i32, i32), a: f32) -> Vec<Turn> {
        // As at the bottom of the screen: along the edge, then towards it.
        let laid = |r: Rect| {
            let (x, y) = ((r.x - from.0) as f32, (r.y - from.1) as f32);
            let (right, bottom) = (x + r.w as f32, y + r.h as f32);
            match self.side {
                DockSide::Bottom => (x, y, right, bottom),
                DockSide::Right => (y, x, bottom, right),
                DockSide::Left => (y, -right, bottom, -x),
            }
        };
        let turned = |(x, y): (f32, f32)| match self.side {
            DockSide::Bottom => (x, y),
            DockSide::Right => (y, x),
            DockSide::Left => (-y, x),
        };
        let (l, t, r, b) = laid(self.dock);
        let (ol, ot, or, _) = laid(self.out);
        let shows = !self.out.is_empty() && t - ot > self.scale.floor();
        // (A pixel is no room for an ear.)
        let (ear_l, ear_r) = (shows && ol - l > 1.0, shows && r - or > 1.0);
        let ear = RADIUS * self.scale;
        let round = if (ear_l && ear_r) || self.corner == 0.0 {
            ear
        } else {
            self.corner
        };
        let mut edge = vec![((l + a, b - a), self.corner, false)];
        if ear_l || !shows {
            edge.push(((l + a, t + a), self.corner, false));
        }
        if ear_l {
            edge.push(((ol + a, t + a), ear, true));
        }
        if shows {
            edge.push(((if ear_l { ol } else { l } + a, ot + a), round, false));
            edge.push(((if ear_r { or } else { r } - a, ot + a), round, false));
        }
        if ear_r {
            edge.push(((or - a, t + a), ear, true));
        }
        if ear_r || !shows {
            edge.push(((r - a, t + a), self.corner, false));
        }
        edge.push(((r - a, b - a), self.corner, false));
        edge.into_iter().map(|(p, r, ear)| (turned(p), r, ear)).collect()
    }

    /// Its edge moved inside by `inset`, in a window at `from`.
    fn edge(&self, from: (i32, i32), inset: f32) -> Result<ID2D1PathGeometry1> {
        use D2D1_SWEEP_DIRECTION_CLOCKWISE as CW;
        use D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE as CCW;
        let turns = self.turns(from, inset);
        let n = turns.len();
        // From corner `i` to the next one: the way, one pixel long.
        let way = |i: usize| {
            let (a, b) = (turns[i % n].0, turns[(i + 1) % n].0);
            let (x, y) = (b.0 - a.0, b.1 - a.1);
            let length = (x.abs() + y.abs()).max(f32::EPSILON);
            (x / length, y / length)
        };
        let past = |i: usize| {
            let (((x, y), r, _), (dx, dy)) = (turns[i % n], way(i));
            (x + dx * r, y + dy * r)
        };
        let start = past(0);
        path(point(start.0, start.1), |sink| {
            for i in 1..=n {
                let (((x, y), r, _), before) = (turns[i % n], way(i - 1));
                let after = way(i);
                to(sink, x - before.0 * r, y - before.1 * r);
                let clockwise = before.0 * after.1 - before.1 * after.0 > 0.0;
                let end = past(i);
                arc(sink, end.0, end.1, r, if clockwise { CW } else { CCW });
            }
        })
    }
}

/// The closed shape that `draw` goes round, from `start`.
pub fn path(start: Vector2, draw: impl FnOnce(&ID2D1GeometrySink)) -> Result<ID2D1PathGeometry1> {
    let (factory, _) = gfx::factories().ok_or_else(|| Error::from(E_NOTIMPL))?;
    // SAFETY: COM calls on a path of our own, closed before it is used.
    unsafe {
        let path = factory.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(start, D2D1_FIGURE_BEGIN_FILLED);
        draw(&sink);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(path)
    }
}

/// A Direct2D shape, given to the compositor.
#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct Source(ID2D1Geometry);

fn composition_path(shape: &ID2D1PathGeometry1) -> Result<CompositionPath> {
    let source: IGeometrySource2D = Source(shape.cast()?).into();
    CompositionPath::Create(&source)
}

impl IGeometrySource2D_Impl for Source_Impl {}

impl IGeometrySource2DInterop_Impl for Source_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }

    fn TryGetGeometryUsingFactory(&self, _: Ref<ID2D1Factory>) -> Result<ID2D1Geometry> {
        Err(E_NOTIMPL.into())
    }
}

/// What is out of a bar: a panel whose window is at screen x `left`, with that `shape`, up to `room`
/// pixels high.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Out {
    pub left: i32,
    pub shape: Shape,
    pub room: i32,
}

const CLASS: PCWSTR = w!("WixenJoint");
/// Takes a sheet that shows nothing any more off the screen, once it is sure to be seen so.
const TIMER_GONE: usize = 1;

thread_local! {
    /// The sheet on the screen (0: none), for [`shown`].
    static SHOWN: Cell<isize> = const { Cell::new(0) };
}

/// The window of the sheet on the screen: right below the bars.
pub fn shown() -> Option<HWND> {
    Some(SHOWN.get()).filter(|h| *h != 0).map(|h| HWND(h as *mut _))
}

fn forget(h: HWND) {
    if SHOWN.get() == h.0 as isize {
        SHOWN.set(0);
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER if wp.0 == TIMER_GONE => {
            let _ = KillTimer(Some(h), TIMER_GONE);
            let _ = ShowWindow(h, SW_HIDE);
            forget(h);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

struct Popup(HWND);

impl Drop for Popup {
    fn drop(&mut self) {
        forget(self.0);
        // SAFETY: a window of our own.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// What a sheet is the ground of, as last laid.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Laid {
    /// The bar at that screen rect, its corners of that radius, and its panel.
    Bar(Rect, f32, Out),
    Dock(Ground),
}

impl Laid {
    /// Its edge moved inside by `inset`, in a window at `from`.
    fn edge(&self, from: (i32, i32), inset: f32) -> Result<ID2D1PathGeometry1> {
        match self {
            Laid::Bar(rect, corner, out) => {
                let size = (rect.w as f32, rect.h as f32);
                out.shape.with_bar(size, *corner, (out.left - from.0) as f32, inset)
            }
            Laid::Dock(ground) => ground.edge(from, inset),
        }
    }
}

/// The ground of a bar and of the panel out of it, or of a dock and of the launcher: a click-through
/// window right below theirs.
pub struct Sheet {
    back: Backdrop,
    /// The whole, and the middle of the line around it.
    area: CompositionPathGeometry,
    line: CompositionPathGeometry,
    clip: CompositionGeometricClip,
    fill: CompositionSpriteShape,
    stroke: CompositionSpriteShape,
    /// With the rect of the window.
    laid: Option<(Rect, Look, Laid)>,
    /// (After what is drawn on it: fields go in that order.)
    popup: Popup,
}

impl Sheet {
    /// For the bar, or the dock, at screen rect `bar`; nothing shows yet.
    pub fn new(bar: Rect) -> Result<Sheet> {
        win32::register_class(CLASS, Some(wndproc));
        // SAFETY: plain window creation; a layered window shows once its opacity is set.
        let popup = unsafe {
            let h = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST
                    | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!("Wixen-Shell bar and panel"),
                WS_POPUP,
                bar.x,
                bar.y,
                bar.w,
                bar.h,
                None,
                None,
                GetModuleHandleW(None).ok().map(|h| h.into()),
                None,
            )?;
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
            Popup(h)
        };
        crate::sys::win::never_fullscreen(crate::sys::win::Win::from_hwnd(popup.0));
        pane::style_window(popup.0, false);
        let back = Backdrop::new(popup.0)?;
        let (c, root, _) = back.parts();
        root.SetIsVisible(false)?;
        let (area, line) = (c.CreatePathGeometry()?, c.CreatePathGeometry()?);
        let shapes = c.CreateShapeVisual()?;
        shapes.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        let fill = c.CreateSpriteShapeWithGeometry(&area)?;
        let stroke = c.CreateSpriteShapeWithGeometry(&line)?;
        shapes.Shapes()?.Append(&fill)?;
        shapes.Shapes()?.Append(&stroke)?;
        root.Children()?.InsertAtTop(&shapes)?;
        let clip = c.CreateGeometricClipWithGeometry(&area)?;
        Ok(Sheet {
            back,
            area,
            line,
            clip,
            fill,
            stroke,
            laid: None,
            popup,
        })
    }

    /// Lay it right below `bar`, at screen rect `rect` with corners of radius `corner`, its looks
    /// being `look`, and below the panel `out` of it. False if it was so already. (Seen once
    /// [`Sheet::show`] is called, from the next [`pane::commit`].)
    pub fn lay(&mut self, bar: HWND, rect: Rect, corner: f32, look: Look, out: Out) -> Result<bool> {
        // The window only grows under a panel that changes: its end is not seen before its shape's.
        let room = match self.laid {
            Some((.., Laid::Bar(r, _, o))) if r == rect => o.room.max(out.room),
            _ => out.room,
        };
        let window = Rect {
            h: rect.h + room,
            ..rect
        };
        let new = self.cover(bar, window, look, Laid::Bar(rect, corner, Out { room, ..out }))?;
        SHOWN.set(self.popup.0 .0 as isize);
        Ok(new)
    }

    /// The same for `dock` and the launcher, `ground` staying within `room`.
    pub fn lay_dock(&mut self, dock: HWND, room: Rect, look: Look, ground: Ground) -> Result<bool> {
        self.cover(dock, room, look, Laid::Dock(ground))
    }

    /// Its window.
    pub fn window(&self) -> HWND {
        self.popup.0
    }

    /// Lay the window at `window`, right below `above`, with that look and the edge of `laid`.
    fn cover(&mut self, above: HWND, window: Rect, look: Look, laid: Laid) -> Result<bool> {
        let new = (window, look, laid);
        if self.laid == Some(new) {
            return Ok(false);
        }
        let before = self.laid.replace(new);
        let h = self.popup.0;
        if before.is_none_or(|(r, ..)| r != window) {
            // SAFETY: plain calls about our own window.
            unsafe {
                let fresh = !IsWindowVisible(h).as_bool();
                let _ = KillTimer(Some(h), TIMER_GONE);
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                let _ = SetWindowPos(h, Some(above), window.x, window.y, window.w, window.h, flags);
                if fresh {
                    // On the screen, empty, before the bar gives its own ground up: else Windows
                    // could show an image without either.
                    let _ = DwmFlush();
                }
            }
        }
        self.back.set_blur(look.blur, None)?;
        let line = self.back.scale().floor();
        let (c, _, blur) = self.back.parts();
        if let Some(blur) = blur {
            // All of the window's, seen through the shape: as large as the shape, Windows would keep
            // what was behind it when it first showed, and stretch its last line under the rest.
            blur.SetClip(&self.clip.cast::<CompositionClip>()?)?;
        }
        if before.is_none_or(|(_, l, _)| l != look) {
            let (rgb, opacity) = look.ground.unwrap_or_default();
            let ground = c.CreateColorBrushWithColor(pane::color(rgb, opacity))?;
            self.fill.SetFillBrush(&ground)?;
            let border = c.CreateColorBrushWithColor(pane::color(
                look.border.unwrap_or_default(),
                if look.border.is_some() { 1.0 } else { 0.0 },
            ))?;
            self.stroke.SetStrokeBrush(&border)?;
            self.stroke.SetStrokeThickness(line)?;
        }
        let edge = |inset| composition_path(&laid.edge((window.x, window.y), inset)?);
        self.area.SetPath(&edge(0.0)?)?;
        self.line.SetPath(&edge(line / 2.0)?)?;
        Ok(true)
    }

    /// It is behind a bar and its panel.
    pub fn shows(&self) -> bool {
        self.laid.is_some()
    }

    /// It shows, or no longer does, from the next [`pane::commit`].
    pub fn show(&mut self, on: bool) -> Result<()> {
        self.back.parts().1.SetIsVisible(on)?;
        if !on {
            self.laid = None;
            // SAFETY: a timer on our own window.
            unsafe { SetTimer(Some(self.popup.0), TIMER_GONE, 100, None) };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: (f32, f32) = (1000.0, 32.0);

    fn holds(shape: &ID2D1PathGeometry1, x: f32, y: f32) -> bool {
        // SAFETY: a plain query.
        unsafe { shape.FillContainsPoint(point(x, y), None, 0.05) }
            .unwrap()
            .as_bool()
    }

    /// The window of the panel is at (600, 32) under the bar.
    fn whole(height: i32) -> ID2D1PathGeometry1 {
        Shape::new(364, height, 1.0).with_bar(BAR, 8.0, 600.0, 0.0).unwrap()
    }

    #[test]
    fn a_panel_leaves_the_bar_by_a_curve() {
        let all = whole(200);
        let holds = |x: f32, y: f32| holds(&all, 600.0 + x, 32.0 + y);
        // The ears: along the bar's edge and the panel's sides, not outside of the curve.
        for x in [11.0, 353.0] {
            assert!(holds(x, 1.0) && !holds(x, 11.0));
        }
        assert!(!holds(3.0, 3.0) && !holds(361.0, 3.0));
        // Straight sides, then round corners.
        assert!(holds(12.5, 100.0) && !holds(11.5, 100.0));
        assert!(holds(351.5, 100.0) && !holds(352.5, 100.0));
        assert!(!holds(13.0, 199.0) && holds(30.0, 199.5));
        assert!(!holds(351.0, 199.0) && !holds(182.0, 200.5));
        // The bar, without a line between them.
        assert!(holds(-100.0, -16.0) && holds(182.0, -0.1) && holds(182.0, 0.1));
        assert!(!holds(-100.0, 0.1) && !holds(-599.2, -31.2) && !holds(399.2, -0.8));
    }

    #[test]
    fn it_comes_out_little_by_little() {
        // (A single pixel would be its border alone.)
        assert!(!Shape::new(364, 1, 1.0).shows() && !Shape::new(364, 2, 2.0).shows());
        for height in (0..40).filter(|h| *h != 1) {
            let (shape, all) = (Shape::new(364, height, 1.0), whole(height));
            assert_eq!(shape.shows(), height > 0);
            assert!(!holds(&all, 782.0, 32.5 + height as f32));
            assert!(holds(&all, 782.0, 31.5 + height as f32));
            // A bar against the screen's edges has square corners.
            for line in [0.0, 0.5, 1.0] {
                let square = shape.with_bar(BAR, 0.0, 600.0, line).unwrap();
                assert!(holds(&square, 1.5, 1.5) && holds(&square, 998.5, 30.5));
            }
        }
    }

    #[test]
    fn its_line_never_leaves_it() {
        // However little of the panel is out: a corner without a radius sent it across the bar.
        for (scale, line) in [(1.0, 1.0), (1.25, 1.0), (1.5, 1.0), (2.0, 2.0), (3.0, 3.0)] {
            let bar = (BAR.0, BAR.1 * scale);
            for (height, corner) in (1..60).flat_map(|h| [(h, 8.0 * scale), (h, 0.0)]) {
                let shape = Shape::new(364, height, scale);
                if !shape.shows() {
                    continue;
                }
                let edge = shape.with_bar(bar, corner, 600.0, line / 2.0).unwrap();
                // SAFETY: plain queries on a path of this test.
                let (r, length) = unsafe {
                    let r = edge.GetWidenedBounds(line, None, None, 0.01).unwrap();
                    (r, edge.ComputeLength(None, 0.01).unwrap())
                };
                let bottom = bar.1 + height as f32;
                assert!(
                    r.left > -0.1 && r.top > -0.1 && r.right < bar.0 + 0.1 && r.bottom < bottom + 0.1,
                    "{height} at {scale}: {r:?}"
                );
                assert!(length < 2.0 * (bar.0 + bottom), "{height} at {scale}: {length}");
            }
        }
    }

    /// A dock 300 long and 60 thick at the middle of `side` of a 2000 x 1000 screen, and the launcher
    /// `out` of it by 400, from `from` to `to` along it (from its start).
    fn dock(side: DockSide, from: i32, to: i32, out: i32) -> Ground {
        let (dock, out) = match side {
            DockSide::Bottom => (
                Rect::new(800, 930, 300, 60),
                Rect::new(800 + from, 930 - out, to - from, out),
            ),
            DockSide::Left => (Rect::new(10, 350, 60, 300), Rect::new(70, 350 + from, out, to - from)),
            DockSide::Right => (
                Rect::new(1930, 350, 60, 300),
                Rect::new(1930 - out, 350 + from, out, to - from),
            ),
        };
        Ground {
            side,
            dock,
            out,
            corner: 8.0,
            scale: 1.0,
        }
    }

    #[test]
    fn the_launcher_leaves_the_dock_on_any_side() {
        for side in [DockSide::Bottom, DockSide::Left, DockSide::Right] {
            // Whether the ground holds the point `x` along the dock, `y` out of it.
            let at = |g: Ground, x: f32, y: f32| {
                let all = g.edge((0, 0), 0.0).unwrap();
                match side {
                    DockSide::Bottom => holds(&all, 800.0 + x, 930.0 - y),
                    DockSide::Left => holds(&all, 70.0 + y, 350.0 + x),
                    DockSide::Right => holds(&all, 1930.0 - y, 350.0 + x),
                }
            };
            // Out of a longer dock: ears on both sides, then round corners.
            let g = dock(side, 100, 200, 400);
            assert!(at(g, 150.0, 399.5) && !at(g, 150.0, 400.5) && !at(g, 101.0, 399.0));
            assert!(at(g, 99.0, 1.0) && !at(g, 99.0, 11.0) && at(g, 201.0, 1.0) && !at(g, 201.0, 11.0));
            assert!(at(g, 100.5, 200.0) && !at(g, 99.5, 200.0));
            // The dock, its own corners kept, without a line between them.
            assert!(at(g, 50.0, -0.5) && !at(g, 50.0, 0.5) && at(g, 150.0, 0.0) && at(g, 150.0, -59.5));
            assert!(!at(g, 1.0, -1.0) && !at(g, 299.0, -59.0));
            // As long as it: a single box.
            let g = dock(side, 0, 300, 400);
            assert!(at(g, 0.5, 0.0) && at(g, 299.5, 0.0) && at(g, 0.5, 200.0) && !at(g, 1.0, 399.0));
            assert_eq!(g.turns((0, 0), 0.0).len(), 4);
            // From its start: an ear at the other end.
            let g = dock(side, 0, 200, 400);
            assert!(at(g, 0.5, 0.0) && at(g, 0.5, 100.0) && at(g, 201.0, 1.0) && !at(g, 201.0, 11.0));
            // Nothing out: the dock alone.
            let g = dock(side, 100, 200, 0);
            assert!(at(g, 150.0, -0.5) && !at(g, 150.0, 0.5) && !at(g, 1.0, -1.0));
        }
    }

    #[test]
    fn the_line_of_a_dock_never_leaves_it() {
        for side in [DockSide::Bottom, DockSide::Left, DockSide::Right] {
            // However little is out, however close the lengths are.
            for (from, out) in (0..40).flat_map(|f| (0..40).map(move |o| (f, o))) {
                let g = Ground {
                    corner: if out % 2 == 0 { 8.0 } else { 0.0 },
                    ..dock(side, from, 300 - from, out)
                };
                let edge = g.edge((0, 0), 0.5).unwrap();
                // SAFETY: plain queries on a path of this test.
                let (r, length) = unsafe {
                    let r = edge.GetWidenedBounds(1.0, None, None, 0.01).unwrap();
                    (r, edge.ComputeLength(None, 0.01).unwrap())
                };
                let all = g.dock.union(&g.out);
                assert!(
                    r.left > all.x as f32 - 0.1
                        && r.top > all.y as f32 - 0.1
                        && r.right < all.right() as f32 + 0.1
                        && r.bottom < all.bottom() as f32 + 0.1,
                    "{side:?} {from} {out}: {r:?}"
                );
                assert!(length < 2.0 * (all.w + all.h) as f32, "{side:?} {from} {out}: {length}");
            }
        }
    }

    #[test]
    fn a_sheet_takes_over_from_the_bar() {
        // (Its window is far off the screen.)
        let rect = Rect::new(-20000, -20000, 1000, 32);
        let look = Look {
            blur: 16,
            rise: None,
            border: Some(0x444444),
            ground: Some((0x1C1C1C, 0.85)),
        };
        let out = |height, room| Out {
            left: -19400,
            shape: Shape::new(364, height, 1.0),
            room,
        };
        let mut sheet = Sheet::new(rect).unwrap();
        let h = sheet.popup.0;
        let size = |h| {
            let mut r = windows::Win32::Foundation::RECT::default();
            // SAFETY: fills a local struct.
            unsafe { GetWindowRect(h, &mut r) }.unwrap();
            (r.right - r.left, r.bottom - r.top)
        };
        assert_eq!(shown(), None);
        assert!(sheet.lay(HWND_TOPMOST, rect, 8.0, look, out(10, 200)).unwrap());
        assert_eq!((shown(), size(h)), (Some(h), (1000, 232)));
        // Nothing new.
        assert!(!sheet.lay(HWND_TOPMOST, rect, 8.0, look, out(10, 200)).unwrap());
        // The blur is as large as the window, whatever is out of the bar.
        let blurred = sheet.back.parts().2.unwrap();
        assert_eq!(blurred.RelativeSizeAdjustment().unwrap(), Vector2 { X: 1.0, Y: 1.0 });
        assert!(blurred.Clip().is_ok());
        // A smaller panel keeps the room of the window, a larger one takes more.
        assert!(sheet.lay(HWND_TOPMOST, rect, 8.0, look, out(150, 150)).unwrap());
        assert_eq!(size(h), (1000, 232));
        assert!(sheet.lay(HWND_TOPMOST, rect, 8.0, look, out(300, 300)).unwrap());
        assert_eq!(size(h), (1000, 332));
        // Back to it: nothing new either.
        assert!(sheet.lay(HWND_TOPMOST, rect, 8.0, look, out(150, 150)).unwrap());
        assert!(!sheet.lay(HWND_TOPMOST, rect, 8.0, look, out(150, 150)).unwrap());
        sheet.show(false).unwrap();
        pane::commit().unwrap();
        // Off the screen a moment later, and gone with it.
        // SAFETY: a message to a window of this test.
        unsafe { SendMessageW(h, WM_TIMER, Some(WPARAM(TIMER_GONE)), Some(LPARAM(0))) };
        assert_eq!(shown(), None);
        drop(sheet);
        // SAFETY: a plain query.
        assert!(!unsafe { IsWindow(Some(h)) }.as_bool());
    }
}
