# hyprwin

A Hyprland-style tiling window manager for Windows 11, in Rust.

Animations are drawn by a GPU overlay made of live DWM thumbnails, so applications are moved and
resized only once per transition (no stutter, no relayout on every frame).

## Install

```powershell
.\install.ps1                 # build, install to %LOCALAPPDATA%\Programs\hyprwin, start with Windows (as administrator), launch
.\install.ps1 -NoAdmin        # same, hyprwin with normal rights
.\install.ps1 -NoAutostart    # same, without starting with Windows (normal rights)
.\install.ps1 -Uninstall      # remove (the configuration is kept)
```

Run `.\install.ps1` again (from a normal PowerShell) after `git pull` / changes to update;
hyprctl is added to the user PATH and a Start menu shortcut is created.

hyprwin starts at logon through the `hyprwin` scheduled task (right away, unlike the `Run` key
that Explorer works through one program at a time). By default that task runs it as
administrator — one UAC prompt during the install, none at logon — so it can also tile, move and
receive keys over administrator windows (Windows refuses that to a normal process). What hyprwin
launches (`exec`, binds, tray "open") still runs with normal rights, and `hyprctl` works from a
normal terminal. Started by hand (shortcut, terminal), hyprwin restarts itself through that task.
`hyprwin autostart [on | admin | off | status]` manages the task.

## Build & run (development)

```powershell
cargo build --release
.\target\release\hyprwin.exe          # Win+M or the tray menu to quit
```

- Config: `%APPDATA%\hyprwin\hyprwin.conf` (Hyprland syntax, created on first run, applied on save).
  Default: [`config/hyprwin.conf`](config/hyprwin.conf).
- Log: `%APPDATA%\hyprwin\hyprwin.log` (debug level, recreated at each start).
- Top bar on each monitor (`bar { ... }` in the config): workspaces (click / scroll), focused window
  title, clock, date, CPU, RAM and disk usage, network (Ethernet / Wi-Fi / VPN), volume and
  notifications. Network and volume open hyprwin panels under the icon (connection details;
  volume slider, mute, output device); notifications opens Windows' notification centre.
  Minimized windows show as icons, with the badge their application puts on its taskbar button
  (Teams' unread count...). Pills and the tray accordion are animated (`bar:animate`).
- `hyprwin:hide_taskbar = true`: Windows' taskbar is reduced to one (main monitor), auto-hidden
  and hidden while hyprwin runs (`toggletaskbar`, Win+B, shows it for a moment). Keep it at the
  bottom: at the top Windows refuses auto-hide. Windows minimized before hyprwin started are
  listed in the launcher ("Réduite").
- `hyprwin:windows_effects = keep | hyprwin | minimal` (default `hyprwin`): Windows visual
  effects turned off while hyprwin runs, put back when it stops (even after a crash).
  `hyprwin`: minimize / maximize animation, taskbar animations and Peek. `minimal`: also the
  menus, tooltips, lists and controls animations and the window shadows.
- Launcher (`Win` alone or `Win+Space`, `launcher { ... }` in the config): installed applications (Start menu and
  Store), open windows (with their workspace), hyprwin commands, system actions, custom entries.
  Fuzzy search (`vsc` → Visual Studio Code), ranked by use. Prefixes: `=` calculator, `>` command
  (like Win+R), `:` hyprwin dispatcher, `!` system, `@` windows, `?` web; `g` / `yt` / `w` / `gh`
  / `ddg` / `maps` + space search the web. Enter opens, Ctrl+Enter as administrator, Shift+Enter
  on a new workspace, Tab picks the workspace, Alt+Enter shows the file, Ctrl+C copies.
  `hyprctl dispatch launcher [text]` opens it with text already typed.
- Overview (`overview` dispatcher, Win+O): every workspace of the monitor under the mouse as live
  miniatures, zooming out of the shown one. Click a workspace to show it (or a window to focus
  it), drag a window onto another workspace (or "Nouvel espace") to move it there, middle click
  or Delete closes the hovered window; arrows / Tab + Enter, 1-9, Escape.
- Tray icon: reload / open config / open log / start with Windows / quit.
- Quitting (or a crash) puts every window back and restores the Windows settings hyprwin changed
  (Snap, focus tracking, border colours, transitions).

## hyprctl

```powershell
.\target\release\hyprctl.exe dispatch workspace 2
.\target\release\hyprctl.exe dispatch exec wt.exe
.\target\release\hyprctl.exe clients            # -j for JSON
.\target\release\hyprctl.exe monitors
.\target\release\hyprctl.exe reload
```

## Default binds (see the config)

| Keys | Action |
|---|---|
| `Win+Q` / `Win+E` | terminal / Explorer |
| `Win` alone / `Win+Space` | launcher (`bindr = SUPER, SUPER_L, ...`: Win released alone, no Start menu) |
| `Win+Tab` | launcher on the open windows (`launcher, @`) |
| `Win+O` | overview of the workspaces |
| `Win+C` / `Alt+F4` | close (animated) |
| `Win+M` | quit hyprwin |
| `Win+arrows` / `Win+Shift+arrows` / `Win+Ctrl+arrows` | focus / move / resize |
| `Win+V` / `Win+J` / `Win+F` / `Win+Shift+F` | float / toggle split / fullscreen / maximize |
| `Win+1..0` / `Win+Shift+1..0` | N-th workspace of the monitor / move the window there |
| `Win+wheel`, `Win+PgUp/PgDn` | previous / next workspace of the monitor |
| `Win+left drag` / `Win+right drag` | move / resize |
| `Win+left click` / `Win+right click` | pin / minimize the window under the cursor (`bindc`; a drag starts past `binds:drag_threshold`, 5 px) |
| `Win+Shift+R` | reload the config |

## Development

```powershell
cargo test -p hypr-core                                  # layout, workspaces, config parser
.\target\release\hyprwin.exe --test 3 --no-keys          # manage 3 synthetic windows only
.\target\release\hyprwin.exe --test 2 --script "workspace m+1; sleep 500; snap out.bmp; quit"
.\target\release\hyprwin.exe proto --spawn 4 --heavy --bench 4   # overlay vs SetWindowPos
.\target\release\hyprwin.exe probe-close                 # which windows report their X button
```

Known limitations: [TODO.md](TODO.md).
