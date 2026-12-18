use crate::error::CacheError;
use crate::store::{CoverageDepth, NewCoverageSpan, NewFetchRecord, SqliteStore, TimestampCodec};
use crate::types::{
    CachedRecord, FetchOutcome, ImportMetadata, ImportReport, ObservationVersion, ProviderKind,
    RecordOrigin,
};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::investing::InvestingEntry;
use marketfeed::xetra::XetraEntry;
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    /// Atomically imports Xetra CSV entries under `source_key`.
    pub(crate) fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let fetch = NewFetchRecord {
            provider: ProviderKind::Xetra,
            endpoint: "csv_import".to_string(),
            origin: RecordOrigin::Import,
            fetched_at: metadata.recorded_at,
            request_json: serde_json::json!({
                "source_key": source_key,
                "count": entries.len(),
            })
            .to_string(),
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units: 0,
            row_count: u64::try_from(entries.len()).unwrap_or(u64::MAX),
            provenance: metadata.provenance.clone(),
        };

        let tx = self.conn.transaction()?;
        let fetch_id = Self::insert_fetch_tx(&tx, &fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(metadata.recorded_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;
        let mut min_date: Option<NaiveDate> = None;
        let mut max_date: Option<NaiveDate> = None;

        for entry in entries {
            min_date = Some(min_date.map_or(entry.date, |d| d.min(entry.date)));
            max_date = Some(max_date.map_or(entry.date, |d| d.max(entry.date)));

            let obs_date = TimestampCodec::format_date(entry.date);
            let payload_json = serde_json::to_string(entry)?;

            let exact: Option<i64> = tx
                .query_row(
                    "SELECT observation_id
                     FROM xetra_observations
                     WHERE source_key = ?1 AND obs_date = ?2
                       AND first_fetched_at = ?3 AND payload_json = ?4
                     LIMIT 1",
                    params![source_key, &obs_date, &fetched_at_str, &payload_json],
                    |r| r.get(0),
                )
                .optional()?;

            let observation_id = if let Some(id) = exact {
                deduplicated_records += 1;
                id
            } else {
                let latest: Option<(i64, String, String, String)> = tx
                    .query_row(
                        "SELECT observation_id, first_fetched_at, last_confirmed_at, payload_json
                         FROM xetra_observations
                         WHERE source_key = ?1 AND obs_date = ?2
                         ORDER BY first_fetched_at DESC, observation_id DESC
                         LIMIT 1",
                        params![source_key, &obs_date],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;

                if let Some((id, first_ts, last_ts, existing_payload)) = latest
                    && first_ts <= fetched_at_str
                    && existing_payload == payload_json
                {
                    if fetched_at_str > last_ts {
                        tx.execute(
                            "UPDATE xetra_observations
                             SET last_confirmed_at = ?1
                             WHERE observation_id = ?2",
                            params![&fetched_at_str, id],
                        )?;
                    }
                    deduplicated_records += 1;
                    id
                } else {
                    tx.execute(
                        "INSERT INTO xetra_observations (
                            source_key, obs_date, first_fetched_at,
                            last_confirmed_at, origin, payload_json
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            source_key,
                            &obs_date,
                            &fetched_at_str,
                            &fetched_at_str,
                            RecordOrigin::Import.as_str(),
                            &payload_json
                        ],
                    )?;
                    inserted_versions += 1;
                    tx.last_insert_rowid()
                }
            };

            tx.execute(
                "INSERT OR IGNORE INTO xetra_fetch_links (fetch_id, observation_id)
                 VALUES (?1, ?2)",
                params![fetch_id, observation_id],
            )?;
        }

        if let (Some(start), Some(end)) = (min_date, max_date) {
            let coverage = [NewCoverageSpan {
                scope_key: source_key.to_string(),
                range_start: TimestampCodec::format_date(start),
                range_end: TimestampCodec::format_date(end),
                depth: CoverageDepth::Partial,
            }];
            Self::insert_coverage_tx(
                &tx,
                fetch_id,
                ProviderKind::Xetra,
                metadata.recorded_at,
                &coverage,
            )?;
        }

        tx.commit()?;

        Ok(ImportReport {
            fetch_id,
            inserted_versions,
            deduplicated_records,
        })
    }

    /// Queries bitemporally resolved Xetra entries for `source_key`.
    pub(crate) fn query_xetra(
        &self,
        source_key: &str,
        date_from: Option<NaiveDate>,
        date_to: Option<NaiveDate>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Vec<CachedRecord<XetraEntry>>, CacheError> {
        let from_str = date_from.map(TimestampCodec::format_date);
        let to_str = date_to.map(TimestampCodec::format_date);
        let as_of_str = as_of.map(TimestampCodec::format_utc);

        let mut stmt = self.conn.prepare(
            "WITH ranked AS (
                SELECT
                    payload_json,
                    first_fetched_at,
                    origin,
                    obs_date,
                    ROW_NUMBER() OVER (
                        PARTITION BY source_key, obs_date
                        ORDER BY first_fetched_at DESC, observation_id DESC
                    ) AS rn
                FROM xetra_observations
                WHERE source_key = ?1
                  AND (?2 IS NULL OR obs_date >= ?2)
                  AND (?3 IS NULL OR obs_date <= ?3)
                  AND (?4 IS NULL OR first_fetched_at <= ?4)
            )
            SELECT payload_json, first_fetched_at, origin
            FROM ranked
            WHERE rn = 1
            ORDER BY obs_date ASC",
        )?;

        let rows = stmt.query_map(params![source_key, &from_str, &to_str, &as_of_str], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;

        let mut records = Vec::new();
        for row in rows {
            let (payload_json, raw_ts, raw_origin) = row?;
            let value: XetraEntry = serde_json::from_str(&payload_json)?;
            records.push(CachedRecord {
                value,
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "first_fetched_at")?,
                origin: RecordOrigin::parse_db_str(&raw_origin)?,
            });
        }
        records.sort();
        Ok(records)
    }

    /// Atomically imports Investing.com CSV entries under `source_key`.
    pub(crate) fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let fetch = NewFetchRecord {
            provider: ProviderKind::Investing,
            endpoint: "csv_import".to_string(),
            origin: RecordOrigin::Import,
            fetched_at: metadata.recorded_at,
            request_json: serde_json::json!({
                "source_key": source_key,
                "count": entries.len(),
            })
            .to_string(),
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units: 0,
            row_count: u64::try_from(entries.len()).unwrap_or(u64::MAX),
            provenance: metadata.provenance.clone(),
        };

        let tx = self.conn.transaction()?;
        let fetch_id = Self::insert_fetch_tx(&tx, &fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(metadata.recorded_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;
        let mut min_date: Option<NaiveDate> = None;
        let mut max_date: Option<NaiveDate> = None;

        for entry in entries {
            min_date = Some(min_date.map_or(entry.date, |d| d.min(entry.date)));
            max_date = Some(max_date.map_or(entry.date, |d| d.max(entry.date)));

            let obs_date = TimestampCodec::format_date(entry.date);
            let payload_json = serde_json::to_string(entry)?;

            let exact: Option<i64> = tx
                .query_row(
                    "SELECT observation_id
                     FROM investing_observations
                     WHERE source_key = ?1 AND obs_date = ?2
                       AND first_fetched_at = ?3 AND payload_json = ?4
                     LIMIT 1",
                    params![source_key, &obs_date, &fetched_at_str, &payload_json],
                    |r| r.get(0),
                )
                .optional()?;

            let observation_id = if let Some(id) = exact {
                deduplicated_records += 1;
                id
            } else {
                let latest: Option<(i64, String, String, String)> = tx
                    .query_row(
                        "SELECT observation_id, first_fetched_at, last_confirmed_at, payload_json
                         FROM investing_observations
                         WHERE source_key = ?1 AND obs_date = ?2
                         ORDER BY first_fetched_at DESC, observation_id DESC
                         LIMIT 1",
                        params![source_key, &obs_date],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;

                if let Some((id, first_ts, last_ts, existing_payload)) = latest
                    && first_ts <= fetched_at_str
                    && existing_payload == payload_json
                {
                    if fetched_at_str > last_ts {
                        tx.execute(
                            "UPDATE investing_observations
                             SET last_confirmed_at = ?1
                             WHERE observation_id = ?2",
                            params![&fetched_at_str, id],
                        )?;
                    }
                    deduplicated_records += 1;
                    id
                } else {
                    tx.execute(
                        "INSERT INTO investing_observations (
                            source_key, obs_date, first_fetched_at,
                            last_confirmed_at, origin, payload_json
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![
                            source_key,
                            &obs_date,
                            &fetched_at_str,
                            &fetched_at_str,
                            RecordOrigin::Import.as_str(),
                            &payload_json
                        ],
                    )?;
                    inserted_versions += 1;
                    tx.last_insert_rowid()
                }
            };

            tx.execute(
                "INSERT OR IGNORE INTO investing_fetch_links (fetch_id, observation_id)
                 VALUES (?1, ?2)",
                params![fetch_id, observation_id],
            )?;
        }

        if let (Some(start), Some(end)) = (min_date, max_date) {
            let coverage = [NewCoverageSpan {
                scope_key: source_key.to_string(),
                range_start: TimestampCodec::format_date(start),
                range_end: TimestampCodec::format_date(end),
                depth: CoverageDepth::Partial,
            }];
            Self::insert_coverage_tx(
                &tx,
                fetch_id,
                ProviderKind::Investing,
                metadata.recorded_at,
                &coverage,
            )?;
        }

        tx.commit()?;

        Ok(ImportReport {
            fetch_id,
            inserted_versions,
            deduplicated_records,
        })
    }

    /// Queries bitemporally resolved Investing.com entries for `source_key`.
    pub(crate) fn query_investing(
        &self,
        source_key: &str,
        date_from: Option<NaiveDate>,
        date_to: Option<NaiveDate>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Vec<CachedRecord<InvestingEntry>>, CacheError> {
        let from_str = date_from.map(TimestampCodec::format_date);
        let to_str = date_to.map(TimestampCodec::format_date);
        let as_of_str = as_of.map(TimestampCodec::format_utc);

        let mut stmt = self.conn.prepare(
            "WITH ranked AS (
                SELECT
                    payload_json,
                    first_fetched_at,
                    origin,
                    obs_date,
                    ROW_NUMBER() OVER (
                        PARTITION BY source_key, obs_date
                        ORDER BY first_fetched_at DESC, observation_id DESC
                    ) AS rn
                FROM investing_observations
                WHERE source_key = ?1
                  AND (?2 IS NULL OR obs_date >= ?2)
                  AND (?3 IS NULL OR obs_date <= ?3)
                  AND (?4 IS NULL OR first_fetched_at <= ?4)
            )
            SELECT payload_json, first_fetched_at, origin
            FROM ranked
            WHERE rn = 1
            ORDER BY obs_date ASC",
        )?;

        let rows = stmt.query_map(params![source_key, &from_str, &to_str, &as_of_str], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;

        let mut records = Vec::new();
        for row in rows {
            let (payload_json, raw_ts, raw_origin) = row?;
            let value: InvestingEntry = serde_json::from_str(&payload_json)?;
            records.push(CachedRecord {
                value,
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "first_fetched_at")?,
                origin: RecordOrigin::parse_db_str(&raw_origin)?,
            });
        }
        records.sort();
        Ok(records)
    }

    /// Returns all Xetra observation versions associated with `fetch_id`.
    pub(crate) fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM xetra_observations o
             INNER JOIN xetra_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_date ASC, o.observation_id ASC",
        )?;
        Self::collect_observation_versions(&mut stmt, params![fetch_id])
    }

    /// Returns all Investing.com observation versions associated with `fetch_id`.
    pub(crate) fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM investing_observations o
             INNER JOIN investing_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_date ASC, o.observation_id ASC",
        )?;
        Self::collect_observation_versions(&mut stmt, params![fetch_id])
    }
}
