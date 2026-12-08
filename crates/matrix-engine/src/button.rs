/// High-level gestures emitted by [`ButtonStateMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonEvent {
    SinglePress,
    DoublePress,
    LongPress,
}

/// Timing thresholds for the physical hardware button (GPIO 32 / simulator).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ButtonConfig {
    pub debounce_ms: u64,
    pub double_click_window_ms: u64,
    pub long_press_ms: u64,
}

impl Default for ButtonConfig {
    fn default() -> Self {
        Self {
            debounce_ms: 35,
            double_click_window_ms: 340,
            long_press_ms: 1500,
        }
    }
}

/// Debounced single / double / long-press state machine shared identically between
/// the ESP32 GPIO 32 task and the macOS egui simulator.
#[derive(Debug, Clone)]
pub struct ButtonStateMachine {
    config: ButtonConfig,
    raw_pressed: bool,
    raw_changed_at: u64,
    stable_pressed: bool,
    pressed_since: Option<u64>,
    long_press_fired: bool,
    pending_single_since: Option<u64>,
}

impl Default for ButtonStateMachine {
    fn default() -> Self {
        Self::new(ButtonConfig::default())
    }
}

impl ButtonStateMachine {
    pub const fn new(config: ButtonConfig) -> Self {
        Self {
            config,
            raw_pressed: false,
            raw_changed_at: 0,
            stable_pressed: false,
            pressed_since: None,
            long_press_fired: false,
            pending_single_since: None,
        }
    }

    pub fn config(&self) -> ButtonConfig {
        self.config
    }

    pub fn is_pressed(&self) -> bool {
        self.stable_pressed
    }

    /// Progress toward triggering a long press (`0.0..=1.0`), or `None` when released.
    pub fn hold_progress(&self, now_ms: u64) -> Option<f32> {
        let start = self.pressed_since?;
        let elapsed = now_ms.saturating_sub(start) as f32;
        let frac = elapsed / (self.config.long_press_ms.max(1) as f32);
        Some(frac.clamp(0.0, 1.0))
    }

    /// Feeds the current raw button state (`true` = physically pressed) at `now_ms`.
    /// Call periodically (e.g. every 10–16 ms) even when state hasn't changed so
    /// long-press and single-click timers fire promptly.
    pub fn update(&mut self, raw_pressed: bool, now_ms: u64) -> Option<ButtonEvent> {
        if raw_pressed != self.raw_pressed {
            self.raw_pressed = raw_pressed;
            self.raw_changed_at = now_ms;
        }

        // Apply debounce filter
        if self.raw_pressed != self.stable_pressed
            && now_ms.saturating_sub(self.raw_changed_at) >= self.config.debounce_ms
        {
            self.stable_pressed = self.raw_pressed;
            if self.stable_pressed {
                // Falling/press edge
                self.pressed_since = Some(now_ms);
                self.long_press_fired = false;
            } else {
                // Release edge
                self.pressed_since = None;
                if self.long_press_fired {
                    self.long_press_fired = false;
                    self.pending_single_since = None;
                } else if self.pending_single_since.is_some() {
                    self.pending_single_since = None;
                    return Some(ButtonEvent::DoublePress);
                } else {
                    self.pending_single_since = Some(now_ms);
                }
            }
        }

        // Check long-press threshold while held
        if self.stable_pressed && !self.long_press_fired {
            if let Some(start) = self.pressed_since {
                if now_ms.saturating_sub(start) >= self.config.long_press_ms {
                    self.long_press_fired = true;
                    self.pending_single_since = None;
                    return Some(ButtonEvent::LongPress);
                }
            }
        }

        // Check expired double-click window -> emit SinglePress
        if !self.stable_pressed {
            if let Some(released_at) = self.pending_single_since {
                if now_ms.saturating_sub(released_at) >= self.config.double_click_window_ms {
                    self.pending_single_since = None;
                    return Some(ButtonEvent::SinglePress);
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_single_press_after_double_click_window() {
        let mut fsm = ButtonStateMachine::default();
        assert_eq!(fsm.update(true, 100), None);
        assert_eq!(fsm.update(true, 140), None); // debounced press
        assert_eq!(fsm.update(false, 200), None);
        assert_eq!(fsm.update(false, 240), None); // debounced release
        assert_eq!(fsm.update(false, 500), None); // inside 340ms window
        assert_eq!(fsm.update(false, 585), Some(ButtonEvent::SinglePress));
        assert_eq!(fsm.update(false, 700), None);
    }

    #[test]
    fn detects_double_press() {
        let mut fsm = ButtonStateMachine::default();
        assert_eq!(fsm.update(true, 100), None);
        assert_eq!(fsm.update(true, 140), None);
        assert_eq!(fsm.update(false, 180), None);
        assert_eq!(fsm.update(false, 220), None);
        assert_eq!(fsm.update(true, 300), None);
        assert_eq!(fsm.update(true, 340), None);
        assert_eq!(fsm.update(false, 380), None);
        assert_eq!(fsm.update(false, 420), Some(ButtonEvent::DoublePress));
    }

    #[test]
    fn detects_long_press_without_trailing_single_press() {
        let mut fsm = ButtonStateMachine::default();
        assert_eq!(fsm.update(true, 100), None);
        assert_eq!(fsm.update(true, 140), None); // stable press starts at 140
        assert_eq!(fsm.update(true, 1600), None);
        assert_eq!(fsm.update(true, 1640), Some(ButtonEvent::LongPress));
        // Releasing after long press must not fire another event
        assert_eq!(fsm.update(false, 1700), None);
        assert_eq!(fsm.update(false, 1750), None);
        assert_eq!(fsm.update(false, 2300), None);
    }
}
