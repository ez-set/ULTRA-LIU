# Firmware patch summary

Based on Zoe's USB-C fork of n3tcat/scd31's DIY hair electrolysis machine.
All changes are firmware-only — no hardware modifications required.

## Rev 3: LIU UI, presets, build fixes (Nov 2026)

- **Boot splash** (`src/gui/boot.rs`, `src/app.rs`): "LIU" stretched to the
  height of a 96x47 axe graphic. The axe starts as one image and dissolves
  into a second over 16 steps (about 2 s in total). Both are 1-bit bitmaps
  in `boot.rs`.
- **Top bar**: the battery icon is gone. The top-right shows battery percent
  and, below it, the active preset's full name.
- **Presets** (`src/stats.rs`): 10 slots instead of 3: Lip, Chin, Custom 1,
  Arm, Hand, Leg, Underarm, Fine, Coarse, Custom 2. Custom 1 keeps slot 2, so
  values saved by older firmware stay in place. The flash key uses one digit,
  so 10 is the maximum. Starting values for the new slots are conservative
  (at or below Lip) and meant to be tuned.
- **Scrolling** (`src/gui/menu.rs`, `src/gui/presets.rs`): the main menu and
  preset list scroll with a scroll bar.
- **Text fixes**: self-test results use two lines per test so the battery
  readout no longer overlaps; small spacing changes in the run, summary and
  stats views. The About dialog reads "Liu Ver 1.0 2026".
- **Build fixes**: removed a duplicate `stats` import in `src/main.rs`, and
  switched the counters that use `fetch_add`/`swap` (`src/stats.rs`,
  `src/main.rs`, `src/output_handler.rs`) to `portable_atomic`, because the
  RP2040 (Cortex-M0+) has no hardware read-modify-write atomics. Without
  these the firmware does not compile for `thumbv6m-none-eabi`.

## Rev 2 additions (Nov 2026)

Three further improvements on top of the rev-1 patches:

- **Core1 dedicated control loop** (`src/main.rs`): the output handler now
  runs on the RP2040's second core, with its own `embassy-executor` instance.
  GUI, button, encoder, buzzer, settings I/O, watchdog, and uptime stay on
  core0. A GUI stall on core0 cannot delay a current-measurement sample or
  an abort decision on core1. All cross-core state already went through
  `CriticalSectionRawMutex` channels/atomics, which lock the whole system,
  so the split needed no sync primitive changes. Core1 stack: 4 KiB.
- **ADS1015 ALERT/RDY GPIO** (`src/ads1015.rs`, `src/meter.rs`,
  `src/main.rs`): the chip's ALERT/RDY pin (wired to RP2040 GPIO12 on this
  board, previously unused) is now attached to the ADC driver. Single-shot
  reads wait on `wait_for_low()` on that pin instead of a timer, and the
  chip's HI/LO threshold registers are configured for conversion-ready
  mode at init. A timer fallback (2× nominal conversion latency) catches
  the case where RDY doesn't fire for any reason.
- **Low-battery mid-run abort** (`src/output_handler.rs`,
  `src/gui/summary.rs`): the run loop samples battery voltage every ~250 ms
  during a session. If it drops below 3.3 V under load, a second read 10 ms
  later confirms it (rejecting load-spike transients), then the run ends
  cleanly with the new `RunEndReason::LowBattery`. The summary screen shows
  "Low battery" so you know why it stopped.

## Safety (highest priority)

1. **Custom panic handler** (`src/panic.rs`, `Cargo.toml`)
   - Replaces `panic-probe` which halted the core with output potentially live.
   - On panic: directly writes the RP2040 PAC to disable PWM slice 7 (the
     charge pump), then triggers `SCB::sys_reset()` for a clean cold boot.
2. **Safe boot** (`src/main.rs`)
   - First act in `main()`, before `embassy_rp::init()`, is `kill_charge_pump()`.
     Covers reboot-while-live scenarios (panic-recovery or user power-cycle).
3. **USB check during run** (`src/output_handler.rs`)
   - `run_inner` now uses `select3(pedal, abort, usb_sense.wait_for_high())`.
     Plugging USB while a run is armed OR mid-run immediately kills output.
     Addresses the pre-existing `// todo abort if usb is connected` TODO.
4. **Overcurrent trip** (`src/output_handler.rs`)
   - If measured current > commanded × 1.25 for more than the first 20 ms of
     a run, the run aborts with `RunEndReason::Overcurrent`. Catches DAC
     glitches and current-sense faults.
5. **Compliance saturation detection** (`src/output_handler.rs`, `src/gui/run_view.rs`)
   - When the charge pump is pegged above 16.5 V while measured current is
     still < 85 % of commanded, we're not delivering — flagged in `RunStatus`
     and rendered as `[!]` in the run view. Doesn't abort, just tells you.
6. **Graceful I²C error handling** (`src/meter.rs`, `src/current_dac.rs`,
   `src/mcp4725.rs`, `src/ads1015.rs`)
   - No more `.unwrap()` on I²C. Errors bubble as `Result`.
     `run_once_inner` tolerates 2 consecutive transient errors and aborts
     on the 3rd (`MAX_SEQUENTIAL_I2C_ERRORS`).
7. **Encoder COUNT race fix** (`src/main.rs`)
   - Encoder task uses `fetch_add`, main loop uses `swap(0)`. No more
     non-atomic load-add-store on both sides.
8. **Atomic settings snapshot** (`src/stats.rs`, `src/output_handler.rs`)
   - Active-preset reads go through `critical_section::with` for a
     consistent view of all three fields.
9. **ADS1015 timer-based wait** (`src/ads1015.rs`)
   - Replaces busy-poll of the config register with `Timer::after_micros`
     sized to the current data rate. Frees the bus and cuts I²C activity.
   - Default rate raised from SPS490 to SPS1600 (~4× faster loop).
10. **Control I²C bus to 400 kHz** (`src/main.rs`)
    - Was defaulting to 100 kHz. Every I²C transaction is now ~4× faster.
11. **`MAX_CURRENT_UA` minimum floor** (`src/settings.rs`)
    - `MIN_CURRENT_UA = 50`. Prevents the settings editor from letting
      someone set the target to 0 and hang the loop.
12. **Hardware watchdog** (`src/main.rs`)
    - New task feeds the hardware watchdog only if `WATCHDOG_HEARTBEAT`
      (bumped every control-loop iteration) is advancing. If the output
      handler wedges, the watchdog fires and boot comes up safe.
13. **Idle-timeout screensaver** (`src/app.rs`, `src/gui/screensaver.rs`)
    - After 30 s of no input, drops into the screensaver.

## Usability

1. **Persistent stats** (`src/stats.rs`, `src/settings.rs`, `src/gui/stats_view.rs`)
   - Total LU delivered, session count, on-time, boot count. Persisted via
     ekv. New "Stats" screen under Settings.
2. **Named presets — 3 slots** (`src/stats.rs`, `src/gui/presets.rs`)
   - "Upper lip", "Chin", "Custom" by default. New "Presets" main-menu
     entry. Settings screen edits the active preset. Preset name shown
     top-right during navigation.
3. **Post-run summary** (`src/gui/summary.rs`, `src/output_handler.rs`)
   - Automatically appears after every run: end reason, delivered LU,
     average current, duration. Dismiss with OK after a min hold time.
4. **Battery percentage** (`src/app.rs`)
   - Numeric % next to the battery icon (linear 3.3–4.2 V mapping).
5. **Encoder acceleration** (`src/gui/settings.rs`)
   - Fast spins scale by `|delta|²`. Slow spins remain 1:1. Makes editing
     numeric values much faster.
6. **Long-press abort** (`src/button.rs`, `src/app.rs`)
   - Hold OK for 800 ms during a run to hard-abort. Short-click during a
     run now toggles pause.
7. **Session pause** (`src/output_handler.rs`)
   - Zeros the DAC immediately, holds it. Second click resumes, ramp state
     preserved. Paused time excluded from run duration.
8. **Live body-R sparkline** (`src/output_handler.rs`, `src/gui/sparkline.rs`,
   `src/gui/run_view.rs`)
   - Ring buffer of body resistance samples renders as a 128×12 sparkline
     at the bottom of the run view.
9. **Auto-optimize ramp ("Learn mode")** (`src/output_handler.rs`,
   `src/gui/settings.rs`)
   - Toggle in Settings. When on, if measured current lags commanded by
     >25 % during the first 200 ms of a run, the ramp time is auto-
     extended by 1.5× for the rest of that run.
10. **Buzzer profiles** (`src/buzzer.rs`, `src/stats.rs`, `src/gui/settings.rs`)
    - Chirpy / Subtle / Silent, persisted.
11. **Idle screensaver** (`src/gui/screensaver.rs`)
    - Small wandering cat with animated tail. Purely primitives — no asset
      needed.
12. **Boot animation** (`src/gui/boot.rs`, `src/app.rs`)
    - Paw print + "Electrolysis / meow :3" splash for ~800 ms on cold boot.

## Deliberately not included per your call

- USB-connected companion mode (HID/serial CLI, WebUSB companion page)
- NTP-on-plug real clock

## Hardware / boot-time notes to verify

- **QSPI flash size**: `src/settings.rs` still assumes 8 MiB (`FLASH_SIZE =
  8 << 20`, `FLASH_START = 6144 << 10`). Schematic labels the boot flash as
  `GD25Q32C` which is 4 MiB. If your board came with a 4 MiB part, change
  `FLASH_SIZE = 4 << 20` and `FLASH_START = 3 << 20`, or ekv writes will go
  out-of-bounds and settings will silently fail to persist. Verify the
  populated part number before first flash.
- **Toolchain**: project is edition 2024, needs Rust 1.85+ (stable).

## Build-risk items — checked against upstream sources

- **PAC field names for the panic handler**: verified against
  `rp-pac 7.0.0` (which `embassy-rp 0.9.0` pins). `pac::PWM` exists as a
  `pub const` at the RP2040 module root, `Pwm::ch(n)` returns a `Channel`
  for `n < 8`, `Channel::csr()` returns `Reg<ChCsr, RW>`, and `ChCsr` has
  `set_en(&mut self, val: bool)`. The panic-path expression compiles as
  written.
- **ekv against `embassy-sync 0.7.2`**: `Cargo.toml` now pins ekv to
  commit `86bb3ea4b3f4c78238e4460bd1c15f25f9035660`. That commit's
  `Cargo.toml` says `embassy-sync = "0.7"`, matching what `embassy-rp
  0.9.0` pulls in. All ekv APIs the firmware uses (`Database::new`,
  `mount`, `format`, `read_transaction`, `write_transaction`, `read`,
  `write`, `commit`) exist at that commit with the signatures the code
  expects. Note: ekv's git HEAD has since moved to `embassy-sync = "0.8"`
  which would conflict, hence the explicit `rev = ...` pin — do not
  `cargo update -p ekv` without checking that ekv is still on 0.7.
