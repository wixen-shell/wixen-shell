//! What a window of ours shows, put on the screen by Windows' compositor: a picture drawn with
//! Direct2D over what is behind the window, blurred live at any radius (`Windows.UI.Composition`;
//! the acrylic of DWM has a radius of its own, and goes grey at times).
//!
//! The window must be made without a surface of its own (`WS_EX_NOREDIRECTIONBITMAP`), which would
//! hide what is behind it. Its DWM thumbnails go over the picture.

use std::cell::RefCell;

use windows::core::{implement, Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue, Size};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::System::DispatcherQueueController;
use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL, HMODULE, HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, ID2D1Device, ID2D1DeviceContext, ID2D1RenderTarget, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::UI::Color;
use windows::UI::Composition::Core::CompositorController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionClip, CompositionEffectSourceParameter, CompositionStretch, CompositionSurfaceBrush, Compositor,
    ContainerVisual, ShapeVisual, SpriteVisual,
};
use windows_numerics::{Matrix3x2, Vector2, Vector3};
use wixen_core::config::{BarConfig, Glass};

use crate::sys::win32;
use crate::ui::gfx;

/// How a window looks around its picture.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// What is behind it is blurred by that much (pixels at 100 % scaling; 0: not blurred).
    pub blur: i32,
    /// That blur comes little by little from the top of the window, whole from that part of its height
    /// (0..1) on; not there before the first [`Pane::fade_blur`].
    pub rise: Option<f32>,
    /// A thin border of that colour, along the round corners of the window.
    pub border: Option<u32>,
    /// That colour at that opacity (0..1) over what is behind it, under its picture: the compositor
    /// draws it, and the border with it ([`Pane::bare`]).
    pub ground: Option<(u32, f32)>,
}

impl Look {
    /// A panel with background `glass`, square and without border at the screen's edge
    /// (`square`), else round with a subtle one.
    pub fn new(bar: &BarConfig, glass: Glass, square: bool) -> Look {
        Look {
            blur: blur_size(glass),
            rise: None,
            border: (!square).then(|| gfx::mix(bar.background, bar.text, 0.18)),
            ground: None,
        }
    }
}

/// Radius of the round corners Windows gives a window (pixels at 100 % scaling).
pub const CORNER: f32 = 8.0;

/// The blur of `glass` (0: none).
pub fn blur_size(glass: Glass) -> i32 {
    if glass.blur {
        glass.blur_size
    } else {
        0
    }
}

/// Window `h`, drawn by a [`Pane`], with round corners or square ones, and without the border of
/// DWM: it would be blurred with what is behind the window.
pub fn style_window(h: HWND, round: bool) {
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    // 2 = round, 1 = square.
    win32::dwm_set(h, DWMWA_WINDOW_CORNER_PREFERENCE, &(if round { 2u32 } else { 1u32 }));
    win32::dwm_set(h, DWMWA_BORDER_COLOR, &DWMWA_COLOR_NONE);
}

/// The devices every window of this thread is drawn with.
#[derive(Clone)]
struct Gpu {
    /// (Commits when told to: what is drawn before a window is shown is there when it shows.)
    controller: CompositorController,
    compositor: Compositor,
    d3d: ID3D11Device,
    d2d: ID2D1Device,
    /// The compositor needs one on its thread.
    _queue: Option<DispatcherQueueController>,
}

thread_local! {
    static GPU: RefCell<Option<Gpu>> = const { RefCell::new(None) };
}

fn gpu() -> Result<Gpu> {
    GPU.with(|g| {
        if let Some(gpu) = g.borrow().as_ref() {
            return Ok(gpu.clone());
        }
        let gpu = create_gpu()?;
        *g.borrow_mut() = Some(gpu.clone());
        Ok(gpu)
    })
}

fn create_gpu() -> Result<Gpu> {
    // SAFETY: COM calls with initialised arguments, alive for the calls.
    unsafe {
        // The compositor is a COM object. (Fails if the thread has that already, in either kind.)
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        // (Fails if the thread has one already, which does as well.)
        let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })
        .ok();
        let controller = CompositorController::new()?;
        let create = |driver, flags| {
            let mut d3d = None;
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                None,
            )?;
            d3d.ok_or_else(|| windows::core::Error::from(E_NOTIMPL))
        };
        // Without the driver's own threads: asleep since the last drawing, they held the next one up
        // for one or two images (Intel), and with it the windows' animation, on this thread too.
        let alone = D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
        // (No graphics card, as in a virtual machine: Windows' software renderer, slow on one thread.)
        let d3d: ID3D11Device = create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT | alone)
            .or_else(|_| create(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT))?;
        let (factory, _) = gfx::factories().ok_or_else(|| windows::core::Error::from(E_NOTIMPL))?;
        let d2d = factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
        Ok(Gpu {
            compositor: controller.Compositor()?,
            controller,
            d3d,
            d2d,
            _queue: queue,
        })
    }
}

/// Everything changed since the last time shows, on all the windows of this thread in one image.
pub fn commit() -> Result<()> {
    GPU.with(|g| g.borrow().as_ref().map_or(Ok(()), |g| g.controller.Commit()))
}

/// Drop the devices before exit (see `overview::release_graphics`), after the windows' own.
pub fn release_graphics() {
    GPU.with(|g| g.borrow_mut().take());
}

/// The border of a window: its colour, the size of the window and its scaling.
#[derive(Clone, Copy, PartialEq)]
struct Border {
    rgb: u32,
    size: (u32, u32),
    scale: f32,
}

/// What is behind a window, blurred or not, under a colour or a picture.
pub struct Backdrop {
    gpu: Gpu,
    hwnd: HWND,
    target: DesktopWindowTarget,
    root: ContainerVisual,
    blur: Option<SpriteVisual>,
    /// The blur it has, in pixels, and from where it is whole ([`Look::rise`]).
    blurred: (f32, Option<f32>),
    /// The colour over it, with its visual.
    ground: Option<((u32, f32), SpriteVisual)>,
    /// The border over that, with its visual.
    border: Option<(Border, ShapeVisual)>,
    /// None of these for now ([`Backdrop::bare`]).
    bare: bool,
}

impl Backdrop {
    pub fn new(hwnd: HWND) -> Result<Backdrop> {
        let gpu = gpu()?;
        // SAFETY: a window of this thread.
        let target = unsafe {
            gpu.compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, false)?
        };
        let root = gpu.compositor.CreateContainerVisual()?;
        // As large as the window, whatever its size.
        root.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        target.SetRoot(&root)?;
        Ok(Backdrop {
            gpu,
            hwnd,
            target,
            root,
            blur: None,
            blurred: (0.0, None),
            ground: None,
            border: None,
            bare: false,
        })
    }

    /// What its visuals are made with, the one they all go in, and its blur.
    pub(super) fn parts(&self) -> (&Compositor, &ContainerVisual, Option<&SpriteVisual>) {
        (&self.gpu.compositor, &self.root, self.blur.as_ref())
    }

    /// A picture of `size` pixels for its visuals, as `draw` draws it (from (0, 0)), shown at that
    /// size from their top left corner.
    pub(super) fn picture(
        &self,
        size: (u32, u32),
        draw: impl FnOnce(&ID2D1DeviceContext) -> Result<()>,
    ) -> Result<CompositionSurfaceBrush> {
        let c = &self.gpu.compositor;
        // SAFETY: COM calls with initialised arguments, alive for the calls.
        unsafe {
            let device = c.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&self.gpu.d2d)?;
            let surface = device.CreateDrawingSurface(
                Size {
                    Width: size.0 as f32,
                    Height: size.1 as f32,
                },
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                DirectXAlphaMode::Premultiplied,
            )?;
            let drawing: ICompositionDrawingSurfaceInterop = surface.cast()?;
            // (It may be a part of a larger one.)
            let mut at = POINT::default();
            let rt: ID2D1DeviceContext = drawing.BeginDraw(None, &mut at)?;
            rt.SetDpi(96.0, 96.0);
            rt.SetTransform(&Matrix3x2::translation(at.x as f32, at.y as f32));
            let drawn = draw(&rt);
            drawing.EndDraw()?;
            drawn?;
            let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
            brush.SetStretch(CompositionStretch::None)?;
            brush.SetHorizontalAlignmentRatio(0.0)?;
            brush.SetVerticalAlignmentRatio(0.0)?;
            Ok(brush)
        }
    }

    /// Scaling of its monitor.
    pub(super) fn scale(&self) -> f32 {
        // SAFETY: a plain query.
        unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0
    }

    /// Blur what is behind by `size` (pixels at 100 % scaling; 0: not at all), little by little from the
    /// top with `rise` ([`Look::rise`]).
    pub fn set_blur(&mut self, size: i32, rise: Option<f32>) -> Result<()> {
        let deviation = size as f32 * self.scale();
        if self.blurred == (deviation, rise) {
            return Ok(());
        }
        if let Some(v) = self.blur.take() {
            self.root.Children()?.Remove(&v)?;
        }
        if deviation > 0.0 {
            let c = &self.gpu.compositor;
            let behind = HSTRING::from("behind");
            let source = CompositionEffectSourceParameter::Create(&behind)?.cast()?;
            let effect: IGraphicsEffect = Blur { deviation, source }.into();
            let brush = c.CreateEffectFactory(&effect)?.CreateBrush()?;
            brush.SetSourceParameter(&behind, &c.CreateBackdropBrush()?)?;
            let v = self.sprite()?;
            match rise {
                Some(whole) => {
                    let mask = self.picture((1, RISE), |rt| draw_rise(rt, whole))?;
                    mask.SetStretch(CompositionStretch::Fill)?;
                    let masked = c.CreateMaskBrush()?;
                    masked.SetSource(&brush)?;
                    masked.SetMask(&mask)?;
                    v.SetBrush(&masked)?;
                    v.SetOpacity(0.0)?;
                }
                None => v.SetBrush(&brush)?,
            }
            v.SetIsVisible(!self.bare)?;
            self.root.Children()?.InsertAtBottom(&v)?;
            self.blur = Some(v);
        }
        self.blurred = (deviation, rise);
        self.commit()
    }

    /// Cover what is behind with a colour at an opacity (0..1), blurred or not.
    pub fn set_ground(&mut self, ground: Option<(u32, f32)>) -> Result<()> {
        if self.ground.as_ref().map(|(g, _)| *g) == ground {
            return Ok(());
        }
        let children = self.root.Children()?;
        if let Some((_, v)) = self.ground.take() {
            children.Remove(&v)?;
        }
        if let Some((rgb, opacity)) = ground {
            let v = self.sprite()?;
            v.SetBrush(&self.gpu.compositor.CreateColorBrushWithColor(color(rgb, opacity))?)?;
            v.SetIsVisible(!self.bare)?;
            match &self.blur {
                Some(blur) => children.InsertAbove(&v, blur)?,
                None => children.InsertAtBottom(&v)?,
            }
            self.ground = Some(((rgb, opacity), v));
        }
        self.commit()
    }

    /// Over its colour, a thin line of colour `border` along the round corners of the window, which is
    /// `size` pixels.
    fn set_border(&mut self, border: Option<u32>, size: (u32, u32)) -> Result<()> {
        let scale = self.scale();
        let border = border.map(|rgb| Border { rgb, size, scale });
        if self.border.as_ref().map(|(b, _)| *b) == border {
            return Ok(());
        }
        let children = self.root.Children()?;
        if let Some((_, v)) = self.border.take() {
            children.Remove(&v)?;
        }
        if let Some(new) = border {
            let c = &self.gpu.compositor;
            let width = scale.floor();
            let line = c.CreateRoundedRectangleGeometry()?;
            let (at, radius) = (width / 2.0, CORNER * scale - width / 2.0);
            line.SetOffset(Vector2 { X: at, Y: at })?;
            line.SetSize(Vector2 {
                X: size.0 as f32 - width,
                Y: size.1 as f32 - width,
            })?;
            line.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
            let stroke = c.CreateSpriteShapeWithGeometry(&line)?;
            stroke.SetStrokeBrush(&c.CreateColorBrushWithColor(color(new.rgb, 1.0))?)?;
            stroke.SetStrokeThickness(width)?;
            let v = c.CreateShapeVisual()?;
            v.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
            v.Shapes()?.Append(&stroke)?;
            v.SetIsVisible(!self.bare)?;
            match &self.ground {
                Some((_, ground)) => children.InsertAbove(&v, ground)?,
                None => children.InsertAtBottom(&v)?,
            }
            self.border = Some((new, v));
        }
        self.commit()
    }

    /// Without its blur, its colour and its border while `bare`, from the next [`commit`].
    fn bare(&mut self, bare: bool) -> Result<()> {
        self.bare = bare;
        for v in self.blur.iter().chain(self.ground.iter().map(|(_, v)| v)) {
            v.SetIsVisible(!bare)?;
        }
        self.border.iter().try_for_each(|(_, v)| v.SetIsVisible(!bare))
    }

    /// A visual as large as the window.
    pub(super) fn sprite(&self) -> Result<SpriteVisual> {
        let v = self.gpu.compositor.CreateSpriteVisual()?;
        v.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        Ok(v)
    }

    fn commit(&self) -> Result<()> {
        self.gpu.controller.Commit()
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        // (Now: a window has one target at a time, and the next may be for the same window.)
        let _ = self.target.Close();
        let _ = self.commit();
    }
}

/// A window drawn with Direct2D over its [`Backdrop`].
pub struct Pane {
    back: Backdrop,
    picture: SpriteVisual,
    chain: IDXGISwapChain1,
    /// Draws on the next picture of the window, between `BeginDraw` and `EndDraw`.
    pub rt: ID2D1DeviceContext,
    size: (u32, u32),
    look: Look,
}

impl Pane {
    pub fn new(hwnd: HWND, size: (i32, i32), look: Look) -> Result<Pane> {
        let size = pixels(size);
        let mut back = Backdrop::new(hwnd)?;
        back.set_blur(look.blur, look.rise)?;
        back.set_ground(look.ground)?;
        back.set_border(look.ground.and(look.border), size)?;
        // SAFETY: COM calls with initialised arguments, alive for the calls.
        unsafe {
            let gpu = &back.gpu;
            let factory: IDXGIFactory2 = gpu.d3d.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let chain = factory.CreateSwapChainForComposition(&gpu.d3d, &desc, None)?;
            let surface = gpu
                .compositor
                .cast::<ICompositorInterop>()?
                .CreateCompositionSurfaceForSwapChain(&chain)?;
            // At its own size from the top left corner, never stretched to the window's.
            let brush = gpu.compositor.CreateSurfaceBrushWithSurface(&surface)?;
            brush.SetStretch(CompositionStretch::None)?;
            brush.SetHorizontalAlignmentRatio(0.0)?;
            brush.SetVerticalAlignmentRatio(0.0)?;
            let picture = back.sprite()?;
            picture.SetBrush(&brush)?;
            back.root.Children()?.InsertAtTop(&picture)?;
            back.commit()?;
            let rt = gpu.d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let pane = Pane {
                back,
                picture,
                chain,
                rt,
                size,
                look,
            };
            pane.aim()?;
            Ok(pane)
        }
    }

    /// Have `rt` draw on the picture to come.
    fn aim(&self) -> Result<()> {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            // Physical pixels (the process is per-monitor DPI aware).
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        // SAFETY: `props` outlives the call.
        unsafe {
            let picture: IDXGISurface = self.chain.GetBuffer(0)?;
            let bitmap = self.rt.CreateBitmapFromDxgiSurface(&picture, Some(&props))?;
            self.rt.SetTarget(&bitmap);
        }
        Ok(())
    }

    /// Stretch the picture to the window's size, whatever it is, but for `edge` pixels on each
    /// side: a border, its corners and thickness kept. The middle is not drawn.
    pub fn stretch(&self, edge: i32) -> Result<()> {
        let picture: CompositionSurfaceBrush = self.picture.Brush()?.cast()?;
        picture.SetStretch(CompositionStretch::Fill)?;
        let grid = self.back.gpu.compositor.CreateNineGridBrush()?;
        grid.SetInsets(edge as f32)?;
        grid.SetIsCenterHollow(true)?;
        grid.SetSource(&picture)?;
        self.picture.SetBrush(&grid)?;
        self.back.commit()
    }

    /// What is behind it is blurred at `opacity` (0: seen as it is, to 1).
    pub fn fade_blur(&self, opacity: f32) -> Result<()> {
        let Some(blur) = &self.back.blur else { return Ok(()) };
        if blur.Opacity()? != opacity {
            blur.SetOpacity(opacity)?;
            self.back.commit()?;
        }
        Ok(())
    }

    /// Only its picture shows while `bare`, without what [`Look`] puts under it, from the next
    /// [`commit`].
    pub fn bare(&mut self, bare: bool) -> Result<()> {
        self.back.bare(bare)
    }

    /// Its picture is that many pixels further right and lower in the window, which cuts it, from the
    /// next [`commit`].
    pub fn slide(&self, (dx, dy): (f32, f32)) -> Result<()> {
        self.picture.SetOffset(Vector3 {
            X: dx,
            Y: dy,
            ..Default::default()
        })
    }

    /// Its picture shows at `opacity` (0 to 1), and only inside `part` of it (all of it without),
    /// from the next [`commit`].
    pub fn veil(&self, opacity: f32, part: Option<D2D_RECT_F>) -> Result<()> {
        self.picture.SetOpacity(opacity)?;
        let Some(r) = part else {
            return self.picture.SetClip(None);
        };
        let c = &self.back.gpu.compositor;
        let shape = c.CreateRectangleGeometry()?;
        shape.SetOffset(Vector2 { X: r.left, Y: r.top })?;
        shape.SetSize(Vector2 {
            X: (r.right - r.left).max(0.0),
            Y: (r.bottom - r.top).max(0.0),
        })?;
        let clip = c.CreateGeometricClipWithGeometry(&shape)?;
        self.picture.SetClip(&clip.cast::<CompositionClip>()?)
    }

    /// The next picture is `size` pixels, with that `look`.
    pub fn fit(&mut self, size: (i32, i32), look: Look) -> Result<()> {
        let size = pixels(size);
        self.look = look;
        self.back.set_blur(look.blur, look.rise)?;
        self.back.set_ground(look.ground)?;
        self.back.set_border(look.ground.and(look.border), size)?;
        if self.size != size {
            // SAFETY: nothing else holds the pictures once `rt` has let go of them.
            unsafe {
                self.rt.SetTarget(None);
                self.chain
                    .ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
            }
            self.size = size;
            self.aim()?;
        }
        Ok(())
    }

    /// Show the picture just drawn (after `EndDraw`), with its border.
    pub fn present(&self) -> Result<()> {
        // SAFETY: drawing calls on our own target, then its presentation.
        unsafe {
            if let Some(rgb) = self.look.border.filter(|_| self.look.ground.is_none()) {
                let scale = self.back.scale();
                let width = scale.floor();
                let (w, h) = (self.size.0 as f32, self.size.1 as f32);
                let (at, radius) = (width / 2.0, CORNER * scale - width / 2.0);
                let line = D2D1_ROUNDED_RECT {
                    rect: gfx::rect(at, at, w - at, h - at),
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.BeginDraw();
                let brush = self.rt.CreateSolidColorBrush(&gfx::color(rgb, 1.0), None)?;
                self.rt.DrawRoundedRectangle(&line, &brush, width, None);
                self.rt.EndDraw(None, None)?;
            }
            self.chain.Present(0, DXGI_PRESENT(0)).ok()
        }
    }

    /// Its device is gone (sleep, driver update), and the picture with it.
    pub fn gone(&self) -> bool {
        // SAFETY: a plain query.
        unsafe { self.back.gpu.d3d.GetDeviceRemovedReason() }.is_err()
    }

    /// Something failed (sleep, driver update): this window's next [`Pane::new`] starts afresh, on
    /// a new device if the shared one is gone (not this window's: another one may have made it again,
    /// and draws with it).
    pub fn lost(self) {
        // SAFETY: a plain query.
        let gone = |g: &Gpu| unsafe { g.d3d.GetDeviceRemovedReason() }.is_err();
        if GPU.with(|g| g.borrow().as_ref().is_some_and(gone)) {
            release_graphics();
        }
    }
}

/// Height of the picture that says where a blur shows, stretched to the window's.
const RISE: u32 = 256;

/// Nothing at the top, to all of it from `whole` (part of its height) on: fast, then slower, else a
/// line shows where it is whole.
fn draw_rise(rt: &ID2D1DeviceContext, whole: f32) -> Result<()> {
    let stops = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0].map(|t: f32| D2D1_GRADIENT_STOP {
        position: t * whole,
        color: gfx::color(0, 1.0 - (1.0 - t) * (1.0 - t)),
    });
    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: Vector2::default(),
        endPoint: Vector2 { X: 0.0, Y: RISE as f32 },
    };
    // SAFETY: drawing calls with initialised arguments, alive for the calls.
    unsafe {
        rt.Clear(None);
        let stops = rt.cast::<ID2D1RenderTarget>()?.CreateGradientStopCollection(
            &stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        )?;
        let brush = rt.CreateLinearGradientBrush(&props, None, &stops)?;
        rt.FillRectangle(&gfx::rect(0.0, 0.0, 1.0, RISE as f32), &brush);
    }
    Ok(())
}

/// `0xRRGGBB` at `opacity` (0..1), for the compositor.
pub(super) fn color(rgb: u32, opacity: f32) -> Color {
    Color {
        A: (opacity * 255.0).round() as u8,
        R: (rgb >> 16) as u8,
        G: (rgb >> 8) as u8,
        B: rgb as u8,
    }
}

fn pixels((w, h): (i32, i32)) -> (u32, u32) {
    (w.max(1) as u32, h.max(1) as u32)
}

/// Direct2D's Gaussian blur, described to the compositor.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Blur {
    deviation: f32,
    source: IGraphicsEffectSource,
}

impl IGraphicsEffectSource_Impl for Blur_Impl {}

impl IGraphicsEffect_Impl for Blur_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::from("Blur"))
    }

    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Blur_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(&self, _: &PCWSTR, _: *mut u32, _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(3)
    }

    /// (In the order of `D2D1_GAUSSIANBLUR_PROP`.)
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(self.deviation)?,
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?,
            // Past the window's edges, more of the same: no darker edges.
            _ => PropertyValue::CreateUInt32(D2D1_BORDER_MODE_HARD.0 as u32)?,
        }
        .cast()
    }

    fn GetSource(&self, _: u32) -> Result<IGraphicsEffectSource> {
        Ok(self.source.clone())
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

#[cfg(test)]
#[test]
fn the_blur_comes_little_by_little() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
    // (Never shown.)
    let h = win32::create_tool_popup(w!("Static"), w!("")).unwrap();
    let blur = |blur| Look {
        blur,
        ..Default::default()
    };
    let mut pane = Pane::new(h, (40, 30), blur(3)).unwrap();
    let opacity = |pane: &Pane| pane.back.blur.as_ref().map(|b| b.Opacity().unwrap());
    pane.fade_blur(0.25).unwrap();
    assert_eq!(opacity(&pane), Some(0.25));
    // The same blur at the next image: still on its way.
    pane.fit((40, 30), blur(3)).unwrap();
    assert_eq!(opacity(&pane), Some(0.25));
    pane.fade_blur(1.0).unwrap();
    assert_eq!(opacity(&pane), Some(1.0));
    // None at all.
    pane.fit((40, 30), blur(0)).unwrap();
    pane.fade_blur(0.5).unwrap();
    assert_eq!(opacity(&pane), None);
    drop(pane);
    // SAFETY: a window of this test.
    let _ = unsafe { DestroyWindow(h) };
}

#[cfg(test)]
#[test]
fn a_rising_blur_waits_to_be_shown() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
    // (Never shown.)
    let h = win32::create_tool_popup(w!("Static"), w!("")).unwrap();
    let look = |rise| Look {
        blur: 3,
        rise,
        ..Default::default()
    };
    let mut pane = Pane::new(h, (40, 30), look(Some(0.8))).unwrap();
    let opacity = |pane: &Pane| pane.back.blur.as_ref().map(|b| b.Opacity().unwrap());
    let masked = |pane: &Pane| {
        let brush = pane.back.blur.as_ref().unwrap().Brush().unwrap();
        brush.cast::<windows::UI::Composition::CompositionMaskBrush>().is_ok()
    };
    assert!(masked(&pane));
    assert_eq!(opacity(&pane), Some(0.0));
    pane.fade_blur(0.5).unwrap();
    // The same at the next image: still on its way.
    pane.fit((50, 30), look(Some(0.8))).unwrap();
    assert_eq!(opacity(&pane), Some(0.5));
    // The same everywhere.
    pane.fit((50, 30), look(None)).unwrap();
    assert!(!masked(&pane));
    assert_eq!(opacity(&pane), Some(1.0));
    drop(pane);
    // SAFETY: a window of this test.
    let _ = unsafe { DestroyWindow(h) };
}

#[cfg(test)]
#[test]
fn a_bare_window_keeps_its_ground_for_later() {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
    // (Never shown.)
    let h = win32::create_tool_popup(w!("Static"), w!("")).unwrap();
    let look = |blur, opacity| Look {
        blur,
        rise: None,
        border: Some(0x444444),
        ground: Some((0x1C1C1C, opacity)),
    };
    let mut pane = Pane::new(h, (40, 30), look(3, 0.85)).unwrap();
    let shown = |pane: &Pane| {
        let b = &pane.back;
        [
            b.blur.as_ref().map(|v| v.IsVisible().unwrap()),
            b.ground.as_ref().map(|(_, v)| v.IsVisible().unwrap()),
            b.border.as_ref().map(|(_, v)| v.IsVisible().unwrap()),
        ]
    };
    assert_eq!(shown(&pane), [Some(true); 3]);
    pane.bare(true).unwrap();
    assert_eq!(shown(&pane), [Some(false); 3]);
    // Another blur, another colour, another size: still bare.
    pane.fit((50, 30), look(9, 0.5)).unwrap();
    assert_eq!(shown(&pane), [Some(false); 3]);
    pane.bare(false).unwrap();
    assert_eq!(shown(&pane), [Some(true); 3]);
    // From the bottom up: blur, colour, border, picture.
    let order: Vec<_> = pane.back.root.Children().unwrap().into_iter().collect();
    let b = &pane.back;
    let expected: [windows::UI::Composition::Visual; 4] = [
        b.blur.as_ref().unwrap().cast().unwrap(),
        b.ground.as_ref().unwrap().1.cast().unwrap(),
        b.border.as_ref().unwrap().1.cast().unwrap(),
        pane.picture.cast().unwrap(),
    ];
    assert_eq!(order, expected);
    assert_eq!(
        color(0x4CC2FF, 1.0),
        Color {
            A: 255,
            R: 0x4C,
            G: 0xC2,
            B: 0xFF
        }
    );
    drop(pane);
    // SAFETY: a window of this test.
    let _ = unsafe { DestroyWindow(h) };
}
