//! Configuration syntax: `$vars`, `section { key = value }`, `section:key = value`,
//! `bind*`, `bezier`, `animation`, `windowrule`, `exec[-once]`, `source`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::actions::Action;
use crate::anim::{AnimSpec, AnimStyle, CubicBezier};
use crate::keys::{parse_mods, Bind, ClickBind, MouseBind, MOD_SUPER, VK_LWIN, VK_RWIN, VK_WHEEL_DOWN, VK_WHEEL_UP};
use crate::layout::{Gaps, Mode};

/// The configuration shipped with Wixen-Shell (written to disk on first run).
pub const DEFAULT_CONFIG: &str = include_str!("../../../config/wixen-shell.conf");
/// The `menubar` section of the default configuration in French.
pub const MENUBAR_FR: &str = include_str!("../../../config/menubar.fr.conf");

/// The default configuration with its menus in French if `french`; `pin_language` also sets
/// `wixen:language` to that language (chosen at install) instead of following Windows.
pub fn default_config(french: bool, pin_language: bool) -> String {
    let mut text = DEFAULT_CONFIG.to_string();
    if french {
        let start = text
            .find("\nmenubar {\n")
            .expect("the default config has a menubar section")
            + 1;
        let end = start + text[start..].find("\n}\n").expect("its menubar section is closed") + 3;
        text.replace_range(start..end, MENUBAR_FR);
    }
    if pin_language {
        let line = if french { "language = fr" } else { "language = en" };
        text = text.replacen("language = auto", line, 1);
    }
    text
}

#[derive(Clone, Debug)]
pub struct Diag {
    pub file: PathBuf,
    pub line: usize,
    pub msg: String,
}

impl std::fmt::Display for Diag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.file.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
        write!(f, "{}:{}: {}", name, self.line, self.msg)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsAnimStyle {
    SlideVert,
    Slide,
    None,
}

/// `wixen:language`: language of the user interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    /// The display language of Windows (French if it is French, English otherwise).
    Auto,
    English,
    French,
}

/// `wixen:breeze_theme_cursor`: which Breeze pointers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorTheme {
    /// Light when Windows is in light mode, dark otherwise.
    Auto,
    Light,
    Dark,
}

/// A corner of the screen: `wixen:urgent_popup`, `wallpaper:corner`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl ScreenCorner {
    /// `none` is no corner at all; None: neither that nor a corner.
    fn parse(s: &str) -> Option<Option<Self>> {
        Some(match s.trim() {
            "top_left" => Some(Self::TopLeft),
            "top_right" => Some(Self::TopRight),
            "bottom_left" => Some(Self::BottomLeft),
            "bottom_right" => Some(Self::BottomRight),
            "none" => None,
            _ => return None,
        })
    }
}

/// `wixen:overflow`: where a window goes when its workspace has no room for one more tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overflow {
    /// It floats there until there is room.
    Float,
    /// On a new workspace, right after that one.
    Workspace,
}

/// `wixen:minimized_previews`: where, vertically, an empty workspace shows the pictures of its
/// minimized windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VAlign {
    Top,
    Center,
    Bottom,
}

/// `dock:always_visible`: where the dock stays shown, its place kept free of windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockVisible {
    /// Shown while no window covers its place, or with the mouse on the screen edge it is at.
    Off,
    /// On the main monitor only.
    Primary,
    /// On the monitor that has the focus: it follows it from one to the other.
    Active,
    /// On every monitor.
    All,
}

/// `dock:position`: the screen edge the dock is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockSide {
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corners {
    Square,
    Small,
    Round,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dim {
    Px(i32),
    Pct(f64),
}

impl Dim {
    fn parse(s: &str) -> Option<Dim> {
        let s = s.trim();
        if let Some(p) = s.strip_suffix('%') {
            p.trim().parse::<f64>().ok().filter(|p| p.is_finite()).map(Dim::Pct)
        } else {
            s.parse::<i32>().ok().map(Dim::Px)
        }
    }
    pub fn resolve(&self, total: i32) -> i32 {
        match self {
            Dim::Px(v) => *v,
            Dim::Pct(p) => (total as f64 * p / 100.0).round() as i32,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuleEffect {
    Float,
    Tile,
    Size(Dim, Dim),
    /// Position relative to the monitor work area.
    Move(Dim, Dim),
    Center,
    Fullscreen,
    /// The `focus` mode of its workspace, on it.
    Focus,
    /// Floating, shown on every workspace of its monitor.
    Pin,
    /// Its maximize button is its application's (Remote Desktop: its full screen), not the
    /// `focus` mode.
    Maximize,
}

#[derive(Clone, Debug)]
pub enum Matcher {
    /// Executable name without `.exe`.
    Class(Regex),
    Title(Regex),
    /// Win32 window class.
    WClass(Regex),
    Floating(bool),
}

/// Two regexes are equal when their patterns are.
impl PartialEq for Matcher {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Matcher::Class(a), Matcher::Class(b))
            | (Matcher::Title(a), Matcher::Title(b))
            | (Matcher::WClass(a), Matcher::WClass(b)) => a.as_str() == b.as_str(),
            (Matcher::Floating(a), Matcher::Floating(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowRule {
    pub effect: RuleEffect,
    pub matchers: Vec<Matcher>,
}

/// What a rule is matched against.
pub struct WinInfo<'a> {
    pub class: &'a str,
    pub title: &'a str,
    pub wclass: &'a str,
    pub floating: bool,
}

impl WindowRule {
    pub fn matches(&self, w: &WinInfo) -> bool {
        self.matchers.iter().all(|m| match m {
            Matcher::Class(r) => r.is_match(w.class),
            Matcher::Title(r) => r.is_match(w.title),
            Matcher::WClass(r) => r.is_match(w.wclass),
            Matcher::Floating(f) => *f == w.floating,
        })
    }
}

/// Modules the top bar can show.
pub const BAR_MODULES: [&str; 22] = [
    "workspaces",
    "layout",
    "snapshots",
    "minimized",
    "title",
    "clock",
    "cpu",
    "ram",
    "disks",
    "date",
    "tray",
    "network",
    "volume",
    "power",
    "notifications",
    "media",
    "user",
    "space",
    "menus",
    "dashboard",
    "wallpaper",
    "share",
];

/// What shows through a panel: what is behind it, blurred or not, under the panel's colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// `blur`: what is behind is blurred.
    pub blur: bool,
    /// `blur_size` (0..100): how much, in pixels at 100 % scaling (0: not at all).
    pub blur_size: i32,
    /// `opacity` (0..1): of the panel's colour over it.
    pub opacity: f32,
}

impl Default for Glass {
    fn default() -> Self {
        Self {
            blur: true,
            blur_size: 16,
            opacity: 0.85,
        }
    }
}

/// `blur`, `blur_size` and `opacity` given for one panel, in place of the general ones.
#[derive(Clone, Copy, Default)]
struct GlassSet {
    blur: Option<bool>,
    blur_size: Option<i32>,
    opacity: Option<f32>,
}

impl GlassSet {
    fn over(self, general: Glass) -> Glass {
        Glass {
            blur: self.blur.unwrap_or(general.blur),
            blur_size: self.blur_size.unwrap_or(general.blur_size),
            opacity: self.opacity.unwrap_or(general.opacity),
        }
    }
}

/// The panels that can have their own [`Glass`] (index in `Parser::glass`).
#[derive(Clone, Copy)]
enum Panel {
    Overview,
    Dock,
    Bar,
    Launcher,
}

/// The top bar (`bar { ... }`). Colours are 0xRRGGBB.
#[derive(Clone, Debug, PartialEq)]
pub struct BarConfig {
    pub enabled: bool,
    pub height: i32,
    /// Gaps (top, sides) between the bar and the screen edges, in pixels: the inner and outer
    /// gaps with `general:panels_detached` (the bar floats with rounded corners), else none.
    /// The dock takes the same below it and, extended, on its sides.
    pub margin: (i32, i32),
    /// Its background (`bar:blur`, `bar:blur_size`, `bar:opacity`, else the general ones).
    pub glass: Glass,
    /// The background of what has no setting of its own (menus, labels, thumbnails...):
    /// `general:panels_blur`, `panels_blur_size` and `panels_opacity`.
    pub panels: Glass,
    pub font: String,
    pub font_size: f32,
    pub background: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    pub warning: u32,
    /// Windows date/time pictures (`HH:mm`, `dddd d MMMM`...).
    pub time_format: String,
    pub date_format: String,
    pub modules_left: Vec<String>,
    pub modules_center: Vec<String>,
    pub modules_right: Vec<String>,
    /// The lists (left, centre, right) of `primary { }` and `secondary { }`: in place of the ones
    /// above on the main monitor and on the others; None: not given there.
    pub primary: [Option<Vec<String>>; 3],
    pub secondary: [Option<Vec<String>>; 3],
    /// Animate the workspace pills and the tray accordion (`bar:animate`, off with `animations:enabled = no`).
    pub animate: bool,
    /// The panels that open under its icons and its menus come out of it, joined to it
    /// (`bar:joined_panels`); else the panels are windows of their own, a little below, and Windows
    /// draws the menus.
    pub joined_panels: bool,
    /// The menus (`menubar { ... }`) the section with the `menus` module turns to with a right click.
    pub menus: Vec<BarMenu>,
}

impl BarConfig {
    /// The modules (left, centre, right) of the bar on the main monitor (`primary`) or another.
    pub fn modules(&self, primary: bool) -> [&[String]; 3] {
        let own = if primary { &self.primary } else { &self.secondary };
        let base = [&self.modules_left, &self.modules_center, &self.modules_right];
        std::array::from_fn(|i| own[i].as_ref().unwrap_or(base[i]).as_slice())
    }

    /// One of the bars shows module `name`.
    pub fn uses(&self, name: &str) -> bool {
        [true, false]
            .into_iter()
            .any(|p| self.modules(p).iter().any(|s| s.iter().any(|m| m == name)))
    }

    /// The `media` module is on the main monitor's bar and the others': it shows on the focused
    /// monitor's only, and goes from bar to bar with the focus.
    pub fn media_follows_focus(&self) -> bool {
        [true, false]
            .into_iter()
            .all(|p| self.modules(p).iter().any(|s| s.iter().any(|m| m == "media")))
    }

    /// The section (0 left, 1 centre, 2 right) that turns to the menus on the main monitor or
    /// another: the first with the `menus` module, if there are menus.
    pub fn menus_section(&self, primary: bool) -> Option<usize> {
        self.section(primary, "menus").filter(|_| !self.menus.is_empty())
    }

    /// The section the dashboard comes out of there, with a left click on it: the first with the
    /// `dashboard` module.
    pub fn dashboard_section(&self, primary: bool) -> Option<usize> {
        self.section(primary, "dashboard")
    }

    fn section(&self, primary: bool, module: &str) -> Option<usize> {
        self.modules(primary).iter().position(|s| s.iter().any(|m| m == module))
    }
}

/// A menu of the bar's menus face: `menu = Title`, then its `item = Label, dispatcher[, args]`
/// and `folder = path` lines.
#[derive(Clone, Debug, PartialEq)]
pub struct BarMenu {
    pub title: String,
    pub items: Vec<MenuEntry>,
    /// A submenu's icon (`icon = ...` right under its title).
    pub icon: Option<MenuIcon>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    Item(MenuItem),
    /// `item = ---`.
    Separator,
    /// `folder = path`: the files of a folder, read when the menu opens, its subfolders as
    /// submenus.
    Folder(MenuFolder),
    /// `submenu { title = ... }`, with entries of its own.
    Submenu(BarMenu),
}

impl MenuEntry {
    pub fn item(&self) -> Option<&MenuItem> {
        match self {
            MenuEntry::Item(i) => Some(i),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuFolder {
    /// As written: its `%VARIABLES%` are expanded when the menu opens.
    pub path: String,
    /// `extensions = yes` under it: the files' names show their extensions.
    pub extensions: bool,
    /// `sort = ...` under it (subfolders first whatever the order).
    pub sort: FolderSort,
    /// `exclude = *.ps1, Archives`: the names (`*` and `?` wildcards) left out, its subfolders'
    /// included.
    pub exclude: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderSort {
    Name,
    /// The last modified first.
    Date,
    /// By extension, then name.
    Type,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    pub label: String,
    pub action: Action,
    /// The key bind doing the same action ("Win+Q"), or empty.
    pub keys: String,
    /// Its icon (`icon = ...` under it); none: the icon of the program an `exec` runs.
    pub icon: Option<MenuIcon>,
}

/// A button at the end of the dock (`dock:button = Label, icon, dispatcher[, args]`).
#[derive(Clone, Debug, PartialEq)]
pub struct DockButton {
    /// Shown above it while hovered.
    pub label: String,
    pub icon: MenuIcon,
    /// Run on the monitor of the dock clicked.
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuIcon {
    /// A Segoe Fluent Icons glyph, by its code (`icon = E713`).
    Glyph(char),
    /// The icon of a file (`.ico`, `.exe`, `.msc`... environment variables expanded by the shell).
    File(String),
}

impl MenuIcon {
    /// 4 or 5 hexadecimal digits: a glyph; anything else: a file.
    fn parse(v: &str) -> Result<Self, String> {
        let v = v.trim();
        if v.is_empty() {
            return Err("expected a glyph code (E713) or a file".into());
        }
        let hex = (4..=5).contains(&v.len()) && v.chars().all(|c| c.is_ascii_hexdigit());
        match u32::from_str_radix(v, 16).ok().filter(|_| hex) {
            Some(code) => char::from_u32(code)
                .map(MenuIcon::Glyph)
                .ok_or_else(|| format!("'{v}' is not a character")),
            None => Ok(MenuIcon::File(v.to_string())),
        }
    }
}

impl Default for BarConfig {
    fn default() -> Self {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect();
        Self {
            enabled: true,
            height: 30,
            margin: (5, 10),
            glass: Glass::default(),
            panels: Glass::default(),
            font: "Segoe UI Variable Text".into(),
            font_size: 13.0,
            background: 0x1e1e2e,
            text: 0xe6e6f0,
            dim: 0x6c7086,
            accent: 0x33ccff,
            warning: 0xf38ba8,
            time_format: "HH:mm".into(),
            date_format: "ddd d MMM".into(),
            modules_left: s(&["workspaces", "layout", "snapshots", "title"]),
            modules_center: s(&["clock", "date"]),
            modules_right: s(&[
                "media",
                "minimized",
                "cpu",
                "ram",
                "disks",
                "network",
                "volume",
                "notifications",
            ]),
            primary: Default::default(),
            secondary: Default::default(),
            animate: true,
            joined_panels: true,
            menus: Vec::new(),
        }
    }
}

/// The launcher (`launcher { ... }`); colours and font come from the bar.
#[derive(Clone, Debug, PartialEq)]
pub struct LauncherConfig {
    /// Result rows shown at once.
    pub max_results: usize,
    /// `entry = Name, command`: custom entries.
    pub entries: Vec<(String, String)>,
    /// `files = ~, D:\\Projects`: the folders whose files it finds; `none`: it finds none.
    pub files: Vec<String>,
    /// Its background (`launcher:blur`, `launcher:blur_size`, `launcher:opacity`).
    pub glass: Glass,
    /// It comes out of the dock, on one ground with it; otherwise, or where no dock can be, it is a
    /// window of its own.
    pub joined_dock: bool,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            max_results: 8,
            entries: Vec::new(),
            files: vec!["~".into()],
            glass: Glass::default(),
            joined_dock: true,
        }
    }
}

/// The wallpapers: Windows Spotlight's or GitHub's (`wallpaper { ... }`).
#[derive(Clone, Debug, PartialEq)]
pub struct WallpaperConfig {
    pub enabled: bool,
    /// `source = spotlight | github | favorites`: new pictures, or the favorites only.
    pub favorites_only: bool,
    /// `source = github`: new pictures from the `github` repositories rather than Spotlight.
    pub from_github: bool,
    /// `github = owner/repo[/folder], ...`: the picture banks of `source = github`.
    pub github: Vec<String>,
    /// When the picture changes by itself.
    pub interval: WallpaperInterval,
    /// The same picture on the lock screen.
    pub lock_screen: bool,
    /// Pictures kept in the history (favorites are always kept).
    pub keep: usize,
    /// The least width and height of a new picture (0..100, percent of the main monitor's; 0: any).
    pub min_size: i32,
    /// New pictures downloaded ahead (1..10).
    pub preload: usize,
    /// Where the button of the desktop comes up (None: nowhere).
    pub corner: Option<ScreenCorner>,
    /// `animation = wallpaper`: how the next picture comes in.
    pub anim: AnimSpec,
    pub effect: WallpaperEffect,
}

/// Style of `animation = wallpaper`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WallpaperEffect {
    /// A circle that opens from the bar's icon.
    Grow,
    /// A slanted front that crosses the screen.
    Wipe,
    /// It fades in while it shrinks to its place.
    Zoom,
    Fade,
    /// One of these each time.
    Random,
}

impl WallpaperEffect {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "grow" => Self::Grow,
            "wipe" => Self::Wipe,
            "zoom" => Self::Zoom,
            "fade" => Self::Fade,
            "random" => Self::Random,
            _ => return None,
        })
    }
}

/// `interval = daily | weekly | 1h | 30m | 30`: when the wallpaper changes by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WallpaperInterval {
    /// That long after the last change (0: only on demand).
    Minutes(u32),
    /// When the date changes.
    Daily,
    /// When the week changes (on Monday).
    Weekly,
}

impl WallpaperInterval {
    fn parse(v: &str) -> Option<Self> {
        let v = v.trim().to_ascii_lowercase();
        let minutes = |n: &str, unit: u32| n.trim().parse::<u32>().ok().map(|n| n.saturating_mul(unit));
        let m = match v.as_str() {
            "daily" => return Some(Self::Daily),
            "weekly" => return Some(Self::Weekly),
            _ if v.ends_with('h') => minutes(&v[..v.len() - 1], 60)?,
            _ if v.ends_with('m') => minutes(&v[..v.len() - 1], 1)?,
            _ => minutes(&v, 1)?,
        };
        Some(Self::Minutes(m.min(7 * 24 * 60)))
    }
}

/// `owner/repo` or `owner/repo/folder/...`, in the characters GitHub allows (no `..`).
fn github_repo(r: &str) -> bool {
    let parts: Vec<&str> = r.split('/').collect();
    let name = |s: &str, extra: &str| {
        !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    parts.len() >= 2 && name(parts[0], "-") && name(parts[1], "-_.") && parts[2..].iter().all(|f| name(f, "-_. ()&+,'"))
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            favorites_only: false,
            from_github: false,
            github: Vec::new(),
            interval: WallpaperInterval::Minutes(60),
            lock_screen: true,
            keep: 50,
            min_size: 75,
            preload: 4,
            corner: Some(ScreenCorner::BottomRight),
            anim: default_anim("wallpaper"),
            effect: WallpaperEffect::Grow,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// `general:gaps`: to the screen edges (outer) and between windows; inner is half of it.
    pub gaps: Gaps,
    /// `general:panels_detached`: the bar and the dock float off the screen edges, rounded.
    pub panels_detached: bool,
    /// `general:active_border`: how the focused window shows, every window keeping Windows' 1 px
    /// border in the inactive colour: 0 not at all, 1 that border in the accent colour, above 1
    /// a border of that thickness (pixels at 100 % scaling) drawn around it by Wixen-Shell.
    pub active_border_size: i32,
    /// `general:active_border_accent = dark | normal | light`: the focused window's border in the
    /// accent shade one step darker, as is, or one step lighter (-1, 0, 1) of Windows' palette.
    pub active_border_accent: i32,
    /// `general:active_border_glow`: width of the glow around the focused window, whatever
    /// `active_border` is (pixels at 100 % scaling, 0: none).
    pub active_border_glow: i32,
    /// 0xRRGGBB.
    pub active_border: Option<u32>,
    pub inactive_border: Option<u32>,
    pub corners: Option<Corners>,
    /// Layout changes (windowsMove).
    pub move_anim: AnimSpec,
    pub open_anim: AnimSpec,
    pub close_anim: AnimSpec,
    /// `windowsMinimize`, both.
    pub minimize_anim: AnimSpec,
    pub restore_anim: AnimSpec,
    /// `cyclefloating` (windowsCycle): the whole shuffle, each half with the curve.
    pub cycle_anim: AnimSpec,
    pub ws_anim: AnimSpec,
    /// `animations:resized`: what a window that changes size shows grows or shrinks with it (`zoom`),
    /// instead of staying at its true size (`true_size`).
    pub resized_zoom: bool,
    /// `animations:resized_hold` (ms): how long the picture from before of such a window is shown
    /// first, while its application draws it again.
    pub resized_hold: u64,
    /// `decoration:dim_inactive` / `dim_strength` (0..1).
    pub dim_inactive: bool,
    pub dim_strength: f64,
    /// `decoration:dim_blur` / `dim_blur_size` (0..100, pixels at 100 % scaling): what
    /// `dim_behind_floating` darkens is blurred too.
    pub dim_blur: bool,
    pub dim_blur_size: i32,
    /// `decoration:dim_behind_floating`: while a floating (or pinned) window has the focus, the
    /// tiled windows of its monitor, and what is around them, are darkened, by
    /// `dim_floating_strength` (0..1).
    pub dim_behind_floating: bool,
    pub dim_floating_strength: f64,
    /// `decoration:dim_floating_min_size` (0..100, percent of their monitor): floating windows all
    /// smaller than that darken nothing.
    pub dim_floating_min_size: i32,
    pub ws_style: WsAnimStyle,
    /// `general:layout`: the mode of a new workspace.
    pub layout: Mode,
    pub preserve_split: bool,
    pub split_width_multiplier: f64,
    pub disable_windows_snap: bool,
    /// `wixen:hide_desktop_icons`: hide Explorer's desktop icons while Wixen-Shell runs.
    pub hide_desktop_icons: bool,
    /// `wixen:language = auto | en | fr`.
    pub language: Language,
    /// `wixen:follow_mouse`: the window under the cursor gets the focus.
    pub follow_mouse: bool,
    /// `wixen:warp_cursor`: move the cursor onto a window focused with the keyboard.
    pub warp_cursor: bool,
    /// `wixen:update_check`: look for a new version on GitHub once a day.
    pub update_check: bool,
    /// `wixen:share`: found by the other Wixen-Shells of the network, to receive their screens.
    pub share: bool,
    /// `wixen:share_fps`: pictures per second a screen share sends at most (1 to 30).
    pub share_fps: u32,
    /// `wixen:breeze_cursor`: KDE's Breeze mouse pointers instead of Windows' own.
    pub breeze_cursor: bool,
    /// `wixen:breeze_accent_cursor`: their outline in Windows' accent colour.
    pub breeze_accent_cursor: bool,
    /// `wixen:breeze_theme_cursor = auto | light | dark`.
    pub breeze_theme_cursor: CursorTheme,
    /// `wixen:pointer_blur`: fading afterimages of the pointer along its path while it moves fast.
    pub pointer_blur: bool,
    /// `wixen:pointer_blur_sensitivity = low | medium | high`: how far, in pointer widths, the
    /// pointer must travel within the blur's trail for it to show (1, 0.6, 0.35).
    pub pointer_blur_min_path: f64,
    /// `wixen:follow_mouse_delay` (ms) before focusing the hovered window.
    pub follow_mouse_delay_ms: u32,
    /// `wixen:follow_mouse_floating`: hovering a floating (or pinned) window focuses it too.
    /// Off: those take the focus by a click or `cyclefloating` only, and a focused one keeps it
    /// over the tiled windows of its monitor until one of them is clicked.
    pub follow_mouse_floating: bool,
    /// `wixen:pin_minimized_follow_monitor`: a minimized pinned window goes to the focused
    /// monitor (its bar, restored there).
    pub pin_minimized_follow_monitor: bool,
    /// `wixen:disable_windows_focus_tracking`: turn off Windows' own (slow) "activate on hover".
    pub disable_windows_focus_tracking: bool,
    /// `wixen:focus_on_activate`: follow applications that activate themselves (default false):
    /// otherwise only the taskbar / Alt+Tab can switch to a hidden window.
    pub focus_on_activate: bool,
    /// `wixen:auto_accent_color`: Windows' accent colour taken from the wallpaper while
    /// Wixen-Shell runs.
    pub auto_accent_color: bool,
    /// `wixen:accent_title_bars`: Windows' "show accent colour on title bars and window borders"
    /// while Wixen-Shell runs.
    pub accent_title_bars: bool,
    /// `wixen:urgent_popup`: where a hidden window asking for attention shows its thumbnail
    /// (None: `none`, nowhere).
    pub urgent_popup: Option<ScreenCorner>,
    /// `wixen:overflow = float | workspace`: where a window opened on a full workspace goes.
    pub overflow: Overflow,
    /// `wixen:minimized_previews`: where the pictures of an empty workspace's minimized windows
    /// show.
    pub minimized_previews: VAlign,
    /// Top bar (`bar { ... }`).
    pub bar: BarConfig,
    /// Launcher (`launcher { ... }`).
    pub launcher: LauncherConfig,
    /// Windows Spotlight wallpapers (`wallpaper { ... }`).
    pub wallpaper: WallpaperConfig,
    /// `dock:size`: icon size of the dock (pixels at 100 % scaling).
    pub dock_size: u32,
    /// `dock:position = bottom | left | right`.
    pub dock_side: DockSide,
    /// `dock:extend`: the dock takes the whole screen edge (always with the panels attached).
    pub dock_extend: bool,
    /// `dock:always_visible = off | primary | active | all`.
    pub dock_visible: DockVisible,
    /// `dock:per_monitor`: a dock shows the applications not pinned that have windows on its
    /// monitor only (ignored with `always_visible = primary`).
    pub dock_per_monitor: bool,
    /// `dock:pinned_windows`: the windows pinned to every workspace (`pin`) count on the dock
    /// (its marks, the applications not pinned, the windows shown above an icon).
    pub dock_pinned_windows: bool,
    /// `general:panels_light_factor` (0..1): in Windows' light mode, what the opacities of the panels
    /// below 1 are multiplied by.
    pub panels_light_factor: f32,
    /// The dock's background (`dock:blur`, `dock:blur_size`, `dock:opacity`).
    pub dock_glass: Glass,
    /// The workspaces view's (`overview:blur`, `overview:blur_size`, `overview:opacity`).
    pub overview_glass: Glass,
    /// `dock:button`: the buttons at the end of the dock, in order.
    pub dock_buttons: Vec<DockButton>,
    /// `wixen:drag_size`: size of a tiled window while dragged with the mouse bind.
    pub drag_size: (Dim, Dim),
    pub binds: Vec<Bind>,
    pub mouse_binds: Vec<MouseBind>,
    /// `bindc`: Win + click (no drag) binds.
    pub click_binds: Vec<ClickBind>,
    /// `wixen:drag_threshold`: pixels the cursor must move before a button held for a `bindm`
    /// starts dragging; below that, releasing it is a click (`bindc`).
    pub drag_threshold: i32,
    /// `wixen:scroll_event_delay`: ms without wheel events before the next one runs a bind again
    /// (a burst of a free-spinning wheel or a touchpad runs it once).
    pub scroll_event_delay: u32,
    pub rules: Vec<WindowRule>,
    pub exec_once: Vec<String>,
    pub exec: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        let a = AnimSpec::default();
        Self {
            gaps: Gaps::default(),
            panels_detached: true,
            active_border_size: 3,
            active_border_accent: 0,
            active_border_glow: 0,
            active_border: None,
            inactive_border: None,
            corners: None,
            move_anim: a,
            open_anim: a,
            close_anim: a,
            minimize_anim: a,
            restore_anim: a,
            cycle_anim: a,
            ws_anim: a,
            resized_zoom: true,
            resized_hold: 50,
            dim_inactive: false,
            dim_strength: 0.5,
            dim_blur: true,
            dim_blur_size: 3,
            dim_behind_floating: true,
            dim_floating_strength: 0.25,
            dim_floating_min_size: 25,
            ws_style: WsAnimStyle::Slide,
            layout: Mode::Dwindle,
            preserve_split: true,
            split_width_multiplier: 1.0,
            disable_windows_snap: true,
            hide_desktop_icons: true,
            language: Language::Auto,
            follow_mouse: true,
            follow_mouse_delay_ms: 0,
            follow_mouse_floating: false,
            pin_minimized_follow_monitor: true,
            warp_cursor: true,
            update_check: true,
            share: true,
            share_fps: 15,
            breeze_cursor: true,
            breeze_accent_cursor: true,
            breeze_theme_cursor: CursorTheme::Auto,
            pointer_blur: true,
            pointer_blur_min_path: 0.6,
            disable_windows_focus_tracking: true,
            drag_size: (Dim::Pct(40.0), Dim::Pct(40.0)),
            focus_on_activate: false,
            auto_accent_color: true,
            accent_title_bars: true,
            urgent_popup: Some(ScreenCorner::BottomRight),
            overflow: Overflow::Float,
            minimized_previews: VAlign::Top,
            bar: BarConfig::default(),
            launcher: LauncherConfig::default(),
            wallpaper: WallpaperConfig::default(),
            dock_size: 40,
            dock_extend: false,
            dock_side: DockSide::Bottom,
            dock_visible: DockVisible::Off,
            dock_per_monitor: false,
            dock_pinned_windows: false,
            panels_light_factor: 0.8,
            dock_glass: Glass::default(),
            overview_glass: Glass::default(),
            dock_buttons: Vec::new(),
            binds: Vec::new(),
            mouse_binds: Vec::new(),
            click_binds: Vec::new(),
            // (0 would leave no room for a click with a hand-held mouse.)
            drag_threshold: 5,
            scroll_event_delay: 300,
            rules: Vec::new(),
            exec_once: Vec::new(),
            exec: Vec::new(),
        }
    }
}

impl Config {
    /// Effects of every rule matching `w`, in config order.
    pub fn rules_for(&self, w: &WinInfo) -> Vec<RuleEffect> {
        self.rules
            .iter()
            .filter(|r| r.matches(w))
            .map(|r| r.effect.clone())
            .collect()
    }

    /// Rules that `previous` does not have (added or changed since): a reload applies them to
    /// the windows already open.
    pub fn rules_added_since(&self, previous: &Config) -> Vec<WindowRule> {
        self.rules
            .iter()
            .filter(|r| !previous.rules.contains(r))
            .cloned()
            .collect()
    }
}

pub struct Parsed {
    pub config: Config,
    pub diags: Vec<Diag>,
    /// Every file read (main + `source`d), for hot reload.
    pub files: Vec<PathBuf>,
}

struct AnimEntry {
    on: bool,
    duration_ms: f64,
    curve: String,
    style: Option<String>,
    file: PathBuf,
    line: usize,
}

struct Parser<'a> {
    cfg: Config,
    diags: Vec<Diag>,
    files: Vec<PathBuf>,
    vars: HashMap<String, String>,
    sections: Vec<String>,
    beziers: HashMap<String, CubicBezier>,
    anims: HashMap<String, AnimEntry>,
    animations_enabled: bool,
    /// By [`Panel`].
    glass: [GlassSet; 4],
    read: &'a dyn Fn(&Path) -> std::io::Result<String>,
    file: PathBuf,
    line: usize,
    depth: usize,
    /// A `submenu {` of the menubar is open, its `title = ...` not seen yet.
    submenu_untitled: bool,
}

/// Parse `text` (the content of `path`). `read` loads `source`d files.
pub fn parse(text: &str, path: &Path, read: &dyn Fn(&Path) -> std::io::Result<String>) -> Parsed {
    let mut beziers = HashMap::new();
    beziers.insert("default".to_string(), CubicBezier::DEFAULT);
    beziers.insert("linear".to_string(), CubicBezier::LINEAR);
    let mut p = Parser {
        cfg: Config::default(),
        diags: Vec::new(),
        files: Vec::new(),
        vars: HashMap::new(),
        sections: Vec::new(),
        beziers,
        anims: HashMap::new(),
        animations_enabled: true,
        glass: Default::default(),
        submenu_untitled: false,
        read,
        file: path.to_path_buf(),
        line: 0,
        depth: 0,
    };
    p.parse_text(text, path);
    p.finish();
    Parsed {
        config: p.cfg,
        diags: p.diags,
        files: p.files,
    }
}

fn strip_comment(raw: &str) -> String {
    // `##` is an escaped `#`; a single `#` starts a comment.
    let mut out = String::new();
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c == '#' {
            if it.peek() == Some(&'#') {
                it.next();
                out.push('#');
            } else {
                break;
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `text` (a configuration file) with option `key` (`section:name`) set to `value`, the rest, its
/// comments included, left as it is: in place where it is set last, else at the end of its section,
/// else at the end of the file (also when a file loaded by a later `source` could set it again).
pub fn set_option(text: &str, key: &str, value: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let section = key.split_once(':').map_or("", |(s, _)| s);
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
    let mut sections: Vec<String> = Vec::new();
    // The line that sets the option, and the one that closes its section: the last ones.
    let (mut set, mut end) = (None, None);
    for (i, raw) in lines.iter().enumerate() {
        let line = strip_comment(raw.trim_start_matches('\u{feff}'));
        let line = line.trim();
        if line == "}" {
            if sections.len() == 1 && sections[0] == section {
                end = Some(i);
            }
            sections.pop();
        } else if let Some(name) = line.strip_suffix('{').filter(|n| !n.contains('=')) {
            sections.push(name.trim().to_string());
        } else if let Some((k, _)) = line.split_once('=') {
            sections.push(k.trim().to_string());
            let full = sections.join(":");
            sections.pop();
            if full == key {
                set = Some(i);
            } else if full == "source" {
                (set, end) = (None, None);
            }
        }
    }
    if let Some(i) = set {
        let raw = &lines[i];
        // The value goes from the `=` to the comment, whose column is kept if it can be.
        let start = raw.find('=').map_or(raw.len(), |e| e + 1);
        let old = &raw[start..];
        let lead = old.len() - old.trim_start_matches([' ', '\t']).len();
        let body = old.find('#').unwrap_or(old.trim_end_matches(['\r', '\n']).len());
        let pad = if old[body..].starts_with('#') {
            body.saturating_sub(lead + value.len()).max(1)
        } else {
            0
        };
        lines[i] = format!(
            "{}{value}{}{}",
            &raw[..start + lead.min(body)],
            " ".repeat(pad),
            &old[body..]
        );
    } else if let Some(i) = end {
        let indent = lines[i].len() - lines[i].trim_start().len();
        let name = &key[section.len() + 1..];
        let line = format!("{}    {name} = {value}{eol}", &lines[i][..indent]);
        lines.insert(i, line);
    } else {
        if lines.last().is_some_and(|l| !l.ends_with('\n')) {
            lines.push(eol.to_string());
        }
        lines.push(format!("{key} = {value}{eol}"));
    }
    lines.concat()
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn first_int(v: &str) -> Option<i32> {
    v.split(|c: char| c == ',' || c.is_whitespace())
        .find(|s| !s.is_empty())?
        .parse()
        .ok()
}

const RULE_PREFIXES: [&str; 4] = ["class:", "title:", "wclass:", "floating:"];

/// The animations, each falling back to its parent when not set.
const ANIMATIONS: [&str; 9] = [
    "global",
    "windows",
    "windowsIn",
    "windowsOut",
    "windowsMove",
    "windowsMinimize",
    "windowsCycle",
    "workspaces",
    "wallpaper",
];

fn anim_parent(name: &str) -> Option<&'static str> {
    match name {
        "global" => None,
        "windowsIn" | "windowsOut" | "windowsMove" | "windowsMinimize" | "windowsCycle" => Some("windows"),
        _ => Some("global"),
    }
}

/// Slow at both ends (`smooth` in the default configuration).
const SMOOTH: CubicBezier = CubicBezier::new(0.37, 0.0, 0.63, 1.0);

/// Animation `name` where the configuration gives neither it nor its parents; its style, where it gives
/// none. As in the default configuration.
fn default_anim(name: &str) -> AnimSpec {
    let (duration_ms, curve, popin) = match name {
        "windowsIn" => (410.0, CubicBezier::new(0.23, 1.0, 0.32, 1.0), 0.6),
        "windowsOut" => (149.0, CubicBezier::LINEAR, 0.6),
        "windowsMinimize" => (250.0, SMOOTH, 0.3),
        "wallpaper" => return AnimSpec::new(900.0, SMOOTH),
        _ => return AnimSpec::default(),
    };
    AnimSpec {
        style: AnimStyle::Popin(popin),
        ..AnimSpec::new(duration_ms, curve)
    }
}

/// The integer at the start of `$v`; otherwise the error is reported and the setter returns
/// (the option was recognised).
macro_rules! int {
    ($parser:expr, $key:expr, $v:expr) => {
        match first_int($v) {
            Some(n) => n,
            None => {
                $parser.error(format!("{}: expected a number, got '{}'", $key, $v));
                return true;
            }
        }
    };
}

/// `$v` as a boolean (true / false, yes / no, 1 / 0...); otherwise like [`int`].
macro_rules! boolean {
    ($parser:expr, $key:expr, $v:expr) => {
        match parse_bool($v) {
            Some(b) => b,
            None => {
                $parser.error(format!("{}: expected true/false, got '{}'", $key, $v));
                return true;
            }
        }
    };
}

/// `$v` as a corner of the screen, or none; otherwise like [`int`].
macro_rules! corner {
    ($parser:expr, $key:expr, $v:expr) => {
        match ScreenCorner::parse($v) {
            Some(corner) => corner,
            None => {
                $parser.error(format!(
                    "{}: expected top_left, top_right, bottom_left, bottom_right or none, got '{}'",
                    $key,
                    $v.trim()
                ));
                return true;
            }
        }
    };
}

/// `$v` as a number between 0 and 1; otherwise like [`int`].
macro_rules! fraction {
    ($parser:expr, $key:expr, $v:expr) => {
        match $v.trim().parse() {
            Ok(n) if (0.0..=1.0).contains(&n) => n,
            _ => {
                $parser.error(format!("{}: expected a number between 0 and 1, got '{}'", $key, $v));
                return true;
            }
        }
    };
}

/// The words of a list value (`a b c` or `a, b, c`).
fn words(v: &str) -> impl Iterator<Item = &str> {
    v.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
}

impl Parser<'_> {
    fn error(&mut self, msg: impl Into<String>) {
        self.diags.push(Diag {
            file: self.file.clone(),
            line: self.line,
            msg: msg.into(),
        });
    }

    fn parse_text(&mut self, text: &str, path: &Path) {
        self.files.push(path.to_path_buf());
        let (saved_file, saved_line) = (std::mem::replace(&mut self.file, path.to_path_buf()), self.line);
        // Some editors save UTF-8 with a byte order mark: not part of the first line.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for (i, raw) in text.lines().enumerate() {
            self.line = i + 1;
            self.parse_line(raw);
        }
        // Sections are per file (`source` starts the file it reads with none).
        if !self.sections.is_empty() {
            self.error(format!("missing '}}' to close '{}'", self.sections.join(":")));
            self.sections.clear();
        }
        self.file = saved_file;
        self.line = saved_line;
    }

    fn expand(&mut self, v: &str) -> String {
        let mut out = String::new();
        let mut it = v.char_indices().peekable();
        while let Some((_, c)) = it.next() {
            if c != '$' {
                out.push(c);
                continue;
            }
            let mut name = String::new();
            while let Some(&(_, n)) = it.peek() {
                if n.is_ascii_alphanumeric() || n == '_' {
                    name.push(n);
                    it.next();
                } else {
                    break;
                }
            }
            match self.vars.get(&name) {
                Some(val) => out.push_str(val),
                None => {
                    if !name.is_empty() {
                        self.error(format!("unknown variable ${name}"));
                    }
                    out.push('$');
                    out.push_str(&name);
                }
            }
        }
        out
    }

    fn parse_line(&mut self, raw: &str) {
        let line = strip_comment(raw);
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        if line == "}" {
            match self.sections.pop() {
                None => self.error("unexpected '}'"),
                Some(s) if s == "submenu" && std::mem::take(&mut self.submenu_untitled) => {
                    self.error("submenu: no 'title = ...'")
                }
                Some(_) => {}
            }
            return;
        }
        // A section header has no '=': `exec = cmd {` is a value that happens to end with '{'.
        if let Some(name) = line.strip_suffix('{').filter(|n| !n.contains('=')) {
            let name = name.trim();
            if name.is_empty() {
                self.error(format!("bad section header '{line}'"));
            }
            if name == "submenu" && self.sections.first().is_some_and(|s| s == "menubar") {
                self.submenu_untitled = true;
            }
            self.sections.push(name.to_string());
            return;
        }
        let Some((k, v)) = line.split_once('=') else {
            self.error(format!("expected 'key = value', got '{line}'"));
            return;
        };
        let (k, v) = (k.trim(), v.trim());
        if let Some(var) = k.strip_prefix('$') {
            let val = self.expand(v);
            self.vars.insert(var.to_string(), val);
            return;
        }
        let v = self.expand(v);
        let key = if self.sections.is_empty() {
            k.to_string()
        } else {
            format!("{}:{}", self.sections.join(":"), k)
        };
        self.set(&key, &v);
    }

    /// Apply `key = value` (`key` with its sections, `general:gaps`), or report it.
    fn set(&mut self, key: &str, v: &str) {
        let handled = match key.split_once(':') {
            Some(("general", name)) => self.set_general(key, name, v),
            Some(("decoration", name)) => self.set_decoration(key, name, v),
            Some(("animations", name)) => self.set_animations(key, name, v),
            Some(("dwindle", name)) => self.set_dwindle(key, name, v),
            Some(("wixen", name)) => self.set_wixen(key, name, v),
            Some(("bar", name)) => self.set_bar(key, name, v),
            Some(("launcher", name)) => self.set_launcher(key, name, v),
            Some(("dock", name)) => self.set_dock(key, name, v),
            Some(("overview", name)) => self.set_glass(Panel::Overview, key, name, v),
            Some(("menubar", name)) => self.set_menubar(key, name, v),
            Some(("wallpaper", name)) => self.set_wallpaper(key, name, v),
            Some(_) => false,
            None => self.set_keyword(key, v),
        };
        if !handled {
            self.unknown(key);
        }
    }

    /// `general:...`. Returns false for an option it does not know.
    fn set_general(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "gaps" => {
                let g = int!(self, key, v).clamp(0, 500);
                // Inner on each side of a window: between two of them, the same as to the edge.
                self.cfg.gaps = Gaps { inner: g / 2, outer: g };
            }
            "layout" => match Mode::parse(v.trim()) {
                Some(mode) => self.cfg.layout = mode,
                None => self.error(format!(
                    "{key}: expected dwindle, master, scrolling, focus or floating, got '{v}'"
                )),
            },
            "panels_detached" => self.cfg.panels_detached = boolean!(self, key, v),
            "panels_blur" => self.cfg.bar.panels.blur = boolean!(self, key, v),
            "panels_blur_size" => self.cfg.bar.panels.blur_size = int!(self, key, v).clamp(0, 100),
            "panels_opacity" => self.cfg.bar.panels.opacity = fraction!(self, key, v),
            "panels_light_factor" => self.cfg.panels_light_factor = fraction!(self, key, v),
            // Removed: Windows' border always shows (still accepted, so that older configs load).
            "border" => {}
            "active_border" => self.cfg.active_border_size = int!(self, key, v).clamp(0, 20),
            "active_border_accent" => match v.trim() {
                "dark" => self.cfg.active_border_accent = -1,
                "normal" => self.cfg.active_border_accent = 0,
                "light" => self.cfg.active_border_accent = 1,
                other => self.error(format!("{key}: expected dark, normal or light, got '{other}'")),
            },
            "active_border_glow" => self.cfg.active_border_glow = int!(self, key, v).clamp(0, 60),
            _ => return false,
        }
        true
    }

    /// `decoration:...`.
    fn set_decoration(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "rounding" => {
                self.cfg.corners = Some(match int!(self, key, v) {
                    i32::MIN..=0 => Corners::Square,
                    1..=5 => Corners::Small,
                    _ => Corners::Round,
                });
            }
            "dim_inactive" => self.cfg.dim_inactive = boolean!(self, key, v),
            "dim_strength" => self.cfg.dim_strength = fraction!(self, key, v),
            "dim_blur" => self.cfg.dim_blur = boolean!(self, key, v),
            "dim_blur_size" => self.cfg.dim_blur_size = int!(self, key, v).clamp(0, 100),
            "dim_behind_floating" => self.cfg.dim_behind_floating = boolean!(self, key, v),
            "dim_floating_strength" => self.cfg.dim_floating_strength = fraction!(self, key, v),
            "dim_floating_min_size" => self.cfg.dim_floating_min_size = int!(self, key, v).clamp(0, 100),
            _ => return false,
        }
        true
    }

    /// `animations:...` (the `bezier` and `animation` keywords also work outside the section).
    fn set_animations(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "enabled" => self.animations_enabled = boolean!(self, key, v),
            "resized" => match v.trim() {
                "true_size" => self.cfg.resized_zoom = false,
                "zoom" => self.cfg.resized_zoom = true,
                other => self.error(format!("{key}: expected true_size or zoom, got '{other}'")),
            },
            "resized_hold" => self.cfg.resized_hold = int!(self, key, v).clamp(0, 1000) as u64,
            "bezier" => self.bezier(v),
            "animation" => self.animation(v),
            _ => return false,
        }
        true
    }

    /// `dwindle:...`.
    fn set_dwindle(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "preserve_split" => self.cfg.preserve_split = boolean!(self, key, v),
            "split_width_multiplier" => match v.trim().parse::<f64>() {
                Ok(multiplier) if multiplier > 0.0 && multiplier.is_finite() => {
                    self.cfg.split_width_multiplier = multiplier
                }
                _ => self.error(format!("{key}: expected a positive number, got '{v}'")),
            },
            _ => return false,
        }
        true
    }

    /// `wixen:...`: the options of Wixen-Shell itself.
    fn set_wixen(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "disable_windows_snap" => self.cfg.disable_windows_snap = boolean!(self, key, v),
            "hide_desktop_icons" => self.cfg.hide_desktop_icons = boolean!(self, key, v),
            "language" => match v.trim() {
                "auto" => self.cfg.language = Language::Auto,
                "en" => self.cfg.language = Language::English,
                "fr" => self.cfg.language = Language::French,
                other => self.error(format!("{key}: expected auto, en or fr, got '{other}'")),
            },
            "follow_mouse" => self.cfg.follow_mouse = boolean!(self, key, v),
            "warp_cursor" => self.cfg.warp_cursor = boolean!(self, key, v),
            "update_check" => self.cfg.update_check = boolean!(self, key, v),
            "share" => self.cfg.share = boolean!(self, key, v),
            "share_fps" => self.cfg.share_fps = int!(self, key, v).clamp(1, 30) as u32,
            "breeze_cursor" => self.cfg.breeze_cursor = boolean!(self, key, v),
            "pointer_blur" => self.cfg.pointer_blur = boolean!(self, key, v),
            "pointer_blur_sensitivity" => match v.trim() {
                "low" => self.cfg.pointer_blur_min_path = 1.0,
                "medium" => self.cfg.pointer_blur_min_path = 0.6,
                "high" => self.cfg.pointer_blur_min_path = 0.35,
                other => self.error(format!("{key}: expected low, medium or high, got '{other}'")),
            },
            "breeze_accent_cursor" => self.cfg.breeze_accent_cursor = boolean!(self, key, v),
            "breeze_theme_cursor" => match v.trim() {
                "auto" => self.cfg.breeze_theme_cursor = CursorTheme::Auto,
                "light" => self.cfg.breeze_theme_cursor = CursorTheme::Light,
                "dark" => self.cfg.breeze_theme_cursor = CursorTheme::Dark,
                other => self.error(format!("{key}: expected auto, light or dark, got '{other}'")),
            },
            "focus_on_activate" => self.cfg.focus_on_activate = boolean!(self, key, v),
            "drag_threshold" => self.cfg.drag_threshold = int!(self, key, v).clamp(0, 100),
            "scroll_event_delay" => self.cfg.scroll_event_delay = int!(self, key, v).clamp(0, 2000) as u32,
            "follow_mouse_delay" => self.cfg.follow_mouse_delay_ms = int!(self, key, v).clamp(0, 5000) as u32,
            "follow_mouse_floating" => self.cfg.follow_mouse_floating = boolean!(self, key, v),
            "pin_minimized_follow_monitor" => self.cfg.pin_minimized_follow_monitor = boolean!(self, key, v),
            "disable_windows_focus_tracking" => self.cfg.disable_windows_focus_tracking = boolean!(self, key, v),
            "auto_accent_color" => self.cfg.auto_accent_color = boolean!(self, key, v),
            "accent_title_bars" => self.cfg.accent_title_bars = boolean!(self, key, v),
            // Removed: the taskbar is always hidden (still accepted, so that older configs load).
            "hide_taskbar" | "taskbar_per_workspace" | "taskbar_where_window_open" => {}
            "urgent_popup" => self.cfg.urgent_popup = corner!(self, key, v),
            "overflow" => match v.trim() {
                "float" => self.cfg.overflow = Overflow::Float,
                "workspace" => self.cfg.overflow = Overflow::Workspace,
                other => self.error(format!("{key}: expected float or workspace, got '{other}'")),
            },
            "minimized_previews" => match v.trim() {
                "top" => self.cfg.minimized_previews = VAlign::Top,
                "center" => self.cfg.minimized_previews = VAlign::Center,
                "bottom" => self.cfg.minimized_previews = VAlign::Bottom,
                other => self.error(format!("{key}: expected top, center or bottom, got '{other}'")),
            },
            "drag_size" => {
                let mut sizes = words(v).map(Dim::parse);
                match (sizes.next().flatten(), sizes.next().flatten()) {
                    (Some(w), Some(h)) => self.cfg.drag_size = (w, h),
                    _ => self.error(format!("{key}: expected 'W H' in px or %, got '{v}'")),
                }
            }
            _ => return false,
        }
        true
    }

    /// `bar:...`: the top bar.
    fn set_bar(&mut self, key: &str, name: &str, v: &str) -> bool {
        // `primary { }` / `secondary { }`: their own module lists.
        if let Some((screen @ ("primary" | "secondary"), list)) = name.split_once(':') {
            let Some(i) = ["modules_left", "modules_center", "modules_right"]
                .iter()
                .position(|l| *l == list)
            else {
                return false;
            };
            if let Some(modules) = self.bar_modules(key, v) {
                let lists = if screen == "primary" {
                    &mut self.cfg.bar.primary
                } else {
                    &mut self.cfg.bar.secondary
                };
                lists[i] = Some(modules);
            }
            return true;
        }
        match name {
            "enabled" => self.cfg.bar.enabled = boolean!(self, key, v),
            "animate" => self.cfg.bar.animate = boolean!(self, key, v),
            "joined_panels" => self.cfg.bar.joined_panels = boolean!(self, key, v),
            "height" => self.cfg.bar.height = int!(self, key, v).clamp(16, 120),
            "font" => self.cfg.bar.font = v.trim().to_string(),
            "font_size" => match v.trim().parse::<f32>() {
                Ok(size) if (6.0..=72.0).contains(&size) => self.cfg.bar.font_size = size,
                _ => self.error(format!("{key}: expected a size between 6 and 72, got '{v}'")),
            },
            "time_format" => self.cfg.bar.time_format = v.trim().to_string(),
            "date_format" => self.cfg.bar.date_format = v.trim().to_string(),
            "modules_left" | "modules_center" | "modules_right" => {
                let Some(modules) = self.bar_modules(key, v) else {
                    return true;
                };
                match name {
                    "modules_left" => self.cfg.bar.modules_left = modules,
                    "modules_center" => self.cfg.bar.modules_center = modules,
                    _ => self.cfg.bar.modules_right = modules,
                }
            }
            _ => return self.set_glass(Panel::Bar, key, name, v),
        }
        true
    }

    /// A list of bar modules, or None (reported) with an unknown one.
    fn bar_modules(&mut self, key: &str, v: &str) -> Option<Vec<String>> {
        let modules: Vec<String> = words(v).map(str::to_string).collect();
        if let Some(bad) = modules.iter().find(|m| !BAR_MODULES.contains(&m.as_str())) {
            self.error(format!(
                "{key}: unknown module '{bad}' (available: {})",
                BAR_MODULES.join(", ")
            ));
            return None;
        }
        Some(modules)
    }

    /// `dock:...`.
    fn set_dock(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "size" => self.cfg.dock_size = int!(self, key, v).clamp(16, 128) as u32,
            "position" => match v.trim() {
                "bottom" => self.cfg.dock_side = DockSide::Bottom,
                "left" => self.cfg.dock_side = DockSide::Left,
                "right" => self.cfg.dock_side = DockSide::Right,
                other => self.error(format!("{key}: expected bottom, left or right, got '{other}'")),
            },
            "extend" => self.cfg.dock_extend = boolean!(self, key, v),
            "always_visible" => match v.trim() {
                "off" => self.cfg.dock_visible = DockVisible::Off,
                "primary" => self.cfg.dock_visible = DockVisible::Primary,
                "active" => self.cfg.dock_visible = DockVisible::Active,
                "all" => self.cfg.dock_visible = DockVisible::All,
                other => self.error(format!("{key}: expected off, primary, active or all, got '{other}'")),
            },
            "per_monitor" => self.cfg.dock_per_monitor = boolean!(self, key, v),
            "pinned_windows" => self.cfg.dock_pinned_windows = boolean!(self, key, v),
            "button" => {
                let p: Vec<&str> = v.splitn(4, ',').map(str::trim).collect();
                let button = match p[..] {
                    [label, icon, dispatcher, ..] if !label.is_empty() => MenuIcon::parse(icon).and_then(|icon| {
                        crate::actions::parse(dispatcher, p.get(3).copied().unwrap_or("")).map(|action| DockButton {
                            label: label.to_string(),
                            icon,
                            action,
                        })
                    }),
                    _ => Err(format!("expected 'Label, icon, dispatcher[, args]', got '{v}'")),
                };
                match button {
                    Ok(b) => self.cfg.dock_buttons.push(b),
                    Err(e) => self.error(format!("{key}: {e}")),
                }
            }
            _ => return self.set_glass(Panel::Dock, key, name, v),
        }
        true
    }

    /// `blur`, `blur_size` and `opacity` of the section of one panel. Returns false for another option.
    fn set_glass(&mut self, panel: Panel, key: &str, name: &str, v: &str) -> bool {
        let i = panel as usize;
        match name {
            "blur" => self.glass[i].blur = Some(boolean!(self, key, v)),
            "blur_size" => self.glass[i].blur_size = Some(int!(self, key, v).clamp(0, 100)),
            "opacity" => self.glass[i].opacity = Some(fraction!(self, key, v)),
            _ => return false,
        }
        true
    }

    /// `launcher:...`.
    fn set_launcher(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "max_results" => self.cfg.launcher.max_results = int!(self, key, v).clamp(3, 20) as usize,
            "joined_dock" => self.cfg.launcher.joined_dock = boolean!(self, key, v),
            "files" => {
                let folders = v.split(',').map(str::trim);
                let folders = folders.filter(|f| !f.is_empty() && !f.eq_ignore_ascii_case("none"));
                self.cfg.launcher.files = folders.map(Into::into).collect();
            }
            "entry" => match v.split_once(',') {
                Some((title, command)) if !title.trim().is_empty() && !command.trim().is_empty() => {
                    let entry = (title.trim().to_string(), command.trim().to_string());
                    self.cfg.launcher.entries.push(entry);
                }
                _ => self.error(format!("{key}: expected 'Name, command', got '{v}'")),
            },
            _ => return self.set_glass(Panel::Launcher, key, name, v),
        }
        true
    }

    /// `wallpaper:...`: the Windows Spotlight or GitHub wallpapers.
    fn set_wallpaper(&mut self, key: &str, name: &str, v: &str) -> bool {
        let w = &mut self.cfg.wallpaper;
        match name {
            "enabled" => self.cfg.wallpaper.enabled = boolean!(self, key, v),
            "source" => match v.trim() {
                "spotlight" => (w.favorites_only, w.from_github) = (false, false),
                "github" => (w.favorites_only, w.from_github) = (false, true),
                "favorites" => w.favorites_only = true,
                other => self.error(format!("{key}: expected spotlight, github or favorites, got '{other}'")),
            },
            "github" => {
                let mut repos = Vec::new();
                for r in v
                    .split(',')
                    .map(|r| r.trim().trim_start_matches("https://github.com/").trim_matches('/'))
                {
                    match github_repo(r) {
                        true => repos.push(r.to_string()),
                        false if r.is_empty() => {}
                        false => self.error(format!("{key}: expected owner/repo or owner/repo/folder, got '{r}'")),
                    }
                }
                self.cfg.wallpaper.github = repos;
            }
            "interval" => match WallpaperInterval::parse(v) {
                Some(i) => self.cfg.wallpaper.interval = i,
                None => self.error(format!(
                    "{key}: expected daily, weekly, 1h, 30m or minutes, got '{}'",
                    v.trim()
                )),
            },
            "lock_screen" => self.cfg.wallpaper.lock_screen = boolean!(self, key, v),
            "keep" => self.cfg.wallpaper.keep = int!(self, key, v).clamp(5, 10_000) as usize,
            "min_size" => self.cfg.wallpaper.min_size = int!(self, key, v).clamp(0, 100),
            "preload" => self.cfg.wallpaper.preload = int!(self, key, v).clamp(1, 10) as usize,
            "corner" => self.cfg.wallpaper.corner = corner!(self, key, v),
            _ => return false,
        }
        true
    }

    /// `menubar:...`: `menu = Title` starts a menu, `item = Label, dispatcher[, args]` (or `---`,
    /// a separator) adds to it.
    fn set_menubar(&mut self, key: &str, name: &str, v: &str) -> bool {
        // In `submenu { }` blocks, `depth` deep: their entries go to the submenu.
        let mut name = name;
        let mut depth = 0;
        while let Some(rest) = name.strip_prefix("submenu:") {
            name = rest;
            depth += 1;
        }
        let untitled = depth > 0 && self.submenu_untitled;
        match name {
            "title" if depth == 0 => return false,
            "title" if !untitled => self.error(format!("{key}: a submenu has one title, first")),
            "title" => {
                self.submenu_untitled = false;
                let title = v.trim();
                match Self::menu_items(&mut self.cfg.bar.menus, depth - 1) {
                    _ if title.is_empty() => self.error(format!("{key}: expected a title")),
                    Some(items) => items.push(MenuEntry::Submenu(BarMenu {
                        title: title.to_string(),
                        items: Vec::new(),
                        icon: None,
                    })),
                    None => self.error(format!("{key}: no 'menu = Title' before it")),
                }
            }
            "menu" if depth > 0 => return false,
            _ if untitled => self.error(format!("{key}: no 'title = ...' first")),
            "menu" if v.trim().is_empty() => self.error(format!("{key}: expected a title")),
            "menu" => self.cfg.bar.menus.push(BarMenu {
                title: v.trim().to_string(),
                items: Vec::new(),
                icon: None,
            }),
            "item" => {
                let p: Vec<&str> = v.splitn(3, ',').map(str::trim).collect();
                let item = match p[..] {
                    ["---"] => Ok(MenuEntry::Separator),
                    [label, dispatcher, ..] if !label.is_empty() => {
                        crate::actions::parse(dispatcher, p.get(2).copied().unwrap_or("")).map(|action| {
                            MenuEntry::Item(MenuItem {
                                label: label.to_string(),
                                action,
                                keys: String::new(),
                                icon: None,
                            })
                        })
                    }
                    _ => Err(format!("expected 'Label, dispatcher[, args]' or '---', got '{v}'")),
                };
                match (item, Self::menu_items(&mut self.cfg.bar.menus, depth)) {
                    (Ok(item), Some(items)) => items.push(item),
                    (Ok(_), None) => self.error(format!("{key}: no 'menu = Title' before it")),
                    (Err(e), _) => self.error(format!("{key}: {e}")),
                }
            }
            "folder" => match (v.trim(), Self::menu_items(&mut self.cfg.bar.menus, depth)) {
                ("", _) => self.error(format!("{key}: expected a folder")),
                (path, Some(items)) => items.push(MenuEntry::Folder(MenuFolder {
                    path: path.to_string(),
                    extensions: false,
                    sort: FolderSort::Name,
                    exclude: Vec::new(),
                })),
                (_, None) => self.error(format!("{key}: no 'menu = Title' before it")),
            },
            "extensions" | "sort" | "exclude" => {
                let folder = match Self::menu_items(&mut self.cfg.bar.menus, depth).and_then(|i| i.last_mut()) {
                    Some(MenuEntry::Folder(f)) => f,
                    _ => {
                        self.error(format!("{key}: no 'folder = ...' right before it"));
                        return true;
                    }
                };
                let sort = match v.trim() {
                    "name" => Some(FolderSort::Name),
                    "date" => Some(FolderSort::Date),
                    "type" => Some(FolderSort::Type),
                    _ => None,
                };
                match (name, parse_bool(v), sort) {
                    ("exclude", ..) => folder
                        .exclude
                        .extend(v.split(',').map(str::trim).filter(|p| !p.is_empty()).map(String::from)),
                    ("extensions", Some(b), _) => folder.extensions = b,
                    ("extensions", None, _) => self.error(format!("{key}: expected yes or no, got '{v}'")),
                    (_, _, Some(sort)) => folder.sort = sort,
                    _ => self.error(format!("{key}: expected name, date or type, got '{v}'")),
                }
            }
            // Right under a submenu's title: its own.
            "icon" if depth > 0 && Self::menu_items(&mut self.cfg.bar.menus, depth).is_some_and(|i| i.is_empty()) => {
                let submenu = Self::menu_items(&mut self.cfg.bar.menus, depth - 1).and_then(|i| i.last_mut());
                match (MenuIcon::parse(v), submenu) {
                    (Ok(icon), Some(MenuEntry::Submenu(m))) => m.icon = Some(icon),
                    (Err(e), _) => self.error(format!("{key}: {e}")),
                    _ => {}
                }
            }
            "icon" => {
                let item = Self::menu_items(&mut self.cfg.bar.menus, depth)
                    .and_then(|i| i.last_mut())
                    .and_then(|e| match e {
                        MenuEntry::Item(i) => Some(i),
                        _ => None,
                    });
                match (MenuIcon::parse(v), item) {
                    (Ok(icon), Some(item)) => item.icon = Some(icon),
                    (Ok(_), None) => self.error(format!("{key}: no 'item = ...' (not ---) right before it")),
                    (Err(e), _) => self.error(format!("{key}: {e}")),
                }
            }
            _ => return false,
        }
        true
    }

    /// The entries of the last menu, or `depth` deep of its last submenus.
    fn menu_items(menus: &mut [BarMenu], depth: usize) -> Option<&mut Vec<MenuEntry>> {
        let mut items = &mut menus.last_mut()?.items;
        for _ in 0..depth {
            items = match items.last_mut() {
                Some(MenuEntry::Submenu(m)) => &mut m.items,
                _ => return None,
            };
        }
        Some(items)
    }

    /// Keywords outside any section: `exec`, `source`, window rules, binds...
    fn set_keyword(&mut self, key: &str, v: &str) -> bool {
        match key {
            "bezier" => self.bezier(v),
            "animation" => self.animation(v),
            "exec-once" => self.cfg.exec_once.push(v.to_string()),
            "exec" => self.cfg.exec.push(v.to_string()),
            "source" => self.source(v),
            "windowrule" => self.rule(v),
            "bindm" => self.mouse_bind(v),
            "bindc" => self.click_bind(v),
            k if k.starts_with("bind") => self.bind(k, v),
            _ => return false,
        }
        true
    }

    /// `bindm = MODS, mouse:left, movewindow`: move or resize with the mouse.
    fn mouse_bind(&mut self, v: &str) {
        let parts: Vec<&str> = v.splitn(3, ',').map(str::trim).collect();
        if parts.len() < 3 {
            return self.error("bindm expects 'MODS, mouse:left, movewindow'");
        }
        match parse_mods(parts[0]).and_then(|mods| MouseBind::new(mods, parts[1], parts[2])) {
            Ok(bind) => {
                // A later bind on the same button replaces the earlier one.
                self.cfg
                    .mouse_binds
                    .retain(|b| !(b.mods == bind.mods && b.button == bind.button));
                self.cfg.mouse_binds.push(bind);
            }
            Err(e) => self.error(e),
        }
    }

    /// `bindc = MODS, mouse:left, dispatcher[, args]`: a click (no drag) with modifiers.
    fn click_bind(&mut self, v: &str) {
        let parts: Vec<&str> = v.splitn(4, ',').map(str::trim).collect();
        if parts.len() < 3 {
            return self.error("bindc expects 'MODS, mouse:left, dispatcher[, args]'");
        }
        let args = parts.get(3).copied().unwrap_or("");
        match parse_mods(parts[0]).and_then(|mods| ClickBind::new(mods, parts[1], parts[2], args)) {
            Ok(bind) => {
                // A later bind on the same button replaces the earlier one.
                self.cfg
                    .click_binds
                    .retain(|b| !(b.mods == bind.mods && b.button == bind.button));
                self.cfg.click_binds.push(bind);
            }
            Err(e) => self.error(e),
        }
    }

    /// A key no setter took.
    fn unknown(&mut self, key: &str) {
        const SECTIONS: [&str; 11] = [
            "general",
            "decoration",
            "animations",
            "dwindle",
            "wixen",
            "bar",
            "launcher",
            "dock",
            "overview",
            "menubar",
            "wallpaper",
        ];
        match key.split_once(':') {
            Some((section, _)) if SECTIONS.contains(&section) => self.error(format!("unknown option '{key}'")),
            Some((section, _)) => self.error(format!("unknown section '{section}'")),
            None => self.error(format!("unknown keyword '{key}'")),
        }
    }

    fn bind(&mut self, keyword: &str, v: &str) {
        let flags = &keyword[4..];
        if !flags.chars().all(|c| c == 'e' || c == 'r') {
            return self.error(format!(
                "unknown keyword '{keyword}' (bind, binde, bindr, bindm, bindc)"
            ));
        }
        let p: Vec<&str> = v.splitn(4, ',').map(str::trim).collect();
        if p.len() < 3 {
            return self.error(format!("{keyword} expects 'MODS, KEY, dispatcher[, args]'"));
        }
        let mods = match parse_mods(p[0]) {
            Ok(m) => m,
            Err(e) => return self.error(e),
        };
        match Bind::new(mods, p[1], p[2], p.get(3).copied().unwrap_or("")) {
            Ok(mut b) => {
                b.repeat = flags.contains('e');
                b.release = flags.contains('r');
                if b.release && !b.is_win_tap() {
                    return self.error(format!("{keyword}: release binds only work on the Win key (SUPER_L)"));
                }
                if !b.release && (b.vk == VK_LWIN || b.vk == VK_RWIN) {
                    return self.error(format!(
                        "{keyword}: a bind on the Win key itself must be 'bindr' (fires when Win is released alone)"
                    ));
                }
                // A later bind on the same key replaces the earlier one. A Win tap fires on
                // either Win key, with or without SUPER among its modifiers (see input.rs).
                let others = |x: &Bind| x.mods & !MOD_SUPER;
                let same = |x: &Bind| {
                    if b.is_win_tap() {
                        x.is_win_tap() && others(x) == others(&b)
                    } else {
                        x.mods == b.mods && x.vk == b.vk
                    }
                };
                self.cfg.binds.retain(|x| !same(x));
                self.cfg.binds.push(b);
            }
            Err(e) => self.error(e),
        }
    }

    fn bezier(&mut self, v: &str) {
        let p: Vec<&str> = v.split(',').map(str::trim).collect();
        if p.len() != 5 {
            return self.error("bezier expects 'NAME, X0, Y0, X1, Y1'");
        }
        let n: Result<Vec<f64>, _> = p[1..].iter().map(|s| s.parse::<f64>()).collect();
        match n {
            Ok(n) if n.iter().all(|x| x.is_finite()) => {
                self.beziers
                    .insert(p[0].to_string(), CubicBezier::new(n[0], n[1], n[2], n[3]));
            }
            _ => self.error(format!("bezier '{}': bad numbers", p[0])),
        }
    }

    fn animation(&mut self, v: &str) {
        let p: Vec<&str> = v.split(',').map(str::trim).collect();
        if p.len() < 2 {
            return self.error("animation expects 'NAME, ONOFF, DURATION, CURVE[, STYLE]'");
        }
        // Removed: the border colour no longer changes with the focus (still accepted, so that
        // older configs load).
        if p[0] == "border" {
            return;
        }
        if !ANIMATIONS.contains(&p[0]) {
            return self.error(format!("unknown animation '{}' ({})", p[0], ANIMATIONS.join(", ")));
        }
        let Some(on) = parse_bool(p[1]) else {
            return self.error(format!("animation {}: bad on/off '{}'", p[0], p[1]));
        };
        let duration_ms = match p.get(2) {
            Some(s) => match s.parse::<f64>() {
                Ok(f) if f > 0.0 && f.is_finite() => f,
                _ => return self.error(format!("animation {}: bad duration '{s}' (ms)", p[0])),
            },
            None if !on => 1.0,
            None => return self.error(format!("animation {}: missing duration (ms)", p[0])),
        };
        let curve = p.get(3).map(|s| s.to_string()).unwrap_or_else(|| "default".into());
        let style = p.get(4).map(|s| s.to_string()).filter(|s| !s.is_empty());
        if let Some(s) = &style {
            let ok = match p[0] {
                "workspaces" => s == "slide" || s == "slidevert",
                "wallpaper" => WallpaperEffect::parse(s).is_some(),
                name => name.starts_with("windows") && s.split_whitespace().next() == Some("popin"),
            };
            if !ok {
                return self.error(format!(
                    "animation {}: bad style '{s}' (windows: popin N%, workspaces: slide or slidevert, \
                     wallpaper: grow, wipe, zoom, fade or random)",
                    p[0]
                ));
            }
        }
        let entry = AnimEntry {
            on,
            duration_ms,
            curve,
            style,
            file: self.file.clone(),
            line: self.line,
        };
        self.anims.insert(p[0].to_string(), entry);
    }

    fn source(&mut self, v: &str) {
        if self.depth > 8 {
            return self.error("source nested too deeply");
        }
        let mut path = PathBuf::from(v.trim());
        if let Some(rest) = v.trim().strip_prefix("~/").or_else(|| v.trim().strip_prefix("~\\")) {
            if let Some(home) = std::env::var_os("USERPROFILE") {
                path = PathBuf::from(home).join(rest);
            }
        }
        if path.is_relative() {
            if let Some(dir) = self.file.parent() {
                path = dir.join(path);
            }
        }
        match (self.read)(&path) {
            Ok(text) => {
                self.depth += 1;
                let sections = std::mem::take(&mut self.sections);
                self.parse_text(&text, &path);
                self.sections = sections;
                self.depth -= 1;
            }
            Err(e) => self.error(format!("source {}: {e}", path.display())),
        }
    }

    fn rule(&mut self, v: &str) {
        // Re-join pieces split inside a regex: every matcher starts with a known prefix.
        let mut parts: Vec<String> = Vec::new();
        for (i, piece) in v.split(',').enumerate() {
            let t = piece.trim();
            let lower = t.to_ascii_lowercase();
            let is_matcher = RULE_PREFIXES.iter().any(|p| lower.starts_with(p));
            if i >= 2 && !is_matcher {
                if let Some(last) = parts.last_mut() {
                    last.push(',');
                    last.push_str(piece);
                    continue;
                }
            }
            parts.push(t.to_string());
        }
        if parts.len() < 2 {
            return self.error("windowrule expects 'EFFECT, class:REGEX[, title:REGEX ...]'");
        }
        let effect = match self.rule_effect(&parts[0]) {
            Some(e) => e,
            None => return,
        };
        let mut matchers = Vec::new();
        for m in &parts[1..] {
            let m = m.trim();
            let (field, pat) = match m.split_once(':') {
                Some((f, p)) if RULE_PREFIXES.contains(&format!("{}:", f.to_ascii_lowercase()).as_str()) => {
                    (f.to_ascii_lowercase(), p.trim())
                }
                _ => return self.error(format!("windowrule: unknown matcher '{m}'")),
            };
            // An empty pattern (`float,`, `class:`) would match every window.
            if pat.is_empty() {
                return self.error(format!("windowrule: empty matcher '{m}'"));
            }
            if field == "floating" {
                match parse_bool(pat) {
                    Some(b) => matchers.push(Matcher::Floating(b)),
                    None => return self.error(format!("windowrule: floating expects 0/1, got '{pat}'")),
                }
                continue;
            }
            let re = match Regex::new(pat) {
                Ok(r) => r,
                Err(e) => return self.error(format!("windowrule: bad regex '{pat}': {e}")),
            };
            matchers.push(match field.as_str() {
                "class" => Matcher::Class(re),
                "title" => Matcher::Title(re),
                _ => Matcher::WClass(re),
            });
        }
        self.cfg.rules.push(WindowRule { effect, matchers });
    }

    fn rule_effect(&mut self, e: &str) -> Option<RuleEffect> {
        let w: Vec<&str> = e.split_whitespace().collect();
        let bad = |s: &mut Self| {
            s.error(format!("windowrule: bad effect '{e}'"));
            None
        };
        let effect = match w.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("float") => RuleEffect::Float,
            Some("tile") => RuleEffect::Tile,
            Some("center") => RuleEffect::Center,
            Some("fullscreen") => RuleEffect::Fullscreen,
            Some("focus") => RuleEffect::Focus,
            Some("pin") => RuleEffect::Pin,
            Some("maximize") => RuleEffect::Maximize,
            Some(k @ ("size" | "move")) => match (
                w.get(1).and_then(|s| Dim::parse(s)),
                w.get(2).and_then(|s| Dim::parse(s)),
            ) {
                (Some(a), Some(b)) if k == "size" => RuleEffect::Size(a, b),
                (Some(a), Some(b)) => RuleEffect::Move(a, b),
                _ => return bad(self),
            },
            Some(_) => return bad(self),
            None => return bad(self),
        };
        // Words left over (`float pin`: one effect per rule) would be dropped unseen.
        let used = match effect {
            RuleEffect::Size(..) | RuleEffect::Move(..) => 3,
            _ => 1,
        };
        if w.len() > used {
            self.error(format!(
                "windowrule: '{}' left over in '{e}' (one effect per rule)",
                w[used..].join(" ")
            ));
            return None;
        }
        Some(effect)
    }

    fn resolve_anim(&self, name: &str) -> Option<&AnimEntry> {
        let mut n = name;
        loop {
            if let Some(e) = self.anims.get(n) {
                return Some(e);
            }
            n = anim_parent(n)?;
        }
    }

    fn anim_spec(&mut self, name: &str) -> AnimSpec {
        let Some(e) = self.resolve_anim(name) else {
            return AnimSpec {
                enabled: self.animations_enabled,
                ..default_anim(name)
            };
        };
        let (on, duration_ms, curve_name, style, file, line) = (
            e.on,
            e.duration_ms,
            e.curve.clone(),
            e.style.clone(),
            e.file.clone(),
            e.line,
        );
        let curve = match self.beziers.get(&curve_name) {
            Some(c) => *c,
            None => {
                self.diags.push(Diag {
                    file,
                    line,
                    msg: format!("animation uses unknown bezier '{curve_name}'"),
                });
                CubicBezier::DEFAULT
            }
        };
        let mut spec = AnimSpec::new(duration_ms, curve);
        spec.enabled = self.animations_enabled && on;
        spec.style = default_anim(name).style;
        if let Some(s) = style {
            let mut it = s.split_whitespace();
            if it.next() == Some("popin") {
                let pct = it.next().and_then(|p| p.trim_end_matches('%').parse::<f64>().ok());
                if let Some(pct) = pct.filter(|p| p.is_finite()) {
                    spec.style = AnimStyle::Popin(pct / 100.0);
                }
            }
        }
        spec
    }

    fn finish(&mut self) {
        self.cfg.bar.animate &= self.animations_enabled;
        // The panels' margins come from the gaps; attached, the dock takes the whole width.
        let g = self.cfg.gaps;
        self.cfg.bar.margin = if self.cfg.panels_detached {
            (g.inner, g.outer)
        } else {
            (0, 0)
        };
        self.cfg.dock_extend |= !self.cfg.panels_detached;
        let glass = |panel: Panel| self.glass[panel as usize].over(self.cfg.bar.panels);
        self.cfg.overview_glass = glass(Panel::Overview);
        self.cfg.dock_glass = glass(Panel::Dock);
        self.cfg.launcher.glass = glass(Panel::Launcher);
        self.cfg.bar.glass = glass(Panel::Bar);
        // Each menu item shows the key doing the same (once every bind is known: later ones
        // replace earlier ones); a wheel bind is not a key to show.
        fn show_keys(entries: &mut [MenuEntry], binds: &[Bind]) {
            for entry in entries {
                match entry {
                    MenuEntry::Item(item) => {
                        if let Some(b) = binds
                            .iter()
                            .find(|b| b.action == item.action && b.vk != VK_WHEEL_DOWN && b.vk != VK_WHEEL_UP)
                        {
                            item.keys.clone_from(&b.keys);
                        }
                    }
                    MenuEntry::Submenu(m) => show_keys(&mut m.items, binds),
                    _ => {}
                }
            }
        }
        for menu in &mut self.cfg.bar.menus {
            show_keys(&mut menu.items, &self.cfg.binds);
        }
        self.cfg.move_anim = self.anim_spec("windowsMove");
        self.cfg.open_anim = self.anim_spec("windowsIn");
        self.cfg.close_anim = self.anim_spec("windowsOut");
        (self.cfg.minimize_anim, self.cfg.restore_anim) = if self.anims.contains_key("windowsMinimize") {
            let spec = self.anim_spec("windowsMinimize");
            (spec, spec)
        } else {
            // Not set: off where the closing, or the opening, is.
            let on_as = |other: AnimSpec| AnimSpec {
                enabled: other.enabled,
                ..default_anim("windowsMinimize")
            };
            (on_as(self.cfg.close_anim), on_as(self.cfg.open_anim))
        };
        // Not set: windowsMove a bit longer, slow at both ends (the cards turn back without a
        // jolt; curves such as easeOutQuint start at full speed).
        self.cfg.cycle_anim = if self.anims.contains_key("windowsCycle") {
            self.anim_spec("windowsCycle")
        } else {
            AnimSpec {
                duration_ms: self.cfg.move_anim.duration_ms * 1.2,
                curve: SMOOTH,
                ..self.cfg.move_anim
            }
        };
        self.cfg.ws_anim = self.anim_spec("workspaces");
        let style = self.resolve_anim("workspaces").and_then(|e| e.style.clone());
        let ws_on = self.cfg.ws_anim.enabled;
        self.cfg.ws_style = match style.as_deref() {
            _ if !ws_on => WsAnimStyle::None,
            Some("slidevert") => WsAnimStyle::SlideVert,
            _ => WsAnimStyle::Slide,
        };
        // Not set: on where `global` is, but with its own duration and curve.
        let anim = self.anim_spec("wallpaper");
        let style = self.anims.get("wallpaper").map(|e| e.style.as_deref());
        self.cfg.wallpaper.effect = style
            .flatten()
            .and_then(WallpaperEffect::parse)
            .unwrap_or(WallpaperEffect::Grow);
        self.cfg.wallpaper.anim = match style {
            Some(_) => anim,
            None => AnimSpec {
                enabled: anim.enabled,
                ..default_anim("wallpaper")
            },
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{Action, WsTarget};
    use crate::keys::{MouseAction, MOD_SHIFT};

    fn p(text: &str) -> Parsed {
        parse(text, Path::new("test.conf"), &|_| {
            Err(std::io::Error::other("no files"))
        })
    }

    #[test]
    fn menu_item_icons() {
        let r = p(
            "menubar {\n menu = M\n icon = E713\n item = A, exit\n icon = E713\n item = B, exit\n \
                   icon = %SystemRoot%\\x.ico\n item = C, exit\n icon = D800\n item = ---\n icon = E713\n}\n",
        );
        let items = &r.config.bar.menus[0].items;
        assert_eq!(items[0].item().unwrap().icon, Some(MenuIcon::Glyph('\u{E713}')));
        assert_eq!(
            items[1].item().unwrap().icon,
            Some(MenuIcon::File(r"%SystemRoot%\x.ico".into()))
        );
        // A surrogate is no character; an icon needs an item right before it.
        assert_eq!(items[2].item().unwrap().icon, None);
        assert_eq!(r.diags.len(), 3, "{:?}", r.diags);
        assert!(r.diags[0].msg.contains("no 'item"));
        assert!(r.diags[1].msg.contains("not a character"));
        assert!(r.diags[2].msg.contains("no 'item"));
    }

    #[test]
    fn menu_submenus() {
        let r = p("bind = SUPER, Q, killactive\nmenubar {\n menu = M\n item = A, exit\n submenu {\n  title = S\n  \
                   icon = E968\n  item = Close, killactive\n  icon = E713\n  submenu {\n   title = T\n   folder = C:\\\n   sort = date\n  }\n  \
                   item = ---\n }\n item = B, exit\n submenu {\n  item = Lost, exit\n }\n submenu {\n }\n \
                   submenu {\n  title = U\n  title = V\n }\n}\n");
        let items = &r.config.bar.menus[0].items;
        assert_eq!(items.len(), 4, "{items:?}");
        assert_eq!(items[2].item().unwrap().label, "B");
        let MenuEntry::Submenu(s) = &items[1] else { panic!() };
        assert_eq!((s.title.as_str(), s.items.len()), ("S", 3));
        assert_eq!(s.icon, Some(MenuIcon::Glyph('\u{E968}')));
        // Its items show their keys and take their icons.
        let close = s.items[0].item().unwrap();
        assert_eq!(
            (close.keys.as_str(), &close.icon),
            ("Win+Q", &Some(MenuIcon::Glyph('\u{E713}')))
        );
        let MenuEntry::Submenu(t) = &s.items[1] else { panic!() };
        let [MenuEntry::Folder(f)] = &t.items[..] else { panic!() };
        assert_eq!(f.sort, FolderSort::Date);
        assert_eq!(s.items[2], MenuEntry::Separator);
        let MenuEntry::Submenu(u) = &items[3] else { panic!() };
        assert_eq!(u.title, "U");
        assert_eq!(r.diags.len(), 4, "{:?}", r.diags);
        assert!(r.diags[0].msg.contains("no 'title"));
        assert!(r.diags[1].msg.contains("submenu: no 'title"));
        assert!(r.diags[2].msg.contains("submenu: no 'title"));
        assert!(r.diags[3].msg.contains("one title"));
    }

    #[test]
    fn menu_folders() {
        let r = p(
            "menubar {\n extensions = yes\n menu = M\n folder = %USERPROFILE%\\Scripts\n extensions = yes\n \
                   sort = date\n folder = C:\\Tools\n sort = type\n item = A, exit\n extensions = no\n folder =\n \
                   folder = D:\\\n extensions = maybe\n sort = size\n exclude = *.ps1, ~*\n exclude = Old\n}\n",
        );
        let folder = |path: &str, extensions, sort| {
            MenuEntry::Folder(MenuFolder {
                path: path.into(),
                extensions,
                sort,
                exclude: Vec::new(),
            })
        };
        let items = &r.config.bar.menus[0].items;
        assert_eq!(items[0], folder(r"%USERPROFILE%\Scripts", true, FolderSort::Date));
        assert_eq!(items[1], folder(r"C:\Tools", false, FolderSort::Type));
        let MenuEntry::Folder(d) = &items[3] else { panic!() };
        assert_eq!((d.path.as_str(), d.sort), (r"D:\", FolderSort::Name));
        assert_eq!(d.exclude, ["*.ps1", "~*", "Old"]);
        assert_eq!(items.len(), 4);
        // extensions and sort need a folder right before them.
        assert_eq!(r.diags.len(), 5, "{:?}", r.diags);
        assert!(r.diags[0].msg.contains("no 'folder"));
        assert!(r.diags[1].msg.contains("no 'folder"));
        assert!(r.diags[2].msg.contains("expected a folder"));
        assert!(r.diags[3].msg.contains("yes or no"));
        assert!(r.diags[4].msg.contains("name, date or type"));
    }

    #[test]
    fn panels_joined_to_the_bar() {
        assert!(p("").config.bar.joined_panels);
        let r = p("bar:joined_panels = false\n");
        assert!(!r.config.bar.joined_panels && r.diags.is_empty(), "{:?}", r.diags);
    }

    #[test]
    fn launcher_files() {
        assert_eq!(p("").config.launcher.files, ["~"]);
        let r = p("launcher {\n files = ~ , D:\\My projects\n}\n");
        assert_eq!(r.config.launcher.files, ["~", "D:\\My projects"]);
        assert!(r.diags.is_empty(), "{:?}", r.diags);
        assert!(p("launcher:files = none\n").config.launcher.files.is_empty());
    }

    #[test]
    fn launcher_joined_to_the_dock() {
        assert!(p("").config.launcher.joined_dock);
        let r = p("launcher:joined_dock = false\n");
        assert!(!r.config.launcher.joined_dock && r.diags.is_empty(), "{:?}", r.diags);
    }

    #[test]
    fn behind_floating() {
        let r = p("decoration {\n dim_behind_floating = false\n dim_floating_min_size = 40\n dim_floating_strength = 0.6\n}\n");
        assert!(!r.config.dim_behind_floating);
        assert_eq!(r.config.dim_floating_min_size, 40);
        // (Its own strength: that of `dim_inactive` stays as it is.)
        assert_eq!(r.config.dim_floating_strength, 0.6);
        assert_eq!(r.config.dim_strength, Config::default().dim_strength);
        assert!(r.diags.is_empty(), "{:?}", r.diags);
    }

    #[test]
    fn the_default_config_in_french() {
        let actions = |c: &Config| -> Vec<Option<Action>> {
            c.bar
                .menus
                .iter()
                .flat_map(|m| &m.items)
                .map(|i| i.item().map(|i| i.action.clone()))
                .collect()
        };
        let en = p(&default_config(false, true));
        let fr = p(&default_config(true, true));
        assert!(
            en.diags.is_empty() && fr.diags.is_empty(),
            "{:?} {:?}",
            en.diags,
            fr.diags
        );
        assert_eq!(
            (en.config.language, fr.config.language),
            (Language::English, Language::French)
        );
        assert_eq!(p(&default_config(true, false)).config.language, Language::Auto);
        // The same entries, in the same order, under other words.
        assert_eq!(actions(&en.config), actions(&fr.config));
        assert_ne!(en.config.bar.menus[0].title, fr.config.bar.menus[0].title);
    }

    #[test]
    fn menubar_menus_items_and_their_keys() {
        let r = p("bind = SUPER, Q, killactive\nbind = SUPER, mouse_down, workspace, +1\n\
                   bind = SUPER, pagedown, workspace, +1\nmenubar {\n item = Orphan, exit\n menu = Window\n \
                   item = Close, killactive\n item = ---\n item = Next, workspace, +1\n item = Run, exec, a, b\n \
                   item = Bad, nope\n}\n");
        let menus = &r.config.bar.menus;
        assert_eq!(menus.len(), 1);
        assert_eq!(menus[0].title, "Window");
        let items = &menus[0].items;
        assert_eq!(items.len(), 4);
        let item = |i: usize| items[i].item().unwrap();
        assert_eq!(
            (item(0).label.as_str(), &item(0).action, item(0).keys.as_str()),
            ("Close", &Action::KillActive, "Win+Q")
        );
        assert_eq!(items[1], MenuEntry::Separator);
        // The wheel bind comes first but is not shown.
        assert_eq!(item(2).keys, "Win+PgDn");
        assert_eq!(
            (&item(3).action, item(3).keys.as_str()),
            (&Action::Exec("a, b".into()), "")
        );
        assert_eq!(r.diags.len(), 2, "{:?}", r.diags);
        assert!(r.diags[0].msg.contains("no 'menu"));
        // Shown by the first section with the `menus` module, none without it.
        assert_eq!(r.config.bar.menus_section(true), None);
        let mut bar = r.config.bar.clone();
        bar.modules_right.push("menus".into());
        assert_eq!(bar.menus_section(true), Some(2));
        bar.modules_center.push("menus".into());
        assert_eq!(bar.menus_section(true), Some(1));
        bar.secondary[0] = Some(vec!["menus".into()]);
        assert_eq!(bar.menus_section(false), Some(0));
        bar.menus.clear();
        assert_eq!(bar.menus_section(true), None);
    }

    #[test]
    fn bar_modules_per_monitor() {
        // Without blocks, every bar has the same modules.
        let bar = p("bar:modules_left = workspaces tray\n").config.bar;
        assert_eq!(bar.modules(true), bar.modules(false));
        // Their lists replace the ones of `bar`; the rest is kept.
        let r = p("bar {\n modules_right = cpu\n primary {\n modules_left = title\n }\n secondary {\n modules_right = volume\n modules_center = nope\n }\n}\n");
        let bar = &r.config.bar;
        assert_eq!(r.diags.len(), 1, "{:?}", r.diags);
        assert_eq!(bar.modules(true), [vec!["title"], vec!["clock", "date"], vec!["cpu"]]);
        assert_eq!(bar.modules(false)[2], ["volume"]);
        assert!(bar.uses("volume") && bar.uses("title") && !bar.uses("ram"));
        // `media` follows the focus when both the main monitor and the others have it.
        assert!(!bar.media_follows_focus());
        let media = |v: &str| {
            p(&format!(
                "bar {{\n modules_left = media\n modules_right = cpu\n {v}\n}}\n"
            ))
            .config
            .bar
        };
        assert!(media("").media_follows_focus());
        assert!(!media("secondary {\n modules_left = clock\n }").media_follows_focus());
        assert!(!media("primary {\n modules_left = clock\n }").media_follows_focus());
        assert_eq!(p("bar:secondary:modules_top = clock\n").diags.len(), 1);
        // The dashboard comes out of the section with its module, if any.
        let r = p("bar {\n modules_center = clock dashboard\n secondary {\n modules_center = clock\n }\n}\n");
        assert!(r.diags.is_empty(), "{:?}", r.diags);
        assert_eq!(r.config.bar.dashboard_section(true), Some(1));
        assert_eq!(r.config.bar.dashboard_section(false), None);
    }

    #[test]
    fn wallpaper_section() {
        let r = p("wallpaper {\n enabled = true\n source = favorites\n interval = 0\n keep = 1\n}\n");
        let w = &r.config.wallpaper;
        assert!(r.diags.is_empty() && w.enabled && w.favorites_only && w.keep == 5);
        assert_eq!(w.interval, WallpaperInterval::Minutes(0));
        let interval = |v: &str| p(&format!("wallpaper:interval = {v}\n")).config.wallpaper.interval;
        assert_eq!(interval("daily"), WallpaperInterval::Daily);
        assert_eq!(interval("Weekly"), WallpaperInterval::Weekly);
        assert_eq!(interval("1h"), WallpaperInterval::Minutes(60));
        assert_eq!(interval("2 h"), WallpaperInterval::Minutes(120));
        assert_eq!(interval("45m"), WallpaperInterval::Minutes(45));
        assert_eq!(interval("90"), WallpaperInterval::Minutes(90));
        assert_eq!(interval("1000h"), WallpaperInterval::Minutes(7 * 24 * 60));
        let r = p("wallpaper {\n source = github\n github = dharmx/walls/nature, https://github.com/a-b/c.d/ , x, o/r/../x\n}\n");
        let w = &r.config.wallpaper;
        assert!(w.from_github && !w.favorites_only && r.diags.len() == 2);
        assert_eq!(w.github, ["dharmx/walls/nature", "a-b/c.d"]);
        assert_eq!(p("wallpaper:interval = monthly\n").diags.len(), 1);
        assert!(w.lock_screen && w.min_size == 75 && w.preload == 4);
        assert_eq!(w.corner, Some(ScreenCorner::BottomRight));
        let r = p("wallpaper {\n corner = top_left\n corner = middle\n}\n");
        assert_eq!(
            (r.config.wallpaper.corner, r.diags.len()),
            (Some(ScreenCorner::TopLeft), 1)
        );
        assert_eq!(p("wallpaper:corner = none\n").config.wallpaper.corner, None);
        assert_eq!(p("wallpaper:preload = 0\n").config.wallpaper.preload, 1);
        assert_eq!(p("wallpaper:min_size = 120\n").config.wallpaper.min_size, 100);
        assert_eq!(p("wallpaper:source = bing\nwallpaper:nope = 1\n").diags.len(), 2);
        assert_eq!(
            p("bar:modules_right = wallpaper\n").config.bar.modules_right,
            ["wallpaper"]
        );
    }

    #[test]
    fn wallpaper_animation() {
        let of = |text: &str| {
            let r = p(text);
            assert!(r.diags.is_empty(), "{:?}", r.diags);
            (r.config.wallpaper.anim, r.config.wallpaper.effect)
        };
        let own = default_anim("wallpaper");
        // Not set, it does not take the duration of `global`, but is off with it.
        assert_eq!(of("animation = global, 1, 300, linear\n"), (own, WallpaperEffect::Grow));
        assert!(!of("animation = global, 0\n").0.enabled && !of("animations:enabled = false\n").0.enabled);
        let (anim, effect) = of("animation = wallpaper, 1, 1200, linear, wipe\n");
        assert_eq!(
            (anim.duration_ms, anim.curve, effect),
            (1200.0, CubicBezier::LINEAR, WallpaperEffect::Wipe)
        );
        assert_eq!(of("animation = wallpaper, 1, 700, linear\n").1, WallpaperEffect::Grow);
        assert_eq!(p("animation = wallpaper, 1, 700, linear, popin 60%\n").diags.len(), 1);
    }

    #[test]
    fn panels_take_the_general_background_unless_given_theirs() {
        let of = |c: &Config| [c.overview_glass, c.dock_glass, c.bar.glass, c.launcher.glass];
        let base = p("").config;
        assert_eq!((base.bar.panels, of(&base)), (Glass::default(), [Glass::default(); 4]));
        // (Whatever the order: the general ones come last here.)
        let r = p(
            "dock:blur = false\nbar:opacity = 1\nlauncher:blur_size = 12\noverview {\n opacity = 0.2\n}\n\
             general {\n panels_opacity = 0.7\n panels_blur_size = 400\n}\n",
        );
        assert!(r.diags.is_empty(), "{:?}", r.diags);
        let general = Glass {
            blur: true,
            blur_size: 100,
            opacity: 0.7,
        };
        assert_eq!(r.config.bar.panels, general);
        assert_eq!(
            of(&r.config),
            [
                Glass {
                    opacity: 0.2,
                    ..general
                },
                Glass { blur: false, ..general },
                Glass {
                    opacity: 1.0,
                    ..general
                },
                Glass {
                    blur_size: 12,
                    ..general
                },
            ]
        );
        for bad in ["1.2", "-0.1", "nan", "50%"] {
            let r = p(&format!("dock:opacity = {bad}\n"));
            assert_eq!(
                (r.diags.len(), r.config.dock_glass.opacity),
                (1, Glass::default().opacity),
                "{bad}"
            );
        }
        assert_eq!(p("overview:size = 3\nbar:blurs = true\n").diags.len(), 2);
        let dim = p("decoration {\n dim_blur = false\n dim_blur_size = 20\n}\n").config;
        assert_eq!((base.dim_blur, dim.dim_blur, dim.dim_blur_size), (true, false, 20));
    }

    #[test]
    fn panels_take_their_margins_from_the_gaps() {
        let detached = p("general:gaps = 12\n").config;
        assert_eq!(detached.gaps, Gaps { inner: 6, outer: 12 });
        assert_eq!(detached.bar.margin, (6, 12));
        assert!(!detached.dock_extend);
        assert!(p("dock:extend = true\n").config.dock_extend);
        // Attached: no margin, and the dock always takes the whole width.
        let attached = p("general:panels_detached = false\ndock:extend = false\n").config;
        assert_eq!(attached.bar.margin, (0, 0));
        assert!(attached.dock_extend);
        let dock = p("dock {\n always_visible = all\n per_monitor = true\n pinned_windows = true\n}\n");
        assert_eq!(
            (dock.config.dock_visible, dock.config.dock_per_monitor),
            (DockVisible::All, true)
        );
        assert!(dock.config.dock_pinned_windows && !p("").config.dock_pinned_windows);
        let b = p("dock {\n button = Workspaces, E7C4, overview\n button = Term, C:\\t.exe, exec, wt.exe -w 0\n button = Bad, E7C4\n}\n");
        assert_eq!(b.config.dock_buttons.len(), 2);
        assert_eq!(b.config.dock_buttons[0].icon, MenuIcon::Glyph('\u{E7C4}'));
        assert_eq!(b.config.dock_buttons[1].icon, MenuIcon::File("C:\\t.exe".into()));
        assert_eq!(b.diags.len(), 1);
        assert_eq!(p("dock:always_visible = yes\n").diags.len(), 1);
        assert_eq!(
            p("dock:always_visible = active\n").config.dock_visible,
            DockVisible::Active
        );
        assert_eq!(p("").config.dock_side, DockSide::Bottom);
        assert_eq!(p("dock:position = left\n").config.dock_side, DockSide::Left);
        assert_eq!(p("dock:position = top\n").diags.len(), 1);
        // Removed options.
        assert_eq!(
            p("bar:margin = 6 10\ngeneral:gaps_in = 5\ngeneral:gaps_out = 10\n")
                .diags
                .len(),
            3
        );
    }

    #[test]
    fn win_tap_and_launcher() {
        let r = p("bindr = SUPER, SUPER_L, launcher\nlauncher {\n entry = Code, code C:\\x\n max_results = 5\n}\n");
        assert!(
            r.diags.is_empty(),
            "{:?}",
            r.diags.iter().map(|d| d.to_string()).collect::<Vec<_>>()
        );
        let b = &r.config.binds[0];
        assert!(b.is_win_tap());
        assert_eq!(b.action, Action::Launcher(String::new()));
        assert_eq!(
            r.config.launcher.entries,
            vec![("Code".to_string(), "code C:\\x".to_string())]
        );
        assert_eq!(r.config.launcher.max_results, 5);
        assert_eq!(p("dock {\n size = 56\n}").config.dock_size, 56);
        assert_eq!(p("dock {\n size = 4\n}").config.dock_size, 16);
        assert_eq!(
            p("wixen {\n urgent_popup = top_left\n}").config.urgent_popup,
            Some(ScreenCorner::TopLeft)
        );
        assert_eq!(p("wixen {\n urgent_popup = none\n}").config.urgent_popup, None);
        assert_eq!(
            p("wixen {\n overflow = workspace\n}").config.overflow,
            Overflow::Workspace
        );
        assert_eq!(p("wixen {\n overflow = minimize\n}").diags.len(), 1);
        assert_eq!(p("general {\n layout = master\n}").config.layout, Mode::Master);
        assert_eq!(p("general {\n layout = spiral\n}").diags.len(), 1);
        assert_eq!(p("wixen {\n urgent_popup = middle\n}").diags.len(), 1);
        assert_eq!(r.config.minimized_previews, VAlign::Top);
        assert_eq!(
            p("wixen {\n minimized_previews = bottom\n}").config.minimized_previews,
            VAlign::Bottom
        );
        assert_eq!(p("wixen {\n minimized_previews = left\n}").diags.len(), 1);
        assert!(r.config.pointer_blur);
        assert!(!p("wixen {\n pointer_blur = false\n}").config.pointer_blur);
        assert_eq!(r.config.pointer_blur_min_path, 0.6);
        assert_eq!(
            p("wixen {\n pointer_blur_sensitivity = high\n}")
                .config
                .pointer_blur_min_path,
            0.35
        );
        assert_eq!(p("wixen {\n pointer_blur_sensitivity = max\n}").diags.len(), 1);
        assert!(r.config.warp_cursor);
        assert_eq!(r.config.active_border_size, 3);
        assert!(p("general:border = false").diags.is_empty());
        assert_eq!(p("general:active_border = 99").config.active_border_size, 20);
        assert_eq!(p("general:active_border_accent = light").config.active_border_accent, 1);
        assert_eq!(p("general:active_border_accent = bright").diags.len(), 1);
        assert_eq!(r.config.active_border_glow, 0);
        assert_eq!(p("general:active_border_glow = 99").config.active_border_glow, 60);
        assert!(!p("wixen {\n warp_cursor = false\n}\n").config.warp_cursor);
        assert!(r.config.update_check);
        assert!(!p("wixen {\n update_check = false\n}\n").config.update_check);
        assert!(r.config.share);
        assert!(!p("wixen {\n share = false\n}\n").config.share);
        assert_eq!(r.config.share_fps, 15);
        assert_eq!(p("wixen {\n share_fps = 20\n}\n").config.share_fps, 20);
        assert_eq!(p("wixen {\n share_fps = 0\n}\n").config.share_fps, 1);
        assert_eq!(p("wixen {\n share_fps = fast\n}\n").diags.len(), 1);
        let c = p("wixen {\n breeze_cursor = true\n breeze_theme_cursor = light\n}\n").config;
        assert!(c.breeze_cursor && c.breeze_accent_cursor);
        assert_eq!(c.breeze_theme_cursor, CursorTheme::Light);
        // The removed taskbar options still load.
        let old = p("wixen {\n hide_taskbar = false\n auto_accent_color = false\n}\n");
        assert!(old.diags.is_empty() && !old.config.auto_accent_color && old.config.accent_title_bars);
        assert_eq!(p("wixen:breeze_theme_cursor = grey\n").diags.len(), 1);
        // On the Win key, only a release bind makes sense; elsewhere, no release bind.
        assert_eq!(p("bind = SUPER, SUPER_L, launcher").diags.len(), 1);
        assert_eq!(p("bindr = SUPER, Q, killactive").diags.len(), 1);
        assert_eq!(p("bindl = SUPER, Q, killactive").diags.len(), 1);
    }

    #[test]
    fn unclosed_section_in_a_sourced_file_is_reported() {
        let r = parse(
            "source = extra.conf\ngeneral:gaps = 4\n",
            Path::new("main.conf"),
            &|_| Ok("general {\n panels_detached = false\n".to_string()),
        );
        assert_eq!(r.diags.len(), 1);
        assert_eq!(r.diags[0].file, Path::new("extra.conf"));
        // The including file goes on outside any section.
        assert_eq!((r.config.panels_detached, r.config.gaps.outer), (false, 4));
    }

    #[test]
    fn a_value_ending_with_a_brace_opens_no_section() {
        let r = p("exec-once = foo {\ngeneral {\n gaps = 7\n}\n");
        assert!(r.diags.is_empty());
        assert_eq!(r.config.exec_once, vec!["foo {".to_string()]);
        assert_eq!(r.config.gaps.outer, 7);
    }

    #[test]
    fn later_binds_replace_earlier_ones() {
        let m = p("bindm = SUPER, mouse:left, movewindow\nbindm = SUPER, mouse:left, resizewindow");
        assert_eq!(m.config.mouse_binds.len(), 1);
        assert_eq!(m.config.mouse_binds[0].action, MouseAction::Resize);
        // Win taps: SUPER among the modifiers or not, left or right Win, it is the same tap.
        let t = p("bindr = SUPER, SUPER_L, launcher\nbindr = , SUPER_R, overview");
        assert_eq!(t.config.binds.len(), 1);
        assert_eq!(t.config.binds[0].action, Action::Overview);
    }

    #[test]
    fn infinite_numbers_are_refused() {
        for line in [
            "animation = windows, 1, inf, default",
            "bezier = b, 0, NaN, 1, 1",
            "dwindle:split_width_multiplier = inf",
        ] {
            assert_eq!(p(line).diags.len(), 1, "{line}");
        }
        assert!(Dim::parse("inf%").is_none());
        let popin = p("animation = windowsIn, 1, 400, default, popin inf%");
        assert_eq!(popin.config.open_anim.style, crate::anim::AnimStyle::Popin(0.6));
    }

    #[test]
    fn windows_are_animated_the_same_without_a_configuration_as_with_the_default_one() {
        let of = |c: Config| (c.open_anim, c.close_anim, c.minimize_anim, c.restore_anim);
        assert_eq!(of(p("").config), of(p(DEFAULT_CONFIG).config));
        // A parent given is taken instead, but for the size it does not give.
        let c = p("animation = windows, 1, 300, linear").config;
        assert_eq!((c.open_anim.duration_ms, c.close_anim.duration_ms), (300.0, 300.0));
        assert_eq!(c.open_anim.style, crate::anim::AnimStyle::Popin(0.6));
    }

    #[test]
    fn minimized_windows_have_their_own_animation() {
        let both =
            "animation = windowsIn, 1, 400, default, popin 90%\nanimation = windowsOut, 1, 150, linear, popin 85%\n";
        // Not set: its default, but off as the closing and the opening are.
        let c = p(both).config;
        assert_eq!(
            (c.minimize_anim, c.restore_anim),
            (default_anim("windowsMinimize"), default_anim("windowsMinimize"))
        );
        let c = p("animation = windowsOut, 0").config;
        assert!(!c.minimize_anim.enabled && c.restore_anim.enabled);
        let r = p(&format!("{both}animation = windowsMinimize, 1, 250, linear, popin 60%"));
        assert!(r.diags.is_empty(), "{:?}", r.diags);
        let c = r.config;
        assert_eq!(c.minimize_anim, c.restore_anim);
        assert_eq!(c.minimize_anim.duration_ms, 250.0);
        assert_eq!(c.minimize_anim.style, crate::anim::AnimStyle::Popin(0.6));
        assert_eq!((c.open_anim.duration_ms, c.close_anim.duration_ms), (400.0, 150.0));
        // Off, alone.
        let c = p(&format!("{both}animation = windowsMinimize, 0")).config;
        assert!(!c.minimize_anim.enabled && !c.restore_anim.enabled && c.open_anim.enabled && c.close_anim.enabled);
    }

    #[test]
    fn default_config_is_clean() {
        let r = p(DEFAULT_CONFIG);
        let errs: Vec<String> = r.diags.iter().map(|d| d.to_string()).collect();
        assert!(errs.is_empty(), "{errs:?}");
        assert!(r.config.binds.len() > 40);
        assert_eq!(r.config.mouse_binds.len(), 3);
        // A lone `#` starts a comment: the key binds' prefix is written `##`.
        let keys = r.config.binds.iter().find(|b| b.keys == "Win+K").map(|b| &b.action);
        assert_eq!(keys, Some(&Action::Launcher("#".into())));
        assert_eq!(r.config.ws_style, WsAnimStyle::SlideVert);
        assert_eq!(r.config.gaps, Gaps { inner: 5, outer: 10 });
        assert!((r.config.move_anim.duration_ms - 479.0).abs() < 1e-6);
        assert_eq!((r.config.resized_zoom, r.config.resized_hold), (true, 50));
        // Colours follow Windows: there is no colour option.
        assert_eq!(r.config.active_border, None);
        assert_eq!(p("bar {\n col.accent = rgb(33ccff)\n}\n").diags.len(), 1);
        assert_eq!(r.config.corners, Some(Corners::Round));
        assert!(r.config.follow_mouse);
        assert!(!r.config.follow_mouse_floating);
        assert!(r.config.pin_minimized_follow_monitor);
        assert_eq!(r.config.drag_size, (Dim::Pct(60.0), Dim::Pct(60.0)));
        let r = p("wixen:follow_mouse = false\nwixen:drag_size = 800 500\nwixen:follow_mouse_delay = 40\nwixen:follow_mouse_floating = true\nwixen:pin_minimized_follow_monitor = false\n");
        assert!(r.diags.is_empty());
        assert!(!r.config.follow_mouse);
        assert!(r.config.follow_mouse_floating);
        assert!(!r.config.pin_minimized_follow_monitor);
        assert_eq!(r.config.drag_size, (Dim::Px(800), Dim::Px(500)));
        assert_eq!(r.config.follow_mouse_delay_ms, 40);
    }

    #[test]
    fn vars_sections_and_binds() {
        let r = p("$mod = SUPER\n$t = wt.exe -p \"PS\"\ngeneral {\n  gaps = 3 # comment\n}\ngeneral:gaps = 7\n\
                   bind = $mod SHIFT, pagedown, movetoworkspace, +1\nbind = $mod, Q, exec, $t, extra\nbinde = $mod, L, resizeactive, 10 0\n\
                   bindm = $mod, mouse:right, resizewindow\nbindc = $mod, mouse:right, minimize\nbindc = $mod, mouse:left, pin\n\
                   wixen {\n drag_threshold = 8\n scroll_event_delay = 150\n}\n");
        assert_eq!(
            r.diags.len(),
            0,
            "{:?}",
            r.diags.iter().map(|d| d.to_string()).collect::<Vec<_>>()
        );
        let c = r.config;
        assert_eq!(c.gaps, Gaps { inner: 3, outer: 7 });
        assert_eq!(c.binds[0].mods, MOD_SUPER | MOD_SHIFT);
        assert_eq!(c.binds[0].action, Action::MoveToWorkspace(WsTarget::Relative(1)));
        assert_eq!(c.binds[1].action, Action::Exec("wt.exe -p \"PS\", extra".into()));
        assert!(c.binds[2].repeat);
        assert_eq!(c.mouse_binds[0].action, MouseAction::Resize);
        assert_eq!(c.click_binds.len(), 2);
        assert_eq!(
            (c.click_binds[0].button, &c.click_binds[0].action),
            (273, &Action::Minimize)
        );
        assert_eq!(c.click_binds[1].action, Action::Pin);
        assert_eq!(c.drag_threshold, 8);
        assert_eq!(c.scroll_event_delay, 150);
    }

    #[test]
    fn errors_have_line_numbers() {
        let r = p(
            "general {\n gaps = abc\n}\nfoo = 1\ndecoration:blur:enabled = true\nbind = SUPER, Q, nope,\n\
                   input:follow_mouse = 1\ngeneral {\n",
        );
        let lines: Vec<usize> = r.diags.iter().map(|d| d.line).collect();
        assert_eq!(&lines[..5], [2, 4, 5, 6, 7]);
        assert!(r.diags[1].msg.contains("unknown keyword"));
        assert!(r.diags[2].msg.contains("unknown option"));
        assert!(r.diags[4].msg.contains("unknown section 'input'"));
        assert!(r.diags.iter().any(|d| d.msg.contains("missing '}'")));
    }

    #[test]
    fn animation_inheritance_and_styles() {
        let r = p(
            "animations {\n bezier = q, 0.1, 0.2, 0.3, 1\n animation = global, 1, 1000, default\n\
                   animation = windows, 1, 300, q\n animation = workspaces, 0\n}\n",
        );
        assert!(r.diags.is_empty());
        let c = r.config;
        assert!(
            (c.move_anim.duration_ms - 300.0).abs() < 1e-6,
            "windowsMove inherits windows"
        );
        assert_eq!(c.move_anim.curve, CubicBezier::new(0.1, 0.2, 0.3, 1.0));
        assert!(
            (c.cycle_anim.duration_ms - 360.0).abs() < 1e-6,
            "windowsCycle unset: from windowsMove"
        );
        assert_eq!(c.cycle_anim.curve, CubicBezier::new(0.37, 0.0, 0.63, 1.0));
        assert_eq!(c.ws_style, WsAnimStyle::None);
        let r = p("animations {
 bezier = q, 0.1, 0.2, 0.3, 1
 animation = windowsCycle, 1, 800, q
}
");
        assert!((r.config.cycle_anim.duration_ms - 800.0).abs() < 1e-6);
        assert_eq!(r.config.cycle_anim.curve, CubicBezier::new(0.1, 0.2, 0.3, 1.0));
        assert_eq!((r.config.resized_zoom, r.config.resized_hold), (true, 50));
        let r = p("animations {\n enabled = no\n resized = true_size\n resized_hold = 0\n}\n");
        assert!(r.diags.is_empty() && !r.config.move_anim.enabled);
        assert_eq!((r.config.resized_zoom, r.config.resized_hold), (false, 0));
        // Only the animations and styles Wixen-Shell plays.
        for line in [
            "animation = fadeIn, 1, 300, default",
            "animation = workspaces, 1, 300, default, slidefade",
            "animations:resized = stretch",
            "animations:resized_hold = long",
        ] {
            assert_eq!(p(line).diags.len(), 1, "{line}");
        }
        // The removed border animation still loads.
        assert!(p("animation = border, 1, 300, default, popin").diags.is_empty());
        let r = p("animation = workspaces, 1, 300, default, slidevert");
        assert_eq!(r.config.ws_style, WsAnimStyle::SlideVert);
    }

    #[test]
    fn rule_after_byte_order_mark() {
        // (Saved with a byte order mark, as some editors do.)
        let r = p("\u{feff}windowrule = pin, class:^notepad$\n");
        assert!(r.diags.is_empty());
        assert_eq!(r.config.rules[0].effect, RuleEffect::Pin);
    }

    #[test]
    fn maximize_rule() {
        let r = p("windowrule = maximize, class:^(mstsc)$\n");
        assert!(r.diags.is_empty());
        assert_eq!(r.config.rules[0].effect, RuleEffect::Maximize);
    }

    #[test]
    fn removed_notitle_rule_is_an_error() {
        let r = p("windowrule = notitle, class:^mstsc$\n");
        assert_eq!(r.diags.len(), 1);
        assert!(r.config.rules.is_empty());
    }

    #[test]
    fn window_rule_without_matcher_is_an_error() {
        // A forgotten matcher must not make the rule apply to every window.
        let r = p("windowrule = float,\nwindowrule = center, class:\nwindowrule = pin, title:  \n");
        assert_eq!(r.diags.len(), 3);
        assert!(r.config.rules.is_empty());
    }

    #[test]
    fn window_rule_with_two_effects_is_an_error() {
        let r = p("windowrule = float pin, class:^a$
windowrule = size 50% 600 10, class:^a$
windowrule = size 50% 600, class:^a$
");
        assert_eq!(r.diags.len(), 2);
        assert_eq!(r.config.rules.len(), 1);
    }

    #[test]
    fn window_rules() {
        let r = p(
            "windowrule = float, class:^(notepad|Calc)$\nwindowrule = size 50% 600, class:^notepad$, title:Untitled\n\
                   windowrule = move 10 20, class:^a{1,2}$\n",
        );
        assert!(
            r.diags.is_empty(),
            "{:?}",
            r.diags.iter().map(|d| d.to_string()).collect::<Vec<_>>()
        );
        assert_eq!(r.config.rules.len(), 3);
        // Workspaces and monitors come and go: no rule names one; nor other configs' effects.
        for line in [
            "windowrule = workspace 3 silent, class:^(Spotify)$",
            "windowrule = monitor 1, class:^a$",
            "windowrule = opacity 0.9, class:.*",
            "windowrule = float, ^(kitty)$",
            "windowrulev2 = float, class:^a$",
        ] {
            assert_eq!(p(line).diags.len(), 1, "{line}");
        }
        let w = WinInfo {
            class: "notepad",
            title: "Untitled - Notepad",
            wclass: "Notepad",
            floating: false,
        };
        assert_eq!(
            r.config.rules_for(&w),
            vec![RuleEffect::Float, RuleEffect::Size(Dim::Pct(50.0), Dim::Px(600))]
        );
        let a = WinInfo {
            class: "aa",
            title: "",
            wclass: "",
            floating: false,
        };
        assert_eq!(r.config.rules_for(&a), vec![RuleEffect::Move(Dim::Px(10), Dim::Px(20))]);
        assert_eq!(Dim::Pct(50.0).resolve(1000), 500);
    }

    #[test]
    fn language_option() {
        assert_eq!(p("").config.language, Language::Auto);
        assert_eq!(p("wixen:language = fr\n").config.language, Language::French);
        assert_eq!(p("wixen {\n language = en\n}\n").config.language, Language::English);
        let bad = p("wixen:language = de\n");
        assert_eq!(bad.diags.len(), 1);
        assert_eq!(bad.config.language, Language::Auto);
    }

    #[test]
    fn rules_added_since_a_reload() {
        let before = p("windowrule = float, class:^notepad$\nwindowrule = pin, class:^ms-teams$\n");
        let after = p(
            "windowrule = float, class:^notepad$\nwindowrule = pin, class:^(ms-teams|mstsc)$\n\
                       windowrule = center, class:^notepad$\n",
        );
        let added = after.config.rules_added_since(&before.config);
        // The unchanged rule is not applied again; the changed and the new one are.
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].effect, RuleEffect::Pin);
        assert_eq!(added[1].effect, RuleEffect::Center);
        assert!(before.config.rules_added_since(&before.config).is_empty());
    }

    #[test]
    fn set_option_keeps_the_rest() {
        // In place, its comment too, at the same column.
        let text = "dock {\n    size = 32\n    position = bottom   # an edge\n    extend=false\n}\n";
        let left = set_option(text, "dock:position", "left");
        assert_eq!(left, text.replace("bottom   #", "left     #"));
        assert_eq!(
            set_option(text, "dock:extend", "true"),
            text.replace("extend=false", "extend=true")
        );
        assert_eq!(set_option(&left, "dock:position", "bottom"), text);
        // Not there: at the end of its section, else of the file (line endings kept).
        assert_eq!(
            set_option("dock {\r\n    size = 32\r\n}\r\nbar {\r\n}", "dock:position", "left"),
            "dock {\r\n    size = 32\r\n    position = left\r\n}\r\nbar {\r\n}"
        );
        assert_eq!(
            set_option("# mine", "dock:position", "left"),
            "# mine\ndock:position = left\n"
        );
        // The last one counts; a section of the same name in another one does not.
        let twice = "dock:position = left\ndock {\n position = right\n}\nbar {\n dock {\n position = x\n }\n}\n";
        assert_eq!(
            set_option(twice, "dock:position", "bottom"),
            twice.replace("right", "bottom")
        );
        // A file loaded later could set it again.
        let sourced = "dock:position = left\nsource = extra.conf\n";
        let set = set_option(sourced, "dock:position", "right");
        assert_eq!(set, format!("{sourced}dock:position = right\n"));
        assert_eq!(
            set_option(&set, "dock:position", "left"),
            format!("{sourced}dock:position = left\n")
        );
        // The default configuration: every option of the layout guide, read back.
        let mut text = default_config(true, true);
        let lines = text.lines().count();
        for (key, value) in [
            ("general:panels_detached", "false"),
            ("dock:position", "right"),
            ("dock:extend", "true"),
            ("dock:always_visible", "primary"),
            ("dock:per_monitor", "true"),
        ] {
            text = set_option(&text, key, value);
        }
        let r = p(&text);
        assert!(r.diags.is_empty(), "{:?}", r.diags);
        let c = r.config;
        assert_eq!((c.panels_detached, c.dock_side), (false, DockSide::Right));
        assert_eq!((c.dock_visible, c.dock_per_monitor), (DockVisible::Primary, true));
        assert_eq!(text.lines().count(), lines);
    }

    #[test]
    fn source_files() {
        let r = parse(
            "source = extra.conf\ngeneral:gaps = 9\n",
            Path::new("C:/cfg/main.conf"),
            &|path| {
                assert!(path.ends_with("extra.conf"));
                Ok("general:panels_detached = false\n".into())
            },
        );
        assert_eq!(r.config.gaps, Gaps { inner: 4, outer: 9 });
        assert!(!r.config.panels_detached);
        assert_eq!(r.files.len(), 2);
    }
}
