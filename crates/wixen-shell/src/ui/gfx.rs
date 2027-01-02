//! Direct2D / DirectWrite helpers shared by the surfaces Wixen-Shell draws: the bar, its panels,
//! the launcher and the overview.
//!
//! Colours are `0xRRGGBB` plus an opacity (0 to 1). Sizes are in physical pixels: the process
//! is per-monitor DPI aware and every render target is created at 96 DPI.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory1, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::Vector2;

use crate::sys::win32::wide;
use crate::ui::pane::{Look, Pane};
use crate::ui::recolor;

/// The icon font of Windows 11 (glyphs of the bar, panels, launcher and overview).
pub const ICON_FONT: &str = "Segoe Fluent Icons";

/// `0xRRGGBB` with opacity `alpha` as a Direct2D colour, or what shows for now in its place ([`recolor`]).
pub fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    let rgb = recolor::shown(rgb);
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

/// `a` moved towards `b` by `t` (0 to 1).
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xFF) as f32, ((b >> s) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// The rectangle between `left`..`right` and `top`..`bottom`.
pub fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

thread_local! {
    /// (One pair: a shape made by a factory draws on the targets of that factory only.)
    static FACTORIES: Option<(ID2D1Factory1, IDWriteFactory)> = create_factories();
}

/// The Direct2D and DirectWrite factories everything on this thread is drawn with.
pub fn factories() -> Option<(ID2D1Factory1, IDWriteFactory)> {
    FACTORIES.with(Clone::clone)
}

fn create_factories() -> Option<(ID2D1Factory1, IDWriteFactory)> {
    // SAFETY: factory creation takes no pointers.
    unsafe {
        let d2d = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let dw = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        Some((d2d, dw))
    }
}

/// A single-line text format of `size` pixels, top-aligned. `ellipsis`: text cut at the layout
/// width ends with "…".
pub fn text_format(
    dw: &IDWriteFactory,
    family: &str,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
    ellipsis: bool,
) -> Option<IDWriteTextFormat> {
    let family = wide(family);
    // SAFETY: `family` is a null-terminated string alive for the call.
    unsafe {
        let format = dw
            .CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )
            .ok()?;
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        if ellipsis {
            if let Ok(sign) = dw.CreateEllipsisTrimmingSign(&format) {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = format.SetTrimming(&trimming, &sign);
            }
        }
        Some(format)
    }
}

/// `text` laid out with `format` in a box `max_width` wide.
pub fn layout(
    dw: &IDWriteFactory,
    text: &str,
    format: &IDWriteTextFormat,
    max_width: f32,
) -> Option<IDWriteTextLayout> {
    let text: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: `text` is alive for the call (the layout copies it).
    unsafe { dw.CreateTextLayout(&text, format, max_width.max(1.0), 1000.0).ok() }
}

/// A premultiplied BGRA `size` × `size` picture as a bitmap of `rt` (None if `px` is not that size).
pub fn bitmap(rt: &ID2D1RenderTarget, size: u32, px: &[u8]) -> Option<ID2D1Bitmap> {
    picture(rt, (size, size), px)
}

/// The same, `width` × `height`.
pub fn picture(rt: &ID2D1RenderTarget, (width, height): (u32, u32), px: &[u8]) -> Option<ID2D1Bitmap> {
    if px.len() != (width * height * 4) as usize {
        return None;
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let size = D2D_SIZE_U { width, height };
    // SAFETY: `px` holds `height` rows of `width * 4` bytes, copied by the call.
    unsafe {
        rt.CreateBitmap(size, Some(px.as_ptr() as *const _), width * 4, &props)
            .ok()
    }
}

/// `0xRRGGBB` as a GDI colour (`0x00BBGGRR`).
pub fn colorref(rgb: u32) -> windows::Win32::Foundation::COLORREF {
    windows::Win32::Foundation::COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF))
}

/// Size of a laid-out text.
pub fn metrics(layout: &IDWriteTextLayout) -> DWRITE_TEXT_METRICS {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: writes into `metrics` only.
    unsafe {
        let _ = layout.GetMetrics(&mut metrics);
    }
    metrics
}

/// A window's text formats (`F`) and pane: the formats are made again when the scale or the font
/// changes, the pane when the device is lost.
pub struct Surface<F> {
    pub dw: IDWriteFactory,
    /// Screen scaling the formats were made for.
    pub scale: f32,
    font: String,
    formats: F,
    pane: Option<Pane>,
}

impl<F> std::ops::Deref for Surface<F> {
    type Target = F;
    fn deref(&self) -> &F {
        &self.formats
    }
}

impl<F> Surface<F> {
    /// `surface`, made again (formats from `make(dw, font, scale)`) if its scale or font changed.
    pub fn ensure<'a>(
        surface: &'a mut Option<Self>,
        scale: f32,
        font: &str,
        make: impl FnOnce(&IDWriteFactory, &str, f32) -> Option<F>,
    ) -> Option<&'a mut Self> {
        if surface.as_ref().is_none_or(|s| s.scale != scale || s.font != font) {
            *surface = factories().and_then(|(_, dw)| {
                let formats = make(&dw, font, scale)?;
                Some(Surface {
                    dw,
                    scale,
                    font: font.to_string(),
                    formats,
                    pane: None,
                })
            });
        }
        surface.as_mut()
    }

    /// What draws on `hwnd`, `size` pixels with that `look`, and whether it is new: bitmaps made on
    /// the previous one must be dropped.
    pub fn target(&mut self, hwnd: HWND, size: (i32, i32), look: Look) -> Option<(ID2D1RenderTarget, bool)> {
        if self.pane.as_mut().is_some_and(|p| p.fit(size, look).is_err()) {
            self.lost();
        }
        let fresh = self.pane.is_none();
        if fresh {
            let pane = Pane::new(hwnd, size, look);
            self.pane = pane.inspect_err(|e| tracing::warn!("cannot draw a window: {e}")).ok();
        }
        Some((self.pane.as_ref()?.rt.clone().into(), fresh))
    }

    /// What is behind the window of the last `target` is blurred at `opacity` (0 to 1) from now on.
    pub fn fade_blur(&self, opacity: f32) {
        // (Device lost: `show` sees it.)
        let _ = self.pane.as_ref().map(|p| p.fade_blur(opacity));
    }

    /// [`Pane::slide`].
    pub fn slide(&self, by: (f32, f32)) {
        let _ = self.pane.as_ref().map(|p| p.slide(by));
    }

    /// [`Pane::bare`].
    pub fn bare(&mut self, bare: bool) {
        let _ = self.pane.as_mut().map(|p| p.bare(bare));
    }

    /// [`Pane::veil`].
    pub fn veil(&self, opacity: f32, part: Option<D2D_RECT_F>) {
        let _ = self.pane.as_ref().map(|p| p.veil(opacity, part));
    }

    /// Show what was drawn on the target (`drawn`: its `EndDraw` succeeded). Returns false when the
    /// device was lost (sleep, driver update): the next `target` makes a new one.
    pub fn show(&mut self, drawn: bool) -> bool {
        let shown = drawn && self.pane.as_ref().is_some_and(|p| p.present().is_ok());
        if !shown {
            self.lost();
        }
        shown
    }

    fn lost(&mut self) {
        if let Some(pane) = self.pane.take() {
            pane.lost();
        }
    }
}

/// Draws on a render target between `BeginDraw` and `EndDraw` (which the caller makes).
pub struct Canvas<'a> {
    pub rt: ID2D1RenderTarget,
    dw: &'a IDWriteFactory,
    /// Multiplies every opacity (a surface fading in).
    opacity: f32,
}

impl<'a> Canvas<'a> {
    pub fn new(rt: ID2D1RenderTarget, dw: &'a IDWriteFactory) -> Self {
        Canvas { rt, dw, opacity: 1.0 }
    }

    /// Everything drawn at `opacity` times its own opacity.
    pub fn with_opacity(self, opacity: f32) -> Self {
        Canvas { opacity, ..self }
    }

    /// The same, for what is drawn at `opacity` times its own.
    pub fn faded(&self, opacity: f32) -> Canvas<'a> {
        Canvas {
            rt: self.rt.clone(),
            dw: self.dw,
            opacity: self.opacity * opacity,
        }
    }

    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    pub fn brush(&self, rgb: u32, alpha: f32) -> Option<ID2D1SolidColorBrush> {
        // SAFETY: plain COM call; the colour is copied.
        unsafe {
            self.rt
                .CreateSolidColorBrush(&color(rgb, alpha * self.opacity), None)
                .ok()
        }
    }

    /// Fill `rect`, with rounded corners of `radius` if it is not 0.
    pub fn fill(&self, rect: D2D_RECT_F, radius: f32, rgb: u32, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let Some(brush) = self.brush(rgb, alpha) else { return };
        // SAFETY: plain drawing calls with values that outlive them.
        unsafe {
            if radius > 0.0 {
                let rounded = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillRoundedRectangle(&rounded, &brush);
            } else {
                self.rt.FillRectangle(&rect, &brush);
            }
        }
    }

    /// Outline `rect` (rounded corners of `radius`) with a line `width` pixels wide.
    pub fn stroke(&self, rect: D2D_RECT_F, radius: f32, width: f32, rgb: u32, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let Some(brush) = self.brush(rgb, alpha) else { return };
        let rounded = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: plain drawing call with values that outlive it.
        unsafe { self.rt.DrawRoundedRectangle(&rounded, &brush, width, None) };
    }

    /// Fill the circle of `radius` around `center`.
    pub fn fill_circle(&self, center: (f32, f32), radius: f32, rgb: u32, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let Some(brush) = self.brush(rgb, alpha) else { return };
        let ellipse = D2D1_ELLIPSE {
            point: Vector2 {
                X: center.0,
                Y: center.1,
            },
            radiusX: radius,
            radiusY: radius,
        };
        // SAFETY: plain drawing call with values that outlive it.
        unsafe { self.rt.FillEllipse(&ellipse, &brush) };
    }

    /// Draw a part of the circle of `radius` around `center`, with a line `width` pixels wide and round
    /// ends: from the first of `turns` on, the second further clockwise (0 is its right, 0.25 its bottom).
    pub fn arc(&self, center: (f32, f32), radius: f32, turns: (f32, f32), width: f32, rgb: u32, alpha: f32) {
        let (Some(brush), Some((factory, _))) = (self.brush(rgb, alpha), factories()) else {
            return;
        };
        let at = |turns: f32| Vector2 {
            X: center.0 + radius * (turns * std::f32::consts::TAU).cos(),
            Y: center.1 + radius * (turns * std::f32::consts::TAU).sin(),
        };
        use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_SIZE_F};
        use windows::Win32::Graphics::Direct2D::{
            D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
            D2D1_STROKE_STYLE_PROPERTIES1, D2D1_SWEEP_DIRECTION_CLOCKWISE,
        };
        // (A whole turn would end where it begins: nothing.)
        let (from, length) = (turns.0, turns.1.clamp(0.0, 0.9999));
        let caps = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            ..Default::default()
        };
        let arc = D2D1_ARC_SEGMENT {
            point: at(from + length),
            size: D2D_SIZE_F {
                width: radius,
                height: radius,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: if length > 0.5 {
                D2D1_ARC_SIZE_LARGE
            } else {
                D2D1_ARC_SIZE_SMALL
            },
        };
        // SAFETY: COM calls on a path of our own, closed before it is drawn.
        unsafe {
            let Ok(path) = factory.CreatePathGeometry() else { return };
            let Ok(sink) = path.Open() else { return };
            sink.BeginFigure(at(from), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&arc);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                if let Ok(style) = factory.CreateStrokeStyle(&caps, None) {
                    self.rt.DrawGeometry(&path, &brush, width, &style);
                }
            }
        }
    }

    /// `text` laid out with `format` in a box `max_width` wide, and its size.
    pub fn layout(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        max_width: f32,
    ) -> Option<(IDWriteTextLayout, DWRITE_TEXT_METRICS)> {
        let layout = layout(self.dw, text, format, max_width)?;
        let metrics = metrics(&layout);
        Some((layout, metrics))
    }

    /// Draw a laid-out text with its top-left corner at `at`.
    pub fn draw_text(&self, layout: &IDWriteTextLayout, at: (f32, f32), rgb: u32, alpha: f32) {
        if alpha <= 0.0 {
            return;
        }
        let Some(brush) = self.brush(rgb, alpha) else { return };
        let origin = Vector2 { X: at.0, Y: at.1 };
        // SAFETY: plain drawing call with values that outlive it.
        unsafe {
            self.rt
                .DrawTextLayout(origin, layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP)
        };
    }

    /// `text` from `at.0`, vertically centred on `at.1` (on a whole pixel, so that it stays
    /// sharp), at most `max_width` wide (cut beyond); returns its width.
    pub fn text_centered(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        at: (f32, f32),
        max_width: f32,
        rgb: u32,
        alpha: f32,
    ) -> f32 {
        let Some((layout, metrics)) = self.layout(text, format, max_width) else {
            return 0.0;
        };
        self.draw_text(&layout, (at.0, (at.1 - metrics.height / 2.0).round()), rgb, alpha);
        metrics.widthIncludingTrailingWhitespace
    }

    /// `text` in the middle of `r` (on whole pixels), cut at its sides.
    pub fn text_in(&self, text: &str, format: &IDWriteTextFormat, r: D2D_RECT_F, rgb: u32, alpha: f32) {
        if let Some((layout, m)) = self.layout(text, format, r.right - r.left) {
            let at = (
                (r.left + (r.right - r.left - m.width) / 2.0).round(),
                (r.top + (r.bottom - r.top - m.height) / 2.0).round(),
            );
            self.draw_text(&layout, at, rgb, alpha);
        }
    }
}

/// Segoe Fluent Icons glyphs of the bar and its panels (one place, so both show the same).
pub mod glyph {
    /// The `layout` module and its menu.
    pub fn layout(mode: wixen_core::layout::Mode) -> char {
        use wixen_core::layout::Mode::*;
        match mode {
            Dwindle => TILES,
            Master => '\u{E90D}',
            Scrolling => '\u{E8AB}',
            Focus => '\u{E890}',
            Floating => WINDOW,
        }
    }
    pub const WIFI: [char; 4] = ['\u{E872}', '\u{E873}', '\u{E874}', '\u{E701}'];
    pub const ETHERNET: char = '\u{E839}';
    pub const OFFLINE: char = '\u{F384}';
    pub const VPN: char = '\u{E705}';
    pub const VOLUME: [char; 4] = ['\u{E992}', '\u{E993}', '\u{E994}', '\u{E995}'];
    pub const MUTE: char = '\u{E74F}';
    pub const BELL: char = '\u{EA8F}';
    pub const BELL_SOLID: char = '\u{F2A5}';
    pub const CHEVRON_LEFT: char = '\u{E76B}';
    pub const CHEVRON_RIGHT: char = '\u{E76C}';
    pub const SETTINGS: char = '\u{E713}';
    pub const MIXER: char = '\u{E9E9}';
    pub const CHECK: char = '\u{E73E}';
    pub const SPEAKER: char = '\u{E7F5}';
    pub const MUSIC: char = '\u{EC4F}';
    pub const PAUSE: char = '\u{E769}';
    pub const PLAY: char = '\u{E768}';
    pub const PREVIOUS: char = '\u{E892}';
    pub const NEXT: char = '\u{E893}';
    pub const OPEN: char = '\u{E8A7}';
    /// The menu of the `wallpaper` module.
    pub const BLOCKED: char = '\u{E733}';
    /// No longer never shown again.
    pub const UNDO: char = '\u{E7A7}';
    pub const INFO: char = '\u{E946}';
    pub const PERSON: char = '\u{E77B}';
    pub const PHOTO: char = '\u{E91B}';
    /// The `share` module.
    pub const SCREEN: char = '\u{E7F4}';
    pub const TILES: char = '\u{E8A9}';
    /// The `power` module's panel: brightness, energy saver, the power modes from the least power
    /// to the most, the screen kept on, the battery's health.
    pub const BRIGHTNESS: char = '\u{E706}';
    pub const LEAF: char = '\u{E8BE}';
    pub const MODES: [char; 3] = ['\u{EC48}', '\u{EC49}', '\u{EC4A}'];
    pub const CUP: char = '\u{EC32}';
    pub const HEALTH: char = '\u{E95E}';
    /// The windows panel: the buttons of a line, then what the menu of a window does.
    pub const MINIMIZE: char = '\u{E921}';
    pub const RESTORE: char = '\u{E923}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const ADD: char = '\u{E710}';
    pub const WINDOW: char = '\u{E7C4}';
    pub const PIN: char = '\u{E718}';
    pub const UNPIN: char = '\u{E77A}';
    /// The dashboard: its tabs, how long the session has been open.
    pub const CALENDAR: char = '\u{E787}';
    pub const SPEED: char = '\u{EC4A}';
    pub const CLOCK: char = '\u{E917}';
    pub const APPS: char = '\u{E71D}';
    pub const TRAFFIC: char = '\u{E968}';

    /// A battery filled by tenths, with a bolt while `plugged` in, else a leaf while the energy
    /// saver is on (`saver`).
    pub fn battery(percent: u8, plugged: bool, saver: bool) -> char {
        const PLAIN: [char; 11] = [
            '\u{E850}', '\u{E851}', '\u{E852}', '\u{E853}', '\u{E854}', '\u{E855}', '\u{E856}', '\u{E857}', '\u{E858}',
            '\u{E859}', '\u{E83F}',
        ];
        const BOLT: [char; 11] = [
            '\u{E85A}', '\u{E85B}', '\u{E85C}', '\u{E85D}', '\u{E85E}', '\u{E85F}', '\u{E860}', '\u{E861}', '\u{E862}',
            '\u{E83E}', '\u{EA93}',
        ];
        const SAVER: [char; 11] = [
            '\u{E863}', '\u{E864}', '\u{E865}', '\u{E866}', '\u{E867}', '\u{E868}', '\u{E869}', '\u{E86A}', '\u{E86B}',
            '\u{EA94}', '\u{EA95}',
        ];
        let set = match (plugged, saver) {
            (true, _) => BOLT,
            (false, true) => SAVER,
            (false, false) => PLAIN,
        };
        set[(percent as usize + 5).min(100) / 10]
    }

    /// Wi-Fi signal for a quality of 0..100: one more bar per quarter.
    pub fn wifi(quality: u8) -> char {
        WIFI[(quality as usize / 25).min(3)]
    }

    /// A speaker with as many waves as the level (0..1), none at 0.
    pub fn volume(level: f32) -> char {
        VOLUME[if level <= 0.001 {
            0
        } else {
            ((level * 3.0).ceil() as usize).clamp(1, 3)
        }]
    }

    #[cfg(test)]
    #[test]
    fn levels() {
        assert_eq!(
            [0, 24, 25, 50, 75, 100].map(wifi),
            [WIFI[0], WIFI[0], WIFI[1], WIFI[2], WIFI[3], WIFI[3]]
        );
        assert_eq!(
            [0.0, 0.2, 0.5, 1.0].map(volume),
            [VOLUME[0], VOLUME[1], VOLUME[2], VOLUME[3]]
        );
        assert_eq!(
            [0, 4, 5, 54, 94, 95, 100].map(|p| battery(p, false, false)),
            ['\u{E850}', '\u{E850}', '\u{E851}', '\u{E855}', '\u{E859}', '\u{E83F}', '\u{E83F}']
        );
        assert_eq!(battery(100, true, true), '\u{EA93}');
        assert_eq!(battery(100, false, true), '\u{EA95}');
    }
}
