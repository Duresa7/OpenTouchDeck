<#
.SYNOPSIS
Watches msi_check.ps1 from a separate process, so a stuck or runaway check still leaves a trail.

.DESCRIPTION
msi_check.ps1 starts this beside itself with the same console. Every -IntervalSeconds it prints one line to the
step log and to -Trail: free memory, each td-app's working set, private memory and CPU, the msiexec processes, and
the three processes using the most memory. The lines stream live, even while the check itself is blocked.

It stops any td-app whose private memory passes -MemoryLimitMB. That covers the uninstall cleanup copy, which
Windows Installer starts outside the check's Job Object.

Past -DeadlineSeconds it prints the check's last phase and the processes, stops td-app, msiexec and the check
itself, and exits. The step then fails well before its own timeout, and the always() artifact upload still runs.
It exits on its own once the check has ended.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][int]$ParentId,
    [Parameter(Mandatory)][string]$Trail,
    [Parameter(Mandatory)][string]$Progress,
    [int]$IntervalSeconds = 10,
    [int]$DeadlineSeconds = 540,
    [int]$MemoryLimitMB = 2048
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$parent = Get-Process -Id $ParentId -ErrorAction SilentlyContinue
if (-not $parent) { exit 0 }
$started = [DateTime]::UtcNow
$cpuBefore = @{}

function Write-Trail([string]$Line) {
    $text = "[watchdog +$([int]([DateTime]::UtcNow - $started).TotalSeconds)s] $Line"
    Write-Host $text
    [Console]::Out.Flush()
    Add-Content -LiteralPath $Trail -Value $text -Encoding utf8
}

function Get-LastPhase {
    if (-not (Test-Path -LiteralPath $Progress)) { return 'none yet' }
    $last = Get-Content -LiteralPath $Progress -Tail 1
    if ($last) { $last } else { 'none yet' }
}

function Get-Sample([double]$Seconds) {
    $os = Get-CimInstance Win32_OperatingSystem
    $parts = [Collections.Generic.List[string]]::new()
    $parts.Add("free $([int]($os.FreePhysicalMemory / 1KB)) MB of $([int]($os.TotalVisibleMemorySize / 1KB)) MB")
    $apps = @(Get-Process -Name 'td-app' -ErrorAction SilentlyContinue)
    if (-not $apps) { $parts.Add('td-app none') }
    foreach ($app in $apps) {
        try {
            $cpu = $app.TotalProcessorTime.TotalSeconds
            $share = if ($cpuBefore.ContainsKey($app.Id) -and $Seconds -gt 0) {
                ' ({0:0}% of one core)' -f (100 * ($cpu - $cpuBefore[$app.Id]) / $Seconds)
            } else { '' }
            $cpuBefore[$app.Id] = $cpu
            $private = [int]($app.PrivateMemorySize64 / 1MB)
            $parts.Add("td-app $($app.Id) ws $([int]($app.WorkingSet64 / 1MB)) MB private $private MB cpu $('{0:0.0}' -f $cpu) s$share threads $($app.Threads.Count) handles $($app.HandleCount)")
            if ($private -ge $MemoryLimitMB) {
                Write-Trail "::error::td-app $($app.Id) passed $MemoryLimitMB MB of private memory ($private MB). Stopping it."
                Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
            }
        } catch {
            # The process exited between the listing and the read.
        }
    }
    $msiexec = @(Get-Process -Name 'msiexec' -ErrorAction SilentlyContinue)
    $parts.Add("msiexec x$($msiexec.Count)")
    $top = Get-Process | Sort-Object PrivateMemorySize64 -Descending | Select-Object -First 3 |
        ForEach-Object { "$($_.ProcessName) $([int]($_.PrivateMemorySize64 / 1MB)) MB" }
    $parts.Add("top: $($top -join ', ')")
    $parts -join '; '
}

$deadline = $started.AddSeconds($DeadlineSeconds)
$nextSample = $started
$lastSample = $started
while ($true) {
    if ($parent.HasExited) { exit 0 }
    $now = [DateTime]::UtcNow
    if ($now -ge $nextSample) {
        try {
            Write-Trail (Get-Sample ($now - $lastSample).TotalSeconds)
        } catch {
            Write-Trail "sample failed: $($_.Exception.Message)"
        }
        $lastSample = $now
        $nextSample = $now.AddSeconds($IntervalSeconds)
    }
    if ($now -ge $deadline) {
        Write-Trail "::error::msi_check.ps1 is still running after $DeadlineSeconds s. Last phase: $(Get-LastPhase)"
        Get-CimInstance Win32_Process -Filter "Name='msiexec.exe' OR Name='td-app.exe' OR Name='pwsh.exe' OR Name='WerFault.exe'" -ErrorAction SilentlyContinue |
            ForEach-Object { Write-Trail "  $($_.Name) $($_.ProcessId) parent $($_.ParentProcessId) started $($_.CreationDate)" }
        foreach ($name in 'td-app', 'msiexec') {
            Get-Process -Name $name -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        }
        Stop-Process -Id $ParentId -Force -ErrorAction SilentlyContinue
        exit 1
    }
    Start-Sleep -Seconds 1
}
