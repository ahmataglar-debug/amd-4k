# VIctory-AMD Tuned Launcher for AMD Ryzen 5 7500F (6c/12t Zen 4) + RX 6700 XT (12 GB) + 32 GB RAM
# Clean, bisectable profiles built on play-amd.ps1's proven-stable baseline.
param(
    [ValidateSet('1', '2', '3', '4', '5', 'f1')][string]$Mode = '1',
    [switch]$NoBackup
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$victory = Join-Path $repo 'target\release\victory.exe'
$liveCfg = Join-Path $repo 'victory_live_6700xt.cfg'
$logFile = Join-Path $repo 'victory_live_6700xt.log'
$settingsPath = Join-Path $repo 'victory-amd-settings.txt'

function Test-GameDir([string]$d) {
    if (-not $d -or -not (Test-Path -LiteralPath (Join-Path $d 'game_scarlett_master.exe'))) { return $false }
    return (Test-Path -LiteralPath (Join-Path $d 'shaders.rpf')) -or (Test-Path -LiteralPath (Join-Path $d 'MicrosoftGame.config'))
}

$gameDir = $null
$txt = Join-Path $repo 'game_dir.txt'
if (Test-Path -LiteralPath $txt) {
    $d = (Get-Content -LiteralPath $txt -Encoding UTF8 -TotalCount 1).Trim().Trim('"')
    if (Test-GameDir $d) { $gameDir = $d }
}
if (-not $gameDir) {
    $fallback = Join-Path (Split-Path $repo -Parent) 'Game'
    if (Test-GameDir $fallback) { $gameDir = $fallback }
}
if (-not $gameDir) {
    Write-Host 'Game folder not found! Put the path containing game_scarlett_master.exe in game_dir.txt.'
    exit 1
}
if (-not (Test-Path -LiteralPath $victory)) {
    Write-Host "Binary not found at $victory"
    exit 1
}
if (Get-Process victory -ErrorAction SilentlyContinue) {
    Write-Host 'GTA VI (victory.exe) is already running. Close it first.'
    exit 1
}

$gameExe = Join-Path $gameDir 'game_scarlett_master.exe'

# Optional SHA-256 verified save backup (every 6 hours)
if (-not $NoBackup) {
    $src = Join-Path $env:LOCALAPPDATA 'victory\data\7952987A'
    if (Test-Path -LiteralPath $src) {
        $backupRoot = Join-Path $env:USERPROFILE 'victory-save-backups'
        $latest = Get-ChildItem -LiteralPath $backupRoot -Directory -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        $needBackup = ($null -eq $latest) -or (((Get-Date) - $latest.LastWriteTime).TotalHours -ge 6)
        if ($needBackup) {
            $dst = Join-Path $backupRoot ('7952987A-{0:yyyyMMdd-HHmmss}-7500f' -f (Get-Date))
            New-Item -ItemType Directory -Force $backupRoot | Out-Null
            Copy-Item $src $dst -Recurse -Force
            $files = @(Get-ChildItem $src -Recurse -File)
            $bad = 0
            foreach ($f in $files) {
                $t = Join-Path $dst $f.FullName.Substring($src.Length)
                if (-not (Test-Path $t) -or (Get-FileHash $f.FullName).Hash -ne (Get-FileHash $t).Hash) { $bad++ }
            }
            if ($bad -gt 0) { Write-Host "Save backup verification failed ($bad/$($files.Count)). Aborting."; exit 1 }
            Write-Host "Saves backed up & SHA-256 verified: $dst ($($files.Count) files)"
        }
    }
}

$keepEnv = @('VICTORY_HOME', 'VICTORY_ADAPTER', 'VICTORY_CONFIG', 'VICTORY_GAME_DIR', 'VICTORY_CACHE_DIR', 'VICTORY_DATA_DIR')
Get-ChildItem Env:VICTORY_* -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin $keepEnv } | ForEach-Object { Remove-Item "Env:$($_.Name)" }

$useEnhanced = '0'
$useThin = '1'
$useFrameGen = '0'
$quietLog = $true
$modeLabel = ''

switch ($Mode) {
    '1' {
        $useEnhanced = '0'; $useThin = '1'; $useFrameGen = '1'; $quietLog = $true
        $modeLabel = 'Series S 720p | DAILY PLAY + AMD FSR 3.1.6 FRAME GEN (2x Smooth, Quiet Log)'
    }
    '2' {
        $useEnhanced = '0'; $useThin = '1'; $useFrameGen = '0'; $quietLog = $true
        $modeLabel = 'Series S 720p | DAILY PLAY - PURE NATIVE (Frame Gen OFF, Quiet Log)'
    }
    '3' {
        $useEnhanced = '0'; $useThin = '1'; $useFrameGen = '1'; $quietLog = $false
        $modeLabel = 'Series S 720p | DIAGNOSTIC + AMD FSR 3.1.6 FRAME GEN (Verbose Log)'
    }
    '4' {
        $useEnhanced = '0'; $useThin = '1'; $useFrameGen = '0'; $quietLog = $false
        $modeLabel = 'Series S 720p | DIAGNOSTIC - PURE NATIVE (Frame Gen OFF, Verbose Log)'
    }
    '5' {
        $useEnhanced = '0'; $useThin = '0'; $useFrameGen = '0'; $quietLog = $false
        $modeLabel = 'Series S 720p | SYNC RECORDING FALLBACK (THIN=0, Frame Gen OFF, Verbose Log)'
    }
    'f1' {
        $useEnhanced = '0'; $useThin = '1'; $quietLog = $true
        if (Test-Path -LiteralPath $settingsPath) {
            foreach ($line in Get-Content -LiteralPath $settingsPath -Encoding UTF8) {
                if ($line -match '^\s*VICTORY_FIDELITYFX_FRAMEGEN\s*=\s*(.+)$') {
                    $v = $Matches[1].Trim()
                    if ($v -in @('0', '1', '4')) { $useFrameGen = $v }
                }
            }
        }
        $fgTxt = if ($useFrameGen -ne '0') { 'AMD FSR 3.1.6 FRAME GEN ON' } else { 'PURE NATIVE (FG OFF)' }
        $modeLabel = "Series S 720p | F1 SAVED SETTING ($fgTxt)"
    }
}

$ffxDir = Join-Path $repo 'fidelityfx'
if ($useFrameGen -ne '0') {
    $dlls = @('amd_fidelityfx_upscaler_dx12.dll', 'amd_fidelityfx_framegeneration_dx12.dll')
    $missingDlls = @($dlls | Where-Object { -not (Test-Path -LiteralPath (Join-Path $ffxDir $_)) })
    if ($missingDlls.Count -gt 0) {
        Write-Host "Downloading official AMD FidelityFX SDK v2.4.0 DLLs into $ffxDir ..."
        New-Item -ItemType Directory -Force -Path $ffxDir | Out-Null
        $sdkBase = 'https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/raw/v2.4.0/Kits/FidelityFX/signedbin'
        foreach ($dll in $missingDlls) {
            & curl.exe -sL "$sdkBase/$dll" -o (Join-Path $ffxDir $dll)
        }
        $stillMissing = @($dlls | Where-Object { -not (Test-Path -LiteralPath (Join-Path $ffxDir $_)) -or (Get-Item (Join-Path $ffxDir $_)).Length -lt 1000000 })
        if ($stillMissing.Count -gt 0) {
            Write-Host "WARNING: Could not download AMD FidelityFX DLLs ($($stillMissing -join ', ')). Falling back to Pure Native."
            $useFrameGen = '0'
        }
    }
}

$envMap = [ordered]@{
    VICTORY_FRAME_INTERVAL_MS          = '0'
    VICTORY_TEARING                    = '1'
    VICTORY_FPS_LINE                   = '1'

    # --- Barrier Ayarlari (ENHANCED_BARRIERS=0 ayna 0x80070057 crashini cozdu) ---
    VICTORY_COALESCE_BARRIERS          = '1'
    VICTORY_SMART_BARRIERS             = '1'
    VICTORY_ENHANCED_BARRIERS          = $useEnhanced
    VICTORY_JOIN_BARRIERS              = '1'

    # --- Stabil CPU / Thread Tabani (Ryzen 5 7500F 6c/12t) ---
    VICTORY_THIN                       = $useThin
    VICTORY_ASK_NORESET                = '1'
    VICTORY_ASK_SPREAD                 = '0'
    VICTORY_LAND_ASIDE                 = '0'
    VICTORY_ASYNC_SUBMIT               = '1'
    VICTORY_WIDE_THREADS               = '3'
    VICTORY_WIDE_SPIN                  = '0'
    VICTORY_LAND_THREADS               = '2'
    VICTORY_LAND_SKIP                  = '1'
    VICTORY_TITLE_PRIORITIES           = '1'
    VICTORY_STAGE3_UNPIN_AFFINITY      = '1'
    VICTORY_MAP_SAME                   = '1'
    VICTORY_WAIT_RESIDENT              = 'textures'
    VICTORY_GAMEPLAY_PSO_FRAME_MS      = '14'
    VICTORY_HEAP_RECHECK               = '0'
    # Keep only moved/resized views of the same texture (Kin::Same|Moved|Sized);
    # '2' kept 250k unrelated 2D textures (Kin::Other) showing in rewritten slots -> severe foliage/tree flicker.
    VICTORY_KEEP_SHOWN                 = '1'
    VICTORY_STORE_BESIDE               = '1'
    # Disable GUARD_HOT rest windows (matches play-amd.ps1): 50ms unguarded rests caused stale foliage/instance updates.
    VICTORY_GUARD_HOT                  = '0'
    VICTORY_GUARD_REST                 = '3000'
    # --- Phase 2: CPU Lock, Write-Fault, Descriptor & Plane Upload Fixes ---
    VICTORY_FAULT_UNLOCKED             = '1'
    VICTORY_FAULT_ASK                  = '0'
    VICTORY_PLANE_SAME                 = '1'
    VICTORY_PLANE_PIN                  = '0'
    VICTORY_BURY_ASIDE                 = '1'
    VICTORY_DESC_TEMPLATE              = '1'
    VICTORY_RUNS_AVX2                  = '1'
    VICTORY_REFRESH_FRONT              = '1'
    VICTORY_HEAP_WORKER                = '1'
    VICTORY_RESIDENCY                  = '1'
    VICTORY_PLANES                     = '1'

    # --- Renderer Ports 1-7 ---
    VICTORY_PORT_CONSTANTS             = '1'
    VICTORY_PORT_CBV                   = '1'
    VICTORY_PORT_CBV_PLACE             = '1'
    VICTORY_PORT_GUARD                 = '1'
    VICTORY_PORT_JOURNAL               = '1'
    VICTORY_PORT_HIGH                  = '1'
    VICTORY_PORT_HIGH_MB               = '512'
    VICTORY_PORT_PRIVATE               = '1'
    VICTORY_PORT_PRIVATE_MB            = '256'
    VICTORY_PORT_PRIVATE_MAX_MB        = '16'
    VICTORY_PORT_DESCRIPTORS           = '1'
    VICTORY_PORT_CONSTANTS_ORDER       = '1'
    VICTORY_PORT_CONSTANTS_ORDER_ALONE = '1'
    VICTORY_SYNC_FINE                  = '0'
    VICTORY_HEAP_SYNC_EARLY            = '4'

    # --- Shader & GPU Pipeline (0-TDR guvenli liste) ---
    VICTORY_FAST_MATH                  = '31'
    VICTORY_FAST_LEGACY                = '1'
    VICTORY_FAST_RCP                   = '1'
    VICTORY_EARLY_DEPTH                = '1'
    VICTORY_SHADER_KEY                 = 'source'
    VICTORY_SHADER_OPT                 = '127'
    VICTORY_ALIAS_DEDUP                = '1'
    VICTORY_EXACT_RAW_TWINS            = '1'
    VICTORY_EXACT_SYNC                 = '1'
    VICTORY_SHADOW_POOL                = '1'
    # 768 MB shared shadow pool (system RAM, buffers up to 4 MB). Kept at 768 MB under commit-only
    # host pressure while >= 4 GiB RAM is free (2f53b76 run: stuck pressure halved it to 384 MB ->
    # 28k trims / 25k 64K re-creations); 384 MB when RAM is short, 256 MB at critical commit.
    VICTORY_SHADOW_POOL_MB             = '768'
    VICTORY_DEFER_RESIDENT             = '1'
    VICTORY_LANE_CORE                  = '1'
    VICTORY_JOIN_PARTS                 = '8'
    VICTORY_CARD_STEPS                 = '2'
    VICTORY_PLACED_ORDER               = '1'
    VICTORY_CARD_AWAKE                 = '1'
    VICTORY_INDIRECT_BATCH             = '2'
    VICTORY_INDIRECT_WINDOW            = '0'
    VICTORY_INDIRECT_REST              = '0'
    VICTORY_MESH_LAUNCH                = '1'
    VICTORY_BVH_NO_HIT                 = '1'
    VICTORY_UNDER_WIDE                 = '1'
    VICTORY_LAND_ECHO                  = '1'
    VICTORY_RELAY                      = '2'
    VICTORY_RELAY_COPY                 = '1'
    VICTORY_FETCH_CHECK                = '0'
    VICTORY_LATE_WAIT_LISTS            = '256'
    VICTORY_SETTLE_ROOM                = '1'
    VICTORY_TABLE_STAGES               = '1'
    VICTORY_WIDE_BACK                  = '1'
    VICTORY_LAND                       = '1'
    VICTORY_JOIN_COPIES                = '1'
    VICTORY_CARD_REHASH_RUNS           = '1'
    VICTORY_MAP_THREADS                = '1'
    VICTORY_DSTORAGE_STAGING_MB        = '128'
    VICTORY_D3D12_DRED                 = 'faults'
    # Match play-amd.ps1 RT skip list (+ 02384a60fda6f2d0 ActivateRays variant):
    # running TraceRays/RayBinning without Resolve wastes GPU compute and pollutes probe buffers (foliage/ambient flicker).
    VICTORY_KEEP_ACTIVATE_RAYS         = '0'
    VICTORY_SKIP_COMPUTE_NAMES         = 'CS_RaytracingResolve,CS_RTDistantShadow,CS_RaytraceVBuffer_RayBinning,CS_ScreenProbes_TraceRays,02384a60fda6f2d0'

    # --- Faz 1: Copy-Back Kesintisi (21 MB -> ~0.6 MB/kare; kucuk exposure tamponlari korunur) ---
    VICTORY_GPU_BACK_MAX_KB            = '1024'
    VICTORY_WC_NO_BACK                 = '1'
    VICTORY_WC_NO_BACK_MIN_KB          = '256'
    VICTORY_COPY_BESIDE                = '1'

    # --- Telemetri ---
    VICTORY_CARD_SPANS                 = if ($quietLog) { '0' } else { '1' }
    VICTORY_LOG_TOP_COPIES             = if ($quietLog) { '0' } else { '1' }

    # --- Lighting / Exposure ---
    VICTORY_AMBIENT                    = '0.85'
    VICTORY_AMBIENT_AIR                = '0.0'
    VICTORY_AMBIENT_REFLECT            = '0.50'
    VICTORY_AMBIENT_FLOOR              = '0.12'
    VICTORY_AMBIENT_SETTLE             = '200,2.5,2.0'
    VICTORY_MIRROR_AMBIENT             = '1.0'
    VICTORY_LONG_LOOPS                 = '1'
    VICTORY_HDR_SCRUB                  = '1'
    VICTORY_HDR_SCRUB_MAX              = '16'
    VICTORY_EXPOSURE_MAX_EV_X10        = '0'
    VICTORY_EXPOSURE_BIAS_X10          = '0'
    VICTORY_EXPOSURE_TRACE             = '0'
    VICTORY_TABLED_REREAD              = '1'
    VICTORY_HEAP_ROUND                 = '64'
    VICTORY_TEXTURE_BACK               = '1'
    VICTORY_READBACK_POOL              = '1'
    VICTORY_READBACK_POOL_MB           = '64'
    VICTORY_TEXBACK_ASYNC              = '1'

    # --- Windows PC Fare + Klavye -> Xbox Kontrol Katmani ---
    VICTORY_GAMEPAD_MOUSE              = '1'
    VICTORY_MOUSE_CAMERA               = '1'
    VICTORY_MOUSE_AUTO_CAPTURE         = '1'
    VICTORY_MOUSE_SENS                 = '1.0'
    VICTORY_MOUSE_SENS_Y               = '0.85'
    VICTORY_MOUSE_INVERT_Y             = '0'

    # --- 12 GB VRAM (RX 6700 XT, ~11 GB hedef / %94 DXGI kapisi) + 32 GB RAM ---
    VICTORY_MEMORY_CARD_MB             = '2048'
    VICTORY_CARD_BUFFERS_MIN_KB        = '64'
    VICTORY_CARD_BUFFERS_MB            = '768'
    VICTORY_CARD_ROOM_FOR_TARGETS_MB   = '1024'
    VICTORY_TEXTURE_ROOM_PERCENT       = '94'
    VICTORY_ROOM_REAL                  = '1'
    VICTORY_PC_HOLES                   = '1'
    VICTORY_TEXTURES_IN_PC             = '0'
    VICTORY_TEXTURES_BACK              = '1'
    VICTORY_POOL_FULLEST               = '1'
    VICTORY_POOL_NO_GROW               = '1'
    VICTORY_RESIDENCY_PRIORITY         = '1'
    VICTORY_MAX_PRELUDES               = '192'
    VICTORY_TEXTURE_AWAY_MS            = '10000'
    VICTORY_CARD_HASH_LEN              = '1'
    VICTORY_WINDOWS_BAR_MB             = '512'
    VICTORY_WINDOW_BUDGET_MB           = '1024'
    VICTORY_WINDOW_KB                  = '512'
    VICTORY_WINDOW_TAILS               = '1'
    # KEEP_FREED=1: AMD RDNA 2'de bosaltilan doku bloklari/pencere tamponlari aninda
    # WDDM'e iade edilirse stale shader okumalari 0x887A0006 GPU page fault atiyor!
    VICTORY_KEEP_FREED                 = '1'
    VICTORY_ALLOCATOR_TRIM             = '1'
    VICTORY_ALLOCATOR_TRIM_S           = '300'
    VICTORY_BUDGET_PACK                = '1'
    VICTORY_LIST_POOL_IDLE_S           = '30'
    VICTORY_TEXTURE_POOL               = '1'
    VICTORY_RIPE_BLOCKS                = '6'
    VICTORY_STAGING_POOL_BLOCKS        = '4'
    VICTORY_STAGING_POOL               = '1'
    VICTORY_STAGING_POOL_MB            = '32'
    VICTORY_UPLOAD_AHEAD               = '1'
    VICTORY_SHOW_AFTER                 = '1'
    VICTORY_LEVELS_ON_DEMAND           = '0'
    VICTORY_HELD_LEVELS                = '1'
    VICTORY_TEXTURE_NO_WAIT            = '1'
    VICTORY_TEXTURE_STAGE_MB           = '48'
    VICTORY_TEXTURE_STAGE_MS           = '12'
    VICTORY_TEXTURE_GAMEPLAY_STAGE_MS  = '12'
    VICTORY_TEXTURE_GAMEPLAY_STAGE_MB  = '48'
    VICTORY_TEXTURE_LOOK_MS            = '250'
    VICTORY_EARLY_TEXTURES_MS          = '8'
    VICTORY_BAKE_TEXTURES_MS           = '80'
    VICTORY_TEXTURE_CATCHUP            = '1'
    VICTORY_TEXTURE_STORE              = (Join-Path $env:LOCALAPPDATA 'victory\cache\textures')
    VICTORY_TEXTURE_STORE_RAM_MB       = '64'
    VICTORY_TEXTURE_STORE_MAX_MB       = '24576'
    VICTORY_GPU_DETILE                 = '0'
    VICTORY_PAGE_WRITES                = '1'
    VICTORY_PIPELINE_WAIT_MS           = '35'
    VICTORY_PIPELINE_WORKERS           = '2'
    VICTORY_PIPELINE_LOWEST            = '0'
    VICTORY_PIPELINE_LOW_MEMORY        = '1'
    VICTORY_LIBRARY_STORE_LATER        = '1'
    VICTORY_BURY_LAG                   = '16'
    VICTORY_SERIES_S_HEIGHT            = '720'
    VICTORY_LIVE_CONFIG                = $liveCfg
    VICTORY_MENU_FILE                  = $settingsPath
    VICTORY_MENU_PLAY                  = (Join-Path $repo 'Play-7500F-6700XT.cmd')
    VICTORY_MENU_ARGS                  = 'f1'
    VICTORY_LOG_FILE                   = $logFile
    VICTORY_FIDELITYFX_FRAMEGEN        = $useFrameGen
}

if ($useFrameGen -ne '0') {
    $envMap['VICTORY_FIDELITYFX_DIR'] = $ffxDir
    $envMap['VICTORY_FSR_PC'] = '1'
    $envMap['VICTORY_FG_SENT_AHEAD'] = '0'
}

if ($useThin -eq '1') {
    # 4, not 5: on the 6C/12T 7500F a fifth recording thread shares cores
    # with the submit ('behind'), relay, heap worker and title threads
    # (SMT contention): 143-172 ms THIN CPU/frame at 4 vs 170-259 ms at 5.
    $envMap['VICTORY_THIN_THREADS'] = '4'
}

foreach ($k in $envMap.Keys) { Set-Item "Env:$k" $envMap[$k] }
$env:RUST_LOG = if ($quietLog) { 'warn' } else { 'info' }

Write-Host '=========================================================================='
Write-Host "  VIctory-AMD 12GB Tuned  |  $modeLabel"
Write-Host '  Profile: 6-Core Ryzen + 12GB Radeon (RX 6700 XT) + 32GB RAM'
Write-Host '  ON FOOT : WASD=Move | Mouse=Camera | Shift=Sprint | Space=Jump | F=Enter Vehicle'
Write-Host '            LMB=Fire | RMB=Aim | R=Reload | Tab/Q=Weapon | E=Cover | F8=Cursor'
Write-Host '  DRIVING : Auto-toggles on F (CapsLock/F7 manual toggle; HUD shows DRIVE / FOOT)'
Write-Host '            W=Gas | S=Brake/Reverse | A/D=Steer | Space=Handbrake | E=Horn'
Write-Host '            LMB/RMB=Drive-by | F=Exit Vehicle | Shift/Ctrl=Lean/Pitch'
Write-Host "  Log: $logFile  (RUST_LOG=$($env:RUST_LOG))"
Write-Host '=========================================================================='

Push-Location $repo
try {
    & cmd.exe /d /c "`"$victory`" run `"$gameExe`" --console series-s --execute > `"$logFile`" 2>&1"
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
