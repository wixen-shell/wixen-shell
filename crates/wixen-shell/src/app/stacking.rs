//! Floating windows kept above the tiled ones.

use super::*;

/// Floating windows kept above the tiled ones.
#[derive(Default)]
pub(super) struct Stacking {
    /// Delayed passes putting floating windows back on top after an activation.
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
}
impl App {
    /// Hyprland keeps floating (and fullscreen) windows above tiled ones.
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

    /// The tiled window held with the mouse (and its drop preview, right below it) stays in
    /// front of the other windows: those of a workspace shown meanwhile come back with their
    /// old place in the z-order, or get activated.
    pub(super) fn raise_held(&mut self) {
        let Some(d) = self.drag.filter(|d| d.mode == DragMode::Move) else {
            return;
        };
        if self.is_floating(d.win) || !self.wm.is_lifted(d.win.id()) {
            return;
        }
        self.drop_preview.to_top();
        self.hold(d.win);
        if self.anim.active() {
            // Above the overlay, it would show at its final size while its shrink plays below.
            self.anim.raise();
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
        }
        if self.stacking.raise_at.is_empty() {
            stop_timer(&mut self.stacking.timer);
        }
    }

    /// Hyprland keeps floating windows above tiled ones. Raising them is not enough on Windows (the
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
        let focused = self.wm.focused;
        let mut want: Vec<u64> = Vec::new();
        let mut fullscreen = Vec::new();
        for m in &self.wm.monitors {
            let Some(ws) = self.wm.workspaces.get(&m.active_ws) else {
                continue;
            };
            if let Some((fw, _)) = ws.fullscreen {
                fullscreen.push(fw);
                continue;
            }
            want.extend(
                ws.floating
                    .iter()
                    .filter(|f| self.wm.windows.get(f).is_some_and(|s| !s.minimized)),
            );
        }
        // The focused floating window ends up on top of the other floating ones.
        if let Some(f) = focused.filter(|f| want.contains(f)) {
            want.retain(|x| *x != f);
            want.push(f);
        }
        // A modal window Wixen-Shell does not manage (a message box over a dialog...) goes above
        // them: always-on-top, they would cover it. Back to normal once it is not the foreground.
        let own_pid = unsafe { windows::Win32::System::Threading::GetCurrentProcessId() };
        let modal = win::foreground().filter(|f| {
            !self.wm.is_managed(f.id()) && f.pid() != own_pid && f.owner().is_some_and(|o| !o.is_enabled())
        });
        if let Some(m) = modal.filter(|_| !want.is_empty()) {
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
            .filter(|w| !want.contains(&w.id()) && !keep(w.id()))
            .copied()
            .collect();
        for w in &stale {
            if w.exists() {
                win::set_topmost(*w, false, true);
            }
            self.stacking.topmost.remove(w);
            recovery::topmost_cleared(*w);
        }
        // (Unless one lost its always-on-top meanwhile, or a normal window got above it anyway:
        // activating one window of a multi-window app such as Firefox can put its other windows
        // above the topmost ones while they keep the WS_EX_TOPMOST flag.)
        let mut normal_above = false;
        let mut kept = true;
        for w in win::enum_windows()
            .into_iter()
            .filter(|w| w.is_visible() && !w.is_cloaked())
        {
            let topmost = w.ex_style().contains(WS_EX_TOPMOST);
            if want.contains(&w.id()) {
                kept &= topmost && !normal_above;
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
        for id in &want {
            let w = Win::from_id(*id);
            // Already always-on-top on its own (or born so: owned by a topmost window): not ours
            // to undo, but still put in its place among the floating windows.
            if !self.stacking.topmost.contains(&w) && !w.ex_style().contains(WS_EX_TOPMOST) {
                self.stacking.topmost.insert(w);
                recovery::topmost_set(w);
                if self.anim.active() {
                    self.anim.wait_topmost(w);
                }
            }
            win::set_topmost(w, true, true);
        }
        self.stacking.order = want;
        for fw in fullscreen {
            win::raise_window(Win::from_id(fw));
        }
        overview::raise();
        dock::raise();
        crate::ui::bar::raise();
    }
}
