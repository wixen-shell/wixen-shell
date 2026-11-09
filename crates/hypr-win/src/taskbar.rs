//! Taskbar buttons of windows on hidden workspaces (`hyprwin:taskbar_per_workspace`), through the
//! shell's ITaskbarList (DeleteTab / AddTab).

use std::cell::RefCell;

use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};

use crate::win::Win;

thread_local! {
    static TASKBAR: RefCell<Option<ITaskbarList>> = const { RefCell::new(None) };
}

fn with_taskbar(f: impl FnOnce(&ITaskbarList)) {
    TASKBAR.with(|t| {
        let mut t = t.borrow_mut();
        if t.is_none() {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                if let Ok(tb) = CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER) {
                    if tb.HrInit().is_ok() {
                        *t = Some(tb);
                    }
                }
            }
        }
        if let Some(tb) = t.as_ref() {
            f(tb);
        }
    });
}

/// Remove the taskbar button of `w`.
pub fn hide_tab(w: Win) {
    with_taskbar(|tb| unsafe {
        let _ = tb.DeleteTab(w.hwnd());
    });
}

/// Give `w` its taskbar button back.
pub fn show_tab(w: Win) {
    with_taskbar(|tb| unsafe {
        let _ = tb.AddTab(w.hwnd());
    });
}
