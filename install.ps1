<#
.SYNOPSIS
  Install, update or uninstall hyprwin for the current user (no admin rights needed).

.DESCRIPTION
  Install / update:
    - builds the release binaries (cargo build --release)
    - stops a running hyprwin cleanly (hyprctl dispatch exit: windows and Windows settings are restored)
    - copies hyprwin.exe and hyprctl.exe to %LOCALAPPDATA%\Programs\hyprwin
    - adds that folder to the user PATH (hyprctl available everywhere)
    - creates a Start menu shortcut
    - starts hyprwin with Windows (HKCU Run key), unless -NoAutostart
    - launches hyprwin
  Your configuration (%APPDATA%\hyprwin\hyprwin.conf) is never touched.

.EXAMPLE
  .\install.ps1                 # install or update
  .\install.ps1 -NoAutostart    # install without starting with Windows
  .\install.ps1 -Uninstall      # remove everything except the configuration
#>
param(
    [switch]$Uninstall,
    [switch]$NoAutostart,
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
        Get-Process hyprwin | Stop-Process -Force
        Start-Sleep -Milliseconds 300
    }
}

function Set-UserPath([switch]$Remove) {
    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    $parts = @($path -split ';' | Where-Object { $_ -and ($_.TrimEnd('\') -ne $dest.TrimEnd('\')) })
    if (-not $Remove) { $parts += $dest }
    [Environment]::SetEnvironmentVariable('Path', ($parts -join ';'), 'User')
}

if ($Uninstall) {
    Stop-Hyprwin
    Remove-ItemProperty -Path $runKey -Name hyprwin -ErrorAction SilentlyContinue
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

if ($NoAutostart) {
    Remove-ItemProperty -Path $runKey -Name hyprwin -ErrorAction SilentlyContinue
} else {
    Set-ItemProperty -Path $runKey -Name hyprwin -Value ('"' + (Join-Path $dest 'hyprwin.exe') + '"')
}

Start-Process (Join-Path $dest 'hyprwin.exe')
Write-Host ''
Write-Host "hyprwin installed in $dest and started."
if (-not $NoAutostart) { Write-Host 'It will start with Windows (tray menu: "Demarrer avec Windows" to change).' }
Write-Host 'hyprctl is in your PATH (open a new terminal).'
Write-Host "Configuration: $env:APPDATA\hyprwin\hyprwin.conf"
