pub mod dwindle;

pub use dwindle::{Dwindle, Shape};

/// Opaque window identifier used by layouts (the platform layer maps it to an HWND).
pub type WinId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gaps {
    /// Gap applied on each inner side of a window (between two windows = 2 * inner).
    pub inner: i32,
    /// Gap between windows and the monitor edge.
    pub outer: i32,
}

impl Default for Gaps {
    fn default() -> Self {
        // Hyprland defaults.
        Self { inner: 5, outer: 20 }
    }
}
