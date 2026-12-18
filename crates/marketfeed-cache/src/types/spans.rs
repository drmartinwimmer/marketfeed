use crate::error::CacheError;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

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

/// A canonical, non-overlapping covered span for a scope key with its freshness metadata.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CoverageSpan {
    /// Scope identifier (such as symbol, `base` currency, or CSV `source_key`).
    pub scope: String,
    /// Covered time interval.
    pub span: TimeSpan,
    /// Latest fetch timestamp that confirmed this covered span.
    pub fetched_at: DateTime<Utc>,
    /// Whether this span is fresh or stale relative to the query timestamp.
    pub freshness: FreshnessStatus,
}

/// Structured explanation for why a requested span could not be fetched or confirmed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GapReason {
    /// Configured rate limit or quota budget prevented an upstream call.
    QuotaExceeded {
        /// Earliest UTC timestamp when quota is expected to be available again.
        retry_after: Option<DateTime<Utc>>,
    },
    /// Provider is currently in persistent failure backoff cooldown.
    BackoffActive {
        /// Earliest UTC timestamp when retries are allowed again.
        retry_after: DateTime<Utc>,
    },
    /// Query was executed with [`crate::CachePolicy::CacheOnly`] or an explicit `as_of` timestamp.
    Offline,
    /// No upstream client was configured for this provider.
    UpstreamMissing,
    /// An upstream fetch attempt failed while satisfying this span.
    FetchFailed {
        /// Human-readable error message from the failed fetch.
        message: String,
    },
}

/// A canonical, non-overlapping uncovered span surfaced in [`crate::CacheResult`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub struct CacheGap {
    /// Scope identifier for the uncovered span.
    pub scope: String,
    /// Uncovered time interval.
    pub span: TimeSpan,
    /// Reason this span was not fetched.
    pub reason: GapReason,
}

/// Utilities for normalizing coverage and gap spans into canonical, sorted, non-overlapping form.
pub(crate) struct SpanNormalizer;

impl SpanNormalizer {
    /// Sorts and merges overlapping or adjacent [`CoverageSpan`]s that share the same scope and
    /// freshness status.
    #[must_use]
    pub(crate) fn normalize_coverage(mut spans: Vec<CoverageSpan>) -> Vec<CoverageSpan> {
        spans.sort_by(|a, b| {
            a.scope
                .cmp(&b.scope)
                .then_with(|| a.span.cmp(&b.span))
                .then_with(|| a.fetched_at.cmp(&b.fetched_at))
        });

        let mut merged: Vec<CoverageSpan> = Vec::with_capacity(spans.len());
        for span in spans {
            if let Some(last) = merged.last_mut()
                && last.scope == span.scope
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

    /// Sorts and merges overlapping or adjacent [`CacheGap`]s sharing the same scope and reason.
    #[must_use]
    pub(crate) fn normalize_gaps(mut gaps: Vec<CacheGap>) -> Vec<CacheGap> {
        gaps.sort_by(|a, b| {
            a.scope
                .cmp(&b.scope)
                .then_with(|| a.span.cmp(&b.span))
                .then_with(|| a.reason.cmp(&b.reason))
        });

        let mut merged: Vec<CacheGap> = Vec::with_capacity(gaps.len());
        for gap in gaps {
            if let Some(last) = merged.last_mut()
                && last.scope == gap.scope
                && last.reason == gap.reason
                && let Some(combined) = Self::try_merge_spans(last.span, gap.span)
            {
                last.span = combined;
                continue;
            }
            merged.push(gap);
        }
        merged
    }

    /// Computes the date ranges inside `requested` that are not covered by any range in `covered`.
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
