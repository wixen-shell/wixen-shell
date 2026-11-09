//! Modifier masks, key names (Hyprland/xkb style) mapped to Windows virtual-key codes, and binds.

use crate::actions::Action;

pub const MOD_SUPER: u8 = 1;
pub const MOD_SHIFT: u8 = 2;
pub const MOD_CTRL: u8 = 4;
pub const MOD_ALT: u8 = 8;

/// Pseudo key codes for the mouse wheel (`mouse_down` / `mouse_up` in Hyprland binds).
pub const VK_WHEEL_DOWN: u32 = 0x1_0001;
pub const VK_WHEEL_UP: u32 = 0x1_0002;

/// Hyprland/evdev button codes used by `bindm = MODS, mouse:272, movewindow`.
pub const BTN_LEFT: u32 = 272;
pub const BTN_RIGHT: u32 = 273;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Move,
    Resize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseBind {
    pub mods: u8,
    pub button: u32,
    pub action: MouseAction,
}

impl MouseBind {
    /// `key` like `mouse:272`, `dispatcher` `movewindow` / `resizewindow`.
    pub fn new(mods: u8, key: &str, dispatcher: &str) -> Result<Self, String> {
        let button = key
            .trim()
            .strip_prefix("mouse:")
            .and_then(|b| b.parse().ok())
            .filter(|b| *b == BTN_LEFT || *b == BTN_RIGHT)
            .ok_or_else(|| format!("unsupported mouse button '{key}' (use mouse:272 or mouse:273)"))?;
        let action = match dispatcher.trim() {
            "movewindow" => MouseAction::Move,
            "resizewindow" => MouseAction::Resize,
            other => return Err(format!("bindm dispatcher must be movewindow or resizewindow, got '{other}'")),
        };
        Ok(Self { mods, button, action })
    }
}

/// Hyprland's default `bindm`: SUPER + left drag moves, SUPER + right drag resizes.
pub fn default_mouse_binds() -> Vec<MouseBind> {
    vec![
        MouseBind::new(MOD_SUPER, "mouse:272", "movewindow").expect("default bindm"),
        MouseBind::new(MOD_SUPER, "mouse:273", "resizewindow").expect("default bindm"),
    ]
}

/// Parse `SUPER SHIFT`, `SUPER_SHIFT`, `$mainMod CTRL` (after variable expansion).
pub fn parse_mods(s: &str) -> Result<u8, String> {
    let mut m = 0;
    for tok in s.split(|c: char| c.is_whitespace() || c == '_' || c == '+').filter(|t| !t.is_empty()) {
        m |= match tok.to_ascii_uppercase().as_str() {
            "SUPER" | "WIN" | "MOD4" | "LOGO" | "META" => MOD_SUPER,
            "SHIFT" => MOD_SHIFT,
            "CTRL" | "CONTROL" => MOD_CTRL,
            "ALT" | "MOD1" => MOD_ALT,
            other => return Err(format!("unknown modifier '{other}'")),
        };
    }
    Ok(m)
}

/// Windows virtual-key code for a key name.
pub fn vk_from_name(name: &str) -> Option<u32> {
    let n = name.trim();
    if n.len() == 1 {
        let c = n.chars().next()?.to_ascii_uppercase();
        if c.is_ascii_alphanumeric() {
            return Some(c as u32);
        }
    }
    let lower = n.to_ascii_lowercase();
    if let Some(f) = lower.strip_prefix('f') {
        if let Ok(k) = f.parse::<u32>() {
            if (1..=24).contains(&k) {
                return Some(0x70 + k - 1);
            }
        }
    }
    Some(match lower.as_str() {
        "mouse_down" => VK_WHEEL_DOWN,
        "mouse_up" => VK_WHEEL_UP,
        "return" | "enter" => 0x0D,
        "space" => 0x20,
        "tab" => 0x09,
        "escape" | "esc" => 0x1B,
        "backspace" => 0x08,
        "delete" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "prior" | "page_up" | "pageup" => 0x21,
        "next" | "page_down" | "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "print" => 0x2C,
        "minus" => 0xBD,
        "equal" | "plus" => 0xBB,
        "comma" => 0xBC,
        "period" => 0xBE,
        "slash" => 0xBF,
        "semicolon" => 0xBA,
        "grave" => 0xC0,
        "bracketleft" => 0xDB,
        "bracketright" => 0xDD,
        "backslash" => 0xDC,
        "apostrophe" => 0xDE,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bind {
    pub mods: u8,
    pub vk: u32,
    pub action: Action,
    /// `binde`: repeat while held.
    pub repeat: bool,
}

impl Bind {
    pub fn new(mods: u8, key: &str, dispatcher: &str, arg: &str) -> Result<Self, String> {
        let vk = vk_from_name(key).ok_or_else(|| format!("unknown key '{key}'"))?;
        Ok(Self { mods, vk, action: crate::actions::parse(dispatcher, arg)?, repeat: false })
    }
}

/// Hyprland's default keybinds, adapted to Windows (terminal = Windows Terminal).
pub fn default_binds() -> Vec<Bind> {
    let s = MOD_SUPER;
    let ss = MOD_SUPER | MOD_SHIFT;
    let sc = MOD_SUPER | MOD_CTRL;
    let mut v: Vec<Bind> = [
        (s, "Q", "exec", "wt.exe"),
        (s, "C", "killactive", ""),
        (s, "M", "exit", ""),
        (s, "E", "exec", "explorer.exe"),
        (s, "V", "togglefloating", ""),
        (s, "J", "togglesplit", ""),
        (s, "F", "fullscreen", "0"),
        (ss, "F", "fullscreen", "1"),
        (s, "left", "movefocus", "l"),
        (s, "right", "movefocus", "r"),
        (s, "up", "movefocus", "u"),
        (s, "down", "movefocus", "d"),
        (ss, "left", "movewindow", "l"),
        (ss, "right", "movewindow", "r"),
        (ss, "up", "movewindow", "u"),
        (ss, "down", "movewindow", "d"),
        (s, "tab", "cyclenext", ""),
        // Per-monitor workspace channel: wheel / PageDown = next, wheel up / PageUp = previous.
        (s, "mouse_down", "workspace", "m+1"),
        (s, "mouse_up", "workspace", "m-1"),
        (s, "next", "workspace", "m+1"),
        (s, "prior", "workspace", "m-1"),
        (ss, "next", "movetoworkspace", "m+1"),
        (ss, "prior", "movetoworkspace", "m-1"),
    ]
    .iter()
    .map(|(m, k, d, a)| Bind::new(*m, k, d, a).expect("default bind"))
    .collect();
    for (k, dx, dy) in [("left", -40, 0), ("right", 40, 0), ("up", 0, -40), ("down", 0, 40)] {
        let mut b = Bind::new(sc, k, "resizeactive", &format!("{dx} {dy}")).expect("default bind");
        b.repeat = true;
        v.push(b);
    }
    for i in 1..=10 {
        let key = (i % 10).to_string();
        v.push(Bind::new(s, &key, "workspace", &i.to_string()).expect("default bind"));
        v.push(Bind::new(ss, &key, "movetoworkspace", &i.to_string()).expect("default bind"));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_and_keys() {
        assert_eq!(parse_mods("SUPER SHIFT"), Ok(MOD_SUPER | MOD_SHIFT));
        assert_eq!(parse_mods("SUPER_CTRL"), Ok(MOD_SUPER | MOD_CTRL));
        assert_eq!(parse_mods(""), Ok(0));
        assert!(parse_mods("HYPER").is_err());
        assert_eq!(vk_from_name("q"), Some(0x51));
        assert_eq!(vk_from_name("1"), Some(0x31));
        assert_eq!(vk_from_name("Return"), Some(0x0D));
        assert_eq!(vk_from_name("F12"), Some(0x7B));
        assert_eq!(vk_from_name("nope"), None);
        assert_eq!(vk_from_name("mouse_down"), Some(VK_WHEEL_DOWN));
        assert_eq!(MouseBind::new(MOD_SUPER, "mouse:273", "resizewindow").unwrap().action, MouseAction::Resize);
        assert!(MouseBind::new(MOD_SUPER, "mouse:999", "movewindow").is_err());
    }

    #[test]
    fn defaults_parse() {
        let b = default_binds();
        assert!(b.len() > 30);
    }
}
