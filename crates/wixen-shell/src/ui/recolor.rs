//! New colours of Windows (the accent colour) that come little by little. The configuration has them at
//! once, and so does every surface: only what is drawn with one of them goes there from the colour
//! before ([`shown`], for all of Direct2D in [`super::gfx::color`]).

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};

use super::gfx::mix;

const TIME: Duration = Duration::from_millis(500);

struct Recolor {
    /// What showed before, and the new colour.
    colors: Vec<(u32, u32)>,
    start: Instant,
    /// How far they are (0 to 1), the same for a whole image.
    at: f32,
    images: u32,
}

thread_local! {
    static NOW: RefCell<Option<Recolor>> = const { RefCell::new(None) };
}

/// From the first colour of each pair to the second, for what this thread draws.
pub fn start(pairs: &[(u32, u32)]) {
    // (Another change before the end of the last: from what shows.)
    let colors: Vec<_> = pairs.iter().map(|&(old, new)| (shown(old), new)).collect();
    if colors.iter().any(|(old, new)| old != new) {
        NOW.set(Some(Recolor {
            colors,
            start: Instant::now(),
            at: 0.0,
            images: 0,
        }));
    }
}

/// What shows for now in place of `rgb`.
pub fn shown(rgb: u32) -> u32 {
    NOW.with_borrow(|now| {
        let pair = |r: &Recolor| r.colors.iter().find(|(_, new)| *new == rgb).map(|c| (c.0, r.at));
        now.as_ref()
            .and_then(pair)
            .map_or(rgb, |(old, at)| mix(old, rgb, at * at * (3.0 - 2.0 * at)))
    })
}

pub fn running() -> bool {
    NOW.with_borrow(Option::is_some)
}

/// The next image: every window of this thread that shows is drawn again. Returns whether it is the last.
pub fn frame() -> bool {
    let over = NOW.with_borrow_mut(|now| {
        let Some(r) = now else { return true };
        r.at = (r.start.elapsed().as_secs_f32() / TIME.as_secs_f32()).min(1.0);
        r.images += 1;
        if r.at < 1.0 {
            return false;
        }
        tracing::debug!("colours: there in {:?}, {} images", r.start.elapsed(), r.images);
        *now = None;
        true
    });
    // SAFETY: plain calls on windows of this thread.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(draw_again), LPARAM(0));
    }
    over
}

unsafe extern "system" fn draw_again(h: HWND, _: LPARAM) -> BOOL {
    if IsWindowVisible(h).as_bool() {
        let _ = InvalidateRect(Some(h), None, false);
    }
    true.into()
}

#[cfg(test)]
#[test]
fn new_colours_come_little_by_little() {
    let at = |at| NOW.with_borrow_mut(|now| now.as_mut().unwrap().at = at);
    // The same ones: nothing to do.
    start(&[(0x102030, 0x102030)]);
    assert!(!running());
    start(&[(0x000000, 0x204060), (0xFFFFFF, 0xFFFFFF)]);
    assert!(running());
    assert_eq!(shown(0x204060), 0x000000);
    at(0.5);
    assert_eq!(shown(0x204060), 0x102030);
    // The others stay.
    assert_eq!((shown(0xFFFFFF), shown(0x123456)), (0xFFFFFF, 0x123456));
    // Another one meanwhile: from what shows.
    start(&[(0x204060, 0xC04000)]);
    assert_eq!(shown(0xC04000), 0x102030);
    NOW.with_borrow_mut(|now| now.as_mut().unwrap().start -= TIME);
    assert!(frame() && !running());
    assert_eq!(shown(0xC04000), 0xC04000);
}
