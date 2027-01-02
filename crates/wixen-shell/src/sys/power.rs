//! Power, for the bar's `power` module and its panel: the battery, the brightness of the built-in
//! screen, Windows' power mode, and keeping the screen on.
//!
//! Main thread, except `health` (read once, on a thread). Every other call takes well under a
//! millisecond.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use windows::core::{s, w, GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CR_SUCCESS,
};
use windows::Win32::Devices::Display::{
    IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS, IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Power::{
    BatteryInformation, CallNtPowerInformation, GetSystemPowerStatus, SetThreadExecutionState, SystemBatteryState,
    BATTERY_INFORMATION, BATTERY_QUERY_INFORMATION, BATTERY_SYSTEM_BATTERY, ES_CONTINUOUS, ES_DISPLAY_REQUIRED,
    ES_SYSTEM_REQUIRED, GUID_DEVICE_BATTERY, IOCTL_BATTERY_QUERY_INFORMATION, IOCTL_BATTERY_QUERY_TAG,
    SYSTEM_POWER_STATUS,
};
use windows::Win32::System::IO::DeviceIoControl;

// ── Battery ──────────────────────────────────────────────────────────────────────────────────

/// Where the battery is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Unplugged.
    OnBattery,
    Charging,
    Full,
    /// Plugged in, neither gaining nor losing.
    Steady,
    /// Plugged in, and still losing: the charger gives less than the computer uses.
    Draining,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    /// 0..100
    pub percent: u8,
    pub flow: Flow,
    /// Into the battery (negative: out of it), in mW, once measured.
    pub rate: Option<i32>,
    /// Seconds until it is full (`Charging`) or empty (`OnBattery`), once known.
    pub left: Option<u32>,
    /// Windows' energy saver is on.
    pub saver: bool,
}

impl Battery {
    pub fn plugged(&self) -> bool {
        self.flow != Flow::OnBattery
    }

    /// Worth the warning colour: low, or losing charge while plugged in.
    pub fn warn(&self) -> bool {
        match self.flow {
            Flow::OnBattery => self.percent <= LOW,
            flow => flow == Flow::Draining,
        }
    }
}

const LOW: u8 = 20;
/// Under this (mW), the battery neither gains nor loses.
const STILL: i32 = 500;

/// What Windows tells of the battery. Not its rate: with some batteries it jumps from 1 to 17 W
/// within seconds, and tells of a charge while the battery empties. `Trend` measures it.
#[derive(Clone, Copy, Debug)]
struct Reading {
    percent: u8,
    plugged: bool,
    charging: bool,
    /// mWh
    full: u32,
    remaining: u32,
    /// Windows' own estimate, in seconds, on battery.
    left: Option<u32>,
    saver: bool,
}

/// None without a battery.
fn read() -> Option<Reading> {
    // SYSTEM_BATTERY_STATE as numbers: four flags (AC, present, charging, discharging), padding,
    // then the capacities, the rate and the time left. (The struct has `bool`s in its padding,
    // which Windows does not promise to be 0 or 1.)
    let mut state = [0u32; 8];
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: the pointers and the size describe local buffers.
    let ok = unsafe {
        CallNtPowerInformation(
            SystemBatteryState,
            None,
            0,
            Some(state.as_mut_ptr() as *mut c_void),
            std::mem::size_of_val(&state) as u32,
        )
        .is_ok()
            && GetSystemPowerStatus(&mut status).is_ok()
    };
    let [plugged, present, charging, _] = state[0].to_le_bytes();
    let (full, remaining) = (state[2], state[3]);
    if !ok || present == 0 || full == 0 {
        return None;
    }
    Some(Reading {
        percent: match status.BatteryLifePercent {
            p @ 0..=100 => p,
            _ => (remaining as u64 * 100 / full as u64).min(100) as u8,
        },
        plugged: plugged != 0,
        charging: charging != 0,
        full,
        remaining,
        left: Some(state[5]).filter(|s| *s != u32::MAX && *s != 0),
        saver: status.SystemStatusFlag == 1,
    })
}

/// What the charge of the battery tells of where it goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Course {
    /// Not watched for long enough.
    Unknown,
    Still,
    /// mW, once measured.
    Up(Option<i32>),
    Down(Option<i32>),
}

/// The last steps of the battery's charge. Some batteries tell it by 1 %, every few minutes: the
/// rate is measured from one step to another, not over a given time.
struct Trend {
    plugged: bool,
    seen: Option<Instant>,
    /// (when, mWh) of each step, oldest first, all the same way.
    steps: VecDeque<(Instant, u32)>,
    /// The first step is only where the watch began, somewhere between two real ones.
    began: bool,
}

impl Trend {
    /// Steps kept: the rate is the mean over them.
    const KEPT: usize = 5;
    /// Without a step for this long, the battery is still.
    const LONG: Duration = Duration::from_secs(30 * 60);
    /// Not watched for this long (computer asleep): starts again.
    const GAP: Duration = Duration::from_secs(5 * 60);

    const fn new() -> Self {
        Self {
            plugged: false,
            seen: None,
            steps: VecDeque::new(),
            began: false,
        }
    }

    /// Look at the charge (`mwh` of `full`) at `now`. The watch starts again when the charger is
    /// plugged in or out.
    fn add(&mut self, now: Instant, plugged: bool, mwh: u32, full: u32) -> Course {
        let gap = self.seen.replace(now).is_none_or(|t| now.duration_since(t) > Self::GAP);
        if gap || self.plugged != plugged {
            self.plugged = plugged;
            self.steps.clear();
        }
        let Some(&(_, last)) = self.steps.back() else {
            self.steps.push_back((now, mwh));
            self.began = true;
            return Course::Unknown;
        };
        // (0.5 %: less is the noise of a precise battery.)
        if mwh.abs_diff(last) >= (full / 200).max(1) {
            // Turning back: only the last step still counts.
            if self.steps.len() > 1 && (mwh > last) != (last > self.steps[0].1) {
                self.steps.drain(..self.steps.len() - 1);
                self.began = false;
            }
            self.steps.push_back((now, mwh));
            // (The start is not a real step: out as soon as two are known.)
            if self.steps.len() > Self::KEPT || self.began && self.steps.len() > 2 {
                self.steps.pop_front();
                self.began = false;
            }
        }
        self.course(now)
    }

    fn course(&self, now: Instant) -> Course {
        let (Some(&(t0, first)), Some(&(t1, last))) = (self.steps.front(), self.steps.back()) else {
            return Course::Unknown;
        };
        let idle = now.duration_since(t1);
        if self.steps.len() < 2 || self.began {
            return match idle {
                i if i >= Self::LONG => Course::Still,
                _ if self.steps.len() < 2 => Course::Unknown,
                _ if last > first => Course::Up(None),
                _ => Course::Down(None),
            };
        }
        // The next step is late: slower than it was.
        let usual = (t1 - t0) / (self.steps.len() - 1) as u32;
        let span = if idle > usual * 2 { now - t0 } else { t1 - t0 };
        let rate = (last as f64 - first as f64) * 3600.0 / span.as_secs_f64().max(1.0);
        match rate.round() as i32 {
            r if r >= STILL => Course::Up(Some(r)),
            r if r <= -STILL => Course::Down(Some(r)),
            _ => Course::Still,
        }
    }
}

/// What to show of `r`, whose charge goes by `course`.
fn battery(r: Reading, course: Course) -> Battery {
    let flow = match course {
        _ if !r.plugged => Flow::OnBattery,
        _ if r.percent >= 100 => Flow::Full,
        Course::Down(_) => Flow::Draining,
        // Windows says "charging" of a battery that is not, but not the other way round.
        Course::Up(_) | Course::Unknown if r.charging => Flow::Charging,
        _ => Flow::Steady,
    };
    let rate = match course {
        Course::Up(rate) | Course::Down(rate) if flow != Flow::Steady && flow != Flow::Full => rate,
        _ => None,
    };
    let at = |mwh: u32, rate: i32| (mwh as f64 * 3600.0 / rate.unsigned_abs() as f64) as u32;
    let left = match (flow, rate) {
        (Flow::Charging, Some(rate)) => Some(at(r.full.saturating_sub(r.remaining), rate)),
        (Flow::OnBattery, Some(rate)) if rate < 0 => Some(at(r.remaining, rate)),
        (Flow::OnBattery, _) => r.left,
        _ => None,
    };
    Battery {
        percent: r.percent,
        flow,
        rate,
        // By 5 minutes past the first 10: it does not change at every look.
        left: left
            .filter(|s| *s < 48 * 3600)
            .map(|s| if s >= 600 { (s + 150) / 300 * 300 } else { s }),
        saver: r.saver,
    }
}

static STATE: Mutex<Option<Battery>> = Mutex::new(None);

/// The battery at the last `sample`; None without one.
pub fn state() -> Option<Battery> {
    STATE.lock().ok().and_then(|s| *s)
}

/// Read the battery (each tick of the bar).
pub fn sample() {
    static TREND: Mutex<Trend> = Mutex::new(Trend::new());
    let now = read().map(|r| {
        let course = TREND.lock().map_or(Course::Unknown, |mut t| {
            t.add(Instant::now(), r.plugged, r.remaining, r.full)
        });
        battery(r, course)
    });
    if let Ok(mut s) = STATE.lock() {
        *s = now;
    }
}

/// How the battery ages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Health {
    /// What it holds of what it held new, 0..100.
    pub percent: u8,
    /// Charge cycles, 0 when it does not count them.
    pub cycles: u32,
}

/// The battery's health; None until it is read (on a thread, by the first call), or when the
/// battery does not tell.
pub fn health() -> Option<Health> {
    static HEALTH: OnceLock<Option<Health>> = OnceLock::new();
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("wixen-battery".into())
            .spawn(|| HEALTH.set(health_of(&batteries())));
    });
    HEALTH.get().copied().flatten()
}

/// Of all the batteries together; the cycles of the one that has the most.
fn health_of(batteries: &[BATTERY_INFORMATION]) -> Option<Health> {
    let known = |v: u32| v != 0 && v != u32::MAX;
    let (mut design, mut full, mut cycles) = (0u64, 0u64, 0);
    for b in batteries
        .iter()
        .filter(|b| known(b.DesignedCapacity) && known(b.FullChargedCapacity))
    {
        design += b.DesignedCapacity as u64;
        full += b.FullChargedCapacity as u64;
        cycles = cycles.max(b.CycleCount);
    }
    (design > 0).then(|| Health {
        percent: ((full * 100 + design / 2) / design).min(100) as u8,
        cycles,
    })
}

/// What each battery of the computer (not an uninterruptible power supply) tells of itself.
fn batteries() -> Vec<BATTERY_INFORMATION> {
    let mut len = 0u32;
    // SAFETY: a plain query filling `len`.
    let r = unsafe {
        CM_Get_Device_Interface_List_SizeW(
            &mut len,
            &GUID_DEVICE_BATTERY,
            PCWSTR::null(),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    let mut names = vec![0u16; len as usize];
    if r != CR_SUCCESS || names.is_empty() {
        return Vec::new();
    }
    // SAFETY: Windows fills at most the length of `names`.
    let r = unsafe {
        CM_Get_Device_Interface_ListW(
            &GUID_DEVICE_BATTERY,
            PCWSTR::null(),
            &mut names,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        )
    };
    if r != CR_SUCCESS {
        return Vec::new();
    }
    names
        .split(|c| *c == 0)
        .filter(|n| !n.is_empty())
        .filter_map(|name| {
            let name: Vec<u16> = name.iter().copied().chain([0]).collect();
            let device = Device::open(PCWSTR(name.as_ptr()), GENERIC_READ.0 | GENERIC_WRITE.0)?;
            // How long to wait for a battery to be there: not at all.
            let mut tag = [0u32];
            device.ask(IOCTL_BATTERY_QUERY_TAG, &[0u32], &mut tag)?;
            let query = BATTERY_QUERY_INFORMATION {
                BatteryTag: tag[0],
                InformationLevel: BatteryInformation,
                AtRate: 0,
            };
            let mut info = [BATTERY_INFORMATION::default()];
            device.ask(IOCTL_BATTERY_QUERY_INFORMATION, &[query], &mut info)?;
            Some(info[0]).filter(|i| i.Capabilities & BATTERY_SYSTEM_BATTERY != 0)
        })
        .collect()
}

/// An open device, closed when dropped.
struct Device(HANDLE);

impl Device {
    fn open(name: PCWSTR, access: u32) -> Option<Self> {
        // SAFETY: `name` ends with a zero and outlives the call.
        unsafe {
            CreateFileW(
                name,
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .ok()
        .map(Self)
    }

    /// Send `code` with `input`; returns the number of bytes written to `output`. (`I` and `O`:
    /// the plain structs of numbers that `code` takes and gives.)
    fn ask<I: Copy, O: Copy>(&self, code: u32, input: &[I], output: &mut [O]) -> Option<usize> {
        let mut n = 0u32;
        // SAFETY: the pointers and sizes describe `input` and `output`, which outlive the call.
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                (!input.is_empty()).then_some(input.as_ptr() as *const c_void),
                std::mem::size_of_val(input) as u32,
                (!output.is_empty()).then_some(output.as_mut_ptr() as *mut c_void),
                std::mem::size_of_val(output) as u32,
                Some(&mut n),
                None,
            )
        }
        .ok()
        .map(|_| n as usize)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the handle is ours, closed once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// ── Brightness ───────────────────────────────────────────────────────────────────────────────

/// The computer's built-in screen.
fn screen() -> Option<Device> {
    Device::open(w!(r"\\.\LCD"), 0)
}

/// The level last set, and when: Windows takes a moment to apply it, and tells the former one
/// meanwhile.
static WANTED: Mutex<Option<(Instant, u8)>> = Mutex::new(None);

/// Brightness of the built-in screen, 0..100; None without one, or while it is off (lid closed).
// shortcut: external monitors are set over DDC/CI (SetMonitorBrightness), slow and not the same
// from one to the next; add them if someone asks.
pub fn brightness() -> Option<u8> {
    // Policy, then the levels plugged in and on battery: Windows keeps both the same.
    let mut now = [0u8; 3];
    let n = screen()?.ask::<u8, u8>(IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS, &[], &mut now)?;
    let wanted = WANTED.lock().ok().and_then(|w| *w);
    match wanted {
        Some((at, level)) if at.elapsed() < Duration::from_secs(1) => Some(level),
        _ => (n == now.len()).then_some(now[1]),
    }
}

/// The levels the built-in screen takes, in order (often every one, 10 or so on some).
fn levels(screen: &Device) -> Vec<u8> {
    let mut all = [0u8; 256];
    let n = screen
        .ask::<u8, u8>(IOCTL_VIDEO_QUERY_SUPPORTED_BRIGHTNESS, &[], &mut all)
        .unwrap_or(0);
    let mut levels = all[..n].to_vec();
    levels.sort_unstable();
    levels
}

/// Set the level `pick` chooses among those of the screen.
fn set_level(pick: impl Fn(&[u8]) -> Option<u8>) {
    let Some(screen) = screen() else { return };
    let Some(level) = pick(&levels(&screen)) else { return };
    // For both plugged in and on battery (DISPLAYPOLICY_BOTH).
    let new = [3, level, level];
    if screen
        .ask::<u8, u8>(IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS, &new, &mut [])
        .is_none()
    {
        tracing::warn!("power: cannot set the brightness to {level} %");
    } else if let Ok(mut wanted) = WANTED.lock() {
        *wanted = Some((Instant::now(), level));
    }
}

/// Set the brightness (0..1).
pub fn set_brightness(level: f32) {
    let to = (level.clamp(0.0, 1.0) * 100.0).round() as u8;
    set_level(|levels| nearest(levels, to));
}

/// Change the brightness by 5 % per notch of the wheel; a touchpad sends fractions of one, which
/// add up.
pub fn step_brightness(notches: f32) {
    static REST: Mutex<f32> = Mutex::new(0.0);
    let Some(now) = brightness() else { return };
    let Ok(mut rest) = REST.lock() else { return };
    let by = whole_steps(&mut rest, notches * 5.0);
    if by != 0 {
        set_level(|levels| toward(levels, now, by));
    }
}

/// Add `by` to `rest` and take the whole part out of it. Turning back starts from nothing.
pub fn whole_steps(rest: &mut f32, by: f32) -> i32 {
    if *rest * by < 0.0 {
        *rest = 0.0;
    }
    *rest += by;
    let whole = rest.trunc();
    *rest -= whole;
    whole as i32
}

fn nearest(levels: &[u8], to: u8) -> Option<u8> {
    levels.iter().copied().min_by_key(|l| l.abs_diff(to))
}

/// The level `by` away from `now`, or the next one that way when there is none so close (a screen
/// with few of them), the last one past the end.
fn toward(levels: &[u8], now: u8, by: i32) -> Option<u8> {
    let to = now as i32 + by;
    if by > 0 {
        levels
            .iter()
            .copied()
            .find(|l| *l as i32 >= to)
            .or(levels.last().copied())
    } else {
        let below = levels.iter().rev().copied().find(|l| *l as i32 <= to);
        below.or(levels.first().copied())
    }
}

// ── Power mode ───────────────────────────────────────────────────────────────────────────────

/// Windows' power mode (Settings, System, Power), one plugged in and one on battery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Efficiency,
    Balanced,
    Performance,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Efficiency, Mode::Balanced, Mode::Performance];

    fn guid(self) -> GUID {
        GUID::from_u128(match self {
            Mode::Efficiency => 0x961cc777_2547_4f9d_8174_7d86181b8a7a,
            Mode::Balanced => 0,
            Mode::Performance => 0xded574b5_45a0_4f42_8737_46345c09c238,
        })
    }
}

/// A function as `GetProcAddress` gives it.
type Export = unsafe extern "system" fn() -> isize;
type GetMode = unsafe extern "system" fn(*mut GUID) -> u32;
type SetMode = unsafe extern "system" fn(*const GUID) -> u32;

/// Windows' functions for the mode (get, set), plugged in then on battery. Looked up: a Windows
/// without them must still start Wixen-Shell.
fn mode_functions() -> Option<&'static [(GetMode, SetMode); 2]> {
    static FUNCTIONS: OnceLock<Option<[(GetMode, SetMode); 2]>> = OnceLock::new();
    FUNCTIONS
        .get_or_init(|| {
            // SAFETY: a system library, never freed; the functions have these signatures
            // (powersetting.h).
            unsafe {
                let lib = LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
                let get = |name| GetProcAddress(lib, name).map(|f| std::mem::transmute::<Export, GetMode>(f));
                let set = |name| GetProcAddress(lib, name).map(|f| std::mem::transmute::<Export, SetMode>(f));
                Some([
                    (
                        get(s!("PowerGetUserConfiguredACPowerMode"))?,
                        set(s!("PowerSetUserConfiguredACPowerMode"))?,
                    ),
                    (
                        get(s!("PowerGetUserConfiguredDCPowerMode"))?,
                        set(s!("PowerSetUserConfiguredDCPowerMode"))?,
                    ),
                ])
            }
        })
        .as_ref()
}

/// The mode chosen for when the computer is `plugged` in, or on battery; None when Windows does
/// not tell.
pub fn mode(plugged: bool) -> Option<Mode> {
    let (get, _) = mode_functions()?[usize::from(!plugged)];
    let mut guid = GUID::zeroed();
    // SAFETY: fills a local GUID.
    let ok = unsafe { get(&mut guid) } == 0;
    Mode::ALL.into_iter().find(|m| ok && m.guid() == guid)
}

pub fn set_mode(plugged: bool, mode: Mode) {
    let Some(functions) = mode_functions() else { return };
    let (_, set) = functions[usize::from(!plugged)];
    // SAFETY: reads a local GUID.
    let r = unsafe { set(&mode.guid()) };
    if r != 0 {
        tracing::warn!("power: cannot set the mode {mode:?}: error {r}");
    }
}

// ── Keeping the screen on ────────────────────────────────────────────────────────────────────

static AWAKE: AtomicBool = AtomicBool::new(false);

/// The screen is kept on (`toggle_awake`).
pub fn awake() -> bool {
    AWAKE.load(Ordering::Relaxed)
}

/// Keep the screen on and the computer from sleeping by itself, or no longer. Windows forgets it
/// with the thread that asked: the main one, so when Wixen-Shell quits.
pub fn toggle_awake() {
    let on = !awake();
    let keep = if on {
        ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
    } else {
        Default::default()
    };
    // SAFETY: no pointer. Returns the former state, 0 when it failed.
    if unsafe { SetThreadExecutionState(ES_CONTINUOUS | keep) }.0 != 0 {
        AWAKE.store(on, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(plugged: bool) -> Reading {
        Reading {
            percent: 50,
            plugged,
            charging: plugged,
            full: 40_000,
            remaining: 20_000,
            left: None,
            saver: false,
        }
    }

    #[test]
    fn charge_decides_not_what_windows_says() {
        // Windows says it charges: believed until measured.
        let b = battery(reading(true), Course::Unknown);
        assert_eq!((b.flow, b.rate, b.left), (Flow::Charging, None, None));
        // 10 W for real: 20 Wh missing, two hours.
        let b = battery(reading(true), Course::Up(Some(10_000)));
        assert_eq!((b.flow, b.left, b.warn()), (Flow::Charging, Some(7200), false));
        assert_eq!(battery(reading(true), Course::Still).flow, Flow::Steady);
        let b = battery(reading(true), Course::Down(Some(-3_000)));
        assert_eq!((b.flow, b.rate, b.left), (Flow::Draining, Some(-3_000), None));
        assert!(b.warn());
        let stopped = Reading {
            charging: false,
            ..reading(true)
        };
        assert_eq!(battery(stopped, Course::Up(Some(9_000))).flow, Flow::Steady);
        let full = Reading {
            percent: 100,
            ..reading(true)
        };
        assert_eq!(battery(full, Course::Still).flow, Flow::Full);
    }

    #[test]
    fn time_left_on_battery() {
        let left = |r, course| battery(r, course).left;
        // Rounded to 5 minutes, but not the last ones.
        assert_eq!(left(reading(false), Course::Down(Some(-10_300))), Some(6900));
        let last = Reading {
            remaining: 1_000,
            percent: 3,
            ..reading(false)
        };
        assert_eq!(left(last, Course::Down(Some(-10_000))), Some(360));
        assert!(battery(last, Course::Unknown).warn());
        // Not measured yet: Windows' estimate.
        let windows = Reading {
            left: Some(3600),
            ..reading(false)
        };
        assert_eq!(left(windows, Course::Unknown), Some(3600));
        assert_eq!(left(reading(false), Course::Unknown), None);
    }

    /// Looks at `charge` (mWh of 40 Wh, by second) every 2 s from `from` to `to`.
    fn watch(t: &mut Trend, t0: Instant, from: u64, to: u64, plugged: bool, charge: impl Fn(u64) -> u32) -> Course {
        (from..=to)
            .step_by(2)
            .map(|s| t.add(t0 + Duration::from_secs(s), plugged, charge(s), 40_000))
            .last()
            .unwrap()
    }

    #[test]
    fn trend_by_steps_of_one_percent() {
        let (mut t, t0) = (Trend::new(), Instant::now());
        // -2.4 W told by steps of 400 mWh: one every 10 minutes, the first after 5.
        let charge = |s: u64| 20_000 - (s as u32 + 300) / 600 * 400;
        assert_eq!(watch(&mut t, t0, 0, 298, true, charge), Course::Unknown);
        assert_eq!(watch(&mut t, t0, 300, 898, true, charge), Course::Down(None));
        assert_eq!(watch(&mut t, t0, 900, 6000, true, charge), Course::Down(Some(-2400)));
        assert!(t.steps.len() <= Trend::KEPT);
        // Then nothing more: slower and slower, still in the end.
        let end = charge(6000);
        let Course::Down(Some(slower)) = watch(&mut t, t0, 6002, 7600, true, |_| end) else {
            panic!("still too soon");
        };
        assert!(slower > -2400);
        assert_eq!(watch(&mut t, t0, 7602, 20_000, true, |_| end), Course::Still);
    }

    #[test]
    fn trend_of_a_precise_battery() {
        let (mut t, t0) = (Trend::new(), Instant::now());
        // +9 W (2.5 mWh a second), give or take 20 mWh.
        let charge = |s: u64| 20_000 + s as u32 * 5 / 2 + (s as u32 / 2 % 2) * 20;
        let Course::Up(Some(rate)) = watch(&mut t, t0, 0, 400, true, charge) else {
            panic!("not measured");
        };
        assert!((8_500..9_500).contains(&rate), "{rate}");
        // Turning back shows with the next step.
        let back = |s: u64| 21_000 - (s as u32 - 400) * 3;
        assert!(matches!(watch(&mut t, t0, 402, 540, true, back), Course::Down(_)));
        // The charger pulled out, or the computer back from sleep: it starts again.
        assert_eq!(watch(&mut t, t0, 542, 544, false, |_| 20_000), Course::Unknown);
        assert_eq!(watch(&mut t, t0, 9_000, 9_000, false, |_| 15_000), Course::Unknown);
        // Nothing moves from the start.
        assert_eq!(watch(&mut t, t0, 9_002, 11_000, false, |_| 15_000), Course::Still);
    }

    #[test]
    fn brightness_levels() {
        let few = [0, 10, 20, 30, 100];
        assert_eq!(nearest(&few, 24), Some(20));
        assert_eq!(nearest(&[], 24), None);
        // Always one level further, even a small step on a screen with few of them.
        assert_eq!(toward(&few, 20, 1), Some(30));
        assert_eq!(toward(&few, 20, -1), Some(10));
        assert_eq!(toward(&few, 100, 5), Some(100));
        assert_eq!(toward(&few, 0, -5), Some(0));
        let all: Vec<u8> = (0..=100).collect();
        assert_eq!(toward(&all, 75, -5), Some(70));
        assert_eq!(toward(&all, 98, 5), Some(100));
    }

    #[test]
    fn touchpad_steps_add_up() {
        let mut rest = 0.0;
        assert_eq!(whole_steps(&mut rest, 5.0), 5);
        assert_eq!([0.5, 0.25, 0.5].map(|by| whole_steps(&mut rest, by)), [0, 0, 1]);
        assert_eq!(whole_steps(&mut rest, -0.5), 0);
        assert_eq!(whole_steps(&mut rest, -0.5), -1);
    }

    #[test]
    fn health_of_batteries() {
        let b = |design, full, cycles| BATTERY_INFORMATION {
            DesignedCapacity: design,
            FullChargedCapacity: full,
            CycleCount: cycles,
            ..Default::default()
        };
        let h = |percent, cycles| Some(Health { percent, cycles });
        assert_eq!(health_of(&[b(50_015, 44_205, 126)]), h(88, 126));
        assert_eq!(health_of(&[b(50_000, 40_000, 10), b(50_000, 50_000, 0)]), h(90, 10));
        // Newer than new, or unknown.
        assert_eq!(health_of(&[b(50_000, 52_000, 1)]), h(100, 1));
        assert_eq!(health_of(&[b(u32::MAX, 44_205, 1)]), None);
        assert_eq!(health_of(&[]), None);
    }
}
