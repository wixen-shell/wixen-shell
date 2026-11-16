//! Window borders (colour fades between active and inactive) and dimming of inactive windows.

use super::*;

/// Window borders: which window has the active colour, and the colour fades running.
#[derive(Default)]
pub(super) struct Borders {
    /// Window currently painted with the active border colour.
    pub(super) focus: Option<Win>,
    /// Current DWM border colour of each window.
    pub(super) colors: HashMap<Win, u32>,
    /// Running fades: (window, from colour, to colour, start).
    pub(super) fades: Vec<(Win, u32, u32, Instant)>,
}
impl App {
    pub(super) fn border_color_for(&self, active: bool) -> BorderColor {
        if !self.cfg.border {
            return BorderColor::Hidden;
        }
        match if active {
            self.cfg.active_border
        } else {
            self.cfg.inactive_border
        } {
            Some(c) => BorderColor::Rgb(c),
            None => BorderColor::Default,
        }
    }

    /// Fade the border of `w` towards its active/inactive colour (`animation = border`).
    pub(super) fn fade_border(&mut self, w: Win, active: bool) {
        let target = self.border_color_for(active);
        let (BorderColor::Rgb(to), true) = (&target, self.cfg.border_anim.enabled) else {
            self.borders.fades.retain(|f| f.0 != w);
            self.borders.colors.remove(&w);
            win::set_border_color(w, target);
            return;
        };
        let to = *to;
        let from = self
            .borders
            .colors
            .get(&w)
            .copied()
            .or(self.cfg.inactive_border)
            .unwrap_or(to);
        self.borders.fades.retain(|f| f.0 != w);
        if from != to {
            self.borders.fades.push((w, from, to, Instant::now()));
        }
    }

    pub(super) fn tick_border_fades(&mut self) {
        if self.borders.fades.is_empty() {
            return;
        }
        let spec = self.cfg.border_anim;
        let mut done_all = Vec::new();
        for (i, (w, from, to, t0)) in self.borders.fades.iter().enumerate() {
            let (e, done) = spec.progress(t0.elapsed().as_secs_f64() * 1000.0);
            let e = e.clamp(0.0, 1.0);
            let ch = |s: u32| {
                let (a, b) = ((from >> s) & 0xFF, (to >> s) & 0xFF);
                ((a as f64 + (b as f64 - a as f64) * e).round() as u32) << s
            };
            let c = if done { *to } else { ch(16) | ch(8) | ch(0) };
            if w.exists() {
                win::set_border_color(*w, BorderColor::Rgb(c));
            }
            self.borders.colors.insert(*w, c);
            if done || !w.exists() {
                done_all.push(i);
            }
        }
        for i in done_all.into_iter().rev() {
            self.borders.fades.remove(i);
        }
    }

    /// Inactive, visible managed windows to darken (`decoration:dim_inactive`).
    pub(super) fn refresh_dims(&mut self) {
        let targets: Vec<(Win, Rect)> = if self.cfg.dim_inactive && self.cfg.dim_strength > 0.0 {
            self.wm
                .windows
                .iter()
                .filter(|(id, s)| Some(**id) != self.wm.focused && !s.minimized && self.wm.is_ws_visible(s.ws))
                .filter_map(|(id, _)| Some((Win::from_id(*id), self.wm.last_rect(*id)?)))
                .filter(|(w, _)| self.drag.is_none_or(|d| d.win != *w))
                .collect()
        } else {
            Vec::new()
        };
        let veil = (self.cfg.dim_strength * 255.0).round() as u8;
        self.dimmer.update(&targets, veil);
        self.anim.veils = self.dimmer.veils();
        self.anim.veil_alpha = veil;
    }

    /// Border colour and corner shape from the config.
    pub(super) fn decorate(&mut self, w: Win, active: bool) {
        if !w.exists() {
            return;
        }
        let color = self.border_color_for(active);
        if let BorderColor::Rgb(c) = color {
            self.borders.colors.insert(w, c);
        }
        win::set_border_color(w, color);
        if self.cfg.animate_system_close {
            win::set_transitions_disabled(w, true);
        }
        if let Some(c) = self.cfg.corners {
            win::set_corner_preference(
                w,
                match c {
                    Corners::Square => 1,
                    Corners::Round => 2,
                    Corners::Small => 3,
                },
            );
        }
        recovery::decorated(w);
    }

    /// Repaint borders when the focused window changed.
    pub(super) fn update_borders(&mut self) {
        let now = self.wm.focused.map(Win::from_id);
        if now == self.borders.focus {
            return;
        }
        self.raise_floating();
        if let Some(old) = self.borders.focus.filter(|o| self.wm.is_managed(o.id())) {
            self.fade_border(old, false);
        }
        if let Some(new) = now {
            self.fade_border(new, true);
        }
        self.borders.focus = now;
        self.refresh_dims();
    }
}
