use embedded_hal_async::i2c::I2c;

const ADDR: u8 = 0x60;

#[derive(Copy, Clone, defmt::Format)]
pub struct DacError;

pub struct Mcp4725<I2C: I2c> {
    i2c: I2C,
}

impl<I2C: I2c> Mcp4725<I2C> {
    pub fn new(i2c: I2C) -> Self {
        Self { i2c }
    }

    /// Fast-mode write. Silently clamps to 12 bits.
    pub async fn write_value(&mut self, value: u16) -> Result<(), DacError> {
        let value = value & 0x0FFF;
        let [upper, lower] = value.to_be_bytes();
        // Upper 4 bits are zero => fast mode + normal operation.
        self.i2c
            .write(ADDR, &[upper, lower])
            .await
            .map_err(|_| DacError)
    }

    /// Power down; places a 1 kΩ load between output and ground so the
    /// downstream current source collapses. Preferred output-off path.
    pub async fn power_down(&mut self) -> Result<(), DacError> {
        self.i2c
            .write(ADDR, &[0b0001_0000, 0b0000_0000])
            .await
            .map_err(|_| DacError)
    }
}
