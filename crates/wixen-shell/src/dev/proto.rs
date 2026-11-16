//! M1 prototype: rotate a few windows through a dwindle layout and compare
//! raw `SetWindowPos` animation against the thumbnail-overlay compositor.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use tracing::info;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_M, VK_Q, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, ShowWindow, MSG, SW_RESTORE, WM_HOTKEY};
use wixen_core::anim::{AnimSpec, CubicBezier};
use wixen_core::geom::Rect;
use wixen_core::layout::{Dwindle, Gaps};

use crate::compositor::{wait_vblank, ThumbOverlay};
use crate::sys::win::{enum_windows, is_shell_class, set_window_rects, Win};
use crate::{dev::testwin, sys::capture, sys::monitor};

pub struct Opts {
    pub spawn: usize,
    pub heavy: bool,
    pub bench: usize,
    pub snap: Option<PathBuf>,
    pub speed: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Raw,
    Thumb,
}

struct Move {
    win: Win,
    from: Rect,
    to: Rect,
}

pub fn run(o: Opts) -> Result<()> {
    let mons = monitor::enumerate();
    for m in &mons {
        info!(
            "monitor {} rect={:?} work={:?} dpi={} {}Hz primary={}",
            m.device, m.rect, m.work, m.dpi, m.refresh_hz, m.primary
        );
    }
    let mon = mons
        .iter()
        .find(|m| m.primary)
        .or(mons.first())
        .cloned()
        .context("no monitor")?;

    let test = if o.spawn > 0 {
        Some(testwin::spawn(o.spawn, o.heavy, mon.work)?)
    } else {
        None
    };
    let wins: Vec<Win> = match &test {
        Some(t) => t.wins.clone(),
        None => enum_windows()
            .into_iter()
            .filter(|w| w.is_manageable() && w.frame_rect().intersects(&mon.work))
            .take(4)
            .collect(),
    };
    if wins.len() < 2 {
        bail!("need at least 2 windows (found {})", wins.len());
    }
    for w in &wins {
        info!("window {:?} '{}' [{}] {}", w, w.title(), w.class(), w.exe());
    }
    let originals: Vec<(Win, Rect)> = wins.iter().map(|w| (*w, w.window_rect())).collect();
    for w in &wins {
        if w.is_maximized() {
            unsafe {
                let _ = ShowWindow(w.hwnd(), SW_RESTORE);
            }
        }
    }

    let mut tree = Dwindle::new();
    let mut prev = None;
    for w in &wins {
        tree.layout(mon.work, Gaps::default());
        tree.insert(w.id(), prev);
        prev = Some(w.id());
    }
    let layout = tree.layout(mon.work, Gaps::default());
    let slots: Vec<Rect> = wins
        .iter()
        .map(|w| layout.iter().find(|(id, _)| *id == w.id()).unwrap().1)
        .collect();
    let mut assign: Vec<usize> = (0..wins.len()).collect();
    let target = |assign: &[usize]| -> Vec<(Win, Rect)> {
        wins.iter()
            .enumerate()
            .map(|(i, w)| (*w, w.window_rect_for(slots[assign[i]])))
            .collect()
    };
    set_window_rects(&target(&assign), false);
    std::thread::sleep(Duration::from_millis(400));

    let mut overlay = ThumbOverlay::new(mon.work)?;
    let spec = AnimSpec::from_speed(o.speed, CubicBezier::HYPRLAND_DEFAULT);
    let period = 1000.0 / mon.refresh_hz as f64;
    info!("animation {} ms, refresh period {:.2} ms", spec.duration_ms, period);

    let rotate = |assign: &mut Vec<usize>, mode: Mode, overlay: &mut ThumbOverlay, snap: Option<&PathBuf>| {
        for a in assign.iter_mut() {
            *a = (*a + 1) % wins.len();
        }
        let moves: Vec<Move> = target(assign)
            .into_iter()
            .map(|(win, to)| Move {
                win,
                from: win.window_rect(),
                to,
            })
            .collect();
        animate(mode, overlay, &moves, &spec, snap)
    };

    if o.bench > 0 {
        for mode in [Mode::Raw, Mode::Thumb] {
            let mut all = Vec::new();
            for k in 0..o.bench {
                let snap = if mode == Mode::Thumb && k == 0 {
                    o.snap.as_ref()
                } else {
                    None
                };
                all.extend(rotate(&mut assign, mode, &mut overlay, snap)?);
                std::thread::sleep(Duration::from_millis(200));
            }
            report(mode, &all, period);
        }
    } else {
        let (hk_rot, hk_mode, hk_quit) = (1, 2, 3);
        unsafe {
            RegisterHotKey(None, hk_rot, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32)?;
            RegisterHotKey(None, hk_mode, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_M.0 as u32)?;
            RegisterHotKey(None, hk_quit, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_Q.0 as u32)?;
        }
        println!("Ctrl+Alt+Space: rotate   Ctrl+Alt+M: toggle raw/thumb   Ctrl+Alt+Q: quit");
        let mut mode = Mode::Thumb;
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
            if msg.message != WM_HOTKEY {
                continue;
            }
            match msg.wParam.0 as i32 {
                1 => {
                    let iv = rotate(&mut assign, mode, &mut overlay, None)?;
                    report(mode, &iv, period);
                }
                2 => {
                    mode = if mode == Mode::Thumb { Mode::Raw } else { Mode::Thumb };
                    println!("mode: {mode:?}");
                }
                _ => break,
            }
        }
        unsafe {
            for id in [hk_rot, hk_mode, hk_quit] {
                let _ = UnregisterHotKey(None, id);
            }
        }
    }

    if test.is_none() {
        set_window_rects(&originals, false);
    }
    Ok(())
}

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Animate `moves`, returning frame intervals in ms.
fn animate(
    mode: Mode,
    overlay: &mut ThumbOverlay,
    moves: &[Move],
    spec: &AnimSpec,
    snap: Option<&PathBuf>,
) -> Result<Vec<f64>> {
    let mut iv = Vec::new();
    match mode {
        Mode::Raw => {
            let start = Instant::now();
            let mut last = start;
            loop {
                let (e, done) = spec.progress(ms_since(start));
                let items: Vec<(Win, Rect)> = moves.iter().map(|m| (m.win, Rect::lerp(&m.from, &m.to, e))).collect();
                set_window_rects(&items, false);
                wait_vblank();
                iv.push(ms_since(last));
                last = Instant::now();
                if done {
                    break;
                }
            }
        }
        Mode::Thumb => {
            let area = overlay.area();
            let me = overlay.hwnd();
            // Every visible window of the area, bottom to top.
            let scene: Vec<(Win, Rect, Rect)> = enum_windows()
                .into_iter()
                .rev()
                .filter(|w| *w != me && w.is_drawable() && !is_shell_class(&w.class()))
                .filter_map(|w| {
                    let r = w.window_rect();
                    if !r.intersects(&area) {
                        return None;
                    }
                    Some(match moves.iter().find(|m| m.win == w) {
                        Some(m) => (w, m.from, m.to),
                        None => (w, r, r),
                    })
                })
                .collect();
            overlay.begin(&scene.iter().map(|(w, f, _)| (*w, *f)).collect::<Vec<_>>(), &[])?;
            overlay.show();
            wait_vblank();
            // Relayout the real windows once, hidden behind the overlay.
            set_window_rects(&moves.iter().map(|m| (m.win, m.to)).collect::<Vec<_>>(), true);
            let start = Instant::now();
            let mut last = start;
            let mut snapped = snap.is_none();
            loop {
                let x = ms_since(start) / spec.duration_ms;
                let (e, done) = spec.progress(ms_since(start));
                for (i, (_, f, t)) in scene.iter().enumerate() {
                    overlay.set(i, Rect::lerp(f, t, e), 255, 255);
                }
                wait_vblank();
                iv.push(ms_since(last));
                last = Instant::now();
                if !snapped && x >= 0.35 {
                    snapped = true;
                    if let Some(p) = snap {
                        capture::screenshot_bmp(area, p)?;
                        info!("snapshot saved to {}", p.display());
                    }
                }
                if done {
                    break;
                }
            }
            wait_vblank();
            overlay.hide();
            overlay.end();
        }
    }
    Ok(iv)
}

fn report(mode: Mode, iv: &[f64], period: f64) {
    if iv.is_empty() {
        return;
    }
    let mut s = iv.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pct = |p: f64| s[((s.len() - 1) as f64 * p).round() as usize];
    let total: f64 = iv.iter().sum();
    let drops = iv.iter().filter(|&&x| x > period * 1.5).count();
    println!(
        "{:?}: {} frames, {:.1} fps, p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms, dropped {} ({:.1}%)",
        mode,
        iv.len(),
        iv.len() as f64 * 1000.0 / total,
        pct(0.5),
        pct(0.95),
        s[s.len() - 1],
        drops,
        drops as f64 * 100.0 / iv.len() as f64
    );
}
