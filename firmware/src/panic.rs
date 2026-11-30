//! Safe panic handler for a device that drives current into skin.
//!
//! On panic:
//!   1. Immediately disable PWM slice 7 (the charge pump) via direct PAC
//!      register write. No boosted rail => no current, regardless of what
//!      value the DAC is holding, regardless of the state of any async task.
//!   2. Trigger a watchdog reset so the firmware comes up cold and commands
//!      the DAC to power-down as its very first act (see main::safe_boot).
//!
//! Kept small and syscall-free so it works even from within an interrupt.
//! Do NOT allocate, log-to-i2c, or await anything here.

use core::panic::PanicInfo;
use embassy_rp::pac;

/// PWM slice index of the charge pump. Must match [`main`] / [`ChargePump`].
pub const CHARGE_PUMP_SLICE: usize = 7;

/// Register-level charge-pump kill. Safe to call from a panic or an ISR.
#[inline(always)]
pub fn kill_charge_pump() {
    // Clear the enable bit on the charge pump slice. This stops the PWM
    // outputs on both channels regardless of what config the slice held.
    pac::PWM
        .ch(CHARGE_PUMP_SLICE)
        .csr()
        .modify(|w| w.set_en(false));
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // 1) Kill the charge pump first — this is the fastest thing that
    //    guarantees no more energy is delivered to the probe.
    kill_charge_pump();

    // 2) Trigger a system reset. On RP2040 this is a Cortex-M SYSRESETREQ;
    //    the safe_boot() at the top of main() re-kills the charge pump
    //    slice on the way back up, so we come up in a known-safe state.
    cortex_m::peripheral::SCB::sys_reset();
}
