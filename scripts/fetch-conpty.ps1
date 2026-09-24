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

if ($PSVersionTable.PSEdition -eq 'Core' -and -not $IsWindows) {
    throw 'There is nothing to sideload off Windows: a unix pty is the kernel''s.'
}

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    'ARM64' { 'arm64' }
    'x86'   { 'x86' }
    default { 'x64' }
}

$package = "https://www.nuget.org/api/v2/package/Microsoft.Windows.Console.ConPTY/$Version"
$work = Join-Path ([System.IO.Path]::GetTempPath()) "conpty-$Version-$PID"
$zip = "$work.zip"

Write-Host "Fetching Microsoft.Windows.Console.ConPTY $Version ($arch)"
Invoke-WebRequest -Uri $package -OutFile $zip -UseBasicParsing
try {
    Expand-Archive -Path $zip -DestinationPath $work -Force

    # The two files live in different trees and the package spells the
    # architecture differently in each — runtimes\win-x64\native\conpty.dll,
    # build\native\runtimes\x64\OpenConsole.exe — so they are found by name and
    # by an architecture segment anywhere in the path. That survives Microsoft
    # tidying either tree, and it is obvious when it does not: the count below.
    $wanted = 'conpty.dll', 'OpenConsole.exe'
    $tokens = @("win-$arch", $arch)
    $found = Get-ChildItem -Path $work -Recurse -File |
        Where-Object { $wanted -contains $_.Name } |
        Where-Object { ($_.FullName -split '\\' | Where-Object { $tokens -contains $_ }) }

    $names = $found | ForEach-Object { $_.Name } | Sort-Object -Unique
    if ($names.Count -ne $wanted.Count) {
        throw "Expected $($wanted -join ' and ') for $arch; found $($names -join ', '). The package layout has moved — look in $work."
    }

    $target = (New-Item -ItemType Directory -Force -Path $Into).FullName
    foreach ($file in $found) {
        Copy-Item -Path $file.FullName -Destination (Join-Path $target $file.Name) -Force
        Write-Host "  $($file.Name) -> $target"
    }
    Write-Host 'Done. The daemon''s startup line will now name this pair.'
}
finally {
    Remove-Item -Path $zip -Force -ErrorAction SilentlyContinue
    Remove-Item -Path $work -Recurse -Force -ErrorAction SilentlyContinue
}
