//! GPU overlay that animates live window images instead of the real windows.

pub mod animator;
pub mod ghost;
pub mod thumb;

pub use animator::{Animator, Move};
pub use thumb::ThumbOverlay;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// Windows are being animated.
static MOVING: AtomicBool = AtomicBool::new(false);

/// Windows are being animated: what else draws on this thread leaves its own animations out
/// meanwhile, as each of their drawings makes the windows skip images.
pub fn moving() -> bool {
    MOVING.load(Ordering::Relaxed)
}

/// Block until the next DWM composition (vsync-paced on the compositor clock).
pub fn wait_vblank() {
    unsafe {
        let _ = DwmFlush();
    }
}

/// When what is set now reaches the screen: the next vertical blank on the compositor's clock
/// (now if DWM cannot tell). Animations sampled there advance by exactly one refresh per frame.
pub fn next_present() -> Instant {
    let now = Instant::now();
    unsafe {
        let mut ti = DWM_TIMING_INFO {
            cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        let (mut qpc, mut freq) = (0i64, 0i64);
        if DwmGetCompositionTimingInfo(HWND::default(), &mut ti).is_err()
            || QueryPerformanceCounter(&mut qpc).is_err()
            || QueryPerformanceFrequency(&mut freq).is_err()
            || ti.qpcRefreshPeriod == 0
            || freq <= 0
        {
            return now;
        }
        let (qpc, period, vblank) = (qpc as u64, ti.qpcRefreshPeriod, ti.qpcVBlank);
        let next = if qpc <= vblank {
            vblank
        } else {
            vblank + ((qpc - vblank) / period + 1) * period
        };
        // Never more than a few frames ahead, whatever DWM reports.
        let ahead = ((next - qpc) as f64 / freq as f64).min(0.05);
        now + Duration::from_secs_f64(ahead)
    }
}
