use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_rp::{
    i2c::{Async, I2c},
    peripherals::I2C1,
};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use num_traits::float::FloatCore;

use crate::mcp4725::{DacError, Mcp4725};

// theoretical 2.2426
// experimentally determined below
pub const MAX_CURRENT_MA: f32 = 2.426;

type MyDevice<'a> = I2cDevice<'a, CriticalSectionRawMutex, I2c<'a, I2C1, Async>>;

pub struct CurrentDac<'a> {
    dac: Mcp4725<MyDevice<'a>>,
}

impl<'a> CurrentDac<'a> {
    pub fn new(i2c: MyDevice<'a>) -> Self {
        let dac = Mcp4725::new(i2c);
        Self { dac }
    }

    /// Command the DAC into power-down (1 kΩ output-to-ground). This is
    /// the primary "output off" path.
    ///
    /// On I2C failure this returns Err — the caller MUST treat this as a
    /// hard fault. Do not proceed with a run if this fails.
    pub async fn disable(&mut self) -> Result<(), DacError> {
        self.dac.power_down().await
    }

    pub async fn set_ma(&mut self, val: f32) -> Result<(), DacError> {
        let raw = (val * 4095.0 / MAX_CURRENT_MA).round() as i32;
        let raw = raw.clamp(0, 4095) as u16;
        self.dac.write_value(raw).await
    }
}
