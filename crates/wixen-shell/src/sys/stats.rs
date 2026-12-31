//! System indicators for the bar: CPU load, memory and fixed-disk usage; the last minute of the
//! first two, for the dashboard.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

const DRIVE_FIXED: u32 = 3;

#[derive(Clone, Debug, Default)]
pub struct Disk {
    /// e.g. `C:`
    pub name: String,
    pub used: f64,
    /// What is free and the whole of it, in bytes.
    pub space: (u64, u64),
}

/// What a measure was during the last minute.
#[derive(Clone, Debug, Default)]
pub struct History(VecDeque<(Instant, f32)>);

impl History {
    const SPAN: Duration = Duration::from_secs(60);
    /// What is kept before it, for the line to slide from a value to the next.
    const MORE: Duration = Duration::from_secs(6);
    /// Nothing read for that long (the computer slept): what was before does not lead to what comes.
    const GAP: Duration = Duration::from_secs(10);

    pub fn push(&mut self, at: Instant, value: f64) {
        if self.0.back().is_some_and(|(t, _)| at - *t > Self::GAP) {
            self.0.clear();
        }
        self.0.push_back((at, value as f32));
        // (The last one older than that stays: the line comes from there.)
        while self.0.get(1).is_some_and(|(t, _)| at - *t >= Self::SPAN + Self::MORE) {
            self.0.pop_front();
        }
    }

    pub fn last(&self) -> Option<f32> {
        self.0.back().map(|(_, v)| *v)
    }

    /// When it was last read.
    pub fn end(&self) -> Option<Instant> {
        self.0.back().map(|(t, _)| *t)
    }

    /// The highest it was.
    pub fn peak(&self) -> f32 {
        let last = self.0.iter().rev();
        let minute = last.take_while(|(t, _)| self.end().is_some_and(|end| end - *t <= Self::SPAN));
        minute.map(|(_, v)| *v).fold(0.0, f32::max)
    }

    /// Each value with its place in the minute that ended `late` seconds before the last one (0..1;
    /// beyond for those that came since).
    pub fn points(&self, late: f32) -> Vec<(f32, f32)> {
        let Some(end) = self.end() else {
            return Vec::new();
        };
        let place = |t: Instant| 1.0 - ((end - t).as_secs_f32() - late) / Self::SPAN.as_secs_f32();
        let mut points: Vec<_> = self.0.iter().map(|(t, v)| (place(*t), *v)).collect();
        // Of those before that minute, the last one only: where the line that comes from it enters.
        let before = points.iter().rposition(|(at, _)| *at < 0.0).unwrap_or(0);
        points.drain(..before);
        if let [a, b, ..] = &mut points[..] {
            if a.0 < 0.0 && b.0 > a.0 {
                *a = (0.0, a.1 + (b.1 - a.1) * -a.0 / (b.0 - a.0));
            }
        }
        points
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// 0..1
    pub cpu: f64,
    /// 0..1
    pub ram: f64,
    /// The memory used and the whole of it, in bytes.
    pub memory: (u64, u64),
    pub disks: Vec<Disk>,
    pub cpu_history: History,
    pub ram_history: History,
    prev: Option<(u64, u64)>,
}

fn ft(f: FILETIME) -> u64 {
    (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
}

impl Stats {
    pub fn sample(&mut self) {
        let now = Instant::now();
        unsafe {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                // Kernel time includes idle time.
                let (i, t) = (ft(idle), ft(kernel) + ft(user));
                if let Some((pi, pt)) = self.prev {
                    let (di, dt) = (i.saturating_sub(pi), t.saturating_sub(pt));
                    if dt > 0 {
                        self.cpu = (1.0 - di as f64 / dt as f64).clamp(0.0, 1.0);
                        self.cpu_history.push(now, self.cpu);
                    }
                }
                self.prev = Some((i, t));
            }
            let mut m = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut m).is_ok() && m.ullTotalPhys > 0 {
                self.memory = (m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys);
                self.ram = self.memory.0 as f64 / m.ullTotalPhys as f64;
                self.ram_history.push(now, self.ram);
            }
            self.disks.clear();
            let mask = GetLogicalDrives();
            for i in 0..26u32 {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let letter = (b'A' + i as u8) as char;
                let root = crate::sys::win32::wide(&format!("{letter}:\\"));
                if GetDriveTypeW(PCWSTR(root.as_ptr())) != DRIVE_FIXED {
                    continue;
                }
                let (mut total, mut free) = (0u64, 0u64);
                if GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), None, Some(&mut total), Some(&mut free)).is_ok()
                    && total > 0
                {
                    self.disks.push(Disk {
                        name: format!("{letter}:"),
                        used: 1.0 - free as f64 / total as f64,
                        space: (free, total),
                    });
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn a_history_holds_the_last_minute() {
    let t0 = Instant::now();
    let at = |s: u64| t0 + Duration::from_secs(s);
    let mut h = History::default();
    assert!(h.points(0.0).is_empty() && h.last().is_none());
    h.push(at(0), 0.5);
    assert_eq!(h.points(0.0), [(1.0, 0.5)]);
    for s in (2..=60).step_by(2) {
        h.push(at(s), s as f64 / 100.0);
    }
    let points = h.points(0.0);
    assert_eq!((points.len(), points[0], points[30]), (31, (0.0, 0.5), (1.0, 0.6)));
    assert_eq!(h.peak(), 0.6);
    // Older than a minute: only where the line comes from, half way from 0.02 to 0.04.
    h.push(at(63), 0.0);
    let points = h.points(0.0);
    assert_eq!(points[0].0, 0.0);
    assert!((points[0].1 - 0.03).abs() < 1e-5 && points[1].0 > 0.0, "{points:?}");
    // On its way there from the reading before, 3 s earlier: as it was then, the new one outside.
    let late = h.points(3.0);
    assert!(
        late[0] == (0.0, 0.5) && (late[late.len() - 2].0 - 1.0).abs() < 1e-5,
        "{late:?}"
    );
    assert!(late.last().unwrap().0 > 1.0);
    // The computer slept meanwhile: what was before is gone.
    h.push(at(10_000), 0.1);
    h.push(at(10_002), 0.2);
    assert_eq!(h.points(0.0).len(), 2);
    assert_eq!(h.last(), Some(0.2));
}
