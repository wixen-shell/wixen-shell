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
                            severity: config::Severity::Error,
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
