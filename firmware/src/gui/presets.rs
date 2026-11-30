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
    settings::{SAVE_SETTINGS_CHANNEL, reflect_active_preset},
    stats::{ACTIVE_PRESET, PRESET_COUNT, PRESET_NAMES, PRESETS},
};

/// Encoder-scrollable list of the presets. Click activates the highlighted
/// preset and returns true (view should pop back to main menu).
pub struct PresetPicker {
    selected: usize,
}

impl PresetPicker {
    pub fn new() -> Self {
        Self {
            selected: (ACTIVE_PRESET.load(Ordering::Relaxed) as usize) % PRESET_COUNT,
        }
    }

    pub fn scroll(&mut self, delta: i32) {
        let count = PRESET_COUNT as i32;
        let mut d = delta % count;
        let s = self.selected as i32;
        d = (s + count + d) % count;
        self.selected = d as usize;
    }

    /// Returns true if the picker should be dismissed after this click.
    pub fn click(&mut self) -> bool {
        ACTIVE_PRESET.store(self.selected as u8, Ordering::Relaxed);
        reflect_active_preset();
        SAVE_SETTINGS_CHANNEL.signal(());
        true
    }

    pub fn render<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
        &self,
        display: &mut D,
    ) {
        let style_off = MonoTextStyle::new(&FONT_6X10, BinaryColor::Off);
        let style_on = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
        let tb_style = TextBoxStyleBuilder::new()
            .height_mode(HeightMode::FitToText)
            .alignment(HorizontalAlignment::Left)
            .build();

        for i in 0..PRESET_COUNT {
            let top_left = Point::new(0, 16 + i as i32 * 16);
            let slot = &PRESETS[i];
            let mut text = ArrayString::<48>::new();
            let _ = write!(
                &mut text,
                "{}{}\n {:.2}mA {}LU {}ms",
                if i == self.selected { "> " } else { "  " },
                PRESET_NAMES[i],
                slot.max_current_ua.load(Ordering::Relaxed) as f32 / 1000.0,
                slot.target_lye_lu.load(Ordering::Relaxed),
                slot.ramp_time_ms.load(Ordering::Relaxed),
            );

            let selected = i == self.selected;
            if selected {
                let _ = Rectangle::new(top_left, Size::new(128, 16))
                    .into_styled(embedded_graphics::primitives::PrimitiveStyle::with_fill(
                        BinaryColor::On,
                    ))
                    .draw(display);
            }

            let _ = TextBox::with_textbox_style(
                text.as_str(),
                Rectangle::new(top_left, Size::new(128, 0)),
                if selected { style_off } else { style_on },
                tb_style,
            )
            .draw(display);
        }
    }
}

// re-export needed
use embedded_graphics::prelude::Primitive;
