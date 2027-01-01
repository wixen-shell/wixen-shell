//! Which windows Wixen-Shell manages, and taking them in: window rules, startup, windows showing up late.

use super::*;
use wixen_core::layout::{Mode, Ribbon};

/// Windows that showed or took the foreground without being manageable yet.
#[derive(Default)]
pub(super) struct Candidates {
    /// Each window and until when to look at it again (see `check_candidates`).
    pub(super) waiting: HashMap<Win, Instant>,
    pub(super) timer: usize,
    /// Popups already centered on the monitor they belong on (see `place_popup`).
    pub(super) preplaced: HashSet<Win>,
    /// Windows just managed, and until when one moving itself to another monitor (restoring its
    /// last position: Firefox...) is put back (see `on_settling_moved`).
    pub(super) settling: HashMap<Win, Instant>,
    /// Wakes the loop while veiled windows wait to become manageable (see `check_veils`).
    pub(super) veil_timer: usize,
}

/// Size limits (min frame, max window rect) of new windows, asked by `probe_sizes`.
type Probed = (Win, Option<(i32, i32)>, Option<(i32, i32)>);
static PROBED: std::sync::Mutex<Vec<Probed>> = std::sync::Mutex::new(Vec::new());

/// Ask `w` its size limits (WM_GETMINMAXINFO) on another thread, then wake the main loop, which
/// applies them (`apply_probed_sizes`).
fn probe_sizes(w: Win) {
    let wake = waker(unsafe { GetCurrentThreadId() });
    std::thread::spawn(move || {
        let found = (w, win::min_frame_size(w), win::max_window_size(w));
        PROBED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(found);
        wake();
    });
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
    /// The workspace of the application that opened new window `w` (Visual Studio starting the
    /// program it debugs, its browser, its console in Windows Terminal), when it is not the one
    /// new windows open on: up the tree of `w`'s process if it just started (an application's
    /// new window opens where the user is), or the program whose console Windows Terminal was
    /// just handed. Not for what the shell, Explorer or Wixen-Shell launched.
    fn caller_ws(&self, w: Win) -> Option<wixen_core::wm::WsId> {
        use crate::sys::process::{self, Caller};
        let (procs, now) = process::list();
        let mut ws_of: HashMap<u32, wixen_core::wm::WsId> = HashMap::new();
        for (id, s) in &self.wm.windows {
            ws_of.entry(Win::from_id(*id).pid()).or_insert(s.ws);
        }
        // (An application with windows on several workspaces: the focused one's.)
        if let Some((f, s)) = self.wm.focused.and_then(|f| Some((f, self.wm.windows.get(&f)?))) {
            ws_of.insert(Win::from_id(f).pid(), s.ws);
        }
        let known = |pid| ws_of.get(&pid).copied();
        let own = std::process::id();
        let pid = w.pid();
        let fresh = procs
            .get(&pid)
            .and_then(|p| p.created)
            .is_some_and(|c| now.saturating_sub(c) < 10 * 10_000_000);
        let ws = match process::caller(&procs, pid, own, known) {
            Caller::Found(ws) if fresh => ws,
            Caller::Com => match process::handed_console(&procs, now, Duration::from_secs(5))
                .map(|c| process::caller(&procs, c, own, known))
            {
                Some(Caller::Found(ws)) => ws,
                _ => return None,
            },
            _ => return None,
        };
        let here = self.wm.monitors.get(self.open_monitor()).map(|m| m.active_ws);
        (Some(ws) != here).then_some(ws)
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
        // Covering its whole monitor: one of a per-monitor set (Snipping Tool's overlay, one per
        // screen), not a popup opened in the wrong place.
        if r.intersection(&src.full) == src.full {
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
            || (w.pid() == unsafe { windows::Win32::System::Threading::GetCurrentProcessId() }
                && !self.only_test
                && w.class() != crate::ui::viewer::CLASS)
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
            .filter(|w| w.exists() && !self.wm.is_managed(w.id()) && self.manage_now(*w))
            .collect();
        let wm = &self.wm;
        let held = crate::sys::input::any_button_down();
        self.candidates
            .waiting
            .retain(|w, until| (*until > now || held) && w.exists() && !wm.is_managed(w.id()) && !ready.contains(w));
        for w in ready {
            if self.manage(w, AddPlace::Focused) {
                debug!("managed late {:?} '{}'", w, w.title());
                self.adopt(w, fg == Some(w));
            }
        }
    }

    /// Window `w` is about to show, or just did (`why`). An image of the screen covers its place until
    /// it pops in, `max` at most: its veil (`sys::veil`), which can only be asked for once it shows,
    /// takes Explorer up to 160 ms for the first window of an application, several images of it where
    /// Windows put it.
    pub(super) fn cover_opening(&mut self, w: Win, why: &str, max: Duration) {
        let held = self.anim.is_manual() && self.open_hold.is_none();
        let free = self.drag.is_none() && self.ws_drag.is_none() && !held && !overview::is_open();
        if !free
            || self.no_cover
            || !self.cfg.open_anim.enabled
            || w.is_cloaked()
            || !w.style().contains(WS_THICKFRAME)
            || !veil::candidate(w, self.only_test)
        {
            return;
        }
        // (Covered already: again, it may have gone to another monitor since. Another one was, created
        // just before by the same application and never shown: this one takes its turn.)
        let since = self.open_hold.filter(|h| h.win == w).map(|h| h.since);
        if let Some(other) = self.open_hold.take_if(|h| h.win != w) {
            self.anim.uncover(other.win, true);
        }
        if self.anim.cover(w) {
            if since.is_none() {
                debug!("{:?} '{}' {why}: covered", w, w.title());
            }
            let now = Instant::now();
            self.open_hold = Some(OpenHold {
                win: w,
                since: since.unwrap_or(now),
                until: now + max,
                only_created: false,
            });
        }
    }

    /// Window `w` was just created, most often a few ms before it shows: covered already then. Some
    /// never show: not over a fullscreen window.
    pub(super) fn on_created(&mut self, w: Win) {
        let fullscreen = |m: &wixen_core::wm::MonitorState| {
            let ws = self.wm.workspaces.get(&m.active_ws);
            ws.is_some_and(|ws| ws.fullscreen.is_some())
        };
        // (After another one, never shown: browsers create an empty one before theirs.)
        let free = self.open_hold.is_none_or(|h| h.only_created);
        if free && !w.is_visible() && !self.wm.monitors.iter().any(fullscreen) {
            self.cover_opening(w, "created", CREATED_HOLD_MAX);
            if let Some(hold) = self.open_hold.as_mut().filter(|h| h.win == w) {
                hold.only_created = true;
            }
        }
    }

    /// Manage new window `w` if it can be now: it pops in. Returns whether it is. Its place is covered
    /// first: finding where it goes takes 10 to 70 ms.
    pub(super) fn take_in(&mut self, w: Win) -> bool {
        if !self.manage_now(w) {
            return false;
        }
        self.cover_opening(w, "shows", OPEN_HOLD_MAX);
        if self.manage(w, AddPlace::Focused) {
            self.adopt(w, true);
            return true;
        }
        self.uncover_opening(w);
        false
    }

    /// `w` pops in, or is shown as it is: its place is no longer covered.
    fn uncover_opening(&mut self, w: Win) {
        if let Some(hold) = self.open_hold.take_if(|h| h.win == w) {
            debug!("{:?} covered for {} ms", w, hold.since.elapsed().as_millis());
            let keep = self.drag.is_some() || self.ws_drag.is_some() || self.close_hold.is_some();
            self.anim.uncover(w, keep);
        }
    }

    /// The window `cover_opening` waits for is gone, or does not show after all. Else its place is covered
    /// again once an animation is over, or what the image shows has changed.
    pub(super) fn check_opening(&mut self) {
        if let Some(hold) = self.open_hold {
            if !hold.win.exists() || Instant::now() > hold.until {
                self.uncover_opening(hold.win);
            } else if (!self.anim.shown() || self.anim.outdated()) && !overview::is_open() {
                self.anim.cover(hold.win);
            }
        }
    }

    /// A drag begins: the overlay is no longer held for a window about to show.
    pub(super) fn release_opening(&mut self) {
        if let Some(hold) = self.open_hold {
            self.uncover_opening(hold.win);
        }
    }

    /// A window just managed as new: it pops in, and gets the focus when `focus` unless a
    /// `silent` rule placed it.
    pub(super) fn adopt(&mut self, w: Win, focus: bool) {
        self.uncover_opening(w);
        self.candidates.preplaced.remove(&w);
        let now = Instant::now();
        self.candidates.settling.retain(|_, until| *until > now);
        self.candidates.settling.insert(w, now + Duration::from_secs(3));
        self.opening.insert(w, self.cfg.open_anim);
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

    /// The veil thread hid new window `w` (`sys::veil`): manage it now if it can be (it pops
    /// in from its veil), or show it again.
    pub(super) fn on_veiled(&mut self, w: Win) {
        if self.wm.is_managed(w.id()) || !w.exists() {
            return;
        }
        if !self.take_in(w) {
            self.lift_refused(w);
        }
    }

    /// `w`, veiled when it showed, is not managed: shown again, unless it is about to become
    /// manageable (see `still_coming`): it pops in from its veil then.
    pub(super) fn lift_refused(&mut self, w: Win) {
        let coming = still_coming(w);
        if !veil::is_veiled(w) {
            // (Covered since it was created: no longer than that, now that it shows.)
            if let Some(hold) = self.open_hold.as_mut().filter(|h| h.win == w && w.is_visible()) {
                hold.until = hold.until.min(Instant::now() + coming.unwrap_or_default());
            }
            return;
        }
        if coming.is_some() {
            // (Its veil may not be taken yet.)
            self.cover_opening(w, "shows, not ready", PENDING_WAIT);
            return;
        }
        // (Read again: it may have become manageable since it was refused, its frame or title
        // just set. Then `check_veils` takes it in, soon.)
        if self.manage_now(w) {
            self.wake_for_veils();
        } else {
            veil::lift(w, None);
            self.uncover_opening(w);
        }
    }

    fn wake_for_veils(&mut self) {
        if self.candidates.veil_timer == 0 {
            self.candidates.veil_timer = unsafe { SetTimer(None, 0, 10, None) };
        }
    }

    /// Veiled managed windows no animation shows: unveiled once at their slot (no animation,
    /// under the overview, a workspace not shown...). Those animated are unveiled at its end.
    pub(super) fn check_veils(&mut self) {
        let mut waiting = false;
        for w in veil::veiled() {
            if !self.wm.is_managed(w.id()) {
                if self.should_manage(w) {
                    // Became manageable without telling (its title or frame came, see `still_coming`).
                    self.on_veiled(w);
                } else {
                    match still_coming(w) {
                        Some(wait) if veil::age(w).is_none_or(|a| a <= wait) => waiting = true,
                        // (Manageable since `should_manage` above: taken in next time.)
                        _ if self.should_manage(w) => waiting = true,
                        // Still not manageable after a moment: it stays as it is (a splash screen...).
                        _ => self.lift_refused_now(w),
                    }
                }
                continue;
            }
            if self.anim.animates(w) {
                continue;
            }
            let slot = self
                .wm
                .placements()
                .into_iter()
                .find(|(id, _)| *id == w.id())
                .and_then(|(_, p)| match p {
                    Placement::Visible(frame) => Some(w.window_rect_for(frame)),
                    Placement::Hidden => None,
                });
            veil::lift(w, slot);
        }
        // Their styles and titles change without any event: looked at often meanwhile.
        if waiting {
            self.wake_for_veils();
        } else {
            stop_timer(&mut self.candidates.veil_timer);
        }
    }

    fn lift_refused_now(&mut self, w: Win) {
        // (Its application still cloaking it: the veil thread lifts it at VEIL_MAX at most.)
        if w.cloak_flags() & !shellcloak::SHELL == 0 {
            debug!(
                "veil {:?} '{}' [{}]: never manageable ({}), shown as it is",
                w,
                w.title(),
                w.class(),
                w.not_app_window_because().unwrap_or("refused")
            );
            veil::lift(w, None);
            self.uncover_opening(w);
        }
    }

    /// `w` has a `maximize` rule: its maximize button is its application's.
    pub(super) fn keeps_maximize(&self, w: Win) -> bool {
        let floating = self.wm.windows.get(&w.id()).is_some_and(|s| s.floating);
        self.cfg
            .rules_for(&RuleSubject::of(w).info(floating))
            .contains(&RuleEffect::Maximize)
    }

    /// `should_manage`, for a window that just showed up: not while a mouse button is held, as
    /// a browser tab pulled out makes a new window that must follow the cursor, not be tiled:
    /// `on_new_dragged` takes it in lifted, or else `consider_later` once the button is released.
    pub(super) fn manage_now(&self, w: Win) -> bool {
        !crate::sys::input::any_button_down() && self.should_manage(w)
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
            self.wm.opened = None;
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
        // Fixed-size windows (dialogs, some utilities) cannot be tiled sensibly. (One opened
        // fullscreen by itself has no border either: tiled once it leaves it.)
        let app_fullscreen = w.has_fullscreen_style();
        let mut floating = !w.style().contains(WS_THICKFRAME) && !app_fullscreen;
        let subject = RuleSubject::of(w);
        let effects = self.cfg.rules_for(&subject.info(floating));
        let RuleSubject { class, title, wclass } = subject;
        let new_window = place == AddPlace::Focused;
        // The application opens a new window after activating an existing one: nothing to follow
        // nor to point at (and, opened from the dock, it is not a single instance).
        if let Some((_, Some(id), _)) = self
            .self_activated
            .take_if(|(f, ..)| new_window && f.exe_stem().eq_ignore_ascii_case(&w.exe_stem()))
        {
            dock::set_single(&id, false);
        }
        let mut place = place;
        let mut rect = w.frame_rect();
        // Minimized: its frame is off-screen and tiny; where it will be restored instead (a window
        // rect: without its invisible borders, as last known shown).
        if w.is_minimized() {
            let origin = self.mons.iter().find(|m| m.primary).map_or(Rect::default(), |m| m.work);
            if let Some(r) = w.normal_rect() {
                rect = Rect::new(r.x + origin.x, r.y + origin.y, r.w, r.h).inset(w.invisible_borders());
            }
        }
        let mut silent = false;
        let mut mode = None;
        let mut target_mon = match place {
            AddPlace::ByRect => self.wm.monitor_at(rect),
            // New windows open on the focused monitor, which follows the mouse.
            AddPlace::Focused => self.open_monitor(),
            // (Its geometry rules and its floating frame are about the monitor it goes to.)
            AddPlace::Channel { monitor, .. } => monitor.min(self.wm.monitors.len() - 1),
            AddPlace::Ws(ws) => self
                .wm
                .workspaces
                .get(&ws)
                .map_or(self.wm.focused_monitor, |x| x.monitor),
        };
        if place == AddPlace::Focused && target_mon != self.wm.focused_monitor {
            place = AddPlace::Channel {
                monitor: target_mon,
                index: None,
            };
        }
        // Opened by another application: on its workspace, without taking the focus there.
        let dialog = w.owner().is_some();
        let caller = (new_window && !dialog).then(|| self.caller_ws(w)).flatten();
        if let Some((ws, m)) = caller.and_then(|ws| Some((ws, self.wm.workspaces.get(&ws)?.monitor))) {
            debug!(
                "{:?} '{}' opened by an application on monitor {m}: on its workspace",
                w,
                w.title()
            );
            place = AddPlace::Ws(ws);
            target_mon = m;
            silent = true;
        }
        // A dialog floats, on its owner's workspace (it goes with it).
        if dialog {
            floating = true;
            let owner_ws = w.owner().and_then(|o| self.wm.windows.get(&o.id())).map(|s| s.ws);
            if let Some((ws, m)) = owner_ws.and_then(|ws| Some((ws, self.wm.workspaces.get(&ws)?.monitor))) {
                place = AddPlace::Ws(ws);
                target_mon = m;
            }
        }
        for e in &effects {
            match e {
                RuleEffect::Float | RuleEffect::Pin => floating = true,
                // (A dialog is never tiled.)
                RuleEffect::Tile => floating = dialog,
                RuleEffect::Fullscreen => mode = Some(Action::Fullscreen),
                RuleEffect::Focus => mode = Some(Action::Focus),
                _ => {}
            }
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
                RuleEffect::Center => rect = rect.centered_in(wk),
                _ => {}
            }
        }
        if floating && !wk.intersects(&rect) {
            rect = rect.centered_in(wk);
        }
        // Opened by a keyboard shortcut: it splits the tile under the mouse, on the mouse's side.
        // Not from a click on the dock or the launcher: the mouse is on them.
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
            if let Some(s) = self.wm.windows.get_mut(&w.id()) {
                s.centered = effects.contains(&RuleEffect::Center);
            }
            veil::set_managed(w, true);
            debug!(
                "manage {:?} '{}' [{}] class={class} floating={floating} rules={effects:?} mouse={mouse:?}",
                w, title, wclass
            );
            // Its size limits, if it tells. A window just opened may take ~100 ms to answer
            // (VS Code starting): asked on another thread, or the open animation, which hides it
            // where Windows put it (often another monitor), would wait for it.
            if new_window {
                if let Some(min) = self.app_mins.get(&(class.clone(), wclass.clone())) {
                    self.wm.set_min_size(w.id(), *min);
                }
                probe_sizes(w);
            } else {
                self.apply_sizes(w, win::min_frame_size(w), win::max_window_size(w));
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
            if let Some(mode) = mode {
                self.wm.on_focus(w.id());
                // (Opened in a workspace already in `focus` mode: again would end it.)
                let ws = &self.wm.workspaces[&self.wm.windows[&w.id()].ws];
                if mode != Action::Focus || floating || ws.focus.is_none() {
                    self.wm.dispatch(&mode);
                }
            }
            if effects.contains(&RuleEffect::Pin) {
                self.wm.toggle_pin(w.id());
            }
            if app_fullscreen {
                self.app_fullscreen.insert(w);
                self.wm.set_fullscreen(w.id(), true);
                debug!("{:?} '{}' opened fullscreen by itself", w, title);
            }
        }
        added
    }

    /// `w`'s size limits, as it told them: the layout never gives it less than `min` (frame) nor
    /// more than `max` (window rect). Returns whether that changes the layout.
    fn apply_sizes(&mut self, w: Win, min: Option<(i32, i32)>, max: Option<(i32, i32)>) -> bool {
        let mut changed = false;
        if let Some((mw, mh)) = min {
            changed |= self.wm.set_min_size(w.id(), (mw, mh));
            self.app_mins.insert((w.exe_stem(), w.class()), (mw, mh));
            debug!("min size {:?} '{}': {mw}x{mh} (asked)", w, w.title());
        }
        // shortcut: only a window limited when managed is followed (re-read on each placement);
        // one limited later is not. Check every window then, at a cost on each layout.
        if let Some((mw, mh)) = max.filter(|(mw, mh)| self.mons.iter().any(|m| *mw < m.rect.w || *mh < m.rect.h)) {
            changed |= self.max_sizes.insert(w, (mw, mh)) != Some((mw, mh));
            debug!("max size {:?} '{}': {mw}x{mh} (asked)", w, w.title());
        }
        changed
    }

    /// Size limits `probe_sizes` got: applied, relaid out if they change the layout.
    pub(super) fn apply_probed_sizes(&mut self) {
        let found = std::mem::take(&mut *PROBED.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        let mut relayout = false;
        for (w, min, max) in found {
            if self.wm.is_managed(w.id()) {
                relayout |= self.apply_sizes(w, min, max);
            }
        }
        if relayout {
            self.handle(Effects {
                relayout: true,
                ..Default::default()
            });
        }
    }

    pub(super) fn startup(&mut self) {
        // The first shell cloak would otherwise wait ~15-20 ms for it, while a new window shows.
        shellcloak::warm_up();
        // Where the windows were when Wixen-Shell last stopped (test runs start from scratch).
        let saved = if self.only_test {
            session::Session::default()
        } else {
            session::load()
        };
        // Each workspace gets its mode below, once it has its windows.
        let default_mode = std::mem::take(&mut self.wm.default_mode);
        let keys: Vec<String> = self.wm.monitors.iter().map(|m| m.key.clone()).collect();
        let mon_of = |key: &str| keys.iter().position(|k| k == key);
        let entry = |w: Win| saved.windows.get(&w.id()).filter(|e| e.pid == w.pid());
        // Every workspace number saved exists: the windows go back to theirs, even past an empty
        // one that was shown (removed again below unless it is still shown).
        for (key, n) in saved
            .windows
            .values()
            .map(|e| (&e.monitor, e.ws))
            .chain(saved.active.iter().map(|(k, n)| (k, *n)))
        {
            if let Some(m) = mon_of(key) {
                self.wm.ensure_ws(m, n.clamp(1, 100) as usize);
            }
        }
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
            .filter(|w| self.should_manage(*w) || w.is_minimized() && w.is_app_window() && entry(*w).is_some())
            .map(|w| {
                // Its invisible borders as it had them shown: still minimized, it would otherwise
                // be placed with those of its minimized caption once restored.
                if let Some(b) = entry(w).and_then(|e| e.borders) {
                    w.remember_borders(b);
                }
                let place = entry(w).and_then(|e| {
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
            if !self.manage(w, at) {
                continue;
            }
            // As it was: tiled or floating, pinned, its floating frame (on its monitor).
            if let Some((e, floating)) = entry(w).and_then(|e| Some((e, e.floating?))) {
                let work = self.wm.windows.get(&w.id()).and_then(|s| self.wm.workspaces.get(&s.ws));
                let work = work.map(|x| self.wm.monitors[x.monitor].work);
                let rect = e.rect.zip(work).map(|(r, k)| r.translate(k.x, k.y));
                // (Floating with its workspace: a tile until that one gets its mode, below.)
                let own = floating && !e.freed;
                self.wm
                    .restore_window(w.id(), own, e.pinned, e.pin_floated, e.waiting, rect);
                if let Some(s) = self.wm.windows.get_mut(&w.id()) {
                    s.zoomed = e.zoomed && floating;
                    s.arranged = e.freed;
                }
            }
            if minimized {
                let _ = self.wm.set_minimized(w.id(), true);
            }
        }
        // Windows already open: none will activate itself on opening (see `track_activation`).
        self.silent_new.clear();
        info!(
            "managing {} window(s), {restored} back on their workspace",
            self.wm.windows.len()
        );
        // Each workspace as it was: its tiling, fullscreen window, mode. The others are new.
        let ws_at = |wm: &wixen_core::wm::Wm, key: &str, n: i32| {
            wm.monitors[mon_of(key)?].channel.get((n.max(1) - 1) as usize).copied()
        };
        let mut new: Vec<_> = self.wm.workspaces.keys().copied().collect();
        for x in &saved.workspaces {
            if let Some(ws) = ws_at(&self.wm, &x.monitor, x.ws) {
                new.retain(|id| *id != ws);
                let tree = &mut self.wm.workspaces.get_mut(&ws).unwrap().tree;
                tree.master = x.master;
                tree.ribbon = x.ribbon.clone().map(Ribbon::new);
                let focus = x.focus.as_ref().map(|(m, s)| (m.clone(), s.as_ref()));
                self.wm.restore_ws(ws, x.tree.as_ref(), x.fullscreen, focus);
                if x.free {
                    self.wm.set_mode(ws, Mode::Floating);
                }
            }
        }
        for ws in new {
            // (A window rule may have put it in `focus` mode.)
            if self.wm.workspaces[&ws].focus.is_none() {
                self.wm.set_mode(ws, default_mode);
            }
        }
        self.wm.default_mode = default_mode;
        // Each monitor shows the workspace it showed.
        for (key, n) in &saved.active {
            if let Some(ws) = ws_at(&self.wm, key, *n) {
                let m = self.wm.workspaces[&ws].monitor;
                self.wm.monitors[m].active_ws = ws;
            }
        }
        // The snapshots, on those workspaces (one left empty is dropped below with it).
        for (n, shown) in &saved.snapshots {
            let ids: Vec<_> = shown.iter().filter_map(|(k, i)| ws_at(&self.wm, k, *i)).collect();
            if !ids.is_empty() {
                self.wm.snapshots.insert(*n, ids);
            }
        }
        let all: Vec<_> = self.wm.workspaces.keys().copied().collect();
        for ws in all {
            self.wm.gc_ws(ws);
        }
        // The windows with no room wait, floating; those that waited are tiled if there is now.
        self.wm.opened = None;
        let _ = self.wm.settle();
        self.show_notices();
        if !self.only_test {
            // Index the applications and the files now, so the launcher has them on first use.
            launcher::refresh_apps(Duration::ZERO);
            launcher::refresh_files(&self.cfg.launcher.files);
        }
        // The floating windows in the order they are in on the screen.
        let order = win::enum_windows();
        for x in self.wm.workspaces.values_mut() {
            let rank = |w: &u64| order.iter().position(|o| o.id() == *w);
            x.floating.sort_by_key(|w| std::cmp::Reverse(rank(w)));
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
                if let Some(id) = self.wm.mru_on(ws, false, None) {
                    self.wm.on_focus(id);
                    win::focus_window(Win::from_id(id));
                }
            }
        }
        self.focus_requests();
        self.apply(true);
        // (`apply` only places the windows: the focused one would keep the inactive border.)
        self.update_borders();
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
        veil::set_managed(Win::from_id(id), false);
        // The focused window of a shown workspace went away: see `handle`.
        if fx.focus.is_some() && before.is_some() {
            self.refocus_cursor = true;
        }
        if let Some(ws) = before {
            self.note_if_emptied(ws);
        }
        fx
    }

    /// Shown workspace `ws` has no window left on screen (the last one closed or minimized):
    /// remember its monitor for a moment (see `just_emptied_monitor`).
    pub(super) fn note_if_emptied(&mut self, ws: wixen_core::wm::WsId) {
        let empty = !self.wm.windows.values().any(|s| s.ws == ws && !s.minimized);
        if let Some(m) = self.wm.workspaces.get(&ws).map(|x| x.monitor).filter(|_| empty) {
            self.emptied = Some((m, Instant::now()));
        }
    }
}

/// How long a veiled window refused for now is waited for to become manageable: applications
/// finish their window after showing it (Firefox titles its first one ~350 ms later, Visual
/// Studio frames its main window ~35 ms later). One that never does (a splash screen) shows
/// that much later, without a flash.
const PENDING_WAIT: Duration = Duration::from_millis(500);

/// Veiled `w` is not manageable yet but may become so, and how long it is waited for then:
/// as long as its application still cloaks it itself (WinUI apps, until their window is
/// ready), else `PENDING_WAIT`. None: it never will.
fn still_coming(w: Win) -> Option<Duration> {
    if w.cloak_flags() & !shellcloak::SHELL != 0 {
        Some(veil::VEIL_MAX)
    } else if w.never_app_window() {
        None
    } else {
        Some(PENDING_WAIT)
    }
}
