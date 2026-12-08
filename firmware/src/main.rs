#![forbid(unsafe_code)]

mod display;
mod net;
mod serial_bridge;

use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::gpio::{PinDriver, Pull};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use log::{info, warn};
use matrix_engine::{
    AppCommand, BrightnessMode, ButtonStateMachine, Framebuffer, MarketplaceStats, MatrixApp,
    Rotation,
};

use crate::display::MatrixDisplay;
use crate::net::FetchOutcome;
use crate::serial_bridge::SerialCommand;

/// Build-time configuration loaded from `firmware/cfg.toml` (gitignored).
/// Falls back to safe placeholders if `cfg.toml` has not been created yet.
#[toml_cfg::toml_config]
pub struct Config {
    #[default("")]
    wifi_ssid: &'static str,
    #[default("")]
    wifi_psk: &'static str,
    #[default("https://autonio.ch/api/stats")]
    api_url: &'static str,
    #[default("")]
    api_key: &'static str,
    #[default(900u64)]
    poll_seconds: u64,
    #[default(0u16)]
    rotation_deg: u16,
    #[default(true)]
    serial_mirror: bool,
}

enum NetUpdate {
    Stats(MarketplaceStats),
    NotModified,
    Failed,
}

fn parse_rotation(deg: u16) -> Rotation {
    match deg {
        90 => Rotation::Deg90,
        180 => Rotation::Deg180,
        270 => Rotation::Deg270,
        _ => Rotation::Deg0,
    }
}

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();

    let cfg = CONFIG;
    info!(
        "autonio-matrix firmware booting (url={}, poll={}s, rot={}°, serial_mirror={})",
        cfg.api_url, cfg.poll_seconds, cfg.rotation_deg, cfg.serial_mirror
    );

    let peripherals = Peripherals::take()?;
    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    // 1. Hardware display (SPI3 + CS-as-LATCH + 40 kHz EN PWM + 200 µs Core 1 refresh)
    let mut matrix_display = MatrixDisplay::new(
        peripherals.spi3,
        peripherals.pins.gpio18,
        peripherals.pins.gpio23,
        peripherals.pins.gpio22,
        peripherals.pins.gpio21,
        peripherals.ledc.timer0,
        peripherals.ledc.channel0,
        parse_rotation(cfg.rotation_deg),
    )?;
    matrix_display.set_brightness(BrightnessMode::Full)?;

    // 2. Physical button on GPIO 32 (active-LOW with internal pull-up)
    let gpio_button = PinDriver::input(peripherals.pins.gpio32, Pull::Up)?;

    // 3. Optional USB UART0 bridge for live macOS egui simulator mirroring & remote button control
    let serial_rx = if cfg.serial_mirror {
        Some(serial_bridge::spawn_command_reader())
    } else {
        None
    };

    // 4. Spawn network + HTTPS 15-minute polling thread (Core 0)
    let (net_tx, net_rx) = mpsc::channel::<NetUpdate>();
    let (fetch_req_tx, fetch_req_rx) = mpsc::channel::<()>();

    let wifi_configured = !cfg.wifi_ssid.trim().is_empty() && cfg.wifi_ssid != "YOUR_WIFI_SSID";
    if wifi_configured {
        let modem = peripherals.modem;
        let poll_secs = cfg.poll_seconds.clamp(60, 86_400);
        let ssid = cfg.wifi_ssid;
        let psk = cfg.wifi_psk;
        let url = cfg.api_url;
        let key = cfg.api_key;

        std::thread::Builder::new()
            .name("net-poller".into())
            .stack_size(12 * 1024)
            .spawn(move || {
                let mut wifi = match net::connect_wifi(modem, sysloop, nvs, ssid, psk) {
                    Ok(w) => w,
                    Err(e) => {
                        warn!("Initial Wi-Fi connection failed: {e:?}");
                        let _ = net_tx.send(NetUpdate::Failed);
                        return;
                    }
                };

                let mut etag: Option<String> = None;
                let mut backoff_secs: u64 = 10;

                loop {
                    let wait_secs = match net::ensure_wifi_connected(&mut wifi)
                        .and_then(|_| net::fetch_stats(url, key, etag.as_deref()))
                    {
                        Ok(FetchOutcome::Updated { stats, etag: next }) => {
                            info!(
                                "Fetched autonio.ch stats: {} active, {} views today, {} users",
                                stats.listings.active,
                                stats.activity.listing_views_today,
                                stats.users.total
                            );
                            etag = next;
                            backoff_secs = 10;
                            let _ = net_tx.send(NetUpdate::Stats(stats));
                            poll_secs
                        }
                        Ok(FetchOutcome::NotModified) => {
                            info!("HTTP 304 Not Modified");
                            backoff_secs = 10;
                            let _ = net_tx.send(NetUpdate::NotModified);
                            poll_secs
                        }
                        Err(e) => {
                            warn!("API fetch failed (retry in {backoff_secs}s): {e:?}");
                            let _ = net_tx.send(NetUpdate::Failed);
                            let retry = backoff_secs;
                            backoff_secs = (backoff_secs * 2).min(poll_secs);
                            retry
                        }
                    };

                    // Sleep until next poll interval OR an immediate FetchNow signal (e.g. button long-press)
                    let _ = fetch_req_rx.recv_timeout(Duration::from_secs(wait_secs));
                }
            })?;
    } else {
        warn!("No Wi-Fi credentials in firmware/cfg.toml — running in offline demo mode with sample stats.");
    }

    // 5. Main animation + button loop (~50 Hz tick)
    let mut app = MatrixApp::new();
    if !wifi_configured {
        app.apply_stats(MarketplaceStats::sample_rich());
    }

    let mut button_fsm = ButtonStateMachine::default();
    let started_at = Instant::now();
    let mut last_tick = started_at;
    let mut last_fb = Framebuffer::new();
    let mut last_brightness = app.brightness();
    let mut first_emit = true;

    loop {
        // Apply any completed network fetches
        while let Ok(update) = net_rx.try_recv() {
            match update {
                NetUpdate::Stats(stats) => app.apply_stats(stats),
                NetUpdate::NotModified => app.record_fetch_not_modified(),
                NetUpdate::Failed => app.record_fetch_failure(),
            }
        }

        // Poll physical GPIO 32 button (active-LOW)
        let now_ms = started_at.elapsed().as_millis() as u64;
        let pressed = gpio_button.is_low();
        if let Some(ev) = button_fsm.update(pressed, now_ms) {
            info!("GPIO 32 button gesture: {ev:?}");
            if let Some(AppCommand::FetchNow) = app.handle_button_event(ev) {
                let _ = fetch_req_tx.send(());
            }
        }

        // Process remote commands sent from the macOS egui simulator over USB serial
        if let Some(rx) = &serial_rx {
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    SerialCommand::Button(ev) => {
                        info!("USB simulator button gesture: {ev:?}");
                        if let Some(AppCommand::FetchNow) = app.handle_button_event(ev) {
                            let _ = fetch_req_tx.send(());
                        }
                    }
                    SerialCommand::App(AppCommand::FetchNow) => {
                        info!("USB simulator requested immediate API fetch");
                        let _ = fetch_req_tx.send(());
                    }
                    SerialCommand::Ping => {
                        println!("MATRIX_PONG");
                        first_emit = true; // Re-send current frame immediately on simulator connect
                    }
                }
            }
        }

        // Advance MatrixApp and push updated frames to SPI bit-planes & optional USB mirror
        let now = Instant::now();
        let dt_ms = now.duration_since(last_tick).as_millis().min(200) as u32;
        last_tick = now;

        let brightness = app.brightness();
        if brightness != last_brightness {
            let _ = matrix_display.set_brightness(brightness);
            last_brightness = brightness;
            first_emit = true;
        }

        let fb = app.tick(dt_ms);
        if first_emit || *fb != last_fb {
            matrix_display.present(fb);
            if cfg.serial_mirror {
                serial_bridge::emit_frame(fb, brightness);
            }
            last_fb = fb.clone();
            first_emit = false;
        }

        std::thread::sleep(Duration::from_millis(20));
    }
}
