//! Monitors plugged in or out, resolution and DPI changes.

use super::*;

/// Polling of the monitor configuration (hotplug, resolution, DPI, taskbar), debounced.
pub(super) struct MonitorWatch {
    pub(super) last_check: Instant,
    /// A new configuration seen, and since when (applied once it stays the same).
    pub(super) pending: Option<(Vec<Monitor>, Instant)>,
    /// Test only: monitors are simulated, do not poll the real ones.
    pub(super) simulated: bool,
    /// Every monitor at startup (the simulated ones are picked from them).
    pub(super) all: Vec<Monitor>,
}

impl MonitorWatch {
    pub(super) fn new(all: Vec<Monitor>) -> Self {
        MonitorWatch {
            last_check: Instant::now(),
            pending: None,
            simulated: false,
            all,
        }
    }
}
impl App {
    /// What the animations and the overview cover on `m`: its work area, up to the screen top
    /// when the bar floats (the gap around it is theirs too; the bar stays above them).
    pub(super) fn cover(&self, m: &Monitor) -> Rect {
        let b = &self.cfg.bar;
        if !(self.bars_allowed && b.enabled && b.margin != (0, 0)) {
            return m.work;
        }
        let top = (m.work.y - b.height - b.margin.0).max(m.rect.y);
        Rect::from_ltrb(m.work.x, top, m.work.right(), m.work.bottom())
    }

    /// The monitors as they are now; those in use only when they are simulated (test runs stay
    /// on theirs).
    pub(super) fn monitors_now(&self) -> Vec<Monitor> {
        let mut mons = monitor::enumerate();
        if self.monitor_watch.simulated {
            mons.retain(|m| self.mons.iter().any(|o| o.key == m.key));
        }
        mons
    }

    /// Poll the monitor configuration; apply it once it has been stable for a moment
    /// (spacedesk / docks fluctuate while connecting).
    pub(super) fn check_monitors(&mut self) {
        if self.classic
            || self.monitor_watch.simulated
            || self.monitor_watch.last_check.elapsed() < Duration::from_millis(700)
        {
            return;
        }
        self.monitor_watch.last_check = Instant::now();
        let sig = |ms: &[Monitor]| -> Vec<(String, Rect, Rect, u32)> {
            ms.iter().map(|m| (m.key.clone(), m.rect, m.work, m.dpi)).collect()
        };
        let now = monitor::enumerate();
        if now.is_empty() || sig(&now) == sig(&self.mons) {
            self.monitor_watch.pending = None;
            return;
        }
        match &self.monitor_watch.pending {
            Some((p, since)) if sig(p) == sig(&now) && since.elapsed() >= Duration::from_millis(600) => {
                self.monitor_watch.pending = None;
                self.apply_monitors(now);
            }
            Some((p, _)) if sig(p) == sig(&now) => {}
            _ => self.monitor_watch.pending = Some((now, Instant::now())),
        }
    }

    pub(super) fn apply_monitors(&mut self, mons: Vec<Monitor>) {
        if mons.is_empty() {
            return;
        }
        overview::hide_now();
        for m in &mons {
            info!(
                "monitor {} work={:?} dpi={}{} [{}]",
                m.device,
                m.work,
                m.dpi,
                if m.primary { " (primary)" } else { "" },
                m.key
            );
        }
        let added = mons
            .iter()
            .filter(|m| !self.mons.iter().any(|o| o.key == m.key))
            .count();
        let removed = self
            .mons
            .iter()
            .filter(|o| !mons.iter().any(|m| m.key == o.key))
            .count();
        info!(
            "monitors changed: {} now ({added} added, {removed} removed)",
            mons.len()
        );
        self.anim.finish_now();
        let primary = mons.iter().position(|m| m.primary).unwrap_or(0);
        let keyed = monitor::areas(&mons);
        let fx = self.wm.set_monitors(&keyed, primary);
        let areas: Vec<Rect> = mons.iter().map(|m| self.cover(m)).collect();
        if let Err(e) = self.anim.set_areas(&areas) {
            warn!("overlays: {e:#}");
        }
        self.overlays = self.anim.overlay_wins().into_iter().collect();
        self.mons = mons;
        if self.bars_allowed {
            // Rebuilt only if the monitors themselves changed (not just their work areas).
            self.bars.configure(&self.cfg.bar, &self.mons);
        }
        // Parked windows must stay outside every monitor, including a new one on the right.
        self.park_x = self.mons.iter().map(|m| m.rect.right()).max().unwrap_or(0) + 200;
        let reparks: Vec<(Win, i32, i32)> = self
            .parked
            .iter()
            .filter(|(w, _)| w.exists())
            .map(|(w, r)| (*w, self.park_x, r.y))
            .collect();
        win::park_windows(&reparks);
        let owned: Vec<(Win, i32, i32)> = self
            .parked_owned
            .iter()
            .filter(|(o, _)| o.exists())
            .map(|(o, (_, r))| (*o, self.park_x, r.y))
            .collect();
        win::move_windows_unvetoed(&owned);
        if added + removed > 0 {
            let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
            let msg = (tr().monitors_changed)(self.mons.len(), added, removed);
            notify::show(&[msg], notify::Kind::Info, area, 3);
        }
        // Geometry changed under everyone's feet: place the windows directly, no animation.
        self.handle(Effects { relayout: false, ..fx });
        self.apply(false);
        debug!("{}", self.summary());
    }
}
