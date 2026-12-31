//! Installed applications (the shell's "AppsFolder": Start menu shortcuts and Store apps alike)
//! and icons of shell items, as premultiplied BGRA pixels.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::core::{Interface, GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::{PROPERTYKEY, SIZE};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, FOLDERID_CommonStartup, FOLDERID_Startup, IEnumShellItems, IShellItem,
    IShellItem2, IShellItemImageFactory, SHCreateItemFromParsingName, SHGetKnownFolderItem, KF_FLAG_DEFAULT,
    SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIIGBF_THUMBNAILONLY,
};

/// Shell parsing name of application `id`: an AppsFolder id, or the path of a shortcut outside
/// AppsFolder (Startup folder).
pub fn parsing_name(id: &str) -> String {
    if id.contains(":\\") {
        id.to_string()
    } else {
        format!("shell:AppsFolder\\{id}")
    }
}

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    /// AppsFolder id, or a shortcut's path (see `parsing_name`).
    pub id: String,
    /// Program a desktop shortcut points to (can be started as administrator); None for
    /// Store apps.
    pub target: Option<String>,
}

#[derive(Default)]
struct Index {
    apps: Vec<App>,
    built: Option<Instant>,
    building: bool,
}

fn index() -> &'static Arc<Mutex<Index>> {
    static I: std::sync::OnceLock<Arc<Mutex<Index>>> = std::sync::OnceLock::new();
    I.get_or_init(|| Arc::new(Mutex::new(Index::default())))
}

/// The applications indexed so far (maybe empty right after start).
pub fn apps() -> Vec<App> {
    index().lock().map(|i| i.apps.clone()).unwrap_or_default()
}

/// (Re)build the index in the background when it is missing or older than `max_age`.
pub fn refresh(max_age: Duration) {
    {
        let Ok(mut i) = index().lock() else { return };
        if i.building || i.built.is_some_and(|t| t.elapsed() < max_age) {
            return;
        }
        i.building = true;
    }
    let _ = std::thread::Builder::new().name("wixen-apps".into()).spawn(|| {
        let t = Instant::now();
        let apps = unsafe { enumerate() };
        tracing::debug!(
            "launcher: {} applications indexed in {} ms",
            apps.len(),
            t.elapsed().as_millis()
        );
        if let Ok(mut i) = index().lock() {
            if !apps.is_empty() {
                i.apps = apps;
            }
            i.built = Some(Instant::now());
            i.building = false;
        }
    });
}

unsafe fn take_pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

/// `System.Link.TargetParsingPath`.
const PKEY_LINK_TARGET: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xB9B4B3FC_2B51_4A42_B5D8_324146AFCF25),
    pid: 2,
};

fn is_noise(name: &str, id: &str) -> bool {
    let n = name.to_lowercase();
    let id = id.to_lowercase();
    [
        "uninstall",
        "désinstall",
        "desinstall",
        "read me",
        "readme",
        "lisez-moi",
        "release notes",
    ]
    .iter()
    .any(|w| n.contains(w))
        || [".chm", ".txt", ".pdf", ".rtf", ".html", ".htm", ".url"]
            .iter()
            .any(|e| id.ends_with(e))
}

/// The items of known folder `folder`, as (display name, id given by `id_kind`, .exe target).
unsafe fn walk(
    folder: &GUID,
    id_kind: windows::Win32::UI::Shell::SIGDN,
    out: &mut Vec<App>,
) -> windows::core::Result<()> {
    let folder: IShellItem = SHGetKnownFolderItem(folder, KF_FLAG_DEFAULT, None)?;
    let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
    loop {
        let mut batch: [Option<IShellItem>; 32] = Default::default();
        let mut n = 0u32;
        if items.Next(&mut batch, Some(&mut n)).is_err() || n == 0 {
            break;
        }
        for it in batch.iter().take(n as usize).flatten() {
            let (Ok(name), Ok(id)) = (it.GetDisplayName(SIGDN_NORMALDISPLAY), it.GetDisplayName(id_kind)) else {
                continue;
            };
            let (Some(name), Some(id)) = (take_pwstr(name), take_pwstr(id)) else {
                continue;
            };
            if name.is_empty() || is_noise(&name, &id) {
                continue;
            }
            let target = it
                .cast::<IShellItem2>()
                .ok()
                .and_then(|i2| i2.GetString(&PKEY_LINK_TARGET).ok())
                .and_then(|p| take_pwstr(p))
                .filter(|t| t.to_lowercase().ends_with(".exe"));
            out.push(App { name, id, target });
        }
        if (n as usize) < batch.len() {
            break;
        }
    }
    Ok(())
}

unsafe fn enumerate() -> Vec<App> {
    let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
    let mut out = Vec::new();
    if let Err(e) = walk(&FOLDERID_AppsFolder, SIGDN_PARENTRELATIVEPARSING, &mut out) {
        tracing::warn!("launcher: cannot list the applications: {e}");
    }
    // AppsFolder leaves out the Startup folders: some programs (AnyDesk) have no other shortcut.
    for f in [&FOLDERID_Startup, &FOLDERID_CommonStartup] {
        let mut extra = Vec::new();
        let _ = walk(f, SIGDN_FILESYSPATH, &mut extra);
        extra.retain(|a| a.target.is_some() && !out.iter().any(|o| o.target == a.target));
        out.extend(extra);
    }
    if init {
        CoUninitialize();
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out.dedup_by(|a, b| a.name == b.name && a.id == b.id);
    out
}

/// Square icon pixels: premultiplied BGRA, `size` Ã— `size`.
#[derive(Clone)]
pub struct Icon {
    pub size: u32,
    pub bgra: Vec<u8>,
}

/// An icon (None: it could not be loaded) and when it was asked.
type Loaded = (Option<Icon>, Instant);

fn icons() -> MutexGuard<'static, HashMap<(String, u32), Loaded>> {
    static ICONS: LazyLock<Mutex<HashMap<(String, u32), Loaded>>> = LazyLock::new(Default::default);
    ICONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Icon `key` as loaded before. A failure is tried again after a while (an app still installing,
/// a drive waking up).
fn known(key: &(String, u32)) -> Option<Option<Icon>> {
    let (icon, at) = icons().get(key).cloned()?;
    (icon.is_some() || at.elapsed() < Duration::from_secs(30)).then_some(icon)
}

/// Icon of a shell item given by parsing name (`shell:AppsFolder\...`, a file path...),
/// cached. Must run on a COM-initialised thread (the main one).
pub fn icon(parsing: &str, size: u32) -> Option<Icon> {
    let key = (parsing.to_string(), size);
    if let Some(icon) = known(&key) {
        return icon;
    }
    let got = unsafe { load_icon(parsing, size) };
    let mut c = icons();
    // shortcut: one entry per path ever typed and per size; past 2048 the cache starts over.
    if c.len() > 2048 {
        c.clear();
    }
    c.insert(key, (got.clone(), Instant::now()));
    got
}

/// `icon`, without waiting for it: Windows takes 20 to 60 ms to read a program's the first time,
/// seconds for a large one. None while a thread loads it; `then` is called once it is known.
pub fn icon_soon(parsing: &str, size: u32, then: fn()) -> Option<Option<Icon>> {
    static LOADING: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());
    let loading = || LOADING.lock().unwrap_or_else(|e| e.into_inner());
    let key = (parsing.to_string(), size);
    let icon = known(&key);
    if icon.is_none() && !loading().contains(&key) {
        loading().push(key.clone());
        std::thread::spawn(move || {
            // SAFETY: COM is set up for this thread only, and released before it ends.
            let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            self::icon(&key.0, key.1);
            if init {
                unsafe { CoUninitialize() };
            }
            loading().retain(|k| *k != key);
            then();
        });
    }
    // (One that failed is tried again: still without it meanwhile.)
    icon.or_else(|| Some(icons().get(&(parsing.to_string(), size))?.0.clone()))
}

unsafe fn load_icon(parsing: &str, size: u32) -> Option<Icon> {
    shell_image(parsing, size, size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
}

/// The picture of image file `path` (its thumbnail, not its file type's icon), `size` × `size`,
/// its middle when it is not square; not cached.
pub fn thumbnail(path: &str, size: u32) -> Option<Icon> {
    // Twice as big: a wide picture's short side still covers `size` once cropped.
    unsafe { shell_image(path, size * 2, size, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK) }
}

/// The pixels of a picture (BGRA), its width and height.
pub type Preview = (Vec<u8>, u32, u32);

/// The picture of image file `path`, whole, at most `size` pixels wide and high; not cached. Must run
/// on a COM-initialised thread.
pub fn preview(path: &str, size: u32) -> Option<Preview> {
    // SAFETY: a bitmap of our own, released once read.
    unsafe {
        let hbm = shell_bitmap(path, size, SIIGBF_THUMBNAILONLY)?;
        let read = pixels(hbm);
        let _ = DeleteObject(hbm.into());
        read.map(|(px, w, h)| (px, w as u32, h as u32))
    }
}

/// The shell's image of `parsing`, asked at `ask` pixels, as a `size` square.
unsafe fn shell_image(parsing: &str, ask: u32, size: u32, flags: SIIGBF) -> Option<Icon> {
    let hbm = shell_bitmap(parsing, ask, flags)?;
    let icon = bitmap_pixels(hbm, size);
    let _ = DeleteObject(hbm.into());
    icon
}

unsafe fn shell_bitmap(parsing: &str, ask: u32, flags: SIIGBF) -> Option<HBITMAP> {
    let wide = crate::sys::win32::wide(parsing);
    let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
    /// "Not available yet" (`E_PENDING`, among the links of web pages in the windows crate).
    const PENDING: HRESULT = HRESULT(0x8000_000A_u32 as i32);
    let size_asked = SIZE {
        cx: ask as i32,
        cy: ask as i32,
    };
    let mut image = f.GetImage(size_asked, flags);
    // Asked for while others are, it may not be ready yet: a moment later, it is.
    for _ in 0..20 {
        if !matches!(&image, Err(e) if e.code() == PENDING) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        image = f.GetImage(size_asked, flags);
    }
    image.ok()
}

/// Read a 32-bit HBITMAP as top-down BGRA scaled to `size` × `size` (its middle square when it is
/// not square).
unsafe fn bitmap_pixels(hbm: HBITMAP, size: u32) -> Option<Icon> {
    let (px, w, h) = pixels(hbm)?;
    let (px, side) = middle_square(&px, w, h);
    Some(Icon {
        size,
        bgra: downscale(&px, side, side, size as usize),
    })
}

/// The pixels of a 32-bit HBITMAP, top-down premultiplied BGRA, its width and height.
unsafe fn pixels(hbm: HBITMAP) -> Option<(Vec<u8>, usize, usize)> {
    let mut bm = BITMAP::default();
    if GetObjectW(
        hbm.into(),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut _ as *mut _),
    ) == 0
    {
        return None;
    }
    let (w, h) = (bm.bmWidth.max(1) as usize, bm.bmHeight.unsigned_abs().max(1) as usize);
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut px = vec![0u8; w * h * 4];
    let dc = GetDC(None);
    let lines = GetDIBits(
        dc,
        hbm,
        0,
        h as u32,
        Some(px.as_mut_ptr() as *mut _),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    ReleaseDC(None, dc);
    if lines == 0 {
        return None;
    }
    // Icons without an alpha channel: opaque.
    if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
    }
    // The shell hands out straight (non-premultiplied) alpha; Direct2D wants premultiplied.
    // A colour above its alpha can only be straight: premultiply then.
    if px
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3])
    {
        for p in px.as_chunks_mut::<4>().0 {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    Some((px, w, h))
}

/// The middle square of a `w` × `h` BGRA picture, and its side.
fn middle_square(px: &[u8], w: usize, h: usize) -> (std::borrow::Cow<'_, [u8]>, usize) {
    if w == h {
        return (px.into(), w);
    }
    let side = w.min(h);
    let (x0, y0) = ((w - side) / 2, (h - side) / 2);
    let rows = (y0..y0 + side).flat_map(|y| &px[(y * w + x0) * 4..(y * w + x0 + side) * 4]);
    (rows.copied().collect::<Vec<u8>>().into(), side)
}

/// Area-average resample of premultiplied BGRA to `s` × `s` (smooth edges when shrinking).
pub(crate) fn downscale(px: &[u8], w: usize, h: usize, s: usize) -> Vec<u8> {
    let mut out = vec![0u8; s * s * 4];
    for y in 0..s {
        // Source rows / columns covered by this destination pixel (at least one).
        let (y0, y1) = (y * h / s, ((y + 1) * h / s).max(y * h / s + 1).min(h));
        for x in 0..s {
            let (x0, x1) = (x * w / s, ((x + 1) * w / s).max(x * w / s + 1).min(w));
            let mut acc = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w + sx) * 4;
                    for c in 0..4 {
                        acc[c] += px[i + c] as u32;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            let o = (y * s + x) * 4;
            for c in 0..4 {
                out[o + c] = ((acc[c] + n / 2) / n) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::downscale;

    #[test]
    fn an_icon_comes_without_waiting_for_it() {
        let (tx, rx) = std::sync::mpsc::channel();
        static THERE: super::Mutex<Option<std::sync::mpsc::Sender<()>>> = super::Mutex::new(None);
        *THERE.lock().unwrap() = Some(tx);
        let program = std::env::current_exe().unwrap();
        let ask = || {
            super::icon_soon(program.to_str().unwrap(), 16, || {
                let _ = THERE.lock().unwrap().as_ref().unwrap().send(());
            })
        };
        assert!(ask().is_none());
        rx.recv_timeout(super::Duration::from_secs(30)).unwrap();
        assert_eq!(ask().unwrap().unwrap().bgra.len(), 16 * 16 * 4);
        // One that failed long ago: tried again, without going back to "not known yet".
        let key = ("no such program".to_string(), 16);
        let long_ago = super::Instant::now() - super::Duration::from_secs(60);
        super::icons().insert(key.clone(), (None, long_ago));
        assert!(super::icon_soon(&key.0, 16, || ()).unwrap().is_none());
    }

    #[test]
    fn downscale_averages() {
        // 2×2 → 1×1: the mean of the four pixels.
        let px = [0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0];
        assert_eq!(downscale(&px, 2, 2, 1), vec![128, 128, 128, 128]);
        // Same size: unchanged.
        assert_eq!(downscale(&px, 2, 2, 2), px.to_vec());
    }

    #[test]
    fn middle_square_of_a_wide_picture() {
        // 3 × 1 pixels, B = 0, 1, 2: the middle one.
        let px: Vec<u8> = (0..3u8).flat_map(|i| [i, 0, 0, 255]).collect();
        let (sq, side) = super::middle_square(&px, 3, 1);
        assert_eq!((side, &sq[..]), (1, &[1u8, 0, 0, 255][..]));
    }
}
