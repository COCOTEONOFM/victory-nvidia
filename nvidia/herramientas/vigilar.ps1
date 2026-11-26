<#
Watches a game the user is playing (never starts, never closes it): every
5 s, the runtime's own frame line from registros\ultimo-log.txt and Windows'
counters for the game process (GPU 3D engine %, VRAM dedicated / in system
RAM, RAM commit and working set, CPU cores in use). Ends when the game
exits; writes registros\vigilancia\<time>\muestras.csv and resumen.txt.

  powershell -File herramientas\vigilar.ps1
#>
param([int]$CadaS = 5)
$raiz = Split-Path $PSScriptRoot
$log = Join-Path $raiz 'registros\ultimo-log.txt'
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$out = Join-Path $raiz "registros\vigilancia\$stamp"
New-Item -ItemType Directory -Force $out | Out-Null
$csv = Join-Path $out 'muestras.csv'
$esc = [char]27
$p = Get-Process victory -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { 'No hay ningun juego abierto.'; exit 1 }
$gamePid = $p.Id
$lastCpu = $p.TotalProcessorTime.TotalSeconds; $lastT = Get-Date
$header = $true
while (Get-Process -Id $gamePid -ErrorAction SilentlyContinue) {
    $t0 = Get-Date
    $row = [ordered]@{ hora = $t0.ToString('HH:mm:ss') }
    # The newest frame line of the runtime.
    $line = (Get-Content $log -Tail 300 -ErrorAction SilentlyContinue) -replace "$esc\[[0-9;]*m", '' |
        Where-Object { $_ -match '[\d.]+ fps, [\d.]+ ms/frame' } | Select-Object -Last 1
    if ($line -match '([\d.]+) fps, ([\d.]+) ms/frame \(([\d.]+) preparing.*?; ([\d.]+) on the GPU; ([\d.]+) copying back.*?\), (\d+) draws/frame, dropped (\d+)') {
        $row.fps = $matches[1]; $row.ms = $matches[2]; $row.preparar = $matches[3]; $row.gpu_espera = $matches[4]
        $row.vuelta = $matches[5]; $row.dibujos = $matches[6]; $row.perdidos = $matches[7]
    } else { foreach ($k in 'fps', 'ms', 'preparar', 'gpu_espera', 'vuelta', 'dibujos', 'perdidos') { $row[$k] = '' } }
    try {
        $c = Get-Counter -Counter '\GPU Engine(*engtype_3D)\Utilization Percentage', '\GPU Process Memory(*)\Dedicated Usage', '\GPU Process Memory(*)\Shared Usage' -ErrorAction SilentlyContinue
        $mine = $c.CounterSamples | Where-Object { $_.InstanceName -match "pid_$gamePid`_" }
        $row.gpu3d_pct = [math]::Round((($mine | Where-Object { $_.Path -match 'utilization' } | Measure-Object CookedValue -Sum).Sum), 1)
        $row.vram_mb = [math]::Round((($mine | Where-Object { $_.Path -match 'dedicated usage' } | Measure-Object CookedValue -Sum).Sum) / 1MB)
        $row.vram_en_ram_mb = [math]::Round((($mine | Where-Object { $_.Path -match 'shared usage' } | Measure-Object CookedValue -Sum).Sum) / 1MB)
    } catch { $row.gpu3d_pct = ''; $row.vram_mb = ''; $row.vram_en_ram_mb = '' }
    $proc = Get-Process -Id $gamePid -ErrorAction SilentlyContinue
    if (-not $proc) { break }
    $row.ram_commit_mb = [math]::Round($proc.PrivateMemorySize64 / 1MB)
    $row.ram_ws_mb = [math]::Round($proc.WorkingSet64 / 1MB)
    $now = Get-Date; $cpu = $proc.TotalProcessorTime.TotalSeconds
    $row.cpu_nucleos = [math]::Round(($cpu - $lastCpu) / [math]::Max(0.1, ($now - $lastT).TotalSeconds), 2)
    $lastCpu = $cpu; $lastT = $now
    [pscustomobject]$row | Export-Csv $csv -NoTypeInformation -Append
    $left = $CadaS - ((Get-Date) - $t0).TotalSeconds
    if ($left -gt 0) { Start-Sleep -Milliseconds ([int]($left * 1000)) }
}
# Summary.
$rows = Import-Csv $csv
function Med($xs) { $s = @($xs | Where-Object { $_ -ne '' } | ForEach-Object { [double]$_ } | Sort-Object); if (-not $s.Count) { return 'n/a' }; [math]::Round($s[[int][math]::Floor(($s.Count - 1) / 2)], 1) }
function Low($xs) { $s = @($xs | Where-Object { $_ -ne '' } | ForEach-Object { [double]$_ } | Sort-Object); if (-not $s.Count) { return 'n/a' }; [math]::Round($s[[int][math]::Floor(($s.Count - 1) * 0.05)], 1) }
$r = @(
    "Vigilancia ${stamp}:$($rows.Count) muestras cada $CadaS s, hasta que se cerro el juego."
    "fps: mediana $(Med $rows.fps), peor 5 % $(Low $rows.fps)   ms/fotograma mediana $(Med $rows.ms)   dibujos $(Med $rows.dibujos)   perdidos/fotograma $(Med $rows.perdidos)"
    "preparar $(Med $rows.preparar) ms   esperando GPU $(Med $rows.gpu_espera) ms   copiando de vuelta $(Med $rows.vuelta) ms"
    "GPU 3D $(Med $rows.gpu3d_pct) %   VRAM $(Med $rows.vram_mb) MB   VRAM en RAM $(Med $rows.vram_en_ram_mb) MB   RAM comprometida $(Med $rows.ram_commit_mb) MB   CPU $(Med $rows.cpu_nucleos) nucleos"
)
$r | Set-Content (Join-Path $out 'resumen.txt') -Encoding UTF8
$r
