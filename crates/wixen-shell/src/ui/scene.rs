//! The wallpaper's changes (`animation = wallpaper`): the next picture comes in over the desktop, in
//! a click-through window right above it, below every other.
//!
//! Windows is given that picture only then, under the window: Explorer stands still for about a
//! second to show it, then does so at once. The window fades out over the same picture. One asked
//! for meanwhile comes in over the one still coming in.
//!
//! On a thread of its own, which has a window and a graphics device only as long as it is needed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, Result, HSTRING, PCWSTR};
use windows::Foundation::TimeSpan;
use windows::Win32::Foundation::{E_FAIL, GENERIC_READ, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1RenderTarget, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICFormatConverter, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::UI::Composition::{CompositionEasingFunction, CompositionObject, Compositor, SpriteVisual};
use windows_numerics::{Vector2, Vector3};
use wixen_core::anim::AnimSpec;
use wixen_core::config::WallpaperEffect;
use wixen_core::geom::Rect;

use super::pane::{self, Backdrop};
use crate::sys::win::Win;
use crate::sys::{monitor, wallpaper, win32};

const CLASS: PCWSTR = w!("WixenScene");
/// How long the window takes to leave the place to Windows' own picture.
const LEAVE: Duration = Duration::from_millis(200);
/// How long Windows is waited for at most (the same picture again shows no change).
const APPLY_MAX: Duration = Duration::from_secs(5);
/// Side of the masks, stretched to the screen.
const MASK: f32 = 512.0;
/// Part of a mask that is opaque: the rest, at its edge, fades.
const SOLID: f32 = 0.94;
/// Slant of the front that crosses the screen, in degrees.
const SLANT: f32 = 20.0;

struct Change {
    file: PathBuf,
    anim: AnimSpec,
    effect: WallpaperEffect,
    /// Where on the screen it comes from (None: nowhere).
    from: Option<(i32, i32)>,
}

static TX: Mutex<Option<Sender<Change>>> = Mutex::new(None);
/// The picture Windows does not have yet.
static PENDING: Mutex<Option<PathBuf>> = Mutex::new(None);
/// The window, while it shows.
static SHOWN: AtomicIsize = AtomicIsize::new(0);
/// Where on the screen the pictures come from, the bar's icon, and where the next one does.
static FROM: Mutex<Option<(i32, i32)>> = Mutex::new(None);
static NEXT_FROM: Mutex<Option<(i32, i32)>> = Mutex::new(None);

/// Have the picture `file` come in, then be the wallpaper. False if it cannot: the desktop shows its
/// icons, which the window would hide.
pub fn change(file: &Path, anim: AnimSpec, effect: WallpaperEffect) -> bool {
    let next = NEXT_FROM.lock().unwrap_or_else(PoisonError::into_inner).take();
    let from = next.or(*FROM.lock().unwrap_or_else(PoisonError::into_inner));
    if crate::sys::recovery::desktop_icons_shown() {
        return false;
    }
    let mut tx = TX.lock().unwrap_or_else(PoisonError::into_inner);
    if tx.is_none() {
        let (t, rx) = channel();
        if let Err(e) = std::thread::Builder::new().name("scene".into()).spawn(move || run(rx)) {
            tracing::warn!("scene: cannot start its thread: {e}");
            return false;
        }
        *tx = Some(t);
    }
    *PENDING.lock().unwrap_or_else(PoisonError::into_inner) = Some(file.to_path_buf());
    let file = file.to_path_buf();
    tx.as_ref().is_some_and(|t| {
        t.send(Change {
            file,
            anim,
            effect,
            from,
        })
        .is_ok()
    })
}

/// The window over the desktop, if it shows: what the desktop looks like.
pub fn window() -> Option<Win> {
    Some(SHOWN.load(Ordering::Relaxed)).filter(|h| *h != 0).map(Win)
}

/// The next pictures come from there on the screen.
pub fn come_from(at: (i32, i32)) {
    *FROM.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
}

/// The next one only comes from there.
pub fn next_from(at: (i32, i32)) {
    *NEXT_FROM.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
}

/// Exiting: Windows gets the picture still coming in, if any.
pub fn finish() {
    give();
}

/// Give Windows the picture it does not have yet.
fn give() {
    let file = PENDING.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(file) = file {
        if let Err(e) = wallpaper::set_plain(&file) {
            tracing::warn!("wallpaper: cannot show {}: {e}", file.display());
        }
    }
}

fn run(rx: Receiver<Change>) {
    while let Ok(change) = rx.recv() {
        if let Err(e) = play(change, &rx) {
            tracing::warn!("scene: {e}");
        }
        SHOWN.store(0, Ordering::Relaxed);
        pane::release_graphics();
        // (Something failed on the way.)
        give();
    }
}

/// Show `change`, and those that follow, until Windows shows the last one.
fn play(change: Change, rx: &Receiver<Change>) -> Result<()> {
    let mut scene = Scene::new()?;
    let mut next = Some(change);
    while let Some(change) = next {
        let until = scene.add(&change)?;
        next = wait(rx, until);
        if next.is_some() {
            continue;
        }
        let before = scene.desktop();
        give();
        let asked = Instant::now();
        while next.is_none() && asked.elapsed() < APPLY_MAX {
            // (Waits for Explorer.)
            let changed = scene.desktop() != before;
            next = wait(rx, Instant::now() + Duration::from_millis(100));
            if changed {
                break;
            }
        }
        tracing::debug!("scene: applied after {:?}", asked.elapsed());
    }
    scene.leave()?;
    // (One asked for now waits for the end.)
    pump_for(LEAVE);
    Ok(())
}

/// The next picture asked for until then, if any.
fn wait(rx: &Receiver<Change>, until: Instant) -> Option<Change> {
    loop {
        pump();
        let left = until.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(Duration::from_millis(10))) {
            Ok(change) => return Some(change),
            Err(RecvTimeoutError::Timeout) if left.is_zero() => return None,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn pump_for(time: Duration) {
    let start = Instant::now();
    while start.elapsed() < time {
        pump();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn pump() {
    let mut msg = MSG::default();
    // SAFETY: the messages of this thread's own window.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

struct Scene {
    hwnd: HWND,
    /// Explorer's desktop window, and the screen it covers: every monitor.
    progman: HWND,
    area: Rect,
    back: Option<Backdrop>,
    /// The pictures, the last one on top, and when each is all there.
    pictures: Vec<(SpriteVisual, Instant)>,
}

impl Scene {
    fn new() -> Result<Scene> {
        win32::register_class(CLASS, Some(wndproc));
        // SAFETY: plain window creation and queries; the class is registered.
        unsafe {
            let progman = FindWindowW(w!("Progman"), None)?;
            let area = Win::from_hwnd(progman).window_rect();
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!("Wixen-Shell scene"),
                WS_POPUP,
                area.x,
                area.y,
                area.w,
                area.h,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?;
            let mut scene = Scene {
                hwnd,
                progman,
                area,
                back: None,
                pictures: Vec::new(),
            };
            super::fade::set_opacity(hwnd, 255.0);
            pane::style_window(hwnd, false);
            crate::sys::win::never_fullscreen(Win::from_hwnd(hwnd));
            scene.back = Some(Backdrop::new(hwnd)?);
            Ok(scene)
        }
    }

    /// What Explorer shows, all of it.
    fn desktop(&self) -> Option<Vec<u8>> {
        super::overview::print_window(self.progman, self.area.w, self.area.h)
    }

    /// `change` comes in over what shows. Returns when it is all there.
    fn add(&mut self, change: &Change) -> Result<Instant> {
        let start = Instant::now();
        let Some(back) = &self.back else {
            return Err(E_FAIL.into());
        };
        let size = (self.area.w as u32, self.area.h as u32);
        let screens: Vec<Rect> = monitor::enumerate()
            .iter()
            .map(|m| m.rect.translate(-self.area.x, -self.area.y))
            .collect();
        let picture = back.picture(size, |rt| draw(rt, &change.file, &screens))?;
        let drawn = start.elapsed();
        let (compositor, root, _) = back.parts();
        let curve = change.anim.curve;
        let ease = compositor.CreateCubicBezierEasingFunction(
            Vector2 {
                X: curve.x1 as f32,
                Y: curve.y1 as f32,
            },
            Vector2 {
                X: curve.x2 as f32,
                Y: curve.y2 as f32,
            },
        )?;
        let time = Duration::from_secs_f64(change.anim.duration_ms / 1000.0);
        let motion = Motion {
            ease: ease.cast()?,
            time: TimeSpan::from(time),
        };
        let sprite = back.sprite()?;
        let effect = match change.effect {
            WallpaperEffect::Random => any(),
            effect => effect,
        };
        let from = change.from.map_or_else(
            || screens.first().map_or((0, 0), |r| r.center()),
            |(x, y)| (x - self.area.x, y - self.area.y),
        );
        match effect {
            WallpaperEffect::Zoom | WallpaperEffect::Fade => {
                sprite.SetBrush(&picture)?;
                motion.number(compositor, &sprite, "Opacity", 0.0, 1.0)?;
                if effect == WallpaperEffect::Zoom {
                    let (x, y) = (self.area.w as f32 / 2.0, self.area.h as f32 / 2.0);
                    sprite.SetCenterPoint(Vector3 { X: x, Y: y, Z: 0.0 })?;
                    motion.number(compositor, &sprite, "Scale.X", 1.12, 1.0)?;
                    motion.number(compositor, &sprite, "Scale.Y", 1.12, 1.0)?;
                }
            }
            WallpaperEffect::Grow | WallpaperEffect::Wipe | WallpaperEffect::Random => {
                let round = effect != WallpaperEffect::Wipe;
                let mask = back.picture((MASK as u32, MASK as u32), |rt| draw_mask(rt, round))?;
                let at = |v: Vector2| Vector2 {
                    X: v.X - MASK / 2.0,
                    Y: v.Y - MASK / 2.0,
                };
                mask.SetCenterPoint(Vector2 {
                    X: MASK / 2.0,
                    Y: MASK / 2.0,
                })?;
                let path = if round {
                    let scale = circle(from, size);
                    let still = Vector2 {
                        X: from.0 as f32,
                        Y: from.1 as f32,
                    };
                    [(0.0, still), (scale, still)]
                } else {
                    mask.SetRotationAngleInDegrees(SLANT)?;
                    let (scale, start, end) = front(size);
                    [(scale, start), (scale, end)]
                };
                for (axis, value) in [("Scale.X", 0), ("Scale.Y", 0), ("Offset.X", 1), ("Offset.Y", 2)] {
                    let [a, b] = path.map(|(scale, center)| [scale, at(center).X, at(center).Y][value]);
                    motion.number(compositor, &mask, axis, a, b)?;
                }
                let brush = compositor.CreateMaskBrush()?;
                brush.SetSource(&picture)?;
                brush.SetMask(&mask)?;
                sprite.SetBrush(&brush)?;
            }
        }
        let children = root.Children()?;
        children.InsertAtTop(&sprite)?;
        // Those below one that is all there no longer show.
        if let Some(top) = self.pictures.iter().rposition(|(_, end)| *end <= Instant::now()) {
            for (hidden, _) in self.pictures.drain(..top) {
                children.Remove(&hidden)?;
            }
        }
        pane::commit()?;
        self.show();
        let end = Instant::now() + time;
        self.pictures.push((sprite, end));
        tracing::debug!("scene: {effect:?} ready in {:?} (picture {drawn:?})", start.elapsed());
        // (The compositor starts it one image later.)
        Ok(end + Duration::from_millis(40))
    }

    fn show(&self) {
        if SHOWN.swap(self.hwnd.0 as isize, Ordering::Relaxed) != 0 {
            return;
        }
        // SAFETY: a window of this thread.
        let place = |after| unsafe {
            let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, how)
        };
        let after = super::shelf::above_desktop(self.hwnd).unwrap_or(HWND_BOTTOM);
        // (Refused beside a window of an application with more rights.)
        if let Err(e) = place(after).or_else(|_| place(HWND_BOTTOM)) {
            tracing::warn!("scene: cannot show it: {e}");
        }
    }

    /// Fade out, over Windows' own picture.
    fn leave(&self) -> Result<()> {
        let Some(back) = &self.back else { return Ok(()) };
        let (compositor, root, _) = back.parts();
        let motion = Motion {
            ease: compositor.CreateLinearEasingFunction()?.cast()?,
            time: TimeSpan::from(LEAVE),
        };
        motion.number(compositor, root, "Opacity", 1.0, 0.0)?;
        pane::commit()
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        // (Its target first: it is the window's.)
        self.back = None;
        // SAFETY: a window of this thread.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

struct Motion {
    ease: CompositionEasingFunction,
    time: TimeSpan,
}

impl Motion {
    /// `property` of `object` goes from `a` to `b`, from the next [`pane::commit`].
    fn number(&self, compositor: &Compositor, object: &impl Interface, property: &str, a: f32, b: f32) -> Result<()> {
        let anim = compositor.CreateScalarKeyFrameAnimation()?;
        anim.InsertKeyFrame(0.0, a)?;
        anim.InsertKeyFrameWithEasingFunction(1.0, b, &self.ease)?;
        anim.SetDuration(self.time)?;
        object
            .cast::<CompositionObject>()?
            .StartAnimation(&HSTRING::from(property), &anim)
    }
}

/// One of the effects.
fn any() -> WallpaperEffect {
    use std::hash::{BuildHasher, RandomState};
    let all = [
        WallpaperEffect::Grow,
        WallpaperEffect::Wipe,
        WallpaperEffect::Zoom,
        WallpaperEffect::Fade,
    ];
    all[(RandomState::new().hash_one(0) % all.len() as u64) as usize]
}

/// The scale of the round mask, its middle at `from`, that covers a screen of `size`.
fn circle(from: (i32, i32), size: (u32, u32)) -> f32 {
    let far = |at: i32, side: u32| (at as f32).abs().max((side as f32 - at as f32).abs());
    far(from.0, size.0).hypot(far(from.1, size.1)) / (MASK / 2.0 * SOLID)
}

/// The scale of the straight mask, and its middle before it reaches a screen of `size`, then once it
/// covers it.
fn front(size: (u32, u32)) -> (f32, Vector2, Vector2) {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let (sin, cos) = SLANT.to_radians().sin_cos();
    // The screen's length along the way of the front: from its top left corner to its bottom right one.
    let way = w * cos + h * sin;
    // (As long across, from the screen's middle.)
    let side = 2.0 * (way + h) / SOLID;
    let middle = (w / 2.0, h / 2.0);
    let across = middle.1 * cos - middle.0 * sin;
    let at = |edge: f32| {
        let along = edge - side / 2.0;
        Vector2 {
            X: along * cos - across * sin,
            Y: along * sin + across * cos,
        }
    };
    (side / MASK, at(0.0), at(way + side * (1.0 - SOLID)))
}

/// White, fading at the edge of the circle (`round`) or on the right.
fn draw_mask(rt: &ID2D1DeviceContext, round: bool) -> Result<()> {
    let white = |position: f32, a: f32| D2D1_GRADIENT_STOP {
        position,
        color: D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a,
        },
    };
    let all = super::gfx::rect(0.0, 0.0, MASK, MASK);
    let half = Vector2 {
        X: MASK / 2.0,
        Y: MASK / 2.0,
    };
    // SAFETY: drawing calls with initialised arguments, alive for the calls.
    unsafe {
        rt.Clear(None);
        let stops = rt.cast::<ID2D1RenderTarget>()?.CreateGradientStopCollection(
            &[white(SOLID, 1.0), white(1.0, 0.0)],
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        )?;
        if round {
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: half,
                radiusX: half.X,
                radiusY: half.Y,
                ..Default::default()
            };
            rt.FillRectangle(&all, &rt.CreateRadialGradientBrush(&props, None, &stops)?);
        } else {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { X: 0.0, Y: 0.0 },
                endPoint: Vector2 { X: MASK, Y: 0.0 },
            };
            rt.FillRectangle(&all, &rt.CreateLinearGradientBrush(&props, None, &stops)?);
        }
    }
    Ok(())
}

/// The picture `file` on each of `screens`, which it fills as Windows does it.
// shortcut: a rotation noted in the file (EXIF) is ignored, to be read if a source has such photos.
fn draw(rt: &ID2D1DeviceContext, file: &Path, screens: &[Rect]) -> Result<()> {
    // SAFETY: COM and drawing calls with initialised arguments, alive for the calls.
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let file = HSTRING::from(file.as_os_str());
        let frame = wic
            .CreateDecoderFromFilename(&file, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?
            .GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let fill = |r: &Rect| (r.w as f32 / w as f32).max(r.h as f32 / h as f32);
        // Read at the size of the largest one: much faster than whole, for a large picture.
        let scale = screens.iter().map(fill).fold(0.0, f32::max).min(1.0);
        let scaler = wic.CreateBitmapScaler()?;
        let side = |side: u32| ((side as f32 * scale).round() as u32).max(1);
        let (sw, sh) = (side(w), side(h));
        scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
        let pixels: IWICFormatConverter = wic.CreateFormatConverter()?;
        pixels.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let bitmap = rt.CreateBitmapFromWicBitmap(&pixels, None)?;
        rt.Clear(None);
        for r in screens {
            let part = part_shown((sw as f32, sh as f32), (r.w as f32, r.h as f32));
            let to = super::gfx::rect(r.x as f32, r.y as f32, (r.x + r.w) as f32, (r.y + r.h) as f32);
            rt.DrawBitmap(
                &bitmap,
                Some(&to),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                Some(&part),
                None,
            );
        }
    }
    Ok(())
}

/// The part of a picture that fills a screen: of one too high, Windows leaves out twice as much at the
/// bottom as at the top.
pub(super) fn part_shown((w, h): (f32, f32), (sw, sh): (f32, f32)) -> D2D_RECT_F {
    let scale = (sw / w).max(sh / h);
    let (pw, ph) = (sw / scale, sh / scale);
    let (x, y) = ((w - pw) / 2.0, (h - ph) / 3.0);
    super::gfx::rect(x, y, x + pw, y + ph)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fills_the_screen_as_windows_does_it() {
        let of = |r: D2D_RECT_F| (r.left, r.top, r.right, r.bottom);
        assert_eq!(
            of(part_shown((3840.0, 2160.0), (1920.0, 1080.0))),
            (0.0, 0.0, 3840.0, 2160.0)
        );
        assert_eq!(
            of(part_shown((2000.0, 1000.0), (1000.0, 1000.0))),
            (500.0, 0.0, 1500.0, 1000.0)
        );
        assert_eq!(
            of(part_shown((1000.0, 1999.0), (1000.0, 1000.0))),
            (0.0, 333.0, 1000.0, 1333.0)
        );
    }

    #[test]
    fn the_masks_cover_the_screen_in_the_end_and_none_of_it_first() {
        let corners = |(w, h): (u32, u32)| [(0, 0), (w, 0), (0, h), (w, h)].map(|(x, y)| (x as f32, y as f32));
        for size in [(1920, 1080), (1080, 1920), (5760, 1080)] {
            // The opaque part of the circle reaches every corner, from anywhere.
            for from in [(1850, 20), (0, 0), (960, 540)] {
                let radius = circle(from, size) * MASK / 2.0 * SOLID;
                let far = |(x, y): (f32, f32)| (x - from.0 as f32).hypot(y - from.1 as f32);
                assert!(corners(size).iter().all(|c| far(*c) <= radius + 0.5));
            }
            let (scale, start, end) = front(size);
            let (half, (sin, cos)) = (scale * MASK / 2.0, SLANT.to_radians().sin_cos());
            // A point in the mask, turned: along the way of the front, and across.
            let inside = |(x, y): (f32, f32), c: Vector2| {
                let (dx, dy) = (x - c.X, y - c.Y);
                (dx * cos + dy * sin, dy * cos - dx * sin)
            };
            for c in corners(size) {
                assert!(inside(c, start).0 >= half - 0.5);
                let (along, across) = inside(c, end);
                assert!(along <= half * (2.0 * SOLID - 1.0) + 0.5 && along >= -half && across.abs() <= half);
            }
        }
    }
}
