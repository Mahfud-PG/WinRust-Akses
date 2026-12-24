# The one command that says whether a change is good: clippy (warnings are errors) and tests of both Cargo projects.
#   check.ps1              everything
#   check.ps1 -p topbar    only one workspace package
param([Alias('p')][string]$Package)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
# the installer embeds the plugin exes (build.rs), so it cannot compile with an empty payload\
if (-not $Package -and -not (Test-Path "$root\payload\*.exe")) { & "$PSScriptRoot\build-plugins.ps1"; if ($LASTEXITCODE) { exit 1 } }

# assigned in each branch: an `if` used as a value unrolls `, @(..)`, and -p then ran in a folder named after the first
# letter of the path ("Cannot find path '...\D'")
if ($Package) { $runs = , @($root, @('-p', $Package)) } else {
    $runs = @($root, @('--workspace')), @("$root\plugins\rust-search", @())
}
foreach ($r in $runs) {
    Push-Location $r[0]
    $sel = $r[1]
    cargo clippy @sel --all-targets -- -D warnings; $c = $LASTEXITCODE
    if (-not $c) { cargo test @sel; $c = $LASTEXITCODE }
    Pop-Location
    if ($c) { Write-Host "check: FAILED in $($r[0])" -ForegroundColor Red; exit 1 }
}
Write-Host 'check: OK' -ForegroundColor Green
