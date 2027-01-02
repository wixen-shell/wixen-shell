//! Thin, safe-ish helpers around top-level Win32 windows.

use crate::sys::win32::dwm_set;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE,
};

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::{Insets, Rect};

pub fn rect_from(r: RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn to_rect(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

/// Invisible borders of each window, last measured while shown (`Win::invisible_borders`).
// shortcut: entries of closed windows are never removed (a few bytes each), fine for a session;
// prune on EVENT_OBJECT_DESTROY if it ever matters.
static SHOWN_BORDERS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, Insets>>> =
    std::sync::LazyLock::new(Default::default);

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
        let len = unsafe { GetWindowTextLengthW(self.hwnd()) };
        let mut buf = vec![0u16; len.max(0) as usize + 1];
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
        let path = self.exe_path();
        path.rsplit('\\').next().unwrap_or_default().to_string()
    }

    /// Executable name without its extension, e.g. `Code` (empty if access is denied).
    pub fn exe_stem(self) -> String {
        let path = self.exe_path();
        std::path::Path::new(&path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The AppUserModelID set on the window itself (a browser's web app, an Electron app...).
    pub fn window_app_id(self) -> Option<String> {
        use windows::core::GUID;
        use windows::Win32::Foundation::PROPERTYKEY;
        use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
        const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
            fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
            pid: 5,
        };
        // SAFETY: a property store of our window handle.
        unsafe {
            SHGetPropertyStoreForWindow::<IPropertyStore>(self.hwnd())
                .and_then(|ps| ps.GetValue(&PKEY_APP_USER_MODEL_ID))
                .map(|v| v.to_string())
                .ok()
                .filter(|s| !s.is_empty())
        }
    }

    /// The AppUserModelID the taskbar groups this window under, when it has one: set on the
    /// window, else its process's package identity (Store / MSIX apps: Teams, Claude...), else
    /// Explorer's own for its windows.
    pub fn app_id(self) -> Option<String> {
        let own = self.window_app_id();
        if own.is_some() {
            return own;
        }
        if let Some(id) = pid_app_id(self.pid()) {
            return Some(id);
        }
        self.exe_stem()
            .eq_ignore_ascii_case("explorer")
            .then(|| "Microsoft.Windows.Explorer".to_string())
    }

    /// Full path of the executable (empty if access is denied).
    pub fn exe_path(self) -> String {
        pid_exe_path(self.pid())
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
    /// Fullscreen of its own (Remote Desktop, a browser's F11, a borderless game), as far as its
    /// style says: no title bar nor border, a system menu, not topmost (an overlay).
    pub fn has_fullscreen_style(self) -> bool {
        let st = self.style();
        !st.contains(WS_CAPTION)
            && !st.contains(WS_THICKFRAME)
            && st.contains(WS_SYSMENU)
            && !self.ex_style().contains(WS_EX_TOPMOST)
    }
    /// `has_fullscreen_style`, and covering its whole monitor.
    pub fn covers_monitor_fullscreen(self) -> bool {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL};
        if !self.has_fullscreen_style() {
            return false;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mon = unsafe { MonitorFromWindow(self.hwnd(), MONITOR_DEFAULTTONULL) };
        if mon.is_invalid() || !unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() {
            return false;
        }
        let m = rect_from(mi.rcMonitor);
        self.window_rect().intersection(&m) == m
    }
    /// On no monitor at all (parked).
    pub fn off_screen(self) -> bool {
        use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
        unsafe { MonitorFromWindow(self.hwnd(), MONITOR_DEFAULTTONULL) }.is_invalid()
    }
    /// False while a modal window of it is open.
    pub fn is_enabled(self) -> bool {
        unsafe { windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(self.hwnd()).as_bool() }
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
    /// The window it belongs to, if a real one: a zero-size owner (Delphi's `TApplication`
    /// window, which owns every form of the application) makes it a top-level window.
    pub fn owner(self) -> Option<Win> {
        unsafe { GetWindow(self.hwnd(), GW_OWNER) }
            .ok()
            .filter(|h| !h.is_invalid())
            .map(Win::from_hwnd)
            .filter(|o| !o.window_rect().is_empty())
    }

    /// The window to activate for it: its dialog open last ("save changes?"), or itself.
    pub fn last_popup(self) -> Win {
        Win::from_hwnd(unsafe { GetLastActivePopup(self.hwnd()) })
    }

    /// Cloaked by DWM: on another virtual desktop, suspended UWP app, etc. Not by our own veil
    /// (`sys::veil`): a veiled window is shown by the overlay and stays manageable.
    pub fn is_cloaked(self) -> bool {
        let flags = self.cloak_flags();
        if flags & crate::sys::shellcloak::SHELL != 0 && crate::sys::veil::is_veiled(self) {
            return flags & !crate::sys::shellcloak::SHELL != 0;
        }
        flags != 0
    }

    /// Who cloaks it (`DWMWA_CLOAKED` bits, see `shellcloak`): 0 when not cloaked.
    pub fn cloak_flags(self) -> u32 {
        let mut v = 0u32;
        let _ = unsafe { DwmGetWindowAttribute(self.hwnd(), DWMWA_CLOAKED, &mut v as *mut _ as *mut c_void, 4) };
        v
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

    /// Where a minimized window comes back when restored (window rect, in workspace coordinates:
    /// relative to the main monitor's work area).
    pub fn normal_rect(self) -> Option<Rect> {
        let mut p = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowPlacement(self.hwnd(), &mut p) }.ok()?;
        Some(rect_from(p.rcNormalPosition))
    }

    /// Invisible border thickness between the window rect and the visible frame.
    /// Minimized, its rects are those of its minimized caption (no invisible borders); parked off
    /// every monitor (a hidden workspace), Windows recomputes its frame without them when the
    /// colours change: either way the ones it had when last measured shown, which it gets back.
    pub fn invisible_borders(self) -> Insets {
        let Ok(mut shown) = SHOWN_BORDERS.lock() else {
            return self.measured_borders();
        };
        if self.is_minimized() || self.off_screen() {
            return shown
                .get(&self.id())
                .copied()
                .unwrap_or_else(|| self.measured_borders());
        }
        let b = self.measured_borders();
        // (Read while it moves, its two rects can be those of different places: placed with that,
        // it would go off by as much.)
        match shown.get(&self.id()) {
            Some(known) if !plausible(b) => *known,
            _ => {
                shown.insert(self.id(), b);
                b
            }
        }
    }

    /// Off every monitor, it dropped the invisible borders it had when shown (`invisible_borders`).
    pub fn lost_borders(self) -> bool {
        self.measured_borders() != self.invisible_borders()
    }

    /// Its invisible borders as last measured shown (saved with the session).
    pub fn known_borders(self) -> Option<Insets> {
        SHOWN_BORDERS.lock().ok()?.get(&self.id()).copied()
    }

    /// Its invisible borders as measured shown by a previous run: a window still minimized at
    /// start would otherwise be placed with those of its minimized caption when restored.
    pub fn remember_borders(self, b: Insets) {
        if let Ok(mut shown) = SHOWN_BORDERS.lock() {
            shown.entry(self.id()).or_insert(b);
        }
    }

    fn measured_borders(self) -> Insets {
        let w = self.window_rect();
        let f = self.frame_rect();
        Insets {
            l: f.x - w.x,
            t: f.y - w.y,
            r: w.right() - f.right(),
            b: w.bottom() - f.bottom(),
        }
    }

    /// Convert a desired visible rect to the window rect to pass to `SetWindowPos`.
    pub fn window_rect_for(self, visible: Rect) -> Rect {
        visible.outset(self.invisible_borders())
    }

    /// Heuristic: is this a normal application window a tiling WM should manage?
    pub fn is_manageable(self) -> bool {
        !self.is_minimized() && self.is_app_window()
    }

    /// A dialog of another window (properties, "save as", installer steps...): owned, with a
    /// title bar. Wixen-Shell floats it above the tiles, on its owner's workspace.
    pub fn is_dialog(self) -> bool {
        if !self.is_visible() || self.is_minimized() || self.is_cloaked() || self.owner().is_none() {
            return false;
        }
        if self.pid() == unsafe { GetCurrentProcessId() } {
            return false;
        }
        let ex = self.ex_style();
        if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) {
            return false;
        }
        let st = self.style();
        if st.contains(WS_CHILD) || !st.contains(WS_CAPTION) || self.title().is_empty() {
            return false;
        }
        !is_shell_class(&self.class())
    }

    /// A normal application window, minimized or not (what a taskbar would list).
    pub fn is_app_window(self) -> bool {
        !self.is_cloaked() && self.is_app_window_once_shown()
    }

    /// `is_app_window`, for a window still cloaked (WinUI apps such as Windows Terminal exist,
    /// and even take the foreground, cloaked before showing).
    pub fn is_app_window_once_shown(self) -> bool {
        self.not_app_window_because().is_none()
    }

    /// Why `is_app_window_once_shown` is false (for the log), None if it is true.
    pub fn not_app_window_because(self) -> Option<&'static str> {
        if !self.is_visible() {
            return Some("not visible");
        }
        self.not_app_window_once_visible_because()
    }

    /// Can never become an application window Wixen-Shell manages, whatever it does next (its
    /// title, frame and cloak may still change): ours, a tool window, a child, a shell window,
    /// or an owned popup without a title bar (menus, drop-downs).
    pub fn never_app_window(self) -> bool {
        let ex = self.ex_style();
        let st = self.style();
        self.own_unmanaged()
            || ex.contains(WS_EX_TOOLWINDOW)
            || ex.contains(WS_EX_NOACTIVATE)
            || st.contains(WS_CHILD)
            || (self.owner().is_some() && !st.contains(WS_CAPTION))
            || is_shell_class(&self.class())
    }

    /// One of Wixen-Shell's own windows, except those it manages: the test windows and the
    /// viewer of a shared screen.
    fn own_unmanaged(self) -> bool {
        if self.pid() != unsafe { GetCurrentProcessId() } {
            return false;
        }
        let class = self.class();
        !class.starts_with("WixenTest") && class != crate::ui::viewer::CLASS
    }

    /// Why a window would not be an application window once visible (File Explorer's new window
    /// takes the foreground ~200 ms before it shows).
    fn not_app_window_once_visible_because(self) -> Option<&'static str> {
        if self.owner().is_some() {
            return Some("owned");
        }
        if self.own_unmanaged() {
            return Some("Wixen-Shell's own");
        }
        let ex = self.ex_style();
        if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) {
            return Some("tool window");
        }
        let st = self.style();
        if st.contains(WS_CHILD) {
            return Some("child window");
        }
        if !(st.contains(WS_CAPTION) || st.contains(WS_THICKFRAME)) && !self.covers_monitor_fullscreen() {
            return Some("no title bar or border");
        }
        if self.title().is_empty() {
            return Some("no title");
        }
        // (Delphi's `TApplication`: visible, but only there for the taskbar button.)
        if self.window_rect().is_empty() {
            return Some("zero size");
        }
        if is_shell_class(&self.class()) {
            return Some("shell window");
        }
        None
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
            | "WixenOverlay"
            | "WixenGrab"
            | "WixenNotify"
            | "WixenAlert"
            | "WixenDim"
            | "WixenRing"
            | "WixenScene"
            | "WixenGallery"
            | "WixenCorner"
            | "WixenBar"
            | "WixenJoint"
            | "WixenBlack"
            | "WixenLauncher"
            | "WixenDock"
            | "WixenLabel"
            | "WixenPeek"
            | "WixenPointerBlur"
    ) || class.starts_with("LockScreen") // Lock screen layers (one per monitor): never moved.
}

/// All top-level windows, in z-order from top to bottom.
/// Class of the synthetic test windows (`--test`).
pub const TEST_CLASS: &str = "WixenTestWin";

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

/// Asks `w` to compute its frame again (after its move, both asynchronous). Off every monitor, an
/// app may drop its invisible borders when the colours change (Electron): back on screen, it
/// would keep them off until resized.
pub fn refresh_frame(w: Win) {
    let flags = SWP_NOMOVE
        | SWP_NOSIZE
        | SWP_NOZORDER
        | SWP_NOOWNERZORDER
        | SWP_NOACTIVATE
        | SWP_FRAMECHANGED
        | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(w.hwnd(), None, 0, 0, 0, 0, flags) };
}

/// Move without resizing: the app does not relayout or repaint (used for parking).
pub fn move_windows(items: &[(Win, i32, i32)]) {
    move_windows_with(items, SET_WINDOW_POS_FLAGS(0));
}

/// `move_windows` for windows that keep themselves in place (mstsc's connection bar, in its
/// WM_WINDOWPOSCHANGING): not asked.
pub fn move_windows_unvetoed(items: &[(Win, i32, i32)]) {
    move_windows_with(items, SWP_NOSENDCHANGING);
}

/// `move_windows` to park windows off-screen: a window fullscreen by itself keeps its monitor
/// (a browser in fullscreen), so it is not asked.
pub fn park_windows(items: &[(Win, i32, i32)]) {
    let (forced, asked): (Vec<_>, Vec<_>) = items.iter().partition(|(w, ..)| w.has_fullscreen_style());
    move_windows(&asked);
    move_windows_unvetoed(&forced);
}

fn move_windows_with(items: &[(Win, i32, i32)], extra: SET_WINDOW_POS_FLAGS) {
    for (w, x, y) in items {
        unsafe {
            let _ = SetWindowPos(
                w.hwnd(),
                None,
                *x,
                *y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS | extra,
            );
        }
    }
}

/// Bring `w` to the foreground, working around the foreground lock.
pub fn focus_window(w: Win) {
    unsafe {
        if GetForegroundWindow() == w.hwnd() {
            return;
        }
        if w.is_minimized() {
            restore_window(w);
        }
        if SetForegroundWindow(w.hwnd()).as_bool() && GetForegroundWindow() == w.hwnd() {
            return;
        }
        // Injecting any input makes us "the process that received the last input event",
        // which allows SetForegroundWindow. 0xE8 is an unassigned virtual key.
        tap_key(0xE8);
        let _ = SetForegroundWindow(w.hwnd());
    }
}

/// `b` can be invisible borders: they are a few pixels thick, at any scaling.
fn plausible(b: Insets) -> bool {
    [b.l, b.t, b.r, b.b].iter().all(|v| v.abs() <= 64)
}

/// Press and release virtual key `vk` (injected input).
pub fn tap_key(vk: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(
            &[key(Default::default()), key(KEYEVENTF_KEYUP)],
            std::mem::size_of::<INPUT>() as i32,
        )
    };
}

/// Windows 11 DWM border colour: `Some(0xRRGGBB)`, `None` = no border, or system default.
pub enum BorderColor {
    Rgb(u32),
    Hidden,
    Default,
}

pub fn set_border_color(w: Win, c: BorderColor) {
    let v: u32 = match c {
        // COLORREF is 0x00BBGGRR.
        BorderColor::Rgb(rgb) => ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF),
        BorderColor::Hidden => 0xFFFF_FFFE,
        BorderColor::Default => 0xFFFF_FFFF,
    };
    dwm_set(w.hwnd(), DWMWA_BORDER_COLOR, &v);
}

/// 0 = system default, 1 = square, 2 = round, 3 = small round (DWM_WINDOW_CORNER_PREFERENCE).
pub fn set_corner_preference(w: Win, pref: u32) {
    dwm_set(w.hwnd(), DWMWA_WINDOW_CORNER_PREFERENCE, &pref);
}

/// Over a whole monitor, Explorer would take `w`, one of our windows, for a fullscreen application,
/// and put its taskbar under the windows: not this one.
pub fn never_fullscreen(w: Win) {
    let yes = windows::Win32::Foundation::HANDLE(1 as _);
    let _ = unsafe { SetPropW(w.hwnd(), windows::core::w!("NonRudeHWND"), Some(yes)) };
}

/// Turn Windows' own open/close/minimize animations of `w` off (Wixen-Shell animates instead).
pub fn set_transitions_disabled(w: Win, disabled: bool) {
    dwm_set(w.hwnd(), DWMWA_TRANSITIONS_FORCEDISABLED, &BOOL(disabled as i32));
}

pub const HTCAPTION: i64 = 2;
pub const HTCLOSE: i64 = 20;
pub const HTMINBUTTON: i64 = 8;
pub const HTMAXBUTTON: i64 = 9;
pub const HIT_NO_ANSWER: i64 = -999;

/// WM_NCHITTEST result at (x, y), HIT_NO_ANSWER on timeout (short: a hung application cannot
/// block us).
pub fn hit_test(w: Win, x: i32, y: i32) -> i64 {
    let lp = ((y as u32 & 0xFFFF) << 16 | (x as u32 & 0xFFFF)) as isize;
    let mut res = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            w.hwnd(),
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(lp),
            SMTO_ABORTIFHUNG,
            30,
            Some(&mut res),
        )
    };
    if ok.0 == 0 {
        HIT_NO_ANSWER
    } else {
        res as isize as i64
    }
}

/// Does the application of `w` answer, within 30 ms? To ask before what waits for it: Windows only
/// calls it hung (`IsHungAppWindow`) after 5 s.
pub fn answers(w: Win) -> bool {
    hit_test(w, 0, 0) != HIT_NO_ANSWER
}

/// The caption button Windows draws at (x, y) (HTMINBUTTON, HTMAXBUTTON, HTCLOSE), for a window
/// with the standard title bar: some answer WM_NCHITTEST with narrower buttons than are drawn
/// (mstsc: the left half of its maximize button said minimize). None for a title bar drawn by
/// the application (its client area reaching the top: a browser), or off the buttons.
pub fn drawn_caption_button(w: Win, x: i32, y: i32) -> Option<i64> {
    let wr = w.window_rect();
    let mut client = RECT::default();
    let mut origin = windows::Win32::Foundation::POINT::default();
    unsafe {
        GetClientRect(w.hwnd(), &mut client).ok()?;
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(w.hwnd(), &mut origin);
    }
    // (A standard title bar is above the client area.)
    if origin.y - wr.y < 16 {
        return None;
    }
    let mut b = RECT::default();
    unsafe {
        DwmGetWindowAttribute(
            w.hwnd(),
            windows::Win32::Graphics::Dwm::DWMWA_CAPTION_BUTTON_BOUNDS,
            &mut b as *mut _ as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .ok()?;
    }
    // (Relative to the window rect.)
    let b = Rect::new(wr.x + b.left, wr.y + b.top, b.right - b.left, b.bottom - b.top);
    if !b.contains(x, y) {
        return None;
    }
    let st = w.style();
    let min_max = st.contains(WS_MINIMIZEBOX) || st.contains(WS_MAXIMIZEBOX);
    Some(caption_button_in(b.x, b.right(), x, min_max))
}

/// Which of the caption buttons drawn from `left` to `right` is at `x`: minimize, maximize and
/// close in thirds, or close alone.
fn caption_button_in(left: i32, right: i32, x: i32, min_max: bool) -> i64 {
    if !min_max {
        return HTCLOSE;
    }
    match (x - left) * 3 / (right - left).max(1) {
        0 => HTMINBUTTON,
        1 => HTMAXBUTTON,
        _ => HTCLOSE,
    }
}

/// Smallest visible frame (w, h) the application allows (WM_GETMINMAXINFO, which Windows marshals
/// across processes), if it says. Many do (Teams, Settings, WinUI, Electron); some enforce their
/// minimum another way and answer nothing (Firefox): those are learnt when they refuse a size.
pub fn min_frame_size(w: Win) -> Option<(i32, i32)> {
    let mmi = min_max_info(w)?;
    let (x, y) = (mmi.ptMinTrackSize.x, mmi.ptMinTrackSize.y);
    // Below that it is no real constraint (or the system's own defaults).
    if x < 200 && y < 150 {
        return None;
    }
    let b = w.invisible_borders();
    Some(((x - b.l - b.r).max(0), (y - b.t - b.b).max(0)))
}

/// Largest window rect (w, h) the application allows (WM_GETMINMAXINFO), if it says.
pub fn max_window_size(w: Win) -> Option<(i32, i32)> {
    let mmi = min_max_info(w)?;
    let (x, y) = (mmi.ptMaxTrackSize.x, mmi.ptMaxTrackSize.y);
    (x > 0 && y > 0).then_some((x, y))
}

/// Height of a horizontal scrollbar in `w`, at its DPI.
pub fn hscroll_height(w: Win) -> i32 {
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(w.hwnd()) }.max(96);
    unsafe { windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CYHSCROLL, dpi) }
}

fn min_max_info(w: Win) -> Option<MINMAXINFO> {
    let mut mmi = MINMAXINFO::default();
    let mut res = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            w.hwnd(),
            WM_GETMINMAXINFO,
            WPARAM(0),
            LPARAM(&mut mmi as *mut _ as isize),
            SMTO_ABORTIFHUNG,
            50,
            Some(&mut res),
        )
    };
    (ok.0 != 0).then_some(mmi)
}

/// The lowest of the windows moved with the mouse, or their image while an animation plays (0:
/// none): the dock and the bar stay right below it.
static CARRIED: AtomicIsize = AtomicIsize::new(0);

pub fn set_carried(w: Option<Win>) {
    CARRIED.store(w.map_or(0, |w| w.0), Ordering::Relaxed);
}

/// What the dock and the bar go right below, always on top.
pub fn panels_after() -> HWND {
    let w = Win(CARRIED.load(Ordering::Relaxed));
    // (Below a window no longer always-on-top, they would not be either.)
    if w.0 != 0 && w.is_visible() && w.ex_style().contains(WS_EX_TOPMOST) {
        w.hwnd()
    } else {
        HWND_TOPMOST
    }
}

/// Make `w` always-on-top (or not), without activating it. `async_pos`: posted to the window's
/// thread (a busy app cannot block us); otherwise done now unless the app does not answer.
pub fn set_topmost(w: Win, on: bool, async_pos: bool) {
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let mut flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    if async_pos || !answers(w) {
        flags |= SWP_ASYNCWINDOWPOS;
    }
    unsafe {
        let _ = SetWindowPos(w.hwnd(), Some(after), 0, 0, 0, 0, flags);
    }
}

/// Put `w` on top of the (non-topmost) z-order without activating it.
pub fn raise_window(w: Win) {
    unsafe {
        let _ = SetWindowPos(
            w.hwnd(),
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

/// Give the keyboard focus to the desktop (nothing visible to focus on an empty workspace).
pub fn focus_desktop() {
    if let Some(desktop) = desktop() {
        focus_window(desktop);
    }
}

pub fn desktop() -> Option<Win> {
    let shell = unsafe { GetShellWindow() };
    (!shell.is_invalid()).then(|| Win::from_hwnd(shell))
}

pub fn close_window(w: Win) {
    unsafe {
        let _ = PostMessageW(Some(w.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

/// Like the title bar's minimize button (posted: a hung app cannot block us).
pub fn maximize_window(w: Win) {
    unsafe {
        let _ = PostMessageW(Some(w.hwnd()), WM_SYSCOMMAND, WPARAM(SC_MAXIMIZE as usize), LPARAM(0));
    }
}

pub fn minimize_window(w: Win) {
    unsafe {
        let _ = PostMessageW(Some(w.hwnd()), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
    }
}

/// Minimize `w` whatever its application does with SC_MINIMIZE (asynchronous: never blocks).
pub fn minimize_now(w: Win) {
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(
            w.hwnd(),
            windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE,
        );
    }
}

/// Restore `w` from maximized / minimized, now (callers read its rect right after), unless the app
/// is hung: the call would wait for it.
/// shortcut: Windows calls an app hung after ~5 s without answering; one frozen more recently
/// still blocks us. Upgrade to ShowWindowAsync if that shows up in practice.
pub fn restore_window(w: Win) {
    unsafe {
        if !IsHungAppWindow(w.hwnd()).as_bool() {
            let _ = ShowWindow(w.hwnd(), SW_RESTORE);
        }
    }
}

/// Restore minimized `w` without activating it, at the place of window rect `r` (in workspace
/// coordinates, see `normal_rect`) but its size as minimized, unless the app is hung (the call
/// would wait for it). (Not off-screen: Windows brings such a window back onto the main monitor.)
/// The caller resizes it to `r` right after: some applications (Arke) do not resize their content
/// when restored at another size, as they do when resized shown.
pub fn restore_to(w: Win, r: Rect) {
    unsafe {
        if IsHungAppWindow(w.hwnd()).as_bool() {
            return;
        }
        let mut p = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if GetWindowPlacement(w.hwnd(), &mut p).is_err() {
            return;
        }
        let size = rect_from(p.rcNormalPosition);
        p.rcNormalPosition = to_rect(Rect::new(r.x, r.y, size.w, size.h));
        p.showCmd = SW_SHOWNOACTIVATE.0 as u32;
        // Back to its normal rect, never maximized.
        p.flags = WINDOWPLACEMENT_FLAGS(0);
        let _ = SetWindowPlacement(w.hwnd(), &p);
    }
}

pub fn foreground() -> Option<Win> {
    let h = unsafe { GetForegroundWindow() };
    (!h.is_invalid()).then(|| Win::from_hwnd(h))
}

/// Keep the cursor within `r` (screen coordinates), or let it go everywhere again. Windows also
/// lets it go at the end of a move or resize by a title bar or border.
pub fn clip_cursor(r: Option<Rect>) {
    let r = r.map(to_rect);
    unsafe {
        let _ = ClipCursor(r.as_ref().map(|r| r as *const RECT));
    }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = windows::Win32::Foundation::POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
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
        let Ok(mut hdwp) = BeginDeferWindowPos(items.len() as i32) else {
            return;
        };
        for (w, r) in items {
            match DeferWindowPos(hdwp, w.hwnd(), None, r.x, r.y, r.w, r.h, flags) {
                Ok(h) => hdwp = h,
                Err(_) => return,
            }
        }
        let _ = EndDeferWindowPos(hdwp);
    }
}

/// Full path of process `pid`'s executable (empty if access is denied).
pub fn pid_exe_path(pid: u32) -> String {
    // SAFETY: a process handle closed below, and a buffer whose length is passed along.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

/// The package identity's AppUserModelID of process `pid` (Store / MSIX apps), if it has one.
pub fn pid_app_id(pid: u32) -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
    // SAFETY: a process handle closed below, and a buffer whose length is passed along.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let r = GetApplicationUserModelId(h, &mut len, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(h);
        // (`len` counts the terminating null.)
        (r == ERROR_SUCCESS && len > 1).then(|| String::from_utf16_lossy(&buf[..len as usize - 1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_application_is_not_waited_for() {
        use std::time::{Duration, Instant};
        const STUCK: Duration = Duration::from_secs(2);
        // (Off-screen.)
        let window = || unsafe {
            let (ex, style) = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP | WS_VISIBLE);
            let (class, at) = (windows::core::w!("STATIC"), -30000);
            CreateWindowExW(ex, class, None, style, at, at, 100, 100, None, None, None, None).unwrap()
        };
        let mine = window();
        assert!(answers(Win::from_hwnd(mine)));
        let _ = unsafe { DestroyWindow(mine) };
        let (tx, rx) = std::sync::mpsc::channel();
        let app = std::thread::spawn(move || {
            tx.send(Win::from_hwnd(window())).unwrap();
            std::thread::sleep(STUCK);
        });
        let w = rx.recv().unwrap();
        let t = Instant::now();
        assert!(!answers(w));
        set_topmost(w, true, false);
        assert!(t.elapsed() < STUCK / 2, "{:?}", t.elapsed());
        app.join().unwrap();
    }

    #[test]
    fn caption_buttons_in_thirds() {
        // mstsc: buttons drawn from 1761 to 1907 of its window.
        assert_eq!(caption_button_in(1761, 1907, 1790, true), HTMINBUTTON);
        assert_eq!(caption_button_in(1761, 1907, 1815, true), HTMAXBUTTON);
        assert_eq!(caption_button_in(1761, 1907, 1900, true), HTCLOSE);
        assert_eq!(caption_button_in(1761, 1907, 1790, false), HTCLOSE);
    }

    #[test]
    fn borders_read_while_the_window_moves() {
        let b = |l, r| Insets { l, t: 0, r, b: 7 };
        assert!(plausible(b(7, 7)));
        // Its window rect on screen, its frame still parked.
        assert!(!plausible(b(1739, -1725)));
    }
}
