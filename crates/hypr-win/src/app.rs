//! The window-manager daemon: OS events and keybinds in, animated placements out.

use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::{Context, Result};
use hypr_core::actions::{self, Action};
use hypr_core::anim::{AnimSpec, CubicBezier};
use hypr_core::geom::Rect;
use hypr_core::keys::default_binds;
use hypr_core::layout::Gaps;
use hypr_core::wm::{AddPlace, Effects, Placement, Wm};
use tracing::{debug, info, warn};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::compositor::{Animator, Move};
use crate::monitor::{self, Monitor};
use crate::win::{self, Win};
use crate::{capture, events, input, recovery, testwin};

pub struct Opts {
    /// Spawn N synthetic windows and manage only those.
    pub test: usize,
    pub heavy: bool,
    pub keys: bool,
    pub script: Option<String>,
    pub speed: f64,
}

pub enum Cmd {
    Action(Action),
    Quit,
}

const TEST_CLASS: &str = "HyprwinTestWin";

struct App {
    wm: Wm,
    mons: Vec<Monitor>,
    anim: Animator,
    only_test: bool,
    overlays: HashSet<Win>,
    /// Parked (hidden workspace) windows and their pre-park window rect.
    parked: HashMap<Win, Rect>,
    park_x: i32,
    exit: bool,
}

fn waker(tid: u32) -> impl Fn() + Send + Sync + Clone {
    move || unsafe {
        let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
    }
}

pub fn run(o: Opts) -> Result<()> {
    recovery::install();
    let mons = monitor::enumerate();
    if mons.is_empty() {
        anyhow::bail!("no monitor found");
    }
    for m in &mons {
        info!("monitor {} work={:?} {}Hz{}", m.device, m.work, m.refresh_hz, if m.primary { " (primary)" } else { "" });
    }
    recovery::rescue_offscreen(&mons);
    let primary = mons.iter().find(|m| m.primary).unwrap_or(&mons[0]).clone();
    let _test = if o.test > 0 { Some(testwin::spawn(o.test, o.heavy, primary.work)?) } else { None };

    let (tx, rx) = mpsc::channel::<Cmd>();
    let wake = waker(unsafe { GetCurrentThreadId() });
    if o.keys {
        input::set_binds(default_binds());
        let (tx, wake) = (tx.clone(), wake.clone());
        input::start(move |a| {
            let _ = tx.send(Cmd::Action(a));
            wake();
        })?;
        info!("keybinds active (Win+M to exit)");
    }
    if let Some(s) = o.script.clone() {
        let all = mons.iter().skip(1).fold(mons[0].rect, |a, m| {
            Rect::from_ltrb(a.x.min(m.rect.x), a.y.min(m.rect.y), a.right().max(m.rect.right()), a.bottom().max(m.rect.bottom()))
        });
        spawn_script(s, tx.clone(), wake.clone(), all);
    }

    let spec = AnimSpec::from_speed(o.speed, CubicBezier::HYPR_DEFAULT);
    let anim = Animator::new(&mons.iter().map(|m| m.work).collect::<Vec<_>>(), spec)?;
    let wm = Wm::new(&mons.iter().map(|m| (m.work, m.rect)).collect::<Vec<_>>(), Gaps::default());
    let park_x = mons.iter().map(|m| m.rect.right()).max().unwrap_or(0) + 200;
    let mut app = App {
        wm,
        overlays: anim.overlay_wins().into_iter().collect(),
        anim,
        mons,
        only_test: o.test > 0,
        parked: HashMap::new(),
        park_x,
        exit: false,
    };
    let _hooks = events::install();
    app.startup();
    app.run_loop(&rx);
    app.shutdown();
    Ok(())
}

impl App {
    fn summary(&self) -> String {
        let mons: Vec<String> = self.wm.monitors.iter().map(|m| m.active_ws.to_string()).collect();
        let mut wins: Vec<String> = self
            .wm
            .windows
            .iter()
            .map(|(id, s)| format!("{}@{}{}", Win::from_id(*id).title().replace("hyprwin test ", "t"), s.ws, if s.floating { "f" } else { "" }))
            .collect();
        wins.sort();
        format!(
            "state: monitors active=[{}] focused_mon={} focused={:?} wins=[{}] parked={}",
            mons.join(","),
            self.wm.focused_monitor,
            self.wm.focused.map(|f| Win::from_id(f).title()),
            wins.join(" "),
            self.parked.len()
        )
    }

    fn should_manage(&self, w: Win) -> bool {
        !self.overlays.contains(&w) && w.is_manageable() && (!self.only_test || w.class() == TEST_CLASS)
    }

    fn manage(&mut self, w: Win, place: AddPlace) -> bool {
        if w.is_maximized() {
            unsafe {
                let _ = ShowWindow(w.hwnd(), SW_RESTORE);
            }
        }
        // Fixed-size windows (dialogs, some utilities) cannot be tiled sensibly.
        let floating = !w.style().contains(WS_THICKFRAME);
        let added = self.wm.add_window(w.id(), floating, w.frame_rect(), place);
        if added {
            debug!("manage {:?} '{}' [{}] floating={}", w, w.title(), w.class(), floating);
        }
        added
    }

    fn startup(&mut self) {
        for w in win::enum_windows().into_iter().rev() {
            if self.should_manage(w) {
                self.manage(w, AddPlace::ByRect);
            }
        }
        info!("managing {} window(s)", self.wm.windows.len());
        match win::foreground().filter(|w| self.wm.is_managed(w.id())) {
            Some(fg) => {
                self.wm.on_focus(fg.id());
            }
            None => self.wm.focused_monitor = self.mons.iter().position(|m| m.primary).unwrap_or(0),
        }
        self.apply(true);
    }

    fn shutdown(&mut self) {
        self.anim.finish_now();
        recovery::restore_all();
        self.parked.clear();
        info!("bye");
    }

    fn run_loop(&mut self, rx: &Receiver<Cmd>) {
        let mut msg = MSG::default();
        loop {
            unsafe {
                if self.anim.active() {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if msg.message == WM_QUIT {
                            self.exit = true;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                } else {
                    let r = GetMessageW(&mut msg, None, 0, 0);
                    if r.0 <= 0 {
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            for (ev, w) in events::drain() {
                self.on_event(ev, w);
            }
            while let Ok(c) = rx.try_recv() {
                match c {
                    Cmd::Action(a) => {
                        let fx = self.wm.dispatch(&a);
                        debug!("dispatch {a:?} -> {fx:?}");
                        self.handle(fx);
                        debug!("{}", self.summary());
                    }
                    Cmd::Quit => self.exit = true,
                }
            }
            if self.exit {
                break;
            }
            self.anim.frame();
        }
    }

    fn on_event(&mut self, ev: u32, w: Win) {
        let id = w.id();
        let managed = self.wm.is_managed(id);
        match ev {
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => {
                if !managed && self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                    let mut fx = Effects { relayout: true, ..Default::default() };
                    fx.merge(self.wm.on_focus(id));
                    self.handle(fx);
                }
            }
            EVENT_OBJECT_DESTROY => {
                if managed {
                    let fx = self.wm.remove_window(id);
                    self.parked.remove(&w);
                    recovery::unpark(w);
                    self.handle(fx);
                }
            }
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                if managed && !self.parked.contains_key(&w) && !w.is_visible() || (managed && w.is_cloaked()) {
                    let fx = self.wm.remove_window(id);
                    self.handle(fx);
                }
            }
            EVENT_SYSTEM_MINIMIZESTART if managed => {
                let fx = self.wm.set_minimized(id, true);
                self.handle(fx);
            }
            EVENT_SYSTEM_MINIMIZEEND if managed => {
                let fx = self.wm.set_minimized(id, false);
                self.handle(fx);
            }
            EVENT_SYSTEM_FOREGROUND => {
                if managed {
                    let fx = self.wm.on_focus(id);
                    self.handle(fx);
                } else if self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                    let mut fx = self.wm.on_focus(id);
                    fx.relayout = true;
                    self.handle(fx);
                }
            }
            EVENT_SYSTEM_MOVESIZEEND if managed => {
                let floating = self.wm.windows.get(&id).is_some_and(|s| s.floating);
                if floating {
                    self.wm.set_float_rect(id, w.frame_rect());
                    return;
                }
                let (x, y) = win::cursor_pos();
                let mut fx = Effects { relayout: true, ..Default::default() };
                if let Some(t) = self.wm.tiled_at(x, y).filter(|t| *t != id) {
                    fx.merge(self.wm.swap_tiled(id, t));
                }
                self.handle(fx);
            }
            EVENT_OBJECT_LOCATIONCHANGE if managed && w.is_maximized() => {
                // No "maximize" in a tiler: turn it into Hyprland's fullscreen 1.
                unsafe {
                    let _ = ShowWindow(w.hwnd(), SW_RESTORE);
                }
                self.wm.on_focus(id);
                let fx = self.wm.dispatch(&Action::Fullscreen(1));
                self.handle(fx);
            }
            _ => {}
        }
    }

    fn handle(&mut self, mut fx: Effects) {
        for cmd in fx.exec.drain(..) {
            exec(&cmd);
        }
        if let Some(c) = fx.close {
            win::close_window(Win::from_id(c));
        }
        if fx.exit {
            self.exit = true;
        }
        if fx.reload {
            warn!("reload: config support arrives in M4");
        }
        if let Some(f) = fx.focus {
            let more = self.wm.on_focus(f);
            fx.relayout |= more.relayout;
        }
        if fx.relayout {
            self.apply(true);
        }
        // Focus after the relayout so the target is already on screen (unparked).
        if let Some(f) = fx.focus {
            win::focus_window(Win::from_id(f));
        }
    }

    /// Bring the real windows (and the overlay animation) in line with the WM state.
    fn apply(&mut self, animate: bool) {
        let mut moves = Vec::new();
        let mut hidden = HashSet::new();
        let mut parks = Vec::new();
        for (id, p) in self.wm.placements() {
            let w = Win::from_id(id);
            if !w.exists() {
                continue;
            }
            match p {
                Placement::Visible(frame) => {
                    let to = w.window_rect_for(frame);
                    let was_parked = self.parked.remove(&w).is_some();
                    if was_parked {
                        recovery::unpark(w);
                    }
                    let real = w.window_rect();
                    let shown = self.anim.displayed(w).unwrap_or(real);
                    if !was_parked && real == to && shown == to {
                        continue;
                    }
                    moves.push(Move { win: w, from: if was_parked { to } else { shown }, to });
                }
                Placement::Hidden => {
                    if let std::collections::hash_map::Entry::Vacant(e) = self.parked.entry(w) {
                        let r = w.window_rect();
                        e.insert(r);
                        recovery::park(w, r);
                        hidden.insert(w);
                        parks.push((w, self.park_x, r.y));
                    }
                }
            }
        }
        if moves.is_empty() && parks.is_empty() {
            return;
        }
        let real: Vec<(Win, Rect)> = moves.iter().map(|m| (m.win, m.to)).collect();
        let commit = || {
            win::set_window_rects(&real, true);
            win::move_windows(&parks);
        };
        if animate && self.anim.spec.enabled {
            if let Err(e) = self.anim.start(moves, &hidden, commit) {
                warn!("animation failed: {e:#}");
            }
        } else {
            commit();
        }
    }
}

fn exec(cmd: &str) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    info!("exec {cmd}");
    let r = std::process::Command::new("cmd")
        .raw_arg(format!("/C start \"\" {cmd}"))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    if let Err(e) = r {
        warn!("exec '{cmd}' failed: {e}");
    }
}

/// Test driver: `dispatcher arg; sleep MS; snap FILE.bmp; quit`.
fn spawn_script(script: String, tx: Sender<Cmd>, wake: impl Fn() + Send + 'static, snap_area: Rect) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        for item in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (head, rest) = item.split_once(' ').unwrap_or((item, ""));
            match head {
                "sleep" => std::thread::sleep(Duration::from_millis(rest.trim().parse().unwrap_or(500))),
                "snap" => {
                    let r = capture::screenshot_bmp(snap_area, std::path::Path::new(rest.trim()))
                        .with_context(|| format!("snap {rest}"));
                    match r {
                        Ok(()) => info!("snapshot {}", rest.trim()),
                        Err(e) => warn!("{e:#}"),
                    }
                }
                "quit" => {
                    let _ = tx.send(Cmd::Quit);
                    wake();
                    return;
                }
                _ => match actions::parse(head, rest) {
                    Ok(a) => {
                        info!("script: {item}");
                        let _ = tx.send(Cmd::Action(a));
                        wake();
                    }
                    Err(e) => warn!("script: {e}"),
                },
            }
        }
    });
}
