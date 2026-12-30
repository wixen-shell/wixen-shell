//! Out-of-context WinEvent hooks, and the shell hook for windows asking for attention.
//! Callbacks only enqueue; the main loop drains the queue, so no WM state is touched
//! re-entrantly from inside a message dispatch.

use std::cell::RefCell;
use std::collections::VecDeque;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::sys::win::Win;

thread_local! {
    static QUEUE: RefCell<VecDeque<(u32, Win)>> = const { RefCell::new(VecDeque::new()) };
}

/// Not a WinEvent: a window flashes to ask for attention (`FlashWindow`, shell hook
/// `HSHELL_FLASH`). In the range Windows leaves to applications, so no hook reports it.
pub const EVENT_FLASH: u32 = 0xAFFF;
/// `HSHELL_FLASH` (`HSHELL_REDRAW | HSHELL_HIGHBIT`).
const HSHELL_FLASH: usize = 0x8006;

/// Queue `event` on `hwnd` and wake the main loop if it waits.
fn push(event: u32, hwnd: HWND) {
    // GetMessageW runs WinEvent callbacks internally without returning, so post ourselves
    // a message to make the main loop wake up and drain the queue.
    let was_empty = QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        let e = q.is_empty();
        q.push_back((event, Win::from_hwnd(hwnd)));
        e
    });
    if was_empty {
        unsafe {
            let _ = PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn on_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if hwnd.is_invalid() || id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    if event != EVENT_OBJECT_DESTROY && GetAncestor(hwnd, GA_ROOT) != hwnd {
        return;
    }
    // Titles change all the time: only those of veiled windows (waiting for one) matter.
    if event == EVENT_OBJECT_NAMECHANGE && !crate::sys::veil::is_veiled(crate::sys::win::Win::from_hwnd(hwnd)) {
        return;
    }
    push(event, hwnd);
}

thread_local! {
    /// The message Windows sends shell hook notifications with (`RegisterWindowMessage("SHELLHOOK")`).
    static SHELLHOOK: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

unsafe extern "system" fn shell_wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != 0 && msg == SHELLHOOK.with(|m| m.get()) {
        if wp.0 == HSHELL_FLASH && lp.0 != 0 {
            push(EVENT_FLASH, HWND(lp.0 as *mut _));
        }
        return LRESULT(0);
    }
    // Logoff or shutdown: Windows ends the process without letting it exit, so put things back now.
    if msg == WM_ENDSESSION && wp.0 != 0 {
        crate::sys::recovery::restore_all();
        return LRESULT(0);
    }
    DefWindowProcW(h, msg, wp, lp)
}

/// A hidden window registered for the shell hook messages (sent only to such windows).
fn shell_hook_window() -> Option<HWND> {
    crate::sys::win32::register_class(w!("WixenShellHook"), Some(shell_wndproc));
    unsafe {
        SHELLHOOK.with(|m| m.set(RegisterWindowMessageW(w!("SHELLHOOK"))));
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("WixenShellHook"),
            w!("Wixen-Shell shell hook"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                .ok()
                .map(|h| h.into()),
            None,
        )
        .ok()?;
        if !RegisterShellHookWindow(h).as_bool() {
            tracing::warn!("RegisterShellHookWindow failed: windows asking for attention go unnoticed");
        }
        Some(h)
    }
}

pub struct Hooks(Vec<HWINEVENTHOOK>, Option<HWND>);

pub fn install() -> Hooks {
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];
    let hooks = ranges
        .iter()
        .map(|(a, b)| unsafe { SetWinEventHook(*a, *b, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT) })
        .filter(|h| !h.is_invalid())
        .collect();
    Hooks(hooks, shell_hook_window())
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        if let Some(h) = self.1.take() {
            unsafe {
                let _ = DeregisterShellHookWindow(h);
                let _ = DestroyWindow(h);
            }
        }
    }
}

pub fn drain() -> Vec<(u32, Win)> {
    QUEUE.with(|q| q.borrow_mut().drain(..).collect())
}

/// Event `ev` in words, for the log.
pub fn name(ev: u32) -> &'static str {
    match ev {
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => "a window shown",
        EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => "a window hidden",
        EVENT_OBJECT_CREATE => "a window created",
        EVENT_OBJECT_DESTROY => "a window closed",
        EVENT_SYSTEM_FOREGROUND => "the focus",
        EVENT_OBJECT_LOCATIONCHANGE => "a window moved",
        _ => "another event",
    }
}
