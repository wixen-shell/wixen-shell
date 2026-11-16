//! System indicators for the bar: CPU load, memory and fixed-disk usage.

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
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// 0..1
    pub cpu: f64,
    /// 0..1
    pub ram: f64,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub disks: Vec<Disk>,
    prev: Option<(u64, u64)>,
}

fn ft(f: FILETIME) -> u64 {
    (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
}

impl Stats {
    pub fn sample(&mut self) {
        unsafe {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                // Kernel time includes idle time.
                let (i, t) = (ft(idle), ft(kernel) + ft(user));
                if let Some((pi, pt)) = self.prev {
                    let (di, dt) = (i.saturating_sub(pi), t.saturating_sub(pt));
                    if dt > 0 {
                        self.cpu = (1.0 - di as f64 / dt as f64).clamp(0.0, 1.0);
                    }
                }
                self.prev = Some((i, t));
            }
            let mut m = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut m).is_ok() && m.ullTotalPhys > 0 {
                const GB: f64 = 1024.0 * 1024.0 * 1024.0;
                self.ram_total_gb = m.ullTotalPhys as f64 / GB;
                self.ram_used_gb = (m.ullTotalPhys - m.ullAvailPhys) as f64 / GB;
                self.ram = self.ram_used_gb / self.ram_total_gb;
            }
            self.disks.clear();
            let mask = GetLogicalDrives();
            for i in 0..26u32 {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let letter = (b'A' + i as u8) as char;
                let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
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
                    });
                }
            }
        }
    }
}
