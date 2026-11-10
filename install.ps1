<#
.SYNOPSIS
  Install, update or uninstall hyprwin for the current user.

.DESCRIPTION
  Install / update (run from a normal, non-elevated PowerShell):
    - builds the release binaries (cargo build --release)
    - stops a running hyprwin cleanly (hyprctl dispatch exit: windows and Windows settings are restored)
    - copies hyprwin.exe and hyprctl.exe to %LOCALAPPDATA%\Programs\hyprwin
    - adds that folder to the user PATH (hyprctl available everywhere)
    - creates a Start menu shortcut
    - starts hyprwin with Windows through a scheduled task (logon trigger, starts right away,
      unlike the Run key), unless -NoAutostart. By default the task runs hyprwin as administrator
      (one UAC prompt, during the install only) so it can also manage administrator windows;
      what hyprwin launches (exec, binds) keeps normal rights. -NoAdmin: normal rights.
    - launches hyprwin
  Your configuration (%APPDATA%\hyprwin\hyprwin.conf) is never touched.

.EXAMPLE
  .\install.ps1                 # install or update (hyprwin as administrator)
  .\install.ps1 -NoAdmin        # same, hyprwin with normal rights (no UAC prompt)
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
$dest = Join-Path $env:LOCALAPPDATA 'Programs\hyprwin'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$shortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\hyprwin.lnk'

function Stop-Hyprwin {
    if (-not (Get-Process hyprwin -ErrorAction SilentlyContinue)) { return }
    Write-Host 'Stopping the running hyprwin...'
    $ctl = @("$dest\hyprctl.exe", "$repo\target\release\hyprctl.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if ($ctl) {
        $eap = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & $ctl dispatch exit 2>&1 | Out-Null
        $ErrorActionPreference = $eap
    }
    for ($i = 0; $i -lt 50 -and (Get-Process hyprwin -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 100 }
    if (Get-Process hyprwin -ErrorAction SilentlyContinue) {
        # Last resort; the next start rescues windows left off-screen.
        # (An elevated hyprwin can only be ended through its task from here.)
        & schtasks.exe /End /TN hyprwin 2>&1 | Out-Null
        try { Get-Process hyprwin -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction Stop } catch {}
        Start-Sleep -Milliseconds 300
        if (Get-Process hyprwin -ErrorAction SilentlyContinue) { throw 'hyprwin is still running: quit it (tray menu) and run the install again.' }
    }
}

function Test-Task { & schtasks.exe /Query /TN hyprwin 2>&1 | Out-Null; return $LASTEXITCODE -eq 0 }

# `hyprwin autostart on|admin|off` (the scheduled task), elevated if asked. Returns the exit code.
function Invoke-Autostart([string]$Mode, [switch]$Elevated) {
    $exe = Join-Path $dest 'hyprwin.exe'
    $p = @{ FilePath = $exe; ArgumentList = @('autostart', $Mode); Wait = $true; PassThru = $true }
    if ($Elevated) { $p.Verb = 'RunAs'; $p.WindowStyle = 'Hidden' } else { $p.NoNewWindow = $true }
    try { return (Start-Process @p).ExitCode } catch { Write-Warning "$_"; return 1 }
}

function Remove-Autostart {
    Remove-ItemProperty -Path $runKey -Name hyprwin -ErrorAction SilentlyContinue
    if (-not (Test-Task)) { return }
    if (Test-Path (Join-Path $dest 'hyprwin.exe')) {
        if ((Invoke-Autostart off) -eq 0 -and -not (Test-Task)) { return }
        # A task made by an elevated install may need an elevated prompt to be removed.
        if ((Invoke-Autostart off -Elevated) -eq 0 -and -not (Test-Task)) { return }
    }
    & schtasks.exe /Delete /TN hyprwin /F 2>&1 | Out-Null
    if (Test-Task) { Write-Warning "Could not delete the 'hyprwin' scheduled task (Task Scheduler)." }
}

function Set-UserPath([switch]$Remove) {
    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    $parts = @($path -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ne $dest.TrimEnd('\')) })
    if (-not $Remove) { $parts += $dest }
    [Environment]::SetEnvironmentVariable('Path', ($parts -join ';'), 'User')
}

if ($Uninstall) {
    Stop-Hyprwin
    Remove-Autostart
    Remove-Item $shortcut -ErrorAction SilentlyContinue
    Set-UserPath -Remove
    Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "hyprwin uninstalled (configuration kept in $env:APPDATA\hyprwin)."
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

Stop-Hyprwin

New-Item -ItemType Directory -Force $dest | Out-Null
foreach ($f in 'hyprwin.exe', 'hyprctl.exe') {
    Copy-Item (Join-Path $repo "target\release\$f") (Join-Path $dest $f) -Force
}
Copy-Item (Join-Path $repo 'README.md') $dest -Force
Copy-Item (Join-Path $repo 'config\hyprwin.conf') (Join-Path $dest 'hyprwin.default.conf') -Force

Set-UserPath

$ws = New-Object -ComObject WScript.Shell
$lnk = $ws.CreateShortcut($shortcut)
$lnk.TargetPath = Join-Path $dest 'hyprwin.exe'
$lnk.WorkingDirectory = $dest
$lnk.Description = 'hyprwin - tiling window manager'
$lnk.Save()

$admin = $false
if ($NoAutostart) {
    Remove-Autostart
} else {
    Remove-ItemProperty -Path $runKey -Name hyprwin -ErrorAction SilentlyContinue
    if (-not $NoAdmin) {
        Write-Host 'Creating the logon task as administrator (UAC prompt)...'
        $null = Invoke-Autostart admin -Elevated
        $admin = (Test-Task) -and ((& schtasks.exe /Query /TN hyprwin /XML) -match 'HighestAvailable')
        if (-not $admin) { Write-Warning 'Elevation refused or failed: hyprwin will run with normal rights.' }
    }
    if (-not $admin) {
        # A former administrator task can only be replaced from an elevated prompt.
        if ((Invoke-Autostart on) -ne 0) { Remove-Autostart; if ((Invoke-Autostart on) -ne 0) { throw 'could not create the logon task' } }
    }
}

# Started by hand, hyprwin restarts itself through an administrator task (no UAC prompt).
Start-Process (Join-Path $dest 'hyprwin.exe')
Write-Host ''
Write-Host "hyprwin installed in $dest and started$(if ($admin) { ' as administrator' })."
if (-not $NoAutostart) { Write-Host 'It will start with Windows through the "hyprwin" scheduled task (tray menu: "Demarrer avec Windows" to change).' }
Write-Host 'hyprctl is in your PATH (open a new terminal).'
Write-Host "Configuration: $env:APPDATA\hyprwin\hyprwin.conf"
