//! The window-manager daemon: OS events and binds in, animated placements out.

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
use wixen_core::config::{Config, Corners, RuleEffect, Severity, WinInfo, WindowRule, WsAnimStyle};
use wixen_core::geom::Rect;
use wixen_core::keys::MouseAction;
use wixen_core::wm::{AddPlace, Effects, FullscreenMode, Placement, Wm};

use crate::compositor::{self, Animator, Move};
use crate::input::InputEvent;
use crate::monitor::{self, Monitor};
use crate::notify;
use crate::win::{self, BorderColor, Win};
use crate::{
    autostart, bar, capture, conf, dim, events, input, ipc, launcher, overview, recovery, session, taskbar, testwin,
    tray,
};

pub struct Opts {
    /// Spawn N synthetic windows and manage only those.
    pub test: usize,
    pub heavy: bool,
    pub keys: bool,
    pub script: Option<String>,
    /// Override every animation duration (deciseconds), for tests.
    pub speed: Option<f64>,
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
    /// Test only: like EVENT_SYSTEM_MOVESIZEEND on test window N with the cursor at (x, y).
    SimDragEnd(usize, i32, i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    /// Started, nothing moved yet.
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
    /// Cursor at drag start (bindm).
    grab: (i32, i32),
    /// Edges moved by a bindm resize: -1 = left/top, +1 = right/bottom.
    edges: (i32, i32),
}

const TEST_CLASS: &str = "WixenTestWin";

/// What window rules look at in a window.
struct RuleSubject {
    /// Executable name without ".exe".
    class: String,
    title: String,
    /// Win32 window class.
    wclass: String,
}

impl RuleSubject {
    fn of(w: Win) -> Self {
        let exe = w.exe();
        let class = exe
            .strip_suffix(".exe")
            .or_else(|| exe.strip_suffix(".EXE"))
            .unwrap_or(&exe)
            .to_string();
        RuleSubject {
            class,
            title: w.title(),
            wclass: w.class(),
        }
    }

    fn info(&self, floating: bool) -> WinInfo<'_> {
        WinInfo {
            class: &self.class,
            title: &self.title,
            wclass: &self.wclass,
            floating,
        }
    }
}
const MIN_W: i32 = 120;
const MIN_H: i32 = 80;

struct App {
    wm: Wm,
    mons: Vec<Monitor>,
    anim: Animator,
    cfg: Config,
    config_path: Option<PathBuf>,
    loaded: Option<conf::Loaded>,
    last_config_check: Instant,
    /// Windows colours the current ones come from (see `check_theme`).
    theme: crate::theme::Source,
    last_session_save: Instant,
    speed_override: Option<f64>,
    keys: bool,
    /// Windows placed on another workspace by a `workspace N silent` rule: their first
    /// activation must not switch workspaces.
    silent_new: HashSet<Win>,
    /// Window currently painted with the active border colour.
    border_focus: Option<Win>,
    only_test: bool,
    overlays: HashSet<Win>,
    /// Parked (hidden workspace) windows and their pre-park window rect.
    parked: HashMap<Win, Rect>,
    park_x: i32,
    exit: bool,
    /// Window being moved/resized by the user.
    drag: Option<Drag>,
    /// Workspace slides waiting for the next `apply`.
    slides: Vec<(usize, i32)>,
    /// Hovered window waiting for `follow_mouse_delay` before getting the focus.
    hover_pending: Option<(Win, Instant)>,
    /// Monitor whose last shown window just went away (see `remove_managed`).
    emptied: Option<(usize, Instant)>,
    hover_timer: usize,
    /// Last foreground window (any window), to recognise Windows' fallback activations.
    last_fg: Option<Win>,
    /// Newly opened windows: they pop in on the next layout.
    opening: HashSet<Win>,
    /// Windows playing their close animation (no longer managed).
    closing: HashSet<Win>,
    /// Extra animated items for the next `apply` (close animation).
    extra_moves: Vec<Move>,
    /// Current DWM border colour of each window, and running colour fades.
    border_colors: HashMap<Win, u32>,
    border_fades: Vec<(Win, u32, u32, Instant)>,
    dimmer: dim::Dimmer,
    /// Taskbar buttons to give back once their window is back on its monitor.
    pending_tabs: Vec<(Win, Instant)>,
    /// Tiled windows that stayed larger than their slot after an animation: (window, frame
    /// seen, when to confirm). Still that size then, it is their minimum (see `check_min_sizes`).
    min_checks: Vec<(Win, Rect, Instant)>,
    min_timer: usize,
    /// Cloaked windows already moved to the monitor they will open on (see `preplace_cloaked`).
    preplaced: HashSet<Win>,
    /// Where the tiled window being moved with the mouse would land.
    drop_preview: crate::preview::DropPreview,
    /// Live resize: frame each window was last sent, and its real frame at the previous commit
    /// (a window staying larger than asked twice in a row refuses that size).
    live_sent: HashMap<Win, Rect>,
    live_seen: HashMap<Win, Rect>,
    /// Top bars (one per monitor).
    bars: bar::Bars,
    bars_allowed: bool,
    last_bar_refresh: Instant,
    /// Live resize: last time the real windows were updated (throttled).
    last_live_commit: Instant,
    /// Delayed passes putting floating windows back on top after an activation.
    raise_at: Vec<Instant>,
    raise_timer: usize,
    /// Floating windows we made always-on-top, and their current order.
    topmost: HashSet<Win>,
    float_order: Vec<u64>,
    tabs_timer: usize,
    /// Monitor configuration polling (hotplug, resolution, DPI, taskbar), debounced.
    last_mon_check: Instant,
    pending_mons: Option<(Vec<Monitor>, Instant)>,
    /// Test only: monitors are simulated, do not poll the real ones.
    sim_monitors: bool,
    all_mons: Vec<Monitor>,
    /// Classic Windows mode (`toggleclassic`): Wixen-Shell manages nothing until switched back.
    classic: bool,
    /// Windows that showed or took the foreground without being manageable yet, and until when
    /// to look at them again (see `check_candidates`).
    candidates: HashMap<Win, Instant>,
    candidates_timer: usize,
    /// `raise_floating` was asked during an animation: done when it is over.
    raise_pending: bool,
}

/// How long a window refused when it showed up is looked at again: some become normal
/// application windows only a moment later (Visual Studio 2026's main window), with no event.
const CANDIDATE_WAIT: Duration = Duration::from_secs(10);

fn waker(tid: u32) -> impl Fn() + Send + Sync + Clone {
    move || unsafe {
        let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
    }
}

pub fn run(o: Opts) -> Result<()> {
    // One Wixen-Shell per session (test runs excepted).
    let _instance = if o.test == 0 {
        match single_instance() {
            Some(h) => Some(h),
            None => {
                warn!("Wixen-Shell is already running");
                if autostart::session_starting(180) {
                    // A leftover startup entry while the session starts: nothing to tell.
                    return Ok(());
                }
                unsafe {
                    MessageBoxW(
                        None,
                        windows::core::w!("Wixen-Shell est déjà lancé (icône dans la zone de notification)."),
                        windows::core::w!("Wixen-Shell"),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
                return Ok(());
            }
        }
    } else {
        None
    };
    if o.test == 0 && !o.from_task && autostart::should_relaunch_elevated() {
        // The logon task runs Wixen-Shell as administrator: same rights when started by hand.
        if let Some(h) = _instance {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(h);
            }
        }
        if autostart::run_task() {
            info!("started through the '{}' task (administrator)", autostart::TASK);
            return Ok(());
        }
        warn!(
            "could not start the '{}' task: running with normal rights",
            autostart::TASK
        );
        return run(Opts { from_task: true, ..o });
    }
    info!(
        "Wixen-Shell {} rights",
        if autostart::is_elevated() {
            "running with administrator"
        } else {
            "running with normal"
        }
    );
    if o.test == 0 {
        if o.from_task {
            // The task replaces the former Run entry: make sure it cannot start a second Wixen-Shell.
            autostart::remove_run_key();
        }
        autostart::wait_for_shell(Duration::from_secs(60));
    }
    recovery::install();
    let mons = monitor::enumerate();
    if mons.is_empty() {
        anyhow::bail!("no monitor found");
    }
    for m in &mons {
        info!(
            "monitor {} work={:?} {}Hz dpi={}{} [{}]",
            m.device,
            m.work,
            m.refresh_hz,
            m.dpi,
            if m.primary { " (primary)" } else { "" },
            m.key
        );
    }
    // (Not in test mode: windows off-screen may be parked by the real Wixen-Shell session.)
    if o.test == 0 {
        recovery::rescue_offscreen(&mons);
    }
    let primary = mons.iter().find(|m| m.primary).unwrap_or(&mons[0]).clone();
    let _test = if o.test > 0 {
        Some(testwin::spawn(o.test, o.heavy, primary.work)?)
    } else {
        None
    };

    let (tx, rx) = mpsc::channel::<Cmd>();
    let wake = waker(unsafe { GetCurrentThreadId() });
    if o.keys {
        let (tx, wake) = (tx.clone(), wake.clone());
        input::start(move |e| {
            let _ = tx.send(Cmd::Input(e));
            wake();
        })?;
        info!("binds active (Win+M to exit)");
    }
    {
        // wxm socket (a separate pipe for test runs, so they never talk to the real session).
        let (tx, wake) = (tx.clone(), wake.clone());
        let pipe = if o.test > 0 { ipc::PIPE_TEST } else { ipc::PIPE };
        ipc::start(pipe, move |r| {
            let _ = tx.send(Cmd::Ipc(r));
            wake();
        });
    }
    if let Some(s) = o.script.clone() {
        let all = mons.iter().skip(1).fold(mons[0].rect, |a, m| {
            Rect::from_ltrb(
                a.x.min(m.rect.x),
                a.y.min(m.rect.y),
                a.right().max(m.rect.right()),
                a.bottom().max(m.rect.bottom()),
            )
        });
        spawn_script(s, tx.clone(), wake.clone(), all);
    }

    let anim = Animator::new(&mons.iter().map(|m| m.work).collect::<Vec<_>>(), AnimSpec::default())?;
    let wm = Wm::new_keyed(
        &mons.iter().map(|m| (m.key.clone(), m.work, m.rect)).collect::<Vec<_>>(),
        Default::default(),
    );
    let park_x = mons.iter().map(|m| m.rect.right()).max().unwrap_or(0) + 200;
    // Test mode never touches the user's config unless one is given explicitly.
    let config_path = o.config.clone().or_else(|| (o.test == 0).then(conf::default_path));
    let mut app = App {
        wm,
        overlays: anim.overlay_wins().into_iter().collect(),
        anim,
        cfg: Config::default(),
        config_path,
        loaded: None,
        last_config_check: Instant::now(),
        theme: Default::default(),
        last_session_save: Instant::now(),
        speed_override: o.speed,
        keys: o.keys,
        silent_new: HashSet::new(),
        border_focus: None,
        mons,
        only_test: o.test > 0,
        parked: HashMap::new(),
        park_x,
        exit: false,
        drag: None,
        slides: Vec::new(),
        hover_pending: None,
        emptied: None,
        hover_timer: 0,
        last_fg: None,
        opening: HashSet::new(),
        closing: HashSet::new(),
        extra_moves: Vec::new(),
        border_colors: HashMap::new(),
        border_fades: Vec::new(),
        dimmer: dim::Dimmer::default(),
        pending_tabs: Vec::new(),
        min_checks: Vec::new(),
        min_timer: 0,
        preplaced: HashSet::new(),
        drop_preview: Default::default(),
        live_sent: HashMap::new(),
        live_seen: HashMap::new(),
        bars: bar::Bars::default(),
        bars_allowed: o.test == 0 || std::env::var_os("WIXEN_TEST_BAR").is_some(),
        last_bar_refresh: Instant::now(),
        last_live_commit: Instant::now(),
        raise_at: Vec::new(),
        raise_timer: 0,
        topmost: HashSet::new(),
        float_order: Vec::new(),
        tabs_timer: 0,
        last_mon_check: Instant::now(),
        pending_mons: None,
        sim_monitors: false,
        all_mons: Vec::new(),
        classic: false,
        candidates: HashMap::new(),
        candidates_timer: 0,
        raise_pending: false,
    };
    app.all_mons = app.mons.clone();
    app.load_config(true);
    unsafe {
        // Wake the loop regularly to notice config edits.
        SetTimer(None, 0, 500, None);
    }
    let _hooks = events::install();
    // No tray icon for test runs.
    let _tray = if o.test == 0 || std::env::var_os("WIXEN_TEST_TRAY").is_some() {
        tray::Tray::create()
    } else {
        None
    };
    app.startup();
    app.prewarm_overview();
    app.run_loop(&rx);
    app.shutdown();
    Ok(())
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

    /// A window still cloaked that will be managed once shown (Windows Terminal...): Windows put
    /// it on some monitor (often the main one) and Wixen-Shell will open it on the current one. Move
    /// it there now, while nobody sees it, so it does not appear on the wrong monitor for a frame
    /// before the open animation covers it.
    fn preplace_cloaked(&mut self, w: Win) {
        if !w.is_cloaked()
            || self.preplaced.contains(&w)
            || self.overlays.contains(&w)
            || w.is_minimized()
            || !w.is_app_window_once_shown()
            || self.only_test != (w.class() == TEST_CLASS)
        {
            return;
        }
        self.preplaced.insert(w);
        // The monitor `manage` will pick: a `monitor` rule, else the one under the mouse
        // (follow_mouse) or the focused one.
        let floating = !w.style().contains(WS_THICKFRAME);
        let rule_mon = self
            .cfg
            .rules_for(&RuleSubject::of(w).info(floating))
            .iter()
            .rev()
            .find_map(|e| match e {
                RuleEffect::Monitor(m) if *m < self.mons.len() => Some(*m),
                _ => None,
            });
        let target = rule_mon.unwrap_or_else(|| {
            if self.cfg.follow_mouse {
                let (cx, cy) = win::cursor_pos();
                self.wm
                    .monitors
                    .iter()
                    .position(|m| m.full.contains(cx, cy))
                    .unwrap_or(self.wm.focused_monitor)
            } else {
                self.wm.focused_monitor
            }
        });
        let r = w.window_rect();
        let (Some(dest), Some(from)) = (
            self.wm.monitors.get(target).map(|m| m.work),
            self.wm.monitors.get(self.wm.monitor_at(r)),
        ) else {
            return;
        };
        if from.work == dest {
            return;
        }
        // Same place relative to the monitor, kept inside it.
        let x = (dest.x + r.x - from.work.x).clamp(dest.x, (dest.right() - r.w).max(dest.x));
        let y = (dest.y + r.y - from.work.y).clamp(dest.y, (dest.bottom() - r.h).max(dest.y));
        debug!("preplace cloaked {:?} '{}' on monitor {target}", w, w.title());
        win::move_windows(&[(w, x, y)]);
    }

    /// `w` showed up (shown, uncloaked, activated) but is not manageable: look at it again for a
    /// moment, in case it becomes a normal window without telling (see `check_candidates`).
    fn consider_later(&mut self, w: Win) {
        if self.candidates.contains_key(&w)
            || self.overlays.contains(&w)
            || self.closing.contains(&w)
            || self.wm.is_managed(w.id())
            || !w.exists()
            || self.only_test != (w.class() == TEST_CLASS)
            || (w.pid() == unsafe { windows::Win32::System::Threading::GetCurrentProcessId() } && !self.only_test)
        {
            return;
        }
        // Menus, tooltips, popups and child windows never become application windows.
        let ex = w.ex_style();
        if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) || w.style().contains(WS_CHILD) {
            return;
        }
        // (Input method windows: hidden, of every application.)
        if matches!(w.class().as_str(), "IME" | "MSCTFIME UI") {
            return;
        }
        let why = if w.is_minimized() {
            "minimized"
        } else if w.is_cloaked() {
            "cloaked"
        } else {
            w.not_app_window_because().unwrap_or("not a dialog")
        };
        debug!(
            "not managed yet {:?} '{}' [{}]: {why}; looking again for {}s",
            w,
            w.title(),
            w.class(),
            CANDIDATE_WAIT.as_secs()
        );
        self.candidates.insert(w, Instant::now() + CANDIDATE_WAIT);
        unsafe {
            if self.candidates_timer == 0 {
                self.candidates_timer = SetTimer(None, 0, 200, None);
            }
        }
    }

    /// Windows refused when they showed up that have become manageable since: manage them now,
    /// as if they had just opened.
    fn check_candidates(&mut self) {
        if self.candidates.is_empty() {
            if self.candidates_timer != 0 {
                unsafe {
                    let _ = KillTimer(None, self.candidates_timer);
                }
                self.candidates_timer = 0;
            }
            return;
        }
        let now = Instant::now();
        let fg = win::foreground();
        let ready: Vec<Win> = self
            .candidates
            .keys()
            .copied()
            .filter(|w| w.exists() && !self.wm.is_managed(w.id()) && self.should_manage(*w))
            .collect();
        let wm = &self.wm;
        self.candidates
            .retain(|w, until| *until > now && w.exists() && !wm.is_managed(w.id()) && !ready.contains(w));
        for w in ready {
            if self.manage(w, AddPlace::Focused) {
                debug!("managed late {:?} '{}'", w, w.title());
                self.preplaced.remove(&w);
                self.opening.insert(w);
                let mut fx = Effects {
                    relayout: true,
                    ..Default::default()
                };
                if fg == Some(w) && !self.silent_new.contains(&w) {
                    fx.merge(self.wm.on_focus(w.id()));
                }
                self.handle(fx);
            }
        }
    }

    fn should_manage(&self, w: Win) -> bool {
        !self.overlays.contains(&w)
            && !self.closing.contains(&w)
            && (w.is_manageable() || w.is_dialog())
            // Test windows belong to test runs only (never to the real session).
            && (self.only_test == (w.class() == TEST_CLASS))
    }

    /// (Re)load the config file and apply it. `first`: startup (runs `exec-once`).
    fn load_config(&mut self, first: bool) {
        let loaded = conf::load(self.config_path.as_deref());
        let errors: Vec<String> = loaded.parsed.errors().map(|d| d.to_string()).collect();
        let ignored = loaded
            .parsed
            .diags
            .iter()
            .filter(|d| d.severity == Severity::Ignored)
            .count();
        for d in &loaded.parsed.diags {
            match d.severity {
                Severity::Error => warn!("config: {d}"),
                Severity::Ignored => debug!("config: {d} (ignored)"),
            }
        }
        let where_ = self
            .config_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "built-in".into());
        info!(
            "config loaded from {where_}: {} error(s), {ignored} ignored option(s)",
            errors.len()
        );
        let banner_area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
        // Colours follow Windows (accent colour, light / dark mode).
        let theme = crate::theme::read();
        self.theme = theme;
        let mut cfg = loaded.parsed.config.clone();
        crate::theme::apply(&mut cfg, &theme);
        // The banner looks like the bar (font, colours).
        notify::set_style(&cfg.bar);
        if !errors.is_empty() {
            let mut lines: Vec<String> = vec![format!("Wixen-Shell: {} erreur(s) de configuration", errors.len())];
            lines.extend(errors.iter().take(6).cloned());
            if errors.len() > 6 {
                lines.push(format!("… et {} autre(s) (voir le journal)", errors.len() - 6));
            }
            notify::show(&lines, notify::Kind::Error, banner_area, 12);
        } else if !first {
            let mut msg = "Wixen-Shell: configuration rechargée".to_string();
            if ignored > 0 {
                msg += &format!(" ({ignored} option(s) Hyprland ignorée(s) sous Windows)");
            }
            notify::show(&[msg], notify::Kind::Info, banner_area, 3);
        }

        if let Some(s) = self.speed_override {
            for a in [
                &mut cfg.move_anim,
                &mut cfg.open_anim,
                &mut cfg.close_anim,
                &mut cfg.ws_anim,
            ] {
                a.duration_ms = s * 100.0;
            }
        }
        self.wm.gaps = cfg.gaps;
        self.wm
            .set_layout_options(cfg.preserve_split, cfg.split_width_multiplier);
        self.anim.spec = cfg.move_anim;
        if self.keys {
            input::set_binds(
                cfg.binds.clone(),
                cfg.mouse_binds.clone(),
                cfg.click_binds.clone(),
                cfg.drag_threshold,
            );
            input::set_follow(cfg.follow_mouse);
            input::set_close_intercept(cfg.animate_system_close);
        }
        if !cfg.taskbar_per_workspace {
            recovery::restore_tabs();
        }
        if first && !self.only_test {
            // Taskbar settings left changed by a Wixen-Shell that was killed.
            crate::effects::recover();
        }
        // (Classic Windows mode: Windows keeps its own settings until Wixen-Shell takes over again.)
        if !self.classic {
            let effects = first || cfg.windows_effects != self.cfg.windows_effects;
            self.apply_system(&cfg, effects);
        }
        if first {
            cfg.exec_once.iter().for_each(|c| exec(c));
        }
        cfg.exec.iter().for_each(|c| exec(c));
        let added_rules = if first {
            Vec::new()
        } else {
            cfg.rules_added_since(&self.cfg)
        };
        self.cfg = cfg;
        self.loaded = Some(loaded);
        if self.classic {
            return;
        }
        if self.bars_allowed && self.bars.configure(&self.cfg.bar, &self.mons) {
            // The bars reserve screen space: work areas changed.
            self.apply_monitors(monitor::enumerate());
        }
        if !first {
            self.apply_added_rules(&added_rules);
            let ids: Vec<u64> = self.wm.windows.keys().copied().collect();
            for id in ids {
                self.decorate(Win::from_id(id), Some(id) == self.wm.focused);
            }
            self.border_focus = self.wm.focused.map(Win::from_id);
            self.apply(true);
        }
    }

    /// Window rules added or changed by a reload also apply to the windows already open: each
    /// window they match is placed again as if it had just opened (with all its rules), on its
    /// workspace unless a rule moves it. Unchanged rules leave the open windows alone.
    fn apply_added_rules(&mut self, rules: &[WindowRule]) {
        if rules.is_empty() {
            return;
        }
        let dragged = self.drag.map(|d| d.win);
        let matched: Vec<Win> = self
            .wm
            .windows
            .iter()
            .filter(|(_, st)| !st.minimized)
            .map(|(id, st)| (Win::from_id(*id), st.floating))
            .filter(|(w, floating)| {
                let subject = RuleSubject::of(*w);
                Some(*w) != dragged && rules.iter().any(|r| r.matches(&subject.info(*floating)))
            })
            .map(|(w, _)| w)
            .collect();
        let focused = self.wm.focused;
        for w in matched {
            let Some(ws) = self.wm.take_out(w.id()) else {
                continue;
            };
            self.manage(w, AddPlace::Ws(ws));
            self.wm.drop_ws_if_empty(ws);
            info!("reloaded rules applied to {:?} '{}'", w, w.title());
        }
        // Taking a window out moved the focus: give it back if that window is still shown.
        if let Some(id) = focused {
            let shown = self.wm.windows.get(&id).is_some_and(|st| self.wm.is_ws_visible(st.ws));
            if shown {
                self.wm.on_focus(id);
            }
        }
    }

    /// The Windows settings Wixen-Shell changes while it runs (taskbar, Snap, focus tracking,
    /// effects), from `cfg`. `effects`: apply `windows_effects` too.
    fn apply_system(&self, cfg: &Config, effects: bool) {
        if self.only_test {
            return;
        }
        if cfg.hide_taskbar {
            // As little taskbar as possible: one, on the main monitor (taskbar_where_window_open
            // does not apply), auto-hidden, and hidden outright.
            taskbar::single_taskbar();
            taskbar::hide_taskbars();
            if taskbar::is_on_top() {
                let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
                notify::show(
                    &[
                        "Wixen-Shell: la barre des tâches Windows est en haut, où Windows refuse le masquage automatique".into(),
                        "(sa place reste réservée). Mettez-la en bas : Paramètres > Personnalisation > Barre des tâches.".into(),
                    ],
                    notify::Kind::Error,
                    area,
                    10,
                );
            }
        } else {
            if cfg.taskbar_where_window_open {
                taskbar::enable_where_window_open();
            } else {
                taskbar::restore_where_window_open();
            }
            taskbar::restore_taskbars();
        }
        if cfg.follow_mouse && cfg.disable_windows_focus_tracking {
            recovery::disable_focus_tracking();
        } else {
            recovery::restore_focus_tracking();
        }
        if cfg.disable_windows_snap {
            recovery::disable_snap();
        } else {
            recovery::restore_snap();
        }
        if effects {
            crate::effects::apply(cfg.windows_effects);
        }
    }

    // ── Classic Windows mode ─────────────────────────────────────────────────────────────────

    fn toggle_classic(&mut self) {
        if self.classic {
            self.leave_classic();
        } else {
            self.enter_classic();
        }
    }

    /// Let go of everything, as on exit, but keep running: windows on hidden workspaces come
    /// back where they were, bars go, Windows gets its taskbar and settings back. Where each
    /// window was is saved (session) for `leave_classic`.
    fn enter_classic(&mut self) {
        info!(
            "classic Windows mode: Wixen-Shell lets go of {} window(s)",
            self.wm.windows.len()
        );
        if !self.only_test {
            session::save(&self.wm);
        }
        self.anim.finish_now();
        self.drag = None;
        self.drop_preview.hide();
        launcher::hide(false);
        overview::hide_now();
        self.bars.remove();
        recovery::restore_all();
        self.classic = true;
        input::set_classic(true);
        input::set_managed(HashSet::new());
        input::set_close_hot(None);
        tray::set_classic(true);
        // A fresh state: nothing managed, nothing pending.
        self.reset_wm(self.mons.clone());
        self.parked.clear();
        self.topmost.clear();
        self.float_order.clear();
        self.border_focus = None;
        self.border_colors.clear();
        self.border_fades.clear();
        self.opening.clear();
        self.closing.clear();
        self.extra_moves.clear();
        self.silent_new.clear();
        self.preplaced.clear();
        self.pending_tabs.clear();
        self.min_checks.clear();
        self.raise_at.clear();
        self.live_sent.clear();
        self.live_seen.clear();
        self.hover_pending = None;
        self.emptied = None;
        self.slides.clear();
        self.candidates.clear();
        self.raise_pending = false;
        self.refresh_dims();
        let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
        notify::show(
            &["Wixen-Shell en pause : Windows classique".into()],
            notify::Kind::Info,
            area,
            2,
        );
    }

    /// Take everything back, as on start: settings, bars, then every window, on the workspace
    /// it was on before the switch (session).
    fn leave_classic(&mut self) {
        info!("classic Windows mode off: Wixen-Shell takes over again");
        self.classic = false;
        input::set_classic(false);
        tray::set_classic(false);
        self.reset_wm(monitor::enumerate());
        let cfg = self.cfg.clone();
        self.apply_system(&cfg, true);
        self.check_theme();
        if self.bars_allowed && self.bars.configure(&self.cfg.bar, &self.mons) {
            // The bars reserve screen space: work areas changed.
            self.apply_monitors(monitor::enumerate());
        }
        self.last_session_save = Instant::now();
        self.startup();
        let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
        notify::show(&["Wixen-Shell actif".into()], notify::Kind::Info, area, 2);
    }

    /// An empty window manager for these monitors (the config's layout options kept).
    fn reset_wm(&mut self, mons: Vec<Monitor>) {
        if mons.is_empty() {
            return;
        }
        let keyed: Vec<(String, Rect, Rect)> = mons.iter().map(|m| (m.key.clone(), m.work, m.rect)).collect();
        self.wm = Wm::new_keyed(&keyed, Default::default());
        self.wm.gaps = self.cfg.gaps;
        self.wm
            .set_layout_options(self.cfg.preserve_split, self.cfg.split_width_multiplier);
        if mons.iter().map(|m| m.work).ne(self.mons.iter().map(|m| m.work)) {
            if let Err(e) = self.anim.set_areas(&mons.iter().map(|m| m.work).collect::<Vec<_>>()) {
                warn!("overlays: {e:#}");
            }
            self.overlays = self.anim.overlay_wins().into_iter().collect();
        }
        self.park_x = mons.iter().map(|m| m.rect.right()).max().unwrap_or(0) + 200;
        self.mons = mons;
        self.pending_mons = None;
    }

    // ── wxm ──────────────────────────────────────────────────────────────────────────────

    fn client_json(&self, id: u64) -> serde_json::Value {
        let w = Win::from_id(id);
        let Some(s) = self.wm.windows.get(&id) else {
            return serde_json::json!({});
        };
        let pos = self.wm.ws_position(s.ws);
        let r = self.wm.last_rect(id).unwrap_or_else(|| w.frame_rect());
        let exe = w.exe();
        let class = exe
            .strip_suffix(".exe")
            .or_else(|| exe.strip_suffix(".EXE"))
            .unwrap_or(&exe)
            .to_string();
        let fullscreen = self
            .wm
            .workspaces
            .get(&s.ws)
            .and_then(|x| x.fullscreen)
            .is_some_and(|(f, _)| f == id);
        serde_json::json!({
            "address": format!("0x{id:x}"),
            "class": class,
            "title": w.title(),
            "wclass": w.class(),
            "pid": w.pid(),
            "monitor": pos.map(|p| p.0),
            "workspace": { "id": s.ws, "name": pos.map(|p| p.1.to_string()) },
            "floating": s.floating,
            "fullscreen": fullscreen,
            "minimized": s.minimized,
            "pinned": s.pinned,
            "hidden": !self.wm.is_ws_visible(s.ws),
            "at": [r.x, r.y],
            "size": [r.w, r.h],
            "focused": self.wm.focused == Some(id),
        })
    }

    fn workspace_json(&self, ws: i32) -> serde_json::Value {
        let pos = self.wm.ws_position(ws);
        let windows = self.wm.windows.values().filter(|s| s.ws == ws).count();
        serde_json::json!({
            "id": ws,
            "name": pos.map(|p| p.1.to_string()),
            "monitor": pos.map(|p| p.0),
            "monitorName": pos.and_then(|p| self.mons.get(p.0)).map(|m| m.device.clone()),
            "windows": windows,
            "active": self.wm.is_ws_visible(ws),
        })
    }

    fn monitor_json(&self, i: usize) -> serde_json::Value {
        let (Some(st), Some(m)) = (self.wm.monitors.get(i), self.mons.get(i)) else {
            return serde_json::json!({});
        };
        let pos = self.wm.ws_position(st.active_ws);
        serde_json::json!({
            "id": i,
            "name": m.device,
            "description": m.key,
            "x": m.rect.x, "y": m.rect.y, "width": m.rect.w, "height": m.rect.h,
            "workArea": [m.work.x, m.work.y, m.work.w, m.work.h],
            "refreshRate": m.refresh_hz,
            "scale": m.dpi as f64 / 96.0,
            "primary": m.primary,
            "focused": self.wm.focused_monitor == i,
            "activeWorkspace": { "id": st.active_ws, "name": pos.map(|p| p.1.to_string()) },
            "workspaces": st.channel.len(),
        })
    }

    /// Answer a wxm request: `[j/]command args` (j/ = JSON output).
    fn ipc_answer(&mut self, text: &str) -> String {
        let (json, rest) = match text.strip_prefix("j/") {
            Some(r) => (true, r),
            None => (false, text.trim_start_matches('/')),
        };
        let (cmd, args) = rest.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
        debug!("wxm: {text}");
        let value = match cmd {
            "dispatch" => {
                let (d, a) = args.split_once(' ').unwrap_or((args, ""));
                return match actions::parse(d, a) {
                    Ok(act) => {
                        self.dispatch(act, None);
                        "ok".into()
                    }
                    Err(e) => format!("error: {e}"),
                };
            }
            "reload" => {
                self.load_config(false);
                return "ok".into();
            }
            "version" => serde_json::json!({ "name": "wixen-shell", "version": env!("CARGO_PKG_VERSION") }),
            "clients" => {
                let mut ids: Vec<u64> = self.wm.windows.keys().copied().collect();
                ids.sort();
                serde_json::Value::Array(ids.into_iter().map(|id| self.client_json(id)).collect())
            }
            "activewindow" => self
                .wm
                .focused
                .map(|f| self.client_json(f))
                .unwrap_or_else(|| serde_json::json!({})),
            "workspaces" => serde_json::Value::Array(
                self.wm
                    .monitors
                    .iter()
                    .flat_map(|m| m.channel.clone())
                    .map(|ws| self.workspace_json(ws))
                    .collect(),
            ),
            "activeworkspace" => self.workspace_json(self.wm.current_ws()),
            "monitors" => serde_json::Value::Array((0..self.wm.monitors.len()).map(|i| self.monitor_json(i)).collect()),
            _ => {
                return format!(
                    "error: unknown request '{cmd}' (dispatch, reload, clients, activewindow, workspaces, \
                     activeworkspace, monitors, version)"
                )
            }
        };
        if json {
            serde_json::to_string_pretty(&value).unwrap_or_default()
        } else {
            text_format(&value)
        }
    }

    // ── Launcher ─────────────────────────────────────────────────────────────────────────────

    fn open_launcher(&mut self, initial: String) {
        // On the monitor under the mouse (follow_mouse), which becomes the focused one: what is
        // launched opens there, Tab lists its workspaces.
        if self.cfg.follow_mouse {
            let (x, y) = win::cursor_pos();
            if let Some(m) = self.wm.monitors.iter().position(|m| m.full.contains(x, y)) {
                self.wm.focused_monitor = m;
            }
        }
        let m = self.wm.focused_monitor.min(self.mons.len().saturating_sub(1));
        let Some(mon) = self.mons.get(m) else { return };
        let several = self.mons.len() > 1;
        // Most recently used first (z-order). Also the windows minimized before Wixen-Shell started,
        // which it does not manage until they are restored: with the taskbar hidden, the
        // launcher is the way back to them.
        let windows = win::enum_windows()
            .into_iter()
            .filter_map(|w| {
                let Some(s) = self.wm.windows.get(&w.id()) else {
                    let unmanaged_minimized = w.is_minimized() && w.is_app_window() && !self.only_test;
                    return unmanaged_minimized.then(|| launcher::items::WinInfo {
                        id: w.id(),
                        title: w.title(),
                        exe_path: w.exe_path(),
                        place: "Réduite".into(),
                        minimized: true,
                    });
                };
                let (mi, idx, _) = self.wm.ws_position(s.ws)?;
                let place = if several {
                    format!("Écran {} · Espace {idx}", mi + 1)
                } else {
                    format!("Espace {idx}")
                };
                Some(launcher::items::WinInfo {
                    id: w.id(),
                    title: w.title(),
                    exe_path: w.exe_path(),
                    place,
                    minimized: s.minimized,
                })
            })
            .collect();
        let workspaces = self.wm.monitors.get(m).map(|x| x.channel.len()).unwrap_or(1);
        launcher::open(launcher::OpenCtx {
            initial,
            windows,
            work: mon.work,
            dpi: mon.dpi,
            bar: self.cfg.bar.clone(),
            cfg: self.cfg.launcher.clone(),
            workspaces,
        });
    }

    /// Carry out what was chosen in the launcher.
    fn on_launch(&mut self, l: launcher::Launch) {
        use launcher::items::{Do, Sys};
        debug!("launcher: {l:?}");
        let ws = l.ws.map(|c| match c {
            launcher::WsChoice::Index(i) => WsTarget::Id(i),
            launcher::WsChoice::New => WsTarget::Empty,
        });
        // A window is focused first, then sent to the chosen workspace; the launcher hides
        // only once it is no longer the active window.
        if let Do::Window(id) = l.act {
            if self.wm.is_managed(id) {
                self.handle(Effects {
                    focus: Some(id),
                    ..Default::default()
                });
                if let Some(t) = ws {
                    self.dispatch(Action::MoveToWorkspace(t), None);
                }
                self.warp_cursor_to(id);
            } else {
                win::focus_window(Win::from_id(id));
            }
            launcher::hide(false);
            return;
        }
        // Anything launched opens on the chosen workspace: show it first.
        if let Some(t) = ws {
            self.dispatch(Action::Workspace(t), None);
        }
        let run = |cmd: &str| {
            if let Err(e) = autostart::launch(cmd) {
                warn!("launcher: '{cmd}' failed: {e:#}");
            }
        };
        let quote = |s: &str| format!("\"{}\"", s.trim_matches('"'));
        match l.act {
            Do::App { id, target } => {
                if l.reveal {
                    if let Some(t) = &target {
                        run(&format!("explorer.exe /select,{}", quote(t)));
                        return;
                    }
                }
                match (&target, l.admin) {
                    (Some(t), true) => shell_runas(t, ""),
                    _ => run(&quote(&format!("shell:AppsFolder\\{id}"))),
                }
            }
            Do::Shell(cmd) => {
                if l.admin {
                    shell_runas("cmd.exe", &format!("/C start \"\" {cmd}"));
                } else {
                    run(&cmd);
                }
            }
            Do::Open(target) => {
                if l.reveal && std::path::Path::new(&target).exists() {
                    run(&format!("explorer.exe /select,{}", quote(&target)));
                } else {
                    run(&quote(&target));
                }
            }
            Do::Action(a) => self.dispatch(a, None),
            Do::OpenConfig => tray::open_file(&self.config_path.clone().unwrap_or_else(conf::default_path)),
            Do::OpenLog => tray::open_file(
                &self
                    .config_path
                    .clone()
                    .unwrap_or_else(conf::default_path)
                    .with_file_name("wixen-shell.log"),
            ),
            Do::System(s) => match s {
                Sys::Lock => unsafe {
                    let _ = windows::Win32::System::Shutdown::LockWorkStation();
                },
                Sys::Sleep => unsafe {
                    let _ = windows::Win32::System::Power::SetSuspendState(false, false, false);
                },
                Sys::Restart => run("shutdown.exe /r /t 0"),
                Sys::Shutdown => run("shutdown.exe /s /t 0"),
                Sys::Logoff => run("shutdown.exe /l"),
            },
            Do::Window(_) | Do::Copy(_) | Do::Complete(_) => {}
        }
    }

    // ── Overview ─────────────────────────────────────────────────────────────────────────────

    /// The workspaces of monitor `m` as the overview shows them.
    fn overview_model(&self, m: usize) -> Option<overview::Model> {
        let mon = self.mons.get(m)?;
        let ms = self.wm.monitors.get(m)?;
        // The overview covers the work area: the bar and the taskbar stay on screen. A fullscreen
        // window (over the bar) is shown within it.
        let area = mon.work;
        let workspaces = ms
            .channel
            .iter()
            .map(|ws| overview::WsModel {
                id: *ws,
                windows: self
                    .wm
                    .ws_layout(*ws)
                    .into_iter()
                    .filter(|(w, _)| Win::from_id(*w).exists())
                    .map(|(w, r)| {
                        let inside = r.intersection(&area);
                        (w, if inside.is_empty() { r } else { inside })
                    })
                    .collect(),
                empty: !self.wm.windows.values().any(|s| s.ws == *ws),
            })
            .collect();
        Some(overview::Model {
            monitor: m,
            area,
            dpi: mon.dpi,
            active: ms.channel.iter().position(|x| *x == ms.active_ws).unwrap_or(0),
            workspaces,
        })
    }

    fn overview_style(&self) -> overview::Style {
        overview::Style {
            bar: self.cfg.bar.clone(),
            blur: self.cfg.launcher.blur,
            spec: self.cfg.ws_anim,
        }
    }

    /// Set the overview up ahead of its first use (on the main monitor).
    fn prewarm_overview(&self) {
        let primary = self.mons.iter().position(|m| m.primary).unwrap_or(0);
        if let Some(model) = self.overview_model(primary) {
            overview::prewarm(model, self.overview_style());
        }
    }

    fn open_overview(&mut self) {
        if overview::is_open() {
            overview::dismiss();
            return;
        }
        // On the monitor under the mouse, like the launcher.
        if self.cfg.follow_mouse {
            let (x, y) = win::cursor_pos();
            if let Some(m) = self.wm.monitors.iter().position(|m| m.full.contains(x, y)) {
                self.wm.focused_monitor = m;
            }
        }
        launcher::hide(false);
        // Whatever is still animating lands now: the overview starts from the real screen.
        self.anim.finish_now();
        let Some(model) = self.overview_model(self.wm.focused_monitor) else {
            return;
        };
        overview::open(model, self.overview_style());
    }

    /// Window to focus once the overview is gone: the focused one, or the desktop.
    fn overview_focus_after(&self) {
        let shown = self
            .wm
            .focused
            .filter(|f| self.wm.windows.get(f).is_some_and(|s| self.wm.is_ws_visible(s.ws)));
        let w = match shown {
            Some(f) => Win::from_id(f),
            None => Win::from_hwnd(unsafe { GetShellWindow() }),
        };
        overview::focus_on_close(w);
    }

    /// Carry out what was done in the overview. The OS focus moves only when it hides (it keeps
    /// the keyboard, and its backdrop, until then); the workspace changes now, under it.
    fn on_overview(&mut self, e: overview::Event) {
        debug!("overview: {e:?}");
        match e {
            overview::Event::Workspace { monitor, index } => {
                if monitor < self.wm.monitors.len() {
                    self.wm.focused_monitor = monitor;
                }
                let mut fx = self.wm.dispatch(&Action::Workspace(WsTarget::Id(index as i32)));
                fx.focus = None;
                self.handle(fx);
                self.overview_focus_after();
                if let Some(f) = self.wm.focused {
                    self.warp_cursor_to(f);
                }
            }
            overview::Event::Focus(id) => {
                if !self.wm.is_managed(id) {
                    return;
                }
                let fx = self.wm.on_focus(id);
                self.handle(Effects { focus: None, ..fx });
                overview::focus_on_close(Win::from_id(id));
                self.warp_cursor_to(id);
            }
            overview::Event::Send { win, ws, monitor } => {
                if self.wm.send_to_ws(win, ws, monitor).is_some() {
                    self.handle(Effects {
                        relayout: true,
                        ..Default::default()
                    });
                }
            }
            overview::Event::Close(id) => win::close_window(Win::from_id(id)),
            overview::Event::Dismissed => self.overview_focus_after(),
        }
        overview::raise();
    }

    // ── Tray ─────────────────────────────────────────────────────────────────────────────────

    fn on_tray(&mut self, t: tray::TrayCmd) {
        let config = self.config_path.clone().unwrap_or_else(conf::default_path);
        match t {
            tray::TrayCmd::Reload => self.load_config(false),
            tray::TrayCmd::OpenConfig => tray::open_file(&config),
            tray::TrayCmd::OpenLog => tray::open_file(&config.with_file_name("wixen-shell.log")),
            tray::TrayCmd::ToggleAutostart => {
                let on = !tray::autostart_enabled();
                match tray::set_autostart(on) {
                    Ok(()) => {
                        let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
                        let msg = if on {
                            "Wixen-Shell démarrera avec Windows"
                        } else {
                            "démarrage automatique désactivé"
                        };
                        notify::show(&[format!("Wixen-Shell: {msg}")], notify::Kind::Info, area, 3);
                    }
                    Err(e) => warn!("autostart: {e:#}"),
                }
            }
            tray::TrayCmd::ToggleClassic => self.toggle_classic(),
            tray::TrayCmd::Quit => self.exit = true,
        }
    }

    /// Poll the monitor configuration; apply it once it has been stable for a moment
    /// (spacedesk / docks fluctuate while connecting).
    fn check_monitors(&mut self) {
        if self.classic || self.sim_monitors || self.last_mon_check.elapsed() < Duration::from_millis(700) {
            return;
        }
        self.last_mon_check = Instant::now();
        let sig = |ms: &[Monitor]| -> Vec<(String, Rect, Rect, u32)> {
            ms.iter().map(|m| (m.key.clone(), m.rect, m.work, m.dpi)).collect()
        };
        let now = monitor::enumerate();
        if now.is_empty() || sig(&now) == sig(&self.mons) {
            self.pending_mons = None;
            return;
        }
        match &self.pending_mons {
            Some((p, since)) if sig(p) == sig(&now) && since.elapsed() >= Duration::from_millis(600) => {
                self.pending_mons = None;
                self.apply_monitors(now);
            }
            Some((p, _)) if sig(p) == sig(&now) => {}
            _ => self.pending_mons = Some((now, Instant::now())),
        }
    }

    fn apply_monitors(&mut self, mons: Vec<Monitor>) {
        if mons.is_empty() {
            return;
        }
        overview::hide_now();
        for m in &mons {
            info!(
                "monitor {} work={:?} dpi={}{} [{}]",
                m.device,
                m.work,
                m.dpi,
                if m.primary { " (primary)" } else { "" },
                m.key
            );
        }
        let added = mons
            .iter()
            .filter(|m| !self.mons.iter().any(|o| o.key == m.key))
            .count();
        let removed = self
            .mons
            .iter()
            .filter(|o| !mons.iter().any(|m| m.key == o.key))
            .count();
        info!(
            "monitors changed: {} now ({added} added, {removed} removed)",
            mons.len()
        );
        self.anim.finish_now();
        let primary = mons.iter().position(|m| m.primary).unwrap_or(0);
        let keyed: Vec<(String, Rect, Rect)> = mons.iter().map(|m| (m.key.clone(), m.work, m.rect)).collect();
        let fx = self.wm.set_monitors(&keyed, primary);
        if let Err(e) = self.anim.set_areas(&mons.iter().map(|m| m.work).collect::<Vec<_>>()) {
            warn!("overlays: {e:#}");
        }
        self.overlays = self.anim.overlay_wins().into_iter().collect();
        self.mons = mons;
        if self.bars_allowed {
            // Rebuilt only if the monitors themselves changed (not just their work areas).
            self.bars.configure(&self.cfg.bar, &self.mons);
        }
        // Parked windows must stay outside every monitor, including a new one on the right.
        self.park_x = self.mons.iter().map(|m| m.rect.right()).max().unwrap_or(0) + 200;
        let reparks: Vec<(Win, i32, i32)> = self
            .parked
            .iter()
            .filter(|(w, _)| w.exists())
            .map(|(w, r)| (*w, self.park_x, r.y))
            .collect();
        win::move_windows(&reparks);
        if added + removed > 0 {
            let area = self.mons.iter().find(|m| m.primary).unwrap_or(&self.mons[0]).work;
            let msg = format!(
                "Wixen-Shell: {} écran(s) ({added} ajouté(s), {removed} retiré(s))",
                self.mons.len()
            );
            notify::show(&[msg], notify::Kind::Info, area, 3);
        }
        // Geometry changed under everyone's feet: place the windows directly, no animation.
        self.handle(Effects { relayout: false, ..fx });
        self.apply(false);
        debug!("{}", self.summary());
    }

    fn check_config(&mut self) {
        if self.last_config_check.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_config_check = Instant::now();
        if self.loaded.as_ref().is_some_and(|l| l.changed()) {
            // Editors often write in several steps: let the file settle.
            std::thread::sleep(Duration::from_millis(60));
            info!("config changed, reloading");
            self.load_config(false);
            return;
        }
        if self.classic {
            // (The session saved on entering classic mode is the one to keep.)
            return;
        }
        self.check_theme();
        // In case Wixen-Shell is killed: where the windows are, every few seconds.
        if !self.only_test && self.last_session_save.elapsed() >= Duration::from_secs(10) {
            self.last_session_save = Instant::now();
            session::save(&self.wm);
        }
    }

    /// Windows' accent colour or light / dark mode changed: recolour the bars, banner, borders.
    fn check_theme(&mut self) {
        let theme = crate::theme::read();
        if theme == self.theme {
            return;
        }
        info!("Windows colours changed: {theme:?}");
        self.theme = theme;
        crate::theme::apply(&mut self.cfg, &theme);
        notify::set_style(&self.cfg.bar);
        if self.bars_allowed && self.cfg.bar.enabled && self.bars.configure(&self.cfg.bar, &self.mons) {
            self.apply_monitors(monitor::enumerate());
        }
        // Border colours (no fade: everything changes at once).
        self.border_fades.clear();
        self.border_colors.clear();
        let ids: Vec<u64> = self.wm.windows.keys().copied().collect();
        for id in ids {
            self.decorate(Win::from_id(id), Some(id) == self.wm.focused);
        }
    }

    fn border_color_for(&self, active: bool) -> BorderColor {
        if !self.cfg.border {
            return BorderColor::Hidden;
        }
        match if active {
            self.cfg.active_border
        } else {
            self.cfg.inactive_border
        } {
            Some(c) => BorderColor::Rgb(c),
            None => BorderColor::Default,
        }
    }

    /// Fade the border of `w` towards its active/inactive colour (`animation = border`).
    fn fade_border(&mut self, w: Win, active: bool) {
        let target = self.border_color_for(active);
        let (BorderColor::Rgb(to), true) = (&target, self.cfg.border_anim.enabled) else {
            self.border_fades.retain(|f| f.0 != w);
            self.border_colors.remove(&w);
            win::set_border_color(w, target);
            return;
        };
        let to = *to;
        let from = self
            .border_colors
            .get(&w)
            .copied()
            .or(self.cfg.inactive_border)
            .unwrap_or(to);
        self.border_fades.retain(|f| f.0 != w);
        if from != to {
            self.border_fades.push((w, from, to, Instant::now()));
        }
    }

    fn tick_border_fades(&mut self) {
        if self.border_fades.is_empty() {
            return;
        }
        let spec = self.cfg.border_anim;
        let mut done_all = Vec::new();
        for (i, (w, from, to, t0)) in self.border_fades.iter().enumerate() {
            let (e, done) = spec.progress(t0.elapsed().as_secs_f64() * 1000.0);
            let e = e.clamp(0.0, 1.0);
            let ch = |s: u32| {
                let (a, b) = ((from >> s) & 0xFF, (to >> s) & 0xFF);
                ((a as f64 + (b as f64 - a as f64) * e).round() as u32) << s
            };
            let c = if done { *to } else { ch(16) | ch(8) | ch(0) };
            if w.exists() {
                win::set_border_color(*w, BorderColor::Rgb(c));
            }
            self.border_colors.insert(*w, c);
            if done || !w.exists() {
                done_all.push(i);
            }
        }
        for i in done_all.into_iter().rev() {
            self.border_fades.remove(i);
        }
    }

    /// Inactive, visible managed windows to darken (`decoration:dim_inactive`).
    fn refresh_dims(&mut self) {
        let targets: Vec<(Win, Rect)> = if self.cfg.dim_inactive && self.cfg.dim_strength > 0.0 {
            self.wm
                .windows
                .iter()
                .filter(|(id, s)| Some(**id) != self.wm.focused && !s.minimized && self.wm.is_ws_visible(s.ws))
                .filter_map(|(id, _)| Some((Win::from_id(*id), self.wm.last_rect(*id)?)))
                .filter(|(w, _)| self.drag.is_none_or(|d| d.win != *w))
                .collect()
        } else {
            Vec::new()
        };
        let veil = (self.cfg.dim_strength * 255.0).round() as u8;
        self.dimmer.update(&targets, veil);
        self.anim.veils = self.dimmer.veils();
        self.anim.veil_alpha = veil;
    }

    /// Border colour and corner shape from the config.
    fn decorate(&mut self, w: Win, active: bool) {
        if !w.exists() {
            return;
        }
        let color = self.border_color_for(active);
        if let BorderColor::Rgb(c) = color {
            self.border_colors.insert(w, c);
        }
        win::set_border_color(w, color);
        if self.cfg.animate_system_close {
            win::set_transitions_disabled(w, true);
        }
        if let Some(c) = self.cfg.corners {
            win::set_corner_preference(
                w,
                match c {
                    Corners::Square => 1,
                    Corners::Round => 2,
                    Corners::Small => 3,
                },
            );
        }
        recovery::decorated(w);
    }

    /// Hyprland keeps floating (and fullscreen) windows above tiled ones.
    fn schedule_raise(&mut self) {
        let now = Instant::now();
        self.raise_at = vec![now + Duration::from_millis(60), now + Duration::from_millis(250)];
        if self.raise_timer == 0 {
            self.raise_timer = unsafe { SetTimer(None, 0, 50, None) };
        }
    }

    /// The tiled window held with the mouse (and its drop preview, right below it) stays in
    /// front of the other windows: those of a workspace shown meanwhile come back with their
    /// old place in the z-order, or get activated.
    fn raise_held(&mut self) {
        let Some(d) = self.drag.filter(|d| d.mode == DragMode::Move) else {
            return;
        };
        if self.is_floating(d.win) || !self.wm.is_lifted(d.win.id()) {
            return;
        }
        self.drop_preview.to_top();
        win::raise_window(d.win);
    }

    fn check_raises(&mut self) {
        if self.raise_pending && !self.anim.active() {
            self.raise_floating();
        }
        if self.raise_at.is_empty() {
            return;
        }
        let now = Instant::now();
        let due = self.raise_at.iter().any(|t| *t <= now);
        self.raise_at.retain(|t| *t > now);
        if due {
            self.raise_floating();
            self.raise_held();
        }
        if self.raise_at.is_empty() && self.raise_timer != 0 {
            unsafe {
                let _ = KillTimer(None, self.raise_timer);
            }
            self.raise_timer = 0;
        }
    }

    /// Hyprland keeps floating windows above tiled ones. Raising them is not enough on Windows (the
    /// activated tiled window jumps back above), so a shown floating window is made always-on-top
    /// while it floats on a shown workspace with no fullscreen window; that is undone when it is
    /// tiled / hidden / unmanaged and on exit. Windows already topmost by the user are left alone.
    fn raise_floating(&mut self) {
        if self.anim.active() {
            // Not during an animation: SetWindowPos is asynchronous, so a window made topmost now
            // lands above the overlay (raised again meanwhile), shown at its final place while its
            // animation plays below it (a window just made floating). Once it is over: the overlay
            // covers the windows until then anyway.
            self.raise_pending = true;
            return;
        }
        self.raise_pending = false;
        let focused = self.wm.focused;
        let mut want: Vec<u64> = Vec::new();
        let mut fullscreen = Vec::new();
        for m in &self.wm.monitors {
            let Some(ws) = self.wm.workspaces.get(&m.active_ws) else {
                continue;
            };
            if let Some((fw, _)) = ws.fullscreen {
                fullscreen.push(fw);
                continue;
            }
            want.extend(
                ws.floating
                    .iter()
                    .filter(|f| self.wm.windows.get(f).is_some_and(|s| !s.minimized)),
            );
        }
        // The focused floating window ends up on top of the other floating ones.
        if let Some(f) = focused.filter(|f| want.contains(f)) {
            want.retain(|x| *x != f);
            want.push(f);
        }
        let stale: Vec<Win> = self
            .topmost
            .iter()
            .filter(|w| !want.contains(&w.id()))
            .copied()
            .collect();
        for w in &stale {
            if w.exists() {
                win::set_topmost(*w, false);
            }
            self.topmost.remove(w);
            recovery::topmost_cleared(*w);
        }
        if stale.is_empty() && want == self.float_order && fullscreen.is_empty() {
            return;
        }
        for id in &want {
            let w = Win::from_id(*id);
            if !self.topmost.contains(&w) {
                if w.ex_style().contains(WS_EX_TOPMOST) {
                    // Already always-on-top on its own: not ours to change.
                    continue;
                }
                self.topmost.insert(w);
                recovery::topmost_set(w);
            }
            win::set_topmost(w, true);
        }
        self.float_order = want;
        for fw in fullscreen {
            win::raise_window(Win::from_id(fw));
        }
        overview::raise();
    }

    /// Repaint borders when the focused window changed.
    fn update_borders(&mut self) {
        let now = self.wm.focused.map(Win::from_id);
        if now == self.border_focus {
            return;
        }
        self.raise_floating();
        if let Some(old) = self.border_focus.filter(|o| self.wm.is_managed(o.id())) {
            self.fade_border(old, false);
        }
        if let Some(new) = now {
            self.fade_border(new, true);
        }
        self.border_focus = now;
        self.refresh_dims();
    }

    fn manage(&mut self, w: Win, place: AddPlace) -> bool {
        if w.is_maximized() {
            unsafe {
                let _ = ShowWindow(w.hwnd(), SW_RESTORE);
            }
        }
        // Fixed-size windows (dialogs, some utilities) cannot be tiled sensibly.
        let mut floating = !w.style().contains(WS_THICKFRAME);
        let subject = RuleSubject::of(w);
        let effects = self.cfg.rules_for(&subject.info(floating));
        let RuleSubject { class, title, wclass } = subject;
        let mut place = place;
        let mut rect = w.frame_rect();
        let mut silent = false;
        let mut fullscreen = None;
        let cursor_mon = {
            let (cx, cy) = win::cursor_pos();
            self.wm.monitors.iter().position(|m| m.full.contains(cx, cy))
        };
        let mut target_mon = match place {
            AddPlace::ByRect => self.wm.monitor_at(rect),
            // Hyprland: new windows open on the focused monitor, which follows the mouse.
            AddPlace::Focused if self.cfg.follow_mouse => cursor_mon.unwrap_or(self.wm.focused_monitor),
            _ => self.wm.focused_monitor,
        };
        if place == AddPlace::Focused && target_mon != self.wm.focused_monitor {
            place = AddPlace::Channel {
                monitor: target_mon,
                index: None,
            };
        }
        // A dialog floats, on its owner's workspace (it goes with it).
        let dialog = w.owner().is_some();
        if dialog {
            floating = true;
            let owner_ws = w.owner().and_then(|o| self.wm.windows.get(&o.id())).map(|s| s.ws);
            if let Some((ws, m)) = owner_ws.and_then(|ws| Some((ws, self.wm.workspaces.get(&ws)?.monitor))) {
                place = AddPlace::Ws(ws);
                target_mon = m;
            }
        }
        let mut ws_index = None;
        for e in &effects {
            match e {
                RuleEffect::Float | RuleEffect::Pin => floating = true,
                // (A dialog is never tiled.)
                RuleEffect::Tile => floating = dialog,
                RuleEffect::Monitor(m) if *m < self.mons.len() => target_mon = *m,
                RuleEffect::Workspace { n, silent: s } => {
                    ws_index = Some(*n);
                    silent = *s;
                }
                RuleEffect::Fullscreen => fullscreen = Some(0),
                RuleEffect::Maximize => fullscreen = Some(1),
                _ => {}
            }
        }
        if ws_index.is_some() || effects.iter().any(|e| matches!(e, RuleEffect::Monitor(_))) {
            place = AddPlace::Channel {
                monitor: target_mon,
                index: ws_index,
            };
        }
        // Geometry rules (floating windows), relative to the target monitor's work area.
        let wk = self.mons.get(target_mon).map(|m| m.work).unwrap_or(rect);
        for e in &effects {
            match e {
                RuleEffect::Size(sw, sh) => {
                    rect = Rect::new(rect.x, rect.y, sw.resolve(wk.w).max(MIN_W), sh.resolve(wk.h).max(MIN_H))
                }
                RuleEffect::Move(x, y) => {
                    rect = Rect::new(wk.x + x.resolve(wk.w), wk.y + y.resolve(wk.h), rect.w, rect.h)
                }
                RuleEffect::Center => {
                    rect = Rect::new(wk.x + (wk.w - rect.w) / 2, wk.y + (wk.h - rect.h) / 2, rect.w, rect.h)
                }
                _ => {}
            }
        }
        if floating && !wk.intersects(&rect) {
            rect = Rect::new(wk.x + (wk.w - rect.w) / 2, wk.y + (wk.h - rect.h) / 2, rect.w, rect.h);
        }
        let added = self.wm.add_window(w.id(), floating, rect, place);
        if added {
            debug!(
                "manage {:?} '{}' [{}] class={class} floating={floating} rules={effects:?}",
                w, title, wclass
            );
            // Its minimum size if it tells: the layout never gives it less.
            if let Some((mw, mh)) = win::min_frame_size(w) {
                self.wm.note_min_size(w.id(), mw, mh);
                debug!("min size {:?} '{}': {mw}x{mh} (asked)", w, title);
            }
            self.decorate(w, false);
            if silent {
                self.silent_new.insert(w);
            }
            if let Some(mode) = fullscreen {
                self.wm.on_focus(w.id());
                self.wm.dispatch(&Action::Fullscreen(mode));
            }
            if effects.contains(&RuleEffect::Pin) {
                self.wm.toggle_pin(w.id());
            }
        }
        added
    }

    fn startup(&mut self) {
        // Where the windows were when Wixen-Shell last stopped (test runs start from scratch).
        let saved = if self.only_test {
            session::Session::default()
        } else {
            session::load()
        };
        let keys: Vec<String> = self.wm.monitors.iter().map(|m| m.key.clone()).collect();
        let mon_of = |key: &str| keys.iter().position(|k| k == key);
        /// Where a window was in the saved session (field order = restore order).
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        struct SavedPlace {
            monitor: usize,
            workspace: i32,
            order: usize,
        }
        let mut wins: Vec<(Win, Option<SavedPlace>)> = win::enum_windows()
            .into_iter()
            .rev()
            .filter(|w| self.should_manage(*w))
            .map(|w| {
                let place = saved.windows.get(&w.id()).filter(|e| e.pid == w.pid()).and_then(|e| {
                    Some(SavedPlace {
                        monitor: mon_of(&e.monitor)?,
                        workspace: e.ws,
                        order: e.order,
                    })
                });
                (w, place)
            })
            .collect();
        // By monitor, workspace and rank (workspaces are created in order), the others after.
        wins.sort_by_key(|(_, place)| (place.is_none(), *place));
        let mut restored = 0;
        for (w, place) in wins {
            let at = match place {
                Some(SavedPlace { monitor, workspace, .. }) => {
                    restored += 1;
                    AddPlace::Channel {
                        monitor,
                        index: Some(workspace),
                    }
                }
                None => AddPlace::ByRect,
            };
            self.manage(w, at);
        }
        info!(
            "managing {} window(s), {restored} back on their workspace",
            self.wm.windows.len()
        );
        // Each monitor shows the workspace it showed.
        for (key, n) in &saved.active {
            let Some(m) = mon_of(key) else { continue };
            if let Some(ws) = self.wm.monitors[m].channel.get((*n).max(1) as usize - 1).copied() {
                self.wm.monitors[m].active_ws = ws;
            }
        }
        if !self.only_test {
            // Index the applications now, so the launcher has them on first use.
            launcher::refresh_apps(Duration::ZERO);
        }
        // The window in front keeps the focus, unless it is on a workspace no longer shown: the
        // workspaces restored above win (focusing it would switch back to its workspace).
        let fg = win::foreground().filter(|w| {
            self.wm
                .windows
                .get(&w.id())
                .is_some_and(|s| saved.active.is_empty() || self.wm.is_ws_visible(s.ws))
        });
        match fg {
            Some(fg) => {
                self.wm.on_focus(fg.id());
            }
            None => {
                self.wm.focused_monitor = self.mons.iter().position(|m| m.primary).unwrap_or(0);
                // Something to type into on the main monitor's workspace, if anything is there.
                let ws = self.wm.monitors[self.wm.focused_monitor].active_ws;
                let first = self
                    .wm
                    .workspaces
                    .get(&ws)
                    .and_then(|w| w.tree.windows().first().copied());
                if let Some(id) = first {
                    self.wm.on_focus(id);
                    win::focus_window(Win::from_id(id));
                }
            }
        }
        self.apply(true);
    }

    fn shutdown(&mut self) {
        // (In classic Windows mode the session was saved on entering it.)
        if !self.only_test && !self.classic {
            session::save(&self.wm);
        }
        self.anim.finish_now();
        self.bars.remove();
        bar::release_graphics();
        recovery::restore_all();
        self.parked.clear();
        info!("bye");
    }

    fn run_loop(&mut self, rx: &Receiver<Cmd>) {
        let mut msg = MSG::default();
        loop {
            unsafe {
                if self.anim.active() || !self.border_fades.is_empty() || overview::animating() {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if msg.message == WM_QUIT {
                            self.exit = true;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                } else {
                    let r = GetMessageW(&mut msg, None, 0, 0);
                    if r.0 <= 0 {
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            for (ev, w) in events::drain() {
                self.on_event(ev, w);
            }
            for t in tray::drain() {
                self.on_tray(t);
            }
            for l in launcher::drain() {
                self.on_launch(l);
            }
            for e in overview::drain() {
                self.on_overview(e);
            }
            for e in bar::drain() {
                let (m, a) = match e {
                    bar::BarEvent::Workspace { monitor, index } => (monitor, Action::Workspace(WsTarget::Id(index))),
                    bar::BarEvent::Scroll { monitor, delta } => (monitor, Action::Workspace(WsTarget::Relative(delta))),
                    bar::BarEvent::Restore(id) => {
                        // Restoring makes Windows report the end of the minimize (and the
                        // foreground), which brings it back into the layout.
                        if self.wm.is_managed(id) {
                            self.handle(Effects {
                                focus: Some(id),
                                ..Default::default()
                            });
                        } else {
                            win::focus_window(Win::from_id(id));
                        }
                        continue;
                    }
                    bar::BarEvent::Close(id) => {
                        win::close_window(Win::from_id(id));
                        continue;
                    }
                };
                if m < self.wm.monitors.len() {
                    self.wm.focused_monitor = m;
                    self.dispatch(a, None);
                }
            }
            if self.last_bar_refresh.elapsed() >= Duration::from_secs(1) {
                // Window titles change without events we listen to.
                self.update_bars();
            }
            // Mouse moves arrive at the mouse's polling rate: only the latest one matters.
            let mut mouse_move = None;
            let mut hover = None;
            while let Ok(c) = rx.try_recv() {
                match c {
                    Cmd::Input(InputEvent::MouseMove(x, y)) => mouse_move = Some((x, y)),
                    Cmd::Input(InputEvent::Hover(x, y)) => hover = Some((x, y)),
                    other => {
                        if let Some(p) = mouse_move.take() {
                            self.on_mouse_move(p);
                        }
                        self.on_cmd(other);
                    }
                }
            }
            if let Some(p) = mouse_move {
                self.on_mouse_move(p);
            }
            if let Some(p) = hover {
                self.on_hover(p);
            }
            self.check_hover_pending();
            self.check_config();
            self.check_monitors();
            if self.exit {
                break;
            }
            self.tick_border_fades();
            // The overview follows the workspaces (windows opened, closed, moved meanwhile).
            if let Some(m) = overview::monitor() {
                match self.overview_model(m) {
                    Some(model) => overview::update(model),
                    None => overview::hide_now(),
                }
            }
            let overview_moving = overview::frame();
            if self.anim.active() {
                self.anim.frame();
                if !self.anim.active() {
                    self.on_anim_end();
                }
            } else if !self.border_fades.is_empty() || overview_moving {
                compositor::wait_vblank();
            }
            self.check_min_sizes();
            self.check_closing();
            self.check_candidates();
            self.check_pending_tabs();
            self.check_raises();
        }
    }

    /// Animation over: note the tiled windows that are larger than their slot (an application
    /// refusing to be that small: Teams, Outlook, Settings...). Confirmed a moment later (a slow
    /// application may still be resizing), they become their minimum and the layout adapts.
    fn on_anim_end(&mut self) {
        const SLACK: i32 = 2;
        let confirm = Instant::now() + Duration::from_millis(300);
        let fullscreen: HashSet<u64> = self
            .wm
            .workspaces
            .values()
            .filter_map(|ws| ws.fullscreen.map(|f| f.0))
            .collect();
        let ids: Vec<u64> = self
            .wm
            .windows
            .iter()
            .filter(|(_, s)| !s.floating && !s.minimized)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            let w = Win::from_id(id);
            let Some(t) = self.wm.last_rect(id) else { continue };
            if fullscreen.contains(&id) || self.drag.is_some_and(|d| d.win == w) || !w.exists() {
                continue;
            }
            let f = w.frame_rect();
            if f.w > t.w + SLACK || f.h > t.h + SLACK {
                self.min_checks.retain(|c| c.0 != w);
                self.min_checks.push((w, f, confirm));
            }
        }
        unsafe {
            if !self.min_checks.is_empty() && self.min_timer == 0 {
                // Wake the loop for the confirmation.
                self.min_timer = SetTimer(None, 0, 100, None);
            }
        }
    }

    fn check_min_sizes(&mut self) {
        if self.min_checks.is_empty() {
            return;
        }
        const SLACK: i32 = 2;
        let now = Instant::now();
        let due: Vec<(Win, Rect, Instant)> = self.min_checks.iter().filter(|c| c.2 <= now).copied().collect();
        self.min_checks.retain(|c| c.2 > now);
        let mut changed = false;
        for (w, seen, _) in due {
            let id = w.id();
            // Not while anything moves; a hung application has not refused anything.
            if self.anim.active()
                || self.drag.is_some()
                || !w.exists()
                || unsafe { IsHungAppWindow(w.hwnd()) }.as_bool()
            {
                continue;
            }
            let (Some(t), f) = (self.wm.last_rect(id), w.frame_rect()) else {
                continue;
            };
            if f != seen {
                continue;
            }
            let mw = if f.w > t.w + SLACK { f.w } else { 0 };
            let mh = if f.h > t.h + SLACK { f.h } else { 0 };
            if (mw > 0 || mh > 0) && self.wm.note_min_size(id, mw, mh) {
                debug!("min size {:?} '{}': {mw}x{mh} (slot {}x{})", w, w.title(), t.w, t.h);
                changed = true;
            }
        }
        if self.min_checks.is_empty() && self.min_timer != 0 {
            unsafe {
                let _ = KillTimer(None, self.min_timer);
            }
            self.min_timer = 0;
        }
        if changed {
            self.apply(true);
        }
    }

    /// Give taskbar buttons back once the window sits on a monitor (and the animation is over),
    /// so the button lands on that monitor's taskbar.
    fn check_pending_tabs(&mut self) {
        if self.pending_tabs.is_empty() {
            return;
        }
        let mons: Vec<Rect> = self.mons.iter().map(|m| m.rect).collect();
        let anim = self.anim.active();
        self.pending_tabs.retain(|(w, since)| {
            if !w.exists() {
                recovery::tab_shown(*w);
                return false;
            }
            let r = w.window_rect();
            let on_screen = mons.iter().any(|m| m.contains(r.center().0, r.center().1));
            let waited = since.elapsed();
            if (on_screen && !anim && waited >= Duration::from_millis(60)) || waited >= Duration::from_secs(3) {
                taskbar::show_tab(*w);
                recovery::tab_shown(*w);
                return false;
            }
            true
        });
        unsafe {
            if self.pending_tabs.is_empty() {
                if self.tabs_timer != 0 {
                    let _ = KillTimer(None, self.tabs_timer);
                    self.tabs_timer = 0;
                }
            } else if self.tabs_timer == 0 {
                // Keep the loop ticking until they are all back.
                self.tabs_timer = SetTimer(None, 0, 50, None);
            }
        }
    }

    /// Windows whose close animation ran but which are still there (e.g. "save changes?"):
    /// manage them again.
    fn check_closing(&mut self) {
        if self.closing.is_empty() || self.anim.active() {
            return;
        }
        let survivors: Vec<Win> = self.closing.drain().filter(|w| w.exists() && w.is_visible()).collect();
        for w in survivors {
            if self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                let fx = self.wm.on_focus(w.id());
                self.handle(Effects { relayout: true, ..fx });
            }
        }
    }

    fn on_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Action(a) => self.dispatch(a, None),
            Cmd::Input(InputEvent::Action(a, at)) => self.dispatch(a, at),
            Cmd::Input(InputEvent::MouseDown(act, x, y)) => self.on_mouse_down(act, x, y),
            Cmd::Input(InputEvent::MouseMove(x, y)) => self.on_mouse_move((x, y)),
            Cmd::Input(InputEvent::MouseUp(x, y)) => self.on_mouse_up((x, y)),
            Cmd::Input(InputEvent::Click(a, x, y)) => self.on_click(a, x, y),
            Cmd::Input(InputEvent::Hover(x, y)) => self.on_hover((x, y)),
            Cmd::Input(InputEvent::CloseRequest(h)) => {
                let id = Win(h).id();
                if self.wm.is_managed(id) {
                    debug!("animated close of {:?} (title-bar X / Alt+F4)", Win(h));
                    self.handle(Effects {
                        close: Some(id),
                        ..Default::default()
                    });
                } else {
                    win::close_window(Win(h));
                }
            }
            Cmd::Input(InputEvent::VolumeKey) => bar::refresh_soon(),
            Cmd::Quit => self.exit = true,
            Cmd::Ipc(r) => {
                let answer = self.ipc_answer(&r.text);
                let _ = r.reply.send(answer);
            }
            Cmd::SimMonitors(keep) => {
                let mons = match keep {
                    Some(k) => {
                        self.sim_monitors = true;
                        k.iter().filter_map(|i| self.all_mons.get(*i).cloned()).collect()
                    }
                    None => {
                        self.sim_monitors = false;
                        monitor::enumerate()
                    }
                };
                self.apply_monitors(mons);
            }
            Cmd::SimDragStart(i) => {
                if let Some(w) = self.test_window(i) {
                    self.on_event(EVENT_SYSTEM_MOVESIZESTART, w);
                }
            }
            Cmd::SimDragEnd(i, x, y) => {
                if let Some(w) = self.test_window(i) {
                    self.on_drag_end(w, (x, y));
                }
            }
        }
    }

    /// Run a dispatcher. Mouse-triggered binds act on the monitor under the cursor.
    fn dispatch(&mut self, a: Action, at: Option<(i32, i32)>) {
        if a == Action::ToggleClassic {
            self.toggle_classic();
            return;
        }
        if self.classic {
            // Classic Windows: Wixen-Shell acts on nothing but leaving it (and exiting).
            if a == Action::Exit {
                self.exit = true;
            }
            debug!("classic Windows mode: {a:?} ignored");
            return;
        }
        if let Action::Launcher(text) = a {
            overview::hide_now();
            self.open_launcher(text);
            return;
        }
        if a == Action::Overview {
            self.open_overview();
            return;
        }
        if a == Action::ToggleTaskbar {
            taskbar::toggle_peek();
            return;
        }
        if a == Action::Minimize {
            // Windows reports it back (EVENT_SYSTEM_MINIMIZESTART), which updates the layout.
            if let Some(f) = self.wm.focused {
                win::minimize_window(Win::from_id(f));
            }
            return;
        }
        let mut fx = Effects::default();
        if let Some((x, y)) = at {
            fx.merge(self.wm.focus_monitor_at(x, y));
        }
        fx.merge(self.wm.dispatch(&a));
        debug!("dispatch {a:?} -> {fx:?}");
        let before = self.wm.focused;
        self.handle(fx);
        // Keyboard binds (not the mouse wheel) that moved the focus bring the cursor along.
        if at.is_none() && self.wm.focused != before {
            if let Some(f) = self.wm.focused {
                self.warp_cursor_to(f);
            }
        }
        debug!("{}", self.summary());
    }

    fn on_event(&mut self, ev: u32, w: Win) {
        if self.classic {
            return;
        }
        let before = self.wm.monitors.iter().map(|m| m.active_ws).collect::<Vec<_>>();
        self.on_event_inner(ev, w);
        if before != self.wm.monitors.iter().map(|m| m.active_ws).collect::<Vec<_>>() {
            debug!(
                "event {ev:#x} on {:?} '{}' switched workspace -> {}",
                w,
                w.title(),
                self.summary()
            );
        }
    }

    fn on_event_inner(&mut self, ev: u32, w: Win) {
        let id = w.id();
        let managed = self.wm.is_managed(id);
        // wixen:hide_taskbar: Explorer shows its taskbar again now and then.
        if self.cfg.hide_taskbar && !managed && !self.only_test {
            if ev == EVENT_OBJECT_SHOW && taskbar::is_taskbar_class(&w.class()) {
                taskbar::on_taskbar_shown(w.hwnd());
                return;
            }
            if ev == EVENT_SYSTEM_FOREGROUND {
                taskbar::on_foreground(&w.class());
            }
        }
        match ev {
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => {
                if !managed && ev == EVENT_OBJECT_SHOW {
                    self.preplace_cloaked(w);
                }
                if !managed && self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                    self.preplaced.remove(&w);
                    self.opening.insert(w);
                    let mut fx = Effects {
                        relayout: true,
                        ..Default::default()
                    };
                    if !self.silent_new.contains(&w) {
                        fx.merge(self.wm.on_focus(id));
                    }
                    self.handle(fx);
                } else if !managed {
                    self.consider_later(w);
                }
            }
            EVENT_OBJECT_DESTROY => {
                self.preplaced.remove(&w);
                self.candidates.remove(&w);
                if self.drag.is_some_and(|d| d.win == w) {
                    self.drop_preview.hide();
                    self.drag = None;
                    self.anim.live = None;
                    self.anim.live_from = None;
                }
                if managed {
                    let fx = self.remove_managed(id);
                    self.parked.remove(&w);
                    recovery::unpark(w);
                    recovery::tab_shown(w);
                    self.handle(fx);
                }
            }
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                // Windows hides / cloaks some apps when they are minimized (UWP / XAML: Settings,
                // Terminal, Explorer...): they still exist and stay on their workspace.
                let minimized = w.is_minimized() || self.wm.windows.get(&id).is_some_and(|s| s.minimized);
                if managed && !minimized && (!self.parked.contains_key(&w) && !w.is_visible() || w.is_cloaked()) {
                    let fx = self.remove_managed(id);
                    self.handle(fx);
                }
            }
            EVENT_SYSTEM_MINIMIZESTART if managed => {
                debug!("minimize {:?} '{}'", w, w.title());
                let fx = self.wm.set_minimized(id, true);
                self.handle(fx);
            }
            EVENT_SYSTEM_MINIMIZEEND if managed => {
                debug!("restore {:?} '{}'", w, w.title());
                let fx = self.wm.set_minimized(id, false);
                self.handle(fx);
            }
            EVENT_SYSTEM_FOREGROUND => {
                // Activation is asynchronous: an always-on-top window may just have jumped above us.
                if self.anim.active() {
                    self.anim.raise();
                }
                let hidden_ws = self.wm.windows.get(&id).is_some_and(|s| !self.wm.is_ws_visible(s.ws));
                // Hyprland (misc:focus_on_activate = false): an application activating itself never
                // switches workspaces. Only the user's shell actions do: taskbar, Alt+Tab, Win+Tab,
                // notifications. This also covers Windows' own "activate the next window" after a
                // close, a minimize or a launcher (Flow Launcher...) hiding itself.
                let prev = self.last_fg.filter(|p| *p != w);
                let from_shell = prev.is_some_and(|p| is_shell_activator(&p.class()));
                if prev.is_some() {
                    debug!(
                        "foreground {:?} '{}' after {:?} [{}] shell={from_shell}",
                        w,
                        w.title(),
                        prev,
                        prev.map(|p| p.class()).unwrap_or_default()
                    );
                }
                self.last_fg = Some(w);
                // A window sent to another workspace by a `silent` rule activates itself on open.
                let was_silent = self.silent_new.remove(&w);
                let user_choice = !was_silent && (from_shell || self.cfg.focus_on_activate);
                // The last window of a monitor just closed: Windows activates one on another
                // monitor. With the mouse still on the emptied monitor, the focus stays there.
                let emptied = self
                    .emptied
                    .take()
                    .filter(|(_, t)| t.elapsed() < Duration::from_millis(1500));
                let elsewhere = emptied.filter(|(m, _)| {
                    let (x, y) = win::cursor_pos();
                    managed
                        && !user_choice
                        && self.win_monitor(w).is_some_and(|wm_| wm_ != *m)
                        && self.wm.monitors.get(*m).is_some_and(|mon| mon.full.contains(x, y))
                });
                if let Some((m, _)) = elsewhere {
                    debug!(
                        "ignoring activation of {:?} on another monitor: monitor {m} was just emptied",
                        w
                    );
                    self.wm.focused_monitor = m;
                    win::focus_desktop();
                } else if managed && hidden_ws && !user_choice {
                    // Stay on this workspace (even if it is empty) and give focus back to what is shown.
                    debug!("ignoring activation of hidden {:?} (not from the taskbar / Alt+Tab)", w);
                    // (Never a minimized window: focusing it would restore it.)
                    match self.wm.focused.filter(|f| {
                        self.wm
                            .windows
                            .get(f)
                            .is_some_and(|s| !s.minimized && self.wm.is_ws_visible(s.ws))
                    }) {
                        Some(f) => win::focus_window(Win::from_id(f)),
                        None => win::focus_desktop(),
                    }
                } else if managed {
                    let fx = self.wm.on_focus(id);
                    self.handle(fx);
                    // Windows / the app may finish raising the activated window after this event:
                    // put the floating windows back on top now and again a moment later.
                    self.raise_floating();
                    self.schedule_raise();
                } else if self.should_manage(w) && self.manage(w, AddPlace::Focused) {
                    self.preplaced.remove(&w);
                    self.opening.insert(w);
                    let mut fx = self.wm.on_focus(id);
                    fx.relayout = true;
                    self.handle(fx);
                } else {
                    self.preplace_cloaked(w);
                    self.consider_later(w);
                }
            }
            EVENT_SYSTEM_MOVESIZESTART if managed && self.drag.is_none() => {
                let f = w.frame_rect();
                self.drag = Some(Drag {
                    win: w,
                    start: f,
                    last: f,
                    mode: DragMode::Pending,
                    by_bind: false,
                    grab: (0, 0),
                    edges: (0, 0),
                });
            }
            EVENT_SYSTEM_MOVESIZEEND if managed => {
                self.on_drag_end(w, win::cursor_pos());
            }
            EVENT_OBJECT_LOCATIONCHANGE if self.drag.is_some_and(|d| d.win == w && !d.by_bind) => {
                self.on_drag_motion(w);
            }
            EVENT_OBJECT_LOCATIONCHANGE if managed && self.drag.is_none() && w.is_maximized() => {
                // No "maximize" in a tiler: turn it into Hyprland's fullscreen 1.
                unsafe {
                    let _ = ShowWindow(w.hwnd(), SW_RESTORE);
                }
                self.wm.on_focus(id);
                let fx = self.wm.dispatch(&Action::Fullscreen(1));
                self.handle(fx);
            }
            _ => {}
        }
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

    /// Show where the tiled window being moved would land if released at (x, y) now.
    fn update_drop_preview(&mut self, (x, y): (i32, i32)) {
        let Some(d) = self.drag.filter(|d| d.mode == DragMode::Move) else {
            self.drop_preview.hide();
            return;
        };
        match self.wm.drop_preview(d.win.id(), x, y) {
            Some(r) => {
                let rgb = self.cfg.active_border.unwrap_or(self.cfg.bar.accent);
                self.drop_preview.show(r, d.win, rgb);
            }
            None => self.drop_preview.hide(),
        }
    }

    /// The dragged window moved or changed size (window's own title bar / border drag).
    fn on_drag_motion(&mut self, w: Win) {
        let Some(mut d) = self.drag else { return };
        let id = w.id();
        let cur = w.frame_rect();
        let floating = self.is_floating(w);
        if d.mode == DragMode::Pending {
            let resized = (cur.w - d.start.w).abs() > 1 || (cur.h - d.start.h).abs() > 1;
            let moved = cur.x != d.start.x || cur.y != d.start.y;
            if resized {
                d.mode = DragMode::Resize;
            } else if moved {
                d.mode = DragMode::Move;
                if !floating {
                    // Lift it out: neighbours fill the hole while it follows the cursor.
                    self.drag = Some(d);
                    self.anim.live = Some(w);
                    let fx = self.wm.begin_move(id);
                    debug!("drag: lift {:?}", w);
                    self.handle(fx);
                    self.update_drop_preview(win::cursor_pos());
                    return;
                }
            }
        }
        if d.mode == DragMode::Move && !floating {
            self.update_drop_preview(win::cursor_pos());
        }
        if d.mode == DragMode::Resize && !floating && cur != d.last {
            // Live: dividers follow the border, neighbours resize immediately (no animation).
            self.wm.resize_tiled(id, d.last, cur);
            d.last = cur;
            self.drag = Some(d);
            // The window itself follows the OS resize loop: draw it at its real rect.
            self.anim.live = Some(w);
            self.live_layout();
            return;
        }
        self.drag = Some(d);
    }

    /// Live resize: the overlay shows the new layout immediately (no waiting for the apps); the
    /// real windows follow asynchronously, at most every 60 ms, and get their final rect on release.
    fn live_layout(&mut self) {
        let drag_win = self.drag.map(|d| d.win);
        let new_session = !self.anim.is_manual();
        if new_session {
            self.live_sent.clear();
            self.live_seen.clear();
        }
        let commit_due = self.last_live_commit.elapsed() >= Duration::from_millis(60);
        if commit_due {
            self.learn_live_refusals();
        }
        let targets: Vec<(Win, Rect)> = self
            .wm
            .placements()
            .into_iter()
            .filter_map(|(id, p)| match p {
                Placement::Visible(frame) => Some((Win::from_id(id), frame)),
                Placement::Hidden => None,
            })
            .filter(|(w, _)| w.exists())
            .collect();
        let frames: HashMap<Win, Rect> = targets.iter().copied().collect();
        let targets: Vec<(Win, Rect)> = targets.into_iter().map(|(w, f)| (w, w.window_rect_for(f))).collect();
        if new_session {
            // Only the monitor being resized gets the overlay.
            let mon = drag_win.and_then(|w| self.win_monitor(w));
            let wins: Vec<Win> = targets
                .iter()
                .map(|(w, _)| *w)
                .filter(|w| mon.is_none() || self.win_monitor(*w) == mon)
                .collect();
            self.anim.spec = self.cfg.move_anim;
            if let Err(e) = self.anim.manual_begin(&wins) {
                warn!("live resize overlay: {e:#}");
            }
        }
        // The OS-dragged window is drawn live by the animator: don't override its rect.
        let shown: Vec<(Win, Rect)> = targets
            .iter()
            .filter(|(w, _)| Some(*w) != self.anim.live)
            .copied()
            .collect();
        self.anim.manual_set(&shown);
        if commit_due {
            self.last_live_commit = Instant::now();
            for (w, _) in &shown {
                if let Some(f) = frames.get(w) {
                    self.live_sent.insert(*w, *f);
                }
            }
            let real: Vec<(Win, Rect)> = shown.into_iter().filter(|(w, r)| w.window_rect() != *r).collect();
            win::set_window_rects(&real, true);
        }
    }

    /// Live resize: a window larger than the frame it was sent refuses that size when it did
    /// take the new position (it handled the request), or kept the same size since the previous
    /// commit (a slow application would have changed meanwhile). Its minimum is learnt now, so
    /// the layout stops squeezing it instead of letting it spill over the next monitor until the
    /// button is released.
    fn learn_live_refusals(&mut self) {
        const SLACK: i32 = 2;
        let sent: Vec<(Win, Rect)> = self.live_sent.iter().map(|(w, r)| (*w, *r)).collect();
        for (w, t) in sent {
            if !w.exists() || unsafe { IsHungAppWindow(w.hwnd()) }.as_bool() {
                continue;
            }
            let f = w.frame_rect();
            let prev = self.live_seen.insert(w, f);
            if f.w <= t.w + SLACK && f.h <= t.h + SLACK {
                continue;
            }
            let handled = (f.x, f.y) == (t.x, t.y) && prev.is_some_and(|p| (p.x, p.y) != (f.x, f.y));
            let stuck = prev.is_some_and(|p| (p.w, p.h) == (f.w, f.h));
            if handled || stuck {
                let mw = if f.w > t.w + SLACK { f.w } else { 0 };
                let mh = if f.h > t.h + SLACK { f.h } else { 0 };
                if self.wm.note_min_size(w.id(), mw, mh) {
                    debug!(
                        "min size {:?} '{}': {mw}x{mh} (refused {}x{} while resizing)",
                        w,
                        w.title(),
                        t.w,
                        t.h
                    );
                }
            }
        }
    }

    /// End of a move/resize through the window's own title bar / border.
    fn on_drag_end(&mut self, w: Win, (x, y): (i32, i32)) {
        self.drop_preview.hide();
        self.anim.manual_end();
        let id = w.id();
        let d = match self.drag {
            Some(d) if d.win == w && !d.by_bind => d,
            _ => return,
        };
        self.drag = None;
        self.anim.live = None;
        self.anim.live_from = None;
        if w.is_maximized() {
            unsafe {
                let _ = ShowWindow(w.hwnd(), SW_RESTORE);
            }
        }
        let end = w.frame_rect();
        debug!(
            "drag end {:?} mode={:?} start={:?} end={end:?} cursor=({x},{y})",
            w, d.mode, d.start
        );
        let mut fx = if self.is_floating(w) {
            self.wm.drop_floating(id, end)
        } else {
            match d.mode {
                DragMode::Move => {
                    let cancelled = (end.x - d.start.x).abs() <= 2 && (end.y - d.start.y).abs() <= 2;
                    self.wm.end_move(id, x, y, cancelled)
                }
                DragMode::Resize => self.wm.resize_tiled(id, d.last, end),
                DragMode::Pending => Effects::default(),
            }
        };
        fx.relayout = true;
        self.handle(fx);
    }

    /// Topmost managed window under the cursor (ignores our own overlays).
    fn window_at(&self, x: i32, y: i32) -> Option<Win> {
        win::enum_windows()
            .into_iter()
            .find(|w| self.wm.is_managed(w.id()) && w.is_drawable() && w.frame_rect().contains(x, y))
    }

    /// Win + left/right button pressed (bindm movewindow / resizewindow).
    fn on_mouse_down(&mut self, act: MouseAction, x: i32, y: i32) {
        if self.drag.is_some() {
            return;
        }
        let Some(w) = self.window_at(x, y) else { return };
        let id = w.id();
        let f = w.frame_rect();
        win::focus_window(w);
        let mut fx = self.wm.on_focus(id);
        let (cx, cy) = f.center();
        let mut d = Drag {
            win: w,
            start: f,
            last: f,
            mode: DragMode::Move,
            by_bind: true,
            grab: (x, y),
            edges: (if x < cx { -1 } else { 1 }, if y < cy { -1 } else { 1 }),
        };
        match act {
            MouseAction::Move => {
                if !self.is_floating(w) {
                    // Shrink to drag_size (never larger than the window), keeping the cursor at the
                    // same relative spot, so it is easy to aim where to drop it.
                    let wk = self.mons.get(self.wm.monitor_at(f)).map(|m| m.work).unwrap_or(f);
                    let dw = self.cfg.drag_size.0.resolve(wk.w).clamp(MIN_W, f.w.max(MIN_W));
                    let dh = self.cfg.drag_size.1.resolve(wk.h).clamp(MIN_H, f.h.max(MIN_H));
                    let (rx, ry) = (
                        (x - f.x) as f64 / f.w.max(1) as f64,
                        (y - f.y) as f64 / f.h.max(1) as f64,
                    );
                    let small = Rect::new(x - (rx * dw as f64) as i32, y - (ry * dh as f64) as i32, dw, dh);
                    d.start = small;
                    d.last = small;
                    let (from, to) = (w.window_rect(), w.window_rect_for(small));
                    self.anim.spec = self.cfg.move_anim;
                    self.anim.live = Some(w);
                    self.anim.live_from = Some((from, Instant::now()));
                    let shrink = vec![Move::new(w, from, to)];
                    if let Err(e) = self
                        .anim
                        .start(shrink, &HashSet::new(), || win::set_window_rects(&[(w, to)], true))
                    {
                        warn!("animation failed: {e:#}");
                    }
                    self.drag = Some(d);
                    fx.merge(self.wm.begin_move(id));
                } else {
                    self.drag = Some(d);
                }
            }
            MouseAction::Resize => {
                d.mode = DragMode::Resize;
                self.drag = Some(d);
            }
        }
        debug!("bindm {act:?} on {:?} at ({x},{y})", w);
        self.handle(fx);
    }

    fn on_mouse_move(&mut self, (x, y): (i32, i32)) {
        let Some(mut d) = self.drag.filter(|d| d.by_bind) else {
            return;
        };
        let (w, id) = (d.win, d.win.id());
        let (dx, dy) = (x - d.grab.0, y - d.grab.1);
        let floating = self.is_floating(w);
        match d.mode {
            DragMode::Move => {
                let nf = d.start.translate(dx, dy);
                let wr = w.window_rect_for(nf);
                win::move_windows(&[(w, wr.x, wr.y)]);
                if floating {
                    self.wm.set_float_rect(id, nf);
                }
                d.last = nf;
                if !floating {
                    self.drag = Some(d);
                    self.update_drop_preview((x, y));
                    return;
                }
            }
            DragMode::Resize => {
                let s = d.start;
                let (mut l, mut t, mut r, mut b) = (s.x, s.y, s.right(), s.bottom());
                if d.edges.0 < 0 {
                    l = (l + dx).min(r - MIN_W);
                } else {
                    r = (r + dx).max(l + MIN_W);
                }
                if d.edges.1 < 0 {
                    t = (t + dy).min(b - MIN_H);
                } else {
                    b = (b + dy).max(t + MIN_H);
                }
                let nf = Rect::from_ltrb(l, t, r, b);
                if nf == d.last {
                    return;
                }
                if floating {
                    win::set_window_rects(&[(w, w.window_rect_for(nf))], true);
                    self.wm.set_float_rect(id, nf);
                    d.last = nf;
                } else {
                    // Tiled: move the dividers and relayout live (the window itself included).
                    self.wm.resize_tiled(id, d.last, nf);
                    d.last = nf;
                    self.drag = Some(d);
                    self.live_layout();
                    return;
                }
            }
            DragMode::Pending => {}
        }
        self.drag = Some(d);
    }

    fn on_mouse_up(&mut self, (x, y): (i32, i32)) {
        let Some(d) = self.drag.filter(|d| d.by_bind) else {
            return;
        };
        self.drag = None;
        self.drop_preview.hide();
        self.anim.manual_end();
        self.anim.live = None;
        self.anim.live_from = None;
        let (w, id) = (d.win, d.win.id());
        let mut fx = if self.is_floating(w) {
            self.wm.drop_floating(id, w.frame_rect())
        } else if d.mode == DragMode::Move {
            let cancelled = (x - d.grab.0).abs() <= 3 && (y - d.grab.1).abs() <= 3;
            self.wm.end_move(id, x, y, cancelled)
        } else {
            Effects::default()
        };
        debug!("bindm end {:?} mode={:?} at ({x},{y})", w, d.mode);
        fx.relayout = true;
        self.handle(fx);
    }

    /// `bindc` click at (x, y): the window under the cursor gets the focus, then the dispatcher
    /// runs. One acting on a window does nothing when there is none under the cursor.
    fn on_click(&mut self, a: Action, x: i32, y: i32) {
        // (Classic Windows mode: the hook leaves the mouse to Windows, no click comes here.)
        let target = self.hover_target(x, y);
        debug!("bindc {a:?} at ({x},{y}) on {target:?}");
        match target {
            Some(w) if self.wm.focused != Some(w.id()) => {
                win::focus_window(w);
                let fx = self.wm.on_focus(w.id());
                self.handle(fx);
            }
            Some(_) => {}
            None if a.acts_on_window() => return,
            None => {}
        }
        self.dispatch(a, Some((x, y)));
    }

    /// Topmost window under the cursor if it is a managed window on a shown workspace.
    /// Uses only z-order and rects (no messages sent, so a hung app cannot block us).
    fn hover_target(&self, x: i32, y: i32) -> Option<Win> {
        for w in win::enum_windows() {
            if self.overlays.contains(&w) || !w.is_visible() || w.is_minimized() || w.is_cloaked() {
                continue;
            }
            // Click-through windows (our banner, other apps' overlays) are not "under" the cursor.
            if w.ex_style().contains(WS_EX_TRANSPARENT) {
                continue;
            }
            let managed = self.wm.windows.get(&w.id());
            let r = if managed.is_some() {
                w.frame_rect()
            } else {
                w.window_rect()
            };
            if !r.contains(x, y) {
                continue;
            }
            // An unmanaged window on top (menu, taskbar, desktop, dialog) blocks.
            return managed.filter(|s| self.wm.is_ws_visible(s.ws)).map(|_| w);
        }
        None
    }

    /// Never steal the focus from menus, dialogs, the Start menu or a window being moved.
    fn may_steal_focus(&self) -> bool {
        let Some(fg) = win::foreground() else { return true };
        if self.wm.is_managed(fg.id()) || matches!(fg.class().as_str(), "Progman" | "WorkerW") {
            return Self::not_in_menu(fg);
        }
        if fg.owner().is_some() || win::is_shell_class(&fg.class()) && fg.class() != "Shell_TrayWnd" {
            return false;
        }
        Self::not_in_menu(fg)
    }

    fn not_in_menu(fg: Win) -> bool {
        let mut gi = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let tid = unsafe { GetWindowThreadProcessId(fg.hwnd(), None) };
        if unsafe { GetGUIThreadInfo(tid, &mut gi) }.is_err() {
            return true;
        }
        let busy = GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE | GUI_INMOVESIZE;
        (gi.flags & busy).0 == 0
    }

    /// Tell the input hook whether the cursor is over a managed window's close button.
    fn track_close_button(&self, x: i32, y: i32) {
        if !self.cfg.animate_system_close {
            return;
        }
        let hot = self.hover_target(x, y).filter(|w| {
            // Caption buttons live in the top-right corner: only ask the window there.
            let f = w.frame_rect();
            y < f.y + 80 && x > f.right() - 320 && win::is_close_button(*w, x, y)
        });
        if let Some(w) = hot {
            debug!("close button of {:?} under the cursor", w);
        }
        input::set_close_hot(hot.map(|w| (w.0, x, y)));
    }

    fn on_hover(&mut self, (x, y): (i32, i32)) {
        self.track_close_button(x, y);
        if !self.cfg.follow_mouse || self.drag.is_some() {
            return;
        }
        let Some(t) = self.hover_target(x, y) else {
            self.hover_pending = None;
            // Over an empty area: that monitor becomes the focused one anyway (Hyprland), so a
            // window opened now (launcher, Win+E...) lands where the mouse is.
            if let Some(m) = self.wm.monitors.iter().position(|m| m.full.contains(x, y)) {
                if m != self.wm.focused_monitor {
                    debug!("follow_mouse: focused monitor -> {m}");
                    self.wm.focused_monitor = m;
                }
            }
            return;
        };
        if self.wm.focused == Some(t.id()) && win::foreground() == Some(t) {
            self.hover_pending = None;
            return;
        }
        if self.cfg.follow_mouse_delay_ms == 0 {
            self.focus_hovered(t);
        } else if self.hover_pending.map(|p| p.0) != Some(t) {
            self.hover_pending = Some((t, Instant::now()));
            unsafe {
                if self.hover_timer != 0 {
                    let _ = KillTimer(None, self.hover_timer);
                }
                self.hover_timer = SetTimer(None, 0, self.cfg.follow_mouse_delay_ms, None);
            }
        }
    }

    fn check_hover_pending(&mut self) {
        let Some((t, since)) = self.hover_pending else { return };
        if since.elapsed() < Duration::from_millis(self.cfg.follow_mouse_delay_ms as u64) {
            return;
        }
        self.hover_pending = None;
        unsafe {
            if self.hover_timer != 0 {
                let _ = KillTimer(None, self.hover_timer);
                self.hover_timer = 0;
            }
        }
        // Still under the cursor?
        let (x, y) = win::cursor_pos();
        if self.hover_target(x, y) == Some(t) || self.only_test {
            self.focus_hovered(t);
        }
    }

    /// Hyprland's cursor warp (`cursor:no_warps = false`): focus moved by the keyboard to a window
    /// the cursor is not over → put the cursor at its centre, so focus-follows-mouse does not
    /// hand the focus straight back to the window under the cursor.
    fn warp_cursor_to(&self, id: u64) {
        if self.cfg.no_warps || self.only_test {
            return;
        }
        // Where the layout puts it (it may still be sliding in).
        let r = self.wm.last_rect(id).unwrap_or_else(|| Win::from_id(id).frame_rect());
        if r.is_empty() {
            return;
        }
        let (x, y) = win::cursor_pos();
        if r.contains(x, y) {
            return;
        }
        let (cx, cy) = r.center();
        debug!("cursor warp to {:?} ({cx}, {cy})", Win::from_id(id));
        unsafe {
            let _ = SetCursorPos(cx, cy);
        }
    }

    /// Forget a managed window (closed / hidden). When it was the last one shown on its monitor,
    /// remember that monitor for a moment: Windows then activates some window elsewhere, and
    /// the focus must stay on the (now empty) monitor under the mouse.
    fn remove_managed(&mut self, id: u64) -> Effects {
        let before = self
            .wm
            .windows
            .get(&id)
            .map(|s| s.ws)
            .filter(|ws| self.wm.is_ws_visible(*ws));
        let fx = self.wm.remove_window(id);
        if let Some(ws) = before {
            let empty = !self.wm.windows.values().any(|s| s.ws == ws && !s.minimized);
            if let Some(m) = self.wm.workspaces.get(&ws).map(|x| x.monitor) {
                if empty {
                    self.emptied = Some((m, Instant::now()));
                }
            }
        }
        fx
    }

    fn focus_hovered(&mut self, t: Win) {
        if self.drag.is_some() || !self.may_steal_focus() {
            return;
        }
        debug!("follow_mouse: focus {:?} '{}'", t, t.title());
        let fx = self.wm.on_focus(t.id());
        win::focus_window(t);
        self.handle(fx);
    }

    fn handle(&mut self, mut fx: Effects) {
        for cmd in fx.exec.drain(..) {
            exec(&cmd);
        }
        if let Some(c) = fx.close {
            let w = Win::from_id(c);
            let shown_ws = self
                .wm
                .windows
                .get(&c)
                .is_some_and(|s| self.wm.is_ws_visible(s.ws) && !s.minimized);
            if self.cfg.close_anim.enabled && shown_ws && w.is_visible() {
                // Pop out through the overlay, then WM_CLOSE (sent by the animator at the end);
                // the neighbours fill the space at the same time.
                let shown = self.anim.displayed(w).unwrap_or_else(|| w.window_rect());
                let to = shown.scale_center(popin_scale(&self.cfg.close_anim));
                let more = self.remove_managed(c);
                if fx.focus.is_none() {
                    fx.focus = more.focus;
                }
                fx.relayout = true;
                self.closing.insert(w);
                self.extra_moves.push(Move {
                    win: w,
                    from: shown,
                    to,
                    alpha: (255, 0),
                });
                self.anim.close_at_end.push(w);
            } else {
                win::close_window(w);
            }
        }
        if fx.exit {
            self.exit = true;
        }
        if fx.reload {
            self.load_config(false);
        }
        if let Some(f) = fx.focus {
            let more = self.wm.on_focus(f);
            fx.relayout |= more.relayout;
            fx.slides.extend(more.slides);
        }
        let switched = fx.slides.iter().any(|s| s.1 != 0);
        self.slides.append(&mut fx.slides);
        if fx.relayout {
            self.apply(true);
        }
        // On an empty workspace nothing is focused: don't leave the keyboard focus on a
        // now-hidden window (typing would go to it, and Windows would bring it back later).
        if switched && fx.focus.is_none() && self.wm.focused.is_none() {
            let fg_hidden = win::foreground().is_some_and(|f| {
                self.wm
                    .windows
                    .get(&f.id())
                    .is_some_and(|s| !self.wm.is_ws_visible(s.ws))
            });
            if fg_hidden {
                debug!("empty workspace: focus goes to the desktop");
                win::focus_desktop();
            }
        }
        // Focus after the relayout so the target is already on screen (unparked).
        if let Some(f) = fx.focus {
            win::focus_window(Win::from_id(f));
            if self.anim.active() {
                self.anim.raise();
            }
        }
        self.update_borders();
        if self.keys {
            input::set_managed(self.wm.windows.keys().map(|id| *id as isize).collect());
        }
        self.update_bars();
        self.raise_floating();
        overview::raise();
    }

    fn bar_states(&self) -> Vec<bar::BarState> {
        // Minimized windows Wixen-Shell does not manage (minimized before it started): on the main
        // monitor's bar, whatever its workspace.
        let unmanaged: Vec<(u64, String)> = win::enum_windows()
            .into_iter()
            .filter(|w| !self.only_test && !self.wm.is_managed(w.id()) && w.is_minimized() && w.is_app_window())
            .map(|w| (w.id(), w.exe_path()))
            .collect();
        let primary = self.mons.iter().position(|m| m.primary).unwrap_or(0);
        self.wm
            .monitors
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let ws = self.wm.workspaces.get(&m.active_ws);
                let title = self
                    .wm
                    .focused
                    .filter(|f| self.wm.windows.get(f).is_some_and(|s| s.ws == m.active_ws))
                    .map(|f| Win::from_id(f).title())
                    .unwrap_or_default();
                bar::BarState {
                    workspaces: m
                        .channel
                        .iter()
                        .map(|id| (*id == m.active_ws, self.wm.windows.values().any(|s| s.ws == *id)))
                        .collect(),
                    title,
                    focused: self.wm.focused_monitor == i,
                    fullscreen: ws
                        .and_then(|w| w.fullscreen)
                        .is_some_and(|(_, mode)| mode == FullscreenMode::Full),
                    primary: i == primary,
                    minimized: {
                        // The shown workspace's minimized windows, in a stable order.
                        let mut v: Vec<(u64, String)> = self
                            .wm
                            .windows
                            .iter()
                            .filter(|(_, s)| s.minimized && s.ws == m.active_ws)
                            .map(|(id, _)| (*id, Win::from_id(*id).exe_path()))
                            .collect();
                        v.sort_by_key(|x| x.0);
                        if i == primary {
                            v.extend(unmanaged.iter().cloned());
                        }
                        v
                    },
                }
            })
            .collect()
    }

    fn update_bars(&mut self) {
        if self.bars_allowed && self.cfg.bar.enabled {
            self.bars.update(&self.bar_states());
            self.last_bar_refresh = Instant::now();
        }
    }

    fn win_monitor(&self, w: Win) -> Option<usize> {
        let ws = self.wm.windows.get(&w.id())?.ws;
        Some(self.wm.workspaces.get(&ws)?.monitor)
    }

    /// Offset by which a workspace slides out (the incoming one comes from the opposite side).
    fn slide_offset(&self, mon: usize, dir: i32) -> Option<(i32, i32)> {
        let wk = self.mons.get(mon)?.work;
        match self.cfg.ws_style {
            WsAnimStyle::SlideVert => Some((0, -dir * wk.h)),
            WsAnimStyle::Slide => Some((-dir * wk.w, 0)),
            WsAnimStyle::None => None,
        }
    }

    /// Bring the real windows (and the overlay animation) in line with the WM state.
    fn apply(&mut self, animate: bool) {
        // Under the overview the real windows just go to their place: it shows them meanwhile.
        let animate = animate && !overview::is_open();
        let slides = std::mem::take(&mut self.slides);
        let slide_of = |mon: Option<usize>| -> Option<i32> {
            let m = mon?;
            slides.iter().rev().find(|s| s.0 == m).map(|s| s.1).filter(|d| *d != 0)
        };
        let mut moves = std::mem::take(&mut self.extra_moves);
        let has_close = !moves.is_empty();
        let mut has_open = false;
        let mut hidden = HashSet::new();
        let mut parks = Vec::new();
        for (id, p) in self.wm.placements() {
            let w = Win::from_id(id);
            if !w.exists() {
                continue;
            }
            match p {
                Placement::Visible(frame) => {
                    if recovery::has_hidden_tab(w) && !self.pending_tabs.iter().any(|p| p.0 == w) {
                        // Not now: the taskbar puts a new button on the monitor where the window is,
                        // and it is still parked off-screen. Once it is back on its monitor.
                        self.pending_tabs.push((w, Instant::now()));
                    }
                    // Never fight the user's mouse on the window being dragged.
                    if self.drag.is_some_and(|d| {
                        d.win == w && (d.mode == DragMode::Move || (d.mode == DragMode::Resize && !d.by_bind))
                    }) {
                        continue;
                    }
                    let to = w.window_rect_for(frame);
                    let was_parked = self.parked.remove(&w).is_some();
                    if was_parked {
                        recovery::unpark(w);
                    }
                    let real = w.window_rect();
                    let shown = self.anim.displayed(w).unwrap_or(real);
                    if !was_parked && real == to && shown == to {
                        continue;
                    }
                    if self.opening.remove(&w) {
                        // New window: pop in at its slot (or appear there directly).
                        has_open = true;
                        if self.cfg.open_anim.enabled {
                            let from = to.scale_center(popin_scale(&self.cfg.open_anim));
                            moves.push(Move {
                                win: w,
                                from,
                                to,
                                alpha: (0, 255),
                            });
                        } else {
                            moves.push(Move::new(w, to, to));
                        }
                        continue;
                    }
                    let from = if was_parked {
                        // Incoming workspace slides in from the opposite side.
                        let mon = self.win_monitor(w);
                        match slide_of(mon).and_then(|d| self.slide_offset(mon.unwrap(), d)) {
                            Some((ox, oy)) => to.translate(-ox, -oy),
                            None => to,
                        }
                    } else {
                        shown
                    };
                    moves.push(Move::new(w, from, to));
                }
                Placement::Hidden => {
                    if let std::collections::hash_map::Entry::Vacant(e) = self.parked.entry(w) {
                        let r = w.window_rect();
                        e.insert(r);
                        recovery::park(w, r);
                        hidden.insert(w);
                        if self.cfg.taskbar_per_workspace {
                            taskbar::hide_tab(w);
                            recovery::tab_hidden(w);
                        }
                        parks.push((w, self.park_x, r.y));
                        let mon = self.win_monitor(w);
                        if let Some((ox, oy)) = slide_of(mon).and_then(|d| self.slide_offset(mon.unwrap(), d)) {
                            let shown = self.anim.displayed(w).unwrap_or(r);
                            moves.push(Move::new(w, shown, shown.translate(ox, oy)));
                        }
                    }
                }
            }
        }
        // Minimized windows are not parked, but their taskbar button follows their workspace too.
        if self.cfg.taskbar_per_workspace {
            let minimized: Vec<(Win, bool)> = self
                .wm
                .windows
                .iter()
                .filter(|(_, s)| s.minimized)
                .map(|(id, s)| (Win::from_id(*id), self.wm.is_ws_visible(s.ws)))
                .collect();
            for (w, shown) in minimized {
                let hidden_tab = recovery::has_hidden_tab(w);
                if !shown && !hidden_tab {
                    taskbar::hide_tab(w);
                    recovery::tab_hidden(w);
                } else if shown && hidden_tab {
                    // Minimized: no position to wait for, give it back now.
                    taskbar::show_tab(w);
                    recovery::tab_shown(w);
                }
            }
        }
        if moves.is_empty() && parks.is_empty() {
            self.refresh_dims();
            return;
        }
        let real: Vec<(Win, Rect)> = moves
            .iter()
            .filter(|m| !hidden.contains(&m.win) && !self.closing.contains(&m.win))
            .map(|m| (m.win, m.to))
            .collect();
        // Workspace switches use `workspaces`, closes `windowsOut`, opens `windowsIn`,
        // everything else `windowsMove`.
        self.anim.spec = if slides.iter().any(|s| s.1 != 0) {
            self.cfg.ws_anim
        } else if has_close {
            self.cfg.close_anim
        } else if has_open {
            self.cfg.open_anim
        } else {
            self.cfg.move_anim
        };
        // Dimming as it will be after this change (drawn by the overlay during the animation).
        self.refresh_dims();
        let commit = || {
            win::set_window_rects(&real, true);
            win::move_windows(&parks);
        };
        if animate && self.anim.spec.enabled {
            if let Err(e) = self.anim.start(moves, &hidden, commit) {
                warn!("animation failed: {e:#}");
            }
        } else {
            commit();
            for w in self.anim.close_at_end.drain(..) {
                win::close_window(w);
            }
        }
        self.raise_floating();
        if self.drag.is_some() {
            // Again a moment later: activations of the windows shown finish asynchronously.
            self.raise_held();
            self.schedule_raise();
        }
        self.refresh_dims();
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

/// Human-readable wxm output: one `key: value` block per object.
fn text_format(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Array(items) => items.iter().map(text_format).collect::<Vec<_>>().join("\n\n"),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| match v {
                Value::String(s) => format!("{k}: {s}"),
                Value::Null => format!("{k}: -"),
                Value::Object(o) if o.contains_key("id") => {
                    let name = o.get("name").and_then(|n| n.as_str()).unwrap_or("-");
                    format!("{k}: {} ({name})", o["id"])
                }
                other => format!("{k}: {other}"),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

/// Scale factor of a `popin N%` animation style (default 80 %).
fn popin_scale(spec: &AnimSpec) -> f64 {
    match spec.style {
        AnimStyle::Popin(p) => p.clamp(0.05, 1.0),
        _ => 0.8,
    }
}

/// Start a program as administrator (UAC prompt unless Wixen-Shell is elevated).
fn shell_runas(file: &str, params: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    let (f, p) = (
        file.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>(),
        params.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>(),
    );
    let r = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("runas"),
            windows::core::PCWSTR(f.as_ptr()),
            windows::core::PCWSTR(p.as_ptr()),
            None,
            if file.eq_ignore_ascii_case("cmd.exe") {
                SW_HIDE
            } else {
                SW_SHOWNORMAL
            },
        )
    };
    if (r.0 as isize) <= 32 {
        warn!("launcher: cannot start '{file}' as administrator ({})", r.0 as isize);
    }
}

/// Run a command (never elevated, even when Wixen-Shell is).
fn exec(cmd: &str) {
    info!("exec {cmd}");
    if let Err(e) = autostart::launch(cmd) {
        warn!("exec '{cmd}' failed: {e:#}");
    }
}

fn find_test_window(i: usize) -> Option<Win> {
    let title: Vec<u16> = format!("wixen test {i}\0").encode_utf16().collect();
    let class: Vec<u16> = format!("{TEST_CLASS}\0").encode_utf16().collect();
    unsafe {
        FindWindowW(
            windows::core::PCWSTR(class.as_ptr()),
            windows::core::PCWSTR(title.as_ptr()),
        )
    }
    .ok()
    .map(Win::from_hwnd)
}

/// Test driver: `dispatcher arg; sleep MS; snap FILE.bmp; quit`, plus mouse simulation.
fn spawn_script(script: String, tx: Sender<Cmd>, wake: impl Fn() + Send + 'static, snap_area: Rect) {
    std::thread::spawn(move || {
        let send = |c: Cmd| {
            let _ = tx.send(c);
            wake();
        };
        std::thread::sleep(Duration::from_millis(800));
        for item in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let (head, rest) = item.split_once(' ').unwrap_or((item, ""));
            let words: Vec<&str> = rest.split_whitespace().collect();
            let a: Vec<i32> = words.iter().filter_map(|s| s.parse().ok()).collect();
            match head {
                "sleep" => std::thread::sleep(Duration::from_millis(rest.trim().parse().unwrap_or(500))),
                "snap" => {
                    let r = capture::screenshot_bmp(snap_area, std::path::Path::new(rest.trim()))
                        .with_context(|| format!("snap {rest}"));
                    match r {
                        Ok(()) => info!("snapshot {}", rest.trim()),
                        Err(e) => warn!("{e:#}"),
                    }
                }
                "closereq" if a.len() == 1 => {
                    info!("script: {item}");
                    if let Some(w) = find_test_window(a[0] as usize) {
                        send(Cmd::Input(InputEvent::CloseRequest(w.0)));
                    }
                }
                "zorder" => {
                    let order: Vec<String> = win::enum_windows()
                        .into_iter()
                        .filter(|w| w.class() == TEST_CLASS && w.is_visible())
                        .map(|w| w.title().replace("wixen test ", "t"))
                        .collect();
                    info!("z-order (top first): {}", order.join(" > "));
                }
                "fg" => info!("foreground: {:?}", win::foreground().map(|w| (w.class(), w.title()))),
                // Window a click at (x, y) would reach.
                "hit" if a.len() == 2 => {
                    let p = windows::Win32::Foundation::POINT { x: a[0], y: a[1] };
                    let w = Win::from_hwnd(unsafe { WindowFromPoint(p) });
                    let top = Win::from_hwnd(unsafe { GetAncestor(w.hwnd(), GA_ROOT) });
                    info!("hit ({}, {}): {} '{}'", a[0], a[1], top.class(), top.title());
                }
                // Real frames of the test windows (what the screen shows outside the overlay).
                "rects" => {
                    let r: Vec<String> = (0..16)
                        .filter_map(|i| find_test_window(i).map(|w| (i, w.frame_rect())))
                        .map(|(i, f)| format!("t{i}=[{}..{} x {}]", f.x, f.right(), f.w))
                        .collect();
                    info!("rects {}: {}", rest.trim(), r.join(" "));
                }
                "activate" if a.len() == 1 => {
                    info!("script: {item}");
                    if let Some(w) = find_test_window(a[0] as usize) {
                        win::focus_window(w);
                    }
                }
                // monitors all / monitors 0,1: simulate a monitor configuration.
                "monitors" => {
                    info!("script: {item}");
                    let keep = match rest.trim() {
                        "all" => None,
                        s => Some(s.split(',').filter_map(|i| i.trim().parse::<usize>().ok()).collect()),
                    };
                    send(Cmd::SimMonitors(keep));
                }
                "launcher" => {
                    info!("script: {item}");
                    testwin::launcher(rest.trim() != "hide");
                }
                "spawnwin" => {
                    info!("script: {item}");
                    testwin::spawn_one();
                }
                "quit" => {
                    send(Cmd::Quit);
                    return;
                }
                // Win+wheel at (x, y): `wheel X Y down|up`.
                "wheel" if a.len() == 2 => {
                    info!("script: {item}");
                    let d = if words.get(2) == Some(&"up") { -1 } else { 1 };
                    send(Cmd::Input(InputEvent::Action(
                        Action::Workspace(WsTarget::Relative(d)),
                        Some((a[0], a[1])),
                    )));
                }
                // bindm simulation: `mousedown move|resize X Y`, `mousemove X Y`, `mouseup X Y`.
                "mousedown" if a.len() == 2 => {
                    info!("script: {item}");
                    let act = if words.first() == Some(&"resize") {
                        MouseAction::Resize
                    } else {
                        MouseAction::Move
                    };
                    send(Cmd::Input(InputEvent::MouseDown(act, a[0], a[1])));
                }
                "mousemove" if a.len() == 2 => send(Cmd::Input(InputEvent::MouseMove(a[0], a[1]))),
                // bindc simulation: `click X Y dispatcher [arg]`.
                "click" if words.len() >= 3 => {
                    info!("script: {item}");
                    let (x, y) = (words[0].parse().unwrap_or(0), words[1].parse().unwrap_or(0));
                    match wixen_core::actions::parse(words[2], &words[3..].join(" ")) {
                        Ok(act) => send(Cmd::Input(InputEvent::Click(act, x, y))),
                        Err(e) => warn!("script: bad '{item}': {e}"),
                    }
                }
                "hover" if a.len() == 2 => {
                    info!("script: {item}");
                    send(Cmd::Input(InputEvent::Hover(a[0], a[1])));
                }
                "mouseup" if a.len() == 2 => {
                    info!("script: {item}");
                    send(Cmd::Input(InputEvent::MouseUp(a[0], a[1])));
                }
                // Title-bar drag simulation. `movewin`/`close` act on the window directly from this
                // thread, so the WM only learns about them through real WinEvents.
                "dragstart" | "dragend" | "movewin" | "shiftwin" | "growwin" | "close" => {
                    let Some(&i) = a.first() else {
                        warn!("script: bad '{item}'");
                        continue;
                    };
                    info!("script: {item}");
                    let tw = || find_test_window(i as usize);
                    match (head, a.len()) {
                        ("dragstart", _) => send(Cmd::SimDragStart(i as usize)),
                        ("dragend", 3) => send(Cmd::SimDragEnd(i as usize, a[1], a[2])),
                        ("movewin", 5) => {
                            if let Some(w) = tw() {
                                let to = w.window_rect_for(Rect::new(a[1], a[2], a[3], a[4]));
                                win::set_window_rects(&[(w, to)], false);
                            }
                        }
                        ("shiftwin", 3) => {
                            if let Some(w) = tw() {
                                let r = w.window_rect();
                                win::set_window_rects(&[(w, r.translate(a[1], a[2]))], false);
                            }
                        }
                        ("growwin", 3) => {
                            if let Some(w) = tw() {
                                let f = w.frame_rect();
                                let to = w.window_rect_for(Rect::new(f.x, f.y, f.w + a[1], f.h + a[2]));
                                win::set_window_rects(&[(w, to)], false);
                            }
                        }
                        ("close", _) => {
                            if let Some(w) = tw() {
                                win::close_window(w);
                            }
                        }
                        _ => warn!("script: bad '{item}'"),
                    }
                }
                _ => match actions::parse(head, rest) {
                    Ok(a) => {
                        info!("script: {item}");
                        send(Cmd::Action(a));
                    }
                    Err(e) => warn!("script: {e}"),
                },
            }
        }
    });
}
