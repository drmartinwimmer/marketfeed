use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Request parameters for querying CoinMarketCap's `/v2/cryptocurrency/quotes/latest` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CoinmarketcapQuotesRequest {
    /// Cryptocurrency symbols to query (e.g. `["BTC", "ETH"]`).
    pub symbols: Vec<String>,
    /// Optional target quote currencies (e.g. `["USD", "EUR"]`).
    pub convert: Vec<String>,
}

impl CoinmarketcapQuotesRequest {
    /// Creates a new [`CoinmarketcapQuotesRequest`] for the given cryptocurrency symbols.
    #[must_use]
    pub fn new<I, S>(symbols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            symbols: symbols.into_iter().map(Into::into).collect(),
            convert: Vec::new(),
        }
    }

    /// Specifies target conversion currencies (e.g. `["USD", "EUR"]`).
    #[must_use]
    pub fn with_convert<I, S>(mut self, convert: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.convert = convert.into_iter().map(Into::into).collect();
        self
    }
}

/// Response status metadata returned by the CoinMarketCap Pro API.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CoinmarketcapStatus {
    /// Server timestamp when the response was generated.
    pub timestamp: DateTime<Utc>,
    /// API error code (`0` indicates success).
    pub error_code: i64,
    /// Optional human-readable error message when `error_code != 0`.
    #[serde(default)]
    pub error_message: Option<String>,
    /// Server processing time in milliseconds.
    pub elapsed: i64,
    /// API credits consumed by the call.
    pub credit_count: i64,
    /// Optional notice message from CoinMarketCap.
    #[serde(default)]
    pub notice: Option<String>,
}

/// Tag metadata entry attached to a CoinMarketCap asset quote in `/v2/cryptocurrency/quotes/latest`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CoinmarketcapTag {
    /// URL-friendly tag slug.
    pub slug: String,
    /// Human-readable tag name.
    pub name: String,
    /// Tag category (e.g. `"ALGORITHM"`, `"CATEGORY"`, `"INDUSTRY"`).
    pub category: String,
}

/// Parent blockchain platform metadata for tokenized assets.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CoinmarketcapPlatform {
    /// CoinMarketCap ID of the host blockchain platform.
    pub id: u64,
    /// Display name of the host platform (e.g. `"Ethereum"`).
    pub name: String,
    /// Ticker symbol of the host platform (e.g. `"ETH"`).
    pub symbol: String,
    /// URL slug of the host platform.
    pub slug: String,
    /// Contract or token address on the host platform.
    pub token_address: String,
}

/// Market quote metrics in a specific target currency (e.g. `"USD"` or `"EUR"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CoinmarketcapCurrencyQuote {
    /// Timestamp when this currency quote was last updated.
    #[serde(default)]
    pub last_updated: Option<DateTime<Utc>>,
    /// Latest unit price in the target currency (`None` if unavailable/untracked).
    #[serde(default)]
    pub price: Option<Decimal>,
    /// Rolling 24-hour trading volume in the target currency.
    #[serde(default)]
    pub volume_24h: Option<Decimal>,
    /// 24-hour percentage change in trading volume.
    #[serde(default)]
    pub volume_change_24h: Option<Decimal>,
    /// 1-hour percentage price change.
    #[serde(default)]
    pub percent_change_1h: Option<Decimal>,
    /// 24-hour percentage price change.
    #[serde(default)]
    pub percent_change_24h: Option<Decimal>,
    /// 7-day percentage price change.
    #[serde(default)]
    pub percent_change_7d: Option<Decimal>,
    /// 30-day percentage price change.
    #[serde(default)]
    pub percent_change_30d: Option<Decimal>,
    /// 60-day percentage price change.
    #[serde(default)]
    pub percent_change_60d: Option<Decimal>,
    /// 90-day percentage price change.
    #[serde(default)]
    pub percent_change_90d: Option<Decimal>,
    /// Market capitalization in the target currency.
    #[serde(default)]
    pub market_cap: Option<Decimal>,
    /// Market capitalization dominance percentage.
    #[serde(default)]
    pub market_cap_dominance: Option<Decimal>,
    /// Fully diluted market capitalization in the target currency.
    #[serde(default)]
    pub fully_diluted_market_cap: Option<Decimal>,
    /// Total value locked (TVL) in the target currency, if applicable.
    #[serde(default)]
    pub tvl: Option<Decimal>,
}

/// Untransformed cryptocurrency asset record returned by CoinMarketCap `/v2/cryptocurrency/quotes/latest`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CoinmarketcapAssetQuote {
    /// Timestamp when the asset metadata was last updated.
    #[serde(default)]
    pub last_updated: Option<DateTime<Utc>>,
    /// Unique CoinMarketCap asset identifier.
    pub id: u64,
    /// Asset display name (e.g. `"Bitcoin"`).
    pub name: String,
    /// Asset ticker symbol (e.g. `"BTC"`).
    pub symbol: String,
    /// Asset URL slug (e.g. `"bitcoin"`).
    pub slug: String,
    /// Number of active market pairs tracked by CoinMarketCap.
    #[serde(default)]
    pub num_market_pairs: Option<u64>,
    /// Timestamp when the asset was added to CoinMarketCap.
    #[serde(default)]
    pub date_added: Option<DateTime<Utc>>,
    /// Structured tags associated with the asset.
    #[serde(default)]
    pub tags: Vec<CoinmarketcapTag>,
    /// Maximum supply cap, if bounded.
    #[serde(default)]
    pub max_supply: Option<Decimal>,
    /// Currently circulating supply.
    #[serde(default)]
    pub circulating_supply: Option<Decimal>,
    /// Total existing supply.
    #[serde(default)]
    pub total_supply: Option<Decimal>,
    /// Active status indicator (`1` for active, `0` for inactive).
    #[serde(default)]
    pub is_active: Option<u8>,
    /// Whether the asset has an uncapped/infinite supply.
    #[serde(default)]
    pub infinite_supply: Option<bool>,
    /// Minted market capitalization, if reported.
    #[serde(default)]
    pub minted_market_cap: Option<Decimal>,
    /// Parent blockchain platform metadata for tokens.
    #[serde(default)]
    pub platform: Option<CoinmarketcapPlatform>,
    /// CoinMarketCap rank by market capitalization.
    #[serde(default)]
    pub cmc_rank: Option<u64>,
    /// Whether the asset represents a fiat currency (`1` for fiat, `0` for crypto).
    #[serde(default)]
    pub is_fiat: Option<u8>,
    /// Project self-reported circulating supply.
    #[serde(default)]
    pub self_reported_circulating_supply: Option<Decimal>,
    /// Project self-reported market capitalization.
    #[serde(default)]
    pub self_reported_market_cap: Option<Decimal>,
    /// Total value locked (TVL) ratio, if applicable.
    #[serde(default)]
    pub tvl_ratio: Option<Decimal>,
    /// Map of currency symbol (e.g. `"USD"`, `"EUR"`) to quote metrics.
    pub quote: BTreeMap<String, CoinmarketcapCurrencyQuote>,
}

/// Complete response envelope returned by CoinMarketCap `/v2/cryptocurrency/quotes/latest`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CoinmarketcapQuotesResponse {
    /// API response status metadata.
    pub status: CoinmarketcapStatus,
    /// Map from uppercase ticker symbol to all matching CoinMarketCap assets.
    pub data: BTreeMap<String, Vec<CoinmarketcapAssetQuote>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use googletest::prelude::*;
    use std::collections::BTreeSet;

    fn sample_currency_quote(
        last_updated: Option<DateTime<Utc>>,
        price: Option<Decimal>,
    ) -> CoinmarketcapCurrencyQuote {
        CoinmarketcapCurrencyQuote {
            last_updated,
            price,
            volume_24h: None,
            volume_change_24h: None,
            percent_change_1h: None,
            percent_change_24h: None,
            percent_change_7d: None,
            percent_change_30d: None,
            percent_change_60d: None,
            percent_change_90d: None,
            market_cap: None,
            market_cap_dominance: None,
            fully_diluted_market_cap: None,
            tvl: None,
        }
    }

    fn sample_asset_quote(
        last_updated: Option<DateTime<Utc>>,
        id: u64,
        symbol: &str,
        quote: BTreeMap<String, CoinmarketcapCurrencyQuote>,
    ) -> CoinmarketcapAssetQuote {
        CoinmarketcapAssetQuote {
            last_updated,
            id,
            name: symbol.to_string(),
            symbol: symbol.to_string(),
            slug: symbol.to_lowercase(),
            num_market_pairs: None,
            date_added: None,
            tags: Vec::new(),
            max_supply: None,
            circulating_supply: None,
            total_supply: None,
            is_active: Some(1),
            infinite_supply: None,
            minted_market_cap: None,
            platform: None,
            cmc_rank: None,
            is_fiat: Some(0),
            self_reported_circulating_supply: None,
            self_reported_market_cap: None,
            tvl_ratio: None,
            quote,
        }
    }

    #[googletest::test]
    fn order_asset_and_currency_quotes_chronologically_by_last_updated_succeeds()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 3, 12, 0, 0)
            .single()
            .ok_or("invalid earlier timestamp")?;
        let t2 = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("invalid later timestamp")?;

        let earlier_currency = sample_currency_quote(Some(t1), Some(Decimal::from(90_000)));
        let later_currency = sample_currency_quote(Some(t2), Some(Decimal::from(80_000)));
        assert_that!(&earlier_currency, lt(&later_currency));

        let without_timestamp = sample_asset_quote(None, 999, "ZZZ", BTreeMap::new());
        let earlier_high_id = sample_asset_quote(
            Some(t1),
            500,
            "ZZZ",
            BTreeMap::from([("USD".to_string(), earlier_currency)]),
        );
        let later_low_id = sample_asset_quote(
            Some(t2),
            1,
            "AAA",
            BTreeMap::from([("USD".to_string(), later_currency.clone())]),
        );
        let later_higher_id = sample_asset_quote(
            Some(t2),
            2,
            "AAA",
            BTreeMap::from([("USD".to_string(), later_currency)]),
        );

        assert_that!(&without_timestamp, lt(&earlier_high_id));
        assert_that!(&earlier_high_id, lt(&later_low_id));
        assert_that!(&later_low_id, lt(&later_higher_id));

        let ordered_set = BTreeSet::from([
            later_higher_id.clone(),
            earlier_high_id.clone(),
            later_low_id.clone(),
            without_timestamp.clone(),
            earlier_high_id.clone(),
        ]);
        let ordered: Vec<_> = ordered_set.into_iter().collect();
        assert_that!(
            &ordered,
            eq(&vec![
                without_timestamp,
                earlier_high_id,
                later_low_id,
                later_higher_id,
            ])
        );
        Ok(())
    }

    #[googletest::test]
    fn serialize_coinmarketcap_quotes_produces_deterministic_key_order()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let ts = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("invalid timestamp")?;

        let quote_map = BTreeMap::from([
            (
                "USD".to_string(),
                sample_currency_quote(Some(ts), Some(Decimal::from(84_000))),
            ),
            (
                "CHF".to_string(),
                sample_currency_quote(Some(ts), Some(Decimal::from(74_000))),
            ),
            (
                "EUR".to_string(),
                sample_currency_quote(Some(ts), Some(Decimal::from(77_000))),
            ),
        ]);

        let btc = sample_asset_quote(Some(ts), 1, "BTC", quote_map);
        let eth = sample_asset_quote(Some(ts), 1027, "ETH", BTreeMap::new());
        let sol = sample_asset_quote(Some(ts), 5426, "SOL", BTreeMap::new());

        let response = CoinmarketcapQuotesResponse {
            status: CoinmarketcapStatus {
                timestamp: ts,
                error_code: 0,
                error_message: None,
                elapsed: 10,
                credit_count: 1,
                notice: None,
            },
            data: BTreeMap::from([
                ("SOL".to_string(), vec![sol]),
                ("BTC".to_string(), vec![btc]),
                ("ETH".to_string(), vec![eth]),
            ]),
        };

        let serialized = serde_json::to_string(&response)?;

        let chf_pos = serialized.find("\"CHF\"").ok_or("missing CHF key")?;
        let eur_pos = serialized.find("\"EUR\"").ok_or("missing EUR key")?;
        let usd_pos = serialized.find("\"USD\"").ok_or("missing USD key")?;
        assert_that!(chf_pos, lt(eur_pos));
        assert_that!(eur_pos, lt(usd_pos));

        let btc_pos = serialized.find("\"BTC\":[").ok_or("missing BTC key")?;
        let eth_pos = serialized.find("\"ETH\":[").ok_or("missing ETH key")?;
        let sol_pos = serialized.find("\"SOL\":[").ok_or("missing SOL key")?;
        assert_that!(btc_pos, lt(eth_pos));
        assert_that!(eth_pos, lt(sol_pos));

        let roundtrip: CoinmarketcapQuotesResponse = serde_json::from_str(&serialized)?;
        assert_that!(&roundtrip, eq(&response));
        Ok(())
    }

    #[googletest::test]
    fn deserialize_currency_quote_preserves_high_precision_json_numbers()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let json = r#"{
            "last_updated": "2025-04-04T12:00:00Z",
            "price": 84250.123456789012345678,
            "volume_24h": 12345678901234567890.12345,
            "percent_change_24h": 1.234567890123456789e-5
        }"#;

        let quote: CoinmarketcapCurrencyQuote = serde_json::from_str(json)?;
        assert_that!(
            quote.price.map(|d| d.to_string()).as_deref(),
            some(eq("84250.123456789012345678"))
        );
        assert_that!(
            quote.volume_24h.map(|d| d.to_string()).as_deref(),
            some(eq("12345678901234567890.12345"))
        );
        assert_that!(
            quote.percent_change_24h.map(|d| d.to_string()).as_deref(),
            some(eq("0.00001234567890123456789"))
        );
        Ok(())
    }
}
