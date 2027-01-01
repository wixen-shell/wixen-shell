//! Global binds through low-level keyboard and mouse hooks on a dedicated high-priority thread.
//! Matched keys/buttons are swallowed; when Win was part of a bind, a mask key is injected
//! before Win is released so the Start menu does not open.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::actions::Action;
use wixen_core::keys::{
    Bind, ClickBind, MouseAction, MouseBind, BTN_LEFT, BTN_RIGHT, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_SUPER,
    VK_WHEEL_DOWN, VK_WHEEL_UP,
};

#[derive(Clone, Debug)]
pub enum InputEvent {
    /// A bind fired; mouse binds (wheel) carry the cursor position.
    Action(Action, Option<(i32, i32)>),
    MouseDown(MouseAction, i32, i32),
    MouseMove(i32, i32),
    MouseUp(i32, i32),
    /// A `bindc` click (button pressed and released without dragging) at the press point.
    Click(Action, i32, i32),
    /// Cursor moved with no button held (focus follows mouse, close-button tracking, dock).
    Hover(i32, i32),
    /// The title-bar X was clicked or Alt+F4 pressed on a managed window (animated close).
    CloseRequest(isize),
    /// The title-bar minimize button was clicked (animated minimize).
    MinimizeRequest(isize),
    /// The title-bar maximize button was clicked (`focus`, toggled).
    MaximizeRequest(isize),
    /// A volume key (up / down / mute) was pressed: the bar shows the new level.
    VolumeKey,
    /// The modifiers of the `dock N` binds are held alone (true), or no longer (false).
    DockHint(bool),
}

/// How long the `dock N` modifiers are held alone before the dock shows its numbers (a Win tap
/// held this long no longer opens the launcher).
pub const HINT_DELAY: Duration = Duration::from_millis(400);

type Sink = Box<dyn Fn(InputEvent) + Send + Sync>;

static BINDS: Mutex<Vec<Bind>> = Mutex::new(Vec::new());
static MOUSE_BINDS: Mutex<Vec<MouseBind>> = Mutex::new(Vec::new());
static CLICK_BINDS: Mutex<Vec<ClickBind>> = Mutex::new(Vec::new());
/// `wixen:drag_threshold` (pixels).
static DRAG_THRESHOLD: AtomicI32 = AtomicI32::new(5);
/// `wixen:scroll_event_delay` (ms), and the tick of the last wheel event.
static SCROLL_DELAY: AtomicU32 = AtomicU32::new(300);
static LAST_WHEEL: AtomicU32 = AtomicU32::new(0);
/// Modifiers of the `dock N` binds (0: none).
static DOCK_MODS: AtomicU8 = AtomicU8::new(0);
static SINK: OnceLock<Sink> = OnceLock::new();
/// Managed windows (Alt+F4 is only intercepted for those).
static MANAGED: Mutex<Option<HashSet<isize>>> = Mutex::new(None);
/// A title-bar button Wixen-Shell plays itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleButton {
    Close,
    Minimize,
    Maximize,
}

/// Window whose title-bar button is under the cursor, with the point where that was checked.
static CLOSE_HOT: Mutex<Option<(isize, i32, i32, TitleButton)>> = Mutex::new(None);

/// Classic Windows mode (`toggleclassic`): every key and button goes to Windows, except the
/// binds that switch back.
static CLASSIC: AtomicBool = AtomicBool::new(false);

pub fn set_classic(on: bool) {
    CLASSIC.store(on, Ordering::Relaxed);
}

fn classic() -> bool {
    CLASSIC.load(Ordering::Relaxed)
}

pub fn set_managed(set: HashSet<isize>) {
    *MANAGED.lock().unwrap() = Some(set);
}

/// Set by the main thread after hit-testing the window under the cursor.
pub fn set_close_hot(hot: Option<(isize, i32, i32, TitleButton)>) {
    *CLOSE_HOT.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = hot;
}

fn close_hot_at(x: i32, y: i32) -> Option<(isize, TitleButton)> {
    let g = CLOSE_HOT.lock().ok()?;
    // No expiry: every hover recomputes it, and users often pause on a button (tooltip) before clicking.
    let (h, hx, hy, button) = (*g)?;
    ((x - hx).abs() <= 6 && (y - hy).abs() <= 6).then_some((h, button))
}

fn is_managed(h: isize) -> bool {
    MANAGED
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|s| s.contains(&h)))
}

const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const MASK_KEY: u16 = 0xE8;
const LLMHF_INJECTED: u32 = 1;

thread_local! {
    static WIN_USED: Cell<bool> = const { Cell::new(false) };
    /// A Win key is down and nothing else was pressed or clicked since: releasing it is a
    /// "Win tap".
    static WIN_ALONE: Cell<bool> = const { Cell::new(false) };
    /// Keys whose key-down we swallowed (their key-up must be swallowed too).
    static HELD: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    /// Mouse button currently grabbed by a bindm / bindc.
    static GRAB: Cell<Option<u32>> = const { Cell::new(None) };
    /// The grabbed button has a bindc and has not moved past the drag threshold yet.
    static PENDING: RefCell<Option<PendingPress>> = const { RefCell::new(None) };
    /// The grab is a drag the app was told about (MouseDown sent): moves and the release follow.
    static DRAG_LIVE: Cell<bool> = const { Cell::new(false) };
    /// We swallowed a left-button down on a close button: swallow its up too.
    static SWALLOW_LUP: Cell<bool> = const { Cell::new(false) };
    /// The `dock N` modifiers are held alone (last DockHint sent).
    static HINT: Cell<bool> = const { Cell::new(false) };
    /// Since when (the dock shows its numbers after `HINT_DELAY`).
    static HINT_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    /// When the Win key went down.
    static WIN_DOWN_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// A press on a button with a bindc: a click if released before moving past the threshold,
/// else the start of the bindm drag on that button (if any).
struct PendingPress {
    x: i32,
    y: i32,
    drag: Option<MouseAction>,
    click: Action,
}

pub fn set_binds(b: Vec<Bind>, m: Vec<MouseBind>, c: Vec<ClickBind>, drag_threshold: i32, scroll_delay: u32) {
    let dock = b.iter().find(|b| matches!(b.action, Action::Dock(_)));
    DOCK_MODS.store(dock.map_or(0, |b| b.mods), Ordering::Relaxed);
    *BINDS.lock().unwrap() = b;
    *MOUSE_BINDS.lock().unwrap() = m;
    *CLICK_BINDS.lock().unwrap() = c;
    DRAG_THRESHOLD.store(drag_threshold, Ordering::Relaxed);
    SCROLL_DELAY.store(scroll_delay, Ordering::Relaxed);
}

/// A wheel event at `tick` (message time) comes less than `wixen:scroll_event_delay` after the
/// previous one: part of a burst, it runs nothing (every event restarts the delay).
pub fn wheel_burst(tick: u32) -> bool {
    in_burst(
        LAST_WHEEL.swap(tick, Ordering::Relaxed),
        tick,
        SCROLL_DELAY.load(Ordering::Relaxed),
    )
}

/// `tick` less than `delay` ms after `last` (ticks wrap after 49 days).
fn in_burst(last: u32, tick: u32, delay: u32) -> bool {
    tick.wrapping_sub(last) < delay
}

/// Grabbed button moved to (x, y): past the threshold, a pending click becomes a drag.
fn grab_moved(x: i32, y: i32) {
    let t = DRAG_THRESHOLD.load(Ordering::Relaxed);
    let started = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let far = p.as_ref().is_some_and(|pd| {
            let (dx, dy) = ((x - pd.x) as i64, (y - pd.y) as i64);
            dx * dx + dy * dy > (t as i64) * (t as i64)
        });
        if far {
            p.take()
        } else {
            None
        }
    });
    if let Some(pd) = started {
        // No bindm on this button: the click is cancelled and the grab does nothing more.
        if let Some(a) = pd.drag {
            DRAG_LIVE.with(|l| l.set(true));
            emit(InputEvent::MouseDown(a, pd.x, pd.y));
        }
    }
    if DRAG_LIVE.with(|l| l.get()) {
        emit(InputEvent::MouseMove(x, y));
    }
}

fn emit(e: InputEvent) {
    if let Some(sink) = SINK.get() {
        sink(e);
    }
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x5B | 0x5C | 0x10 | 0x11 | 0x12 | 0xA0..=0xA5)
}

/// Is the key/button down right now, according to Windows (not to our own bookkeeping, which
/// misses releases that happen on the secure desktop: Win+L, Ctrl+Alt+Del, UAC prompts...).
fn is_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16) & 0x8000 != 0 }
}

fn current_mods() -> u8 {
    let mut out = 0;
    if is_down(0x5B) || is_down(0x5C) {
        out |= MOD_SUPER;
    }
    if is_down(0x10) {
        out |= MOD_SHIFT;
    }
    if is_down(0x11) {
        out |= MOD_CTRL;
    }
    if is_down(0x12) {
        out |= MOD_ALT;
    }
    out
}

/// Any mouse button physically down (left, right, middle, X1, X2).
pub fn any_button_down() -> bool {
    [0x01, 0x02, 0x04, 0x05, 0x06].iter().any(|vk| is_down(*vk))
}

/// A bind used `mods`: released, they must open neither the Start menu nor, for Alt, the menu bar of
/// the window.
fn mark_mods_used(mods: u8) {
    if mods & MOD_SUPER != 0 {
        WIN_USED.with(|w| w.set(true));
    }
    if mods & MOD_ALT != 0 {
        send_mask_key();
    }
}

fn send_mask_key() {
    crate::sys::win::tap_key(MASK_KEY);
}

fn find_bind(vk: u32, mods: u8) -> Option<Bind> {
    let classic = classic();
    BINDS.lock().ok().and_then(|b| {
        b.iter()
            .find(|b| !b.release && b.vk == vk && b.mods == mods && (!classic || b.action == Action::ToggleClassic))
            .cloned()
    })
}

/// `bindr = SUPER, SUPER_L, ...` matching the other modifiers held (Shift / Ctrl / Alt).
fn find_win_tap(other_mods: u8) -> Option<Bind> {
    let classic = classic();
    BINDS.lock().ok().and_then(|b| {
        b.iter()
            .find(|b| {
                b.is_win_tap() && (b.mods & !MOD_SUPER) == other_mods && (!classic || b.action == Action::ToggleClassic)
            })
            .cloned()
    })
}

/// Something other than the Win key happened while it is held: not a tap any more (nor
/// modifiers held alone for the dock).
fn cancel_win_tap() {
    WIN_ALONE.with(|a| a.set(false));
    set_hint(false);
}

/// A mouse button or the wheel while the Win key is held: not a tap any more. Once the dock
/// shows its numbers, it stays until the modifiers are released (Mod+drag, Mod+click).
fn cancel_win_tap_mouse() {
    WIN_ALONE.with(|a| a.set(false));
    if !HINT_AT.with(|t| t.get()).is_some_and(|t| t.elapsed() >= HINT_DELAY) {
        set_hint(false);
    }
}

/// Tell the app whether the `dock N` modifiers are held alone (only when that changes).
fn set_hint(on: bool) {
    if HINT.with(|h| h.replace(on)) != on {
        HINT_AT.with(|t| t.set(on.then(Instant::now)));
        emit(InputEvent::DockHint(on));
    }
}

/// The modifier flag of modifier key `vk`.
fn mod_bit(vk: u32) -> u8 {
    match vk {
        VK_LWIN | VK_RWIN => MOD_SUPER,
        0x10 | 0xA0 | 0xA1 => MOD_SHIFT,
        0x11 | 0xA2 | 0xA3 => MOD_CTRL,
        _ => MOD_ALT,
    }
}

unsafe extern "system" fn kb_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    HOOK_TICK.store(GetTickCount(), Ordering::Relaxed);
    if code < 0 {
        return CallNextHookEx(None, code, wp, lp);
    }
    let kb = &*(lp.0 as *const KBDLLHOOKSTRUCT);
    if kb.flags.contains(LLKHF_INJECTED) {
        return CallNextHookEx(None, code, wp, lp);
    }
    let msg = wp.0 as u32;
    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let vk = kb.vkCode;

    if is_modifier(vk) {
        // Auto-repeat of a held modifier: changes nothing (and must not bring back the dock hint
        // that a wheel / key / click cancelled).
        let repeat = down && is_down(vk as i32);
        if vk == VK_LWIN || vk == VK_RWIN {
            if down {
                // Auto-repeat sends more key-downs: only a real press starts a tap (asked to
                // Windows, which is right even after a release missed on the secure desktop).
                if !repeat {
                    WIN_ALONE.with(|a| a.set(true));
                    WIN_DOWN_AT.with(|t| t.set(Some(Instant::now())));
                }
            } else {
                // Held long enough to show the dock's numbers: not a tap, and no Start menu.
                let held = WIN_DOWN_AT
                    .with(|t| t.take())
                    .is_some_and(|t| t.elapsed() >= HINT_DELAY);
                if held && HINT.with(|h| h.get()) {
                    WIN_ALONE.with(|a| a.set(false));
                    WIN_USED.with(|w| w.set(true));
                }
                if WIN_ALONE.with(|a| a.replace(false)) {
                    if let Some(b) = find_win_tap(current_mods() & !MOD_SUPER) {
                        emit(InputEvent::Action(b.action, None));
                        // The Start menu must not open as well.
                        WIN_USED.with(|w| w.set(true));
                    }
                }
                if WIN_USED.with(|w| w.replace(false)) {
                    send_mask_key();
                }
            }
        }
        // (Windows updates the key state after the hook: add or remove this key by hand.)
        let mods = if down {
            current_mods() | mod_bit(vk)
        } else {
            current_mods() & !mod_bit(vk)
        };
        let dock = DOCK_MODS.load(Ordering::Relaxed);
        if !repeat {
            set_hint(dock != 0 && mods == dock && !classic());
        }
        return CallNextHookEx(None, code, wp, lp);
    }

    if down {
        cancel_win_tap();
        // VK_VOLUME_MUTE / DOWN / UP: Windows handles them, the bar shows the new level.
        if (0xAD..=0xAF).contains(&vk) {
            emit(InputEvent::VolumeKey);
        }
        // Not down for Windows: a release we missed (UAC desktop) must not swallow this key's
        // next release, nor turn this press into a "repeat".
        if !is_down(vk as i32) {
            HELD.with(|h| h.borrow_mut().remove(&vk));
        }
        let mods = current_mods();
        // Alt+F4 on a managed window: animated close instead of the app closing at once.
        const VK_F4: u32 = 0x73;
        if vk == VK_F4 && mods == MOD_ALT && !classic() {
            let fg = GetForegroundWindow().0 as isize;
            if is_managed(fg) {
                if HELD.with(|h| h.borrow_mut().insert(vk)) {
                    emit(InputEvent::CloseRequest(fg));
                }
                // Alt pressed and released alone would open the window's menu bar.
                send_mask_key();
                return LRESULT(1);
            }
        }
        if let Some(b) = find_bind(vk, mods) {
            let repeat = HELD.with(|h| !h.borrow_mut().insert(vk));
            if !repeat || b.repeat {
                emit(InputEvent::Action(b.action, None));
            }
            mark_mods_used(mods);
            return LRESULT(1);
        }
    } else if HELD.with(|h| h.borrow_mut().remove(&vk)) {
        return LRESULT(1);
    }
    CallNextHookEx(None, code, wp, lp)
}

unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    HOOK_TICK.store(GetTickCount(), Ordering::Relaxed);
    if code < 0 {
        return CallNextHookEx(None, code, wp, lp);
    }
    let ms = &*(lp.0 as *const MSLLHOOKSTRUCT);
    if ms.flags & LLMHF_INJECTED != 0 {
        return CallNextHookEx(None, code, wp, lp);
    }
    let (x, y) = (ms.pt.x, ms.pt.y);
    // Classic Windows: the mouse is Windows' alone (a grab started before still ends here).
    // (The wheel still goes through `find_bind`, which only keeps the binds switching back.)
    if classic() && GRAB.with(|g| g.get()).is_none() && !SWALLOW_LUP.with(|s| s.get()) && wp.0 as u32 != WM_MOUSEWHEEL {
        if matches!(
            wp.0 as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        ) {
            cancel_win_tap();
        }
        return CallNextHookEx(None, code, wp, lp);
    }
    match wp.0 as u32 {
        WM_MOUSEMOVE => {
            crate::ui::pointer_blur::moved(x, y);
            // (A bindm-grabbed button was swallowed, so Windows does not see it as down: the grab
            // keeps its own bookkeeping.)
            if GRAB.with(|g| g.get()).is_some() {
                grab_moved(x, y);
            } else if !any_button_down() {
                emit(InputEvent::Hover(x, y));
            }
        }
        WM_MBUTTONDOWN | WM_XBUTTONDOWN => cancel_win_tap_mouse(),
        m @ (WM_LBUTTONDOWN | WM_RBUTTONDOWN) => {
            cancel_win_tap_mouse();
            let button = if m == WM_LBUTTONDOWN { BTN_LEFT } else { BTN_RIGHT };
            let mods = current_mods();
            // Plain click on a managed window's title-bar X, minimize or maximize button: played by
            // Wixen-Shell (animated close / minimize, `focus` toggled).
            if m == WM_LBUTTONDOWN && mods == 0 {
                if let Some((h, button)) = close_hot_at(x, y) {
                    SWALLOW_LUP.with(|s| s.set(true));
                    emit(match button {
                        TitleButton::Close => InputEvent::CloseRequest(h),
                        TitleButton::Minimize => InputEvent::MinimizeRequest(h),
                        TitleButton::Maximize => InputEvent::MaximizeRequest(h),
                    });
                    return LRESULT(1);
                }
            }
            if mods != 0 && GRAB.with(|g| g.get()).is_none() {
                let drag = MOUSE_BINDS.lock().ok().and_then(|b| {
                    b.iter()
                        .find(|b| b.button == button && b.mods == mods)
                        .map(|b| b.action)
                });
                let click = CLICK_BINDS.lock().ok().and_then(|b| {
                    b.iter()
                        .find(|b| b.button == button && b.mods == mods)
                        .map(|b| b.action.clone())
                });
                if drag.is_some() || click.is_some() {
                    GRAB.with(|g| g.set(Some(button)));
                    mark_mods_used(mods);
                    match click {
                        // Click or drag: decided by how far the cursor goes before the release.
                        Some(click) => PENDING.with(|p| *p.borrow_mut() = Some(PendingPress { x, y, drag, click })),
                        // Only a drag on this button: it starts at once (no threshold to wait for).
                        None => {
                            DRAG_LIVE.with(|l| l.set(true));
                            emit(InputEvent::MouseDown(drag.unwrap(), x, y));
                        }
                    }
                    return LRESULT(1);
                }
            }
        }
        m @ (WM_LBUTTONUP | WM_RBUTTONUP) => {
            let button = if m == WM_LBUTTONUP { BTN_LEFT } else { BTN_RIGHT };
            if m == WM_LBUTTONUP && SWALLOW_LUP.with(|s| s.replace(false)) {
                return LRESULT(1);
            }
            if GRAB.with(|g| g.get()) == Some(button) {
                GRAB.with(|g| g.set(None));
                if let Some(pd) = PENDING.with(|p| p.borrow_mut().take()) {
                    emit(InputEvent::Click(pd.click, pd.x, pd.y));
                } else if DRAG_LIVE.with(|l| l.replace(false)) {
                    emit(InputEvent::MouseUp(x, y));
                }
                return LRESULT(1);
            }
        }
        WM_MOUSEWHEEL => {
            cancel_win_tap_mouse();
            let delta = (ms.mouseData >> 16) as u16 as i16;
            let vk = if delta < 0 { VK_WHEEL_DOWN } else { VK_WHEEL_UP };
            let mods = current_mods();
            if let Some(b) = find_bind(vk, mods) {
                mark_mods_used(mods);
                // (A burst is still swallowed: the window under the cursor must not scroll.)
                if !wheel_burst(ms.time) {
                    emit(InputEvent::Action(b.action, Some((x, y))));
                }
                return LRESULT(1);
            }
        }
        _ => {}
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Install both hooks on their own thread. `sink` receives events (keep it fast).
/// Tick count of the last call of a hook. Windows silently removes a low-level hook that once
/// took longer than LowLevelHooksTimeout (paged out after a resume, system thrashing): input
/// then arrives without any hook call, and every bind is dead.
static HOOK_TICK: AtomicU32 = AtomicU32::new(0);

/// Did input arrive (as Windows saw it) more than a second after the last hook call?
fn hooks_lost() -> bool {
    let mut li = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // (Input on the secure desktop, unseen by the hooks, only costs a needless re-install.)
    unsafe { GetLastInputInfo(&mut li) }.as_bool() && missed(li.dwTime, HOOK_TICK.load(Ordering::Relaxed))
}

/// Input at tick `input` more than a second after the last hook call (ticks wrap after 49 days).
fn missed(input: u32, hook: u32) -> bool {
    input.wrapping_sub(hook) as i32 > 1000
}

pub fn start(sink: impl Fn(InputEvent) + Send + Sync + 'static) -> Result<()> {
    SINK.set(Box::new(sink))
        .map_err(|_| anyhow!("input hooks already started"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("wixen-input".into())
        .spawn(move || unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            let hinst = GetModuleHandleW(None).ok().map(|h| h.into());
            let install = || {
                HOOK_TICK.store(GetTickCount(), Ordering::Relaxed);
                (
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook), hinst, 0),
                    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), hinst, 0),
                )
            };
            let unhook = |kb: &windows::core::Result<HHOOK>, ms: &windows::core::Result<HHOOK>| {
                for h in [kb, ms].into_iter().flatten() {
                    let _ = UnhookWindowsHookEx(*h);
                }
            };
            let (mut kb, mut ms) = install();
            let ok = kb.is_ok() && ms.is_ok();
            let _ = tx.send(ok);
            if ok {
                // Every 2 s: are the hooks still called?
                SetTimer(None, 0, 2000, None);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    if msg.message == WM_TIMER && hooks_lost() {
                        tracing::debug!("input: hooks missed input (removed by Windows?), installed again");
                        unhook(&kb, &ms);
                        (kb, ms) = install();
                    }
                }
            }
            unhook(&kb, &ms);
        })?;
    match rx.recv() {
        Ok(true) => Ok(()),
        _ => Err(anyhow!("SetWindowsHookExW(WH_KEYBOARD_LL / WH_MOUSE_LL) failed")),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wheel_burst_across_the_tick_wrap() {
        use super::in_burst;
        assert!(in_burst(1_000, 1_200, 300));
        assert!(!in_burst(1_000, 1_300, 300));
        assert!(in_burst(u32::MAX - 100, 50, 300));
        assert!(!in_burst(1_000, 1_000, 0));
    }

    #[test]
    fn missed_input_across_the_tick_wrap() {
        use super::missed;
        assert!(!missed(5_000, 4_500));
        assert!(missed(6_000, 4_500));
        // Hook called after the input (normal): never "missed".
        assert!(!missed(4_000, 4_500));
        assert!(missed(1_000, u32::MAX - 500));
        assert!(!missed(100, u32::MAX - 500));
    }
}
