use crate::error::CacheError;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, Display, EnumString};

/// Identifies a market data source supported by `marketfeed-cache`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    AsRefStr,
    Display,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ProviderKind {
    /// Marketstack REST API (`/v2/eod`).
    Marketstack,
    /// CoinMarketCap Pro REST API (`/v2/cryptocurrency/quotes/latest`).
    Coinmarketcap,
    /// OpenExchangeRates REST API (`/api/latest.json` and `/api/historical/*.json`).
    Oxr,
    /// Deutsche Börse / Xetra historical CSV exports.
    Xetra,
    /// Investing.com historical CSV exports.
    Investing,
}

/// Indicates whether a stored record originated from a live upstream API call or a manual import.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    AsRefStr,
    Display,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum RecordOrigin {
    /// Retrieved from a live upstream provider endpoint.
    LiveFetch,
    /// Ingested through a generic historical import API.
    Import,
}

/// Outcome recorded for an entry in the immutable `fetches` audit log.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    AsRefStr,
    Display,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum FetchOutcome {
    /// Request or import completed successfully.
    Success,
    /// Upstream provider rejected the request with a rate-limit / HTTP 429 response.
    RateLimited,
    /// Upstream request failed with a transport, server, or decoding error.
    Error,
}

/// Distinguishes OpenExchangeRates `/api/latest.json` snapshots from `/api/historical/{date}.json`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    AsRefStr,
    Display,
    EnumString,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum OxrEndpointKind {
    /// Snapshot from `/api/latest.json`.
    Latest,
    /// Closed daily snapshot from `/api/historical/{date}.json`.
    Historical,
}

/// Controls whether an explicit cache update checks freshness before calling upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshMode {
    /// Fetch upstream only when the target scope is missing or stale.
    #[default]
    IfStale,
    /// Bypass freshness checks and fetch upstream (still respecting throttling and backoff).
    Force,
}

/// Freshness state of a covered span relative to the configured freshness policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FreshnessStatus {
    /// Span satisfies the configured freshness rule.
    Fresh,
    /// Span has aged past the configured freshness cutoff.
    Stale {
        /// Timestamp when the span became stale.
        stale_since: DateTime<Utc>,
    },
}

/// Inclusive calendar date interval (`start <= end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
pub struct DateRange {
    /// Inclusive start date.
    pub start: NaiveDate,
    /// Inclusive end date.
    pub end: NaiveDate,
}

impl DateRange {
    /// Constructs a validated inclusive [`DateRange`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidDateRange`] if `start > end`.
    pub fn new(start: NaiveDate, end: NaiveDate) -> Result<Self, CacheError> {
        if start > end {
            return Err(CacheError::InvalidDateRange { start, end });
        }
        Ok(Self { start, end })
    }
}

/// Inclusive UTC timestamp interval (`start <= end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
pub struct TimestampRange {
    /// Inclusive start timestamp.
    pub start: DateTime<Utc>,
    /// Inclusive end timestamp.
    pub end: DateTime<Utc>,
}

impl TimestampRange {
    /// Constructs a validated inclusive [`TimestampRange`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidTimestampRange`] if `start > end`.
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<Self, CacheError> {
        if start > end {
            return Err(CacheError::InvalidTimestampRange { start, end });
        }
        Ok(Self { start, end })
    }
}

/// Time interval expressed either at calendar-day granularity or exact UTC timestamp granularity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize)]
#[serde(tag = "granularity", rename_all = "snake_case")]
pub enum TimeSpan {
    /// Inclusive calendar-date range.
    Dates(DateRange),
    /// Inclusive UTC timestamp range.
    Timestamps(TimestampRange),
}

/// A canonical, non-overlapping covered span with freshness metadata.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CoverageSpan {
    /// Covered time interval.
    pub span: TimeSpan,
    /// Latest fetch timestamp that confirmed this covered span.
    pub fetched_at: DateTime<Utc>,
    /// Whether this span is fresh or stale relative to the evaluation timestamp.
    pub freshness: FreshnessStatus,
}

/// A canonical, non-overlapping uncovered span within a requested query range.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CacheGap {
    /// Uncovered time interval.
    pub span: TimeSpan,
}

/// A single lossless provider observation paired with its cache provenance.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CachedRecord<T> {
    /// Untransformed provider record from `marketfeed`.
    pub value: T,
    /// UTC timestamp when this version was first fetched or imported.
    pub fetched_at: DateTime<Utc>,
    /// Whether this record came from a live upstream fetch or an import.
    pub origin: RecordOrigin,
}

/// Structured wire-ready envelope returned by read-only cache queries.
///
/// `records`, `coverage`, and `gaps` are chronologically ordered, with `coverage` and `gaps`
/// normalized to non-overlapping spans.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct CacheResult<T> {
    /// Lossless cached observations matching the query, ordered chronologically.
    pub records: Vec<CachedRecord<T>>,
    /// Canonical non-overlapping covered spans with freshness metadata.
    pub coverage: Vec<CoverageSpan>,
    /// Canonical non-overlapping uncovered spans within the requested range.
    pub gaps: Vec<CacheGap>,
}

impl<T> CacheResult<T> {
    /// Returns `true` if any covered span in this result is stale.
    #[must_use]
    pub fn has_stale_data(&self) -> bool {
        self.coverage
            .iter()
            .any(|span| matches!(span.freshness, FreshnessStatus::Stale { .. }))
    }

    /// Returns `true` if any requested span is uncovered in the cache.
    #[must_use]
    pub fn has_gaps(&self) -> bool {
        !self.gaps.is_empty()
    }
}

/// Strongly typed request metadata persisted in `fetches.request_json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FetchRequestMeta {
    /// Batched single-page Marketstack recent EOD update.
    MarketstackRecent {
        /// Symbols requested in the batch.
        symbols: Vec<String>,
    },
    /// Marketstack historical backfill or full-history reload.
    MarketstackHistory {
        /// Target symbol.
        symbol: String,
        /// Optional bounded date range (`None` for full-history reload).
        range: Option<DateRange>,
    },
    /// Batched CoinMarketCap latest quote snapshot fetch.
    CoinmarketcapLatest {
        /// Symbols requested in the batch.
        symbols: Vec<String>,
        /// Target conversion currencies.
        convert: Vec<String>,
    },
    /// OpenExchangeRates unfiltered `/api/latest.json` fetch.
    OxrLatest {
        /// Base currency code.
        base: String,
    },
    /// OpenExchangeRates unfiltered `/api/historical/{date}.json` fetch.
    OxrHistorical {
        /// Base currency code.
        base: String,
        /// Historical date requested.
        date: NaiveDate,
    },
    /// Generic historical data import batch.
    Import {
        /// Optional source key (used by offline CSV formats).
        source_key: Option<String>,
        /// Optional OXR endpoint kind (used by OXR imports).
        oxr_endpoint_kind: Option<OxrEndpointKind>,
        /// Number of records supplied in the import batch.
        count: usize,
    },
}

/// Immutable audit row from the SQLite `fetches` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct FetchRecord {
    /// Monotonic SQLite primary key for this fetch or import batch.
    pub fetch_id: i64,
    /// Provider targeted by this fetch or import.
    pub provider: ProviderKind,
    /// Logical endpoint or operation identifier.
    pub endpoint: String,
    /// Whether this record came from a live upstream fetch or an import.
    pub origin: RecordOrigin,
    /// UTC timestamp when the fetch or import was recorded.
    pub fetched_at: DateTime<Utc>,
    /// Strongly typed request or import metadata.
    pub request: FetchRequestMeta,
    /// Outcome of the attempt (`Success`, `RateLimited`, or `Error`).
    pub outcome: FetchOutcome,
    /// Optional error message when `outcome != FetchOutcome::Success`.
    pub error_message: Option<String>,
    /// Provider-native quota cost charged (0 for imports).
    pub cost_units: u64,
    /// Number of observations associated with this fetch or import.
    pub row_count: u64,
    /// Optional caller-supplied provenance label.
    pub provenance: Option<String>,
}

/// Complete bitemporal version metadata for an observation returned by audit queries.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ObservationVersion<T> {
    /// Internal SQLite row identifier for this observation version.
    pub observation_id: i64,
    /// UTC timestamp when this distinct payload was first observed.
    pub first_fetched_at: DateTime<Utc>,
    /// Latest UTC timestamp when an identical payload was re-confirmed.
    pub last_confirmed_at: DateTime<Utc>,
    /// Whether this observation version originated from a live fetch or import.
    pub origin: RecordOrigin,
    /// Lossless provider payload.
    pub value: T,
}

/// Provenance metadata supplied when importing historical provider records.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ImportMetadata {
    /// Explicit UTC timestamp recording when the imported observations were captured.
    pub recorded_at: DateTime<Utc>,
    /// Optional provenance label (such as a filename or migration tag).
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

/// Outcome of an explicit cache update call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum UpdateStatus {
    /// All requested targets were already fresh/covered; zero upstream calls made.
    UpToDate,
    /// Upstream fetch(es) completed for all needed targets.
    Updated,
    /// Update was blocked or cut short by a quota limit or quota reserve.
    QuotaExceeded {
        /// Earliest UTC timestamp when quota is expected to be available again, if known.
        retry_after: Option<DateTime<Utc>>,
    },
    /// Update was skipped because the provider is in persistent failure backoff.
    BackoffActive {
        /// Earliest UTC timestamp when retries are allowed again.
        retry_after: DateTime<Utc>,
    },
}

/// Structured summary returned by explicit `update_*` operations.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct UpdateReport {
    /// High-level outcome of the update attempt.
    pub status: UpdateStatus,
    /// Total upstream HTTP requests / provider cost units spent during this call.
    pub cost_units: u64,
    /// Newly created distinct observation versions.
    pub inserted_versions: usize,
    /// Unchanged observations deduplicated against existing versions.
    pub deduplicated_records: usize,
    /// Any date/timestamp ranges left uncovered (e.g., when quota stopped a multi-day update).
    pub remaining_gaps: Vec<CacheGap>,
}

impl UpdateReport {
    pub(crate) const fn up_to_date() -> Self {
        Self {
            status: UpdateStatus::UpToDate,
            cost_units: 0,
            inserted_versions: 0,
            deduplicated_records: 0,
            remaining_gaps: Vec::new(),
        }
    }

    pub(crate) const fn blocked(status: UpdateStatus, remaining_gaps: Vec<CacheGap>) -> Self {
        Self {
            status,
            cost_units: 0,
            inserted_versions: 0,
            deduplicated_records: 0,
            remaining_gaps,
        }
    }

    pub(crate) const fn from_import(cost_units: u64, report: ImportReport) -> Self {
        Self {
            status: UpdateStatus::Updated,
            cost_units,
            inserted_versions: report.inserted_versions,
            deduplicated_records: report.deduplicated_records,
            remaining_gaps: Vec::new(),
        }
    }
}

/// Utilities for normalizing coverage and gap spans into canonical, sorted, non-overlapping form.
pub(crate) struct SpanNormalizer;

impl SpanNormalizer {
    #[must_use]
    pub(crate) fn normalize_coverage(mut spans: Vec<CoverageSpan>) -> Vec<CoverageSpan> {
        spans.sort_by(|a, b| {
            a.span
                .cmp(&b.span)
                .then_with(|| a.fetched_at.cmp(&b.fetched_at))
        });

        let mut merged: Vec<CoverageSpan> = Vec::with_capacity(spans.len());
        for span in spans {
            if let Some(last) = merged.last_mut()
                && last.freshness == span.freshness
                && let Some(combined) = Self::try_merge_spans(last.span, span.span)
            {
                last.span = combined;
                if span.fetched_at > last.fetched_at {
                    last.fetched_at = span.fetched_at;
                }
                continue;
            }
            merged.push(span);
        }
        merged
    }

    #[must_use]
    pub(crate) fn normalize_gaps(mut gaps: Vec<CacheGap>) -> Vec<CacheGap> {
        gaps.sort();
        let mut merged: Vec<CacheGap> = Vec::with_capacity(gaps.len());
        for gap in gaps {
            if let Some(last) = merged.last_mut()
                && let Some(combined) = Self::try_merge_spans(last.span, gap.span)
            {
                last.span = combined;
                continue;
            }
            merged.push(gap);
        }
        merged
    }

    #[must_use]
    pub(crate) fn uncovered_date_ranges(
        requested: DateRange,
        mut covered: Vec<DateRange>,
    ) -> Vec<DateRange> {
        covered.sort();
        let mut cursor = requested.start;
        let mut missing = Vec::new();

        for span in covered {
            if span.end < cursor {
                continue;
            }
            if span.start > requested.end {
                break;
            }
            if span.start > cursor
                && let Some(gap_end) = span.start.pred_opt()
            {
                let clamped_end = gap_end.min(requested.end);
                if cursor <= clamped_end {
                    missing.push(DateRange {
                        start: cursor,
                        end: clamped_end,
                    });
                }
            }
            let Some(next_day) = span.end.succ_opt() else {
                return missing;
            };
            cursor = cursor.max(next_day);
            if cursor > requested.end {
                return missing;
            }
        }

        if cursor <= requested.end {
            missing.push(DateRange {
                start: cursor,
                end: requested.end,
            });
        }

        missing
    }

    fn try_merge_spans(a: TimeSpan, b: TimeSpan) -> Option<TimeSpan> {
        match (a, b) {
            (TimeSpan::Dates(da), TimeSpan::Dates(db)) => {
                let adjacent = da.end.succ_opt().is_some_and(|next| db.start <= next);
                if adjacent && da.start <= db.end {
                    Some(TimeSpan::Dates(DateRange {
                        start: da.start.min(db.start),
                        end: da.end.max(db.end),
                    }))
                } else {
                    None
                }
            }
            (TimeSpan::Timestamps(ta), TimeSpan::Timestamps(tb)) => {
                if tb.start <= ta.end && ta.start <= tb.end {
                    Some(TimeSpan::Timestamps(TimestampRange {
                        start: ta.start.min(tb.start),
                        end: ta.end.max(tb.end),
                    }))
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use googletest::prelude::*;
    use std::str::FromStr;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn parse_and_format_strum_db_enums_roundtrips() -> Result<(), Box<dyn std::error::Error>> {
        assert_that!(ProviderKind::Marketstack.as_ref(), eq("marketstack"));
        assert_that!(
            ProviderKind::from_str("coinmarketcap")?,
            eq(ProviderKind::Coinmarketcap)
        );
        assert_that!(RecordOrigin::LiveFetch.as_ref(), eq("live_fetch"));
        assert_that!(RecordOrigin::from_str("import")?, eq(RecordOrigin::Import));
        assert_that!(FetchOutcome::RateLimited.as_ref(), eq("rate_limited"));
        assert_that!(
            OxrEndpointKind::from_str("historical")?,
            eq(OxrEndpointKind::Historical)
        );
        Ok(())
    }

    #[googletest::test]
    fn compute_uncovered_date_ranges_identifies_head_middle_and_tail_gaps()
    -> Result<(), Box<dyn std::error::Error>> {
        let req = DateRange::new(d(2025, 4, 1)?, d(2025, 4, 10)?)?;
        let covered = vec![
            DateRange::new(d(2025, 4, 3)?, d(2025, 4, 4)?)?,
            DateRange::new(d(2025, 4, 7)?, d(2025, 4, 8)?)?,
        ];

        let missing = SpanNormalizer::uncovered_date_ranges(req, covered);
        assert_that!(
            &missing,
            eq(&vec![
                DateRange::new(d(2025, 4, 1)?, d(2025, 4, 2)?)?,
                DateRange::new(d(2025, 4, 5)?, d(2025, 4, 6)?)?,
                DateRange::new(d(2025, 4, 9)?, d(2025, 4, 10)?)?,
            ])
        );
        Ok(())
    }

    #[googletest::test]
    fn normalize_coverage_merges_adjacent_spans_with_matching_freshness()
    -> Result<(), Box<dyn std::error::Error>> {
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 4, 10, 0, 0)
            .single()
            .ok_or("t1")?;
        let t2 = Utc
            .with_ymd_and_hms(2025, 4, 5, 10, 0, 0)
            .single()
            .ok_or("t2")?;
        let merged = SpanNormalizer::normalize_coverage(vec![
            CoverageSpan {
                span: TimeSpan::Dates(DateRange::new(d(2025, 4, 3)?, d(2025, 4, 4)?)?),
                fetched_at: t2,
                freshness: FreshnessStatus::Fresh,
            },
            CoverageSpan {
                span: TimeSpan::Dates(DateRange::new(d(2025, 4, 1)?, d(2025, 4, 2)?)?),
                fetched_at: t1,
                freshness: FreshnessStatus::Fresh,
            },
        ]);

        assert_that!(merged.len(), eq(1));
        let only = merged.first().ok_or("missing span")?;
        assert_that!(
            only.span,
            eq(TimeSpan::Dates(DateRange::new(
                d(2025, 4, 1)?,
                d(2025, 4, 4)?
            )?))
        );
        assert_that!(only.fetched_at, eq(t2));
        Ok(())
    }

    #[googletest::test]
    fn reject_inverted_date_and_timestamp_ranges() -> Result<(), Box<dyn std::error::Error>> {
        assert_that!(
            DateRange::new(d(2025, 4, 10)?, d(2025, 4, 1)?),
            err(pat!(CacheError::InvalidDateRange { .. }))
        );
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 2, 0, 0, 0)
            .single()
            .ok_or("t1")?;
        let t2 = Utc
            .with_ymd_and_hms(2025, 4, 1, 0, 0, 0)
            .single()
            .ok_or("t2")?;
        assert_that!(
            TimestampRange::new(t1, t2),
            err(pat!(CacheError::InvalidTimestampRange { .. }))
        );
        Ok(())
    }

    #[googletest::test]
    fn serialize_fetch_request_meta_roundtrips_json() -> Result<(), Box<dyn std::error::Error>> {
        let meta = FetchRequestMeta::MarketstackHistory {
            symbol: "AAPL".to_string(),
            range: Some(DateRange::new(d(2025, 1, 1)?, d(2025, 4, 1)?)?),
        };
        let encoded = serde_json::to_string(&meta)?;
        let decoded: FetchRequestMeta = serde_json::from_str(&encoded)?;
        assert_that!(&decoded, eq(&meta));
        Ok(())
    }
}
