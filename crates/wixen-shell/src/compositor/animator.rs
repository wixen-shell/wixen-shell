//! Drives layout transitions through per-monitor thumbnail overlays.
//!
//! `start` covers the affected monitors with an exact image of the current screen,
//! then lets the caller move the real windows (once, hidden), then animates the images.
//! A new `start` while running retargets from the currently displayed positions.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::Result;
use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, WS_EX_TOPMOST};
use wixen_core::anim::AnimSpec;
use wixen_core::geom::Rect;

use super::{wait_vblank, ThumbOverlay};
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
}

impl Move {
    pub fn new(win: Win, from: Rect, to: Rect) -> Self {
        Self {
            win,
            from,
            to,
            alpha: (255, 255),
            wrap: 0,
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
}

impl Item {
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

/// After a close animation, how long the overlay may wait for the window to really go away. Some
/// apps take a while (Files, WinUI: ~0.5 s); one asking "save changes?" shows a modal dialog,
/// which ends the wait at once (its window is disabled) and the window simply reappears.
const CLOSE_HOLD: Duration = Duration::from_millis(2000);

pub struct Animator {
    /// One per monitor, then a transparent one over them all, for the windows `carried`.
    overlays: Vec<ThumbOverlay>,
    scenes: Vec<Vec<(Win, Rect)>>,
    items: HashMap<Win, Item>,
    pub spec: AnimSpec,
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
    /// Frame pacing of the current animation (logged at its end): last sample time, steps in ms.
    last_frame: Option<Instant>,
    steps: Vec<f32>,
    /// Animation over: until when to wait for the real windows to reach their slot.
    settle_until: Option<Instant>,
    /// Windows made always-on-top under the last frame (`wait_topmost`).
    topmost_wait: Vec<Win>,
    /// For the next `start` only: the order (bottom to top) these windows were just given, which
    /// the asynchronous SetWindowPos may not have applied yet (`cyclefloating`).
    pub order_hint: Vec<Win>,
    /// Bottom to top: at the end, the images stay until the real windows are in that order
    /// (asynchronous SetWindowPos; the old order would flash).
    pub order_wait: Vec<Win>,
    /// Veiled windows (`sys::veil`) to unveil once the overlay covering them has been on screen
    /// for that many more frames.
    unveil: Vec<(Win, u8)>,
    /// What the overlays cover once the next transition is over (see `grow`).
    areas_after: Vec<Rect>,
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
fn log_slow_start(n_moves: usize, t_scan: Duration, t_prep: Duration, total: Duration, waited: bool) {
    if total > Duration::from_millis(8) {
        tracing::debug!(
            "anim start: {n_moves} moves, scan {:.1} ms, overlays {:.1} ms, wait {}, total {:.1} ms",
            t_scan.as_secs_f32() * 1000.0,
            (t_prep - t_scan).as_secs_f32() * 1000.0,
            if waited { "yes" } else { "no" },
            total.as_secs_f32() * 1000.0
        );
    }
}

impl Animator {
    pub fn new(areas: &[Rect], spec: AnimSpec) -> Result<Self> {
        let mut a = Self {
            overlays: Vec::new(),
            scenes: Vec::new(),
            items: HashMap::new(),
            spec,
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
            settle_until: None,
            topmost_wait: Vec::new(),
            order_hint: Vec::new(),
            order_wait: Vec::new(),
            unveil: Vec::new(),
            areas_after: Vec::new(),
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
    }

    pub fn overlay_wins(&self) -> Vec<Win> {
        self.overlays.iter().map(|o| o.hwnd()).collect()
    }

    pub fn active(&self) -> bool {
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
        self.start(moves, &HashSet::new(), || {})?;
        self.manual = self.active;
        self.manual_release = None;
        Ok(())
    }

    /// Show `items` (window, rect) as they are and keep the overlay up until `manual_end`.
    pub fn manual_begin_at(&mut self, items: &[(Win, Rect)]) -> Result<()> {
        let moves: Vec<Move> = items.iter().map(|(w, r)| Move::new(*w, *r, *r)).collect();
        self.start(moves, &HashSet::new(), || {})?;
        self.manual = self.active;
        self.manual_release = None;
        Ok(())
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
        let fresh = self.retarget_items(moves, hidden, now);
        crate::ui::bar::set_drawn(self.items.keys().any(|w| crate::ui::bar::is_bar(*w)));
        self.settle_until = None;

        let mut scan = self.scan(&fresh, hidden);
        restack(&mut scan.z_order, &std::mem::take(&mut self.order_hint));
        let t_scan = now.elapsed();
        let overlays = self.prepare_overlays(&scan, hidden, now)?;
        let t_prep = now.elapsed();
        if overlays.newly_shown {
            wait_vblank();
        }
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
        log_slow_start(n_moves, t_scan, t_prep, total, overlays.newly_shown);
        self.restart_clocks(&fresh);
        self.active = overlays.any_shown;
        if !overlays.any_shown {
            self.items.clear();
            for w in self.close_at_end.drain(..) {
                close_window(w);
            }
        }
        Ok(())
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
            spec: self.spec,
            settle,
            wrap: m.wrap,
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
        let z_order: Vec<Win> = normal
            .into_iter()
            .chain(restoring.iter().copied())
            .chain(topmost)
            .chain(grabbed.iter().copied())
            .chain(minimizing.iter().copied())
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
                }
            })
            .collect();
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
                Some(it) => (it.from.intersects(&area) || it.to.intersects(&area)).then(|| {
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
        let veils: Vec<Option<Win>> = scene.iter().map(|(w, _)| self.veils.get(w).map(|v| v.0)).collect();
        // (window opacity, veil opacity) of each window.
        let alphas: Vec<(u8, u8)> = scene
            .iter()
            .map(|(w, _)| {
                let alpha = self.items.get(w).map_or(self.still_opacity(*w), |it| it.at(now).1);
                (alpha, self.veil_opacity(*w, alpha))
            })
            .collect();
        let top = self.is_top(i);
        let ov = &mut self.overlays[i];
        ov.begin(scene, &veils)?;
        for (j, (_, r)) in scene.iter().enumerate() {
            ov.set(j, *r, alphas[j].0, alphas[j].1);
        }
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

    /// Opacity of `w`, not animated.
    fn still_opacity(&self, w: Win) -> u8 {
        self.monitor_veils.get(&w).copied().unwrap_or(255)
    }

    /// Opacity of `w`'s veil image, `w`'s own at `alpha`.
    fn veil_opacity(&self, w: Win, alpha: u8) -> u8 {
        let veil = self.veils.get(&w).map_or(0, |v| v.1);
        (alpha as u32 * veil as u32 / 255) as u8
    }

    /// Start the clock of the `fresh` windows now (after `commit`).
    fn restart_clocks(&mut self, fresh: &[Win]) {
        let t = Instant::now();
        for w in fresh {
            if let Some(it) = self.items.get_mut(w) {
                it.start = t;
            }
        }
    }

    /// Render one frame (blocks until the next composition).
    /// The images reached their final place: the overlays show the last frame (until the windows
    /// settle), so what changes under them now no longer shows.
    pub fn at_end(&self) -> bool {
        let t = super::next_present();
        self.active && !self.manual && self.manual_release.is_none() && self.items.values().all(|it| it.progress(t).1)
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
        let t = super::next_present();
        if let Some(prev) = self.last_frame.replace(t) {
            self.steps
                .push(t.saturating_duration_since(prev).as_secs_f32() * 1000.0);
        }
        let done = self.items.values().all(|it| it.progress(t).1);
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
                let va = self.veil_opacity(w, alpha);
                moved |= self.overlays[i].set(j, rect, alpha, va);
            }
        }
        before_present(self);
        wait_vblank();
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
        if self.live.contains(&w) {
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
                // (Hidden meanwhile, its thumbnail would be a white placeholder.)
                None => (r, if w.is_visible() { self.still_opacity(w) } else { 0 }),
            }
        }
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
            let mut s = std::mem::take(&mut self.steps);
            s.sort_by(f32::total_cmp);
            let mean = s.iter().sum::<f32>() / s.len() as f32;
            let min = s[0];
            // Frames that took more than one refresh (≈ the shortest step).
            let missed = s.iter().filter(|x| **x > min * 1.5).count();
            tracing::debug!(
                "anim: {} frames, step mean {mean:.2} ms, min {min:.2}, max {:.2}, {missed} late",
                s.len() + 1,
                s[s.len() - 1]
            );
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
        self.unveil.clear();
        self.items.clear();
        self.manual = false;
        self.manual_release = None;
        self.active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restack_keeps_the_other_windows_in_place() {
        let w = |i: isize| Win(i);
        // 1 and 3 are tiled, 2 / 4 / 5 the floating pile; the top card (5) went to the bottom.
        let mut z = vec![w(1), w(2), w(3), w(4), w(5)];
        restack(&mut z, &[w(5), w(2), w(4), w(9)]);
        assert_eq!(z, vec![w(1), w(5), w(3), w(2), w(4)]);
    }

    #[test]
    fn a_still_window_that_hides_is_no_longer_drawn() {
        // (Off-screen.)
        let r = Rect::new(-30000, -30000, 300, 200);
        let anim = Animator::new(&[r], AnimSpec::default()).unwrap();
        let mut shown = ThumbOverlay::new(r, false).unwrap();
        let w = shown.hwnd();
        shown.show(HWND_TOPMOST);
        assert_eq!(anim.drawn_at(w, r, Instant::now(), r), (r, 255));
        shown.hide();
        assert_eq!(anim.drawn_at(w, r, Instant::now(), r), (r, 0));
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
        };
        assert_eq!(it.at_on(start, right).0, it.from);
        // The incoming copy starts one monitor left of the left one.
        assert_eq!(it.at_on(start, left).0.x, 100 - 1920);
        let mid = start + Duration::from_millis(10);
        assert!(it.at_on(mid, right).0.x > it.from.x);
        assert!(it.at_on(mid, left).0.x < it.to.x);
        assert_eq!(it.at_on(start + Duration::from_secs(1), left).0, it.to);
    }
}
