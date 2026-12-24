# Use the real shortcut handler in an isolated Start Menu directory.
$ErrorActionPreference = 'Stop'
$dir = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($dir)
$script = Join-Path $PSScriptRoot '..\src\install\wintools-link.ps1'
$exe = Join-Path $dir 'wintools.exe'
$names = @(
    'WinRust Notepad', 'WinRust 記事本', 'Блокнот WinRust', 'WinRust メモ帳',
    'WinRust Bloco de Notas', 'WinRust 记事本', 'WinRust Poznámkový blok', 'WinRust Bloc de notas',
    'WinRust Editor', 'WinRust Bloc-notes', 'WinRust Not Defteri', 'WinRust 메모장'
) | ForEach-Object { Join-Path $dir "$_.lnk" }
$stage = Join-Path $dir 'fixture.lnk'
$sh = New-Object -ComObject WScript.Shell
function Set-TestLink($preferred, [bool]$remove) {
    & $script $exe notepad 0 $preferred $names $remove
}
function New-Fixture($path, $target, $argument) {
    $item = $sh.CreateShortcut($stage)
    $item.TargetPath = $target
    $item.Arguments = $argument
    $item.Save()
    [IO.File]::Move($stage, $path)
}
try {
    foreach ($path in $names) {
        Set-TestLink $path $false
        # Read a copy with an ASCII filename, independently of the machine's ANSI code page.
        [IO.File]::Copy($path, $stage)
        $link = $sh.CreateShortcut($stage)
        if ($link.TargetPath -ne $exe -or $link.Arguments -cne 'notepad') { throw "Invalid shortcut $path" }
        [IO.File]::Delete($stage)
        $hash = (Get-FileHash -LiteralPath $path).Hash
        Set-TestLink $path $false
        foreach ($other in $names) { Set-TestLink $other $false }
        if ((Get-FileHash -LiteralPath $path).Hash -ne $hash -or @(Get-ChildItem -LiteralPath $dir -Force).Count -ne 1) {
            throw "Pin changed on reinstall or language switch $path"
        }
        Set-TestLink $names[0] $true
        if (Test-Path -LiteralPath $path) { throw "Uninstall left $path" }
    }
    New-Fixture $names[0] (Join-Path $dir 'custom.exe') notepad
    New-Fixture $names[1] $exe calc
    # Several owned translations can coexist after a previous installation.
    foreach ($path in $names[2..($names.Count - 1)]) { New-Fixture $path $exe notepad }
    $hashes = (Get-FileHash -LiteralPath $names[0..1]).Hash -join ','
    Set-TestLink $names[0] $true
    if (@(Get-ChildItem -LiteralPath $dir -Force).Count -ne 2) { throw 'Owned link left behind' }
    $conflict = $false
    try { Set-TestLink $names[1] $false } catch { $conflict = $true }
    if (!$conflict) { throw 'Expected a name conflict' }
    if (((Get-FileHash -LiteralPath $names[0..1]).Hash -join ',') -ne $hashes) { throw 'Unrelated shortcut changed' }
    "Shortcut checks passed ($($names.Count) languages)"
} finally {
    foreach ($path in $names + @($stage)) { [IO.File]::Delete($path) }
    [IO.Directory]::Delete($dir)
}
