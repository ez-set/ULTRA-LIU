//! Persistent stats and personality settings.
//!
//! Anything that should survive a power cycle and isn't a per-run parameter
//! lives here. Loaded from ekv at boot; mutations are pushed back to the
//! `SettingsStore` via the existing `SAVE_SETTINGS_CHANNEL`.
//!
//! We keep all fields as plain atomics so any task can read/update them
//! cheaply. The `SettingsStore` task serializes them to ekv on demand.

use core::sync::atomic::Ordering;

// The RP2040 (Cortex-M0+) has no hardware read-modify-write atomics, so the
// counters that use fetch_add / swap come from portable-atomic, which does
// them inside a critical section.
use portable_atomic::{AtomicU8, AtomicU32};

/// Total lye units ever delivered by this device. Monotonic.
pub static TOTAL_LU_DELIVERED_X10: AtomicU32 = AtomicU32::new(0); // stored as LU * 10

/// Number of completed treatment sessions ever. Monotonic.
pub static SESSION_COUNT: AtomicU32 = AtomicU32::new(0);

/// Total seconds the device has been powered on across all boots. Monotonic.
pub static UPTIME_SECONDS: AtomicU32 = AtomicU32::new(0);

/// Number of times the device has booted. Incremented at start of main().
pub static BOOT_COUNT: AtomicU32 = AtomicU32::new(0);

/// Buzzer/personality profile.
#[derive(Copy, Clone, PartialEq, Eq)]
#[repr(u8)]
pub enum BuzzerProfile {
    Chirpy = 0,  // full volume, cat-flavored
    Subtle = 1,  // shorter, quieter clicks
    Silent = 2,  // no buzzer at all
}

impl BuzzerProfile {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Subtle,
            2 => Self::Silent,
            _ => Self::Chirpy,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Chirpy => "Chirpy",
            Self::Subtle => "Subtle",
            Self::Silent => "Silent",
        }
    }
}

/// Currently selected buzzer profile.
pub static BUZZER_PROFILE: AtomicU8 = AtomicU8::new(BuzzerProfile::Chirpy as u8);

/// Learn-mode: when enabled, `OutputHandler` adjusts ramp_time_ms based on
/// how well the measured current tracks commanded current during the first
/// 200ms of a run.
pub static LEARN_MODE: AtomicU8 = AtomicU8::new(0);

/// Which preset slot is currently active (0..PRESET_COUNT).
/// Slot indices are stored in flash as single-digit key characters (see
/// `preset_key` in settings.rs), so keep this at 10 or fewer.
pub const PRESET_COUNT: usize = 10;
pub static ACTIVE_PRESET: AtomicU8 = AtomicU8::new(0);

/// Preset labels — kept as fixed strings indexed by preset slot.
/// User doesn't rename them from the device (no text input on the hardware),
/// but they act as location tags that get logged with sessions.
/// Names are shown in full in the top-right corner, so keep them to 8 characters.
pub const PRESET_NAMES: [&str; PRESET_COUNT] =
    ["Lip", "Chin", "Custom 1", "Arm", "Hand", "Leg", "Underarm", "Fine", "Coarse", "Custom 2"];

/// Per-preset current, lye and ramp values. Kept as atomics for the same
/// reason as the top-level settings — cheap access from any task.
pub struct PresetSlot {
    pub max_current_ua: AtomicU32,
    pub target_lye_lu: AtomicU32,
    pub ramp_time_ms: AtomicU32,
}

pub static PRESETS: [PresetSlot; PRESET_COUNT] = [
    PresetSlot {
        max_current_ua: AtomicU32::new(500),
        target_lye_lu: AtomicU32::new(40),
        ramp_time_ms: AtomicU32::new(800),
    },
    PresetSlot {
        max_current_ua: AtomicU32::new(700),
        target_lye_lu: AtomicU32::new(50),
        ramp_time_ms: AtomicU32::new(1000),
    },
    // Custom 1 keeps slot 2 and the old single "Custom" values, so anything already saved there stays put.
    PresetSlot {
        max_current_ua: AtomicU32::new(800),
        target_lye_lu: AtomicU32::new(50),
        ramp_time_ms: AtomicU32::new(1000),
    },
    // Arm, Hand, Leg, Underarm, Fine, Coarse: conservative starting points at or below Lip. Tune each on your own skin.
    PresetSlot {
        max_current_ua: AtomicU32::new(400),
        target_lye_lu: AtomicU32::new(30),
        ramp_time_ms: AtomicU32::new(800),
    },
    PresetSlot {
        max_current_ua: AtomicU32::new(400),
        target_lye_lu: AtomicU32::new(35),
        ramp_time_ms: AtomicU32::new(800),
    },
    PresetSlot {
        max_current_ua: AtomicU32::new(500),
        target_lye_lu: AtomicU32::new(40),
        ramp_time_ms: AtomicU32::new(800),
    },
    PresetSlot {
        max_current_ua: AtomicU32::new(500),
        target_lye_lu: AtomicU32::new(40),
        ramp_time_ms: AtomicU32::new(1000),
    },
    PresetSlot {
        max_current_ua: AtomicU32::new(400),
        target_lye_lu: AtomicU32::new(30),
        ramp_time_ms: AtomicU32::new(800),
    },
    PresetSlot {
        max_current_ua: AtomicU32::new(500),
        target_lye_lu: AtomicU32::new(40),
        ramp_time_ms: AtomicU32::new(1000),
    },
    PresetSlot {
        max_current_ua: AtomicU32::new(800),
        target_lye_lu: AtomicU32::new(50),
        ramp_time_ms: AtomicU32::new(1000),
    },
];

/// Atomic snapshot of the currently active preset. All three values read
/// under a critical section to prevent torn reads across concurrent updates.
pub fn active_preset_snapshot() -> (u32, u32, u32) {
    critical_section::with(|_| {
        let idx = (ACTIVE_PRESET.load(Ordering::Relaxed) as usize) % PRESET_COUNT;
        let slot = &PRESETS[idx];
        (
            slot.max_current_ua.load(Ordering::Relaxed),
            slot.target_lye_lu.load(Ordering::Relaxed),
            slot.ramp_time_ms.load(Ordering::Relaxed),
        )
    })
}

/// Add a completed session's delivered lye to the persistent total, and
/// bump the session counter. Called from OutputHandler on run completion.
pub fn record_session(delivered_lu: f32) {
    let increment = (delivered_lu * 10.0).max(0.0) as u32;
    TOTAL_LU_DELIVERED_X10.fetch_add(increment, Ordering::Relaxed);
    SESSION_COUNT.fetch_add(1, Ordering::Relaxed);
}

/// Bump the uptime counter. Called once per second from the uptime task.
pub fn tick_uptime() {
    UPTIME_SECONDS.fetch_add(1, Ordering::Relaxed);
}
