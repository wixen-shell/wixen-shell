//! Out-of-context WinEvent hooks. Callbacks only enqueue; the main loop drains the queue,
//! so no WM state is touched re-entrantly from inside a message dispatch.

use std::cell::RefCell;
use std::collections::VecDeque;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::sys::win::Win;

thread_local! {
    static QUEUE: RefCell<VecDeque<(u32, Win)>> = const { RefCell::new(VecDeque::new()) };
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
    // GetMessageW runs WinEvent callbacks internally without returning, so post ourselves
    // a message to make the main loop wake up and drain the queue.
    let was_empty = QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        let e = q.is_empty();
        q.push_back((event, Win::from_hwnd(hwnd)));
        e
    });
    if was_empty {
        let _ = PostThreadMessageW(GetCurrentThreadId(), WM_APP, WPARAM(0), LPARAM(0));
    }
}

pub struct Hooks(Vec<HWINEVENTHOOK>);

pub fn install() -> Hooks {
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];
    let hooks = ranges
        .iter()
        .map(|(a, b)| unsafe { SetWinEventHook(*a, *b, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT) })
        .filter(|h| !h.is_invalid())
        .collect();
    Hooks(hooks)
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
    }
}

pub fn drain() -> Vec<(u32, Win)> {
    QUEUE.with(|q| q.borrow_mut().drain(..).collect())
}
