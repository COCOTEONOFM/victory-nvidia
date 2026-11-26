@echo off

rem ======================================================================

rem PRUEBA APARTE: el juego en modo Xbox Series S (2026-11-26).

rem Separada del proyecto principal: su propia partida (copia de la partida de

rem la cafeteria), su propia cache (shaders copiados; biblioteca de pipelines

rem nueva) y sus propios registros, todo dentro de pruebas-series-s\.

rem Nada de aqui toca datos\partidas ni datos\cache-v7900xtx.

rem El runtime ya trae el modo: "--console series-s" (memoria del titulo

rem 7.776 MiB, tipo de consola Series S: el juego elige resolucion y texturas

rem de Series S). AVISO: en Series S el juego presenta en dos planos (escena +

rem interfaz); cool_fox lo junta (compose.rs) y esta version aun no: puede

rem faltar o verse mal el HUD.

rem ======================================================================

set "PRUEBA=%~dp0."

set "RAIZ=%~dp0.."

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

rem Version: target\jugar-diag\victory.exe de las 11:37 (la de las 10:53 queda como victory-1053.exe).

set VICTORY_ALLOC_BATCH=1

rem Mando: el teclado Razer se anuncia como un mando XInput vacio; se ignora

rem XInput y se lee el DualSense directamente (anadido en este PC).

set VICTORY_NO_XINPUT=1

set VICTORY_CACHE_DIR=%PRUEBA%\cache

set VICTORY_DATA_DIR=%PRUEBA%\partidas

set VICTORY_D3D12_DRED=light

for /f %%i in ('powershell -NoProfile -Command "Get-Date -Format yyyyMMdd-HHmmss"') do set SESION=%%i

set "CARPETA=%PRUEBA%\registros\%SESION%"

mkdir "%CARPETA%" 2>nul

set VICTORY_ > "%CARPETA%\ajustes.txt"

start "" /min powershell -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "%RAIZ%\herramientas\registrar-partida.ps1" -Carpeta "%CARPETA%"

cd /d "%RAIZ%\v7900xtx"

target\jugar-diag\victory.exe run "%RAIZ%\juego\game_scarlett_master.exe" --execute --console series-s > "%CARPETA%\log.txt" 2>&1

echo El juego (Series S) se ha cerrado. Registro en %CARPETA%

pause

