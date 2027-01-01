//! The main loop: commands from the hooks, wxm and timers, and the periodic checks.

use super::*;

/// Tiled windows that stayed larger than their slot after an animation.
#[derive(Default)]
pub(super) struct MinSizeChecks {
    pub(super) pending: Vec<MinSizeCheck>,
    pub(super) timer: usize,
}

/// A tiled window larger than its slot: still that size at `confirm_at`, it is its minimum.
#[derive(Clone, Copy)]
pub(super) struct MinSizeCheck {
    window: Win,
    /// Its frame when it was seen too large.
    frame: Rect,
    confirm_at: Instant,
}

impl App {
    pub(super) fn shutdown(&mut self) {
        let mut steps = recovery::Steps::start();
        // (In classic Windows mode the session was saved on entering it.)
        if !self.only_test && !self.classic {
            session::save(&self.wm);
        }
        steps.done("session");
        self.anim.finish_now();
        steps.done("animation");
        self.bars.remove();
        steps.done("bars");
        bar::release_graphics();
        overview::release_graphics();
        launcher::release_graphics();
        dock::release_graphics();
        crate::ui::shelf::release_graphics();
        crate::ui::gallery::release_graphics();
        crate::ui::corner::release_graphics();
        crate::ui::notes::close();
        crate::ui::guide::close();
        self.dimmer = Default::default();
        self.borders.ring = Default::default();
        crate::ui::pane::release_graphics();
        steps.done("panels");
        veil::stop();
        steps.done("veils");
        recovery::restore_all();
        steps.done("everything put back");
        // Now, not by the thread-local destructors at exit: that call to Explorer deadlocks.
        shellcloak::release();
        self.parked.clear();
        steps.done("explorer released");
        info!("bye");
    }

    /// Time `part` of the loop, just done. After the frame, log what a running animation waited for
    /// besides the screen, if it took 10 ms or more: an image late, or nearly.
    fn lap(&mut self, part: &'static str) {
        const FRAME: &str = "the frame";
        let running = self.anim.active();
        let (since, was_running) = std::mem::replace(&mut self.last_lap, (Instant::now(), running));
        if was_running && running {
            let mut ms = since.elapsed().as_secs_f32() * 1000.0;
            if part == FRAME {
                ms -= self.anim.waited + self.anim.spent.iter().map(|s| s.1).sum::<f32>();
                self.laps.extend(self.anim.spent);
            }
            match self.laps.iter_mut().find(|l| l.0 == part) {
                Some(lap) => lap.1 += ms,
                None => self.laps.push((part, ms)),
            }
        }
        if part == FRAME {
            let laps = std::mem::take(&mut self.laps);
            let held: f32 = laps.iter().map(|l| l.1).sum();
            if held >= 10.0 {
                let parts = laps.iter().filter(|l| l.1 >= 1.0);
                let parts: Vec<String> = parts.map(|(part, ms)| format!("{part} {ms:.0}")).collect();
                debug!("anim: held {held:.0} ms by {}", parts.join(", "));
            }
        }
    }

    pub(super) fn run_loop(&mut self, rx: &Receiver<Cmd>) {
        let mut msg = MSG::default();
        loop {
            unsafe {
                if self.anim.shown()
                    || !self.borders.fades.is_empty()
                    || self.borders.ring_moving
                    || self.dimmer.fading()
                    || overview::animating()
                {
                    loop {
                        // (What other programs send to our windows is dealt with in this call.)
                        let more = PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool();
                        self.lap("messages of other programs");
                        if !more {
                            break;
                        }
                        if msg.message == WM_QUIT {
                            self.exit = true;
                        }
                        let _ = TranslateMessage(&msg);
                        let begun = Instant::now();
                        DispatchMessageW(&msg);
                        let ms = begun.elapsed().as_secs_f32() * 1000.0;
                        if ms >= 2.0 && self.anim.active() {
                            let class = Win::from_hwnd(msg.hwnd).class();
                            debug!("anim: {ms:.0} ms on message {:#x} to {class:?}", msg.message);
                        }
                        self.lap("window messages");
                        // The next ones after the next image: with them too, it would be late.
                        if self.laps.iter().map(|l| l.1).sum::<f32>() >= 5.0 {
                            break;
                        }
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
            self.lap("window messages");
            for (ev, w) in events::drain() {
                self.on_event(ev, w);
                self.lap(events::name(ev));
            }
            for t in tray::drain() {
                self.on_tray(t);
            }
            if let Some(i) = crate::ui::notes::take_action() {
                match std::mem::take(&mut self.notes_action).into_iter().nth(i) {
                    Some(NotesAction::ReplaceConfig) => self.refresh_config(false),
                    Some(NotesAction::UpdateConfig) => self.refresh_config(true),
                    Some(NotesAction::Install(u)) => self.install_update(&u),
                    Some(NotesAction::AcceptShare) => crate::sys::share::answer(true),
                    Some(NotesAction::Guide) => self.show_guide(),
                    None => {}
                }
            }
            // The share request closed without Accept (Decline, Escape, replaced).
            if matches!(self.notes_action[..], [NotesAction::AcceptShare]) && !crate::ui::notes::is_open() {
                self.notes_action.clear();
                crate::sys::share::answer(false);
            }
            if self.guide_next && !crate::ui::notes::is_open() {
                self.guide_next = false;
                self.show_guide();
            }
            if let Some(c) = crate::ui::guide::take() {
                self.apply_guide(c);
            }
            for l in launcher::drain() {
                self.on_launch(l);
            }
            for c in dock::drain() {
                match c {
                    dock::DockCmd::Button(b, key) => {
                        if let Some(m) = self.mons.iter().position(|m| m.key == key) {
                            self.wm.focused_monitor = m;
                        }
                        if let Some(b) = self.cfg.dock_buttons.get(b) {
                            self.dispatch(b.action.clone(), None);
                        }
                    }
                    dock::DockCmd::Open(id, key) => {
                        let mon = self.mons.iter().position(|m| m.key == key);
                        self.launch_pinned(&id, false, mon)
                    }
                    dock::DockCmd::Close(id) => {
                        // (Not the windows pinned to every workspace, unless the dock counts them.)
                        for w in self.pinned_windows(&id) {
                            if self.cfg.dock_pinned_windows || self.wm.windows.get(&w).is_none_or(|s| !s.pinned) {
                                self.close_asked(Win::from_id(w));
                            }
                        }
                    }
                }
            }
            for e in overview::drain() {
                self.on_overview(e);
            }
            for w in crate::ui::alert::drain() {
                self.focus_urgent(Some(w));
            }
            // A window picked (or closed) above its dock icon or on an empty workspace's shelf.
            let above_dock = crate::ui::peek::drain().into_iter().map(|c| (c, false));
            for (c, from_shelf) in above_dock.chain(crate::ui::shelf::drain().into_iter().map(|c| (c, true))) {
                self.from_shelf = from_shelf;
                match c {
                    crate::ui::peek::PeekCmd::Go(w) => self.focus_urgent(Some(Win::from_id(w))),
                    crate::ui::peek::PeekCmd::Close(w) => self.close_asked(Win::from_id(w)),
                    crate::ui::peek::PeekCmd::New(id) => self.launch_pinned(&id, false, None),
                }
            }
            self.from_shelf = false;
            for e in bar::drain() {
                let (m, a) = match e {
                    bar::BarEvent::Workspace { monitor, index } => (monitor, Action::Workspace(WsTarget::Index(index))),
                    bar::BarEvent::Scroll { monitor, delta } => (monitor, Action::Workspace(WsTarget::Relative(delta))),
                    bar::BarEvent::Restore(id) => {
                        // Restoring makes Windows report the end of the minimize (and the
                        // foreground), which brings it back into the layout.
                        if self.restore_animated(Win::from_id(id)) {
                            continue;
                        }
                        if self.wm.is_managed(id) {
                            self.handle(Effects {
                                focus: Some(id),
                                ..Default::default()
                            });
                        } else {
                            win::focus_window(Win::from_id(id));
                        }
                        continue;
                    }
                    bar::BarEvent::Close(id) => {
                        self.close_asked(Win::from_id(id));
                        continue;
                    }
                    bar::BarEvent::Snapshot {
                        monitor,
                        n,
                        forget: true,
                    } => (monitor, Action::DeleteSnapshot(n)),
                    bar::BarEvent::Snapshot { monitor, n, .. } => (monitor, Action::Snapshot(n)),
                    bar::BarEvent::Layout { monitor } => {
                        // On that monitor's workspace: its tile last focused (a floating window
                        // would only be enlarged).
                        if let Some(ws) = self.wm.monitors.get(monitor).map(|m| m.active_ws) {
                            let tile_there = |s: &wixen_core::wm::WindowState| s.ws == ws && !s.floating;
                            if !self
                                .wm
                                .focused
                                .is_some_and(|f| self.wm.windows.get(&f).is_some_and(tile_there))
                            {
                                let Some(tile) = self.wm.mru_on(ws, true, None) else {
                                    continue;
                                };
                                self.wm.focused = Some(tile);
                            }
                        }
                        (monitor, Action::Focus)
                    }
                    bar::BarEvent::Menu { monitor, action } => (monitor, action),
                    bar::BarEvent::Windows { monitor, bar, span } => {
                        self.open_windows_panel(monitor, bar, span);
                        continue;
                    }
                    bar::BarEvent::Window { id, cmd } => {
                        self.window_cmd(id, cmd);
                        continue;
                    }
                    bar::BarEvent::Show(id) => {
                        self.focus_urgent(Some(Win::from_id(id)));
                        continue;
                    }
                };
                if m < self.wm.monitors.len() {
                    self.wm.focused_monitor = m;
                    self.dispatch(a, None);
                }
            }
            if self.last_bar_refresh.elapsed() >= Duration::from_secs(1) {
                // Window titles change without events we listen to.
                self.update_bars();
            }
            // Mouse moves arrive at the mouse's polling rate: only the latest one matters.
            let mut mouse_move = None;
            let mut hover = None;
            while let Ok(c) = rx.try_recv() {
                match c {
                    Cmd::Input(InputEvent::MouseMove(x, y)) => mouse_move = Some((x, y)),
                    Cmd::Input(InputEvent::Hover(x, y)) => hover = Some((x, y)),
                    other => {
                        if let Some(p) = mouse_move.take() {
                            self.on_mouse_move(p);
                        }
                        self.on_cmd(other);
                    }
                }
            }
            if let Some(p) = mouse_move {
                self.on_mouse_move(p);
            }
            if let Some(p) = hover {
                self.on_hover(p);
            }
            self.lap("commands");
            self.check_hover_pending();
            self.check_config();
            self.lap("the configuration check");
            self.check_monitors();
            self.lap("the monitor check");
            self.update_dock();
            self.lap("the dock");
            if self.exit {
                break;
            }
            self.tick_border_fades();
            self.lap("the borders");
            // Not under an animation: the overlay may hide the veils (one made after it started),
            // their fade would be over, unseen, when it goes. Except while a floating window
            // changes size: a resize key held down, that animation lasts as long, and its size is
            // what makes the veil come or go.
            if self.dimmer.fading() && (!self.anim.active() || self.anim.only_resizes(|w| self.is_floating(w))) {
                self.dimmer.tick();
                self.share_veils();
            }
            // The overview follows the workspaces (windows opened, closed, moved meanwhile).
            if let Some(m) = overview::monitor() {
                match self.overview_model(m) {
                    Some(model) => overview::update(model),
                    None => overview::hide_now(),
                }
            }
            let overview_moving = overview::frame();
            if self.anim.shown() {
                if !self.stacking.shuffle.is_empty() && self.anim.at_end() {
                    self.shuffle_back();
                } else if self.stacking.focus_after.is_some() && self.anim.at_end() {
                    // Under the last frame (above the overlay at their place changes nothing): the
                    // pile in its new order, then the top card activated.
                    self.stacking.sync_once = true;
                    self.raise_floating();
                    // (The floating windows just went on top: the held one goes back above them.)
                    self.raise_held();
                    self.activate_after_shuffle();
                }
                if self.stacking.pending && self.anim.at_end() {
                    self.raise_floating();
                    self.raise_held();
                }
                self.anim_frame();
                if !self.anim.shown() {
                    self.on_anim_end();
                }
            } else if !self.borders.fades.is_empty()
                || self.borders.ring_moving
                || self.dimmer.fading()
                || overview_moving
            {
                compositor::wait_vblank();
            }
            self.lap("the frame");
            // After the frame: an animation just over shows the ring now, not at the next event.
            self.update_ring();
            self.check_min_sizes();
            self.check_float_moves();
            self.check_closing();
            self.check_opening();
            self.check_veils();
            self.apply_probed_sizes();
            self.check_candidates();
            self.check_raises();
            self.check_self_activated();
            self.tell_shell();
            // Minimized pinned windows go to the focused monitor (its bar, restored there).
            if self.cfg.pin_minimized_follow_monitor && self.wm.pins_follow_monitor(self.wm.focused_monitor) {
                self.handle(Effects {
                    relayout: true,
                    ..Default::default()
                });
            }
            self.lap("checks after the frame");
        }
    }

    /// Animation over: note the tiled windows that are larger than their slot (an application
    /// refusing to be that small: Teams, Outlook, Settings...). Confirmed a moment later (a slow
    /// application may still be resizing), they become their minimum and the layout adapts.
    /// The card `cyclefloating` focused gets activated (unless the focus went elsewhere meanwhile).
    fn activate_after_shuffle(&mut self) {
        if let Some(w) = self.stacking.focus_after.take() {
            if self.wm.focused == Some(w.id()) {
                win::focus_window(w);
            }
        }
    }

    pub(super) fn on_anim_end(&mut self) {
        // (Ended early: by another animation, a workspace switch...)
        self.activate_after_shuffle();
        // A window still held: itself above the dock and the bar, its image is gone.
        self.raise_held();
        // Asked to minimize (posted SC_MINIMIZE), a window can ignore it (Teams, now and then):
        // still shown, it would come back once its pop-out is over. Minimized for good then.
        for w in std::mem::take(&mut self.minimize_sent) {
            let minimized = self.wm.windows.get(&w.id()).is_some_and(|s| s.minimized);
            if minimized && w.is_visible() && !w.is_minimized() {
                debug!("{:?} '{}' ignored its minimize: forced", w, w.title());
                win::minimize_now(w);
            }
        }
        if std::mem::take(&mut self.hover.after_anim) {
            self.on_hover(win::cursor_pos());
        }
        let confirm = Instant::now() + Duration::from_millis(300);
        let fullscreen: HashSet<u64> = self.wm.workspaces.values().filter_map(|ws| ws.fullscreen).collect();
        // A tiled window with a maximum size that kept another size than asked (mstsc refusing
        // one) refused the position with it, left where it was dropped: centered on its slot at
        // the size it kept.
        let refused: Vec<(Win, i32, i32)> = self
            .max_sizes
            .keys()
            .copied()
            .filter(|w| {
                w.exists()
                    && !fullscreen.contains(&w.id())
                    && !self.parked.contains_key(w)
                    && self.drag.is_none_or(|d| d.win != *w)
                    && self
                        .wm
                        .windows
                        .get(&w.id())
                        .is_some_and(|s| !s.floating && !s.minimized)
            })
            .filter_map(|w| {
                let slot = w.window_rect_for(self.wm.last_rect(w.id())?);
                let (asked, real) = (self.within_max(w, slot), w.window_rect());
                let at = real.centered_in(slot);
                ((real.w, real.h) != (asked.w, asked.h) && (real.x, real.y) != (at.x, at.y)).then(|| {
                    debug!(
                        "{:?} '{}' kept {}x{} (asked {}x{}): centered on its slot",
                        w,
                        w.title(),
                        real.w,
                        real.h,
                        asked.w,
                        asked.h
                    );
                    (w, at.x, at.y)
                })
            })
            .collect();
        win::move_windows(&refused);
        let ids: Vec<u64> = self
            .wm
            .windows
            .iter()
            .filter(|(_, s)| !s.floating && !s.minimized)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            let window = Win::from_id(id);
            let Some(slot) = self.wm.last_rect(id) else { continue };
            if fullscreen.contains(&id) || self.drag.is_some_and(|d| d.win == window) || !window.exists() {
                continue;
            }
            let frame = window.frame_rect();
            if frame.w > slot.w + SLACK || frame.h > slot.h + SLACK {
                self.min_sizes.pending.retain(|check| check.window != window);
                self.min_sizes.pending.push(MinSizeCheck {
                    window,
                    frame,
                    confirm_at: confirm,
                });
            }
        }
        unsafe {
            if !self.min_sizes.pending.is_empty() && self.min_sizes.timer == 0 {
                // Wake the loop for the confirmation.
                self.min_sizes.timer = SetTimer(None, 0, 100, None);
            }
        }
    }

    pub(super) fn check_min_sizes(&mut self) {
        if self.min_sizes.pending.is_empty() {
            stop_timer(&mut self.min_sizes.timer);
            return;
        }
        let now = Instant::now();
        let (due, later): (Vec<MinSizeCheck>, Vec<MinSizeCheck>) =
            self.min_sizes.pending.iter().partition(|check| check.confirm_at <= now);
        self.min_sizes.pending = later;
        let mut changed = false;
        for check in due {
            let window = check.window;
            let id = window.id();
            // Not while anything moves; a hung application has not refused anything.
            if self.anim.active()
                || self.drag.is_some()
                || !window.exists()
                || unsafe { IsHungAppWindow(window.hwnd()) }.as_bool()
            {
                continue;
            }
            let (Some(slot), frame) = (self.wm.last_rect(id), window.frame_rect()) else {
                continue;
            };
            if frame != check.frame {
                continue;
            }
            let min_w = if frame.w > slot.w + SLACK { frame.w } else { 0 };
            let min_h = if frame.h > slot.h + SLACK { frame.h } else { 0 };
            if (min_w > 0 || min_h > 0) && self.wm.note_min_size(id, min_w, min_h) {
                debug!(
                    "min size {:?} '{}': {min_w}x{min_h} (slot {}x{})",
                    window,
                    window.title(),
                    slot.w,
                    slot.h
                );
                changed = true;
            }
        }
        if self.min_sizes.pending.is_empty() {
            stop_timer(&mut self.min_sizes.timer);
        }
        if changed {
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
        }
    }

    /// Windows whose close animation ran but which are still there (e.g. "save changes?"):
    /// manage them again.
    pub(super) fn check_closing(&mut self) {
        // The image held over a window asked to close: let go when it refuses ("save changes?"
        // disables it: the prompt must show), or takes too long to go. Not as soon as it is gone:
        // Windows is about to tell (`on_destroyed`), and its pop-out takes over (`ghost_out`).
        if let Some((w, since)) = self.close_hold {
            let gone = !w.exists() && !self.wm.is_managed(w.id());
            if gone || w.exists() && !w.is_enabled() || since.elapsed() > CLOSE_HOLD_MAX {
                debug!(
                    "close: image over {:?} let go after {} ms ({})",
                    w,
                    since.elapsed().as_millis(),
                    if !w.exists() {
                        "gone"
                    } else if !w.is_enabled() {
                        "refused: a prompt"
                    } else {
                        "too slow"
                    }
                );
                self.close_hold = None;
                // (Refused or slow: the window is still there, shown again at once, its prompt
                // included.)
                if w.exists() {
                    self.anim.finish_now();
                } else {
                    self.anim.manual_end();
                }
            }
        }
        // Still there after a while ("save changes?" answered or not): its still image goes.
        let now = Instant::now();
        self.ghosts.retain(|w, (g, _, until)| {
            // (Kept while a "save changes?" holds the window: disabled by its prompt.)
            let keep = *until > now || w.exists() && !w.is_enabled();
            if !keep {
                win::close_window(*g);
            }
            keep
        });
        if self.closing.is_empty() || self.anim.active() {
            return;
        }
        let survivors: Vec<Win> = self.closing.drain().filter(|w| w.exists() && w.is_visible()).collect();
        for w in survivors {
            if self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                self.silent_new.remove(&w);
                let fx = self.wm.on_focus(w.id());
                self.handle(Effects { relayout: true, ..fx });
            }
        }
    }

    pub(super) fn on_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Action(a) => self.dispatch(a, None),
            Cmd::Input(InputEvent::Action(a, at)) => self.dispatch(a, at),
            Cmd::Input(InputEvent::MouseDown(act, x, y)) => self.on_mouse_down(act, x, y),
            Cmd::Input(InputEvent::MouseMove(x, y)) => self.on_mouse_move((x, y)),
            Cmd::Input(InputEvent::MouseUp(x, y)) => self.on_mouse_up((x, y)),
            Cmd::Input(InputEvent::Click(a, x, y)) => self.on_click(a, x, y),
            Cmd::Input(InputEvent::Hover(x, y)) => self.on_hover((x, y)),
            Cmd::Input(InputEvent::CloseRequest(h)) => {
                let id = Win(h).id();
                if self.wm.is_managed(id) {
                    debug!("animated close of {:?} (title-bar X / Alt+F4)", Win(h));
                    self.handle(Effects {
                        close: Some(id),
                        ..Default::default()
                    });
                } else {
                    win::close_window(Win(h));
                }
            }
            Cmd::Input(InputEvent::MinimizeRequest(h)) => {
                if self.wm.is_managed(Win(h).id()) {
                    self.minimize_animated(Win(h));
                } else {
                    win::minimize_window(Win(h));
                }
            }
            Cmd::Input(InputEvent::MaximizeRequest(h)) => self.toggle_maximized(Win(h)),
            Cmd::Input(InputEvent::VolumeKey) => bar::refresh_soon(),
            Cmd::Input(InputEvent::DockHint(on)) => self.dock_hint = on.then(Instant::now),
            Cmd::Quit => self.exit = true,
            Cmd::Ipc(r) => {
                let answer = self.ipc_answer(&r.text);
                let _ = r.reply.send(answer);
            }
            Cmd::SimMonitors(keep) => {
                let mons = match keep {
                    Some(k) if k.is_empty() => {
                        let free = |m: &Monitor| m.work.outset(dock::band(&m.key));
                        self.mons.iter().flat_map(|m| monitor::halves(m, free(m))).collect()
                    }
                    Some(k) => {
                        self.monitor_watch.simulated = true;
                        k.iter()
                            .filter_map(|i| self.monitor_watch.all.get(*i).cloned())
                            .collect()
                    }
                    None => {
                        self.monitor_watch.simulated = false;
                        monitor::enumerate()
                    }
                };
                self.apply_monitors(mons);
            }
            Cmd::Veiled(w) => self.on_veiled(w),
            Cmd::Update(e) => self.on_update(e),
            Cmd::Share(e) => self.on_share(e),
            Cmd::SimGuide => self.show_guide(),
            Cmd::SimRestore(i) => {
                if let Some(w) = self.test_window(i) {
                    self.restore_animated(w);
                }
            }
            Cmd::SimDragStart(i) => {
                if let Some(w) = self.test_window(i) {
                    self.on_event(EVENT_SYSTEM_MOVESIZESTART, w);
                }
            }
            Cmd::SimDragEnd(i) => {
                if let Some(w) = self.test_window(i) {
                    self.on_drag_end(w);
                }
            }
        }
    }

    /// Run a dispatcher. Mouse-triggered binds act on the monitor under the cursor.
    pub(super) fn dispatch(&mut self, a: Action, at: Option<(i32, i32)>) {
        if a == Action::ToggleClassic {
            self.toggle_classic();
            return;
        }
        if self.classic {
            // Classic Windows: Wixen-Shell acts on nothing but leaving it (and exiting).
            if a == Action::Exit {
                self.exit = true;
            }
            debug!("classic Windows mode: {a:?} ignored");
            return;
        }
        // (It would keep the keyboard from the window an action goes to: `keeping_panel`.)
        if crate::ui::panel::windows_monitor().is_some() {
            crate::ui::panel::hide();
        }
        if let Action::Wallpaper(c) = a {
            crate::sys::wallpaper::command(c);
            return;
        }
        if let Action::Launcher(text) = a {
            overview::hide_now();
            self.open_launcher(text);
            return;
        }
        if let Action::Dock(n) = a {
            if let Some(id) = dock::pins().get(n - 1) {
                self.launch_pinned(id, true, None);
            }
            return;
        }
        if a == Action::Overview {
            self.open_overview();
            return;
        }
        if a == Action::AppView {
            self.app_view();
            return;
        }
        if a == Action::FocusUrgent {
            self.focus_urgent(None);
            return;
        }
        if a == Action::ToggleTaskbar {
            self.toggle_taskbar();
            return;
        }
        if a == Action::Minimize {
            if let Some(f) = self.wm.focused {
                self.minimize_animated(Win::from_id(f));
            }
            return;
        }
        if a == Action::TogglePinned {
            self.toggle_pinned();
            return;
        }
        let fixed = |f: u64| self.is_fixed_size(Win::from_id(f)) && !self.wm.is_zoomed(f);
        if a == Action::Focus && self.wm.focused.is_some_and(fixed) {
            debug!("focus on a floating window with no sizing border: ignored");
            return;
        }
        let mut fx = Effects::default();
        if let Some((x, y)) = at {
            fx.merge(self.wm.focus_monitor_at(x, y));
        }
        fx.merge(self.wm.dispatch(&a));
        debug!("dispatch {a:?} -> {fx:?}");
        let before = self.wm.focused;
        let cycle = matches!(a, Action::CycleFloating { .. });
        if let Action::CycleFloating { prev } = a {
            if self.shuffle_out(prev) {
                if let Some(f) = fx.focus.take() {
                    let _ = self.wm.on_focus(f);
                    self.stacking.focus_after = Some(Win::from_id(f));
                }
            }
        }
        if a == Action::ToggleFloating {
            self.restack_now();
        }
        self.handle(fx);
        // Keyboard binds (not the mouse wheel) that moved the focus bring the cursor along; to the
        // middle of the new top card (the cursor may be on a card now under it).
        if at.is_none() && self.wm.focused != before {
            if let Some(f) = self.wm.focused {
                if cycle {
                    self.warp_cursor_center(f);
                } else {
                    self.warp_cursor_to(f);
                }
            }
        }
        debug!("{}", self.summary());
    }
}
