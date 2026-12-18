use crate::types::{CachePolicy, OxrEndpointKind};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

/// Query parameters for cached Marketstack EOD data.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct MarketstackCacheQuery {
    /// One or more ticker symbols to query together as an explicit batch.
    pub symbols: Vec<String>,
    /// Optional exchange MIC filter (e.g., `"XNAS"`).
    pub exchange: Option<String>,
    /// Optional inclusive start date.
    pub date_from: Option<NaiveDate>,
    /// Optional inclusive end date.
    pub date_to: Option<NaiveDate>,
    /// Caching and throttling policy for this query.
    #[serde(default)]
    pub policy: CachePolicy,
    /// Optional point-in-time (`as-of`) cutoff; forces offline bitemporal reconstruction.
    pub as_of: Option<DateTime<Utc>>,
}

impl MarketstackCacheQuery {
    /// Creates a new [`MarketstackCacheQuery`] for the given batch of symbols.
    #[must_use]
    pub fn new<I, S>(symbols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            symbols: symbols.into_iter().map(Into::into).collect(),
            exchange: None,
            date_from: None,
            date_to: None,
            policy: CachePolicy::CacheOrFetch,
            as_of: None,
        }
    }

    /// Filters by exchange MIC.
    #[must_use]
    pub fn with_exchange(mut self, exchange: impl Into<String>) -> Self {
        self.exchange = Some(exchange.into());
        self
    }

    /// Sets the inclusive start date.
    #[must_use]
    pub const fn with_date_from(mut self, date_from: NaiveDate) -> Self {
        self.date_from = Some(date_from);
        self
    }

    /// Sets the inclusive end date.
    #[must_use]
    pub const fn with_date_to(mut self, date_to: NaiveDate) -> Self {
        self.date_to = Some(date_to);
        self
    }

    /// Sets the cache policy.
    #[must_use]
    pub const fn with_policy(mut self, policy: CachePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Sets an `as-of` point-in-time cutoff.
    #[must_use]
    pub const fn with_as_of(mut self, as_of: DateTime<Utc>) -> Self {
        self.as_of = Some(as_of);
        self
    }
}

/// Query parameters for cached CoinMarketCap quote snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct CoinmarketcapCacheQuery {
    /// Cryptocurrency ticker symbols to query as an explicit batch.
    pub symbols: Vec<String>,
    /// Optional target conversion currencies for upstream fetches (defaults to config if empty).
    #[serde(default)]
    pub convert: Vec<String>,
    /// Optional inclusive start timestamp for snapshot history.
    pub from: Option<DateTime<Utc>>,
    /// Optional inclusive end timestamp for snapshot history.
    pub to: Option<DateTime<Utc>>,
    /// Caching and throttling policy for this query.
    #[serde(default)]
    pub policy: CachePolicy,
    /// Optional point-in-time (`as-of`) cutoff; forces offline bitemporal reconstruction.
    pub as_of: Option<DateTime<Utc>>,
}

impl CoinmarketcapCacheQuery {
    /// Creates a new [`CoinmarketcapCacheQuery`] for the given symbols.
    #[must_use]
    pub fn new<I, S>(symbols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            symbols: symbols.into_iter().map(Into::into).collect(),
            convert: Vec::new(),
            from: None,
            to: None,
            policy: CachePolicy::CacheOrFetch,
            as_of: None,
        }
    }

    /// Sets conversion currencies requested when fetching upstream.
    #[must_use]
    pub fn with_convert<I, S>(mut self, convert: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.convert = convert.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the inclusive start timestamp.
    #[must_use]
    pub const fn with_from(mut self, from: DateTime<Utc>) -> Self {
        self.from = Some(from);
        self
    }

    /// Sets the inclusive end timestamp.
    #[must_use]
    pub const fn with_to(mut self, to: DateTime<Utc>) -> Self {
        self.to = Some(to);
        self
    }

    /// Sets the cache policy.
    #[must_use]
    pub const fn with_policy(mut self, policy: CachePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Sets an `as-of` point-in-time cutoff.
    #[must_use]
    pub const fn with_as_of(mut self, as_of: DateTime<Utc>) -> Self {
        self.as_of = Some(as_of);
        self
    }
}

/// Query parameters for cached OpenExchangeRates snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct OxrCacheQuery {
    /// Base currency code (defaults to `"USD"`).
    pub base: String,
    /// Optional subset of target currency symbols to project on read; upstream fetches always
    /// request the unfiltered full sheet including alternative currencies.
    #[serde(default)]
    pub symbols: Vec<String>,
    /// Optional inclusive start date.
    pub date_from: Option<NaiveDate>,
    /// Optional inclusive end date.
    pub date_to: Option<NaiveDate>,
    /// Optional filter restricting reads to `Latest` or `Historical` snapshots.
    pub endpoint_kind: Option<OxrEndpointKind>,
    /// Caching and throttling policy for this query.
    #[serde(default)]
    pub policy: CachePolicy,
    /// Optional point-in-time (`as-of`) cutoff; forces offline bitemporal reconstruction.
    pub as_of: Option<DateTime<Utc>>,
}

impl Default for OxrCacheQuery {
    fn default() -> Self {
        Self::new()
    }
}

impl OxrCacheQuery {
    /// Creates a new [`OxrCacheQuery`] with `"USD"` base currency.
    #[must_use]
    pub fn new() -> Self {
        Self {
            base: "USD".to_string(),
            symbols: Vec::new(),
            date_from: None,
            date_to: None,
            endpoint_kind: None,
            policy: CachePolicy::CacheOrFetch,
            as_of: None,
        }
    }

    /// Overrides the base currency code.
    #[must_use]
    pub fn with_base(mut self, base: impl Into<String>) -> Self {
        self.base = base.into();
        self
    }

    /// Restricts returned rate maps on read to the specified currency codes.
    #[must_use]
    pub fn with_symbols<I, S>(mut self, symbols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.symbols = symbols.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the inclusive start date.
    #[must_use]
    pub const fn with_date_from(mut self, date_from: NaiveDate) -> Self {
        self.date_from = Some(date_from);
        self
    }

    /// Sets the inclusive end date.
    #[must_use]
    pub const fn with_date_to(mut self, date_to: NaiveDate) -> Self {
        self.date_to = Some(date_to);
        self
    }

    /// Restricts the query to a specific OXR endpoint kind.
    #[must_use]
    pub const fn with_endpoint_kind(mut self, endpoint_kind: OxrEndpointKind) -> Self {
        self.endpoint_kind = Some(endpoint_kind);
        self
    }

    /// Sets the cache policy.
    #[must_use]
    pub const fn with_policy(mut self, policy: CachePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Sets an `as-of` point-in-time cutoff.
    #[must_use]
    pub const fn with_as_of(mut self, as_of: DateTime<Utc>) -> Self {
        self.as_of = Some(as_of);
        self
    }
}

/// Query parameters for imported offline CSV sources (`Xetra` and `Investing.com`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CsvCacheQuery {
    /// Caller-assigned opaque source key (such as symbol or ISIN).
    pub source_key: String,
    /// Optional inclusive start date.
    pub date_from: Option<NaiveDate>,
    /// Optional inclusive end date.
    pub date_to: Option<NaiveDate>,
    /// Optional point-in-time (`as-of`) cutoff.
    pub as_of: Option<DateTime<Utc>>,
}

impl CsvCacheQuery {
    /// Creates a new [`CsvCacheQuery`] for `source_key`.
    #[must_use]
    pub fn new(source_key: impl Into<String>) -> Self {
        Self {
            source_key: source_key.into(),
            date_from: None,
            date_to: None,
            as_of: None,
        }
    }

    /// Sets the inclusive start date.
    #[must_use]
    pub const fn with_date_from(mut self, date_from: NaiveDate) -> Self {
        self.date_from = Some(date_from);
        self
    }

    /// Sets the inclusive end date.
    #[must_use]
    pub const fn with_date_to(mut self, date_to: NaiveDate) -> Self {
        self.date_to = Some(date_to);
        self
    }

    /// Sets an `as-of` point-in-time cutoff.
    #[must_use]
    pub const fn with_as_of(mut self, as_of: DateTime<Utc>) -> Self {
        self.as_of = Some(as_of);
        self
    }
}

/// Provenance metadata supplied when importing historical provider records.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ImportMetadata {
    /// Explicit UTC timestamp recording when the imported observations were captured.
    pub recorded_at: DateTime<Utc>,
    /// Optional provenance label (such as a filename or migration identifier).
    pub provenance: Option<String>,
}

impl ImportMetadata {
    /// Creates [`ImportMetadata`] with the given `recorded_at` timestamp.
    #[must_use]
    pub const fn new(recorded_at: DateTime<Utc>) -> Self {
        Self {
            recorded_at,
            provenance: None,
        }
    }

    /// Attaches an optional provenance label.
    #[must_use]
    pub fn with_provenance(mut self, provenance: impl Into<String>) -> Self {
        self.provenance = Some(provenance.into());
        self
    }
}

/// Summary returned after an idempotent historical import batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct ImportReport {
    /// `fetches.fetch_id` assigned to this import batch.
    pub fetch_id: i64,
    /// Number of newly created distinct observation versions.
    pub inserted_versions: usize,
    /// Number of records deduplicated against existing identical versions.
    pub deduplicated_records: usize,
}
