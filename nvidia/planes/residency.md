# Port plan: COOL residency to OURS behind `VICTORY_RESIDENCY=1` (off by default)

Paths are relative to `v7900xtx\crates\victory-gpu\src`. COOL is `externos\cool_fox\src\cool_fox-f4b48ad...\crates\victory-gpu\src`. The ancestor is `externos\zip-base`. This plan comes from a read-only study done on 2026-11-26.

`texture.rs`, `texture/ahead.rs`, `pipeline/make.rs`, `resource.rs` and `shadow.rs` are the same in OURS and the ancestor. OURS differs from the ancestor in:
- `host.rs` (COMMIT_AWARE :127-158, EARLY_SLOTS, merge);
- `pool.rs` (:45-52);
- `draw.rs` (+400 lines);
- `descriptor/host.rs` (+164 lines).

**Off means off.** Every gate lives in `residency.rs` and gives the permissive answer when the switch is off:
- `admit_*` and `allow_*` return true;
- `upload_refused`, `critical_commit`, `pressured` and `limited_host_ram` return false;
- `refresh` and `allocation_error` do nothing.

## Steps
1. **New `residency.rs`.** Copy COOL's whole file and add `pub(crate) fn on()` (OnceLock, `VICTORY_RESIDENCY=="1"`). Add `#[cfg(windows)] mod residency;` at lib.rs:61.
   - It reads `GlobalMemoryStatusEx` (ullAvailPageFile sampled at most every 32 ms; ullAvailPhys). HEADROOM = min(physical, commit), refreshed once a second.
   - Thresholds: an upload needs at least 512 MiB of commit left (256 MiB for a bake); a new 64 MiB block needs at least 1 GiB (256 MiB for a bake).
   - Pressure starts at physical ≤ 3 GiB or commit ≤ 4 GiB, and ends only when physical ≥ 5 GiB and commit ≥ 6 GiB.
   - Critical: commit < 1.5 GiB, or an E_OUTOFMEMORY in the last 500 ms. `allocation_error` moves RETRY_UPLOAD_AT to now + 500 ms.
   - Per-frame prefetch cap: 16 MiB when critical; 64 MiB under pressure, or with limited RAM and staging ≥ 1 GiB.
   - `limited_host_ram` (total RAM ≤ 32 GiB) is TRUE on this PC.
   - Add `live_staging_bytes()` to texture.rs (near STAGED, :468) and `live_span_bytes()` to shadow.rs (after :306; body from COOL shadow.rs:317).
   - Our crashes left 355-642 MB of commit, so the 512 MiB upload floor is marginal. Make the floors configurable (`VICTORY_RESIDENCY_FLOOR_MB`, default 1024 for uploads).
2. **host.rs:145.** `commit_aware()` becomes `env=="1" || residency::on()`. COOL's `ram_idle_ms` change is then redundant; skip it.
3. **host.rs:439 `sweep()`.** Before `pool::room` (:458), add `residency::refresh(); if residency::pressured() { trim_spare_chunks(); }`. Copy `trim_spare_chunks` (COOL host.rs:1961-1978) to after `give_chunks` (OURS :1934-1962); it adjusts ALIVE[1..=4].
4. **pool.rs.**
   - Add a `retry_growth_at` field (:181-194).
   - Add `grow()` (COOL :278-288), which checks the backoff only when `residency::on() || cfg!(test)`. Use it in `make()` at :238 and :251.
   - Split `rested()` (:280) into `reclaim(now, limit, sweep)`. Keep the old rule when `sweep==false`: update `self.spare` only inside `if sweep || any || most < self.spare`.
   - `room()` (:44), when on: `limit = short ? SPARE : spares(memory, keep_freed() && !pressured())`. `try_lock` both pools; textures reclaim to `limit`; staging reclaims to 0 when critical, 1 under pressure, else `limit`.
   - `staging()` make closure (:357): before `upload_buffer`, if the upload is speculative (`PICKING.is_some() && !BAKING`) and `!allow_staging_growth`, return None. This refuses growth only.
   - `texture()`: on a CreateHeap error (:496), call `residency::allocation_error(&e)`.
5. **`residency::allocation_error(&e)`** goes in the error branches of `upload_buffer` (host.rs:8524), `shared_buffer` (:9261), `mapped_card_buffer` (:9344), `uav_buffer` (:9393) and resource.rs:2527. It may also go in `resident()` (:344).
6. **texture.rs:1803-1804** (the `None =>` branch of `pool::staging`): `if speculative && (upload_refused() || !allow_staging_growth(false)) { note_staging_deferred(); return None; }`. Do NOT refuse uploads a table-bound draw needs now: that degrades the picture.
7. **texture/ahead.rs:106.** Add `|| !allow_staging_growth(false)`, and a 32 MiB cap when RAM is limited.
8. **draw.rs `heap_textures` (:2290).**
   - Widen PASS_BUDGET (:85) to `(u64,u64,bool)`. Pass `bake` at :2191; `required` = the bake flag.
   - After `bytes_at_most` (:2412-2417), apply `prefetch_limit(...)` unless `required || asked.is_some()`.
   - Put ONE gate before the slot is mirrored (~:2565, before `let shows_other`): `if !admit_texture_pass(required) || upload_refused() || (!required && !allow_staging_growth(false)) { served=false; break; }`.
   - Do NOT copy COOL's post-mirror refusals (its :2849/:2862/:2931): with show_after off, the slot is mirrored at OURS :2579 before `readable()`.
   - Around `readable` (:2661): call `take_staging_deferred()` before and after; if the flag was set, `served=false; break;`. This guard is REQUIRED: without it, `staged()` returning None becomes `(0,true)` at :2698 and the texture is lost.
   - Tie the per-frame cap to `pressured()`, not to limited RAM.
9. **pipeline/make.rs:402-414.** Add `worker_count_for(asked, procs, limited)`: `(procs*3/4).clamp(2,8)` when RAM is limited. Keep `worker_count` as a wrapper (it is used at :286).
10. **`give_chunks` (host.rs:1943).** Use SPARE_KEPT only if `keep_freed() && !limited_host_ram()`.
11. Do NOT port the bury_lag drop to 16. Test the existing `VICTORY_BURY_LAG=16` separately.

## Leak, in OURS too
- draw.rs:926-933 keeps a static `RANGES: HashMap<HostHeap ptr, (passes, HeapRanges<Arc<Shadow>>)>` and never removes entries. A destroyed heap pins its `Arc<Shadow>`s forever: `let_go_idle` frees a copy only at strong_count==1 (shadow.rs:2818). A new heap at the same address inherits stale state.
- Fix:
  - add `buffer_sweep: Mutex<(u64, draw::HeapRanges<Arc<Shadow>>)>` to `HostHeap` (descriptor/host.rs:114, init :1568), and make `HeapRanges` (draw.rs:685) `pub(crate)`;
  - use it when the switch is on; keep the static map when it is off.
- WHOLE (draw.rs:1038, keyed by shadow id) also grows forever. Rebuild it each pass from spans, as COOL's `next_unwatched` does (:999-1013).

## Card copies
- `card_room_for` (shadow.rs:373): refuse new card copies only when `critical_commit()`. This costs speed only.
- Do not gate BAR windows: they replace the PC-side window, so commit stays the same.

## Tests
- `residency.rs`: COOL's 3 tests.
- `pool.rs`: `a_failed_block_is_not_retried_for_each_small_upload` and `budget_tick_reclaims_idle_blocks_without_reusing_live_or_resting_pieces` (COOL :606-639).
- `make.rs`: `worker_count_for` asserts.
- New: dropping a HostHeap releases its shadows.

## Counters (diagnostics, a copystat line after :822)
- pressured, critical; headroom MB; commit left MB;
- OOM count and time of the last one;
- slots deferred (gate / staging); growth refusals (pool / texture / ahead);
- grow backoffs; blocks reclaimed (textures / staging); scratch chunks trimmed and MB;
- card copies refused;
- live staging MB, live card span MB, ALIVE[4], KINDS[1].
