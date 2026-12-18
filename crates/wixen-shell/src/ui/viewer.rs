//! The window showing a screen shared from another Wixen-Shell (`sys::share`): a normal
//! application window, which Wixen-Shell tiles, on a thread of its own. Closing it ends the share.

use std::cell::RefCell;
use std::io::Read;
use std::net::{Shutdown, TcpStream};
use std::sync::{mpsc, Arc, Mutex};

use anyhow::{bail, ensure, Result};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::i18n::tr;
use crate::sys::share::{read_u32, Wic, MAX_JPEG, MAX_SIDE};

pub const CLASS: &str = "WixenViewer";
const CLASS_W: PCWSTR = w!("WixenViewer");

/// The shared screen as received (top-down BGRA).
#[derive(Default)]
struct Screen {
    w: usize,
    h: usize,
    px: Vec<u8>,
    /// The window was closed (by the user, or once the share ended).
    closed: bool,
}

struct View {
    screen: Arc<Mutex<Screen>>,
    /// Shut down when the window closes, which ends the share.
    stream: TcpStream,
}

thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
}

/// Show the screen `name` shares through `s` until either side stops; true if the sharer did.
pub fn run(s: TcpStream, name: &str) -> Result<bool> {
    let screen = Arc::new(Mutex::new(Screen::default()));
    let reader = s.try_clone()?;
    let (tx, rx) = mpsc::channel();
    let title = (tr().share_window_title)(name);
    let sc = screen.clone();
    let ui = std::thread::Builder::new()
        .name("wixen-share-window".into())
        .spawn(move || window(sc, s, &title, tx))?;
    let Ok(Some(hwnd)) = rx.recv() else {
        bail!("no viewer window");
    };
    let r = receive(reader, &screen, hwnd);
    let by_user = screen.lock().is_ok_and(|s| s.closed);
    if !by_user {
        // SAFETY: a message to our window, which may already be gone (then it fails).
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    let _ = ui.join();
    if let Err(e) = r {
        tracing::info!("screen sharing from {name}: {e:#}");
    }
    Ok(!by_user)
}

/// Read the stream into `screen`, repainting window `hwnd` at each frame, until it breaks.
fn receive(mut r: TcpStream, screen: &Mutex<Screen>, hwnd: isize) -> Result<()> {
    let wic = Wic::new()?;
    loop {
        let mut t = [0u8];
        r.read_exact(&mut t)?;
        match t[0] {
            b'S' => {
                let (w, h) = (read_u32(&mut r)?, read_u32(&mut r)?);
                ensure!(w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE, "bad screen size");
                let mut s = screen.lock().map_err(|_| anyhow::anyhow!("poisoned"))?;
                (s.w, s.h) = (w as usize, h as usize);
                s.px = vec![0; s.w * s.h * 4];
            }
            b'T' => {
                let (x, y, len) = (
                    read_u32(&mut r)? as usize,
                    read_u32(&mut r)? as usize,
                    read_u32(&mut r)?,
                );
                ensure!(len <= MAX_JPEG, "strip too large");
                let mut jpg = vec![0u8; len as usize];
                r.read_exact(&mut jpg)?;
                let (tw, th, px) = wic.decode(&jpg)?;
                let mut s = screen.lock().map_err(|_| anyhow::anyhow!("poisoned"))?;
                blit(&mut s, x, y, tw as usize, th as usize, &px);
            }
            // SAFETY: our window, maybe gone (then nothing happens).
            b'F' => unsafe {
                let _ = InvalidateRect(Some(HWND(hwnd as _)), None, false);
            },
            _ => bail!("unexpected data"),
        }
    }
}

/// Copy `tw` × `th` pixels `px` to (`x`, `y`) of `s`, clipped to it.
fn blit(s: &mut Screen, x: usize, y: usize, tw: usize, th: usize, px: &[u8]) {
    if x >= s.w {
        return;
    }
    let n = tw.min(s.w - x) * 4;
    for row in 0..th.min(s.h.saturating_sub(y)) {
        let to = ((y + row) * s.w + x) * 4;
        s.px[to..to + n].copy_from_slice(&px[row * tw * 4..row * tw * 4 + n]);
    }
}

/// Make the window (its handle or None through `tx`) and run its messages until it closes.
fn window(screen: Arc<Mutex<Screen>>, stream: TcpStream, title: &str, tx: mpsc::Sender<Option<isize>>) {
    crate::sys::win32::register_class(CLASS_W, Some(wndproc));
    // SAFETY: plain window creation and message loop on this thread.
    unsafe {
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_W,
            &HSTRING::from(title),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            800,
            None,
            None,
            GetModuleHandleW(None).ok().map(|h| h.into()),
            None,
        );
        let Ok(h) = h else {
            let _ = tx.send(None);
            return;
        };
        VIEW.with(|v| *v.borrow_mut() = Some(View { screen, stream }));
        let _ = tx.send(Some(h.0 as isize));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            VIEW.with(|v| {
                if let Some(v) = v.borrow().as_ref() {
                    if let Ok(s) = v.screen.lock() {
                        paint(h, dc, &s);
                    }
                }
            });
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(v) = VIEW.with(|v| v.borrow_mut().take()) {
                if let Ok(mut s) = v.screen.lock() {
                    s.closed = true;
                }
                let _ = v.stream.shutdown(Shutdown::Both);
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

/// The screen scaled to fit the window, black around it (black until the first picture).
unsafe fn paint(h: HWND, dc: HDC, s: &Screen) {
    let mut c = RECT::default();
    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(h, &mut c);
    let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
    if s.w == 0 {
        FillRect(dc, &c, black);
        return;
    }
    let (cw, ch) = (c.right as f32, c.bottom as f32);
    let k = (cw / s.w as f32).min(ch / s.h as f32);
    let (w, ht) = ((s.w as f32 * k).round() as i32, (s.h as f32 * k).round() as i32);
    let (x, y) = ((c.right - w) / 2, (c.bottom - ht) / 2);
    for r in [
        RECT {
            left: 0,
            top: 0,
            right: c.right,
            bottom: y,
        },
        RECT {
            left: 0,
            top: y + ht,
            right: c.right,
            bottom: c.bottom,
        },
        RECT {
            left: 0,
            top: y,
            right: x,
            bottom: y + ht,
        },
        RECT {
            left: x + w,
            top: y,
            right: c.right,
            bottom: y + ht,
        },
    ] {
        FillRect(dc, &r, black);
    }
    let bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: s.w as i32,
            biHeight: -(s.h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    SetStretchBltMode(dc, HALFTONE);
    let _ = SetBrushOrgEx(dc, 0, 0, None);
    StretchDIBits(
        dc,
        x,
        y,
        w,
        ht,
        0,
        0,
        s.w as i32,
        s.h as i32,
        Some(s.px.as_ptr() as *const _),
        &bi,
        DIB_RGB_COLORS,
        SRCCOPY,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blit_clips() {
        let mut s = Screen {
            w: 4,
            h: 3,
            px: vec![0; 4 * 3 * 4],
            closed: false,
        };
        // 3 × 2 at (2, 2): only its top-left 2 × 1 fits.
        blit(&mut s, 2, 2, 3, 2, &[9u8; 3 * 2 * 4]);
        let set: Vec<usize> = (0..12).filter(|i| s.px[i * 4] == 9).collect();
        assert_eq!(set, vec![10, 11]);
        blit(&mut s, 7, 0, 1, 1, &[9u8; 4]);
    }
}
