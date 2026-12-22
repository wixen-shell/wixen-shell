//! Dwindle layout: a binary tree where each new window splits the focused one,
//! orientation following the box aspect ratio.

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
    /// `dwindle:preserve_split`: never recompute orientation automatically.
    pub preserve_split: bool,
    /// `dwindle:split_width_multiplier`.
    pub split_width_multiplier: f64,
}

/// The tree as it is, without its node bookkeeping (saved between two runs).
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

    pub fn contains(&self, w: WinId) -> bool {
        self.leaf_of(w).is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    pub fn len(&self) -> usize {
        self.windows().len()
    }

    /// Windows in tree order (left/top first).
    pub fn windows(&self) -> Vec<WinId> {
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

    /// Insert `w` by splitting `target` (or the last inserted window). New window goes right/bottom.
    pub fn insert(&mut self, w: WinId, target: Option<WinId>) {
        self.insert_toward(w, target, None);
    }

    /// `insert`, the new window going on the half of the split box `at` (the mouse) is in:
    /// left/top or right/bottom.
    pub fn insert_toward(&mut self, w: WinId, target: Option<WinId>, at: Option<(i32, i32)>) {
        if self.contains(w) {
            return;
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
            .unwrap_or_else(|| self.last_leaf(root));
        let bbox = self.node(t).bbox;
        let horizontal = self.auto_orientation(bbox);
        let first = at.is_some_and(|(x, y)| {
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
        self.node_mut(t).kind = Kind::Split {
            a,
            b,
            horizontal,
            ratio: 0.5,
            auto,
        };
        self.last_inserted = Some(w);
    }

    /// Where `w` is, when it shares a split with a single window.
    pub fn spot(&self, w: WinId) -> Option<Spot> {
        let l = self.leaf_of(w)?;
        let Kind::Split { a, b, horizontal, .. } = self.node(self.node(l).parent?).kind else {
            return None;
        };
        match self.node(if a == l { b } else { a }).kind {
            Kind::Leaf(beside) => Some(Spot {
                beside,
                horizontal,
                first: a == l,
            }),
            Kind::Split { .. } => None,
        }
    }

    /// Whether every window gets its minimum `min` (as `layout_min`) once laid out in `area`.
    pub fn fits(&self, area: Rect, gaps: Gaps, min: &dyn Fn(WinId) -> (i32, i32)) -> bool {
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
        let mut child = l;
        while let Some(p) = self.node(child).parent {
            let bbox = self.node(p).bbox;
            if let Kind::Split {
                a, horizontal, ratio, ..
            } = &mut self.node_mut(p).kind
            {
                if *horizontal == want_h && in_a.is_none_or(|x| (*a == child) == x) {
                    let span = if want_h { bbox.w } else { bbox.h }.max(1) as f64;
                    let d = delta / span;
                    *ratio = if *a == child { *ratio + d } else { *ratio - d }.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
                    return;
                }
            }
            child = p;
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

    pub fn swap(&mut self, x: WinId, y: WinId) {
        let (Some(a), Some(b)) = (self.leaf_of(x), self.leaf_of(y)) else {
            return;
        };
        self.node_mut(a).kind = Kind::Leaf(y);
        self.node_mut(b).kind = Kind::Leaf(x);
    }

    /// Flip the orientation of the split containing `w` and pin it.
    pub fn toggle_split(&mut self, w: WinId) {
        let Some(p) = self.leaf_of(w).and_then(|l| self.node(l).parent) else {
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
        if let Some(r) = self.root {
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

    fn layout_node(
        &mut self,
        i: usize,
        bbox: Rect,
        gap: i32,
        min: &dyn Fn(WinId) -> (i32, i32),
        out: &mut Vec<(WinId, Rect)>,
    ) {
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
        let (ra, rb) = if h {
            (
                Rect::new(bbox.x, bbox.y, size_a, bbox.h),
                Rect::new(bbox.x + size_a, bbox.y, bbox.w - size_a, bbox.h),
            )
        } else {
            (
                Rect::new(bbox.x, bbox.y, bbox.w, size_a),
                Rect::new(bbox.x, bbox.y + size_a, bbox.w, bbox.h - size_a),
            )
        };
        self.layout_node(a, ra, gap, min, out);
        self.layout_node(b, rb, gap, min, out);
    }

    /// Smallest box (w, h) the subtree at `i` needs for its windows' minimums (gaps included).
    fn min_size(&self, i: usize, gap: i32, min: &dyn Fn(WinId) -> (i32, i32)) -> (i32, i32) {
        match self.node(i).kind {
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
                Kind::Leaf(x) => Some((x, n.bbox)),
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
}
