//! Notification-area icons in Wixen-Shell's bar (bar module `tray`).
//!
//! Applications send their icons (Shell_NotifyIcon) to the first top-level window of class
//! `Shell_TrayWnd`. Wixen-Shell puts a hidden window of that class in front of Explorer's: it keeps a
//! copy of every icon and forwards every message, unchanged, to Explorer's taskbar, so nothing
//! is lost (and if Wixen-Shell goes away, Explorer still has every icon). At start it asks every
//! application to register its icons again (the "TaskbarCreated" broadcast Explorer sends after
//! a restart). Clicks on an icon are sent to its application like the taskbar does.
//!
//! The same window names a "taskband" (property `TaskbandHWND`), where ITaskbarList sends its
//! calls: Wixen-Shell keeps the badges (overlay icons) for the minimized windows' icons and forwards
//! everything to Explorer's taskband.
//!
//! Main thread only.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::core::{w, GUID};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// An icon an application registered.
#[derive(Clone, Debug)]
pub struct TrayIcon {
    /// Owner window and its id (how the application names the icon), or its GUID.
    pub hwnd: isize,
    pub uid: u32,
    pub guid: Option<GUID>,
    pub callback: u32,
    /// NIM_SETVERSION (0 = legacy, 3, 4).
    pub version: u32,
    /// Premultiplied BGRA, `ICON` × `ICON` (None until the app gives an icon).
    pub pixels: Option<Vec<u8>>,
    pub tip: String,
    pub hidden: bool,
    /// Changes when the picture changes (bitmap cache key).
    pub stamp: u64,
}

impl TrayIcon {
    /// Stable identity (bitmap / click key).
    pub fn key(&self) -> String {
        match self.guid {
            Some(g) => format!("{g:?}"),
            None => format!("{:x}:{}", self.hwnd, self.uid),
        }
    }
}

/// Size the icons are rasterised at.
pub const ICON: u32 = 16;

struct State {
    hwnd: HWND,
    /// Our taskband (receives the ITaskbarList calls of the applications).
    band: Option<HWND>,
    icons: Vec<TrayIcon>,
    stamp: u64,
    broadcast_at: Option<Instant>,
    /// The icons changed since they were last saved (`save`), and when that was.
    dirty: bool,
    saved_at: Option<Instant>,
    /// Badges applications put on their taskbar button (ITaskbarList3::SetOverlayIcon), by window.
    overlays: HashMap<isize, Overlay>,
}

/// A taskbar button badge (Teams' unread count, Outlook's envelope...).
#[derive(Clone, Debug)]
pub struct Overlay {
    /// Premultiplied BGRA, `BADGE` × `BADGE`.
    pub pixels: Vec<u8>,
    pub stamp: u64,
    /// Accessible description ("3 new messages").
    pub desc: String,
}

/// Size the badges are rasterised at.
pub const BADGE: u32 = 12;

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn taskbar_created() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// Explorer's own taskbar window: the `Shell_TrayWnd` of the desktop shell's process (not ours,
/// nor another Wixen-Shell's — a test instance).
pub fn real_taskbar() -> Option<HWND> {
    let me = unsafe { GetCurrentProcessId() };
    let mut shell = 0u32;
    unsafe { GetWindowThreadProcessId(GetShellWindow(), Some(&mut shell)) };
    let mut fallback = None;
    let mut after: Option<HWND> = None;
    unsafe {
        while let Ok(h) = FindWindowExW(None, after, w!("Shell_TrayWnd"), None) {
            if h.is_invalid() {
                break;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if shell != 0 && pid == shell {
                return Some(h);
            }
            if pid != me && fallback.is_none() {
                fallback = Some(h);
            }
            after = Some(h);
        }
    }
    fallback
}

/// Start capturing (idempotent).
pub fn start() {
    if with(|_| ()).is_some() {
        return;
    }
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(h) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("Shell_TrayWnd"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            tracing::warn!("systray: cannot create the capture window");
            return;
        };
        // Elevated, Windows (UIPI) would drop the applications' messages.
        for m in [WM_COPYDATA, taskbar_created()] {
            let _ = ChangeWindowMessageFilterEx(h, m, MSGFLT_ALLOW, None);
        }
        // ITaskbarList (badges, progress, fullscreen marks) looks for the window named by this
        // property on the first `Shell_TrayWnd`: without it, those calls would fail.
        let band = make_band(hinst.into());
        if let Some(b) = band {
            let _ = SetPropW(h, w!("TaskbandHWND"), Some(windows::Win32::Foundation::HANDLE(b.0)));
        }
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                band,
                icons: Vec::new(),
                stamp: 0,
                broadcast_at: None,
                dirty: false,
                saved_at: None,
                overlays: HashMap::new(),
            })
        });
        let saved = load();
        with(|st| {
            for mut i in saved {
                st.stamp += 1;
                i.stamp = st.stamp;
                st.icons.push(i);
            }
        });
        keep_in_front();
        broadcast();
        tracing::info!("systray: capturing notification-area icons");
    }
}

/// Stop capturing: the applications keep talking to Explorer.
pub fn stop() {
    let h = ST.with(|s| s.borrow_mut().take().map(|st| (st.hwnd, st.band, st.icons)));
    if let Some((h, band, icons)) = h {
        save(&icons);
        unsafe {
            let _ = RemovePropW(h, w!("TaskbandHWND"));
            let _ = DestroyWindow(h);
            if let Some(b) = band {
                let _ = DestroyWindow(b);
            }
        }
        tracing::info!("systray: stopped");
    }
}

/// Ask every application to register its icons again (they come through us).
fn broadcast() {
    with(|st| st.broadcast_at = Some(Instant::now()));
    unsafe {
        let _ = SendNotifyMessageW(HWND_BROADCAST, taskbar_created(), WPARAM(0), LPARAM(0));
    }
}

/// Our window must be the one applications find (the first `Shell_TrayWnd` in z-order):
/// Explorer raises its taskbar now and then.
pub fn keep_in_front() {
    let Some(h) = with(|st| st.hwnd) else { return };
    unsafe {
        let found = FindWindowW(w!("Shell_TrayWnd"), None).ok();
        if found != Some(h) {
            tracing::debug!("systray: another Shell_TrayWnd was in front, taking the place back");
            let _ = SetWindowPos(
                h,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    // Icons of applications that died without removing them.
    with(|st| {
        st.icons.retain(|i| {
            let alive = unsafe { IsWindow(Some(HWND(i.hwnd as *mut c_void))).as_bool() };
            if !alive {
                tracing::debug!("systray: dropped {} '{}' (window gone)", i.key(), i.tip);
                st.dirty = true;
            }
            alive
        });
        st.overlays
            .retain(|h, _| unsafe { IsWindow(Some(HWND(*h as *mut c_void))).as_bool() });
    });
    // At most every 10 s; also in `stop`.
    let due = with(|st| {
        let due = st.dirty && st.saved_at.is_none_or(|t| t.elapsed() >= Duration::from_secs(10));
        if due {
            st.dirty = false;
            st.saved_at = Some(Instant::now());
        }
        due.then(|| st.icons.clone())
    });
    if let Some(Some(icons)) = due {
        save(&icons);
    }
}

/// The badge of window `hwnd`, or else of another window of its application (Teams puts it on
/// its main window, the minimized one may be a conversation).
pub fn overlay(hwnd: isize) -> Option<Overlay> {
    with(|st| {
        if let Some(o) = st.overlays.get(&hwnd) {
            return Some(o.clone());
        }
        let pid = |h: isize| crate::sys::win::Win(h).pid();
        let me = pid(hwnd);
        (me != 0)
            .then(|| st.overlays.iter().find(|(h, _)| pid(**h) == me).map(|(_, o)| o.clone()))
            .flatten()
    })
    .flatten()
}

/// Explorer's own volume, network and power icons: Windows 11 shows them in its quick settings,
/// never in the notification area.
fn quick_settings(g: Option<GUID>) -> bool {
    // 7820AE73 / 74 / 75-23E3-4229-82C1-E41CB67D5B9C.
    g.is_some_and(|g| {
        (0x7820ae73..=0x7820ae75).contains(&g.data1)
            && GUID { data1: 0x7820ae73, ..g } == GUID::from_u128(0x7820ae73_23e3_4229_82c1_e41cb67d5b9c)
    })
}

/// The icons to show (not hidden), in registration order. An application that registers the
/// same icon from two of its windows (spacedesk) shows once: from its top-level window.
pub fn icons() -> Vec<TrayIcon> {
    let pid = |h: isize| crate::sys::win::Win(h).pid();
    let child = |h: isize| unsafe { GetAncestor(HWND(h as *mut c_void), GA_ROOT) != HWND(h as *mut c_void) };
    with(|st| {
        let mut out: Vec<TrayIcon> = Vec::new();
        for i in st
            .icons
            .iter()
            .filter(|i| !i.hidden && i.pixels.is_some() && !quick_settings(i.guid))
        {
            let twin = out
                .iter()
                .position(|o| o.uid == i.uid && o.tip == i.tip && pid(o.hwnd) == pid(i.hwnd));
            match twin {
                Some(t) if child(out[t].hwnd) && !child(i.hwnd) => out[t] = i.clone(),
                Some(_) => {}
                None => out.push(i.clone()),
            }
        }
        out
    })
    .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// Send a click on icon `key` to its application, as the taskbar does. (x, y): the icon's
/// position on the screen (where its menu or flyout should appear).
pub fn click(key: &str, button: Button, x: i32, y: i32) {
    let Some(icon) = with(|st| st.icons.iter().find(|i| i.key() == key).cloned()).flatten() else {
        return;
    };
    // Any program can register an icon for a window that is not its own, an administrator's too, which
    // only Wixen-Shell can reach: not with a message of Windows' own (WM_COMMAND...).
    if icon.callback < WM_USER {
        tracing::warn!(
            "systray: click on {key} not sent, its message {:#x} is not an application's",
            icon.callback
        );
        return;
    }
    let h = HWND(icon.hwnd as *mut c_void);
    unsafe {
        // The application may open a menu / window: let it come to the foreground.
        let _ =
            windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(crate::sys::win::Win(icon.hwnd).pid());
        const NIN_SELECT: u32 = WM_USER;
        let msgs: &[u32] = match button {
            Button::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
            Button::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
            Button::Middle => &[WM_MBUTTONDOWN, WM_MBUTTONUP],
        };
        for &m in msgs {
            // NIN_SELECT / WM_CONTEXTMENU only exist since version 3.
            if icon.version < 3 && (m == NIN_SELECT || m == WM_CONTEXTMENU) {
                continue;
            }
            let (wp, lp) = if icon.version >= 4 {
                let xy = ((y as u16 as u32) << 16) | (x as u16 as u32);
                (WPARAM(xy as usize), LPARAM((((icon.uid & 0xFFFF) << 16) | m) as isize))
            } else {
                (WPARAM(icon.uid as usize), LPARAM(m as isize))
            };
            let _ = PostMessageW(Some(h), icon.callback, wp, lp);
        }
    }
}

// ── Kept between two runs ────────────────────────────────────────────────────────────────────
// Input Director sends its icon only when it starts (NIM_ADD) and ignores TaskbarCreated: after a
// restart of Wixen-Shell it would be missing, or known only from its next NIM_MODIFY, which has no
// callback message (clicks would do nothing).

fn saved_path() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("tray-icons.json")
}

fn save(icons: &[TrayIcon]) {
    use crate::sys::win::Win;
    let v: Vec<serde_json::Value> = icons
        .iter()
        .map(|i| {
            serde_json::json!({
                "exe": Win(i.hwnd).exe_path(),
                "hwnd": i.hwnd,
                "uid": i.uid,
                "guid": i.guid.map(|g| format!("{:032x}", g.to_u128())),
                "callback": i.callback,
                "version": i.version,
                "tip": i.tip,
                "hidden": i.hidden,
                "pixels": i.pixels.as_deref().map(hex),
            })
        })
        .collect();
    if let Err(e) = crate::conf::write_atomic(&saved_path(), serde_json::Value::from(v).to_string()) {
        tracing::warn!("systray: cannot save the icons: {e}");
    }
}

/// The saved icons whose window still exists and still belongs to the same program (handles are
/// reused, after a reboot for instance).
fn load() -> Vec<TrayIcon> {
    use crate::sys::win::Win;
    let Ok(text) = std::fs::read_to_string(saved_path()) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Array(v)) = serde_json::from_str(&text) else {
        return Vec::new();
    };
    let icons: Vec<TrayIcon> = v
        .iter()
        .filter_map(|e| {
            let hwnd = e["hwnd"].as_i64()? as isize;
            let exe = Win(hwnd).exe_path();
            if exe.is_empty() || e["exe"].as_str()? != exe {
                return None;
            }
            Some(TrayIcon {
                hwnd,
                uid: e["uid"].as_u64()? as u32,
                guid: e["guid"]
                    .as_str()
                    .and_then(|g| u128::from_str_radix(g, 16).ok())
                    .map(GUID::from_u128),
                callback: e["callback"].as_u64()? as u32,
                version: e["version"].as_u64()? as u32,
                pixels: e["pixels"]
                    .as_str()
                    .and_then(unhex)
                    .filter(|p| p.len() == (ICON * ICON * 4) as usize),
                tip: e["tip"].as_str()?.to_string(),
                hidden: e["hidden"].as_bool()?,
                stamp: 0,
            })
        })
        .collect();
    tracing::debug!("systray: {} icon(s) restored", icons.len());
    icons
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

// ── Messages ─────────────────────────────────────────────────────────────────────────────────

/// `SHELLTRAYDATA` as Shell_NotifyIcon sends it (WM_COPYDATA, dwData = 1): signature, message,
/// then a NOTIFYICONDATA with 32-bit handles, whatever the bitness.
fn parse_notify(data: &[u8]) -> Option<(u32, Notify)> {
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let wstr_at = |o: usize, n: usize| -> String {
        let end = (o + n * 2).min(data.len());
        if o >= end {
            return String::new();
        }
        let v: Vec<u16> = data[o..end]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|c| *c != 0)
            .collect();
        String::from_utf16_lossy(&v)
    };
    if u32_at(0)? != 0x3475_3423 {
        return None;
    }
    let msg = u32_at(4)?;
    const N: usize = 8;
    let flags = u32_at(N + 12)?;
    let guid = data
        .get(N + 936..N + 952)
        .filter(|_| flags & 0x20 != 0)
        .map(|b| GUID::from_u128(u128::from_be_bytes(guid_be(b))));
    Some((
        msg,
        Notify {
            hwnd: u32_at(N + 4)? as isize,
            uid: u32_at(N + 8)?,
            flags,
            callback: u32_at(N + 16).unwrap_or(0),
            hicon: u32_at(N + 20).unwrap_or(0) as isize,
            tip: wstr_at(N + 24, 128),
            state: u32_at(N + 280).unwrap_or(0),
            state_mask: u32_at(N + 284).unwrap_or(0),
            version: u32_at(N + 800).unwrap_or(0),
            guid,
        },
    ))
}

/// GUID bytes (little-endian fields in memory) → big-endian u128 for `GUID::from_u128`.
fn guid_be(b: &[u8]) -> [u8; 16] {
    let mut o = [0u8; 16];
    o[0..4].copy_from_slice(&[b[3], b[2], b[1], b[0]]);
    o[4..6].copy_from_slice(&[b[5], b[4]]);
    o[6..8].copy_from_slice(&[b[7], b[6]]);
    o[8..16].copy_from_slice(&b[8..16]);
    o
}

struct Notify {
    hwnd: isize,
    uid: u32,
    flags: u32,
    callback: u32,
    hicon: isize,
    tip: String,
    state: u32,
    state_mask: u32,
    version: u32,
    guid: Option<GUID>,
}

const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 1;
const NIF_ICON: u32 = 2;
const NIF_TIP: u32 = 4;
const NIF_STATE: u32 = 8;
const NIS_HIDDEN: u32 = 1;

fn apply(st: &mut State, msg: u32, n: Notify) {
    let same = |i: &TrayIcon| match (n.guid, i.guid) {
        (Some(a), Some(b)) => a == b,
        _ => i.hwnd == n.hwnd && i.uid == n.uid,
    };
    let pos = st.icons.iter().position(same);
    match msg {
        NIM_DELETE => {
            if let Some(p) = pos {
                tracing::debug!("systray: removed {} '{}'", st.icons[p].key(), st.icons[p].tip);
                st.icons.remove(p);
                st.dirty = true;
            }
            return;
        }
        NIM_ADD | NIM_MODIFY | NIM_SETVERSION => {}
        _ => return,
    }
    let idx = match pos {
        Some(p) => p,
        None if msg == NIM_ADD || msg == NIM_MODIFY => {
            st.icons.push(TrayIcon {
                hwnd: n.hwnd,
                uid: n.uid,
                guid: n.guid,
                callback: 0,
                version: 0,
                pixels: None,
                tip: String::new(),
                hidden: false,
                stamp: 0,
            });
            st.icons.len() - 1
        }
        None => return,
    };
    if msg == NIM_ADD || pos.is_none() {
        tracing::debug!(
            "systray: added {:x}:{} (msg {msg}, flags {:#x}) '{}'",
            n.hwnd,
            n.uid,
            n.flags,
            n.tip
        );
    }
    // Only what a restart needs marks the cache: a new picture or tip alone (animated icons,
    // meters) would rewrite the file every 10 s.
    let key = |i: &TrayIcon| (i.hwnd, i.uid, i.callback, i.version, i.hidden, i.pixels.is_some());
    let before = key(&st.icons[idx]);
    update(st, idx, msg, n);
    st.dirty |= pos.is_none() || key(&st.icons[idx]) != before;
}

fn update(st: &mut State, idx: usize, msg: u32, n: Notify) {
    let icon = &mut st.icons[idx];
    if n.guid.is_some() {
        // The window may change (app restarted): the GUID is the identity.
        icon.hwnd = n.hwnd;
        icon.uid = n.uid;
    }
    if msg == NIM_SETVERSION {
        icon.version = n.version;
        return;
    }
    if n.flags & NIF_MESSAGE != 0 {
        icon.callback = n.callback;
    }
    if n.flags & NIF_TIP != 0 {
        icon.tip = n.tip;
    }
    if n.flags & NIF_STATE != 0 && n.state_mask & NIS_HIDDEN != 0 {
        icon.hidden = n.state & NIS_HIDDEN != 0;
    }
    if n.flags & NIF_ICON != 0 && n.hicon != 0 {
        if let Some(px) = unsafe { icon_pixels(HICON(n.hicon as *mut c_void), ICON) } {
            icon.pixels = Some(px);
            st.stamp += 1;
            icon.stamp = st.stamp;
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA {
        let cds = &*(lp.0 as *const COPYDATASTRUCT);
        if cds.dwData == 1 && !cds.lpData.is_null() {
            let data = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
            if let Some((m, n)) = parse_notify(data) {
                with(|st| apply(st, m, n));
                crate::ui::bar::refresh_soon();
            }
            if crate::sys::taskbar::is_sliding() {
                // Explorer would only answer later, and the windows glide meanwhile.
                let (mut data, wp) = (data.to_vec(), wp.0);
                std::thread::spawn(move || {
                    if let Some(real) = real_taskbar() {
                        send_data(real, WPARAM(wp), 1, &mut data);
                    }
                });
                return LRESULT(1);
            }
        }
        return forward(msg, wp, lp);
    }
    if msg == taskbar_created() {
        // Explorer restarted: get back in front, and have the icons sent again (once).
        keep_in_front();
        let recent = with(|st| st.broadcast_at.is_some_and(|t| t.elapsed() < Duration::from_secs(5))).unwrap_or(true);
        if !recent {
            // The icons are kept: an application that already answered Explorer's broadcast
            // (straight to Explorer's new taskbar, then on top) may ignore ours, and would be lost.
            // Icons of applications that died are dropped by `keep_in_front`.
            tracing::info!("systray: TaskbarCreated, asking the applications for their icons again");
            broadcast();
        }
        return LRESULT(0);
    }
    // Everything else meant for the taskbar (Start menu, shell components...) goes to Explorer.
    if msg >= WM_USER {
        return forward(msg, wp, lp);
    }
    DefWindowProcW(h, msg, wp, lp)
}

fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(real) = real_taskbar() else { return LRESULT(0) };
    if msg == WM_COPYDATA {
        let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
        if cds.dwData == 0 {
            if let Some(r) = unsafe { forward_appbar(real, wp, cds) } {
                return r;
            }
        }
    }
    let mut res = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(real, msg, wp, lp, SMTO_ABORTIFHUNG | SMTO_NORMAL, 3000, Some(&mut res));
    }
    LRESULT(res as isize)
}

/// Send `data` to Explorer's taskbar `real` (WM_COPYDATA, dwData = `kind`): its answer.
fn send_data(real: HWND, wp: WPARAM, kind: usize, data: &mut [u8]) -> LRESULT {
    let cds = COPYDATASTRUCT {
        dwData: kind,
        cbData: data.len() as u32,
        lpData: data.as_mut_ptr() as *mut c_void,
    };
    let mut res = 0usize;
    // SAFETY: `cds` and `data` outlive the call, which waits.
    unsafe {
        let _ = SendMessageTimeoutW(
            real,
            WM_COPYDATA,
            wp,
            LPARAM(&cds as *const _ as isize),
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            3000,
            Some(&mut res),
        );
    }
    LRESULT(res as isize)
}

/// Turn the taskbar's auto-hide on or off, for a thread that can wait: Explorer answers once it has
/// slid out or in. The message SHAppBarMessage(ABM_SETSTATE) sends, straight to Explorer: through
/// our window, the main thread would wait.
pub fn set_autohide(on: bool) {
    let Some(real) = real_taskbar() else { return };
    let mut data = [0u8; APPBAR_SHARED + 16];
    let mut put = |at: usize, v: u32| data[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(0, APPBAR_DATA as u32);
    put(4, real.0 as usize as u32);
    // (lParam, the last field of APPBARDATA.)
    put(APPBAR_DATA - 8, on as u32);
    put(APPBAR_MESSAGE, windows::Win32::UI::Shell::ABM_SETSTATE);
    put(APPBAR_SHARED + 8, unsafe { GetCurrentProcessId() });
    send_data(real, WPARAM(real.0 as usize), 0, &mut data);
}

/// Size of the APPBARDATA (32/64-bit neutral form) SHAppBarMessage shares with the taskbar.
const APPBAR_DATA: usize = 40;
/// Offset of the shared-memory handle in the appbar message.
const APPBAR_SHARED: usize = 48;
/// Offset of the ABM_* message in the appbar message.
const APPBAR_MESSAGE: usize = 40;

/// SHAppBarMessage (WM_COPYDATA, dwData = 0) puts the APPBARDATA in shared memory made for the
/// process owning the `Shell_TrayWnd` window it found: ours, so Explorer could not read it.
/// Copy it into a block for Explorer, forward, and copy Explorer's answer (QUERYPOS / SETPOS /
/// GETTASKBARPOS rectangles) back. None: nothing shared, forward as is.
unsafe fn forward_appbar(real: HWND, wp: WPARAM, cds: &COPYDATASTRUCT) -> Option<LRESULT> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::UI::Shell::{SHAllocShared, SHFreeShared, SHLockShared, SHUnlockShared};
    if cds.lpData.is_null() || (cds.cbData as usize) < APPBAR_SHARED + 8 {
        return None;
    }
    let payload = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
    let shared = u64::from_le_bytes(payload[APPBAR_SHARED..APPBAR_SHARED + 8].try_into().ok()?);
    // Any process can send this: only the messages that share a block (ABM_QUERYPOS, ABM_SETPOS,
    // ABM_GETTASKBARPOS) are handled here, the rest go to Explorer as they are.
    let message = u32::from_le_bytes(payload[APPBAR_MESSAGE..APPBAR_MESSAGE + 4].try_into().ok()?);
    if shared == 0 || ![2, 3, 5].contains(&message) {
        return None;
    }
    let me = GetCurrentProcessId();
    let mut explorer = 0u32;
    GetWindowThreadProcessId(real, Some(&mut explorer));
    let ours = HANDLE(shared as usize as *mut c_void);
    // Read the caller's block (a handle in our process).
    let p = SHLockShared(ours, me);
    if p.is_null() {
        return None;
    }
    let mut data = [0u8; APPBAR_DATA];
    std::ptr::copy_nonoverlapping(p as *const u8, data.as_mut_ptr(), APPBAR_DATA);
    let _ = SHUnlockShared(p);
    // Same data in a block for Explorer.
    let theirs = SHAllocShared(Some(data.as_ptr() as *const c_void), APPBAR_DATA as u32, explorer);
    if theirs.is_invalid() {
        return None;
    }
    let mut copy = payload.to_vec();
    copy[APPBAR_SHARED..APPBAR_SHARED + 8].copy_from_slice(&(theirs.0 as usize as u64).to_le_bytes());
    let res = send_data(real, wp, 0, &mut copy);
    // Explorer's answer back into the caller's block.
    let q = SHLockShared(theirs, explorer);
    if !q.is_null() {
        std::ptr::copy_nonoverlapping(q as *const u8, data.as_mut_ptr(), APPBAR_DATA);
        let _ = SHUnlockShared(q);
        let p = SHLockShared(ours, me);
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(data.as_ptr(), p as *mut u8, APPBAR_DATA);
            let _ = SHUnlockShared(p);
        }
    }
    let _ = SHFreeShared(theirs, explorer);
    Some(res)
}

// ── Taskband (ITaskbarList) ──────────────────────────────────────────────────────────────────

unsafe fn make_band(hinst: windows::Win32::Foundation::HINSTANCE) -> Option<HWND> {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(band_proc),
        hInstance: hinst,
        lpszClassName: w!("WixenTaskband"),
        ..Default::default()
    };
    RegisterClassExW(&wc);
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        w!("WixenTaskband"),
        w!(""),
        WS_POPUP,
        0,
        0,
        0,
        0,
        None,
        None,
        Some(hinst),
        None,
    )
    .ok()?;
    for m in WM_USER..WM_USER + 0x100 {
        let _ = ChangeWindowMessageFilterEx(h, m, MSGFLT_ALLOW, None);
    }
    let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
    Some(h)
}

/// Explorer's taskband window (where ITaskbarList calls really go).
fn real_band() -> Option<HWND> {
    let real = real_taskbar()?;
    let p = unsafe { GetPropW(real, w!("TaskbandHWND")) };
    (!p.is_invalid()).then_some(HWND(p.0))
}

/// ITaskbarList3::SetOverlayIcon: (window, HICON or 0 to remove).
const TB_OVERLAY_ICON: u32 = WM_USER + 79;
/// Its description: (window, global atom of the text).
const TB_OVERLAY_DESC: u32 = WM_USER + 85;

unsafe extern "system" fn band_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg >= WM_USER || msg == WM_COPYDATA {
        tracing::trace!("taskband: msg=0x{msg:x} wp=0x{:x} lp=0x{:x}", wp.0, lp.0);
        let win = wp.0 as isize;
        match msg {
            TB_OVERLAY_ICON => {
                // The icon belongs to the application, which may destroy it: copy it now.
                let px = (lp.0 != 0)
                    .then(|| icon_pixels(HICON(lp.0 as *mut c_void), BADGE))
                    .flatten();
                with(|st| match px {
                    Some(pixels) => {
                        st.stamp += 1;
                        let desc = st.overlays.get(&win).map(|o| o.desc.clone()).unwrap_or_default();
                        st.overlays.insert(
                            win,
                            Overlay {
                                pixels,
                                stamp: st.stamp,
                                desc,
                            },
                        );
                    }
                    None => {
                        st.overlays.remove(&win);
                    }
                });
                tracing::debug!(
                    "taskband: badge {} on {win:x}",
                    if lp.0 != 0 { "set" } else { "removed" }
                );
                crate::ui::bar::refresh_soon();
            }
            TB_OVERLAY_DESC => {
                let mut buf = [0u16; 256];
                let n = windows::Win32::System::DataExchange::GlobalGetAtomNameW(lp.0 as u16, &mut buf) as usize;
                let desc = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
                tracing::debug!("taskband: badge on {win:x}: {desc:?}");
                with(|st| {
                    if let Some(o) = st.overlays.get_mut(&win) {
                        o.desc = desc;
                    }
                });
            }
            _ => {}
        }
        // Explorer's taskbar keeps getting everything (if Wixen-Shell goes, nothing is lost).
        if let Some(real) = real_band() {
            let mut res = 0usize;
            if InSendMessage().as_bool() {
                let _ = SendMessageTimeoutW(real, msg, wp, lp, SMTO_ABORTIFHUNG | SMTO_NORMAL, 3000, Some(&mut res));
            } else {
                // Posted: nobody waits for the answer, nor do we (busy, Explorer takes half a frame).
                let _ = PostMessageW(Some(real), msg, wp, lp);
            }
            return LRESULT(res as isize);
        }
        return LRESULT(0);
    }
    DefWindowProcW(h, msg, wp, lp)
}

// ── Icon pixels ──────────────────────────────────────────────────────────────────────────────

/// Width, height and pixels (top-down BGRA) of a bitmap.
pub(crate) unsafe fn read_bitmap(
    dc: windows::Win32::Graphics::Gdi::HDC,
    hbm: HBITMAP,
) -> Option<(usize, usize, Vec<u8>)> {
    let mut bm = BITMAP::default();
    if GetObjectW(
        hbm.into(),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut _ as *mut c_void),
    ) == 0
    {
        return None;
    }
    let (w, h) = (bm.bmWidth.max(1) as usize, bm.bmHeight.unsigned_abs().max(1) as usize);
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; w * h * 4];
    (GetDIBits(
        dc,
        hbm,
        0,
        h as u32,
        Some(px.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    ) != 0)
        .then_some((w, h, px))
}

/// An icon as premultiplied BGRA `size` × `size` (alpha from the icon, else from its mask).
pub(crate) unsafe fn icon_pixels(icon: HICON, size: u32) -> Option<Vec<u8>> {
    let mut ii = ICONINFO::default();
    GetIconInfo(icon, &mut ii).ok()?;
    let screen = GetDC(None);
    let dc = CreateCompatibleDC(Some(screen));
    let color = if ii.hbmColor.is_invalid() {
        None
    } else {
        read_bitmap(dc, ii.hbmColor)
    };
    let mask = read_bitmap(dc, ii.hbmMask);
    let _ = DeleteDC(dc);
    ReleaseDC(None, screen);
    if !ii.hbmColor.is_invalid() {
        let _ = DeleteObject(ii.hbmColor.into());
    }
    let _ = DeleteObject(ii.hbmMask.into());
    let (w, h, mut px) = color?;
    if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        // No alpha channel: transparent where the mask is set.
        match &mask {
            Some((mw, _, m)) => {
                for y in 0..h {
                    for x in 0..w {
                        let transparent = m.get((y * mw + x) * 4).is_some_and(|v| *v != 0);
                        px[(y * w + x) * 4 + 3] = if transparent { 0 } else { 255 };
                    }
                }
            }
            None => px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255),
        }
    }
    // Straight alpha → premultiplied.
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    Some(crate::ui::launcher::downscale(&px, w, h, size as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shell_tray_data() {
        let mut d = vec![0u8; 8 + 964];
        d[0..4].copy_from_slice(&0x3475_3423u32.to_le_bytes());
        d[4..8].copy_from_slice(&NIM_ADD.to_le_bytes());
        let n = 8;
        d[n + 4..n + 8].copy_from_slice(&0x1234u32.to_le_bytes());
        d[n + 8..n + 12].copy_from_slice(&7u32.to_le_bytes());
        d[n + 12..n + 16].copy_from_slice(&(NIF_MESSAGE | NIF_TIP).to_le_bytes());
        d[n + 16..n + 20].copy_from_slice(&0x8001u32.to_le_bytes());
        for (i, c) in "Bonjour".encode_utf16().enumerate() {
            d[n + 24 + i * 2..n + 26 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        let (m, p) = parse_notify(&d).unwrap();
        assert_eq!(m, NIM_ADD);
        assert_eq!((p.hwnd, p.uid, p.callback), (0x1234, 7, 0x8001));
        assert_eq!(p.tip, "Bonjour");
        assert!(p.guid.is_none());
        let mut st = State {
            hwnd: HWND::default(),
            band: None,
            icons: Vec::new(),
            stamp: 0,
            broadcast_at: None,
            dirty: false,
            saved_at: None,
            overlays: HashMap::new(),
        };
        apply(&mut st, m, p);
        assert_eq!(st.icons.len(), 1);
        assert_eq!(st.icons[0].tip, "Bonjour");
        assert!(st.dirty);
        // A new tip alone (a meter) does not rewrite the cache.
        st.dirty = false;
        let (_, mut p) = parse_notify(&d).unwrap();
        p.tip = "Au revoir".into();
        apply(&mut st, NIM_MODIFY, p);
        assert_eq!((st.icons[0].tip.as_str(), st.dirty), ("Au revoir", false));
        let (m, p) = parse_notify(&{
            let mut x = d.clone();
            x[4..8].copy_from_slice(&NIM_DELETE.to_le_bytes());
            x
        })
        .unwrap();
        apply(&mut st, m, p);
        assert!(st.icons.is_empty());
    }

    #[test]
    fn a_click_sends_no_message_of_windows_own() {
        // (Window 0: the messages go to this thread.)
        let sent = |callback| {
            let icon = TrayIcon {
                hwnd: 0,
                uid: 0xFFF1,
                guid: None,
                callback,
                version: 0,
                pixels: None,
                tip: String::new(),
                hidden: false,
                stamp: 0,
            };
            let key = icon.key();
            ST.with(|s| {
                *s.borrow_mut() = Some(State {
                    hwnd: HWND::default(),
                    band: None,
                    icons: vec![icon],
                    stamp: 0,
                    broadcast_at: None,
                    dirty: false,
                    saved_at: None,
                    overlays: HashMap::new(),
                })
            });
            click(&key, Button::Left, 0, 0);
            let mut msg = MSG::default();
            // SAFETY: reads this thread's own messages.
            std::iter::from_fn(|| {
                unsafe { PeekMessageW(&mut msg, None, callback, callback, PM_REMOVE) }
                    .as_bool()
                    .then_some(())
            })
            .count()
        };
        assert_eq!(sent(WM_USER + 1), 2);
        assert_eq!(sent(WM_COMMAND), 0);
    }

    #[test]
    fn quick_settings_icons() {
        let g = |u| Some(GUID::from_u128(u));
        assert!(quick_settings(g(0x7820ae73_23e3_4229_82c1_e41cb67d5b9c)));
        assert!(quick_settings(g(0x7820ae75_23e3_4229_82c1_e41cb67d5b9c)));
        assert!(!quick_settings(g(0x7820ae76_23e3_4229_82c1_e41cb67d5b9c)));
        assert!(!quick_settings(g(0x7820ae73_23e3_4229_82c1_e41cb67d5b9d)));
        assert!(!quick_settings(None));
    }

    #[test]
    fn hex_round_trip() {
        let b = [0u8, 7, 0xab, 0xff];
        assert_eq!(unhex(&hex(&b)).as_deref(), Some(&b[..]));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
    }
}
