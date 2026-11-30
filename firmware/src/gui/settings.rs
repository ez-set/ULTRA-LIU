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
    buzzer::{BUZZER_COMMAND_CHANNEL, BuzzerCommand},
    settings::{
        MAX_CURRENT_UA, MAX_CURRENT_UA_CAP, MAX_RAMP_TIME_MS, MAX_TARGET_LYE_LU, MIN_CURRENT_UA,
        MIN_TARGET_LYE_LU, RAMP_TIME_MS, SAVE_SETTINGS_CHANNEL, TARGET_LYE_LU,
        reflect_active_preset,
    },
    stats::{
        ACTIVE_PRESET, BUZZER_PROFILE, BuzzerProfile, LEARN_MODE, PRESET_COUNT, PRESETS,
    },
};

// Row indices
const ROW_CUR: usize = 0;
const ROW_LYE: usize = 1;
const ROW_RAMP: usize = 2;
const ROW_BUZZER: usize = 3;
const ROW_LEARN: usize = 4;
const ROW_SAVE: usize = 5;
const ROW_CANCEL: usize = 6;
const ROW_COUNT: usize = 7;

/// Extended settings editor. Edits the active preset's slot directly.
pub struct Settings {
    max_current_ua: i32,
    target_lye_lu: i32,
    ramp_time_ms: i32,
    buzzer_profile: u8,
    learn_mode: bool,
    selected: usize,
    clicked: bool,
}

impl Settings {
    pub fn new() -> Self {
        let idx = (ACTIVE_PRESET.load(Ordering::Relaxed) as usize) % PRESET_COUNT;
        let slot = &PRESETS[idx];
        Self {
            max_current_ua: slot.max_current_ua.load(Ordering::Relaxed) as i32,
            target_lye_lu: slot.target_lye_lu.load(Ordering::Relaxed) as i32,
            ramp_time_ms: slot.ramp_time_ms.load(Ordering::Relaxed) as i32,
            buzzer_profile: BUZZER_PROFILE.load(Ordering::Relaxed),
            learn_mode: LEARN_MODE.load(Ordering::Relaxed) != 0,
            selected: 0,
            clicked: false,
        }
    }

    /// Encoder acceleration: bigger jumps for a fast spin.
    fn accel(delta: i16) -> i16 {
        let abs = delta.unsigned_abs() as i16;
        let sign = delta.signum();
        let scaled = if abs >= 4 {
            abs * abs
        } else {
            abs
        };
        sign * scaled
    }

    pub fn scroll(&mut self, delta: i16) {
        if self.clicked {
            let d = Self::accel(delta) as i32;
            match self.selected {
                ROW_CUR => {
                    self.max_current_ua =
                        (self.max_current_ua + d * 25).clamp(MIN_CURRENT_UA as i32, MAX_CURRENT_UA_CAP as i32);
                }
                ROW_LYE => {
                    self.target_lye_lu =
                        (self.target_lye_lu + d).clamp(MIN_TARGET_LYE_LU as i32, MAX_TARGET_LYE_LU as i32);
                }
                ROW_RAMP => {
                    self.ramp_time_ms =
                        (self.ramp_time_ms + d * 25).clamp(0, MAX_RAMP_TIME_MS as i32);
                }
                ROW_BUZZER => {
                    let n = 3i32;
                    let next = ((self.buzzer_profile as i32) + n + delta.signum() as i32) % n;
                    self.buzzer_profile = next as u8;
                }
                ROW_LEARN => {
                    if delta != 0 {
                        self.learn_mode = !self.learn_mode;
                    }
                }
                _ => {}
            }
        } else {
            let count = ROW_COUNT as i16;
            let d = delta % count;
            let s = self.selected as i16;
            self.selected = ((s + count + d) % count) as usize;
        }
    }

    /// Returns true on Save or Cancel (view should be dismissed).
    pub async fn click(&mut self) -> bool {
        match self.selected {
            ROW_SAVE => {
                BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::ACCEPT).await;
                // Commit into active preset
                let idx = (ACTIVE_PRESET.load(Ordering::Relaxed) as usize) % PRESET_COUNT;
                let slot = &PRESETS[idx];
                slot.max_current_ua
                    .store(self.max_current_ua as u32, Ordering::Relaxed);
                slot.target_lye_lu
                    .store(self.target_lye_lu as u32, Ordering::Relaxed);
                slot.ramp_time_ms
                    .store(self.ramp_time_ms as u32, Ordering::Relaxed);
                BUZZER_PROFILE.store(self.buzzer_profile, Ordering::Relaxed);
                LEARN_MODE.store(if self.learn_mode { 1 } else { 0 }, Ordering::Relaxed);
                reflect_active_preset();
                SAVE_SETTINGS_CHANNEL.signal(());
                // Also mirror into legacy top-level atomics for immediate use
                MAX_CURRENT_UA.store(self.max_current_ua as u16, Ordering::Relaxed);
                TARGET_LYE_LU.store(self.target_lye_lu as u16, Ordering::Relaxed);
                RAMP_TIME_MS.store(self.ramp_time_ms as u16, Ordering::Relaxed);
                return true;
            }
            ROW_CANCEL => {
                BUZZER_COMMAND_CHANNEL.send(BuzzerCommand::CANCEL).await;
                return true;
            }
            _ => {
                BUZZER_COMMAND_CHANNEL
                    .send(if self.clicked {
                        BuzzerCommand::ACCEPT
                    } else {
                        BuzzerCommand::OK
                    })
                    .await;
                self.clicked = !self.clicked;
            }
        }
        false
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

        // Show a paged window of 4 rows (selected always in view)
        let page = self.selected / 4;
        let start = page * 4;
        let end = (start + 4).min(ROW_COUNT);

        for (row_i, row) in (start..end).enumerate() {
            let top_left = Point::new(0, 16 + row_i as i32 * 12);
            let selected = row == self.selected;

            let mut text = ArrayString::<40>::new();
            match row {
                ROW_CUR => {
                    let _ = write!(
                        &mut text,
                        "{}Cur {:.2} mA{}",
                        if selected && self.clicked { ">" } else { " " },
                        self.max_current_ua as f32 / 1000.0,
                        if selected && self.clicked { "<" } else { " " },
                    );
                }
                ROW_LYE => {
                    let _ = write!(
                        &mut text,
                        "{}Lye {} LU{}",
                        if selected && self.clicked { ">" } else { " " },
                        self.target_lye_lu,
                        if selected && self.clicked { "<" } else { " " },
                    );
                }
                ROW_RAMP => {
                    let _ = write!(
                        &mut text,
                        "{}Ramp {} ms{}",
                        if selected && self.clicked { ">" } else { " " },
                        self.ramp_time_ms,
                        if selected && self.clicked { "<" } else { " " },
                    );
                }
                ROW_BUZZER => {
                    let _ = write!(
                        &mut text,
                        "{}Buzzer: {}{}",
                        if selected && self.clicked { ">" } else { " " },
                        BuzzerProfile::from_u8(self.buzzer_profile).name(),
                        if selected && self.clicked { "<" } else { " " },
                    );
                }
                ROW_LEARN => {
                    let _ = write!(
                        &mut text,
                        "{}Learn: {}{}",
                        if selected && self.clicked { ">" } else { " " },
                        if self.learn_mode { "on" } else { "off" },
                        if selected && self.clicked { "<" } else { " " },
                    );
                }
                ROW_SAVE => {
                    let _ = write!(&mut text, " Save");
                }
                ROW_CANCEL => {
                    let _ = write!(&mut text, " Cancel");
                }
                _ => {}
            }

            if selected {
                let _ = Rectangle::new(top_left, Size::new(128, 12))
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

use embedded_graphics::prelude::Primitive;
