# Road to 40 fps, no visual defects, no crashes (2026-11-26)

Written after one night of measurements; every number below is in `measurements.md`. The base is `v7900xtx\` (avatarmanz 0a43566 plus local switches). The play launcher is `jugar-relay.bat`.

## Where we stand

| | value |
|---|---|
| frame rate | about 12 fps sustained (release, 15-17 min runs); 4.4 at the start of the night |
| frame | about 80 ms: our submitting thread 35-40 ms preparing plus 20-25 copying back; the card 89-94 % busy |
| memory | commit about 33 GB; the PC's other programs about 33 GB; the crashes were commit exhaustion |
| picture | same as the base; the base has blocky defects (bottom band, staircases on edges) |

40 fps is 25 ms a frame: **both** the card's ~80 ms and our CPU's ~60 ms must fall about 3x.

## 1. Card time: data the shaders read must be in VRAM (proven lever)

- Proven: title buffers in VRAM give +34-40 %; windows in VRAM +30 % while there is room. The heaviest passes read placed buffer views in windows over PCIe (`cb6adcc6da2613ff`: 7.5 ms for a 2560x1440 pass).
- Limit: VRAM is full (15 of 16 GB). Host textures are 9+ GB (6 GB the title fills, 3.3 GB targets), card copies of buffers up to 3 GB, windows up to 4 GB.
- Work, in order:
  1. A VRAM census by owner (textures by kind, levels, how long idle, held by which slots).
  2. Textures pinned only by stale descriptor slots: free them, and make the slot null-safe or remake it lazily (the same pinning keeps windows alive, `shadow.rs` `let_go_idle`).
  3. Copies' CPU sides (`Card::staging`) are full duplicates. For read-only copies, upload written pages straight from title memory and drop the staging (saves commit, not VRAM).
- Verify: card ms per frame (per-pipeline timing); still-cell captures against the base; 15-min runs.

## 2. Card time: per-command overhead

- About 8,000 commands a frame at about 10 µs each. Barriers are not it (measured). Clamp batching changed little.
- To measure next: what each title command costs us on the card (root constants, `SetDescriptorHeaps`, state transitions, clamps) with a GPU profiler capture of one frame. Nsight Graphics needs the user's OK to install.

## 3. CPU time: our submitting thread (35-40 ms preparing + 20-25 ms copy-back)

- Refreshes of copies: about 12-16 ms. Copy-back: about 20-25 ms. Descriptor record mirroring and the heap pass: several ms.
- Lazy copy-back: copy back a page only when the title's CPU touches it (guard pages; the guard machinery exists, `watch.rs`). Most shader-written data is read only by later shaders.

## 4. Visual defects: the title's ray tracing on NVIDIA

- Proven: 389 ray-tracing builder stages are dropped a frame, and four pipelines are refused by the driver. 43 programs keep wave64 because of LDS accessed inside lane-divergent branches (`VICTORY_WAVE_WHY=1`).
- Fix: **folded waves** in `victory-shader` (each host lane runs console lanes i and i+32, instruction by instruction). Then `VICTORY_BVH_BUILDER=1` and the screen-probe tracing.
- Expected: the blocky staircases and the bottom band (screen-probe GI without rays), probably. Prove it by comparing captures before and after.

## 5. Crashes: commit

- Done: `VICTORY_COMMIT_AWARE=1` (-1.4 GB). No crash in four 15-17 min runs, but the crash never reproduced with the relay setup either. Not proven fixed.
- The user's side: SignalRGB 6.3 GB; the system-managed page file grows slower than allocations (limit 49 GB now, about 73 GB at the crashes). A fixed larger page file is the user's decision.
- Code side: items 1.2 and 1.3 above lower commit too (on NVIDIA every VRAM byte is also commit).

## Rules (CHARTER.md)

Every change behind an off-by-default switch, A/B against the base on the same content, still-cell captures that match, a long run, then the launcher. Never two `medir.ps1` at once.
