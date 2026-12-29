//! A still image of a window, shown by a window of ours parked off-screen: the overlay draws it
//! like any other window (DWM thumbnail) once the real one is gone (`capture`), or while it is
//! drawn again at another size (`freeze`). The close animation then plays after the application
//! really closed its window, never before a "save changes?".

use std::sync::Once;

use windows::core::w;
use windows::Win32::Foundation::{E_INVALIDARG, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES,
    DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use crate::sys::win::{to_rect, Win};

const CLASS: windows::core::PCWSTR = w!("WixenGhost");

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(h, msg, wp, lp)
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// The windows `wins` as Windows shows them now, kept so side by side in a new ghost window at
/// (`x`, `y`) (off-screen): that window and the place of each in it. At once and without their
/// applications, unlike `capture`, but gone with them. Close it (WM_CLOSE) when done.
pub fn freeze(wins: &[Win], x: i32, y: i32) -> Option<(Win, Vec<Rect>)> {
    // Not in Windows' headers: the thumbnail keeps its picture, whatever becomes of its window. It
    // no longer follows its size either, hence the window of ours: the overlay stretches that one.
    const DWM_TNP_FREEZE: u32 = 0x0010_0000;
    register_class();
    let new = |owner: Option<HWND>| unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            CLASS,
            w!("Wixen-Shell ghost"),
            WS_POPUP,
            x,
            y,
            1,
            1,
            owner,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )
    };
    let show = |id: isize, dest: Rect, more: u32| unsafe {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | more,
            rcDestination: to_rect(dest),
            fVisible: true.into(),
            ..Default::default()
        };
        DwmUpdateThumbnailProperties(id, &props)
    };
    let ghost = new(None).ok()?;
    let keep = || -> windows::core::Result<Vec<Rect>> {
        // Windows stops for a frame at each picture it keeps: a single one, of a window (owned by
        // the ghost: closed with it) where they are all shown.
        let all = new(Some(ghost))?;
        let mut places = Vec::new();
        let (mut width, mut height) = (0, 0);
        for w in wins {
            unsafe {
                let id = DwmRegisterThumbnail(all, w.hwnd())?;
                let size = DwmQueryThumbnailSourceSize(id)?;
                let place = Rect::new(width, 0, size.cx, size.cy);
                show(id, place, 0)?;
                (width, height) = (place.right(), height.max(size.cy));
                places.push(place);
            }
        }
        // (The largest picture a graphics card is sure to hold.)
        if width > 16384 {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            for h in [all, ghost] {
                SetWindowPos(
                    h,
                    None,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                )?;
            }
            show(
                DwmRegisterThumbnail(ghost, all)?,
                Rect::new(0, 0, width, height),
                DWM_TNP_FREEZE,
            )?;
        }
        Ok(places)
    };
    match keep() {
        Ok(places) => Some((Win::from_hwnd(ghost), places)),
        Err(e) => {
            tracing::debug!("pictures of {} windows not kept: {e}", wins.len());
            let _ = unsafe { DestroyWindow(ghost) };
            None
        }
    }
}

/// The visible frame `frame` of `w` (screen), copied into a new ghost window at (`x`, `y`)
/// (off-screen). None if the window cannot be drawn into memory. Close it (WM_CLOSE) when done.
pub fn capture(w: Win, frame: Rect, x: i32, y: i32) -> Option<Win> {
    const PW_RENDERFULLCONTENT: u32 = 2;
    let wr = w.window_rect();
    if wr.w <= 0 || wr.h <= 0 || frame.w <= 0 || frame.h <= 0 || wr.w > 16384 || wr.h > 16384 {
        return None;
    }
    register_class();
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: wr.w,
                biHeight: -wr.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let mut ghost = None;
        if let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, bmp.into());
            if PrintWindow(w.hwnd(), dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool() {
                ghost = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
                    CLASS,
                    w!("Wixen-Shell ghost"),
                    WS_POPUP,
                    x,
                    y,
                    frame.w,
                    frame.h,
                    None,
                    None,
                    Some(GetModuleHandleW(None).unwrap_or_default().into()),
                    None,
                )
                .ok();
                if let Some(g) = ghost {
                    // Opaque: GDI-drawn content has no alpha. The frame part of the window rect only.
                    let _ = UpdateLayeredWindow(
                        g,
                        Some(screen),
                        Some(&POINT { x, y }),
                        Some(&SIZE {
                            cx: frame.w,
                            cy: frame.h,
                        }),
                        Some(dc),
                        Some(&POINT {
                            x: frame.x - wr.x,
                            y: frame.y - wr.y,
                        }),
                        windows::Win32::Foundation::COLORREF(0),
                        Some(&BLENDFUNCTION::default()),
                        ULW_OPAQUE,
                    );
                    let _ = ShowWindow(g, SW_SHOWNOACTIVATE);
                }
            }
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
        }
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        ghost.map(Win::from_hwnd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::ThumbOverlay;

    #[test]
    fn windows_are_kept_side_by_side() {
        // (Off-screen.)
        let (x, y) = (-30000, -30000);
        let shown = [(300, 200), (100, 400)].map(|(w, h)| {
            let mut ov = ThumbOverlay::new(Rect::new(x, y, w, h), false).unwrap();
            ov.show(HWND_TOPMOST);
            ov
        });
        // (None: this version of Windows refuses it.)
        if let Some((ghost, places)) = freeze(&[shown[0].hwnd(), shown[1].hwnd()], x, y) {
            assert_eq!(places, [Rect::new(0, 0, 300, 200), Rect::new(300, 0, 100, 400)]);
            assert_eq!(ghost.window_rect(), Rect::new(x, y, 400, 400));
            let _ = unsafe { DestroyWindow(ghost.hwnd()) };
        }
    }
}
