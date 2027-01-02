//! Windows Spotlight wallpapers (`wallpaper { ... }`): the pictures Windows shows on its desktop
//! with "Windows Spotlight", taken from the same service (or, with `source = github`, from picture
//! banks on GitHub), changed on demand and on a timer, with a
//! history, favorites and banned pictures, and the same picture on the lock screen. The next
//! pictures are downloaded ahead, so "next" is instant.
//!
//! One worker thread does everything (COM), but for the downloads, one at a time on a thread of their
//! own; the gallery, the bar and the launcher read its [`Album`]. The pictures and `wallpapers.json` live in the `wallpapers` folder next to
//! the configuration: `cache` for every picture, `favorites` for a copy of the starred ones, `excluded`
//! for the banned ones.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper, DWPOS_FILL};
use wixen_core::actions::WallpaperCmd;
use wixen_core::config::{WallpaperConfig, WallpaperInterval};

/// The service behind Windows Spotlight on the desktop (4 pictures per answer).
const API: &str = "https://fd.api.iris.microsoft.com/v4/api/selection?placement=88000820&bcnt=4&fmt=json";
/// A GitHub repository's list of files is downloaded again after this long.
const GITHUB_LIST_AGE: Duration = Duration::from_secs(24 * 3600);

/// A picture of the history.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub id: String,
    pub title: String,
    /// Where it was taken.
    pub place: String,
    pub copyright: String,
    /// The page about it.
    pub link: String,
    pub favorite: bool,
    /// Never to be shown again.
    pub banned: bool,
}

/// The pictures there are, for the gallery, the bar and the launcher.
#[derive(Debug, Default)]
pub struct Album {
    /// Already shown, oldest first, and the index of the one shown.
    pub history: Vec<Picture>,
    pub pos: usize,
    /// Ready to be shown, the next one first.
    pub ahead: Vec<Picture>,
    /// The banned ones that can come back, oldest first.
    pub banned: Vec<Picture>,
    /// One more is being downloaded.
    pub fetching: bool,
    /// The timer is paused.
    pub paused: bool,
}

impl Picture {
    /// Its file: the favorites' copy for a favorite.
    pub fn path(&self) -> PathBuf {
        let folder = if self.banned { excluded() } else { folder(self.favorite) };
        folder.join(format!("{}.jpg", self.id))
    }

    /// Title, place and copyright, one per line (the bar's tooltip).
    pub fn caption(&self) -> String {
        [&self.title, &self.place, &self.copyright]
            .into_iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn to_json(&self) -> Value {
        json!({"id": self.id, "title": self.title, "place": self.place, "copyright": self.copyright,
               "link": self.link, "favorite": self.favorite})
    }

    fn from_json(v: &Value) -> Option<Picture> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Some(Picture {
            id: v["id"].as_str().filter(|id| safe_id(id))?.to_string(),
            title: s("title"),
            place: s("place"),
            copyright: s("copyright"),
            link: s("link"),
            favorite: v["favorite"].as_bool().unwrap_or(false),
            banned: false,
        })
    }
}

/// An id is used as a file name: digits and letters only.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// What the worker keeps between runs (`wallpapers.json`).
#[derive(Clone, Default, Debug, PartialEq)]
struct State {
    /// Pictures shown, oldest first.
    history: Vec<Picture>,
    /// Index in `history` of the one shown.
    pos: usize,
    /// Downloaded, not shown yet: the next one first.
    ahead: Vec<Picture>,
    /// Where those come from (see [`source`]; empty: not known).
    source: String,
    /// Oldest first; the file of the last ones is kept ([`WallpaperConfig::keep`]).
    banned: Vec<Picture>,
    /// Width and height of the pictures left out for their size, not to ask for them again.
    small: HashMap<String, (u32, u32)>,
    paused: bool,
    /// When the picture last changed (Unix seconds).
    changed: u64,
    /// The next picture is due and none is there: the first to come is shown. (Not kept.)
    waiting: bool,
    /// Since when the user, who asked for it, waits. (Not kept.)
    asked: Option<Instant>,
}

impl State {
    fn to_json(&self) -> Value {
        let list = |v: &[Picture]| v.iter().map(Picture::to_json).collect::<Vec<_>>();
        json!({"history": list(&self.history), "pos": self.pos, "ahead": list(&self.ahead),
               "source": self.source, "banned": list(&self.banned), "small": self.small, "paused": self.paused, "changed": self.changed})
    }

    fn from_json(v: &Value) -> State {
        let list = |k: &str| {
            v[k].as_array()
                .map(|a| a.iter().filter_map(Picture::from_json).collect())
                .unwrap_or_default()
        };
        let history: Vec<Picture> = list("history");
        State {
            pos: (v["pos"].as_u64().unwrap_or(0) as usize).min(history.len().saturating_sub(1)),
            history,
            ahead: list("ahead"),
            source: v["source"].as_str().unwrap_or_default().into(),
            banned: v["banned"].as_array().map_or_else(Vec::new, |a| {
                let read = |b: &Value| {
                    // (Up to version 0.6.2, only its id.)
                    let old = json!({"id": b});
                    let p = Picture::from_json(if b.is_string() { &old } else { b })?;
                    Some(Picture { banned: true, ..p })
                };
                a.iter().filter_map(read).collect()
            }),
            small: serde_json::from_value(v["small"].clone()).unwrap_or_default(),
            paused: v["paused"].as_bool().unwrap_or(false),
            changed: v["changed"].as_u64().unwrap_or(0),
            ..Default::default()
        }
    }

    fn load() -> State {
        let file = dir().join("wallpapers.json");
        let text = crate::conf::read_own(&file);
        if text.is_empty() {
            return State::default();
        }
        serde_json::from_str(&text)
            .inspect_err(|e| crate::conf::unreadable(&file, e))
            .map(|v| State::from_json(&v))
            .unwrap_or_default()
    }

    fn save(&self) {
        if let Err(e) = crate::conf::write_atomic(&dir().join("wallpapers.json"), self.to_json().to_string()) {
            tracing::warn!("wallpaper: cannot save its state: {e}");
        }
    }

    fn knows(&self, id: &str) -> bool {
        let all = self.history.iter().chain(&self.ahead).chain(&self.banned);
        all.into_iter().any(|p| p.id == id)
    }

    /// A new picture, not known to be smaller than `least`.
    fn wants(&self, id: &str, least: (u32, u32)) -> bool {
        !self.knows(id) && !self.small.get(id).is_some_and(|&s| too_small(s, least))
    }

    /// Indices of the favorites in the history.
    fn favorites(&self) -> Vec<usize> {
        (0..self.history.len()).filter(|&i| self.history[i].favorite).collect()
    }

    /// The favorite after (`step` 1) or before (-1) the one shown, round.
    fn next_favorite(&self, step: i32) -> Option<usize> {
        let favs = self.favorites();
        let pick = if step > 0 {
            favs.iter().find(|&&i| i > self.pos).or(favs.first())
        } else {
            favs.iter().rev().find(|&&i| i < self.pos).or(favs.last())
        };
        pick.copied()
    }

    /// The first `n` pictures to come join the history, the last of them shown: those passed over keep
    /// their place before it, as the gallery shows them.
    fn arrive(&mut self, n: usize) {
        self.history.extend(self.ahead.drain(..n));
        self.pos = self.history.len() - 1;
    }

    /// Take picture `id` out of the history or of those to come; the one shown keeps its place, or
    /// leaves it to the one that followed it.
    fn remove(&mut self, id: &str) -> Option<Picture> {
        if let Some(i) = self.ahead.iter().position(|p| p.id == id) {
            return Some(self.ahead.remove(i));
        }
        let i = self.history.iter().position(|p| p.id == id)?;
        if i < self.pos {
            self.pos -= 1;
        }
        Some(self.history.remove(i))
    }

    /// Banned picture `id` is back, right before the one shown.
    fn restore(&mut self, id: &str) -> Option<&Picture> {
        let i = self.banned.iter().position(|p| p.id == id)?;
        let mut p = self.banned.remove(i);
        let from = p.path();
        p.banned = false;
        // (Without its file, only its id was kept: the picture may come again.)
        std::fs::rename(from, p.path()).ok()?;
        let at = self.pos.min(self.history.len());
        self.pos = if self.history.is_empty() { 0 } else { self.pos + 1 };
        self.history.insert(at, p);
        self.history.get(at)
    }

    /// Forget the oldest pictures past `keep` (not the favorites, nor the one shown).
    fn prune(&mut self, keep: usize) -> Vec<Picture> {
        let mut gone = Vec::new();
        while self.history.iter().filter(|p| !p.favorite).count() > keep {
            let Some(i) = (0..self.history.len()).find(|&i| !self.history[i].favorite && i != self.pos) else {
                break;
            };
            gone.push(self.history.remove(i));
            if i < self.pos {
                self.pos -= 1;
            }
        }
        gone
    }
}

enum Msg {
    /// The configuration (None: turned off, or classic Windows: the timer stops).
    Configure(Option<WallpaperConfig>),
    Cmd(WallpaperCmd),
    /// The download ahead is over.
    Fetched(Fetched),
    /// The gallery is further among those to come ([`look_ahead`]).
    More,
}

struct Fetched {
    got: Result<Picture, Miss>,
    /// [`State::small`], with those it left out.
    small: HashMap<String, (u32, u32)>,
    source: String,
}

/// Why there is no new picture.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Miss {
    /// It could not be downloaded.
    Network,
    /// All were shown, banned or too small.
    Nothing,
}

static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
static ALBUM: Mutex<Option<Arc<Album>>> = Mutex::new(None);
/// [`State::asked`].
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
/// Why the picture the user asked for did not come, and when that was known.
static MISSED: Mutex<Option<(Instant, Miss)>> = Mutex::new(None);

/// The `wallpapers` folder next to the configuration.
pub fn dir() -> PathBuf {
    crate::conf::default_path().with_file_name("wallpapers")
}

fn folder(favorite: bool) -> PathBuf {
    dir().join(if favorite { "favorites" } else { "cache" })
}

/// The banned pictures, whose files are kept for a while.
fn excluded() -> PathBuf {
    dir().join("excluded")
}

/// The pictures there are (none while turned off).
pub fn album() -> Arc<Album> {
    let album = || ALBUM.lock().unwrap_or_else(PoisonError::into_inner).clone();
    enabled().then(album).flatten().unwrap_or_default()
}

/// Turned on: the picture shown (if any) and whether the timer is paused.
pub fn shown() -> Option<(Picture, bool)> {
    let album = album();
    Some((album.history.get(album.pos)?.clone(), album.paused))
}

/// The favorites already shown, oldest first (none while turned off).
pub fn favorites() -> Vec<Picture> {
    album().history.iter().filter(|p| p.favorite).cloned().collect()
}

/// How long the user has waited for the picture asked for, while it is downloaded.
pub fn awaited() -> Option<Duration> {
    ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .map(|t| t.elapsed())
}

/// Why the picture the user asked for did not come, for a few seconds.
pub fn missed() -> Option<&'static str> {
    let (at, why) = (*MISSED.lock().unwrap_or_else(PoisonError::into_inner))?;
    let t = crate::i18n::tr();
    (at.elapsed() < Duration::from_secs(4)).then_some(match why {
        Miss::Network => t.wallpaper_offline,
        Miss::Nothing => t.wallpaper_none,
    })
}

/// The most pictures to come there are, however far the gallery goes.
const MOST_AHEAD: usize = 20;
/// How many of them the gallery has gone over.
static SEEN: AtomicUsize = AtomicUsize::new(0);

/// The gallery has gone over the first `seen` pictures to come: others are downloaded after them.
pub fn look_ahead(seen: usize) {
    if SEEN.swap(seen, Ordering::Relaxed) < seen {
        send(Msg::More);
    }
}

/// How many pictures to come there should be.
fn wanted(preload: usize, seen: usize) -> usize {
    (preload + seen).min(MOST_AHEAD)
}

/// Turned on in the configuration.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn send(msg: Msg) {
    let mut tx = TX.lock().unwrap_or_else(PoisonError::into_inner);
    if tx.is_none() {
        let (t, rx) = channel();
        if let Err(e) = std::thread::Builder::new()
            .name("wallpaper".into())
            .spawn(move || run(rx))
        {
            tracing::warn!("wallpaper: cannot start its thread: {e}");
            return;
        }
        *tx = Some(t);
    }
    if let Some(t) = tx.as_ref() {
        let _ = t.send(msg);
    }
}

/// Follow `cfg`: start (or stop) changing the wallpaper.
pub fn apply(cfg: &WallpaperConfig) {
    let was = ENABLED.swap(cfg.enabled, Ordering::Relaxed);
    if cfg.enabled || was {
        send(Msg::Configure(cfg.enabled.then(|| cfg.clone())));
    }
}

/// Stop the timer (classic Windows, exit); the picture shown stays.
pub fn stop() {
    if ENABLED.swap(false, Ordering::Relaxed) {
        send(Msg::Configure(None));
        crate::ui::scene::finish();
    }
}

/// A `wallpaper` dispatcher.
pub fn command(c: WallpaperCmd) {
    if !enabled() {
        tracing::info!("wallpaper: {c:?} ignored (wallpaper:enabled is false)");
        return;
    }
    match c {
        WallpaperCmd::Info => {
            if let Some((p, _)) = shown().filter(|(p, _)| p.link.starts_with("https://")) {
                crate::ui::bar::open_uri(&p.link);
            }
        }
        WallpaperCmd::Folder => {
            let _ = std::fs::create_dir_all(folder(true));
            crate::ui::bar::open_uri(&dir().display().to_string());
        }
        WallpaperCmd::Gallery => crate::ui::gallery::toggle(),
        c => send(Msg::Cmd(c)),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// When the next picture is due (Unix seconds) after one shown at `changed`, if on a timer.
fn due(changed: u64, interval: WallpaperInterval) -> Option<u64> {
    next_change(changed as i64, interval, utc_offset()).map(|t| t.max(0) as u64)
}

/// How long to wait for a message at `now`, the next picture being due at `due`, if on a timer.
fn wait(due: Option<u64>, now: u64) -> Duration {
    Duration::from_secs(match due.map(|d| d.saturating_sub(now)) {
        // Overdue: no picture could be had (no network, no favorite), not again at once.
        Some(0) => 60,
        left => left.map_or(300, |s| s.min(300)),
    })
}

/// `changed` + the interval, or the next local midnight (Monday's, weekly) after it.
fn next_change(changed: i64, interval: WallpaperInterval, offset: i64) -> Option<i64> {
    const DAY: i64 = 24 * 3600;
    let day = (changed + offset).div_euclid(DAY);
    let next = match interval {
        WallpaperInterval::Minutes(0) => return None,
        WallpaperInterval::Minutes(m) => return Some(changed + i64::from(m) * 60),
        WallpaperInterval::Daily => day + 1,
        // 1970-01-01 was a Thursday: Monday is 0.
        WallpaperInterval::Weekly => day - (day + 3).rem_euclid(7) + 7,
    };
    Some(next * DAY - offset)
}

/// Local time minus UTC, in seconds.
// shortcut: today's offset, also for a midnight across a DST change (an hour off once or twice a
// year); SystemTimeToTzSpecificLocalTime if it ever matters.
fn utc_offset() -> i64 {
    use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    // SAFETY: plain reads of the clock.
    let (l, u) = unsafe { (GetLocalTime(), GetSystemTime()) };
    let secs = |t: &windows::Win32::Foundation::SYSTEMTIME| {
        i64::from(t.wHour) * 3600 + i64::from(t.wMinute) * 60 + i64::from(t.wSecond)
    };
    let mut d = secs(&l) - secs(&u);
    // Across midnight: the offset is within a day.
    if l.wDay != u.wDay {
        d += if (l.wYear, l.wMonth, l.wDay) > (u.wYear, u.wMonth, u.wDay) {
            86400
        } else {
            -86400
        };
    }
    d
}

fn run(rx: Receiver<Msg>) {
    // SAFETY: COM for this thread (the desktop wallpaper, the lock screen, downloads).
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let _ = std::fs::create_dir_all(folder(false));
    let _ = std::fs::create_dir_all(folder(true));
    let _ = std::fs::create_dir_all(excluded());
    let mut st = State::load();
    publish(&st, false);
    let mut cfg: Option<WallpaperConfig> = None;
    // A picture is being downloaded; the last one could not be.
    let (mut busy, mut offline) = (false, false);
    loop {
        // Until the next change on the timer; the clock looked at again every few minutes (the
        // wait does not count the time asleep, and a new day comes on waking).
        let next = cfg
            .as_ref()
            .filter(|_| !st.paused)
            .and_then(|c| due(st.changed, c.interval));
        let msg = match rx.recv_timeout(wait(next, now())) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // One more picture ahead, if there is room.
        let mut more = true;
        match msg {
            Some(Msg::Configure(new)) => {
                cfg = new;
                (st.waiting, st.asked) = (false, None);
                // Nothing shown yet, or for too long: the next picture now.
                if let Some(c) = &cfg {
                    sift(&mut st, c);
                    let overdue = !st.paused && due(st.changed, c.interval).is_some_and(|d| d <= now());
                    if overdue || st.history.is_empty() {
                        step(&mut st, c, 1);
                    }
                }
            }
            Some(Msg::Cmd(c)) => match &cfg {
                Some(cf) => act(&mut st, cf, c),
                None => continue,
            },
            Some(Msg::Fetched(f)) => {
                busy = false;
                // (The source may have changed meanwhile.)
                let current = f.source == st.source;
                let miss = f.got.as_ref().err().copied().filter(|_| current);
                (more, offline) = (miss.is_none(), miss == Some(Miss::Network));
                st.small = f.small;
                match f.got {
                    Ok(p) if current => st.ahead.push(p),
                    Ok(p) => drop(std::fs::remove_file(p.path())),
                    Err(_) => {}
                }
                if let Some(c) = &cfg {
                    sift(&mut st, c);
                    if let Some(why) = miss.filter(|_| st.waiting) {
                        if st.asked.is_some() {
                            *MISSED.lock().unwrap_or_else(PoisonError::into_inner) = Some((Instant::now(), why));
                        }
                        (st.waiting, st.asked) = (false, None);
                    }
                    if st.waiting {
                        step(&mut st, c, 1);
                    }
                }
            }
            Some(Msg::More) => {}
            None => match &cfg {
                Some(cf) if next.is_some_and(|d| d <= now()) => step(&mut st, cf, 1),
                // Another try, a few minutes after one that failed.
                Some(_) if offline => {}
                _ => continue,
            },
        }
        st.save();
        // The next new pictures, downloaded now rather than when asked for.
        if let Some(c) = cfg
            .as_ref()
            .filter(|c| more && !busy && !c.favorites_only)
            .filter(|c| st.ahead.len() < wanted(c.preload, SEEN.load(Ordering::Relaxed)))
        {
            let (mut st, c) = (st.clone(), c.clone());
            let fetch = move || {
                // SAFETY: COM for this thread.
                unsafe {
                    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                let got = fetch_ahead(&mut st, &c);
                send(Msg::Fetched(Fetched {
                    got,
                    small: st.small,
                    source: st.source,
                }));
            };
            busy = std::thread::Builder::new()
                .name("wallpaper-fetch".into())
                .spawn(fetch)
                .inspect_err(|e| tracing::warn!("wallpaper: cannot download: {e}"))
                .is_ok();
        }
        publish(&st, busy);
        crate::ui::bar::wake();
        crate::ui::gallery::refresh();
        crate::ui::corner::refresh();
    }
}

/// Where new pictures come from.
fn source(cfg: &WallpaperConfig) -> String {
    match cfg.from_github {
        true => format!("github {}", cfg.github.join(", ")),
        false => "spotlight".into(),
    }
}

/// Of the pictures to come, those of another source, or too small now, go.
fn sift(st: &mut State, cfg: &WallpaperConfig) {
    let (source, least) = (source(cfg), least(cfg.min_size));
    if cfg.favorites_only {
        return;
    }
    let other = !st.source.is_empty() && st.source != source;
    st.ahead.retain(|p| {
        let mut start = Vec::new();
        // (Its size is far before that.)
        let read = std::fs::File::open(p.path()).and_then(|f| f.take(1 << 20).read_to_end(&mut start));
        let keep = p.favorite || !other && read.is_ok() && !size_of(&start).is_some_and(|s| too_small(s, least));
        if !keep {
            let _ = std::fs::remove_file(p.path());
        }
        keep
    });
    st.source = source;
}

/// What the others see of `st`, one more picture being downloaded or not.
fn publish(st: &State, fetching: bool) {
    *ALBUM.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(Album {
        history: st.history.clone(),
        pos: st.pos,
        ahead: st.ahead.clone(),
        banned: st.banned.iter().filter(|p| p.path().exists()).cloned().collect(),
        fetching,
        paused: st.paused,
    }));
    *ASKED.lock().unwrap_or_else(PoisonError::into_inner) = st.asked;
}

fn act(st: &mut State, cfg: &WallpaperConfig, c: WallpaperCmd) {
    let ask = |st: &mut State| {
        step(st, cfg, 1);
        if st.waiting {
            st.asked.get_or_insert_with(Instant::now);
        }
    };
    match c {
        WallpaperCmd::Next => ask(st),
        WallpaperCmd::Previous => step(st, cfg, -1),
        WallpaperCmd::Pause => {
            st.paused = !st.paused;
            // The timer starts again from now.
            st.changed = now();
        }
        WallpaperCmd::Favorite(id) => {
            let Some(id) = id.or_else(|| Some(st.history.get(st.pos)?.id.clone())) else {
                return;
            };
            if let Some(p) = st.history.iter_mut().chain(&mut st.ahead).find(|p| p.id == id) {
                set_favorite(p, !p.favorite);
            }
        }
        WallpaperCmd::Ban(id) => {
            let shown = st.history.get(st.pos).map(|p| p.id.clone());
            let Some(id) = id.or_else(|| shown.clone()) else { return };
            let Some(mut p) = st.remove(&id) else {
                return tracing::info!("wallpaper: no picture {id}");
            };
            tracing::info!("wallpaper: '{}' banned", p.title);
            set_favorite(&mut p, false);
            let from = p.path();
            p.banned = true;
            if let Err(e) = std::fs::rename(&from, p.path()) {
                tracing::warn!("wallpaper: cannot keep '{}': {e}", p.title);
                let _ = std::fs::remove_file(from);
            }
            st.banned.push(p);
            // The file of the oldest ones goes; they stay banned.
            for p in st.banned.iter().rev().skip(cfg.keep) {
                let _ = std::fs::remove_file(p.path());
            }
            if shown != Some(id) {
                return;
            }
            // The picture that followed it, or a new one.
            if cfg.favorites_only || st.pos >= st.history.len() {
                st.pos = st.pos.min(st.history.len().saturating_sub(1));
                ask(st);
            } else {
                show(st, cfg);
            }
        }
        WallpaperCmd::Show(id) => {
            if let Some(i) = st.ahead.iter().position(|p| p.id == id) {
                show_new(st, cfg, i + 1);
            } else if let Some(i) = st.history.iter().position(|p| p.id == id) {
                st.pos = i;
                show(st, cfg);
            }
        }
        WallpaperCmd::Restore(id) => {
            if let Some(p) = st.restore(&id) {
                tracing::info!("wallpaper: '{}' no longer banned", p.title);
                // (Nothing was left to show.)
                if st.history.len() == 1 {
                    show(st, cfg);
                }
            }
        }
        // Done by `command`.
        WallpaperCmd::Info | WallpaperCmd::Folder | WallpaperCmd::Gallery => {}
    }
}

/// Star `p` (a copy in the favorites folder, kept for good) or unstar it.
fn set_favorite(p: &mut Picture, on: bool) {
    if p.favorite == on {
        return;
    }
    let (cache, fav) = (
        folder(false).join(format!("{}.jpg", p.id)),
        folder(true).join(format!("{}.jpg", p.id)),
    );
    let ok = if on {
        std::fs::read(&cache)
            .and_then(|data| crate::conf::write_atomic(&fav, data))
            .is_ok()
    } else if cache.exists() {
        std::fs::remove_file(&fav).is_ok() || !fav.exists()
    } else {
        std::fs::rename(&fav, &cache).is_ok()
    };
    if ok {
        p.favorite = on;
    } else {
        tracing::warn!("wallpaper: cannot {} '{}'", if on { "star" } else { "unstar" }, p.title);
    }
}

/// The next (`dir` 1) or previous (-1) picture: in the history, or a new one past its end; only
/// the favorites with `source = favorites`.
fn step(st: &mut State, cfg: &WallpaperConfig, dir: i32) {
    if cfg.favorites_only {
        match st.next_favorite(dir) {
            Some(i) => st.pos = i,
            None => return tracing::info!("wallpaper: no favorite yet"),
        }
    } else if dir < 0 {
        if st.pos == 0 {
            return;
        }
        st.pos -= 1;
    } else if st.pos + 1 < st.history.len() {
        st.pos += 1;
    } else {
        if st.ahead.is_empty() {
            st.waiting = true;
            return;
        }
        return show_new(st, cfg, 1);
    }
    show(st, cfg);
}

/// Show the `n`th picture to come, at the end of the history.
fn show_new(st: &mut State, cfg: &WallpaperConfig, n: usize) {
    st.arrive(n);
    for p in st.prune(cfg.keep) {
        let _ = std::fs::remove_file(p.path());
    }
    show(st, cfg);
}

/// Put the picture at `st.pos` on the desktop (and the lock screen).
fn show(st: &mut State, cfg: &WallpaperConfig) {
    let Some(p) = st.history.get(st.pos) else { return };
    let path = p.path();
    st.changed = now();
    (st.waiting, st.asked) = (false, None);
    match set_desktop(&path, cfg) {
        Ok(()) => tracing::info!("wallpaper: '{}' ({})", p.title, p.id),
        Err(e) => tracing::warn!("wallpaper: cannot show {}: {e}", path.display()),
    }
    if cfg.lock_screen {
        if let Err(e) = set_lock_screen(&path) {
            tracing::warn!("wallpaper: cannot put it on the lock screen: {e}");
        }
    }
}

/// Explorer's old wallpaper interface (not in the `windows` crate): the only one whose change
/// cross-fades. Only the methods up to `SetWallpaper` are declared (the vtable is in this order).
#[allow(non_snake_case)]
mod active_desktop {
    use windows::core::{IUnknown, IUnknown_Vtbl, HRESULT, PCWSTR, PWSTR};

    #[windows_core::interface("F490EB00-1240-11D1-9888-006097DEACF9")]
    pub unsafe trait IActiveDesktop: IUnknown {
        fn ApplyChanges(&self, flags: u32) -> HRESULT;
        fn GetWallpaper(&self, buf: PWSTR, cch: u32, reserved: u32) -> HRESULT;
        fn SetWallpaper(&self, path: PCWSTR, reserved: u32) -> HRESULT;
    }

    /// Set `file` and apply it with `flags` (the macro keeps the methods to this module). Its
    /// result says nothing (E_FAIL while the picture does change): false only if not even set.
    pub unsafe fn set(ad: &IActiveDesktop, file: PCWSTR, flags: u32) -> bool {
        if ad.SetWallpaper(file, 0).is_err() {
            return false;
        }
        let _ = ad.ApplyChanges(flags);
        true
    }
}
use active_desktop::IActiveDesktop;

/// Put `path` on every monitor, coming in as `cfg` says.
fn set_desktop(path: &Path, cfg: &WallpaperConfig) -> windows::core::Result<()> {
    if !cfg.anim.enabled {
        return set_plain(path);
    }
    if crate::ui::scene::change(path, cfg.anim, cfg.effect) {
        return Ok(());
    }
    // Windows' own cross-fade, else.
    let file = HSTRING::from(path.as_os_str());
    // SAFETY: COM calls on objects of our own; `file` outlives them.
    unsafe {
        fill_screens()?;
        // On a thread of its own: IActiveDesktop fades only from a single-threaded apartment
        // (this thread is multithreaded, for WinRT).
        let faded = std::thread::scope(|sc| {
            sc.spawn(|| {
                let _ = windows::Win32::System::Com::CoInitializeEx(
                    None,
                    windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                );
                fade_to(&file)
            })
            .join()
            .unwrap_or(false)
        });
        if faded {
            return Ok(());
        }
    }
    set_plain(path)
}

/// Windows' wallpapers, which fill the screens.
unsafe fn fill_screens() -> windows::core::Result<IDesktopWallpaper> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    let dw: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
    // Only when needed: it applies the wallpaper shown again.
    if dw.GetPosition().ok() != Some(DWPOS_FILL) {
        dw.SetPosition(DWPOS_FILL)?;
    }
    Ok(dw)
}

/// Put `path` on every monitor, at once.
pub fn set_plain(path: &Path) -> windows::core::Result<()> {
    let file = HSTRING::from(path.as_os_str());
    // SAFETY: a COM call on an object of our own; `file` outlives it. (No monitor: every monitor.)
    unsafe { fill_screens()?.SetWallpaper(PCWSTR::null(), PCWSTR(file.as_ptr())) }
}

/// Windows' own copy of the wallpaper: rewritten when a new one is applied.
fn transcoded_stamp() -> Option<SystemTime> {
    let dir = std::env::var_os("APPDATA")?;
    let file = Path::new(&dir).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

/// The cross-fading change: message 0x052C makes Explorer create the layer behind the desktop
/// icons (WorkerW), then `IActiveDesktop` applies the picture, which fades in. True if applied.
unsafe fn fade_to(file: &HSTRING) -> bool {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SendMessageTimeoutW, SMTO_NORMAL};
    const CLSID_ACTIVE_DESKTOP: windows::core::GUID =
        windows::core::GUID::from_u128(0x75048700_ef1f_11d0_9888_006097deacf9);
    // AD_APPLY_ALL | AD_APPLY_FORCE | AD_APPLY_BUFFERED_REFRESH.
    const APPLY: u32 = 0x7 | 0x8 | 0x10;
    if let Ok(progman) = FindWindowW(windows::core::w!("Progman"), PCWSTR::null()) {
        SendMessageTimeoutW(progman, 0x052C, WPARAM(0), LPARAM(0), SMTO_NORMAL, 1000, None);
    }
    let Ok(ad) = CoCreateInstance::<_, IActiveDesktop>(&CLSID_ACTIVE_DESKTOP, None, CLSCTX_ALL) else {
        return false;
    };
    let before = transcoded_stamp();
    if !active_desktop::set(&ad, PCWSTR(file.as_ptr()), APPLY) {
        return false;
    }
    // Windows' copy of the wallpaper tells whether it was applied.
    let applied = transcoded_stamp() != before;
    if !applied {
        tracing::info!("wallpaper: no cross-fade (IActiveDesktop did not apply it)");
    }
    applied
}

fn set_lock_screen(path: &Path) -> windows::core::Result<()> {
    use windows::Storage::StorageFile;
    use windows::System::UserProfile::LockScreen;
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
    LockScreen::SetImageFileAsync(&file)?.join()
}

/// Download `url` to `to` (at once, when all of it is there).
fn download(url: &str, to: &Path) -> bool {
    let done = fetch(url, |_| false).and_then(|data| Ok(crate::conf::write_atomic(to, data)?));
    if let Err(e) = &done {
        tracing::warn!("wallpaper: cannot download {url}: {e}");
    }
    done.is_ok()
}

/// Download `p`; one smaller than `least` only until its size is read, and it is remembered.
/// The picture, None if it is too small.
fn take(st: &mut State, p: Picture, url: &str, least: (u32, u32)) -> Result<Option<Picture>, Miss> {
    let small = |data: &[u8]| size_of(data).filter(|&s| too_small(s, least));
    let got = fetch(url, |start| small(start).is_some()).and_then(|data| match small(&data) {
        None => Ok(crate::conf::write_atomic(&p.path(), data).map(|()| None)?),
        size => Ok(size),
    });
    match got {
        Ok(None) => Ok(Some(p)),
        Ok(Some((w, h))) => {
            let (lw, lh) = least;
            tracing::info!("wallpaper: '{}' left out, {w} x {h} (at least {lw} x {lh})", p.title);
            st.small.insert(p.id, (w, h));
            Ok(None)
        }
        Err(e) => {
            tracing::warn!("wallpaper: cannot download {url}: {e}");
            Err(Miss::Network)
        }
    }
}

/// The least width and height of a new picture: `percent` of the main monitor's.
fn least(percent: i32) -> (u32, u32) {
    let main = super::monitor::enumerate().into_iter().find(|m| m.primary);
    main.map_or((0, 0), |m| {
        let part = |side: i32| (side * percent / 100).max(0) as u32;
        (part(m.rect.w), part(m.rect.h))
    })
}

/// Both sides count: the picture is enlarged until it fills the screen.
fn too_small((w, h): (u32, u32), (least_w, least_h): (u32, u32)) -> bool {
    w < least_w || h < least_h
}

/// Width and height of the PNG or JPEG that starts with `data` (None: further on, or another format).
// shortcut: as stored, a photo turned by its EXIF orientation has them swapped; read that tag if
// such pictures get left out.
fn size_of(data: &[u8]) -> Option<(u32, u32)> {
    let be = |at: usize, n: usize| Some(data.get(at..at + n)?.iter().fold(0, |v, &b| v << 8 | u32::from(b)));
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be(16, 4)?, be(20, 4)?));
    }
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    // From one segment to the next, up to the one of the frame (SOF).
    let mut at = 2;
    loop {
        match (be(at, 1)?, be(at + 1, 1)?) {
            (0xFF, 0xC4 | 0xC8 | 0xCC) => at += 2 + be(at + 2, 2)? as usize,
            (0xFF, 0xC0..=0xCF) => return Some((be(at + 7, 2)?, be(at + 5, 2)?)),
            // Padding.
            (0xFF, 0xFF) => at += 1,
            // The picture itself, or its end.
            (0xFF, 0xD9 | 0xDA) => return None,
            (0xFF, _) => at += 2 + be(at + 2, 2)? as usize,
            _ => return None,
        }
    }
}

/// The most a download takes: all of it is in memory. (GitHub takes no larger file.)
const MOST: usize = 100 << 20;

/// What `url` holds, or its beginning only, as soon as that is `enough`. An error above [`MOST`].
fn fetch(url: &str, enough: impl Fn(&[u8]) -> bool) -> windows::core::Result<Vec<u8>> {
    use windows::Win32::Foundation::E_OUTOFMEMORY;
    use windows::Win32::System::Com::Urlmon::URLOpenBlockingStreamW;
    let mut stream = None;
    let mut data = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    // SAFETY: `stream` and `n` outlive the calls, `buf` is ours, its size passed with it.
    unsafe {
        URLOpenBlockingStreamW(None, &HSTRING::from(url), &mut stream, 0, None)?;
        let stream = stream.ok_or_else(windows::core::Error::empty)?;
        loop {
            let mut n = 0u32;
            stream
                .Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n))
                .ok()?;
            if n == 0 {
                return Ok(data);
            }
            data.extend_from_slice(&buf[..n as usize]);
            if data.len() > MOST {
                return Err(windows::core::Error::new(E_OUTOFMEMORY, "too large"));
            }
            if enough(&data) {
                return Ok(data);
            }
        }
    }
}

/// Windows' locale ("fr-FR") and its country ("FR").
fn locale() -> (String, String) {
    let mut buf = [0u16; 85];
    // SAFETY: the buffer is ours, its size passed with it.
    let n = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buf) };
    let name = String::from_utf16_lossy(&buf[..(n.max(1) as usize - 1)]);
    let country = name
        .rsplit('-')
        .next()
        .filter(|c| c.len() == 2)
        .unwrap_or("US")
        .to_uppercase();
    (if name.is_empty() { "en-US".into() } else { name }, country)
}

/// The pictures of one answer of the service.
fn parse_answer(text: &str) -> Vec<(Picture, String)> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let items = v["batchrsp"]["items"].as_array().cloned().unwrap_or_default();
    items
        .iter()
        .filter_map(|it| {
            // Each item is JSON again, in a string.
            let item: Value = serde_json::from_str(it["item"].as_str()?).ok()?;
            let ad = &item["ad"];
            let s = |k: &str| ad[k].as_str().unwrap_or_default().trim().to_string();
            let url = ad["landscapeImage"]["asset"].as_str()?.to_string();
            let hover = s("iconHoverText");
            let p = Picture {
                id: s("entityId"),
                title: s("title"),
                place: hover.lines().next().unwrap_or_default().trim().to_string(),
                copyright: s("copyright"),
                link: s("ctaUri"),
                ..Default::default()
            };
            (safe_id(&p.id) && url.starts_with("https://")).then_some((p, url))
        })
        .collect()
}

/// Download one new picture ahead (not seen, not banned, large enough): from GitHub or Windows
/// Spotlight.
fn fetch_ahead(st: &mut State, cfg: &WallpaperConfig) -> Result<Picture, Miss> {
    let least = least(cfg.min_size);
    if cfg.from_github {
        fetch_github(st, &cfg.github, least)
    } else {
        fetch_spotlight(st, least)
    }
}

/// Spotlight's new picture, from at most two answers.
fn fetch_spotlight(st: &mut State, least: (u32, u32)) -> Result<Picture, Miss> {
    let (locale, country) = locale();
    let answer = dir().join("answer.json");
    let mut miss = Miss::Nothing;
    for _ in 0..2 {
        if !download(&format!("{API}&country={country}&locale={locale}"), &answer) {
            return Err(Miss::Network);
        }
        let text = std::fs::read_to_string(&answer).unwrap_or_default();
        let _ = std::fs::remove_file(&answer);
        for (p, url) in parse_answer(&text) {
            if !st.wants(&p.id, least) {
                continue;
            }
            match take(st, p, &url, least) {
                Ok(Some(p)) => return Ok(p),
                Ok(None) => {}
                Err(why) => miss = why,
            }
        }
    }
    let (w, h) = least;
    tracing::info!("wallpaper: no new picture of at least {w} x {h} from Windows Spotlight");
    Err(miss)
}

/// `s` in a URL: every byte but letters, digits, `-._~` and `/` percent-encoded.
fn url_path(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The pictures (JPEG, PNG) of a repository's list of files (GitHub's `git/trees` answer) under
/// the folder of `repo` (`owner/repo[/folder]`), with their download address. The id is the
/// file's git hash: the same picture under two names is one.
fn parse_tree(text: &str, repo: &str) -> Vec<(Picture, String)> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut parts = repo.splitn(3, '/');
    let (owner, name) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let folder = parts
        .next()
        .map(|f| format!("{}/", f.trim_matches('/')))
        .unwrap_or_default();
    let files = v["tree"].as_array().cloned().unwrap_or_default();
    files
        .iter()
        .filter_map(|f| {
            let path = f["path"].as_str()?;
            let lower = path.to_ascii_lowercase();
            let picture = [".jpg", ".jpeg", ".png"].iter().any(|e| lower.ends_with(e));
            if f["type"].as_str() != Some("blob") || !picture || !path.starts_with(&folder) {
                return None;
            }
            let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
            let p = Picture {
                id: f["sha"].as_str()?.to_string(),
                title: file.rsplit_once('.').map_or(file, |(stem, _)| stem).replace('_', " "),
                place: dir.rsplit('/').next().unwrap_or_default().to_string(),
                copyright: format!("{owner}/{name}"),
                link: format!("https://github.com/{owner}/{name}/blob/HEAD/{}", url_path(path)),
                ..Default::default()
            };
            let url = format!(
                "https://raw.githubusercontent.com/{owner}/{name}/HEAD/{}",
                url_path(path)
            );
            safe_id(&p.id).then_some((p, url))
        })
        .collect()
}

/// A repository's list of files: downloaded again once a day (GitHub allows 60 asks an hour).
fn github_list(repo: &str) -> String {
    let mut parts = repo.splitn(3, '/');
    let (owner, name) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let folder = dir().join("github");
    let file = folder.join(format!("{owner}_{name}.json"));
    let fresh = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < GITHUB_LIST_AGE);
    if !fresh {
        let _ = std::fs::create_dir_all(&folder);
        // A failed download keeps the old list, if any.
        download(
            &format!("https://api.github.com/repos/{owner}/{name}/git/trees/HEAD?recursive=1"),
            &file,
        );
    }
    std::fs::read_to_string(&file).unwrap_or_default()
}

/// A new picture from the `repos`, picked at random.
fn fetch_github(st: &mut State, repos: &[String], least: (u32, u32)) -> Result<Picture, Miss> {
    use std::hash::{BuildHasher, RandomState};
    if repos.is_empty() {
        tracing::warn!("wallpaper: source = github but no wallpaper:github repository");
        return Err(Miss::Nothing);
    }
    let lists: Vec<String> = repos.iter().map(|r| github_list(r)).collect();
    if lists.iter().all(String::is_empty) {
        return Err(Miss::Network);
    }
    let mut new: Vec<(Picture, String)> = repos
        .iter()
        .zip(&lists)
        .flat_map(|(r, list)| parse_tree(list, r))
        .filter(|(p, _)| st.wants(&p.id, least))
        .collect();
    // A few tries: a file can fail to download, and up to half of a repository be thumbnails.
    let (mut failed, mut small) = (0, 0);
    while failed < 3 && small < 10 && !new.is_empty() {
        let i = (RandomState::new().hash_one(st.history.len()) % new.len() as u64) as usize;
        let (p, url) = new.swap_remove(i);
        match take(st, p, &url, least) {
            Ok(Some(p)) => return Ok(p),
            Ok(None) => small += 1,
            Err(_) => failed += 1,
        }
    }
    if failed > 0 {
        return Err(Miss::Network);
    }
    let (w, h) = least;
    tracing::info!(
        "wallpaper: no new picture of at least {w} x {h} from {}",
        repos.join(", ")
    );
    Err(Miss::Nothing)
}

/// Test favorites for the launcher (turned on).
#[cfg(test)]
pub fn set_test_favorites(v: Vec<Picture>) {
    ENABLED.store(true, Ordering::Relaxed);
    *ALBUM.lock().unwrap() = Some(Arc::new(Album {
        history: v,
        ..Default::default()
    }));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_download_has_a_limit() {
        let file = std::env::temp_dir().join(format!("wixen-most-{}", std::process::id()));
        let url = format!("file:///{}", file.display());
        let got = [100, MOST as u64 + 1].map(|size| {
            std::fs::File::create(&file).unwrap().set_len(size).unwrap();
            fetch(&url, |_| false).map(|data| data.len()).ok()
        });
        let _ = std::fs::remove_file(&file);
        assert_eq!(got, [Some(100), None]);
    }

    #[test]
    fn waits_even_when_overdue() {
        let secs = |due| wait(due, 1000).as_secs();
        assert_eq!((secs(None), secs(Some(1005)), secs(Some(9999))), (300, 5, 300));
        assert_eq!((secs(Some(1000)), secs(Some(0))), (60, 60));
    }

    #[test]
    fn more_to_come_as_the_gallery_goes_over_them() {
        assert_eq!((wanted(4, 0), wanted(4, 3), wanted(4, 100)), (4, 7, MOST_AHEAD));
    }

    #[test]
    fn next_change_on_the_calendar() {
        // Wednesday 2026-12-09 23:30 local, an hour ahead of UTC.
        let (offset, wed) = (3600, 1_796_855_400);
        let local = |t: i64| t + offset;
        let at = |i| next_change(wed, i, offset).map(local);
        assert_eq!(at(WallpaperInterval::Minutes(0)), None);
        assert_eq!(at(WallpaperInterval::Minutes(90)), Some(local(wed) + 5400));
        // Thursday 00:00, then Monday 2026-12-14 00:00 (local).
        assert_eq!(at(WallpaperInterval::Daily), Some(1_796_860_800));
        assert_eq!(at(WallpaperInterval::Weekly), Some(1_797_206_400));
        // Shown at midnight sharp: the next day.
        assert_eq!(
            next_change(1_796_860_800 - offset, WallpaperInterval::Daily, offset).map(local),
            Some(1_796_947_200)
        );
    }

    use super::*;

    fn pic(id: &str, favorite: bool) -> Picture {
        Picture {
            id: id.into(),
            title: format!("t{id}"),
            place: String::new(),
            copyright: "© x".into(),
            favorite,
            ..Default::default()
        }
    }

    #[test]
    fn state_survives_the_file() {
        let st = State {
            history: vec![pic("1", false), pic("2", true)],
            pos: 1,
            ahead: vec![pic("3", false)],
            source: "spotlight".into(),
            banned: vec![Picture {
                banned: true,
                ..pic("9", false)
            }],
            small: HashMap::from([("8".into(), (320, 180))]),
            paused: true,
            changed: 42,
            ..Default::default()
        };
        assert_eq!(
            State::from_json(&serde_json::from_str(&st.to_json().to_string()).unwrap()),
            st
        );
        // Banned by an older version: its id only.
        let old = State::from_json(&json!({"banned": ["7", "..\\x"]}));
        assert!(old.knows("7") && old.banned.len() == 1 && old.banned[0].banned);
        // An id that is not a plain file name is dropped.
        assert!(Picture::from_json(&json!({"id": "..\\x"})).is_none());
        assert!(st.knows("9") && st.knows("3") && !st.knows("4"));
        // Left out for its size: wanted again with a lower `min_size`.
        assert!(!st.wants("8", (1440, 810)) && st.wants("8", (320, 180)) && !st.wants("9", (0, 0)));
    }

    #[test]
    fn reads_the_size_at_the_start_of_a_picture() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x07\x80\0\0\x04\x38\x08\x02";
        assert_eq!(size_of(png), Some((1920, 1080)));
        // A comment holding what looks like a frame, a Huffman table (C4), padding, then the frame.
        let jpg = b"\xFF\xD8\xFF\xFE\0\x06\xFF\xC0\0\x11\xFF\xC4\0\x03\0\xFF\xFF\xC2\0\x11\x08\0\xB4\x01\x40\x03";
        assert_eq!(size_of(jpg), Some((320, 180)));
        // Not read far enough, no frame, another format.
        assert!((0..jpg.len() - 1).all(|n| size_of(&jpg[..n]).is_none()));
        assert_eq!(size_of(b"\xFF\xD8\xFF\xDA\0\x02"), None);
        assert_eq!(size_of(b"RIFF\0\0\0\0WEBPVP8 "), None);
    }

    #[test]
    fn a_picture_needs_both_its_sides() {
        let least = (1440, 810);
        assert!(!too_small((1440, 900), least) && !too_small((6190, 1032), least));
        assert!(too_small((1280, 1280), least) && too_small((2560, 800), least));
        assert!(!too_small((1, 1), (0, 0)));
    }

    #[test]
    fn favorites_go_round_and_pruning_keeps_them() {
        let mut st = State {
            history: vec![
                pic("1", true),
                pic("2", false),
                pic("3", true),
                pic("4", false),
                pic("5", false),
            ],
            pos: 3,
            ..Default::default()
        };
        assert_eq!(st.next_favorite(1), Some(0));
        assert_eq!(st.next_favorite(-1), Some(2));
        let gone = st.prune(1);
        assert_eq!(gone.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["2", "5"]);
        assert_eq!(st.history[st.pos].id, "4");
    }

    #[test]
    fn a_picture_goes_without_moving_the_one_shown() {
        let mut st = State {
            history: vec![pic("1", false), pic("2", false), pic("3", false)],
            pos: 1,
            ahead: vec![pic("4", false), pic("5", false)],
            ..Default::default()
        };
        let shown = |st: &State| st.history[st.pos].id.clone();
        // To come, before the one shown, after it, unknown.
        assert_eq!(st.remove("4").map(|p| p.id), Some("4".into()));
        assert_eq!((shown(&st), st.ahead.len()), ("2".into(), 1));
        assert!(st.remove("1").is_some() && shown(&st) == "2");
        assert!(st.remove("9").is_none() && st.history.len() == 2);
        // The one shown leaves its place to the next.
        assert!(st.remove("2").is_some() && shown(&st) == "3");
        // One to come is shown last, from anywhere in the history; those before it stay before it.
        st.history.push(pic("6", false));
        st.ahead.extend([pic("7", false), pic("8", false)]);
        st.arrive(2);
        let ids = |list: &[Picture]| list.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        assert_eq!(
            (shown(&st), ids(&st.history)),
            ("7".into(), ["3", "6", "5", "7"].map(String::from).into())
        );
        assert_eq!(ids(&st.ahead), ["8"]);
    }

    #[test]
    fn reads_a_github_tree() {
        let tree = json!({"tree": [
            {"path": "nature/Big Lake.JPG", "type": "blob", "sha": "abc123"},
            {"path": "nature/sub/x.png", "type": "blob", "sha": "def456"},
            {"path": "nature/readme.md", "type": "blob", "sha": "111"},
            {"path": "city/y.jpg", "type": "blob", "sha": "222"},
            {"path": "nature/bad.jpg", "type": "blob", "sha": "../x"},
            {"path": "nature", "type": "tree", "sha": "333"}
        ]});
        let got = parse_tree(&tree.to_string(), "o/r/nature/");
        assert_eq!(
            got.iter().map(|(p, _)| p.id.as_str()).collect::<Vec<_>>(),
            ["abc123", "def456"]
        );
        let (p, url) = &got[0];
        assert_eq!(
            (p.title.as_str(), p.place.as_str(), p.copyright.as_str()),
            ("Big Lake", "nature", "o/r")
        );
        assert_eq!(url, "https://raw.githubusercontent.com/o/r/HEAD/nature/Big%20Lake.JPG");
        assert_eq!(got[1].0.place, "sub");
        assert_eq!(
            parse_tree(
                &json!({"tree": [{"path": "a_b.png", "type": "blob", "sha": "1"}]}).to_string(),
                "o/r"
            )[0]
            .0
            .title,
            "a b"
        );
        // The whole repository without a folder.
        assert_eq!(parse_tree(&tree.to_string(), "o/r").len(), 3);
    }

    #[test]
    fn reads_an_answer() {
        let item = json!({"ad": {"landscapeImage": {"asset": "https://x/y.jpg"}, "title": "T",
            "iconHoverText": "Place\r\n© someone", "copyright": "© someone", "ctaUri": "https://b", "entityId": "123"}});
        let answer = json!({"batchrsp": {"items": [{"item": item.to_string()}, {"item": "nope"}]}});
        let got = parse_answer(&answer.to_string());
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].0.place.as_str(), got[0].1.as_str()),
            ("Place", "https://x/y.jpg")
        );
    }
}
