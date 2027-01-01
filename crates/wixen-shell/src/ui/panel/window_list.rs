//! The windows panel, which a left click on the bar's title opens: the windows of every workspace of the
//! monitor, minimized ones included, to go to one, minimize it or close it; a right click on one shows what
//! else can be done with it. The app tells what is open ([`set`]) when the panel opens, then each time
//! something changes while it is.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;
use wixen_core::config::MenuIcon;
use wixen_core::wm::WsId;

use super::dashboard::Pen;
use super::{draw_icon, icon, Hit, Hits, Row, MENU_ICON, TEXT_X};
use crate::i18n::tr;
use crate::ui::gfx::{self, glyph, Canvas};
use crate::ui::menu::{Entry, Item, Then, WindowCmd};
use crate::ui::peek;

/// Width of the list, at 100 %: the same whatever the titles, which change.
pub const WIDTH: f32 = 480.0;
/// The names of the applications take at most that much of it: the titles follow, aligned.
const NAME_MAX: f32 = 150.0;
const NAME_GAP: f32 = 12.0;
/// The buttons of the line under the mouse.
const BUTTON: f32 = 24.0;
/// After the lines moved, a click on a button is a double click meant for the line there before.
const STEADY: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub id: u64,
    /// The name of its application, and what the shell shows the icon of.
    pub app: String,
    pub icon: String,
    pub title: String,
    pub focused: bool,
    pub minimized: bool,
    pub pinned: bool,
    /// None: its workspace decides (`floating` mode).
    pub floating: Option<bool>,
    /// It asks for attention.
    pub urgent: bool,
    /// False for a window minimized before Wixen-Shell started: until it is restored, it can only be
    /// gone to or closed.
    pub managed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Space {
    pub id: WsId,
    pub shown: bool,
    pub windows: Vec<Window>,
}

/// The workspaces of a monitor, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowList {
    pub monitor: usize,
    pub spaces: Vec<Space>,
}

impl WindowList {
    fn windows(&self) -> impl Iterator<Item = &Window> {
        self.spaces.iter().flat_map(|s| &s.windows)
    }
}

thread_local! {
    static LIST: RefCell<WindowList> = RefCell::default();
    /// When lines last came, went or moved.
    static MOVED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// What is open now. Returns whether that changed.
pub fn set(model: WindowList) -> bool {
    LIST.with_borrow_mut(|now| {
        if *now == model {
            return false;
        }
        let ids = |m: &WindowList| m.windows().map(|w| w.id).collect::<Vec<_>>();
        if ids(now) != ids(&model) {
            MOVED.set(Some(Instant::now()));
        }
        *now = model;
        true
    })
}

/// The lines have been where they are long enough for a click on a button to be for the line it is on.
pub fn steady() -> bool {
    MOVED.get().is_none_or(|t| t.elapsed() >= STEADY)
}

/// The monitor whose windows are listed.
pub fn monitor() -> usize {
    LIST.with_borrow(|m| m.monitor)
}

pub fn has(id: u64) -> bool {
    LIST.with_borrow(|m| m.windows().any(|w| w.id == id))
}

/// A line of the list.
pub enum Line {
    /// A workspace, by its number (from 1).
    Space { number: usize, shown: bool, empty: bool },
    /// `shown`: on the workspace shown.
    Window { window: Window, shown: bool },
}

pub fn rows() -> Vec<Row> {
    LIST.with_borrow(|m| {
        let lines = m.spaces.iter().enumerate().flat_map(|(i, s)| {
            let space = Line::Space {
                number: i + 1,
                shown: s.shown,
                empty: s.windows.is_empty(),
            };
            let line = |w: &Window| Line::Window {
                window: w.clone(),
                shown: s.shown,
            };
            std::iter::once(space).chain(s.windows.iter().map(line))
        });
        lines.map(Row::Windows).collect()
    })
}

/// The title of the menu of window `id`.
pub fn menu_title(id: u64) -> String {
    const MOST: usize = 40;
    LIST.with_borrow(|m| {
        let Some(w) = m.windows().find(|w| w.id == id) else {
            return String::new();
        };
        let title = match short_title(&w.title, &w.app) {
            "" => &w.app,
            title => title,
        };
        let cut = if title.chars().count() > MOST { "…" } else { "" };
        title.chars().take(MOST).chain(cut.chars()).collect()
    })
}

/// What can be done with window `id`, apart from what its line does.
pub fn window_actions(id: u64) -> Vec<Entry> {
    let t = tr();
    let line = |label: String, icon: char, cmd: WindowCmd| {
        Entry::Item(Item {
            label,
            keys: String::new(),
            icon: Some(MenuIcon::Glyph(icon)),
            then: Then::Window(id, cmd),
        })
    };
    LIST.with_borrow(|m| {
        let Some((space, w)) = m
            .spaces
            .iter()
            .find_map(|s| Some((s, s.windows.iter().find(|w| w.id == id)?)))
        else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        if w.managed {
            // (A pinned one is on every workspace already.)
            if !w.pinned {
                let others = m.spaces.iter().enumerate().filter(|(_, s)| s.id != space.id);
                lines.extend(
                    others.map(|(i, s)| line((t.send_to_workspace)(i + 1), glyph::OPEN, WindowCmd::Send(Some(s.id)))),
                );
                // (Alone on a workspace not shown, it is as good as on a new one.)
                if space.shown || space.windows.len() > 1 {
                    lines.push(line(t.send_to_new_workspace.into(), glyph::ADD, WindowCmd::Send(None)));
                }
                lines.push(Entry::Separator);
            }
            if let Some(floating) = w.floating {
                let (float, icon) = match floating {
                    true => (t.tile_window, glyph::TILES),
                    false => (t.float_window, glyph::WINDOW),
                };
                lines.push(line(float.into(), icon, WindowCmd::ToggleFloating));
            }
            let (pin, icon) = match w.pinned {
                true => (t.unpin_window, glyph::UNPIN),
                false => (t.pin_window, glyph::PIN),
            };
            lines.push(line(pin.into(), icon, WindowCmd::TogglePin));
            lines.push(Entry::Separator);
        }
        lines.push(line(t.close.into(), glyph::CLOSE, WindowCmd::Close));
        lines
    })
}

/// `title` without the name of its application at the end, which the list shows before it: "a.txt" for
/// "a.txt - Notepad", or "a.txt — Mozilla Firefox" of Firefox.
fn short_title<'a>(title: &'a str, app: &str) -> &'a str {
    let (title, app) = (title.trim(), app.to_lowercase());
    if app.is_empty() {
        return title;
    }
    let named = |end: &str| {
        let end = end.trim().to_lowercase();
        end.strip_suffix(&app)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with(' '))
    };
    if title.to_lowercase() == app {
        return "";
    }
    let cut = [" - ", " – ", " — "]
        .iter()
        .filter_map(|dash| Some((title.rfind(dash)?, dash.len())))
        .max();
    match cut {
        Some((at, dash)) if named(&title[at + dash..]) => title[..at].trim_end(),
        _ => title,
    }
}

/// After a change, the line to highlight in place of line `was`, which was window `id`'s: the one of
/// that window, else, once it is gone, the next one, which took its place, or the last.
pub fn same_line(rows: &[Row], id: Option<u64>, was: usize) -> Option<usize> {
    let of = |id: u64| rows.iter().position(|r| r.window() == Some(id));
    id.and_then(of)
        .or_else(|| (was..rows.len()).find(|i| rows[*i].chosen()))
        .or_else(|| (0..was.min(rows.len())).rev().find(|i| rows[*i].chosen()))
}

/// The width the names of the applications take (pixels).
pub fn names(p: &Canvas, format: &IDWriteTextFormat, s: f32, rows: &[Row]) -> f32 {
    let width = |row: &Row| match row {
        Row::Windows(Line::Window { window, .. }) => p
            .layout(&window.app, format, NAME_MAX * s)
            .map_or(0.0, |(_, m)| m.widthIncludingTrailingWhitespace),
        _ => 0.0,
    };
    rows.iter().map(width).fold(0.0, f32::max).min(NAME_MAX * s).ceil()
}

impl Line {
    pub fn height(&self) -> f32 {
        match self {
            Line::Space { .. } => 30.0,
            Line::Window { .. } => 32.0,
        }
    }

    /// Draw line `i` of the panel in `r`; `names`: see [`names`].
    ///
    /// # Safety
    /// Between the `BeginDraw` and the `EndDraw` of the painter's target.
    pub unsafe fn draw(&self, pen: Pen, i: usize, r: D2D_RECT_F, names: f32) -> Hits {
        let Pen { p, g, c, s, hover } = pen;
        let on = matches!(hover, Some(Hit::Item(k) | Hit::Button(k, _)) if *k == i);
        let (x, right, cy) = (r.left + 10.0 * s, r.right - 10.0 * s, (r.top + r.bottom) / 2.0);
        let (w, shown) = match self {
            Line::Space { number, shown, empty } => {
                if on && !shown {
                    p.fill(r, 6.0 * s, c.text, 0.07);
                }
                let label = (tr().workspace_n)(*number);
                let color = if *shown { c.text } else { c.dim };
                let width = p.text_centered(&label, &g.small, (x, cy), right - x, color, 1.0);
                if *shown {
                    let after = format!(" · {}", tr().workspace_shown);
                    p.text_centered(&after, &g.small, (x + width, cy), right - x - width, c.dim, 1.0);
                }
                if *empty {
                    p.text_right(tr().empty, &g.small, right, cy, c.dim, 1.0);
                }
                // (A click on the one shown would do nothing.)
                return if *shown { Vec::new() } else { vec![(r, Hit::Item(i))] };
            }
            Line::Window { window, shown } => (window, *shown),
        };
        if on {
            p.fill(r, 6.0 * s, c.text, 0.07);
        }
        if w.focused {
            let bar = gfx::rect(r.left + 1.0 * s, cy - 8.0 * s, r.left + 4.0 * s, cy + 8.0 * s);
            p.fill(bar, 1.5 * s, c.accent, 1.0);
        }
        let mut hits = Vec::new();
        // On the right: its buttons under the mouse, else how it is.
        let mut end = right;
        if on {
            let mut button = |cmd: WindowCmd| {
                let side = BUTTON * s;
                let at = gfx::rect(end - side, cy - side / 2.0, end, cy + side / 2.0);
                let over = matches!(hover, Some(Hit::Button(_, h)) if *h == cmd);
                if cmd == WindowCmd::Close {
                    peek::close_button(p, at, over, &g.button, s, c);
                } else {
                    if over {
                        p.fill(at, 4.0 * s, c.text, 0.12);
                    }
                    let icon = if w.minimized { glyph::RESTORE } else { glyph::MINIMIZE };
                    let middle = (at.left + side / 2.0, cy);
                    p.text_mid(&icon.to_string(), &g.button, middle, side, c.text, 1.0);
                }
                end -= side + 2.0 * s;
                hits.push((at, Hit::Button(i, cmd)));
            };
            button(WindowCmd::Close);
            if let Some(cmd) = w.minimizes(shown) {
                button(cmd);
            }
        } else {
            if w.minimized {
                end -= p.text_right(tr().minimized, &g.small, end, cy, c.dim, 1.0) + 8.0 * s;
            }
            if w.pinned {
                let side = 18.0 * s;
                p.glyph(glyph::PIN, None, end - side, cy, side, c.dim);
                end -= side + 4.0 * s;
            }
        }
        // (Its title less: dim already, it could not be read.)
        let (dimmed, title_alpha) = match w.minimized {
            true => (p.faded(0.6), 0.8),
            false => (p.faded(1.0), 1.0),
        };
        if let Some(icon) = icon(&dimmed, &w.icon, MENU_ICON * s).flatten() {
            draw_icon(&dimmed, &icon, (x + 12.0 * s, cy));
        }
        let text_x = r.left + (TEXT_X - super::PAD) * s;
        let color = if w.urgent { c.warning } else { c.text };
        let room = end - 8.0 * s;
        dimmed.text_centered(&w.app, &g.text, (text_x, cy), names.min(room - text_x), color, 1.0);
        let title_x = text_x + names + NAME_GAP * s;
        let title = short_title(&w.title, &w.app);
        if room > title_x {
            p.text_centered(title, &g.text, (title_x, cy), room - title_x, c.dim, title_alpha);
        }
        // (After its buttons: the first one under the mouse is taken.)
        hits.push((r, Hit::Item(i)));
        hits
    }
}

impl Window {
    /// What its button next to the close one does. None to restore it on a workspace not `shown`, where
    /// it would not be seen: a click on its line goes there.
    fn minimizes(&self, shown: bool) -> Option<WindowCmd> {
        match (self.managed, self.minimized) {
            (false, _) => None,
            (true, false) => Some(WindowCmd::Minimize),
            (true, true) => shown.then_some(WindowCmd::Restore),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn window(id: u64, app: &str, title: &str) -> Window {
        Window {
            id,
            app: app.into(),
            title: title.into(),
            floating: Some(false),
            managed: true,
            ..Default::default()
        }
    }

    /// Two windows on the workspace shown, two on the next.
    pub fn model() -> WindowList {
        WindowList {
            monitor: 0,
            spaces: vec![
                Space {
                    id: 4,
                    shown: true,
                    windows: vec![
                        Window {
                            focused: true,
                            ..window(1, "Visual Studio Code", "bar.rs - wixen-shell - Visual Studio Code")
                        },
                        Window {
                            minimized: true,
                            ..window(2, "Notes", "Courses")
                        },
                    ],
                },
                Space {
                    id: 9,
                    shown: false,
                    windows: vec![
                        window(3, "Firefox", "Direct2D — Mozilla Firefox"),
                        Window {
                            floating: Some(true),
                            pinned: true,
                            ..window(5, "Terminal", "cargo build")
                        },
                    ],
                },
            ],
        }
    }

    fn cmds(id: u64) -> Vec<WindowCmd> {
        let cmd = |e: Entry| match e {
            Entry::Item(Item {
                then: Then::Window(w, cmd),
                ..
            }) => {
                assert_eq!(w, id);
                Some(cmd)
            }
            _ => None,
        };
        window_actions(id).into_iter().filter_map(cmd).collect()
    }

    #[test]
    fn a_title_does_not_repeat_its_application() {
        for (title, app, short) in [
            ("a.txt - Notepad", "Notepad", "a.txt"),
            (
                "bar.rs - wixen-shell - Visual Studio Code",
                "Visual Studio Code",
                "bar.rs - wixen-shell",
            ),
            ("Direct2D — Mozilla Firefox", "Firefox", "Direct2D"),
            ("Terminal", "terminal", ""),
            // Not its name, or not at the end.
            ("Courses - Notes de mars", "Notes", "Courses - Notes de mars"),
            ("Notes - Courses", "Notes", "Notes - Courses"),
            ("Courses - MyNotes", "Notes", "Courses - MyNotes"),
            ("Été – Éditeur", "éditeur", "Été"),
            ("a - b", "", "a - b"),
            ("", "Notes", ""),
        ] {
            assert_eq!(short_title(title, app), short, "{title}");
        }
    }

    #[test]
    fn the_list_goes_from_workspace_to_workspace() {
        set(model());
        let rows = rows();
        let ids: Vec<Option<u64>> = rows.iter().map(Row::window).collect();
        assert_eq!(ids, [None, Some(1), Some(2), None, Some(3), Some(5)]);
        // The arrows go through the windows only.
        let chosen: Vec<bool> = rows.iter().map(Row::chosen).collect();
        assert_eq!(chosen, [false, true, true, false, true, true]);
        assert!(has(5) && !has(4));
    }

    #[test]
    fn the_highlight_follows_its_window() {
        set(model());
        let all = rows();
        assert_eq!(same_line(&all, Some(3), 4), Some(4));
        // One above it is gone: still on its window.
        let mut fewer = model();
        fewer.spaces[0].windows.remove(0);
        set(fewer.clone());
        assert_eq!(same_line(&rows(), Some(3), 4), Some(3));
        // Its own is gone: on the one that took its place, over the title of a workspace if need be.
        assert_eq!(same_line(&rows(), Some(1), 1), Some(1));
        fewer.spaces[0].windows.clear();
        set(fewer.clone());
        assert_eq!(same_line(&rows(), Some(2), 1), Some(2));
        // None after it: on the last one; and none at all.
        fewer.spaces[1].windows.truncate(1);
        set(fewer.clone());
        assert_eq!(same_line(&rows(), Some(5), 3), Some(2));
        fewer.spaces.truncate(1);
        set(fewer);
        assert_eq!(same_line(&rows(), Some(3), 2), None);
    }

    #[test]
    fn what_can_be_done_depends_on_the_window() {
        use WindowCmd::*;
        set(model());
        assert_eq!(cmds(1), [Send(Some(9)), Send(None), ToggleFloating, TogglePin, Close]);
        // A pinned one is on every workspace.
        assert_eq!(cmds(5), [ToggleFloating, TogglePin, Close]);
        // Alone on a workspace not shown: a new one would be the same.
        let mut alone = model();
        alone.spaces[1].windows.truncate(1);
        set(alone.clone());
        assert_eq!(cmds(3), [Send(Some(4)), ToggleFloating, TogglePin, Close]);
        // In a workspace in `floating` mode.
        alone.spaces[1].windows[0].floating = None;
        set(alone.clone());
        assert_eq!(cmds(3), [Send(Some(4)), TogglePin, Close]);
        // Minimized before the start: not managed until it is restored.
        alone.spaces[0].windows[1].managed = false;
        set(alone);
        assert_eq!(cmds(2), [Close]);
        assert!(cmds(42).is_empty());
        let [open, minimized] = [0, 1].map(|i| model().spaces[0].windows[i].clone());
        assert_eq!([true, false].map(|s| open.minimizes(s)), [Some(Minimize); 2]);
        assert_eq!([true, false].map(|s| minimized.minimizes(s)), [Some(Restore), None]);
    }

    #[test]
    fn a_second_click_is_not_for_the_next_window() {
        set(WindowList::default());
        set(model());
        assert!(!steady());
        std::thread::sleep(STEADY);
        assert!(steady());
        // A title that changes moves no line.
        let mut other = model();
        other.spaces[0].windows[0].title = "menu.rs".into();
        assert!(set(other.clone()) && steady() && !set(other.clone()));
        other.spaces[0].windows.remove(0);
        assert!(set(other) && !steady());
    }
}
