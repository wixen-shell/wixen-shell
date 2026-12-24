//! Start with Windows through a scheduled task (logon trigger), optionally elevated, and the
//! process helpers elevation needs.
//!
//! A task starts at logon right away, unlike the `HKCU\...\Run` key that Explorer works through
//! one entry at a time (behind Flow Launcher, OneDrive...). Elevated ("run with highest
//! privileges"), Wixen-Shell can also tile, move and receive keys over administrator windows, which
//! Windows (UIPI) refuses to a normal process. Everything Wixen-Shell launches (`exec`, tray "open")
//! still runs with the user's normal rights: see [`spawn_unelevated`].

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
    GetTokenInformation, TokenElevation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION,
    TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, InitializeProcThreadAttributeList, OpenProcess,
    OpenProcessToken, UpdateProcThreadAttribute, CREATE_NO_WINDOW, EXTENDED_STARTUPINFO_PRESENT,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_CREATE_PROCESS, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_PARENT_PROCESS,
    STARTUPINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

use crate::sys::win32::wide;

/// Task name (root folder of the Task Scheduler).
pub const TASK: &str = "Wixen-Shell";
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
pub fn spawn_unelevated(cmdline: &str, no_window: bool) -> Result<()> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
        if pid == 0 {
            bail!("no desktop shell (Explorer) to start it from");
        }
        let shell = OpenProcess(PROCESS_CREATE_PROCESS, false, pid).context("open Explorer")?;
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
                let flags = EXTENDED_STARTUPINFO_PRESENT
                    | if no_window {
                        CREATE_NO_WINDOW
                    } else {
                        Default::default()
                    };
                CreateProcessW(
                    None,
                    Some(PWSTR(cmd.as_mut_ptr())),
                    None,
                    None,
                    false,
                    flags,
                    None,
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
        let _ = CloseHandle(shell);
        r
    }
}

/// Start `file` as administrator, always through Windows' UAC prompt. From an elevated
/// Wixen-Shell it would be elevated silently (a shortcut someone replaced would get
/// administrator rights unseen): an unelevated `wixen-shell runas` asks for it instead.
pub fn run_as_admin(file: &str, params: &str) -> Result<()> {
    if !is_elevated() {
        return shell_runas(file, params);
    }
    let exe = std::env::current_exe()?;
    let line = [exe.to_string_lossy().as_ref(), "runas", file, params]
        .map(quote_arg)
        .join(" ");
    // Its UAC prompt may come to the front.
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX) };
    spawn_unelevated(&line, true)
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

/// Folder for a file this process then runs or reads with its own rights. `elevated`: next to the
/// executable (Program Files), as a normal process could replace it in `%TEMP%` meanwhile.
pub fn handoff_dir(elevated: bool) -> Result<PathBuf> {
    if !elevated {
        return Ok(std::env::temp_dir());
    }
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

/// Run a command line through `cmd /C start`, not elevated when Wixen-Shell is.
pub fn launch(cmd: &str) -> Result<()> {
    let line = format!("/C start \"\" {cmd}");
    if is_elevated() {
        spawn_unelevated(&format!("cmd.exe {line}"), true)
    } else {
        Command::new("cmd").raw_arg(line).creation_flags(NO_WINDOW).spawn()?;
        Ok(())
    }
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

/// The installed task: (elevated?, program it starts). None when there is no task.
pub fn task() -> Option<(bool, PathBuf)> {
    let out = schtasks(&["/Query", "/TN", TASK, "/XML"]).ok()?;
    if !out.status.success() {
        return None;
    }
    let xml = decode(&out.stdout);
    let tag = |name: &str| {
        let (open, close) = (format!("<{name}>"), format!("</{name}>"));
        let start = xml.find(&open)? + open.len();
        let end = start + xml[start..].find(&close)?;
        Some(xml_unescape(xml[start..end].trim()))
    };
    let admin = tag("RunLevel").is_some_and(|l| l == "HighestAvailable");
    let exe = PathBuf::from(tag("Command")?.trim_matches('"'));
    Some((admin, exe))
}

pub fn enabled() -> bool {
    task().is_some()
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

fn task_xml(exe: &Path, sid: &str, admin: bool) -> String {
    let dir = exe.parent().unwrap_or(Path::new("."));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Wixen-Shell - tiling window manager (starts at logon)</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{sid}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>{level}</RunLevel>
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
        level = if admin { "HighestAvailable" } else { "LeastPrivilege" },
        exe = xml_escape(&exe.display().to_string()),
        dir = xml_escape(&dir.display().to_string()),
    )
}

/// Create (or replace) the logon task for this executable, or delete it. `admin` needs an
/// elevated process. Also drops the old `HKCU\...\Run` entry.
pub fn set(on: bool, admin: bool) -> Result<()> {
    remove_run_key();
    if !on {
        if enabled() {
            let out = schtasks(&["/Delete", "/TN", TASK, "/F"])?;
            if !out.status.success() {
                bail!("schtasks /Delete: {}", decode(&out.stderr).trim());
            }
        }
        return Ok(());
    }
    if admin && !is_elevated() {
        bail!("an elevated Wixen-Shell is needed to start it as administrator");
    }
    let exe = std::env::current_exe()?;
    // A task run with highest privileges must start a program a normal process cannot replace.
    if admin && !program_files().is_some_and(|pf| is_under(&exe, &pf)) {
        bail!(
            "{} is not in Program Files: a normal process could replace it and get administrator rights",
            exe.display()
        );
    }
    let xml = task_xml(&exe, &user_sid()?, admin);
    let file = handoff_dir(is_elevated())?.join(format!("wixen-shell-task-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(&file, bytes)?;
    let out = schtasks(&["/Create", "/TN", TASK, "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    let out = out?;
    if !out.status.success() {
        bail!("schtasks /Create: {}", decode(&out.stderr).trim());
    }
    Ok(())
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

/// Is `path` inside `dir`? Whole components, ignoring case, and never through `..`.
fn is_under(path: &Path, dir: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    !path.components().any(|c| c == std::path::Component::ParentDir) && lower(path).starts_with(lower(dir))
}

/// Start the task now (elevated if it is, without a UAC prompt). False if that failed.
pub fn run_task() -> bool {
    schtasks(&["/Run", "/TN", TASK]).is_ok_and(|o| o.status.success())
}

/// Started by hand (shortcut, terminal...) while the logon task runs this same program
/// elevated: start it through the task instead, so Wixen-Shell always gets the same rights.
pub fn should_relaunch_elevated() -> bool {
    if is_elevated() {
        return false;
    }
    let Some((true, exe)) = task() else { return false };
    let Ok(me) = std::env::current_exe() else { return false };
    same_file(&me, &exe)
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

/// `wixen-shell autostart on|admin|off|status` (used by install.ps1).
pub fn cli(arg: Option<&str>) -> Result<()> {
    match arg {
        Some("on") => set(true, false)?,
        Some("admin") => set(true, true)?,
        Some("off") => set(false, false)?,
        Some("status") | None => {}
        Some(other) => bail!("autostart: unknown argument {other} (on | admin | off | status)"),
    }
    match task() {
        Some((admin, exe)) => {
            println!(
                "autostart: scheduled task '{TASK}' ({}) -> {}",
                if admin { "administrator" } else { "normal rights" },
                exe.display()
            )
        }
        None => println!("autostart: off"),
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
    fn elevated_files_stay_out_of_temp() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(handoff_dir(true).unwrap(), exe.parent().unwrap());
        assert_eq!(handoff_dir(false).unwrap(), std::env::temp_dir());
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
