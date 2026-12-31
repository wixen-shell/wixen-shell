//! A layered window fading in or out (drop preview, banner, attention popup, launcher, panels,
//! labels): its opacity (0 to 255) eased from one value to another, a step on each tick of a
//! 15 ms timer.

use std::time::Instant;

use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Gdi::{GetUpdateRect, ValidateRect};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, IsIconic, IsWindowVisible, KillTimer, SetLayeredWindowAttributes, SetTimer,
    SetWindowLongPtrW, ShowWindow, GWL_EXSTYLE, LWA_ALPHA, SW_HIDE, WS_EX_LAYERED,
};

/// How long a popup takes to open, and to close (short: nothing waits for it).
pub const OPEN_MS: f32 = 120.0;
const CLOSE_MS: f32 = 80.0;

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

    /// Show popup `h` with `show`, fading in from the opacity it has (none when hidden).
    /// Returns its new fade. (Outside any borrow of its state: it paints.)
    pub fn open(mut self, h: HWND, timer: usize, ms: f32, show: impl FnOnce()) -> Fade {
        // SAFETY: a plain query.
        let shown = unsafe { IsWindowVisible(h) }.as_bool();
        if shown && self.to == 255.0 {
            // Already shown, or on its way: moved or changed only.
            show();
            return self;
        }
        let from = if shown { self.value() } else { 0.0 };
        set_opacity(h, from);
        show();
        // (From there on: the first frame may take longer to paint than the fade.)
        self.start(h, timer, from, 255.0, ms);
        self
    }

    /// Fade popup `h` out. The keyboard, if it has it, goes back at once to `prev`, the window
    /// that had it before. Returns its new fade. (Outside any borrow of its state.)
    pub fn close(self, h: HWND, timer: usize, prev: HWND) -> Fade {
        self.close_in(h, timer, CLOSE_MS, prev)
    }

    /// [`Fade::close`], in `ms`.
    pub fn close_in(mut self, h: HWND, timer: usize, ms: f32, prev: HWND) -> Fade {
        if !give_back(h, prev) {
            return Fade::default();
        }
        self.start(h, timer, self.value(), 0.0, ms);
        self
    }

    /// A tick of popup `h`'s `timer`: hidden once faded out.
    pub fn tick(&self, h: HWND, timer: usize) {
        if self.step(h, timer).1 && self.to <= 0.0 {
            // SAFETY: plain window call on our own window.
            let _ = unsafe { ShowWindow(h, SW_HIDE) };
        }
    }
}

/// The keyboard, if popup `h` has it, goes back to `prev`, the window that had it before. False if
/// that one is gone: the popup is hidden at once, and Windows activates the next window.
pub fn give_back(h: HWND, prev: HWND) -> bool {
    // SAFETY: plain window calls; a bad handle only fails.
    unsafe {
        if GetForegroundWindow() == h && IsWindowVisible(prev).as_bool() && !IsIconic(prev).as_bool() {
            crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(prev));
        }
        let kept = GetForegroundWindow() == h;
        if kept {
            let _ = ShowWindow(h, SW_HIDE);
        }
        !kept
    }
}

/// Make our window `h` layered or not: only a layered one has an opacity ([`set_opacity`]), which
/// fades all of it, with its backdrop and its DWM thumbnails.
pub fn set_layered(h: HWND, on: bool) {
    // SAFETY: plain calls about our own window.
    unsafe {
        let old = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let layered = WS_EX_LAYERED.0 as isize;
        let new = if on { old | layered } else { old & !layered };
        if new != old {
            SetWindowLongPtrW(h, GWL_EXSTYLE, new);
        }
    }
}

/// Layered window `h` at opacity `a` (0 to 255).
pub fn set_opacity(h: HWND, a: f32) {
    // SAFETY: plain window calls; a bad handle only fails.
    unsafe {
        let due = GetUpdateRect(h, None, false).as_bool();
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), a.clamp(0.0, 255.0).round() as u8, LWA_ALPHA);
        // Windows then has a window it keeps no picture of (WS_EX_NOREDIRECTIONBITMAP) draw itself
        // again: the same thing, at each step of a slide or fade.
        if !due {
            let _ = ValidateRect(Some(h), None);
        }
    }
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

#[cfg(test)]
#[test]
fn an_opacity_alone_asks_for_no_drawing() {
    use crate::sys::win32;
    use windows::core::w;
    use windows::Win32::Graphics::Dwm::DWMWA_CLOAK;
    use windows::Win32::Graphics::Gdi::InvalidateRect;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, SW_SHOWNOACTIVATE};
    let h = win32::create_tool_popup(w!("Static"), w!("")).unwrap();
    // (Cloaked: nothing shows.)
    win32::dwm_set(h, DWMWA_CLOAK, &1u32);
    set_layered(h, true);
    set_opacity(h, 0.0);
    // SAFETY: plain calls about a window of this test.
    unsafe {
        let due = || GetUpdateRect(h, None, false).as_bool();
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let _ = ValidateRect(Some(h), None);
        set_opacity(h, 1.0);
        assert!(!due());
        // One asked for before stays due.
        let _ = InvalidateRect(Some(h), None, false);
        set_opacity(h, 0.0);
        assert!(due());
        let _ = DestroyWindow(h);
    }
}
