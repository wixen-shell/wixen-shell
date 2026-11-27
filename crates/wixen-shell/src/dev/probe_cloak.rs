//! `wixen-shell probe-cloak`: measurements behind the "visibility owned by Wixen-Shell" design
//! (shell cloak + DWM thumbnails, see the flash analysis). Diagnostic only, run with
//! Wixen-Shell stopped (it would react to the cloaks).
//!
//!   race [N]           N synthetic windows from a child process, cloaked by a thread doing
//!                      nothing else as soon as they show: how many frames they were visible.
//!   launch <cmd> [..]  the same on a real application's first window (coarser timings).
//!   window <title>     H1/H2/H3 on an existing window: does its thumbnail render while
//!                      cloaked, does it repaint at a new size while cloaked, does the
//!                      thumbnail source size tell when it did. Images in %TEMP%\wixen-probe.
//!   uncloak <title>    give back a window a killed probe left cloaked.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use windows::core::{w, BOOL, HSTRING};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, GetStockObject, UpdateWindow, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::geom::Rect;

use crate::sys::win::{self, to_rect, Win};
use crate::sys::{autostart, capture, shellcloak};

const CHILD_CLASS: windows::core::PCWSTR = w!("WixenProbeChild");
const VIEW_CLASS: windows::core::PCWSTR = w!("WixenProbeView");

pub fn cli(args: &[String]) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let arg = |i: usize| args.get(i).map(String::as_str);
    if arg(0) == Some("child") {
        return child();
    }
    if autostart::instance_running() && !args.iter().any(|a| a == "--force") {
        bail!("Wixen-Shell is running: quit it first (it would react to the cloaks), or pass --force");
    }
    let rest: Vec<&String> = args.iter().skip(1).filter(|a| *a != "--force").collect();
    shellcloak::warm_up();
    let result = run(arg(0), &rest);
    shellcloak::release();
    result
}

fn run(cmd: Option<&str>, rest: &[&String]) -> Result<()> {
    match cmd {
        Some("race") => race(rest.first().map_or(Ok(10), |n| n.parse())?),
        Some("launch") if !rest.is_empty() => launch(rest),
        Some("transitions") => transitions(rest.first().map_or(Ok(3), |n| n.parse())?),
        Some("window") if !rest.is_empty() => window(rest[0]),
        // (Recovery tests: prints `hwnd pid`.)
        Some("cloak") if !rest.is_empty() => {
            let w = find(rest[0])?;
            let vdm: Option<windows::Win32::UI::Shell::IVirtualDesktopManager> = unsafe {
                windows::Win32::System::Com::CoCreateInstance(
                    &windows::Win32::UI::Shell::VirtualDesktopManager,
                    None,
                    windows::Win32::System::Com::CLSCTX_ALL,
                )
                .ok()
            };
            let on_desktop = || unsafe { vdm.as_ref().map(|v| v.IsWindowOnCurrentVirtualDesktop(w.hwnd()).map(|b| b.as_bool())) };
            let before = on_desktop();
            let ok = cloak_now(w, Duration::from_millis(500)).is_some();
            println!(
                "{} {} cloaked {ok} (on the current virtual desktop: before {before:?}, after {:?})",
                w.0,
                w.pid(),
                on_desktop()
            );
            Ok(())
        }
        Some("uncloak") if !rest.is_empty() => {
            let w = find(rest[0])?;
            println!("uncloak {:?} '{}': {}", w, w.title(), shellcloak::set(w, false));
            Ok(())
        }
        _ => bail!("usage: wixen-shell probe-cloak race [N] | launch <cmd> [args] | window <title> | uncloak <title> [--force]"),
    }
}

// ---- timing ---------------------------------------------------------------------------------

fn qpc() -> i64 {
    let mut v = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut v);
    }
    v
}

fn ms(ticks: i64) -> f64 {
    let mut f = 1;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    ticks as f64 * 1000.0 / f as f64
}

/// Compositions (vertical blanks of DWM's clock) between QPC times `a` and `b`: the frames a
/// window shown at `a` and cloaked at `b` was on screen.
fn vblanks_between(a: i64, b: i64) -> Option<i64> {
    let mut ti = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut ti).ok()? };
    let (v, p) = (ti.qpcVBlank as i64, ti.qpcRefreshPeriod as i64);
    (p > 0).then(|| (b - v).div_euclid(p) - (a - v).div_euclid(p))
}

fn flush(n: usize) {
    for _ in 0..n {
        unsafe {
            let _ = DwmFlush();
        }
    }
}

/// Handle pending messages (and WinEvents), waiting up to `ms` for one.
fn pump(wait_ms: u32) {
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(None, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Cloak `w` through the shell, retried (spinning, not sleeping) until DWM reports it: the
/// shell makes its view of a new window a few ms after it shows. (attempts, QPC when cloaked)
fn cloak_now(w: Win, max: Duration) -> Option<(u32, i64)> {
    let end = Instant::now() + max;
    let mut n = 0;
    loop {
        n += 1;
        if shellcloak::set(w, true) && w.cloak_flags() & shellcloak::SHELL != 0 {
            return Some((n, qpc()));
        }
        if Instant::now() >= end || !w.exists() {
            return None;
        }
        std::thread::yield_now();
    }
}

fn find(title: &str) -> Result<Win> {
    let t = title.to_lowercase();
    let all = win::enum_windows();
    // ("class:X": by window class, for titles a command line mangles.)
    // (By class: any visible window, an untitled one included.)
    let found = all.iter().copied().find(|w| match t.strip_prefix("class:") {
        Some(c) => w.is_visible() && w.class().to_lowercase() == c,
        None => w.is_manageable() && w.title().to_lowercase().contains(&t),
    });
    if found.is_none() {
        for w in all.iter().filter(|w| w.title().to_lowercase().contains(&t)) {
            println!(
                "  not manageable: {:?} '{}' [{}] visible {} minimized {} cloak {}",
                w,
                w.title(),
                w.class(),
                w.is_visible(),
                w.is_minimized(),
                w.cloak_flags()
            );
        }
    }
    found.with_context(|| format!("no application window whose title contains '{title}'"))
}

// ---- race / launch: cloak a window as soon as it shows ---------------------------------------

#[derive(Clone, Copy)]
struct Hit {
    w: Win,
    event: u32,
    /// QPC when the event reached us.
    at: i64,
    /// Event delivery, from its GetTickCount stamp (coarse: ~16 ms steps).
    late_ms: u32,
    flags_before: u32,
    cloaked: Option<(u32, i64)>,
}

thread_local! {
    /// Race: windows of the child class. Launch: new application windows not in this set.
    static LAUNCH_BEFORE: RefCell<Option<HashSet<isize>>> = const { RefCell::new(None) };
    static HIT: Cell<Option<Hit>> = const { Cell::new(None) };
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, event: u32, h: HWND, obj: i32, child: i32, _: u32, time: u32) {
    let at = qpc();
    if h.is_invalid() || obj != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 || GetAncestor(h, GA_ROOT) != h {
        return;
    }
    if HIT.get().is_some() {
        return;
    }
    let w = Win::from_hwnd(h);
    let wanted = LAUNCH_BEFORE.with(|b| match &*b.borrow() {
        None => w.class() == "WixenProbeChild",
        Some(before) => {
            !before.contains(&w.0)
                && w.style().contains(WS_CAPTION)
                && w.owner().is_none()
                && !w.ex_style().contains(WS_EX_TOOLWINDOW)
        }
    });
    if !wanted {
        return;
    }
    let flags_before = w.cloak_flags();
    // Control run: does the screen watch see a window nobody cloaks?
    let cloaked = if std::env::var_os("WIXEN_PROBE_NOCLOAK").is_some() {
        None
    } else {
        cloak_now(w, Duration::from_millis(300))
    };
    HIT.set(Some(Hit {
        w,
        event,
        at,
        late_ms: GetTickCount().wrapping_sub(time),
        flags_before,
        cloaked,
    }));
}

struct EventHooks(Vec<HWINEVENTHOOK>);

impl EventHooks {
    fn install(events: &[u32]) -> Self {
        Self(
            events
                .iter()
                .map(|e| unsafe {
                    SetWinEventHook(
                        *e,
                        *e,
                        None,
                        Some(on_event),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                })
                .collect(),
        )
    }
}

impl Drop for EventHooks {
    fn drop(&mut self) {
        for h in &self.0 {
            unsafe {
                let _ = UnhookWinEvent(*h);
            }
        }
    }
}

fn wait_hit(timeout: Duration) -> Option<Hit> {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        pump(5);
        if let Some(h) = HIT.take() {
            return Some(h);
        }
    }
    None
}

/// Watches the screen at the center of the child window (magenta) from another thread: the
/// ground truth of "was it ever composed", whatever the timestamps say. A second thread logs
/// the child's cloak flags as they change (who uncloaks it, and when).
struct Watch {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    log: std::sync::Arc<std::sync::Mutex<Vec<(i64, String)>>>,
    threads: Vec<std::thread::JoinHandle<(Option<i64>, u32, f64)>>,
}

impl Watch {
    fn start() -> Self {
        use std::sync::atomic::Ordering;
        use std::sync::{Arc, Mutex};
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let log = Arc::new(Mutex::new(Vec::new()));
        let (flag, plog) = (stop.clone(), log.clone());
        let pixels = std::thread::spawn(move || unsafe {
            use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
            let dc = GetDC(None);
            let (t0, mut n, mut seen, mut last) = (qpc(), 0u32, None, None);
            while !flag.load(Ordering::Relaxed) {
                let (x, y) = child_origin();
                let c = GetPixel(dc, x + 400, y + 300).0;
                n += 1;
                if last != Some(c) {
                    last = Some(c);
                    plog.lock().unwrap().push((qpc(), format!("pixel {c:06x}")));
                }
                if seen.is_none() && c != 0xFFFF_FFFF && c & 0xFF_FFFF == 0xFF_00FF {
                    seen = Some(qpc());
                }
            }
            ReleaseDC(None, dc);
            (seen, n, ms(qpc() - t0) / n.max(1) as f64)
        });
        let (flag, clog) = (stop.clone(), log.clone());
        let cloaks = std::thread::spawn(move || {
            let mut last = None;
            while !flag.load(Ordering::Relaxed) {
                if let Ok(h) = unsafe { FindWindowW(CHILD_CLASS, None) } {
                    let w = Win::from_hwnd(h);
                    let state = (w.cloak_flags(), w.is_visible());
                    if last != Some(state) {
                        last = Some(state);
                        clog.lock()
                            .unwrap()
                            .push((qpc(), format!("cloak {} visible {}", state.0, state.1)));
                    }
                }
                std::thread::yield_now();
            }
            (None, 0, 0.0)
        });
        Self {
            stop,
            log,
            threads: vec![pixels, cloaks],
        }
    }

    /// (first time magenta was on screen, screen samples, ms per sample, timeline)
    fn stop(self) -> (Option<i64>, u32, f64, Vec<(i64, String)>) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut res = (None, 0, 0.0);
        for (i, t) in self.threads.into_iter().enumerate() {
            let r = t.join().unwrap_or((None, 0, 0.0));
            if i == 0 {
                res = r;
            }
        }
        let mut log = std::mem::take(&mut *self.log.lock().unwrap());
        log.sort_by_key(|e| e.0);
        (res.0, res.1, res.2, log)
    }
}

fn race(n: usize) -> Result<()> {
    let _hooks = EventHooks::install(&[EVENT_OBJECT_SHOW]);
    let exe = std::env::current_exe()?;
    let mut frames = Vec::new();
    let mut on_screen = 0;
    println!("run  delivery  view+cloak  attempts  frames shown (from paint / from show)");
    for i in 0..n {
        let mut child = std::process::Command::new(&exe)
            .args(["probe-cloak", "child"])
            .spawn()?;
        let watch = Watch::start();
        let hit = wait_hit(Duration::from_secs(5));
        // Watched a while: the window shows ~50 ms after ShowWindow, once it has painted.
        // Explorer uncloaks it a few ms later, when it finishes making its view: held, the cloak
        // is asked again whenever it is gone (WIXEN_PROBE_NOHOLD: not).
        let hold = hit.is_some_and(|h| h.cloaked.is_some()) && std::env::var_os("WIXEN_PROBE_NOHOLD").is_none();
        let mut recloaks = Vec::new();
        let end = Instant::now() + Duration::from_millis(300);
        while Instant::now() < end {
            pump(0);
            if let Some(h) = hit.filter(|_| hold) {
                if h.w.cloak_flags() & shellcloak::SHELL == 0 && shellcloak::set(h.w, true) {
                    recloaks.push(qpc());
                }
            }
            std::thread::yield_now();
        }
        let (seen, samples, period, timeline) = watch.stop();
        // The child writes its timestamps in its title right after painting.
        let stamps = hit.and_then(|h| {
            let end = Instant::now() + Duration::from_secs(2);
            loop {
                let t = h.w.title();
                let get = |k: &str| t.split(k).nth(1)?.split(' ').next()?.parse::<i64>().ok();
                if let (Some(s), Some(p)) = (get("show="), get("painted=")) {
                    return Some((s, p));
                }
                if Instant::now() > end {
                    return None;
                }
                pump(2);
            }
        });
        match (hit, stamps) {
            (Some(h), Some((show, painted))) => match h.cloaked {
                Some((tries, at)) => {
                    // Negative: cloaked before its first paint was done (never composed).
                    let f = vblanks_between(painted, at).unwrap_or(99).max(0);
                    frames.push(f);
                    let early = if at < painted { " (cloaked before painted)" } else { "" };
                    let screen = match seen {
                        Some(t) => {
                            on_screen += 1;
                            format!("SEEN on screen {:.1} ms after show", ms(t - show))
                        }
                        None => format!("never on screen ({samples} samples, every {period:.1} ms)"),
                    };
                    println!(
                        "{i:>3}  {:>6.2} ms  {:>7.2} ms  {tries:>8}  {f} / {}{early}  {screen}",
                        ms(h.at - show),
                        ms(at - show),
                        vblanks_between(show, at).unwrap_or(-1)
                    );
                }
                None => println!(
                    "{i:>3}  {:>6.2} ms  not cloaked; seen on screen: {}",
                    ms(h.at - show),
                    seen.map_or("no".to_string(), |t| format!("{:.1} ms after show", ms(t - show)))
                ),
            },
            _ => println!("{i:>3}  no window seen"),
        }
        if let Some((show, _)) = stamps {
            let line: Vec<String> = timeline
                .iter()
                .map(|(t, what)| format!("{:+.0} {what}", ms(t - show)))
                .collect();
            println!("       {}", line.join(" | "));
            if !recloaks.is_empty() {
                let at: Vec<String> = recloaks.iter().map(|t| format!("{:+.0}", ms(t - show))).collect();
                println!("       re-cloaked at {}", at.join(" "));
            }
        }
        if let Some(h) = hit {
            shellcloak::set(h.w, false);
            unsafe {
                let _ = PostMessageW(Some(h.w.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        let _ = child.wait();
    }
    let zero = frames.iter().filter(|f| **f == 0).count();
    println!(
        "\nseen on screen: {on_screen}/{}; by timestamps, never shown: {zero}  shown 1 frame: {}  more: {}",
        frames.len(),
        frames.iter().filter(|f| **f == 1).count(),
        frames.iter().filter(|f| **f > 1).count()
    );
    Ok(())
}

fn launch(cmd: &[&String]) -> Result<()> {
    LAUNCH_BEFORE.with(|b| *b.borrow_mut() = Some(win::enum_windows().iter().map(|w| w.0).collect()));
    let _hooks = EventHooks::install(&[EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED]);
    let t0 = qpc();
    std::process::Command::new(cmd[0]).args(&cmd[1..]).spawn()?;
    let h = wait_hit(Duration::from_secs(20)).context("no new application window within 20 s")?;
    let kind = if h.event == EVENT_OBJECT_SHOW {
        "shown"
    } else {
        "uncloaked"
    };
    println!(
        "{:?} '{}' [{}] {kind} {:.0} ms after launch; event delivered ~{} ms late (16 ms steps); cloak flags before: {}",
        h.w,
        h.w.title(),
        h.w.class(),
        ms(h.at - t0),
        h.late_ms,
        h.flags_before
    );
    match h.cloaked {
        Some((tries, at)) => println!(
            "cloaked {:.2} ms after the event ({tries} attempts), {} composition(s) meanwhile (+ the delivery delay)",
            ms(at - h.at),
            vblanks_between(h.at, at).unwrap_or(-1)
        ),
        None => println!("the shell cloak never took (300 ms)"),
    }
    // Held 2 s (asked again whenever gone), its cloak flags / visibility logged as they change:
    // who uncloaks it, how often, and whether it stays hidden while the application finishes.
    let mut log = Vec::new();
    let (mut last, mut recloaks) = (None, 0);
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end && h.w.exists() {
        pump(0);
        let state = (h.w.cloak_flags(), h.w.is_visible());
        if last != Some(state) {
            last = Some(state);
            log.push(format!(
                "{:+.0} cloak {} visible {}",
                ms(qpc() - h.at),
                state.0,
                state.1
            ));
        }
        if h.cloaked.is_some() && state.0 & shellcloak::SHELL == 0 && shellcloak::set(h.w, true) {
            recloaks += 1;
            log.push(format!("{:+.0} re-cloaked", ms(qpc() - h.at)));
        }
        std::thread::yield_now();
    }
    println!("held 2 s, re-cloaked {recloaks} time(s): {}", log.join(" | "));
    shellcloak::set(h.w, false);
    Ok(())
}

/// Windows' own open / close animations of the child window (nothing cloaked): the screen at
/// its center from before it opens to after it is gone. A fade shows as a ramp of colors.
fn transitions(n: usize) -> Result<()> {
    // WIXEN_PROBE_ANIM=0/1: "animate controls and elements inside windows" for the run (put back after).
    let set_anim = |on: bool| unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETCLIENTAREAANIMATION,
            0,
            Some(on as usize as *mut std::ffi::c_void),
            SPIF_SENDCHANGE,
        );
    };
    let mut was = BOOL(0);
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut was as *mut _ as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    let want = std::env::var("WIXEN_PROBE_ANIM").ok().map(|v| v == "1");
    if let Some(on) = want {
        set_anim(on);
    }
    // WIXEN_PROBE_MINANIM=0/1: "animate windows when minimizing and maximizing" for the run.
    let min_anim = |set: Option<bool>| unsafe {
        let mut ai = ANIMATIONINFO {
            cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
            iMinAnimate: set.unwrap_or(false) as i32,
        };
        let (action, flags) = match set {
            Some(_) => (SPI_SETANIMATION, SPIF_SENDCHANGE),
            None => (SPI_GETANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)),
        };
        let _ = SystemParametersInfoW(
            action,
            ai.cbSize,
            Some(&mut ai as *mut _ as *mut std::ffi::c_void),
            flags,
        );
        ai.iMinAnimate != 0
    };
    let min_was = min_anim(None);
    let min_want = std::env::var("WIXEN_PROBE_MINANIM").ok().map(|v| v == "1");
    if let Some(on) = min_want {
        min_anim(Some(on));
    }
    println!(
        "client area animation: {}, min/max animation: {}",
        want.unwrap_or(was.as_bool()),
        min_want.unwrap_or(min_was)
    );
    let result = transitions_runs(n);
    if want.is_some() {
        set_anim(was.as_bool());
    }
    if min_want.is_some() {
        min_anim(Some(min_was));
    }
    result
}

fn transitions_runs(n: usize) -> Result<()> {
    let exe = std::env::current_exe()?;
    for i in 0..n {
        let watch = Watch::start();
        // A normal window (Windows animates those) left alone by a running Wixen-Shell: no
        // title. Its timestamps come on its stdout instead.
        let mut child = std::process::Command::new(&exe)
            .args(["probe-cloak", "child"])
            .env("WIXEN_PROBE_LIFE", "700")
            .env("WIXEN_PROBE_NOTITLE", "1")
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let mut line = String::new();
        if let Some(out) = child.stdout.take() {
            let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(out), &mut line);
        }
        let show = line
            .split("show=")
            .nth(1)
            .and_then(|v| v.split(' ').next()?.trim().parse::<i64>().ok());
        let _ = child.wait();
        let gone = qpc();
        let end = Instant::now() + Duration::from_millis(400);
        while Instant::now() < end {
            pump(5);
        }
        let (_, samples, period, timeline) = watch.stop();
        let Some(show) = show else {
            println!("{i}: no window");
            continue;
        };
        let line: Vec<String> = timeline
            .iter()
            .filter(|(_, what)| what.starts_with("pixel"))
            .map(|(t, what)| format!("{:+.0} {}", ms(t - show), &what[6..]))
            .collect();
        println!(
            "{i}: closed at {:+.0} ms; screen every {period:.1} ms ({samples}): {}",
            ms(gone - show),
            line.join(" ")
        );
    }
    Ok(())
}

/// Where the child window opens: on the rightmost monitor, away from the screen the user works on.
fn child_origin() -> (i32, i32) {
    let right = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) + GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    (right - 1720, 200)
}

/// The synthetic window of `race`: solid magenta, timestamps of its show / first paint in its
/// title, gone after 5 s.
fn child() -> Result<()> {
    unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_TIMER {
            let _ = DestroyWindow(h);
            return LRESULT(0);
        }
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(h, msg, wp, lp)
    }
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: hinst.into(),
            lpszClassName: CHILD_CLASS,
            hbrBackground: CreateSolidBrush(COLORREF(0x00FF_00FF)),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        // WIXEN_PROBE_TOOL: a tool window, which a running Wixen-Shell leaves alone.
        let ex = if std::env::var_os("WIXEN_PROBE_TOOL").is_some() {
            WS_EX_TOOLWINDOW
        } else {
            WINDOW_EX_STYLE(0)
        };
        let h = CreateWindowExW(
            ex,
            CHILD_CLASS,
            if std::env::var_os("WIXEN_PROBE_NOTITLE").is_some() {
                w!("")
            } else {
                w!("probe")
            },
            WS_OVERLAPPEDWINDOW,
            child_origin().0,
            child_origin().1,
            800,
            600,
            None,
            None,
            Some(hinst.into()),
            None,
        )?;
        // WIXEN_PROBE_NOTRANS: without Windows' own open / close animation.
        if std::env::var_os("WIXEN_PROBE_NOTRANS").is_some() {
            win::set_transitions_disabled(Win::from_hwnd(h), true);
        }
        let show = qpc();
        let _ = ShowWindow(h, SW_SHOWNORMAL);
        let _ = UpdateWindow(h);
        let painted = qpc();
        if std::env::var_os("WIXEN_PROBE_NOTITLE").is_some() {
            use std::io::Write;
            println!("show={show} painted={painted}");
            let _ = std::io::stdout().flush();
        } else {
            let _ = SetWindowTextW(h, &HSTRING::from(format!("probe show={show} painted={painted} ")));
        }
        let life = std::env::var("WIXEN_PROBE_LIFE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(5000);
        SetTimer(Some(h), 1, life, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

// ---- window: H1 / H2 / H3 --------------------------------------------------------------------

/// A topmost window of ours showing `src`'s DWM thumbnail at 1:1 (as the overlay would).
struct View {
    hwnd: HWND,
    thumb: isize,
}

unsafe extern "system" fn view_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(h, msg, wp, lp)
}

impl View {
    fn new(src: Win, r: Rect) -> Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(view_proc),
                hInstance: hinst.into(),
                lpszClassName: VIEW_CLASS,
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                VIEW_CLASS,
                w!("probe view"),
                WS_POPUP,
                r.x,
                r.y,
                r.w,
                r.h,
                None,
                None,
                Some(hinst.into()),
                None,
            )?;
            let thumb = DwmRegisterThumbnail(hwnd, src.hwnd())?;
            let mut v = Self { hwnd, thumb };
            v.place(r);
            let _ = UpdateWindow(hwnd);
            Ok(v)
        }
    }

    fn source(&self) -> (i32, i32) {
        let s = unsafe { DwmQueryThumbnailSourceSize(self.thumb) }.unwrap_or(SIZE::default());
        (s.cx, s.cy)
    }

    /// Cover `r`, the thumbnail at the source's current size.
    fn place(&mut self, r: Rect) {
        let (w, h) = self.source();
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            self.fit_size(w, h);
        }
    }

    unsafe fn fit_size(&self, w: i32, h: i32) {
        let p = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: to_rect(Rect::new(0, 0, w, h)),
            opacity: 255,
            fVisible: BOOL(1),
            fSourceClientAreaOnly: BOOL(0),
            ..Default::default()
        };
        let _ = DwmUpdateThumbnailProperties(self.thumb, &p);
    }

    fn fit(&self) {
        let (w, h) = self.source();
        unsafe { self.fit_size(w, h) };
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.thumb);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// Puts the probed window back as it was, whatever happens.
struct Restore {
    w: Win,
    rect: Rect,
}

impl Drop for Restore {
    fn drop(&mut self) {
        shellcloak::set(self.w, false);
        win::set_window_rects(&[(self.w, self.rect)], false);
    }
}

/// Grayscale, every 4th pixel each way: enough to compare, small enough to keep ~100 frames.
struct Img {
    px: Vec<u8>,
}

fn grab(r: Rect) -> Result<Img> {
    let buf = capture::capture(r)?;
    let (w, h) = (r.w as usize, r.h as usize);
    let mut px = Vec::with_capacity((w / 4 + 1) * (h / 4 + 1));
    for y in (0..h).step_by(4) {
        for x in (0..w).step_by(4) {
            let i = (y * w + x) * 4;
            px.push(((buf[i] as u32 + buf[i + 1] as u32 * 2 + buf[i + 2] as u32) / 4) as u8);
        }
    }
    Ok(Img { px })
}

/// Mean absolute difference (0-255).
fn diff(a: &Img, b: &Img) -> f64 {
    let n = a.px.len().min(b.px.len()).max(1);
    a.px.iter().zip(&b.px).map(|(x, y)| x.abs_diff(*y) as u64).sum::<u64>() as f64 / n as f64
}

/// Share of near-black pixels (an empty thumbnail shows the view's black background).
fn dark(a: &Img) -> f64 {
    a.px.iter().filter(|p| **p < 12).count() as f64 / a.px.len().max(1) as f64
}

fn save(r: Rect, name: &str) -> Result<()> {
    let dir = std::env::temp_dir().join("wixen-probe");
    std::fs::create_dir_all(&dir)?;
    capture::write_bmp(r.w, r.h, &capture::capture(r)?, &dir.join(name))
}

fn near(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() <= 1 && (a.y - b.y).abs() <= 1 && (a.w - b.w).abs() <= 1 && (a.h - b.h).abs() <= 1
}

fn window(title: &str) -> Result<()> {
    let w = find(title)?;
    if w.is_maximized() || w.is_minimized() {
        bail!("restore '{}' to a normal (not maximized) window first", w.title());
    }
    let r0 = w.window_rect();
    println!("{:?} '{}' [{}] {}x{}", w, w.title(), w.class(), r0.w, r0.h);
    let mut view = View::new(w, r0)?;
    let restore = Restore { w, rect: r0 };
    flush(3);
    pump(50);
    let live = grab(r0)?;
    save(r0, "1-live.bmp")?;

    // H1: the thumbnail of a shell-cloaked window.
    let (tries, _) = cloak_now(w, Duration::from_millis(500)).context("the shell would not cloak it")?;
    pump(150);
    flush(2);
    let cloaked = grab(r0)?;
    save(r0, "2-cloaked.bmp")?;
    println!(
        "\nH1 thumbnail while cloaked ({tries} attempts): diff to live {:.1}, dark {:.0}% (live: {:.0}%)",
        diff(&live, &cloaked),
        dark(&cloaked) * 100.0,
        dark(&live) * 100.0
    );

    // H2 / H3: resized while cloaked.
    let to = Rect::new(r0.x, r0.y, (r0.w - 240).max(400), (r0.h - 160).max(300));
    // The thumbnail source is the visible frame (no invisible borders) for some windows.
    let src0 = view.source();
    let src_to = (to.w - (r0.w - src0.0), to.h - (r0.h - src0.1));
    view.place(to);
    let t0 = Instant::now();
    win::set_window_rects(&[(w, to)], true);
    // When its thread has taken the resize (answers a message sent after it).
    let hwnd = w.0;
    let idle = std::thread::spawn(move || unsafe {
        let _ = SendMessageTimeoutW(
            HWND(hwnd as _),
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            2000,
            None,
        );
        t0.elapsed().as_secs_f64() * 1000.0
    });
    // Its bottom-right corner (where a window not repainted yet shows its old size): small
    // enough to capture at every composition.
    let corner = Rect::new(to.right() - 400, to.bottom() - 300, 400, 300);
    let mut frames = Vec::new();
    while t0.elapsed() < Duration::from_millis(1200) {
        pump(0);
        view.fit();
        flush(1);
        let t = t0.elapsed().as_secs_f64() * 1000.0;
        let cloaked = w.cloak_flags() & shellcloak::SHELL != 0;
        frames.push((t, near(w.window_rect(), to), view.source(), cloaked, grab(corner)?));
    }
    let t_idle = idle.join().ok();
    save(to, "3-cloaked-resized.bmp")?;
    shellcloak::set(w, false);
    let end = Instant::now() + Duration::from_millis(800);
    while Instant::now() < end {
        pump(10);
    }
    view.fit();
    flush(2);
    let truth = grab(corner)?;
    save(to, "4-truth.bmp")?;

    let t_rect = frames.iter().find(|f| f.1).map(|f| f.0);
    let t_surf = frames.iter().find(|f| f.2 == src_to).map(|f| f.0);
    // Content right from that frame on (what a reveal could wait for).
    const SAME: f64 = 6.0;
    let t_content = (0..frames.len())
        .find(|&i| frames[i..].iter().all(|f| diff(&f.4, &truth) < SAME))
        .map(|i| frames[i].0);
    let last = &frames.last().context("no frame")?.4;
    let fmt = |t: Option<f64>| t.map_or("never".to_string(), |t| format!("{t:.0} ms"));
    println!(
        "H2 repainted at the new size while cloaked (cloaked all along: {}): final diff to truth {:.1} (same below {SAME}), dark {:.0}%",
        frames.iter().all(|f| f.3),
        diff(last, &truth),
        dark(last) * 100.0
    );
    println!(
        "H3 after the resize: rect {}, thumbnail source size {}, thread answered {}, content right {}",
        fmt(t_rect),
        fmt(t_surf),
        fmt(t_idle),
        fmt(t_content)
    );
    println!(
        "
  ms   rect  source     cloak  diff"
    );
    for (t, ok, src, cloaked, img) in frames.iter().take(40) {
        println!(
            "{t:>5.0}  {:<5} {:>4}x{:<5} {:<5}  {:>5.1}",
            ok,
            src.0,
            src.1,
            cloaked,
            diff(img, &truth)
        );
    }
    println!("images: {}", std::env::temp_dir().join("wixen-probe").display());
    drop(view);
    drop(restore);
    let end = Instant::now() + Duration::from_millis(300);
    while Instant::now() < end {
        pump(10);
    }
    println!("restored to {:?} (was {:?})", w.window_rect(), r0);
    Ok(())
}
