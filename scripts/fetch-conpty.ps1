<#
.SYNOPSIS
Put the pinned ConPTY pair beside the built binaries (L1 D2b).

.DESCRIPTION
Windows ships a pseudoconsole in the box, and which one you get depends on the
user's build. The passthrough fix that VT fidelity rests on merged after 24H2
forked, and Microsoft documents no mapping from Windows build to ConPTY
version — so designing around the inbox one means chasing ghosts.

Microsoft publishes a matched conpty.dll + OpenConsole.exe pair on nuget.org.
The PTY crate already prefers a conpty.dll the loader can find over the inbox
one, and the loader looks beside the running binary first. So shipping the pair
is nothing more than putting two files in the right directory, which is all
this script does.

The daemon says which console it is using at startup, so the effect of running
this is visible in one line of its log.

.PARAMETER Version
The NuGet package version to pin. Track it deliberately: a stale bundled pair
is its own bug (wezterm #7774 — PowerShell crashing on exit from a TUI app).

.PARAMETER Into
Where to put the pair. The debug build directory by default, which is where
`cargo start` runs the daemon from.

.EXAMPLE
./scripts/fetch-conpty.ps1
./scripts/fetch-conpty.ps1 -Into ./target/release
#>
[CmdletBinding()]
param(
    [string]$Version = '1.24.260710001',
    [string]$Into = (Join-Path $PSScriptRoot '..\target\debug')
)

$ErrorActionPreference = 'Stop'

if (-not $IsWindows -and $PSVersionTable.PSEdition -eq 'Core') {
    throw 'There is nothing to sideload off Windows: a unix pty is the kernel''s.'
}

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'ARM64' { 'win-arm64' }
    'x86'   { 'win-x86' }
    default { 'win-x64' }
}

$package = "https://www.nuget.org/api/v2/package/Microsoft.Windows.Console.ConPTY/$Version"
$work = Join-Path ([System.IO.Path]::GetTempPath()) "conpty-$Version-$PID"
$zip = "$work.zip"

Write-Host "Fetching Microsoft.Windows.Console.ConPTY $Version ($arch)"
Invoke-WebRequest -Uri $package -OutFile $zip -UseBasicParsing
try {
    Expand-Archive -Path $zip -DestinationPath $work -Force

    # Found by name rather than by a hardcoded path: the package's own layout is
    # Microsoft's to change, and the two files are unmistakable.
    $wanted = 'conpty.dll', 'OpenConsole.exe'
    $found = Get-ChildItem -Path $work -Recurse -File |
        Where-Object { $wanted -contains $_.Name -and $_.FullName -like "*$arch*" }

    if ($found.Count -lt 2) {
        throw "Expected $($wanted -join ' and ') for $arch in the package; found $($found.Count). Look in $work."
    }

    $target = (New-Item -ItemType Directory -Force -Path $Into).FullName
    foreach ($file in $found) {
        Copy-Item -Path $file.FullName -Destination (Join-Path $target $file.Name) -Force
        Write-Host "  $($file.Name) -> $target"
    }
    Write-Host 'Done. The daemon''s first log line will now name this pair.'
}
finally {
    Remove-Item -Path $zip -Force -ErrorAction SilentlyContinue
    Remove-Item -Path $work -Recurse -Force -ErrorAction SilentlyContinue
}
