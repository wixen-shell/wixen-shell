//! The windows panel (a click on the bar's title): what is open on a monitor, and what is done there
//! with a window, whichever has the focus.

use super::*;
use crate::ui::menu::WindowCmd;
use crate::ui::panel::{self, Kind, Space, Window, WindowList};

impl App {
    /// How many windows are open on monitor `m`, whatever their workspace.
    pub(super) fn window_count(&self, m: usize) -> usize {
        let Some(ms) = self.wm.monitors.get(m) else { return 0 };
        let here = |(id, s): &(&u64, &wixen_core::wm::WindowState)| ms.channel.contains(&s.ws) && !self.closing(**id);
        self.wm.windows.iter().filter(here).count() + self.unmanaged_on(m).count()
    }

    /// The windows minimized before Wixen-Shell started, which it does not manage: with those of the
    /// workspace shown on the main monitor, as in its bar.
    fn unmanaged_on(&self, m: usize) -> impl Iterator<Item = u64> + '_ {
        let here = self.mons.get(m).is_some_and(|m| m.primary);
        let unmanaged = self.unmanaged_min.iter().filter(move |_| here);
        unmanaged.map(|(id, _)| *id).filter(|id| !self.closing(*id))
    }

    /// What is open on monitor `m`.
    fn window_list(&mut self, m: usize) -> Option<WindowList> {
        let ms = self.wm.monitors.get(m)?;
        let (channel, active) = (ms.channel.clone(), ms.active_ws);
        let mut spaces = Vec::new();
        for id in channel {
            let shown = id == active;
            let mut ids = self.wm.ws_windows(id);
            ids.retain(|w| !self.closing(*w));
            if shown {
                ids.extend(self.unmanaged_on(m));
            }
            let windows = ids.into_iter().map(|w| self.listed(w)).collect();
            spaces.push(Space { id, shown, windows });
        }
        Some(WindowList { monitor: m, spaces })
    }

    fn listed(&mut self, id: u64) -> Window {
        let w = Win::from_id(id);
        let title = w.title();
        // (Read from the applications installed, too long to do each time.)
        let (app, icon) = self.window_names.get(&id).cloned().unwrap_or_else(|| {
            let names = (super::ui::app_name(w), super::ui::min_icon(w));
            // (Without a name it is its title, which changes.)
            if names.0 != title {
                self.window_names.insert(id, names.clone());
            }
            names
        });
        let state = self.wm.windows.get(&id);
        Window {
            id,
            app,
            icon,
            title,
            focused: self.wm.focused == Some(id),
            minimized: state.is_none_or(|s| s.minimized),
            pinned: state.is_some_and(|s| s.pinned),
            // (One waiting for room is a tile.)
            floating: state
                .filter(|s| !self.wm.workspaces.get(&s.ws).is_some_and(|x| x.free))
                .map(|s| s.floating && !s.waiting),
            urgent: self.urgent.contains(&w),
            managed: state.is_some(),
        }
    }

    /// The title of a bar was clicked: list the windows of its monitor.
    pub(super) fn open_windows_panel(&mut self, m: usize, bar: isize, span: (i32, i32)) {
        if let Some(list) = self.window_list(m) {
            panel::update_windows(list);
            bar::open_windows(bar, span);
        }
    }

    /// The list follows what is open, while it shows.
    pub(super) fn update_windows_panel(&mut self) {
        match panel::windows_monitor() {
            Some(m) => {
                if let Some(list) = self.window_list(m) {
                    panel::update_windows(list);
                }
            }
            None => self.window_names.clear(),
        }
    }

    /// Do `cmd` with window `id`, chosen in the panel, which stays open.
    pub(super) fn window_cmd(&mut self, id: u64, cmd: WindowCmd) {
        let w = Win::from_id(id);
        debug!("windows panel: {cmd:?} {w:?} '{}'", w.title());
        self.keeping_panel(|app| match cmd {
            WindowCmd::Close => app.close_asked(w),
            _ if !app.wm.is_managed(id) => {}
            WindowCmd::Minimize => app.minimize_animated(w),
            WindowCmd::Restore => {
                if !app.restore_animated(w) {
                    // (Without an animation: as the `focus` mode does, not activated.)
                    app.restoring.insert(w);
                    let fx = app.wm.set_minimized(id, false);
                    let _ = app.wm.on_focus(id);
                    app.handle(fx);
                }
            }
            WindowCmd::ToggleFloating => {
                let relayout = app.wm.toggle_floating(id);
                app.restack_now();
                app.handle(Effects {
                    relayout,
                    ..Default::default()
                });
            }
            WindowCmd::TogglePin => {
                app.wm.toggle_pin(id);
                app.handle(Effects {
                    relayout: true,
                    ..Default::default()
                });
            }
            WindowCmd::Send(ws) => {
                let m = app
                    .wm
                    .windows
                    .get(&id)
                    .and_then(|s| app.wm.ws_position(s.ws))
                    .map(|p| p.0);
                if m.and_then(|m| app.wm.send_to_ws(id, ws, m)).is_some() {
                    app.handle(Effects {
                        relayout: true,
                        ..Default::default()
                    });
                }
            }
        });
        self.update_bars();
    }

    /// Do `f`, which closes, minimizes or moves windows, without taking the keyboard from the windows
    /// panel if it is open (it would close): the window to focus gets it once the panel closes.
    pub(super) fn keeping_panel(&mut self, f: impl FnOnce(&mut Self)) {
        self.panel_keeps = panel::open_kind() == Some(Kind::Windows);
        f(self);
        if std::mem::take(&mut self.panel_keeps) {
            self.stacking.focus_after = None;
            panel::focus_on_close(self.shown_focus());
        }
    }

    /// The focused window if it is shown, else the desktop.
    pub(super) fn shown_focus(&self) -> Win {
        match self.wm.focused.filter(|f| self.wm.is_shown(*f)) {
            Some(f) => Win::from_id(f),
            // SAFETY: no arguments.
            None => Win::from_hwnd(unsafe { GetShellWindow() }),
        }
    }
}
