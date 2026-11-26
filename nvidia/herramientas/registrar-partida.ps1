<#
Runs next to every play session (started by "jugar-relay.bat").
Waits for victory.exe, then every 5 s until it exits writes one row of:
the system's commit (used, limit, left), free physical RAM, the page file,
the game's private memory and working set, its VRAM (dedicated, shared),
its 3D engine use and CPU time. Output: <Carpeta>\contadores.csv.
The user asked (2026-11-26) for data from every session they play, test or
not, until they say otherwise.
#>
param([Parameter(Mandatory)][string]$Carpeta)
$ErrorActionPreference = 'SilentlyContinue'
New-Item -ItemType Directory -Force $Carpeta | Out-Null
$csv = Join-Path $Carpeta 'contadores.csv'
$deadline = (Get-Date).AddSeconds(120)
$p = $null
while (-not $p -and (Get-Date) -lt $deadline) { $p = Get-Process victory | Select-Object -First 1; if (-not $p) { Start-Sleep 1 } }
if (-not $p) { exit }
$gamePid = $p.Id
'hora,commit_sistema_mb,limite_commit_mb,commit_libre_mb,ram_libre_mb,paginacion_usada_mb,juego_privada_mb,juego_ws_mb,vram_dedicada_mb,vram_compartida_mb,gpu3d_pct,cpu_s' | Set-Content $csv -Encoding utf8
while (Get-Process -Id $gamePid) {
    $t0 = Get-Date
    try {
        $os = Get-CimInstance Win32_OperatingSystem
        $pf = (Get-CimInstance Win32_PageFileUsage | Measure-Object CurrentUsage -Sum).Sum
        $perf = Get-CimInstance Win32_PerfFormattedData_PerfOS_Memory
        $c = Get-Counter -Counter '\GPU Engine(*engtype_3D)\Utilization Percentage', '\GPU Process Memory(*)\Dedicated Usage', '\GPU Process Memory(*)\Shared Usage'
        $mine = $c.CounterSamples | Where-Object { $_.InstanceName -match "pid_$gamePid`_" }
        $gpu = ($mine | Where-Object { $_.Path -match 'utilization' } | Measure-Object CookedValue -Sum).Sum
        $ded = ($mine | Where-Object { $_.Path -match 'dedicated usage' } | Measure-Object CookedValue -Sum).Sum
        $sha = ($mine | Where-Object { $_.Path -match 'shared usage' } | Measure-Object CookedValue -Sum).Sum
        $proc = Get-Process -Id $gamePid
        $commit = [math]::Round($perf.CommittedBytes / 1MB)
        $limit = [math]::Round($perf.CommitLimit / 1MB)
        $row = @(
            $t0.ToString('HH:mm:ss'), $commit, $limit, ($limit - $commit),
            [math]::Round($os.FreePhysicalMemory / 1KB), $pf,
            [math]::Round($proc.PrivateMemorySize64 / 1MB), [math]::Round($proc.WorkingSet64 / 1MB),
            [math]::Round($ded / 1MB), [math]::Round($sha / 1MB), [math]::Round($gpu, 1),
            [math]::Round($proc.TotalProcessorTime.TotalSeconds, 1)
        ) -join ','
        Add-Content $csv $row -Encoding utf8
    } catch {}
    $left = 5 - ((Get-Date) - $t0).TotalSeconds
    if ($left -gt 0) { Start-Sleep -Milliseconds ([int]($left * 1000)) }
}
