# Progress table (proof that each change is real progress)

A change goes into the play launcher only if, against the row before it in the **same benchmark**:
- the picture is the same or better (captures compared);
- there is no device removal;
- the numbers below are the same or better.

Each row names its run folder under `registros\mediciones\` or `registros\partidas\`.

## Benchmark A: diner cutscene (`medir.ps1 -Partida investigacion\partida-cafeteria -CalentarS 45 -MedirS 240`, diag; the user's save frozen at 10:58 so later play does not move the benchmark)

Measures the start of play: loading, bake, faces. Same moment each start.

| date | change | fps median | ms/frame | commit GB | VRAM own/shared GB | removed | picture | run |
|---|---|---|---|---|---|---|---|---|
| 11-26 10:29 | relay + d16 (play launcher) | 13.8 | 71.7 | 31.5 | 14.4 / 5.2 | no | reference | cafe-base |
| 11-26 10:36 | + RESIDENCY + BAKE_EXACT + ATLAS_ZERO | 15.5 | 64.1 | 31.2 | 14.4 / 4.9 | no | same | cafe-resbake |
| 11-26 10:55 | build 10:53, switches off | 14.7 | 67.3 | 31.6 | 14.5 / 5.2 | no | reference | cafeB-base |
| 11-26 11:02 | + RESIDENCY + BAKE_EXACT + VRAM_BUDGET | **7.4** | 133.9 | 30.6 | 13.9 / 4.9 | no | same | cafeB-todo: REJECTED |
| 11-26 11:15 | + RESIDENCY (trim only when critical) + BAKE_EXACT | **16.6** | 60.1 | 30.9 | 14.3 / 4.9 | no | same | cafeB-resbake: INTO THE LAUNCHER |
| 11-26 11:38 | build 11:37, launcher switches + ALLOC_BATCH=count | 15.0 | 66.3 | 30.8 | 14.3 / 4.9 | no | reference | cafeC-count |
| 11-26 11:45 | + ALLOC_BATCH=1 (pooled staging; MakeResident 9.5 → 1.5 ms/frame) | **17.6** | 56.7 | 30.9 | 14.2 / 5.1 | no | same (cutscene further along: faster loading) | cafeC-batch: was in the launcher; SUSPENDED 12:55 (session 3: broken textures, models not loading) until benchmark C |
| 11-26 12:14 | build 12:12, launcher + STALE_SLOTS=count | 17.0 | 58.5 | 30.9 | 14.1 / 5.2 | no | reference | cafeD-stalecount |
| 11-26 12:20 | + STALE_SLOTS=1 (windows 3,480 → 3,348 MB; 488 → 3 slots showing another copy) | 17.1 | 58.4 | 30.6 | 13.8 / 5.3 | no | same | cafeD-stale: was in the launcher; SUSPENDED 12:55, same reason |
| 11-26 12:27 | + WARM_PIPELINES=1 while playing (2 threads, 1,585 compute pipelines queued, about 10 s each) | **15.4** | 64.9 | 30.8 | 14.0 / 5.0 | no | same | cafeE-warm: REJECTED while playing; use it in an unattended warm session |

## Benchmark B: user's play sessions (`registros\partidas\`), until the crash or exit

Measures real play: chase, robbery. The crash time and what ran out come from `contadores.csv` and HWiNFO.

| date | build/switches | minutes played | fps (world avg) | worst stalls | crash | what ran out | session |
|---|---|---|---|---|---|---|---|
| 11-26 09:54 | release, relay + d16 | 10 | 10.8 | 1,506 ms heap passes (chase) | yes, 10:04 | not recorded (HWiNFO stopped) | ultimo-log (overwritten) |
| 11-26 10:13 | diag, relay + d16 | 10 | — | chase/robbery | yes, 10:23 | card memory: 16.0 GB used for a 14.3 GB budget, plus 9 GB shared; RAM < 1 GB free; commit 9 GB left | 20261126-101326 |
| 11-26 11:22 | diag 10:53, + RESIDENCY + BAKE_EXACT | 10.5 | median 9.9, p10 3.2, 15 % of lines under 5 fps | 4 passes over 300 ms | yes, 11:33 | card 15.9 GB against a budget of 14.0-14.3, shared 9.9 GB, RAM ~1 GB free; commit 8-9 GB left | 20261126-112252 |
| 11-26 12:35 | diag 12:12, + ALLOC_BATCH + STALE_SLOTS (build running throttled until 12:40) | **14.5** | median 8.2, p10 2.7, **30 %** under 5 fps; from 12:41 the card wait is 100-245 ms a frame | 5 over 300 ms (max 2.3 s) | yes, 12:50 | private max 36.5 GB (lower), shared 8.8 GB (lower), VRAM 14.1 GB at the end, commit 12.8 GB left, RAM ~1 GB free; a compute pipeline had been compiling for 3.5 s | 20261126-123544 |

## Root causes being fixed (each behind its own switch, off until measured)

| cause (measured) | fix | switch | state |
|---|---|---|---|
| commit exhaustion (earlier crashes, 355-642 MB left) | COOL's residency admission | `VICTORY_RESIDENCY` | built; churn fixed, to be rebuilt |
| card over budget, PC RAM full (10:23 crash) | layer's optional card copies follow the budget; window growth | `VICTORY_VRAM_BUDGET` | being written |
| stalls: per-object MakeResident and fence wait on the recording thread (90.8 s in 10 min) | batch residency; pool staging | `VICTORY_ALLOC_BATCH` | next |
| bake reads unfinished textures (waitress specks) | exact bake inputs | `VICTORY_BAKE_EXACT_INPUTS` | built, no regression |
| glow: the ambient stand-in feeds back on itself | cap its gain | (`VICTORY_AMBIENT`) | to test |
| 349 RT resolve programs run with rays off | COOL's `left_out` | — | to port |
| first visit to an area: new pipelines compiled on the spot (compute up to 2.5 s each in the chase) | at start, translate and compile every compute program in shaders.rpf in the background (compute has no graphics state); graphics pipelines keep filling the library as areas are played | — | to write |
| VRAM_BUDGET gave back hot card copies: fps halved (7.4 against 14.7) | rejected; the gate must follow physical RAM / the shared total, not the card budget | `VICTORY_VRAM_BUDGET` | rejected, rethink |
