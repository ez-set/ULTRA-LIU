use embassy_rp::{
    Peri,
    pac::{PADS_BANK0, pads::vals::Drive},
    pwm::{ChannelAPin, ChannelBPin, Config, Pwm, SetDutyCycle, Slice},
};

use crate::pwm_helpers::compute_pwm_divider_and_top;

pub struct ChargePump<'a> {
    config: Config,
    pwm: Pwm<'a>,
}

impl<'a> ChargePump<'a> {
    pub fn new<T: Slice>(
        slice: Peri<'a, T>,
        a: Peri<'a, impl ChannelAPin<T>>,
        b: Peri<'a, impl ChannelBPin<T>>,
    ) -> Self {
        PADS_BANK0
            .gpio(a.pin().into())
            .modify(|w| w.set_drive(Drive::_12M_A));
        PADS_BANK0
            .gpio(b.pin().into())
            .modify(|w| w.set_drive(Drive::_12M_A));

        let (divider, top) = compute_pwm_divider_and_top(10_000);
        let mut config = Config::default();
        config.invert_b = true;
        config.top = top;
        config.divider = divider;
        config.phase_correct = true;
        config.enable = false;
        let pwm = Pwm::new_output_ab(slice, a, b, config.clone());

        Self { config, pwm }
    }

    pub fn enable(&mut self) {
        self.config.enable = true;
        self.pwm.set_config(&self.config);
        self.pwm.set_duty_cycle_percent(50).unwrap();
    }

    pub fn disable(&mut self) {
        self.config.enable = false;
        self.pwm.set_config(&self.config);
    }
}
