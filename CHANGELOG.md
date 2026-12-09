# Changelog

What changes from one version of Wixen-Shell to the next. Versions follow
[Semantic Versioning](https://semver.org): while the version starts with 0, a minor version
(0.x) may change the configuration or `wxm` in a way that needs your attention.

French translation: [CHANGELOG.fr.md](CHANGELOG.fr.md).

## [0.1.0] - Unreleased

First release.

### Added

- **Tiling**: dwindle layout, floating and pinned windows, fullscreen and focus mode, window
  rules, focus follows the mouse, move and resize with the mouse or the keyboard.
- **Animations** at the refresh rate of the screen for every change of layout, workspace or
  window, drawn from live images of the windows.
- **Workspaces per monitor**, restored after a restart; monitors plugged in or out keep their
  workspaces. Snapshots remember and show again the workspace of every monitor.
- **Top bar** on each monitor: workspaces, window title, clock, system usage, network, volume,
  media, notifications, notification-area icons and minimized windows.
- **Launcher** (`Win` alone): applications, open windows, commands, system actions, calculator,
  web searches and your own entries, with fuzzy search ranked by use.
- **Dock** with the applications starred in the launcher and live thumbnails of their windows.
- **Overview** (`Win+Space`): every workspace of a monitor as live miniatures.
- **Windows integration**: optional hiding of the taskbar, Snap turned off and conflicting
  Windows settings adjusted while Wixen-Shell runs, all put back when it stops.
- **Classic Windows mode** (`Win+Escape`) pauses Wixen-Shell and comes back to the same state.
- **English and French**, following the language of Windows.
- **`wxm`**, a command-line client to drive Wixen-Shell from scripts.
