@echo off
rem Carpeta del proyecto (la que contiene el volcado del juego, v7900xtx y herramientas)
set "RAIZ=%~dp0."
rem Juego con VIctory-7900XTX (carpeta v7900xtx, commit 0a43566 fijado), version
rem normal (release). Desde el 2026-11-26 es la base: en esta NVIDIA dibuja
rem paredes, suelos y texturas que ztrx no dibujaba, a la misma velocidad.
rem Ajustes: los de su scripts\play.ps1 (sin -Safe), con dos cambios para
rem NVIDIA (ver ztrx\docs\measurements.md):
rem   VICTORY_RELAY=0 y VICTORY_INDIRECT_BATCH=0: con ellos encendidos, en
rem   NVIDIA (tabla de descriptores limitada a 1.000.000) se agotan los huecos
rem   de tablas y se pierden miles de dibujos por fotograma (imagen rota).
rem   Se volveran a encender cuando eso este arreglado de raiz.
set VICTORY_TEXTURE_NO_WAIT=1
set VICTORY_RELAY=2
set VICTORY_WIDE_BACK=1
set VICTORY_CARD_REHASH_RUNS=1
set VICTORY_JOIN_COPIES=1
set VICTORY_INDIRECT_WINDOW=1
set VICTORY_RELAY_COPY=1
set VICTORY_CARD_STEPS=2
set VICTORY_INDIRECT_BATCH=1
set VICTORY_MAP_THREADS=1
set VICTORY_TITLE_PRIORITIES=0
set VICTORY_CARD_AWAKE=1
set VICTORY_SHOW_AFTER=1
set VICTORY_AMBIENT=0.8
set VICTORY_SKIP_PIPELINES=none
set VICTORY_THIN=1
set VICTORY_JOIN_PARTS=8
set VICTORY_UPLOAD_AHEAD=1
rem Relay con los dos arreglos de raiz de los huecos de descriptores (2026-11-26):
rem bloques de 512 por lista y huecos devueltos al terminar la tarjeta.
rem Medido: 8,0 fps frente a 4,4, sin dibujos perdidos, capturas iguales a la base.
set VICTORY_SLOT_CHUNKS=512
set VICTORY_EARLY_SLOTS=1
rem Buffers del juego (64 KB o mas) en la VRAM: los shaders dejan de leerlos por el PCIe.
rem Medido (version normal): 11,9 fps, capturas iguales a la base. Las VENTANAS en VRAM
rem (VICTORY_CARD_WINDOWS_MB) rompen texturas de la pared: NO activarlas.
set VICTORY_CARD_BUFFERS_MIN_KB=64
set VICTORY_CARD_BUFFERS_MB=3072
rem Presion de memoria contando la memoria comprometida (causa de los cierres):
rem medido -1,4 GB comprometidos a los mismos fps en 17 min (2026-11-26).
set VICTORY_COMMIT_AWARE=1
rem Ventanas de memoria del juego en VRAM visible por la CPU, un solo lado (2026-11-26):
rem 15,8 fps frente a 11,9, celda igual a la base, 31,8 GB comprometidos.
set VICTORY_WINDOWS_BAR_MB=4096
rem Ondas plegadas: shaders de 64 hilos en NVIDIA (pase de pantalla completa que se perdia).
rem Arregla el interior de la celda y la franja de abajo. Sin bloques de texturas:
rem 17,3 fps sostenidos 15 min, 31,3 GB comprometidos como maximo (2026-11-26).
set VICTORY_FOLDED_WAVES=1
set VICTORY_TEXTURE_POOL=0
rem Caras animadas (2026-11-26): vistas d16 por tablas de descriptores, portado de
rem codec-d/cool_fox f4b48ad. Medido en la cinematica inicial: gestos y boca se mueven.
set VICTORY_D16_TABLE_KINDS=1
rem Control de memoria (portado de cool_fox, con limpieza solo en estado critico) y horneado
rem exacto de las caras. Medido en la cafeteria (2026-11-26 11:15): 16,6 fps frente a 14,7,
rem -0,7 GB comprometidos, misma imagen, sin cierres. (VICTORY_VRAM_BUDGET: rechazado, fps a la mitad.)
set VICTORY_RESIDENCY=1
set VICTORY_BAKE_EXACT_INPUTS=1
rem Texturas nuevas sin una espera de residencia por objeto (staging en bloques, lotes).
rem Medido en la cafeteria (11:45): 17,6 fps frente a 15,0, misma imagen, sin cierres.
rem Vuelto a activar 13:46: la prueba fija del atraco mostro que los modelos sin cargar y el suelo
rem negro salen tambien sin el (falta de sitio en la VRAM); con el, 13,0 fps frente a 12,1.
set VICTORY_ALLOC_BATCH=1
rem Copias de memoria del juego que solo sostienen descriptores sobre memoria ya liberada:
rem se sueltan (como hace la consola). Cafeteria 12:20: mismos fps, ventanas -130 MB, misma imagen.
rem Pensado para partidas largas (las ventanas llegaban a 6,7 GB en el cierre).
rem Atraco: 14,8 fps con STALE_SLOTS frente a 13,0 sin el.
rem Version: target\jugar-diag\victory.exe de las 13:34 (la de las 12:12 queda como victory-1212.exe).
set VICTORY_STALE_SLOTS=1
rem Mando: el teclado Razer se anuncia como un mando XInput vacio; se ignora
rem XInput y se lee el DualSense directamente (anadido en este PC).
set VICTORY_NO_XINPUT=1
rem Partidas y cache dentro del proyecto, NO en %LOCALAPPDATA%: si el juego
rem se abre desde la app Claude, Windows desvia lo que escribe en AppData a
rem AppData\Local\Packages\Claude_...\LocalCache, y la partida queda partida
rem en dos copias; al borrar una version vieja que existe en las dos, el
rem runtime recibe el error 4395 y el juego se queda cargando para siempre
rem (2026-11-26). Las copias antiguas siguen en %LOCALAPPDATA%\ztrx\data.
set VICTORY_CACHE_DIR=%RAIZ%\datos\cache-v7900xtx
set VICTORY_DATA_DIR=%RAIZ%\datos\partidas
if not exist "%VICTORY_CACHE_DIR%" mkdir "%VICTORY_CACHE_DIR%"
rem SignalRGB cerrado mientras se juega (2026-11-26): en el cierre de las 08:31
rem tenia 7,7 GB comprometidos y el PC se quedo sin memoria comprometible.
rem Se cierra la aplicacion (no el servicio, 10 MB) y se vuelve a abrir al salir.
set "SIGNALRGB=%LOCALAPPDATA%\VortxEngine\SignalRgbLauncher.exe"
set SIGNAL_ABIERTO=0
powershell -NoProfile -Command "if (Get-Process SignalRgb -ErrorAction SilentlyContinue) { Write-Host 'Cerrando SignalRGB mientras juegas...'; Stop-Process -Name SignalRgb,SignalRgbLauncher -Force -ErrorAction SilentlyContinue; exit 1 }; exit 0"
if errorlevel 1 set SIGNAL_ABIERTO=1
rem Datos de CADA partida (pedido 2026-11-26, hasta que el usuario diga lo contrario):
rem version de diagnostico (mismos fps medidos que la normal) con DRED, registro completo
rem y contadores de memoria del PC cada 5 s, en registros\partidas\<fecha-hora>\.
set VICTORY_D3D12_DRED=light
for /f %%i in ('powershell -NoProfile -Command "Get-Date -Format yyyyMMdd-HHmmss"') do set SESION=%%i
set "CARPETA=%RAIZ%\registros\partidas\%SESION%"
mkdir "%CARPETA%" 2>nul
set VICTORY_ > "%CARPETA%\ajustes.txt"
start "" /min powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%RAIZ%\herramientas\registrar-partida.ps1" -Carpeta "%CARPETA%"
cd /d "%RAIZ%\v7900xtx"
set LOG=%CARPETA%\log.txt
target\jugar-diag\victory.exe run "%RAIZ%\juego\game_scarlett_master.exe" --execute > "%LOG%" 2>&1
copy /y "%LOG%" "%RAIZ%\registros\ultimo-log.txt" >nul
if "%SIGNAL_ABIERTO%"=="1" if exist "%SIGNALRGB%" (
  echo Volviendo a abrir SignalRGB...
  start "" "%SIGNALRGB%"
)
echo El juego se ha cerrado. Analizando el registro...
powershell -NoProfile -ExecutionPolicy Bypass -File "%RAIZ%\herramientas\analizar.ps1"
echo Informe en %RAIZ%\registros\informe.txt
pause






