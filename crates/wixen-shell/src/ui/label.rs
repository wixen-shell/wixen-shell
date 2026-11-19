//! A small text label next to the mouse (the names of the bar's notification-area icons), drawn
//! in the bar's colours. Main thread only.

use std::cell::RefCell;

use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::sys::win32;
use crate::ui::gfx::{self, Canvas};

struct State {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    /// Text format, for (font, dpi).
    format: Option<(String, u32, IDWriteTextFormat)>,
    target: Option<ID2D1HwndRenderTarget>,
    size: (i32, i32),
    text: String,
    background: u32,
    color: u32,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
}

const CLASS: windows::core::PCWSTR = w!("WixenLabel");

/// Show `text` centred under screen x `cx`, its top at `top`, kept inside `area`.
pub fn show(text: &str, cx: i32, top: i32, area: Rect, bar: &BarConfig, dpi: u32) {
    let text = text.replace('\r', "");
    let text = text.trim();
    if text.is_empty() {
        return hide();
    }
    let first = ST.with(|s| s.borrow().is_none());
    if first {
        win32::register_class(CLASS, Some(wndproc));
        let (Some(h), Some((d2d, dw))) = (win32::create_tool_popup(CLASS, w!("Wixen-Shell label")), gfx::factories())
        else {
            return;
        };
        ST.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd: h,
                d2d,
                dw,
                format: None,
                target: None,
                size: (0, 0),
                text: String::new(),
                background: 0,
                color: 0,
            })
        });
    }
    let place = ST.with(|s| {
        let mut s = s.borrow_mut();
        let st = s.as_mut()?;
        if st.format.as_ref().is_none_or(|(f, d, _)| *f != bar.font || *d != dpi) {
            let size = 12.5 * dpi as f32 / 96.0;
            let f = gfx::text_format(&st.dw, &bar.font, DWRITE_FONT_WEIGHT_NORMAL, size, false)?;
            st.format = Some((bar.font.clone(), dpi, f));
        }
        let f = &st.format.as_ref()?.2;
        let m = gfx::metrics(&gfx::layout(&st.dw, text, f, 2000.0)?);
        let ds = dpi as f32 / 96.0;
        let (w, h) = (
            (m.width + 20.0 * ds).ceil() as i32,
            (m.height + 10.0 * ds).ceil() as i32,
        );
        let x = (cx - w / 2).clamp(area.x, (area.right() - w).max(area.x));
        let restyle = (st.background, st.color) != (bar.background, bar.text);
        st.text = text.to_string();
        st.size = (w, h);
        st.background = bar.background;
        st.color = bar.text;
        Some((st.hwnd, restyle, x, w, h))
    });
    let Some((h, restyle, x, w, ht)) = place else { return };
    if restyle {
        crate::ui::launcher::style_window(h, bar, false);
    }
    // SAFETY: plain window calls on our own window.
    unsafe {
        if IsWindowVisible(h).as_bool() {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, top, w, ht, SWP_NOACTIVATE);
            let _ = InvalidateRect(Some(h), None, false);
        } else {
            win32::show_topmost(h, x, top, w, ht);
        }
    }
}

pub fn hide() {
    if let Some(h) = ST.with(|s| s.borrow().as_ref().map(|st| st.hwnd)) {
        // SAFETY: plain window call on our own window.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

fn paint() {
    ST.with(|s| {
        let mut s = s.borrow_mut();
        let Some(st) = s.as_mut() else { return };
        if st.target.is_none() {
            st.target = gfx::hwnd_target(&st.d2d, st.hwnd, st.size, true);
        }
        let (Some(target), Some((_, _, f))) = (st.target.clone(), st.format.as_ref()) else {
            return;
        };
        gfx::fit_target(&target, st.size);
        let rt: ID2D1RenderTarget = target.into();
        let p = Canvas::new(rt.clone(), &st.dw);
        let (w, h) = (st.size.0 as f32, st.size.1 as f32);
        // SAFETY: drawing calls between BeginDraw and EndDraw on a live target.
        let ok = unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&gfx::color(0, 0.0)));
            p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, st.background, 0.98);
            if let Some((layout, m)) = p.layout(&st.text, f, w) {
                let at = (((w - m.width) / 2.0).round(), ((h - m.height) / 2.0).round());
                p.draw_text(&layout, at, st.color, 1.0);
            }
            rt.EndDraw(None, None).is_ok()
        };
        if !ok {
            // Device lost: recreated at the next paint.
            st.target = None;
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
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        // The mouse goes through it.
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}
