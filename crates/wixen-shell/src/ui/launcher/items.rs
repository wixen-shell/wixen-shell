//! What the launcher can find: applications, files, open windows, Wixen-Shell commands, system actions,
//! custom entries, plus computed rows (calculator, web, address, path, shell command).

use wixen_core::actions::{self, Action, WallpaperCmd, WsTarget};
use wixen_core::keys::Bind;
use wixen_core::launcher::{self as core, History};

use super::{apps, files};
use crate::i18n::tr;

/// Segoe Fluent Icons glyphs.
pub mod glyph {
    pub const SEARCH: char = '\u{E721}';
    pub const APP: char = '\u{E71D}';
    pub const WINDOW: char = '\u{E7C4}';
    pub const CALC: char = '\u{E8EF}';
    pub const GLOBE: char = '\u{E774}';
    pub const SETTINGS: char = '\u{E713}';
    pub const LOCK: char = '\u{E72E}';
    pub const POWER: char = '\u{E7E8}';
    pub const RESTART: char = '\u{E72C}';
    pub const SLEEP: char = '\u{E708}';
    pub const SIGNOUT: char = '\u{F3B1}';
    pub const TERMINAL: char = '\u{E756}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const LINK: char = '\u{E71B}';
    pub const STAR: char = '\u{E734}';
    pub const STAR_FILL: char = '\u{E735}';
    pub const DOC: char = '\u{E8A5}';
    pub const KEYBOARD: char = '\u{E765}';
    pub const PHOTO: char = '\u{E91B}';
    pub const SCREEN: char = '\u{E7F4}';
    pub const PERSON: char = '\u{E77B}';
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sys {
    Lock,
    Sleep,
    Restart,
    Shutdown,
    Logoff,
}

impl Sys {
    /// Lock, sleep, restart, shut down or sign out now.
    pub fn run(self) {
        let cmd = match self {
            // SAFETY (both): plain calls, nothing to keep alive.
            Sys::Lock => {
                let _ = unsafe { windows::Win32::System::Shutdown::LockWorkStation() };
                return;
            }
            Sys::Sleep => {
                let _ = unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) };
                return;
            }
            Sys::Restart => "shutdown.exe /r /t 0",
            Sys::Shutdown => "shutdown.exe /s /t 0",
            Sys::Logoff => "shutdown.exe /l",
        };
        if let Err(e) = crate::sys::autostart::launch(cmd) {
            tracing::warn!("system: '{cmd}' failed: {e:#}");
        }
    }
}

/// What choosing an entry does.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    App {
        id: String,
        target: Option<String>,
    },
    Window(u64),
    Action(Action),
    OpenConfig,
    OpenLog,
    /// A command line, run like Win+R (`start "" <cmd>`).
    Shell(String),
    /// A URL, file or folder.
    Open(String),
    Copy(String),
    System(Sys),
    /// Text to type in the box (e.g. a prefix hint).
    Complete(String),
    /// Share the screen with the Wixen-Shell at this address (`sys::share`).
    Share(std::net::Ipv4Addr),
    StopShare,
}

#[derive(Clone, Debug, PartialEq)]
pub enum IconSrc {
    /// Shell parsing name: `shell:AppsFolder\...`, a file path...
    Shell(String),
    /// The icon of this file, drawn once a thread has loaded it.
    File(String),
    /// The thumbnail of a picture file.
    Thumb(String),
    Glyph(char),
}

#[derive(Clone, Debug)]
pub struct Item {
    /// Usage-history key.
    pub key: String,
    pub title: String,
    pub subtitle: String,
    /// Right-hand label (workspace of a window...).
    pub badge: String,
    pub icon: IconSrc,
    /// Matched characters of the title (highlighted).
    pub positions: Vec<usize>,
    pub score: i32,
    pub act: Do,
    /// Destructive: a second Enter confirms.
    pub confirm: bool,
}

impl Item {
    fn new(
        key: impl Into<String>,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        icon: IconSrc,
        act: Do,
    ) -> Item {
        Item {
            key: key.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            badge: String::new(),
            icon,
            positions: Vec::new(),
            score: 0,
            act,
            confirm: false,
        }
    }
}

/// An open window, as the launcher shows it.
#[derive(Clone, Debug)]
pub struct WinInfo {
    pub id: u64,
    pub title: String,
    pub exe_path: String,
    /// "Workspace 2", "Monitor 2 · Workspace 1"...
    pub place: String,
    pub minimized: bool,
    /// False for a window minimized before Wixen-Shell started: its badge already says so.
    pub managed: bool,
}

pub struct Ctx<'a> {
    pub windows: &'a [WinInfo],
    pub entries: &'a [(String, String)],
    pub binds: &'a [Bind],
    pub history: &'a History,
    pub now: u64,
}

fn commands() -> Vec<Item> {
    let t = tr();
    let g = IconSrc::Glyph(glyph::SETTINGS);
    let a = |key: &str, title: &str, act: Action| {
        Item::new(
            format!("cmd:{key}"),
            title,
            format!("Wixen-Shell · {key}"),
            g.clone(),
            Do::Action(act),
        )
    };
    let mut quit = a("exit", t.quit, Action::Exit);
    quit.confirm = true;
    // The wallpaper's commands, while it is turned on.
    let wallpaper = crate::sys::wallpaper::enabled().then(|| {
        use WallpaperCmd::*;
        [
            (Next, "next"),
            (Previous, "prev"),
            (Gallery, "gallery"),
            (Favorite(None), "favorite"),
            (Ban(None), "ban"),
            (Info, "info"),
            (Pause, "pause"),
            (Folder, "folder"),
        ]
        .map(|(c, arg)| {
            let act = Action::Wallpaper(c);
            Item::new(
                format!("cmd:wallpaper {arg}"),
                (t.action)(&act),
                format!("Wixen-Shell · wallpaper {arg}"),
                IconSrc::Glyph(glyph::PHOTO),
                Do::Action(act),
            )
        })
    });
    let mut v = vec![
        a("reload", t.reload_config, Action::Reload),
        Item::new(
            "cmd:config",
            t.open_config,
            "Wixen-Shell · wixen-shell.conf",
            IconSrc::Glyph(glyph::DOC),
            Do::OpenConfig,
        ),
        Item::new(
            "cmd:log",
            t.open_log,
            "Wixen-Shell · wixen-shell.log",
            IconSrc::Glyph(glyph::DOC),
            Do::OpenLog,
        ),
        a("togglefloating", t.toggle_floating, Action::ToggleFloating),
        a("fullscreen", t.fullscreen, Action::Fullscreen),
        a("focus", t.focus, Action::Focus),
        a("togglesplit", t.toggle_split, Action::ToggleSplit),
        a("killactive", t.close_window, Action::KillActive),
        a("workspace empty", t.new_workspace, Action::Workspace(WsTarget::Empty)),
        a(
            "workspace previous",
            t.previous_workspace,
            Action::Workspace(WsTarget::Previous),
        ),
        a("overview", t.workspace_overview, Action::Overview),
        a("toggleclassic", t.classic_windows, Action::ToggleClassic),
        Item::new(
            "cmd:share",
            t.share_screen.0,
            t.share_screen.1,
            IconSrc::Glyph(glyph::SCREEN),
            Do::Complete("&".into()),
        ),
        quit,
    ];
    v.extend(wallpaper.into_iter().flatten());
    if let Some((name, _)) = crate::sys::share::status() {
        v.push(Item::new(
            "cmd:stopshare",
            (t.share_stop)(&name),
            "Wixen-Shell",
            IconSrc::Glyph(glyph::SCREEN),
            Do::StopShare,
        ));
    }
    v
}

/// The favorite wallpapers, as their picture: choosing one shows it.
fn wallpaper_items() -> Vec<Item> {
    crate::sys::wallpaper::favorites()
        .into_iter()
        .map(|p| {
            let sub = match p.place.as_str() {
                "" => tr().favorite_wallpaper.to_string(),
                place => format!("{} · {place}", tr().favorite_wallpaper),
            };
            Item::new(
                format!("wallpaper:{}", p.id),
                p.title.clone(),
                sub,
                IconSrc::Thumb(p.path().display().to_string()),
                Do::Action(Action::Wallpaper(WallpaperCmd::Show(p.id))),
            )
        })
        .collect()
}

fn system() -> Vec<Item> {
    let t = tr();
    let s = |key: &str, (title, sub): (&str, &str), g: char, sys: Sys, confirm: bool| {
        let mut it = Item::new(format!("sys:{key}"), title, sub, IconSrc::Glyph(g), Do::System(sys));
        it.confirm = confirm;
        it
    };
    vec![
        s("lock", t.lock, glyph::LOCK, Sys::Lock, false),
        s("sleep", t.sleep, glyph::SLEEP, Sys::Sleep, false),
        s("restart", t.restart, glyph::RESTART, Sys::Restart, true),
        s("shutdown", t.shut_down, glyph::POWER, Sys::Shutdown, true),
        s("logoff", t.sign_out, glyph::SIGNOUT, Sys::Logoff, true),
    ]
}

fn app_items() -> Vec<Item> {
    apps::apps()
        .into_iter()
        .map(|a| {
            let sub = match &a.target {
                Some(t) => t.clone(),
                None if a.id.contains('!') => tr().store_application.to_string(),
                None => tr().application.to_string(),
            };
            let icon = IconSrc::Shell(apps::parsing_name(&a.id));
            Item::new(
                format!("app:{}", a.id),
                a.name,
                sub,
                icon,
                Do::App {
                    id: a.id,
                    target: a.target,
                },
            )
        })
        .collect()
}

fn window_items(ws: &[WinInfo]) -> Vec<Item> {
    ws.iter()
        .map(|w| {
            let exe = w.exe_path.rsplit('\\').next().unwrap_or("").to_string();
            let icon = if w.exe_path.is_empty() {
                IconSrc::Glyph(glyph::WINDOW)
            } else {
                IconSrc::Shell(w.exe_path.clone())
            };
            // (Windows minimized before Wixen-Shell started already say so in their badge.)
            let sub = (tr().window_subtitle)(&exe, w.minimized && w.managed);
            let mut it = Item::new(
                format!("win:{}", exe.to_lowercase()),
                w.title.clone(),
                sub,
                icon,
                Do::Window(w.id),
            );
            it.badge = w.place.clone();
            it
        })
        .collect()
}

/// The files that match `q`, `most` of them, best first; `weight`: see [`rank`].
fn file_items(q: &str, most: usize, shortcuts: bool, weight: i32) -> Vec<Item> {
    // (Their folder from the user's on: the end of a long one is what tells them apart.)
    let home = expand_path("~\\");
    files::search(q, most, shortcuts)
        .into_iter()
        .map(|(f, m)| {
            let folder = f.folder().strip_prefix(&home).unwrap_or(f.folder());
            let mut it = Item::new(
                format!("file:{}", f.path),
                f.name(),
                folder,
                f.icon(),
                Do::Open(f.path.clone()),
            );
            (it.positions, it.score) = (m.positions, m.score + weight);
            it
        })
        .collect()
}

/// The key binds, in the configuration's order: what they do in words, the bind's own text below
/// and its keys as badge. Enter runs one (a `launcher` one types its text).
fn bind_items(binds: &[Bind]) -> Vec<Item> {
    binds
        .iter()
        .map(|b| {
            let act = match &b.action {
                Action::Launcher(text) => Do::Complete(text.clone()),
                a => Do::Action(a.clone()),
            };
            let mut it = Item::new(
                "",
                (tr().action)(&b.action),
                b.text.clone(),
                IconSrc::Glyph(glyph::KEYBOARD),
                act,
            );
            it.badge = b.keys.clone();
            it
        })
        .collect()
}

fn custom_items(entries: &[(String, String)]) -> Vec<Item> {
    entries
        .iter()
        .map(|(name, cmd)| {
            Item::new(
                format!("custom:{name}"),
                name.clone(),
                cmd.clone(),
                IconSrc::Glyph(glyph::STAR),
                Do::Shell(cmd.clone()),
            )
        })
        .collect()
}

/// Rank `items` against `q`: fuzzy score on the title (and `alt` text with a small penalty),
/// usage history, and a per-kind weight.
fn rank(items: Vec<Item>, q: &str, ctx: &Ctx, weight: impl Fn(&Item) -> i32) -> Vec<Item> {
    items
        .into_iter()
        .filter_map(|mut it| {
            let on_title = core::fuzzy(q, &it.title);
            let on_sub = if matches!(it.act, Do::Action(_) | Do::Window(_)) {
                core::fuzzy(q, &it.subtitle).map(|m| m.score - 8)
            } else {
                None
            };
            let best = match (&on_title, on_sub) {
                (Some(m), Some(s)) if s > m.score => s,
                (Some(m), _) => m.score,
                (None, Some(s)) => s,
                (None, None) => return None,
            };
            it.positions = on_title.map(|m| m.positions).unwrap_or_default();
            it.score = best + ctx.history.bonus(&it.key, ctx.now) + weight(&it);
            Some(it)
        })
        .collect()
}

fn sort(items: &mut [Item]) {
    items.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.len().cmp(&b.title.len())));
}

fn web(engine: &str, q: &str) -> Option<(String, String)> {
    let (name, url) = match engine {
        "g" | "google" => ("Google", "https://www.google.com/search?q="),
        "yt" => ("YouTube", "https://www.youtube.com/results?search_query="),
        "w" | "wiki" => (tr().wikipedia, tr().wikipedia_search_url),
        "gh" => ("GitHub", "https://github.com/search?q="),
        "ddg" => ("DuckDuckGo", "https://duckduckgo.com/?q="),
        "maps" => ("Google Maps", "https://www.google.com/maps/search/"),
        _ => return None,
    };
    Some((name.to_string(), format!("{url}{}", core::url_encode(q))))
}

fn web_item(name: &str, url: String, q: &str) -> Item {
    Item::new(
        format!("web:{name}"),
        (tr().search_on)(q, name),
        url.clone(),
        IconSrc::Glyph(glyph::GLOBE),
        Do::Open(url),
    )
}

/// Expand `%VAR%` and a leading `~`.
pub fn expand_path(s: &str) -> String {
    let mut s = s.trim().trim_matches('"').to_string();
    if let Some(rest) = s.strip_prefix('~') {
        s = format!("{}{rest}", std::env::var("USERPROFILE").unwrap_or_default());
    }
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(a) = rest.find('%') {
        let after = &rest[a + 1..];
        match after.find('%') {
            Some(b) => {
                let name = &after[..b];
                out.push_str(&rest[..a]);
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => out.push_str(&rest[a..a + b + 2]),
                }
                rest = &after[b + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

fn looks_like_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || s.starts_with("\\\\")
        || s.starts_with('%')
        || s.starts_with('~')
}

/// A network path: UNC, or a drive mapped to a share (asking Windows the drive type does not
/// reach the server).
fn is_remote(p: &str) -> bool {
    const DRIVE_REMOTE: u32 = 4;
    let b = p.as_bytes();
    if p.starts_with("\\\\") {
        return true;
    }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let root = crate::sys::win32::wide(&format!("{}:\\", b[0] as char));
        return unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) }
            == DRIVE_REMOTE;
    }
    false
}

/// The prefixes and their icons, as `?` lists them (their names: `Texts::modes`).
const MODES: [(char, char); 10] = [
    ('?', glyph::GLOBE),
    ('/', glyph::FOLDER),
    ('@', glyph::WINDOW),
    ('=', glyph::CALC),
    ('>', glyph::TERMINAL),
    ('!', glyph::POWER),
    ('#', glyph::KEYBOARD),
    ('*', glyph::PHOTO),
    ('&', glyph::SCREEN),
    (':', glyph::SETTINGS),
];

/// The mode a prefix selects, shown as a chip next to the input.
pub fn mode_label(input: &str) -> Option<&'static str> {
    if input == "?" {
        return Some(tr().mode_list);
    }
    let prefix = input.chars().next().filter(|c| *c != '/' || files::enabled())?;
    let i = MODES.iter().position(|(p, _)| *p == prefix)?;
    Some(tr().modes[i].0)
}

/// `?` alone: every mode, with its prefix. Enter types it.
fn mode_items() -> Vec<Item> {
    MODES
        .iter()
        .zip(tr().modes)
        .filter(|((prefix, _), _)| match prefix {
            '/' => files::enabled(),
            '*' => crate::sys::wallpaper::enabled(),
            _ => true,
        })
        .map(|(&(prefix, icon), (name, what))| {
            // (A space after `?`, which alone is this list.)
            let text = if prefix == '?' { "? ".into() } else { prefix.to_string() };
            let mut it = Item::new("", name, what, IconSrc::Glyph(icon), Do::Complete(text));
            it.badge = prefix.to_string();
            it
        })
        .collect()
}

/// The keys that do something with a result, for the footer: (key, what it does).
pub fn key_hints(act: &Do) -> Vec<(&'static str, &'static str)> {
    let t = tr();
    let (enter, admin, workspace, reveal) = match act {
        Do::App { target, .. } => (t.enter_open, true, true, target.is_some()),
        // (An address has no folder.)
        Do::Open(target) => (t.enter_open, false, true, std::path::Path::new(target).is_absolute()),
        Do::Window(_) => (t.enter_show, false, true, false),
        Do::Shell(_) => (t.enter_run, true, true, false),
        Do::OpenConfig | Do::OpenLog => (t.enter_open, false, false, false),
        Do::Action(_) | Do::System(_) => (t.enter_run, false, false, false),
        Do::Copy(_) => (t.enter_copy, false, false, false),
        Do::Complete(_) | Do::Share(_) | Do::StopShare => (t.enter_choose, false, false, false),
    };
    let others = [
        (admin, t.key_admin),
        (reveal, t.key_reveal),
        (workspace, t.key_new_workspace),
        (workspace, t.key_workspace),
    ];
    let others = others.into_iter().filter(|(does, _)| *does).map(|(_, hint)| hint);
    std::iter::once((t.enter, enter)).chain(others).collect()
}

/// Everything matching `input`, best first.
pub fn search(input: &str, ctx: &Ctx) -> Vec<Item> {
    let t = tr();
    let trimmed = input.trim_start();
    let first = trimmed.chars().next();
    let rest = trimmed.get(first.map_or(0, char::len_utf8)..).unwrap_or("").trim();
    match first {
        Some('=') => {
            let mut v = Vec::new();
            if rest.is_empty() {
                v.push(Item::new(
                    "",
                    t.type_calculation,
                    t.calculation_help,
                    IconSrc::Glyph(glyph::CALC),
                    Do::Complete("=".into()),
                ));
            } else if let Some(r) = core::calc(rest) {
                v.push(calc_item(r));
            } else {
                v.push(Item::new(
                    "",
                    "…",
                    t.incomplete_expression,
                    IconSrc::Glyph(glyph::CALC),
                    Do::Complete(input.into()),
                ));
            }
            v
        }
        Some('>') => {
            if rest.is_empty() {
                return vec![Item::new(
                    "",
                    t.type_command,
                    t.command_help,
                    IconSrc::Glyph(glyph::TERMINAL),
                    Do::Complete(">".into()),
                )];
            }
            vec![Item::new(
                format!("shell:{rest}"),
                (t.run_quoted)(rest),
                t.command_subtitle,
                IconSrc::Glyph(glyph::TERMINAL),
                Do::Shell(rest.to_string()),
            )]
        }
        Some(':') => {
            let mut v = Vec::new();
            if let Some((d, a)) = rest.split_once(' ').or(Some((rest, ""))) {
                if let Ok(act) = actions::parse(d, a) {
                    if !matches!(act, Action::Launcher(_)) {
                        let mut it = Item::new(
                            format!("dispatch:{rest}"),
                            (t.run_quoted)(rest),
                            t.dispatcher_subtitle,
                            IconSrc::Glyph(glyph::SETTINGS),
                            Do::Action(act),
                        );
                        it.score = 1000;
                        v.push(it);
                    }
                }
            }
            let mut cmds = if rest.is_empty() {
                commands()
            } else {
                rank(commands(), rest, ctx, |_| 0)
            };
            sort(&mut cmds);
            v.extend(cmds);
            v
        }
        Some('!') => {
            let mut v = if rest.is_empty() {
                system()
            } else {
                rank(system(), rest, ctx, |_| 0)
            };
            sort(&mut v);
            v
        }
        Some('@') => {
            let mut v = if rest.is_empty() {
                window_items(ctx.windows)
            } else {
                rank(window_items(ctx.windows), rest, ctx, |_| 0)
            };
            if !rest.is_empty() {
                sort(&mut v);
            }
            v
        }
        Some('&') => share_items(rest, ctx),
        Some('#') => {
            let mut v = if rest.is_empty() {
                bind_items(ctx.binds)
            } else {
                rank(bind_items(ctx.binds), rest, ctx, |_| 0)
            };
            if !rest.is_empty() {
                sort(&mut v);
            }
            v
        }
        // The files, or those written last.
        Some('/') if files::enabled() => file_items(rest, 100, true, 0),
        // The favorite wallpapers, newest first.
        Some('*') => {
            let mut v = wallpaper_items();
            if v.is_empty() {
                let (title, sub) = t.no_favorite_wallpaper;
                return vec![Item::new(
                    "",
                    title,
                    sub,
                    IconSrc::Glyph(glyph::PHOTO),
                    Do::Complete("*".into()),
                )];
            }
            if rest.is_empty() {
                v.reverse();
            } else {
                v = rank(v, rest, ctx, |_| 0);
                sort(&mut v);
            }
            v
        }
        Some('?') if trimmed == "?" => mode_items(),
        Some('?') => {
            if rest.is_empty() {
                return vec![Item::new(
                    "",
                    t.type_web_search,
                    t.web_search_help,
                    IconSrc::Glyph(glyph::GLOBE),
                    Do::Complete("? ".into()),
                )];
            }
            let (name, url) = web("g", rest).unwrap();
            vec![web_item(&name, url, rest)]
        }
        None => empty_view(ctx),
        Some(_) => everything(trimmed, ctx),
    }
}

/// `&`: the share to stop, then the other Wixen-Shells to share the screen with (or the
/// address typed).
fn share_items(rest: &str, ctx: &Ctx) -> Vec<Item> {
    let t = tr();
    let screen = IconSrc::Glyph(glyph::SCREEN);
    let mut v = Vec::new();
    if let Some((name, _)) = crate::sys::share::status() {
        v.push(Item::new("", (t.share_stop)(&name), "", screen.clone(), Do::StopShare));
    }
    if let Ok(ip) = rest.parse::<std::net::Ipv4Addr>() {
        v.push(Item::new("", (t.share_with)(rest), "", screen, Do::Share(ip)));
        return v;
    }
    let peers: Vec<Item> = crate::sys::share::peers()
        .into_iter()
        .map(|p| {
            let sub = format!("{} · {}", p.pc, p.ip);
            Item::new(
                format!("share:{}", p.name),
                p.name,
                sub,
                IconSrc::Glyph(glyph::PERSON),
                Do::Share(p.ip),
            )
        })
        .collect();
    if peers.is_empty() && v.is_empty() {
        let (title, sub) = t.no_peers;
        return vec![Item::new("", title, sub, screen, Do::Complete("&".into()))];
    }
    if rest.is_empty() {
        v.extend(peers);
    } else {
        let mut found = rank(peers, rest, ctx, |_| 0);
        sort(&mut found);
        v.extend(found);
    }
    v
}

fn calc_item(r: f64) -> Item {
    let shown = core::format_number(r);
    Item::new(
        "",
        format!("= {shown}"),
        tr().calculation_subtitle,
        IconSrc::Glyph(glyph::CALC),
        Do::Copy(core::format_plain(r)),
    )
}

/// No text yet: most used applications (not commands; open windows only with the `@` prefix).
fn empty_view(ctx: &Ctx) -> Vec<Item> {
    let all = app_items();
    let mut out: Vec<Item> = Vec::new();
    for key in ctx.history.top(ctx.now).into_iter().take(6) {
        if let Some(it) = all.iter().find(|i| i.key == key) {
            out.push(it.clone());
        }
    }
    out
}

fn everything(q: &str, ctx: &Ctx) -> Vec<Item> {
    let mut top = Vec::new();
    // "g rust", "yt lofi"...
    if let Some((kw, rest)) = q.split_once(' ') {
        if let Some((name, url)) = web(&kw.to_lowercase(), rest.trim()).filter(|_| !rest.trim().is_empty()) {
            top.push(web_item(&name, url, rest.trim()));
        }
    }
    if core::looks_like_math(q) {
        if let Some(r) = core::calc(q) {
            top.push(calc_item(r));
        }
    }
    let address = core::looks_like_url(q);
    if address {
        let url = if q.contains("://") {
            q.to_string()
        } else {
            format!("https://{q}")
        };
        top.push(Item::new(
            format!("url:{q}"),
            (tr().open_target)(q),
            url.clone(),
            IconSrc::Glyph(glyph::LINK),
            Do::Open(url),
        ));
    }
    if looks_like_path(q) {
        let p = expand_path(q);
        let path = std::path::Path::new(&p);
        // A network path is never touched while typing (this runs on the main thread): an
        // offline server blocks for seconds. Offered as is, folder unless it has an extension.
        let remote = is_remote(&p);
        let found = if remote {
            Some(path.extension().is_none())
        } else {
            path.exists().then(|| path.is_dir())
        };
        if let Some(dir) = found {
            let icon = match (dir, remote) {
                (true, _) => IconSrc::Glyph(glyph::FOLDER),
                (false, true) => IconSrc::Glyph(glyph::DOC),
                (false, false) => IconSrc::Shell(p.clone()),
            };
            top.push(Item::new(
                format!("path:{p}"),
                (tr().open_target)(&p),
                if dir { tr().folder } else { tr().file },
                icon,
                Do::Open(p),
            ));
        }
    }
    let mut v = rank(app_items(), q, ctx, |_| 6);
    v.extend(rank(custom_items(ctx.entries), q, ctx, |_| 8));
    v.extend(rank(commands(), q, ctx, |_| -4));
    v.extend(rank(system(), q, ctx, |_| -4));
    // A few files, once there is enough to tell them apart. One with that very name (slides.pptx) goes
    // before the address it looks like.
    if (top.is_empty() || address) && q.chars().count() >= 3 {
        let named = |f: &Item| address && f.title.eq_ignore_ascii_case(q);
        let (same, others): (Vec<_>, Vec<_>) = file_items(q, 3, false, -4).into_iter().partition(named);
        top.splice(0..0, same);
        v.extend(others);
    }
    // Short queries match almost anything: keep the good ones.
    let floor = if q.chars().count() <= 2 { 8 } else { -20 };
    v.retain(|i| i.score >= floor);
    sort(&mut v);
    top.extend(v);
    if !q.is_empty() && !address {
        let (name, url) = web("g", q).unwrap();
        top.push(web_item(&name, url, q));
    }
    top
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_expand() {
        std::env::set_var("WIXEN_TEST_DIR", "C:\\x");
        assert_eq!(expand_path("%WIXEN_TEST_DIR%\\y"), "C:\\x\\y");
        assert_eq!(expand_path("%NOPE_NOT_SET%\\y"), "%NOPE_NOT_SET%\\y");
        assert!(looks_like_path("C:\\Users"));
        assert!(!looks_like_path("code"));
    }

    #[test]
    fn favorite_wallpapers_prefix() {
        let h = History::default();
        let ctx = Ctx {
            windows: &[],
            entries: &[],
            binds: &[],
            history: &h,
            now: 0,
        };
        let pic = |id: &str, title: &str| crate::sys::wallpaper::Picture {
            id: id.into(),
            title: title.into(),
            place: "Islande".into(),
            favorite: true,
            ..Default::default()
        };
        crate::sys::wallpaper::set_test_favorites(vec![pic("1", "Soleil couchant"), pic("2", "Un temple")]);
        let show = |id: &str| Do::Action(Action::Wallpaper(WallpaperCmd::Show(id.into())));
        // Newest first; by title (or place) with text; not in the plain search.
        let all = search("*", &ctx);
        assert_eq!((all.len(), &all[0].act), (2, &show("2")));
        assert_eq!(search("* soleil", &ctx)[0].act, show("1"));
        assert!(search("soleil", &ctx).iter().all(|i| i.act != show("1")));
        assert!(matches!(all[0].icon, IconSrc::Thumb(_)));
    }

    #[test]
    fn files_by_name() {
        let h = History::default();
        let ctx = Ctx {
            windows: &[],
            entries: &[("Wixentest notes".into(), "notepad".into())],
            binds: &[],
            history: &h,
            now: 0,
        };
        let home = expand_path("~");
        let paths = ["a", "b", "c", "d"].map(|n| format!("{home}\\Notes\\wixentest {n}.txt"));
        let link = format!("{home}\\Desktop\\wixentest.lnk");
        files::set_test_files(&[&paths[0], &paths[1], &paths[2], &paths[3], &link]);
        let open = |p: &str| Do::Open(p.into());
        // By its prefix: all of them, where they are, the latest first when they are alike.
        let all = search("/wixentest notes", &ctx);
        assert_eq!((all.len(), &all[0].act), (4, &open(&paths[3])));
        assert_eq!(
            (all[0].title.as_str(), all[0].subtitle.as_str()),
            ("wixentest d.txt", "Notes")
        );
        assert_eq!(search("/", &ctx)[0].act, open(&link));
        assert_eq!(mode_label("/x"), Some("Files"));
        assert!(search("?", &ctx).iter().any(|i| i.badge == "/"));
        // Without it: three at most, no shortcut, after what was added to the launcher on purpose.
        let some = search("wixentest", &ctx);
        assert_eq!(some[0].act, Do::Shell("notepad".into()));
        let found = some.iter().filter(|i| i.key.starts_with("file:"));
        assert_eq!(found.clone().count(), 3);
        assert!(found.clone().all(|i| i.act != open(&link)));
        assert!(search("wi", &ctx).iter().all(|i| !i.key.starts_with("file:")));
        // Its whole name looks like an address: it comes first. A real one does before other files.
        let (slides, notes) = (format!("{home}\\Slides.pptx"), format!("{home}\\github.com notes.txt"));
        files::set_test_files(&[&slides, &notes]);
        let acts = |q: &str| search(q, &ctx).into_iter().map(|i| i.act).collect::<Vec<_>>();
        assert_eq!(acts("slides.pptx")[..2], [open(&slides), open("https://slides.pptx")]);
        let site = acts("github.com");
        assert!(site[0] == open("https://github.com") && site.contains(&open(&notes)));
    }

    #[test]
    fn every_mode_is_listed() {
        let h = History::default();
        let ctx = Ctx {
            windows: &[],
            entries: &[],
            binds: &[],
            history: &h,
            now: 0,
        };
        let all = search("?", &ctx);
        // (Files and wallpapers: only when they are on.)
        assert!(all.len() >= 8);
        for it in &all {
            let Do::Complete(text) = &it.act else { panic!("{it:?}") };
            // Choosing one leads to it, and no longer to the list.
            assert_eq!(mode_label(text), Some(it.title.as_str()));
            assert!(text.starts_with(&it.badge) && text != "?");
        }
        assert_eq!(mode_label("?"), Some("Modes"));
        // Followed by text, `?` still searches the web.
        assert!(matches!(&search("?rust", &ctx)[0].act, Do::Open(u) if u.ends_with("rust")));
        assert_eq!(search("? ", &ctx).len(), 1);
    }

    #[test]
    fn only_the_keys_that_do_something() {
        let keys = |act: Do| -> Vec<&str> { key_hints(&act).into_iter().map(|(k, _)| k).collect() };
        let app = |target: Option<&str>| Do::App {
            id: "x".into(),
            target: target.map(Into::into),
        };
        let all = ["Enter", "Ctrl+Enter", "Alt+Enter", "Shift+Enter", "Tab"];
        assert_eq!(keys(app(Some("C:\\x.exe"))), all);
        assert!(!keys(app(None)).contains(&"Alt+Enter"));
        assert_eq!(
            keys(Do::Open("C:\\x.txt".into())),
            ["Enter", "Alt+Enter", "Shift+Enter", "Tab"]
        );
        assert_eq!(
            keys(Do::Open("https://example.com".into())),
            ["Enter", "Shift+Enter", "Tab"]
        );
        assert_eq!(key_hints(&Do::Copy("42".into())), [("Enter", "copy")]);
        assert_eq!(keys(Do::System(Sys::Lock)), ["Enter"]);
    }

    #[test]
    fn prefixes() {
        let h = History::default();
        let binds = [Bind::new(1, "x", "togglepinned", "").unwrap()];
        let ctx = Ctx {
            windows: &[],
            entries: &[],
            binds: &binds,
            history: &h,
            now: 0,
        };
        let calc = search("=2*21", &ctx);
        assert_eq!(calc[0].act, Do::Copy("42".into()));
        let sh = search("> notepad", &ctx);
        assert_eq!(sh[0].act, Do::Shell("notepad".into()));
        let d = search(":workspace +1", &ctx);
        assert_eq!(d[0].act, Do::Action(Action::Workspace(WsTarget::Relative(1))));
        // (Tests run in English, the default language.)
        let keys = search("#pinned", &ctx);
        assert_eq!(keys[0].act, Do::Action(Action::TogglePinned));
        let sys = search("!lock", &ctx);
        assert_eq!(sys[0].act, Do::System(Sys::Lock));
        let w = search("g rust lang", &ctx);
        assert!(matches!(&w[0].act, Do::Open(u) if u.ends_with("rust+lang")));
        let math = search("12*3", &ctx);
        assert_eq!(math[0].act, Do::Copy("36".into()));
        // A network path is offered without asking its (here non-existent) server.
        let start = std::time::Instant::now();
        let unc = search("\\\\wixen-no-such-host\\share", &ctx);
        assert_eq!(unc[0].act, Do::Open("\\\\wixen-no-such-host\\share".into()));
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }
}
