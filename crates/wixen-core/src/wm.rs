//! Platform-independent window-manager state: monitors, workspaces, focus and dispatchers.
//! The platform layer feeds OS events in and applies the resulting `placements()`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::actions::{Action, MonTarget, WsTarget};
use crate::config::Overflow;
use crate::geom::{pick_neighbor, Direction, Rect};
use crate::layout::{Dwindle, Gaps, Mode, Ribbon, Shape, Spot, WinId, MASTER_RATIO};

pub type WsId = i32;

#[derive(Clone, Debug)]
pub struct MonitorState {
    /// Work area (monitor minus taskbar).
    pub work: Rect,
    pub full: Rect,
    pub active_ws: WsId,
    /// This monitor's own ordered list of workspaces (its "channel"). Never empty.
    pub channel: Vec<WsId>,
    /// Stable identity of the physical monitor (survives unplug / replug).
    pub key: String,
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: WsId,
    pub monitor: usize,
    /// Key of the monitor the workspace belongs to: it goes back there when that monitor returns.
    pub home: String,
    pub tree: Dwindle,
    pub floating: Vec<WinId>,
    /// The window covering the whole monitor (`fullscreen`).
    pub fullscreen: Option<WinId>,
    /// `focus` mode: one tile, the others minimized. None: another mode.
    pub focus: Option<FocusMode>,
    /// `floating` mode: no tile, `tree` only keeps the places to go back to.
    pub free: bool,
}

impl Workspace {
    pub fn mode(&self) -> Mode {
        match self.focus {
            _ if self.free => Mode::Floating,
            Some(_) => Mode::Focus,
            None => self.tiling(),
        }
    }

    /// Its mode, or the one its `focus` mode goes back to.
    fn tiling(&self) -> Mode {
        match self.tree.master {
            _ if self.tree.ribbon.is_some() => Mode::Scrolling,
            Some(_) => Mode::Master,
            None => Mode::Dwindle,
        }
    }
}

/// A workspace's `focus` mode.
#[derive(Clone, Debug)]
pub struct FocusMode {
    /// Its tiles kept minimized, the next one to come back (the tile gone) last.
    pub minimized: Vec<WinId>,
    /// The tiling as it was: back when the mode ends.
    pub saved: Dwindle,
}

#[derive(Clone, Debug)]
pub struct WindowState {
    pub ws: WsId,
    pub floating: bool,
    pub float_rect: Rect,
    pub minimized: bool,
    /// `pin`: a floating window shown on every workspace of its monitor (it follows the
    /// monitor's active workspace).
    pub pinned: bool,
    /// It was tiled and pinning floated it: unpinning tiles it again.
    pub pin_floated: bool,
    /// `center` rule: floating, it stays centered in its monitor's work area (moved, resized or
    /// sent elsewhere).
    pub centered: bool,
    /// Floating because its workspace has no room for it: tiled again once there is some.
    pub waiting: bool,
    /// Floating because its workspace is in `floating` mode: tiled again once out of it.
    pub freed: bool,
    /// That mode placed it already: `float_rect` is its frame there, even while it is tiled.
    pub arranged: bool,
    /// `focus` on a floating window: it takes the place of a tile alone on its workspace, still
    /// floating, until it is moved or resized. `float_rect` stays its frame before.
    pub zoomed: bool,
    /// When it was tiled, or began waiting for room (a counter): the last tile in is the first one out.
    arrived: u64,
}

impl WindowState {
    /// Out of the `floating` mode: a tile, to attach again.
    fn unfree(&mut self) {
        (self.floating, self.freed, self.zoomed) = (false, false, false);
    }

    /// Its frame, floating on a monitor of work area `work`.
    fn float_frame(&self, work: Rect, gaps: Gaps) -> Rect {
        if self.zoomed {
            work.shrink(gaps.outer)
        } else if self.centered {
            self.float_rect.centered_in(work)
        } else {
            self.float_rect
        }
    }
}

/// What `Wm::settle` (or the user) did with a window for lack of room, to tell the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub win: WinId,
    /// The workspace with no room (or with room again).
    pub ws: WsId,
    pub kind: NoticeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    /// Tiled in another place than the one it was going to.
    Elsewhere,
    /// Floating until there is room.
    Waiting,
    /// There was room again: tiled.
    Tiled,
    /// On a new workspace, right after `ws`.
    NewWorkspace,
    /// It was waiting for room: the user made it stay floating (`togglefloating`).
    Kept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Visible frame rect (without invisible borders).
    Visible(Rect),
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddPlace {
    /// Active workspace of the focused monitor (new windows).
    Focused,
    /// Active workspace of the monitor the rect is on (windows found at startup).
    ByRect,
    Ws(WsId),
    /// `index`-th workspace of `monitor`'s channel (appended if past the end), or its active
    /// workspace when `index` is None.
    Channel {
        monitor: usize,
        index: Option<i32>,
    },
}

/// A workspace change on a monitor, to animate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slide {
    pub monitor: usize,
    /// +1: moved forward in the monitor's channel, -1: backward, 0: no slide.
    pub direction: i32,
}

/// What the platform must do after an event or dispatcher.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub relayout: bool,
    pub focus: Option<WinId>,
    pub close: Option<WinId>,
    pub exec: Vec<String>,
    pub exit: bool,
    pub reload: bool,
    /// Workspace changes to animate.
    pub slides: Vec<Slide>,
    /// Rotation: the workspace that went around from the last monitor to the first, and the
    /// horizontal offset from its new place to a virtual one just past the last monitor (it
    /// leaves on that side and comes back in on the other).
    pub wrap: Option<(WsId, i32)>,
}

impl Effects {
    pub fn merge(&mut self, other: Effects) {
        // A workspace switch decides the focus, even "none" (an empty workspace).
        let switched = !other.slides.is_empty();
        self.slides.extend(other.slides);
        self.wrap = other.wrap.or(self.wrap);
        self.relayout |= other.relayout;
        if other.focus.is_some() || switched {
            self.focus = other.focus;
        }
        if other.close.is_some() {
            self.close = other.close;
        }
        self.exec.extend(other.exec);
        self.exit |= other.exit;
        self.reload |= other.reload;
    }
}

#[derive(Clone, Debug)]
pub struct Wm {
    pub monitors: Vec<MonitorState>,
    pub workspaces: BTreeMap<WsId, Workspace>,
    pub windows: HashMap<WinId, WindowState>,
    pub focused: Option<WinId>,
    pub focused_monitor: usize,
    pub gaps: Gaps,
    pub preserve_split: bool,
    pub split_width_multiplier: f64,
    /// `general:layout`: the mode of a new workspace.
    pub default_mode: Mode,
    /// `wixen:overflow`.
    pub overflow: Overflow,
    /// The tile last opened or restored, and whether it was restored: `overflow` is about it.
    /// Any other without room (moved, tiled by hand...) waits, floating.
    pub opened: Option<(WinId, bool)>,
    /// `savesnapshot`: the workspaces shown on the monitors, the focused monitor's first.
    pub snapshots: BTreeMap<u8, Vec<WsId>>,
    /// Focus history, most recent last.
    history: Vec<WinId>,
    prev_ws: Option<WsId>,
    last_rects: HashMap<WinId, Rect>,
    /// The columns the `scrolling` mode has out of the screen, and where beside it: they come in from
    /// there.
    pub scrolled: HashMap<WinId, Rect>,
    /// Smallest frame (w, h) each window accepted to be, learnt when it refused a smaller one:
    /// the layout gives it at least that much and takes the room from its neighbours.
    min_sizes: HashMap<WinId, (i32, i32)>,
    /// Workspaces whose tiles or their minimum sizes changed: `settle` checks they have room, as it
    /// does for those shown.
    recheck: BTreeSet<WsId>,
    /// Last `WindowState::arrived` given.
    arrivals: u64,
    notices: Vec<Notice>,
    /// Tiled window currently lifted out of its layout by a mouse move: (window, ws, tree before).
    lift: Option<(WinId, WsId, Dwindle)>,
    /// Floating window being moved with the mouse: like the lifted one, it goes along when its
    /// monitor shows another workspace, and keeps the focus.
    pub held: Option<WinId>,
    next_ws: WsId,
    /// Windows the `focus` mode minimized / restored (already so here), for the platform to
    /// carry out: `take_requests`.
    to_minimize: Vec<WinId>,
    to_restore: Vec<WinId>,
}

/// Result of resolving a workspace target on the focused monitor's channel.
enum Resolved {
    Ws(WsId),
    /// Append a new workspace at the end of the channel.
    New,
    /// Not allowed (butée, or leaving an empty workspace to create another one).
    Stay,
}

/// A monitor as the platform sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorArea {
    /// Stable identity (device path): a monitor plugged in again gets its workspaces back.
    pub key: String,
    /// Work area (without the taskbar and the bars).
    pub work: Rect,
    /// Whole monitor.
    pub full: Rect,
}

impl MonitorArea {
    pub fn new(key: impl Into<String>, work: Rect, full: Rect) -> Self {
        MonitorArea {
            key: key.into(),
            work,
            full,
        }
    }
}

impl Wm {
    pub fn new(monitors: &[MonitorArea], gaps: Gaps) -> Self {
        let mut wm = Wm {
            monitors: Vec::new(),
            workspaces: BTreeMap::new(),
            windows: HashMap::new(),
            focused: None,
            focused_monitor: 0,
            gaps,
            // The default config sets dwindle:preserve_split = true.
            preserve_split: true,
            split_width_multiplier: 1.0,
            default_mode: Mode::default(),
            overflow: Overflow::Float,
            opened: None,
            snapshots: BTreeMap::new(),
            history: Vec::new(),
            prev_ws: None,
            last_rects: HashMap::new(),
            scrolled: HashMap::new(),
            min_sizes: HashMap::new(),
            recheck: BTreeSet::new(),
            arrivals: 0,
            notices: Vec::new(),
            lift: None,
            held: None,
            next_ws: 1,
            to_minimize: Vec::new(),
            to_restore: Vec::new(),
        };
        for (i, monitor) in monitors.iter().enumerate() {
            wm.monitors.push(MonitorState {
                work: monitor.work,
                full: monitor.full,
                active_ws: 0,
                channel: Vec::new(),
                key: monitor.key.clone(),
            });
            let id = wm.create_ws(i);
            wm.monitors[i].active_ws = id;
        }
        wm
    }

    /// An empty tiling with the layout options.
    fn new_tree(&self) -> Dwindle {
        let mut tree = Dwindle::new();
        tree.preserve_split = self.preserve_split;
        tree.split_width_multiplier = self.split_width_multiplier;
        tree
    }

    /// Append a new workspace at the end of `monitor`'s channel.
    fn create_ws(&mut self, monitor: usize) -> WsId {
        let id = self.next_ws;
        self.next_ws += 1;
        let mut tree = self.new_tree();
        tree.master = (self.default_mode == Mode::Master).then_some(MASTER_RATIO);
        tree.ribbon = (self.default_mode == Mode::Scrolling).then(Ribbon::default);
        let focus = (self.default_mode == Mode::Focus).then(|| FocusMode {
            minimized: Vec::new(),
            saved: tree.clone(),
        });
        let home = self.monitors[monitor].key.clone();
        self.workspaces.insert(
            id,
            Workspace {
                id,
                monitor,
                home,
                tree,
                floating: Vec::new(),
                fullscreen: None,
                focus,
                free: self.default_mode == Mode::Floating,
            },
        );
        self.monitors[monitor].channel.push(id);
        id
    }

    /// A new workspace right after `ws` in its monitor's channel.
    fn create_ws_after(&mut self, ws: WsId) -> WsId {
        let m = self.workspaces[&ws].monitor;
        let id = self.create_ws(m);
        let channel = &mut self.monitors[m].channel;
        channel.pop();
        let i = channel.iter().position(|x| *x == ws).map_or(channel.len(), |i| i + 1);
        channel.insert(i, id);
        id
    }

    /// Apply dwindle options to every workspace (config reload).
    pub fn set_layout_options(&mut self, preserve_split: bool, split_width_multiplier: f64) {
        self.preserve_split = preserve_split;
        for ws in self.workspaces.values_mut() {
            ws.tree.preserve_split = preserve_split;
            ws.tree.split_width_multiplier = split_width_multiplier;
        }
        self.split_width_multiplier = split_width_multiplier;
    }

    /// Move workspace `ws` to monitor `to`, carrying its floating windows from work area `from_area`.
    fn retarget_ws(&mut self, ws: WsId, to: usize, from_area: Rect, to_area: Rect) {
        let Some(w) = self.workspaces.get_mut(&ws) else { return };
        w.monitor = to;
        // Minimized floating windows too (not in `floating`): restored, they come back in place.
        for s in self.windows.values_mut().filter(|s| s.ws == ws && s.floating) {
            let r = s.float_rect.translate(to_area.x - from_area.x, to_area.y - from_area.y);
            s.float_rect = fit_in(r, to_area);
        }
    }

    /// The monitors changed (hotplug, resolution, DPI, taskbar). `primary`: index in `new` that
    /// takes the workspaces of removed monitors. Workspaces go back to their home monitor when it
    /// returns.
    pub fn set_monitors(&mut self, new: &[MonitorArea], primary: usize) -> Effects {
        if new.is_empty() {
            return Effects::default();
        }
        let primary = primary.min(new.len() - 1);
        let old = std::mem::take(&mut self.monitors);
        let old_focused_key = old.get(self.focused_monitor).map(|m| m.key.clone());
        self.monitors = new
            .iter()
            .map(|monitor| MonitorState {
                work: monitor.work,
                full: monitor.full,
                active_ws: 0,
                channel: Vec::new(),
                key: monitor.key.clone(),
            })
            .collect();
        let mut orphans = Vec::new();
        for om in old {
            match self.monitors.iter().position(|m| m.key == om.key) {
                Some(ni) => {
                    let nw = self.monitors[ni].work;
                    for ws in &om.channel {
                        self.retarget_ws(*ws, ni, om.work, nw);
                    }
                    self.monitors[ni].channel = om.channel;
                    self.monitors[ni].active_ws = om.active_ws;
                }
                None => orphans.push(om),
            }
        }
        // Workspaces of removed monitors go (inactive) to the primary one.
        for om in orphans {
            let nw = self.monitors[primary].work;
            for ws in &om.channel {
                self.retarget_ws(*ws, primary, om.work, nw);
            }
            self.monitors[primary].channel.extend(om.channel);
        }
        // A monitor that came back gets its own workspaces back.
        for ni in 0..self.monitors.len() {
            let key = self.monitors[ni].key.clone();
            // (In their order.)
            let homed: Vec<WsId> = self
                .monitors
                .iter()
                .flat_map(|m| m.channel.iter().copied())
                .filter(|ws| self.workspaces[ws].home == key && self.workspaces[ws].monitor != ni)
                .collect();
            for ws in homed {
                let from = self.workspaces[&ws].monitor;
                self.monitors[from].channel.retain(|x| *x != ws);
                if self.monitors[from].active_ws == ws {
                    self.monitors[from].active_ws = 0;
                }
                let (fw, nw) = (self.monitors[from].work, self.monitors[ni].work);
                self.retarget_ws(ws, ni, fw, nw);
                self.monitors[ni].channel.push(ws);
            }
        }
        // Every monitor shows a workspace: for one that came back, the one it did, that of the window
        // focused last.
        for ni in 0..self.monitors.len() {
            if self.monitors[ni].channel.is_empty() {
                self.create_ws(ni);
            }
            let m = &mut self.monitors[ni];
            if !m.channel.contains(&m.active_ws) {
                let mut used = self.history.iter().rev().filter_map(|w| Some(self.windows.get(w)?.ws));
                m.active_ws = used.find(|ws| m.channel.contains(ws)).unwrap_or(m.channel[0]);
            }
        }
        // The pinned windows of a workspace no longer shown go to the one that is.
        let pinned: Vec<WinId> = self
            .windows
            .iter()
            .filter(|(_, s)| s.pinned && !self.is_ws_visible(s.ws))
            .map(|(w, _)| *w)
            .collect();
        for w in pinned {
            let m = self.workspaces[&self.windows[&w].ws].monitor;
            self.move_window_to_ws(w, self.monitors[m].active_ws);
        }
        self.focused_monitor = old_focused_key
            .and_then(|k| self.monitors.iter().position(|m| m.key == k))
            .unwrap_or(primary);
        if !self
            .focused
            .is_some_and(|f| self.windows.get(&f).is_some_and(|s| self.is_ws_visible(s.ws)))
        {
            self.focused = self.mru_on(self.current_ws(), false, None);
        }
        let ids: Vec<WsId> = self.workspaces.keys().copied().collect();
        for id in ids {
            self.gc_ws(id);
        }
        Effects {
            relayout: true,
            focus: self.focused,
            ..Default::default()
        }
    }

    fn is_ws_empty(&self, ws: WsId) -> bool {
        !self.windows.values().any(|s| s.ws == ws)
    }

    /// (monitor, 1-based position in that monitor's channel, channel length).
    pub fn ws_position(&self, ws: WsId) -> Option<(usize, usize, usize)> {
        let m = self.workspaces.get(&ws)?.monitor;
        let ch = &self.monitors[m].channel;
        Some((m, ch.iter().position(|x| *x == ws)? + 1, ch.len()))
    }

    pub fn current_ws(&self) -> WsId {
        self.monitors[self.focused_monitor].active_ws
    }

    pub fn is_ws_visible(&self, ws: WsId) -> bool {
        self.workspaces
            .get(&ws)
            .is_some_and(|w| self.monitors.get(w.monitor).is_some_and(|m| m.active_ws == ws))
    }

    pub fn is_managed(&self, w: WinId) -> bool {
        self.windows.contains_key(&w)
    }

    /// Managed, on the screen: neither hidden nor minimized.
    pub fn is_shown(&self, w: WinId) -> bool {
        self.windows.get(&w).is_some_and(|s| !s.minimized) && !self.is_hidden(w)
    }

    /// Managed, on a workspace not shown, or a column the `scrolling` mode has out of the screen.
    pub fn is_hidden(&self, w: WinId) -> bool {
        self.scrolled.contains_key(&w) || self.windows.get(&w).is_some_and(|s| !self.is_ws_visible(s.ws))
    }

    /// Monitor with the largest overlap with `r` (focused monitor if none).
    pub fn monitor_at(&self, r: Rect) -> usize {
        self.monitors
            .iter()
            .enumerate()
            .map(|(i, m)| (i, m.full.intersection(&r).area()))
            .filter(|(_, a)| *a > 0)
            .max_by_key(|(_, a)| *a)
            .map(|(i, _)| i)
            .unwrap_or(self.focused_monitor)
    }

    pub fn last_rect(&self, w: WinId) -> Option<Rect> {
        self.last_rects.get(&w).copied()
    }

    /// `w` refused to be smaller than `min_w` x `min_h` (its real frame stayed larger than asked;
    /// 0 = no minimum that way). Returns true if that is new: the layout must be recomputed.
    pub fn note_min_size(&mut self, w: WinId, min_w: i32, min_h: i32) -> bool {
        if !self.windows.contains_key(&w) {
            return false;
        }
        let cur = self.min_sizes.entry(w).or_insert((0, 0));
        let new = (cur.0.max(min_w), cur.1.max(min_h));
        let changed = new != *cur;
        *cur = new;
        if changed {
            self.recheck.insert(self.windows[&w].ws);
        }
        changed
    }

    /// `w` says it accepts no frame smaller than `min`: replaces what was known. Returns true if
    /// that is new.
    pub fn set_min_size(&mut self, w: WinId, min: (i32, i32)) -> bool {
        let Some(ws) = self.windows.get(&w).map(|s| s.ws) else {
            return false;
        };
        let changed = self.min_sizes.insert(w, min) != Some(min);
        if changed {
            self.recheck.insert(ws);
        }
        changed
    }

    /// The smallest frame `w` accepts, as far as known (0: no minimum that way).
    pub fn min_size(&self, w: WinId) -> Option<(i32, i32)> {
        self.min_sizes.get(&w).copied()
    }

    /// Most recently focused window on `ws`, optionally tiled only.
    pub fn mru_on(&self, ws: WsId, tiled_only: bool, except: Option<WinId>) -> Option<WinId> {
        self.history
            .iter()
            .rev()
            .copied()
            .filter(|w| Some(*w) != except)
            .find(|w| {
                self.windows
                    .get(w)
                    .is_some_and(|s| s.ws == ws && !s.minimized && (!tiled_only || !s.floating))
            })
            .or_else(|| {
                let wsr = self.workspaces.get(&ws)?;
                wsr.tree
                    .windows()
                    .into_iter()
                    .chain(if tiled_only { Vec::new() } else { wsr.floating.clone() })
                    .find(|w| Some(*w) != except)
            })
    }

    /// The one of `windows` focused last; the first one if none was.
    pub fn focused_last(&self, windows: &[WinId]) -> Option<WinId> {
        let last = self.history.iter().rev().find(|w| windows.contains(w));
        last.or(windows.first()).copied()
    }

    /// The mouse comes back on monitor `m`, the focus being on another one: the window that had it
    /// last there, if it floats.
    pub fn floating_back(&self, m: usize) -> Option<WinId> {
        let on = |w: WinId| Some(self.workspaces.get(&self.windows.get(&w)?.ws)?.monitor);
        if m == self.focused_monitor && self.focused.and_then(on) == Some(m) {
            return None;
        }
        self.mru_on(self.monitors.get(m)?.active_ws, false, None)
            .filter(|w| self.windows.get(w).is_some_and(|s| s.floating))
    }

    fn attach(&mut self, w: WinId) {
        self.attach_at(w, None);
    }

    /// `attach`, tiled by splitting the tile under `at` (the mouse) on the mouse's side, when it
    /// is a tile of the same workspace (else the focused window, else the most recent one). In
    /// `scrolling` mode, always after the focused one.
    fn attach_at(&mut self, w: WinId, at: Option<(i32, i32)>) {
        let Some(st) = self.windows.get(&w).cloned() else {
            return;
        };
        if st.minimized {
            return;
        }
        if !st.floating && self.workspaces.get(&st.ws).is_some_and(|x| x.free) {
            self.note_arrival(w);
            self.free(w);
            return;
        }
        let tile_here = |t: &WinId| *t != w && self.windows.get(t).is_some_and(|s| s.ws == st.ws && !s.floating);
        let ribbon = self.workspaces.get(&st.ws).is_some_and(|x| x.tree.ribbon.is_some());
        let at = at.filter(|_| !ribbon);
        let split = at
            .and_then(|(x, y)| self.ws_window_at(self.workspaces.get(&st.ws)?, x, y, false))
            .filter(tile_here);
        let at = at.filter(|_| split.is_some());
        let target = split.or_else(|| self.focused.filter(tile_here));
        let target = target.or_else(|| self.mru_on(st.ws, true, Some(w)));
        let Some(ws) = self.workspaces.get_mut(&st.ws) else {
            return;
        };
        if st.floating {
            if !ws.floating.contains(&w) {
                ws.floating.push(w);
            }
        } else {
            ws.tree.insert_toward(w, target, at);
            self.note_arrival(w);
            self.focus_take(w);
        }
    }

    /// `w` was just tiled, or begins waiting for room.
    fn note_arrival(&mut self, w: WinId) {
        self.arrivals += 1;
        if let Some(s) = self.windows.get_mut(&w) {
            s.arrived = self.arrivals;
            self.recheck.insert(s.ws);
        }
    }

    /// What `settle` did since the last call, to tell the user.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    fn notice(&mut self, win: WinId, ws: WsId, kind: NoticeKind) {
        self.notices.push(Notice { win, ws, kind });
    }

    /// Before placing the windows: on the workspaces shown, and where the tiles or their minimum
    /// sizes changed, the last tiles in that leave the others less than their minimum go elsewhere in
    /// the tiling, or out of it (`overflow`). Then the windows waiting for room are tiled where there
    /// is some. Nothing while a tile is held with the mouse: its place is not free.
    pub fn settle(&mut self) -> Effects {
        let mut fx = Effects::default();
        if self.lift.is_some() {
            return fx;
        }
        let recheck = std::mem::take(&mut self.recheck);
        let all: Vec<WsId> = self.workspaces.keys().copied().collect();
        for ws in all {
            // (`focus` mode: a single tile, `floating`: none. Their end checks the workspace again.)
            // (None: just emptied, its pinned windows gone to a new workspace shown.)
            if self.workspaces.get(&ws).is_none_or(|x| x.focus.is_some() || x.free) {
                continue;
            }
            // (Shown, its monitor may be another one. Hidden, its tiles keep their places until then.)
            if recheck.contains(&ws) || self.is_ws_visible(ws) {
                self.make_room(ws, &mut fx);
            }
            self.tile_waiting(ws);
        }
        fx
    }

    /// Insert `w` in the tiling of `ws`, at `spot` if it can, where every tile keeps its minimum
    /// (`Dwindle::insert_fitting`).
    fn tile_fitting(&mut self, w: WinId, ws: WsId, spot: Option<Spot>) -> Option<WinId> {
        let x = self.workspaces.get_mut(&ws)?;
        let work = self.monitors[x.monitor].work;
        x.tree
            .insert_fitting(w, spot, work, self.gaps, &min_of(&self.min_sizes))
    }

    fn make_room(&mut self, ws: WsId, fx: &mut Effects) {
        let mut out = Vec::new();
        while let Some(x) = self.workspaces.get_mut(&ws) {
            let work = self.monitors[x.monitor].work;
            if x.tree.fits(work, self.gaps, &min_of(&self.min_sizes)) {
                break;
            }
            let arrived = |w: &WinId| self.windows.get(w).map_or(0, |s| s.arrived);
            let Some(last) = x.tree.windows().into_iter().max_by_key(arrived) else {
                break;
            };
            out.push((last, x.tree.spot(last)));
            x.tree.remove(last);
        }
        for (w, spot) in out.into_iter().rev() {
            // (The window it was beside may be out too.)
            let spot = spot.filter(|s| self.workspaces[&ws].tree.contains(s.beside));
            match self.tile_fitting(w, ws, spot) {
                Some(t) if spot.is_some_and(|s| s.beside != t) => self.notice(w, ws, NoticeKind::Elsewhere),
                Some(_) => {}
                None => self.no_room(w, ws, fx),
            }
        }
    }

    /// `w`, just taken out of the tiling of `ws`, has no room there: on a new workspace after it
    /// (`overflow`, for a window opened or restored), or floating until there is room.
    fn no_room(&mut self, w: WinId, ws: WsId, fx: &mut Effects) {
        let opened = self.opened.take_if(|(o, _)| *o == w);
        let work = self.monitors[self.workspaces[&ws].monitor].work;
        let min = min_of(&self.min_sizes)(w);
        if let (Some((_, restored)), Overflow::Workspace) = (opened, self.overflow) {
            // (Larger than the screen, it has no room there either.)
            let alone = self.new_tree().insert_fitting(w, None, work, self.gaps, &|_| min);
            if alone.is_some() {
                let shown = self.is_ws_visible(ws);
                let new = self.create_ws_after(ws);
                self.windows.get_mut(&w).unwrap().ws = new;
                let old = self.workspaces.get_mut(&ws).unwrap();
                let fullscreen = old.fullscreen.take_if(|f| *f == w);
                let x = self.workspaces.get_mut(&new).unwrap();
                x.fullscreen = fullscreen;
                self.attach(w);
                self.notice(w, ws, NoticeKind::NewWorkspace);
                // The user follows it, unless it opened without the focus.
                if shown && (restored || self.focused == Some(w)) {
                    self.show_ws(new, fx);
                }
                return;
            }
        }
        // In the middle of the screen, with the size it opened with, or from the tile it had.
        let tile = self.last_rects.get(&w).filter(|_| opened.is_none());
        let r = tile.map_or(self.windows[&w].float_rect, |r| r.scale_center(0.85));
        let mut r = at_least(r, min).centered_in(work);
        // Not right over another one waiting there.
        let waiting: Vec<(i32, i32)> = self.workspaces[&ws]
            .floating
            .iter()
            .filter_map(|f| self.windows.get(f).filter(|s| s.waiting))
            .map(|s| s.float_rect.center())
            .collect();
        while waiting.contains(&r.center()) {
            r = r.translate(40, 40);
        }
        let s = self.windows.get_mut(&w).unwrap();
        s.float_rect = fit_in(r, work);
        s.floating = true;
        s.waiting = true;
        self.workspaces.get_mut(&ws).unwrap().floating.push(w);
        self.note_arrival(w);
        self.notice(w, ws, NoticeKind::Waiting);
    }

    /// The windows of `ws` waiting for room, the longest waiting first: tiled where there is some.
    fn tile_waiting(&mut self, ws: WsId) {
        let mut waiting: Vec<(u64, WinId)> = self.workspaces[&ws]
            .floating
            .iter()
            .filter_map(|w| self.windows.get(w).filter(|s| s.waiting).map(|s| (s.arrived, *w)))
            .collect();
        waiting.sort_unstable();
        for (_, w) in waiting {
            if self.tile_fitting(w, ws, None).is_none() {
                continue;
            }
            self.workspaces.get_mut(&ws).unwrap().floating.retain(|x| *x != w);
            let s = self.windows.get_mut(&w).unwrap();
            s.floating = false;
            s.waiting = false;
            s.zoomed = false;
            self.note_arrival(w);
            self.notice(w, ws, NoticeKind::Tiled);
        }
    }

    /// (Minimized, restored) windows the `focus` mode decided since the last call: the platform
    /// minimizes / restores them (their state here is already so).
    pub fn take_requests(&mut self) -> (Vec<WinId>, Vec<WinId>) {
        (
            std::mem::take(&mut self.to_minimize),
            std::mem::take(&mut self.to_restore),
        )
    }

    /// Tile `w` arrived on a workspace in `focus` mode (opened, moved, restored...): it takes the
    /// place, the other tiles are minimized.
    fn focus_take(&mut self, w: WinId) {
        let Some(ws) = self.windows.get(&w).map(|s| s.ws) else {
            return;
        };
        let Some(wsr) = self.workspaces.get_mut(&ws) else {
            return;
        };
        let Some(f) = wsr.focus.as_mut() else { return };
        f.minimized.retain(|x| *x != w);
        let others: Vec<WinId> = wsr.tree.windows().into_iter().filter(|t| *t != w).collect();
        f.minimized.extend(&others);
        for t in others {
            self.set_minimized(t, true);
            self.to_minimize.push(t);
        }
    }

    /// The tile of `ws` in `focus` mode went (closed, minimized, moved...): the last window the
    /// mode minimized comes back in its place, if there is one.
    fn focus_refill(&mut self, ws: WsId) {
        if !self
            .workspaces
            .get(&ws)
            .is_some_and(|x| x.tree.is_empty() && x.focus.is_some())
        {
            return;
        }
        while let Some(t) = self
            .workspaces
            .get_mut(&ws)
            .and_then(|x| x.focus.as_mut()?.minimized.pop())
        {
            if self.focus_restorable(t, ws) {
                self.set_minimized(t, false);
                self.to_restore.push(t);
                return;
            }
        }
    }

    /// Workspace `ws` places its windows as `mode` says from now on.
    pub fn set_mode(&mut self, ws: WsId, mode: Mode) -> Effects {
        let Some(old) = self.workspaces.get(&ws).map(Workspace::mode).filter(|old| *old != mode) else {
            return Effects::default();
        };
        // (A tile held with the mouse is in no layout: once it is dropped.)
        if mode == Mode::Floating && self.lift.as_ref().is_some_and(|(_, from, _)| *from == ws) {
            return Effects::default();
        }
        match old {
            Mode::Focus => self.end_focus(ws),
            Mode::Floating => self.end_floating(ws),
            _ => {}
        }
        if mode == Mode::Floating {
            let wsr = self.workspaces.get_mut(&ws).unwrap();
            wsr.free = true;
            let work = self.monitors[wsr.monitor].work;
            // (From `scrolling`: from the splits, where those out of the screen have a place too.)
            let ribbon = wsr.tree.ribbon.take();
            let tiles = wsr.tree.layout_min(work, self.gaps, &min_of(&self.min_sizes));
            wsr.tree.ribbon = ribbon;
            // (Nothing shown yet: found at startup, they stay where they are.)
            let shown = !self.last_rects.is_empty();
            for (t, r) in tiles {
                if shown {
                    self.last_rects.insert(t, r);
                }
                self.free(t);
            }
            // (They overlap: the last one used on top.)
            let pile = &mut self.workspaces.get_mut(&ws).unwrap().floating;
            pile.sort_by_key(|w| self.history.iter().position(|h| h == w));
        } else if mode == Mode::Focus {
            let tile = |w: &WinId| self.windows.get(w).is_some_and(|s| s.ws == ws && !s.floating);
            let kept = self.focused.filter(tile).or_else(|| self.mru_on(ws, true, None));
            let wsr = self.workspaces.get_mut(&ws).unwrap();
            wsr.focus = Some(FocusMode {
                minimized: Vec::new(),
                saved: wsr.tree.clone(),
            });
            if let Some(w) = kept {
                self.focus_take(w);
            }
        } else {
            let last = self.mru_on(ws, true, None);
            let tree = &mut self.workspaces.get_mut(&ws).unwrap().tree;
            tree.master = (mode == Mode::Master).then(|| tree.master.unwrap_or(MASTER_RATIO));
            let ribbon = tree.ribbon.take();
            tree.ribbon = (mode == Mode::Scrolling).then(|| ribbon.unwrap_or_default());
            if let Some(w) = last {
                tree.see(w);
            }
            // (They may not all have room this way. Not a window just opened.)
            self.recheck.insert(ws);
            self.opened = None;
        }
        let here = |w: &WinId| self.windows.get(w).is_some_and(|s| s.ws == ws);
        Effects {
            relayout: true,
            focus: self.focused.filter(here).or_else(|| self.mru_on(ws, false, None)),
            ..Default::default()
        }
    }

    /// Tile `w` floats, its workspace being in `floating` mode: where it was the last time, else at
    /// 85% of its tile, or as it opened. Its place in the tiling is kept.
    fn free(&mut self, w: WinId) {
        let min = min_of(&self.min_sizes)(w);
        let st = self.windows.get_mut(&w).unwrap();
        let x = self.workspaces.get_mut(&st.ws).unwrap();
        let work = self.monitors[x.monitor].work;
        let tile = self.last_rects.get(&w).filter(|_| !st.arranged);
        let mut r = at_least(tile.map_or(st.float_rect, |r| r.scale_center(0.85)), min);
        // (From another monitor.)
        if !r.intersects(&work) {
            r = r.centered_in(work);
        }
        st.float_rect = fit_in(r, work);
        (st.floating, st.freed, st.arranged) = (true, true, true);
        x.tree.keep_place(w);
        x.floating.push(w);
    }

    /// The `floating` mode of `ws` ends: the windows it made float are tiled again, in their place.
    fn end_floating(&mut self, ws: WsId) {
        self.workspaces.get_mut(&ws).unwrap().free = false;
        let freed = self.windows.iter().filter(|(_, s)| s.ws == ws && s.freed);
        let mut freed: Vec<(u64, WinId)> = freed.map(|(w, s)| (s.arrived, *w)).collect();
        freed.sort_unstable();
        for (_, w) in freed {
            self.workspaces.get_mut(&ws).unwrap().floating.retain(|x| *x != w);
            self.windows.get_mut(&w).unwrap().unfree();
            self.attach(w);
        }
        // (Without the places of those pinned meanwhile.)
        let tree = self.workspaces[&ws].tree.clone();
        self.workspaces.get_mut(&ws).unwrap().tree = self.up_to_date(ws, tree);
    }

    /// The `focus` mode of `ws` ends: the windows it minimized come back, in the tiling as it was
    /// (without the tiles gone since, with those that came).
    fn end_focus(&mut self, ws: WsId) {
        let Some(f) = self.workspaces.get_mut(&ws).and_then(|x| x.focus.take()) else {
            return;
        };
        let back: Vec<WinId> = f
            .minimized
            .into_iter()
            .filter(|t| self.focus_restorable(*t, ws))
            .collect();
        for t in &back {
            self.windows.get_mut(t).unwrap().minimized = false;
            self.to_restore.push(*t);
        }
        let mut tree = self.up_to_date(ws, f.saved);
        tree.preserve_split = self.preserve_split;
        tree.split_width_multiplier = self.split_width_multiplier;
        let wsr = self.workspaces.get_mut(&ws).unwrap();
        // (Came meanwhile: shown, or minimized since by the mode.)
        for t in wsr.tree.windows().into_iter().chain(back) {
            tree.insert_toward(t, None, None);
        }
        wsr.tree = tree;
    }

    /// `t`, minimized by the `focus` mode of `ws`, can still come back there.
    fn focus_restorable(&self, t: WinId, ws: WsId) -> bool {
        self.windows
            .get(&t)
            .is_some_and(|s| s.ws == ws && s.minimized && !s.floating)
    }

    fn detach(&mut self, w: WinId) {
        self.take_off(w, false);
    }

    /// Out of the layout of its workspace, its place in the tiling kept for when it is attached
    /// again (`keep_place`: minimized) or not.
    fn take_off(&mut self, w: WinId, keep_place: bool) {
        let Some(ws) = self.windows.get(&w).map(|s| s.ws) else {
            return;
        };
        let Some(wsr) = self.workspaces.get_mut(&ws) else {
            return;
        };
        let tiled = wsr.tree.contains(w);
        if keep_place {
            wsr.tree.keep_place(w);
        } else {
            wsr.tree.remove(w);
        }
        wsr.floating.retain(|x| *x != w);
        if wsr.fullscreen == Some(w) {
            wsr.fullscreen = None;
        }
        if tiled {
            self.focus_refill(ws);
        }
    }

    /// `tree`, a tiling of `ws` from earlier, with its windows as they are now: without those no
    /// longer tiled there, only the place kept for the minimized ones.
    fn up_to_date(&self, ws: WsId, mut tree: Dwindle) -> Dwindle {
        for t in tree.places() {
            match self.windows.get(&t).filter(|s| s.ws == ws && !s.floating) {
                Some(s) if s.minimized => tree.keep_place(t),
                Some(_) => tree.insert(t, None),
                None => {
                    tree.remove(t);
                }
            }
        }
        tree
    }

    /// Tile or float `w`; floating, it takes 85% of its last frame, centred on it, or its minimum
    /// (refused at the end of the animation, a smaller size would make it jump). Tiled again, it
    /// splits the tile under its centre (the nearest one), on its centre's side, as a new window
    /// does at the mouse.
    fn set_floating(&mut self, w: WinId, floating: bool) {
        self.opened.take_if(|(o, _)| *o == w);
        let last = self.last_rects.get(&w).copied();
        let ws = self.windows[&w].ws;
        let at = (!floating)
            .then(|| last.unwrap_or(self.windows[&w].float_rect))
            .and_then(|r| self.nearest_tile_point(ws, r.center()));
        self.detach(w);
        let min = min_of(&self.min_sizes)(w);
        let work = self.monitors[self.workspaces[&ws].monitor].work;
        let s = self.windows.get_mut(&w).unwrap();
        s.floating = floating;
        s.freed = false;
        s.zoomed = false;
        if let Some(r) = last.filter(|_| floating) {
            s.float_rect = fit_in(at_least(r.scale_center(0.85), min), work);
        }
        self.attach_at(w, at);
    }

    /// Float `w`, or tile it again. Returns whether the windows have to move. Nothing in `floating`
    /// mode, where none is tiled.
    pub fn toggle_floating(&mut self, w: WinId) -> bool {
        if self.windows.get(&w).is_some_and(|s| self.workspaces[&s.ws].free) {
            return false;
        }
        let Some(st) = self.windows.get_mut(&w) else {
            return false;
        };
        // Waiting for room, it cannot be tiled: it no longer waits.
        if std::mem::take(&mut st.waiting) {
            let ws = st.ws;
            self.notice(w, ws, NoticeKind::Kept);
            return false;
        }
        let floating = !st.floating;
        self.set_floating(w, floating);
        let st = self.windows.get_mut(&w).unwrap();
        // Only a floating window can be pinned.
        st.pinned &= floating;
        st.pin_floated = false;
        true
    }

    /// The point of a tile of `ws` nearest to (x, y): (x, y) itself when it is on a tile.
    fn nearest_tile_point(&self, ws: WsId, (x, y): (i32, i32)) -> Option<(i32, i32)> {
        self.workspaces
            .get(&ws)?
            .tree
            .windows()
            .into_iter()
            .filter_map(|t| self.last_rects.get(&t))
            .filter(|r| !r.is_empty())
            .map(|r| (x.clamp(r.x, r.right() - 1), y.clamp(r.y, r.bottom() - 1)))
            .min_by_key(|(px, py)| (*px as i64 - x as i64).pow(2) + (*py as i64 - y as i64).pow(2))
    }

    /// Delete `ws` if it is empty and not shown; the channel closes up behind it.
    pub fn gc_ws(&mut self, ws: WsId) {
        if self.is_ws_visible(ws) || !self.is_ws_empty(ws) {
            return;
        }
        if let Some(w) = self.workspaces.remove(&ws) {
            self.monitors[w.monitor].channel.retain(|x| *x != ws);
            // Snapshots forget it; one left with none is gone.
            self.snapshots.retain(|_, s| {
                s.retain(|x| *x != ws);
                !s.is_empty()
            });
        }
        if self.prev_ws == Some(ws) {
            self.prev_ws = None;
        }
    }

    pub fn add_window(&mut self, w: WinId, floating: bool, rect: Rect, place: AddPlace) -> bool {
        self.add_window_at(w, floating, rect, place, None)
    }

    /// `add_window`, tiled by splitting the tile under `at` (the mouse), on the mouse's side,
    /// rather than the focused window, when that tile is on the workspace it lands on.
    pub fn add_window_at(
        &mut self,
        w: WinId,
        floating: bool,
        rect: Rect,
        place: AddPlace,
        at: Option<(i32, i32)>,
    ) -> bool {
        if self.windows.contains_key(&w) {
            return false;
        }
        let ws = match place {
            AddPlace::Focused => self.current_ws(),
            AddPlace::ByRect => self.monitors[self.monitor_at(rect)].active_ws,
            AddPlace::Ws(id) if self.workspaces.contains_key(&id) => id,
            AddPlace::Ws(_) => self.create_ws(self.focused_monitor),
            AddPlace::Channel { monitor, index } => {
                let m = monitor.min(self.monitors.len() - 1);
                match index {
                    None => self.monitors[m].active_ws,
                    Some(n) => match self.monitors[m].channel.get((n.max(1) - 1) as usize) {
                        Some(id) => *id,
                        None => self.create_ws(m),
                    },
                }
            }
        };
        self.windows.insert(
            w,
            WindowState {
                ws,
                floating,
                float_rect: rect,
                minimized: false,
                pinned: false,
                pin_floated: false,
                centered: false,
                waiting: false,
                freed: false,
                arranged: false,
                zoomed: false,
                arrived: 0,
            },
        );
        // (A dialog opening with its window leaves it that one.)
        if !floating {
            self.opened = Some((w, false));
        }
        self.attach_at(w, at);
        true
    }

    /// The window shown at (`x`, `y`) on a shown workspace (by its last placement), if any.
    pub fn window_at(&self, x: i32, y: i32) -> Option<WinId> {
        self.monitors
            .iter()
            .filter_map(|m| self.workspaces.get(&m.active_ws))
            .find_map(|ws| self.ws_window_at(ws, x, y, true))
    }

    /// The window of `ws` placed at (`x`, `y`): its fullscreen one, which covers the others; else
    /// a floating one when `floating` (the last one added on top); else a tile.
    fn ws_window_at(&self, ws: &Workspace, x: i32, y: i32, floating: bool) -> Option<WinId> {
        let at = |w: &WinId| self.last_rects.get(w).is_some_and(|r| r.contains(x, y));
        if let Some(f) = ws.fullscreen {
            return at(&f).then_some(f);
        }
        let floating = floating.then(|| ws.floating.iter().rev().copied().find(at)).flatten();
        floating.or_else(|| ws.tree.windows().into_iter().find(at))
    }

    pub fn remove_window(&mut self, w: WinId) -> Effects {
        let Some((ws, fx)) = self.forget_window(w) else {
            return Effects::default();
        };
        self.gc_ws(ws);
        fx
    }

    /// Take `w` out of the layout to add it again (its window rules changed). Unlike
    /// `remove_window`, its workspace is kept even when `w` was alone on it: call
    /// `gc_ws` once `w` is placed again. Returns that workspace.
    pub fn take_out(&mut self, w: WinId) -> Option<WsId> {
        // Its workspace's `focus` mode waits for it rather than restore another window.
        let ws = self.windows.get(&w)?.ws;
        let focus = self.workspaces.get_mut(&ws).and_then(|x| x.focus.take());
        let out = self.forget_window(w).map(|(ws, _)| ws);
        if let Some(x) = self.workspaces.get_mut(&ws) {
            x.focus = focus;
        }
        out
    }

    /// Forget `w` everywhere; returns its workspace and what to do (new focus, relayout).
    fn forget_window(&mut self, w: WinId) -> Option<(WsId, Effects)> {
        let mut fx = Effects::default();
        let st = self.windows.get(&w).cloned()?;
        if self.lift.as_ref().is_some_and(|(l, _, _)| *l == w) {
            self.lift = None;
        }
        self.detach(w);
        self.windows.remove(&w);
        if let Some(f) = self.workspaces.get_mut(&st.ws).and_then(|x| x.focus.as_mut()) {
            f.minimized.retain(|x| *x != w);
        }
        self.history.retain(|x| *x != w);
        self.last_rects.remove(&w);
        self.scrolled.remove(&w);
        self.min_sizes.remove(&w);
        if self.focused == Some(w) {
            self.focused = self.mru_on(st.ws, false, None);
            fx.focus = self.focused;
        }
        fx.relayout = true;
        Some((st.ws, fx))
    }

    pub fn set_minimized(&mut self, w: WinId, minimized: bool) -> Effects {
        let Some(st) = self.windows.get(&w).cloned() else {
            return Effects::default();
        };
        if st.minimized == minimized {
            return Effects::default();
        }
        let mut fx = Effects {
            relayout: true,
            ..Default::default()
        };
        if minimized {
            let tiled = self.workspaces.get(&st.ws).is_some_and(|x| x.tree.contains(w));
            self.take_off(w, true);
            self.windows.get_mut(&w).unwrap().minimized = true;
            // A tile minimized by hand in `focus` mode goes under the others (another one came
            // back): minimizing goes through them all. (Not when none came: it stays minimized.)
            let x = self.workspaces.get_mut(&st.ws).filter(|x| !x.tree.is_empty());
            if let Some(f) = x.and_then(|x| x.focus.as_mut()) {
                if tiled && !f.minimized.contains(&w) {
                    f.minimized.insert(0, w);
                }
            }
            // A minimized window cannot keep the focus (focusing it would restore it): the
            // floating window right below a floating one takes it (not under a fullscreen window),
            // else the last window focused on its workspace, or nothing.
            if self.focused == Some(w) {
                let below = self
                    .workspaces
                    .get(&st.ws)
                    .filter(|x| st.floating && x.fullscreen.is_none())
                    .and_then(|x| x.floating.last().copied());
                self.focused = below.or_else(|| self.mru_on(st.ws, false, Some(w)));
                fx.focus = self.focused;
            }
        } else {
            self.windows.get_mut(&w).unwrap().minimized = false;
            if !st.floating {
                self.opened = Some((w, true));
            }
            self.attach(w);
        }
        fx
    }

    /// The OS reports `w` became the foreground window.
    pub fn on_focus(&mut self, w: WinId) -> Effects {
        let mut fx = Effects::default();
        let Some(st) = self.windows.get(&w) else { return fx };
        let ws = st.ws;
        self.focused = Some(w);
        self.history.retain(|x| *x != w);
        self.history.push(w);
        if let Some(x) = self.workspaces.get_mut(&ws) {
            self.focused_monitor = x.monitor;
            // On top of the pile, and there it stays: right under the next one to get the focus.
            if let Some(i) = x.floating.iter().position(|f| *f == w) {
                x.floating[i..].rotate_left(1);
            }
        }
        if !self.is_ws_visible(ws) {
            fx.relayout = self.activate(ws, &mut fx.slides);
        }
        // (`placements` scrolls to it.)
        fx.relayout |= self.scrolled.contains_key(&w);
        fx
    }

    /// Make the monitor under (x, y) the focused one (mouse-driven binds).
    pub fn focus_monitor_at(&mut self, x: i32, y: i32) -> Effects {
        match self.monitors.iter().position(|m| m.full.contains(x, y)) {
            Some(m) if m != self.focused_monitor => self.focus_monitor(m),
            _ => Effects::default(),
        }
    }

    /// `monitor`'s channel has at least `n` workspaces (restoring a session: its windows go back
    /// to their numbers, even past an empty workspace that was shown).
    pub fn ensure_ws(&mut self, monitor: usize, n: usize) {
        while monitor < self.monitors.len() && self.monitors[monitor].channel.len() < n {
            self.create_ws(monitor);
        }
    }

    /// `w` as it was in a saved session: tiled or floating, pinned, waiting for room, its
    /// floating frame.
    pub fn restore_window(
        &mut self,
        w: WinId,
        floating: bool,
        pinned: bool,
        pin_floated: bool,
        waiting: bool,
        rect: Option<Rect>,
    ) {
        let Some(st) = self.windows.get(&w).cloned() else {
            return;
        };
        if st.floating != floating {
            self.detach(w);
            self.windows.get_mut(&w).unwrap().floating = floating;
            self.attach(w);
        }
        let s = self.windows.get_mut(&w).unwrap();
        s.pinned = pinned && floating;
        s.pin_floated = pin_floated && s.pinned;
        s.waiting = waiting && floating && !pinned;
        if let Some(r) = rect {
            s.float_rect = r;
        }
    }

    /// Workspace `ws` as it was in a saved session: the shape of its tiling (its tiles it does
    /// not have go after, its windows that are not tiles there are left out, the minimized ones
    /// have their place kept), its fullscreen
    /// window and its `focus` mode (the tiles it kept minimized, the tiling to come back to).
    pub fn restore_ws(
        &mut self,
        ws: WsId,
        shape: Option<&Shape>,
        fullscreen: Option<WinId>,
        focus: Option<(Vec<WinId>, Option<&Shape>)>,
    ) {
        let tile = |wm: &Wm, t: WinId, minimized: bool| {
            wm.windows
                .get(&t)
                .is_some_and(|s| s.ws == ws && !s.floating && s.minimized == minimized)
        };
        let Some(base) = self.workspaces.get(&ws).map(|x| x.tree.clone()) else {
            return;
        };
        if let Some(tree) = shape.and_then(|s| base.with_shape(s)) {
            let mut tree = self.up_to_date(ws, tree);
            for t in base.windows() {
                if !tree.contains(t) {
                    tree.insert(t, None);
                }
            }
            self.workspaces.get_mut(&ws).unwrap().tree = tree;
        }
        let shown = |wm: &Wm, t: WinId| wm.windows.get(&t).is_some_and(|s| s.ws == ws && !s.minimized);
        if let Some(f) = fullscreen.filter(|f| shown(self, *f)) {
            self.workspaces.get_mut(&ws).unwrap().fullscreen = Some(f);
        }
        let Some((minimized, saved)) = focus else { return };
        let minimized: Vec<WinId> = minimized.into_iter().filter(|t| tile(self, *t, true)).collect();
        let current = &self.workspaces[&ws].tree;
        // The tiling to come back to: the one saved, else the tile shown and those it keeps.
        let saved = saved
            .and_then(|s| Some(self.up_to_date(ws, base.with_shape(s)?)))
            .unwrap_or_else(|| {
                let mut t = current.clone();
                for x in &minimized {
                    t.insert(*x, None);
                }
                t
            });
        // (Several were restored while Wixen-Shell was not there: a single one stays.)
        let kept = current.windows().first().copied();
        self.workspaces.get_mut(&ws).unwrap().focus = Some(FocusMode { minimized, saved });
        if let Some(w) = kept {
            self.focus_take(w);
        }
    }

    /// Floating window moved/resized by the user (no longer enlarged by `focus`).
    pub fn set_float_rect(&mut self, w: WinId, r: Rect) {
        if let Some(s) = self.windows.get_mut(&w) {
            if s.floating {
                s.float_rect = r;
                s.zoomed = false;
            }
        }
    }

    pub fn is_zoomed(&self, w: WinId) -> bool {
        self.windows.get(&w).is_some_and(|s| s.zoomed)
    }

    /// `w`, enlarged by `focus` and shown at `frame`, is moved with the mouse, held at `at`: back
    /// to its size before, under the mouse. Returns its new frame (None: not enlarged).
    pub fn unzoom_held(&mut self, w: WinId, frame: Rect, at: (i32, i32)) -> Option<Rect> {
        let s = self.windows.get(&w).filter(|s| s.zoomed)?;
        let r = frame.resized_at((s.float_rect.w, s.float_rect.h), at);
        self.set_float_rect(w, r);
        Some(r)
    }

    /// Show `ws` on its monitor (records the slide direction). Returns true if anything changed.
    fn activate(&mut self, ws: WsId, slides: &mut Vec<Slide>) -> bool {
        let Some(m) = self.workspaces.get(&ws).map(|x| x.monitor) else {
            return false;
        };
        let old = self.monitors[m].active_ws;
        if old == ws {
            return false;
        }
        let ch = &self.monitors[m].channel;
        let pos = |id| ch.iter().position(|x| *x == id).unwrap_or(0) as i32;
        slides.push(Slide {
            monitor: m,
            direction: (pos(ws) - pos(old)).signum(),
        });
        self.monitors[m].active_ws = ws;
        self.prev_ws = Some(old);
        // Pinned windows of this monitor come along to the workspace now shown, as does the
        // floating one held with the mouse.
        let pinned: Vec<WinId> = self
            .windows
            .iter()
            .filter(|(w, s)| s.pinned || s.floating && self.held == Some(**w))
            .filter(|(_, s)| s.ws != ws && self.workspaces.get(&s.ws).is_some_and(|x| x.monitor == m))
            .map(|(w, _)| *w)
            .collect();
        for w in pinned {
            let from = self.windows[&w].ws;
            self.move_window_to_ws(w, ws);
            self.gc_ws(from);
        }
        // The window being moved with the mouse goes along (it is held under the cursor; it is
        // in no layout until dropped, which then happens on the workspace now shown). Made floating
        // or fullscreen meanwhile, it leaves the old one as such too.
        if let Some(l) = self.lift.as_ref().map(|l| l.0) {
            if self.windows.get(&l).is_some_and(|s| s.ws == old) {
                self.detach(l);
                let s = self.windows.get_mut(&l).unwrap();
                s.ws = ws;
                if s.floating {
                    self.attach(l);
                }
            }
        }
        self.gc_ws(old);
        true
    }

    /// `pin`: show the focused window on every workspace of its monitor (it becomes floating),
    /// or stop. Returns whether it is pinned now.
    pub fn toggle_pin(&mut self, w: WinId) -> Option<bool> {
        let st = self.windows.get(&w)?.clone();
        if st.pinned {
            // Unpin: back to the tiling if pinning took it out of it (in `floating` mode, later).
            if st.pin_floated && self.workspaces[&st.ws].free {
                self.windows.get_mut(&w).unwrap().freed = true;
            } else if st.pin_floated {
                self.set_floating(w, false);
            }
            let s = self.windows.get_mut(&w).unwrap();
            s.pinned = false;
            s.pin_floated = false;
            return Some(false);
        }
        if !st.floating {
            self.set_floating(w, true);
        }
        let s = self.windows.get_mut(&w).unwrap();
        s.pinned = true;
        s.pin_floated = !st.floating || st.freed;
        s.freed = false;
        s.waiting = false;
        // Not on the shown workspace (moved silently...): bring it there.
        let shown = self.workspaces.get(&st.ws).map(|x| self.monitors[x.monitor].active_ws);
        if let Some(active) = shown.filter(|a| *a != st.ws) {
            self.move_window_to_ws(w, active);
            self.gc_ws(st.ws);
        }
        Some(true)
    }

    /// Minimized pinned windows go to the workspace shown on monitor `m`
    /// (`wixen:pin_minimized_follow_monitor`): restored, they come back there. Returns whether
    /// one moved.
    pub fn pins_follow_monitor(&mut self, m: usize) -> bool {
        let Some(ws) = self.monitors.get(m).map(|x| x.active_ws) else {
            return false;
        };
        let pins: Vec<WinId> = self
            .windows
            .iter()
            .filter(|(_, s)| s.pinned && s.minimized && s.ws != ws)
            .map(|(w, _)| *w)
            .collect();
        for w in &pins {
            let from = self.windows[w].ws;
            self.move_window_to_ws(*w, ws);
            self.gc_ws(from);
        }
        !pins.is_empty()
    }

    /// `togglepinned` with `wixen:pin_minimized_follow_monitor`: the pinned windows shown on the
    /// other monitors come to the workspace shown on monitor `m`, at the same place in its work
    /// area (moved / shrunk to fit it); the last one gets the focus. No effect if there is none.
    pub fn pins_come_to(&mut self, m: usize) -> Effects {
        let mut fx = Effects::default();
        let Some(ws) = self.monitors.get(m).map(|x| x.active_ws) else {
            return fx;
        };
        let mut pins: Vec<WinId> = self
            .windows
            .iter()
            .filter(|(_, s)| s.pinned && !s.minimized && s.ws != ws && self.is_ws_visible(s.ws))
            .map(|(w, _)| *w)
            .collect();
        pins.sort_unstable();
        let area = self.monitors[m].work;
        for w in &pins {
            let from = self.windows[w].ws;
            self.move_window_to_ws(*w, ws);
            let st = self.windows.get_mut(w).unwrap();
            st.float_rect = fit_in(st.float_rect, area);
            self.gc_ws(from);
        }
        if let Some(last) = pins.last() {
            self.focused_monitor = m;
            self.focused = Some(*last);
            fx.focus = Some(*last);
            fx.relayout = true;
        }
        fx
    }

    /// Resolve a target on the focused monitor's channel.
    /// Going past the end creates a workspace only if the current one holds a window
    /// (or if a window is being moved there); there is no wrap-around.
    fn resolve_ws(&self, t: &WsTarget, moving_window: bool) -> Resolved {
        let m = self.focused_monitor;
        let ch = &self.monitors[m].channel;
        let cur = self.monitors[m].active_ws;
        let ci = ch.iter().position(|x| *x == cur).unwrap_or(0) as i64;
        let may_create = moving_window || !self.is_ws_empty(cur);
        let at = |i: i64, create: bool| {
            if i < 0 {
                Resolved::Stay
            } else if (i as usize) < ch.len() {
                Resolved::Ws(ch[i as usize])
            } else if create && may_create {
                Resolved::New
            } else {
                Resolved::Stay
            }
        };
        match t {
            WsTarget::Index(n) => at(*n as i64 - 1, true),
            WsTarget::Relative(d) => at(ci + *d as i64, true),
            WsTarget::RelativeExisting(d) => at(ci + *d as i64, false),
            WsTarget::Previous => match self.prev_ws.filter(|p| self.workspaces.contains_key(p)) {
                Some(p) => Resolved::Ws(p),
                None => Resolved::Stay,
            },
            WsTarget::Empty => {
                if may_create {
                    Resolved::New
                } else {
                    Resolved::Stay
                }
            }
        }
    }

    fn switch_workspace(&mut self, t: &WsTarget) -> Effects {
        let mut fx = Effects::default();
        let id = match self.resolve_ws(t, false) {
            Resolved::Ws(id) => id,
            Resolved::New => self.create_ws(self.focused_monitor),
            Resolved::Stay => return fx,
        };
        self.show_ws(id, &mut fx);
        fx
    }

    fn show_ws(&mut self, id: WsId, fx: &mut Effects) {
        // (Gone: empty, it was dropped when a snapshot showed another one just before.)
        let Some(monitor) = self.workspaces.get(&id).map(|x| x.monitor) else {
            return;
        };
        if self.is_ws_visible(id) && monitor == self.focused_monitor {
            return;
        }
        self.focused_monitor = monitor;
        self.activate(id, &mut fx.slides);
        // The window held with the mouse came along: it keeps the focus.
        let held = self
            .lift
            .as_ref()
            .map(|l| l.0)
            .or(self.held)
            .filter(|l| self.windows.get(l).is_some_and(|s| s.ws == id));
        self.focused = held.or_else(|| self.mru_on(id, false, None));
        fx.focus = self.focused;
        fx.relayout = true;
    }

    fn move_to_workspace(&mut self, t: &WsTarget, silent: bool) -> Effects {
        let mut fx = Effects::default();
        // (A pinned window stays on the workspace shown, as in `send_to_ws`.)
        let can = |s: &WindowState| !(silent && s.pinned);
        let Some(w) = self.focused.filter(|f| self.windows.get(f).is_some_and(can)) else {
            return fx;
        };
        let id = match self.resolve_ws(t, true) {
            Resolved::Ws(id) => id,
            Resolved::New => self.create_ws(self.focused_monitor),
            Resolved::Stay => return fx,
        };
        let old = self.windows[&w].ws;
        if id == old {
            return fx;
        }
        self.move_window_to_ws(w, id);
        if silent {
            self.focused = self.mru_on(old, false, Some(w));
            fx.focus = self.focused;
        } else {
            self.show_ws(id, &mut fx);
            self.focused = Some(w);
            fx.focus = Some(w);
        }
        self.gc_ws(old);
        fx.relayout = true;
        fx
    }

    fn move_window_to_ws(&mut self, w: WinId, id: WsId) {
        let old = self.windows[&w].ws;
        let (old_m, new_m) = (self.workspaces[&old].monitor, self.workspaces[&id].monitor);
        self.opened.take_if(|(o, _)| *o == w);
        self.detach(w);
        // (Held with the mouse, it floats until it is dropped: `drop_floating`.)
        let tile = !self.workspaces[&id].free && self.held != Some(w);
        let st = self.windows.get_mut(&w).unwrap();
        st.ws = id;
        if st.freed && tile {
            st.unfree();
        }
        if st.floating && old_m != new_m {
            let (a, b) = (self.monitors[old_m].work, self.monitors[new_m].work);
            st.float_rect = st.float_rect.translate(b.x - a.x, b.y - a.y);
        }
        self.attach(w);
    }

    /// Swap the workspaces shown on monitors `a` and `b` (mouse drag of a whole workspace).
    pub fn swap_shown_ws(&mut self, a: usize, b: usize) -> Effects {
        if a == b || a.max(b) >= self.monitors.len() {
            return Effects::default();
        }
        self.cycle_shown_ws(&[a, b])
    }

    /// The workspace shown on each monitor of `mons` moves to the next one (the last to the
    /// first) with all its windows, minimized ones included, taking the place in that monitor's
    /// channel of the workspace it replaces. Pinned windows stay on their monitor.
    fn cycle_shown_ws(&mut self, mons: &[usize]) -> Effects {
        if mons.len() < 2 {
            return Effects::default();
        }
        let shown: Vec<WsId> = mons.iter().map(|m| self.monitors[*m].active_ws).collect();
        let slots: Vec<usize> = mons
            .iter()
            .zip(&shown)
            .map(|(m, ws)| self.monitors[*m].channel.iter().position(|x| x == ws).unwrap_or(0))
            .collect();
        let areas: Vec<Rect> = mons.iter().map(|m| self.monitors[*m].work).collect();
        let pinned: Vec<(WinId, usize, Rect)> = self
            .windows
            .iter()
            .filter(|(_, s)| s.pinned && shown.contains(&s.ws))
            .map(|(w, s)| (*w, self.workspaces[&s.ws].monitor, s.float_rect))
            .collect();
        for (i, ws) in shown.iter().enumerate() {
            let j = (i + 1) % mons.len();
            let to = mons[j];
            self.retarget_ws(*ws, to, areas[i], areas[j]);
            // Its new home, or the next monitor change would send it back.
            self.workspaces.get_mut(ws).unwrap().home = self.monitors[to].key.clone();
            self.monitors[to].channel[slots[j]] = *ws;
            self.monitors[to].active_ws = *ws;
        }
        for (w, m, r) in pinned {
            self.move_window_to_ws(w, self.monitors[m].active_ws);
            self.windows.get_mut(&w).unwrap().float_rect = r;
        }
        // The keyboard focus stays on the same window, wherever it went.
        if let Some(s) = self.focused.and_then(|f| self.windows.get(&f)) {
            self.focused_monitor = self.workspaces[&s.ws].monitor;
        }
        Effects {
            relayout: true,
            focus: self.focused,
            ..Default::default()
        }
    }

    fn visible_rects(&self) -> Vec<(WinId, Rect)> {
        self.last_rects
            .iter()
            .filter(|(w, _)| {
                self.windows
                    .get(w)
                    .is_some_and(|s| self.is_ws_visible(s.ws) && !s.minimized)
            })
            .map(|(w, r)| (*w, *r))
            .collect()
    }

    fn monitor_in_dir(&self, from: usize, dir: Direction) -> Option<usize> {
        let mons: Vec<(usize, Rect)> = self.monitors.iter().enumerate().map(|(i, m)| (i, m.full)).collect();
        pick_neighbor(&self.monitors[from].full, &mons, dir)
    }

    fn focus_monitor(&mut self, m: usize) -> Effects {
        if m >= self.monitors.len() {
            return Effects::default();
        }
        self.focused_monitor = m;
        self.focused = self.mru_on(self.monitors[m].active_ws, false, None);
        Effects {
            focus: self.focused,
            ..Default::default()
        }
    }

    /// The columns of the focused monitor scroll by one (`scrolling` mode).
    fn scroll_columns(&mut self, next: bool) -> Effects {
        let (work, active) = {
            let m = &self.monitors[self.focused_monitor];
            (m.work, m.active_ws)
        };
        let Some(ws) = self.workspaces.get_mut(&active).filter(|ws| ws.fullscreen.is_none()) else {
            return Effects::default();
        };
        let Some(column) = ws.tree.beyond(next) else {
            return Effects::default();
        };
        ws.tree.see(column);
        let shown = ws.tree.layout_min(work, self.gaps, &min_of(&self.min_sizes));
        // The focused one is always on the screen: gone, the nearest one gets the focus.
        let gone = ws.tree.off_screen().iter().any(|(w, _)| Some(*w) == self.focused);
        let nearest = if next { shown.first() } else { shown.last() };
        Effects {
            focus: nearest.filter(|_| gone).map(|(w, _)| *w),
            relayout: true,
            ..Default::default()
        }
    }

    fn move_focus(&mut self, dir: Direction) -> Effects {
        // In `scrolling` mode, the next column may be out of the screen: before any other window.
        let column = self.focused.and_then(|f| {
            let ws = self.workspaces.get(&self.windows.get(&f)?.ws)?;
            let next = ws.tree.neighbor(f, dir).filter(|_| ws.fullscreen.is_none());
            next.filter(|n| self.scrolled.contains_key(n))
        });
        if column.is_some() {
            return Effects {
                focus: column,
                ..Default::default()
            };
        }
        let cur = match self.focused.and_then(|f| self.last_rects.get(&f)) {
            Some(r) => *r,
            None => self.monitors[self.focused_monitor].work,
        };
        let rects = self.visible_rects();
        let cands: Vec<(WinId, Rect)> = rects.into_iter().filter(|(w, _)| Some(*w) != self.focused).collect();
        if let Some(n) = pick_neighbor(&cur, &cands, dir) {
            return Effects {
                focus: Some(n),
                ..Default::default()
            };
        }
        match self.monitor_in_dir(self.focused_monitor, dir) {
            Some(m) => self.focus_monitor(m),
            None => Effects::default(),
        }
    }

    fn move_window(&mut self, dir: Direction, swap_only: bool) -> Effects {
        let mut fx = Effects::default();
        let Some(w) = self.focused else { return fx };
        let st = self.windows[&w].clone();
        if !st.floating {
            let ws = self.workspaces.get_mut(&st.ws).unwrap();
            if let Some(n) = ws.tree.neighbor(w, dir) {
                ws.tree.swap(w, n);
                fx.relayout = true;
                return fx;
            }
        }
        if swap_only {
            return fx;
        }
        let from = self.workspaces[&st.ws].monitor;
        if let Some(m) = self.monitor_in_dir(from, dir) {
            let target = self.monitors[m].active_ws;
            self.move_window_to_ws(w, target);
            self.windows.get_mut(&w).unwrap().zoomed = false;
            self.focused_monitor = m;
            self.gc_ws(st.ws);
            fx.focus = Some(w);
            fx.relayout = true;
        }
        fx
    }

    /// Carry out a dispatcher (`workspace 2`, `movefocus l`...) on the focused window / monitor.
    pub fn dispatch(&mut self, action: &Action) -> Effects {
        let focused = self.focused.filter(|f| self.windows.contains_key(f));
        let mut fx = Effects::default();
        match action {
            Action::Exec(cmd) => fx.exec.push(cmd.clone()),
            Action::KillActive => fx.close = focused,
            Action::Exit => fx.exit = true,
            Action::Reload => fx.reload = true,
            Action::Workspace(t) => fx = self.switch_workspace(t),
            Action::MoveToWorkspace(t) => fx = self.move_to_workspace(t, false),
            Action::MoveToWorkspaceSilent(t) => fx = self.move_to_workspace(t, true),
            Action::MoveFocus(d) => fx = self.move_focus(*d),
            Action::MoveWindow(d) => fx = self.move_window(*d, false),
            Action::SwapWindow(d) => fx = self.move_window(*d, true),
            Action::ToggleFloating => {
                let Some(w) = focused else { return fx };
                fx.relayout = self.toggle_floating(w);
                fx.focus = fx.relayout.then_some(w);
            }
            Action::Fullscreen => {
                let Some(w) = focused else { return fx };
                let ws = self.workspaces.get_mut(&self.windows[&w].ws).unwrap();
                ws.fullscreen = if ws.fullscreen == Some(w) { None } else { Some(w) };
                fx.relayout = true;
                fx.focus = Some(w);
            }
            Action::Focus => {
                let st = focused.and_then(|w| self.windows.get_mut(&w));
                // A floating window: enlarged, or as it was before; the others are left alone.
                if let Some(st) = st.filter(|s| s.floating) {
                    st.zoomed = !st.zoomed;
                    fx.relayout = true;
                    fx.focus = focused;
                    return fx;
                }
                let ws = focused.map_or_else(|| self.current_ws(), |w| self.windows[&w].ws);
                let wsr = &self.workspaces[&ws];
                if wsr.free {
                    return fx;
                }
                let mode = if wsr.focus.is_some() { wsr.tiling() } else { Mode::Focus };
                fx = self.set_mode(ws, mode);
            }
            Action::Layout(mode) => {
                let ws = self.current_ws();
                let mode = mode.unwrap_or_else(|| self.workspaces[&ws].mode().next());
                fx = self.set_mode(ws, mode);
            }
            Action::ToggleSplit => {
                let Some(w) = focused else { return fx };
                let ws = self.windows[&w].ws;
                self.workspaces.get_mut(&ws).unwrap().tree.toggle_split(w);
                fx.relayout = true;
            }
            Action::ResizeActive(dx, dy) => {
                let Some(w) = focused else { return fx };
                let shown = self.last_rects.get(&w).copied();
                let min = min_of(&self.min_sizes)(w);
                let st = self.windows.get_mut(&w).unwrap();
                if st.floating {
                    // (Enlarged by `focus`: from there.)
                    let r = shown.filter(|_| st.zoomed).unwrap_or(st.float_rect);
                    st.zoomed = false;
                    st.float_rect = Rect::new(
                        r.x,
                        r.y,
                        r.w.saturating_add(*dx).max(min.0.max(100)),
                        r.h.saturating_add(*dy).max(min.1.max(80)),
                    );
                } else {
                    let ws = st.ws;
                    self.workspaces.get_mut(&ws).unwrap().tree.resize(w, *dx, *dy);
                }
                fx.relayout = true;
            }
            Action::FocusMonitor(t) => {
                let n = self.monitors.len() as i32;
                let m = match t {
                    MonTarget::Dir(d) => self.monitor_in_dir(self.focused_monitor, *d),
                    MonTarget::Relative(d) => Some((((self.focused_monitor as i32 + d) % n + n) % n) as usize),
                };
                if let Some(m) = m {
                    fx = self.focus_monitor(m);
                }
            }
            Action::CycleNext { prev } => {
                // (Not in the order of the pile: each focus changes it.)
                let mut order = self.ws_windows(self.current_ws());
                order.retain(|w| !self.windows[w].minimized);
                if order.is_empty() {
                    return fx;
                }
                let pos = focused.and_then(|f| order.iter().position(|x| *x == f)).unwrap_or(0) as i32;
                let n = order.len() as i32;
                let next = if *prev { pos - 1 } else { pos + 1 };
                fx.focus = Some(order[((next % n + n) % n) as usize]);
            }
            Action::CycleFloating { prev } => {
                let ws = self.current_ws();
                let Some(deck) = self.workspaces.get_mut(&ws).map(|w| &mut w.floating) else {
                    return fx;
                };
                if deck.len() < 2 {
                    return fx;
                }
                // As shown (`raise_floating`): bottom to top, the focused one on top.
                if let Some(i) = focused.and_then(|f| deck.iter().position(|x| *x == f)) {
                    let f = deck.remove(i);
                    deck.push(f);
                }
                if *prev {
                    deck.rotate_left(1);
                } else {
                    deck.rotate_right(1);
                }
                fx.focus = deck.last().copied();
            }
            Action::Pin => {
                let Some(w) = focused else { return fx };
                self.toggle_pin(w);
                fx.relayout = true;
                fx.focus = Some(w);
            }
            Action::SaveSnapshot(n) => {
                let f = self.focused_monitor;
                let others = self.monitors.iter().enumerate().filter(|(i, _)| *i != f);
                let shown = std::iter::once(f).chain(others.map(|(i, _)| i));
                self.snapshots
                    .insert(*n, shown.map(|m| self.monitors[m].active_ws).collect());
            }
            Action::Snapshot(n) => {
                // Focused monitor's last: it keeps the focus; a monitor listed twice (a workspace
                // moved since) shows the first one.
                for ws in self.snapshots.get(n).cloned().unwrap_or_default().into_iter().rev() {
                    self.show_ws(ws, &mut fx);
                }
            }
            Action::DeleteSnapshot(n) => {
                self.snapshots.remove(n);
            }
            Action::ScrollColumns(n) => return self.scroll_columns(*n > 0),
            Action::RotateWorkspaces(n) => {
                // The monitors from left to right (top to bottom when stacked).
                let mut mons: Vec<usize> = (0..self.monitors.len()).collect();
                mons.sort_by_key(|m| (self.monitors[*m].full.x, self.monitors[*m].full.y));
                if *n < 0 {
                    mons.reverse();
                }
                let (Some(&first), Some(&last)) = (mons.first(), mons.last()) else {
                    return fx;
                };
                let wrapped = self.monitors[last].active_ws;
                // shortcut: the wrap-around animation is horizontal only, add dy for monitors stacked vertically.
                let (f, l) = (self.monitors[first].full, self.monitors[last].full);
                let dx = if *n > 0 { l.right() - f.x } else { l.x - f.right() };
                fx = self.cycle_shown_ws(&mons);
                if fx.relayout {
                    fx.wrap = Some((wrapped, dx));
                }
            }
            // Done by the platform layer (Windows reports the minimize back as an event).
            Action::Launcher(_)
            | Action::ToggleTaskbar
            | Action::ToggleClassic
            | Action::Minimize
            | Action::TogglePinned
            | Action::Overview
            | Action::FocusUrgent
            | Action::AppView
            | Action::Wallpaper(_)
            | Action::Dock(_) => {}
        }
        fx
    }

    /// Desired state of every managed, non-minimized window.
    pub fn placements(&mut self) -> Vec<(WinId, Placement)> {
        let mut out = Vec::new();
        self.last_rects.clear();
        self.scrolled.clear();
        for m in 0..self.monitors.len() {
            let (work, active) = (self.monitors[m].work, self.monitors[m].active_ws);
            let gaps = self.gaps;
            let Some(ws) = self.workspaces.get_mut(&active) else {
                continue;
            };
            let min = min_of(&self.min_sizes);
            if let Some(f) = ws.fullscreen {
                ws.tree.see(f);
            }
            let mut vis: Vec<(WinId, Rect)> = ws.tree.layout_min(work, gaps, &min);
            let mut off = ws.tree.off_screen();
            // The focused column is always on the screen. (Under a fullscreen one, it does not show.)
            let focused = self.focused.filter(|_| ws.fullscreen.is_none());
            if let Some((f, _)) = off.iter().find(|(w, _)| Some(*w) == focused) {
                ws.tree.see(*f);
                vis = ws.tree.layout_min(work, gaps, &min);
                off = ws.tree.off_screen();
            }
            out.extend(off.iter().map(|(w, _)| (*w, Placement::Hidden)));
            self.scrolled.extend(off);
            for f in &ws.floating {
                let Some(s) = self.windows.get_mut(f) else { continue };
                if s.centered {
                    s.float_rect = s.float_rect.centered_in(work);
                }
                vis.push((*f, s.float_frame(work, gaps)));
            }
            if let Some(fw) = ws.fullscreen {
                if let Some(e) = vis.iter_mut().find(|(w, _)| *w == fw) {
                    e.1 = self.monitors[m].full;
                }
            }
            for (w, r) in vis {
                self.last_rects.insert(w, r);
                out.push((w, Placement::Visible(r)));
            }
        }
        for (w, s) in &self.windows {
            if !s.minimized && !self.is_ws_visible(s.ws) {
                out.push((*w, Placement::Hidden));
            }
        }
        out
    }

    /// Where the windows of `ws` are, or would be if it were shown (visible frames, bottom to
    /// top: tiled, floating, then the fullscreen one), without changing anything (overview).
    pub fn ws_layout(&self, ws: WsId) -> Vec<(WinId, Rect)> {
        let Some(wsr) = self.workspaces.get(&ws) else {
            return Vec::new();
        };
        let Some(m) = self.monitors.get(wsr.monitor) else {
            return Vec::new();
        };
        let mut tree = wsr.tree.clone();
        let mut v = tree.layout_min(m.work, self.gaps, &min_of(&self.min_sizes));
        v.extend(
            wsr.floating
                .iter()
                .map(|f| (*f, self.windows[f].float_frame(m.work, self.gaps))),
        );
        if let Some(fw) = wsr.fullscreen {
            if let Some(i) = v.iter().position(|(w, _)| *w == fw) {
                let (w, _) = v.remove(i);
                v.push((w, m.full));
            }
        }
        v
    }

    /// All the windows of `ws`, to list them: the tiles from the first to the last, then the others. One
    /// that is minimized, restored or focused stays where it is in the list.
    pub fn ws_windows(&self, ws: WsId) -> Vec<WinId> {
        let Some(wsr) = self.workspaces.get(&ws) else {
            return Vec::new();
        };
        let places = wsr.focus.as_ref().map_or(&wsr.tree, |f| &f.saved).places();
        let on_ws = self.windows.iter().filter(|(_, s)| s.ws == ws);
        let mut all: Vec<WinId> = on_ws.map(|(w, _)| *w).collect();
        all.sort_by_key(|w| (places.iter().position(|p| p == w).unwrap_or(places.len()), *w));
        all
    }

    /// Move `w` to workspace `to` of its monitor, or to a new one at the end of `monitor`'s
    /// channel (None), without showing it (overview drag & drop, windows panel). The focus stays on the
    /// shown workspace, and a minimized window stays so. Returns the target workspace; None if `w` cannot
    /// move (unknown, pinned).
    pub fn send_to_ws(&mut self, w: WinId, to: Option<WsId>, monitor: usize) -> Option<WsId> {
        let st = self.windows.get(&w)?;
        if st.pinned {
            return None;
        }
        let old = st.ws;
        let id = match to {
            Some(id) if self.workspaces.contains_key(&id) => id,
            Some(_) => return None,
            None => self.create_ws(monitor.min(self.monitors.len().saturating_sub(1))),
        };
        if id == old {
            return Some(id);
        }
        self.move_window_to_ws(w, id);
        if self.focused == Some(w) && !self.is_ws_visible(id) {
            self.focused = self.mru_on(old, false, Some(w));
        }
        self.gc_ws(old);
        Some(id)
    }

    /// The user starts moving a tiled window with the mouse: lift it out of the layout so
    /// its neighbours fill the space while it follows the cursor.
    pub fn begin_move(&mut self, w: WinId) -> Effects {
        let Some(st) = self.windows.get(&w).cloned() else {
            return Effects::default();
        };
        if st.floating || st.minimized || self.lift.is_some() {
            return Effects::default();
        }
        let Some(ws) = self.workspaces.get_mut(&st.ws) else {
            return Effects::default();
        };
        let saved = ws.tree.clone();
        // (Dropped where there is no tile, or minimized meanwhile, it finds its place again.)
        ws.tree.keep_place(w);
        if ws.fullscreen == Some(w) {
            ws.fullscreen = None;
        }
        self.lift = Some((w, st.ws, saved));
        self.last_rects.remove(&w);
        Effects {
            relayout: true,
            ..Default::default()
        }
    }

    /// `w` went fullscreen by itself (`on`: it covers its workspace's monitor), or left it.
    pub fn set_fullscreen(&mut self, w: WinId, on: bool) -> Effects {
        let Some(ws) = self.windows.get(&w).and_then(|s| self.workspaces.get_mut(&s.ws)) else {
            return Effects::default();
        };
        match (on, ws.fullscreen == Some(w)) {
            (true, false) => ws.fullscreen = Some(w),
            (false, true) => ws.fullscreen = None,
            _ => return Effects::default(),
        }
        Effects {
            relayout: true,
            ..Default::default()
        }
    }

    pub fn is_lifted(&self, w: WinId) -> bool {
        self.lift.as_ref().is_some_and(|(l, _, _)| *l == w)
    }

    /// End of a mouse move. `cancelled` (Esc) restores the layout as it was.
    pub fn end_move(&mut self, w: WinId, x: i32, y: i32, cancelled: bool) -> Effects {
        match self.lift.take() {
            Some((l, ws, saved)) if l == w => {
                // Still tiled there: floated, pinned or minimized meanwhile, the saved tree is stale.
                let still_there = self
                    .windows
                    .get(&w)
                    .is_some_and(|s| s.ws == ws && !s.floating && !s.minimized);
                if cancelled && still_there {
                    let mut tree = self.up_to_date(ws, saved);
                    if let Some(wsr) = self.workspaces.get_mut(&ws) {
                        // (With the windows tiled there meanwhile.)
                        for t in wsr.tree.windows() {
                            if !tree.contains(t) {
                                tree.insert(t, None);
                            }
                        }
                        wsr.tree = tree;
                    }
                    return Effects {
                        relayout: true,
                        focus: Some(w),
                        ..Default::default()
                    };
                }
                self.drop_tiled(w, x, y)
            }
            other => {
                self.lift = other;
                self.drop_tiled(w, x, y)
            }
        }
    }

    /// Where lifted window `w` would land if dropped with the cursor at (x, y) now: its frame
    /// rect after the drop (simulated on a copy), for the drop preview. None when there is
    /// nothing to show: it would be alone on its workspace (it simply takes all of it).
    pub fn drop_preview(&self, w: WinId, x: i32, y: i32) -> Option<Rect> {
        if !self.is_lifted(w) {
            return None;
        }
        let mut sim = self.clone();
        sim.end_move(w, x, y, false);
        sim.settle();
        let ws = sim.windows.get(&w)?.ws;
        if sim.workspaces.get(&ws).is_none_or(|x| x.tree.len() <= 1) {
            return None;
        }
        sim.frame_of(w)
    }

    /// The frame tiled window `w` would get resized to `new`, the others keeping their minimum
    /// sizes (simulated on a copy).
    pub fn resize_preview(&self, w: WinId, new: Rect) -> Option<Rect> {
        let mut sim = self.clone();
        sim.resize_tiled(w, self.last_rect(w)?, new);
        sim.frame_of(w)
    }

    fn frame_of(&mut self, w: WinId) -> Option<Rect> {
        self.placements().into_iter().find_map(|(id, p)| match p {
            Placement::Visible(r) if id == w => Some(r),
            _ => None,
        })
    }

    /// A tiled window was dragged with the mouse and dropped with the cursor at (x, y):
    /// it is re-inserted next to the window under the cursor, on the side the cursor is
    /// closest to, or onto the monitor under the cursor.
    fn drop_tiled(&mut self, w: WinId, x: i32, y: i32) -> Effects {
        let fx = Effects {
            relayout: true,
            focus: Some(w),
            ..Default::default()
        };
        let Some(st) = self.windows.get(&w).cloned() else {
            return Effects::default();
        };
        if st.floating {
            return fx;
        }
        // Minimized while held: out of the layout, and not focused (that would restore it).
        if st.minimized {
            return Effects {
                relayout: true,
                ..Default::default()
            };
        }
        // Released over its own slot: just snap back.
        if self.last_rects.get(&w).is_some_and(|r| r.contains(x, y)) {
            return fx;
        }
        let mon = self.monitors.iter().position(|m| m.full.contains(x, y));
        // Window under the cursor, else the nearest one on that monitor (drops in gaps).
        let cands: Vec<(WinId, Rect)> = self
            .visible_rects()
            .into_iter()
            .filter(|(t, r)| {
                *t != w
                    && self.windows.get(t).is_some_and(|s| !s.floating)
                    && mon.is_some_and(|m| self.monitors[m].full.intersects(r))
            })
            .collect();
        let dist = |r: &Rect| {
            let dx = (r.x - x).max(x - r.right()).max(0) as i64;
            let dy = (r.y - y).max(y - r.bottom()).max(0) as i64;
            dx * dx + dy * dy
        };
        let target = cands.into_iter().min_by_key(|(_, r)| dist(r));
        if let Some((t, r)) = target {
            let (cx, cy) = r.center();
            let dx = (x - cx) as f64 / (r.w.max(2) as f64 / 2.0);
            let dy = (y - cy) as f64 / (r.h.max(2) as f64 / 2.0);
            let side = if dx.abs() >= dy.abs() {
                if dx < 0.0 {
                    Direction::Left
                } else {
                    Direction::Right
                }
            } else if dy < 0.0 {
                Direction::Up
            } else {
                Direction::Down
            };
            let tws = self.windows[&t].ws;
            self.detach(w);
            self.windows.get_mut(&w).unwrap().ws = tws;
            self.workspaces.get_mut(&tws).unwrap().tree.insert_beside(w, t, side);
            self.opened.take_if(|(o, _)| *o == w);
            self.note_arrival(w);
            self.focus_take(w);
            if let Some(m) = self.workspaces.get(&tws).map(|x| x.monitor) {
                self.focused_monitor = m;
            }
            // (Lifted, it was out of its workspace's tree: leaving it did not refill it.)
            self.focus_refill(st.ws);
            self.gc_ws(st.ws);
            return fx;
        }
        // No window under the cursor: move to the monitor under the cursor (if another one).
        if let Some(m) = mon {
            let target_ws = self.monitors[m].active_ws;
            if target_ws != st.ws {
                self.move_window_to_ws(w, target_ws);
                self.focused_monitor = m;
                self.gc_ws(st.ws);
            }
        }
        // A lifted window must end up back in a layout.
        let ws = self.windows[&w].ws;
        if !self.workspaces.get(&ws).is_some_and(|x| x.tree.contains(w)) {
            self.attach(w);
        }
        self.focus_refill(st.ws);
        fx
    }

    /// The user dragged the borders of a tiled window from `old` to `new` (frame rects).
    pub fn resize_tiled(&mut self, w: WinId, old: Rect, new: Rect) -> Effects {
        let Some(st) = self.windows.get(&w).cloned() else {
            return Effects::default();
        };
        if !st.floating {
            let tree = &mut self.workspaces.get_mut(&st.ws).unwrap().tree;
            tree.resize_edge(w, Direction::Left, new.x - old.x);
            tree.resize_edge(w, Direction::Right, new.right() - old.right());
            tree.resize_edge(w, Direction::Up, new.y - old.y);
            tree.resize_edge(w, Direction::Down, new.bottom() - old.bottom());
        }
        Effects {
            relayout: true,
            ..Default::default()
        }
    }

    /// A floating window was moved/resized to `r`; follow it to another monitor if needed. Still
    /// enlarged by `focus`, it was only clicked.
    pub fn drop_floating(&mut self, w: WinId, r: Rect) -> Effects {
        let Some(st) = self.windows.get(&w).cloned() else {
            return Effects::default();
        };
        // (A tile when it was taken, made floating since.)
        self.lift.take_if(|l| st.floating && l.0 == w);
        if !st.floating || st.zoomed {
            return Effects::default();
        }
        self.windows.get_mut(&w).unwrap().float_rect = r;
        let m = self.monitor_at(r);
        let target_ws = self.monitors[m].active_ws;
        // (It may have changed workspace while held, out of one in `floating` mode.)
        let tile = st.freed && !self.workspaces[&target_ws].free;
        let moved = target_ws != st.ws;
        if moved || tile {
            let at = self.nearest_tile_point(target_ws, r.center()).filter(|_| tile);
            self.detach(w);
            let s = self.windows.get_mut(&w).unwrap();
            s.ws = target_ws;
            if tile {
                s.unfree();
            }
            self.attach_at(w, at);
            self.focused_monitor = m;
            self.gc_ws(st.ws);
        }
        Effects {
            relayout: true,
            // (Another workspace shown there meanwhile took it.)
            focus: moved.then_some(w),
            ..Default::default()
        }
    }
}

/// The minimum frame of each window, as `Dwindle::layout_min` takes it (0: none known).
fn min_of(mins: &HashMap<WinId, (i32, i32)>) -> impl Fn(WinId) -> (i32, i32) + '_ {
    |w| mins.get(&w).copied().unwrap_or((0, 0))
}

/// `r` made larger around its centre if needed, to be `min` at least.
fn at_least(r: Rect, min: (i32, i32)) -> Rect {
    Rect::new(0, 0, r.w.max(min.0), r.h.max(min.1)).centered_in(r)
}

/// `r` moved (and shrunk if needed) to lie within `area`.
fn fit_in(r: Rect, area: Rect) -> Rect {
    let (w, h) = (r.w.min(area.w), r.h.min(area.h));
    Rect::new(
        r.x.clamp(area.x, area.right() - w),
        r.y.clamp(area.y, area.bottom() - h),
        w,
        h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_shown_on_a_shown_workspace_and_not_minimized() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 400, 300), AddPlace::Focused);
        wm.add_window(2, false, Rect::new(100, 100, 400, 300), AddPlace::Focused);
        wm.on_focus(1);
        assert!(wm.is_shown(1) && wm.is_shown(2));
        d(&mut wm, "movetoworkspacesilent", "2");
        assert!(!wm.is_shown(1), "on a hidden workspace");
        wm.set_minimized(2, true);
        assert!(!wm.is_shown(2), "minimized");
        assert!(!wm.is_shown(3), "not managed (or closed)");
    }

    #[test]
    fn shown_pinned_windows_come_to_the_monitor_asked() {
        let mut wm = two_monitors();
        wm.add_window(2, false, Rect::new(100, 100, 400, 300), AddPlace::Focused);
        wm.on_focus(2);
        d(&mut wm, "pin", "");
        // Past the right edge of its monitor: it comes in whole.
        wm.set_float_rect(2, Rect::new(1700, 100, 400, 300));
        let fx = wm.pins_come_to(1);
        assert_eq!(wm.windows[&2].ws, wm.monitors[1].active_ws);
        assert_eq!(wm.windows[&2].float_rect, Rect::new(3440, 100, 400, 300));
        assert_eq!((fx.focus, wm.focused_monitor), (Some(2), 1));
        // Already there (or minimized): nothing to do.
        assert_eq!(wm.pins_come_to(1).focus, None);
        wm.set_minimized(2, true);
        assert_eq!(wm.pins_come_to(0).focus, None);
    }
    #[test]
    fn centered_window_stays_centered_on_its_monitor() {
        let mut wm = two_monitors();
        wm.add_window(2, true, Rect::new(100, 100, 400, 300), AddPlace::Focused);
        wm.windows.get_mut(&2).unwrap().centered = true;
        assert_eq!(vis(&wm.placements(), 2), Some(Rect::new(760, 390, 400, 300)));
        // Dropped elsewhere on its monitor, resized: back to the center.
        wm.drop_floating(2, Rect::new(10, 10, 600, 300));
        assert_eq!(vis(&wm.placements(), 2), Some(Rect::new(660, 390, 600, 300)));
        // Dropped on the other monitor: centered there.
        wm.drop_floating(2, Rect::new(2000, 10, 600, 300));
        assert_eq!(vis(&wm.placements(), 2), Some(Rect::new(2580, 390, 600, 300)));
    }
    #[test]
    fn saved_tiling_and_focus_mode_come_back() {
        let tiles = |wm: &mut Wm, ids: &[u64]| {
            for id in ids {
                wm.add_window(*id, false, Rect::new(0, 0, 100, 100), AddPlace::Focused);
                wm.on_focus(*id);
            }
        };
        let mut wm = two_monitors();
        tiles(&mut wm, &[1, 2, 3]);
        let ws = wm.current_ws();
        wm.on_focus(1);
        d(&mut wm, "togglesplit", "");
        d(&mut wm, "resizeactive", "200 0");
        wm.placements();
        let shape = wm.workspaces[&ws].tree.shape().unwrap();
        let before = vis(&wm.placements(), 2);
        // Started again: the same windows, added in another order, then the saved shape.
        let mut again = two_monitors();
        tiles(&mut again, &[3, 1, 2, 4]);
        let ws2 = again.current_ws();
        again.restore_ws(ws2, Some(&shape), Some(9), None);
        assert_eq!(again.workspaces[&ws2].tree.windows(), vec![1, 2, 3, 4]);
        assert_eq!(again.workspaces[&ws2].fullscreen, None);
        again.remove_window(4);
        assert_eq!(vis(&again.placements(), 2), before);
        // `focus` mode on 1, 2 and 3 kept minimized.
        again.on_focus(1);
        d(&mut again, "focus", "");
        let saved = again.workspaces[&ws2].focus.as_ref().unwrap().saved.shape();
        let mut third = two_monitors();
        tiles(&mut third, &[1, 2, 3]);
        let ws3 = third.current_ws();
        third.set_minimized(2, true);
        third.set_minimized(3, true);
        third.restore_ws(ws3, Some(&Shape::Leaf(1)), None, Some((vec![3, 2], saved.as_ref())));
        third.on_focus(1);
        d(&mut third, "focus", "");
        assert_eq!(third.take_requests().1, vec![3, 2]);
        assert_eq!(third.workspaces[&ws3].tree.shape(), Some(shape));
    }
    use crate::actions::parse;

    fn two_monitors() -> Wm {
        let a = Rect::new(0, 0, 1920, 1080);
        let b = Rect::new(1920, 0, 1920, 1080);
        Wm::new(
            &[MonitorArea::new("m0", a, a), MonitorArea::new("m1", b, b)],
            Gaps { inner: 0, outer: 0 },
        )
    }

    fn vis(p: &[(WinId, Placement)], w: WinId) -> Option<Rect> {
        p.iter().find(|(x, _)| *x == w).and_then(|(_, pl)| match pl {
            Placement::Visible(r) => Some(*r),
            Placement::Hidden => None,
        })
    }

    fn d(wm: &mut Wm, disp: &str, arg: &str) -> Effects {
        // A bare number: the N-th workspace, as the bar and the overview reach it.
        let index =
            (!arg.is_empty() && arg.chars().all(|c| c.is_ascii_digit())).then(|| WsTarget::Index(arg.parse().unwrap()));
        let a = match (disp, index) {
            ("workspace", Some(t)) => Action::Workspace(t),
            ("movetoworkspace", Some(t)) => Action::MoveToWorkspace(t),
            ("movetoworkspacesilent", Some(t)) => Action::MoveToWorkspaceSilent(t),
            _ => parse(disp, arg).unwrap(),
        };
        let fx = wm.dispatch(&a);
        if let Some(f) = fx.focus {
            wm.on_focus(f);
        }
        wm.settle();
        wm.placements();
        fx
    }

    #[test]
    fn existing_and_empty_workspace_targets() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        wm.on_focus(1);
        let pos = |wm: &Wm| wm.ws_position(wm.current_ws()).map(|p| (p.1, p.2));
        // e+1: only to a workspace that exists.
        d(&mut wm, "workspace", "e+1");
        assert_eq!(pos(&wm), Some((1, 1)));
        // +1 creates the next one; from an empty workspace, neither e+1 nor `empty` creates another.
        d(&mut wm, "workspace", "+1");
        assert_eq!(pos(&wm), Some((2, 2)));
        d(&mut wm, "workspace", "e+1");
        d(&mut wm, "workspace", "empty");
        assert_eq!(pos(&wm), Some((2, 2)));
        // e-1 goes back to the existing one.
        d(&mut wm, "workspace", "e-1");
        assert_eq!(pos(&wm), Some((1, 1)));
    }

    #[test]
    fn mouse_bind_to_an_empty_workspace_of_the_other_monitor() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        wm.add_window(2, false, Rect::new(2020, 100, 500, 500), AddPlace::ByRect);
        wm.on_focus(1);
        let before = wm.monitors[1].active_ws;
        // As the shell does for a mouse bind: the monitor under the cursor first, then the action.
        let mut fx = wm.focus_monitor_at(2500, 500);
        fx.merge(wm.dispatch(&parse("workspace", "+1").unwrap()));
        assert_ne!(wm.monitors[1].active_ws, before);
        // Not the window left behind: focusing it would switch back.
        assert_eq!(fx.focus, None);
    }

    #[test]
    fn a_snapshot_shows_its_workspaces_on_every_monitor_again() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        wm.add_window(2, false, Rect::new(2020, 100, 500, 500), AddPlace::ByRect);
        // m1 shows a 2nd workspace (window 3), focus on m0.
        wm.on_focus(2);
        d(&mut wm, "workspace", "2");
        wm.add_window(3, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(1);
        let shown = (wm.monitors[0].active_ws, wm.monitors[1].active_ws);
        d(&mut wm, "savesnapshot", "1");
        // Both monitors elsewhere, focus on m1.
        d(&mut wm, "workspace", "+1");
        wm.add_window(4, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        let fx = d(&mut wm, "snapshot", "1");
        assert_eq!((wm.monitors[0].active_ws, wm.monitors[1].active_ws), shown);
        assert_eq!((wm.focused_monitor, fx.focus), (0, Some(1)));
        // m1's workspace gone (its window closed, then hidden): m1 keeps what it shows.
        d(&mut wm, "workspace", "+1");
        wm.remove_window(4);
        wm.on_focus(2);
        d(&mut wm, "workspace", "1");
        wm.remove_window(3);
        wm.on_focus(1);
        d(&mut wm, "workspace", "2");
        wm.on_focus(2);
        d(&mut wm, "workspace", "2");
        let m1 = wm.monitors[1].active_ws;
        assert_eq!(wm.snapshots[&1], vec![shown.0]);
        d(&mut wm, "snapshot", "1");
        assert_eq!((wm.monitors[0].active_ws, wm.monitors[1].active_ws), (shown.0, m1));
        d(&mut wm, "deletesnapshot", "1");
        assert!(wm.snapshots.is_empty());
    }

    #[test]
    fn a_snapshot_shown_after_an_unplug() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        // Saved from m1, empty; then m0 is unplugged: its workspace joins m1's.
        d(&mut wm, "movefocus", "r");
        d(&mut wm, "savesnapshot", "1");
        let b = Rect::new(1920, 0, 1920, 1080);
        wm.set_monitors(&[MonitorArea::new("m1", b, b)], 0);
        assert_eq!(wm.snapshots[&1].len(), 2);
        // Showing one drops the other, empty.
        d(&mut wm, "snapshot", "1");
        assert!(vis(&wm.placements(), 1).is_some());
    }

    #[test]
    fn rotating_moves_only_the_shown_workspaces() {
        // Monitor indices are not in screen order: 1 is on the left, 0 in the middle, 2 on the right.
        let r = |x| Rect::new(x, 0, 1920, 1080);
        let mons = [
            MonitorArea::new("mid", r(1920), r(1920)),
            MonitorArea::new("left", r(0), r(0)),
            MonitorArea::new("right", r(3840), r(3840)),
        ];
        let mut wm = Wm::new(&mons, Gaps { inner: 0, outer: 0 });
        for (w, x) in [(1, 0), (2, 1920), (3, 3840)] {
            wm.add_window(w, false, Rect::new(x + 100, 100, 500, 500), AddPlace::ByRect);
        }
        // The left monitor shows its 2nd workspace (window 4, minimized 5); window 1 stays on its 1st.
        wm.on_focus(1);
        d(&mut wm, "workspace", "2");
        wm.add_window(4, false, Rect::default(), AddPlace::Focused);
        wm.add_window(5, false, Rect::default(), AddPlace::Focused);
        wm.set_minimized(5, true);
        let (left_ws, first_left) = (wm.monitors[1].active_ws, wm.monitors[1].channel[0]);
        let right_ws = wm.monitors[2].active_ws;
        // The right workspace goes around: it leaves past the right edge (3 monitors further).
        assert_eq!(d(&mut wm, "rotateworkspaces", "+1").wrap, Some((right_ws, 5760)));
        let p = wm.placements();
        let x = |w| vis(&p, w).map(|r| r.x / 1920);
        assert_eq!((x(4), x(2), x(3), x(1)), (Some(1), Some(2), Some(0), None));
        assert_eq!(wm.workspaces[&wm.windows[&5].ws].monitor, 0);
        // The right workspace took the 2nd slot of the left channel; the 1st did not move.
        assert_eq!(wm.monitors[1].channel[0], first_left);
        assert_eq!(wm.ws_position(wm.monitors[1].active_ws), Some((1, 2, 2)));
        // Back: the left one (the old right one) leaves past the left edge.
        assert_eq!(d(&mut wm, "rotateworkspaces", "-1").wrap, Some((right_ws, -5760)));
        assert_eq!(wm.monitors[1].active_ws, left_ws);
    }

    #[test]
    fn swapping_keeps_pinned_windows_and_survives_a_monitor_change() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        wm.add_window(2, true, Rect::new(200, 200, 300, 300), AddPlace::ByRect);
        wm.on_focus(2);
        d(&mut wm, "pin", "");
        let pinned_at = wm.windows[&2].float_rect;
        let (a, b) = (wm.monitors[0].active_ws, wm.monitors[1].active_ws);
        wm.on_focus(1);
        wm.swap_shown_ws(0, 1);
        assert_eq!((wm.monitors[0].active_ws, wm.monitors[1].active_ws), (b, a));
        assert_eq!(wm.focused_monitor, 1);
        assert_eq!(wm.workspaces[&wm.windows[&2].ws].monitor, 0);
        assert_eq!(wm.windows[&2].float_rect, pinned_at);
        // A monitor change (taskbar, DPI) does not send it back to its old monitor.
        let areas: Vec<MonitorArea> = wm
            .monitors
            .iter()
            .map(|m| MonitorArea::new(m.key.clone(), m.work, m.full))
            .collect();
        wm.set_monitors(&areas, 0);
        assert_eq!(wm.monitors[1].active_ws, a);
    }

    #[test]
    fn cyclenext_wraps_around() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        }
        let order = wm.workspaces[&wm.current_ws()].tree.windows();
        wm.on_focus(order[2]);
        d(&mut wm, "cyclenext", "");
        assert_eq!(wm.focused, Some(order[0]));
        d(&mut wm, "cyclenext", "prev");
        assert_eq!(wm.focused, Some(order[2]));
    }

    #[test]
    fn cyclefloating_turns_the_pile() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, true, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        }
        let ws = wm.current_ws();
        assert_eq!(wm.workspaces[&ws].floating, vec![1, 2, 3]);
        // The focused one counts as the top of the pile.
        wm.on_focus(2);
        d(&mut wm, "cyclefloating", "");
        assert_eq!(wm.workspaces[&ws].floating, vec![2, 1, 3]);
        assert_eq!(wm.focused, Some(3));
        d(&mut wm, "cyclefloating", "prev");
        assert_eq!(wm.workspaces[&ws].floating, vec![1, 3, 2]);
        assert_eq!(wm.focused, Some(2));
    }

    #[test]
    fn the_pile_keeps_the_order_of_the_focus() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, true, Rect::new(100, 100, 500, 500), AddPlace::Focused);
            wm.on_focus(w);
        }
        let ws = wm.current_ws();
        wm.on_focus(1);
        wm.on_focus(2);
        assert_eq!(wm.workspaces[&ws].floating, vec![3, 1, 2]);
        // The one right under it comes next, closed or minimized.
        assert_eq!(wm.set_minimized(2, true).focus, Some(1));
        wm.set_minimized(2, false);
        wm.on_focus(2);
        assert_eq!(wm.remove_window(2).focus, Some(1));
        // `cyclenext` goes through them all both ways, whatever the pile.
        wm.add_window(4, true, Rect::new(100, 100, 500, 500), AddPlace::Focused);
        for (arg, seen) in [("", [3, 4, 1]), ("prev", [4, 3, 1])] {
            for w in seen {
                d(&mut wm, "cyclenext", arg);
                assert_eq!(wm.focused, Some(w));
                wm.on_focus(w);
            }
        }
        // As last used too when a workspace goes back to `floating`.
        for w in [4, 1, 3] {
            wm.on_focus(w);
            d(&mut wm, "togglefloating", "");
        }
        wm.on_focus(4);
        d(&mut wm, "layout", "floating");
        assert_eq!(wm.workspaces[&ws].floating, vec![1, 3, 4]);
    }

    #[test]
    fn startup_assigns_by_monitor() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 500, 500), AddPlace::ByRect);
        wm.add_window(2, false, Rect::new(2000, 100, 500, 500), AddPlace::ByRect);
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(Rect::new(0, 0, 1920, 1080)));
        assert_eq!(vis(&p, 2), Some(Rect::new(1920, 0, 1920, 1080)));
        assert_eq!(wm.windows[&2].ws, 2);
    }

    #[test]
    fn ws_layout_of_a_hidden_workspace_matches_its_placements() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.add_window(3, true, Rect::new(10, 10, 300, 200), AddPlace::Focused);
        let shown = wm.placements();
        let before: Vec<(WinId, Rect)> = [1, 2, 3].iter().map(|w| (*w, vis(&shown, *w).unwrap())).collect();
        d(&mut wm, "workspace", "2");
        // Hidden now: same rects, floating window last (on top).
        let l = wm.ws_layout(1);
        assert_eq!(l.len(), 3);
        assert_eq!(l[2].0, 3);
        for (w, r) in before {
            assert_eq!(l.iter().find(|x| x.0 == w).map(|x| x.1), Some(r));
        }
        // Nothing changed by asking.
        assert_ne!(wm.current_ws(), 1);
        assert!(vis(&wm.placements(), 1).is_none());
    }

    #[test]
    fn new_window_splits_the_tile_under_the_mouse() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
        }
        let shown = wm.placements();
        let r1 = vis(&shown, 1).unwrap();
        assert_eq!(wm.window_at(r1.x + 10, r1.y + 10), Some(1));
        let next_to = |wm: &Wm, w: WinId| {
            let order = wm.workspaces[&wm.current_ws()].tree.windows();
            order[order.iter().position(|x| *x == w).unwrap() + 1]
        };
        // Focus on 2, mouse in 1's top-left corner: the new window goes before 1 (left or top).
        wm.on_focus(2);
        wm.add_window_at(
            4,
            false,
            Rect::default(),
            AddPlace::Focused,
            Some((r1.x + 10, r1.y + 10)),
        );
        assert_eq!(next_to(&wm, 4), 1);
        // No mouse: the focused window is split, the new one after it, as before.
        wm.add_window_at(5, false, Rect::default(), AddPlace::Focused, None);
        assert_eq!(next_to(&wm, 2), 5);
    }

    #[test]
    fn a_floating_window_tiles_again_where_it_floats() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
        }
        let ws = wm.current_ws();
        wm.on_focus(3);
        d(&mut wm, "togglefloating", "");
        let shown = wm.placements();
        let (r1, r2) = (vis(&shown, 1).unwrap(), vis(&shown, 2).unwrap());
        // Centre over the top-left part of 1: it goes before 1.
        wm.windows.get_mut(&3).unwrap().float_rect = Rect::new(r1.x, r1.y, 200, 200);
        wm.placements();
        d(&mut wm, "togglefloating", "");
        assert_eq!(wm.workspaces[&ws].tree.windows(), vec![3, 1, 2]);
        // Centre past the bottom-right corner of 2 (off its monitor): the nearest tile, 2, after it.
        d(&mut wm, "togglefloating", "");
        wm.windows.get_mut(&3).unwrap().float_rect = Rect::new(r2.right() + 100, r2.bottom() - 50, 200, 200);
        wm.placements();
        d(&mut wm, "togglefloating", "");
        assert_eq!(wm.workspaces[&ws].tree.windows(), vec![1, 2, 3]);
    }

    #[test]
    fn window_at_sees_floating_then_fullscreen_windows_first() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.add_window(3, true, Rect::new(100, 100, 300, 200), AddPlace::Focused);
        let r1 = vis(&wm.placements(), 1).unwrap();
        // Over the floating window (above tile 1), then beside it.
        assert_eq!(wm.window_at(150, 150), Some(3));
        assert_eq!(wm.window_at(r1.x + 10, r1.bottom() - 10), Some(1));
        // 2 fullscreen covers 1, whose last rect is still its tile's.
        wm.on_focus(2);
        d(&mut wm, "fullscreen", "");
        wm.placements();
        assert_eq!(wm.window_at(r1.x + 10, r1.bottom() - 10), Some(2));
    }

    #[test]
    fn send_to_ws_moves_without_showing() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        wm.placements();
        // To a new workspace: the focus goes to the other window, the shown workspace stays.
        let new = wm.send_to_ws(2, None, 0).unwrap();
        assert_eq!(wm.windows[&2].ws, new);
        assert_eq!(wm.current_ws(), 1);
        assert_eq!(wm.focused, Some(1));
        assert_eq!(wm.monitors[0].channel, vec![1, new]);
        assert!(vis(&wm.placements(), 2).is_none());
        // Back: its emptied workspace is collected.
        assert_eq!(wm.send_to_ws(2, Some(1), 0), Some(1));
        assert!(!wm.workspaces.contains_key(&new));
        assert_eq!(wm.monitors[0].channel, vec![1]);
        assert_eq!(wm.send_to_ws(2, Some(99), 0), None);
        assert_eq!(wm.send_to_ws(42, Some(1), 0), None);
    }

    #[test]
    fn a_minimized_window_is_sent_as_it_is() {
        let mut wm = two_monitors();
        for w in [1, 2, 3] {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
        }
        wm.set_minimized(2, true);
        let new = wm.send_to_ws(2, None, 0).unwrap();
        assert!(wm.windows[&2].minimized && wm.windows[&2].ws == new);
        // Nothing of it is left where it was, and it comes back where it is now.
        assert_eq!(wm.workspaces[&1].tree.places(), vec![1, 3]);
        wm.set_minimized(2, false);
        assert_eq!(wm.workspaces[&new].tree.windows(), vec![2]);
        assert!(vis(&wm.placements(), 2).is_none());
        // A pinned one is on all of them already.
        wm.toggle_pin(1);
        assert_eq!(wm.send_to_ws(1, Some(new), 0), None);
    }

    #[test]
    fn a_window_keeps_its_line_in_the_list() {
        let mut wm = two_monitors();
        for w in [5, 2, 9] {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
        }
        wm.add_window(7, true, Rect::new(10, 10, 300, 200), AddPlace::Focused);
        wm.add_window(1, true, Rect::new(50, 50, 300, 200), AddPlace::Focused);
        let list = vec![5, 2, 9, 1, 7];
        assert_eq!(wm.ws_windows(1), list);
        for w in [2, 7] {
            wm.set_minimized(w, true);
            wm.on_focus(1);
            assert_eq!(wm.ws_windows(1), list);
        }
        wm.set_minimized(2, false);
        assert_eq!(wm.ws_windows(1), list);
        // Nor in `focus` mode, which minimizes the other tiles.
        wm.on_focus(9);
        d(&mut wm, "focus", "");
        assert!(wm.windows[&5].minimized);
        assert_eq!(wm.ws_windows(1), list);
        assert!(wm.ws_windows(99).is_empty());
    }

    #[test]
    fn a_window_without_the_focus_floats_and_tiles() {
        let mut wm = two_monitors();
        for w in [1, 2] {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
        }
        wm.placements();
        assert!(wm.toggle_floating(1));
        assert!(wm.windows[&1].floating && wm.focused == Some(2));
        wm.toggle_pin(1);
        assert!(wm.toggle_floating(1));
        assert!(!wm.windows[&1].floating && !wm.windows[&1].pinned);
        // Minimized, and on a workspace not shown: so it is once back.
        let hidden = wm.send_to_ws(1, None, 0).unwrap();
        wm.set_minimized(1, true);
        assert!(wm.toggle_floating(1));
        wm.set_minimized(1, false);
        assert_eq!(wm.workspaces[&hidden].floating, vec![1]);
        assert!(wm.workspaces[&hidden].tree.places().is_empty());
        assert!(!wm.toggle_floating(42));
    }

    #[test]
    fn take_out_keeps_the_workspace_of_a_lone_window() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        let hidden = wm.send_to_ws(2, None, 0).unwrap();
        assert_eq!(wm.monitors[0].channel, vec![1, hidden]);
        // Alone on a hidden workspace: taken out and added back at the same place.
        assert_eq!(wm.take_out(2), Some(hidden));
        assert!(wm.workspaces.contains_key(&hidden));
        assert!(wm.add_window(2, false, Rect::default(), AddPlace::Ws(hidden)));
        wm.gc_ws(hidden);
        assert_eq!(wm.windows[&2].ws, hidden);
        assert_eq!(wm.monitors[0].channel, vec![1, hidden]);
        // Placed elsewhere instead: the emptied workspace goes.
        assert_eq!(wm.take_out(2), Some(hidden));
        assert!(wm.add_window(2, false, Rect::default(), AddPlace::Ws(1)));
        wm.gc_ws(hidden);
        assert_eq!(wm.monitors[0].channel, vec![1]);
    }

    #[test]
    fn workspace_switch_hides_and_gc() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(0, 0, 10, 10), AddPlace::Focused);
        wm.on_focus(1);
        wm.placements();
        d(&mut wm, "workspace", "3");
        let p = wm.placements();
        assert_eq!(vis(&p, 1), None);
        assert_eq!(wm.current_ws(), 3);
        assert_eq!(wm.focused, None);
        // Empty ws 3 is collected when leaving it.
        d(&mut wm, "workspace", "1");
        assert!(!wm.workspaces.contains_key(&3));
        assert_eq!(wm.focused, Some(1));
    }

    #[test]
    fn unpinning_puts_the_window_back_as_it_was() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.add_window(3, true, Rect::new(0, 0, 300, 200), AddPlace::Focused);
        wm.placements();
        // Tiled: pinning floats it, unpinning tiles it again.
        wm.on_focus(2);
        d(&mut wm, "pin", "");
        assert!(wm.windows[&2].floating && wm.windows[&2].pinned);
        d(&mut wm, "workspace", "2");
        d(&mut wm, "pin", "");
        assert!(!wm.windows[&2].floating && !wm.windows[&2].pinned);
        // Floating already: it stays floating.
        d(&mut wm, "workspace", "1");
        wm.on_focus(3);
        d(&mut wm, "pin", "");
        d(&mut wm, "pin", "");
        assert!(wm.windows[&3].floating && !wm.windows[&3].pinned);
    }

    #[test]
    fn pinned_window_follows_the_monitor_workspace() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        wm.placements();
        // Pinning a tiled window floats it.
        d(&mut wm, "pin", "");
        assert!(wm.windows[&2].floating && wm.windows[&2].pinned);
        let first = wm.current_ws();
        // Window 1 is left alone on workspace 1; switch to workspace 2: 2 comes along.
        d(&mut wm, "workspace", "2");
        assert_ne!(wm.current_ws(), first);
        assert_eq!(wm.windows[&2].ws, wm.current_ws());
        assert_eq!(wm.windows[&1].ws, first);
        let p = wm.placements();
        assert!(vis(&p, 2).is_some());
        assert_eq!(vis(&p, 1), None);
        // The other monitor's workspaces do not take it.
        let other = wm.monitors[1].active_ws;
        d(&mut wm, "focusmonitor", "+1");
        assert_ne!(wm.windows[&2].ws, other);
        // Tiling it again unpins it.
        wm.on_focus(2);
        d(&mut wm, "togglefloating", "");
        assert!(!wm.windows[&2].pinned);
        // Unpinned, it stays behind.
        let here = wm.windows[&2].ws;
        d(&mut wm, "focusmonitor", "-1");
        d(&mut wm, "workspace", "1");
        assert_eq!(wm.windows[&2].ws, here);
    }

    #[test]
    fn a_minimized_pinned_window_follows_the_monitor_asked() {
        let mut wm = two_monitors();
        wm.add_window(2, false, Rect::new(100, 100, 400, 300), AddPlace::Focused);
        wm.on_focus(2);
        d(&mut wm, "pin", "");
        let (a, b) = (wm.monitors[0].work, wm.monitors[1].work);
        let rect = wm.windows[&2].float_rect;
        // Shown, it stays on its monitor.
        assert!(!wm.pins_follow_monitor(1));
        wm.set_minimized(2, true);
        assert!(wm.pins_follow_monitor(1));
        assert_eq!(wm.windows[&2].ws, wm.monitors[1].active_ws);
        assert_eq!(wm.windows[&2].float_rect, rect.translate(b.x - a.x, b.y - a.y));
        assert!(!wm.pins_follow_monitor(1));
    }

    #[test]
    fn minimizing_the_focused_window_moves_the_focus() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, true, Rect::new(10, 10, 300, 200), AddPlace::Focused);
        wm.on_focus(1);
        wm.on_focus(2);
        // Pinned, alone on a new workspace.
        d(&mut wm, "pin", "");
        d(&mut wm, "workspace", "2");
        assert_eq!(wm.focused, Some(2));
        let fx = wm.set_minimized(2, true);
        // Nothing else on this workspace: no focus (window 1 is on the hidden workspace).
        assert_eq!(wm.focused, None);
        assert_eq!(fx.focus, None);
        // Back on workspace 1 with both: minimizing 2 focuses 1.
        wm.set_minimized(2, false);
        d(&mut wm, "workspace", "1");
        wm.on_focus(2);
        let fx = wm.set_minimized(2, true);
        assert_eq!(fx.focus, Some(1));
    }

    #[test]
    fn minimizing_a_floating_window_focuses_the_one_below() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        for w in [2, 3, 4] {
            wm.add_window(w, true, Rect::new(10, 10, 300, 200), AddPlace::Focused);
        }
        // The tile was focused after 2 and 3: they still show above it, 3 on top.
        for w in [2, 3, 1, 4] {
            wm.on_focus(w);
        }
        assert_eq!(wm.set_minimized(4, true).focus, Some(3));
        assert_eq!(wm.set_minimized(3, true).focus, Some(2));
        assert_eq!(wm.set_minimized(2, true).focus, Some(1));
        // A tile minimized: the last window focused, as before.
        wm.set_minimized(2, false);
        wm.add_window(5, false, Rect::default(), AddPlace::Focused);
        for w in [2, 1, 5] {
            wm.on_focus(w);
        }
        assert_eq!(wm.set_minimized(5, true).focus, Some(1));
        // Under a fullscreen window, the floating ones do not show.
        wm.set_minimized(3, false);
        wm.set_fullscreen(1, true);
        for w in [1, 3] {
            wm.on_focus(w);
        }
        assert_eq!(wm.set_minimized(3, true).focus, Some(1));
    }

    #[test]
    fn move_to_workspace_follows() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        wm.placements();
        d(&mut wm, "movetoworkspace", "4");
        // Past the end of the channel: a new workspace is appended (position 2).
        assert_eq!(wm.ws_position(wm.current_ws()), Some((0, 2, 2)));
        assert_eq!(wm.focused, Some(2));
        let p = wm.placements();
        assert_eq!(vis(&p, 2), Some(Rect::new(0, 0, 1920, 1080)));
        assert_eq!(vis(&p, 1), None);
        d(&mut wm, "workspace", "previous");
        assert_eq!(wm.current_ws(), 1);
    }

    #[test]
    fn monitor_unplug_and_replug() {
        let a = Rect::new(0, 0, 1920, 1080);
        let b = Rect::new(1920, 0, 1920, 1080);
        let both = vec![MonitorArea::new("A", a, a), MonitorArea::new("B", b, b)];
        let mut wm = Wm::new(&both, Gaps { inner: 0, outer: 0 });
        wm.add_window(1, false, Rect::new(10, 10, 10, 10), AddPlace::ByRect);
        wm.add_window(2, false, Rect::new(2000, 10, 10, 10), AddPlace::ByRect);
        wm.add_window(3, true, Rect::new(2100, 100, 400, 300), AddPlace::ByRect);
        wm.on_focus(2);
        wm.placements();
        let ws_b = wm.windows[&2].ws;
        // Unplug B: its workspace moves to A, inactive (A keeps showing window 1).
        wm.set_monitors(&both[..1], 0);
        let p = wm.placements();
        assert_eq!(wm.monitors.len(), 1);
        assert_eq!(wm.workspaces[&ws_b].monitor, 0);
        assert_eq!(vis(&p, 1), Some(a));
        assert_eq!(vis(&p, 2), None, "hidden on an inactive workspace of A");
        assert_eq!(wm.focused_monitor, 0);
        assert_eq!(wm.monitors[0].channel.len(), 2);
        // The floating window was brought inside A.
        let fr = wm.windows[&3].float_rect;
        assert!(a.contains(fr.x, fr.y) && fr.right() <= a.right());
        // Replug B: its workspace goes home and is shown there again.
        wm.set_monitors(&both, 0);
        let p = wm.placements();
        assert_eq!(wm.workspaces[&ws_b].monitor, 1);
        assert_eq!(wm.monitors[1].active_ws, ws_b);
        assert_eq!(vis(&p, 2), Some(b));
        assert_eq!(vis(&p, 1), Some(a));
        assert_eq!(wm.monitors[0].channel.len(), 1);
        // Resolution change of A: same workspace, new geometry.
        let a2 = Rect::new(0, 0, 2560, 1440);
        let b2 = Rect::new(2560, 0, 1920, 1080);
        let moved = vec![MonitorArea::new("A", a2, a2), MonitorArea::new("B", b2, b2)];
        wm.set_monitors(&moved, 0);
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(a2));
        // A brand-new monitor gets a fresh empty workspace.
        let mut three = moved.clone();
        let c = Rect::new(4480, 0, 800, 600);
        three.push(MonitorArea::new("C", c, c));
        wm.set_monitors(&three, 0);
        assert_eq!(wm.monitors[2].channel.len(), 1);
        assert!(wm.is_ws_empty(wm.monitors[2].active_ws));
    }

    #[test]
    fn a_monitor_plugged_back_is_as_it_was() {
        let (a, b) = (Rect::new(0, 0, 1920, 1080), Rect::new(1920, 0, 1920, 1080));
        let both = [MonitorArea::new("m0", a, a), MonitorArea::new("m1", b, b)];
        let mut wm = Wm::new(&both, Gaps { inner: 0, outer: 0 });
        wm.add_window(1, false, a, AddPlace::ByRect);
        wm.add_window(2, false, b, AddPlace::ByRect);
        wm.on_focus(2);
        let first = wm.monitors[1].active_ws;
        // A third workspace between its two first ones, which it shows.
        for w in [3, 4] {
            let ws = wm.create_ws_after(first);
            wm.show_ws(ws, &mut Effects::default());
            wm.add_window(w, false, b, AddPlace::ByRect);
            wm.on_focus(w);
        }
        let (order, shown) = (wm.monitors[1].channel.clone(), wm.monitors[1].active_ws);
        assert!(order.len() == 3 && order[1] == shown && !order.is_sorted());
        wm.set_monitors(&both[..1], 0);
        wm.on_focus(1);
        wm.set_monitors(&both, 0);
        assert_eq!((&wm.monitors[1].channel, wm.monitors[1].active_ws), (&order, shown));
        // (Focused in that order: 2, 3, 4, 1.)
        assert_eq!(wm.focused_last(&[2, 3]), Some(3));
        assert_eq!((wm.focused_last(&[8, 9]), wm.focused_last(&[])), (Some(8), None));
    }

    #[test]
    fn a_pinned_window_is_never_hidden() {
        let (a, b) = (Rect::new(0, 0, 1920, 1080), Rect::new(1920, 0, 1920, 1080));
        let mut wm = two_monitors();
        wm.add_window(1, false, a, AddPlace::ByRect);
        wm.add_window(2, false, b, AddPlace::ByRect);
        wm.add_window(3, true, Rect::new(2100, 100, 400, 300), AddPlace::ByRect);
        wm.on_focus(3);
        d(&mut wm, "pin", "");
        // Its monitor unplugged: on the workspace shown, unlike the window tiled beside it.
        wm.set_monitors(&[MonitorArea::new("m0", a, a)], 0);
        let p = wm.placements();
        assert!(vis(&p, 3).is_some_and(|r| a.contains(r.x, r.y)) && vis(&p, 2).is_none());
        // Not sent out of sight either.
        wm.on_focus(3);
        let before = wm.workspaces.len();
        d(&mut wm, "movetoworkspacesilent", "+7");
        assert!(vis(&wm.placements(), 3).is_some());
        assert_eq!((wm.workspaces.len(), wm.focused), (before, Some(3)));
    }

    #[test]
    fn tiles_keep_their_minimum_on_a_smaller_monitor() {
        let (small, large) = (Rect::new(0, 0, 1920, 1200), Rect::new(1920, 0, 2560, 1440));
        let both = [MonitorArea::new("S", small, small), MonitorArea::new("L", large, large)];
        let mut wm = Wm::new(&both, Gaps { inner: 0, outer: 0 });
        for w in [1, 2] {
            wm.add_window(w, false, large, AddPlace::ByRect);
            wm.set_min_size(w, (1100, 600));
            wm.on_focus(w);
        }
        wm.settle();
        let (ws, before) = (wm.windows[&1].ws, wm.placements());
        // Hidden meanwhile, the workspace comes back as it was.
        wm.set_monitors(&both[..1], 0);
        wm.settle();
        wm.set_monitors(&both, 0);
        wm.settle();
        assert_eq!(wm.placements(), before);
        // Shown on the small monitor: no room side by side.
        wm.set_monitors(&both[..1], 0);
        wm.show_ws(ws, &mut Effects::default());
        wm.settle();
        let p = wm.placements();
        for w in [1, 2] {
            let r = vis(&p, w).unwrap();
            assert!(r.w >= 1100 && r.h >= 600 && r.right() <= 1920, "{w}: {r:?}");
        }
        // Back on the large one, both are tiled again.
        wm.set_monitors(&both, 0);
        wm.settle();
        assert!([1, 2].iter().all(|w| !wm.windows[w].floating));
    }

    #[test]
    fn minimized_floating_window_follows_its_work_area() {
        // The bar reserving its space after the session was restored (startup).
        let full = Rect::new(0, 0, 1920, 1080);
        let mut wm = Wm::new(&[MonitorArea::new("A", full, full)], Gaps { inner: 0, outer: 0 });
        wm.add_window(1, true, Rect::new(100, 100, 400, 300), AddPlace::ByRect);
        wm.set_minimized(1, true);
        let work = Rect::new(0, 38, 1920, 1042);
        wm.set_monitors(&[MonitorArea::new("A", work, full)], 0);
        assert_eq!(wm.windows[&1].float_rect, Rect::new(100, 138, 400, 300));
    }

    #[test]
    fn workspace_with_only_minimized_windows_survives() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(10, 10, 10, 10), AddPlace::Focused);
        wm.on_focus(1);
        d(&mut wm, "workspace", "+1");
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        let ws2 = wm.current_ws();
        wm.set_minimized(2, true);
        d(&mut wm, "workspace", "-1");
        assert!(
            wm.workspaces.contains_key(&ws2),
            "minimized windows keep their workspace alive"
        );
        assert_eq!(wm.monitors[0].channel.len(), 2);
        // Restoring it brings it back into its own workspace's layout.
        wm.set_minimized(2, false);
        assert!(wm.workspaces[&ws2].tree.contains(2));
    }

    #[test]
    fn emptied_workspace_survives_until_left() {
        let mut wm = two_monitors();
        let pos = |wm: &Wm| wm.ws_position(wm.current_ws()).map(|p| (p.1, p.2));
        // #1 with window 1, #2 with window 2; stand on #2.
        wm.add_window(1, false, Rect::new(10, 10, 10, 10), AddPlace::Focused);
        wm.on_focus(1);
        d(&mut wm, "workspace", "+1");
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        assert_eq!(pos(&wm), Some((2, 2)));
        // Close every window of #2: we stay on #2, it still exists (empty).
        let fx = wm.remove_window(2);
        assert_eq!(fx.focus, None);
        assert!(fx.slides.is_empty());
        assert_eq!(pos(&wm), Some((2, 2)));
        // Open a new window there, leave: #2 survives.
        wm.add_window(3, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(3);
        d(&mut wm, "workspace", "-1");
        assert_eq!(pos(&wm), Some((1, 2)));
        d(&mut wm, "workspace", "+1");
        assert_eq!(pos(&wm), Some((2, 2)));
        // Empty it again and leave: now it is destroyed.
        wm.remove_window(3);
        assert_eq!(pos(&wm), Some((2, 2)));
        d(&mut wm, "workspace", "-1");
        assert_eq!(pos(&wm), Some((1, 1)));
    }

    #[test]
    fn channel_rules() {
        let mut wm = two_monitors();
        let pos = |wm: &Wm| wm.ws_position(wm.current_ws()).map(|p| (p.1, p.2));
        // Empty current workspace: "next" does not create anything.
        d(&mut wm, "workspace", "+1");
        assert_eq!(pos(&wm), Some((1, 1)));
        // Butée at the start, no wrap.
        d(&mut wm, "workspace", "-1");
        assert_eq!(pos(&wm), Some((1, 1)));
        // With a window: next creates #2 and goes there.
        wm.add_window(1, false, Rect::new(10, 10, 10, 10), AddPlace::Focused);
        wm.on_focus(1);
        let fx = d(&mut wm, "workspace", "+1");
        assert_eq!(pos(&wm), Some((2, 2)));
        assert_eq!(
            fx.slides,
            vec![Slide {
                monitor: 0,
                direction: 1
            }]
        );
        // #2 is empty: next stays.
        d(&mut wm, "workspace", "+1");
        assert_eq!(pos(&wm), Some((2, 2)));
        // Fill #2, create #3 and fill it.
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        d(&mut wm, "workspace", "+1");
        wm.add_window(3, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(3);
        assert_eq!(pos(&wm), Some((3, 3)));
        // Empty #2 (close its window) then leave it: deleted, channel closes up.
        d(&mut wm, "workspace", "-1");
        assert_eq!(pos(&wm), Some((2, 3)));
        wm.remove_window(2);
        let fx = d(&mut wm, "workspace", "-1");
        assert_eq!(
            fx.slides,
            vec![Slide {
                monitor: 0,
                direction: -1
            }]
        );
        assert_eq!(pos(&wm), Some((1, 2)));
        d(&mut wm, "workspace", "+1");
        assert_eq!(wm.windows[&3].ws, wm.current_ws());
        assert_eq!(pos(&wm), Some((2, 2)));
        // Second monitor has its own independent channel.
        assert_eq!(wm.monitors[1].channel.len(), 1);
        // Mouse wheel on the other monitor acts there.
        wm.focus_monitor_at(2500, 500);
        assert_eq!(wm.focused_monitor, 1);
        d(&mut wm, "workspace", "+1");
        assert_eq!(wm.monitors[1].channel.len(), 1);
    }

    #[test]
    fn focus_moves_across_monitors() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 50, 50), AddPlace::ByRect);
        wm.add_window(2, false, Rect::new(2000, 100, 50, 50), AddPlace::ByRect);
        wm.on_focus(1);
        wm.placements();
        d(&mut wm, "movefocus", "r");
        assert_eq!(wm.focused, Some(2));
        assert_eq!(wm.focused_monitor, 1);
        // Focusing a window on a hidden workspace switches to it.
        d(&mut wm, "movetoworkspacesilent", "5");
        let ws = wm.windows[&2].ws;
        assert_eq!(wm.ws_position(ws), Some((1, 2, 2)));
        let fx = wm.on_focus(2);
        assert!(fx.relayout);
        assert_eq!(wm.monitors[1].active_ws, ws);
    }

    #[test]
    fn the_last_focused_floating_window_is_the_one_to_come_back_to() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 50, 50), AddPlace::ByRect);
        wm.add_window(2, true, Rect::new(2000, 100, 50, 50), AddPlace::ByRect);
        // Alone on its monitor, the focus on the other one.
        wm.on_focus(2);
        assert_eq!(wm.floating_back(1), None);
        wm.on_focus(1);
        assert_eq!(wm.floating_back(1), Some(2));
        assert_eq!(wm.floating_back(0), None);
        // Still focused, but the mouse went over an empty area of the other monitor.
        wm.on_focus(2);
        wm.focused_monitor = 0;
        assert_eq!(wm.floating_back(1), Some(2));
        // A tiled window had the focus last there.
        wm.add_window(3, false, Rect::new(2000, 100, 50, 50), AddPlace::ByRect);
        wm.on_focus(3);
        wm.on_focus(1);
        assert_eq!(wm.floating_back(1), None);
        // Minimized, it is not restored.
        wm.on_focus(2);
        wm.on_focus(1);
        wm.set_minimized(2, true);
        assert_eq!(wm.floating_back(1), None);
    }

    #[test]
    fn move_window_to_other_monitor_and_back() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(100, 100, 50, 50), AddPlace::ByRect);
        wm.on_focus(1);
        wm.placements();
        d(&mut wm, "movewindow", "r");
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(Rect::new(1920, 0, 1920, 1080)));
        d(&mut wm, "movewindow", "l");
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(Rect::new(0, 0, 1920, 1080)));
    }

    #[test]
    fn focus_mode_keeps_one_tile() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
        }
        wm.add_window(9, true, Rect::new(10, 10, 100, 100), AddPlace::Focused);
        let mut before = wm.placements();
        before.sort_by_key(|p| p.0);
        wm.on_focus(2);
        d(&mut wm, "focus", "");
        let min = |wm: &Wm, w| wm.windows[&w].minimized;
        assert!(
            min(&wm, 1) && min(&wm, 3) && !min(&wm, 2) && !min(&wm, 9),
            "floating untouched"
        );
        let (mut out, back) = wm.take_requests();
        out.sort();
        assert_eq!((out, back), (vec![1, 3], vec![]));
        assert_eq!(vis(&wm.placements(), 2), Some(Rect::new(0, 0, 1920, 1080)));
        // One restored takes the place.
        wm.set_minimized(3, false);
        assert!(min(&wm, 2) && !min(&wm, 3));
        assert_eq!(wm.take_requests(), (vec![2], vec![]));
        // A new tile too.
        wm.add_window(4, false, Rect::default(), AddPlace::Focused);
        assert!(min(&wm, 3));
        assert_eq!(wm.take_requests(), (vec![3], vec![]));
        // The tile closed: the last one minimized comes back.
        wm.remove_window(4);
        assert!(!min(&wm, 3));
        assert_eq!(wm.take_requests(), (vec![], vec![3]));
        // A tile come meanwhile, then minimized by the mode, tiles again when it ends.
        wm.add_window(5, false, Rect::default(), AddPlace::Focused);
        wm.set_minimized(3, false);
        assert!(min(&wm, 5));
        wm.take_requests();
        // Minimized by hand, one after the other: they all come round, the mode stays.
        for _ in 0..6 {
            let shown = wm.workspaces[&1].tree.windows();
            assert_eq!(shown.len(), 1);
            wm.set_minimized(shown[0], true);
            wm.take_requests();
            assert!(wm.workspaces[&1].focus.is_some());
        }
        // Off: the others come back, in the tiling as it was.
        let shown = wm.workspaces[&1].tree.windows()[0];
        wm.on_focus(shown);
        d(&mut wm, "focus", "");
        let (out, mut back) = wm.take_requests();
        back.sort();
        assert_eq!(out, vec![]);
        assert_eq!(
            back,
            [1, 2, 3, 5].into_iter().filter(|w| *w != shown).collect::<Vec<_>>()
        );
        assert!(wm.workspaces[&1].tree.contains(5));
        wm.remove_window(5);
        let mut after = wm.placements();
        after.sort_by_key(|p| p.0);
        assert_eq!(after, before);
    }

    #[test]
    fn focus_mode_stays_without_windows() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        d(&mut wm, "focus", "");
        // Minimized by hand: 1 comes back, then 2 when 1 closes; then nothing is left to come back.
        wm.set_minimized(2, true);
        assert!(!wm.windows[&1].minimized && wm.workspaces[&1].focus.is_some());
        wm.remove_window(1);
        assert!(!wm.windows[&2].minimized && wm.workspaces[&1].focus.is_some());
        wm.set_minimized(2, true);
        assert_eq!(wm.workspaces[&1].mode(), Mode::Focus);
        // 3 opens then closes: 2, minimized by hand, stays so.
        wm.add_window(3, false, Rect::default(), AddPlace::Focused);
        wm.remove_window(3);
        assert!(wm.windows[&2].minimized);
        // Restored, it takes the place of the one there.
        wm.add_window(3, false, Rect::default(), AddPlace::Focused);
        wm.set_minimized(2, false);
        assert!(wm.windows[&3].minimized && !wm.windows[&2].minimized);
    }

    #[test]
    fn a_workspace_goes_through_the_modes() {
        let mut wm = two_monitors();
        let mode = |wm: &Wm| wm.workspaces[&wm.current_ws()].mode();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
            wm.placements();
        }
        let before = by_window(&mut wm);
        // The large one resized, the others in the stack.
        d(&mut wm, "layout", "");
        wm.on_focus(1);
        d(&mut wm, "resizeactive", "96 0");
        let master = by_window(&mut wm);
        assert_eq!(mode(&wm), Mode::Master);
        assert_eq!(vis(&master, 1), Some(Rect::new(0, 0, 1152, 1080)));
        assert_eq!(vis(&master, 3), Some(Rect::new(1152, 540, 768, 540)));
        // `focus` from there, and back to it as it was; the same mode again changes nothing.
        d(&mut wm, "focus", "");
        assert_eq!((mode(&wm), wm.take_requests().0), (Mode::Focus, vec![2, 3]));
        assert!(!d(&mut wm, "layout", "focus").relayout);
        d(&mut wm, "focus", "");
        assert_eq!((mode(&wm), by_window(&mut wm)), (Mode::Master, master));
        // Round to `dwindle`: its splits as they were, and only on this workspace.
        d(&mut wm, "layout", "focus");
        d(&mut wm, "layout", "");
        d(&mut wm, "layout", "");
        assert_eq!((mode(&wm), by_window(&mut wm)), (Mode::Dwindle, before));
        d(&mut wm, "layout", "master");
        assert_eq!(wm.workspaces[&wm.monitors[1].active_ws].mode(), Mode::Dwindle);
        // A floating window keeps the focus.
        wm.add_window(9, true, FLOAT, AddPlace::Focused);
        wm.on_focus(9);
        assert_eq!(d(&mut wm, "layout", "focus").focus, Some(9));
        assert!(wm.windows[&2].minimized && !wm.windows[&1].minimized);
    }

    #[test]
    fn a_new_workspace_takes_the_default_mode() {
        let mut wm = two_monitors();
        let first = wm.current_ws();
        wm.add_window(9, false, Rect::default(), AddPlace::Focused);
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(1);
        for mode in [Mode::Master, Mode::Scrolling, Mode::Focus, Mode::Floating] {
            wm.default_mode = mode;
            d(&mut wm, "movetoworkspace", "+1");
            assert_eq!(wm.workspaces[&wm.current_ws()].mode(), mode);
            d(&mut wm, "movetoworkspace", "1");
        }
        // Those there keep theirs, and an empty one can change too.
        assert_eq!(wm.workspaces[&first].mode(), Mode::Dwindle);
        wm.remove_window(1);
        wm.remove_window(9);
        d(&mut wm, "focus", "");
        assert_eq!(wm.workspaces[&first].mode(), Mode::Focus);
        open(&mut wm, 2..=3);
        assert!(wm.windows[&2].minimized);
        d(&mut wm, "focus", "");
        assert_eq!(wm.workspaces[&first].tree.len(), 2);
    }

    fn mode_of(wm: &Wm) -> Mode {
        wm.workspaces[&wm.current_ws()].mode()
    }

    #[test]
    fn in_floating_mode_no_window_is_tiled() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
            wm.placements();
        }
        wm.add_window(9, true, FLOAT, AddPlace::Focused);
        let before = by_window(&mut wm);
        // (From `focus`: from the tiles, not all from the only one shown.)
        d(&mut wm, "layout", "focus");
        wm.placements();
        d(&mut wm, "layout", "");
        assert_eq!(mode_of(&wm), Mode::Floating);
        assert!(wm.windows.values().all(|s| s.floating && !s.minimized));
        let free = by_window(&mut wm);
        for w in 1..=3 {
            assert_eq!(vis(&free, w), vis(&before, w).map(|r| r.scale_center(0.85)), "{w}");
        }
        assert_eq!(vis(&free, 9), Some(FLOAT));
        // A new one opens where its application wants, whole on the screen.
        wm.add_window(4, false, Rect::new(1500, 200, 600, 400), AddPlace::Focused);
        wm.settle();
        assert_eq!(vis(&wm.placements(), 4), Some(Rect::new(1320, 200, 600, 400)));
        // None can be tiled there; `focus` only enlarges one; restored, it is where it was.
        wm.on_focus(2);
        assert!(!d(&mut wm, "togglefloating", "").relayout);
        d(&mut wm, "focus", "");
        assert!(wm.is_zoomed(2) && mode_of(&wm) == Mode::Floating);
        d(&mut wm, "focus", "");
        wm.drop_floating(2, FLOAT);
        wm.set_minimized(2, true);
        wm.set_minimized(2, false);
        wm.set_minimized(3, true);
        assert_eq!(vis(&wm.placements(), 2), Some(FLOAT));
        // Out of it: the tiles as they were, the new one among them, and only 9 floats.
        d(&mut wm, "layout", "");
        assert_eq!(mode_of(&wm), Mode::Dwindle);
        assert_eq!(wm.workspaces[&wm.current_ws()].tree.len(), 3);
        wm.remove_window(4);
        wm.set_minimized(3, false);
        assert_eq!(by_window(&mut wm), before);
        // In it again: where it was left.
        d(&mut wm, "layout", "floating");
        assert_eq!(vis(&wm.placements(), 2), Some(FLOAT));
    }

    #[test]
    fn floating_mode_comes_back_after_a_restart() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=3);
        let before = by_window(&mut wm);
        d(&mut wm, "layout", "floating");
        wm.drop_floating(2, FLOAT);
        let free = by_window(&mut wm);
        let shape = wm.workspaces[&wm.current_ws()].tree.shape();
        // Started again (`App::startup`): tiles in another order, then the workspace and its mode.
        let mut again = two_monitors();
        for w in [3, 1, 2] {
            again.add_window(w, false, Rect::default(), AddPlace::Focused);
            again.restore_window(w, false, false, false, false, Some(wm.windows[&w].float_rect));
            again.windows.get_mut(&w).unwrap().arranged = true;
        }
        let ws = again.current_ws();
        again.restore_ws(ws, shape.as_ref(), None, None);
        again.set_mode(ws, Mode::Floating);
        assert_eq!(by_window(&mut again), free);
        d(&mut again, "layout", "dwindle");
        assert_eq!(by_window(&mut again), before);
    }

    #[test]
    fn a_window_floats_or_not_as_the_workspace_it_goes_to() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=3);
        d(&mut wm, "movetoworkspacesilent", "2");
        let (tiled, free) = (wm.monitors[0].channel[0], wm.monitors[0].channel[1]);
        wm.set_mode(free, Mode::Floating);
        let state = |wm: &Wm, w| (wm.windows[&w].ws, wm.windows[&w].floating);
        assert_eq!(state(&wm, 3), (free, true));
        // With the keys, or minimized from the windows panel.
        wm.on_focus(1);
        d(&mut wm, "movetoworkspacesilent", "2");
        assert_eq!(state(&wm, 1), (free, true));
        wm.set_minimized(3, true);
        wm.send_to_ws(3, Some(tiled), 0);
        assert_eq!(state(&wm, 3), (tiled, false));
        wm.set_minimized(3, false);
        assert!(wm.workspaces[&tiled].tree.contains(3));
        // Held with the mouse while the workspace changes: tiled once dropped.
        wm.on_focus(1);
        wm.held = Some(1);
        d(&mut wm, "workspace", "1");
        assert_eq!(state(&wm, 1), (tiled, true));
        wm.held = None;
        wm.drop_floating(1, FLOAT);
        assert_eq!(state(&wm, 1), (tiled, false));
        // A tile dropped on a monitor in that mode, then back.
        let right = wm.monitors[1].active_ws;
        wm.set_mode(right, Mode::Floating);
        wm.placements();
        wm.begin_move(1);
        wm.placements();
        wm.end_move(1, 2500, 500, false);
        assert_eq!(state(&wm, 1), (right, true));
        assert!(vis(&wm.placements(), 1).is_some_and(|r| r.x >= 1920));
        wm.drop_floating(1, FLOAT);
        assert_eq!(state(&wm, 1), (tiled, false));
        assert!(wm.workspaces[&tiled].tree.contains(1));
    }

    #[test]
    fn pinned_in_floating_mode_a_window_is_tiled_once_unpinned_out_of_it() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=2);
        wm.placements();
        d(&mut wm, "layout", "floating");
        let at = vis(&wm.placements(), 2);
        d(&mut wm, "pin", "");
        d(&mut wm, "pin", "");
        assert_eq!(vis(&wm.placements(), 2), at, "unpinned there, it does not move");
        d(&mut wm, "pin", "");
        d(&mut wm, "layout", "dwindle");
        assert!(wm.windows[&2].floating);
        assert_eq!(wm.workspaces[&wm.current_ws()].tree.places(), [1]);
        d(&mut wm, "pin", "");
        assert!(!wm.windows[&2].floating);
    }

    #[test]
    fn in_master_a_window_without_room_floats_until_there_is() {
        let mut wm = two_monitors();
        d(&mut wm, "layout", "master");
        // 400 px high at least: two in the stack.
        open(&mut wm, 1..=4);
        let waiting = |wm: &Wm| {
            wm.windows
                .iter()
                .filter(|(_, s)| s.waiting)
                .map(|(w, _)| *w)
                .collect::<Vec<_>>()
        };
        assert_eq!(waiting(&wm), [4]);
        // There is room for it with the splits, and none back in the stack.
        d(&mut wm, "layout", "dwindle");
        assert_eq!(waiting(&wm), []);
        d(&mut wm, "layout", "master");
        assert_eq!(waiting(&wm), [4]);
        wm.remove_window(2);
        wm.settle();
        assert_eq!(waiting(&wm), []);
        assert!(all_fit(&mut wm));
    }

    /// The columns on the screen, from left to right.
    fn columns(wm: &mut Wm) -> Vec<WinId> {
        wm.settle();
        let mut shown: Vec<(i32, WinId)> = wm
            .placements()
            .into_iter()
            .filter_map(|(w, p)| match p {
                Placement::Visible(r) if !wm.windows[&w].floating => Some((r.x, w)),
                _ => None,
            })
            .collect();
        shown.sort_unstable();
        shown.into_iter().map(|(_, w)| w).collect()
    }

    /// In `scrolling` mode, as many windows, the last one focused.
    fn ribbon(windows: u64) -> Wm {
        let mut wm = two_monitors();
        d(&mut wm, "layout", "scrolling");
        for w in 1..=windows {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
            wm.placements();
        }
        wm
    }

    #[test]
    fn in_scrolling_mode_the_screen_shows_two_whole_columns() {
        let mut wm = ribbon(1);
        assert_eq!(vis(&wm.placements(), 1), Some(Rect::new(0, 0, 1920, 1080)));
        let mut wm = ribbon(4);
        let p = wm.placements();
        let half = |x| Rect::new(x, 0, 960, 1080);
        assert_eq!((vis(&p, 3), vis(&p, 4)), (Some(half(0)), Some(half(960))));
        // The others, hidden, follow on the side: none goes to the other monitor.
        assert!(p.contains(&(1, Placement::Hidden)) && p.contains(&(2, Placement::Hidden)));
        assert_eq!((wm.scrolled[&1], wm.scrolled[&2]), (half(-1920), half(-960)));
        assert!(wm.is_hidden(2) && !wm.is_shown(2) && wm.is_shown(3));
        // The focus scrolls only when it has to.
        let mut at = |dir| {
            let focus = d(&mut wm, "movefocus", dir).focus;
            (focus, columns(&mut wm))
        };
        assert_eq!(at("l"), (Some(3), vec![3, 4]));
        assert_eq!(at("l"), (Some(2), vec![2, 3]));
        assert_eq!(at("l"), (Some(1), vec![1, 2]));
        assert_eq!(at("l"), (None, vec![1, 2]));
        assert_eq!(at("r"), (Some(2), vec![1, 2]));
        // Activated otherwise (Alt+Tab, the dock).
        assert!(wm.on_focus(4).relayout);
        assert_eq!(columns(&mut wm), [3, 4]);
        // At the end: the next monitor.
        d(&mut wm, "movefocus", "r");
        assert_eq!(wm.focused_monitor, 1);
        assert_eq!(columns(&mut wm), [3, 4]);
    }

    #[test]
    fn the_columns_scroll_by_one_and_stay_on_their_monitor() {
        let mut wm = ribbon(4);
        let mut scroll = |way| {
            d(&mut wm, "scrollcolumns", way);
            (columns(&mut wm), wm.focused, wm.focused_monitor)
        };
        // The focus goes to the nearest column only when its own leaves the screen.
        assert_eq!(scroll("-1"), (vec![2, 3], Some(3), 0));
        assert_eq!(scroll("-1"), (vec![1, 2], Some(2), 0));
        assert_eq!(scroll("-1"), (vec![1, 2], Some(2), 0), "the first one");
        assert_eq!(scroll("+1"), (vec![2, 3], Some(2), 0));
        assert_eq!(scroll("+1"), (vec![3, 4], Some(3), 0));
        assert_eq!(scroll("+1"), (vec![3, 4], Some(3), 0), "the last one");
        // Nothing to scroll in fullscreen, nor in the other modes.
        d(&mut wm, "fullscreen", "");
        assert!(!d(&mut wm, "scrollcolumns", "-1").relayout);
        d(&mut wm, "fullscreen", "");
        for mode in ["dwindle", "focus", "scrolling", "floating"] {
            d(&mut wm, "layout", mode);
            wm.placements();
            let fx = d(&mut wm, "scrollcolumns", "-1");
            assert_eq!(fx.relayout, mode == "scrolling", "{mode}");
        }
    }

    #[test]
    fn on_a_vertical_screen_the_columns_are_rows() {
        let screen = Rect::new(0, 0, 1080, 1920);
        let mut wm = Wm::new(&[MonitorArea::new("m0", screen, screen)], Gaps { inner: 5, outer: 10 });
        d(&mut wm, "layout", "scrolling");
        for w in 1..=3 {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
        }
        let p = wm.placements();
        assert_eq!(vis(&p, 2), Some(Rect::new(10, 10, 1060, 945)));
        assert_eq!(vis(&p, 3), Some(Rect::new(10, 965, 1060, 945)));
        // (Wholly out of the screen, the gaps included.)
        assert_eq!(wm.scrolled[&1].bottom(), 0);
        d(&mut wm, "movefocus", "u");
        d(&mut wm, "movefocus", "u");
        assert_eq!((wm.focused, wm.scrolled[&3].y), (Some(1), 1920));
    }

    #[test]
    fn columns_come_go_and_move() {
        let mut wm = ribbon(4);
        // A new one goes right after the focused one, wherever the mouse is.
        wm.on_focus(2);
        wm.placements();
        wm.add_window_at(5, false, Rect::default(), AddPlace::Focused, Some((1900, 500)));
        assert_eq!(columns(&mut wm), [2, 5], "shown even without the focus");
        assert_eq!(wm.workspaces[&wm.current_ws()].tree.windows(), [1, 2, 5, 3, 4]);
        // Moved with the keys, past the edge of the screen.
        for (dir, shown) in [("r", [5, 2]), ("r", [3, 2]), ("l", [2, 3]), ("l", [2, 5])] {
            assert!(d(&mut wm, "movewindow", dir).relayout);
            assert_eq!(columns(&mut wm), shown, "{dir}");
        }
        // Minimized or closed, the next one comes in; restored, it is back in its place. (The focus goes
        // back to the one that had it last.)
        wm.on_focus(5);
        wm.on_focus(2);
        wm.set_minimized(2, true);
        assert_eq!(columns(&mut wm), [5, 3]);
        wm.set_minimized(2, false);
        wm.on_focus(2);
        assert_eq!(columns(&mut wm), [2, 5]);
        wm.on_focus(3);
        wm.on_focus(4);
        assert_eq!(columns(&mut wm), [3, 4]);
        wm.remove_window(4);
        assert_eq!(columns(&mut wm), [5, 3], "no empty room after the last one");
        // With the mouse: dropped on the left half of 5.
        wm.on_focus(3);
        wm.placements();
        wm.begin_move(3);
        assert_eq!(columns(&mut wm), [2, 5]);
        assert_eq!(wm.drop_preview(3, 1000, 500), Some(Rect::new(960, 0, 960, 1080)));
        wm.end_move(3, 1000, 500, false);
        assert_eq!(wm.workspaces[&wm.current_ws()].tree.windows(), [1, 2, 3, 5]);
        assert_eq!(columns(&mut wm), [2, 3]);
    }

    #[test]
    fn a_column_resized_keeps_its_width() {
        let mut wm = ribbon(3);
        d(&mut wm, "resizeactive", "192 0");
        let p = wm.placements();
        assert_eq!(vis(&p, 2), Some(Rect::new(0, 0, 768, 1080)));
        assert_eq!(vis(&p, 3), Some(Rect::new(768, 0, 1152, 1080)));
        // Gone and back, minimized in between, and through the other modes.
        wm.on_focus(1);
        assert_eq!(columns(&mut wm), [1, 2]);
        wm.set_minimized(3, true);
        wm.placements();
        wm.set_minimized(3, false);
        wm.on_focus(3);
        for mode in ["focus", "scrolling", "floating", "scrolling"] {
            assert_eq!(d(&mut wm, "layout", mode).focus, Some(3));
        }
        assert_eq!(wm.placements().len(), 3);
        assert_eq!(vis(&wm.placements(), 3), Some(Rect::new(768, 0, 1152, 1080)));
        // The mouse, on the border between the two.
        let (old, new) = (Rect::new(0, 0, 768, 1080), Rect::new(0, 0, 960, 1080));
        wm.resize_tiled(2, old, new);
        assert_eq!(vis(&wm.placements(), 2), Some(new));
        // Not on the border of the screen: nothing there.
        wm.resize_tiled(2, new, Rect::new(100, 0, 860, 1080));
        assert_eq!(vis(&wm.placements(), 2), Some(new));
    }

    #[test]
    fn columns_too_wide_for_two_are_shown_one_at_a_time() {
        let mut wm = ribbon(3);
        wm.set_min_size(3, (1200, 400));
        wm.set_min_size(2, (900, 400));
        wm.settle();
        assert!(wm.windows.values().all(|s| !s.floating), "each has room");
        assert_eq!(columns(&mut wm), [3]);
        assert_eq!(vis(&wm.placements(), 3), Some(Rect::new(0, 0, 1920, 1080)));
        d(&mut wm, "movefocus", "l");
        assert_eq!(columns(&mut wm), [2]);
        // Next to 1, 2 gets its minimum.
        d(&mut wm, "movefocus", "l");
        assert_eq!(columns(&mut wm), [1, 2]);
    }

    #[test]
    fn the_other_modes_find_every_column() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=4);
        wm.placements();
        let before = by_window(&mut wm);
        d(&mut wm, "layout", "scrolling");
        let shown = columns(&mut wm);
        assert!(mode_of(&wm) == Mode::Scrolling && shown.len() == 2 && shown.contains(&4));
        d(&mut wm, "layout", "floating");
        assert!(wm.windows.values().all(|s| s.floating) && wm.scrolled.is_empty());
        d(&mut wm, "layout", "scrolling");
        d(&mut wm, "layout", "dwindle");
        assert_eq!(by_window(&mut wm), before);
        // Without room in `master`, 4 floats: it has room as a column, and the focus.
        d(&mut wm, "layout", "master");
        assert!(wm.windows[&4].waiting);
        d(&mut wm, "layout", "scrolling");
        assert!(!wm.windows[&4].waiting && columns(&mut wm).contains(&4));
        // Fullscreen, it stays on the screen whatever gets the focus.
        d(&mut wm, "fullscreen", "");
        wm.on_focus(1);
        assert_eq!(vis(&wm.placements(), 4), Some(Rect::new(0, 0, 1920, 1080)));
    }

    /// 1 tiled, 2 floating at `FLOAT` and enlarged by `focus`, the work area with 10 px gaps.
    fn zoomed_float() -> Wm {
        let mut wm = two_monitors();
        wm.gaps.outer = 10;
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, true, FLOAT, AddPlace::Focused);
        wm.on_focus(2);
        wm.placements();
        d(&mut wm, "focus", "");
        wm
    }
    const FLOAT: Rect = Rect {
        x: 300,
        y: 200,
        w: 600,
        h: 400,
    };
    const ZOOM: Rect = Rect {
        x: 10,
        y: 10,
        w: 1900,
        h: 1060,
    };

    #[test]
    fn focus_enlarges_a_floating_window_only() {
        let mut wm = zoomed_float();
        let p = wm.placements();
        // The place of a tile alone, the tile left as it is, nothing minimized.
        assert_eq!((vis(&p, 1), vis(&p, 2)), (Some(ZOOM), Some(ZOOM)));
        assert_eq!(wm.ws_layout(1), vec![(1, ZOOM), (2, ZOOM)]);
        assert!(wm.windows[&2].floating && !wm.windows[&1].minimized);
        assert!(wm.workspaces[&1].focus.is_none());
        assert_eq!(wm.take_requests(), (vec![], vec![]));
        // Minimized and back, pinned and on another workspace: still so.
        wm.set_minimized(2, true);
        wm.set_minimized(2, false);
        wm.on_focus(2);
        d(&mut wm, "pin", "");
        d(&mut wm, "workspace", "+1");
        assert_eq!(vis(&wm.placements(), 2), Some(ZOOM));
        // Again: as it was.
        wm.on_focus(2);
        d(&mut wm, "focus", "");
        assert_eq!(vis(&wm.placements(), 2), Some(FLOAT));
    }

    #[test]
    fn focus_on_a_floating_window_leaves_the_mode_of_the_tiles() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        d(&mut wm, "focus", "");
        wm.add_window(3, true, FLOAT, AddPlace::Focused);
        wm.on_focus(3);
        d(&mut wm, "focus", "");
        assert!(wm.windows[&3].zoomed && wm.windows[&1].minimized);
        assert!(wm.workspaces[&1].focus.is_some());
    }

    #[test]
    fn enlarged_floating_window_moved_gets_its_size_back() {
        // With the mouse: under it, at the same relative spot.
        let mut wm = zoomed_float();
        let held = wm.unzoom_held(2, ZOOM, (960, 10)).unwrap();
        assert_eq!(held, Rect::new(660, 10, 600, 400));
        assert_eq!(wm.unzoom_held(2, held, (960, 10)), None);
        wm.drop_floating(2, held.translate(0, 50));
        assert_eq!(vis(&wm.placements(), 2), Some(held.translate(0, 50)));
        // To another monitor.
        let mut wm = zoomed_float();
        d(&mut wm, "movewindow", "r");
        assert_eq!(vis(&wm.placements(), 2), Some(FLOAT.translate(1920, 0)));
        // Only clicked: nothing changes.
        let mut wm = zoomed_float();
        assert!(!wm.drop_floating(2, ZOOM).relayout);
        assert_eq!(vis(&wm.placements(), 2), Some(ZOOM));
    }

    #[test]
    fn enlarged_floating_window_resized_keeps_that_size() {
        let mut wm = zoomed_float();
        wm.placements();
        d(&mut wm, "resizeactive", "-100 -50");
        let r = Rect::new(10, 10, 1800, 1010);
        assert_eq!((vis(&wm.placements(), 2), wm.is_zoomed(2)), (Some(r), false));
        let mut wm = zoomed_float();
        let r = Rect::new(10, 10, 1200, 1060);
        wm.set_float_rect(2, r);
        assert_eq!((vis(&wm.placements(), 2), wm.is_zoomed(2)), (Some(r), false));
        // Tiled, then floating again: no longer enlarged.
        let mut wm = zoomed_float();
        d(&mut wm, "togglefloating", "");
        assert!(!wm.windows[&2].floating && !wm.is_zoomed(2));
    }

    #[test]
    fn floating_fullscreen_remove() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        wm.placements();
        d(&mut wm, "togglefloating", "");
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(Rect::new(0, 0, 1920, 1080)));
        assert!(wm.windows[&2].floating);
        d(&mut wm, "togglefloating", "");
        d(&mut wm, "fullscreen", "");
        let p = wm.placements();
        assert_eq!(vis(&p, 2), Some(Rect::new(0, 0, 1920, 1080)));
        let fx = wm.remove_window(2);
        assert_eq!(fx.focus, Some(1));
        assert_eq!(wm.workspaces[&1].fullscreen, None);
    }

    #[test]
    fn set_fullscreen_by_the_app() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        assert!(wm.set_fullscreen(2, true).relayout);
        assert_eq!(vis(&wm.placements(), 2), Some(Rect::new(0, 0, 1920, 1080)));
        // Again: nothing changes.
        assert!(!wm.set_fullscreen(2, true).relayout);
        // Leaving it does not end another window's fullscreen.
        assert!(!wm.set_fullscreen(1, false).relayout);
        assert!(wm.set_fullscreen(2, false).relayout);
        assert_eq!(wm.workspaces[&1].fullscreen, None);
    }

    #[test]
    fn mouse_drop_and_border_resize() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::new(10, 10, 10, 10), AddPlace::ByRect);
            wm.on_focus(w);
            wm.placements();
        }
        // 1 left half; 2 top-right; 3 bottom-right. Drop 3 on the left part of window 1.
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(Rect::new(0, 0, 960, 1080)));
        wm.drop_tiled(3, 100, 540);
        let p = wm.placements();
        assert_eq!(vis(&p, 3), Some(Rect::new(0, 0, 480, 1080)));
        assert_eq!(vis(&p, 1), Some(Rect::new(480, 0, 480, 1080)));
        assert_eq!(vis(&p, 2), Some(Rect::new(960, 0, 960, 1080)));
        // Drop 3 on the empty second monitor.
        wm.drop_tiled(3, 2500, 500);
        let p = wm.placements();
        assert_eq!(vis(&p, 3), Some(Rect::new(1920, 0, 1920, 1080)));
        assert_eq!(wm.focused_monitor, 1);
        // Drop on its own slot: no change (snap back).
        let before = wm.placements();
        wm.drop_tiled(3, 3000, 1079);
        assert_eq!(wm.placements(), before);
        // Drop in the gap between 1 and 2: goes next to the nearest one (2, on its left side).
        wm.drop_tiled(3, 961, 500);
        let p = wm.placements();
        assert_eq!(vis(&p, 3).unwrap().x, 960);
        assert_eq!(vis(&p, 3).unwrap().h, 1080);
        // Border drag: widen 1 to the right by 192 px; preserve_split keeps orientations.
        let old = vis(&p, 1).unwrap();
        let new = Rect::new(old.x, old.y, old.w + 192, old.h);
        wm.resize_tiled(1, old, new);
        let p2 = wm.placements();
        assert_eq!(vis(&p2, 1).unwrap().w, old.w + 192);
        assert_eq!(vis(&p2, 1).unwrap().h, 1080);
        // As far as the other window's minimum, told without changing anything; an edge with no
        // divider stays.
        wm.note_min_size(2, 500, 0);
        let p3 = wm.placements();
        let far = Rect::new(old.x - 9000, old.y, old.w + 18000, old.h);
        assert_eq!(wm.resize_preview(1, far), Some(Rect::new(0, 0, 1420, 1080)));
        assert_eq!(wm.placements(), p3);
        // Floating window dragged to the other monitor follows it.
        wm.on_focus(2);
        d(&mut wm, "togglefloating", "");
        wm.drop_floating(2, Rect::new(2200, 100, 400, 300));
        assert_eq!(wm.windows[&2].ws, wm.monitors[1].active_ws);
    }

    #[test]
    fn lift_drop_and_cancel() {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::new(10, 10, 10, 10), AddPlace::ByRect);
            wm.on_focus(w);
            wm.placements();
        }
        let before = wm.placements();
        // Lift 1 (left half): 2 and 3 take the whole monitor.
        assert!(wm.begin_move(1).relayout);
        let p = wm.placements();
        assert!(!p.iter().any(|(w, _)| *w == 1));
        assert_eq!(vis(&p, 2).unwrap().x, 0);
        // Esc: back to exactly the previous layout.
        wm.end_move(1, 0, 0, true);
        let mut a = wm.placements();
        let mut b = before.clone();
        a.sort_by_key(|x| x.0);
        b.sort_by_key(|x| x.0);
        assert_eq!(a, b);
        // Lift 1 and drop it on the right part of the screen (over 3, bottom half): goes right of 3.
        wm.begin_move(1);
        wm.placements();
        // The preview tells where it will land, without changing anything.
        let preview = wm.drop_preview(1, 1900, 1000);
        assert!(wm.is_lifted(1));
        assert_eq!(wm.drop_preview(2, 1900, 1000), None);
        wm.end_move(1, 1900, 1000, false);
        let p = wm.placements();
        assert_eq!(preview, vis(&p, 1));
        assert_eq!(vis(&p, 1).unwrap().right(), 1920);
        assert!(vis(&p, 1).unwrap().y > 0);
        // Lift the only window of a monitor and drop it in the void: it comes back.
        wm.add_window(9, false, Rect::new(2000, 10, 10, 10), AddPlace::ByRect);
        wm.placements();
        wm.begin_move(9);
        wm.placements();
        // Alone where it would land: no preview (on its own monitor, or the other, emptier one).
        assert_eq!(wm.drop_preview(9, 3000, 500), None);
        assert!(wm.drop_preview(9, 500, 500).is_some());
        wm.end_move(9, 3000, 500, false);
        let p = wm.placements();
        assert_eq!(vis(&p, 9), Some(Rect::new(1920, 0, 1920, 1080)));
        // Closing a lifted window clears the lift.
        wm.begin_move(9);
        wm.remove_window(9);
        assert!(!wm.is_lifted(9));
    }

    #[test]
    fn a_held_window_follows_a_workspace_switch() {
        let mut wm = two_monitors();
        for w in 1..=2 {
            wm.add_window(w, false, Rect::new(10, 10, 10, 10), AddPlace::ByRect);
            wm.on_focus(w);
            wm.placements();
        }
        let first = wm.current_ws();
        wm.begin_move(1);
        wm.placements();
        // Workspace 2 (empty): window 1 comes along, keeps the focus, is never hidden.
        let fx = d(&mut wm, "workspace", "2");
        assert_ne!(wm.current_ws(), first);
        assert_eq!(wm.windows[&1].ws, wm.current_ws());
        assert_eq!(fx.focus, Some(1));
        assert!(!wm.placements().iter().any(|(w, p)| *w == 1 && *p == Placement::Hidden));
        // Window 2 stayed behind.
        assert_eq!(wm.windows[&2].ws, first);
        // Dropped there: it is tiled on the workspace shown.
        wm.end_move(1, 500, 500, false);
        let p = wm.placements();
        assert!(vis(&p, 1).is_some());
        assert!(wm.workspaces[&wm.current_ws()].tree.contains(1));
        // Cancelled after a switch (Esc): dropped where it is rather than lost.
        wm.begin_move(1);
        wm.placements();
        d(&mut wm, "workspace", "1");
        wm.end_move(1, 0, 0, true);
        assert!(vis(&wm.placements(), 1).is_some());
    }

    #[test]
    fn a_window_tiled_during_a_cancelled_move_stays() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(10, 10, 400, 300), AddPlace::ByRect);
        wm.add_window(2, true, Rect::new(10, 10, 400, 300), AddPlace::ByRect);
        wm.begin_move(1);
        wm.toggle_floating(2);
        wm.end_move(1, 0, 0, true);
        let p = wm.placements();
        assert!(vis(&p, 1).is_some() && vis(&p, 2).is_some());
    }

    #[test]
    fn a_held_tile_made_floating_follows_a_workspace_switch() {
        let mut wm = two_monitors();
        for w in 1..=2 {
            wm.add_window(w, false, Rect::new(10, 10, 400, 300), AddPlace::ByRect);
            wm.on_focus(w);
            wm.placements();
        }
        let first = wm.current_ws();
        wm.begin_move(2);
        d(&mut wm, "togglefloating", "");
        d(&mut wm, "workspace", "2");
        assert!(vis(&wm.placements(), 2).is_some());
        wm.drop_floating(2, Rect::new(500, 500, 400, 300));
        assert!(vis(&wm.placements(), 2).is_some() && !wm.is_lifted(2));
        // Closed: nothing of it is left where it came from.
        wm.remove_window(2);
        assert_eq!(wm.ws_layout(first).len(), 1);
    }

    #[test]
    fn a_held_floating_window_follows_a_workspace_switch() {
        let mut wm = two_monitors();
        for w in 1..=2 {
            wm.add_window(w, w == 2, Rect::new(10, 10, 400, 300), AddPlace::ByRect);
            wm.on_focus(w);
        }
        let first = wm.current_ws();
        // To an empty workspace, then back to the tiles: it comes along and keeps the focus.
        wm.held = Some(2);
        for n in ["2", "1"] {
            assert_eq!(d(&mut wm, "workspace", n).focus, Some(2));
            assert_eq!(wm.windows[&2].ws, wm.current_ws());
            assert!(vis(&wm.placements(), 2).is_some());
        }
        assert_eq!(wm.current_ws(), first);
        // Let go: it stays behind.
        wm.held = None;
        d(&mut wm, "workspace", "2");
        assert_eq!(wm.windows[&2].ws, first);
    }

    #[test]
    fn a_floating_window_dropped_on_another_monitor_takes_the_focus() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::new(2000, 10, 400, 300), AddPlace::ByRect);
        wm.add_window(2, true, Rect::new(10, 10, 400, 300), AddPlace::ByRect);
        wm.on_focus(1);
        assert_eq!(wm.drop_floating(2, Rect::new(2100, 10, 400, 300)).focus, Some(2));
        // (Dropped where it was: nothing to give back.)
        assert_eq!(wm.drop_floating(2, Rect::new(2200, 10, 400, 300)).focus, None);
    }

    #[test]
    fn cancelled_move_after_floating_it_keeps_it_floating() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        wm.begin_move(2);
        wm.placements();
        // Floated from the keyboard while held, then Esc: not put back in the tree as well.
        d(&mut wm, "togglefloating", "");
        wm.end_move(2, 0, 0, true);
        let ws = wm.current_ws();
        assert!(!wm.workspaces[&ws].tree.contains(2));
        assert_eq!(wm.placements().iter().filter(|(w, _)| *w == 2).count(), 1);
    }

    #[test]
    fn dropped_after_minimizing_it_stays_minimized() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.on_focus(2);
        wm.begin_move(2);
        wm.placements();
        // Minimized while held (the app, or a key), then released over window 1.
        wm.set_minimized(2, true);
        let fx = wm.end_move(2, 100, 500, false);
        let ws = wm.current_ws();
        assert!(!wm.workspaces[&ws].tree.contains(2));
        assert!(!wm.placements().iter().any(|(w, _)| *w == 2));
        // Focusing it would restore it.
        assert_ne!(fx.focus, Some(2));
    }

    /// Windows opened one after the other on the focused monitor, placed, then telling their
    /// minimum (700 x 400: a 1920 x 1080 workspace has room for four).
    fn open(wm: &mut Wm, ids: std::ops::RangeInclusive<WinId>) {
        for w in ids {
            wm.add_window(w, false, Rect::new(100, 100, 640, 420), AddPlace::Focused);
            wm.on_focus(w);
            wm.settle();
            wm.placements();
            wm.set_min_size(w, (700, 400));
            wm.settle();
            assert!(all_fit(wm), "{w}: {:?}", wm.placements());
        }
    }

    /// No tile smaller than its minimum: none spills over another.
    fn all_fit(wm: &mut Wm) -> bool {
        let shown = wm.placements();
        wm.windows.iter().filter(|(_, s)| !s.floating).all(|(w, _)| {
            let (Some(r), Some((mw, mh))) = (vis(&shown, *w), wm.min_size(*w)) else {
                return true;
            };
            r.w >= mw && r.h >= mh
        })
    }

    fn notices(wm: &mut Wm) -> Vec<(WinId, NoticeKind)> {
        wm.take_notices().into_iter().map(|n| (n.win, n.kind)).collect()
    }

    #[test]
    fn a_small_tile_floats_at_its_minimum() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=2);
        wm.on_focus(2);
        let shown = wm.placements();
        let tile = vis(&shown, 2).unwrap();
        // 85% of the tile is narrower than it accepts, not lower: centred on the tile all the same.
        let min = (tile.w - 20, 100);
        wm.set_min_size(2, min);
        d(&mut wm, "togglefloating", "");
        let small = tile.scale_center(0.85);
        assert!(small.w < min.0);
        let floated = wm.windows[&2].float_rect;
        assert_eq!(floated, Rect::new(tile.x + 10, small.y, min.0, small.h));
        // Nor does a resize key ask for less.
        d(&mut wm, "resizeactive", "-200 0");
        assert_eq!(wm.windows[&2].float_rect, floated);
        d(&mut wm, "resizeactive", "50 0");
        assert_eq!(wm.windows[&2].float_rect.w, min.0 + 50);
    }

    #[test]
    fn a_window_goes_where_there_is_room() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=3);
        let ws = wm.current_ws();
        assert!(notices(&mut wm).is_empty());
        // The active one, 3, has no room to share: 1 has.
        open(&mut wm, 4..=4);
        assert_eq!(notices(&mut wm), vec![(4, NoticeKind::Elsewhere)]);
        assert_eq!(wm.workspaces[&ws].tree.len(), 4);
    }

    #[test]
    fn without_room_a_window_floats_until_there_is() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=6);
        let ws = wm.current_ws();
        let waits = |wm: &Wm, w: WinId| (wm.windows[&w].waiting, wm.windows[&w].floating);
        assert_eq!((waits(&wm, 5), waits(&wm, 6)), ((true, true), (true, true)));
        assert_eq!(wm.workspaces[&ws].tree.windows().len(), 4);
        // In the middle of the screen, at its minimum at least, one beside the other.
        let work = wm.monitors[0].work;
        let middle = Rect::new(0, 0, 700, 420).centered_in(work);
        assert_eq!(wm.windows[&5].float_rect, middle);
        assert_eq!(wm.windows[&6].float_rect, middle.translate(40, 40));
        notices(&mut wm);
        // A tile goes: the longest waiting takes its place, the other one still waits.
        wm.remove_window(2);
        wm.settle();
        assert_eq!(notices(&mut wm), vec![(5, NoticeKind::Tiled)]);
        assert_eq!((waits(&wm, 5), waits(&wm, 6)), ((false, false), (true, true)));
        assert!(all_fit(&mut wm));
        // Kept floating by the user, it takes no place any more.
        wm.on_focus(6);
        d(&mut wm, "togglefloating", "");
        assert_eq!(notices(&mut wm), vec![(6, NoticeKind::Kept)]);
        wm.set_minimized(1, true);
        wm.settle();
        assert_eq!(waits(&wm, 6), (false, true));
        // Restored: back in.
        wm.set_minimized(1, false);
        wm.settle();
        assert!(!wm.windows[&1].floating && all_fit(&mut wm));
        // Tiled by hand on a full workspace, it waits.
        wm.on_focus(6);
        d(&mut wm, "togglefloating", "");
        assert_eq!(waits(&wm, 6), (true, true));
        assert_eq!(wm.windows[&6].float_rect.center(), work.center());
        // Sent to a workspace with room, it is tiled there.
        d(&mut wm, "movetoworkspacesilent", "2");
        assert_eq!(waits(&wm, 6), (false, false));
    }

    #[test]
    fn a_waiting_window_is_not_tiled_in_the_place_of_a_held_one() {
        let mut wm = two_monitors();
        open(&mut wm, 1..=5);
        wm.begin_move(1);
        wm.settle();
        assert!(wm.windows[&5].waiting);
        wm.end_move(1, 0, 0, true);
        wm.settle();
        assert!(wm.windows[&5].waiting && all_fit(&mut wm));
        // Dropped on the other monitor, its place is free.
        wm.begin_move(1);
        wm.end_move(1, 2500, 500, false);
        wm.settle();
        assert!(!wm.windows[&5].floating && all_fit(&mut wm));
    }

    #[test]
    fn without_room_a_window_opens_on_a_new_workspace() {
        let mut wm = two_monitors();
        wm.overflow = Overflow::Workspace;
        open(&mut wm, 1..=4);
        let first = wm.current_ws();
        d(&mut wm, "workspace", "2");
        open(&mut wm, 10..=10);
        let second = wm.current_ws();
        d(&mut wm, "workspace", "1");
        open(&mut wm, 5..=5);
        // Right after the full one, and shown.
        let new = wm.windows[&5].ws;
        assert_eq!(wm.monitors[0].channel, vec![first, new, second]);
        assert_eq!((wm.current_ws(), wm.focused), (new, Some(5)));
        assert_eq!(notices(&mut wm).last(), Some(&(5, NoticeKind::NewWorkspace)));
        // Opened without the focus, with a dialog: the workspace shown stays.
        d(&mut wm, "workspace", "1");
        wm.add_window(6, false, Rect::new(100, 100, 640, 420), AddPlace::Ws(first));
        wm.add_window(20, true, Rect::new(100, 100, 300, 200), AddPlace::Ws(first));
        wm.set_min_size(6, (700, 400));
        wm.settle();
        assert_eq!(wm.current_ws(), first);
        assert_eq!(wm.ws_position(wm.windows[&6].ws), Some((0, 2, 4)));
        // Sent there by the user: it stays there, floating.
        wm.on_focus(10);
        d(&mut wm, "movetoworkspace", "1");
        assert!(wm.windows[&10].waiting && wm.windows[&10].ws == first);
        // Larger than the screen: no workspace has room for it.
        let count = wm.workspaces.len();
        wm.add_window(7, false, Rect::new(100, 100, 640, 420), AddPlace::Focused);
        wm.set_min_size(7, (2500, 400));
        wm.settle();
        assert!(wm.windows[&7].waiting && wm.workspaces.len() == count);
    }

    #[test]
    fn a_window_restored_without_room_is_followed_to_its_new_workspace() {
        let mut wm = two_monitors();
        wm.overflow = Overflow::Workspace;
        open(&mut wm, 1..=4);
        wm.set_minimized(4, true);
        open(&mut wm, 5..=5);
        let full = wm.current_ws();
        wm.set_minimized(4, false);
        let fx = wm.settle();
        assert_eq!((fx.focus, fx.slides.len()), (Some(4), 1));
        assert!(wm.current_ws() != full && wm.current_ws() == wm.windows[&4].ws);
    }

    #[test]
    fn leaving_the_focus_mode_with_too_many_tiles() {
        let mut wm = two_monitors();
        wm.overflow = Overflow::Workspace;
        open(&mut wm, 1..=1);
        d(&mut wm, "focus", "");
        open(&mut wm, 2..=7);
        assert_eq!(wm.workspaces[&wm.current_ws()].tree.len(), 1);
        d(&mut wm, "focus", "");
        let waiting = wm.windows.values().filter(|s| s.waiting).count();
        assert_eq!((waiting, wm.workspaces.len()), (3, 2));
        assert!(all_fit(&mut wm));
    }

    /// 1 on the left, wider, 2 above 3 on the right, and their placements by window.
    fn three_tiles() -> (Wm, Vec<(WinId, Placement)>) {
        let mut wm = two_monitors();
        for w in 1..=3 {
            wm.add_window(w, false, Rect::default(), AddPlace::Focused);
            wm.on_focus(w);
            wm.placements();
        }
        wm.on_focus(1);
        d(&mut wm, "resizeactive", "240 0");
        let placed = by_window(&mut wm);
        (wm, placed)
    }

    fn by_window(wm: &mut Wm) -> Vec<(WinId, Placement)> {
        wm.settle();
        let mut p = wm.placements();
        p.sort_by_key(|p| p.0);
        p
    }

    #[test]
    fn a_restored_tile_is_back_in_its_place() {
        let (mut wm, before) = three_tiles();
        for w in 1..=3 {
            wm.set_minimized(w, true);
            assert_eq!(wm.placements().len(), 2);
            wm.set_minimized(w, false);
            assert_eq!(by_window(&mut wm), before, "{w}");
        }
        // All of them, restored in the order they were minimized.
        for minimized in [true, false] {
            for w in [2, 1, 3] {
                wm.set_minimized(w, minimized);
                by_window(&mut wm);
            }
        }
        assert_eq!(by_window(&mut wm), before);
        // Moved to another workspace while the others stay: no place is kept for it there.
        wm.set_minimized(3, true);
        wm.on_focus(2);
        d(&mut wm, "movetoworkspacesilent", "2");
        wm.set_minimized(3, false);
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(Rect::new(0, 0, 1200, 1080)));
        assert_eq!(vis(&p, 3), Some(Rect::new(1200, 0, 720, 1080)));
    }

    #[test]
    fn the_place_of_a_minimized_tile_survives_a_restart() {
        let (mut wm, before) = three_tiles();
        wm.set_minimized(2, true);
        wm.placements();
        let shape = wm.workspaces[&wm.current_ws()].tree.shape().unwrap();
        // Started again: managed in another order, 2 still minimized.
        let mut again = two_monitors();
        for w in [3, 2, 1] {
            again.add_window(w, false, Rect::default(), AddPlace::Focused);
        }
        again.set_minimized(2, true);
        again.restore_ws(again.current_ws(), Some(&shape), None, None);
        assert_eq!(by_window(&mut again), by_window(&mut wm));
        again.set_minimized(2, false);
        assert_eq!(by_window(&mut again), before);
    }

    #[test]
    fn the_focus_mode_leaves_the_place_of_a_tile_minimized_before() {
        let (mut wm, before) = three_tiles();
        wm.set_minimized(3, true);
        wm.on_focus(1);
        d(&mut wm, "focus", "");
        d(&mut wm, "focus", "");
        assert!(wm.windows[&3].minimized && !wm.windows[&2].minimized);
        assert_eq!(wm.placements().len(), 2);
        wm.set_minimized(3, false);
        assert_eq!(by_window(&mut wm), before);
        // Restored during the mode: shown, then in its place when the mode ends.
        wm.set_minimized(3, true);
        d(&mut wm, "focus", "");
        wm.set_minimized(3, false);
        assert_eq!(wm.workspaces[&1].tree.windows(), vec![3]);
        wm.on_focus(3);
        d(&mut wm, "focus", "");
        assert_eq!(by_window(&mut wm), before);
    }

    #[test]
    fn a_tile_moved_with_the_mouse_leaves_the_places_kept() {
        let (mut wm, before) = three_tiles();
        wm.set_minimized(2, true);
        wm.set_minimized(3, true);
        // 1, alone on the screen, dropped on it, then a move cancelled.
        for cancelled in [false, true] {
            wm.placements();
            wm.begin_move(1);
            wm.placements();
            wm.end_move(1, 1500, 500, cancelled);
            assert_eq!(vis(&wm.placements(), 1), Some(Rect::new(0, 0, 1920, 1080)));
        }
        // Held while another workspace is shown, it goes along: nothing is left of it here.
        wm.begin_move(1);
        d(&mut wm, "workspace", "2");
        assert_eq!(wm.workspaces[&1].tree.places(), vec![2, 3]);
        d(&mut wm, "workspace", "1");
        wm.end_move(1, 1500, 500, true);
        wm.set_minimized(3, false);
        wm.set_minimized(2, false);
        assert_eq!(by_window(&mut wm), before);
    }

    #[test]
    fn minimize_detaches() {
        let mut wm = two_monitors();
        wm.add_window(1, false, Rect::default(), AddPlace::Focused);
        wm.add_window(2, false, Rect::default(), AddPlace::Focused);
        wm.set_minimized(2, true);
        let p = wm.placements();
        assert_eq!(vis(&p, 1), Some(Rect::new(0, 0, 1920, 1080)));
        assert!(!p.iter().any(|(w, _)| *w == 2));
        wm.set_minimized(2, false);
        let p = wm.placements();
        assert_eq!(vis(&p, 1).unwrap().w, 960);
    }
}
