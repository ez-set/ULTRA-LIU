use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_rp::{
    gpio::Input,
    i2c::{Async, I2c},
    peripherals::I2C1,
};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

use crate::ads1015::{Ads1015, Channel, Range};

type MyDevice<'a> = I2cDevice<'a, CriticalSectionRawMutex, I2c<'a, I2C1, Async>>;

/// I2C read failed. Callers should treat this as a hard fault and abort
/// any in-flight run — see `output_handler::run_once_inner`.
#[derive(Copy, Clone, defmt::Format)]
pub struct MeterError;

pub struct Meter<'a> {
    adc: Ads1015<MyDevice<'a>>,
}

impl<'a> Meter<'a> {
    pub fn new(i2c: MyDevice<'a>) -> Self {
        Self {
            adc: Ads1015::new(i2c),
        }
    }

    /// Install the ADS1015 ALERT/RDY pin (RP2040 GPIO12) and switch the
    /// chip into conversion-ready mode. Call once at init.
    pub async fn attach_ready_pin(&mut self, pin: Input<'static>) {
        self.adc.attach_ready_pin(pin).await;
    }

    pub async fn battery_voltage(&mut self) -> Result<f32, MeterError> {
        let range = Range::V2_048;
        let val = self
            .adc
            .read_channel(Channel::A1, range)
            .await
            .map_err(|_| MeterError)?;
        Ok(val as f32 * 2.0 * range.scale() as f32)
    }

    pub async fn charge_pump_voltage(&mut self) -> Result<f32, MeterError> {
        let range = Range::V4_096;
        let val = self
            .adc
            .read_channel(Channel::A3, range)
            .await
            .map_err(|_| MeterError)?;
        Ok(val as f32 * 5.7 * range.scale() as f32)
    }

    pub async fn low_side_voltage(&mut self) -> Result<f32, MeterError> {
        let range = Range::V4_096;
        let val = self
            .adc
            .read_channel(Channel::A2, range)
            .await
            .map_err(|_| MeterError)?;
        Ok(val as f32 * 5.7 * range.scale() as f32)
    }

    pub async fn delta_voltage(&mut self) -> Result<f32, MeterError> {
        Ok(self.charge_pump_voltage().await? - self.low_side_voltage().await?)
    }

    pub async fn measure_current_ma(&mut self) -> Result<f32, MeterError> {
        let range = Range::V2_048;
        let val = self
            .adc
            .read_channel(Channel::A0, range)
            .await
            .map_err(|_| MeterError)?;
        Ok(val as f32 / 0.680 * range.scale() as f32)
    }
}
