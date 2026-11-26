<#
Summary of a GPU timing run (VICTORY_GPU_TIMING + VICTORY_D3D12_DRED, see medir.ps1):
the card's time per frame by kind of command (and the mean per command), and the
pipelines that take most of it, averaged over the run's 5 s reports from the
measured window on.

  powershell -File herramientas\tiempos-gpu.ps1 registros\mediciones\<carpeta>
#>
param([Parameter(Mandatory)][string]$Carpeta, [int]$Top = 25)
$esc = [char]27
$t = (Get-Content (Join-Path $Carpeta 'log.txt')) -replace "$esc\[[0-9;]*m", ''
# Only reports after the world was drawn: the second half of the log's reports.
$heads = @(); for ($i = 0; $i -lt $t.Count; $i++) { if ($t[$i] -match 'kinds together: ([\d.]+) ms a frame; by first word: (.*)$') { $heads += $i } }
if (-not $heads.Count) { 'No hay bloques de tiempos de GPU en este registro.'; exit 1 }
$use = $heads | Select-Object -Skip ([int]($heads.Count / 2))
$total = @(); $kinds = @{}; $pipes = @{}
foreach ($i in $use) {
    $null = $t[$i] -match 'kinds together: ([\d.]+) ms a frame; by first word: (.*)$'
    $total += [double]$matches[1]
    foreach ($k in ($matches[2] -split ', ')) {
        if ($k -match '^(\S+) ([\d.]+) ms in (\d+)') {
            if (-not $kinds[$matches[1]]) { $kinds[$matches[1]] = @(0.0, 0.0, 0) }
            $kinds[$matches[1]][0] += [double]$matches[2]; $kinds[$matches[1]][1] += [double]$matches[3]; $kinds[$matches[1]][2]++
        }
    }
    for ($j = $i + 1; $j -le $i + 40 -and $j -lt $t.Count; $j++) {
        if ($t[$j] -match "card's time by command \(timing run\): ([\d.]+) ms a frame in ([\d.]+) commands a frame, the longest [\d.]+ ms: (.*)$") {
            $k = $matches[3]
            if (-not $pipes[$k]) { $pipes[$k] = @(0.0, 0.0) }
            $pipes[$k][0] += [double]$matches[1]; $pipes[$k][1] += [double]$matches[2]
        } else { break }
    }
}
$n = $use.Count
$s = $total | Sort-Object
"Bloques usados: $n (de $($heads.Count)). Tiempo de la tarjeta en comandos del juego: mediana $([math]::Round($s[[int](($s.Count - 1) / 2)], 1)) ms/fotograma."
"Por tipo (media por fotograma, comandos, coste medio por comando):"
foreach ($k in ($kinds.Keys | Sort-Object { - $kinds[$_][0] })) {
    $ms = $kinds[$k][0] / $kinds[$k][2]; $c = $kinds[$k][1] / $kinds[$k][2]
    "  {0,-10} {1,7:N1} ms  {2,6:N0} comandos  {3,6:N1} us/comando" -f $k, $ms, $c, ($(if ($c) { 1000 * $ms / $c } else { 0 }))
}
"Pipelines con mas tiempo (media por fotograma sobre los bloques en que salen entre los 40 primeros):"
$pipes.GetEnumerator() | Sort-Object { - $_.Value[0] } | Select-Object -First $Top | ForEach-Object {
    "  {0,6:N2} ms  {1,6:N0} cmds  {2}" -f ($_.Value[0] / $n), ($_.Value[1] / $n), $_.Key
}
