# Building Wixen-Shell from source

<p><b>English</b> · <a href="fr/development.md">Français</a></p>

## Requirements

[Rust](https://rustup.rs) 1.88 or newer with the MSVC toolchain, and the Windows SDK (installed
with the Visual Studio C++ build tools; it provides `rc.exe`, which embeds the icon).

```powershell
cargo build --release
cargo test --workspace
```

## Installing your build

`install.ps1` builds and installs your working copy. Run it from a normal (non-administrator)
PowerShell, and again after each `git pull`:

```powershell
.\install.ps1                 # build, install in Program Files, start with Windows as administrator, launch
.\install.ps1 -NoAdmin        # the same with normal rights, in %LOCALAPPDATA%\Programs (no UAC prompt)
.\install.ps1 -NoAutostart    # without starting with Windows (normal rights)
.\install.ps1 -Uninstall      # remove it (your configuration is kept)
```

A build installed this way is updated with `install.ps1`, not by the update check. Set
`update_check = false` in your configuration, or the update check would install a released
version over your build (or next to it, with `-NoAdmin`).

## Test mode

Test mode runs a separate instance on synthetic windows, without touching yours:

```powershell
.\target\release\wixen-shell.exe --test 3 --no-keys
.\target\release\wixen-shell.exe --test 2 --script "workspace +1; sleep 500; snap out.bmp; quit"
```

## How the code is organised

- `crates/wixen-core`: the platform-independent part (workspaces, dwindle layout, dispatchers,
  configuration parser), covered by unit tests.
- `crates/wixen-shell`: the application. `app/` is the window manager itself, `ui/` what it draws
  (bar, panels, launcher, overview, dock), `sys/` the Windows side (windows, monitors, hooks,
  taskbar, settings), `compositor/` the animation overlay.
- `crates/wxm`: the command-line client.

Moving real windows on every frame stutters on Windows, so the animations are drawn by
`compositor/`: a GPU overlay of live DWM thumbnails, while the real windows move once per
transition.

## The setup and releases

`.\installer\build.ps1` builds the setup with [Inno Setup 6](https://jrsoftware.org/isinfo.php)
(`winget install JRSoftware.InnoSetup`). A release is made by pushing a `vX.Y.Z` tag: see
[RELEASING.md](../RELEASING.md).
