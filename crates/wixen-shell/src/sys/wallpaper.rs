//! Windows Spotlight wallpapers (`wallpaper { ... }`): the pictures Windows shows on its desktop
//! with "Windows Spotlight", taken from the same service (or, with `source = github`, from picture
//! banks on GitHub), changed on demand and on a timer, with a
//! history, favorites and banned pictures, and the same picture on the lock screen. The next
//! picture is downloaded ahead, so "next" is instant.
//!
//! One worker thread does everything (downloads, COM); the bar and the launcher read [`shown`]
//! and [`favorites`]. The pictures and `wallpapers.json` live in the `wallpapers` folder next to
//! the configuration: `cache` for every picture, `favorites` for a copy of the starred ones.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows::core::{HSTRING, PCWSTR};
use wixen_core::actions::WallpaperCmd;
use wixen_core::config::{WallpaperConfig, WallpaperInterval};

/// The service behind Windows Spotlight on the desktop (4 pictures per answer).
const API: &str = "https://fd.api.iris.microsoft.com/v4/api/selection?placement=88000820&bcnt=4&fmt=json";
/// A GitHub repository's list of files is downloaded again after this long.
const GITHUB_LIST_AGE: Duration = Duration::from_secs(24 * 3600);

/// A picture of the history.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub id: String,
    pub title: String,
    /// Where it was taken.
    pub place: String,
    pub copyright: String,
    /// The page about it.
    pub link: String,
    pub favorite: bool,
}

impl Picture {
    /// Its file: the favorites' copy for a favorite.
    pub fn path(&self) -> PathBuf {
        folder(self.favorite).join(format!("{}.jpg", self.id))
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
        })
    }
}

/// An id is used as a file name: digits and letters only.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// What the worker keeps between runs (`wallpapers.json`).
#[derive(Default, Debug, PartialEq)]
struct State {
    /// Pictures shown, oldest first.
    history: Vec<Picture>,
    /// Index in `history` of the one shown.
    pos: usize,
    /// Downloaded, not shown yet.
    ahead: Vec<Picture>,
    banned: Vec<String>,
    paused: bool,
    /// When the picture last changed (Unix seconds).
    changed: u64,
}

impl State {
    fn to_json(&self) -> Value {
        let list = |v: &[Picture]| v.iter().map(Picture::to_json).collect::<Vec<_>>();
        json!({"history": list(&self.history), "pos": self.pos, "ahead": list(&self.ahead),
               "banned": self.banned, "paused": self.paused, "changed": self.changed})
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
            banned: v["banned"]
                .as_array()
                .map(|a| a.iter().filter_map(|b| b.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            paused: v["paused"].as_bool().unwrap_or(false),
            changed: v["changed"].as_u64().unwrap_or(0),
        }
    }

    fn load() -> State {
        std::fs::read_to_string(dir().join("wallpapers.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .map(|v| State::from_json(&v))
            .unwrap_or_default()
    }

    fn save(&self) {
        if let Err(e) = crate::conf::write_atomic(&dir().join("wallpapers.json"), self.to_json().to_string()) {
            tracing::warn!("wallpaper: cannot save its state: {e}");
        }
    }

    fn knows(&self, id: &str) -> bool {
        self.banned.iter().any(|b| b == id) || self.history.iter().chain(&self.ahead).any(|p| p.id == id)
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
}

static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
static ENABLED: AtomicBool = AtomicBool::new(false);
/// The picture shown and whether the timer is paused.
static SHOWN: Mutex<Option<(Picture, bool)>> = Mutex::new(None);
static FAVORITES: Mutex<Vec<Picture>> = Mutex::new(Vec::new());

/// The `wallpapers` folder next to the configuration.
pub fn dir() -> PathBuf {
    crate::conf::default_path().with_file_name("wallpapers")
}

fn folder(favorite: bool) -> PathBuf {
    dir().join(if favorite { "favorites" } else { "cache" })
}

/// Turned on: the picture shown (if any) and whether the timer is paused.
pub fn shown() -> Option<(Picture, bool)> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    SHOWN.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The favorites, oldest first (none while turned off).
pub fn favorites() -> Vec<Picture> {
    if !ENABLED.load(Ordering::Relaxed) {
        return Vec::new();
    }
    FAVORITES.lock().unwrap_or_else(PoisonError::into_inner).clone()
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
    let mut st = State::load();
    publish(&st);
    let mut cfg: Option<WallpaperConfig> = None;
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
        match msg {
            Some(Msg::Configure(new)) => {
                // Another source: the picture downloaded ahead was the old one's.
                if cfg
                    .as_ref()
                    .zip(new.as_ref())
                    .is_some_and(|(o, n)| (o.from_github, &o.github) != (n.from_github, &n.github))
                {
                    for p in st.ahead.drain(..) {
                        let _ = std::fs::remove_file(p.path());
                    }
                }
                cfg = new;
                // Nothing shown yet, or for too long: the next picture now.
                if let Some(c) = &cfg {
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
            None => match &cfg {
                Some(cf) if next.is_some_and(|d| d <= now()) => step(&mut st, cf, 1),
                _ => continue,
            },
        }
        st.save();
        publish(&st);
        crate::ui::bar::wake();
        // The next new picture, downloaded now rather than when asked for (not needed while
        // "next" still goes forward in the history).
        let new_next = st.pos + 1 >= st.history.len();
        if let Some(c) = cfg
            .as_ref()
            .filter(|c| !c.favorites_only && st.ahead.is_empty() && new_next)
        {
            fetch_ahead(&mut st, c);
            st.save();
        }
    }
}

/// The bar's and launcher's view of `st`.
fn publish(st: &State) {
    *SHOWN.lock().unwrap_or_else(PoisonError::into_inner) = st.history.get(st.pos).map(|p| (p.clone(), st.paused));
    *FAVORITES.lock().unwrap_or_else(PoisonError::into_inner) =
        st.history.iter().filter(|p| p.favorite).cloned().collect();
}

fn act(st: &mut State, cfg: &WallpaperConfig, c: WallpaperCmd) {
    match c {
        WallpaperCmd::Next => step(st, cfg, 1),
        WallpaperCmd::Previous => step(st, cfg, -1),
        WallpaperCmd::Pause => {
            st.paused = !st.paused;
            // The timer starts again from now.
            st.changed = now();
        }
        WallpaperCmd::Favorite => {
            if let Some(p) = st.history.get_mut(st.pos) {
                set_favorite(p, !p.favorite);
            }
        }
        WallpaperCmd::Ban => {
            if st.history.is_empty() {
                return;
            }
            let mut p = st.history.remove(st.pos);
            tracing::info!("wallpaper: '{}' banned", p.title);
            set_favorite(&mut p, false);
            let _ = std::fs::remove_file(p.path());
            st.banned.push(p.id);
            // The picture that followed it, or a new one.
            if cfg.favorites_only || st.pos >= st.history.len() {
                st.pos = st.pos.min(st.history.len().saturating_sub(1));
                step(st, cfg, 1);
            } else {
                show(st, cfg);
            }
        }
        WallpaperCmd::Show(id) => {
            if let Some(i) = st.history.iter().position(|p| p.id == id) {
                st.pos = i;
                show(st, cfg);
            }
        }
        // Done by `command`.
        WallpaperCmd::Info | WallpaperCmd::Folder => {}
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
            fetch_ahead(st, cfg);
        }
        if st.ahead.is_empty() {
            return;
        }
        st.history.push(st.ahead.remove(0));
        st.pos = st.history.len() - 1;
        for p in st.prune(cfg.keep) {
            let _ = std::fs::remove_file(p.path());
        }
    }
    show(st, cfg);
}

/// Put the picture at `st.pos` on the desktop (and the lock screen).
fn show(st: &mut State, cfg: &WallpaperConfig) {
    let Some(p) = st.history.get(st.pos) else { return };
    let path = p.path();
    st.changed = now();
    match set_desktop(&path) {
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

/// Put `path` on every monitor, cross-fading from the picture shown (falls back to a plain change).
fn set_desktop(path: &Path) -> windows::core::Result<()> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
    use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper, DWPOS_FILL};
    let file = HSTRING::from(path.as_os_str());
    // SAFETY: COM calls on objects of our own; `file` outlives them.
    unsafe {
        let dw: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        // Only when needed: it applies the wallpaper shown again, without a fade.
        if dw.GetPosition().ok() != Some(DWPOS_FILL) {
            dw.SetPosition(DWPOS_FILL)?;
        }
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
        // No monitor: every monitor.
        dw.SetWallpaper(PCWSTR::null(), PCWSTR(file.as_ptr()))
    }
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
    let done = fetch(url).and_then(|data| Ok(crate::conf::write_atomic(to, data)?));
    if let Err(e) = &done {
        tracing::warn!("wallpaper: cannot download {url}: {e}");
    }
    done.is_ok()
}

/// What `url` holds.
fn fetch(url: &str) -> windows::core::Result<Vec<u8>> {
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
                favorite: false,
            };
            (safe_id(&p.id) && url.starts_with("https://")).then_some((p, url))
        })
        .collect()
}

/// Download one new picture ahead (not seen, not banned): from GitHub or Windows Spotlight.
fn fetch_ahead(st: &mut State, cfg: &WallpaperConfig) {
    if cfg.from_github {
        fetch_github(st, &cfg.github);
    } else {
        fetch_spotlight(st);
    }
}

/// Spotlight's new picture, from at most two answers.
fn fetch_spotlight(st: &mut State) {
    let (locale, country) = locale();
    let answer = dir().join("answer.json");
    for _ in 0..2 {
        if !download(&format!("{API}&country={country}&locale={locale}"), &answer) {
            return;
        }
        let text = std::fs::read_to_string(&answer).unwrap_or_default();
        let _ = std::fs::remove_file(&answer);
        for (p, url) in parse_answer(&text) {
            if !st.knows(&p.id) && download(&url, &p.path()) {
                st.ahead.push(p);
                return;
            }
        }
    }
    tracing::info!("wallpaper: no new picture from Windows Spotlight");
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
                favorite: false,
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
fn fetch_github(st: &mut State, repos: &[String]) {
    use std::hash::{BuildHasher, RandomState};
    if repos.is_empty() {
        return tracing::warn!("wallpaper: source = github but no wallpaper:github repository");
    }
    let mut new: Vec<(Picture, String)> = repos
        .iter()
        .flat_map(|r| parse_tree(&github_list(r), r))
        .filter(|(p, _)| !st.knows(&p.id))
        .collect();
    // A few tries: a file can fail to download.
    for _ in 0..3 {
        if new.is_empty() {
            break;
        }
        let i = (RandomState::new().hash_one(st.history.len()) % new.len() as u64) as usize;
        let (p, url) = new.swap_remove(i);
        if download(&url, &p.path()) {
            st.ahead.push(p);
            return;
        }
    }
    tracing::info!("wallpaper: no new picture from {}", repos.join(", "));
}

/// Test favorites for the launcher (turned on).
#[cfg(test)]
pub fn set_test_favorites(v: Vec<Picture>) {
    ENABLED.store(true, Ordering::Relaxed);
    *FAVORITES.lock().unwrap() = v;
}

#[cfg(test)]
mod tests {
    #[test]
    fn waits_even_when_overdue() {
        let secs = |due| wait(due, 1000).as_secs();
        assert_eq!((secs(None), secs(Some(1005)), secs(Some(9999))), (300, 5, 300));
        assert_eq!((secs(Some(1000)), secs(Some(0))), (60, 60));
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
            link: String::new(),
            favorite,
        }
    }

    #[test]
    fn state_survives_the_file() {
        let st = State {
            history: vec![pic("1", false), pic("2", true)],
            pos: 1,
            ahead: vec![pic("3", false)],
            banned: vec!["9".into()],
            paused: true,
            changed: 42,
        };
        assert_eq!(
            State::from_json(&serde_json::from_str(&st.to_json().to_string()).unwrap()),
            st
        );
        // An id that is not a plain file name is dropped.
        assert!(Picture::from_json(&json!({"id": "..\\x"})).is_none());
        assert!(st.knows("9") && st.knows("3") && !st.knows("4"));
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
