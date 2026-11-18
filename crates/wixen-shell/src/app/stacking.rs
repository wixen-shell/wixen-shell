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
        win::raise_window(d.win);
    }

    pub(super) fn check_raises(&mut self) {
        if self.stacking.pending && !self.anim.active() {
            self.raise_floating();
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
    /// while it floats on a shown workspace with no fullscreen window; that is undone when it is
    /// tiled / hidden / unmanaged and on exit. Windows already topmost by the user are left alone.
    pub(super) fn raise_floating(&mut self) {
        if self.anim.active() {
            // Not during an animation: SetWindowPos is asynchronous, so a window made topmost now
            // lands above the overlay (raised again meanwhile), shown at its final place while its
            // animation plays below it (a window just made floating). Once it is over: the overlay
            // covers the windows until then anyway.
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
        let stale: Vec<Win> = self
            .stacking
            .topmost
            .iter()
            .filter(|w| !want.contains(&w.id()))
            .copied()
            .collect();
        for w in &stale {
            if w.exists() {
                win::set_topmost(*w, false);
            }
            self.stacking.topmost.remove(w);
            recovery::topmost_cleared(*w);
        }
        // (Unless one lost its always-on-top meanwhile, or a normal window got above it anyway:
        // activating one window of a multi-window app such as Firefox can put its other windows
        // above the topmost ones while they keep the WS_EX_TOPMOST flag.)
        let mut normal_above = false;
        let kept = win::enum_windows()
            .into_iter()
            .filter(|w| w.is_visible() && !w.is_cloaked())
            .all(|w| {
                let topmost = w.ex_style().contains(WS_EX_TOPMOST);
                if want.contains(&w.id()) {
                    return topmost && !normal_above;
                }
                normal_above |= !topmost;
                true
            });
        if stale.is_empty() && want == self.stacking.order && fullscreen.is_empty() && kept {
            return;
        }
        for id in &want {
            let w = Win::from_id(*id);
            // Already always-on-top on its own (or born so: owned by a topmost window): not ours
            // to undo, but still put in its place among the floating windows.
            if !self.stacking.topmost.contains(&w) && !w.ex_style().contains(WS_EX_TOPMOST) {
                self.stacking.topmost.insert(w);
                recovery::topmost_set(w);
            }
            win::set_topmost(w, true);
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
