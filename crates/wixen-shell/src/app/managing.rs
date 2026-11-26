//! Which windows Wixen-Shell manages, and taking them in: window rules, startup, windows showing up late.

use super::*;

/// Windows that showed or took the foreground without being manageable yet.
#[derive(Default)]
pub(super) struct Candidates {
    /// Each window and until when to look at it again (see `check_candidates`).
    pub(super) waiting: HashMap<Win, Instant>,
    pub(super) timer: usize,
    /// Cloaked windows already moved to the monitor they will open on (see `preplace_cloaked`).
    pub(super) preplaced: HashSet<Win>,
    /// Windows just managed, and until when one moving itself to another monitor (restoring its
    /// last position: Firefox...) is put back (see `on_settling_moved`).
    pub(super) settling: HashMap<Win, Instant>,
}
/// What window rules look at in a window.
struct RuleSubject {
    /// Executable name without ".exe".
    class: String,
    title: String,
    /// Win32 window class.
    wclass: String,
}

impl RuleSubject {
    fn of(w: Win) -> Self {
        let class = w.exe_stem();
        RuleSubject {
            class,
            title: w.title(),
            wclass: w.class(),
        }
    }

    fn info(&self, floating: bool) -> WinInfo<'_> {
        WinInfo {
            class: &self.class,
            title: &self.title,
            wclass: &self.wclass,
            floating,
        }
    }
}
impl App {
    /// A window still cloaked that will be managed once shown (Windows Terminal...): Windows put
    /// it on some monitor (often the main one) and Wixen-Shell will open it on the current one. Move
    /// it there now, while nobody sees it, so it does not appear on the wrong monitor for a frame
    /// before the open animation covers it.
    pub(super) fn preplace_cloaked(&mut self, w: Win) {
        if !w.is_cloaked()
            || self.candidates.preplaced.contains(&w)
            || self.overlays.contains(&w)
            || w.is_minimized()
            || !w.is_app_window_once_shown()
            || self.only_test != (w.class() == TEST_CLASS)
        {
            return;
        }
        self.candidates.preplaced.insert(w);
        // The monitor `manage` will pick: a `monitor` rule, else the one under the mouse
        // (follow_mouse) or the focused one.
        let floating = !w.app_style().contains(WS_THICKFRAME);
        let rule_mon = self
            .cfg
            .rules_for(&RuleSubject::of(w).info(floating))
            .iter()
            .rev()
            .find_map(|e| match e {
                RuleEffect::Monitor(m) if *m < self.mons.len() => Some(*m),
                _ => None,
            });
        let target = rule_mon.unwrap_or_else(|| self.open_monitor());
        let r = w.window_rect();
        let (Some(dest), Some(from)) = (
            self.wm.monitors.get(target).map(|m| m.work),
            self.wm.monitors.get(self.wm.monitor_at(r)),
        ) else {
            return;
        };
        if from.work == dest {
            return;
        }
        // Same place relative to the monitor, kept inside it.
        let x = (dest.x + r.x - from.work.x).clamp(dest.x, (dest.right() - r.w).max(dest.x));
        let y = (dest.y + r.y - from.work.y).clamp(dest.y, (dest.bottom() - r.h).max(dest.y));
        debug!("preplace cloaked {:?} '{}' on monitor {target}", w, w.title());
        win::move_windows(&[(w, x, y)]);
    }

    /// The monitor new windows open on: the one under the mouse (follow_mouse) or the focused one.
    fn open_monitor(&self) -> usize {
        let (cx, cy) = win::cursor_pos();
        self.wm
            .monitors
            .iter()
            .position(|m| m.full.contains(cx, cy))
            .filter(|_| self.cfg.follow_mouse)
            .unwrap_or(self.wm.focused_monitor)
    }

    /// A window Wixen-Shell does not manage (splash screen, installer, message box...) that
    /// Windows or its application centered on another monitor, often the main one: centered on
    /// the monitor it belongs on instead (its owner's, else the one new windows open on).
    pub(super) fn place_popup(&mut self, w: Win) {
        let own_pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
        if self.candidates.preplaced.contains(&w)
            || self.overlays.contains(&w)
            || self.only_test != (w.class() == TEST_CLASS)
            || !w.is_visible()
            || w.is_cloaked()
            || w.is_minimized()
            || w.style().contains(WS_CHILD)
            || w.pid() == own_pid
            || win::is_shell_class(&w.class())
        {
            return;
        }
        let r = w.frame_rect();
        if r.w < 200 || r.h < 100 {
            return;
        }
        let from = self.wm.monitor_at(r);
        let target = match w.owner().filter(|o| o.is_visible() && !o.is_minimized()) {
            Some(o) => self.wm.monitor_at(o.frame_rect()),
            None => self.open_monitor(),
        };
        let (Some(src), Some(dest)) = (self.wm.monitors.get(from), self.wm.monitors.get(target)) else {
            return;
        };
        // Only a window centered on its monitor (as they are opened): a menu or a popup placed
        // next to something stays where it is.
        let (cx, cy) = r.center();
        let (sx, sy) = src.full.center();
        if from == target || (cx - sx).abs() > 48 || (cy - sy).abs() > 48 {
            return;
        }
        self.candidates.preplaced.insert(w);
        let (dx, dy) = dest.work.center();
        let wr = w.window_rect();
        debug!(
            "popup {:?} '{}' [{}] moved to monitor {target}",
            w,
            w.title(),
            w.class()
        );
        win::move_windows(&[(w, wr.x + dx - cx, wr.y + dy - cy)]);
    }

    /// `w` showed up (shown, uncloaked, activated) but is not manageable: look at it again for a
    /// moment, in case it becomes a normal window without telling (see `check_candidates`).
    pub(super) fn consider_later(&mut self, w: Win) {
        if self.candidates.waiting.contains_key(&w)
            || self.overlays.contains(&w)
            || self.closing.contains(&w)
            || self.wm.is_managed(w.id())
            || !w.exists()
            || self.only_test != (w.class() == TEST_CLASS)
            || (w.pid() == unsafe { windows::Win32::System::Threading::GetCurrentProcessId() } && !self.only_test)
        {
            return;
        }
        // Menus, tooltips, popups and child windows never become application windows.
        let ex = w.ex_style();
        if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) || w.style().contains(WS_CHILD) {
            return;
        }
        // (Input method windows: hidden, of every application.)
        if matches!(w.class().as_str(), "IME" | "MSCTFIME UI") {
            return;
        }
        let why = if w.is_minimized() {
            "minimized"
        } else if w.is_cloaked() {
            "cloaked"
        } else {
            w.not_app_window_because().unwrap_or("not a dialog")
        };
        debug!(
            "not managed yet {:?} '{}' [{}]: {why}; looking again for {}s",
            w,
            w.title(),
            w.class(),
            CANDIDATE_WAIT.as_secs()
        );
        self.candidates.waiting.insert(w, Instant::now() + CANDIDATE_WAIT);
        unsafe {
            if self.candidates.timer == 0 {
                self.candidates.timer = SetTimer(None, 0, 200, None);
            }
        }
    }

    /// Windows refused when they showed up that have become manageable since: manage them now,
    /// as if they had just opened.
    pub(super) fn check_candidates(&mut self) {
        if self.candidates.waiting.is_empty() {
            stop_timer(&mut self.candidates.timer);
            return;
        }
        let now = Instant::now();
        let fg = win::foreground();
        let ready: Vec<Win> = self
            .candidates
            .waiting
            .keys()
            .copied()
            .filter(|w| w.exists() && !self.wm.is_managed(w.id()) && self.should_manage(*w))
            .collect();
        let wm = &self.wm;
        self.candidates
            .waiting
            .retain(|w, until| *until > now && w.exists() && !wm.is_managed(w.id()) && !ready.contains(w));
        for w in ready {
            if self.manage(w, AddPlace::Focused) {
                debug!("managed late {:?} '{}'", w, w.title());
                self.adopt(w, fg == Some(w));
            }
        }
    }

    /// A window just managed as new: it pops in, and gets the focus when `focus` unless a
    /// `silent` rule placed it.
    pub(super) fn adopt(&mut self, w: Win, focus: bool) {
        self.candidates.preplaced.remove(&w);
        let now = Instant::now();
        self.candidates.settling.retain(|_, until| *until > now);
        self.candidates.settling.insert(w, now + Duration::from_secs(3));
        self.opening.insert(w);
        let mut fx = Effects {
            relayout: true,
            ..Default::default()
        };
        if focus && !self.silent_new.contains(&w) {
            fx.merge(self.wm.on_focus(w.id()));
        }
        self.handle(fx);
        // Some applications drop the always-on-top of their new window a moment after showing
        // it (a floating / pinned one would end up under the others): raise again later.
        if self.is_floating(w) {
            self.schedule_raise();
        }
    }

    pub(super) fn should_manage(&self, w: Win) -> bool {
        !self.overlays.contains(&w)
            && !self.closing.contains(&w)
            && (w.is_manageable() || w.is_dialog())
            // Test windows belong to test runs only (never to the real session).
            && (self.only_test == (w.class() == TEST_CLASS))
    }

    /// Window rules added or changed by a reload also apply to the windows already open: each
    /// window they match is placed again as if it had just opened (with all its rules), on its
    /// workspace unless a rule moves it. Unchanged rules leave the open windows alone.
    pub(super) fn apply_added_rules(&mut self, rules: &[WindowRule]) {
        if rules.is_empty() {
            return;
        }
        let dragged = self.drag.map(|d| d.win);
        let matched: Vec<Win> = self
            .wm
            .windows
            .iter()
            .filter(|(_, st)| !st.minimized)
            .map(|(id, st)| (Win::from_id(*id), st.floating))
            .filter(|(w, floating)| {
                let subject = RuleSubject::of(*w);
                Some(*w) != dragged && rules.iter().any(|r| r.matches(&subject.info(*floating)))
            })
            .map(|(w, _)| w)
            .collect();
        let focused = self.wm.focused;
        for w in matched {
            let Some(ws) = self.wm.take_out(w.id()) else {
                continue;
            };
            self.manage(w, AddPlace::Ws(ws));
            // Already open: its activations are the user's, not its own on opening.
            self.silent_new.remove(&w);
            self.wm.gc_ws(ws);
            info!("reloaded rules applied to {:?} '{}'", w, w.title());
        }
        // Taking a window out moved the focus: give it back if that window is still shown.
        if let Some(id) = focused {
            let shown = self.wm.windows.get(&id).is_some_and(|st| self.wm.is_ws_visible(st.ws));
            if shown {
                self.wm.on_focus(id);
            }
        }
    }

    pub(super) fn manage(&mut self, w: Win, place: AddPlace) -> bool {
        if w.is_maximized() {
            win::restore_window(w);
        }
        // Fixed-size windows (dialogs, some utilities) cannot be tiled sensibly.
        let mut floating = !w.app_style().contains(WS_THICKFRAME);
        let subject = RuleSubject::of(w);
        let effects = self.cfg.rules_for(&subject.info(floating));
        let RuleSubject { class, title, wclass } = subject;
        let new_window = place == AddPlace::Focused;
        let mut place = place;
        let mut rect = w.frame_rect();
        // Minimized: its frame is off-screen and tiny; where it will be restored instead.
        // shortcut: window rect (invisible borders included), fine for a floating window's place.
        if w.is_minimized() {
            let origin = self.mons.iter().find(|m| m.primary).map_or(Rect::default(), |m| m.work);
            if let Some(r) = w.normal_rect() {
                rect = Rect::new(r.x + origin.x, r.y + origin.y, r.w, r.h);
            }
        }
        let mut silent = false;
        let mut fullscreen = None;
        let mut target_mon = match place {
            AddPlace::ByRect => self.wm.monitor_at(rect),
            // Hyprland: new windows open on the focused monitor, which follows the mouse.
            AddPlace::Focused => self.open_monitor(),
            _ => self.wm.focused_monitor,
        };
        if place == AddPlace::Focused && target_mon != self.wm.focused_monitor {
            place = AddPlace::Channel {
                monitor: target_mon,
                index: None,
            };
        }
        // A dialog floats, on its owner's workspace (it goes with it).
        let dialog = w.owner().is_some();
        if dialog {
            floating = true;
            let owner_ws = w.owner().and_then(|o| self.wm.windows.get(&o.id())).map(|s| s.ws);
            if let Some((ws, m)) = owner_ws.and_then(|ws| Some((ws, self.wm.workspaces.get(&ws)?.monitor))) {
                place = AddPlace::Ws(ws);
                target_mon = m;
            }
        }
        let mut ws_index = None;
        for e in &effects {
            match e {
                RuleEffect::Float | RuleEffect::Pin => floating = true,
                // (A dialog is never tiled.)
                RuleEffect::Tile => floating = dialog,
                RuleEffect::Monitor(m) if *m < self.mons.len() => target_mon = *m,
                RuleEffect::Workspace { n, silent: s } => {
                    ws_index = Some(*n);
                    silent = *s;
                }
                RuleEffect::Fullscreen => fullscreen = Some(0),
                RuleEffect::Maximize => fullscreen = Some(1),
                _ => {}
            }
        }
        if ws_index.is_some() || effects.iter().any(|e| matches!(e, RuleEffect::Monitor(_))) {
            place = AddPlace::Channel {
                monitor: target_mon,
                index: ws_index,
            };
        }
        // Geometry rules (floating windows), relative to the target monitor's work area.
        let wk = self.mons.get(target_mon).map(|m| m.work).unwrap_or(rect);
        for e in &effects {
            match e {
                RuleEffect::Size(sw, sh) => {
                    rect = Rect::new(rect.x, rect.y, sw.resolve(wk.w).max(MIN_W), sh.resolve(wk.h).max(MIN_H))
                }
                RuleEffect::Move(x, y) => {
                    rect = Rect::new(wk.x + x.resolve(wk.w), wk.y + y.resolve(wk.h), rect.w, rect.h)
                }
                RuleEffect::Center => {
                    rect = Rect::new(wk.x + (wk.w - rect.w) / 2, wk.y + (wk.h - rect.h) / 2, rect.w, rect.h)
                }
                _ => {}
            }
        }
        if floating && !wk.intersects(&rect) {
            rect = Rect::new(wk.x + (wk.w - rect.w) / 2, wk.y + (wk.h - rect.h) / 2, rect.w, rect.h);
        }
        // shortcut: a removed `notitle` rule gives the title back only to windows managed again
        // (restart, classic mode); re-check open windows on reload if that matters.
        if effects.contains(&RuleEffect::NoTitle) {
            recovery::remove_title(w);
        }
        // Opened by a keyboard shortcut: it splits the tile under the mouse, on the mouse's side
        // (Hyprland). Not from a click on the dock or the launcher: the mouse is on them.
        // (Kept for the next window while this one floats: a splash screen.)
        let mouse = if new_window && !floating {
            self.key_launch
                .take_if(|at| at.elapsed() < EXEC_WAIT)
                .map(|_| win::cursor_pos())
        } else {
            None
        };
        let added = self.wm.add_window_at(w.id(), floating, rect, place, mouse);
        if added {
            debug!(
                "manage {:?} '{}' [{}] class={class} floating={floating} rules={effects:?} mouse={mouse:?}",
                w, title, wclass
            );
            // Its minimum size if it tells: the layout never gives it less.
            if let Some((mw, mh)) = win::min_frame_size(w) {
                self.wm.note_min_size(w.id(), mw, mh);
                debug!("min size {:?} '{}': {mw}x{mh} (asked)", w, title);
            }
            // shortcut: only a window limited when managed is followed (re-read on each placement);
            // one limited later is not. Check every window then, at a cost on each layout.
            if let Some((mw, mh)) =
                win::max_window_size(w).filter(|(mw, mh)| self.mons.iter().any(|m| *mw < m.rect.w || *mh < m.rect.h))
            {
                self.max_sizes.insert(w, (mw, mh));
                debug!("max size {:?} '{}': {mw}x{mh} (asked)", w, title);
            }
            self.decorate(w, false);
            // A tiled window is never above the floating ones. One born always-on-top is often
            // an application restoring it (VS Code saves it, made so while it was floating):
            // cleared, it also saves that on its next close.
            if !floating && w.ex_style().contains(WS_EX_TOPMOST) {
                debug!("always-on-top cleared on tiled {:?} '{}'", w, title);
                win::set_topmost(w, false, true);
            }
            if silent {
                self.silent_new.insert(w);
            }
            if let Some(mode) = fullscreen {
                self.wm.on_focus(w.id());
                self.wm.dispatch(&Action::Fullscreen(mode));
            }
            if effects.contains(&RuleEffect::Pin) {
                self.wm.toggle_pin(w.id());
            }
        }
        added
    }

    pub(super) fn startup(&mut self) {
        // Where the windows were when Wixen-Shell last stopped (test runs start from scratch).
        let saved = if self.only_test {
            session::Session::default()
        } else {
            session::load()
        };
        let keys: Vec<String> = self.wm.monitors.iter().map(|m| m.key.clone()).collect();
        let mon_of = |key: &str| keys.iter().position(|k| k == key);
        /// Where a window was in the saved session (field order = restore order).
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        struct SavedPlace {
            monitor: usize,
            workspace: i32,
            order: usize,
        }
        let mut wins: Vec<(Win, Option<SavedPlace>)> = win::enum_windows()
            .into_iter()
            .rev()
            // Minimized windows too when they have a saved place: managed as soon as restored,
            // they would otherwise land on the focused monitor as new windows.
            .filter(|w| {
                self.should_manage(*w)
                    || w.is_minimized()
                        && w.is_app_window()
                        && saved.windows.get(&w.id()).is_some_and(|e| e.pid == w.pid())
            })
            .map(|w| {
                let place = saved.windows.get(&w.id()).filter(|e| e.pid == w.pid()).and_then(|e| {
                    Some(SavedPlace {
                        monitor: mon_of(&e.monitor)?,
                        workspace: e.ws,
                        order: e.order,
                    })
                });
                (w, place)
            })
            .collect();
        // By monitor, workspace and rank (workspaces are created in order), the others after.
        wins.sort_by_key(|(_, place)| (place.is_none(), *place));
        let mut restored = 0;
        for (w, place) in wins {
            let at = match place {
                Some(SavedPlace { monitor, workspace, .. }) => {
                    restored += 1;
                    AddPlace::Channel {
                        monitor,
                        index: Some(workspace),
                    }
                }
                None => AddPlace::ByRect,
            };
            let minimized = w.is_minimized();
            if self.manage(w, at) && minimized {
                let _ = self.wm.set_minimized(w.id(), true);
            }
        }
        // Windows already open: none will activate itself on opening (see `track_activation`).
        self.silent_new.clear();
        info!(
            "managing {} window(s), {restored} back on their workspace",
            self.wm.windows.len()
        );
        // Each monitor shows the workspace it showed.
        for (key, n) in &saved.active {
            let Some(m) = mon_of(key) else { continue };
            if let Some(ws) = self.wm.monitors[m].channel.get((*n).max(1) as usize - 1).copied() {
                self.wm.monitors[m].active_ws = ws;
            }
        }
        if !self.only_test {
            // Index the applications now, so the launcher has them on first use.
            launcher::refresh_apps(Duration::ZERO);
        }
        // The window in front keeps the focus, unless it is on a workspace no longer shown: the
        // workspaces restored above win (focusing it would switch back to its workspace).
        let fg = win::foreground().filter(|w| {
            self.wm
                .windows
                .get(&w.id())
                .is_some_and(|s| saved.active.is_empty() || self.wm.is_ws_visible(s.ws))
        });
        match fg {
            Some(fg) => {
                self.wm.on_focus(fg.id());
            }
            None => {
                self.wm.focused_monitor = self.mons.iter().position(|m| m.primary).unwrap_or(0);
                // Something to type into on the main monitor's workspace, if anything is there.
                let ws = self.wm.monitors[self.wm.focused_monitor].active_ws;
                let first = self
                    .wm
                    .workspaces
                    .get(&ws)
                    .and_then(|w| w.tree.windows().first().copied());
                if let Some(id) = first {
                    self.wm.on_focus(id);
                    win::focus_window(Win::from_id(id));
                }
            }
        }
        self.apply(true);
    }

    /// Forget a managed window (closed / hidden). When it was the last one shown on its monitor,
    /// remember that monitor for a moment: Windows then activates some window elsewhere, and
    /// the focus must stay on the (now empty) monitor under the mouse.
    pub(super) fn remove_managed(&mut self, id: u64) -> Effects {
        let before = self
            .wm
            .windows
            .get(&id)
            .map(|s| s.ws)
            .filter(|ws| self.wm.is_ws_visible(*ws));
        let fx = self.wm.remove_window(id);
        // The focused window of a shown workspace went away: see `handle`.
        if fx.focus.is_some() && before.is_some() {
            self.refocus_cursor = true;
        }
        if let Some(ws) = before {
            let empty = !self.wm.windows.values().any(|s| s.ws == ws && !s.minimized);
            if let Some(m) = self.wm.workspaces.get(&ws).map(|x| x.monitor) {
                if empty {
                    self.emptied = Some((m, Instant::now()));
                }
            }
        }
        fx
    }
}
