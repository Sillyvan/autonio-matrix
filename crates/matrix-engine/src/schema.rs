use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

/// Exact response payload from `GET https://autonio.ch/api/stats`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketplaceStats {
    pub generated_at: String,
    pub currency: String,
    pub listings: ListingStats,
    pub users: UserStats,
    pub sellers: SellerStats,
    pub activity: ActivityStats,
    pub top_makes: Vec<TopMake>,
    pub most_viewed_today: Option<MostViewedToday>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListingStats {
    pub active: u64,
    /// Sum of active asking prices in rappen (1 CHF = 100 rappen).
    pub value_minor: String,
    /// Median active asking price in rappen; null with no active listings.
    pub median_price_minor: Option<String>,
    pub new_last_24h: u64,
    pub sold_last_30_days: u64,
    /// Median days from first publication to sale over sales in last 90 days.
    pub median_days_to_sell: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserStats {
    pub total: u64,
    pub new_last_7_days: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SellerStats {
    pub private: u64,
    pub organization: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityStats {
    pub listing_views_today: u64,
    pub messages_last_24h: u64,
    pub conversations_last_24h: u64,
    pub favorites_last_24h: u64,
    pub active_saved_searches: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopMake {
    pub name: String,
    pub listings: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MostViewedToday {
    pub headline: String,
    pub views: u64,
}

impl MarketplaceStats {
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// Total active asking value in whole CHF (rappen / 100).
    pub fn total_value_chf(&self) -> u64 {
        parse_minor_to_major(&self.listings.value_minor).unwrap_or(0)
    }

    /// Median active asking price in whole CHF (rappen / 100).
    pub fn median_price_chf(&self) -> Option<u64> {
        self.listings
            .median_price_minor
            .as_deref()
            .and_then(parse_minor_to_major)
    }

    /// Realistic marketplace fixture for simulator testing.
    pub fn sample_rich() -> Self {
        Self {
            generated_at: "2026-12-08T14:55:00Z".to_string(),
            currency: "CHF".to_string(),
            listings: ListingStats {
                active: 1428,
                value_minor: "4875000000".to_string(), // 48.75M CHF
                median_price_minor: Some("2890000".to_string()), // 28,900 CHF
                new_last_24h: 37,
                sold_last_30_days: 194,
                median_days_to_sell: Some(14.3),
            },
            users: UserStats {
                total: 8640,
                new_last_7_days: 312,
            },
            sellers: SellerStats {
                private: 215,
                organization: 84,
            },
            activity: ActivityStats {
                listing_views_today: 4280,
                messages_last_24h: 518,
                conversations_last_24h: 129,
                favorites_last_24h: 346,
                active_saved_searches: 612,
            },
            top_makes: vec![
                TopMake {
                    name: "BMW".to_string(),
                    listings: 248,
                },
                TopMake {
                    name: "VW".to_string(),
                    listings: 205,
                },
                TopMake {
                    name: "Audi".to_string(),
                    listings: 179,
                },
            ],
            most_viewed_today: Some(MostViewedToday {
                headline: "Porsche 911 GT3 Touring".to_string(),
                views: 412,
            }),
        }
    }

    /// Edge-case fixture: empty/early marketplace with nulls.
    pub fn sample_empty() -> Self {
        Self {
            generated_at: "2026-12-08T00:01:00Z".to_string(),
            currency: "CHF".to_string(),
            listings: ListingStats {
                active: 0,
                value_minor: "0".to_string(),
                median_price_minor: None,
                new_last_24h: 0,
                sold_last_30_days: 0,
                median_days_to_sell: None,
            },
            users: UserStats {
                total: 12,
                new_last_7_days: 4,
            },
            sellers: SellerStats {
                private: 0,
                organization: 0,
            },
            activity: ActivityStats {
                listing_views_today: 0,
                messages_last_24h: 0,
                conversations_last_24h: 0,
                favorites_last_24h: 0,
                active_saved_searches: 3,
            },
            top_makes: vec![],
            most_viewed_today: None,
        }
    }

    /// High-scale fixture to verify compact formatting (millions/billions).
    pub fn sample_huge() -> Self {
        Self {
            generated_at: "2026-12-08T18:30:00Z".to_string(),
            currency: "CHF".to_string(),
            listings: ListingStats {
                active: 24850,
                value_minor: "142800000000".to_string(), // 1.42B CHF
                median_price_minor: Some("3450000".to_string()),
                new_last_24h: 412,
                sold_last_30_days: 3820,
                median_days_to_sell: Some(8.7),
            },
            users: UserStats {
                total: 184200,
                new_last_7_days: 4920,
            },
            sellers: SellerStats {
                private: 4120,
                organization: 980,
            },
            activity: ActivityStats {
                listing_views_today: 94200,
                messages_last_24h: 12400,
                conversations_last_24h: 3180,
                favorites_last_24h: 8910,
                active_saved_searches: 15200,
            },
            top_makes: vec![
                TopMake {
                    name: "Mercedes-Benz".to_string(),
                    listings: 3812,
                },
                TopMake {
                    name: "BMW".to_string(),
                    listings: 3490,
                },
                TopMake {
                    name: "Skoda".to_string(),
                    listings: 2910,
                },
            ],
            most_viewed_today: Some(MostViewedToday {
                headline: "Audi RS6 Avant Performance".to_string(),
                views: 2840,
            }),
        }
    }
}

/// Parses a decimal minor-unit string (rappen) into whole major units (CHF).
pub fn parse_minor_to_major(minor: &str) -> Option<u64> {
    let trimmed = minor.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rappen: u128 = trimmed.parse().ok()?;
    Some((rappen / 100).min(u64::MAX as u128) as u64)
}

/// Formats an integer into <= 4 characters suitable for 16px-wide pixel fonts.
///
/// Examples:
/// - `0` -> `"0"`
/// - `842` -> `"842"`
/// - `1428` -> `"1.4K"`
/// - `24850` -> `"25K"`
/// - `48_750_000` -> `"49M"`
/// - `1_428_000_000` -> `"1.4B"`
pub fn format_compact(n: u64) -> String {
    if n < 1_000 {
        format!("{n}")
    } else if n < 10_000 {
        let tenths = (n + 50) / 100;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if whole >= 10 {
            format!("{whole}K")
        } else if frac == 0 {
            format!("{whole}K")
        } else {
            format!("{whole}.{frac}K")
        }
    } else if n < 1_000_000 {
        let k = (n + 500) / 1_000;
        if k >= 1_000 {
            "1M".to_string()
        } else {
            format!("{k}K")
        }
    } else if n < 10_000_000 {
        let tenths = (n + 50_000) / 100_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if whole >= 10 {
            format!("{whole}M")
        } else if frac == 0 {
            format!("{whole}M")
        } else {
            format!("{whole}.{frac}M")
        }
    } else if n < 1_000_000_000 {
        let m = (n + 500_000) / 1_000_000;
        if m >= 1_000 {
            "1B".to_string()
        } else {
            format!("{m}M")
        }
    } else if n < 10_000_000_000 {
        let tenths = (n + 50_000_000) / 100_000_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if frac == 0 {
            format!("{whole}B")
        } else {
            format!("{whole}.{frac}B")
        }
    } else {
        let b = (n + 500_000_000) / 1_000_000_000;
        format!("{b}B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_sample_json() {
        for sample in [
            MarketplaceStats::sample_rich(),
            MarketplaceStats::sample_empty(),
            MarketplaceStats::sample_huge(),
        ] {
            let json = serde_json::to_string_pretty(&sample).unwrap();
            let parsed = MarketplaceStats::from_json_str(&json).unwrap();
            assert_eq!(sample, parsed);
        }
    }

    #[test]
    fn parse_rappen_to_chf() {
        assert_eq!(parse_minor_to_major("4875000000"), Some(48_750_000));
        assert_eq!(parse_minor_to_major("0"), Some(0));
        assert_eq!(parse_minor_to_major("99"), Some(0));
        assert_eq!(parse_minor_to_major("142800000000"), Some(1_428_000_000));
        assert_eq!(parse_minor_to_major("abc"), None);
    }

    #[test]
    fn compact_formatting_fits_short_width() {
        assert_eq!(format_compact(0), "0");
        assert_eq!(format_compact(42), "42");
        assert_eq!(format_compact(999), "999");
        assert_eq!(format_compact(1_428), "1.4K");
        assert_eq!(format_compact(2_000), "2K");
        assert_eq!(format_compact(24_850), "25K");
        assert_eq!(format_compact(48_750_000), "49M");
        assert_eq!(format_compact(1_428_000_000), "1.4B");
    }
}
