// No console window when started with Windows; a console is re-attached when run from a terminal.
#![windows_subsystem = "windows"]

mod app;
mod compositor;
mod conf;
mod dev;
mod i18n;
mod release;
mod sys;
mod ui;
mod update;

use sys::{autostart, taskbar, win};

use anyhow::{bail, Result};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

const USAGE: &str = "usage:
  wixen-shell [--config FILE] [--no-keys] [--duration MS] [--test N [--heavy]] [--script \"cmd; ...\"]
      run the tiling window manager (Win+M to exit)
      --config F     config file (default %APPDATA%\\Wixen-Shell\\wixen-shell.conf, created on first run)
      --no-keys      do not install the keyboard/mouse hooks
      --duration MS  override every animation duration (milliseconds)
      --test N       spawn N synthetic windows and manage only those (your windows are left alone;
                     uses the built-in config unless --config is given)
      --script S     drive the WM: 'workspace +1; sleep 500; snap out.bmp; quit'

  wixen-shell autostart [on | admin | off | status]
      start with Windows through a logon task ('admin': elevated, needs an elevated prompt)";

/// GUI-subsystem binary: when launched from a terminal (no redirected handles), print there.
fn attach_parent_console() {
    use windows::core::w;
    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    unsafe {
        let redirected = GetStdHandle(STD_ERROR_HANDLE).is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
        if redirected || AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        if let Ok(h) = CreateFileW(
            w!("CONOUT$"),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        ) {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            let _ = SetStdHandle(STD_ERROR_HANDLE, h);
        }
    }
}

/// Console (RUST_LOG, default info) + a detailed log file `%APPDATA%\Wixen-Shell\wixen-shell.log`
/// (debug, recreated at each start, the previous one kept as `wixen-shell.prev.log`) to diagnose
/// issues after the fact.
fn init_logging() {
    use tracing_subscriber::prelude::*;
    let console = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()));
    // Test runs must not overwrite the log of the real session.
    let name = if std::env::args().any(|a| a == "--test") {
        "wixen-shell-test.log"
    } else {
        "wixen-shell.log"
    };
    let path = conf::default_path().with_file_name(name);
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
    // A second Wixen-Shell (which will stop) must not wipe the log of the one running.
    let duplicate = name == "wixen-shell.log" && autostart::instance_running();
    // A Wixen-Shell that only relaunches itself through the logon task appends its lines, so the
    // relaunched one keeps the real previous session as the previous log.
    let relay = name == "wixen-shell.log"
        && !std::env::args().any(|a| a == autostart::FROM_TASK)
        && autostart::should_relaunch_elevated();
    if !duplicate && !relay {
        // Keep the previous session's log: after a hang or a crash, it is the one that matters.
        let _ = std::fs::rename(&path, path.with_extension("prev.log"));
    }
    let file = (!duplicate)
        .then(|| {
            std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(relay)
                .truncate(!relay)
                .open(&path)
                .ok()
        })
        .flatten()
        .map(|f| {
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(f))
                .with_filter(tracing_subscriber::filter::LevelFilter::DEBUG)
        });
    tracing_subscriber::registry().with(console).with(file).init();
}

fn parse_f64(v: Option<&String>) -> Result<f64> {
    Ok(v.ok_or_else(|| anyhow::anyhow!("missing value"))?.parse()?)
}

fn main() -> Result<()> {
    attach_parent_console();
    if std::env::args().nth(1).as_deref() == Some("autostart") {
        // Before the logging: the log of the running session must not be recreated.
        return autostart::cli(std::env::args().nth(2).as_deref());
    }
    if std::env::args().nth(1).as_deref() == Some("runas") {
        // (Started unelevated by an elevated Wixen-Shell, so that Windows shows its UAC prompt.)
        let arg = |i| std::env::args().nth(i).unwrap_or_default();
        return autostart::shell_runas(&arg(2), &arg(3));
    }
    if std::env::args().nth(1).as_deref() == Some("flashbench") {
        // Flash regression suite (test runs on the rightmost monitor). Before the logging: it
        // must not recreate the session's log.
        return dev::flashbench::cli(&std::env::args().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().nth(1).as_deref() == Some("probe-cloak") {
        // Diagnostic: shell cloak + thumbnails (flash-free animations). Before the logging: it
        // must not recreate the session's log.
        return dev::probe_cloak::cli(&std::env::args().skip(2).collect::<Vec<_>>());
    }
    init_logging();
    // The language of Windows until the config says otherwise.
    i18n::set_language(wixen_core::config::Language::Auto);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("-h" | "--help" | "help")) {
        println!("{USAGE}");
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("taskbar-status") {
        // Diagnostic (read-only): Windows' multi-monitor taskbar setting.
        let (enabled, mode) = taskbar::where_window_open_status();
        println!("MMTaskbarEnabled={enabled:?} MMTaskbarMode={mode:?} (2 = taskbar where window is open)");
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("probe-close") {
        // Diagnostic: which windows report their title-bar X as HTCLOSE (read-only).
        for w in win::enum_windows().into_iter().filter(|w| w.is_manageable()) {
            let f = w.frame_rect();
            let mut hits = 0;
            let mut codes = std::collections::BTreeSet::new();
            for dy in (4..48).step_by(4) {
                for dx in (4..64).step_by(4) {
                    let (x, y) = (f.right() - dx, f.y + dy);
                    if win::is_close_button(w, x, y) {
                        hits += 1;
                    }
                    codes.insert(win::hit_test(w, x, y));
                }
            }
            println!(
                "{:>4} HTCLOSE hits  codes={:?}  {} | {}",
                hits,
                codes,
                w.exe(),
                w.title().chars().take(50).collect::<String>()
            );
        }
        return Ok(());
    }

    let mut o = app::Opts {
        test: 0,
        heavy: false,
        keys: true,
        script: None,
        duration_ms: None,
        config: None,
        from_task: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--test" => o.test = parse_f64(it.next())? as usize,
            "--heavy" => o.heavy = true,
            "--no-keys" => o.keys = false,
            "--script" => o.script = it.next().cloned(),
            "--duration" => o.duration_ms = Some(parse_f64(it.next())?),
            "--config" => o.config = it.next().map(Into::into),
            autostart::FROM_TASK => o.from_task = true,
            other => bail!("unknown option {other}\n{USAGE}"),
        }
    }
    app::run(o)
}
