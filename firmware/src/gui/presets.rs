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
/// Each preset takes two text lines (10 px each), so two fit below the title.
const VISIBLE: usize = 2;
const ROW_HEIGHT: i32 = 20;
const FIRST_ROW_Y: i32 = 16;

pub struct PresetPicker {
    selected: usize,
    /// Index of the first preset shown.
    top: usize,
}

impl PresetPicker {
    pub fn new() -> Self {
        let selected = (ACTIVE_PRESET.load(Ordering::Relaxed) as usize) % PRESET_COUNT;
        Self {
            selected,
            top: if selected >= VISIBLE { selected + 1 - VISIBLE } else { 0 },
        }
    }

    pub fn scroll(&mut self, delta: i32) {
        let count = PRESET_COUNT as i32;
        let mut d = delta % count;
        let s = self.selected as i32;
        d = (s + count + d) % count;
        self.selected = d as usize;

        // Keep the selected row inside the visible window.
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + VISIBLE {
            self.top = self.selected + 1 - VISIBLE;
        }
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

        for i in self.top..(self.top + VISIBLE).min(PRESET_COUNT) {
            let top_left = Point::new(0, FIRST_ROW_Y + (i - self.top) as i32 * ROW_HEIGHT);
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
                let _ = Rectangle::new(top_left, Size::new(124, ROW_HEIGHT as u32))
                    .into_styled(embedded_graphics::primitives::PrimitiveStyle::with_fill(
                        BinaryColor::On,
                    ))
                    .draw(display);
            }

            let _ = TextBox::with_textbox_style(
                text.as_str(),
                Rectangle::new(top_left, Size::new(124, 0)),
                if selected { style_off } else { style_on },
                tb_style,
            )
            .draw(display);
        }

        // Scroll bar on the right edge: 1 px track, 3 px wide thumb.
        if PRESET_COUNT > VISIBLE {
            let track_h = VISIBLE as i32 * ROW_HEIGHT;
            let thumb_h = (track_h * VISIBLE as i32 / PRESET_COUNT as i32).max(4);
            let max_top = (PRESET_COUNT - VISIBLE) as i32;
            let thumb_y = FIRST_ROW_Y + (track_h - thumb_h) * self.top as i32 / max_top;
            let _ = Rectangle::new(Point::new(127, FIRST_ROW_Y), Size::new(1, track_h as u32))
                .into_styled(embedded_graphics::primitives::PrimitiveStyle::with_fill(BinaryColor::On))
                .draw(display);
            let _ = Rectangle::new(Point::new(125, thumb_y), Size::new(3, thumb_h as u32))
                .into_styled(embedded_graphics::primitives::PrimitiveStyle::with_fill(BinaryColor::On))
                .draw(display);
        }
    }
}

// re-export needed
use embedded_graphics::prelude::Primitive;
