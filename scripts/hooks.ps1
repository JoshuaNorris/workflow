<#
.SYNOPSIS
    Read back what the agents actually reported during a live run (T20).

.DESCRIPTION
    WORKFLOW_HOOK_LOG makes the daemon keep every hook payload as it arrived, one JSON
    object per line. This reads that file back: how many of each event, every question and
    every answer in the order they happened, and the full payload of anything nobody here
    had seen before.

    The last part is the point. The red dot was built out of two events read from
    documentation, and the whole of T20 is finding out what they really look like -- so a
    type this app does not recognise is the most interesting line in the file, not the
    least.

.EXAMPLE
    # Before the run, in the terminal you will start the app from:
    $env:WORKFLOW_HOOK_LOG = "$env:LOCALAPPDATA\workflow\default\hooks.jsonl"
    cargo start

.EXAMPLE
    # Afterwards:
    .\scripts\hooks.ps1
#>
param(
    # The file the daemon was told to keep payloads in.
    [string]$Log = $env:WORKFLOW_HOOK_LOG,

    # Show every line, not only the questions and the answers.
    [switch]$All
)

$ErrorActionPreference = 'Stop'

if (-not $Log) { $Log = Join-Path $env:LOCALAPPDATA 'workflow\default\hooks.jsonl' }
if (-not (Test-Path $Log)) {
    Write-Error "No payloads at $Log. Set WORKFLOW_HOOK_LOG before starting the app, and check that no daemon was already running."
    return
}

$rows = @(Get-Content -Path $Log | Where-Object { $_.Trim() } | ForEach-Object { $_ | ConvertFrom-Json })
if ($rows.Count -eq 0) { Write-Error "$Log is empty."; return }

$started = [datetimeoffset]::FromUnixTimeMilliseconds([int64]$rows[0].at)
function Elapsed($row) {
    $at = [datetimeoffset]::FromUnixTimeMilliseconds([int64]$row.at)
    '{0,8:N1}s' -f ($at - $started).TotalSeconds
}

Write-Host ""
Write-Host "  $($rows.Count) payloads over $([math]::Round((([datetimeoffset]::FromUnixTimeMilliseconds([int64]$rows[-1].at)) - $started).TotalMinutes, 1)) minutes, from $Log"
Write-Host ""

$rows | Group-Object event | Sort-Object Count -Descending | ForEach-Object {
    Write-Host ("  {0,-22} {1}" -f $_.Name, $_.Count)
}

$refused = @($rows | Where-Object { -not $_.accepted })
if ($refused.Count -gt 0) {
    Write-Host ""
    Write-Host "  ! $($refused.Count) payload(s) were turned away -- a token or an agent id we did not know" -ForegroundColor Yellow
}

# The events T20 is about: what asks for a person, and what says they answered.
$interesting = 'PermissionRequest', 'PermissionDenied', 'Notification', 'Elicitation', 'ElicitationResult'
$asked = @($rows | Where-Object { $interesting -contains $_.event })

Write-Host ""
if ($asked.Count -eq 0) {
    Write-Host "  Nothing asked for a person. If the run had a permission prompt in it, that is the finding." -ForegroundColor Yellow
}
else {
    Write-Host "  Questions and answers, in order:"
    foreach ($row in $asked) {
        $what = switch ($row.event) {
            'Notification' { $row.body.notification_type }
            'PermissionRequest' { $row.body.tool_name }
            'PermissionDenied' { "$($row.body.tool_name) -- $($row.body.reason)" }
            'ElicitationResult' { $row.body.action }
            default { $row.body.mcp_server_name }
        }
        Write-Host ("    {0}  agent {1,-4} {2,-20} {3}" -f (Elapsed $row), $row.agent, $row.event, $what)
    }
}

# Anything whose Notification type this app does not place. These are the lines worth
# reading in full: the set was taken out of the CLI binary, so a new one means the CLI
# moved and the red dot is a step behind it.
$known = 'permission_prompt', 'worker_permission_prompt', 'idle_prompt', 'agent_needs_input',
         'agent_completed', 'auth_success', 'push_notification', 'computer_use_exit',
         'elicitation_response', 'elicitation_complete'
$new = @($rows | Where-Object { $_.event -eq 'Notification' -and $known -notcontains $_.body.notification_type })
if ($new.Count -gt 0) {
    Write-Host ""
    Write-Host "  ! notification types this app does not know about:" -ForegroundColor Yellow
    $new | ForEach-Object { Write-Host "    $($_.body | ConvertTo-Json -Compress -Depth 4)" }
}

if ($All) {
    Write-Host ""
    Write-Host "  Everything, in order:"
    foreach ($row in $rows) {
        Write-Host ("    {0}  agent {1,-4} {2}" -f (Elapsed $row), $row.agent, $row.event)
    }
}
Write-Host ""
