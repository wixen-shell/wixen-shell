//! Master volume of the default playback device (Core Audio), the list of playback devices and
//! switching the default one, for the bar's `volume` module and its panel; the volume of the
//! application playing, for the mini player.
//! Main thread only (COM apartment of the bar windows).

use std::ffi::c_void;
use std::sync::Mutex;

use windows::core::{Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED, STGM_READ,
};

fn enumerator() -> Option<IMMDeviceEnumerator> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()
    }
}

fn default_device() -> Option<IMMDevice> {
    unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eMultimedia).ok() }
}

/// The default playback device's volume control. Asked again each time: the default device can
/// change (headset plugged in...).
fn endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        default_device()?
            .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            .ok()
    }
}

/// (level 0..1, muted); None without a playback device.
pub fn state() -> Option<(f32, bool)> {
    let v = endpoint()?;
    unsafe { Some((v.GetMasterVolumeLevelScalar().ok()?, v.GetMute().ok()?.as_bool())) }
}

pub fn toggle_mute() {
    if let Some(v) = endpoint() {
        unsafe {
            if let Ok(m) = v.GetMute() {
                let _ = v.SetMute(!m.as_bool(), std::ptr::null());
            }
        }
    }
}

/// Change the volume by `delta` (0..1 scale), unmuting.
pub fn step(delta: f32) {
    if let Some(v) = endpoint() {
        unsafe {
            if let Ok(cur) = v.GetMasterVolumeLevelScalar() {
                // Snap to the step grid (2 % → 2, 4, 6...).
                let next = (((cur + delta) / delta.abs()).round() * delta.abs()).clamp(0.0, 1.0);
                let _ = v.SetMasterVolumeLevelScalar(next, std::ptr::null());
                let _ = v.SetMute(false, std::ptr::null());
            }
        }
    }
}

/// Change the volume, or `app`'s, by 2 % per notch of the wheel; a touchpad sends fractions of one,
/// which add up.
pub fn wheel(notches: f32, app: Option<&str>) {
    static REST: Mutex<f32> = Mutex::new(0.0);
    let Ok(mut rest) = REST.lock() else { return };
    let by = super::power::whole_steps(&mut rest, notches);
    for _ in 0..by.abs() {
        let delta = 0.02 * by.signum() as f32;
        match app {
            Some(app) => step_app(app, delta),
            None => step(delta),
        }
    }
}

/// Set the volume (0..1), unmuting.
pub fn set(level: f32) {
    if let Some(v) = endpoint() {
        unsafe {
            let _ = v.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
            let _ = v.SetMute(false, std::ptr::null());
        }
    }
}

/// The volume controls of `app`'s audio sessions on the default device, the active ones first.
/// `app` is Windows' media session id ("Spotify.exe", "Chrome", a packaged app's id): matched by
/// executable, since a browser plays from a child process, or by package identity.
fn app_sessions(app: &str) -> Vec<ISimpleAudioVolume> {
    let programs = super::media::programs(app, &crate::ui::launcher::app_list());
    let mut out = Vec::new();
    // (An empty id would match the processes whose executable cannot be read.)
    if app.is_empty() {
        return out;
    }
    let Some(dev) = default_device() else { return out };
    unsafe {
        let Ok(en) = dev
            .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
            .and_then(|m| m.GetSessionEnumerator())
        else {
            return out;
        };
        for i in 0..en.GetCount().unwrap_or(0) {
            let Ok(s) = en.GetSession(i) else { continue };
            // (0: the system sounds.)
            let pid = s
                .cast::<IAudioSessionControl2>()
                .and_then(|s| s.GetProcessId())
                .unwrap_or(0);
            if pid == 0 {
                continue;
            }
            let exe = crate::sys::win::pid_exe_path(pid);
            let exe_stem = std::path::Path::new(&exe).file_stem().unwrap_or_default();
            let ours = programs.iter().any(|p| exe_stem.eq_ignore_ascii_case(p))
                || crate::sys::win::pid_app_id(pid).is_some_and(|id| id.eq_ignore_ascii_case(app));
            let Ok(v) = s.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            if !ours {
                continue;
            }
            if s.GetState().is_ok_and(|st| st == AudioSessionStateActive) {
                out.insert(0, v);
            } else {
                out.push(v);
            }
        }
    }
    out
}

/// `app`'s (level 0..1, muted); None while it has no audio session.
pub fn app_state(app: &str) -> Option<(f32, bool)> {
    let v = app_sessions(app).into_iter().next()?;
    unsafe { Some((v.GetMasterVolume().ok()?, v.GetMute().ok()?.as_bool())) }
}

/// Set `app`'s volume (0..1), unmuting.
pub fn set_app(app: &str, level: f32) {
    for v in app_sessions(app) {
        unsafe {
            let _ = v.SetMasterVolume(level.clamp(0.0, 1.0), std::ptr::null());
            let _ = v.SetMute(false, std::ptr::null());
        }
    }
}

pub fn toggle_app_mute(app: &str) {
    let sessions = app_sessions(app);
    let Some(muted) = sessions.first().and_then(|v| unsafe { v.GetMute().ok() }) else {
        return;
    };
    for v in sessions {
        unsafe {
            let _ = v.SetMute(!muted.as_bool(), std::ptr::null());
        }
    }
}

/// Change `app`'s volume by `delta` (0..1 scale), unmuting.
fn step_app(app: &str, delta: f32) {
    if let Some((cur, _)) = app_state(app) {
        set_app(app, ((cur + delta) / delta.abs()).round() * delta.abs());
    }
}

/// A playback device.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// `PKEY_Device_FriendlyName`.
const PKEY_FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

unsafe fn device_id(d: &IMMDevice) -> Option<String> {
    let p = d.GetId().ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const c_void));
    s
}

/// Active playback devices, by name.
pub fn devices() -> Vec<Device> {
    let Some(en) = enumerator() else { return Vec::new() };
    let mut out = Vec::new();
    unsafe {
        let def = en
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()
            .and_then(|d| device_id(&d));
        let Ok(col) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return out;
        };
        for i in 0..col.GetCount().unwrap_or(0) {
            let Ok(d) = col.Item(i) else { continue };
            let Some(id) = device_id(&d) else { continue };
            let name = d
                .OpenPropertyStore(STGM_READ)
                .ok()
                .and_then(|ps| ps.GetValue(&PKEY_FRIENDLY_NAME).ok())
                .map(|v| v.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| crate::i18n::tr().audio_device.into());
            out.push(Device {
                default: def.as_deref() == Some(id.as_str()),
                id,
                name,
            });
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Make `id` the default playback device (all roles), through the shell's IPolicyConfig: the
/// interface the Settings app uses. Not documented but stable since Windows 7.
pub fn set_default(id: &str) -> bool {
    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    // IUnknown (3) + GetMixFormat, GetDeviceFormat, ResetDeviceFormat, SetDeviceFormat,
    // GetProcessingPeriod, SetProcessingPeriod, GetShareMode, SetShareMode, GetPropertyValue,
    // SetPropertyValue (10), then SetDefaultEndpoint.
    const SET_DEFAULT_ENDPOINT: usize = 13;
    let wide = crate::sys::win32::wide(id);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(unk) = CoCreateInstance::<_, windows::core::IUnknown>(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) else {
            return false;
        };
        let mut pc: *mut c_void = std::ptr::null_mut();
        if unk.query(&IID_POLICY_CONFIG, &mut pc).is_err() || pc.is_null() {
            return false;
        }
        type SetDefault = unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT;
        let vtbl = *(pc as *const *const usize);
        let f: SetDefault = std::mem::transmute(*vtbl.add(SET_DEFAULT_ENDPOINT));
        let mut ok = true;
        for role in [eConsole, eMultimedia, eCommunications] {
            ok &= f(pc, PCWSTR(wide.as_ptr()), role.0).is_ok();
        }
        // Release the reference `query` added.
        type Release = unsafe extern "system" fn(*mut c_void) -> u32;
        let rel: Release = std::mem::transmute(*vtbl.add(2));
        rel(pc);
        ok
    }
}
