<#
.SYNOPSIS
  Install, update or uninstall Wixen-Shell for the current user.

.DESCRIPTION
  Install / update (run from a normal, non-elevated PowerShell):
    - builds the release binaries (cargo build --release)
    - stops a running Wixen-Shell cleanly (wxm dispatch exit: windows and Windows settings are restored)
    - copies wixen-shell.exe and wxm.exe to %ProgramFiles%\Wixen-Shell (administrator task: a folder
      a normal process cannot write to), or to %LOCALAPPDATA%\Programs\Wixen-Shell (normal rights)
    - adds that folder to the user PATH (wxm available everywhere)
    - creates a Start menu shortcut
    - starts Wixen-Shell with Windows through a scheduled task (logon trigger, starts right away,
      unlike the Run key), unless -NoAutostart. By default the task runs Wixen-Shell as administrator
      (one UAC prompt, during the install only) so it can also manage administrator windows;
      what Wixen-Shell launches (exec, binds) keeps normal rights. -NoAdmin: normal rights.
      UAC prompt refused: the install stops and nothing changes (no silent switch to -NoAdmin).
    - launches Wixen-Shell
  Your configuration (%APPDATA%\Wixen-Shell\wixen-shell.conf) is never touched.

  An installation made under the project's former name (hyprwin) is removed, and its
  configuration copied to the new folder (the old folder %APPDATA%\hyprwin is kept).

.EXAMPLE
  .\install.ps1                 # install or update (Wixen-Shell as administrator)
  .\install.ps1 -NoAdmin        # same, Wixen-Shell with normal rights (no UAC prompt)
  .\install.ps1 -NoAutostart    # install without starting with Windows (normal rights)
  .\install.ps1 -Uninstall      # remove everything except the configuration
#>
param(
    [switch]$Uninstall,
    [switch]$NoAutostart,
    [switch]$NoAdmin,
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$userDest = Join-Path $env:LOCALAPPDATA 'Programs\Wixen-Shell'
# From the shell, not $env:ProgramFiles, which a normal process can override.
$adminDest = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Wixen-Shell'

# Everything that names one installation: the current one and the one under the former name.
$current = @{
    Name     = 'Wixen-Shell'
    Process  = 'wixen-shell'
    Ctl      = 'wxm.exe'
    Task     = 'Wixen-Shell'
    Dests    = @($userDest, $adminDest)
    Shortcut = Join-Path $startMenu 'Wixen-Shell.lnk'
}
$legacy = @{
    Name     = 'hyprwin'
    Process  = 'hyprwin'
    Ctl      = 'hyprctl.exe'
    Task     = 'hyprwin'
    Dests    = @(Join-Path $env:LOCALAPPDATA 'Programs\hyprwin')
    Shortcut = Join-Path $startMenu 'hyprwin.lnk'
}
# Installed files and where they come from.
$files = [ordered]@{
    'wixen-shell.exe'          = Join-Path $repo 'target\release\wixen-shell.exe'
    'wxm.exe'                  = Join-Path $repo 'target\release\wxm.exe'
    'README.md'                = Join-Path $repo 'README.md'
    'wixen-shell.default.conf' = Join-Path $repo 'config\wixen-shell.conf'
}
$dataDir = Join-Path $env:APPDATA 'Wixen-Shell'
$legacyDataDir = Join-Path $env:APPDATA 'hyprwin'

function Test-Running($App) { [bool](Get-Process $App.Process -ErrorAction SilentlyContinue) }

# schtasks.exe with its output discarded; returns its exit code. (Windows PowerShell turns a native
# command's stderr into a terminating error under $ErrorActionPreference = 'Stop'.)
function Invoke-Schtasks {
    $eap = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
    & schtasks.exe @args 2>&1 | Out-Null
    $code = $LASTEXITCODE
    $ErrorActionPreference = $eap
    return $code
}

function Test-Task($App) { (Invoke-Schtasks /Query /TN $App.Task) -eq 0 }

# A path for cmd.exe (Windows paths cannot contain '"').
function Format-Quoted([string]$Text) { '"' + $Text + '"' }

# A cmd.exe command line run as administrator (UAC prompt). Returns its exit code (1 if refused).
# (cmd, not PowerShell: an elevated PowerShell takes seconds to start.)
function Invoke-Elevated([string]$Command) {
    $p = @{
        FilePath     = 'cmd.exe'
        ArgumentList = "/d /s /c `"$Command`""
        Verb         = 'RunAs'; WindowStyle = 'Hidden'; Wait = $true; PassThru = $true
    }
    try { return (Start-Process @p).ExitCode } catch { Write-Warning "$_"; return 1 }
}

# Delete an installation folder; the one in Program Files needs an elevated prompt.
function Remove-Folder([string]$Folder) {
    Remove-Item $Folder -Recurse -Force -ErrorAction SilentlyContinue
    if ((Test-Path $Folder) -and $Folder -eq $adminDest) { $null = Invoke-Elevated "rmdir /s /q $(Format-Quoted $Folder)" }
    if (Test-Path $Folder) { Write-Warning "Could not delete $Folder." }
}

function Stop-App($App) {
    if (-not (Test-Running $App)) { return }
    Write-Host "Stopping the running $($App.Name)..."
    $ctl = @($App.Dests | ForEach-Object { Join-Path $_ $App.Ctl }) + (Join-Path $repo "target\release\$($App.Ctl)") |
        Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($ctl) {
        $eap = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & $ctl dispatch exit 2>&1 | Out-Null
        $ErrorActionPreference = $eap
    }
    for ($i = 0; $i -lt 50 -and (Test-Running $App); $i++) { Start-Sleep -Milliseconds 100 }
    if (Test-Running $App) {
        # Last resort; the next start rescues windows left off-screen.
        # (An elevated instance can only be ended through its task from here.)
        $null = Invoke-Schtasks /End /TN $App.Task
        try { Get-Process $App.Process -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction Stop } catch {}
        Start-Sleep -Milliseconds 300
        if (Test-Running $App) {
            throw "$($App.Name) is still running: quit it (tray menu) and run the install again."
        }
    }
}

# `<exe> autostart on` (the scheduled task, normal rights). Returns the exit code.
function Invoke-Autostart([string]$Exe, [string]$Mode) {
    $p = @{ FilePath = $Exe; ArgumentList = @('autostart', $Mode); Wait = $true; PassThru = $true; NoNewWindow = $true }
    try { return (Start-Process @p).ExitCode } catch { Write-Warning "$_"; return 1 }
}

# Remove the logon task. `$Also`: more cmd.exe commands needing administrator rights, run in
# the same UAC prompt.
function Remove-Autostart($App, [string[]]$Also) {
    Remove-ItemProperty -Path $runKey -Name $App.Name -ErrorAction SilentlyContinue
    if (Test-Task $App) { $null = Invoke-Schtasks /Delete /TN $App.Task /F }
    # A task made by an elevated install needs an elevated prompt to be removed: schtasks itself,
    # never an installed wixen-shell.exe (one in %LOCALAPPDATA% could have been replaced).
    $steps = @($Also | Where-Object { $_ })
    if (Test-Task $App) { $steps += "%SystemRoot%\System32\schtasks.exe /Delete /TN $(Format-Quoted $App.Task) /F" }
    if ($steps) { $null = Invoke-Elevated ($steps -join ' & ') }
    if (Test-Task $App) { Write-Warning "Could not delete the '$($App.Task)' scheduled task (Task Scheduler)." }
}

function Set-UserPath([string]$Folder, [switch]$Remove) {
    # The raw value, %VARIABLES% as they are: [Environment]::GetEnvironmentVariable expands them,
    # and writing that back would fix them for good (e.g. %USERPROFILE%, %JAVA_HOME%).
    $path = (Get-Item 'HKCU:\Environment').GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    $parts = @($path -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ne $Folder.TrimEnd('\')) })
    if (-not $Remove) { $parts += $Folder }
    $new = $parts -join ';'
    if ($new -eq $path) { return }
    Set-ItemProperty 'HKCU:\Environment' -Name Path -Value $new -Type ExpandString
    # Tell running programs (Explorer, new terminals) the environment changed: .NET broadcasts
    # WM_SETTINGCHANGE "Environment" on any user variable change, even removing one that is absent.
    [Environment]::SetEnvironmentVariable('WIXEN_SHELL_INSTALL', $null, 'User')
}

function Remove-App($App) {
    Stop-App $App
    Remove-Item $App.Shortcut -ErrorAction SilentlyContinue
    foreach ($d in $App.Dests) {
        Set-UserPath $d -Remove
        Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
    }
    # Program Files needs administrator rights: in the task's UAC prompt.
    $folders = $App.Dests | Where-Object { $_ -eq $adminDest -and (Test-Path $_) } |
        ForEach-Object { "rmdir /s /q $(Format-Quoted $_)" }
    Remove-Autostart $App $folders
    foreach ($d in $App.Dests | Where-Object { Test-Path $_ }) { Write-Warning "Could not delete $d." }
}

# The configuration of the former name, with its options and wording renamed.
function Convert-LegacyConfig([string]$Text) {
    $Text `
        -creplace '(?m)^(\s*)hyprwin(\s*\{)', '${1}wixen${2}' `
        -creplace 'hyprwin:(?=[a-z_])', 'wixen:' `
        -creplace '(windows_effects\s*=\s*)hyprwin', '${1}standard' `
        -creplace '\bhyprctl\b', 'wxm' `
        -creplace '\bhyprwin\b', 'Wixen-Shell'
}

# Remove an installation made under the former name and copy its data, once.
function Move-LegacyInstall {
    $installed = (Test-Path $legacy.Dests[0]) -or (Test-Task $legacy) -or (Test-Running $legacy)
    if ($installed) {
        Write-Host 'Removing the installation made under the former name (hyprwin)...'
        Remove-App $legacy
    }
    # Keyed on the config file, not the folder: a test run may already have created the folder.
    # A config identical to the default one was written by a first start: it holds nothing of the user's.
    $config = Join-Path $dataDir 'wixen-shell.conf'
    $default = Join-Path $repo 'config\wixen-shell.conf'
    $pristine = (Test-Path $config) -and ((Get-FileHash $config).Hash -eq (Get-FileHash $default).Hash)
    if ($pristine) { Remove-Item $config }
    if ((Test-Path $legacyDataDir) -and -not (Test-Path $config)) {
        Write-Host "Copying the configuration from $legacyDataDir to $dataDir..."
        New-Item -ItemType Directory -Force $dataDir | Out-Null
        $utf8 = New-Object System.Text.UTF8Encoding($false)
        foreach ($file in Get-ChildItem $legacyDataDir -File | Where-Object { $_.Extension -ne '.log' }) {
            $target = Join-Path $dataDir ($file.Name -creplace '^hyprwin', 'wixen-shell')
            if (Test-Path $target) { continue }
            if ($file.Name -like 'hyprwin.conf*') {
                $text = [IO.File]::ReadAllText($file.FullName, $utf8)
                [IO.File]::WriteAllText($target, (Convert-LegacyConfig $text), $utf8)
            } else {
                Copy-Item $file.FullName $target
            }
        }
        Write-Host "  (the old folder $legacyDataDir is kept: delete it once everything works)"
    }
}

if ($Uninstall) {
    Remove-App $current
    Write-Host "Wixen-Shell uninstalled (configuration kept in $dataDir)."
    return
}

if (-not $NoBuild) {
    Write-Host 'Building (release)...'
    Push-Location $repo
    try {
        $cargo = Get-Command cargo -ErrorAction SilentlyContinue
        if (-not $cargo) { $cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
        # cargo reports progress on stderr: not an error for PowerShell.
        $eap = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & $cargo build --release 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
        $ErrorActionPreference = $eap
        if ($code -ne 0) { throw 'cargo build failed' }
    } finally { Pop-Location }
}

Move-LegacyInstall
Stop-App $current

$admin = $false
if (-not $NoAutostart -and -not $NoAdmin) {
    Write-Host "Installing in $adminDest with an administrator logon task (UAC prompt)..."
    $copy = foreach ($f in $files.Keys) {
        "copy /y $(Format-Quoted $files[$f]) $(Format-Quoted (Join-Path $adminDest $f)) >nul"
    }
    $dir = Format-Quoted $adminDest
    $exe = Format-Quoted (Join-Path $adminDest 'wixen-shell.exe')
    # Each step only if the previous one worked; the exit code is the last one's.
    $admin = (Invoke-Elevated ("(if not exist $dir mkdir $dir) && " + ($copy -join ' && ') +
        " && $exe autostart admin")) -eq 0
    if (-not $admin) {
        # No fallback to normal rights: that install is chosen with -NoAdmin, never by surprise.
        $old = $current.Dests | ForEach-Object { Join-Path $_ 'wixen-shell.exe' } | Where-Object { Test-Path $_ } |
            Select-Object -First 1
        if ($old) { Start-Process $old }
        throw 'Elevation refused or failed: nothing was changed. For an install with normal rights: .\install.ps1 -NoAdmin'
    }
}
$dest = if ($admin) { $adminDest } else { $userDest }
if (-not $admin) {
    New-Item -ItemType Directory -Force $dest | Out-Null
    foreach ($f in $files.Keys) { Copy-Item $files[$f] (Join-Path $dest $f) -Force }
}
# A former installation made with the other rights.
$other = if ($admin) { $userDest } else { $adminDest }
Set-UserPath $other -Remove
if (Test-Path $other) { Remove-Folder $other }

Set-UserPath $dest

$ws = New-Object -ComObject WScript.Shell
$lnk = $ws.CreateShortcut($current.Shortcut)
$lnk.TargetPath = Join-Path $dest 'wixen-shell.exe'
$lnk.WorkingDirectory = $dest
$lnk.Description = 'Wixen-Shell - tiling window manager'
$lnk.Save()

if ($NoAutostart) {
    Remove-Autostart $current
} else {
    Remove-ItemProperty -Path $runKey -Name $current.Name -ErrorAction SilentlyContinue
    if (-not $admin) {
        $exe = Join-Path $dest 'wixen-shell.exe'
        # A former administrator task can only be replaced from an elevated prompt.
        if ((Invoke-Autostart $exe on) -ne 0) {
            Remove-Autostart $current
            if ((Invoke-Autostart $exe on) -ne 0) { throw 'could not create the logon task' }
        }
    }
}

# Started by hand, Wixen-Shell restarts itself through an administrator task (no UAC prompt).
Start-Process (Join-Path $dest 'wixen-shell.exe')
Write-Host ''
Write-Host "Wixen-Shell installed in $dest and started$(if ($admin) { ' as administrator' })."
if (-not $NoAutostart) {
    Write-Host "It will start with Windows through the '$($current.Task)' scheduled task (change it from the tray menu)."
}
Write-Host 'wxm is in your PATH (open a new terminal).'
Write-Host "Configuration: $dataDir\wixen-shell.conf"
