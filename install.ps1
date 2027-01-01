<#
.SYNOPSIS
  Install, update or uninstall Wixen-Shell for the current user.

.DESCRIPTION
  Install / update (run from a normal, non-elevated PowerShell):
    - builds the release binaries (cargo build --release)
    - stops a running Wixen-Shell cleanly (wxm dispatch exit: windows and Windows settings are restored)
    - copies wixen-shell.exe and wxm.exe to %ProgramFiles%\Wixen-Shell (Wixen-Shell runs as
      administrator: a folder a normal process cannot write to)
    - adds that folder to the user PATH (wxm available everywhere)
    - creates a Start menu shortcut
    - creates the scheduled task that runs Wixen-Shell as administrator, so it can also manage
      administrator windows (one UAC prompt, during the install only); what Wixen-Shell launches
      (exec, binds) keeps normal rights. It starts Wixen-Shell with Windows, unless -NoAutostart
      (logon trigger, starts right away, unlike the Run key).
      UAC prompt refused: the install stops and nothing changes.
    - launches Wixen-Shell
  Your configuration (%APPDATA%\Wixen-Shell\wixen-shell.conf) is never touched.

.EXAMPLE
  .\install.ps1                 # install or update
  .\install.ps1 -NoAutostart    # the same, without starting with Windows
  .\install.ps1 -Uninstall      # remove everything except the configuration
#>
param(
    [switch]$Uninstall,
    [switch]$NoAutostart,
    [switch]$NoBuild
)

$ErrorActionPreference = 'Stop'
$repo = $PSScriptRoot
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
# Former installations with normal rights: only to remove them.
$formerDest = Join-Path $env:LOCALAPPDATA 'Programs\Wixen-Shell'
# From the shell, not $env:ProgramFiles, which a normal process can override.
$dest = Join-Path ([Environment]::GetFolderPath('ProgramFiles')) 'Wixen-Shell'

# Everything that names the installation.
$current = @{
    Name     = 'Wixen-Shell'
    Process  = 'wixen-shell'
    Ctl      = 'wxm.exe'
    # This account's, and the former one.
    Tasks    = @("Wixen-Shell-$([Security.Principal.WindowsIdentity]::GetCurrent().User.Value)", 'Wixen-Shell')
    Dests    = @($dest, $formerDest)
    Shortcut = Join-Path $startMenu 'Wixen-Shell.lnk'
}
# Installed files and where they come from.
$files = [ordered]@{
    'wixen-shell.exe'          = Join-Path $repo 'target\release\wixen-shell.exe'
    'wxm.exe'                  = Join-Path $repo 'target\release\wxm.exe'
    'README.md'                = Join-Path $repo 'README.md'
    'wixen-shell.default.conf' = Join-Path $repo 'config\wixen-shell.conf'
}
$dataDir = Join-Path $env:APPDATA 'Wixen-Shell'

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

# The application's tasks that exist.
function Get-Tasks($App) { $App.Tasks | Where-Object { (Invoke-Schtasks /Query /TN $_) -eq 0 } }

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
        foreach ($t in Get-Tasks $App) { $null = Invoke-Schtasks /End /TN $t }
        try { Get-Process $App.Process -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction Stop } catch {}
        Start-Sleep -Milliseconds 300
        if (Test-Running $App) {
            throw "$($App.Name) is still running: quit it (tray menu) and run the install again."
        }
    }
}

# Remove the tasks. `$Also`: more cmd.exe commands needing administrator rights, run in the same UAC
# prompt.
function Remove-Tasks($App, [string[]]$Also) {
    Remove-ItemProperty -Path $runKey -Name $App.Name -ErrorAction SilentlyContinue
    # Tasks made by an elevated install need an elevated prompt to be removed: schtasks itself,
    # never an installed wixen-shell.exe (one in %LOCALAPPDATA% could have been replaced).
    $steps = @($Also | Where-Object { $_ })
    $steps += Get-Tasks $App | ForEach-Object { "%SystemRoot%\System32\schtasks.exe /Delete /TN $(Format-Quoted $_) /F" }
    if ($steps) { $null = Invoke-Elevated ($steps -join ' & ') }
    foreach ($t in Get-Tasks $App) { Write-Warning "Could not delete the '$t' scheduled task (Task Scheduler)." }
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
    $folders = if (Test-Path $dest) { "rmdir /s /q $(Format-Quoted $dest)" }
    Remove-Tasks $App $folders
    foreach ($d in $App.Dests | Where-Object { Test-Path $_ }) { Write-Warning "Could not delete $d." }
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

Stop-App $current

Write-Host "Installing in $dest, with a task that runs Wixen-Shell as administrator (UAC prompt)..."
$copy = foreach ($f in $files.Keys) {
    "copy /y $(Format-Quoted $files[$f]) $(Format-Quoted (Join-Path $dest $f)) >nul"
}
$dir = Format-Quoted $dest
$exe = Format-Quoted (Join-Path $dest 'wixen-shell.exe')
$mode = if ($NoAutostart) { 'off' } else { 'on' }
# Each step only if the previous one worked; the exit code is the last one's.
if ((Invoke-Elevated ("(if not exist $dir mkdir $dir) && " + ($copy -join ' && ') + " && $exe autostart $mode")) -ne 0) {
    $old = $current.Dests | ForEach-Object { Join-Path $_ 'wixen-shell.exe' } | Where-Object { Test-Path $_ } |
        Select-Object -First 1
    if ($old) { Start-Process $old }
    throw 'Elevation refused or failed: nothing was changed.'
}
# A former installation with normal rights.
Set-UserPath $formerDest -Remove
Remove-Item $formerDest -Recurse -Force -ErrorAction SilentlyContinue
if (Test-Path $formerDest) { Write-Warning "Could not delete $formerDest." }

Set-UserPath $dest

$ws = New-Object -ComObject WScript.Shell
$lnk = $ws.CreateShortcut($current.Shortcut)
$lnk.TargetPath = Join-Path $dest 'wixen-shell.exe'
$lnk.WorkingDirectory = $dest
$lnk.Description = 'Wixen-Shell - tiling window manager'
$lnk.Save()

# Started by hand, Wixen-Shell restarts itself through its task (no UAC prompt).
Start-Process (Join-Path $dest 'wixen-shell.exe')
Write-Host ''
Write-Host "Wixen-Shell installed in $dest and started."
if (-not $NoAutostart) { Write-Host 'It will start with Windows (change it from the tray menu).' }
Write-Host 'wxm is in your PATH (open a new terminal).'
Write-Host "Configuration: $dataDir\wixen-shell.conf"
