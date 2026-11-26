# Charter: an Xbox Series title as a native-quality PC port

Resumen en español: el objetivo es que el juego funcione como un lanzamiento
nativo de PC (todo se ve bien, va a la velocidad de consola o más, estable
durante horas, funciona en otros PCs). Antes de cambiar nada se mide y se
demuestra la causa; todo cambio va detrás de un interruptor apagado por
defecto con modo de verificación. Este fichero es la referencia para
cualquier sesión: leerlo al empezar y mantenerlo al día.

Owner: the user (not a programmer; Claude makes the technical decisions and
explains them in plain Spanish). Project folder: the local folder that holds
the user's game dump (never published), `v7900xtx\` and the tools. Code: `ztrx\` (fork of Zettrox/ztrx, itself based on
VIctory by Marvisak and victory-fork by fxceless; GPL-3.0-or-later).

## Goal / definition of done

The game runs like a native PC release (reference: the Switch
recompilations Triforce / NX2navi):

1. Everything renders correctly, ray tracing included (the game uses it).
2. Physics, animation, AI, audio and timing behave exactly as on console.
3. Frame rate at least the console's (30 fps target first): the 1 %-low
   frame time stays within budget (33.3 ms) in gameplay **and** cutscenes.
   Unlocked frame rate later.
4. Stable for hours.
5. Normal PC experience: precompiled shaders (no first-run build wait),
   settings, controller.
6. Works on other PCs, not just this one; no special requirements such as
   Resizable BAR.

## Binding rules

1. Find and prove the root cause before changing anything. No patches that
   hide symptoms. Do not just agree with the user's ideas: check how it
   should properly be done and say so when they are wrong.
2. Never remove or degrade anything the game does to gain speed: no
   skipping draws/physics/effects, no quality cuts behind the user's back.
3. No fake frames and no changes of game speed: every counted frame is fully
   rendered before it is shown (no skipped, repeated, interpolated or
   generated frames); the game clock, physics and animation run in real
   time; audio staying in sync is the check.
4. Every change goes behind an off-by-default switch, with a "verify" mode
   that runs old and new side by side and counts mismatches. It becomes the
   default only when: verify counters are 0, an A/B test shows a gain beyond
   run-to-run noise on the SAME content (cutscene vs cutscene, gameplay vs
   gameplay), and screenshots of both match.
5. Measure first, then fix. Record measurements in `docs/measurements.md`.
6. Anything taken from upstream, forks or other projects: security-review it
   first (build scripts, new dependencies, network, process spawning,
   binaries), read it at a pinned commit, check the license, credit it.
   Never git-clone repositories that may have been taken down; use web pages.
7. No builds while a performance measurement runs; never push or publish;
   ask the user before system/driver changes, installs, spending money,
   using their accounts, deleting their data or saves.

Plus, from experience in this project:
- Claude closes and starts the game itself; it does not ask whether it is
  open.
- Anything turned off for a test is turned back on afterwards.
- The user's HWiNFO logs (`LOGS HWINFO\`, CSV) are part of every
  measurement (`herramientas\analizar.ps1` summarizes the newest one).

## Known state (2026-11-25)

- Runs the prologue at about 2-5 fps in the world (RTX 4080 SUPER,
  Ryzen 9 7900X3D, 31 GB RAM).
- Missing: walls/floors/some eyes (geometry not drawn: the title's
  precompiled-pipeline method 0x1c8 is not implemented; an attempt hung
  the boot and was reverted, notes in `investigacion\notas-0x1c8.md`);
  ray-traced lighting does nothing yet (BVH builder off), so shadowed
  areas are black.
- Rule-2 violations still active in the play launcher, to be removed once
  their root causes are fixed: `VICTORY_SKIP_PIPELINES` skips three
  ray-tracing passes (they light nothing today); `VICTORY_AMBIENT` adds a
  constant light where ray tracing should light. Both are listed here so
  they are not forgotten.
- No git on this PC yet (needed for branches/worktrees): asking the user.

## Milestones

M0 Diagnostics (now): where the time goes.
  a) per-frame breakdown: CPU preparation / GPU execution / CPU-GPU copies /
     waiting (exists in the diagnostics build's frame line; to verify);
  b) "no GPU work" run: CPU-side ceiling (to build);
  c) thread map: per thread, time in game code / our code by function /
     driver / waiting and on what; mark the presenting thread (to build);
  d) GPU time per pass and GPU busy %, PCIe vs VRAM reads (GPU timing
     exists: `herramientas\Medir GPU.bat`; busy % exists in the frame
     line; PCIe check to build);
  e) memory: RAM commit, VRAM use, VRAM spilled to system RAM (Windows
     GPU counters + HWiNFO).
  Plus the test workflow: unattended runner with a fixed benchmark save,
  A/B with medians, screenshot comparison with a noise floor, crash report
  with symbols.
M1 Root causes written down in plain language, with numbers.
M2 Memory model as working projects do it (write-watch uploads into VRAM
   copies, copy back only what the game needs at its own sync points,
   asynchronous submission with a fence each) if M0 shows the sync layer
   dominates.
M3 Correct rendering: precompiled pipelines (0x1c8), ray tracing, textures.
M4 30 fps with good 1 % lows in gameplay and cutscenes.
M5 PC experience: precompiled shader cache shipped, settings, controller.
M6 Other PCs: test on different hardware, no special requirements.

## Where things are

- Measurements: `docs/measurements.md` (newest first).
- Test runner: `herramientas\medir.ps1` (see its header).
- Benchmark save (copy, never modified): `investigacion\partida-de-prueba\`.
