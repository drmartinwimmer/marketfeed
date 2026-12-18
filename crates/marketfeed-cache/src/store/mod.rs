mod coinmarketcap;
mod csv;
mod marketstack;
mod oxr;

use crate::config::SqliteStorageConfig;
use crate::error::CacheError;
use crate::migrations::SchemaMigrator;
use crate::types::{FetchOutcome, FetchRecord, ObservationVersion, ProviderKind, RecordOrigin};
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::fs;
use std::path::Path;
use std::time::Duration;

/// Marks whether a coverage span represents a full-history reload or a bounded fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverageDepth {
    Partial,
    FullHistory,
}

impl CoverageDepth {
    const fn as_sql_int(self) -> i64 {
        match self {
            Self::Partial => 0,
            Self::FullHistory => 1,
        }
    }
}

/// Stored coverage row read back from `coverage_spans`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredCoverageSpan {
    pub(crate) scope_key: String,
    pub(crate) range_start: String,
    pub(crate) range_end: String,
    pub(crate) fetched_at: DateTime<Utc>,
    pub(crate) depth: CoverageDepth,
}

/// Input metadata for inserting a row into `fetches`.
#[derive(Debug, Clone)]
pub(crate) struct NewFetchRecord {
    pub(crate) provider: ProviderKind,
    pub(crate) endpoint: String,
    pub(crate) origin: RecordOrigin,
    pub(crate) fetched_at: DateTime<Utc>,
    pub(crate) request_json: String,
    pub(crate) outcome: FetchOutcome,
    pub(crate) error_message: Option<String>,
    pub(crate) cost_units: u64,
    pub(crate) row_count: u64,
    pub(crate) provenance: Option<String>,
}

/// Input coverage span persisted atomically alongside a fetch or import.
#[derive(Debug, Clone)]
pub(crate) struct NewCoverageSpan {
    pub(crate) scope_key: String,
    pub(crate) range_start: String,
    pub(crate) range_end: String,
    pub(crate) depth: CoverageDepth,
}

/// Persistent failure and backoff state for a provider.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ProviderFailureState {
    pub(crate) last_success_at: Option<DateTime<Utc>>,
    pub(crate) last_failure_at: Option<DateTime<Utc>>,
    pub(crate) consecutive_failures: u32,
    pub(crate) retry_after: Option<DateTime<Utc>>,
    pub(crate) last_error: Option<String>,
}

/// Whether the lower bound of a quota query window is inclusive (`>=`) or exclusive (`>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowLowerBound {
    Inclusive,
    Exclusive,
}

/// Single live-fetch cost entry used by quota window evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuotaUsageEntry {
    pub(crate) fetched_at: DateTime<Utc>,
    pub(crate) cost_units: u64,
}

/// Fixed-width UTC timestamp and ISO date encoding so SQLite text comparisons match chronological
/// ordering exactly.
pub(crate) struct TimestampCodec;

impl TimestampCodec {
    #[must_use]
    pub(crate) fn format_utc(dt: DateTime<Utc>) -> String {
        dt.format("%Y-%m-%dT%H:%M:%S%.9fZ").to_string()
    }

    pub(crate) fn parse_utc(raw: &str, column: &'static str) -> Result<DateTime<Utc>, CacheError> {
        DateTime::parse_from_rfc3339(raw)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|err| CacheError::CorruptData {
                column,
                detail: err.to_string(),
            })
    }

    #[must_use]
    pub(crate) fn format_date(date: NaiveDate) -> String {
        date.format("%Y-%m-%d").to_string()
    }

    pub(crate) fn parse_date(raw: &str, column: &'static str) -> Result<NaiveDate, CacheError> {
        NaiveDate::parse_from_str(raw, "%Y-%m-%d").map_err(|err| CacheError::CorruptData {
            column,
            detail: err.to_string(),
        })
    }
}

/// Embedded SQLite storage layer managing bitemporal observations, fetch audit logs, coverage
/// spans, quota ledgers, and failure backoff state.
#[derive(Debug)]
pub(crate) struct SqliteStore {
    pub(super) conn: Connection,
}

impl SqliteStore {
    /// Opens or creates a SQLite database at `path`, enables WAL mode and foreign keys, configures
    /// the busy timeout, and runs forward-only schema migrations.
    pub(crate) fn open(path: &Path, storage: SqliteStorageConfig) -> Result<Self, CacheError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| CacheError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        Self::initialize(conn, storage, StorageJournalMode::Wal)
    }

    /// Opens an in-memory SQLite database.
    pub(crate) fn open_in_memory(storage: SqliteStorageConfig) -> Result<Self, CacheError> {
        let conn = Connection::open_in_memory()?;
        Self::initialize(conn, storage, StorageJournalMode::Memory)
    }

    fn initialize(
        mut conn: Connection,
        storage: SqliteStorageConfig,
        journal_mode: StorageJournalMode,
    ) -> Result<Self, CacheError> {
        conn.busy_timeout(Duration::from_millis(storage.busy_timeout_ms))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        if matches!(journal_mode, StorageJournalMode::Wal) {
            let _: String =
                conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        }
        SchemaMigrator::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Records a failed live upstream attempt and updates persistent failure/backoff state in one
    /// atomic transaction.
    pub(crate) fn record_failed_fetch(
        &mut self,
        fetch: &NewFetchRecord,
        next_retry_after: DateTime<Utc>,
    ) -> Result<i64, CacheError> {
        let tx = self.conn.transaction()?;
        let fetch_id = Self::insert_fetch_tx(&tx, fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);
        let retry_str = TimestampCodec::format_utc(next_retry_after);

        tx.execute(
            "INSERT INTO provider_failure_state (
                provider, last_failure_at, consecutive_failures, retry_after, last_error
             ) VALUES (?1, ?2, 1, ?3, ?4)
             ON CONFLICT(provider) DO UPDATE SET
                last_failure_at = excluded.last_failure_at,
                consecutive_failures = provider_failure_state.consecutive_failures + 1,
                retry_after = excluded.retry_after,
                last_error = excluded.last_error",
            params![
                fetch.provider.as_str(),
                fetched_at_str,
                retry_str,
                fetch.error_message.as_deref(),
            ],
        )?;
        tx.commit()?;
        Ok(fetch_id)
    }

    /// Reads persistent failure/backoff state for `provider`.
    pub(crate) fn failure_state(
        &self,
        provider: ProviderKind,
    ) -> Result<ProviderFailureState, CacheError> {
        let row = self
            .conn
            .query_row(
                "SELECT last_success_at, last_failure_at, consecutive_failures, retry_after, last_error
                 FROM provider_failure_state
                 WHERE provider = ?1",
                params![provider.as_str()],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;

        let Some((last_success, last_failure, consecutive, retry_after, last_error)) = row else {
            return Ok(ProviderFailureState::default());
        };

        Ok(ProviderFailureState {
            last_success_at: last_success
                .as_deref()
                .map(|raw| TimestampCodec::parse_utc(raw, "last_success_at"))
                .transpose()?,
            last_failure_at: last_failure
                .as_deref()
                .map(|raw| TimestampCodec::parse_utc(raw, "last_failure_at"))
                .transpose()?,
            consecutive_failures: u32::try_from(consecutive).map_err(|err| {
                CacheError::CorruptData {
                    column: "consecutive_failures",
                    detail: format!("invalid failure count {consecutive}: {err}"),
                }
            })?,
            retry_after: retry_after
                .as_deref()
                .map(|raw| TimestampCodec::parse_utc(raw, "retry_after"))
                .transpose()?,
            last_error,
        })
    }

    /// Reads all live-fetch cost entries for `provider` within the window starting at `since`,
    /// ordered oldest first.
    pub(crate) fn quota_usage_since(
        &self,
        provider: ProviderKind,
        since: DateTime<Utc>,
        bound: WindowLowerBound,
    ) -> Result<Vec<QuotaUsageEntry>, CacheError> {
        let since_str = TimestampCodec::format_utc(since);
        let sql = match bound {
            WindowLowerBound::Inclusive => {
                "SELECT fetched_at, cost_units
                 FROM fetches
                 WHERE provider = ?1
                   AND origin = ?2
                   AND cost_units > 0
                   AND fetched_at >= ?3
                 ORDER BY fetched_at ASC, fetch_id ASC"
            }
            WindowLowerBound::Exclusive => {
                "SELECT fetched_at, cost_units
                 FROM fetches
                 WHERE provider = ?1
                   AND origin = ?2
                   AND cost_units > 0
                   AND fetched_at > ?3
                 ORDER BY fetched_at ASC, fetch_id ASC"
            }
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(
            params![
                provider.as_str(),
                RecordOrigin::LiveFetch.as_str(),
                since_str
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )?;

        let mut entries = Vec::new();
        for row in rows {
            let (raw_ts, raw_cost) = row?;
            let fetched_at = TimestampCodec::parse_utc(&raw_ts, "fetched_at")?;
            let cost_units = u64::try_from(raw_cost).map_err(|err| CacheError::CorruptData {
                column: "cost_units",
                detail: format!("invalid cost_units {raw_cost}: {err}"),
            })?;
            entries.push(QuotaUsageEntry {
                fetched_at,
                cost_units,
            });
        }
        Ok(entries)
    }

    /// Reads stored coverage spans for `provider` and `scope_key` recorded at or before `as_of`.
    pub(crate) fn coverage_spans(
        &self,
        provider: ProviderKind,
        scope_key: &str,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Vec<StoredCoverageSpan>, CacheError> {
        let as_of_str = as_of.map(TimestampCodec::format_utc);
        let mut stmt = self.conn.prepare(
            "SELECT scope_key, range_start, range_end, fetched_at, is_full_history
             FROM coverage_spans
             WHERE provider = ?1
               AND scope_key = ?2
               AND (?3 IS NULL OR fetched_at <= ?3)
             ORDER BY range_start ASC, fetched_at ASC, span_id ASC",
        )?;
        let rows = stmt.query_map(params![provider.as_str(), scope_key, as_of_str], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;

        let mut spans = Vec::new();
        for row in rows {
            let (scope, range_start, range_end, raw_ts, raw_full) = row?;
            spans.push(StoredCoverageSpan {
                scope_key: scope,
                range_start,
                range_end,
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "fetched_at")?,
                depth: if raw_full == 0 {
                    CoverageDepth::Partial
                } else {
                    CoverageDepth::FullHistory
                },
            });
        }
        Ok(spans)
    }

    /// Returns the most recent timestamp when a full-history reload covered `scope_key`.
    pub(crate) fn last_full_history_fetch(
        &self,
        provider: ProviderKind,
        scope_key: &str,
    ) -> Result<Option<DateTime<Utc>>, CacheError> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT MAX(fetched_at)
                 FROM coverage_spans
                 WHERE provider = ?1 AND scope_key = ?2 AND is_full_history = 1",
                params![provider.as_str(), scope_key],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        raw.as_deref()
            .map(|ts| TimestampCodec::parse_utc(ts, "fetched_at"))
            .transpose()
    }

    /// Lists immutable audit rows from `fetches`, ordered newest first.
    pub(crate) fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError> {
        let provider_str = provider.map(ProviderKind::as_str);
        let limit_i64 = limit.map_or(i64::MAX, i64::from);

        let mut stmt = self.conn.prepare(
            "SELECT fetch_id, provider, endpoint, origin, fetched_at, request_json,
                    outcome, error_message, cost_units, row_count, provenance
             FROM fetches
             WHERE (?1 IS NULL OR provider = ?1)
             ORDER BY fetched_at DESC, fetch_id DESC
             LIMIT ?2",
        )?;

        let rows = stmt.query_map(params![provider_str, limit_i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, Option<String>>(10)?,
            ))
        })?;

        let mut records = Vec::new();
        for row in rows {
            let (
                fetch_id,
                raw_provider,
                endpoint,
                raw_origin,
                raw_ts,
                request_json,
                raw_outcome,
                error_message,
                raw_cost,
                raw_count,
                provenance,
            ) = row?;

            records.push(FetchRecord {
                fetch_id,
                provider: ProviderKind::parse_db_str(&raw_provider)?,
                endpoint,
                origin: RecordOrigin::parse_db_str(&raw_origin)?,
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "fetched_at")?,
                request_json,
                outcome: FetchOutcome::parse_db_str(&raw_outcome)?,
                error_message,
                cost_units: u64::try_from(raw_cost).map_err(|err| CacheError::CorruptData {
                    column: "cost_units",
                    detail: format!("invalid cost_units {raw_cost}: {err}"),
                })?,
                row_count: u64::try_from(raw_count).map_err(|err| CacheError::CorruptData {
                    column: "row_count",
                    detail: format!("invalid row_count {raw_count}: {err}"),
                })?,
                provenance,
            });
        }
        Ok(records)
    }

    pub(super) fn collect_observation_versions<T, P>(
        stmt: &mut rusqlite::Statement<'_>,
        query_params: P,
    ) -> Result<Vec<ObservationVersion<T>>, CacheError>
    where
        T: serde::de::DeserializeOwned,
        P: rusqlite::Params,
    {
        let rows = stmt.query_map(query_params, |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;

        let mut versions = Vec::new();
        for row in rows {
            let (observation_id, raw_first, raw_last, raw_origin, payload_json) = row?;
            let value: T = serde_json::from_str(&payload_json)?;
            versions.push(ObservationVersion {
                observation_id,
                first_fetched_at: TimestampCodec::parse_utc(&raw_first, "first_fetched_at")?,
                last_confirmed_at: TimestampCodec::parse_utc(&raw_last, "last_confirmed_at")?,
                origin: RecordOrigin::parse_db_str(&raw_origin)?,
                value,
            });
        }
        Ok(versions)
    }

    pub(super) fn insert_fetch_tx(
        tx: &Transaction<'_>,
        fetch: &NewFetchRecord,
    ) -> Result<i64, CacheError> {
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);
        let cost_units = i64::try_from(fetch.cost_units).unwrap_or(i64::MAX);
        let row_count = i64::try_from(fetch.row_count).unwrap_or(i64::MAX);
        tx.execute(
            "INSERT INTO fetches (
                provider, endpoint, origin, fetched_at, request_json,
                outcome, error_message, cost_units, row_count, provenance
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                fetch.provider.as_str(),
                &fetch.endpoint,
                fetch.origin.as_str(),
                &fetched_at_str,
                &fetch.request_json,
                fetch.outcome.as_str(),
                fetch.error_message.as_deref(),
                cost_units,
                row_count,
                fetch.provenance.as_deref(),
            ],
        )?;
        Ok(tx.last_insert_rowid())
    }

    pub(super) fn insert_coverage_tx(
        tx: &Transaction<'_>,
        fetch_id: i64,
        provider: ProviderKind,
        fetched_at: DateTime<Utc>,
        coverage: &[NewCoverageSpan],
    ) -> Result<(), CacheError> {
        let fetched_at_str = TimestampCodec::format_utc(fetched_at);
        for span in coverage {
            tx.execute(
                "INSERT INTO coverage_spans (
                    fetch_id, provider, scope_key, range_start,
                    range_end, fetched_at, is_full_history
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    fetch_id,
                    provider.as_str(),
                    &span.scope_key,
                    &span.range_start,
                    &span.range_end,
                    &fetched_at_str,
                    span.depth.as_sql_int(),
                ],
            )?;
        }
        Ok(())
    }

    pub(super) fn record_success_state_tx(
        tx: &Transaction<'_>,
        provider: ProviderKind,
        succeeded_at: DateTime<Utc>,
    ) -> Result<(), CacheError> {
        let ts = TimestampCodec::format_utc(succeeded_at);
        tx.execute(
            "INSERT INTO provider_failure_state (
                provider, last_success_at, consecutive_failures, retry_after, last_error
             ) VALUES (?1, ?2, 0, NULL, NULL)
             ON CONFLICT(provider) DO UPDATE SET
                last_success_at = excluded.last_success_at,
                consecutive_failures = 0,
                retry_after = NULL,
                last_error = NULL",
            params![provider.as_str(), ts],
        )?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
enum StorageJournalMode {
    Wal,
    Memory,
}
