//! Taskbar buttons of windows on hidden workspaces (`hyprwin:taskbar_per_workspace`), through the
//! shell's ITaskbarList (DeleteTab / AddTab).

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Registry::{RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};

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

// ── "Show my taskbar apps on: taskbar where window is open" ─────────────────────────────────
// HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced
//   MMTaskbarEnabled = 1  (taskbar on all displays)
//   MMTaskbarMode    = 2  (0 all taskbars, 1 main + where open, 2 where open)

const ADVANCED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
const MM_ENABLED: PCWSTR = w!("MMTaskbarEnabled");
const MM_MODE: PCWSTR = w!("MMTaskbarMode");

/// Values before we changed them (None inside = the value did not exist).
static MM_ORIG: Mutex<Option<(Option<u32>, Option<u32>)>> = Mutex::new(None);

fn read_dword(name: PCWSTR) -> Option<u32> {
    let mut v = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            ADVANCED,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as *mut c_void),
            Some(&mut size),
        )
        .ok()
        .ok()
        .map(|_| v)
    }
}

fn write_dword(name: PCWSTR, v: Option<u32>) {
    unsafe {
        match v {
            Some(v) => {
                let _ = RegSetKeyValueW(HKEY_CURRENT_USER, ADVANCED, name, REG_DWORD.0, Some(&v as *const _ as *const c_void), 4);
            }
            None => {
                let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, ADVANCED, name);
            }
        }
    }
}

/// Tell Explorer to re-read its taskbar settings (what the Settings app does).
fn notify_taskbar() {
    let s: Vec<u16> = "TraySettings\0".encode_utf16().collect();
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(s.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
}

/// Current (MMTaskbarEnabled, MMTaskbarMode).
pub fn where_window_open_status() -> (Option<u32>, Option<u32>) {
    (read_dword(MM_ENABLED), read_dword(MM_MODE))
}

/// Turn "taskbar where window is open" on, remembering the previous values.
pub fn enable_where_window_open() {
    let (enabled, mode) = where_window_open_status();
    if enabled == Some(1) && mode == Some(2) {
        return;
    }
    let mut orig = MM_ORIG.lock().unwrap();
    if orig.is_none() {
        *orig = Some((enabled, mode));
    }
    write_dword(MM_ENABLED, Some(1));
    write_dword(MM_MODE, Some(2));
    notify_taskbar();
    tracing::info!("taskbar: apps shown on the taskbar where the window is open (was {enabled:?}/{mode:?})");
}

/// Put the user's previous setting back, if we changed it.
pub fn restore_where_window_open() {
    let orig = match MM_ORIG.lock() {
        Ok(mut g) => g.take(),
        Err(p) => p.into_inner().take(),
    };
    if let Some((enabled, mode)) = orig {
        write_dword(MM_ENABLED, enabled);
        write_dword(MM_MODE, mode);
        notify_taskbar();
    }
}