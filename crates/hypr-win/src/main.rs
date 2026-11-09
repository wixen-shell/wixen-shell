mod app;
mod capture;
mod compositor;
mod conf;
mod dim;
mod events;
mod input;
mod monitor;
mod notify;
mod proto;
mod recovery;
mod testwin;
mod win;

use anyhow::{bail, Result};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

const USAGE: &str = "usage:
  hyprwin [--config FILE] [--no-keys] [--speed DS] [--test N [--heavy]] [--script \"cmd; ...\"]
      run the tiling window manager (Win+M to exit)
      --config F   config file (default %APPDATA%\\hyprwin\\hyprwin.conf, created on first run)
      --no-keys    do not install the keyboard/mouse hooks
      --speed DS   override every animation duration (deciseconds)
      --test N     spawn N synthetic windows and manage only those (your windows are left alone;
                   uses the built-in config unless --config is given)
      --script S   drive the WM: 'workspace 2; sleep 500; snap out.bmp; quit'

  hyprwin proto [--spawn N] [--heavy] [--bench N] [--snap FILE.bmp] [--speed DS]
      M1 compositor prototype / benchmark";

fn parse_f64(v: Option<&String>) -> Result<f64> {
    Ok(v.ok_or_else(|| anyhow::anyhow!("missing value"))?.parse()?)
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .init();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("-h" | "--help" | "help")) {
        println!("{USAGE}");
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
            println!("{:>4} HTCLOSE hits  codes={:?}  {} | {}", hits, codes, w.exe(), w.title().chars().take(50).collect::<String>());
        }
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("proto") {
        let mut o = proto::Opts { spawn: 0, heavy: false, bench: 0, snap: None, speed: 4.0 };
        let mut it = args[1..].iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--spawn" => o.spawn = parse_f64(it.next())? as usize,
                "--heavy" => o.heavy = true,
                "--bench" => o.bench = parse_f64(it.next())? as usize,
                "--snap" => o.snap = it.next().map(Into::into),
                "--speed" => o.speed = parse_f64(it.next())?,
                other => bail!("unknown option {other}\n{USAGE}"),
            }
        }
        return proto::run(o);
    }

    let mut o = app::Opts { test: 0, heavy: false, keys: true, script: None, speed: None, config: None };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--test" => o.test = parse_f64(it.next())? as usize,
            "--heavy" => o.heavy = true,
            "--no-keys" => o.keys = false,
            "--script" => o.script = it.next().cloned(),
            "--speed" => o.speed = Some(parse_f64(it.next())?),
            "--config" => o.config = it.next().map(Into::into),
            other => bail!("unknown option {other}\n{USAGE}"),
        }
    }
    app::run(o)
}
