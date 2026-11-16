<p align="center">
  <img src="assets/wixen-logo.png" alt="Wixen-Shell logo" width="160">
</p>

# Wixen-Shell

A Hyprland-style tiling window manager for Windows 11, in Rust.

Animations are drawn by a GPU overlay made of live DWM thumbnails, so applications are moved and
resized only once per transition (no stutter, no relayout on every frame).

## Install

```powershell
.\install.ps1                 # build, install to %LOCALAPPDATA%\Programs\Wixen-Shell, start with Windows (as administrator), launch
.\install.ps1 -NoAdmin        # same, Wixen-Shell with normal rights
.\install.ps1 -NoAutostart    # same, without starting with Windows (normal rights)
.\install.ps1 -Uninstall      # remove (the configuration is kept)
```

Run `.\install.ps1` again (from a normal PowerShell) after `git pull` / changes to update;
wxm is added to the user PATH and a Start menu shortcut is created.

Wixen-Shell starts at logon through the `Wixen-Shell` scheduled task (right away, unlike the `Run` key
that Explorer works through one program at a time). By default that task runs it as
administrator — one UAC prompt during the install, none at logon — so it can also tile, move and
receive keys over administrator windows (Windows refuses that to a normal process). What Wixen-Shell
launches (`exec`, binds, tray "open") still runs with normal rights, and `wxm` works from a
normal terminal. Started by hand (shortcut, terminal), Wixen-Shell restarts itself through that task.
`wixen-shell autostart [on | admin | off | status]` manages the task.

## Build & run (development)

```powershell
cargo build --release
.\target\release\wixen-shell.exe          # Win+M or the tray menu to quit
```

- Config: `%APPDATA%\Wixen-Shell\wixen-shell.conf` (Hyprland syntax, created on first run, applied on save).
  Default: [`config/wixen-shell.conf`](config/wixen-shell.conf).
- Log: `%APPDATA%\Wixen-Shell\wixen-shell.log` (debug level, recreated at each start).
- Language: menus, launcher and messages follow the display language of Windows (English, or
  French when Windows is in French); `wixen:language = auto | en | fr` forces one.
- Top bar on each monitor (`bar { ... }` in the config): workspaces (click / scroll), focused window
  title, clock, date, CPU, RAM and disk usage, network (Ethernet / Wi-Fi / VPN), volume and
  notifications. Network and volume open Wixen-Shell panels under the icon (connection details;
  volume slider, mute, output device); notifications opens Windows' notification centre.
  Minimized windows show as icons, with the badge their application puts on its taskbar button
  (Teams' unread count...). Pills and the tray accordion are animated (`bar:animate`).
- `wixen:hide_taskbar = true`: Windows' taskbar is reduced to one (main monitor), auto-hidden
  and hidden while Wixen-Shell runs (`toggletaskbar`, Win+B, shows it for a moment). Keep it at the
  bottom: at the top Windows refuses auto-hide. Windows minimized before Wixen-Shell started are
  listed in the launcher ("Réduite").
- `wixen:windows_effects = keep | standard | minimal` (default `standard`): Windows visual
  effects turned off while Wixen-Shell runs, put back when it stops (even after a crash).
  `standard`: minimize / maximize animation, taskbar animations and Peek. `minimal`: also the
  menus, tooltips, lists and controls animations and the window shadows.
- Launcher (`Win` alone or `Win+Space`, `launcher { ... }` in the config): installed applications (Start menu and
  Store), open windows (with their workspace), Wixen-Shell commands, system actions, custom entries.
  Fuzzy search (`vsc` → Visual Studio Code), ranked by use. Prefixes: `=` calculator, `>` command
  (like Win+R), `:` Wixen-Shell dispatcher, `!` system, `@` windows, `?` web; `g` / `yt` / `w` / `gh`
  / `ddg` / `maps` + space search the web. Enter opens, Ctrl+Enter as administrator, Shift+Enter
  on a new workspace, Tab picks the workspace, Alt+Enter shows the file, Ctrl+C copies.
  `wxm dispatch launcher [text]` opens it with text already typed.
- Overview (`overview` dispatcher, Win+O): every workspace of the monitor under the mouse as live
  miniatures, zooming out of the shown one. Click a workspace to show it (or a window to focus
  it), drag a window onto another workspace (or "Nouvel espace") to move it there, middle click
  or Delete closes the hovered window; arrows / Tab + Enter, 1-9, Escape.
- Tray icon: reload / open config / open log / start with Windows / quit.
- Quitting (or a crash) puts every window back and restores the Windows settings Wixen-Shell changed
  (Snap, focus tracking, border colours, transitions).

## wxm

```powershell
.\target\release\wxm.exe dispatch workspace 2
.\target\release\wxm.exe dispatch exec wt.exe
.\target\release\wxm.exe clients            # -j for JSON
.\target\release\wxm.exe monitors
.\target\release\wxm.exe reload
```

## Default binds (see the config)

| Keys | Action |
|---|---|
| `Win+Q` / `Win+E` | terminal / Explorer |
| `Win` alone / `Win+Space` | launcher (`bindr = SUPER, SUPER_L, ...`: Win released alone, no Start menu) |
| `Win+Tab` | launcher on the open windows (`launcher, @`) |
| `Win+O` | overview of the workspaces |
| `Win+C` / `Alt+F4` | close (animated) |
| `Win+M` | quit Wixen-Shell |
| `Win+arrows` / `Win+Shift+arrows` / `Win+Ctrl+arrows` | focus / move / resize |
| `Win+V` / `Win+J` / `Win+F` / `Win+Shift+F` | float / toggle split / fullscreen / maximize |
| `Win+1..0` / `Win+Shift+1..0` | N-th workspace of the monitor / move the window there |
| `Win+wheel`, `Win+PgUp/PgDn` | previous / next workspace of the monitor |
| `Win+left drag` / `Win+right drag` | move / resize |
| `Win+left click` / `Win+right click` | pin / minimize the window under the cursor (`bindc`; a drag starts past `binds:drag_threshold`, 5 px) |
| `Win+Shift+R` | reload the config |

## Development

```powershell
cargo test -p wixen-core                                  # layout, workspaces, config parser
.\target\release\wixen-shell.exe --test 3 --no-keys          # manage 3 synthetic windows only
.\target\release\wixen-shell.exe --test 2 --script "workspace m+1; sleep 500; snap out.bmp; quit"
.\target\release\wixen-shell.exe proto --spawn 4 --heavy --bench 4   # overlay vs SetWindowPos
.\target\release\wixen-shell.exe probe-close                 # which windows report their X button
```

Known limitations: [TODO.md](TODO.md).
