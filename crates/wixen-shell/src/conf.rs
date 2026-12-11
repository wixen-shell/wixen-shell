//! Loading `wixen-shell.conf` from disk and watching it for changes.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use wixen_core::config::{self, Parsed};

/// `%APPDATA%\Wixen-Shell\wixen-shell.conf`
pub fn default_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Wixen-Shell").join("wixen-shell.conf")
}

/// The language chosen in the setup (`HKLM\Software\Wixen-Shell`, `Language`: en or fr), none
/// for an install without it (install.ps1, a build).
fn installed_language() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = [0u16; 16];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the pointer and size describe `buf`, which outlives the call.
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("Software\\Wixen-Shell"),
            w!("Language"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    }
    .is_ok();
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    ok.then(|| String::from_utf16_lossy(&buf[..len]))
}

/// The default configuration, its menus in the language chosen in the setup, which it then keeps
/// (`wixen:language`); without one, in Windows' display language, which it follows.
pub fn default_text() -> String {
    match installed_language() {
        Some(lang) => config::default_config(lang == "fr", true),
        None => config::default_config(crate::i18n::windows_is_french(), false),
    }
}

/// Write `data` to a temporary file next to `path`, flush it to disk, then rename it over `path`:
/// a crash or a power loss leaves the old file or the new one, never a truncated one.
pub fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(data.as_ref())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// Replace configuration `path` with the default one, after copying it next to it as
/// `wixen-shell.conf.<date>-<time>.bak`; returns that copy. Never overwrites a copy.
pub fn replace_with_default(path: &Path) -> std::io::Result<PathBuf> {
    // SAFETY: no arguments, returns the local time.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    replace_with_default_at(path, t)
}

/// `replace_with_default` at time `t` (the tests give a fixed one).
fn replace_with_default_at(path: &Path, t: windows::Win32::Foundation::SYSTEMTIME) -> std::io::Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let backup = path.with_file_name(format!(
        "{name}.{:04}-{:02}-{:02}-{:02}{:02}{:02}.bak",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    ));
    if backup.exists() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::copy(path, &backup)?;
    write_atomic(path, default_text())?;
    Ok(backup)
}

pub struct Loaded {
    pub parsed: Parsed,
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Load `path` (writing the default config there first if it does not exist),
/// or the built-in default when `path` is None.
pub fn load(path: Option<&Path>) -> Loaded {
    let read = |p: &Path| std::fs::read_to_string(p);
    let parsed = match path {
        None => config::parse(&default_text(), Path::new("<built-in>"), &read),
        Some(p) => {
            if !p.exists() {
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                match std::fs::write(p, default_text()) {
                    Ok(()) => tracing::info!("created default config {}", p.display()),
                    Err(e) => tracing::warn!("cannot create {}: {e}", p.display()),
                }
            }
            match std::fs::read_to_string(p) {
                Ok(text) => config::parse(&text, p, &read),
                Err(e) => {
                    let mut parsed = config::parse(&default_text(), Path::new("<built-in>"), &read);
                    parsed.diags.insert(
                        0,
                        config::Diag {
                            file: p.to_path_buf(),
                            line: 0,
                            msg: format!("cannot read config ({e}), using built-in defaults"),
                        },
                    );
                    parsed.files = vec![p.to_path_buf()];
                    parsed
                }
            }
        }
    };
    let stamps = parsed
        .files
        .iter()
        .filter(|f| f.exists())
        .map(|f| (f.clone(), mtime(f)))
        .collect();
    Loaded { parsed, stamps }
}

impl Loaded {
    /// Has any loaded file been modified since?
    pub fn changed(&self) -> bool {
        self.stamps.iter().any(|(p, t)| mtime(p) != *t)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn replace_with_default_keeps_a_copy() {
        let dir = std::env::temp_dir().join(format!("wixen-replace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("wixen-shell.conf");
        std::fs::write(&p, "mine").unwrap();
        let t = windows::Win32::Foundation::SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDay: 11,
            wHour: 15,
            wMinute: 17,
            wSecond: 52,
            ..Default::default()
        };
        let backup = super::replace_with_default_at(&p, t).unwrap();
        assert!(backup.ends_with("wixen-shell.conf.2026-12-11-151752.bak"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), super::default_text());
        // A second replace within the same second keeps the first copy.
        assert!(super::replace_with_default_at(&p, t).is_err());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp_file() {
        let dir = std::env::temp_dir().join(format!("wixen-write-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.saved");
        super::write_atomic(&p, "old").unwrap();
        super::write_atomic(&p, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "new");
        assert!(!p.with_extension("tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
