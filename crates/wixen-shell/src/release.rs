//! Which version runs, and which one ran before for this user: the first start of Wixen-Shell
//! and the first start of a new version are told apart from the other starts.

use std::path::{Path, PathBuf};

use wixen_core::actions::Action;
use wixen_core::keys::Bind;

use crate::i18n::tr;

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

/// Was version `from` (None: before 0.1.0) before the layout guide (`ui::guide`), added after 0.4.0?
pub fn without_guide(from: Option<&str>) -> bool {
    from.is_none_or(|f| !newer(f, "0.4.0"))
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
    /// A horizontal line (`---`).
    Rule,
}

/// The sections of `changelog` for the versions after `from` (all of them for None) up to
/// `upto`, newest first as written. Everything before the first section is left out.
pub fn notes(changelog: &str, from: Option<&str>, upto: &str) -> Vec<Note> {
    let mut out = Vec::new();
    // Inside a section that is shown.
    let mut shown = false;
    // The last block can take continuation lines.
    let mut open = false;
    for line in changelog.lines() {
        let t = line.trim();
        if let Some(head) = t.strip_prefix("## ") {
            let version = head.split(']').next().unwrap_or("").trim_start_matches('[').trim();
            // (Not `[Unreleased]`, nor a version after `upto`.)
            shown = version.starts_with(|c: char| c.is_ascii_digit())
                && from.is_none_or(|f| newer(version, f))
                && !newer(version, upto);
            if shown {
                out.push(Note::Version(version.to_string()));
            }
            open = false;
        } else if !shown {
        } else if let Some(h) = t.strip_prefix("### ") {
            out.push(Note::Heading(h.to_string()));
            open = false;
        } else if t == "---" {
            out.push(Note::Rule);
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
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (a, b) = (parts(a), parts(b));
    (0..a.len().max(b.len()))
        .map(|i| (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0)))
        .find(|(x, y)| x != y)
        .is_some_and(|(x, y)| x > y)
}

/// The essential key binds the welcome shows, in the order of `Texts::essentials`.
const ESSENTIALS: [fn(&Action) -> bool; 10] = [
    |a| matches!(a, Action::Launcher(t) if t.is_empty()),
    |a| matches!(a, Action::MoveFocus(_)),
    |a| matches!(a, Action::MoveWindow(_)),
    |a| matches!(a, Action::Workspace(_)),
    |a| matches!(a, Action::Overview),
    |a| matches!(a, Action::ToggleFloating),
    |a| matches!(a, Action::KillActive),
    |a| matches!(a, Action::Launcher(t) if t == "#"),
    |a| matches!(a, Action::ToggleClassic),
    |a| matches!(a, Action::Exit),
];

/// The welcome: what Wixen-Shell is, the essential key binds as `binds` configure them (those
/// not bound are left out), and where the configuration is.
pub fn welcome(binds: &[Bind], config: &Path) -> Vec<Note> {
    let t = tr();
    let mut notes = vec![Note::Text(t.welcome_intro.into())];
    notes.extend(t.welcome_points.iter().map(|p| Note::Bullet(p.to_string())));
    notes.push(Note::Text(t.welcome_restore.into()));
    notes.push(Note::Heading(t.welcome_keys.into()));
    for (is, what) in ESSENTIALS.iter().zip(t.essentials) {
        if let Some(keys) = keys_of(binds, is) {
            notes.push(Note::Bullet((t.key_line)(&keys, what)));
        }
    }
    notes.push(Note::Heading(t.welcome_config_heading.into()));
    notes.push(Note::Text((t.welcome_config)(&config.display().to_string())));
    notes.push(Note::Rule);
    notes.push(Note::Text((t.about_footer)(VERSION)));
    notes
}

/// The keys of the binds doing `is`, at most four ("Win+PgDn / Win+PgUp"); the four arrows
/// with the same modifiers as "Win+arrows". None if nothing does it.
fn keys_of(binds: &[Bind], is: impl Fn(&Action) -> bool) -> Option<String> {
    let mut keys: Vec<&str> = Vec::new();
    for b in binds.iter().filter(|b| is(&b.action)) {
        if !keys.contains(&b.keys.as_str()) {
            keys.push(&b.keys);
        }
    }
    let split: Vec<(&str, &str)> = keys.iter().map(|k| k.rsplit_once('+').unwrap_or(("", k))).collect();
    let same_mods = split.iter().all(|(m, _)| *m == split[0].0);
    let arrows = split.iter().all(|(_, k)| ["Left", "Right", "Up", "Down"].contains(k));
    if split.len() == 4 && same_mods && arrows {
        let mods = split[0].0;
        let arrows = tr().arrows;
        return Some(if mods.is_empty() {
            arrows.into()
        } else {
            format!("{mods}+{arrows}")
        });
    }
    (!keys.is_empty()).then(|| keys[..keys.len().min(4)].join(" / "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wixen_core::keys::{MOD_SHIFT, MOD_SUPER};

    #[test]
    fn essential_keys() {
        let bind = |mods, key: &str, d: &str, arg: &str| Bind::new(mods, key, d, arg).unwrap();
        let binds = [
            bind(MOD_SUPER, "left", "movefocus", "l"),
            bind(MOD_SUPER, "right", "movefocus", "r"),
            bind(MOD_SUPER, "up", "movefocus", "u"),
            bind(MOD_SUPER, "down", "movefocus", "d"),
            bind(MOD_SUPER | MOD_SHIFT, "left", "movewindow", "l"),
            bind(MOD_SUPER, "pagedown", "workspace", "+1"),
            bind(MOD_SUPER, "pageup", "workspace", "-1"),
        ];
        let arrows = format!("Win+{}", tr().arrows);
        assert_eq!(keys_of(&binds, ESSENTIALS[1]), Some(arrows));
        assert_eq!(keys_of(&binds, ESSENTIALS[2]).as_deref(), Some("Win+Shift+Left"));
        assert_eq!(keys_of(&binds, ESSENTIALS[3]).as_deref(), Some("Win+PgDn / Win+PgUp"));
        assert_eq!(keys_of(&binds, ESSENTIALS[6]), None);
    }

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
        assert_eq!(notes(&log, Some("0.0.1"), VERSION), current);
        assert_eq!(notes(&log, Some(VERSION), VERSION), vec![]);
        // An update: the versions after this one, up to the new one.
        let update = notes(&log, Some(VERSION), "99.0.0");
        assert_eq!(update, [Note::Version("99.0.0".into()), Note::Bullet("Future.".into())]);
        let all = notes(&log, None, VERSION);
        assert_eq!(all[..5], current[..]);
        assert_eq!(all[5..], [Note::Version("0.0.1".into()), Note::Bullet("Old.".into())]);
    }

    #[test]
    fn versions_compare() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.1"));
        assert!(without_guide(None) && without_guide(Some("0.4.0")) && !without_guide(Some("0.4.1")));
    }

    #[test]
    fn shipped_changelogs_have_this_version() {
        for log in [crate::i18n::changelog_in(false), crate::i18n::changelog_in(true)] {
            assert_eq!(notes(log, None, VERSION).first(), Some(&Note::Version(VERSION.into())));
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
