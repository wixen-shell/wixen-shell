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

Wixen-Shell turns Windows 11 into a tiling desktop. Your windows arrange themselves side by
side as you open and close them: no more dragging, resizing, or hunting for the one hiding
behind the others. Everything works from the keyboard, and the mouse is still there when you
want it.

Around that, Wixen-Shell brings a real desktop: a bar on each monitor, a launcher on the `Win`
key, a dock and an overview of your workspaces.

And everything moves smoothly, at your screen's refresh rate.

It is all set in one text file, applied as soon as you save it. And when you quit Wixen-Shell,
Windows is left exactly as it was.

> Wixen-Shell is an independent project. It is not affiliated with, nor endorsed by, Microsoft.

## What it does

**Tiling.** Windows share the screen on their own. A window can also float, stay pinned or go
fullscreen, and window rules decide ahead of time how a given application opens.

**Workspaces.** Each monitor has its own, which come and go as you need them. They survive a
restart, and a monitor you unplug finds them again when you plug it back. Snapshots remember
what all your monitors show and bring it back with one key.

**The bar.** Your workspaces, the clock, the network, the volume, what is playing, your
notifications… and a menu to lock or shut down. Scroll on it and it turns into a menu bar you
fill as you like.

**The launcher.** Press `Win` and type: applications, open windows, calculations, web
searches. It learns what you use most.

**The dock and the overview.** Your favorite applications at the bottom of the screen, and
`Win+Space` to see all your workspaces at a glance and drag windows between them.

**Wallpapers.** Windows Spotlight's pictures, at your own pace: move on to the next one
whenever you want, keep your favorites, set aside the ones you don't like.

**At home in Windows.** The taskbar steps aside, the accent colour follows your wallpaper, and
everything Wixen-Shell changes is put back when it stops, even after a crash. In English and
French.

## Installation

You need Windows 11, 64-bit.

Download `Wixen-Shell-Setup-<version>.exe` from the
[latest release](https://github.com/wixen-shell/wixen-shell/releases/latest) and run it. The
setup is not signed, so Windows SmartScreen may complain: click **More info**, then **Run
anyway**.

Keep **Start with Windows, as administrator** ticked. Windows does not let a normal program
touch the windows of a program running as administrator; with this option, Wixen-Shell can
manage all of them. What it launches for you still runs with normal rights, and you can change
your mind later from the tray icon.

Once installed, a Welcome window shows you the essential shortcuts.

To uninstall: Windows Settings > Apps > Installed apps. Your configuration is kept.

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

`Win+K` finds any shortcut, including your own. If you need plain Windows for a moment,
`Win+Escape` pauses Wixen-Shell and brings you back; `Win+M` quits it.

The tray icon gives you the rest: open or reload the configuration, the log, start with
Windows, What's new.

## Configuration

Your configuration lives in `%APPDATA%\Wixen-Shell\wixen-shell.conf`, and the tray icon opens
it for you. Save, and it is applied. If a line has a mistake, Wixen-Shell points it out at the
top of the screen and applies the rest.

A quick look:

```ini
$terminal = wt.exe

general {
    gaps_in = 5
    gaps_out = 10
}

bind = SUPER, W, exec, $terminal
windowrule = float, class:^(CalculatorApp)$
```

Everything is explained in the [configuration guide](docs/configuration.md), and the
[default configuration](config/wixen-shell.conf) comments every option.

## Updates

Once a day, Wixen-Shell checks whether a new version is out. If there is one, it shows you
what changed, and one click installs it. `update_check = false` in the `wixen` section turns
this off.

Every change is listed in the [changelog](CHANGELOG.md). While the version starts with `0.`, a
new minor version (`0.x`) may ask you to adjust your configuration: the changelog tells you
what to do.

## Command line

`wxm` drives Wixen-Shell from a terminal or a script:

```powershell
wxm dispatch workspace +1
wxm windows
```

The full list is in the [configuration guide](docs/configuration.md#command-line-wxm).

## Building from source

See [docs/development.md](docs/development.md).

## License

Wixen-Shell is free software: you can redistribute it and/or modify it under the terms of the
[GNU General Public License](LICENSE) as published by the Free Software Foundation, either version 3
of the License, or (at your option) any later version.

The name "Wixen-Shell" and the Wixen logo (`assets/wixen-logo.png`, `assets/wixen.ico`) are not
covered by this license: they may not be used to name or promote another product, including a
modified version of this one, without permission.
