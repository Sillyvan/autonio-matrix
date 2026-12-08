use std::io::{self, BufRead, Write};
use std::sync::mpsc::{self, Receiver};

use matrix_engine::{AppCommand, BrightnessMode, ButtonEvent, Framebuffer, TOTAL_PIXELS};

/// Commands sent from the macOS egui simulator to the ESP32 over USB UART0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialCommand {
    Button(ButtonEvent),
    App(AppCommand),
    Ping,
}

/// Emits a single `MATRIX_FRAME:<en_duty>:<512-hex>` line over USB UART0 so the
/// macOS simulator can render the exact live frames produced by the ESP32.
pub fn emit_frame(fb: &Framebuffer, brightness: BrightnessMode) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex_buf = [0u8; TOTAL_PIXELS * 2];
    for (i, &px) in fb.pixels().iter().enumerate() {
        hex_buf[i * 2] = HEX[(px >> 4) as usize];
        hex_buf[i * 2 + 1] = HEX[(px & 0x0f) as usize];
    }
    let hex_str = core::str::from_utf8(&hex_buf).unwrap_or("");
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "MATRIX_FRAME:{}:{hex_str}", brightness.duty_u8());
    let _ = out.flush();
}

/// Spawns a lightweight background thread reading line-delimited commands from stdin (UART0).
pub fn spawn_command_reader() -> Receiver<SerialCommand> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("serial-rx".into())
        .stack_size(4096)
        .spawn(move || {
            let stdin = io::stdin();
            let mut line = String::new();
            loop {
                line.clear();
                match stdin.lock().read_line(&mut line) {
                    Ok(0) => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    Ok(_) => {
                        if let Some(cmd) = parse_command(line.trim()) {
                            let _ = tx.send(cmd);
                        }
                    }
                    Err(_) => {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            }
        });
    rx
}

fn parse_command(line: &str) -> Option<SerialCommand> {
    match line {
        "BTN:SINGLE" => Some(SerialCommand::Button(ButtonEvent::SinglePress)),
        "BTN:DOUBLE" => Some(SerialCommand::Button(ButtonEvent::DoublePress)),
        "BTN:LONG" => Some(SerialCommand::Button(ButtonEvent::LongPress)),
        "FETCH" => Some(SerialCommand::App(AppCommand::FetchNow)),
        "PING" => Some(SerialCommand::Ping),
        _ => None,
    }
}
