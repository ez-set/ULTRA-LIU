use embedded_graphics::{
    Drawable,
    mono_font::{MonoTextStyle, ascii::FONT_8X13},
    pixelcolor::BinaryColor,
    prelude::{DrawTarget, Point, Size},
    primitives::Rectangle,
};
use embedded_text::{
    TextBox,
    alignment::HorizontalAlignment,
    style::{HeightMode, TextBoxStyleBuilder},
};

/// Rows that fit between the title (y < 16) and the bottom of the display.
const VISIBLE: usize = 3;
const ROW_HEIGHT: i32 = 14;
const FIRST_ROW_Y: i32 = 16;

pub struct Menu<const N: usize> {
    options: [&'static str; N],
    selected: usize,
    /// Index of the first row shown.
    top: usize,
}

impl<const N: usize> Menu<N> {
    pub fn new(options: [&'static str; N]) -> Self {
        Self {
            options,
            selected: 0,
            top: 0,
        }
    }

    pub fn selection(&self) -> usize {
        self.selected
    }

    pub fn scroll(&mut self, mut delta: i32) {
        let count = i32::try_from(self.options.len()).unwrap();
        let selected = i32::try_from(self.selected).unwrap();

        delta %= count;

        // the + count is so that we never drop below 0
        self.selected = usize::try_from((selected + count + delta) % count).unwrap();

        // Keep the selected row inside the visible window.
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + VISIBLE {
            self.top = self.selected + 1 - VISIBLE;
        }
    }

    pub fn render<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
        &self,
        display: &mut D,
    ) {
        let character_style_off = MonoTextStyle::new(&FONT_8X13, BinaryColor::Off);
        let character_style_on = MonoTextStyle::new(&FONT_8X13, BinaryColor::On);
        let textbox_style = TextBoxStyleBuilder::new()
            .height_mode(HeightMode::FitToText)
            .alignment(HorizontalAlignment::Justified)
            .paragraph_spacing(6)
            .build();

        for (i, option) in self.options.iter().enumerate().skip(self.top).take(VISIBLE) {
            let row = i32::try_from(i - self.top).unwrap();
            let top_left = Point::new(0, row * ROW_HEIGHT + FIRST_ROW_Y);

            let selected = i == self.selected;

            if selected {
                display
                    .fill_solid(
                        &Rectangle::new(top_left, Size::new(124, 14)),
                        BinaryColor::On,
                    )
                    .unwrap();
            }

            TextBox::with_textbox_style(
                option,
                Rectangle::new(top_left, Size::new(124, 0)),
                if selected {
                    character_style_off
                } else {
                    character_style_on
                },
                textbox_style,
            )
            .draw(display)
            .unwrap();
        }

        // Scroll bar on the right edge: 1 px track, 3 px wide thumb.
        if N > VISIBLE {
            let track_h = VISIBLE as i32 * ROW_HEIGHT;
            let thumb_h = (track_h * VISIBLE as i32 / N as i32).max(4);
            let max_top = (N - VISIBLE) as i32;
            let thumb_y = FIRST_ROW_Y + (track_h - thumb_h) * self.top as i32 / max_top;
            display
                .fill_solid(
                    &Rectangle::new(Point::new(127, FIRST_ROW_Y), Size::new(1, track_h as u32)),
                    BinaryColor::On,
                )
                .unwrap();
            display
                .fill_solid(
                    &Rectangle::new(Point::new(125, thumb_y), Size::new(3, thumb_h as u32)),
                    BinaryColor::On,
                )
                .unwrap();
        }
    }
}
