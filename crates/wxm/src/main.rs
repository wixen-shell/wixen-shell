//! wxm (Wixen Manager): talks to the running Wixen-Shell through its named pipe.
//!
//!   wxm [-j] [--test] <request> [args...]
//!   wxm dispatch workspace +1
//!   wxm dispatch exec wt.exe
//!   wxm -j windows | monitors | workspaces | activewindow | activeworkspace | version
//!   wxm reload

use std::io::{Read, Write};
use std::time::Duration;

const USAGE: &str = "usage: wxm [-j] [--test] <request> [args...]

requests:
  dispatch <dispatcher> [args]   run a dispatcher (workspace, movetoworkspace, movefocus,
                                 movewindow, togglefloating, fullscreen, killactive, exec, exit...)
  reload                         reload the configuration
  windows | activewindow         managed windows / the focused one
  workspaces | activeworkspace   workspaces / the focused monitor's one
  monitors                       monitors
  version

options:
  -j        JSON output
  --test    talk to a Wixen-Shell started with --test";

fn main() {
    let mut json = false;
    let mut test = false;
    let mut words = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "-j" | "--json" => json = true,
            "--test" => test = true,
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
    match send(&pipe(test), &request) {
        Ok(answer) => {
            println!("{answer}");
            if answer.starts_with("error") {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("wxm: cannot reach Wixen-Shell ({e}). Is it running?");
            std::process::exit(1);
        }
    }
}

/// The pipe of the Wixen-Shell of this session (same name in its `ipc.rs`).
fn pipe(test: bool) -> String {
    #[link(name = "kernel32")]
    extern "system" {
        fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    }
    let mut session = 0;
    // SAFETY: a plain call, `session` outlives it.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    format!(r"\\.\pipe\wixen-shell{}-{session}", if test { "-test" } else { "" })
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
