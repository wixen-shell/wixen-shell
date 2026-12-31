//! How busy the computer is, for the dashboard, beyond what the bar reads: the graphics card, the
//! disks, each core, and Windows' own figures.

use std::collections::HashMap;
use std::time::Instant;

use windows::core::w;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessorPerformanceInformation};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION;

use crate::sys::pdh::Counters;
use crate::sys::stats::History;
use crate::sys::watch::{Reader, Watch};

/// From when someone looks.
pub static WATCH: Watch<Gauges> = Watch::new("wixen-load");

/// What is not known is not told.
#[derive(Clone, Debug, Default)]
pub struct Load {
    /// How busy (0..1).
    pub gpu: History,
    pub disk: History,
    pub cores: Vec<f32>,
    /// The memory the graphics card uses, in bytes.
    pub gpu_memory: Option<u64>,
    /// Bytes a second read from the disks and written to them, together.
    pub disk_rate: Option<u64>,
    /// The processor's, now, in GHz.
    pub speed: Option<f64>,
    /// The processor's name.
    pub processor: String,
    pub windows: Option<Windows>,
}

/// What Windows counts.
#[derive(Clone, Copy, Debug, Default)]
pub struct Windows {
    pub processes: u32,
    pub threads: u32,
    pub handles: u32,
    /// The memory left, and what of it keeps files read before; in bytes.
    pub available: u64,
    pub cached: u64,
    /// The memory promised to the applications and the most it can be, in bytes.
    pub committed: (u64, u64),
}

pub struct Gauges {
    counters: Option<Counters<8>>,
    /// Each core's times at the last reading.
    times: Vec<(i64, i64)>,
}

impl Reader for Gauges {
    type Read = Load;

    fn open() -> Option<Self> {
        let counters = Counters::open([
            w!("\\GPU Engine(*)\\Utilization Percentage"),
            w!("\\GPU Adapter Memory(*)\\Dedicated Usage"),
            w!("\\GPU Adapter Memory(*)\\Shared Usage"),
            w!("\\Processor Information(_Total)\\Processor Frequency"),
            w!("\\Processor Information(_Total)\\% Processor Performance"),
            w!("\\PhysicalDisk(_Total)\\% Idle Time"),
            w!("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec"),
            w!("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec"),
        ]);
        Some(Gauges {
            counters,
            times: times(),
        })
    }

    fn read(&mut self, read: &mut Load) -> bool {
        let now = Instant::now();
        if read.processor.is_empty() {
            read.processor = processor();
        }
        read.windows = windows();
        let times = times();
        read.cores = cores(&self.times, &times);
        self.times = times;
        let Some(counters) = &mut self.counters else {
            return true;
        };
        if !counters.collect() {
            return false;
        }
        if let Some(engines) = counters.values(0) {
            read.gpu.push(now, busiest(engines.into_iter()));
        }
        read.gpu_memory = fullest(counters.values(1).into_iter().chain(counters.values(2)).flatten());
        // (The speed it is made for, and what it does of it: more than all of it at times.)
        let speed = counters.value(3).zip(counters.value(4));
        read.speed = speed.map(|(mhz, percent)| mhz * percent / 1e5);
        if let Some(idle) = counters.value(5) {
            read.disk.push(now, (1.0 - idle / 100.0).clamp(0.0, 1.0));
        }
        read.disk_rate = counters.bytes(6).zip(counters.bytes(7)).map(|(r, w)| r + w);
        true
    }
}

/// The time each core has spent since it began: doing nothing, and in all.
///
/// (Windows' counter of it is of no use: it finds some idle cores busy less than nothing, and then
/// tells nothing of them, or of any.)
/// shortcut: with more than 64 of them, only those of the group this thread runs in;
/// `NtQuerySystemInformationEx` reads the others.
fn times() -> Vec<(i64, i64)> {
    const SIZE: usize = std::mem::size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>();
    let mut cores = [SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION::default(); 64];
    let mut size = 0u32;
    // SAFETY: Windows writes at most the length given, a whole number of cores.
    let read = unsafe {
        let len = std::mem::size_of_val(&cores) as u32;
        NtQuerySystemInformation(
            SystemProcessorPerformanceInformation,
            cores.as_mut_ptr().cast(),
            len,
            &mut size,
        )
    };
    let count = if read.is_ok() { size as usize / SIZE } else { 0 };
    // (The time in Windows counts the time doing nothing.)
    let told = cores.iter().take(count);
    told.map(|c| (c.IdleTime, c.KernelTime + c.UserTime)).collect()
}

/// How busy each core was (0..1) between two readings of [`times`].
fn cores(before: &[(i64, i64)], now: &[(i64, i64)]) -> Vec<f32> {
    let busy = |((idle, all), (idle_now, all_now)): (&(i64, i64), &(i64, i64))| {
        let all = (all_now - all).max(1) as f32;
        (1.0 - (idle_now - idle) as f32 / all).clamp(0.0, 1.0)
    };
    before.iter().zip(now).map(busy).collect()
}

/// The memory used on the card that uses the most, from (card, bytes): its own and the computer's.
fn fullest(read: impl Iterator<Item = (String, f64)>) -> Option<u64> {
    let mut cards: HashMap<String, f64> = HashMap::new();
    for (card, bytes) in read {
        *cards.entry(card).or_default() += bytes;
    }
    cards.into_values().reduce(f64::max).map(|b| b as u64)
}

/// The processor's name, as its maker gives it.
fn processor() -> String {
    let mut buf = [0u16; 128];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the pointer and the size are those of `buf`, which outlives the call.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let len = buf.iter().position(|c| *c == 0).filter(|_| read.is_ok()).unwrap_or(0);
    let name = String::from_utf16_lossy(&buf[..len]);
    let name = name.replace("(R)", "").replace("(TM)", "");
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn windows() -> Option<Windows> {
    let mut info = PERFORMANCE_INFORMATION::default();
    let size = std::mem::size_of_val(&info) as u32;
    // SAFETY: writes `info`, whose size it is given.
    unsafe { GetPerformanceInfo(&mut info, size) }.ok()?;
    let bytes = |pages: usize| (pages * info.PageSize) as u64;
    Some(Windows {
        processes: info.ProcessCount,
        threads: info.ThreadCount,
        handles: info.HandleCount,
        available: bytes(info.PhysicalAvailable),
        cached: bytes(info.SystemCache),
        committed: (bytes(info.CommitTotal), bytes(info.CommitLimit)),
    })
}

/// How busy the busiest engine is (0..1), as the Task Manager tells it: a card has several of them
/// (3D, video, copy), each shared by the processes. From (instance, percentage), an instance being
/// `pid_4_luid_0x0_0x10655_phys_0_eng_0_engtype_3D`.
fn busiest(read: impl Iterator<Item = (String, f64)>) -> f64 {
    let mut engines: HashMap<String, f64> = HashMap::new();
    for (name, percent) in read {
        // Without the process.
        if let Some(at) = name.find("luid_") {
            *engines.entry(name[at..].to_string()).or_default() += percent;
        }
    }
    (engines.into_values().fold(0.0, f64::max) / 100.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_busiest_engine_counts() {
        let read = |items: &[(&str, f64)]| busiest(items.iter().map(|(n, v)| (n.to_string(), *v)));
        assert_eq!(read(&[]), 0.0);
        let one = "luid_0x0_0x1_phys_0_eng_0_engtype_3D";
        let video = "luid_0x0_0x1_phys_0_eng_5_engtype_VideoDecode";
        let items = [
            (format!("pid_4_{one}"), 20.0),
            (format!("pid_80_{one}"), 12.5),
            (format!("pid_80_{video}"), 25.0),
        ];
        let items: Vec<_> = items.iter().map(|(n, v)| (n.as_str(), *v)).collect();
        assert_eq!(read(&items), 0.325);
        // The processes' shares are rounded: never above the whole.
        assert_eq!(read(&[(one, 70.0), (one, 31.0)]), 1.0);
    }

    #[test]
    fn a_core_is_busy_when_it_is_not_idle() {
        let before = [(100, 200), (100, 200), (100, 200), (100, 200)];
        // Half the time, all of it, never, and idle for longer than there was (the clocks are read one
        // after the other).
        let now = [(150, 300), (100, 300), (200, 300), (203, 300)];
        assert_eq!(cores(&before, &now), [0.5, 1.0, 0.0, 0.0]);
        // No time went by.
        assert_eq!(cores(&before[..1], &before[..1]), [1.0]);
        let all = times();
        assert_eq!(all.len(), std::thread::available_parallelism().unwrap().get().min(64));
        assert!(all.iter().all(|(idle, all)| *idle >= 0 && all >= idle));
    }

    #[test]
    fn the_memory_of_the_card_used_most() {
        let read = [("a", 100.0), ("b", 30.0), ("a", 50.0), ("b", 0.0)];
        assert_eq!(
            fullest(read.map(|(card, v)| (card.to_string(), v)).into_iter()),
            Some(150)
        );
        assert_eq!(fullest(std::iter::empty()), None);
    }

    #[test]
    fn windows_tells_its_figures() {
        let told = windows().unwrap();
        assert!(told.processes > 10 && told.threads > told.processes && told.handles > told.threads);
        assert!(told.available > 0 && told.committed.0 < told.committed.1);
        assert!(!processor().is_empty() && !processor().contains("(R)"));
    }
}
