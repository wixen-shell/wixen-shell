//! Animation curves and specs, mirroring Hyprland's `bezier` / `animation` keywords.

/// CSS-style cubic bezier with implicit endpoints (0,0) and (1,1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

impl CubicBezier {
    pub const LINEAR: Self = Self::new(0.0, 0.0, 1.0, 1.0);
    /// Hyprland's built-in `default` curve.
    pub const HYPRLAND_DEFAULT: Self = Self::new(0.05, 0.9, 0.1, 1.05);

    pub const fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self { x1, y1, x2, y2 }
    }

    fn sample(a1: f64, a2: f64, t: f64) -> f64 {
        let u = 1.0 - t;
        3.0 * u * u * t * a1 + 3.0 * u * t * t * a2 + t * t * t
    }

    fn deriv(a1: f64, a2: f64, t: f64) -> f64 {
        let u = 1.0 - t;
        3.0 * u * u * a1 + 6.0 * u * t * (a2 - a1) + 3.0 * t * t * (1.0 - a2)
    }

    /// Map linear progress `x` in [0,1] to eased progress (may overshoot 1).
    pub fn ease(&self, x: f64) -> f64 {
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        // Newton-Raphson, fall back to bisection.
        let mut t = x;
        for _ in 0..8 {
            let err = Self::sample(self.x1, self.x2, t) - x;
            if err.abs() < 1e-7 {
                return Self::sample(self.y1, self.y2, t);
            }
            let d = Self::deriv(self.x1, self.x2, t);
            if d.abs() < 1e-6 {
                break;
            }
            t -= err / d;
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        t = x;
        for _ in 0..60 {
            let v = Self::sample(self.x1, self.x2, t);
            if (v - x).abs() < 1e-7 {
                break;
            }
            if v < x {
                lo = t;
            } else {
                hi = t;
            }
            t = (lo + hi) / 2.0;
        }
        Self::sample(self.y1, self.y2, t)
    }
}

/// Built-in style for window open/close animations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnimStyle {
    /// Scale from `pct` of the final size.
    Popin(f64),
    /// Slide in from the nearest screen edge.
    Slide,
    /// Fade only.
    Fade,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimSpec {
    pub enabled: bool,
    pub duration_ms: f64,
    pub curve: CubicBezier,
    pub style: AnimStyle,
}

impl AnimSpec {
    /// Hyprland speed unit is deciseconds.
    pub fn from_speed(speed: f64, curve: CubicBezier) -> Self {
        Self {
            enabled: true,
            duration_ms: (speed * 100.0).max(1.0),
            curve,
            style: AnimStyle::Popin(0.8),
        }
    }

    /// Returns (eased progress, finished).
    pub fn progress(&self, elapsed_ms: f64) -> (f64, bool) {
        if !self.enabled || self.duration_ms <= 0.0 {
            return (1.0, true);
        }
        let x = (elapsed_ms / self.duration_ms).clamp(0.0, 1.0);
        (self.curve.ease(x), x >= 1.0)
    }
}

impl Default for AnimSpec {
    fn default() -> Self {
        Self::from_speed(4.0, CubicBezier::HYPRLAND_DEFAULT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_is_identity() {
        for i in 0..=10 {
            let x = i as f64 / 10.0;
            assert!((CubicBezier::LINEAR.ease(x) - x).abs() < 1e-4);
        }
    }

    #[test]
    fn ease_out_is_ahead() {
        let c = CubicBezier::new(0.0, 0.0, 0.58, 1.0);
        assert!(c.ease(0.5) > 0.5);
        assert!((c.ease(1.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn hyprland_default_overshoots() {
        let max = (0..1000)
            .map(|i| CubicBezier::HYPRLAND_DEFAULT.ease(i as f64 / 1000.0))
            .fold(0.0, f64::max);
        assert!(max > 1.0 && max < 1.1);
    }

    #[test]
    fn monotonic_in_x() {
        let c = CubicBezier::new(0.25, 0.1, 0.25, 1.0);
        let mut prev = -1.0;
        for i in 0..=100 {
            let v = c.ease(i as f64 / 100.0);
            assert!(v >= prev - 1e-9);
            prev = v;
        }
    }
}
