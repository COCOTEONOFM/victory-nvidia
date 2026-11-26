# Plan: `VICTORY_BUFFER_POOL=1`, the remaining per-object residency cost (2026-11-26 12:00)

## Measured (run cafeC-batch, `ALLOC_BATCH=1`, per frame line "by caller")
- Textures are batched: about 97 % of the textures made ahead are taken, at 0.15-0.6 ms each (it was 1.3-4 ms).
- **What is left: `host.rs:9527`, the `resident()` + `mapped()` in `HostDevice::uav_buffer`.** One committed DEFAULT buffer per call, made resident and waited on its own.
  - During loads: **160-650 calls a frame, 30-300 ms a frame** (10:46:20: 652 calls, 296 ms; 10:46:16: 461, 120 ms).
  - In steady play: about 160 calls, 32-45 ms a frame, every frame.
- Callers (`grep '\.uav_buffer('`):
  - card copies of title buffers (shadow.rs ~455, ~589, ~5639);
  - "before" hash buffers of card copies (host.rs ~4357);
  - host.rs ~7075/7156/7178;
  - resource.rs ~537, texture.rs ~313, host/place.rs, card_steps;
  - ambient.rs (once).

  `CARD_BUFFERS_MIN_KB=64` makes thousands of small card copies: 3,436 alive, each its own committed resource.

## Fix
- Under the switch, `uav_buffer` hands out **placed buffers from pooled DEFAULT heaps** for sizes up to a limit (e.g. ≤ 16 MiB; larger ones as before).
- Each heap is a block, e.g. 64 MiB, `D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS`, made resident and mapped once. `CreatePlacedResource` into it costs no residency call and no fence wait.
- Allocator: 64 KiB-aligned ranges (buffer placement alignment), first fit with coalescing, or size classes.
- Free: the pool keeps one reference. A sweep (once a second, or when a block runs short) frees a range when the pool holds the only reference, as pool.rs does for textures (`held`). Reuse a range only after the card is done with it: fence or frame age.
- Spare blocks: keep at most 1-2 empty blocks. Under the `VICTORY_RESIDENCY` pressure or critical rules give them back: on NVIDIA VRAM counts as commit.
- Counters: buffers from the pool and their MB, blocks, spare, frees, ranges waiting; residency calls avoided.
- Keep every caller's semantics: state COMMON, UAV flag, GPU VA, the diagnostics `book::made` name.
- Check placed-buffer aliasing barriers: ranges never overlap while live, so none are needed.
- Off: unchanged.

## Check (benchmark A, `ALLOC_BATCH=1` plus the switch, against without)
- Calls from `host.rs:9527` drop by over 90 %; its ms per frame falls under 5.
- fps the same or better; the picture the same; commit and VRAM no higher than +0.5 GB.
