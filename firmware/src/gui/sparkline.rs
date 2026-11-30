use embedded_graphics::{
    Drawable,
    pixelcolor::BinaryColor,
    prelude::{DrawTarget, Point, Primitive, Size},
    primitives::{PrimitiveStyle, Rectangle},
};

use crate::output_handler::{SPARKLINE_SAMPLES, SparkBuffer};

/// Render `buffer` as a sparkline inside `rect`. Each sample is one pixel
/// wide; taller bar = higher value.
pub fn render_sparkline<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
    display: &mut D,
    buffer: &SparkBuffer,
    top_left: Point,
    height: u32,
) {
    if buffer.filled == 0 {
        return;
    }

    // Find max for scale
    let mut max: u16 = 1;
    for &v in buffer.data.iter() {
        if v > max {
            max = v;
        }
    }
    if max == 0 {
        max = 1;
    }

    let style = PrimitiveStyle::with_fill(BinaryColor::On);
    let start = if buffer.filled < SPARKLINE_SAMPLES {
        0
    } else {
        buffer.head
    };

    for i in 0..buffer.filled {
        let idx = (start + i) % SPARKLINE_SAMPLES;
        let v = buffer.data[idx];
        let h = ((v as u32) * height) / (max as u32);
        let h = h.max(1);
        let x = top_left.x + i as i32;
        let y = top_left.y + height as i32 - h as i32;
        let _ = Rectangle::new(Point::new(x, y), Size::new(1, h))
            .into_styled(style)
            .draw(display);
    }
}
