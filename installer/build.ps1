<#
.SYNOPSIS
  Build the Wixen-Shell installer: target\installer\Wixen-Shell-Setup-<version>.exe

.DESCRIPTION
  Builds the release binaries (unless -NoBuild), then compiles installer\wixen-shell.iss with
  Inno Setup 6 (ISCC.exe), with the version of the workspace's Cargo.toml.
#>
param([switch]$NoBuild)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot

$version = (Select-String -Path (Join-Path $repo 'Cargo.toml') -Pattern '^version = "(.+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw 'No version in Cargo.toml' }

if (-not $NoBuild) {
    Push-Location $repo
    try {
        # cargo reports progress on stderr: not an error for PowerShell.
        $eap = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
        & cargo build --release 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
        $ErrorActionPreference = $eap
        if ($code -ne 0) { throw 'cargo build failed' }
    } finally { Pop-Location }
}

$iscc = @(
    (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source
    Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'
    Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe'
    Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'
) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found (winget install JRSoftware.InnoSetup)' }

& $iscc /Q "/DAppVersion=$version" (Join-Path $PSScriptRoot 'wixen-shell.iss')
if ($LASTEXITCODE -ne 0) { throw 'ISCC failed' }
Get-Item (Join-Path $repo "target\installer\Wixen-Shell-Setup-$version.exe")
