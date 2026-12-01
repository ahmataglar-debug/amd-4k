<p align="center">
  <img src="docs/banner.jpg" alt="VIctory AMD-4K — 6-Core Ryzen &amp; AMD Radeon Edition" width="100%">
</p>

<p align="center">
  <a href="https://github.com/ahmataglar-debug/amd-4k/actions/workflows/build-win.yml">
    <img src="https://github.com/ahmataglar-debug/amd-4k/actions/workflows/build-win.yml/badge.svg?branch=main" alt="Build Status">
  </a>
  <img src="https://img.shields.io/badge/GPU-AMD%20RDNA%202%20%2F%203%20%2F%204-e03131?style=flat-square" alt="AMD RDNA 2/3/4">
  <img src="https://img.shields.io/badge/CPU%20Target-Ryzen%206--Core%20%2F%20Zen%204-f08c00?style=flat-square" alt="Ryzen Zen 4">
  <img src="https://img.shields.io/badge/Upscaling-FSR%203.1%20%2B%20Frame%20Gen-7048e8?style=flat-square" alt="FSR 3.1 + Frame Gen">
  <img src="https://img.shields.io/badge/OS-Windows%2010%2F11%20x64-1098ad?style=flat-square" alt="Windows 10/11">
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-GPL--3.0-2f9e44?style=flat-square" alt="GPL-3.0">
  </a>
</p>

# VIctory AMD-4K

An **AMD Radeon & 6-Core Ryzen–tuned** Windows fork of the **VIctory** Xbox Series compatibility layer — combining [`eikkapine/victory-amd`](https://github.com/eikkapine/victory-amd)'s updated shader translator, native AMD FidelityFX FSR 3.1 / Frame Generation, and WinForms GUI launcher with custom **6-core CPU scheduling, O(1) XMA audio decoding, and gameplay PSO stutter-cap** optimizations.

> **Disclaimer:** This repository and its builds contain **zero** game files, assets, or proprietary content. You must supply your own legally dumped files.

---

## Optimization Stack

<p align="center">
  <img src="docs/optimizations.svg" alt="VIctory AMD-4K Optimization Stack" width="100%">
</p>

### What's Custom on Top of `eikkapine/victory-amd`

| Area | Optimization | Why It Matters (6-Core Ryzen + 12 GB RDNA 2) |
|---|---|---|
| **CPU Scheduler** (`kernel.rs`) | **6-Core Thread Affinity Unpin** (`VICTORY_STAGE3_UNPIN_AFFINITY=1`) | Virtualizes the console's 8-core thread pinning (`SetThreadAffinityMask`, `SetThreadGroupAffinity`, `SetThreadIdealProcessor/Ex`) so Windows spreads threads cleanly across all 6C/12T without SMT collisions. Toggleable right from the GUI. |
| **Audio Decoder** (`xma.rs`) | **O(1) 10-bit Huffman VLC Table + Fast 8-byte `peek32()`** | Resolves >97% of XMA Huffman symbols in a single 4 KiB L1-resident table lookup instead of binary search + byte loops. |
| **Audio Pump** (`audio.rs`) | **O(enabled) Atomic Voice Bitset** | Lets the 500 Hz `THREAD_PRIORITY_HIGHEST` XMA pump skip 1,024+ idle voice mutexes and full output rings completely. |
| **Frame Pacing** (`pipeline/make.rs`) | **14 ms Gameplay Graphics/Screen PSO Cap** (`VICTORY_GAMEPLAY_PSO_FRAME_MS=14`) | Prevents cold graphics/screen pipeline waves from stacking multi-hundred-millisecond hitches while driving into new areas (leaving critical compute passes untouched). |
| **WinForms GUI** (`release/VIctory.ps1`) | **6-Core / 12 GB VRAM Auto-Defaults** | Automatically sets `PIPELINE_WORKERS=2` (prevents AMD `amdxc64.dll` compiler TDR resets), `THIN_THREADS=4`, `WIDE_SPIN=0`, `PRESSURE_PHYSICAL=1` on >=24 GB RAM, `BURY_LAG=12`, **Borderless**, **Skip Intro ON**, and **Auto FSR 3 FG**. |
| **CI Codegen** (`.github/workflows/build-win.yml`) | **Zen 4 Native Build (`-C target-cpu=znver4`)** | Compiles `victory.exe` with native AVX2/AVX-512/BMI2 Zen 4 codegen (with `x86-64-v3` and `generic` selectable via `workflow_dispatch`) and bundles the WinForms GUI launcher directly in the artifact. |

---

## Target Hardware & Honest Performance Expectations

Primary tuning target: **AMD Ryzen 5 7500F (6C/12T Zen 4) · AMD Radeon RX 6700 XT (12 GB RDNA 2) · 32 GB DDR5 · Windows 11**.

| Component | Minimum | Recommended / Tuned Target |
|---|---|---|
| **GPU** | AMD RDNA 2 (RX 6000) with Mesh Shaders | RX 6700 XT (12 GB) / RX 7000 / RX 9000 |
| **VRAM** | 8 GB | 12–16 GB+ |
| **CPU** | 6-Core / 12-Thread (AVX2) | Ryzen 5 7500F / 7600 or newer (6C–8C+) |
| **RAM** | 16 GB (SSD pagefile) | 32 GB DDR5/DDR4 |
| **OS & Driver** | Windows 10 64-bit, current AMD Adrenalin | Windows 11 64-bit, latest AMD Adrenalin |

> **Honest Native vs. FrameGen Note:** Native render FPS and Frame-Generated display FPS are always kept separate. On a **Ryzen 5 7500F + RX 6700 XT** (Series S profile, 1080p PC FSR 3.1, Borderless), expect **~25–30 Native Render FPS** and **~50–60 Displayed FPS** with **AMD FSR 3.1 Frame Generation** enabled. NVIDIA and Intel GPUs are not supported.

---

## Quick Start (WinForms GUI)

1. Download the latest `victory-amd-4k-gui-7500f` package from **[GitHub Actions](https://github.com/ahmataglar-debug/amd-4k/actions/workflows/build-win.yml)** (or [Releases](../../releases)) and extract it onto an SSD.
   - *Updating from an existing `VIctory-AMD` folder:* drop `victory.exe`, `VIctory Launcher.cmd`, and `VIctory.ps1` directly into your existing folder so `D3D12\`, `fidelityfx\`, `cache\`, and `data\` stay intact.
2. Run **`VIctory Launcher.cmd`**.
3. Click **`...`** next to **Game folder** and select your local dump folder (containing `game_scarlett_master.exe` and `MicrosoftGame.config`).
4. Recommended GUI settings for **6C/12T + 12 GB RDNA 2**:
   - **Quality:** `Auto` (`Medium` on 12 GB VRAM)
   - **Console profile:** `Auto` (`Series S`)
   - **Upscaler:** `Auto` / `FSR 3`
   - **Frame generation:** `Auto` / `FSR 3 FG`
   - **Window:** `Borderless` *(recommended for smooth FrameGen pacing)*
   - **Skip intro movie:** `Checked`
   - **6-core CPU affinity unpin:** `Checked`
5. Click **Warm Shaders** once (required after updates/driver changes), then click **PLAY**.

---

## Launcher Buttons & Options

| Button | Purpose |
|---|---|
| **PLAY** | Launches the runtime with the saved `victory.ini` settings |
| **Warm Shaders** | Pre-compiles known shaders in isolated processes so driving doesn't hitch |
| **Fix Shaders** | Moves the current shader cache aside for a clean rebuild |
| **Import Save** | Imports a save archive into `data\` |
| **Logs** | Opens `logs\` (`run-*.log` and `settings-*.txt`) |
| **Updates** | Checks GitHub releases for newer versions |

---

## Controls

Keyboard & mouse work out of the box when **Mouse and keyboard** is `On`. Click inside the game window to capture mouse look.

| Key | Action | Controller |
|---|---|---|
| `W A S D` | Move | Left stick |
| `Mouse` | Look (`F2` or `` ` `` toggles mouse look; `Esc` frees cursor) | Right stick |
| `Left Click` / `Right Click` | Shoot / Aim | `RT` / `LT` |
| `Middle Click`, `C`, `Caps Lock` | Look behind / Special | `R3` |
| `Mouse Wheel` / `Tab` | Weapon wheel | `LB` |
| `Shift` / `Space` / `R` | Sprint / Jump / Reload | `A` / `X` / `B` |
| `F` / `Q` / `Ctrl` | Enter vehicle / Handbrake & Cover / Crouch & Horn | `Y` / `RB` / `L3` |
| `E` / `M` / `Z` / `G` | Interact / Phone / Minimap / Throw | D-pad |
| `V` / `Esc`, `P` | Camera / Pause & Map | `View` / `Menu` |
| `F3` / `F11` (`Alt+Enter`) | Stats overlay / Borderless fullscreen toggle | — |

---

## Advanced Switches (`Extra`)

The launcher's **Advanced switches** box accepts `;`-separated `VICTORY_*` or `MIMALLOC_*` overrides:

| Switch | Default (6C / 12 GB) | What It Controls |
|---|---|---|
| `VICTORY_STAGE3_UNPIN_AFFINITY` | `1` (GUI checkbox) | Virtualizes console 8-core thread pinning across all 6C/12T cores |
| `VICTORY_GAMEPLAY_PSO_FRAME_MS` | `14` | Caps gameplay graphics/screen PSO waits per frame (`0` = off) |
| `VICTORY_PIPELINE_WORKERS` | `2` | Parallel shader compiler workers (`2` prevents AMD `amdxc64.dll` TDR resets) |
| `VICTORY_THIN_THREADS` | `4` | Async command-list translation threads |
| `VICTORY_WIDE_SPIN` | `0` | Busy-wait spin duration in µs (`0` avoids starving 6-core CPUs) |
| `VICTORY_PRESSURE_PHYSICAL` | `1` (>=24 GB RAM) | Prevents false commit-pressure pool wipes when physical RAM is ample |
| `VICTORY_BURY_LAG` | `12` | Deferred resource retirement lag in frames |
| `VICTORY_FIDELITYFX_FRAMEGEN` | `1` (FSR 3 FG) | `0` = off, `1` = FSR 3 FG, `4` = FSR 4 FG (RDNA 4) |
| `VICTORY_FSR_VERSION` | `3` | Forces PC FSR 3.1 instead of FSR 4 |
| `VICTORY_MOUSE_SENS` | `2` | Mouse camera sensitivity multiplier |

---

## Building From Source

Push to `main` (or trigger **Actions → Build VIctory-AMD-4K GUI**) to build via GitHub Actions, or build locally on Windows with Rust + MSVC:

```powershell
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "-C target-cpu=znver4"
cargo build --release --locked --target x86_64-pc-windows-msvc -p victory
```

---

## Credits & Upstream Attribution

This fork stands directly on the work of the VIctory open-source community. Every upstream codebase, launcher, and tuning reference used or studied is credited below:

| Project / Fork | Role & Attribution |
|---|---|
| **[`Marvisak/VIctory`](https://github.com/Marvisak/VIctory)** | Original Xbox Series compatibility layer, HLE runtime, and DXIL shader translator |
| **[`eikkapine/victory-amd`](https://github.com/eikkapine/victory-amd)** | **Direct upstream base** — AMD RDNA 2/3/4 shader fixes, native AMD FSR 3.1 / 4 & Frame Generation integration, filtered phone audio fix, and the WinForms GUI launcher (`VIctory.ps1`) |
| **[`crossducking/RAZDA4A-XEN`](https://github.com/crossducking/RAZDA4A-XEN)** | Balanced runtime tuning profile, dynamic VRAM/memory residency policies, and documentation/testing framework |
| **[`lobomfz/VIctory-xmem`](https://github.com/lobomfz/VIctory-xmem)** | Linux RADV zero-copy `xmem` fork & shader/descriptor research reference |
| **[`outcome/VI-Ultrawide`](https://github.com/outcome/VI-Ultrawide)** | Optional custom resolution & ultrawide HUD scaling module |
| **Community Forks & Contributors** | `hazza`, `LibsMQG/hle-d3d12-amd`, `VIctory-RX7600`, `OP-lite`, `jawmbo`, `MJ26gaming`, `Daniel333313131` |
| **AMD FidelityFX SDK** | Signed FidelityFX upscaler & frame generation DLLs (licensed separately — see [AMD-FidelityFX-SDK-LICENSE.md](third_party/AMD-FidelityFX-SDK-LICENSE.md)) |

---

## License

Released under **GPL-3.0** — see [LICENSE](LICENSE). Third-party binaries retain their respective licenses. Not affiliated with or endorsed by Microsoft or AMD.
