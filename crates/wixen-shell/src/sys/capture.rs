//! GDI screen capture of the composed desktop (debug snapshots).

use std::ffi::c_void;
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use windows::Win32::Graphics::Gdi::*;
use wixen_core::geom::Rect;

pub fn screenshot_bmp(area: Rect, path: &Path) -> Result<()> {
    write_bmp(area.w, area.h, &capture(area)?, path)
}

/// The composed desktop in `area`, as top-down BGRA rows.
pub fn capture(area: Rect) -> Result<Vec<u8>> {
    grab(area, false)
}

/// `capture` with the mouse pointer drawn in (screen sharing). Without CAPTUREBLT, which hides
/// the pointer during each copy: shared a few times a second, it would flicker.
pub fn capture_with_cursor(area: Rect) -> Result<Vec<u8>> {
    grab(area, true)
}

fn grab(area: Rect, cursor: bool) -> Result<Vec<u8>> {
    use windows::Win32::UI::WindowsAndMessaging::{
        DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, ICONINFO,
    };
    let (w, h) = (area.w, area.h);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let rop = if cursor { SRCCOPY } else { SRCCOPY | CAPTUREBLT };
        let blt = BitBlt(mem, 0, 0, w, h, Some(screen), area.x, area.y, rop);
        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if cursor && GetCursorInfo(&mut ci).is_ok() && ci.flags == CURSOR_SHOWING {
            let mut ii = ICONINFO::default();
            if GetIconInfo(ci.hCursor.into(), &mut ii).is_ok() {
                let _ = DeleteObject(ii.hbmMask.into());
                let _ = DeleteObject(ii.hbmColor.into());
            }
            let (x, y) = (
                ci.ptScreenPos.x - area.x - ii.xHotspot as i32,
                ci.ptScreenPos.y - area.y - ii.yHotspot as i32,
            );
            let _ = DrawIconEx(mem, x, y, ci.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        GetDIBits(
            mem,
            bmp,
            0,
            h as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            &mut bi,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        blt?;
    }
    Ok(buf)
}

/// Write top-down BGRA rows as a .bmp file.
pub fn write_bmp(w: i32, h: i32, buf: &[u8], path: &Path) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let data_len = buf.len() as u32;
    f.write_all(b"BM")?;
    f.write_all(&(54 + data_len).to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&54u32.to_le_bytes())?;
    f.write_all(&40u32.to_le_bytes())?;
    f.write_all(&w.to_le_bytes())?;
    f.write_all(&(-h).to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(&[0u8; 24])?;
    f.write_all(buf)?;
    Ok(())
}
