//! The dashboard, the panel a left click on the bar opens (its `dashboard` module): the calendar, how
//! busy the computer is, with what, and what goes through its network and its disks, a tab each. What it shows is made here, and drawn here; the panel it is
//! in opens, moves and closes as the others do.
//!
//! Only the tab shown reads what it shows; the bar reads the processor and the memory anyway.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Instant;

use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{
    GetDateFormatEx, GetLocaleInfoEx, DATE_LONGDATE, ENUM_DATE_FORMATS_FLAGS, LOCALE_IFIRSTDAYOFWEEK,
    LOCALE_IFIRSTWEEKOFYEAR, LOCALE_SSHORTESTDAYNAME1,
};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;
use windows_numerics::Vector2;
use wixen_core::calendar::{month_after, Day, Weeks};
use wixen_core::config::BarConfig;

use super::{Gfx, Hit, Hits, Painter, Row};
use crate::i18n::tr;
use crate::sys::apps::{self, App, By};
use crate::sys::load::{self, Windows};
use crate::sys::stats::{Disk, History};
use crate::sys::traffic;
use crate::sys::win32::wide;
use crate::ui::bar::Tween;
use crate::ui::gfx::{self, glyph};
use crate::ui::joint;

/// The times of the graphs count from there.
static BEGUN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Width of its rows, at 100 %.
pub const WIDTH: f32 = 560.0;
/// Between two columns.
const GAP: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Calendar,
    Performance,
    Applications,
    Traffic,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Calendar, Tab::Performance, Tab::Applications, Tab::Traffic];

    fn glyph(self) -> char {
        match self {
            Tab::Calendar => glyph::CALENDAR,
            Tab::Performance => glyph::SPEED,
            Tab::Applications => glyph::APPS,
            Tab::Traffic => glyph::TRAFFIC,
        }
    }
}

thread_local! {
    /// The tab shown, the next time too.
    static TAB: Cell<Tab> = const { Cell::new(Tab::Calendar) };
    /// The month shown, from this one.
    static MONTH: Cell<i64> = const { Cell::new(0) };
    /// What the applications shown are the greediest of.
    static SORT: Cell<By> = const { Cell::new(By::Processor) };
    /// What the wheel turned, less than a notch (a touchpad's).
    static WHEEL: Cell<i32> = const { Cell::new(0) };
}

/// How long what is new on a tab takes to come, and what changes to go to its new place or value.
const EASE_MS: f32 = 450.0;

/// Something that eases, and whether the last image showed it.
struct Eased {
    value: Tween,
    seen: bool,
}

thread_local! {
    /// By what it is of what.
    static EASED: RefCell<HashMap<(&'static str, String), Eased>> = RefCell::default();
}

/// See [`Pen::ease`].
fn eased(what: &'static str, name: &str, from: f32, to: f32) -> f32 {
    EASED.with_borrow_mut(|eased| {
        let eased = eased.entry((what, name.to_string())).or_insert_with(|| Eased {
            value: Tween::fixed(from),
            seen: true,
        });
        eased.seen = true;
        eased.value.set(to, EASE_MS);
        eased.value.value(EASE_MS)
    })
}

/// The dashboard has been drawn: whether something is still on its way. What is no longer shown is
/// forgotten: back, it comes in again.
pub fn moves() -> bool {
    EASED.with_borrow_mut(|eased| {
        eased.retain(|_, e| std::mem::take(&mut e.seen));
        eased.values().any(|e| !e.value.done(EASE_MS))
    })
}

/// Months one can go to, before and after this one.
const MONTHS: i64 = 1200;

/// It opens: on the tab it was on, and on this month.
pub fn opened() {
    MONTH.set(0);
    WHEEL.set(0);
    EASED.with_borrow_mut(HashMap::clear);
}

/// It closes, or shows another tab: nothing is read for it any more.
pub fn left() {
    load::WATCH.stop();
    apps::WATCH.stop();
    traffic::WATCH.stop();
}

/// Show `tab`; false: it does already.
pub fn show(tab: Tab) -> bool {
    if TAB.replace(tab) == tab {
        return false;
    }
    left();
    MONTH.set(0);
    WHEEL.set(0);
    // What was on the other tab is forgotten, but for the line under its name, which comes to this one.
    EASED.with_borrow_mut(|eased| {
        eased.retain(|(what, _), _| *what == "line");
        let hidden = Eased {
            value: Tween::fixed(0.0),
            seen: true,
        };
        eased.insert(("tab", String::new()), hidden);
    });
    true
}

/// The tab `by` places after the one shown, round the ends.
pub fn next(by: i32) -> Tab {
    let n = Tab::ALL.len() as i32;
    Tab::ALL[(TAB.get() as i32 + by).rem_euclid(n) as usize]
}

/// Go `by` months further (0: back to this one). False: there is no month to turn on this tab.
pub fn turn(by: i64) -> bool {
    MONTH.set(if by == 0 {
        0
    } else {
        (MONTH.get() + by).clamp(-MONTHS, MONTHS)
    });
    TAB.get() == Tab::Calendar
}

/// The months a turn of the wheel goes through, a notch each: up for the one before.
pub fn wheel(delta: i32) -> i64 {
    let turned = WHEEL.get() + delta;
    WHEEL.set(turned % WHEEL_DELTA as i32);
    i64::from(-turned / WHEEL_DELTA as i32)
}

/// Show the greediest applications of something else.
pub fn sort(by: By) {
    SORT.set(by);
}

/// What a row of the dashboard shows.
pub enum Block {
    Tabs(Tab),
    Today {
        time: String,
        date: String,
        week: String,
        day: String,
    },
    Month(Month),
    Dials([Dial; 4]),
    Graphs([Graph; 2]),
    /// How busy each core is (0..1), under the processor's name.
    Cores(String, Vec<f32>),
    /// Two figures side by side, each after its name.
    Figures([(&'static str, String); 2]),
    /// Above the applications: what they are sorted by.
    Sorted(By),
    /// The applications in that order, each with what it uses next to the greediest (0..1). None: not
    /// known yet.
    Apps(By, Vec<(App, f32)>),
    Disk(Disk),
    /// A name, and what it is on the right.
    Note(&'static str, String),
}

/// What a row is drawn with: on what, with which texts and colours, what is under the mouse, and the
/// scale.
#[derive(Clone, Copy)]
pub struct Pen<'a> {
    pub p: &'a Painter<'a>,
    pub g: &'a Gfx,
    pub c: &'a BarConfig,
    pub hover: Option<&'a Hit>,
    pub s: f32,
}

impl<'a> Pen<'a> {
    /// `what` of `name`, on its way to `to`: from what it was, or from `from` the first time.
    fn ease(&self, what: &'static str, name: &str, from: f32, to: f32) -> f32 {
        match self.c.animate {
            true => eased(what, name, from, to),
            false => to,
        }
    }

    /// The opacity of `what` of `name`: it comes in once `known`.
    fn come(&self, what: &'static str, name: &str, known: bool) -> f32 {
        self.ease(what, name, 0.0, if known { 1.0 } else { 0.0 })
    }
}

/// A measure on a dial.
pub struct Dial {
    pub name: &'static str,
    /// 0..1; None: not known (yet).
    pub share: Option<f32>,
    pub detail: String,
}

/// A measure during the last minute.
pub struct Graph {
    pub name: &'static str,
    /// On the right of its name.
    pub value: String,
    pub history: History,
    /// The value at the top of the graph.
    pub top: f32,
}

/// The weeks a month is in: always six, for the panel to keep its size from a month to another.
pub struct Month {
    /// How many months after this one it is.
    by: i64,
    title: String,
    /// The names of the days, in the order of the weeks.
    names: [String; 7],
    weeks: Weeks,
    start: Day,
    month: u32,
    today: Day,
}

const TITLE_H: f32 = 40.0;
const NAMES_H: f32 = 24.0;
const WEEK_H: f32 = 30.0;
/// The column of the weeks' numbers.
const NUMBER_W: f32 = 34.0;
const GRAPH_H: f32 = 46.0;
const DIAL_R: f32 = 44.0;
const CORES_H: f32 = 28.0;
const APP_H: f32 = 42.0;
/// The columns of the applications' figures.
const FIGURE_W: f32 = 92.0;
/// Above that share of what there is, it is in the warning colour, as on the bar.
const HIGH: f32 = 0.85;

impl Block {
    pub fn height(&self) -> f32 {
        match self {
            Block::Tabs(_) => 58.0,
            Block::Today { .. } => 72.0,
            Block::Month(_) => TITLE_H + NAMES_H + 6.0 * WEEK_H + 4.0,
            Block::Dials(_) => 2.0 * DIAL_R + 60.0,
            Block::Graphs(_) => 28.0 + GRAPH_H + 6.0,
            Block::Cores(..) => 28.0 + CORES_H + 8.0,
            Block::Figures(_) => 26.0,
            Block::Sorted(_) => 36.0,
            Block::Apps(..) => apps::SHOWN as f32 * APP_H,
            Block::Disk(_) => 42.0,
            Block::Note(..) => 28.0,
        }
    }

    /// The tabs: the opacity of what is below them.
    pub fn leads(&self, pen: Pen) -> Option<f32> {
        matches!(self, Block::Tabs(_)).then(|| pen.ease("tab", "", 1.0, 1.0))
    }

    /// Draw it in the row from `top` to `top` + its height, between `x` and `right`; returns what
    /// can be clicked in it.
    pub fn draw(&self, pen: Pen, at: (f32, f32, f32)) -> Hits {
        let Pen { p, g, c, s, .. } = pen;
        let (x, top, right) = at;
        match self {
            Block::Tabs(shown) => return draw_tabs(pen, *shown, at),
            Block::Today { time, date, week, day } => {
                let (high, low) = (top + 26.0 * s, top + 54.0 * s);
                p.text_centered(time, &g.big, (x, high), right - x, c.text, 1.0);
                let taken = p.text_right(day, &g.small, right, low, c.dim, 1.0) + 10.0 * s;
                p.text_right(week, &g.small, right, high, c.dim, 1.0);
                p.text_centered(date, &g.text, (x, low), right - x - taken, c.text, 0.85);
            }
            Block::Month(month) => return month.draw(pen, at),
            Block::Dials(dials) => {
                let width = (right - x) / dials.len() as f32;
                for (i, dial) in dials.iter().enumerate() {
                    dial.draw(pen, (x + (i as f32 + 0.5) * width, top, width - 8.0 * s));
                }
            }
            Block::Graphs(graphs) => {
                for (graph, (x, right)) in graphs.iter().zip(halves(x, right, s)) {
                    graph.draw(pen, (x, top, right));
                }
            }
            Block::Cores(processor, cores) => {
                let cy = top + 14.0 * s;
                let taken = p.text_centered(tr().cores, &g.text, (x, cy), right - x, c.text, 1.0) + GAP * s;
                let room = right - x - taken;
                let come = pen.come("name", "processor", !processor.is_empty());
                if let Some((layout, metrics)) = p.layout(processor, &g.small, room) {
                    let left = right - metrics.widthIncludingTrailingWhitespace.min(room);
                    p.draw_text(&layout, (left, (cy - metrics.height / 2.0).round()), c.dim, come);
                }
                draw_cores(pen, (x, top + 28.0 * s, right), cores);
            }
            Block::Figures(figures) => {
                let cy = top + 13.0 * s;
                for ((name, value), (x, right)) in figures.iter().zip(halves(x, right, s)) {
                    let come = pen.come("value", name, !value.is_empty());
                    let taken = p.text_right(value, &g.text, right, cy, c.text, come) + 8.0 * s;
                    p.text_centered(name, &g.small, (x, cy), right - x - taken, c.dim, 1.0);
                }
            }
            Block::Sorted(by) => return draw_sorted(pen, *by, at),
            Block::Apps(by, apps) => {
                let app = |(i, (app, share)): (usize, &(App, f32))| {
                    // (It goes to its new place, faint while it is on another's; a new one comes in at
                    // its own.)
                    let place = pen.ease("place", &app.path, i as f32, i as f32);
                    let p = &p.faded(1.0 - 0.8 * (place - i as f32).abs().min(1.0));
                    draw_app(Pen { p, ..pen }, app, *by, *share, (x, top + place * APP_H * s, right))
                };
                return apps.iter().enumerate().filter_map(app).collect();
            }
            Block::Disk(disk) => {
                let cy = top + 14.0 * s;
                let taken = 8.0 * s
                    + p.text_right(
                        &(tr().disk_free)(disk.space.0, disk.space.1),
                        &g.small,
                        right,
                        cy,
                        c.dim,
                        1.0,
                    );
                p.text_centered(&disk.name, &g.text, (x, cy), right - x - taken, c.text, 1.0);
                let used = pen.ease("used", &disk.name, 0.0, disk.used as f32);
                let color = if used > HIGH { c.warning } else { c.accent };
                draw_meter(p, c, (x, top + 29.0 * s, right), used, color, s);
            }
            Block::Note(name, value) => {
                let cy = top + 14.0 * s;
                let come = pen.come("value", name, !value.is_empty());
                let taken = 8.0 * s + p.text_right(value, &g.small, right, cy, c.text, 0.85 * come);
                p.text_centered(name, &g.small, (x, cy), right - x - taken, c.dim, 1.0);
            }
        }
        Vec::new()
    }
}

/// The tabs, the one shown underlined.
fn draw_tabs(pen: Pen, shown: Tab, (x, top, right): (f32, f32, f32)) -> Hits {
    let Pen { p, g, c, hover, s } = pen;
    let width = (right - x) / Tab::ALL.len() as f32;
    let bottom = top + 52.0 * s;
    p.fill(gfx::rect(x, bottom - 1.0, right, bottom), 0.0, c.text, 0.08);
    let mut hits = Vec::new();
    for (i, (tab, name)) in Tab::ALL.into_iter().zip(tr().dashboard_tabs).enumerate() {
        let left = x + i as f32 * width;
        let area = gfx::rect(left, top, left + width, bottom);
        let hit = Hit::Tab(tab);
        if hover == Some(&hit) {
            let inside = gfx::rect(left + 2.0 * s, top, left + width - 2.0 * s, bottom - 4.0 * s);
            p.fill(inside, 6.0 * s, c.text, 0.07);
        }
        let (icon, text) = if tab == shown {
            (c.accent, c.text)
        } else {
            (c.dim, c.dim)
        };
        let middle = left + width / 2.0;
        p.glyph(tab.glyph(), None, middle - 12.0 * s, top + 15.0 * s, 24.0 * s, icon);
        p.text_mid(name, &g.small, (middle, top + 35.0 * s), width - 8.0 * s, text, 1.0);
        hits.push((area, hit));
    }
    // (It goes from one to the other.)
    let place = shown as i32 as f32;
    let left = x + pen.ease("line", "", place, place) * width;
    let line = gfx::rect(left + 12.0 * s, bottom - 2.0 * s, left + width - 12.0 * s, bottom);
    p.fill(line, 1.0 * s, c.accent, 1.0);
    hits
}

impl Month {
    /// The month `by` months after the one of `today`.
    fn new(today: Day, by: i64) -> Month {
        let (year, month) = {
            let (y, m, _) = today.date();
            month_after((y, m), by)
        };
        let weeks = weeks();
        Month {
            by,
            title: format_date((year, month, 1), Some("MMMM yyyy")),
            names: std::array::from_fn(|i| locale_text(LOCALE_SSHORTESTDAYNAME1 + (weeks.first + i as u32) % 7)),
            weeks,
            start: weeks.start(Day::new(year, month, 1)),
            month,
            today,
        }
    }

    fn draw(&self, pen: Pen, (x, top, right): (f32, f32, f32)) -> Hits {
        let Pen { p, g, c, hover, s } = pen;
        let mut hits = Vec::new();
        // Its name, which leads back to this month, between the arrows.
        let cy = top + TITLE_H * s / 2.0;
        let half = 15.0 * s;
        let mut button = |left: f32, right: f32, hit: Hit| {
            let area = gfx::rect(left, cy - half, right, cy + half);
            if hover == Some(&hit) {
                p.fill(area, 6.0 * s, c.text, 0.07);
            }
            hits.push((area, hit));
        };
        button(x, x + 2.0 * half, Hit::Month(-1));
        button(right - 2.0 * half, right, Hit::Month(1));
        button(x + 3.0 * half, right - 3.0 * half, Hit::Month(0));
        p.glyph(glyph::CHEVRON_LEFT, None, x, cy, 2.0 * half, c.dim);
        p.glyph(glyph::CHEVRON_RIGHT, None, right - 2.0 * half, cy, 2.0 * half, c.dim);
        // Another month comes in from the side it is on.
        let to = self.by as f32;
        let way = (to - pen.ease("month", "", to, to)).clamp(-1.0, 1.0);
        let come = &p.faded(1.0 - way.abs());
        let middle = (x + right) / 2.0;
        come.text_mid(
            &self.title,
            &g.header,
            (middle, cy),
            right - x - 6.0 * half,
            c.text,
            1.0,
        );

        let days = x + NUMBER_W * s;
        let width = (right - days) / 7.0;
        let column = |i: usize| days + (i as f32 + 0.5) * width;
        let cy = top + (TITLE_H + NAMES_H / 2.0) * s;
        for (i, name) in self.names.iter().enumerate() {
            p.text_mid(name, &g.small, (column(i), cy), width, c.dim, 1.0);
        }
        for week in 0..6 {
            let cy = top + (TITLE_H + NAMES_H + (week as f32 + 0.5) * WEEK_H) * s;
            let first = Day(self.start.0 + 7 * week);
            let number = self.weeks.number(first).to_string();
            come.text_mid(&number, &g.small, (x + 13.0 * s, cy), NUMBER_W * s, c.dim, 0.7);
            for i in 0..7 {
                let day = Day(first.0 + i as i64);
                let (_, month, n) = day.date();
                let (color, alpha) = match month == self.month {
                    _ if day == self.today => (c.background, 1.0),
                    true => (c.text, 1.0),
                    false => (c.dim, 0.55),
                };
                let cx = column(i) + way * 24.0 * s;
                if day == self.today {
                    let (w, h) = (17.0 * s, 13.0 * s);
                    come.fill(gfx::rect(cx - w, cy - h, cx + w, cy + h), 7.0 * s, c.accent, 1.0);
                }
                come.text_mid(&n.to_string(), &g.text, (cx, cy), width, color, alpha);
            }
        }
        hits
    }
}

/// The two columns of a row between `x` and `right`: (left, right) of each.
fn halves(x: f32, right: f32, s: f32) -> [(f32, f32); 2] {
    let width = (right - x - GAP * s) / 2.0;
    [(x, x + width), (right - width, right)]
}

impl Dial {
    /// Draw it around x `middle`, from `top`, at most `width` wide: three quarters of a turn, open at
    /// the bottom.
    fn draw(&self, pen: Pen, (middle, top, width): (f32, f32, f32)) {
        let Pen { p, g, c, s, .. } = pen;
        const FROM: f32 = 0.375;
        const LENGTH: f32 = 0.75;
        let (r, line) = (DIAL_R * s, 8.0 * s);
        let center = (middle, top + r + 14.0 * s);
        let arc = |length: f32, color, alpha| p.arc(center, r - line / 2.0, (FROM, length), line, color, alpha);
        arc(LENGTH, c.text, 0.09);
        // (The figure goes with the arc.)
        let share = pen.ease("share", self.name, 0.0, self.share.unwrap_or(0.0));
        let come = pen.come("figure", self.name, self.share.is_some());
        let high = share > HIGH;
        if self.share.is_some_and(|share| share > 0.0) {
            arc(LENGTH * share.min(1.0), if high { c.warning } else { c.accent }, come);
        }
        let value = format!("{:.0} %", share * 100.0);
        let color = if high { c.warning } else { c.text };
        p.text_mid(&value, &g.figure, center, 2.0 * r, color, come);
        let below = center.1 + r;
        p.text_mid(self.name, &g.text, (middle, below + 6.0 * s), width, c.text, 1.0);
        let come = pen.come("detail", self.name, !self.detail.is_empty());
        p.text_mid(&self.detail, &g.small, (middle, below + 25.0 * s), width, c.dim, come);
    }
}

impl Graph {
    /// Its name and its value, above a line on a tint of its colour.
    fn draw(&self, pen: Pen, (x, top, right): (f32, f32, f32)) {
        let Pen { p, g, c, s, .. } = pen;
        let cy = top + 14.0 * s;
        let come = pen.come("value", self.name, !self.value.is_empty());
        let taken = 8.0 * s + p.text_right(&self.value, &g.small, right, cy, c.dim, come);
        p.text_centered(self.name, &g.text, (x, cy), right - x - taken, c.text, 1.0);
        let top = top + 28.0 * s;
        let area = gfx::rect(x, top, right, top + GRAPH_H * s);
        p.fill(area, 2.0 * s, c.text, 0.05);
        // (Inside, for the line to show whole at both ends of the scale.)
        let (low, high) = (area.bottom - 3.0 * s, area.top + 3.0 * s);
        // The line slides to its new end, and to its new scale.
        let end = self.history.end().map_or(0.0, |t| (t - *BEGUN).as_secs_f32());
        let late = (end - pen.ease("end", self.name, end, end)).clamp(0.0, 5.0);
        let most = pen.ease("top", self.name, self.top, self.top);
        let points = self.history.points(late);
        let at = |(x, y): (f32, f32)| Vector2 {
            X: area.left + x * (area.right - area.left),
            Y: low + (y / most).clamp(0.0, 1.0) * (high - low),
        };
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            return;
        };
        let down = |x: f32| Vector2 { X: x, Y: area.bottom };
        // SAFETY: drawing calls with a shape and points that outlive them.
        unsafe {
            let below = joint::path(down(at(*first).X), |sink| {
                points.iter().for_each(|v| sink.AddLine(at(*v)));
                sink.AddLine(down(at(*last).X));
            });
            p.rt.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
            if let (Ok(below), Some(tint)) = (below, p.brush(c.accent, 0.16)) {
                p.rt.FillGeometry(&below, &tint, None);
            }
            if let Some(line) = p.brush(c.accent, 1.0) {
                for two in points.windows(2) {
                    p.rt.DrawLine(at(two[0]), at(two[1]), &line, 1.5 * s, None);
                }
            }
            p.rt.PopAxisAlignedClip();
        }
    }
}

/// How full something is (0..1): a thin bar between `x` and `right`, from `top`.
fn draw_meter(p: &Painter, c: &BarConfig, (x, top, right): (f32, f32, f32), share: f32, color: u32, s: f32) {
    let bar = |right: f32| gfx::rect(x, top, right, top + 4.0 * s);
    p.fill(bar(right), 2.0 * s, c.text, 0.09);
    let full = x + share.clamp(0.0, 1.0) * (right - x);
    // (Less than its round ends would not look like one.)
    if full - x >= 1.0 {
        p.fill(bar(full.max(x + 4.0 * s)), 2.0 * s, color, 1.0);
    }
}

/// A column for each core, as high as it is busy.
fn draw_cores(pen: Pen, (x, top, right): (f32, f32, f32), cores: &[f32]) {
    let Pen { p, c, s, .. } = pen;
    let come = pen.come("cores", "", !cores.is_empty());
    // (Closer when there are many of them.)
    let gap = if cores.len() > 24 { 2.0 * s } else { 5.0 * s };
    let width = (right - x + gap) / cores.len().max(1) as f32;
    let bottom = top + CORES_H * s;
    for (i, busy) in cores.iter().enumerate() {
        let left = x + i as f32 * width;
        let column = |top: f32| gfx::rect(left, top, left + width - gap, bottom);
        p.fill(column(top), 2.0 * s, c.text, 0.07 * come);
        let busy = pen.ease("core", &i.to_string(), 0.0, *busy);
        let high = busy * CORES_H * s;
        if high >= 1.0 {
            let color = if busy > HIGH { c.warning } else { c.accent };
            p.fill(column(bottom - high), (2.0 * s).min(high / 2.0), color, 0.9);
        }
    }
}

/// Above the applications: what each column of figures is, the one they are sorted by lit.
fn draw_sorted(pen: Pen, by: By, (x, top, right): (f32, f32, f32)) -> Hits {
    let Pen { p, g, c, hover, s } = pen;
    let cy = top + 18.0 * s;
    let width = FIGURE_W * s;
    p.text_centered(tr().greediest, &g.header, (x, cy), right - x - 2.0 * width, c.text, 1.0);
    let columns = [(By::Processor, tr().processor), (By::Memory, tr().memory)];
    let columns = columns.into_iter().enumerate().map(|(i, (column, name))| {
        let end = right - (1 - i) as f32 * width;
        let area = gfx::rect(end - width + 8.0 * s, cy - 13.0 * s, end + 8.0 * s, cy + 13.0 * s);
        let hit = Hit::Sort(column);
        if hover == Some(&hit) {
            p.fill(area, 6.0 * s, c.text, 0.07);
        }
        let color = if column == by { c.accent } else { c.dim };
        p.text_right(name, &g.small, end, cy, color, 1.0);
        (area, hit)
    });
    columns.collect()
}

/// An application: its icon, its name and what it uses, over a bar as long as `share`. With a window,
/// it can be clicked.
fn draw_app(pen: Pen, app: &App, by: By, share: f32, (x, top, right): (f32, f32, f32)) -> Option<(D2D_RECT_F, Hit)> {
    let Pen { p, g, c, hover, s } = pen;
    let p = &p.faded(pen.come("app", &app.path, true));
    let hit = app.window.map(Hit::Window);
    let area = gfx::rect(x - 8.0 * s, top, right + 8.0 * s, top + 40.0 * s);
    if hit.is_some() && hover == hit.as_ref() {
        p.fill(area, 6.0 * s, c.text, 0.07);
    }
    let middle = top + 20.0 * s;
    // SAFETY: drawing calls on the target being drawn.
    unsafe {
        let icon = match app.path.is_empty() {
            true => Some(None),
            false => super::icon(p, &app.path, 24.0 * s),
        };
        let p = &p.faded(pen.come("icon", &app.path, icon.is_some()));
        match icon {
            Some(Some(icon)) => super::draw_icon(p, &icon, (x + 12.0 * s, middle)),
            // Windows itself, or a part of it that never shows.
            Some(None) => p.glyph(glyph::SETTINGS, None, x, middle, 24.0 * s, c.dim),
            None => {}
        }
    }
    let (x, cy) = (x + 36.0 * s, top + 14.0 * s);
    let width = FIGURE_W * s;
    let figure = |column: By, text: String, right: f32| {
        let color = if column == by { c.text } else { c.dim };
        p.text_right(&text, &g.small, right, cy, color, 1.0);
    };
    figure(By::Processor, (tr().percent)(app.cpu), right - width);
    figure(By::Memory, (tr().size)(app.memory), right);
    p.text_centered(&app.name, &g.text, (x, cy), right - 2.0 * width - x, c.text, 1.0);
    let share = pen.ease("used", &app.path, 0.0, share);
    draw_meter(p, c, (x, top + 29.0 * s, right), share, c.accent, s);
    hit.map(|hit| (area, hit))
}

/// The rows of the tab shown.
pub fn rows(time_format: &str) -> Vec<Row> {
    let t = tr();
    let tab = TAB.get();
    let mut rows = vec![Row::Dashboard(Block::Tabs(tab))];
    match tab {
        Tab::Calendar => {
            // SAFETY: a plain read of the clock.
            let now = unsafe { GetLocalTime() };
            let today = Day::new(now.wYear.into(), now.wMonth.into(), now.wDay.into());
            rows.push(Row::Dashboard(Block::Today {
                time: crate::ui::bar::format_now(true, time_format),
                date: format_date(today.date(), None),
                week: (t.week_n)(weeks().number(today)),
                day: (t.day_n)(today.in_year()),
            }));
            rows.push(Row::Sep);
            rows.push(Row::Dashboard(Block::Month(Month::new(today, MONTH.get()))));
            if let Some(open) = crate::sys::user::signed_in_for() {
                rows.push(Row::Sep);
                rows.push(Row::Line {
                    glyph: glyph::CLOCK,
                    name: t.signed_in_for.into(),
                    right: (t.duration)(open.as_secs().min(u32::MAX.into()) as u32),
                    selected: false,
                    hit: None,
                });
            }
        }
        Tab::Performance => performance(&mut rows),
        Tab::Applications => {
            let by = SORT.get();
            rows.push(Row::Dashboard(Block::Sorted(by)));
            let read = apps::WATCH.read(super::read_again).unwrap_or_default();
            let used = |app: &App| match by {
                By::Processor => app.cpu,
                By::Memory => app.memory as f32,
            };
            // (Of a computer that does nothing, the greediest does not ask for much.)
            let least = match by {
                By::Processor => 0.1,
                By::Memory => 1.0,
            };
            let most = read.by(by).first().map_or(least, used).max(least);
            let apps = read.by(by).iter().map(|app| (app.clone(), used(app) / most));
            rows.push(Row::Dashboard(Block::Apps(by, apps.collect())));
            rows.push(Row::Sep);
            rows.push(task_manager());
        }
        Tab::Traffic => {
            let read = traffic::WATCH.read(super::read_again).unwrap_or_default();
            let graph = |name, history: History| Graph {
                name,
                value: history.last().map(|v| (t.rate)(v as u64)).unwrap_or_default(),
                // (What a computer at rest exchanges stays at the bottom.)
                top: history.peak().max(64.0 * 1024.0),
                history,
            };
            rows.push(Row::Dashboard(Block::Graphs([
                graph(t.received, read.down),
                graph(t.sent, read.up),
            ])));
            let (received, sent) = read.total;
            let total = (t.received_sent)(received, sent);
            rows.push(Row::Dashboard(Block::Note(t.since_opened, total)));
            rows.push(Row::Sep);
            let disks = crate::ui::bar::stats().unwrap_or_default().disks;
            rows.extend(disks.into_iter().map(|d| Row::Dashboard(Block::Disk(d))));
            let activity = read.disks.map(|(read, written)| (t.read_written)(read, written));
            rows.push(Row::Dashboard(Block::Note(
                t.disk_activity,
                activity.unwrap_or_default(),
            )));
        }
    }
    rows
}

/// The rows of the performance tab: now on dials, the last minute, then the rest in figures.
fn performance(rows: &mut Vec<Row>) {
    let t = tr();
    let stats = crate::ui::bar::stats().unwrap_or_default();
    let load = load::WATCH.read(super::read_again).unwrap_or_default();
    let (used, all) = stats.memory;
    let dial = |name, share, detail: Option<String>| Dial {
        name,
        share,
        detail: detail.unwrap_or_default(),
    };
    rows.push(Row::Dashboard(Block::Dials([
        dial(t.processor, stats.cpu_history.last(), load.speed.map(t.gigahertz)),
        dial(t.memory, stats.ram_history.last(), Some((t.memory_used)(used, all))),
        dial(t.graphics_card, load.gpu.last(), load.gpu_memory.map(t.size)),
        dial(t.disk, load.disk.last(), load.disk_rate.map(t.rate)),
    ])));
    rows.push(Row::Sep);
    let graph = |name, history: History| Graph {
        name,
        value: match history.last() {
            Some(_) => (t.peak)(&format!("{:.0} %", history.peak() * 100.0)),
            None => String::new(),
        },
        history,
        top: 1.0,
    };
    rows.push(Row::Dashboard(Block::Graphs([
        graph(t.processor, stats.cpu_history),
        graph(t.memory, stats.ram_history),
    ])));
    rows.push(Row::Dashboard(Block::Graphs([
        graph(t.graphics_card, load.gpu),
        graph(t.disk, load.disk),
    ])));
    rows.push(Row::Label(t.last_minute.into()));
    rows.push(Row::Dashboard(Block::Cores(load.processor, load.cores)));
    rows.push(Row::Sep);
    let figure = |what: fn(&Windows) -> String| load.windows.as_ref().map(what).unwrap_or_default();
    for figures in [
        [
            (t.memory_available, figure(|w| (tr().size)(w.available))),
            (t.processes, figure(|w| (tr().count)(w.processes))),
        ],
        [
            (t.memory_cached, figure(|w| (tr().size)(w.cached))),
            (t.threads, figure(|w| (tr().count)(w.threads))),
        ],
        [
            (
                t.memory_committed,
                figure(|w| (tr().memory_used)(w.committed.0, w.committed.1)),
            ),
            (t.handles, figure(|w| (tr().count)(w.handles))),
        ],
    ] {
        rows.push(Row::Dashboard(Block::Figures(figures)));
    }
    rows.push(Row::Sep);
    rows.push(task_manager());
}

fn task_manager() -> Row {
    Row::Button {
        glyph: glyph::SPEED,
        label: tr().task_manager.into(),
        hit: Hit::Open("taskmgr"),
    }
}

/// How weeks go, in Windows' regional settings.
fn weeks() -> Weeks {
    let number = |what| locale_text(what).trim().parse::<u32>().ok();
    Weeks {
        first: number(LOCALE_IFIRSTDAYOFWEEK).filter(|n| *n < 7).unwrap_or(0),
        least: match number(LOCALE_IFIRSTWEEKOFYEAR) {
            Some(0) => 1,
            Some(1) => 7,
            _ => 4,
        },
    }
}

/// What the regional settings hold about `what`.
fn locale_text(what: u32) -> String {
    let mut buf = [0u16; 80];
    // SAFETY: writes into `buf`, whose length it knows.
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), what, Some(&mut buf)) };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

/// A date (year, month, day) in the words of the regional settings: as `picture` says, or their long
/// date.
fn format_date((year, month, day): (i64, u32, u32), picture: Option<&str>) -> String {
    let date = SYSTEMTIME {
        wYear: year as u16,
        wMonth: month as u16,
        wDay: day as u16,
        ..Default::default()
    };
    let picture = picture.map(wide);
    let (flags, picture) = match &picture {
        Some(p) => (ENUM_DATE_FORMATS_FLAGS(0), PCWSTR(p.as_ptr())),
        None => (DATE_LONGDATE, PCWSTR::null()),
    };
    let mut buf = [0u16; 128];
    // SAFETY: `picture` is null-terminated and outlives the call, which writes into `buf`.
    let n = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            flags,
            Some(&date),
            picture,
            Some(&mut buf),
            PCWSTR::null(),
        )
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_turns_a_month_a_notch() {
        opened();
        assert_eq!([wheel(120), wheel(-120), wheel(-240)], [-1, 1, 2]);
        // A touchpad's fractions of a notch add up.
        assert_eq!([wheel(-50), wheel(-50), wheel(-50)], [0, 0, 1]);
        assert_eq!([wheel(-80), wheel(-10)], [0, 1]);
        opened();
    }

    #[test]
    fn tabs_go_round_and_open_on_this_month() {
        show(Tab::Calendar);
        assert!(turn(1) && turn(1));
        assert_eq!(MONTH.get(), 2);
        assert!(turn(0));
        assert_eq!(MONTH.get(), 0);
        turn(-5000);
        assert_eq!(MONTH.get(), -MONTHS);
        assert_eq!((next(1), next(-1)), (Tab::Performance, Tab::Traffic));
        assert!(show(next(1)) && !show(Tab::Performance));
        assert_eq!((MONTH.get(), next(1), next(3)), (0, Tab::Applications, Tab::Calendar));
        // No month to turn there.
        assert!(!turn(1));
        opened();
        // It opens again on the tab it was on.
        assert_eq!(TAB.get(), Tab::Performance);
    }

    #[test]
    fn what_is_new_comes_in_and_what_changes_goes_there() {
        let wait = |ms: f32| std::thread::sleep(std::time::Duration::from_millis(ms as u64));
        opened();
        let ease = |what, from, to| eased(what, "one", from, to);
        // Known from the start: there at once. Not known yet: nothing to see, nor to wait for.
        assert_eq!((ease("line", 2.0, 2.0), ease("figure", 0.0, 0.0)), (2.0, 0.0));
        assert!(!moves());
        // Read, it comes in; the line stays.
        let (line, figure) = (ease("line", 2.0, 2.0), ease("figure", 0.0, 1.0));
        assert!(line == 2.0 && figure < 0.5 && moves(), "{line} {figure}");
        wait(EASE_MS + 10.0);
        assert_eq!((ease("line", 2.0, 2.0), ease("figure", 0.0, 1.0)), (2.0, 1.0));
        assert!(!moves());
        // Not drawn once: forgotten, it comes in again.
        ease("line", 2.0, 2.0);
        moves();
        assert!(ease("figure", 0.0, 1.0) < 0.5);
        // Another tab: the line goes there, and what is below comes in.
        ease("line", 2.0, 2.0);
        show(next(1));
        let (line, tab) = (ease("line", 0.0, 0.0), eased("tab", "", 1.0, 1.0));
        assert!(line > 1.0 && tab < 0.5 && moves(), "{line} {tab}");
        // It opens: nothing is on its way.
        opened();
        assert_eq!(eased("tab", "", 1.0, 1.0), 1.0);
        show(Tab::Calendar);
    }

    #[test]
    fn a_month_begins_with_the_week_of_its_first_day() {
        let today = Day::new(2026, 12, 31);
        let shown = Month::new(today, 0);
        assert!(shown.start <= Day::new(2026, 12, 1) && shown.start.0 > Day::new(2026, 12, 1).0 - 7);
        assert_eq!(shown.start.weekday(), shown.weeks.first);
        assert!(shown.title.contains("2026") && shown.names.iter().all(|n| !n.is_empty()));
        let next = Month::new(today, 1);
        assert!(next.month == 1 && next.title.contains("2027"));
        assert!(format_date(today.date(), None).contains("2026"));
    }

    #[test]
    fn a_tab_keeps_its_height_before_anything_is_read() {
        let height = |rows: &[Row]| rows.iter().map(Row::height).sum::<f32>();
        for tab in Tab::ALL {
            show(tab);
            let first = rows("HH:mm");
            assert!(matches!(&first[0], Row::Dashboard(Block::Tabs(t)) if *t == tab));
            assert!(first.len() > 3);
            // The first figures take half a second.
            std::thread::sleep(std::time::Duration::from_millis(if tab == Tab::Calendar {
                0
            } else {
                900
            }));
            assert_eq!(height(&rows("HH:mm")), height(&first), "{tab:?}");
        }
        left();
        show(Tab::Calendar);
    }
}
