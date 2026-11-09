//! Drives layout transitions through per-monitor thumbnail overlays.
//!
//! `start` covers the affected monitors with an exact image of the current screen,
//! then lets the caller move the real windows (once, hidden), then animates the images.
//! A new `start` while running retargets from the currently displayed positions.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use anyhow::Result;
use hypr_core::anim::AnimSpec;
use hypr_core::geom::Rect;

use super::{wait_vblank, ThumbOverlay};
use crate::win::{enum_windows, is_shell_class, Win};

pub struct Move {
    pub win: Win,
    /// Window rects (screen coordinates, including invisible borders).
    pub from: Rect,
    pub to: Rect,
}

pub struct Animator {
    overlays: Vec<ThumbOverlay>,
    scenes: Vec<Vec<(Win, Rect)>>,
    items: HashMap<Win, (Rect, Rect)>,
    pub spec: AnimSpec,
    /// Window dragged by the user: drawn at its real, current position every frame.
    pub live: Option<Win>,
    /// Where the live window was drawn when it was grabbed: it morphs from there to its real
    /// rect over one animation (shrink on grab), while following the cursor.
    pub live_from: Option<(Rect, Instant)>,
    start: Instant,
    active: bool,
}

impl Animator {
    pub fn new(areas: &[Rect], spec: AnimSpec) -> Result<Self> {
        let mut a = Self {
            overlays: Vec::new(),
            scenes: Vec::new(),
            items: HashMap::new(),
            spec,
            live: None,
            live_from: None,
            start: Instant::now(),
            active: false,
        };
        a.set_areas(areas)?;
        Ok(a)
    }

    pub fn set_areas(&mut self, areas: &[Rect]) -> Result<()> {
        self.finish_now();
        self.overlays.clear();
        for r in areas {
            self.overlays.push(ThumbOverlay::new(*r)?);
        }
        self.scenes = vec![Vec::new(); areas.len()];
        Ok(())
    }

    pub fn overlay_wins(&self) -> Vec<Win> {
        self.overlays.iter().map(|o| o.hwnd()).collect()
    }

    pub fn active(&self) -> bool {
        self.active
    }

    fn progress(&self) -> (f64, bool) {
        self.spec.progress(self.start.elapsed().as_secs_f64() * 1000.0)
    }

    /// Where `w` is currently drawn if it is being animated.
    pub fn displayed(&self, w: Win) -> Option<Rect> {
        if !self.active {
            return None;
        }
        let (f, t) = self.items.get(&w)?;
        Some(Rect::lerp(f, t, self.progress().0))
    }

    pub fn start(&mut self, moves: Vec<Move>, hidden: &HashSet<Win>, commit: impl FnOnce()) -> Result<()> {
        let mut items = HashMap::new();
        if self.active {
            let e = self.progress().0;
            for (w, (f, t)) in &self.items {
                if !hidden.contains(w) {
                    items.insert(*w, (Rect::lerp(f, t, e), *t));
                }
            }
        }
        for m in moves {
            items.insert(m.win, (m.from, m.to));
        }
        self.items = items;

        let excluded: HashSet<Win> = self.overlay_wins().into_iter().collect();
        let z: Vec<Win> = enum_windows()
            .into_iter()
            .rev()
            .filter(|w| !excluded.contains(w) && w.is_drawable() && !is_shell_class(&w.class()))
            .collect();
        let hidden_rects: Vec<Rect> = hidden.iter().map(|w| w.window_rect()).collect();
        let mut any = false;
        for (i, ov) in self.overlays.iter_mut().enumerate() {
            let area = ov.area();
            let mut moving = false;
            // Hidden (parked) windows stay in the scene only if they animate out (workspace slide).
            let scene: Vec<(Win, Rect)> = z
                .iter()
                .filter(|w| !hidden.contains(w) || self.items.contains_key(w))
                .filter_map(|w| match self.items.get(w) {
                    Some((f, t)) => (f.intersects(&area) || t.intersects(&area)).then(|| {
                        moving = true;
                        (*w, *f)
                    }),
                    None => {
                        let r = w.window_rect();
                        r.intersects(&area).then_some((*w, r))
                    }
                })
                .collect();
            let affected = ov.is_visible() || moving || hidden_rects.iter().any(|r| r.intersects(&area));
            if affected {
                ov.begin(&scene)?;
                ov.show();
                any = true;
            }
            self.scenes[i] = scene;
        }
        if any {
            wait_vblank();
        }
        commit();
        self.start = Instant::now();
        self.active = any;
        if !any {
            self.items.clear();
        }
        Ok(())
    }

    /// Render one frame (blocks until the next composition).
    pub fn frame(&mut self) {
        if !self.active {
            return;
        }
        let (e, done) = self.progress();
        for (i, ov) in self.overlays.iter_mut().enumerate() {
            if !ov.is_visible() {
                continue;
            }
            for (j, (w, r)) in self.scenes[i].iter().enumerate() {
                let rect = if self.live == Some(*w) {
                    let real = w.window_rect();
                    match self.live_from {
                        Some((from, t0)) => {
                            let (le, ldone) = self.spec.progress(t0.elapsed().as_secs_f64() * 1000.0);
                            if ldone {
                                real
                            } else {
                                Rect::lerp(&from, &real, le)
                            }
                        }
                        None => real,
                    }
                } else {
                    self.items.get(w).map(|(f, t)| Rect::lerp(f, t, e)).unwrap_or(*r)
                };
                ov.set(j, rect, 255);
            }
        }
        wait_vblank();
        if done {
            // One extra composition so late repaints land before we reveal the real windows.
            wait_vblank();
            self.finish_now();
        }
    }

    /// Put visible overlays back on top (activating an always-on-top window can pass above them).
    pub fn raise(&mut self) {
        for ov in &mut self.overlays {
            if ov.is_visible() {
                ov.raise();
            }
        }
    }

    pub fn finish_now(&mut self) {
        for ov in &mut self.overlays {
            ov.hide();
            ov.end();
        }
        self.items.clear();
        self.active = false;
    }
}
