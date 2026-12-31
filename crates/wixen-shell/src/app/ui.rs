//! The launcher, the overview and the tray menu, as seen by the window manager: what they show and what they ask for.

use super::*;

/// How long a workspace stays shown with the dock's place free before the dock comes up on it.
const DOCK_EMPTY_DELAY: Duration = Duration::from_millis(300);
/// On an edge with another monitor past it, the mouse rests this long, this near (DIPs), to call
/// the dock: on its way to that monitor, it does not.
const DOCK_EDGE_DELAY: Duration = Duration::from_millis(150);
const DOCK_EDGE: f32 = 6.0;
/// How long a monitor keeps the focus before the dock follows it there: not on one the mouse only
/// goes through.
const DOCK_FOLLOW_DELAY: Duration = Duration::from_millis(150);

/// Which of the monitors `rects` the point is on, how far from its edge `side`, and whether
/// another one is past that edge there.
fn edge_distance(rects: &[Rect], side: DockSide, (x, y): (i32, i32)) -> Option<(usize, i32, bool)> {
    let m = rects.iter().position(|r| r.contains(x, y))?;
    let r = rects[m];
    let (far, past) = match side {
        DockSide::Bottom => (r.bottom() - 1 - y, (x, r.bottom())),
        DockSide::Left => (x - r.x, (r.x - 1, y)),
        DockSide::Right => (r.right() - 1 - x, (r.right(), y)),
    };
    Some((m, far, rects.iter().any(|o| o.contains(past.0, past.1))))
}

/// What the dock's running marks follow: the managed windows it counts (and their monitors), the
/// focused one, the pins, the windows asking for attention, the monitor of the dock that comes
/// and goes.
pub(super) type DockRunning = (
    Vec<(u64, Option<usize>)>,
    Option<u64>,
    Vec<Vec<String>>,
    Vec<Win>,
    Option<usize>,
);

/// A managed window as the dock sees it.
struct WinApp {
    id: u64,
    /// Executable name, lowercase (empty if access is denied).
    exe: String,
    app_id: Option<String>,
    /// Its AppUserModelID is set on the window itself, not only its process's.
    declared: bool,
}

impl WinApp {
    /// It belongs to the dock application of `ids` (an AppUserModelID or a shortcut, then the
    /// AppUserModelIDs attached to it), whose executable is `exe` when known. A window naming
    /// its own application goes only to that application's pin, as on the taskbar (a web app,
    /// not its browser).
    fn is(&self, ids: &[String], exe: Option<&str>) -> bool {
        let named = self
            .app_id
            .as_deref()
            .is_some_and(|a| ids.iter().any(|i| i.eq_ignore_ascii_case(a)));
        named || (!self.declared && exe == Some(self.exe.as_str()))
    }
}

/// The executable name of `path`, lowercase (`C:\...\Code.exe` → `code`).
fn exe_of(path: &str) -> Option<String> {
    Some(
        std::path::Path::new(path.trim_matches('"'))
            .file_stem()?
            .to_string_lossy()
            .to_lowercase(),
    )
}

/// The dock applications' executable names (lowercase), when known: from the application's
/// shortcut, or the id itself when it is an executable (a running application without one).
/// Not for Store apps.
/// shortcut: an application started through a launcher exe (Squirrel's Update.exe) never
/// matches its windows; match the AppUserModelID if such pins matter.
fn pin_exes(apps: &[launcher::App], ids: &[String]) -> Vec<Option<String>> {
    ids.iter()
        .map(|id| match apps.iter().find(|a| &a.id == id) {
            Some(a) => exe_of(a.target.as_deref()?),
            None => id.to_lowercase().ends_with(".exe").then(|| exe_of(id)).flatten(),
        })
        .collect()
}

/// The name of `w`'s application: the launcher's entry for its AppUserModelID or its executable,
/// else the executable's, else (none readable, or the host of the UWP windows) its title.
pub(super) fn app_name(w: Win) -> String {
    let apps = launcher::app_list();
    let (id, stem) = (w.app_id(), w.exe_stem());
    let exe = stem.to_lowercase();
    let app = apps
        .iter()
        .find(|a| id.as_ref().is_some_and(|id| a.id.eq_ignore_ascii_case(id)))
        .or_else(|| {
            apps.iter()
                .find(|a| a.target.as_deref().and_then(exe_of).as_ref() == Some(&exe))
        });
    match app {
        Some(a) => a.name.clone(),
        None if exe.is_empty() || exe == "applicationframehost" => w.title(),
        None => stem,
    }
}

/// Icon of minimized window `w` in the bar: the dock pin its own AppUserModelID belongs to (a web
/// app attached to one), else its executable's.
pub(super) fn min_icon(w: Win) -> String {
    w.window_app_id()
        .and_then(|a| {
            dock::pins()
                .into_iter()
                .find(|p| dock::pin_ids(p).iter().any(|i| i.eq_ignore_ascii_case(&a)))
        })
        .map(|p| launcher::parsing_name(&p))
        .unwrap_or_else(|| w.exe_path())
}

/// The application that has the focus is fullscreen on `m` (game, video).
fn app_fullscreen(m: &Monitor) -> bool {
    win::foreground().is_some_and(|f| {
        let r = f.window_rect();
        f.covers_monitor_fullscreen()
            && m.rect.contains(r.x + r.w / 2, r.y + r.h / 2)
            && f.pid() != std::process::id()
            && !win::is_shell_class(&f.class())
    })
}

impl App {
    pub(super) fn open_launcher(&mut self, initial: String) {
        // On the monitor under the mouse (follow_mouse), which becomes the focused one: what is
        // launched opens there, Tab lists its workspaces.
        if self.cfg.follow_mouse {
            let (x, y) = win::cursor_pos();
            if let Some(m) = self.wm.monitors.iter().position(|m| m.full.contains(x, y)) {
                self.wm.focused_monitor = m;
            }
        }
        let m = self.wm.focused_monitor.min(self.mons.len().saturating_sub(1));
        let Some(mon) = self.mons.get(m) else { return };
        let several = self.mons.len() > 1;
        // Most recently used first (z-order). Also the windows minimized before Wixen-Shell started,
        // which it does not manage until they are restored: with the taskbar hidden, the
        // launcher is the way back to them.
        let windows = win::enum_windows()
            .into_iter()
            .filter_map(|w| {
                let Some(s) = self.wm.windows.get(&w.id()) else {
                    let unmanaged_minimized = w.is_minimized() && w.is_app_window() && !self.only_test;
                    return unmanaged_minimized.then(|| launcher::items::WinInfo {
                        id: w.id(),
                        title: w.title(),
                        exe_path: w.exe_path(),
                        place: tr().minimized.into(),
                        minimized: true,
                        managed: false,
                    });
                };
                let (mi, idx, _) = self.wm.ws_position(s.ws)?;
                let place = if several {
                    (tr().monitor_workspace)(mi + 1, idx)
                } else {
                    (tr().workspace_n)(idx)
                };
                Some(launcher::items::WinInfo {
                    id: w.id(),
                    title: w.title(),
                    exe_path: w.exe_path(),
                    place,
                    minimized: s.minimized,
                    managed: true,
                })
            })
            .collect();
        let workspaces = self.wm.monitors.get(m).map(|x| x.channel.len()).unwrap_or(1);
        // (Open already, it closes.)
        let dock = if launcher::is_open() {
            None
        } else {
            self.launcher_dock(m)
        };
        launcher::open(launcher::OpenCtx {
            dock,
            initial,
            windows,
            work: dock::widen(&mon.key, mon.work),
            dpi: mon.dpi,
            bar: self.cfg.bar.clone(),
            cfg: self.cfg.launcher.clone(),
            binds: self.cfg.binds.clone(),
            workspaces,
        });
    }

    /// The dock the launcher comes out of on monitor `m` (`launcher:joined_dock`), brought there if
    /// it is out of sight. None where there is none: it is always on another monitor, or a window is
    /// fullscreen there.
    fn launcher_dock(&self, m: usize) -> Option<windows::Win32::Foundation::HWND> {
        let mon = self.mons.get(m)?;
        let empty = dock::pins().is_empty() && self.wm.windows.is_empty();
        if !self.cfg.launcher.joined_dock || self.classic || taskbar::is_peeking() || empty {
            return None;
        }
        if self.fullscreen_on(m) || self.bars.app_fullscreen(&mon.key) || app_fullscreen(mon) {
            return None;
        }
        // (It stays from then on: `dock_target`.)
        let roams = self.cfg.dock_visible == DockVisible::Off;
        dock::invite(&mon.key, roams.then(|| (mon.work, mon.dpi, self.dock_look())))
    }

    /// The workspace shown on monitor `m` has a window fullscreen.
    fn fullscreen_on(&self, m: usize) -> bool {
        self.wm
            .monitors
            .get(m)
            .and_then(|ms| self.wm.workspaces.get(&ms.active_ws))
            .is_some_and(|w| w.fullscreen.is_some())
    }

    /// Carry out what was chosen in the launcher.
    pub(super) fn on_launch(&mut self, l: launcher::Launch) {
        use launcher::items::Do;
        debug!("launcher: {l:?}");
        let ws = l.ws.map(|c| match c {
            launcher::WsChoice::Index(i) => WsTarget::Index(i),
            launcher::WsChoice::New => WsTarget::Empty,
        });
        // A window is focused first, then sent to the chosen workspace; the launcher hides
        // only once it is no longer the active window.
        if let Do::Window(id) = l.act {
            if self.wm.is_managed(id) {
                self.handle(Effects {
                    focus: Some(id),
                    ..Default::default()
                });
                if let Some(t) = ws {
                    self.dispatch(Action::MoveToWorkspace(t), None);
                }
                self.warp_cursor_to(id);
            } else {
                win::focus_window(Win::from_id(id));
            }
            launcher::hide();
            return;
        }
        self.key_launch = None;
        // Anything launched opens on the chosen workspace: show it first.
        if let Some(t) = ws {
            self.dispatch(Action::Workspace(t), None);
        }
        let run = |cmd: &str| {
            if let Err(e) = autostart::launch(cmd) {
                warn!("launcher: '{cmd}' failed: {e:#}");
            }
        };
        let quote = |s: &str| format!("\"{}\"", s.trim_matches('"'));
        match l.act {
            Do::App { id, target } => {
                if l.reveal {
                    if let Some(t) = &target {
                        run(&format!("explorer.exe /select,{}", quote(t)));
                        return;
                    }
                }
                let parsing = launcher::parsing_name(&id);
                if l.admin {
                    // Store apps have no file: their `shell:AppsFolder\…` name takes "runas" too.
                    shell_runas(target.as_deref().unwrap_or(&parsing), "");
                } else {
                    run(&quote(&parsing));
                }
            }
            Do::Shell(cmd) => {
                if l.admin {
                    shell_runas("cmd.exe", &format!("/C start \"\" {cmd}"));
                } else {
                    run(&cmd);
                }
            }
            Do::Open(target) => {
                // Not exists(): a path on an offline server would block for the network timeout.
                if l.reveal && std::path::Path::new(&target).is_absolute() {
                    run(&format!("explorer.exe /select,{}", quote(&target)));
                } else {
                    run(&quote(&target));
                }
            }
            Do::Action(a) => self.dispatch(a, None),
            Do::OpenConfig => tray::open_file(&self.config_path.clone().unwrap_or_else(conf::default_path)),
            Do::OpenLog => tray::open_file(
                &self
                    .config_path
                    .clone()
                    .unwrap_or_else(conf::default_path)
                    .with_file_name("wixen-shell.log"),
            ),
            Do::System(s) => s.run(),
            Do::Share(ip) => {
                let m = self.wm.focused_monitor.min(self.mons.len() - 1);
                crate::sys::share::share(ip, self.mons[m].rect, self.cfg.share_fps);
            }
            Do::StopShare => crate::sys::share::stop(),
            Do::Window(_) | Do::Copy(_) | Do::Complete(_) => {}
        }
    }

    // ── Dock ─────────────────────────────────────────────────────────────────────────────────

    /// Show the docks where they are wanted, or hide them.
    pub(super) fn update_dock(&mut self) {
        if self.place_docks() {
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
        }
    }

    /// As `update_dock`, the windows left to the next layout. Returns whether they have to move.
    pub(super) fn place_docks(&mut self) -> bool {
        let numbers = self.dock_hint.is_some_and(|t| t.elapsed() >= input::HINT_DELAY);
        dock::set_numbers(numbers);
        dock::set_buttons(
            self.cfg
                .dock_buttons
                .iter()
                .map(|b| (b.label.clone(), b.icon.clone()))
                .collect(),
        );
        self.dock_on = match self.cfg.dock_visible {
            DockVisible::Active => self.dock_follow(),
            _ => None,
        };
        let fixed = self.fixed_docks();
        let bands = self.bands();
        let kept = dock::set_fixed(&fixed, self.dock_look()) && !self.classic;
        if kept {
            // The docks always shown keep their band from the windows: work areas changed.
            self.follow_bands(&bands);
            self.dock_running = None;
        }
        self.dock_mon = match self.cfg.dock_visible {
            DockVisible::Off => self.dock_target(),
            _ => None,
        };
        match self.dock_mon.and_then(|m| self.mons.get(m)) {
            Some(mon) => dock::show(&mon.key, mon.work, mon.dpi, self.dock_look()),
            None => dock::hide(),
        }
        if self.dock_mon.is_some() || !fixed.is_empty() {
            self.update_dock_running();
        }
        if kept {
            // Before the windows start to move: a new dock takes longer to draw than a frame.
            dock::paint_now();
        }
        // Nothing else wakes the loop when a wait ends: a timer does, while one runs.
        let waiting = (self.dock_hint.is_some() && (!numbers || self.anim.active()))
            || self.dock_next.is_some()
            || self
                .dock_empty
                .is_some_and(|(_, t)| t.elapsed() < DOCK_EMPTY_DELAY || self.anim.active())
            || self.dock_edge.is_some_and(|(_, t)| t.elapsed() < DOCK_EDGE_DELAY);
        if !waiting {
            stop_timer(&mut self.dock_timer);
        } else if self.dock_timer == 0 {
            // SAFETY: a thread timer without callback; it only wakes the loop.
            self.dock_timer = unsafe { SetTimer(None, 0, 50, None) };
        }
        kept
    }

    /// How the docks look (`dock:...`).
    fn dock_look(&self) -> dock::Look<'_> {
        dock::Look {
            side: self.cfg.dock_side,
            icon: self.cfg.dock_size,
            extend: self.cfg.dock_extend,
            per_monitor: self.cfg.dock_per_monitor,
            bar: &self.cfg.bar,
            glass: self.cfg.dock_glass,
        }
    }

    /// The monitor of the dock that follows the focus: the one that has it, once it has kept it
    /// for a moment and what moves has landed. The dock stays where it is under the mouse, as
    /// long as its applications' windows show, and while a window is moved.
    fn dock_follow(&mut self) -> Option<usize> {
        let next = self.dock_next.take();
        let focused = Some(self.wm.focused_monitor).filter(|&m| m < self.mons.len())?;
        let Some(on) = self.dock_on.filter(|&m| m < self.mons.len() && m != focused) else {
            return Some(focused);
        };
        let (x, y) = win::cursor_pos();
        if self.drag.is_some()
            || self.ws_drag.is_some()
            || overview::is_open()
            || crate::ui::peek::view_area().is_some()
            || dock::hot_area()
                .into_iter()
                .chain(crate::ui::peek::area())
                .any(|r| r.contains(x, y))
        {
            return Some(on);
        }
        let since = next.filter(|n| n.0 == focused).map_or_else(Instant::now, |n| n.1);
        if since.elapsed() >= DOCK_FOLLOW_DELAY && !self.anim.active() {
            return Some(focused);
        }
        self.dock_next = Some((focused, since));
        Some(on)
    }

    /// The docks always shown (`dock:always_visible`): on the main monitor, the one that has the
    /// focus or each one, out of sight under a fullscreen window. None while Windows' taskbar shows.
    fn fixed_docks(&self) -> Vec<dock::Fixed> {
        if self.classic || !self.bars_allowed || taskbar::is_peeking() {
            return Vec::new();
        }
        // The shell is not told of the band of a dock that goes from one monitor to another.
        let private = self.cfg.dock_visible == DockVisible::Active && self.mons.len() > 1;
        self.mons
            .iter()
            .enumerate()
            .filter(|(i, m)| match self.cfg.dock_visible {
                DockVisible::Off => false,
                DockVisible::Primary => m.primary,
                DockVisible::Active => self.dock_on == Some(*i),
                DockVisible::All => true,
            })
            .map(|(i, m)| dock::Fixed {
                key: m.key.clone(),
                rect: m.rect,
                work: m.work,
                dpi: m.dpi,
                private,
                hidden: self.fullscreen_on(i)
                    // (Nor does it say when an application is: it tells the bar.)
                    || (private && (self.bars.app_fullscreen(&m.key) || app_fullscreen(m))),
            })
            .collect()
    }

    /// The monitor whose edge the mouse calls the dock from: it touches the edge the dock is at.
    /// With another monitor past it, the mouse does not stop there: it must rest by the edge a
    /// moment (never at the bottom: the cursor goes through).
    fn dock_called(&mut self, (x, y): (i32, i32)) -> Option<usize> {
        let since = self.dock_edge.take();
        let rects: Vec<Rect> = self.mons.iter().map(|m| m.rect).collect();
        let (m, far, shared) = edge_distance(&rects, self.cfg.dock_side, (x, y))?;
        if !shared {
            return (far == 0).then_some(m);
        }
        let near = (DOCK_EDGE * self.mons[m].dpi as f32 / 96.0) as i32;
        if self.cfg.dock_side == DockSide::Bottom || far >= near {
            return None;
        }
        let since = since.filter(|s| s.0 == m).map_or_else(Instant::now, |s| s.1);
        self.dock_edge = Some((m, since));
        (since.elapsed() >= DOCK_EDGE_DELAY).then_some(m)
    }

    /// The monitor the dock belongs on: the focused one while its numbers show, the one whose
    /// edge calls it (`dock_called`; unless a window is fullscreen there), the one it is on
    /// while the mouse stays over it, or the focused one when no window of its workspace has
    /// covered the dock's place for a moment; the view's while it is open. While a window is
    /// moved or resized, only the last rule but one holds, with the window where it is now.
    fn dock_target(&mut self) -> Option<usize> {
        let dragged = self.drag.map(|d| d.win);
        if self.classic
            || taskbar::is_peeking()
            || overview::is_open()
            || self.ws_drag.is_some()
            // (Without pins it still shows the applications with windows.)
            || (dock::pins().is_empty() && self.wm.windows.is_empty())
        {
            return None;
        }
        // The launcher out of it keeps it on its monitor.
        if let Some(key) = launcher::joined_to().and_then(dock::monitor_of) {
            return self.mons.iter().position(|m| m.key == key);
        }
        // The view of an application's windows keeps it on its monitor, its icon marked.
        if let Some(r) = crate::ui::peek::view_area() {
            let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
            return self.mons.iter().position(|m| m.rect.contains(cx, cy));
        }
        let focused = Some(self.wm.focused_monitor).filter(|&m| m < self.mons.len());
        // (While dragging, the window dragged decides even with the modifiers held. And once the
        // windows are in place: getting ready meanwhile, the dock took images from them.)
        let hint = self.dock_hint.is_some_and(|t| t.elapsed() >= input::HINT_DELAY);
        if dragged.is_none() && hint && (!self.anim.active() || self.dock_mon == focused) {
            return focused;
        }
        let (x, y) = win::cursor_pos();
        let edge = self.dock_called((x, y));
        let active = |m: usize| self.wm.monitors.get(m).map(|ms| ms.active_ws);
        // (Not while dragging: the mouse there carries a window, it does not call the dock.)
        if let Some(m) = edge.filter(|&m| !self.fullscreen_on(m) && dragged.is_none()) {
            return Some(m);
        }
        if dragged.is_none()
            && dock::hot_area()
                .into_iter()
                .chain(crate::ui::peek::area())
                .any(|r| r.contains(x, y))
        {
            return self.dock_mon;
        }
        // While dragging, the focus stays put: the dock follows the mouse's monitor instead.
        let m = match dragged {
            Some(_) => self.mons.iter().position(|mon| mon.rect.contains(x, y)).or(focused)?,
            None => focused?,
        };
        let ws = active(m)?;
        let mon = self.mons.get(m)?;
        let spot = dock::spot(mon.work, mon.dpi, self.dock_look());
        // A window where it goes (its frame as laid out, or as dragged: wherever it is carried)
        // leaves it no room.
        let covered = self.wm.windows.iter().any(|(id, s)| {
            let (r, here) = match dragged.filter(|w| w.id() == *id) {
                Some(w) => (w.frame_rect(), true),
                None => (self.wm.last_rect(*id).unwrap_or(s.float_rect), s.ws == ws),
            };
            here && !s.minimized && !r.intersection(&spot).is_empty()
        });
        if covered {
            self.dock_empty = None;
            return None;
        }
        // A workspace only passed through (wheel, switch animation) does not bring it up.
        if self.dock_empty.is_none_or(|(w, _)| w != ws) {
            self.dock_empty = Some((ws, Instant::now()));
        }
        // Nor does one still sliding in: loading the dock's icons would freeze it on the way. (A
        // window dragged is an animation too, but one that lasts.)
        let landed = dragged.is_some() || !self.anim.active();
        let settled = landed && self.dock_empty.is_some_and(|(_, t)| t.elapsed() >= DOCK_EMPTY_DELAY);
        (settled || self.dock_mon == Some(m)).then_some(m)
    }

    /// Marks the pinned applications that have windows on the dock, and lists the other
    /// applications with windows after them: again when the windows, the focus or the pins
    /// change, and every few seconds (the application index loads late).
    fn update_dock_running(&mut self) {
        let mut ids: Vec<_> = self
            .wm
            .windows
            .keys()
            .copied()
            .filter(|&id| !self.closing(id))
            // (The windows pinned to every workspace only with `dock:pinned_windows`.)
            .filter(|id| self.cfg.dock_pinned_windows || self.wm.windows.get(id).is_none_or(|s| !s.pinned))
            .map(|id| (id, self.win_monitor(Win::from_id(id))))
            .collect();
        ids.sort_unstable();
        let pins: Vec<Vec<String>> = dock::pins().iter().map(|p| dock::pin_ids(p)).collect();
        let key = (ids, self.wm.focused, pins, self.urgent.clone(), self.dock_mon);
        if self
            .dock_running
            .as_ref()
            .is_some_and(|(k, at)| *k == key && at.elapsed() < Duration::from_secs(3))
        {
            return;
        }
        let apps = launcher::app_list();
        let windows: Vec<WinApp> = self
            .window_apps()
            .into_iter()
            .filter(|w| key.0.iter().any(|k| k.0 == w.id))
            .collect();
        let mark = |ids: Vec<u64>| dock::Running {
            mark: if ids.iter().any(|w| self.urgent.contains(&Win::from_id(*w))) {
                dock::Mark::Urgent
            } else if ids.iter().any(|w| Some(*w) == self.wm.focused) {
                dock::Mark::Focused
            } else {
                dock::Mark::Open
            },
            windows: ids,
        };
        let mut running: HashMap<String, dock::Running> = HashMap::new();
        let mut taken: HashSet<u64> = HashSet::new();
        let pinned: Vec<String> = key.2.iter().map(|p| p[0].clone()).collect();
        for ((id, ids), exe) in pinned.iter().zip(&key.2).zip(pin_exes(&apps, &pinned)) {
            let mine: Vec<u64> = windows
                .iter()
                .filter(|w| w.is(ids, exe.as_deref()))
                .map(|w| w.id)
                .collect();
            if !mine.is_empty() {
                taken.extend(&mine);
                running.insert(id.clone(), mark(mine));
            }
        }
        // The other windows by application, in the order of their first window: the launcher's
        // entry for their AppUserModelID or executable, else the executable itself (its icon,
        // launched as is).
        let mut others: Vec<(String, String, Vec<u64>)> = Vec::new();
        for w in windows.iter().filter(|w| !taken.contains(&w.id) && !w.exe.is_empty()) {
            let app = w
                .app_id
                .as_ref()
                .and_then(|a| apps.iter().find(|app| app.id.eq_ignore_ascii_case(a)))
                .or_else(|| {
                    // (Not a pin that turned it down: listed by its executable then, to attach.)
                    apps.iter().find(|a| {
                        a.target.as_deref().and_then(exe_of).as_ref() == Some(&w.exe)
                            && !(w.declared && pinned.contains(&a.id))
                    })
                });
            let (id, name) = match app {
                Some(a) => (a.id.clone(), a.name.clone()),
                // shortcut: a UWP window unknown to the index has nothing to show it with.
                None if w.exe == "applicationframehost" => continue,
                None => {
                    let win = Win::from_id(w.id);
                    (win.exe_path(), win.exe_stem())
                }
            };
            match others.iter_mut().find(|o| o.0 == id) {
                Some(o) => o.2.push(w.id),
                None => others.push((id, name, vec![w.id])),
            }
        }
        for (id, _, ids) in &others {
            running.insert(id.clone(), mark(ids.clone()));
        }
        // By monitor (`dock:per_monitor`, but for a single dock on the main monitor): those with
        // a window on the dock's monitor.
        let per_monitor = self.cfg.dock_per_monitor && self.cfg.dock_visible != DockVisible::Primary;
        let on: HashMap<u64, &str> = key
            .0
            .iter()
            .filter_map(|&(w, m)| Some((w, self.mons.get(m?)?.key.as_str())))
            .collect();
        dock::set_running(running, |mon: &str| {
            others
                .iter()
                .filter(|o| !per_monitor || o.2.iter().any(|w| on.get(w) == Some(&mon)))
                .map(|o| (o.0.clone(), o.1.clone()))
                .collect()
        });
        self.dock_running = Some((key, Instant::now()));
    }

    /// The managed windows, in a stable order (to cycle through), with their application.
    fn window_apps(&self) -> Vec<WinApp> {
        let mut ids: Vec<u64> = self
            .wm
            .windows
            .keys()
            .copied()
            .filter(|&id| !self.closing(id))
            .collect();
        ids.sort_unstable();
        ids.into_iter()
            .map(|id| {
                let w = Win::from_id(id);
                WinApp {
                    id,
                    exe: w.exe_stem().to_lowercase(),
                    app_id: w.app_id(),
                    declared: w.window_app_id().is_some(),
                }
            })
            .collect()
    }

    /// Dock application `id`'s managed windows, in a stable order.
    pub(super) fn pinned_windows(&self, id: &str) -> Vec<u64> {
        let exe = pin_exes(&launcher::app_list(), &[id.to_string()]).pop().flatten();
        let ids = dock::pin_ids(id);
        self.window_apps()
            .into_iter()
            .filter(|w| w.is(&ids, exe.as_deref()))
            .map(|w| w.id)
            .collect()
    }

    /// A pinned dock icon was clicked, its `dock N` key pressed, or "+" (or "New
    /// window") picked: a new window or instance of the application, on the dock's monitor. A
    /// single-instance application shows its window instead, followed to its workspace
    /// (`dock_launch`). Its windows are picked in its view (`ui::peek`).
    pub(super) fn launch_pinned(&mut self, id: &str, by_key: bool, mon: Option<usize>) {
        // By key, all its windows minimized: the most recent one comes back (animated), as from
        // the bar.
        let mine = self.pinned_windows(id);
        if by_key
            && mine.iter().all(|w| Win::from_id(*w).is_minimized())
            && mine.first().is_some_and(|w| self.restore_animated(Win::from_id(*w)))
        {
            return;
        }
        let exe = pin_exes(&launcher::app_list(), &[id.to_string()]).pop().flatten();
        dock::pulse(id);
        if let Some(m) = mon.or(self.dock_mon) {
            self.wm.focused_monitor = m;
        }
        self.dock_launch = Some((id.to_string(), exe, Instant::now(), mine));
        self.key_launch = by_key.then(Instant::now);
        // Wixen-Shell got the click or key: let the application bring its existing window to the
        // front (else Windows only flashes it, and there is nothing to follow).
        // SAFETY: no pointers.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        // Explorer's AppUserModelID only brings its open window back: its program opens a new one.
        match id.eq_ignore_ascii_case("Microsoft.Windows.Explorer") {
            true => exec("explorer.exe"),
            false => exec(&format!("\"{}\"", launcher::parsing_name(id))),
        }
    }

    /// `appview`: the view of the focused window's application's windows, on its monitor; or,
    /// open, close it.
    pub(super) fn app_view(&mut self) {
        // (Kept current only while the dock shows: a window opened since would be unknown.)
        self.update_dock_running();
        let focused = self.wm.focused.or_else(|| win::foreground().map(|w| w.id()));
        let Some((f, (id, windows))) = focused.and_then(|f| Some((f, dock::app_of(f)?))) else {
            return;
        };
        let m = self.win_monitor(Win::from_id(f)).unwrap_or(self.wm.focused_monitor);
        let Some(mon) = self.mons.get(m) else { return };
        let plus = !dock::is_single(&id);
        crate::ui::peek::toggle_view(&id, &windows, mon.work, &self.cfg.bar, mon.dpi, plus);
    }

    // ── Windows asking for attention ─────────────────────────────────────────────────────────

    /// `w` flashes to ask for attention.
    pub(super) fn on_flash(&mut self, w: Win, managed: bool) {
        // (Windows sends it again at each blink.)
        if self.urgent.contains(&w) || win::foreground() == Some(w) || !(managed || w.is_app_window()) {
            return;
        }
        self.ask_attention(w);
    }

    /// `w` is marked in the bar until it gets the focus and, when it cannot be seen (another
    /// workspace, minimized), shown in a corner of the focused monitor.
    pub(super) fn ask_attention(&mut self, w: Win) {
        debug!("{:?} '{}' asks for attention", w, w.title());
        // (Marked already: another link, its popup is shown again.)
        if !self.urgent.contains(&w) {
            self.urgent.push(w);
        }
        let hidden = w.is_minimized()
            || self
                .wm
                .windows
                .get(&w.id())
                .is_some_and(|s| !self.wm.is_ws_visible(s.ws));
        if let (true, Some(corner), Some(mon)) = (hidden, self.cfg.urgent_popup, self.mons.get(self.wm.focused_monitor))
        {
            crate::ui::alert::show(w, mon.work, corner);
        }
        self.update_bars();
    }

    /// `w` got the focus or went away: it no longer asks for attention.
    pub(super) fn clear_urgent(&mut self, w: Win) {
        if let Some(i) = self.urgent.iter().position(|u| *u == w) {
            self.urgent.remove(i);
            crate::ui::alert::dismiss(w);
            self.update_bars();
        }
    }

    /// Go to `w` (its popup was clicked), or to the window that last asked for attention
    /// (`focusurgent`): its workspace is shown, it gets the focus (restored if minimized).
    pub(super) fn focus_urgent(&mut self, w: Option<Win>) {
        let Some(w) = w.or_else(|| self.urgent.last().copied()).filter(|w| w.exists()) else {
            return;
        };
        let id = w.id();
        // Minimized: restored as from its bar icon, on the monitor its workspace follows (a pinned
        // one is on the focused monitor's bar), so the cursor warp below goes to where it comes back.
        if self.restore_animated(w) {
            self.warp_cursor_to(id);
        } else if self.wm.is_managed(id) {
            let fx = self.wm.on_focus(id);
            self.handle(Effects { focus: Some(id), ..fx });
            self.warp_cursor_to(id);
        } else {
            win::focus_window(w);
        }
    }

    // ── Overview ─────────────────────────────────────────────────────────────────────────────

    /// The workspaces of monitor `m` as the overview shows them.
    pub(super) fn overview_model(&self, m: usize) -> Option<overview::Model> {
        let mon = self.mons.get(m)?;
        let ms = self.wm.monitors.get(m)?;
        // The overview covers the work area (and a floating bar's gap): the bar and the taskbar
        // stay on screen. A fullscreen window (over the bar) is shown within it.
        let area = mon.work;
        let workspaces = ms
            .channel
            .iter()
            .map(|ws| overview::WsModel {
                id: *ws,
                windows: self
                    .wm
                    .ws_layout(*ws)
                    .into_iter()
                    .filter(|(w, _)| Win::from_id(*w).exists() && !self.closing(*w))
                    .map(|(w, r)| {
                        let inside = r.intersection(&area);
                        (w, if inside.is_empty() { r } else { inside })
                    })
                    .collect(),
                empty: !self.wm.windows.values().any(|s| s.ws == *ws),
            })
            .collect();
        Some(overview::Model {
            monitor: m,
            area: dock::widen(&mon.key, self.cover(mon)),
            content: area,
            dpi: mon.dpi,
            active: ms.channel.iter().position(|x| *x == ms.active_ws).unwrap_or(0),
            workspaces,
        })
    }

    pub(super) fn overview_style(&self) -> overview::Style {
        overview::Style {
            bar: self.cfg.bar.clone(),
            glass: self.cfg.overview_glass,
            spec: self.cfg.ws_anim,
        }
    }

    /// Set the overview up ahead of its first use (on the main monitor).
    pub(super) fn prewarm_overview(&self) {
        let primary = self.mons.iter().position(|m| m.primary).unwrap_or(0);
        if let Some(model) = self.overview_model(primary) {
            overview::prewarm(model, self.overview_style());
        }
    }

    pub(super) fn open_overview(&mut self) {
        if overview::is_open() {
            overview::dismiss();
            return;
        }
        // On the monitor under the mouse, like the launcher.
        if self.cfg.follow_mouse {
            let (x, y) = win::cursor_pos();
            if let Some(m) = self.wm.monitors.iter().position(|m| m.full.contains(x, y)) {
                self.wm.focused_monitor = m;
            }
        }
        launcher::hide_now();
        // Whatever is still animating lands now: the overview starts from the real screen.
        self.anim.finish_now();
        let Some(model) = self.overview_model(self.wm.focused_monitor) else {
            return;
        };
        overview::open(model, self.overview_style());
    }

    /// Window to focus once the overview is gone: the focused one, or the desktop.
    pub(super) fn overview_focus_after(&self) {
        let shown = self
            .wm
            .focused
            .filter(|f| self.wm.windows.get(f).is_some_and(|s| self.wm.is_ws_visible(s.ws)));
        let w = match shown {
            Some(f) => Win::from_id(f),
            None => Win::from_hwnd(unsafe { GetShellWindow() }),
        };
        overview::focus_on_close(w);
    }

    /// Carry out what was done in the overview. The OS focus moves only when it hides (it keeps
    /// the keyboard, and its backdrop, until then); the workspace changes now, under it.
    pub(super) fn on_overview(&mut self, e: overview::Event) {
        debug!("overview: {e:?}");
        match e {
            overview::Event::Workspace { monitor, index } => {
                if monitor < self.wm.monitors.len() {
                    self.wm.focused_monitor = monitor;
                }
                let mut fx = self.wm.dispatch(&Action::Workspace(WsTarget::Index(index as i32)));
                fx.focus = None;
                self.handle(fx);
                self.overview_focus_after();
                if let Some(f) = self.wm.focused {
                    self.warp_cursor_to(f);
                }
            }
            overview::Event::Focus(id) => {
                if !self.wm.is_managed(id) {
                    return;
                }
                let fx = self.wm.on_focus(id);
                self.handle(Effects { focus: None, ..fx });
                overview::focus_on_close(Win::from_id(id));
                self.warp_cursor_to(id);
            }
            overview::Event::Send { win, ws, monitor } => {
                if self.wm.send_to_ws(win, ws, monitor).is_some() {
                    self.handle(Effects {
                        relayout: true,
                        ..Default::default()
                    });
                }
            }
            overview::Event::Close(id) => self.close_asked(Win::from_id(id)),
            overview::Event::Dismissed => self.overview_focus_after(),
        }
        overview::raise();
        dock::raise();
        crate::ui::bar::raise();
    }

    /// The changelog since version `from` (all of it for None), on the focused monitor.
    /// `update`: after an update, if the default configuration changed, with buttons that update
    /// the configuration or replace it (only replace, without its base).
    pub(super) fn show_whats_new(&mut self, from: Option<&str>, update: bool) {
        use super::NotesAction;
        use crate::release::Note;
        let version = crate::release::VERSION;
        let mut notes = crate::release::notes(crate::i18n::changelog(), from, version);
        let title = (tr().whats_new_title)(version);
        let path = self.config_path.clone().unwrap_or_else(conf::default_path);
        let (labels, actions) = match update.then(|| conf::refresh(&path)) {
            Some(conf::Refresh::Update) => {
                notes.extend([Note::Rule, Note::Text(tr().config_choice.into())]);
                (
                    vec![tr().update_config, tr().replace_config],
                    vec![NotesAction::UpdateConfig, NotesAction::ReplaceConfig],
                )
            }
            Some(conf::Refresh::Replace) => (vec![tr().replace_config], vec![NotesAction::ReplaceConfig]),
            _ => (vec![], vec![]),
        };
        self.show_notes(&title, &notes, tr().close, &labels);
        self.notes_action = actions;
    }

    /// A screen-sharing request (accepted or declined in the notes window), or a change to tell.
    pub(super) fn on_share(&mut self, e: crate::sys::share::Event) {
        match e {
            crate::sys::share::Event::Request(p) => {
                let text = (tr().share_request)(&p.name, &p.pc, &p.ip.to_string());
                let notes = [crate::release::Note::Text(text)];
                self.show_notes(tr().share_request_title, &notes, tr().decline, &[tr().accept]);
                self.notes_action = vec![super::NotesAction::AcceptShare];
            }
            // Its window goes: Accept would do nothing.
            crate::sys::share::Event::Expired => {
                if matches!(self.notes_action[..], [super::NotesAction::AcceptShare]) {
                    self.notes_action.clear();
                    crate::ui::notes::close();
                }
            }
            crate::sys::share::Event::Notice(msg) => {
                let area = self.mons[self.wm.focused_monitor.min(self.mons.len() - 1)].work;
                notify::show(&[msg], notify::Kind::Info, area, 5);
                bar::refresh_soon();
            }
        }
    }

    /// A newer version found (offered with its changes), or an update that failed.
    pub(super) fn on_update(&mut self, e: crate::update::Event) {
        match e {
            crate::update::Event::Found(u) => {
                let title = (tr().update_title)(&u.version);
                self.show_notes(&title, &u.notes, tr().later, &[tr().install]);
                self.notes_action = vec![super::NotesAction::Install(u)];
            }
            crate::update::Event::Failed(e) => {
                let msg = (tr().update_failed)(&e);
                notify::show(&[msg], notify::Kind::Error, self.banner_area(), 8);
            }
            crate::update::Event::UpToDate => {
                let msg = (tr().up_to_date)(crate::release::VERSION);
                notify::show(&[msg], notify::Kind::Info, self.banner_area(), 3);
            }
            crate::update::Event::CheckFailed(e) => {
                let msg = (tr().check_failed)(&e);
                notify::show(&[msg], notify::Kind::Error, self.banner_area(), 8);
            }
        }
    }

    pub(super) fn install_update(&self, u: &crate::update::Update) {
        let msg = (tr().update_downloading)(&u.version);
        notify::show(&[msg], notify::Kind::Info, self.banner_area(), 8);
        crate::update::install(u);
    }

    fn banner_area(&self) -> Rect {
        self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work
    }

    /// The configuration replaced by the default one, or with the default's changes merged in
    /// (`merge`), its copy kept, then loaded.
    pub(super) fn refresh_config(&mut self, merge: bool) {
        let path = self.config_path.clone().unwrap_or_else(conf::default_path);
        let area = self.banner_area();
        let done = if merge {
            conf::update_with_default(&path)
        } else {
            conf::replace_with_default(&path).map(|copy| (copy, 0))
        };
        match done {
            Ok((copy, conflicts)) => {
                let what = if merge { "updated from" } else { "replaced by" };
                info!(
                    "configuration {what} the default one ({conflicts} conflicts), former one in {}",
                    copy.display()
                );
                self.load_config(false);
                let copy = copy.display().to_string();
                let msg = if merge {
                    (tr().config_updated)(&copy, conflicts)
                } else {
                    (tr().config_replaced)(&copy)
                };
                notify::show(&[msg], notify::Kind::Info, area, if conflicts > 0 { 15 } else { 8 });
            }
            Err(e) => {
                warn!("cannot refresh the configuration: {e}");
                let msg = if merge {
                    tr().config_not_updated
                } else {
                    tr().config_not_replaced
                };
                notify::show(&[msg(&e.to_string())], notify::Kind::Error, area, 8);
            }
        }
    }

    /// The welcome, with the configured key binds, on the focused monitor. `first`: at the first
    /// start (else from the tray menu's About).
    pub(super) fn show_welcome(&mut self, first: bool) {
        let config = self.config_path.clone().unwrap_or_else(conf::default_path);
        let notes = crate::release::welcome(&self.cfg.binds, &config);
        let (title, close) = if first {
            (tr().welcome_title, tr().lets_go)
        } else {
            (tr().about_title, tr().close)
        };
        self.show_notes(title, &notes, close, &[tr().guide]);
        self.notes_action = vec![super::NotesAction::Guide];
    }

    /// The layout guide, on the focused monitor.
    pub(super) fn show_guide(&mut self) {
        use crate::ui::guide;
        crate::ui::notes::close();
        let m = self.wm.focused_monitor.min(self.mons.len().saturating_sub(1));
        if let Some(mon) = self.mons.get(m) {
            let work = dock::widen(&mon.key, mon.work);
            let choice = guide::Choice::of(&self.cfg);
            guide::open(choice, self.mons.len() > 1, work, mon.dpi, &self.cfg.bar);
        }
    }

    /// What was chosen in the layout guide: written in the configuration, then loaded.
    pub(super) fn apply_guide(&mut self, choice: crate::ui::guide::Choice) {
        let options = choice.changes(&crate::ui::guide::Choice::of(&self.cfg));
        // (No configuration file in a test run.)
        let Some(path) = self.config_path.clone().filter(|_| !options.is_empty()) else {
            return;
        };
        match conf::set_options(&path, &options) {
            Ok(()) => {
                info!("layout guide: {options:?}");
                self.load_config(false);
            }
            Err(e) => {
                warn!("layout guide: cannot write the configuration: {e}");
                let msg = (tr().config_not_updated)(&e.to_string());
                notify::show(&[msg], notify::Kind::Error, self.banner_area(), 8);
            }
        }
    }

    fn show_notes(&self, title: &str, notes: &[crate::release::Note], close: &str, actions: &[&str]) {
        let m = self.wm.focused_monitor.min(self.mons.len().saturating_sub(1));
        if let Some(mon) = self.mons.get(m) {
            let work = dock::widen(&mon.key, mon.work);
            crate::ui::notes::open(title, notes, close, actions, work, mon.dpi, &self.cfg.bar);
        }
    }

    // ── Tray ─────────────────────────────────────────────────────────────────────────────────

    pub(super) fn on_tray(&mut self, t: tray::TrayCmd) {
        let config = self.config_path.clone().unwrap_or_else(conf::default_path);
        match t {
            tray::TrayCmd::Reload => self.load_config(false),
            tray::TrayCmd::OpenConfig => tray::open_file(&config),
            tray::TrayCmd::OpenLog => tray::open_file(&config.with_file_name("wixen-shell.log")),
            tray::TrayCmd::ToggleAutostart => {
                let on = !tray::autostart_enabled();
                match tray::set_autostart(on) {
                    Ok(()) => {
                        let msg = if on { tr().autostart_on } else { tr().autostart_off };
                        notify::show(&[msg.into()], notify::Kind::Info, self.banner_area(), 3);
                    }
                    Err(e) => {
                        warn!("autostart: {e:#}");
                        let msg = (tr().autostart_failed)(&format!("{e:#}"));
                        notify::show(&[msg], notify::Kind::Error, self.banner_area(), 8);
                    }
                }
            }
            tray::TrayCmd::ToggleClassic => self.toggle_classic(),
            tray::TrayCmd::WhatsNew => self.show_whats_new(None, false),
            tray::TrayCmd::CheckUpdates => crate::update::check_now(),
            tray::TrayCmd::Welcome => self.show_welcome(false),
            tray::TrayCmd::Guide => self.show_guide(),
            tray::TrayCmd::Quit => self.exit = true,
        }
    }
}

/// Start a program as administrator (always through the UAC prompt).
pub(super) fn shell_runas(file: &str, params: &str) {
    if let Err(e) = autostart::run_as_admin(file, params) {
        warn!("launcher: {e:#}");
    }
}

/// Run a command (never elevated, even when Wixen-Shell is).
pub(super) fn exec(cmd: &str) {
    info!("exec {cmd}");
    if let Err(e) = autostart::launch(cmd) {
        warn!("exec '{cmd}' failed: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_matches_windows() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let teams = WinApp {
            id: 1,
            exe: "ms-teams".into(),
            app_id: Some("MSTeams_8wekyb3d8bbwe!MSTeams".into()),
            declared: false,
        };
        assert!(teams.is(&ids(&["msteams_8wekyb3d8bbwe!MSTeams"]), None));
        assert!(!teams.is(&ids(&["Microsoft.Windows.Explorer"]), None));
        assert!(teams.is(&ids(&["some shortcut"]), Some("ms-teams")));
        // A web app: not its browser's, but the pin it is attached to.
        let web = WinApp {
            id: 2,
            exe: "brave".into(),
            app_id: Some("Brave.outlook.cloud.microsoft_/mail/".into()),
            declared: true,
        };
        assert!(!web.is(&ids(&["Brave"]), Some("brave")));
        assert!(web.is(&ids(&["Brave._crx_x", "Brave.outlook.cloud.microsoft_/mail/"]), None));
        assert_eq!(exe_of(r#""C:\Apps\Code.exe""#).as_deref(), Some("code"));
    }

    #[test]
    fn dock_edges() {
        // Two monitors side by side, the right one lower.
        let mons = [Rect::new(0, 0, 1920, 1080), Rect::new(1920, 200, 1920, 1080)];
        let at = |side, x, y| edge_distance(&mons, side, (x, y));
        assert_eq!(at(DockSide::Left, 0, 500), Some((0, 0, false)));
        assert_eq!(at(DockSide::Left, 1923, 500), Some((1, 3, true)));
        assert_eq!(at(DockSide::Right, 1919, 500), Some((0, 0, true)));
        // Above the right monitor, nothing is past the left one's edge.
        assert_eq!(at(DockSide::Right, 1919, 100), Some((0, 0, false)));
        assert_eq!(at(DockSide::Bottom, 500, 1079), Some((0, 0, false)));
        assert_eq!(at(DockSide::Bottom, 5000, 0), None);
    }
}
