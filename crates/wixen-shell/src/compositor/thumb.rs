//! Backend based on DWM thumbnails: zero-copy live window images composed by DWM itself.
//!
//! The overlay is an opaque, topmost, non-activating popup covering a monitor's work area.
//! While visible it shows the wallpaper plus every window of that area as thumbnails,
//! so the real windows can be moved/resized underneath without the user seeing the relayout.
//! It lets the mouse through (layered + transparent): the real windows are already at their
//! final place, so a click during an animation reaches the window that ends up there.

use std::sync::Once;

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

struct Thumb {
    /// The window, then what is drawn right above it (`Over`), 0 if none.
    ids: [isize; 3],
    last: Rect,
    last_opacity: [u8; 3],
    /// Invisible borders of the source window (window rect -> visible frame).
    inset: Insets,
}

/// Drawn right above a window, at its place.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Over {
    /// Its picture from before it changed size: this part of a ghost window (`ghost::freeze`).
    pub kept: Option<(Win, Rect)>,
    /// Its dim veil (`dim_inactive`).
    pub veil: Option<Win>,
}

pub struct ThumbOverlay {
    hwnd: HWND,
    /// Screen rect covered by the overlay.
    area: Rect,
    /// No wallpaper nor black behind the windows: what is under the overlay shows.
    clear: bool,
    bg: Option<isize>,
    thumbs: Vec<Thumb>,
    wins: Vec<(Win, Over)>,
    visible: bool,
}

fn props(dest: Rect, opacity: u8) -> DWM_THUMBNAIL_PROPERTIES {
    DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: to_rect(dest),
        rcSource: Default::default(),
        opacity,
        fVisible: BOOL((opacity > 0) as i32),
        fSourceClientAreaOnly: BOOL(0),
    }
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
            bg: None,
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
        let list: Vec<(Win, Over)> = scene
            .iter()
            .enumerate()
            .map(|(i, (w, _))| (*w, over.get(i).copied().unwrap_or_default()))
            .collect();
        if list == self.wins && (self.bg.is_some() || self.clear) {
            self.place(scene, alphas);
            return Ok(());
        }
        let old_thumbs = std::mem::take(&mut self.thumbs);
        let old_bg = self.bg.take();
        self.wins = list;
        unsafe {
            if let (Ok(progman), false) = (FindWindowW(w!("Progman"), None), self.clear) {
                if let Ok(id) = DwmRegisterThumbnail(self.hwnd, progman) {
                    let pr = Win::from_hwnd(progman).window_rect();
                    let src = self.area.translate(-pr.x, -pr.y);
                    let p = DWM_THUMBNAIL_PROPERTIES {
                        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                        rcDestination: to_rect(Rect::new(0, 0, self.area.w, self.area.h)),
                        rcSource: to_rect(src),
                        opacity: 255,
                        fVisible: BOOL(0),
                        fSourceClientAreaOnly: BOOL(0),
                    };
                    let _ = DwmUpdateThumbnailProperties(id, &p);
                    self.bg = Some(id);
                }
            }
            for (i, (w, _)) in scene.iter().enumerate() {
                let id = match DwmRegisterThumbnail(self.hwnd, w.hwnd()) {
                    Ok(id) if never_painted(id, *w) => {
                        let _ = DwmUnregisterThumbnail(id);
                        0
                    }
                    Ok(id) => {
                        if tracing::enabled!(tracing::Level::TRACE) {
                            if let Ok(sz) = DwmQueryThumbnailSourceSize(id) {
                                tracing::trace!(
                                    "thumb src {}x{} window={:?} '{}'",
                                    sz.cx,
                                    sz.cy,
                                    w.window_rect(),
                                    w.title()
                                );
                            }
                        }
                        id
                    }
                    Err(e) => {
                        tracing::debug!("DwmRegisterThumbnail({:?}) failed: {e}", w);
                        0
                    }
                };
                // Registration order = z-order: they go right above their window.
                let register = |w: Win| DwmRegisterThumbnail(self.hwnd, w.hwnd()).unwrap_or(0);
                let kept = self.wins[i].1.kept.map_or(0, |(ghost, part)| {
                    let kept = register(ghost);
                    let p = DWM_THUMBNAIL_PROPERTIES {
                        dwFlags: DWM_TNP_RECTSOURCE,
                        rcSource: to_rect(part),
                        ..Default::default()
                    };
                    let _ = DwmUpdateThumbnailProperties(kept, &p);
                    kept
                });
                let veil = self.wins[i].1.veil.map_or(0, register);
                self.thumbs.push(Thumb {
                    ids: [id, kept, veil],
                    last: Rect::default(),
                    last_opacity: [0; 3],
                    inset: w.invisible_borders(),
                });
            }
            self.place(scene, alphas);
            // Only now: over what was drawn, the wallpaper would show alone until then.
            if let Some(id) = self.bg {
                let p = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_VISIBLE,
                    fVisible: BOOL(1),
                    ..Default::default()
                };
                let _ = DwmUpdateThumbnailProperties(id, &p);
            }
            if let Some(id) = old_bg {
                let _ = DwmUnregisterThumbnail(id);
            }
            for t in old_thumbs {
                for id in t.ids {
                    if id != 0 {
                        let _ = DwmUnregisterThumbnail(id);
                    }
                }
            }
        }
        Ok(())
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
        let Some(t) = self.thumbs.get_mut(i) else { return false };
        if t.last == r && t.last_opacity == opacity {
            return false;
        }
        t.last = r;
        t.last_opacity = opacity;
        // The thumbnail only contains the visible frame, not the invisible resize borders; so does
        // its picture kept, and its veil is a plain popup exactly the size of that frame.
        let dest = r.inset(t.inset).translate(-area.x, -area.y);
        for (id, opacity) in std::iter::zip(t.ids, opacity) {
            if id != 0 {
                let _ = unsafe { DwmUpdateThumbnailProperties(id, &props(dest, opacity)) };
            }
        }
        true
    }

    /// `opacity` for item `i`, or one less (not seen) if it has it already: Windows draws it again.
    pub fn redrawn(&self, i: usize, opacity: u8) -> u8 {
        match self.thumbs.get(i) {
            Some(t) if t.last_opacity[0] == opacity => opacity.saturating_sub(1),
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
            if let Some(id) = self.bg.take() {
                let _ = DwmUnregisterThumbnail(id);
            }
            for t in self.thumbs.drain(..) {
                for id in t.ids {
                    if id != 0 {
                        let _ = DwmUnregisterThumbnail(id);
                    }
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
        let drawn: Vec<bool> = ov.thumbs.iter().map(|t| t.ids[0] != 0).collect();
        unsafe {
            let _ = DestroyWindow(painted.hwnd());
            let _ = DestroyWindow(blank);
        }
        assert_eq!(drawn, [true, false]);
    }

    #[test]
    fn an_item_drawn_again_changes_at_each_frame() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut ov = ThumbOverlay::new(r, false).unwrap();
        let shown = ThumbOverlay::new(r, false).unwrap();
        ov.begin(&[(shown.hwnd(), r)], &[], &[]).unwrap();
        assert!(ov.set(0, r, [255, 0, 0]));
        assert!(!ov.set(0, r, [255, 0, 0]));
        for opacity in [254, 255, 254] {
            assert_eq!(ov.redrawn(0, 255), opacity);
            assert!(ov.set(0, r, [opacity, 0, 0]));
        }
    }
}
