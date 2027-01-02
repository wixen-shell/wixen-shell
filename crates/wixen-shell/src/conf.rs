//! Loading `wixen-shell.conf` from disk and watching it for changes.

use std::cell::Cell;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use wixen_core::config::{self, Config, Parsed};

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

/// A new, empty file at `path`, in place of what is there. A link there is not followed: as
/// administrator, one made by a normal process could lead to a protected file.
pub fn create_new(path: &Path) -> std::io::Result<std::fs::File> {
    let _ = std::fs::remove_file(path);
    std::fs::File::create_new(path)
}

/// Write `data` to a temporary file next to `path`, flush it to disk, then rename it over `path`:
/// a crash or a power loss leaves the old file or the new one, never a truncated one.
/// No link is followed (`create_new`).
pub fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = create_new(&tmp)?;
    f.write_all(data.as_ref())?;
    f.sync_all()?;
    drop(f);
    if let Ok(mut unread) = UNREAD.lock() {
        if let Some(i) = unread.iter().position(|p| p == path) {
            if path.symlink_metadata().is_ok() {
                // (Moved, not copied: a link there is not followed either.)
                std::fs::rename(path, backup_path(path, now()))?;
            }
            unread.swap_remove(i);
        }
    }
    std::fs::rename(&tmp, path)
}

/// Files that could not be read, and were taken for empty: `write_atomic` keeps what is there.
static UNREAD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The text of `path`, a file only Wixen-Shell writes; empty if there is none, or if it cannot be read
/// ([`unreadable`]).
pub fn read_own(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| {
        if e.kind() != ErrorKind::NotFound {
            unreadable(path, &e);
        }
        String::new()
    })
}

/// `path` (locked, damaged) is taken for empty: rather than lost, it is renamed to
/// `<name>.<date>-<time>.bak` when it is next written.
pub fn unreadable(path: &Path, why: &dyn std::fmt::Display) {
    tracing::warn!("cannot read {}: {why}", path.display());
    if let Ok(mut unread) = UNREAD.lock() {
        unread.push(path.into());
    }
}

/// The file configuration `path` is, which may be a link (to a dotfiles folder): read and written
/// there, so that the link stays.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.into())
}

/// Replace configuration `path` with the default one, after copying it next to it as
/// `wixen-shell.conf.<date>-<time>.bak`; returns that copy. Never overwrites a copy.
pub fn replace_with_default(path: &Path) -> std::io::Result<PathBuf> {
    replace_with_default_at(path, now())
}

fn now() -> windows::Win32::Foundation::SYSTEMTIME {
    // SAFETY: no arguments, returns the local time.
    unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }
}

/// `replace_with_default` at time `t` (the tests give a fixed one).
fn replace_with_default_at(path: &Path, t: windows::Win32::Foundation::SYSTEMTIME) -> std::io::Result<PathBuf> {
    let backup = back_up(path, t)?;
    write_default(path)?;
    Ok(backup)
}

/// `<name>.<date>-<time>.bak` (time `t`), next to `path`.
fn backup_path(path: &Path, t: windows::Win32::Foundation::SYSTEMTIME) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(
        "{name}.{:04}-{:02}-{:02}-{:02}{:02}{:02}.bak",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    ))
}

/// Copy `path` next to it (`backup_path`); returns that copy. Never overwrites a copy.
fn back_up(path: &Path, t: windows::Win32::Foundation::SYSTEMTIME) -> std::io::Result<PathBuf> {
    let backup = backup_path(path, t);
    if backup.exists() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    write_atomic(&backup, std::fs::read(path)?)?;
    Ok(backup)
}

/// `wixen-shell.conf.base`: the default configuration `path` was written from, the common
/// ancestor of a merge.
fn base_path(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{name}.base"))
}

/// Write the default configuration to `path`, and keep it as its base.
fn write_default(path: &Path) -> std::io::Result<()> {
    let text = default_text();
    write_atomic(&real(path), &text)?;
    write_atomic(&base_path(path), &text)
}

/// What an update can do to configuration `path`.
#[derive(Debug, PartialEq, Eq)]
pub enum Refresh {
    /// The default configuration did not change since `path` was written from it.
    Nothing,
    /// Merge the default configuration's changes into it (`update_with_default`).
    Update,
    /// Its base is unknown (written by an earlier version): only a replace.
    Replace,
}

/// After an update: what to offer for configuration `path`. With no base, the current default
/// becomes it, so that the next update can merge (what the default changed before stays out).
pub fn refresh(path: &Path) -> Refresh {
    let new = default_text();
    match std::fs::read_to_string(base_path(path)) {
        Ok(base) if lf(&base) == lf(&new) => Refresh::Nothing,
        Ok(_) => Refresh::Update,
        Err(_) => {
            if let Err(e) = write_atomic(&base_path(path), &new) {
                tracing::warn!("cannot write the base of {}: {e}", path.display());
            }
            Refresh::Replace
        }
    }
}

/// Merge into configuration `path` what the default configuration changed since its base, after
/// copying it as `replace_with_default` does; returns that copy and the number of conflicts (the
/// user's lines kept, the default's commented out under them).
pub fn update_with_default(path: &Path) -> std::io::Result<(PathBuf, usize)> {
    // SAFETY: no arguments, returns the local time.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    update_with_default_at(path, t)
}

fn update_with_default_at(path: &Path, t: windows::Win32::Foundation::SYSTEMTIME) -> std::io::Result<(PathBuf, usize)> {
    let base = std::fs::read_to_string(base_path(path))?;
    let file = real(path);
    let mine = std::fs::read_to_string(&file)?;
    let new = default_text();
    let (merged, conflicts) = merge(&base, &mine, &new, crate::release::VERSION);
    let backup = back_up(path, t)?;
    // The user's line endings are kept.
    let merged = if mine.contains("\r\n") {
        merged.replace('\n', "\r\n")
    } else {
        merged
    };
    write_atomic(&file, merged)?;
    write_atomic(&base_path(path), new)?;
    Ok((backup, conflicts))
}

/// Set `options` (`section:name`, value) in configuration `path`, the rest of the file kept as it is.
pub fn set_options(path: &Path, options: &[(&str, &str)]) -> std::io::Result<()> {
    let file = real(path);
    let text = std::fs::read_to_string(&file)?;
    let new = options.iter().fold(text, |t, (k, v)| config::set_option(&t, k, v));
    write_atomic(&file, new)
}

/// `s` with LF line endings and a last one: CRLF against LF would make every line differ.
fn lf(s: &str) -> String {
    let mut s = s.replace("\r\n", "\n");
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// Three-way merge of `mine` and `new` from `base` (LF out). Changes to neighbouring lines
/// merge line by line; a line changed on both sides keeps `mine`'s, `new`'s following as
/// comments under one naming `version`. Returns the number of such conflicts.
fn merge(base: &str, mine: &str, new: &str, version: &str) -> (String, usize) {
    // Markers no configuration line starts with.
    const LEN: usize = 15;
    let (base, mine, new) = (lf(base), lf(mine), lf(new));
    let text = match diffy::MergeOptions::new()
        .set_conflict_marker_length(LEN)
        .set_conflict_style(diffy::ConflictStyle::Diff3)
        .merge(&base, &mine, &new)
    {
        Ok(text) => return (text, 0),
        Err(text) => text,
    };
    let markers = ["<", "|", "=", ">"].map(|c| c.repeat(LEN));
    let (mut out, mut conflicts) = (String::new(), 0);
    // Outside a conflict (None), or in its side 0 (mine), 1 (base) or 2 (new).
    let mut side: Option<usize> = None;
    let mut sides: [Vec<&str>; 3] = Default::default();
    for line in text.lines() {
        let next = match side {
            None => 0,
            Some(s) => s + 1,
        };
        if next < 4 && line.starts_with(&markers[next]) {
            side = (next < 3).then_some(next);
            if next == 3 {
                let [m, b, t] = std::mem::take(&mut sides);
                conflicts += resolve(&m, &b, &t, version, &mut out);
            }
        } else if let Some(s) = side {
            sides[s].push(line);
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    (out, conflicts)
}

/// One conflict of `merge`: line by line when no side added or removed lines, else as a whole.
fn resolve(mine: &[&str], base: &[&str], new: &[&str], version: &str, out: &mut String) -> usize {
    if mine.len() != base.len() || new.len() != base.len() {
        out.extend(mine.iter().map(|l| format!("{l}\n")));
        commented(new, version, out);
        return 1;
    }
    let mut n = 0;
    for ((m, b), t) in mine.iter().zip(base).zip(new) {
        out.push_str(if m == b { t } else { m });
        out.push('\n');
        if m != b && t != b && t != m {
            commented(&[t], version, out);
            n += 1;
        }
    }
    n
}

/// `lines` (the default's) commented out under a line naming `version`.
fn commented(lines: &[&str], version: &str, out: &mut String) {
    let lines: Vec<&str> = lines.iter().copied().filter(|l| !l.trim().is_empty()).collect();
    let indent = |l: &str| l.len() - l.trim_start().len();
    let pad = lines.first().map_or("", |l| &l[..indent(l)]);
    let t = crate::i18n::tr();
    let head = if lines.is_empty() {
        t.conflict_removed
    } else {
        t.conflict_default
    };
    out.push_str(&format!("{pad}# {}\n", head(version)));
    for l in lines {
        out.push_str(&format!("{}# {}\n", &l[..indent(l)], &l[indent(l)..]));
    }
}

pub struct Loaded {
    pub parsed: Parsed,
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// Load `path` (writing the default config there first if it does not exist, at the start only),
/// or the built-in default when `path` is None. `last`, on a reload: the configuration in use, kept
/// if a file cannot be read (locked, not in UTF-8, gone), rather than losing its binds and rules.
pub fn load(path: Option<&Path>, last: Option<&Config>) -> Loaded {
    let unreadable = Cell::new(false);
    let read = |p: &Path| {
        std::fs::read_to_string(p).inspect_err(|e| {
            // (Missing: a mistake in a `source`, told as such.)
            if e.kind() != ErrorKind::NotFound {
                unreadable.set(true);
            }
        })
    };
    let mut parsed = match path {
        None => config::parse(&default_text(), Path::new("<built-in>"), &read),
        Some(p) => {
            // (On a reload, its editor or a synchronization may be about to put it back.)
            if last.is_none() && !p.exists() {
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                match write_default(p) {
                    Ok(()) => tracing::info!("created default config {}", p.display()),
                    Err(e) => tracing::warn!("cannot create {}: {e}", p.display()),
                }
            }
            match read(p) {
                Ok(text) => config::parse(&text, p, &read),
                Err(e) => {
                    unreadable.set(true);
                    let kept = last.map_or("using built-in defaults", |_| "keeping the one in use");
                    let mut parsed = config::parse(&default_text(), Path::new("<built-in>"), &read);
                    parsed.diags.insert(
                        0,
                        config::Diag {
                            file: p.to_path_buf(),
                            line: 0,
                            msg: format!("cannot read config ({e}), {kept}"),
                        },
                    );
                    parsed.files = vec![p.to_path_buf()];
                    parsed
                }
            }
        }
    };
    if let Some(last) = last.filter(|_| unreadable.get()) {
        parsed.config = last.clone();
    }
    // (Missing ones too: loaded once they are there.)
    let stamps = parsed.files.iter().map(|f| (f.clone(), mtime(f))).collect();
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
    use super::Config;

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
    fn merge_keeps_the_users_changes() {
        let base =
            "bar {\n    height = 32\n    modules_right = cpu clock\n}\nwindowrule = center, class:^(ms-teams)$\n";
        let new = "bar {\n    height = 32\n    modules_right = cpu battery clock\n}\n";
        // Untouched: the default's changes come in.
        assert_eq!(super::merge(base, base, new, "9.9.9"), (new.to_string(), 0));
        // A change elsewhere is kept, CRLF or not.
        let mine = base.replace("height = 32", "height = 40").replace('\n', "\r\n");
        let (out, n) = super::merge(base, &mine, new, "9.9.9");
        assert_eq!((out, n), (new.replace("height = 32", "height = 40"), 0));
        // The same line changed on both sides: mine stays, the default's follows commented out.
        let mine = base.replace("cpu clock", "clock");
        let (out, n) = super::merge(base, &mine, new, "9.9.9");
        assert_eq!(n, 1);
        let at = out.find("    modules_right = clock\n    # ").unwrap();
        assert!(out[at..].contains("9.9.9"));
        assert!(out[at..].contains("    # modules_right = cpu battery clock\n}\n"));
        assert!(!out.contains("<<<") && !out.contains("teams"));
        // A line added next to one of mine: mine stays, the default's block follows commented out.
        let new = base.replace("height = 32\n", "height = 32\n    font = X\n");
        let mine = base.replace("height = 32", "height = 40");
        let (out, n) = super::merge(base, &mine, &new, "9.9.9");
        assert_eq!(n, 1);
        assert!(out.contains("    height = 40\n    # ") && out.contains("    # font = X\n"));
        assert!(!out.contains("|||") && !out.contains("==="));
    }

    #[test]
    fn an_unreadable_file_keeps_the_configuration_in_use() {
        let dir = std::env::temp_dir().join(format!("wixen-unreadable-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (p, sourced) = (dir.join("wixen-shell.conf"), dir.join("more.conf"));
        let fps = |last: Option<&Config>| {
            let l = super::load(Some(&p), last);
            (l.parsed.config.share_fps, l.parsed.diags.len())
        };
        std::fs::write(&p, "wixen:share_fps = 20\n").unwrap();
        let last = super::load(Some(&p), None).parsed.config;
        assert_eq!(last.share_fps, 20);
        // An accent in ANSI: not UTF-8. At the start, only the defaults are left.
        std::fs::write(&p, b"# \xe9t\xe9\nwixen:share_fps = 25\n").unwrap();
        assert_eq!((fps(Some(&last)), fps(None)), ((20, 1), (15, 1)));
        // The same in a file it reads; a missing one is only an error.
        std::fs::write(&p, "wixen:share_fps = 25\nsource = more.conf\n").unwrap();
        assert_eq!(fps(Some(&last)), (25, 1));
        std::fs::write(&sourced, b"# \xe9t\xe9\n").unwrap();
        assert_eq!((fps(Some(&last)), fps(None)), ((20, 1), (25, 1)));
        // Gone: not written again, and loaded as soon as it is back. At the start, the default one.
        std::fs::remove_file(&p).unwrap();
        let gone = super::load(Some(&p), Some(&last));
        assert_eq!((gone.parsed.config.share_fps, gone.parsed.diags.len()), (20, 1));
        assert!(!p.exists() && !gone.changed());
        std::fs::write(&p, "wixen:share_fps = 25\n").unwrap();
        assert!(gone.changed());
        std::fs::remove_file(&p).unwrap();
        assert_eq!(fps(None), (15, 0));
        assert!(p.exists());
        std::fs::remove_dir_all(&dir).unwrap();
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

    #[test]
    fn an_unreadable_file_is_kept_aside_when_written() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("wixen-kept-aside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("pins.txt");
        let kept = || -> Vec<Vec<u8>> {
            let files = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path());
            let bak = files.filter(|f| f.extension().is_some_and(|e| e == "bak"));
            bak.map(|f| std::fs::read(f).unwrap()).collect()
        };
        // None yet: nothing to keep.
        assert_eq!(super::read_own(&p), "");
        super::write_atomic(&p, "a").unwrap();
        assert_eq!((super::read_own(&p).as_str(), kept().len()), ("a", 0));
        // Held by another program, then no longer: not written over meanwhile, kept afterwards.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        assert_eq!(super::read_own(&p), "");
        assert!(super::write_atomic(&p, "b").is_err());
        drop(held);
        assert_eq!(std::fs::read(&p).unwrap(), b"a");
        super::write_atomic(&p, "b").unwrap();
        assert_eq!(kept(), [b"a"]);
        // Once only.
        super::write_atomic(&p, "c").unwrap();
        assert_eq!((super::read_own(&p).as_str(), kept().len()), ("c", 1));
        // Damaged.
        std::fs::remove_file(
            std::fs::read_dir(&dir)
                .unwrap()
                .map(|f| f.unwrap().path())
                .find(|f| *f != p)
                .unwrap(),
        )
        .unwrap();
        std::fs::write(&p, b"\xff\xfe").unwrap();
        assert_eq!(super::read_own(&p), "");
        super::write_atomic(&p, "d").unwrap();
        assert_eq!(kept(), [b"\xff\xfe"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn links_only_lead_to_the_configuration() {
        use std::os::windows::fs::symlink_file;
        let dir = std::env::temp_dir().join(format!("wixen-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (p, dotfile, other) = (dir.join("wixen-shell.conf"), dir.join("dotfile"), dir.join("other"));
        std::fs::write(&dotfile, "wixen:share_fps = 20\n").unwrap();
        std::fs::write(&other, "mine").unwrap();
        // (Needs Windows' developer mode, or an administrator.)
        if symlink_file(&dotfile, &p).is_ok() {
            super::set_options(&p, &[("wixen:share_fps", "25")]).unwrap();
            assert!(p.is_symlink());
            assert_eq!(std::fs::read_to_string(&dotfile).unwrap(), "wixen:share_fps = 25\n");
            super::write_default(&p).unwrap();
            assert!(p.is_symlink());
            assert_eq!(std::fs::read_to_string(&dotfile).unwrap(), super::default_text());
            // A link in place of the temporary file is not followed.
            let saved = dir.join("x.saved");
            symlink_file(&other, saved.with_extension("tmp")).unwrap();
            super::write_atomic(&saved, "new").unwrap();
            assert_eq!(std::fs::read_to_string(&other).unwrap(), "mine");
            assert_eq!(std::fs::read_to_string(&saved).unwrap(), "new");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
