//! The veil: real windows Wixen-Shell keeps hidden (shell cloak) while they are not where, or
//! not as, they should be. The animation overlay shows their image meanwhile (a cloaked
//! window's DWM thumbnail stays live), so nothing wrong ever reaches the screen.
//!
//! One thread owns the veils. It watches new windows itself and cloaks them ~3 ms after they
//! show, never waiting for the main loop (busy composing frames). Explorer drops the cloak of a
//! new window once, a few ms later: it is asked again at once. The main loop lifts a veil when
//! the window is ready (`lift`); the thread uncloaks it once the window is really at its place,
//! or after `VEIL_MAX` at most (logged: a veil should never last that long). It also tells the overlay
//! at once when a window hides (`thumb::hidden`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, GetCurrentThread, GetCurrentThreadId, SetThreadPriority, SetWaitableTimer,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, THREAD_PRIORITY_HIGHEST, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use crate::sys::win::Win;
use crate::sys::{recovery, shellcloak};

/// Longest a window stays veiled, whatever happens.
pub const VEIL_MAX: Duration = Duration::from_secs(3);
/// After a veil is lifted, the window's own show / uncloak events are ignored that long (our
/// uncloak sends one).
const LIFTED_QUIET: Duration = Duration::from_secs(1);

struct Veil {
    since: Instant,
    /// Lift asked: at once (None) or once the window rect is this one.
    lift: Option<Option<Rect>>,
    /// DWM reports our cloak.
    confirmed: bool,
    reason: &'static str,
}

#[derive(Default)]
struct State {
    veils: HashMap<isize, Veil>,
    lifted: HashMap<isize, Instant>,
    managed: HashSet<isize>,
    only_test: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
static TID: AtomicU32 = AtomicU32::new(0);
/// Tells the main loop a window was veiled (it manages it or lifts the veil).
static NOTIFY: OnceLock<Box<dyn Fn(Win) + Send + Sync>> = OnceLock::new();
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(State::default))
}

fn wake() {
    let tid = TID.load(Ordering::Relaxed);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
        }
    }
}

/// Start the veil thread. `only_test`: veil the test windows only (and only them).
pub fn start(only_test: bool, notify: impl Fn(Win) + Send + Sync + 'static) {
    with(|s| s.only_test = only_test);
    let _ = NOTIFY.set(Box::new(notify));
    match std::thread::Builder::new().name("wixen-veil".into()).spawn(run) {
        Ok(t) => *THREAD.lock().unwrap_or_else(PoisonError::into_inner) = Some(t),
        Err(e) => tracing::warn!("veil: thread not started ({e}): new windows may flash"),
    }
}

/// Stop veiling and end the thread (its veils are lifted by `recovery::restore_all`).
pub fn stop() {
    ENABLED.store(false, Ordering::Relaxed);
    let tid = TID.load(Ordering::Relaxed);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
    if let Some(t) = THREAD.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = t.join();
    }
}

/// Veil new windows (again), or stop: no new veils, the current ones lifted (classic mode).
/// Turned on, the managed windows are told again (`set_managed`).
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    if on {
        with(|s| s.managed.clear());
    } else {
        with(|s| {
            for v in s.veils.values_mut() {
                v.lift = Some(None);
            }
        });
        wake();
    }
}

/// Stop asking cloaks again, from any thread (the recovery on exit / crash uncloaks them).
pub fn disable() {
    ENABLED.store(false, Ordering::Relaxed);
}

pub fn is_veiled(w: Win) -> bool {
    with(|s| s.veils.contains_key(&w.0))
}

/// `w` just showed and is veiled, not managed yet: not on the screen, whatever its image would show.
pub fn hides(w: Win) -> bool {
    with(|s| s.veils.contains_key(&w.0) && !s.managed.contains(&w.0))
}

/// For how long `w` has been veiled.
pub fn age(w: Win) -> Option<Duration> {
    with(|s| s.veils.get(&w.0).map(|v| v.since.elapsed()))
}

/// The windows veiled now.
pub fn veiled() -> Vec<Win> {
    with(|s| s.veils.keys().map(|h| Win(*h)).collect())
}

/// Lift `w`'s veil: once its window rect is `at` (within 1 px), or at once.
pub fn lift(w: Win, at: Option<Rect>) {
    let asked = with(|s| match s.veils.get_mut(&w.0) {
        Some(v) if v.lift != Some(at) => {
            v.lift = Some(at);
            true
        }
        _ => false,
    });
    if asked {
        wake();
    }
}

/// The main loop manages `w` (or no longer): its own shows are not new windows.
pub fn set_managed(w: Win, managed: bool) {
    with(|s| {
        if managed {
            s.managed.insert(w.0);
        } else {
            s.managed.remove(&w.0);
        }
    });
}

/// The same place, to a pixel.
pub fn near(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() <= 1 && (a.y - b.y).abs() <= 1 && (a.w - b.w).abs() <= 1 && (a.h - b.h).abs() <= 1
}

/// Cloaked now, by us, as DWM sees it.
fn cloak(w: Win) -> bool {
    shellcloak::set(w, true) && w.cloak_flags() & shellcloak::SHELL != 0
}

/// A window that may be, or become, one Wixen-Shell manages: every top-level window but those
/// that never can (`never_app_window`), too small to be one, or owned without being a dialog
/// now. What it lacks yet does not matter (applications finish their window after showing it:
/// Firefox titles it later, Visual Studio frames it later, WinUI apps uncloak it later): the
/// main loop takes it in as soon as it is manageable, or shows it again after a moment.
pub fn candidate(w: Win, only_test: bool) -> bool {
    let r = w.window_rect();
    !w.is_minimized()
        && only_test == (w.class() == crate::sys::win::TEST_CLASS)
        && r.w >= MIN_W
        && r.h >= MIN_H
        && !w.never_app_window()
        && (w.owner().is_none() || w.is_dialog())
        // (Shown during a mouse drag: a browser tab pulled out, which must stay visible.)
        && !crate::sys::input::any_button_down()
}

/// Smaller windows are never veiled (popups, notifications).
const MIN_W: i32 = 160;
const MIN_H: i32 = 80;

fn veil_now(w: Win, reason: &'static str, event_at: Instant) {
    let fresh = with(|s| {
        if s.veils.contains_key(&w.0) {
            return false;
        }
        s.veils.insert(
            w.0,
            Veil {
                since: event_at,
                lift: None,
                confirmed: false,
                reason,
            },
        );
        true
    });
    if !fresh {
        return;
    }
    recovery::shell_cloaked(w, true);
    // (First: Explorer often does not know the window yet, and takes a few ms to say so.)
    if let Some(notify) = NOTIFY.get() {
        notify(w);
    }
    let confirmed = cloak(w);
    with(|s| {
        if let Some(v) = s.veils.get_mut(&w.0) {
            v.confirmed = confirmed;
        }
    });
    tracing::debug!(
        "veil {:?} '{}' ({reason}): {:.1} ms after the event{}",
        w,
        w.title(),
        event_at.elapsed().as_secs_f64() * 1000.0,
        if confirmed { "" } else { ", not taken yet" }
    );
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, h: HWND, obj: i32, child: i32, _: u32, _: u32) {
    let at = Instant::now();
    if !ENABLED.load(Ordering::Relaxed)
        || h.is_invalid()
        || obj != OBJID_WINDOW.0
        || child != CHILDID_SELF as i32
        || GetAncestor(h, GA_ROOT) != h
    {
        return;
    }
    let w = Win::from_hwnd(h);
    let (veiled, lifting, managed, quiet, only_test) = with(|s| {
        let v = s.veils.get(&w.0);
        (
            v.is_some(),
            v.is_some_and(|v| v.lift.is_some()),
            s.managed.contains(&w.0),
            s.lifted.get(&w.0).is_some_and(|t| t.elapsed() < LIFTED_QUIET),
            s.only_test,
        )
    });
    match event {
        // Explorer (or the app) uncloaked a veiled window: cloaked again at once.
        EVENT_OBJECT_UNCLOAKED if veiled && !lifting => {
            if !cloak(w) {
                tracing::debug!("veil {:?}: cloak asked again, not taken", w);
            }
        }
        // (Also one its application still cloaks, as Firefox and WinUI apps do: veiled only
        // when they uncloak it, it would show for a frame first. Measured with flashwatch.)
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED if !veiled && !managed && !quiet && candidate(w, only_test) => {
            veil_now(w, "new", at)
        }
        EVENT_OBJECT_HIDE => crate::compositor::thumb::hidden(w),
        _ => {}
    }
}

/// Is `w` on the current virtual desktop (None: cannot tell)? Never uncloak one that is not:
/// virtual desktops hide windows with the same cloak.
fn on_current_desktop(vdm: Option<&IVirtualDesktopManager>, w: Win) -> Option<bool> {
    unsafe { vdm?.IsWindowOnCurrentVirtualDesktop(w.hwnd()).ok().map(|b| b.as_bool()) }
}

/// One pass over the veils: lift the ready / expired ones, ask lost cloaks again. Returns how
/// soon to look again.
fn tick(vdm: Option<&IVirtualDesktopManager>) -> Option<Duration> {
    let now = Instant::now();
    let enabled = ENABLED.load(Ordering::Relaxed);
    let mut lift_now = Vec::new();
    let mut recloak = Vec::new();
    let mut gone = Vec::new();
    let mut taken = Vec::new();
    let next = with(|s| {
        s.lifted.retain(|_, t| t.elapsed() < LIFTED_QUIET);
        let mut fast = false;
        for (h, v) in &s.veils {
            let w = Win(*h);
            if !w.exists() {
                gone.push(w);
            } else if let Some(at) = v.lift.filter(|_| enabled) {
                match at {
                    Some(r) if !near(w.window_rect(), r) && now - v.since < VEIL_MAX => fast = true,
                    _ => lift_now.push((w, v.since, v.reason, at.is_some())),
                }
            } else if !enabled || now - v.since >= VEIL_MAX {
                lift_now.push((w, v.since, v.reason, false));
            } else if w.cloak_flags() & shellcloak::SHELL == 0 {
                recloak.push(w);
                fast = true;
            } else if !v.confirmed {
                taken.push((w, v.since));
            }
        }
        for (w, _) in &taken {
            if let Some(v) = s.veils.get_mut(&w.0) {
                v.confirmed = true;
            }
        }
        for w in &gone {
            s.veils.remove(&w.0);
        }
        match (s.veils.is_empty(), fast) {
            (true, _) => None,
            (false, true) => Some(Duration::from_millis(1)),
            (false, false) => Some(Duration::from_millis(50)),
        }
    });
    for w in gone {
        recovery::shell_cloaked(w, false);
    }
    for (w, since) in taken {
        tracing::debug!(
            "veil {:?}: taken {:.1} ms after the event",
            w,
            since.elapsed().as_secs_f64() * 1000.0
        );
    }
    for w in recloak {
        let ok = cloak(w);
        let since = with(|s| {
            s.veils.get_mut(&w.0).map(|v| {
                let first = ok && !v.confirmed;
                v.confirmed |= ok;
                (v.since, first)
            })
        });
        if let Some((since, true)) = since {
            tracing::debug!(
                "veil {:?}: taken {:.1} ms after the event",
                w,
                since.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    for (w, since, reason, at_rect) in lift_now {
        // Uncloaked before it leaves the registry: the overlay waits for that to go.
        let elsewhere = on_current_desktop(vdm, w) == Some(false);
        if !elsewhere {
            shellcloak::set(w, false);
        }
        with(|s| {
            s.veils.remove(&w.0);
            s.lifted.insert(w.0, now);
        });
        recovery::shell_cloaked(w, false);
        let ms = since.elapsed().as_millis();
        if since.elapsed() >= VEIL_MAX {
            tracing::warn!(
                "veil {:?} '{}' ({reason}) lifted after {ms} ms: never ready",
                w,
                w.title()
            );
        } else {
            tracing::debug!(
                "veil {:?} ({reason}) lifted after {ms} ms{}{}",
                w,
                if at_rect { " at its place" } else { "" },
                if elsewhere { ", left to its virtual desktop" } else { "" }
            );
        }
    }
    next
}

fn run() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        // Explorer's view collection, now: the first cloak would otherwise wait for it.
        shellcloak::warm_up();
        let vdm: Option<IVirtualDesktopManager> = CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL).ok();
        // (Not a window restored by Windows: it shows before the event, a veil then would only
        // hide it again before its pop-in. Measured with flashwatch.)
        let hooks: Vec<HWINEVENTHOOK> = [EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_OBJECT_HIDE]
            .iter()
            .map(|e| SetWinEventHook(*e, *e, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT))
            .collect();
        // A high-resolution timer: a 1 ms wait is 1 ms, not the system's 15.6 ms tick.
        let timer = CreateWaitableTimerExW(
            None,
            PCWSTR::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
        .ok();
        TID.store(GetCurrentThreadId(), Ordering::Relaxed);
        ENABLED.store(true, Ordering::Relaxed);
        let mut msg = MSG::default();
        'run: loop {
            let next = tick(vdm.as_ref());
            match (next, timer) {
                (Some(d), Some(t)) => {
                    let due = -(d.as_micros() as i64 * 10);
                    let _ = SetWaitableTimer(t, &due, 0, None, None, false);
                    let _ = MsgWaitForMultipleObjectsEx(Some(&[t]), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
                (Some(d), None) => {
                    let _ = MsgWaitForMultipleObjectsEx(None, d.as_millis() as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
                (None, _) => {
                    let _ = MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                DispatchMessageW(&msg);
            }
        }
        for h in hooks {
            let _ = UnhookWinEvent(h);
        }
        if let Some(t) = timer {
            let _ = CloseHandle(t);
        }
        drop(vdm);
        // Now, not by the thread-local destructors: that call to Explorer would deadlock.
        shellcloak::release();
        TID.store(0, Ordering::Relaxed);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// `w` counts as veiled, or no longer (no veil is asked for).
    pub fn veiled(w: Win, on: bool) {
        with(|s| {
            s.veils.remove(&w.0);
            if on {
                let veil = Veil {
                    since: Instant::now(),
                    lift: None,
                    confirmed: true,
                    reason: "test",
                };
                s.veils.insert(w.0, veil);
            }
        });
    }
}
