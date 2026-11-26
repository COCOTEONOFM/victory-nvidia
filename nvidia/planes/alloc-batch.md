# Plan: `VICTORY_ALLOC_BATCH=1`, root fix of the chase stalls (study 2026-11-26 10:20)

Paths are relative to `v7900xtx\crates\victory-gpu\src`.

## What was measured (play session 09:54-10:04 and diag run caras-partida)
- The frame line's "heap buffers N passes M ms" counts only `heap_textures` (draw.rs ~2231). `heap_buffer_pass` runs aside (`VICTORY_HEAP_PASS_ASIDE`, the default; host/aside.rs:45).
- The pass runs to its time cap: span 250 ms (`VICTORY_TEXTURE_STAGE_MS`, draw.rs ~2543), ×3 for catch-up when 1,024 or more slots are due (`CATCHUP`, ~2550). Time is checked only between textures (~2584).
- **The cost is per object.** At 09:01:25, 1,506 ms for 2,000 new textures of about 18 KB each: about 4 ms each. The diag run gave 0.16 ms per texture with 5.7 GB of RAM free, and 1.46 ms with 2.4 GB free and VRAM near full.
- Residency counters over about 10 min of play:
  - `MakeResident`: 276,000 calls, 90.8 s, the worst 751 ms;
  - copy-queue fence waits (`mapped`): 191,000 calls, 22.3 s.
- **Root:** with `VICTORY_TEXTURE_POOL=0`, each new texture is:
  - a committed resource with `CREATE_NOT_RESIDENT`, then a blocking `MakeResident`, then `mapped()` (resource.rs ~2535). `mapped()` takes the global ASIDE mutex, submits on a copy queue and waits on a fence (host.rs ~268-345);
  - plus its own committed upload staging buffer with another blocking `MakeResident` (texture.rs ~2026 → host.rs ~8532), because `pool::staging` returns None when the pool is off (pool.rs ~412).

  All of this runs on a title recording thread. pool.rs:1-11 already notes about 310 µs per allocation against 6 µs for a piece of a block.

## Fix (off by default)
1. **Batch residency per pass.** A thread-local batch is opened in `heap_textures` around the loop. While it is open, `resident()` (host.rs ~346) records the object instead of calling `MakeResident`, and `mapped()` is skipped.
   - Flush every 64 objects and at the pass's end: one `MakeResident(&all)` and one `mapped()`.
   - Slots whose host texture is new are published only after the flush. Keep the n08/n11 rule: no descriptor names unmapped memory. Most are "late" already with `VICTORY_SHOW_AFTER=1`; defer the others' publishing to the flush.
   - Better still, if it fits: `ID3D12Device3::EnqueueMakeResident` with a fence that the queue waits on GPU-side before `ExecuteCommandLists`, so the CPU never blocks.
   - If one `MakeResident` of many fails as a whole on a full card, fall back to per-object calls and hold the slot.
2. **Pool staging separately from textures** (same switch). Let `pool::staging` work when `TEXTURE_POOL=0`. Staging is short-lived PC memory capped at `STAGING_KEPT` = 8 blocks (512 MB). The fragmentation and commit cost behind `TEXTURE_POOL=0` came from the texture blocks in VRAM, not from staging.
3. Optionally: catch-up ×3 on bytes only, not on time.
4. Also apply batching to other per-object paths that call `resident()` + `mapped()` in bursts: card copies (3,660 made in 8 s at 08:55:22), shared buffers and windows. At least count them.

## Check
- The split line "… textures" ms per frame and the frame line's passes fall from 700-1,500 to under 50 ms.
- "new memory waited for … N times" grows by about one per pass.
- ms per new texture falls from 1.3-4 to under 0.2.
- "uploaded so far" per window is the same or higher.
- The picture is unchanged.
