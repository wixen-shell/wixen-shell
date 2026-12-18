//! Direct2D / DirectWrite helpers shared by the surfaces Wixen-Shell draws: the bar, its panels,
//! the launcher and the overview.
//!
//! Colours are `0xRRGGBB` plus an opacity (0 to 1). Sizes are in physical pixels: the process
//! is per-monitor DPI aware and every render target is created at 96 DPI.

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::Vector2;

use crate::sys::win32::wide;

/// The icon font of Windows 11 (glyphs of the bar, panels, launcher and overview).
pub const ICON_FONT: &str = "Segoe Fluent Icons";

/// `0xRRGGBB` with opacity `alpha` as a Direct2D colour.
pub fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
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

/// The Direct2D and DirectWrite factories a surface draws with.
pub fn factories() -> Option<(ID2D1Factory, IDWriteFactory)> {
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

/// A render target drawing on window `hwnd`, of `size` pixels. `transparent`: premultiplied
/// alpha (rounded, translucent windows); otherwise the window is fully painted.
pub fn hwnd_target(
    d2d: &ID2D1Factory,
    hwnd: HWND,
    size: (i32, i32),
    transparent: bool,
) -> Option<ID2D1HwndRenderTarget> {
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: if transparent {
                D2D1_ALPHA_MODE_PREMULTIPLIED
            } else {
                D2D1_ALPHA_MODE_IGNORE
            },
        },
        // Physical pixels (the process is per-monitor DPI aware).
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    let window = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: pixel_size(size),
        presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
    };
    // SAFETY: both property structures are fully initialised and outlive the call.
    unsafe { d2d.CreateHwndRenderTarget(&props, &window).ok() }
}

/// Resize `target` to `size` pixels if it is not that size already.
pub fn fit_target(target: &ID2D1HwndRenderTarget, size: (i32, i32)) {
    let size = pixel_size(size);
    // SAFETY: plain COM calls on a live render target.
    unsafe {
        let current = target.GetPixelSize();
        if current.width != size.width || current.height != size.height {
            let _ = target.Resize(&size);
        }
    }
}

fn pixel_size((w, h): (i32, i32)) -> D2D_SIZE_U {
    D2D_SIZE_U {
        width: w.max(1) as u32,
        height: h.max(1) as u32,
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
    if px.len() != (size * size * 4) as usize {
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
    let size_u = D2D_SIZE_U {
        width: size,
        height: size,
    };
    // SAFETY: `px` holds `size` rows of `size * 4` bytes, copied by the call.
    unsafe {
        rt.CreateBitmap(size_u, Some(px.as_ptr() as *const _), size * 4, &props)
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

/// A window's factories, text formats (`F`) and render target: the formats are made again when
/// the scale or the font changes, the target when the device is lost.
pub struct Surface<F> {
    d2d: ID2D1Factory,
    pub dw: IDWriteFactory,
    /// Screen scaling the formats were made for.
    pub scale: f32,
    font: String,
    formats: F,
    target: Option<ID2D1HwndRenderTarget>,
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
            *surface = factories().and_then(|(d2d, dw)| {
                let formats = make(&dw, font, scale)?;
                Some(Surface {
                    d2d,
                    dw,
                    scale,
                    font: font.to_string(),
                    formats,
                    target: None,
                })
            });
        }
        surface.as_mut()
    }

    /// The render target of `hwnd`, `size` pixels, and whether it is new: bitmaps made on the
    /// previous one must be dropped.
    pub fn target(&mut self, hwnd: HWND, size: (i32, i32)) -> Option<(ID2D1RenderTarget, bool)> {
        let fresh = self.target.is_none();
        match &self.target {
            None => self.target = hwnd_target(&self.d2d, hwnd, size, true),
            Some(target) => fit_target(target, size),
        }
        Some((self.target.clone()?.into(), fresh))
    }

    /// The device was lost (sleep, driver update): the next `target` makes a new one.
    pub fn lost(&mut self) {
        self.target = None;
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
}

/// Segoe Fluent Icons glyphs of the bar and its panels (one place, so both show the same).
pub mod glyph {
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
    pub const PERSON: char = '\u{E77B}';
    pub const PHOTO: char = '\u{E91B}';
    /// The `share` module.
    pub const SCREEN: char = '\u{E7F4}';
    /// The `layout` module: tiled as usual, `focus` mode.
    pub const TILES: char = '\u{E8A9}';
    pub const FOCUS: char = '\u{E890}';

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
    }
}
