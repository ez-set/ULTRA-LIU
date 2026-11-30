use core::sync::atomic::Ordering;

use embassy_rp::{
    Peri,
    pwm::{ChannelAPin, ChannelBPin, Config, Pwm, SetDutyCycle, Slice},
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};

use crate::pwm_helpers::compute_pwm_divider_and_top;
use crate::stats::{BUZZER_PROFILE, BuzzerProfile};

pub static BUZZER_COMMAND_CHANNEL: Channel<CriticalSectionRawMutex, BuzzerCommand, 16> =
    Channel::new();

/// Fire a non-blocking buzzer command. Silently drops when the queue is
/// full — buzzer feedback is non-essential and blocking a UI task on a
/// full queue is worse than a missed beep.
pub fn try_beep(cmd: BuzzerCommand) {
    let _ = BUZZER_COMMAND_CHANNEL.try_send(cmd);
}

#[derive(Debug, defmt::Format, Copy, Clone)]
pub struct BuzzerCommand {
    pub frequency_hz: u32,
    pub duration_ms: u32,
}

impl BuzzerCommand {
    pub const OK: Self = Self::new(700, 100);
    pub const ACCEPT: Self = Self::new(1400, 250);
    pub const ERROR: Self = Self::new(200, 100);
    pub const CLICK: Self = Self::new(100, 25);
    pub const CANCEL: Self = Self::new(500, 50);

    pub const fn new(frequency_hz: u32, duration_ms: u32) -> Self {
        Self {
            frequency_hz,
            duration_ms,
        }
    }

    /// Apply the current buzzer profile to a raw command. Returns None
    /// when the profile is Silent, in which case the buzzer task should
    /// skip the beep entirely.
    pub fn apply_profile(self) -> Option<Self> {
        let profile = BuzzerProfile::from_u8(BUZZER_PROFILE.load(Ordering::Relaxed));
        match profile {
            BuzzerProfile::Silent => None,
            BuzzerProfile::Chirpy => Some(self),
            BuzzerProfile::Subtle => Some(Self {
                frequency_hz: self.frequency_hz,
                // Halve durations, minimum 10 ms
                duration_ms: (self.duration_ms / 2).max(10),
            }),
        }
    }
}

pub struct Buzzer<'a> {
    config: Config,
    pwm: Pwm<'a>,
}

impl<'a> Buzzer<'a> {
    pub fn new<T: Slice>(
        slice: Peri<'a, T>,
        a: Peri<'a, impl ChannelAPin<T>>,
        b: Peri<'a, impl ChannelBPin<T>>,
    ) -> Self {
        let mut config = Config::default();
        config.phase_correct = true;
        config.enable = false;
        let pwm = Pwm::new_output_ab(slice, a, b, config.clone());
        Self { config, pwm }
    }

    pub fn enable(&mut self, frequency_hz: u32) {
        let (divider, top) = compute_pwm_divider_and_top(frequency_hz * 2);
        self.config.invert_b = true;
        self.config.top = top;
        self.config.divider = divider;
        self.config.enable = true;
        self.pwm.set_config(&self.config);
        let _ = self.pwm.set_duty_cycle_percent(50);
    }

    pub fn disable(&mut self) {
        self.config.invert_b = false;
        self.config.enable = false;
        self.pwm.set_config(&self.config);
    }
}
