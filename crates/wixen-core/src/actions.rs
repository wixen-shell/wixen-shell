//! Hyprland dispatchers (`bind = MODS, KEY, dispatcher, arg` / `wxm dispatch`).

use crate::geom::Direction;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WsTarget {
    Id(i32),
    /// `+1` / `-1`: numeric neighbour (created if needed).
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
    Index(usize),
    Relative(i32),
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
    /// tiles are minimized, and one restored takes its place. Again: off, they come back.
    Focus,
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
    /// Show Windows' hidden taskbar for a moment (`wixen:hide_taskbar`), or hide it again.
    ToggleTaskbar,
    /// Show the focused (floating) window on every workspace of its monitor, or stop.
    Pin,
    /// Minimize the focused window (Wixen-Shell; Hyprland has no minimize).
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
    // m+1 / r+1: relative on the monitor's channel (creating past the end when allowed).
    if let Some(r) = a.strip_prefix('m').or_else(|| a.strip_prefix('r')) {
        if r.starts_with('+') || r.starts_with('-') {
            return r
                .parse::<i32>()
                .map(WsTarget::Relative)
                .map_err(|_| format!("bad workspace '{a}'"));
        }
    }
    if let Some(r) = a.strip_prefix('e') {
        if r.starts_with('+') || r.starts_with('-') {
            return r
                .parse::<i32>()
                .map(WsTarget::RelativeExisting)
                .map_err(|_| format!("bad workspace '{a}'"));
        }
    }
    if a.starts_with('+') || a.starts_with('-') {
        return a
            .parse::<i32>()
            .map(WsTarget::Relative)
            .map_err(|_| format!("bad workspace '{a}'"));
    }
    match a.parse::<i32>() {
        Ok(n) if n >= 1 => Ok(WsTarget::Id(n)),
        _ => Err(format!("bad workspace '{a}'")),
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
        "reload" | "forcerendererreload" => Action::Reload,
        "workspace" => Action::Workspace(parse_ws(arg)?),
        "movetoworkspace" => Action::MoveToWorkspace(parse_ws(arg)?),
        "movetoworkspacesilent" => Action::MoveToWorkspaceSilent(parse_ws(arg)?),
        "movefocus" => Action::MoveFocus(parse_dir(arg)?),
        "movewindow" => Action::MoveWindow(parse_dir(arg)?),
        "swapwindow" => Action::SwapWindow(parse_dir(arg)?),
        "togglefloating" => Action::ToggleFloating,
        "fullscreen" => match arg {
            "" | "0" => Action::Fullscreen,
            "1" => return Err("'fullscreen 1' is now 'focus'".into()),
            _ => return Err(format!("bad fullscreen mode '{arg}'")),
        },
        "focus" => Action::Focus,
        "togglesplit" => Action::ToggleSplit,
        "resizeactive" => {
            let mut it = arg.split_whitespace().map(|s| s.parse::<i32>());
            match (it.next(), it.next()) {
                (Some(Ok(x)), Some(Ok(y))) => Action::ResizeActive(x, y),
                _ => return Err(format!("resizeactive expects 'X Y', got '{arg}'")),
            }
        }
        "focusmonitor" => Action::FocusMonitor(if let Some(d) = Direction::parse(arg) {
            MonTarget::Dir(d)
        } else if arg.starts_with('+') || arg.starts_with('-') {
            MonTarget::Relative(arg.parse().map_err(|_| format!("bad monitor '{arg}'"))?)
        } else {
            MonTarget::Index(arg.parse().map_err(|_| format!("bad monitor '{arg}'"))?)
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
        "rotateworkspaces" => Action::RotateWorkspaces(match arg {
            "" => 1,
            _ => arg
                .parse()
                .ok()
                .filter(|n| *n != 0)
                .ok_or_else(|| format!("bad rotation '{arg}' (+1 or -1)"))?,
        }),
        "dock" => Action::Dock(
            arg.parse()
                .ok()
                .filter(|n| (1..=10).contains(n))
                .ok_or_else(|| format!("bad dock position '{arg}' (1 to 10)"))?,
        ),
        "savesnapshot" => Action::SaveSnapshot(parse_snapshot(arg)?),
        "snapshot" => Action::Snapshot(parse_snapshot(arg)?),
        "deletesnapshot" => Action::DeleteSnapshot(parse_snapshot(arg)?),
        other => return Err(format!("unknown dispatcher '{other}'")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_dispatchers() {
        assert_eq!(parse("workspace", "3"), Ok(Action::Workspace(WsTarget::Id(3))));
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
        assert_eq!(parse("fullscreen", "0"), Ok(Action::Fullscreen));
        assert!(parse("fullscreen", "1").is_err());
        assert_eq!(parse("focus", ""), Ok(Action::Focus));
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
        assert_eq!(parse("savesnapshot", "1"), Ok(Action::SaveSnapshot(1)));
        assert_eq!(parse("snapshot", "12"), Ok(Action::Snapshot(12)));
        assert_eq!(parse("deletesnapshot", "3"), Ok(Action::DeleteSnapshot(3)));
        assert!(parse("snapshot", "0").is_err() && parse("snapshot", "").is_err());
        assert!(parse("workspace", "0").is_err());
        assert!(parse("nope", "").is_err());
    }
}
