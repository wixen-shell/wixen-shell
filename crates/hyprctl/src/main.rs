//! hyprctl for hyprwin: talks to the running hyprwin through its named pipe.
//!
//!   hyprctl [-j] [--test] <request> [args...]
//!   hyprctl dispatch workspace 2
//!   hyprctl dispatch exec wt.exe
//!   hyprctl -j clients | monitors | workspaces | activewindow | activeworkspace | version
//!   hyprctl reload

use std::io::{Read, Write};
use std::time::Duration;

const USAGE: &str = "usage: hyprctl [-j] [--test] <request> [args...]

requests:
  dispatch <dispatcher> [args]   run a dispatcher (workspace, movetoworkspace, movefocus,
                                 movewindow, togglefloating, fullscreen, killactive, exec, exit...)
  reload                         reload the configuration
  clients | activewindow         managed windows / the focused one
  workspaces | activeworkspace   workspaces / the focused monitor's one
  monitors                       monitors
  version

options:
  -j        JSON output
  --test    talk to a hyprwin started with --test";

fn main() {
    let mut json = false;
    let mut pipe = r"\\.\pipe\hyprwin";
    let mut words = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "-j" | "--json" => json = true,
            "--test" => pipe = r"\\.\pipe\hyprwin-test",
            "-h" | "--help" | "help" => {
                println!("{USAGE}");
                return;
            }
            _ => words.push(a),
        }
    }
    if words.is_empty() {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let request = format!("{}{}", if json { "j/" } else { "" }, words.join(" "));
    match send(pipe, &request) {
        Ok(answer) => {
            println!("{answer}");
            if answer.starts_with("error") {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("hyprctl: cannot reach hyprwin ({e}). Is it running?");
            std::process::exit(1);
        }
    }
}

fn send(pipe: &str, request: &str) -> std::io::Result<String> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut tries = 0;
    let mut f = loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(pipe) {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(e),
        }
    };
    f.write_all(request.as_bytes())?;
    // The server disconnects after answering: "broken pipe" / "not connected" mean end of answer.
    const ERROR_BROKEN_PIPE: i32 = 109;
    const ERROR_PIPE_NOT_CONNECTED: i32 = 233;
    let mut answer = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => answer.extend_from_slice(&buf[..n]),
            Err(e) if matches!(e.raw_os_error(), Some(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED)) => break,
            Err(e) => return Err(e),
        }
    }
    Ok(String::from_utf8_lossy(&answer).into_owned())
}
