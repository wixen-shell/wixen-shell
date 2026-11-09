# hyprwin

A Hyprland-style tiling window manager for Windows 11, in Rust.

Animations are drawn by a GPU overlay made of live DWM thumbnails, so applications are moved and
resized only once per transition (no stutter, no relayout on every frame).

## Install

```powershell
.\install.ps1                 # build, install to %LOCALAPPDATA%\Programs\hyprwin, start with Windows, launch
.\install.ps1 -NoAutostart    # same, without starting with Windows
.\install.ps1 -Uninstall      # remove (the configuration is kept)
```

Run `.\install.ps1` again after `git pull` / changes to update. No admin rights needed;
hyprctl is added to the user PATH and a Start menu shortcut is created.

## Build & run (development)

```powershell
cargo build --release
.\target\release\hyprwin.exe          # Win+M or the tray menu to quit
```

- Config: `%APPDATA%\hyprwin\hyprwin.conf` (Hyprland syntax, created on first run, applied on save).
  Default: [`config/hyprwin.conf`](config/hyprwin.conf).
- Log: `%APPDATA%\hyprwin\hyprwin.log` (debug level, recreated at each start).
- Top bar on each monitor (`bar { ... }` in the config): workspaces (click / scroll), focused window
  title, clock, date, CPU, RAM and disk usage.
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
| `Win+C` / `Alt+F4` | close (animated) |
| `Win+M` | quit hyprwin |
| `Win+arrows` / `Win+Shift+arrows` / `Win+Ctrl+arrows` | focus / move / resize |
| `Win+V` / `Win+J` / `Win+F` / `Win+Shift+F` | float / toggle split / fullscreen / maximize |
| `Win+1..0` / `Win+Shift+1..0` | N-th workspace of the monitor / move the window there |
| `Win+wheel`, `Win+PgUp/PgDn` | previous / next workspace of the monitor |
| `Win+left drag` / `Win+right drag` | move / resize |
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
