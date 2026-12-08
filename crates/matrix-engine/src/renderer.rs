use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::button::ButtonEvent;
use crate::fonts::{draw_text_centered, icons, measure_text, FontKind};
use crate::framebuffer::{Framebuffer, COLS, ROWS};
use crate::schema::{format_compact, MarketplaceStats};

/// Global brightness presets applied via `EN` LEDC hardware PWM (preserves 64-level grayscale).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrightnessMode {
    #[default]
    Full,
    Medium,
    Night,
    Off,
}

impl BrightnessMode {
    pub fn next(self) -> Self {
        match self {
            Self::Full => Self::Medium,
            Self::Medium => Self::Night,
            Self::Night => Self::Off,
            Self::Off => Self::Full,
        }
    }

    pub fn duty_u8(self) -> u8 {
        match self {
            Self::Full => 255,
            Self::Medium => 145,
            Self::Night => 52,
            Self::Off => 0,
        }
    }

    pub fn duty_fraction(self) -> f32 {
        (self.duty_u8() as f32) / 255.0
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "100% (Full)",
            Self::Medium => "57% (Medium)",
            Self::Night => "20% (Night)",
            Self::Off => "0% (Off)",
        }
    }
}

/// Optional hardware diagnostic patterns to verify wiring and orientation on bring-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestPattern {
    WalkingPixel,
    RowSweep,
    ColumnSweep,
    GrayscaleGradient,
}

impl TestPattern {
    pub fn next(self) -> Self {
        match self {
            Self::WalkingPixel => Self::RowSweep,
            Self::RowSweep => Self::ColumnSweep,
            Self::ColumnSweep => Self::GrayscaleGradient,
            Self::GrayscaleGradient => Self::WalkingPixel,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::WalkingPixel => "Walking Pixel",
            Self::RowSweep => "Row Sweep",
            Self::ColumnSweep => "Column Sweep",
            Self::GrayscaleGradient => "Grayscale Gradient",
        }
    }
}

/// Commands emitted by [`MatrixApp`] for the host shell (ESP32 firmware or macOS simulator).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppCommand {
    FetchNow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlideInfo {
    pub id: &'static str,
    pub title: String,
    pub duration_ms: u32,
}

#[derive(Debug, Clone)]
enum SlideKind {
    ActiveListings,
    ViewsToday,
    UsersTotal,
    ActivitySummary,
}

#[derive(Debug, Clone)]
struct Slide {
    id: &'static str,
    title: String,
    duration_ms: u32,
    kind: SlideKind,
}

/// Stateful controller for the IKEA OBEGRÄNSAD display, shared identically between
/// the macOS simulator and the ESP32 firmware.
#[derive(Debug, Clone)]
pub struct MatrixApp {
    stats: Option<MarketplaceStats>,
    slides: Vec<Slide>,
    current_slide: usize,
    slide_elapsed_ms: u32,
    total_elapsed_ms: u64,
    paused: bool,
    brightness: BrightnessMode,
    consecutive_failures: u32,
    test_pattern: Option<TestPattern>,
    framebuffer: Framebuffer,
}

impl Default for MatrixApp {
    fn default() -> Self {
        Self::new()
    }
}

impl MatrixApp {
    pub fn new() -> Self {
        Self {
            stats: None,
            slides: Vec::new(),
            current_slide: 0,
            slide_elapsed_ms: 0,
            total_elapsed_ms: 0,
            paused: false,
            brightness: BrightnessMode::Full,
            consecutive_failures: 0,
            test_pattern: None,
            framebuffer: Framebuffer::new(),
        }
    }

    pub fn stats(&self) -> Option<&MarketplaceStats> {
        self.stats.as_ref()
    }

    pub fn brightness(&self) -> BrightnessMode {
        self.brightness
    }

    pub fn set_brightness(&mut self, mode: BrightnessMode) {
        self.brightness = mode;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    pub fn is_stale(&self) -> bool {
        self.consecutive_failures > 0
    }

    pub fn test_pattern(&self) -> Option<TestPattern> {
        self.test_pattern
    }

    pub fn set_test_pattern(&mut self, pattern: Option<TestPattern>) {
        self.test_pattern = pattern;
    }

    pub fn current_slide_index(&self) -> usize {
        self.current_slide
    }

    pub fn slide_infos(&self) -> Vec<SlideInfo> {
        self.slides
            .iter()
            .map(|s| SlideInfo {
                id: s.id,
                title: s.title.clone(),
                duration_ms: s.duration_ms,
            })
            .collect()
    }

    pub fn select_slide(&mut self, idx: usize) {
        if !self.slides.is_empty() {
            self.current_slide = idx % self.slides.len();
            self.slide_elapsed_ms = 0;
        }
    }

    pub fn next_slide(&mut self) {
        if !self.slides.is_empty() {
            self.current_slide = (self.current_slide + 1) % self.slides.len();
            self.slide_elapsed_ms = 0;
        }
    }

    pub fn prev_slide(&mut self) {
        if !self.slides.is_empty() {
            self.current_slide = if self.current_slide == 0 {
                self.slides.len() - 1
            } else {
                self.current_slide - 1
            };
            self.slide_elapsed_ms = 0;
        }
    }

    /// Updates the displayed marketplace snapshot (resets failure count; preserves current
    /// slide index when possible so 15-min refreshes don't jarringly reset the display).
    pub fn apply_stats(&mut self, stats: MarketplaceStats) {
        let prev_id = self.slides.get(self.current_slide).map(|s| s.id);
        let slides = build_slides(&stats);

        self.current_slide = prev_id
            .and_then(|id| slides.iter().position(|s| s.id == id))
            .unwrap_or(0);
        self.slides = slides;
        self.stats = Some(stats);
        self.consecutive_failures = 0;
    }

    pub fn record_fetch_not_modified(&mut self) {
        self.consecutive_failures = 0;
    }

    pub fn record_fetch_failure(&mut self) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
    }

    /// Maps debounced hardware button gestures to display actions / commands.
    pub fn handle_button_event(&mut self, event: ButtonEvent) -> Option<AppCommand> {
        match event {
            ButtonEvent::SinglePress => {
                if let Some(pat) = self.test_pattern {
                    self.test_pattern = Some(pat.next());
                } else {
                    self.next_slide();
                }
                None
            }
            ButtonEvent::DoublePress => {
                self.brightness = self.brightness.next();
                None
            }
            ButtonEvent::LongPress => Some(AppCommand::FetchNow),
        }
    }

    /// Advances animations/slide rotation by `dt_ms` and redraws the 16×16 [`Framebuffer`].
    pub fn tick(&mut self, dt_ms: u32) -> &Framebuffer {
        self.total_elapsed_ms = self.total_elapsed_ms.saturating_add(dt_ms as u64);

        if let Some(pattern) = self.test_pattern {
            self.render_test_pattern(pattern);
            return &self.framebuffer;
        }

        if !self.paused && !self.slides.is_empty() {
            self.slide_elapsed_ms = self.slide_elapsed_ms.saturating_add(dt_ms);
            let dur = self.slides[self.current_slide].duration_ms;
            if self.slide_elapsed_ms >= dur {
                self.slide_elapsed_ms = 0;
                self.current_slide = (self.current_slide + 1) % self.slides.len();
            }
        }

        self.render_current();
        &self.framebuffer
    }

    pub fn framebuffer(&self) -> &Framebuffer {
        &self.framebuffer
    }

    fn render_current(&mut self) {
        self.framebuffer.clear();

        let Some(stats) = &self.stats else {
            self.render_offline_boot();
            return;
        };

        let Some(slide) = self.slides.get(self.current_slide) else {
            self.render_offline_boot();
            return;
        };

        match &slide.kind {
            SlideKind::ActiveListings => {
                // Car icon on top (soft grayscale) + big active count + subtle +24h bar
                self.framebuffer.draw_pattern(3, 0, icons::CAR, 125);
                let val = format_compact(stats.listings.active);
                draw_adaptive_value(&mut self.framebuffer, &val, 7, 255);
                // Bottom subtle accent bar indicating new listings in last 24h
                let ratio = if stats.listings.active == 0 {
                    0
                } else {
                    ((stats.listings.new_last_24h * 14) / stats.listings.active.max(1)).clamp(1, 14)
                        as i32
                };
                self.framebuffer.draw_hline(1, 15, 14, 28);
                if stats.listings.new_last_24h > 0 {
                    self.framebuffer.draw_hline(1, 15, ratio.max(2), 130);
                }
            }
            SlideKind::ViewsToday => {
                // Sleek two-tone almond eye (soft outline + dark sclera + bright centered pupil)
                self.framebuffer.draw_pattern(3, 0, icons::EYE_OUTLINE, 125);
                self.framebuffer.draw_pattern(3, 0, icons::EYE_PUPIL, 255);
                let val = format_compact(stats.activity.listing_views_today);
                draw_adaptive_value(&mut self.framebuffer, &val, 7, 255);
            }
            SlideKind::UsersTotal => {
                self.framebuffer.draw_pattern(5, 0, icons::USER, 130);
                let val = format_compact(stats.users.total);
                draw_adaptive_value(&mut self.framebuffer, &val, 7, 255);
                self.framebuffer.draw_hline(1, 15, 14, 26);
                if stats.users.new_last_7_days > 0 {
                    let frac = ((stats.users.new_last_7_days * 14) / stats.users.total.max(1))
                        .clamp(2, 14) as i32;
                    self.framebuffer.draw_hline(1, 15, frac, 120);
                }
            }
            SlideKind::ActivitySummary => {
                // Combined engagement (messages + conversations + favorites + saved searches)
                // with 4 bottom channel segments [Msgs | Inq | Favs | Searches] that light up when > 0.
                let channels = [
                    stats.activity.messages_last_24h,
                    stats.activity.conversations_last_24h,
                    stats.activity.favorites_last_24h,
                    stats.activity.active_saved_searches,
                ];
                let total: u64 = channels.iter().sum();
                let max_c = channels.into_iter().max().unwrap_or(0);

                let heart_shade = if total > 0 { 165 } else { 105 };
                self.framebuffer.draw_pattern(4, 0, icons::HEART, heart_shade);
                let val = format_compact(total);
                draw_adaptive_value(&mut self.framebuffer, &val, 7, 255);

                for (i, &c) in channels.iter().enumerate() {
                    let x0 = 1 + (i as i32) * 4;
                    let shade = if c == 0 {
                        26
                    } else if max_c == 0 {
                        160
                    } else {
                        (120 + ((c * 135) / max_c).min(135)) as u8
                    };
                    self.framebuffer.draw_hline(x0, 15, 3, shade);
                }
            }
        }

        // Subtle blinking corner status dot if the latest fetch failed (data is stale)
        if self.consecutive_failures > 0 && ((self.total_elapsed_ms / 750) % 2 == 0) {
            self.framebuffer.set_pixel(15, 0, 110);
        }
    }

    fn render_offline_boot(&mut self) {
        // Gentle pulsing cloud icon + animated 3-dot loader while waiting for first fetch
        let phase = (self.total_elapsed_ms / 180) % 16;
        let pulse = if phase < 8 {
            60 + (phase as u8) * 18
        } else {
            60 + ((15 - phase) as u8) * 18
        };
        self.framebuffer
            .draw_pattern(3, 3, icons::OFFLINE_CLOUD, pulse);

        let active_dot = ((self.total_elapsed_ms / 320) % 3) as i32;
        for i in 0..3 {
            let x = 5 + i * 3;
            let b = if i == active_dot { 255 } else { 42 };
            self.framebuffer.set_pixel(x, 11, b);
        }
    }

    fn render_test_pattern(&mut self, pattern: TestPattern) {
        self.framebuffer.clear();
        match pattern {
            TestPattern::WalkingPixel => {
                let idx = ((self.total_elapsed_ms / 45) as usize) % (ROWS * COLS);
                let x = (idx % COLS) as i32;
                let y = (idx / COLS) as i32;
                self.framebuffer.set_pixel(x, y, 255);
                // Dim orientation markers at (0,0) and (15,0)
                if idx != 0 {
                    self.framebuffer.set_pixel(0, 0, 48);
                }
                if idx != 15 {
                    self.framebuffer.set_pixel(15, 0, 28);
                }
            }
            TestPattern::RowSweep => {
                let y = ((self.total_elapsed_ms / 120) as usize % ROWS) as i32;
                self.framebuffer.draw_hline(0, y, COLS as i32, 255);
                if y > 0 {
                    self.framebuffer.draw_hline(0, y - 1, COLS as i32, 64);
                }
            }
            TestPattern::ColumnSweep => {
                let x = ((self.total_elapsed_ms / 120) as usize % COLS) as i32;
                self.framebuffer.draw_vline(x, 0, ROWS as i32, 255);
                if x > 0 {
                    self.framebuffer.draw_vline(x - 1, 0, ROWS as i32, 64);
                }
            }
            TestPattern::GrayscaleGradient => {
                for y in 0..ROWS {
                    for x in 0..COLS {
                        let v = ((y * COLS + x) as u16 * 255 / 255) as u8;
                        self.framebuffer.set_pixel(x as i32, y as i32, v);
                    }
                }
            }
        }
    }
}

fn draw_adaptive_value(fb: &mut Framebuffer, val: &str, y0: i32, brightness: u8) {
    // Use bold 4x7 when it fits cleanly inside 16 px; otherwise use crisp 3x5 micro.
    if measure_text(FontKind::Metric4x7, val, 1) <= 16 {
        draw_text_centered(fb, FontKind::Metric4x7, val, y0, brightness, 1);
    } else {
        draw_text_centered(fb, FontKind::Micro3x5, val, y0 + 1, brightness, 1);
    }
}

fn build_slides(stats: &MarketplaceStats) -> Vec<Slide> {
    let engagement_total = stats.activity.messages_last_24h
        + stats.activity.conversations_last_24h
        + stats.activity.favorites_last_24h
        + stats.activity.active_saved_searches;

    alloc::vec![
        Slide {
            id: "active_listings",
            title: format!(
                "Active Listings ({}, +{} 24h)",
                stats.listings.active, stats.listings.new_last_24h
            ),
            duration_ms: 5500,
            kind: SlideKind::ActiveListings,
        },
        Slide {
            id: "views_today",
            title: format!("Views Today ({})", stats.activity.listing_views_today),
            duration_ms: 5500,
            kind: SlideKind::ViewsToday,
        },
        Slide {
            id: "users_total",
            title: format!(
                "Users ({}, +{} 7d)",
                stats.users.total, stats.users.new_last_7_days
            ),
            duration_ms: 5500,
            kind: SlideKind::UsersTotal,
        },
        Slide {
            id: "activity_summary",
            title: format!(
                "Activity ({}: {}m / {}c / {}f / {}s)",
                engagement_total,
                stats.activity.messages_last_24h,
                stats.activity.conversations_last_24h,
                stats.activity.favorites_last_24h,
                stats.activity.active_saved_searches
            ),
            duration_ms: 5500,
            kind: SlideKind::ActivitySummary,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_all_slides_for_rich_and_empty_stats() {
        let mut app = MatrixApp::new();
        // Before stats -> renders offline glyph (non-empty)
        let fb = app.tick(100);
        assert!(fb.pixels().iter().any(|&p| p > 0));

        // Both rich and empty stats render the focused 4-slide deck
        for sample in [
            MarketplaceStats::sample_rich(),
            MarketplaceStats::sample_empty(),
        ] {
            app.apply_stats(sample);
            assert_eq!(app.slide_infos().len(), 4);
            for i in 0..4 {
                app.select_slide(i);
                let fb = app.tick(100);
                assert!(
                    fb.pixels().iter().any(|&p| p > 0),
                    "slide {i} produced empty frame"
                );
            }
        }
    }

    #[test]
    fn button_events_control_slides_brightness_and_fetch() {
        let mut app = MatrixApp::new();
        app.apply_stats(MarketplaceStats::sample_rich());
        assert_eq!(app.current_slide_index(), 0);

        assert_eq!(app.handle_button_event(ButtonEvent::SinglePress), None);
        assert_eq!(app.current_slide_index(), 1);

        assert_eq!(app.brightness(), BrightnessMode::Full);
        assert_eq!(app.handle_button_event(ButtonEvent::DoublePress), None);
        assert_eq!(app.brightness(), BrightnessMode::Medium);

        assert_eq!(
            app.handle_button_event(ButtonEvent::LongPress),
            Some(AppCommand::FetchNow)
        );
    }
}
