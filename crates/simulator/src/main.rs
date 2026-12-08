mod http;
mod serial;

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui;
use matrix_engine::{
    compile_planes, reconstruct_logical, AppCommand, BrightnessMode, ButtonStateMachine,
    Framebuffer, MarketplaceStats, MatrixApp, Rotation, TestPattern, COLS, ROWS,
};

use crate::http::FetchOutcome;
use crate::serial::{EspSerialLink, SerialIncoming};

const DEFAULT_API_URL: &str = "https://autonio.ch/api/stats";
const DEFAULT_POLL_SECONDS: u64 = 900;

fn main() -> eframe::Result {
    let _ = dotenvy::dotenv();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 740.0])
            .with_min_inner_size([860.0, 620.0])
            .with_title("autonio-matrix — IKEA OBEGRÄNSAD Simulator"),
        ..Default::default()
    };

    eframe::run_native(
        "autonio-matrix Simulator",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(SimulatorApp::new()))
        }),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceMode {
    /// Runs `matrix-engine` locally on macOS (instant iteration without flashing).
    LocalSim,
    /// Mirrors live frames & logs from the real ESP32 connected over USB serial.
    Esp32Usb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    /// Displays the exact reconstructed 64-level SPI bit-plane output * EN PWM duty.
    HardwareBitPlanes,
    /// Displays the raw logical 8-bit perceptual framebuffer before gamma/bit-planes.
    LogicalFramebuffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightTab {
    LiveApi,
    Esp32Usb,
    MockJson,
    Diagnostics,
}

struct SimulatorApp {
    source_mode: SourceMode,
    app: MatrixApp,
    button_fsm: ButtonStateMachine,
    rotation: Rotation,
    view_mode: ViewMode,
    right_tab: RightTab,

    // ESP32 USB mirror state
    available_ports: Vec<String>,
    selected_port: String,
    serial_link: Option<EspSerialLink>,
    esp_fb: Framebuffer,
    esp_en_duty: u8,
    esp_frames_received: u64,
    esp_status: String,

    // Timing
    started_at: Instant,
    last_frame: Instant,
    poll_interval_secs: u64,
    auto_poll: bool,
    last_poll_at: Option<Instant>,

    // Live API configuration (Local Simulation mode)
    api_url: String,
    api_key: String,
    show_api_key: bool,
    etag: Option<String>,
    simulate_offline: bool,
    in_flight: Option<Receiver<FetchOutcome>>,
    last_status: String,

    // Mock JSON editor
    json_editor: String,
    json_error: Option<String>,

    // Event log
    logs: VecDeque<String>,
}

impl SimulatorApp {
    fn new() -> Self {
        let api_url = std::env::var("AUTONIO_API_URL").unwrap_or_else(|_| DEFAULT_API_URL.into());
        let api_key = std::env::var("AUTONIO_API_KEY").unwrap_or_default();
        let poll_interval_secs = std::env::var("AUTONIO_POLL_SECONDS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .map(|s| s.clamp(15, 86_400))
            .unwrap_or(DEFAULT_POLL_SECONDS);

        let available_ports = EspSerialLink::list_ports();
        let selected_port = available_ports
            .first()
            .cloned()
            .unwrap_or_else(|| "/dev/cu.usbserial-0001".into());

        let sample = MarketplaceStats::sample_rich();
        let json_editor = serde_json::to_string_pretty(&sample).unwrap_or_default();

        let mut app = MatrixApp::new();
        app.apply_stats(sample);

        let now = Instant::now();
        let mut sim = Self {
            source_mode: SourceMode::LocalSim,
            app,
            button_fsm: ButtonStateMachine::default(),
            rotation: Rotation::Deg0,
            view_mode: ViewMode::HardwareBitPlanes,
            right_tab: RightTab::LiveApi,
            available_ports,
            selected_port,
            serial_link: None,
            esp_fb: Framebuffer::new(),
            esp_en_duty: 255,
            esp_frames_received: 0,
            esp_status: "Not connected (click Connect to mirror live ESP32 over USB)".into(),
            started_at: now,
            last_frame: now,
            poll_interval_secs,
            auto_poll: !api_key.trim().is_empty(),
            last_poll_at: None,
            api_url,
            api_key,
            show_api_key: false,
            etag: None,
            simulate_offline: false,
            in_flight: None,
            last_status: "Loaded local sample fixture (ready to fetch live API)".into(),
            json_editor,
            json_error: None,
            logs: VecDeque::with_capacity(120),
        };
        sim.push_log("Simulator started in Local Simulation mode.");
        if !sim.api_key.trim().is_empty() {
            sim.push_log("Detected AUTONIO_API_KEY from environment/.env.");
        }
        sim
    }

    fn elapsed_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    fn push_log(&mut self, msg: impl Into<String>) {
        let secs = self.started_at.elapsed().as_secs();
        let mins = secs / 60;
        let rem = secs % 60;
        self.logs
            .push_front(format!("[{mins:02}:{rem:02}] {}", msg.into()));
        while self.logs.len() > 120 {
            self.logs.pop_back();
        }
    }

    fn connect_esp32(&mut self) {
        let port = self.selected_port.trim().to_string();
        if port.is_empty() {
            self.esp_status = "Please select or enter a serial port.".into();
            return;
        }
        match EspSerialLink::connect(&port) {
            Ok(link) => {
                self.esp_status = format!("Connected to {port} @ {} baud", serial::BAUD_RATE);
                self.push_log(format!("Connected to ESP32 on {port}"));
                self.serial_link = Some(link);
                self.source_mode = SourceMode::Esp32Usb;
            }
            Err(err) => {
                self.esp_status = err.clone();
                self.push_log(err);
            }
        }
    }

    fn disconnect_esp32(&mut self) {
        if let Some(link) = self.serial_link.take() {
            self.esp_status = format!("Disconnected from {}", link.port_name());
            self.push_log(format!("Disconnected from {}", link.port_name()));
        }
    }

    fn poll_serial(&mut self) {
        let mut disconnect_reason: Option<String> = None;
        let mut incoming_logs = Vec::new();

        if let Some(link) = &self.serial_link {
            while let Some(msg) = link.try_recv() {
                match msg {
                    SerialIncoming::Frame {
                        en_duty,
                        framebuffer,
                    } => {
                        self.esp_en_duty = en_duty;
                        self.esp_fb = framebuffer;
                        self.esp_frames_received += 1;
                    }
                    SerialIncoming::Log(line) => {
                        incoming_logs.push(format!("[ESP32] {line}"));
                    }
                    SerialIncoming::Disconnected(reason) => {
                        disconnect_reason = Some(reason);
                        break;
                    }
                }
            }
        }

        for line in incoming_logs {
            self.push_log(line);
        }

        if let Some(reason) = disconnect_reason {
            self.serial_link = None;
            self.esp_status = reason.clone();
            self.push_log(reason);
        }
    }

    fn trigger_fetch(&mut self) {
        if self.source_mode == SourceMode::Esp32Usb {
            if let Some(link) = &self.serial_link {
                link.send_fetch_now();
                self.push_log("Sent FETCH command to ESP32 over USB.");
            }
            return;
        }

        if self.in_flight.is_some() {
            return;
        }
        self.last_poll_at = Some(Instant::now());

        if self.simulate_offline {
            self.app.record_fetch_failure();
            self.last_status = "Simulated offline / API failure (stale indicator active)".into();
            self.push_log("Fetch failed (simulated offline fault injection).");
            return;
        }

        let url = self.api_url.clone();
        let key = self.api_key.clone();
        let etag = self.etag.clone();
        let (tx, rx) = mpsc::channel();
        self.in_flight = Some(rx);
        self.last_status = format!("Fetching {url}...");
        self.push_log(format!("GET {url}"));

        std::thread::spawn(move || {
            let outcome = http::fetch_stats(&url, &key, etag.as_deref());
            let _ = tx.send(outcome);
        });
    }

    fn poll_network(&mut self) {
        if let Some(rx) = &self.in_flight {
            if let Ok(outcome) = rx.try_recv() {
                self.in_flight = None;
                match outcome {
                    FetchOutcome::Updated {
                        stats,
                        raw_json,
                        etag,
                        status,
                    } => {
                        self.etag = etag;
                        if let Ok(pretty) = serde_json::to_string_pretty(&stats) {
                            self.json_editor = pretty;
                        } else {
                            self.json_editor = raw_json;
                        }
                        self.json_error = None;
                        self.last_status = format!(
                            "HTTP {status} OK — {} active listings (generated {})",
                            stats.listings.active, stats.generated_at
                        );
                        self.push_log(format!(
                            "Fetched OK ({status}): {} active, {} views today",
                            stats.listings.active, stats.activity.listing_views_today
                        ));
                        self.app.apply_stats(stats);
                    }
                    FetchOutcome::NotModified { status } => {
                        self.app.record_fetch_not_modified();
                        self.last_status = format!("HTTP {status} Not Modified (ETag matched)");
                        self.push_log("HTTP 304 Not Modified — kept existing slides seamlessly.");
                    }
                    FetchOutcome::Error(err) => {
                        self.app.record_fetch_failure();
                        self.last_status = format!("Fetch failed: {err}");
                        self.push_log(format!("Fetch error: {err}"));
                    }
                }
            }
        }

        if self.source_mode == SourceMode::LocalSim && self.auto_poll && self.in_flight.is_none() {
            let due = match self.last_poll_at {
                None => true,
                Some(t) => t.elapsed() >= Duration::from_secs(self.poll_interval_secs),
            };
            if due {
                self.trigger_fetch();
            }
        }
    }

    fn apply_editor_json(&mut self) {
        match MarketplaceStats::from_json_str(&self.json_editor) {
            Ok(stats) => {
                self.json_error = None;
                self.last_status = format!(
                    "Applied local JSON ({} active listings)",
                    stats.listings.active
                );
                self.push_log("Applied local JSON payload to MatrixApp.");
                self.app.apply_stats(stats);
            }
            Err(e) => {
                self.json_error = Some(e.to_string());
                self.push_log(format!("JSON parse error: {e}"));
            }
        }
    }

    fn load_preset(&mut self, name: &str, stats: MarketplaceStats) {
        self.json_editor = serde_json::to_string_pretty(&stats).unwrap_or_default();
        self.json_error = None;
        self.app.apply_stats(stats);
        self.last_status = format!("Loaded preset: {name}");
        self.push_log(format!("Loaded preset '{name}'."));
    }

    fn draw_matrix_canvas(&self, ui: &mut egui::Ui, size: f32) {
        let (rect, _response) =
            ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
        let painter = ui.painter_at(rect);

        // Outer matte-black IKEA OBEGRÄNSAD frame
        painter.rect_filled(rect, 10.0, egui::Color32::from_rgb(13, 13, 16));
        painter.rect_stroke(
            rect,
            10.0,
            egui::Stroke::new(
                1.5,
                if self.source_mode == SourceMode::Esp32Usb && self.serial_link.is_some() {
                    egui::Color32::from_rgb(56, 189, 248)
                } else {
                    egui::Color32::from_rgb(42, 44, 52)
                },
            ),
            egui::StrokeKind::Inside,
        );

        let inner_rect = rect.shrink(14.0);
        let cell = inner_rect.width() / COLS as f32;
        let pad = (cell * 0.11).max(1.5);

        let (fb, duty_fraction) = match self.source_mode {
            SourceMode::LocalSim => (self.app.framebuffer(), self.app.brightness().duty_fraction()),
            SourceMode::Esp32Usb => (&self.esp_fb, self.esp_en_duty as f32 / 255.0),
        };

        let (pixels, en_scale) = match self.view_mode {
            ViewMode::HardwareBitPlanes => {
                let planes = compile_planes(fb, self.rotation);
                let reconstructed = reconstruct_logical(&planes, self.rotation);
                (reconstructed, duty_fraction)
            }
            ViewMode::LogicalFramebuffer => (*fb.pixels(), 1.0),
        };

        for y in 0..ROWS {
            for x in 0..COLS {
                let raw = pixels[y * COLS + x] as f32 * en_scale;
                let cell_rect = egui::Rect::from_min_size(
                    egui::pos2(
                        inner_rect.left() + x as f32 * cell + pad,
                        inner_rect.top() + y as f32 * cell + pad,
                    ),
                    egui::vec2(cell - pad * 2.0, cell - pad * 2.0),
                );

                painter.rect_filled(cell_rect, 2.0, egui::Color32::from_rgb(24, 24, 29));

                if raw > 1.5 {
                    let norm = (raw / 255.0).clamp(0.0, 1.0);
                    let lum = match self.view_mode {
                        ViewMode::HardwareBitPlanes => norm.powf(0.45),
                        ViewMode::LogicalFramebuffer => norm.powf(0.75),
                    };

                    let glow_rect = cell_rect.expand(cell * 0.14);
                    let halo_alpha = (95.0 * lum) as u8;
                    painter.rect_filled(
                        glow_rect,
                        4.0,
                        egui::Color32::from_rgba_unmultiplied(255, 244, 214, halo_alpha),
                    );

                    let r = (28.0 + 227.0 * lum) as u8;
                    let g = (28.0 + 220.0 * lum) as u8;
                    let b = (32.0 + 204.0 * lum) as u8;
                    painter.rect_filled(cell_rect, 2.0, egui::Color32::from_rgb(r, g, b));
                }
            }
        }
    }
}

impl eframe::App for SimulatorApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_millis(16));

        let now = Instant::now();
        let dt_ms = now.duration_since(self.last_frame).as_millis().min(100) as u32;
        self.last_frame = now;

        self.poll_serial();
        self.poll_network();
        if self.source_mode == SourceMode::LocalSim {
            self.app.tick(dt_ms);
        }

        let space_pressed =
            !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_down(egui::Key::Space));
        let mut ui_button_pressed = false;

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("autonio-matrix");
                ui.separator();
                ui.selectable_value(
                    &mut self.source_mode,
                    SourceMode::LocalSim,
                    "Local Simulation",
                );
                if ui
                    .selectable_value(
                        &mut self.source_mode,
                        SourceMode::Esp32Usb,
                        "Live ESP32 (USB)",
                    )
                    .clicked()
                {
                    self.right_tab = RightTab::Esp32Usb;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let badge = match self.source_mode {
                        SourceMode::Esp32Usb => {
                            if let Some(link) = &self.serial_link {
                                egui::RichText::new(format!(
                                    "ESP32 LIVE ({} frames · {})",
                                    self.esp_frames_received,
                                    link.port_name()
                                ))
                                .color(egui::Color32::from_rgb(56, 189, 248))
                            } else {
                                egui::RichText::new("ESP32 DISCONNECTED")
                                    .color(egui::Color32::from_rgb(251, 191, 36))
                            }
                        }
                        SourceMode::LocalSim => {
                            if self.app.is_stale() {
                                egui::RichText::new(format!(
                                    "STALE ({} fails)",
                                    self.app.consecutive_failures()
                                ))
                                .color(egui::Color32::from_rgb(248, 113, 113))
                            } else if self.in_flight.is_some() {
                                egui::RichText::new("FETCHING...")
                                    .color(egui::Color32::from_rgb(96, 165, 250))
                            } else {
                                egui::RichText::new("LOCAL SIM")
                                    .color(egui::Color32::from_rgb(74, 222, 128))
                            }
                        }
                    };
                    ui.label(badge);
                });
            });
            ui.add_space(6.0);

            ui.columns(2, |cols| {
                // === LEFT COLUMN: LED MATRIX + PHYSICAL BUTTON ===
                cols[0].vertical_centered(|ui| {
                    let avail = ui.available_width().min(440.0).max(280.0);
                    self.draw_matrix_canvas(ui, avail);
                });

                cols[0].add_space(10.0);

                egui::Frame::group(cols[0].style()).show(&mut cols[0], |ui| {
                    ui.horizontal(|ui| {
                        let btn = ui.add_sized(
                            [205.0, 38.0],
                            egui::Button::new(if self.button_fsm.is_pressed() {
                                "● GPIO 32 PRESSED"
                            } else if self.source_mode == SourceMode::Esp32Usb {
                                "○ Send Button to ESP32 (Space)"
                            } else {
                                "○ Press / Hold Button (Space)"
                            }),
                        );
                        ui_button_pressed = btn.is_pointer_button_down_on();

                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new(
                                    "1× tap: Next slide   •   2× tap: Brightness   •   Hold 1.5s: Fetch",
                                )
                                .small()
                                .color(egui::Color32::from_gray(175)),
                            );
                            let prog = self
                                .button_fsm
                                .hold_progress(self.elapsed_ms())
                                .unwrap_or(0.0);
                            ui.add(
                                egui::ProgressBar::new(prog)
                                    .desired_height(6.0)
                                    .show_percentage(),
                            );
                        });
                    });
                });

                cols[0].add_space(8.0);

                egui::Frame::group(cols[0].style()).show(&mut cols[0], |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("View:");
                        ui.selectable_value(
                            &mut self.view_mode,
                            ViewMode::HardwareBitPlanes,
                            "SPI Bit-Planes + EN PWM",
                        );
                        ui.selectable_value(
                            &mut self.view_mode,
                            ViewMode::LogicalFramebuffer,
                            "Raw Framebuffer",
                        );
                        ui.separator();
                        if ui
                            .button(format!("Rotate: {}°", self.rotation.degrees()))
                            .clicked()
                        {
                            self.rotation = self.rotation.next();
                        }
                    });

                    if self.source_mode == SourceMode::LocalSim {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("EN PWM:");
                            for mode in [
                                BrightnessMode::Full,
                                BrightnessMode::Medium,
                                BrightnessMode::Night,
                                BrightnessMode::Off,
                            ] {
                                let selected = self.app.brightness() == mode;
                                if ui.selectable_label(selected, mode.label()).clicked() {
                                    self.app.set_brightness(mode);
                                }
                            }
                        });

                        ui.horizontal_wrapped(|ui| {
                            if ui.button("◀ Prev").clicked() {
                                self.app.prev_slide();
                            }
                            let paused = self.app.is_paused();
                            if ui
                                .button(if paused { "▶ Resume" } else { "⏸ Pause" })
                                .clicked()
                            {
                                self.app.set_paused(!paused);
                            }
                            if ui.button("Next ▶").clicked() {
                                self.app.next_slide();
                            }
                            ui.separator();
                            let test_active = self.app.test_pattern().is_some();
                            if ui
                                .selectable_label(
                                    test_active,
                                    match self.app.test_pattern() {
                                        Some(p) => format!("Test: {}", p.label()),
                                        None => "Self-Test".to_string(),
                                    },
                                )
                                .clicked()
                            {
                                let next = match self.app.test_pattern() {
                                    None => Some(TestPattern::WalkingPixel),
                                    Some(TestPattern::GrayscaleGradient) => None,
                                    Some(p) => Some(p.next()),
                                };
                                self.app.set_test_pattern(next);
                            }
                        });
                    } else {
                        ui.label(
                            egui::RichText::new(format!(
                                "Mirroring live ESP32 output · EN PWM duty: {} / 255 ({:.0}%)",
                                self.esp_en_duty,
                                (self.esp_en_duty as f32 / 255.0) * 100.0
                            ))
                            .small()
                            .color(egui::Color32::from_gray(180)),
                        );
                    }
                });

                // === RIGHT COLUMN: WORKBENCH ===
                cols[1].horizontal(|ui| {
                    ui.selectable_value(&mut self.right_tab, RightTab::LiveApi, "Live API");
                    ui.selectable_value(&mut self.right_tab, RightTab::Esp32Usb, "ESP32 USB");
                    ui.selectable_value(&mut self.right_tab, RightTab::MockJson, "Mock JSON");
                    ui.selectable_value(
                        &mut self.right_tab,
                        RightTab::Diagnostics,
                        "Slides & Log",
                    );
                });
                cols[1].separator();

                match self.right_tab {
                    RightTab::LiveApi => self.render_live_api_tab(&mut cols[1]),
                    RightTab::Esp32Usb => self.render_esp32_usb_tab(&mut cols[1]),
                    RightTab::MockJson => self.render_mock_json_tab(&mut cols[1]),
                    RightTab::Diagnostics => self.render_diagnostics_tab(&mut cols[1]),
                }
            });
        });

        let raw_pressed = ui_button_pressed || space_pressed;
        if let Some(ev) = self.button_fsm.update(raw_pressed, self.elapsed_ms()) {
            match self.source_mode {
                SourceMode::LocalSim => {
                    self.push_log(format!("Local button gesture: {ev:?}"));
                    if let Some(AppCommand::FetchNow) = self.app.handle_button_event(ev) {
                        self.push_log("Long press -> FetchNow triggered");
                        self.trigger_fetch();
                    }
                }
                SourceMode::Esp32Usb => {
                    if let Some(link) = &self.serial_link {
                        link.send_button(ev);
                        self.push_log(format!("Sent {ev:?} to ESP32 over USB"));
                    } else {
                        self.push_log(format!(
                            "Button {ev:?} ignored (ESP32 USB not connected)"
                        ));
                    }
                }
            }
        }
    }
}

impl SimulatorApp {
    fn render_esp32_usb_tab(&mut self, ui: &mut egui::Ui) {
        ui.label("Connect directly to your real ESP32 over USB to mirror its live 16×16 output and send button events without soldering the LED panel yet.");
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.label("Serial Port:");
            egui::ComboBox::from_id_salt("esp_port_combo")
                .selected_text(&self.selected_port)
                .width(240.0)
                .show_ui(ui, |ui| {
                    for port in &self.available_ports {
                        ui.selectable_value(&mut self.selected_port, port.clone(), port);
                    }
                });
            if ui.button("↻ Refresh").clicked() {
                self.available_ports = EspSerialLink::list_ports();
                if let Some(first) = self.available_ports.first() {
                    if !self.available_ports.contains(&self.selected_port) {
                        self.selected_port = first.clone();
                    }
                }
            }
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if self.serial_link.is_some() {
                if ui.button("⏹ Disconnect").clicked() {
                    self.disconnect_esp32();
                }
                if ui.button("🔄 Trigger ESP32 Fetch").clicked() {
                    self.trigger_fetch();
                }
            } else if ui.button("🔌 Connect to ESP32").clicked() {
                self.connect_esp32();
            }
        });

        ui.add_space(6.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(egui::RichText::new("USB Link Status").strong());
            ui.label(&self.esp_status);
            ui.label(
                egui::RichText::new(format!(
                    "Frames mirrored: {} · Note: Disconnect before flashing with espflash.",
                    self.esp_frames_received
                ))
                .small()
                .color(egui::Color32::from_gray(165)),
            );
        });

        ui.add_space(8.0);
        ui.label(egui::RichText::new("Live ESP32 Serial & Event Log").strong());
        egui::ScrollArea::vertical()
            .id_salt("esp_log_scroll")
            .max_height(320.0)
            .show(ui, |ui| {
                for line in &self.logs {
                    ui.label(egui::RichText::new(line).monospace().small());
                }
            });
    }

    fn render_live_api_tab(&mut self, ui: &mut egui::Ui) {
        ui.label("Endpoint URL:");
        ui.add(
            egui::TextEdit::singleline(&mut self.api_url)
                .desired_width(f32::INFINITY)
                .hint_text("https://autonio.ch/api/stats"),
        );

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Bearer API Key:");
            ui.checkbox(&mut self.show_api_key, "Show");
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.api_key)
                .password(!self.show_api_key)
                .desired_width(f32::INFINITY)
                .hint_text("Paste key or set AUTONIO_API_KEY in .env"),
        );

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let fetching = self.in_flight.is_some();
            if ui
                .add_enabled(!fetching, egui::Button::new("🔄 Fetch Now"))
                .clicked()
            {
                self.trigger_fetch();
            }
            ui.checkbox(&mut self.auto_poll, "Auto-poll");
            ui.label("every");
            ui.add(
                egui::DragValue::new(&mut self.poll_interval_secs)
                    .range(15..=86_400)
                    .suffix(" s"),
            );
        });

        if self.auto_poll {
            if let Some(last) = self.last_poll_at {
                let rem = self
                    .poll_interval_secs
                    .saturating_sub(last.elapsed().as_secs());
                ui.label(
                    egui::RichText::new(format!(
                        "Next scheduled poll in {}m {:02}s",
                        rem / 60,
                        rem % 60
                    ))
                    .small()
                    .color(egui::Color32::from_gray(165)),
                );
            }
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.simulate_offline, "Simulate Offline / API Failure");
            if ui.button("Clear Data (Boot State)").clicked() {
                self.app = MatrixApp::new();
                self.etag = None;
                self.last_status = "Reset to boot/offline waiting animation".into();
                self.push_log("Cleared stats -> testing offline boot animation.");
            }
        });

        ui.add_space(6.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(egui::RichText::new("Status").strong());
            ui.label(&self.last_status);
            if let Some(tag) = &self.etag {
                ui.label(
                    egui::RichText::new(format!("ETag: {tag}"))
                        .small()
                        .monospace()
                        .color(egui::Color32::from_gray(160)),
                );
            }
        });

        ui.add_space(10.0);
        self.render_slide_jump_list(ui);
    }

    fn render_mock_json_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Presets:");
            if ui.button("Rich Marketplace").clicked() {
                self.load_preset("Rich Marketplace", MarketplaceStats::sample_rich());
            }
            if ui.button("Empty / Nulls").clicked() {
                self.load_preset("Empty / Nulls", MarketplaceStats::sample_empty());
            }
            if ui.button("Huge (CHF 1.4B)").clicked() {
                self.load_preset("Huge (CHF 1.4B)", MarketplaceStats::sample_huge());
            }
            if ui.button("Apply JSON").clicked() {
                self.apply_editor_json();
            }
        });

        if let Some(err) = &self.json_error {
            ui.colored_label(egui::Color32::from_rgb(248, 113, 113), err);
        }

        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 8.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.json_editor)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(26),
                );
            });
    }

    fn render_diagnostics_tab(&mut self, ui: &mut egui::Ui) {
        if let Some(stats) = self.app.stats() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(egui::RichText::new("Parsed MarketplaceStats").strong());
                egui::Grid::new("stats_grid")
                    .num_columns(2)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Active listings:");
                        ui.label(format!(
                            "{} (+{} in 24h)",
                            stats.listings.active, stats.listings.new_last_24h
                        ));
                        ui.end_row();

                        ui.label("Views today:");
                        ui.label(format!("{}", stats.activity.listing_views_today));
                        ui.end_row();

                        ui.label("Users:");
                        ui.label(format!(
                            "{} (+{} in 7d)",
                            stats.users.total, stats.users.new_last_7_days
                        ));
                        ui.end_row();

                        ui.label("Activity (24h / alerts):");
                        ui.label(format!(
                            "{} msgs · {} convs · {} favs · {} saved",
                            stats.activity.messages_last_24h,
                            stats.activity.conversations_last_24h,
                            stats.activity.favorites_last_24h,
                            stats.activity.active_saved_searches
                        ));
                        ui.end_row();
                    });
            });
            ui.add_space(8.0);
        }

        self.render_slide_jump_list(ui);
        ui.add_space(8.0);

        ui.label(egui::RichText::new("Event Log").strong());
        egui::ScrollArea::vertical()
            .id_salt("event_log_scroll")
            .max_height(180.0)
            .show(ui, |ui| {
                for line in &self.logs {
                    ui.label(egui::RichText::new(line).monospace().small());
                }
            });
    }

    fn render_slide_jump_list(&mut self, ui: &mut egui::Ui) {
        let slides = self.app.slide_infos();
        let active_idx = self.app.current_slide_index();
        ui.label(egui::RichText::new(format!("Slides ({})", slides.len())).strong());
        egui::ScrollArea::vertical()
            .id_salt("slides_scroll")
            .max_height(180.0)
            .show(ui, |ui| {
                for (i, s) in slides.iter().enumerate() {
                    let selected = self.app.test_pattern().is_none() && i == active_idx;
                    let text = format!(
                        "{}. {}  ({:.1}s)",
                        i + 1,
                        s.title,
                        s.duration_ms as f32 / 1000.0
                    );
                    if ui.selectable_label(selected, text).clicked() {
                        self.app.set_test_pattern(None);
                        self.app.select_slide(i);
                    }
                }
            });
    }
}
