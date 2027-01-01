//! Drives layout transitions through per-monitor thumbnail overlays.
//!
//! `start` covers the affected monitors with an exact image of the current screen,
//! then lets the caller move the real windows (once, hidden), then animates the images.
//! A new `start` while running retargets from the currently displayed positions.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::Result;
use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, WS_EX_TOPMOST};
use wixen_core::anim::AnimSpec;
use wixen_core::geom::Rect;

use super::thumb::{no_image, Over};
use super::{ghost, wait_vblank, ThumbOverlay};
use crate::sys::veil;
use crate::sys::win::{close_window, enum_windows, is_shell_class, set_carried, Win};

pub struct Move {
    pub win: Win,
    /// Window rects (screen coordinates, including invisible borders).
    pub from: Rect,
    pub to: Rect,
    /// Opacity at the start / end (fade in on open, out on close).
    pub alpha: (u8, u8),
    /// Horizontal offset of a virtual target (`to` moved by it) the image heads for instead: it
    /// leaves its monitor on that side and comes in at `to` from the other (workspace rotation).
    pub wrap: i32,
    /// Its own animation, when not that of the change (`Animator::spec`): a window popping out. Those that
    /// take its place have the latter.
    pub spec: Option<AnimSpec>,
    /// Drawn on the monitor of this area only: a column of the `scrolling` mode goes past its edge.
    pub within: Option<Rect>,
}

impl Move {
    pub fn new(win: Win, from: Rect, to: Rect) -> Self {
        Self {
            win,
            from,
            to,
            alpha: (255, 255),
            wrap: 0,
            spec: None,
            within: None,
        }
    }
}

/// One animated window. Each has its own clock and curve: a change elsewhere (another window
/// opening, a second keypress) does not restart or re-time the windows already on their way.
#[derive(Clone, Copy)]
struct Item {
    from: Rect,
    to: Rect,
    af: u8,
    at: u8,
    start: Instant,
    spec: AnimSpec,
    /// The real window is moved to `to` (not parked, not closing): wait for it before revealing.
    settle: bool,
    /// See `Move::wrap`.
    wrap: i32,
    /// See `Move::within`.
    within: Option<Rect>,
}

impl Item {
    /// Whether the overlay covering `area` draws it.
    fn on(&self, area: Rect) -> bool {
        self.within.is_none_or(|m| m.intersects(&area)) && (self.from.intersects(&area) || self.to.intersects(&area))
    }

    /// Its window was not shown until now: it fades in, or is at its place at once.
    fn appears(&self) -> bool {
        self.af == 0 || self.from == self.to
    }

    /// (eased progress, finished) at time `t`.
    fn progress(&self, t: Instant) -> (f64, bool) {
        self.spec
            .progress(t.saturating_duration_since(self.start).as_secs_f64() * 1000.0)
    }

    /// Rect and opacity at time `t` (a wrapping image: its copy coming in at `to`).
    fn at(&self, t: Instant) -> (Rect, u8) {
        let e = self.progress(t).0;
        let virtual_to = self.to.translate(self.wrap, 0);
        let r = Rect::lerp(&self.from, &virtual_to, e).translate(-self.wrap, 0);
        (r, lerp_alpha(self.af, self.at, e))
    }

    /// As `at`, for the overlay covering `area`: a wrapping image is drawn there by whichever of
    /// its two copies (leaving, coming in) is over that area.
    fn at_on(&self, t: Instant, area: Rect) -> (Rect, u8) {
        let (r, a) = self.at(t);
        let leaving = r.translate(self.wrap, 0);
        if self.wrap != 0 && leaving.intersection(&area).area() > r.intersection(&area).area() {
            return (leaving, a);
        }
        (r, a)
    }
}

/// Put the windows of `hint` in its order (bottom to top) among the places they hold in `z_order`.
fn restack(z_order: &mut [Win], hint: &[Win]) {
    let slots: Vec<usize> = (0..z_order.len()).filter(|i| hint.contains(&z_order[*i])).collect();
    let wins: Vec<Win> = hint.iter().filter(|w| z_order.contains(w)).copied().collect();
    for (i, w) in slots.into_iter().zip(wins) {
        z_order[i] = w;
    }
}

/// The existing windows of `order` (bottom to top) are in that order in the real z-order.
fn in_order(order: &[Win]) -> bool {
    let mut z: Vec<Win> = enum_windows().into_iter().filter(|w| order.contains(w)).collect();
    z.reverse();
    let want: Vec<Win> = order.iter().copied().filter(|w| w.exists()).collect();
    z == want
}

fn lerp_alpha(a: u8, b: u8, e: f64) -> u8 {
    (a as f64 + (b as f64 - a as f64) * e).round().clamp(0.0, 255.0) as u8
}

/// How long the picture from before of a window that changed size takes to fade out: see
/// `Animator::frozen_for`.
const THAW: Duration = Duration::from_millis(100);

/// Opacity at `t` of such a picture, shown whole until `until`.
fn frozen_alpha(until: Instant, t: Instant) -> u8 {
    let thawing = t.saturating_duration_since(until);
    lerp_alpha(255, 0, thawing.as_secs_f64() / THAW.as_secs_f64())
}

/// After a close animation, how long the overlay may wait for the window to really go away. Some
/// apps take a while (Files, WinUI: ~0.5 s); one asking "save changes?" shows a modal dialog,
/// which ends the wait at once (its window is disabled) and the window simply reappears.
const CLOSE_HOLD: Duration = Duration::from_millis(2000);

pub struct Animator {
    /// One per monitor, then a transparent one over them all, for the windows `carried`.
    overlays: Vec<ThumbOverlay>,
    scenes: Vec<Vec<(Win, Rect)>>,
    items: HashMap<Win, Item>,
    /// Windows changing size -> their picture from before (part of a ghost window), and until when
    /// it is shown whole: see `frozen_for`.
    frozen: HashMap<Win, ((Win, Rect), Instant)>,
    /// The ghost windows holding those pictures.
    pictures: Vec<Win>,
    /// Windows whose animation starts with the next image.
    starting: Vec<Win>,
    pub spec: AnimSpec,
    /// `animations:resized`: a window that changes size is stretched on the way. (Not its picture from
    /// before.)
    pub zoom: bool,
    /// `animations:resized_hold`: such a window has holes until its application has drawn it again:
    /// how long its picture from before is shown instead, then fades out.
    /// shortcut: no way to know when it is drawn again; a slower application still shows its holes.
    pub frozen_for: Duration,
    /// Windows dragged by the user (one, or a whole workspace): drawn at their real, current
    /// position every frame.
    pub live: Vec<Win>,
    /// The live windows are being moved (not resized): shown above the dock and the bar too.
    pub carried: bool,
    /// Where the live windows were drawn when grabbed: they morph from there to their real rect
    /// over one animation (shrink on grab), while following the cursor.
    pub live_from: Option<(HashMap<Win, Rect>, Instant)>,
    /// Window rects last asked of the live windows: drawn there instead of where a window is
    /// when it refuses that size (a browser in fullscreen stays on its monitor until dropped).
    pub live_asked: HashMap<Win, Rect>,
    /// `keep`: the live windows are in every overlay until `manual_end`, a new session included
    /// (the neighbours of a dragged window filling its place).
    keep_live: bool,
    /// Windows to send WM_CLOSE to when the current animation ends (close animation).
    pub close_at_end: Vec<Win>,
    hold: Vec<Win>,
    hold_until: Option<Instant>,
    /// Dim veils (`decoration:dim_inactive`): target window -> (its veil window, drawn above it,
    /// the veil's opacity now: DWM thumbnails ignore a layered window's own alpha).
    pub veils: HashMap<Win, (Win, u8)>,
    /// Veils over a whole monitor (`decoration:dim_behind_floating`), drawn as the windows they are,
    /// at their place among the others: veil window -> its opacity now.
    pub monitor_veils: HashMap<Win, u8>,
    /// Manual (live) mode: rects are set directly (resize drag) and the overlay stays up.
    manual: bool,
    /// When manual mode ended: keep showing a moment so the apps repaint at their final size.
    manual_release: Option<Instant>,
    active: bool,
    /// Frame pacing of the current animation (logged at its end): last sample time, then of each
    /// step its length and how long Windows' composition was waited for in it (ms).
    last_frame: Option<Instant>,
    steps: Vec<(f32, f32)>,
    pub waited: f32,
    /// Time (ms) its parts took before that.
    pub spent: [(&'static str, f32); 3],
    /// Animation over: until when to wait for the real windows to reach their slot.
    settle_until: Option<Instant>,
    /// Windows made always-on-top under the last frame (`wait_topmost`).
    topmost_wait: Vec<Win>,
    /// Until the animation is over: the order (bottom to top) the floating windows have at its end,
    /// above the normal ones. The real ones may not have it yet (one just opened, `cyclefloating`).
    pub order_hint: Vec<Win>,
    /// Bottom to top: at the end, the images stay until the real windows are in that order
    /// (asynchronous SetWindowPos; the old order would flash).
    pub order_wait: Vec<Win>,
    /// Veiled windows (`sys::veil`) to unveil once the overlay covering them has been on screen
    /// for that many more frames.
    unveil: Vec<(Win, u8)>,
    /// What the overlays cover once the next transition is over (see `grow`).
    areas_after: Vec<Rect>,
    /// The screen was no longer as the overlays show it the last time `outdated` looked.
    differed: bool,
}

/// How long the images may wait at the end for the real windows to take their size.
const SETTLE_MAX: Duration = Duration::from_millis(150);

/// What `Animator::start` needs to know about the screen before building the overlays.
struct Scan {
    /// Windows the overlays may draw, bottom to top.
    z_order: Vec<Win>,
    /// Where the hidden (parked) windows are.
    hidden_rects: Vec<Rect>,
    /// Where the windows starting to move really are now.
    real_rects: Vec<Rect>,
}

/// Outcome of building the overlays of a transition.
struct PreparedOverlays {
    /// At least one overlay shows: there is something to animate.
    any_shown: bool,
    /// At least one overlay was hidden until now.
    newly_shown: bool,
}

/// Log how long a slow `Animator::start` took, step by step.
fn log_slow_start(n_moves: usize, t_scan: Duration, t_prep: Duration, t_wait: Duration, total: Duration) {
    if total > Duration::from_millis(8) {
        tracing::debug!(
            "anim start: {n_moves} moves, scan {:.1} ms, overlays {:.1} ms, wait {:.1} ms, total {:.1} ms",
            t_scan.as_secs_f32() * 1000.0,
            (t_prep - t_scan).as_secs_f32() * 1000.0,
            (t_wait - t_prep).as_secs_f32() * 1000.0,
            total.as_secs_f32() * 1000.0
        );
    }
}

/// Sums up the `steps` of an animation for the log. Late: more than one refresh (≈ the shortest
/// step), by Windows when the wait alone took more than one (it ends at the next), else by
/// Wixen-Shell.
fn pacing(steps: &[(f32, f32)]) -> String {
    let lengths = || steps.iter().map(|s| s.0);
    let mean = lengths().sum::<f32>() / steps.len() as f32;
    let (min, max) = (lengths().fold(f32::MAX, f32::min), lengths().fold(0.0, f32::max));
    let late = || steps.iter().filter(|s| s.0 > min * 1.5);
    format!(
        "{} frames, step mean {mean:.2} ms, min {min:.2}, max {max:.2}, {} late ({} by Windows), first step {:.2} ms",
        steps.len() + 1,
        late().count(),
        late().filter(|s| s.1 > min * 1.2).count(),
        steps[0].0
    )
}

impl Animator {
    pub fn new(areas: &[Rect], spec: AnimSpec) -> Result<Self> {
        let mut a = Self {
            overlays: Vec::new(),
            scenes: Vec::new(),
            items: HashMap::new(),
            frozen: HashMap::new(),
            pictures: Vec::new(),
            starting: Vec::new(),
            spec,
            zoom: false,
            frozen_for: Duration::ZERO,
            live: Vec::new(),
            carried: false,
            live_from: None,
            live_asked: HashMap::new(),
            keep_live: false,
            close_at_end: Vec::new(),
            hold: Vec::new(),
            hold_until: None,
            veils: HashMap::new(),
            monitor_veils: HashMap::new(),
            manual: false,
            manual_release: None,
            active: false,
            last_frame: None,
            steps: Vec::new(),
            waited: 0.0,
            spent: Default::default(),
            settle_until: None,
            topmost_wait: Vec::new(),
            order_hint: Vec::new(),
            order_wait: Vec::new(),
            unveil: Vec::new(),
            areas_after: Vec::new(),
            differed: false,
        };
        a.set_areas(areas)?;
        Ok(a)
    }

    pub fn set_areas(&mut self, areas: &[Rect]) -> Result<()> {
        self.finish_now();
        self.overlays.clear();
        // Before the overlays: one failing to be created leaves fewer overlays than scenes,
        // never the reverse (scenes are indexed by overlay).
        self.scenes = vec![Vec::new(); areas.len() + 1];
        for r in areas {
            self.overlays.push(ThumbOverlay::new(*r, false)?);
        }
        // (All of the screens: the dock and the bar are out of `areas`.)
        self.overlays
            .push(ThumbOverlay::new(crate::sys::monitor::everything(), true)?);
        Ok(())
    }

    /// The work areas changed, the monitors did not: until the next transition is over, the
    /// overlays cover what they did and `reach` too, then `areas`.
    pub fn grow(&mut self, reach: &[Rect], areas: Vec<Rect>) {
        if self.active {
            self.finish_now();
        }
        for (ov, r) in self.overlays.iter_mut().zip(reach) {
            ov.set_area(ov.area().union(r));
        }
        self.areas_after = areas;
    }

    /// Overlay `i` is the one of the `carried` windows, above the dock and the bar.
    fn is_top(&self, i: usize) -> bool {
        i + 1 == self.scenes.len()
    }

    /// The live windows are dropped (or no longer resized).
    pub fn let_go(&mut self) {
        // (Dropped during an animation that does not move them: still there until its end, not
        // back where they were when it started.)
        for (w, r) in self.scenes.iter_mut().flatten() {
            if self.live.contains(w) {
                *r = w.window_rect();
            }
        }
        self.live.clear();
        self.live_from = None;
        self.live_asked.clear();
        self.carried = false;
        // (The overlays under it draw them too.)
        let top = self.scenes.len() - 1;
        self.scenes[top].clear();
        if let Some(ov) = self.overlays.get_mut(top) {
            ov.hide();
            ov.end();
        }
    }

    /// The dock and the bar back above the overlays, but under the windows carried.
    fn raise_panels(&mut self) {
        let top = self.scenes.len() - 1;
        if let Some(ov) = self.overlays.get_mut(top).filter(|o| o.is_visible()) {
            ov.raise(HWND_TOPMOST);
            set_carried(Some(ov.hwnd()));
        }
        crate::ui::notify::raise();
        crate::ui::dock::raise();
        crate::ui::bar::raise();
        crate::ui::alert::raise();
    }

    pub fn overlay_wins(&self) -> Vec<Win> {
        self.overlays.iter().map(|o| o.hwnd()).collect()
    }

    /// Windows are being animated. (Not under a mere `cover`: they are in place.)
    pub fn active(&self) -> bool {
        self.active && !self.only_covers()
    }

    /// The overlays are on the screen: an animation, or a `cover`.
    pub fn shown(&self) -> bool {
        self.active
    }

    pub fn is_manual(&self) -> bool {
        self.active && self.manual
    }

    /// Enter manual mode: the overlay covers the monitors of `wins` (drawn where they are now)
    /// until `manual_end`; `manual_set` moves them instantly, with no animation.
    pub fn manual_begin(&mut self, wins: &[Win]) -> Result<()> {
        let moves: Vec<Move> = wins
            .iter()
            .map(|w| {
                let r = self.displayed(*w).unwrap_or_else(|| w.window_rect());
                Move::new(*w, r, r)
            })
            .collect();
        // (Before: `freeze`.)
        self.manual = true;
        let started = self.start(moves, &HashSet::new(), || {});
        self.manual = started.is_ok() && self.active;
        self.manual_release = None;
        started
    }

    /// Show `items` (window, rect) as they are and keep the overlay up until `manual_end`.
    pub fn manual_begin_at(&mut self, items: &[(Win, Rect)]) -> Result<()> {
        let moves: Vec<Move> = items.iter().map(|(w, r)| Move::new(*w, *r, *r)).collect();
        self.start(moves, &HashSet::new(), || {})?;
        self.manual = self.active;
        self.manual_release = None;
        Ok(())
    }

    /// Cover the place hidden window `w` is about to show at with an image of the screen, until
    /// `uncover`. Returns whether it is. A running animation covers it as well, until its end only: it is
    /// not held up.
    pub fn cover(&mut self, w: Win) -> bool {
        let r = w.window_rect();
        let still = AnimSpec {
            enabled: false,
            ..self.spec
        };
        let unseen = Move {
            alpha: (0, 0),
            spec: Some(still),
            ..Move::new(w, r, r)
        };
        let hold = self.manual || !self.active();
        // (Covered there already: nothing to draw again, unless what is under has changed.)
        let there = |it: &Item| (it.af, it.at, it.to) == (0, 0, r);
        let mut covered = self.active && self.manual == hold && self.items.get(&w).is_some_and(there);
        if std::mem::take(&mut self.differed) || !covered {
            covered = self.start(vec![unseen], &HashSet::new(), || {}).is_ok() && self.active;
            self.manual = covered && hold;
            if hold {
                self.manual_release = None;
            }
            super::MOVING.store(self.active(), Ordering::Relaxed);
        }
        // (Always on top, it showed above them.)
        if covered && w.is_visible() && w.ex_style().contains(WS_EX_TOPMOST) {
            self.raise();
        }
        covered
    }

    /// The overlays only cover the place of a window about to show (`cover`).
    fn only_covers(&self) -> bool {
        self.still() && !self.items.is_empty()
    }

    /// Nothing that the overlays show is on its way.
    fn still(&self) -> bool {
        let unseen = |it: &Item| (it.af, it.at) == (0, 0);
        self.active && self.live.is_empty() && self.manual_release.is_none() && self.items.values().all(unseen)
    }

    /// A window showed, went, moved or changed place in the pile since `cover`: the overlays no longer
    /// show the screen as it is (`cover` again does). True the second time in a row: a window that just
    /// showed may be a new one, about to be veiled or to pop in.
    pub fn outdated(&mut self) -> bool {
        let (now, none) = (Instant::now(), HashSet::new());
        let differs = self.only_covers() && {
            let scan = self.scan(&[], &none);
            (0..self.overlays.len()).any(|i| {
                let ov = &self.overlays[i];
                !self.is_top(i) && ov.is_visible() && {
                    let scene = self.scene(ov.area(), &scan.z_order, &none, now).0;
                    scene != self.scenes[i] || !ov.has(&scene, &self.over(&scene))
                }
            })
        };
        std::mem::replace(&mut self.differed, differs) && differs
    }

    /// `w` pops in now (the next `start` goes on from the cover), or never showed: the cover goes
    /// with the next frame. `keep`: the overlay is still held for something else.
    pub fn uncover(&mut self, w: Win, keep: bool) {
        self.items.remove(&w);
        self.manual &= keep;
    }

    pub fn manual_set(&mut self, rects: &[(Win, Rect)]) {
        for (w, r) in rects {
            if let Some(it) = self.items.get_mut(w) {
                it.from = *r;
                it.to = *r;
            }
        }
    }

    /// Keep the running animation's overlay up until `manual_end` (a dragged window that does
    /// not follow the cursor: its image does).
    /// Every monitor's overlay shows the live windows: their images cross from one to another.
    pub fn keep(&mut self) {
        if !self.active {
            return;
        }
        self.manual = true;
        self.manual_release = None;
        self.keep_live = true;
        let now = Instant::now();
        for i in 0..self.overlays.len() {
            let mut scene = self.scenes[i].clone();
            let missing: Vec<Win> = self
                .live
                .iter()
                .filter(|w| !scene.iter().any(|(s, _)| s == *w))
                .copied()
                .collect();
            if missing.is_empty() && self.overlays[i].is_visible() {
                continue;
            }
            scene.extend(missing.into_iter().map(|w| (w, w.window_rect())));
            if let Err(e) = self.show_scene(i, &scene, now) {
                tracing::warn!("overlay for the dragged windows: {e:#}");
                continue;
            }
            self.scenes[i] = scene;
        }
        self.raise_panels();
    }

    /// Leave manual mode; the overlay stays a moment (apps repaint at their final size).
    pub fn manual_end(&mut self) {
        self.keep_live = false;
        if self.manual {
            self.manual = false;
            self.manual_release = Some(Instant::now());
        }
    }

    /// Where `w` is currently drawn if it is being animated.
    /// `w` is in the running animation.
    pub fn animates(&self, w: Win) -> bool {
        self.active && self.items.contains_key(&w)
    }

    /// All that the running animation does is change the size of windows `of`.
    pub fn only_resizes(&self, of: impl Fn(Win) -> bool) -> bool {
        let resized =
            |it: &Item| it.settle && (it.af, it.at) == (255, 255) && (it.from.w, it.from.h) != (it.to.w, it.to.h);
        self.active && !self.items.is_empty() && self.items.iter().all(|(w, it)| of(*w) && resized(it))
    }

    pub fn displayed(&self, w: Win) -> Option<Rect> {
        if !self.active {
            return None;
        }
        Some(self.items.get(&w)?.at(Instant::now()).0)
    }

    /// Start (or retarget) the transition of `moves`: cover the affected monitors with an image of
    /// the screen, let `commit` move the real windows under it, then animate the images.
    pub fn start(&mut self, moves: Vec<Move>, hidden: &HashSet<Win>, commit: impl FnOnce()) -> Result<()> {
        let now = Instant::now();
        let n_moves = moves.len();
        // Up already, for a window about to show (`cover`): not held up by that wait.
        let covering = self.still() && moves.iter().any(|m| m.alpha != (0, 0));
        self.manual &= !(covering && self.only_covers());
        let fresh = self.retarget_items(moves, hidden, now);
        crate::ui::bar::set_drawn(self.items.keys().any(|w| crate::ui::bar::is_bar(*w)));
        self.settle_until = None;
        // Windows stops for a frame or two at the pictures. A window that appears may be on the screen
        // already, at its first place: it would stay there meanwhile, unless the overlays are there.
        let appears = fresh.iter().any(|w| self.items[w].appears());
        let others = fresh.iter().any(|w| !self.items[w].appears());
        if !appears {
            self.freeze(&fresh, now);
        }

        let scan = self.scan(&fresh, hidden);
        let t_scan = now.elapsed();
        let overlays = self.prepare_overlays(&scan, hidden, now)?;
        // (A window made always-on-top since went above them.)
        if covering {
            self.raise();
        }
        let t_prep = now.elapsed();
        if overlays.newly_shown {
            wait_vblank();
            // (Shown now, they can be composed a frame late.)
            if appears && others {
                wait_vblank();
            }
        }
        if appears && self.freeze(&fresh, now) {
            self.prepare_overlays(&scan, hidden, now)?;
            wait_vblank();
        }
        let t_wait = now.elapsed();
        commit();
        // The overlay covers the veiled windows (`sys::veil`): their veil goes as soon as it is
        // surely on screen (a layered window can be composed a frame late), so that they are
        // cloaked as briefly as possible (Firefox, seeing its window cloaked, opens another
        // one). Not an always-on-top one: activated, it can pass above the overlay again; its
        // veil goes at the end.
        if overlays.any_shown {
            for &w in &fresh {
                if veil::is_veiled(w) && !w.ex_style().contains(WS_EX_TOPMOST) {
                    self.unveil.push((w, 2));
                }
            }
        }
        let total = now.elapsed();
        log_slow_start(n_moves, t_scan, t_prep, t_wait, total);
        self.starting.extend(fresh);
        self.start_clocks(Instant::now());
        self.active = overlays.any_shown;
        super::MOVING.store(self.active, Ordering::Relaxed);
        if !overlays.any_shown {
            self.order_hint.clear();
            self.items.clear();
            self.thaw();
            for w in self.close_at_end.drain(..) {
                close_window(w);
            }
        }
        Ok(())
    }

    /// Keep the picture of the `fresh` windows about to change size, as they are `now`. Returns
    /// whether the overlays have new ones to show.
    fn freeze(&mut self, fresh: &[Win], now: Instant) -> bool {
        if self.zoom && self.frozen_for.is_zero() {
            return false;
        }
        // Resized with the mouse, a window only takes its background from it (see `true_size`).
        let by_hand = self.manual && !self.keep_live && !self.zoom;
        let until = if by_hand || self.frozen_for.is_zero() {
            now - THAW
        } else {
            now + self.frozen_for
        };
        let mut wins = Vec::new();
        for w in fresh {
            let (it, real) = (self.items[w], w.window_rect());
            let shown = !it.appears() && !w.is_minimized() && !veil::is_veiled(*w);
            if !it.settle || !shown || !by_hand && (real.w, real.h) == (it.to.w, it.to.h) {
                continue;
            }
            match self.frozen.get_mut(w) {
                // It may not be drawn again since its last change of size: that picture stays.
                Some((_, until)) if frozen_alpha(*until, now) == 255 => *until = now + self.frozen_for,
                _ => wins.push(*w),
            }
        }
        if wins.is_empty() {
            return false;
        }
        let off_screen = crate::sys::monitor::everything().right() + 200;
        let Some((picture, places)) = ghost::freeze(&wins, off_screen, 0) else {
            return false;
        };
        self.pictures.push(picture);
        let kept = places.into_iter().map(|place| ((picture, place), until));
        self.frozen.extend(wins.into_iter().zip(kept));
        // Those it replaces (closed by a message: once the overlays show the new one).
        let used: HashSet<Win> = self.frozen.values().map(|f| f.0 .0).collect();
        for replaced in self.pictures.extract_if(.., |p| !used.contains(p)) {
            close_window(replaced);
        }
        true
    }

    /// The pictures kept by `freeze` are no longer needed.
    fn thaw(&mut self) {
        self.frozen.clear();
        for picture in self.pictures.drain(..) {
            close_window(picture);
        }
    }

    /// Everything is drawn at time `t` as the real windows are: at its place, no picture kept.
    fn landed(&self, t: Instant) -> bool {
        self.items.values().all(|it| it.progress(t).1) && self.frozen.values().all(|f| frozen_alpha(f.1, t) == 0)
    }

    /// Replace the animated windows with those still on their way (unless now hidden) plus the
    /// windows of `moves`. Returns the windows whose animation (re)starts with this call: their
    /// clock starts after `commit`.
    fn retarget_items(&mut self, moves: Vec<Move>, hidden: &HashSet<Win>, now: Instant) -> Vec<Win> {
        let mut items = HashMap::new();
        if self.active {
            for (w, it) in &self.items {
                if !hidden.contains(w) {
                    items.insert(*w, *it);
                }
            }
        }
        let mut fresh = Vec::new();
        for m in moves {
            let current = items.get(&m.win).copied();
            // Already heading there: it keeps its own pace.
            if current.is_some_and(|it| it.to == m.to && it.at == m.alpha.1) {
                continue;
            }
            let item = self.new_item(&m, current, hidden, now);
            items.insert(m.win, item);
            fresh.push(m.win);
        }
        self.items = items;
        fresh
    }

    /// The animation of `m` starting at `now`, from where `current` (its running animation, if
    /// any) shows it.
    fn new_item(&self, m: &Move, current: Option<Item>, hidden: &HashSet<Win>, now: Instant) -> Item {
        // Retargeting keeps the current opacity unless the move says otherwise.
        let from_alpha = match current {
            Some(it) if m.alpha.0 == 255 => it.at(now).1,
            _ => m.alpha.0,
        };
        // (A still image of ours never moves to its place: nothing to wait for.)
        let settle = !hidden.contains(&m.win)
            && m.alpha.1 > 0
            && !self.close_at_end.contains(&m.win)
            && m.win.class() != "WixenGhost";
        Item {
            from: m.from,
            to: m.to,
            af: from_alpha,
            at: m.alpha.1,
            start: now,
            spec: m.spec.unwrap_or(self.spec),
            settle,
            wrap: m.wrap,
            within: m.within,
        }
    }

    /// The windows the overlays may draw (bottom to top) and the places they must cover.
    fn scan(&self, fresh: &[Win], hidden: &HashSet<Win>) -> Scan {
        let excluded: HashSet<Win> = self.overlay_wins().into_iter().collect();
        // A window minimizing pops out above the others (minimized, it is at the bottom; DWM
        // still has its last image). One restored under its pop-in (still minimized now) and not
        // always-on-top pops in above the normal windows only: under the floating ones, as it
        // will be once activated.
        let (restoring, minimizing): (Vec<Win>, Vec<Win>) = self
            .items
            .keys()
            .copied()
            .filter(|w| w.is_minimized())
            .partition(|w| self.items[w].at > 0 && !w.ex_style().contains(WS_EX_TOPMOST));
        let popping = |w: &Win| minimizing.contains(w) || restoring.contains(w);
        // Windows grabbed to be moved (bindm) go above the others, floating ones included, as
        // they will be once the animation is over: no jump at its end.
        let grabbed: &[Win] = if self.live_from.is_some() { &self.live } else { &[] };
        // Always-on-top windows above the others, where Wixen-Shell puts them back: an application
        // can leave a normal window above them for a while (Firefox, dropped after a move).
        let (normal, topmost): (Vec<Win>, Vec<Win>) = enum_windows()
            .into_iter()
            .rev()
            .filter(|w| !popping(w) && !grabbed.contains(w))
            .partition(|w| !w.ex_style().contains(WS_EX_TOPMOST));
        let (rising, normal): (Vec<Win>, Vec<Win>) = normal.into_iter().partition(|w| self.order_hint.contains(w));
        let mut z_order: Vec<Win> = normal
            .into_iter()
            .chain(restoring.iter().copied())
            .chain(topmost)
            .chain(rising)
            .chain(grabbed.iter().copied())
            .chain(minimizing.iter().copied())
            // (Veiled, a new window not taken in yet is not on the screen.)
            .filter(|w| self.items.contains_key(w) || !veil::hides(*w))
            .filter(|w| {
                !excluded.contains(w) && (w.is_drawable() || popping(w)) && {
                    let class = w.class();
                    // The bars are above the overlays, which show through them: drawn there too,
                    // their colour would count twice. Unless they stay under the overlays, but not
                    // while one slides: its picture would stay where it was (or blank, just
                    // uncloaked) while the bar moves.
                    let bar = class == "WixenBar" && crate::ui::bar::drawn() && crate::ui::bar::steady(w.hwnd());
                    (!is_shell_class(&class) || bar || self.monitor_veils.contains_key(w))
                        && !crate::ui::preview::is_preview(&class)
                        // (Above the overlays with the bars.)
                        && !crate::ui::panel::is_panel(&class)
                }
            })
            .collect();
        restack(&mut z_order, &self.order_hint);
        let hidden_rects: Vec<Rect> = hidden.iter().map(|w| w.window_rect()).collect();
        // Where the moving windows really are now: a window leaving a monitor (one just opened
        // where Windows put it, on another monitor) must be hidden there too until it has moved.
        let real_rects: Vec<Rect> = fresh
            .iter()
            .filter(|w| !hidden.contains(w) && !w.is_minimized())
            .map(|w| w.window_rect())
            .filter(|r| !r.is_empty())
            .collect();
        Scan {
            z_order,
            hidden_rects,
            real_rects,
        }
    }

    /// Build the scene of every overlay and show those of the monitors the transition affects.
    fn prepare_overlays(&mut self, scan: &Scan, hidden: &HashSet<Win>, now: Instant) -> Result<PreparedOverlays> {
        let mut any_shown = false;
        // An overlay that was hidden must be on screen before the real windows move under it;
        // one already showing hides them already: no need to wait for a composition.
        let mut newly_shown = false;
        for i in 0..self.overlays.len() {
            let area = self.overlays[i].area();
            let (mut scene, moving) = self.scene(area, &scan.z_order, hidden, now);
            let affected = if self.is_top(i) {
                scene.retain(|(w, _)| self.carried && self.live.contains(w));
                self.overlays[i].is_visible() || any_shown && !scene.is_empty()
            } else {
                self.overlays[i].is_visible()
                    || moving
                    || scan.hidden_rects.iter().any(|r| r.intersects(&area))
                    || scan.real_rects.iter().any(|r| r.intersects(&area))
            };
            if affected {
                newly_shown |= self.show_scene(i, &scene, now)?;
                any_shown = true;
            }
            self.scenes[i] = scene;
        }
        // The dock is not in the scenes: it stays above them, from the first frame.
        self.raise_panels();
        Ok(PreparedOverlays { any_shown, newly_shown })
    }

    /// The windows of `z_order` an overlay covering `area` draws, with their rects at `now`, and
    /// whether any of them is animated there.
    fn scene(&self, area: Rect, z_order: &[Win], hidden: &HashSet<Win>, now: Instant) -> (Vec<(Win, Rect)>, bool) {
        let mut moving = false;
        // Hidden (parked) windows stay in the scene only if they animate out (workspace slide).
        let scene: Vec<(Win, Rect)> = z_order
            .iter()
            .filter(|w| !hidden.contains(w) || self.items.contains_key(w))
            .filter_map(|w| match self.items.get(w) {
                // Dragged with `keep`: drawn on every monitor, where the cursor takes it.
                _ if self.keep_live && self.live.contains(w) => {
                    moving = true;
                    Some((*w, w.window_rect()))
                }
                // Drawn where it is now (a window still on its way is not sent back to its start).
                Some(it) => it.on(area).then(|| {
                    moving = true;
                    (*w, it.at_on(now, area).0)
                }),
                None => {
                    let r = w.window_rect();
                    r.intersects(&area).then_some((*w, r))
                }
            })
            .collect();
        (scene, moving)
    }

    /// Load `scene` into overlay `i` (windows and their veils, as shown at `now`) and show it.
    /// Returns whether the overlay was hidden until now.
    fn show_scene(&mut self, i: usize, scene: &[(Win, Rect)], now: Instant) -> Result<bool> {
        let over = self.over(scene);
        let alphas: Vec<[u8; 3]> = scene
            .iter()
            .map(|(w, _)| {
                let alpha = match self.items.get(w) {
                    _ if no_image(*w) => 0,
                    Some(it) => it.at(now).1,
                    None => self.still_opacity(*w),
                };
                self.opacities(*w, alpha, now)
            })
            .collect();
        let top = self.is_top(i);
        let ov = &mut self.overlays[i];
        ov.begin(scene, &over, &alphas)?;
        let newly_shown = !ov.is_visible();
        if newly_shown {
            // (The carried windows' goes above the bars.)
            ov.show(if top {
                HWND_TOPMOST
            } else {
                crate::ui::bar::overlays_after()
            });
        }
        Ok(newly_shown)
    }

    /// What is drawn over each window of `scene`.
    fn over(&self, scene: &[(Win, Rect)]) -> Vec<Over> {
        let over = |w: &Win| Over {
            kept: self.frozen.get(w).map(|f| f.0),
            veil: self.veils.get(w).map(|v| v.0),
            true_size: self.true_size(*w),
        };
        scene.iter().map(|(w, _)| over(w)).collect()
    }

    /// Whether `w`, whose size changes, is not stretched on the way. (Popping in or out, it is.)
    fn true_size(&self, w: Win) -> bool {
        !self.zoom && self.frozen.contains_key(&w) && self.items.get(&w).is_some_and(|it| it.settle)
    }

    /// Opacity of `w`, not animated.
    fn still_opacity(&self, w: Win) -> u8 {
        self.monitor_veils.get(&w).copied().unwrap_or(255)
    }

    /// Opacities at `t` of `w`, shown at `alpha`, and of what is drawn over it (`Over`).
    fn opacities(&self, w: Win, alpha: u8, t: Instant) -> [u8; 3] {
        let part = |of: u8| (alpha as u32 * of as u32 / 255) as u8;
        let frozen = self.frozen.get(&w).map_or(0, |f| frozen_alpha(f.1, t));
        let veil = self.veils.get(&w).map_or(0, |v| v.1);
        // (Under its whole picture, a translucent window would show twice, and its holes.)
        [if frozen == 255 { 0 } else { alpha }, part(frozen), part(veil)]
    }

    /// The windows of `starting` start to move at `t`, with the pictures just kept of them.
    fn start_clocks(&mut self, t: Instant) {
        for w in &self.starting {
            let Some(it) = self.items.get_mut(w) else { continue };
            // (Not a picture already fading: it would come back.)
            let kept = self.frozen.get_mut(w);
            if let Some((_, until)) = kept.filter(|f| f.1 == it.start + self.frozen_for) {
                *until = t + self.frozen_for;
            }
            it.start = t;
        }
    }

    /// Render one frame (blocks until the next composition).
    /// The images reached their final place: the overlays show the last frame (until the windows
    /// settle), so what changes under them now no longer shows.
    pub fn at_end(&self) -> bool {
        let t = super::next_present();
        self.active && !self.manual && self.manual_release.is_none() && self.landed(t)
    }

    /// `w` was just made always-on-top (asynchronously: when its application reads its messages):
    /// the overlays stay until it is, not to show it under the tiled windows meanwhile.
    pub fn wait_topmost(&mut self, w: Win) {
        self.topmost_wait.push(w);
    }

    /// Draw the next frame. `before_present` runs once its images are set, before they reach the
    /// screen: what must move with them (the focus ring) is placed there.
    pub fn frame(&mut self, before_present: impl FnOnce(&Self)) {
        if !self.active {
            return;
        }
        // Positions for the moment this frame reaches the screen, not for "now": the loop may run
        // early or late within a refresh, the screen does not.
        let begun = Instant::now();
        let t = super::next_present();
        // (Not since `start`: the rest of the change took time.)
        self.start_clocks(begun);
        if let Some(prev) = self.last_frame.replace(t) {
            let step = t.saturating_duration_since(prev).as_secs_f32() * 1000.0;
            self.steps.push((step, self.waited));
        }
        let done = self.landed(t);
        let timed = Instant::now();
        for i in 0..self.overlays.len() {
            if !self.overlays[i].is_visible() {
                continue;
            }
            let area = self.overlays[i].area();
            // (Bottom to top.)
            let mut moved = false;
            for j in 0..self.scenes[i].len() {
                let (w, r) = self.scenes[i][j];
                let (rect, mut alpha) = self.drawn_at(w, r, t, area);
                // Windows does not draw all of a blurred veil again when only what is under it
                // moves: that left trails.
                if moved && self.monitor_veils.contains_key(&w) {
                    alpha = self.overlays[i].redrawn(j, alpha);
                }
                let opacities = self.opacities(w, alpha, t);
                moved |= self.overlays[i].set(j, rect, opacities);
            }
        }
        let placed = Instant::now();
        before_present(self);
        let asked = Instant::now();
        let ms = |from: Instant, to: Instant| (to - from).as_secs_f32() * 1000.0;
        self.spent = [
            ("the screen's timing", ms(begun, timed)),
            ("the images", ms(timed, placed)),
            ("the ring", ms(placed, asked)),
        ];
        wait_vblank();
        self.waited = asked.elapsed().as_secs_f32() * 1000.0;
        // Windows, busy with their new size, can show the first image several refreshes late: they
        // go on from there, rather than jump where they would be by now.
        self.start_clocks(begun + t.elapsed());
        self.starting.clear();
        self.unveil_covered();
        let done = if self.manual {
            false
        } else if let Some(t) = self.manual_release {
            t.elapsed() >= Duration::from_millis(150) && done
        } else {
            done
        };
        if !done {
            return;
        }
        // Close animation finished: now ask the windows to close, and keep showing the final
        // frame until they are gone (or they refuse, e.g. a "save changes?" prompt).
        if !self.close_at_end.is_empty() {
            for w in self.close_at_end.drain(..) {
                close_window(w);
                self.hold.push(w);
            }
            self.hold_until = Some(Instant::now() + CLOSE_HOLD);
        }
        if let Some(t) = self.hold_until {
            let waiting = self.hold.iter().any(|w| w.exists() && w.is_visible());
            // A modal dialog ("save changes?") disables its owner: show the window now.
            let dialog = self.hold.iter().any(|w| {
                w.exists()
                    && !unsafe { windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(w.hwnd()) }.as_bool()
            });
            if Instant::now() < t && waiting && !dialog {
                return;
            }
        }
        // The real windows replace the images only once they have their slot (an application
        // resizing late would otherwise show its old size for a frame or two).
        let until = *self.settle_until.get_or_insert_with(|| Instant::now() + SETTLE_MAX);
        let near = |a: Rect, b: Rect| {
            (a.x - b.x).abs() <= 1 && (a.y - b.y).abs() <= 1 && (a.w - b.w).abs() <= 1 && (a.h - b.h).abs() <= 1
        };
        // Veiled windows (`sys::veil`) come back once at their slot, under the last frame: the
        // images go only after that (asked again each frame: a no-op once asked).
        let veiled: Vec<(Win, Rect)> = self
            .items
            .iter()
            .filter(|(w, it)| it.settle && veil::is_veiled(**w))
            .map(|(w, it)| (*w, it.to))
            .collect();
        for (w, to) in &veiled {
            veil::lift(*w, Some(*to));
        }
        let unsettled = !veiled.is_empty()
            || self
                .items
                .iter()
                .any(|(w, it)| it.settle && !self.live.contains(w) && w.exists() && !near(w.window_rect(), it.to))
            || self
                .topmost_wait
                .iter()
                .any(|w| w.exists() && !w.ex_style().contains(WS_EX_TOPMOST))
            || !self.order_wait.is_empty() && !in_order(&self.order_wait);
        if unsettled && Instant::now() < until {
            return;
        }
        let waited = SETTLE_MAX.saturating_sub(until.saturating_duration_since(Instant::now()));
        if unsettled || waited > Duration::from_millis(20) {
            tracing::debug!(
                "anim: windows settled after {} ms{}",
                waited.as_millis(),
                if unsettled { " (gave up)" } else { "" }
            );
        }
        if unsettled {
            for (w, it) in &self.items {
                let real = w.window_rect();
                if it.settle && !self.live.contains(w) && w.exists() && !near(real, it.to) {
                    tracing::debug!("anim: {:?} '{}' asked {:?}, is at {real:?}", w, w.title(), it.to);
                }
            }
        }
        // Given up: the veiled windows come back where they are, before the images go.
        if !veiled.is_empty() {
            for (w, _) in &veiled {
                veil::lift(*w, None);
            }
            let end = Instant::now() + Duration::from_millis(30);
            while Instant::now() < end && veiled.iter().any(|(w, _)| veil::is_veiled(*w)) {
                std::thread::yield_now();
            }
        }
        // One extra composition so late repaints land before we reveal the real windows.
        wait_vblank();
        self.finish_now();
    }

    /// Where `w` (at `r` in the scene) is drawn at `t` in the overlay covering `area`: its window
    /// rect and opacity.
    fn drawn_at(&self, w: Win, r: Rect, t: Instant, area: Rect) -> (Rect, u8) {
        let (rect, alpha) = if self.live.contains(&w) {
            let real = match self.live_asked.get(&w) {
                Some(a) if (w.window_rect().w, w.window_rect().h) != (a.w, a.h) => *a,
                _ => w.window_rect(),
            };
            let from = self.live_from.as_ref().and_then(|(m, t0)| Some((*m.get(&w)?, *t0)));
            let rect = match from {
                Some((from, t0)) => {
                    let (le, ldone) = self
                        .spec
                        .progress(t.saturating_duration_since(t0).as_secs_f64() * 1000.0);
                    if ldone {
                        real
                    } else {
                        Rect::lerp(&from, &real, le)
                    }
                }
                None => real,
            };
            (rect, 255)
        } else {
            match self.items.get(&w) {
                Some(it) => it.at_on(t, area),
                None => (r, self.still_opacity(w)),
            }
        };
        (rect, if no_image(w) { 0 } else { alpha })
    }

    /// Where the focused window `w` is drawn in this frame (window rect, opacity) and the overlay
    /// drawing it (the one showing most of it), if an overlay shows it.
    pub fn drawn(&self, w: Win) -> Option<(Rect, u8, Win)> {
        if !self.active {
            return None;
        }
        let t = self.last_frame.unwrap_or_else(Instant::now);
        (0..self.overlays.len().min(self.scenes.len()))
            .filter(|i| self.overlays[*i].is_visible())
            .filter_map(|i| {
                let (_, r) = self.scenes[i].iter().find(|(s, _)| *s == w)?;
                let area = self.overlays[i].area();
                let (rect, alpha) = self.drawn_at(w, *r, t, area);
                Some((rect.intersection(&area).area(), rect, alpha, self.overlays[i].hwnd()))
            })
            .max_by_key(|c| c.0)
            .map(|(_, rect, alpha, overlay)| (rect, alpha, overlay))
    }

    /// Put visible overlays back on top (activating an always-on-top window can pass above them).
    pub fn raise(&mut self) {
        let after = crate::ui::bar::overlays_after();
        // (The carried windows' is raised with the panels.)
        let under = self.scenes.len() - 1;
        for ov in self.overlays.iter_mut().take(under) {
            if ov.is_visible() {
                ov.raise(after);
            }
        }
        self.raise_panels();
    }

    /// One more frame on screen: unveil the windows whose overlay has been shown long enough.
    fn unveil_covered(&mut self) {
        if self.unveil.is_empty() {
            return;
        }
        let mut ready = Vec::new();
        self.unveil.retain_mut(|(w, frames)| {
            *frames = frames.saturating_sub(1);
            if *frames == 0 {
                ready.push(*w);
            }
            *frames > 0
        });
        if !ready.is_empty() {
            // (Above them, in case one was activated meanwhile.)
            self.raise();
            for w in ready {
                veil::lift(w, None);
            }
        }
    }

    pub fn finish_now(&mut self) {
        self.last_frame = None;
        self.settle_until = None;
        if !self.steps.is_empty() {
            tracing::debug!("anim: {}", pacing(&std::mem::take(&mut self.steps)));
        }
        for ov in &mut self.overlays {
            ov.hide();
            ov.end();
        }
        for (ov, a) in self.overlays.iter_mut().zip(self.areas_after.drain(..)) {
            ov.set_area(a);
        }
        crate::ui::bar::set_drawn(false);
        for w in self.close_at_end.drain(..) {
            close_window(w);
        }
        self.hold.clear();
        self.hold_until = None;
        self.topmost_wait.clear();
        self.order_wait.clear();
        self.order_hint.clear();
        self.unveil.clear();
        self.items.clear();
        self.thaw();
        self.manual = false;
        self.manual_release = None;
        self.active = false;
        super::MOVING.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wixen_core::anim::CubicBezier;

    const HOLD: Duration = Duration::from_millis(150);

    #[test]
    fn restack_keeps_the_other_windows_in_place() {
        let w = |i: isize| Win(i);
        // 1 and 3 are tiled, 2 / 4 / 5 the floating pile; the top card (5) went to the bottom.
        let mut z = vec![w(1), w(2), w(3), w(4), w(5)];
        restack(&mut z, &[w(5), w(2), w(4), w(9)]);
        assert_eq!(z, vec![w(1), w(5), w(3), w(2), w(4)]);
    }

    #[test]
    fn a_late_frame_is_put_down_to_who_took_the_time() {
        // On time twice, then held by Wixen-Shell, then by Windows.
        let steps = [(16.0, 12.0), (16.0, 14.0), (48.0, 9.0), (32.0, 22.0)];
        assert_eq!(
            pacing(&steps),
            "5 frames, step mean 28.00 ms, min 16.00, max 48.00, 2 late (1 by Windows), first step 16.00 ms"
        );
    }

    #[test]
    fn a_window_that_hides_is_no_longer_drawn() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let mut shown = ThumbOverlay::new(r, false).unwrap();
        let w = shown.hwnd();
        // Still, then moving.
        for _ in 0..2 {
            shown.show(HWND_TOPMOST);
            assert_eq!(anim.drawn_at(w, r, Instant::now(), r), (r, 255));
            shown.hide();
            assert_eq!(anim.drawn_at(w, r, Instant::now(), r), (r, 0));
            anim.retarget_items(vec![Move::new(w, r, r)], &HashSet::new(), Instant::now());
        }
    }

    #[test]
    fn a_window_about_to_show_is_covered_until_it_pops_in() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        // (Not shown yet.)
        let hidden = ThumbOverlay::new(r, false).unwrap();
        let w = hidden.hwnd();
        // It never shows: covered as long as asked, then no more.
        assert!(anim.cover(w));
        for _ in 0..3 {
            anim.frame(|_| ());
        }
        assert!(anim.is_manual() && anim.overlays[0].is_visible());
        assert_eq!(anim.items[&w].at(Instant::now()).1, 0);
        anim.uncover(w, false);
        anim.frame(|_| ());
        assert!(!anim.active() && !anim.overlays[0].is_visible());
        // It shows: its pop-in goes on from the cover.
        assert!(anim.cover(w));
        anim.uncover(w, false);
        assert!(anim.overlays[0].is_visible());
        let pop = Move {
            alpha: (0, 255),
            ..Move::new(w, r.scale_center(0.8), r)
        };
        anim.start(vec![pop], &HashSet::new(), || {}).unwrap();
        assert!(anim.active() && !anim.is_manual() && anim.overlays[0].is_visible());
        // Held for something else too: it stays.
        anim.finish_now();
        assert!(anim.cover(w));
        anim.uncover(w, true);
        assert!(anim.is_manual());
        // Another window takes its turn: covered all along.
        let other = ThumbOverlay::new(r, false).unwrap();
        assert!(anim.cover(other.hwnd()));
        assert!(anim.is_manual() && anim.overlays[0].is_visible() && !anim.items.contains_key(&w));
        // Covered again once it shows: nothing changes.
        assert!(anim.cover(other.hwnd()));
        anim.uncover(other.hwnd(), false);
        anim.frame(|_| ());
        assert!(!anim.active() && !anim.overlays[0].is_visible());
    }

    #[test]
    fn a_cover_shows_what_happens_under_it() {
        // (Off-screen, away from the windows of the other tests, which run meanwhile.)
        let r = Rect::new(-30000, -20000, 1000, 800);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let hidden = ThumbOverlay::new(r, false).unwrap();
        let w = hidden.hwnd();
        assert!(!anim.outdated());
        assert!(anim.cover(w));
        assert!(!anim.outdated() && anim.shown() && !anim.active());
        // Another window shows, then moves, then goes. (At the second look: it may be a new one.)
        let shown = crate::dev::testwin::spawn(1, false, r).unwrap();
        assert!(!anim.outdated() && anim.outdated());
        assert!(anim.cover(w) && !anim.outdated());
        let other = anim.scenes[0].last().unwrap().0;
        crate::sys::win::set_window_rects(&[(other, other.window_rect().translate(50, 0))], false);
        assert!(!anim.outdated() && anim.outdated());
        assert!(anim.cover(w) && !anim.outdated());
        // Not one that is veiled, unless it is managed.
        crate::sys::veil::tests::veiled(other, true);
        assert!(!anim.outdated() && anim.outdated());
        crate::sys::veil::set_managed(other, true);
        assert!(!anim.outdated());
        crate::sys::veil::set_managed(other, false);
        crate::sys::veil::tests::veiled(other, false);
        drop(shown);
        assert!(!anim.outdated() && anim.outdated());
    }

    #[test]
    fn a_cover_does_not_hold_up_an_animation() {
        // (Off-screen, away from the windows of the other tests, which run meanwhile.)
        let r = Rect::new(-30000, -18000, 1000, 800);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let hidden = [(); 2].map(|_| ThumbOverlay::new(r, false).unwrap());
        let [w, other] = [hidden[0].hwnd(), hidden[1].hwnd()];
        let pop = |win: Win| Move {
            alpha: (0, 255),
            ..Move::new(win, r.scale_center(0.8), r)
        };
        let over = |anim: &Animator| anim.landed(Instant::now() + Duration::from_secs(1));
        // Alone, it lasts until `uncover`. (Asked again there: nothing to do.)
        assert!(anim.cover(w) && anim.manual);
        let since = anim.items[&w].start;
        assert!(anim.cover(w) && anim.manual && anim.items[&w].start == since);
        // An animation starts, or was running: it ends, the cover with it.
        anim.start(vec![pop(other)], &HashSet::new(), || {}).unwrap();
        assert!(anim.active() && !anim.manual && over(&anim) && !anim.outdated());
        anim.finish_now();
        anim.start(vec![pop(other)], &HashSet::new(), || {}).unwrap();
        assert!(anim.cover(w) && anim.active() && !anim.manual);
        // (At its place from the start: it does not make it longer.)
        anim.items.remove(&other);
        assert!(anim.landed(Instant::now()));
        // Another window created meanwhile takes its turn.
        assert!(anim.cover(w) && anim.manual);
        anim.uncover(w, true);
        assert!(anim.cover(other) && anim.manual && !anim.active());
        // What else holds the overlays still does.
        anim.finish_now();
        anim.manual_begin_at(&[(other, r)]).unwrap();
        assert!(anim.cover(w) && anim.manual && anim.active());
    }

    #[test]
    fn a_window_resized_shows_its_picture_from_before_then_itself() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let (w, t0) = (Win(1), Instant::now());
        anim.veils.insert(w, (Win(3), 100));
        assert_eq!(anim.opacities(w, 255, t0), [255, 0, 100]);
        let until = t0 + HOLD;
        anim.frozen.insert(w, ((Win(2), r), until));
        // The picture alone, both while it fades out, then the window alone; its veil all along.
        assert_eq!(anim.opacities(w, 255, until), [0, 255, 100]);
        assert_eq!(anim.opacities(w, 255, until + THAW / 2), [255, 128, 100]);
        assert!(!anim.landed(until + THAW / 2));
        assert_eq!(anim.opacities(w, 255, until + THAW), [255, 0, 100]);
        assert!(anim.landed(until + THAW));
    }

    #[test]
    fn a_window_resized_is_stretched_only_if_asked() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let (w, t0) = (Win(1), Instant::now());
        let wider = Move::new(w, r, Rect::new(r.x, r.y, 600, 200));
        anim.retarget_items(vec![wider], &HashSet::new(), t0);
        anim.frozen.insert(w, ((Win(2), r), t0));
        assert!(anim.true_size(w));
        anim.zoom = true;
        assert!(!anim.true_size(w));
        anim.zoom = false;
        // Popping out, it is scaled.
        anim.items.get_mut(&w).unwrap().settle = false;
        assert!(!anim.true_size(w));
    }

    #[test]
    fn an_animation_that_only_resizes_a_window_is_told_from_the_others() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let (w, other, t0) = (Win(1), Win(2), Instant::now());
        let smaller = Rect::new(r.x, r.y, 200, 200);
        anim.retarget_items(vec![Move::new(w, r, smaller)], &HashSet::new(), t0);
        assert!(!anim.only_resizes(|_| true));
        anim.active = true;
        assert!(anim.only_resizes(|x| x == w));
        assert!(!anim.only_resizes(|x| x == other));
        // Another window only moves meanwhile.
        anim.retarget_items(
            vec![
                Move::new(w, r, smaller),
                Move::new(other, smaller, smaller.translate(9, 0)),
            ],
            &HashSet::new(),
            t0,
        );
        assert!(!anim.only_resizes(|_| true));
        // Popping out, alone.
        anim.active = false;
        let out = Move {
            alpha: (255, 0),
            ..Move::new(w, r, smaller)
        };
        anim.retarget_items(vec![out], &HashSet::new(), t0);
        anim.active = true;
        assert!(!anim.only_resizes(|_| true));
        anim.active = false;
    }

    #[test]
    fn the_place_of_a_window_popping_out_is_taken_at_its_own_pace() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::new(400.0, CubicBezier::LINEAR)).unwrap();
        let (closed, neighbour, t0) = (Win(1), Win(2), Instant::now());
        let out = Move {
            alpha: (255, 0),
            spec: Some(AnimSpec::new(100.0, CubicBezier::LINEAR)),
            ..Move::new(closed, r, r.scale_center(0.8))
        };
        let wider = Move::new(neighbour, r, Rect::new(r.x, r.y, 700, 200));
        anim.retarget_items(vec![out, wider], &HashSet::new(), t0);
        let t = t0 + Duration::from_millis(100);
        assert_eq!(anim.items[&closed].at(t).1, 0);
        assert_eq!(anim.items[&neighbour].at(t).0.w, 400);
        assert!(!anim.landed(t) && anim.landed(t0 + Duration::from_millis(400)));
    }

    #[test]
    fn a_movement_starts_with_its_first_image() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let (w, t0, late) = (Win(1), Instant::now(), Duration::from_millis(40));
        let wider = Move::new(w, r, Rect::new(r.x, r.y, 600, 200));
        anim.frozen_for = HOLD;
        anim.starting = anim.retarget_items(vec![wider], &HashSet::new(), t0);
        anim.frozen.insert(w, ((Win(2), r), t0 + HOLD));
        let soon = t0 + Duration::from_millis(16);
        let first = anim.items[&w].at(soon);
        anim.start_clocks(t0 + late);
        assert_eq!(anim.items[&w].at(soon + late), first);
        assert_eq!(anim.opacities(w, 255, t0 + late + HOLD), [0, 255, 0]);
        // A picture already fading goes on.
        anim.frozen.insert(w, ((Win(2), r), t0 + HOLD));
        anim.start_clocks(t0 + late);
        assert_eq!(anim.opacities(w, 255, t0 + HOLD + THAW), [255, 0, 0]);
        // The first image sets the clock, not the next ones.
        std::thread::sleep(late * 2);
        anim.active = true;
        anim.frame(|_| ());
        let start = anim.items[&w].start;
        assert!(start >= t0 + late * 2);
        anim.frame(|_| ());
        assert_eq!(anim.items[&w].start, start);
    }

    #[test]
    fn a_picture_goes_once_replaced() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let mut anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let mut shown = ThumbOverlay::new(r, false).unwrap();
        shown.show(HWND_TOPMOST);
        let (w, t0) = (shown.hwnd(), Instant::now());
        anim.frozen_for = HOLD;
        // Resized, again while its picture is whole, then once it has faded out.
        let mut kept = Vec::new();
        for t in [t0, t0 + HOLD / 2, t0 + 2 * (HOLD + THAW)] {
            let wider = Move::new(w, r, Rect::new(r.x, r.y, 600, 200));
            let fresh = anim.retarget_items(vec![wider], &HashSet::new(), t);
            anim.freeze(&fresh, t);
            kept.push(anim.pictures.clone());
        }
        // (None: this version of Windows refuses it.)
        if !kept[0].is_empty() {
            assert_eq!(kept[0], kept[1]);
            assert_eq!(kept[2].len(), 1);
            assert_ne!(kept[2], kept[0]);
            // Not shown, it still gives its background, which a stretched window does without.
            anim.frozen_for = Duration::ZERO;
            for zoom in [false, true] {
                anim.thaw();
                anim.zoom = zoom;
                assert_eq!(anim.freeze(&[w], t0), !zoom);
                assert_eq!(anim.opacities(w, 255, t0), [255, 0, 0]);
            }
        }
    }

    #[test]
    fn a_wrapping_image_leaves_on_one_side_and_comes_in_on_the_other() {
        // From the right monitor to the left one (3 monitors), wrapping past the right edge.
        let (left, right) = (Rect::new(0, 0, 1920, 1080), Rect::new(3840, 0, 1920, 1080));
        let start = Instant::now();
        let it = Item {
            from: Rect::new(3940, 100, 500, 500),
            to: Rect::new(100, 100, 500, 500),
            af: 255,
            at: 255,
            start,
            spec: AnimSpec::default(),
            settle: true,
            wrap: 5760,
            within: None,
        };
        assert_eq!(it.at_on(start, right).0, it.from);
        // The incoming copy starts one monitor left of the left one.
        assert_eq!(it.at_on(start, left).0.x, 100 - 1920);
        let mid = start + Duration::from_millis(10);
        assert!(it.at_on(mid, right).0.x > it.from.x);
        // A column going past the edge of its monitor does not show on the next one.
        assert!(it.on(left) && it.on(right));
        let within = Some(right);
        assert!(!Item { within, ..it }.on(left) && Item { within, ..it }.on(right));
        assert!(it.at_on(mid, left).0.x < it.to.x);
        assert_eq!(it.at_on(start + Duration::from_secs(1), left).0, it.to);
    }
}
