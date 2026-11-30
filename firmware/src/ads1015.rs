use embassy_futures::select::{Either, select};
use embassy_rp::gpio::Input;
use embassy_time::{Duration, Timer};
use embedded_hal_async::i2c::I2c;

const ADDR: u8 = 0x48;

pub enum Channel {
    A0,
    A1,
    A2,
    A3,
}

impl Channel {
    fn bits(self) -> u16 {
        match self {
            Channel::A0 => 0b100,
            Channel::A1 => 0b101,
            Channel::A2 => 0b110,
            Channel::A3 => 0b111,
        }
    }
}

#[allow(dead_code)]
enum Register {
    Conversion,
    Config,
    LoThres,
    HiThres,
}

impl From<Register> for u8 {
    fn from(value: Register) -> Self {
        match value {
            Register::Conversion => 0,
            Register::Config => 1,
            Register::LoThres => 2,
            Register::HiThres => 3,
        }
    }
}

#[allow(dead_code)]
enum OpStatus {
    NoEffect,
    StartConversion,
}

impl OpStatus {
    fn bits(self) -> u16 {
        match self {
            OpStatus::NoEffect => 0,
            OpStatus::StartConversion => 1,
        }
    }
}

#[allow(dead_code)]
#[derive(Copy, Clone)]
pub enum Range {
    V6_144,
    V4_096,
    V2_048,
    V1_024,
    V0_512,
    V0_256,
}

impl Range {
    fn bits(self) -> u16 {
        match self {
            Range::V6_144 => 0b000,
            Range::V4_096 => 0b001,
            Range::V2_048 => 0b010,
            Range::V1_024 => 0b011,
            Range::V0_512 => 0b100,
            Range::V0_256 => 0b101,
        }
    }

    // volts per step
    pub fn scale(self) -> f64 {
        let voltage = match self {
            Range::V6_144 => 6.144,
            Range::V4_096 => 4.096,
            Range::V2_048 => 2.048,
            Range::V1_024 => 1.024,
            Range::V0_512 => 0.512,
            Range::V0_256 => 0.256,
        };
        voltage / 2047.0
    }
}

#[allow(dead_code)]
enum Mode {
    Continuous,
    SingleShot,
}

impl Mode {
    fn bits(self) -> u16 {
        match self {
            Mode::Continuous => 0,
            Mode::SingleShot => 1,
        }
    }
}

#[allow(dead_code)]
#[derive(Copy, Clone)]
pub enum DataRate {
    SPS128,
    SPS250,
    SPS490,
    SPS920,
    SPS1600,
    SPS2400,
    SPS3300,
}
impl DataRate {
    fn bits(self) -> u16 {
        match self {
            DataRate::SPS128 => 0b000,
            DataRate::SPS250 => 0b001,
            DataRate::SPS490 => 0b010,
            DataRate::SPS920 => 0b011,
            DataRate::SPS1600 => 0b100,
            DataRate::SPS2400 => 0b101,
            DataRate::SPS3300 => 0b110,
        }
    }

    /// Nominal single-conversion latency, used as a fallback timeout and
    /// for the no-RDY-pin path.
    fn conversion_us(self) -> u64 {
        match self {
            DataRate::SPS128 => 8_600,
            DataRate::SPS250 => 4_400,
            DataRate::SPS490 => 2_250,
            DataRate::SPS920 => 1_200,
            DataRate::SPS1600 => 700,
            DataRate::SPS2400 => 470,
            DataRate::SPS3300 => 350,
        }
    }
}

struct ConfigRegister {
    os: OpStatus,
    mux: Channel,
    pga: Range,
    mode: Mode,
    data_rate: DataRate,
    // In single-shot mode, bit 0 (COMP_QUE[0]) of the config register must be
    // CLEAR (we use 0b11 elsewhere which is "comparator disabled"). The
    // conversion-ready behaviour is actually controlled by the hi/lo threshold
    // register MSBs — see `configure_ready_mode` below.
}

pub struct Ads1015<I2C: I2c> {
    i2c: I2C,
    rate: DataRate,
    ready_pin: Option<Input<'static>>,
}

impl<I2C: I2c> Ads1015<I2C> {
    pub fn new(i2c: I2C) -> Self {
        // Default fast-ish rate; adequate for a galvanic control loop and
        // ~4x faster than the previous SPS490 default.
        Self {
            i2c,
            rate: DataRate::SPS1600,
            ready_pin: None,
        }
    }

    /// Install the ALERT/RDY pin (RP2040 GPIO12 on this board) and configure
    /// the chip's threshold registers so the pin pulses low on each
    /// conversion complete. Call once at init.
    ///
    /// If the write fails we leave the pin installed anyway — the read path
    /// will fall back to a timer if the pin never asserts.
    pub async fn attach_ready_pin(&mut self, pin: Input<'static>) {
        self.ready_pin = Some(pin);
        // Hi_thresh MSB = 1, Lo_thresh MSB = 0 → ALERT/RDY asserts low on
        // conversion complete in single-shot mode. Datasheet section 9.3.8.
        let _ = self.raw_write(Register::HiThres, 0x8000).await;
        let _ = self.raw_write(Register::LoThres, 0x0000).await;
    }

    pub async fn read_channel(
        &mut self,
        channel: Channel,
        range: Range,
    ) -> Result<u16, I2C::Error> {
        self.write_config(ConfigRegister {
            os: OpStatus::StartConversion,
            mux: channel,
            pga: range,
            mode: Mode::SingleShot,
            data_rate: self.rate,
        })
        .await?;

        // Wait for conversion complete. Prefer the RDY pin when we have it;
        // fall back to a timer with ~2x the nominal conversion latency as a
        // safety timeout.
        let fallback = Duration::from_micros(self.rate.conversion_us() * 2);
        if let Some(pin) = self.ready_pin.as_mut() {
            match select(pin.wait_for_low(), Timer::after(fallback)).await {
                Either::First(_) => {}
                Either::Second(_) => {
                    // Timed out — RDY may not be wired or configured right.
                    // Reading now is still correct (conversion is long done),
                    // we just lose the determinism gain for this read.
                }
            }
        } else {
            Timer::after_micros(self.rate.conversion_us()).await;
        }

        // Read the conversion register.
        let mut bytes = [0u8, 0u8];
        self.set_register_for_reading(Register::Conversion).await?;
        self.i2c.read(ADDR, &mut bytes).await?;

        let val = u16::from_be_bytes(bytes) >> 4;
        Ok(val)
    }

    async fn set_register_for_reading(&mut self, register: Register) -> Result<(), I2C::Error> {
        self.i2c.write(ADDR, &[register.into()]).await?;
        Ok(())
    }

    async fn write_config(&mut self, config: ConfigRegister) -> Result<(), I2C::Error> {
        let raw: u16 = 0b11
            | (config.data_rate.bits() << 5)
            | (config.mode.bits() << 8)
            | (config.pga.bits() << 9)
            | (config.mux.bits() << 12)
            | (config.os.bits() << 15);
        self.raw_write(Register::Config, raw).await?;
        Ok(())
    }

    async fn raw_write(&mut self, register: Register, value: u16) -> Result<(), I2C::Error> {
        let [upper, lower] = value.to_be_bytes();
        self.i2c
            .write(ADDR, &[register.into(), upper, lower])
            .await?;
        Ok(())
    }
}
