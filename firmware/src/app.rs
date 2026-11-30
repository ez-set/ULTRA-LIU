use core::sync::atomic::Ordering;

use arrayvec::ArrayString;
use embassy_rp::{
    Peri,
    i2c::{Async, I2c},
    peripherals::{I2C0, PIN_8},
};
use embassy_time::{Duration, Instant};
use embedded_graphics::{
    Drawable,
    image::Image,
    mono_font::{MonoTextStyle, ascii::FONT_5X7, ascii::FONT_8X13},
    pixelcolor::BinaryColor,
    prelude::{DrawTarget, Point, Size},
    primitives::Rectangle,
    text::Text,
};
use embedded_icon::{NewIcon, icons::iconoir::size18px};
use embedded_text::{
    TextBox,
    alignment::HorizontalAlignment,
    style::{HeightMode, TextBoxStyleBuilder},
};
use ssd1306::{
    I2CDisplayInterface, Ssd1306Async,
    mode::{BufferedGraphicsModeAsync, DisplayConfigAsync},
    prelude::{DisplayRotation, I2CInterface},
    size::DisplaySize128x64,
};

use crate::{
    button::Button,
    buzzer::{BUZZER_COMMAND_CHANNEL, BuzzerCommand, try_beep},
    gui::{
        boot as boot_splash, dialog::Dialog, menu::Menu, presets::PresetPicker,
        run_view::RunView, screensaver::Screensaver, self_test_results::SelfTestResults,
        settings::Settings, stats_view::StatsView, summary::SummaryView,
    },
    output_handler::{OutputHandler, PostRunSummary, RunParams},
    settings::{MAX_CURRENT_UA, RAMP_TIME_MS, TARGET_LYE_LU},
    stats::{ACTIVE_PRESET, PRESET_COUNT, PRESET_NAMES},
};

type MyDisplay<'a> = Ssd1306Async<
    I2CInterface<I2c<'a, I2C0, Async>>,
    DisplaySize128x64,
    BufferedGraphicsModeAsync<DisplaySize128x64>,
>;

/// After this much idle time (no encoder, no button, no pedal), enter
/// the screensaver.
const SCREENSAVER_AFTER: Duration = Duration::from_secs(30);

/// After this much *further* idle time from screensaver, dim / stop rendering
/// (still awake, but doing nothing).
const _SLEEP_AFTER: Duration = Duration::from_secs(60 * 5);

/// Show the post-run summary for at least this long before allowing dismiss.
const SUMMARY_MIN_MS: u64 = 800;

pub struct App<'a> {
    battery_voltage: f32,
    current_view: View,
    display: MyDisplay<'a>,

    btn_ok: Button<'a>,

    last_input: Instant,
    boot_shown_at: Option<Instant>,
    summary_shown_at: Option<Instant>,
}

impl<'a> App<'a> {
    pub async fn new(i2c: I2c<'a, I2C0, Async>, btn_ok: Peri<'a, PIN_8>) -> Self {
        let mut display = Ssd1306Async::new(
            I2CDisplayInterface::new(i2c),
            DisplaySize128x64,
            DisplayRotation::Rotate0,
        )
        .into_buffered_graphics_mode();

        if display.init().await.is_err() {
            defmt::error!("display init failed; continuing best-effort");
        }

        // Boot splash
        display.clear_buffer();
        boot_splash::render_splash(&mut display);
        let _ = display.flush().await;

        Self {
            battery_voltage: 0.0,
            current_view: View::MainMenu(Menu::new(["Start", "Self-test", "Presets", "Settings", "About"])),
            display,
            btn_ok: Button::new(btn_ok),
            last_input: Instant::now(),
            boot_shown_at: Some(Instant::now()),
            summary_shown_at: None,
        }
    }

    pub async fn scroll(&mut self, delta: i32) {
        if delta != 0 {
            try_beep(BuzzerCommand::CLICK);
            self.last_input = Instant::now();
            // A scroll wakes the screensaver
            if matches!(self.current_view, View::Screensaver(_)) {
                self.current_view = View::main_menu();
            }
        }
        self.current_view.scroll(delta);
    }

    pub async fn tick_render(&mut self) {
        // Boot splash: keep it visible for ~800ms then swap to main menu.
        if let Some(t) = self.boot_shown_at {
            if t.elapsed().as_millis() < 800 {
                return;
            }
            self.boot_shown_at = None;
        }

        // Watch for a fresh post-run summary and swap views if in Run.
        if let Some(summary) = OutputHandler::try_get_post_run_summary() {
            if matches!(self.current_view, View::Run(_)) {
                self.current_view = View::Summary(SummaryView::new(summary));
                self.summary_shown_at = Some(Instant::now());
                try_beep(match summary.end_reason {
                    crate::output_handler::RunEndReason::Completed => BuzzerCommand::ACCEPT,
                    _ => BuzzerCommand::CANCEL,
                });
            }
        }

        // Button
        let short = self.btn_ok.clicked();
        let long = self.btn_ok.long_pressed();
        if short || long {
            self.last_input = Instant::now();
        }
        if short {
            self.click().await;
        }
        if long {
            self.long_click().await;
        }

        // Idle → screensaver
        let idle = self.last_input.elapsed();
        if !matches!(self.current_view, View::Run(_) | View::Screensaver(_) | View::Summary(_))
            && idle >= SCREENSAVER_AFTER
        {
            self.current_view = View::Screensaver(Screensaver::new());
        }

        // Render
        self.display.clear_buffer();

        let title_opt = self.current_view.render(&mut self.display).await;

        // Chrome (title bar + battery icon) — except for screensaver / boot
        if !matches!(self.current_view, View::Screensaver(_)) {
            let title = title_opt
                .as_ref()
                .map(|s| s.as_str())
                .unwrap_or("meow :3");

            let character_style = MonoTextStyle::new(&FONT_8X13, BinaryColor::On);
            let textbox_style = TextBoxStyleBuilder::new()
                .height_mode(HeightMode::FitToText)
                .alignment(HorizontalAlignment::Justified)
                .paragraph_spacing(6)
                .build();

            let _ = TextBox::with_textbox_style(
                title,
                Rectangle::new(Point::new(0, 0), Size::new(96, 0)),
                character_style,
                textbox_style,
            )
            .draw(&mut self.display);

            self.draw_battery_icon().await;
            self.draw_battery_percent();
        } else {
            // Screensaver ticks its own animation and draws.
            if let View::Screensaver(s) = &mut self.current_view {
                s.tick();
                s.render(&mut self.display);
            }
        }

        if self.display.flush().await.is_err() {
            defmt::warn!("display flush failed");
        }
    }

    async fn click(&mut self) {
        // Wake screensaver
        if matches!(self.current_view, View::Screensaver(_)) {
            self.current_view = View::main_menu();
            return;
        }

        // Dismiss post-run summary if it's been shown long enough
        if let View::Summary(_) = &self.current_view {
            if let Some(t) = self.summary_shown_at {
                if t.elapsed().as_millis() >= SUMMARY_MIN_MS {
                    self.current_view = View::main_menu();
                    self.summary_shown_at = None;
                }
            }
            return;
        }

        match &mut self.current_view {
            View::MainMenu(menu) => match menu.selection() {
                0 => {
                    // Start
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::Run(RunView::new());
                    let params = RunParams {
                        lye_units: TARGET_LYE_LU.load(Ordering::Relaxed) as f32,
                        max_current_ma: MAX_CURRENT_UA.load(Ordering::Relaxed) as f32 / 1000.0,
                        ramp_time_ms: RAMP_TIME_MS.load(Ordering::Relaxed),
                    };
                    OutputHandler::run(params).await;
                }
                1 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::self_test_preamble();
                }
                2 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::Presets(PresetPicker::new());
                }
                3 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::settings_menu();
                }
                4 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::about();
                }
                _ => {
                    self.current_view = View::main_menu();
                }
            },
            View::MainMenuError(_) => self.current_view = View::main_menu(),
            View::Run(_) => {
                // In a run, short-click toggles pause.
                OutputHandler::toggle_pause();
            }
            View::SelfTestPreamble(_) => {
                try_beep(BuzzerCommand::OK);
                OutputHandler::self_test().await;
                self.current_view =
                    View::SelfTestResults(OutputHandler::self_test_results().await);
            }
            View::SelfTestResults(_) => self.current_view = View::main_menu(),
            View::SettingsMenu(menu) => match menu.selection() {
                0 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::electrolysis_settings();
                }
                1 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::Stats(StatsView::new());
                }
                2 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::about();
                }
                3 => {
                    try_beep(BuzzerCommand::OK);
                    self.current_view = View::main_menu();
                }
                _ => {
                    self.current_view = View::main_menu();
                }
            },
            View::ElectrolysisSettings(settings) => {
                if settings.click().await {
                    self.current_view = View::settings_menu();
                }
            }
            View::About(_) => self.current_view = View::settings_menu(),
            View::Presets(picker) => {
                if picker.click() {
                    try_beep(BuzzerCommand::ACCEPT);
                    self.current_view = View::main_menu();
                }
            }
            View::Stats(_) => self.current_view = View::settings_menu(),
            View::Summary(_) => {
                // handled above
            }
            View::Screensaver(_) => {
                // handled above
            }
        }
    }

    async fn long_click(&mut self) {
        // In a run, long-press is a hard abort (in addition to pedal release).
        if matches!(self.current_view, View::Run(_)) {
            OutputHandler::abort_run();
            try_beep(BuzzerCommand::CANCEL);
        }
    }

    async fn draw_battery_icon(&mut self) {
        let point = Point::new(104, 0);
        if let Some(new_bat_val) = OutputHandler::battery_voltage() {
            self.battery_voltage = new_bat_val;
        }
        let bat = self.battery_voltage;

        // We can't peek USB state without holding a pin. The output_handler
        // does. As a proxy: if voltage is above 4.15 V we're probably charging.
        if bat > 4.15 {
            let _ = Image::with_center(&size18px::BatteryCharging::new(BinaryColor::On), point)
                .draw(&mut self.display);
        } else if bat > 3.8 {
            let _ = Image::with_center(&size18px::BatteryFull::new(BinaryColor::On), point)
                .draw(&mut self.display);
        } else if bat > 3.6 {
            let _ = Image::with_center(&size18px::Battery50::new(BinaryColor::On), point)
                .draw(&mut self.display);
        } else {
            let _ = Image::with_center(&size18px::BatteryEmpty::new(BinaryColor::On), point)
                .draw(&mut self.display);
        }
    }

    fn draw_battery_percent(&mut self) {
        // Simple 3.3–4.2 V linear map; not scientific but useful.
        let bat = self.battery_voltage;
        let pct = (((bat - 3.30) / (4.20 - 3.30)) * 100.0).clamp(0.0, 100.0);

        use core::fmt::Write;
        let mut s = ArrayString::<8>::new();
        let _ = write!(&mut s, "{:3.0}%", pct);
        let style = MonoTextStyle::new(&FONT_5X7, BinaryColor::On);
        let _ = Text::new(s.as_str(), Point::new(96, 22), style).draw(&mut self.display);

        // Also show which preset is active in tiny text under it.
        let idx = (ACTIVE_PRESET.load(Ordering::Relaxed) as usize) % PRESET_COUNT;
        let mut ps = ArrayString::<12>::new();
        let name = PRESET_NAMES[idx];
        let short = if name.len() > 5 { &name[..5] } else { name };
        let _ = write!(&mut ps, "{}", short);
        let _ = Text::new(ps.as_str(), Point::new(96, 30), style).draw(&mut self.display);
    }
}

enum View {
    MainMenu(Menu<5>),
    MainMenuError(Dialog),
    Run(RunView),
    SelfTestPreamble(Dialog),
    SelfTestResults(SelfTestResults),
    SettingsMenu(Menu<4>),
    ElectrolysisSettings(Settings),
    About(Dialog),
    Presets(PresetPicker),
    Stats(StatsView),
    Summary(SummaryView),
    Screensaver(Screensaver),
}

impl View {
    fn main_menu() -> Self {
        Self::MainMenu(Menu::new(["Start", "Self-test", "Presets", "Settings", "About"]))
    }

    fn self_test_preamble() -> Self {
        Self::SelfTestPreamble(Dialog::new(
            "Disconnect the probe from the body of the device, then press OK",
        ))
    }

    fn settings_menu() -> Self {
        Self::SettingsMenu(Menu::new(["Electrolysis", "Stats", "About", "Back"]))
    }

    fn electrolysis_settings() -> Self {
        Self::ElectrolysisSettings(Settings::new())
    }

    fn about() -> Self {
        Self::About(Dialog::new(
            "n3tcat's DIY hair electrolysis machine\nhttps://www.scd31.com\nnever stop meowing!! :3 :3",
        ))
    }

    fn scroll(&mut self, delta: i32) {
        match self {
            View::MainMenu(menu) => menu.scroll(delta),
            View::MainMenuError(_) => {}
            View::SelfTestPreamble(_) => {}
            View::SelfTestResults(_) => {}
            View::Run(_) => {}
            View::SettingsMenu(menu) => menu.scroll(delta),
            View::ElectrolysisSettings(settings) => {
                if let Ok(d) = i16::try_from(delta) {
                    settings.scroll(d);
                }
            }
            View::About(_) => {}
            View::Presets(picker) => picker.scroll(delta),
            View::Stats(_) => {}
            View::Summary(_) => {}
            View::Screensaver(_) => {}
        }
    }

    async fn render<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
        &mut self,
        display: &mut D,
    ) -> Option<ArrayString<12>> {
        match self {
            View::MainMenu(menu) => {
                menu.render(display);
                Some(ArrayString::from("Main").unwrap_or_default())
            }
            View::MainMenuError(dialog) => {
                dialog.render(display);
                Some(ArrayString::from("bad kitty!").unwrap_or_default())
            }
            View::SelfTestPreamble(dialog) => {
                dialog.render(display);
                Some(ArrayString::from("Self-test").unwrap_or_default())
            }
            View::SelfTestResults(results) => {
                results.render(display);
                Some(ArrayString::from("Self-test").unwrap_or_default())
            }
            View::Run(run_view) => {
                if OutputHandler::run_aborted() {
                    // Stay in Run — the summary view will replace us on the
                    // next tick when the summary arrives.
                }
                Some(run_view.render(display).await)
            }
            View::SettingsMenu(menu) => {
                menu.render(display);
                Some(ArrayString::from("Settings").unwrap_or_default())
            }
            View::ElectrolysisSettings(settings) => {
                settings.render(display);
                Some(ArrayString::from("Electro").unwrap_or_default())
            }
            View::About(dialog) => {
                dialog.render(display);
                Some(ArrayString::from("About").unwrap_or_default())
            }
            View::Presets(picker) => {
                picker.render(display);
                Some(ArrayString::from("Presets").unwrap_or_default())
            }
            View::Stats(stats) => {
                stats.render(display);
                Some(ArrayString::from("Stats").unwrap_or_default())
            }
            View::Summary(summary) => {
                summary.render(display);
                Some(ArrayString::from("Summary").unwrap_or_default())
            }
            View::Screensaver(_) => {
                // Rendered by the app tick after this returns None.
                None
            }
        }
    }
}
