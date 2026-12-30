//! Synthetic test windows living on their own thread (like a foreign app would).
//! `heavy` makes them slow to relayout/repaint, mimicking Electron/Office.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{anyhow, Result};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

static HEAVY: AtomicBool = AtomicBool::new(false);
static TEST_TID: AtomicU32 = AtomicU32::new(0);
const WM_SPAWN: u32 = WM_APP + 1;
const WM_LAUNCHER: u32 = WM_APP + 2;

/// Show (true) or hide (false) a fake launcher popup, like Flow Launcher (unmanaged, takes
/// the focus, then hides itself).
pub fn launcher(show: bool) {
    let tid = TEST_TID.load(Ordering::Relaxed);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_LAUNCHER, WPARAM(show as usize), LPARAM(0));
        }
    }
}

/// Ask the test thread to open one more test window (exercises the open animation).
pub fn spawn_one() {
    let tid = TEST_TID.load(Ordering::Relaxed);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_SPAWN, WPARAM(0), LPARAM(0));
        }
    }
}

/// WIXEN_TEST_MINW for test window `h`: (minimum width, height, enforced silently).
fn test_min(h: HWND) -> Option<(i32, i32, bool)> {
    let v = std::env::var("WIXEN_TEST_MINW").ok()?;
    let silent = v.ends_with('!');
    let v = v.trim_end_matches('!');
    let (px, on) = v.split_once('@').unwrap_or((v, "0"));
    let (mw, mh) = px.split_once('x').unwrap_or((px, "0"));
    let index = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) };
    (on == "all" || on.parse() == Ok(index))
        .then(|| Some((mw.parse().ok()?, mh.parse().ok()?, silent)))
        .flatten()
}

const TIMER_UNCLOAK: usize = 7;
const TIMER_TITLE: usize = 8;
const TIMER_FRAME: usize = 9;
const TIMER_DESTROY: usize = 10;
const TIMER_SHOW: usize = 11;

unsafe fn set_cloak(h: HWND, on: bool) {
    crate::sys::win32::dwm_set(
        h,
        windows::Win32::Graphics::Dwm::DWMWA_CLOAK,
        &windows::core::BOOL(on as i32),
    );
}

/// Fill color of each test window (COLORREF), told apart by `flashwatch`.
pub const COLORS: [u32; 6] = [
    0x00A0_5A33,
    0x0036_7D4C,
    0x0080_3D7A,
    0x002D_6FA6,
    0x006E_6E2A,
    0x0040_40A0,
];

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        // WIXEN_TEST_SLOWCLOSE=ms: gone that long after being asked to close (an application
        // saving its state). WIXEN_TEST_ASKCLOSE: asks "save changes?" first (closes on OK).
        WM_CLOSE => {
            if std::env::var_os("WIXEN_TEST_ASKCLOSE").is_some() {
                let r = MessageBoxW(Some(h), w!("Save changes?"), w!("wixen test"), MB_OKCANCEL);
                if r == IDOK {
                    let _ = DestroyWindow(h);
                }
            } else if let Some(ms) = std::env::var("WIXEN_TEST_SLOWCLOSE").ok().and_then(|v| v.parse().ok()) {
                SetTimer(Some(h), TIMER_DESTROY, ms, None);
            } else {
                let _ = DestroyWindow(h);
            }
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_DESTROY => {
            let _ = DestroyWindow(h);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_SHOW => {
            let _ = KillTimer(Some(h), TIMER_SHOW);
            let _ = ShowWindow(h, SW_SHOW);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_FRAME => {
            let _ = KillTimer(Some(h), TIMER_FRAME);
            SetWindowLongPtrW(h, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize);
            let _ = SetWindowPos(
                h,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_TITLE => {
            let _ = KillTimer(Some(h), TIMER_TITLE);
            let idx = GetWindowLongPtrW(h, GWLP_USERDATA);
            let title: Vec<u16> = format!("wixen test {idx}\0").encode_utf16().collect();
            let _ = SetWindowTextW(h, windows::core::PCWSTR(title.as_ptr()));
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_UNCLOAK => {
            let _ = KillTimer(Some(h), TIMER_UNCLOAK);
            let r = crate::sys::win::Win::from_hwnd(h).frame_rect();
            tracing::info!("test window uncloaked at {r:?}");
            set_cloak(h, false);
            LRESULT(0)
        }
        // WIXEN_TEST_MINW=px[xHEIGHT][@index|@all][!]: that test window (default 0), or all,
        // refuses to be narrower (or lower), telling it through WM_GETMINMAXINFO (Teams,
        // Settings...), or with '!' only by correcting the size it is given (Firefox).
        WM_GETMINMAXINFO => {
            if let Some((mw, mh, false)) = test_min(h) {
                let min = &mut (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize;
                min.x = min.x.max(mw);
                min.y = min.y.max(mh);
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGING => {
            if let Some((mw, mh, true)) = test_min(h) {
                let p = &mut *(lp.0 as *mut WINDOWPOS);
                if p.flags.0 & SWP_NOSIZE.0 == 0 {
                    p.cx = p.cx.max(mw);
                    p.cy = p.cy.max(mh);
                }
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if HEAVY.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = InvalidateRect(Some(h), None, false);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(h, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            let idx = GetWindowLongPtrW(h, GWLP_USERDATA) as usize;
            let br = CreateSolidBrush(COLORREF(COLORS[idx % COLORS.len()]));
            FillRect(hdc, &rc, br);
            let _ = DeleteObject(br.into());
            // Grid makes stretching visible.
            let grid = CreateSolidBrush(COLORREF(0x0020_2020));
            let mut x = 0;
            while x < rc.right {
                FillRect(
                    hdc,
                    &RECT {
                        left: x,
                        top: 0,
                        right: x + 1,
                        bottom: rc.bottom,
                    },
                    grid,
                );
                x += 64;
            }
            let mut y = 0;
            while y < rc.bottom {
                FillRect(
                    hdc,
                    &RECT {
                        left: 0,
                        top: y,
                        right: rc.right,
                        bottom: y + 1,
                    },
                    grid,
                );
                y += 64;
            }
            let _ = DeleteObject(grid.into());
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(0x00FF_FFFF));
            let mut text: Vec<u16> = format!("test {}   {} x {}", idx, rc.right, rc.bottom)
                .encode_utf16()
                .collect();
            DrawTextW(hdc, &mut text, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            if HEAVY.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(30));
            }
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

pub struct TestWindows {
    tid: u32,
    thread: Option<JoinHandle<()>>,
}

pub fn spawn(n: usize, heavy: bool, area: Rect) -> Result<TestWindows> {
    HEAVY.store(heavy, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel::<u32>();
    let thread = std::thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("WixenTestWin"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut hs = Vec::new();
        let create = |i: usize| -> Option<isize> {
            let title: Vec<u16> = format!("wixen test {i}\0").encode_utf16().collect();
            let off = 40 * i as i32;
            // Topmost so test snapshots are not hidden behind the user's own windows
            // (WIXEN_TEST_PLAIN: ordinary windows, for z-order tests).
            let ex = if std::env::var_os("WIXEN_TEST_PLAIN").is_some() {
                WINDOW_EX_STYLE::default()
            } else {
                WS_EX_TOPMOST
            };
            // WIXEN_TEST_CLOAK: windows opened later show cloaked and uncloak 80 ms after, like
            // WinUI apps (Windows Terminal).
            let cloak = i > 0 && std::env::var_os("WIXEN_TEST_CLOAK").is_some();
            // WIXEN_TEST_UNTITLED: windows opened later have no title for 300 ms (Firefox's
            // first window).
            let untitled = i > 0 && std::env::var_os("WIXEN_TEST_UNTITLED").is_some();
            // WIXEN_TEST_FRAMELESS: windows opened later have no frame for 35 ms (Visual Studio's
            // main window).
            let frameless = i > 0 && std::env::var_os("WIXEN_TEST_FRAMELESS").is_some();
            // WIXEN_TEST_EARLYFOCUS: windows opened later take the focus 100 ms before they show
            // (Windows Terminal, File Explorer).
            let early = i > 0 && std::env::var_os("WIXEN_TEST_EARLYFOCUS").is_some();
            // WIXEN_TEST_LATE=ms: windows opened later show that long after they are created (the first
            // one of an application still starting).
            let late = std::env::var("WIXEN_TEST_LATE").ok().filter(|_| i > 0);
            let late: Option<u32> = late.and_then(|v| v.parse().ok());
            // WIXEN_TEST_DECOY: before windows opened later, a hidden one without a title is created,
            // never shown (browsers).
            if i > 0 && std::env::var_os("WIXEN_TEST_DECOY").is_some() {
                let _ = CreateWindowExW(
                    ex,
                    w!("WixenTestWin"),
                    w!(""),
                    WS_OVERLAPPEDWINDOW,
                    area.x + 60,
                    area.y + 60,
                    640,
                    420,
                    None,
                    None,
                    Some(hinst.into()),
                    None,
                );
                std::thread::sleep(Duration::from_millis(180));
            }
            let title: Vec<u16> = if untitled { vec![0] } else { title };
            if let Ok(h) = CreateWindowExW(
                ex,
                w!("WixenTestWin"),
                windows::core::PCWSTR(title.as_ptr()),
                match (cloak || early || late.is_some(), frameless) {
                    (_, true) => WS_POPUP | WS_VISIBLE,
                    (true, false) => WS_OVERLAPPEDWINDOW,
                    (false, false) => WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                },
                area.x + 100 + off,
                area.y + 100 + off,
                640,
                420,
                None,
                None,
                Some(hinst.into()),
                None,
            ) {
                SetWindowLongPtrW(h, GWLP_USERDATA, i as isize);
                if untitled {
                    SetTimer(Some(h), TIMER_TITLE, 300, None);
                }
                if frameless {
                    SetTimer(Some(h), TIMER_FRAME, 35, None);
                }
                if early {
                    crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
                    SetTimer(Some(h), TIMER_SHOW, 100, None);
                }
                if let Some(ms) = late {
                    SetTimer(Some(h), TIMER_SHOW, ms, None);
                }
                if cloak {
                    set_cloak(h, true);
                    let _ = ShowWindow(h, SW_SHOW);
                    SetTimer(Some(h), TIMER_UNCLOAK, 80, None);
                }
                return Some(h.0 as isize);
            }
            None
        };
        for i in 0..n {
            hs.extend(create(i));
        }
        TEST_TID.store(GetCurrentThreadId(), Ordering::Relaxed);
        let _ = tx.send(GetCurrentThreadId());
        let mut next = n;
        let mut launcher_win: Option<HWND> = None;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_LAUNCHER {
                let h = *launcher_win.get_or_insert_with(|| {
                    CreateWindowExW(
                        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                        w!("WixenTestWin"),
                        w!("fake launcher"),
                        WS_POPUP,
                        area.x + area.w / 2 - 300,
                        area.y + 200,
                        600,
                        60,
                        None,
                        None,
                        Some(hinst.into()),
                        None,
                    )
                    .unwrap_or_default()
                });
                if msg.wParam.0 != 0 {
                    let _ = ShowWindow(h, SW_SHOW);
                    crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
                } else {
                    let _ = ShowWindow(h, SW_HIDE);
                }
                continue;
            }
            if msg.message == WM_SPAWN {
                hs.extend(create(next));
                next += 1;
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for h in hs {
            let _ = DestroyWindow(HWND(h as *mut _));
        }
    });
    let tid = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| anyhow!("test windows thread did not start"))?;
    std::thread::sleep(Duration::from_millis(300));
    Ok(TestWindows {
        tid,
        thread: Some(thread),
    })
}

impl Drop for TestWindows {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
