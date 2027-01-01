//! English texts.

use super::Texts;
use crate::sys::power::Flow;
use wixen_core::actions::{Action, MonTarget, WallpaperCmd, WsTarget};
use wixen_core::config::{DockSide, DockVisible};
use wixen_core::geom::Direction;
use wixen_core::layout::Mode;
use wixen_core::wm::NoticeKind;

/// "1 window", "3 windows".
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub static TEXTS: Texts = Texts {
    action,
    already_running: "Wixen-Shell is already running (icon in the notification area).",
    needs_administrator: "Wixen-Shell runs as administrator, and this Windows account is not one.",
    config_errors: |n| {
        format!(
            "Wixen-Shell: {}",
            plural(n, "configuration error", "configuration errors")
        )
    },
    more_errors: |n| format!("… and {n} more (see the log)"),
    config_reloaded: "Wixen-Shell: configuration reloaded",
    taskbar_on_top: &[
        "Wixen-Shell: Windows' taskbar is at the top, where Windows refuses to hide it automatically",
        "(its space stays reserved). Move it to the bottom: Settings > Personalization > Taskbar.",
    ],
    classic_paused: "Wixen-Shell paused: classic Windows",
    active_again: "Wixen-Shell active",
    autostart_on: "Wixen-Shell: will start with Windows",
    autostart_off: "Wixen-Shell: automatic start turned off",
    autostart_failed: |e| format!("Wixen-Shell: could not change the automatic start ({e})"),
    monitors_changed: |n, added, removed| {
        format!(
            "Wixen-Shell: {} ({added} added, {removed} removed)",
            plural(n, "monitor", "monitors")
        )
    },
    room: |kind, app, n| match kind {
        NoticeKind::Elsewhere => format!("{app}: placed elsewhere, not enough room here"),
        NoticeKind::Waiting => format!("Workspace {n} is full: {app} floats until there is room"),
        NoticeKind::Tiled => format!("{app}: back in the tiling"),
        NoticeKind::NewWorkspace => format!("Workspace {n} is full: {app} opened on the new workspace {}", n + 1),
        NoticeKind::Kept => format!("{app}: stays floating"),
    },

    reload_config: "Reload the configuration",
    open_config: "Open the configuration",
    open_log: "Open the log",
    classic_windows: "Classic Windows (Wixen-Shell paused)",
    start_with_windows: "Start with Windows",
    quit: "Quit Wixen-Shell",
    whats_new: "What's new",
    check_updates: "Check for updates",

    whats_new_title: |v| format!("What's new in Wixen-Shell {v}"),
    close: "Close",
    replace_config: "Replace my config",
    folder_empty: "(empty)",
    folder_missing: "Folder not found",
    update_config: "Update my config",
    config_choice: "The default configuration changed: **Update my config** brings its changes into yours and keeps what you changed; **Replace my config** puts it in place, yours kept as a copy.",

    update_title: |v| format!("Wixen-Shell {v} is available"),
    install: "Install",
    later: "Later",
    update_downloading: |v| format!("Wixen-Shell: downloading {v}, the installation follows"),
    update_failed: |e| format!("Wixen-Shell: the update failed ({e})"),
    up_to_date: |v| format!("Wixen-Shell {v} is up to date"),
    check_failed: |e| format!("Wixen-Shell: could not check for updates ({e})"),
    config_replaced: |copy| format!("Wixen-Shell: default configuration in place, yours is kept as {copy}"),
    config_not_replaced: |e| format!("Wixen-Shell: the configuration was not replaced ({e})"),
    config_updated: |copy, n| {
        match n {
        0 => format!("Wixen-Shell: configuration updated, the former one is kept as {copy}"),
        1 => format!("Wixen-Shell: configuration updated, one change of yours kept against the default's (look for \"Wixen-Shell\" in it); the former one is kept as {copy}"),
        n => format!("Wixen-Shell: configuration updated, {n} changes of yours kept against the default's (look for \"Wixen-Shell\" in it); the former one is kept as {copy}"),
    }
    },
    config_not_updated: |e| format!("Wixen-Shell: the configuration was not updated ({e})"),
    conflict_default: |v| format!("Wixen-Shell {v}: the default configuration has instead"),
    conflict_removed: |v| format!("Wixen-Shell {v}: the default configuration removes the lines above"),

    about: "About",
    about_title: "About Wixen-Shell",
    welcome_title: "Welcome to Wixen-Shell",
    welcome_intro: "A desktop shell and a dynamic tiling window manager for Windows 11.",
    welcome_points: [
        "**Dynamic tiling**: windows are laid out side by side as they open and close, with no overlapping \
        and no lost window. Each monitor has its own workspaces, created and removed as you need them.",
        "**Desktop shell**: a bar on each monitor, a launcher on the `Win` key, a dock, an overview of your \
        workspaces, and panels for the network, the volume, what is playing and your session.",
        "**Fluidity**: every change of layout, workspace or window is animated at the refresh rate of the \
        screen.",
    ],
    welcome_restore: "Quitting Wixen-Shell puts every window and every Windows setting back.",
    welcome_keys: "The essentials",
    essentials: [
        "the launcher: applications, files, open windows, commands, calculations",
        "go to the window in that direction",
        "move the window",
        "previous / next workspace",
        "every workspace at a glance",
        "float the window, or tile it again",
        "close the window",
        "every shortcut, searchable",
        "classic Windows, and back",
        "quit Wixen-Shell (every window is put back)",
    ],
    arrows: "arrows",
    key_line: |keys, what| format!("`{keys}`: {what}"),
    welcome_config_heading: "Make it yours",
    welcome_config: |path| {
        format!(
            "Shortcuts, animations, bar, window rules: everything is in `{path}`, applied as soon as you save \
            it; an error is shown with its line. The tray icon's menu opens it, and `Win+K` shows your \
            shortcuts. `wxm` drives Wixen-Shell from a terminal or a script."
        )
    },
    about_footer: |v| format!("Wixen-Shell {v} · GPL-3.0-or-later · github.com/wixen-shell/wixen-shell"),
    lets_go: "Let's go",

    guide: "Customize the layout",
    guide_title: "Layout of the bar and the dock",
    guide_rows: [
        "Bar and dock",
        "Dock position",
        "Dock length",
        "Dock always visible",
        "Applications not pinned",
    ],
    guide_options: [
        &["Detached", "Attached to the edges"],
        &["Left", "Bottom", "Right"],
        &["Fitted", "Whole edge"],
        &["No", "Main monitor", "Active monitor", "All"],
        &["All", "The monitor's own"],
    ],
    guide_yes: "Yes",
    guide_attached: "The whole edge when attached to it",
    guide_one_dock: "All: there is a single dock",
    guide_caption: |side, visible, several| {
        let edge = match side {
            DockSide::Left => "left",
            DockSide::Bottom => "bottom",
            DockSide::Right => "right",
        };
        match visible {
            DockVisible::Off => format!(
                "The dock shows over the windows (dashed) with the mouse on the {edge} edge of the screen, or when no \
                window covers its place."
            ),
            DockVisible::Primary if several => format!(
                "The dock stays on the {edge} edge of the main monitor, its place kept free of windows. The other \
                monitors have none."
            ),
            DockVisible::Active if several => format!(
                "The dock stays on the {edge} edge of the active monitor, its place kept free of windows. It follows \
                it from one monitor to another, and its place with it."
            ),
            _ if several => {
                format!("The dock stays on the {edge} edge of each monitor, its place kept free of windows.")
            }
            _ => format!("The dock stays on the {edge} edge of the screen, its place kept free of windows."),
        }
    },
    apply: "Apply",

    toggle_floating: "Toggle floating / tiled",
    fullscreen: "Fullscreen",
    focus: "Focus (the other tiled windows minimize)",
    toggle_split: "Flip the split",
    close_window: "Close the active window",
    new_workspace: "New workspace",
    previous_workspace: "Previous workspace",
    workspace_overview: "Overview of the workspaces",

    lock: ("Lock", "System · lock the session"),
    sleep: ("Sleep", "System · sleep"),
    restart: ("Restart", "System · restart the computer"),
    shut_down: ("Shut down", "System · shut down the computer"),
    sign_out: ("Sign out", "System · close the session"),

    application: "Application",
    store_application: "Store application",
    window_subtitle: |exe, minimized| {
        if minimized {
            format!("Window · {exe} · minimized")
        } else {
            format!("Window · {exe}")
        }
    },
    minimized: "Minimized",
    workspace_n: |n| format!("Workspace {n}"),
    snapshot_tip: |n| format!("Snapshot {n}: click to show it again, right click to forget it"),
    layout: layout_name,
    layout_tip: |mode, n| match n {
        0 => layout_name(mode).into(),
        _ => {
            let s = if n > 1 { "s" } else { "" };
            format!("{}: {n} minimized window{s}", layout_name(mode))
        }
    },
    monitor_workspace: |m, n| format!("Monitor {m} · Workspace {n}"),
    wallpaper_item: |c, on| match c {
        WallpaperCmd::Next => "Next",
        WallpaperCmd::Previous => "Previous",
        WallpaperCmd::Favorite(_) if on => "Remove from favorites",
        WallpaperCmd::Favorite(_) => "Add to favorites",
        WallpaperCmd::Restore(_) => "Show again",
        WallpaperCmd::Gallery => "Gallery",
        WallpaperCmd::Ban(_) => "Never show again",
        WallpaperCmd::Info => "Learn more",
        WallpaperCmd::Pause if on => "Resume the changes",
        WallpaperCmd::Pause => "Pause the changes",
        WallpaperCmd::Folder => "Open the folder",
        WallpaperCmd::Show(_) => "Show",
    },
    favorite_wallpaper: "Favorite wallpaper",
    wallpaper_paused: "Changes paused",
    wallpaper_filters: ["All", "Favorites", "Excluded"],
    wallpaper_upcoming: "Coming up",
    wallpaper_offline: "The picture cannot be downloaded",
    wallpaper_none: "No new picture is large enough",
    wikipedia: "Wikipedia",
    wikipedia_search_url: "https://en.wikipedia.org/w/index.php?search=",
    search_on: |q, site| format!("Search “{q}” on {site}"),
    run_quoted: |what| format!("Run “{what}”"),
    open_target: |what| format!("Open {what}"),
    folder: "Folder",
    file: "File",
    type_calculation: "Type a calculation",
    calculation_help: "+ − × ÷ ^ %, parentheses, sqrt, sin, ln, pi…",
    incomplete_expression: "Incomplete expression",
    calculation_subtitle: "Calculation · Enter: copy the result",
    type_command: "Type a command",
    command_help: "Run like Win+R · Ctrl+Enter: as administrator",
    command_subtitle: "Command · Ctrl+Enter: as administrator",
    dispatcher_subtitle: "Wixen-Shell dispatcher",
    type_web_search: "Type a web search",
    web_search_help: "Or: g, yt, w, gh, ddg, maps followed by a space",

    search_placeholder: "Search applications, files, commands…",
    press_enter_to_confirm: "Press Enter again to confirm",
    results: |n| plural(n, "result", "results"),
    to_workspace: |n| format!("→ Workspace {n}"),
    to_new_workspace: "→ New workspace",
    modes: [
        ("Web", "Keep typing after the ?"),
        ("Files", "By their names, or the latest ones"),
        ("Windows", "The open ones"),
        ("Calculator", "+ − × ÷ ^ %, parentheses, sqrt, sin, ln, pi…"),
        ("Command", "Run like Win+R"),
        ("System", "Lock, sleep, restart, shut down, sign out"),
        ("Shortcuts", "The keys, and what they do"),
        ("Wallpapers", "Your favorites"),
        ("Share", "Your screen, with another Wixen-Shell user"),
        ("Wixen-Shell", "Its commands, its configuration, its log"),
    ],
    mode_list: "Modes",
    all_modes: "all modes",
    share_screen: ("Share my screen", "With another Wixen-Shell user on the network"),
    share_with: |ip| format!("Share my screen with {ip}"),
    share_stop: |n| format!("Stop sharing with {n}"),
    no_peers: (
        "No other Wixen-Shell on the network",
        "They show here while they run on a private network; or type an IP address",
    ),
    share_asking: |n| format!("Wixen-Shell: waiting for {n} to accept…"),
    share_started: |n| format!("Wixen-Shell: your screen is shared with {n}"),
    share_refused: |n| format!("Wixen-Shell: {n} declined"),
    share_ended: |n| format!("Wixen-Shell: sharing with {n} ended"),
    share_failed: |n, e| format!("Wixen-Shell: cannot reach {n} ({e})"),
    share_view_ended: |n| format!("Wixen-Shell: {n} stopped sharing their screen"),
    share_request_title: "Screen sharing",
    share_request: |n, pc, ip| format!("**{n}** ({pc}, {ip}) wants to share their screen with you."),
    accept: "Accept",
    decline: "Decline",
    share_window_title: |n| format!("{n}'s screen"),
    no_favorite_wallpaper: (
        "No favorite wallpaper yet",
        "Middle click on the bar's wallpaper module stars the picture shown",
    ),
    dock_full: "The dock is full (10 applications): unpin one first",
    dock_new_window: "New window",
    dock_close_windows: "Close all windows",
    dock_reveal: "Open file location",
    dock_unpin: "Unpin from the dock",
    dock_pin: "Pin to the dock",
    dock_attach: |t| format!("Attach “{t}” to"),
    dock_detach: "Detach the attached windows",
    peek_minimized: "Minimized",
    enter: "Enter",
    enter_open: "open",
    enter_show: "show",
    enter_run: "run",
    enter_copy: "copy",
    enter_choose: "choose",
    key_admin: ("Ctrl+Enter", "admin"),
    key_new_workspace: ("Shift+Enter", "new workspace"),
    key_workspace: ("Tab", "workspace"),
    key_reveal: ("Alt+Enter", "folder"),

    new_workspace_short: "New workspace",
    empty: "empty",
    windows_count: |n| plural(n, "window", "windows"),
    overview_help: "Click: show  ·  Drag a window: move it  ·  Middle click / Delete: close  ·  Escape: back",

    workspace_shown: "shown",
    send_to_workspace: |n| format!("Send to workspace {n}"),
    send_to_new_workspace: "Send to a new workspace",
    float_window: "Float",
    tile_window: "Tile again",
    pin_window: "Pin to every workspace",
    unpin_window: "Unpin",
    network: "Network",
    not_connected: "Not connected",
    no_network_connection: "No network connection",
    internet_access: "Internet access",
    no_internet_access: "No Internet access",
    connected: "Connected",
    vpn_connected: "VPN connected",
    wifi_networks: "Wi-Fi networks",
    network_settings: "Network and Internet settings",
    sound: "Sound",
    output: "Output",
    volume_mixer: "Volume mixer",
    sound_settings: "Sound settings",
    audio_device: "Audio device",
    administrator: "Administrator",
    standard_user: "Standard user",

    power: "Power",
    battery_status: |b| match (b.flow, b.left) {
        (Flow::Charging, Some(s)) => format!("Charging, full in {}", duration(s)),
        (Flow::Charging, None) => "Charging".into(),
        (Flow::Full, _) => "Fully charged".into(),
        (Flow::Steady, _) => "Plugged in, not charging".into(),
        (Flow::Draining, _) => "Plugged in, but draining".into(),
        (Flow::OnBattery, Some(s)) => format!("{} left", duration(s)),
        (Flow::OnBattery, None) => "On battery".into(),
    },
    watts: super::watts,
    brightness_tip: |n| format!("Brightness {n} %"),
    power_mode: |plugged| format!("Power mode {}", if plugged { "plugged in" } else { "on battery" }),
    power_modes: ["Best power efficiency", "Balanced", "Best performance"],
    keep_screen_on: "Keep the screen on",
    screen_kept_on: "Screen kept on",
    energy_saver: "Energy saver",
    battery_health: "Battery health",
    battery_health_value: |h| match h.cycles {
        0 => format!("{} %", h.percent),
        n => format!("{} %, {}", h.percent, plural(n as usize, "cycle", "cycles")),
    },
    power_settings: "Power settings",
    on: "on",
    off: "off",

    dashboard_tabs: ["Calendar", "Performance", "Applications", "Network and disks"],
    week_n: |n| format!("Week {n}"),
    day_n: |n| format!("Day {n}"),
    signed_in_for: "Signed in for",
    duration,
    processor: "Processor",
    memory: "Memory",
    graphics_card: "Graphics card",
    disk: "Disk",
    cores: "Cores",
    processes: "Processes",
    threads: "Threads",
    handles: "Handles",
    memory_available: "Memory available",
    memory_cached: "Memory cached",
    memory_committed: "Memory committed",
    peak: |most| format!("peak {most}"),
    count: |n| super::count(n, ','),
    gigahertz: |v| format!("{v:.2} GHz"),
    percent: super::percent,
    size,
    rate: |bytes| format!("{}/s", size(bytes)),
    greediest: "Most demanding",
    received: "Received",
    sent: "Sent",
    since_opened: "Since this tab was opened",
    received_sent: |received, sent| format!("{} received, {} sent", size(received), size(sent)),
    disk_free: |free, all| format!("{} free of {}", size(free), size(all)),
    disk_activity: "Disk activity",
    read_written: |read, written| format!("Read {}/s · Write {}/s", size(read), size(written)),
    memory_used: |used, all| format!("{} of {} GB", super::gigabytes(used), super::gigabytes(all)),
    last_minute: "Last 60 seconds",
    task_manager: "Task Manager",
};

fn size(bytes: u64) -> String {
    super::size(bytes, ["KB", "MB", "GB", "TB"])
}

/// "1 h 50 min", "3 h", "8 min".
fn duration(secs: u32) -> String {
    match (secs / 3600, secs / 60 % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

fn layout_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Dwindle => "Dwindle",
        Mode::Master => "Master / stack",
        Mode::Scrolling => "Scrolling",
        Mode::Focus => "Focus",
        Mode::Floating => "Floating",
    }
}

fn workspace(t: &WsTarget) -> String {
    match t {
        WsTarget::Index(n) => format!("workspace {n}"),
        WsTarget::Relative(n) | WsTarget::RelativeExisting(n) if *n > 0 => "the next workspace".into(),
        WsTarget::Relative(_) | WsTarget::RelativeExisting(_) => "the previous workspace".into(),
        WsTarget::Previous => "the workspace shown before".into(),
        WsTarget::Empty => "a new workspace".into(),
    }
}

/// A key bind's action, as the launcher's list of shortcuts says it.
fn action(a: &Action) -> String {
    let t = &TEXTS;
    let dir = |d: &Direction, l: &str, r: &str, u: &str, b: &str| -> String {
        match d {
            Direction::Left => l,
            Direction::Right => r,
            Direction::Up => u,
            Direction::Down => b,
        }
        .into()
    };
    match a {
        Action::Exec(c) => format!("Run {c}"),
        Action::KillActive => t.close_window.into(),
        Action::Exit => t.quit.into(),
        Action::Reload => t.reload_config.into(),
        Action::Workspace(w) => format!("Go to {}", workspace(w)),
        Action::MoveToWorkspace(w) => format!("Move the window to {}", workspace(w)),
        Action::MoveToWorkspaceSilent(w) => format!("Send the window to {} (stay here)", workspace(w)),
        Action::MoveFocus(d) => dir(
            d,
            "Focus the window on the left",
            "Focus the window on the right",
            "Focus the window above",
            "Focus the window below",
        ),
        Action::MoveWindow(d) => dir(
            d,
            "Move the window left",
            "Move the window right",
            "Move the window up",
            "Move the window down",
        ),
        Action::SwapWindow(d) => dir(
            d,
            "Swap with the window on the left",
            "Swap with the window on the right",
            "Swap with the window above",
            "Swap with the window below",
        ),
        Action::ToggleFloating => t.toggle_floating.into(),
        Action::Fullscreen => t.fullscreen.into(),
        Action::Focus => t.focus.into(),
        Action::Layout(None) => "Next layout of the workspace".into(),
        Action::Layout(Some(mode)) => format!("Layout: {}", layout_name(*mode)),
        Action::ToggleSplit => t.toggle_split.into(),
        Action::ResizeActive(x, y) => match (x.signum(), y.signum()) {
            (-1, 0) => "Make the window narrower",
            (1, 0) => "Make the window wider",
            (0, -1) => "Make the window shorter",
            (0, 1) => "Make the window taller",
            _ => "Resize the window",
        }
        .into(),
        Action::FocusMonitor(MonTarget::Dir(d)) => dir(
            d,
            "Focus the monitor on the left",
            "Focus the monitor on the right",
            "Focus the monitor above",
            "Focus the monitor below",
        ),
        Action::FocusMonitor(MonTarget::Relative(n)) if *n > 0 => "Focus the next monitor".into(),
        Action::FocusMonitor(MonTarget::Relative(_)) => "Focus the previous monitor".into(),
        Action::CycleNext { prev: false } => "Focus the next window".into(),
        Action::CycleNext { prev: true } => "Focus the previous window".into(),
        Action::CycleFloating { prev: false } => "Turn the pile of floating windows".into(),
        Action::CycleFloating { prev: true } => "Turn the floating windows the other way".into(),
        Action::Launcher(s) => match s.chars().next() {
            None => "Open the launcher".into(),
            Some('@') => "Search the open windows".into(),
            Some('#') => "Show the keyboard shortcuts".into(),
            Some('*') => "Show the favorite wallpapers".into(),
            Some('/') => "Search the files".into(),
            Some('=') => "Open the calculator".into(),
            Some('>') => "Run a command".into(),
            Some(':') => "Wixen-Shell commands".into(),
            Some('!') => "System actions".into(),
            Some('?') if s == "?" => "Show the launcher's modes".into(),
            Some('?') => "Search the web".into(),
            Some(_) => format!("Open the launcher on “{s}”"),
        },
        Action::ToggleTaskbar => "Show the Windows taskbar".into(),
        Action::Pin => "Pin the window to every workspace".into(),
        Action::Minimize => "Minimize the window".into(),
        Action::TogglePinned => "Hide or bring back the pinned windows".into(),
        Action::ToggleClassic => t.classic_windows.into(),
        Action::Overview => t.workspace_overview.into(),
        Action::RotateWorkspaces(n) if *n > 0 => "Shift the workspaces one monitor right".into(),
        Action::RotateWorkspaces(_) => "Shift the workspaces one monitor left".into(),
        Action::ScrollColumns(n) if *n > 0 => "Scroll to the next column".into(),
        Action::ScrollColumns(_) => "Scroll to the previous column".into(),
        Action::Dock(n) => format!("Open the dock's application {n}"),
        Action::FocusUrgent => "Go to the window asking for attention".into(),
        Action::AppView => "Show the windows of the application".into(),
        Action::SaveSnapshot(n) => format!("Save the workspaces shown as snapshot {n}"),
        Action::Snapshot(n) => format!("Show the workspaces of snapshot {n}"),
        Action::DeleteSnapshot(n) => format!("Forget snapshot {n}"),
        Action::Wallpaper(c) => match c {
            WallpaperCmd::Next => "Next wallpaper".into(),
            WallpaperCmd::Previous => "Previous wallpaper".into(),
            WallpaperCmd::Favorite(None) => "Add the wallpaper to the favorites, or remove it".into(),
            WallpaperCmd::Favorite(Some(id)) => format!("Add wallpaper {id} to the favorites, or remove it"),
            WallpaperCmd::Restore(id) => format!("Show wallpaper {id} again"),
            WallpaperCmd::Gallery => "Open or close the wallpapers gallery".into(),
            WallpaperCmd::Ban(None) => "Never show this wallpaper again".into(),
            WallpaperCmd::Ban(Some(id)) => format!("Never show wallpaper {id} again"),
            WallpaperCmd::Info => "Learn more about the wallpaper".into(),
            WallpaperCmd::Pause => "Pause or resume the wallpaper changes".into(),
            WallpaperCmd::Folder => "Open the wallpapers folder".into(),
            WallpaperCmd::Show(id) => format!("Show wallpaper {id}"),
        },
    }
}
