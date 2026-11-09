mod capture;
mod compositor;
mod monitor;
mod proto;
mod testwin;
mod win;

use anyhow::{bail, Result};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

const USAGE: &str = "usage:
  hyprwin proto [--spawn N] [--heavy] [--bench N] [--snap FILE.bmp] [--speed DS]
      --spawn N   use N synthetic test windows instead of your real windows
      --heavy     test windows are slow to relayout/repaint (like Electron)
      --bench N   run N rotations in raw then thumb mode, print frame stats, exit
      --snap F    save a screenshot mid-animation (thumb mode, first rotation)
      --speed DS  animation duration in deciseconds (Hyprland unit, default 4)";

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .init();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("proto") => {
            let mut o = proto::Opts { spawn: 0, heavy: false, bench: 0, snap: None, speed: 4.0 };
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                let mut val = || it.next().cloned().unwrap_or_default();
                match a.as_str() {
                    "--spawn" => o.spawn = val().parse()?,
                    "--heavy" => o.heavy = true,
                    "--bench" => o.bench = val().parse()?,
                    "--snap" => o.snap = Some(val().into()),
                    "--speed" => o.speed = val().parse()?,
                    other => bail!("unknown option {other}\n{USAGE}"),
                }
            }
            proto::run(o)
        }
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}
