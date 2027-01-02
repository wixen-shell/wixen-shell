//! A window of notes: the logo and a title, then text blocks ([`Note`]), a button that closes it
//! and maybe others for actions, which the main loop picks up with [`take_action`]. It shows
//! the welcome (first start) and what's new (first start of a new version, or the changelog from
//! the tray menu), in the bar's font and colours, translucent, styled like rendered Markdown. Centred on a monitor, always on
//! top; it scrolls (wheel, arrows, Page Up / Down) and closes with its button, Escape or Enter,
//! never on its own: shown at startup, the focus may move away before it is read.

use std::cell::{Cell, RefCell};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_HIT_TEST_METRICS, DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Vector2;
use wixen_core::config::BarConfig;
use wixen_core::geom::Rect;

use crate::release::Note;
use crate::sys::win32;
use crate::ui::gfx::{self, Canvas, Surface};
use crate::ui::pane::{self, Look};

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
/// Of inline code (Windows 11 ships it), and its size at 96 dpi.
const MONO: &str = "Cascadia Mono";
const MONO_SIZE: f32 = 13.0;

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
    /// Behind inline code, from the item's origin.
    code: Vec<D2D_RECT_F>,
    /// Link texts, in the accent colour.
    links: Vec<DWRITE_TEXT_RANGE>,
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
    /// Horizontal lines, `y` from the content's top.
    rules: Vec<f32>,
    /// Top of the scrolled content, its height and the visible height (pixels).
    top: f32,
    content: f32,
    view: f32,
    scroll: f32,
    /// The button that closes the window first, then the actions', right to left.
    buttons: Vec<(D2D_RECT_F, String)>,
    hover: Option<usize>,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    /// The action whose button was clicked.
    static ACTION: Cell<Option<usize>> = const { Cell::new(None) };
}

/// The action (its index in `open`'s `actions`) whose button was clicked since the last call.
pub fn take_action() -> Option<usize> {
    ACTION.with(|a| a.take())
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
        version: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 18.0)?,
        heading: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0)?,
        text: format(DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
        button: format(DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
    })
}

/// The UTF-16 ranges of `inline`'s text set apart by Markdown marks.
#[derive(Debug, Default)]
struct Marks {
    bold: Vec<DWRITE_TEXT_RANGE>,
    code: Vec<DWRITE_TEXT_RANGE>,
    links: Vec<DWRITE_TEXT_RANGE>,
}

/// `text` without its Markdown marks (`**bold**`, `` `code` ``, `[link](url)`, whose url is left
/// out) and where they were. A mark left open is dropped.
fn inline(text: &str) -> (String, Marks) {
    let mut out = String::new();
    let mut marks = Marks::default();
    let (mut bold, mut code) = (None, None);
    let at = |out: &String| out.encode_utf16().count() as u32;
    let range = |start: u32, end: u32| DWRITE_TEXT_RANGE {
        startPosition: start,
        length: end - start,
    };
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            match code.take() {
                None => code = Some(at(&out)),
                Some(s) => marks.code.push(range(s, at(&out))),
            }
            rest = &rest[1..];
            continue;
        }
        if code.is_none() && rest.starts_with("**") {
            match bold.take() {
                None => bold = Some(at(&out)),
                Some(s) => marks.bold.push(range(s, at(&out))),
            }
            rest = &rest[2..];
            continue;
        }
        let link = (code.is_none() && c == '[')
            .then(|| rest[1..].split_once("]("))
            .flatten()
            .filter(|(label, _)| !label.contains(['[', ']']))
            .and_then(|(label, url)| Some((label, url.split_once(')')?.1)));
        if let Some((label, after)) = link {
            let s = at(&out);
            out.push_str(label);
            marks.links.push(range(s, at(&out)));
            rest = after;
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    (out, marks)
}

/// Where `range` of `layout` is drawn, one rectangle per line, padded like inline code.
fn code_rects(layout: &IDWriteTextLayout, range: DWRITE_TEXT_RANGE, s: f32) -> Vec<D2D_RECT_F> {
    let mut hits = [DWRITE_HIT_TEST_METRICS::default(); 8];
    let mut n = 0;
    // SAFETY: plain COM call on a live layout, writing at most `hits.len()` metrics.
    let ok = unsafe { layout.HitTestTextRange(range.startPosition, range.length, 0.0, 0.0, Some(&mut hits), &mut n) };
    if ok.is_err() {
        return Vec::new();
    }
    let pad = 3.0 * s;
    hits[..(n as usize).min(hits.len())]
        .iter()
        .map(|m| gfx::rect(m.left - pad, m.top, m.left + m.width + pad, m.top + m.height))
        .collect()
}

/// Lay out `notes` in a column `width` wide; returns the items, the horizontal lines and the
/// content's height.
fn lay_out(notes: &[Note], g: &Surface<Fonts>, bar: &BarConfig, width: f32) -> (Vec<Item>, Vec<f32>, f32) {
    let s = g.scale;
    let several = notes.iter().filter(|n| matches!(n, Note::Version(_))).count() > 1;
    let mut items = Vec::new();
    let mut rules = Vec::new();
    let mut y = 0.0;
    let mono = win32::wide(MONO);
    let mut add = |text: &str, format: &IDWriteTextFormat, x: f32, y: f32, rgb: u32| -> f32 {
        let (plain, marks) = inline(text);
        let Some(layout) = gfx::layout(&g.dw, &plain, format, width - x) else {
            return 0.0;
        };
        // SAFETY: plain COM calls on a live layout; `mono` is null-terminated and outlives them.
        unsafe {
            for &range in &marks.bold {
                let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range);
            }
            for &range in &marks.code {
                let _ = layout.SetFontFamilyName(PCWSTR(mono.as_ptr()), range);
                let _ = layout.SetFontSize(MONO_SIZE * s, range);
            }
        }
        // (After the font changes, which move the text.)
        let code = marks.code.iter().flat_map(|&r| code_rects(&layout, r, s)).collect();
        let h = gfx::metrics(&layout).height;
        items.push(Item {
            layout,
            x: PAD * s + x,
            y,
            rgb,
            code,
            links: marks.links,
        });
        h
    };
    for (i, note) in notes.iter().enumerate() {
        let gap = if i == 0 { 0.0 } else { 1.0 };
        match note {
            Note::Version(v) if several => {
                y += gap * 24.0 * s;
                y += add(v, &g.version, 0.0, y, bar.text) + 6.0 * s;
                rules.push(y);
                y += 8.0 * s;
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
            Note::Rule => {
                y += 6.0 * s;
                rules.push(y);
                y += 14.0 * s;
            }
        }
    }
    (items, rules, y)
}

/// Show `title`, `notes`, a button `close_label` and, to its left, one for each of `actions` (see
/// [`take_action`]), centred on work area `work` (monitor at `dpi`), in place of any shown.
pub fn open(title: &str, notes: &[Note], close_label: &str, actions: &[&str], work: Rect, dpi: u32, bar: &BarConfig) {
    close();
    if notes.is_empty() {
        return;
    }
    win32::register_class(CLASS, Some(wndproc));
    let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell")) else {
        return;
    };
    pane::style_window(h, true);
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
        let (items, rules, content) = lay_out(notes, g, bar, width);
        // An action's button fits its label.
        let action_w: Vec<f32> = actions
            .iter()
            .map(|a| {
                gfx::layout(&g.dw, a, &g.button, width)
                    .map_or(BUTTON.0 * s, |l| (gfx::metrics(&l).width + 32.0 * s).max(BUTTON.0 * s))
            })
            .collect();
        Some((title, title_at, top, items, rules, content, action_w))
    });
    let Some((title, title_at, top, items, rules, content, action_w)) = built else {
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
    let mut r = right - bw;
    for (a, aw) in actions.iter().zip(action_w) {
        r -= 8.0 * s;
        buttons.push((gfx::rect(r - aw, top_y, r, bottom_y), a.to_string()));
        r -= aw;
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
            rules,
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

/// The header logo (`assets/wixen-header.svg`) as premultiplied BGRA `size` × `size`.
fn logo(size: i32) -> Option<Vec<u8>> {
    use resvg::tiny_skia::{Pixmap, Transform};
    let tree =
        resvg::usvg::Tree::from_str(include_str!("../../../../assets/wixen-header.svg"), &Default::default()).ok()?;
    let size = size as u32;
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    let mut pix = Pixmap::new(size, size)?;
    resvg::render(&tree, Transform::from_scale(scale, scale), &mut pix.as_mut());
    Some(
        pix.data()
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect(),
    )
}

pub fn is_open() -> bool {
    ST.with(|s| s.try_borrow().map_or(true, |g| g.is_some()))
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
                if i > 0 {
                    ACTION.with(|a| a.set(Some(i - 1)));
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
        let look = Look::new(&st.bar, st.bar.panels, false);
        let Some((rt, _)) = st.gfx.as_mut().and_then(|g| g.target(st.hwnd, st.size, look)) else {
            return;
        };
        let Some(mut g) = st.gfx.take() else { return };
        if !g.show(unsafe { draw(st, &rt, &g) }) {
            // Device lost (sleep, driver update): recreated and drawn again right away.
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
    p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, c.background, c.panels.opacity);
    if let Some(b) = st.logo.as_ref().and_then(|px| gfx::bitmap(rt, st.logo_size, px)) {
        let side = st.logo_size as f32;
        let at = gfx::rect(pad, pad, pad + side, pad + side);
        rt.DrawBitmap(&b, Some(&at), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
    }
    p.draw_text(&st.title, st.title_at, c.text, 1.0);
    let bottom = st.top + st.view;
    rt.PushAxisAlignedClip(&gfx::rect(0.0, st.top, w, bottom), D2D1_ANTIALIAS_MODE_ALIASED);
    let accent = p.brush(c.accent, 1.0);
    for item in &st.items {
        let y = (st.top + item.y - st.scroll).round();
        for r in &item.code {
            let at = gfx::rect(item.x + r.left, y + r.top, item.x + r.right, y + r.bottom);
            p.fill(at, 4.0 * s, c.text, 0.1);
        }
        // (The brush is the render target's, so set at each paint: a lost device makes another.)
        if let Some(brush) = &accent {
            for &range in &item.links {
                let _ = item.layout.SetDrawingEffect(brush, range);
            }
        }
        // (Not `draw_text`: emoji in colour, which would stay opaque in the texts that fade elsewhere.)
        if let Some(brush) = p.brush(item.rgb, 1.0) {
            let options = D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
            rt.DrawTextLayout(Vector2 { X: item.x, Y: y }, &item.layout, &brush, options);
        }
    }
    for &r in &st.rules {
        let y = (st.top + r - st.scroll).round();
        p.fill(gfx::rect(pad, y, w - pad, y + 1.0), 0.0, c.text, 0.12);
    }
    rt.PopAxisAlignedClip();
    // Lines where the content is cut.
    if st.scroll > 0.0 {
        p.fill(gfx::rect(pad, st.top - 1.0, w - pad, st.top), 0.0, c.text, 0.1);
    }
    if st.scroll < st.content - st.view - 0.5 {
        p.fill(gfx::rect(pad, bottom, w - pad, bottom + 1.0), 0.0, c.text, 0.1);
    }
    // The close button in the accent colour, the actions' discreet.
    for (i, (b, text)) in st.buttons.iter().enumerate() {
        let hovered = st.hover == Some(i);
        let (fill, alpha, ink) = match (i, hovered) {
            (0, _) => (c.accent, if hovered { 1.0 } else { 0.85 }, c.background),
            (_, true) => (c.text, 0.16, c.text),
            _ => (c.text, 0.08, c.text),
        };
        p.fill(*b, 6.0 * s, fill, alpha);
        p.text_in(text, &g.button, *b, ink, 1.0);
    }
    rt.EndDraw(None, None).is_ok()
}

#[cfg(test)]
mod tests {
    use super::inline;
    use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_RANGE;

    fn pairs(ranges: &[DWRITE_TEXT_RANGE]) -> Vec<(u32, u32)> {
        ranges.iter().map(|r| (r.startPosition, r.length)).collect()
    }

    #[test]
    fn inline_marks() {
        let (text, m) = inline("**Dock**: `wxm` and **é**, `a**b` [semver](https://semver.org) [x] y");
        assert_eq!(text, "Dock: wxm and é, a**b semver [x] y");
        assert_eq!(pairs(&m.bold), [(0, 4), (14, 1)]);
        assert_eq!(pairs(&m.code), [(6, 3), (17, 4)]);
        assert_eq!(pairs(&m.links), [(22, 6)]);
    }
}
