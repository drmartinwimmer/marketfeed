use crate::error::CacheError;
use crate::store::{NewCoverageSpan, NewFetchRecord, SqliteStore, TimestampCodec};
use crate::types::{CachedRecord, ImportReport, ObservationVersion, RecordOrigin};
use chrono::{DateTime, Utc};
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    /// Atomically persists CoinMarketCap asset quotes, fetch links, coverage spans, and state.
    pub(crate) fn record_coinmarketcap_batch(
        &mut self,
        fetch: &NewFetchRecord,
        quotes: &[CoinmarketcapAssetQuote],
        fallback_timestamp: DateTime<Utc>,
        coverage: &[NewCoverageSpan],
    ) -> Result<ImportReport, CacheError> {
        let tx = self.conn.transaction()?;
        let fetch_id = Self::insert_fetch_tx(&tx, fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;

        for quote in quotes {
            let asset_id = i64::try_from(quote.id).map_err(|err| CacheError::InvalidQuery {
                message: format!(
                    "CoinMarketCap asset id {} exceeds i64 range: {err}",
                    quote.id
                ),
            })?;
            let obs_ts =
                TimestampCodec::format_utc(quote.last_updated.unwrap_or(fallback_timestamp));
            let payload_json = serde_json::to_string(quote)?;

            let exact: Option<i64> = tx
                .query_row(
                    "SELECT observation_id
                     FROM coinmarketcap_observations
                     WHERE asset_id = ?1 AND obs_timestamp = ?2
                       AND first_fetched_at = ?3 AND payload_json = ?4
                     LIMIT 1",
                    params![asset_id, &obs_ts, &fetched_at_str, &payload_json],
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
                         FROM coinmarketcap_observations
                         WHERE asset_id = ?1 AND obs_timestamp = ?2
                         ORDER BY first_fetched_at DESC, observation_id DESC
                         LIMIT 1",
                        params![asset_id, &obs_ts],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;

                if let Some((id, first_ts, last_ts, existing_payload)) = latest
                    && first_ts <= fetched_at_str
                    && existing_payload == payload_json
                {
                    if fetched_at_str > last_ts {
                        tx.execute(
                            "UPDATE coinmarketcap_observations
                             SET last_confirmed_at = ?1
                             WHERE observation_id = ?2",
                            params![&fetched_at_str, id],
                        )?;
                    }
                    deduplicated_records += 1;
                    id
                } else {
                    tx.execute(
                        "INSERT INTO coinmarketcap_observations (
                            asset_id, symbol, obs_timestamp,
                            first_fetched_at, last_confirmed_at, origin, payload_json
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            asset_id,
                            &quote.symbol,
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
                "INSERT OR IGNORE INTO coinmarketcap_fetch_links (fetch_id, observation_id)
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

    /// Queries bitemporally resolved CoinMarketCap asset quote snapshots ordered chronologically.
    pub(crate) fn query_coinmarketcap_quotes(
        &self,
        symbols: &[String],
        from: Option<DateTime<Utc>>,
        to: Option<DateTime<Utc>>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<Vec<CachedRecord<CoinmarketcapAssetQuote>>, CacheError> {
        let from_str = from.map(TimestampCodec::format_utc);
        let to_str = to.map(TimestampCodec::format_utc);
        let as_of_str = as_of.map(TimestampCodec::format_utc);

        let mut stmt = self.conn.prepare(
            "WITH ranked AS (
                SELECT
                    payload_json,
                    first_fetched_at,
                    origin,
                    obs_timestamp,
                    asset_id,
                    ROW_NUMBER() OVER (
                        PARTITION BY asset_id, obs_timestamp
                        ORDER BY first_fetched_at DESC, observation_id DESC
                    ) AS rn
                FROM coinmarketcap_observations
                WHERE symbol = ?1
                  AND (?2 IS NULL OR obs_timestamp >= ?2)
                  AND (?3 IS NULL OR obs_timestamp <= ?3)
                  AND (?4 IS NULL OR first_fetched_at <= ?4)
            )
            SELECT payload_json, first_fetched_at, origin
            FROM ranked
            WHERE rn = 1
            ORDER BY obs_timestamp ASC, asset_id ASC",
        )?;

        let mut records = Vec::new();
        for symbol in symbols {
            let rows = stmt.query_map(params![symbol, &from_str, &to_str, &as_of_str], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (payload_json, raw_ts, raw_origin) = row?;
                let value: CoinmarketcapAssetQuote = serde_json::from_str(&payload_json)?;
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

    /// Returns all CoinMarketCap observation versions associated with `fetch_id`.
    pub(crate) fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        let mut stmt = self.conn.prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM coinmarketcap_observations o
             INNER JOIN coinmarketcap_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_timestamp ASC, o.asset_id ASC, o.observation_id ASC",
        )?;
        Self::collect_observation_versions(&mut stmt, params![fetch_id])
    }
}
