//! A layered window fading in or out (drop preview, banner, attention popup): its opacity
//! (0 to 255) eased from one value to another, a step on each tick of a 15 ms timer.

use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetLayeredWindowAttributes, SetTimer, LWA_ALPHA};

#[derive(Clone, Copy, Default)]
pub struct Fade {
    from: f32,
    /// Opacity it ends at.
    pub to: f32,
    start: Option<Instant>,
    ms: f32,
}

impl Fade {
    /// Opacity now (eased out), and whether the fade is over.
    fn at(&self) -> (f32, bool) {
        let t = self.start.map_or(1.0, |s| {
            (s.elapsed().as_secs_f32() * 1000.0 / self.ms.max(1.0)).min(1.0)
        });
        (
            self.from + (self.to - self.from) * (1.0 - (1.0 - t) * (1.0 - t)),
            t >= 1.0,
        )
    }

    /// Opacity now.
    pub fn value(&self) -> f32 {
        self.at().0
    }

    /// Fade window `h` from `from` (set now) to `to` in `ms`, its timer `timer` ticking.
    pub fn start(&mut self, h: HWND, timer: usize, from: f32, to: f32, ms: f32) {
        *self = Fade {
            from,
            to,
            start: Some(Instant::now()),
            ms,
        };
        set_opacity(h, from);
        // SAFETY: a timer on the caller's own window.
        unsafe { SetTimer(Some(h), timer, 15, None) };
    }

    /// A tick of `timer`: window `h` at the opacity of now, returned with whether the fade is
    /// over (the timer is then killed).
    pub fn step(&self, h: HWND, timer: usize) -> (f32, bool) {
        let (a, done) = self.at();
        set_opacity(h, a);
        if done {
            // SAFETY: the caller's own timer.
            let _ = unsafe { KillTimer(Some(h), timer) };
        }
        (a, done)
    }
}

/// Layered window `h` at opacity `a` (0 to 255).
pub fn set_opacity(h: HWND, a: f32) {
    // SAFETY: plain window call; a bad handle only fails.
    let _ = unsafe { SetLayeredWindowAttributes(h, COLORREF(0), a.clamp(0.0, 255.0).round() as u8, LWA_ALPHA) };
}

#[cfg(test)]
#[test]
fn eases_to_the_end() {
    let ago = Instant::now() - std::time::Duration::from_millis(500);
    let done = Fade {
        from: 0.0,
        to: 255.0,
        start: Some(ago),
        ms: 150.0,
    };
    assert_eq!(done.at(), (255.0, true));
    let (a, over) = Fade {
        start: Some(Instant::now()),
        ms: 60_000.0,
        ..done
    }
    .at();
    assert!(a < 1.0 && !over);
    assert_eq!(Fade::default().at(), (0.0, true));
}
