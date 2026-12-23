//! A small text label next to the mouse (the names of the bar's notification-area icons and of
//! the dock's applications), drawn in the bar's colours. Main thread only.

use std::cell::RefCell;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::{Direction, Rect};

use crate::sys::win32;
use crate::ui::fade::{self, Fade};
use crate::ui::gfx::{self, Canvas, Surface};

struct State {
    hwnd: HWND,
    gfx: Option<Surface<IDWriteTextFormat>>,
    size: (i32, i32),
    text: String,
    background: u32,
    color: u32,
    blur: Option<f32>,
    fade: Fade,
}

const TIMER_FADE: usize = 1;

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

const CLASS: windows::core::PCWSTR = w!("WixenLabel");

/// Where a popup goes: from the screen point (`x`, `y`) on, `toward` that way, centred on the
/// point across it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub x: i32,
    pub y: i32,
    pub toward: Direction,
}

impl Anchor {
    /// A `w` × `h` popup there, kept inside `area` across that way.
    pub fn place(self, w: i32, h: i32, area: Rect) -> Rect {
        let x = (self.x - w / 2).clamp(area.x, (area.right() - w).max(area.x));
        let y = (self.y - h / 2).clamp(area.y, (area.bottom() - h).max(area.y));
        let (x, y) = match self.toward {
            Direction::Up => (x, self.y - h),
            Direction::Down => (x, self.y),
            Direction::Left => (self.x - w, y),
            Direction::Right => (self.x, y),
        };
        Rect::new(x, y, w, h)
    }
}

/// Show `text` at `at`, kept inside `area`. `blur`: on acrylic, under its
/// background of that opacity.
pub fn show(text: &str, at: Anchor, area: Rect, bar: &BarConfig, blur: Option<f32>, dpi: u32) {
    let text = text.replace('\r', "");
    let text = text.trim();
    if text.is_empty() {
        return hide();
    }
    let first = ST.with(|s| s.borrow().is_none());
    if first {
        win32::register_class(CLASS, Some(wndproc));
        let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell label")) else {
            return;
        };
        fade::set_layered(h, true);
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                gfx: None,
                size: (0, 0),
                text: String::new(),
                background: 0,
                color: 0,
                blur: None,
                fade: Fade::default(),
            })
        });
    }
    let place = ST.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.as_mut()?;
        let ds = dpi as f32 / 96.0;
        let g = Surface::ensure(&mut st.gfx, ds, &bar.font, |dw, font, scale| {
            gfx::text_format(dw, font, DWRITE_FONT_WEIGHT_NORMAL, 12.5 * scale, false)
        })?;
        let m = gfx::metrics(&gfx::layout(&g.dw, text, g, 2000.0)?);
        let (w, h) = (
            (m.width + 20.0 * ds).ceil() as i32,
            (m.height + 10.0 * ds).ceil() as i32,
        );
        let r = at.place(w, h, area);
        let restyle = (st.background, st.color, st.blur) != (bar.background, bar.text, blur);
        st.text = text.to_string();
        st.size = (w, h);
        (st.background, st.color, st.blur) = (bar.background, bar.text, blur);
        Some((st.hwnd, restyle, r.x, r.y, w, h, st.fade))
    });
    let Some((h, restyle, x, top, w, ht, fade)) = place else {
        return;
    };
    if restyle {
        crate::ui::launcher::style_window(h, bar, blur.is_some());
    }
    // (From one icon to the next it is already shown: its name changes at once.)
    let fade = fade.open(h, TIMER_FADE, fade::OPEN_MS, || {
        win32::show_topmost(h, x, top, w, ht);
        // SAFETY: plain window call on our own window.
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    });
    set_fade(fade);
}

fn set_fade(fade: Fade) {
    ST.with(|s| {
        if let Some(st) = s.borrow_mut().as_mut() {
            st.fade = fade;
        }
    });
}

fn fade_now() -> Fade {
    ST.with(|s| s.borrow().as_ref().map(|st| st.fade)).unwrap_or_default()
}

pub fn hide() {
    let fade = fade_now();
    // (Called again and again while the mouse is elsewhere: one fade out.)
    if let Some(h) = window().filter(|_| fade.to > 0.0) {
        set_fade(fade.close(h, TIMER_FADE, HWND::default()));
    }
}

/// Its window, once made (the dock raises it with itself).
pub fn window() -> Option<HWND> {
    ST.with(|s| s.borrow().as_ref().map(|st| st.hwnd))
}

/// Drop the Direct2D objects before exit (see `overview::release_graphics`).
pub fn release_graphics() {
    ST.with(|s| s.borrow_mut().take());
}

fn paint() {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let Some(st) = s.as_mut() else { return };
        let Some(g) = st.gfx.as_mut() else { return };
        let Some((rt, _)) = g.target(st.hwnd, st.size) else {
            return;
        };
        let p = Canvas::new(rt.clone(), &g.dw);
        let (w, h) = (st.size.0 as f32, st.size.1 as f32);
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let ok = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            let opacity = st.blur.unwrap_or(0.98);
            p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, st.background, opacity);
            if let Some((layout, m)) = p.layout(&st.text, g, w) {
                let at = (((w - m.width) / 2.0).round(), ((h - m.height) / 2.0).round());
                p.draw_text(&layout, at, st.color, 1.0);
            }
            rt.EndDraw(None, None).is_ok()
        };
        if !ok {
            // Device lost: recreated at the next paint.
            g.lost();
        }
    });
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint();
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wp.0 == TIMER_FADE => {
            fade_now().tick(h, TIMER_FADE);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // The mouse goes through it.
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}
