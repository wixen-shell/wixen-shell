//! The launcher, the overview and the tray menu, as seen by the window manager: what they show and what they ask for.

use super::*;

/// How long a workspace stays shown and empty before the dock comes up on it.
const DOCK_EMPTY_DELAY: Duration = Duration::from_millis(300);

/// What the dock's running marks follow: the managed windows, the focused one, the pins.
pub(super) type DockRunning = (Vec<u64>, Option<u64>, Vec<String>);

/// The pinned applications' executable names (lowercase), when known (not for Store apps).
/// shortcut: an application started through a launcher exe (Squirrel's Update.exe) never
/// matches its windows; match the AppUserModelID if such pins matter.
fn pin_exes(ids: &[String]) -> Vec<Option<String>> {
    let apps = launcher::app_list();
    ids.iter()
        .map(|id| {
            let target = apps.iter().find(|a| &a.id == id)?.target.as_deref()?;
            Some(std::path::Path::new(target).file_stem()?.to_string_lossy().to_lowercase())
        })
        .collect()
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
        launcher::open(launcher::OpenCtx {
            initial,
            windows,
            work: mon.work,
            dpi: mon.dpi,
            bar: self.cfg.bar.clone(),
            cfg: self.cfg.launcher.clone(),
            workspaces,
        });
    }

    /// Carry out what was chosen in the launcher.
    pub(super) fn on_launch(&mut self, l: launcher::Launch) {
        use launcher::items::{Do, Sys};
        debug!("launcher: {l:?}");
        let ws = l.ws.map(|c| match c {
            launcher::WsChoice::Index(i) => WsTarget::Id(i),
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
            launcher::hide(false);
            return;
        }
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
            Do::System(s) => match s {
                Sys::Lock => unsafe {
                    let _ = windows::Win32::System::Shutdown::LockWorkStation();
                },
                Sys::Sleep => unsafe {
                    let _ = windows::Win32::System::Power::SetSuspendState(false, false, false);
                },
                Sys::Restart => run("shutdown.exe /r /t 0"),
                Sys::Shutdown => run("shutdown.exe /s /t 0"),
                Sys::Logoff => run("shutdown.exe /l"),
            },
            Do::Window(_) | Do::Copy(_) | Do::Complete(_) => {}
        }
    }

    // ── Dock ─────────────────────────────────────────────────────────────────────────────────

    /// Show the dock where it is wanted, or hide it.
    pub(super) fn update_dock(&mut self) {
        let numbers = self.dock_hint.is_some_and(|t| t.elapsed() >= input::HINT_DELAY);
        dock::set_numbers(numbers);
        self.dock_mon = self.dock_target();
        match self.dock_mon.and_then(|m| self.mons.get(m)) {
            Some(mon) => dock::show(
                mon.work,
                mon.dpi,
                self.cfg.dock_size,
                &self.cfg.bar,
                self.cfg.launcher.blur,
            ),
            None => dock::hide(),
        }
        if self.dock_mon.is_some() {
            self.update_dock_running();
        }
        // Nothing else wakes the loop when a wait ends: a timer does, while one runs.
        let waiting = (self.dock_hint.is_some() && !numbers)
            || self.dock_empty.is_some_and(|(_, t)| t.elapsed() < DOCK_EMPTY_DELAY);
        if !waiting {
            stop_timer(&mut self.dock_timer);
        } else if self.dock_timer == 0 {
            // SAFETY: a thread timer without callback; it only wakes the loop.
            self.dock_timer = unsafe { SetTimer(None, 0, 50, None) };
        }
    }

    /// The monitor the dock belongs on: the focused one while its numbers show, the one whose
    /// bottom edge the mouse touches (unless a window is fullscreen there), the one it is on
    /// while the mouse stays over it, or the focused one when its workspace has been empty for a
    /// moment.
    fn dock_target(&mut self) -> Option<usize> {
        if self.classic
            || overview::is_open()
            || self.drag.is_some()
            || self.ws_drag.is_some()
            || dock::pins().is_empty()
        {
            return None;
        }
        let focused = Some(self.wm.focused_monitor).filter(|&m| m < self.mons.len());
        if self.dock_hint.is_some_and(|t| t.elapsed() >= input::HINT_DELAY) {
            return focused;
        }
        let (x, y) = win::cursor_pos();
        let active = |m: usize| self.wm.monitors.get(m).map(|ms| ms.active_ws);
        let fullscreen = |m: usize| {
            active(m)
                .and_then(|ws| self.wm.workspaces.get(&ws))
                .is_some_and(|w| matches!(w.fullscreen, Some((_, FullscreenMode::Full))))
        };
        // (Not the bottom of a monitor with another one below: the cursor goes through.)
        let edge = self.mons.iter().position(|m| {
            m.rect.contains(x, y) && y >= m.rect.bottom() - 1 && !self.mons.iter().any(|o| o.rect.contains(x, y + 1))
        });
        if let Some(m) = edge.filter(|&m| !fullscreen(m)) {
            return Some(m);
        }
        if dock::hot_area().is_some_and(|r| r.contains(x, y)) {
            return self.dock_mon;
        }
        let m = focused?;
        let ws = active(m)?;
        if self.wm.windows.values().any(|s| s.ws == ws && !s.minimized) {
            self.dock_empty = None;
            return None;
        }
        // A workspace only passed through (wheel, switch animation) does not bring it up.
        if self.dock_empty.is_none_or(|(w, _)| w != ws) {
            self.dock_empty = Some((ws, Instant::now()));
        }
        let settled = self.dock_empty.is_some_and(|(_, t)| t.elapsed() >= DOCK_EMPTY_DELAY);
        (settled || self.dock_mon == Some(m)).then_some(m)
    }

    /// Marks the pinned applications that have windows on the dock: again when the windows, the
    /// focus or the pins change, and every few seconds (the application index loads late).
    fn update_dock_running(&mut self) {
        let mut ids: Vec<_> = self.wm.windows.keys().copied().collect();
        ids.sort_unstable();
        let key = (ids, self.wm.focused, dock::pins());
        if self
            .dock_running
            .as_ref()
            .is_some_and(|(k, at)| *k == key && at.elapsed() < Duration::from_secs(3))
        {
            return;
        }
        let by_exe = self.windows_by_exe();
        let running = key
            .2
            .iter()
            .zip(pin_exes(&key.2))
            .filter_map(|(id, exe)| {
                let windows = by_exe.get(&exe?)?;
                Some((id.clone(), windows.iter().any(|w| Some(*w) == self.wm.focused)))
            })
            .collect();
        dock::set_running(running);
        self.dock_running = Some((key, Instant::now()));
    }

    /// The managed windows by lowercase executable name, in a stable order (to cycle through).
    fn windows_by_exe(&self) -> HashMap<String, Vec<u64>> {
        let mut ids: Vec<u64> = self.wm.windows.keys().copied().collect();
        ids.sort_unstable();
        let mut by_exe: HashMap<String, Vec<u64>> = HashMap::new();
        for id in ids {
            by_exe.entry(Win::from_id(id).exe_stem().to_lowercase()).or_default().push(id);
        }
        by_exe
    }

    /// Pinned application `id`'s executable name (if known) and managed windows, in a stable order.
    pub(super) fn pinned_windows(&self, id: &str) -> (Option<String>, Vec<u64>) {
        let exe = pin_exes(&[id.to_string()]).pop().flatten();
        let windows = exe.as_ref().and_then(|e| self.windows_by_exe().remove(e)).unwrap_or_default();
        (exe, windows)
    }

    /// A dock icon was clicked or its `dock N` key pressed: the application's window (the next
    /// one when one of them has the focus, else preferably one on screen), or a new window on
    /// the dock's monitor when it has none or `new` asks for one.
    pub(super) fn launch_pinned(&mut self, id: &str, new: bool) {
        let (exe, mine) = self.pinned_windows(id);
        if !new {
            let next = match mine.iter().position(|&w| Some(w) == self.wm.focused) {
                Some(i) => mine.get((i + 1) % mine.len()).copied(),
                None => mine
                    .iter()
                    .copied()
                    .find(|w| {
                        self.wm
                            .windows
                            .get(w)
                            .is_some_and(|s| !s.minimized && self.wm.is_ws_visible(s.ws))
                    })
                    .or(mine.first().copied()),
            };
            if let Some(w) = next {
                // (Focuses it wherever it is: its workspace shown, restored if minimized.)
                self.focus_urgent(Some(Win::from_id(w)));
                return;
            }
        }
        dock::pulse(id);
        if let Some(m) = self.dock_mon {
            self.wm.focused_monitor = m;
        }
        self.dock_launch = Some((exe, Instant::now()));
        // Wixen-Shell got the click or key: let the application bring its existing window to the
        // front (else Windows only flashes it, and there is nothing to follow).
        // SAFETY: no pointers.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        exec(&format!("\"{}\"", launcher::parsing_name(id)));
    }

    // ── Windows asking for attention ─────────────────────────────────────────────────────────

    /// `w` flashes to ask for attention: marked in the bar until it gets the focus and, when it
    /// cannot be seen (another workspace, minimized), shown in a corner of the focused monitor.
    pub(super) fn on_flash(&mut self, w: Win, managed: bool) {
        // (Windows sends it again at each blink.)
        if self.urgent.contains(&w) || win::foreground() == Some(w) || !(managed || w.is_app_window()) {
            return;
        }
        debug!("{:?} '{}' asks for attention", w, w.title());
        self.urgent.push(w);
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
        if self.wm.is_managed(id) {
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
                    .filter(|(w, _)| Win::from_id(*w).exists())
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
            area: self.cover(mon),
            content: area,
            dpi: mon.dpi,
            active: ms.channel.iter().position(|x| *x == ms.active_ws).unwrap_or(0),
            workspaces,
        })
    }

    pub(super) fn overview_style(&self) -> overview::Style {
        overview::Style {
            bar: self.cfg.bar.clone(),
            blur: self.cfg.launcher.blur,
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
        launcher::hide(false);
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
                let mut fx = self.wm.dispatch(&Action::Workspace(WsTarget::Id(index as i32)));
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
            overview::Event::Close(id) => win::close_window(Win::from_id(id)),
            overview::Event::Dismissed => self.overview_focus_after(),
        }
        overview::raise();
        dock::raise();
        crate::ui::bar::raise();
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
                        let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
                        let msg = if on { tr().autostart_on } else { tr().autostart_off };
                        notify::show(&[msg.into()], notify::Kind::Info, area, 3);
                    }
                    Err(e) => warn!("autostart: {e:#}"),
                }
            }
            tray::TrayCmd::ToggleClassic => self.toggle_classic(),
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
