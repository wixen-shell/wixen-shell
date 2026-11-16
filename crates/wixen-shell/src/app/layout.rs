//! Carrying out the layout: animated placements of the windows, workspace slides, bars.

use super::ui::exec;
use super::*;

impl App {
    pub(super) fn handle(&mut self, mut fx: Effects) {
        for cmd in fx.exec.drain(..) {
            exec(&cmd);
        }
        if let Some(c) = fx.close {
            let w = Win::from_id(c);
            let shown_ws = self
                .wm
                .windows
                .get(&c)
                .is_some_and(|s| self.wm.is_ws_visible(s.ws) && !s.minimized);
            if self.cfg.close_anim.enabled && shown_ws && w.is_visible() {
                // Pop out through the overlay, then WM_CLOSE (sent by the animator at the end);
                // the neighbours fill the space at the same time.
                let shown = self.anim.displayed(w).unwrap_or_else(|| w.window_rect());
                let to = shown.scale_center(popin_scale(&self.cfg.close_anim));
                let more = self.remove_managed(c);
                if fx.focus.is_none() {
                    fx.focus = more.focus;
                }
                fx.relayout = true;
                self.closing.insert(w);
                self.extra_moves.push(Move {
                    win: w,
                    from: shown,
                    to,
                    alpha: (255, 0),
                });
                self.anim.close_at_end.push(w);
            } else {
                win::close_window(w);
            }
        }
        if fx.exit {
            self.exit = true;
        }
        if fx.reload {
            self.load_config(false);
        }
        if let Some(f) = fx.focus {
            let more = self.wm.on_focus(f);
            fx.relayout |= more.relayout;
            fx.slides.extend(more.slides);
        }
        let switched = fx.slides.iter().any(|slide| slide.direction != 0);
        self.slides.append(&mut fx.slides);
        if fx.relayout {
            self.apply(true);
        }
        // On an empty workspace nothing is focused: don't leave the keyboard focus on a
        // now-hidden window (typing would go to it, and Windows would bring it back later).
        if switched && fx.focus.is_none() && self.wm.focused.is_none() {
            let fg_hidden = win::foreground().is_some_and(|f| {
                self.wm
                    .windows
                    .get(&f.id())
                    .is_some_and(|s| !self.wm.is_ws_visible(s.ws))
            });
            if fg_hidden {
                debug!("empty workspace: focus goes to the desktop");
                win::focus_desktop();
            }
        }
        // Focus after the relayout so the target is already on screen (unparked).
        if let Some(f) = fx.focus {
            win::focus_window(Win::from_id(f));
            if self.anim.active() {
                self.anim.raise();
            }
        }
        self.update_borders();
        if self.keys {
            input::set_managed(self.wm.windows.keys().map(|id| *id as isize).collect());
        }
        self.update_bars();
        self.raise_floating();
        overview::raise();
    }

    pub(super) fn bar_states(&self) -> Vec<bar::BarState> {
        // Minimized windows Wixen-Shell does not manage (minimized before it started): on the main
        // monitor's bar, whatever its workspace.
        let unmanaged: Vec<(u64, String)> = win::enum_windows()
            .into_iter()
            .filter(|w| !self.only_test && !self.wm.is_managed(w.id()) && w.is_minimized() && w.is_app_window())
            .map(|w| (w.id(), w.exe_path()))
            .collect();
        let primary = self.mons.iter().position(|m| m.primary).unwrap_or(0);
        self.wm
            .monitors
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let ws = self.wm.workspaces.get(&m.active_ws);
                let title = self
                    .wm
                    .focused
                    .filter(|f| self.wm.windows.get(f).is_some_and(|s| s.ws == m.active_ws))
                    .map(|f| Win::from_id(f).title())
                    .unwrap_or_default();
                bar::BarState {
                    workspaces: m
                        .channel
                        .iter()
                        .map(|id| (*id == m.active_ws, self.wm.windows.values().any(|s| s.ws == *id)))
                        .collect(),
                    title,
                    focused: self.wm.focused_monitor == i,
                    fullscreen: ws
                        .and_then(|w| w.fullscreen)
                        .is_some_and(|(_, mode)| mode == FullscreenMode::Full),
                    primary: i == primary,
                    minimized: {
                        // The shown workspace's minimized windows, in a stable order.
                        let mut v: Vec<(u64, String)> = self
                            .wm
                            .windows
                            .iter()
                            .filter(|(_, s)| s.minimized && s.ws == m.active_ws)
                            .map(|(id, _)| (*id, Win::from_id(*id).exe_path()))
                            .collect();
                        v.sort_by_key(|x| x.0);
                        if i == primary {
                            v.extend(unmanaged.iter().cloned());
                        }
                        v
                    },
                }
            })
            .collect()
    }

    pub(super) fn update_bars(&mut self) {
        if self.bars_allowed && self.cfg.bar.enabled {
            self.bars.update(&self.bar_states());
            self.last_bar_refresh = Instant::now();
        }
    }

    pub(super) fn win_monitor(&self, w: Win) -> Option<usize> {
        let ws = self.wm.windows.get(&w.id())?.ws;
        Some(self.wm.workspaces.get(&ws)?.monitor)
    }

    /// Offset by which a workspace slides out (the incoming one comes from the opposite side).
    pub(super) fn slide_offset(&self, mon: usize, dir: i32) -> Option<(i32, i32)> {
        let wk = self.mons.get(mon)?.work;
        match self.cfg.ws_style {
            WsAnimStyle::SlideVert => Some((0, -dir * wk.h)),
            WsAnimStyle::Slide => Some((-dir * wk.w, 0)),
            WsAnimStyle::None => None,
        }
    }

    /// Bring the real windows (and the overlay animation) in line with the WM state.
    pub(super) fn apply(&mut self, animate: bool) {
        // Under the overview the real windows just go to their place: it shows them meanwhile.
        let animate = animate && !overview::is_open();
        let slides = std::mem::take(&mut self.slides);
        let slide_of = |mon: Option<usize>| -> Option<i32> {
            let m = mon?;
            slides
                .iter()
                .rev()
                .find(|slide| slide.monitor == m)
                .map(|slide| slide.direction)
                .filter(|d| *d != 0)
        };
        let mut moves = std::mem::take(&mut self.extra_moves);
        let has_close = !moves.is_empty();
        let mut has_open = false;
        let mut hidden = HashSet::new();
        let mut parks = Vec::new();
        for (id, p) in self.wm.placements() {
            let w = Win::from_id(id);
            if !w.exists() {
                continue;
            }
            match p {
                Placement::Visible(frame) => {
                    if recovery::has_hidden_tab(w) && !self.tabs.pending.iter().any(|tab| tab.window == w) {
                        // Not now: the taskbar puts a new button on the monitor where the window is,
                        // and it is still parked off-screen. Once it is back on its monitor.
                        self.tabs.pending.push(event_loop::HiddenTab {
                            window: w,
                            since: Instant::now(),
                        });
                    }
                    // Never fight the user's mouse on the window being dragged.
                    if self.drag.is_some_and(|d| {
                        d.win == w && (d.mode == DragMode::Move || (d.mode == DragMode::Resize && !d.by_bind))
                    }) {
                        continue;
                    }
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
                    if self.opening.remove(&w) {
                        // New window: pop in at its slot (or appear there directly).
                        has_open = true;
                        if self.cfg.open_anim.enabled {
                            let from = to.scale_center(popin_scale(&self.cfg.open_anim));
                            moves.push(Move {
                                win: w,
                                from,
                                to,
                                alpha: (0, 255),
                            });
                        } else {
                            moves.push(Move::new(w, to, to));
                        }
                        continue;
                    }
                    let from = if was_parked {
                        // Incoming workspace slides in from the opposite side.
                        let mon = self.win_monitor(w);
                        match slide_of(mon).and_then(|d| self.slide_offset(mon.unwrap(), d)) {
                            Some((ox, oy)) => to.translate(-ox, -oy),
                            None => to,
                        }
                    } else {
                        shown
                    };
                    moves.push(Move::new(w, from, to));
                }
                Placement::Hidden => {
                    if let std::collections::hash_map::Entry::Vacant(e) = self.parked.entry(w) {
                        let r = w.window_rect();
                        e.insert(r);
                        recovery::park(w, r);
                        hidden.insert(w);
                        if self.cfg.taskbar_per_workspace {
                            taskbar::hide_tab(w);
                            recovery::tab_hidden(w);
                        }
                        parks.push((w, self.park_x, r.y));
                        let mon = self.win_monitor(w);
                        if let Some((ox, oy)) = slide_of(mon).and_then(|d| self.slide_offset(mon.unwrap(), d)) {
                            let shown = self.anim.displayed(w).unwrap_or(r);
                            moves.push(Move::new(w, shown, shown.translate(ox, oy)));
                        }
                    }
                }
            }
        }
        // Minimized windows are not parked, but their taskbar button follows their workspace too.
        if self.cfg.taskbar_per_workspace {
            let minimized: Vec<(Win, bool)> = self
                .wm
                .windows
                .iter()
                .filter(|(_, s)| s.minimized)
                .map(|(id, s)| (Win::from_id(*id), self.wm.is_ws_visible(s.ws)))
                .collect();
            for (w, shown) in minimized {
                let hidden_tab = recovery::has_hidden_tab(w);
                if !shown && !hidden_tab {
                    taskbar::hide_tab(w);
                    recovery::tab_hidden(w);
                } else if shown && hidden_tab {
                    // Minimized: no position to wait for, give it back now.
                    taskbar::show_tab(w);
                    recovery::tab_shown(w);
                }
            }
        }
        if moves.is_empty() && parks.is_empty() {
            self.refresh_dims();
            return;
        }
        let real: Vec<(Win, Rect)> = moves
            .iter()
            .filter(|m| !hidden.contains(&m.win) && !self.closing.contains(&m.win))
            .map(|m| (m.win, m.to))
            .collect();
        // Workspace switches use `workspaces`, closes `windowsOut`, opens `windowsIn`,
        // everything else `windowsMove`.
        self.anim.spec = if slides.iter().any(|slide| slide.direction != 0) {
            self.cfg.ws_anim
        } else if has_close {
            self.cfg.close_anim
        } else if has_open {
            self.cfg.open_anim
        } else {
            self.cfg.move_anim
        };
        // Dimming as it will be after this change (drawn by the overlay during the animation).
        self.refresh_dims();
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
            for w in self.anim.close_at_end.drain(..) {
                win::close_window(w);
            }
        }
        self.raise_floating();
        if self.drag.is_some() {
            // Again a moment later: activations of the windows shown finish asynchronously.
            self.raise_held();
            self.schedule_raise();
        }
        self.refresh_dims();
    }
}

/// Scale factor of a `popin N%` animation style (default 80 %).
pub(super) fn popin_scale(spec: &AnimSpec) -> f64 {
    match spec.style {
        AnimStyle::Popin(p) => p.clamp(0.05, 1.0),
        _ => 0.8,
    }
}
