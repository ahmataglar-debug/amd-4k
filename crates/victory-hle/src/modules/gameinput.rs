//! `gameinput.dll`: input devices from the host. Gamepads come from XInput
//! (host slots 0-3); while none is connected, the keyboard drives one
//! stand-in gamepad (`FALLBACK_BUTTONS`). The keyboard is a device of its own
//! too. A focused window also has a mouse. A poll thread records changes
//! and runs device callbacks on connect and disconnect.
#![allow(non_snake_case)]
// Title code calls these through the objects, passing pointers the real API
// would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
#[cfg(windows)]
use std::sync::atomic::AtomicI32;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

static MOUSE_CAMERA_CAPTURED: AtomicBool = AtomicBool::new(false);
static DRIVE_MODE: AtomicBool = AtomicBool::new(false);
static DRIVE_STEER_X_BITS: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
static RAW_MOUSE_DX: AtomicI32 = AtomicI32::new(0);
#[cfg(windows)]
static RAW_MOUSE_DY: AtomicI32 = AtomicI32::new(0);
#[cfg(windows)]
static RAW_MOUSE_LAST_US: AtomicU64 = AtomicU64::new(0);
#[cfg(windows)]
static RAW_MOUSE_PACKETS: AtomicU64 = AtomicU64::new(0);
#[cfg(windows)]
static LIVE_MOUSE_RX_BITS: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
static LIVE_MOUSE_RY_BITS: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
static BASE_RIGHT_X_BITS: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
static BASE_RIGHT_Y_BITS: AtomicU32 = AtomicU32::new(0);
#[cfg(windows)]
static MOUSE_CAPTURE_REQUESTED: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static MOUSE_RELEASE_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Whether cursor-locked mouse-to-right-stick camera mode is currently active.
pub(crate) fn mouse_camera_captured() -> bool {
    MOUSE_CAMERA_CAPTURED.load(Ordering::Relaxed)
}

/// Accumulates relative hardware mouse motion received from our dedicated raw-input thread.
#[cfg(windows)]
fn push_raw_mouse_delta(dx: i32, dy: i32) {
    RAW_MOUSE_LAST_US.store(now(), Ordering::Relaxed);
    if RAW_MOUSE_PACKETS.fetch_add(1, Ordering::Relaxed) == 0 {
        tracing::info!("raw mouse input active (dedicated WM_INPUT thread)");
    }
    if MOUSE_CAMERA_CAPTURED.load(Ordering::Relaxed) {
        RAW_MOUSE_DX.fetch_add(dx, Ordering::Relaxed);
        RAW_MOUSE_DY.fetch_add(dy, Ordering::Relaxed);
    }
}

/// Requests cursor-locked mouse-camera capture (e.g. clicking in the game window).
#[cfg(windows)]
pub(crate) fn request_mouse_capture() {
    if !victory_gpu::SETTINGS_MENU_OPEN.load(Ordering::Relaxed) {
        MOUSE_CAPTURE_REQUESTED.store(true, Ordering::Relaxed);
    }
}

/// Releases mouse-camera capture state immediately on focus loss or close.
#[cfg(windows)]
pub(crate) fn release_mouse_capture() {
    MOUSE_CAPTURE_REQUESTED.store(false, Ordering::Relaxed);
    MOUSE_RELEASE_REQUESTED.store(true, Ordering::Relaxed);
    MOUSE_CAMERA_CAPTURED.store(false, Ordering::Relaxed);
    RAW_MOUSE_DX.store(0, Ordering::Relaxed);
    RAW_MOUSE_DY.store(0, Ordering::Relaxed);
    LIVE_MOUSE_RX_BITS.store(0, Ordering::Relaxed);
    LIVE_MOUSE_RY_BITS.store(0, Ordering::Relaxed);
    host::reset_mouse_camera_sampler();
}

use super::xasync::{E_INVALIDARG, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

/// The documented errors.
pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;

/// Input kinds (bits) our devices have.
const KEYBOARD_KIND: u32 = 0x10;
const MOUSE_KIND: u32 = 0x20;
const GAMEPAD_KIND: u32 = 0x4_0000;
/// Device status of a connected device: connected, input enabled.
const STATUS_CONNECTED: u32 = 0x3;
const ASYNC_ENUMERATION: u32 = 1;

/// Gamepad buttons; the title maps each bit to one of its pad buttons.
const MENU: u32 = 0x1;
const VIEW: u32 = 0x2;
const A: u32 = 0x4;
const B: u32 = 0x8;
const X: u32 = 0x10;
const Y: u32 = 0x20;
const UP: u32 = 0x40;
const DOWN: u32 = 0x80;
const LEFT: u32 = 0x100;
const RIGHT: u32 = 0x200;
const LEFT_SHOULDER: u32 = 0x400;
const RIGHT_SHOULDER: u32 = 0x800;
const LEFT_STICK: u32 = 0x1000;
const RIGHT_STICK: u32 = 0x2000;

/// Devices: host pad slots, the keyboard's stand-in pad, keyboard and mouse.
const PADS: usize = 4;
const FALLBACK: usize = PADS;
const KEYBOARD: usize = PADS + 1;
const MOUSE: usize = PADS + 2;
const DEVICES: usize = MOUSE + 1;

/// Readings kept per device for next/previous lookups.
const HISTORY: usize = 256;
const POLL: Duration = Duration::from_millis(8);

/// The keyboard's stand-in Xbox gamepad (virtual key, button).
/// Windows PC GTA layout + legacy keys:
/// - Move/Steer: W/A/S/D (hold Left Alt for slow walk)
/// - Camera/Aim: Raw Mouse (auto-captured; F8 or Middle Click releases cursor) or I/J/K/L
/// - Shoot/Gas: Left Click (or C; F7 toggles W=RT/S=LT driving mode)
/// - Aim/Brake: Right Click (or Z)
/// - Sprint/Accept (A): Left Shift / Enter
/// - Jump/Climb (X): Space / X
/// - Enter Vehicle (Y): F / Y
/// - Reload/Melee/Back (B): R / Backspace / Mouse Side 2
/// - Weapon Wheel (LB): Tab / Q
/// - Cover/Handbrake (RB): E / Mouse Side 1
/// - Crouch/Stealth/Horn (L3): Left Ctrl
/// - Look Behind (R3): B / H
/// - Camera View (VIEW): V / M
/// - Pause (MENU): Esc / P
/// - D-Pad: Arrow keys (G also triggers D-Pad Right interact)
const FALLBACK_BUTTONS: [(u8, u32); 25] = [
    (0x1B, MENU),           // Esc
    (b'P', MENU),           // P
    (b'V', VIEW),           // V (change camera)
    (b'M', VIEW),           // M
    (0x0D, A),              // Enter
    (0xA0, A),              // Left Shift (sprint)
    (0xA1, A),              // Right Shift (sprint)
    (0x08, B),              // Backspace
    (b'R', B),              // R (reload / melee)
    (0x20, X),              // Space (jump / climb)
    (b'X', X),              // X
    (b'F', Y),              // F (enter / exit vehicle)
    (b'Y', Y),              // Y
    (0x26, UP),             // Arrow Up
    (0x28, DOWN),           // Arrow Down
    (0x25, LEFT),           // Arrow Left
    (0x27, RIGHT),          // Arrow Right
    (b'G', RIGHT),          // G (interact / context)
    (0x09, LEFT_SHOULDER),  // Tab (weapon wheel)
    (b'Q', LEFT_SHOULDER),  // Q
    (b'E', RIGHT_SHOULDER), // E (cover / handbrake)
    (0xA2, LEFT_STICK),     // Left Ctrl (crouch / horn)
    (0xA3, LEFT_STICK),     // Right Ctrl
    (b'B', RIGHT_STICK),    // B (look behind)
    (b'H', RIGHT_STICK),    // H
];

/// A gamepad reading: triggers 0 to 1, sticks -1 to 1 (up positive).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PadState {
    buttons: u32,
    left_trigger: f32,
    right_trigger: f32,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
}

/// One key held down: scan code (0xE0xx when extended), character, key.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct KeyState {
    scan_code: u32,
    code_point: u32,
    virtual_key: u8,
    dead_key: bool,
}

const _: () = assert!(size_of::<KeyState>() == 12 && size_of::<PadState>() == 28);

/// GameInput v0 reports cumulative relative motion. Scroll axes stay at zero.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct MouseState {
    buttons: u32,
    position_x: i64,
    position_y: i64,
    wheel_x: i64,
    wheel_y: i64,
}
const _: () = assert!(size_of::<MouseState>() == 40);

/// The next cursor reference and the motion since the previous focused sample.
#[cfg(any(windows, test))]
fn mouse_delta(
    previous: Option<(i32, i32)>,
    position: Option<(i32, i32)>,
    size: (i32, i32),
) -> (Option<(i32, i32)>, (i64, i64)) {
    let current = position
        .filter(|_| size.0 > 0 && size.1 > 0)
        .map(|(x, y)| (x.clamp(0, size.0 - 1), y.clamp(0, size.1 - 1)));
    let delta = match (previous, current) {
        (Some((x, y)), Some((nx, ny))) => {
            (i64::from(nx) - i64::from(x), i64::from(ny) - i64::from(y))
        }
        _ => (0, 0),
    };
    (current, delta)
}

/// Host input, or a fake in tests.
trait Source: Send {
    /// The pad in host slot `slot`, `None` when the slot is empty.
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    /// Keys held down; none while the title's window lacks focus.
    fn keys(&mut self) -> Vec<KeyState>;
    fn mouse(&mut self) -> Option<MouseState> {
        None
    }
    /// Host mouse mapped to right stick + triggers when mouse-look capture is on.
    fn mouse_pad(&mut self) -> PadState {
        PadState::default()
    }
    /// Motor speeds: low frequency (left), high frequency (right).
    fn rumble(&mut self, slot: usize, low: u16, high: u16);
}

/// Maps accumulated relative mouse motion `(dx, dy)` over actual title frame
/// interval `dt_secs` into frame-rate-independent Xbox right-stick deflection
/// with a sensor-noise gate (so GTA's vehicle follow-camera re-centres cleanly),
/// leftover-count carry for fast flicks, real-`dt` scaling (no hitch whips),
/// and radial inner-deadzone lift only above a deliberate motion threshold.
#[cfg(any(windows, test))]
#[allow(clippy::too_many_arguments)]
fn mouse_camera_step(
    prev_acc: (f32, f32),
    prev_stick: (f32, f32),
    dx: i32,
    dy: i32,
    dt_secs: f32,
    sens_x: f32,
    sens_y: f32,
    invert_y: bool,
    drive_mode: bool,
    deadzone: f32,
    curve: f32,
    noise_gate: i32,
) -> ((f32, f32), (f32, f32), (f32, f32)) {
    let gate = if drive_mode { noise_gate.max(4) } else { noise_gate };
    let (dx, dy) = if dx.abs() + dy.abs() <= gate
        && prev_stick.0.abs() < 0.05
        && prev_stick.1.abs() < 0.05
        && prev_acc.0.abs() < 1.0
        && prev_acc.1.abs() < 1.0
    {
        (0, 0)
    } else {
        (dx, dy)
    };

    // Real frame `dt` up to 0.5 s prevents 3x camera whips on 240–360 ms stutters.
    let dt = dt_secs.clamp(0.008, 0.500);
    // ~2800 counts/sec at sens=1.0 reaches full right-stick turn rate without
    // clipping medium/fast flicks on 800–1600 DPI gaming mice.
    const FULL_COUNTS_PER_SEC: f32 = 2800.0;
    let y_sign = if invert_y { 1.0 } else { -1.0 };
    let sx_rate = FULL_COUNTS_PER_SEC / sens_x.max(0.05);
    let sy_rate = FULL_COUNTS_PER_SEC / sens_y.max(0.05);
    let max_carry_x = sx_rate * 0.25;
    let max_carry_y = sy_rate * 0.25;

    let acc_x = (prev_acc.0 + dx as f32).clamp(-max_carry_x, max_carry_x);
    let acc_y = (prev_acc.1 + dy as f32 * y_sign).clamp(-max_carry_y, max_carry_y);
    let full_x = sx_rate * dt;
    let full_y = sy_rate * dt;
    let norm_x = (acc_x / full_x).clamp(-1.0, 1.0);
    let norm_y = (acc_y / full_y).clamp(-1.0, 1.0);
    let rem_x = acc_x - norm_x * full_x;
    let rem_y = acc_y - norm_y * full_y;
    let next_acc = (
        if dx == 0 && rem_x.abs() < 0.5 { 0.0 } else { rem_x },
        if dy == 0 && rem_y.abs() < 0.5 { 0.0 } else { rem_y },
    );

    let shape = |n: f32| {
        if n == 0.0 {
            0.0
        } else {
            n.signum() * n.abs().powf(curve)
        }
    };
    let target_x = shape(norm_x);
    let target_y = shape(norm_y);

    let alpha_move = 1.0 - (-dt / 0.014_f32).exp();
    let alpha_stop = 1.0 - (-dt / 0.009_f32).exp();
    let smooth = |p: f32, t: f32| -> f32 {
        let next = if t != 0.0 {
            p + (t - p) * alpha_move
        } else {
            p * (1.0 - alpha_stop)
        };
        if next.abs() < 0.015 { 0.0 } else { next }
    };
    let sx = smooth(prev_stick.0, target_x);
    let sy = smooth(prev_stick.1, target_y);

    let mag = (sx * sx + sy * sy).sqrt();
    // Only lift past the inner deadzone for deliberate motion (>0.06); tiny
    // residuals output exact 0 so the camera stays rock-steady and auto-follows.
    const LIFT_THRESHOLD: f32 = 0.06;
    let out = if mag <= LIFT_THRESHOLD {
        (0.0, 0.0)
    } else {
        let t = ((mag - LIFT_THRESHOLD) / (1.0 - LIFT_THRESHOLD)).min(1.0);
        let dz = deadzone.clamp(0.0, 0.45);
        let lifted = (dz + (1.0 - dz) * t).min(1.0);
        let scale = lifted / mag;
        ((sx * scale).clamp(-1.0, 1.0), (sy * scale).clamp(-1.0, 1.0))
    };
    (next_acc, (sx, sy), out)
}

/// Optional steering ramp time in ms (`VICTORY_STEER_RAMP_MS`, default 40 ms;
/// 0 = instant digital lock so we don't stack lag on GTA's own steering filter).
fn steer_ramp_ms() -> f32 {
    static MS: LazyLock<f32> = LazyLock::new(|| {
        std::env::var("VICTORY_STEER_RAMP_MS")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(40.0)
    });
    *MS
}

/// Crisp analog steering ramp for keyboard Driving Mode (`A`/`D` or `Left`/`Right`):
/// jumps past deadzone immediately on press or counter-steer, reaches full lock in
/// `ramp_ms` (default 40 ms), and snaps back to 0 on release.
fn steer_ramp(current: f32, target: f32, dt_secs: f32, ramp_ms: f32) -> f32 {
    if target == 0.0 {
        return 0.0;
    }
    let sign = target.signum();
    if ramp_ms <= 1.0 {
        return sign;
    }
    let base = if current * sign <= 0.0 {
        0.45 * sign
    } else {
        current
    };
    let rate = 0.55 / (ramp_ms / 1000.0);
    let step = dt_secs.clamp(0.004, 0.100) * rate * sign;
    (base + step).clamp(-1.0, 1.0)
}

/// Driving-mode button table (GTA V PC vehicle controls: `Space`=Handbrake `RB`,
/// `E`=Horn `L3`, `F`=Exit `Y`, `X`=Weapon `X`, `Tab/Q`=Drive-by `LB`, `V`=Camera).
const DRIVE_BUTTONS: [(u8, u32); 18] = [
    (0x1B, MENU),           // Esc
    (b'P', MENU),           // P
    (b'V', VIEW),           // V (change camera)
    (b'M', VIEW),           // M
    (0x0D, A),              // Enter (accept / duck)
    (0x08, B),              // Backspace
    (b'R', B),              // R (cinematic camera / back)
    (b'X', X),              // X (switch drive-by weapon)
    (b'F', Y),              // F (exit vehicle)
    (b'Y', Y),              // Y
    (0x26, UP),             // Arrow Up (phone)
    (0x28, DOWN),           // Arrow Down
    (b'G', RIGHT),          // G (headlights / context)
    (0x09, LEFT_SHOULDER),  // Tab (drive-by / wheel)
    (b'Q', LEFT_SHOULDER),  // Q
    (0x20, RIGHT_SHOULDER), // Space (handbrake / drift)
    (b'E', LEFT_STICK),     // E (horn)
    (b'B', RIGHT_STICK),    // B (look behind)
];

fn fallback_for_mode(
    keys: &[KeyState],
    drive: bool,
    prev_steer_x: f32,
    dt_secs: f32,
) -> (PadState, f32) {
    let on = |vk: u8| {
        if keys.iter().any(|k| k.virtual_key == vk) {
            1.0
        } else {
            0.0
        }
    };
    if drive {
        let steer_right = if on(b'D') != 0.0 || on(0x27) != 0.0 { 1.0 } else { 0.0 };
        let steer_left = if on(b'A') != 0.0 || on(0x25) != 0.0 { 1.0 } else { 0.0 };
        let steer_x = steer_ramp(prev_steer_x, steer_right - steer_left, dt_secs, steer_ramp_ms());
        // LShift / LCtrl control bike lean & aircraft/boat pitch without fighting A/D steering.
        let pitch_y = on(0xA0) - on(0xA2);
        let mut buttons = DRIVE_BUTTONS
            .iter()
            .filter(|(vk, _)| on(*vk) != 0.0)
            .fold(0, |all, (_, bit)| all | bit);
        if on(b'H') != 0.0 {
            buttons |= RIGHT_STICK;
        }
        let left_trigger = if on(b'S') != 0.0 || on(b'Z') != 0.0 { 1.0 } else { 0.0 };
        let right_trigger = if on(b'W') != 0.0 || on(b'C') != 0.0 { 1.0 } else { 0.0 };
        return (
            PadState {
                buttons,
                left_trigger,
                right_trigger,
                left_x: steer_x,
                left_y: pitch_y,
                right_x: on(b'L') - on(b'J'),
                right_y: on(b'I') - on(b'K'),
            },
            steer_x,
        );
    }
    let walk_scale = if on(0xA4) != 0.0 { 0.45 } else { 1.0 };
    let mut left_x = on(b'D') - on(b'A');
    let mut left_y = on(b'W') - on(b'S');
    if left_x != 0.0 && left_y != 0.0 {
        let inv = std::f32::consts::FRAC_1_SQRT_2;
        left_x *= inv;
        left_y *= inv;
    }
    left_x *= walk_scale;
    left_y *= walk_scale;
    (
        PadState {
            buttons: FALLBACK_BUTTONS
                .iter()
                .filter(|(vk, _)| on(*vk) != 0.0)
                .fold(0, |all, (_, bit)| all | bit),
            left_trigger: on(b'Z'),
            right_trigger: on(b'C'),
            left_x,
            left_y,
            right_x: on(b'L') - on(b'J'),
            right_y: on(b'I') - on(b'K'),
        },
        0.0,
    )
}

fn fallback(keys: &[KeyState]) -> PadState {
    let drive = DRIVE_MODE.load(Ordering::Relaxed);
    let prev = f32::from_bits(DRIVE_STEER_X_BITS.load(Ordering::Relaxed));
    let (pad, next_steer) = fallback_for_mode(keys, drive, prev, POLL.as_secs_f32());
    DRIVE_STEER_X_BITS.store(next_steer.to_bits(), Ordering::Relaxed);
    pad
}

/// Two pads as one: buttons of both, and of each axis and trigger the one
/// pushed further.
fn merged(a: PadState, b: PadState) -> PadState {
    let further = |x: f32, y: f32| if y.abs() > x.abs() { y } else { x };
    PadState {
        buttons: a.buttons | b.buttons,
        left_trigger: further(a.left_trigger, b.left_trigger),
        right_trigger: further(a.right_trigger, b.right_trigger),
        left_x: further(a.left_x, b.left_x),
        left_y: further(a.left_y, b.left_y),
        right_x: further(a.right_x, b.right_x),
        right_y: further(a.right_y, b.right_y),
    }
}

/// Whether the title sees one pad that is always there, fed by the keyboard
/// and by every host pad (on by default; `VICTORY_ONE_PAD=0` shows each host
/// pad as a device of its own, and the stand-in only while there is none).
/// The title keeps to the pad it started with: with the stand-in taken away
/// when a pad was switched on, it showed its controller-disconnected screen
/// until the pad was off again. It also keeps a pad the host lists twice (its
/// own slot and a remapper's) from being two players.
fn one_pad() -> bool {
    std::env::var_os("VICTORY_ONE_PAD").is_none_or(|v| v != "0")
}

#[repr(C)]
struct Table<const N: usize>([*const (); N]);
// SAFETY: function addresses only.
unsafe impl<const N: usize> Sync for Table<N> {}

/// The input object; one per hub.
#[repr(C)]
pub struct Object {
    vtable: &'static Table<22>,
    hub: *const Hub,
}

#[repr(C)]
pub struct Device {
    vtable: &'static Table<21>,
    hub: *const Hub,
    index: usize,
    info: DeviceInfo,
}

/// What a device says about itself. The title reads `id` (+0x20); the rest
/// follows the public layout and is zero where we have nothing to say.
#[repr(C)]
#[derive(Default)]
#[allow(dead_code)] // read by title code
struct DeviceInfo {
    size: u32,
    vendor: u16,
    product: u16,
    revision: u16,
    interface: u8,
    collection: u8,
    usage: [u16; 2],
    versions: [u16; 8],
    id: [u8; 32],
    root_id: [u8; 32],
    family: i32,
    capabilities: u32,
    supported_input: u32,
    rumble_motors: u32,
    /// Counts and optional detail pointers.
    rest: [u64; 26],
}

const _: () = assert!(std::mem::offset_of!(DeviceInfo, id) == 0x20);

fn kind(index: usize) -> u32 {
    match index {
        KEYBOARD => KEYBOARD_KIND,
        MOUSE => MOUSE_KIND,
        _ => GAMEPAD_KIND,
    }
}

impl Device {
    fn new(index: usize) -> Device {
        let mut id = [0; 32];
        id[..7].copy_from_slice(b"victory");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            // Low and high frequency.
            rumble_motors: if index <= FALLBACK { 0x3 } else { 0 },
            ..Default::default()
        };
        Device {
            vtable: &DEVICE,
            hub: std::ptr::null(),
            index,
            info,
        }
    }

    fn hub(&self) -> &'static Hub {
        // SAFETY: set by `Hub::new`; hubs are never freed.
        unsafe { &*self.hub }
    }
}

#[derive(PartialEq)]
enum Value {
    Pad(PadState),
    Keys(Vec<KeyState>),
    Mouse(MouseState),
}

#[repr(C)]
pub struct Reading {
    vtable: &'static Table<25>,
    refs: AtomicU32,
    device: *const Device,
    sequence: u64,
    timestamp: u64,
    value: Value,
}

impl Reading {
    fn kind(&self) -> u32 {
        match self.value {
            Value::Pad(_) => GAMEPAD_KIND,
            Value::Keys(_) => KEYBOARD_KIND,
            Value::Mouse(_) => MOUSE_KIND,
        }
    }
}

/// A counted reference to a reading.
struct Ref(NonNull<Reading>);

impl Ref {
    fn new(reading: Reading) -> Ref {
        Ref(NonNull::from(Box::leak(Box::new(reading))))
    }

    /// Another reference, for the title.
    fn share(&self) -> *const Reading {
        reading_add_ref(self.0.as_ptr());
        self.0.as_ptr()
    }
}

impl Deref for Ref {
    type Target = Reading;
    fn deref(&self) -> &Reading {
        // SAFETY: we hold a reference, so it is alive.
        unsafe { self.0.as_ref() }
    }
}

impl Drop for Ref {
    fn drop(&mut self) {
        reading_release(self.0.as_ptr());
    }
}

type DeviceCallback = extern "system" fn(u64, *mut c_void, *const Device, u64, u32, u32);

#[derive(Clone, Copy)]
struct Registration {
    token: u64,
    /// One device's address, or 0 for any.
    device: usize,
    kind: u32,
    status: u32,
    context: usize,
    callback: DeviceCallback,
}

impl Registration {
    fn matches(&self, devices: &[Device; DEVICES], index: usize) -> bool {
        kind(index) & self.kind != 0
            && (self.device == 0 || self.device == &devices[index] as *const Device as usize)
    }

    fn event(&self, device: usize, timestamp: u64, current: u32, previous: u32) -> Event {
        Event {
            registration: *self,
            device,
            timestamp,
            current,
            previous,
        }
    }
}

struct Event {
    registration: Registration,
    device: usize,
    timestamp: u64,
    current: u32,
    previous: u32,
}

#[derive(Default)]
struct Slot {
    connected: bool,
    sequence: u64,
    /// Last reading sequence handed to the title via `current_reading` (for pad
    /// tap latching & collapsing unseen intermediate readings so edge detection
    /// via `previous_reading(current)` never drops button presses).
    handed: u64,
    /// Button bits newly pressed since `handed` that must survive until the
    /// title observes them in a `current_reading` call.
    latch: u32,
    history: VecDeque<Ref>,
}

struct State {
    slots: [Slot; DEVICES],
    callbacks: Vec<Registration>,
    /// Asynchronous enumerations, delivered by the next poll.
    pending: Vec<Event>,
    /// Device callbacks running now: token and thread.
    running: Vec<(u64, ThreadId)>,
}

pub struct Hub {
    object: Object,
    devices: [Device; DEVICES],
    /// Apart from the state: XInput can be slow, and the title reads
    /// readings every frame.
    source: Mutex<Box<dyn Source>>,
    /// The title sees one pad ([`one_pad`]).
    one_pad: bool,
    state: Mutex<State>,
    /// A device callback returned.
    returned: Condvar,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// SAFETY: the back pointers are set before the hub is shared and never
// change; what changes sits behind the mutex or is atomic.
unsafe impl Send for Hub {}
// SAFETY: as above.
unsafe impl Sync for Hub {}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds, the clock of every timestamp we hand out.
fn now() -> u64 {
    START.elapsed().as_micros() as u64
}

impl Hub {
    fn new(source: Box<dyn Source>, one_pad: bool) -> &'static Hub {
        let hub = Box::into_raw(Box::new(Hub {
            object: Object {
                vtable: &INPUT,
                hub: std::ptr::null(),
            },
            devices: std::array::from_fn(Device::new),
            source: Mutex::new(source),
            one_pad,
            state: Mutex::new(State {
                slots: Default::default(),
                callbacks: Vec::new(),
                pending: Vec::new(),
                running: Vec::new(),
            }),
            returned: Condvar::new(),
        }));
        // SAFETY: just allocated and never freed; nothing else sees it yet.
        unsafe {
            (*hub).object.hub = hub;
            for device in &mut (*hub).devices {
                device.hub = hub;
            }
            &*hub
        }
    }

    /// A hub over the host's input, polled from now on.
    fn start(source: Box<dyn Source>) -> &'static Hub {
        let hub = Hub::new(source, one_pad());
        hub.poll();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        hub
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Reads the host once; device callbacks run on the calling thread.
    fn poll(&self) {
        let (pads, keys, mouse_pad, mouse) = {
            let mut source = lock(&self.source);
            let pads: [_; PADS] = std::array::from_fn(|slot| source.pad(slot));
            let keys = source.keys();
            // Run `mouse_pad()` before `mouse()` so auto-capture engages on the first
            // focused poll without briefly blinking device=6 (MOUSE) connected→disconnected.
            let mouse_pad = source.mouse_pad();
            let mouse = source.mouse();
            (pads, keys, mouse_pad, mouse)
        };
        let events = self
            .state()
            .poll(&self.devices, self.one_pad, pads, keys, mouse, mouse_pad);
        self.deliver(events);
    }

    /// Runs callbacks, never under our lock: they call back into us. One
    /// unregistered since the event was taken does not run, and
    /// `UnregisterCallback` waits for one that runs.
    fn deliver(&self, events: Vec<Event>) {
        let me = std::thread::current().id();
        for e in events {
            let r = e.registration;
            {
                let mut state = self.state();
                if !state.callbacks.iter().any(|c| c.token == r.token) {
                    continue;
                }
                state.running.push((r.token, me));
            }
            (r.callback)(
                r.token,
                r.context as *mut c_void,
                &self.devices[e.device],
                e.timestamp,
                e.current,
                e.previous,
            );
            let mut state = self.state();
            if let Some(i) = state.running.iter().position(|&x| x == (r.token, me)) {
                state.running.swap_remove(i);
            }
            self.returned.notify_all();
        }
    }

    fn index(&self, device: *const Device) -> Option<usize> {
        self.devices.iter().position(|d| std::ptr::eq(d, device))
    }
}

impl State {
    fn poll(
        &mut self,
        devices: &[Device; DEVICES],
        one_pad: bool,
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        mouse: Option<MouseState>,
        mouse_pad: PadState,
    ) -> Vec<Event> {
        let now = now();
        let mut events = std::mem::take(&mut self.pending);
        self.update(devices, MOUSE, mouse.map(Value::Mouse), now, &mut events);
        // Re-read the live mouse right stick *while holding the state lock* (P1-1)
        // so the poll thread can never overwrite a fresher `current_reading` sample.
        #[allow(unused_mut)]
        let mut mouse_pad = mouse_pad;
        #[cfg(windows)]
        if MOUSE_CAMERA_CAPTURED.load(Ordering::Relaxed) {
            mouse_pad.right_x = f32::from_bits(LIVE_MOUSE_RX_BITS.load(Ordering::Relaxed));
            mouse_pad.right_y = f32::from_bits(LIVE_MOUSE_RY_BITS.load(Ordering::Relaxed));
        }
        static TITLE_KEYBOARD: LazyLock<bool> = LazyLock::new(|| {
            std::env::var_os("VICTORY_TITLE_KEYBOARD").is_none_or(|v| v != "0")
        });
        let kb_pad = fallback(&keys);
        let title_keys = if *TITLE_KEYBOARD { keys } else { Vec::new() };
        let stand_in = merged(kb_pad, mouse_pad);
        if one_pad {
            let non_mouse = pads.into_iter().flatten().fold(kb_pad, merged);
            #[cfg(windows)]
            {
                BASE_RIGHT_X_BITS.store(non_mouse.right_x.to_bits(), Ordering::Relaxed);
                BASE_RIGHT_Y_BITS.store(non_mouse.right_y.to_bits(), Ordering::Relaxed);
            }
            let pad = merged(non_mouse, mouse_pad);
            self.update(devices, FALLBACK, Some(Value::Pad(pad)), now, &mut events);
            self.update(devices, KEYBOARD, Some(Value::Keys(title_keys)), now, &mut events);
            return events;
        }
        #[cfg(windows)]
        {
            BASE_RIGHT_X_BITS.store(kb_pad.right_x.to_bits(), Ordering::Relaxed);
            BASE_RIGHT_Y_BITS.store(kb_pad.right_y.to_bits(), Ordering::Relaxed);
        }
        let any_pad = pads.iter().any(Option::is_some);
        for (slot, pad) in pads.into_iter().enumerate() {
            self.update(devices, slot, pad.map(Value::Pad), now, &mut events);
        }
        let fallback = (!any_pad).then_some(Value::Pad(stand_in));
        self.update(devices, FALLBACK, fallback, now, &mut events);
        self.update(devices, KEYBOARD, Some(Value::Keys(title_keys)), now, &mut events);
        events
    }

    /// Records a device's state: a reading when it changed, callbacks when
    /// the device came or went. For gamepads, latches newly pressed buttons
    /// until the title reads them and collapses unseen intermediate readings
    /// so `previous_reading(current)` always points to the last reading the
    /// title actually saw (prevents dropped taps when mouse/steering moves).
    fn update(
        &mut self,
        devices: &[Device; DEVICES],
        index: usize,
        value: Option<Value>,
        now: u64,
        events: &mut Vec<Event>,
    ) {
        let slot = &mut self.slots[index];
        let was = slot.connected;
        slot.connected = value.is_some();
        let value = value.map(|v| match v {
            Value::Pad(mut pad) if slot.handed != 0 => {
                let handed_buttons = slot
                    .history
                    .iter()
                    .rev()
                    .find(|r| r.sequence == slot.handed)
                    .and_then(|r| match r.value {
                        Value::Pad(p) => Some(p.buttons),
                        _ => None,
                    })
                    .unwrap_or(0);
                slot.latch |= pad.buttons & !handed_buttons;
                pad.buttons |= slot.latch;
                Value::Pad(pad)
            }
            other => other,
        });
        if let Some(value) = value
            && (!was || slot.history.back().is_none_or(|r| r.value != value))
        {
            // Collapse an intermediate pad reading the title never observed so
            // `previous_reading(current)` stays anchored on `slot.handed`.
            if matches!(value, Value::Pad(_))
                && slot.handed != 0
                && slot.history.back().is_some_and(|r| {
                    r.sequence > slot.handed && r.refs.load(Ordering::Relaxed) == 1
                })
            {
                slot.history.pop_back();
            }
            slot.sequence += 1;
            if slot.history.len() == HISTORY {
                slot.history.pop_front();
            }
            slot.history.push_back(Ref::new(Reading {
                vtable: &READING,
                refs: AtomicU32::new(1),
                device: &devices[index],
                sequence: slot.sequence,
                timestamp: now,
                value,
            }));
        }
        if was != slot.connected {
            tracing::info!(device = index, kind = kind(index), connected = !was, "input device");
            if !slot.connected {
                slot.handed = 0;
                slot.latch = 0;
            }
            if index == MOUSE && !slot.connected {
                slot.history.clear();
            }
            let (current, previous) = if was {
                (0, STATUS_CONNECTED)
            } else {
                (STATUS_CONNECTED, 0)
            };
            events.extend(
                self.callbacks
                    .iter()
                    .filter(|r| r.matches(devices, index) && r.status & STATUS_CONNECTED != 0)
                    .map(|r| r.event(index, now, current, previous)),
            );
        }
    }
}

#[cfg(windows)]
fn host() -> Box<dyn Source> {
    Box::new(host::Host::default())
}

#[cfg(not(windows))]
fn host() -> Box<dyn Source> {
    struct Nothing;
    impl Source for Nothing {
        fn pad(&mut self, _: usize) -> Option<PadState> {
            None
        }
        fn keys(&mut self) -> Vec<KeyState> {
            Vec::new()
        }
        fn rumble(&mut self, _: usize, _: u16, _: u16) {}
    }
    Box::new(Nothing)
}

static HUB: LazyLock<&'static Hub> = LazyLock::new(|| Hub::start(host()));

type This = *const Object;
type Out = *mut *const c_void;

/// The DLL's only export (ordinal 1): the input object, static and shared.
pub extern "system" fn GameInputCreate(out: *mut This) -> HRESULT {
    tracing::info!("GameInputCreate");
    if out.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: checked non-null; the title passes room for a pointer.
    unsafe { out.write(&HUB.object) };
    S_OK
}

fn hub(this: This) -> &'static Hub {
    // SAFETY: `this` is a hub's object; hubs are never freed.
    unsafe { &*(*this).hub }
}

/// Clears a COM out pointer and returns `hr`.
fn fail(out: Out, hr: HRESULT) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null; the title passes room for a pointer.
        unsafe { out.write(std::ptr::null()) };
    }
    hr
}

/// Gives the title a reference to `reading`, or fails as with none.
fn hand(out: Out, reading: Option<&Ref>) -> HRESULT {
    match reading {
        _ if out.is_null() => E_INVALIDARG,
        Some(reading) => {
            // SAFETY: checked non-null; the title passes room for a pointer.
            unsafe { out.write(reading.share().cast()) };
            S_OK
        }
        None => fail(out, READING_NOT_FOUND),
    }
}

extern "system" fn no_interface(_: *const c_void, _iid: *const c_void, out: Out) -> HRESULT {
    tracing::warn!("input QueryInterface not implemented");
    fail(out, E_NOINTERFACE)
}
/// The input object and devices live as long as the process.
extern "system" fn add_ref(_: *const c_void) -> u32 {
    1
}

extern "system" fn timestamp(_: This) -> u64 {
    now()
}

extern "system" fn current_reading(
    this: This,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    // Drain accumulated raw mouse movement on the title's actual frame read
    // (rate-limited to >=10 ms so multiple reads in the same frame share one
    // smooth velocity sample) and push a fresh GameInput reading with a new
    // sequence number & timestamp so mouse-only camera turns are never skipped.
    #[cfg(windows)]
    let sampled_mouse = if kind & GAMEPAD_KIND != 0 && MOUSE_CAMERA_CAPTURED.load(Ordering::Relaxed)
    {
        host::sample_mouse_camera_on_read()
    } else {
        None
    };
    let mut state = hub.state();
    #[cfg(windows)]
    if let Some((rx, ry)) = sampled_mouse
        && state.slots[FALLBACK].connected
        && let Some(prev_pad) = state.slots[FALLBACK]
            .history
            .back()
            .and_then(|r| match r.value {
                Value::Pad(p) => Some(p),
                _ => None,
            })
    {
        let base_rx = f32::from_bits(BASE_RIGHT_X_BITS.load(Ordering::Relaxed));
        let base_ry = f32::from_bits(BASE_RIGHT_Y_BITS.load(Ordering::Relaxed));
        let mut next = prev_pad;
        next.right_x = if rx.abs() > base_rx.abs() { rx } else { base_rx };
        next.right_y = if ry.abs() > base_ry.abs() { ry } else { base_ry };
        if next != prev_pad {
            let mut ignored = Vec::new();
            state.update(
                &hub.devices,
                FALLBACK,
                Some(Value::Pad(next)),
                now(),
                &mut ignored,
            );
        }
    }
    let newest = |i: usize| {
        state.slots[i]
            .history
            .back()
            .filter(|r| r.kind() & kind != 0)
    };
    let found = if device.is_null() {
        (0..DEVICES)
            .filter(|&i| state.slots[i].connected)
            .filter_map(|i| newest(i).map(|r| (i, r)))
            .max_by_key(|(_, r)| r.timestamp)
    } else {
        match hub.index(device) {
            None => return fail(out, E_INVALIDARG),
            Some(i) if !state.slots[i].connected => return fail(out, DEVICE_DISCONNECTED),
            Some(i) => newest(i).map(|r| (i, r)),
        }
    };
    let handed = found.map(|(i, r)| (i, r.sequence));
    tracing::trace!(
        kind = format_args!("{kind:#x}"),
        device = ?hub.index(device),
        sequence = handed.map(|(_, seq)| seq),
        "current reading"
    );
    let hr = hand(out, found.map(|(_, r)| r));
    if hr == S_OK
        && let Some((idx, seq)) = handed
        && self::kind(idx) == GAMEPAD_KIND
    {
        state.slots[idx].handed = seq;
        state.slots[idx].latch = 0;
    }
    hr
}

/// The reading after (`forward`) or before `reference` on its device.
fn relative(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
    forward: bool,
) -> HRESULT {
    if reference.is_null() {
        return fail(out, E_INVALIDARG);
    }
    let hub = hub(this);
    // SAFETY: a reading we handed out and the title still holds.
    let reference = unsafe { &*reference };
    // shortcut: with no device given only the reference's device is walked,
    // not every device's readings in time order; the title walks
    // only keyboard readings (one device) and the current pad's previous one.
    let Some(index) = hub.index(reference.device) else {
        return fail(out, E_INVALIDARG);
    };
    if !device.is_null() && !std::ptr::eq(device, reference.device) {
        return fail(out, E_INVALIDARG);
    }
    let state = hub.state();
    let history = &state.slots[index].history;
    if history
        .front()
        .is_none_or(|oldest| reference.sequence < oldest.sequence)
    {
        return fail(out, REFERENCE_TOO_OLD);
    }
    let wanted = |r: &&Ref| r.kind() & kind != 0;
    let found = if forward {
        history
            .iter()
            .filter(|r| r.sequence > reference.sequence)
            .find(wanted)
    } else {
        history
            .iter()
            .rev()
            .filter(|r| r.sequence < reference.sequence)
            .find(wanted)
    };
    hand(out, found)
}
extern "system" fn next_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, true)
}
extern "system" fn previous_reading(
    this: This,
    reference: *const Reading,
    kind: u32,
    device: *const Device,
    out: Out,
) -> HRESULT {
    relative(this, reference, kind, device, out, false)
}
/// The device's reading at `time`, among those still kept.
extern "system" fn temporal_reading(
    this: This,
    time: u64,
    device: *const Device,
    out: Out,
) -> HRESULT {
    let hub = hub(this);
    let Some(index) = hub.index(device) else {
        return fail(out, E_INVALIDARG);
    };
    let state = hub.state();
    let history = &state.slots[index].history;
    hand(out, history.iter().rev().find(|r| r.timestamp <= time))
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

fn token(out: *mut u64) -> HRESULT {
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed)) };
    }
    S_OK
}

// shortcut: reading callbacks never run; the title registers none
// (it polls).
extern "system" fn register_reading(
    _: This,
    _device: *const c_void,
    _kind: u32,
    _threshold: f32,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    tracing::warn!("input reading callbacks are never called");
    token(out)
}

/// Device callbacks run on our poll thread when a device comes or goes.
/// Enumeration reports the devices already there: blocking on the caller's
/// thread before we return (the title registers holding a lock its callback
/// takes again), asynchronous on the next poll.
extern "system" fn register_device(
    this: This,
    device: *const Device,
    kind: u32,
    status: u32,
    enumeration: u32,
    context: *mut c_void,
    callback: Option<DeviceCallback>,
    out: *mut u64,
) -> HRESULT {
    let Some(callback) = callback else {
        return E_INVALIDARG;
    };
    let hub = hub(this);
    let registration = Registration {
        token: NEXT_TOKEN.fetch_add(1, Ordering::Relaxed),
        device: device as usize,
        kind,
        status,
        context: context as usize,
        callback,
    };
    let mut found = Vec::new();
    {
        let mut state = hub.state();
        if enumeration != 0 && status & STATUS_CONNECTED != 0 {
            let now = now();
            found = (0..DEVICES)
                .filter(|&i| state.slots[i].connected && registration.matches(&hub.devices, i))
                .map(|i| registration.event(i, now, STATUS_CONNECTED, 0))
                .collect();
        }
        tracing::info!(
            kind = format_args!("{kind:#x}"),
            enumeration,
            devices = found.len(),
            "input device callback"
        );
        state.callbacks.push(registration);
        if enumeration == ASYNC_ENUMERATION {
            state.pending.append(&mut found);
        }
    }
    if !out.is_null() {
        // SAFETY: checked non-null.
        unsafe { out.write(registration.token) };
    }
    hub.deliver(found);
    S_OK
}
/// Guide button and keyboard layout callbacks: neither ever changes here.
extern "system" fn register_other(
    _: This,
    _device: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> HRESULT {
    token(out)
}

fn forget(this: This, token: u64) {
    let mut state = hub(this).state();
    state.callbacks.retain(|r| r.token != token);
    state.pending.retain(|e| e.registration.token != token);
}
extern "system" fn stop_callback(this: This, token: u64) {
    forget(this, token);
}
/// Stops the callback, then waits up to `timeout` µs for a call of it that
/// is running; false on time-out, or from inside that callback (it cannot
/// wait for itself), as documented. Either way it is never called again.
extern "system" fn unregister_callback(this: This, token: u64, timeout: u64) -> bool {
    forget(this, token);
    let hub = hub(this);
    let me = std::thread::current().id();
    let deadline = Instant::now().checked_add(Duration::from_micros(timeout));
    let mut state = hub.state();
    loop {
        let running = state.running.iter().filter(|r| r.0 == token);
        if running.clone().any(|r| r.1 == me) {
            return false;
        }
        if running.count() == 0 {
            return true;
        }
        state = match deadline {
            None => hub.returned.wait(state).unwrap_or_else(PoisonError::into_inner),
            Some(deadline) => {
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return false;
                };
                let waited = hub.returned.wait_timeout(state, left);
                waited.unwrap_or_else(PoisonError::into_inner).0
            }
        };
    }
}

/// Dispatcher and aggregate device: no title of ours asks for them.
extern "system" fn create_dispatcher(_: This, out: Out) -> HRESULT {
    tracing::warn!("input dispatcher not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn create_aggregate(_: This, _kind: u32, out: Out) -> HRESULT {
    tracing::warn!("aggregate input device not implemented");
    fail(out, E_NOTIMPL)
}
extern "system" fn find_by_id(this: This, id: *const [u8; 32], out: Out) -> HRESULT {
    if id.is_null() || out.is_null() {
        return fail(out, E_INVALIDARG);
    }
    // SAFETY: checked non-null; the title passes a device id.
    let id = unsafe { &*id };
    let hub = hub(this);
    match hub.devices.iter().find(|d| {
        d.info.id == *id && (d.index != MOUSE || hub.state().slots[MOUSE].connected)
    }) {
        Some(device) => {
            // SAFETY: checked non-null.
            unsafe { out.write((device as *const Device).cast()) };
            S_OK
        }
        None => fail(out, DEVICE_NOT_FOUND),
    }
}
/// Lookup by object, platform handle or platform string: our devices have
/// none of these.
extern "system" fn find_device(_: This, _value: *const c_void, out: Out) -> HRESULT {
    fail(out, DEVICE_NOT_FOUND)
}
extern "system" fn enable_oem_device(
    _: This,
    _vendor: u16,
    _product: u16,
    _interface: u8,
    _collection: u8,
) -> HRESULT {
    S_OK
}
extern "system" fn set_focus_policy(_: This, _policy: u32) {}

static INPUT: Table<22> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    timestamp as *const (),           // 0x18
    current_reading as *const (),     // 0x20
    next_reading as *const (),        // 0x28
    previous_reading as *const (),    // 0x30
    temporal_reading as *const (),    // 0x38
    register_reading as *const (),    // 0x40
    register_device as *const (),     // 0x48
    register_other as *const (),      // 0x50 guide button
    register_other as *const (),      // 0x58 keyboard layout
    stop_callback as *const (),       // 0x60
    unregister_callback as *const (), // 0x68
    create_dispatcher as *const (),   // 0x70
    create_aggregate as *const (),    // 0x78
    find_by_id as *const (),          // 0x80
    find_device as *const (),         // 0x88 by object
    find_device as *const (),         // 0x90 by platform handle
    find_device as *const (),         // 0x98 by platform string
    enable_oem_device as *const (),   // 0xa0
    set_focus_policy as *const (),    // 0xa8
]);

extern "system" fn device_info(this: *const Device) -> *const DeviceInfo {
    // SAFETY: one of our devices.
    unsafe { &(*this).info }
}
extern "system" fn device_status(this: *const Device) -> u32 {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    if device.hub().state().slots[device.index].connected {
        STATUS_CONNECTED
    } else {
        0
    }
}
// shortcut: trigger motors are dropped (XInput has none). The host API that
// drives them without a redistributable is Windows.Gaming.Input (WinRT
// `Gamepad.Vibration`), which needs WinRT bindings this crate lacks outside
// diagnostics builds; the title sends trigger levels in slot 0x50.
extern "system" fn set_rumble(this: *const Device, params: *const [f32; 4]) {
    // SAFETY: one of our devices.
    let device = unsafe { &*this };
    let one_pad = device.hub().one_pad;
    if device.index >= PADS && !(one_pad && device.index == FALLBACK) {
        return;
    }
    let [low, high, ..] = if params.is_null() {
        [0.0; 4]
    } else {
        // SAFETY: checked non-null; four motor levels.
        unsafe { *params }
    };
    let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
    let mut source = lock(&device.hub().source);
    if one_pad {
        // The one pad is every host pad.
        for slot in 0..PADS {
            if source.pad(slot).is_some() {
                source.rumble(slot, speed(low), speed(high));
            }
        }
    } else {
        source.rumble(device.index, speed(low), speed(high));
    }
}
extern "system" fn unsupported<const SLOT: usize>(_: *const c_void) -> HRESULT {
    tracing::warn!(
        slot = format_args!("{SLOT:#x}"),
        "input device method not implemented"
    );
    E_NOTIMPL
}

static DEVICE: Table<21> = Table([
    no_interface as *const (),        // 0x00
    add_ref as *const (),             // 0x08 AddRef
    add_ref as *const (),             // 0x10 Release
    device_info as *const (),         // 0x18
    device_status as *const (),       // 0x20
    unsupported::<0x28> as *const (), // battery
    unsupported::<0x30> as *const (), // force feedback
    unsupported::<0x38> as *const (), //
    unsupported::<0x40> as *const (), //
    unsupported::<0x48> as *const (), // haptics
    set_rumble as *const (),          // 0x50
    unsupported::<0x58> as *const (), // input synchronization
    unsupported::<0x60> as *const (), //
    unsupported::<0x68> as *const (), // power off
    unsupported::<0x70> as *const (), // raw device access
    unsupported::<0x78> as *const (), //
    unsupported::<0x80> as *const (), //
    unsupported::<0x88> as *const (), //
    unsupported::<0x90> as *const (), //
    unsupported::<0x98> as *const (), //
    unsupported::<0xa0> as *const (), //
]);

fn reading<'a>(this: *const Reading) -> &'a Reading {
    // SAFETY: a reading we handed out and the title still holds.
    unsafe { &*this }
}
extern "system" fn reading_add_ref(this: *const Reading) -> u32 {
    reading(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}
extern "system" fn reading_release(this: *const Reading) -> u32 {
    let left = reading(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference is gone; `Ref::new` boxed it.
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
extern "system" fn input_kind(this: *const Reading) -> u32 {
    reading(this).kind()
}
extern "system" fn sequence_number(this: *const Reading, kind: u32) -> u64 {
    let reading = reading(this);
    if reading.kind() & kind != 0 {
        reading.sequence
    } else {
        0
    }
}
extern "system" fn reading_timestamp(this: *const Reading) -> u64 {
    reading(this).timestamp
}
extern "system" fn reading_device(this: *const Reading, out: *mut *const Device) {
    if !out.is_null() {
        // SAFETY: checked non-null; devices need no reference.
        unsafe { out.write(reading(this).device) };
    }
}
extern "system" fn key_count(this: *const Reading) -> u32 {
    match &reading(this).value {
        Value::Keys(keys) => keys.len() as u32,
        _ => 0,
    }
}
extern "system" fn key_state(this: *const Reading, count: u32, out: *mut KeyState) -> u32 {
    let Value::Keys(keys) = &reading(this).value else {
        return 0;
    };
    if out.is_null() {
        return 0;
    }
    let n = keys.len().min(count as usize);
    // SAFETY: the title passes room for `count` keys.
    unsafe { std::ptr::copy_nonoverlapping(keys.as_ptr(), out, n) };
    n as u32
}
extern "system" fn gamepad_state(this: *const Reading, out: *mut PadState) -> bool {
    match &reading(this).value {
        Value::Pad(state) if !out.is_null() => {
            // SAFETY: checked non-null.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
}
extern "system" fn mouse_state(this: *const Reading, out: *mut MouseState) -> bool {
    match &reading(this).value {
        Value::Mouse(state) if !out.is_null() => {
            // SAFETY: the caller supplies room for the v0 state.
            unsafe { out.write(*state) };
            true
        }
        _ => false,
    }
}
/// Kinds our devices do not have: no count, no state.
extern "system" fn nothing(_: *const c_void) -> usize {
    0
}

static READING: Table<25> = Table([
    no_interface as *const (),      // 0x00
    reading_add_ref as *const (),   // 0x08
    reading_release as *const (),   // 0x10
    input_kind as *const (),        // 0x18
    sequence_number as *const (),   // 0x20
    reading_timestamp as *const (), // 0x28
    reading_device as *const (),    // 0x30
    nothing as *const (),           // 0x38 raw report
    nothing as *const (),           // 0x40 controller axes, buttons, switches
    nothing as *const (),           // 0x48
    nothing as *const (),           // 0x50
    nothing as *const (),           // 0x58
    nothing as *const (),           // 0x60
    nothing as *const (),           // 0x68
    key_count as *const (),         // 0x70
    key_state as *const (),         // 0x78
    mouse_state as *const (),       // 0x80 mouse
    nothing as *const (),           // 0x88 touch
    nothing as *const (),           // 0x90
    nothing as *const (),           // 0x98 motion
    nothing as *const (),           // 0xa0 arcade stick
    nothing as *const (),           // 0xa8 flight stick
    gamepad_state as *const (),     // 0xb0
    nothing as *const (),           // 0xb8 racing wheel
    nothing as *const (),           // 0xc0 UI navigation
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "gameinput",
        dlls: &["gameinput.dll"],
        // Titles import it by ordinal only.
        exports: vec![HleExport {
            name: "#1",
            address: GameInputCreate as *const () as usize,
        }],
    }
}

/// Host input: XInput pads, and keyboard and mouse while our process has focus.
#[cfg(windows)]
mod host {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input as raw_input;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, VK_F7, VK_F8, VK_LBUTTON,
        VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
    };
    use windows_sys::Win32::UI::Input::XboxController::{
        XINPUT_GAMEPAD, XINPUT_GAMEPAD_A, XINPUT_GAMEPAD_B, XINPUT_GAMEPAD_BACK,
        XINPUT_GAMEPAD_DPAD_DOWN, XINPUT_GAMEPAD_DPAD_LEFT, XINPUT_GAMEPAD_DPAD_RIGHT,
        XINPUT_GAMEPAD_DPAD_UP, XINPUT_GAMEPAD_LEFT_SHOULDER, XINPUT_GAMEPAD_LEFT_THUMB,
        XINPUT_GAMEPAD_RIGHT_SHOULDER, XINPUT_GAMEPAD_RIGHT_THUMB, XINPUT_GAMEPAD_START,
        XINPUT_GAMEPAD_X, XINPUT_GAMEPAD_Y, XINPUT_STATE, XINPUT_VIBRATION, XInputGetState,
        XInputSetState,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ClipCursor, CreateWindowExW, DefWindowProcW, DispatchMessageW, GWLP_WNDPROC,
        GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow, GetMessageW,
        GetWindowThreadProcessId, MSG, SetCursorPos, SetWindowLongPtrW, WM_INPUT,
    };
    use windows_sys::core::w;

    use super::*;

    const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
    const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
    const RAW_MOUSE_MOVE_ABSOLUTE: u16 = 0x01;
    const RIDEV_INPUTSINK: u32 = 0x0000_0100;
    const VK_CAPSLOCK: i32 = 0x14;

    /// Asking XInput about an empty slot is slow; look again this often.
    const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);

    /// Minimum interval between draining accumulated raw mouse counts on title
    /// `GetCurrentReading` calls so multiple reads in the same rendered frame
    /// observe identical right-stick velocity without double-draining.
    const MIN_MOUSE_SAMPLE_DT: Duration = Duration::from_millis(10);

    struct MouseCameraSampler {
        last: Option<Instant>,
        acc: (f32, f32),
        stick: (f32, f32),
    }

    static MOUSE_SAMPLER: Mutex<MouseCameraSampler> = Mutex::new(MouseCameraSampler {
        last: None,
        acc: (0.0, 0.0),
        stick: (0.0, 0.0),
    });

    fn mouse_sens_x() -> f32 {
        static SENS: LazyLock<f32> = LazyLock::new(|| {
            std::env::var("VICTORY_MOUSE_SENS")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(1.0)
        });
        *SENS
    }

    fn mouse_sens_y() -> f32 {
        static SENS_Y: LazyLock<f32> = LazyLock::new(|| {
            std::env::var("VICTORY_MOUSE_SENS_Y")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(mouse_sens_x() * 0.85)
        });
        *SENS_Y
    }

    fn mouse_invert_y() -> bool {
        static INVERT_Y: LazyLock<bool> = LazyLock::new(|| {
            std::env::var_os("VICTORY_MOUSE_INVERT_Y").is_some_and(|v| v == "1")
        });
        *INVERT_Y
    }

    fn mouse_deadzone() -> f32 {
        static DZ: LazyLock<f32> = LazyLock::new(|| {
            std::env::var("VICTORY_MOUSE_DEADZONE")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite() && (0.0..=0.45).contains(v))
                .unwrap_or(0.18)
        });
        *DZ
    }

    fn mouse_curve() -> f32 {
        static CURVE: LazyLock<f32> = LazyLock::new(|| {
            std::env::var("VICTORY_MOUSE_CURVE")
                .ok()
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|v| v.is_finite() && (0.3..=2.0).contains(v))
                .unwrap_or(0.78)
        });
        *CURVE
    }

    fn mouse_noise_gate() -> i32 {
        static NOISE: LazyLock<i32> = LazyLock::new(|| {
            std::env::var("VICTORY_MOUSE_NOISE")
                .ok()
                .and_then(|v| v.trim().parse::<i32>().ok())
                .filter(|v| (0..=20).contains(v))
                .unwrap_or(2)
        });
        *NOISE
    }

    pub(super) fn reset_mouse_camera_sampler() {
        let mut s = lock(&MOUSE_SAMPLER);
        s.last = None;
        s.acc = (0.0, 0.0);
        s.stick = (0.0, 0.0);
    }

    /// Zeroes stale mouse-stick output if the title stopped calling `current_reading`
    /// (loading screen, pause): after 250 ms clears the stick carry/output without
    /// discarding in-flight raw deltas during gameplay stutters (100–500 ms), and
    /// after 750 ms discards accumulated raw deltas too so pauses never burst on resume.
    fn decay_stale_mouse_camera() {
        let mut s = lock(&MOUSE_SAMPLER);
        let Some(elapsed) = s.last.map(|prev| prev.elapsed()) else {
            return;
        };
        if elapsed > Duration::from_millis(250) {
            s.acc = (0.0, 0.0);
            s.stick = (0.0, 0.0);
            LIVE_MOUSE_RX_BITS.store(0, Ordering::Relaxed);
            LIVE_MOUSE_RY_BITS.store(0, Ordering::Relaxed);
        }
        if elapsed > Duration::from_millis(750) {
            RAW_MOUSE_DX.store(0, Ordering::Relaxed);
            RAW_MOUSE_DY.store(0, Ordering::Relaxed);
        }
    }

    /// True if hardware `WM_INPUT` packets arrived within the last 2 seconds.
    fn raw_mouse_fresh() -> bool {
        let last = RAW_MOUSE_LAST_US.load(Ordering::Relaxed);
        last != 0 && now().saturating_sub(last) <= 2_000_000
    }

    /// Drains hardware raw mouse deltas on the title's actual frame read,
    /// computing frame-rate-independent right-stick velocity with noise gating
    /// and leftover-count carry. Returns `Some((right_x, right_y))` on a fresh sample.
    pub(super) fn sample_mouse_camera_on_read() -> Option<(f32, f32)> {
        let mut s = lock(&MOUSE_SAMPLER);
        let now = Instant::now();
        if s.last
            .is_some_and(|prev| now.duration_since(prev) < MIN_MOUSE_SAMPLE_DT)
        {
            return None;
        }
        let dt = s
            .last
            .map_or(0.016_f32, |prev| now.duration_since(prev).as_secs_f32());
        s.last = Some(now);
        let dx = RAW_MOUSE_DX.swap(0, Ordering::Relaxed);
        let dy = RAW_MOUSE_DY.swap(0, Ordering::Relaxed);
        let (next_acc, next_stick, (rx, ry)) = mouse_camera_step(
            s.acc,
            s.stick,
            dx,
            dy,
            dt,
            mouse_sens_x(),
            mouse_sens_y(),
            mouse_invert_y(),
            DRIVE_MODE.load(Ordering::Relaxed),
            mouse_deadzone(),
            mouse_curve(),
            mouse_noise_gate(),
        );
        s.acc = next_acc;
        s.stick = next_stick;
        LIVE_MOUSE_RX_BITS.store(rx.to_bits(), Ordering::Relaxed);
        LIVE_MOUSE_RY_BITS.store(ry.to_bits(), Ordering::Relaxed);
        Some((rx, ry))
    }

    extern "system" fn raw_mouse_wndproc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_INPUT {
            let mut size = std::mem::size_of::<raw_input::RAWINPUT>() as u32;
            let header_size = std::mem::size_of::<raw_input::RAWINPUTHEADER>() as u32;
            // SAFETY: `RAWINPUT` is a plain Win32 C struct filled by `GetRawInputData`.
            let mut raw: raw_input::RAWINPUT = unsafe { std::mem::zeroed() };
            // SAFETY: valid `HRAWINPUT` handle from `WM_INPUT` and properly sized buffer.
            let got = unsafe {
                raw_input::GetRawInputData(
                    lparam as raw_input::HRAWINPUT,
                    raw_input::RID_INPUT,
                    (&raw mut raw).cast(),
                    &mut size,
                    header_size,
                )
            };
            if got != u32::MAX && raw.header.dwType == raw_input::RIM_TYPEMOUSE {
                // SAFETY: `dwType == RIM_TYPEMOUSE` selects the `mouse` union field.
                let mouse = unsafe { raw.data.mouse };
                if (mouse.usFlags & RAW_MOUSE_MOVE_ABSOLUTE) == 0
                    && (mouse.lLastX != 0 || mouse.lLastY != 0)
                {
                    push_raw_mouse_delta(mouse.lLastX, mouse.lLastY);
                }
            }
            // Per Win32 docs, `RIM_INPUT` messages must still be forwarded to
            // `DefWindowProcW` so the system can clean up the raw-input packet.
        }
        // SAFETY: standard default message processing for our message-only window.
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// Starts a dedicated message-only `HWND_MESSAGE` thread receiving hardware
    /// `WM_INPUT` mouse packets independently of the title's render/window thread
    /// so frame hitches never stall or bunch up mouse camera deltas.
    fn ensure_raw_mouse_thread() {
        static STARTED: OnceLock<()> = OnceLock::new();
        STARTED.get_or_init(|| {
            let _ = std::thread::Builder::new()
                .name("victory-rawmouse".into())
                .spawn(|| {
                    let null = std::ptr::null_mut();
                    let hwnd_message = (-3isize) as HWND;
                    // SAFETY: creates a private message-only `"STATIC"` window on this
                    // dedicated thread and registers it for raw mouse input.
                    let hwnd = unsafe {
                        CreateWindowExW(
                            0,
                            w!("STATIC"),
                            w!("victory-rawmouse"),
                            0,
                            0,
                            0,
                            0,
                            0,
                            hwnd_message,
                            null,
                            null,
                            std::ptr::null(),
                        )
                    };
                    if hwnd.is_null() {
                        tracing::warn!("dedicated raw-mouse message window failed; falling back to cursor polling");
                        return;
                    }
                    // SAFETY: window owned by this thread; `raw_mouse_wndproc` is valid for process life.
                    unsafe {
                        SetWindowLongPtrW(
                            hwnd,
                            GWLP_WNDPROC,
                            raw_mouse_wndproc as *const () as isize,
                        );
                    }
                    let device = raw_input::RAWINPUTDEVICE {
                        usUsagePage: HID_USAGE_PAGE_GENERIC,
                        usUsage: HID_USAGE_GENERIC_MOUSE,
                        dwFlags: RIDEV_INPUTSINK,
                        hwndTarget: hwnd,
                    };
                    // SAFETY: valid `RAWINPUTDEVICE` pointing at our thread's message window.
                    let ok = unsafe {
                        raw_input::RegisterRawInputDevices(
                            &device,
                            1,
                            std::mem::size_of::<raw_input::RAWINPUTDEVICE>() as u32,
                        )
                    };
                    if ok == 0 {
                        tracing::warn!("RegisterRawInputDevices failed on raw-mouse thread");
                        return;
                    }
                    // SAFETY: plain Win32 message loop for our dedicated thread's message window.
                    let mut msg: MSG = unsafe { std::mem::zeroed() };
                    while unsafe { GetMessageW(&mut msg, null, 0, 0) } > 0 {
                        // SAFETY: `msg` was initialized by `GetMessageW`.
                        unsafe { DispatchMessageW(&msg) };
                    }
                });
        });
    }

    const BUTTONS: [(u16, u32); 14] = [
        (XINPUT_GAMEPAD_START, MENU),
        (XINPUT_GAMEPAD_BACK, VIEW),
        (XINPUT_GAMEPAD_A, A),
        (XINPUT_GAMEPAD_B, B),
        (XINPUT_GAMEPAD_X, X),
        (XINPUT_GAMEPAD_Y, Y),
        (XINPUT_GAMEPAD_DPAD_UP, UP),
        (XINPUT_GAMEPAD_DPAD_DOWN, DOWN),
        (XINPUT_GAMEPAD_DPAD_LEFT, LEFT),
        (XINPUT_GAMEPAD_DPAD_RIGHT, RIGHT),
        (XINPUT_GAMEPAD_LEFT_SHOULDER, LEFT_SHOULDER),
        (XINPUT_GAMEPAD_RIGHT_SHOULDER, RIGHT_SHOULDER),
        (XINPUT_GAMEPAD_LEFT_THUMB, LEFT_STICK),
        (XINPUT_GAMEPAD_RIGHT_THUMB, RIGHT_STICK),
    ];

    /// Raw values, no dead zone: titles apply their own.
    pub(super) fn convert(pad: &XINPUT_GAMEPAD) -> PadState {
        let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
        PadState {
            buttons: BUTTONS
                .iter()
                .filter(|(host, _)| pad.wButtons & host != 0)
                .fold(0, |all, (_, bit)| all | bit),
            left_trigger: f32::from(pad.bLeftTrigger) / 255.0,
            right_trigger: f32::from(pad.bRightTrigger) / 255.0,
            left_x: stick(pad.sThumbLX),
            left_y: stick(pad.sThumbLY),
            right_x: stick(pad.sThumbRX),
            right_y: stick(pad.sThumbRY),
        }
    }

    #[derive(Default)]
    pub(super) struct Host {
        empty_until: [Option<Instant>; PADS],
        previous_cursor: Option<(i32, i32)>,
        fallback_cursor: Option<(i32, i32)>,
        fallback_seen_move: bool,
        mouse: MouseState,
        camera_captured: bool,
        user_unlocked: bool,
        toggle_held: bool,
        drive_toggle_held: bool,
        enter_vehicle_held: bool,
        clipped_bounds: Option<[i32; 4]>,
    }

    fn foreground_class_and_pid() -> (u32, String) {
        // SAFETY: plain Win32 queries on the current foreground HWND.
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return (0, String::from("<none>"));
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, &mut pid);
            let mut buf = [0u16; 64];
            let n = GetClassNameW(fg, buf.as_mut_ptr(), buf.len() as i32);
            let class = if n > 0 {
                String::from_utf16_lossy(&buf[..n as usize])
            } else {
                String::from("<unknown>")
            };
            (pid, class)
        }
    }

    fn window_screen_rect(window: HWND) -> Option<(RECT, POINT)> {
        let mut rect = RECT::default();
        // SAFETY: local output struct for the focused window.
        if unsafe { GetClientRect(window, &mut rect) } == 0 || rect.right <= 0 || rect.bottom <= 0 {
            return None;
        }
        let mut tl = POINT { x: rect.left, y: rect.top };
        let mut br = POINT { x: rect.right, y: rect.bottom };
        // SAFETY: valid client points for `window`.
        if unsafe { ClientToScreen(window, &mut tl) == 0 || ClientToScreen(window, &mut br) == 0 } {
            return None;
        }
        let screen = RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        };
        Some((
            screen,
            POINT {
                x: (tl.x + br.x) / 2,
                y: (tl.y + br.y) / 2,
            },
        ))
    }

    fn unclip_cursor() {
        // SAFETY: null releases any active cursor confinement.
        let _ = unsafe { ClipCursor(std::ptr::null()) };
    }

    impl Source for Host {
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            if self.empty_until[slot].is_some_and(|until| Instant::now() < until) {
                return None;
            }
            let mut state = XINPUT_STATE::default();
            // SAFETY: room for the state.
            if unsafe { XInputGetState(slot as u32, &mut state) } != 0 {
                self.empty_until[slot] = Some(Instant::now() + EMPTY_SLOT_RECHECK);
                return None;
            }
            self.empty_until[slot] = None;
            #[allow(unused_mut)]
            let mut pad = convert(&state.Gamepad);
            // The scripted keys (`VICTORY_KEYS`) also press the first
            // pad's buttons, by the stand-in pad's table: with a real pad
            // connected the stand-in is not there, and a title that listens
            // to the pad (the title's start screen) saw nothing.
            if slot == 0 {
                for vk in scripted() {
                    if let Some(&(_, button)) = super::FALLBACK_BUTTONS.iter().find(|(key, _)| *key == vk) {
                        pad.buttons |= button;
                    }
                }
            }
            Some(pad)
        }

        fn keys(&mut self) -> Vec<KeyState> {
            if victory_gpu::SETTINGS_MENU_OPEN.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let mut down = scripted();
            if focused_window().is_some() {
                // Left/right modifier keys only, as devices report them; no
                // mouse buttons (below 0x08). Filter our own wrapper hotkeys
                // (CapsLock=0x14, F1=0x70, F7=0x76, F8=0x77) so they never leak
                // into the title's keyboard device.
                let held: Vec<u8> = (0x08..=0xFE_u8)
                    .filter(|&vk| {
                        !(0x10..=0x12).contains(&vk)
                            && !matches!(vk, 0x14 | 0x70 | 0x76 | 0x77)
                            && !down.contains(&vk)
                    })
                    // SAFETY: plain queries.
                    .filter(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
                    .collect();
                down.extend(held);
            }
            down.into_iter()
                .map(|vk| KeyState {
                    // SAFETY: plain query.
                    scan_code: unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) },
                    virtual_key: vk,
                    // shortcut: no characters (code point 0);
                    // the title reads scan codes and virtual keys only.
                    ..Default::default()
                })
                .collect()
        }

        fn mouse(&mut self) -> Option<MouseState> {
            static ENABLED: LazyLock<bool> =
                LazyLock::new(|| std::env::var_os("VICTORY_GAMEPAD_MOUSE").is_none_or(|v| v != "0"));
            if !*ENABLED || self.camera_captured {
                self.previous_cursor = None;
                return None;
            }
            let (mut point, mut rect) = (POINT::default(), RECT::default());
            let position = focused_window().and_then(|window| {
                // SAFETY: all outputs are local and all coordinates use the same window.
                let sampled = unsafe {
                    GetCursorPos(&mut point) != 0
                        && ScreenToClient(window, &mut point) != 0
                        && GetClientRect(window, &mut rect) != 0
                        && GetForegroundWindow() == window
                };
                sampled.then_some((point.x, point.y))
            });
            let (cursor, (dx, dy)) =
                mouse_delta(self.previous_cursor, position, (rect.right, rect.bottom));
            self.previous_cursor = cursor;
            if cursor.is_none() {
                self.mouse = MouseState::default();
                return None;
            }
            self.mouse.position_x += dx;
            self.mouse.position_y += dy;
            self.mouse.buttons = 0;
            for (bit, vk) in [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].into_iter().enumerate() {
                // SAFETY: virtual-key state query.
                if unsafe { GetAsyncKeyState(i32::from(vk)) } < 0 {
                    self.mouse.buttons |= 1 << bit;
                }
            }
            Some(self.mouse)
        }

        fn mouse_pad(&mut self) -> PadState {
            static ENABLED: LazyLock<bool> = LazyLock::new(|| {
                std::env::var_os("VICTORY_MOUSE_CAMERA").is_none_or(|v| v != "0")
            });
            static AUTO_CAPTURE: LazyLock<bool> = LazyLock::new(|| {
                std::env::var_os("VICTORY_MOUSE_AUTO_CAPTURE").is_none_or(|v| v != "0")
            });
            static AUTO_DRIVE_F: LazyLock<bool> = LazyLock::new(|| {
                std::env::var_os("VICTORY_DRIVE_AUTO_F").is_none_or(|v| v != "0")
            });
            if !*ENABLED {
                return PadState::default();
            }
            ensure_raw_mouse_thread();
            let menu_open = victory_gpu::SETTINGS_MENU_OPEN.load(Ordering::Relaxed);
            let focused = if menu_open { None } else { focused_window() };
            let release_req = MOUSE_RELEASE_REQUESTED.swap(false, Ordering::Relaxed);
            let Some(window) = focused else {
                if self.camera_captured {
                    self.camera_captured = false;
                    self.clipped_bounds = None;
                    self.fallback_cursor = None;
                    self.fallback_seen_move = false;
                    MOUSE_CAMERA_CAPTURED.store(false, Ordering::Relaxed);
                    unclip_cursor();
                    RAW_MOUSE_DX.store(0, Ordering::Relaxed);
                    RAW_MOUSE_DY.store(0, Ordering::Relaxed);
                    LIVE_MOUSE_RX_BITS.store(0, Ordering::Relaxed);
                    LIVE_MOUSE_RY_BITS.store(0, Ordering::Relaxed);
                    reset_mouse_camera_sampler();
                    let (fg_pid, fg_class) = foreground_class_and_pid();
                    tracing::info!(
                        menu_open,
                        fg_pid,
                        fg_class = %fg_class,
                        "mouse camera capture released (window lost focus or menu opened)"
                    );
                } else if release_req {
                    self.clipped_bounds = None;
                    self.fallback_cursor = None;
                    self.fallback_seen_move = false;
                    unclip_cursor();
                }
                self.toggle_held = false;
                self.drive_toggle_held = false;
                self.enter_vehicle_held = false;
                return PadState::default();
            };
            if release_req && self.camera_captured {
                self.camera_captured = false;
                self.clipped_bounds = None;
                self.fallback_cursor = None;
                self.fallback_seen_move = false;
                MOUSE_CAMERA_CAPTURED.store(false, Ordering::Relaxed);
                unclip_cursor();
                RAW_MOUSE_DX.store(0, Ordering::Relaxed);
                RAW_MOUSE_DY.store(0, Ordering::Relaxed);
                LIVE_MOUSE_RX_BITS.store(0, Ordering::Relaxed);
                LIVE_MOUSE_RY_BITS.store(0, Ordering::Relaxed);
                reset_mouse_camera_sampler();
            }
            // CapsLock or F7 toggles GTA V PC driving mode manually (W=Gas RT, S=Brake/Rev LT,
            // A/D + Left/Right=Steer, Space=Handbrake RB, E=Horn L3, LMB/RMB=Drive-by LB).
            // SAFETY: plain key-state queries.
            let drive_down = unsafe {
                GetAsyncKeyState(i32::from(VK_F7)) < 0 || GetAsyncKeyState(VK_CAPSLOCK) < 0
            };
            if drive_down && !self.drive_toggle_held {
                let on = !DRIVE_MODE.fetch_xor(true, Ordering::Relaxed);
                victory_gpu::DRIVE_MODE_ACTIVE.store(on, Ordering::Relaxed);
                DRIVE_STEER_X_BITS.store(0, Ordering::Relaxed);
                tracing::info!(
                    driving_mode = on,
                    trigger = "manual",
                    "PC driving mode toggled (CapsLock / F7)"
                );
            }
            self.drive_toggle_held = drive_down;

            // F8 or middle mouse button toggles cursor-locked mouse camera.
            // SAFETY: plain key-state queries.
            let toggle_down = unsafe {
                GetAsyncKeyState(i32::from(VK_F8)) < 0
                    || GetAsyncKeyState(i32::from(VK_MBUTTON)) < 0
            };
            if toggle_down && !self.toggle_held {
                self.camera_captured = !self.camera_captured;
                self.user_unlocked = !self.camera_captured;
                self.fallback_cursor = None;
                self.fallback_seen_move = false;
                MOUSE_CAMERA_CAPTURED.store(self.camera_captured, Ordering::Relaxed);
                MOUSE_CAPTURE_REQUESTED.store(false, Ordering::Relaxed);
                RAW_MOUSE_DX.store(0, Ordering::Relaxed);
                RAW_MOUSE_DY.store(0, Ordering::Relaxed);
                LIVE_MOUSE_RX_BITS.store(0, Ordering::Relaxed);
                LIVE_MOUSE_RY_BITS.store(0, Ordering::Relaxed);
                reset_mouse_camera_sampler();
                tracing::info!(
                    captured = self.camera_captured,
                    "mouse camera to right stick toggled (F8 / Middle Click)"
                );
                if self.camera_captured {
                    if let Some((screen, center)) = window_screen_rect(window) {
                        // SAFETY: valid screen-space rectangle & center point inside our focused window.
                        unsafe {
                            let _ = ClipCursor(&screen);
                            let _ = SetCursorPos(center.x, center.y);
                        }
                        self.clipped_bounds =
                            Some([screen.left, screen.top, screen.right, screen.bottom]);
                    }
                    self.toggle_held = true;
                    return PadState::default();
                }
                self.clipped_bounds = None;
                unclip_cursor();
            }
            self.toggle_held = toggle_down;

            // Auto-capture on window click (WM_LBUTTONDOWN) or initial focus.
            let clicked = MOUSE_CAPTURE_REQUESTED.swap(false, Ordering::Relaxed);
            if !self.camera_captured && (clicked || (*AUTO_CAPTURE && !self.user_unlocked)) {
                self.camera_captured = true;
                self.user_unlocked = false;
                self.fallback_cursor = None;
                self.fallback_seen_move = false;
                MOUSE_CAMERA_CAPTURED.store(true, Ordering::Relaxed);
                RAW_MOUSE_DX.store(0, Ordering::Relaxed);
                RAW_MOUSE_DY.store(0, Ordering::Relaxed);
                LIVE_MOUSE_RX_BITS.store(0, Ordering::Relaxed);
                LIVE_MOUSE_RY_BITS.store(0, Ordering::Relaxed);
                reset_mouse_camera_sampler();
                if let Some((screen, center)) = window_screen_rect(window) {
                    // SAFETY: valid screen-space rectangle & center point inside our focused window.
                    unsafe {
                        let _ = ClipCursor(&screen);
                        let _ = SetCursorPos(center.x, center.y);
                    }
                    self.clipped_bounds =
                        Some([screen.left, screen.top, screen.right, screen.bottom]);
                }
                tracing::info!(
                    clicked,
                    "mouse camera captured automatically (F8 / Middle Click releases cursor)"
                );
                return PadState::default();
            }
            if !self.camera_captured {
                self.enter_vehicle_held = false;
                return PadState::default();
            }
            // Pressing F (enter/exit vehicle) during captured gameplay auto-toggles
            // driving mode unless `VICTORY_DRIVE_AUTO_F=0` (`CapsLock`/`F7` overrides).
            if *AUTO_DRIVE_F {
                // SAFETY: plain key-state query for F (enter/exit vehicle = Xbox Y).
                let f_down = unsafe { GetAsyncKeyState(i32::from(b'F')) } < 0;
                if f_down && !self.enter_vehicle_held {
                    let on = !DRIVE_MODE.fetch_xor(true, Ordering::Relaxed);
                    victory_gpu::DRIVE_MODE_ACTIVE.store(on, Ordering::Relaxed);
                    DRIVE_STEER_X_BITS.store(0, Ordering::Relaxed);
                    tracing::info!(
                        driving_mode = on,
                        trigger = "F",
                        "PC driving mode auto-toggled on F (CapsLock/F7 corrects if needed)"
                    );
                }
                self.enter_vehicle_held = f_down;
            }
            // Zero stale camera deflection if the title stopped polling >100 ms (loading/menu).
            decay_stale_mouse_camera();

            let Some((screen, center)) = window_screen_rect(window) else {
                return PadState::default();
            };
            let bounds = [screen.left, screen.top, screen.right, screen.bottom];
            if self.clipped_bounds != Some(bounds) {
                // SAFETY: valid screen-space rectangle inside our focused window.
                let _ = unsafe { ClipCursor(&screen) };
                self.clipped_bounds = Some(bounds);
            }
            if raw_mouse_fresh() {
                self.fallback_cursor = None;
                self.fallback_seen_move = false;
                // Re-center the hidden cursor only when it approaches the client edge
                // rather than calling SetCursorPos 125 times/sec from a worker thread.
                let mut point = POINT::default();
                // SAFETY: local output struct.
                if unsafe { GetCursorPos(&mut point) } != 0 {
                    let mx = ((screen.right - screen.left) / 4).min(80);
                    let my = ((screen.bottom - screen.top) / 4).min(80);
                    if point.x <= screen.left + mx
                        || point.x >= screen.right - mx
                        || point.y <= screen.top + my
                        || point.y >= screen.bottom - my
                    {
                        // SAFETY: center point inside our focused window.
                        let _ = unsafe { SetCursorPos(center.x, center.y) };
                    }
                }
            } else {
                // Fallback if Raw Input has not delivered packets in >2 s (e.g. RDP/Parsec):
                // re-center silently on entry (no phantom whip when a mouse sits still for 2 s)
                // and only inject genuine cursor movement if WM_INPUT remains absent.
                let mut point = POINT::default();
                // SAFETY: local output struct.
                if unsafe { GetCursorPos(&mut point) } != 0 {
                    match self.fallback_cursor {
                        None => {
                            // SAFETY: center point inside our focused window.
                            let _ = unsafe { SetCursorPos(center.x, center.y) };
                            self.fallback_cursor = Some((center.x, center.y));
                            self.fallback_seen_move = false;
                        }
                        Some((px, py)) => {
                            let dx = point.x - px;
                            let dy = point.y - py;
                            if (dx != 0 || dy != 0) && !raw_mouse_fresh() {
                                if RAW_MOUSE_PACKETS.load(Ordering::Relaxed) > 0
                                    && !self.fallback_seen_move
                                {
                                    // Give dedicated WM_INPUT thread 1 poll (~8 ms) to wake up
                                    // after idle stillness so real hardware never double-counts.
                                    self.fallback_seen_move = true;
                                    self.fallback_cursor = Some((point.x, point.y));
                                } else {
                                    RAW_MOUSE_DX.fetch_add(dx, Ordering::Relaxed);
                                    RAW_MOUSE_DY.fetch_add(dy, Ordering::Relaxed);
                                    // SAFETY: re-center cursor inside the focused game window.
                                    let _ = unsafe { SetCursorPos(center.x, center.y) };
                                    self.fallback_cursor = Some((center.x, center.y));
                                }
                            }
                        }
                    }
                }
            }
            // SAFETY: plain key-state queries.
            let lmb = unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) } < 0;
            let rmb = unsafe { GetAsyncKeyState(i32::from(VK_RBUTTON)) } < 0;
            let xb1 = unsafe { GetAsyncKeyState(i32::from(VK_XBUTTON1)) } < 0;
            let xb2 = unsafe { GetAsyncKeyState(i32::from(VK_XBUTTON2)) } < 0;
            let drive = DRIVE_MODE.load(Ordering::Relaxed);
            let mut buttons = 0;
            if xb1 {
                buttons |= RIGHT_SHOULDER;
            }
            if xb2 {
                buttons |= B;
            }
            if drive && (lmb || rmb) {
                // In Driving Mode, LMB/RMB aim & fire drive-by weapons (LB) so aiming
                // never slams the brakes (LT) or fights W=RT gas.
                buttons |= LEFT_SHOULDER;
            }
            // Right stick is merged under `State::poll`'s lock (P1-1) to eliminate races.
            PadState {
                buttons,
                left_trigger: if !drive && rmb { 1.0 } else { 0.0 },
                right_trigger: if !drive && lmb { 1.0 } else { 0.0 },
                ..Default::default()
            }
        }

        fn rumble(&mut self, slot: usize, low: u16, high: u16) {
            let speeds = XINPUT_VIBRATION {
                wLeftMotorSpeed: low,
                wRightMotorSpeed: high,
            };
            // SAFETY: a valid vibration; an empty slot just fails.
            unsafe { XInputSetState(slot as u32, &speeds) };
        }
    }

    /// `VICTORY_KEYS=<seconds>:<key>,...` holds each key for
    /// 0.2 s that long after input starts (`<from>-<to>:<key>`: all that
    /// time), with or without focus.
    fn scripted() -> Vec<u8> {
        static SCRIPT: LazyLock<(Instant, Vec<(Duration, Duration, u8)>)> = LazyLock::new(|| {
            let list = std::env::var("VICTORY_KEYS").unwrap_or_default();
            let keys = list.split(',').filter_map(|entry| {
                let (at, key) = entry.split_once(':')?;
                let vk = match key.trim() {
                    "Enter" => 0x0D,
                    "Esc" => 0x1B,
                    "Tab" => 0x09,
                    "Back" => 0x08,
                    "Up" => 0x26,
                    "Down" => 0x28,
                    "Left" => 0x25,
                    "Right" => 0x27,
                    k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
                        k.as_bytes()[0].to_ascii_uppercase()
                    }
                    _ => return None,
                };
                let time = |t: &str| Duration::try_from_secs_f64(t.trim().parse().ok()?).ok();
                let (from, to) = match at.split_once('-') {
                    Some((from, to)) => (time(from)?, time(to)?),
                    None => (time(at)?, time(at)? + Duration::from_millis(200)),
                };
                Some((from, to, vk))
            });
            (Instant::now(), keys.collect())
        });
        let (start, keys) = &*SCRIPT;
        let now = start.elapsed();
        keys.iter()
            .filter(|&&(from, to, _)| (from..to).contains(&now))
            .map(|&(_, _, vk)| vk)
            .collect()
    }

    /// The foreground window is one of ours (the title's or our fallback).
    fn focused_window() -> Option<HWND> {
        let mut process = 0;
        // SAFETY: plain queries; a null window gives process 0.
        unsafe {
            let window = GetForegroundWindow();
            GetWindowThreadProcessId(window, &mut process);
            (process == GetCurrentProcessId()).then_some(window)
        }
    }

    #[test]
    fn host_pads_convert_to_console_pads() {
        let pad = XINPUT_GAMEPAD {
            wButtons: XINPUT_GAMEPAD_A | XINPUT_GAMEPAD_START | XINPUT_GAMEPAD_DPAD_LEFT,
            bLeftTrigger: 255,
            sThumbLX: -32768,
            sThumbLY: 32767,
            ..Default::default()
        };
        let state = convert(&pad);
        assert_eq!(state.buttons, A | MENU | LEFT);
        assert_eq!(
            (
                state.left_trigger,
                state.left_x,
                state.left_y,
                state.right_x
            ),
            (1.0, -1.0, 1.0, 0.0)
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::HleResolver;
    use crate::HostPolicy;
    use victory_loader::Provenance;
    use victory_pe::ImportSymbol;

    #[derive(Default)]
    struct FakeHost {
        pads: [Option<PadState>; PADS],
        keys: Vec<KeyState>,
        mouse: Option<MouseState>,
        rumble: Vec<(usize, u16, u16)>,
    }

    struct Fake(Arc<Mutex<FakeHost>>);

    impl Source for Fake {
        fn pad(&mut self, slot: usize) -> Option<PadState> {
            self.0.lock().unwrap().pads[slot]
        }
        fn keys(&mut self) -> Vec<KeyState> {
            self.0.lock().unwrap().keys.clone()
        }
        fn mouse(&mut self) -> Option<MouseState> {
            self.0.lock().unwrap().mouse
        }
        fn rumble(&mut self, slot: usize, low: u16, high: u16) {
            self.0.lock().unwrap().rumble.push((slot, low, high));
        }
    }

    fn fake() -> (&'static Hub, Arc<Mutex<FakeHost>>) {
        fake_with(false)
    }

    fn fake_with(one_pad: bool) -> (&'static Hub, Arc<Mutex<FakeHost>>) {
        let host = Arc::new(Mutex::new(FakeHost::default()));
        let hub = Hub::new(Box::new(Fake(Arc::clone(&host))), one_pad);
        hub.poll();
        (hub, host)
    }

    fn key(virtual_key: u8) -> KeyState {
        KeyState {
            scan_code: u32::from(virtual_key) + 0x100,
            virtual_key,
            ..Default::default()
        }
    }

    fn slot<F: Copy, T>(object: *const T, offset: usize) -> F {
        // SAFETY: our objects start with their table, which has the slot.
        let f = unsafe { *(*(object as *const *const *const ())).add(offset / 8) };
        // SAFETY: the caller names the slot's signature.
        unsafe { std::mem::transmute_copy(&f) }
    }

    /// Device callbacks seen: device index, current and previous status.
    type Log = Mutex<Vec<(usize, u32, u32)>>;

    extern "system" fn record(
        _token: u64,
        context: *mut c_void,
        device: *const Device,
        _timestamp: u64,
        current: u32,
        previous: u32,
    ) {
        // SAFETY: the test passes its log and one of the hub's devices.
        let (log, index) = unsafe { (&*(context as *const Log), (*device).index) };
        log.lock().unwrap().push((index, current, previous));
    }

    fn register(hub: &Hub, kind: u32, enumeration: u32, log: &Log) -> u64 {
        type Register = extern "system" fn(
            This,
            *const Device,
            u32,
            u32,
            u32,
            *mut c_void,
            Option<DeviceCallback>,
            *mut u64,
        ) -> HRESULT;
        let mut token = 0;
        let context = log as *const Log as *mut c_void;
        let register = slot::<Register, _>(&hub.object, 0x48);
        let hr = register(
            &hub.object,
            std::ptr::null(),
            kind,
            1,
            enumeration,
            context,
            Some(record),
            &mut token,
        );
        assert_eq!(hr, S_OK);
        assert_ne!(token, 0);
        token
    }

    fn result(hr: HRESULT, out: *const c_void) -> Result<*const Reading, HRESULT> {
        if hr == S_OK {
            Ok(out.cast())
        } else {
            assert!(out.is_null());
            Err(hr)
        }
    }

    fn current(hub: &Hub, kind: u32, device: usize) -> Result<*const Reading, HRESULT> {
        type Current = extern "system" fn(This, u32, *const Device, Out) -> HRESULT;
        let mut out = std::ptr::null();
        let hr = slot::<Current, _>(&hub.object, 0x20)(
            &hub.object,
            kind,
            &hub.devices[device],
            &mut out,
        );
        result(hr, out)
    }

    fn walk(hub: &Hub, offset: usize, from: *const Reading) -> Result<*const Reading, HRESULT> {
        type Walk = extern "system" fn(This, *const Reading, u32, *const Device, Out) -> HRESULT;
        let mut out = std::ptr::null();
        let device = reading(from).device;
        let hr =
            slot::<Walk, _>(&hub.object, offset)(&hub.object, from, GAMEPAD_KIND, device, &mut out);
        result(hr, out)
    }

    fn pad(reading: *const Reading) -> PadState {
        let mut state = PadState::default();
        let get =
            slot::<extern "system" fn(*const Reading, *mut PadState) -> bool, _>(reading, 0xb0);
        assert!(get(reading, &mut state));
        state
    }

    fn stamp(reading: *const Reading) -> (u64, u64) {
        let time = slot::<extern "system" fn(*const Reading) -> u64, _>(reading, 0x28);
        let sequence = slot::<extern "system" fn(*const Reading, u32) -> u64, _>(reading, 0x20);
        (time(reading), sequence(reading, GAMEPAD_KIND))
    }

    fn release(reading: *const Reading) {
        slot::<extern "system" fn(*const Reading) -> u32, _>(reading, 0x10)(reading);
    }

    #[test]
    fn ordinal_one_resolves_to_create() {
        let r = HleResolver::new(HostPolicy::none());
        assert_eq!(
            r.classify("GameInput.dll", &ImportSymbol::Ordinal(1)),
            Some(Provenance::Hle)
        );
        assert_eq!(r.classify("GameInput.dll", &ImportSymbol::Ordinal(2)), None);
    }

    #[test]
    fn mouse_motion_clamps_to_client_and_resets_on_focus_loss() {
        let mut previous = None;
        for (point, delta) in [
            (Some((50, 40)), (0, 0)),
            (Some((30, 10)), (-20, -30)),
            (Some((200, -5)), (69, -10)),
            (Some((201, -8)), (0, 0)),
            (None, (0, 0)),
            (Some((7, 9)), (0, 0)),
        ] {
            let (cursor, motion) = mouse_delta(previous, point, (100, 80));
            assert_eq!(motion, delta);
            previous = cursor;
        }
    }

    #[test]
    fn mouse_readings_and_callbacks_in_both_pad_modes() {
        for one_pad in [false, true] {
            let (hub, host) = fake_with(one_pad);
            let log = Log::default();
            register(hub, MOUSE_KIND, 2, &log);
            let sample = MouseState {
                buttons: 5,
                position_x: -3,
                ..Default::default()
            };
            host.lock().unwrap().mouse = Some(sample);
            hub.poll();
            let r = current(hub, MOUSE_KIND, MOUSE).unwrap();
            let get =
                slot::<extern "system" fn(*const Reading, *mut MouseState) -> bool, _>(r, 0x80);
            let mut got = MouseState::default();
            assert!(get(r, &mut got));
            assert_eq!(got, sample);
            release(r);

            host.lock().unwrap().mouse = None;
            hub.poll();
            assert_eq!(current(hub, MOUSE_KIND, MOUSE), Err(DEVICE_DISCONNECTED));
            assert!(hub.state().slots[MOUSE].history.is_empty());
            assert_eq!(*log.lock().unwrap(), [(MOUSE, 3, 0), (MOUSE, 0, 3)]);
        }
    }

    #[test]
    fn pads_connect_report_and_disconnect() {
        let (hub, host) = fake();
        let log = Log::default();
        register(hub, GAMEPAD_KIND, 2, &log);
        // Blocking enumeration ran before registration returned: with no
        // host pad the keyboard's stand-in is the only one.
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

        host.lock().unwrap().pads[1] = Some(PadState {
            buttons: A,
            left_x: 0.5,
            ..Default::default()
        });
        hub.poll();
        assert_eq!(
            log.lock().unwrap()[1..],
            [(1, STATUS_CONNECTED, 0), (FALLBACK, 0, STATUS_CONNECTED)]
        );

        let first = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(first).buttons, A);
        assert_eq!(pad(first).left_x, 0.5);
        // No change, no new reading.
        hub.poll();
        let again = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(again, first);
        release(again);

        std::thread::sleep(Duration::from_millis(2));
        host.lock().unwrap().pads[1].as_mut().unwrap().buttons = B;
        hub.poll();
        let second = current(hub, GAMEPAD_KIND, 1).unwrap();
        assert_eq!(pad(second).buttons, B);
        let (t1, s1) = stamp(first);
        let (t2, s2) = stamp(second);
        assert!(t2 > t1 && s2 == s1 + 1);
        assert!(t2 <= now());

        // The title's edge check: previous of current, and back again.
        assert_eq!(walk(hub, 0x30, second), Ok(first));
        assert_eq!(walk(hub, 0x28, first), Ok(second));
        assert_eq!(walk(hub, 0x28, second), Err(READING_NOT_FOUND));
        assert_eq!(walk(hub, 0x30, first), Err(READING_NOT_FOUND));
        for r in [first, first, second, second] {
            release(r);
        }

        host.lock().unwrap().pads[1] = None;
        hub.poll();
        assert_eq!(
            log.lock().unwrap()[3..],
            [(1, 0, STATUS_CONNECTED), (FALLBACK, STATUS_CONNECTED, 0)]
        );
        assert_eq!(current(hub, GAMEPAD_KIND, 1), Err(DEVICE_DISCONNECTED));
        // The stand-in is back, at rest.
        let rest = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(rest), PadState::default());
        release(rest);
    }

    #[test]
    fn keys_feed_the_keyboard_and_the_stand_in_pad() {
        let (hub, host) = fake();
        let log = Log::default();
        register(hub, KEYBOARD_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(KEYBOARD, STATUS_CONNECTED, 0)]);

        let keys = vec![key(b'W'), key(0x0D), key(b'L'), key(b'C')];
        host.lock().unwrap().keys = keys.clone();
        hub.poll();
        let r = current(hub, KEYBOARD_KIND, KEYBOARD).unwrap();
        let count = slot::<extern "system" fn(*const Reading) -> u32, _>(r, 0x70);
        let state =
            slot::<extern "system" fn(*const Reading, u32, *mut KeyState) -> u32, _>(r, 0x78);
        assert_eq!(count(r), 4);
        let mut got = [KeyState::default(); 8];
        assert_eq!(state(r, 8, got.as_mut_ptr()), 4);
        assert_eq!(got[..4], keys[..]);
        release(r);

        let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(
            pad(r),
            PadState {
                buttons: A,
                left_y: 1.0,
                right_x: 1.0,
                right_trigger: 1.0,
                ..Default::default()
            }
        );
        release(r);
        // A keyboard reading is no gamepad reading.
        assert_eq!(current(hub, GAMEPAD_KIND, KEYBOARD), Err(READING_NOT_FOUND));
    }

    #[test]
    fn a_host_pad_feeds_the_one_pad_which_never_goes() {
        let (hub, host) = fake_with(true);
        let log = Log::default();
        register(hub, GAMEPAD_KIND, 2, &log);
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);
        let pad = |hub: &Hub| match &hub.state().slots[FALLBACK].history.back().unwrap().value {
            Value::Pad(p) => *p,
            _ => unreachable!(),
        };
        host.lock().unwrap().keys = vec![key(b'D')];
        hub.poll();
        assert_eq!(pad(hub).left_x, 1.0);
        // A pad is switched on, in any slot: its input arrives, beside the
        // keyboard's, and no device comes or goes.
        host.lock().unwrap().pads[2] = Some(PadState { buttons: A, left_y: -0.5, ..Default::default() });
        hub.poll();
        let p = pad(hub);
        assert_eq!((p.buttons, p.left_x, p.left_y), (A, 1.0, -0.5));
        let device: *const Device = &hub.devices[FALLBACK];
        set_rumble(device, &[1.0, 0.0, 0.0, 0.0]);
        assert_eq!(host.lock().unwrap().rumble, [(2, u16::MAX, 0)]);
        // And off again.
        host.lock().unwrap().pads[2] = None;
        host.lock().unwrap().keys.clear();
        hub.poll();
        assert_eq!(pad(hub), PadState::default());
        assert_eq!(log.lock().unwrap().len(), 1);
        assert!(!hub.state().slots[2].connected);
    }

    #[test]
    fn async_enumeration_waits_for_the_poll_and_unregistering_stops_callbacks() {
        let (hub, host) = fake();
        let log = Log::default();
        let token = register(hub, GAMEPAD_KIND, ASYNC_ENUMERATION, &log);
        assert!(log.lock().unwrap().is_empty());
        hub.poll();
        assert_eq!(*log.lock().unwrap(), [(FALLBACK, STATUS_CONNECTED, 0)]);

        let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
        assert!(unregister(&hub.object, token, 5000));
        host.lock().unwrap().pads[0] = Some(PadState::default());
        hub.poll();
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    #[test]
    fn unregistering_waits_for_a_running_callback() {
        use std::sync::atomic::AtomicBool;
        static INSIDE: AtomicBool = AtomicBool::new(false);
        static LEAVE: AtomicBool = AtomicBool::new(false);
        static FROM_INSIDE: AtomicU32 = AtomicU32::new(0);
        extern "system" fn slow(
            token: u64,
            context: *mut c_void,
            _: *const Device,
            _: u64,
            _: u32,
            _: u32,
        ) {
            // From inside its own callback, unregistering fails at once.
            let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(context, 0x68);
            if !unregister(context.cast(), token, 0) {
                FROM_INSIDE.fetch_add(1, Ordering::SeqCst);
            }
            INSIDE.store(true, Ordering::SeqCst);
            while !LEAVE.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let (hub, host) = fake();
        type Register = extern "system" fn(
            This,
            *const Device,
            u32,
            u32,
            u32,
            *mut c_void,
            Option<DeviceCallback>,
            *mut u64,
        ) -> HRESULT;
        let register = slot::<Register, _>(&hub.object, 0x48);
        let mut token = 0;
        let context = (&raw const hub.object).cast_mut().cast();
        assert_eq!(
            register(&hub.object, std::ptr::null(), GAMEPAD_KIND, 1, 0, context, Some(slow), &mut token),
            S_OK
        );
        host.lock().unwrap().pads[1] = Some(PadState::default());
        let poller = std::thread::spawn(|| hub.poll());
        while !INSIDE.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let unregister = slot::<extern "system" fn(This, u64, u64) -> bool, _>(&hub.object, 0x68);
        assert!(!unregister(&hub.object, token, 5000), "times out while it runs");
        let leave = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            LEAVE.store(true, Ordering::SeqCst);
        });
        let start = Instant::now();
        assert!(unregister(&hub.object, token, u64::MAX), "waits for it");
        assert!(start.elapsed() >= Duration::from_millis(40));
        assert_eq!(FROM_INSIDE.load(Ordering::SeqCst), 1);
        poller.join().unwrap();
        leave.join().unwrap();
    }

    #[test]
    fn devices_are_found_by_id_and_rumble_reaches_the_host() {
        let (hub, host) = fake();
        host.lock().unwrap().pads[2] = Some(PadState::default());
        hub.poll();
        let device = &hub.devices[2] as *const Device;
        let info = slot::<extern "system" fn(*const Device) -> *const u8, _>(device, 0x18);
        // SAFETY: the info has the id at +0x20.
        let id = unsafe { *(info(device).add(0x20) as *const [u8; 32]) };
        assert_ne!(id, [0; 32]);

        type Find = extern "system" fn(This, *const [u8; 32], Out) -> HRESULT;
        let find = slot::<Find, _>(&hub.object, 0x80);
        let mut out = std::ptr::null();
        assert_eq!(find(&hub.object, &id, &mut out), S_OK);
        assert_eq!(out, device.cast());
        assert_eq!(find(&hub.object, &[1; 32], &mut out), DEVICE_NOT_FOUND);
        assert!(out.is_null());

        type Rumble = extern "system" fn(*const Device, *const [f32; 4]);
        let rumble = slot::<Rumble, _>(device, 0x50);
        rumble(device, &[0.5, 1.0, 1.0, 1.0]);
        rumble(&hub.devices[FALLBACK], &[1.0; 4]);
        rumble(device, std::ptr::null());
        assert_eq!(host.lock().unwrap().rumble, [(2, 32767, 65535), (2, 0, 0)]);
    }

    #[test]
    fn mouse_camera_stick_gates_noise_carries_flicks_and_decays() {
        // 1-2 counts of sensor noise must stay exact zero so car follow-camera works.
        let (_, _, noise) =
            mouse_camera_step((0.0, 0.0), (0.0, 0.0), 1, 0, 0.040, 1.0, 1.0, false, false, 0.18, 0.78, 2);
        assert_eq!(noise, (0.0, 0.0));
        let (_, _, drive_noise) =
            mouse_camera_step((0.0, 0.0), (0.0, 0.0), 2, -2, 0.040, 1.0, 1.0, false, true, 0.18, 0.78, 2);
        assert_eq!(drive_noise, (0.0, 0.0));

        // Deliberate motion lifts cleanly past deadzone at both 60 FPS and 25 FPS.
        let (acc60, st60, (rx60, ry60)) =
            mouse_camera_step((0.0, 0.0), (0.0, 0.0), 14, -10, 0.016, 1.0, 1.0, false, false, 0.18, 0.78, 2);
        let (_, st25, (rx25, ry25)) =
            mouse_camera_step((0.0, 0.0), (0.0, 0.0), 35, -25, 0.040, 1.0, 1.0, false, false, 0.18, 0.78, 2);
        assert!(rx60 > 0.18 && rx60 <= 1.0);
        assert!(ry60 > 0.18 && ry60 <= 1.0);
        assert!(rx25 > 0.18 && rx25 <= 1.0);
        assert!(ry25 > 0.18 && ry25 <= 1.0);

        // Fast flick carries leftover counts into the next frame instead of discarding them.
        let (carry, _, (flick_x, _)) =
            mouse_camera_step((0.0, 0.0), (0.0, 0.0), 300, 0, 0.040, 1.0, 1.0, false, false, 0.18, 0.78, 2);
        assert!(flick_x > 0.9 && carry.0 > 100.0);

        // Stopping decays cleanly to exact (0.0, 0.0).
        let (mut a, mut st) = (acc60, st60);
        let mut out = (rx60, ry60);
        for _ in 0..6 {
            let (na, ns, o) =
                mouse_camera_step(a, st, 0, 0, 0.016, 1.0, 1.0, false, false, 0.18, 0.78, 2);
            a = na;
            st = ns;
            out = o;
        }
        assert_eq!(out, (0.0, 0.0));
        let (_, _, stop25) =
            mouse_camera_step((0.0, 0.0), st25, 0, 0, 0.040, 1.0, 1.0, false, false, 0.18, 0.78, 2);
        assert_eq!(stop25, (0.0, 0.0));
    }

    #[test]
    fn button_tap_and_mouse_motion_between_frames_preserves_edge() {
        let (hub, host) = fake_with(true);
        // Frame 1: title reads idle pad (buttons = 0).
        let r1 = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(r1).buttons, 0);

        // Between frames: user taps F (Y) and releases it while right stick moves.
        host.lock().unwrap().keys = vec![key(b'F')];
        hub.poll();
        host.lock().unwrap().keys.clear();
        host.lock().unwrap().pads[0] = Some(PadState {
            right_x: 0.4,
            ..Default::default()
        });
        hub.poll();

        // Frame 2: title reads current pad -> must see Y latched AND previous_reading == r1 (Y up).
        let r2 = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
        assert_eq!(pad(r2).buttons & Y, Y);
        let prev = walk(hub, 0x30, r2).unwrap();
        assert_eq!(prev, r1);
        assert_eq!(pad(prev).buttons & Y, 0);
        for r in [r1, prev, r2] {
            release(r);
        }
    }

    #[test]
    fn driving_mode_maps_wasd_arrows_handbrake_and_ramps_steering() {
        let keys = vec![key(b'W'), key(b'D'), key(0x20), key(b'E')];
        let (p1, s1) = fallback_for_mode(&keys, true, 0.0, 0.016);
        assert_eq!(p1.right_trigger, 1.0);
        assert_eq!(p1.left_trigger, 0.0);
        assert_eq!(p1.left_y, 0.0);
        assert!(p1.left_x >= 0.45 && p1.left_x <= 1.0);
        assert_eq!(p1.buttons, RIGHT_SHOULDER | LEFT_STICK);
        let (p2, _) = fallback_for_mode(&keys, true, s1, 0.050);
        assert_eq!(p2.left_x, 1.0);
        // Arrow Left counter-steers immediately past center.
        let left_arrow = vec![key(0x25), key(b'S')];
        let (p3, _) = fallback_for_mode(&left_arrow, true, p2.left_x, 0.016);
        assert!(p3.left_x <= -0.45);
        assert_eq!(p3.left_trigger, 1.0);
        // Releasing steering snaps back to center.
        let (p4, _) = fallback_for_mode(&[], true, p3.left_x, 0.016);
        assert_eq!(p4.left_x, 0.0);
    }
}
