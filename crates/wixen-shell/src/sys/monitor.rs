use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, DEVMODEW, DISPLAY_DEVICEW,
    ENUM_CURRENT_SETTINGS, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};
use wixen_core::geom::Rect;
use wixen_core::wm::MonitorArea;

use crate::sys::win::rect_from;

#[derive(Clone, Debug)]
pub struct Monitor {
    /// GDI device name, e.g. `\\.\DISPLAY1`.
    pub device: String,
    /// Stable identity of the physical monitor (device interface path), for unplug/replug.
    pub key: String,
    pub rect: Rect,
    /// Monitor rect minus the taskbar.
    pub work: Rect,
    pub dpi: u32,
    pub primary: bool,
    pub refresh_hz: u32,
}

/// The monitors as the window manager sees them (key, work area, full rect).
pub fn areas(monitors: &[Monitor]) -> Vec<MonitorArea> {
    monitors
        .iter()
        .map(|m| MonitorArea::new(m.key.clone(), m.work, m.rect))
        .collect()
}

/// The rectangle around all the monitors.
pub fn everything() -> Rect {
    // SAFETY: plain system queries.
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// Test only: `m`, of work area `work`, as two monitors side by side.
pub fn halves(m: &Monitor, work: Rect) -> [Monitor; 2] {
    let half = |r: Rect, i: i32| Rect::new(r.x + i * (r.w / 2), r.y, r.w / 2, r.h);
    [0, 1].map(|i| Monitor {
        key: format!("{}/{i}", m.key),
        primary: m.primary && i == 0,
        rect: half(m.rect, i),
        work: half(work, i),
        ..m.clone()
    })
}

pub fn enumerate() -> Vec<Monitor> {
    unsafe extern "system" fn cb(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<HMONITOR>);
        v.push(h);
        BOOL(1)
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut handles as *mut _ as isize));
    }
    let mut out: Vec<Monitor> = handles.into_iter().filter_map(info).collect();
    // Stable order: left to right, then top to bottom.
    out.sort_by_key(|m| (m.rect.x, m.rect.y));
    out
}

/// Device interface path of the (first) monitor attached to display adapter output `device`,
/// e.g. `\\?\DISPLAY#GSM5B7F#...`: stable across reconnects, unlike `\\.\DISPLAYn`.
fn monitor_key(device: &[u16; 32]) -> Option<String> {
    let mut dd = DISPLAY_DEVICEW {
        cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
    let ok = unsafe { EnumDisplayDevicesW(PCWSTR(device.as_ptr()), 0, &mut dd, EDD_GET_DEVICE_INTERFACE_NAME) };
    if !ok.as_bool() {
        return None;
    }
    let len = dd.DeviceID.iter().position(|&c| c == 0).unwrap_or(dd.DeviceID.len());
    let id = String::from_utf16_lossy(&dd.DeviceID[..len]);
    (!id.is_empty()).then_some(id)
}

fn info(h: HMONITOR) -> Option<Monitor> {
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(h, &mut mi as *mut _ as *mut MONITORINFO).as_bool() {
            return None;
        }
        let len = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
        let device = String::from_utf16_lossy(&mi.szDevice[..len]);
        let key = monitor_key(&mi.szDevice).unwrap_or_else(|| device.clone());
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        let ok = EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool();
        // 0 and 1 mean "the hardware default" (some virtual displays).
        let refresh = match dm.dmDisplayFrequency {
            f if ok && f > 1 => f,
            _ => 60,
        };
        Some(Monitor {
            device,
            key,
            rect: rect_from(mi.monitorInfo.rcMonitor),
            work: rect_from(mi.monitorInfo.rcWork),
            dpi: dx,
            primary: mi.monitorInfo.dwFlags & 1 != 0,
            refresh_hz: refresh,
        })
    }
}
