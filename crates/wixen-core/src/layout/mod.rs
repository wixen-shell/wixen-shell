pub mod dwindle;

pub use dwindle::{Dwindle, Ribbon, Shape, Spot, MASTER_RATIO};

/// How a workspace places its windows (`general:layout`, `layout`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Each new window splits the tile of another one in two.
    #[default]
    Dwindle,
    /// A large one, the others stacked beside it.
    Master,
    /// Columns side by side, of which the screen shows two.
    Scrolling,
    /// A single one, the others minimized.
    Focus,
    /// None is tiled.
    Floating,
}

impl Mode {
    /// In the order `layout` goes through them.
    pub const ALL: [Mode; 5] = [
        Mode::Dwindle,
        Mode::Master,
        Mode::Scrolling,
        Mode::Focus,
        Mode::Floating,
    ];

    pub fn parse(name: &str) -> Option<Mode> {
        match name {
            "dwindle" => Some(Mode::Dwindle),
            "master" => Some(Mode::Master),
            "scrolling" => Some(Mode::Scrolling),
            "focus" => Some(Mode::Focus),
            "floating" => Some(Mode::Floating),
            _ => None,
        }
    }

    pub fn next(self) -> Mode {
        Mode::ALL[(self as usize + 1) % Mode::ALL.len()]
    }
}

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
        Self { inner: 5, outer: 10 }
    }
}
