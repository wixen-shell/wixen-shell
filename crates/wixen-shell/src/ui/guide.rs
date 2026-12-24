//! The layout guide: a small picture of the screen (the bar, the dock, a few windows) that follows
//! the options chosen under it. Nothing changes before Apply, which the main loop picks up with
//! [`take`]. Offered by the welcome and after an update, and in the tray menu. Drawn like the notes
//! window (`ui::notes`); with the keyboard: Up / Down, Left / Right, Enter, Escape.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, ID2D1StrokeStyle, D2D1_DASH_STYLE_DASH, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::config::{BarConfig, Config, DockSide, DockVisible};
use wixen_core::geom::Rect;

use crate::i18n::tr;
use crate::sys::win32;
use crate::ui::gfx::{self, mix, Canvas, Surface};
use crate::ui::pane::{self, Look};

const CLASS: PCWSTR = w!("WixenGuide");
const TIMER_ANIM: usize = 1;
const ANIM_MS: f32 = 220.0;
/// The dock that follows the focus goes to the other monitor of the picture, and back.
const TIMER_FOLLOW: usize = 2;
const FOLLOW_MS: u32 = 1800;
/// At 96 dpi.
const WIDTH: f32 = 580.0;
const PAD: f32 = 24.0;
/// The picture's top; its size, in its own units (scaled to the window's width).
const PICTURE_TOP: f32 = 66.0;
const PICTURE: (f32, f32) = (640.0, 250.0);
const CAPTION: f32 = 48.0;
const ROW: f32 = 46.0;
const FOOTER: f32 = 64.0;
const BUTTON: (f32, f32) = (104.0, 32.0);

/// The options of the guide, by row.
const PANELS: usize = 0;
const SIDE: usize = 1;
const LENGTH: usize = 2;
const VISIBLE: usize = 3;
const PER_MONITOR: usize = 4;

const SIDES: [DockSide; 3] = [DockSide::Left, DockSide::Bottom, DockSide::Right];

/// What the guide sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    detached: bool,
    side: DockSide,
    extend: bool,
    visible: DockVisible,
    per_monitor: bool,
}

impl Choice {
    pub fn of(cfg: &Config) -> Self {
        Choice {
            detached: cfg.panels_detached,
            side: cfg.dock_side,
            extend: cfg.dock_extend,
            visible: cfg.dock_visible,
            per_monitor: cfg.dock_per_monitor,
        }
    }

    /// The configuration options to set to go from `old` to this.
    pub fn changes(&self, old: &Choice) -> Vec<(&'static str, &'static str)> {
        let yes = |b| if b { "true" } else { "false" };
        let mut out = Vec::new();
        if self.detached != old.detached {
            out.push(("general:panels_detached", yes(self.detached)));
        }
        if self.side != old.side {
            let side = match self.side {
                DockSide::Bottom => "bottom",
                DockSide::Left => "left",
                DockSide::Right => "right",
            };
            out.push(("dock:position", side));
        }
        // (Attached, the dock is extended whatever the file says, which is then not known here.)
        if self.detached && (self.extend != old.extend || !old.detached) {
            out.push(("dock:extend", yes(self.extend)));
        }
        if self.visible != old.visible {
            let visible = match self.visible {
                DockVisible::Off => "off",
                DockVisible::Primary => "primary",
                DockVisible::Active => "active",
                DockVisible::All => "all",
            };
            out.push(("dock:always_visible", visible));
        }
        if self.per_monitor != old.per_monitor {
            out.push(("dock:per_monitor", yes(self.per_monitor)));
        }
        out
    }

    /// The option of `row` chosen, in the order they show in. `visibles`: those of `VISIBLE`.
    fn get(&self, row: usize, visibles: &[DockVisible]) -> usize {
        match row {
            PANELS => !self.detached as usize,
            SIDE => SIDES.iter().position(|s| *s == self.side).unwrap_or(0),
            LENGTH => (self.extend || !self.detached) as usize,
            VISIBLE => visibles.iter().position(|v| *v == self.visible).unwrap_or(0),
            _ => self.per_monitor as usize,
        }
    }

    fn set(&mut self, row: usize, option: usize, visibles: &[DockVisible]) {
        match row {
            PANELS => self.detached = option == 0,
            SIDE => self.side = SIDES[option],
            LENGTH => self.extend = option == 1,
            VISIBLE => self.visible = visibles[option],
            _ => self.per_monitor = option == 1,
        }
    }

    /// Why `row` changes nothing with the other options, if it does not.
    fn moot(&self, row: usize) -> Option<&'static str> {
        match row {
            LENGTH if !self.detached => Some(tr().guide_attached),
            PER_MONITOR if self.visible == DockVisible::Primary => Some(tr().guide_one_dock),
            _ => None,
        }
    }
}

/// A rectangle of the picture, filled with `rgb` at `alpha` and outlined.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    r: [f32; 4],
    radius: f32,
    rgb: u32,
    alpha: f32,
    line: u32,
    line_alpha: f32,
    dashed: bool,
}

/// The picture for `c`: the main monitor, and another one if there are `two`, which has the focus
/// if `away`. Always the same number of shapes in the same order, so that each one moves from a
/// picture to the next.
fn picture(c: &Choice, two: bool, away: bool, bar: &BarConfig) -> Vec<Shape> {
    let mut out = Vec::new();
    if two {
        let (main, other) = ((2.0, 5.0, 404.0, 240.0), (418.0, 113.0, 220.0, 132.0));
        screen(&mut out, c, bar, main, 1.0, (true, !away), true);
        screen(&mut out, c, bar, other, 0.62, (false, away), true);
    } else {
        screen(&mut out, c, bar, (108.0, 5.0, 424.0, 240.0), 1.0, (true, true), false);
    }
    out
}

/// One monitor at `x`, `y`, `w` × `h`, what is on it `k` times its size: the `main` one or not,
/// `active` (it has the focus) or not.
fn screen(
    out: &mut Vec<Shape>,
    c: &Choice,
    bar: &BarConfig,
    (x, y, w, h): (f32, f32, f32, f32),
    k: f32,
    (main, active): (bool, bool),
    two: bool,
) {
    // The applications not pinned: two have a window on the main monitor, one on the other.
    const APPS: [u32; 3] = [0x4F_B2_86, 0xE0_A0_3A, 0xC0_6B_D0];
    let mut add = |l: f32, t: f32, w: f32, h: f32, radius: f32, rgb: u32, alpha: f32| {
        out.push(Shape {
            r: [x + l, y + t, x + l + w, y + t + h],
            radius,
            rgb,
            alpha,
            line: bar.text,
            line_alpha: 0.0,
            dashed: false,
        });
        out.len() - 1
    };
    let gap = 8.0 * k;
    let (bar_h, dock_h) = (16.0 * k, 26.0 * k);
    let radius = if c.detached { 4.0 * k } else { 0.0 };
    let extend = c.extend || !c.detached;
    let column = c.side != DockSide::Bottom;
    let mut lines = vec![(add(0.0, 0.0, w, h, 4.0, bar.accent, 0.28), bar.text, 0.3, false)];

    // The dock: always shown (its place kept free), called by the mouse, or none on this monitor.
    let (fixed, none) = match c.visible {
        DockVisible::Off => (false, false),
        DockVisible::Primary => (main, !main),
        DockVisible::Active => (active, !active),
        DockVisible::All => (true, false),
    };
    let edge = match (c.detached, column) {
        (false, _) => 0.0,
        (true, true) => gap,
        (true, false) => gap / 2.0,
    };

    // The windows.
    let (bar_x, bar_y) = if c.detached { (gap, gap / 2.0) } else { (0.0, 0.0) };
    let top = bar_y + bar_h + gap;
    let kept = if fixed { edge + dock_h + gap } else { gap };
    let left = if c.side == DockSide::Left { kept } else { gap };
    let right = w - if c.side == DockSide::Right { kept } else { gap };
    let bottom = h - if c.side == DockSide::Bottom { kept } else { gap };
    let mid = left + (right - left) * 0.56;
    let half = (bottom - top - gap) / 2.0;
    let small = right - mid - gap / 2.0;
    let (a, b) = if main { (APPS[0], APPS[1]) } else { (APPS[2], bar.dim) };
    let windows = [
        (left, top, mid - left - gap / 2.0, bottom - top, a),
        (mid + gap / 2.0, top, small, half, b),
        (mid + gap / 2.0, top + half + gap, small, half, bar.dim),
    ];
    for (i, (l, t, w, h, app)) in windows.into_iter().enumerate() {
        let shape = add(l, t, w, h, 4.0 * k, mix(bar.background, bar.text, 0.14), 1.0);
        let focused = active && i == 0;
        lines.push(match focused {
            true => (shape, bar.accent, 1.0, false),
            false => (shape, bar.text, 0.2, false),
        });
        add(l + 5.0 * k, t + 5.0 * k, 7.0 * k, 7.0 * k, 2.0 * k, app, 1.0);
        add(l + 15.0 * k, t + 7.0 * k, 28.0 * k, 3.0 * k, 1.5 * k, bar.text, 0.35);
    }

    // The bar: workspaces, clock, modules.
    let shape = add(bar_x, bar_y, w - 2.0 * bar_x, bar_h, radius, bar.background, 1.0);
    lines.push((shape, bar.text, 0.15, false));
    let cy = bar_y + bar_h / 2.0;
    add(
        bar_x + 7.0 * k,
        cy - 2.0 * k,
        10.0 * k,
        4.0 * k,
        2.0 * k,
        bar.accent,
        1.0,
    );
    for i in 0..2 {
        let l = bar_x + (21.0 + 8.0 * i as f32) * k;
        add(l, cy - 2.0 * k, 4.0 * k, 4.0 * k, 2.0 * k, bar.text, 0.5);
    }
    add(
        w / 2.0 - 14.0 * k,
        cy - 1.5 * k,
        28.0 * k,
        3.0 * k,
        1.5 * k,
        bar.text,
        0.7,
    );
    for i in 0..3 {
        let l = w - bar_x - (10.0 + 9.0 * i as f32) * k;
        add(l, cy - 2.0 * k, 4.0 * k, 4.0 * k, k, bar.text, 0.5);
    }

    // The dock: three pinned applications, the others, two buttons.
    let (pins, buttons) = (3, 2);
    let split = c.per_monitor && c.visible != DockVisible::Primary;
    let shows = |app: usize| match (two, split) {
        (false, _) => app < 2,
        (true, false) => true,
        (true, true) => (app < 2) == main,
    };
    let others = (0..APPS.len()).filter(|&a| shows(a)).count();
    let (cell, pad, sep, icon) = (19.0 * k, 4.0 * k, 7.0 * k, 13.0 * k);
    let fit = 2.0 * pad + (pins + others + buttons) as f32 * cell + 2.0 * sep;
    // Where it can go along its edge.
    let (from, to) = match (column, c.detached) {
        (true, true) => (top, h - gap),
        (true, false) => (bar_h, h),
        (false, true) => (gap, w - gap),
        (false, false) => (0.0, w),
    };
    let len = if extend { to - from } else { fit.min(to - from) };
    let start = if extend { from } else { (from + to - len) / 2.0 };
    let across = match c.side {
        DockSide::Left => edge,
        DockSide::Right => w - edge - dock_h,
        DockSide::Bottom => h - edge - dock_h,
    };
    let shown = if none { 0.0 } else { 1.0 };
    // At `along` the dock and `off` its outer side, `l` long and `d` deep.
    let mut dock = |along: f32, off: f32, l: f32, d: f32, radius: f32, rgb: u32, alpha: f32| {
        if column {
            add(across + off, along, d, l, radius, rgb, alpha * shown)
        } else {
            add(along, across + off, l, d, radius, rgb, alpha * shown)
        }
    };
    let body = dock(
        start,
        0.0,
        len,
        dock_h,
        radius,
        bar.background,
        if fixed { 1.0 } else { 0.85 },
    );
    lines.push(match fixed {
        true => (body, bar.text, 0.15 * shown, false),
        false => (body, bar.accent, shown, true),
    });
    let (dx, dy) = ((cell - icon) / 2.0, (dock_h - icon) / 2.0);
    for i in 0..pins {
        let at = start + pad + i as f32 * cell + dx;
        dock(at, dy, icon, icon, 3.0 * k, bar.text, 0.55);
    }
    let mut at = start + pad + pins as f32 * cell;
    dock(at + sep / 2.0, dy, k, icon, 0.0, bar.text, 0.3);
    at += sep;
    for (app, rgb) in APPS.into_iter().enumerate() {
        let on = shows(app);
        dock(at + dx, dy, icon, icon, 3.0 * k, rgb, if on { 1.0 } else { 0.0 });
        at += if on { cell } else { 0.0 };
    }
    let end = start + len - pad - buttons as f32 * cell;
    dock(end - sep / 2.0, dy, k, icon, 0.0, bar.text, 0.3);
    for i in 0..buttons {
        let at = end + i as f32 * cell + dx;
        dock(at, dy, icon, icon, icon / 2.0, bar.accent, 1.0);
    }

    for (i, line, alpha, dashed) in lines {
        (out[i].line, out[i].line_alpha, out[i].dashed) = (line, alpha, dashed);
    }
}

/// `from` on its way to `to` (`t` from 0 to 1, eased out).
fn between(from: &[Shape], to: &[Shape], t: f32) -> Vec<Shape> {
    let e = 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    let lerp = |a: f32, b: f32| a + (b - a) * e;
    from.iter()
        .zip(to)
        .map(|(a, b)| Shape {
            r: std::array::from_fn(|i| lerp(a.r[i], b.r[i])),
            radius: lerp(a.radius, b.radius),
            alpha: lerp(a.alpha, b.alpha),
            line_alpha: lerp(a.line_alpha, b.line_alpha),
            ..*b
        })
        .collect()
}

struct Fonts {
    title: IDWriteTextFormat,
    text: IDWriteTextFormat,
    small: IDWriteTextFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Option(usize, usize),
    Apply,
    Later,
}

struct Row {
    top: f32,
    options: Vec<(D2D_RECT_F, &'static str)>,
}

struct State {
    hwnd: HWND,
    bar: BarConfig,
    gfx: Option<Surface<Fonts>>,
    size: (i32, i32),
    choice: Choice,
    two: bool,
    /// The other monitor of the picture has the focus.
    away: bool,
    visibles: Vec<DockVisible>,
    rows: Vec<Row>,
    /// Apply, Later.
    buttons: [D2D_RECT_F; 2],
    hover: Option<Hit>,
    /// The row the keyboard is on, once used.
    row: Option<usize>,
    /// The picture before the last change, the one after, and when it changed.
    from: Vec<Shape>,
    to: Vec<Shape>,
    changed: Instant,
}

thread_local! {
    static ST: RefCell<Option<State>> = const { RefCell::new(None) };
    /// What was applied.
    static CHOSEN: Cell<Option<Choice>> = const { Cell::new(None) };
}

/// What was chosen, once applied since the last call.
pub fn take() -> Option<Choice> {
    CHOSEN.with(|c| c.take())
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    ST.with(|s| s.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn make_fonts(dw: &IDWriteFactory, font: &str, scale: f32) -> Option<Fonts> {
    let format = |weight, size: f32| gfx::text_format(dw, font, weight, size * scale, false);
    let small = format(DWRITE_FONT_WEIGHT_NORMAL, 12.5)?;
    // SAFETY: plain COM call on a live format.
    let _ = unsafe { small.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP) };
    Some(Fonts {
        title: format(DWRITE_FONT_WEIGHT_SEMI_BOLD, 20.0)?,
        text: format(DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
        small,
    })
}

/// Show the guide from `choice`, centred on work area `work` (monitor at `dpi`). `two`: there are
/// several monitors.
pub fn open(choice: Choice, two: bool, work: Rect, dpi: u32, bar: &BarConfig) {
    close();
    win32::register_class(CLASS, Some(wndproc));
    let Some(h) = win32::create_tool_popup(CLASS, w!("Wixen-Shell")) else {
        return;
    };
    pane::style_window(h, true);
    let t = tr();
    // With one monitor: yes or no (yes is what the configuration says, if it does), and nothing
    // to choose by monitor.
    let visibles = match (two, choice.visible) {
        (true, _) => vec![
            DockVisible::Off,
            DockVisible::Primary,
            DockVisible::Active,
            DockVisible::All,
        ],
        (false, DockVisible::Off) => vec![DockVisible::Off, DockVisible::All],
        (false, on) => vec![DockVisible::Off, on],
    };
    let mut labels: Vec<Vec<&'static str>> = t.guide_options.iter().map(|o| o.to_vec()).collect();
    if !two {
        labels[VISIBLE] = vec![t.guide_options[VISIBLE][0], t.guide_yes];
        labels.truncate(PER_MONITOR);
    }
    let rows_top = PICTURE_TOP + (WIDTH - 2.0 * PAD) * PICTURE.1 / PICTURE.0 + CAPTION;
    let height = rows_top + labels.len() as f32 * ROW + FOOTER;
    // (Smaller on a screen too low for it.)
    let s = (dpi as f32 / 96.0).min(work.h as f32 * 0.96 / height);
    let mut surface = None;
    let built = Surface::ensure(&mut surface, s, &bar.font, make_fonts).map(|g| {
        let rows = labels.iter().enumerate().map(|(i, options)| {
            let top = rows_top + i as f32 * ROW;
            // Laid out from the right.
            let mut right = (WIDTH - PAD) * s;
            let mut at: Vec<_> = options
                .iter()
                .rev()
                .map(|&label| {
                    let w = gfx::layout(&g.dw, label, &g.text, WIDTH * s).map_or(60.0 * s, |l| gfx::metrics(&l).width);
                    let r = gfx::rect(right - w - 24.0 * s, (top + 8.0) * s, right, (top + ROW - 8.0) * s);
                    right = r.left;
                    (r, label)
                })
                .collect();
            at.reverse();
            Row {
                top: top * s,
                options: at,
            }
        });
        rows.collect::<Vec<_>>()
    });
    let Some(rows) = built else {
        // SAFETY: our own window, just made.
        let _ = unsafe { DestroyWindow(h) };
        return;
    };
    let button = |right: f32| {
        let top = height - (FOOTER + BUTTON.1) / 2.0;
        gfx::rect((right - BUTTON.0) * s, top * s, right * s, (top + BUTTON.1) * s)
    };
    let right = WIDTH - PAD;
    let shapes = picture(&choice, two, false, bar);
    let (w, ht) = ((WIDTH * s).round() as i32, (height * s).round() as i32);
    ST.with(|st| {
        *st.borrow_mut() = Some(State {
            hwnd: h,
            bar: bar.clone(),
            gfx: surface,
            size: (w, ht),
            choice,
            two,
            away: false,
            visibles,
            rows,
            buttons: [button(right - BUTTON.0 - 8.0), button(right)],
            hover: None,
            row: None,
            from: shapes.clone(),
            to: shapes,
            changed: Instant::now(),
        })
    });
    with(State::follow);
    win32::show_topmost(h, work.x + (work.w - w) / 2, work.y + (work.h - ht) / 2, w, ht);
    crate::sys::win::focus_window(crate::sys::win::Win::from_hwnd(h));
}

/// Close the window (also before exit: its Direct2D objects go with it).
pub fn close() {
    let Some(st) = ST.with(|s| s.borrow_mut().take()) else {
        return;
    };
    // SAFETY: our own window, on this thread.
    let _ = unsafe { DestroyWindow(st.hwnd) };
}

impl State {
    /// How far the picture is on its way to the last change.
    fn progress(&self) -> f32 {
        if self.bar.animate {
            self.changed.elapsed().as_secs_f32() * 1000.0 / ANIM_MS
        } else {
            1.0
        }
    }

    fn hit(&self, (x, y): (f32, f32)) -> Option<Hit> {
        let inside = |b: &D2D_RECT_F| x >= b.left && x < b.right && y >= b.top && y < b.bottom;
        for (r, row) in self.rows.iter().enumerate() {
            if let Some(o) = row.options.iter().position(|(b, _)| inside(b)) {
                return self.choice.moot(r).is_none().then_some(Hit::Option(r, o));
            }
        }
        match self.buttons.iter().position(inside)? {
            0 => Some(Hit::Apply),
            _ => Some(Hit::Later),
        }
    }

    fn choose(&mut self, row: usize, option: usize) {
        self.choice.set(row, option, &self.visibles);
        self.away = false;
        self.show();
        self.follow();
    }

    /// The focus goes from one monitor of the picture to the other while the dock follows it.
    fn follow(&mut self) {
        let on = self.two && self.bar.animate && self.choice.visible == DockVisible::Active;
        // SAFETY: a timer of our own window.
        unsafe {
            if on {
                let _ = SetTimer(Some(self.hwnd), TIMER_FOLLOW, FOLLOW_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_FOLLOW);
            }
        }
    }

    /// The picture goes to what it is now to show.
    fn show(&mut self) {
        self.from = between(&self.from, &self.to, self.progress());
        self.to = picture(&self.choice, self.two, self.away, &self.bar);
        self.changed = Instant::now();
        // SAFETY: a timer and a repaint of our own window.
        unsafe {
            let _ = SetTimer(Some(self.hwnd), TIMER_ANIM, 10, None);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
}

fn act(hit: Hit) {
    match hit {
        Hit::Option(row, option) => {
            with(|st| st.choose(row, option));
        }
        Hit::Apply => {
            CHOSEN.with(|c| c.set(with(|st| st.choice)));
            close();
        }
        Hit::Later => close(),
    }
}

/// Up / Down: another row; Left / Right: another option of it.
fn step(rows: isize, options: isize) {
    with(|st| {
        let Some(row) = st.row else {
            st.row = Some(0);
            return;
        };
        let to = (row as isize + rows).clamp(0, st.rows.len() as isize - 1) as usize;
        st.row = Some(to);
        if options != 0 && st.choice.moot(to).is_none() {
            let now = st.choice.get(to, &st.visibles) as isize;
            let last = st.rows[to].options.len() as isize - 1;
            let next = (now + options).clamp(0, last);
            if next != now {
                st.choose(to, next as usize);
            }
        }
    });
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let xy = || ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            paint();
            let _ = EndPaint(h, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_TIMER if wp.0 == TIMER_ANIM => {
            if with(|st| st.progress() >= 1.0) != Some(false) {
                let _ = KillTimer(Some(h), TIMER_ANIM);
            }
            let _ = InvalidateRect(Some(h), None, false);
        }
        WM_TIMER if wp.0 == TIMER_FOLLOW => {
            with(|st| {
                st.away = !st.away;
                st.show();
            });
        }
        WM_MOUSEMOVE => {
            let changed = with(|st| {
                let over = st.hit(xy());
                std::mem::replace(&mut st.hover, over) != over
            });
            if changed == Some(true) {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
        WM_LBUTTONUP => {
            if let Some(hit) = with(|st| st.hit(xy())).flatten() {
                act(hit);
            }
        }
        WM_KEYDOWN => {
            const VK_TAB: usize = 0x09;
            const VK_RETURN: usize = 0x0D;
            const VK_ESCAPE: usize = 0x1B;
            const VK_LEFT: usize = 0x25;
            const VK_UP: usize = 0x26;
            const VK_RIGHT: usize = 0x27;
            const VK_DOWN: usize = 0x28;
            match wp.0 {
                VK_RETURN => act(Hit::Apply),
                VK_ESCAPE => act(Hit::Later),
                VK_UP => step(-1, 0),
                VK_DOWN | VK_TAB => step(1, 0),
                VK_LEFT => step(0, -1),
                VK_RIGHT => step(0, 1),
                _ => {}
            }
            // (Closed by Enter or Escape: nothing to repaint.)
            if with(|_| ()).is_some() {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}

fn paint() {
    with(|st| {
        let look = Look::new(&st.bar, st.bar.panels, false);
        let Some((rt, _)) = st.gfx.as_mut().and_then(|g| g.target(st.hwnd, st.size, look)) else {
            return;
        };
        let Some(mut g) = st.gfx.take() else { return };
        // SAFETY: drawing calls on our own render target, on this thread.
        if !g.show(unsafe { draw(st, &rt, &g) }) {
            // Device lost (sleep, driver update): recreated and drawn again right away.
            // SAFETY: our own window.
            let _ = unsafe { InvalidateRect(Some(st.hwnd), None, false) };
        }
        st.gfx = Some(g);
    });
}

/// `text` centred in `r`.
fn centered(p: &Canvas, text: &str, format: &IDWriteTextFormat, r: &D2D_RECT_F, rgb: u32, alpha: f32) {
    if let Some((label, m)) = p.layout(text, format, r.right - r.left) {
        let at = (
            (r.left + (r.right - r.left - m.width) / 2.0).round(),
            (r.top + (r.bottom - r.top - m.height) / 2.0).round(),
        );
        p.draw_text(&label, at, rgb, alpha);
    }
}

unsafe fn draw(st: &State, rt: &ID2D1RenderTarget, g: &Surface<Fonts>) -> bool {
    let s = g.scale;
    let c = &st.bar;
    let t = tr();
    let p = Canvas::new(rt.clone(), &g.dw);
    let (w, h) = (st.size.0 as f32, st.size.1 as f32);
    let pad = PAD * s;
    let inner = w - 2.0 * pad;
    rt.BeginDraw();
    rt.Clear(Some(&gfx::color(0, 0.0)));
    p.fill(gfx::rect(0.0, 0.0, w, h), 0.0, c.background, c.panels.opacity);
    if let Some((title, _)) = p.layout(t.guide_title, &g.title, inner) {
        p.draw_text(&title, (pad, pad), c.text, 1.0);
    }

    // The picture.
    let k = inner / PICTURE.0;
    let top = PICTURE_TOP * s;
    let dash: Option<ID2D1StrokeStyle> = rt.GetFactory().ok().and_then(|f| {
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            dashStyle: D2D1_DASH_STYLE_DASH,
            ..Default::default()
        };
        f.CreateStrokeStyle(&props, None).ok()
    });
    for shape in between(&st.from, &st.to, st.progress()) {
        let [l, t, r, b] = shape.r.map(|v| v * k);
        let rect = gfx::rect(pad + l, top + t, pad + r, top + b);
        p.fill(rect, shape.radius * k, shape.rgb, shape.alpha);
        if !shape.dashed {
            p.stroke(rect, shape.radius * k, 1.2 * s, shape.line, shape.line_alpha);
        } else if let Some(brush) = p.brush(shape.line, shape.line_alpha) {
            let rounded = D2D1_ROUNDED_RECT {
                rect,
                radiusX: shape.radius * k,
                radiusY: shape.radius * k,
            };
            rt.DrawRoundedRectangle(&rounded, &brush, 1.2 * s, dash.as_ref());
        }
    }
    let caption = (t.guide_caption)(st.choice.side, st.choice.visible, st.two);
    if let Some((text, _)) = p.layout(&caption, &g.small, inner) {
        let y = top + PICTURE.1 * k + 6.0 * s;
        p.draw_text(&text, (pad, y.round()), c.text, 0.7);
    }

    // The options.
    for (i, row) in st.rows.iter().enumerate() {
        let moot = st.choice.moot(i);
        let ink = if moot.is_some() { 0.45 } else { 1.0 };
        p.fill(
            gfx::rect(pad, row.top.round(), w - pad, row.top.round() + 1.0),
            0.0,
            c.text,
            0.12,
        );
        let mid = row.top + ROW * s / 2.0;
        let label_y = if moot.is_some() { mid - 8.0 * s } else { mid };
        p.text_centered(t.guide_rows[i], &g.text, (pad, label_y), inner, c.text, 1.0);
        if let Some(why) = moot {
            p.text_centered(why, &g.small, (pad, mid + 9.0 * s), inner, c.text, 0.7);
        }
        let (Some((first, _)), Some((last, _))) = (row.options.first(), row.options.last()) else {
            continue;
        };
        let all = gfx::rect(first.left, first.top, last.right, last.bottom);
        p.fill(all, 6.0 * s, c.text, 0.08);
        let chosen = st.choice.get(i, &st.visibles);
        for (o, (r, label)) in row.options.iter().enumerate() {
            let hovered = st.hover == Some(Hit::Option(i, o));
            if o == chosen {
                p.fill(*r, 6.0 * s, c.accent, if moot.is_some() { 0.4 } else { 0.9 });
                centered(&p, label, &g.text, r, c.background, 1.0);
            } else {
                p.fill(*r, 6.0 * s, c.text, if hovered { 0.1 } else { 0.0 });
                centered(&p, label, &g.text, r, c.text, ink);
            }
        }
        if st.row == Some(i) {
            let o = 2.0 * s;
            let ring = gfx::rect(all.left - o, all.top - o, all.right + o, all.bottom + o);
            p.stroke(ring, 8.0 * s, 1.5 * s, c.text, 0.8);
        }
    }

    // Apply in the accent colour, Later discreet.
    let [apply, later] = &st.buttons;
    let hovered = |hit| st.hover == Some(hit);
    p.fill(*apply, 6.0 * s, c.accent, if hovered(Hit::Apply) { 1.0 } else { 0.85 });
    centered(&p, t.apply, &g.text, apply, c.background, 1.0);
    p.fill(*later, 6.0 * s, c.text, if hovered(Hit::Later) { 0.16 } else { 0.08 });
    centered(&p, t.later, &g.text, later, c.text, 1.0);
    rt.EndDraw(None, None).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every() -> Vec<Choice> {
        let mut all = Vec::new();
        for i in 0..96 {
            all.push(Choice {
                detached: i % 2 == 0,
                extend: i / 2 % 2 == 0,
                per_monitor: i / 4 % 2 == 0,
                side: SIDES[i / 8 % 3],
                visible: [
                    DockVisible::Off,
                    DockVisible::Primary,
                    DockVisible::Active,
                    DockVisible::All,
                ][i / 24],
            });
        }
        all
    }

    #[test]
    fn the_picture_moves_shape_by_shape() {
        let bar = BarConfig::default();
        for (two, away) in [(false, false), (true, false), (true, true)] {
            let count = picture(&every()[0], two, false, &bar).len();
            for c in every() {
                let shapes = picture(&c, two, away, &bar);
                assert_eq!(shapes.len(), count, "{c:?}");
                for s in &shapes {
                    assert!(s.r[0] <= s.r[2] && s.r[1] <= s.r[3], "{c:?} {s:?}");
                    assert!(
                        s.r[0] >= 0.0 && s.r[1] >= 0.0 && s.r[2] <= PICTURE.0 && s.r[3] <= PICTURE.1,
                        "{c:?} {s:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn changes_written_are_read_back() {
        let read = |text: &str| {
            let none = |_: &std::path::Path| Err(std::io::Error::other("no files"));
            wixen_core::config::parse(text, std::path::Path::new("t.conf"), &none).config
        };
        for old in every() {
            let mut text = String::from("general {\n}\ndock {\n}\n");
            // (Every option, from the opposite of `old`.)
            let opposite = Choice {
                detached: !old.detached,
                extend: !old.extend,
                per_monitor: !old.per_monitor,
                side: SIDES[(SIDES.iter().position(|s| *s == old.side).unwrap() + 1) % 3],
                visible: match old.visible {
                    DockVisible::Off => DockVisible::All,
                    _ => DockVisible::Off,
                },
            };
            for (k, v) in old.changes(&opposite) {
                text = wixen_core::config::set_option(&text, k, v);
            }
            let start = Choice::of(&read(&text));
            for new in every() {
                let mut text = text.clone();
                for (k, v) in new.changes(&start) {
                    text = wixen_core::config::set_option(&text, k, v);
                }
                let got = Choice::of(&read(&text));
                let extend = new.extend || !new.detached;
                assert_eq!(got, Choice { extend, ..new }, "from {start:?}");
            }
        }
        assert_eq!(every()[0].changes(&every()[0]), []);
    }
}
