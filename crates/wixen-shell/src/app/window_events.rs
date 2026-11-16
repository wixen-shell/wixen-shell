//! Window events from Windows (created, shown, activated, moved, closed...).

use super::*;

impl App {
    pub(super) fn on_event(&mut self, ev: u32, w: Win) {
        if self.classic {
            return;
        }
        let before = self.wm.monitors.iter().map(|m| m.active_ws).collect::<Vec<_>>();
        self.on_event_inner(ev, w);
        if before != self.wm.monitors.iter().map(|m| m.active_ws).collect::<Vec<_>>() {
            debug!(
                "event {ev:#x} on {:?} '{}' switched workspace -> {}",
                w,
                w.title(),
                self.summary()
            );
        }
    }

    pub(super) fn on_event_inner(&mut self, ev: u32, w: Win) {
        let id = w.id();
        let managed = self.wm.is_managed(id);
        // wixen:hide_taskbar: Explorer shows its taskbar again now and then.
        if self.cfg.hide_taskbar && !managed && !self.only_test {
            if ev == EVENT_OBJECT_SHOW && taskbar::is_taskbar_class(&w.class()) {
                taskbar::on_taskbar_shown(w.hwnd());
                return;
            }
            if ev == EVENT_SYSTEM_FOREGROUND {
                taskbar::on_foreground(&w.class());
            }
        }
        match ev {
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => {
                if !managed && ev == EVENT_OBJECT_SHOW {
                    self.preplace_cloaked(w);
                }
                if !managed && self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                    self.candidates.preplaced.remove(&w);
                    self.opening.insert(w);
                    let mut fx = Effects {
                        relayout: true,
                        ..Default::default()
                    };
                    if !self.silent_new.contains(&w) {
                        fx.merge(self.wm.on_focus(id));
                    }
                    self.handle(fx);
                } else if !managed {
                    self.consider_later(w);
                }
            }
            EVENT_OBJECT_DESTROY => {
                self.candidates.preplaced.remove(&w);
                self.candidates.waiting.remove(&w);
                if self.drag.is_some_and(|d| d.win == w) {
                    self.drop_preview.hide();
                    self.drag = None;
                    self.anim.live = None;
                    self.anim.live_from = None;
                }
                if managed {
                    let fx = self.remove_managed(id);
                    self.parked.remove(&w);
                    recovery::unpark(w);
                    recovery::tab_shown(w);
                    self.handle(fx);
                }
            }
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                // Windows hides / cloaks some apps when they are minimized (UWP / XAML: Settings,
                // Terminal, Explorer...): they still exist and stay on their workspace.
                let minimized = w.is_minimized() || self.wm.windows.get(&id).is_some_and(|s| s.minimized);
                if managed && !minimized && (!self.parked.contains_key(&w) && !w.is_visible() || w.is_cloaked()) {
                    let fx = self.remove_managed(id);
                    self.handle(fx);
                }
            }
            EVENT_SYSTEM_MINIMIZESTART if managed => {
                debug!("minimize {:?} '{}'", w, w.title());
                let fx = self.wm.set_minimized(id, true);
                self.handle(fx);
            }
            EVENT_SYSTEM_MINIMIZEEND if managed => {
                debug!("restore {:?} '{}'", w, w.title());
                let fx = self.wm.set_minimized(id, false);
                self.handle(fx);
            }
            EVENT_SYSTEM_FOREGROUND => {
                // Activation is asynchronous: an always-on-top window may just have jumped above us.
                if self.anim.active() {
                    self.anim.raise();
                }
                let hidden_ws = self.wm.windows.get(&id).is_some_and(|s| !self.wm.is_ws_visible(s.ws));
                // Hyprland (misc:focus_on_activate = false): an application activating itself never
                // switches workspaces. Only the user's shell actions do: taskbar, Alt+Tab, Win+Tab,
                // notifications. This also covers Windows' own "activate the next window" after a
                // close, a minimize or a launcher (Flow Launcher...) hiding itself.
                let prev = self.last_fg.filter(|p| *p != w);
                let from_shell = prev.is_some_and(|p| is_shell_activator(&p.class()));
                if prev.is_some() {
                    debug!(
                        "foreground {:?} '{}' after {:?} [{}] shell={from_shell}",
                        w,
                        w.title(),
                        prev,
                        prev.map(|p| p.class()).unwrap_or_default()
                    );
                }
                self.last_fg = Some(w);
                // A window sent to another workspace by a `silent` rule activates itself on open.
                let was_silent = self.silent_new.remove(&w);
                let user_choice = !was_silent && (from_shell || self.cfg.focus_on_activate);
                // The last window of a monitor just closed: Windows activates one on another
                // monitor. With the mouse still on the emptied monitor, the focus stays there.
                let emptied = self
                    .emptied
                    .take()
                    .filter(|(_, t)| t.elapsed() < Duration::from_millis(1500));
                let elsewhere = emptied.filter(|(m, _)| {
                    let (x, y) = win::cursor_pos();
                    managed
                        && !user_choice
                        && self.win_monitor(w).is_some_and(|wm_| wm_ != *m)
                        && self.wm.monitors.get(*m).is_some_and(|mon| mon.full.contains(x, y))
                });
                if let Some((m, _)) = elsewhere {
                    debug!(
                        "ignoring activation of {:?} on another monitor: monitor {m} was just emptied",
                        w
                    );
                    self.wm.focused_monitor = m;
                    win::focus_desktop();
                } else if managed && hidden_ws && !user_choice {
                    // Stay on this workspace (even if it is empty) and give focus back to what is shown.
                    debug!("ignoring activation of hidden {:?} (not from the taskbar / Alt+Tab)", w);
                    // (Never a minimized window: focusing it would restore it.)
                    match self.wm.focused.filter(|f| {
                        self.wm
                            .windows
                            .get(f)
                            .is_some_and(|s| !s.minimized && self.wm.is_ws_visible(s.ws))
                    }) {
                        Some(f) => win::focus_window(Win::from_id(f)),
                        None => win::focus_desktop(),
                    }
                } else if managed {
                    let fx = self.wm.on_focus(id);
                    self.handle(fx);
                    // Windows / the app may finish raising the activated window after this event:
                    // put the floating windows back on top now and again a moment later.
                    self.raise_floating();
                    self.schedule_raise();
                } else if self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                    self.candidates.preplaced.remove(&w);
                    self.opening.insert(w);
                    let mut fx = self.wm.on_focus(id);
                    fx.relayout = true;
                    self.handle(fx);
                } else {
                    self.preplace_cloaked(w);
                    self.consider_later(w);
                }
            }
            EVENT_SYSTEM_MOVESIZESTART if managed && self.drag.is_none() => {
                let f = w.frame_rect();
                self.drag = Some(Drag {
                    win: w,
                    start: f,
                    last: f,
                    mode: DragMode::Pending,
                    by_bind: false,
                    grab: (0, 0),
                    edges: (0, 0),
                });
            }
            EVENT_SYSTEM_MOVESIZEEND if managed => {
                self.on_drag_end(w, win::cursor_pos());
            }
            EVENT_OBJECT_LOCATIONCHANGE if self.drag.is_some_and(|d| d.win == w && !d.by_bind) => {
                self.on_drag_motion(w);
            }
            EVENT_OBJECT_LOCATIONCHANGE if managed && self.drag.is_none() && w.is_maximized() => {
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
}
