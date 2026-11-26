# Analiza el registro de una partida de VIctory y escribe un informe.
# Uso:  powershell -ExecutionPolicy Bypass -File analizar.ps1 [log] [informe]
param(
    [string]$Log = (Join-Path (Split-Path $PSScriptRoot) 'registros\ultimo-log.txt'),
    [string]$Out = (Join-Path (Split-Path $PSScriptRoot) 'registros\informe.txt')
)
$ErrorActionPreference = 'Stop'
$esc = [char]27
$lines = (Get-Content -LiteralPath $Log) -replace "$esc\[[0-9;]*m", ''
$r = New-Object System.Collections.Generic.List[string]
function Add([string]$s) { $r.Add($s) }
function Head([string]$s) { Add ''; Add ('=' * 78); Add $s; Add ('=' * 78) }
function Short([string]$s, [int]$n = 150) { if ($s.Length -gt $n) { $s.Substring(0, $n) + '...' } else { $s } }
function Msg([string]$line) { if ($line -match '^\S+\s+\w+\s+\S+: (.*)$') { $matches[1] } else { $line } }

Head "INFORME VICTORY  -  $(Get-Date -Format 'yyyy-MM-dd HH:mm')"
$first = ($lines | Where-Object { $_ -match '^\d{4}-' } | Select-Object -First 1)
$last = ($lines | Where-Object { $_ -match '^\d{4}-' } | Select-Object -Last 1)
Add "Registro: $Log ($($lines.Count) lineas)"
if ($first) { Add "Desde $($first.Substring(11,8)) hasta $($last.Substring(11,8)) (hora UTC)" }
foreach ($p in 'host descriptor heap count', 'host view heap', 'lanes_min', 'shader cache entries of another build', 'presenting a render target') {
    $lines | Where-Object { $_ -match [regex]::Escape($p) } | Select-Object -First 2 | ForEach-Object { Add ('  ' + (Short (Msg $_) 200)) }
}

# --- Rendimiento ---------------------------------------------------------
Head 'RENDIMIENTO (una linea cada ~5 s)'
$perf = foreach ($l in $lines) {
    if ($l -match 'T(\d\d:\d\d:\d\d).*victory_gpu::host: (?:\[.*?\] )?([\d.]+) fps, ([\d.]+) ms/frame \(([\d.]+) preparing.*?; ([\d.]+) on the GPU.*?(\d+) draws/frame, dropped (\d+) without a host pipeline \((\d+) being made\)') {
        [pscustomobject]@{ T = $matches[1]; Fps = [double]$matches[2]; Ms = [double]$matches[3]; Prep = [double]$matches[4]; Gpu = [double]$matches[5]; Draws = [int]$matches[6]; Dropped = [int]$matches[7]; Making = [int]$matches[8] }
    }
}
if ($perf) {
    Add ('{0,-9} {1,6} {2,8} {3,8} {4,8} {5,8} {6,7} {7,7} {8,6}' -f 'hora', 'fps', 'ms/fot', 'prep', 'GPU', 'resto', 'draws', 'perdid', 'haci.')
    foreach ($p in $perf) {
        $rest = [math]::Max(0, $p.Ms - $p.Prep - $p.Gpu)
        Add ('{0,-9} {1,6} {2,8} {3,8} {4,8} {5,8:N0} {6,7} {7,7} {8,6}' -f $p.T, $p.Fps, $p.Ms, $p.Prep, $p.Gpu, $rest, $p.Draws, $p.Dropped, $p.Making)
    }
    $world = @($perf | Where-Object { $_.Draws -gt 500 })
    if ($world.Count) {
        $m = $world | Measure-Object Fps -Average -Minimum -Maximum
        $d = $world | Measure-Object Dropped -Average
        $dr = $world | Measure-Object Draws -Average
        Add ''
        Add ("En el mundo: fps media {0:N2} (min {1}, max {2}); draws/fotograma {3:N0}; perdidos/fotograma {4:N0} ({5:P0})" -f $m.Average, $m.Minimum, $m.Maximum, $dr.Average, $d.Average, ($d.Average / [math]::Max(1, $dr.Average + $d.Average)))
        $rest = ($world | ForEach-Object { [math]::Max(0, $_.Ms - $_.Prep - $_.Gpu) } | Measure-Object -Average).Average
        Add ("Tiempo por fotograma: preparar {0:N0} ms, GPU {1:N0} ms, resto (CPU del juego, esperas, paginacion) {2:N0} ms" -f ($world | Measure-Object Prep -Average).Average, ($world | Measure-Object Gpu -Average).Average, $rest)
    }
}
else { Add '(no hay lineas de fps)' }

# --- Dibujos perdidos: el ultimo informe por fotograma ---------------------
Head 'DIBUJOS PERDIDOS POR FOTOGRAMA (ultimo informe del registro)'
$drops = @()
for ($i = $lines.Count - 1; $i -ge 0; $i--) {
    if ($lines[$i] -match 'dropped ([\d.]+)/frame without a host pipeline: (.*)$') {
        $stamp = $lines[$i].Substring(0, 19)
        $drops = @($lines | Where-Object { $_.StartsWith($stamp) -and $_ -match 'dropped ([\d.]+)/frame without a host pipeline: (.*)$' } | ForEach-Object {
                $null = $_ -match 'dropped ([\d.]+)/frame without a host pipeline: (.*)$'
                [pscustomobject]@{ N = [double]$matches[1]; Why = $matches[2] } })
        break
    }
}
if ($drops.Count) {
    $cat = $drops | Group-Object {
        $w = $_.Why
        if ($w -match 'a table not made') { 'sin ranuras de descriptores (tabla no hecha)' }
        elseif ($w -match '^skipped shader') { 'saltado a proposito (VICTORY_SKIP_PIPELINES / pelo)' }
        elseif ($w -match '^compute ') { 'shader de calculo sin traducir' }
        elseif ($w -match 'refused') { 'pipeline rechazado por el driver' }
        elseif ($w -match 'being made') { 'pipeline aun en construccion' }
        else { 'otros: ' + (Short $w 60) }
    }
    foreach ($g in ($cat | Sort-Object { ($_.Group | Measure-Object N -Sum).Sum } -Descending)) {
        Add ('{0,8:N1}/fot  {1}' -f ($g.Group | Measure-Object N -Sum).Sum, $g.Name)
    }
    Add ''
    Add 'Los 25 mayores:'
    $drops | Sort-Object N -Descending | Select-Object -First 25 | ForEach-Object { Add ('{0,8:N1}/fot  {1}' -f $_.N, (Short $_.Why 130)) }
}
else { Add '(no hay informe de perdidas: hace falta la compilacion de diagnostico)' }

# --- Shaders que no se traducen ------------------------------------------
Head 'SHADERS QUE NO SE TRADUCEN'
$fails = foreach ($l in $lines) {
    if ($l -match 'shader does not translate' -and $l -match 'stage="?(\w+)"?\s+hash=(\w+)\s+error=(.*?)(?:\s+name="?([^"]*)"?)?$') {
        $why = $matches[3] -replace '^converter shader\.dxil v1: ', '' -replace '^GFX10 code at 0x[0-9a-f]+: ', ''
        [pscustomobject]@{ Stage = $matches[1]; Hash = $matches[2]; Why = (Short $why 90); Name = $matches[4] }
    }
}
$cost = @{}
foreach ($d in $drops) { if ($d.Why -match '^compute (\w+)') { $cost[$matches[1]] = $d.N } }
if ($fails) {
    $fails | Group-Object Why | Sort-Object Count -Descending | ForEach-Object { Add ('{0,4}  {1}' -f $_.Count, $_.Name) }
    Add ''
    Add 'Por coste (dibujos perdidos/fotograma), con nombre del programa:'
    $fails | Sort-Object Hash -Unique | Sort-Object { -[double]($cost[$_.Hash]) } | Select-Object -First 40 | ForEach-Object {
        $c = if ($cost.ContainsKey($_.Hash)) { '{0,7:N1}' -f $cost[$_.Hash] } else { '      -' }
        Add ("$c  {0,-8} {1}  {2,-45} {3}" -f $_.Stage, $_.Hash, (Short $_.Name 45), (Short $_.Why 60))
    }
}
else { Add '(ninguno)' }

# --- Aproximaciones wave64 -------------------------------------------------
Head 'SHADERS WAVE64 APROXIMADOS (cambios de este fork para NVIDIA)'
$approx = $lines | Where-Object { $_ -match 'wave64 approximated' }
if ($approx) { $approx | ForEach-Object { if ($_ -match 'hash=(\w+)\s+approx="?([\w-]+)"?\s+name="?([^"]*)') { Add ('{0,-18} {1}  {2}' -f $matches[2], $matches[1], $matches[3]) } } }
else { Add '(ninguno registrado; con cache llena no se registran: borra %LOCALAPPDATA%\victory\cache\shaders)' }

# --- Descriptores ----------------------------------------------------------
Head 'DESCRIPTORES'
$used = foreach ($l in $lines) { if ($l -match 'dynamic descriptor slots used=(\d+) spare=(\d+)') { [pscustomobject]@{ U = [int]$matches[1]; S = [int]$matches[2] } } }
if ($used) { Add ("Ranuras dinamicas usadas: max {0:N0} de {1:N0}" -f ($used | Measure-Object U -Maximum).Maximum, $used[0].S) }
$past = foreach ($l in $lines) { if ($l -match 'title slot past the host heap index=(\d+)') { [int]$matches[1] } }
if ($past) { Add ("Accesos a ranuras del juego fuera del heap: {0} avisos, indice max {1:N0}, min {2:N0}" -f $past.Count, ($past | Measure-Object -Maximum).Maximum, ($past | Measure-Object -Minimum).Minimum) }
foreach ($p in 'no free dynamic', 'did not fit', 'larger than the dynamic', 'null unordered access') {
    $n = ($lines | Where-Object { $_ -match $p }).Count
    if ($n) { Add ("{0,5}x  {1}" -f $n, $p) }
}

# --- Memoria ---------------------------------------------------------------
Head 'MEMORIA'
$commit = foreach ($l in $lines) { if ($l -match 'commit (\d+) MiB \(peak (\d+) MiB\)') { [int]$matches[2] } }
if ($commit) { Add ("Pico de memoria comprometida: {0:N1} GB" -f (($commit | Measure-Object -Maximum).Maximum / 1024)) }
$ram = (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB
Add ("RAM fisica: {0:N1} GB" -f $ram)

# --- Avisos ----------------------------------------------------------------
Head 'AVISOS Y ERRORES (por tipo)'
$lines | Where-Object { $_ -match '\s(WARN|ERROR)\s' } | ForEach-Object {
    $m = Msg $_
    ($m -replace '0x[0-9a-fA-F]+', '#' -replace '\b[0-9a-f]{16}\b', 'H' -replace '\d+(\.\d+)?', 'N' -replace '\s+\w+=.*$', '').Trim()
} | Group-Object | Sort-Object Count -Descending | Select-Object -First 30 | ForEach-Object { Add ('{0,6}x  {1}' -f $_.Count, (Short $_.Name 120)) }

# --- HWiNFO (newest CSV in "LOGS HWINFO") ---------------------------------
Head 'HWINFO (sensores del PC durante la partida)'
$hwDir = Join-Path (Split-Path $PSScriptRoot) 'LOGS HWINFO'
$hw = Get-ChildItem $hwDir -Filter *.csv -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
if ($hw) {
    $rows = Get-Content -LiteralPath $hw.FullName -Encoding Default
    $head = ($rows[0] -split ',') | ForEach-Object { $_.Trim('"') }
    $data = @($rows | Select-Object -Skip 1 | Where-Object { $_ -match '^\d' } | ForEach-Object { , ($_ -split ',') })
    Add "$($hw.Name): $($data.Count) muestras ($($hw.LastWriteTime))"
    # The last column of a name: the NVIDIA card's (the integrated Radeon's come first).
    function Col([string]$name) { $i = -1; for ($k = 0; $k -lt $head.Count; $k++) { if ($head[$k] -eq $name) { $i = $k } }; $i }
    function Stat([string]$name, [string]$label) {
        $i = Col $name
        if ($i -lt 0) { return }
        $v = @($data | ForEach-Object { $x = 0.0; if ($i -lt $_.Count -and [double]::TryParse($_[$i].Trim('"'), [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$x)) { $x } })
        if ($v.Count) { $m = $v | Measure-Object -Average -Maximum; Add ('{0,-38} media {1,9:N1}   max {2,9:N1}' -f $label, $m.Average, $m.Maximum) }
    }
    Stat 'Total CPU Usage [%]' 'CPU total %'
    Stat 'Max CPU/Thread Usage [%]' 'CPU hilo mas cargado %'
    Stat 'GPU Core Load [%]' 'GPU NVIDIA carga del nucleo %'
    Stat 'GPU D3D Usage [%]' 'GPU NVIDIA uso D3D %'
    Stat 'GPU Memory Controller Load [%]' 'GPU NVIDIA controlador de memoria %'
    Stat 'GPU Bus Load [%]' 'GPU NVIDIA bus PCIe %'
    Stat 'GPU D3D Memory Dedicated [MB]' 'GPU NVIDIA VRAM usada MB'
    Stat 'GPU Power [W]' 'GPU NVIDIA consumo W'
    # Commit: what ran out at every device removal so far (min of what was left matters).
    Stat 'Virtual Memory Committed [MB]' 'Memoria comprometida MB'
    $iv = Col 'Virtual Memory Available [MB]'
    if ($iv -ge 0) {
        $v = @($data | ForEach-Object { $x = 0.0; if ($iv -lt $_.Count -and [double]::TryParse($_[$iv].Trim('"'), [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$x)) { $x } })
        if ($v.Count) { $m = $v | Measure-Object -Average -Minimum; Add ('{0,-38} media {1,9:N1}   MIN {2,9:N1}' -f 'Comprometible libre MB', $m.Average, $m.Minimum) }
    }
    Stat 'Physical Memory Used [MB]' 'RAM usada MB'
    Stat 'Physical Memory Load [%]' 'RAM carga %'
    Stat 'Page File Used [MB]' 'Archivo de paginacion usado MB'
    Stat 'DRAM Read Bandwidth [GB/s]' 'RAM lectura GB/s'
    Stat 'DRAM Write Bandwidth [GB/s]' 'RAM escritura GB/s'
    Stat 'CPU (Tctl/Tdie) [°C]' 'CPU temperatura C'
    Stat 'GPU Temperature [°C]' 'GPU temperatura C'
    # The busiest hardware threads on average (a thread pinned near 100% is a bottleneck).
    $threads = for ($k = 0; $k -lt $head.Count; $k++) {
        if ($head[$k] -match '^Core (\d+) T(\d) Usage \[%\]$') {
            $kk = $k
            $v = @($data | ForEach-Object { $x = 0.0; if ([double]::TryParse($_[$kk].Trim('"'), [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$x)) { $x } })
            if ($v.Count) { [pscustomobject]@{ Name = $head[$k] -replace ' Usage \[%\]', ''; Avg = ($v | Measure-Object -Average).Average } }
        }
    }
    if ($threads) { Add ('Hilos mas cargados: ' + (($threads | Sort-Object Avg -Descending | Select-Object -First 6 | ForEach-Object { '{0} {1:N0}%' -f $_.Name, $_.Avg }) -join ', ')) }
}
else { Add "(no hay registros en $hwDir)" }

# --- crashes.log -----------------------------------------------------------
Head 'CRASHES.LOG (ultimas lineas)'
$crash = Get-ChildItem "$env:LOCALAPPDATA\victory\data" -Recurse -Filter crashes.log -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
if ($crash) { Add "$($crash.FullName) ($($crash.LastWriteTime))"; Get-Content $crash.FullName -Tail 25 | ForEach-Object { Add ('  ' + (Short $_ 160)) } }
else { Add '(no hay)' }

$r | Set-Content -LiteralPath $Out -Encoding UTF8
Write-Output "Informe escrito en $Out"
