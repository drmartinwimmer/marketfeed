use crate::error::CacheError;
use crate::store::{NewCoverageSpan, NewFetchRecord, SqliteStore, TimestampCodec};
use crate::types::{CachedRecord, ImportReport, ObservationVersion, RecordOrigin};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::marketstack::MarketstackEodEntry;
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    /// Atomically persists a Marketstack fetch or import batch along with its deduplicated
    /// observations, fetch links, coverage spans, and (for live fetches) reset failure state.
    pub(crate) fn record_marketstack_batch(
        &mut self,
        fetch: &NewFetchRecord,
        entries: &[MarketstackEodEntry],
        coverage: &[NewCoverageSpan],
    ) -> Result<ImportReport, CacheError> {
        let tx = self.conn.transaction()?;
        let fetch_id = Self::insert_fetch_tx(&tx, fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;

        for entry in entries {
            let obs_date = TimestampCodec::format_date(entry.date.date_naive());
            let obs_ts = TimestampCodec::format_utc(entry.date);
            let payload_json = serde_json::to_string(entry)?;

            let exact: Option<i64> = tx
                .query_row(
                    "SELECT observation_id
                     FROM marketstack_eod_observations
                     WHERE symbol = ?1 AND exchange = ?2 AND obs_date = ?3
                       AND first_fetched_at = ?4 AND payload_json = ?5
                     LIMIT 1",
                    params![
                        &entry.symbol,
                        &entry.exchange,
                        &obs_date,
                        &fetched_at_str,
                        &payload_json
                    ],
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
                         FROM marketstack_eod_observations
                         WHERE symbol = ?1 AND exchange = ?2 AND obs_date = ?3
                         ORDER BY first_fetched_at DESC, observation_id DESC
                         LIMIT 1",
                        params![&entry.symbol, &entry.exchange, &obs_date],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;

                if let Some((id, first_ts, last_ts, existing_payload)) = latest
                    && first_ts <= fetched_at_str
                    && existing_payload == payload_json
                {
                    if fetched_at_str > last_ts {
                        tx.execute(
                            "UPDATE marketstack_eod_observations
                             SET last_confirmed_at = ?1
                             WHERE observation_id = ?2",
                            params![&fetched_at_str, id],
                        )?;
                    }
                    deduplicated_records += 1;
                    id
                } else {
                    tx.execute(
                        "INSERT INTO marketstack_eod_observations (
                            symbol, exchange, obs_date, obs_timestamp,
                            first_fetched_at, last_confirmed_at, origin, payload_json
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            &entry.symbol,
                            &entry.exchange,
                            &obs_date,
                            &obs_ts,
                            &fetched_at_str,
                            &fetched_at_str,
                            fetch.origin.as_str(),
                            &payload_json
                        ],
                    )?;
                    inserted_versions += 1;
                    tx.last_insert_rowid()
                }
            };

            tx.execute(
                "INSERT OR IGNORE INTO marketstack_eod_fetch_links (fetch_id, observation_id)
                 VALUES (?1, ?2)",
                params![fetch_id, observation_id],
            )?;
        }

        Self::insert_coverage_tx(&tx, fetch_id, fetch.provider, fetch.fetched_at, coverage)?;
        if matches!(fetch.origin, RecordOrigin::LiveFetch) {
            Self::record_success_state_tx(&tx, fetch.provider, fetch.fetched_at)?;
        }
        tx.commit()?;

        Ok(ImportReport {
            fetch_id,
            inserted_versions,
            deduplicated_records,
        })
    }

    /// Queries bitemporally resolved Marketstack EOD records ordered chronologically.
    pub(crate) fn query_marketstack_eod(
        &self,
        symbols: &[String],
        exchange: Option<&str>,
        date_from: Option<NaiveDate>,
        date_to: Option<NaiveDate>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Vec<CachedRecord<MarketstackEodEntry>>, CacheError> {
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
                    symbol,
                    exchange,
                    ROW_NUMBER() OVER (
                        PARTITION BY symbol, exchange, obs_date
                        ORDER BY first_fetched_at DESC, observation_id DESC
                    ) AS rn
                FROM marketstack_eod_observations
                WHERE symbol = ?1
                  AND (?2 IS NULL OR exchange = ?2)
                  AND (?3 IS NULL OR obs_date >= ?3)
                  AND (?4 IS NULL OR obs_date <= ?4)
                  AND (?5 IS NULL OR first_fetched_at <= ?5)
            )
            SELECT payload_json, first_fetched_at, origin
            FROM ranked
            WHERE rn = 1
            ORDER BY obs_date ASC, symbol ASC, exchange ASC",
        )?;

        let mut records = Vec::new();
        for symbol in symbols {
            let rows = stmt.query_map(
                params![symbol, exchange, &from_str, &to_str, &as_of_str],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )?;
            for row in rows {
                let (payload_json, raw_ts, raw_origin) = row?;
                let value: MarketstackEodEntry = serde_json::from_str(&payload_json)?;
                records.push(CachedRecord {
                    value,
                    fetched_at: TimestampCodec::parse_utc(&raw_ts, "first_fetched_at")?,
                    origin: RecordOrigin::parse_db_str(&raw_origin)?,
                });
            }
        }

        records.sort();
        Ok(records)
    }

    /// Returns all Marketstack observation versions associated with `fetch_id` via membership
    /// links.
    pub(crate) fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM marketstack_eod_observations o
             INNER JOIN marketstack_eod_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_date ASC, o.symbol ASC, o.exchange ASC, o.observation_id ASC",
        )?;
        Self::collect_observation_versions(&mut stmt, params![fetch_id])
    }

    /// Returns all stored bitemporal versions for a Marketstack `(symbol, date)` across time.
    pub(crate) fn marketstack_observation_history(
        &self,
        symbol: &str,
        exchange: Option<&str>,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        let obs_date = TimestampCodec::format_date(date);
        let mut stmt = self.conn.prepare(
            "SELECT observation_id, first_fetched_at, last_confirmed_at, origin, payload_json
             FROM marketstack_eod_observations
             WHERE symbol = ?1
               AND (?2 IS NULL OR exchange = ?2)
               AND obs_date = ?3
             ORDER BY first_fetched_at ASC, observation_id ASC",
        )?;
        Self::collect_observation_versions(&mut stmt, params![symbol, exchange, &obs_date])
    }
}
