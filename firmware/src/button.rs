use embassy_rp::{
    Peri,
    gpio::{Input, Pin, Pull},
};
use embassy_time::Instant;

/// How long a press must be held to count as a "long press".
pub const LONG_PRESS_MS: u64 = 800;

pub struct Button<'a> {
    input: Input<'a>,
    cur_state: bool,
    press_start: Option<Instant>,
    long_press_emitted: bool,
}

impl<'a> Button<'a> {
    pub fn new<PIN: Pin>(pin: Peri<'a, PIN>) -> Self {
        Self {
            input: Input::new(pin, Pull::Up),
            cur_state: true,
            press_start: None,
            long_press_emitted: false,
        }
    }

    /// True on the rising edge of a **short** press (release before the
    /// long-press threshold). Debounced by the caller's poll rate.
    pub fn clicked(&mut self) -> bool {
        let new_state = self.input.is_high();
        let mut short_click = false;

        if self.cur_state && !new_state {
            // press
            self.press_start = Some(Instant::now());
            self.long_press_emitted = false;
        } else if !self.cur_state && new_state {
            // release
            if let Some(t) = self.press_start.take() {
                if !self.long_press_emitted
                    && t.elapsed().as_millis() < LONG_PRESS_MS
                {
                    short_click = true;
                }
            }
            self.long_press_emitted = false;
        }

        self.cur_state = new_state;
        short_click
    }

    /// True exactly once per press when the press has been held for
    /// `LONG_PRESS_MS`. The consuming edge for `clicked()` is suppressed
    /// on that press so a long press does not also generate a short click.
    pub fn long_pressed(&mut self) -> bool {
        if !self.cur_state {
            // currently held
            if let Some(t) = self.press_start {
                if !self.long_press_emitted && t.elapsed().as_millis() >= LONG_PRESS_MS {
                    self.long_press_emitted = true;
                    return true;
                }
            }
        }
        false
    }

    /// Raw pressed state (true = held).
    pub fn is_pressed(&self) -> bool {
        !self.cur_state
    }
}
