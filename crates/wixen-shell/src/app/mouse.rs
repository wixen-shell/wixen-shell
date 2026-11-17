//! The mouse: moving and resizing windows by hand, mouse binds, focus follows mouse.

use super::*;

/// Live resize of tiled windows while a border is dragged.
pub(super) struct LiveResize {
    /// Frame each window was last sent.
    pub(super) sent: HashMap<Win, Rect>,
    /// Real frame of each window at the previous commit (a window staying larger than asked
    /// twice in a row refuses that size).
    pub(super) seen: HashMap<Win, Rect>,
    /// Last time the real windows were updated (throttled).
    pub(super) last_commit: Instant,
}

impl Default for LiveResize {
    fn default() -> Self {
        LiveResize {
            sent: HashMap::new(),
            seen: HashMap::new(),
            last_commit: Instant::now(),
        }
    }
}

/// Focus follows mouse with a delay (`wixen:follow_mouse_delay`).
#[derive(Default)]
pub(super) struct HoverFocus {
    /// Hovered window waiting for the delay before getting the focus.
    pub(super) pending: Option<(Win, Instant)>,
    pub(super) timer: usize,
}
impl App {
    /// Show where the tiled window being moved would land if released at (x, y) now.
    pub(super) fn update_drop_preview(&mut self, (x, y): (i32, i32)) {
        let Some(d) = self.drag.filter(|d| d.mode == DragMode::Move) else {
            self.drop_preview.hide();
            return;
        };
        match self.wm.drop_preview(d.win.id(), x, y) {
            Some(r) => {
                let rgb = self.cfg.active_border.unwrap_or(self.cfg.bar.accent);
                self.drop_preview.show(r, d.win, rgb);
            }
            None => self.drop_preview.hide(),
        }
    }

    /// The dragged window moved or changed size (window's own title bar / border drag).
    pub(super) fn on_drag_motion(&mut self, w: Win) {
        let Some(mut d) = self.drag else { return };
        let id = w.id();
        let cur = w.frame_rect();
        let floating = self.is_floating(w);
        if d.mode == DragMode::Pending {
            let resized = (cur.w - d.start.w).abs() > 1 || (cur.h - d.start.h).abs() > 1;
            let moved = cur.x != d.start.x || cur.y != d.start.y;
            if resized {
                d.mode = DragMode::Resize;
            } else if moved {
                d.mode = DragMode::Move;
                if !floating {
                    // Lift it out: neighbours fill the hole while it follows the cursor.
                    self.drag = Some(d);
                    self.anim.live = Some(w);
                    let fx = self.wm.begin_move(id);
                    debug!("drag: lift {:?}", w);
                    self.handle(fx);
                    self.update_drop_preview(win::cursor_pos());
                    return;
                }
            }
        }
        if d.mode == DragMode::Move && !floating {
            self.update_drop_preview(win::cursor_pos());
        }
        if d.mode == DragMode::Resize && !floating && cur != d.last {
            // Live: dividers follow the border, neighbours resize immediately (no animation).
            self.wm.resize_tiled(id, d.last, cur);
            d.last = cur;
            self.drag = Some(d);
            // The window itself follows the OS resize loop: draw it at its real rect.
            self.anim.live = Some(w);
            self.live_layout();
            return;
        }
        self.drag = Some(d);
    }

    /// Live resize: the overlay shows the new layout immediately (no waiting for the apps); the
    /// real windows follow asynchronously, at most every 60 ms, and get their final rect on release.
    pub(super) fn live_layout(&mut self) {
        let drag_win = self.drag.map(|d| d.win);
        let new_session = !self.anim.is_manual();
        if new_session {
            self.live.sent.clear();
            self.live.seen.clear();
        }
        let commit_due = self.live.last_commit.elapsed() >= Duration::from_millis(60);
        if commit_due {
            self.learn_live_refusals();
        }
        let targets: Vec<(Win, Rect)> = self
            .wm
            .placements()
            .into_iter()
            .filter_map(|(id, p)| match p {
                Placement::Visible(frame) => Some((Win::from_id(id), frame)),
                Placement::Hidden => None,
            })
            .filter(|(w, _)| w.exists())
            .collect();
        let frames: HashMap<Win, Rect> = targets.iter().copied().collect();
        let targets: Vec<(Win, Rect)> = targets.into_iter().map(|(w, f)| (w, w.window_rect_for(f))).collect();
        if new_session {
            // Only the monitor being resized gets the overlay.
            let mon = drag_win.and_then(|w| self.win_monitor(w));
            let wins: Vec<Win> = targets
                .iter()
                .map(|(w, _)| *w)
                .filter(|w| mon.is_none() || self.win_monitor(*w) == mon)
                .collect();
            self.anim.spec = self.cfg.move_anim;
            if let Err(e) = self.anim.manual_begin(&wins) {
                warn!("live resize overlay: {e:#}");
            }
        }
        // The OS-dragged window is drawn live by the animator: don't override its rect.
        let shown: Vec<(Win, Rect)> = targets
            .iter()
            .filter(|(w, _)| Some(*w) != self.anim.live)
            .copied()
            .collect();
        self.anim.manual_set(&shown);
        if commit_due {
            self.live.last_commit = Instant::now();
            for (w, _) in &shown {
                if let Some(f) = frames.get(w) {
                    self.live.sent.insert(*w, *f);
                }
            }
            let real: Vec<(Win, Rect)> = shown.into_iter().filter(|(w, r)| w.window_rect() != *r).collect();
            win::set_window_rects(&real, true);
        }
    }

    /// Live resize: a window larger than the frame it was sent refuses that size when it did
    /// take the new position (it handled the request), or kept the same size since the previous
    /// commit (a slow application would have changed meanwhile). Its minimum is learnt now, so
    /// the layout stops squeezing it instead of letting it spill over the next monitor until the
    /// button is released.
    pub(super) fn learn_live_refusals(&mut self) {
        const SLACK: i32 = 2;
        let sent: Vec<(Win, Rect)> = self.live.sent.iter().map(|(w, r)| (*w, *r)).collect();
        for (w, t) in sent {
            if !w.exists() || unsafe { IsHungAppWindow(w.hwnd()) }.as_bool() {
                continue;
            }
            let f = w.frame_rect();
            let prev = self.live.seen.insert(w, f);
            if f.w <= t.w + SLACK && f.h <= t.h + SLACK {
                continue;
            }
            let handled = (f.x, f.y) == (t.x, t.y) && prev.is_some_and(|p| (p.x, p.y) != (f.x, f.y));
            let stuck = prev.is_some_and(|p| (p.w, p.h) == (f.w, f.h));
            if handled || stuck {
                let mw = if f.w > t.w + SLACK { f.w } else { 0 };
                let mh = if f.h > t.h + SLACK { f.h } else { 0 };
                if self.wm.note_min_size(w.id(), mw, mh) {
                    debug!(
                        "min size {:?} '{}': {mw}x{mh} (refused {}x{} while resizing)",
                        w,
                        w.title(),
                        t.w,
                        t.h
                    );
                }
            }
        }
    }

    /// End of a move/resize through the window's own title bar / border.
    pub(super) fn on_drag_end(&mut self, w: Win, (x, y): (i32, i32)) {
        self.drop_preview.hide();
        self.anim.manual_end();
        let id = w.id();
        let d = match self.drag {
            Some(d) if d.win == w && !d.by_bind => d,
            _ => return,
        };
        self.drag = None;
        self.anim.live = None;
        self.anim.live_from = None;
        if w.is_maximized() {
            unsafe {
                let _ = ShowWindow(w.hwnd(), SW_RESTORE);
            }
        }
        let end = w.frame_rect();
        debug!(
            "drag end {:?} mode={:?} start={:?} end={end:?} cursor=({x},{y})",
            w, d.mode, d.start
        );
        let mut fx = if self.is_floating(w) {
            self.wm.drop_floating(id, end)
        } else {
            match d.mode {
                DragMode::Move => {
                    let cancelled = (end.x - d.start.x).abs() <= 2 && (end.y - d.start.y).abs() <= 2;
                    self.wm.end_move(id, x, y, cancelled)
                }
                DragMode::Resize => self.wm.resize_tiled(id, d.last, end),
                DragMode::Pending => Effects::default(),
            }
        };
        fx.relayout = true;
        self.handle(fx);
    }

    /// Topmost managed window under the cursor (ignores our own overlays).
    pub(super) fn window_at(&self, x: i32, y: i32) -> Option<Win> {
        win::enum_windows()
            .into_iter()
            .find(|w| self.wm.is_managed(w.id()) && w.is_drawable() && w.frame_rect().contains(x, y))
    }

    /// Win + left/right button pressed (bindm movewindow / resizewindow).
    pub(super) fn on_mouse_down(&mut self, act: MouseAction, x: i32, y: i32) {
        if self.drag.is_some() {
            return;
        }
        let Some(w) = self.window_at(x, y) else { return };
        let id = w.id();
        let f = w.frame_rect();
        win::focus_window(w);
        let mut fx = self.wm.on_focus(id);
        let (cx, cy) = f.center();
        let mut d = Drag {
            win: w,
            start: f,
            last: f,
            mode: DragMode::Move,
            by_bind: true,
            grab: (x, y),
            edges: (if x < cx { -1 } else { 1 }, if y < cy { -1 } else { 1 }),
        };
        match act {
            MouseAction::Move => {
                if !self.is_floating(w) {
                    // Shrink to drag_size (never larger than the window), keeping the cursor at the
                    // same relative spot, so it is easy to aim where to drop it.
                    let wk = self.mons.get(self.wm.monitor_at(f)).map(|m| m.work).unwrap_or(f);
                    let dw = self.cfg.drag_size.0.resolve(wk.w).clamp(MIN_W, f.w.max(MIN_W));
                    let dh = self.cfg.drag_size.1.resolve(wk.h).clamp(MIN_H, f.h.max(MIN_H));
                    let (rx, ry) = (
                        (x - f.x) as f64 / f.w.max(1) as f64,
                        (y - f.y) as f64 / f.h.max(1) as f64,
                    );
                    let small = Rect::new(x - (rx * dw as f64) as i32, y - (ry * dh as f64) as i32, dw, dh);
                    d.start = small;
                    d.last = small;
                    let (from, to) = (w.window_rect(), w.window_rect_for(small));
                    self.anim.spec = self.cfg.move_anim;
                    self.anim.live = Some(w);
                    self.anim.live_from = Some((from, Instant::now()));
                    let shrink = vec![Move::new(w, from, to)];
                    if let Err(e) = self
                        .anim
                        .start(shrink, &HashSet::new(), || win::set_window_rects(&[(w, to)], true))
                    {
                        warn!("animation failed: {e:#}");
                    }
                    self.drag = Some(d);
                    fx.merge(self.wm.begin_move(id));
                } else {
                    self.drag = Some(d);
                }
            }
            MouseAction::Resize => {
                d.mode = DragMode::Resize;
                self.drag = Some(d);
            }
        }
        debug!("bindm {act:?} on {:?} at ({x},{y})", w);
        self.handle(fx);
    }

    pub(super) fn on_mouse_move(&mut self, (x, y): (i32, i32)) {
        let Some(mut d) = self.drag.filter(|d| d.by_bind) else {
            return;
        };
        let (w, id) = (d.win, d.win.id());
        let (dx, dy) = (x - d.grab.0, y - d.grab.1);
        let floating = self.is_floating(w);
        match d.mode {
            DragMode::Move => {
                let nf = d.start.translate(dx, dy);
                let wr = w.window_rect_for(nf);
                win::move_windows(&[(w, wr.x, wr.y)]);
                if floating {
                    self.wm.set_float_rect(id, nf);
                }
                d.last = nf;
                if !floating {
                    self.drag = Some(d);
                    self.update_drop_preview((x, y));
                    return;
                }
            }
            DragMode::Resize => {
                let s = d.start;
                let (mut l, mut t, mut r, mut b) = (s.x, s.y, s.right(), s.bottom());
                if d.edges.0 < 0 {
                    l = (l + dx).min(r - MIN_W);
                } else {
                    r = (r + dx).max(l + MIN_W);
                }
                if d.edges.1 < 0 {
                    t = (t + dy).min(b - MIN_H);
                } else {
                    b = (b + dy).max(t + MIN_H);
                }
                let nf = Rect::from_ltrb(l, t, r, b);
                if nf == d.last {
                    return;
                }
                if floating {
                    win::set_window_rects(&[(w, w.window_rect_for(nf))], true);
                    self.wm.set_float_rect(id, nf);
                    d.last = nf;
                } else {
                    // Tiled: move the dividers and relayout live (the window itself included).
                    self.wm.resize_tiled(id, d.last, nf);
                    d.last = nf;
                    self.drag = Some(d);
                    self.live_layout();
                    return;
                }
            }
            DragMode::Pending => {}
        }
        self.drag = Some(d);
    }

    /// The window being dragged went away (destroyed, hidden): end the drag and its overlay,
    /// which would otherwise stay over the monitor.
    pub(super) fn cancel_drag(&mut self, w: Win) {
        if self.drag.is_some_and(|d| d.win == w) {
            self.drag = None;
            self.drop_preview.hide();
            self.anim.manual_end();
            self.anim.live = None;
            self.anim.live_from = None;
        }
    }

    pub(super) fn on_mouse_up(&mut self, (x, y): (i32, i32)) {
        let Some(d) = self.drag.filter(|d| d.by_bind) else {
            return;
        };
        self.drag = None;
        self.drop_preview.hide();
        self.anim.manual_end();
        self.anim.live = None;
        self.anim.live_from = None;
        let (w, id) = (d.win, d.win.id());
        let mut fx = if self.is_floating(w) {
            self.wm.drop_floating(id, w.frame_rect())
        } else if d.mode == DragMode::Move {
            let cancelled = (x - d.grab.0).abs() <= 3 && (y - d.grab.1).abs() <= 3;
            self.wm.end_move(id, x, y, cancelled)
        } else {
            Effects::default()
        };
        debug!("bindm end {:?} mode={:?} at ({x},{y})", w, d.mode);
        fx.relayout = true;
        self.handle(fx);
    }

    /// `bindc` click at (x, y): the window under the cursor gets the focus, then the dispatcher
    /// runs. One acting on a window does nothing when there is none under the cursor.
    pub(super) fn on_click(&mut self, a: Action, x: i32, y: i32) {
        // (Classic Windows mode: the hook leaves the mouse to Windows, no click comes here.)
        let target = self.hover_target(x, y);
        debug!("bindc {a:?} at ({x},{y}) on {target:?}");
        match target {
            Some(w) if self.wm.focused != Some(w.id()) => {
                win::focus_window(w);
                let fx = self.wm.on_focus(w.id());
                self.handle(fx);
            }
            Some(_) => {}
            None if a.acts_on_window() => return,
            None => {}
        }
        self.dispatch(a, Some((x, y)));
    }

    /// Topmost window under the cursor if it is a managed window on a shown workspace.
    /// Uses only z-order and rects (no messages sent, so a hung app cannot block us).
    pub(super) fn hover_target(&self, x: i32, y: i32) -> Option<Win> {
        for w in win::enum_windows() {
            if self.overlays.contains(&w) || !w.is_visible() || w.is_minimized() || w.is_cloaked() {
                continue;
            }
            // Click-through windows (our banner, other apps' overlays) are not "under" the cursor.
            if w.ex_style().contains(WS_EX_TRANSPARENT) {
                continue;
            }
            let managed = self.wm.windows.get(&w.id());
            let r = if managed.is_some() {
                w.frame_rect()
            } else {
                w.window_rect()
            };
            if !r.contains(x, y) {
                continue;
            }
            // An unmanaged window on top (menu, taskbar, desktop, dialog) blocks.
            return managed.filter(|s| self.wm.is_ws_visible(s.ws)).map(|_| w);
        }
        None
    }

    /// Never steal the focus from menus, dialogs, the Start menu or a window being moved.
    pub(super) fn may_steal_focus(&self) -> bool {
        let Some(fg) = win::foreground() else { return true };
        if self.wm.is_managed(fg.id()) || matches!(fg.class().as_str(), "Progman" | "WorkerW") {
            return Self::not_in_menu(fg);
        }
        if fg.owner().is_some() || win::is_shell_class(&fg.class()) && fg.class() != "Shell_TrayWnd" {
            return false;
        }
        Self::not_in_menu(fg)
    }

    pub(super) fn not_in_menu(fg: Win) -> bool {
        let mut gi = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let tid = unsafe { GetWindowThreadProcessId(fg.hwnd(), None) };
        if unsafe { GetGUIThreadInfo(tid, &mut gi) }.is_err() {
            return true;
        }
        let busy = GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE;
        (gi.flags & busy).0 == 0
    }

    /// Tell the input hook whether the cursor is over a managed window's close button.
    pub(super) fn track_close_button(&self, x: i32, y: i32) {
        if !self.cfg.animate_system_close {
            return;
        }
        let hot = self.hover_target(x, y).filter(|w| {
            // Caption buttons live in the top-right corner: only ask the window there.
            let f = w.frame_rect();
            y < f.y + 80 && x > f.right() - 320 && win::is_close_button(*w, x, y)
        });
        if let Some(w) = hot {
            debug!("close button of {:?} under the cursor", w);
        }
        input::set_close_hot(hot.map(|w| (w.0, x, y)));
    }

    pub(super) fn on_hover(&mut self, (x, y): (i32, i32)) {
        self.track_close_button(x, y);
        if !self.cfg.follow_mouse || self.drag.is_some() {
            return;
        }
        let Some(t) = self.hover_target(x, y) else {
            self.hover.pending = None;
            // Over an empty area: that monitor becomes the focused one anyway (Hyprland), so a
            // window opened now (launcher, Win+E...) lands where the mouse is.
            if let Some(m) = self.wm.monitors.iter().position(|m| m.full.contains(x, y)) {
                if m != self.wm.focused_monitor {
                    debug!("follow_mouse: focused monitor -> {m}");
                    self.wm.focused_monitor = m;
                }
            }
            return;
        };
        if self.wm.focused == Some(t.id()) && win::foreground() == Some(t) {
            self.hover.pending = None;
            return;
        }
        if self.cfg.follow_mouse_delay_ms == 0 {
            self.focus_hovered(t);
        } else if self.hover.pending.map(|p| p.0) != Some(t) {
            self.hover.pending = Some((t, Instant::now()));
            unsafe {
                if self.hover.timer != 0 {
                    let _ = KillTimer(None, self.hover.timer);
                }
                self.hover.timer = SetTimer(None, 0, self.cfg.follow_mouse_delay_ms, None);
            }
        }
    }

    pub(super) fn check_hover_pending(&mut self) {
        let Some((t, since)) = self.hover.pending else { return };
        if since.elapsed() < Duration::from_millis(self.cfg.follow_mouse_delay_ms as u64) {
            return;
        }
        self.hover.pending = None;
        unsafe {
            if self.hover.timer != 0 {
                let _ = KillTimer(None, self.hover.timer);
                self.hover.timer = 0;
            }
        }
        // Still under the cursor?
        let (x, y) = win::cursor_pos();
        if self.hover_target(x, y) == Some(t) || self.only_test {
            self.focus_hovered(t);
        }
    }

    /// Hyprland's cursor warp (`cursor:no_warps = false`): focus moved by the keyboard to a window
    /// the cursor is not over → put the cursor at its centre, so focus-follows-mouse does not
    /// hand the focus straight back to the window under the cursor.
    pub(super) fn warp_cursor_to(&self, id: u64) {
        if self.cfg.no_warps || self.only_test {
            return;
        }
        // Where the layout puts it (it may still be sliding in).
        let r = self.wm.last_rect(id).unwrap_or_else(|| Win::from_id(id).frame_rect());
        if r.is_empty() {
            return;
        }
        let (x, y) = win::cursor_pos();
        if r.contains(x, y) {
            return;
        }
        let (cx, cy) = r.center();
        debug!("cursor warp to {:?} ({cx}, {cy})", Win::from_id(id));
        unsafe {
            let _ = SetCursorPos(cx, cy);
        }
    }

    pub(super) fn focus_hovered(&mut self, t: Win) {
        if self.drag.is_some() || !self.may_steal_focus() {
            return;
        }
        debug!("follow_mouse: focus {:?} '{}'", t, t.title());
        let fx = self.wm.on_focus(t.id());
        win::focus_window(t);
        self.handle(fx);
    }
}
