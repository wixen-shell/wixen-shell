//! The launcher: a keyboard-first search box over applications, open windows, Wixen-Shell commands,
//! system actions, a calculator and the web (`bind = SUPER, SPACE, launcher`).
//!
//! One popup window, created on first use and then shown / hidden, drawn with Direct2D over a
//! translucent acrylic backdrop. Everything runs on the main thread; what the user picks is
//! queued ([`drain`]) and carried out by the app (workspaces, focus, launching unelevated...).

mod apps;
pub mod items;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::Once;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;
use wixen_core::config::{BarConfig, LauncherConfig};
use wixen_core::geom::Rect;
use wixen_core::launcher::History;

pub use apps::refresh as refresh_apps;
/// Icons of shell items (also for the bar's minimized windows).
pub(crate) use apps::{downscale, icon};
use items::{Do, IconSrc, Item, WinInfo};

/// What the app needs to open the launcher.
pub struct OpenCtx {
    /// Text typed in advance (`launcher, =` opens the calculator).
    pub initial: String,
    pub windows: Vec<WinInfo>,
    /// Work area and DPI of the focused monitor.
    pub work: Rect,
    pub dpi: u32,
    pub bar: BarConfig,
    pub cfg: LauncherConfig,
    /// Workspaces of the focused monitor (Tab cycles through them).
    pub workspaces: usize,
}

/// Where to launch: the N-th workspace of the focused monitor, or a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsChoice {
    Index(i32),
    New,
}

/// An entry the user chose.
#[derive(Debug)]
pub struct Launch {
    pub act: Do,
    /// Ctrl+Enter: as administrator.
    pub admin: bool,
    pub ws: Option<WsChoice>,
    /// Alt+Enter: show the file in Explorer instead.
    pub reveal: bool,
}

const CLASS: PCWSTR = w!("WixenLauncher");
const WM_LAUNCHER_HIDE: u32 = WM_APP + 70;
const TIMER_CARET: usize = 1;
const TIMER_ANIM: usize = 2;
const ANIM_MS: f32 = 150.0;

// Layout, in DIPs (scaled by the monitor DPI).
const WIDTH: f32 = 680.0;
const PAD: f32 = 12.0;
const INPUT_H: f32 = 58.0;
const ROW_H: f32 = 52.0;
const LIST_PAD: f32 = 6.0;
const FOOTER_H: f32 = 32.0;
const ICON: f32 = 32.0;

struct Gfx {
    scale: f32,
    font: String,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    input: IDWriteTextFormat,
    title: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    small: IDWriteTextFormat,
    chip: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    glyph_big: IDWriteTextFormat,
}

struct State {
    hwnd: HWND,
    shown: bool,
    ctx: OpenCtx,
    text: Vec<char>,
    caret: usize,
    all_selected: bool,
    items: Vec<Item>,
    sel: usize,
    top: usize,
    hover: Option<usize>,
    ws: Option<WsChoice>,
    /// Key of the destructive entry waiting for a second Enter.
    confirm: Option<String>,
    history: History,
    prev_fg: HWND,
    target: Option<ID2D1HwndRenderTarget>,
    bitmaps: HashMap<String, Option<ID2D1Bitmap>>,
    gfx: Option<Gfx>,
    opened: Instant,
    caret_on: bool,
    /// Final position (the window slides in from slightly below).
    pos: (i32, i32),
    size: (i32, i32),
    last_mouse: (i32, i32),
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    static OUT: RefCell<VecDeque<Launch>> = const { RefCell::new(VecDeque::new()) };
}

/// Run `f` on the state unless it is already borrowed (re-entrant window messages).
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Entries chosen since the last call.
pub fn drain() -> Vec<Launch> {
    OUT.with(|o| o.borrow_mut().drain(..).collect())
}

pub fn is_open() -> bool {
    with(|s| s.shown).unwrap_or(false)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn history_path() -> std::path::PathBuf {
    crate::conf::default_path().with_file_name("launcher-history.tsv")
}

fn color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a,
    }
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xFF) as f32, ((b >> s) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

unsafe fn dwm_set<T>(h: HWND, attr: i32, v: &T) {
    let _ = DwmSetWindowAttribute(
        h,
        DWMWINDOWATTRIBUTE(attr),
        v as *const T as *const c_void,
        std::mem::size_of::<T>() as u32,
    );
}

/// Acrylic backdrop, rounded corners, dark title colours, a subtle border (also used by the
/// bar's panels).
pub(crate) unsafe fn style_window(h: HWND, bar: &BarConfig, blur: bool) {
    const DWMWA_USE_IMMERSIVE_DARK_MODE: i32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: i32 = 33;
    const DWMWA_BORDER_COLOR: i32 = 34;
    const DWMWA_SYSTEMBACKDROP_TYPE: i32 = 38;
    let lum =
        |c: u32| 0.2126 * ((c >> 16) & 0xFF) as f32 + 0.7152 * ((c >> 8) & 0xFF) as f32 + 0.0722 * (c & 0xFF) as f32;
    let dark: u32 = (lum(bar.background) < 128.0) as u32;
    dwm_set(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark);
    dwm_set(h, DWMWA_WINDOW_CORNER_PREFERENCE, &2u32);
    let border = mix(bar.background, bar.text, 0.18);
    let cref = ((border & 0xFF) << 16) | (border & 0xFF00) | ((border >> 16) & 0xFF);
    dwm_set(h, DWMWA_BORDER_COLOR, &COLORREF(cref));
    // 3 = transient window (acrylic), 1 = none.
    dwm_set(h, DWMWA_SYSTEMBACKDROP_TYPE, &(if blur { 3u32 } else { 1u32 }));
    let m = if blur {
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    } else {
        MARGINS::default()
    };
    let _ = DwmExtendFrameIntoClientArea(h, &m);
}

fn create_window() -> Option<HWND> {
    register_class();
    unsafe {
        // Icons come from shell items (COM) on this thread.
        let _ =
            windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("Wixen-Shell launcher"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            GetModuleHandleW(None).ok().map(|h| h.into()),
            None,
        )
        .ok()
    }
}

/// Show the launcher (or hide it if it is open: the same bind toggles it).
pub fn open(ctx: OpenCtx) {
    if is_open() {
        hide(true);
        return;
    }
    let exists = with(|_| ()).is_some();
    if !exists {
        let Some(h) = create_window() else {
            tracing::warn!("launcher: cannot create the window");
            return;
        };
        let history = History::parse(&std::fs::read_to_string(history_path()).unwrap_or_default());
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                shown: false,
                ctx: OpenCtx {
                    initial: String::new(),
                    windows: Vec::new(),
                    work: ctx.work,
                    dpi: ctx.dpi,
                    bar: ctx.bar.clone(),
                    cfg: ctx.cfg.clone(),
                    workspaces: 0,
                },
                text: Vec::new(),
                caret: 0,
                all_selected: false,
                items: Vec::new(),
                sel: 0,
                top: 0,
                hover: None,
                ws: None,
                confirm: None,
                history,
                prev_fg: HWND::default(),
                target: None,
                bitmaps: HashMap::new(),
                gfx: None,
                opened: Instant::now(),
                caret_on: true,
                pos: (0, 0),
                size: (0, 0),
                last_mouse: (i32::MIN, i32::MIN),
            })
        });
    }
    apps::refresh(Duration::from_secs(120));
    let prev = unsafe { GetForegroundWindow() };
    let restyle = with(|st| {
        let restyle = st.ctx.bar != ctx.bar || st.ctx.cfg.blur != ctx.cfg.blur || !exists;
        if st.ctx.bar.font != ctx.bar.font || st.ctx.dpi != ctx.dpi {
            st.gfx = None;
            st.target = None;
            st.bitmaps.clear();
        }
        st.text = ctx.initial.chars().collect();
        st.caret = st.text.len();
        st.all_selected = false;
        st.ws = None;
        st.confirm = None;
        st.hover = None;
        st.prev_fg = prev;
        st.ctx = ctx;
        st.shown = true;
        st.opened = Instant::now();
        st.caret_on = true;
        st.last_mouse = (i32::MIN, i32::MIN);
        refresh(st);
        restyle
    });
    let Some(restyle) = restyle else { return };
    let Some((h, (x, y), (cw, ch), bar, blur)) = with(|st| {
        let (w, hgt) = window_size(st);
        let work = st.ctx.work;
        let x = work.x + (work.w - w) / 2;
        let y = work.y + (work.h as f32 * 0.18) as i32;
        st.pos = (x, y);
        st.size = (w, hgt);
        (st.hwnd, (x, y), (w, hgt), st.ctx.bar.clone(), st.ctx.cfg.blur)
    }) else {
        return;
    };
    unsafe {
        if restyle {
            style_window(h, &bar, blur);
        }
        let dy = (10.0 * scale_of(h)) as i32;
        let _ = SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            x,
            y + dy,
            cw,
            ch,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
        crate::win::focus_window(crate::win::Win::from_hwnd(h));
        let _ = SetTimer(Some(h), TIMER_CARET, 530, None);
        let _ = SetTimer(Some(h), TIMER_ANIM, 10, None);
        let _ = InvalidateRect(Some(h), None, false);
    }
}

fn scale_of(h: HWND) -> f32 {
    let _ = h;
    with(|st| st.ctx.dpi as f32 / 96.0).unwrap_or(1.0)
}

/// Hide; `restore`: give the focus back to the window that had it.
pub fn hide(restore: bool) {
    let Some((h, prev)) = with(|st| {
        if !st.shown {
            return None;
        }
        st.shown = false;
        st.hover = None;
        Some((st.hwnd, st.prev_fg))
    })
    .flatten() else {
        return;
    };
    unsafe {
        let _ = KillTimer(Some(h), TIMER_CARET);
        let _ = KillTimer(Some(h), TIMER_ANIM);
        let _ = ShowWindow(h, SW_HIDE);
        if restore && !prev.is_invalid() && IsWindow(Some(prev)).as_bool() {
            crate::win::focus_window(crate::win::Win::from_hwnd(prev));
        }
    }
}

fn visible_rows(st: &State) -> usize {
    st.items.len().min(st.ctx.cfg.max_results)
}

fn window_size(st: &State) -> (i32, i32) {
    let s = st.ctx.dpi as f32 / 96.0;
    let rows = visible_rows(st);
    let list = if rows > 0 {
        1.0 + LIST_PAD * 2.0 + rows as f32 * ROW_H
    } else {
        0.0
    };
    (
        (WIDTH * s).round() as i32,
        ((INPUT_H + list + FOOTER_H) * s).round() as i32,
    )
}

/// Search again after the text changed.
fn refresh(st: &mut State) {
    let text: String = st.text.iter().collect();
    let ctx = items::Ctx {
        windows: &st.ctx.windows,
        entries: &st.ctx.cfg.entries,
        history: &st.history,
        now: now_secs(),
    };
    st.items = items::search(&text, &ctx);
    st.sel = 0;
    st.top = 0;
    st.confirm = None;
}

/// Resize to the number of rows and repaint.
fn relayout() {
    let Some((h, size, changed)) = with(|st| {
        let size = window_size(st);
        let changed = size != st.size;
        st.size = size;
        (st.hwnd, size, changed)
    }) else {
        return;
    };
    unsafe {
        if changed {
            let _ = SetWindowPos(
                h,
                None,
                0,
                0,
                size.0,
                size.1,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let _ = InvalidateRect(Some(h), None, false);
    }
}

fn ensure_visible(st: &mut State) {
    let rows = visible_rows(st).max(1);
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + rows {
        st.top = st.sel + 1 - rows;
    }
}

fn move_sel(delta: i32) {
    with(|st| {
        let n = st.items.len() as i32;
        if n == 0 {
            return;
        }
        let cur = st.sel as i32;
        let next = if delta.abs() == 1 {
            (cur + delta).rem_euclid(n)
        } else {
            (cur + delta).clamp(0, n - 1)
        };
        st.sel = next as usize;
        st.confirm = None;
        ensure_visible(st);
    });
    relayout();
}

fn edit(f: impl FnOnce(&mut State)) {
    with(|st| {
        f(st);
        st.caret = st.caret.min(st.text.len());
        st.caret_on = true;
        refresh(st);
    });
    relayout();
}

fn insert(st: &mut State, s: &str) {
    if st.all_selected {
        st.text.clear();
        st.caret = 0;
        st.all_selected = false;
    }
    for c in s.chars().filter(|c| !c.is_control()) {
        st.text.insert(st.caret, c);
        st.caret += 1;
    }
}

fn word_left(text: &[char], mut i: usize) -> usize {
    while i > 0 && text[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !text[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

fn word_right(text: &[char], mut i: usize) -> usize {
    while i < text.len() && !text[i].is_whitespace() {
        i += 1;
    }
    while i < text.len() && text[i].is_whitespace() {
        i += 1;
    }
    i
}

fn cycle_ws(back: bool) {
    with(|st| {
        let n = st.ctx.workspaces.max(1) as i32;
        // None → 1 … n → New → None
        let order: Vec<Option<WsChoice>> = std::iter::once(None)
            .chain((1..=n).map(|i| Some(WsChoice::Index(i))))
            .chain(std::iter::once(Some(WsChoice::New)))
            .collect();
        let pos = order.iter().position(|x| *x == st.ws).unwrap_or(0) as i32;
        let len = order.len() as i32;
        st.ws = order[(pos + if back { -1 } else { 1 }).rem_euclid(len) as usize];
    });
    relayout();
}

unsafe fn set_clipboard(h: HWND, text: &str) {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let w = wide(text);
    if OpenClipboard(Some(h)).is_err() {
        return;
    }
    let _ = EmptyClipboard();
    if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
        let p = GlobalLock(g);
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p as *mut u16, w.len());
            let _ = GlobalUnlock(g);
            let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(g.0)));
        }
    }
    let _ = CloseClipboard();
}

unsafe fn get_clipboard(h: HWND) -> Option<String> {
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    OpenClipboard(Some(h)).ok()?;
    let out = GetClipboardData(CF_UNICODETEXT).ok().and_then(|d| {
        let g = HGLOBAL(d.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        let mut n = 0;
        while *p.add(n) != 0 && n < 1 << 20 {
            n += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
        let _ = GlobalUnlock(g);
        Some(s)
    });
    let _ = CloseClipboard();
    out
}

/// What Ctrl+C copies for an entry.
fn copy_text(it: &Item) -> String {
    match &it.act {
        Do::Copy(s) | Do::Open(s) | Do::Shell(s) => s.clone(),
        Do::App { target: Some(t), .. } => t.clone(),
        _ => it.title.clone(),
    }
}

fn key_down(vk: u16) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

/// Carry out the selected entry.
fn execute(ctrl: bool, shift: bool, alt: bool) {
    enum Next {
        Nothing,
        Redraw,
        Complete(String),
        Copy(HWND, String),
        Launch(Launch),
    }
    let next = with(|st| {
        let Some(it) = st.items.get(st.sel).cloned() else {
            return Next::Nothing;
        };
        if let Do::Complete(t) = &it.act {
            return Next::Complete(t.clone());
        }
        if it.confirm && st.confirm.as_deref() != Some(it.key.as_str()) {
            st.confirm = Some(it.key.clone());
            return Next::Redraw;
        }
        if !it.key.is_empty() {
            st.history.record(&it.key, now_secs());
            let _ = std::fs::write(history_path(), st.history.serialize());
        }
        if let Do::Copy(s) = &it.act {
            return Next::Copy(st.hwnd, s.clone());
        }
        let ws = if shift { Some(WsChoice::New) } else { st.ws };
        Next::Launch(Launch {
            act: it.act,
            admin: ctrl,
            ws,
            reveal: alt,
        })
    });
    match next {
        None | Some(Next::Nothing) => {}
        Some(Next::Redraw) => relayout(),
        Some(Next::Complete(t)) => edit(|st| {
            st.text = t.chars().collect();
            st.caret = st.text.len();
            st.all_selected = false;
        }),
        Some(Next::Copy(h, s)) => {
            unsafe { set_clipboard(h, &s) };
            hide(true);
        }
        Some(Next::Launch(l)) => {
            // Wixen-Shell actions (killactive, togglefloating...) act on the window that had the focus.
            let restore = matches!(l.act, Do::Action(_));
            // A window to switch to is activated first and the launcher hidden after (by the
            // app): hiding the active launcher would make Windows activate the previous window,
            // after (and over) the chosen one.
            let later = matches!(l.act, Do::Window(_));
            OUT.with(|o| o.borrow_mut().push_back(l));
            if !later {
                hide(restore);
            }
            unsafe {
                let _ = PostThreadMessageW(
                    windows::Win32::System::Threading::GetCurrentThreadId(),
                    WM_APP,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

fn on_key(vk: u32) -> bool {
    let (ctrl, shift, alt) = (key_down(VK_CONTROL.0), key_down(VK_SHIFT.0), key_down(VK_MENU.0));
    const VK_A: u32 = 0x41;
    const VK_C: u32 = 0x43;
    const VK_V: u32 = 0x56;
    const VK_BACK: u32 = 0x08;
    const VK_TAB: u32 = 0x09;
    const VK_RETURN: u32 = 0x0D;
    const VK_ESCAPE: u32 = 0x1B;
    const VK_PRIOR: u32 = 0x21;
    const VK_NEXT: u32 = 0x22;
    const VK_END: u32 = 0x23;
    const VK_HOME: u32 = 0x24;
    const VK_LEFT: u32 = 0x25;
    const VK_UP: u32 = 0x26;
    const VK_RIGHT: u32 = 0x27;
    const VK_DOWN: u32 = 0x28;
    const VK_DELETE: u32 = 0x2E;
    const VK_F4: u32 = 0x73;
    let page = with(|st| visible_rows(st).max(1) as i32).unwrap_or(1);
    match vk {
        VK_ESCAPE => hide(true),
        VK_F4 if alt => hide(true),
        VK_RETURN => execute(ctrl, shift, alt),
        VK_UP => move_sel(-1),
        VK_DOWN => move_sel(1),
        VK_PRIOR => move_sel(-page),
        VK_NEXT => move_sel(page),
        VK_TAB => cycle_ws(shift),
        VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
            with(|st| {
                let len = st.text.len();
                st.caret = match vk {
                    VK_HOME => 0,
                    VK_END => len,
                    VK_LEFT if st.all_selected => 0,
                    VK_RIGHT if st.all_selected => len,
                    VK_LEFT if ctrl => word_left(&st.text, st.caret),
                    VK_RIGHT if ctrl => word_right(&st.text, st.caret),
                    VK_LEFT => st.caret.saturating_sub(1),
                    _ => (st.caret + 1).min(len),
                };
                st.all_selected = false;
                st.caret_on = true;
            });
            relayout();
        }
        VK_BACK => edit(|st| {
            if st.all_selected {
                st.text.clear();
                st.all_selected = false;
            } else if ctrl {
                let to = word_left(&st.text, st.caret);
                st.text.drain(to..st.caret);
                st.caret = to;
            } else if st.caret > 0 {
                st.caret -= 1;
                st.text.remove(st.caret);
            }
        }),
        VK_DELETE => edit(|st| {
            if st.all_selected {
                st.text.clear();
                st.all_selected = false;
            } else if st.caret < st.text.len() {
                st.text.remove(st.caret);
            }
        }),
        VK_A if ctrl => {
            with(|st| st.all_selected = !st.text.is_empty());
            relayout();
        }
        VK_V if ctrl => {
            let h = with(|st| st.hwnd);
            if let Some(t) = h.and_then(|h| unsafe { get_clipboard(h) }) {
                let line = t.lines().next().unwrap_or("").to_string();
                edit(|st| insert(st, &line));
            }
        }
        VK_C if ctrl => {
            if let Some((h, t)) = with(|st| {
                let t = if st.all_selected {
                    st.text.iter().collect()
                } else {
                    st.items.get(st.sel).map(copy_text).unwrap_or_default()
                };
                (st.hwnd, t)
            }) {
                if !t.is_empty() {
                    unsafe { set_clipboard(h, &t) };
                }
            }
        }
        _ => return false,
    }
    true
}

fn row_at(y: i32) -> Option<usize> {
    with(|st| {
        let s = st.ctx.dpi as f32 / 96.0;
        let top = (INPUT_H + 1.0 + LIST_PAD) * s;
        let y = y as f32 - top;
        if y < 0.0 {
            return None;
        }
        let i = (y / (ROW_H * s)) as usize;
        (i < visible_rows(st)).then_some(st.top + i)
    })
    .flatten()
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint();
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if on_key(wp.0 as u32) {
                LRESULT(0)
            } else {
                DefWindowProcW(h, msg, wp, lp)
            }
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                edit(|st| insert(st, &c.to_string()));
            }
            LRESULT(0)
        }
        // Alt+key would beep.
        WM_SYSCHAR => LRESULT(0),
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) as u32 == WA_INACTIVE {
                // Not from inside this message (the state may be borrowed): a moment later.
                let _ = PostMessageW(Some(h), WM_LAUNCHER_HIDE, WPARAM(0), LPARAM(0));
            }
            DefWindowProcW(h, msg, wp, lp)
        }
        WM_LAUNCHER_HIDE => {
            if GetForegroundWindow() != h {
                hide(false);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            hide(true);
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_CARET => {
                    with(|st| st.caret_on = !st.caret_on);
                    let _ = InvalidateRect(Some(h), None, false);
                }
                TIMER_ANIM => {
                    let step = with(|st| {
                        let t = (st.opened.elapsed().as_secs_f32() * 1000.0 / ANIM_MS).min(1.0);
                        let ease = 1.0 - (1.0 - t).powi(3);
                        let dy = ((1.0 - ease) * 10.0 * st.ctx.dpi as f32 / 96.0).round() as i32;
                        (st.pos, dy, t >= 1.0)
                    });
                    if let Some(((x, y), dy, done)) = step {
                        let _ = SetWindowPos(h, None, x, y + dy, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                        if done {
                            let _ = KillTimer(Some(h), TIMER_ANIM);
                        }
                    }
                    let _ = InvalidateRect(Some(h), None, false);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
            let row = row_at(y);
            let changed = with(|st| {
                // Ignore the "move" Windows reports when the window appears under the cursor.
                let moved = st.last_mouse != (i32::MIN, i32::MIN) && st.last_mouse != (x, y);
                st.last_mouse = (x, y);
                if moved && st.hover != row {
                    st.hover = row;
                    true
                } else {
                    false
                }
            });
            if changed == Some(true) {
                let _ = InvalidateRect(Some(h), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(r) = row_at(y) {
                with(|st| st.sel = r);
                execute(key_down(VK_CONTROL.0), key_down(VK_SHIFT.0), key_down(VK_MENU.0));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
            move_sel(if delta < 0 { 1 } else { -1 });
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────────────────────

fn make_gfx(font: &str, scale: f32) -> Option<Gfx> {
    unsafe {
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let fmt = |family: &str, weight: DWRITE_FONT_WEIGHT, size: f32, trim: bool| -> Option<IDWriteTextFormat> {
            let fam = wide(family);
            let f = dw
                .CreateTextFormat(
                    PCWSTR(fam.as_ptr()),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size * scale,
                    w!(""),
                )
                .ok()?;
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if trim {
                if let Ok(sign) = dw.CreateEllipsisTrimmingSign(&f) {
                    let t = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = f.SetTrimming(&t, &sign);
                }
            }
            Some(f)
        };
        const ICONS: &str = "Segoe Fluent Icons";
        Some(Gfx {
            scale,
            font: font.to_string(),
            input: fmt(font, DWRITE_FONT_WEIGHT_NORMAL, 20.0, false)?,
            title: fmt(font, DWRITE_FONT_WEIGHT_NORMAL, 15.0, true)?,
            sub: fmt(font, DWRITE_FONT_WEIGHT_NORMAL, 12.0, true)?,
            small: fmt(font, DWRITE_FONT_WEIGHT_NORMAL, 12.0, false)?,
            chip: fmt(font, DWRITE_FONT_WEIGHT_SEMI_BOLD, 11.5, false)?,
            glyph: fmt(ICONS, DWRITE_FONT_WEIGHT_NORMAL, 16.0, false)?,
            glyph_big: fmt(ICONS, DWRITE_FONT_WEIGHT_NORMAL, 18.0, false)?,
            d2d,
            dw,
        })
    }
}

fn layout(g: &Gfx, text: &str, fmt: &IDWriteTextFormat, max_w: f32) -> Option<IDWriteTextLayout> {
    let t: Vec<u16> = text.encode_utf16().collect();
    unsafe { g.dw.CreateTextLayout(&t, fmt, max_w.max(1.0), 1000.0).ok() }
}

fn metrics(l: &IDWriteTextLayout) -> DWRITE_TEXT_METRICS {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe {
        let _ = l.GetMetrics(&mut m);
    }
    m
}

struct Painter<'a> {
    rt: ID2D1RenderTarget,
    g: &'a Gfx,
    /// Global opacity (fade-in).
    a: f32,
}

impl Painter<'_> {
    fn brush(&self, rgb: u32, a: f32) -> Option<ID2D1SolidColorBrush> {
        unsafe { self.rt.CreateSolidColorBrush(&color(rgb, a * self.a), None).ok() }
    }

    fn fill(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        if let Some(b) = self.brush(rgb, a) {
            unsafe {
                if radius > 0.0 {
                    self.rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: r,
                            radiusX: radius,
                            radiusY: radius,
                        },
                        &b,
                    );
                } else {
                    self.rt.FillRectangle(&r, &b);
                }
            }
        }
    }

    /// Draw a layout with its top-left at (x, y).
    fn text(&self, l: &IDWriteTextLayout, x: f32, y: f32, rgb: u32, a: f32) {
        if let Some(b) = self.brush(rgb, a) {
            unsafe {
                self.rt
                    .DrawTextLayout(Vector2 { X: x, Y: y }, l, &b, D2D1_DRAW_TEXT_OPTIONS_CLIP)
            };
        }
    }

    /// Text vertically centred on `cy`; returns its width.
    // TODO: take one colour value (rgb + alpha) once the painters share a drawing module.
    #[allow(clippy::too_many_arguments)]
    fn text_centered(&self, s: &str, fmt: &IDWriteTextFormat, x: f32, cy: f32, max_w: f32, rgb: u32, a: f32) -> f32 {
        let Some(l) = layout(self.g, s, fmt, max_w) else {
            return 0.0;
        };
        let m = metrics(&l);
        self.text(&l, x, (cy - m.height / 2.0).round(), rgb, a);
        m.widthIncludingTrailingWhitespace
    }
}

fn icon_bitmap(st: &mut State, rt: &ID2D1RenderTarget, src: &str, px: u32) -> Option<ID2D1Bitmap> {
    if let Some(b) = st.bitmaps.get(src) {
        return b.clone();
    }
    let bmp = apps::icon(src, px).and_then(|ic| unsafe {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: ic.size,
                height: ic.size,
            },
            Some(ic.bgra.as_ptr() as *const c_void),
            ic.size * 4,
            &props,
        )
        .ok()
    });
    st.bitmaps.insert(src.to_string(), bmp.clone());
    bmp
}

fn ensure_target(st: &mut State) -> Option<ID2D1HwndRenderTarget> {
    let scale = st.ctx.dpi as f32 / 96.0;
    if st
        .gfx
        .as_ref()
        .is_none_or(|g| g.scale != scale || g.font != st.ctx.bar.font)
    {
        st.gfx = make_gfx(&st.ctx.bar.font, scale);
        st.target = None;
    }
    let g = st.gfx.as_ref()?;
    let size = D2D_SIZE_U {
        width: st.size.0.max(1) as u32,
        height: st.size.1.max(1) as u32,
    };
    if st.target.is_none() {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let hprops = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: st.hwnd,
            pixelSize: size,
            presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
        };
        st.target = unsafe { g.d2d.CreateHwndRenderTarget(&props, &hprops).ok() };
        st.bitmaps.clear();
    } else if let Some(t) = &st.target {
        let cur = unsafe { t.GetPixelSize() };
        if cur.width != size.width || cur.height != size.height {
            let _ = unsafe { t.Resize(&size) };
        }
    }
    st.target.clone()
}

fn paint() {
    with(|st| {
        if !st.shown {
            return;
        }
        let Some(target) = ensure_target(st) else { return };
        let rt: ID2D1RenderTarget = target.clone().into();
        let g = st.gfx.take().unwrap();
        let ok = unsafe { draw(st, &rt, &g) };
        st.gfx = Some(g);
        if !ok {
            // Device lost (sleep, driver update): recreated and drawn again right away.
            st.target = None;
            st.bitmaps.clear();
            let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
        }
    });
}

/// Returns false when the device was lost (the target is recreated).
unsafe fn draw(st: &mut State, rt: &ID2D1RenderTarget, g: &Gfx) -> bool {
    let s = g.scale;
    let c = st.ctx.bar.clone();
    let blur = st.ctx.cfg.blur;
    let t = (st.opened.elapsed().as_secs_f32() * 1000.0 / ANIM_MS).min(1.0);
    let p = Painter {
        rt: rt.clone(),
        g,
        a: 1.0 - (1.0 - t).powi(2),
    };
    let (w, h) = (st.size.0 as f32, st.size.1 as f32);
    rt.BeginDraw();
    rt.Clear(Some(&D2D1_COLOR_F {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    }));
    // Background: tinted over the acrylic, or solid.
    let full = D2D_RECT_F {
        left: 0.0,
        top: 0.0,
        right: w,
        bottom: h,
    };
    p.fill(full, 0.0, c.background, if blur { 0.72 } else { 0.98 });

    // ── Input ──
    let pad = PAD * s;
    let cy = INPUT_H * s / 2.0;
    let text: String = st.text.iter().collect();
    p.text_centered(
        &items::glyph::SEARCH.to_string(),
        &g.glyph_big,
        pad + 6.0 * s,
        cy,
        40.0 * s,
        if text.is_empty() { c.dim } else { c.accent },
        1.0,
    );
    let tx = pad + 40.0 * s;
    // Chips on the right: mode, launch target.
    let mut chips: Vec<String> = Vec::new();
    if let Some(m) = items::mode_label(&text) {
        chips.push(m.to_string());
    }
    match st.ws {
        Some(WsChoice::Index(i)) => chips.push(format!("→ Espace {i}")),
        Some(WsChoice::New) => chips.push("→ Nouvel espace".into()),
        None => {}
    }
    let mut right = w - pad;
    for chip in chips.iter().rev() {
        let Some(l) = layout(g, chip, &g.chip, 300.0 * s) else {
            continue;
        };
        let m = metrics(&l);
        let (cw, ch) = (m.width + 18.0 * s, 24.0 * s);
        let r = D2D_RECT_F {
            left: right - cw,
            top: cy - ch / 2.0,
            right,
            bottom: cy + ch / 2.0,
        };
        p.fill(r, ch / 2.0, c.accent, 0.18);
        p.text(&l, r.left + 9.0 * s, (cy - m.height / 2.0).round(), c.accent, 1.0);
        right -= cw + 8.0 * s;
    }
    let input_w = right - tx - 8.0 * s;
    if text.is_empty() {
        p.text_centered(
            "Rechercher des applications, des fenêtres, des commandes…",
            &g.input,
            tx,
            cy,
            input_w,
            c.dim,
            0.9,
        );
        if st.caret_on {
            p.fill(
                D2D_RECT_F {
                    left: tx,
                    top: cy - 12.0 * s,
                    right: tx + 2.0 * s,
                    bottom: cy + 12.0 * s,
                },
                1.0 * s,
                c.accent,
                1.0,
            );
        }
    } else if let Some(l) = layout(g, &text, &g.input, 10_000.0) {
        let m = metrics(&l);
        let caret16: u32 = st.text[..st.caret].iter().map(|c| c.len_utf16() as u32).sum();
        let (mut cx, mut _y) = (0.0f32, 0.0f32);
        let mut hm = DWRITE_HIT_TEST_METRICS::default();
        let _ = l.HitTestTextPosition(caret16, false, &mut cx, &mut _y, &mut hm);
        // Keep the caret in view.
        let shift = (cx - input_w + 4.0 * s).max(0.0);
        let ty = (cy - m.height / 2.0).round();
        rt.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: tx - 2.0,
                top: 0.0,
                right: tx + input_w,
                bottom: INPUT_H * s,
            },
            Default::default(),
        );
        if st.all_selected {
            p.fill(
                D2D_RECT_F {
                    left: tx - shift,
                    top: ty,
                    right: tx - shift + m.width,
                    bottom: ty + m.height,
                },
                3.0 * s,
                c.accent,
                0.30,
            );
        }
        p.text(&l, tx - shift, ty, c.text, 1.0);
        if st.caret_on && !st.all_selected {
            let x = tx - shift + cx;
            p.fill(
                D2D_RECT_F {
                    left: x,
                    top: cy - 12.0 * s,
                    right: x + 2.0 * s,
                    bottom: cy + 12.0 * s,
                },
                1.0 * s,
                c.accent,
                1.0,
            );
        }
        rt.PopAxisAlignedClip();
    }

    // ── Results ──
    let rows = visible_rows(st);
    let mut y = INPUT_H * s;
    if rows > 0 {
        p.fill(
            D2D_RECT_F {
                left: 0.0,
                top: y,
                right: w,
                bottom: y + 1.0,
            },
            0.0,
            c.text,
            0.08,
        );
        y += 1.0 + LIST_PAD * s;
        let accent_brush = p.brush(c.accent, 1.0);
        for i in st.top..st.top + rows {
            let Some(it) = st.items.get(i).cloned() else { break };
            let rh = ROW_H * s;
            let row = D2D_RECT_F {
                left: pad / 2.0,
                top: y,
                right: w - pad / 2.0,
                bottom: y + rh,
            };
            let selected = i == st.sel;
            if selected {
                p.fill(row, 8.0 * s, c.text, 0.09);
                let bar_h = rh * 0.42;
                p.fill(
                    D2D_RECT_F {
                        left: row.left + 2.0 * s,
                        top: y + (rh - bar_h) / 2.0,
                        right: row.left + 5.0 * s,
                        bottom: y + (rh + bar_h) / 2.0,
                    },
                    1.5 * s,
                    c.accent,
                    1.0,
                );
            } else if st.hover == Some(i) {
                p.fill(row, 8.0 * s, c.text, 0.045);
            }
            // Icon.
            // Whole pixels: the icon bitmap is exactly this size, drawn 1:1 (no resampling blur).
            let ix = (pad + 10.0 * s).round();
            let isz = (ICON * s).round();
            let iy = (y + (rh - isz) / 2.0).round();
            let icon_r = D2D_RECT_F {
                left: ix,
                top: iy,
                right: ix + isz,
                bottom: iy + isz,
            };
            let mut drawn = false;
            if let IconSrc::Shell(src) = &it.icon {
                if let Some(b) = icon_bitmap(st, rt, src, isz as u32) {
                    rt.DrawBitmap(&b, Some(&icon_r), p.a, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                    drawn = true;
                }
            }
            if !drawn {
                let gch = match &it.icon {
                    IconSrc::Glyph(ch) => *ch,
                    IconSrc::Shell(_) => {
                        if matches!(it.act, Do::Window(_)) {
                            items::glyph::WINDOW
                        } else {
                            items::glyph::APP
                        }
                    }
                };
                p.fill(icon_r, 8.0 * s, c.accent, 0.16);
                if let Some(l) = layout(g, &gch.to_string(), &g.glyph, ICON * s) {
                    let m = metrics(&l);
                    p.text(
                        &l,
                        (icon_r.left + (ICON * s - m.width) / 2.0).round(),
                        (icon_r.top + (ICON * s - m.height) / 2.0).round(),
                        c.accent,
                        1.0,
                    );
                }
            }
            // Badge on the right.
            let text_x = ix + ICON * s + 12.0 * s;
            let mut text_right = w - pad - 10.0 * s;
            if !it.badge.is_empty() {
                if let Some(l) = layout(g, &it.badge, &g.small, 260.0 * s) {
                    let m = metrics(&l);
                    let (bw, bh) = (m.width + 16.0 * s, 22.0 * s);
                    let r = D2D_RECT_F {
                        left: text_right - bw,
                        top: y + (rh - bh) / 2.0,
                        right: text_right,
                        bottom: y + (rh + bh) / 2.0,
                    };
                    p.fill(r, bh / 2.0, c.text, 0.07);
                    p.text(&l, r.left + 8.0 * s, (y + (rh - m.height) / 2.0).round(), c.dim, 1.0);
                    text_right = r.left - 10.0 * s;
                }
            } else if selected {
                // Segoe Fluent "return key".
                let wdt = p.text_centered(
                    "\u{E751}",
                    &g.glyph,
                    text_right - 16.0 * s,
                    y + rh / 2.0,
                    30.0 * s,
                    c.dim,
                    1.0,
                );
                text_right -= wdt + 20.0 * s;
            }
            let avail = (text_right - text_x).max(10.0);
            // Title with the matched letters highlighted.
            if let Some(l) = layout(g, &it.title, &g.title, avail) {
                if !it.positions.is_empty() {
                    let mut u16pos = Vec::with_capacity(it.title.len());
                    let mut acc = 0u32;
                    for ch in it.title.chars() {
                        u16pos.push((acc, ch.len_utf16() as u32));
                        acc += ch.len_utf16() as u32;
                    }
                    for &pi in &it.positions {
                        if let Some(&(start, len)) = u16pos.get(pi) {
                            let range = DWRITE_TEXT_RANGE {
                                startPosition: start,
                                length: len,
                            };
                            let _ = l.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range);
                            if let Some(b) = &accent_brush {
                                let _ = l.SetDrawingEffect(b, range);
                            }
                        }
                    }
                }
                p.text(&l, text_x, y + 7.0 * s, c.text, 1.0);
            }
            let (sub, sub_col) = if st.confirm.as_deref() == Some(it.key.as_str()) && !it.key.is_empty() {
                ("Appuyez de nouveau sur Entrée pour confirmer".to_string(), c.warning)
            } else {
                (it.subtitle.clone(), c.dim)
            };
            if let Some(l) = layout(g, &sub, &g.sub, avail) {
                p.text(&l, text_x, y + 28.0 * s, sub_col, 1.0);
            }
            y += rh;
        }
        y += LIST_PAD * s;
    }

    // ── Footer: key hints ──
    p.fill(
        D2D_RECT_F {
            left: 0.0,
            top: y,
            right: w,
            bottom: y + 1.0,
        },
        0.0,
        c.text,
        0.08,
    );
    let fy = y + FOOTER_H * s / 2.0;
    let hints: &[(&str, &str)] = if text.is_empty() {
        &[
            ("=", "calcul"),
            (">", "commande"),
            (":", "Wixen-Shell"),
            ("!", "système"),
            ("@", "fenêtres"),
            ("?", "web"),
        ]
    } else {
        &[
            ("Entrée", "ouvrir"),
            ("Ctrl+Entrée", "admin"),
            ("Maj+Entrée", "nouvel espace"),
            ("Tab", "espace"),
            ("Alt+Entrée", "dossier"),
        ]
    };
    let mut x = pad + 4.0 * s;
    for (k, label) in hints {
        x += p.text_centered(k, &g.chip, x, fy, 200.0 * s, c.text, 0.85) + 5.0 * s;
        x += p.text_centered(label, &g.small, x, fy, 200.0 * s, c.dim, 1.0) + 16.0 * s;
    }
    if !text.is_empty() && st.items.len() > rows {
        let n = format!("{} résultats", st.items.len());
        if let Some(l) = layout(g, &n, &g.small, 200.0 * s) {
            let m = metrics(&l);
            p.text(
                &l,
                w - pad - m.width - 4.0 * s,
                (fy - m.height / 2.0).round(),
                c.dim,
                1.0,
            );
        }
    }
    rt.EndDraw(None, None).is_ok()
}
