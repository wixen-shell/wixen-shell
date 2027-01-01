//! Floating windows kept above the tiled ones.

use super::*;

/// Floating windows kept above the tiled ones.
#[derive(Default)]
pub(super) struct Stacking {
    /// Delayed passes putting floating windows back on top after an activation, and the focused
    /// window's border colour back.
    pub(super) raise_at: Vec<Instant>,
    pub(super) timer: usize,
    /// `raise_floating` was asked during an animation: done when it is over.
    pub(super) pending: bool,
    /// Floating windows made always-on-top, and their current order.
    pub(super) topmost: HashSet<Win>,
    pub(super) order: Vec<u64>,
    /// Windows held with the mouse (a tiled window, a workspace), made always-on-top by us until
    /// they are dropped, bottom to top.
    pub(super) held: Vec<Win>,
    /// `cyclefloating`: cards slid out of the pile, coming back in at their new place once the
    /// animation reaches its end (`shuffle_back`).
    pub(super) shuffle: Vec<Win>,
    /// An always-on-top window focused during an animation (a `cyclefloating` card, a floating
    /// window restored or shown again), activated under its last frame: activated now, it would
    /// pop above the overlay, shown at its place on top of its own moving image.
    pub(super) focus_after: Option<Win>,
    /// The next `raise_floating` waits for each window to take its place: posted, the windows
    /// apply it each at their own pace and can end up in the wrong order (`cyclefloating`).
    pub(super) sync_once: bool,
}
impl App {
    /// Floating (and fullscreen) windows stay above tiled ones.
    pub(super) fn schedule_raise(&mut self) {
        let now = Instant::now();
        self.stacking.raise_at = vec![
            now + Duration::from_millis(60),
            now + Duration::from_millis(250),
            now + Duration::from_millis(1000),
        ];
        if self.stacking.timer == 0 {
            self.stacking.timer = unsafe { SetTimer(None, 0, 50, None) };
        }
    }

    /// The window moved with the mouse (and its drop preview, right below it), or the workspace,
    /// stays in front of the other windows, the dock and the bar: those of a workspace shown
    /// meanwhile come back with their old place in the z-order, or get activated.
    pub(super) fn raise_held(&mut self) {
        let playing = self.anim.active() && !self.anim.at_end();
        // Bottom to top.
        let moved: Vec<Win> = match (&self.ws_drag, self.drag) {
            (Some(d), _) => d.wins.iter().map(|(w, _)| *w).collect(),
            (_, Some(d)) if d.mode == DragMode::Move => {
                let floating = self.is_floating(d.win);
                // (A floating one is always-on-top already: once it is over.)
                if floating && playing || !floating && !self.wm.is_lifted(d.win.id()) {
                    return;
                }
                vec![d.win]
            }
            _ => return,
        };
        self.drop_preview.to_top();
        for w in &moved {
            // (Already up and animated: nothing to do until the end, it would show for a frame.)
            if !playing || !w.ex_style().contains(WS_EX_TOPMOST) {
                self.hold(*w);
            }
        }
        if playing {
            // Above the overlay, it would show at its final size while its shrink plays below.
            self.anim.raise();
        } else {
            win::set_carried(moved.first().copied());
            dock::raise();
            crate::ui::bar::raise();
        }
    }

    /// Put `w`, held with the mouse, on top of all the windows until it is dropped (`drop_held`).
    /// Some applications (Firefox) ignore HWND_TOP, activation included, but take HWND_TOPMOST.
    /// From the start, not once the shrink is over: taken quickly to another monitor (no overlay
    /// there), it passes above its floating windows. Now (unless the app is hung), so that the
    /// overlay can go back above it right after.
    pub(super) fn hold(&mut self, w: Win) {
        if !self.stacking.held.contains(&w) && !w.ex_style().contains(WS_EX_TOPMOST) {
            self.stacking.held.push(w);
            recovery::topmost_set(w);
        }
        win::set_topmost(w, true, false);
    }

    /// The held windows are no longer always-on-top (unless they already were before).
    pub(super) fn drop_held(&mut self) {
        win::set_carried(None);
        dock::raise();
        crate::ui::bar::raise();
        let held = std::mem::take(&mut self.stacking.held);
        if held.is_empty() {
            return;
        }
        // In the order they were held (bottom to top): each goes on top of the normal windows.
        for w in held {
            if w.exists() {
                // Now: the drop animation that follows draws the windows in their real order,
                // below the floating ones (posted, it would be drawn above them until the end).
                win::set_topmost(w, false, false);
            }
            recovery::topmost_cleared(w);
        }
        // They can stay above the floating windows (Firefox): those go back on top now, under
        // the coming drop animation, not once it is over (a jump).
        self.raise_floating();
    }

    /// `cyclefloating` turned the pile of floating windows (the WM has its new order): the card
    /// changing place (the old top one, or the bottom one with `prev`) and the cards it overlaps
    /// part ways, just far enough for it to clear them. The real windows never move. Returns
    /// whether the animation started.
    pub(super) fn shuffle_out(&mut self, prev: bool) -> bool {
        let deck = self
            .wm
            .workspaces
            .get(&self.wm.current_ws())
            .map(|w| w.floating.clone())
            .unwrap_or_default();
        let card = if prev { deck.last() } else { deck.first() };
        let (Some(&id), true) = (card, self.cfg.cycle_anim.enabled && !overview::is_open()) else {
            return false;
        };
        let w = Win::from_id(id);
        let home = w.window_rect();
        let others: Vec<(Win, Rect)> = deck
            .iter()
            .filter(|o| **o != id)
            .map(|o| (Win::from_id(*o), Win::from_id(*o).window_rect()))
            .filter(|(_, r)| r.intersects(&home))
            .collect();
        // Cards side by side: nothing to pass behind, the focus just moves.
        let Some(block) = others.iter().map(|(_, r)| *r).reduce(|a, b| {
            Rect::from_ltrb(
                a.x.min(b.x),
                a.y.min(b.y),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
        }) else {
            return false;
        };
        let (card_off, block_off) = part(home, block);
        // A little smaller at the turn: it goes under / comes from under the others.
        let mut moves = vec![(w, home.translate(card_off.0, card_off.1).scale_center(0.95))];
        moves.extend(others.iter().map(|(o, r)| (*o, r.translate(block_off.0, block_off.1))));
        let moves: Vec<Move> = moves
            .into_iter()
            .map(|(o, to)| Move::new(o, self.anim.displayed(o).unwrap_or_else(|| o.window_rect()), to))
            .collect();
        self.anim.spec = self.shuffle_spec();
        if let Err(e) = self.anim.start(moves, &HashSet::new(), || {}) {
            warn!("cyclefloating animation: {e:#}");
            return false;
        }
        for o in std::iter::once(w).chain(others.iter().map(|(o, _)| *o)) {
            if !self.stacking.shuffle.contains(&o) {
                self.stacking.shuffle.push(o);
            }
        }
        true
    }

    /// The cards parted: they come back to their place, the moving card drawn above or under the
    /// others in the pile's new order. The real windows take that order at the end only: made
    /// always-on-top now, they would land above the overlay, at their place before their images.
    pub(super) fn shuffle_back(&mut self) {
        let cards = std::mem::take(&mut self.stacking.shuffle);
        self.stacking.pending = true;
        let moves: Vec<Move> = cards
            .into_iter()
            .filter(|w| w.exists())
            .filter_map(|w| Some(Move::new(w, self.anim.displayed(w)?, w.window_rect())))
            .collect();
        if moves.is_empty() {
            return;
        }
        // As `raise_floating` will put them: the WM's pile, its top card focused.
        let ws = self.wm.current_ws();
        let deck = self
            .wm
            .workspaces
            .get(&ws)
            .map(|w| w.floating.clone())
            .unwrap_or_default();
        self.anim.order_hint = deck.into_iter().map(Win::from_id).collect();
        self.anim.order_wait = self.anim.order_hint.clone();
        self.anim.spec = self.shuffle_spec();
        if let Err(e) = self.anim.start(moves, &HashSet::new(), || {}) {
            warn!("cyclefloating animation: {e:#}");
        }
    }

    /// Each half of the shuffle (`windowsCycle`: the whole of it).
    fn shuffle_spec(&self) -> AnimSpec {
        let spec = self.cfg.cycle_anim;
        AnimSpec {
            duration_ms: spec.duration_ms / 2.0,
            ..spec
        }
    }

    pub(super) fn check_raises(&mut self) {
        if self.stacking.pending && !self.anim.active() {
            self.raise_floating();
            // (The floating windows just went on top: the held one goes back above them.)
            self.raise_held();
        }
        if self.stacking.raise_at.is_empty() {
            stop_timer(&mut self.stacking.timer);
            return;
        }
        let now = Instant::now();
        let due = self.stacking.raise_at.iter().any(|t| *t <= now);
        self.stacking.raise_at.retain(|t| *t > now);
        if due {
            self.raise_floating();
            self.raise_held();
            self.recolor_focused();
        }
        if self.stacking.raise_at.is_empty() {
            stop_timer(&mut self.stacking.timer);
        }
    }

    /// [`App::raise_floating`] right away for a window that floats, or no longer does: its animation
    /// plays at its new place in the stacking, as for a held window, without a jump at its end.
    pub(super) fn restack_now(&mut self) {
        self.stacking.sync_once = true;
        self.raise_floating();
        self.stacking.sync_once = false;
    }

    /// The floating windows to keep always-on-top, bottom to top, and the fullscreen windows shown.
    pub(super) fn pile(&self) -> (Vec<u64>, Vec<u64>) {
        let (mut pile, mut fullscreen) = (Vec::new(), Vec::new());
        for m in &self.wm.monitors {
            let Some(ws) = self.wm.workspaces.get(&m.active_ws) else {
                continue;
            };
            if let Some(fw) = ws.fullscreen {
                fullscreen.push(fw);
                continue;
            }
            pile.extend(
                ws.floating
                    .iter()
                    .filter(|f| self.wm.windows.get(f).is_some_and(|s| !s.minimized)),
            );
        }
        // The focused floating window ends up on top of the other floating ones.
        if let Some(f) = self.wm.focused.filter(|f| pile.contains(f)) {
            pile.retain(|x| *x != f);
            pile.push(f);
        }
        pile.retain(|id| !under_owner(Win::from_id(*id)));
        (pile, fullscreen)
    }

    /// `w`, about to go (closed, minimized) under the overlay, must leave the focus to the desktop
    /// first. Else Windows would activate the next window at once, and a floating one, always-on-top, would
    /// show above the overlay until it is raised again.
    pub(super) fn leaves_focus(&self, w: Win) -> bool {
        win::foreground() == Some(w) && self.pile().0.iter().any(|f| *f != w.id())
    }

    /// Floating windows stay above tiled ones. Raising them is not enough on Windows (the
    /// activated tiled window jumps back above), so a shown floating window is made always-on-top
    /// while it floats on a workspace with no fullscreen window; that is undone when it is
    /// tiled / unmanaged / under a fullscreen window and on exit. Windows already topmost by the user are left alone.
    pub(super) fn raise_floating(&mut self) {
        if self.anim.active() && !self.anim.at_end() {
            // Not during an animation: SetWindowPos is asynchronous, so a window made topmost now
            // lands above the overlay (raised again meanwhile), shown at its final place while its
            // animation plays below it (a window just made floating). On its last frame: landing
            // above the overlay changes nothing, and the overlay waits for it (not to show it
            // under the tiles until its application applies it, ~100 ms).
            self.stacking.pending = true;
            return;
        }
        self.stacking.pending = false;
        let sync = std::mem::take(&mut self.stacking.sync_once);
        let (mut want, fullscreen) = self.pile();
        // A modal window Wixen-Shell does not manage (a message box over a dialog...) goes above
        // them: always-on-top, they would cover it. Back to normal once it is not the foreground.
        let own_pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
        let modal = win::foreground().filter(|f| {
            !self.wm.is_managed(f.id()) && f.pid() != own_pid && f.owner().is_some_and(|o| !o.is_enabled())
        });
        if let Some(m) = modal.filter(|m| !want.is_empty() && !under_owner(*m)) {
            want.push(m.id());
        }
        // A floating window only minimized or on a hidden workspace (parked off-screen) keeps it:
        // some apps (Teams) refuse it back while inactive, and their restore / workspace switch
        // rarely leaves them active. Not on a workspace with a fullscreen window: it would cover it.
        // (Minimized, it is no longer in its workspace's floating list: read its own state.)
        let keep = |id: u64| {
            self.wm
                .windows
                .get(&id)
                .is_some_and(|s| s.floating && self.wm.workspaces.get(&s.ws).is_some_and(|ws| ws.fullscreen.is_none()))
        };
        let stale: Vec<Win> = self
            .stacking
            .topmost
            .iter()
            .filter(|w| !want.contains(&w.id()) && (!keep(w.id()) || under_owner(**w)))
            .copied()
            .collect();
        for w in &stale {
            if w.exists() {
                win::set_topmost(*w, false, !sync);
            }
            self.stacking.topmost.remove(w);
            recovery::topmost_cleared(*w);
        }
        // (Unless one lost its always-on-top meanwhile, or a normal window got above it anyway:
        // activating one window of a multi-window app such as Firefox can put its other windows
        // above the topmost ones while they keep the WS_EX_TOPMOST flag.)
        let mut normal_above = false;
        let mut kept = true;
        // The floating windows as they really are, top first.
        let mut seen: Vec<u64> = Vec::new();
        // Those of them above all the normal windows.
        let mut above: Vec<u64> = Vec::new();
        for w in win::enum_windows()
            .into_iter()
            .filter(|w| w.is_visible() && !w.is_cloaked())
        {
            let topmost = w.ex_style().contains(WS_EX_TOPMOST);
            if want.contains(&w.id()) {
                kept &= topmost && !normal_above;
                seen.push(w.id());
                if topmost && !normal_above {
                    above.push(w.id());
                }
            } else if topmost
                && !self.stacking.held.contains(&w)
                && self.wm.windows.get(&w.id()).is_some_and(|s| !s.floating)
            {
                // A tiled window made always-on-top by its application after it was managed
                // (Visual Studio does, again and again): it would cover the floating ones.
                debug!("always-on-top cleared on tiled {:?} '{}'", w, w.title());
                win::set_topmost(w, false, true);
            } else {
                normal_above |= !topmost;
            }
        }
        // The order asked last time was applied (posted, each window applies it at its own pace:
        // one can end up above the one meant to be on top). If not, it is put right waiting for
        // each window this time.
        let asked: Vec<u64> = self
            .stacking
            .order
            .iter()
            .copied()
            .filter(|id| seen.contains(id))
            .collect();
        let applied = seen.iter().rev().copied().eq(asked);
        kept &= applied;
        let sync = sync || (want == self.stacking.order && !applied);
        if stale.is_empty() && want == self.stacking.order && fullscreen.is_empty() && kept {
            return;
        }
        debug!(
            "raise floating: topmost {:?} (was {:?}, kept={kept}), cleared {stale:?}, fullscreen {fullscreen:?}",
            want.iter().map(|id| Win::from_id(*id)).collect::<Vec<_>>(),
            self.stacking
                .order
                .iter()
                .map(|id| Win::from_id(*id))
                .collect::<Vec<_>>()
        );
        let mut newly = want != self.stacking.order;
        above.reverse();
        // Not those at their place already: raised again, each at the pace of its application, they
        // would pass in front of one another for a moment.
        for id in &want[in_place(&want, &above)..] {
            let w = Win::from_id(*id);
            // Already always-on-top on its own (or born so: owned by a topmost window): not ours
            // to undo, but still put in its place among the floating windows.
            if !self.stacking.topmost.contains(&w) && !w.ex_style().contains(WS_EX_TOPMOST) {
                self.stacking.topmost.insert(w);
                recovery::topmost_set(w);
                if self.anim.shown() {
                    self.anim.wait_topmost(w);
                }
                newly = true;
            }
            win::set_topmost(w, true, !sync);
        }
        self.stacking.order = want;
        // A new order, posted: look again a moment later (the order applied, an always-on-top
        // some apps drop right after getting it, such as Windows Terminal once floated).
        if newly && !sync {
            self.schedule_raise();
        }
        for fw in fullscreen {
            win::raise_window(Win::from_id(fw));
        }
        overview::raise();
        dock::raise();
        crate::ui::bar::raise();
    }
}

/// A window owned by a visible, normal window (a dialog of a tiled window) is not made
/// always-on-top on its own: Windows moves an owner with its owned windows, and pulls such
/// a dialog back under its owner (Visual Studio), flag kept. It stays above its owner anyway.
fn under_owner(w: Win) -> bool {
    w.owner()
        .is_some_and(|o| o.is_visible() && !o.ex_style().contains(WS_EX_TOPMOST))
}

/// How many of `want` are already in that order in `real` (both bottom to top): raising the
/// others, one after the other, puts them all in order.
fn in_place(want: &[u64], real: &[u64]) -> usize {
    let mut next = 0;
    want.iter()
        .take_while(|id| match real[next..].iter().position(|r| r == *id) {
            Some(i) => {
                next += i + 1;
                true
            }
            None => false,
        })
        .count()
}

/// Offsets parting `card` from `block` (the cards it overlaps) in the direction that needs the
/// least travel, half each, until they no longer overlap: (card offset, block offset).
fn part(card: Rect, block: Rect) -> ((i32, i32), (i32, i32)) {
    const GAP: i32 = 24;
    let (dir, sep) = [
        ((-1, 0), card.right() - block.x),
        ((1, 0), block.right() - card.x),
        ((0, -1), card.bottom() - block.y),
        ((0, 1), block.bottom() - card.y),
    ]
    .into_iter()
    .min_by_key(|(_, sep)| *sep)
    .expect("four directions");
    let sep = sep + GAP;
    let (c, b) = ((sep + 1) / 2, sep / 2);
    ((dir.0 * c, dir.1 * c), (-dir.0 * b, -dir.1 * b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_windows_out_of_place_are_raised() {
        // One closed, or nothing changed: none.
        assert_eq!(in_place(&[1, 3], &[1, 2, 3]), 2);
        // A new one (not always-on-top yet), or another one focused: that one only.
        assert_eq!(in_place(&[1, 2, 3], &[1, 2]), 2);
        assert_eq!(in_place(&[1, 3, 2], &[1, 2, 3]), 2);
        // The top one goes to the bottom: all those above it.
        assert_eq!(in_place(&[3, 1, 2], &[1, 2, 3]), 1);
        assert_eq!(in_place(&[1, 2], &[]), 0);
    }

    #[test]
    fn cards_part_the_short_way_until_clear() {
        // The card is left of the block, overlapping it by 200 px: it goes left, the block right.
        let card = Rect::new(0, 0, 500, 400);
        let block = Rect::new(300, 50, 500, 400);
        let (c, b) = part(card, block);
        assert_eq!((c, b), ((-112, 0), (112, 0)));
        assert!(!card.translate(c.0, c.1).intersects(&block.translate(b.0, b.1)));
        // Mostly above it: they part vertically.
        let (c, b) = part(Rect::new(0, 0, 500, 400), Rect::new(20, 350, 500, 400));
        assert_eq!((c.0, b.0), (0, 0));
        assert!(c.1 < 0 && b.1 > 0);
    }
}
