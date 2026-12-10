<#
.SYNOPSIS
  The notes of a GitHub release: the section of CHANGELOG.md for that version, and a link to
  its French translation.

.EXAMPLE
  .\installer\release-notes.ps1 0.1.0
#>
param([Parameter(Mandatory)][string]$Version)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot
$text = [IO.File]::ReadAllText((Join-Path $repo 'CHANGELOG.md')) -replace "`r", ''
# From the line after "## [x.y.z] - date" to the next section or the end.
$m = [regex]::Match($text, "(?ms)^## \[$([regex]::Escape($Version))\][^\n]*\n(.*?)(?=^## |\z)")
if (-not $m.Success) { throw "No section for $Version in CHANGELOG.md" }
$m.Groups[1].Value.Trim()
''
"French translation: [docs/fr/CHANGELOG.md](https://github.com/wixen-shell/wixen-shell/blob/v$Version/docs/fr/CHANGELOG.md)"
