# Measurements (newest first)

How to measure: `herramientas\medir.ps1` (unattended; fresh copy of the
benchmark save each run; results in `registros\mediciones\<time>-<variant>\`).
Switches for the M0 diagnostics (diagnostics build):

- `VICTORY_NO_GPU_WORK=1`: every list recorded, none executed: CPU ceiling.
- `VICTORY_THREAD_MAP=<file>` (+ `VICTORY_THREAD_MAP_MS`, default 4): per
  thread, % in title code / our code by function / driver / system / waiting
  and on what; rewritten every 10 s.
- `VICTORY_GPU_TIMING=1`: GPU time per pipeline (`herramientas\Medir GPU.bat`).
- HWiNFO CSV in `LOGS HWINFO\`: GPU core / memory controller / PCIe bus
  load, VRAM dedicated and dynamic (spilled to system RAM), presented frame
  times with 1 % lows (when HWiNFO is logging).

Machine: RTX 4080 SUPER 16 GB (PCIe 4.0 x16), Ryzen 9 7900X3D, 31 GB RAM,
Windows 11. Content: prologue from the benchmark save (cutscene, then the
cell), play settings of `jugar.bat`.

## 2026-11-26 08:58 — user screenshots of the merge test (prison canteen, 15 fps, about 10,400 draws), mapped to fixes

| defect | likely fix |
|---|---|
| eyes glowing white | COOL's guard-aware descriptor tracing (victory-shader resource.rs): "black squares and corrupted blending in ptfx_PS_Transmission, eyes and alpha shaders", 96 of 111 compute pipelines recovered on RTX. To port next |
| a huge white-pink quad over the room | likely the same broken transmission/particle blending |
| a milky haze indoors | COOL's launcher sets `VICTORY_AMBIENT_AIR=1.5` ("clears milky indoor haze"). OURS has the switch: test it, no build needed |
| faces dark and without expression | the d16 table views fix, being ported (`VICTORY_D16_TABLE_KINDS`) |

## 2026-11-26 08:55 — `VICTORY_INDIRECT_MERGE=1` (merging indirect executions), first game run

- Diagnostics build, launcher setup: 15.1 fps, no device removal.
- **It merges 133 of about 9,400 executions a frame (1.4 %).** Not merged:
  - about 4,700 because the root words differ in more than 3 words (the tail of a 32-byte record holds 3);
  - about 4,550 because something was recorded between them (view or table sets).
- No gain. Next version:
  - copy the records into a scratch buffer with a wider stride that holds every differing root word;
  - find what is recorded between them and see whether it can be part of the record.

## 2026-11-26 08:22-08:32 — the user playing with `jugar-relay.bat`: crash, stutters, defects

- **Crash at 08:31:50, about 9 min in: commit exhaustion again.**
  - HWiNFO: 365 MB of commit available at 08:31:46, 77.6 GB committed in all.
  - The game went from 33 to **36 GB** in real play (moving, streaming), more than the still-cell tests.
  - VRAM was full at 15.3 GB and spilled to system memory more and more (5.5 -> 8.4 GB).
  - SignalRGB had grown to 7.7 GB (6.3 the night before).
- **Real-play frame rate** (`vigilar.ps1`): median 11.9, p10 3.5, minimum 1.6, maximum 22.2. Up to 11,000 draws a frame. Heavier than the cell.
- **Stutters, root found:** the slow frames are the relay **settling** (waiting for every flight) for "title memory read ... **by a fill of upload memory**".
  - 0.2-1.0 settles a frame, waiting 63-309 ms each.
  - The title fills upload memory from a range in-flight shaders may write, so the relay must wait for the card to finish everything.
  - Next: find that range, and whether the flights' declared writes really cover it (coarse declared ranges make false conflicts).
  - Stutters do **not** match pipeline creation (nearly all made in the first 2 min).
- **Defects the user saw** (screenshots, interior scenes):
  - white blown-out glows on characters;
  - blocky staircases on walls and edges;
  - a very strong blur.
  - Most likely the screen-probe GI and reflections without correct ray tracing.
- **Faces do not animate when talking.** The user hears the voices, so the Opus decoder (`apu.rs`) works. The audio DSP (`dsp.rs`) returns silence, which only means reverb is dry. Bodies animate.
  - Suspects: (1) facial compute passes (blend shapes) not run, or their output not reaching where it is read; (2) facial animation data streamed late.
  - Next: capture the ops of a dialogue frame.
- **Stutter mitigation available:** `VICTORY_FILL_TITLE=1` (off by default, a heuristic with a documented risk). The fork's notes say the title keeps a constants ring in a 174 MB heap that is declared written whole, because a root view has no size. The root fix is precise write ranges.

## 2026-11-26 08:15 — card time per pipeline with the launcher setup (folded waves, data in VRAM)

Per-command GPU timing (diagnostics, sync): title commands **46.7 ms a frame** (96 ms before VRAM placement and folding).

| kind | time a frame | commands | each |
|---|---|---|---|
| indirect | 29.6 ms | 4,794 | 6.2 µs |
| dispatch | 10.2 ms | 3,591 | 2.8 µs |
| mesh | 2.2 ms | 390 | — |
| alias copies | 1.5 ms | — | — |
| texture uploads | 1.2 ms | — | — |

- The former heavy passes (f22a76…, cb6adcc…) are gone from the top: they were PCIe-bound.
- No single pipeline now costs more than 1.5 ms.
- **The largest item is a fixed cost per indirect execution** (one record per `ExecuteIndirect`).
- Next: merge consecutive indirect executions of one pipeline whose records lie at a fixed stride into one `ExecuteIndirect` of many records, with per-record root constants in the command signature.

## 2026-11-26 08:00-08:10 — phase 3, and the ray-tracing builder running on NVIDIA for the first time

- Phase 3: when the two-host-wave split refuses a first-lane read where not every lane runs (an NVIDIA-only refusal), folding is tried (`fold_wanted`). Crate tests: 290 pass. The 242 earlier lowerings are byte-identical.
- With `VICTORY_BVH_BUILDER=1` (diagnostics, launcher setup): **no "stays off" warning; the builder runs; no device removal.**
  - 7.7 fps, 130 ms a frame.
  - 167 draws a frame "being made" (pipelines still compiling in that run).
  - **The picture is worse**: the interior almost black, the outdoor view grainy and reddish, the yard's prisoners missing.
  - **Rejected for play; the launcher keeps rays off.**
- Next for the picture with rays: check the builder's output against the reference (`crates/victory-shader/src/bvh.rs`), wait until all pipelines are made, then capture again.

## 2026-11-26 07:45-08:00 — folded waves, phase 2 (reductions, waterfalls, big groups)

- In the game (diagnostics, launcher setup): **0 refused pipelines** (6 at the start of the night); no device removal; 16.6 fps.
- `VICTORY_BVH_BUILDER=1` still leaves the builder off: **3 of its 53 programs do not translate on any host**: 39321a95223001ed and 77360df21e12ea43 (at 0x23c), 9fc111d3be79364f (at 0x258). The error is "a first-lane read where not every lane runs is not supported".
- About 340 builder stages a frame stay dropped until then.
- Phase 3, a first-lane read under partial EXEC, is in progress.

## 2026-11-26 07:00-07:45 — folded waves, phase 1 (`VICTORY_FOLDED_WAVES=1`): the picture's root cause confirmed

Implementation: see `DESIGN-folded-waves.md`. Off by default, byte-identical DXIL when off (242 lowerings compared), 284 crate tests pass, 6 new fold tests against the console reference.

**In the game** (diagnostics, relay-launcher setup):
- **6 programs folded**; refused pipelines **6 -> 3**. Now made: `2cc4c197ee29e291` (the full-screen pass dropped every frame), `369cbe906ea72764`, `02384a60fda6f2d0`. Still refused: 2da4beb386509b77, 5dc3b25986622949, 6f225b641c5b0708.
- No device removal; 14.5 fps (diagnostics).
- 98 programs still keep wave64. The remaining reasons are the same LDS-in-branch plus mask/`v_mbcnt`/`v_readlane`; folding refuses wave reductions and waterfalls for now. Most are ray-tracing builder stages, still off.

**The decisive picture** (release, plus `VICTORY_TEXTURE_POOL=0`, which turned the interior black without folding):
- **The cell interior is drawn**: walls, photos, the music paper, the papers at the bottom right.
- **The bottom band of garbage is gone.**
- A cutscene frame is clean: no blocky staircases on the door and wall; the face is right.
- 16.8 fps (release) against 12 sustained before.
- So the interior and the band lived on stale memory because a full-screen pass NVIDIA refused never ran.
- Lighting is darker than in the old "base" captures, whose brightness came from a stale early frame. To check against reference footage when the user can.

**15-min stability run** (release, launcher setup plus `FOLDED_WAVES=1;TEXTURE_POOL=0`):
- **17.3 fps median**; 57.8 ms a frame; card 85 % busy;
- no device removal; commit at most 31.3 GB (was about 33.5).

Added to `jugar-relay.bat`. The CPU thread is the limit again: 41.8 ms preparing plus 23 ms copy-back.

## 2026-11-26 06:30-06:50 — the texture pool: fragmentation, and a decisive picture

- **VRAM census at the end of a 17-min run** (diagnostics):
  - **texture blocks hold 4,352 MB, of which 2,563 MB are free**: fragmented, no block empty enough to give back;
  - the card is over budget (14,270 MB in use against 13,714);
  - host textures 4.6 GB alive (2.8 GB targets, 1.8 GB the title fills).
- **`VICTORY_TEXTURE_POOL=0`** (each texture its own allocation), launcher setup:
  - **17.1 fps** (diagnostics, 7 min) and 16.8 (release); commit 31.4 GB (-2.3); VRAM in system memory 5.0 GB (-2.4). Our CPU thread is now the limit (42.7 ms preparing, card wait 1.7 ms).
  - **But the picture breaks: the whole cell interior is BLACK** (walls, papers, bunk). Only the outdoor view through the window and the character are drawn. Rejected.
- **What that proves.** The interior outside the window's rectangle is **not drawn each frame** in our translation. In every other setup it shows only because pooled texture memory keeps old pixels; fresh allocations are zero, hence black. The bottom band is that same stale memory where nothing is redrawn.
- **New first question**: why the interior's draws (walls, floor, bunk) are missing each frame. The G-buffer pass draws them under the window rectangle only.
- **Candidates:**
  - the four compute pipelines NVIDIA refuses (wave64 with LDS in divergent branches): they may be the title's GPU culling or visibility that emits the interior's draws;
  - the 389 ray-tracing builder stages dropped a frame.
  - Next: name what the four refused programs write, and which draws read it.
- **Ops of frame 2000** ("DROPPED refused"):
  - `2cc4c197ee29e291` is a **full-screen compute pass, 160x90 groups (2560x1440 in 16x16 tiles)**, dropped every frame, among the passes that read the G-buffer: lighting or composition, by all signs.
  - `369cbe906ea72764` and `02384a60fda6f2d0` are dropped too (one dispatch each).
  - A full-screen pass that never runs explains whole regions living on stale pixels.
  - **This makes folded waves (`ROADMAP-40FPS.md` item 4) the first item: they decide the picture, and with it which memory savings can be used.**

## 2026-11-26 05:40-06:30 — windows in card memory the CPU maps (`VICTORY_WINDOWS_BAR_MB=4096`)

- **The two-sided windows** (`VICTORY_CARD_WINDOWS_MB`) assume no shader writes a window, and they corrupt texture reads. The one-sided BAR windows cannot diverge: a shader's write stays where later readers read it.
- **Short run** (release, relay-launcher setup plus the switch): **15.8 fps**, 4,969 draws, commit 31.8 GB. The cell is the same as the base (papers clean; the old bottom band remains).
- **Long run** (15 min, release): **no device removal**, but **median 12.0 fps**, commit 33.7 GB, VRAM 15.0 GB of about 15.2.
  - The gain fades as the card fills with textures: windows go to the card only while a fifth of its budget is free (`window_mapped_for`).
  - So the card's memory, mostly host textures (9+ GB), now limits speed too.
- **Method note.** Frames with the same number are not the same moment in different setups: the title paces itself on its own clock, so at a higher frame rate frame N is later in a cutscene. Picture comparisons must use the still cell scene.

## 2026-11-26 05:30 — the heaviest card passes read windows over PCIe

The four heaviest pipelines (21 ms a frame together) read plain tables of title buffers and **placed buffer views in title memory**, not memory by address (ops of frame 2000). For example, `cb6adcc6da2613ff` is a full-screen pass of 57,600 groups at 2560x1440: 7.5 ms, where this card should need well under 1 ms.

Their placed views lie in windows outside buffers, which stay in the PC's memory and are read over PCIe. This is the +34 % that windows in VRAM gave (11.4 against 8.5 fps).

Next for speed: root-cause why windows in VRAM corrupt textures the title picks by index (a stale card side), then put windows in VRAM.

## 2026-11-26 05:00-05:30 — why ray tracing cannot run on NVIDIA yet (`VICTORY_WAVE_WHY=1`, empty cache)

The programs that keep 64-lane waves, and so are refused by NVIDIA's driver (32 lanes at most), by reason (`registros\mediciones\*-wave-why2\log.txt`):

| programs | group | reasons |
|---|---|---|
| 19 | 64 | LDS in a group over 32; an LDS read and write in one lane-branch region |
| 10 | 128 | the same, plus mask as data, `v_mbcnt`, `v_readlane` |
| 9 | 64 | the same, plus mask as data, `v_mbcnt` |
| 5 | 64 | the same, plus `v_readlane` |

- **The blocker** is LDS accessed inside lane-divergent branches. The translator's wave64-on-wave32 split (two host waves per console wave, exchanging through LDS and synchronised by group barriers) cannot put a barrier there: a barrier not every thread reaches hangs the group. So it rightly gives up.
- **Root fix proposed: "folded" waves.** Each host lane runs two console lanes (i and i+32), instruction by instruction, both halves before the next instruction.
  - The console wave's lockstep order holds with no barrier.
  - `v_readlane`, `v_mbcnt`, `ds_bpermute` and masks become selects plus `WaveReadLaneAt` / `WaveActiveBallot` inside one 32-lane wave.
  - Exec is two bits per host lane.
  - It doubles the registers of those programs; they are the ray-tracing builder, probe tracing and a few others.
  - This is a deep change to `victory-shader` (lowering of every instruction for two lanes), weeks of work.
- It is the path to the title's ray tracing on NVIDIA, and with it to the screen-probe GI that is probably behind the blocky defects.

## 2026-11-26 04:10-05:00 — commit-aware memory pressure (`VICTORY_COMMIT_AWARE=1`)

- **Root.** Every memory-pressure rule of the layer (idle timeouts of copies and textures, `host::ram_idle_ms`) read free physical memory alone, and the texture pool kept up to 64 empty 64 MB blocks while the card had room. What ran out at both crashes was the PC's **commit**: 477 and 355 MB left, the system-managed page file still growing.
- **The switch:**
  - `available_physical_ram` becomes min(free physical, left to commit);
  - the pool keeps only its least number of empty blocks (2, which the blocks made ahead need) while under 8 GiB is left to commit.
- **Page file.** System-managed, 18 GB now (commit limit 49 GB). During the crashes the limit had grown to about 71-73 GB, which fits allocations outrunning its growth.
- **Long run** (diagnostics build, the relay-launcher setup plus the switch, about 17.5 min of world):
  - **no device removal**; 12.1 fps median; card 89 % busy;
  - commit 33.4 GB, about 1 GB left to commit most of the run;
  - windows steady at 3.4 GB (no surge).
- **A/B without the switch** (same setup and length): no device removal either; 12.0 fps; commit **34.9 GB**, 1.06 GB left to commit.
  - So the crash does not reproduce in 17 min with the relay setup, in either run.
  - The switch saves **1.4 GB of commit at the same frame rate**.
  - Added to `jugar-relay.bat`.

## 2026-11-26 03:40-04:10 — the band of garbage along the bottom (pre-existing, in the base too)

- **Where.** In the title's own presented frame (`VICTORY_CAPTURE`, frame 2048) the band starts at output row about 1920-2000 of 2160. The title renders at **2560x1440** (dynamic resolution) and upscales, so that is internal row about 1280-1334.
- **What is affected.** Only the background (walls, floor) is garbage there. The character in front is drawn right.
- **Who draws there.** Ops of frame 2000 (`capturas\frames-franja3\frame-2000-ops.txt`):
  - Nearly the whole G-buffer pass (about 1,500 draws in 10 lists, mostly mesh indirect) and about 450 depth-prepass draws are drawn under the title's scissor **[549 0 1754 1334]**, the cell window's rectangle.
  - Each list begins with a few full-target draws, then sets that rectangle for the rest.
  - The title sets **one** rectangle and one viewport (0 ops with more), so `SV_ViewportArrayIndex` is not it. The translator has no viewport index at all.
- **Experiment.** `VICTORY_SCISSOR_TEST=full` (every rectangle widened, not console-exact) makes the band show real walls, frame and papers. A small blocky patch then appears just below the window, where outdoor geometry leaks out of its rectangle. So the rectangle is the title's intent for those draws.
- **Reading, to be proven.** The title redraws only the portal region and keeps what lies outside it from earlier frames. Our host G-buffer does not hold, below row 1334, what the console's would.
  - The title also copies the G-buffer targets each frame to history textures (`copy resource 0x..dbd0 to 0x..e110`, ops 5212 and 5216).
  - Main suspect: our host targets refilled from title memory (as textures the title fills) where the card's writes never went. The garbage is blocky, like detiled stale bytes.
  - Next: log every upload or refresh into the G-buffer's host textures over a few frames, and what those rows held when the scene began.
- **Ruled out since:**
  - Render targets are never refilled from title memory (`resource.rs` `fills` excludes targets) [code].
  - Alias copies go into view textures, never into the G-buffer [ops].
  - The G-buffer is not re-created between frames: same ids in frames 1990 and 2000 [ops].
- **New reading, the most likely root of the visual defects.** Frames from the start of the cell scene (`capturas\frames-inicio\frame-1719.png`, camera moving) show staircases of blocks along geometry edges (left wall, door frame) that move with the camera. That is the look of the title's screen-probe global illumination when its rays return garbage.
  - Rays are off here: 389 ray-tracing structure builder stages are dropped a frame, and four compute pipelines are refused by NVIDIA's driver. They ask for wave64 with cross-half lane operations; the translator only splits those into wave32 when they do not cross halves.
  - The AMD build reports the same: without rays the probes' output is garbage, and a fill light (`VICTORY_AMBIENT`) stands in.
  - Making the defects go at the root means making the title's ray tracing run on NVIDIA:
    1. wave64 programs emulated on wave32 hardware (cross-lane operations through group-shared memory);
    2. then the BVH builder (`VICTORY_BVH_BUILDER`) and the probe tracing.
  - This is the largest piece of work left.

## 2026-11-26 03:00-03:35 — where the card's time goes with the relay, and the best verified play setup

Per-command GPU timing (diagnostics build, sync), title commands **96 ms a frame**:

| kind | time a frame | commands | each |
|---|---|---|---|
| indirect | 48.4 ms | 4,545 | 10.7 µs |
| dispatch | 41.5 ms | 3,556 | 11.7 µs |

The heaviest pipelines: compute f22a76fcb967ee59 9.6 ms, cb6adcc6da2613ff 7.5 ms, 5cf00dc39042edaf 4.8 ms, 14264103296aa43a 3.7 ms.

The rest is thousands of tiny commands at a near-fixed 9-14 µs.

| relay fixed (`RELAY=2;INDIRECT_BATCH=1;SLOT_CHUNKS=512;EARLY_SLOTS=1`) plus | build | fps | draws | card busy | commit | picture vs base |
|---|---|---|---|---|---|---|
| nothing | diag | 8.0 | 3,864 | 90 % | — | **same** |
| `BARRIER_TEST=both` (timing only, unsafe) | diag | 7.3 | 4,981 | 91 % | 33.1 GB | — |
| `CARD_BUFFERS_MIN_MB=1;_MB=2048` | diag | 8.5 | 4,866 | 91 % | 33.1 GB | — |
| `CARD_BUFFERS_MIN_KB=64;_MB=3072;CARD_WINDOWS_MB=4096` | diag | 11.4 | 4,850 | 86 % | 35.5 GB | — |
| same | release | 12.4 / 10.9 | 4,477 / 5,006 | 79 % | 32.4 GB | **BROKEN**: wall papers turn to black-and-white noise |
| `CARD_BUFFERS_MIN_KB=64;_MB=3072` (no windows) | release | **11.9** | 4,963 | 87 % | 33.4 GB | **same** |

- Our barriers are not the cost: removing them gains nothing.
- **The shaders reading title data over PCIe are the cost**: every title buffer in VRAM gives +34-40 %.
- Windows in VRAM break textures the title picks by index: a stale or wrong window copy. Rejected; to be root-caused.
- The defects in every capture, the base included, are pre-existing: a band of blocky garbage along the bottom edge, and blocky patches on some wall textures. They are not from these changes.
- Best verified play setup: `jugar-relay.bat` at **11.9 fps against 4.4** (2.7x). Commit is about 33 GB, as high as before the crashes, so the PC's other programs (about 33 GB) still decide whether it crashes.

## 2026-11-26 02:25-02:55 — the relay's missing draws: root cause and fix (fork, diagnostics build)

- **The relay doubles the frame rate**: 9.6 fps against 4.4, the card busy 54 %. CPU and card overlap instead of taking turns.
- **But it lost 1,500-2,800 draws a frame.** The new drop labels (`draw.rs` `fail`) name the cause: "prepare failed: a table found no free dynamic slots", all of them.
- **The ring is fragmented, not full.** The new counters say the ring refused about 2,100 takes a frame while **6,000 to 100,000 of its 262,144 slots were free**. Tables are up to 258 slots, from six recording threads interleaved, and lists land at different times.
- **Fix 1, `VICTORY_SLOT_CHUNKS=512`** (`draw.rs` `State::take_dynamic`): a list takes runs of 512 and cuts its tables from them.
  - At refusals, 0-4,000 slots are free now: the fragmentation is gone.
  - But the ring really fills: flights hold their slots about six frames, until landing.
- **Fix 2, `VICTORY_EARLY_SLOTS=1`** (`host.rs` `relay_worker`): a flight's slots go back as soon as its fence passes, before the copy-back and the reset (`State::slots_done`; the copies its root views name stay until landing).

| `VICTORY_RELAY=2;VICTORY_INDIRECT_BATCH=1` plus | fps | ms | refused tables a frame | slot drops a frame | card busy |
|---|---|---|---|---|---|
| nothing | 9.6 | 104 | ~2,100 | ~2,800 | 54 % |
| `SLOT_CHUNKS=512` | 12.3 (less work drawn) | 82 | ~10,200 | ~230 | 68 % |
| `SLOT_CHUNKS=512;EARLY_SLOTS=1` | **8.0** | 124 | **0** | **0** | **90 %** |
| relay off (base) | 4.4 | 225 | — | 0 | 50 % |

With both fixes the relay draws everything the base draws, at +82 %. The card is now the limit.

Still dropped, the same as the base: 389 a frame of the ray-tracing structure builder (rays off), and 1 a frame each of the four refused compute pipelines.

To do before any default change: matching screenshots against the base.

## 2026-11-26 02:00-02:20 — A/B on the fork's switches, and a correction

CORRECTION: the ~435 dropped draws a frame noted above are **"dropped without a host pipeline"**, not dropped for want of dynamic descriptor slots (the frame line's first count; its indirect drops are 0 in the median). They come from:
- the six compute pipelines the driver refuses (0x80070057);
- the pipeline-creation methods at device slots 0x1c8 and 0x218 that are not implemented ("the title goes without this pipeline").

The slot ring does reach 0 free at peaks, so a table is refused now and then.

Same benchmark scene, diagnostics build, window 240-330 s, medians:

| variant | fps | ms | preparing | waiting for card | copy-back | card busy |
|---|---|---|---|---|---|---|
| base (`mapa-memoria`) | 4.4 | 225 | 56 | 103 | 53 | 50 % |
| `VICTORY_INPLACE=2` | **2.4** | 418 | 48 | **316** | 46 | 76 % |
| `VICTORY_INDIRECT_BATCH=1` | 4.6 | 218 | 56 | 89 | 64 | 43 % |

- **In place is slower on this card.** The card reads title memory opened as a heap (cross-adapter, shared) far slower than the fork's copies. It saves 2 GB of commit (25.4 vs 27.5 GB). Rejected for speed, measured.
- Batching indirect clamps: within the noise. **The card is not the limit: it waits about 120 ms a frame behind our submitting thread.**
- **On NVIDIA every byte in the card's memory is also charged as process commit** (`heapprobe`): 4 x 1 GiB DEFAULT buffers took the process commit from 220 to 4,324 MB, all of it write-combined regions, given back on release. That is the 13.2 GB of write-combined commit: the backing of the game's ~12 GB of VRAM. VRAM use counts twice against the PC's memory (VRAM and commit).

## 2026-11-26 01:30-02:05 — probes on this card (standalone tools in `herramientas\sondas\`)

- **Tile mappings onto a heap opened from a committed section** (`tileprobe`): the reserved buffer is made (row-major only; 64KB-swizzle refused). `UpdateTileMappings` onto the section's heap removes the device with DXGI_ERROR_INVALID_CALL. The D3D12 runtime itself refuses tiles into a shared/cross-adapter heap, so this holds on any card. The console's page model cannot be had this way. Dead end, measured. (`registros\sonda-tiles-20261126.txt`)
- **Shader-visible view heap** (`heapprobe`): resource binding tier 3, but the largest heap the driver makes is **exactly 1,000,000**. The title's heap has 1,245,184 slots, so 737,855 title slots plus 262,144 dynamic is all there is room for. It cannot be enlarged.
- **CPU memory types** (`heapprobe`):

  | buffer | protection | CPU read | CPU write |
  |---|---|---|---|
  | custom WRITE_BACK L0 (the runtime's `shared_buffer`) | write-back | 37 GB/s | 32 GB/s |
  | UPLOAD / custom WRITE_COMBINE | write-combined | **0.1 GB/s** | 31 GB/s |
  | plain memory | — | 36 GB/s | 31 GB/s |

  The shared copies are fine. Any CPU read of an UPLOAD buffer would be 370x slower than plain memory.
- **Where the game's commit is** (`memmap`, outside the process, at 5 and 8 min):

  | | commit | in memory |
  |---|---|---|
  | host private, write-combined | **13,200 MB** | 1,072 MB |
  | host private, read-write | 9,900 MB | 7,950 MB |
  | the title's private memory | 4,760 MB | 1,240 MB |

  The title's page-pool section (6,236 MB) is mapped on the host side too.
  - The write-combined block is mostly 16-256 MB regions, many of them 64 MB and never in memory: committed but unused.
  - `VICTORY_LIST_POOL=0` leaves it the same (12,951 MB): it is not the command allocators of idle lists. Owner still to find.
- **The PC's other programs hold about 33 GB of commit with the game closed** (SignalRGB 6.3 GB, Claude 4.4, Discord 1.6, Brave 1.1, ...).
- **HWiNFO** (`LOGS HWINFO\log.CSV`) confirms both crashes independently: system commit available fell to 594 MB and 355 MB, with physical RAM under 1 GB free. 0 PCIe errors.
- `CS_ScreenProbes_ActivateRays` (39f0e9aeb156a61c), which never finishes compiling on AMD RDNA 4, makes its host pipeline in about 4 ms on this card.
- A heavy moment of the benchmark scene: 10,096 draws a frame, 2.7 fps, 490 dropped without a host pipeline and 94 indirect.
  - Our submitting thread refreshes 232 MB a frame (63.7 ms) and copies back 52 MB (52.5 ms).
  - The card sat idle 158 ms of the frame behind our submitting thread.

## 2026-11-26 01:05-01:17 — device removal reproduced, diagnostics build + DRED light (`registros\mediciones\20261126-010536-cierre-dred`)

Unattended, test save, standing in the cell: 4.1 fps (245 ms), the same as the user's play session. The device was removed again after about 12 min of world.
- DRED breadcrumbs empty and no fault address: no command of ours was part-way when it went.
- The process commit and the layer's own memory line at the moment before (copystat "memory:"): **31,830 MB private; the PC had 648 MB free and 477 MB left to commit.** The system commit limit is 49 GB (31 GB RAM + 18 GB page file).
- In the first crash the commit was also about 32 GB when it went.
- The card's budget changed 2-3 times a second in the last minutes; the working set was trimmed from 20 to 10-12 GB.

Conclusion, strongly supported but not yet proven by a fix: **system commit exhaustion.** The driver cannot allocate, and the device goes.

What grew between minute 1 and minute 12 (copystat memory lines):

| | minute 1 | minute 12 |
|---|---|---|
| host copies of title memory | 178 MB | 7,285 MB |
| of those, 4 MB-grid "windows outside buffers" | 4 MB | 6,212 MB |
| windows shown by descriptor slots | — | 1,463 windows, 6,172 MB |
| windows asked for without a length | — | 1,125, 4,500 MB |
| host textures | 623, 908 MB | 71,361, 9,355 MB |
| texture pool blocks | 1,280 MB | 7,040 MB |
| shared buffers made so far | 3, 179 MB | 18,142, 18,634 MB |
| GPU memory in system RAM | 0.8 GB | 9.1 GB |

Next: why windows held by slots and host textures are never let go while the scene stays the same.

Dynamic descriptor slots (the new DYNAMIC_STATS counters), relay and batching off:
- 136,000-147,000 taken a frame from a ring of 262,144.
- The fewest left free after a take reaches **0**.
- So the ring runs out with no relay at all: that is the 435 dropped draws a frame. Two frames' lists alive at once need more than 262,144. The title also asks 1,245,184 views against NVIDIA's cap of 1,000,000.

## 2026-11-26 00:40-00:50 — user playing, 7900XTX fork release (`registros\vigilancia\20261126-004006`)

`herramientas\vigilar.ps1`, 125 samples every 5 s, the user playing the prologue:
- fps median 4.1, worst 5 % 1.4; frame 245 ms.
- Per frame: preparing 59 ms, waiting for the card 119 ms, copy-back 55 ms.
- About 5,250 draws a frame, **435 dropped a frame with relay and batching OFF**. The descriptor slots are therefore not exhausted only through the relay; the unbuilt DYNAMIC_STATS counters will tell whether slots run out or the runs fragment.
- GPU 3D 46 %.
- VRAM 10.5 -> 12.9 GB, GPU memory in system RAM 6.4 -> 8.9 GB.
- Commit 26.6 -> **32.3 GB** in 10 min.

Ended at 10 min with a device removal: reason 0x887A0004 (UNSUPPORTED), no breadcrumbs (DRED off in release).
- At that moment the submitting thread was waiting 1 ms for a 22-list submission.
- The pipeline library is ruled out: no call running, 0 of 59,953 pages of its mapping read as zeros.
- No TDR or nvlddmkm event in the Windows System log.
- Being reproduced with the diagnostics build and `VICTORY_D3D12_DRED=light`.

Same day: the game hung at a loading screen. Cause, PROVEN: AppData redirection for programs started from the Claude app (MSIX).
- The save folder existed in both the real and the package copy.
- `xgamesave.rs` `current()` removing an old version that existed in both failed with os error 4395, and the read failed.
- Fixed by moving data and cache to `datos\` in the project.

Exchange with an AMD build (Belobug-based bundle, security-reviewed: no Cargo, process, network or registry changes):
- Their DualSense NUL fix applies to our `dualsense.rs` too (out-of-bounds read in CreateFileW). Ported to both trees.
- `XMemGetWorkingSetStatistics` was never called by the title in our 10-minute session.
- Our bundle and report are in `intercambio\`.

## 2026-11-25 23:40 — avatarmanz/VIctory-7900XTX on this PC (`v7900xtx\`, pinned 0a43566)

Security review (rule 6): build.rs files only hash sources; no network
code; processes: victory.exe re-running itself (warm, audio capture),
optional dxc.exe for its own HLSL; one dependency changed (zlib-rs,
crates.io, Zlib licence); GPL-3.0-or-later. Local change: the same
`VICTORY_PRESS_FILE` auto-press of A, for the runner.

Its diagnostics build, its own default settings (its scripts\play.ps1
without -Safe), same save, same window (after a warm-up run that built
its shaders/pipelines):
| | ztrx diag (base) | ztrx release + buffers in VRAM | v7900xtx diag |
|---|---|---|---|
| fps | 3.2-3.6 | 3.8-4.8 | **8.7** (115 ms) |
| preparing (CPU) | ~130 ms | ~90 ms | 45 ms |
| waiting for the card | ~100 ms | ~75 ms | 10 ms |
| copy-back | ~220 ms | ~150 ms | 18 ms |
| GPU 3D engine (Windows) | ~60 % | ~55 % | 88 % |
| draws a frame | ~5,000 | ~5,000 | ~3,900 (to explain) |
| VRAM / GPU memory in system RAM | 10 / 5.3 GB | 10 / 5 GB | 10.9 / 7.5 GB |
Also: ztrx release + buffers + its three switches that exist in ztrx
(TEXTURE_NO_WAIT, JOIN_COPIES, INDIRECT_WINDOW): 4.2 fps, no gain over
buffers alone.

BUT the fork's picture on this NVIDIA card is broken (smeared, blocky,
blown-out; captures in `capturas\comparar-v7900`) and its log shows why:
thousands of indirect commands a frame are DROPPED ("prepare failed":
~2,500 mesh, ~820 dispatch, ~340 draw/indexed a frame), because "a draw
whose descriptor table found no free slots is dropped". Root cause: on
NVIDIA the shader-visible view heap is capped at 1,000,000 slots, so the
fork's dynamic table slots are only 2^18 (it takes 4x that on AMD), and
its own notes say big places ask 27,000-35,000 tables a frame and 2^18
ran out; lists hold their slots until their submissions have run. Its
8.7 fps here is therefore not comparable (less work done). With
`VICTORY_INDIRECT_BATCH=0`: 9.3 fps, mesh drops 2,500 -> 420, dispatch
drops still ~800. ztrx on the same card: 14,434 tables asked a frame,
0 refused.

## 2026-11-25 22:50-23:30 — play build A/B, and where the card's time goes

Play (release) build, same content, A at the start screen pressed by the
runner (`VICTORY_PRESS_FILE`, new):
| variant | fps |
|---|---|
| baseline | 3.2, 3.1, 3.5 |
| title buffers >= 1 MB in VRAM (`VICTORY_CARD_BUFFERS_MIN_MB=1;VICTORY_CARD_BUFFERS_MB=2048`) | 3.8, 4.8 |
-> +20-40 %, beyond the noise, on the play build too.

GPU time per command (`herramientas\tiempos-gpu.ps1`, diagnostics build,
timing on: every list waited for, so fps lower; the card's time is what
counts):
| | baseline | buffers + windows in VRAM |
|---|---|---|
| card time on the title's commands | 158 ms/frame | 128 ms/frame |
| dispatches | 73.5 ms, 3,669 (20.0 us each) | **23.0 ms**, 3,790 (6.1 us each) |
| indirect draws (mesh, one record each) | 78.8 ms, 4,468 (17.6 us each) | 101.7 ms, 4,898 (20.8 us each) |
| direct mesh / draw | 6.1 / 5.0 us each | 13.8 / 4.4 us each |
Root causes found:
1. PROVEN: the title's compute passes were bound by reading title memory
   in system RAM over PCIe (dependent loads): with the data in VRAM their
   time drops 3x (the heaviest pipeline, `compute 4a05640ec16718ad`,
   18.4 ms a frame, leaves the top list).
2. Each indirect draw costs a fixed ~18-21 us whatever the memory: ~4,900
   a frame = ~100 ms, now the largest piece. Per indirect draw ztrx
   (draw.rs `indirect`): refreshes the arguments' copy, runs its own
   compute clamp pass (compute pipeline + 2 barriers + state transitions),
   forgets the graphics state so the draw re-binds pipeline, root
   signature and every root parameter, and sets/resets the scissor around
   the draw. With `VICTORY_INDIRECT_WINDOW=1` (clamp passes 5,000 ->
   2,500 a frame) each indirect draw still costs 20.1 us: the clamp pass
   is NOT the cost. Left: the ExecuteIndirect call itself and what is
   redone around every draw (full re-bind, scissor set/reset). Next
   experiment: keep the bindings across indirect draws.

## 2026-11-25 22:10-22:35 — title buffers' copies in VRAM (first real gain)

Diagnostics build, same content, baselines 3.2 / 3.5 / 3.2 / 3.6 fps.
| variant | fps | ms/frame | copies in VRAM |
|---|---|---|---|
| `VICTORY_CARD_BUFFERS_MIN_MB=1;VICTORY_CARD_BUFFERS_MB=2048` (run 2) | **4.6** | 219 | 97 copies, 941 MB |
| same (run 3) | **4.1** | 244 | 97 copies, 941 MB |
| same + windows in VRAM (`VICTORY_CARD_WINDOWS_MB=4096`) | 3.5 | 288 | 650 copies, 3,221 MB (more ranges sent up a frame: 620 vs 260) |
| baseline (`base-2`) | 3.6 | 277 | 10 copies, 492 MB |
So: every title buffer of 1 MB or more read by the card from VRAM instead
of system RAM over PCIe: ~+20-30 % (preparing 130 -> 94-110 ms, copy-back
220 -> 141-170 ms). Windows in VRAM add uploads that cancel it. Existing
upstream switches, off by default; to confirm on the play build (release,
alternating A/B) and with screenshots before any default change.

Per-command GPU timing still times only ~93 of ~5,000 commands a frame
(with DRED and relay off): the timing covers one submission path only.
Tool fix pending.

## 2026-11-25 21:10-21:40 — thread map, no-GPU ceiling, VRAM placement A/B

Noise: four baseline runs of the same build and content: 3.2, 3.5, 3.2,
3.6 fps (median of ~30 five-second lines each).

Thread map (`...-210934-mapa-hilos-mundo\mapa-hilos.nombres.txt`, 180 s in
the cell; names from `herramientas\simbolizar.ps1`):
- No thread is CPU-bound. Highest: our submitting thread 31 % CPU (half
  of it waiting: condvar 32 %, contended mutex 10 %); the title's main
  thread 27 % (69 % waiting in its own sync code); six title worker
  threads that record lists ~12 % each (76 % waiting at one title
  address). Over the process: 72 thread-s in title code, 74 in ours,
  36 driver, 357 "system" (memcpy from vcruntime, page faults, futexes),
  13,600 waiting.
- So the frame is latency-bound, not throughput-bound: threads wait on
  each other and on the card.

"No GPU work" ceiling: not measurable in this design. Cut from the start,
the title never leaves the loading screen; cut once the world is loaded,
our own layer stalls (0.2 fps, 2.8 s a frame refreshing textures) because
it depends on the card's copies and fetches. CPU and GPU work are chained,
not overlapped.

GPU timing run (`...-211907-tiempo-gpu`, each submission waited for, so
fps lower: 2.3): 42 submissions a frame; waiting for the card 205 ms a
frame, of it 7 submissions take ~150 ms (6.2 of 8-32 ms = 105 ms, one of
45 ms).

Placement A/B (cuts PCIe reads of copies kept in system RAM):
| variant | fps | card busy | GPU 3D (Windows) |
|---|---|---|---|
| windows of title memory in VRAM (`VICTORY_CARD_WINDOWS_MB=4096`) | 3.9 | 67 % | 57 % |
| title buffers >= 1 MB in VRAM, 2 GB (`VICTORY_CARD_BUFFERS_MIN_MB=1`, `_MB=2048`) | 3.4 | 67 % | 56 % |
| baselines | 3.2-3.6 | 67-71 % | 56-62 % |
Result: placement is NOT the main cause (windows: at most a small gain at
the edge of the noise; the card's busy share does not move). The card
really has ~180 ms of work a frame. Next: which passes (GPU time per
pipeline, `VICTORY_D3D12_DRED=1` + `VICTORY_GPU_TIMING=1`).

GPU serialization A/B (same content, same build):
| variant | fps | card busy |
|---|---|---|
| no waits for earlier shader writes at all (`VICTORY_BARRIER_TEST=both`, timing only, unsafe) | 3.4 | 72 % |
| indirect records clamped 64 at a time (`VICTORY_INDIRECT_WINDOW=1`) | 3.5 | 69 % |
Result: the ~5,100 bounded indirect commands and ~716 barrier waits a frame
are NOT the cause either. The card's ~190 ms a frame is shader/pass work.
CORRECTION (21:05): `medir.ps1` passed several `-Env` settings as ONE
string when run with `-File` (fixed: separate them with `;`). So the
runs with two or more settings did not measure what they said:
`buffers-vram` (VICTORY_CARD_BUFFERS_MIN_MB got "1,VICTORY_..." and fell
back to 16) and the per-command timing runs (DRED never on: 0 commands
noted). Single-setting runs (windows in VRAM, barrier test, indirect
window, thread map, no-GPU) are valid. Both redone.

Also found: once a frame the submitting thread "settles" (waits until the
card has run everything in flight, ~100 ms) because a title fill of upload
memory reads from a 182 MB title buffer that queued shaders declare as
written (`late_blocked`, host.rs).

## 2026-11-25 21:00 — baseline, diagnostics build (`registros\mediciones\20261125-205250-base`)

Window: 180 s in the cell, starting 60 s after the world appeared. Diagnostics
build (its allocation counter `copystat::alloc` is itself a cost: the play
build is the reference for absolute fps). Second run with the thread map
(`...-205934-mapa-hilos`): 3.5 fps, same within noise.

| | per frame (median of 5 s lines) |
|---|---|
| frame | 3.2 fps, 317 ms (needed: 33 ms) |
| GPU busy (ztrx's fence clock / Windows 3D engine) | 67-71 % / 56-59 % -> ~180-190 ms of GPU work |
| VRAM dedicated / GPU memory in system RAM | 9.4-10 GB / **5.3 GB** |
| process CPU | 777 ms user + 351 ms kernel = ~4.2 cores of 24 |
| present -> first list call of the next frame | 147 ms |
| recording (all title recording threads, our list calls) | 285 ms |
| preparing submissions (copies 55 ms, write watch 29 ms, textures 4-11 ms) | ~120-134 ms |
| submitting thread waiting for the card | 102-132 ms, once per frame: a "settle" (all flights landed) because the title touches upload memory ("title memory read ... a fill of upload memory 1.0") |
| copy-back (relay thread) | 220-240 ms, of it 158-174 ms waiting for the card to fetch pieces of VRAM copies (6 waits a frame) |
| shader-written ranges looked for on the CPU | 370 MB compared, 342 MB snapshotted per frame |
| our GPU passes over VRAM copies | ~160 hash passes + 24 compare passes; 10,775 pieces compared, 434 fetched (28 MB) |
| memory watching | 2,530 watches, 9.2 GB checked (9.1 GB unchanged), 63,000 page faults, 244 guard faults |
| title submissions | 32 per frame; ~5,800 draws |

Where title buffers live: only copies of buffers >= 16 MB, up to 512 MB in all,
are in VRAM (`VICTORY_CARD_BUFFERS_*`; 10 copies, 492 MB); every other copy
and every "window" of title memory (`VICTORY_CARD_WINDOWS_MB`, default 0) is
a CPU-visible buffer in system RAM (`Host::shared_buffer`, custom heap L0)
that the GPU reads over PCIe: the 5.3 GB.

First reading (to be proven, M1): the frame is serialized around once-a-frame
full syncs with the card, and the card itself is busy ~185 ms a frame. Open:
how much of the card's time is the title's passes reading system RAM over
PCIe vs our hash/compare/fetch passes (GPU timing per pass: next), and how
much of the 147 ms present->first-list is the title's own CPU work vs waits
(thread map, next).

A first try of the "no GPU work" ceiling with lists cut from the start never
left the loading screen (13 draws a frame for minutes): the title waits for
GPU results while loading. Redone with the cut starting in the measured
window (`VICTORY_NO_GPU_WORK=<file>`).

## 2026-11-25 — HWiNFO log of the afternoon's runs (before M0 tooling)

From `LOGS HWINFO\log.CSV` (18:10-20:53, several builds and runs, so mixed
content): GPU dedicated memory up to 15.1 GB of 16 GB, and up to 6.4 GB
"D3D dynamic" (GPU memory placed in system RAM). Commit charge up to 66 GB.
GPU core load median 34 %, PCIe bus load median 1 % (max 7 %). To confirm
on one fixed run per variant.

## 2026-11-26 09:20 — study: byte bounds for views without a length (read-only, nothing built)

- **The 174 MB "written whole" range is not a root view.** In all 88 runs under `registros\mediciones`, every 0xae00000-byte declaration says "by shader: a view in a table". It comes from `wide_write(address, len, 0)` in `readable()` (draw.rs ~4495). The title's own table descriptor really spans the whole heap (descriptor/host.rs `buffer_copy` → `unordered_range` from NumElements). Root UAVs would print shader hashes, and none do.
- So the root fix for the stutter is: the translator bounds the bytes each table view really writes, and `readable` declares only that.
  - It is a shader-side interval analysis over the offsets of raw/typed stores, run after `optimise` and carried through `HostShader` and the shader cache.
  - It may be possible: the next run (phase 0, below) shows whether the 174 MB view's offsets are bounded.
- **Memory:** bounds on root views alone free about 0.2–0.6 GB. On the 4 MiB grid a sized ask still takes its whole cell; the savings need `VICTORY_WINDOW_KB` at 256 or 1024. Windows hold 3,436 MB, of which only 2,476 MB were ever copied. Root SRVs are mostly vertex streams indexed by vertex id, so they cannot be bounded statically.
- Plan:
  - **phase 0:** counters only (bounds computed, not applied);
  - **phase 4:** table-view bounds for declared writes, behind `VICTORY_ROOT_BOUNDS=1|check`;
  - `check` validates by flagging any byte that changes outside the bounded range at copy-back.
- No-build test queued: `VICTORY_WINDOW_KB=1024` (commit vs picture).

## 2026-11-26 09:21-09:42 — A/B: d16 table kinds, AMBIENT_AIR, WINDOW_KB (diag; cell window scene)

**Mistake in the setup:** the chain did not pass `VICTORY_RELAY=2;VICTORY_INDIRECT_BATCH=1`, so all four runs had the relay off (about 5.4 fps). The A/B between the runs stands; the fps do not represent play.

| variant | fps | draws | commit | windows | picture |
|---|---|---|---|---|---|
| base (d16 off) | 5.4 | 4,900 | 24.5 GB | 3,760 MB (578 unsized, 2,312 MB) | reference |
| `D16_TABLE_KINDS=1` | 5.5 | 4,940 | 24.6 GB | — | same as base |
| d16 + `AMBIENT_AIR=1.5` | 5.4 | 4,915 | 24.4 GB | — | no visible change in this scene |
| d16 + `WINDOW_KB=1024` | 5.2 | 5,542 | 25.6 GB | 3,027 MB (308 unsized, 1,232 MB) | — |

- The d16 fix costs nothing and changes nothing in this scene: no one speaks here, so faces still need a dialogue scene.
- `WINDOW_KB=1024`: windows -0.7 GB, yet the process commit came out +1 GB in a busier moment (5,542 draws). Not proven; stays off.
- Captures: `capturas\d16off-*`, `d16on-*`, `d16on-air15-*`. The capture script gets the window's DPI wrong (picture in the top-left 57 %); to fix.

## 2026-11-26 09:42-09:52 — faces: `VICTORY_D16_TABLE_KINDS=1` A/B on the opening cutscene (diag, relay setup)

Starting from a copy of the user's save, the game opens with the diner cutscene, the same one each start. Captures: `capturas\caras-*` (on) and `capturas\caras-off-*` (off).
- **On:** faces animate. Mouths open while speaking, a smile, raised brows, and expressions change from shot to shot (caras-3, caras-4). Eyes look normal.
- **Off:** mouths stay closed with a neutral face, and the **eyes glow white** (caras-off-3), the defect the user reported in the canteen.
- So the d16 table-kinds fix repairs both the facial animation and the white eyes: the face network's outputs (`ped_standard_head_cs`, `compute_graph_ops`) were noise through table views.
- **Not fixed by it:** the waitress's face shows coloured noise in both runs (caras-2, caras-off-2), so another cause. To investigate.
- On: 13.8 fps, commit 31.6 GB, no device removal. The off run's fps are not comparable: the residency port was building during it.
- Play launcher: `VICTORY_D16_TABLE_KINDS=1` with `target\jugar\victory.exe` (release 09:19).

## 2026-11-26 09:58 — waitress face noise: diagnosis (read-only)

- **Cause: the title's ped decoration bake.** Pixel shaders c0a7fe77b1862e10 (mesh d4111a6e6ea49d91), 0d1575a396dfe513, b7cfd8dda91ebb6b and 280967ad158cee0b (vertex 089d6271be6650ef) bake skin and makeup into a texture once per ped. Whatever they read is kept for the whole scene.
- **Evidence:**
  - The first bake ran with 7,126 of 8,830 texture uploads still due.
  - "card has no room for more" appears in the middle of the bakes.
  - Slots 47830-47835 changed after their upload ("picked by index changed after its upload with nothing to tell of it"), next to bake frames.
- **The gap:** our `BAKING` flag reaches the texture pass and pool admission, but not the refresh at submission. These skips still apply to bake inputs:
  - one-shot already hashed;
  - write-watch / guard "unwritten";
  - `no_wait`;
  - the 30-frame throttle.

  COOL's `Staging::exact` bypasses all of them for bake inputs.
- **Second suspect:** the first host copy into the 2048x2048 BC3 atlas uploads from title memory unless the atlas was never staged.
- **Not the cause:** the d16 fix (same noise with it on or off) and approximate wave32 programs (0 WAVE64-RETRY lines).
- **Fix being written:**
  - `VICTORY_BAKE_EXACT_INPUTS=1`: exact refresh and wait for bake inputs, ported from COOL;
  - `VICTORY_ATLAS_ZERO=1`: zero the first host copy's area when the CPU never wrote it.
- **One-run check, switches only:** `VICTORY_SKIP_PIPELINES=<the 4 bake PS>` (do the specks change?) and `VICTORY_COPY_OVER_TITLE=title`.

## 2026-11-26 09:54-10:04 — user's play session (release, relay launcher with d16): prologue chase, crash

Faces animate correctly (the user confirmed it). Device removed at 10:04:37 local, in the chase. HWiNFO was not logging (its log stops at 08:36), so there is no commit data for this crash.

- **Rate:** in the world 10.8 fps on average (0.6 to 20.6). In the chase it falls from 10-15 to 1-3 fps.
  - 8,000-10,500 draws a frame.
  - "Rest" (title CPU and waits) reaches 100-1,000 ms.
  - **Heap buffer passes take 50-1,506 ms in a frame when new areas stream in.** The frame at 09:01:25Z: 1,058 ms/frame with 1,506 ms of passes. Its root is under study.
- **Drops of 150-800 a frame "without a host pipeline, 0 being made":** these are the ray-tracing structure builder's stages, which are off on purpose (diagnostics runs name that reason). The missing ray-traced lighting is the likely "wall lighting" defect the user saw. The root is the RT builder's correctness, still pending.
- **The title view heap is 1,245,184 views; NVIDIA's limit is 1,000,000.** The title slots that fit end at about 737,856. In this session, and in every diagnostics run, no title slot past the host heap was asked for ("title slot past the host heap" never logged). It does no harm yet.
- **Device method 0x218** (pipeline creation, unknown console method): 29 warnings, up to 2,048 calls; the title goes without those pipelines. The same stub is in COOL. Its descriptions look like a stream of (pointer, size) pairs with a 64-bit hash. To reverse-engineer later.
- **From now on every play session records data:** the diagnostics build `target\jugar-diag`, DRED light, and `herramientas\registrar-partida.ps1`, which writes system/game commit, RAM and VRAM every 5 s to `registros\partidas\<time>\`.

## 2026-11-26 10:20 — root of the chase stalls: per-object residency on the recording thread (read-only study)

- **What the frame line's "heap buffers N passes M ms" measures:** with `VICTORY_HEAP_PASS_ASIDE` on (the default), only `heap_textures` counts. That is the pass uploading the textures picked by index. The diag split line agrees: "58.9 ms looking at slots (aside), 1.3 spans, **937.0 textures**".
- **The pass runs to its time cap.** The cap is 250 ms (`VICTORY_TEXTURE_STAGE_MS`) ×3 for catch-up when 1,024 or more slots are due: 753 ms a pass at 09:01:25, with 14,882 slots due.
- **The cost is per object, not per byte.** At 09:01:25 the pass took 1,506 ms for 2,000 new textures of about 18 KB each (36 MB): ~4 ms a texture. The diag run gave 0.16 ms per texture with 5.7 GB of RAM free, and 1.46 ms with 2.4 GB free and VRAM near full.
- **Residency counters, play session (about 10 min):**
  - `MakeResident`: 276,000 calls, **90.8 s**, the worst 751 ms;
  - copy-queue fence waits (`mapped`): 191,000 calls, 22.3 s;
  - in the chase, `MakeResident` takes 0.5-1.0 s per wall second.
- **Root:** with `TEXTURE_POOL=0`, each new texture is two separate allocations, each made resident on its own, synchronously, on a title recording thread:
  - a committed resource with `CREATE_NOT_RESIDENT`, then a blocking `MakeResident`, then `mapped()` (global mutex, copy-queue submit, fence wait);
  - a committed upload staging buffer with its own `MakeResident`, because `pool::staging` gives None when the pool is off.

  Near the VRAM budget and with little RAM free, each `MakeResident` evicts or pages. COOL keeps the same path; its residency gates limit bytes, not objects.
- **Fix to write: `VICTORY_ALLOC_BATCH=1`.**
  1. Batch residency per pass: one `MakeResident(&all)` plus one `mapped()` per 64 objects and at the pass's end. Publish new slots only after the flush, keeping the n08/n11 rule. Better still, `EnqueueMakeResident` with a fence the queue waits on.
  2. Pool the staging buffers even when the texture pool is off (8 blocks, 512 MB at most).
  3. Optionally, catch-up ×3 on bytes only, not on time.
- **Check:** textures ms/frame 700-1,500 → < 50; ms per new texture 1.3-4 → < 0.2; "uploaded so far" not lower.

## 2026-11-26 10:13-10:23 — measured play session until the crash (diag, relay launcher with d16; `registros\partidas\20261126-101326`)

Device removed at 10:23:11 local. **This time commit was NOT exhausted: 9.2 GB were left to commit** (the limit had grown to 74.9 GB). What was exhausted:
- **The card's memory.** The budget kept falling (14,594 → 14,273 MB in the last second) while in use stayed at **16,000 MB**, so 1.7 GB over budget. Another 8.2-9.3 GB of the PC's shared memory was in use by the card and still growing (6.7 → 9.3 GB over the last 2 min).
- **Physical RAM:** 150-1,000 MB free during the last minutes.
- Game: 37.6 GB private, working set 15 GB.

At the moment of removal no submission of ours was running, and one pipeline creation (`535693af…`) was running for 296 ms. In earlier crashes no pipeline call was running. The common factor in all crashes is the card over budget with the PC's RAM full, so VidMm cannot page. The commit exhaustion of the earlier crashes was one way to get there.

**What fills the card (copystat at the end):**

| item | count | size |
|---|---|---|
| host copies of title memory | 5,347 | 7,267 MB |
| — of them windows outside buffers | 1,469 | 6,200 MB |
| card copies | 3,436 | 3,294 MB |
| host textures | 14,937 | 5,432 MB |

- Windows were 3.4 GB in the 15-min still-scene run: they grow with the world.
- `CARD_BUFFERS_MB=3072` and `WINDOWS_BAR_MB=4096` are fixed caps that ignore the card's budget. Together they can put about 7 GB of optional copies into a 16 GB card.

**Root fix to write:** tie the layer's optional card-side copies (card copies, BAR windows) to the budget from `QueryVideoMemoryInfo`.
- Make no new ones while in use plus a margin is over budget.
- When the budget falls, give back the idle ones (back to PC memory).
- Find why windows keep growing.

Next to the residency port, which covers commit and RAM.

**Also in this session:** pipeline makes of 2.5 s (compute `4f895b74…`, `2ef28b3f…`) in the chase, with new pipelines compiled on the spot. The library is 298 MB and was re-saved and renamed under its mapping 4 times.

## 2026-11-26 10:28 — builds: residency + ped bake fixes (switches off by default)

- `VICTORY_RESIDENCY=1`: COOL's commit/RAM admission control, plus the per-heap leak fix for `RANGES`/`WHOLE`. victory-gpu tests: 339/0/34.
- `VICTORY_BAKE_EXACT_INPUTS=1`: bake input textures refreshed exactly at submission, with no skips and waiting for title memory. Also covers uploads the bake's own list recorded earlier.
- `VICTORY_ATLAS_ZERO=1`: the first copy into a staged or used texture gets zeros if the title never wrote that memory.
- Tests 344/0/34. Diag and release built at 10:28.
- Measuring now: the diner cutscene from the user's save, base (relay + d16) against base + all three.

## 2026-11-26 10:40 — robbery-scene picture defects (user screenshots 10:21-10:22): diagnosis, read-only

Defects: the whole picture is blurred; skin and clothes glow white; green emissive is far too strong.
- **In the log:** every DOF/TAA/motion-blur/exposure/bloom pipeline is made and bound; none is refused or dropped. Robbery time: 18-137 indirect draws a frame dropped with "a table found no free dynamic slots" (ring of 262,144 empty, 64-478 takes refused): missing objects. 349 `CS_RaytracingResolve` pipelines run although rays are off (COOL skips them: `make.rs:59 left_out`).
- **Ranked suspects:**
  1. **Glow:** `VICTORY_AMBIENT=0.8`, our ambient stand-in. It is a feedback loop: it raises probe light toward an estimate taken from last frame's radiance, which already holds the raised light. The estimate is clamped to 2.5× the local mean and the probes' own output to 4× (`ambient.rs:462`). Next to white cloth and the green emissive, the gain exceeds 1. Test with `VICTORY_AMBIENT=0`. Root fix in `raise`: cap the gain at 1×, `most`=1, or subtract last frame's added light.
  2. **Glossy glow:** `CS_RaytracingResolve` shading garbage hits with no BVH. Port COOL's `left_out()`.
  3. **Blur:** the pattern (subject blurred, background sharp) points to DOF focus or CoC, not TAA. Suspects: depth-plane twin shortcuts (about once a frame a depth texture is read before the twin-to-depth pass: stale depth) or the autofocus reductions on wave64 programs (`4996d173208d83eb`, `c3ed1564a33b2649`, `2bfdc19dc1f25b3a`; `lower.rs:740`). Tests by skipping DOF `03c01507703d7449,f987c56098b9faff,291822a279c07067` or autofocus.
  4. d16 image loads are always taken as f16 (`lower.rs:12241`): the same class of bug as the d16 buffer case, for images (ped entity mask?).

## 2026-11-26 10:29-10:42 — diner A/B: base (relay + d16) against base + RESIDENCY + BAKE_EXACT_INPUTS + ATLAS_ZERO (diag, user's save)

| run | fps | draws | commit | VRAM own / shared | device removed |
|---|---|---|---|---|---|
| cafe-base | 13.8 | 4,324 | 31.5 GB | 14.4 / 5.2 GB | no |
| cafe-resbake | 15.5 | 3,596 | 31.2 GB | 14.4 / 4.9 GB | no |

- **Waitress face clean in both runs** (capturas `cafe-base-2`, `cafe-resbake-2`). The specks are intermittent (as the old n01/n04 notes say), so this run cannot credit the bake fix. No regression in the captures.
- `ATLAS_ZERO`: 68 first copies, all "not known: memory not write-watched". It did nothing here.
- **Residency was "pressured" the whole run** (headroom about 4.3 GB). It trimmed **14,060 scratch chunks (12.5 GB) in about 5 min**, every one made again soon after: allocation churn, the same per-object cost found behind the chase stalls.
  - Changed: trim spare chunks only when commit is critical (host.rs `sweep`).
  - To rebuild with the VRAM-budget port.
- Eyes looked slightly pale in one resbake shot (`cafe-resbake-4`, looking up into the light) and normal in base (looking down). Not conclusive; probably the ambient/specular suspects.

## 2026-11-26 10:55-11:15 — benchmark A (diner) on the 10:53 build: base, all fixes, all fixes without ambient

| run | fps | ms/frame | card busy | waiting on the card | commit | VRAM own / shared | removed |
|---|---|---|---|---|---|---|---|
| cafeB-base (switches off) | 14.7 | 67.3 | 77 % | 5.8 ms | 31.6 GB | 14.5 / 5.2 | no |
| cafeB-todo (RESIDENCY + BAKE_EXACT + VRAM_BUDGET) | **7.4** | 133.9 | **95 %** | **73.4 ms** | 30.6 GB | 13.9 / 4.9 | no |
| cafeB-todo-amb0 (the same + AMBIENT=0) | 7.6 | 132.3 | — | — | — | — | no |

- **`VRAM_BUDGET` halves the rate; rejected in this form.** With the budget at 14,455 MB and 14,496 MB in use, it keeps giving back:
  - card copies fell 3.3 GB → 1.0 GB (1,741 given back);
  - BAR windows 4 GB → 2.2 GB.

  The card then reads those hot buffers over PCIe: card busy 95 %, 73 ms waiting on it. On this card the title's needs (about 14.5 GB) already fill the budget, so the optional copies cannot stay under it without losing speed. The isolation run (RES+BAKE alone) is running.
- **What the crash really needs:** the OS already demotes what does not fit (9 GB shared at the crash). The removal came when the PC's RAM was also full and could not take the demotions. So the gate to write is physical RAM / the shared total, not the card budget alone.

## 2026-11-26 11:22-11:33 — play session with RESIDENCY + BAKE_EXACT (diag 10:53; `registros\partidas\20261126-112252`)

**Device removed at 11:33:28 local, after 10.5 min: the same mechanism as at 10:23.**
- The card was over its budget: 15.9 GB in use against a budget of 14.0-14.3 GB.
- The PC's shared memory used by the card climbed 8.4 → 9.9 GB in its last 20 s.
- RAM free 0.7-1.3 GB; commit 8-9 GB left.
- Game private memory jumped 37.3 → 38.7 GB at 11:33:08-13, an area loading burst.
- No call of ours was running; the pipeline library had been re-saved 2.5 s before.

**Real play did not improve** against the 10:13 session; the diner gain does not carry to play:

| session | lines in world | fps mean | median | p10 | lines < 5 fps | heap passes > 300 ms |
|---|---|---|---|---|---|---|
| 10:13 (d16) | 93 | 10.2 | 10.7 | 3.2 | 16 % | 4 |
| 11:22 (d16 + RESIDENCY + BAKE_EXACT) | 102 | 9.9 | 9.9 | 3.2 | 15 % | 4 |

- At the end: host copies of title memory 7,876 MB, of them windows outside buffers 1,598 / **6,744 MB** (still growing); host textures 5,487 MB.
- Made so far: upload buffers 18.2 GB (9 GB at the same point before), shared buffers 22 GB, card buffers 10.4 GB.
- Residency never refused anything: commit stayed above its floors. **What runs out is physical RAM** (the card's demotions plus our host copies), not commit.

**Next root steps:**
1. `ALLOC_BATCH` (stalls).
2. Cut the duplicated memory: windows held by stale slots (the VRAM-budget agent's slot-remake fix, separated from the give-back); host copies kept next to card copies and BAR windows.
3. A gate on physical RAM free / the card's shared total, not on commit.

## 2026-11-26 11:38-11:51 — benchmark A: `ALLOC_BATCH` (build 11:37, launcher switches)

| run | fps | ms/frame | card busy | waited on the card | commit | VRAM own / shared | removed |
|---|---|---|---|---|---|---|---|
| cafeC-count (`=count`: as before, counted) | 15.0 | 66.3 | 90 % | 5.8 ms | 30.8 GB | 14.3 / 4.9 | no |
| cafeC-batch (`=1`) | **17.6** | 56.7 | 80 % | 0 ms | 30.9 GB | 14.2 / 5.1 | no |

- `MakeResident` time per frame: 9.52 ms (3.6 calls) → 1.49 ms (4.6 calls).
- `mapped` about the same.
- 0 slots named an object before its flush.
- The gain comes from the pooled staging: premade textures were never taken (0 taken, 63 waiting), so the look-ahead's plan does not match the descriptions yet. To look at.
- **Picture:** good. At capture 6 the batch run was already in the yard while the count run was still at the window, so its loading was faster.
- **Into the play launcher** with the 11:37 diag (`target\jugar-diag`).
- Next: windows held by stale slots and the duplicate host copies (agent working, switches `VICTORY_STALE_SLOTS`, `VICTORY_NO_TWIN_HOST`).

## 2026-11-26 12:00 — `ALLOC_BATCH` in detail (cafeC-batch log): textures fixed; the next cost is `uav_buffer`

- **Textures, during loads:** 45-1,646 new textures per frame line, of which 97-100 % were taken from those made ahead, at 0.15-0.6 ms each (1.3-4 ms before). Batches of 13-55 objects. 0 slots named an object before its flush.
- **What is left: `host.rs:9527`.** That is `resident()` + `mapped()` for every `uav_buffer` (one committed DEFAULT buffer each: card copies, "before" hash buffers and others).
  - During loads: 160-650 calls and 30-300 ms per frame.
  - In steady play: about 160 calls and 32-45 ms per frame.
- **Plan: `VICTORY_BUFFER_POOL`** (`externos\cool_fox\planes\buffer-pool.md`). Placed buffers in pooled resident heaps, with no residency call each. It waits for the RAM agent (same files).
- **Small:** "waiting" premade textures sometimes stay at about 121 for a long time, because expiry only runs when something new is premade. Worth fixing (VRAM held).

## 2026-11-26 12:14-12:26 — benchmark A: `STALE_SLOTS` (build 12:12)

| run | fps | commit | windows outside buffers | slots showing another copy | removed |
|---|---|---|---|---|---|
| cafeD-stalecount (`=count`) | 17.0 | 30.9 GB | 846 / 3,480 MB | 488 (would be remade) | no |
| cafeD-stale (`=1`) | 17.1 | 30.6 GB | 811 / 3,348 MB | 3 (remade) | no |

- In the diner, the census finds almost no windows over freed memory (1 window, 4 MB). The earlier finding of 711 of 796 came from cafeB-todo, a run with `VRAM_BUDGET`. The gain will show, if at all, in long play, where windows reached 6.7 GB.
- The remake of slots showing another copy works: 488 → 3.
- Picture the same, faces animate (cafeD-stale-4).

## 2026-11-26 12:26-12:33 — benchmark A: `WARM_PIPELINES` (build 12:12, launcher switches + STALE_SLOTS)

- **fps 15.4 against 17.1 without it (−10 %), rejected for play.** Commit 30.8 GB; no removal.
- The warm-up queued **1,585 compute pipelines** the earlier runs never used.
  - It made 25 in about 4 min: 261 s of thread time, **about 10 s each** at LOWEST priority, 0.7 MB each.
  - It re-saved the whole library 9 times: a 300 MB rewrite each, every 20-30 s.
  - With the game CPU-bound (our submitting thread), the 2 compile threads plus the saves cost 10 %.
- **Use instead: an unattended warm session.** Start the game, sit in the opening with nobody playing, `VICTORY_WARM_PIPELINES=1` with many threads (`VICTORY_WARM_THREADS=10`) and the caps raised (`VICTORY_WARM_MB`, `VICTORY_WARM_LIBRARY_MB` about 2,048). Estimated 1,585 × 0.7 MB ≈ 1.1 GB of library. Once full, play has those compute pipelines from the library with no cost while playing.

## 2026-11-26 12:35-12:50 — play session 3 (diag 12:12: d16 + RESIDENCY + BAKE_EXACT + ALLOC_BATCH + STALE_SLOTS)

- **Lasted 14.5 min, against 10 and 10.5; memory lower:** private max 36.5 GB (37.6 / 38.7 before), shared 8.8 GB (9.3 / 10.0), commit min 10.2 GB left.
- **Removed at 12:50:09.** Nothing of ours on the card; compute pipeline `926c46bab3b86bd6` had been compiling for 3,468 ms. RAM free about 1.0-1.2 GB, VRAM 14.1 GB.
- **fps worse:** median 8.2 (9.9 / 10.7), 30 % of lines under 5 fps.
  - Per minute, after 12:41 the time "on the GPU" rose to 99-245 ms a frame; 20-50 ms in session 2.
  - The user reached later content (the game saved at 12:47).
  - A build ran throttled until 12:40.
  - Not attributable yet.
- **STALE_SLOTS worked in long play:** 1,921 slots made null over freed memory, 174 windows (704 MB) let go.
- **The 12:47 autosave is frozen as benchmark C** (`investigacion\partida-atraco`). Running now on build 12:39, one switch added at a time:
  - A: RESIDENCY + BAKE;
  - B: + ALLOC_BATCH;
  - C: + STALE_SLOTS;
  - D: + BUFFER_POOL.
- **User report on session 3:** the end-of-chapter cutscene was cut in half by the crash. Models did not finish loading, textures were broken with many artifacts, and fps fell well below the 15 seen before.
  - Suspects, the two switches new in this session: `STALE_SLOTS` (made 1,921 slots null) and `ALLOC_BATCH`.
  - **Both taken out of the play launcher** until benchmark C finds the cause; `RESIDENCY` + `BAKE_EXACT` + d16 stay.

## 2026-11-26 12:51-13:22 — benchmark C (robbery save, end-of-chapter cutscene), build 12:39

| run | fps | card VRAM / shared | commit | "card has no room" passes | removed | picture |
|---|---|---|---|---|---|---|
| atracoZ (d16 only) | 14.2 | 12.2 / 5.0 GB | 29.1 GB | 134 | no | **waitress-type face noise (glasses woman, capture 8)**; blurry low-detail trees |
| atracoA (+ RESIDENCY + BAKE) | 12.1 | 12.2 / 4.9 | 29.4 | 203 | no | **low-detail placeholder models** (man in white shirt), black ground |
| atracoB (+ ALLOC_BATCH) | 13.0 | 12.4 / 5.3 | 29.6 | — | no | — |
| atracoC (+ STALE_SLOTS) | 14.8 | 12.4 / 5.4 | 29.8 | — | no | glasses woman clean; a low-poly dog model (lowest detail) |
| atracoD (+ BUFFER_POOL) | 15.4 | 10.7 / 7.5 | 29.8 | — | no | — |

- **The bake fix works:** the glasses woman's face is noisy with d16 only (atracoZ-8) and clean with BAKE_EXACT (atracoC-8).
- **Low-detail models and black ground appear in every configuration** (A already), so they are not ALLOC_BATCH or STALE_SLOTS.
  - Residency refused nothing (0 deferred, 0 refused).
  - The texture pass waits on "the card has no room" 134-203 times. Our optional card copies (card copies up to 3 GB, BAR windows up to 4 GB) hold the room the title's textures need.
- Next root fix: `VICTORY_TEXTURES_FIRST`. When textures wait for room, give back only the coldest optional copies, and only enough to fit them; refuse new optional copies while they wait.
- The scenes differ between runs because the cutscene runs on its own clock, so per-configuration fps differences of ±2 are within noise. Each step from A to D is the same or better.

## 2026-11-26 13:37-13:44 — benchmark C: `TEXTURES_FIRST=1` on top of D (RES + BAKE + BATCH + STALE + BUFFER_POOL), build 13:34

- **Rejected: fps 8.9 against 15.4 for D.** Card wait 38 ms, submitting thread waited on the card 40 ms.
- "Passes with no room" **rose to 3,579** (203 in A). It gave back 2,379 optional copies (412 MB) and refused 331 new ones (81 MB). The textures turned down came to 5.9 GB in total, so it chased a backlog it could not serve, giving back hot-adjacent copies.
- In D and E the card's own memory reads 10.4-10.7 GB and the shared memory 7.4-7.5 GB, against 12.2 / 5.0 without `BUFFER_POOL`: the pooled blocks seem to be demoted to the PC's memory. That is RAM, the crash resource. **`BUFFER_POOL` stays out of play** until this is understood.
- **Play launcher from 13:44:** d16 + RESIDENCY + BAKE_EXACT + ALLOC_BATCH + STALE_SLOTS (configuration C: 14.8 fps in the robbery benchmark), diag 13:34. Session `registros\partidas\20261126-134410`.

## 2026-11-26 13:37 — benchmark C: `TEXTURES_FIRST=1` (build 13:34; RESIDENCY + BAKE + ALLOC_BATCH + STALE + BUFFER_POOL + TEXTURES_FIRST)

- **8.9 fps against 15.4 without it (atracoD): rejected.**
- "Card has no room" passes 3,579; 944,881 textures turned down (65.9 GB in all, re-asked each pass); textures waited 238.7 s.
- Only 412 MB of optional copies were given back (2,379 copies). The queue's line stayed 924 MB short, while Windows counted 10.4 GB of dedicated VRAM and 7.4 GB shared.
- So the texture queue's own "room" line is the problem, not the optional copies: it thinks the card is full when Windows says 10.4 GB is in use. Next: look at `resource::room` / `room_short` (budget source, targets kept, `card_room_kept`).
- The first run of this measurement (13:35) was orphaned by a session restart and closed; its folder is marked `-INCOMPLETA`.
