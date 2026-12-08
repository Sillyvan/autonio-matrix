use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use matrix_engine::{ButtonEvent, Framebuffer, TOTAL_PIXELS};

pub const BAUD_RATE: u32 = 115_200;

#[derive(Debug)]
pub enum SerialIncoming {
    Frame {
        en_duty: u8,
        framebuffer: Framebuffer,
    },
    Log(String),
    Disconnected(String),
}

pub struct EspSerialLink {
    port_name: String,
    tx_cmd: Sender<String>,
    rx_in: Receiver<SerialIncoming>,
}

impl EspSerialLink {
    pub fn list_ports() -> Vec<String> {
        let mut ports: Vec<String> = serialport::available_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.port_name)
            .filter(|name| {
                // Prefer callout ports on macOS (/dev/cu.*) over /dev/tty.*
                !name.starts_with("/dev/tty.")
            })
            .collect();
        ports.sort();
        // Bubble likely ESP32 USB-UART ports to the top (prefer macOS built-in usbserial)
        ports.sort_by_key(|name| {
            if name.contains("usbserial") {
                0
            } else if name.contains("usbmodem") {
                1
            } else if name.contains("SLAB") {
                2
            } else {
                3
            }
        });
        ports
    }

    pub fn connect(port_name: &str) -> Result<Self, String> {
        let port = serialport::new(port_name, BAUD_RATE)
            .timeout(Duration::from_millis(80))
            .open()
            .map_err(|e| format!("Failed to open {port_name}: {e}"))?;

        let mut writer = port
            .try_clone()
            .map_err(|e| format!("Failed to clone serial port handle: {e}"))?;

        let (tx_in, rx_in) = mpsc::channel();
        let (tx_cmd, rx_cmd) = mpsc::channel::<String>();

        // Writer thread (Simulator -> ESP32)
        std::thread::spawn(move || {
            while let Ok(line) = rx_cmd.recv() {
                if writer.write_all(line.as_bytes()).is_err() || writer.flush().is_err() {
                    break;
                }
            }
        });

        // Reader thread (ESP32 -> Simulator)
        // Use raw bytes (`read_until`) + `from_utf8_lossy` because the ESP32 ROM
        // bootloader emits a few bytes at 74880 baud on connect before switching to 115200.
        let tx_in_reader = tx_in.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(port);
            let mut raw = Vec::with_capacity(600);
            loop {
                raw.clear();
                match reader.read_until(b'\n', &mut raw) {
                    Ok(0) => {
                        let _ = tx_in_reader
                            .send(SerialIncoming::Disconnected("Serial port closed".into()));
                        break;
                    }
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&raw);
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if let Some((en_duty, fb)) = parse_matrix_frame(trimmed) {
                            let _ = tx_in_reader.send(SerialIncoming::Frame {
                                en_duty,
                                framebuffer: fb,
                            });
                        } else {
                            let _ = tx_in_reader.send(SerialIncoming::Log(trimmed.to_string()));
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
                    Err(e) => {
                        let _ = tx_in_reader
                            .send(SerialIncoming::Disconnected(format!("Serial read error: {e}")));
                        break;
                    }
                }
            }
        });

        let link = Self {
            port_name: port_name.to_string(),
            tx_cmd,
            rx_in,
        };
        link.send_raw("PING\n");
        // Opening the port on CP2102 resets the ESP32; send a second PING after boot finishes.
        let tx_ping = link.tx_cmd.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            let _ = tx_ping.send("PING\n".to_string());
        });
        Ok(link)
    }

    pub fn port_name(&self) -> &str {
        &self.port_name
    }

    pub fn try_recv(&self) -> Option<SerialIncoming> {
        self.rx_in.try_recv().ok()
    }

    pub fn send_button(&self, ev: ButtonEvent) {
        let cmd = match ev {
            ButtonEvent::SinglePress => "BTN:SINGLE\n",
            ButtonEvent::DoublePress => "BTN:DOUBLE\n",
            ButtonEvent::LongPress => "BTN:LONG\n",
        };
        self.send_raw(cmd);
    }

    pub fn send_fetch_now(&self) {
        self.send_raw("FETCH\n");
    }

    fn send_raw(&self, line: &str) {
        let _ = self.tx_cmd.send(line.to_string());
    }
}

fn parse_matrix_frame(line: &str) -> Option<(u8, Framebuffer)> {
    let rest = line.strip_prefix("MATRIX_FRAME:")?;
    let (duty_str, hex_str) = rest.split_once(':')?;
    let en_duty: u8 = duty_str.parse().ok()?;
    let bytes = hex_str.as_bytes();
    if bytes.len() != TOTAL_PIXELS * 2 {
        return None;
    }

    let mut fb = Framebuffer::new();
    for i in 0..TOTAL_PIXELS {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        fb.pixels_mut()[i] = (hi << 4) | lo;
    }
    Some((en_duty, fb))
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
