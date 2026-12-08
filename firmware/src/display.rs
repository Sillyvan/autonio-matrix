use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use esp_idf_svc::hal::gpio::{AnyIOPin, Gpio18, Gpio21, Gpio22, Gpio23};
use esp_idf_svc::hal::ledc::config::TimerConfig as LedcTimerConfig;
use esp_idf_svc::hal::ledc::{LedcDriver, LedcTimerDriver, Resolution, CHANNEL0, TIMER0};
use esp_idf_svc::hal::spi::config::{Config as SpiConfig, DriverConfig as SpiDriverConfig, MODE_0};
use esp_idf_svc::hal::spi::{SpiDeviceDriver, SPI3};
use esp_idf_svc::hal::units::FromValueType;
use esp_idf_svc::timer::{EspTaskTimerService, EspTimer};
use matrix_engine::{compile_planes, BitPlanes, BrightnessMode, Framebuffer, Rotation, GRAY_LEVELS};

/// Refresh timer tick period: 200 µs × 64 bit-planes = 12.8 ms (~78 Hz full grayscale refresh).
pub const TICK_PERIOD: Duration = Duration::from_micros(200);

/// Hardware display controller for the IKEA OBEGRÄNSAD 16×16 LED matrix.
///
/// - `CLK`   = GPIO 18 (native VSPI SCLK, 10 MHz, Mode 0, MSB-first)
/// - `DATA`  = GPIO 23 (native VSPI MOSI)
/// - `LATCH` = GPIO 22 (driven automatically as hardware SPI CS, active-LOW)
/// - `EN`    = GPIO 21 (40 kHz LEDC PWM, active-LOW — preserves 64-level grayscale at low brightness)
pub struct MatrixDisplay<'d> {
    pending_planes: Arc<Mutex<Option<BitPlanes>>>,
    en_pwm: LedcDriver<'d>,
    rotation: Rotation,
    _refresh_timer: EspTimer<'static>,
}

impl<'d> MatrixDisplay<'d> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        spi3: SPI3<'static>,
        clk: Gpio18<'static>,
        data: Gpio23<'static>,
        latch: Gpio22<'static>,
        en_pin: Gpio21<'d>,
        ledc_timer: TIMER0<'d>,
        ledc_channel: CHANNEL0<'d>,
        rotation: Rotation,
    ) -> Result<Self> {
        // 1. Configure EN (GPIO 21) first at 100% HIGH (active-LOW => panel blanked during startup).
        let pwm_timer = LedcTimerDriver::new(
            ledc_timer,
            &LedcTimerConfig::new()
                .frequency(40.kHz().into())
                .resolution(Resolution::Bits8),
        )?;
        let mut en_pwm = LedcDriver::new(ledc_channel, pwm_timer, en_pin)?;
        en_pwm.set_duty(en_pwm.get_max_duty())?;

        // 2. Configure VSPI (SPI3) at 10 MHz, Mode 0, MSB-first, using LATCH (GPIO 22) as hardware CS.
        let spi_config = SpiConfig::new()
            .baudrate(10.MHz().into())
            .data_mode(MODE_0);
        let mut spi = SpiDeviceDriver::new_single(
            spi3,
            clk,
            data,
            None::<AnyIOPin>,
            Some(latch),
            &SpiDriverConfig::new(),
            &spi_config,
        )?;

        // 3. Push one all-zero blank frame before enabling output.
        let blank = BitPlanes::blank();
        spi.write(&blank.planes[0])?;

        // 4. Start the 200 µs Core 1 esp_timer callback (CONFIG_ESP_TIMER_TASK_AFFINITY_CPU1=y).
        let pending_planes: Arc<Mutex<Option<BitPlanes>>> = Arc::new(Mutex::new(None));
        let shared = Arc::clone(&pending_planes);
        let mut front = blank;
        let mut tick: usize = 0;

        let timer_service = EspTaskTimerService::new()?;
        let refresh_timer = timer_service.timer(move || {
            // Swap only at tick 0 (boundary of a complete 64-plane PWM cycle) so frames never tear.
            if tick == 0 {
                if let Ok(mut slot) = shared.try_lock() {
                    if let Some(next_planes) = slot.take() {
                        front = next_planes;
                    }
                }
            }
            let _ = spi.write(&front.planes[tick]);
            tick = (tick + 1) & (GRAY_LEVELS - 1);
        })?;
        refresh_timer.every(TICK_PERIOD)?;

        Ok(Self {
            pending_planes,
            en_pwm,
            rotation,
            _refresh_timer: refresh_timer,
        })
    }

    /// Compiles `fb` into 64 bit-planes and queues it for an atomic tick-0 swap.
    pub fn present(&self, fb: &Framebuffer) {
        let compiled = compile_planes(fb, self.rotation);
        if let Ok(mut slot) = self.pending_planes.lock() {
            *slot = Some(compiled);
        }
    }

    /// Sets global panel brightness via active-LOW 40 kHz LEDC PWM on `EN`.
    pub fn set_brightness(&mut self, mode: BrightnessMode) -> Result<()> {
        let max_duty = self.en_pwm.get_max_duty();
        let on_duty = (mode.duty_u8() as u32 * max_duty) / 255;
        // EN is active-LOW: higher duty = darker, max_duty = fully off.
        let inverted = max_duty.saturating_sub(on_duty);
        self.en_pwm.set_duty(inverted)?;
        Ok(())
    }
}
