//! Screen sharing with another Wixen-Shell on the local network.
//!
//! Every Wixen-Shell announces its user (display name and computer) by UDP broadcast every few
//! seconds, only on the adapters whose network Windows counts as private or domain, and listens
//! there for share requests on TCP ([`PORT`] both). Sharing connects to the chosen peer only: a
//! hello says who shares, the peer's user accepts or refuses, then the monitor's changed strips
//! go as JPEG (WIC) a few times a second, the mouse pointer drawn in. Nothing is encrypted.
//!
//! Stream, after the hello (`WXS1`, then the name and the computer, each a u16 length and UTF-8)
//! and the answer (one byte, 1: accepted): `S` w h (u32 each) once, then per frame `T` x y len
//! (u32 each) and len bytes of JPEG for each changed strip, and `F`.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use tracing::{info, warn};
use windows::core::{w, PWSTR};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::PROPBAG2;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, STREAM_SEEK_CUR,
};
use windows::Win32::System::Variant::VARIANT;

use crate::i18n::tr;
use crate::sys::monitor::{self, Monitor};

pub const PORT: u16 = 52770;
const HELLO: &[u8; 4] = b"WXS1";
const ANNOUNCE: &str = "WXP1";
const ANNOUNCE_EVERY: Duration = Duration::from_secs(5);
/// A peer not heard of for this long is gone.
const PEER_TTL: Duration = Duration::from_secs(16);
/// How long a request waits for its answer.
const ANSWER_WAIT: Duration = Duration::from_secs(60);
/// Square compared between frames, a multiple of the JPEG blocks.
const TILE: usize = 64;
const MAX_NAME: usize = 256;
/// Largest screen and JPEG strip taken from the network.
pub const MAX_SIDE: u32 = 16384;
pub const MAX_JPEG: u32 = 64 << 20;
const QUALITY: f32 = 0.7;

/// Another Wixen-Shell on the network.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub ip: Ipv4Addr,
    pub name: String,
    pub pc: String,
}

/// For the main loop.
pub enum Event {
    /// Someone asks to share their screen here: answer with [`answer`].
    Request(Peer),
    /// The request got no answer in time: it is declined.
    Expired,
    /// The sharing state changed (for the bar), with this to tell the user.
    Notice(String),
}

/// This screen shared with `name`, `live` once accepted.
struct Outgoing {
    id: u64,
    name: String,
    live: bool,
    /// Shut down to stop.
    stream: Option<TcpStream>,
}

static PEERS: Mutex<Vec<(Peer, Instant)>> = Mutex::new(Vec::new());
static NETS: Mutex<Vec<(Ipv4Addr, u8)>> = Mutex::new(Vec::new());
static OUT: Mutex<Option<Outgoing>> = Mutex::new(None);
static ANSWER: Mutex<Option<mpsc::Sender<bool>>> = Mutex::new(None);
static NOTIFY: OnceLock<Box<dyn Fn(Event) + Send + Sync>> = OnceLock::new();

fn notify(e: Event) {
    if let Some(f) = NOTIFY.get() {
        f(e);
    }
}

/// `wixen:share`: announced and listening only while it is on.
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_enabled(on: bool) {
    if ENABLED.swap(on, Ordering::SeqCst) && !on {
        stop();
        // Wakes `listen` up, for it to close the port.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, PORT).into(), Duration::from_millis(200));
    }
}

/// Run `f` whenever sharing is on (it returns once it is off). When it fails (port taken by another
/// program), it is tried again a moment later, and told once.
fn while_enabled(f: impl Fn() -> std::io::Result<()>) {
    let mut failing = false;
    loop {
        while !ENABLED.load(Ordering::SeqCst) {
            std::thread::sleep(ANNOUNCE_EVERY);
        }
        let r = f();
        if let Err(e) = &r {
            if !failing {
                warn!("screen sharing: port {PORT} not available ({e}), trying again every few seconds");
            }
            std::thread::sleep(ANNOUNCE_EVERY);
        }
        failing = r.is_err();
    }
}

/// Announce this Wixen-Shell and listen for requests (once), events going to `f`.
pub fn start(f: impl Fn(Event) + Send + Sync + 'static) {
    if NOTIFY.set(Box::new(f)).is_err() {
        return;
    }
    let id = RandomState::new().build_hasher().finish();
    let _ = std::thread::Builder::new()
        .name("wixen-share-find".into())
        .spawn(move || {
            // SAFETY: COM for the network list (`private_nets`), this thread's whole life.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            while_enabled(|| discover(id));
        });
    let _ = std::thread::Builder::new()
        .name("wixen-share-listen".into())
        .spawn(|| while_enabled(listen));
}

/// The Wixen-Shells heard of lately, by name.
pub fn peers() -> Vec<Peer> {
    let mut v: Vec<Peer> = PEERS
        .lock()
        .map(|p| {
            p.iter()
                .filter(|(_, t)| t.elapsed() < PEER_TTL)
                .map(|(p, _)| p.clone())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|p| p.name.to_lowercase());
    v
}

/// Who this screen is shared with, and whether they accepted.
pub fn status() -> Option<(String, bool)> {
    OUT.lock().ok()?.as_ref().map(|o| (o.name.clone(), o.live))
}

/// Answer the request waiting (shown by [`Event::Request`]).
pub fn answer(accept: bool) {
    if let Some(tx) = ANSWER.lock().ok().and_then(|mut a| a.take()) {
        let _ = tx.send(accept);
    }
}

/// Stop sharing this screen.
pub fn stop() {
    let Some(o) = OUT.lock().ok().and_then(|mut o| o.take()) else {
        return;
    };
    if let Some(s) = &o.stream {
        let _ = s.shutdown(Shutdown::Both);
    }
    notify(Event::Notice((tr().share_ended)(&o.name)));
}

/// Share `mon` with the Wixen-Shell at `ip` (in place of any share), at most `fps` pictures a
/// second.
pub fn share(ip: Ipv4Addr, mon: Monitor, fps: u32) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    stop();
    let name = peers()
        .into_iter()
        .find(|p| p.ip == ip)
        .map_or(ip.to_string(), |p| p.name);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut o) = OUT.lock() {
        *o = Some(Outgoing {
            id,
            name: name.clone(),
            live: false,
            stream: None,
        });
    }
    notify(Event::Notice((tr().share_asking)(&name)));
    let _ = std::thread::Builder::new()
        .name("wixen-share-send".into())
        .spawn(move || {
            let end = send(ip, &mon, id, fps);
            // Not ours any more: stopped by the user, who was told.
            let mine = OUT.lock().ok().and_then(|mut o| o.take_if(|o| o.id == id)).is_some();
            if !mine {
                return;
            }
            let t = tr();
            let msg = match end {
                End::Refused => (t.share_refused)(&name),
                End::Closed => (t.share_ended)(&name),
                End::Failed(e) => {
                    warn!("screen sharing with {ip}: {e:#}");
                    (t.share_failed)(&name, &e.to_string())
                }
            };
            notify(Event::Notice(msg));
        });
}

enum End {
    Refused,
    Closed,
    Failed(anyhow::Error),
}

fn send(ip: Ipv4Addr, mon: &Monitor, id: u64, fps: u32) -> End {
    let mut s = match TcpStream::connect_timeout(&SocketAddr::from((ip, PORT)), Duration::from_secs(3)) {
        Ok(s) => s,
        Err(e) => return End::Failed(e.into()),
    };
    let stored = OUT.lock().ok().and_then(|mut o| {
        let o = o.as_mut().filter(|o| o.id == id)?;
        o.stream = s.try_clone().ok();
        Some(())
    });
    if stored.is_none() {
        return End::Closed;
    }
    let answer = (|| -> Result<bool> {
        let me = crate::sys::user::info().map_or(String::new(), |i| i.name.clone());
        let mut hello = HELLO.to_vec();
        put_text(&mut hello, &me);
        put_text(&mut hello, &std::env::var("COMPUTERNAME").unwrap_or_default());
        s.write_all(&hello)?;
        s.set_read_timeout(Some(ANSWER_WAIT + Duration::from_secs(5)))?;
        let mut b = [0u8];
        s.read_exact(&mut b)?;
        Ok(b[0] == 1)
    })();
    match answer {
        Ok(true) => {}
        Ok(false) => return End::Refused,
        Err(e) => return End::Failed(e),
    }
    let name = match OUT.lock().ok().and_then(|mut o| {
        let o = o.as_mut().filter(|o| o.id == id)?;
        o.live = true;
        Some(o.name.clone())
    }) {
        Some(n) => n,
        None => return End::Closed,
    };
    notify(Event::Notice((tr().share_started)(&name)));
    if let Err(e) = stream(&mut s, mon, Duration::from_secs(1) / fps.max(1)) {
        info!("screen sharing with {ip} ended: {e:#}");
    }
    End::Closed
}

/// Is `mon` among the monitors `now`, where it was? Else another one may be at its place.
fn in_place(mon: &Monitor, now: &[Monitor]) -> bool {
    now.iter().any(|m| m.key == mon.key && m.rect == mon.rect)
}

/// Send `mon`, a picture each `frame` at most, until the connection breaks or `mon` is unplugged,
/// moved or resized.
fn stream(s: &mut TcpStream, mon: &Monitor, frame: Duration) -> Result<()> {
    let area = mon.rect;
    let (w, h) = (area.w as usize, area.h as usize);
    let wic = Wic::new()?;
    let mut msg = vec![b'S'];
    msg.extend((area.w as u32).to_le_bytes());
    msg.extend((area.h as u32).to_le_bytes());
    s.write_all(&msg)?;
    let mut prev = Vec::new();
    let mut strip = Vec::new();
    loop {
        let t = Instant::now();
        let px = crate::sys::capture::capture_with_cursor(area)?;
        // After the capture: a change during it is seen before anything is sent.
        ensure!(
            in_place(mon, &monitor::enumerate()),
            "the monitor shared is gone or has changed"
        );
        let mut out = Vec::new();
        for (x, y, sw, sh) in changed(&prev, &px, w, h) {
            strip.clear();
            for row in y..y + sh {
                strip.extend_from_slice(&px[(row * w + x) * 4..(row * w + x + sw) * 4]);
            }
            let jpg = wic.encode(&strip, sw as u32, sh as u32)?;
            out.push(b'T');
            for v in [x as u32, y as u32, jpg.len() as u32] {
                out.extend(v.to_le_bytes());
            }
            out.extend(jpg);
        }
        out.push(b'F');
        s.write_all(&out)?;
        prev = px;
        std::thread::sleep(frame.saturating_sub(t.elapsed()));
    }
}

/// The strips (x, y, w, h) of `cur` that differ from `prev` (`w` × `h` BGRA): per row of
/// tiles, each run of changed tiles. All of it when `prev` is not a frame of that size.
fn changed(prev: &[u8], cur: &[u8], w: usize, h: usize) -> Vec<(usize, usize, usize, usize)> {
    if prev.len() != cur.len() {
        return vec![(0, 0, w, h)];
    }
    let mut out = Vec::new();
    for ty in (0..h).step_by(TILE) {
        let th = TILE.min(h - ty);
        let mut run: Option<usize> = None;
        for tx in (0..w).step_by(TILE).chain([w]) {
            let differs = tx < w && {
                let tw = TILE.min(w - tx);
                (ty..ty + th).any(|y| {
                    let r = (y * w + tx) * 4..(y * w + tx + tw) * 4;
                    prev[r.clone()] != cur[r]
                })
            };
            match (differs, run) {
                (true, None) => run = Some(tx),
                (false, Some(x)) => {
                    out.push((x, ty, tx - x, th));
                    run = None;
                }
                _ => {}
            }
        }
    }
    out
}

fn put_text(out: &mut Vec<u8>, s: &str) {
    let mut n = s.len().min(MAX_NAME);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    let b = &s.as_bytes()[..n];
    out.extend((b.len() as u16).to_le_bytes());
    out.extend(b);
}

fn read_text(r: &mut impl Read) -> Result<String> {
    let mut n = [0u8; 2];
    r.read_exact(&mut n)?;
    let n = u16::from_le_bytes(n) as usize;
    ensure!(n <= MAX_NAME, "name too long");
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    Ok(clean(&String::from_utf8_lossy(&b)))
}

/// Without control characters (a name from the network goes on screen).
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn read_u32(r: &mut impl Read) -> Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

// ── Discovery ────────────────────────────────────────────────────────────────────────────────

fn in_nets(nets: &[(Ipv4Addr, u8)], ip: Ipv4Addr) -> bool {
    nets.iter().any(|(a, p)| {
        let mask = u32::MAX.checked_shl(32 - *p as u32).unwrap_or(0);
        u32::from(*a) & mask == u32::from(ip) & mask
    })
}

fn broadcast(a: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(a) | u32::MAX.checked_shr(prefix as u32).unwrap_or(0))
}

/// A peer's announce (`WXP1`, its id, name and computer, a line each), not our own (`id`).
fn parse_announce(b: &[u8], id: u64, ip: Ipv4Addr) -> Option<Peer> {
    let s = std::str::from_utf8(b).ok()?;
    let mut l = s.split('\n');
    if l.next()? != ANNOUNCE || u64::from_str_radix(l.next()?, 16).ok()? == id {
        return None;
    }
    let (name, pc) = (clean(l.next()?), clean(l.next()?));
    (!name.is_empty() && name.len() <= MAX_NAME && pc.len() <= MAX_NAME).then_some(Peer { ip, name, pc })
}

fn discover(id: u64) -> std::io::Result<()> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_secs(1)));
    let pc = std::env::var("COMPUTERNAME").unwrap_or_default();
    let mut nets = Vec::new();
    let mut next = Instant::now();
    let mut buf = [0u8; 1024];
    while ENABLED.load(Ordering::SeqCst) {
        let me = crate::sys::user::info().map(|i| format!("{ANNOUNCE}\n{id:x}\n{}\n{pc}", i.name));
        if Instant::now() >= next {
            next = Instant::now() + ANNOUNCE_EVERY;
            nets = crate::sys::net::private_nets();
            for (a, p) in nets.iter().filter(|_| me.is_some()) {
                let _ = sock.send_to(me.as_deref().unwrap_or("").as_bytes(), (broadcast(*a, *p), PORT));
            }
            if let Ok(mut n) = NETS.lock() {
                n.clone_from(&nets);
            }
        }
        // (Errors too: a reply that bounced makes the next receive fail on Windows.)
        let Ok((n, SocketAddr::V4(from))) = sock.recv_from(&mut buf) else {
            continue;
        };
        if !in_nets(&nets, *from.ip()) {
            continue;
        }
        let Some(peer) = parse_announce(&buf[..n], id, *from.ip()) else {
            continue;
        };
        let new = PEERS.lock().is_ok_and(|mut peers| {
            let new = !peers.iter().any(|(p, t)| p.ip == peer.ip && t.elapsed() < PEER_TTL);
            peers.retain(|(p, t)| p.ip != peer.ip && t.elapsed() < PEER_TTL);
            peers.push((peer, Instant::now()));
            new
        });
        // A newcomer learns of us at once.
        if let (true, Some(me)) = (new, &me) {
            let _ = sock.send_to(me.as_bytes(), from);
        }
    }
    Ok(())
}

// ── Receiving ────────────────────────────────────────────────────────────────────────────────

fn listen() -> std::io::Result<()> {
    let l = TcpListener::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    for s in l.incoming().flatten() {
        if !ENABLED.load(Ordering::SeqCst) {
            break;
        }
        let (Ok(SocketAddr::V4(local)), Ok(SocketAddr::V4(from))) = (s.local_addr(), s.peer_addr()) else {
            continue;
        };
        // Only through an adapter on a private network (dropped: the connection closes).
        if !NETS.lock().is_ok_and(|n| n.iter().any(|(a, _)| a == local.ip())) {
            info!(
                "screen sharing: request from {} refused (not a private network)",
                from.ip()
            );
            continue;
        }
        let ip = *from.ip();
        let _ = std::thread::Builder::new()
            .name("wixen-share-view".into())
            .spawn(move || {
                if let Err(e) = incoming(s, ip) {
                    info!("screen sharing from {ip}: {e:#}");
                }
            });
    }
    Ok(())
}

fn incoming(mut s: TcpStream, ip: Ipv4Addr) -> Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut magic = [0u8; 4];
    s.read_exact(&mut magic)?;
    ensure!(&magic == HELLO, "not a share request");
    let name = read_text(&mut s)?;
    let pc = read_text(&mut s)?;
    let name = if name.is_empty() { ip.to_string() } else { name };
    let (tx, rx) = mpsc::channel();
    {
        let mut a = ANSWER.lock().map_err(|_| anyhow::anyhow!("poisoned"))?;
        if a.is_some() {
            s.write_all(&[0])?;
            bail!("another request is waiting");
        }
        *a = Some(tx);
    }
    notify(Event::Request(Peer {
        ip,
        name: name.clone(),
        pc,
    }));
    let ok = rx.recv_timeout(ANSWER_WAIT).unwrap_or_else(|_| {
        // (Before another request can come: `ANSWER` is still taken.)
        notify(Event::Expired);
        false
    });
    if let Ok(mut a) = ANSWER.lock() {
        a.take();
    }
    s.write_all(&[ok as u8])?;
    if !ok {
        return Ok(());
    }
    info!("screen sharing: viewing {name} ({ip})");
    if crate::ui::viewer::run(s, &name)? {
        notify(Event::Notice((tr().share_view_ended)(&name)));
    }
    Ok(())
}

// ── JPEG ─────────────────────────────────────────────────────────────────────────────────────

/// WIC, for the JPEG strips (COM initialised on the calling thread).
pub struct Wic(IWICImagingFactory);

impl Wic {
    pub fn new() -> Result<Self> {
        // SAFETY: COM for this thread, then a plain object creation.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            Ok(Wic(CoCreateInstance(
                &CLSID_WICImagingFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )?))
        }
    }

    /// `px` (`w` × `h` BGRA, alpha ignored) as a JPEG.
    fn encode(&self, px: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
        // SAFETY: COM calls on objects we hold; `px` and `out` outlive them.
        unsafe {
            let bmp = self
                .0
                .CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGR, w * 4, px)?;
            let mut out = vec![0u8; px.len() + 4096];
            let stream = self.0.CreateStream()?;
            // (Through `as_mut_ptr`: the encoder writes there.)
            stream.InitializeFromMemory(std::slice::from_raw_parts(out.as_mut_ptr(), out.len()))?;
            let enc = self.0.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
            enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut bag) = (None, None);
            enc.CreateNewFrame(&mut frame, &mut bag)?;
            let frame = frame.context("no JPEG frame")?;
            if let Some(bag) = &bag {
                let opt = PROPBAG2 {
                    pstrName: PWSTR(w!("ImageQuality").as_ptr() as *mut _),
                    ..Default::default()
                };
                bag.Write(1, &opt, &VARIANT::from(QUALITY))?;
            }
            frame.Initialize(bag.as_ref())?;
            frame.SetSize(w, h)?;
            let mut fmt = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut fmt)?;
            frame.WriteSource(&bmp, std::ptr::null())?;
            frame.Commit()?;
            enc.Commit()?;
            let mut len = 0u64;
            stream.Seek(0, STREAM_SEEK_CUR, Some(&mut len))?;
            out.truncate(len as usize);
            Ok(out)
        }
    }

    /// A JPEG as (w, h, BGRA).
    pub fn decode(&self, jpg: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
        // SAFETY: COM calls on objects we hold; `jpg` outlives them.
        unsafe {
            let stream = self.0.CreateStream()?;
            stream.InitializeFromMemory(jpg)?;
            let dec = self
                .0
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
            let conv = self.0.CreateFormatConverter()?;
            conv.Initialize(
                &dec.GetFrame(0)?,
                &GUID_WICPixelFormat32bppBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let (mut w, mut h) = (0, 0);
            conv.GetSize(&mut w, &mut h)?;
            ensure!(w <= MAX_SIDE && h <= MAX_SIDE, "strip too large");
            let mut px = vec![0u8; (w * h * 4) as usize];
            conv.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
            Ok((w, h, px))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wixen_core::geom::Rect;

    #[test]
    fn changed_strips() {
        let (w, h) = (200, 70);
        let a = vec![0u8; w * h * 4];
        assert_eq!(changed(&[], &a, w, h), vec![(0, 0, w, h)]);
        assert!(changed(&a, &a, w, h).is_empty());
        let mut b = a.clone();
        // Tiles 0 and 1 of the first row (one run), tile 3 (the narrow last one) of the second.
        b[(10 * w + 5) * 4] = 1;
        b[(3 * w + 100) * 4] = 1;
        b[(69 * w + 199) * 4] = 1;
        assert_eq!(changed(&a, &b, w, h), vec![(0, 0, 128, 64), (192, 64, 8, 6)]);
    }

    #[test]
    fn only_the_monitor_chosen_is_shared() {
        let mon = |key: &str, x| Monitor {
            device: "D".into(),
            key: key.into(),
            rect: Rect::new(x, 0, 1920, 1080),
            work: Rect::new(x, 0, 1920, 1040),
            dpi: 96,
            primary: x == 0,
            refresh_hz: 60,
        };
        let chosen = mon("b", 1920);
        assert!(in_place(&chosen, &[mon("a", 0), mon("b", 1920)]));
        // Unplugged, another one at its place, or moved.
        assert!(!in_place(&chosen, &[mon("a", 0)]));
        assert!(!in_place(&chosen, &[mon("a", 0), mon("c", 1920)]));
        assert!(!in_place(&chosen, &[mon("b", 0), mon("a", 1920)]));
        // Then no picture is sent, only the header.
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut s = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        s.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
        let (mut got, mut sent) = (l.accept().unwrap().0, Vec::new());
        assert!(stream(&mut s, &chosen, Duration::ZERO).is_err());
        drop(s);
        got.read_to_end(&mut sent).unwrap();
        assert_eq!(sent.len(), 9);
    }

    #[test]
    fn announces_and_nets() {
        let ip = Ipv4Addr::new(192, 168, 1, 20);
        let p = parse_announce(b"WXP1\nff\nNoha PONCELET\nPC-1", 1, ip).unwrap();
        assert_eq!((p.name.as_str(), p.pc.as_str()), ("Noha PONCELET", "PC-1"));
        // Our own, another protocol, no name, control characters.
        assert!(parse_announce(b"WXP1\nff\nme\npc", 0xff, ip).is_none());
        assert!(parse_announce(b"XXXX\nff\nme\npc", 1, ip).is_none());
        assert!(parse_announce(b"WXP1\nff\n\npc", 1, ip).is_none());
        assert_eq!(parse_announce(b"WXP1\nff\na\x07b\npc", 1, ip).unwrap().name, "ab");
        let nets = [(Ipv4Addr::new(192, 168, 1, 5), 24)];
        assert!(in_nets(&nets, ip));
        assert!(!in_nets(&nets, Ipv4Addr::new(192, 168, 2, 5)));
        assert!(in_nets(&[(Ipv4Addr::new(10, 0, 0, 1), 0)], ip));
        assert_eq!(
            broadcast(Ipv4Addr::new(192, 168, 1, 5), 24),
            Ipv4Addr::new(192, 168, 1, 255)
        );
        assert_eq!(broadcast(Ipv4Addr::new(10, 1, 2, 3), 32), Ipv4Addr::new(10, 1, 2, 3));
    }

    #[test]
    fn texts_round_trip() {
        let mut b = Vec::new();
        put_text(&mut b, "Élodie");
        assert_eq!(read_text(&mut b.as_slice()).unwrap(), "Élodie");
        let mut long = Vec::new();
        put_text(&mut long, &"é".repeat(300));
        assert_eq!(read_text(&mut long.as_slice()).unwrap().len(), MAX_NAME);
    }

    #[test]
    fn jpeg_round_trip() {
        let wic = Wic::new().unwrap();
        let px = vec![0x80u8; 64 * 32 * 4];
        let jpg = wic.encode(&px, 64, 32).unwrap();
        assert!(jpg.starts_with(&[0xFF, 0xD8]));
        let (w, h, back) = wic.decode(&jpg).unwrap();
        assert_eq!((w, h, back.len()), (64, 32, px.len()));
        assert!(back.chunks(4).all(|p| p[0].abs_diff(0x80) < 8));
    }
}
