# Changelog

What changes from one version of Wixen-Shell to the next. Versions follow
[Semantic Versioning](https://semver.org): while the version starts with 0, a minor version
(0.x) may change the configuration or `wxm` in a way that needs your attention.

French translation: [CHANGELOG.fr.md](CHANGELOG.fr.md).

## [0.1.0] - Unreleased

The first version with a number. Your configuration may need changes: see **Changed**.

### Added

- **Installer**: Wixen-Shell-Setup installs Wixen-Shell for every user of the computer, can
  start it with Windows as administrator, updates an installed version in place and comes with
  an uninstaller. Your configuration is kept.
- **Welcome**: a window at the first start shows what Wixen-Shell does, the essential
  shortcuts as your configuration sets them, and where the configuration is. The tray menu
  shows it again.
- **What's new**: this window, shown at the first start of a new version and from the tray
  menu, which also shows the version. After an update, its "Replace my configuration" button
  puts the new default configuration in place; yours is kept next to it as a `.bak` copy.
- **Snapshots**: `Win+Shift+F1` to `F4` remember the workspace shown on every monitor,
  `Win+F1` to `F4` show them all again. A bar module shows one square per snapshot: a click
  recalls it, a right click forgets it. Snapshots survive a restart.
- **Layout module** in the bar: whether the shown workspace is tiled or in focus mode (the
  number of windows it keeps minimized in its tooltip); a click toggles the focus mode.

### Changed

- **Configuration**: workspaces and monitors are no longer reached by number, in binds as in
  window rules: use `+1` / `-1`, `e+1` / `e-1`, `previous` or `empty`.
- **Configuration**: an option or keyword Wixen-Shell does not support is now reported as an
  error instead of being ignored. `follow_mouse`, `warp_cursor`, `focus_on_activate`,
  `drag_threshold` and `scroll_event_delay` go in the `wixen` section; animation durations are
  in milliseconds.
- **Default configuration**: float / pin on `Win+S` / `Win+Shift+S`; `Win+Shift+PgUp` /
  `Win+Shift+PgDn` move the window to the previous / next workspace; `Win+Shift+wheel` moves
  the shown workspaces to the next monitor.
- **`wxm`**: `wxm windows` replaces `wxm clients`; JSON fields are in snake_case (`hwnd`,
  `index`, `work_area`...).
- **Centred windows** (window rule `center`) stay centred: dropped, sent to another workspace
  or resized, they go back to the centre of their monitor.
- **Restart and classic Windows mode** bring back the whole state, minimized windows included:
  tiled or floating, pinned, the layout of each workspace, its fullscreen window and focus mode.

### Fixed

- **Notification centre**: "Clear all" no longer closes the window under its button.
