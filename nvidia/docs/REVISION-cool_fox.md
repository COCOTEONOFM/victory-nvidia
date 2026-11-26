# Review of codec-d/cool_fox (2026-11-26)

## Provenance

- Source: https://github.com/codec-d/cool_fox, commit **f4b48ad766ddbec1a1867022cd42f7645b0dd55e** (26 Nov 2026), downloaded as the GitHub zip of that commit.
- `cool_fox-f4b48ad.zip`, SHA-256 `797045944961c52c67e19169b760a251a3524f43c77b9b54d0c371265566665e`.
- Licence: **GPL-3.0-or-later**, as VIctory and as our base.

## Security review

| check | result |
|---|---|
| dependencies | Same set of crate names as our base, all from crates.io (89 sources) |
| process starts | `victory.exe` itself (warm, audio capture, relaunch after the title suspends), optional `dxc.exe`; the same as our base plus `relaunch` |
| network | Title networking is loopback only (`net.rs`) |
| build scripts | `build.rs` only fingerprint sources |
| git hook | The pre-commit hook runs `cargo xtask policy --staged` only |
| release binary | Not downloaded |

## What it is

- AMD-focused (README: "speed on AMD RDNA 3"), tested on one RX 7900 XTX with 64 GB of RAM. It is **not** NVIDIA-focused.
- Its base includes avatarmanz 0a43566 (our base). 627 commits.
- Its numbers (on that AMD card): indoor prologue 50-75 ms; street 100-165 ms; 40-46 GB private memory ("64 GB of RAM recommended"); longest session 41 min without a crash.

## Verdict for this PC (RTX 4080 SUPER, 32 GB)

**Do not switch base.**
- It needs more memory than our build (ours peaks at 31-36 GB, and the crashes are commit exhaustion).
- It is not faster in comparable scenes.
- It keeps the two-host-wave split for wave64, so the programs our folded waves fixed would still be refused on NVIDIA.
- Our base already has its NVIDIA numeric fixes (`f16_nearest`, `is_nan_f32`, `fract`, `fcmp one`, raw views).

**Worth porting:**

1. **`crates/victory-gpu/src/residency.rs`** (201 lines) and its call sites (`draw.rs` texture prefetch and staging growth; `host.rs` sweep and `ram_idle_ms`). It is commit-aware admission control:
   - no speculative texture uploads under 512 MB left to commit (256 MB for one-shot bakes);
   - no new 64 MB upload blocks under 1 GB;
   - after `E_OUTOFMEMORY`, uploads are refused for 500 ms;
   - a pressure mode, in under 4 GB and out over 6 GB;
   - tighter limits on hosts with 32 GB of RAM or less.

   This goes further than our `VICTORY_COMMIT_AWARE` and targets our crash cause directly.

2. To evaluate later: two-plane compose and fallback heaps; `WaitOnAddress` fence wakes; XMA audio fixes; 256 MiB DirectStorage.

## Full code review (two agents; every changed hunk of the 30 files, plus compose.rs, residency.rs and bug-journal.md)

**Correction:** COOL's bug journal was measured on an **RTX 5090 with 32 GiB of RAM**, close to our PC. Its memory and descriptor-slot work applies to us.

### Port, in this order (each behind a switch, A/B, picture check, then the launcher)

1. **Faces (talking without animation): integer d16 views through descriptor tables.**
   - Shader side: `SLOT_TABLE_STRIDES = 252` (emit/shader.rs:31), `slot_word(.., allow_table)` (lower.rs:7530), and the d16 load/store call sites (lower.rs:11911, :12069).
   - GPU side: `write_stride` for every slot write (descriptor/host.rs:2765), binding slot 252 (draw.rs:1750, `heap_strides` :2125; pipeline/host.rs:527).
   - Why: the face network (`compute_graph_ops`, `ped_standard_head_cs`) keeps its halves in UINT views read through tables; "its output was noise". OURS has only the heap-indexed half.
   - Risk: medium. It must stay limited to d16 (they saw regressions on non-d16 typed loads). Invalidate the shader cache.
2. **Commit and crashes:**
   - `residency.rs` (admission, pressure with hysteresis, critical under 1.5 GiB, retry after an out-of-memory error, prefetch caps);
   - pool `grow()` backoff and `reclaim()` every second;
   - staging and prefetch gates (texture.rs:1893, ahead.rs:107, draw.rs:2529/2651/2813);
   - `trim_spare_chunks`;
   - the per-heap buffer sweep, which fixes a leak of `Arc<Shadow>` in a static map keyed by heap pointer (draw.rs:637, descriptor/host.rs:115);
   - pipeline workers capped at 8 on 32 GB RAM (make.rs:478).
   - Test `VICTORY_BURY_LAG=16` (existing switch) first.
3. **Correctness, shader crate:**
   - guard-aware descriptor tracing (resource.rs:232/:1142/:1298): it recovered 96 of 111 compute pipelines on RTX; it fixed black squares and corrupt blending in transmission and eyes;
   - `restored_lanes` (v_readlane of a spilled scalar);
   - `reads_mask_as_data`/`scc_in`.
4. **Small and safe:** fallback heaps (host.rs:6122, draw.rs:1572); per-heap `first_use`; present barrier fixes (host.rs ~9106-9230); barrier dedupe (host.rs:4317); `scene_input` early pipelines (make.rs:89); `ahead::drain` race fix; XMA voice restart and complete blocks (audio.rs:517-575); `VICTORY_INDIRECT_REST=0` (test the existing switch).

### Experiments (MAYBE)

- `left_out` (make.rs:59): skip `CS_RaytracingResolve` and `ActivateRays` while rays are off. Effect on the GI staircases unknown.
- DirectStorage staging 64-128 MiB for stutter (it adds transient commit).
- `TablePlan` (CPU per draw; conflicts with our `take_dynamic`).
- Settle-and-retry on slot exhaustion, as a last resort only.

### Skip

- Their wave64-on-wave32 policy (the `supported` closure, `driver_loop`, `scene_kernel`): it conflicts with our folded waves, which do it without barriers.
- Release slots at landing: our `EARLY_SLOTS` does it earlier.
- Two-plane compose: Series S HUD only.
- Synchronous ped bake path: many settles.
- `VICTORY_KEYS` in release builds.

### Not in COOL

- No fix for the 174 MB "written whole" heap stutter.
- No fix for the ray-tracing builder's correctness.
- Nothing that clearly targets the white glows.
