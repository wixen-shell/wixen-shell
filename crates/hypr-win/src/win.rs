//! Thin, safe-ish helpers around top-level Win32 windows.

use std::ffi::c_void;

use hypr_core::geom::{Insets, Rect};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn rect_from(r: RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn to_rect(r: Rect) -> RECT {
    RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() }
}

/// `HWND` wrapper that is `Send`, `Hash` and cheap to copy.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Win(pub isize);

impl Win {
    pub fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }
    pub fn from_hwnd(h: HWND) -> Self {
        Win(h.0 as isize)
    }
    pub fn id(self) -> u64 {
        self.0 as u64
    }
    pub fn from_id(id: u64) -> Self {
        Win(id as isize)
    }

    pub fn title(self) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(self.hwnd(), &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    pub fn class(self) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetClassNameW(self.hwnd(), &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    pub fn pid(self) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(self.hwnd(), Some(&mut pid)) };
        pid
    }

    /// Executable file name, e.g. `Code.exe` (empty if access is denied).
    pub fn exe(self) -> String {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, self.pid()) else {
                return String::new();
            };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(h);
            if !ok {
                return String::new();
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            path.rsplit('\\').next().unwrap_or_default().to_string()
        }
    }

    pub fn exists(self) -> bool {
        unsafe { IsWindow(Some(self.hwnd())).as_bool() }
    }
    pub fn is_visible(self) -> bool {
        unsafe { IsWindowVisible(self.hwnd()).as_bool() }
    }
    pub fn is_minimized(self) -> bool {
        unsafe { IsIconic(self.hwnd()).as_bool() }
    }
    pub fn is_maximized(self) -> bool {
        unsafe { IsZoomed(self.hwnd()).as_bool() }
    }
    pub fn style(self) -> WINDOW_STYLE {
        WINDOW_STYLE(unsafe { GetWindowLongPtrW(self.hwnd(), GWL_STYLE) } as u32)
    }
    pub fn ex_style(self) -> WINDOW_EX_STYLE {
        WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(self.hwnd(), GWL_EXSTYLE) } as u32)
    }
    pub fn owner(self) -> Option<Win> {
        unsafe { GetWindow(self.hwnd(), GW_OWNER) }.ok().filter(|h| !h.is_invalid()).map(Win::from_hwnd)
    }

    /// Cloaked by DWM: on another virtual desktop, suspended UWP app, etc.
    pub fn is_cloaked(self) -> bool {
        let mut v = 0u32;
        unsafe {
            DwmGetWindowAttribute(self.hwnd(), DWMWA_CLOAKED, &mut v as *mut _ as *mut c_void, 4).is_ok() && v != 0
        }
    }

    /// Full window rect, including the invisible resize borders.
    pub fn window_rect(self) -> Rect {
        let mut r = RECT::default();
        let _ = unsafe { GetWindowRect(self.hwnd(), &mut r) };
        rect_from(r)
    }

    /// What the user actually sees (no invisible borders).
    pub fn frame_rect(self) -> Rect {
        let mut r = RECT::default();
        let ok = unsafe {
            DwmGetWindowAttribute(
                self.hwnd(),
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut r as *mut _ as *mut c_void,
                std::mem::size_of::<RECT>() as u32,
            )
        }
        .is_ok();
        if ok {
            rect_from(r)
        } else {
            self.window_rect()
        }
    }

    /// Invisible border thickness between the window rect and the visible frame.
    pub fn invisible_borders(self) -> Insets {
        let w = self.window_rect();
        let f = self.frame_rect();
        Insets { l: f.x - w.x, t: f.y - w.y, r: w.right() - f.right(), b: w.bottom() - f.bottom() }
    }

    /// Convert a desired visible rect to the window rect to pass to `SetWindowPos`.
    pub fn window_rect_for(self, visible: Rect) -> Rect {
        visible.outset(self.invisible_borders())
    }

    /// Heuristic: is this a normal application window a tiling WM should manage?
    pub fn is_manageable(self) -> bool {
        if !self.is_visible() || self.is_minimized() || self.is_cloaked() || self.owner().is_some() {
            return false;
        }
        if self.pid() == unsafe { GetCurrentProcessId() } && !self.class().starts_with("HyprwinTest") {
            return false;
        }
        let ex = self.ex_style();
        if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) {
            return false;
        }
        let st = self.style();
        if st.contains(WS_CHILD) || !(st.contains(WS_CAPTION) || st.contains(WS_THICKFRAME)) {
            return false;
        }
        if self.title().is_empty() {
            return false;
        }
        !is_shell_class(&self.class())
    }

    /// Visible on screen at all (used to draw static windows in the compositor).
    pub fn is_drawable(self) -> bool {
        self.is_visible() && !self.is_minimized() && !self.is_cloaked() && !self.window_rect().is_empty()
    }
}

pub fn is_shell_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "XamlExplorerHostIslandWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "HyprwinOverlay"
    )
}

/// All top-level windows, in z-order from top to bottom.
pub fn enum_windows() -> Vec<Win> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<Win>);
        v.push(Win::from_hwnd(h));
        BOOL(1)
    }
    let mut v: Vec<Win> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// Move/resize many windows in one batch without activating them.
/// `SWP_ASYNCWINDOWPOS` keeps a hung application from blocking us.
pub fn set_window_rects(items: &[(Win, Rect)], async_pos: bool) {
    if items.is_empty() {
        return;
    }
    let mut flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
    if async_pos {
        flags |= SWP_ASYNCWINDOWPOS;
    }
    unsafe {
        if async_pos {
            // DeferWindowPos does not support SWP_ASYNCWINDOWPOS.
            for (w, r) in items {
                let _ = SetWindowPos(w.hwnd(), None, r.x, r.y, r.w, r.h, flags);
            }
            return;
        }
        let Ok(mut hdwp) = BeginDeferWindowPos(items.len() as i32) else { return };
        for (w, r) in items {
            match DeferWindowPos(hdwp, w.hwnd(), None, r.x, r.y, r.w, r.h, flags) {
                Ok(h) => hdwp = h,
                Err(_) => return,
            }
        }
        let _ = EndDeferWindowPos(hdwp);
    }
}
