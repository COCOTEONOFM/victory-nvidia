<#
While a medir.ps1 run goes (started separately), waits until the game draws
the world, then takes screenshots of its window every -CadaS seconds.

  powershell -File herramientas\capturas-medicion.ps1 -Nombre relay -Tras 60 -N 4

Tries PrintWindow (works with covered windows) and falls back to a copy of
the screen at the window's place when PrintWindow gives a black picture.
Files: capturas\<Nombre>-<i>.png (half size).
#>
param([string]$Nombre = 'prueba', [int]$Tras = 60, [int]$N = 4, [int]$CadaS = 10)
$raiz = Split-Path $PSScriptRoot
$dir = Join-Path $raiz 'capturas'
New-Item -ItemType Directory -Force $dir | Out-Null
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Win2 {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[Win2]::SetProcessDPIAware() | Out-Null
# Wait for the run's newest log to show the world (>= 1000 draws a frame).
$esc = [char]27
$deadline = (Get-Date).AddSeconds(900)
while ((Get-Date) -lt $deadline) {
    $run = Get-ChildItem (Join-Path $raiz 'registros\mediciones') -Directory | Sort-Object Name | Select-Object -Last 1
    $log = Join-Path $run.FullName 'log.txt'
    if (Test-Path $log) {
        $l = (Get-Content $log -Tail 400 -ErrorAction SilentlyContinue) -replace "$esc\[[0-9;]*m", '' | Where-Object { $_ -match '(\d+) draws/frame' } | Select-Object -Last 1
        if ($l -match '(\d+) draws/frame' -and [int]$matches[1] -ge 1000) { break }
    }
    Start-Sleep 3
}
Start-Sleep $Tras
function Dark($bmp) {
    $sum = 0; $n = 0
    for ($x = 0; $x -lt $bmp.Width; $x += [Math]::Max(1, [int]($bmp.Width / 40))) {
        for ($y = 0; $y -lt $bmp.Height; $y += [Math]::Max(1, [int]($bmp.Height / 40))) {
            $c = $bmp.GetPixel($x, $y); $sum += $c.R + $c.G + $c.B; $n++
        }
    }
    ($sum / [Math]::Max(1, $n)) -lt 6
}
for ($i = 1; $i -le $N; $i++) {
    $p = Get-Process victory -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if (-not $p) { 'el juego no esta abierto'; break }
    $r = New-Object Win2+RECT
    [Win2]::GetClientRect($p.MainWindowHandle, [ref]$r) | Out-Null
    $w = [Math]::Max(1, $r.R - $r.L); $h = [Math]::Max(1, $r.B - $r.T)
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $dc = $g.GetHdc()
    [Win2]::PrintWindow($p.MainWindowHandle, $dc, 3) | Out-Null
    $g.ReleaseHdc($dc)
    $how = 'PrintWindow'
    if (Dark $bmp) {
        $pt = New-Object Win2+POINT
        [Win2]::ClientToScreen($p.MainWindowHandle, [ref]$pt) | Out-Null
        $g.CopyFromScreen($pt.X, $pt.Y, 0, 0, (New-Object System.Drawing.Size $w, $h))
        $how = 'pantalla'
    }
    # PrintWindow of a flip-model window can give the swap chain unscaled in
    # the top-left corner, the rest black: keep only the drawn part.
    $cw = $w; $ch = $h
    while ($cw -gt 64) {
        $lit = $false
        for ($y = 0; $y -lt $h; $y += 16) { $c = $bmp.GetPixel($cw - 1, $y); if ($c.R + $c.G + $c.B -gt 12) { $lit = $true; break } }
        if ($lit) { break }; $cw -= 4
    }
    while ($ch -gt 64) {
        $lit = $false
        for ($x = 0; $x -lt $cw; $x += 16) { $c = $bmp.GetPixel($x, $ch - 1); if ($c.R + $c.G + $c.B -gt 12) { $lit = $true; break } }
        if ($lit) { break }; $ch -= 4
    }
    if ($cw -lt $w -or $ch -lt $h) {
        $crop = $bmp.Clone((New-Object System.Drawing.Rectangle 0, 0, $cw, $ch), $bmp.PixelFormat)
        $bmp.Dispose(); $bmp = $crop; $w = $cw; $h = $ch
        if ($w -lt 2200) { $w = $w * 2; $h = $h * 2 }   # keep it full size when small
    }
    $small = New-Object System.Drawing.Bitmap $bmp, ([int]($w / 2)), ([int]($h / 2))
    $out = Join-Path $dir "$Nombre-$i.png"
    $small.Save($out, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose(); $small.Dispose()
    "$out ($how)"
    Start-Sleep $CadaS
}
