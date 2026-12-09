<p align="center">
  <img src="assets/wixen-logo.png" alt="Wixen-Shell logo" width="160">
</p>

<h1 align="center">Wixen-Shell</h1>

<p align="center">
  A tiling window manager and desktop shell for Windows 11, written in Rust.
</p>

<p align="center">
  <a href="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml"><img src="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="License: GPL-3.0-or-later"></a>
</p>

Wixen-Shell tiles your windows automatically (dwindle layout), gives each monitor its own
workspaces, and adds a top bar, a launcher and a workspace overview.

It is inspired by [Hyprland](https://hyprland.org), and above all by its fluidity: every change of
layout, workspace or window is animated, smoothly, at the refresh rate of the screen. On Windows,
moving and resizing real applications on every frame stutters, so Wixen-Shell animates live images
of the windows instead (a GPU overlay made of DWM thumbnails) and moves the real windows only once
per transition.

The configuration uses the Hyprland syntax: keywords, sections, variables, binds, dispatchers,
animations and window rules, so a Hyprland user feels at home. The compatibility is partial: the
options that make no sense on Windows are accepted and ignored, and there are no plugins, layers or
`hyprctl` (its counterpart is `wxm`).

> Wixen-Shell is an independent project. It is not affiliated with, nor endorsed by, Hyprland or
> Microsoft.

## Features

- **Tiling**: dwindle layout, floating and pinned windows, fullscreen and focus mode, window rules
  (`windowrulev2`), focus follows the mouse, move and resize with the mouse or the keyboard.
- **Workspaces per monitor**, animated (slide), restored after a restart; monitors plugged in or
  out keep their workspaces. Snapshots: one key remembers the workspace shown on every monitor,
  another shows them all again.
- **Top bar** on each monitor: workspaces, focused window title, clock, date, CPU, RAM and disk
  usage, network (Ethernet, Wi-Fi, VPN), volume, what plays (cover, title, progress),
  notifications, notification-area icons and
  minimized windows with their badges (unread counts...). Network and volume open panels.
- **Launcher** (`Win` alone): applications, open windows, Wixen-Shell commands,
  system actions, calculator, web searches and your own entries, with fuzzy search ranked by use.
- **Dock**: the applications starred in the launcher, at the bottom of the screen while no
  window covers its place, or with the mouse on the bottom edge; a dot marks the running ones (an icon bounces
  when its application asks for attention), the other
  running applications follow past a separator, and the hovered icon grows and shows its
  windows as live thumbnails (click one to go to it; its × button or a middle click closes it). A click opens a new window or instance
  (a single-instance application shows its window); right click for a menu (new window, close its windows, file location, pin or unpin); drag to
  reorder.
- **Overview** (`Win+Space`): every workspace of a monitor as live miniatures; drag a window to
  another workspace.
- **Windows integration**: optional hiding of the Windows taskbar, Windows Snap turned off and
  the Windows settings that would fight its animations adjusted (minimize / maximize animation,
  window shadows, window contents while dragging) while it runs, everything put back when it
  stops (even after a crash).
- **English and French**, following the language of Windows.
- **`wxm`**, a command-line client to drive it from scripts.

## Requirements

- Windows 11.
- To build: [Rust](https://rustup.rs) 1.88 or newer with the MSVC toolchain, and the Windows SDK
  (installed with the Visual Studio C++ build tools; it provides `rc.exe`, used to embed the icon).

## Install

From a normal (non-administrator) PowerShell, in a clone of this repository:

```powershell
.\install.ps1                 # build, install, start with Windows (as administrator), launch
.\install.ps1 -NoAdmin        # same, with normal rights (no UAC prompt)
.\install.ps1 -NoAutostart    # same, without starting with Windows (normal rights)
.\install.ps1 -Uninstall      # remove it (your configuration is kept)
```

Wixen-Shell is installed in `%ProgramFiles%\Wixen-Shell` (in `%LOCALAPPDATA%\Programs\Wixen-Shell`
with `-NoAdmin` or `-NoAutostart`), `wxm` is added to your PATH and a Start menu shortcut is created. Run `.\install.ps1` again after `git pull` to update.

It starts at logon through the `Wixen-Shell` scheduled task. By default that task runs it as
administrator (one UAC prompt during the install, none at logon; refused, the install stops and
nothing changes: choose `-NoAdmin` for normal rights), so that it can also tile and
receive keys over administrator windows, which Windows refuses to a normal process. What
Wixen-Shell launches (`exec`, binds, launcher) still runs with normal rights.
`wixen-shell autostart [on | admin | off | status]` manages the task.

## Configuration

The configuration is `%APPDATA%\Wixen-Shell\wixen-shell.conf`, created on the first run and applied
as soon as it is saved. It uses the Hyprland syntax; the options Hyprland has that make no sense on
Windows are accepted and ignored. The default configuration,
[`config/wixen-shell.conf`](config/wixen-shell.conf), documents every option.

Some options of Wixen-Shell itself (section `wixen { ... }`):

| Option | Effect |
|---|---|
| `language = auto \| en \| fr` | Language of the menus, launcher and messages (`auto`: the language of Windows) |
| `hide_desktop_icons = false` | Keep the desktop icons (default `true`: hidden while Wixen-Shell runs) |
| `hide_taskbar = true` | Hide the Windows taskbar while Wixen-Shell runs (`Win+B` shows it for a moment) |
| `follow_mouse_delay = 40` | Delay (ms) before the hovered window gets the focus |
| `pin_minimized_follow_monitor = false` | A minimized pinned window stays on its monitor (default `true`: it goes to the focused monitor, in its bar, and is restored there) |
| `follow_mouse_floating = true` | Hovering a floating (or pinned) window focuses it too (default `false`: a click or `cyclefloating` only, and a focused one keeps the focus over the tiled windows of its monitor until one is clicked) |
| `drag_size = 60% 60%` | Size of a tiled window while it is dragged |
| `urgent_popup = bottom_right` | Corner where a hidden window asking for attention shows its thumbnail (`top_left`, `top_right`, `bottom_left`, `bottom_right`, `none`) |

The log is `%APPDATA%\Wixen-Shell\wixen-shell.log` (recreated at each start).

## Default binds

| Keys | Action |
|---|---|
| `Win+W` / `Win+E` | terminal / Explorer |
| `Win` alone | launcher |
| `Win+Tab` | launcher on the open windows |
| `Win+K` | launcher on the key binds (`#`; type to filter, Enter runs one) |
| `Win+Space` | overview of the workspaces |
| `Win+U` | go to the window asking for attention (`focusurgent`) |
| `Win+A` | the windows of the focused window's application, as from its dock icon (`appview`; wheel: next / previous application) |
| `Win+Q` / `Alt+F4` | close the window (animated) |
| `Win+arrows` / `Win+Shift+arrows` / `Win+Ctrl+arrows` | focus / move / resize |
| `Win+V` / `Win+Shift+V` | float / pin (shown on every workspace of its monitor) |
| `Win+X` | minimize the pinned windows shown on the monitor; again: bring back those (`togglepinned`; with `pin_minimized_follow_monitor`, those shown on another monitor come first) |
| `Win+C` / `Win+Shift+C` | turn the pile of floating windows like a deck of cards (`cyclefloating`) |
| `Win+J` / `Win+F` / `Win+Shift+F` | toggle split / focus / fullscreen |
| `Win+1..0` | N-th application of the dock (hold `Win` to see the numbers) |
| `Win+Shift+1..0` | move the window to the N-th workspace of the monitor |
| `Win+wheel`, `Win+PgUp` / `Win+PgDn` | previous / next workspace of the monitor |
| `Win+left drag` / `Win+right drag` | move / resize |
| `Win+left click` / `Win+right click` | pin / minimize the window under the cursor |
| `Win+B` | show the Windows taskbar for a moment |
| `Win+Escape` | classic Windows (Wixen-Shell paused) and back |
| `Win+Shift+R` | reload the configuration |
| `Win+M` | quit Wixen-Shell (every window is put back) |

## wxm

```powershell
wxm dispatch workspace 2      # any dispatcher of the configuration
wxm dispatch exec wt.exe
wxm dispatch launcher =       # open the launcher with text already typed
wxm clients                   # managed windows (-j for JSON)
wxm monitors
wxm reload
```

## Development

```powershell
cargo build --release
cargo test --workspace                                       # layout, workspaces, config parser...
.\target\release\wixen-shell.exe --test 3 --no-keys          # manage 3 synthetic windows only
.\target\release\wixen-shell.exe --test 2 --script "workspace m+1; sleep 500; snap out.bmp; quit"
```

The code is split into three crates:

- `crates/wixen-core`: the platform-independent part (workspaces, dwindle layout, dispatchers,
  configuration parser), covered by unit tests.
- `crates/wixen-shell`: the application. `app/` is the window manager itself, `ui/` what it draws
  (bar, panels, launcher, overview), `sys/` the Windows side (windows, monitors, hooks, taskbar,
  settings), `compositor/` the animation overlay.
- `crates/wxm`: the command-line client.

Known limitations: [TODO.md](TODO.md).

## License

Wixen-Shell is free software: you can redistribute it and/or modify it under the terms of the
[GNU General Public License](LICENSE) as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version.

The name "Wixen-Shell" and the Wixen logo (`assets/wixen-logo.png`, `assets/wixen.ico`) are not
covered by this license: they may not be used to name or promote another product, including a
modified version of this one, without permission.
