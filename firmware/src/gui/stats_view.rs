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

use crate::stats::{BOOT_COUNT, SESSION_COUNT, TOTAL_LU_DELIVERED_X10, UPTIME_SECONDS};

pub struct StatsView;

impl StatsView {
    pub fn new() -> Self {
        Self
    }

    pub fn render<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
        &self,
        display: &mut D,
    ) {
        let uptime = UPTIME_SECONDS.load(Ordering::Relaxed);
        let hours = uptime / 3600;
        let minutes = (uptime / 60) % 60;

        let mut s = ArrayString::<160>::new();
        let _ = write!(
            &mut s,
            "Sessions: {}\n\
             Total LU: {:.1}\n\
             On-time:  {}h{:02}m\n\
             Boots:    {}",
            SESSION_COUNT.load(Ordering::Relaxed),
            TOTAL_LU_DELIVERED_X10.load(Ordering::Relaxed) as f32 / 10.0,
            hours,
            minutes,
            BOOT_COUNT.load(Ordering::Relaxed),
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
