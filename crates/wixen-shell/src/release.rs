//! Which version runs, and which one ran before for this user: the first start of Wixen-Shell
//! and the first start of a new version are told apart from the other starts.

use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// The first start for this user: no configuration yet.
    First,
    /// The first start of this version. `from`: the version started before (None: one older
    /// than 0.1.0, which did not record it).
    Updated { from: Option<String> },
    /// This version already started.
    Same,
}

/// `%APPDATA%\Wixen-Shell\version.saved`: the last version started.
fn saved_file(config: &Path) -> PathBuf {
    config.with_file_name("version.saved")
}

/// What this start is, and record this version. `config`: the configuration file, checked
/// before a first start creates it.
pub fn check(config: &Path) -> Launch {
    let file = saved_file(config);
    let saved = std::fs::read_to_string(&file).ok();
    let launch = classify(saved.as_deref().map(str::trim), config.exists());
    match &launch {
        Launch::Same => return launch,
        Launch::First => tracing::info!("first start, version {VERSION}"),
        Launch::Updated { from } => {
            tracing::info!(
                "updated from {} to {VERSION}",
                from.as_deref().unwrap_or("a version before 0.1.0")
            )
        }
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = crate::conf::write_atomic(&file, VERSION) {
        tracing::warn!("cannot write {}: {e}", file.display());
    }
    launch
}

fn classify(saved: Option<&str>, config_exists: bool) -> Launch {
    match saved {
        Some(v) if v == VERSION => Launch::Same,
        Some(v) => Launch::Updated {
            from: Some(v.to_string()),
        },
        None if config_exists => Launch::Updated { from: None },
        None => Launch::First,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_starts() {
        assert_eq!(classify(None, false), Launch::First);
        assert_eq!(classify(None, true), Launch::Updated { from: None });
        assert_eq!(classify(Some(VERSION), true), Launch::Same);
        assert_eq!(
            classify(Some("0.0.9"), true),
            Launch::Updated {
                from: Some("0.0.9".into())
            }
        );
    }

    #[test]
    fn check_records_the_version() {
        let dir = std::env::temp_dir().join(format!("wixen-release-{}", std::process::id()));
        let config = dir.join("wixen-shell.conf");
        assert_eq!(check(&config), Launch::First);
        assert_eq!(check(&config), Launch::Same);
        std::fs::write(saved_file(&config), "0.0.9").unwrap();
        assert_eq!(
            check(&config),
            Launch::Updated {
                from: Some("0.0.9".into())
            }
        );
        assert_eq!(std::fs::read_to_string(saved_file(&config)).unwrap(), VERSION);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
