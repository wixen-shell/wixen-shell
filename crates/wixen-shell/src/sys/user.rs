//! The signed-in user, for the bar's `user` module and its panel: the account picture (as a disc),
//! the display name, the account (`DOMAIN\name`), whether it is an administrator, and since when.

use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::Authentication::Identity::{
    GetUserNameExW, LsaFreeReturnBuffer, LsaGetLogonSessionData, NameDisplay, NameSamCompatible, EXTENDED_NAME_FORMAT,
    SECURITY_LOGON_SESSION_DATA,
};
use windows::Win32::Security::{
    CreateWellKnownSid, EqualSid, GetTokenInformation, TokenGroups, TokenStatistics, WinBuiltinAdministratorsSid, PSID,
    TOKEN_GROUPS, TOKEN_QUERY, TOKEN_STATISTICS,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::sys::win32::wide;

pub struct Info {
    /// "NOHA PONCELET"; the user name for an account without a display name.
    pub name: String,
    /// "EDICADCOM\npon".
    pub account: String,
    pub admin: bool,
}

static INFO: OnceLock<Info> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);

/// Names and role, read once on a thread of their own (the display name of a domain account
/// asks the domain controller); None until they are known.
pub fn info() -> Option<&'static Info> {
    if INFO.get().is_none() && !STARTED.swap(true, Ordering::Relaxed) {
        std::thread::spawn(|| {
            let _ = INFO.set(read_info());
        });
    }
    INFO.get()
}

fn read_info() -> Info {
    let account = user_name(NameSamCompatible).unwrap_or_else(|| std::env::var("USERNAME").unwrap_or_default());
    let short = account.rsplit('\\').next().unwrap_or(&account).to_string();
    Info {
        name: user_name(NameDisplay).unwrap_or(short),
        account,
        admin: is_admin(),
    }
}

fn user_name(format: EXTENDED_NAME_FORMAT) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut n = buf.len() as u32;
    // SAFETY: `n` is the length of `buf` in characters; on success it holds the name's length.
    let ok = unsafe { GetUserNameExW(format, Some(PWSTR(buf.as_mut_ptr())), &mut n) };
    (ok && (n as usize) < buf.len())
        .then(|| String::from_utf16_lossy(&buf[..n as usize]))
        .filter(|s| !s.trim().is_empty())
}

/// Member of the Administrators group, also when the token holds it for deny only (UAC, not
/// elevated): what Windows' account settings call an administrator.
pub fn is_admin() -> bool {
    // SAFETY: the SID and token buffers outlive their use; the token handle is closed.
    unsafe {
        // SECURITY_MAX_SID_SIZE, in u64 for alignment.
        let mut admins = [0u64; 9];
        let mut size = std::mem::size_of_val(&admins) as u32;
        let sid = PSID(admins.as_mut_ptr() as *mut c_void);
        if CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(sid), &mut size).is_err() {
            return false;
        }
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut n = 0u32;
        let _ = GetTokenInformation(tok, TokenGroups, None, 0, &mut n);
        let mut buf = vec![0u64; (n as usize).div_ceil(8)];
        let ok = GetTokenInformation(tok, TokenGroups, Some(buf.as_mut_ptr() as *mut c_void), n, &mut n).is_ok();
        let _ = CloseHandle(tok);
        if !ok {
            return false;
        }
        let groups = &*(buf.as_ptr() as *const TOKEN_GROUPS);
        std::slice::from_raw_parts(groups.Groups.as_ptr(), groups.GroupCount as usize)
            .iter()
            .any(|g| EqualSid(g.Sid, sid).is_ok())
    }
}

/// How long ago the user signed in. (Not since Windows started: with its fast startup, a computer
/// shut down in the evening only hibernates, and goes on counting the next day.)
pub fn signed_in_for() -> Option<Duration> {
    static AT: OnceLock<Option<SystemTime>> = OnceLock::new();
    // SAFETY: the token handle is closed; what LSA returns is read, then given back to it.
    let read = || unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).ok()?;
        let mut stats = TOKEN_STATISTICS::default();
        let mut n = std::mem::size_of_val(&stats) as u32;
        let to = Some(&mut stats as *mut _ as *mut c_void);
        let ok = GetTokenInformation(tok, TokenStatistics, to, n, &mut n).is_ok();
        let _ = CloseHandle(tok);
        let mut data: *mut SECURITY_LOGON_SESSION_DATA = std::ptr::null_mut();
        if !ok || LsaGetLogonSessionData(&stats.AuthenticationId, &mut data).is_err() || data.is_null() {
            return None;
        }
        let at = (*data).LogonTime;
        let _ = LsaFreeReturnBuffer(data as *const c_void);
        // Tenths of a microsecond since 1601, 11 644 473 600 s before 1970.
        let since_1970 = u64::try_from(at).ok()?.checked_sub(116_444_736_000_000_000)?;
        Some(SystemTime::UNIX_EPOCH + Duration::from_micros(since_1970 / 10))
    };
    AT.get_or_init(read).and_then(|at| at.elapsed().ok())
}

/// Sizes Windows saves the account picture at (`ImageN` values).
const SIZES: [u32; 11] = [32, 40, 48, 64, 96, 192, 208, 240, 424, 448, 1080];

/// Path of the account picture at the smallest saved size of at least `px` (else the largest).
fn picture_path(px: u32) -> Option<String> {
    let sid = crate::sys::autostart::user_sid().ok()?;
    let key = wide(&format!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\AccountPicture\\Users\\{sid}"
    ));
    SIZES
        .iter()
        .filter(|s| **s >= px)
        .chain(SIZES.iter().rev())
        .find_map(|s| reg_string(&key, &format!("Image{s}")))
}

fn reg_string(key: &[u16], value: &str) -> Option<String> {
    let value = wide(value);
    let mut buf = [0u16; 520];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the pointer and size describe `buf`, which outlives the call.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok()
    .then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
    .filter(|s| !s.is_empty())
}

/// The account picture at one size.
#[derive(Default)]
struct Picture {
    /// When its path was last read.
    checked: Option<Instant>,
    path: Option<String>,
    disc: Option<(u64, Vec<u8>)>,
    loading: bool,
}

static PICTURES: LazyLock<Mutex<HashMap<u32, Picture>>> = LazyLock::new(Default::default);

fn pictures() -> std::sync::MutexGuard<'static, HashMap<u32, Picture>> {
    PICTURES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The account picture as a disc, premultiplied BGRA `px` × `px` (transparent around it), with a
/// stamp that changes with the picture; None without one, or until it is loaded.
///
/// Loaded on a thread: the shell decoding it on the main thread lets window messages through
/// (COM), which would paint the bar again in the middle of its paint.
pub fn picture(px: u32) -> Option<(u64, Vec<u8>)> {
    let mut all = pictures();
    let p = all.entry(px).or_default();
    // A new picture gets a new file name: the path is read again now and then.
    if !p.loading && p.checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(30)) {
        p.loading = true;
        std::thread::spawn(move || load(px));
    }
    p.disc.clone()
}

fn load(px: u32) {
    let path = picture_path(px);
    let same = pictures()
        .get(&px)
        .is_some_and(|p| p.checked.is_some() && p.path == path && p.disc.is_some());
    let disc = if same {
        None
    } else {
        path.as_deref().and_then(|file| {
            // SAFETY: COM is set up for this thread only, and released before it ends.
            let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            let icon = crate::ui::launcher::thumbnail(file, px);
            if init {
                unsafe { CoUninitialize() };
            }
            let mut bgra = icon?.bgra;
            disc(&mut bgra, px);
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            (file, px).hash(&mut hs);
            Some((hs.finish(), bgra))
        })
    };
    let mut all = pictures();
    let p = all.entry(px).or_default();
    if !same {
        p.disc = disc;
        p.path = path;
    }
    p.checked = Some(Instant::now());
    p.loading = false;
}

/// Clear premultiplied BGRA `size` × `size` outside the disc it fills (edge anti-aliased).
fn disc(px: &mut [u8], size: u32) {
    let r = size as f32 / 2.0;
    for (i, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let x = (i as u32 % size) as f32 + 0.5 - r;
        let y = (i as u32 / size) as f32 + 0.5 - r;
        let cover = (r - (x * x + y * y).sqrt() + 0.5).clamp(0.0, 1.0);
        for c in p.iter_mut() {
            *c = (*c as f32 * cover).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn disc_clears_the_corners_only() {
        let size = 16u32;
        let mut px = vec![255u8; (size * size * 4) as usize];
        super::disc(&mut px, size);
        let at = |x: u32, y: u32| px[((y * size + x) * 4) as usize..][..4].to_vec();
        assert_eq!(at(0, 0), [0, 0, 0, 0]);
        assert_eq!(at(15, 15), [0, 0, 0, 0]);
        assert_eq!(at(8, 8), [255, 255, 255, 255]);
        assert_eq!(at(1, 8), [255, 255, 255, 255]);
    }
}
