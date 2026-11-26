<#
Unattended measurement run (charter M0). Usage, from any folder:

  powershell -ExecutionPolicy Bypass -File herramientas\medir.ps1 -Variante base
  powershell -ExecutionPolicy Bypass -File herramientas\medir.ps1 -Variante prueba -Env 'VICTORY_X=1;VICTORY_Y=2'

What it does:
 1. closes any running game, restores a fresh copy of the benchmark save
    (investigacion\partida-de-prueba) into its own data folder, so the
    user's saves are never touched and every run starts from the same place;
 2. starts the game with the play settings (those of "jugar.bat") plus
    -Env, on the diagnostics build by default (-Build release for the play
    build);
 3. waits until the world is drawn (a frame line with >= 1000 draws), lets it
    run -CalentarS seconds, then measures -MedirS seconds: the game's own
    frame lines plus Windows counters for the game process every 5 s (GPU 3D
    engine busy %, VRAM dedicated/shared, RAM commit, CPU %);
 4. closes the game and writes registros\mediciones\<time>-<variante>\
    (log.txt, contadores.csv, resumen.txt), and prints the summary.
No builds while this runs (charter rule 7).
#>
param(
    [string]$Variante = 'base',
    [ValidateSet('diag', 'release')][string]$Build = 'diag',
    [string[]]$Env = @(),
    [int]$CalentarS = 60,
    [int]$MedirS = 180,
    [int]$LimiteS = 1200,
    # Save to start from (a copy is used; the original is never touched).
    [string]$Partida = '',
    # Which runtime: ztrx (default) or v7900xtx (avatarmanz/VIctory-7900XTX, pinned).
    [ValidateSet('ztrx', 'v7900xtx')][string]$Repo = 'ztrx'
)
$ErrorActionPreference = 'Stop'
$raiz = Split-Path $PSScriptRoot
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$out = Join-Path $raiz "registros\mediciones\$stamp-$Variante"
New-Item -ItemType Directory -Force $out | Out-Null
$log = Join-Path $out 'log.txt'

Get-Process victory -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep 3

# A switch file left by an earlier run must not cut GPU work from the start.
foreach ($e in $Env) { if ($e -match '^VICTORY_NO_GPU_WORK=(.+)$' -and $matches[1] -notin '0', '1') { Remove-Item $matches[1] -ErrorAction SilentlyContinue } }
# Fresh copy of the benchmark save.
# (a folder of its own per run: a game that is still exiting can hold the last one's files)
Get-Process victory -ErrorAction SilentlyContinue | Wait-Process -Timeout 60 -ErrorAction SilentlyContinue
Get-ChildItem (Join-Path $env:TEMP 'ztrx-medir') -Directory -Filter 'data*' -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item $_.FullName -Recurse -Force -ErrorAction SilentlyContinue }
$data = Join-Path $env:TEMP "ztrx-medir\data-$stamp"
New-Item -ItemType Directory -Force $data | Out-Null
if (-not $Partida) { $Partida = Join-Path $raiz 'investigacion\partida-de-prueba' }
Copy-Item (Join-Path $Partida '*') $data -Recurse -Force
Remove-Item (Join-Path $env:TEMP 'ztrx-medir\pulsar-a') -ErrorAction SilentlyContinue

# The play settings (keep in step with "jugar.bat").
$settings = [ordered]@{
    VICTORY_NO_XINPUT = '1'; VICTORY_RELAY = '2'; VICTORY_WIDE_BACK = '1'; VICTORY_WIDE_REFRESH = '1'
    VICTORY_CARD_REHASH_RUNS = '1'; VICTORY_WIDE_TEXTURES = '1'; VICTORY_LATE_WAIT_LISTS = '256'
    VICTORY_AMBIENT = '0.6'; VICTORY_SKIP_PIPELINES = 'f22a76fcb967ee59,cb6adcc6da2613ff,14264103296aa43a'
    VICTORY_HEAP_TEXTURES_MB = '512'; VICTORY_HEAP_TEXTURES_MS = '600'
    VICTORY_CACHE_DIR = "$env:LOCALAPPDATA\ztrx\cache"; VICTORY_DATA_DIR = $data
    # The start screen waits for A ("PLAYER (A)"): pressed by the wait loop below.
    VICTORY_PRESS_FILE = (Join-Path $env:TEMP 'ztrx-medir\pulsar-a')
}
if ($Repo -eq 'v7900xtx') {
    # That fork's own default settings (its scripts\play.ps1 without -Safe)
    # with relay and indirect batching off for NVIDIA (as in jugar.bat),
    # its own shader/pipeline cache.
    $settings = [ordered]@{
        VICTORY_TEXTURE_NO_WAIT = '1'; VICTORY_RELAY = '0'; VICTORY_WIDE_BACK = '1'; VICTORY_CARD_REHASH_RUNS = '1'
        VICTORY_JOIN_COPIES = '1'; VICTORY_INDIRECT_WINDOW = '1'; VICTORY_RELAY_COPY = '1'; VICTORY_CARD_STEPS = '2'
        VICTORY_INDIRECT_BATCH = '0'; VICTORY_MAP_THREADS = '1'; VICTORY_TITLE_PRIORITIES = '0'; VICTORY_CARD_AWAKE = '1'
        VICTORY_SHOW_AFTER = '1'; VICTORY_AMBIENT = '0.8'; VICTORY_D3D12_DRED = 'light'; VICTORY_SKIP_PIPELINES = 'none'
        VICTORY_THIN = '1'; VICTORY_JOIN_PARTS = '8'; VICTORY_UPLOAD_AHEAD = '1'
        VICTORY_NO_XINPUT = '1'
        # In the project folder: %LOCALAPPDATA% is redirected for programs started from the Claude app.
        VICTORY_CACHE_DIR = (Join-Path $raiz 'datos\cache-v7900xtx'); VICTORY_DATA_DIR = $data
        VICTORY_PRESS_FILE = (Join-Path $env:TEMP 'ztrx-medir\pulsar-a')
    }
}
# Several settings come as one argument when run with -File: separate them with ';'.
$Env = @($Env | ForEach-Object { $_ -split ';' } | Where-Object { $_ -match '=' })
foreach ($e in $Env) { $k, $v = $e.Split('=', 2); $settings[$k.Trim()] = $v }
foreach ($k in $settings.Keys) { Set-Item "env:$k" $settings[$k] }
$settings.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" } | Set-Content (Join-Path $out 'ajustes.txt')

$exe = Join-Path $raiz "$Repo\target\$Build\victory.exe"
$game = Join-Path $raiz 'juego\game_scarlett_master.exe'
$cmd = "`"$exe`" run `"$game`" --execute > `"$log`" 2>&1"
"Repo=$Repo Build=$Build" | Add-Content (Join-Path $out 'ajustes.txt')
Start-Process cmd.exe -ArgumentList '/c', "`"$cmd`"" -WorkingDirectory (Join-Path $raiz $Repo) -WindowStyle Minimized
$started = Get-Date
$esc = [char]27
function Read-Log { if (Test-Path $log) { (Get-Content $log -ErrorAction SilentlyContinue) -replace "$esc\[[0-9;]*m", '' } else { @() } }

# Wait for the world.
$world = $null
while (-not $world -and ((Get-Date) - $started).TotalSeconds -lt $LimiteS) {
    Start-Sleep 10
    if (-not (Get-Process victory -ErrorAction SilentlyContinue)) { break }
    $l = Read-Log | Select-String '(\d+) draws/frame' | Where-Object { [int]([regex]::Match($_.Line, '(\d+) draws/frame').Groups[1].Value) -ge 1000 } | Select-Object -First 1
    if ($l) { $world = Get-Date }
    # Still on the start screens (a few draws a frame) after 20 s: press A
    # (VICTORY_PRESS_FILE; never once the world is drawn).
    $last = Read-Log | Select-String '(\d+) draws/frame' | Select-Object -Last 1
    if (-not $world -and ((Get-Date) - $started).TotalSeconds -gt 20 -and (-not $last -or [int]([regex]::Match($last.Line, '(\d+) draws/frame').Groups[1].Value) -lt 100)) {
        Set-Content $settings['VICTORY_PRESS_FILE'] ''
    }
}
if (-not $world) {
    Get-Process victory -ErrorAction SilentlyContinue | Stop-Process -Force
    "No llego al mundo en $LimiteS s (o el juego se cerro). Registro: $log" | Tee-Object (Join-Path $out 'resumen.txt')
    exit 1
}
Start-Sleep $CalentarS
# The thread map (VICTORY_THREAD_MAP) starts counting again here.
if ($settings.Contains('VICTORY_THREAD_MAP')) { Set-Content ([IO.Path]::ChangeExtension($settings['VICTORY_THREAD_MAP'], '.reiniciar')) '' }
# VICTORY_NO_GPU_WORK=<file>: GPU work is cut from here (the world is loaded).
$noGpu = if ($settings.Contains('VICTORY_NO_GPU_WORK') -and $settings['VICTORY_NO_GPU_WORK'] -notin '0', '1') { $settings['VICTORY_NO_GPU_WORK'] } else { $null }
if ($noGpu) { Set-Content $noGpu '' }
$from = (Get-Date).ToUniversalTime()

# Windows counters for the game process every 5 s.
$p = Get-Process victory | Select-Object -First 1
$gamePid = $p.Id
$rows = @()
$until = (Get-Date).AddSeconds($MedirS)
while ((Get-Date) -lt $until -and (Get-Process -Id $gamePid -ErrorAction SilentlyContinue)) {
    $t0 = Get-Date
    try {
        $c = Get-Counter -Counter '\GPU Engine(*engtype_3D)\Utilization Percentage', '\GPU Process Memory(*)\Dedicated Usage', '\GPU Process Memory(*)\Shared Usage' -ErrorAction SilentlyContinue
        $mine = $c.CounterSamples | Where-Object { $_.InstanceName -match "pid_$gamePid`_" }
        $gpu = ($mine | Where-Object { $_.Path -match 'utilization' } | Measure-Object CookedValue -Sum).Sum
        $ded = ($mine | Where-Object { $_.Path -match 'dedicated usage' } | Measure-Object CookedValue -Sum).Sum
        $sha = ($mine | Where-Object { $_.Path -match 'shared usage' } | Measure-Object CookedValue -Sum).Sum
        $proc = Get-Process -Id $gamePid
        $rows += [pscustomobject]@{
            hora = $t0.ToString('HH:mm:ss'); gpu3d_pct = [math]::Round($gpu, 1)
            vram_dedicada_mb = [math]::Round($ded / 1MB); vram_compartida_mb = [math]::Round($sha / 1MB)
            ram_commit_mb = [math]::Round($proc.PrivateMemorySize64 / 1MB); ram_ws_mb = [math]::Round($proc.WorkingSet64 / 1MB)
            cpu_s = [math]::Round($proc.TotalProcessorTime.TotalSeconds, 1)
        }
    } catch {}
    $left = 5 - ((Get-Date) - $t0).TotalSeconds
    if ($left -gt 0) { Start-Sleep -Milliseconds ([int]($left * 1000)) }
}
$to = (Get-Date).ToUniversalTime()
# (the thread map rewrites its file every 10 s)
if ($settings.Contains('VICTORY_THREAD_MAP')) { Start-Sleep 12; Copy-Item $settings['VICTORY_THREAD_MAP'] (Join-Path $out 'mapa-hilos.txt') -ErrorAction SilentlyContinue }
Get-Process victory -ErrorAction SilentlyContinue | Stop-Process -Force
Get-Process victory -ErrorAction SilentlyContinue | Wait-Process -Timeout 60 -ErrorAction SilentlyContinue
Start-Sleep 2
if ($noGpu) { Remove-Item $noGpu -ErrorAction SilentlyContinue }
$rows | Export-Csv (Join-Path $out 'contadores.csv') -NoTypeInformation

# The game's own lines inside the window.
function In-Window($line) {
    if ($line -notmatch '^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)') { return $false }
    $t = [datetime]::ParseExact($matches[1], 'yyyy-MM-ddTHH:mm:ss', $null)
    return $t -ge $from.AddSeconds(0) -and $t -le $to
}
$lines = Read-Log | Where-Object { In-Window $_ }
$frame = foreach ($l in $lines) {
    if ($l -match '([\d.]+) fps, ([\d.]+) ms/frame \(([\d.]+) preparing: copies ([\d.]+) ms ([\d.]+) MB, textures ([\d.]+) ms ([\d.]+) MB; ([\d.]+) on the GPU; ([\d.]+) copying back ([\d.]+) MB\), (\d+) draws/frame') {
        [pscustomobject]@{ fps = [double]$matches[1]; ms = [double]$matches[2]; prep = [double]$matches[3]; copias = [double]$matches[4]; texturas = [double]$matches[6]; gpu_espera = [double]$matches[8]; vuelta = [double]$matches[9]; draws = [int]$matches[11] }
    }
}
$card = foreach ($l in $lines) {
    if ($l -match 'nothing of ours queued ([\d.]+) ms \(the card about (\d+)% busy by this count\), ([\d.]+) ms of that while the submitting thread was working.*stood waiting for the card ([\d.]+) ms') {
        [pscustomobject]@{ vacia = [double]$matches[1]; ocupada_pct = [double]$matches[2]; vacia_por_nosotros = [double]$matches[3]; esperando_tarjeta = [double]$matches[4] }
    }
}
function Med($xs) { $s = @($xs | Sort-Object); if (-not $s.Count) { return 'n/a' }; $m = $s[[int][math]::Floor(($s.Count - 1) / 2)]; return [math]::Round($m, 1) }
$r = @()
$r += "Medicion $stamp, variante '$Variante', build $Build; mundo a los $([int]($world - $started).TotalSeconds) s; ventana $CalentarS s despues, $MedirS s."
$r += "Lineas de fotograma en la ventana: $(@($frame).Count) (cada una resume ~5 s)."
$r += "Mediana fps: $(Med $frame.fps)   ms/fotograma: $(Med $frame.ms)   dibujos/fotograma: $(Med $frame.draws)"
$r += "  preparar (CPU, nuestro): $(Med $frame.prep) ms  [copias $(Med $frame.copias) ms, texturas $(Med $frame.texturas) ms]"
$r += "  esperando a la GPU: $(Med $frame.gpu_espera) ms   copiando de vuelta: $(Med $frame.vuelta) ms"
$r += "Reloj de la tarjeta: ocupada $(Med $card.ocupada_pct) %   sin nada nuestro en cola $(Med $card.vacia) ms/fotograma, de ello $(Med $card.vacia_por_nosotros) ms mientras nosotros trabajabamos; el hilo que envia espero a la tarjeta $(Med $card.esperando_tarjeta) ms"
$r += "Windows (proceso del juego): GPU 3D $(Med $rows.gpu3d_pct) %   VRAM dedicada $(Med $rows.vram_dedicada_mb) MB   VRAM en RAM del sistema (compartida) $(Med $rows.vram_compartida_mb) MB   RAM comprometida $(Med $rows.ram_commit_mb) MB"
if ($rows.Count -ge 2) { $cpu = ($rows[-1].cpu_s - $rows[0].cpu_s) / (([datetime]$rows[-1].hora - [datetime]$rows[0].hora).TotalSeconds); $r += "  CPU del juego: $([math]::Round($cpu, 1)) nucleos ocupados de media" }
$r | Set-Content (Join-Path $out 'resumen.txt') -Encoding UTF8
$r
"Carpeta: $out"
