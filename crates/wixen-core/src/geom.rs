/// Axis-aligned rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Per-side distances (left, top, right, bottom).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Insets {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "l" | "left" => Some(Self::Left),
            "r" | "right" => Some(Self::Right),
            "u" | "t" | "up" | "top" => Some(Self::Up),
            "d" | "b" | "down" | "bottom" => Some(Self::Down),
            _ => None,
        }
    }
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self::new(left, top, right - left, bottom - top)
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
    pub fn area(&self) -> i64 {
        self.w.max(0) as i64 * self.h.max(0) as i64
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
    pub fn intersection(&self, other: &Rect) -> Rect {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            Rect::default()
        } else {
            Rect::from_ltrb(left, top, right, bottom)
        }
    }
    /// The smallest rectangle around both.
    pub fn union(&self, other: &Rect) -> Rect {
        Rect::from_ltrb(
            self.x.min(other.x),
            self.y.min(other.y),
            self.right().max(other.right()),
            self.bottom().max(other.bottom()),
        )
    }
    pub fn intersects(&self, other: &Rect) -> bool {
        !self.intersection(other).is_empty()
    }
    /// Shrink uniformly on every side.
    pub fn shrink(&self, by: i32) -> Rect {
        self.inset(Insets {
            l: by,
            t: by,
            r: by,
            b: by,
        })
    }
    pub fn inset(&self, by: Insets) -> Rect {
        Rect::new(
            self.x + by.l,
            self.y + by.t,
            (self.w - by.l - by.r).max(1),
            (self.h - by.t - by.b).max(1),
        )
    }
    pub fn outset(&self, by: Insets) -> Rect {
        Rect::new(self.x - by.l, self.y - by.t, self.w + by.l + by.r, self.h + by.t + by.b)
    }
    pub fn translate(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    /// Linear interpolation between two rects, `t` may overshoot [0, 1] (bezier bounce).
    pub fn lerp(a: &Rect, b: &Rect, t: f64) -> Rect {
        let f = |p: i32, q: i32| (p as f64 + (q - p) as f64 * t).round() as i32;
        let l = f(a.x, b.x);
        let tp = f(a.y, b.y);
        let r = f(a.right(), b.right());
        let bt = f(a.bottom(), b.bottom());
        Rect::from_ltrb(l, tp, r.max(l + 1), bt.max(tp + 1))
    }
    /// Scale around the center (used by `popin`).
    pub fn scale_center(&self, factor: f64) -> Rect {
        let (cx, cy) = self.center();
        let w = (self.w as f64 * factor).round().max(1.0) as i32;
        let h = (self.h as f64 * factor).round().max(1.0) as i32;
        Rect::new(cx - w / 2, cy - h / 2, w, h)
    }
    /// Scale around the point (cx, cy): several rects scaled around one point keep their arrangement.
    pub fn scale_around(&self, (cx, cy): (i32, i32), factor: f64) -> Rect {
        let f = |v: i32, c: i32| c + ((v - c) as f64 * factor).round() as i32;
        let (x, y) = (f(self.x, cx), f(self.y, cy));
        Rect::from_ltrb(x, y, f(self.right(), cx).max(x + 1), f(self.bottom(), cy).max(y + 1))
    }
    /// Same size, centered in `area`.
    pub fn centered_in(&self, area: Rect) -> Rect {
        Rect::new(
            area.x + (area.w - self.w) / 2,
            area.y + (area.h - self.h) / 2,
            self.w,
            self.h,
        )
    }
    /// `w` x `h`, the point (x, y) staying at the same relative spot (a window held there by the
    /// mouse, which changes size).
    pub fn resized_at(&self, (w, h): (i32, i32), (x, y): (i32, i32)) -> Rect {
        let rx = (x - self.x) as f64 / self.w.max(1) as f64;
        let ry = (y - self.y) as f64 / self.h.max(1) as f64;
        Rect::new(x - (rx * w as f64) as i32, y - (ry * h as f64) as i32, w, h)
    }
    /// At most `w` x `h`, centered where it was.
    pub fn at_most(&self, w: i32, h: i32) -> Rect {
        let (nw, nh) = (self.w.min(w), self.h.min(h));
        Rect::new(self.x + (self.w - nw) / 2, self.y + (self.h - nh) / 2, nw, nh)
    }
}

/// Pick the best candidate in direction `dir` from `cur`:
/// candidates must lie on that side and overlap on the perpendicular axis if possible;
/// nearest edge wins, ties broken by largest overlap.
pub fn pick_neighbor<T: Copy>(cur: &Rect, candidates: &[(T, Rect)], dir: Direction) -> Option<T> {
    const TOL: i32 = 4;
    let mut best: Option<(T, i64, i64)> = None; // (id, distance, -overlap)
    for &(id, r) in candidates {
        if r == *cur {
            continue;
        }
        let (on_side, dist, overlap) = match dir {
            Direction::Left => (
                r.right() <= cur.x + TOL,
                cur.x - r.right(),
                overlap_1d(cur.y, cur.bottom(), r.y, r.bottom()),
            ),
            Direction::Right => (
                r.x >= cur.right() - TOL,
                r.x - cur.right(),
                overlap_1d(cur.y, cur.bottom(), r.y, r.bottom()),
            ),
            Direction::Up => (
                r.bottom() <= cur.y + TOL,
                cur.y - r.bottom(),
                overlap_1d(cur.x, cur.right(), r.x, r.right()),
            ),
            Direction::Down => (
                r.y >= cur.bottom() - TOL,
                r.y - cur.bottom(),
                overlap_1d(cur.x, cur.right(), r.x, r.right()),
            ),
        };
        if !on_side {
            continue;
        }
        // Non-overlapping candidates are heavily penalised but still reachable.
        let dist = dist.max(0) as i64 + if overlap > 0 { 0 } else { 100_000 };
        let key = (dist, -(overlap as i64));
        match best {
            Some((_, d, o)) if (d, o) <= key => {}
            _ => best = Some((id, key.0, key.1)),
        }
    }
    best.map(|b| b.0)
}

fn overlap_1d(a0: i32, a1: i32, b0: i32, b1: i32) -> i32 {
    (a1.min(b1) - a0.max(b0)).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lerp_endpoints() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(200, 50, 300, 400);
        assert_eq!(Rect::lerp(&a, &b, 0.0), a);
        assert_eq!(Rect::lerp(&a, &b, 1.0), b);
        assert_eq!(Rect::lerp(&a, &b, 0.5), Rect::new(100, 25, 200, 250));
    }

    #[test]
    fn scale_around_keeps_arrangement() {
        // Two halves of a 1000x500 screen at 80% around its center stay side by side.
        let c = (500, 250);
        assert_eq!(
            Rect::new(0, 0, 500, 500).scale_around(c, 0.8),
            Rect::new(100, 50, 400, 400)
        );
        assert_eq!(
            Rect::new(500, 0, 500, 500).scale_around(c, 0.8),
            Rect::new(500, 50, 400, 400)
        );
    }

    #[test]
    fn resized_at_keeps_the_held_point() {
        // Held at 3/4 of its width, 1/10 of its height.
        let r = Rect::new(100, 0, 1000, 500).resized_at((400, 200), (850, 50));
        assert_eq!(r, Rect::new(550, 30, 400, 200));
    }

    #[test]
    fn at_most_shrinks_centered() {
        let r = Rect::new(-1910, 48, 1900, 1022);
        assert_eq!(r.at_most(1892, 1008), Rect::new(-1906, 55, 1892, 1008));
        assert_eq!(r.at_most(4000, 4000), r);
    }

    #[test]
    fn neighbor_prefers_overlap() {
        let cur = Rect::new(0, 0, 100, 100);
        let c = [
            (1, Rect::new(110, 0, 100, 50)),
            (2, Rect::new(110, 200, 100, 50)),
            (3, Rect::new(0, 110, 100, 100)),
        ];
        assert_eq!(pick_neighbor(&cur, &c, Direction::Right), Some(1));
        assert_eq!(pick_neighbor(&cur, &c, Direction::Down), Some(3));
        assert_eq!(pick_neighbor(&cur, &c, Direction::Left), None);
    }
}
