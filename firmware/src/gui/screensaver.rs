use embedded_graphics::{
    Drawable,
    pixelcolor::BinaryColor,
    prelude::{DrawTarget, Point, Primitive, Size},
    primitives::{Circle, PrimitiveStyle, Rectangle, Triangle},
};

/// A tiny wandering cat that bounces around the OLED. Renders as a small
/// silhouette (body + two ear triangles + tail). Pure primitive rendering,
/// no image assets.
pub struct Screensaver {
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    frame: u32,
}

impl Screensaver {
    pub fn new() -> Self {
        Self {
            x: 32,
            y: 24,
            vx: 1,
            vy: 1,
            frame: 0,
        }
    }

    pub fn tick(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.x += self.vx;
        self.y += self.vy;
        // Bounce
        if self.x < 4 || self.x > 128 - 20 {
            self.vx = -self.vx;
            self.x = self.x.clamp(4, 128 - 20);
        }
        if self.y < 4 || self.y > 64 - 12 {
            self.vy = -self.vy;
            self.y = self.y.clamp(4, 64 - 12);
        }
    }

    pub fn render<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
        &self,
        display: &mut D,
    ) {
        let stroke = PrimitiveStyle::with_stroke(BinaryColor::On, 1);
        let fill = PrimitiveStyle::with_fill(BinaryColor::On);

        // Body (blob)
        let _ = Rectangle::new(Point::new(self.x, self.y + 3), Size::new(12, 6))
            .into_styled(fill)
            .draw(display);

        // Head
        let _ = Circle::new(Point::new(self.x - 2, self.y + 1), 6)
            .into_styled(fill)
            .draw(display);

        // Ears (little triangles above head)
        let _ = Triangle::new(
            Point::new(self.x - 1, self.y),
            Point::new(self.x + 1, self.y - 3),
            Point::new(self.x + 2, self.y),
        )
        .into_styled(stroke)
        .draw(display);
        let _ = Triangle::new(
            Point::new(self.x + 2, self.y),
            Point::new(self.x + 4, self.y - 3),
            Point::new(self.x + 5, self.y),
        )
        .into_styled(stroke)
        .draw(display);

        // Tail (little curved thing — approximated with two short strokes)
        let tail_up = (self.frame / 8) & 1 == 0;
        let tail_y_end = if tail_up { self.y - 2 } else { self.y + 6 };
        let _ = Rectangle::new(
            Point::new(self.x + 12, self.y + 3),
            Size::new(2, tail_y_end.abs_diff(self.y + 3) as u32 + 1),
        )
        .into_styled(stroke)
        .draw(display);
    }
}
