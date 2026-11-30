use core::{fmt::Write, sync::atomic::Ordering};

use arrayvec::ArrayString;
use embedded_graphics::{
    Drawable,
    mono_font::{MonoTextStyle, ascii::FONT_6X10},
    pixelcolor::BinaryColor,
    prelude::{DrawTarget, Point, Size},
    primitives::Rectangle,
};
use embedded_text::{
    TextBox,
    alignment::HorizontalAlignment,
    style::{HeightMode, TextBoxStyleBuilder},
};

use crate::{
    gui::sparkline::render_sparkline,
    output_handler::{OutputHandler, RunStatus, SPARKLINE_SAMPLES, SparkBuffer},
    settings::{MAX_CURRENT_UA, TARGET_LYE_LU},
};

pub struct RunView {
    status: RunStatus,
    max_current_ua: u16,
    target_lye_lu: u16,
    spark: SparkBuffer,
    spark_sample_i: u32,
}

impl RunView {
    pub fn new() -> Self {
        Self {
            status: RunStatus::default(),
            max_current_ua: MAX_CURRENT_UA.load(Ordering::Relaxed),
            target_lye_lu: TARGET_LYE_LU.load(Ordering::Relaxed),
            spark: SparkBuffer::new(),
            spark_sample_i: 0,
        }
    }

    pub async fn render<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
        &mut self,
        display: &mut D,
    ) -> ArrayString<12> {
        if let Some(status) = OutputHandler::try_get_run_status() {
            self.status = status;
            // Sample the body resistance into the sparkline every few
            // updates to slow the horizontal scroll speed.
            if self.status.body_resistance_kohm > 0.0 {
                self.spark_sample_i = self.spark_sample_i.wrapping_add(1);
                if self.spark_sample_i & 0x3 == 0 {
                    let clamped = self.status.body_resistance_kohm.clamp(0.0, 999.0);
                    self.spark.push(clamped as u16);
                }
            }
        }

        // Top text: numeric state, compact.
        let mut s = ArrayString::<128>::new();
        let _ = write!(
            &mut s,
            "{}{}{:.2}mA @ {:.0}LU\n\
             now {:.2}mA err {:+.2}\n\
             lye {:.2} r {:.1}k",
            if self.status.paused { "[P] " } else { "" },
            if self.status.compliance_saturated { "[!] " } else { "" },
            self.max_current_ua as f32 / 1000.0,
            self.target_lye_lu as f32,
            self.status.measured_current_ma,
            self.status.measured_current_ma - self.status.current_ma,
            self.status.lye_units,
            self.status.body_resistance_kohm,
        );

        let character_style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
        let textbox_style = TextBoxStyleBuilder::new()
            .height_mode(HeightMode::FitToText)
            .alignment(HorizontalAlignment::Left)
            .build();

        let _ = TextBox::with_textbox_style(
            s.as_str(),
            Rectangle::new(Point::new(0, 16), Size::new(128, 0)),
            character_style,
            textbox_style,
        )
        .draw(display);

        // Sparkline in the bottom strip
        render_sparkline(
            display,
            &self.spark,
            Point::new(0, 50),
            12,
        );
        let _ = SPARKLINE_SAMPLES; // keep import used

        let mut title = ArrayString::new();
        let _ = write!(
            &mut title,
            "{:05.2} s",
            self.status.duration_ms as f32 / 1000.0
        );
        title
    }
}
