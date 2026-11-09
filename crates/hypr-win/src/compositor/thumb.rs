//! Backend based on DWM thumbnails: zero-copy live window images composed by DWM itself.
//!
//! The overlay is an opaque, topmost, non-activating popup covering a monitor's work area.
//! While visible it shows the wallpaper plus every window of that area as thumbnails,
//! so the real windows can be moved/resized underneath without the user seeing the relayout.

use std::sync::Once;

use anyhow::{Context, Result};
use hypr_core::geom::{Insets, Rect};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES,
    DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, BLACK_BRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::win::{to_rect, Win};

const CLASS: windows::core::PCWSTR = w!("HyprwinOverlay");

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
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

struct Thumb {
    id: isize,
    last: Rect,
    last_opacity: u8,
    /// Invisible borders of the source window (window rect -> visible frame).
    inset: Insets,
}

pub struct ThumbOverlay {
    hwnd: HWND,
    /// Screen rect covered by the overlay.
    area: Rect,
    bg: Option<isize>,
    thumbs: Vec<Thumb>,
    wins: Vec<Win>,
    visible: bool,
}

impl ThumbOverlay {
    pub fn new(area: Rect) -> Result<Self> {
        register_class();
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                CLASS,
                w!("hyprwin overlay"),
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
        Ok(Self { hwnd, area, bg: None, thumbs: Vec::new(), wins: Vec::new(), visible: false })
    }

    pub fn hwnd(&self) -> Win {
        Win::from_hwnd(self.hwnd)
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    #[allow(dead_code)] // used for monitor hotplug (M6)
    pub fn set_area(&mut self, area: Rect) {
        self.area = area;
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, area.x, area.y, area.w, area.h, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }

    /// Register the wallpaper plus `scene` (bottom-to-top, screen-space window rects).
    /// Safe to call while visible: new thumbnails are registered before old ones are dropped,
    /// and an unchanged window list only updates rects.
    pub fn begin(&mut self, scene: &[(Win, Rect)]) -> Result<()> {
        let same = self.wins.len() == scene.len() && self.wins.iter().zip(scene).all(|(a, (b, _))| a == b);
        if same && self.bg.is_some() {
            for (i, (_, r)) in scene.iter().enumerate() {
                self.set(i, *r, 255);
            }
            return Ok(());
        }
        let old_thumbs = std::mem::take(&mut self.thumbs);
        let old_bg = self.bg.take();
        self.wins = scene.iter().map(|(w, _)| *w).collect();
        unsafe {
            if let Ok(progman) = FindWindowW(w!("Progman"), None) {
                if let Ok(id) = DwmRegisterThumbnail(self.hwnd, progman) {
                    let pr = Win::from_hwnd(progman).window_rect();
                    let src = self.area.translate(-pr.x, -pr.y);
                    let props = DWM_THUMBNAIL_PROPERTIES {
                        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                        rcDestination: to_rect(Rect::new(0, 0, self.area.w, self.area.h)),
                        rcSource: to_rect(src),
                        opacity: 255,
                        fVisible: BOOL(1),
                        fSourceClientAreaOnly: BOOL(0),
                    };
                    let _ = DwmUpdateThumbnailProperties(id, &props);
                    self.bg = Some(id);
                }
            }
            for (w, r) in scene {
                match DwmRegisterThumbnail(self.hwnd, w.hwnd()) {
                    Ok(id) => {
                        if tracing::enabled!(tracing::Level::TRACE) {
                            if let Ok(sz) = windows::Win32::Graphics::Dwm::DwmQueryThumbnailSourceSize(id) {
                                tracing::trace!(
                                    "thumb src size {}x{} window={:?} frame={:?} '{}'",
                                    sz.cx,
                                    sz.cy,
                                    w.window_rect(),
                                    w.frame_rect(),
                                    w.title()
                                );
                            }
                        }
                        let mut t = Thumb { id, last: Rect::default(), last_opacity: 0, inset: w.invisible_borders() };
                        Self::apply(&mut t, self.area, *r, 255, true);
                        self.thumbs.push(t);
                    }
                    Err(e) => {
                        tracing::debug!("DwmRegisterThumbnail({:?}) failed: {e}", w);
                        self.thumbs.push(Thumb { id: 0, last: *r, last_opacity: 0, inset: Insets::default() });
                    }
                }
            }
            if let Some(id) = old_bg {
                let _ = DwmUnregisterThumbnail(id);
            }
            for t in old_thumbs {
                if t.id != 0 {
                    let _ = DwmUnregisterThumbnail(t.id);
                }
            }
        }
        Ok(())
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    fn apply(t: &mut Thumb, area: Rect, r: Rect, opacity: u8, force: bool) {
        if t.id == 0 || (!force && t.last == r && t.last_opacity == opacity) {
            return;
        }
        t.last = r;
        t.last_opacity = opacity;
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            // The thumbnail only contains the visible frame, not the invisible resize borders.
            rcDestination: to_rect(r.inset(t.inset).translate(-area.x, -area.y)),
            rcSource: Default::default(),
            opacity,
            fVisible: BOOL((opacity > 0) as i32),
            fSourceClientAreaOnly: BOOL(0),
        };
        unsafe {
            let _ = DwmUpdateThumbnailProperties(t.id, &props);
        }
    }

    /// Move scene item `i` (same order as `begin`).
    pub fn set(&mut self, i: usize, r: Rect, opacity: u8) {
        if let Some(t) = self.thumbs.get_mut(i) {
            Self::apply(t, self.area, r, opacity, false);
        }
    }

    pub fn show(&mut self) {
        if self.visible {
            return;
        }
        self.visible = true;
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                self.area.x,
                self.area.y,
                self.area.w,
                self.area.h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn raise(&mut self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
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
            if let Some(id) = self.bg.take() {
                let _ = DwmUnregisterThumbnail(id);
            }
            for t in self.thumbs.drain(..) {
                if t.id != 0 {
                    let _ = DwmUnregisterThumbnail(t.id);
                }
            }
        }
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
