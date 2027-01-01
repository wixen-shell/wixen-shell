//! Dispatchers (`bind = MODS, KEY, dispatcher, arg` / `wxm dispatch`).

use crate::geom::Direction;
use crate::layout::Mode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WsTarget {
    /// N-th workspace of the focused monitor, as shown at that moment (bar, overview, launcher):
    /// never from the config, where workspaces come and go.
    Index(i32),
    /// `+1` / `-1`: next / previous workspace on the focused monitor (created past the end).
    Relative(i32),
    /// `e+1` / `e-1`: next/previous existing workspace on the focused monitor.
    RelativeExisting(i32),
    Previous,
    /// A new workspace at the end of the focused monitor's channel (unless the current one is empty).
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MonTarget {
    Dir(Direction),
    Relative(i32),
}

/// `wallpaper ...`: the Windows Spotlight wallpapers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WallpaperCmd {
    /// `next` (the default): the next picture (forward in the history first).
    Next,
    /// `prev`: back in the history.
    Previous,
    /// `favorite [ID]`: star the picture shown, or unstar it; or that one, shown or to come.
    Favorite(Option<String>),
    /// `ban [ID]`: never show the picture shown again, and go to the next; or that one, shown or to
    /// come.
    Ban(Option<String>),
    /// `restore ID`: this banned picture is back among those already shown.
    Restore(String),
    /// `gallery`: the pictures in a strip over the windows, or put away.
    Gallery,
    /// `info`: open the page about the picture shown.
    Info,
    /// `pause`: stop changing the picture on a timer, or start again.
    Pause,
    /// `folder`: open the folder of the pictures.
    Folder,
    /// `show ID`: show this picture (a favorite, from the launcher, or one to come).
    Show(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Exec(String),
    KillActive,
    Exit,
    Reload,
    Workspace(WsTarget),
    MoveToWorkspace(WsTarget),
    MoveToWorkspaceSilent(WsTarget),
    MoveFocus(Direction),
    MoveWindow(Direction),
    SwapWindow(Direction),
    ToggleFloating,
    /// The focused window covers its whole monitor (bar included).
    Fullscreen,
    /// `focus`: the focused window's workspace keeps one tile, the focused window; the other
    /// tiles are minimized, and one restored takes its place. Again: they come back, in the mode it
    /// had before. A floating window is only enlarged to that place, until it is moved or resized.
    Focus,
    /// `layout MODE`: how the shown workspace places its windows; `layout`: the next mode.
    Layout(Option<Mode>),
    ToggleSplit,
    ResizeActive(i32, i32),
    FocusMonitor(MonTarget),
    CycleNext {
        prev: bool,
    },
    /// `cyclefloating`: the floating window on top of the workspace's pile goes to the bottom, the
    /// next one gets the focus (`prev`: the bottom one comes back on top), like a deck of cards.
    CycleFloating {
        prev: bool,
    },
    /// Open (or close) the launcher, with this text already typed (`launcher`, `launcher =`...).
    Launcher(String),
    /// Show Windows' hidden taskbar (without the dock), or hide it again.
    ToggleTaskbar,
    /// Show the focused (floating) window on every workspace of its monitor, or stop.
    Pin,
    /// Minimize the focused window.
    Minimize,
    /// `togglepinned`: minimize the pinned windows shown on the focused monitor, or, none shown,
    /// bring back those it minimized there last time.
    TogglePinned,
    /// Switch between Wixen-Shell and plain Windows (`toggleclassic`): Wixen-Shell lets go of every
    /// window, the bars and its Windows settings, and takes them back the next time.
    ToggleClassic,
    /// Open (or close) the workspace overview of the monitor under the mouse.
    Overview,
    /// `rotateworkspaces +1`: the workspace shown on each monitor moves to the next monitor to the
    /// right, the rightmost one to the leftmost (`-1`: to the left), with all its windows. Only
    /// the sign counts: one monitor per call.
    RotateWorkspaces(i32),
    /// `scrollcolumns +1`: the `scrolling` workspace of the focused monitor scrolls to the next column
    /// (`-1`: to the one before). Only the sign counts.
    ScrollColumns(i32),
    /// `dock N` (1 to 10): open a new window of the dock's N-th application.
    Dock(usize),
    /// Go to the window that last asked for attention (flashing), on its workspace.
    FocusUrgent,
    /// `appview`: the view of the focused window's application's windows (as from its dock
    /// icon), on its monitor; or close it.
    AppView,
    /// `savesnapshot N`: remember the workspace shown on each monitor, and the focused monitor, as
    /// snapshot N (replacing it).
    SaveSnapshot(u8),
    /// `snapshot N`: show again the workspaces snapshot N remembers, on every monitor at once,
    /// focus on the monitor that had it. A monitor whose workspace is gone keeps what it shows.
    Snapshot(u8),
    /// `deletesnapshot N`: forget snapshot N.
    DeleteSnapshot(u8),
    Wallpaper(WallpaperCmd),
}

impl Action {
    /// Acts on the focused window (a click bind needs a window under the cursor for it).
    pub fn acts_on_window(&self) -> bool {
        matches!(
            self,
            Action::KillActive
                | Action::MoveToWorkspace(_)
                | Action::MoveToWorkspaceSilent(_)
                | Action::MoveWindow(_)
                | Action::SwapWindow(_)
                | Action::ToggleFloating
                | Action::Fullscreen
                | Action::Focus
                | Action::ToggleSplit
                | Action::ResizeActive(..)
                | Action::Pin
                | Action::Minimize
        )
    }
}

fn parse_ws(arg: &str) -> Result<WsTarget, String> {
    let a = arg.trim();
    if a == "previous" {
        return Ok(WsTarget::Previous);
    }
    if a == "empty" {
        return Ok(WsTarget::Empty);
    }
    let (existing, r) = a.strip_prefix('e').map_or((false, a), |r| (true, r));
    match r.parse::<i32>() {
        Ok(n) if n != 0 && (r.starts_with('+') || r.starts_with('-')) => Ok(if existing {
            WsTarget::RelativeExisting(n)
        } else {
            WsTarget::Relative(n)
        }),
        _ => Err(format!("bad workspace '{a}' (+1, -1, e+1, e-1, previous or empty)")),
    }
}

fn parse_snapshot(arg: &str) -> Result<u8, String> {
    arg.parse()
        .ok()
        .filter(|n| *n >= 1)
        .ok_or_else(|| format!("bad snapshot '{arg}' (1 to 255)"))
}

fn parse_dir(arg: &str) -> Result<Direction, String> {
    Direction::parse(arg).ok_or_else(|| format!("bad direction '{}'", arg.trim()))
}

/// A way to go: `+1` (also without argument) or `-1`.
fn step(arg: &str) -> Result<i32, String> {
    match arg {
        "" => Ok(1),
        _ => arg
            .parse()
            .ok()
            .filter(|n| *n != 0)
            .ok_or_else(|| format!("bad step '{arg}' (+1 or -1)")),
    }
}

pub fn parse(dispatcher: &str, arg: &str) -> Result<Action, String> {
    let arg = arg.trim();
    Ok(match dispatcher.trim().to_ascii_lowercase().as_str() {
        "exec" => {
            if arg.is_empty() {
                return Err("exec needs a command".into());
            }
            Action::Exec(arg.to_string())
        }
        "killactive" => Action::KillActive,
        "exit" => Action::Exit,
        "reload" => Action::Reload,
        "workspace" => Action::Workspace(parse_ws(arg)?),
        "movetoworkspace" => Action::MoveToWorkspace(parse_ws(arg)?),
        "movetoworkspacesilent" => Action::MoveToWorkspaceSilent(parse_ws(arg)?),
        "movefocus" => Action::MoveFocus(parse_dir(arg)?),
        "movewindow" => Action::MoveWindow(parse_dir(arg)?),
        "swapwindow" => Action::SwapWindow(parse_dir(arg)?),
        "togglefloating" => Action::ToggleFloating,
        "fullscreen" if arg.is_empty() => Action::Fullscreen,
        "fullscreen" => return Err(format!("fullscreen takes no argument, got '{arg}'")),
        "focus" => Action::Focus,
        "layout" if arg.is_empty() => Action::Layout(None),
        "layout" => Action::Layout(Some(
            Mode::parse(arg).ok_or_else(|| format!("bad layout '{arg}' (dwindle, master, scrolling, focus or floating)"))?,
        )),
        "togglesplit" => Action::ToggleSplit,
        "resizeactive" => {
            let mut it = arg.split_whitespace().map(|s| s.parse::<i32>());
            match (it.next(), it.next()) {
                (Some(Ok(x)), Some(Ok(y))) => Action::ResizeActive(x, y),
                _ => return Err(format!("resizeactive expects 'X Y', got '{arg}'")),
            }
        }
        "focusmonitor" => Action::FocusMonitor(match Direction::parse(arg) {
            Some(d) => MonTarget::Dir(d),
            None => MonTarget::Relative(
                arg.parse()
                    .ok()
                    .filter(|n| *n != 0 && (arg.starts_with('+') || arg.starts_with('-')))
                    .ok_or_else(|| format!("bad monitor '{arg}' (l, r, u, d, +1 or -1)"))?,
            ),
        }),
        "cyclenext" => Action::CycleNext { prev: arg == "prev" },
        "cyclefloating" => Action::CycleFloating { prev: arg == "prev" },
        "launcher" => Action::Launcher(arg.to_string()),
        "toggletaskbar" => Action::ToggleTaskbar,
        "pin" => Action::Pin,
        "minimize" => Action::Minimize,
        "togglepinned" => Action::TogglePinned,
        "toggleclassic" => Action::ToggleClassic,
        "overview" => Action::Overview,
        "focusurgent" => Action::FocusUrgent,
        "appview" => Action::AppView,
        "rotateworkspaces" => Action::RotateWorkspaces(step(arg)?),
        "scrollcolumns" => Action::ScrollColumns(step(arg)?),
        "dock" => Action::Dock(
            arg.parse()
                .ok()
                .filter(|n| (1..=10).contains(n))
                .ok_or_else(|| format!("bad dock position '{arg}' (1 to 10)"))?,
        ),
        "savesnapshot" => Action::SaveSnapshot(parse_snapshot(arg)?),
        "snapshot" => Action::Snapshot(parse_snapshot(arg)?),
        "deletesnapshot" => Action::DeleteSnapshot(parse_snapshot(arg)?),
        "wallpaper" => Action::Wallpaper(match arg.split_once(' ').unwrap_or((arg, "")) {
            ("" | "next", _) => WallpaperCmd::Next,
            ("prev", _) => WallpaperCmd::Previous,
            ("favorite", id) => WallpaperCmd::Favorite(Some(id.trim().to_string()).filter(|id| !id.is_empty())),
            ("ban", id) => WallpaperCmd::Ban(Some(id.trim().to_string()).filter(|id| !id.is_empty())),
            ("restore", id) if !id.trim().is_empty() => WallpaperCmd::Restore(id.trim().to_string()),
            ("gallery", _) => WallpaperCmd::Gallery,
            ("info", _) => WallpaperCmd::Info,
            ("pause", _) => WallpaperCmd::Pause,
            ("folder", _) => WallpaperCmd::Folder,
            ("show", id) if !id.trim().is_empty() => WallpaperCmd::Show(id.trim().to_string()),
            _ => {
                return Err(format!(
                    "bad wallpaper command '{arg}' (next, prev, gallery, favorite [ID], ban [ID], restore ID, info, pause, folder or show ID)"
                ))
            }
        }),
        other => return Err(format!("unknown dispatcher '{other}'")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_dispatchers() {
        // Workspaces come and go: none is reached by its number.
        assert!(parse("workspace", "3").is_err() && parse("movetoworkspace", "2").is_err());
        assert!(parse("workspace", "m+1").is_err() && parse("workspace", "+0").is_err());
        assert_eq!(parse("workspace", "+1"), Ok(Action::Workspace(WsTarget::Relative(1))));
        assert_eq!(
            parse("focusmonitor", "-1"),
            Ok(Action::FocusMonitor(MonTarget::Relative(-1)))
        );
        assert!(parse("focusmonitor", "1").is_err());
        assert_eq!(
            parse("workspace", "e+1"),
            Ok(Action::Workspace(WsTarget::RelativeExisting(1)))
        );
        assert_eq!(parse("workspace", "-1"), Ok(Action::Workspace(WsTarget::Relative(-1))));
        assert_eq!(parse("movefocus", "l"), Ok(Action::MoveFocus(Direction::Left)));
        assert_eq!(parse("resizeactive", "-20 0"), Ok(Action::ResizeActive(-20, 0)));
        assert_eq!(
            parse("exec", "wt.exe -p PowerShell"),
            Ok(Action::Exec("wt.exe -p PowerShell".into()))
        );
        assert_eq!(parse("fullscreen", ""), Ok(Action::Fullscreen));
        assert!(parse("fullscreen", "0").is_err());
        assert_eq!(parse("focus", ""), Ok(Action::Focus));
        assert_eq!(parse("layout", ""), Ok(Action::Layout(None)));
        assert_eq!(parse("layout", "master"), Ok(Action::Layout(Some(Mode::Master))));
        assert_eq!(parse("layout", "scrolling"), Ok(Action::Layout(Some(Mode::Scrolling))));
        assert_eq!(parse("layout", "floating"), Ok(Action::Layout(Some(Mode::Floating))));
        assert!(parse("layout", "spiral").is_err());
        assert_eq!(parse("launcher", ""), Ok(Action::Launcher(String::new())));
        assert_eq!(parse("launcher", "="), Ok(Action::Launcher("=".into())));
        assert_eq!(parse("toggleclassic", ""), Ok(Action::ToggleClassic));
        assert_eq!(parse("overview", ""), Ok(Action::Overview));
        assert_eq!(parse("appview", ""), Ok(Action::AppView));
        assert_eq!(parse("focusurgent", ""), Ok(Action::FocusUrgent));
        assert_eq!(parse("togglepinned", ""), Ok(Action::TogglePinned));
        assert_eq!(parse("cyclefloating", "prev"), Ok(Action::CycleFloating { prev: true }));
        assert_eq!(parse("rotateworkspaces", "+1"), Ok(Action::RotateWorkspaces(1)));
        assert_eq!(parse("rotateworkspaces", "-1"), Ok(Action::RotateWorkspaces(-1)));
        assert_eq!(parse("dock", "10"), Ok(Action::Dock(10)));
        assert!(parse("dock", "0").is_err() && parse("dock", "11").is_err());
        assert!(parse("rotateworkspaces", "0").is_err());
        assert_eq!(parse("scrollcolumns", "-1"), Ok(Action::ScrollColumns(-1)));
        assert_eq!(parse("savesnapshot", "1"), Ok(Action::SaveSnapshot(1)));
        assert_eq!(parse("snapshot", "12"), Ok(Action::Snapshot(12)));
        assert_eq!(parse("deletesnapshot", "3"), Ok(Action::DeleteSnapshot(3)));
        assert!(parse("snapshot", "0").is_err() && parse("snapshot", "").is_err());
        assert_eq!(parse("wallpaper", ""), Ok(Action::Wallpaper(WallpaperCmd::Next)));
        assert_eq!(
            parse("wallpaper", "ban"),
            Ok(Action::Wallpaper(WallpaperCmd::Ban(None)))
        );
        assert_eq!(
            parse("wallpaper", "ban 123"),
            Ok(Action::Wallpaper(WallpaperCmd::Ban(Some("123".into()))))
        );
        assert_eq!(
            parse("wallpaper", "show 123"),
            Ok(Action::Wallpaper(WallpaperCmd::Show("123".into())))
        );
        let does = |arg| parse("wallpaper", arg);
        assert_eq!(does("gallery"), Ok(Action::Wallpaper(WallpaperCmd::Gallery)));
        assert_eq!(does("favorite"), Ok(Action::Wallpaper(WallpaperCmd::Favorite(None))));
        assert_eq!(
            does("restore 123"),
            Ok(Action::Wallpaper(WallpaperCmd::Restore("123".into())))
        );
        assert!(["show", "restore", "nope"].iter().all(|arg| does(arg).is_err()));
        assert!(parse("nope", "").is_err());
    }
}
