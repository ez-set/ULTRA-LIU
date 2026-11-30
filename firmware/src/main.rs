#![no_std]
#![no_main]

mod ads1015;
mod app;
mod button;
mod buzzer;
mod charge_pump;
mod current_dac;
mod gui;
mod mcp4725;
mod meter;
mod output_handler;
mod panic;
mod pwm_helpers;
mod settings;
mod stats;

use core::sync::atomic::Ordering;

use portable_atomic::AtomicI32;

use crate::{
    app::App,
    buzzer::{BUZZER_COMMAND_CHANNEL, Buzzer, BuzzerCommand},
    charge_pump::ChargePump,
    current_dac::CurrentDac,
    meter::Meter,
    output_handler::{OutputHandler, WATCHDOG_HEARTBEAT},
    panic::kill_charge_pump,
    settings::{SAVE_SETTINGS_CHANNEL, SettingsStore},
};
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_executor::{Executor, Spawner};
use embassy_rp::{
    adc, bind_interrupts,
    flash::Flash,
    gpio::{Input, Pull},
    i2c::{self, I2c},
    multicore::{Stack, spawn_core1},
    peripherals::{I2C0, I2C1, PIO0},
    pio,
    pio_programs::rotary_encoder::{Direction, PioEncoder, PioEncoderProgram},
    watchdog::Watchdog,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, mutex::Mutex};
use embassy_time::{Duration, Timer};
use static_cell::StaticCell;

use defmt_rtt as _;

bind_interrupts!(struct Irqs {
    I2C0_IRQ => i2c::InterruptHandler<I2C0>;
    I2C1_IRQ => i2c::InterruptHandler<I2C1>;
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
    ADC_IRQ_FIFO => adc::InterruptHandler;
});

/// Encoder delta accumulator. The encoder task uses `fetch_add`, the main
/// loop uses `swap(0)` — both atomic, no read-modify-write race.
static COUNT: AtomicI32 = AtomicI32::new(0);

/// Core1 stack. The output handler and its I²C traffic run here so a GUI
/// stall on core0 cannot delay a current-measurement sample or an abort
/// decision.
static mut CORE1_STACK: Stack<4096> = Stack::new();
static EXECUTOR1: StaticCell<Executor> = StaticCell::new();

#[embassy_executor::task]
async fn encoder(mut encoder: PioEncoder<'static, PIO0, 0>) {
    loop {
        let delta = match encoder.read().await {
            Direction::Clockwise => -1,
            Direction::CounterClockwise => 1,
        };
        // fetch_add is race-free with the swap in main().
        COUNT.fetch_add(delta, Ordering::Relaxed);
    }
}

#[embassy_executor::task]
async fn buzzer_handler(mut buzzer: Buzzer<'static>) {
    loop {
        let cmd = BUZZER_COMMAND_CHANNEL.receive().await;
        // Respect user's buzzer profile (Chirpy/Subtle/Silent)
        let Some(cmd) = cmd.apply_profile() else { continue };
        buzzer.enable(cmd.frequency_hz);
        Timer::after_millis(cmd.duration_ms.into()).await;
        buzzer.disable();
    }
}

#[embassy_executor::task]
async fn store_handler(store: SettingsStore<'static>) {
    store.tick_forever().await;
}

/// Lives on core1.
#[embassy_executor::task]
async fn output_handler_task(mut output_handler: OutputHandler<'static>) {
    output_handler.tick_forever().await;
}

/// Watchdog task: kicks the hardware watchdog only if the output handler's
/// heartbeat is advancing. If the core1 output handler wedges (deadlock,
/// panic path that didn't fully reset, or an I²C driver stall), the
/// watchdog fires and the device comes up cold with the DAC in power-down.
///
/// Runs on core0 — safer this way: if core1 hangs entirely, core0 can
/// still detect the heartbeat stall and force a reset.
#[embassy_executor::task]
async fn watchdog_task(mut wd: Watchdog) {
    // 3 second timeout — comfortably longer than any legit tick.
    wd.start(Duration::from_millis(3_000));
    let mut last = 0u32;
    let mut stall_count = 0u32;
    loop {
        Timer::after_millis(500).await;
        let now = WATCHDOG_HEARTBEAT.load(Ordering::Relaxed);
        if now != last {
            last = now;
            stall_count = 0;
            wd.feed();
        } else {
            stall_count = stall_count.saturating_add(1);
            // Two consecutive stalls (~1s) = suspicious but not yet lethal.
            // Six stalls (~3s) = give up and let the WD fire.
            if stall_count < 6 {
                wd.feed();
            } else {
                defmt::error!("output handler wedged; letting watchdog fire");
                // Kill the charge pump ourselves in case the panic path
                // is what's wedged.
                kill_charge_pump();
                // Stop feeding — hardware watchdog will reset us shortly.
                loop {
                    Timer::after_millis(100).await;
                }
            }
        }
    }
}

/// Uptime counter — ticks every second, signals a settings save every
/// minute so power-loss doesn't lose more than a minute of on-time.
#[embassy_executor::task]
async fn uptime_task() {
    let mut minute_ticker: u32 = 0;
    loop {
        Timer::after_millis(1000).await;
        stats::tick_uptime();
        minute_ticker = minute_ticker.wrapping_add(1);
        if minute_ticker >= 60 {
            minute_ticker = 0;
            SAVE_SETTINGS_CHANNEL.signal(());
        }
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    // ---------------- SAFE BOOT ----------------
    // Before *anything* else, make sure the charge pump PWM slice is
    // disabled. This runs immediately after the RP2040 reset, and covers
    // the case where the system was rebooted while output was live (either
    // via panic → watchdog, or by the user pulling power mid-run and
    // repowering with the DAC's last state on the bus).
    kill_charge_pump();

    let p = embassy_rp::init(Default::default());

    // Take the watchdog immediately and hand it to the watchdog task.
    let watchdog = Watchdog::new(p.WATCHDOG);

    let pio::Pio {
        mut common, sm0, ..
    } = pio::Pio::new(p.PIO0, Irqs);

    let flash = Flash::new_blocking(p.FLASH);
    let store = SettingsStore::new(flash).await;
    spawner.spawn(store_handler(store)).unwrap();

    let prg = PioEncoderProgram::new(&mut common);
    let rotary_encoder = PioEncoder::new(&mut common, sm0, p.PIN_2, p.PIN_3, &prg);

    spawner.spawn(encoder(rotary_encoder)).unwrap();

    let buzzer = Buzzer::new(p.PWM_SLICE3, p.PIN_6, p.PIN_7);
    spawner.spawn(buzzer_handler(buzzer)).unwrap();

    // Display bus @ 400 kHz (unchanged)
    let mut display_config = i2c::Config::default();
    display_config.frequency = 400_000;
    let display_i2c = i2c::I2c::new_async(p.I2C0, p.PIN_1, p.PIN_0, Irqs, display_config);

    // Control bus: bump from default 100 kHz to 400 kHz. The MCP4725,
    // ADS1015 and Dickson-side circuitry all tolerate 400 kHz and it
    // shortens every DAC write / ADC read cycle to roughly a quarter of
    // its previous latency.
    let mut control_config = i2c::Config::default();
    control_config.frequency = 400_000;
    let control_i2c = I2c::new_async(p.I2C1, p.PIN_11, p.PIN_10, Irqs, control_config);
    static CONTROL_I2C_BUS: StaticCell<
        Mutex<CriticalSectionRawMutex, I2c<'static, I2C1, i2c::Async>>,
    > = StaticCell::new();
    let control_i2c_bus = CONTROL_I2C_BUS.init(Mutex::new(control_i2c));
    let adc_i2c = I2cDevice::new(&*control_i2c_bus);
    let dac_i2c = I2cDevice::new(&*control_i2c_bus);

    // Attach the ADS1015 ALERT/RDY pin (GPIO12 on this board) to the meter
    // so single-shot reads wait on the interrupt pin instead of a timer.
    // Pull-up because the chip drives it low-active when configured for
    // conversion-ready mode.
    let adc_ready = Input::new(p.PIN_12, Pull::Up);
    let mut meter = Meter::new(adc_i2c);
    meter.attach_ready_pin(adc_ready).await;

    let current_dac = CurrentDac::new(dac_i2c);

    let charge_pump = ChargePump::new(p.PWM_SLICE7, p.PIN_14, p.PIN_15);

    // Construct the output handler. It owns the foot pedal and USB-sense
    // pins, the control I²C devices for DAC + ADC, and the charge pump —
    // everything needed to run a treatment loop independent of the GUI.
    let output_handler = OutputHandler::new(
        charge_pump,
        current_dac,
        meter,
        p.PIN_16,
        p.PIN_26,
    );

    // -------- Launch core1 and give it the output handler --------
    //
    // Core0 keeps: display, buttons, encoder polling, buzzer, watchdog,
    // uptime, settings store, GUI. Nothing on core0 can delay the
    // control loop.
    //
    // Core1 runs: output handler (foot-pedal poll, DAC writes, ADC reads,
    // ramp + LU integrator, safety checks).
    //
    // All cross-core state is already done through CriticalSectionRawMutex
    // channels and atomics (RUN_STATUS_CHANNEL, BATTERY_VOLTAGE_CHANNEL,
    // POST_RUN_SUMMARY_CHANNEL, WATCHDOG_HEARTBEAT, ...), which lock the
    // whole system so this split is safe.
    spawn_core1(
        p.CORE1,
        unsafe { &mut *core::ptr::addr_of_mut!(CORE1_STACK) },
        move || {
            let executor1 = EXECUTOR1.init(Executor::new());
            executor1.run(|s| {
                s.spawn(output_handler_task(output_handler)).unwrap();
            });
        },
    );

    // Start the watchdog task *after* core1 is spawned, so the heartbeat
    // has a chance to appear before the first check.
    spawner.spawn(watchdog_task(watchdog)).unwrap();
    spawner.spawn(uptime_task()).unwrap();

    // Chirp on boot to confirm firmware is alive.
    let _ = BUZZER_COMMAND_CHANNEL.try_send(BuzzerCommand::OK);

    let mut app = App::new(display_i2c, p.PIN_8).await;

    loop {
        // Race-free swap: encoder task uses fetch_add, we swap-to-zero here.
        let delta = COUNT.swap(0, Ordering::Relaxed);
        app.scroll(delta).await;
        app.tick_render().await;

        // Cap render rate so we don't hog the executor when nothing changes.
        Timer::after_millis(16).await;
    }
}
