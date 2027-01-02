//! What the bar's menus hold (its `menubar` ones, the `wallpaper` module's), whoever shows them:
//! Wixen-Shell, in a panel that comes out of the bar ([`crate::ui::panel`]), or Windows, with
//! `bar:joined_panels` off ([`crate::ui::bar`]).

use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR};
use wixen_core::actions::{Action, WallpaperCmd};
use wixen_core::config::{FolderSort, MenuEntry, MenuFolder, MenuIcon};
use wixen_core::layout::Mode;

use crate::i18n::tr;
use crate::sys::autostart::quoted;
use crate::sys::win32::wide;
use crate::ui::bar::expand_env;
use crate::ui::gfx::glyph;
use crate::ui::launcher::items::glyph as more;

/// A line of a menu.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Separator,
    /// Says something, and cannot be chosen: an empty folder.
    Note(&'static str),
    Item(Item),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// As Windows' menus read it (see [`plain`]).
    pub label: String,
    /// The key bind that does the same, or empty.
    pub keys: String,
    pub icon: Option<MenuIcon>,
    pub then: Then,
}

/// What choosing an item does.
#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    Run(Action),
    /// It opens a menu of its own.
    Open(Source),
    /// To that window, whichever has the focus (windows panel).
    Window(u64, WindowCmd),
}

/// What can be done with a window of the windows panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCmd {
    Close,
    Minimize,
    Restore,
    ToggleFloating,
    TogglePin,
    /// To that workspace, without showing it; None: a new one.
    Send(Option<wixen_core::wm::WsId>),
}

/// Where the lines of a menu come from: read each time it opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Menu(Vec<MenuEntry>),
    Folder(PathBuf, MenuFolder),
    /// The `wallpaper` module's menu.
    Wallpaper,
    /// The wallpapers to come, then what can be done with one (its id).
    Upcoming,
    Picture(String),
    /// The `layout` module's menu: the modes, the one in use checked.
    Layout(Mode),
    /// The open windows (the panel lists them itself), then what can be done with one (its id).
    Windows,
    Window(u64),
}

impl Source {
    /// The lines of the menu, one at least.
    pub fn entries(&self) -> Vec<Entry> {
        match self {
            Source::Menu(entries) if entries.is_empty() => vec![Entry::Note(tr().folder_empty)],
            Source::Menu(entries) => entries.iter().flat_map(lines).collect(),
            Source::Folder(dir, folder) => folder_lines(dir, folder),
            Source::Wallpaper => wallpaper(),
            Source::Upcoming => upcoming(),
            Source::Picture(id) => vec![
                wallpaper_line(WallpaperCmd::Show(id.clone()), false, glyph::PHOTO),
                wallpaper_line(WallpaperCmd::Ban(Some(id.clone())), false, glyph::BLOCKED),
            ],
            Source::Layout(current) => Mode::ALL.into_iter().map(|m| layout_line(m, m == *current)).collect(),
            Source::Windows => Vec::new(),
            Source::Window(id) => crate::ui::panel::window_actions(*id),
        }
    }
}

impl Item {
    /// Its icon: its own, else the one of the program it runs. A file is a name the shell knows.
    pub fn picture(&self) -> Option<MenuIcon> {
        match (&self.icon, &self.then) {
            (Some(MenuIcon::File(f)), _) => Some(MenuIcon::File(expand_env(f))),
            (Some(glyph), _) => Some(glyph.clone()),
            (None, Then::Run(action)) => icon_source(action).map(MenuIcon::File),
            (None, Then::Open(_) | Then::Window(..)) => None,
        }
    }
}

/// A label without Windows' marks: `&x` underlines x there, and `&&` is an &.
pub fn plain(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        let mark = c == '&' && chars.peek().is_some_and(|n| !n.is_whitespace());
        out.extend(if mark { chars.next() } else { Some(c) });
    }
    out
}

/// A submenu's icon without its own: Segoe Fluent's menu glyph (☰).
const SUBMENU_ICON: MenuIcon = MenuIcon::Glyph('\u{E700}');

/// The lines of an entry of the configuration: a folder has one for each of its files.
fn lines(entry: &MenuEntry) -> Vec<Entry> {
    match entry {
        MenuEntry::Separator => vec![Entry::Separator],
        MenuEntry::Item(i) => vec![Entry::Item(Item {
            label: i.label.clone(),
            keys: i.keys.clone(),
            icon: i.icon.clone(),
            then: Then::Run(i.action.clone()),
        })],
        MenuEntry::Folder(f) => folder_lines(Path::new(&expand_env(&f.path)), f),
        MenuEntry::Submenu(m) => vec![Entry::Item(Item {
            label: m.title.clone(),
            keys: String::new(),
            icon: Some(m.icon.clone().unwrap_or(SUBMENU_ICON)),
            then: Then::Open(Source::Menu(m.items.clone())),
        })],
    }
}

/// The lines of folder `dir`: its subfolders open as submenus, its files as from the Explorer.
fn folder_lines(dir: &Path, folder: &MenuFolder) -> Vec<Entry> {
    // Read by the thread of the bar: a large folder would hold it.
    const MAX_ENTRIES: usize = 300;
    let entries = match folder_entries(dir, folder) {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!("bar: menu folder {}: {e}", dir.display());
            return vec![Entry::Note(tr().folder_missing)];
        }
    };
    if entries.is_empty() {
        return vec![Entry::Note(tr().folder_empty)];
    }
    let line = |(name, path, is_dir): (String, PathBuf, bool)| {
        let label = if is_dir {
            &name
        } else {
            file_label(&name, folder.extensions)
        };
        Entry::Item(Item {
            // (An & would underline the next letter.)
            label: label.replace('&', "&&"),
            keys: String::new(),
            icon: Some(MenuIcon::File(path.to_string_lossy().into_owned())),
            then: if is_dir {
                Then::Open(Source::Folder(path, folder.clone()))
            } else {
                Then::Run(open_file(&path))
            },
        })
    };
    entries.into_iter().take(MAX_ENTRIES).map(line).collect()
}

fn wallpaper_line(cmd: WallpaperCmd, on: bool, icon: char) -> Entry {
    Entry::Item(Item {
        label: (tr().wallpaper_item)(&cmd, on).into(),
        keys: String::new(),
        icon: Some(MenuIcon::Glyph(icon)),
        then: Then::Run(Action::Wallpaper(cmd)),
    })
}

fn layout_line(mode: Mode, current: bool) -> Entry {
    Entry::Item(Item {
        label: (tr().layout)(mode).into(),
        keys: String::new(),
        icon: Some(MenuIcon::Glyph(if current {
            glyph::CHECK
        } else {
            glyph::layout(mode)
        })),
        then: Then::Run(Action::Layout(Some(mode))),
    })
}

/// The wallpapers to come, the next one first.
fn upcoming() -> Vec<Entry> {
    let line = |p: &crate::sys::wallpaper::Picture| {
        let name = if p.title.is_empty() { &p.id } else { &p.title };
        Entry::Item(Item {
            // (An & would underline the next letter.)
            label: name.replace('&', "&&"),
            keys: String::new(),
            icon: Some(MenuIcon::Glyph(glyph::PHOTO)),
            then: Then::Open(Source::Picture(p.id.clone())),
        })
    };
    let lines: Vec<Entry> = crate::sys::wallpaper::album().ahead.iter().map(line).collect();
    match lines.is_empty() {
        true => vec![Entry::Note(tr().folder_empty)],
        false => lines,
    }
}

fn wallpaper() -> Vec<Entry> {
    use WallpaperCmd::*;
    let (favorite, paused) = crate::sys::wallpaper::shown().map_or((false, false), |(p, paused)| (p.favorite, paused));
    let item = wallpaper_line;
    vec![
        item(Next, false, glyph::NEXT),
        item(Previous, false, glyph::PREVIOUS),
        Entry::Item(Item {
            label: tr().wallpaper_upcoming.into(),
            keys: String::new(),
            icon: Some(MenuIcon::Glyph(glyph::PHOTO)),
            then: Then::Open(Source::Upcoming),
        }),
        item(Gallery, false, glyph::TILES),
        Entry::Separator,
        item(
            Favorite(None),
            favorite,
            if favorite { more::STAR_FILL } else { more::STAR },
        ),
        item(Ban(None), false, glyph::BLOCKED),
        item(Info, false, glyph::INFO),
        Entry::Separator,
        item(Pause, paused, if paused { glyph::PLAY } else { glyph::PAUSE }),
        item(Folder, false, more::FOLDER),
    ]
}

/// Opens a file or a folder from a menu.
pub fn open_file(path: &Path) -> Action {
    Action::Exec(open_file_command(&path.to_string_lossy()))
}

/// The program an `exec` command runs: its first word, unquoted.
fn program(cmd: &str) -> &str {
    let cmd = cmd.trim_start();
    match cmd.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => cmd.split_whitespace().next().unwrap_or(""),
    }
}

/// What the shell shows the icon of for a menu item's action: the program an `exec` runs
/// (found on the PATH), or the app opening its URI.
fn icon_source(action: &Action) -> Option<String> {
    let Action::Exec(cmd) = action else {
        return None;
    };
    let prog = program(cmd);
    // shortcut: only the URIs of the default menus have an app; add others here as they come.
    let apps = [
        (
            "ms-settings:",
            "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
        ),
        ("windowsdefender:", "Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI"),
    ];
    if let Some((_, app)) = apps.iter().find(|(uri, _)| prog.starts_with(uri)) {
        return Some(format!("shell:AppsFolder\\{app}"));
    }
    let name = wide(prog);
    let mut buf = [0u16; 1024];
    // SAFETY: plain call filling a local buffer.
    let n = unsafe {
        windows::Win32::Storage::FileSystem::SearchPathW(None, PCWSTR(name.as_ptr()), w!(".exe"), Some(&mut buf), None)
    } as usize;
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}

/// The menu entries of folder `dir`: its subfolders, then its files, in `folder`'s order; hidden,
/// system and excluded ones left out.
fn folder_entries(dir: &Path, folder: &MenuFolder) -> std::io::Result<Vec<(String, PathBuf, bool)>> {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    let mut entries: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let name = e.file_name().to_string_lossy().into_owned();
            let excluded = folder.exclude.iter().any(|p| name_matches(&name, p));
            (meta.file_attributes() & HIDDEN_OR_SYSTEM == 0 && !excluded).then(|| {
                // Newest first: the negated modification time.
                let key = match folder.sort {
                    FolderSort::Name => (0, String::new()),
                    FolderSort::Date => (-(meta.last_write_time() as i64), String::new()),
                    FolderSort::Type => (0, file_ext(&name).to_lowercase()),
                };
                (!meta.is_dir(), key, name.to_lowercase(), name, e.path())
            })
        })
        .collect();
    entries.sort_unstable_by(|a, b| (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2)));
    Ok(entries
        .into_iter()
        .map(|(file, _, _, name, path)| (name, path, !file))
        .collect())
}

/// `name` matches `pattern` (`*` and `?` wildcards, any case), as in the Explorer.
fn name_matches(name: &str, pattern: &str) -> bool {
    let (name, pattern) = (wide(name), wide(pattern));
    // SAFETY: two null-terminated strings alive for the call.
    unsafe { windows::Win32::UI::Shell::PathMatchSpecW(PCWSTR(name.as_ptr()), PCWSTR(pattern.as_ptr())).as_bool() }
}

/// A file name's extension, empty without one (".gitignore" has none).
fn file_ext(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    }
}

/// What opening file `path` from a menu runs: a PowerShell script in a PowerShell window that
/// stays open after it, anything else as from the Explorer.
fn open_file_command(path: &str) -> String {
    let file = quoted(path);
    if file_ext(path).eq_ignore_ascii_case("ps1") {
        format!("powershell.exe -NoProfile -ExecutionPolicy Bypass -NoExit -File {file}")
    } else {
        file
    }
}

/// A file's name in a menu: without its extension unless `extensions`, a shortcut's never.
fn file_label(name: &str, extensions: bool) -> &str {
    match file_ext(name) {
        "" => name,
        ext if !extensions || ext.eq_ignore_ascii_case("lnk") => &name[..name.len() - ext.len() - 1],
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_shows_without_windows_marks() {
        assert_eq!(plain("&Services"), "Services");
        assert_eq!(plain("R&&D"), "R&D");
        assert_eq!(plain("Copier & coller"), "Copier & coller");
        assert_eq!(plain("Fin &"), "Fin &");
    }

    #[test]
    fn a_menu_reads_its_submenus_and_folders() {
        let dir = std::env::temp_dir().join(format!("wixen-menu-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("R&D")).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        let folder = MenuFolder {
            path: dir.to_string_lossy().into_owned(),
            extensions: false,
            sort: FolderSort::Name,
            exclude: Vec::new(),
        };
        let sub = wixen_core::config::BarMenu {
            title: "Sub".into(),
            items: vec![MenuEntry::Separator],
            icon: None,
        };
        let entries = Source::Menu(vec![MenuEntry::Folder(folder.clone()), MenuEntry::Submenu(sub)]).entries();
        let [Entry::Item(rd), Entry::Item(a), Entry::Item(sub)] = &entries[..] else {
            panic!("{entries:?}");
        };
        // A folder is a submenu, read once opened: this one holds nothing.
        assert_eq!(plain(&rd.label), "R&D");
        let Then::Open(inside) = &rd.then else { panic!("{rd:?}") };
        assert_eq!(inside.entries(), [Entry::Note(tr().folder_empty)]);
        assert_eq!(
            (a.label.as_str(), &a.then),
            ("a", &Then::Run(open_file(&dir.join("a.txt"))))
        );
        assert_eq!(sub.then, Then::Open(Source::Menu(vec![MenuEntry::Separator])));
        assert_eq!(sub.picture(), Some(SUBMENU_ICON));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            Source::Folder(dir, folder).entries(),
            [Entry::Note(tr().folder_missing)]
        );
        assert_eq!(Source::Menu(Vec::new()).entries(), [Entry::Note(tr().folder_empty)]);
    }

    #[test]
    fn a_wallpaper_to_come_can_be_shown_or_banned() {
        let does: Vec<_> = Source::Picture("7".into())
            .entries()
            .into_iter()
            .filter_map(|e| match e {
                Entry::Item(i) => Some(i.then),
                _ => None,
            })
            .collect();
        let run = |c| Then::Run(Action::Wallpaper(c));
        assert_eq!(
            does,
            [
                run(WallpaperCmd::Show("7".into())),
                run(WallpaperCmd::Ban(Some("7".into())))
            ]
        );
    }

    #[test]
    fn a_menu_files_label() {
        assert_eq!(file_label("notes.txt", false), "notes");
        assert_eq!(file_label("notes.txt", true), "notes.txt");
        assert_eq!(file_label("Outil.lnk", true), "Outil");
        assert_eq!(file_label("a.tar.gz", false), "a.tar");
        assert_eq!(file_label(".gitignore", false), ".gitignore");
        assert_eq!(file_label("README", false), "README");
    }

    #[test]
    fn a_menu_runs_powershell_scripts() {
        assert_eq!(
            open_file_command(r"C:\s\Do it.PS1"),
            r#"powershell.exe -NoProfile -ExecutionPolicy Bypass -NoExit -File "C:\s\Do it.PS1""#
        );
        assert_eq!(open_file_command(r"C:\s\a.txt"), r#""C:\s\a.txt""#);
        // A name cmd would change goes through `quoted`, a script's too.
        for path in [r"C:\s\%OS%.txt", r"C:\s\%OS%.ps1"] {
            assert!(open_file_command(path).ends_with(&quoted(path)), "{path}");
        }
    }

    #[test]
    fn a_menu_folder_sorts_its_entries() {
        let dir = std::env::temp_dir().join(format!("wixen-menu-sort-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zsub")).unwrap();
        for (i, name) in ["b.txt", "a.ps1", "c.md"].iter().enumerate() {
            std::fs::write(dir.join(name), "").unwrap();
            // Distinct modification times: the last written is the newest.
            let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64 * 60);
            std::fs::File::options()
                .write(true)
                .open(dir.join(name))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        let names = |sort, exclude: &[&str]| -> Vec<String> {
            let folder = MenuFolder {
                path: String::new(),
                extensions: false,
                sort,
                exclude: exclude.iter().map(|p| p.to_string()).collect(),
            };
            folder_entries(&dir, &folder)
                .unwrap()
                .into_iter()
                .map(|e| e.0)
                .collect()
        };
        assert_eq!(names(FolderSort::Name, &[]), ["zsub", "a.ps1", "b.txt", "c.md"]);
        assert_eq!(names(FolderSort::Date, &[]), ["zsub", "c.md", "a.ps1", "b.txt"]);
        assert_eq!(names(FolderSort::Type, &[]), ["zsub", "c.md", "a.ps1", "b.txt"]);
        // Any case, files and folders.
        assert_eq!(names(FolderSort::Name, &["*.PS1", "ZSub", "?.md"]), ["b.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_menu_items_program_is_its_commands_first_word() {
        assert_eq!(program("taskmgr"), "taskmgr");
        assert_eq!(program("  wt cmd /k ipconfig /all"), "wt");
        assert_eq!(program(r#""C:\Program Files\x.exe" -a"#), r"C:\Program Files\x.exe");
        assert_eq!(program(""), "");
    }
}
