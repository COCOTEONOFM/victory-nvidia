# Port plan: COOL guard-aware tracing, restored_lanes, SCC mask-as-data (read-only study, 2026-11-26)

**Main finding.** COOL's journal entry "21:30–22:28" says guard tracing recovered ONE shader on RTX: `CS_AlphTransmissionPrefilterMip` 2da4beb386509b77. "96/111" was its offline total. In OURS, folded waves already emit all 6 refused pipelines, including 2da4beb..., and the latest runs show 0 refused or untranslated pipelines.

So the eyes, the white quad and the dark faces are NOT missing pipelines. Better suspects:
- About 23 `WAVE64-RETRY local waves (APPROXIMATE…): wave Some(32)` per run: each half-wave computes its own result.
- 1 fold refusal "a descriptor neither loaded nor built" at 0x4d0: guard tracing may help it.

## Diff
`resource.rs` and `structure.rs` are identical to the ancestor, so every hunk applies cleanly.
- **Shared refactor, no behaviour change:**
  - in `track`, move `t.at.set(Some(site))` into the instruction loop (~227);
  - `Tracer.at` becomes `Cell<Option<Site>>` (~414);
  - `descriptor(.., at: Site)` (~1117) and its call (~237) change;
  - `live()` (~1285) uses `reach[at.0]`.
- **Guard tracing:** add `known.push((l.guards[at.0][at.1], true))` in `descriptor()` (~1129) and in `live()` (~1285).
- **restored_lanes:**
  - `Resources.restored_lanes: HashMap<Site, Moved>` (~140);
  - `t.restored(inst, Some(b))` in the `track` loop, and `restored(inst, None)` in the lanes analysis (~517);
  - in ~2295-2350: `Moved` becomes `pub(crate)` with `Debug`, plus `plain_lane()` and lane-range checks; `restored` and `spilled` take a block argument;
  - the hook in lower.rs `valu()` goes at OURS lower.rs:8427.
- **SCC (lower.rs only):**
  - `reads_mask_as_data` (1451): an SCC read found in `st.scc_some` counts as mask-as-data;
  - `scc_in` (6751): if the value is in `scc_some` and has no value yet, compute `scc_some(v)`. Use `self.vmap(v).get(&v)` and keep the `within_exec` precondition.
- **Skip:** COOL mod.rs `supported`, `scene_kernel`, `driver_loop`, `widen(active_loop_only)`; and lower.rs `lane_uniform`, `ordered_lds` and `DIVERGENT_MASK_EXCHANGE`. That is the wave64 policy.

## Switches (OnceLock, plus a #[cfg(test)] override like TEST_D16_TABLE_KINDS)
- `VICTORY_GUARD_TRACE=1`: gates the two guard pushes. The refactor stays unconditional.
- `VICTORY_RESTORED_LANES=1`: gates the map insertion, `plain_lane` and the lane-range checks.
- `VICTORY_SCC_MASK_DATA=1`: gates both SCC hunks. Test it only with FOLDED_WAVES=1.
- `shader_cache.rs`: append `NAME=1\0` only when the switch is on, as the d16 switch does.
- The translator hash covers every file in `victory-shader/src`, including `.bak` files, so the cache goes cold once after any shader-crate edit.

## Folded waves
- For the restored_lanes hook, return Ok on half 1, as the fold arm of `v_readlane_b32` does (lower.rs:9433). Fall through when the source is in `fold_vgprs`.

## Tests
- Port `a_guarded_access_excludes_dead_lane_edges_at_a_join`, with an off twin.
- Write new tests for restored_lanes (writelane then readlane under a branch) and for SCC (`s_and_saveexec_b64` then `s_cselect`, not split into halves).
- Run the full suite plain, then with all three switches on.

## Checking in the game
- Run the same save with the switches off and on, with `VICTORY_FOLDED_WAVES=1 VICTORY_WAVE_WHY=1 VICTORY_SHADER_SAVE=<dir>`. Diff the `.dxil` files.
- Compare the WAVE64-RETRY APPROXIMATE count (about 23) and the WAVE64-FOLDED count.
- Refused and untranslated pipelines must stay at 0.
