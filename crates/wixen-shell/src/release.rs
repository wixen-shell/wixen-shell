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

/// One block of a changelog (`CHANGELOG.md`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// `## [0.2.0] - date`: the version.
    Version(String),
    /// `### Added`
    Heading(String),
    /// `- ...`, continuation lines joined.
    Bullet(String),
    /// A paragraph.
    Text(String),
}

/// The sections of `changelog` for the versions after `from` (all of them for None) up to this
/// one, newest first as written. Everything before the first section is left out.
pub fn notes(changelog: &str, from: Option<&str>) -> Vec<Note> {
    let mut out = Vec::new();
    // Inside a section that is shown.
    let mut shown = false;
    // The last block can take continuation lines.
    let mut open = false;
    for line in changelog.lines() {
        let t = line.trim();
        if let Some(head) = t.strip_prefix("## ") {
            let version = head.split(']').next().unwrap_or("").trim_start_matches('[').trim();
            // (Not `[Unreleased]`, nor a version after this one.)
            shown = version.starts_with(|c: char| c.is_ascii_digit())
                && from.is_none_or(|f| newer(version, f))
                && !newer(version, VERSION);
            if shown {
                out.push(Note::Version(version.to_string()));
            }
            open = false;
        } else if !shown {
        } else if let Some(h) = t.strip_prefix("### ") {
            out.push(Note::Heading(h.to_string()));
            open = false;
        } else if let Some(b) = t.strip_prefix("- ") {
            out.push(Note::Bullet(b.to_string()));
            open = true;
        } else if t.is_empty() {
            open = false;
        } else if let (true, Some(Note::Bullet(s) | Note::Text(s))) = (open, out.last_mut()) {
            s.push(' ');
            s.push_str(t);
        } else {
            out.push(Note::Text(t.to_string()));
            open = true;
        }
    }
    out
}

/// Is version `a` (x.y.z) after `b`? Missing or non-numeric parts count as 0.
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (a, b) = (parts(a), parts(b));
    (0..a.len().max(b.len()))
        .map(|i| (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0)))
        .find(|(x, y)| x != y)
        .is_some_and(|(x, y)| x > y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_since_a_version() {
        let log = format!(
            "# Changelog

Intro.

## [Unreleased]

- Soon.

## [99.0.0] - Unreleased

- Future.

## [{VERSION}] - today

Some text
on two lines.

### Added

- **One**: a
  long one.
- Two.

## [0.0.1] - long ago

- Old.
"
        );
        let current = vec![
            Note::Version(VERSION.into()),
            Note::Text("Some text on two lines.".into()),
            Note::Heading("Added".into()),
            Note::Bullet("**One**: a long one.".into()),
            Note::Bullet("Two.".into()),
        ];
        assert_eq!(notes(&log, Some("0.0.1")), current);
        assert_eq!(notes(&log, Some(VERSION)), vec![]);
        let all = notes(&log, None);
        assert_eq!(all[..5], current[..]);
        assert_eq!(all[5..], [Note::Version("0.0.1".into()), Note::Bullet("Old.".into())]);
    }

    #[test]
    fn versions_compare() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.1"));
    }

    #[test]
    fn shipped_changelogs_have_this_version() {
        for log in [crate::i18n::changelog_in(false), crate::i18n::changelog_in(true)] {
            assert_eq!(notes(log, None).first(), Some(&Note::Version(VERSION.into())));
        }
    }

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
