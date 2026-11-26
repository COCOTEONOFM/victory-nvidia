<#
Turns "victory.exe+0x1234" addresses into function names, from the PDB next
to the exe (charter M0: crash symbolizer / thread map names).

  powershell -File herramientas\simbolizar.ps1 victory.exe+0x18bd23 victory.exe+0x179cb5
  powershell -File herramientas\simbolizar.ps1 -Fichero registros\mapa-hilos.txt   (rewrites a copy with names: *.nombres.txt)

-Build diag (default) or release picks ztrx\target\<build>\victory.exe.
#>
param([string[]]$Direcciones = @(), [string]$Fichero = '', [ValidateSet('diag', 'release')][string]$Build = 'diag')
$raiz = Split-Path $PSScriptRoot
$exe = Join-Path $raiz "ztrx\target\$Build\victory.exe"
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class Sym {
    [DllImport("dbghelp.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern bool SymInitializeW(IntPtr h, string path, bool invade);
    [DllImport("dbghelp.dll", SetLastError=true)] public static extern uint SymSetOptions(uint o);
    [DllImport("dbghelp.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern ulong SymLoadModuleExW(IntPtr h, IntPtr f, string image, string module, ulong baseOfDll, uint size, IntPtr data, uint flags);
    [DllImport("dbghelp.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern bool SymFromAddrW(IntPtr h, ulong addr, out ulong disp, IntPtr info);
    public static string Name(IntPtr h, ulong addr) {
        IntPtr buf = Marshal.AllocHGlobal(88 + 2048);
        try {
            for (int i = 0; i < 88 + 2048; i++) Marshal.WriteByte(buf, i, 0);
            Marshal.WriteInt32(buf, 0, 88);          // SizeOfStruct
            Marshal.WriteInt32(buf, 80, 1000);       // MaxNameLen
            ulong d;
            if (!SymFromAddrW(h, addr, out d, buf)) return null;
            int len = Marshal.ReadInt32(buf, 76);    // NameLen
            return Marshal.PtrToStringUni(new IntPtr(buf.ToInt64() + 84), Math.Min(len, 1000)) + "+0x" + d.ToString("x");
        } finally { Marshal.FreeHGlobal(buf); }
    }
}
'@
$h = [IntPtr]12345
[Sym]::SymSetOptions(0x2 -bor 0x10) | Out-Null   # UNDNAME | LOAD_LINES (deferred loads found no PDB)
[Sym]::SymInitializeW($h, (Split-Path $exe), $false) | Out-Null
$base = [uint64]0x140000000
$loaded = [Sym]::SymLoadModuleExW($h, [IntPtr]::Zero, $exe, $null, $base, 0, [IntPtr]::Zero, 0)
if ($loaded -eq 0) { "No se pudo cargar $exe"; exit 1 }
function Resolve-One([string]$text) {
    if ($text -match 'victory\.exe\+0x([0-9a-f]+)') {
        $n = [Sym]::Name($h, $base + [Convert]::ToUInt64($matches[1], 16))
        if ($n) { return $n }
    }
    return $text
}
if ($Fichero) {
    $out = [IO.Path]::ChangeExtension($Fichero, '.nombres.txt')
    (Get-Content $Fichero) | ForEach-Object { [regex]::Replace($_, 'victory\.exe\+0x[0-9a-f]+', { param($m) Resolve-One $m.Value }) } | Set-Content $out -Encoding UTF8
    "Escrito $out"
}
foreach ($d in $Direcciones) { "$d  ->  $(Resolve-One $d)" }
