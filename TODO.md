# Wixen-Shell — known limitations / to improve later

- **Title-bar buttons played by Wixen-Shell (close, minimize, maximize)**: works for windows
  that report their buttons to Windows (`WM_NCHITTEST` → `HTCLOSE` / `HTMINBUTTON` / `HTMAXBUTTON`: Firefox, Claude,
  classic Win32 apps). It does not work for File Explorer (Windows 11 XAML title bar) nor for
  frameless Electron apps (Obsidian...), which handle their buttons themselves. Alt+F4 and
  `killactive` animate for every window.
  Ideas: detect the X area from `DWMWA_CAPTION_BUTTON_BOUNDS` or UI Automation
  (`UIA_ButtonControlTypeId` named "Close") for those windows; `wixen-shell probe-close` lists
  which open windows report `HTCLOSE`.
