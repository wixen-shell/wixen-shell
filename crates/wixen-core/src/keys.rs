//! Modifier masks, key names mapped to Windows virtual-key codes, and binds.

use crate::actions::Action;

pub const MOD_SUPER: u8 = 1;
pub const MOD_SHIFT: u8 = 2;
pub const MOD_CTRL: u8 = 4;
pub const MOD_ALT: u8 = 8;

/// Pseudo key codes for the mouse wheel (`mouse_down` / `mouse_up` in binds).
pub const VK_WHEEL_DOWN: u32 = 0x1_0001;
pub const VK_WHEEL_UP: u32 = 0x1_0002;

/// Mouse buttons of `bindm = MODS, mouse:left, movewindow`.
pub const BTN_LEFT: u32 = 272;
pub const BTN_RIGHT: u32 = 273;

pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Move,
    Resize,
    /// Drag the workspace shown on the monitor under the cursor onto another monitor (they swap).
    MoveWorkspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseBind {
    pub mods: u8,
    pub button: u32,
    pub action: MouseAction,
}

/// `mouse:left` / `mouse:right`.
fn parse_button(key: &str) -> Result<u32, String> {
    match key.trim().to_ascii_lowercase().as_str() {
        "mouse:left" => Ok(BTN_LEFT),
        "mouse:right" => Ok(BTN_RIGHT),
        _ => Err(format!("unsupported mouse button '{key}' (mouse:left or mouse:right)")),
    }
}

impl MouseBind {
    /// `key` like `mouse:left`, `dispatcher` `movewindow` / `resizewindow` / `moveworkspace`.
    pub fn new(mods: u8, key: &str, dispatcher: &str) -> Result<Self, String> {
        let button = parse_button(key)?;
        let action = match dispatcher.trim() {
            "movewindow" => MouseAction::Move,
            "resizewindow" => MouseAction::Resize,
            "moveworkspace" => MouseAction::MoveWorkspace,
            other => {
                return Err(format!(
                    "bindm dispatcher must be movewindow, resizewindow or moveworkspace, got '{other}'"
                ))
            }
        };
        Ok(Self { mods, button, action })
    }
}

/// `bindc = MODS, mouse:left, dispatcher[, arg]`: a click (pressed and released without moving
/// more than `wixen:drag_threshold`) runs the dispatcher on the window under the cursor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClickBind {
    pub mods: u8,
    pub button: u32,
    pub action: Action,
}

impl ClickBind {
    pub fn new(mods: u8, key: &str, dispatcher: &str, arg: &str) -> Result<Self, String> {
        Ok(Self {
            mods,
            button: parse_button(key)?,
            action: crate::actions::parse(dispatcher, arg)?,
        })
    }
}

/// Parse `SUPER SHIFT`, `SUPER_SHIFT`, `$mainMod CTRL` (after variable expansion).
pub fn parse_mods(s: &str) -> Result<u8, String> {
    let mut m = 0;
    for tok in s
        .split(|c: char| c.is_whitespace() || c == '_' || c == '+')
        .filter(|t| !t.is_empty())
    {
        m |= match tok.to_ascii_uppercase().as_str() {
            "SUPER" | "WIN" => MOD_SUPER,
            "SHIFT" => MOD_SHIFT,
            "CTRL" | "CONTROL" => MOD_CTRL,
            "ALT" => MOD_ALT,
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
        "pageup" => 0x21,
        "pagedown" => 0x22,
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
        // The Win keys themselves (`bindr = SUPER, SUPER_L, ...`: Win pressed alone).
        "super_l" | "super" | "lwin" | "win" => VK_LWIN,
        "super_r" | "rwin" => VK_RWIN,
        _ => return None,
    })
}

/// "Win+Shift+V": modifiers, then the key as written (capitalized), Win alone for a Win tap.
fn keys_label(mods: u8, key: &str, vk: u32) -> String {
    let win_key = vk == VK_LWIN || vk == VK_RWIN;
    let mut parts: Vec<String> = [
        (MOD_SUPER, "Win"),
        (MOD_CTRL, "Ctrl"),
        (MOD_ALT, "Alt"),
        (MOD_SHIFT, "Shift"),
    ]
    .iter()
    .filter(|(m, name)| mods & m != 0 && !(win_key && *name == "Win"))
    .map(|(_, name)| name.to_string())
    .collect();
    let k = key.trim().to_ascii_lowercase();
    parts.push(match k.as_str() {
        _ if win_key => "Win".into(),
        "mouse_down" => "Wheel down".into(),
        "mouse_up" => "Wheel up".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        _ => {
            let mut c = k.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        }
    });
    parts.join("+")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bind {
    pub mods: u8,
    pub vk: u32,
    pub action: Action,
    /// `binde`: repeat while held.
    pub repeat: bool,
    /// `bindr`: on release. Only for the Win key, pressed and released alone.
    pub release: bool,
    /// As shown in the launcher's list of shortcuts: "Win+Shift+V", "pin".
    pub keys: String,
    pub text: String,
}

impl Bind {
    pub fn new(mods: u8, key: &str, dispatcher: &str, arg: &str) -> Result<Self, String> {
        let vk = vk_from_name(key).ok_or_else(|| format!("unknown key '{key}'"))?;
        Ok(Self {
            mods,
            vk,
            action: crate::actions::parse(dispatcher, arg)?,
            repeat: false,
            release: false,
            keys: keys_label(mods, key, vk),
            text: format!("{} {}", dispatcher.trim(), arg.trim()).trim_end().to_string(),
        })
    }

    /// A bind on the Win key itself (left and right Win count as the same key).
    pub fn is_win_tap(&self) -> bool {
        self.release && (self.vk == VK_LWIN || self.vk == VK_RWIN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_and_keys() {
        assert_eq!(parse_mods("SUPER SHIFT"), Ok(MOD_SUPER | MOD_SHIFT));
        assert_eq!(parse_mods("SUPER_CTRL"), Ok(MOD_SUPER | MOD_CTRL));
        assert_eq!(parse_mods(""), Ok(0));
        assert!(parse_mods("HYPER").is_err() && parse_mods("MOD4").is_err());
        assert_eq!(vk_from_name("next"), None);
        assert_eq!(vk_from_name("q"), Some(0x51));
        assert_eq!(vk_from_name("1"), Some(0x31));
        assert_eq!(vk_from_name("Return"), Some(0x0D));
        assert_eq!(vk_from_name("F12"), Some(0x7B));
        assert_eq!(vk_from_name("nope"), None);
        assert_eq!(vk_from_name("mouse_down"), Some(VK_WHEEL_DOWN));
        assert_eq!(vk_from_name("SUPER_L"), Some(VK_LWIN));
        assert_eq!(
            MouseBind::new(MOD_SUPER, "mouse:right", "resizewindow").unwrap().action,
            MouseAction::Resize
        );
        assert!(MouseBind::new(MOD_SUPER, "mouse:272", "movewindow").is_err());
        let c = ClickBind::new(MOD_SUPER, "mouse:right", "minimize", "").unwrap();
        assert_eq!((c.button, c.action), (BTN_RIGHT, Action::Minimize));
        assert!(ClickBind::new(MOD_SUPER, "mouse:left", "nope", "").is_err());
        let b = Bind::new(MOD_SUPER | MOD_SHIFT, "left", "movewindow", "l").unwrap();
        assert_eq!((b.keys.as_str(), b.text.as_str()), ("Win+Shift+Left", "movewindow l"));
        let b = Bind::new(MOD_SUPER, "SUPER_L", "launcher", "").unwrap();
        assert_eq!((b.keys.as_str(), b.text.as_str()), ("Win", "launcher"));
        assert_eq!(
            Bind::new(MOD_SUPER, "pagedown", "workspace", "+1").unwrap().keys,
            "Win+PgDn"
        );
    }
}
