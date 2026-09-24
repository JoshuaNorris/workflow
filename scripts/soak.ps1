<#
.SYNOPSIS
    Watch what the daemon is holding, overnight, and read it back in the morning (T17).

.DESCRIPTION
    M2.6 claims that "a daemon left running overnight with nothing attached holds no more
    than it needs to". The rules are tested and the sweep is tested on its own timer. What
    has never happened is a person coming back the next day to look -- and a single glance in
    the morning cannot tell a daemon that let go of everything from one that never held
    anything, or from one that climbed all night and fell over at four.

    So this takes a sample every minute and writes a row per sample. The morning is then a
    table rather than a guess.

    What each sample is: the daemon's own footprint, the number of console hosts alive
    (on Windows a live pseudoconsole is a *process*, which is where the cost actually is --
    see M2.6), the number of agent CLIs alive, and how far the daemon's log has got.

    -Watch   take samples until stopped, or until -Hours have passed
    -Report  read a file of samples back and say what happened

.EXAMPLE
    # Before bed, in its own terminal. Leave it running.
    .\scripts\soak.ps1 -Watch

.EXAMPLE
    # In the morning.
    .\scripts\soak.ps1 -Report
#>
[CmdletBinding(DefaultParameterSetName = 'Watch')]
param(
    [Parameter(ParameterSetName = 'Watch')]
    [switch]$Watch,

    [Parameter(ParameterSetName = 'Report')]
    [switch]$Report,

    # Seconds between samples. A minute is plenty: the sweep runs every quarter of the idle
    # time, which is every seven and a half minutes at the shipped half hour.
    [int]$Every = 60,

    # Give up on its own after this long, so a script forgotten on a Friday is not still
    # running on Monday.
    [double]$Hours = 14,

    # Where the samples go. The default sits beside the daemon's own log.
    [string]$Out,

    # Which instance to watch, if it is not the everyday one.
    [string]$Instance = $env:WORKFLOW_INSTANCE
)

$ErrorActionPreference = 'Stop'

function Get-InstanceDir {
    param([string]$Instance)
    if (-not $Instance) { $Instance = 'default' }
    $clean = ($Instance.ToCharArray() | ForEach-Object {
        if ($_ -match '[A-Za-z0-9_-]') { $_ } else { '_' }
    }) -join ''
    $data = $env:WORKFLOW_DATA_DIR
    if (-not $data) { $data = Join-Path $env:LOCALAPPDATA 'workflow' }
    Join-Path $data $clean
}

$instanceDir = Get-InstanceDir -Instance $Instance
$logPath = Join-Path $instanceDir 'daemon.log'
if (-not $Out) { $Out = Join-Path $instanceDir 'soak.csv' }

# Everything under a process, however deep. Counting every OpenConsole on the machine
# would count this terminal, and the editor's, and whatever else is open -- which is how a
# soak reports twenty-three console hosts on a machine holding none of ours.
function Get-Descendants {
    param([int]$Root, $All)
    $byParent = @{}
    foreach ($p in $All) {
        $key = [int]$p.ParentProcessId
        if (-not $byParent.ContainsKey($key)) { $byParent[$key] = @() }
        $byParent[$key] += $p
    }
    $found = @()
    $queue = [System.Collections.Queue]::new()
    $queue.Enqueue($Root)
    while ($queue.Count -gt 0) {
        # Not $pid: PowerShell owns that name and will not let it be assigned.
        $parent = $queue.Dequeue()
        foreach ($child in $byParent[[int]$parent]) {
            $found += $child
            $queue.Enqueue([int]$child.ProcessId)
        }
    }
    $found
}

function Get-Sample {
    # The daemon, if it is up. Not being up is itself worth a row: a soak whose subject
    # died at two in the morning must not read as a soak that went quietly.
    $daemon = Get-Process -Name 'wf-daemon' -ErrorAction SilentlyContinue | Select-Object -First 1

    # On Windows a pseudoconsole is a console host process, so this is the number that
    # actually says whether finished sessions gave their terminals back. Only ours: see
    # Get-Descendants.
    $hosts = 0
    $agents = 0
    if ($daemon) {
        $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name
        $mine = Get-Descendants -Root $daemon.Id -All $all
        $hosts = @($mine | Where-Object { $_.Name -match '^(OpenConsole|conhost)\.exe$' }).Count
        $agents = @($mine | Where-Object { $_.Name -eq 'claude.exe' }).Count
    }
    $log = if (Test-Path $logPath) { (Get-Item $logPath).Length } else { 0 }

    [pscustomobject]@{
        when        = (Get-Date).ToString('s')
        up          = [int][bool]$daemon
        daemon_pid  = if ($daemon) { $daemon.Id } else { 0 }
        working_mb  = if ($daemon) { [math]::Round($daemon.WorkingSet64 / 1MB, 1) } else { 0 }
        private_mb  = if ($daemon) { [math]::Round($daemon.PrivateMemorySize64 / 1MB, 1) } else { 0 }
        handles     = if ($daemon) { $daemon.HandleCount } else { 0 }
        threads     = if ($daemon) { $daemon.Threads.Count } else { 0 }
        consoles    = $hosts
        agents      = $agents
        log_bytes   = $log
    }
}

function Start-Watching {
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Out) | Out-Null
    $first = Get-Sample
    if (-not $first.up) {
        Write-Warning "No wf-daemon is running. Start the app (or 'cargo daemon') first, or this records an empty night."
    }
    Write-Host "Sampling every $Every s for up to $Hours h into $Out"
    Write-Host "Leave this running. Ctrl+C stops it; what has been written is kept."

    $until = (Get-Date).AddHours($Hours)
    $header = -not (Test-Path $Out)
    while ((Get-Date) -lt $until) {
        $sample = Get-Sample
        if ($header) {
            $sample | Export-Csv -Path $Out -NoTypeInformation -Encoding utf8
            $header = $false
        }
        else {
            $sample | Export-Csv -Path $Out -NoTypeInformation -Encoding utf8 -Append
        }
        Write-Host ("{0}  up={1}  {2} MB  {3} handles  {4} consoles  {5} agents" -f `
            $sample.when, $sample.up, $sample.working_mb, $sample.handles, $sample.consoles, $sample.agents)
        Start-Sleep -Seconds $Every
    }
    Write-Host "Done. Read it back with: .\scripts\soak.ps1 -Report"
}

function Show-Report {
    if (-not (Test-Path $Out)) {
        Write-Error "No samples at $Out. Run '-Watch' first, or pass -Out."
        return
    }
    $rows = @(Import-Csv -Path $Out)
    if ($rows.Count -eq 0) { Write-Error "No samples in $Out."; return }

    $num = { param($rows, $name) $rows | ForEach-Object { [double]$_.$name } }
    $working = & $num $rows 'working_mb'
    $handles = & $num $rows 'handles'
    $consoles = & $num $rows 'consoles'

    Write-Host ""
    Write-Host "  $($rows.Count) samples, $($rows[0].when) to $($rows[-1].when)"
    Write-Host ""
    Write-Host "  daemon up for        $((& $num $rows 'up' | Measure-Object -Sum).Sum) of $($rows.Count) samples"
    Write-Host "  working set          first $($rows[0].working_mb) MB, last $($rows[-1].working_mb) MB, most $(($working | Measure-Object -Maximum).Maximum) MB"
    Write-Host "  handles              first $($rows[0].handles), last $($rows[-1].handles), most $(($handles | Measure-Object -Maximum).Maximum)"
    Write-Host "  console hosts        first $($rows[0].consoles), last $($rows[-1].consoles), most $(($consoles | Measure-Object -Maximum).Maximum)"
    Write-Host "  agent CLIs           first $($rows[0].agents), last $($rows[-1].agents)"
    Write-Host ""

    # The three things worth knowing, said rather than left to be spotted in a column.
    $pids = @($rows | Where-Object { $_.daemon_pid -ne '0' } | Select-Object -ExpandProperty daemon_pid -Unique)
    if ($pids.Count -gt 1) {
        Write-Host "  ! the daemon was restarted during the night (pids: $($pids -join ', '))" -ForegroundColor Yellow
    }
    if ($rows[-1].up -eq '0') {
        Write-Host "  ! the daemon was not running at the last sample" -ForegroundColor Yellow
    }
    $climb = [double]$rows[-1].working_mb - [double]$rows[0].working_mb
    if ($climb -gt 50) {
        Write-Host "  ! the working set grew by $climb MB across the night" -ForegroundColor Yellow
    }

    if (Test-Path $logPath) {
        $letGo = @(Select-String -Path $logPath -Pattern 'let go of session' -SimpleMatch)
        Write-Host "  $($letGo.Count) session(s) let go, per $logPath"
        $letGo | Select-Object -Last 5 | ForEach-Object { Write-Host "    $($_.Line)" }
    }
    Write-Host ""
}

if ($Report) { Show-Report } else { Start-Watching }
