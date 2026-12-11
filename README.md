<p align="center">
  <img src="assets/wixen-logo.png" alt="Wixen-Shell logo" width="160">
</p>

<h1 align="center">Wixen-Shell</h1>

<p align="center">
  A desktop shell and dynamic tiling window manager for Windows 11, written in Rust.
</p>

<p align="center">
  <a href="https://github.com/wixen-shell/wixen-shell/releases/latest"><img src="https://img.shields.io/github/v/release/wixen-shell/wixen-shell" alt="Latest release"></a>
  <a href="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml"><img src="https://github.com/wixen-shell/wixen-shell/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue" alt="License: GPL-3.0-or-later"></a>
</p>

<p align="center"><b>English</b> · <a href="docs/fr/README.md">Français</a></p>

---

Wixen-Shell replaces the way you work with windows on Windows 11.

- **A dynamic tiling window manager.** Windows are laid out side by side as they open and close
  (dwindle layout): no dragging, no overlapping, no lost window. Each monitor has its own
  workspaces, created and removed as you need them. Floating, pinned and fullscreen windows,
  window rules and keyboard or mouse control are there when the layout is not what you want.
- **A desktop shell.** A bar on each monitor, a launcher on the `Win` key, a dock, an overview
  of your workspaces, and panels for the network, the volume, what is playing and your session.

Its signature is fluidity: every change of layout, workspace or window is animated at the
refresh rate of the screen. Moving real applications on every frame stutters on Windows, so
Wixen-Shell animates live images of the windows (a GPU overlay of DWM thumbnails) and moves the
real windows once per transition.

Everything is set in one plain text file, applied as soon as you save it. Quitting Wixen-Shell
puts every window and every Windows setting back.

> Wixen-Shell is an independent project. It is not affiliated with, nor endorsed by, Microsoft.

## Contents

- [Features](#features)
- [Installation](#installation)
- [Getting started](#getting-started)
- [Configuration](#configuration)
- [Default key binds](#default-key-binds)
- [Updates](#updates)
- [Command line: wxm](#command-line-wxm)
- [Building from source](#building-from-source)
- [License](#license)

## Features

| | |
|---|---|
| **Tiling** | Dwindle layout, floating and pinned windows, focus mode and fullscreen, window rules, focus follows the mouse, move and resize with the keyboard or the mouse. |
| **Workspaces** | Per monitor and dynamic, animated, restored after a restart; a monitor unplugged and plugged back finds its workspaces again. Snapshots remember what every monitor shows and bring it back with one key. |
| **Bar** | Workspaces, layout, window title, clock, date, CPU, RAM, disks, network (Ethernet, Wi-Fi, VPN), volume, media (cover, title, progress), notifications, notification-area icons, minimized windows with their badges, the wallpaper, and your account with lock, sleep, sign out, restart and shut down. Scrolling turns a section to a row of menus. |
| **Wallpapers** | Windows Spotlight's pictures on your terms: next on demand or daily, history, favorites, pictures never to show again, the same on the lock screen. |
| **Launcher** | `Win` alone: applications, open windows, Wixen-Shell commands, system actions, calculator, web searches and your own entries, with fuzzy search ranked by use. |
| **Dock** | The applications you star, at the bottom of the screen; running applications, live thumbnails of their windows, `Win+1..0` to open them. |
| **Overview** | `Win+Space`: every workspace of a monitor as live miniatures; drag a window to another workspace. |
| **Windows integration** | The Windows taskbar hidden, Windows' accent colour from the wallpaper and on title bars, KDE's Breeze mouse pointers; Windows Snap and the Windows settings that would fight the animations are turned off while it runs and put back when it stops, even after a crash. Can manage administrator windows too. |
| **Languages** | English and French: the language chosen in the setup, or Windows' own. |
| **Scripting** | `wxm` drives Wixen-Shell from a terminal or a script. |

## Installation

**Requirements:** Windows 11, 64-bit.

1. Download `Wixen-Shell-Setup-<version>.exe` from the
   [latest release](https://github.com/wixen-shell/wixen-shell/releases/latest).
2. Run it. The setup is not signed: Windows SmartScreen may warn you first
   (**More info**, then **Run anyway**).
3. Keep **Start with Windows, as administrator** ticked unless you have a reason not to (see below).

The setup installs Wixen-Shell in `Program Files\Wixen-Shell` for every user of the computer,
adds `wxm` to the `PATH`, creates a Start menu shortcut and starts Wixen-Shell. A Welcome window
shows the essential shortcuts and where your configuration is.

**Why as administrator?** Windows does not let a normal program move, tile or send keys to the
windows of a program running as administrator. Started with Windows as administrator (through
the `Wixen-Shell` scheduled task: one UAC prompt during the setup, none at logon), Wixen-Shell
manages every window. What it launches for you (launcher, binds, `exec`) still runs with normal
rights. The tray menu, or `wixen-shell autostart on | admin | off | status`, changes this later.

**Silent install:** `Wixen-Shell-Setup-<version>.exe /VERYSILENT`.

**Uninstall:** Windows Settings > Apps > Installed apps > Wixen-Shell. Your configuration
(`%APPDATA%\Wixen-Shell`) is kept.

## Getting started

| Keys | Action |
|---|---|
| `Win` | launcher |
| `Win+W` / `Win+E` | terminal / Explorer |
| `Win+arrows` | move the focus |
| `Win+Shift+arrows` | move the window |
| `Win+Q` | close the window |
| `Win+C` | float / tile the window |
| `Win+wheel`, `Win+PgUp` / `Win+PgDn` | previous / next workspace |
| `Win+Space` | overview of the workspaces |
| `Win+K` | search every key bind |
| `Win+Escape` | classic Windows (Wixen-Shell paused) and back |

The full list is under [Default key binds](#default-key-binds); `Win+K` always shows the binds of
your own configuration.

The **tray icon** menu reloads or opens the configuration, opens the log, pauses Wixen-Shell
(classic Windows), sets the start with Windows, shows the About and What's new windows, and
quits. Quitting (`Win+M`) puts every window back where Windows would have it.

## Configuration

Your configuration is `%APPDATA%\Wixen-Shell\wixen-shell.conf`, created at the first start from
the default one. Open it from the tray menu. It is applied as soon as you save it; a mistake
shows at the top of the screen with its line, and the rest still applies.

The default configuration, [`config/wixen-shell.conf`](config/wixen-shell.conf), documents every
option in comments: it is the reference. A copy of it is installed next to `wixen-shell.exe` as
`wixen-shell.default.conf`.

### Syntax

```ini
# A comment
$terminal = wt.exe                  # a variable, used as $terminal below

general {                           # a section
    gaps_in = 5
    gaps_out = 10
}
decoration:rounding = 8             # the same as one line in a section

exec-once = $terminal               # run once, when Wixen-Shell starts
exec = my-script.cmd                # run at every start and reload
source = ~/wixen/binds.conf         # include another file (relative to this one)
```

### Sections

| Section | What it sets |
|---|---|
| `general` | Gaps between windows and to the screen edges, window border. |
| `decoration` | Rounded corners, dimming of the windows without the focus. |
| `animations` | Animations on or off, `bezier` curves, `animation` lines (duration, curve, style) for windows, borders and workspaces. |
| `dwindle` | Tiling layout: keep the split direction, split ratio. |
| `wixen` | Wixen-Shell itself: language, update check, focus and mouse, accent colour, mouse pointers, Windows Snap, desktop icons, windows asking for attention. |
| `bar` | Height, margins, font, time and date formats, and the modules on its left, centre and right. |
| `launcher` | Number of results, translucent background, your own entries. |
| `dock` | Icon size. |
| `menubar` | The menus of the bar's other face (see [Bar menus](#bar-menus)). |
| `wallpaper` | Windows Spotlight wallpapers (see [Wallpapers](#wallpapers)). |

The options of the `wixen` section you are most likely to change:

| Option | Default | Effect |
|---|---|---|
| `language` | `auto` | `auto` (the language of Windows), `en` or `fr`. |
| `follow_mouse` | `true` | The window under the mouse gets the focus; `false`: click to focus. |
| `follow_mouse_delay` | `0` | Milliseconds before the hovered window gets the focus (30-50 avoids flicker). |
| `hide_desktop_icons` | `true` | Hide the desktop icons while Wixen-Shell runs. |
| `update_check` | `true` | Look for a new version once a day (see [Updates](#updates)). |
| `auto_accent_color` | `true` | Windows' accent colour taken from the wallpaper. |
| `accent_title_bars` | `true` | Windows' accent colour on title bars and window borders. |
| `breeze_cursor` | `true` | KDE's Breeze mouse pointers instead of Windows' own. |
| `breeze_accent_cursor` | `true` | Their outline in Windows' accent colour. |
| `breeze_theme_cursor` | `auto` | `light`, `dark`, or `auto` (light when Windows is in light mode). |
| `urgent_popup` | `bottom_right` | Corner where a hidden window asking for attention shows its thumbnail, or `none`. |

### Bar modules

```ini
bar {
    modules_left = workspaces layout snapshots space media
    modules_center = title menus
    modules_right = minimized space cpu ram space tray network volume notifications wallpaper clock user
}
```

Available modules: `workspaces`, `layout`, `snapshots`, `minimized`, `title`, `clock`, `date`,
`cpu`, `ram`, `disks`, `tray`, `network`, `volume`, `notifications`, `media`, `user`,
`wallpaper` (see [Wallpapers](#wallpapers)), `space` (one more gap; repeat it for more) and
`menus` (see [Bar menus](#bar-menus)). `tray`, `network`, `volume`, `notifications`, `media`,
`user` and `wallpaper` show on the main monitor only. Colours follow Windows (accent colour, light or dark mode).

### Bar menus

Scrolling down on the bar (anywhere but the workspace pills, the volume and the media) turns
the section holding the `menus` module (left, centre or right; its place in it does not matter)
to a row of menus, the other sections staying as they are; scrolling up turns it back, and so
does leaving the bar for a few seconds. Click a title to open its menu; with a menu open,
hovering another title opens that one. Each entry does what a key bind does and shows the key
bound to the same action, and the icon of the program an `exec` runs; `icon =` under an entry
gives it another one, a [Segoe Fluent Icons](https://learn.microsoft.com/windows/apps/design/style/segoe-fluent-icons-font)
glyph by its code or a file's icon:

```ini
menubar {
    menu = Window
    item = Float, togglefloating,
    icon = E7C4                           # a glyph
    item = ---                            # a separator
    item = Close, killactive,
    icon = %SystemRoot%\System32\shell32.dll   # a file's icon
}
```

Installed in French, Wixen-Shell writes its default menus in French, and `language = fr` in the
`wixen` section (likewise `language = en` installed in English); **Replace my configuration**
does the same.

Without any `menu` or the `menus` module, scrolling on the bar changes workspace, as before.

### Wallpapers

Wixen-Shell can show Windows Spotlight's pictures (the ones Windows shows with "Windows
Spotlight") on your terms: the next picture when you ask, favorites, pictures you never want to
see again, and the same picture on the lock screen. Turned on, it replaces Windows' own
Spotlight; its last picture stays on exit.

```ini
wallpaper {
    enabled = true
    source = spotlight      # or favorites: the favorites only
    interval = daily        # daily / weekly (when the date / week changes), or 2h, 45m (0: only when asked)
    lock_screen = true      # the same picture on the lock screen
    keep = 100              # pictures kept in the history (favorites always are)
}
```

The `wallpaper` bar module shows it, in the accent colour when it is a favorite; its tooltip
says what the picture shows. Click: next picture; middle click: add to or remove from the
favorites; right click: a menu (previous, never show again, learn more, pause the changes, open
the folder). The `wallpaper` dispatcher does the same from a key bind, a menu or `wxm`. In the
launcher, `*` lists the favorites as thumbnails, newest first (type to search their title or
place); Enter shows the one chosen. Pictures cross-fade, and the
next one is downloaded ahead, so it shows at once. Pictures are kept in `%APPDATA%\Wixen-Shell\wallpapers`,
the favorites in its `favorites` folder.

### Key binds

```ini
bind  = MODS, KEY, DISPATCHER, ARGS      # a key
binde = MODS, KEY, DISPATCHER, ARGS      # repeats while held
bindr = , SUPER_L, launcher,             # the Win key released alone
bindm = MODS, mouse:left, movewindow     # drag with a mouse button (movewindow, resizewindow, moveworkspace)
bindc = MODS, mouse:right, minimize      # click with a mouse button
```

Modifiers: `SUPER` (Win), `SHIFT`, `CTRL`, `ALT`, combined with spaces (`SUPER SHIFT`). Keys:
letters, digits, `left`, `pageup`, `F1`, `SPACE`, `Escape`..., and `mouse_up` / `mouse_down` for
the wheel.

Dispatchers (also usable with `wxm dispatch`):

| Dispatcher | Effect |
|---|---|
| `exec CMD` | Run a command. |
| `launcher [TEXT]` | Open the launcher, with text already typed (`#` key binds, `@` open windows, `=` calculator...). |
| `killactive`, `minimize` | Close / minimize the focused window. |
| `movefocus l\|r\|u\|d`, `movewindow DIR`, `swapwindow DIR` | Focus, move, swap in a direction. |
| `resizeactive DX DY` | Resize the focused window. |
| `togglefloating`, `pin`, `togglepinned` | Float, pin (on every workspace of its monitor), minimize / bring back the pinned windows. |
| `focus`, `fullscreen`, `togglesplit` | Focus mode, fullscreen, split direction. |
| `cyclenext [prev]`, `cyclefloating [prev]` | Next window, turn the pile of floating windows. |
| `workspace +1\|-1\|e+1\|e-1` | Next / previous workspace (`e`: existing ones only). |
| `movetoworkspace +1\|-1`, `movetoworkspacesilent ...` | Send the window to another workspace (and follow it, or not). |
| `rotateworkspaces +1\|-1`, `focusmonitor DIR` | Shift the shown workspaces one monitor over, focus another monitor. |
| `savesnapshot N`, `snapshot N`, `deletesnapshot N` | Remember, show again, forget what every monitor shows. |
| `overview`, `appview`, `dock N`, `focusurgent` | Overview, windows of the focused application, N-th dock application, window asking for attention. |
| `toggletaskbar`, `toggleclassic`, `reload`, `exit` | Windows taskbar for a moment, classic Windows, reload, quit. |
| `wallpaper next\|prev\|favorite\|ban\|info\|pause\|folder` | Next / previous picture, star it, never show it again, learn more, pause the changes, open the folder (see [Wallpapers](#wallpapers)). |

### Window rules

```ini
# windowrule = EFFECT, MATCHER[, MATCHER...]   (every matcher must match; values are regexes)
windowrule = float, class:^(CalculatorApp)$
windowrule = size 60% 70%, class:^(notepad)$
windowrule = center, class:^(notepad)$
windowrule = pin, class:^(Taskmgr)$
```

Matchers: `class` (executable name without `.exe`), `title`, `wclass` (Win32 window class),
`floating`. Effects: `float`, `tile`, `size W H`, `move X Y`, `center`, `fullscreen`, `focus`,
`pin`, `notitle`. `wxm windows` shows the class and title of every open window.

### Launcher entries

```ini
launcher {
    entry = My project, code C:\Users\me\my-project
}
```

Prefixes in the launcher: `=` calculator, `>` command (like `Win+R`), `:` Wixen-Shell dispatcher,
`!` system actions, `@` open windows, `?` web search, `#` key binds, `*` favorite wallpapers. Web keywords: `g`, `yt`, `w`,
`gh`, `ddg`, `maps` followed by a space. `Ctrl+Enter` runs as administrator, `Shift+Enter` on a
new workspace, `Ctrl+D` stars an application for the dock.

### Files

| File | |
|---|---|
| `%APPDATA%\Wixen-Shell\wixen-shell.conf` | Your configuration. |
| `%APPDATA%\Wixen-Shell\wixen-shell.log` | The log, recreated at each start (tray menu > Open the log). |
| `Program Files\Wixen-Shell\wixen-shell.default.conf` | The default configuration of the installed version. |

## Default key binds

| Keys | Action |
|---|---|
| `Win+W` / `Win+E` | terminal / Explorer |
| `Win` alone | launcher |
| `Win+Tab` | launcher on the open windows |
| `Win+K` | launcher on the key binds (type to filter, Enter runs one) |
| `Win+Space` | overview of the workspaces |
| `Win+U` | go to the window asking for attention |
| `Win+A` | the windows of the focused window's application (wheel: next / previous application) |
| `Win+Q` / `Alt+F4` | close the window (animated) |
| `Win+arrows` / `Win+Shift+arrows` / `Win+Ctrl+arrows` | focus / move / resize |
| `Win+C` / `Win+Shift+C` | float / pin (shown on every workspace of its monitor) |
| `Win+X` | minimize the pinned windows shown on the monitor; again: bring them back |
| `Win+J` / `Win+F` / `Win+Shift+F` | toggle split / focus mode / fullscreen |
| `Win+1..0` | N-th application of the dock (hold `Win` to see the numbers) |
| `Win+wheel`, `Win+PgUp` / `Win+PgDn` | previous / next workspace of the monitor |
| `Win+Shift+PgUp` / `Win+Shift+PgDn` | move the window to the previous / next workspace |
| `Win+Shift+wheel` | the shown workspaces move one monitor to the right / left |
| `Win+Shift+F1..F4` / `Win+F1..F4` | remember / show again what every monitor shows (snapshot) |
| `Win+left drag` / `Win+right drag` | move / resize |
| `Win+Shift+left drag` | take the shown workspace to another monitor (the two swap) |
| `Win+left click` / `Win+Shift+left click` | turn the pile of floating windows like a deck of cards |
| `Win+right click` | minimize the window under the cursor |
| `Win+B` | show the Windows taskbar for a moment |
| `Win+Escape` | classic Windows (Wixen-Shell paused) and back |
| `Win+Shift+R` | reload the configuration |
| `Win+M` | quit Wixen-Shell (every window is put back) |

## Updates

Once a day (a minute after it starts, then every 24 hours), Wixen-Shell looks for a newer release
on GitHub. When there is one, a window shows its changes in your language: **Install** downloads
the setup and runs it silently, and Wixen-Shell starts again on the new version. **Later** asks
again at the next check. It only reads the latest release and its changelog from GitHub; without
a network, nothing shows.

After an update, the **What's new** window shows what changed (the tray menu shows it again). When
a version changes the configuration, its **Replace my configuration** button puts the new default
configuration in place and keeps yours next to it as a copy.

You can also update by hand: download the latest setup and run it over the installed version.
To turn the check off:

```ini
wixen {
    update_check = false
}
```

Every change is listed in the [changelog](CHANGELOG.md) ([en français](docs/fr/CHANGELOG.md)). While
the version starts with `0.`, a minor version (`0.x`) may change the configuration or `wxm` in a
way that needs your attention: its changelog says what to do.

## Command line: wxm

`wxm` talks to the running Wixen-Shell; it is in the `PATH` after the installation.

```powershell
wxm dispatch workspace +1     # any dispatcher of the configuration
wxm dispatch exec wt.exe
wxm dispatch launcher =       # the launcher with text already typed
wxm reload                    # reload the configuration
wxm windows                   # managed windows (class, title...)
wxm activewindow
wxm workspaces
wxm activeworkspace           # the focused monitor's workspace
wxm monitors
wxm -j windows                # JSON output, for scripts
wxm version
```

## Building from source

**Requirements:** [Rust](https://rustup.rs) 1.88 or newer with the MSVC toolchain, and the
Windows SDK (installed with the Visual Studio C++ build tools; it provides `rc.exe`, used to embed
the icon).

```powershell
cargo build --release
cargo test --workspace
```

`install.ps1` builds and installs your working copy, for development or to run an unreleased
version. Run it from a normal (non-administrator) PowerShell, and again after each `git pull`:

```powershell
.\install.ps1                 # build, install in Program Files, start with Windows as administrator, launch
.\install.ps1 -NoAdmin        # the same with normal rights, in %LOCALAPPDATA%\Programs (no UAC prompt)
.\install.ps1 -NoAutostart    # without starting with Windows (normal rights)
.\install.ps1 -Uninstall      # remove it (your configuration is kept)
```

An installation made this way is updated with `install.ps1`, not by the update check: set
`update_check = false` in it, or the setup offered by the update check would install a released
version over (or, with `-NoAdmin`, next to) your build.

Test mode runs a separate instance on synthetic windows, without touching yours:

```powershell
.\target\release\wixen-shell.exe --test 3 --no-keys
.\target\release\wixen-shell.exe --test 2 --script "workspace +1; sleep 500; snap out.bmp; quit"
```

The code is split into three crates:

- `crates/wixen-core`: the platform-independent part (workspaces, dwindle layout, dispatchers,
  configuration parser), covered by unit tests.
- `crates/wixen-shell`: the application. `app/` is the window manager itself, `ui/` what it draws
  (bar, panels, launcher, overview, dock), `sys/` the Windows side (windows, monitors, hooks,
  taskbar, settings), `compositor/` the animation overlay.
- `crates/wxm`: the command-line client.

`.\installer\build.ps1` builds the setup with [Inno Setup 6](https://jrsoftware.org/isinfo.php)
(`winget install JRSoftware.InnoSetup`). Releases are made by pushing a `vX.Y.Z` tag: see
[RELEASING.md](RELEASING.md).

## License

Wixen-Shell is free software: you can redistribute it and/or modify it under the terms of the
[GNU General Public License](LICENSE) as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version.

The name "Wixen-Shell" and the Wixen logo (`assets/wixen-logo.png`, `assets/wixen.ico`) are not
covered by this license: they may not be used to name or promote another product, including a
modified version of this one, without permission.
