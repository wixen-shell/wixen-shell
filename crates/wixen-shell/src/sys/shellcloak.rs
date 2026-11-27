//! Hiding a window of another process through the shell (`DWM_CLOAKED_SHELL`), as virtual
//! desktops do: `DWMWA_CLOAK` only works on our own windows, and moving a window of another
//! process waits until its thread reads its messages. Explorer's IApplicationView interfaces:
//! undocumented, stable since Windows 10 (komorebi, AltTabAccessor use them too).

use std::cell::RefCell;
use std::ffi::c_void;

use windows::core::{IUnknown, Interface, GUID, HRESULT};
use windows::Win32::Foundation::{HWND, TYPE_E_ELEMENTNOTFOUND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IServiceProvider, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};

use crate::sys::win::Win;

/// `DWMWA_CLOAKED` bit: cloaked by the shell.
pub const SHELL: u32 = 2;

const CLSID_IMMERSIVE_SHELL: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
const IID_VIEW_COLLECTION: GUID = GUID::from_u128(0x1841c6d7_4f9d_42c0_af41_8747538f10e5);
/// IApplicationViewCollection: IUnknown (3) + GetViews, GetViewsByZOrder,
/// GetViewsByAppUserModelId, then GetViewForHwnd.
const GET_VIEW_FOR_HWND: usize = 6;
/// IApplicationView: IUnknown (3) + IInspectable (3) + SetFocus, SwitchTo, TryInvokeBack,
/// GetThumbnailWindow, GetMonitor, GetVisibility, then SetCloak.
const SET_CLOAK: usize = 12;

thread_local! {
    /// Explorer's view collection, asked for once per thread (again after Explorer restarts).
    static VIEWS: RefCell<Option<IUnknown>> = const { RefCell::new(None) };
}

/// Drop this thread's view collection. Before the process exits: released by the thread-local
/// destructors instead, its cross-process call deadlocks under the loader lock.
pub fn release() {
    VIEWS.with(|cell| cell.borrow_mut().take());
}

/// Connect to Explorer now: the first call costs ~15-20 ms, too much for a window that just
/// showed.
pub fn warm_up() -> bool {
    views().is_some()
}

fn views() -> Option<IUnknown> {
    VIEWS.with(|cell| {
        if cell.borrow().is_none() {
            *cell.borrow_mut() = unsafe { view_collection() };
        }
        cell.borrow().clone()
    })
}

unsafe fn view_collection() -> Option<IUnknown> {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let sp: IServiceProvider = CoCreateInstance(&CLSID_IMMERSIVE_SHELL, None, CLSCTX_ALL).ok()?;
    let mut p: *mut c_void = std::ptr::null_mut();
    let hr = (sp.vtable().QueryService)(sp.as_raw(), &IID_VIEW_COLLECTION, &IID_VIEW_COLLECTION, &mut p);
    (hr.is_ok() && !p.is_null()).then(|| IUnknown::from_raw(p))
}

/// Method `i` of the COM object `obj`.
unsafe fn method<F: Copy>(obj: *mut c_void, i: usize) -> F {
    let vtbl = *(obj as *const *const usize);
    std::mem::transmute_copy(&*vtbl.add(i))
}

/// Cloak (or uncloak) `w` through the shell. False when the shell has no view of it (yet: it
/// makes one a few ms after the window shows) or the call failed.
pub fn set(w: Win, cloak: bool) -> bool {
    type ViewForHwnd = unsafe extern "system" fn(*mut c_void, HWND, *mut *mut c_void) -> HRESULT;
    type SetCloak = unsafe extern "system" fn(*mut c_void, u32, i32) -> HRESULT;
    let Some(views) = views() else {
        return false;
    };
    unsafe {
        let mut view: *mut c_void = std::ptr::null_mut();
        let hr = method::<ViewForHwnd>(views.as_raw(), GET_VIEW_FOR_HWND)(views.as_raw(), w.hwnd(), &mut view);
        if hr.is_err() || view.is_null() {
            // Explorer restarted (or worse): ask for a new collection next time.
            if hr != TYPE_E_ELEMENTNOTFOUND {
                VIEWS.with(|cell| cell.borrow_mut().take());
            }
            return false;
        }
        let view = IUnknown::from_raw(view);
        // (Cloak type 1, the default one; flags 2: cloaked, 0: shown.)
        let hr = method::<SetCloak>(view.as_raw(), SET_CLOAK)(view.as_raw(), 1, if cloak { 2 } else { 0 });
        if hr.is_err() {
            tracing::debug!("shell cloak {cloak} of {w:?}: {hr:?}");
        }
        hr.is_ok()
    }
}
