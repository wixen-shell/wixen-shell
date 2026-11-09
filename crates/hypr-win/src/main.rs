mod app;
mod capture;
mod compositor;
mod events;
mod input;
mod monitor;
mod proto;
mod recovery;
mod testwin;
mod win;

use anyhow::{bail, Result};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

const USAGE: &str = "usage:
  hyprwin [--speed DS] [--no-keys] [--test N [--heavy]] [--script \"cmd; ...\"]
      run the tiling window manager (Win+M to exit)
      --speed DS   animation duration in deciseconds (Hyprland unit, default 4)
      --ws-anim A  workspace switch animation: slidevert (default) | slide | none
      --no-keys    do not install the keyboard/mouse hooks
      --test N     spawn N synthetic windows and manage only those (your windows are left alone)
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

    let mut o = app::Opts { test: 0, heavy: false, keys: true, script: None, speed: 4.0, ws_anim: app::WsAnim::SlideVert };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--test" => o.test = parse_f64(it.next())? as usize,
            "--heavy" => o.heavy = true,
            "--no-keys" => o.keys = false,
            "--script" => o.script = it.next().cloned(),
            "--speed" => o.speed = parse_f64(it.next())?,
            "--ws-anim" => {
                o.ws_anim = match it.next().map(String::as_str) {
                    Some("slidevert") => app::WsAnim::SlideVert,
                    Some("slide") => app::WsAnim::Slide,
                    Some("none") => app::WsAnim::None,
                    other => bail!("--ws-anim expects slidevert|slide|none, got {other:?}"),
                }
            }
            other => bail!("unknown option {other}\n{USAGE}"),
        }
    }
    app::run(o)
}
