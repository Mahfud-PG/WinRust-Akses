# A PNG of the ordinary windows in the light and dark styles, for QA to look through (docs/agents/qa.md).
# Uses WINRUST_STYLE, so neither Windows nor the saved WinRust style changes.
# Not wiztree: it asks for admin rights (UAC).
#   shot-all.ps1 [-Styles win11-light,win11-dark,oxid]
param([string[]]$Styles = @('win11-light', 'win11-dark'))
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$out = Join-Path (Split-Path $PSScriptRoot) 'target\shots'
New-Item -ItemType Directory -Force $out | Out-Null

# Black where the content should be means the window was not captured: no style paints pure black there.
function Test-Black($png) {
    $bmp = New-Object System.Drawing.Bitmap $png
    try {
        foreach ($x in 0.25, 0.5, 0.75) { foreach ($y in 0.25, 0.5, 0.75) {
            $c = $bmp.GetPixel([int]($bmp.Width * $x), [int]($bmp.Height * $y))
            if ($c.R + $c.G + $c.B) { return $false }
        } }
        $true
    } finally { $bmp.Dispose() }
}

$windows = @(
    @{ Name = 'rust-settings' }, @{ Name = 'rust-explorer' }, @{ Name = 'photoview' },
    @{ Name = 'wintools'; Tool = 'notepad' }, @{ Name = 'wintools'; Tool = 'calc' })
$old = $env:WINRUST_STYLE
$failed = @()
try {
    foreach ($style in $Styles) {
        $env:WINRUST_STYLE = $style
        foreach ($w in $windows) {
            $label = (@($w.Name, $w.Tool) | Where-Object { $_ }) -join '-'
            $png = Join-Path $out "$label-$style.png"
            Remove-Item $png -ErrorAction SilentlyContinue # an old picture must not pass for a new one
            $extra = @($w.Tool | Where-Object { $_ })
            try { & "$PSScriptRoot\shot-window.ps1" $w.Name $png @extra } catch { Write-Warning "$label ($style): $_" }
            if (-not (Test-Path $png) -or (Test-Black $png)) { $failed += "$label ($style)" }
        }
    }
} finally { $env:WINRUST_STYLE = $old }
if ($failed) { "NOT captured (missing or black): $($failed -join ', ')"; exit 1 }
"all captured in $out"
