<img src="assets/icon.svg" width="64" height="64" alt="">

# autonio-matrix

autonio-matrix turns an IKEA OBEGRÄNSAD lamp into a 16 × 16 stats display for the autonio.ch car marketplace. An ESP32 polls `https://autonio.ch/api/stats` every 15 minutes. It drives the 256 LEDs with 64 gray levels. A macOS simulator runs the same rendering code, so you can change a screen and see it without flashing the ESP32.

The panel rotates through four screens and shows each one for 5.5 seconds.

| Screen | Icon | Number | Bottom bar |
| --- | --- | --- | --- |
| Active listings | Car | `listings.active` | Share of listings added in the last 24 hours |
| Views today | Eye | `activity.listingViewsToday` | None |
| Users | Person | `users.total` | Share of users who joined in the last 7 days |
| Activity | Heart | Sum of messages, conversations and favorites from the last 24 hours plus active saved searches | Four segments, one per source, lit when the source is above zero |

Numbers fit in four characters, for example `42`, `1.4K`, `25K` or `49M`. Before the first fetch succeeds, the panel shows a pulsing cloud and three loading dots. After a failed fetch, the panel keeps the last good data and blinks the top-right pixel.

![Data path from autonio.ch to the ESP32, the IKEA panel and the macOS simulator](assets/system-overview.svg)

## Hardware and soldering

![Wiring from the ESP32 DevKit to the six pads on IKEA OBEGRÄNSAD Panel 1](assets/wiring-diagram.svg)

### Parts

- ESP32 DevKit with an ESP32-D0WD-V3 chip on a WROOM module and 4 MB flash. WROVER boards work with the same pin map.
- IKEA OBEGRÄNSAD LED lamp.
- 10 kΩ resistor for the EN pull-up.
- 470 µF electrolytic capacitor, rated 10 V or higher, for the 5 V rail.
- Optional 74AHCT125 quad buffer, powered at 5 V, for long signal wires.
- Hookup wire and desoldering braid or a hot air station for U1.

### Prepare the panel PCB

1. Unplug the lamp. Open the back and find Panel 1, the bottom PCB inside the lamp.
2. Remove the stock controller U1 with hot air or desoldering braid. If you can't remove it, cut the traces between U1 and the `CLK`, `DI`, `CLA` and `EN` pads. Left in circuit, U1 drives the same lines as the ESP32.
3. Find the six solder pads on the top edge of Panel 1: `VCC`, `CLA`, `CLK`, `DI`, `EN` and `GND`. Tin each pad.
4. Solder one wire to each pad and run it to the ESP32 pin listed in the pin map below.
5. Solder the 10 kΩ resistor between GPIO 21 and 3V3 on the ESP32 side.
6. Solder the 470 µF capacitor across 5V and GND close to the ESP32. The striped leg goes to GND.
7. Solder one wire from the U1 pin 7 pad to GPIO 32. The other leg of the onboard button already connects to GND on the PCB, so one wire is enough. Count from the pin 1 marker of the U1 footprint. [ph1p issue #79](https://github.com/ph1p/ikea-led-obegraensad/issues/79) documents this mod. This step assumes U1 is off the board.

### Pin map

| Panel pad | Signal | ESP32 pin | Firmware name | Notes |
| --- | --- | --- | --- | --- |
| `VCC` | +5 V | `VIN` / `5V` | | Shared 5 V rail |
| `GND` | Ground | `GND` | | Common ground, always required |
| `CLK` | SPI clock | GPIO 18 | `CLK` | VSPI SCLK, 10 MHz, SPI mode 0, MSB first |
| `DI` | SPI data | GPIO 23 | `DATA` | VSPI MOSI |
| `CLA` | Latch | GPIO 22 | `LATCH` | Hardware SPI CS, low during each 32-byte transfer |
| `EN` | Output enable, active low | GPIO 21 | `EN` | 40 kHz LEDC PWM for brightness, 10 kΩ pull-up to 3V3 |
| U1 pin 7 | Button | GPIO 32 | `BUTTON` | Internal pull-up, active low |

ph1p/ikea-led-obegraensad puts the latch on GPIO 12. This project moves it to GPIO 22. GPIO 12 is a strapping pin on the classic ESP32 and selects the flash voltage at reset. If the panel holds GPIO 12 high at boot, the ESP32 picks 1.8 V flash and fails to boot with a flash read error.

The pin map also avoids these pins:

- 0, 2, 5, 12 and 15, the boot strapping pins.
- 6 to 11, which connect to the internal SPI flash.
- 1 and 3, which carry UART0 for flashing and the simulator mirror.
- 16 and 17, which WROVER modules use for PSRAM.
- 34 to 39, which are input only and have no internal pull-up.

### Power and flashing safety

- Disconnect the panel `VCC` wire before you plug the ESP32 into USB. Without a diode between USB VBUS and VIN, the lamp supply can push 5 V back into the computer's USB port. Keep `VCC` connected only if you have checked your board for a Schottky diode on that path.
- Connect GND between the panel, the ESP32 and any second supply.
- The 470 µF capacitor absorbs current spikes when Wi-Fi transmits. If you still see flicker or brownout resets, power the panel and the ESP32 from separate 5 V supplies with a common GND.
- EN is active low. The 10 kΩ pull-up holds EN high while the ESP32 resets, so the panel stays dark. The firmware then pushes a blank frame before it turns the panel on.
- The ESP32 drives the 5 V panel inputs with 3.3 V logic. ph1p/ikea-led-obegraensad wires the panel the same way. If long wires corrupt pixels, buffer `CLK`, `DI`, `CLA` and `EN` through a 74AHCT125 powered at 5 V.

### Button gestures

The firmware reads GPIO 32 every 20 ms with a 35 ms debounce.

| Gesture | Action |
| --- | --- |
| Single press | Show the next screen. During a self-test, show the next test pattern. |
| Double press, within 340 ms | Step the brightness through 100 %, 57 %, 20 % and off, then back to 100 % |
| Long press, 1.5 s | Fetch the stats API now |

## Simulator on macOS

Run the simulator from the repository root so it finds `.env`:

```sh
cp .env.example .env   # set AUTONIO_API_KEY
cargo run -p simulator
```

`.env` sets `AUTONIO_API_URL`, `AUTONIO_API_KEY` and `AUTONIO_POLL_SECONDS`. The simulator starts with a built-in sample payload. With an API key set, it turns on auto-poll at startup.

The simulator has two source modes.

- **Local Simulation.** The simulator runs `matrix-engine` on the Mac. The Live API tab fetches the real endpoint, and the Mock JSON tab applies sample or hand-edited payloads. The Self-Test button cycles through the walking pixel, row sweep, column sweep and grayscale gradient patterns.
- **Live ESP32 (USB).** The simulator opens the ESP32 serial port, `/dev/cu.usbserial-0001` by default, at 115200 baud. It draws the `MATRIX_FRAME` lines the firmware prints and sends button gestures and `FETCH` commands back. The firmware prints frames only when `serial_mirror = true` in `firmware/cfg.toml`.

The space bar and the on-screen lamp button act as the GPIO 32 button in both modes. The view toggle has two settings. "SPI Bit-Planes + EN PWM" rebuilds the image from the 64 bit-planes the panel receives. "Raw Framebuffer" shows the 8-bit pixel values before gamma correction.

Run the engine tests with:

```sh
cargo test -p matrix-engine
```

## Build and flash the firmware

Install the Xtensa Rust toolchain and the flashing tools once:

```sh
cargo install espup espflash ldproxy
espup install   # writes ~/export-esp.sh
```

Create the build config. `firmware/cfg.toml` is gitignored and holds your Wi-Fi password and API key.

```sh
cp firmware/cfg.toml.example firmware/cfg.toml
```

| Key | Default | Meaning |
| --- | --- | --- |
| `wifi_ssid`, `wifi_psk` | empty | Wi-Fi network. With no SSID, the firmware runs an offline demo with sample stats. |
| `api_url` | `https://autonio.ch/api/stats` | Stats endpoint |
| `api_key` | empty | Bearer token sent in the `Authorization` header |
| `poll_seconds` | `900` | Poll interval, clamped to 60 to 86400 |
| `rotation_deg` | `0` | Panel rotation: 0, 90, 180 or 270 |
| `serial_mirror` | `true` | Print `MATRIX_FRAME` lines on UART0 for the simulator |

Build and flash. Disconnect the simulator first, because only one program can hold the serial port. Unplug the panel `VCC` wire too.

```sh
source ~/export-esp.sh
cd firmware
cargo build --release
espflash flash --monitor --port /dev/cu.usbserial-0001 \
  --partition-table partitions.csv \
  target/xtensa-esp32-espidf/release/autonio-matrix-firmware
```

`cargo run --release` runs the same `espflash` command through the runner in `firmware/.cargo/config.toml`. The first build downloads ESP-IDF v5.5.5. Always pass `partitions.csv`. The firmware binary is larger than the 1 MB app partition in the ESP-IDF default table, and `partitions.csv` gives it two 1.88 MB OTA slots.

## Project structure

```text
autonio-matrix/
├── .env.example            # Simulator API settings
├── Cargo.toml              # Workspace: matrix-engine and simulator
├── assets/                 # Icon and diagrams
├── docs/ARCHITECTURE.md    # Hardware, rendering and API reference
├── crates/
│   ├── matrix-engine/      # Shared no_std core: framebuffer, pixel map, bit-planes, fonts, button, schema, slides
│   └── simulator/          # egui app for macOS, HTTPS client, USB serial mirror
└── firmware/               # ESP32 binary built with esp-idf-svc, outside the workspace
    ├── cfg.toml.example
    ├── partitions.csv
    └── src/                # main loop, SPI display driver, Wi-Fi and HTTPS, serial bridge
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) has the pixel map, the grayscale PWM scheme, the partition table and the JSON schema.

This project builds on two references:

- [ph1p/ikea-led-obegraensad](https://github.com/ph1p/ikea-led-obegraensad) for the SPI protocol, the latch timing and the 64-level grayscale method.
- [phiten/esphome-ikea-led-matrix](https://github.com/phiten/esphome-ikea-led-matrix) as a cross-check. Its pixel map matches ph1p's on all 256 pixels after a 90° rotation.
