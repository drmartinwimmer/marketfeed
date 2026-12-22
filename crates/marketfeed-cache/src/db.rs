use crate::config::SqliteStorageConfig;
use crate::error::CacheError;
use crate::model::{
    CacheGap, CachedRecord, CoverageSpan, DateRange, FetchOutcome, FetchRecord, FetchRequestMeta,
    FreshnessStatus, ImportMetadata, ObservationVersion, ProviderKind, RecordOrigin,
    SpanNormalizer, TimeSpan,
};
pub(crate) use crate::schema::{ObservationTable, SchemaMigrator, TimestampCodec, UpsertMeta};
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Params, Statement, Transaction, params};
use serde::de::DeserializeOwned;
use std::fs;
use std::path::Path;
use std::time::Duration;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredCoverageSpan {
    pub(crate) range_start: String,
    pub(crate) range_end: String,
    pub(crate) fetched_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub(crate) struct NewFetchRecord {
    pub(crate) provider: ProviderKind,
    pub(crate) endpoint: String,
    pub(crate) origin: RecordOrigin,
    pub(crate) fetched_at: DateTime<Utc>,
    pub(crate) request: FetchRequestMeta,
    pub(crate) outcome: FetchOutcome,
    pub(crate) error_message: Option<String>,
    pub(crate) cost_units: u64,
    pub(crate) row_count: u64,
    pub(crate) provenance: Option<String>,
}

impl NewFetchRecord {
    pub(crate) fn live_success(
        provider: ProviderKind,
        endpoint: impl Into<String>,
        fetched_at: DateTime<Utc>,
        request: FetchRequestMeta,
        cost_units: u64,
        row_count: usize,
    ) -> Self {
        Self {
            provider,
            endpoint: endpoint.into(),
            origin: RecordOrigin::LiveFetch,
            fetched_at,
            request,
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units,
            row_count: u64::try_from(row_count).unwrap_or(u64::MAX),
            provenance: None,
        }
    }

    pub(crate) fn live_failure(
        provider: ProviderKind,
        endpoint: impl Into<String>,
        fetched_at: DateTime<Utc>,
        request: FetchRequestMeta,
        outcome: FetchOutcome,
        error_message: String,
        cost_units: u64,
    ) -> Self {
        Self {
            provider,
            endpoint: endpoint.into(),
            origin: RecordOrigin::LiveFetch,
            fetched_at,
            request,
            outcome,
            error_message: Some(error_message),
            cost_units,
            row_count: 0,
            provenance: None,
        }
    }

    pub(crate) fn import(
        provider: ProviderKind,
        endpoint: impl Into<String>,
        metadata: &ImportMetadata,
        request: FetchRequestMeta,
        row_count: usize,
    ) -> Self {
        Self {
            provider,
            endpoint: endpoint.into(),
            origin: RecordOrigin::Import,
            fetched_at: metadata.recorded_at,
            request,
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units: 0,
            row_count: u64::try_from(row_count).unwrap_or(u64::MAX),
            provenance: metadata.provenance.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct NewCoverageSpan {
    pub(crate) scope_key: String,
    pub(crate) range_start: String,
    pub(crate) range_end: String,
    pub(crate) depth: CoverageDepth,
}

impl NewCoverageSpan {
    pub(crate) fn dates(
        scope_key: impl Into<String>,
        start: NaiveDate,
        end: NaiveDate,
        depth: CoverageDepth,
    ) -> Self {
        Self {
            scope_key: scope_key.into(),
            range_start: TimestampCodec::format_date(start),
            range_end: TimestampCodec::format_date(end),
            depth,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ProviderFailureState {
    pub(crate) consecutive_failures: u32,
    pub(crate) retry_after: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowLowerBound {
    Inclusive,
    Exclusive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QuotaUsageEntry {
    pub(crate) fetched_at: DateTime<Utc>,
    pub(crate) cost_units: u64,
}

/// Core SQLite handle shared across provider persistence modules.
#[derive(Debug)]
pub(crate) struct SqliteDb {
    conn: Connection,
}

impl SqliteDb {
    pub(crate) fn open(path: &Path, storage: SqliteStorageConfig) -> Result<Self, CacheError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| CacheError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        Self::initialize(Connection::open(path)?, storage, true)
    }

    pub(crate) fn open_in_memory(storage: SqliteStorageConfig) -> Result<Self, CacheError> {
        Self::initialize(Connection::open_in_memory()?, storage, false)
    }

    fn initialize(
        mut conn: Connection,
        storage: SqliteStorageConfig,
        enable_wal: bool,
    ) -> Result<Self, CacheError> {
        conn.busy_timeout(Duration::from_millis(storage.busy_timeout_ms))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        if enable_wal {
            let _: String =
                conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        }
        SchemaMigrator::migrate(&mut conn)?;
        Ok(Self { conn })
    }

    pub(crate) const fn conn(&self) -> &Connection {
        &self.conn
    }

    pub(crate) fn transaction(&mut self) -> Result<Transaction<'_>, CacheError> {
        Ok(self.conn.transaction()?)
    }

    pub(crate) fn record_failed_fetch(
        &mut self,
        fetch: &NewFetchRecord,
        next_retry_after: DateTime<Utc>,
    ) -> Result<i64, CacheError> {
        let tx = self.conn.transaction()?;
        let fetch_id = Self::insert_fetch_tx(&tx, fetch)?;
        tx.execute(
            "INSERT INTO provider_failure_state
                (provider, last_failure_at, consecutive_failures, retry_after, last_error)
             VALUES (?1, ?2, 1, ?3, ?4)
             ON CONFLICT(provider) DO UPDATE SET
                last_failure_at = excluded.last_failure_at,
                consecutive_failures = provider_failure_state.consecutive_failures + 1,
                retry_after = excluded.retry_after,
                last_error = excluded.last_error",
            params![
                fetch.provider.as_ref(),
                TimestampCodec::format_utc(fetch.fetched_at),
                TimestampCodec::format_utc(next_retry_after),
                fetch.error_message.as_deref(),
            ],
        )?;
        tx.commit()?;
        Ok(fetch_id)
    }

    pub(crate) fn failure_state(
        &self,
        provider: ProviderKind,
    ) -> Result<ProviderFailureState, CacheError> {
        let row = self
            .conn
            .query_row(
                "SELECT consecutive_failures, retry_after
                 FROM provider_failure_state WHERE provider = ?1",
                params![provider.as_ref()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        let Some((consecutive, retry_after)) = row else {
            return Ok(ProviderFailureState::default());
        };
        let count = u32::try_from(consecutive).map_err(|err| CacheError::CorruptData {
            column: "consecutive_failures",
            detail: format!("invalid failure count {consecutive}: {err}"),
        })?;
        Ok(ProviderFailureState {
            consecutive_failures: count,
            retry_after: retry_after
                .as_deref()
                .map(|raw| TimestampCodec::parse_utc(raw, "retry_after"))
                .transpose()?,
        })
    }

    pub(crate) fn quota_usage_since(
        &self,
        provider: ProviderKind,
        since: DateTime<Utc>,
        bound: WindowLowerBound,
    ) -> Result<Vec<QuotaUsageEntry>, CacheError> {
        let sql = match bound {
            WindowLowerBound::Inclusive => {
                "SELECT fetched_at, cost_units FROM fetches
                 WHERE provider = ?1 AND origin = ?2 AND cost_units > 0 AND fetched_at >= ?3
                 ORDER BY fetched_at ASC, fetch_id ASC"
            }
            WindowLowerBound::Exclusive => {
                "SELECT fetched_at, cost_units FROM fetches
                 WHERE provider = ?1 AND origin = ?2 AND cost_units > 0 AND fetched_at > ?3
                 ORDER BY fetched_at ASC, fetch_id ASC"
            }
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(
            params![
                provider.as_ref(),
                RecordOrigin::LiveFetch.as_ref(),
                TimestampCodec::format_utc(since)
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )?;
        let mut entries = Vec::new();
        for row in rows {
            let (raw_ts, raw_cost) = row?;
            entries.push(QuotaUsageEntry {
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "fetched_at")?,
                cost_units: TimestampCodec::parse_u64(raw_cost, "cost_units")?,
            });
        }
        Ok(entries)
    }

    pub(crate) fn coverage_spans(
        &self,
        provider: ProviderKind,
        scope_key: &str,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Vec<StoredCoverageSpan>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT range_start, range_end, fetched_at FROM coverage_spans
             WHERE provider = ?1 AND scope_key = ?2 AND (?3 IS NULL OR fetched_at <= ?3)
             ORDER BY range_start ASC, fetched_at ASC, span_id ASC",
        )?;
        let rows = stmt.query_map(
            params![
                provider.as_ref(),
                scope_key,
                as_of.map(TimestampCodec::format_utc)
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )?;
        let mut spans = Vec::new();
        for row in rows {
            let (range_start, range_end, raw_ts) = row?;
            spans.push(StoredCoverageSpan {
                range_start,
                range_end,
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "fetched_at")?,
            });
        }
        Ok(spans)
    }

    pub(crate) fn last_full_history_fetch(
        &self,
        provider: ProviderKind,
        scope_key: &str,
    ) -> Result<Option<DateTime<Utc>>, CacheError> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT MAX(fetched_at) FROM coverage_spans
                 WHERE provider = ?1 AND scope_key = ?2 AND is_full_history = 1",
                params![provider.as_ref(), scope_key],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        raw.as_deref()
            .map(|ts| TimestampCodec::parse_utc(ts, "fetched_at"))
            .transpose()
    }

    pub(crate) fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT fetch_id, provider, endpoint, origin, fetched_at, request_json,
                    outcome, error_message, cost_units, row_count, provenance
             FROM fetches WHERE (?1 IS NULL OR provider = ?1)
             ORDER BY fetched_at DESC, fetch_id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![
                provider.as_ref().map(AsRef::as_ref),
                limit.map_or(i64::MAX, i64::from)
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, Option<String>>(10)?,
                ))
            },
        )?;
        let mut records = Vec::new();
        for row in rows {
            let (id, prov, endpoint, orig, ts, req_json, out, err_msg, cost, count, prov_txt) =
                row?;
            records.push(FetchRecord {
                fetch_id: id,
                provider: TimestampCodec::parse_enum(&prov, "provider")?,
                endpoint,
                origin: TimestampCodec::parse_enum(&orig, "origin")?,
                fetched_at: TimestampCodec::parse_utc(&ts, "fetched_at")?,
                request: serde_json::from_str(&req_json)?,
                outcome: TimestampCodec::parse_enum(&out, "outcome")?,
                error_message: err_msg,
                cost_units: TimestampCodec::parse_u64(cost, "cost_units")?,
                row_count: TimestampCodec::parse_u64(count, "row_count")?,
                provenance: prov_txt,
            });
        }
        Ok(records)
    }

    pub(crate) fn collect_cached_records<T: DeserializeOwned, P: Params>(
        stmt: &mut Statement<'_>,
        query_params: P,
    ) -> Result<Vec<CachedRecord<T>>, CacheError> {
        let rows = stmt.query_map(query_params, |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (payload_json, raw_ts, raw_origin) = row?;
            records.push(CachedRecord {
                value: serde_json::from_str(&payload_json)?,
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "first_fetched_at")?,
                origin: TimestampCodec::parse_enum(&raw_origin, "origin")?,
            });
        }
        Ok(records)
    }

    pub(crate) fn parse_date_ranges(
        stored: &[StoredCoverageSpan],
    ) -> Result<Vec<DateRange>, CacheError> {
        stored
            .iter()
            .map(|row| {
                DateRange::new(
                    TimestampCodec::parse_date(&row.range_start, "range_start")?,
                    TimestampCodec::parse_date(&row.range_end, "range_end")?,
                )
            })
            .collect()
    }

    pub(crate) fn build_date_coverage<F>(
        stored: &[StoredCoverageSpan],
        mut freshness_for: F,
    ) -> Result<Vec<CoverageSpan>, CacheError>
    where
        F: FnMut(DateRange, DateTime<Utc>) -> Result<FreshnessStatus, CacheError>,
    {
        let mut spans = Vec::with_capacity(stored.len());
        for row in stored {
            let range = DateRange::new(
                TimestampCodec::parse_date(&row.range_start, "range_start")?,
                TimestampCodec::parse_date(&row.range_end, "range_end")?,
            )?;
            spans.push(CoverageSpan {
                span: TimeSpan::Dates(range),
                fetched_at: row.fetched_at,
                freshness: freshness_for(range, row.fetched_at)?,
            });
        }
        Ok(SpanNormalizer::normalize_coverage(spans))
    }

    pub(crate) fn compute_date_gaps(
        requested: Option<DateRange>,
        stored: &[StoredCoverageSpan],
    ) -> Result<Vec<CacheGap>, CacheError> {
        let Some(req) = requested else {
            return Ok(Vec::new());
        };
        let gaps = SpanNormalizer::uncovered_date_ranges(req, Self::parse_date_ranges(stored)?)
            .into_iter()
            .map(|r| CacheGap {
                span: TimeSpan::Dates(r),
            })
            .collect();
        Ok(SpanNormalizer::normalize_gaps(gaps))
    }

    pub(crate) fn collect_observation_versions<T: DeserializeOwned, P: Params>(
        stmt: &mut Statement<'_>,
        query_params: P,
    ) -> Result<Vec<ObservationVersion<T>>, CacheError> {
        let rows = stmt.query_map(query_params, |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        let mut versions = Vec::new();
        for row in rows {
            let (observation_id, raw_first, raw_last, raw_origin, payload_json) = row?;
            versions.push(ObservationVersion {
                observation_id,
                first_fetched_at: TimestampCodec::parse_utc(&raw_first, "first_fetched_at")?,
                last_confirmed_at: TimestampCodec::parse_utc(&raw_last, "last_confirmed_at")?,
                origin: TimestampCodec::parse_enum(&raw_origin, "origin")?,
                value: serde_json::from_str(&payload_json)?,
            });
        }
        Ok(versions)
    }

    pub(crate) fn insert_fetch_tx(
        tx: &Transaction<'_>,
        fetch: &NewFetchRecord,
    ) -> Result<i64, CacheError> {
        tx.execute(
            "INSERT INTO fetches (provider, endpoint, origin, fetched_at, request_json,
                outcome, error_message, cost_units, row_count, provenance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                fetch.provider.as_ref(),
                &fetch.endpoint,
                fetch.origin.as_ref(),
                TimestampCodec::format_utc(fetch.fetched_at),
                serde_json::to_string(&fetch.request)?,
                fetch.outcome.as_ref(),
                fetch.error_message.as_deref(),
                i64::try_from(fetch.cost_units).unwrap_or(i64::MAX),
                i64::try_from(fetch.row_count).unwrap_or(i64::MAX),
                fetch.provenance.as_deref(),
            ],
        )?;
        Ok(tx.last_insert_rowid())
    }

    pub(crate) fn insert_coverage_tx(
        tx: &Transaction<'_>,
        fetch_id: i64,
        provider: ProviderKind,
        fetched_at: DateTime<Utc>,
        coverage: &[NewCoverageSpan],
    ) -> Result<(), CacheError> {
        let ts = TimestampCodec::format_utc(fetched_at);
        for span in coverage {
            tx.execute(
                "INSERT INTO coverage_spans
                    (fetch_id, provider, scope_key, range_start, range_end, fetched_at, is_full_history)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    fetch_id,
                    provider.as_ref(),
                    &span.scope_key,
                    &span.range_start,
                    &span.range_end,
                    &ts,
                    span.depth.as_sql_int(),
                ],
            )?;
        }
        Ok(())
    }

    pub(crate) fn record_success_state_tx(
        tx: &Transaction<'_>,
        provider: ProviderKind,
        succeeded_at: DateTime<Utc>,
    ) -> Result<(), CacheError> {
        tx.execute(
            "INSERT INTO provider_failure_state
                (provider, last_success_at, consecutive_failures, retry_after, last_error)
             VALUES (?1, ?2, 0, NULL, NULL)
             ON CONFLICT(provider) DO UPDATE SET
                last_success_at = excluded.last_success_at,
                consecutive_failures = 0, retry_after = NULL, last_error = NULL",
            params![provider.as_ref(), TimestampCodec::format_utc(succeeded_at)],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration as ChronoDuration, TimeZone};
    use googletest::prelude::*;
    use tempfile::TempDir;

    #[googletest::test]
    fn open_db_enables_wal_runs_migrations_and_rejects_newer_version()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join("sub").join("cache.sqlite");
        {
            let db = SqliteDb::open(&path, SqliteStorageConfig::default())?;
            assert_that!(
                SchemaMigrator::current_version(db.conn())?,
                eq(SchemaMigrator::LATEST_VERSION)
            );
            let mode: String = db
                .conn()
                .pragma_query_value(None, "journal_mode", |r| r.get(0))?;
            assert_that!(mode.to_lowercase(), eq("wal"));
        }

        let conn = Connection::open(&path)?;
        let future = SchemaMigrator::LATEST_VERSION + 1;
        conn.pragma_update(None, "user_version", future)?;
        drop(conn);

        assert_that!(
            SqliteDb::open(&path, SqliteStorageConfig::default()),
            err(pat!(CacheError::UnsupportedSchemaVersion {
                found: eq(&future),
                supported: eq(&SchemaMigrator::LATEST_VERSION),
            }))
        );
        Ok(())
    }

    #[googletest::test]
    fn record_failed_fetch_increments_failure_count_and_persists_typed_request()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t0")?;
        let retry = t0 + ChronoDuration::seconds(60);

        let fetch = NewFetchRecord {
            provider: ProviderKind::Oxr,
            endpoint: "latest".to_string(),
            origin: RecordOrigin::LiveFetch,
            fetched_at: t0,
            request: FetchRequestMeta::OxrLatest {
                base: "USD".to_string(),
            },
            outcome: FetchOutcome::RateLimited,
            error_message: Some("429".to_string()),
            cost_units: 1,
            row_count: 0,
            provenance: None,
        };
        let _ = db.record_failed_fetch(&fetch, retry)?;
        let _ = db.record_failed_fetch(&fetch, retry)?;

        let state = db.failure_state(ProviderKind::Oxr)?;
        assert_that!(state.consecutive_failures, eq(2));
        assert_that!(state.retry_after, some(eq(retry)));

        let fetches = db.list_fetches(Some(ProviderKind::Oxr), None)?;
        assert_that!(fetches.len(), eq(2));
        let latest = fetches.first().ok_or("missing fetch")?;
        assert_that!(
            &latest.request,
            eq(&FetchRequestMeta::OxrLatest {
                base: "USD".to_string()
            })
        );
        Ok(())
    }
}
