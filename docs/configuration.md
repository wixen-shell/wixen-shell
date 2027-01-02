# Configuring Wixen-Shell

<p><b>English</b> · <a href="fr/configuration.md">Français</a></p>

Everything about Wixen-Shell is set in one file, `%APPDATA%\Wixen-Shell\wixen-shell.conf`. It is
created at the first start from the default configuration, and the tray icon opens it for you.
Save it and the change applies at once; a line with a mistake is shown at the top of the screen,
and the rest still applies. The file must be in UTF-8: if it cannot be read, the configuration in
use is kept.

This guide walks through what you can change. For the exhaustive list, the
[default configuration](../config/wixen-shell.conf) comments every option: it is the reference.
A copy of it sits next to `wixen-shell.exe` as `wixen-shell.default.conf`.

## Contents

- [Syntax](#syntax)
- [Sections](#sections)
- [Layouts](#layouts)
- [Background of the panels](#background-of-the-panels)
- [The bar](#the-bar)
- [Bar menus](#bar-menus)
- [Wallpapers](#wallpapers)
- [Key binds](#key-binds)
- [Window rules](#window-rules)
- [The launcher](#the-launcher)
- [Screen sharing](#screen-sharing)
- [Default key binds](#default-key-binds)
- [Command line: wxm](#command-line-wxm)
- [Installation and updates](#installation-and-updates)
- [Files](#files)

## Syntax

```ini
# A comment
$terminal = wt.exe                  # a variable, used as $terminal below

general {                           # a section
    gaps = 10
}
decoration:rounding = 8             # the same as one line in a section

exec-once = $terminal               # run once, when Wixen-Shell starts
exec = my-script.cmd                # run at every start and reload
source = ~/wixen/binds.conf         # include another file (relative to this one)
```

## Sections

| Section | What it sets |
|---|---|
| `general` | `gaps` (default 10): to the screen edges and between windows (half of it on each side of a window); `layout` (`dwindle`, the default, `master`, `scrolling`, `focus` or `floating`): the [layout](#layouts) of a new workspace; `panels_detached` (default true): the bar and the dock float off the screen edges with rounded corners (the bar half the gaps from the top and the gaps from the sides, the dock half the gaps from the bottom, or the gaps from its side), false: attached to them, square; `panels_blur` (default true), `panels_blur_size` (0 to 100, default 16), `panels_opacity` (0 to 1, default 0.85) and `panels_light_factor` (0 to 1, default 0.8): the [background of the panels](#background-of-the-panels); `active_border` (default 3): how the focused window shows, every window keeping Windows' 1 px border in the inactive colour: 0 nothing else, 1 that border in the accent colour, above 1 that border too and a border that thick drawn around it by Wixen-Shell in the accent colour, with its rounded corners (both fade in quickly on the next window); `active_border_accent` (`dark`, `normal`: the default, `light`) its shade of the accent colour; `active_border_glow` (0 to 60, default 0: none) the width of a glow around the focused window, in the same colour, whatever `active_border` is. |
| `decoration` | Rounded corners; `dim_inactive` (default false): the windows without the focus are dimmed, by `dim_strength` (0 to 1, default 0.5); `dim_behind_floating` (default true): while a floating window has the focus, its monitor is dimmed behind it, tiled windows and wallpaper, by `dim_floating_strength` (0 to 1, default 0.25), if it shows tiled windows; not if all the floating windows it shows are smaller than `dim_floating_min_size` (0 to 100, default 25, percent of the monitor; 0: whatever their size), such as a Teams call made small; `dim_blur` (default true): behind that window, it is blurred too, by `dim_blur_size` (0 to 100, default 3, pixels at 100 % scaling), whatever `dim_floating_strength` is (even 0). The view of an application's windows (`appview`) is dimmed and blurred the same way, whatever `dim_behind_floating` is. |
| `animations` | Animations on or off; `resized`: what a window that changes size shows grows and shrinks with it (`zoom`, the default), or stays at its true size while the window opens or closes around it (`true_size`); `resized_hold` (0 to 1000 ms, default 75): how long such a window first shows its picture from before, at its true size, while its application draws it again (too short, a part of it is empty on the way; 0: not at all); `bezier` curves, `animation` lines (duration, curve, style) for windows and workspaces. With `popin N%`, a window opens from N % of its size and closes to it; minimized, or restored from Wixen-Shell, it is also drawn towards its icon in the bar (`minimized` module), the further the lower N. `windowsMinimize` sets both apart from the opening and the closing (not set: 250 ms, slow at both ends, `popin 30%`). |
| `dwindle` | The `dwindle` [layout](#layouts): keep the split direction, split ratio. |
| `wixen` | Wixen-Shell itself: language, updates, focus and mouse, colours, mouse pointers, desktop icons. |
| `bar` | Height, font, time and date formats, and the modules it shows; its [background](#background-of-the-panels); `joined_panels` (default true): the [panels its icons open](#panels) and its [menus](#bar-menus) come out of it. |
| `launcher` | Number of results (`max_results`); the folders whose [files](#the-launcher) it finds (`files`); its [background](#background-of-the-panels); `joined_dock` (default true): it [comes out of the dock](#the-launcher), one with it; your own entries (`entry`). |
| `dock` | Icon size; `position` (`bottom`, the default, `left` or `right`): the screen edge it is at; on a side it is a column, in line with the bar's sides and with the tops and bottoms of the windows, that fades in and out; `extend` (default false): all along that edge, but the gaps at its ends when detached (always with `panels_detached = false`), the applications (pinned, then the others) at its left and the buttons at its right (at its top and its bottom on a side); `always_visible` (`off`: the default, shown while no window covers its place or with the mouse on its screen edge, where it must rest a moment if another monitor is past it; `primary`: always on the main monitor; `active`: always on the monitor that has the focus, it follows it from one to another a moment later (150 ms), its place with it; `all`: always on each monitor), its place then kept free of windows, out of sight under a fullscreen window; `per_monitor` (default false): a dock shows only the applications not pinned that have a window on its monitor (ignored with `always_visible = primary`); `pinned_windows` (default false): the windows pinned to every workspace (`pin`) count on the dock (marks, applications not pinned, windows shown above an icon); its [background](#background-of-the-panels); `button = Label, icon, dispatcher[, args]` (one line per button, in order): a button at the end of the dock, past a separator, that runs a dispatcher of the keybinds on the dock's monitor, its icon a Segoe Fluent Icons code (`E71D`) or a file, its label shown on hover (the default configuration has the workspaces view and the launcher). Past the screen's edge, the applications not pinned scroll with the wheel. |
| `overview` | The workspaces view: its [background](#background-of-the-panels). |
| `menubar` | The bar's menus. |
| `wallpaper` | Windows Spotlight or GitHub wallpapers. |

The options of the `wixen` section you are most likely to touch:

| Option | Default | Effect |
|---|---|---|
| `language` | `auto` | `auto` (the language of Windows), `en` or `fr`. |
| `follow_mouse` | `true` | The window under the mouse gets the focus; `false`: click to focus. |
| `follow_mouse_delay` | `0` | Milliseconds before the hovered window gets the focus (30-50 avoids flicker). |
| `hide_desktop_icons` | `true` | Hide the desktop icons while Wixen-Shell runs. |
| `update_check` | `true` | Look for a new version once a day. |
| `share` | `true` | [Screen sharing](#screen-sharing): be found by the other Wixen-Shells of the network. |
| `auto_accent_color` | `true` | Windows' accent colour taken from the wallpaper. |
| `accent_title_bars` | `true` | The accent colour on title bars. |
| `breeze_cursor` | `true` | KDE's Breeze mouse pointers instead of Windows' own. |
| `breeze_accent_cursor` | `true` | Their outline in the accent colour. |
| `breeze_theme_cursor` | `auto` | `light`, `dark`, or `auto` (follows Windows' light or dark mode). |
| `pointer_blur` | `true` | A motion blur for the mouse pointer: fading copies of it along its path while it moves fast, and when Wixen-Shell moves it (`warp_cursor`) (after the [Pointer Afterimage Motion Blur](https://github.com/sidlikesgrapess/CursorMotionBlur) Windhawk mod, Unlicense). Paused while a fullscreen application is in front. |
| `pointer_blur_sensitivity` | `medium` | How slow a movement still shows the blur: `low` (fast movements only), `medium` or `high` (slower movements too). |
| `urgent_popup` | `bottom_right` | Where a hidden window asking for attention shows its thumbnail (click it to go there), or `none`: a window that flashes, or that an application activates on a workspace not shown (the browser window in which a link opens). |
| `overflow` | `float` | Where a window opened (or restored) on a workspace with no room left goes, each window keeping its minimum size: `float`, it floats in the middle of the screen until there is room, then it is tiled by itself (`togglefloating` or `pin` keeps it floating for good); `workspace`, on a new workspace right after that one. A window you move there or tile yourself always floats until there is room. Before that, a window that does not fit where it should go is tiled where there is room. A banner tells each case. |
| `minimized_previews` | `top` | Where an empty workspace shows the pictures of its minimized windows: `top`, `center` or `bottom`. |

## Layouts

Each workspace places its windows in its own way:

- **`dwindle`**: each new window splits the place of another one in two.
- **`master`**: a large window, and the others stacked beside it, or below it on a vertical screen, at
  equal heights. A new window goes to the stack. `Win+Shift+arrow` towards the large one swaps with it,
  and `Win+Ctrl+arrows` or the mouse change its size, 55 % of the screen at first. When it closes, the
  first of the stack takes its place.
- **`scrolling`**: a column for each window, side by side, of which the screen shows two; a single window
  has all of it. A new one opens right after the focused one, and the others keep their width. The
  columns out of the screen are hidden, never on the next monitor: `Win+arrows` scroll to them, and go to
  the next monitor after the last one; `Win+Alt+wheel` scrolls by one column and stays on the monitor
  under the mouse. `Win+Shift+arrows` move the column, `Win+Ctrl+arrows` or the mouse
  move the border between the two shown. On a vertical screen, rows one above the other. When their
  minimum sizes do not leave room for two, a single one is shown. The workspaces view shows the
  columns that are on the screen; the bar's `title` module lists all the windows.
- **`focus`**: a single window, the others minimized; one restored or opened takes the place.
- **`floating`**: no window is tiled. Each floats in the middle of the tile it had, or where its
  application opens it; `Win+F` enlarges one to the whole workspace, and back. When the workspace leaves
  this layout, they are tiled again, each in its place, apart from those that floated already; when it
  comes back to it, each goes where it was left. `Win+C` does nothing there.

A new workspace takes the one of `general:layout`. `Win+T` then goes to the next one, and a click on the
bar's `layout` module lists them. `Win+F` goes to `focus`, and back to the one before. A workspace keeps
its layout through a restart, even when `general:layout` changes.

## Background of the panels

What is behind a panel shows through its colour, blurred or not. These options set it for
everything Wixen-Shell draws: the bar, the dock, the launcher, the workspaces view, and what has no
setting of its own (the labels, the dock's thumbnails, the Welcome and layout windows). The bar's
panels take the bar's, or this one with `bar:joined_panels = false`.

| In `general` | Default | Effect |
|---|---|---|
| `panels_blur` | `true` | Blur what is behind. `false`: it shows sharp (a higher opacity then keeps the text readable). |
| `panels_blur_size` | `16` | How blurred, 0 (not at all) to 100, in pixels at 100 % scaling. |
| `panels_opacity` | `0.85` | Opacity of the panel's colour: 0 (none) to 1 (opaque, nothing shows through). |
| `panels_light_factor` | `0.8` | In Windows' light mode, what every opacity but 1 is multiplied by, those of the sections below too (0 to 1; 1: the same as in dark mode). A light colour hides more of what is behind it than a dark one. |

The `bar`, `dock`, `launcher` and `overview` sections take `blur`, `blur_size` and `opacity`, each in
place of the general one (the default configuration gives the dock `blur_size = 8` and
`opacity = 0.6`):

```ini
general {
    panels_blur_size = 20
}
bar {
    opacity = 1
}
overview {
    blur_size = 60
    opacity = 0.3
}
```

## The bar

The bar has three sections, left, centre and right, and you choose what goes in each:

```ini
bar {
    modules_left = workspaces layout snapshots space media
    modules_center = title date menus
    modules_right = minimized space cpu ram space tray network volume power notifications wallpaper clock user
}
```

The modules: `workspaces`, `layout`, `snapshots`, `minimized`, `title`, `clock`, `date`, `cpu`,
`ram`, `disks`, `tray`, `network`, `volume`, `power`, `notifications`, `media`, `user`, `wallpaper`,
`share` (who you share your screen with, see [Screen sharing](#screen-sharing)), `menus`, `dashboard`
(see [Dashboard](#dashboard)), and `space` to add a gap (repeat it for a wider one). Colours follow Windows: the
accent colour, which comes little by little when it changes (at once with `animate = false`), light or dark
mode.

A `primary` block gives the main monitor's bar its own lists, a `secondary` block the other
monitors' bars; a list they do not give is the one of `bar`:

```ini
bar {
    modules_right = minimized space cpu ram space tray network volume power notifications clock user
    secondary {
        modules_right = minimized space cpu ram space clock
    }
}
```

When both the main monitor's bar and the others' have `media`, it shows on the focused
monitor's bar only, and goes from bar to bar with the focus.

### Panels

A right click on `volume`, `network` or `power`, or a left click on `user`, `title` or `layout`, opens a panel,
and so does the mouse resting on `media`. The other button only closes the panel that is open. A panel comes out
of the bar, which seems to stretch down at that place: a single background is behind both, with one
border around them. With `joined_panels = false`, panels are windows of their own, a little below the
bar, that fade in:

```ini
bar {
    joined_panels = false
}
```

While one is open, another panel or menu that takes its place glides there: the background moves and
changes size, and the text fades. `animate = false` shows, changes and closes a joined panel at once.

The [bar's menus](#bar-menus) and those of the `wallpaper` and `layout` modules come out of the bar too; with
`joined_panels = false`, Windows draws them. The menus of the notification-area icons belong to their
applications: they stay apart from the bar.

### Windows of the monitor

A left click on `title` lists the windows of all the workspaces of that monitor, minimized ones
included. Without a focused window there, the module shows how many are open, to click all the same.
A click on a window goes to it, on its workspace, and restores it if it is minimized; a click on the
name of a workspace shows that workspace. With the mouse on a window, two buttons minimize it (or
restore it) and close it; a middle click closes it too. The list stays open meanwhile, to do so with
several.

A right click on a window shows what else can be done with it: send it to another workspace, or to a
new one, without leaving the one shown; make it float, or tile it again; pin it to every workspace;
close it.

With the keyboard: the arrows go from window to window, a letter to the next application that begins
with it, `Enter` goes to the window, `Delete` closes it, `→` shows what else can be done with it,
`Escape` goes back, then closes.

### Dashboard

Put the `dashboard` module in a section of the bar: it shows nothing there, but a left click on that
section, from its first module to its last, opens a panel out of it. Another one, `Escape` or a click
elsewhere closes it. The modules of the section that have a click or a panel of their own keep them
(the media and the volume for example): the clock, the date, the processor, the memory, the disks
and the gaps open the dashboard.

```ini
bar {
    modules_center = clock date dashboard
}
```

It has four tabs, and opens on the one it was on:

- **Calendar**: the time, the date, the number of the week and of the day, then a month. The arrows,
  the wheel or `↑` `↓` go to another month, a click on its name or `Home` back to this one. The days
  and the weeks follow Windows' regional settings. Below, how long you have been signed in.
- **Performance**: the processor, the memory, the graphics card and the disk, on dials and over the
  last minute; how busy each core is; the memory left, the processes and other figures. The processor's
  speed, the graphics card's memory and what goes through the disks are under the dials.
- **Applications**: the six that use the most of the processor, or of the memory: click the name of the
  column. All the processes of an application count together. Wixen-Shell is left out: it would mostly be
  there for drawing the dashboard. A click on one with a window brings it to the front.
- **Network and disks**: what is received and sent, now and since the tab was opened, the room left on
  each disk, and what is read and written.

A tab reads what it shows only while it is open: apart from the processor and the memory, its lines
begin then.

`←` and `→` go from one tab to the other.

### Battery and brightness

The `power` module is for laptops: a battery that fills up, with a bolt while plugged in. It takes
the warning colour under 20 %, or when the battery empties although the computer is plugged in.
Its tooltip gives the charge and the time left. The wheel over it changes the brightness of the
built-in screen by 5 %, and a right click opens a panel:

- the battery, and the power it really gains or loses, measured on its charge: it shows after a
  few minutes;
- the brightness of the built-in screen (not of external monitors);
- Windows' power mode, which has one choice plugged in and one on battery: the panel shows and
  changes the one in use;
- keep the screen on: neither the screen nor the computer goes to sleep by itself, until you turn
  it off or quit Wixen-Shell. The battery takes the accent colour meanwhile;
- the battery's health: what it holds of what it held new, and its charge cycles.

On a computer without a battery, the module does not show.

## Bar menus

Put the `menus` module in a section of the bar: a right click on that section turns it into a menu
bar, another one brings it back (it also comes back on its own a few seconds after the mouse leaves
the bar). The modules of the section that have a right click or a panel of their own (volume, network,
power, user, title, notifications, media, wallpaper, snapshots, tray icons) do not turn it.
Each entry runs a dispatcher, like a key bind, and shows the key bound to the same action.

```ini
menubar {
    menu = Window
    item = Float, togglefloating,
    icon = E7C4                                # a Segoe Fluent Icons glyph, by its code
    item = ---                                 # a separator
    item = Close, killactive,
    icon = %SystemRoot%\System32\shell32.dll   # or a file's icon
}
```

An entry that runs a program shows that program's icon; `icon =` gives it another one. The glyph
codes are listed in Microsoft's
[Segoe Fluent Icons](https://learn.microsoft.com/windows/apps/design/style/segoe-fluent-icons-font)
documentation.

A menu can also show a folder: `folder =` adds its files, which open as from the Explorer, and
its subfolders as submenus, read each time the menu opens (hidden files left out). A PowerShell
script (`.ps1`) runs in a PowerShell window, which stays open after it. The menu's title is
yours, and items and folders can share a menu:

```ini
menubar {
    menu = My scripts
    folder = %USERPROFILE%\Scripts
    extensions = yes                           # show the files' extensions (default: no)
    sort = date                                # name (default), date (newest first) or type
    exclude = *.ps1, Archives                  # names left out (* and ?), subfolders too
}
```

Subfolders come first whatever the order. `exclude` compares whole names, any case, of files
and subfolders alike, in the subfolders too; several `exclude` lines add up.

A `submenu { }` block in a menu is a submenu, its `title` first, then its `icon` if any; it
holds what a menu holds, other submenus included:

```ini
menubar {
    menu = Tools
    item = Terminal, exec, wt
    submenu {
        title = Network
        icon = E968                            # the submenu's icon (default: ☰, E700)
        item = Connections, exec, ncpa.cpl
        folder = %USERPROFILE%\Scripts\Network
    }
}
```

With a menu open, the mouse over another title opens that one. A submenu, or a subfolder, takes the
place of the menu it is in, with a line at its top to go back; a menu too long for the screen scrolls
with the wheel. With the keyboard: the arrows go from line to line and from menu to menu, a letter
goes to the next line that begins with it, Enter chooses, Escape goes back, then closes. With
`joined_panels = false` in the `bar` section, these are Windows' own menus, whose submenus open
beside them.

The default menus are written in the language chosen in the setup.

## Wallpapers

Wixen-Shell can show Windows Spotlight's pictures, but at your pace: the next one when you ask,
favorites, pictures you never want to see again, and the same picture on the lock screen. When
it is on, it replaces Windows' own Spotlight; its last picture stays when you quit. It can also
take its pictures from wallpaper banks on GitHub.

```ini
wallpaper {
    enabled = true
    source = spotlight      # or github: the github repositories' pictures; favorites: the favorites only
    github = dharmx/walls   # with source = github: owner/repo or owner/repo/folder, separated by commas
    interval = daily        # daily, weekly, or a duration like 2h, 45m (0: only when you ask)
    lock_screen = true      # the same picture on the lock screen
    keep = 50               # pictures kept in the history (favorites always are), and among the excluded ones
    preload = 4             # new pictures downloaded ahead (1 to 10)
    corner = bottom_right   # where the button of the desktop comes up: top_left, top_right, bottom_left, bottom_right or none
    min_size = 75           # no new picture narrower or lower than that, in percent of the main monitor
}
```

The `wallpaper` bar module is the remote control: a click for the next picture, a middle click
to add it to the favorites (or remove it), a right click for the rest (previous, never show
again, learn more, pause, open the folder). Its tooltip tells you what the picture shows. The
`wallpaper` dispatcher does the same from a key bind, a menu or `wxm`, and `*` in the launcher
lists your favorites.

The next pictures are downloaded ahead (`preload`, 4 by default), so a click does not wait for them.
"Coming up", in the module's menu, lists them: each can be shown right away, or never. When none is
ready, a ring turns around the module's icon until the next one is there; if none comes, the reason
shows under it for a few seconds.

On the desktop, a button fades in when the mouse comes near a corner of the main monitor (`corner`, at
the bottom right by default; `none`: no button). A click on it brings five others out around it: the
previous picture, the next one, add it to the favorites (or remove it), never show it again, and the
gallery. They stay out while the mouse is near. They are as opaque as the dock (`dock:opacity`), without its
blur.

The gallery shows all the pictures, in a strip laid on the wallpaper itself: the pictures already shown on
the left, the one on the desktop in the middle, those to come on the right, with a ring on the one
being downloaded. The strip opens above the windows, and folds a moment after the mouse has left it, or
with a click elsewhere. What is under it darkens towards the bottom, and blurs with it (`panels_blur` and
`panels_blur_size`, in `general`). The wheel moves along it, and more pictures are downloaded as you go towards
those to come, up to 20 of them. A click shows a picture, which comes in from there (`grow`); those to
come before it are passed over, and stay on its left. Over a picture, two buttons add it to the
favorites or exclude it: it is never shown again. Above the strip, the favorites alone, or the
excluded pictures, where the button brings one back. The last `keep` excluded pictures can come back;
the older ones only stay excluded.

`wallpaper gallery` (a key bind, the module's menu or the launcher) opens it from anywhere, with
the keyboard: arrows, Home, End and Page Up / Down to move, Enter to show, Space for the favorites,
Delete to exclude or bring back, Up / Down for the other lists, Escape to close.

With `source = github`, each new picture is picked at random among the JPEG and PNG files of the
`github` repositories (public ones), in the folder given and its subfolders, or the whole
repository. `dharmx/walls/nature` takes only the `nature` folder of `dharmx/walls`; a link
copied from GitHub (`https://github.com/dharmx/walls`) works too. Its tooltip shows the file's
name, folder and repository, and "learn more" opens the file on GitHub. The list of files of each
repository is downloaded again once a day.

A new picture is left out if its width or its height is below `min_size` percent of the main
monitor's (0 to 100, default 75; 0: whatever its size): it would be blurred, enlarged to the whole
screen. At 75 on a 1920 x 1080 monitor, that is 1440 x 810. This keeps out the thumbnails some
repositories hold. The pictures already in the history and the favorites stay.

The next picture comes in over the one shown, as `animation = wallpaper, 1, 900, smooth, grow` says
in the `animations` section (on or off, duration, curve, style):

- `grow` (default): in a circle that opens from the module's icon in the bar;
- `wipe`: behind a slanted front that crosses the screen;
- `zoom`: it settles in place while it fades in;
- `fade`: it fades in;
- `random`: one of these each time.

Off, the picture changes at once. Where the desktop shows its icons (`hide_desktop_icons = false`),
Windows' own fade is used, whatever the style: the effect would hide them.

The pictures are kept in `%APPDATA%\Wixen-Shell\wallpapers`, the favorites in its `favorites`
folder, the excluded ones in `excluded`.

## Key binds

```ini
bind  = MODS, KEY, DISPATCHER, ARGS      # a key
binde = MODS, KEY, DISPATCHER, ARGS      # repeats while held
bindr = , SUPER_L, launcher,             # the Win key released alone
bindm = MODS, mouse:left, movewindow     # drag with a mouse button (movewindow, resizewindow, moveworkspace)
bindc = MODS, mouse:right, minimize      # click with a mouse button
```

Modifiers are `SUPER` (Win), `SHIFT`, `CTRL` and `ALT`, combined with spaces (`SUPER SHIFT`).
Keys are letters, digits, `left`, `pageup`, `F1`, `SPACE`, `Escape`…, and `mouse_up` /
`mouse_down` for the wheel.

A dispatcher is an action. The same ones work in key binds, bar menus, the launcher (`:`) and
`wxm dispatch`:

| Dispatcher | Effect |
|---|---|
| `exec CMD` | Run a command, in your user folder. |
| `launcher [TEXT]` | Open the launcher, with text already typed (`#` key binds, `@` open windows, `/` files, `=` calculator…). |
| `killactive`, `minimize` | Close / minimize the focused window. Restored, a tiled window goes back to its place in the tiling. |
| `movefocus l\|r\|u\|d`, `movewindow DIR`, `swapwindow DIR` | Focus, move, swap in a direction. |
| `resizeactive DX DY` | Resize the focused window. |
| `togglefloating`, `pin`, `togglepinned` | Float, pin (on every workspace of its monitor), minimize / bring back the pinned windows. |
| `layout [dwindle\|master\|scrolling\|focus\|floating]` | The [layout](#layouts) of the workspace; the next one without a name. |
| `focus`, `fullscreen`, `togglesplit` | The `focus` layout, or back to the one before (a floating or pinned window is only enlarged to the whole workspace, until it is moved or resized), fullscreen, split direction (`dwindle`). |
| `cyclenext [prev]`, `cyclefloating [prev]` | Next window, turn the pile of floating windows. |
| `workspace +1\|-1\|e+1\|e-1` | Next / previous workspace (`e`: existing ones only). |
| `movetoworkspace +1\|-1`, `movetoworkspacesilent ...` | Send the window to another workspace (and follow it, or not). |
| `rotateworkspaces +1\|-1`, `focusmonitor DIR` | Shift the shown workspaces one monitor over, focus another monitor. |
| `scrollcolumns +1\|-1` | `scrolling` layout: scroll to the next / previous column. |
| `savesnapshot N`, `snapshot N`, `deletesnapshot N` | Remember, show again, forget what every monitor shows. |
| `overview`, `appview`, `dock N`, `focusurgent` | Overview, windows of the focused application, N-th dock application, window asking for attention. |
| `toggletaskbar`, `toggleclassic`, `reload`, `exit` | Show the Windows taskbar or hide it again (no dock meanwhile), classic Windows, reload, quit. |
| `wallpaper next\|prev\|gallery\|favorite\|ban\|info\|pause\|folder` | Next / previous picture, open or close the gallery, star the picture, never show it again, learn more, pause the changes, open the folder. |

## Window rules

A rule says how a window opens. Every matcher must match, and values are regular expressions:

```ini
# windowrule = EFFECT, MATCHER[, MATCHER...]
windowrule = float, class:^(CalculatorApp)$
windowrule = size 60% 70%, class:^(notepad)$
windowrule = center, class:^(notepad)$
windowrule = pin, class:^(Taskmgr)$
```

Matchers: `class` (the executable's name without `.exe`), `title`, `wclass` (the Win32 window
class), `floating`. Effects: `float`, `tile`, `size W H`, `move X Y`, `center` (floating and
pinned windows only), `fullscreen`, `focus`, `pin`, `maximize` (its maximize button is the
application's, not the focus mode). To find a window's class and title, run `wxm windows`.

## The launcher

The launcher comes out of the dock, on the monitor in use: a single background, the launcher's, is
behind both, with one border around them. A dock out of sight comes with it, and leaves with it. The
smaller of the two adapts: a dock narrower than the launcher widens while it is open, its icons where
they were, and out of a wider one the launcher comes in the middle.

- With the dock at the bottom, the search field is right above it, and the results go up from there:
  the best one is next to the field, and `↑` goes to the next one.
- With the dock on the left or the right, the launcher comes out sideways, its field at the top and
  its results below, as usual.

The dock's icons can still be clicked, but show neither names nor thumbnails meanwhile. Where there
is no dock (a window is fullscreen, or `dock:always_visible` keeps it on another monitor), the
launcher is a window of its own in the middle of the screen. To have it so everywhere:

```ini
launcher {
    joined_dock = false
}
```

It finds your files by their names: three at most among the other results, once three letters are typed,
and as many as there are after a `/`.

- Type words of the name, in any order, without minding capitals or accents; a word of the folder it is
  in works too, as long as another is in the name: `/invoices june`.
- `/` alone shows the files written last.
- `Enter` opens one, `Alt+Enter` shows it in its folder, and `Ctrl+C` copies its path.

It searches your user folder, read again in the background when the launcher opens. What is hidden or
starts with a dot is left out, as is what programs keep for themselves (`AppData`) or make again when
needed (`node_modules`, the `target` of Rust). What the files contain is not searched. To
search other folders, or none:

```ini
launcher {
    files = ~, D:\Projects      # ~ is your user folder; none: no files
}
```

You can add your own entries:

```ini
launcher {
    entry = My project, code C:\Users\me\my-project
}
```

A prefix narrows the search. `?` alone lists them all, and `Enter` chooses one:

| Prefix | Searches |
|---|---|
| `=` | calculator |
| `>` | a command, like `Win+R` |
| `:` | a Wixen-Shell dispatcher |
| `!` | system actions |
| `@` | open windows |
| `/` | files and folders |
| `?` | the web (or `g`, `yt`, `w`, `gh`, `ddg`, `maps` followed by a space) |
| `#` | key binds |
| `*` | favorite wallpapers |
| `&` | Wixen-Shell users to share your screen with |

`Ctrl+Enter` runs as administrator, `Shift+Enter` opens on a new workspace, and `Ctrl+D` adds an
application to the dock. While you type, the launcher shows the keys that do something with the selected
result.

## Screen sharing

Wixen-Shell can show your screen to another Wixen-Shell user on your local network. In the
launcher, `&` lists the users heard of (their name, computer and IP address; you can also type
an IP address), and `:` has a *Share my screen* entry. Pick someone: they are asked whether they
accept, then your screen (the monitor you are on, mouse pointer included) shows in a window of
theirs, which Wixen-Shell tiles like any other. The bar's `share` module shows who you share
with; a click on it stops, as does *Stop sharing* in the launcher (`&` or `:`) or in the tray
icon's menu. Closing the window stops it too, and so does unplugging the monitor shared, moving it
or changing its resolution. `wixen:share_fps` (default 15, 1 to 30) is how many
pictures a second it sends at most: more is smoother, but asks more of the network and of the
computer sharing.

Only on networks Windows counts as private or domain, never public ones: Wixen-Shell announces
its user and listens there only, on port 52770 (TCP and UDP; the installer allows it through the
Windows firewall for those networks, and blocks public ones). Your screen goes to the person you picked alone, after they
accept, but it is not encrypted, and the names shown are those each Wixen-Shell announces.

`wixen:share = false` turns this off: your computer no longer announces itself, the port is closed,
and nobody can ask to share a screen with you. You can still share yours by typing an IP address.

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
| `Win+Q` / `Alt+F4` | close the window |
| `Win+arrows` / `Win+Shift+arrows` / `Win+Ctrl+arrows` | focus / move / resize |
| `Win+C` / `Win+Shift+C` | float / pin (shown on every workspace of its monitor) |
| `Win+X` | minimize the pinned windows of the monitor; again: bring them back |
| `Win+T` | next layout of the workspace: dwindle, master / stack, scrolling, focus, floating |
| `Win+J` / `Win+F` / `Win+Shift+F` | toggle split / focus mode / fullscreen |
| `Win+1..0` | N-th application of the dock (hold `Win` to see the numbers) |
| `Win+wheel`, `Win+PgUp` / `Win+PgDn` | previous / next workspace of the monitor |
| `Win+Shift+PgUp` / `Win+Shift+PgDn` | move the window to the previous / next workspace |
| `Win+Shift+wheel` | the shown workspaces move one monitor to the right / left |
| `Win+Alt+wheel` | scroll to the previous / next column (`scrolling` layout) |
| `Win+Shift+F1..F4` / `Win+F1..F4` | remember / show again what every monitor shows (snapshot) |
| `Win+left drag` / `Win+right drag` | move / resize |
| `Win+Shift+left drag` | take the shown workspace to another monitor (the two swap) |
| `Win+left click` / `Win+Shift+left click` | turn the pile of floating windows like a deck of cards |
| `Win+right click` | minimize the window under the cursor |
| `Win+B` | show the Windows taskbar, or hide it again |
| `Win+Escape` | classic Windows (Wixen-Shell paused) and back |
| `Win+Shift+R` | reload the configuration |
| `Win+M` | quit Wixen-Shell (every window is put back) |

## Command line: wxm

`wxm` talks to the running Wixen-Shell. The setup puts it in the `PATH`.

```powershell
wxm dispatch workspace +1     # any dispatcher
wxm dispatch exec wt.exe
wxm dispatch launcher =       # the launcher with text already typed
wxm reload                    # reload the configuration
wxm windows                   # managed windows (class, title…)
wxm activewindow
wxm workspaces
wxm activeworkspace           # the focused monitor's workspace
wxm monitors
wxm -j windows                # JSON output, for scripts
wxm version
```

## Installation and updates

**Start with Windows.** Wixen-Shell runs as administrator, through a scheduled task
(`Wixen-Shell-` and the identifier of your account) that spares you the UAC prompt. It starts it at
logon, or only when you start it yourself: the tray menu changes this, and so does
`wixen-shell autostart on | off | status`, from an administrator terminal. On another administrator
account of the computer, Windows asks the first time only.

**Silent install:** `Wixen-Shell-Setup-<version>.exe /VERYSILENT`. Over an installed version, it
leaves the start with Windows as it is.

**Updates.** A minute after it starts, then every 24 hours, Wixen-Shell reads the latest release
on GitHub. If it is newer, a window shows its changes: **Install** downloads the setup, runs it
silently and starts the new version; **Later** asks again next time. Without a network, nothing
shows. You can also run a newer setup over the installed version yourself.

**Layout guide.** *Customize the layout*, in the tray menu and the Welcome window, shows the bar
and the dock on a small picture of the screen as you choose `general:panels_detached` and `dock`'s
`position`, `extend`, `always_visible` and `per_monitor`. **Apply** sets the options you changed
in your configuration, in place, and leaves the rest of the file as it is. After an update from
0.4.0 or earlier, it also shows once the What's new window is closed.

**Update or replace my config.** After an update, the What's new window (also in the tray menu)
shows what changed. When a version changes the default configuration, it offers two buttons.
**Replace my config** puts the new default in place. **Update my config** brings its changes
into yours and keeps what you changed, as `git merge` would: Wixen-Shell keeps the default
configuration yours started from, and compares the three. Where you and the new default changed the same line, yours stays and the default's
follows it, commented out under a `# Wixen-Shell <version>: ...` line; the banner says how many.
Either way, your former configuration is kept next to it as a copy. A configuration written by
an earlier version has no such base yet: only **Replace my config** is offered then, and the
next update can merge.

## Files

| File | |
|---|---|
| `%APPDATA%\Wixen-Shell\wixen-shell.conf` | Your configuration. |
| `%APPDATA%\Wixen-Shell\wixen-shell.conf.base` | The default configuration yours started from, for **Update my config**. |
| `%APPDATA%\Wixen-Shell\wixen-shell.log` | The log, recreated at each start (tray menu > Open the log); the previous one is kept as `wixen-shell.prev.log`. |
| `Program Files\Wixen-Shell\wixen-shell.default.conf` | The default configuration of the installed version. |
