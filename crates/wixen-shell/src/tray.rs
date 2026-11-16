//! Notification-area icon with a small menu, and "start with Windows" (a logon task).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::Result;
use windows::core::{w, BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCmd {
    Reload,
    OpenConfig,
    OpenLog,
    ToggleAutostart,
    ToggleClassic,
    Quit,
}

const WM_TRAY: u32 = WM_APP + 50;
const ID_RELOAD: usize = 1;
const ID_CONFIG: usize = 2;
const ID_LOG: usize = 3;
const ID_AUTOSTART: usize = 4;
const ID_QUIT: usize = 5;
const ID_CLASSIC: usize = 6;

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Classic Windows mode on (the menu item is checked).
static CLASSIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_classic(on: bool) {
    CLASSIC.store(on, Ordering::Relaxed);
}

thread_local! {
    static QUEUE: RefCell<VecDeque<TrayCmd>> = const { RefCell::new(VecDeque::new()) };
    static NID: RefCell<Option<NOTIFYICONDATAW>> = const { RefCell::new(None) };
}

/// Menu commands chosen since the last call (the tray window lives on the main thread).
pub fn drain() -> Vec<TrayCmd> {
    QUEUE.with(|q| q.borrow_mut().drain(..).collect())
}

fn push(c: TrayCmd) {
    QUEUE.with(|q| q.borrow_mut().push_back(c));
    unsafe {
        // Wake the main loop (it blocks in GetMessageW).
        let _ = PostThreadMessageW(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            WM_APP,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn show_menu(h: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let item = |id: usize, text: &str, flags: MENU_ITEM_FLAGS| {
        let t = wide(text);
        let _ = AppendMenuW(menu, MF_STRING | flags, id, PCWSTR(t.as_ptr()));
    };
    item(ID_RELOAD, "Recharger la configuration", MF_ENABLED);
    item(ID_CONFIG, "Ouvrir la configuration", MF_ENABLED);
    item(ID_LOG, "Ouvrir le journal", MF_ENABLED);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    item(
        ID_CLASSIC,
        "Windows classique (Wixen-Shell en pause)",
        if CLASSIC.load(Ordering::Relaxed) {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        },
    );
    let label = if crate::autostart::is_elevated() {
        "Démarrer avec Windows (administrateur)"
    } else {
        "Démarrer avec Windows"
    };
    item(
        ID_AUTOSTART,
        label,
        if autostart_enabled() { MF_CHECKED } else { MF_UNCHECKED },
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    item(ID_QUIT, "Quitter Wixen-Shell", MF_ENABLED);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    // Required so the menu closes when clicking elsewhere.
    let _ = SetForegroundWindow(h);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        Some(0),
        h,
        None,
    );
    let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
    match cmd.0 as usize {
        ID_RELOAD => push(TrayCmd::Reload),
        ID_CONFIG => push(TrayCmd::OpenConfig),
        ID_LOG => push(TrayCmd::OpenLog),
        ID_AUTOSTART => push(TrayCmd::ToggleAutostart),
        ID_QUIT => push(TrayCmd::Quit),
        ID_CLASSIC => push(TrayCmd::ToggleClassic),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_TRAY {
        match (lp.0 & 0xFFFF) as u32 {
            WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(h),
            WM_LBUTTONDBLCLK => push(TrayCmd::OpenConfig),
            _ => {}
        }
        return LRESULT(0);
    }
    let tc = TASKBAR_CREATED.load(Ordering::Relaxed);
    if tc != 0 && msg == tc {
        // Explorer restarted: the icon must be added again.
        NID.with(|n| {
            if let Some(nid) = n.borrow().as_ref() {
                let _ = Shell_NotifyIconW(NIM_ADD, nid);
            }
        });
        return LRESULT(0);
    }
    DefWindowProcW(h, msg, wp, lp)
}

/// A 32x32 icon drawn at runtime: three tiles of a dwindle layout.
fn make_icon() -> Option<HICON> {
    const S: i32 = 32;
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: S,
                biHeight: -S,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (S * S) as usize);
        // (x0, y0, x1, y1, ARGB)
        let tiles = [
            (2, 3, 14, 29, 0xFF33_CCFFu32),
            (17, 3, 29, 14, 0xFF8A_5CF6),
            (17, 17, 29, 29, 0xFF2A_9FD6),
        ];
        for y in 0..S {
            for x in 0..S {
                px[(y * S + x) as usize] = tiles
                    .iter()
                    .find(|(x0, y0, x1, y1, _)| x >= *x0 && x <= *x1 && y >= *y0 && y <= *y1)
                    .map(|t| t.4)
                    .unwrap_or(0);
            }
        }
        let mask = CreateBitmap(S, S, 1, 1, None);
        let ii = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

pub struct Tray {
    hwnd: HWND,
}

impl Tray {
    pub fn create() -> Option<Tray> {
        unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst.into(),
                lpszClassName: w!("WixenTray"),
                ..Default::default()
            };
            RegisterClassExW(&wc);
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("WixenTray"),
                w!("Wixen-Shell"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?;
            // Elevated, Windows (UIPI) drops messages from Explorer unless they are allowed.
            for m in [
                WM_TRAY,
                TASKBAR_CREATED.load(Ordering::Relaxed),
                WM_COMMAND,
                WM_CONTEXTMENU,
            ] {
                let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None);
            }
            let mut nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: hwnd,
                uID: 1,
                uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
                uCallbackMessage: WM_TRAY,
                hIcon: make_icon().unwrap_or_else(|| LoadIconW(None, IDI_APPLICATION).unwrap_or_default()),
                ..Default::default()
            };
            let tip = wide("Wixen-Shell");
            nid.szTip[..tip.len()].copy_from_slice(&tip);
            let added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            tracing::info!("tray icon {}", if added { "added" } else { "NOT added" });
            NID.with(|n| *n.borrow_mut() = Some(nid));
            Some(Tray { hwnd })
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        NID.with(|n| {
            if let Some(nid) = n.borrow_mut().take() {
                unsafe {
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                    let _ = DestroyIcon(nid.hIcon);
                }
            }
        });
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Open a file with its associated application, Notepad if it has none (`.conf`, `.log`).
/// Never elevated, even from an elevated Wixen-Shell.
pub fn open_file(path: &Path) {
    if crate::autostart::is_elevated() {
        let quoted = format!("\"{}\"", path.display());
        let r = if has_association(path) {
            crate::autostart::launch(&quoted)
        } else {
            crate::autostart::spawn_unelevated(&format!("notepad.exe {quoted}"), false)
        };
        if let Err(e) = r {
            tracing::warn!("open {}: {e:#}", path.display());
        }
        return;
    }
    let p = wide(&path.to_string_lossy());
    let r = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL) };
    if (r.0 as isize) <= 32 {
        let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
    }
}

/// Does the file's extension have an "open" handler?
fn has_association(path: &Path) -> bool {
    use windows::Win32::UI::Shell::{AssocQueryStringW, ASSOCF_NONE, ASSOCSTR_EXECUTABLE};
    let Some(ext) = path.extension() else { return false };
    let ext = wide(&format!(".{}", ext.to_string_lossy()));
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            PCWSTR(ext.as_ptr()),
            w!("open"),
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
        .is_ok()
    }
}

/// 0 = not checked yet, 1 = off, 2 = on (asking the Task Scheduler takes a moment).
static AUTOSTART: AtomicU32 = AtomicU32::new(0);

pub fn autostart_enabled() -> bool {
    match AUTOSTART.load(Ordering::Relaxed) {
        0 => {
            let on = crate::autostart::enabled();
            AUTOSTART.store(if on { 2 } else { 1 }, Ordering::Relaxed);
            on
        }
        v => v == 2,
    }
}

/// Create/delete the logon task, elevated if this Wixen-Shell is.
pub fn set_autostart(on: bool) -> Result<()> {
    AUTOSTART.store(0, Ordering::Relaxed);
    crate::autostart::set(on, crate::autostart::is_elevated())
}
