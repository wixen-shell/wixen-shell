//! Window borders (colour fades between active and inactive) and dimming of inactive windows.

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
    /// The thicker border drawn around the focused window (`general:border_size`).
    pub(super) ring: ring::Ring,
    /// It is sliding or fading in (frames to draw).
    pub(super) ring_moving: bool,
}

/// A border changing colour (`animation = border`).
pub(super) struct BorderFade {
    window: Win,
    from: u32,
    to: u32,
    start: Instant,
}

/// Ring `request` (window, style): where the overlay draws it during an animation, above that
/// overlay; otherwise around the real window. Returns true while the ring moves by itself.
fn place_ring(ring: &mut ring::Ring, request: Option<(Win, ring::Style)>, anim: &Animator, spec: AnimSpec) -> bool {
    let Some((window, style)) = request else {
        return ring.update(None, ring::Style::default(), spec);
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
    ring.update(Some(target), style, spec)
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
    pub(super) fn border_color_for(&self, active: bool) -> BorderColor {
        if !self.cfg.border {
            return BorderColor::Hidden;
        }
        let configured = if active {
            self.cfg.active_border
        } else {
            self.cfg.inactive_border
        };
        match configured {
            Some(rgb) => BorderColor::Rgb(rgb),
            None => BorderColor::Default,
        }
    }

    /// Fade the border of `window` towards its active/inactive colour (`animation = border`).
    pub(super) fn fade_border(&mut self, window: Win, active: bool) {
        let target = if self.borders.square.contains(&window) {
            BorderColor::Hidden
        } else {
            self.border_color_for(active)
        };
        self.borders.fades.retain(|fade| fade.window != window);
        let (BorderColor::Rgb(to), true) = (&target, self.cfg.border_anim.enabled) else {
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
        let spec = self.cfg.border_anim;
        let colors = &mut self.borders.colors;
        self.borders.fades.retain(|fade| {
            let (progress, done) = spec.progress(fade.start.elapsed().as_secs_f64() * 1000.0);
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

    /// Inactive, visible managed windows to darken (`decoration:dim_inactive`).
    pub(super) fn refresh_dims(&mut self) {
        let targets: Vec<(Win, Rect)> = if self.cfg.dim_inactive && self.cfg.dim_strength > 0.0 {
            self.wm
                .windows
                .iter()
                .filter(|(id, st)| Some(**id) != self.wm.focused && !st.minimized && self.wm.is_ws_visible(st.ws))
                .filter_map(|(id, _)| Some((Win::from_id(*id), self.wm.last_rect(*id)?)))
                .filter(|(window, _)| self.drag.is_none_or(|drag| drag.win != *window))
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
        self.cfg.border && self.cfg.border_size > 1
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
            thickness: self.cfg.border_size * dpi / 96,
            radius: radius * dpi / 96,
            blur: if self.cfg.border_blur {
                self.cfg.border_blur_min_path
            } else {
                0.0
            },
        };
        Some((window, style))
    }

    /// Ring the focused window when no animation runs (during one, `frame` places it).
    pub(super) fn update_ring(&mut self) {
        if self.anim.active() {
            return;
        }
        let request = self.ring_request();
        self.borders.ring_moving = place_ring(&mut self.borders.ring, request, &self.anim, self.cfg.border_anim);
    }

    /// The animation's next frame, the ring moving with the image of its window.
    pub(super) fn anim_frame(&mut self) {
        let request = self.ring_request();
        let spec = self.cfg.border_anim;
        let borders = &mut self.borders;
        self.anim
            .frame(|anim| borders.ring_moving = place_ring(&mut borders.ring, request, anim, spec));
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
        self.refresh_dims();
    }
}
