//! Small click-through banner at the top of the primary monitor (config errors, reloads),
//! like Hyprland's error bar.

use std::cell::RefCell;
use std::sync::Once;

use hypr_core::geom::Rect;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Error,
    Info,
}

thread_local! {
    static STATE: RefCell<(String, Kind, Option<HWND>)> = const { RefCell::new((String::new(), Kind::Info, None)) };
}

const TIMER_ID: usize = 1;
const LINE_H: i32 = 22;
const PAD: i32 = 12;

fn font() -> HFONT {
    thread_local!(static F: HFONT = unsafe {
        CreateFontW(-16, 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY, (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32, w!("Segoe UI"))
    });
    F.with(|f| *f)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(h, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            let (text, kind) = STATE.with(|s| (s.borrow().0.clone(), s.borrow().1));
            let (bg, accent) = match kind {
                Kind::Error => (0x0020_1A3A, 0x004A_4AFF), // dark red, red accent (BGR)
                Kind::Info => (0x0030_2A20, 0x00FF_CC33),  // dark blue-grey, cyan accent
            };
            let br = CreateSolidBrush(COLORREF(bg));
            FillRect(hdc, &rc, br);
            let _ = DeleteObject(br.into());
            let acc = CreateSolidBrush(COLORREF(accent));
            FillRect(hdc, &RECT { left: 0, top: 0, right: 4, bottom: rc.bottom }, acc);
            let _ = DeleteObject(acc.into());
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(0x00F0_F0F0));
            let old = SelectObject(hdc, font().into());
            let mut tr = RECT { left: PAD + 4, top: PAD - 2, right: rc.right - PAD, bottom: rc.bottom };
            let mut wide: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(hdc, &mut wide, &mut tr, DT_LEFT | DT_NOPREFIX | DT_END_ELLIPSIS);
            SelectObject(hdc, old);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = KillTimer(Some(h), TIMER_ID);
            let _ = DestroyWindow(h);
            STATE.with(|s| s.borrow_mut().2 = None);
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: w!("HyprwinNotify"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

/// Show `lines` for `secs` seconds at the top of `area` (replaces any banner already shown).
/// Must be called from the thread running the message loop.
pub fn show(lines: &[String], kind: Kind, area: Rect, secs: u32) {
    register();
    let text = lines.join("\n");
    let prev = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.0 = text;
        s.1 = kind;
        s.2.take()
    });
    unsafe {
        if let Some(h) = prev {
            let _ = DestroyWindow(h);
        }
        let w = (area.w - 80).min(1100);
        let h = PAD * 2 + LINE_H * lines.len().max(1) as i32;
        let x = area.x + (area.w - w) / 2;
        let y = area.y + 12;
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("HyprwinNotify"),
            w!("hyprwin"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(GetModuleHandleW(None).unwrap_or_default().into()),
            None,
        ) else {
            return;
        };
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 240, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(Some(hwnd), TIMER_ID, secs * 1000, None);
        STATE.with(|s| s.borrow_mut().2 = Some(hwnd));
    }
}
