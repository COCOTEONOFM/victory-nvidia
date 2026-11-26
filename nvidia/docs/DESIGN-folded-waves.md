# Design: folded waves (console wave64 on 32-lane hosts) — 2026-11-26

## Why

NVIDIA's driver refuses `WaveSize(64)` because its waves are 32 lanes at most. 43 console programs keep wave64 because they read and write LDS inside lane-divergent branches (`VICTORY_WAVE_WHY=1`). The current split, two host waves per console wave with LDS barriers, cannot put a barrier there.

Among the refused programs is `2cc4c197ee29e291`, a full-screen 2560x1440 pass dropped every frame. So are the ray-tracing builder stages. They are the most likely root of:
- the cell interior that lives on stale pixels (black when texture memory is fresh);
- the bottom band;
- the blocky staircases.

See `measurements.md`, 2026-11-26 06:30 onward.

## Idea

Each host lane runs **two console lanes**, i (half 0) and i+32 (half 1), instruction by instruction. The console wave's lockstep order, including LDS written by one lane and read by another with no barrier, holds inside one 32-lane host wave, with no group barrier.

## Current model (research; all paths under `v7900xtx/crates/victory-shader/src/`)

- **Registers.** One DXIL value per IR value per host thread; no lane dimension (`emit/lower.rs` `Val` about :45, `vals` about :267).
- **Control flow.** EXEC is gone. Lane branches are real per-thread DXIL branches (`structure.rs` :1-17, :394-446). `structure_wide` (:463-488) can instead turn a lane branch into one decision for the whole wave, keeping EXEC as a guard on every vector instruction (`lower.rs` `guard` :4346, `begin_guarded`/`end_guarded` :4474-4500).
- **Lane awareness** sits in about 15 helpers:
  - `lane_index` :4678, `console_lane` :4115, `read_lane` :4838, `first_live_lane` :4811;
  - `ds_bpermute` :4944, `dpp` :7743, `v_permlane` :8623, `v_readlane` :8698, `v_mbcnt` :10108;
  - `mask_dword` :3480, `lane_bit` :4288, `wave_wide` :4239;
  - reductions `shape`/`add_halves` :1893-2311.
- The ~370 opcode arms (`valu_op`, `integer`, `compare`, `ds`, `image`, ...) almost never touch lanes.

## Plan (behind `VICTORY_FOLDED_WAVES=1`, off by default; used only when the host's max wave is 32 and the program would keep wave64)

1. **Control flow.** Force every lane-branch block into `structure_wide`; refuse when `wave_any` is `None`. Every thread of the host wave then follows the console wave's path.
2. **Instruction issue.** `Lower::run` (:2398-2409) calls `inst(b, i)` twice for VALU, DS, memory and export instructions, with `self.half = 0` and then `1`. SOP and SMEM run once.
3. **Per-half state.**
   - Split by half: `vals`/`floats` for VGPR values; `lane_bits`; `ballots`; `src0`; and the `bools` cache, whose key gains the half.
   - VGPR data phis become two DXIL phis each. SGPR phis stay single.
   - Guards: a lane's EXEC bit comes from its half's mask dword.
4. **Lane identity.** `lane_index`/`console_lane` return `host_lane + 32*half`. Thread relabelling uses `wave_base` with a stride of 64. The host `numthreads` is half the console group.
5. **Cross-lane operations:**
   - `read_lane(x, L)`: pick the half by `L >> 5`, read host lane `L & 31`;
   - `ds_bpermute`/`permute`: the same, per source lane;
   - DPP, `ds_swizzle`, `v_permlane16`/`x16` stay within their half unchanged.
6. **Masks.**
   - A ballot of half 0 is the low dword, of half 1 the high dword: no LDS exchange, no barriers.
   - `wave_wide`/`scc_some` become `WaveActiveAnyTrue(b0 || b1)`; `first_live_lane` checks half 0 first.
7. **Reductions.** `shape()` reduces each half, then combines the two (`add_halves` exists).
8. **Off when folding:** `exchange`, `split_lds`, `lds_meet`.

## Verification

- **Unit:** the existing `wave64_tests`, `permlane_tests` and `valu_tests` run each program folded against the console reference, bit for bit. Add cases with LDS read and write in divergent branches.
- **Game:**
  - `VICTORY_WAVE_WHY=1` must list none refused for the LDS reason;
  - the six refused pipelines are made;
  - "dropped ... refused" lines go;
  - then still-cell captures against the base, and `VICTORY_TEXTURE_POOL=0` (17 fps) must no longer turn the interior black.
- **Cost:** card time of the folded programs (per-pipeline timing). Every VALU instruction runs twice, under guards; divergent loops run to the wave's last lane.

## Effort and risks

- About 1.5-3k changed lines, mostly in `lower.rs`; roughly 2-4 weeks with tests.
- DXIL has no warp-level sync. LDS order inside one host wave relies on its threads moving together, which holds when control flow is the same across the wave (true once everything is wide). The existing wave32 path relies on the same.
- Programs with `s_setpc` or indirect exits stay refused.

## Status: phase 1 (2026-11-26, in `v7900xtx`, not yet measured in the game)

Behind `VICTORY_FOLDED_WAVES=1` (off by default; part of the shader cache key). With it
off the emitted DXIL is unchanged (test suite's DXIL hashes compared before/after).

- `emit::emit` tries folding only when the program's final form still requires
  `WaveSize(64)` on a host of 32-lane waves; if folding is refused it stays as before.
- Done (plan items 1-5, 8): all lane branches wave-wide (`lower::fold_form`), double
  issue with per-half state (`Lower::set_half`), lane identity and relabelling (stride 64,
  host group = console group / 2), masks as data, `scc_some`, wave-wide branches,
  `v_readlane`, `v_readfirstlane`, `v_writelane`, `v_mbcnt`, `ds_bpermute`, DPP,
  `ds_swizzle`, `v_permlane16`/`x16`. An LDS fence (`GroupMemoryBarrier`) on each side of
  every folded LDS write keeps the console's order against compiler reordering.
- Refused (falls back): wave reductions (whole-wave sections, item 7 not done),
  waterfall loops, `ds_permute`/`ds_append`/`ds_consume`/GWS/ordered count, ray tests,
  groups that are not whole console waves, any other vector instruction writing an SGPR
  number.
- Tests: `emit/fold_tests.rs` (run on the card, compared with the console's result).

Phase 1 in the game (coordinator, RTX 4080 SUPER): 6 programs folded, refused pipelines
6 -> 3, `2cc4c197ee29e291` runs, cell interior and bottom band fixed, 15 min stable.

## Status: phase 2 (2026-11-26, not yet measured in the game)

- `VICTORY_WAVE_WHY`: `WAVE64-FOLDED <hash> group=N` or `WAVE64-FOLDED-NOT <hash>
  group=N: <reason> [<instruction>]`; the hash is the pipeline diagnostics' (BLAKE3,
  16 hex digits; `victory-gpu` `shader_cache::host_shader` names it). Cached translations
  print nothing: the first run after a new build translates everything.
- Wave reductions and prefix sums folded (item 7): each half reduced by the host wave,
  then combined; a prefix in half 1 adds half 0's total; 16-bit sums keep the console's
  tree; 64-bit float sums.
- Waterfall loops folded: the first-lane reads and the scalar code made from them are kept
  per half (`lane_scalars`), their scalar instructions issued per half; handles cached per
  half.
- Groups of several console waves checked (128, 1024: relabelling and barriers).
- Where tracking descriptors through the wave-wide form fails (a sampler set inside a
  branch, read past its join), the per-lane form's tracking is used unless a descriptor is
  picked per lane.
- Offline survey (`fold_tests::fold_survey`, ignored): `investigacion\shaders-fallidos`
  156 compute containers, 5 kept wave64, all 5 fold (`2da4beb386509b77`,
  `5dc3b25986622949`, `6f225b641c5b0708` among them), valid and accepted by the card.

Phase 2 in the game: 0 refused pipelines (were 6), no device removal.

## Status: phase 3 (first-lane reads where not every lane runs)

- The error "a first-lane read where not every lane runs" exists only in the form with
  two host waves of 32 per console wave that exchange through LDS (32-lane hosts): inside a
  lane branch the two halves cannot meet, so the console's first lane in EXEC cannot be
  known. On hosts whose waves are the console's (64 lanes, AMD) these programs already
  translate (per lane: the lowest host lane here where the guard holds).
- `emit` now also folds a program refused that way (`emit::fold_wanted`: any
  `needs_every_lane` refusal), behind `VICTORY_FOLDED_WAVES=1`. Folded: half 0's lowest
  lane in EXEC, else half 1's, else lane 0 (the ISA's choice with EXEC = 0).
- Programs that translated before are unchanged (only refusals are retried).
- Known, unchanged: a wave64 program with `v_readfirstlane` and no other cross-lane code
  runs on 32-lane hosts as two host waves that do not exchange; its first-lane reads are
  each half's own. The per-lane form with EXEC = 0 reads the lowest host lane that is
  there, not lane 0 (lane 0 may not be there).
- Test: `fold_tests::a_first_lane_read_under_partial_exec_is_the_lowest_lane_in_exec`.