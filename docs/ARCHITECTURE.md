# autonio-matrix — Hardware, Rendering & Architecture Reference

Permanent engineering reference for driving an **IKEA OBEGRÄNSAD 16×16 LED matrix** from an **ESP32-D0WD-V3 (4 MB flash)** in Rust (`std` / `esp-idf-svc`).

Verified against:
- [ph1p/ikea-led-obegraensad](https://github.com/ph1p/ikea-led-obegraensad) (primary SPI + 64-level grayscale reference)
- [phiten/esphome-ikea-led-matrix](https://github.com/phiten/esphome-ikea-led-matrix) (cross-reference; pixel map verified 256/256 identical with a 90° rotation)

---

## 1. Hardware & Wiring

### IKEA OBEGRÄNSAD Panel Overview
- **Resolution:** 16 × 16 = **256 monochrome warm-white LEDs** behind a matte diffuser grid.
- **Driver topology:** Chained constant-current shift registers — **32 bytes (256 bits)** per frame, latched simultaneously (**no row multiplexing**).
- **Connection point:** 6 solder pads on the top edge of **Panel 1** (the bottom-most PCB inside the lamp): `VCC`, `CLA`, `CLK`, `DI`, `EN`, `GND`.

> **Required hardware mod:** Desolder the stock controller IC (**U1**) on the IKEA PCB (or cleanly cut its signal traces) before connecting the ESP32, otherwise U1 will fight the ESP32 on the data/clock/latch lines.

### Recommended ESP32 Pin Map

> **Why we do NOT copy `ph1p`'s GPIO 12 for LATCH:** On classic ESP32, **GPIO 12 (`MTDI`)** is a boot-strapping pin that selects 1.8 V vs. 3.3 V flash voltage at reset. If the panel or a leftover pull-up holds GPIO 12 HIGH at boot, the ESP32 fails to boot with a flash read error.

Safe pin map for classic ESP32 (works on both WROOM and WROVER modules):

| IKEA Panel Pad | Signal | ESP32 GPIO | Role / Notes |
| --- | --- | --- | --- |
| `VCC` | +5 V power | `VIN` / 5 V | Shared 5 V rail (see power warnings below) |
| `GND` | Ground | `GND` | Common ground (mandatory even with separate supplies) |
| `CLK` | SPI Clock | **GPIO 18** | Native VSPI SCLK (10 MHz, Mode 0, MSB-first) |
| `DI` | SPI Data | **GPIO 23** | Native VSPI MOSI |
| `CLA` | Latch | **GPIO 22** | Driven as **hardware SPI CS** (active-LOW during transfer, auto-HIGH on completion) |
| `EN` | Output Enable | **GPIO 21** | Active-LOW, LEDC PWM capable; add **10 kΩ pull-up to 3.3 V** |
| *(optional)* | Button | **GPIO 32** | Active-LOW with internal pull-up (avoids GPIO 34–39 which lack pull-ups, and WROVER PSRAM pins 16/17). One side of the stock IKEA button is already tied to `GND` on the PCB; after removing U1, wire the button's signal pad (U1 pin 7 — see [ph1p issue #79](https://github.com/ph1p/ikea-led-obegraensad/issues/79)) directly to GPIO 32 with a single wire (or wire both legs to GPIO 32 and `GND`). |

**Pins deliberately avoided:**
- `0, 2, 5, 12, 15` (boot-strapping pins; GPIO 5 & 14 also emit boot PWM)
- `6–11` (connected to internal SPI flash)
- `1, 3` (UART0 serial / flashing)
- `16, 17` (reserved for PSRAM on WROVER modules)
- `34–39` (input-only, no internal pull-up)

### Electrical, Power & Boot-Safety Checklist
1. **Keep panel dark during boot:** Wire a **10 kΩ pull-up resistor from `EN` (GPIO 21) to 3.3 V**. Because `EN` is active-LOW and ESP32 GPIOs float during reset, the pull-up prevents a random full-brightness flash before firmware initializes.
2. **Firmware startup order:**
   1. Configure `EN` as output **HIGH** (blanked).
   2. Initialize SPI + clear bit-planes to all zeros + push one blank frame.
   3. Start the refresh timer/task.
   4. Release `EN` (drive `LOW` or attach LEDC PWM).
3. **USB back-feed warning:** When flashing via USB, **disconnect panel 5 V (`VCC`)** unless you have verified your ESP32 dev board has a Schottky protection diode between USB VBUS and VIN. Otherwise 5 V from the lamp PSU can back-feed into your Mac's USB port.
4. **Brownout protection:** Place a **~470 µF electrolytic capacitor** across 5 V and GND near the ESP32 to absorb Wi-Fi TX current spikes. If you still see flicker or brownout resets on a shared 5 V supply, power the panel and ESP32 from separate 5 V supplies with a **common GND**.
5. **3.3 V logic levels:** Community builds drive the 5 V panel inputs directly from 3.3 V ESP32 GPIOs reliably, though the shift-register IC's datasheet `V_IH` is undocumented. If long wires cause random/corrupted pixels, buffer `CLK`, `DI`, `CLA`, and `EN` through a **74AHCT125** powered at 5 V.

### Built-in Button Remapping
Because the stock tactile button on the IKEA lamp is wired directly to **GPIO 32** (`INPUT_PULLUP`, active-LOW), firmware has complete control over debounced gestures:
- **Single press:** advance to the next slide (or pause/resume slide rotation)
- **Double press:** cycle brightness (e.g., Auto/API → High → Low → Off)
- **Long press (~2 s):** force an immediate API fetch (or toggle display power)
- All gesture mappings are defined in firmware and can also trigger an optional `POST` event to your API if desired.

---

## 2. Pixel Mapping & Bit Order

The 256 shift-register outputs do **not** run linearly left-to-right; each 8×2 strip snakes across the PCB.

### Canonical Mapping Contract
- **SPI settings:** `10 MHz`, `SPI_MODE0` (CPOL=0, CPHA=0), **MSB-first**, byte `0` transmitted first.
- **Table direction:** `POSITIONS[k]` gives the **logical pixel index** (`row * 16 + col`, top-left origin `(0, 0)`, `x` right, `y` down) for the **`k`-th bit shifted out** (`k = 0..255`, where `k = byte_idx * 8 + (7 - bit_in_byte)` in MSB-first order).
  - Do **not** treat this as a `pixel -> bit` lookup; derive the inverse table at compile time if needed.
- **Cross-reference:** Confirmed 256/256 identical to `phiten/esphome-ikea-led-matrix` rotated 90° (`ph1p(x, y) = (phiten_y, 15 - phiten_x)`). Do not mix `phiten`'s LSB-first 16-bit word order with this MSB-first table.

```rust
/// Logical pixel index (row * 16 + col) for each shifted bit k (0..256), MSB-first.
pub const POSITIONS: [u8; 256] = [
    0x0f, 0x0e, 0x0d, 0x0c, 0x0b, 0x0a, 0x09, 0x08, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
    0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 0x00, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17,
    0x27, 0x26, 0x25, 0x24, 0x23, 0x22, 0x21, 0x20, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37,
    0x2f, 0x2e, 0x2d, 0x2c, 0x2b, 0x2a, 0x29, 0x28, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f,
    0x4f, 0x4e, 0x4d, 0x4c, 0x4b, 0x4a, 0x49, 0x48, 0x58, 0x59, 0x5a, 0x5b, 0x5c, 0x5d, 0x5e, 0x5f,
    0x47, 0x46, 0x45, 0x44, 0x43, 0x42, 0x41, 0x40, 0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57,
    0x67, 0x66, 0x65, 0x64, 0x63, 0x62, 0x61, 0x60, 0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77,
    0x6f, 0x6e, 0x6d, 0x6c, 0x6b, 0x6a, 0x69, 0x68, 0x78, 0x79, 0x7a, 0x7b, 0x7c, 0x7d, 0x7e, 0x7f,
    0x8f, 0x8e, 0x8d, 0x8c, 0x8b, 0x8a, 0x89, 0x88, 0x98, 0x99, 0x9a, 0x9b, 0x9c, 0x9d, 0x9e, 0x9f,
    0x87, 0x86, 0x85, 0x84, 0x83, 0x82, 0x81, 0x80, 0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
    0xa7, 0xa6, 0xa5, 0xa4, 0xa3, 0xa2, 0xa1, 0xa0, 0xb0, 0xb1, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7,
    0xaf, 0xae, 0xad, 0xac, 0xab, 0xaa, 0xa9, 0xa8, 0xb8, 0xb9, 0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf,
    0xcf, 0xce, 0xcd, 0xcc, 0xcb, 0xca, 0xc9, 0xc8, 0xd8, 0xd9, 0xda, 0xdb, 0xdc, 0xdd, 0xde, 0xdf,
    0xc7, 0xc6, 0xc5, 0xc4, 0xc3, 0xc2, 0xc1, 0xc0, 0xd0, 0xd1, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7,
    0xe7, 0xe6, 0xe5, 0xe4, 0xe3, 0xe2, 0xe1, 0xe0, 0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7,
    0xef, 0xee, 0xed, 0xec, 0xeb, 0xea, 0xe9, 0xe8, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff,
];
```

**Hardware self-test on first bring-up:** Boot into an optional diagnostic mode that walks a single pixel from `(0, 0)` → `(15, 0)` → `(0, 15)` → `(15, 15)` followed by a row sweep and column sweep to verify wiring and rotation (`0/90/180/270°`) visually.

---

## 3. Rendering Pipeline & 64-Level Grayscale

### Bit-Plane PWM Encoding
1. **Logical framebuffer:** `[u8; 256]` (row-major, perceptual brightness `0..=255`).
2. **Gamma correction (firmware-side):** A 256-entry **gamma 2.2 LUT** maps perceptual `0..=255` to linear on-ticks `0..=64` (65 levels). Non-zero inputs clamp to at least `1` tick if desired so dim UI accents don't vanish.
3. **Double-buffered bit-planes:** Static DRAM buffer `planes: [[[u8; 32]; 64]; 2]` (**4,096 bytes** total, never heap-allocated).
4. **Anti-flicker & current spreading:**
   - **Bit-reversed thresholds:** Tick `t` (`0..64`) compares against `rev6(t)` so dim pixels pulse evenly across the cycle instead of bunching at the start.
   - **Per-pixel phase offset:** Shift-order pixel `k` adds `(k * 37) mod 64` to the threshold index. Because all 64 residues are visited once per cycle, total on-time is unchanged while simultaneous LED switching spikes drop dramatically.
5. **Global dimming via `EN` PWM (preserves full grayscale):**
   - Instead of scaling pixel values down (which collapses grayscale to ~5 levels at night), keep pixel bit-planes at full 64-level depth and apply global brightness via **LEDC hardware PWM on `EN` (GPIO 21, inverted/active-LOW)** at **40 kHz** (an exact integer multiple of the 5 kHz / 8 kHz refresh tick rate from the 80 MHz APB clock — no visual beating).

### Atomic Frame Swap (No Torn Frames)
- Never swap using bare unsynchronized atomics (race between clearing `ready` and flipping `front`), and never use a FreeRTOS mutex from an ISR.
- Protect `ready` + `front_idx` with a `portMUX` spinlock (`esp_idf_hal::interrupt::IsrCriticalSection`) on the producer write/publish and the tick-0 consumer swap.
- Frames swap **only at `tick == 0`** (boundary of a full 64-tick PWM cycle).

### ESP-IDF SPI Refresh Architecture

Wire **`LATCH` (`CLA`) as the hardware SPI CS line** (active-LOW). Hardware SPI pulls CS LOW for the 32-byte transfer and returns it HIGH immediately afterward — matching `ph1p`'s latch protocol with zero manual GPIO toggling.

- **v1 (pure safe Rust, fast to ship):**
  - Pin a high-priority FreeRTOS task (`priority ~20`) to **Core 1** via `ThreadSpawnConfiguration`.
  - Call `spi_device_acquire_bus` **once** at startup and hold the bus permanently.
  - A `gptimer` ISR fires every **200 µs** (5 kHz → **~78 Hz** full 64-level refresh; configurable) and wakes the Core 1 task via `vTaskNotifyGiveFromISR`.
  - The task sends the 32-byte plane with `spi_device_polling_transmit` (~35–40 µs total; ~18% of Core 1, never busy-waiting or starving Core 1).
  - *Known limitation:* Flash writes (NVS/OTA) stall both cores momentarily and cause a single-frame blip. Since we do not write NVS on every poll, normal operation is completely glitch-free.
- **v2 (optional zero-CPU, zero-flash-blip upgrade):**
  - Replace the wake-up with a ~30-line IRAM-safe C `gptimer` ISR (`CONFIG_GPTIMER_ISR_IRAM_SAFE=y`, registered from Core 1) that writes the 8 `u32` words straight into `SPI3.W0..W7` and triggers the 256-bit transfer (~1–2 µs in ISR, no waiting).
  - Enables raising the tick rate to **100–125 µs** (**125–156 Hz**) for completely camera-proof dim pixels.

### Dual-Core Task Layout

| Core | Tasks |
| --- | --- |
| **Core 0** | Wi-Fi driver, lwIP/mbedTLS, 15-minute HTTPS JSON fetcher, JSON parsing |
| **Core 1** | High-priority SPI bit-plane refresh (`prio ~20`) + slide/scroll animation ticker (`prio ~5`, compiles new frames into back planes so TLS handshakes on Core 0 never stutter scrolling text) |

---

## 4. Firmware Stack, Flash Budget & Build Config

- **Stack:** Rust **`std`** (`esp-idf-svc` + `esp-idf-hal`), pinned via `rust-toolchain.toml` (`channel = "esp"`, Xtensa `1.97.0.0`).
- **Why `std`:** Built-in Mozilla root CA bundle (`esp_crt_bundle_attach`) for zero-config HTTPS (Cloudflare, Let's Encrypt, etc.), mature Wi-Fi reconnect & OTA, full `serde` + `serde_json`, and compatibility with the stable `esp` Xtensa toolchain.
- **Custom 4 MB partition table (mandatory from day 1):**
  A Wi-Fi + mbedTLS + CA-bundle Rust binary is **~1.2–1.6 MB**, which overflows ESP-IDF's default 1 MB app partition. Ship a custom `partitions.csv` immediately so future OTA updates don't require repartitioning over USB:

| Name | Type | SubType | Size |
| --- | --- | --- | --- |
| `nvs` | `data` | `nvs` | 24 KB |
| `otadata` | `data` | `ota` | 8 KB |
| `phy_init` | `data` | `phy` | 4 KB |
| `ota_0` | `app` | `ota_0` | 1,920 KB (~1.88 MB) |
| `ota_1` | `app` | `ota_1` | 1,920 KB (~1.88 MB) |

- **Key build & `sdkconfig.defaults` settings:**
  - Cargo release profile: `opt-level = "s"`, `lto = true`
  - `CONFIG_MBEDTLS_CERTIFICATE_BUNDLE=y` (standard HTTPS without custom certs)
  - `CONFIG_ESP_MAIN_TASK_STACK_SIZE=8192` (headroom for TLS + JSON)
  - `CONFIG_GPTIMER_ISR_IRAM_SAFE=y` (for clean ISR timing / v2 upgrade)
  - Note: ESP-IDF's mbedTLS does not reject certificates for missing wall-clock time by default, so HTTPS works immediately at boot even without SNTP.

---

## 5. Data Path, Auth & JSON API Contract

### Transport & Auth
- **HTTPS:** Standard TLS verified against ESP-IDF's Mozilla root CA bundle — no custom TLS, no cert pinning, no mTLS.
- **Auth:** Static read-only `Authorization: Bearer <API_KEY>` (or `X-API-Key`) baked in at build time from a **gitignored** `.env` / `cfg.toml` (only `.env.example` is committed).
- **Server-side aggregation:** The backend fetches upstream services using upstream credentials and returns only the clean, display-ready JSON below.
- **Caching:** Support `ETag` / `If-None-Match` (`304 Not Modified`) so unchanged polls don't reset active animations.

### Polling, Limits & Failure Handling
- **Default poll interval:** `900` s (15 minutes), server-overridable and clamped to `60..=86400` s.
- **Safety caps:** Max HTTP response body **16 KB** (read into a bounded buffer), **10 s** HTTP timeout, bounded slide count & string lengths.
- **Retries:** Exponential backoff with jitter on Wi-Fi or HTTP failure.
- **Offline / stale UX:**
  - At boot (before first successful fetch): show a subtle connecting/offline glyph.
  - After initial fetch succeeds: keep displaying the **last good payload** across transient outages, and light a subtle dim corner status pixel after `N` consecutive failures.

### Live API Endpoint & Schema (`MarketplaceStats`)

Endpoint: `GET https://autonio.ch/api/stats` with `Authorization: Bearer <API_KEY>`.

- `generatedAt` (ISO-8601), `currency` (`"CHF"`)
- `listings`: `active`, `valueMinor` (string rappen, divide by 100 for CHF), `medianPriceMinor` (nullable rappen string), `newLast24h`, `soldLast30Days`, `medianDaysToSell` (nullable decimal)
- `users`: `total`, `newLast7Days`
- `sellers`: `private`, `organization`
- `activity`: `listingViewsToday`, `messagesLast24h`, `conversationsLast24h`, `favoritesLast24h`, `activeSavedSearches`
- `topMakes`: up to 3 `{ name, listings }` entries (omitted slide when empty)
- `mostViewedToday`: nullable `{ headline, views }` (omitted slide when `null`)

**Formatting & text rules:**
- Compact numeric formatting keeps KPI numbers ≤ 4 characters (`42`, `1.4K`, `49M`, `1.4B`) so they fit cleanly in `4×7` or `3×5` on 16 px.
- Full UTF-8 normalization handles German/French accents (`Ä/Ö/Ü/É/Š/Ç`) with a `?` fallback glyph for unsupported codepoints.

---

## 6. Workspace Layout & Host Verification

```text
autonio-matrix/
├── .env.example               # AUTONIO_API_URL, AUTONIO_API_KEY, AUTONIO_POLL_SECONDS
├── Cargo.toml                 # Workspace root (matrix-engine + simulator)
├── docs/
│   └── ARCHITECTURE.md        # This reference document
├── crates/
│   ├── matrix-engine/         # Shared core (#![no_std] + alloc, optional std feature)
│   │   └── src/
│   │       ├── framebuffer.rs # 16×16 [u8; 256] + embedded_graphics DrawTarget
│   │       ├── mapping.rs     # POSITIONS[256], rotation, compile-time inverse LUT
│   │       ├── planes.rs      # Gamma 2.2 LUT + bit-reversed phase-offset bit-plane compiler
│   │       ├── fonts.rs       # 3×5 micro, 4×6 ticker, 4×7 metric fonts + custom icons
│   │       ├── button.rs      # Debounced single / double / long-press FSM
│   │       ├── schema.rs      # MarketplaceStats JSON parser + compact formatters
│   │       └── renderer.rs    # MatrixApp slide deck, offline/stale states, self-test patterns
│   └── simulator/             # Native macOS egui/eframe simulator + live/mock HTTP fetcher
│       └── src/
│           ├── http.rs        # ureq HTTPS client (Bearer auth, ETag, 10 s timeout, 16 KB cap)
│           └── main.rs        # Interactive 16×16 lamp, GPIO 32 button, Live API & JSON workbench
└── firmware/                  # ESP32 esp-idf-svc binary (added when ready to flash hardware)
```

### Required Unit Tests in `matrix-engine` (run on macOS via `cargo test`)
1. **PWM accuracy:** For every brightness `0..=255` and every pixel `k = 0..256`, the total on-count across the 64 generated bit-planes equals `GAMMA_LUT[brightness]` exactly.
2. **Mapping integrity:** `POSITIONS` is a valid permutation of `0..256`, rotation transforms round-trip cleanly, and the inverse map matches.
3. **JSON & snapshot tests:** Unknown fields / unknown slide types parse without error; sample JSON payloads render to deterministic 256-byte frames.
