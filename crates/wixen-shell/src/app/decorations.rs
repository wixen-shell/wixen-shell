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
}

/// A border fading to the accent colour (`general:active_border` from 1).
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
    /// Windows' border colour for `window`: the accent one on the focused window from
    /// `active_border = 1` (above 1, inside Wixen-Shell's thicker border), the inactive one else.
    /// None in fullscreen.
    fn border_color_for(&self, window: Win, active: bool) -> BorderColor {
        if self.borders.square.contains(&window) {
            return BorderColor::Hidden;
        }
        let configured = if active && self.cfg.active_border_size >= 1 {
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
        let target = self.border_color_for(window, active);
        self.borders.fades.retain(|fade| fade.window != window);
        let (BorderColor::Rgb(to), true) = (&target, active && self.cfg.active_border_size >= 1) else {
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

    /// Monitors that dim behind their floating (or pinned) windows
    /// (`decoration:dim_behind_floating`): those whose last focused window is one, still shown
    /// there (its workspace without a fullscreen window), the focus on it or gone elsewhere since.
    /// A dialog counts as the window it belongs to: over a tiled one, nothing dims. Nor behind
    /// small windows (`decoration:dim_floating_min_size`): one large enough is needed among those
    /// shown there, focused or not.
    fn floating_focus_monitors(&mut self) -> HashSet<usize> {
        let monitor_of = |id| {
            self.wm
                .windows
                .get(&id)
                .and_then(|st| self.wm.workspaces.get(&st.ws))
                .map(|ws| ws.monitor)
        };
        let owner = |id| Win::from_id(id).owner().map(Win::id);
        let focused = self
            .wm
            .focused
            .map(|id| dialog_root(id, owner, |id| self.wm.is_managed(id)));
        if let Some((id, m)) = focused.and_then(|id| Some((id, monitor_of(id)?))) {
            self.last_focus.insert(m, id);
        }
        let floats_on = |id: u64, m: usize| {
            self.wm.windows.get(&id).is_some_and(|st| {
                st.floating
                    && !st.minimized
                    && self.wm.is_ws_visible(st.ws)
                    && self
                        .wm
                        .workspaces
                        .get(&st.ws)
                        .is_some_and(|ws| ws.monitor == m && ws.fullscreen.is_none())
                    // (A dialog.)
                    && owner(id).is_none()
            })
        };
        let large = |id: u64, monitor: Rect| {
            self.counted_frame(id)
                .is_none_or(|frame| takes(frame, monitor, self.cfg.dim_floating_min_size))
        };
        self.last_focus
            .iter()
            .filter(|(&m, id)| {
                floats_on(**id, m)
                    && self.wm.monitors.get(m).is_some_and(|monitor| {
                        let mut ids = self.wm.windows.keys();
                        ids.any(|&id| floats_on(id, m) && large(id, monitor.full))
                    })
            })
            .map(|(&m, _)| m)
            .collect()
    }

    /// The frame floating window `id` counts for: its own, or the one it has now while Windows
    /// resizes it. None: over the whole workspace (`focus`).
    fn counted_frame(&self, id: u64) -> Option<Rect> {
        let resized = self
            .drag
            .filter(|drag| drag.win.id() == id)
            .and_then(|drag| mouse::native_resize(&drag, drag.win.frame_rect()));
        let st = self.wm.windows.get(&id)?;
        // (Asked to be smaller than its minimum size, it stays at that size.)
        let (w, h) = self.wm.min_size(id).unwrap_or((0, 0));
        let own = Rect {
            w: st.float_rect.w.max(w),
            h: st.float_rect.h.max(h),
            ..st.float_rect
        };
        resized.or((!st.zoomed).then_some(own))
    }

    /// How `decoration:dim_behind_floating` veils a monitor (the view of an application's windows
    /// too, `ui::peek`).
    pub(super) fn floating_look(&self) -> dim::VeilLook {
        dim::VeilLook::new(
            self.cfg.dim_floating_strength,
            if self.cfg.dim_blur { self.cfg.dim_blur_size } else { 0 },
        )
    }

    /// Monitors to veil behind their floating windows: those that dim, if they show tiles.
    fn monitors_to_veil(&mut self) -> HashSet<usize> {
        if !self.cfg.dim_behind_floating || self.floating_look() == dim::VeilLook::default() {
            return HashSet::new();
        }
        let mut behind = self.floating_focus_monitors();
        behind.retain(|m| self.wm.windows.keys().any(|id| self.tiled_on(*id, *m)));
        behind
    }

    /// A floating window is being resized with the mouse: the veil behind it goes, or comes back,
    /// as soon as it passes `decoration:dim_floating_min_size`, not once the button is released.
    pub(super) fn follow_float_resize(&mut self) {
        if self.monitors_to_veil() != self.dimmer.monitors() {
            self.refresh_dims();
        }
    }

    /// `id` is a tiled window of `monitor`, on any of its workspaces.
    fn tile_of(&self, id: u64, monitor: usize) -> bool {
        self.wm.windows.get(&id).is_some_and(|st| {
            !st.floating && !st.minimized && self.wm.workspaces.get(&st.ws).is_some_and(|ws| ws.monitor == monitor)
        })
    }

    /// `id` is a tiled window shown on `monitor`.
    fn tiled_on(&self, id: u64, monitor: usize) -> bool {
        self.tile_of(id, monitor) && self.wm.windows.get(&id).is_some_and(|st| self.wm.is_ws_visible(st.ws))
    }

    /// Veil the monitors that dim behind their floating windows (`decoration:dim_behind_floating`),
    /// and the other inactive windows (`decoration:dim_inactive`).
    pub(super) fn refresh_dims(&mut self) {
        let inactive = dim::VeilLook::new(self.cfg.dim_strength, 0);
        let floating = self.floating_look();
        let behind = self.monitors_to_veil();
        let held = |w: Win| self.drag.is_some_and(|drag| drag.win == w);
        let mut targets: Vec<dim::Target> = Vec::new();
        if !behind.is_empty() {
            let order = win::enum_windows();
            targets.extend(behind.iter().filter_map(|&m| {
                Some(dim::Target {
                    on: dim::On::Monitor(m),
                    // The tiles of its hidden workspaces too: they slide under it in a switch.
                    above: *order.iter().find(|w| self.tile_of(w.id(), m) && !held(**w))?,
                    rect: self.wm.monitors.get(m)?.full,
                    corners: 1,
                    look: floating,
                })
            }));
        }
        if self.cfg.dim_inactive && inactive.dark > 0 {
            targets.extend(
                self.wm
                    .windows
                    .iter()
                    .filter(|(id, st)| {
                        Some(**id) != self.wm.focused
                            && !st.minimized
                            && self.wm.is_ws_visible(st.ws)
                            // (Dark already.)
                            && !behind.iter().any(|m| self.tiled_on(**id, *m))
                    })
                    .filter_map(|(id, _)| {
                        let window = Win::from_id(*id);
                        Some(dim::Target {
                            on: dim::On::Window(window),
                            above: window,
                            rect: self.wm.last_rect(*id)?,
                            corners: self.corner_preference(window),
                            look: inactive,
                        })
                    })
                    .filter(|t| !held(t.above)),
            );
        }
        // A window of a workspace just hidden is still on screen until the switch parks it: its
        // veil, left there to fade, would darken the new workspace.
        let wm = &self.wm;
        let shown = |w: Win| {
            wm.windows
                .get(&w.id())
                .is_some_and(|st| !st.minimized && wm.is_ws_visible(st.ws))
        };
        self.dimmer.update(&targets, shown);
        self.share_veils();
    }

    /// Give the animations the veils as they are now, to draw them.
    pub(super) fn share_veils(&mut self) {
        self.anim.veils.clear();
        self.anim.monitor_veils.clear();
        for (on, veil, opacity) in self.dimmer.veils() {
            match on {
                dim::On::Window(w) => {
                    self.anim.veils.insert(w, (veil, opacity));
                }
                dim::On::Monitor(_) => {
                    self.anim.monitor_veils.insert(veil, opacity);
                }
            }
        }
    }

    /// Border colour and corner shape from the config.
    pub(super) fn decorate(&mut self, window: Win, active: bool) {
        if !window.exists() {
            return;
        }
        let color = self.border_color_for(window, active);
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

    /// Wixen-Shell draws around the focused window: its thicker border, a glow, or both.
    fn ring_on(&self) -> bool {
        self.cfg.active_border_size > 1 || self.cfg.active_border_glow > 0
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
        // At 1, the border is Windows' own.
        let thickness = Some(self.cfg.active_border_size).filter(|t| *t > 1).unwrap_or(0);
        let style = ring::Style {
            color: self.cfg.active_border.unwrap_or(self.cfg.bar.accent),
            thickness: thickness * dpi / 96,
            radius: radius * dpi / 96,
            glow: self.cfg.active_border_glow * dpi / 96,
        };
        Some((window, style))
    }

    /// Ring the focused window when no animation runs (during one, `frame` places it).
    pub(super) fn update_ring(&mut self) {
        if self.anim.shown() {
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

    /// Set the focused window's border colour again. Some applications set their own each time they
    /// are activated, also when the focus only went to the lock screen or the launcher and came back:
    /// no other window had it, so `update_borders` has nothing to do. (Windows does not tell which
    /// colour a border has.)
    pub(super) fn recolor_focused(&self) {
        let Some(window) = self.borders.focus.filter(|w| self.wm.is_managed(w.id())) else {
            return;
        };
        // (A fade still running sets it with each frame.)
        if self.borders.fades.iter().all(|fade| fade.window != window) {
            win::set_border_color(window, self.border_color_for(window, true));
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

/// `rect` takes at least `percent` % of `monitor`.
fn takes(rect: Rect, monitor: Rect, percent: i32) -> bool {
    rect.area() * 100 >= monitor.area() * percent as i64
}

/// The window at the top of `id`'s owners among the managed ones: itself if it is no dialog.
fn dialog_root(id: u64, owner: impl Fn(u64) -> Option<u64>, managed: impl Fn(u64) -> bool) -> u64 {
    std::iter::successors(Some(id), |id| owner(*id))
        .filter(|id| managed(*id))
        .last()
        .unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_floating_window_dims_nothing() {
        let monitor = Rect::new(-1920, 0, 1920, 1080);
        // A Teams call made small, then a window of a fifth of the monitor.
        let (call, window) = (Rect::new(-236, 652, 206, 314), Rect::new(-1000, 100, 800, 540));
        assert!(!takes(call, monitor, 10));
        assert!(takes(window, monitor, 10) && !takes(window, monitor, 25));
        assert!(takes(call, monitor, 0));
    }

    #[test]
    fn a_dialog_counts_as_its_top_managed_owner() {
        // 4 (dialog) -> 3 (not managed) -> 2 (application window); 6 -> 5 (not managed).
        let owner = |id| match id {
            4 => Some(3),
            3 => Some(2),
            6 => Some(5),
            _ => None,
        };
        let root = |id| dialog_root(id, owner, |id| id != 3 && id != 5);
        assert_eq!(root(4), 2);
        assert_eq!(root(2), 2);
        assert_eq!(root(6), 6);
    }
}
