//! English texts.

use super::Texts;

/// "1 window", "3 windows".
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub static TEXTS: Texts = Texts {
    already_running: "Wixen-Shell is already running (icon in the notification area).",
    config_errors: |n| {
        format!(
            "Wixen-Shell: {}",
            plural(n, "configuration error", "configuration errors")
        )
    },
    more_errors: |n| format!("… and {n} more (see the log)"),
    config_reloaded: "Wixen-Shell: configuration reloaded",
    hyprland_options_ignored: |n| {
        format!(
            " ({} ignored on Windows)",
            plural(n, "Hyprland option", "Hyprland options")
        )
    },
    taskbar_on_top: &[
        "Wixen-Shell: Windows' taskbar is at the top, where Windows refuses to hide it automatically",
        "(its space stays reserved). Move it to the bottom: Settings > Personalization > Taskbar.",
    ],
    classic_paused: "Wixen-Shell paused: classic Windows",
    active_again: "Wixen-Shell active",
    autostart_on: "Wixen-Shell: will start with Windows",
    autostart_off: "Wixen-Shell: automatic start turned off",
    monitors_changed: |n, added, removed| {
        format!(
            "Wixen-Shell: {} ({added} added, {removed} removed)",
            plural(n, "monitor", "monitors")
        )
    },

    reload_config: "Reload the configuration",
    open_config: "Open the configuration",
    open_log: "Open the log",
    classic_windows: "Classic Windows (Wixen-Shell paused)",
    start_with_windows: "Start with Windows",
    start_with_windows_admin: "Start with Windows (administrator)",
    quit: "Quit Wixen-Shell",

    toggle_floating: "Toggle floating / tiled",
    fullscreen: "Fullscreen",
    maximize: "Maximize (keeps the gaps)",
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
    monitor_workspace: |m, n| format!("Monitor {m} · Workspace {n}"),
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

    search_placeholder: "Search applications, windows, commands…",
    press_enter_to_confirm: "Press Enter again to confirm",
    results: |n| plural(n, "result", "results"),
    to_workspace: |n| format!("→ Workspace {n}"),
    to_new_workspace: "→ New workspace",
    mode_calculator: "Calculator",
    mode_command: "Command",
    mode_system: "System",
    mode_windows: "Windows",
    hint_calculator: "calculator",
    hint_command: "command",
    hint_system: "system",
    hint_windows: "windows",
    dock_full: "The dock is full (10 applications): unpin one first",
    dock_new_window: "New window",
    dock_close_windows: "Close all windows",
    dock_reveal: "Open file location",
    dock_unpin: "Unpin from the dock",
    dock_pin: "Pin to the dock",
    peek_minimized: "Minimized",
    key_hints: &[
        ("Enter", "open"),
        ("Ctrl+Enter", "admin"),
        ("Shift+Enter", "new workspace"),
        ("Tab", "workspace"),
        ("Alt+Enter", "folder"),
    ],

    new_workspace_short: "New workspace",
    empty: "empty",
    windows_count: |n| plural(n, "window", "windows"),
    overview_help: "Click: show  ·  Drag a window: move it  ·  Middle click / Delete: close  ·  Escape: back",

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
};
