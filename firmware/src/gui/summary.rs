use core::fmt::Write;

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

use crate::output_handler::{PostRunSummary, RunEndReason};

/// A view shown for a few seconds (or until OK is pressed) after every run.
pub struct SummaryView {
    summary: PostRunSummary,
}

impl SummaryView {
    pub fn new(summary: PostRunSummary) -> Self {
        Self { summary }
    }

    pub fn summary(&self) -> &PostRunSummary {
        &self.summary
    }

    pub fn render<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
        &self,
        display: &mut D,
    ) {
        let reason = match self.summary.end_reason {
            RunEndReason::Completed => "Done \\o/",
            RunEndReason::UserAborted => "Stopped",
            RunEndReason::UsbConnected => "USB!",
            RunEndReason::Overcurrent => "Overcurrent",
            RunEndReason::MeterFailure => "Meter err",
            RunEndReason::ChargePumpFailure => "Pump err",
            RunEndReason::LowBattery => "Low battery",
        };

        let mut s = ArrayString::<160>::new();
        let _ = write!(
            &mut s,
            "{}\n\
             LU:  {:.2}\n\
             Cur avg: {:.2} mA\n\
             Time: {:.1} s",
            reason,
            self.summary.delivered_lu,
            self.summary.avg_current_ma,
            self.summary.duration_ms as f32 / 1000.0
        );

        let character_style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
        let textbox_style = TextBoxStyleBuilder::new()
            .height_mode(HeightMode::FitToText)
            .alignment(HorizontalAlignment::Left)
            .paragraph_spacing(2)
            .build();

        let _ = TextBox::with_textbox_style(
            s.as_str(),
            Rectangle::new(Point::new(0, 16), Size::new(128, 0)),
            character_style,
            textbox_style,
        )
        .draw(display);
    }
}
