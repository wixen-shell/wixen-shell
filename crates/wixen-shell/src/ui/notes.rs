//! A window of notes: the logo and a title, then text blocks ([`Note`]), a button that closes it
//! and maybe a second one for an action, which the main loop picks up with [`take_action`]. It shows
//! the welcome (first start) and what's new (first start of a new version, or the changelog from
//! the tray menu), in the bar's font and colours, on acrylic. Centred on a monitor, always on
//! top; it scrolls (wheel, arrows, Page Up / Down) and closes with its button, Escape or Enter,
//! never on its own: shown at startup, the focus may move away before it is read.

use std::cell::{Cell, RefCell};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::release::Note;
use crate::sys::win32;
use crate::ui::gfx::{self, Canvas, Surface};

const CLASS: PCWSTR = w!("WixenNotes");
/// At 96 dpi.
const WIDTH: f32 = 580.0;
const PAD: f32 = 24.0;
const FOOTER: f32 = 64.0;
const BUTTON: (f32, f32) = (104.0, 32.0);
/// Of the monitor's work area.
const MAX_HEIGHT: f32 = 0.8;
/// The logo's side, at 96 dpi.
const LOGO: f32 = 48.0;

struct Fonts {
    title: IDWriteTextFormat,
    version: IDWriteTextFormat,
    heading: IDWriteTextFormat,
    text: IDWriteTextFormat,
    button: IDWriteTextFormat,
}

/// A laid-out text of the scrolled content, `y` from the content's top.
struct Item {
    layout: IDWriteTextLayout,
    x: f32,
    y: f32,
    rgb: u32,
}

struct State {
    hwnd: HWND,
    bar: BarConfig,
    gfx: Option<Surface<Fonts>>,
    size: (i32, i32),
    title: IDWriteTextLayout,
    /// Where the title goes, right of the logo.
    title_at: (f32, f32),
    /// The application icon, premultiplied BGRA `logo_size` × `logo_size`.
    logo: Option<Vec<u8>>,
    logo_size: u32,
    items: Vec<Item>,
    /// Top of the scrolled content, its height and the visible height (pixels).
    top: f32,
    content: f32,
    view: f32,
    scroll: f32,
    /// The button that closes the window first, then the action's, if any.
    buttons: Vec<(D2D_RECT_F, String)>,
    hover: Option<usize>,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    /// The action's button was clicked.
    static ACTION: Cell<bool> = const { Cell::new(false) };
}

/// Whether the action's button was clicked since the last call.
pub fn take_action() -> bool {
    ACTION.with(|a| a.replace(false))
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn make_fonts(dw: &IDWriteFactory, font: &str, scale: f32) -> Option<Fonts> {
    let format = |weight, size: f32| {
        let f = gfx::text_format(dw, font, weight, size * scale, false)?;
        // SAFETY: plain COM call on a live format.
        let _ = unsafe { f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP) };
        Some(f)
    };
    Some(Fonts {
        title: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 20.0)?,
        version: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 16.0)?,
        heading: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
        text: format(DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
        button: format(DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
    })
}

/// `text` without its Markdown marks (`**`, backquotes) and the UTF-16 ranges that were bold.
// shortcut: links ([text](url)) are shown as written; handle them once a changelog has one.
fn inline(text: &str) -> (String, Vec<DWRITE_TEXT_RANGE>) {
    let mut out = String::new();
    let mut bold = Vec::new();
    let mut start = None;
    let mut at = 0u32;
    for (i, part) in text.replace('`', "").split("**").enumerate() {
        if i > 0 {
            match start.take() {
                None => start = Some(at),
                Some(s) => bold.push(DWRITE_TEXT_RANGE {
                    startPosition: s,
                    length: at - s,
                }),
            }
        }
        out.push_str(part);
        at += part.encode_utf16().count() as u32;
    }
    (out, bold)
}

/// Lay out `notes` in a column `width` wide; returns the items and the content's height.
fn lay_out(notes: &[Note], g: &Surface<Fonts>, bar: &BarConfig, width: f32) -> (Vec<Item>, f32) {
    let s = g.scale;
    let several = notes.iter().filter(|n| matches!(n, Note::Version(_))).count() > 1;
    let mut items = Vec::new();
    let mut y = 0.0;
    let mut add = |text: &str, format: &IDWriteTextFormat, x: f32, y: f32, rgb: u32| -> f32 {
        let (plain, bold) = inline(text);
        let Some(layout) = gfx::layout(&g.dw, &plain, format, width - x) else {
            return 0.0;
        };
        for range in bold {
            // SAFETY: plain COM call on a live layout.
            let _ = unsafe { layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range) };
        }
        let h = gfx::metrics(&layout).height;
        items.push(Item {
            layout,
            x: PAD * s + x,
            y,
            rgb,
        });
        h
    };
    for (i, note) in notes.iter().enumerate() {
        let gap = if i == 0 { 0.0 } else { 1.0 };
        match note {
            Note::Version(v) if several => {
                y += gap * 24.0 * s;
                y += add(v, &g.version, 0.0, y, bar.text) + 2.0 * s;
            }
            Note::Version(_) => {}
            Note::Heading(t) => {
                y += gap * 14.0 * s;
                y += add(t, &g.heading, 0.0, y, bar.accent) + 6.0 * s;
            }
            Note::Bullet(t) => {
                let indent = 18.0 * s;
                add("•", &g.text, 2.0 * s, y, bar.dim);
                y += add(t, &g.text, indent, y, bar.text) + 7.0 * s;
            }
            Note::Text(t) => {
                y += add(t, &g.text, 0.0, y, bar.text) + 10.0 * s;
            }
        }
    }
    (items, y)
}

/// Show `title`, `notes`, a button `close_label` and, with `action`, a button for it (see
/// [`take_action`]), centred on work area `work` (monitor at `dpi`), in place of any shown.
pub fn open(
    title: &str,
    notes: &[Note],
    close_label: &str,
    action: Option<&str>,
    work: Rect,
    dpi: u32,
    bar: &BarConfig,
) {
    close();
    if notes.is_empty() {
        return;
    }
    win32::register_class(CLASS, Some(wndproc));
    let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell")) else {
        return;
    };
    crate::ui::launcher::style_window(h, bar, true);
    let s = dpi as f32 / 96.0;
    let mut surface = None;
    let built = Surface::ensure(&mut surface, s, &bar.font, make_fonts).and_then(|g| {
        let width = (WIDTH - 2.0 * PAD) * s;
        let logo = (LOGO * s).round();
        let gap = 14.0 * s;
        let title = gfx::layout(&g.dw, title, &g.title, width - logo - gap)?;
        let title_h = gfx::metrics(&title).height;
        let title_at = (PAD * s + logo + gap, (PAD * s + (logo - title_h) / 2.0).round());
        let top = PAD * s + logo.max(title_h) + 18.0 * s;
        let (items, content) = lay_out(notes, g, bar, width);
        // The action's button fits its label.
        let action_w = action
            .and_then(|a| gfx::layout(&g.dw, a, &g.button, width))
            .map(|l| (gfx::metrics(&l).width + 32.0 * s).max(BUTTON.0 * s));
        Some((title, title_at, top, items, content, action_w))
    });
    let Some((title, title_at, top, items, content, action_w)) = built else {
        // SAFETY: our own window, just made.
        let _ = unsafe { DestroyWindow(h) };
        return;
    };
    let w = (WIDTH * s).round() as i32;
    let footer = FOOTER * s;
    let ht = ((top + content + footer).min(work.h as f32 * MAX_HEIGHT)).round() as i32;
    let (bw, bh) = (BUTTON.0 * s, BUTTON.1 * s);
    let (wf, hf) = (w as f32, ht as f32);
    let (top_y, bottom_y) = (hf - (footer + bh) / 2.0, hf - (footer - bh) / 2.0);
    let right = wf - PAD * s;
    let mut buttons = vec![(gfx::rect(right - bw, top_y, right, bottom_y), close_label.to_string())];
    if let (Some(a), Some(aw)) = (action, action_w) {
        let r = right - bw - 8.0 * s;
        buttons.push((gfx::rect(r - aw, top_y, r, bottom_y), a.to_string()));
    }
    ST.with(|st| {
        *st.borrow_mut() = Some(State {
            hwnd: h,
            bar: bar.clone(),
            gfx: surface,
            size: (w, ht),
            title,
            title_at,
            logo: logo((LOGO * s).round() as i32),
            logo_size: (LOGO * s).round() as u32,
            items,
            top,
            content,
            view: hf - top - footer,
            scroll: 0.0,
            buttons,
            hover: None,
        })
    });
    let x = work.x + (work.w - w) / 2;
    let y = work.y + (work.h - ht) / 2;
    win32::show_topmost(h, x, y, w, ht);
    crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
}

/// The application icon (resource 1, see `wixen-shell.rc`) as premultiplied BGRA `size` × `size`.
fn logo(size: i32) -> Option<Vec<u8>> {
    const APP_ICON: u16 = 1;
    // SAFETY: loads an icon of this executable, read then destroyed here.
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        let icon = LoadImageW(
            Some(hinst.into()),
            PCWSTR(APP_ICON as usize as *const u16),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
        .ok()?;
        let icon = HICON(icon.0);
        let px = crate::sys::systray::icon_pixels(icon, size as u32);
        let _ = DestroyIcon(icon);
        px
    }
}

/// Close the window (also before exit: its Direct2D objects go with it).
pub fn close() {
    let Some(st) = ST.with(|s| s.borrow_mut().take()) else {
        return;
    };
    // SAFETY: our own window, on this thread.
    let _ = unsafe { DestroyWindow(st.hwnd) };
}

fn scroll_by(dy: f32) {
    let h = with(|st| {
        let max = (st.content - st.view).max(0.0);
        st.scroll = (st.scroll + dy).clamp(0.0, max);
        st.hwnd
    });
    if let Some(h) = h {
        // SAFETY: our own window.
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let xy = || ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
    let button_at = |(x, y): (f32, f32)| {
        with(|st| {
            let inside = |b: &D2D_RECT_F| x >= b.left && x < b.right && y >= b.top && y < b.bottom;
            st.buttons.iter().position(|(b, _)| inside(b))
        })
        .flatten()
    };
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint();
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let over = button_at(xy());
            if with(|st| std::mem::replace(&mut st.hover, over) != over) == Some(true) {
                let _ = InvalidateRect(Some(h), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(i) = button_at(xy()) {
                if i == 1 {
                    ACTION.with(|a| a.set(true));
                }
                close();
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let notches = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            scroll_by(-notches * 60.0 * crate::ui::notify::scale(h));
            LRESULT(0)
        }
        WM_KEYDOWN => {
            const VK_RETURN: usize = 0x0D;
            const VK_ESCAPE: usize = 0x1B;
            const VK_PRIOR: usize = 0x21;
            const VK_NEXT: usize = 0x22;
            const VK_UP: usize = 0x26;
            const VK_DOWN: usize = 0x28;
            let line = 40.0 * crate::ui::notify::scale(h);
            let page = with(|st| st.view).unwrap_or(0.0) - line;
            match wp.0 {
                VK_RETURN | VK_ESCAPE => close(),
                VK_UP => scroll_by(-line),
                VK_DOWN => scroll_by(line),
                VK_PRIOR => scroll_by(-page),
                VK_NEXT => scroll_by(page),
                _ => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}

fn paint() {
    with(|st| {
        let Some((rt, _)) = st.gfx.as_mut().and_then(|g| g.target(st.hwnd, st.size)) else {
            return;
        };
        let Some(mut g) = st.gfx.take() else { return };
        if !unsafe { draw(st, &rt, &g) } {
            // Device lost (sleep, driver update): recreated and drawn again right away.
            g.lost();
            let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
        }
        st.gfx = Some(g);
    });
}

unsafe fn draw(st: &State, rt: &ID2D1RenderTarget, g: &Surface<Fonts>) -> bool {
    let s = g.scale;
    let c = &st.bar;
    let p = Canvas::new(rt.clone(), &g.dw);
    let (w, h) = (st.size.0 as f32, st.size.1 as f32);
    let pad = PAD * s;
    rt.BeginDraw();
    rt.Clear(Some(&gfx::color(0, 0.0)));
    p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, c.background, 0.74);
    if let Some(b) = st.logo.as_ref().and_then(|px| gfx::bitmap(rt, st.logo_size, px)) {
        let side = st.logo_size as f32;
        let at = gfx::rect(pad, pad, pad + side, pad + side);
        rt.DrawBitmap(&b, Some(&at), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
    }
    p.draw_text(&st.title, st.title_at, c.text, 1.0);
    let bottom = st.top + st.view;
    rt.PushAxisAlignedClip(&gfx::rect(0.0, st.top, w, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
    for item in &st.items {
        let y = (st.top + item.y - st.scroll).round();
        p.draw_text(&item.layout, (item.x, y), item.rgb, 1.0);
    }
    rt.PopAxisAlignedClip();
    // Lines where the content is cut.
    if st.scroll > 0.0 {
        p.fill(gfx::rect(pad, st.top - 1.0, w - pad, st.top), 0.0, c.text, 0.1);
    }
    if st.scroll < st.content - st.view - 0.5 {
        p.fill(gfx::rect(pad, bottom, w - pad, bottom + 1.0), 0.0, c.text, 0.1);
    }
    // The close button in the accent colour, the action's discreet.
    for (i, (b, text)) in st.buttons.iter().enumerate() {
        let hovered = st.hover == Some(i);
        let (fill, alpha, ink) = match (i, hovered) {
            (0, _) => (c.accent, if hovered { 1.0 } else { 0.85 }, c.background),
            (_, true) => (c.text, 0.16, c.text),
            _ => (c.text, 0.08, c.text),
        };
        p.fill(*b, 6.0 * s, fill, alpha);
        if let Some((label, m)) = p.layout(text, &g.button, b.right - b.left) {
            let at = (
                (b.left + (b.right - b.left - m.width) / 2.0).round(),
                (b.top + (b.bottom - b.top - m.height) / 2.0).round(),
            );
            p.draw_text(&label, at, ink, 1.0);
        }
    }
    rt.EndDraw(None, None).is_ok()
}

#[cfg(test)]
mod tests {
    use super::inline;

    #[test]
    fn inline_marks() {
        let (text, bold) = inline("**Dock**: `wxm` and **é**");
        assert_eq!(text, "Dock: wxm and é");
        let ranges: Vec<(u32, u32)> = bold.iter().map(|r| (r.startPosition, r.length)).collect();
        assert_eq!(ranges, [(0, 4), (14, 1)]);
    }
}
