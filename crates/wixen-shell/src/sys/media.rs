//! What is playing, for the bar's `media` module: the session Windows' media controls (SMTC)
//! call current (Spotify, a browser tab, the Media Player...), its cover and its position.
//! Sampled every second on a background thread, which also sends the play / skip commands.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBounds, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::sys::win::Win;
use crate::ui::launcher::{self, App};

/// Side of the cover, in pixels (drawn 1:1 in the bar).
pub const ART: u32 = 20;
const ART_RADIUS: f32 = 4.0;
/// Side of the mini player's cover (drawn at 72 px × the screen scale: sharp up to 200 %).
pub const ART_BIG: u32 = 144;
const ART_BIG_RADIUS: f32 = 16.0;

#[derive(Clone, Debug, Default)]
pub struct Media {
    /// Something plays or is paused (else the module hides, still holding the last track).
    pub active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// AppUserModelID of the application playing ("Spotify.exe", "Chrome"...).
    pub app: String,
    /// (position, duration) in seconds when sampled; None when the application gives no timeline.
    timeline: Option<(f64, f64)>,
    sampled: Option<Instant>,
    /// Cover: (stamp, premultiplied BGRA `ART` × `ART`, corners rounded).
    pub art: Option<(u64, Vec<u8>)>,
    /// The same cover, `ART_BIG` wide, for the mini player.
    pub art_big: Option<Arc<Vec<u8>>>,
}

impl Media {
    /// How far into the track (0..1), moving on from the sample while playing.
    pub fn progress(&self) -> Option<f32> {
        let (pos, dur) = self.times()?;
        Some((pos / dur) as f32)
    }

    /// (position, duration) in seconds now, moving on from the sample while playing.
    pub fn times(&self) -> Option<(f64, f64)> {
        let (pos, dur) = self.timeline?;
        let run = match (self.playing, self.sampled) {
            (true, Some(t)) => t.elapsed().as_secs_f64(),
            _ => 0.0,
        };
        Some(((pos + run).clamp(0.0, dur), dur))
    }

    /// A short name for the application playing: the launcher's, else "Spotify" for "Spotify.exe" or
    /// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".
    pub fn app_name(&self) -> String {
        self.name_in(&launcher::app_list())
    }

    fn name_in(&self, apps: &[App]) -> String {
        if let Some(a) = entry(&self.app, apps) {
            return a.name.clone();
        }
        let id = self.app.rsplit('!').next().unwrap_or_default();
        let id = id.strip_suffix(".exe").unwrap_or(id);
        id.rsplit('.').next().unwrap_or_default().to_string()
    }

    /// What the bar shows changed (not the position, which moves every sample).
    fn same_look(&self, o: &Media) -> bool {
        (self.active, self.playing, &self.title, &self.artist, &self.album)
            == (o.active, o.playing, &o.title, &o.artist, &o.album)
            && self.art.as_ref().map(|a| a.0) == o.art.as_ref().map(|a| a.0)
    }
}

/// The launcher's entry for `app`, when Windows' id for what plays is its AppUserModelID.
fn entry<'a>(app: &str, apps: &'a [App]) -> Option<&'a App> {
    apps.iter().find(|a| a.id.eq_ignore_ascii_case(app))
}

/// The programs `app` may be, without ".exe": what its id says ("Spotify.exe", "Chrome"), and the one
/// its entry in the launcher starts (the id may be a mere code: 308046B0AF4A39CB for Firefox).
pub fn programs(app: &str, apps: &[App]) -> Vec<String> {
    let target = entry(app, apps).and_then(|a| Path::new(a.target.as_deref()?).file_stem());
    let named = app.strip_suffix(".exe").unwrap_or(app).to_string();
    [Some(named), target.map(|t| t.to_string_lossy().into_owned())]
        .into_iter()
        .flatten()
        .collect()
}

enum Cmd {
    Toggle,
    Next,
    Previous,
    Show,
}

static STATE: Mutex<Option<Media>> = Mutex::new(None);
static CMDS: Mutex<Option<Sender<Cmd>>> = Mutex::new(None);
static ART_STAMP: AtomicU64 = AtomicU64::new(1);
/// The window `show_app` found, for the bar to bring to the front (0: none).
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Latest sample (None until the first one).
pub fn state() -> Option<Media> {
    STATE.lock().ok().and_then(|s| s.clone())
}

pub fn toggle() {
    send(Cmd::Toggle);
}

pub fn next() {
    send(Cmd::Next);
}

pub fn previous() {
    send(Cmd::Previous);
}

fn send(c: Cmd) {
    if let Some(tx) = CMDS.lock().ok().and_then(|g| g.clone()) {
        let _ = tx.send(c);
    }
}

/// Bring the window playing to the front: found on the media thread (a browser's tabs take a
/// moment to read), then taken by the bar (`take_shown`), which shows it.
pub fn show_app() {
    send(Cmd::Show);
}

/// The window `show_app` found, once.
pub fn take_shown() -> Option<u64> {
    Some(SHOWN.swap(0, Ordering::Relaxed)).filter(|id| *id != 0)
}

/// The window playing `m`. A browser has one id for all its windows: the one whose title (its
/// active tab's) names the track, else the one with a tab naming it, which gets selected, else
/// the topmost one. Windows on another workspace count (Wixen-Shell cloaks them).
fn app_window(m: &Media, seen: Option<Win>) -> Option<Win> {
    let wins = candidates(m);
    if let Some(w) = titled(&wins, &m.title) {
        return Some(w);
    }
    wins.iter()
        .find(|w| select_tab(**w, &m.title))
        .or_else(|| seen.and_then(|s| wins.iter().find(|w| **w == s)))
        .or(wins.first())
        .copied()
}

/// The windows of the application playing.
fn candidates(m: &Media) -> Vec<Win> {
    if m.app.is_empty() {
        return Vec::new();
    }
    let programs = programs(&m.app, &launcher::app_list());
    crate::sys::win::enum_windows()
        .into_iter()
        .filter(|w| {
            w.is_app_window_once_shown()
                && (programs.iter().any(|p| w.exe_stem().eq_ignore_ascii_case(p))
                    || w.app_id().is_some_and(|id| id.eq_ignore_ascii_case(&m.app)))
        })
        .collect()
}

/// The one of `wins` whose title names track `title`.
fn titled(wins: &[Win], title: &str) -> Option<Win> {
    wins.iter().find(|w| names(&w.title(), title)).copied()
}

/// `text` (a window or tab title: "Song - YouTube") names track `title`.
fn names(text: &str, title: &str) -> bool {
    let title = title.trim();
    !title.is_empty() && text.contains(title)
}

/// Select the tab of window `w` that names track `title` (UI Automation); false without one.
/// Only the browser's own interface is walked: never into a page (a `Document`), at most a few
/// thousand elements, a dozen levels deep.
fn select_tab(w: Win, title: &str) -> bool {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
        IUIAutomationSelectionItemPattern, UIA_DocumentControlTypeId, UIA_InvokePatternId, UIA_SelectionItemPatternId,
        UIA_TabItemControlTypeId,
    };
    // SAFETY: COM calls on this thread's (multithreaded) apartment.
    unsafe {
        let Ok(uia) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) else {
            return false;
        };
        let (Ok(root), Ok(walker)) = (uia.ElementFromHandle(w.hwnd()), uia.ControlViewWalker()) else {
            return false;
        };
        let mut todo: std::collections::VecDeque<(IUIAutomationElement, u8)> = [(root, 0)].into();
        let mut seen = 0;
        while let Some((el, depth)) = todo.pop_front() {
            seen += 1;
            if seen > 3000 {
                break;
            }
            let kind = el.CurrentControlType().unwrap_or_default();
            if kind == UIA_TabItemControlTypeId {
                if el.CurrentName().is_ok_and(|n| names(&n.to_string(), title)) {
                    if let Ok(p) =
                        el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    {
                        let _ = p.Select();
                    } else if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) {
                        let _ = p.Invoke();
                    }
                    return true;
                }
                continue;
            }
            if kind == UIA_DocumentControlTypeId || depth >= 12 {
                continue;
            }
            let mut child = walker.GetFirstChildElement(&el).ok();
            while let Some(c) = child {
                child = walker.GetNextSiblingElement(&c).ok();
                todo.push_back((c, depth + 1));
            }
        }
        false
    }
}

/// Start sampling (once).
pub fn start() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let (tx, rx) = channel();
        if let Ok(mut g) = CMDS.lock() {
            *g = Some(tx);
        }
        let _ = std::thread::Builder::new().name("wixen-media".into()).spawn(move || {
            // SAFETY: COM for this thread, which the WinRT calls below need.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let Some(mgr) = Manager::RequestAsync().and_then(|op| op.join()).ok() else {
                tracing::warn!("media: system media controls unavailable");
                return;
            };
            // Track whose cover is held, and the tries left to get it (browsers send it late).
            let mut art_of = (String::new(), 0u8);
            // The window whose title last named the track playing (a site names it only while
            // it plays: paused, it is found by this), and the tries left for this track.
            let mut seen: Option<Win> = None;
            let mut seen_of = (String::new(), 0u8);
            let mut wait = Duration::from_secs(1);
            loop {
                let prev = state().unwrap_or_default();
                let mut m = sample(&mgr).unwrap_or_else(|| Media {
                    active: false,
                    ..prev.clone()
                });
                if m.active {
                    let key = format!("{}\n{}\n{}", m.app, m.title, m.artist);
                    if art_of.0 != key {
                        art_of = (key, 5);
                        m.art = None;
                    } else {
                        m.art = prev.art.clone();
                        m.art_big = prev.art_big.clone();
                    }
                    if m.art.is_none() && art_of.1 > 0 {
                        art_of.1 -= 1;
                        if let Some((small, big)) = cover(&mgr) {
                            m.art = Some((ART_STAMP.fetch_add(1, Ordering::Relaxed), small));
                            m.art_big = Some(Arc::new(big));
                        }
                    }
                }
                if m.active && m.playing {
                    let key = format!(
                        "{}
{}",
                        m.app, m.title
                    );
                    if seen_of.0 != key {
                        seen_of = (key, 5);
                    }
                    if seen_of.1 > 0 {
                        seen_of.1 -= 1;
                        if let Some(w) = titled(&candidates(&m), &m.title) {
                            seen = Some(w);
                            seen_of.1 = 0;
                        }
                    }
                }
                let changed = !m.same_look(&prev);
                if let Ok(mut g) = STATE.lock() {
                    *g = Some(m);
                }
                if changed {
                    crate::ui::bar::wake();
                }
                match rx.recv_timeout(wait) {
                    Ok(Cmd::Show) => {
                        if let Some(w) = state().and_then(|m| app_window(&m, seen)) {
                            SHOWN.store(w.id(), Ordering::Relaxed);
                            crate::ui::bar::wake();
                        }
                    }
                    Ok(c) => {
                        if let Ok(s) = mgr.GetCurrentSession() {
                            let op = match c {
                                Cmd::Toggle => s.TryTogglePlayPauseAsync(),
                                Cmd::Next => s.TrySkipNextAsync(),
                                _ => s.TrySkipPreviousAsync(),
                            };
                            let _ = op.and_then(|op| op.join());
                        }
                        // The application takes a moment to report its new state.
                        wait = Duration::from_millis(250);
                    }
                    Err(RecvTimeoutError::Timeout) => wait = Duration::from_secs(1),
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
    });
}

/// The current session now (without its cover); None when nothing plays or is paused.
fn sample(mgr: &Manager) -> Option<Media> {
    let s = mgr.GetCurrentSession().ok()?;
    let status = s.GetPlaybackInfo().ok()?.PlaybackStatus().ok()?;
    if status != Status::Playing && status != Status::Paused {
        return None;
    }
    let p: Props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = p.Title().ok()?.to_string();
    if title.trim().is_empty() {
        return None;
    }
    let playing = status == Status::Playing;
    let timeline = s.GetTimelineProperties().ok().and_then(|t| {
        let start = t.StartTime().ok()?.Duration;
        let dur = (t.EndTime().ok()?.Duration - start) as f64 / 1e7;
        let mut pos = (t.Position().ok()?.Duration - start) as f64 / 1e7;
        // The position is that of its last update: add the time since, while playing.
        let updated = t.LastUpdatedTime().ok()?.UniversalTime;
        let since = (now_filetime() - updated) as f64 / 1e7;
        if playing && updated > 0 && (0.0..dur).contains(&since) {
            pos += since;
        }
        (dur > 0.0).then_some((pos, dur))
    });
    Some(Media {
        active: true,
        playing,
        title,
        artist: p.Artist().map(|a| a.to_string()).unwrap_or_default(),
        album: p.AlbumTitle().map(|a| a.to_string()).unwrap_or_default(),
        app: s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default(),
        timeline,
        sampled: Some(Instant::now()),
        art: None,
        art_big: None,
    })
}

/// Now, in 100 ns since 1601 (WinRT's `DateTime`).
fn now_filetime() -> i64 {
    // SAFETY: plain call filling a struct.
    let ft = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

/// The current track's cover, `ART` and `ART_BIG` wide.
fn cover(mgr: &Manager) -> Option<(Vec<u8>, Vec<u8>)> {
    let p = mgr
        .GetCurrentSession()
        .ok()?
        .TryGetMediaPropertiesAsync()
        .ok()?
        .join()
        .ok()?;
    let stream = p.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let dec = BitmapDecoder::CreateAsync(&stream).ok()?.join().ok()?;
    Some((square(&dec, ART, ART_RADIUS)?, square(&dec, ART_BIG, ART_BIG_RADIUS)?))
}

/// The decoded picture cropped to a square in its middle, `size` wide, corners rounded to `radius`.
fn square(dec: &BitmapDecoder, size: u32, radius: f32) -> Option<Vec<u8>> {
    let (w, h) = (dec.PixelWidth().ok()?, dec.PixelHeight().ok()?);
    if w == 0 || h == 0 {
        return None;
    }
    // Shorter side to `size`, then the middle square.
    let (sw, sh) = if w < h {
        (size, (h as u64 * size as u64 / w as u64).max(size as u64) as u32)
    } else {
        ((w as u64 * size as u64 / h as u64).max(size as u64) as u32, size)
    };
    let t = BitmapTransform::new().ok()?;
    t.SetScaledWidth(sw).ok()?;
    t.SetScaledHeight(sh).ok()?;
    t.SetInterpolationMode(BitmapInterpolationMode::Fant).ok()?;
    t.SetBounds(BitmapBounds {
        X: (sw - size) / 2,
        Y: (sh - size) / 2,
        Width: size,
        Height: size,
    })
    .ok()?;
    let mut px = dec
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &t,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .ok()?
        .join()
        .ok()?
        .DetachPixelData()
        .ok()?
        .to_vec();
    if px.len() != (size * size * 4) as usize {
        return None;
    }
    round_corners(&mut px, size, radius);
    Some(px)
}

/// Cut the corners of a premultiplied BGRA `size` × `size` picture to radius `r` (antialiased).
fn round_corners(px: &mut [u8], size: u32, r: f32) {
    let s = size as f32;
    for y in 0..size {
        for x in 0..size {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distance past the corner's circle centre, on each axis (0 outside the corners).
            let dx = (r - cx).max(cx - (s - r)).max(0.0);
            let dy = (r - cy).max(cy - (s - r)).max(0.0);
            if dx == 0.0 || dy == 0.0 {
                continue;
            }
            let cover = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            let i = ((y * size + x) * 4) as usize;
            for c in &mut px[i..i + 4] {
                *c = (*c as f32 * cover).round() as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_corners_clear_the_corner_and_keep_the_middle() {
        let mut px = vec![255u8; 20 * 20 * 4];
        round_corners(&mut px, 20, 4.0);
        let at = |x: u32, y: u32| px[((y * 20 + x) * 4 + 3) as usize];
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(19, 19), 0);
        assert_eq!(at(10, 10), 255);
        assert_eq!(at(10, 0), 255);
        assert_eq!(at(0, 10), 255);
    }

    #[test]
    fn progress_stops_when_paused_and_without_a_timeline() {
        let mut m = Media {
            timeline: Some((30.0, 120.0)),
            ..Default::default()
        };
        assert_eq!(m.progress(), Some(0.25));
        m.timeline = None;
        assert_eq!(m.progress(), None);
    }

    #[test]
    fn a_title_names_the_track_it_contains() {
        assert!(names("(3) Song - YouTube - Google Chrome", "Song"));
        assert!(!names("Inbox - Outlook", "Song"));
        assert!(!names("Anything", "  "));
    }

    #[test]
    fn app_names_are_short() {
        let entry = |name: &str, id: &str, target: Option<&str>| App {
            name: name.into(),
            id: id.into(),
            target: target.map(String::from),
        };
        let apps = [
            entry("Firefox", "308046B0AF4A39CB", Some("C:\\Mozilla Firefox\\firefox.exe")),
            entry("A Store app", "Some.App_1234!App", None),
        ];
        let name = |app: &str| {
            Media {
                app: app.into(),
                ..Default::default()
            }
            .name_in(&apps)
        };
        // An id that says nothing: as the launcher knows it.
        assert_eq!(name("308046b0af4a39cb"), "Firefox");
        assert_eq!(programs("308046B0AF4A39CB", &apps), ["308046B0AF4A39CB", "firefox"]);
        assert_eq!(programs("Spotify.exe", &apps), ["Spotify"]);
        assert_eq!(programs("Some.App_1234!App", &apps), ["Some.App_1234!App"]);
        assert_eq!(name("Spotify.exe"), "Spotify");
        assert_eq!(name("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(name("Chrome"), "Chrome");
        assert_eq!(
            name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
            "ZuneMusic"
        );
    }
}
