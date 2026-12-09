//! Configuration in Hyprland syntax: `$vars`, `section { key = value }`, `section:key = value`,
//! `bind*`, `bezier`, `animation`, `windowrule[v2]`, `exec[-once]`, `source`.
//! Hyprland options that do not apply on Windows are accepted and reported as ignored.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::Regex;

use crate::anim::{AnimSpec, AnimStyle, CubicBezier};
use crate::keys::{parse_mods, Bind, ClickBind, MouseBind, MOD_SUPER, VK_LWIN, VK_RWIN};
use crate::layout::Gaps;

/// The configuration shipped with Wixen-Shell (written to disk on first run).
pub const DEFAULT_CONFIG: &str = include_str!("../../../config/wixen-shell.conf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    /// Valid Hyprland, but not applicable / not implemented on Windows.
    Ignored,
}

#[derive(Clone, Debug)]
pub struct Diag {
    pub file: PathBuf,
    pub line: usize,
    pub severity: Severity,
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

/// `wixen:urgent_popup`: corner of the focused monitor where a window asking for attention
/// shows its thumbnail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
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
    /// N-th workspace of the target monitor.
    Workspace {
        n: i32,
        silent: bool,
    },
    Monitor(usize),
    Size(Dim, Dim),
    /// Position relative to the monitor work area.
    Move(Dim, Dim),
    Center,
    Fullscreen,
    /// The `focus` mode of its workspace, on it.
    Focus,
    /// Floating, shown on every workspace of its monitor.
    Pin,
    /// Without its title bar (Wixen-Shell's own: only windows whose title bar Windows draws).
    NoTitle,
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
pub const BAR_MODULES: [&str; 16] = [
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
    "notifications",
    "media",
    "space",
];

/// The top bar (`bar { ... }`). Colours are 0xRRGGBB.
#[derive(Clone, Debug, PartialEq)]
pub struct BarConfig {
    pub enabled: bool,
    pub height: i32,
    /// Gaps (top, sides) between the bar and the screen edges, in pixels (`bar:margin = top
    /// [sides]`); with one, the bar floats with rounded corners.
    pub margin: (i32, i32),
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
    /// Animate the workspace pills and the tray accordion (`bar:animate`, off with `animations:enabled = no`).
    pub animate: bool,
}

impl Default for BarConfig {
    fn default() -> Self {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect();
        Self {
            enabled: true,
            height: 30,
            margin: (0, 0),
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
            animate: true,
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
    /// Translucent (acrylic) background.
    pub blur: bool,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            max_results: 8,
            entries: Vec::new(),
            blur: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub gaps: Gaps,
    /// `general:border`: show Windows 11's window border in the `col.*_border` colours (its
    /// thickness is fixed at 1 px by Windows).
    pub border: bool,
    /// 0xRRGGBB.
    pub active_border: Option<u32>,
    pub inactive_border: Option<u32>,
    pub corners: Option<Corners>,
    /// Layout changes (windowsMove).
    pub move_anim: AnimSpec,
    pub open_anim: AnimSpec,
    pub close_anim: AnimSpec,
    /// `cyclefloating` (windowsCycle): the whole shuffle, each half with the curve.
    pub cycle_anim: AnimSpec,
    /// Border colour fade on focus change.
    pub border_anim: AnimSpec,
    pub ws_anim: AnimSpec,
    /// `decoration:dim_inactive` / `dim_strength` (0..1).
    pub dim_inactive: bool,
    pub dim_strength: f64,
    pub ws_style: WsAnimStyle,
    pub preserve_split: bool,
    pub split_width_multiplier: f64,
    pub disable_windows_snap: bool,
    /// `wixen:hide_desktop_icons`: hide Explorer's desktop icons while Wixen-Shell runs.
    pub hide_desktop_icons: bool,
    /// `wixen:language = auto | en | fr`.
    pub language: Language,
    /// `input:follow_mouse = 1`: the window under the cursor gets the focus.
    pub follow_mouse: bool,
    /// `cursor:no_warps`: do not move the cursor to a window focused with the keyboard.
    pub no_warps: bool,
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
    /// `misc:focus_on_activate`: follow applications that activate themselves (default false,
    /// like Hyprland): otherwise only the taskbar / Alt+Tab can switch to a hidden window.
    pub focus_on_activate: bool,
    /// `wixen:taskbar_per_workspace`: the taskbar only shows windows of the shown workspaces.
    pub taskbar_per_workspace: bool,
    /// `wixen:taskbar_where_window_open`: set Windows' "show taskbar apps on the taskbar where
    /// the window is open" while Wixen-Shell runs (one taskbar per monitor).
    pub taskbar_where_window_open: bool,
    /// `wixen:hide_taskbar`: hide Windows' taskbar while Wixen-Shell runs (`toggletaskbar` shows it).
    pub hide_taskbar: bool,
    /// `wixen:urgent_popup`: where a hidden window asking for attention shows its thumbnail
    /// (None: `none`, nowhere).
    pub urgent_popup: Option<ScreenCorner>,
    /// Top bar (`bar { ... }`).
    pub bar: BarConfig,
    /// Launcher (`launcher { ... }`).
    pub launcher: LauncherConfig,
    /// `dock:size`: icon size of the dock (pixels at 100 % scaling).
    pub dock_size: u32,
    /// `wixen:drag_size`: size of a tiled window while dragged with the mouse bind.
    pub drag_size: (Dim, Dim),
    pub binds: Vec<Bind>,
    pub mouse_binds: Vec<MouseBind>,
    /// `bindc`: Win + click (no drag) binds.
    pub click_binds: Vec<ClickBind>,
    /// `binds:drag_threshold`: pixels the cursor must move before a button held for a `bindm`
    /// starts dragging; below that, releasing it is a click (`bindc`).
    pub drag_threshold: i32,
    /// `binds:scroll_event_delay`: ms without wheel events before the next one runs a bind again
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
            border: true,
            active_border: None,
            inactive_border: None,
            corners: None,
            move_anim: a,
            open_anim: a,
            close_anim: a,
            cycle_anim: a,
            border_anim: a,
            ws_anim: a,
            dim_inactive: false,
            dim_strength: 0.5,
            ws_style: WsAnimStyle::Slide,
            preserve_split: true,
            split_width_multiplier: 1.0,
            disable_windows_snap: true,
            hide_desktop_icons: true,
            language: Language::Auto,
            // Hyprland's default.
            follow_mouse: true,
            follow_mouse_delay_ms: 0,
            follow_mouse_floating: false,
            pin_minimized_follow_monitor: true,
            // Hyprland's default: warp.
            no_warps: false,
            disable_windows_focus_tracking: true,
            drag_size: (Dim::Pct(40.0), Dim::Pct(40.0)),
            focus_on_activate: false,
            taskbar_per_workspace: true,
            taskbar_where_window_open: true,
            hide_taskbar: false,
            urgent_popup: Some(ScreenCorner::BottomRight),
            bar: BarConfig::default(),
            launcher: LauncherConfig::default(),
            dock_size: 40,
            binds: Vec::new(),
            mouse_binds: Vec::new(),
            click_binds: Vec::new(),
            // (Hyprland's default is 0, which leaves no room for a click with a hand-held mouse.)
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

impl Parsed {
    pub fn errors(&self) -> impl Iterator<Item = &Diag> {
        self.diags.iter().filter(|d| d.severity == Severity::Error)
    }
}

struct AnimEntry {
    on: bool,
    speed: f64,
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
    read: &'a dyn Fn(&Path) -> std::io::Result<String>,
    file: PathBuf,
    line: usize,
    depth: usize,
}

/// Parse `text` (the content of `path`). `read` loads `source`d files.
pub fn parse(text: &str, path: &Path, read: &dyn Fn(&Path) -> std::io::Result<String>) -> Parsed {
    let mut beziers = HashMap::new();
    beziers.insert("default".to_string(), CubicBezier::HYPRLAND_DEFAULT);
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

/// Real Hyprland options of the sections Wixen-Shell implements, that it does not (yet) apply.
/// Anything else in those sections is a typo and reported as an error.
fn is_known_hyprland_option(k: &str) -> bool {
    const KNOWN: [&str; 35] = [
        "general:float_gaps",
        "general:gaps_workspaces",
        "general:col.nogroup_border",
        "general:col.nogroup_border_active",
        "general:no_focus_fallback",
        "general:resize_on_border",
        "general:extend_border_grab_area",
        "general:hover_icon_on_border",
        "general:allow_tearing",
        "general:resize_corner",
        "general:modal_parent_blocking",
        "general:locale",
        "decoration:rounding_power",
        "decoration:active_opacity",
        "decoration:inactive_opacity",
        "decoration:fullscreen_opacity",
        "decoration:dim_modal",
        "decoration:dim_special",
        "decoration:dim_around",
        "decoration:screen_shader",
        "decoration:border_part_of_window",
        "animations:first_launch_animation",
        "animations:workspace_wraparound",
        "dwindle:pseudotile",
        "dwindle:force_split",
        "dwindle:smart_split",
        "dwindle:smart_resizing",
        "dwindle:permanent_direction_override",
        "dwindle:special_scale_factor",
        "dwindle:use_active_for_splits",
        "dwindle:default_split_ratio",
        "dwindle:split_bias",
        "dwindle:precise_mouse_move",
        "dwindle:single_window_aspect_ratio",
        "dwindle:single_window_aspect_ratio_tolerance",
    ];
    const KNOWN_SUBSECTIONS: [&str; 4] = [
        "general:snap:",
        "decoration:blur:",
        "decoration:shadow:",
        "decoration:glow:",
    ];
    KNOWN.contains(&k) || KNOWN_SUBSECTIONS.iter().any(|s| k.starts_with(s))
}

const RULE_PREFIXES: [&str; 6] = [
    "class:",
    "title:",
    "initialclass:",
    "initialtitle:",
    "wclass:",
    "floating:",
];

fn anim_parent(name: &str) -> Option<&'static str> {
    Some(match name {
        "global" => return None,
        "windowsIn" | "windowsOut" | "windowsMove" | "windowsCycle" => "windows",
        "fadeIn" | "fadeOut" | "fadeSwitch" | "fadeShadow" | "fadeDim" | "fadeLayers" | "fadeLayersIn"
        | "fadeLayersOut" | "fadePopups" | "fadePopupsIn" | "fadePopupsOut" | "fadeDpms" => "fade",
        "borderangle" => "border",
        "workspacesIn" | "workspacesOut" | "specialWorkspace" | "specialWorkspaceIn" | "specialWorkspaceOut" => {
            "workspaces"
        }
        "layersIn" | "layersOut" => "layers",
        "popupsIn" | "popupsOut" => "popups",
        _ => "global",
    })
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

/// The words of a list value (`a b c` or `a, b, c`).
fn words(v: &str) -> impl Iterator<Item = &str> {
    v.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
}

impl Parser<'_> {
    fn diag(&mut self, severity: Severity, msg: impl Into<String>) {
        self.diags.push(Diag {
            file: self.file.clone(),
            line: self.line,
            severity,
            msg: msg.into(),
        });
    }
    fn error(&mut self, msg: impl Into<String>) {
        self.diag(Severity::Error, msg);
    }
    fn ignored(&mut self, msg: impl Into<String>) {
        self.diag(Severity::Ignored, msg);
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
            if self.sections.pop().is_none() {
                self.error("unexpected '}'");
            }
            return;
        }
        // A section header has no '=': `exec = cmd {` is a value that happens to end with '{'.
        if let Some(name) = line.strip_suffix('{').filter(|n| !n.contains('=')) {
            let name = name.trim();
            if name.is_empty() {
                self.error(format!("bad section header '{line}'"));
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

    /// Apply `key = value` (`key` with its sections, `general:gaps_in`), or report it.
    fn set(&mut self, key: &str, v: &str) {
        let handled = match key.split_once(':') {
            Some(("general", name)) => self.set_general(key, name, v),
            Some(("decoration", name)) => self.set_decoration(key, name, v),
            Some(("animations", name)) => self.set_animations(key, name, v),
            Some(("dwindle", name)) => self.set_dwindle(key, name, v),
            Some(("input" | "cursor" | "misc" | "binds", _)) => self.set_input(key, v),
            Some(("wixen", name)) => self.set_wixen(key, name, v),
            Some(("bar", name)) => self.set_bar(key, name, v),
            Some(("launcher", name)) => self.set_launcher(key, name, v),
            Some(("dock", name)) => self.set_dock(key, name, v),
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
            "gaps_in" => self.cfg.gaps.inner = int!(self, key, v).clamp(0, 500),
            "gaps_out" => self.cfg.gaps.outer = int!(self, key, v).clamp(0, 500),
            "border" => self.cfg.border = boolean!(self, key, v),
            // Hyprland's option (configs brought over): Windows cannot change the thickness.
            "border_size" => {
                let size = int!(self, key, v);
                self.cfg.border = size > 0;
                if size > 1 {
                    self.ignored(format!(
                        "border_size = {size}: Windows draws a 1 px border, use 'border = true / false' instead"
                    ));
                }
            }
            "col.active_border" | "col.inactive_border" => self.colours_follow_windows(key),
            "layout" => {
                if v.trim() != "dwindle" {
                    self.ignored(format!("layout '{}' not available yet, using dwindle", v.trim()));
                }
            }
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
            "dim_strength" => match v.trim().parse::<f64>() {
                Ok(strength) if (0.0..=1.0).contains(&strength) => self.cfg.dim_strength = strength,
                _ => self.error(format!("{key}: expected a number between 0 and 1, got '{v}'")),
            },
            _ => return false,
        }
        true
    }

    /// `animations:...` (the `bezier` and `animation` keywords also work outside the section).
    fn set_animations(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "enabled" => self.animations_enabled = boolean!(self, key, v),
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

    /// The few Hyprland options of `input:`, `cursor:`, `misc:` and `binds:` Wixen-Shell uses.
    fn set_input(&mut self, key: &str, v: &str) -> bool {
        match key {
            "input:follow_mouse" => match int!(self, key, v) {
                0 => self.cfg.follow_mouse = false,
                1 => self.cfg.follow_mouse = true,
                n => {
                    self.cfg.follow_mouse = false;
                    self.ignored(format!("follow_mouse = {n} is not supported (only 0 or 1), using 0"));
                }
            },
            "cursor:no_warps" => self.cfg.no_warps = boolean!(self, key, v),
            "misc:focus_on_activate" => self.cfg.focus_on_activate = boolean!(self, key, v),
            "binds:drag_threshold" => self.cfg.drag_threshold = int!(self, key, v).clamp(0, 100),
            "binds:scroll_event_delay" => self.cfg.scroll_event_delay = int!(self, key, v).clamp(0, 2000) as u32,
            _ => return false,
        }
        true
    }

    /// `wixen:...`: the options of Wixen-Shell itself.
    fn set_wixen(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "disable_windows_snap" => self.cfg.disable_windows_snap = boolean!(self, key, v),
            "hide_desktop_icons" => self.cfg.hide_desktop_icons = boolean!(self, key, v),
            // (Former option: Wixen-Shell now always applies the settings that suit it.)
            "windows_effects" => self.ignored(format!(
                "{key} is no longer an option: Wixen-Shell applies the Windows settings it needs"
            )),
            "language" => match v.trim() {
                "auto" => self.cfg.language = Language::Auto,
                "en" => self.cfg.language = Language::English,
                "fr" => self.cfg.language = Language::French,
                other => self.error(format!("{key}: expected auto, en or fr, got '{other}'")),
            },
            "follow_mouse_delay" => self.cfg.follow_mouse_delay_ms = int!(self, key, v).clamp(0, 5000) as u32,
            "follow_mouse_floating" => self.cfg.follow_mouse_floating = boolean!(self, key, v),
            "pin_minimized_follow_monitor" => self.cfg.pin_minimized_follow_monitor = boolean!(self, key, v),
            "disable_windows_focus_tracking" => self.cfg.disable_windows_focus_tracking = boolean!(self, key, v),
            // (Former option: the title-bar buttons and Alt+F4 are always played by Wixen-Shell.)
            "animate_system_close" => self.ignored(format!(
                "{key} is no longer an option: the title-bar buttons and Alt+F4 always animate"
            )),
            "taskbar_per_workspace" => self.cfg.taskbar_per_workspace = boolean!(self, key, v),
            "taskbar_where_window_open" => self.cfg.taskbar_where_window_open = boolean!(self, key, v),
            "hide_taskbar" => self.cfg.hide_taskbar = boolean!(self, key, v),
            "urgent_popup" => match v.trim() {
                "top_left" => self.cfg.urgent_popup = Some(ScreenCorner::TopLeft),
                "top_right" => self.cfg.urgent_popup = Some(ScreenCorner::TopRight),
                "bottom_left" => self.cfg.urgent_popup = Some(ScreenCorner::BottomLeft),
                "bottom_right" => self.cfg.urgent_popup = Some(ScreenCorner::BottomRight),
                "none" => self.cfg.urgent_popup = None,
                other => self.error(format!(
                    "{key}: expected top_left, top_right, bottom_left, bottom_right or none, got '{other}'"
                )),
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
        match name {
            "enabled" => self.cfg.bar.enabled = boolean!(self, key, v),
            "animate" => self.cfg.bar.animate = boolean!(self, key, v),
            "height" => self.cfg.bar.height = int!(self, key, v).clamp(16, 120),
            "margin" => {
                let n: Vec<Option<i32>> = words(v).map(|w| w.parse().ok()).collect();
                match n[..] {
                    [Some(a)] => self.cfg.bar.margin = (a.clamp(0, 100), a.clamp(0, 100)),
                    [Some(a), Some(b)] => self.cfg.bar.margin = (a.clamp(0, 100), b.clamp(0, 100)),
                    _ => self.error(format!("{key}: expected 'top' or 'top sides' in pixels, got '{v}'")),
                }
            }
            "font" => self.cfg.bar.font = v.trim().to_string(),
            "font_size" => match v.trim().parse::<f32>() {
                Ok(size) if (6.0..=72.0).contains(&size) => self.cfg.bar.font_size = size,
                _ => self.error(format!("{key}: expected a size between 6 and 72, got '{v}'")),
            },
            "time_format" => self.cfg.bar.time_format = v.trim().to_string(),
            "date_format" => self.cfg.bar.date_format = v.trim().to_string(),
            "modules_left" | "modules_center" | "modules_right" => {
                let modules: Vec<String> = words(v).map(str::to_string).collect();
                if let Some(bad) = modules.iter().find(|m| !BAR_MODULES.contains(&m.as_str())) {
                    self.error(format!(
                        "{key}: unknown module '{bad}' (available: {})",
                        BAR_MODULES.join(", ")
                    ));
                    return true;
                }
                match name {
                    "modules_left" => self.cfg.bar.modules_left = modules,
                    "modules_center" => self.cfg.bar.modules_center = modules,
                    _ => self.cfg.bar.modules_right = modules,
                }
            }
            "col.background" | "col.text" | "col.dim" | "col.accent" | "col.warning" => {
                self.colours_follow_windows(key)
            }
            _ => return false,
        }
        true
    }

    /// `dock:...`.
    fn set_dock(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "size" => self.cfg.dock_size = int!(self, key, v).clamp(16, 128) as u32,
            _ => return false,
        }
        true
    }

    /// `launcher:...`.
    fn set_launcher(&mut self, key: &str, name: &str, v: &str) -> bool {
        match name {
            "max_results" => self.cfg.launcher.max_results = int!(self, key, v).clamp(3, 20) as usize,
            "blur" => self.cfg.launcher.blur = boolean!(self, key, v),
            "entry" => match v.split_once(',') {
                Some((title, command)) if !title.trim().is_empty() && !command.trim().is_empty() => {
                    let entry = (title.trim().to_string(), command.trim().to_string());
                    self.cfg.launcher.entries.push(entry);
                }
                _ => self.error(format!("{key}: expected 'Name, command', got '{v}'")),
            },
            _ => return false,
        }
        true
    }

    /// Keywords outside any section: `exec`, `source`, window rules, binds...
    fn set_keyword(&mut self, key: &str, v: &str) -> bool {
        match key {
            "bezier" => self.bezier(v),
            "animation" => self.animation(v),
            "exec-once" => self.cfg.exec_once.push(v.to_string()),
            "exec" => self.cfg.exec.push(v.to_string()),
            "source" => self.source(v),
            "windowrule" | "windowrulev2" => self.rule(v),
            "bindm" => self.mouse_bind(v),
            "bindc" => self.click_bind(v),
            k if k.starts_with("bind") => self.bind(k, v),
            _ => return false,
        }
        true
    }

    /// `bindm = MODS, mouse:272, movewindow`: move or resize with the mouse.
    fn mouse_bind(&mut self, v: &str) {
        let parts: Vec<&str> = v.splitn(3, ',').map(str::trim).collect();
        if parts.len() < 3 {
            return self.error("bindm expects 'MODS, mouse:272, movewindow'");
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

    /// `bindc = MODS, mouse:272, dispatcher[, args]`: a click (no drag) with modifiers.
    fn click_bind(&mut self, v: &str) {
        let parts: Vec<&str> = v.splitn(4, ',').map(str::trim).collect();
        if parts.len() < 3 {
            return self.error("bindc expects 'MODS, mouse:272, dispatcher[, args]'");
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

    fn colours_follow_windows(&mut self, key: &str) {
        self.ignored(format!(
            "{key}: colours follow Windows (accent colour, light / dark mode)"
        ));
    }

    /// A key no setter took: a valid Hyprland option that makes no sense on Windows is
    /// ignored, anything else is an error.
    fn unknown(&mut self, key: &str) {
        const UNSUPPORTED_KEYWORDS: [&str; 9] = [
            "unbind",
            "monitor",
            "env",
            "exec-shutdown",
            "layerrule",
            "workspace",
            "permission",
            "plugin",
            "submap",
        ];
        const OWN_SECTIONS: [&str; 8] = [
            "general",
            "decoration",
            "animations",
            "dwindle",
            "wixen",
            "bar",
            "launcher",
            "dock",
        ];
        const HYPRLAND_SECTIONS: [&str; 16] = [
            "input",
            "gestures",
            "group",
            "misc",
            "binds",
            "xwayland",
            "opengl",
            "render",
            "cursor",
            "debug",
            "master",
            "ecosystem",
            "experimental",
            "device",
            "plugin",
            "quirks",
        ];
        let section = key.split_once(':').map(|(section, _)| section);
        if UNSUPPORTED_KEYWORDS.contains(&key) {
            self.ignored(format!("'{key}' is not supported on Windows"));
        } else if is_known_hyprland_option(key) {
            self.ignored(format!("option '{key}' is not supported on Windows"));
        } else if section.is_some_and(|s| OWN_SECTIONS.contains(&s)) {
            self.error(format!("unknown option '{key}'"));
        } else if section.is_some_and(|s| HYPRLAND_SECTIONS.contains(&s)) {
            self.ignored(format!("option '{key}' is not supported on Windows"));
        } else {
            self.error(format!("unknown keyword '{key}'"));
        }
    }

    fn bind(&mut self, keyword: &str, v: &str) {
        let flags = &keyword[4..];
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
                    b.release = false;
                    self.ignored(format!(
                        "{keyword}: release binds only work on the Win key (SUPER_L), treated as a plain bind"
                    ));
                }
                if !b.release && (b.vk == VK_LWIN || b.vk == VK_RWIN) {
                    return self.error(format!(
                        "{keyword}: a bind on the Win key itself must be 'bindr' (fires when Win is released alone)"
                    ));
                }
                let other: String = flags.chars().filter(|c| *c != 'e' && *c != 'r').collect();
                if !other.is_empty() {
                    self.ignored(format!(
                        "bind flags '{other}' are not supported, treated as a plain bind"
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
            return self.error("animation expects 'NAME, ONOFF, SPEED, CURVE[, STYLE]'");
        }
        let Some(on) = parse_bool(p[1]) else {
            return self.error(format!("animation {}: bad on/off '{}'", p[0], p[1]));
        };
        let speed = match p.get(2) {
            Some(s) => match s.parse::<f64>() {
                Ok(f) if f > 0.0 && f.is_finite() => f,
                _ => return self.error(format!("animation {}: bad speed '{s}'", p[0])),
            },
            None if !on => 1.0,
            None => return self.error(format!("animation {}: missing speed", p[0])),
        };
        let curve = p.get(3).map(|s| s.to_string()).unwrap_or_else(|| "default".into());
        let style = p.get(4).map(|s| s.to_string()).filter(|s| !s.is_empty());
        let entry = AnimEntry {
            on,
            speed,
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
        for (i, m) in parts[1..].iter().enumerate() {
            let m = m.trim();
            let (field, pat) = match m.split_once(':') {
                Some((f, p)) if RULE_PREFIXES.contains(&format!("{}:", f.to_ascii_lowercase()).as_str()) => {
                    (f.to_ascii_lowercase(), p.trim())
                }
                // Hyprland v1: `windowrule = float, ^(kitty)$` matches the class.
                _ if i == 0 => ("class".to_string(), m),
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
                "class" | "initialclass" => Matcher::Class(re),
                "title" | "initialtitle" => Matcher::Title(re),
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
            Some("notitle") => RuleEffect::NoTitle,
            Some("workspace") => match w.get(1).and_then(|n| n.parse::<i32>().ok()).filter(|n| *n >= 1) {
                Some(n) => RuleEffect::Workspace {
                    n,
                    silent: w.get(2) == Some(&"silent"),
                },
                None => return bad(self),
            },
            Some("monitor") => match w.get(1).and_then(|n| n.parse::<usize>().ok()) {
                Some(n) => RuleEffect::Monitor(n),
                None => return bad(self),
            },
            Some(k @ ("size" | "move")) => match (
                w.get(1).and_then(|s| Dim::parse(s)),
                w.get(2).and_then(|s| Dim::parse(s)),
            ) {
                (Some(a), Some(b)) if k == "size" => RuleEffect::Size(a, b),
                (Some(a), Some(b)) => RuleEffect::Move(a, b),
                _ => return bad(self),
            },
            Some(other) => {
                self.ignored(format!("windowrule effect '{other}' is not supported, rule skipped"));
                return None;
            }
            None => return bad(self),
        };
        // Words left over (`float notitle`: one effect per rule) would be dropped unseen.
        let used = match effect {
            RuleEffect::Workspace { silent: true, .. } | RuleEffect::Size(..) | RuleEffect::Move(..) => 3,
            RuleEffect::Workspace { .. } | RuleEffect::Monitor(_) => 2,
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
                ..Default::default()
            };
        };
        let (on, speed, curve_name, style, file, line) =
            (e.on, e.speed, e.curve.clone(), e.style.clone(), e.file.clone(), e.line);
        let curve = match self.beziers.get(&curve_name) {
            Some(c) => *c,
            None => {
                self.diags.push(Diag {
                    file,
                    line,
                    severity: Severity::Error,
                    msg: format!("animation uses unknown bezier '{curve_name}'"),
                });
                CubicBezier::HYPRLAND_DEFAULT
            }
        };
        let mut spec = AnimSpec::from_speed(speed, curve);
        spec.enabled = self.animations_enabled && on;
        if let Some(s) = style {
            let mut it = s.split_whitespace();
            if it.next() == Some("popin") {
                let pct = it
                    .next()
                    .and_then(|p| p.trim_end_matches('%').parse::<f64>().ok())
                    .filter(|p| p.is_finite())
                    .unwrap_or(80.0);
                spec.style = AnimStyle::Popin(pct / 100.0);
            }
        }
        spec
    }

    fn finish(&mut self) {
        self.cfg.bar.animate &= self.animations_enabled;
        self.cfg.move_anim = self.anim_spec("windowsMove");
        self.cfg.open_anim = self.anim_spec("windowsIn");
        self.cfg.close_anim = self.anim_spec("windowsOut");
        // Not set: windowsMove a bit longer, slow at both ends (the cards turn back without a
        // jolt; curves such as easeOutQuint start at full speed).
        self.cfg.cycle_anim = if self.anims.contains_key("windowsCycle") {
            self.anim_spec("windowsCycle")
        } else {
            AnimSpec {
                duration_ms: self.cfg.move_anim.duration_ms * 1.2,
                curve: CubicBezier::new(0.37, 0.0, 0.63, 1.0),
                ..self.cfg.move_anim
            }
        };
        self.cfg.border_anim = self.anim_spec("border");
        self.cfg.ws_anim = self.anim_spec("workspaces");
        let style = self.resolve_anim("workspaces").and_then(|e| e.style.clone());
        let ws_on = self.cfg.ws_anim.enabled;
        self.cfg.ws_style = match style.as_deref().map(|s| s.split_whitespace().next().unwrap_or("")) {
            _ if !ws_on => WsAnimStyle::None,
            None | Some("slide") | Some("slidefade") => WsAnimStyle::Slide,
            Some("slidevert") | Some("slidefadevert") => WsAnimStyle::SlideVert,
            Some(other) => {
                let other = other.to_string();
                if let Some(e) = self.resolve_anim("workspaces") {
                    let (file, line) = (e.file.clone(), e.line);
                    self.diags.push(Diag {
                        file,
                        line,
                        severity: Severity::Ignored,
                        msg: format!("workspace animation style '{other}' not available yet, using slide"),
                    });
                }
                WsAnimStyle::Slide
            }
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
    fn bar_margin_takes_one_or_two_values() {
        let margin = |v: &str| p(&format!("bar {{\n margin = {v}\n}}\n"));
        assert_eq!(margin("8").config.bar.margin, (8, 8));
        assert_eq!(margin("4 12").config.bar.margin, (4, 12));
        assert!(!margin("4 x").diags.is_empty());
    }

    #[test]
    fn win_tap_and_launcher() {
        let r = p("bindr = SUPER, SUPER_L, launcher\nlauncher {\n entry = Hypr, code C:\\x\n max_results = 5\n}\n");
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
            vec![("Hypr".to_string(), "code C:\\x".to_string())]
        );
        assert_eq!(r.config.launcher.max_results, 5);
        assert_eq!(p("dock {\n size = 56\n}").config.dock_size, 56);
        assert_eq!(p("dock {\n size = 4\n}").config.dock_size, 16);
        assert_eq!(
            p("wixen {\n urgent_popup = top_left\n}").config.urgent_popup,
            Some(ScreenCorner::TopLeft)
        );
        assert_eq!(p("wixen {\n urgent_popup = none\n}").config.urgent_popup, None);
        assert_eq!(p("wixen {\n urgent_popup = middle\n}").errors().count(), 1);
        assert!(!r.config.no_warps);
        assert!(r.config.border);
        assert!(!p("general:border = false").config.border);
        // Hyprland's border_size still works: 0 hides, more than 1 is reported.
        assert!(!p("general:border_size = 0").config.border);
        let thick = p("general:border_size = 3");
        assert!(thick.config.border && thick.errors().count() == 0 && !thick.diags.is_empty());
        assert!(p("cursor {\n no_warps = true\n}\n").config.no_warps);
        // On the Win key, only a release bind makes sense.
        assert_eq!(p("bind = SUPER, SUPER_L, launcher").errors().count(), 1);
    }

    #[test]
    fn unclosed_section_in_a_sourced_file_is_reported() {
        let r = parse(
            "source = extra.conf\ngeneral:gaps_out = 4\n",
            Path::new("main.conf"),
            &|_| Ok("general {\n gaps_in = 3\n".to_string()),
        );
        let errors: Vec<&Diag> = r.errors().collect();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].file, Path::new("extra.conf"));
        // The including file goes on outside any section.
        assert_eq!((r.config.gaps.inner, r.config.gaps.outer), (3, 4));
    }

    #[test]
    fn a_value_ending_with_a_brace_opens_no_section() {
        let r = p("exec-once = foo {\ngeneral {\n gaps_in = 7\n}\n");
        assert_eq!(r.errors().count(), 0);
        assert_eq!(r.config.exec_once, vec!["foo {".to_string()]);
        assert_eq!(r.config.gaps.inner, 7);
    }

    #[test]
    fn later_binds_replace_earlier_ones() {
        let m = p("bindm = SUPER, mouse:272, movewindow\nbindm = SUPER, mouse:272, resizewindow");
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
            assert_eq!(p(line).errors().count(), 1, "{line}");
        }
        assert!(Dim::parse("inf%").is_none());
        let popin = p("animation = windowsIn, 1, 4, default, popin inf%");
        assert_eq!(popin.config.open_anim.style, crate::anim::AnimStyle::Popin(0.8));
    }

    #[test]
    fn default_config_is_clean() {
        let r = p(DEFAULT_CONFIG);
        let errs: Vec<String> = r.errors().map(|d| d.to_string()).collect();
        assert!(errs.is_empty(), "{errs:?}");
        assert!(r.config.binds.len() > 40);
        assert_eq!(r.config.mouse_binds.len(), 3);
        assert_eq!(r.config.ws_style, WsAnimStyle::SlideVert);
        assert_eq!(r.config.gaps, Gaps { inner: 5, outer: 10 });
        assert!((r.config.move_anim.duration_ms - 479.0).abs() < 1e-6);
        // Colours follow Windows: the default config has none, an old one is only noted.
        assert_eq!(r.config.active_border, None);
        let old = p("general {\n col.active_border = rgba(33ccffee)\n}\nbar {\n col.accent = rgb(33ccff)\n}\n");
        assert_eq!(old.errors().count(), 0);
        assert_eq!(old.diags.len(), 2);
        assert_eq!(r.config.corners, Some(Corners::Round));
        assert!(r.config.follow_mouse);
        assert!(!r.config.follow_mouse_floating);
        assert!(r.config.pin_minimized_follow_monitor);
        assert_eq!(r.config.drag_size, (Dim::Pct(60.0), Dim::Pct(60.0)));
        let r = p("input:follow_mouse = 0\nwixen:drag_size = 800 500\nwixen:follow_mouse_delay = 40\nwixen:follow_mouse_floating = true\nwixen:pin_minimized_follow_monitor = false\n");
        assert!(r.diags.is_empty());
        assert!(!r.config.follow_mouse);
        assert!(r.config.follow_mouse_floating);
        assert!(!r.config.pin_minimized_follow_monitor);
        assert_eq!(r.config.drag_size, (Dim::Px(800), Dim::Px(500)));
        assert_eq!(r.config.follow_mouse_delay_ms, 40);
    }

    #[test]
    fn vars_sections_and_binds() {
        let r = p("$mod = SUPER\n$t = wt.exe -p \"PS\"\ngeneral {\n  gaps_in = 3 # comment\n}\ngeneral:gaps_out = 7\n\
                   bind = $mod SHIFT, 2, movetoworkspace, 2\nbind = $mod, Q, exec, $t, extra\nbinde = $mod, L, resizeactive, 10 0\n\
                   bindm = $mod, mouse:273, resizewindow\nbindc = $mod, mouse:273, minimize\nbindc = $mod, mouse:272, pin\n\
                   binds {\n drag_threshold = 8\n scroll_event_delay = 150\n}\n");
        assert_eq!(
            r.diags.len(),
            0,
            "{:?}",
            r.diags.iter().map(|d| d.to_string()).collect::<Vec<_>>()
        );
        let c = r.config;
        assert_eq!(c.gaps, Gaps { inner: 3, outer: 7 });
        assert_eq!(c.binds[0].mods, MOD_SUPER | MOD_SHIFT);
        assert_eq!(c.binds[0].action, Action::MoveToWorkspace(WsTarget::Id(2)));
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
    fn former_options_are_only_ignored() {
        let r = p("wixen:windows_effects = minimal\nwixen:animate_system_close = false\n");
        assert_eq!(r.diags.len(), 2);
        assert!(r.diags.iter().all(|d| d.severity == Severity::Ignored));
    }

    #[test]
    fn errors_have_line_numbers_and_ignored_options() {
        let r = p("general:gaps_inn = 3\ninput:kb_layout = fr\n");
        assert_eq!(r.diags[0].severity, Severity::Error, "typo in an implemented section");
        assert_eq!(
            r.diags[1].severity,
            Severity::Ignored,
            "valid Hyprland option, not applicable"
        );
        let r = p(
            "general {\n gaps_in = abc\n}\nfoo = 1\ndecoration:blur:enabled = true\nbind = SUPER, Q, nope,\n\
                   monitor = ,preferred,auto,1\ngeneral {\n",
        );
        let e: Vec<(usize, Severity)> = r.diags.iter().map(|d| (d.line, d.severity)).collect();
        assert!(e.contains(&(2, Severity::Error)));
        assert!(e.contains(&(4, Severity::Error)));
        assert!(e.contains(&(5, Severity::Ignored)));
        assert!(e.contains(&(6, Severity::Error)));
        assert!(e.contains(&(7, Severity::Ignored)));
        assert!(r.diags.iter().any(|d| d.msg.contains("missing '}'")));
    }

    #[test]
    fn animation_inheritance_and_styles() {
        let r = p(
            "animations {\n bezier = q, 0.1, 0.2, 0.3, 1\n animation = global, 1, 10, default\n\
                   animation = windows, 1, 3, q\n animation = workspaces, 0\n}\n",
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
 animation = windowsCycle, 1, 8, q
}
");
        assert!((r.config.cycle_anim.duration_ms - 800.0).abs() < 1e-6);
        assert_eq!(r.config.cycle_anim.curve, CubicBezier::new(0.1, 0.2, 0.3, 1.0));
        let r = p("animations {\n enabled = no\n}\n");
        assert!(!r.config.move_anim.enabled);
    }

    #[test]
    fn notitle_rule() {
        // (Saved with a byte order mark, as some editors do.)
        let r = p("\u{feff}windowrulev2 = notitle, class:^notepad$\n");
        assert_eq!(r.errors().count(), 0);
        assert_eq!(r.config.rules[0].effect, RuleEffect::NoTitle);
    }

    #[test]
    fn window_rule_without_matcher_is_an_error() {
        // A forgotten matcher must not make the rule apply to every window.
        let r = p("windowrulev2 = float,\nwindowrulev2 = notitle, class:\nwindowrulev2 = pin, title:  \n");
        assert_eq!(r.errors().count(), 3);
        assert!(r.config.rules.is_empty());
    }

    #[test]
    fn window_rule_with_two_effects_is_an_error() {
        let r = p("windowrulev2 = float notitle, class:^a$
windowrulev2 = workspace 2 loud, class:^a$
                   windowrulev2 = workspace 2 silent, class:^a$
windowrulev2 = size 50% 600, class:^a$
");
        assert_eq!(r.errors().count(), 2);
        assert_eq!(r.config.rules.len(), 2);
    }

    #[test]
    fn window_rules() {
        let r = p("windowrulev2 = float, class:^(notepad|Calc)$\nwindowrulev2 = size 50% 600, class:^notepad$, title:Untitled\n\
                   windowrule = workspace 3 silent, ^(Spotify)$\nwindowrulev2 = opacity 0.9, class:.*\n\
                   windowrulev2 = move 10 20, class:^a{1,2}$\n");
        assert_eq!(
            r.errors().count(),
            0,
            "{:?}",
            r.diags.iter().map(|d| d.to_string()).collect::<Vec<_>>()
        );
        assert_eq!(r.config.rules.len(), 4);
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
        let s = WinInfo {
            class: "Spotify",
            title: "",
            wclass: "",
            floating: false,
        };
        assert_eq!(
            r.config.rules_for(&s),
            vec![RuleEffect::Workspace { n: 3, silent: true }]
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
        assert_eq!(bad.errors().count(), 1);
        assert_eq!(bad.config.language, Language::Auto);
    }

    #[test]
    fn rules_added_since_a_reload() {
        let before = p("windowrulev2 = float, class:^notepad$\nwindowrulev2 = pin, class:^ms-teams$\n");
        let after = p(
            "windowrulev2 = float, class:^notepad$\nwindowrulev2 = pin, class:^(ms-teams|mstsc)$\n\
                       windowrulev2 = center, class:^notepad$\n",
        );
        let added = after.config.rules_added_since(&before.config);
        // The unchanged rule is not applied again; the changed and the new one are.
        assert_eq!(added.len(), 2);
        assert_eq!(added[0].effect, RuleEffect::Pin);
        assert_eq!(added[1].effect, RuleEffect::Center);
        assert!(before.config.rules_added_since(&before.config).is_empty());
    }

    #[test]
    fn source_files() {
        let r = parse(
            "source = extra.conf\ngeneral:gaps_in = 9\n",
            Path::new("C:/cfg/main.conf"),
            &|path| {
                assert!(path.ends_with("extra.conf"));
                Ok("general:gaps_out = 11\n".into())
            },
        );
        assert_eq!(r.config.gaps, Gaps { inner: 9, outer: 11 });
        assert_eq!(r.files.len(), 2);
    }
}
