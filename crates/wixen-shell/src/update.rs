//! Updates (`wixen:update_check`): a minute after the start, then once a day, the latest release
//! of the GitHub repository is read; a newer version is offered with its changelog, and
//! installed on demand by its setup, run silently. A private repository, no network or no
//! newer version: nothing shows (the log says why).
//!
//! The requests go through Windows' own `curl.exe`, with no window.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::release::{self, Note, VERSION};
use crate::sys::autostart;

const REPO: &str = "wixen-shell/wixen-shell";
const FIRST_CHECK: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(24 * 3600);

/// A newer version on GitHub.
#[derive(Debug)]
pub struct Update {
    pub version: String,
    /// Its setup's download URL.
    setup: String,
    /// The changelog of the versions since this one, in the interface's language.
    pub notes: Vec<Note>,
}

pub enum Event {
    Found(Update),
    /// Downloading or starting the setup failed.
    Failed(String),
    /// A check asked by the user (`check_now`) found nothing newer.
    UpToDate,
    /// A check asked by the user could not be made (no network, private repository...).
    CheckFailed(String),
}

static ENABLED: AtomicBool = AtomicBool::new(true);
static SEND: OnceLock<Box<dyn Fn(Event) + Send + Sync>> = OnceLock::new();

/// `wixen:update_check`: checks are made only while it is on.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Start checking: `send` gets what the checks and the installs find.
pub fn start(send: impl Fn(Event) + Send + Sync + 'static) {
    if SEND.set(Box::new(send)).is_err() {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(FIRST_CHECK);
        loop {
            if ENABLED.load(Ordering::Relaxed) {
                match check() {
                    Ok(Some(u)) => emit(Event::Found(u)),
                    Ok(None) => tracing::info!("update: {VERSION} is the latest version"),
                    Err(e) => tracing::info!("update: no check ({e:#})"),
                }
            }
            std::thread::sleep(EVERY);
        }
    });
}

/// Check now, asked by the user (tray menu), even with `wixen:update_check` off; the answer is
/// always sent, nothing newer or no check included.
pub fn check_now() {
    std::thread::spawn(|| {
        emit(match check() {
            Ok(Some(u)) => Event::Found(u),
            Ok(None) => Event::UpToDate,
            Err(e) => {
                tracing::info!("update: no check ({e:#})");
                Event::CheckFailed(format!("{e:#}"))
            }
        })
    });
}

fn emit(e: Event) {
    if let Some(send) = SEND.get() {
        send(e);
    }
}

fn check() -> Result<Option<Update>> {
    let json = curl(&[&format!("https://api.github.com/repos/{REPO}/releases/latest")])?;
    let (version, setup) = latest(&json).context("no usable release")?;
    if !release::newer(&version, VERSION) {
        return Ok(None);
    }
    // The changelog of that version, from its tag; without it, the version alone.
    let file = crate::i18n::changelog_file();
    let log = curl(&[&format!("https://raw.githubusercontent.com/{REPO}/v{version}/{file}")]).unwrap_or_default();
    let mut notes = release::notes(&log, Some(VERSION), &version);
    if notes.is_empty() {
        notes.push(Note::Version(version.clone()));
    }
    Ok(Some(Update { version, setup, notes }))
}

/// The version and setup URL of a GitHub release (`releases/latest` JSON). Only a version made
/// of digits and dots, and a setup named after it in this repository's downloads, are taken.
fn latest(json: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let version = v["tag_name"].as_str()?.strip_prefix('v')?;
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let name = format!("Wixen-Shell-Setup-{version}.exe");
    let asset = v["assets"].as_array()?.iter().find(|a| a["name"] == name.as_str())?;
    let url = asset["browser_download_url"].as_str()?;
    let expected = format!("https://github.com/{REPO}/releases/download/v{version}/{name}");
    (url == expected).then(|| (version.to_string(), expected))
}

/// Download `u`'s setup and run it silently (it stops Wixen-Shell, installs, starts it again).
pub fn install(u: &Update) {
    let (version, url) = (u.version.clone(), u.setup.clone());
    std::thread::spawn(move || {
        if let Err(e) = download_and_run(&version, &url) {
            tracing::warn!("update: {e:#}");
            emit(Event::Failed(format!("{e:#}")));
        }
    });
}

fn download_and_run(version: &str, url: &str) -> Result<()> {
    // (One name for every version: the setup cannot delete itself, the next one replaces it.)
    let setup = autostart::handoff_dir()?.join("Wixen-Shell-Setup.exe");
    let _ = std::fs::remove_file(&setup);
    curl(&["--max-time", "600", "-o", &setup.to_string_lossy(), url])?;
    if std::fs::metadata(&setup).map(|m| m.len()).unwrap_or(0) == 0 {
        bail!("empty download");
    }
    tracing::info!("update: running {} ({version})", setup.display());
    autostart::shell_runas(&setup.to_string_lossy(), "/SILENT")
}

/// `curl.exe` from System32 (never one found on the PATH: Wixen-Shell may run as
/// administrator): its output, or an error for an HTTP error or no network. `-q`, only obeyed first:
/// without the user's `.curlrc`, where any program could have the setup come from elsewhere.
fn curl(args: &[&str]) -> Result<String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new(system32().join("curl.exe"))
        .args(["-q", "-sSfL", "--max-time", "30", "-H"])
        .arg(format!("User-Agent: Wixen-Shell/{VERSION}"))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("curl.exe")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn system32() -> PathBuf {
    let mut buf = [0u16; 260];
    // SAFETY: writes at most `buf.len()` characters into `buf`.
    let n = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut buf)) } as usize;
    PathBuf::from(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

#[cfg(test)]
mod tests {
    use super::latest;

    fn release(tag: &str, name: &str, url: &str) -> String {
        format!(r#"{{"tag_name": "{tag}", "assets": [{{"name": "{name}", "browser_download_url": "{url}"}}]}}"#)
    }

    #[test]
    fn takes_only_this_repository_setup() {
        let url = "https://github.com/wixen-shell/wixen-shell/releases/download/v0.2.0/Wixen-Shell-Setup-0.2.0.exe";
        let ok = release("v0.2.0", "Wixen-Shell-Setup-0.2.0.exe", url);
        assert_eq!(latest(&ok), Some(("0.2.0".into(), url.into())));
        // Elsewhere, named otherwise, or a version that is not one.
        let other = url.replace("wixen-shell/wixen-shell", "someone/else");
        assert_eq!(latest(&release("v0.2.0", "Wixen-Shell-Setup-0.2.0.exe", &other)), None);
        assert_eq!(latest(&release("v0.2.0", "setup.exe", url)), None);
        assert_eq!(
            latest(&release("v0.2.0/../x", "Wixen-Shell-Setup-0.2.0/../x.exe", url)),
            None
        );
        assert_eq!(latest(&release("0.2.0", "Wixen-Shell-Setup-0.2.0.exe", url)), None);
        assert_eq!(latest("not json"), None);
    }
}
