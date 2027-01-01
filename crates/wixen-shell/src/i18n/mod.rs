//! The texts Wixen-Shell shows, in the language of Windows (English, or French when Windows is
//! in French), or the one forced by `wixen:language`.
//!
//! Every language fills the whole [`Texts`] table, so a missing translation does not compile.
//! The log and the configuration diagnostics stay in English.

mod en;
mod fr;

use std::sync::atomic::{AtomicU8, Ordering};

use wixen_core::config::{DockSide, DockVisible, Language};
use wixen_core::wm::NoticeKind;

const ENGLISH: u8 = 0;
const FRENCH: u8 = 1;

static CURRENT: AtomicU8 = AtomicU8::new(ENGLISH);

/// The texts of the current language.
pub fn tr() -> &'static Texts {
    match CURRENT.load(Ordering::Relaxed) {
        FRENCH => &fr::TEXTS,
        _ => &en::TEXTS,
    }
}

/// Use `language`; `Auto` follows the display language of Windows.
pub fn set_language(language: Language) {
    let french = match language {
        Language::English => false,
        Language::French => true,
        Language::Auto => windows_is_french(),
    };
    CURRENT.store(if french { FRENCH } else { ENGLISH }, Ordering::Relaxed);
}

/// The changelog (`CHANGELOG.md`) in the current language.
pub fn changelog() -> &'static str {
    changelog_in(CURRENT.load(Ordering::Relaxed) == FRENCH)
}

/// The changelog's file name in the current language (in the repository).
pub fn changelog_file() -> &'static str {
    if CURRENT.load(Ordering::Relaxed) == FRENCH {
        "docs/fr/CHANGELOG.md"
    } else {
        "CHANGELOG.md"
    }
}

pub(crate) fn changelog_in(french: bool) -> &'static str {
    if french {
        include_str!("../../../../docs/fr/CHANGELOG.md")
    } else {
        include_str!("../../../../CHANGELOG.md")
    }
}

pub(crate) fn windows_is_french() -> bool {
    const LANG_FRENCH: u16 = 0x0C;
    // SAFETY: no arguments, returns a language id.
    let lang_id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    // The primary language is in the low 10 bits of a LANGID.
    lang_id & 0x3FF == LANG_FRENCH
}

/// "+10.9 W" from mW.
fn watts(mw: i32) -> String {
    let sign = match mw {
        50.. => "+",
        ..=-50 => "\u{2212}",
        _ => "",
    };
    format!("{sign}{:.1} W", mw.unsigned_abs() as f64 / 1000.0)
}

/// Every text of the user interface. Texts with values are functions.
pub struct Texts {
    /// A key bind's action in words (the launcher's list of shortcuts).
    pub action: fn(&wixen_core::actions::Action) -> String,
    // ── Notifications ──
    pub already_running: &'static str,
    pub needs_administrator: &'static str,
    pub config_errors: fn(usize) -> String,
    pub more_errors: fn(usize) -> String,
    pub config_reloaded: &'static str,
    pub taskbar_on_top: &'static [&'static str],
    pub classic_paused: &'static str,
    pub active_again: &'static str,
    pub autostart_on: &'static str,
    pub autostart_off: &'static str,
    /// (error)
    pub autostart_failed: fn(&str) -> String,
    /// (monitors, added, removed)
    pub monitors_changed: fn(usize, usize, usize) -> String,
    /// What was done with a window for lack of room (its application, its workspace's number).
    pub room: fn(NoticeKind, &str, usize) -> String,

    // ── Tray menu (also launcher commands) ──
    pub reload_config: &'static str,
    pub open_config: &'static str,
    pub open_log: &'static str,
    pub classic_windows: &'static str,
    pub start_with_windows: &'static str,
    pub quit: &'static str,
    pub whats_new: &'static str,
    pub check_updates: &'static str,

    // ── What's new window ──
    /// Its title, for a version.
    pub whats_new_title: fn(&str) -> String,
    pub close: &'static str,
    pub replace_config: &'static str,
    /// A bar menu's folder (`folder =`) with no file, or not found.
    pub folder_empty: &'static str,
    pub folder_missing: &'static str,
    pub update_config: &'static str,
    /// Under the notes when both are offered: what each does.
    pub config_choice: &'static str,

    // ── Updates ──
    /// (version)
    pub update_title: fn(&str) -> String,
    pub install: &'static str,
    pub later: &'static str,
    /// (version)
    pub update_downloading: fn(&str) -> String,
    /// (error)
    pub update_failed: fn(&str) -> String,
    /// (version) A check asked from the tray menu found nothing newer.
    pub up_to_date: fn(&str) -> String,
    /// (error) A check asked from the tray menu could not be made.
    pub check_failed: fn(&str) -> String,
    /// (the copy of the former configuration)
    pub config_replaced: fn(&str) -> String,
    /// (error)
    pub config_not_replaced: fn(&str) -> String,
    /// (the copy of the former configuration, the conflicts)
    pub config_updated: fn(&str, usize) -> String,
    /// (error)
    pub config_not_updated: fn(&str) -> String,
    /// Comment above the default's lines in a merge conflict, which follow commented out (version).
    pub conflict_default: fn(&str) -> String,
    /// Comment in a merge conflict where the default removed the lines above (version).
    pub conflict_removed: fn(&str) -> String,

    // ── Welcome window ──
    /// The tray menu item, also the window's title when opened from it.
    pub about: &'static str,
    pub about_title: &'static str,
    pub welcome_title: &'static str,
    /// What Wixen-Shell is, in one line.
    pub welcome_intro: &'static str,
    /// Tiling, shell, fluidity (Markdown).
    pub welcome_points: [&'static str; 3],
    /// What quitting does.
    pub welcome_restore: &'static str,
    pub welcome_keys: &'static str,
    /// What the essential key binds do, in the order of `release::ESSENTIALS`.
    pub essentials: [&'static str; 10],
    /// "Win+arrows".
    pub arrows: &'static str,
    /// (keys, what they do)
    pub key_line: fn(&str, &str) -> String,
    pub welcome_config_heading: &'static str,
    /// (configuration file)
    pub welcome_config: fn(&str) -> String,
    /// (version) The last line: version, licence, repository.
    pub about_footer: fn(&str) -> String,
    pub lets_go: &'static str,

    // ── Layout guide (`ui::guide`) ──
    /// The tray menu item, and the welcome's button.
    pub guide: &'static str,
    pub guide_title: &'static str,
    /// Its rows, and the options of each.
    pub guide_rows: [&'static str; 5],
    pub guide_options: [&'static [&'static str]; 5],
    /// The dock always visible, with one monitor.
    pub guide_yes: &'static str,
    /// Why the dock's length, or its applications by monitor, cannot be chosen.
    pub guide_attached: &'static str,
    pub guide_one_dock: &'static str,
    /// Under the picture: when the dock shows (several monitors).
    pub guide_caption: fn(DockSide, DockVisible, bool) -> String,
    pub apply: &'static str,

    // ── Launcher: Wixen-Shell commands ──
    pub toggle_floating: &'static str,
    pub fullscreen: &'static str,
    pub focus: &'static str,
    pub toggle_split: &'static str,
    pub close_window: &'static str,
    pub new_workspace: &'static str,
    pub previous_workspace: &'static str,
    pub workspace_overview: &'static str,

    // ── Launcher: system actions (title, subtitle) ──
    pub lock: (&'static str, &'static str),
    pub sleep: (&'static str, &'static str),
    pub restart: (&'static str, &'static str),
    pub shut_down: (&'static str, &'static str),
    pub sign_out: (&'static str, &'static str),

    // ── Launcher: items ──
    pub application: &'static str,
    pub store_application: &'static str,
    /// Subtitle of an open window: (executable, minimized).
    pub window_subtitle: fn(&str, bool) -> String,
    /// Badge of a window minimized before Wixen-Shell started.
    pub minimized: &'static str,
    pub workspace_n: fn(usize) -> String,
    /// Tooltip of the bar's `layout` module: tiled, or `focus` mode with N windows minimized.
    /// The name of a mode (`layout` module).
    pub layout: fn(wixen_core::layout::Mode) -> &'static str,
    pub layout_tip: fn(wixen_core::layout::Mode, usize) -> String,
    /// Tooltip of snapshot N's pill in the bar.
    pub snapshot_tip: fn(u8) -> String,
    /// (monitor, workspace)
    pub monitor_workspace: fn(usize, usize) -> String,
    /// An entry of the `wallpaper` module's menu; `on`: the picture is a favorite (`favorite`),
    /// the changes are paused (`pause`).
    pub wallpaper_item: fn(&wixen_core::actions::WallpaperCmd, bool) -> &'static str,
    /// Subtitle of a favorite wallpaper in the launcher.
    pub favorite_wallpaper: &'static str,
    /// Last line of the `wallpaper` module's tooltip while its changes are paused.
    pub wallpaper_paused: &'static str,
    /// The gallery: all the pictures, the favorites, those never to be shown again.
    pub wallpaper_filters: [&'static str; 3],
    /// The line of that module's menu with the pictures downloaded ahead.
    pub wallpaper_upcoming: &'static str,
    /// Under that module, for a moment: why the picture asked for did not come.
    pub wallpaper_offline: &'static str,
    pub wallpaper_none: &'static str,
    pub wikipedia: &'static str,
    pub wikipedia_search_url: &'static str,
    /// (query, site)
    pub search_on: fn(&str, &str) -> String,
    pub run_quoted: fn(&str) -> String,
    pub open_target: fn(&str) -> String,
    pub folder: &'static str,
    pub file: &'static str,
    pub type_calculation: &'static str,
    pub calculation_help: &'static str,
    pub incomplete_expression: &'static str,
    pub calculation_subtitle: &'static str,
    pub type_command: &'static str,
    pub command_help: &'static str,
    pub command_subtitle: &'static str,
    pub dispatcher_subtitle: &'static str,
    pub type_web_search: &'static str,
    pub web_search_help: &'static str,

    // ── Launcher: window ──
    pub search_placeholder: &'static str,
    pub press_enter_to_confirm: &'static str,
    pub results: fn(usize) -> String,
    pub to_workspace: fn(usize) -> String,
    pub to_new_workspace: &'static str,
    /// The modes a prefix selects, in the order of `items::MODES`: (name, what it is for).
    pub modes: [(&'static str, &'static str); 10],
    /// Chip of the `?` prefix alone, which lists them.
    pub mode_list: &'static str,
    /// Footer, next to `?`.
    pub all_modes: &'static str,

    // ── Screen sharing ──
    /// The launcher's entry (title, subtitle).
    pub share_screen: (&'static str, &'static str),
    /// (IP address) typed after `&`.
    pub share_with: fn(&str) -> String,
    /// (name)
    pub share_stop: fn(&str) -> String,
    /// No other Wixen-Shell heard of (title, subtitle).
    pub no_peers: (&'static str, &'static str),
    /// Banners. (name)
    pub share_asking: fn(&str) -> String,
    pub share_started: fn(&str) -> String,
    pub share_refused: fn(&str) -> String,
    pub share_ended: fn(&str) -> String,
    /// (name, error)
    pub share_failed: fn(&str, &str) -> String,
    pub share_view_ended: fn(&str) -> String,
    /// The request: title, then text (name, computer, IP address) and its buttons.
    pub share_request_title: &'static str,
    pub share_request: fn(&str, &str, &str) -> String,
    pub accept: &'static str,
    pub decline: &'static str,
    /// The viewer window. (name)
    pub share_window_title: fn(&str) -> String,
    /// The `*` prefix without any favorite wallpaper: how to add one.
    pub no_favorite_wallpaper: (&'static str, &'static str),
    /// Starring one more application while the dock already holds 10.
    pub dock_full: &'static str,
    /// The right-click menu of a dock icon.
    pub dock_new_window: &'static str,
    pub dock_close_windows: &'static str,
    pub dock_reveal: &'static str,
    pub dock_unpin: &'static str,
    pub dock_pin: &'static str,
    /// Attach a window (its title) that names another application to a pin.
    pub dock_attach: fn(&str) -> String,
    pub dock_detach: &'static str,
    /// Under the icon of a minimized window, in the windows shown above a dock icon.
    pub peek_minimized: &'static str,
    /// Footer: what Enter does with the selected result.
    pub enter: &'static str,
    pub enter_open: &'static str,
    pub enter_show: &'static str,
    pub enter_run: &'static str,
    pub enter_copy: &'static str,
    pub enter_choose: &'static str,
    /// Footer: the other keys (key, what it does).
    pub key_admin: (&'static str, &'static str),
    pub key_new_workspace: (&'static str, &'static str),
    pub key_workspace: (&'static str, &'static str),
    pub key_reveal: (&'static str, &'static str),

    // ── Overview ──
    pub new_workspace_short: &'static str,
    pub empty: &'static str,
    pub windows_count: fn(usize) -> String,
    pub overview_help: &'static str,

    // ── Bar panels ──
    /// The windows panel: after the number of the workspace shown, then the menu of a window.
    pub workspace_shown: &'static str,
    pub send_to_workspace: fn(usize) -> String,
    pub send_to_new_workspace: &'static str,
    pub float_window: &'static str,
    pub tile_window: &'static str,
    pub pin_window: &'static str,
    pub unpin_window: &'static str,
    pub network: &'static str,
    pub not_connected: &'static str,
    pub no_network_connection: &'static str,
    pub internet_access: &'static str,
    pub no_internet_access: &'static str,
    pub connected: &'static str,
    pub vpn_connected: &'static str,
    pub wifi_networks: &'static str,
    pub network_settings: &'static str,
    pub sound: &'static str,
    pub output: &'static str,
    pub volume_mixer: &'static str,
    pub sound_settings: &'static str,
    pub audio_device: &'static str,
    pub administrator: &'static str,
    pub standard_user: &'static str,

    // ── Bar: power ──
    pub power: &'static str,
    /// Where the battery is going, in a few words, with the time left (its percentage shows before).
    pub battery_status: fn(&crate::sys::power::Battery) -> String,
    /// Into (or out of) the battery, from mW.
    pub watts: fn(i32) -> String,
    /// Tooltip of the `power` module while the wheel changes the brightness.
    pub brightness_tip: fn(u8) -> String,
    /// Title of the modes: the ones used plugged in, or on battery.
    pub power_mode: fn(bool) -> String,
    /// In the order of `power::Mode::ALL`.
    pub power_modes: [&'static str; 3],
    pub keep_screen_on: &'static str,
    /// Last line of the `power` module's tooltip meanwhile.
    pub screen_kept_on: &'static str,
    pub energy_saver: &'static str,
    pub battery_health: &'static str,
    pub battery_health_value: fn(crate::sys::power::Health) -> String,
    pub power_settings: &'static str,
    pub on: &'static str,
    pub off: &'static str,

    // ── Bar: dashboard ──
    /// In the order of `dashboard::Tab::ALL`.
    pub dashboard_tabs: [&'static str; 4],
    pub week_n: fn(u32) -> String,
    /// The Nth day of the year.
    pub day_n: fn(u32) -> String,
    /// Followed by how long, on the right (`duration`).
    pub signed_in_for: &'static str,
    /// From seconds.
    pub duration: fn(u32) -> String,
    pub processor: &'static str,
    pub memory: &'static str,
    pub graphics_card: &'static str,
    pub disk: &'static str,
    pub cores: &'static str,
    pub processes: &'static str,
    pub threads: &'static str,
    pub handles: &'static str,
    pub memory_available: &'static str,
    pub memory_cached: &'static str,
    pub memory_committed: &'static str,
    /// The highest a measure was, already in words.
    pub peak: fn(&str) -> String,
    /// A number of things.
    pub count: fn(u32) -> String,
    /// A processor's speed, from GHz.
    pub gigahertz: fn(f64) -> String,
    /// From a share (0..1), with a decimal below 10 %.
    pub percent: fn(f32) -> String,
    /// From bytes, and from bytes a second.
    pub size: fn(u64) -> String,
    pub rate: fn(u64) -> String,
    /// The applications that ask the most of the computer.
    pub greediest: &'static str,
    pub received: &'static str,
    pub sent: &'static str,
    /// Followed by what was received and sent, on the right (`received_sent`).
    pub since_opened: &'static str,
    pub received_sent: fn(u64, u64) -> String,
    /// What is free on a disk and the whole of it, from bytes.
    pub disk_free: fn(u64, u64) -> String,
    /// Followed by what is read and written, on the right (`read_written`).
    pub disk_activity: &'static str,
    pub read_written: fn(u64, u64) -> String,
    /// The memory used and the whole of it, from bytes.
    pub memory_used: fn(u64, u64) -> String,
    /// Under the graphs.
    pub last_minute: &'static str,
    pub task_manager: &'static str,
}

/// "9.4" from bytes, in GB as Windows counts them.
fn gigabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1u64 << 30) as f64)
}

/// "84 MB", "9.4 GB" from bytes, as Windows counts them, in one of `units` (from KB up).
fn size(bytes: u64, units: [&str; 4]) -> String {
    let (mut value, mut unit) = (bytes as f64 / 1024.0, 0);
    while value >= 999.5 && unit < 3 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && value < 9.95);
    format!("{value:.digits$} {}", units[unit])
}

/// "0.4 %", "12 %" from a share (0..1).
fn percent(share: f32) -> String {
    let value = share * 100.0;
    let digits = usize::from(value < 9.95);
    format!("{value:.digits$} %")
}

/// `n` in groups of three digits, `between` them.
fn count(n: u32, between: char) -> String {
    let digits = n.to_string();
    let mut grouped = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(between);
        }
        grouped.push(digit);
    }
    grouped
}

#[cfg(test)]
mod tests {
    #[test]
    fn plurals() {
        let (en, fr) = (&super::en::TEXTS, &super::fr::TEXTS);
        assert_eq!((en.windows_count)(1), "1 window");
        assert_eq!((en.windows_count)(3), "3 windows");
        assert_eq!((fr.windows_count)(1), "1 fenêtre");
        assert_eq!((fr.windows_count)(3), "3 fenêtres");
        assert_eq!(
            (fr.monitors_changed)(2, 1, 0),
            "Wixen-Shell : 2 écrans (1 ajouté, 0 retiré)"
        );
        assert_eq!((en.config_errors)(2), "Wixen-Shell: 2 configuration errors");
        assert_eq!(
            (fr.room)(super::NoticeKind::NewWorkspace, "Firefox", 2),
            "Espace 2 plein : Firefox ouverte sur le nouvel espace 3"
        );
    }

    #[test]
    fn battery() {
        use crate::sys::power::{Battery, Flow, Health};
        let b = |flow, left| Battery {
            percent: 55,
            flow,
            rate: None,
            left,
            saver: false,
        };
        let (en, fr) = (&super::en::TEXTS, &super::fr::TEXTS);
        let charging = b(Flow::Charging, Some(6600));
        assert_eq!((fr.battery_status)(&charging), "En charge, pleine dans 1 h 50");
        assert_eq!((en.battery_status)(&charging), "Charging, full in 1 h 50 min");
        assert_eq!((fr.battery_status)(&b(Flow::OnBattery, Some(480))), "8 min restantes");
        assert_eq!((fr.battery_status)(&b(Flow::OnBattery, Some(10_800))), "3 h restantes");
        assert_eq!((en.battery_status)(&b(Flow::OnBattery, None)), "On battery");
        assert_eq!([(fr.watts)(10_858), (fr.watts)(-20)], ["+10,9 W", "0,0 W"]);
        assert_eq!((en.watts)(-7_240), "\u{2212}7.2 W");
        let health = |cycles| Health { percent: 88, cycles };
        assert_eq!((fr.battery_health_value)(health(126)), "88 %, 126 cycles");
        assert_eq!((en.battery_health_value)(health(0)), "88 %");
    }

    #[test]
    fn memory() {
        let (used, all) = (10_093_173_146, 16_857_772_032);
        assert_eq!((super::fr::TEXTS.memory_used)(used, all), "9,4 sur 15,7 Go");
        assert_eq!((super::en::TEXTS.memory_used)(used, all), "9.4 of 15.7 GB");
    }

    #[test]
    fn figures() {
        let (en, fr) = (&super::en::TEXTS, &super::fr::TEXTS);
        let sizes = [
            0,
            143_360,
            1_023_000,
            3_355_443,
            88_080_384,
            195_421_011_968,
            2_199_023_255_552,
        ];
        let expected = ["0 KB", "140 KB", "999 KB", "3.2 MB", "84 MB", "182 GB", "2.0 TB"];
        assert_eq!(sizes.map(en.size), expected);
        assert_eq!([(fr.size)(1_048_000), (fr.rate)(3_355_443)], ["1,0 Mo", "3,2 Mo/s"]);
        assert_eq!(
            [0.0, 0.0042, 0.0996, 0.31, 1.0].map(en.percent),
            ["0.0 %", "0.4 %", "10 %", "31 %", "100 %"]
        );
        assert_eq!((fr.percent)(0.0042), "0,4 %");
        assert_eq!(
            [7, 312, 3_120, 1_234_567].map(en.count),
            ["7", "312", "3,120", "1,234,567"]
        );
        assert_eq!((fr.count)(98_304), "98\u{202f}304");
        assert_eq!([(en.gigahertz)(1.444), (fr.gigahertz)(4.5)], ["1.44 GHz", "4,50 GHz"]);
        assert_eq!(
            (fr.disk_free)(195_421_011_968, 510_027_366_400),
            "182 Go libres sur 475 Go"
        );
    }
}
