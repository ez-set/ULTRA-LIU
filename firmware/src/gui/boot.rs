use embedded_graphics::{
    Drawable,
    mono_font::{MonoTextStyle, ascii::FONT_6X13_BOLD, ascii::FONT_5X7},
    pixelcolor::BinaryColor,
    prelude::{DrawTarget, Point, Primitive, Size},
    primitives::{Circle, PrimitiveStyle},
    text::Text,
};

/// Render a splash: "Electrolysis meow :3" + a paw print.
pub fn render_splash<E: core::fmt::Debug, D: DrawTarget<Color = BinaryColor, Error = E>>(
    display: &mut D,
) {
    let fill = PrimitiveStyle::with_fill(BinaryColor::On);

    // Paw print — one large pad + four toes.
    let cx = 64;
    let cy = 22;
    let _ = Circle::new(Point::new(cx - 6, cy), 12).into_styled(fill).draw(display); // pad
    let _ = Circle::new(Point::new(cx - 12, cy - 8), 5)
        .into_styled(fill)
        .draw(display);
    let _ = Circle::new(Point::new(cx - 4, cy - 12), 5)
        .into_styled(fill)
        .draw(display);
    let _ = Circle::new(Point::new(cx + 4, cy - 12), 5)
        .into_styled(fill)
        .draw(display);
    let _ = Circle::new(Point::new(cx + 12, cy - 8), 5)
        .into_styled(fill)
        .draw(display);

    // Title
    let title_style = MonoTextStyle::new(&FONT_6X13_BOLD, BinaryColor::On);
    let _ = Text::new("Electrolysis", Point::new(20, 52), title_style).draw(display);

    // Subtitle
    let sub_style = MonoTextStyle::new(&FONT_5X7, BinaryColor::On);
    let _ = Text::new("meow :3", Point::new(46, 62), sub_style).draw(display);
}
