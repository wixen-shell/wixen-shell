//! GPU overlay that animates live window images instead of the real windows.

pub mod animator;
pub mod thumb;

pub use animator::{Animator, Move};
pub use thumb::ThumbOverlay;

use windows::Win32::Graphics::Dwm::DwmFlush;

/// Block until the next DWM composition (vsync-paced on the compositor clock).
pub fn wait_vblank() {
    unsafe {
        let _ = DwmFlush();
    }
}
