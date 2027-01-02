//! Wixen-Shell runs as administrator, through a scheduled task (one per account), and the process
//! helpers this needs.
//!
//! As administrator ("run with highest privileges"), Wixen-Shell can also tile, move and receive keys
//! over administrator windows, which Windows (UIPI) refuses to a normal process. The task gives these
//! rights without a UAC prompt, at logon as well as when Wixen-Shell is started by hand: it is there
//! even if Wixen-Shell does not start with Windows, which only turns its logon trigger off. At logon it
//! starts right away, unlike the `HKCU\...\Run` key that Explorer works through one entry at a time
//! (behind Flow Launcher, OneDrive...). Everything Wixen-Shell launches (`exec`, tray "open") still runs
//! with the user's normal rights: see [`spawn_unelevated`].

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_DUPLICATE,
    TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, InitializeProcThreadAttributeList, OpenProcess,
    OpenProcessToken, UpdateProcThreadAttribute, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_CREATE_PROCESS, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, STARTUPINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

use crate::sys::win32::wide;

/// The task of an account (root folder of the Task Scheduler) is this, `-` and the account's SID.
/// Alone: the task of the versions that had a single one for the whole computer.
const TASK: &str = "Wixen-Shell";
/// Argument the task passes: this instance was started by the task (never relaunch through it).
pub const FROM_TASK: &str = "--from-task";

const NO_WINDOW: u32 = 0x0800_0000;

/// Is this process running elevated (administrator)?
pub fn is_elevated() -> bool {
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut n = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut e as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut n,
        )
        .is_ok();
        let _ = CloseHandle(tok);
        ok && e.TokenIsElevated != 0
    }
}

/// SID of the current user, as a string (`S-1-5-21-...`).
pub fn user_sid() -> Result<String> {
    unsafe {
        let mut tok = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok)?;
        let mut n = 0u32;
        let _ = GetTokenInformation(tok, TokenUser, None, 0, &mut n);
        // u64 storage keeps TOKEN_USER aligned.
        let mut buf = vec![0u64; (n as usize).div_ceil(8)];
        let r = GetTokenInformation(tok, TokenUser, Some(buf.as_mut_ptr() as *mut c_void), n, &mut n);
        let _ = CloseHandle(tok);
        r?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s)?;
        let out = s.to_string()?;
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut c_void)));
        Ok(out)
    }
}

/// Security attributes for the wxm pipe: this user (and SYSTEM / administrators) only, at
/// medium integrity, so `wxm` from a normal terminal still reaches an elevated Wixen-Shell.
/// Keep the value alive while the pipe is created; `None` falls back to the default security.
pub struct PipeSecurity {
    sa: SECURITY_ATTRIBUTES,
}

impl PipeSecurity {
    pub fn new() -> Option<PipeSecurity> {
        let sid = user_sid().ok()?;
        let sddl = wide(&format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid})S:(ML;;NW;;;ME)"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
                .ok()?;
        }
        Some(PipeSecurity {
            sa: SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            },
        })
    }

    pub fn attrs(&self) -> *const SECURITY_ATTRIBUTES {
        &self.sa
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.sa.lpSecurityDescriptor)));
        }
    }
}

/// Start `cmdline` with the rights of the desktop shell (Explorer), i.e. not elevated, even
/// from an elevated Wixen-Shell: the shell becomes the new process's parent, whose token it gets.
/// A console program gets no window.
fn spawn_unelevated(cmdline: &str) -> Result<()> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
        if pid == 0 {
            bail!("no desktop shell (Explorer) to start it from");
        }
        let access = PROCESS_CREATE_PROCESS | PROCESS_QUERY_LIMITED_INFORMATION;
        let shell = OpenProcess(access, false, pid).context("open Explorer")?;
        // The environment of the user as it is now: the one of Wixen-Shell, given without this, is as
        // old as itself (a program installed since is not in its PATH).
        let mut env = std::ptr::null_mut();
        let mut tok = HANDLE::default();
        if OpenProcessToken(shell, TOKEN_QUERY | TOKEN_DUPLICATE, &mut tok).is_ok() {
            let _ = CreateEnvironmentBlock(&mut env, Some(tok), false);
            let _ = CloseHandle(tok);
        }
        let mut size = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut list_buf = vec![0u64; size.div_ceil(8)];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(list_buf.as_mut_ptr() as *mut c_void);
        let r = (|| -> Result<()> {
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
            let parent = shell;
            let r = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize,
                Some(&parent as *const HANDLE as *const c_void),
                std::mem::size_of::<HANDLE>(),
                None,
                None,
            )
            .and_then(|()| {
                let mut si = STARTUPINFOEXW::default();
                si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
                si.lpAttributeList = list;
                let mut pi = PROCESS_INFORMATION::default();
                let mut cmd = wide(cmdline);
                CreateProcessW(
                    None,
                    Some(PWSTR(cmd.as_mut_ptr())),
                    None,
                    None,
                    false,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
                    Some(env),
                    None,
                    &si.StartupInfo,
                    &mut pi,
                )
                .map(|()| {
                    let _ = CloseHandle(pi.hThread);
                    let _ = CloseHandle(pi.hProcess);
                })
            });
            DeleteProcThreadAttributeList(list);
            Ok(r?)
        })();
        if !env.is_null() {
            let _ = DestroyEnvironmentBlock(env);
        }
        let _ = CloseHandle(shell);
        r
    }
}

/// Start `file` as administrator, always through Windows' UAC prompt. From Wixen-Shell itself it
/// would be elevated silently (a shortcut someone replaced would get administrator rights unseen):
/// an unelevated `wixen-shell runas` asks for it instead.
pub fn run_as_admin(file: &str, params: &str) -> Result<()> {
    let exe = std::env::current_exe()?;
    let line = [exe.to_string_lossy().as_ref(), "runas", file, params]
        .map(quote_arg)
        .join(" ");
    // Its UAC prompt may come to the front.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX) };
    spawn_unelevated(&line)
}

/// Start this program again as administrator, with the same arguments: the UAC prompt.
pub fn restart_as_admin() -> Result<()> {
    let exe = std::env::current_exe()?;
    let params: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != FROM_TASK)
        .map(|a| quote_arg(&a))
        .collect();
    shell_runas(&exe.to_string_lossy(), &params.join(" "))
}

/// `ShellExecute(runas)`: the UAC prompt, unless this process is elevated already.
pub fn shell_runas(file: &str, params: &str) -> Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
    let (f, p) = (wide(file), wide(params));
    let show = if file.eq_ignore_ascii_case("cmd.exe") {
        SW_HIDE
    } else {
        SW_SHOWNORMAL
    };
    let r = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("runas"),
            PCWSTR(f.as_ptr()),
            PCWSTR(p.as_ptr()),
            None,
            show,
        )
    };
    if (r.0 as isize) <= 32 {
        bail!("cannot start '{file}' as administrator ({})", r.0 as isize);
    }
    Ok(())
}

/// Folder for a file this process then runs or reads with its own rights: next to the executable
/// (Program Files), as a normal process could replace it in `%TEMP%` meanwhile.
pub fn handoff_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.parent().context("the executable has no folder")?.to_path_buf())
}

/// `s` as one command-line argument (Windows rules: backslashes are literal, except before a
/// quote, where they are doubled).
fn quote_arg(s: &str) -> String {
    let mut out = String::from('"');
    let mut slashes = 0;
    for c in s.chars() {
        if c == '\\' {
            slashes += 1;
        } else {
            if c == '"' {
                out.extend(std::iter::repeat_n('\\', slashes + 1));
            }
            slashes = 0;
        }
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// A file, folder or address as one argument of [`launch`], exactly as it is: cmd replaces `%NAME%` even
/// between quotes, and some variables hold a quote, after which the rest of a file's name would be run.
/// A quote within an address, which would do the same, is written `%22`.
pub fn quoted(target: &str) -> String {
    let target = target.trim_matches('"').replace('"', "%22");
    // (`%cd:~,%` is always empty: it keeps the `%` before it from starting a name.)
    format!("\"{}\"", target.replace('%', "%%cd:~,%"))
}

/// Run a command line through `cmd /C start`, with the user's normal rights, in their folder (as
/// Win+R does; a `/D` of their own wins).
pub fn launch(cmd: &str) -> Result<()> {
    spawn_unelevated(&format!("cmd.exe /C start \"\" /D \"%USERPROFILE%\" {cmd}"))
}

fn schtasks(args: &[&str]) -> Result<std::process::Output> {
    Ok(Command::new("schtasks.exe")
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()?)
}

/// schtasks writes its XML in UTF-16 when redirected, its messages in the OEM code page.
fn decode(b: &[u8]) -> String {
    if b.len() >= 2 && (b[..2] == [0xFF, 0xFE] || b.iter().skip(1).step_by(2).take(16).all(|&c| c == 0)) {
        let u: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u).trim_start_matches('\u{feff}').to_string()
    } else {
        String::from_utf8_lossy(b).into_owned()
    }
}

/// The task of this account.
#[derive(Debug, PartialEq)]
struct Task {
    name: String,
    /// It starts it at logon, not only when asked to.
    logon: bool,
    exe: PathBuf,
}

impl Task {
    /// Read the XML of task `name`, as Windows gives it back: without what has its default value.
    /// None if it is another account's.
    fn parse(name: &str, xml: &str, sid: &str) -> Option<Task> {
        let tag = |name: &str| {
            let (open, close) = (format!("<{name}>"), format!("</{name}>"));
            let start = xml.find(&open)? + open.len();
            let end = start + xml[start..].find(&close)?;
            Some(xml_unescape(xml[start..end].trim()))
        };
        // (The trigger's user may be a name, the one it runs as is the SID.)
        xml.contains(&format!("<UserId>{sid}</UserId>")).then_some(())?;
        Some(Task {
            name: name.to_string(),
            // (The trigger, or the whole task, turned off in the Task Scheduler.)
            logon: !xml.contains("<Enabled>false</Enabled>"),
            exe: PathBuf::from(tag("Command")?.trim_matches('"')),
        })
    }

    /// Does it start this very program?
    fn is_ours(&self) -> bool {
        std::env::current_exe().is_ok_and(|me| same_file(&me, &self.exe))
    }
}

fn task_name(sid: &str) -> String {
    format!("{TASK}-{sid}")
}

/// Task `name`, if it is the account's.
fn read_task(name: &str, sid: &str) -> Option<Task> {
    let out = schtasks(&["/Query", "/TN", name, "/XML"]).ok()?;
    out.status.success().then_some(())?;
    Task::parse(name, &decode(&out.stdout), sid)
}

/// The task of this account, that of an earlier version included. None when there is none.
fn task() -> Option<Task> {
    let sid = user_sid().ok()?;
    read_task(&task_name(&sid), &sid).or_else(|| read_task(TASK, &sid))
}

/// Does Wixen-Shell start with Windows, for this account?
pub fn enabled() -> bool {
    task().is_some_and(|t| t.logon)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn task_xml(exe: &Path, sid: &str, logon: bool) -> String {
    let dir = exe.parent().unwrap_or(Path::new("."));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Wixen-Shell - tiling window manager and desktop shell</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>{logon}</Enabled>
      <UserId>{sid}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{FROM_TASK}</Arguments>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#,
        exe = xml_escape(&exe.display().to_string()),
        dir = xml_escape(&dir.display().to_string()),
    )
}

/// Create (or replace) the task of this account for this executable, which starts it at logon or not.
/// Needs administrator rights. Also drops what earlier versions used.
pub fn set(logon: bool) -> Result<()> {
    if !is_elevated() {
        bail!("only an administrator can change how Wixen-Shell starts");
    }
    let exe = std::env::current_exe()?;
    // A task run with highest privileges must start a program a normal process cannot replace.
    if !is_installed(&exe) {
        bail!(
            "{} is not in Program Files: a normal process could replace it and get administrator rights",
            exe.display()
        );
    }
    let sid = user_sid()?;
    let name = task_name(&sid);
    let file = handoff_dir()?.join(format!("wixen-shell-task-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(task_xml(&exe, &sid, logon).encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(&file, bytes)?;
    let out = schtasks(&["/Create", "/TN", &name, "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    let out = out?;
    if !out.status.success() {
        bail!("schtasks /Create: {}", decode(&out.stderr).trim());
    }
    // What earlier versions used, only once the new task is there.
    remove_run_key();
    if read_task(TASK, &sid).is_some() {
        delete(TASK)?;
    }
    Ok(())
}

/// The task of this account for this executable, started at logon if the one there was: an update, or
/// a first start on this account.
pub fn keep() -> Result<()> {
    set(enabled())
}

/// Started by hand as administrator: from now on without a UAC prompt, if this is the installed
/// Wixen-Shell.
pub fn ensure() {
    let installed = std::env::current_exe().is_ok_and(|exe| is_installed(&exe));
    if !installed || task().is_some_and(|t| t.is_ours()) {
        return;
    }
    if let Err(e) = keep() {
        tracing::warn!("logon task: {e:#}");
    }
}

fn delete(name: &str) -> Result<()> {
    let out = schtasks(&["/Delete", "/TN", name, "/F"])?;
    if !out.status.success() {
        bail!("schtasks /Delete {name}: {}", decode(&out.stderr).trim());
    }
    Ok(())
}

/// The tasks of every account, for the uninstall: needs administrator rights.
pub fn remove() -> Result<()> {
    remove_run_key();
    let out = schtasks(&["/Query", "/FO", "CSV", "/NH"])?;
    for name in task_names(&decode(&out.stdout)) {
        delete(&name)?;
    }
    Ok(())
}

/// Wixen-Shell's tasks in the list of all of them (`"\name","next run","status"`, a line for each
/// trigger).
fn task_names(csv: &str) -> Vec<String> {
    let mut names: Vec<String> = csv
        .lines()
        .filter_map(|l| l.strip_prefix("\"\\")?.split('"').next())
        .filter(|n| *n == TASK || n.strip_prefix(TASK).is_some_and(|sid| sid.starts_with("-S-1-")))
        .map(str::to_string)
        .collect();
    names.dedup();
    names
}

/// The Program Files folder, from the shell (not `%ProgramFiles%`, which a normal process can override).
fn program_files() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0 as *const c_void));
        path.filter(|p| !p.as_os_str().is_empty())
    }
}

fn is_installed(exe: &Path) -> bool {
    program_files().is_some_and(|pf| is_under(exe, &pf))
}

/// Is `path` inside `dir`? Whole components, ignoring case, and never through `..`.
fn is_under(path: &Path, dir: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    !path.components().any(|c| c == std::path::Component::ParentDir) && lower(path).starts_with(lower(dir))
}

/// Start this program through its task: as administrator, without a UAC prompt. False if there is no
/// task for it, or if that failed.
pub fn run_task() -> bool {
    task()
        .filter(Task::is_ours)
        .is_some_and(|t| schtasks(&["/Run", "/TN", &t.name]).is_ok_and(|o| o.status.success()))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

/// Wait (up to `max`) for Explorer's taskbar: the logon task starts Wixen-Shell before the shell,
/// which would otherwise ignore the bars' reserved space and the tray icon, and give work
/// areas without the taskbar. True if the taskbar is there.
pub fn wait_for_shell(max: std::time::Duration) -> bool {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let start = std::time::Instant::now();
    let present = || unsafe { FindWindowW(w!("Shell_TrayWnd"), None).is_ok_and(|h| !h.is_invalid()) };
    if present() {
        return true;
    }
    tracing::info!("waiting for the taskbar (Explorer)...");
    while start.elapsed() < max {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if present() {
            // Let Explorer settle the work areas (taskbar size) before reading them.
            std::thread::sleep(std::time::Duration::from_millis(1500));
            tracing::info!("taskbar up after {:.1} s", start.elapsed().as_secs_f64());
            return true;
        }
    }
    tracing::warn!("no taskbar after {} s: starting anyway", max.as_secs());
    false
}

/// Has the desktop shell started less than `secs` ago (or not at all)? I.e. the session is
/// still starting up.
pub fn session_starting(secs: u64) -> bool {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows::Win32::System::Threading::{GetProcessTimes, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
        if pid == 0 {
            return true;
        }
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let (mut created, mut a, mut b, mut c) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let ok = GetProcessTimes(p, &mut created, &mut a, &mut b, &mut c).is_ok();
        let _ = CloseHandle(p);
        let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        let now = GetSystemTimeAsFileTime();
        ok && ft(now).saturating_sub(ft(created)) < secs * 10_000_000
    }
}

/// Is a Wixen-Shell already running in this session (its single-instance mutex exists)?
pub fn instance_running() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, w!("Local\\wixen-shell-instance")) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            // Owned by an elevated Wixen-Shell.
            Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        }
    }
}

/// The former autostart (`HKCU\...\Run` value), replaced by the task.
pub fn remove_run_key() {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            KEY_SET_VALUE,
            &mut key,
        )
        .is_ok()
        {
            let _ = RegDeleteValueW(key, w!("Wixen-Shell"));
            let _ = RegCloseKey(key);
        }
    }
}

/// `wixen-shell autostart on|off|status`, and for the setup `keep` (an update) and `remove`.
pub fn cli(arg: Option<&str>) -> Result<()> {
    match arg {
        Some("on") => set(true)?,
        Some("off") => set(false)?,
        Some("keep") => keep()?,
        Some("remove") => remove()?,
        Some("status") | None => {}
        Some(other) => bail!("autostart: unknown argument {other} (on | off | status)"),
    }
    match task() {
        Some(t) => println!(
            "autostart: {} (scheduled task '{}' -> {})",
            if t.logon { "on" } else { "off" },
            t.name,
            t.exe.display()
        ),
        None => println!("autostart: off (no scheduled task)"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_arg_follows_windows_rules() {
        assert_eq!(quote_arg("notepad.exe"), r#""notepad.exe""#);
        assert_eq!(quote_arg(r#"/C start "" x"#), r#""/C start \"\" x""#);
        // A trailing backslash would escape the closing quote: doubled.
        assert_eq!(quote_arg(r"C:\dir\"), r#""C:\dir\\""#);
        assert_eq!(quote_arg(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(quote_arg(""), r#""""#);
    }

    #[test]
    fn a_file_name_is_never_a_command() {
        use std::os::windows::process::CommandExt;
        // (A file's name holds no quote, an address may.)
        for name in [
            "https://example.com/?a=\"b\"&c=\"d e\".",
            "C:\\x\\100% sure.txt",
            "C:\\x\\%OS%.txt",
            "C:\\x\\%CMDCMDLINE:~-1%&echo run&.txt",
            "C:\\x\\a & b (1), c^d!.txt",
            "https://example.com/?q=a%20b%20c",
        ] {
            let mut cmd = Command::new("cmd.exe");
            cmd.raw_arg(format!("/C echo {}", quoted(name)))
                .creation_flags(NO_WINDOW);
            let out = cmd.output().unwrap().stdout;
            let whole = format!("\"{}\"", name.replace('"', "%22"));
            assert_eq!(String::from_utf8_lossy(&out).trim(), whole);
        }
    }

    #[test]
    fn a_launched_program_starts_as_from_the_desktop() {
        // (None on a build server.)
        if unsafe { GetShellWindow() }.is_invalid() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("wixen-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (script, out) = (dir.join("x.cmd"), dir.join("out.txt"));
        let text = "@echo %CD%[%WIXEN_TEST_OLD%]> \"%~dp0tmp\"\r\n@move \"%~dp0tmp\" \"%~dp0out.txt\"\r\n@exit\r\n";
        std::fs::write(&script, text).unwrap();
        // In the environment of this process only.
        std::env::set_var("WIXEN_TEST_OLD", "old");
        launch(&format!("/B {}", quoted(&script.to_string_lossy()))).unwrap();
        for _ in 0..100 {
            if out.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let got = std::fs::read_to_string(&out).unwrap();
        assert_eq!(got.trim(), format!("{}[]", std::env::var("USERPROFILE").unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_to_run_stay_out_of_temp() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(handoff_dir().unwrap(), exe.parent().unwrap());
    }

    const SID: &str = "S-1-5-21-1-2-3-1001";

    #[test]
    fn a_task_reads_back() {
        let exe = Path::new(r"C:\Program Files\Wixen & Shell\wixen-shell.exe");
        for logon in [true, false] {
            let xml = task_xml(exe, SID, logon);
            let t = Task::parse("x", &xml, SID).unwrap();
            assert_eq!((t.logon, t.exe.as_path()), (logon, exe));
            assert_eq!(Task::parse("x", &xml, "S-1-5-21-1-2-3-1002"), None);
        }
    }

    /// As Windows gives it back: no default value, in another order, the trigger's user by its name.
    #[test]
    fn a_task_of_an_earlier_version() {
        let xml = format!(
            r"<Task><Principals><Principal id='Author'><UserId>{SID}</UserId></Principal></Principals>
            <Triggers><LogonTrigger><UserId>PC\me</UserId></LogonTrigger></Triggers>
            <Actions><Exec><Command>C:\x\wixen-shell.exe</Command></Exec></Actions></Task>"
        );
        let t = Task::parse(TASK, &xml, SID).unwrap();
        assert!(t.logon && !t.is_ours());
    }

    #[test]
    fn only_our_tasks_are_removed() {
        let csv = "\"\\Wixen-Shell\",\"N/A\",\"Ready\"\r\n\
                   \"\\Wixen-Shell-S-1-5-21-1-2-3-1001\",\"N/A\",\"Ready\"\r\n\
                   \"\\Wixen-Shell-S-1-5-21-1-2-3-1001\",\"N/A\",\"Ready\"\r\n\
                   \"\\Wixen-Shell backup\",\"N/A\",\"Ready\"\r\n\
                   \"\\Microsoft\\Wixen-Shell\",\"N/A\",\"Ready\"\r\n";
        assert_eq!(task_names(csv), ["Wixen-Shell", "Wixen-Shell-S-1-5-21-1-2-3-1001"]);
    }

    #[test]
    fn is_under_program_files() {
        let pf = Path::new(r"C:\Program Files");
        assert!(is_under(Path::new(r"C:\Program Files\Wixen-Shell\wixen-shell.exe"), pf));
        assert!(is_under(Path::new(r"c:\program files\Wixen-Shell\wixen-shell.exe"), pf));
        assert!(!is_under(
            Path::new(r"C:\Program Files (x86)\Wixen-Shell\wixen-shell.exe"),
            pf
        ));
        assert!(!is_under(
            Path::new(r"C:\Program Files\..\Users\me\wixen-shell.exe"),
            pf
        ));
        assert!(!is_under(
            Path::new(r"C:\Users\me\AppData\Local\Programs\Wixen-Shell\wixen-shell.exe"),
            pf
        ));
    }
}
