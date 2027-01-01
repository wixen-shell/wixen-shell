# Wixen-Shell — to do

## Next

- **Tabbed groups**: several windows stacked in one tile, with tabs to switch between them.
- **Floating layout**: a workspace whose windows open floating, next to `dwindle`, `master` and
  `focus`; those that were tiled find their place again when it leaves it.
- **Scrolling layout** ("Ruban" in French): columns side by side that scroll, a new one never makes
  the others smaller. On its own monitor only: whole columns are shown, the others are hidden.
- **`wxm events`**: a stream of events in JSON (focus, workspace, window opened / closed,
  monitor) for scripts and widgets; `wxm` only answers one-off queries today.
- **Richer window rules**: open on a given workspace or monitor (`workspace N`, `monitor N`),
  per-application opacity.
- **Clipboard history in the launcher**, under its own prefix.
- **Screenshot**: a region, a window or the screen, as a system action and a dispatcher, copied
  to the clipboard.

## Later

- **Swallowing**: a graphical application started from a terminal takes the terminal's place,
  and the terminal comes back when it closes.
- **Submaps**: a key mode (resize mode: arrows alone resize until `Escape`).
