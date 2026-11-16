//! What the launcher can find: applications, open windows, Wixen-Shell commands, system actions,
//! custom entries, plus computed rows (calculator, web, address, path, shell command).

use wixen_core::actions::{self, Action, WsTarget};
use wixen_core::launcher::{self as core, History};

use super::apps;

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
    pub const DOC: char = '\u{E8A5}';
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sys {
    Lock,
    Sleep,
    Restart,
    Shutdown,
    Logoff,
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
}

#[derive(Clone, Debug, PartialEq)]
pub enum IconSrc {
    /// Shell parsing name: `shell:AppsFolder\...`, a file path...
    Shell(String),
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
    /// "Espace 2", "Écran 2 · Espace 1"...
    pub place: String,
    pub minimized: bool,
}

pub struct Ctx<'a> {
    pub windows: &'a [WinInfo],
    pub entries: &'a [(String, String)],
    pub history: &'a History,
    pub now: u64,
}

fn commands() -> Vec<Item> {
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
    let mut quit = a("exit", "Quitter Wixen-Shell", Action::Exit);
    quit.confirm = true;
    vec![
        a("reload", "Recharger la configuration", Action::Reload),
        Item::new(
            "cmd:config",
            "Ouvrir la configuration",
            "Wixen-Shell · wixen-shell.conf",
            IconSrc::Glyph(glyph::DOC),
            Do::OpenConfig,
        ),
        Item::new(
            "cmd:log",
            "Ouvrir le journal",
            "Wixen-Shell · wixen-shell.log",
            IconSrc::Glyph(glyph::DOC),
            Do::OpenLog,
        ),
        a("togglefloating", "Basculer flottant / tuilé", Action::ToggleFloating),
        a("fullscreen 0", "Plein écran", Action::Fullscreen(0)),
        a("fullscreen 1", "Maximiser (garde les marges)", Action::Fullscreen(1)),
        a("togglesplit", "Inverser la division", Action::ToggleSplit),
        a("killactive", "Fermer la fenêtre active", Action::KillActive),
        a(
            "workspace empty",
            "Nouvel espace de travail",
            Action::Workspace(WsTarget::Empty),
        ),
        a(
            "workspace previous",
            "Espace de travail précédent",
            Action::Workspace(WsTarget::Previous),
        ),
        a("overview", "Vue d'ensemble des espaces de travail", Action::Overview),
        a(
            "toggleclassic",
            "Windows classique (Wixen-Shell en pause)",
            Action::ToggleClassic,
        ),
        quit,
    ]
}

fn system() -> Vec<Item> {
    let s = |key: &str, title: &str, sub: &str, g: char, sys: Sys, confirm: bool| {
        let mut it = Item::new(format!("sys:{key}"), title, sub, IconSrc::Glyph(g), Do::System(sys));
        it.confirm = confirm;
        it
    };
    vec![
        s(
            "lock",
            "Verrouiller",
            "Système · verrouiller la session",
            glyph::LOCK,
            Sys::Lock,
            false,
        ),
        s(
            "sleep",
            "Mettre en veille",
            "Système · veille",
            glyph::SLEEP,
            Sys::Sleep,
            false,
        ),
        s(
            "restart",
            "Redémarrer",
            "Système · redémarrer l'ordinateur",
            glyph::RESTART,
            Sys::Restart,
            true,
        ),
        s(
            "shutdown",
            "Éteindre",
            "Système · arrêter l'ordinateur",
            glyph::POWER,
            Sys::Shutdown,
            true,
        ),
        s(
            "logoff",
            "Se déconnecter",
            "Système · fermer la session",
            glyph::SIGNOUT,
            Sys::Logoff,
            true,
        ),
    ]
}

fn app_items() -> Vec<Item> {
    apps::apps()
        .into_iter()
        .map(|a| {
            let sub = match &a.target {
                Some(t) => t.clone(),
                None if a.id.contains('!') => "Application du Store".to_string(),
                None => "Application".to_string(),
            };
            let icon = IconSrc::Shell(format!("shell:AppsFolder\\{}", a.id));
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
            let sub = if w.minimized && w.place != "Réduite" {
                format!("Fenêtre · {exe} · réduite")
            } else {
                format!("Fenêtre · {exe}")
            };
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
        "w" | "wiki" => ("Wikipédia", "https://fr.wikipedia.org/w/index.php?search="),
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
        format!("Rechercher « {q} » sur {name}"),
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

/// The mode a prefix selects, shown as a chip next to the input.
pub fn mode_label(input: &str) -> Option<&'static str> {
    match input.chars().next()? {
        '=' => Some("Calcul"),
        '>' => Some("Commande"),
        ':' => Some("Wixen-Shell"),
        '!' => Some("Système"),
        '@' => Some("Fenêtres"),
        '?' => Some("Web"),
        _ => None,
    }
}

/// Everything matching `input`, best first.
pub fn search(input: &str, ctx: &Ctx) -> Vec<Item> {
    let trimmed = input.trim_start();
    let first = trimmed.chars().next();
    let rest = trimmed.get(first.map_or(0, char::len_utf8)..).unwrap_or("").trim();
    match first {
        Some('=') => {
            let mut v = Vec::new();
            if rest.is_empty() {
                v.push(Item::new(
                    "",
                    "Tapez un calcul",
                    "+ − × ÷ ^ %, parenthèses, sqrt, sin, ln, pi…",
                    IconSrc::Glyph(glyph::CALC),
                    Do::Complete("=".into()),
                ));
            } else if let Some(r) = core::calc(rest) {
                v.push(calc_item(r));
            } else {
                v.push(Item::new(
                    "",
                    "…",
                    "Expression incomplète",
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
                    "Tapez une commande",
                    "Lancée comme Win+R · Ctrl+Entrée : en administrateur",
                    IconSrc::Glyph(glyph::TERMINAL),
                    Do::Complete(">".into()),
                )];
            }
            vec![Item::new(
                format!("shell:{rest}"),
                format!("Exécuter « {rest} »"),
                "Commande · Ctrl+Entrée : en administrateur",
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
                            format!("Exécuter « {rest} »"),
                            "Dispatcher Wixen-Shell",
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
        Some('?') => {
            if rest.is_empty() {
                return vec![Item::new(
                    "",
                    "Tapez une recherche web",
                    "Ou : g, yt, w, gh, ddg, maps suivis d'un espace",
                    IconSrc::Glyph(glyph::GLOBE),
                    Do::Complete("?".into()),
                )];
            }
            let (name, url) = web("g", rest).unwrap();
            vec![web_item(&name, url, rest)]
        }
        None => empty_view(ctx),
        Some(_) => everything(trimmed, ctx),
    }
}

fn calc_item(r: f64) -> Item {
    let shown = core::format_number(r);
    Item::new(
        "",
        format!("= {shown}"),
        "Calcul · Entrée : copier le résultat",
        IconSrc::Glyph(glyph::CALC),
        Do::Copy(core::format_plain(r)),
    )
}

/// No text yet: most used entries, then the open windows.
fn empty_view(ctx: &Ctx) -> Vec<Item> {
    let mut all = app_items();
    all.extend(custom_items(ctx.entries));
    all.extend(commands());
    all.extend(system());
    let mut out: Vec<Item> = Vec::new();
    for key in ctx.history.top(ctx.now).into_iter().take(6) {
        if let Some(it) = all.iter().find(|i| i.key == key) {
            out.push(it.clone());
        }
    }
    out.extend(window_items(ctx.windows));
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
    if core::looks_like_url(q) {
        let url = if q.contains("://") {
            q.to_string()
        } else {
            format!("https://{q}")
        };
        top.push(Item::new(
            format!("url:{q}"),
            format!("Ouvrir {q}"),
            url.clone(),
            IconSrc::Glyph(glyph::LINK),
            Do::Open(url),
        ));
    }
    if looks_like_path(q) {
        let p = expand_path(q);
        if std::path::Path::new(&p).exists() {
            let dir = std::path::Path::new(&p).is_dir();
            let icon = IconSrc::Shell(p.clone());
            let mut it = Item::new(
                format!("path:{p}"),
                format!("Ouvrir {p}"),
                if dir { "Dossier" } else { "Fichier" },
                icon,
                Do::Open(p),
            );
            it.icon = if dir { IconSrc::Glyph(glyph::FOLDER) } else { it.icon };
            top.push(it);
        }
    }
    let mut v = rank(app_items(), q, ctx, |_| 6);
    v.extend(rank(window_items(ctx.windows), q, ctx, |_| 8));
    v.extend(rank(custom_items(ctx.entries), q, ctx, |_| 8));
    v.extend(rank(commands(), q, ctx, |_| -4));
    v.extend(rank(system(), q, ctx, |_| -4));
    // Short queries match almost anything: keep the good ones.
    let floor = if q.chars().count() <= 2 { 8 } else { -20 };
    v.retain(|i| i.score >= floor);
    sort(&mut v);
    top.extend(v);
    if !q.is_empty() && !core::looks_like_url(q) {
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
    fn prefixes() {
        let h = History::default();
        let ctx = Ctx {
            windows: &[],
            entries: &[],
            history: &h,
            now: 0,
        };
        let calc = search("=2*21", &ctx);
        assert_eq!(calc[0].act, Do::Copy("42".into()));
        let sh = search("> notepad", &ctx);
        assert_eq!(sh[0].act, Do::Shell("notepad".into()));
        let d = search(":workspace 3", &ctx);
        assert_eq!(d[0].act, Do::Action(Action::Workspace(WsTarget::Id(3))));
        let sys = search("!verr", &ctx);
        assert_eq!(sys[0].act, Do::System(Sys::Lock));
        let w = search("g rust lang", &ctx);
        assert!(matches!(&w[0].act, Do::Open(u) if u.ends_with("rust+lang")));
        let math = search("12*3", &ctx);
        assert_eq!(math[0].act, Do::Copy("36".into()));
    }
}
