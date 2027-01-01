//! The applications that ask the most of the computer, for the dashboard: what Windows tells of every
//! process, those of a same executable counted together. This program is left out: drawing the
//! dashboard is most of what it does then, it would be there for being looked at.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::STATUS_INFO_LENGTH_MISMATCH;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS};
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;

use crate::sys::watch::{Reader, Watch};
use crate::sys::win::{self, Win};
use crate::sys::win32::wide;

/// The greediest ones, from when someone looks.
pub static WATCH: Watch<Processes> = Watch::new("wixen-apps");

/// How many of them are told.
pub const SHOWN: usize = 6;
/// The process Windows itself runs in.
const SYSTEM: u32 = 4;

/// What they are greedy of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Processor,
    Memory,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct App {
    pub name: String,
    /// Its executable; empty for Windows itself.
    pub path: String,
    /// Its share of the time of all the processors (0..1).
    pub cpu: f32,
    /// The memory it alone uses, in bytes.
    pub memory: u64,
    /// Its window the most in front, if it has one.
    pub window: Option<u64>,
}

/// The greediest applications, the first one first.
#[derive(Clone, Debug, Default)]
pub struct Greediest {
    processor: Vec<App>,
    memory: Vec<App>,
}

impl Greediest {
    pub fn by(&self, by: By) -> &[App] {
        match by {
            By::Processor => &self.processor,
            By::Memory => &self.memory,
        }
    }
}

/// A process as Windows tells it.
#[derive(Clone, Debug)]
struct Process {
    pid: u32,
    parent: u32,
    /// With the id, one process only: an id serves again.
    created: i64,
    /// The file's name.
    image: String,
    /// The time of the processors it used since it began, in 100 ns.
    cpu: u64,
    memory: u64,
}

/// What the processes of an application use, the same units as theirs (`cpu`: since the last reading).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Used {
    cpu: u64,
    memory: u64,
}

#[derive(Default)]
pub struct Processes {
    /// The time each had used at the last reading, and its application's executable.
    seen: HashMap<(u32, i64), (u64, Arc<str>)>,
    at: Option<Instant>,
    /// The names of the executables, once read.
    names: HashMap<Arc<str>, String>,
}

impl Reader for Processes {
    type Read = Greediest;

    fn open() -> Option<Self> {
        Some(Processes::default())
    }

    fn read(&mut self, read: &mut Greediest) -> bool {
        let now = Instant::now();
        let processes = running();
        if processes.is_empty() {
            return false;
        }
        let mut used = self.count(&processes, executable);
        if let Some(own) = self.executable_of(std::process::id(), &processes) {
            used.remove(&own);
        }
        let Some(before) = self.at.replace(now) else {
            return false;
        };
        // SAFETY: a plain read.
        let processors = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1);
        // In 100 ns, as what they use.
        let time = (now - before).as_secs_f64() * 1e7 * f64::from(processors);
        let windows = self.windows(&processes);
        let mut told = |by| {
            let app = |(path, used): (Arc<str>, Used)| App {
                name: self.names.entry(path.clone()).or_insert_with(|| name(&path)).clone(),
                cpu: (used.cpu as f64 / time).min(1.0) as f32,
                memory: used.memory,
                window: windows.get(&path).copied(),
                path: path.to_string(),
            };
            greediest(&used, by).into_iter().map(app).collect()
        };
        *read = Greediest {
            processor: told(By::Processor),
            memory: told(By::Memory),
        };
        true
    }
}

impl Processes {
    /// What each application uses, by its executable (`executable` tells a process's).
    fn count(&mut self, processes: &[Process], executable: impl Fn(&Process) -> Arc<str>) -> HashMap<Arc<str>, Used> {
        let mut before = std::mem::take(&mut self.seen);
        let mut used: HashMap<Arc<str>, Used> = HashMap::new();
        for p in processes {
            let key = (p.pid, p.created);
            // (One not seen yet began since: all its time counts.)
            let (cpu, path) = before.remove(&key).unwrap_or_else(|| (0, executable(p)));
            let app = used.entry(path.clone()).or_default();
            app.cpu += p.cpu.saturating_sub(cpu);
            app.memory += p.memory;
            self.seen.insert(key, (p.cpu, path));
        }
        used
    }

    /// The executable of process `pid`, one of `processes`, once they are counted.
    fn executable_of(&self, pid: u32, processes: &[Process]) -> Option<Arc<str>> {
        let p = processes.iter().find(|p| p.pid == pid)?;
        self.seen.get(&(p.pid, p.created)).map(|(_, path)| path.clone())
    }

    /// The window the most in front of each application that has one.
    fn windows(&self, processes: &[Process]) -> HashMap<Arc<str>, u64> {
        let mut windows = HashMap::new();
        for w in win::enum_windows() {
            if w.is_app_window_once_shown() {
                if let Some(path) = self.executable_of(owner(w), processes) {
                    windows.entry(path).or_insert(w.id());
                }
            }
        }
        windows
    }
}

/// The process whose window `w` is: for an application shown in a frame of Windows' (UWP), its own,
/// not the frame's.
fn owner(w: Win) -> u32 {
    // SAFETY: plain window calls.
    let inside = unsafe { FindWindowExW(Some(w.hwnd()), None, w!("Windows.UI.Core.CoreWindow"), None) };
    inside.map_or(w, Win::from_hwnd).pid()
}

/// The `SHOWN` greediest of `used`. (Then by what they use of the other, for equal ones to keep
/// their place.)
fn greediest(used: &HashMap<Arc<str>, Used>, by: By) -> Vec<(Arc<str>, Used)> {
    let mut apps: Vec<_> = used.iter().map(|(path, used)| (path.clone(), *used)).collect();
    apps.sort_by_key(|(path, used)| {
        let greed = match by {
            By::Processor => (used.cpu, used.memory),
            By::Memory => (used.memory, used.cpu),
        };
        (Reverse(greed), path.clone())
    });
    apps.truncate(SHOWN);
    apps
}

/// The executable of `p`: its path, its name if that cannot be read, or nothing for Windows itself
/// (its own process and those it keeps its memory in, which have no file).
fn executable(p: &Process) -> Arc<str> {
    let path = win::pid_exe_path(p.pid);
    let system = p.pid == SYSTEM || p.parent == SYSTEM && !p.image.to_lowercase().ends_with(".exe");
    match path.is_empty() {
        false => path.into(),
        true if system => "".into(),
        true => p.image.as_str().into(),
    }
}

/// The name of the application whose executable is `path`: what the file says it is, as the Task
/// Manager shows, else the file's own.
fn name(path: &str) -> String {
    if path.is_empty() {
        return "Windows".into();
    }
    let stem = || std::path::Path::new(path).file_stem();
    description(path)
        .or_else(|| Some(stem()?.to_string_lossy().into_owned()))
        .unwrap_or_else(|| path.into())
}

/// The description in the version of file `path`, in the user's language if it has it.
fn description(path: &str) -> Option<String> {
    let path = wide(path);
    let path = PCWSTR(path.as_ptr());
    // SAFETY: the buffer has the size asked for, and outlives what the queries point to in it.
    unsafe {
        let size = GetFileVersionInfoSizeW(path, None);
        if size == 0 {
            return None;
        }
        let mut version = vec![0u32; (size as usize).div_ceil(4)];
        GetFileVersionInfoW(path, None, size, version.as_mut_ptr().cast()).ok()?;
        let query = |what: &str| {
            let (what, mut at, mut len) = (wide(what), std::ptr::null_mut(), 0u32);
            VerQueryValueW(version.as_ptr().cast(), PCWSTR(what.as_ptr()), &mut at, &mut len)
                .as_bool()
                .then_some((at as *const u16, len as usize))
                .filter(|(at, len)| !at.is_null() && *len > 0)
        };
        // The language and the character set of its texts.
        let (lang, _) = query("\\VarFileInfo\\Translation").filter(|(_, bytes)| *bytes >= 4)?;
        let block = format!("{:04x}{:04x}", *lang, *lang.add(1));
        let (text, len) = query(&format!("\\StringFileInfo\\{block}\\FileDescription"))?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.to_string())
    }
}

/// Every process but the idle one.
fn running() -> Vec<Process> {
    let mut buf: Vec<u64> = vec![0; 64 * 1024];
    let mut size = 0u32;
    // SAFETY: Windows writes at most the length given.
    while let Err(e) = unsafe {
        let len = (buf.len() * 8) as u32;
        NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr().cast(), len, &mut size).ok()
    } {
        if e.code() != STATUS_INFO_LENGTH_MISMATCH.to_hresult() || buf.len() > 8 << 20 {
            return Vec::new();
        }
        // (Some may begin meanwhile.)
        buf = vec![0; size as usize / 8 + 16 * 1024];
    }
    let mut processes = Vec::new();
    let mut at = buf.as_ptr() as *const u8;
    loop {
        // SAFETY: an entry of the list, aligned as the buffer is; the names it points to are in it.
        unsafe {
            let p = &*(at as *const SYSTEM_PROCESS_INFORMATION);
            // What the reserved bytes hold: the memory it alone uses, then (after what is not used
            // here) when it began, and the time it spent in its own code and in Windows'.
            let number = |i: usize| i64::from_ne_bytes(std::array::from_fn(|b| p.Reserved1[8 * i + b]));
            let pid = p.UniqueProcessId.0 as usize as u32;
            if pid != 0 {
                processes.push(Process {
                    pid,
                    parent: p.Reserved2 as usize as u32,
                    created: number(3),
                    image: match p.ImageName.Buffer.is_null() {
                        true => String::new(),
                        false => p.ImageName.Buffer.to_string().unwrap_or_default(),
                    },
                    cpu: (number(4) + number(5)).max(0) as u64,
                    memory: number(0).max(0) as u64,
                });
            }
            if p.NextEntryOffset == 0 {
                return processes;
            }
            at = at.add(p.NextEntryOffset as usize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, image: &str, cpu: u64, memory: u64) -> Process {
        Process {
            pid,
            parent: 1,
            created: 7,
            image: image.into(),
            cpu,
            memory,
        }
    }

    #[test]
    fn processes_of_an_application_count_together() {
        let mut read = Processes::default();
        let mut count = |list: &[Process]| read.count(list, |p| p.image.as_str().into());
        count(&[
            process(10, "a.exe", 100, 5),
            process(11, "a.exe", 50, 6),
            process(12, "b.exe", 10, 1),
        ]);
        // One goes on, one is over, one begins, one has the id of another that is over.
        let mut young = process(12, "c.exe", 4, 2);
        young.created = 9;
        let used = count(&[process(10, "a.exe", 130, 7), process(13, "a.exe", 20, 1), young]);
        let expected = [("a.exe", 50, 8), ("c.exe", 4, 2)];
        assert_eq!(used.len(), 2);
        for (path, cpu, memory) in expected {
            assert_eq!(used[path], Used { cpu, memory }, "{path}");
        }
    }

    #[test]
    fn the_greediest_come_first() {
        let used = (0..10u64).map(|i| {
            let used = Used {
                cpu: i / 5,
                memory: 100 - i,
            };
            (Arc::from(format!("{i}.exe")), used)
        });
        let used = used.collect();
        let names = |by| {
            greediest(&used, by)
                .iter()
                .map(|(p, _)| p[..1].to_string())
                .collect::<String>()
        };
        assert_eq!(names(By::Processor), "567890");
        assert_eq!(names(By::Memory), "012345");
    }

    #[test]
    fn this_process_is_among_those_running() {
        let own = std::process::id();
        let all = running();
        let me = all.iter().find(|p| p.pid == own).unwrap();
        // Its figures are where they are looked for: what Windows tells another way.
        let (procs, _) = crate::sys::process::list();
        assert_eq!(Some(me.created as u64), procs[&own].created);
        assert_eq!(
            (me.parent, me.image.to_lowercase()),
            (procs[&own].parent, procs[&own].exe.clone())
        );
        assert!(me.memory > 100_000 && me.memory < 4 << 30, "{}", me.memory);
        let begun = Instant::now();
        while begun.elapsed().as_millis() < 60 {}
        let later = running().into_iter().find(|p| p.pid == own).unwrap();
        assert!(later.cpu > me.cpu);
    }

    #[test]
    fn this_program_is_not_told() {
        let me = std::env::current_exe().unwrap();
        let mut read = Processes::default();
        // All those running, not the greediest only.
        let processes = running();
        let all = read.count(&processes, executable);
        let own = read.executable_of(std::process::id(), &processes).unwrap();
        assert_eq!(own.to_lowercase(), me.to_string_lossy().to_lowercase());
        assert!(all.contains_key(&own));
        assert_eq!(read.executable_of(0, &processes), None);

        let mut told = Greediest::default();
        assert!(!read.read(&mut told), "nothing to compare with yet");
        // This one asks for a processor meanwhile: it would be told.
        let begun = Instant::now();
        while begun.elapsed().as_millis() < 300 {}
        assert!(read.read(&mut told));
        for by in [By::Processor, By::Memory] {
            assert_eq!(told.by(by).len(), SHOWN);
            assert!(told.by(by).iter().all(|a| *a.path != *own), "{by:?}");
        }
    }

    #[test]
    fn applications_have_the_name_their_file_gives() {
        assert_eq!(name(""), "Windows");
        assert_eq!(name(r"C:\nowhere\Some App.exe"), "Some App");
        let explorer = format!(r"{}\explorer.exe", std::env::var("SystemRoot").unwrap());
        assert!(description(&explorer).is_some_and(|d| d.contains("Windows")));
    }
}
