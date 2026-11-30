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

### Card-Side Root-CBV Fills + `tex_epoch` + `TemplateTable` + 4 THIN Threads (Current Push)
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

---

## 4. Current Measured Baseline (`b0df4d0`, `04:21` `THIN=1/5t` run — pre-Task 1–3 push)

| Metric | Round 1 (`6b786b6`, `03:32`) | Round 2 `THIN=0` (`03:54`) | Round 2 `THIN=1` (`04:03`) | `FreshTable` push (`b0df4d0`, `04:21`) |
|---|---|---|---|---|
| **3D FPS (typical / peak)** | `10.3–20.4 FPS` | `15.5–23.8 FPS` | `15.0–22.4 FPS` (`69%` GPU busy!) | **`20–29.7 FPS`** outdoors (dips `12.5–15`), **`60.8–62.4 FPS`** indoors |
| **GPU Work (`GPUwrk`)** | `45.0–51.0 ms` | `26.2–39.7 ms` | `20.7–38.7 ms` | `29.5 ms` @ `01:19:33` (card ~`72%` busy) |
| **Max GPU Idle Gap** | `28.6–38.8 ms` | `5.5–21.2 ms` | `5.0–19.1 ms` | `7.8 ms` @ `01:19:33` |
| **Submit Thread (`behind`)** | `45.9–61.4 ms` | `21.3–34.6 ms` | `19.3–33.7 ms` (`prel = 1.1–1.4 ms`) | `34.7 ms` @ `01:19:33` (`prel = 1.2 ms`) |
| **Mapping Lock (`TexLock`)** | `30.1–33.1 ms` | `0.0–8.9 ms` | `0.0–0.9 ms` | `0.74 ms` @ `01:19:33` |
| **`VICTORY_HEAP_WORKER`** | `68.9–80.0 ms` | `27–49 ms` | `32–41 ms` | **`12.1–23.5 ms`** (1×/frame gate: solved) |
| **Descriptor Mirroring (`desc`)** | `10.0–19.1 ms` | `6.8–19.9 ms` | `11.2–19.5 ms` | **`12–17.9 ms`** (target of `tex_epoch` + `TemplateTable`) |
| **`VICTORY_THIN` CPU/frame** | — | — | `143–172 ms` (4 threads) | **`170–259 ms`** (5 threads: SMT contention → back to 4) |
| **Settles (`lists in air`)** | `0.0 ms` | `0.0 ms` | `3.3 ms` | **`0.0`** (`512 lists in the air 0.0`) |
| **Settles (`fill of upload memory`)** | — | — | — | **`0.1–0.5`/frame, `1.2–13.0 ms`** (Task 1 target) |
| **`alloc_trims`** | — | — | — | **~−90%** (`0/0` on 57 of 60 lines) |
| **VRAM / Free Tex Blocks** | `10.1 / 10.9 GB` | `9.9 / 10.88 GB` | `9.1 / 10.87 GB` (clean, zero deadlock) | `10.07 / 10.84 GB` (clean) |

---

## 5. Next Roadmap (After This Push Is Tested)

### Priority 1 — Verify the Current Push, Then Remaining Descriptor CPU Work
- Verify Task 1–3 in the next `victory_live_6700xt.log` (see "What to look for" above). `tex_epoch` + `TemplateTable` are implemented (Current Push); if `desc` stays > 10 ms, next candidates: use `tex_epoch` for `ListViews` per-view readiness of texture entries (`Listed::ready`), and compute `tex_only` on the `FreshTable` miss path instead of after the first re-read.

### Priority 2 — Upstream `MTrv0/VIctory-AMD-UM` Visual & Streaming Fixes
- `d18d8ad9`: upstream `KEPT_SWEEP=120` switch (rebuilds texture slots stuck showing stale textures after lost swaps).
- `e923457e`: upstream `ROOT_REACH_KB=1024` switch (fixes missing vehicle doors/hoods/panels) + AVX2 `bcpack` unpacker + upstream `SEND_STAGE=1` / `PLANE_NOW=1` switches (`VICTORY_`-prefixed there; not read by this fork yet, so not named in full here: `xtask` `documented_switches_are_read`).

### Priority 3 — Phase 3 FPS Multiplier (After Native Stutters Are Flat)
- Port native **AMD FSR 3.1.6 Frame Generation** (`RAZDA4A-XEN` `framegen.rs` + `fidelityfx/*.dll`) for 2× displayed FPS once native frametime variance is tamed.
