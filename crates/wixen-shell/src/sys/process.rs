//! The running processes and which one started which: a window opened by an application
//! (Visual Studio starting the program it debugs) goes on that application's workspace.

use std::collections::HashMap;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

pub struct Proc {
    pub parent: u32,
    /// Executable file name, lower case.
    pub exe: String,
    /// When it started (FILETIME units: 100 ns), unless access is denied.
    pub created: Option<u64>,
}

/// Where going up a process tree ends.
#[derive(Debug, PartialEq)]
pub enum Caller<T> {
    /// At a process with a window the caller knows.
    Found(T),
    /// At a process started by COM (svchost): what it serves is not up its tree.
    Com,
    /// At the shell, at Wixen-Shell, or at a process gone since.
    Nothing,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// Every running process by id, and the current time (same units as `Proc::created`).
pub fn list() -> (HashMap<u32, Proc>, u64) {
    let mut procs = HashMap::new();
    // SAFETY: handles closed below, an entry whose size is set as the API asks.
    unsafe {
        let now = ft(GetSystemTimeAsFileTime());
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return (procs, now);
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let created = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID)
                .ok()
                .and_then(|h| {
                    let mut t = [FILETIME::default(); 4];
                    let [c, x, k, u] = &mut t;
                    let ok = GetProcessTimes(h, c, x, k, u).is_ok();
                    let _ = CloseHandle(h);
                    ok.then(|| ft(t[0]))
                });
            procs.insert(
                e.th32ProcessID,
                Proc {
                    parent: e.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase(),
                    created,
                },
            );
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        (procs, now)
    }
}

/// Up `pid`'s process tree, the first process `known` knows: not itself (another window of the
/// same application, a terminal's whose windows share a process, opens where the user is).
pub fn caller<T>(procs: &HashMap<u32, Proc>, pid: u32, own: u32, known: impl Fn(u32) -> Option<T>) -> Caller<T> {
    let start = pid;
    let mut pid = pid;
    // (Bounded: a parent id reused by a younger process could loop.)
    for _ in 0..32 {
        let Some(p) = procs.get(&pid).filter(|_| pid != own) else {
            return Caller::Nothing;
        };
        match p.exe.as_str() {
            "explorer.exe" => return Caller::Nothing,
            "svchost.exe" => return Caller::Com,
            _ => {}
        }
        if let Some(t) = known(pid).filter(|_| pid != start) {
            return Caller::Found(t);
        }
        // A parent younger than its child is another process that got the id of the gone one.
        let parent_younger = procs
            .get(&p.parent)
            .is_some_and(|q| matches!((q.created, p.created), (Some(a), Some(b)) if a > b));
        if p.parent == pid || parent_younger {
            return Caller::Nothing;
        }
        pid = p.parent;
    }
    Caller::Nothing
}

/// The console host that most recently handed its console over to Windows Terminal (the
/// default terminal), less than `within` ago: started just before the OpenConsole.exe COM
/// started for it. Its parent is the program the new terminal window shows.
pub fn handed_console(procs: &HashMap<u32, Proc>, now: u64, within: Duration) -> Option<u32> {
    let ticks = |d: Duration| d.as_nanos() as u64 / 100;
    let opened = procs
        .values()
        .filter(|p| p.exe == "openconsole.exe" && procs.get(&p.parent).is_some_and(|q| q.exe == "svchost.exe"))
        .filter_map(|p| p.created)
        .filter(|c| now.saturating_sub(*c) < ticks(within))
        .max()?;
    procs
        .iter()
        .filter(|(_, p)| p.exe == "conhost.exe")
        .filter_map(|(pid, p)| Some((p.created?, *pid)))
        .filter(|(c, _)| *c <= opened && opened - c < ticks(Duration::from_secs(2)))
        .max()
        .map(|(_, pid)| pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 10_000_000;

    fn procs(list: &[(u32, u32, &str, u64)]) -> HashMap<u32, Proc> {
        list.iter()
            .map(|(pid, parent, exe, at)| {
                (
                    *pid,
                    Proc {
                        parent: *parent,
                        exe: exe.to_string(),
                        created: Some(at * S),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn finds_the_application_that_started_a_process() {
        // explorer > devenv (window on ws 7) > VsDebugConsole > program / its conhost; brave;
        // svchost > OpenConsole, WindowsTerminal; Wixen-Shell (99) > app.
        let p = procs(&[
            (1, 0, "explorer.exe", 0),
            (10, 1, "devenv.exe", 10),
            (11, 10, "vsdebugconsole.exe", 100),
            (12, 11, "conhost.exe", 100),
            (13, 11, "apcwebsystem.exe", 100),
            (14, 10, "brave.exe", 110),
            (20, 0, "svchost.exe", 0),
            (21, 20, "openconsole.exe", 101),
            (22, 20, "windowsterminal.exe", 50),
            (30, 10, "conhost.exe", 30),
            (99, 1, "wixen-shell.exe", 5),
            (98, 99, "notepad.exe", 120),
            (40, 1, "firefox.exe", 20),
            // A gone parent's id taken by a younger process.
            (50, 0, "late.exe", 200),
            (51, 50, "orphan.exe", 150),
        ]);
        let known = |pid| (pid == 10).then_some(7);
        assert_eq!(caller(&p, 14, 99, known), Caller::Found(7));
        assert_eq!(caller(&p, 13, 99, known), Caller::Found(7));
        assert_eq!(caller(&p, 22, 99, known), Caller::Com);
        assert_eq!(caller(&p, 98, 99, known), Caller::Nothing);
        assert_eq!(caller(&p, 40, 99, known), Caller::Nothing);
        assert_eq!(caller(&p, 51, 99, known), Caller::Nothing);
        // Its own windows elsewhere do not count: the browser's are on ws 3, its parent's on 7;
        // the terminal's on ws 2, started by COM.
        let known = |pid| [(10, 7), (14, 3), (22, 2)].iter().find(|k| k.0 == pid).map(|k| k.1);
        assert_eq!(caller(&p, 14, 99, known), Caller::Found(7));
        assert_eq!(caller(&p, 22, 99, known), Caller::Com);
        // The terminal shows the console of VsDebugConsole's conhost, not the older one.
        assert_eq!(handed_console(&p, 102 * S, Duration::from_secs(5)), Some(12));
        assert_eq!(handed_console(&p, 110 * S, Duration::from_secs(5)), None);
    }
}
