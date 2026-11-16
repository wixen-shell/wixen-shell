<#
.SYNOPSIS
  Install, update or uninstall Wixen-Shell for the current user.

.DESCRIPTION
  Install / update (run from a normal, non-elevated PowerShell):
    - builds the release binaries (cargo build --release)
    - stops a running Wixen-Shell cleanly (wxm dispatch exit: windows and Windows settings are restored)
    - copies wixen-shell.exe and wxm.exe to %LOCALAPPDATA%\Programs\Wixen-Shell
    - adds that folder to the user PATH (wxm available everywhere)
    - creates a Start menu shortcut
    - starts Wixen-Shell with Windows through a scheduled task (logon trigger, starts right away,
      unlike the Run key), unless -NoAutostart. By default the task runs Wixen-Shell as administrator
      (one UAC prompt, during the install only) so it can also manage administrator windows;
      what Wixen-Shell launches (exec, binds) keeps normal rights. -NoAdmin: normal rights.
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

# Everything that names one installation: the current one and the one under the former name.
$current = @{
    Name     = 'Wixen-Shell'
    Process  = 'wixen-shell'
    Ctl      = 'wxm.exe'
    Task     = 'Wixen-Shell'
    Dest     = Join-Path $env:LOCALAPPDATA 'Programs\Wixen-Shell'
    Shortcut = Join-Path $startMenu 'Wixen-Shell.lnk'
}
$legacy = @{
    Name     = 'hyprwin'
    Process  = 'hyprwin'
    Ctl      = 'hyprctl.exe'
    Task     = 'hyprwin'
    Dest     = Join-Path $env:LOCALAPPDATA 'Programs\hyprwin'
    Shortcut = Join-Path $startMenu 'hyprwin.lnk'
}
$dest = $current.Dest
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

function Stop-App($App) {
    if (-not (Test-Running $App)) { return }
    Write-Host "Stopping the running $($App.Name)..."
    $ctl = @((Join-Path $App.Dest $App.Ctl), (Join-Path $repo "target\release\$($App.Ctl)")) |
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

# `<exe> autostart on|admin|off` (the scheduled task), elevated if asked. Returns the exit code.
function Invoke-Autostart($App, [string]$Mode, [switch]$Elevated) {
    $exe = Join-Path $App.Dest "$($App.Process).exe"
    $p = @{ FilePath = $exe; ArgumentList = @('autostart', $Mode); Wait = $true; PassThru = $true }
    if ($Elevated) { $p.Verb = 'RunAs'; $p.WindowStyle = 'Hidden' } else { $p.NoNewWindow = $true }
    try { return (Start-Process @p).ExitCode } catch { Write-Warning "$_"; return 1 }
}

function Remove-Autostart($App) {
    Remove-ItemProperty -Path $runKey -Name $App.Name -ErrorAction SilentlyContinue
    if (-not (Test-Task $App)) { return }
    if (Test-Path (Join-Path $App.Dest "$($App.Process).exe")) {
        if ((Invoke-Autostart $App off) -eq 0 -and -not (Test-Task $App)) { return }
        # A task made by an elevated install may need an elevated prompt to be removed.
        if ((Invoke-Autostart $App off -Elevated) -eq 0 -and -not (Test-Task $App)) { return }
    }
    $null = Invoke-Schtasks /Delete /TN $App.Task /F
    if (Test-Task $App) { Write-Warning "Could not delete the '$($App.Task)' scheduled task (Task Scheduler)." }
}

function Set-UserPath([string]$Folder, [switch]$Remove) {
    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    $parts = @($path -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ne $Folder.TrimEnd('\')) })
    if (-not $Remove) { $parts += $Folder }
    [Environment]::SetEnvironmentVariable('Path', ($parts -join ';'), 'User')
}

function Remove-App($App) {
    Stop-App $App
    Remove-Autostart $App
    Remove-Item $App.Shortcut -ErrorAction SilentlyContinue
    Set-UserPath $App.Dest -Remove
    Remove-Item $App.Dest -Recurse -Force -ErrorAction SilentlyContinue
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
    $installed = (Test-Path $legacy.Dest) -or (Test-Task $legacy) -or (Test-Running $legacy)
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

New-Item -ItemType Directory -Force $dest | Out-Null
foreach ($f in 'wixen-shell.exe', 'wxm.exe') {
    Copy-Item (Join-Path $repo "target\release\$f") (Join-Path $dest $f) -Force
}
Copy-Item (Join-Path $repo 'README.md') $dest -Force
Copy-Item (Join-Path $repo 'config\wixen-shell.conf') (Join-Path $dest 'wixen-shell.default.conf') -Force

Set-UserPath $dest

$ws = New-Object -ComObject WScript.Shell
$lnk = $ws.CreateShortcut($current.Shortcut)
$lnk.TargetPath = Join-Path $dest 'wixen-shell.exe'
$lnk.WorkingDirectory = $dest
$lnk.Description = 'Wixen-Shell - tiling window manager'
$lnk.Save()

$admin = $false
if ($NoAutostart) {
    Remove-Autostart $current
} else {
    Remove-ItemProperty -Path $runKey -Name $current.Name -ErrorAction SilentlyContinue
    if (-not $NoAdmin) {
        Write-Host 'Creating the logon task as administrator (UAC prompt)...'
        $null = Invoke-Autostart $current admin -Elevated
        $admin = (Test-Task $current) -and ((& schtasks.exe /Query /TN $current.Task /XML) -match 'HighestAvailable')
        if (-not $admin) { Write-Warning 'Elevation refused or failed: Wixen-Shell will run with normal rights.' }
    }
    if (-not $admin) {
        # A former administrator task can only be replaced from an elevated prompt.
        if ((Invoke-Autostart $current on) -ne 0) {
            Remove-Autostart $current
            if ((Invoke-Autostart $current on) -ne 0) { throw 'could not create the logon task' }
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
