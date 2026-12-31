//! The launcher out of a dock (`launcher:joined_dock`): where it goes, for docks of any side and length,
//! and what shows of it on its way. At the bottom of the screen its field is against the dock, its
//! rows going up from there; on a side its field is at the top, as without a dock.

use wixen_core::config::DockSide;
use wixen_core::geom::Rect;

use super::{height, WIDTH};
use crate::ui::joint;

/// Kept free between the launcher and the edges of the work area (DIPs).
const GAP: f32 = 12.0;

/// The place of a launcher out of a dock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub side: DockSide,
    /// The dock, in its place.
    pub dock: Rect,
    /// The window of the launcher against it, as high as it gets.
    pub window: Rect,
    /// How many rows it has room for.
    pub rows: usize,
    /// Scaling of the monitor.
    scale: f32,
}

impl Place {
    /// Out of `dock`, at `side` of a monitor whose work area is `work`, with `rows` rows at most.
    pub fn new(side: DockSide, dock: Rect, work: Rect, scale: f32, rows: usize) -> Place {
        let gap = (GAP * scale) as i32;
        let (long, wide) = match side {
            DockSide::Bottom => (dock.y - work.y - gap, work.w - 2 * gap),
            DockSide::Left => (work.h - 2 * gap, work.right() - gap - dock.right()),
            DockSide::Right => (work.h - 2 * gap, dock.x - work.x - gap),
        };
        let rows = (1..=rows).rev().find(|n| height(*n, scale) <= long).unwrap_or(0);
        let (w, h) = (((WIDTH * scale).round() as i32).min(wide), height(rows, scale));
        let step = joint::step(scale);
        let window = match side {
            DockSide::Bottom => {
                // (A dock hardly longer: as wide as it, for want of room for the ears.)
                let w = if (0..step).contains(&(dock.w - w)) { dock.w } else { w };
                let x = dock.x + (dock.w - w) / 2;
                let x = if dock.w < w {
                    x.min(work.right() - gap - w).max(work.x + gap)
                } else {
                    x
                };
                Rect::new(x, dock.y - h, w, h)
            }
            DockSide::Left | DockSide::Right => {
                // In the middle of a dock longer than it, else from its top, as far as the screen goes.
                let y = if dock.h >= h + step {
                    dock.y + (dock.h - h) / 2
                } else {
                    dock.y.min(work.bottom() - gap - h).max(work.y + gap)
                };
                let x = if side == DockSide::Left {
                    dock.right()
                } else {
                    dock.x - w
                };
                Rect::new(x, y, w, h)
            }
        };
        let mut place = Place {
            side,
            dock,
            window,
            rows,
            scale,
        };
        place.window.h = place.fit(h);
        place
    }

    /// Its field is at the bottom, its rows go up.
    pub fn flipped(&self) -> bool {
        self.side == DockSide::Bottom
    }

    /// The height it takes for `h` of contents: beside a dock that goes hardly further down, as far
    /// as it.
    pub fn fit(&self, h: i32) -> i32 {
        let rest = self.dock.bottom() - self.window.y - h;
        if !self.flipped() && (1..joint::step(self.scale) / 2).contains(&rest) {
            h + rest
        } else {
            h
        }
    }

    /// Its part of the ground, out of the dock by `out` (0 to 1) of its way and `height` high: a dock
    /// shorter than it grows to its length meanwhile.
    fn part(&self, out: f32, height: f32) -> Rect {
        let (dock, window) = (self.dock, self.window);
        let on = |from: i32, to: i32| (from as f32 + (to - from) as f32 * out).round() as i32;
        match self.side {
            DockSide::Bottom => {
                let (l, r) = (dock.x.max(window.x), dock.right().min(window.right()));
                let h = (height * out).round() as i32;
                Rect::from_ltrb(on(l, window.x), dock.y - h, on(r, window.right()), dock.y)
            }
            DockSide::Left | DockSide::Right => {
                let bottom = window.y + height.round() as i32;
                let (t, b) = (dock.y.max(window.y), dock.bottom().min(bottom));
                let (t, b) = (on(t, window.y), on(b, bottom));
                let w = (window.w as f32 * out).round() as i32;
                let x = if self.side == DockSide::Left {
                    dock.right()
                } else {
                    dock.x - w
                };
                Rect::new(x, t, w, b - t)
            }
        }
    }

    /// The two parts of the ground: the dock's, and the launcher's out of it.
    pub fn ground(&self, out: f32, height: f32) -> (Rect, Rect) {
        let (mut dock, part) = (self.dock, self.part(out, height));
        if !part.is_empty() {
            let all = dock.union(&part);
            match self.side {
                DockSide::Bottom => (dock.x, dock.w) = (all.x, all.w),
                DockSide::Left | DockSide::Right => (dock.y, dock.h) = (all.y, all.h),
            }
        }
        (dock, part)
    }

    /// How far from its place in the window the launcher shows: it comes out whole.
    pub fn slide(&self, out: f32, height: f32) -> (f32, f32) {
        let left = |d: f32| d.round() - (d * out).round();
        match self.side {
            DockSide::Bottom => (0.0, left(height)),
            DockSide::Left => (-left(self.window.w as f32), 0.0),
            DockSide::Right => (left(self.window.w as f32), 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect {
        x: 0,
        y: 32,
        w: 1920,
        h: 1048,
    };

    /// A dock `length` long and 58 thick, 10 from the edge, in the middle of it.
    fn dock(side: DockSide, length: i32) -> Rect {
        let along = |from: i32, size: i32| from + (size - length) / 2;
        match side {
            DockSide::Bottom => Rect::new(along(WORK.x, WORK.w), 1012, length, 58),
            DockSide::Left => Rect::new(10, along(WORK.y, WORK.h), 58, length),
            DockSide::Right => Rect::new(1852, along(WORK.y, WORK.h), 58, length),
        }
    }

    fn place(side: DockSide, length: i32) -> Place {
        Place::new(side, dock(side, length), WORK, 1.0, 8)
    }

    #[test]
    fn above_a_dock_of_any_length() {
        // Shorter: the dock grows to its width.
        let p = place(DockSide::Bottom, 338);
        assert_eq!(p.window, Rect::new(620, 1012 - 519, 680, 519));
        assert!(p.flipped() && p.rows == 8);
        assert_eq!(p.ground(1.0, 519.0), (Rect::new(620, 1012, 680, 58), p.window));
        // Hardly longer: as wide as it, no step.
        let p = place(DockSide::Bottom, 700);
        assert_eq!((p.window.x, p.window.w), (610, 700));
        assert_eq!(p.ground(1.0, 519.0).0, p.dock);
        // Longer: in the middle of it, room for the ears on both sides.
        let p = place(DockSide::Bottom, 1400);
        assert_eq!((p.window.x, p.window.w), (620, 680));
        assert_eq!(p.ground(1.0, 519.0), (p.dock, p.window));
        let p = place(DockSide::Bottom, 680 + joint::step(1.0));
        assert_eq!(p.window.w, 680);
    }

    #[test]
    fn beside_a_dock_of_any_length() {
        for side in [DockSide::Left, DockSide::Right] {
            let x = if side == DockSide::Left { 68 } else { 1852 - 680 };
            // Shorter: from its top, the dock's ground going down with it.
            let p = place(side, 338);
            assert_eq!(p.window, Rect::new(x, p.dock.y, 680, 519));
            assert!(!p.flipped());
            let (ground, part) = p.ground(1.0, 519.0);
            assert_eq!((ground.y, ground.h, part), (p.dock.y, 519, p.window));
            // Fewer rows, hardly shorter than the dock: as far as it.
            assert_eq!((p.fit(320), p.fit(259), p.fit(400)), (338, 259, 400));
            // Along the edge: in the middle of it.
            let p = place(side, 1028);
            assert_eq!(p.window.y, p.dock.y + (1028 - 519) / 2);
            assert_eq!(p.ground(1.0, 519.0).0, p.dock);
            // Very short: up as much as it takes for its last row to be on the screen.
            let low = Rect {
                y: 900,
                ..dock(side, 100)
            };
            let p = Place::new(side, low, WORK, 1.0, 8);
            assert_eq!(p.window.bottom(), WORK.bottom() - 12);
            assert_eq!(
                p.ground(1.0, 519.0).0,
                Rect {
                    y: p.window.y,
                    h: 519,
                    ..low
                }
            );
        }
    }

    #[test]
    fn as_many_rows_as_the_screen_has_room_for() {
        // 720 pixels high at 100 %.
        let work = Rect::new(0, 32, 1280, 688);
        let p = Place::new(DockSide::Bottom, Rect::new(500, 652, 280, 58), work, 1.0, 20);
        assert_eq!(p.rows, 9);
        assert!(p.window.y >= work.y + 12);
        // Narrow, or far too low.
        let work = Rect::new(0, 0, 600, 200);
        let p = Place::new(DockSide::Bottom, Rect::new(200, 132, 200, 58), work, 1.0, 8);
        assert_eq!((p.rows, p.window.x, p.window.w), (0, 12, 576));
        let p = Place::new(DockSide::Left, Rect::new(10, 50, 58, 100), work, 1.0, 8);
        assert_eq!((p.rows, p.window.right()), (1, 588));
    }

    #[test]
    fn it_comes_out_of_the_dock() {
        for side in [DockSide::Bottom, DockSide::Left, DockSide::Right] {
            for length in [338, 700, 1000] {
                let p = place(side, length);
                let mut before = 0;
                for i in 0..=20 {
                    let out = i as f32 / 20.0;
                    let (ground, part) = p.ground(out, 300.0);
                    // Against the dock, within its ground's length, larger and larger.
                    assert!(part.area() >= before);
                    before = part.area();
                    let (dx, dy) = p.slide(out, 300.0);
                    match side {
                        DockSide::Bottom => {
                            assert!(part.x >= ground.x && part.right() <= ground.right());
                            assert_eq!(part.bottom(), ground.y);
                            // Its top is that of what shows of the window.
                            assert_eq!(part.y as f32, (p.window.bottom() - 300) as f32 + dy);
                        }
                        DockSide::Left => {
                            assert_eq!(part.x, ground.right());
                            assert_eq!(part.right() as f32, p.window.right() as f32 + dx);
                        }
                        DockSide::Right => {
                            assert_eq!(part.right(), ground.x);
                            assert_eq!(part.x as f32, p.window.x as f32 + dx);
                        }
                    }
                }
                // Nothing out: the dock alone, in its place.
                let (ground, part) = p.ground(0.0, 300.0);
                assert!(ground == p.dock && part.is_empty());
            }
        }
    }
}
