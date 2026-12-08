use crate::framebuffer::{Framebuffer, TOTAL_PIXELS};
use crate::mapping::{rotated_pixel_map, Rotation};

/// Number of PWM time slices per full grayscale refresh cycle (must be a power of 2).
pub const GRAY_LEVELS: usize = 64;
pub const BYTES_PER_PLANE: usize = TOTAL_PIXELS / 8;

/// Precompiled SPI bit-planes ready to stream MSB-first to the shift registers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitPlanes {
    pub planes: [[u8; BYTES_PER_PLANE]; GRAY_LEVELS],
}

impl Default for BitPlanes {
    fn default() -> Self {
        Self::blank()
    }
}

impl BitPlanes {
    pub const fn blank() -> Self {
        Self {
            planes: [[0u8; BYTES_PER_PLANE]; GRAY_LEVELS],
        }
    }
}

/// Bit-reversed 6-bit PWM threshold order (`rev6(tick)` in `0..64`).
/// Spreads a dim pixel's on-ticks evenly across the refresh cycle to minimize flicker.
pub const PWM_THRESHOLDS: [u8; GRAY_LEVELS] = build_pwm_thresholds();

const fn reverse_bits_6(mut v: u8) -> u8 {
    let mut out = 0u8;
    let mut i = 0;
    while i < 6 {
        out = (out << 1) | (v & 1);
        v >>= 1;
        i += 1;
    }
    out
}

const fn build_pwm_thresholds() -> [u8; GRAY_LEVELS] {
    let mut t = [0u8; GRAY_LEVELS];
    let mut i = 0;
    while i < GRAY_LEVELS {
        t[i] = reverse_bits_6(i as u8);
        i += 1;
    }
    t
}

/// Gamma 2.2 LUT mapping perceptual brightness `0..=255` to linear on-ticks `0..=64`.
///
/// Computed at compile time using `round((v / 255)^2.2 * 64)` with a minimum of `1`
/// for any non-zero input so subtle UI accents never vanish completely.
pub const GAMMA_LUT: [u8; 256] = [
     0,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,
     1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,
     1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  1,  2,
     2,  2,  2,  2,  2,  2,  2,  2,  2,  2,  2,  3,  3,  3,  3,  3,
     3,  3,  3,  3,  4,  4,  4,  4,  4,  4,  4,  4,  5,  5,  5,  5,
     5,  5,  5,  6,  6,  6,  6,  6,  6,  7,  7,  7,  7,  7,  7,  8,
     8,  8,  8,  8,  9,  9,  9,  9,  9, 10, 10, 10, 10, 10, 11, 11,
    11, 11, 12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 15, 15,
    15, 15, 16, 16, 16, 17, 17, 17, 17, 18, 18, 18, 19, 19, 19, 20,
    20, 20, 21, 21, 21, 22, 22, 22, 23, 23, 23, 24, 24, 24, 25, 25,
    25, 26, 26, 27, 27, 27, 28, 28, 29, 29, 29, 30, 30, 31, 31, 31,
    32, 32, 33, 33, 34, 34, 34, 35, 35, 36, 36, 37, 37, 38, 38, 39,
    39, 40, 40, 40, 41, 41, 42, 42, 43, 43, 44, 44, 45, 45, 46, 46,
    47, 48, 48, 49, 49, 50, 50, 51, 51, 52, 52, 53, 54, 54, 55, 55,
    56, 56, 57, 58, 58, 59, 59, 60, 61, 61, 62, 62, 63, 64, 64, 64,
    64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64,
];

/// Compiles a logical 16×16 [`Framebuffer`] into 64 SPI bit-planes with rotation,
/// `POSITIONS` shift-register mapping, gamma 2.2 LUT, bit-reversed thresholds,
/// and per-pixel phase offset `(k * 37) % 64` to spread simultaneous LED current.
pub fn compile_planes(fb: &Framebuffer, rotation: Rotation) -> BitPlanes {
    let pixel_map = rotated_pixel_map(rotation);
    let mut ticks = [0u8; TOTAL_PIXELS];
    for k in 0..TOTAL_PIXELS {
        let logical = pixel_map[k] as usize;
        ticks[k] = GAMMA_LUT[fb.pixels()[logical] as usize];
    }

    let mut out = BitPlanes::blank();
    for (tick, plane) in out.planes.iter_mut().enumerate() {
        let base_threshold = PWM_THRESHOLDS[tick];
        for (byte_idx, byte_slot) in plane.iter_mut().enumerate() {
            let mut byte = 0u8;
            for bit in 0..8 {
                let k = byte_idx * 8 + bit;
                let phase = ((k * 37) & (GRAY_LEVELS - 1)) as u8;
                let threshold = base_threshold.wrapping_add(phase) & ((GRAY_LEVELS - 1) as u8);
                let on = ticks[k] > threshold;
                byte = (byte << 1) | (on as u8);
            }
            *byte_slot = byte;
        }
    }
    out
}

/// Reconstructs the linear duty cycle (`0..=64` on-ticks, scaled to `0..=255` for display)
/// for every **logical** pixel by counting bits directly across all 64 compiled SPI bit-planes.
///
/// Used both in unit tests and by the macOS simulator so the simulator displays the
/// exact hardware bit-stream output.
pub fn reconstruct_logical(planes: &BitPlanes, rotation: Rotation) -> [u8; TOTAL_PIXELS] {
    let pixel_map = rotated_pixel_map(rotation);
    let mut on_counts = [0u8; TOTAL_PIXELS];

    for plane in &planes.planes {
        for (byte_idx, &byte) in plane.iter().enumerate() {
            for bit in 0..8 {
                let k = byte_idx * 8 + bit;
                if (byte >> (7 - bit)) & 1 != 0 {
                    on_counts[k] += 1;
                }
            }
        }
    }

    let mut logical = [0u8; TOTAL_PIXELS];
    for k in 0..TOTAL_PIXELS {
        let idx = pixel_map[k] as usize;
        // Scale 0..=64 linear ticks to 0..=255 for visualization
        logical[idx] = ((on_counts[k] as u16 * 255) / (GRAY_LEVELS as u16)) as u8;
    }
    logical
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pwm_on_counts_match_gamma_lut_for_every_pixel_and_level() {
        // Test all 256 perceptual levels simultaneously across the 256 pixels!
        let mut fb = Framebuffer::new();
        for i in 0..TOTAL_PIXELS {
            fb.pixels_mut()[i] = i as u8;
        }

        for rot in [
            Rotation::Deg0,
            Rotation::Deg90,
            Rotation::Deg180,
            Rotation::Deg270,
        ] {
            let planes = compile_planes(&fb, rot);
            let pixel_map = rotated_pixel_map(rot);
            for k in 0..TOTAL_PIXELS {
                let byte_idx = k / 8;
                let bit = k % 8;
                let mut on_count = 0u8;
                for plane in &planes.planes {
                    if (plane[byte_idx] >> (7 - bit)) & 1 != 0 {
                        on_count += 1;
                    }
                }
                let logical = pixel_map[k] as usize;
                let expected = GAMMA_LUT[fb.pixels()[logical] as usize];
                assert_eq!(
                    on_count, expected,
                    "pixel k={k} (logical={logical}, rot={rot:?}) mismatch"
                );
            }
        }
    }

    #[test]
    fn pwm_thresholds_cover_all_64_values_once() {
        let mut seen = [false; GRAY_LEVELS];
        for &t in &PWM_THRESHOLDS {
            assert!((t as usize) < GRAY_LEVELS);
            assert!(!seen[t as usize]);
            seen[t as usize] = true;
        }
        assert!(seen.iter().all(|&x| x));
    }
}
