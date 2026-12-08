use std::time::Duration;

use matrix_engine::MarketplaceStats;

/// Maximum response body size (16 KB), matching the ESP32 firmware contract.
pub const MAX_BODY_BYTES: u64 = 16 * 1024;
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
pub enum FetchOutcome {
    Updated {
        stats: MarketplaceStats,
        raw_json: String,
        etag: Option<String>,
        status: u16,
    },
    NotModified {
        status: u16,
    },
    Error(String),
}

pub fn fetch_stats(url: &str, api_key: &str, etag: Option<&str>) -> FetchOutcome {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .http_status_as_error(false)
        .build();
    let agent: ureq::Agent = config.into();

    let mut req = agent
        .get(url)
        .header("Accept", "application/json")
        .header("User-Agent", "autonio-matrix-sim/0.1");

    let trimmed_key = api_key.trim();
    if !trimmed_key.is_empty() {
        req = req.header("Authorization", &format!("Bearer {trimmed_key}"));
    }
    if let Some(tag) = etag {
        if !tag.is_empty() {
            req = req.header("If-None-Match", tag);
        }
    }

    let mut resp = match req.call() {
        Ok(r) => r,
        Err(e) => return FetchOutcome::Error(format!("Network error: {e}")),
    };

    let status = resp.status().as_u16();
    if status == 304 {
        return FetchOutcome::NotModified { status };
    }
    if !(200..300).contains(&status) {
        let preview = resp
            .body_mut()
            .with_config()
            .limit(512)
            .read_to_string()
            .unwrap_or_default();
        return FetchOutcome::Error(format!(
            "HTTP {status}{}",
            if preview.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", preview.trim())
            }
        ));
    }

    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let raw_json = match resp
        .body_mut()
        .with_config()
        .limit(MAX_BODY_BYTES)
        .read_to_string()
    {
        Ok(s) => s,
        Err(e) => return FetchOutcome::Error(format!("Body read error (>16KB or UTF-8): {e}")),
    };

    match MarketplaceStats::from_json_str(&raw_json) {
        Ok(stats) => FetchOutcome::Updated {
            stats,
            raw_json,
            etag: new_etag,
            status,
        },
        Err(e) => FetchOutcome::Error(format!("JSON schema mismatch: {e}")),
    }
}
