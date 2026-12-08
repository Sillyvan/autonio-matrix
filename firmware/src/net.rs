use std::time::Duration;

use anyhow::{bail, Result};
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::modem::Modem;
use esp_idf_svc::http::client::{Configuration as HttpConfig, EspHttpConnection};
use esp_idf_svc::http::Method;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration, EspWifi};
use log::{info, warn};
use matrix_engine::MarketplaceStats;

/// Cap API response size at 16 KB to protect ESP32 heap.
const MAX_BODY_BYTES: usize = 16 * 1024;

pub enum FetchOutcome {
    Updated {
        stats: MarketplaceStats,
        etag: Option<String>,
    },
    NotModified,
}

pub fn connect_wifi(
    modem: Modem<'static>,
    sysloop: EspSystemEventLoop,
    nvs: EspDefaultNvsPartition,
    ssid: &str,
    psk: &str,
) -> Result<BlockingWifi<EspWifi<'static>>> {
    let mut wifi = BlockingWifi::wrap(EspWifi::new(modem, sysloop.clone(), Some(nvs))?, sysloop)?;

    let auth_method = if psk.is_empty() {
        AuthMethod::None
    } else {
        AuthMethod::WPA2Personal
    };

    wifi.set_configuration(&Configuration::Client(ClientConfiguration {
        ssid: ssid.try_into().map_err(|_| anyhow::anyhow!("Wi-Fi SSID too long"))?,
        password: psk
            .try_into()
            .map_err(|_| anyhow::anyhow!("Wi-Fi password too long"))?,
        auth_method,
        ..Default::default()
    }))?;

    wifi.start()?;
    info!("Wi-Fi started; connecting to '{ssid}'...");
    wifi.connect()?;
    wifi.wait_netif_up()?;

    let ip_info = wifi.wifi().sta_netif().get_ip_info()?;
    info!("Wi-Fi connected! IP: {}", ip_info.ip);
    Ok(wifi)
}

pub fn ensure_wifi_connected(wifi: &mut BlockingWifi<EspWifi<'static>>) -> Result<()> {
    if !wifi.is_connected()? {
        warn!("Wi-Fi disconnected; reconnecting...");
        wifi.connect()?;
        wifi.wait_netif_up()?;
        let ip_info = wifi.wifi().sta_netif().get_ip_info()?;
        info!("Wi-Fi reconnected! IP: {}", ip_info.ip);
    }
    Ok(())
}

pub fn fetch_stats(url: &str, api_key: &str, etag: Option<&str>) -> Result<FetchOutcome> {
    let http_cfg = HttpConfig {
        timeout: Some(Duration::from_secs(10)),
        use_global_ca_store: false,
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        ..Default::default()
    };

    let mut conn = EspHttpConnection::new(&http_cfg)?;

    let auth_header = format!("Bearer {}", api_key.trim());
    let mut headers: Vec<(&str, &str)> = vec![
        ("Accept", "application/json"),
        ("User-Agent", "autonio-matrix-esp32/0.1"),
    ];
    if !api_key.trim().is_empty() {
        headers.push(("Authorization", &auth_header));
    }
    if let Some(tag) = etag {
        if !tag.is_empty() {
            headers.push(("If-None-Match", tag));
        }
    }

    conn.initiate_request(Method::Get, url, &headers)?;
    conn.initiate_response()?;

    let status = conn.status();
    if status == 304 {
        return Ok(FetchOutcome::NotModified);
    }
    if !(200..300).contains(&status) {
        bail!("HTTP {status} from {url}");
    }

    let new_etag = conn.header("etag").map(|s| s.to_string());

    let mut body = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    loop {
        let n = conn.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        if body.len() + n > MAX_BODY_BYTES {
            bail!("Response exceeded {MAX_BODY_BYTES} byte safety cap");
        }
        body.extend_from_slice(&chunk[..n]);
    }

    let text = core::str::from_utf8(&body)?;
    let stats = MarketplaceStats::from_json_str(text)?;
    Ok(FetchOutcome::Updated {
        stats,
        etag: new_etag,
    })
}
