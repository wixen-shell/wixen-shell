//! `wxm` socket: a named pipe served on its own thread. Each connection carries one request
//! (`[j/]command args`) answered by the main thread.

use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;

/// The pipe of this session: each account signed in has its own Wixen-Shell. (Same name in wxm.)
pub fn pipe(test: bool) -> String {
    let mut session = 0;
    // SAFETY: a plain call, `session` outlives it.
    let _ = unsafe { ProcessIdToSessionId(std::process::id(), &mut session) };
    format!(r"\\.\pipe\wixen-shell{}-{session}", if test { "-test" } else { "" })
}

/// A request from wxm and where to send the answer.
pub struct Request {
    pub text: String,
    pub reply: Sender<String>,
}

pub fn start(name: &str, deliver: impl Fn(Request) + Send + Sync + 'static) {
    let wide = crate::sys::win32::wide(name);
    let deliver = Arc::new(deliver);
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
                let (pipe, deliver) = (h.0 as usize, deliver.clone());
                // Its own thread: a client that sends nothing must not keep the others waiting.
                let served = connected
                    && std::thread::Builder::new()
                        .name("wixen-ipc-client".into())
                        .spawn(move || serve(HANDLE(pipe as *mut _), &*deliver))
                        .is_ok();
                if !served {
                    let _ = CloseHandle(h);
                }
            }
        }
    });
}

/// Answer the request of the client connected to `h`, then close it.
fn serve(h: HANDLE, deliver: &impl Fn(Request)) {
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0u32;
    // SAFETY: `h` is a connected pipe this thread owns; `buf` and `n` outlive the calls.
    unsafe {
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
        let _ = CloseHandle(h);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    #[test]
    fn a_silent_client_does_not_block_the_others() {
        let name = format!(r"\\.\pipe\wixen-shell-unit-{}", std::process::id());
        super::start(&name, |r| {
            let _ = r.reply.send(format!("got {}", r.text));
        });
        // (Not there yet, or busy between two clients.)
        let connect = || loop {
            match std::fs::OpenOptions::new().read(true).write(true).open(&name) {
                Ok(f) => break f,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        let _silent = connect();
        let mut f = connect();
        f.write_all(b"version").unwrap();
        let mut buf = [0u8; 64];
        let n = f.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"got version");
    }
}
