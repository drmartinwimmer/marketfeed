use crate::error::CacheError;
use crate::store::{NewCoverageSpan, NewFetchRecord, SqliteStore, TimestampCodec};
use crate::types::{CachedRecord, ImportReport, ObservationVersion, OxrEndpointKind, RecordOrigin};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::oxr::OxrRates;
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    /// Atomically persists OpenExchangeRates snapshots, fetch links, coverage spans, and state.
    pub(crate) fn record_oxr_batch(
        &mut self,
        fetch: &NewFetchRecord,
        rates: &[(OxrEndpointKind, OxrRates)],
        coverage: &[NewCoverageSpan],
    ) -> Result<ImportReport, CacheError> {
        let tx = self.conn.transaction()?;
        let fetch_id = Self::insert_fetch_tx(&tx, fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;

        for (endpoint_kind, rate_sheet) in rates {
            let obs_dt = DateTime::from_timestamp(rate_sheet.timestamp, 0).ok_or_else(|| {
                CacheError::InvalidQuery {
                    message: format!("invalid OXR Unix timestamp {}", rate_sheet.timestamp),
                }
            })?;
            let obs_date = TimestampCodec::format_date(obs_dt.date_naive());
            let payload_json = serde_json::to_string(rate_sheet)?;

            let exact: Option<i64> = tx
                .query_row(
                    "SELECT observation_id
                     FROM oxr_observations
                     WHERE base = ?1 AND endpoint_kind = ?2 AND obs_timestamp = ?3
                       AND first_fetched_at = ?4 AND payload_json = ?5
                     LIMIT 1",
                    params![
                        &rate_sheet.base,
                        endpoint_kind.as_str(),
                        rate_sheet.timestamp,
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
                         FROM oxr_observations
                         WHERE base = ?1 AND endpoint_kind = ?2 AND obs_timestamp = ?3
                         ORDER BY first_fetched_at DESC, observation_id DESC
                         LIMIT 1",
                        params![
                            &rate_sheet.base,
                            endpoint_kind.as_str(),
                            rate_sheet.timestamp
                        ],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;

                if let Some((id, first_ts, last_ts, existing_payload)) = latest
                    && first_ts <= fetched_at_str
                    && existing_payload == payload_json
                {
                    if fetched_at_str > last_ts {
                        tx.execute(
                            "UPDATE oxr_observations
                             SET last_confirmed_at = ?1
                             WHERE observation_id = ?2",
                            params![&fetched_at_str, id],
                        )?;
                    }
                    deduplicated_records += 1;
                    id
                } else {
                    tx.execute(
                        "INSERT INTO oxr_observations (
                            base, endpoint_kind, obs_date, obs_timestamp,
                            first_fetched_at, last_confirmed_at, origin, payload_json
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            &rate_sheet.base,
                            endpoint_kind.as_str(),
                            &obs_date,
                            rate_sheet.timestamp,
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
                "INSERT OR IGNORE INTO oxr_fetch_links (fetch_id, observation_id)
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

    /// Queries bitemporally resolved OXR snapshots ordered chronologically, optionally projecting
    /// `rates` to `symbols` on read without altering stored full sheets.
    pub(crate) fn query_oxr_rates(
        &self,
        base: &str,
        symbols: &[String],
        date_from: Option<NaiveDate>,
        date_to: Option<NaiveDate>,
        endpoint_kind: Option<OxrEndpointKind>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Vec<CachedRecord<OxrRates>>, CacheError> {
        let from_str = date_from.map(TimestampCodec::format_date);
        let to_str = date_to.map(TimestampCodec::format_date);
        let kind_str = endpoint_kind.map(OxrEndpointKind::as_str);
        let as_of_str = as_of.map(TimestampCodec::format_utc);

        let mut stmt = self.conn.prepare(
            "WITH ranked AS (
                SELECT
                    payload_json,
                    first_fetched_at,
                    origin,
                    obs_timestamp,
                    ROW_NUMBER() OVER (
                        PARTITION BY base, endpoint_kind, obs_timestamp
                        ORDER BY first_fetched_at DESC, observation_id DESC
                    ) AS rn
                FROM oxr_observations
                WHERE base = ?1
                  AND (?2 IS NULL OR endpoint_kind = ?2)
                  AND (?3 IS NULL OR obs_date >= ?3)
                  AND (?4 IS NULL OR obs_date <= ?4)
                  AND (?5 IS NULL OR first_fetched_at <= ?5)
            )
            SELECT payload_json, first_fetched_at, origin
            FROM ranked
            WHERE rn = 1
            ORDER BY obs_timestamp ASC",
        )?;

        let rows = stmt.query_map(
            params![base, kind_str, &from_str, &to_str, &as_of_str],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )?;

        let mut records = Vec::new();
        for row in rows {
            let (payload_json, raw_ts, raw_origin) = row?;
            let mut value: OxrRates = serde_json::from_str(&payload_json)?;
            if !symbols.is_empty() {
                value.rates.retain(|code, _| symbols.contains(code));
            }
            records.push(CachedRecord {
                value,
                fetched_at: TimestampCodec::parse_utc(&raw_ts, "first_fetched_at")?,
                origin: RecordOrigin::parse_db_str(&raw_origin)?,
            });
        }

        records.sort();
        Ok(records)
    }

    /// Returns all OXR observation versions associated with `fetch_id`.
    pub(crate) fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM oxr_observations o
             INNER JOIN oxr_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_timestamp ASC, o.observation_id ASC",
        )?;
        Self::collect_observation_versions(&mut stmt, params![fetch_id])
    }
}
