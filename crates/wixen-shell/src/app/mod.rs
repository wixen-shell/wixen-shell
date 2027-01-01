//! The window-manager daemon: OS events and binds in, animated placements out.
//!
//! [`App`] holds the whole state; its methods are spread over the submodules by concern.

mod decorations;
mod event_loop;
mod layout;
mod managing;
mod monitors;
mod mouse;
mod queries;
mod script;
mod settings;
mod stacking;
mod ui;
mod window_events;
mod window_list;

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result};
use tracing::{debug, info, warn};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;
use wixen_core::actions::{self, Action, WsTarget};
use wixen_core::anim::{AnimSpec, AnimStyle};
use wixen_core::config::{Config, Corners, DockSide, DockVisible, RuleEffect, WinInfo, WindowRule, WsAnimStyle};
use wixen_core::geom::{Insets, Rect};
use wixen_core::keys::MouseAction;
use wixen_core::wm::{AddPlace, Effects, Placement, Slide, Wm};

use crate::compositor::{self, Animator, Move};
use crate::i18n::{self, tr};
use crate::sys::input::InputEvent;
use crate::sys::monitor::{self, Monitor};
use crate::sys::win::{self, BorderColor, Win};
use crate::ui::notify;
use crate::{
    conf, dev::testwin, sys::autostart, sys::capture, sys::events, sys::input, sys::ipc, sys::recovery, sys::session,
    sys::shellcloak, sys::taskbar, sys::veil, ui::bar, ui::dim, ui::dock, ui::launcher, ui::overview, ui::tray,
};

pub struct Opts {
    /// Spawn N synthetic windows and manage only those.
    pub test: usize,
    pub heavy: bool,
    pub keys: bool,
    pub script: Option<String>,
    /// Override every animation duration (ms), for tests.
    pub duration_ms: Option<f64>,
    /// Config file; default `%APPDATA%\Wixen-Shell\wixen-shell.conf` (built-in defaults in test mode).
    pub config: Option<PathBuf>,
    /// Started by the logon task (never relaunched through it).
    pub from_task: bool,
}

pub enum Cmd {
    Action(Action),
    Input(InputEvent),
    Quit,
    /// A wxm request (answered on its reply channel).
    Ipc(ipc::Request),
    /// Test only: pretend only these monitors (indexes at startup) exist; None = the real ones.
    SimMonitors(Option<Vec<usize>>),
    /// Test only: like EVENT_SYSTEM_MOVESIZESTART on test window N.
    SimDragStart(usize),
    /// Test only: like EVENT_SYSTEM_MOVESIZEEND on test window N.
    SimDragEnd(usize),
    /// Test only: restore minimized test window N, as its icon in the bar does.
    SimRestore(usize),
    /// Test only: open the layout guide.
    SimGuide,
    /// The veil thread hid this new window as it showed (`sys::veil`).
    Veiled(Win),
    /// A newer version, or an update that failed (`update`).
    Update(crate::update::Event),
    /// A share request, or the sharing state changed (`sys::share`).
    Share(crate::sys::share::Event),
}

/// What the action button of the notes window does (`ui::notes`).
enum NotesAction {
    ReplaceConfig,
    UpdateConfig,
    Install(crate::update::Update),
    /// Accept the screen-sharing request.
    AcceptShare,
    /// Open the layout guide.
    Guide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    /// Started by Windows (title bar, border): a move or a resize, not known yet (`native_mode`).
    Pending,
    /// Moving: the tiled window is lifted out of its layout and follows the cursor.
    Move,
    /// Border drag: dividers follow live.
    Resize,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    win: Win,
    /// Frame rect at drag start.
    start: Rect,
    last: Rect,
    mode: DragMode,
    /// Started by a `bindm` (Win + mouse button) rather than the window's own title/border.
    by_bind: bool,
    /// Cursor at drag start.
    grab: (i32, i32),
    /// Edges moved by a resize: -1 = left/top, +1 = right/bottom (0: neither, so far, for one of
    /// Windows').
    edges: (i32, i32),
}

use crate::sys::win::TEST_CLASS;

const MIN_W: i32 = 120;
const MIN_H: i32 = 80;

/// The whole state of the window manager.
struct App {
    // ── Layout ──
    /// Workspaces, windows and their layout (platform-independent).
    wm: Wm,
    mons: Vec<Monitor>,
    /// Animates placements with live window images.
    anim: Animator,
    overlays: HashSet<Win>,
    /// Parked (hidden workspace) windows and their pre-park window rect.
    parked: HashMap<Win, Rect>,
    /// Windows a parked window owns (mstsc's connection bar), parked with it: their owner and
    /// their pre-park window rect.
    parked_owned: HashMap<Win, (Win, Rect)>,
    /// Unmanaged windows owned by windows being dragged (mstsc's connection bar), parked
    /// meanwhile: their owner, their place from its top-left corner, their rect when lifted.
    lifted: Vec<(Win, Win, (i32, i32), Rect)>,
    /// Windows that went fullscreen by themselves (`check_app_fullscreen`).
    app_fullscreen: HashSet<Win>,
    /// Where windows were last shown, for their next move to start there instead of where they
    /// are (out of its fullscreen, a browser goes back to its former place, maybe on another
    /// monitor).
    shown_at: HashMap<Win, Rect>,
    /// Screen x beyond every monitor where hidden windows are parked.
    park_x: i32,
    /// Largest window rect each window accepts, when smaller than a monitor (mstsc: its session
    /// size): a larger one is refused whole, position included.
    max_sizes: HashMap<Win, (i32, i32)>,
    /// Minimum frame the last window of each application (executable, window class) said it has:
    /// the next one is placed with it at once, its own comes a moment later (`probe_sizes`).
    /// Not one learnt from a refusal: a slow window can pass for one.
    app_mins: HashMap<(String, String), (i32, i32)>,
    /// Window rect each floating window was last asked to take: found elsewhere with the same
    /// target, it placed or sized itself (or refused), and its floating frame follows it.
    float_asked: HashMap<Win, Rect>,
    /// Floating windows that moved or resized themselves, and when last (`check_float_moves`).
    float_moved: HashMap<Win, Instant>,
    float_timer: usize,
    /// A window asked to close with its still image held over it (see `check_closing`), and since when.
    close_hold: Option<(Win, Instant)>,
    /// A window about to show, its place covered (see `cover_opening`).
    open_hold: Option<OpenHold>,
    /// Test run without it (WIXEN_NO_COVER), to compare with flashwatch.
    no_cover: bool,
    /// Minimized windows `restore_animated` restores at their slot in the next placement.
    restoring: HashSet<Win>,
    /// Windows `minimize_animated` minimizes once the overlay covers them, in the next placement.
    minimizing: Vec<Win>,
    /// Windows asked to minimize under the current animation: checked at its end (`on_anim_end`).
    minimize_sent: Vec<Win>,
    /// Windows asked to close from the overview, the dock or the bar, and when (`close_asked`).
    close_sent: HashMap<Win, Instant>,
    /// The name and the icon of the windows listed in the windows panel, while it is open.
    window_names: HashMap<u64, (String, String)>,
    /// The windows panel keeps the keyboard, whatever gets the focus (`keeping_panel`).
    panel_keeps: bool,
    /// `togglepinned`: the pinned windows it minimized last, per monitor (brought back next time;
    /// one list under `usize::MAX` while minimized pinned windows follow the focused monitor).
    pinned_hidden: HashMap<usize, Vec<Win>>,
    /// Workspace slides waiting for the next `apply`.
    slides: Vec<Slide>,
    /// Workspace going around in a rotation, for the next `apply` (`Effects::wrap`).
    wrap: Option<(wixen_core::wm::WsId, i32)>,
    /// Windows newly opened or restored: they pop in on the next layout, with this animation.
    opening: HashMap<Win, AnimSpec>,
    /// The window being restored was picked on the shelf of an empty workspace: it pops in in its place, not
    /// from its icon in the bar.
    from_shelf: bool,
    /// Windows playing their close animation (no longer managed).
    closing: HashSet<Win>,
    /// Extra animated items for the next `apply` (close animation).
    extra_moves: Vec<Move>,
    /// Windows asked to close: still image, frame where it was shown, until when to wait.
    ghosts: HashMap<Win, (Win, Rect, Instant)>,

    // ── Configuration ──
    cfg: Config,
    config_path: Option<PathBuf>,
    loaded: Option<conf::Loaded>,
    last_config_check: Instant,
    /// Windows colours the current ones come from (see `check_theme`).
    theme: crate::sys::theme::Source,
    /// Test only: every animation duration (ms).
    duration_override: Option<f64>,
    /// The keyboard and mouse hooks are installed.
    keys: bool,
    /// Classic Windows mode (`toggleclassic`): Wixen-Shell manages nothing until switched back.
    classic: bool,

    // ── Windows coming and going ──
    candidates: managing::Candidates,
    /// Windows placed on another workspace without the focus (opened by an application): their
    /// first activation must not switch workspaces.
    silent_new: HashSet<Win>,
    /// Monitor whose last shown window just went away (see `remove_managed`).
    emptied: Option<(usize, Instant)>,
    /// Last foreground window (any window), to recognise Windows' fallback activations.
    last_fg: Option<Win>,
    min_sizes: event_loop::MinSizeChecks,

    // ── Mouse ──
    /// Window being moved/resized by the user.
    drag: Option<Drag>,
    /// Shown workspace being dragged onto another monitor (bindm moveworkspace).
    ws_drag: Option<mouse::WsDrag>,
    /// Where the tiled window being moved with the mouse would land.
    drop_preview: crate::ui::preview::DropPreview,
    live: mouse::LiveResize,
    hover: mouse::HoverFocus,

    // ── Decorations and surfaces ──
    borders: decorations::Borders,
    dimmer: dim::Dimmer,
    /// Last window focused on each monitor (`decoration:dim_behind_floating`).
    last_focus: HashMap<usize, u64>,
    stacking: stacking::Stacking,
    /// Top bars (one per monitor).
    bars: bar::Bars,
    bars_allowed: bool,
    last_bar_refresh: Instant,
    /// When the main loop last called `lap`, and whether an animation was running.
    last_lap: (Instant, bool),
    /// What `lap` timed since the last frame of the running animation (ms).
    laps: Vec<(&'static str, f32)>,
    /// Monitor the dock is shown on.
    dock_mon: Option<usize>,
    /// Monitor of the dock that follows the focus (`always_visible = active`), and the one it
    /// goes to next, since when.
    dock_on: Option<usize>,
    dock_next: Option<(usize, Instant)>,
    /// Since when the `dock N` modifiers are held alone.
    dock_hint: Option<Instant>,
    /// Workspace of the focused monitor leaving the dock's place free, and since when.
    dock_empty: Option<(wixen_core::wm::WsId, Instant)>,
    /// Monitor whose edge the mouse rests on, with another monitor past it, and since when.
    dock_edge: Option<(usize, Instant)>,
    /// Wakes the loop while the dock waits (numbers, a free workspace settling, the mouse at an
    /// edge).
    dock_timer: usize,
    /// Application just opened from the dock (its dock id, its exe name if known), when, and its
    /// windows then: a single-instance application activating its existing window instead is
    /// followed to its workspace (and the dock learns it: no "+" in its view).
    dock_launch: Option<(String, Option<String>, Instant, Vec<u64>)>,
    /// A window on a hidden workspace that activated itself, and when: if no new window of its
    /// application comes meanwhile (`check_self_activated`), as Brave activates its last window
    /// before opening the new one, it is followed (its application was opened from the dock: its
    /// dock id) or asks for attention (None: a link opened in a browser).
    self_activated: Option<(Win, Option<String>, Instant)>,
    self_activated_timer: usize,
    /// When a keyboard shortcut (`exec`, `dock N`; or wxm's `exec`) last launched something:
    /// the next new tiled window splits the tile under the mouse (see `manage`). Not for a
    /// click on the dock or the launcher: the mouse is on them.
    key_launch: Option<Instant>,
    /// The focused window just left a shown workspace: the next `handle` focuses the window
    /// under the cursor (follow_mouse).
    refocus_cursor: bool,
    /// What the dock's running marks were computed from (windows, focus, pins), and when.
    dock_running: Option<(ui::DockRunning, Instant)>,
    /// Minimized windows Wixen-Shell does not manage, and when they were listed (each listing
    /// opens their processes: at most once a second, not at every focus change).
    unmanaged_min: Vec<(u64, String)>,
    unmanaged_min_at: Option<Instant>,
    /// Windows asking for attention (flashing, or see `self_activated`), oldest first, until they
    /// get the focus.
    urgent: Vec<Win>,
    /// The action button of the notes window shown, if it has one.
    /// What the notes window's action buttons do, in order.
    notes_action: Vec<NotesAction>,
    /// The layout guide opens once the notes window is closed (after an update from a version
    /// without it).
    guide_next: bool,

    // ── Monitors and session ──
    monitor_watch: monitors::MonitorWatch,
    last_session_save: Instant,
    /// Test run: only the synthetic test windows are managed.
    only_test: bool,
    /// Leave the main loop.
    exit: bool,
}

/// How long a window refused when it showed up is looked at again: some become normal
/// application windows only a moment later (Visual Studio 2026's main window), with no event.
const CANDIDATE_WAIT: Duration = Duration::from_secs(10);

/// Longest the still image of a window asked to close is held over it, waiting for it to go.
const CLOSE_HOLD_MAX: Duration = Duration::from_millis(1000);

/// Longest the place of a window that took the focus is covered, waiting for it to show (Windows
/// Terminal starting on a slow computer: 450 ms).
const OPEN_HOLD_MAX: Duration = Duration::from_millis(1000);

/// The same for a window only created yet. Most show within 35 ms, but the first one of an application,
/// still starting, much later: Notepad 290 ms (150 the next times), Obsidian 1 s.
const CREATED_HOLD_MAX: Duration = Duration::from_secs(3);

/// See `App::cover_opening`.
#[derive(Clone, Copy)]
struct OpenHold {
    win: Win,
    since: Instant,
    until: Instant,
    /// Its window was only created: it neither showed nor took the focus.
    only_created: bool,
}

/// How long after a keyboard shortcut a new window counts as opened by it.
const EXEC_WAIT: Duration = Duration::from_secs(10);

/// Wakes the main loop (a message to its thread `tid`).
/// Pixels a window may differ from its slot without counting as resized by the application.
const SLACK: i32 = 2;

/// Kill a thread timer of the main loop, if it runs.
fn stop_timer(timer: &mut usize) {
    if *timer != 0 {
        // SAFETY: a thread timer we created; killing a dead one is harmless.
        unsafe {
            let _ = KillTimer(None, std::mem::take(timer));
        }
    }
}

fn waker(tid: u32) -> impl Fn() + Send + Sync + Clone + 'static {
    move || unsafe {
        let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
    }
}

pub fn run(opts: Opts) -> Result<()> {
    let test = opts.test > 0;
    // One Wixen-Shell per session (test runs excepted).
    let instance = if test {
        None
    } else {
        match single_instance() {
            Some(handle) => Some(handle),
            None => {
                tell_already_running();
                return Ok(());
            }
        }
    };
    if !test && !autostart::is_elevated() {
        relaunch_elevated(&opts, instance);
        return Ok(());
    }
    recovery::install();
    // Windows' taskbar, out of sight from now on.
    let starting = (!test).then(taskbar::hide_at_once);
    if !test {
        if opts.from_task {
            // The task replaces the former Run entry: make sure it cannot start a second Wixen-Shell.
            autostart::remove_run_key();
        } else {
            autostart::ensure();
        }
        autostart::wait_for_shell(Duration::from_secs(60));
    }
    let mons = monitor::enumerate();
    if mons.is_empty() {
        anyhow::bail!("no monitor found");
    }
    for m in &mons {
        let primary = if m.primary { " (primary)" } else { "" };
        info!(
            "monitor {} work={:?} {}Hz dpi={}{primary} [{}]",
            m.device, m.work, m.refresh_hz, m.dpi, m.key
        );
    }
    // (Not in test mode: windows off-screen may be parked by the real Wixen-Shell session.)
    if !test {
        recovery::rescue_offscreen(&mons);
    }
    // Test runs happen on the rightmost monitor only, away from the screen the user works on
    // (script `monitors all` gives them every monitor back).
    let all_mons = mons.clone();
    let mons = if test {
        let right = mons.iter().max_by_key(|m| m.rect.right()).unwrap_or(&mons[0]).clone();
        vec![right]
    } else {
        mons
    };
    let _test_windows = if test {
        Some(testwin::spawn(opts.test, opts.heavy, mons[0].work)?)
    } else {
        None
    };

    // Everything that wakes the main loop sends it a command.
    let (tx, rx) = mpsc::channel::<Cmd>();
    let wake = waker(unsafe { GetCurrentThreadId() });
    start_command_sources(&opts, &mons, &tx, &wake)?;

    let mut app = App::new(&opts, mons)?;
    if test {
        app.monitor_watch.simulated = true;
        app.monitor_watch.all = all_mons;
    }
    // Before the first config load, which creates the file on a first start.
    let launch = if test {
        crate::release::Launch::Same
    } else {
        crate::release::check(&conf::default_path())
    };
    // No tray icon for test runs. Before the config load: the bar's systray capture then starts
    // with a broadcast that makes this icon register again through it (else, at Windows startup,
    // it may go to Explorer's taskbar, in front at that moment, and miss the bar).
    let _tray = if !test || std::env::var_os("WIXEN_TEST_TRAY").is_some() {
        tray::Tray::create()
    } else {
        None
    };
    app.load_config(true);
    // SAFETY: a thread timer without callback; its messages only wake the loop.
    unsafe {
        // Wake the loop regularly to notice config edits.
        SetTimer(None, 0, 500, None);
    }
    let _hooks = events::install();
    // (WIXEN_NO_VEIL, test runs: without it, to compare with flashwatch.)
    if !(test && std::env::var_os("WIXEN_NO_VEIL").is_some()) {
        let (tx, wake) = (tx.clone(), wake.clone());
        veil::start(test, move |w| {
            let _ = tx.send(Cmd::Veiled(w));
            wake();
        });
    }
    app.startup();
    app.prewarm_overview();
    if !test {
        let (tx, wake) = (tx.clone(), wake.clone());
        crate::update::start(move |e| {
            let _ = tx.send(Cmd::Update(e));
            wake();
        });
    }
    if !test {
        let (tx, wake) = (tx.clone(), wake.clone());
        crate::sys::share::start(move |e| {
            let _ = tx.send(Cmd::Share(e));
            wake();
        });
    }
    match launch {
        crate::release::Launch::First => app.show_welcome(true),
        crate::release::Launch::Updated { from } => {
            app.show_whats_new(from.as_deref(), true);
            app.guide_next = crate::release::without_guide(from.as_deref());
        }
        crate::release::Launch::Same => {}
    }
    // (Explorer's events tell when it shows again.)
    drop(starting);
    app.run_loop(&rx);
    app.shutdown();
    Ok(())
}

/// Another Wixen-Shell runs: say so, unless the session is starting (a leftover startup entry).
fn tell_already_running() {
    warn!("Wixen-Shell is already running");
    if autostart::session_starting(180) {
        return;
    }
    tell(tr().already_running);
}

fn tell(text: &str) {
    let text = windows::core::HSTRING::from(text);
    // SAFETY: both strings outlive the (modal) call.
    unsafe {
        MessageBoxW(
            None,
            &text,
            windows::core::w!("Wixen-Shell"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

/// Started by hand, so with normal rights: start it as administrator instead, through its task, or
/// through Windows' UAC prompt when there is none (the first time on this account, a build that is
/// not installed). Only test runs do with normal rights.
fn relaunch_elevated(opts: &Opts, instance: Option<windows::Win32::Foundation::HANDLE>) {
    // Let the other instance own the session.
    if let Some(handle) = instance {
        // SAFETY: our own mutex handle, closed once.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
    }
    if !opts.from_task && autostart::run_task() {
        info!("started through the logon task (administrator)");
    } else if !crate::sys::user::is_admin() {
        // (Another account's password in the UAC prompt would run it as that account.)
        warn!("this account is not an administrator");
        tell(tr().needs_administrator);
    } else if let Err(e) = autostart::restart_as_admin() {
        warn!("not started: {e:#}");
    }
}

/// Keyboard and mouse hooks, the wxm pipe and the test script: each sends commands to the
/// main loop and wakes it.
fn start_command_sources(
    opts: &Opts,
    mons: &[Monitor],
    tx: &Sender<Cmd>,
    wake: &(impl Fn() + Send + Sync + Clone + 'static),
) -> Result<()> {
    if opts.keys {
        let (tx, wake) = (tx.clone(), wake.clone());
        input::start(move |event| {
            let _ = tx.send(Cmd::Input(event));
            wake();
        })?;
        info!("binds active (Win+M to exit)");
    }
    // A separate pipe for test runs, so they never talk to the real session.
    let pipe = if opts.test > 0 { ipc::PIPE_TEST } else { ipc::PIPE };
    let (ipc_tx, ipc_wake) = (tx.clone(), wake.clone());
    ipc::start(pipe, move |request| {
        let _ = ipc_tx.send(Cmd::Ipc(request));
        ipc_wake();
    });
    if let Some(script) = opts.script.clone() {
        // Screenshots of the script cover every monitor.
        let everything = mons.iter().skip(1).fold(mons[0].rect, |all, m| {
            Rect::from_ltrb(
                all.x.min(m.rect.x),
                all.y.min(m.rect.y),
                all.right().max(m.rect.right()),
                all.bottom().max(m.rect.bottom()),
            )
        });
        script::spawn_script(script, tx.clone(), wake.clone(), everything);
    }
    Ok(())
}

impl App {
    fn new(opts: &Opts, mons: Vec<Monitor>) -> Result<App> {
        let anim = Animator::new(&mons.iter().map(|m| m.work).collect::<Vec<_>>(), AnimSpec::default())?;
        let wm = Wm::new(&monitor::areas(&mons), Default::default());
        // Hidden windows are parked beyond every monitor.
        let park_x = mons.iter().map(|m| m.rect.right()).max().unwrap_or(0) + 200;
        let test = opts.test > 0;
        // Test mode never touches the user's config unless one is given explicitly.
        let config_path = opts.config.clone().or_else(|| (!test).then(conf::default_path));
        Ok(App {
            wm,
            overlays: anim.overlay_wins().into_iter().collect(),
            anim,
            parked: HashMap::new(),
            parked_owned: HashMap::new(),
            lifted: Vec::new(),
            app_fullscreen: HashSet::new(),
            shown_at: HashMap::new(),
            park_x,
            max_sizes: HashMap::new(),
            app_mins: HashMap::new(),
            float_asked: HashMap::new(),
            float_moved: HashMap::new(),
            float_timer: 0,
            close_hold: None,
            open_hold: None,
            no_cover: test && std::env::var_os("WIXEN_NO_COVER").is_some(),
            restoring: HashSet::new(),
            minimizing: Vec::new(),
            minimize_sent: Vec::new(),
            close_sent: HashMap::new(),
            window_names: HashMap::new(),
            panel_keeps: false,
            pinned_hidden: HashMap::new(),
            slides: Vec::new(),
            wrap: None,
            opening: HashMap::new(),
            from_shelf: false,
            closing: HashSet::new(),
            extra_moves: Vec::new(),
            ghosts: HashMap::new(),
            cfg: Config::default(),
            config_path,
            loaded: None,
            last_config_check: Instant::now(),
            theme: Default::default(),
            duration_override: opts.duration_ms,
            keys: opts.keys,
            classic: false,
            candidates: Default::default(),
            silent_new: HashSet::new(),
            emptied: None,
            last_fg: None,
            min_sizes: Default::default(),
            drag: None,
            ws_drag: None,
            drop_preview: Default::default(),
            live: Default::default(),
            hover: Default::default(),
            borders: Default::default(),
            dimmer: dim::Dimmer::default(),
            last_focus: HashMap::new(),
            stacking: Default::default(),
            bars: bar::Bars::default(),
            bars_allowed: !test || std::env::var_os("WIXEN_TEST_BAR").is_some(),
            last_bar_refresh: Instant::now(),
            last_lap: (Instant::now(), false),
            laps: Vec::new(),
            dock_mon: None,
            dock_on: None,
            dock_next: None,
            dock_hint: None,
            dock_empty: None,
            dock_edge: None,
            dock_timer: 0,
            dock_launch: None,
            self_activated: None,
            self_activated_timer: 0,
            key_launch: None,
            refocus_cursor: false,
            dock_running: None,
            unmanaged_min: Vec::new(),
            unmanaged_min_at: None,
            urgent: Vec::new(),
            notes_action: Vec::new(),
            guide_next: false,
            monitor_watch: monitors::MonitorWatch::new(mons.clone()),
            mons,
            last_session_save: Instant::now(),
            only_test: test,
            exit: false,
        })
    }
}
impl App {
    fn summary(&self) -> String {
        let mons: Vec<String> = self
            .wm
            .monitors
            .iter()
            .map(|m| match self.wm.ws_position(m.active_ws) {
                Some((_, p, n)) => format!("{p}/{n}"),
                None => "?".into(),
            })
            .collect();
        let mut wins: Vec<String> = self
            .wm
            .windows
            .iter()
            .map(|(id, s)| {
                let pos = self
                    .wm
                    .ws_position(s.ws)
                    .map(|(m, p, _)| format!("m{m}#{p}"))
                    .unwrap_or_default();
                format!(
                    "{}@{}{}",
                    Win::from_id(*id).title().replace("wixen test ", "t"),
                    pos,
                    if s.floating { "f" } else { "" }
                )
            })
            .collect();
        wins.sort();
        format!(
            "state: monitors=[{}] focused_mon={} focused={:?} wins=[{}] parked={}",
            mons.join(","),
            self.wm.focused_monitor,
            self.wm.focused.map(|f| Win::from_id(f).title()),
            wins.join(" "),
            self.parked.len()
        )
    }

    fn test_window(&self, i: usize) -> Option<Win> {
        let title = format!("wixen test {i}");
        self.wm
            .windows
            .keys()
            .map(|id| Win::from_id(*id))
            .find(|w| w.title() == title)
    }

    fn is_floating(&self, w: Win) -> bool {
        self.wm.windows.get(&w.id()).is_some_and(|s| s.floating)
    }

    /// Floating window `w` has no sizing border (a dialog): not resizable by hand in Windows
    /// either, it would refuse the size and spring back.
    fn is_fixed_size(&self, w: Win) -> bool {
        self.is_floating(w) && !w.style().contains(WS_THICKFRAME)
    }
}

/// Shell surfaces through which the user picks a window: taskbar (and its thumbnails), Alt+Tab,
/// Win+Tab, notification / Start / search panels. Activating a hidden window from them is a real choice.
fn is_shell_activator(class: &str) -> bool {
    matches!(
        class,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "TaskListThumbnailWnd"
            | "XamlExplorerHostIslandWindow"
            | "MultitaskingViewFrame"
            | "TaskSwitcherWnd"
            | "ForegroundStaging"
            | "Windows.UI.Core.CoreWindow"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
    )
    // Not Wixen-Shell's launcher: when it hides, Windows activates the last used window, possibly on
    // another workspace, which must not pull the user there (a window picked in the launcher is
    // focused by Wixen-Shell itself, its workspace shown first).
}

/// Named mutex owned for the whole session; None if another Wixen-Shell already owns it.
fn single_instance() -> Option<windows::Win32::Foundation::HANDLE> {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        let h = CreateMutexW(None, true, windows::core::w!("Local\\wixen-shell-instance")).ok()?;
        (GetLastError() != ERROR_ALREADY_EXISTS).then_some(h)
    }
}
