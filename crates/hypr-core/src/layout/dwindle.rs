//! Dwindle layout: a binary tree where each new window splits the focused one,
//! orientation following the box aspect ratio (like Hyprland's dwindle).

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
    /// Hyprland `dwindle:preserve_split`: never recompute orientation automatically.
    pub preserve_split: bool,
    /// Hyprland `dwindle:split_width_multiplier`.
    pub split_width_multiplier: f64,
}

pub const MIN_RATIO: f64 = 0.05;

impl Dwindle {
    pub fn new() -> Self {
        Self { split_width_multiplier: 1.0, ..Default::default() }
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
        self.nodes.iter().position(|n| matches!(n, Some(Node { kind: Kind::Leaf(x), .. }) if *x == w))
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
        if self.contains(w) {
            return;
        }
        let Some(root) = self.root else {
            let i = self.alloc(Node { parent: None, kind: Kind::Leaf(w), bbox: Rect::default() });
            self.root = Some(i);
            self.last_inserted = Some(w);
            return;
        };
        let t = target
            .and_then(|t| self.leaf_of(t))
            .or_else(|| self.last_inserted.and_then(|t| self.leaf_of(t)))
            .unwrap_or_else(|| self.last_leaf(root));
        let (old_kind, bbox) = {
            let n = self.node(t);
            (n.kind.clone(), n.bbox)
        };
        let a = self.alloc(Node { parent: Some(t), kind: old_kind, bbox });
        let b = self.alloc(Node { parent: Some(t), kind: Kind::Leaf(w), bbox });
        let horizontal = self.auto_orientation(bbox);
        self.node_mut(t).kind = Kind::Split { a, b, horizontal, ratio: 0.5, auto: true };
        self.last_inserted = Some(w);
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
        let (old_kind, bbox) = {
            let n = self.node(t);
            (n.kind.clone(), n.bbox)
        };
        let old = self.alloc(Node { parent: Some(t), kind: old_kind, bbox });
        let new = self.alloc(Node { parent: Some(t), kind: Kind::Leaf(w), bbox });
        let first = matches!(side, Direction::Left | Direction::Up);
        let (a, b) = if first { (new, old) } else { (old, new) };
        let horizontal = matches!(side, Direction::Left | Direction::Right);
        self.node_mut(t).kind = Kind::Split { a, b, horizontal, ratio: 0.5, auto: false };
        self.last_inserted = Some(w);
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
        let mut child = l;
        while let Some(p) = self.node(child).parent {
            let bbox = self.node(p).bbox;
            if let Kind::Split { a, horizontal, ratio, .. } = &mut self.node_mut(p).kind {
                if *horizontal == want_h && (*a == child) == want_a {
                    let span = if want_h { bbox.w } else { bbox.h }.max(1) as f64;
                    *ratio = (*ratio + delta as f64 / span).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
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
        // Hyprland: split top/bottom when h * multiplier > w.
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
        let Kind::Split { a, b, .. } = self.node(p).kind else { unreachable!() };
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
        let (Some(a), Some(b)) = (self.leaf_of(x), self.leaf_of(y)) else { return };
        self.node_mut(a).kind = Kind::Leaf(y);
        self.node_mut(b).kind = Kind::Leaf(x);
    }

    /// Flip the orientation of the split containing `w` and pin it.
    pub fn toggle_split(&mut self, w: WinId) {
        let Some(p) = self.leaf_of(w).and_then(|l| self.node(l).parent) else { return };
        if let Kind::Split { horizontal, auto, .. } = &mut self.node_mut(p).kind {
            *horizontal = !*horizontal;
            *auto = false;
        }
    }

    /// Grow `w` by (dx, dy) pixels by moving the nearest matching dividers (Hyprland `resizeactive`).
    pub fn resize(&mut self, w: WinId, dx: i32, dy: i32) {
        let Some(l) = self.leaf_of(w) else { return };
        for (delta, want_h) in [(dx, true), (dy, false)] {
            if delta == 0 {
                continue;
            }
            let mut child = l;
            while let Some(p) = self.node(child).parent {
                let bbox = self.node(p).bbox;
                if let Kind::Split { a, horizontal, ratio, .. } = &mut self.node_mut(p).kind {
                    if *horizontal == want_h {
                        let span = if want_h { bbox.w } else { bbox.h }.max(1) as f64;
                        let d = delta as f64 / span;
                        *ratio = if *a == child { *ratio + d } else { *ratio - d }.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
                        break;
                    }
                }
                child = p;
            }
        }
    }

    /// Set the ratio of the split directly containing `w` (mouse drag resize).
    pub fn set_ratio_at(&mut self, w: WinId, ratio: f64) {
        let Some(p) = self.leaf_of(w).and_then(|l| self.node(l).parent) else { return };
        if let Kind::Split { ratio: r, .. } = &mut self.node_mut(p).kind {
            *r = ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        }
    }

    /// Compute window rects (visible frame, gaps applied) and cache node boxes.
    pub fn layout(&mut self, area: Rect, gaps: Gaps) -> Vec<(WinId, Rect)> {
        let outer = area.shrink(gaps.outer);
        let mut out = Vec::new();
        if let Some(r) = self.root {
            self.layout_node(r, outer, &mut out);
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

    fn layout_node(&mut self, i: usize, bbox: Rect, out: &mut Vec<(WinId, Rect)>) {
        let auto_h = self.auto_orientation(bbox);
        let preserve = self.preserve_split;
        let n = self.node_mut(i);
        n.bbox = bbox;
        match &mut n.kind {
            Kind::Leaf(w) => out.push((*w, bbox)),
            Kind::Split { a, b, horizontal, ratio, auto } => {
                if *auto {
                    *horizontal = auto_h;
                    // With preserve_split the first real box decides, then it is pinned.
                    if preserve && !bbox.is_empty() {
                        *auto = false;
                    }
                }
                let (a, b, h, r) = (*a, *b, *horizontal, *ratio);
                let (ra, rb) = if h {
                    let wa = (bbox.w as f64 * r).round() as i32;
                    (Rect::new(bbox.x, bbox.y, wa, bbox.h), Rect::new(bbox.x + wa, bbox.y, bbox.w - wa, bbox.h))
                } else {
                    let ha = (bbox.h as f64 * r).round() as i32;
                    (Rect::new(bbox.x, bbox.y, bbox.w, ha), Rect::new(bbox.x, bbox.y + ha, bbox.w, bbox.h - ha))
                };
                self.layout_node(a, ra, out);
                self.layout_node(b, rb, out);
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
    fn single_fills_area() {
        let mut d = Dwindle::new();
        d.insert(1, None);
        assert_eq!(d.layout(AREA, NOGAPS), vec![(1, AREA)]);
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
