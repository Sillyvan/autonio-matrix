use core::convert::Infallible;
use embedded_graphics::geometry::{OriginDimensions, Size};
use embedded_graphics::pixelcolor::{Gray8, GrayColor};
use embedded_graphics::draw_target::DrawTarget;
use embedded_graphics::Pixel;

pub const COLS: usize = 16;
pub const ROWS: usize = 16;
pub const TOTAL_PIXELS: usize = ROWS * COLS;

/// Logical 16×16 8-bit perceptual grayscale framebuffer (row-major, top-left origin).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Framebuffer {
    pixels: [u8; TOTAL_PIXELS],
}

impl Default for Framebuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Framebuffer {
    pub const fn new() -> Self {
        Self {
            pixels: [0u8; TOTAL_PIXELS],
        }
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    pub fn fill(&mut self, value: u8) {
        self.pixels.fill(value);
    }

    pub fn pixels(&self) -> &[u8; TOTAL_PIXELS] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [u8; TOTAL_PIXELS] {
        &mut self.pixels
    }

    #[inline]
    pub fn set_pixel(&mut self, x: i32, y: i32, brightness: u8) {
        if x >= 0 && x < COLS as i32 && y >= 0 && y < ROWS as i32 {
            self.pixels[(y as usize) * COLS + (x as usize)] = brightness;
        }
    }

    #[inline]
    pub fn get_pixel(&self, x: i32, y: i32) -> u8 {
        if x >= 0 && x < COLS as i32 && y >= 0 && y < ROWS as i32 {
            self.pixels[(y as usize) * COLS + (x as usize)]
        } else {
            0
        }
    }

    pub fn draw_hline(&mut self, x: i32, y: i32, len: i32, brightness: u8) {
        for dx in 0..len {
            self.set_pixel(x + dx, y, brightness);
        }
    }

    pub fn draw_vline(&mut self, x: i32, y: i32, len: i32, brightness: u8) {
        for dy in 0..len {
            self.set_pixel(x, y + dy, brightness);
        }
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, brightness: u8) {
        for dy in 0..h {
            for dx in 0..w {
                self.set_pixel(x + dx, y + dy, brightness);
            }
        }
    }

    /// Draws an ASCII bitmap (`'#'` or `'1'` = on, `.`/`'0'`/`' '` = skip).
    pub fn draw_pattern(&mut self, x0: i32, y0: i32, rows: &[&str], brightness: u8) {
        for (ry, row) in rows.iter().enumerate() {
            for (rx, ch) in row.chars().enumerate() {
                if ch == '#' || ch == '1' {
                    self.set_pixel(x0 + rx as i32, y0 + ry as i32, brightness);
                }
            }
        }
    }
}

impl OriginDimensions for Framebuffer {
    fn size(&self) -> Size {
        Size::new(COLS as u32, ROWS as u32)
    }
}

impl DrawTarget for Framebuffer {
    type Color = Gray8;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(coord, color) in pixels {
            self.set_pixel(coord.x, coord.y, color.luma());
        }
        Ok(())
    }
}
