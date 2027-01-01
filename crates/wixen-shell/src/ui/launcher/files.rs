//! The files the launcher finds (`/`): the names in the user's folder, or in the folders of
//! `launcher:files`, kept in memory and read again in the background when it opens. Their contents are
//! not searched.

use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_RECALL_ON_OPEN,
};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
use wixen_core::launcher::{file_words, folded, match_file, Match};

use super::items::{expand_path, glyph, IconSrc};

/// No more files than that: some 50 MB, and a few ms for each letter typed.
const MOST: usize = 200_000;
/// What programs make again by themselves: folders with one of these files, or with these names.
const MADE: [&str; 2] = ["CACHEDIR.TAG", "project.assets.json"];
const MADE_FOLDERS: [&str; 2] = ["node_modules", "__pycache__"];
/// Files with an icon of their own; the others share the one of their type.
const OWN_ICON: [&str; 9] = ["exe", "lnk", "url", "ico", "cur", "ani", "scr", "msc", "appref-ms"];

/// A file, or a folder.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub path: String,
    /// Where its name starts in `path`.
    name: usize,
    /// Its name, as it is compared.
    folded: String,
    pub dir: bool,
    /// When it was last written (only compared).
    modified: u64,
}

impl File {
    fn new(path: String, dir: bool, modified: u64) -> File {
        let name = path.rfind('\\').map_or(0, |i| i + 1);
        File {
            folded: folded(&path[name..]),
            path,
            name,
            dir,
            modified,
        }
    }

    pub fn name(&self) -> &str {
        &self.path[self.name..]
    }

    /// The folder it is in.
    pub fn folder(&self) -> &str {
        self.path[..self.name].trim_end_matches('\\')
    }

    fn extension(&self) -> &str {
        self.folded.rsplit_once('.').map_or("", |(_, e)| e)
    }

    /// A shortcut: what it leads to is mostly an application, which the launcher finds already.
    fn is_shortcut(&self) -> bool {
        matches!(self.extension(), "lnk" | "url" | "appref-ms")
    }

    /// The icon to show: a file of the same type may lend its own, loaded once for all of them.
    pub fn icon(&self) -> IconSrc {
        if self.dir {
            return IconSrc::Glyph(glyph::FOLDER);
        }
        let ext = self.extension();
        if OWN_ICON.contains(&ext) {
            return IconSrc::File(self.path.clone());
        }
        let mut lent = lent();
        IconSrc::File(lent.entry(ext.to_string()).or_insert_with(|| self.path.clone()).clone())
    }
}

/// By type of file, the one that lends its icon.
fn lent() -> MutexGuard<'static, HashMap<String, String>> {
    static LENT: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
    LENT.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Index {
    /// The folders searched; none: no file search.
    folders: Vec<String>,
    files: Arc<Vec<File>>,
    /// When they were read, and how long it took.
    read: Option<(Instant, Duration)>,
    reading: bool,
}

fn index() -> MutexGuard<'static, Index> {
    static INDEX: LazyLock<Mutex<Index>> = LazyLock::new(Default::default);
    INDEX.lock().unwrap_or_else(|e| e.into_inner())
}

/// Is there a file search (`launcher:files`)?
pub fn enabled() -> bool {
    !index().folders.is_empty()
}

/// Read the files of `folders` again in the background, unless it was just done. `then` is called once
/// it is, on the thread that reads.
pub fn refresh(folders: &[String], then: fn()) {
    let folders: Vec<String> = folders.iter().map(|f| full_path(f)).collect();
    let mut i = index();
    if i.folders != folders {
        (i.folders, i.files, i.read) = (folders, Default::default(), None);
    }
    // (Many files, or a slow disk: less often.)
    let fresh = i
        .read
        .is_some_and(|(at, took)| at.elapsed() < (took * 50).max(Duration::from_secs(5)));
    if i.folders.is_empty() || i.reading || fresh {
        return;
    }
    i.reading = std::thread::Builder::new()
        .name("wixen-files".into())
        .spawn(move || read(then))
        .is_ok();
}

/// A folder of the configuration, as Explorer writes it.
fn full_path(folder: &str) -> String {
    let path = expand_path(folder).replace('/', "\\");
    // (`D:` alone would be the current folder of that drive.)
    if path.ends_with(':') {
        path + "\\"
    } else {
        path
    }
}

/// Where programs keep what is theirs (`AppData`), which is not always hidden.
fn app_data() -> Vec<String> {
    let local = std::env::var("LOCALAPPDATA").ok();
    let low = local.as_ref().map(|l| format!("{l}Low"));
    std::env::var("APPDATA")
        .ok()
        .into_iter()
        .chain(local)
        .chain(low)
        .collect()
}

fn read(then: fn()) {
    // SAFETY: this thread only; it lets the other programs use the disk and the processor first.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
    loop {
        let folders = index().folders.clone();
        let begun = Instant::now();
        let files = walk(&folders, &app_data(), MOST);
        let took = begun.elapsed();
        // (One that is gone has no icon to lend any more.)
        lent().retain(|_, path| files.iter().any(|f| f.path == *path));
        let mut i = index();
        // (The configuration may have changed meanwhile.)
        if i.folders == folders {
            tracing::debug!("launcher: {} files read in {} ms", files.len(), took.as_millis());
            (i.files, i.read, i.reading) = (Arc::new(files), Some((Instant::now(), took)), false);
            break;
        }
    }
    then();
}

/// The files and folders in `folders`, `most` of them at most, those nearest the top first. Left out:
/// what is hidden, or starts with a dot, the folders `except`, and what is in those programs make again.
fn walk(folders: &[String], except: &[String], most: usize) -> Vec<File> {
    let mut found = Vec::new();
    let mut folders: VecDeque<PathBuf> = folders.iter().map(PathBuf::from).collect();
    while let Some(folder) = folders.pop_front() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let before = (found.len(), folders.len());
        for e in entries.flatten() {
            // (What Windows tells of each while listing them: no file is opened.)
            let (name, Ok(kind), Ok(meta)) = (e.file_name(), e.file_type(), e.metadata()) else {
                continue;
            };
            let Some(name) = name.to_str() else { continue };
            if MADE.contains(&name) {
                found.truncate(before.0);
                folders.truncate(before.1);
                break;
            }
            let is = |attribute: u32| meta.file_attributes() & attribute != 0;
            if name.starts_with('.') || is(FILE_ATTRIBUTE_HIDDEN.0) {
                continue;
            }
            let path = e.path();
            let Some(text) = path.to_str() else { continue };
            if except.iter().any(|x| x.eq_ignore_ascii_case(text)) {
                continue;
            }
            let dir = is(FILE_ATTRIBUTE_DIRECTORY.0);
            found.push(File::new(text.to_string(), dir, meta.last_write_time()));
            if found.len() >= most {
                tracing::warn!("launcher: more than {most} files, the others are left out");
                return found;
            }
            // Not a link, which may lead back here, nor a folder that would have to be downloaded.
            if kind.is_dir() && !MADE_FOLDERS.contains(&name) && !is(FILE_ATTRIBUTE_RECALL_ON_OPEN.0) {
                folders.push_back(path);
            }
        }
    }
    found
}

/// The `most` files that best match `query`, or those written last without any text. `shortcuts`: these
/// too.
pub fn search(query: &str, most: usize, shortcuts: bool) -> Vec<(File, Match)> {
    let files = index().files.clone();
    find(&files, query, most, shortcuts)
}

fn find(files: &[File], query: &str, most: usize, shortcuts: bool) -> Vec<(File, Match)> {
    let words = file_words(query);
    let mut found: Vec<(&File, Match)> = files
        .iter()
        .filter(|f| (shortcuts || !f.is_shortcut()) && !(words.is_empty() && f.dir))
        .filter_map(|f| Some((f, match_file(&words, f.name(), &f.folded, f.folder())?)))
        .collect();
    // (Those to show only: one letter matches nearly all of them.)
    let order = |(f, m): &(&File, Match)| Reverse((m.score, f.modified));
    if found.len() > most {
        found.select_nth_unstable_by_key(most, order);
        found.truncate(most);
    }
    found.sort_by_key(order);
    found.into_iter().map(|(f, m)| (f.clone(), m)).collect()
}

/// Files for the tests of the launcher, in place of those of the folders.
#[cfg(test)]
pub fn set_test_files(paths: &[&str]) {
    let mut i = index();
    i.folders = vec!["C:\\test".into()];
    i.files = Arc::new(
        paths
            .iter()
            .zip(1..)
            .map(|(p, t)| File::new(p.to_string(), false, t))
            .collect(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_programs_make_is_left_out() {
        let root = std::env::temp_dir().join(format!("wixen-test-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in [
            "letter.txt",
            "work\\Été 2026\\report.pdf",
            "work\\target\\CACHEDIR.TAG",
            "work\\target\\debug\\program.exe",
            "work\\node_modules\\left\\index.js",
            ".cargo\\config.toml",
            "hidden\\secret.txt",
            "AppData\\Local\\program.dat",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        let hide = std::process::Command::new("attrib.exe")
            .arg("+h")
            .arg(root.join("hidden"))
            .status();
        assert!(hide.unwrap().success());
        // A link back to the top: shown, not followed.
        let link = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .args([root.join("work\\loop"), root.clone()])
            .output();
        assert!(link.unwrap().status.success());

        let top = vec![root.to_str().unwrap().to_string()];
        let except = [format!("{}\\appdata\\local", top[0])];
        let files = walk(&top, &except, MOST);
        let mut names: Vec<&str> = files.iter().map(|f| &f.path[top[0].len() + 1..]).collect();
        names.sort();
        let expected = [
            "AppData",
            "letter.txt",
            "work",
            "work\\loop",
            "work\\node_modules",
            "work\\target",
            "work\\Été 2026",
            "work\\Été 2026\\report.pdf",
        ];
        assert_eq!(names, expected);
        assert_eq!(walk(&top, &except, 3).len(), 3);
        let report = files.iter().find(|f| f.name() == "report.pdf").unwrap();
        assert!(!report.dir && report.folder().ends_with("\\Été 2026") && report.modified > 0);
        // A folder that is not there is no trouble.
        assert!(walk(&["Z:\\wixen-no-such-folder".into()], &[], MOST).is_empty());
        // (The link first: removing the folder must not go through it.)
        std::fs::remove_dir(root.join("work\\loop")).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_best_then_the_latest() {
        let file = |path: &str, modified| File::new(path.into(), false, modified);
        let files = [
            file("C:\\me\\Documents\\Rapport.pdf", 1),
            file("C:\\me\\Documents\\old rapport.pdf", 9),
            file("C:\\me\\Documents\\rapport 2025.pdf", 2),
            file("C:\\me\\Documents\\rapport 2026.pdf", 3),
            file("C:\\me\\Desktop\\Rapport.lnk", 8),
            File::new("C:\\me\\Rapports".into(), true, 10),
            file("C:\\me\\Pictures\\sea.jpg", 7),
        ];
        let names = |query: &str, most, shortcuts| -> Vec<String> {
            let found = find(&files, query, most, shortcuts);
            found.iter().map(|(f, _)| f.name().to_string()).collect()
        };
        assert_eq!(names("rapport", 4, false)[0], "Rapport.pdf");
        // Alike but for their date: the latest first.
        let all = names("rapport", 10, false);
        let at = |name: &str| all.iter().position(|n| n == name).unwrap();
        assert!(at("rapport 2026.pdf") < at("rapport 2025.pdf") && at("rapport 2025.pdf") < at("old rapport.pdf"));
        assert!(all.contains(&"Rapports".to_string()) && !all.contains(&"Rapport.lnk".to_string()));
        assert!(names("rapport", 10, true).contains(&"Rapport.lnk".to_string()));
        // The folder helps, and nothing typed gives the files written last.
        assert_eq!(names("pictures\\sea", 10, true), ["sea.jpg"]);
        assert_eq!(names("", 3, true), ["old rapport.pdf", "Rapport.lnk", "sea.jpg"]);
    }

    #[test]
    fn folders_as_they_are_written() {
        assert_eq!(full_path("D:"), "D:\\");
        assert_eq!(full_path("D:/My projects"), "D:\\My projects");
        assert_eq!(full_path("~/Documents"), expand_path("~") + "\\Documents");
        assert!(app_data().iter().any(|p| p.ends_with("\\LocalLow")));
    }

    #[test]
    fn files_of_a_type_share_an_icon() {
        let file = |path: &str| File::new(path.into(), false, 0);
        let (a, b) = (file("C:\\a\\one.wixentest"), file("C:\\b\\two.WIXENTEST"));
        assert_eq!(a.icon(), b.icon());
        assert_ne!(file("C:\\a\\one.exe").icon(), file("C:\\a\\two.exe").icon());
        assert_eq!(File::new("C:\\a".into(), true, 0).icon(), IconSrc::Glyph(glyph::FOLDER));
    }

    /// `cargo test -p wixen-shell --release files_of_this_computer -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the user's folder"]
    fn files_of_this_computer() {
        let begun = Instant::now();
        let files = walk(&[full_path("~")], &app_data(), MOST);
        println!("{} files in {} ms", files.len(), begun.elapsed().as_millis());
        // As many as there can be, for the time a letter takes.
        let many: Vec<File> = files.iter().cycle().take(MOST).cloned().collect();
        for query in ["a", "rap", "rapport 2026", "zzzz", ""] {
            let time = |files: &[File]| {
                let begun = Instant::now();
                let n = find(files, query, 100, true).len();
                (n, begun.elapsed().as_micros())
            };
            println!("'{query}': {:?} µs; among {MOST}: {:?} µs", time(&files), time(&many));
        }
    }
}
