# Changelog

What changes from one version of Wixen-Shell to the next. Versions follow
[Semantic Versioning](https://semver.org): while the version starts with 0, a minor version
(0.x) may change the configuration or `wxm` in a way that needs your attention.

French translation: [docs/fr/CHANGELOG.md](docs/fr/CHANGELOG.md).

## [0.7.0] - 2027-01-02

**Théo, I wish you a very happy new year!** 🎉 For this version, I suggest **Replace my config** rather
than **Update my config**: the default configuration has changed a lot. Yours is kept next to the new one, in
`%APPDATA%\Wixen-Shell`, as `wixen-shell.conf.<date>-<time>.bak`: you can take your settings back from it.

---

### Added

- **Layouts**: each workspace has its own, `dwindle`, `focus`, or one of three new ones. `master`: a
  large window, the others stacked beside it at equal heights. `scrolling`: columns side by side, two on
  the screen at a time, and a new window does not make the others smaller; `Win+arrows` or
  `Win+Alt+wheel` scroll to those hidden, which never go to the next monitor. `floating`: no window is
  tiled, and each finds its place again when the workspace leaves this layout. `Win+T` goes to the next one, and a click on the bar's
  `layout` module lists them; its icon shows the one in use. `layout`, in the `general` section, is the
  one of a new workspace, `dwindle` by default. A workspace keeps its own through a restart.
- **Windows of the monitor**: a left click on the `title` module lists the windows of all the workspaces
  of the monitor, minimized ones included. A click goes to one; with the mouse on it, two buttons
  minimize or restore it and close it, and the list stays open to do so with several. A right click on
  one sends it to another workspace, makes it float or tiles it again, or pins it. Without a focused
  window on the monitor, the module shows how many are open. In a section with the `dashboard` or the
  `menus` module, a left click on `title` no longer opens the dashboard, nor does a right click turn the
  section to its menus.
- **Files in the launcher**: it finds the files and folders of your user folder by their names, three at
  most among the other results, all of them after a `/`; `/` alone shows the files written last. Words
  in any order, without minding capitals or accents, and a word of the folder works too. `files` in the
  `launcher` section gives other folders, or `none`. What is hidden, and what programs keep for
  themselves, is left out.
- **Battery and brightness in the bar**: the new `power` module, for laptops. A battery that fills
  up, in the warning colour when it is low, or when it empties although the computer is plugged in;
  its tooltip gives the charge and the time left. The wheel changes the brightness of the built-in
  screen, and a right click opens a panel: brightness, Windows' power mode, keep the screen on, battery
  health. It is in the default configuration; in yours, add `power` to `modules_right` for example.
- **Dashboard**: a left click on the section of the bar with the new `dashboard` module, which shows
  nothing itself, opens a panel with four tabs, out of that section. The calendar: time, date, number
  of the week, any month, how long you have been signed in. Performance: the processor, the memory,
  the graphics card and the disk on dials and over the last minute, each core, and other figures.
  Applications: the six that use the most of the processor or of the memory, Wixen-Shell aside; a click
  brings their window to the front. Network and disks: what is received and sent, the room left on each
  disk, what is read and written. A tab only reads while it is open. What it reads fades in, and goes to
  its next value little by little, unless `animate = false`. The module is in the default configuration;
  in yours, add `dashboard` to `modules_center` for example.
- **Wallpapers too small for the screen**: a new picture is left out if its width or its height is
  below `min_size` percent of the main monitor's, 75 by default, also in a configuration without it
  (`wallpaper` section; 0: whatever its size). Some GitHub repositories hold a thumbnail of each
  picture, shown blurred over the whole screen. Only the beginning of such a picture is downloaded,
  once. The history and the favorites stay as they are.
- **Wallpaper transitions**: the next wallpaper comes in with an effect, `animation = wallpaper` in the
  `animations` section: a circle that opens from its icon in the bar (`grow`, the default, also in a
  configuration without it), a front that crosses the screen (`wipe`), `zoom`, `fade`, or one of them
  each time (`random`). Windows' own fade stays where the desktop shows its icons.
- **Wallpapers downloaded ahead**: four by default (`preload` in the `wallpaper` section, 1 to 10), in
  place of one, and without holding the clicks meanwhile. "Coming up", in the menu of the bar's
  `wallpaper` module, lists them: each can be shown right away, or never. When none is ready, a ring
  turns around the module's icon until the next one is there; if none comes, the reason shows under it.
  `wallpaper ban` takes the id of a picture too, as `wallpaper show` does.
- **Wallpapers button on the desktop**: it fades in when the mouse comes near a corner of the main
  monitor, at the bottom right by default (`corner` in the `wallpaper` section; `none`: no button). A
  click brings out previous, next, favorite, never show again and the gallery around it. They are as
  opaque as the dock (`dock:opacity`), without its blur.
- **Wallpapers gallery**: a strip laid on the wallpaper, without a frame, with the pictures already
  shown, the one on the desktop and those to come, opened by the button of the desktop; it opens above
  the windows and folds a moment after the mouse has left. What is under it darkens towards the bottom,
  and blurs with it (`panels_blur`). More pictures are downloaded as you go
  towards those to come, up to 20 of them. A click shows a picture,
  which comes in from there; those to come before it are passed over and stay on its left. Two
  buttons over it add it to the favorites or exclude it. The favorites alone and the excluded pictures
  have their own list, and an excluded picture can come back: its file is now kept in the `excluded`
  folder, for the last `keep` ones. `wallpaper gallery` opens it from anywhere, with the keyboard.
  `wallpaper favorite` takes the id of a picture, and `wallpaper restore` brings an excluded one back.

### Changed

- **A new accent colour comes little by little**: once Windows has taken it from the new wallpaper, the
  bar, the dock, the border of the focused window, the gallery and the panels go to it in half a second, in
  place of all at once. The mouse pointers take it at the end; title bars and other programs are
  coloured by Windows, at once.
- **The focus mode is a layout**: a workspace stays in it once its windows are closed, and through a
  restart with a single window, where it ended by itself. `Win+F` still goes to it, then back to the
  layout before. A click on the `layout` module, which toggled it, lists the layouts, and a right click
  there no longer turns the section to its menus.
- **A lighter launcher**: its footer no longer shows every prefix. `?` alone lists them, each with its
  name, and `Enter` chooses one; followed by text, it still searches the web. While you type, only the
  keys that do something with the selected result are shown.
- **Always as administrator**: Wixen-Shell no longer runs with normal rights. It did without a word
  when **Start with Windows** was unticked, in the setup or in the tray menu, and then left out the
  windows of the programs running as administrator. This option now only tells whether it starts with
  Windows. Started by hand, it asks for these rights if it cannot have them otherwise, once per
  account. An update converts the installation and keeps your choice. A Windows account that is not an
  administrator can no longer use it. What Wixen-Shell launches keeps normal rights.
  `wixen-shell autostart admin` and `install.ps1 -NoAdmin` are gone.
- **Wallpapers history**: the last 50 pictures are kept by default, no longer 100. In a configuration
  without `keep` in its `wallpaper` section, the files of the older ones are deleted; the favorites stay.
- **Clicks on `volume`, `network` and `power`**: the right click opens their panel, as a menu does. It
  opened Windows' settings, which the panel leads to already. The left click, which opened the panel,
  only closes the one open. `user` keeps the left click for its panel; its right click, which opened
  Windows' settings too, only closes the panel open.
- **Bar menus**: a right click opens them on the section with the `menus` module only, no longer anywhere
  on the bar. A module with a panel of its own (`user`, `volume`...) does not turn the section it is in.
- **Panels of the bar** (sound, network, battery, media, user): they come out of the bar, which seems
  to stretch down at that place: a single background, blur included, is behind both, with one border
  around them. They were windows of their own, a little below, that faded in: `joined_panels = false`
  in the `bar` section brings that back. Either way, they stay in front of the windows' animations, as
  the bar does.
- **Menus of the bar** (`menubar`, and the one of the `wallpaper` module): they come out of the bar as
  its panels do, in its colours and font. Windows drew them: it still does with
  `joined_panels = false`. A submenu, or a subfolder, takes the place of the menu it is in, with a
  line to go back; subfolders are read once opened only, however deep. A menu too long for the screen
  scrolls with the wheel. The wallpaper menu has icons.
- **From one menu or panel of the bar to another**: the background glides to the place and the size of
  the next one, submenus included, while the text fades. `animate = false` changes them at once.
- **Launcher**: it comes out of the dock, at the bottom of the screen or on a side: a single
  background, blur included, is behind both, with one border around them. A dock out of sight comes
  with it, and leaves with it; a dock narrower than the launcher widens while it is open. With the dock
  at the bottom, the search field is against it and the results go up from there, the best one first:
  `↑` goes to the next one. Its height glides when the number of results changes. It is a window of its
  own in the middle of the screen, as before, where there is no dock, or everywhere with
  `joined_dock = false` in the `launcher` section.
- **View of an application's windows** (`appview`, `Mod+A`, or a click on its dock icon): behind it,
  the screen darkens and blurs as behind a floating window (`dim_floating_strength`, `dim_blur`,
  `dim_blur_size`), even with `dim_behind_floating = false`. It was darkened much more, by 65 %, and
  not blurred. The bar stays as it is, above the view like the dock: it was darkened too. Each window
  now stands on a card, as the minimized ones on an empty workspace do, for its title to be readable
  over any window.
- **Window minimized or restored**: it is drawn towards its icon in the bar while it shrinks, and comes
  from there when it is restored from the bar, the dock or with a key. The lower the N of `popin N%`,
  the further. In its place as before when the bar does not show its icon, or when it is picked among
  the pictures of an empty workspace. The new animation `windowsMinimize` gives both a duration, a curve
  and a size of their own: by default 250 ms and 30 %, also in a configuration without it.
- **Tiled window restored**: it goes back to the place and the size it had in the tiling, whatever the
  order in which several are minimized and restored, also after a restart of Wixen-Shell. It was put
  beside the focused window, as a new one. The windows opened, closed or moved meanwhile stay as they
  are; without enough room left there, it goes elsewhere, as before.
- **Windows opening and closing**: from and to 60 % of their size by default (`windowsIn`,
  `windowsOut`). It was 87 % in the default configuration, 80 % where no size is given.

### Fixed

- **Application that no longer answers**: Wixen-Shell no longer freezes with it when you close its
  window (`Win+Q`, `Alt+F4`), or when that window floats. It then closes without an animation, once the
  application answers again.
- **Pinned window**: it stays on the screen when its monitor is unplugged, and
  `movetoworkspacesilent` no longer sends it to a hidden workspace.
- **Monitor unplugged, or smaller**: windows that cannot be made narrow no longer overlap on it. Those
  without room float until there is some, as when one opens. A workspace not shown meanwhile comes back
  as it was with its monitor.
- **Dock, "Close all windows"**: it closes the windows of that icon only, where it also closed those of
  another program with the same file name, such as `javaw.exe`. It closes those of a web app too.
- **Monitor plugged back**: it shows the workspace you used last there, no longer its first one, and its
  workspaces keep their order.
- **`Win+1` to `Win+9`**: when all the windows of the application are minimized, the one used last comes
  back, no longer any of them.
- **View of an application's windows (`Win+A`)**: two quick notches of the wheel that led back to the
  same application left it empty.
- **Calculator of the launcher**: no more false digits at the end of a result, `1234567,1*2` gave
  `2469134,2000000002`. It gives 15 digits at most, and 0 for `0,1+0,2-0,3`.
- **Volume and launcher with a touchpad**: a light gesture no longer changes the volume, nor moves the
  selection, as much as many notches of a wheel.
- **Very long text pasted into the launcher**: it no longer freezes Wixen-Shell for seconds. The
  launcher takes 8191 characters, as many as a Windows command.
- **Pins of the dock, wallpapers, history of the launcher**: if their file cannot be read (damaged, held
  by another program), it is kept next to the new one, as `<name>.<date>-<time>.bak`, no longer
  overwritten.
- **Icons of the applications**: the launcher, the dock and the `Win+A` view no longer stop to read them,
  which froze them for an instant the first time (0.14 s for ten icons of the dock). Each icon shows
  once it is read.
- **Mini player**: an application that Windows knows by a mere code, such as Firefox, has its name and
  its volume there, and a click on its name finds its window. Others have their full name: Microsoft
  Edge, no longer MSEdge.
- **Graphics driver restarted** (update, crash): the launcher and the panels no longer stay invisible.
- **Windows' taskbar when signing in**: it no longer shows for a few seconds before Wixen-Shell hides it.
- **Updates**: Wixen-Shell stops at once. It could wait more than 10 s for other programs, and the setup
  then killed it. The setup also leaves more time to the version it replaces.
- **Updates on a public network**: Windows no longer asks each time whether its firewall should let
  Wixen-Shell through. The setup erased the answer; it now blocks public networks, where screen sharing
  does not work anyway.
- **Installation on a new Windows**: Wixen-Shell and `wxm` no longer need the Visual C++
  Redistributable (`vc_redist.x64.exe`). On a computer where no other program had installed it, they
  did not start: `VCRUNTIME140.dll` was missing.
- **Border and glow of the focused window** (`active_border` above 1, `active_border_glow`): the
  graphics card draws them. Wixen-Shell painted them again each time the window changed size, at
  every frame of an animation, which made the animations stutter on slow computers.
- **Windows opened or closed in quick succession**: the wallpaper no longer shows alone for a frame
  when an animation starts before the previous one is over.
- **Going to an empty workspace**: the dock comes once the workspace is in place. Getting ready for
  the first time on the way, it froze the animation (0.1 to 0.5 s on a slow computer).
- **Windows changing size**: no more empty or black part in them while their application draws them
  again, unless it is slow to, nor jumps while a resize key is held down. The animation first shows
  their picture from before, at its true size: its buttons, its scrollbar and its corners follow the
  edges of the window, and the room it opens is filled with the background found there, whatever the
  application: plain under text, softened from a photo. That picture then fades into the window as it
  is, which grows or shrinks on the way. `animations:resized_hold` sets how long it is shown first
  (75 ms by default; more suits slow applications better). `animations:resized = true_size` keeps what
  the windows show at its true size all the way.
- **Window closed or minimized**: the windows that take its place grow at their own pace
  (`windowsMove`), no longer in the time of its closing (`windowsOut`), too short to see them do so. A
  window that is really gone once closed plays its closing animation: most of the time, it vanished at
  once.
- **Start of the animations**: a window starts to move once its first image is on the screen. When
  Windows was slow to show it (windows minimized, `focus`), the animation stopped, then jumped.
  When the focus, the bar and the dock change at that same moment, the windows' images go first.
- **Windows opening**: a window is no longer seen for an instant where Windows first puts it, before
  its opening animation: its place is covered as soon as it is created, or takes the focus (Windows
  Terminal, File Explorer), until that animation starts. It was seen above all for the first window of
  an application: Windows takes longer to let it be hidden (up to 0.16 s) than for the next ones.
- **Launcher open while windows move**: it stays in front of their animations. Opened before the
  window of an application came, it went behind the opening animation, and was back in front only at
  its end.
- **Window closed during an animation**: the icon of its application no longer flashes in the middle of
  its place. Windows draws it, on a grey background, for a window just hidden. Seen when an
  application closed its window while others still moved, not with `killactive`.
- **Floating windows that overlap**: each stays where it is in the pile, right under those used since.
  The one that lost the focus went back under windows it was in front of. One that opens does so in front
  of the others, no longer behind them until its animation was over, and when one closes or is minimized,
  those under it no longer pass in front of it, nor of one another.
- **`togglefloating`** on a small tile: the window takes its minimum size at least. Smaller, its
  application refused it, and the window grew at once at the end of the animation. The keys that
  resize a floating window stop at that size too.
- **`dim_behind_floating`**: all the floating windows shown on the monitor count, not only the last
  one that had the focus: one of at least `dim_floating_min_size` is enough. With the focus on a small
  one, the veil went even with a large one next to it. It also goes, or comes back, while a floating
  window is being resized, with the mouse or the keys, as soon as it passes that size, no longer once
  that is over.
- **Bar**: drawing it made the windows' animations skip images (seen with Intel graphics), as
  Wixen-Shell waited for threads of the graphics driver. It does without them. The bar also changes
  at once while windows move, without its fades: each of their images took time from the windows'.
  What it measures every second waits for them as well.
- **Icons in the bar** (title, minimized windows): a program's icon loads in the background, and
  shows once it is there. Windows takes 20 to 60 ms to read it the first time, seconds for a large
  program: the opening animation of its window stood still meanwhile.
- **Dock, launcher, panels**: they no longer draw themselves again at each step of their slide or
  fade, and the dock's icons keep still while windows move: each drawing took time from the windows'
  images. Called by holding `Win`, the dock comes once they are in place.
- **Accent colour taken from the wallpaper** (`auto_accent_color`): it is there as soon as Wixen-Shell
  starts again, after an update for example. Windows' own colour, blue by default, showed until the
  next wallpaper, as Windows looks for a colour only then. It still does the first time, or when the
  wallpaper changed while Wixen-Shell was not running.
- **Border of the focused window**: it keeps the colour of `active_border` after the lock screen or
  the launcher. An application that colours its own border does so each time it gets the focus, and
  Wixen-Shell set its colour back only when the focus came from another window. It also has that
  colour as soon as Wixen-Shell starts, no longer the inactive one until the focus changes.
- **Launcher**: an icon asked for while Windows was busy with others could be missing for half a
  minute. It is asked for again right away.
- **Snapshots**: showing one saved with an empty workspace on a monitor no longer stops Wixen-Shell once
  the other monitor is unplugged.
- **Window held with the mouse**: made floating with `togglefloating`, then taken to another workspace, it
  no longer vanishes where it is dropped. Wixen-Shell could also stop once it was closed. And a window
  that opens while another one is held no longer vanishes when that one is put back where it was.
- **Configuration file gone for a moment** (an editor that saves, a synchronization): it is no longer
  replaced by the default one. Wixen-Shell keeps the configuration in use, says so, and loads the file
  once it is back. A file named by `source` and created afterwards is loaded as well.
- **Programs started by Wixen-Shell** (`exec`, launcher, dock): they get the `PATH` and the other
  environment variables as they are now, no longer as they were when Wixen-Shell started: a program
  installed since was not found in a terminal. They also start in your user folder, no longer in the
  one of Wixen-Shell.
- **Two accounts signed in at the same time**: `wxm` always talks to the Wixen-Shell of its own session.
- **Screen sharing**: when another program uses its port, Wixen-Shell tries again every few seconds,
  where sharing stayed off until the next start.
- **Session**: the file that keeps the place of the windows is written only when something changed,
  no longer every ten seconds.

### Security

- **Updates**: the download no longer follows `curl`'s settings in your user folder (`.curlrc`), where a
  program without administrator rights could have it come from elsewhere, and so get these rights.
- **Files and addresses opened** from the launcher, a menu of the bar, the dock or a panel: exactly as they
  are written. Windows took what is between two `%` for a variable, and a file or an address named on
  purpose could run a command.
- **Screen sharing**: it stops if the monitor shared is unplugged, moved or changes resolution. Another
  monitor could take its place, and was shown instead.
- **Wallpapers**: a picture above 100 MB is no longer downloaded whole into memory.
- **Icons of the notification area**: a click no longer sends a message of Windows' own, such as a menu
  command. A program without administrator rights could name the window of one that has them.
- **Setup**: the GitHub actions that build it are now set to an exact version, which nobody can replace
  by another one.

## [0.6.2] - 2026-12-24

### Added

- **`share`** (`wixen` section, default true): `false` turns screen sharing off, at once: this
  computer no longer announces itself on the network, its port is closed, and nobody can ask to
  share a screen with it.

### Fixed

- **Snap** is back when Wixen-Shell stops. It stayed off until the next sign-in.
- **Wixen-Shell killed outright**: its next start also puts back Snap, Windows' focus tracking, the
  minimize animation, the window shadows and the contents of dragged windows, as it did for the
  taskbar's settings. They stayed changed until the next sign-in.
- **Configuration that cannot be read** (not in UTF-8, or locked by another program): the one in use
  is kept, and a banner tells it. The default one took its place, key binds and rules included.
- **`wxm`**: a program connected to Wixen-Shell without asking anything no longer blocks the
  commands of the others.
- **Screen sharing request** left without an answer for a minute: its window closes. It stayed, its
  Accept button doing nothing any more.
- **Start with Windows** in the tray menu: a banner tells when it could not be changed.
- **Configuration that is a link** (to a dotfiles folder): the layout guide and the updates of the
  configuration write the file it leads to, instead of putting a separate one in its place.
- **Update and Start with Windows**: an update keeps the choice made in the tray menu. It went back
  to the one ticked when the setup was last run by hand: a start turned off came back.
- **Wallpaper**: when no new picture can be had (no network, `source = favorites` without a
  favorite), Wixen-Shell tries again a minute later instead of without a pause, which kept the
  processor, the disk and the network busy.
- **`dim_behind_floating`**: the tiled windows no longer leave trails under the blurred veil while
  the workspaces slide, to an empty one or to one that is dimmed too.

### Security

- **Wixen-Shell as administrator**: the downloaded update, and the file that creates the logon task,
  are written in its installation folder instead of the temporary folder, where a program without
  administrator rights could replace them just before they were used, and so get these rights.
- What Wixen-Shell writes in your user folder (its settings, its log, the mouse pointers, the
  wallpapers) no longer follows links: such a program could make one that led these writes, made as
  administrator, to a protected file.

## [0.6.1] - 2026-12-24

### Added

- **`dim_floating_min_size`** (`decoration` section, 0 to 100, default 25): `dim_behind_floating`
  no longer dims anything behind a floating window that takes less than that percentage of its
  monitor, such as a Teams call made small, left there while you work in another window. 0 for the
  former behaviour.
- **`dim_floating_strength`** (`decoration` section, 0 to 1, default 0.25): how much
  `dim_behind_floating` darkens. `dim_strength` is now only for `dim_inactive`: if you changed it,
  give this one the same value to keep the look behind floating windows.

### Changed

- **`dim_behind_floating`**: a single veil over the whole monitor, wallpaper included, under the
  bar, the dock and the floating windows, instead of one on each tiled window. It stays still while
  the workspaces slide under it.
- `dim_blur` and `dim_blur_size` only apply to `dim_behind_floating`: the windows darkened by
  `dim_inactive` are no longer blurred.

### Fixed

- **Floating window held with the mouse while its monitor shows another workspace**: it comes along
  and keeps the focus, as a tiled one does. It was put away with its former workspace while the
  mouse kept bringing it back: it flickered, and could end up far from the cursor, even on another
  monitor. `dim_behind_floating` now dims the workspace it arrives on too.

## [0.6.0] - 2026-12-24

### Added

- **`active_border_glow`** (`general` section, 0 to 60, default 0: none): a glow of that width
  around the focused window, in its border's colour, fading outwards, whatever `active_border` is
  (even 0).
- **Focus mode on a floating or pinned window** (`Win+F`, or its maximize button): it takes the
  whole workspace, as a tiled window alone there, and stays floating; no other window is minimized.
  Moved, it gets its former size back; resized, it keeps the new one; `Win+F` again puts it back as
  it was. It stays enlarged when minimized and restored, on another workspace and after a restart
  of Wixen-Shell. A window that cannot be resized (a dialog) is left as it is.
- **Background of the panels**: `panels_blur` (default true), `panels_blur_size` (0 to 100, default
  16) and `panels_opacity` (0 to 1, default 0.85), in the `general` section, set how what is behind
  the bar, the dock, the launcher, the workspaces view, and their menus, labels and thumbnails
  shows through them. The `bar`, `dock`, `launcher` and `overview` (new) sections take `blur`,
  `blur_size` and `opacity` of their own (8 and 0.6 for the dock in the default configuration). The
  blur is now Wixen-Shell's, no longer Windows' acrylic, whose strength is fixed: it can be set,
  and follows live what moves behind, animations included.
- **`panels_light_factor`** (`general` section, 0 to 1, default 0.8): in Windows' light mode, the
  opacities of the panels, their own ones included, are multiplied by it, for what is behind to show
  through as well as in dark mode. An opacity of 1 stays opaque.
- **`dim_blur`** (`decoration` section, default true) and `dim_blur_size` (0 to 100, default 3):
  the windows darkened by `dim_inactive` or `dim_behind_floating` are blurred too.

### Changed

- The bar shows what is behind it, as the other panels do: `bar:opacity = 1` for an opaque one, as
  before.
- In Windows' light mode, the secondary text (the date, for instance) is darker, easier to read.
- `launcher:blur = false` and `dock:blur = false` no longer make them opaque: what is behind shows
  sharp. Add `opacity = 1` for the former look. The dock's labels and thumbnails, and the workspaces
  view, no longer follow these two sections, but `general` and `overview`.
- With a floating window focused, `focus` no longer ends the focus mode of the tiled windows: it
  acts on the floating one. The bar's `layout` module still toggles the mode of the tiled windows.
- **Windows taskbar** (`Win+B`, `toggletaskbar`): it stays shown until the next `Win+B`, no longer
  going away as soon as the mouse moves over a window. Meanwhile, the windows leave it its place and
  the dock does not show, on any monitor. The windows glide as it slides in or out, as when the
  layout changes, and the animations go under it instead of hiding it for a moment.

### Fixed

- **Dock flickering when attached to the edges** (`panels_detached = false`): its background no
  longer turns plain grey and back, in places, as the mouse, the windows or the workspaces move.
  Windows took it for an opaque window, with its square corners, and drew nothing under it: it no
  longer uses Windows' acrylic.
- **Floating window leaving fullscreen**: it always gets its size back. It could be taken for a
  window refusing its place, and keep the size of the screen.
- **Focus after minimizing a floating or pinned window**: the floating window right below it takes
  the focus. It went to a tiled window, sometimes on another monitor: the one Windows activates
  during the animation, or the last one focused before.
- **Floating or pinned window alone on its monitor** (`follow_mouse`): it gets the focus back when
  the mouse returns to its monitor, if it had it last there. It only did with a tiled window under
  the mouse.
- **White square during animations**: a small white square no longer shows at the top left of the
  main monitor while the workspace changes. It was the hidden window of an application (made with
  Tauri, for instance): Windows never shows it, as nothing is drawn in it, but the animation did.
- **White square behind a window being moved**: it no longer shows where the window was grabbed. It
  was the pointer's motion blur (`wixen:pointer_blur`), drawn in the animation although it had gone
  meanwhile; so could be a tooltip or a menu closing during an animation.
- **`Win+B` pressed twice to show the Windows taskbar**: once is enough. Wixen-Shell still took it
  for shown after it had gone.

## [0.5.0] - 2026-12-22

### Added

- **Layout guide**: a window to lay out the bar and the dock, with a small picture of the screen
  that follows each choice: detached or attached to the edges, the dock's position and length,
  whether it is always visible, and the applications not pinned on each monitor's dock. Nothing
  changes before *Apply*, which sets those options in your configuration and leaves the rest of
  the file, comments included, as it is. It is offered by the Welcome window, shown once What's new
  is closed after an update from 0.4.0 or earlier, and in the tray icon's menu (*Customize the
  layout*). It works with the keyboard too (arrows, Enter, Escape).
- **Full workspaces**: tiled windows no longer overlap when their minimum sizes leave no room for
  one more. A window that does not fit where it should go (under the mouse, beside the active
  one) is tiled where there is room. With none left, `wixen:overflow` decides: `float` (the
  default), it floats in the middle of the screen until there is room, then it is tiled by itself
  (when a tile closes, is minimized, moved or floated), unless `togglefloating` or `pin` keeps it
  floating; `workspace`, it opens on a new workspace right after the full one. A window restored
  follows the same rule; one moved there or tiled by hand always floats until there is room. A
  banner tells each case, on the monitor it happens on. Documented in the default configuration
  and docs/configuration.md (en, fr).
- **Links opened on another workspace**: when an application activates a window on a workspace
  not shown (a link opened in a browser), that window now asks for attention, as a flashing one:
  marked in the bar, its thumbnail in a corner (`wixen:urgent_popup`), a click on it or
  `focusurgent` (`Win+U`) goes there. The workspace shown stays the same. Not when Windows
  activates it by itself (after a close, a minimize) nor when its application then opens a new
  window. Documented in the default configuration and docs/configuration.md (en, fr).
- **Dock buttons**: `dock:button = Label, icon, dispatcher[, args]` adds a button at the end of
  the dock, past a separator, that runs a dispatcher of the keybinds on the dock's monitor; its
  icon is a Segoe Fluent Icons code or a file (a glyph in the accent colour), its label shows on
  hover, and the buttons stay in place while the applications not pinned scroll. The default
  configuration has two: the workspaces view and the launcher. Documented in docs/configuration.md
  (en, fr).
- **Dock on a side**: `dock:position = left` or `right` puts the dock in a column on that side
  of the screen (`bottom`, the default: as before), the names and the windows of its icons
  beside it. Detached, it is the gaps away from the edge, in line with the bar's sides, and
  extended it goes from the top to the bottom of the windows; the bar and the workspaces view
  keep the whole width of the screen, and the launcher stays in its middle. It fades in and out
  as a whole instead of sliding, and where another monitor is past that edge, the mouse calls it
  by resting there a moment (150 ms). Documented in the default configuration and
  docs/configuration.md (en, fr).
- **Dock always visible**: `dock:always_visible = primary` keeps the dock shown on the main
  monitor, `all` on each monitor (`off`, the default: it comes and goes as before). Its place
  is then kept free of windows, as the bar's: the windows stop the gaps above it. It goes out
  of sight under a fullscreen window (Wixen-Shell's or an application's). With `active`, a
  single dock follows the focus from one monitor to another, and its place with it: the windows
  of both glide to make room or take it back. It waits a moment (150 ms), so as not to stop on a
  monitor the mouse only goes through, and stays where it is while the mouse is over it.
- **Dock by monitor**: with `dock:per_monitor`, a dock shows only the applications not pinned
  that have a window on its monitor (ignored with `always_visible = primary`, a single dock).
- **Pinned windows on the dock**: the windows pinned to every workspace (`pin`) no longer count
  on the dock (marks, applications not pinned, windows shown above an icon), and its menu's
  "Close its windows" spares them, unless `dock:pinned_windows = true`.
- **`dock:blur`** (on by default): the translucent (acrylic) background of the dock, its names and
  its thumbnails. They followed `launcher:blur`, which is now for the launcher and the workspaces
  view only: with `launcher:blur = false`, set `dock:blur = false` too for a solid dock.
  Documented in the default configuration and docs/configuration.md (en, fr).
- **Dock scrolling**: the applications not pinned are no longer limited to 10; past the
  screen's width they scroll with the wheel, fading out where they are cut, and the one that
  gets the focus or asks for attention comes into sight. Documented in the default
  configuration and docs/configuration.md (en, fr).
- **Wallpapers from GitHub**: `wallpaper:source = github` takes the new pictures from wallpaper
  banks on GitHub, picked at random among the JPEG and PNG files of the repositories listed in
  `wallpaper:github` (`owner/repo` or `owner/repo/folder`, separated by commas; `dharmx/walls` in
  the default configuration). Favorites, banned pictures, the history and the lock screen work as
  with Windows Spotlight; the tooltip shows the file, its folder and repository, and "learn more"
  opens it on GitHub.

- **`dim_behind_floating`** (`decoration` section): while a floating (or pinned) window has the
  focus, the tiled windows of its monitor are darkened (by `dim_strength`), until a tiled window
  gets the focus again; they stay so when the focus goes to another monitor from it. A dialog
  ("Save as", properties...) counts as the window it belongs to: over a tiled window, it darkens
  nothing. On by default; `dim_strength` goes from 0.2 to 0.5 in the default configuration.
- **Dimming fades**: the veils of `dim_inactive` and `dim_behind_floating` fade in and out
  (as quickly as the focused window's border) instead of showing and going at once; when windows
  animate (a floating window restored), once they have landed. The veils of windows leaving the
  screen (workspace switch) go at once, without flashing on the new workspace.

### Changed

- **Smooth layout changes**: when the configuration or the layout guide moves the bar, the dock
  or the gaps, the bar and the windows glide together to their new place, in a single move, and
  the dock fades from its old look to the new one. The bar was created again, the dock vanished,
  and the windows jumped up to three times in two seconds.
- **Popups fade**: the bar's panels (sound, network, player, user) and the names shown on hover
  (dock, bar) fade in and out, and the launcher fades out when it closes. The keyboard goes back
  to the window that had it right away, and from one icon to the next the name still changes at
  once.
- **Tiled windows move and resize by their title bar and borders again**, as with the mouse
  binds: moved, a window leaves the layout, the others fill its place, and it lands where it is
  dropped (the preview shows where); resized, the windows next to it follow, and the border
  goes no further than their minimum sizes; on release they all stay as shown, with no bounce.
  Unlike with `Win+left drag`, a window keeps its size while it is moved. Esc puts everything
  back.
- **Active border**: with `general:active_border` above 1, the focused window's Windows
  border is now in the accent colour too (shaded by `active_border_accent`), inside Wixen-Shell's
  thicker border, instead of grey.
- **Crashes in the log**: a panic is now written to `wixen-shell.log` (where it happened),
  not only to the console that a session started at logon does not have.
- **Gaps and panels**: `general:gaps` (10 by default) replaces `gaps_in` and `gaps_out`: it is
  the gap to the screen edges, and between two windows (half of it on each side of a window).
  `general:panels_detached` (on by default) makes the bar and the dock float off the screen
  edges with rounded corners: the bar half the gaps from the top and the gaps from the sides,
  the dock half the gaps from the bottom. Off, they are attached to the edges, square. This
  replaces `bar:margin`. `dock:extend` (off by default) spreads the dock across the screen (but
  the gaps on its sides when detached), the applications (pinned, then the others) at its left
  and the buttons at its right; attached, the dock always spreads across. `gaps_in`,
  `gaps_out` and `bar:margin` are now unknown options: replace them in your configuration.
  Documented in the default configuration and docs/configuration.md (en, fr).
- **Previous log kept**: at each start, the log of the previous session is kept as
  `%APPDATA%\Wixen-Shell\wixen-shell.prev.log`, so a hang or a crash can still be looked into
  after Wixen-Shell is started again.

### Fixed

- **Acrylic backgrounds**: the dock was never translucent, and the launcher only once its size
  changed (a search typed): Windows paints the acrylic of a window that does not have the focus
  when it shows a solid grey. Both now are from the start. The names, the thumbnails and the bar's
  panels are shown the same way. The workspaces view stayed grey too: it is now translucent, its
  corners slightly rounded (square, Windows may draw nothing behind it).
- **Fades of the dock's thumbnails and of the launcher**: the whole window fades, its acrylic
  backdrop included. The backdrop came and went at once, and only what is drawn on it faded.
- **Windows moved over the bar and the dock**: a window or a workspace moved with the mouse now
  passes over them from the start until it is dropped. A tiled window passed under them for a
  second, then over them; a floating one, a workspace always under them.
- **Browser tabs dragged out**: a tab could no longer be dragged out of a tiled
  Brave, Chrome or Edge window (nor a one-tab window dropped on another one): the new window
  was tiled at once, and its move cancelled as a title-bar drag. It now follows the mouse, and
  lands where it is dropped, as any window moved by its title bar (in `focus` mode: tiled as a
  new window once dropped).
- **New windows on the previous workspace**: a new window of an application started a few
  seconds before (a terminal, whose windows share one process) opened on the workspace of its
  other windows instead of the one shown. Only another application's window follows it now.
- **Dimmed windows' corners**: the veil of `dim_inactive` now has the rounded corners of the
  window under it, instead of square ones going past them.

## [0.4.0] - 2026-12-18

### Added

- **Screen sharing** with another Wixen-Shell user on the local network. In the launcher, `&`
  lists the users heard of (name, computer, IP address; an IP address can be typed too) and `:`
  has *Share my screen*. The person picked is asked to accept, then sees your monitor, mouse
  pointer included, in a window Wixen-Shell tiles; closing it stops the share. The new bar module
  `share` (in the default configuration) shows who you share with, and a click on it stops;
  so do *Stop sharing* in the launcher (`&` or `:`) and in the tray icon's menu.
  `wixen:share_fps` (default 15, 1 to 30) sets how many pictures a second it sends at most.
  Only on private and domain networks (port 52770, allowed through the Windows firewall by the
  installer for those networks); not encrypted.
- **`active_border`** (`general` section, default 3): how the focused window shows. Every window
  keeps Windows' 1 px border, in the inactive colour while Wixen-Shell runs (its own colours back
  on exit); 0 shows nothing else, 1 that border in the accent colour on the focused window, and
  above 1 a thicker border that Wixen-Shell draws around it in the accent colour, with its
  rounded corners, following its window through the window animations and hidden in the
  overview and for a maximized or fullscreen window (with no `decoration:rounding`, windows get
  Windows 11's rounded corners). Both fade in quickly on the next window when the focus changes.
  `active_border_accent = dark | normal | light` (default `normal`, `light` in the default
  configuration) takes the accent colour one shade darker or lighter (Windows' own shades of it).
- **`pointer_blur`** (`wixen` section, on by default): a motion blur for the mouse pointer,
  fading copies of your own pointer drawn along its path while it moves fast, and when Wixen-Shell
  moves it to a window (`warp_cursor`), the copies close enough on that long jump too to merge
  into a smear; paused while a
  fullscreen application is in front; `pointer_blur_sensitivity = low | medium | high`
  (default `medium`) sets how slow a movement still shows it. After the Windhawk mod Pointer
  Afterimage Motion Blur (Unlicense).
- **`minimized_previews`** (`wixen` section): where the pictures of an empty workspace's
  minimized windows show, `top` (the default), `center` or `bottom` (above the dock). They were
  in the middle.
- **Folder menus**: `folder = path` in a bar menu adds the files of a folder, which open as from
  the Explorer (a PowerShell script runs, in a PowerShell window left open), and its subfolders
  as submenus, read when the menu opens; under it, `extensions = yes` shows the files'
  extensions, `sort = name | date | type` orders them and `exclude = *.ps1, Archives` leaves
  names out. The menu's title is any.
- **Submenus**: a `submenu { title = ... }` block in a bar menu is a submenu, holding items,
  folders and other submenus; `icon =` right under its title gives it an icon (without one: the
  menu glyph, ☰).

### Changed

- **Window borders**: `general:border` and `animation = border` are gone (left in a
  configuration, they are ignored): Windows' border always shows, its colour set by
  `active_border`. `accent_title_bars` now only colours the title bars.
- **Bar menus**: a right click on the bar, where it does nothing else, turns the `menus` section
  to the menus and back, instead of the wheel; the wheel changes workspace anywhere on the bar
  again. Modules with a right click of their own keep it.
- **Dock**: a click on a pinned application opens a new window of it again (a single-instance
  one shows its window), even when it has windows. The view of its windows stays on `Mod+A`, and
  on a click for the applications not pinned.

### Fixed

- **Minimizing a window that activates itself on the way** (Teams): the window under it keeps
  the focus for Wixen-Shell too (its border, the bar's title), as it already did for Windows.
- **Closing a minimized window** from the overview, the dock or the bar: when its application
  hides it instead (Teams, Arke: closed to the tray), its empty frame no longer stays in the
  overview or above the dock icon.
- **Dock view**: closing the last window of an application that is not pinned (Arke...) no
  longer leaves its empty card in the view.
- **Closing from the dock or the overview**: the window's card goes at once, instead of
  showing the window while its application closes it (Teams flashed white, or its icon). The
  dock's view stays open when the application then activates another of its windows (Arke).

## [0.3.0] - 2026-12-15

### Added

- **Check for updates** in the tray menu: looks for a new version right away, even with
  `update_check = false`, and says so when Wixen-Shell is up to date or the check could not be
  made.
- **Minimized windows on an empty workspace**: a shown workspace with no window on screen,
  kept only by minimized windows, shows small pictures of them (pinned windows left out) in the
  middle of its desktop, as a reminder. A click restores the window; its close button (on the
  hovered picture) or a middle click closes it. The pictures sit right above the wallpaper,
  below every window.
- **`maximize` window rule**: the maximize button of the windows it matches is their
  application's, instead of the `focus` mode. The default configuration gives it to Remote
  Desktop, whose maximize button is its full screen (as Ctrl+Alt+Pause): Wixen-Shell's focus
  mode and Remote Desktop's full screen both answered it, and the window shrank or went full
  screen depending on which came first.
- **Bar modules per monitor**: `primary { }` and `secondary { }` blocks in `bar` give the main
  monitor's bar and the other monitors' their own `modules_left`, `modules_center` and
  `modules_right`; a list they do not give is the one of `bar`. The bars of the other monitors
  no longer leave out `tray`, `network`, `volume`, `notifications`, `media`, `user` and
  `wallpaper`: without these blocks, every bar has the same modules. When both the main
  monitor's bar and the others' have `media`, it shows on the focused monitor's bar only, and
  goes from bar to bar with the focus.

### Changed

- **Default bar**: the window title on the left, the clock, date, media and menus in the centre;
  the other monitors' bars leave out the system modules (`secondary` block), and the media
  follows the focused monitor.
- **New logo and icon**: the welcome, What's new and About windows and the README show the
  new logo (`assets/wixen-header.svg`); the application icon is drawn from
  `assets/wixen-ico.svg`, made for small sizes.
- **The bar slides**: it comes down from the top of the screen when Wixen-Shell starts or
  leaves classic mode, and slides up out of the way of a fullscreen window then back down after
  it, as the dock does from the bottom. It no longer vanishes and reappears at once.
- **Remote Desktop tiled by default**: the default configuration no longer floats and centres
  it, now that its full screen and maximum size are handled; it keeps its `maximize` rule.
- **Update my config**: after an update that changes the default configuration, the What's new
  window offers, next to **Replace my config**, a button that merges those changes into yours,
  keeping what you changed; a line under the notes says what each does. Wixen-Shell now keeps
  the default configuration yours started from (`wixen-shell.conf.base`) and compares the three;
  where you and the new default changed the same line, yours stays and the default's follows it
  as a comment (`# Wixen-Shell <version>: ...`). Your former configuration is still kept as a `.bak` copy. A
  configuration from an earlier version has no base yet: only **Replace my config** is offered
  once, the next update merges. With no change to the default configuration, neither button.

### Removed

- **The `notitle` window rule**: Wixen-Shell no longer takes a window's title bar and resize
  frame away. Remote Desktop keeps its title bar again. A `notitle` rule left in your
  configuration is reported as an error and ignored.

### Fixed

- **Minimized windows on an empty workspace stay with a pinned window**: restoring a pinned
  window no longer makes the pictures of the minimized ones go, with a white flash; a pinned
  window goes with every workspace and does not fill it.
- **The `title` module follows its section's alignment**: while one window's title fades into
  the next one's, both are aligned left in `modules_left`, right in `modules_right` and centred
  in `modules_center`; they were always centred, and a shorter title jumped to its edge once
  the other had faded out.
- **A minimized window restored at another size** (the only one left on its workspace, say)
  comes back at its size as minimized and is then resized to its place: Arke drew its content
  at its old size in the corner of the restored window.
- **Minimized floating windows keep their place across restarts**: a minimized floating
  window (a pinned one) was not moved with its monitor's work area, as when the bar reserves
  its space at startup: restored, it came back a bar's height higher at each restart.
- **New window from the dock on the current workspace**: an application that brings its last
  window to the front before opening the new one (Brave), launched with "+" in its view or
  "New window", no longer takes you to that window's workspace, where the new one opened too,
  and is no longer taken for a single-instance application. An application that only brings
  its window back is still followed to it, a moment later.
- **Minimized window shown from its alert or dock preview**: clicking the thumbnail of a
  minimized window (alert popup, preview above a dock icon) restores it as its bar icon does,
  with its animation, where its icon is. A pinned window minimized on another monitor came back
  on the focused one, but the cursor went to the other monitor, where it was last shown.
- **Title-bar buttons as drawn**: a click on a window's minimize, maximize or close button is
  taken from the buttons Windows draws, for windows with the standard title bar. Remote Desktop
  answers with narrower buttons than drawn: a click on the left half of its maximize button
  minimized it.
- **Owned windows follow a dragged workspace or fullscreen window**: windows that a dragged
  workspace's windows, or a dragged fullscreen window, own and Wixen-Shell does not manage
  (Remote Desktop's connection bar in full screen) are put away during the drag, then back by
  their owner at its new place. A window fullscreen by itself stays fullscreen where it is
  dropped (Remote Desktop: its connection bar went down by the height of the bar at each move).
- **Dragging a window that refuses its size**: its image follows the cursor at the size asked,
  instead of staying where the window is (a browser in fullscreen, which keeps its monitor
  until dropped, showed no movement and jumped at the end). A fullscreen window's image stays
  up until it is dropped, instead of going away after the shrink animation, on every monitor
  (taken to another monitor, it was cut at the edge of its own). The bar shows meanwhile, even
  over the fullscreen window.
- **Leaving its own fullscreen on another monitor**: a window that went fullscreen by itself and
  was moved to another monitor goes to its place from the monitor it covered, instead of from
  its former place on the first one.
- **Windows fullscreen by themselves leave with their workspace**: they are put away off-screen
  without being asked (a browser in fullscreen refused it and stayed on every workspace of its
  monitor). A parked window that comes back on a monitor by itself is parked again (a browser in
  fullscreen, losing the focus off every monitor, went fullscreen on the main one). A
  fullscreen window leaving with its workspace loses the focus first, while still on its monitor.
- **Windows going fullscreen by themselves** (Remote Desktop, a browser's F11, a borderless
  game): a window that drops its title bar and border to go fullscreen is now fullscreen on its
  workspace for Wixen-Shell too, covering its monitor over the bar and gone with its workspace;
  back with its title bar, it takes its place again. One opened fullscreen (Remote Desktop's
  full-screen mode) is now managed: it was left alone, shown on every workspace of its monitor
  and under the bar and the dock. The windows such a window owns that Wixen-Shell does not manage
  (Remote Desktop's connection bar) now leave with its workspace and come back with it, also when
  shown or put back on screen meanwhile.
- **Tiled windows with a maximum size** (Remote Desktop: its session size): while tiled windows
  are resized with the mouse, such a window now stays within its maximum. It used to fill its
  whole tile until the button was released, then shrink back. Moved with the mouse (shrunk while
  dragged), or given a larger tile, it now goes back to its slot: shown smaller than its session,
  Remote Desktop counts its scrollbars in its maximum, refused that size and stayed where it was
  dropped. In a tile narrower than its session, it is now as much higher as its horizontal
  scrollbar, so that no vertical one shows. One that keeps another size than asked is now
  centered on its slot at that size, instead of staying where it was dropped.
- **`cyclefloating` on a Win + click**: it now turns the pile as from the keyboard, whichever
  card is clicked. A click on a floating window that did not have the focus put it on top only to
  send it under, and it came back on top once the animation was over.
- **Floating windows that place or size themselves**: a floating window that moves or resizes
  itself after opening (Windows Security's credential dialog, fitting its content), or keeps its
  size whatever Wixen-Shell asks, is now left where it is. It used to play an animation towards
  its former frame, undone at its end, each time any window moved, a workspace changed or the
  focus went to another monitor. Wixen-Shell now follows it as soon as it changes: with the
  `center` rule it is centered again at its new size (Remote Desktop showing its options), and
  it keeps that size when its workspace is shown again, instead of coming back at its former one.
- **`resizewindow` on a fixed-size window**: Win + right drag no longer resizes a floating window
  that has no sizing border (a dialog), which Windows does not let you resize either. Its image
  changed size during the drag, and the window came back to its own size at the end.

## [0.2.2] - 2026-12-13

### Changed

- **Installer**: the publisher shown in Windows Settings > Apps > Installed apps is now
  Wixen-Shell.
- **Releases**: each release now gives the setup's SHA-256, and a GitHub attestation lets you
  check that the setup was built from this repository:
  `gh attestation verify Wixen-Shell-Setup-<version>.exe -R wixen-shell/wixen-shell`.

## [0.2.1] - 2026-12-11

### Changed

- **Default configuration**: Teams' windows are no longer centred (`windowrule = center,
  class:^(ms-teams)$` is gone); they stay pinned.

## [0.2.0] - 2026-12-11

### Added

- **Wallpapers**: the new `wallpaper` section shows Windows Spotlight's pictures on your terms,
  the same on every monitor: the next one when you ask and on a timer (`interval = daily`, `weekly`:
  when the date or the week changes; or a duration such as `2h`, `45m`), back in the
  history, favorites (`source = favorites` shows only them), pictures never to show again, and
  the same picture on the lock screen (`lock_screen`). The pictures cross-fade, and the next
  one is downloaded ahead.
  The new `wallpaper` bar module shows it (tooltip: what it shows; click next, middle click
  favorite, right click a menu), the new `wallpaper` dispatcher (`next`, `prev`, `favorite`,
  `ban`, `info`, `pause`, `folder`) does the same from a bind, a menu or `wxm`, and the
  launcher's new `*` prefix lists the favorites as thumbnails (Enter shows one). On in the default configuration (with the module
  before the clock); a configuration without the section keeps it off (`enabled = true` to turn
  it on). Turned on, it replaces Windows' own Spotlight. Pictures are kept in
  `%APPDATA%\Wixen-Shell\wallpapers`.
- **Breeze pointers**: the mouse pointers are KDE's Breeze pointers while Wixen-Shell runs, the
  busy pointers animated; Windows' own pointers come back on exit (`breeze_cursor = false` in the
  `wixen` section keeps Windows' ones).
  `breeze_accent_cursor` (on by default) outlines them in Windows' accent colour, and
  `breeze_theme_cursor` picks the light or dark ones (`auto`: light when Windows is in light
  mode). They follow the accent colour and the mode when they change. The pointers are KDE's,
  under the LGPL 3.0 or later (`assets/cursors/COPYING-ICONS`).
- **Accent colour**: while Wixen-Shell runs, Windows' accent colour is taken from the wallpaper
  and shown on title bars and window borders (`auto_accent_color` and `accent_title_bars` in the
  `wixen` section, both on by default). Windows' own settings come back on exit, a colour chosen
  by hand included. Turned on while a colour was chosen by hand, the automatic colour shows from
  the next wallpaper change.
- **Bar menus**: scrolling down on the bar turns the section holding the new `menus` module (the
  centre by default) to a row of menus, the other sections staying as they are: by default
  System, Network, Security and Tools, Windows' administration consoles and settings. Scrolling
  up turns it back, and so does leaving the bar for a few seconds. A click on a title opens its
  menu; with a menu open, hovering another title opens that one, as in a menu bar. Each entry
  runs a dispatcher, as a key bind does, and shows its key and the icon of the program it runs,
  or the one an `icon =` line under it gives (a Segoe Fluent Icons glyph by its code, or a file's
  icon). Installed in French, the default menus are in French. The menus are in the new `menubar`
  section; the wheel on the workspace pills still changes workspace. Copy the `menubar` section
  of the default configuration into yours and add `menus` to one of your `modules_*` lines to
  get them.
- **Updates**: once a day, Wixen-Shell looks for a new version on GitHub and offers it with
  its changes; **Install** downloads it and installs it, then Wixen-Shell starts again.
  `update_check = false` in the `wixen` section turns it off.
- **Bar**: a `user` module shows your account picture in a disc. Its panel shows your name,
  your account and whether it is an administrator, and can lock, sleep, sign out, restart or
  shut down; a middle click locks, a right click opens the account settings. It is at the right
  end of the default configuration; add `user` to a `modules_*` line of yours to get it.
- **Documentation**: the README is rewritten (installation, configuration, updates) and has a
  French version, in `docs/fr` with the French changelog.

### Changed

- **Language**: the setup keeps the language chosen in it; the configuration Wixen-Shell writes
  at its first start, or with **Replace my configuration**, has its menus in that language and
  `language` set to it (`en` or `fr`) instead of `auto`.
- **Tiled windows move and resize only with the mouse binds** (`Win+left drag`,
  `Win+right drag`): dragging their title bar or their border no longer does anything. Floating
  windows still move and resize as in Windows.
- **The pointer while dragging with the mouse binds**: the move pointer while a window or a
  workspace is moved, the resize pointer of the corner held while a window is resized.
- **The Windows taskbar is always hidden** while Wixen-Shell runs: `hide_taskbar`,
  `taskbar_per_workspace` and `taskbar_where_window_open` are gone (left in a configuration, they
  are ignored: the lines can be deleted). `Win+B` still shows it for a moment.
- **What's new and About**: their text looks like rendered Markdown: code in a monospaced font
  on a grey background, links in the accent colour, each version's heading underlined.
- **About** (formerly Welcome in the tray menu): rewritten after the README, with the version
  at the bottom. At the first start it is still titled Welcome.
- **Default configuration**: float / pin on `Win+C` / `Win+Shift+C` (instead of `Win+S` /
  `Win+Shift+S`); turning the pile of floating windows is now `Win+left click` /
  `Win+Shift+left click` (instead of `Win+C` / `Win+Shift+C`), and `Win+left click` no longer
  pins. Existing configurations keep their binds.

### Fixed

- **Tray icon**: when Wixen-Shell starts with Windows, its icon is in the bar, no longer in
  Explorer's taskbar.
- **Windows of a hidden workspace**: when the wallpaper or the accent colour changed while they
  were hidden, some (Electron apps such as Claude) came back a few pixels too small on every
  side.

## [0.1.0] - 2026-12-09

The first version with a number. Your configuration probably needs changes: see **Changed**,
or let the **Replace my configuration** button of the What's new window put the new default one in place.

### Added

- **Installer**: Wixen-Shell-Setup installs Wixen-Shell for every user of the computer, can
  start it with Windows as administrator, updates an installed version in place and comes with
  an uninstaller. Your configuration is kept.
- **Welcome**: a window at the first start shows what Wixen-Shell does, the essential
  shortcuts as your configuration sets them, and where the configuration is. The tray menu
  shows it again.
- **What's new**: a window shown at the first start of a new version and from the tray
  menu. After an update, its "Replace my configuration" button puts the new default
  configuration in place; yours is kept next to it as a `.bak` copy.
- **Version** on the first line of the tray menu and in the tray icon's tooltip.
- **Snapshots**: `Win+Shift+F1` to `F4` remember the workspace shown on every monitor and the
  focused monitor, `Win+F1` to `F4` show them all again (a workspace closed since is skipped:
  its monitor keeps what it shows). Snapshots survive a restart.
- **Snapshots module** in the bar: one square per snapshot, in the accent colour while its
  workspaces are shown; a click recalls it, a right click forgets it.
- **Layout module** in the bar: an icon says whether the shown workspace is tiled or in focus
  mode; a click toggles the focus mode. Its tooltip gives the number of windows the focus mode
  keeps minimized.
- **Default window rules**: Snipping Tool, Task Manager and Teams are pinned (Teams centred);
  Remote Desktop floats, centred and without a title bar.

### Changed

- **Configuration, workspaces and monitors**: no longer reached by number. `workspace`,
  `movetoworkspace`, `focusmonitor` and the window rules `workspace` and `monitor` take `+1` /
  `-1`, `e+1` / `e-1`, `previous` or `empty` (`m+1` becomes `+1`).
- **Configuration, options moved to the `wixen` section**: `follow_mouse = true | false`,
  `warp_cursor` (replaces `cursor:no_warps`, the other way round), `focus_on_activate`,
  `drag_threshold` and `scroll_event_delay`. The `input`, `cursor` and `misc` sections are gone.
- **Configuration, spelling**: `windowrule` only (no more `windowrulev2`); mouse buttons
  `mouse:left` / `mouse:right` (no more `mouse:272` / `mouse:273`); keys `pageup` /
  `pagedown`; animation durations in milliseconds (`4.79` becomes `479`); the launcher's
  key-bind prefix is written `##` (a lone `#` starts a comment).
- **Configuration, errors**: an option, keyword, bind flag, animation or animation style
  Wixen-Shell does not handle is reported as an error instead of being ignored.
- **Default configuration**: float / pin on `Win+S` / `Win+Shift+S` (instead of `Win+V` /
  `Win+Shift+V`); `Win+Shift+1` to `0` (move the window to workspace N) are gone,
  `Win+Shift+PgUp` / `Win+Shift+PgDn` move it to the previous / next workspace. The bar shows
  workspaces, layout, snapshots and media on the left, the window title in the centre, and
  minimized windows, system usage, tray icons, network, volume, notifications and the clock on
  the right.
- **`wxm`**: `wxm windows` replaces `wxm clients`; JSON fields are in snake_case (`hwnd`,
  `index`, `work_area`...).
- **Centred windows** (window rule `center`) stay centred: dropped anywhere (another monitor
  included), sent to another workspace or resized, they go back to the centre of their monitor.
  Resized with the mouse, both edges move.
- **Restart and classic Windows mode** bring back the whole state, minimized windows included:
  tiled or floating, pinned, the floating position, the layout of each workspace, its
  fullscreen window and focus mode.

### Fixed

- **Start, search and notification centre**: a click in them no longer reaches the window
  underneath ("Clear all" closed the window under its button).
- **Minimized windows at start**: restored later, they no longer come back shifted (their
  invisible borders counted twice) nor on another monitor than their workspace's.
