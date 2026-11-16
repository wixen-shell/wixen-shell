//! The main loop: commands from the hooks, wxm and timers, and the periodic checks.

use super::*;

/// Tiled windows that stayed larger than their slot after an animation.
#[derive(Default)]
pub(super) struct MinSizeChecks {
    /// (window, frame seen, when to confirm). Still that size then, it is its minimum.
    pub(super) pending: Vec<(Win, Rect, Instant)>,
    pub(super) timer: usize,
}

/// Taskbar buttons to give back once their window is back on its monitor.
#[derive(Default)]
pub(super) struct TaskbarTabs {
    pub(super) pending: Vec<(Win, Instant)>,
    pub(super) timer: usize,
}
impl App {
    pub(super) fn shutdown(&mut self) {
        // (In classic Windows mode the session was saved on entering it.)
        if !self.only_test && !self.classic {
            session::save(&self.wm);
        }
        self.anim.finish_now();
        self.bars.remove();
        bar::release_graphics();
        recovery::restore_all();
        self.parked.clear();
        info!("bye");
    }

    pub(super) fn run_loop(&mut self, rx: &Receiver<Cmd>) {
        let mut msg = MSG::default();
        loop {
            unsafe {
                if self.anim.active() || !self.borders.fades.is_empty() || overview::animating() {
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
            for t in tray::drain() {
                self.on_tray(t);
            }
            for l in launcher::drain() {
                self.on_launch(l);
            }
            for e in overview::drain() {
                self.on_overview(e);
            }
            for e in bar::drain() {
                let (m, a) = match e {
                    bar::BarEvent::Workspace { monitor, index } => (monitor, Action::Workspace(WsTarget::Id(index))),
                    bar::BarEvent::Scroll { monitor, delta } => (monitor, Action::Workspace(WsTarget::Relative(delta))),
                    bar::BarEvent::Restore(id) => {
                        // Restoring makes Windows report the end of the minimize (and the
                        // foreground), which brings it back into the layout.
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
                        win::close_window(Win::from_id(id));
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
            self.check_hover_pending();
            self.check_config();
            self.check_monitors();
            if self.exit {
                break;
            }
            self.tick_border_fades();
            // The overview follows the workspaces (windows opened, closed, moved meanwhile).
            if let Some(m) = overview::monitor() {
                match self.overview_model(m) {
                    Some(model) => overview::update(model),
                    None => overview::hide_now(),
                }
            }
            let overview_moving = overview::frame();
            if self.anim.active() {
                self.anim.frame();
                if !self.anim.active() {
                    self.on_anim_end();
                }
            } else if !self.borders.fades.is_empty() || overview_moving {
                compositor::wait_vblank();
            }
            self.check_min_sizes();
            self.check_closing();
            self.check_candidates();
            self.check_pending_tabs();
            self.check_raises();
        }
    }

    /// Animation over: note the tiled windows that are larger than their slot (an application
    /// refusing to be that small: Teams, Outlook, Settings...). Confirmed a moment later (a slow
    /// application may still be resizing), they become their minimum and the layout adapts.
    pub(super) fn on_anim_end(&mut self) {
        const SLACK: i32 = 2;
        let confirm = Instant::now() + Duration::from_millis(300);
        let fullscreen: HashSet<u64> = self
            .wm
            .workspaces
            .values()
            .filter_map(|ws| ws.fullscreen.map(|f| f.0))
            .collect();
        let ids: Vec<u64> = self
            .wm
            .windows
            .iter()
            .filter(|(_, s)| !s.floating && !s.minimized)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            let w = Win::from_id(id);
            let Some(t) = self.wm.last_rect(id) else { continue };
            if fullscreen.contains(&id) || self.drag.is_some_and(|d| d.win == w) || !w.exists() {
                continue;
            }
            let f = w.frame_rect();
            if f.w > t.w + SLACK || f.h > t.h + SLACK {
                self.min_sizes.pending.retain(|c| c.0 != w);
                self.min_sizes.pending.push((w, f, confirm));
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
            return;
        }
        const SLACK: i32 = 2;
        let now = Instant::now();
        let due: Vec<(Win, Rect, Instant)> = self.min_sizes.pending.iter().filter(|c| c.2 <= now).copied().collect();
        self.min_sizes.pending.retain(|c| c.2 > now);
        let mut changed = false;
        for (w, seen, _) in due {
            let id = w.id();
            // Not while anything moves; a hung application has not refused anything.
            if self.anim.active()
                || self.drag.is_some()
                || !w.exists()
                || unsafe { IsHungAppWindow(w.hwnd()) }.as_bool()
            {
                continue;
            }
            let (Some(t), f) = (self.wm.last_rect(id), w.frame_rect()) else {
                continue;
            };
            if f != seen {
                continue;
            }
            let mw = if f.w > t.w + SLACK { f.w } else { 0 };
            let mh = if f.h > t.h + SLACK { f.h } else { 0 };
            if (mw > 0 || mh > 0) && self.wm.note_min_size(id, mw, mh) {
                debug!("min size {:?} '{}': {mw}x{mh} (slot {}x{})", w, w.title(), t.w, t.h);
                changed = true;
            }
        }
        if self.min_sizes.pending.is_empty() && self.min_sizes.timer != 0 {
            unsafe {
                let _ = KillTimer(None, self.min_sizes.timer);
            }
            self.min_sizes.timer = 0;
        }
        if changed {
            self.apply(true);
        }
    }

    /// Give taskbar buttons back once the window sits on a monitor (and the animation is over),
    /// so the button lands on that monitor's taskbar.
    pub(super) fn check_pending_tabs(&mut self) {
        if self.tabs.pending.is_empty() {
            return;
        }
        let mons: Vec<Rect> = self.mons.iter().map(|m| m.rect).collect();
        let anim = self.anim.active();
        self.tabs.pending.retain(|(w, since)| {
            if !w.exists() {
                recovery::tab_shown(*w);
                return false;
            }
            let r = w.window_rect();
            let on_screen = mons.iter().any(|m| m.contains(r.center().0, r.center().1));
            let waited = since.elapsed();
            if (on_screen && !anim && waited >= Duration::from_millis(60)) || waited >= Duration::from_secs(3) {
                taskbar::show_tab(*w);
                recovery::tab_shown(*w);
                return false;
            }
            true
        });
        unsafe {
            if self.tabs.pending.is_empty() {
                if self.tabs.timer != 0 {
                    let _ = KillTimer(None, self.tabs.timer);
                    self.tabs.timer = 0;
                }
            } else if self.tabs.timer == 0 {
                // Keep the loop ticking until they are all back.
                self.tabs.timer = SetTimer(None, 0, 50, None);
            }
        }
    }

    /// Windows whose close animation ran but which are still there (e.g. "save changes?"):
    /// manage them again.
    pub(super) fn check_closing(&mut self) {
        if self.closing.is_empty() || self.anim.active() {
            return;
        }
        let survivors: Vec<Win> = self.closing.drain().filter(|w| w.exists() && w.is_visible()).collect();
        for w in survivors {
            if self.should_manage(w) && self.manage(w, AddPlace::Focused) {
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
            Cmd::Input(InputEvent::VolumeKey) => bar::refresh_soon(),
            Cmd::Quit => self.exit = true,
            Cmd::Ipc(r) => {
                let answer = self.ipc_answer(&r.text);
                let _ = r.reply.send(answer);
            }
            Cmd::SimMonitors(keep) => {
                let mons = match keep {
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
            Cmd::SimDragStart(i) => {
                if let Some(w) = self.test_window(i) {
                    self.on_event(EVENT_SYSTEM_MOVESIZESTART, w);
                }
            }
            Cmd::SimDragEnd(i, x, y) => {
                if let Some(w) = self.test_window(i) {
                    self.on_drag_end(w, (x, y));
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
        if let Action::Launcher(text) = a {
            overview::hide_now();
            self.open_launcher(text);
            return;
        }
        if a == Action::Overview {
            self.open_overview();
            return;
        }
        if a == Action::ToggleTaskbar {
            taskbar::toggle_peek();
            return;
        }
        if a == Action::Minimize {
            // Windows reports it back (EVENT_SYSTEM_MINIMIZESTART), which updates the layout.
            if let Some(f) = self.wm.focused {
                win::minimize_window(Win::from_id(f));
            }
            return;
        }
        let mut fx = Effects::default();
        if let Some((x, y)) = at {
            fx.merge(self.wm.focus_monitor_at(x, y));
        }
        fx.merge(self.wm.dispatch(&a));
        debug!("dispatch {a:?} -> {fx:?}");
        let before = self.wm.focused;
        self.handle(fx);
        // Keyboard binds (not the mouse wheel) that moved the focus bring the cursor along.
        if at.is_none() && self.wm.focused != before {
            if let Some(f) = self.wm.focused {
                self.warp_cursor_to(f);
            }
        }
        debug!("{}", self.summary());
    }
}
