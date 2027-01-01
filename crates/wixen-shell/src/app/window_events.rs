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
        let managed = self.wm.is_managed(w.id());
        if self.watch_taskbar(ev, w, managed) {
            return;
        }
        if ev == EVENT_OBJECT_DESTROY {
            self.clear_urgent(w);
        }
        match ev {
            EVENT_OBJECT_CREATE => self.on_created(w),
            events::EVENT_FLASH => self.on_flash(w, managed),
            // (mstsc shows or puts back its connection bar while its own window is parked.)
            EVENT_OBJECT_SHOW | EVENT_OBJECT_LOCATIONCHANGE if !managed && self.park_owned_late(w) => {}
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => self.on_shown(w, managed),
            EVENT_OBJECT_DESTROY if managed => self.keeping_panel(|app| app.on_destroyed(w, true)),
            EVENT_OBJECT_DESTROY => self.on_destroyed(w, false),
            // A veiled window waiting for its title (Firefox's first one) is managed at once.
            EVENT_OBJECT_NAMECHANGE if !managed && veil::is_veiled(w) => self.on_shown(w, false),
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED if managed => self.keeping_panel(|app| app.on_hidden(w, true)),
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => self.on_hidden(w, false),
            EVENT_SYSTEM_MINIMIZESTART if managed => self.keeping_panel(|app| app.on_minimize_start(w)),
            EVENT_SYSTEM_MINIMIZEEND if managed => self.on_minimize_end(w),
            EVENT_SYSTEM_FOREGROUND => self.on_foreground(w, managed),
            EVENT_SYSTEM_MOVESIZESTART if managed && self.drag.is_none() => self.on_move_size_start(w),
            EVENT_SYSTEM_MOVESIZESTART if self.drag.is_none() => self.on_new_dragged(w),
            EVENT_SYSTEM_MOVESIZEEND if managed => self.on_drag_end(w),
            // Dragged, then no longer managed (hidden meanwhile): the drag still has to end.
            EVENT_SYSTEM_MOVESIZEEND => self.cancel_drag(w),
            EVENT_OBJECT_LOCATIONCHANGE if self.drag.is_some_and(|d| d.win == w && !d.by_bind) => {
                self.on_drag_motion(w)
            }
            // Fullscreen by itself, or no longer (its style changes, then it moves).
            EVENT_OBJECT_LOCATIONCHANGE if managed && self.repark_if_back(w) => {}
            EVENT_OBJECT_LOCATIONCHANGE if managed && self.check_app_fullscreen(w) => {}
            EVENT_OBJECT_LOCATIONCHANGE if managed && self.drag.is_none() && w.is_maximized() => self.on_maximized(w),
            // (Not while a workspace is dragged: it moves its windows on purpose.)
            EVENT_OBJECT_LOCATIONCHANGE if managed && self.drag.is_none() && self.ws_drag.is_none() => {
                if self.candidates.settling.contains_key(&w) {
                    self.on_settling_moved(w);
                }
                self.on_floating_moved(w);
            }
            _ => {}
        }
    }

    /// The taskbar is hidden: Explorer shows it again now and then. Returns true when the
    /// event was the taskbar showing itself (fully handled: nothing else to do).
    fn watch_taskbar(&mut self, ev: u32, w: Win, managed: bool) -> bool {
        if ev == EVENT_OBJECT_SHOW && !managed && !self.only_test && taskbar::is_taskbar_class(&w.class()) {
            taskbar::on_taskbar_shown(w.hwnd());
            return true;
        }
        false
    }

    /// A window was shown or uncloaked: manage it if it qualifies, otherwise check it again later.
    fn on_shown(&mut self, w: Win, managed: bool) {
        if managed {
            return;
        }
        if !self.take_in(w) {
            self.lift_refused(w);
            self.place_popup(w);
            self.consider_later(w);
        }
    }

    /// A window just managed moved: one that took itself to another monitor (restoring its last
    /// position after showing: Firefox...) is put back in its place.
    fn on_settling_moved(&mut self, w: Win) {
        if self
            .candidates
            .settling
            .get(&w)
            .is_none_or(|until| *until <= Instant::now())
        {
            self.candidates.settling.remove(&w);
            return;
        }
        let shown = self
            .wm
            .windows
            .get(&w.id())
            .is_some_and(|s| !s.minimized && self.wm.is_ws_visible(s.ws));
        let Some(own) = self.win_monitor(w).filter(|_| shown && !self.parked.contains_key(&w)) else {
            return;
        };
        let (cx, cy) = w.frame_rect().center();
        // (Off every monitor: parked, or moved by an animation.)
        let Some(now_on) = self.wm.monitors.iter().position(|m| m.full.contains(cx, cy)) else {
            return;
        };
        if now_on != own {
            debug!(
                "{:?} '{}' moved itself to monitor {now_on} after opening: back to {own}",
                w,
                w.title()
            );
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
        }
    }

    /// A floating window moved or resized itself (mstsc showing its options): its floating
    /// frame follows it once it has settled (`check_float_moves`).
    fn on_floating_moved(&mut self, w: Win) {
        if self.wm.windows.get(&w.id()).is_some_and(|s| s.floating) {
            self.float_moved.insert(w, Instant::now());
            if self.float_timer == 0 {
                self.float_timer = unsafe { SetTimer(None, 0, 50, None) };
            }
        }
    }

    /// Floating windows that moved or resized themselves, settled for `FLOAT_SETTLE`: their
    /// floating frame becomes where they are, centered again with the `center` rule. Noticed
    /// only at the next placement, one would not be centered, and parked meanwhile it would
    /// come back at its former size. Settled first: an application resizing in steps (mstsc:
    /// 245, 470 then 486 px high) would otherwise be held at a step's size by the move that
    /// centers it. (Not a move of Wixen-Shell's: where it was last asked to go.)
    pub(super) fn check_float_moves(&mut self) {
        if self.float_moved.is_empty() {
            stop_timer(&mut self.float_timer);
            return;
        }
        // Not while anything moves: checked once it is over.
        if self.anim.active() || self.drag.is_some() || self.ws_drag.is_some() {
            return;
        }
        let now = Instant::now();
        let settled: Vec<Win> = self
            .float_moved
            .iter()
            .filter(|(_, at)| now.duration_since(**at) >= FLOAT_SETTLE)
            .map(|(w, _)| *w)
            .collect();
        let (mut relayout, mut followed) = (false, false);
        for w in settled {
            self.float_moved.remove(&w);
            let Some(s) = self.wm.windows.get(&w.id()) else {
                continue;
            };
            // Shown at its floating frame (not fullscreen, not enlarged by `focus`, not on a
            // hidden workspace).
            let plain = s.floating
                && !s.zoomed
                && !s.minimized
                && self.wm.is_ws_visible(s.ws)
                && self
                    .wm
                    .workspaces
                    .get(&s.ws)
                    .is_some_and(|ws| ws.fullscreen != Some(w.id()));
            let float_rect = s.float_rect;
            if !plain || self.parked.contains_key(&w) || w.is_minimized() || w.is_maximized() {
                continue;
            }
            let (real, frame) = (w.window_rect(), w.frame_rect());
            if real.is_empty() || self.float_asked.get(&w) == Some(&real) || frame == float_rect {
                continue;
            }
            debug!(
                "{:?} '{}' moved or resized itself to {real:?}: its floating frame follows",
                w,
                w.title()
            );
            self.float_asked.insert(w, real);
            relayout |= self.follow_floating(w) != frame;
            followed = true;
        }
        if relayout {
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
        } else if followed {
            // (Its size decides whether it dims what is behind it.)
            self.refresh_dims();
        }
    }

    /// A window was destroyed: forget it everywhere (candidates, drag, parking, the WM), managed
    /// or not any more (its handle may be given to another window later).
    fn on_destroyed(&mut self, w: Win, managed: bool) {
        self.candidates.preplaced.remove(&w);
        self.candidates.waiting.remove(&w);
        self.candidates.settling.remove(&w);
        self.opening.remove(&w);
        self.silent_new.remove(&w);
        self.borders.colors.remove(&w);
        self.max_sizes.remove(&w);
        self.float_asked.remove(&w);
        self.float_moved.remove(&w);
        self.close_sent.remove(&w);
        recovery::destroyed(w);
        self.release(w);
        if managed {
            debug!("destroyed {:?}", w);
            let ghost = self.ghost_out(w);
            let fx = self.remove_managed(w.id());
            self.handle(Effects {
                relayout: fx.relayout || ghost,
                ..fx
            });
        }
    }

    /// `w` asked to close is gone: its still image pops out (with the next layout). Returns
    /// whether there was one.
    fn ghost_out(&mut self, w: Win) -> bool {
        let Some((g, from, _)) = self.ghosts.remove(&w) else {
            return false;
        };
        // (Its image held over it since the close request: the pop-out takes over from there.)
        if self.close_hold.take_if(|(h, _)| *h == w).is_some() {
            self.anim.manual_end();
        }
        self.closing.insert(g);
        self.extra_moves.push(Move {
            win: g,
            from,
            to: from.scale_center(super::layout::popin_scale(&self.cfg.close_anim)),
            alpha: (255, 0),
            wrap: 0,
            spec: Some(self.cfg.close_anim),
        });
        self.anim.close_at_end.push(g);
        true
    }

    /// Ask `w` to close (overview, dock, bar): a minimized window that hides itself then (Teams,
    /// Arke: closed to the tray) is no longer managed, see `on_hidden`.
    pub(super) fn close_asked(&mut self, w: Win) {
        // (A close declined, by a "save?" dialog cancelled: its mark expires.)
        self.close_sent.retain(|_, t| t.elapsed() < CLOSE_HIDE_DELAY);
        debug!("close {:?} '{}'", w, w.title());
        self.close_sent.insert(w, Instant::now());
        win::close_window(w);
    }

    /// `id` was just asked to close (`close_asked`): the dock and the overview leave it out, an
    /// application may paint it white or activate it meanwhile (Teams).
    pub(super) fn closing(&self, id: u64) -> bool {
        self.close_sent
            .get(&Win::from_id(id))
            .is_some_and(|t| t.elapsed() < CLOSE_HIDE_DELAY)
    }

    /// A window was hidden or cloaked: stop managing it, unless it is only minimized.
    fn on_hidden(&mut self, w: Win, managed: bool) {
        let id = w.id();
        // Hidden just after we asked it to close: closed (to the tray), even minimized.
        let closed = self
            .close_sent
            .remove(&w)
            .is_some_and(|t| t.elapsed() < CLOSE_HIDE_DELAY);
        // Windows hides / cloaks some apps when they are minimized (UWP / XAML: Settings,
        // Terminal, Explorer...): they still exist and stay on their workspace.
        let minimized = !closed && (w.is_minimized() || self.wm.windows.get(&id).is_some_and(|state| state.minimized));
        // (A parked window is only moved off-screen: hidden, it hid itself, e.g. closed to the tray.)
        if managed && !minimized && (!w.is_visible() || w.is_cloaked()) {
            if let Some(rect) = self.release(w) {
                // Shown again later, it must not appear off-screen.
                win::set_window_rects(&[(w, rect)], true);
            }
            let ghost = self.ghost_out(w);
            let fx = self.remove_managed(id);
            self.handle(Effects {
                relayout: fx.relayout || ghost,
                ..fx
            });
        }
    }

    /// A managed window that went fullscreen by itself (mstsc, a browser's F11, a borderless
    /// game: no title bar nor border any more) is fullscreen on its workspace for Wixen-Shell too:
    /// the whole monitor, over the bar, gone with its workspace. Back with its title bar, it is no
    /// longer. Returns whether that changed.
    /// `w`, parked with its hidden workspace, came back on a monitor by itself (a browser in
    /// fullscreen, losing the focus off every monitor, goes back to the main one): parked again,
    /// not asked. Returns whether it was.
    fn repark_if_back(&mut self, w: Win) -> bool {
        if !self.parked.contains_key(&w) {
            return false;
        }
        let r = w.window_rect();
        if !self.mons.iter().any(|m| m.rect.intersects(&r)) {
            return false;
        }
        debug!("{:?} '{}' parked, came back at {r:?}: parked again", w, w.title());
        win::move_windows_unvetoed(&[(w, self.park_x, r.y)]);
        true
    }

    pub(super) fn check_app_fullscreen(&mut self, w: Win) -> bool {
        let on = w.has_fullscreen_style();
        // Shrunk under the cursor, it leaves its fullscreen (mstsc): it gets it back where dropped.
        if on == self.app_fullscreen.contains(&w) || self.drag.is_some_and(|d| d.win == w) {
            return false;
        }
        if on {
            self.app_fullscreen.insert(w);
        } else {
            self.app_fullscreen.remove(&w);
            // It went back to its former place: it leaves the monitor it covered from there.
            if let Some(f) = self.wm.last_rect(w.id()) {
                self.shown_at.insert(w, w.window_rect_for(f));
            }
        }
        debug!("{:?} '{}' fullscreen by itself: {on}", w, w.title());
        let fx = self.wm.set_fullscreen(w.id(), on);
        self.handle(fx);
        true
    }

    /// `w` leaves the WM: end its drag and forget its parking.
    /// Returns where it was before being parked, if it was.
    fn release(&mut self, w: Win) -> Option<Rect> {
        self.cancel_drag(w);
        recovery::unpark(w);
        self.app_fullscreen.remove(&w);
        self.shown_at.remove(&w);
        self.unpark_owned(w);
        self.parked.remove(&w)
    }

    /// Minimize `w` from Wixen-Shell (bind, dock, bar): its pop-out starts first, and Windows is
    /// asked to minimize it once the overlay covers it (`run_placements`). Asked first, Windows
    /// hides it at once: gone for a few frames before the pop-out shows it again.
    pub(super) fn minimize_animated(&mut self, w: Win) {
        let shown = self
            .wm
            .windows
            .get(&w.id())
            .is_some_and(|s| !s.minimized && self.wm.is_ws_visible(s.ws));
        if !shown || !self.cfg.minimize_anim.enabled || overview::is_open() || w.is_minimized() {
            win::minimize_window(w);
            return;
        }
        debug!("minimize {:?} '{}' under its pop-out", w, w.title());
        self.minimizing.push(w);
        self.on_minimize_start(w);
    }

    /// A managed window starts minimizing (or is about to, see `minimize_animated`).
    fn on_minimize_start(&mut self, w: Win) {
        // (Minimized by `minimize_animated`: its pop-out already played or plays.)
        if self.wm.windows.get(&w.id()).is_some_and(|s| s.minimized) {
            return;
        }
        debug!("minimize {:?} '{}'", w, w.title());
        let shown_ws = self.pop_out(w);
        let fx = self.wm.set_minimized(w.id(), true);
        // The last one shown: Windows activates a window on another monitor next.
        if let Some(ws) = self.wm.windows.get(&w.id()).map(|s| s.ws).filter(|_| shown_ws) {
            self.note_if_emptied(ws);
        }
        self.handle(fx);
    }

    /// Windows' own animation is off (see `decorate`): minimized `w` pops out as when closed, drawn
    /// from its last image (DWM keeps it while minimized). Returns whether its workspace is shown.
    fn pop_out(&mut self, w: Win) -> bool {
        let shown_ws = self
            .wm
            .windows
            .get(&w.id())
            .is_some_and(|s| self.wm.is_ws_visible(s.ws));
        let shown = self
            .anim
            .displayed(w)
            .or_else(|| self.wm.last_rect(w.id()).map(|f| w.window_rect_for(f)));
        if let Some(from) = shown.filter(|_| self.cfg.minimize_anim.enabled && shown_ws) {
            self.extra_moves.push(Move {
                win: w,
                from,
                // (Smaller, towards its icon: `plan_placements`, once the bar has it.)
                to: from,
                alpha: (255, 0),
                wrap: 0,
                spec: Some(self.cfg.minimize_anim),
            });
        }
        shown_ws
    }

    /// Carry out the minimizes and restores the `focus` mode decided (already so in the WM):
    /// popping out / in as from the bar, done for real once the overlay covers them.
    pub(super) fn focus_requests(&mut self) {
        let (minimize, restore) = self.wm.take_requests();
        for w in minimize.into_iter().map(Win::from_id) {
            if overview::is_open() || w.is_minimized() {
                win::minimize_window(w);
            } else {
                self.pop_out(w);
                self.minimizing.push(w);
            }
        }
        for w in restore.into_iter().map(Win::from_id) {
            if overview::is_open() {
                win::restore_window(w);
            } else {
                self.opening.insert(w, self.cfg.restore_anim);
                self.restoring.insert(w);
            }
        }
    }

    /// A managed window is restored from minimized.
    fn on_minimize_end(&mut self, w: Win) {
        debug!("restore {:?} '{}'", w, w.title());
        // Never seen shown (minimized since before the start): it was placed with the borders of
        // its minimized caption. Measured now, it goes where it should.
        let guessed = w.known_borders();
        if guessed != Some(w.invisible_borders()) {
            debug!("{:?} '{}': borders known only now, placed again", w, w.title());
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
        }
        // Restored by `restore_animated`: already back in the layout, at its slot.
        if self.wm.windows.get(&w.id()).is_some_and(|s| !s.minimized) {
            return;
        }
        // A floating window stays where Windows restores it: its float place may be approximate
        // (managed while minimized), and moving it now would animate, delaying its raise. Not
        // when its workspace is on another monitor now (a pinned one followed the focus), nor
        // enlarged by `focus` (it still is).
        let r = w.frame_rect();
        let home = self
            .win_monitor(w)
            .and_then(|m| self.wm.monitors.get(m))
            .map(|m| m.full);
        if self.is_floating(w) && !self.wm.is_zoomed(w.id()) && home.is_some_and(|m| m.intersects(&r)) {
            self.wm.set_float_rect(w.id(), r);
        }
        // Restored by Windows (taskbar, Alt+Tab), it shows at its place before this event: a
        // pop-in now would hide it again for a moment. It stays; the others make room. (Not
        // shown yet, it pops in as when opened.)
        if !w.is_drawable() {
            self.opening.insert(w, self.cfg.restore_anim);
        }
        let fx = self.wm.set_minimized(w.id(), false);
        self.handle(fx);
    }

    /// Restore minimized `w` from Wixen-Shell (dock, bar): it pops in at its slot as when opened,
    /// really restored there once the animation covers it (`run_placements`). Restored first, as
    /// Windows does, it would show at its place before. False (nothing done) unless it is
    /// managed, on a shown workspace, with the open animation on.
    pub(super) fn restore_animated(&mut self, w: Win) -> bool {
        let id = w.id();
        let shown = self
            .wm
            .windows
            .get(&id)
            .is_some_and(|s| s.minimized && self.wm.is_ws_visible(s.ws));
        if !shown || !w.is_minimized() || !self.cfg.restore_anim.enabled || overview::is_open() {
            return false;
        }
        debug!("restore {:?} '{}' under its pop-in", w, w.title());
        self.opening.insert(w, self.cfg.restore_anim);
        self.restoring.insert(w);
        let fx = self.wm.set_minimized(id, false);
        // Focused now (it pops in above the others), activated under the last frame: activated now, a
        // tiled window flashes before it, an always-on-top one (floating, Teams) shows above it.
        let _ = self.wm.on_focus(id);
        self.handle(fx);
        if self.anim.active() {
            self.stacking.focus_after = Some(w);
            self.handle(Effects::default());
        } else {
            self.handle(Effects {
                focus: Some(id),
                ..Default::default()
            });
        }
        true
    }

    /// `togglepinned`: minimize the pinned windows shown on the focused monitor and remember them;
    /// none shown, bring back those remembered there that are still pinned and minimized.
    /// Pinned windows following the focused monitor (`pin_minimized_follow_monitor`): those shown
    /// on another monitor come here first, and one memory serves all the monitors (those hidden
    /// on another one are here now).
    pub(super) fn toggle_pinned(&mut self) {
        let m = self.wm.focused_monitor;
        let Some(ws) = self.wm.monitors.get(m).map(|x| x.active_ws) else {
            return;
        };
        let key = if self.cfg.pin_minimized_follow_monitor {
            usize::MAX
        } else {
            m
        };
        // In the pile's order (bottom first), the focused one last: restored in this order, each
        // goes above the others and the last one gets the focus, as they were.
        let mut shown: Vec<Win> = self
            .wm
            .workspaces
            .get(&ws)
            .map(|x| x.floating.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| self.wm.windows.get(id).is_some_and(|s| s.pinned && !s.minimized))
            .map(Win::from_id)
            .collect();
        if let Some(i) = shown.iter().position(|w| Some(w.id()) == self.wm.focused) {
            let f = shown.remove(i);
            shown.push(f);
        }
        if !shown.is_empty() {
            debug!("togglepinned: minimizing {shown:?} on monitor {m}");
            for w in &shown {
                self.minimize_animated(*w);
            }
            self.pinned_hidden.insert(key, shown);
            return;
        }
        // Following the focused monitor, those shown on another one come here first.
        if self.cfg.pin_minimized_follow_monitor {
            let fx = self.wm.pins_come_to(m);
            if fx.focus.is_some() {
                debug!("togglepinned: pinned windows brought to monitor {m}");
                self.handle(fx);
                return;
            }
        }
        let back: Vec<Win> = self
            .pinned_hidden
            .remove(&key)
            .unwrap_or_default()
            .into_iter()
            .filter(|w| {
                self.wm
                    .windows
                    .get(&w.id())
                    .is_some_and(|s| s.pinned && s.minimized && self.wm.is_ws_visible(s.ws))
            })
            .collect();
        debug!("togglepinned: restoring {back:?} on monitor {m}");
        for w in back {
            if !self.restore_animated(w) {
                win::restore_window(w);
            }
        }
    }

    /// A window became the foreground window: follow it, or refuse an activation that would
    /// switch workspaces / monitors behind the user's back.
    fn on_foreground(&mut self, w: Win, managed: bool) {
        let id = w.id();
        // Activation is asynchronous: an always-on-top window may just have jumped above us.
        if self.anim.active() {
            self.anim.raise();
        }
        let hidden_ws = self
            .wm
            .windows
            .get(&id)
            .is_some_and(|state| !self.wm.is_ws_visible(state.ws));
        // (Read before `track_activation` updates them.)
        let previous = self.last_fg;
        let silent = self.silent_new.contains(&w);
        let user_choice = self.track_activation(w);
        let refused = managed && hidden_ws && !user_choice;
        // The focused window was just minimized and a floating one takes the focus at the end of the
        // animation: Windows activates another meanwhile, sometimes on another monitor.
        let minimized = previous
            .and_then(|p| self.wm.windows.get(&p.id()))
            .is_some_and(|s| s.minimized)
            || self.minimize_sent.contains(&w);
        if let Some(next) = self
            .stacking
            .focus_after
            .filter(|next| managed && !user_choice && minimized && *next != w)
        {
            debug!("ignoring activation of {w:?} after a minimize: the focus goes to {next:?}");
            return;
        }
        if !refused {
            self.clear_urgent(w);
        }
        if let Some(monitor) = self.just_emptied_monitor(w, managed, user_choice) {
            debug!(
                "ignoring activation of {:?} on another monitor: monitor {monitor} was just emptied",
                w
            );
            self.wm.focused_monitor = monitor;
            win::focus_desktop();
        } else if refused {
            // Stay on this workspace (even if it is empty) and give focus back to what is shown.
            // The window active before is still shown: an application activated `w` (a link opened
            // in a browser), not Windows after a close, a minimize or a launcher hiding.
            let asked = previous
                .is_some_and(|p| self.wm.is_shown(p.id()) && p.is_visible() && !p.is_minimized() && !p.is_cloaked());
            // A third window in front by now: a late event, after a quick workspace switch. (The
            // one active before can be back in front already: a link clicked in Teams.)
            let front = win::foreground();
            let late = front.is_some_and(|f| f != w && Some(f) != previous);
            debug!(
                "ignoring activation of hidden {w:?} (not from the taskbar / Alt+Tab): \
                 asked={asked} silent={silent} in front={front:?}"
            );
            if asked && !late && !silent && self.self_activated.is_none() {
                self.await_new_window(w, None);
            }
            self.focus_shown_window();
        } else if managed && !user_choice && self.minimize_sent.contains(&w) {
            // Being minimized by us, it activates itself in passing (Teams): the focus stays on the
            // window Windows activated next.
            debug!("ignoring activation of {:?}, being minimized", w);
            if win::foreground() == Some(w) {
                self.focus_shown_window();
            }
        } else if managed {
            let fx = self.wm.on_focus(id);
            self.handle(fx);
            // Brought from another workspace (dock, Alt+Tab, taskbar): the cursor follows, as
            // for every focus change not made with the mouse.
            if hidden_ws {
                self.warp_cursor_to(id);
            }
            // Windows / the app may finish raising the activated window, or colour its border,
            // after this event: put the floating windows back on top, and our colour back, now and
            // again a moment later.
            self.raise_floating();
            self.recolor_focused();
            self.schedule_raise();
        } else if !self.take_in(w) {
            self.lift_refused(w);
            self.consider_later(w);
            // Some take it before they show (Windows Terminal, File Explorer).
            if !w.is_visible() {
                self.cover_opening(w, "takes the focus before it shows", OPEN_HOLD_MAX);
            }
            // A modal window of an application goes above the floating windows (see `raise_floating`).
            self.raise_floating();
        }
    }

    /// Records `w` as the last foreground window and tells whether its activation is the user's
    /// choice (allowed to switch workspaces).
    fn track_activation(&mut self, w: Win) -> bool {
        // wixen:focus_on_activate = false: an application activating itself never
        // switches workspaces. Only the user's shell actions do: taskbar, Alt+Tab, Win+Tab,
        // notifications. This also covers Windows' own "activate the next window" after a
        // close, a minimize or a launcher (Flow Launcher...) hiding itself.
        let previous = self.last_fg.filter(|previous| *previous != w);
        let from_shell = previous.is_some_and(|previous| is_shell_activator(&previous.class()));
        if previous.is_some() {
            debug!(
                "foreground {:?} '{}' after {:?} [{}] shell={from_shell}",
                w,
                w.title(),
                previous,
                previous.map(|previous| previous.class()).unwrap_or_default()
            );
        }
        self.last_fg = Some(w);
        // The application just opened from the dock activates its existing window (single
        // instance): the user asked for it, follow it to its workspace.
        // (By its executable, or its AppUserModelID: Store apps, Explorer.)
        let from_dock = self.dock_launch.take_if(|(id, exe, at, _)| {
            at.elapsed() < Duration::from_secs(5)
                && (exe.as_ref().is_some_and(|e| w.exe_stem().eq_ignore_ascii_case(e))
                    || w.app_id()
                        .is_some_and(|a| dock::pin_ids(id).iter().any(|i| i.eq_ignore_ascii_case(&a))))
        });
        // A window sent to another workspace by a `silent` rule activates itself on open.
        let was_silent = self.silent_new.remove(&w);
        // It brought back a window it had: single instance, or about to open a new window (Brave).
        // Not followed yet: only if no new window comes (`check_self_activated`).
        if let Some((id, _, _, before)) = &from_dock {
            if before.contains(&w.id()) {
                self.await_new_window(w, Some(id.clone()));
                return false;
            }
        }
        !was_silent && (from_shell || from_dock.is_some() || self.cfg.focus_on_activate)
    }

    /// `w` activated itself: `check_self_activated` decides once a new window had time to come.
    fn await_new_window(&mut self, w: Win, dock_id: Option<String>) {
        self.self_activated = Some((w, dock_id, Instant::now()));
        if self.self_activated_timer == 0 {
            // SAFETY: a thread timer of the main loop, killed by `stop_timer`.
            self.self_activated_timer = unsafe { SetTimer(None, 0, 50, None) };
        }
    }

    /// A window activated itself, with no new window of its application since. Opened from the
    /// dock: a single instance, followed to its workspace (and the dock learns it: no "+" in its
    /// view). Else it asks for attention, unless its workspace got shown meanwhile.
    pub(super) fn check_self_activated(&mut self) {
        let Some((w, dock_id, at)) = self.self_activated.clone() else {
            return stop_timer(&mut self.self_activated_timer);
        };
        if at.elapsed() < Duration::from_millis(600) {
            return;
        }
        self.self_activated = None;
        stop_timer(&mut self.self_activated_timer);
        if let Some(id) = dock_id {
            dock::set_single(&id, true);
            self.focus_urgent(Some(w));
        } else if self
            .wm
            .windows
            .get(&w.id())
            .is_some_and(|s| !self.wm.is_ws_visible(s.ws))
        {
            self.ask_attention(w);
        }
    }

    /// The last window of a monitor just closed: Windows activates one on another monitor. With
    /// the mouse still on the emptied monitor, the focus stays there: returns that monitor.
    /// Consumes the "just emptied" record either way.
    fn just_emptied_monitor(&mut self, w: Win, managed: bool, user_choice: bool) -> Option<usize> {
        let emptied = self
            .emptied
            .take()
            .filter(|(_, at)| at.elapsed() < Duration::from_millis(1500));
        let elsewhere = emptied.filter(|(monitor, _)| {
            let (x, y) = win::cursor_pos();
            managed
                && !user_choice
                && self.win_monitor(w).is_some_and(|own| own != *monitor)
                && self
                    .wm
                    .monitors
                    .get(*monitor)
                    .is_some_and(|mon| mon.full.contains(x, y))
        });
        elsewhere.map(|(monitor, _)| monitor)
    }

    /// Gives the keyboard focus back to the focused window if it is shown, else to the desktop.
    fn focus_shown_window(&mut self) {
        // (Never a minimized window: focusing it would restore it.)
        match self.wm.focused.filter(|focused| {
            self.wm
                .windows
                .get(focused)
                .is_some_and(|state| !state.minimized && self.wm.is_ws_visible(state.ws))
        }) {
            Some(focused) => win::focus_window(Win::from_id(focused)),
            None => win::focus_desktop(),
        }
    }

    /// The user starts moving or resizing a managed window by its title bar or its borders:
    /// Windows moves it, the layout follows (`on_drag_motion`).
    fn on_move_size_start(&mut self, w: Win) {
        self.release_opening();
        if self.is_fullscreen(w) {
            self.lift_owned(&[w]);
        }
        let frame = w.frame_rect();
        // (Told late, Windows already moved it a little: a tiled one started at its slot, one
        // enlarged by `focus` too.)
        let slot = self
            .wm
            .last_rect(w.id())
            .filter(|_| !self.is_floating(w) || self.wm.is_zoomed(w.id()));
        let last = slot.map_or(frame, |s| {
            self.within_max(w, w.window_rect_for(s)).inset(w.invisible_borders())
        });
        self.drag = Some(Drag {
            win: w,
            start: frame,
            last,
            mode: DragMode::Pending,
            by_bind: false,
            grab: win::cursor_pos(),
            edges: (0, 0),
        });
    }

    /// A browser tab pulled out: its new window, not taken in yet (`manage_now`), is already
    /// being moved. Taken in lifted out of the layout, it lands where it is dropped.
    fn on_new_dragged(&mut self, w: Win) {
        // (In `focus` mode it would minimize the window it comes from: once dropped only.)
        let ws = self.wm.monitors[self.wm.monitor_at(w.frame_rect())].active_ws;
        let focus_mode = self.wm.workspaces.get(&ws).is_some_and(|x| x.focus.is_some());
        if focus_mode || !self.should_manage(w) || !self.manage(w, AddPlace::Ws(ws)) {
            return;
        }
        let fx = self.wm.on_focus(w.id());
        self.on_move_size_start(w);
        if !self.is_floating(w) {
            self.lift_native(w);
        }
        self.handle(fx);
    }

    /// A managed window got maximized.
    fn on_maximized(&mut self, w: Win) {
        if self.keeps_maximize(w) {
            return;
        }
        // No "maximize" in a tiler: turn it into the `focus` mode.
        win::restore_window(w);
        let id = w.id();
        let Some(ws) = self.wm.windows.get(&id).map(|s| s.ws) else {
            return;
        };
        // On a hidden workspace (it maximized itself), the window is only put back in its place.
        if !self.wm.is_ws_visible(ws) {
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
            return;
        }
        // (Maximized again while in it: out of it, as with its title-bar button.)
        self.toggle_maximized(w);
    }

    /// The title-bar maximize button of `w` (or Windows maximizing it): the `focus` mode, a toggle,
    /// so that the same button brings the other windows back (a floating one is enlarged). With a
    /// `maximize` rule, the application's own button.
    pub(super) fn toggle_maximized(&mut self, w: Win) {
        let id = w.id();
        if self.wm.is_managed(id) && self.keeps_maximize(w) && w.is_maximized() {
            win::restore_window(w);
            return;
        }
        if !self.wm.is_managed(id) || self.keeps_maximize(w) {
            win::maximize_window(w);
            return;
        }
        self.wm.on_focus(id);
        let fx = self.wm.dispatch(&Action::Focus);
        self.handle(fx);
    }
}

/// How long a floating window that moved or resized itself must stay still before its floating
/// frame follows it.
const FLOAT_SETTLE: Duration = Duration::from_millis(150);
/// How long after `close_asked` a window that hides itself counts as closed.
const CLOSE_HIDE_DELAY: Duration = Duration::from_secs(2);
