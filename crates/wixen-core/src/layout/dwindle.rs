//! Dwindle layout: a binary tree where each new window splits the focused one,
//! orientation following the box aspect ratio. In `master` and `scrolling` modes, only its order counts.

use std::collections::HashMap;

use super::{Gaps, WinId};
use crate::geom::{pick_neighbor, Direction, Insets, Rect};

#[derive(Clone, Debug)]
enum Kind {
    Leaf(WinId),
    Split {
        a: usize,
        b: usize,
        /// true: children side by side (split along X).
        horizontal: bool,
        /// Fraction of the box given to `a`.
        ratio: f64,
        /// Orientation recomputed from the box aspect ratio unless pinned by `togglesplit`.
        auto: bool,
        /// Its rank among the splits made (`Dwindle::made`).
        born: u64,
    },
}

#[derive(Clone, Debug)]
struct Node {
    parent: Option<usize>,
    kind: Kind,
    /// Box computed by the last `layout` call.
    bbox: Rect,
}

#[derive(Clone, Debug, Default)]
pub struct Dwindle {
    nodes: Vec<Option<Node>>,
    free: Vec<usize>,
    root: Option<usize>,
    last_inserted: Option<WinId>,
    /// Windows whose place is kept (minimized): still in the tree, they take no room and are not
    /// among its `windows`. With each, the splits made by then.
    kept: Vec<(WinId, u64)>,
    /// Splits made so far.
    made: u64,
    /// `dwindle:preserve_split`: never recompute orientation automatically.
    pub preserve_split: bool,
    /// `dwindle:split_width_multiplier`.
    pub split_width_multiplier: f64,
    /// `master` mode: the first window takes this share of the screen, the others are stacked beside
    /// it, and the splits wait as they are.
    pub master: Option<f64>,
    /// `scrolling` mode: a column for each window, two of them on the screen, and the splits wait as
    /// they are. Without `master` nor this: `dwindle`.
    pub ribbon: Option<Ribbon>,
}

/// The columns of the `scrolling` mode (rows on a vertical screen), in the order of the windows.
#[derive(Clone, Debug, Default)]
pub struct Ribbon {
    /// Those on the screen, as last laid out.
    shown: Vec<WinId>,
    /// The one that has to be.
    seen: Option<WinId>,
    /// Share of the screen of those resized (the others: half of it).
    pub widths: HashMap<WinId, f64>,
}

impl Ribbon {
    pub fn new(widths: HashMap<WinId, f64>) -> Self {
        Self {
            widths,
            ..Default::default()
        }
    }
}

/// The tree as it is, kept places included, without its node bookkeeping (saved between two runs).
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Leaf(WinId),
    Split {
        a: Box<Shape>,
        b: Box<Shape>,
        horizontal: bool,
        ratio: f64,
        auto: bool,
    },
}

/// Where a tile is: beside which window (whose tile it split), and how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub beside: WinId,
    pub horizontal: bool,
    /// On the left / on top of it.
    pub first: bool,
}

pub const MIN_RATIO: f64 = 0.05;
/// `Dwindle::master` until it is resized.
pub const MASTER_RATIO: f64 = 0.55;

/// Smallest side of a split of `total`, whatever the windows' minimums (never squeezed to nothing).
fn floor(total: i32) -> i32 {
    (total as f64 * MIN_RATIO) as i32
}

/// Size of the first side of a split of `total`: `want`, moved as little as possible so that
/// both sides get their minimum; when both cannot, the room is shared in proportion to them.
fn fit(want: i32, min_a: i32, min_b: i32, total: i32) -> i32 {
    let (min_a, min_b) = (min_a.max(floor(total)), min_b.max(floor(total)));
    if min_a + min_b <= total {
        want.clamp(min_a, total - min_b)
    } else {
        (total as i64 * min_a as i64 / (min_a + min_b) as i64) as i32
    }
}

/// `total` shared equally, except that each part gets its minimum; when they cannot all, in
/// proportion to them.
fn shares(total: i32, mins: &[i32]) -> Vec<i32> {
    let mut mins: Vec<i32> = mins.iter().map(|m| (*m).max(floor(total))).collect();
    let sum: i64 = mins.iter().map(|m| *m as i64).sum();
    if sum > total as i64 {
        for m in &mut mins {
            *m = (*m as i64 * total as i64 / sum) as i32;
        }
    }
    // The largest minimums first: what is above an equal share is taken from the parts left.
    let mut order: Vec<usize> = (0..mins.len()).collect();
    order.sort_by_key(|i| std::cmp::Reverse(mins[*i]));
    let mut left = total;
    for (k, i) in order.iter().enumerate() {
        mins[*i] = mins[*i].max(left / (order.len() - k) as i32);
        left -= mins[*i];
    }
    mins
}

/// The two sides of a split of `bbox`, the first one of size `first`.
fn halves(bbox: Rect, horizontal: bool, first: i32) -> (Rect, Rect) {
    if horizontal {
        (
            Rect::new(bbox.x, bbox.y, first, bbox.h),
            Rect::new(bbox.x + first, bbox.y, bbox.w - first, bbox.h),
        )
    } else {
        (
            Rect::new(bbox.x, bbox.y, bbox.w, first),
            Rect::new(bbox.x, bbox.y + first, bbox.w, bbox.h - first),
        )
    }
}

impl Dwindle {
    pub fn new() -> Self {
        Self {
            split_width_multiplier: 1.0,
            ..Default::default()
        }
    }

    fn alloc(&mut self, n: Node) -> usize {
        if let Some(i) = self.free.pop() {
            self.nodes[i] = Some(n);
            i
        } else {
            self.nodes.push(Some(n));
            self.nodes.len() - 1
        }
    }

    fn node(&self, i: usize) -> &Node {
        self.nodes[i].as_ref().expect("dangling node")
    }

    fn node_mut(&mut self, i: usize) -> &mut Node {
        self.nodes[i].as_mut().expect("dangling node")
    }

    fn leaf_of(&self, w: WinId) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| matches!(n, Some(Node { kind: Kind::Leaf(x), .. }) if *x == w))
    }

    fn is_kept(&self, w: WinId) -> bool {
        self.kept.iter().any(|(x, _)| *x == w)
    }

    /// Only the order of the windows counts, not the splits (`master`, `scrolling`).
    fn ordered(&self) -> bool {
        self.master.is_some() || self.ribbon.is_some()
    }

    /// `scrolling` mode: column `w` is on the screen from the next layout on.
    pub fn see(&mut self, w: WinId) {
        if let Some(ribbon) = &mut self.ribbon {
            ribbon.seen = Some(w);
        }
    }

    /// `scrolling` mode: the columns out of the screen, as last laid out, with their boxes beside it.
    pub fn off_screen(&self) -> Vec<(WinId, Rect)> {
        let Some(ribbon) = &self.ribbon else { return Vec::new() };
        let off = self.windows().into_iter().filter(|w| !ribbon.shown.contains(w));
        off.filter_map(|w| Some((w, self.node(self.leaf_of(w)?).bbox)))
            .collect()
    }

    /// `scrolling` mode: the column right after those on the screen (`next`), or right before them.
    pub fn beyond(&self, next: bool) -> Option<WinId> {
        let shown = &self.ribbon.as_ref()?.shown;
        let wins = self.windows();
        let at = |w: &WinId| wins.iter().position(|x| x == w);
        let to = if next {
            at(shown.last()?)? + 1
        } else {
            at(shown.first()?)?.checked_sub(1)?
        };
        wins.get(to).copied()
    }

    pub fn contains(&self, w: WinId) -> bool {
        self.leaf_of(w).is_some() && !self.is_kept(w)
    }

    /// No window in it, whatever the places kept.
    pub fn is_empty(&self) -> bool {
        !self.root.is_some_and(|r| self.shows(r))
    }

    /// Whether the subtree at `i` has a window, not only places kept.
    fn shows(&self, i: usize) -> bool {
        match self.node(i).kind {
            Kind::Leaf(w) => !self.is_kept(w),
            Kind::Split { a, b, .. } => self.shows(a) || self.shows(b),
        }
    }

    /// The nearest split seen above node `i` (its other side has a window), and that other side.
    fn split_above(&self, mut i: usize) -> Option<(usize, usize)> {
        while let Some(p) = self.node(i).parent {
            if let Kind::Split { a, b, .. } = self.node(p).kind {
                let other = if a == i { b } else { a };
                if self.shows(other) {
                    return Some((p, other));
                }
            }
            i = p;
        }
        None
    }

    pub fn len(&self) -> usize {
        self.windows().len()
    }

    /// Windows in tree order (left/top first).
    pub fn windows(&self) -> Vec<WinId> {
        let mut all = self.places();
        all.retain(|w| !self.is_kept(*w));
        all
    }

    /// `windows`, with those whose place is kept.
    pub fn places(&self) -> Vec<WinId> {
        let mut out = Vec::new();
        if let Some(r) = self.root {
            self.collect(r, &mut out);
        }
        out
    }

    pub fn shape(&self) -> Option<Shape> {
        self.root.map(|r| self.shape_of(r))
    }

    fn shape_of(&self, i: usize) -> Shape {
        match self.node(i).kind {
            Kind::Leaf(w) => Shape::Leaf(w),
            Kind::Split {
                a,
                b,
                horizontal,
                ratio,
                auto,
                ..
            } => Shape::Split {
                a: Box::new(self.shape_of(a)),
                b: Box::new(self.shape_of(b)),
                horizontal,
                ratio: ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO),
                auto,
            },
        }
    }

    /// The tree becomes `shape` (options kept). Its splits keep their orientation, as laid out
    /// before (`preserve_split`). None when a window is in it twice.
    pub fn with_shape(&self, shape: &Shape) -> Option<Dwindle> {
        let mut t = Dwindle {
            preserve_split: self.preserve_split,
            split_width_multiplier: self.split_width_multiplier,
            master: self.master,
            ribbon: self.ribbon.clone(),
            ..Default::default()
        };
        let root = t.build(shape, None);
        t.root = Some(root);
        let mut ids = t.windows();
        ids.sort_unstable();
        ids.windows(2).all(|p| p[0] != p[1]).then_some(t)
    }

    fn build(&mut self, s: &Shape, parent: Option<usize>) -> usize {
        // (A non-empty box: "laid out already", its orientation stays.)
        let i = self.alloc(Node {
            parent,
            kind: Kind::Leaf(0),
            bbox: Rect::new(0, 0, 1, 1),
        });
        self.node_mut(i).kind = match s {
            Shape::Leaf(w) => Kind::Leaf(*w),
            Shape::Split {
                a,
                b,
                horizontal,
                ratio,
                auto,
            } => Kind::Split {
                a: self.build(a, Some(i)),
                b: self.build(b, Some(i)),
                horizontal: *horizontal,
                ratio: ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO),
                auto: *auto,
                born: 0,
            },
        };
        i
    }

    fn collect(&self, i: usize, out: &mut Vec<WinId>) {
        match self.node(i).kind {
            Kind::Leaf(w) => out.push(w),
            Kind::Split { a, b, .. } => {
                self.collect(a, out);
                self.collect(b, out);
            }
        }
    }

    /// `w` leaves its room to the others, its place kept: `insert` puts it back there.
    pub fn keep_place(&mut self, w: WinId) {
        if self.contains(w) {
            self.kept.push((w, self.made));
            self.last_inserted.take_if(|x| *x == w);
        }
    }

    /// `w`, whose place is kept since `since` splits were made, is back in it. The automatic splits
    /// made meanwhile in the room it takes again choose their orientation anew: `preserve_split`
    /// kept the one of a larger box.
    fn back_in_place(&mut self, w: WinId, since: u64) {
        self.kept.retain(|(x, _)| *x != w);
        self.last_inserted = Some(w);
        let mut todo: Vec<usize> = self
            .leaf_of(w)
            .and_then(|l| self.split_above(l))
            .map(|(_, other)| other)
            .into_iter()
            .collect();
        while let Some(i) = todo.pop() {
            if let Kind::Split { a, b, auto, born, .. } = self.node(i).kind {
                if auto && born > since {
                    self.node_mut(i).bbox = Rect::default();
                }
                todo.extend([a, b]);
            }
        }
    }

    /// Insert `w` by splitting `target` (or the last inserted window). New window goes right/bottom.
    /// At its place, if it is kept.
    pub fn insert(&mut self, w: WinId, target: Option<WinId>) {
        self.insert_toward(w, target, None);
    }

    /// `insert`, the new window going on the half of the split box `at` (the mouse) is in:
    /// left/top or right/bottom. In `master` and `scrolling` modes, always after the one split.
    pub fn insert_toward(&mut self, w: WinId, target: Option<WinId>, at: Option<(i32, i32)>) {
        if self.contains(w) {
            return;
        }
        self.see(w);
        if let Some((_, since)) = self.kept.iter().find(|(x, _)| *x == w).copied() {
            return self.back_in_place(w, since);
        }
        let Some(root) = self.root else {
            let i = self.alloc(Node {
                parent: None,
                kind: Kind::Leaf(w),
                bbox: Rect::default(),
            });
            self.root = Some(i);
            self.last_inserted = Some(w);
            return;
        };
        let t = target
            .and_then(|t| self.leaf_of(t))
            .or_else(|| self.last_inserted.and_then(|t| self.leaf_of(t)))
            .or_else(|| self.windows().last().and_then(|t| self.leaf_of(*t)))
            .unwrap_or_else(|| self.last_leaf(root));
        let bbox = self.node(t).bbox;
        let horizontal = self.auto_orientation(bbox);
        let first = !self.ordered()
            && at.is_some_and(|(x, y)| {
                if horizontal {
                    x < bbox.x + bbox.w / 2
                } else {
                    y < bbox.y + bbox.h / 2
                }
            });
        self.split(w, t, horizontal, first, true);
        // A new split, never laid out: its first box decides its orientation (preserve_split).
        self.node_mut(t).bbox = Rect::default();
    }

    /// The box of leaf `t` shared between its window and `w` (`first`: on the left / on top).
    fn split(&mut self, w: WinId, t: usize, horizontal: bool, first: bool, auto: bool) {
        let (old_kind, bbox) = {
            let n = self.node(t);
            (n.kind.clone(), n.bbox)
        };
        let old = self.alloc(Node {
            parent: Some(t),
            kind: old_kind,
            bbox,
        });
        let new = self.alloc(Node {
            parent: Some(t),
            kind: Kind::Leaf(w),
            bbox,
        });
        let (a, b) = if first { (new, old) } else { (old, new) };
        self.made += 1;
        let born = self.made;
        self.node_mut(t).kind = Kind::Split {
            a,
            b,
            horizontal,
            ratio: 0.5,
            auto: auto || self.ordered(),
            born,
        };
        if self.ordered() {
            // (Not a box of the splits: back in `dwindle`, its first one there decides.)
            self.node_mut(t).bbox = Rect::default();
        }
        self.last_inserted = Some(w);
    }

    /// Where `w` is, when it shares a split with a single window.
    pub fn spot(&self, w: WinId) -> Option<Spot> {
        let (p, other) = self.split_above(self.leaf_of(w)?)?;
        let Kind::Split { a, horizontal, .. } = self.node(p).kind else {
            return None;
        };
        let mut beside = Vec::new();
        self.collect(other, &mut beside);
        beside.retain(|t| !self.is_kept(*t));
        match beside[..] {
            [beside] => Some(Spot {
                beside,
                horizontal,
                first: a != other,
            }),
            _ => None,
        }
    }

    /// Whether every window gets its minimum `min` (as `layout_min`) once laid out in `area`.
    pub fn fits(&self, area: Rect, gaps: Gaps, min: &dyn Fn(WinId) -> (i32, i32)) -> bool {
        if self.ribbon.is_some() {
            // (Each can have the screen for itself.)
            let room = area.shrink(gaps.outer);
            return self
                .windows()
                .into_iter()
                .map(min)
                .all(|(w, h)| w <= room.w && h <= room.h);
        }
        self.clone().layout_min(area, gaps, min).iter().all(|(w, r)| {
            let (mw, mh) = min(*w);
            r.w >= mw && r.h >= mh
        })
    }

    /// Insert `w` where every window still gets its minimum: at `spot` if it can, else in the
    /// largest tile that can be split, side by side or stacked. Returns the window whose tile it
    /// shares (itself, alone); None, nothing changed: no room.
    pub fn insert_fitting(
        &mut self,
        w: WinId,
        spot: Option<Spot>,
        area: Rect,
        gaps: Gaps,
        min: &dyn Fn(WinId) -> (i32, i32),
    ) -> Option<WinId> {
        // Laid out: the boxes to split are up to date.
        let mut base = self.clone();
        let mut tiles = base.layout_min(area, gaps, min);
        if tiles.is_empty() {
            base.insert(w, None);
            return base.fits(area, gaps, min).then(|| {
                *self = base;
                w
            });
        }
        let at = |t: WinId| spot.filter(|s| s.beside == t);
        tiles.sort_by_key(|(t, r)| (at(*t).is_none(), std::cmp::Reverse(r.area())));
        for (t, _) in tiles {
            let l = base.leaf_of(t)?;
            let natural = at(t).map_or(base.auto_orientation(base.node(l).bbox), |s| s.horizontal);
            for horizontal in [natural, !natural] {
                let mut tree = base.clone();
                // (Its box is known: `preserve_split` keeps this orientation.)
                tree.split(w, l, horizontal, at(t).is_some_and(|s| s.first), true);
                if tree.fits(area, gaps, min) {
                    *self = tree;
                    return Some(t);
                }
            }
        }
        None
    }

    /// Insert `w` next to `target` on side `side` (mouse drop). Orientation is pinned.
    pub fn insert_beside(&mut self, w: WinId, target: WinId, side: Direction) {
        if w == target {
            return;
        }
        self.remove(w);
        let Some(t) = self.leaf_of(target) else {
            self.insert(w, None);
            return;
        };
        let first = matches!(side, Direction::Left | Direction::Up);
        let horizontal = matches!(side, Direction::Left | Direction::Right);
        self.split(w, t, horizontal, first, false);
        self.see(w);
    }

    /// Move the divider at one edge of `w` by `delta` pixels (positive = right/down),
    /// as when the user drags that window border.
    pub fn resize_edge(&mut self, w: WinId, edge: Direction, delta: i32) {
        if delta == 0 {
            return;
        }
        let Some(l) = self.leaf_of(w) else { return };
        let want_h = matches!(edge, Direction::Left | Direction::Right);
        // Right/Down edge: divider after us (we are in `a`); Left/Up: before us (we are in `b`).
        let want_a = matches!(edge, Direction::Right | Direction::Down);
        // Moving the divider right/down grows `a`, so it shrinks us when we are in `b`.
        let grow = if want_a { delta as f64 } else { -(delta as f64) };
        self.grow_at(l, want_h, Some(want_a), grow);
    }

    /// Grow the side holding leaf `l` by `delta` pixels at the nearest split above it of
    /// orientation `want_h` (and, if `in_a` is set, with `l` in `a` or in `b`).
    fn grow_at(&mut self, l: usize, want_h: bool, in_a: Option<bool>, delta: f64) {
        if self.ordered() {
            return self.grow_divider(l, want_h, in_a, delta);
        }
        let mut child = l;
        while let Some((p, other)) = self.split_above(child) {
            let bbox = self.node(p).bbox;
            if let Kind::Split {
                a, horizontal, ratio, ..
            } = &mut self.node_mut(p).kind
            {
                let first = *a != other;
                if *horizontal == want_h && in_a.is_none_or(|x| first == x) {
                    let span = if want_h { bbox.w } else { bbox.h }.max(1) as f64;
                    let d = delta / span;
                    *ratio = if first { *ratio + d } else { *ratio - d }.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
                    return;
                }
            }
            child = p;
        }
    }

    /// `grow_at` with a single divider: between the large window and the stack (`master`), or the two
    /// columns on the screen (`scrolling`).
    fn grow_divider(&mut self, l: usize, want_h: bool, in_a: Option<bool>, delta: f64) {
        let wins = self.ribbon.as_ref().map_or_else(|| self.windows(), |r| r.shown.clone());
        let leaves: Vec<usize> = wins.iter().filter_map(|w| self.leaf_of(*w)).collect();
        let [first, .., last] = leaves[..] else { return };
        let (a, b) = (self.node(first).bbox, self.node(last).bbox);
        if (b.x > a.x) != want_h || in_a.is_some_and(|x| x != (l == first)) {
            return;
        }
        // (From what is shown: a minimum may hold it away from its share.)
        let (size, other) = if want_h { (a.w, b.w) } else { (a.h, b.h) };
        let grown = size as f64 + if l == first { delta } else { -delta };
        let share = (grown / (size + other).max(1) as f64).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        match &mut self.ribbon {
            Some(ribbon) => ribbon.widths.extend([(wins[0], share), (wins[1], 1.0 - share)]),
            None => self.master = Some(share),
        }
    }

    fn last_leaf(&self, mut i: usize) -> usize {
        loop {
            match self.node(i).kind {
                Kind::Leaf(_) => return i,
                Kind::Split { b, .. } => i = b,
            }
        }
    }

    fn auto_orientation(&self, bbox: Rect) -> bool {
        // Split top/bottom when h * multiplier > w.
        bbox.h as f64 * self.split_width_multiplier <= bbox.w as f64
    }

    pub fn remove(&mut self, w: WinId) -> bool {
        let Some(l) = self.leaf_of(w) else { return false };
        self.kept.retain(|(x, _)| *x != w);
        if self.last_inserted == Some(w) {
            self.last_inserted = None;
        }
        let Some(p) = self.node(l).parent else {
            self.nodes[l] = None;
            self.free.push(l);
            self.root = None;
            return true;
        };
        let Kind::Split { a, b, .. } = self.node(p).kind else {
            unreachable!()
        };
        let s = if a == l { b } else { a };
        // Hoist sibling into the parent slot so grand-parent links stay valid.
        let s_kind = self.node(s).kind.clone();
        if let Kind::Split { a: sa, b: sb, .. } = s_kind {
            self.node_mut(sa).parent = Some(p);
            self.node_mut(sb).parent = Some(p);
        }
        self.node_mut(p).kind = s_kind;
        for i in [l, s] {
            self.nodes[i] = None;
            self.free.push(i);
        }
        true
    }

    /// `x` and `y` change places (`x` is the one moved).
    pub fn swap(&mut self, x: WinId, y: WinId) {
        let (Some(a), Some(b)) = (self.leaf_of(x), self.leaf_of(y)) else {
            return;
        };
        self.see(x);
        self.node_mut(a).kind = Kind::Leaf(y);
        self.node_mut(b).kind = Kind::Leaf(x);
    }

    /// Flip the orientation of the split containing `w` and pin it (`dwindle` only).
    pub fn toggle_split(&mut self, w: WinId) {
        if self.ordered() {
            return;
        }
        let Some((p, _)) = self.leaf_of(w).and_then(|l| self.split_above(l)) else {
            return;
        };
        if let Kind::Split { horizontal, auto, .. } = &mut self.node_mut(p).kind {
            *horizontal = !*horizontal;
            *auto = false;
        }
    }

    /// Grow `w` by (dx, dy) pixels by moving the nearest matching dividers (`resizeactive`).
    pub fn resize(&mut self, w: WinId, dx: i32, dy: i32) {
        let Some(l) = self.leaf_of(w) else { return };
        for (delta, want_h) in [(dx, true), (dy, false)] {
            if delta != 0 {
                self.grow_at(l, want_h, None, delta as f64);
            }
        }
    }

    /// Compute window rects (visible frame, gaps applied) and cache node boxes.
    pub fn layout(&mut self, area: Rect, gaps: Gaps) -> Vec<(WinId, Rect)> {
        self.layout_min(area, gaps, &|_| (0, 0))
    }

    /// `layout`, giving each window at least `min(w)` (frame width, height; 0 = no minimum)
    /// when its split allows it: the room is taken from the other side of each split.
    pub fn layout_min(&mut self, area: Rect, gaps: Gaps, min: &dyn Fn(WinId) -> (i32, i32)) -> Vec<(WinId, Rect)> {
        let outer = area.shrink(gaps.outer);
        let mut out = Vec::new();
        if let Some(ratio) = self.master {
            out = self.layout_master(ratio, outer, gaps.inner, min);
        } else if self.ribbon.is_some() {
            out = self.layout_ribbon(outer, gaps, min);
        } else if let Some(r) = self.root.filter(|r| self.shows(*r)) {
            self.turn(r, outer);
            self.layout_node(r, outer, gaps.inner, min, &mut out);
        }
        for (_, r) in out.iter_mut() {
            let inset = Insets {
                l: if r.x > outer.x { gaps.inner } else { 0 },
                t: if r.y > outer.y { gaps.inner } else { 0 },
                r: if r.right() < outer.right() { gaps.inner } else { 0 },
                b: if r.bottom() < outer.bottom() { gaps.inner } else { 0 },
            };
            *r = r.inset(inset);
        }
        out
    }

    /// The boxes in `master` mode: the stack beside the first window, or below it on a vertical screen.
    fn layout_master(
        &mut self,
        ratio: f64,
        area: Rect,
        gap: i32,
        min: &dyn Fn(WinId) -> (i32, i32),
    ) -> Vec<(WinId, Rect)> {
        let wins = self.windows();
        let leaves: Vec<usize> = wins.iter().filter_map(|w| self.leaf_of(*w)).collect();
        let beside = self.auto_orientation(area);
        // Of each window: across the divider, then along it.
        let mins: Vec<(i32, i32)> = leaves
            .iter()
            .map(|l| self.min_size(*l, gap, min))
            .map(|(w, h)| if beside { (w, h) } else { (h, w) })
            .collect();
        let (total, length) = if beside { (area.w, area.h) } else { (area.h, area.w) };
        let mut boxes = vec![area];
        if let [first, stack @ ..] = &mins[..] {
            if let Some(widest) = stack.iter().map(|m| m.0).max() {
                let size = fit((total as f64 * ratio).round() as i32, first.0, widest, total);
                let (large, mut rest) = halves(area, beside, size);
                boxes = vec![large];
                for part in shares(length, &stack.iter().map(|m| m.1).collect::<Vec<_>>()) {
                    let (tile, left) = halves(rest, !beside, part);
                    boxes.push(tile);
                    rest = left;
                }
            }
        }
        for (l, bbox) in leaves.iter().zip(&boxes) {
            self.node_mut(*l).bbox = *bbox;
        }
        wins.into_iter().zip(boxes).collect()
    }

    /// The boxes in `scrolling` mode of the columns on the screen: two, or one when their minimums do not
    /// leave room for both. It scrolls no more than `Ribbon::seen` needs.
    // shortcut: two columns whatever the screen, an option for their number if a very wide one needs it.
    fn layout_ribbon(&mut self, area: Rect, gaps: Gaps, min: &dyn Fn(WinId) -> (i32, i32)) -> Vec<(WinId, Rect)> {
        let wins = self.windows();
        let leaves: Vec<usize> = wins.iter().filter_map(|w| self.leaf_of(*w)).collect();
        let beside = self.auto_orientation(area);
        let total = if beside { area.w } else { area.h };
        let mins: Vec<i32> = leaves
            .iter()
            .map(|l| self.min_size(*l, gaps.inner, min))
            .map(|(w, h)| if beside { w } else { h }.max(floor(total)))
            .collect();
        let places = self.places();
        let Some(ribbon) = self.ribbon.as_mut().filter(|_| !wins.is_empty()) else {
            return Vec::new();
        };
        ribbon.widths.retain(|w, _| places.contains(w));
        let at = |w: &WinId| wins.iter().position(|x| x == w);
        // How many are shown when `i` is the first one.
        let count = |i: usize| {
            if i + 1 < wins.len() && mins[i] + mins[i + 1] <= total {
                2
            } else {
                1
            }
        };
        let mut first = ribbon.shown.iter().filter_map(at).min().unwrap_or(0);
        if let Some(seen) = ribbon.seen.as_ref().and_then(at) {
            if seen < first {
                first = seen;
            } else if seen >= first + count(first) {
                first = if count(seen - 1) == 2 { seen - 1 } else { seen };
            }
        }
        // (No empty room after the last one.)
        if first > 0 && first + 1 == wins.len() && count(first - 1) == 2 {
            first -= 1;
        }
        let shown = first..first + count(first);
        let width = |i: usize| ribbon.widths.get(&wins[i]).copied().unwrap_or(0.5);
        let mut boxes = vec![area; wins.len()];
        if shown.len() == 2 {
            let share = width(first) / (width(first) + width(first + 1));
            let size = fit(
                (total as f64 * share).round() as i32,
                mins[first],
                mins[first + 1],
                total,
            );
            (boxes[first], boxes[first + 1]) = halves(area, beside, size);
        }
        // The others follow them out of the screen, on either side.
        let size = |i: usize| (total as f64 * width(i)).round() as i32;
        let column = |from: i32, size: i32| match beside {
            true => Rect::new(from, area.y, size, area.h),
            false => Rect::new(area.x, from, area.w, size),
        };
        let out = area.shrink(-gaps.outer);
        let (mut left, mut right) = if beside {
            (out.x, out.right())
        } else {
            (out.y, out.bottom())
        };
        for i in (0..shown.start).rev() {
            left -= size(i);
            boxes[i] = column(left, size(i));
        }
        for (i, after) in boxes.iter_mut().enumerate().skip(shown.end) {
            *after = column(right, size(i));
            right += size(i);
        }
        ribbon.shown = wins[shown.clone()].to_vec();
        for (l, bbox) in leaves.iter().zip(&boxes) {
            self.node_mut(*l).bbox = *bbox;
        }
        wins.into_iter()
            .zip(boxes)
            .skip(shown.start)
            .take(shown.len())
            .collect()
    }

    /// Before `layout_node`, which asks a side for its minimum as its splits are turned: those that
    /// choose their orientation anew take the one for the box they get, were there no minimum. Left
    /// as in their last box, they would ask for too much and move the divider for good.
    fn turn(&mut self, i: usize, bbox: Rect) {
        let natural = self.auto_orientation(bbox);
        let last = self.node(i).bbox;
        let anew = last.is_empty() || !self.preserve_split && self.auto_orientation(last) != natural;
        let Kind::Split {
            a,
            b,
            horizontal,
            ratio,
            auto,
            ..
        } = self.node(i).kind
        else {
            return;
        };
        let turned = if auto && anew { natural } else { horizontal };
        match (self.shows(a), self.shows(b)) {
            (true, false) => return self.turn(a, bbox),
            (false, true) => return self.turn(b, bbox),
            _ => {}
        }
        if let Kind::Split { horizontal, .. } = &mut self.node_mut(i).kind {
            *horizontal = turned;
        }
        let total = if turned { bbox.w } else { bbox.h };
        let (ra, rb) = halves(bbox, turned, (total as f64 * ratio).round() as i32);
        self.turn(a, ra);
        self.turn(b, rb);
    }

    fn layout_node(
        &mut self,
        i: usize,
        bbox: Rect,
        gap: i32,
        min: &dyn Fn(WinId) -> (i32, i32),
        out: &mut Vec<(WinId, Rect)>,
    ) {
        // Only places kept on one side: all the room for the other one, the split left as it is.
        if let Kind::Split { a, b, .. } = self.node(i).kind {
            match (self.shows(a), self.shows(b)) {
                (true, false) => return self.layout_node(a, bbox, gap, min, out),
                (false, true) => return self.layout_node(b, bbox, gap, min, out),
                _ => {}
            }
        }
        let auto_h = self.auto_orientation(bbox);
        let preserve = self.preserve_split;
        let first = self.node(i).bbox.is_empty();
        self.node_mut(i).bbox = bbox;
        let (a, b, cur_h, r, auto) = match self.node(i).kind {
            Kind::Leaf(w) => {
                out.push((w, bbox));
                return;
            }
            Kind::Split {
                a,
                b,
                horizontal,
                ratio,
                auto,
                ..
            } => (a, b, horizontal, ratio, auto),
        };
        let (ma, mb) = (self.min_size(a, gap, min), self.min_size(b, gap, min));
        let fits = |h: bool| {
            let (x, y, t) = if h { (ma.0, mb.0, bbox.w) } else { (ma.1, mb.1, bbox.h) };
            let fl = floor(t);
            x.max(fl) + y.max(fl) <= t
        };
        let mut h = cur_h;
        // preserve_split: an automatic split keeps what its first real box decided. Not stored
        // as pinned (that is `togglesplit`): turning the option off recomputes it again.
        if auto && (!preserve || first) {
            h = auto_h;
            // The other orientation when only it leaves both sides their minimum.
            if !fits(h) && fits(!h) {
                h = !h;
            }
        }
        if let Kind::Split { horizontal, .. } = &mut self.node_mut(i).kind {
            *horizontal = h;
        }
        let (total, mins) = if h {
            (bbox.w, (ma.0, mb.0))
        } else {
            (bbox.h, (ma.1, mb.1))
        };
        let want = (total as f64 * r).round() as i32;
        let size_a = fit(want, mins.0, mins.1, total);
        if size_a != want && total > 0 {
            // A minimum moved the divider: keep the ratio where it is shown, so that resizing
            // back acts at once (no invisible slack to take up first).
            if let Kind::Split { ratio, .. } = &mut self.node_mut(i).kind {
                *ratio = (size_a as f64 / total as f64).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
            }
        }
        let (ra, rb) = halves(bbox, h, size_a);
        self.layout_node(a, ra, gap, min, out);
        self.layout_node(b, rb, gap, min, out);
    }

    /// Smallest box (w, h) the subtree at `i` needs for its windows' minimums (gaps included).
    fn min_size(&self, i: usize, gap: i32, min: &dyn Fn(WinId) -> (i32, i32)) -> (i32, i32) {
        match self.node(i).kind {
            Kind::Leaf(w) if self.is_kept(w) => (0, 0),
            Kind::Leaf(w) => {
                let (mw, mh) = min(w);
                // A box loses up to a gap on each side to the inner gaps.
                let pad = |v: i32| if v > 0 { v + 2 * gap } else { 0 };
                (pad(mw), pad(mh))
            }
            Kind::Split { a, b, horizontal, .. } => {
                let (aw, ah) = self.min_size(a, gap, min);
                let (bw, bh) = self.min_size(b, gap, min);
                if horizontal {
                    (aw + bw, ah.max(bh))
                } else {
                    (aw.max(bw), ah + bh)
                }
            }
        }
    }

    /// Neighbouring window in a direction, based on the last layout.
    pub fn neighbor(&self, w: WinId, dir: Direction) -> Option<WinId> {
        let rects: Vec<(WinId, Rect)> = self
            .nodes
            .iter()
            .flatten()
            .filter_map(|n| match n.kind {
                Kind::Leaf(x) if !self.is_kept(x) => Some((x, n.bbox)),
                _ => None,
            })
            .collect();
        let cur = rects.iter().find(|(x, _)| *x == w)?.1;
        pick_neighbor(&cur, &rects, dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 1920, 1080);
    const NOGAPS: Gaps = Gaps { inner: 0, outer: 0 };

    fn rect_of(l: &[(WinId, Rect)], w: WinId) -> Rect {
        l.iter().find(|(x, _)| *x == w).unwrap().1
    }

    #[test]
    fn preserve_split_can_be_turned_off_on_open_windows() {
        let portrait = Rect::new(0, 0, 1080, 1920);
        let mut d = Dwindle::new();
        d.preserve_split = true;
        d.insert(1, None);
        d.layout(AREA, NOGAPS);
        d.insert(2, Some(1));
        d.layout(AREA, NOGAPS);
        // Kept side by side on a portrait box...
        assert_eq!(rect_of(&d.layout(portrait, NOGAPS), 2), Rect::new(540, 0, 540, 1920));
        // ...until the option is turned off: recomputed, stacked.
        d.preserve_split = false;
        assert_eq!(rect_of(&d.layout(portrait, NOGAPS), 2), Rect::new(0, 960, 1080, 960));
    }

    #[test]
    fn single_fills_area() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        assert_eq!(d.layout(AREA, NOGAPS), vec![(1, AREA)]);
    }

    #[test]
    fn new_window_goes_on_the_mouse_side() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        d.layout(AREA, NOGAPS);
        // Mouse on the left half: the new window takes the left.
        d.insert_toward(2, Some(1), Some((100, 500)));
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2), Rect::new(0, 0, 960, 1080));
        assert_eq!(rect_of(&l, 1), Rect::new(960, 0, 960, 1080));
        // 1 (right half, portrait): split top/bottom, mouse on the top half.
        d.insert_toward(3, Some(1), Some((1500, 100)));
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 3), Rect::new(960, 0, 960, 540));
        assert_eq!(rect_of(&l, 1), Rect::new(960, 540, 960, 540));
        // Right / bottom half: as without the mouse.
        d.insert_toward(4, Some(2), Some((900, 1000)));
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 4), Rect::new(0, 540, 960, 540));
    }

    #[test]
    fn dwindle_spiral() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        d.layout(AREA, NOGAPS);
        d.insert(2, Some(1));
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 1), Rect::new(0, 0, 960, 1080));
        assert_eq!(rect_of(&l, 2), Rect::new(960, 0, 960, 1080));
        d.insert(3, Some(2));
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2), Rect::new(960, 0, 960, 540));
        assert_eq!(rect_of(&l, 3), Rect::new(960, 540, 960, 540));
    }

    #[test]
    fn remove_hoists_sibling() {
        let mut d = Dwindle::new();
        for (w, t) in [(1, None), (2, Some(1)), (3, Some(2))] {
            d.insert(w, t);
            d.layout(AREA, NOGAPS);
        }
        assert!(d.remove(2));
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 3), Rect::new(960, 0, 960, 1080));
        assert!(d.remove(1));
        assert_eq!(d.layout(AREA, NOGAPS), vec![(3, AREA)]);
        assert!(d.remove(3));
        assert!(d.is_empty());
        d.insert(4, None);
        assert_eq!(d.len(), 1);
    }

    #[test]
    fn gaps_inner_and_outer() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        d.insert(2, Some(1));
        let l = d.layout(AREA, Gaps { inner: 5, outer: 20 });
        assert_eq!(rect_of(&l, 1), Rect::new(20, 20, 935, 1040));
        assert_eq!(rect_of(&l, 2), Rect::new(965, 20, 935, 1040));
    }

    #[test]
    fn insert_beside_and_edge_resize() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        d.insert(2, Some(1));
        d.layout(AREA, NOGAPS);
        // Drop 2 above 1.
        d.insert_beside(2, 1, Direction::Up);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2), Rect::new(0, 0, 1920, 540));
        assert_eq!(rect_of(&l, 1), Rect::new(0, 540, 1920, 540));
        // Drag 2's bottom border down by 108 px.
        d.resize_edge(2, Direction::Down, 108);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2).h, 648);
        // Drag 1's top border (same divider) back up.
        d.resize_edge(1, Direction::Up, -108);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2).h, 540);
        // An edge on the monitor border has no divider: no-op.
        d.resize_edge(1, Direction::Down, 50);
        assert_eq!(d.layout(AREA, NOGAPS), l);
    }

    #[test]
    fn minimum_sizes_take_room_from_the_neighbour() {
        let mut d = Dwindle::new();
        for (w, t) in [(1, None), (2, Some(1)), (3, Some(2))] {
            d.insert(w, t);
            d.layout(AREA, NOGAPS);
        }
        // 2 (top right) needs 1200 px: the left/right divider moves, 3 below follows.
        let min = |w| if w == 2 { (1200, 0) } else { (0, 0) };
        let l = d.layout_min(AREA, NOGAPS, &min);
        assert_eq!(rect_of(&l, 1).w, 720);
        assert_eq!(rect_of(&l, 2).w, 1200);
        assert_eq!(rect_of(&l, 3).w, 1200);
        // Inner gaps do not eat into the minimum.
        let l = d.layout_min(AREA, Gaps { inner: 5, outer: 0 }, &min);
        assert!(rect_of(&l, 2).w >= 1200);
        // Both too wide to sit side by side: an automatic split stacks them instead.
        let both = |w| if w == 1 || w == 2 { (1500, 0) } else { (0, 0) };
        let l = d.layout_min(AREA, NOGAPS, &both);
        assert!(rect_of(&l, 1).w >= 1500 && rect_of(&l, 2).w >= 1500, "{l:?}");
        // A pinned split cannot turn: the room is shared in proportion.
        let mut p = Dwindle::new();
        p.insert(1, None);
        p.insert_beside(2, 1, Direction::Right);
        let l = p.layout_min(AREA, NOGAPS, &both);
        assert_eq!(rect_of(&l, 1).w, 960);
        // No minimum: unchanged.
        assert_eq!(d.layout_min(AREA, NOGAPS, &|_| (0, 0)), d.layout(AREA, NOGAPS));
    }

    #[test]
    fn a_window_goes_where_every_minimum_is_kept() {
        let min = |_| (700, 400);
        let mut d = Dwindle::new();
        d.preserve_split = true;
        d.insert(1, None);
        d.insert(2, Some(1));
        d.layout(AREA, NOGAPS);
        // Asked side by side with 2 (960 wide): stacked instead, still beside it.
        let spot = Spot {
            beside: 2,
            horizontal: true,
            first: true,
        };
        assert_eq!(d.insert_fitting(3, Some(spot), AREA, NOGAPS, &min), Some(2));
        let l = d.layout_min(AREA, NOGAPS, &min);
        assert_eq!(rect_of(&l, 3), Rect::new(960, 0, 960, 540));
        // No room left beside 2: in the largest tile, 1.
        assert_eq!(d.insert_fitting(4, Some(spot), AREA, NOGAPS, &min), Some(1));
        // Full: nothing changes.
        let full = d.shape();
        assert_eq!(d.insert_fitting(5, None, AREA, NOGAPS, &min), None);
        assert_eq!(d.shape(), full);
        assert!(d.fits(AREA, NOGAPS, &min));
        // Alone, but larger than the screen.
        assert_eq!(
            Dwindle::new().insert_fitting(1, None, AREA, NOGAPS, &|_| (2000, 0)),
            None
        );
    }

    #[test]
    fn a_spot_is_beside_a_single_window() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        assert_eq!(d.spot(1), None);
        d.insert_beside(2, 1, Direction::Up);
        let spot = Spot {
            beside: 1,
            horizontal: false,
            first: true,
        };
        assert_eq!(d.spot(2), Some(spot));
        d.insert_beside(3, 1, Direction::Right);
        assert_eq!(d.spot(2), None);
    }

    #[test]
    fn resizing_back_from_a_minimum_acts_at_once() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        d.insert(2, Some(1));
        let min = |w| if w == 2 { (800, 0) } else { (0, 0) };
        d.layout_min(AREA, NOGAPS, &min);
        // 1 pushes far beyond what 2 allows (2 stays 800 wide)...
        for _ in 0..10 {
            d.resize_edge(1, Direction::Right, 100);
            let l = d.layout_min(AREA, NOGAPS, &min);
            assert!(rect_of(&l, 2).w >= 800);
        }
        assert_eq!(rect_of(&d.layout_min(AREA, NOGAPS, &min), 2).w, 800);
        // ...then the first step back moves the divider.
        d.resize_edge(1, Direction::Right, -50);
        let l = d.layout_min(AREA, NOGAPS, &min);
        assert_eq!(rect_of(&l, 2).w, 850);
    }

    /// 1 on the left, 2 above 3 on the right, the left side 1200 px wide.
    fn three() -> Dwindle {
        let mut d = Dwindle::new();
        d.preserve_split = true;
        for (w, t) in [(1, None), (2, Some(1)), (3, Some(2))] {
            d.insert(w, t);
            d.layout(AREA, NOGAPS);
        }
        d.resize(1, 240, 0);
        d
    }

    #[test]
    fn a_kept_place_is_taken_back_in_any_order() {
        let before = three().layout(AREA, NOGAPS);
        for order in [[1, 2, 3], [1, 3, 2], [2, 1, 3], [2, 3, 1], [3, 1, 2], [3, 2, 1]] {
            let mut d = three();
            d.layout(AREA, NOGAPS);
            for (i, w) in [2, 1, 3].into_iter().enumerate() {
                d.keep_place(w);
                assert!(!d.contains(w));
                // The others share the whole screen.
                let l = d.layout(AREA, NOGAPS);
                assert_eq!((l.len(), d.len()), (2 - i, 2 - i));
                let area: i64 = l.iter().map(|(_, r)| r.area()).sum();
                assert_eq!(area, if i == 2 { 0 } else { AREA.area() });
            }
            assert!(d.is_empty());
            for w in order {
                d.insert(w, None);
                d.layout(AREA, NOGAPS);
            }
            assert_eq!(d.layout(AREA, NOGAPS), before, "{order:?}");
        }
    }

    #[test]
    fn a_kept_place_follows_the_others() {
        // The window beside it closes: its place is all that side.
        let mut d = three();
        d.keep_place(2);
        d.layout(AREA, NOGAPS);
        d.remove(3);
        d.layout(AREA, NOGAPS);
        d.insert(2, None);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2), Rect::new(1200, 0, 720, 1080));
        d.keep_place(1);
        d.layout(AREA, NOGAPS);
        // Alone on the screen: no divider to move nor to turn, no neighbour.
        let shape = d.shape();
        d.resize(2, 100, 100);
        d.toggle_split(2);
        assert_eq!(d.shape(), shape);
        assert_eq!((d.neighbor(2, Direction::Left), d.spot(2)), (None, None));
        d.insert(1, None);
        assert_eq!(d.layout(AREA, NOGAPS), l);
        // Closed while its place is kept: nothing is left of it.
        d.keep_place(1);
        assert!(d.remove(1));
        assert_eq!(d.places(), vec![2]);
        d.insert(1, None);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 1), Rect::new(960, 0, 960, 1080));
    }

    #[test]
    fn a_split_made_meanwhile_turns_when_the_place_is_taken_back() {
        let mut d = Dwindle::new();
        d.preserve_split = true;
        d.insert(1, None);
        d.layout(AREA, NOGAPS);
        d.insert(2, Some(1));
        d.layout(AREA, NOGAPS);
        d.keep_place(2);
        d.layout(AREA, NOGAPS);
        // 3 opens beside 1, on the whole screen: side by side.
        d.insert(3, Some(1));
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 3), Rect::new(960, 0, 960, 1080));
        // 2 back in the right half: 1 and 3 share the left one, one above the other.
        d.insert(2, None);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2), Rect::new(960, 0, 960, 1080));
        assert_eq!(rect_of(&l, 1), Rect::new(0, 0, 960, 540));
        assert_eq!(rect_of(&l, 3), Rect::new(0, 540, 960, 540));
        // Made before, a split stays as it was.
        d.keep_place(2);
        d.layout(AREA, NOGAPS);
        d.insert(2, None);
        assert_eq!(d.layout(AREA, NOGAPS), l);
    }

    #[test]
    fn a_place_taken_back_has_its_size_whatever_the_others_need() {
        // Side by side, two of them need more than the half of the screen; one above the other, not.
        let min = |_| (600, 400);
        for preserve in [true, false] {
            let mut d = Dwindle::new();
            d.preserve_split = preserve;
            d.insert(1, None);
            d.layout_min(AREA, NOGAPS, &min);
            d.insert(2, Some(1));
            d.layout_min(AREA, NOGAPS, &min);
            d.keep_place(2);
            d.layout_min(AREA, NOGAPS, &min);
            d.insert(3, Some(1));
            d.layout_min(AREA, NOGAPS, &min);
            d.insert(2, None);
            let l = d.layout_min(AREA, NOGAPS, &min);
            assert_eq!(rect_of(&l, 2), Rect::new(960, 0, 960, 1080), "{preserve}");
            assert_eq!(rect_of(&l, 3), Rect::new(0, 540, 960, 540), "{preserve}");
        }
    }

    #[test]
    fn a_kept_place_asks_for_no_minimum() {
        let min = |_| (900, 600);
        let mut d = Dwindle::new();
        d.insert(1, None);
        d.insert(2, Some(1));
        assert!(d.fits(AREA, NOGAPS, &min));
        d.insert(3, Some(2));
        assert!(!d.fits(AREA, NOGAPS, &min));
        d.keep_place(3);
        assert!(d.fits(AREA, NOGAPS, &min));
        // Beside 2 alone, whatever the place kept between them.
        assert_eq!(d.spot(1).map(|s| (s.beside, s.first)), Some((2, true)));
    }

    #[test]
    fn swap_toggle_resize_neighbor() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        d.insert(2, Some(1));
        d.layout(AREA, NOGAPS);
        assert_eq!(d.neighbor(1, Direction::Right), Some(2));
        assert_eq!(d.neighbor(2, Direction::Left), Some(1));
        d.swap(1, 2);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2).x, 0);
        d.resize(2, 192, 0);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2).w, 1152);
        d.resize(1, 192, 0); // window in `b` grows leftwards
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 1).w, 960);
        d.toggle_split(1);
        let l = d.layout(AREA, NOGAPS);
        assert_eq!(rect_of(&l, 2), Rect::new(0, 0, 1920, 540));
    }

    /// 1 the large one, 2 to 4 stacked, opened one after the other.
    fn master() -> Dwindle {
        let mut d = Dwindle::new();
        d.master = Some(0.6);
        for w in 1..=4 {
            d.insert(w, Some(w - 1));
            d.layout(AREA, NOGAPS);
        }
        d
    }

    #[test]
    fn master_has_a_large_window_and_a_stack() {
        let mut d = master();
        let tile = |i| Rect::new(1152, 360 * i, 768, 360);
        let large = Rect::new(0, 0, 1152, 1080);
        let shown = [(1, large), (2, tile(0)), (3, tile(1)), (4, tile(2))];
        assert_eq!(d.layout(AREA, NOGAPS), shown);
        // Above the stack on a vertical screen.
        let l = d.layout(Rect::new(0, 0, 1000, 2000), NOGAPS);
        assert_eq!(rect_of(&l, 1), Rect::new(0, 0, 1000, 1200));
        assert_eq!(rect_of(&l, 2), Rect::new(0, 1200, 333, 800));
        d.layout(AREA, NOGAPS);
        // A new one goes to the stack, even with the mouse on the left of the large one.
        d.insert_toward(5, Some(1), Some((10, 10)));
        assert_eq!(d.windows(), [1, 5, 2, 3, 4]);
        d.remove(5);
        // From the stack to the large place, and back.
        d.layout(AREA, NOGAPS);
        assert_eq!(d.neighbor(3, Direction::Left), Some(1));
        d.swap(3, 1);
        assert_eq!(rect_of(&d.layout(AREA, NOGAPS), 3), large);
        d.swap(3, 1);
        // Minimized, it leaves the place to the next one and finds it again.
        d.keep_place(1);
        assert_eq!(rect_of(&d.layout(AREA, NOGAPS), 2), large);
        d.insert(1, None);
        assert_eq!(d.layout(AREA, NOGAPS), shown);
        d.remove(1);
        d.remove(3);
        d.remove(4);
        assert_eq!(d.layout(AREA, NOGAPS), [(2, AREA)]);
    }

    #[test]
    fn master_is_resized_by_its_only_divider() {
        let mut d = master();
        d.resize(3, 192, 50); // In the stack: wider, towards the left; its height is shared.
        let l = d.layout(AREA, NOGAPS);
        assert_eq!((rect_of(&l, 1).w, rect_of(&l, 3)), (960, Rect::new(960, 360, 960, 360)));
        d.resize_edge(1, Direction::Right, 100);
        d.resize_edge(1, Direction::Left, 100);
        d.resize_edge(3, Direction::Down, 100);
        assert_eq!(rect_of(&d.layout(AREA, NOGAPS), 1).w, 1060);
        // A minimum moves the divider only as long as it is there, and resizing starts from there.
        let min = |w| if w == 2 { (1200, 500) } else { (0, 0) };
        let l = d.layout_min(AREA, NOGAPS, &min);
        assert_eq!(rect_of(&l, 2), Rect::new(720, 0, 1200, 500));
        assert_eq!((rect_of(&l, 3).h, rect_of(&l, 4).h), (290, 290));
        assert_eq!(rect_of(&d.layout(AREA, NOGAPS), 1).w, 1060);
        d.layout_min(AREA, NOGAPS, &min);
        d.resize(1, -20, 0);
        assert_eq!(rect_of(&d.layout_min(AREA, NOGAPS, &min), 1).w, 700);
        // No room for all of them: nobody is given nothing, and it is known.
        let tall = |w| if w == 1 { (0, 0) } else { (0, 500) };
        assert!(!d.fits(AREA, NOGAPS, &tall));
        assert!(d.layout_min(AREA, NOGAPS, &tall).iter().all(|(_, r)| r.h >= 300));
    }

    #[test]
    fn the_splits_wait_while_in_master() {
        let mut d = three();
        d.toggle_split(1);
        d.resize(1, 0, 100);
        let before = d.layout(AREA, NOGAPS);
        d.master = Some(MASTER_RATIO);
        d.layout(AREA, NOGAPS);
        d.toggle_split(1);
        d.resize(1, 100, 0);
        d.layout(AREA, NOGAPS);
        // Opened meanwhile, 4 then splits as if it had just been.
        d.insert_beside(4, 3, Direction::Right);
        d.layout(AREA, NOGAPS);
        d.master = None;
        let mut fresh = d.clone();
        let l = d.layout(AREA, NOGAPS);
        let (three, four) = (rect_of(&l, 3), rect_of(&l, 4));
        let was = rect_of(&before, 3);
        assert_eq!(
            (three.w + four.w, three.h),
            (was.w, was.h),
            "side by side: wider than high"
        );
        fresh.remove(4);
        assert_eq!(fresh.layout(AREA, NOGAPS), before);
    }
}
