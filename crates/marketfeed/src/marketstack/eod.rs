use crate::pagination::{PageLimit, PaginationMeta, SortOrder};
use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Request parameters for querying Marketstack's `/v2/eod` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MarketstackEodRequest {
    /// One or more ticker symbols to query (e.g. `["AAPL", "MSFT"]`).
    pub symbols: Vec<String>,
    /// Optional pagination limit (`Items`, `Pages`, or `All`).
    pub limit: Option<PageLimit>,
    /// Optional chronological sort order (`Asc` or `Desc`).
    pub sort: Option<SortOrder>,
    /// Optional inclusive start date (`YYYY-MM-DD`).
    pub date_from: Option<NaiveDate>,
    /// Optional inclusive end date (`YYYY-MM-DD`).
    pub date_to: Option<NaiveDate>,
    /// Optional exchange MIC or identifier filter (e.g. `"XNAS"`).
    pub exchange: Option<String>,
}

impl MarketstackEodRequest {
    /// Creates a new [`MarketstackEodRequest`] for the given ticker symbols.
    #[must_use]
    pub fn new<I, S>(symbols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            symbols: symbols.into_iter().map(Into::into).collect(),
            limit: None,
            sort: None,
            date_from: None,
            date_to: None,
            exchange: None,
        }
    }

    /// Sets the pagination limit strategy.
    #[must_use]
    pub const fn with_limit(mut self, limit: PageLimit) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Sets the sort order (`Asc` or `Desc`).
    #[must_use]
    pub const fn with_sort(mut self, sort: SortOrder) -> Self {
        self.sort = Some(sort);
        self
    }

    /// Sets the inclusive start date (`date_from`).
    #[must_use]
    pub const fn with_date_from(mut self, date_from: NaiveDate) -> Self {
        self.date_from = Some(date_from);
        self
    }

    /// Sets the inclusive end date (`date_to`).
    #[must_use]
    pub const fn with_date_to(mut self, date_to: NaiveDate) -> Self {
        self.date_to = Some(date_to);
        self
    }

    /// Sets the exchange filter (e.g. `"XNAS"`).
    #[must_use]
    pub fn with_exchange(mut self, exchange: impl Into<String>) -> Self {
        self.exchange = Some(exchange.into());
        self
    }
}

/// Single end-of-day (EOD) market data record returned by Marketstack `/v2/eod`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct MarketstackEodEntry {
    /// Trading session timestamp in UTC.
    pub date: DateTime<Utc>,
    /// Unadjusted opening price.
    #[serde(default)]
    pub open: Option<Decimal>,
    /// Split- and dividend-adjusted opening price.
    #[serde(default)]
    pub adj_open: Option<Decimal>,
    /// Unadjusted closing price.
    #[serde(default)]
    pub close: Option<Decimal>,
    /// Split- and dividend-adjusted closing price.
    #[serde(default)]
    pub adj_close: Option<Decimal>,
    /// Unadjusted session high price.
    #[serde(default)]
    pub high: Option<Decimal>,
    /// Split- and dividend-adjusted session high price.
    #[serde(default)]
    pub adj_high: Option<Decimal>,
    /// Unadjusted session low price.
    #[serde(default)]
    pub low: Option<Decimal>,
    /// Split- and dividend-adjusted session low price.
    #[serde(default)]
    pub adj_low: Option<Decimal>,
    /// Unadjusted trading volume.
    #[serde(default)]
    pub volume: Option<Decimal>,
    /// Split-adjusted trading volume.
    #[serde(default)]
    pub adj_volume: Option<Decimal>,
    /// Split factor applied on this session date, if provided.
    #[serde(default)]
    pub split_factor: Option<Decimal>,
    /// Cash dividend distributed on this session date, if provided.
    #[serde(default)]
    pub dividend: Option<Decimal>,
    /// Security or company display name.
    #[serde(default)]
    pub name: Option<String>,
    /// Ticker symbol (e.g. `"AAPL"`).
    pub symbol: String,
    /// Market identifier code (MIC) of the exchange (e.g. `"XNAS"`).
    pub exchange: String,
    /// Short exchange code (e.g. `"NASDAQ"`).
    #[serde(default)]
    pub exchange_code: Option<String>,
    /// Security asset class (e.g. `"Stock"`).
    #[serde(default)]
    pub asset_type: Option<String>,
    /// ISO currency code in which prices are quoted (e.g. `"USD"`).
    #[serde(default)]
    pub price_currency: Option<String>,
}

/// Paginated response envelope returned by Marketstack `/v2/eod`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct MarketstackEodResponse {
    /// Pagination metadata for the returned page.
    pub pagination: PaginationMeta,
    /// EOD entries contained in the current page.
    pub data: Vec<MarketstackEodEntry>,
}

/// Indicates whether a paginated fetch retrieved all available items or stopped at the configured
/// page limit / safety ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PaginationCompletion {
    /// All pages reported by the server were retrieved.
    Complete,
    /// Additional pages remained when the configured page limit or safety ceiling was reached.
    LimitReached,
}

/// Result of a paginated Marketstack `/v2/eod` fetch including upstream request accounting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct MarketstackEodFetch {
    /// Concatenated EOD entries across all retrieved pages.
    pub entries: Vec<MarketstackEodEntry>,
    /// Number of upstream HTTP requests sent to satisfy the query.
    pub requests_sent: u32,
    /// Whether all pages were retrieved or pagination stopped at the configured limit.
    pub completion: PaginationCompletion,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Days;
    use googletest::prelude::*;
    use std::str::FromStr;

    #[googletest::test]
    fn eod_entry_deserializes_nullable_ohlcv_and_serializes_utc_z_timestamp()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let marketstack_json = r#"{
            "date": "2025-08-20T00:00:00+0000",
            "open": null,
            "adj_open": null,
            "close": 190.15,
            "adj_close": null,
            "high": null,
            "adj_high": null,
            "low": null,
            "adj_low": null,
            "volume": null,
            "adj_volume": null,
            "split_factor": null,
            "dividend": null,
            "name": "BAR_NAME",
            "symbol": "BAR",
            "exchange": "XNYS",
            "exchange_code": "NYSE",
            "asset_type": null,
            "price_currency": "USD"
        }"#;

        let entry: MarketstackEodEntry = serde_json::from_str(marketstack_json)?;
        assert_that!(entry.open, none());
        assert_that!(entry.high, none());
        assert_that!(entry.low, none());
        assert_that!(entry.volume, none());
        assert_that!(entry.close, some(eq(Decimal::from_str("190.15")?)));

        let serialized = serde_json::to_string(&entry)?;
        assert_that!(&serialized, contains_substring("\"2025-08-20T00:00:00Z\""));

        let roundtrip: MarketstackEodEntry = serde_json::from_str(&serialized)?;
        assert_that!(&roundtrip, eq(&entry));

        let earlier_date = entry
            .date
            .checked_sub_days(Days::new(1))
            .ok_or("invalid earlier date")?;
        let earlier = MarketstackEodEntry {
            date: earlier_date,
            ..entry.clone()
        };
        assert_that!(&earlier, lt(&entry));
        Ok(())
    }

    #[googletest::test]
    fn deserialize_eod_entry_preserves_arbitrary_decimal_precision_and_scale()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let json = r#"{
            "date": "2025-08-20T00:00:00+0000",
            "open": 190.10,
            "close": 12345678901234567890.12345678,
            "dividend": 5.06e-6,
            "split_factor": 1.333333333333333333333333333,
            "symbol": "PREC",
            "exchange": "XNAS"
        }"#;

        let entry: MarketstackEodEntry = serde_json::from_str(json)?;
        assert_that!(
            entry.open.map(|d| d.to_string()).as_deref(),
            some(eq("190.10"))
        );
        assert_that!(
            entry.close.map(|d| d.to_string()).as_deref(),
            some(eq("12345678901234567890.12345678"))
        );
        assert_that!(entry.dividend, some(eq(Decimal::from_str("0.00000506")?)));
        assert_that!(
            entry.split_factor.map(|d| d.to_string()).as_deref(),
            some(eq("1.333333333333333333333333333"))
        );

        let serialized = serde_json::to_string(&entry)?;
        assert_that!(
            &serialized,
            contains_substring("\"12345678901234567890.12345678\"")
        );
        let roundtrip: MarketstackEodEntry = serde_json::from_str(&serialized)?;
        assert_that!(&roundtrip, eq(&entry));
        Ok(())
    }
}
