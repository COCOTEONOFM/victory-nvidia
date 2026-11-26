# VIctory para NVIDIA — títulos de Xbox Series en PC con tarjetas NVIDIA

Fork de [avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX), que a su vez parte de [VIctory](https://github.com/Marvisak/VIctory): una capa de compatibilidad que ejecuta de forma nativa en Windows un título de Xbox Series a partir de **archivos que pone el propio usuario**. Este fork está centrado en **tarjetas NVIDIA** (probado en una RTX 4080 SUPER).

> **Este repositorio no contiene ningún archivo del juego**: ni ejecutable, ni recursos, ni shaders, ni capturas, ni partidas, ni cachés derivadas. Necesitas tu propia copia del juego. No está afiliado ni respaldado por el desarrollador ni por el editor del juego. Ver [docs/asset-policy.md](docs/asset-policy.md).

*English summary below.*

## Estado (2026-11-26), medido en un solo PC

Windows 11, Ryzen 9 7900X3D, 32 GB de RAM, RTX 4080 SUPER 16 GB, perfil Series X.

| | |
|---|---|
| Arranque, menús, cinemáticas | funciona |
| Prólogo | jugable: celda, cafetería, atraco, persecución, cinemática final del capítulo |
| Caras | animadas: los personajes mueven la boca y los gestos al hablar |
| Velocidad, cinemática de la cafetería (prueba fija) | 13,8 → **17,6 fps** con los arreglos de este fork |
| Velocidad, cinemática del atraco (prueba fija) | 14,2 → **15,4 fps** |
| Velocidad, jugando de verdad | 8-11 fps de mediana, con bajadas a 1-3 fps al cargar zonas nuevas |
| Estabilidad | se cierra (dispositivo de la gráfica perdido) a los 10-15 min con 32 GB de RAM; con 64 GB debería aguantar más |

Sin terminar, y lo sabemos: los ojos brillan en algunos planos, hay modelos que tardan en cargar su detalle, la imagen sale demasiado borrosa y el trazado de rayos sigue apagado.

## Qué añade este fork (todo detrás de interruptores `VICTORY_*`, apagados por defecto)

Cada cambio se midió con y sin él en las mismas escenas y comparando capturas; los rechazados están documentados.

| interruptor | qué arregla | resultado medido |
|---|---|---|
| `VICTORY_SLOT_CHUNKS` / `VICTORY_EARLY_SLOTS` | ranuras de descriptores agotadas en NVIDIA (tope de 1.000.000) | 4,4 → 8,0 fps, cero dibujos perdidos |
| `VICTORY_FOLDED_WAVES` | shaders de 64 hilos en GPUs de 32 hilos sin dividirlos | 6 → 0 pipelines rechazados; interiores correctos |
| `VICTORY_COMMIT_AWARE`, `VICTORY_WINDOWS_BAR_MB` | memoria comprometida y lecturas por PCIe | −1,4 GB; 11,9 → 15,8 fps |
| `VICTORY_D16_TABLE_KINDS` | **caras sin animar y ojos blancos** (portado de cool_fox) | caras animadas |
| `VICTORY_RESIDENCY` | control de memoria (portado de cool_fox, ajustado para 32 GB) | +13 %, −0,7 GB |
| `VICTORY_BAKE_EXACT_INPUTS` | ruido de colores en las caras horneadas | caras limpias |
| `VICTORY_ALLOC_BATCH` | tirones: una espera de residencia por textura | 1,3-4 ms → 0,15-0,6 ms por textura; +17 % |
| `VICTORY_BUFFER_POOL` | lo mismo para los búferes de la gráfica | +4 % en el atraco |
| `VICTORY_STALE_SLOTS` | copias en RAM retenidas por descriptores obsoletos | −704 MB en una partida larga |
| `VICTORY_TEXTURES_FIRST` | texturas esperando sitio en VRAM (suelo negro) | **rechazado: 15,4 → 8,9 fps** en el atraco |
| `VICTORY_WARM_PIPELINES` | compila de antemano los compute que faltan | **rechazado mientras se juega (−10 %)**; útil como sesión sin jugar |
| `VICTORY_VRAM_BUDGET` | ceñirse al presupuesto de VRAM | **rechazado: fps a la mitad** |
| `--console series-s` | perfil Series S (ya existía); lanzador de pruebas aparte | sin probar todavía |

Todo el detalle está en [nvidia/docs/measurements.md](nvidia/docs/measurements.md) y la tabla de progreso en [nvidia/docs/PROGRESO.md](nvidia/docs/PROGRESO.md). El método de trabajo (causa raíz primero, nunca empeorar la imagen, medir cada cambio) está en [nvidia/docs/CHARTER.md](nvidia/docs/CHARTER.md).

## Cómo compilarlo y usarlo

1. Necesitas Rust (versión en `rust-toolchain.toml`), Windows 10/11 x64 y una GPU con D3D12, shader model 6.6 y mesh shaders.
2. **Un archivo no viene incluido:** `crates/victory-formats/src/bcpack-tables.bin`, las tablas del formato BCPack. No es nuestro y no lo distribuimos aquí. Cópialo del repositorio original [Marvisak/VIctory](https://github.com/Marvisak/VIctory) (o de [avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)) al mismo sitio antes de compilar.
3. `cargo build --release -p victory` (o `--profile diag --features diagnostics` para la versión con registros).
4. Copia `victory.example.toml` a `victory.toml` y pon la ruta a **tu** volcado del juego.
5. `nvidia/herramientas/jugar-relay.bat` tiene los ajustes que mejor funcionan en NVIDIA (adapta las rutas a tu carpeta). `nvidia/herramientas/medir.ps1` y `capturas-medicion.ps1` son las herramientas de medición.

Recomendado: archivo de paginación grande y cerrar programas que consumen mucha memoria (en este PC, SignalRGB llegó a 7,7 GB).

## Créditos

Este proyecto es trabajo de mucha gente; aquí solo hay una capa más encima.

- **[Marvisak/VIctory](https://github.com/Marvisak/VIctory)** y sus colaboradores: el cargador, los servicios del runtime, el back end de Direct3D 12 y el recompilador de shaders.
- **[avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)** (commit 0a43566): la base de este fork; su README original está en [README-VIctory-7900XTX.md](README-VIctory-7900XTX.md).
- **[codec-d/cool_fox](https://github.com/codec-d/cool_fox)** (commit f4b48ad): portados de aquí el arreglo de las caras (vistas d16 por tablas), el control de memoria, el horneado exacto y el salto de pases de trazado de rayos; cada parte lleva su mención en el código.
- **Zettrox/ztrx**: el primer fork para NVIDIA con el que empezamos y donde se hicieron las primeras mediciones.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)**: el fork del que partieron los anteriores, y las personas cuyas pull requests lleva.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)**: arreglos de trazado de rayos, gradientes de cubo, texturas dispersas.
- **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**: la idea de la luz ambiental, los hilos de pipelines y trabajo de romainhedouin.
- **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)**.
- **[myokex/victory-amd](https://github.com/myokex/victory-amd)**: la guarda sobre cada vista de página (con Spexivus, joroyt y tightfall) y las lecturas de memoria del título de Joshua Odom.
- **Geckomacabre** y **cxy0072019-sketch**: la relectura de texturas.
- **[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only): consultado para ver cómo se comporta el mismo título bajo otra capa; no contiene código suyo.
- **[microsoft/DirectXShaderCompiler](https://github.com/microsoft/DirectXShaderCompiler)**: `dxc`, usado para validar y desensamblar shaders traducidos.
- Los cambios de este fork se hicieron con [Claude Code](https://claude.com/claude-code).

## Licencia

GPL-3.0-or-later, como VIctory. Ver [LICENSE](LICENSE).

---

## English summary

A fork of [avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX) (itself built on [Marvisak/VIctory](https://github.com/Marvisak/VIctory)) focused on **NVIDIA GPUs**. **No game files are included.** You need your own copy of the game.

On an RTX 4080 SUPER with 32 GB of RAM, the prologue is playable end to end with animated faces. In-game frame rates are 8-11 fps in real play, and 15-17 fps in the fixed benchmark cutscenes, up from 13.8-14.2. The device is still lost after 10-15 minutes on 32 GB machines.

Every change sits behind an off-by-default `VICTORY_*` switch and was measured with A/B runs and matching screenshots. Rejected changes are documented in `nvidia/docs/measurements.md`. One file, `bcpack-tables.bin` (the BCPack format tables), must be copied from upstream VIctory before building. Credits are listed above. GPL-3.0-or-later.
