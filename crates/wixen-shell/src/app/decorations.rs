//! Window borders (Windows' 1 px one in the inactive colour, the focused window shown by the
//! accent colour or a thicker border, `general:active_border`) and dimming of inactive windows.

use super::*;
use crate::ui::ring;

/// Window borders: which window has the active colour, and the colour fades running.
#[derive(Default)]
pub(super) struct Borders {
    /// Window currently painted with the active border colour.
    pub(super) focus: Option<Win>,
    /// Current DWM border colour of each window.
    pub(super) colors: HashMap<Win, u32>,
    pub(super) fades: Vec<BorderFade>,
    /// Windows in fullscreen, given square corners and no border (they fill their monitor).
    pub(super) square: HashSet<Win>,
    /// The thicker border drawn around the focused window (`general:active_border` above 1).
    pub(super) ring: ring::Ring,
    /// It is fading in (frames to draw).
    pub(super) ring_moving: bool,
    /// When to set the focused window's border colour again, and the timer waking the loop then.
    recolor_at: Option<Instant>,
    recolor_timer: usize,
}

/// Some applications colour their own border when activated (Claude: orange), after Wixen-Shell
/// did: the focused window's colour is set again this long after the focus changed.
const RECOLOR_DELAY: Duration = Duration::from_millis(100);

/// A border fading to the accent colour (`general:active_border = 1`).
pub(super) struct BorderFade {
    window: Win,
    from: u32,
    to: u32,
    start: Instant,
}

/// Ring `request` (window, style): where the overlay draws it during an animation, above that
/// overlay; otherwise around the real window. Returns true while the ring fades in.
fn place_ring(ring: &mut ring::Ring, request: Option<(Win, ring::Style)>, anim: &Animator) -> bool {
    let Some((window, style)) = request else {
        return ring.update(None, ring::Style::default());
    };
    let target = match anim.drawn(window) {
        Some((rect, opacity, overlay)) => ring::Target {
            window,
            frame: rect.inset(window.invisible_borders()),
            above: overlay,
            opacity,
        },
        None => ring::Target {
            window,
            frame: window.frame_rect(),
            above: window,
            opacity: 255,
        },
    };
    ring.update(Some(target), style)
}

/// The colour between `from` and `to` (0xRRGGBB) at `progress` (0 to 1).
fn blend(from: u32, to: u32, progress: f64) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (((from >> shift) & 0xFF) as f64, ((to >> shift) & 0xFF) as f64);
        ((a + (b - a) * progress).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

impl App {
    /// Windows' border colour for a window: the inactive one, also on the focused window unless
    /// `active_border = 1` (0: nothing shows it; above 1: Wixen-Shell's thicker border does).
    pub(super) fn border_color_for(&self, active: bool) -> BorderColor {
        let configured = if active && self.cfg.active_border_size == 1 {
            self.cfg.active_border
        } else {
            self.cfg.inactive_border
        };
        match configured {
            Some(rgb) => BorderColor::Rgb(rgb),
            None => BorderColor::Default,
        }
    }

    /// The border of `window` to its active colour, fading in as the thicker border does, or to
    /// its inactive one at once.
    pub(super) fn fade_border(&mut self, window: Win, active: bool) {
        let target = if self.borders.square.contains(&window) {
            BorderColor::Hidden
        } else {
            self.border_color_for(active)
        };
        self.borders.fades.retain(|fade| fade.window != window);
        let (BorderColor::Rgb(to), true) = (&target, active && self.cfg.active_border_size == 1) else {
            self.borders.colors.remove(&window);
            win::set_border_color(window, target);
            return;
        };
        let to = *to;
        let from = self
            .borders
            .colors
            .get(&window)
            .copied()
            .or(self.cfg.inactive_border)
            .unwrap_or(to);
        if from != to {
            self.borders.fades.push(BorderFade {
                window,
                from,
                to,
                start: Instant::now(),
            });
        }
    }

    /// Advance the running border fades (one animation frame).
    pub(super) fn tick_border_fades(&mut self) {
        let colors = &mut self.borders.colors;
        self.borders.fades.retain(|fade| {
            let (progress, done) = ring::fade_progress(fade.start);
            let color = if done {
                fade.to
            } else {
                blend(fade.from, fade.to, progress.clamp(0.0, 1.0))
            };
            let exists = fade.window.exists();
            if exists {
                win::set_border_color(fade.window, BorderColor::Rgb(color));
            }
            colors.insert(fade.window, color);
            !done && exists
        });
    }

    /// Monitors whose tiles dim behind a floating (or pinned) window
    /// (`decoration:dim_behind_floating`): those whose last focused window is one, still shown
    /// there (its workspace without a fullscreen window), the focus on it or gone elsewhere since.
    fn floating_focus_monitors(&mut self) -> Vec<usize> {
        let monitor_of = |id| {
            self.wm
                .windows
                .get(&id)
                .and_then(|st| self.wm.workspaces.get(&st.ws))
                .map(|ws| ws.monitor)
        };
        if let Some((id, m)) = self.wm.focused.and_then(|id| Some((id, monitor_of(id)?))) {
            self.last_focus.insert(m, id);
        }
        self.last_focus
            .iter()
            .filter_map(|(&m, id)| {
                let st = self.wm.windows.get(id)?;
                let ws = self.wm.workspaces.get(&st.ws)?;
                (ws.monitor == m
                    && st.floating
                    && !st.minimized
                    && ws.fullscreen.is_none()
                    && self.wm.is_ws_visible(st.ws))
                .then_some(m)
            })
            .collect()
    }

    /// `id` is a tiled window shown on `monitor`.
    fn tiled_on(&self, id: u64, monitor: usize) -> bool {
        self.wm.windows.get(&id).is_some_and(|st| {
            !st.floating
                && !st.minimized
                && self.wm.is_ws_visible(st.ws)
                && self.wm.workspaces.get(&st.ws).is_some_and(|ws| ws.monitor == monitor)
        })
    }

    /// Visible managed windows to darken: the inactive ones (`decoration:dim_inactive`), the
    /// tiles behind a floating window (`decoration:dim_behind_floating`).
    pub(super) fn refresh_dims(&mut self) {
        let inactive = self.cfg.dim_inactive;
        let behind = if self.cfg.dim_behind_floating {
            self.floating_focus_monitors()
        } else {
            Vec::new()
        };
        let targets: Vec<(Win, Rect, u32)> = if (inactive || !behind.is_empty()) && self.cfg.dim_strength > 0.0 {
            self.wm
                .windows
                .iter()
                .filter(|(id, st)| {
                    (inactive && Some(**id) != self.wm.focused && !st.minimized && self.wm.is_ws_visible(st.ws))
                        || behind.iter().any(|m| self.tiled_on(**id, *m))
                })
                .filter_map(|(id, _)| {
                    let window = Win::from_id(*id);
                    Some((window, self.wm.last_rect(*id)?, self.corner_preference(window)))
                })
                .filter(|(window, _, _)| self.drag.is_none_or(|drag| drag.win != *window))
                .collect()
        } else {
            Vec::new()
        };
        let veil = (self.cfg.dim_strength * 255.0).round() as u8;
        // A window of a workspace just hidden is still on screen until the switch parks it: its
        // veil, left there to fade, would darken the new workspace.
        let wm = &self.wm;
        let shown = |w: Win| {
            wm.windows
                .get(&w.id())
                .is_some_and(|st| !st.minimized && wm.is_ws_visible(st.ws))
        };
        self.dimmer.update(&targets, veil, shown);
        self.anim.veils = self.dimmer.veils();
    }

    /// Border colour and corner shape from the config.
    pub(super) fn decorate(&mut self, window: Win, active: bool) {
        if !window.exists() {
            return;
        }
        let color = self.border_color_for(active);
        if let BorderColor::Rgb(rgb) = color {
            self.borders.colors.insert(window, rgb);
        }
        win::set_border_color(window, color);
        // Windows' own open / close fade would play after Wixen-Shell's animation.
        win::set_transitions_disabled(window, true);
        if self.cfg.corners.is_some() || self.ring_on() || self.borders.square.contains(&window) {
            win::set_corner_preference(window, self.corner_preference(window));
        }
        recovery::decorated(window);
    }

    /// DWM corner preference of `window`: 1 = square, 2 = round, 3 = small round, 0 = Windows'.
    fn corner_preference(&self, window: Win) -> u32 {
        if self.borders.square.contains(&window) {
            return 1;
        }
        match self.cfg.corners {
            Some(Corners::Square) => 1,
            Some(Corners::Round) => 2,
            Some(Corners::Small) => 3,
            // The ring's corners need to know the window's: Windows 11's usual ones.
            None if self.ring_on() => 2,
            None => 0,
        }
    }

    fn ring_on(&self) -> bool {
        self.cfg.active_border_size > 1
    }

    /// The window to ring and how: the focused one, not in the overview, nor minimized,
    /// maximized or fullscreen.
    pub(super) fn ring_request(&self) -> Option<(Win, ring::Style)> {
        let window = self
            .wm
            .focused
            .filter(|_| self.ring_on() && overview::monitor().is_none())
            .filter(|id| {
                self.wm
                    .windows
                    .get(id)
                    .is_some_and(|st| !st.minimized && self.wm.is_ws_visible(st.ws))
            })
            .map(Win::from_id)
            .filter(|w| !self.borders.square.contains(w) && w.is_visible() && !w.is_maximized() && !w.is_cloaked())?;
        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(window.hwnd()) }.max(96) as i32;
        let radius = match self.cfg.corners {
            Some(Corners::Square) => 0,
            Some(Corners::Small) => 4,
            Some(Corners::Round) | None => 8,
        };
        let style = ring::Style {
            color: self.cfg.active_border.unwrap_or(self.cfg.bar.accent),
            thickness: self.cfg.active_border_size * dpi / 96,
            radius: radius * dpi / 96,
        };
        Some((window, style))
    }

    /// Ring the focused window when no animation runs (during one, `frame` places it).
    pub(super) fn update_ring(&mut self) {
        if self.anim.active() {
            return;
        }
        let request = self.ring_request();
        self.borders.ring_moving = place_ring(&mut self.borders.ring, request, &self.anim);
    }

    /// The animation's next frame, the ring moving with the image of its window.
    pub(super) fn anim_frame(&mut self) {
        let request = self.ring_request();
        let borders = &mut self.borders;
        self.anim
            .frame(|anim| borders.ring_moving = place_ring(&mut borders.ring, request, anim));
    }

    /// Square corners and no border for the windows entering fullscreen, their usual ones back on
    /// leaving it.
    pub(super) fn update_fullscreen_corners(&mut self) {
        let square: HashSet<Win> = self
            .wm
            .workspaces
            .values()
            .filter_map(|ws| ws.fullscreen)
            .map(Win::from_id)
            .collect();
        if square == self.borders.square {
            return;
        }
        let changed: Vec<Win> = square.symmetric_difference(&self.borders.square).copied().collect();
        self.borders.square = square;
        for window in changed.into_iter().filter(|w| w.exists()) {
            win::set_corner_preference(window, self.corner_preference(window));
            recovery::decorated(window);
            self.fade_border(window, self.borders.focus == Some(window));
        }
    }

    /// Repaint borders when the focused window changed.
    pub(super) fn update_borders(&mut self) {
        let focused = self.wm.focused.map(Win::from_id);
        if focused == self.borders.focus {
            return;
        }
        self.raise_floating();
        if let Some(previous) = self.borders.focus.filter(|w| self.wm.is_managed(w.id())) {
            self.fade_border(previous, false);
        }
        if let Some(window) = focused {
            self.fade_border(window, true);
        }
        self.borders.focus = focused;
        self.borders.recolor_at = focused.map(|_| Instant::now() + RECOLOR_DELAY);
        if focused.is_some() && self.borders.recolor_timer == 0 {
            // SAFETY: a thread timer without callback; its messages only wake the loop.
            self.borders.recolor_timer = unsafe { SetTimer(None, 0, RECOLOR_DELAY.as_millis() as u32, None) };
        }
        self.refresh_dims();
    }

    /// Set the focused window's border colour again once `RECOLOR_DELAY` is over (its own
    /// colour, set on its activation, would stay otherwise).
    pub(super) fn check_border_recolor(&mut self) {
        let Some(at) = self.borders.recolor_at else {
            stop_timer(&mut self.borders.recolor_timer);
            return;
        };
        if Instant::now() < at {
            return;
        }
        self.borders.recolor_at = None;
        stop_timer(&mut self.borders.recolor_timer);
        let Some(window) = self.borders.focus.filter(|w| w.exists() && self.wm.is_managed(w.id())) else {
            return;
        };
        // A fade still running sets it with each frame.
        if self.borders.fades.iter().any(|f| f.window == window) {
            return;
        }
        let color = if self.borders.square.contains(&window) {
            BorderColor::Hidden
        } else {
            self.border_color_for(true)
        };
        win::set_border_color(window, color);
    }
}
