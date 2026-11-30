pub fn compute_pwm_divider_and_top(freq: u32) -> (fixed::FixedU16<fixed::types::extra::U4>, u16) {
    let clock_freq_hz = embassy_rp::clocks::clk_sys_freq();
    let divider = 16u8; // hardcoded for now

    let top = (clock_freq_hz / (freq * divider as u32)) as u16 - 1;

    (divider.into(), top)
}
