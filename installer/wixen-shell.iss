; Wixen-Shell installer (Inno Setup 6), per machine, as administrator.
; Built by installer\build.ps1, which passes the version: ISCC /DAppVersion=x.y.z wixen-shell.iss
;
; Like install.ps1: stops a running Wixen-Shell cleanly (wxm dispatch exit puts every window
; back), installs in Program Files, adds that folder to the PATH, creates a Start menu shortcut,
; creates the task that runs Wixen-Shell as administrator (with Windows or not) and starts it.
; The configuration (%APPDATA%\Wixen-Shell) is never touched, uninstall included: Wixen-Shell
; writes it at its first start, its menus in the language chosen here, which [Registry] keeps.

#ifndef AppVersion
  #error Pass the version: ISCC /DAppVersion=x.y.z (installer\build.ps1 does)
#endif
#define Root ".."

[Setup]
; Never change AppId: it ties every version to the same installation (updates, uninstall).
AppId={{00B42900-3580-42BF-BDD0-4A2C06DE8D89}
AppName=Wixen-Shell
AppVersion={#AppVersion}
AppVerName=Wixen-Shell {#AppVersion}
AppPublisher=Wixen-Shell
DefaultDirName={autopf}\Wixen-Shell
; The administrator task only starts a program a normal process cannot replace:
; the folder stays in Program Files.
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Windows 11.
MinVersion=10.0.22000
ChangesEnvironment=yes
; Wixen-Shell is stopped by [Code] (wxm dispatch exit puts every window back), not by the
; Restart Manager.
CloseApplications=no
SetupIconFile={#Root}\assets\wixen.ico
UninstallDisplayIcon={app}\wixen-shell.exe
UninstallDisplayName=Wixen-Shell
OutputDir={#Root}\target\installer
OutputBaseFilename=Wixen-Shell-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[CustomMessages]
en.Autostart=Start with Windows
fr.Autostart=Démarrer avec Windows
en.Launch=Start Wixen-Shell
fr.Launch=Lancer Wixen-Shell
en.Comment=Tiling window manager and desktop shell
fr.Comment=Gestionnaire de fenêtres en mosaïque et shell de bureau
en.StillRunning=Wixen-Shell is still running: quit it from its tray menu, then try again.
fr.StillRunning=Wixen-Shell est toujours en cours d'exécution : quittez-le depuis son menu dans la zone de notification, puis réessayez.

[Tasks]
Name: "autostart"; Description: "{cm:Autostart}"

[Files]
Source: "{#Root}\target\release\wixen-shell.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\target\release\wxm.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\config\wixen-shell.conf"; DestDir: "{app}"; DestName: "wixen-shell.default.conf"; Flags: ignoreversion

[InstallDelete]
; Left by an install made with install.ps1.
Type: files; Name: "{app}\README.md"

[Icons]
Name: "{autoprograms}\Wixen-Shell"; Filename: "{app}\wixen-shell.exe"; WorkingDir: "{app}"; Comment: "{cm:Comment}"

[Registry]
; The setup's language: the default configuration's menus and language (also when replaced).
Root: HKLM; Subkey: "Software\Wixen-Shell"; ValueType: string; ValueName: "Language"; ValueData: "{language}"; Flags: uninsdeletekey
; wxm everywhere. Removed from the PATH by [Code] on uninstall (never the whole value).
Root: HKLM; Subkey: "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
; Elevated (as Setup): the task runs Wixen-Shell with the highest rights, without a UAC prompt.
; A silent update keeps its start with Windows: the choice ticked at the last setup may have been changed in the tray menu since.
Filename: "{app}\wixen-shell.exe"; Parameters: "autostart on"; Tasks: autostart; Check: not SilentUpdate; Flags: runhidden
Filename: "{app}\wixen-shell.exe"; Parameters: "autostart off"; Tasks: not autostart; Check: not SilentUpdate; Flags: runhidden
Filename: "{app}\wixen-shell.exe"; Parameters: "autostart keep"; Check: SilentUpdate; Flags: runhidden
; Screen sharing (port 52770) from private and domain networks only; deleted first: no duplicate on update.
; Public ones are blocked: without a rule for them, Windows asks at each update, as its answer is deleted too.
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Wixen-Shell"""; Flags: runhidden
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""Wixen-Shell"" dir=in action=allow program=""{app}\wixen-shell.exe"" protocol=tcp localport=52770 profile=private,domain enable=yes"; Flags: runhidden
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""Wixen-Shell"" dir=in action=allow program=""{app}\wixen-shell.exe"" protocol=udp localport=52770 profile=private,domain enable=yes"; Flags: runhidden
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""Wixen-Shell"" dir=in action=block program=""{app}\wixen-shell.exe"" profile=public enable=yes"; Flags: runhidden
; Started with normal rights, Wixen-Shell restarts itself through its task.
; Not skipped when silent: a silent update starts it again.
Filename: "{app}\wixen-shell.exe"; Description: "{cm:Launch}"; Flags: postinstall nowait runasoriginaluser

[UninstallDelete]
; The last update, downloaded there by Wixen-Shell.
Type: files; Name: "{app}\Wixen-Shell-Setup.exe"

[UninstallRun]
; The uninstall also runs what the earlier versions' setups had here, but for a RunOnceId it has already met:
; "AutostartOff", as in 0.6.2, or its "autostart off" would make the task again after this one.
Filename: "{app}\wixen-shell.exe"; Parameters: "autostart remove"; Flags: runhidden; RunOnceId: "AutostartOff"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""Wixen-Shell"""; Flags: runhidden; RunOnceId: "FirewallRule"

[Code]
const
  EnvKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

var
  Installed: Boolean;

function SilentUpdate: Boolean;
begin
  Result := WizardSilent and Installed;
end;

function IsRunning: Boolean;
var
  Code: Integer;
begin
  // find succeeds (0) only when tasklist lists the process.
  Result := Exec(ExpandConstant('{cmd}'),
    '/C tasklist /NH /FI "IMAGENAME eq wixen-shell.exe" | find /I "wixen-shell.exe"',
    '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;

// Quit Wixen-Shell the way its tray menu does (windows and Windows settings put back).
function StopWixen: Boolean;
var
  Code, I: Integer;
  Wxm: String;
begin
  Result := True;
  if not IsRunning then Exit;
  Wxm := ExpandConstant('{app}\wxm.exe');
  if FileExists(Wxm) then
    Exec(Wxm, 'dispatch exit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  // About 25 s: 0.6.2 and before may take more than 10 to stop, waiting for programs slow to answer.
  for I := 1 to 60 do
  begin
    if not IsRunning then Exit;
    Sleep(250);
  end;
  // Last resort; the next start rescues windows left off-screen.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM wixen-shell.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Sleep(500);
  Result := not IsRunning;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  // Before the files are copied.
  Installed := FileExists(ExpandConstant('{app}\wixen-shell.exe'));
  if StopWixen then
    Result := ''
  else
    Result := CustomMessage('StillRunning');
end;

function InitializeUninstall: Boolean;
begin
  Result := StopWixen;
  if not Result then
    MsgBox(CustomMessage('StillRunning'), mbError, MB_OK);
end;

function NeedsAddPath(Dir: String): Boolean;
var
  Path: String;
begin
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Path) then
    Result := True
  else
    Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

procedure RemovePath(Dir: String);
var
  Path: String;
  P: Integer;
begin
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Path) then Exit;
  Path := ';' + Path + ';';
  P := Pos(';' + Uppercase(Dir) + ';', Uppercase(Path));
  if P = 0 then Exit;
  Delete(Path, P, Length(Dir) + 1);
  RegWriteExpandStringValue(HKLM, EnvKey, 'Path', Copy(Path, 2, Length(Path) - 2));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemovePath(ExpandConstant('{app}'));
end;
