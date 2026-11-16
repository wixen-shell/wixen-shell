//! `wxm` socket: a named pipe served on its own thread. Each connection carries one request
//! (`[j/]command args`, like Hyprland's socket) answered by the main thread.

use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

pub const PIPE: &str = r"\\.\pipe\wixen-shell";
pub const PIPE_TEST: &str = r"\\.\pipe\wixen-shell-test";

/// A request from wxm and where to send the answer.
pub struct Request {
    pub text: String,
    pub reply: Sender<String>,
}

pub fn start(name: &str, deliver: impl Fn(Request) + Send + 'static) {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let _ = std::thread::Builder::new().name("wixen-ipc".into()).spawn(move || {
        // This user only, reachable from a normal terminal when Wixen-Shell runs elevated.
        let security = crate::sys::autostart::PipeSecurity::new();
        if security.is_none() {
            tracing::warn!("ipc: default pipe security (wxm may not reach an elevated Wixen-Shell)");
        }
        loop {
            unsafe {
                let h = CreateNamedPipeW(
                    PCWSTR(wide.as_ptr()),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    64 * 1024,
                    64 * 1024,
                    0,
                    security.as_ref().map(|s| s.attrs()),
                );
                if h.is_invalid() {
                    tracing::warn!("ipc: cannot create the named pipe");
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                let connected = match ConnectNamedPipe(h, None) {
                    Ok(()) => true,
                    Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
                };
                if connected {
                    let mut buf = vec![0u8; 64 * 1024];
                    let mut n = 0u32;
                    if ReadFile(h, Some(&mut buf), Some(&mut n), None).is_ok() {
                        let text = String::from_utf8_lossy(&buf[..n as usize]).trim().to_string();
                        let (tx, rx) = mpsc::channel();
                        deliver(Request { text, reply: tx });
                        let answer = rx
                            .recv_timeout(Duration::from_secs(5))
                            .unwrap_or_else(|_| "error: Wixen-Shell did not answer".into());
                        let _ = WriteFile(h, Some(answer.as_bytes()), None, None);
                        let _ = FlushFileBuffers(h);
                    }
                    let _ = DisconnectNamedPipe(h);
                }
                let _ = CloseHandle(h);
            }
        }
    });
}
