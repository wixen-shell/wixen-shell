//! Global keybinds through a low-level keyboard hook on a dedicated high-priority thread.
//! Matched keys are swallowed; when Win was part of a bind, a mask key is injected before
//! Win is released so the Start menu does not open.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use anyhow::{anyhow, Result};
use hypr_core::actions::Action;
use hypr_core::keys::{Bind, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_SUPER};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::*;

type Sink = Box<dyn Fn(Action) + Send + Sync>;

static BINDS: Mutex<Vec<Bind>> = Mutex::new(Vec::new());
static SINK: OnceLock<Sink> = OnceLock::new();

const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const MASK_KEY: u16 = 0xE8;

thread_local! {
    /// lwin, rwin, lshift, rshift, lctrl, rctrl, lalt, ralt
    static MODS: Cell<[bool; 8]> = const { Cell::new([false; 8]) };
    static WIN_USED: Cell<bool> = const { Cell::new(false) };
    /// Keys whose key-down we swallowed (their key-up must be swallowed too).
    static HELD: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
}

pub fn set_binds(b: Vec<Bind>) {
    *BINDS.lock().unwrap() = b;
}

fn mod_index(vk: u32) -> Option<usize> {
    Some(match vk {
        0x5B => 0,
        0x5C => 1,
        0xA0 | 0x10 => 2,
        0xA1 => 3,
        0xA2 | 0x11 => 4,
        0xA3 => 5,
        0xA4 | 0x12 => 6,
        0xA5 => 7,
        _ => return None,
    })
}

fn current_mods() -> u8 {
    let m = MODS.with(|m| m.get());
    let mut out = 0;
    if m[0] || m[1] {
        out |= MOD_SUPER;
    }
    if m[2] || m[3] {
        out |= MOD_SHIFT;
    }
    if m[4] || m[5] {
        out |= MOD_CTRL;
    }
    if m[6] || m[7] {
        out |= MOD_ALT;
    }
    out
}

fn send_mask_key() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(MASK_KEY), dwFlags: flags, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(Default::default()), key(KEYEVENTF_KEYUP)], std::mem::size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wp, lp);
    }
    let kb = &*(lp.0 as *const KBDLLHOOKSTRUCT);
    if kb.flags.contains(LLKHF_INJECTED) {
        return CallNextHookEx(None, code, wp, lp);
    }
    let msg = wp.0 as u32;
    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let vk = kb.vkCode;

    if let Some(i) = mod_index(vk) {
        MODS.with(|m| {
            let mut s = m.get();
            s[i] = down;
            m.set(s);
        });
        if !down && (vk == VK_LWIN || vk == VK_RWIN) && WIN_USED.with(|w| w.replace(false)) {
            send_mask_key();
        }
        return CallNextHookEx(None, code, wp, lp);
    }

    if down {
        let mods = current_mods();
        let found = BINDS.lock().ok().and_then(|b| b.iter().find(|b| b.vk == vk && b.mods == mods).cloned());
        if let Some(b) = found {
            let repeat = HELD.with(|h| !h.borrow_mut().insert(vk));
            if !repeat || b.repeat {
                if let Some(sink) = SINK.get() {
                    sink(b.action);
                }
            }
            if mods & MOD_SUPER != 0 {
                WIN_USED.with(|w| w.set(true));
            }
            return LRESULT(1);
        }
    } else if HELD.with(|h| h.borrow_mut().remove(&vk)) {
        return LRESULT(1);
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Install the hook on its own thread. `sink` receives matched actions (keep it fast).
pub fn start(sink: impl Fn(Action) + Send + Sync + 'static) -> Result<()> {
    SINK.set(Box::new(sink)).map_err(|_| anyhow!("keyboard hook already started"))?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("hyprwin-keys".into()).spawn(move || unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let hinst = GetModuleHandleW(None).ok().map(|h| h.into());
        let res = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), hinst, 0);
        let _ = tx.send(res.is_ok());
        let Ok(h) = res else { return };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {}
        let _ = UnhookWindowsHookEx(h);
    })?;
    match rx.recv() {
        Ok(true) => Ok(()),
        _ => Err(anyhow!("SetWindowsHookExW(WH_KEYBOARD_LL) failed")),
    }
}
