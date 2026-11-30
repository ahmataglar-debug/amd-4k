# AGENTS.md — VIctory-AMD-4K Engineering Log & Agent Playbook

This document is the single source of truth for AI agents and contributors working on the **Ryzen 5 7500F + RX 6700 XT (12 GB VRAM) + 32 GB RAM** tuned fork (`Play-7500F-6700XT.cmd` / `scripts/play-7500f-6700xt.ps1` / `victory_live_6700xt.cfg`).

Read this file **before** changing any GPU, HLE, descriptor, memory, or launcher code so previously solved crashes and regressions are never reintroduced.

---

## 1. Target Hardware & Build Workflow

- **Target Hardware:** AMD Ryzen 5 7500F (6c/12t Zen 4), AMD Radeon RX 6700 XT (RDNA 2, 12 GB VRAM; DXGI local budget ≈ `10.87–11.47 GB`), 32 GB DDR5 RAM, Windows 11.
- **Target Profile:** Xbox Series S (`--console series-s`, internal `1280x720`, output `1920x1080 SDR`) via `Play-7500F-6700XT.cmd` → `scripts/play-7500f-6700xt.ps1` + hot-reload `victory_live_6700xt.cfg`.
- **CI-Only Build:** The dev machine has **no local Rust/MSVC toolchain** (`cargo`/`cl`) and **no Python**. All compilation, linting, and tests run on GitHub Actions (`windows-latest`):
  - `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
  - `cargo test --workspace --locked`
  - `cargo test --workspace --all-features --locked -- --test-threads=1`
  - `cargo build --release --locked --target x86_64-pc-windows-msvc -p victory`
  - Compiler flags include `-C target-cpu=znver4`, `unsafe_op_in_unsafe_fn = "deny"`, `unused_must_use = "deny"`, and `xtask` policy/switch checks.
  - **Rule for agents:** Always audit full `git diff` manually for Rust 2024 borrow/move ergonomics, `#[cfg(not(windows))]` stubs, `#[cfg(feature = "diagnostics")]` gates, and clippy warnings before asking the user to push.
- **Log Analysis on Windows:** Use PowerShell (`[System.IO.File]::ReadAllLines(...)` + `Write-Host`). Never mix `Get-Item` and `Select-String` in the same pipeline (table formatter hides output).

---

## 2. Protected Files & Non-Negotiable Guardrails

1. **NEVER modify upstream baseline files:** `Play-AMD.cmd`, `scripts/play-amd.ps1`, `victory_live.cfg`.
2. **NEVER un-skip RT compute shaders:** Keep `VICTORY_KEEP_ACTIVATE_RAYS='0'` and `VICTORY_SKIP_COMPUTE_NAMES='CS_RaytracingResolve,CS_RTDistantShadow,02384a60fda6f2d0'`. Enabling them causes 150+ multi-second AMD RT PSO compiles (33 → 13 FPS) and 16×16 white probe boxes on faces.
3. **NEVER disable `VICTORY_KEEP_FREED='1'` or drop `bury_lag` below `16` on RDNA 2:** Releasing texture pool blocks / window buffers immediately back to WDDM causes stale shader reads and `0x887A0006` GPU page-fault device removals on RX 6700 XT.
4. **NEVER enable `VICTORY_ENHANCED_BARRIERS='1'` by default:** Triggers `0x80070057` mirror reflection crash. Keep `0` in Modes 1 & 2 (Mode 3 is reserved for testing).
5. **NEVER enable `VICTORY_LAND_ASIDE='1'`, `VICTORY_ASK_SPREAD='1'`, or `High` thread priority:** Caused `0x887A0007` loading-screen GPU reset.
6. **NEVER set `VICTORY_TEXTURES_IN_PC='1'` blindly during scene load:** Spills 31k+ textures (`4.34 GB`) over PCIe and tanks framerate.
7. **NEVER set `texture_sweep_vram_pct >= texture_room_pct`:** Setting `room=92 / sweep=93` created a VRAM deadlock (`room() == false` while `let_go_idle()` never ran → 72k textures stuck waiting). Keep `room=94 / sweep=86` (and `resource.rs` enforces a hard clamp `sweep <= room - 2`).
8. **NEVER set `VICTORY_CARD_AWAKE='0'` on AMD RDNA:** Between the ~22 submissions/frame, AMD's driver drops GPU clocks to idle MHz, inflating GPU work time from ~26–35 ms to `45–51 ms`.
9. **NEVER cap `VICTORY_MAX_PRELUDES` below `~180`:** Live gameplay actively holds `114–175` preludes across in-flight command lists; capping to `32` caused ~100 `CreateCommandAllocator` calls/frame (`prel = 13.6–14.4 ms/frame`).
10. **KEEP `VICTORY_SHADER_KEY='source'`** unless intentionally re-warming the 25,694-shader disk cache.
11. **KEEP `CLAUDE.md` gitignored.**

---

## 3. Chronological History of Completed Changes

### Phase 1 — VRAM Stability, Upload Pool & Copy-Back Cut (`9d13d3a`)
- Added `SetResidencyPriority` HIGH (`VICTORY_RESIDENCY_PRIORITY=1`) for render targets, DSVs, and UAVs (PR #1944).
- Added `VICTORY_POOL_NO_GROW=1` so texture pool blocks respect DXGI VRAM budget instead of growing past 100% (`14.2 GB / 10.6 GB` overflow fixed).
- Ported RAZDA4A-XEN `UPLOAD_POOL`, `clear_keep_cap` ref-drop order, fence-safe `retire`, and spare chunk trimming.
- Cut CPU copy-back overhead from `~21 MB/frame` → `~0.5 MB/frame` via `VICTORY_GPU_BACK_MAX_KB=1024`, `VICTORY_WC_NO_BACK=1`, `VICTORY_WC_NO_BACK_MIN_KB=256`.
- Skipped `02384a60fda6f2d0` decal-defrag compute pass.

### Visual, Lighting, Night & Texture Fixes (`b46a212`, `fb36977`)
- **`VICTORY_ROOM_REAL=1`** (256 MiB margin) + **`VICTORY_FULL_HOLES=1` (`FillMode::HolesOnly`)** for instant VRAM hole filling without spilling to PCIe.
- **`VICTORY_SHADOW_POOL_SMALL=1`** small-buffer retention + `let_go_idle` skip-gone fast sweep (`let_go_idle` max dropped from `233 ms` → `8.3–9.5 ms`).
- **Lighting & Night fixes:** `VICTORY_LONG_LOOPS=1` (BRDF +40–50% indirect GI), `VICTORY_MIRROR_AMBIENT=1.0`, `VICTORY_AMBIENT_LEFTOVER` hue filter (eliminated violet night grass), +5 character decoration bake shaders (fixed rainbow skin/clothes).

### Phase 2 — CPU Lock & Hot-Path Optimizations + English Launcher (`05337c8`, `42328f9`)
- `VICTORY_FAULT_UNLOCKED=1`, `VICTORY_FAULT_ASK=0` (lock-free write-fault opening).
- `VICTORY_PLANE_SAME=1`, `VICTORY_PLANE_PIN=0` (plane dedup).
- `VICTORY_BURY_ASIDE=1` (async deferred resource retirement).
- 64-bit dynamic descriptor slot bitset (`DynamicBits` in `crates/victory-gpu/src/descriptor/host.rs`) + `VICTORY_DESC_TEMPLATE=1`.
- Batched `list.rs::recycle()`, `VICTORY_RUNS_AVX2=1` (`shadow.rs`).
- Translated launcher menu & HUD banners to English for GitHub users.

### Stutter & Streaming Package — Round 1 (`6b786b6`)
- **`VICTORY_WAIT_RESIDENT=textures`** (`crates/victory-gpu/src/host.rs`): Plain buffers (`upload`, `shared`, `mapped_card`, `uav`) skip synchronous `MakeResident + mapped()` waits while textures/pools keep full residency waits. **Result:** `17,000 waits / 10,347 ms` → **`1,000 waits / 1,270 ms` (-88%)**, `[shared=0 mapped_card=0 uav=0]`.
- **Batched `XMemMapPhysicalPagesScatter` + `VICTORY_MAP_SAME=1`** (`crates/victory-hle/src/modules/xmem.rs`): Batches `n > 1` scatter remaps even with `VICTORY_MAP_THREADS=1`, skips no-op remaps before acquiring mapping locks, and runs inline fast-path when `side_by_side() <= 1`.
- **`VICTORY_STAGE3_UNPIN_AFFINITY=1`** (`crates/victory-hle/src/modules/kernel.rs`): Virtualizes `SetThreadAffinityMask` / `SetThreadGroupAffinity` / `SetThreadIdealProcessor(Ex)` so Windows spreads title threads across 6C/12T Zen 4 without colliding with `VICTORY_LANE_CORE=1`.
- **`O(1)` 10-bit MSB Huffman LUT + atomic enabled bitset** (`crates/victory-formats/src/xma.rs`, `crates/victory-hle/src/modules/audio.rs`).
- **Unified gameplay PSO frame cap** (`VICTORY_GAMEPLAY_PSO_FRAME_MS=14` in `crates/victory-gpu/src/pipeline/make.rs`).
- **VRAM deadlock guard + streaming tuning** (`crates/victory-gpu/src/resource.rs`, `victory_live_6700xt.cfg`, `scripts/play-7500f-6700xt.ps1`): Hard clamp `sweep <= room - 2`, `texture_room_pct=94`, `texture_sweep_vram_pct=86`, `VICTORY_BAKE_TEXTURES_MS=80` (eliminated `1.44 s` `PS_DecorationBlend` freeze), `VICTORY_TEXTURE_AWAY_MS=10000` (cut unmapped NULL slots from **`7,542` → `12`**, **-99.84%**), `DescriptorCopyBatch::CAP` `64 → 128`.

### Stutter & GPU Clock Package — Round 2 (`1e9a7bc`)
- **Broke `33 ms/frame` global mapping-lock convoy:**
  - `crates/victory-gpu/src/texback.rs`: Fast-path `ticket.valid` check + `title_memory_reading_range(at, size)` instead of global `title_memory_reading()`.
  - `crates/victory-hle/src/modules/xmem.rs`: `change()` computes `[lo, hi)` (including overlapping larger views) and calls `title_memory_remapping_range(lo, hi - lo)` instead of global `title_memory_remapping()`.
  - **Result:** `TB_WAIT` (`waiting for the mapping locks`) dropped from **`30.1–33.1 ms/frame` → `0.0–0.9 ms`**.
- **Fixed RX 6700 XT downclocking (`VICTORY_CARD_AWAKE='0' → '1'`):** GPU working time dropped from **`45–51 ms` → `20.7–38.7 ms`**.
- **Fixed prelude allocator thrash (`VICTORY_MAX_PRELUDES='32' → '192'`):** `prel` dropped from **`13.6–14.4 ms/frame` → `1.1–1.4 ms/frame` (-90%)**; `behind` thread dropped from **`46–61 ms` → `19.3–33.7 ms` (-48%)**.
- **Gameplay texture staging cap + `VICTORY_HEAP_RECHECK='0'` + `VICTORY_KEEP_SHOWN='2'`:** Added `VICTORY_TEXTURE_GAMEPLAY_STAGE_MS=12` / `VICTORY_TEXTURE_GAMEPLAY_STAGE_MB=48` (`frame >= 240`) in `crates/victory-gpu/src/draw.rs`; `VICTORY_HEAP_WORKER` dropped from **`69–80 ms` → `32–41 ms`**.
- **Full-rate RDNA ARX `mix4` hash/compare compute shader** (`crates/victory-gpu/src/host.rs` + `crates/victory-gpu/src/host/torn.rs` scalar & AVX2): Eliminated quarter-rate `imul32` on ~450 GPU hash/compare dispatches/frame.
- **6C/12T thread balance + submission batching:** `VICTORY_JOIN_PARTS='12'`, `WIDE_THREADS='3'`, `LAND_THREADS='2'`, `PIPELINE_WORKERS='2'`.

### Async Recording (`THIN=1`) + 128-bit `FreshTable` + `HeapWorker` 1x/Frame Package (`b0df4d0`)
- **Measured `VICTORY_THIN=1` test run (`04:03` log):** Zero crashes, `0 left in the middle`, GPU busy climbed to **`65–69%`** (`nothing of ours queued` dropped to **`13.3 ms`**), `TexLock = 0.0–0.9 ms`, `prel = 1.1–1.4 ms`, opening FPS **`21.3–22.4 FPS`**. However, it revealed 3 exact remaining bottlenecks:
  1. `VICTORY_LATE_WAIT_LISTS='96'` (`192` in-flight cap) triggered **`3.3 ms/frame` synchronous GPU settles** (`192 lists in the air 0.8`) with `203` lists/frame under `THIN=1`.
  2. `VICTORY_THIN` spent **`143–172 ms` CPU/frame** (`36–43 ms` wall-clock on 4 threads) + **`descriptor records = 14.5–19.5 ms/frame`** (`84,303` draw-table slots) because `fresh_tables` was keyed by ring-buffer `table` address, causing constant cache misses across identical tables.
  3. `VICTORY_HEAP_WORKER` still spent **`32–41.4 ms/frame`** because both `early_textures` and `heap_buffers` called `heap_worker::kick()` in the same frame, plus `due_cap = 2048`.
- **Implemented fixes:**
  - `crates/victory-gpu/src/draw.rs`: Upgraded `RecordHash` to 128-bit and made `fresh_tables` **content-addressed across ring-buffer `table` addresses** (`(host.id(), n, h0, h1)` for `n <= 64`, with `orig_table` + `tex_mask` cross-table bindless mirroring + initial-fill readiness recording so the 2nd draw hits O(1)). Lowered `on_worker_pass` `due_cap` `2048 → 1024`.
  - `crates/victory-gpu/src/heap_worker.rs`: Gated `kick(heap)` to at most **once per frame** (`LAST_FRAME` atomic), eliminating double-passes on `victory-heap`.
  - `scripts/play-7500f-6700xt.ps1` + `Play-7500F-6700XT.cmd`: Promoted `VICTORY_THIN='1'` + `VICTORY_THIN_THREADS='5'` to Modes 1 & 2 (Mode 4 is now `THIN=0` fallback), raised `VICTORY_LATE_WAIT_LISTS='96' → '256'`, and raised `VICTORY_ALLOCATOR_TRIM_S='90' → '300'` (eliminates +302 allocator trim storms every 90s).
- **Measured result (`b0df4d0`, `04:21` `victory_live_6700xt.log`, `THIN=1/5t`, `LATE_WAIT_LISTS=256`):** zero crashes; `VICTORY_HEAP_WORKER` **`12.1–23.5 ms`** in gameplay (was `32–41 ms`: solved by the 1×/frame gate); `512 lists in the air` **`0.0`** on every frame line (the `3.3 ms` list-cap settles are gone); `alloc_trims` **~−90%** (`0/0` on 57 of 60 memory lines); outdoors **`20–29.7 FPS`** typical/peak (dips to `12.5–15 FPS` in dense streets), indoors **`60.8–62.4 FPS`**. Remaining bottlenecks it exposed:
  1. **`title memory read (by a fill of upload memory)` settles:** `0.1–0.5` settles/frame costing **`1.2–13.0 ms/frame`** of submitting-thread GPU waits (`01:19:33` `13.0 ms`, `01:19:38` `12.6 ms`, `01:21:06` `9.1 ms`), matching `0.07–0.48 submissions refused and waited` in the `VICTORY_CARD_STEPS=2` line while `~75–151` table-CBV fills/frame *were* done on the card.
  2. **`VICTORY_THIN` `170–259 ms` CPU/frame** (`40–52 ms` wall-clock on 5 threads; `143–172 ms` on 4 threads in `04:03`) and **`descriptor records` `12–17.9 ms/frame`**.

### Card-Side Root-CBV Fills + `tex_epoch` + `TemplateTable` + 4 THIN Threads (`2f53b76`)
- **Task 1 — root cause of the `a fill of upload memory` settles** (`crates/victory-gpu/src/host.rs`, `host/card_steps.rs`):
  - `HostList::fill_scratch` (root constant buffers not 256-byte aligned on the host, `draw.rs::root_view`) deferred its fill with `Step::Fill(.., None)` into plain `D3D12_HEAP_TYPE_UPLOAD` scratch. The card cannot write upload memory, so `card_steps::plan` **always** refused such a fill (`"a fill of memory the card cannot be given the bytes of"`) whenever its source (the title's constant ring, inside the 174 MB heap the skinning passes declare written whole) touched flights' declared writes → `late_blocked` → `WHY_READ` → `relay_wait`/`settle`. Table-slot CBVs (`defer_constants`, `FillTo::Slot`) were already taken, which is why only some submissions waited.
  - **Fix:** with `VICTORY_CARD_STEPS=2`, `fill_scratch` carves its fill from **card-writable shared upload memory** (`HostList::card_fill_at`: 64 KiB pieces from `UPLOAD_POOL` via `upload_as(.., shared=true)`, 256-byte aligned, held in `Deferred::card_fill` + `uploads`) and records `Step::Fill(.., Some(FillTo::Buffer(buffer, offset)))`. `FillTo::Buffer`/`To::Buffer` now carry the destination offset; `card_steps::record` copies to `(buffer, offset)`. The card copies the bytes from the host copy in flight order exactly like table-CBV fills, so the CBV reads the same value the CPU would after the wait (no stale CBV reads). Stage `0/1`: unchanged CPU path.
  - **Hardening:** `defer_fill_buffer` only marks a buffer card-writable if `Deferred::uploads` holds it as `shared` (a live `card_steps` switch between `upload()` and `defer_fill_buffer()` can no longer point a card copy at upload memory). `Deferred::card_fill` is cleared before `give_uploads` in `clear_keep_cap` (pool `references()==1` check) and in `Drop`.
  - **Test:** `card_steps::tests::fills_into_card_writable_scratch_land_at_their_offset` (GPU-gated like the other host tests): carving/alignment/shared kind, and a `record` level landing bytes at two offsets of one piece.
- **Task 2a — `HostList::tex_epoch`** (`host.rs`, `host/place.rs`, `draw.rs`): a second epoch bumped by `changed_something()` (texture transitions/settles, twins, alias copies, reset, our passes) but **not** by the new `changed_title_memory()` (title buffer copies `defer_copy`, `defer` Run steps, copies at their place). Texture reads do not depend on title memory written mid-list (`texture::upload_from` brings a texture up to date once per list via `first_use`). `FreshTable` gains `tex_only` (set by `reread` when every non-CBV entry read is a texture SRV); its readiness is judged by `ready_epoch(list, tex_only)`. New tables start conservative (`tex_only=false`); buffer tables keep the full `epoch`. `ListViews` per-view readiness, `targets_ready_epoch` and `depth_ready` are unchanged (full `epoch`).
- **Task 2b — `TemplateTable` CBV-delta reuse** (`draw.rs`, `descriptor/host.rs`, `descriptor.rs`), gated by `VICTORY_DESC_TEMPLATE` (default on; `desc_template()` is now `pub(crate)`) + `VICTORY_LIST_VIEWS`:
  - `TableGroup::cbv_mask` (descriptors `< 64` declared CBV and nothing else). For `n <= 64`, `cbv_mask != 0`, `!has_uav`, no indexed selection: `template_key(host.id(), n, cbv_mask, words)` hashes every slot but the CBVs (128-bit `RecordHash`).
  - On a `FreshTable` miss whose non-CBV slots all came from this thread's `ListViews` (or were null), the miss records `TemplateSlot`s (ListViews CPU handle, raw-twin handle, kept resource) — only if the cache's **generation** and `TEXTURE_VIEW_EPOCH` did not change during the miss.
  - On a template hit: validity = same `State::recording`, same `ListViews` generation (global counter, bumped on create / `reset` / fill-up clear / in-place texture-view rebuild, so a stale or other thread's cache handle is **never** copied), `!is_stale(..)`, same `TEXTURE_VIEW_EPOCH`. Then `host.dynamic(n)`, `HostHeap::make_from_template` → `DescriptorCopyBatch` (flushed while the cache is borrowed) for non-CBV slots, `draw::table_constant` (shared with the miss path: port-5 in-place raw CBV or `scratch_held` + `defer_constants`) for CBV slots, cross-table `slot_tabled`/`texture_slot_tabled`/`mirror_after` like a `FreshTable` cross-table hit, readiness via the template's `(epoch, tex_only, ready)` or `reread`, and a `FreshTable` is recorded for the full key. Invalid templates are dropped; `template_tables` is cleared with `fresh_tables` in `tables_done` (cap `4096`/list).
  - New frame line: `descriptor tables per frame made from a template of their slots but the constant buffers (VICTORY_DESC_TEMPLATE): X, templates kept Y`.
  - **Test:** `draw::record_hash_tests::a_template_is_keyed_by_all_but_its_constant_buffers`.
- **Task 3 — `VICTORY_THIN_THREADS='5' → '4'`** (`scripts/play-7500f-6700xt.ps1`, label `THIN=1/4t` in `Play-7500F-6700XT.cmd`): on the 6C/12T 7500F a fifth recording thread contends via SMT with `behind`, the relay, `victory-heap` and title threads (`143–172 ms` THIN CPU at 4 vs `170–259 ms` at 5).
- **What to look for in the next log:** `title memory read … a fill of upload memory` → `0.0`; `submissions refused and waited` → ~`0.0`; the new template line > 0; `descriptor records` and THIN CPU/frame down. If a CBV ever looks stale, A/B with `VICTORY_CARD_STEPS=1` (root-CBV fills back on the CPU) and `VICTORY_DESC_TEMPLATE=0` (templates off).
- **Measured (`2f53b76`, `11:45` local / `08:41–08:45Z` `victory_live_6700xt.log`, 3.5 min, `THIN=1/4t`):** zero crashes and no gameplay ERROR (the WARNs are startup/loading `device`/`port_descriptors`/`descriptor::host` lines, plus one `residency` pressure line, see Target 2 below). `TemplateTable` `3,200–5,237` hits/frame; `TexLock`, `alloc_trims 0/0` and `512 lists in the air 0.0` stay solved; GPU `82–91%` busy at peak outdoors (`22.4–24.5 FPS`, `6,654–10,446` draws). Four stutter sources remained, `7.5–18 FPS` (`55–133 ms/frame`) at the worst:
  1. `0.2–0.42` card-step refusals/frame → `title memory read … a fill of upload memory 0.4` → **`4.4–10.2 ms`** waits for the card. The release build did not say which check refused (`refused(why)` was diagnostics-only).
  2. Shared shadow pool: `hit=1,870,211 miss=35,114 (64K=24,876) trim=28,046`, pool only `33–360 MB` of `VICTORY_SHADOW_POOL_MB=768`; `upload_pool=0 MB`.
  3. `descriptor records` **`15–22 ms/frame`** (`making 9.3–13.75 ms`: ~`16,000` slots made/frame, `9,674` object views + ~`6,400` nulls; ~`14,300` no-view records skipped as already null); port 7's submit lane waited **`1.4–10.7 ms`** for the round.
  4. `VICTORY_THIN` **`231–278 ms` CPU/frame** (`46–61k` list calls, ~`4.6 µs` each) and **`89–117 ms`/frame with nothing queued while the title had not submitted** (`131.7 ms` idle @ `08:45:01`).

### Stutter Round 3 — Refusal Reasons, Coalesced Card Reads, Commit-Only Pressure (Current Push, on `2f53b76`)
- **Target 1 — card-step refusals** (`crates/victory-gpu/src/host/card_steps.rs`, `host.rs`):
  - **Always-on refusal counters:** `WHY_NOT` (every reason string of `plan`, `holder`, `lay_out`, `take_steps`, `card_steps`, each with a short name) + `REFUSED_BY` (fixed `AtomicU64`s, no lock, no allocation on the submit path). The `steps done on the card … submissions refused and waited` line now ends with `(by the check that refused: <name> <per frame>, …)` whenever any refused. Test `every_refusal_is_counted_by_name` scans the file's own `Err("…")`/`ok_or("…")` literals so a new check cannot go uncounted.
  - **A wait that was never counted:** when `blocked_by` said the submission was in the way but `plan` took nothing (a copy at its place in a list, `Step::Placed`, waits; its steps are not "asked"), `card_steps` returned `None` without counting, and the submission waited anyway. Now counted as `nothing taken (a copy at its place)` (so `submissions refused` may read a little higher than before — it is now complete).
  - **Coalesced reads into the 4 MiB buffer between (`lay_out`):** root constant buffers are read as **64 KiB** each (`draw.rs::root_view`: a root view has no size) at ring places a few hundred bytes apart, and every distinct `(host copy, src, len, level)` was its own 64 KiB place: ~64 root fills in one submission filled `BETWEEN` and refused it (`too much at once`). Reads of one host copy on one level that overlap or touch are now **one run** (each read at its offset inside it): 100 ring fills take `64 KiB + 99×256 B` instead of `6.4 MiB`, and the card copies those bytes once. Correctness: within a level every read precedes every write (`record`) and no step of a level writes what another reads (`plan`), and runs only merge overlapping/touching ranges, so a run holds exactly the bytes its reads read. Descriptor-slot fills (`To::Slot`, CBV views need 256-byte alignment) keep a 256-aligned run of their own as before; `To::Buffer`/`To::Copy` destinations are filled by `CopyBufferRegion`, which needs no alignment. Tests: `overlapping_reads_are_read_once`, `root_constant_buffers_of_the_ring_fit`, `reads_of_any_kind_are_laid_out_well` (randomized invariants).
  - **`HostList::card_fill_at` piece reuse:** a 64 KiB root fill took a fresh 64 KiB piece and *replaced* the half-used one, so small/large/small fills each took another piece from `UPLOAD_POOL`. The new piece now replaces the current one only if it has more room left. Test: `fills_into_card_writable_scratch_land_at_their_offset` (extended).
- **Target 2 — shadow pool `64K` miss storm** (`crates/victory-gpu/src/residency.rs`, `shadow.rs`):
  - **Root cause (log line `08:42:37`):** `host memory pressure` entered on **available commit `4005 MiB`** with **`9786 MiB` physical RAM free**, and never cleared (exit needs `≥ 6 GiB` commit while the title holds ~`24 GB` private). `shared_pool_limit()` then capped `SPARE_SHARED` at `384 MiB` instead of the configured `768 MiB` for the rest of the session: trims start exactly there (`trim=115` → `28,046`) and track the `64K` misses (each a `CreateCommittedResource`). The pool is system RAM (`D3D12_MEMORY_POOL_L0`), so VRAM plays no part; halving it gave no commit back because the same buffers were re-created moments later.
  - **Fix:** `residency::physical_ample()` (last 1 Hz sample `≥ 4 GiB` free physical RAM, not a 16 GiB host). `shadow::configured_pool_limit()`: under `pressured()` with ample RAM (commit-only pressure) the configured `VICTORY_SHADOW_POOL_MB` stays; with little RAM free it is `384 MiB` as before; `critical_commit()` (`< 1.5 GiB` commit or an `E_OUTOFMEMORY`, sampled every 32 ms) still caps it at `256 MiB` on the next buffer given back. Bounded by the configured size, so `GPU shared` cannot grow past it. Tests: `commit_pressure_alone_keeps_the_pool_asked_for`, `ample_physical_ram_is_above_the_pressure_line`.
  - `upload_pool=0 MB` is the list upload pool (`UPLOAD_POOL`, separate from `SPARE_SHARED`), drained as fast as it is refilled; the `card_fill_at` fix above cuts its 64 KiB demand. Its `48 MiB` pressured budget was left alone.
- **Target 3 — descriptor `making` (evaluated, no code change):** `sync_heaps` already skips no-view records in slots that show none (`shows_none`, ~`14,300`/frame), leaves table slots to their draws (`copied_tabled`) and makes the rest on the `victory-records` pool. What remains is real work per record: `HostHeap::mirror` → `make_twinned`/`null_view` + `CopyDescriptorsSimple`, `note_buffer` (strides, spans), `queue_texture` (per-heap `textures` mutex) and `keep`/`retire`. No redundant null→null write or duplicate copy was found that can be cut without risking NULL-slot regressions or races with `VICTORY_THIN`/`TemplateTable`. Next step needs a per-kind split of `making` (objects vs nulls vs `textures`-lock wait) before changing it.
- **Target 4 — 6C/12T starvation (evaluated, launcher unchanged):**
  - `VICTORY_PIPELINE_LOWEST` does the opposite of "yield more": with `0` pipeline workers already run at `THREAD_PRIORITY_BELOW_NORMAL` (below every title thread); `1` (the default when unset) drops them to `LOWEST`, under the below-normal streaming/sweep/texstore threads, which would only delay `first bind` compiles (`4,338` this run, `VICTORY_PIPELINE_WAIT_MS=35`). Keep `0`.
  - `VICTORY_THIN_THREADS`, `VICTORY_WIDE_THREADS`, `VICTORY_PIPELINE_WORKERS` were not changed: this log cannot separate "title threads starved" from "title waiting on its own pacing" (the submitting thread waited for the card only `0.0–6.7 ms`). A/B them one at a time in Mode 2 (e.g. `VICTORY_THIN_THREADS=3`, then `VICTORY_VIEW_THREADS=4`, which sizes both the `victory-records` pool, 6 by default, and the `victory-views` pool, 4) and compare `nothing of ours queued … title had not submitted` and THIN CPU/frame.
- **What to look for in the next log:** the `(by the check that refused: …)` suffix names the remaining refusals; `too much at once` should be gone. `shadow buffer pool … trim=` should stay near its value at the first `host memory pressure` line, `64K` misses should flatten, and the pool should be allowed to grow toward `768 MB`. If `critical_commit` is ever reached, trimming to `256 MiB` there is expected.

### Stutter Round 4 — `BEHIND_PLACED` Cut + Severe Foliage/Tree Flicker Fixes (Current Push, on `265f329`)
- **`265f329` verification (`09:14–09:16Z` city run):**
  - Round 3 Target 2 (`residency::physical_ample` + `configured_pool_limit`) completely stopped the `64K` shadow-pool miss storm after warm-up (`64K` misses held flat at `11,347` across `09:16:22..34`, pool steady at `733–767 MB`, `98.3%` hit rate; outdoors reached **`30.7–30.9 FPS`** at `99%` GPU busy!).
  - Round 3 Target 1 (`lay_out` + always-on refusal counters) eliminated `too much at once` (`0.00`) and revealed that **100.00% of all remaining `card_steps` GPU stalls (`4.4–11.1 ms/frame`, sum `21.33` across 110 logged seconds)** were ONE check: **`behind a copy at its place` (`BEHIND_PLACED`)**!
- **City stutter fix — `BEHIND_PLACED` same-list cut (`crates/victory-gpu/src/host/card_steps.rs`, `host.rs`, `list.rs`, `draw.rs`):**
  - Root cause: `card_steps::cut_for` can only split *between* `HostList`s (`place(reader) >= place(placed) + 1`). When a title command list recorded `CopyBufferRegion` (`Step::Placed`) and a later draw/fill (`Step::Fill`) in the **same** `HostList`, `cut_for` returned `None`, causing `card_steps` to refuse with `BEHIND_PLACED` and stall the submit thread `4.4–11.1 ms` waiting for all flights on the GPU.
  - Fix: `list::cut_after_placed` (active when `host::cut_placed_lists()` — `VICTORY_RELAY=2` + `VICTORY_CARD_STEPS>0` + `VICTORY_PLACED_ORDER=1` — and `queue::cuts()` are on) closes the current `HostList` right after `place_copy`, pushes it to `list.earlier`, opens a fresh `HostList`, and calls `draw::State::replay(host)`. `buffer_copy` drops its `&HostList` borrow before cutting (zero aliasing UB). Now `card_steps::cut_for` splits cleanly right behind `Step::Placed` with zero GPU wait!
  - Cross-flight safety fix in `draw::State::replay`: clears `fresh_tables` and `template_tables` on a cut so the new `HostList` never binds a `FreshTable` whose constant-buffer scratch lived in the earlier `HostList` (which can land and recycle first when `cut_for` or `WaitRegMem` splits them across flights).
- **Severe bush/tree foliage flicker & city RT/thread fixes (`scripts/play-7500f-6700xt.ps1`):**
  - `VICTORY_KEEP_SHOWN`: `'2'` → `'1'` (upstream `play-amd.ps1` default). `'2'` kept `250,073` completely unrelated 2D texture rewrites (`Kin::Other`) showing the old wrong texture in rewritten bindless slots — #1 cause of alpha-clip bush/tree leaf flickering during city streaming.
  - `VICTORY_GUARD_HOT`: `'50'` → `'0'` (matches `play-amd.ps1`). 50 ms unguarded rest windows on hot CPU-written buffers delayed foliage/instance/transform updates.
  - `VICTORY_SKIP_COMPUTE_NAMES`: added `CS_RaytraceVBuffer_RayBinning,CS_ScreenProbes_TraceRays` (matching `play-amd.ps1`, keeping `02384a60fda6f2d0` and keeping `CS_ScreenProbes_ActivateRays` running) so unresolved ray-probe passes stop wasting GPU compute and polluting probe buffers.
  - `VICTORY_TITLE_PRIORITIES`: `'0'` → `'1'` (matches `play-amd.ps1`, letting GTA VI's main/render threads keep priority on 6C/12T).
  - `VICTORY_JOIN_PARTS`: `'12'` → `'8'` (matches `play-amd.ps1`, avoiding `40.9 ms` `behind` thread / `93 MB` copy spikes that stalled present `27.2 ms`).

### Phase 3 — Native AMD FidelityFX FSR 3.1.6 Frame Generation + 1-Click Toggle (Current Push, on `743a7fb`)
- **`743a7fb` verification (`09:38–09:42Z` city run):**
  - `list::cut_after_placed` completely eliminated ALL `card_steps` refusals and GPU waits (**`0.00` refusals, `0.0 ms` `waitGPU`, `0.0` settles** across the entire 3.5-minute run! `behind` thread dropped `31–40.9 ms` → **`17.4–26.6 ms`**).
  - City outdoor native rate reached **`24.9–27.0 FPS`** at `7,153–8,192` draws (`86–91%` GPU busy) and **`13.0–19.0 FPS`** in the heaviest `10,406–13,218`-draw downtown streets (matching/beating `RAZDA4A-XEN` Wave 15's 6-core Ryzen 5 native benchmark of `16.3–17.0 FPS` at 10k+ draws). Remaining downtown dips are pure 6C/12T CPU translation volume at `12k–13k` draws (`THIN` `235–264 ms` across 4t).
- **Native AMD FidelityFX FSR 3.1.6 Frame Generation (Release + Diagnostics, Series S 720p→1080p & Series X):**
  - Ported upstream `MTrv0/VIctory-AMD-UM` native FidelityFX provider & Frame Generation stack (enabled in release builds as well as diagnostics, and compatible with `VICTORY_THIN=1` via `list::thin::for_external`):
    - `crates/victory-gpu/src/external.rs`, `crates/victory-gpu/src/framegen.rs`, `crates/victory-gpu/src/framegen/camera.rs`
    - `crates/victory-hle/src/modules/fidelityfx.rs` (+ `victory-hle/Cargo.toml` & `modules/mod.rs`)
    - `crates/victory-gpu/src/host.rs` (AMD proxy `IDXGISwapChain3` with tearing fallback, HUD-less capture before F1/panel overlays, `Present(1, 0)` pacing, `VICTORY_FG_SENT_AHEAD`, `METER_SHOWN_FPS_TENTHS` + window caption)
    - `crates/victory-gpu/src/draw.rs` + `pipeline/host.rs` (`HostPipeline::over` UI-layer capture + `external_compute`)
    - `crates/victory-gpu/src/host/menu.rs`: 1-click **`AMD FSR 3.1 FRAME GEN`** toggle in F1 settings menu + dual `FG: XX.X (NAT: YY.Y)` top-left HUD.
    - `apps/victory/src/run.rs`: activates `fidelityfx::use_host_dir` whenever `VICTORY_FIDELITYFX_DIR` is set alongside `VICTORY_FIDELITYFX_FRAMEGEN=1/4` or `VICTORY_FSR_PC=1` (intercepts `amd_fidelityfx_loader_xbox.dll` directly in Series S 720p→1080p mode without requiring 4K mode!).
  - **1-Click Launcher & Signed AMD DLLs:**
    - `Play-7500F-6700XT.cmd` + `scripts/play-7500f-6700xt.ps1`: Mode `1` = Daily Play + FSR 3.1.6 Frame Gen ON (`2x Smooth`), Mode `2` = Daily Play Pure Native (FG OFF), Mode `3`/`4` = Diagnostic FG ON/OFF, Mode `5` = `THIN=0` fallback, Mode `f1` = honors F1 menu's saved `VICTORY_FIDELITYFX_FRAMEGEN` setting on restart!
    - Official AMD-signed FidelityFX SDK v2.4.0 DLLs (`amd_fidelityfx_upscaler_dx12.dll` + `amd_fidelityfx_framegeneration_dx12.dll`) stored locally in gitignored `fidelityfx/` (auto-downloaded by launcher if absent).

---

## 4. Current Measured Baseline (`2f53b76`, `08:41–08:45Z` `THIN=1/4t` run — pre-Round-3 push)

| Metric | Round 1 (`6b786b6`, `03:32`) | Round 2 `THIN=0` (`03:54`) | Round 2 `THIN=1` (`04:03`) | `FreshTable` push (`b0df4d0`, `04:21`) | `TemplateTable` push (`2f53b76`, `08:45Z`) |
|---|---|---|---|---|---|
| **3D FPS (typical / peak)** | `10.3–20.4 FPS` | `15.5–23.8 FPS` | `15.0–22.4 FPS` (`69%` GPU busy!) | **`20–29.7 FPS`** outdoors (dips `12.5–15`), **`60.8–62.4 FPS`** indoors | `22.4–24.5 FPS` at `82–91%` GPU busy; dips **`7.5–18 FPS`** |
| **GPU Work (`GPUwrk`)** | `45.0–51.0 ms` | `26.2–39.7 ms` | `20.7–38.7 ms` | `29.5 ms` @ `01:19:33` (card ~`72%` busy) | `35.7–38.4 ms` @ `08:45:00–01` |
| **Max GPU Idle Gap** | `28.6–38.8 ms` | `5.5–21.2 ms` | `5.0–19.1 ms` | `7.8 ms` @ `01:19:33` | `14.6–14.9 ms`; `89–117 ms`/frame nothing queued (title not submitting) |
| **Submit Thread (`behind`)** | `45.9–61.4 ms` | `21.3–34.6 ms` | `19.3–33.7 ms` (`prel = 1.1–1.4 ms`) | `34.7 ms` @ `01:19:33` (`prel = 1.2 ms`) | `29–35 ms` |
| **Mapping Lock (`TexLock`)** | `30.1–33.1 ms` | `0.0–8.9 ms` | `0.0–0.9 ms` | `0.74 ms` @ `01:19:33` | solved |
| **`VICTORY_HEAP_WORKER`** | `68.9–80.0 ms` | `27–49 ms` | `32–41 ms` | **`12.1–23.5 ms`** (1×/frame gate: solved) | `15–22 ms` (with `desc`) |
| **Descriptor Mirroring (`desc`)** | `10.0–19.1 ms` | `6.8–19.9 ms` | `11.2–19.5 ms` | **`12–17.9 ms`** (target of `tex_epoch` + `TemplateTable`) | `15–22 ms` (`making 9.3–13.75 ms`; lane waited `1.4–10.7 ms`) |
| **`VICTORY_THIN` CPU/frame** | — | — | `143–172 ms` (4 threads) | **`170–259 ms`** (5 threads: SMT contention → back to 4) | `160–278 ms` (4 threads) |
| **Settles (`lists in air`)** | `0.0 ms` | `0.0 ms` | `3.3 ms` | **`0.0`** (`512 lists in the air 0.0`) | `0.0` |
| **Settles (`fill of upload memory`)** | — | — | — | **`0.1–0.5`/frame, `1.2–13.0 ms`** (Task 1 target) | `0.2–0.42`/frame, **`4.4–10.2 ms`** (Round 3 Target 1) |
| **Shared shadow pool** | — | — | — | — | `64K` misses `24,876`, trims `28,046`, pool `33–360 MB` (Round 3 Target 2) |
| **`alloc_trims`** | — | — | — | **~−90%** (`0/0` on 57 of 60 lines) | `0/0` |
| **VRAM / Free Tex Blocks** | `10.1 / 10.9 GB` | `9.9 / 10.88 GB` | `9.1 / 10.87 GB` (clean, zero deadlock) | `10.07 / 10.84 GB` (clean) | `10.03 / 11.15 GB` (clean); RAM free `8.1–11.1 GB`, GPU shared `6.5–7.8 GB` |

---

## 5. Next Roadmap (After This Push Is Tested)

### Priority 1 — Verify Round 3, Then Remaining Descriptor CPU Work
- Verify Round 3 in the next `victory_live_6700xt.log` (see its "What to look for"). Fix whichever check the new refusal suffix names; if it is `a read-back or value behind a flight` or `two host copies written`, the 64 KiB over-read of root constant buffers is the next suspect (bound it by the pipeline's declared constant-buffer size).
- `desc` still `15–22 ms`: add a per-kind timing split of `sync_heaps` `making` first; then the `tex_epoch` candidates: use `tex_epoch` for `ListViews` per-view readiness of texture entries (`Listed::ready`), and compute `tex_only` on the `FreshTable` miss path instead of after the first re-read.
- Title-side starvation (Target 4): A/B the thread counts listed in Round 3, one at a time.

### Priority 2 — Upstream `MTrv0/VIctory-AMD-UM` Visual & Streaming Fixes
- `d18d8ad9`: upstream `KEPT_SWEEP=120` switch (rebuilds texture slots stuck showing stale textures after lost swaps).
- `e923457e`: upstream `ROOT_REACH_KB=1024` switch (fixes missing vehicle doors/hoods/panels) + AVX2 `bcpack` unpacker + upstream `SEND_STAGE=1` / `PLANE_NOW=1` switches (`VICTORY_`-prefixed there; not read by this fork yet, so not named in full here: `xtask` `documented_switches_are_read`).

### Priority 3 — Phase 3 FPS Multiplier (After Native Stutters Are Flat)
- Port native **AMD FSR 3.1.6 Frame Generation** (`RAZDA4A-XEN` `framegen.rs` + `fidelityfx/*.dll`) for 2× displayed FPS once native frametime variance is tamed.
