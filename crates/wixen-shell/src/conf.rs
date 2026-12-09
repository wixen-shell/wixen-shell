//! Loading `wixen-shell.conf` from disk and watching it for changes.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use wixen_core::config::{self, Parsed, DEFAULT_CONFIG};

/// `%APPDATA%\Wixen-Shell\wixen-shell.conf`
pub fn default_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Wixen-Shell").join("wixen-shell.conf")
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
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let backup = path.with_file_name(format!(
        "{name}.{:04}-{:02}-{:02}-{:02}{:02}{:02}.bak",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    ));
    if backup.exists() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::copy(path, &backup)?;
    write_atomic(path, DEFAULT_CONFIG)?;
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
        None => config::parse(DEFAULT_CONFIG, Path::new("<built-in>"), &read),
        Some(p) => {
            if !p.exists() {
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                match std::fs::write(p, DEFAULT_CONFIG) {
                    Ok(()) => tracing::info!("created default config {}", p.display()),
                    Err(e) => tracing::warn!("cannot create {}: {e}", p.display()),
                }
            }
            match std::fs::read_to_string(p) {
                Ok(text) => config::parse(&text, p, &read),
                Err(e) => {
                    let mut parsed = config::parse(DEFAULT_CONFIG, Path::new("<built-in>"), &read);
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
        let backup = super::replace_with_default(&p).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), super::DEFAULT_CONFIG);
        // A second replace within the same second keeps the first copy.
        assert!(super::replace_with_default(&p).is_err());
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
