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
    /// The mouse moved during an animation: looked at again once it is over.
    pub(super) after_anim: bool,
    /// Last window that did not answer the close-button hit test, and when.
    pub(super) slow: Option<(Win, Instant)>,
}

/// How long after grabbing a workspace the real sizes of its windows are checked.
const WS_DRAG_CHECK: Duration = Duration::from_millis(120);

/// The shown workspace of a monitor dragged with the mouse (bindm moveworkspace).
pub(super) struct WsDrag {
    pub(super) from: usize,
    /// Cursor at the start.
    pub(super) grab: (i32, i32),
    /// Its windows (pinned ones stay on the monitor) and their window rects once shrunk.
    pub(super) wins: Vec<(Win, Rect)>,
    /// Their frames when grabbed (to shrink them again, see `ws_drag_rects`).
    pub(super) frames: Vec<(Win, Rect)>,
    /// When grabbed, and whether the windows' real sizes were checked since: some refuse to be
    /// that small without saying so beforehand (Firefox).
    pub(super) since: Instant,
    pub(super) checked: bool,
}

/// What Windows is doing to a window that had frame `start` and now has `cur`. A move shifts two
/// opposite edges; a resize leaves one of them in place, whichever border is held. (Its position
/// alone does not tell: a resize by the left or top border changes it too.)
fn native_mode(start: Rect, cur: Rect) -> DragMode {
    let far = |a: i32, b: i32| (a - b).abs() > 2;
    let (left, right) = (far(cur.x, start.x), far(cur.right(), start.right()));
    let (top, bottom) = (far(cur.y, start.y), far(cur.bottom(), start.bottom()));
    if (left && right) || (top && bottom) {
        DragMode::Move
    } else if left || right || top || bottom {
        DragMode::Resize
    } else {
        DragMode::Pending
    }
}

/// `cur`, the frame now of the window of `d`, if Windows is resizing it by one of its borders.
/// (Resized by a bind, its floating frame is kept up to date.)
pub(super) fn native_resize(d: &Drag, cur: Rect) -> Option<Rect> {
    let resized = !d.by_bind && d.mode != DragMode::Move && native_mode(d.start, cur) == DragMode::Resize;
    resized.then_some(cur)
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

    /// Live resize: the overlay shows the new layout immediately (no waiting for the apps); the
    /// real windows follow asynchronously, at most every 60 ms, and get their final rect on release.
    pub(super) fn live_layout(&mut self) {
        let drag_win = self.drag.map(|d| d.win);
        // (Held for a window about to show, the overlay is not the one of this resize.)
        if self.open_hold.take().is_some() {
            self.anim.finish_now();
        }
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
        // At most its own maximum (mstsc: its session size), as `plan_visible` does on release.
        let targets: Vec<(Win, Rect)> = targets
            .into_iter()
            .map(|(w, f)| (w, self.within_max(w, w.window_rect_for(f))))
            .collect();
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
            .filter(|(w, _)| !self.anim.live.contains(w))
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

    /// The window dragged by its own title bar or border moved or changed size: Windows moves it
    /// at its size, the layout follows as with the mouse binds.
    pub(super) fn on_drag_motion(&mut self, w: Win) {
        let Some(mut d) = self.drag else { return };
        let (id, cur) = (w.id(), w.frame_rect());
        if self.is_floating(w) {
            // Windows does it all; above the dock and the bar too.
            if d.mode == DragMode::Pending {
                if native_mode(d.start, cur) == DragMode::Move {
                    d.mode = DragMode::Move;
                    self.drag = Some(d);
                    self.carry_floating(w);
                    self.hold_on_top();
                } else {
                    self.follow_float_resize();
                }
            }
            return;
        }
        if d.mode == DragMode::Pending {
            d.mode = native_mode(d.start, cur);
            self.drag = Some(d);
            if d.mode == DragMode::Move {
                self.lift_native(w);
            }
        }
        match d.mode {
            DragMode::Pending => {}
            DragMode::Move => self.update_drop_preview(win::cursor_pos()),
            DragMode::Resize if cur == d.last => {}
            DragMode::Resize => {
                // From its slot, not its last frame: past a limit the two differ.
                let slot = self.wm.last_rect(id).unwrap_or(d.last);
                self.wm.resize_tiled(id, slot, cur);
                d.last = cur;
                let side = |near: i32, far: i32| match () {
                    () if near.abs() > 2 => -1,
                    () if far.abs() > 2 => 1,
                    () => 0,
                };
                if d.edges.0 == 0 {
                    d.edges.0 = side(cur.x - d.start.x, cur.right() - d.start.right());
                }
                if d.edges.1 == 0 {
                    d.edges.1 = side(cur.y - d.start.y, cur.bottom() - d.start.bottom());
                }
                self.drag = Some(d);
                // (Drawn where Windows puts it, not at its slot.)
                self.anim.live = vec![w];
                self.live_layout();
                self.clip_resize(&d);
            }
        }
    }

    /// Windows starts moving tiled window `w`: out of the layout until it is dropped.
    pub(super) fn lift_native(&mut self, w: Win) {
        debug!("native move of {:?} '{}'", w, w.title());
        if let Some(d) = self.drag.as_mut() {
            d.mode = DragMode::Move;
        }
        self.anim.live = vec![w];
        self.anim.carried = true;
        let fx = self.wm.begin_move(w.id());
        self.handle(fx);
        self.hold_on_top();
    }

    /// The border Windows moves goes no further than the minimum sizes of the other windows
    /// allow: the cursor is held there, as Windows would size the window anyway.
    fn clip_resize(&self, d: &Drag) {
        const FAR: i32 = 100_000;
        let id = d.win.id();
        // `w` with the edges being moved pushed that far out (in, below 0).
        let pushed = |by: i32| {
            let side = |edge: i32, this: i32| if edge == this { by } else { 0 };
            let by = wixen_core::geom::Insets {
                l: side(d.edges.0, -1),
                t: side(d.edges.1, -1),
                r: side(d.edges.0, 1),
                b: side(d.edges.1, 1),
            };
            self.wm.resize_preview(id, self.wm.last_rect(id)?.outset(by))
        };
        let (Some(small), Some(large)) = (pushed(-FAR), pushed(FAR)) else {
            return;
        };
        // Where the cursor may go for an edge between `a` and `b`, grabbed `off` from it (read a
        // little late: a border is not thicker than this).
        let range = |a: i32, b: i32, off: i32| {
            let off = off.clamp(-8, 8);
            (a.min(b) + off, a.max(b) + off + 1)
        };
        let s = d.start;
        let (l, r) = match d.edges.0 {
            -1 => range(large.x, small.x, d.grab.0 - s.x),
            1 => range(small.right(), large.right(), d.grab.0 - s.right()),
            _ => (-FAR, FAR),
        };
        let (t, b) = match d.edges.1 {
            -1 => range(large.y, small.y, d.grab.1 - s.y),
            1 => range(small.bottom(), large.bottom(), d.grab.1 - s.bottom()),
            _ => (-FAR, FAR),
        };
        win::clip_cursor(Some(Rect::from_ltrb(l, t, r, b)));
    }

    /// End of a move/resize through the window's own title bar / border: a floating window keeps
    /// where it was left, a tiled one lands where it was dropped.
    pub(super) fn on_drag_end(&mut self, w: Win) {
        if self.drag.is_some_and(|d| d.win == w && !d.by_bind) {
            // (Its last motion, the only one without "show window contents while dragging".)
            self.on_drag_motion(w);
        }
        let native = self.drag.filter(|d| d.win == w && !d.by_bind);
        if native.is_some() {
            // Its image goes on from where Windows left it, not from before the resize.
            self.anim.manual_set(&[(w, w.window_rect())]);
            self.end_drag();
        }
        if w.is_maximized() {
            win::restore_window(w);
        }
        let end = w.frame_rect();
        let mut fx = match native {
            Some(d) if self.is_floating(w) => {
                // Enlarged by `focus`: moved, it gets its size back; resized, it keeps the new
                // one. (Only clicked, or Esc: still enlarged.)
                let frame = match native_mode(d.last, end) {
                    DragMode::Move => self.wm.unzoom_held(w.id(), end, win::cursor_pos()).unwrap_or(end),
                    DragMode::Resize => {
                        self.wm.set_float_rect(w.id(), end);
                        end
                    }
                    DragMode::Pending => end,
                };
                self.wm.drop_floating(w.id(), frame)
            }
            Some(d) if d.mode == DragMode::Move => {
                // (Esc: Windows put it back where it was; `last` is still its slot.)
                let cancelled = (end.x - d.last.x).abs() <= 2 && (end.y - d.last.y).abs() <= 2;
                debug!("native move of {:?} ends: cancelled={cancelled}", w);
                if !cancelled && crate::sys::input::any_button_down() {
                    // Ended by the application, the button still held: a tab back among those of
                    // another window, its own about to close. Not dropped in the layout meanwhile;
                    // taken in again on release if it is still there.
                    let fx = self.remove_managed(w.id());
                    self.consider_later(w);
                    fx
                } else {
                    self.drop_lifted(w, win::cursor_pos(), end, cancelled)
                }
            }
            _ => Effects::default(),
        };
        fx.relayout = true;
        self.handle(fx);
        self.drop_owned();
    }

    /// Tiled window `w`, lifted by a move and left at `frame`, goes back in the layout at (x, y).
    fn drop_lifted(&mut self, w: Win, (x, y): (i32, i32), frame: Rect, cancelled: bool) -> Effects {
        let mut fx = self.wm.end_move(w.id(), x, y, cancelled);
        // (On a workspace in `floating` mode, it stays where it was left.)
        self.wm.set_float_rect(w.id(), frame);
        // Lifted, it left its fullscreen; one fullscreen by itself still is, where it lands.
        if self.app_fullscreen.contains(&w) {
            fx.merge(self.wm.set_fullscreen(w.id(), true));
        }
        fx
    }

    /// Win + left/right button pressed (bindm movewindow / resizewindow / moveworkspace).
    pub(super) fn on_mouse_down(&mut self, act: MouseAction, x: i32, y: i32) {
        self.release_opening();
        if self.drag.is_some() || self.ws_drag.is_some() {
            return;
        }
        if act == MouseAction::MoveWorkspace {
            // Window or empty desktop alike: it is the monitor's shown workspace that is taken.
            let from = self.wm.monitor_at(Rect::new(x, y, 1, 1));
            let ws = self.wm.monitors[from].active_ws;
            let taken = |w: &Win| {
                self.wm
                    .windows
                    .get(&w.id())
                    .is_some_and(|s| s.ws == ws && !s.pinned && !s.minimized)
            };
            // Bottom to top: raised in that order, they pass over the other monitors' windows
            // (floating ones included) and keep their own stacking.
            let grabbed: Vec<Win> = win::enum_windows().into_iter().rev().filter(taken).collect();
            for w in &grabbed {
                self.hold(*w);
                // (Moved on purpose: not a new window taking itself elsewhere, `on_settling_moved`.)
                self.candidates.settling.remove(w);
            }
            let frames: Vec<(Win, Rect)> = grabbed.iter().map(|w| (*w, w.frame_rect())).collect();
            self.lift_owned(&grabbed);
            let wins = self.ws_drag_rects(from, (x, y), &frames);
            let moves: Vec<Move> = wins.iter().map(|(w, r)| Move::new(*w, w.window_rect(), *r)).collect();
            self.anim.spec = self.cfg.move_anim;
            self.anim.live = grabbed;
            self.anim.carried = true;
            self.anim.live_from = Some((moves.iter().map(|m| (m.win, m.from)).collect(), Instant::now()));
            self.anim.live_asked = wins.iter().copied().collect();
            let small = wins.clone();
            if let Err(e) = self
                .anim
                .start(moves, &HashSet::new(), || win::set_window_rects(&small, true))
            {
                warn!("animation failed: {e:#}");
            }
            // A fullscreen window keeps its monitor (a browser): its image follows the cursor.
            if self.anim.live.iter().any(|w| w.has_fullscreen_style()) {
                self.anim.keep();
                crate::ui::bar::set_held(true);
            }
            self.ws_drag = Some(mouse::WsDrag {
                from,
                grab: (x, y),
                wins,
                frames,
                since: Instant::now(),
                checked: false,
            });
            // (An overlay already shown stays where it was: back above the windows just held.)
            self.hold_on_top();
            crate::ui::grab::show(IDC_SIZEALL);
            return;
        }
        let Some(w) = self.hover_target(x, y) else { return };
        if act == MouseAction::Resize && self.is_fixed_size(w) {
            debug!("bindm resize on {:?}: no sizing border, ignored", w);
            return;
        }
        let id = w.id();
        let f = w.frame_rect();
        let fullscreen = self.is_fullscreen(w);
        if fullscreen {
            self.lift_owned(&[w]);
            crate::ui::bar::set_held(true);
        }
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
                    // (Never below its own minimum size: it would stay larger, off the cursor.)
                    let (mw, mh) = self.wm.min_size(id).unwrap_or((0, 0));
                    let dw = self.cfg.drag_size.0.resolve(wk.w).max(mw).clamp(MIN_W, f.w.max(MIN_W));
                    let dh = self.cfg.drag_size.1.resolve(wk.h).max(mh).clamp(MIN_H, f.h.max(MIN_H));
                    let small = f.resized_at((dw, dh), (x, y));
                    d.start = small;
                    d.last = small;
                    self.shrink_held(w, small);
                    // A fullscreen window keeps its monitor (a browser): its image follows the cursor.
                    if fullscreen {
                        self.anim.keep();
                    }
                    self.drag = Some(d);
                    fx.merge(self.wm.begin_move(id));
                } else {
                    self.drag = Some(d);
                    self.carry_floating(w);
                }
            }
            MouseAction::Resize => {
                d.mode = DragMode::Resize;
                self.live.sent.remove(&w);
                self.drag = Some(d);
            }
            MouseAction::MoveWorkspace => unreachable!("handled above"),
        }
        debug!(
            "bindm {act:?} on {:?} at ({x},{y}): frame {f:?}, dragged as {:?}",
            w, d.start
        );
        self.handle(fx);
        self.hold_on_top();
        crate::ui::grab::show(match d.mode {
            DragMode::Move => IDC_SIZEALL,
            // The corner held: top-left / bottom-right, or the other diagonal.
            _ if d.edges.0 == d.edges.1 => IDC_SIZENWSE,
            _ => IDC_SIZENESW,
        });
    }

    /// Floating window `w` starts being moved with the mouse: it comes along to a workspace shown
    /// meanwhile, drawn under the cursor during the slide.
    fn carry_floating(&mut self, w: Win) {
        self.wm.held = Some(w.id());
        self.anim.live = vec![w];
        self.anim.carried = true;
    }

    /// `w`, held by the mouse to be moved, shrinks from where it is to `small`.
    fn shrink_held(&mut self, w: Win, small: Rect) {
        let (from, to) = (w.window_rect(), w.window_rect_for(small));
        self.anim.spec = self.cfg.move_anim;
        self.anim.live = vec![w];
        self.anim.carried = true;
        self.anim.live_from = Some((HashMap::from([(w, from)]), Instant::now()));
        self.anim.live_asked = HashMap::from([(w, to)]);
        let shrink = vec![Move::new(w, from, to)];
        // Now, still at its place: later, it would show for a frame over its image.
        self.hold(w);
        if let Err(e) = self
            .anim
            .start(shrink, &HashSet::new(), || win::set_window_rects(&[(w, to)], true))
        {
            warn!("animation failed: {e:#}");
        }
    }

    /// The unmanaged windows `owners` own (mstsc's connection bar), parked while their workspace
    /// is dragged: shrunk around the cursor, their owners would leave them out of place.
    pub(super) fn lift_owned(&mut self, owners: &[Win]) {
        let mut owned = Vec::new();
        for o in win::enum_windows() {
            let Some(owner) = o.owner().filter(|w| owners.contains(w)) else {
                continue;
            };
            let r = o.window_rect();
            if o.is_visible() && !r.is_empty() && !self.wm.is_managed(o.id()) {
                // (Its frame as laid out, as at the drop: two different measures would drift.)
                let f = self.wm.last_rect(owner.id()).unwrap_or_else(|| owner.frame_rect());
                recovery::park(o, r);
                debug!("{:?} at {r:?}, owned by {:?} at {f:?}: lifted", o, owner);
                owned.push((o, owner, (r.x - f.x, r.y - f.y), r));
            }
        }
        let parks: Vec<(Win, i32, i32)> = owned.iter().map(|(o, .., r)| (*o, self.park_x, r.y)).collect();
        win::move_windows_unvetoed(&parks);
        self.lifted.extend(owned);
    }

    /// Windows lifted by `lift_owned`, by their owner again at its new place (or parked with it).
    pub(super) fn drop_owned(&mut self) {
        let mut back = Vec::new();
        for (o, owner, (dx, dy), r) in std::mem::take(&mut self.lifted)
            .into_iter()
            .filter(|(o, ..)| o.exists())
        {
            match self.wm.last_rect(owner.id()) {
                Some(f) => {
                    recovery::unpark(o);
                    debug!("{:?} dropped by {:?} at {f:?}, offset ({dx},{dy})", o, owner);
                    back.push((o, f.x + dx, f.y + dy));
                }
                // Its owner on a hidden workspace: it comes back with it.
                None if self.wm.is_managed(owner.id()) => {
                    self.parked_owned.insert(o, (owner, r));
                }
                // Its owner no longer managed: back where it was.
                None => {
                    recovery::unpark(o);
                    back.push((o, r.x, r.y));
                }
            }
        }
        win::move_windows_unvetoed(&back);
    }

    /// Window rects of a workspace grabbed at `grab` on monitor `from` (`frames`: its windows'
    /// frames then), shrunk around the cursor to drag_size (as a window being moved) so that it
    /// is easy to aim where to drop it. Never smaller than one of its windows accepts (its
    /// minimum size: Claude, Teams, Firefox...): that one would stay larger than its slot and
    /// overlap the others. The whole workspace shrinks less then, keeping drag_size's proportions.
    fn ws_drag_rects(&self, from: usize, (x, y): (i32, i32), frames: &[(Win, Rect)]) -> Vec<(Win, Rect)> {
        let wk = self.wm.monitors[from].work;
        let scale =
            |d: wixen_core::config::Dim, total: i32| (d.resolve(total) as f64 / total.max(1) as f64).clamp(0.05, 1.0);
        let (sx, sy) = (scale(self.cfg.drag_size.0, wk.w), scale(self.cfg.drag_size.1, wk.h));
        let k = frames
            .iter()
            .filter_map(|(w, f)| Some((*f, self.wm.min_size(w.id())?)))
            .map(|(f, (mw, mh))| (mw as f64 / (f.w.max(1) as f64 * sx)).max(mh as f64 / (f.h.max(1) as f64 * sy)))
            .fold(1.0, f64::max);
        let (sx, sy) = ((sx * k).min(1.0), (sy * k).min(1.0));
        frames
            .iter()
            .map(|(w, f)| {
                let x0 = x + ((f.x - x) as f64 * sx) as i32;
                let y0 = y + ((f.y - y) as f64 * sy) as i32;
                let small = Rect::new(x0, y0, (f.w as f64 * sx) as i32, (f.h as f64 * sy) as i32);
                (*w, w.window_rect_for(small))
            })
            .collect()
    }

    /// Windows that kept a larger frame than the window rect asked (`asked`): their minimum size
    /// is noted (the layout and the next drags respect it). Returns whether there were any.
    fn learn_drag_refusals(&mut self, asked: &[(Win, Rect)]) -> bool {
        let mut refused = false;
        for (w, r) in asked {
            let (real, want) = (w.frame_rect(), r.inset(w.invisible_borders()));
            let mw = if real.w > want.w + 2 { real.w } else { 0 };
            let mh = if real.h > want.h + 2 { real.h } else { 0 };
            if mw > 0 || mh > 0 {
                debug!(
                    "drag: {:?} '{}' stays {}x{} (asked {}x{}): its minimum size",
                    w,
                    w.title(),
                    real.w,
                    real.h,
                    want.w,
                    want.h
                );
                self.wm.note_min_size(w.id(), mw, mh);
                refused = true;
            }
        }
        refused
    }

    /// The window just lifted goes on top now and again a moment later (`apply` does it only
    /// when other windows move: not for the only window of its workspace).
    fn hold_on_top(&mut self) {
        self.raise_held();
        self.schedule_raise();
    }

    pub(super) fn on_mouse_move(&mut self, (x, y): (i32, i32)) {
        if self.ws_drag.is_some() || self.drag.is_some_and(|d| d.by_bind) {
            crate::ui::grab::raise();
        }
        if let Some(mut d) = self.ws_drag.take() {
            if !d.checked && d.since.elapsed() >= WS_DRAG_CHECK {
                d.checked = true;
                if self.learn_drag_refusals(&d.wins) {
                    d.wins = self.ws_drag_rects(d.from, d.grab, &d.frames);
                    win::set_window_rects(&d.wins, true);
                }
            }
            let (dx, dy) = (x - d.grab.0, y - d.grab.1);
            let moved: Vec<(Win, i32, i32)> = d.wins.iter().map(|(w, r)| (*w, r.x + dx, r.y + dy)).collect();
            win::move_windows(&moved);
            for (w, r) in &d.wins {
                self.anim.live_asked.insert(*w, r.translate(dx, dy));
            }
            self.ws_drag = Some(d);
            return;
        }
        let Some(mut d) = self.drag.filter(|d| d.by_bind) else {
            return;
        };
        let (w, id) = (d.win, d.win.id());
        let (dx, dy) = (x - d.grab.0, y - d.grab.1);
        let floating = self.is_floating(w);
        match d.mode {
            // (Windows' own drags only.)
            DragMode::Pending => {}
            DragMode::Move => {
                // Enlarged by `focus`: back to its size before as soon as it moves (more than a
                // click does).
                if self.wm.is_zoomed(id) {
                    if dx.abs() <= 3 && dy.abs() <= 3 {
                        return;
                    }
                    if let Some(small) = self.wm.unzoom_held(id, d.start, d.grab) {
                        d.start = small;
                        self.shrink_held(w, small);
                        self.hold_on_top();
                    }
                }
                let nf = d.start.translate(dx, dy);
                let wr = w.window_rect_for(nf);
                win::move_windows(&[(w, wr.x, wr.y)]);
                if let Some(a) = self.anim.live_asked.get_mut(&w) {
                    *a = wr;
                }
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
                let mut nf = Rect::from_ltrb(l, t, r, b);
                // Centered (`center` rule): the opposite edge moves too, the center stays.
                if floating && self.wm.windows.get(&id).is_some_and(|s| s.centered) {
                    let nw = (2 * nf.w - s.w).max(MIN_W);
                    let nh = (2 * nf.h - s.h).max(MIN_H);
                    let (cx, cy) = s.center();
                    nf = Rect::new(cx - nw / 2, cy - nh / 2, nw, nh);
                }
                if nf == d.last {
                    return;
                }
                if floating {
                    self.wm.set_float_rect(id, nf);
                    d.last = nf;
                    // A slow application (3D viewer) would queue up one resize per mouse move and
                    // lag far behind: send the next size once it took the previous one, or every 60 ms.
                    let caught_up = self.live.sent.get(&w).is_none_or(|s| w.frame_rect() == *s);
                    if caught_up || self.live.last_commit.elapsed() >= Duration::from_millis(60) {
                        win::set_window_rects(&[(w, w.window_rect_for(nf))], true);
                        self.live.sent.insert(w, nf);
                        self.live.last_commit = Instant::now();
                    }
                    self.follow_float_resize();
                } else {
                    // Tiled: move the dividers and relayout live (the window itself included).
                    self.wm.resize_tiled(id, d.last, nf);
                    d.last = nf;
                    self.drag = Some(d);
                    self.live_layout();
                    return;
                }
            }
        }
        self.drag = Some(d);
    }

    /// The window being dragged went away (destroyed, hidden): end the drag and its overlay,
    /// which would otherwise stay over the monitor.
    pub(super) fn cancel_drag(&mut self, w: Win) {
        if self.drag.is_some_and(|d| d.win == w) {
            self.end_drag();
            self.drop_owned();
        }
    }

    /// No drag any more: its drop preview and live animation end too.
    fn end_drag(&mut self) {
        // Moved by hand: where it was last asked to go says nothing any more (a `center` window
        // found away from its center would count as refusing it).
        if let Some(d) = self.drag.take() {
            self.float_asked.remove(&d.win);
            if d.mode == DragMode::Resize && !d.by_bind {
                win::clip_cursor(None);
            }
        }
        self.wm.held = None;
        crate::ui::grab::hide();
        crate::ui::bar::set_held(false);
        self.drop_held();
        self.drop_preview.hide();
        self.anim.manual_end();
        self.anim.let_go();
    }

    pub(super) fn on_mouse_up(&mut self, (x, y): (i32, i32)) {
        if let Some(d) = self.ws_drag.take() {
            for (w, _) in &d.wins {
                self.float_asked.remove(w);
            }
            crate::ui::grab::hide();
            self.anim.manual_end();
            crate::ui::bar::set_held(false);
            self.anim.let_go();
            self.drop_held();
            // Dropped on another monitor: the two shown workspaces swap. Either way the windows
            // glide from where the cursor left them to their slot (back home on the same monitor).
            let mut fx = self.wm.swap_shown_ws(d.from, self.wm.monitor_at(Rect::new(x, y, 1, 1)));
            fx.relayout = true;
            self.handle(fx);
            self.drop_owned();
            return;
        }
        let Some(d) = self.drag.filter(|d| d.by_bind) else {
            return;
        };
        self.end_drag();
        let (w, id) = (d.win, d.win.id());
        let mut fx = if self.is_floating(w) {
            // The last rect asked: the window may not have applied it yet (asynchronous move).
            self.wm.drop_floating(id, d.last)
        } else if d.mode == DragMode::Move {
            let cancelled = (x - d.grab.0).abs() <= 3 && (y - d.grab.1).abs() <= 3;
            self.drop_lifted(w, (x, y), d.last, cancelled)
        } else {
            Effects::default()
        };
        debug!(
            "bindm end {:?} mode={:?} at ({x},{y}): asked {:?}, frame {:?}",
            w,
            d.mode,
            d.last,
            w.frame_rect()
        );
        fx.relayout = true;
        self.handle(fx);
        self.drop_owned();
    }

    /// `bindc` click at (x, y): the window under the cursor gets the focus, then the dispatcher
    /// runs. One acting on a window does nothing when there is none under the cursor.
    pub(super) fn on_click(&mut self, a: Action, x: i32, y: i32) {
        // (Classic Windows mode: the hook leaves the mouse to Windows, no click comes here.)
        // cyclefloating turns the pile as it is, as from the keyboard: focusing the clicked card
        // first would put it on top only to send it under.
        let target = self
            .hover_target(x, y)
            .filter(|_| !matches!(a, Action::CycleFloating { .. }));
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
        let windows = win::enum_windows();
        // Shell flyouts (notification centre, Start, search) sit in a z-band above every window
        // EnumWindows lists, and are absent from it: the foreground one covering the cursor blocks.
        if let Some(fg) = win::foreground() {
            if !windows.contains(&fg) && fg.is_visible() && !fg.is_cloaked() && fg.window_rect().contains(x, y) {
                return None;
            }
        }
        for w in windows {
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

    /// The window in front is on monitor `m` and not managed (a game, an ignored application).
    fn unmanaged_front(&self, m: usize) -> bool {
        win::foreground().is_some_and(|f| {
            !self.wm.is_managed(f.id()) && !win::is_shell_class(&f.class()) && self.wm.monitor_at(f.window_rect()) == m
        })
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
    fn track_close_button(&mut self, target: Option<Win>, x: i32, y: i32) {
        // Asking can block up to 30 ms: never during an animation, nor for 1 s after a window
        // did not answer.
        let slow = self
            .hover
            .slow
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(1))
            .map(|s| s.0);
        let mut hot = None;
        if let Some(w) = target.filter(|w| !self.anim.active() && slow != Some(*w)) {
            // Caption buttons live in the top-right corner: only ask the window there.
            let f = w.frame_rect();
            if y < f.y + 80 && x > f.right() - 320 {
                let hit = match win::hit_test(w, x, y) {
                    // The button drawn there, if the window says another one or its title bar
                    // (mstsc: its buttons narrower than drawn).
                    h @ (win::HTCAPTION | win::HTCLOSE | win::HTMINBUTTON | win::HTMAXBUTTON) => {
                        win::drawn_caption_button(w, x, y).unwrap_or(h)
                    }
                    h => h,
                };
                match hit {
                    win::HIT_NO_ANSWER => self.hover.slow = Some((w, Instant::now())),
                    win::HTCLOSE => hot = Some((w, input::TitleButton::Close)),
                    win::HTMINBUTTON => hot = Some((w, input::TitleButton::Minimize)),
                    win::HTMAXBUTTON => hot = Some((w, input::TitleButton::Maximize)),
                    _ => {}
                }
            }
        }
        if let Some((w, button)) = hot {
            debug!("{button:?} button of {:?} under the cursor", w);
        }
        input::set_close_hot(hot.map(|(w, button)| (w.0, x, y, button)));
    }

    pub(super) fn on_hover(&mut self, (x, y): (i32, i32)) {
        crate::ui::corner::mouse(x, y);
        // One walk of the z-order for both.
        let target = self.hover_target(x, y);
        self.track_close_button(target, x, y);
        if !self.cfg.follow_mouse || self.drag.is_some() {
            return;
        }
        // Under the overlay the windows are not where they show (a window just floated, the
        // floating pile being turned): decide once the animation is over.
        if self.anim.active() {
            self.hover.after_anim = true;
            return;
        }
        let Some(t) = target else {
            self.hover.pending = None;
            // Over an empty area: that monitor becomes the focused one anyway, so a
            // window opened now (launcher, Win+E...) lands where the mouse is.
            if let Some(m) = self.wm.monitors.iter().position(|m| m.full.contains(x, y)) {
                if m != self.wm.focused_monitor {
                    debug!("follow_mouse: focused monitor -> {m}");
                    // Its last focused window, if it floats, gets the focus back (see below): on
                    // arrival only.
                    let back = self
                        .wm
                        .floating_back(m)
                        .filter(|_| !self.cfg.follow_mouse_floating && !self.unmanaged_front(m));
                    self.wm.focused_monitor = m;
                    if let Some(f) = back {
                        self.focus_hovered(Win::from_id(f));
                    }
                }
            }
            return;
        };
        // Back on a monitor whose last focused window floats: it gets the focus back, not the
        // window under the cursor (as on a workspace shown again).
        let back = self
            .win_monitor(t)
            .filter(|_| !self.cfg.follow_mouse_floating)
            .filter(|m| !self.is_floating(t) || !self.unmanaged_front(*m))
            .and_then(|m| self.wm.floating_back(m));
        if let Some(f) = back {
            self.hover.pending = None;
            self.focus_hovered(Win::from_id(f));
            return;
        }
        // Floating (and pinned) windows take the focus by a click or `cyclefloating` only, and a
        // focused one keeps it over the tiled windows of its monitor until one is clicked.
        let floating_kept = self
            .wm
            .focused
            .map(Win::from_id)
            .is_some_and(|f| self.is_floating(f) && self.win_monitor(f) == self.win_monitor(t));
        if !self.cfg.follow_mouse_floating && (self.is_floating(t) || floating_kept) {
            self.hover.pending = None;
            return;
        }
        if self.wm.focused == Some(t.id()) && win::foreground() == Some(t) {
            self.hover.pending = None;
            // Back from an empty area of another monitor: its monitor is the focused one again.
            let _ = self.wm.on_focus(t.id());
            return;
        }
        if self.cfg.follow_mouse_delay_ms == 0 {
            self.focus_hovered(t);
        } else if self.hover.pending.map(|p| p.0) != Some(t) {
            self.hover.pending = Some((t, Instant::now()));
            stop_timer(&mut self.hover.timer);
            self.hover.timer = unsafe { SetTimer(None, 0, self.cfg.follow_mouse_delay_ms, None) };
        }
    }

    pub(super) fn check_hover_pending(&mut self) {
        let Some((t, since)) = self.hover.pending else {
            stop_timer(&mut self.hover.timer);
            return;
        };
        // During an animation the windows under the overlay are not where they show (a window
        // just floated, not yet on top): decide once it is over.
        if since.elapsed() < Duration::from_millis(self.cfg.follow_mouse_delay_ms as u64) || self.anim.active() {
            return;
        }
        self.hover.pending = None;
        stop_timer(&mut self.hover.timer);
        // Still under the cursor?
        let (x, y) = win::cursor_pos();
        if self.hover_target(x, y) == Some(t) || self.only_test {
            self.focus_hovered(t);
        }
    }

    /// Cursor warp (`wixen:warp_cursor`): focus moved by the keyboard to a window
    /// the cursor is not over → put the cursor at its centre, so focus-follows-mouse does not
    /// hand the focus straight back to the window under the cursor.
    pub(super) fn warp_cursor_to(&self, id: u64) {
        let (x, y) = win::cursor_pos();
        if self.warp_rect(id).contains(x, y) {
            return;
        }
        self.warp_cursor_center(id);
    }

    /// Where the layout puts `id` (it may still be sliding in).
    fn warp_rect(&self, id: u64) -> Rect {
        self.wm.last_rect(id).unwrap_or_else(|| Win::from_id(id).frame_rect())
    }

    /// The cursor goes to the middle of `id` (with `wixen:warp_cursor`).
    pub(super) fn warp_cursor_center(&self, id: u64) {
        if !self.cfg.warp_cursor || self.only_test {
            return;
        }
        let r = self.warp_rect(id);
        if r.is_empty() {
            return;
        }
        let (cx, cy) = r.center();
        debug!("cursor warp to {:?} ({cx}, {cy})", Win::from_id(id));
        let from = win::cursor_pos();
        unsafe {
            if SetCursorPos(cx, cy).is_ok() {
                crate::ui::pointer_blur::warped(from, (cx, cy));
            }
        }
    }

    pub(super) fn focus_hovered(&mut self, t: Win) {
        // (Never a window disabled by its open modal dialog: it would go above that dialog.)
        if self.drag.is_some() || !self.may_steal_focus() || !t.is_enabled() {
            return;
        }
        debug!("follow_mouse: focus {:?} '{}'", t, t.title());
        let fx = self.wm.on_focus(t.id());
        win::focus_window(t);
        self.handle(fx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_native_resize_is_never_taken_for_a_move() {
        let s = Rect::new(100, 100, 800, 600);
        let ltrb = |l, t, r, b| native_mode(s, Rect::from_ltrb(100 + l, 100 + t, 900 + r, 700 + b));
        // Every border and corner, from its first pixels.
        for d in 1..50 {
            for (l, t, r, b) in [(-d, 0, 0, 0), (d, 0, 0, 0), (0, -d, 0, 0), (0, 0, d, 0), (0, 0, 0, d)] {
                assert_ne!(ltrb(l, t, r, b), DragMode::Move);
            }
            for (l, t, r, b) in [(-d, -d, 0, 0), (0, -d, d, 0), (-d, 0, 0, d), (0, 0, d, d)] {
                assert_ne!(ltrb(l, t, r, b), DragMode::Move);
            }
        }
        assert_eq!(ltrb(-3, 0, 0, 0), DragMode::Resize);
        assert_eq!(ltrb(0, 0, 9, 9), DragMode::Resize);
        assert_eq!(ltrb(1, 1, 1, 1), DragMode::Pending);
        assert_eq!(ltrb(4, 0, 4, 0), DragMode::Move);
        assert_eq!(ltrb(-7, 5, -7, 5), DragMode::Move);
    }

    #[test]
    fn a_window_counts_at_its_size_while_windows_resizes_it() {
        let start = Rect::new(100, 100, 800, 600);
        let drag = Drag {
            win: Win(1),
            start,
            last: start,
            mode: DragMode::Pending,
            by_bind: false,
            grab: (900, 700),
            edges: (0, 0),
        };
        let small = Rect::new(100, 100, 300, 200);
        assert_eq!(native_resize(&drag, small), Some(small));
        // Back to its size before (Esc), then moved.
        assert_eq!(native_resize(&drag, start), None);
        assert_eq!(native_resize(&drag, start.translate(50, 0)), None);
        // Moved, then at another size (a monitor of another scaling).
        let mode = DragMode::Move;
        assert_eq!(native_resize(&Drag { mode, ..drag }, small), None);
        let by_bind = true;
        assert_eq!(native_resize(&Drag { by_bind, ..drag }, small), None);
    }
}
