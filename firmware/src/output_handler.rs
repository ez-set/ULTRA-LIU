use core::fmt::Write;
use core::sync::atomic::Ordering;

use portable_atomic::AtomicU32;

use arrayvec::ArrayString;
use embassy_futures::select::{Either3, select3};
use embassy_rp::{
    Peri,
    gpio::{Input, Pull},
    peripherals::{PIN_16, PIN_26},
};
use embassy_sync::{
    blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, signal::Signal,
};
use embassy_time::{Duration, Instant, TimeoutError, Timer, WithTimeout};
use micromath::F32Ext;
use pio::ArrayVec;

use crate::{
    buzzer::{BUZZER_COMMAND_CHANNEL, BuzzerCommand},
    charge_pump::ChargePump,
    current_dac::{CurrentDac, MAX_CURRENT_MA},
    gui::self_test_results::{SelfTestResults, SweepPoint},
    meter::Meter,
    stats,
};

// -----------------------------------------------------------------------
// Safety thresholds
// -----------------------------------------------------------------------

/// Trip if measured current exceeds commanded by this factor. Catches DAC
/// glitches, current-sense drift, output-stage misbehavior.
const OVERCURRENT_TRIP_FACTOR: f32 = 1.25;

/// Charge pump voltage above which we consider the rail "at compliance
/// limit" (saturated). Under load a healthy pump sits ~10-13V; if we're
/// pegged at the TVS clamp region and current is still below setpoint,
/// we're not really delivering.
const COMPLIANCE_LIMIT_V: f32 = 16.5;

/// Minimum charge pump voltage required at self-test / start-of-run.
const CHARGE_PUMP_MIN_V: f32 = 8.0;

/// After N consecutive I2C errors in a run, we treat the meter as broken
/// and abort. Occasional single errors are logged and the value from the
/// prior sample is reused.
const MAX_SEQUENTIAL_I2C_ERRORS: u8 = 3;

// -----------------------------------------------------------------------
// Ring buffer for body-R sparkline in the run view.
// 64 samples, one per iteration approximately; the run view renders the
// most recent N as a sparkline in the free space of the OLED.
// -----------------------------------------------------------------------

pub const SPARKLINE_SAMPLES: usize = 64;

pub struct SparkBuffer {
    pub data: [u16; SPARKLINE_SAMPLES], // kΩ, capped at u16 max
    pub head: usize,
    pub filled: usize,
}
impl SparkBuffer {
    pub const fn new() -> Self {
        Self {
            data: [0; SPARKLINE_SAMPLES],
            head: 0,
            filled: 0,
        }
    }
    pub fn push(&mut self, kohm: u16) {
        self.data[self.head] = kohm;
        self.head = (self.head + 1) % SPARKLINE_SAMPLES;
        if self.filled < SPARKLINE_SAMPLES {
            self.filled += 1;
        }
    }
    pub fn clear(&mut self) {
        self.head = 0;
        self.filled = 0;
        self.data = [0; SPARKLINE_SAMPLES];
    }
}

// -----------------------------------------------------------------------
// Public channels / signals
// -----------------------------------------------------------------------

static OUTPUT_COMMAND_CHANNEL: Channel<CriticalSectionRawMutex, OutputCommand, 1> = Channel::new();
static ABORT_RUN_CHANNEL: Signal<CriticalSectionRawMutex, ()> = Signal::new();
pub static PAUSE_TOGGLE_CHANNEL: Signal<CriticalSectionRawMutex, ()> = Signal::new();

static SELF_TEST_RESULT_CHANNEL: Signal<CriticalSectionRawMutex, SelfTestResults> = Signal::new();
static BATTERY_VOLTAGE_CHANNEL: Signal<CriticalSectionRawMutex, f32> = Signal::new();
static RUN_STATUS_CHANNEL: Signal<CriticalSectionRawMutex, RunStatus> = Signal::new();
static RUN_ABORTED_CHANNEL: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static POST_RUN_SUMMARY_CHANNEL: Signal<CriticalSectionRawMutex, PostRunSummary> = Signal::new();

/// Watchdog heartbeat: bumped every control-loop iteration and every
/// idle-tick. A watchdog task reads this and only kicks the hardware
/// watchdog if it's advancing.
pub static WATCHDOG_HEARTBEAT: AtomicU32 = AtomicU32::new(0);

// -----------------------------------------------------------------------

enum OutputCommand {
    SelfTest,
    Run(RunParams),
}

#[derive(Copy, Clone)]
pub struct RunParams {
    pub lye_units: f32,
    pub max_current_ma: f32,
    pub ramp_time_ms: u16,
}

/// Reason a run ended.
#[derive(Copy, Clone, defmt::Format)]
pub enum RunEndReason {
    Completed,
    UserAborted,
    UsbConnected,
    Overcurrent,
    MeterFailure,
    ChargePumpFailure,
    LowBattery,
}

/// Minimum battery voltage during a run, under load. LiPo is nearly flat
/// from 3.9 V down to 3.5 V and then drops fast; 3.3 V under load means
/// the cell is close to empty, and we'd rather end a session cleanly than
/// have the DAC or charge pump glitch as supply rails collapse.
const LOW_BATTERY_ABORT_V: f32 = 3.3;

#[derive(Copy, Clone)]
pub struct PostRunSummary {
    pub delivered_lu: f32,
    pub avg_current_ma: f32,
    pub duration_ms: u32,
    pub end_reason: RunEndReason,
}

#[derive(Copy, Clone)]
pub struct RunStatus {
    pub lye_units: f32,
    pub current_ma: f32,
    pub measured_current_ma: f32,
    pub body_resistance_kohm: f32,
    pub duration_ms: u32,
    pub compliance_saturated: bool,
    pub paused: bool,
}

impl Default for RunStatus {
    fn default() -> Self {
        Self {
            lye_units: 0.0,
            current_ma: 0.0,
            measured_current_ma: 0.0,
            body_resistance_kohm: 0.0,
            duration_ms: 0,
            compliance_saturated: false,
            paused: false,
        }
    }
}

pub struct OutputHandler<'a> {
    charge_pump: ChargePump<'a>,
    current_dac: CurrentDac<'a>,
    meter: Meter<'a>,
    foot_pedal: Input<'a>,
    usb_sense: Input<'a>,
}

impl<'a> OutputHandler<'a> {
    pub fn new(
        charge_pump: ChargePump<'a>,
        current_dac: CurrentDac<'a>,
        meter: Meter<'a>,
        foot_pedal: Peri<'a, PIN_16>,
        usb_sense: Peri<'a, PIN_26>,
    ) -> Self {
        Self {
            charge_pump,
            current_dac,
            meter,
            foot_pedal: Input::new(foot_pedal, Pull::Up),
            usb_sense: Input::new(usb_sense, Pull::None),
        }
    }

    /// Command the DAC to power-down and the charge pump off. Safe to call
    /// from init before anything else has spawned.
    pub async fn safe_all_off(&mut self) {
        // Best-effort; if this fails, the panic path in main will get us.
        let _ = self.current_dac.disable().await;
        self.charge_pump.disable();
    }

    pub async fn tick_forever(&mut self) {
        loop {
            self.tick().await;
        }
    }

    async fn tick(&mut self) {
        WATCHDOG_HEARTBEAT.fetch_add(1, Ordering::Relaxed);
        match OUTPUT_COMMAND_CHANNEL
            .receive()
            .with_timeout(Duration::from_millis(100))
            .await
        {
            Ok(OutputCommand::SelfTest) => self.self_test_inner().await,
            Ok(OutputCommand::Run(params)) => self.run_inner(params).await,
            Err(TimeoutError) => {
                // Idle: poll the battery voltage. Any error → skip; the
                // display uses a cached value.
                if let Ok(v) = self.meter.battery_voltage().await {
                    BATTERY_VOLTAGE_CHANNEL.signal(v);
                }
            }
        }
    }

    async fn self_test_inner(&mut self) {
        let _ = self.current_dac.disable().await;
        self.charge_pump.enable();
        Timer::after_millis(1000).await;

        let voltage = self.meter.charge_pump_voltage().await.unwrap_or(0.0);
        defmt::info!("charge pump: {}V", voltage);

        let mut sweep = [SweepPoint::empty(); 32];
        defmt::info!(
            "\tRequested (mA)\tMeasured (mA)\tR (Ω)\tVpump (V)\t",
        );

        for (i, sample) in sweep.iter_mut().enumerate() {
            BUZZER_COMMAND_CHANNEL
                .send(BuzzerCommand::new(
                    u32::try_from(i).unwrap() * 100 + 100,
                    40,
                ))
                .await;

            let requested_current = MAX_CURRENT_MA * i as f32 / 31.0;
            if self
                .current_dac
                .set_ma(requested_current)
                .await
                .is_err()
            {
                defmt::warn!("self-test DAC write failed");
            }
            Timer::after_millis(50).await;

            let measured = self.meter.measure_current_ma().await.unwrap_or(0.0);
            let delta_v = self.meter.delta_voltage().await.unwrap_or(0.0);
            let r = if measured > 0.001 { delta_v * 1000.0 / measured } else { 0.0 };
            let vpump = self.meter.charge_pump_voltage().await.unwrap_or(0.0);

            let mut row = ArrayString::<64>::new();
            let _ = write!(
                &mut row,
                "\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t",
                requested_current, measured, r, vpump
            );
            defmt::info!("{}", row.as_str());

            *sample = SweepPoint::new(requested_current as f64, measured as f64);
        }

        self.charge_pump.disable();
        let _ = self.current_dac.disable().await;

        SELF_TEST_RESULT_CHANNEL.signal(SelfTestResults::new(voltage as f64, sweep));
    }

    async fn run_inner(&mut self, mut params: RunParams) {
        // Loop-of-runs while the foot pedal is held. Any of three things
        // ends the loop: abort signal, USB connected, or pedal released
        // (which is the natural exit from `wait_for_low`).
        loop {
            let outcome = select3(
                self.foot_pedal.wait_for_low(),
                ABORT_RUN_CHANNEL.wait(),
                self.usb_sense.wait_for_high(),
            )
            .await;

            match outcome {
                Either3::First(_) => {
                    // Debounce
                    Timer::after_millis(10).await;
                    if !self.foot_pedal.is_low() {
                        continue;
                    }

                    // Sanity: refuse to arm if USB is connected. The
                    // wait_for_high branch above handles USB-connect
                    // during idle-between-presses; this catches USB
                    // being connected at the moment of press.
                    if self.usb_sense.is_high() {
                        BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::ERROR).await;
                        break;
                    }

                    let end = self.run_once_inner(&mut params).await;
                    if !matches!(end, RunEndReason::Completed) {
                        // Anything non-clean ends the run session entirely
                        // — user has to go back to the menu and try again.
                        break;
                    }
                }
                Either3::Second(_) => break,
                Either3::Third(_) => {
                    // USB got connected mid-session (between presses).
                    BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::ERROR).await;
                    break;
                }
            }
        }

        // Ensure safe state before returning.
        let _ = self.current_dac.disable().await;
        self.charge_pump.disable();

        RUN_ABORTED_CHANNEL.signal(());
    }

    async fn run_once_inner(&mut self, params: &mut RunParams) -> RunEndReason {
        // Best-effort: start from a known state
        if self.current_dac.disable().await.is_err() {
            return RunEndReason::MeterFailure; // signal fault
        }
        self.charge_pump.enable();
        Timer::after_millis(150).await;

        // Confirm the charge pump actually came up before touching the DAC.
        let vpump = self.meter.charge_pump_voltage().await.unwrap_or(0.0);
        if vpump < CHARGE_PUMP_MIN_V {
            defmt::error!("charge pump too low: {}V", vpump);
            self.charge_pump.disable();
            return RunEndReason::ChargePumpFailure;
        }

        BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::OK).await;

        // Ramp-down window
        let mut ramp_down_start_lye =
            params.lye_units - params.ramp_time_ms as f32 * params.max_current_ma / 2.0 / 100.0;
        if ramp_down_start_lye < params.lye_units / 2.0 {
            ramp_down_start_lye = params.lye_units / 2.0;
        }

        let mut max_rampdown_current: f32 = 0.0;
        let mut top_current: f32 = 0.0;

        let mut total_lye: f32 = 0.0;
        let mut lye_sum_for_avg: f32 = 0.0;
        let mut samples: u32 = 0;
        let start = Instant::now();
        let mut last = Instant::now();
        let mut i2c_error_streak: u8 = 0;
        let mut last_measured_current: f32 = 0.0;
        let mut paused: bool = false;
        let mut pause_start: Option<Instant> = None;
        let mut total_paused_ms: u32 = 0;

        // Learn-mode state: if enabled, we watch how well measured tracks
        // commanded during the first 200ms of the run, and if measured is
        // lagging badly we quietly extend the ramp time for this run.
        let learn_mode = stats::LEARN_MODE.load(Ordering::Relaxed) != 0;
        let mut learn_committed: bool = false;
        let mut learn_tracking_error_sum: f32 = 0.0;
        let mut learn_samples: u32 = 0;

        let mut end_reason = RunEndReason::Completed;

        while total_lye < params.lye_units && self.foot_pedal.is_low() {
            WATCHDOG_HEARTBEAT.fetch_add(1, Ordering::Relaxed);

            // ---------------- Pause handling ----------------
            if PAUSE_TOGGLE_CHANNEL.try_take().is_some() {
                paused = !paused;
                if paused {
                    // Immediately zero output
                    let _ = self.current_dac.disable().await;
                    pause_start = Some(Instant::now());
                    BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::CANCEL).await;
                } else {
                    if let Some(t) = pause_start.take() {
                        total_paused_ms += t.elapsed().as_millis() as u32;
                    }
                    BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::OK).await;
                    // Adjust `last` so the ramp/lye math doesn't count paused time
                    last = Instant::now();
                }
            }

            // ---------------- USB sense (fast path) ----------------
            if self.usb_sense.is_high() {
                end_reason = RunEndReason::UsbConnected;
                break;
            }

            if paused {
                RUN_STATUS_CHANNEL.signal(RunStatus {
                    lye_units: total_lye,
                    current_ma: 0.0,
                    measured_current_ma: 0.0,
                    body_resistance_kohm: 0.0,
                    duration_ms: (start.elapsed().as_millis() as u32).saturating_sub(total_paused_ms),
                    compliance_saturated: false,
                    paused: true,
                });
                Timer::after_millis(50).await;
                continue;
            }

            // ---------------- Meter read ----------------
            let measured_current = match self.meter.measure_current_ma().await {
                Ok(v) => {
                    i2c_error_streak = 0;
                    last_measured_current = v;
                    v
                }
                Err(_) => {
                    i2c_error_streak += 1;
                    if i2c_error_streak >= MAX_SEQUENTIAL_I2C_ERRORS {
                        defmt::error!("meter I2C failure");
                        end_reason = RunEndReason::MeterFailure;
                        break;
                    }
                    last_measured_current
                }
            };

            // ---------------- Overcurrent trip ----------------
            // Only meaningful once the ramp has actually commanded a
            // nonzero current for at least a few ms.
            if start.elapsed().as_millis() > 20
                && measured_current
                    > (params.max_current_ma * OVERCURRENT_TRIP_FACTOR).max(0.1)
            {
                defmt::error!(
                    "OVERCURRENT: measured {}mA > {}mA*{}",
                    measured_current,
                    params.max_current_ma,
                    OVERCURRENT_TRIP_FACTOR
                );
                end_reason = RunEndReason::Overcurrent;
                break;
            }

            // ---------------- Low-battery abort ----------------
            // Check battery every 32nd loop iteration (~200-300 ms at the
            // loop's natural rate). A single low read requires a confirming
            // second read 10 ms later — avoids aborting on a transient
            // load spike (charge-pump cycle, DAC write stall, etc).
            if samples & 0x1F == 0 {
                if let Ok(v) = self.meter.battery_voltage().await {
                    if v < LOW_BATTERY_ABORT_V {
                        Timer::after_millis(10).await;
                        if let Ok(v2) = self.meter.battery_voltage().await {
                            if v2 < LOW_BATTERY_ABORT_V {
                                defmt::warn!("low battery abort: {}V", v2);
                                end_reason = RunEndReason::LowBattery;
                                break;
                            }
                        }
                    }
                }
            }

            // ---------------- Integrate LU ----------------
            let now = Instant::now();
            let dt_ms = (now - last).as_millis() as f32;
            last = now;
            total_lye += dt_ms * measured_current / 100.0;
            lye_sum_for_avg += measured_current * dt_ms;
            samples += 1;

            let delta = now - start;
            let effective_ms =
                (delta.as_millis() as u32).saturating_sub(total_paused_ms) as f32;

            // ---------------- Ramp planner ----------------
            let ramp_time_ms = params.ramp_time_ms as f32;
            let current = if total_lye > params.lye_units {
                0.0
            } else if total_lye > ramp_down_start_lye {
                // ramp-down (preserves original math shape)
                let span = (params.lye_units - ramp_down_start_lye).max(0.001);
                let remaining = (params.lye_units - total_lye).max(0.0);
                let c = (((top_current / params.max_current_ma)
                    * (top_current / span * remaining))
                    .sqrt())
                .min(max_rampdown_current);
                max_rampdown_current = c;
                c
            } else if effective_ms >= ramp_time_ms {
                params.max_current_ma
            } else {
                // ramp-up
                let c = params.max_current_ma * effective_ms / ramp_time_ms;
                top_current = c;
                max_rampdown_current = c;
                c
            };

            // ---------------- Learn-mode ----------------
            if learn_mode && !learn_committed {
                if effective_ms < 200.0 {
                    // sample tracking error
                    let err = (current - measured_current).max(0.0);
                    learn_tracking_error_sum += err;
                    learn_samples += 1;
                } else {
                    // commit: if measured lagged commanded by > 25% on
                    // average, stretch ramp_time_ms
                    if learn_samples > 0 {
                        let avg_err = learn_tracking_error_sum / learn_samples as f32;
                        if avg_err > params.max_current_ma * 0.25 {
                            let new_ramp = (params.ramp_time_ms as u32 * 3 / 2) as u16;
                            params.ramp_time_ms = new_ramp
                                .min(crate::settings::MAX_RAMP_TIME_MS);
                            defmt::info!(
                                "learn: stretched ramp to {}ms",
                                params.ramp_time_ms
                            );
                        }
                    }
                    learn_committed = true;
                }
            }

            // ---------------- Apply DAC ----------------
            if self.current_dac.set_ma(current).await.is_err() {
                defmt::error!("DAC write failed");
                end_reason = RunEndReason::MeterFailure;
                break;
            }

            // ---------------- Compliance + resistance display ----------------
            // The two extra ADC reads are rate-limited by `samples % 8`
            // to keep the fast path fast.
            let (body_r, compliance) = if samples & 0x7 == 0 {
                let delta_v = self.meter.delta_voltage().await.unwrap_or(0.0);
                let vpump = self.meter.charge_pump_voltage().await.unwrap_or(0.0);
                let body_r = if measured_current > 0.01 {
                    delta_v * 1000.0 / measured_current
                } else {
                    0.0
                };
                let compliance = vpump > COMPLIANCE_LIMIT_V
                    && measured_current < current * 0.85;
                (body_r / 1000.0, compliance) // kΩ
            } else {
                (0.0, false)
            };

            RUN_STATUS_CHANNEL.signal(RunStatus {
                lye_units: total_lye,
                current_ma: current,
                measured_current_ma: measured_current,
                duration_ms: effective_ms as u32,
                body_resistance_kohm: body_r,
                compliance_saturated: compliance,
                paused: false,
            });

            Timer::after_millis(1).await;
        }

        BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::OK).await;

        let _ = self.current_dac.disable().await;
        self.charge_pump.disable();

        // If pedal released without any other reason, that's a user-abort
        // rather than natural completion.
        if !matches!(end_reason, RunEndReason::Completed) {
            // Already set to a specific fault reason.
        } else if total_lye < params.lye_units {
            end_reason = RunEndReason::UserAborted;
        }

        // ---------------- Post-run summary + stats ----------------
        let avg_current = if samples > 0 {
            let effective_ms = (start.elapsed().as_millis() as u32)
                .saturating_sub(total_paused_ms) as f32;
            if effective_ms > 0.0 {
                (lye_sum_for_avg / effective_ms).max(0.0)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let summary = PostRunSummary {
            delivered_lu: total_lye.max(0.0),
            avg_current_ma: avg_current,
            duration_ms: (start.elapsed().as_millis() as u32).saturating_sub(total_paused_ms),
            end_reason,
        };
        POST_RUN_SUMMARY_CHANNEL.signal(summary);

        if matches!(end_reason, RunEndReason::Completed) {
            stats::record_session(total_lye.max(0.0));
            // Push a save so completion counts survive a battery pull.
            crate::settings::SAVE_SETTINGS_CHANNEL.signal(());
        }

        // Debounce pedal release before returning to the loop
        Timer::after_millis(10).await;
        let _ = self.foot_pedal.wait_for_high().await;

        end_reason
    }

    // --------- Commands ---------

    pub async fn self_test() {
        OUTPUT_COMMAND_CHANNEL
            .sender()
            .send(OutputCommand::SelfTest)
            .await;
    }

    pub async fn run(params: RunParams) {
        OUTPUT_COMMAND_CHANNEL
            .sender()
            .send(OutputCommand::Run(params))
            .await;
    }

    pub fn abort_run() {
        ABORT_RUN_CHANNEL.signal(());
    }

    pub fn toggle_pause() {
        PAUSE_TOGGLE_CHANNEL.signal(());
    }

    // --------- Responses ---------

    pub fn battery_voltage() -> Option<f32> {
        BATTERY_VOLTAGE_CHANNEL.try_take()
    }

    pub fn try_get_run_status() -> Option<RunStatus> {
        RUN_STATUS_CHANNEL.try_take()
    }

    pub fn try_get_post_run_summary() -> Option<PostRunSummary> {
        POST_RUN_SUMMARY_CHANNEL.try_take()
    }

    pub fn run_aborted() -> bool {
        RUN_ABORTED_CHANNEL.try_take().is_some()
    }

    pub async fn self_test_results() -> SelfTestResults {
        SELF_TEST_RESULT_CHANNEL.wait().await
    }
}

// this is for plotting out current & lye vs time
#[allow(dead_code)]
struct Debugger {
    points: ArrayVec<DebugPoint, 2048>,
}

#[allow(dead_code)]
impl Debugger {
    pub fn new() -> Self {
        Self {
            points: ArrayVec::new(),
        }
    }
    pub fn push(&mut self, current_ma: f32, lye_amount: f32) {
        self.points.push(DebugPoint {
            current_ma,
            lye_amount,
        })
    }
    pub fn print(&self) {
        defmt::info!("\tstep\tcurrent (ma)\tlye (LU)\t");
        for (i, p) in self.points.iter().enumerate() {
            defmt::info!("\t{}\t{}\t{}\t", i, p.current_ma, p.lye_amount);
        }
    }
}

struct DebugPoint {
    current_ma: f32,
    lye_amount: f32,
}
