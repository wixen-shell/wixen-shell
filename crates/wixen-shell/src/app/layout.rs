//! Carrying out the layout: animated placements of the windows, workspace slides, bars.

use super::ui::exec;
use super::*;

impl App {
    pub(super) fn handle(&mut self, mut fx: Effects) {
        self.focus_requests();
        for cmd in fx.exec.drain(..) {
            exec(&cmd);
            self.key_launch = Some(Instant::now());
        }
        if let Some(c) = fx.close {
            let w = Win::from_id(c);
            // (Not for an application that does not answer: making its image would wait for it. It
            // closes once it answers again.)
            let animated = self.cfg.close_anim.enabled && self.wm.is_shown(c) && w.is_visible() && win::answers(w);
            let frame = self
                .anim
                .displayed(w)
                .map_or_else(|| w.frame_rect(), |r| r.inset(w.invisible_borders()));
            let ghost = animated
                .then(|| compositor::ghost::capture(w, frame, self.park_x, frame.y))
                .flatten();
            if let Some(g) = ghost {
                // Closed right away; its still image pops out once it is really gone (never
                // before a "save changes?" the user may cancel): see `ghost_out`.
                let until = Instant::now() + Duration::from_secs(5);
                if let Some((old, ..)) = self.ghosts.insert(w, (g, frame, until)) {
                    win::close_window(old);
                }
                // The image covers the window before it is asked to close: gone first, it would
                // show what is behind for a few frames until the pop-out starts. (Held until it
                // is gone, refuses with a "save changes?" or takes too long: `check_closing`.)
                if !overview::is_open() && self.anim.manual_begin_at(&[(g, frame)]).is_ok() && self.anim.is_manual() {
                    self.close_hold = Some((w, Instant::now()));
                    if self.wm.focused == Some(c) && self.leaves_focus(w) {
                        win::focus_desktop();
                        // (For its "save changes?" to come to the front all the same.)
                        // SAFETY: no pointers.
                        let _ = unsafe { AllowSetForegroundWindow(w.pid()) };
                    }
                }
                win::close_window(w);
            } else if animated {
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
                    wrap: 0,
                    spec: Some(self.cfg.close_anim),
                    within: None,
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
        // (Not while a window or a workspace is held with the mouse: once it is dropped.)
        if fx.relayout && self.drag.is_none() && self.ws_drag.is_none() {
            fx.merge(self.wm.settle());
        }
        self.show_notices();
        let switched = fx.slides.iter().any(|slide| slide.direction != 0);
        self.slides.append(&mut fx.slides);
        self.wrap = fx.wrap.or(self.wrap);
        if fx.relayout {
            // Windows move: the close button found under the cursor may now be another window's
            // (or a closed one's); the next mouse move looks again.
            input::set_close_hot(None);
            // Bars first: one hidden for a fullscreen window must be gone before the animation
            // takes its picture (a bar hidden under the overlay shows as a grey placeholder).
            self.update_bars();
            // Before the animation too: its live pictures show the corners as they will be.
            self.update_fullscreen_corners();
            // A fullscreen window about to be parked loses the focus first, still on its monitor:
            // losing it off every monitor, a browser goes fullscreen on the main one.
            let leaving = win::foreground().filter(|f| {
                f.has_fullscreen_style()
                    && !self.parked.contains_key(f)
                    && self
                        .wm
                        .windows
                        .get(&f.id())
                        .is_some_and(|s| !self.wm.is_ws_visible(s.ws))
            });
            if let Some(f) = leaving {
                debug!(
                    "{:?} fullscreen, leaving with its workspace: focus to the desktop first",
                    f
                );
                win::focus_desktop();
            }
            self.apply(true);
        }
        // Restored windows not placed after all (the animation failed, a workspace not shown):
        // restored the usual way; one on a hidden workspace is then put away again.
        let mut hidden = false;
        for w in std::mem::take(&mut self.restoring) {
            if w.is_minimized() {
                win::restore_window(w);
                hidden |= self
                    .wm
                    .windows
                    .get(&w.id())
                    .is_some_and(|s| !self.wm.is_ws_visible(s.ws));
            }
        }
        if hidden {
            self.apply(false);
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
        // The focused window closed: with follow_mouse, the focus goes to the window the layout
        // now puts under the cursor, not the one focused before it. Otherwise the
        // next `killactive` closes a window the mouse is not on (the mouse did not move).
        // (Closed from the windows panel, the mouse is on the panel.)
        let refocus = std::mem::take(&mut self.refocus_cursor) && !self.panel_keeps;
        if refocus && self.cfg.follow_mouse && self.drag.is_none() {
            let (x, y) = win::cursor_pos();
            // (Never a window disabled by its open modal dialog: it would go above that dialog.)
            let under = self.wm.window_at(x, y).filter(|t| {
                Win::from_id(*t).is_enabled() && (self.cfg.follow_mouse_floating || !self.is_floating(Win::from_id(*t)))
            });
            if let Some(t) = under.filter(|t| fx.focus != Some(*t)) {
                debug!("focused window gone: focus to {:?} under the cursor", Win::from_id(t));
                let _ = self.wm.on_focus(t);
                fx.focus = Some(t);
            }
        }
        // Focus after the relayout so the target is already on screen (unparked).
        if let Some(f) = fx.focus {
            let w = Win::from_id(f);
            if self.panel_keeps {
                // (Once the windows panel closes: `keeping_panel`.)
            } else if self.anim.active() && w.ex_style().contains(WS_EX_TOPMOST) {
                // Activated now, an always-on-top window (a floating one, a workspace shown
                // again) jumps above the overlay, at its slot before its image: once it is over.
                self.stacking.focus_after = Some(w);
            } else {
                // (A newer focus wins over one still waiting for the end of an animation.)
                self.stacking.focus_after = None;
                win::focus_window(w);
                if self.anim.active() {
                    self.anim.raise();
                }
            }
        }
        self.update_borders();
        if self.keys {
            input::set_managed(self.wm.windows.keys().map(|id| *id as isize).collect());
        }
        self.update_bars();
        self.raise_floating();
        overview::raise();
        dock::raise();
        crate::ui::bar::raise();
        crate::ui::alert::raise();
    }

    /// Tell what was done with windows for lack of room (`wixen:overflow`), on their monitor.
    pub(super) fn show_notices(&mut self) {
        let notices = self.wm.take_notices();
        let Some(mon) = notices
            .last()
            .and_then(|n| self.mons.get(self.win_monitor(Win::from_id(n.win))?))
        else {
            return;
        };
        let line = |n: &wixen_core::wm::Notice| {
            let number = self.wm.ws_position(n.ws).map_or(0, |(_, number, _)| number);
            (tr().room)(n.kind, &super::ui::app_name(Win::from_id(n.win)), number)
        };
        let lines: Vec<String> = notices.iter().map(line).collect();
        debug!("room: {lines:?}");
        notify::show(&lines[..lines.len().min(6)], notify::Kind::Info, mon.work, 4);
    }

    pub(super) fn bar_states(&self) -> Vec<bar::BarState> {
        // Minimized windows Wixen-Shell does not manage (minimized before it started): on the main
        // monitor's bar, whatever its workspace.
        let unmanaged = &self.unmanaged_min;
        let primary = self.mons.iter().position(|m| m.primary).unwrap_or(0);
        self.wm
            .monitors
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let ws = self.wm.workspaces.get(&m.active_ws);
                let (title, title_exe, title_win) = self
                    .wm
                    .focused
                    .filter(|f| self.wm.windows.get(f).is_some_and(|s| s.ws == m.active_ws))
                    .map(|f| (Win::from_id(f).title(), Win::from_id(f).exe_path(), f))
                    .unwrap_or_else(|| {
                        // None here: something to click all the same, for the windows panel.
                        let count = match self.window_count(i) {
                            0 => String::new(),
                            n => (tr().windows_count)(n),
                        };
                        (count, String::new(), 0)
                    });
                bar::BarState {
                    workspaces: m
                        .channel
                        .iter()
                        .map(|id| {
                            (
                                *id == m.active_ws,
                                self.wm.windows.values().any(|s| s.ws == *id),
                                self.urgent
                                    .iter()
                                    .any(|u| self.wm.windows.get(&u.id()).is_some_and(|s| s.ws == *id)),
                            )
                        })
                        .collect(),
                    title,
                    title_exe,
                    title_win,
                    focused: self.wm.focused_monitor == i,
                    fullscreen: ws.is_some_and(|w| w.fullscreen.is_some()),
                    mode: ws.map(|w| w.mode()).unwrap_or_default(),
                    put_away: ws.and_then(|w| w.focus.as_ref()).map_or(0, |f| {
                        f.minimized
                            .iter()
                            .filter(|t| self.wm.windows.get(t).is_some_and(|s| s.minimized))
                            .count()
                    }),
                    primary: i == primary,
                    snapshots: self
                        .wm
                        .snapshots
                        .iter()
                        .map(|(n, s)| (*n, s.iter().all(|w| self.wm.is_ws_visible(*w))))
                        .collect(),
                    minimized: {
                        // The shown workspace's minimized windows, in a stable order.
                        let mut v: Vec<(u64, String)> = self
                            .wm
                            .windows
                            .iter()
                            .filter(|(_, s)| s.minimized && s.ws == m.active_ws)
                            .map(|(id, _)| (*id, super::ui::min_icon(Win::from_id(*id))))
                            .collect();
                        v.sort_by_key(|x| x.0);
                        if i == primary {
                            v.extend(unmanaged.iter().cloned());
                        }
                        v
                    },
                    pinned: self
                        .wm
                        .windows
                        .iter()
                        .filter(|(_, s)| s.minimized && s.pinned && s.ws == m.active_ws)
                        .map(|(id, _)| *id)
                        .collect(),
                    urgent: self.urgent.iter().map(|u| u.id()).collect(),
                }
            })
            .collect()
    }

    pub(super) fn update_bars(&mut self) {
        if self.bars_allowed && self.cfg.bar.enabled {
            if self
                .unmanaged_min_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
            {
                self.unmanaged_min = win::enum_windows()
                    .into_iter()
                    .filter(|w| !self.only_test && !self.wm.is_managed(w.id()) && w.is_minimized() && w.is_app_window())
                    .map(|w| (w.id(), super::ui::min_icon(w)))
                    .collect();
                self.unmanaged_min_at = Some(Instant::now());
            }
            self.bars.update(&self.bar_states());
            self.last_bar_refresh = Instant::now();
        }
        self.update_windows_panel();
        self.update_shelf();
        let main = self.mons.iter().find(|m| m.primary);
        let main = main.filter(|_| self.bars_allowed && !self.classic);
        let main = main.map(|m| (m.rect, m.work, m.dpi));
        crate::ui::gallery::update(main, &self.cfg.bar);
        let (corner, opacity) = (self.cfg.wallpaper.corner, self.cfg.dock_glass.opacity);
        crate::ui::corner::update(main, corner, &self.cfg.bar, opacity);
    }

    /// The minimized windows shown in the middle of each monitor whose shown workspace has no
    /// window on screen (`shelf`); not the pinned ones, which go with every workspace (one
    /// shown does not empty it either).
    fn update_shelf(&self) {
        let want: Vec<_> = self
            .wm
            .monitors
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let on_ws = || self.wm.windows.iter().filter(|(_, s)| s.ws == m.active_ws);
                if !self.bars_allowed || self.classic || on_ws().any(|(_, s)| !s.minimized && !s.pinned) {
                    return None;
                }
                let mut min: Vec<u64> = on_ws()
                    .filter(|(id, s)| !s.pinned && Win::from_id(**id).exists())
                    .map(|(id, _)| *id)
                    .collect();
                min.sort();
                let mon = self.mons.get(i)?;
                (!min.is_empty()).then_some((min, mon.work, mon.dpi))
            })
            .collect();
        crate::ui::shelf::update(&want, &self.cfg.bar, self.cfg.minimized_previews);
    }

    pub(super) fn win_monitor(&self, w: Win) -> Option<usize> {
        let ws = self.wm.windows.get(&w.id())?.ws;
        Some(self.wm.workspaces.get(&ws)?.monitor)
    }

    /// Offset by which a workspace slides out (the incoming one comes from the opposite side).
    pub(super) fn slide_offset(&self, mon: usize, dir: i32) -> Option<(i32, i32)> {
        // All the overlay's height: a floating bar's gap included, the windows leave the screen.
        let wk = self.cover(self.mons.get(mon)?);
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
        let mut plan = self.plan_placements(&slides);
        // The bars whose place changed go there with the windows.
        let bars = self.bars.take_moves();
        plan.moves
            .extend(bars.into_iter().map(|(w, from, to)| Move::new(w, from, to)));
        self.wrap = None;
        if plan.moves.is_empty() && plan.parks.is_empty() {
            self.refresh_dims();
            return;
        }
        let final_rects = self.final_rects(&plan);
        self.anim.spec = self.anim_spec_for(&slides, &plan);
        // Dimming as it will be after this change (drawn by the overlay during the animation).
        self.refresh_dims();
        self.run_placements(plan, final_rects, animate);
        self.raise_floating();
        if self.drag.is_some() {
            // Again a moment later: activations of the windows shown finish asynchronously.
            self.raise_held();
            self.schedule_raise();
        }
        self.refresh_dims();
    }

    /// Goes through the WM placements: parks / unparks the windows and collects the moves to animate.
    fn plan_placements(&mut self, slides: &[Slide]) -> Plan {
        let moves = std::mem::take(&mut self.extra_moves);
        let mut plan = Plan {
            has_close: !moves.is_empty(),
            moves,
            open: None,
            hidden: HashSet::new(),
            parks: Vec::new(),
            reframe: Vec::new(),
            scrolled: self.wm.scrolled.clone(),
        };
        for (id, placement) in self.wm.placements() {
            let w = Win::from_id(id);
            if !w.exists() {
                continue;
            }
            match placement {
                Placement::Visible(frame) => self.plan_visible(w, frame, slides, &mut plan),
                Placement::Hidden => self.plan_hidden(w, slides, &mut plan),
            }
        }
        // The minimized ones go towards their icon. (Drawn only now: the icon of a window restored by the
        // same change is gone from then on.)
        let minimized = |m: &Move| self.wm.windows.get(&m.win.id()).is_some_and(|s| s.minimized);
        if plan.moves.iter().any(minimized) {
            crate::ui::bar::draw_now();
            for m in plan.moves.iter_mut().filter(|m| minimized(m)) {
                m.to = popped(m.from, &self.cfg.minimize_anim, crate::ui::bar::icon_center(m.win.id()));
            }
        }
        plan
    }

    /// A window shown at `frame`: unpark it if needed and add its move (pop-in, slide-in or plain move).
    fn plan_visible(&mut self, w: Win, frame: Rect, slides: &[Slide], plan: &mut Plan) {
        // Never fight the user's mouse on the window being dragged.
        if self
            .drag
            .is_some_and(|drag| drag.win == w && (drag.mode == DragMode::Move || !drag.by_bind))
        {
            return;
        }
        // Read again each time: it changes (mstsc: maximized at first, then its session size).
        // (Not in fullscreen: no maximum then.)
        let fullscreen = self.is_fullscreen(w);
        if let Some(max) = self.max_sizes.get_mut(&w).filter(|_| !fullscreen) {
            if let Some(read) = win::max_window_size(w) {
                let real = w.window_rect();
                *max = next_max(*max, read, (real.w, real.h));
            }
        }
        let mut to = self.within_max(w, w.window_rect_for(frame));
        let was_parked = self.parked.remove(&w).is_some();
        if was_parked {
            recovery::unpark(w);
            if w.lost_borders() {
                plan.reframe.push(w);
            }
            self.unpark_owned(w);
        }
        let real = w.window_rect();
        let shown_at = self.shown_at.remove(&w);
        let shown = self.anim.displayed(w).or(shown_at).unwrap_or(real);
        // (A new window that opened right at its slot still pops in, now and not on a later layout.)
        let opening = self.opening.remove(&w);
        if !was_parked && opening.is_none() && real == to && shown == to {
            return;
        }
        // A floating window shown at its own frame, elsewhere than where it was last asked to go
        // with the same target, placed or sized itself (a dialog fitting its content) or refused
        // (one that keeps its size, or a process Windows protects from Wixen-Shell): its frame
        // follows it, instead of an animation towards the old one on every placement, undone at
        // its end. (Not while it animates or hangs: its position may not be applied yet.)
        let plain_floating = self
            .wm
            .windows
            .get(&w.id())
            .is_some_and(|s| s.floating && s.float_rect == frame);
        if plain_floating {
            let refused = !was_parked
                && opening.is_none()
                && !self.anim.animates(w)
                && self.float_asked.get(&w) == Some(&to)
                && !unsafe { IsHungAppWindow(w.hwnd()) }.as_bool();
            if refused {
                debug!(
                    "{:?} '{}' placed itself at {real:?}: its floating frame follows",
                    w,
                    w.title()
                );
                // (`center`: at its size, centered again; refused there too, left where it is.)
                let next = w.window_rect_for(self.follow_floating(w));
                if next == to || next == real {
                    self.wm.set_float_rect(w.id(), w.frame_rect());
                    self.float_asked.insert(w, real);
                    return;
                }
                to = next;
            }
            self.float_asked.insert(w, to);
        } else {
            // (Not at its own frame: fullscreen, enlarged by `focus`. Back there, asked anew.)
            self.float_asked.remove(&w);
        }
        if let Some(spec) = opening {
            // New window: pop in at its slot (or appear there directly). Restored, it comes from its icon.
            plan.open = Some(spec);
            if spec.enabled {
                let icon = crate::ui::bar::icon_center(w.id()).filter(|_| !self.from_shelf);
                let from = popped(to, &spec, icon);
                plan.moves.push(Move {
                    alpha: (0, 255),
                    ..Move::new(w, from, to)
                });
            } else {
                plan.moves.push(Move::new(w, to, to));
            }
            return;
        }
        let column = plan.scrolled.get(&w.id()).filter(|_| was_parked);
        let from = if was_parked {
            // Incoming workspace slides in from the opposite side; a column from where it was beside the
            // screen, or still is on its way there.
            let beside = column.map(|f| self.anim.displayed(w).unwrap_or_else(|| w.window_rect_for(*f)));
            self.slid_rect(w, slides, to, -1).or(beside).unwrap_or(to)
        } else {
            shown
        };
        // The workspace going around in a rotation leaves on one side and comes in on the other.
        let ws = self.wm.windows.get(&w.id()).map(|s| s.ws);
        let wrap = self.wrap.filter(|(id, _)| Some(*id) == ws).map_or(0, |(_, dx)| dx);
        plan.moves.push(Move {
            wrap,
            within: column.and_then(|_| self.own_cover(w)),
            ..Move::new(w, from, to)
        });
    }

    /// What the overlay of `w`'s monitor covers.
    fn own_cover(&self, w: Win) -> Option<Rect> {
        Some(self.cover(self.mons.get(self.win_monitor(w)?)?))
    }

    /// `w` covers its workspace's monitor (`fullscreen`).
    pub(super) fn is_fullscreen(&self, w: Win) -> bool {
        self.wm
            .windows
            .get(&w.id())
            .and_then(|s| self.wm.workspaces.get(&s.ws))
            .is_some_and(|ws| ws.fullscreen == Some(w.id()))
    }

    /// Window rect `to` for `w`, at most its maximum size if it has one (mstsc: its session size;
    /// none in fullscreen).
    pub(super) fn within_max(&self, w: Win, to: Rect) -> Rect {
        match self.max_sizes.get(&w).filter(|_| !self.is_fullscreen(w)) {
            Some(&max) => at_most_scrolled(to, max, win::hscroll_height(w)),
            None => to,
        }
    }

    /// Floating window `w` placed or sized itself: its floating frame becomes where it is, or
    /// that size centered on its monitor with the `center` rule. Returns the new frame.
    pub(super) fn follow_floating(&mut self, w: Win) -> Rect {
        let frame = w.frame_rect();
        let centered = self.wm.windows.get(&w.id()).is_some_and(|s| s.centered);
        let work = self
            .win_monitor(w)
            .and_then(|m| self.wm.monitors.get(m))
            .map(|m| m.work)
            .filter(|_| centered);
        let target = work.map_or(frame, |work| frame.centered_in(work));
        self.wm.set_float_rect(w.id(), target);
        target
    }

    /// A window on a hidden workspace: park it off-screen (once) and slide it out with its workspace. A
    /// column out of the screen too: it goes beside it.
    fn plan_hidden(&mut self, w: Win, slides: &[Slide], plan: &mut Plan) {
        // Restored out of the screen (the `focus` mode left for `scrolling`): on its monitor first, under
        // the overlay, then parked like the others (`run_placements`).
        let restored = if self.restoring.contains(&w) && w.is_minimized() {
            self.opening.remove(&w);
            self.parked.remove(&w);
            let work = self.win_monitor(w).and_then(|m| self.mons.get(m)).map(|m| m.work);
            work.zip(w.normal_rect()).map(|(m, r)| Rect::new(m.x, m.y, r.w, r.h))
        } else {
            None
        };
        if let std::collections::hash_map::Entry::Vacant(entry) = self.parked.entry(w) {
            let rect = restored.unwrap_or_else(|| w.window_rect());
            entry.insert(rect);
            recovery::park(w, rect);
            plan.hidden.insert(w);
            plan.parks.push((w, self.park_x, rect.y));
            let shown = self.anim.displayed(w).unwrap_or(rect);
            let column = self.wm.scrolled.get(&w.id()).filter(|_| restored.is_none());
            let column = column.map(|f| w.window_rect_for(*f));
            if let Some(out) = self.slid_rect(w, slides, shown, 1).or(column) {
                plan.moves.push(Move {
                    within: column.and_then(|_| self.own_cover(w)),
                    ..Move::new(w, shown, out)
                });
            }
            // The windows it owns that Wixen-Shell does not manage (mstsc's connection bar) go
            // with it: they would stay on screen, over the next workspace.
            // (Now, without asking them: mstsc's keeps itself in place otherwise.)
            let mut owned = Vec::new();
            for o in win::enum_windows() {
                let r = o.window_rect();
                if o.owner() == Some(w) && o.is_visible() && !r.is_empty() && !self.wm.is_managed(o.id()) {
                    debug!("{:?} [{}] at {r:?}, owned by {:?}: parked with it", o, o.class(), w);
                    recovery::park(o, r);
                    self.parked_owned.insert(o, (w, r));
                    owned.push((o, self.park_x, r.y));
                }
            }
            win::move_windows_unvetoed(&owned);
        }
    }

    /// Unmanaged window `w`, owned by a parked window, shown or moved back on screen by its
    /// application (mstsc's connection bar): parked with its owner, to come back where it was
    /// last on screen. Returns whether its owner is parked.
    pub(super) fn park_owned_late(&mut self, w: Win) -> bool {
        if self.parked.is_empty() || !w.is_visible() {
            return false;
        }
        let Some(owner) = w.owner().filter(|o| self.parked.contains_key(o)) else {
            return false;
        };
        let r = w.window_rect();
        if r.x < self.park_x {
            debug!("{:?} [{}] owned by parked {:?}: parked too", w, w.class(), owner);
            recovery::park(w, r);
            self.parked_owned.insert(w, (owner, r));
            win::move_windows_unvetoed(&[(w, self.park_x, r.y)]);
        }
        true
    }

    /// The windows `w` owns, parked with it, back where they were.
    pub(super) fn unpark_owned(&mut self, w: Win) {
        let back: Vec<Win> = self
            .parked_owned
            .iter()
            .filter(|(_, (owner, _))| *owner == w)
            .map(|(o, _)| *o)
            .collect();
        let mut moves = Vec::new();
        for o in back {
            recovery::unpark(o);
            if let Some((_, r)) = self.parked_owned.remove(&o).filter(|_| o.exists()) {
                moves.push((o, r.x, r.y));
            }
        }
        win::move_windows_unvetoed(&moves);
    }

    /// Rect `r` of `w` with its workspace slid out of the screen in this change (`side` 1: the
    /// side it leaves by, -1: the side it comes in from), if its monitor slides. `slidevert` also
    /// shrinks the whole workspace around its center, so it zooms back to full size as it lands.
    fn slid_rect(&self, w: Win, slides: &[Slide], r: Rect, side: i32) -> Option<Rect> {
        let monitor = self.win_monitor(w)?;
        let direction = slide_direction(slides, monitor)?;
        let (ox, oy) = self.slide_offset(monitor, direction)?;
        let r = match self.cfg.ws_style {
            WsAnimStyle::SlideVert => r.scale_around(self.cover(self.mons.get(monitor)?).center(), SLIDE_ZOOM),
            _ => r,
        };
        Some(r.translate(side * ox, side * oy))
    }

    /// Final rects of the moved windows that stay on screen (not parked, not closing, not
    /// minimizing: one `minimize_animated` asks only in the commit would first be shrunk to the
    /// end of its pop-out, seen when its app is slow to minimize or ignores it, as Teams does).
    fn final_rects(&self, plan: &Plan) -> Vec<(Win, Rect)> {
        plan.moves
            .iter()
            .filter(|m| {
                !plan.hidden.contains(&m.win)
                    && !self.closing.contains(&m.win)
                    && !self.minimizing.contains(&m.win)
                    && (!m.win.is_minimized() || self.restoring.contains(&m.win))
            })
            .map(|m| (m.win, m.to))
            .collect()
    }

    /// Animation settings for this change.
    fn anim_spec_for(&self, slides: &[Slide], plan: &Plan) -> AnimSpec {
        // Workspace switches use `workspaces`, opens `windowsIn` (restores: `windowsMinimize`, if set),
        // everything else `windowsMove`. (The windows that pop out have theirs: `Move::spec`.)
        if slides.iter().any(|slide| slide.direction != 0) {
            self.cfg.ws_anim
        } else {
            plan.open.unwrap_or(self.cfg.move_anim)
        }
    }

    /// Moves the real windows to their final place: through the animator, or at once (then the
    /// windows waiting for the end of their close animation are closed right away).
    fn run_placements(&mut self, plan: Plan, final_rects: Vec<(Win, Rect)>, animate: bool) {
        let Plan {
            moves,
            hidden,
            parks,
            reframe,
            has_close,
            ..
        } = plan;
        // Minimized windows brought back by `restore_animated`: restored at their slot once the
        // overlay covers it (workspace coordinates: from the main monitor's work area), at their
        // size as minimized, then sized to it with the others (`set_window_rects`).
        let origin = self.mons.iter().find(|m| m.primary).map_or(Rect::default(), |m| m.work);
        // (Those out of the screen too, before they are parked: see `plan_hidden`.)
        let parked = hidden.iter().filter_map(|w| Some((*w, *self.parked.get(w)?)));
        let restores: Vec<(Win, Rect)> = final_rects
            .iter()
            .copied()
            .chain(parked)
            .filter(|(w, _)| self.restoring.contains(w))
            .map(|(w, r)| (w, r.translate(-origin.x, -origin.y)))
            .collect();
        // Windows minimized by `minimize_animated`: asked once the overlay covers them (Windows
        // hides a window the moment it minimizes, before its pop-out could start).
        let minimize = std::mem::take(&mut self.minimizing);
        let animate = animate && (self.anim.spec.enabled || has_close);
        let leave_focus = animate && minimize.iter().any(|w| self.leaves_focus(*w));
        let commit = || {
            for (w, r) in &restores {
                win::restore_to(*w, *r);
            }
            if leave_focus {
                win::focus_desktop();
            }
            for w in &minimize {
                win::minimize_window(*w);
            }
            win::set_window_rects(&final_rects, true);
            crate::ui::bar::paint_moved(&final_rects);
            for w in &reframe {
                win::refresh_frame(*w);
            }
            win::park_windows(&parks);
        };
        if animate {
            self.anim.order_hint = self.pile().0.into_iter().map(Win::from_id).collect();
            if let Err(e) = self.anim.start(moves, &hidden, commit) {
                warn!("animation failed: {e:#}");
            }
            if leave_focus {
                self.stacking.focus_after = self.wm.focused.map(Win::from_id);
            }
            self.minimize_sent.extend(&minimize);
            // Restored always-on-top (Teams), it can be above the overlay.
            if !restores.is_empty() && self.anim.active() {
                self.anim.raise();
            }
        } else {
            commit();
            for w in self.anim.close_at_end.drain(..) {
                win::close_window(w);
            }
        }
    }
}

/// What `App::apply` does to the real windows, gathered from the WM placements.
struct Plan {
    /// Animated moves (starting with the close animations queued in `extra_moves`).
    moves: Vec<Move>,
    /// Windows parked by this change.
    hidden: HashSet<Win>,
    /// Off-screen positions of the parked windows: (window, x, y).
    parks: Vec<(Win, i32, i32)>,
    /// A window plays its close animation.
    has_close: bool,
    /// A window opened or restored pops in, with this animation.
    open: Option<AnimSpec>,
    /// Windows back from a hidden workspace without their invisible borders: their frame is
    /// computed again on screen (only theirs: an application may draw its whole window again).
    reframe: Vec<Win>,
    /// Where the columns out of the screen were before this change.
    scrolled: HashMap<u64, Rect>,
}

/// Size of a workspace out of the screen in a `slidevert` switch (it zooms to full size as it lands).
const SLIDE_ZOOM: f64 = 0.8;

/// Direction in which `monitor` switches workspaces in this change (the last slide wins), if it does.
fn slide_direction(slides: &[Slide], monitor: usize) -> Option<i32> {
    slides
        .iter()
        .rev()
        .find(|slide| slide.monitor == monitor)
        .map(|slide| slide.direction)
        .filter(|direction| *direction != 0)
}

/// Scale factor of a `popin N%` animation style.
pub(super) fn popin_scale(spec: &AnimSpec) -> f64 {
    let AnimStyle::Popin(p) = spec.style;
    p.clamp(0.05, 1.0)
}

/// `r` at the small end of its pop-in or pop-out: in its place, or drawn towards `icon`.
fn popped(r: Rect, spec: &AnimSpec, icon: Option<(i32, i32)>) -> Rect {
    r.scale_around(icon.unwrap_or(r.center()), popin_scale(spec))
}

/// A window's maximum size (window rect) from the one known, the one it gives now and its size
/// now. A larger one is believed only from a window at its known maximum: smaller, mstsc counts
/// its scrollbars in it (17 px more), then refuses that size, and the position with it.
fn next_max(known: (i32, i32), read: (i32, i32), size: (i32, i32)) -> (i32, i32) {
    if size.0 >= known.0 && size.1 >= known.1 {
        read
    } else {
        (read.0.min(known.0), read.1.min(known.1))
    }
}

/// `to` at most `max` (its maximum without scrollbars), as much higher as a horizontal scrollbar
/// (`sb`) when narrower: mstsc shows one then, which takes its height from the picture. (Not the
/// other way round: lower, it refuses a width beyond its maximum, and the position with it.)
fn at_most_scrolled(to: Rect, (mw, mh): (i32, i32), sb: i32) -> Rect {
    to.at_most(mw, mh + if to.w < mw { sb } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::{at_most_scrolled, next_max, popped};
    use wixen_core::anim::{AnimSpec, AnimStyle};
    use wixen_core::geom::Rect;

    #[test]
    fn a_minimized_window_shrinks_towards_its_icon() {
        let spec = AnimSpec {
            style: AnimStyle::Popin(0.9),
            ..Default::default()
        };
        let r = Rect::new(100, 200, 1000, 800);
        // No icon: in its place.
        assert_eq!(popped(r, &spec, None), Rect::new(150, 240, 900, 720));
        // Its icon at the top right: same size, a tenth of the way there.
        assert_eq!(popped(r, &spec, Some((1600, 0))), Rect::new(250, 180, 900, 720));
    }

    #[test]
    fn maximum_leaves_room_for_a_horizontal_scrollbar() {
        let (max, sb) = ((1456, 939), 17);
        // Narrow tile: a horizontal scrollbar, as much higher.
        assert_eq!(
            at_most_scrolled(Rect::new(0, 0, 900, 1042), max, sb),
            Rect::new(0, 43, 900, 956)
        );
        // Low tile: no wider (refused).
        assert_eq!(
            at_most_scrolled(Rect::new(0, 0, 1900, 500), max, sb),
            Rect::new(222, 0, 1456, 500)
        );
        // Large tile: neither.
        assert_eq!(
            at_most_scrolled(Rect::new(0, 0, 1900, 1042), max, sb),
            Rect::new(222, 51, 1456, 939)
        );
    }

    #[test]
    fn larger_maximum_believed_only_at_the_known_one() {
        let known = (1456, 939);
        // Shrunk for a drag: scrollbars counted, ignored.
        assert_eq!(next_max(known, (1473, 956), (1152, 625)), known);
        // At its maximum: a larger session is believed.
        assert_eq!(next_max(known, (1936, 1119), known), (1936, 1119));
        // Smaller is always believed (maximized at first, then its session size).
        assert_eq!(next_max((3840, 2160), known, (1152, 625)), known);
    }
}
