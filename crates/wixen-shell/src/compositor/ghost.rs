//! A still image of a window, shown by a window of ours parked off-screen: the overlay draws it
//! like any other window (DWM thumbnail) once the real one is gone (`capture`), or while it is
//! drawn again at another size (`freeze`). The close animation then plays after the application
//! really closed its window, never before a "save changes?".

use std::ops::Range;
use std::sync::Once;

use windows::core::w;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES,
    DWM_TNP_RECTDESTINATION, DWM_TNP_RECTSOURCE, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HDC,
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

/// At the right of each picture of `freeze`, the background at each height of the right edge of its
/// window, as wide as this; under it, in `FOOT` more rows, that of its bottom, from the left to the right
/// (see `background`).
pub const STRIP: i32 = 64;
pub const FOOT: i32 = 128;

/// What is at the right edge of a window and does not belong to its background: a scrollbar, the border.
pub fn edge(w: Win) -> i32 {
    crate::sys::win::hscroll_height(w) + 1
}

/// An empty window of ours at (`x`, `y`), for thumbnails. Closed with `owner`.
fn blank(x: i32, y: i32, owner: Option<HWND>) -> windows::core::Result<HWND> {
    register_class();
    unsafe {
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
    }
}

fn show(h: HWND, w: i32, height: i32) -> windows::core::Result<()> {
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE | SWP_SHOWWINDOW;
    unsafe { SetWindowPos(h, None, 0, 0, w, height, flags) }
}

/// Show the `part` of the window of thumbnail `id` at `dest`.
fn place(id: isize, part: Rect, dest: Rect, more: u32) -> windows::core::Result<()> {
    let props = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTSOURCE | DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | more,
        rcSource: to_rect(part),
        rcDestination: to_rect(dest),
        fVisible: true.into(),
        ..Default::default()
    };
    unsafe { DwmUpdateThumbnailProperties(id, &props) }
}

/// The windows `wins` as Windows shows them now, kept so side by side in a new ghost window at
/// (`x`, `y`) (off-screen): that window and the place of each in it (their background: `STRIP`). At
/// once and without their applications, unlike `capture`, but gone with them. Close it (WM_CLOSE) when
/// done.
pub fn freeze(wins: &[Win], x: i32, y: i32) -> Option<(Win, Vec<Rect>)> {
    // Not in Windows' headers: the thumbnail keeps its picture, whatever becomes of its window. It
    // no longer follows its size either, hence the window of ours: the overlay cuts that one.
    const DWM_TNP_FREEZE: u32 = 0x0010_0000;
    let ghost = blank(x, y, None).ok()?;
    let keep = || -> windows::core::Result<Vec<Rect>> {
        // Windows stops for a frame at each picture it keeps: a single one (`kept`), of a window where
        // they are all shown. (Both owned by the ghost: closed with it.)
        let (all, kept) = (blank(x, y, Some(ghost))?, blank(x, y, Some(ghost))?);
        let mut places = Vec::new();
        let (mut width, mut height) = (0, 0);
        for w in wins {
            let id = unsafe { DwmRegisterThumbnail(all, w.hwnd()) }?;
            let size = unsafe { DwmQueryThumbnailSourceSize(id) }?;
            let at = Rect::new(width, 0, size.cx, size.cy);
            // Not shown, its invisible borders still count in where its parts are.
            let borders = w.invisible_borders();
            place(id, Rect::new(borders.l, borders.t, at.w, at.h), at, 0)?;
            (width, height) = (at.right() + STRIP, height.max(at.h + FOOT));
            places.push(at);
        }
        // (The largest picture a graphics card is sure to hold.)
        if width > 16384 {
            return Err(E_INVALIDARG.into());
        }
        for h in [all, kept, ghost] {
            show(h, width, height)?;
        }
        let whole = Rect::new(0, 0, width, height);
        let id = unsafe { DwmRegisterThumbnail(kept, all) }?;
        place(id, whole, whole, DWM_TNP_FREEZE)?;
        let of_kept = || unsafe { DwmRegisterThumbnail(ghost, kept) };
        place(of_kept()?, whole, whole, 0)?;
        // Its right edge, the rows at its bottom (without the border), at the size they are: where a part
        // of a picture is drawn smaller, Windows blurs all of it.
        let mut at = Vec::new();
        for ((w, p), x) in wins.iter().zip(&places).zip((0..).step_by(STRIP as usize)) {
            let (right, foot) = (p.right() - edge(*w), FOOT.min(p.h));
            let side = Rect::new(p.right(), 0, STRIP, p.h);
            place(of_kept()?, Rect::new((right - STRIP).max(p.x), 0, STRIP, p.h), side, 0)?;
            let bottom = Rect::new(p.x, p.h, right - p.x, FOOT);
            place(
                of_kept()?,
                Rect::new(p.x + 2, p.h - foot, bottom.w - 2, foot),
                bottom,
                0,
            )?;
            at.push((side, Rect::new(x, 0, STRIP, p.h)));
            at.push((bottom, Rect::new(x, p.h, STRIP, FOOT)));
        }
        // Their backgrounds take a frame more to find: not waited for, the edges as they are until then.
        let strips = still(Rect::new(x, y, STRIP * places.len() as i32, height), Some(ghost))?;
        let _ = unsafe { ShowWindow(strips, SW_SHOWNOACTIVATE) };
        let (ghost, strips) = (Win::from_hwnd(ghost), Win::from_hwnd(strips));
        std::thread::spawn(move || match clean(ghost, strips, &at) {
            Ok(()) => tracing::debug!("backgrounds of {} windows found", at.len() / 2),
            Err(e) => tracing::debug!("backgrounds of {} windows not found: {e}", at.len() / 2),
        });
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

/// Make the edges beside the pictures of `ghost` their backgrounds, painted in `strips` (`at`: where
/// each is in the first, then in the second: for each picture its right edge, then its bottom,
/// narrowed). For a thread of its own: it reads a window it made, which waits for no other thread and
/// goes with it.
fn clean(ghost: Win, strips: Win, at: &[(Rect, Rect)]) -> windows::core::Result<()> {
    // (Not during the frame Windows stops for at the pictures: it would stop for one more.)
    super::wait_vblank();
    let size = strips.window_rect();
    let edges = blank(size.x, size.y, None)?;
    for (there, here) in at {
        let id = unsafe { DwmRegisterThumbnail(edges, ghost.hwnd()) }?;
        place(id, *there, *here, 0)?;
    }
    show(edges, size.w, size.h)?;
    print(Win::from_hwnd(edges), |dc, px| {
        for (_, side) in at.iter().step_by(2) {
            background(px, size.w as usize, side.x as usize, side.h as usize);
        }
        paint(strips.hwnd(), dc, POINT::default(), size)
    })?;
    for (there, here) in at {
        let id = unsafe { DwmRegisterThumbnail(ghost.hwnd(), strips.hwnd()) }?;
        place(id, *here, *there, 0)?;
    }
    Ok(())
}

/// The colour of the background of `near`: the one most of it has, under its text; without any (a
/// photo), the one in the middle of `around`.
fn main_colour(near: impl Iterator<Item = u32>, around: impl Iterator<Item = u32>) -> u32 {
    let mut near = Vec::from_iter(near);
    near.sort_unstable();
    let most = near
        .chunk_by(|a, b| a == b)
        .max_by_key(|same| same.len())
        .unwrap_or(&[0]);
    if most.len() * 4 >= near.len() {
        return most[0];
    }
    let around = Vec::from_iter(around.map(u32::to_le_bytes));
    u32::from_le_bytes([0, 1, 2, 3].map(|c| {
        let mut parts = Vec::from_iter(around.iter().map(|p| p[c]));
        let half = parts.len() / 2;
        *parts.select_nth_unstable(half).1
    }))
}

/// The edges of a window, in `px` (rows of `width`) from `left` on, become its background there: its
/// right edge, `h` rows, then the `FOOT` last ones, narrowed. Text and marks go, where a bar ends
/// stays, a photo is blurred. In the second half of those last rows, the colours of its bottom line.
fn background(px: &mut [u32], width: usize, left: usize, h: usize) {
    // At the right edge, a colour for this many rows.
    const STEP: usize = 4;
    let (strip, foot) = (STRIP as usize, FOOT as usize);
    let end = h + foot;
    let wider = |r: Range<usize>, by: usize, max: usize| r.start.saturating_sub(by)..(r.end + by).min(max);
    // One pixel in `every` (rows, columns).
    let some = |rows: Range<usize>, columns: Range<usize>, every: (usize, usize)| {
        let row = move |y: usize| columns.clone().step_by(every.1).map(move |x| y * width + left + x);
        rows.step_by(every.0).flat_map(row).map(|i| px[i])
    };
    let side = |y: usize| {
        let near = some(wider(y..y + STEP, 4, h), 0..strip, (2, 4));
        main_colour(near, some(wider(y..y + STEP, 32, h), 0..strip, (4, 8)))
    };
    let side = Vec::from_iter((0..h).step_by(STEP).map(side));
    let bottom = [h..end, end - 8..end].map(|rows| {
        let column = |x: usize| {
            let near = some(rows.clone(), wider(x..x + 1, 1, strip), (2, 1));
            main_colour(near, some(rows.clone(), wider(x..x + 1, 4, strip), (4, 1)))
        };
        Vec::from_iter((0..strip).map(column))
    });
    for y in 0..end {
        let row = &mut px[y * width + left..][..strip];
        match y.checked_sub(h) {
            None => row.fill(side[y / STEP]),
            Some(y) => row.copy_from_slice(&bottom[2 * y / foot]),
        }
    }
}

/// The visible frame `frame` of `w` (screen), copied into a new ghost window at (`x`, `y`)
/// (off-screen). None if the window cannot be drawn into memory. Close it (WM_CLOSE) when done.
pub fn capture(w: Win, frame: Rect, x: i32, y: i32) -> Option<Win> {
    let wr = w.window_rect();
    let ghost = print(w, |dc, _| {
        let ghost = still(Rect::new(x, y, frame.w, frame.h), None)?;
        // The frame part of the window rect only.
        let from = POINT {
            x: frame.x - wr.x,
            y: frame.y - wr.y,
        };
        let _ = paint(ghost, dc, from, frame);
        let _ = unsafe { ShowWindow(ghost, SW_SHOWNOACTIVATE) };
        Ok(ghost)
    });
    ghost.ok().map(Win::from_hwnd)
}

/// A window of ours that shows what `paint` gives it. Closed with `owner`.
fn still(r: Rect, owner: Option<HWND>) -> windows::core::Result<HWND> {
    if r.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    register_class();
    unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST,
            CLASS,
            w!("Wixen-Shell ghost"),
            WS_POPUP,
            r.x,
            r.y,
            r.w,
            r.h,
            owner,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )
    }
}

/// Fill `to` (`still`), of the size of `size`, with the pixels of `dc` from `from` on. Opaque:
/// GDI-drawn content has no alpha.
fn paint(to: HWND, dc: HDC, from: POINT, size: Rect) -> windows::core::Result<()> {
    unsafe {
        UpdateLayeredWindow(
            to,
            None,
            None,
            Some(&SIZE { cx: size.w, cy: size.h }),
            Some(dc),
            Some(&from),
            windows::Win32::Foundation::COLORREF(0),
            Some(&BLENDFUNCTION::default()),
            ULW_OPAQUE,
        )
    }
}

/// `w` drawn into memory: `then` gets it, and its pixels.
fn print<T>(w: Win, then: impl FnOnce(HDC, &mut [u32]) -> windows::core::Result<T>) -> windows::core::Result<T> {
    const PW_RENDERFULLCONTENT: u32 = 2;
    let wr = w.window_rect();
    if wr.w <= 0 || wr.h <= 0 || wr.w > 16384 || wr.h > 16384 {
        return Err(E_INVALIDARG.into());
    }
    unsafe {
        let dc = CreateCompatibleDC(None);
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
        let out = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0).and_then(|bmp| {
            let old = SelectObject(dc, bmp.into());
            let out = if PrintWindow(w.hwnd(), dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool() {
                let _ = GdiFlush();
                let px = std::slice::from_raw_parts_mut(bits as *mut u32, (wr.w * wr.h) as usize);
                then(dc, px)
            } else {
                Err(E_FAIL.into())
            };
            SelectObject(dc, old);
            let _ = DeleteObject(bmp.into());
            out
        });
        let _ = DeleteDC(dc);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::thumb::{hidden, Over};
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
            assert_eq!(places, [Rect::new(0, 0, 300, 200), Rect::new(300 + STRIP, 0, 100, 400)]);
            assert_eq!(ghost.window_rect(), Rect::new(x, y, 400 + 2 * STRIP, 400 + FOOT));
            let _ = unsafe { DestroyWindow(ghost.hwnd()) };
        }
    }

    #[test]
    fn a_window_that_hides_does_not_become_an_icon() {
        // (Off-screen.)
        register_class();
        let r = Rect::new(-30000, -30000, 400, 300);
        let (ex, style) = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
        let w = unsafe {
            CreateWindowExW(
                ex,
                CLASS,
                w!("A title"),
                style,
                r.x,
                r.y,
                r.w,
                r.h,
                None,
                None,
                None,
                None,
            )
        };
        let w = Win::from_hwnd(w.unwrap());
        let mut ov = ThumbOverlay::new(r, true).unwrap();
        ov.show(HWND_TOPMOST);
        ov.begin(&[(w, r)], &[], &[[255, 0, 0]]).unwrap();
        let drawn = |ov: &ThumbOverlay| {
            // (Windows needs a frame or two to draw a window just made.)
            for _ in 0..3 {
                crate::compositor::wait_vblank();
            }
            print(ov.hwnd(), |_, px| Ok(px.iter().any(|p| p & 0xff_ffff != 0))).unwrap()
        };
        assert!(drawn(&ov));
        let _ = unsafe { ShowWindow(w.hwnd(), SW_HIDE) };
        hidden(w);
        assert!(!drawn(&ov));
        // Shown again before the next frame: drawn again.
        let _ = unsafe { ShowWindow(w.hwnd(), SW_SHOWNOACTIVATE) };
        assert!(ov.set(0, r, [255, 0, 0]) && drawn(&ov));
        let _ = unsafe { DestroyWindow(w.hwnd()) };
    }

    #[test]
    fn a_window_and_its_picture_are_drawn_where_it_is() {
        // (Off-screen.) Framed: it has invisible borders.
        register_class();
        let r = Rect::new(-30000, -30000, 400, 300);
        let (ex, style) = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
        let w = unsafe {
            CreateWindowExW(
                ex,
                CLASS,
                w!("A title"),
                style,
                r.x,
                r.y,
                r.w,
                r.h,
                None,
                None,
                None,
                None,
            )
        };
        let w = Win::from_hwnd(w.unwrap());
        let mut ov = ThumbOverlay::new(r, true).unwrap();
        ov.show(HWND_TOPMOST);
        let mut drawn = |over, opacity| {
            ov.begin(&[(w, r)], &[over], &[opacity]).unwrap();
            crate::compositor::wait_vblank();
            print(ov.hwnd(), |_, px| Ok(px.to_vec())).unwrap()
        };
        // (Twice: Windows needs a frame or two to draw a window just made.)
        let _ = drawn(Over::default(), [255, 0, 0]);
        let whole = drawn(Over::default(), [255, 0, 0]);
        if let Some((ghost, places)) = freeze(&[w], r.x, r.y) {
            let in_pieces = Over {
                kept: Some((ghost, places[0])),
                true_size: true,
                ..Default::default()
            };
            for opacity in [[255, 0, 0], [0, 255, 0]] {
                assert!(drawn(in_pieces, opacity) == whole, "{opacity:?}");
            }
            let _ = unsafe { DestroyWindow(ghost.hwnd()) };
        }
        let _ = unsafe { DestroyWindow(w.hwnd()) };
    }

    #[test]
    fn a_background_is_what_is_left_without_the_text() {
        // Two strips, the right one of a window 200 high: a bar, a page with a letter over a third of
        // it, then its bottom: two parts, a bar under them.
        let (strip, foot) = (STRIP as usize, FOOT as usize);
        let (width, h, bar) = (2 * strip, 200, 40);
        let colour = |x: usize, y: usize| match y {
            _ if y < bar => 0x303030,
            _ if y < h => 0x101418,
            _ if y >= h + foot - 22 => 0x007ACC,
            _ if x < strip + 20 => 0x252526,
            _ => 0x1E1E1E,
        };
        let mut px: Vec<u32> = (0..width * 400)
            .map(|i| (i % width, i / width))
            .map(|(x, y)| {
                if y >= bar && (x + y) % 3 == 0 {
                    0xF0F0F0
                } else {
                    colour(x, y)
                }
            })
            .collect();
        let before = px.clone();
        background(&mut px, width, strip, h);
        for (i, (now, before)) in px.iter().zip(before).enumerate() {
            let (x, y) = (i % width, i / width);
            let expected = match y {
                _ if x < strip || y >= h + foot => before,
                // (Next to text, the end of a bar may be found a little lower.)
                _ if (bar..bar + 4).contains(&y) => *now,
                _ if y < h => colour(x, y),
                _ if y < h + foot / 2 => colour(x, h),
                _ => 0x007ACC,
            };
            assert_eq!(*now, expected, "{x}, {y}");
        }
    }
}
