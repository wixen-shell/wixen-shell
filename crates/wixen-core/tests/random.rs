//! Random actions on the window manager, in the order an application could send them: no panic, and
//! every window in one place, large enough. A failure prints the shortest sequence that still gives it.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use wixen_core::actions::parse;
use wixen_core::config::Overflow;
use wixen_core::geom::Rect;
use wixen_core::layout::{Gaps, Mode};
use wixen_core::wm::{AddPlace, MonitorArea, Wm};

/// As many again with other seeds: `RANDOM_RUNS=400000 cargo test --release -p wixen-core --test random`.
const RUNS: u64 = 10_000;

/// Xorshift: the same numbers on every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

#[rustfmt::skip]
const DISPATCHERS: &[&str] = &[
    "workspace +1", "workspace -1", "workspace previous", "workspace empty", "workspace e+1", "workspace +7",
    "movetoworkspace +1", "movetoworkspace -1", "movetoworkspace empty", "movetoworkspacesilent +1",
    "movetoworkspacesilent previous", "movefocus l", "movefocus r", "movefocus u", "movefocus d", "movewindow l",
    "movewindow r", "movewindow u", "swapwindow d", "togglefloating", "fullscreen", "focus", "pin", "layout",
    "layout floating", "layout scrolling", "layout master", "layout dwindle", "layout focus", "togglesplit",
    "resizeactive 80 0", "resizeactive -400 30", "focusmonitor +1", "focusmonitor l", "cyclenext", "cyclenext prev",
    "cyclefloating", "cyclefloating prev", "rotateworkspaces +1", "rotateworkspaces -1", "scrollcolumns +1",
    "scrollcolumns -1", "savesnapshot 1", "savesnapshot 2", "snapshot 1", "snapshot 2", "deletesnapshot 1",
];

/// A window is named by its rank among those open.
#[derive(Clone, Copy, Debug)]
enum Step {
    Open { floating: bool, focus: bool },
    Close(usize),
    Minimize(usize, bool),
    Focus(usize),
    Monitors(u64),
    Grab(usize),
    Drop { x: i32, y: i32, cancelled: bool },
    MinSize(usize, i32, i32),
    Send { window: usize, to: Option<usize> },
    Dispatch(&'static str),
}

fn step(r: &mut Rng) -> Step {
    let w = r.below(7) as usize;
    match r.below(20) {
        0..=3 => Step::Open {
            floating: r.below(5) == 0,
            focus: r.below(7) != 0,
        },
        4 => Step::Close(w),
        5 => Step::Minimize(w, true),
        6 => Step::Minimize(w, false),
        7 => Step::Focus(w),
        8 => Step::Monitors(r.below(4)),
        9 => Step::Grab(w),
        10 => Step::Drop {
            x: r.below(4000) as i32,
            y: r.below(1080) as i32,
            cancelled: r.below(3) == 0,
        },
        11 => Step::MinSize(w, r.below(2000) as i32, r.below(1000) as i32),
        12 => Step::Send {
            window: w,
            to: (r.below(3) != 0).then(|| r.below(5) as usize),
        },
        _ => Step::Dispatch(DISPATCHERS[r.below(DISPATCHERS.len() as u64) as usize]),
    }
}

fn monitors(which: u64) -> Vec<MonitorArea> {
    let area = |key, x, w, h| MonitorArea::new(key, Rect::new(x, 40, w, h - 40), Rect::new(x, 0, w, h));
    let (a, b) = (area("a", 0, 1920, 1080), area("b", 1920, 1920, 1080));
    match which {
        0 => vec![a],
        1 => vec![a, b],
        2 => vec![a, b, area("c", 3840, 1080, 1920)],
        _ => vec![b],
    }
}

fn play(wm: &mut Wm, s: Step, next: &mut u64) {
    let mut ids: Vec<u64> = wm.windows.keys().copied().collect();
    ids.sort();
    let held = ids.iter().copied().find(|w| wm.is_lifted(*w));
    // (Of window 0, never open, nothing is known.)
    let id = |rank: usize| ids.get(rank % ids.len().max(1)).copied().unwrap_or(0);
    match s {
        Step::Open { floating, focus } => {
            wm.add_window_at(*next, floating, Rect::new(100, 100, 600, 400), AddPlace::Focused, None);
            if focus {
                wm.on_focus(*next);
            }
            *next += 1;
        }
        Step::Close(w) => drop(wm.remove_window(id(w))),
        Step::Minimize(w, on) => drop(wm.set_minimized(id(w), on)),
        Step::Focus(w) => {
            if wm.windows.get(&id(w)).is_some_and(|s| !s.minimized) {
                wm.on_focus(id(w));
            }
        }
        Step::Monitors(which) => drop(wm.set_monitors(&monitors(which), 0)),
        Step::Grab(w) => {
            wm.begin_move(id(w));
            wm.drop_preview(id(w), 500, 500);
        }
        // (As `App::on_mouse_up` does.)
        Step::Drop { x, y, cancelled } => {
            if let Some(w) = held {
                if wm.windows[&w].floating {
                    wm.drop_floating(w, Rect::new(x, y, 500, 400));
                } else {
                    wm.end_move(w, x, y, cancelled);
                }
                assert!(!wm.is_lifted(w), "still held");
            }
        }
        Step::MinSize(w, x, y) => drop(wm.set_min_size(id(w), (x, y))),
        // (From the overview or a panel: the mouse holds nothing.)
        Step::Send { window, to } => {
            if held.is_none() {
                let all: Vec<_> = wm.workspaces.keys().copied().collect();
                wm.send_to_ws(id(window), to.map(|t| all[t % all.len()]), wm.focused_monitor);
            }
        }
        Step::Dispatch(text) => {
            let (name, args) = text.split_once(' ').unwrap_or((text, ""));
            if let Some(w) = wm.dispatch(&parse(name, args).unwrap()).focus {
                wm.on_focus(w);
            }
        }
    }
    wm.settle();
    wm.placements();
    wm.take_requests();
    wm.take_notices();
    // (The overview reads the hidden ones too.)
    for ws in wm.workspaces.keys().copied().collect::<Vec<_>>() {
        wm.ws_layout(ws);
        wm.ws_windows(ws);
    }
}

/// What is wrong in `wm`, if anything.
fn wrong(wm: &Wm) -> Option<&'static str> {
    for (id, ws) in &wm.workspaces {
        let channels = wm.monitors.iter().flat_map(|m| &m.channel).filter(|x| *x == id);
        if channels.count() != 1 || !wm.monitors[ws.monitor].channel.contains(id) {
            return Some("a workspace is not on one monitor");
        }
        if ws
            .fullscreen
            .is_some_and(|f| wm.windows.get(&f).is_none_or(|s| s.ws != *id))
        {
            return Some("a workspace has the fullscreen window of another one");
        }
        if ws.floating.iter().any(|w| !wm.windows.contains_key(w)) {
            return Some("a closed window still floats");
        }
    }
    if wm.monitors.iter().any(|m| !wm.workspaces.contains_key(&m.active_ws)) {
        return Some("a monitor shows a workspace that is gone");
    }
    if wm.focused.is_some_and(|f| !wm.windows.contains_key(&f)) {
        return Some("a closed window has the focus");
    }
    for (w, s) in wm.windows.iter().filter(|(w, s)| !s.minimized && !wm.is_lifted(**w)) {
        let tiled = wm.workspaces.iter().filter(|(_, x)| x.tree.contains(*w));
        let floats = wm.workspaces.iter().filter(|(_, x)| x.floating.contains(w));
        let (right, other) = if s.floating {
            (floats.collect::<Vec<_>>(), tiled.count())
        } else {
            (tiled.collect(), floats.count())
        };
        if other != 0 || right.len() != 1 || *right[0].0 != s.ws {
            return Some("a window is not in one place, its own");
        }
        if s.pinned && !wm.is_ws_visible(s.ws) {
            return Some("a pinned window is hidden");
        }
    }
    // (While a tile is held, its place is not free.)
    let held = wm.windows.keys().any(|w| wm.is_lifted(*w));
    for m in wm.monitors.iter().filter(|_| !held) {
        let ws = &wm.workspaces[&m.active_ws];
        let min = |w| wm.min_size(w).unwrap_or_default();
        if ws.focus.is_none() && !ws.free && !ws.tree.fits(m.work, wm.gaps, &min) {
            return Some("a tile shown is smaller than its minimum");
        }
    }
    None
}

/// Play `steps`: the first that goes wrong, and how.
fn run(seed: u64, steps: &[Step]) -> Option<(usize, String)> {
    let mut r = Rng(seed);
    let mut wm = Wm::new(&monitors(r.below(3)), Gaps { inner: 5, outer: 10 });
    wm.overflow = [Overflow::Float, Overflow::Workspace][r.below(2) as usize];
    wm.default_mode = Mode::ALL[r.below(Mode::ALL.len() as u64) as usize];
    let mut next = 1;
    steps.iter().enumerate().find_map(|(i, s)| {
        let played = catch_unwind(AssertUnwindSafe(|| play(&mut wm, *s, &mut next)));
        match played {
            Ok(()) => wrong(&wm).map(|e| (i, e.to_string())),
            Err(e) => Some((i, format!("panic: {:?}", e.downcast_ref::<String>()))),
        }
    })
}

#[test]
fn random_actions_leave_every_window_in_one_place() {
    let asked = std::env::var("RANDOM_RUNS").ok().and_then(|n| n.parse().ok());
    // (Nothing printed for each panic met while looking for the shortest sequence.)
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut found = BTreeMap::new();
    for n in 1..=asked.unwrap_or(RUNS) {
        let seed = n.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut r = Rng(seed);
        let mut steps: Vec<Step> = (0..5 + r.below(30)).map(|_| step(&mut r)).collect();
        let Some((last, error)) = run(seed, &steps) else {
            continue;
        };
        if found.contains_key(&error) {
            continue;
        }
        steps.truncate(last + 1);
        let mut i = 0;
        while i < steps.len() {
            let mut fewer = steps.clone();
            fewer.remove(i);
            if run(seed, &fewer).is_some_and(|(_, e)| e == error) {
                (steps, i) = (fewer, 0);
            } else {
                i += 1;
            }
        }
        found.insert(error, (seed, steps));
    }
    std::panic::set_hook(hook);
    assert!(found.is_empty(), "{found:#?}");
}
