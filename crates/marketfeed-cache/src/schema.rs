use crate::error::CacheError;
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{Connection, OptionalExtension, Params, Transaction, params};
use std::str::FromStr;

/// Manages embedded forward-only SQLite schema migrations gated by `PRAGMA user_version`.
pub struct SchemaMigrator;

impl SchemaMigrator {
    /// Latest schema version supported by this crate.
    pub const LATEST_VERSION: u32 = 1;

    const MIGRATIONS: &'static [(u32, &'static str)] =
        &[(1, include_str!("migrations/v001_initial.sql"))];

    /// Reads the current `PRAGMA user_version` from `conn`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::Sqlite`] or [`CacheError::InvalidSchemaVersion`].
    pub fn current_version(conn: &Connection) -> Result<u32, CacheError> {
        let raw: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        u32::try_from(raw).map_err(|_int_err| CacheError::InvalidSchemaVersion { version: raw })
    }

    /// Runs all pending forward-only migrations inside transactions and fails fast if the database
    /// schema is newer than [`Self::LATEST_VERSION`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::UnsupportedSchemaVersion`] or [`CacheError::Sqlite`].
    pub fn migrate(conn: &mut Connection) -> Result<u32, CacheError> {
        let current = Self::current_version(conn)?;
        if current > Self::LATEST_VERSION {
            return Err(CacheError::UnsupportedSchemaVersion {
                found: current,
                supported: Self::LATEST_VERSION,
            });
        }

        let mut version = current;
        for &(target_version, sql) in Self::MIGRATIONS {
            if target_version <= version {
                continue;
            }
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", target_version)?;
            tx.commit()?;
            version = target_version;
        }

        Ok(version)
    }
}

/// Fixed-width UTC timestamp and ISO date codec so SQLite `TEXT` comparisons match chronological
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

    pub(crate) fn parse_enum<T: FromStr>(raw: &str, column: &'static str) -> Result<T, CacheError>
    where
        T::Err: std::fmt::Display,
    {
        raw.parse::<T>().map_err(|err| CacheError::CorruptData {
            column,
            detail: format!("invalid value `{raw}`: {err}"),
        })
    }

    pub(crate) fn parse_u64(raw: i64, column: &'static str) -> Result<u64, CacheError> {
        u64::try_from(raw).map_err(|err| CacheError::CorruptData {
            column,
            detail: format!("invalid {column} {raw}: {err}"),
        })
    }
}

/// Identifies one of the five provider observation tables for shared bitemporal deduplication.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ObservationTable {
    MarketstackEod,
    Coinmarketcap,
    Oxr,
    Xetra,
    Investing,
}

/// Fetch metadata passed to [`ObservationTable::upsert_and_link_tx`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct UpsertMeta<'a> {
    pub(crate) fetch_id: i64,
    pub(crate) fetched_at_str: &'a str,
    pub(crate) payload_json: &'a str,
}

impl ObservationTable {
    const fn select_exact_sql(self) -> &'static str {
        match self {
            Self::MarketstackEod => {
                "SELECT observation_id FROM marketstack_eod_observations
                 WHERE symbol = ?1 AND exchange = ?2 AND obs_date = ?3
                   AND first_fetched_at = ?4 AND payload_json = ?5 LIMIT 1"
            }
            Self::Coinmarketcap => {
                "SELECT observation_id FROM coinmarketcap_observations
                 WHERE asset_id = ?1 AND obs_timestamp = ?2
                   AND first_fetched_at = ?3 AND payload_json = ?4 LIMIT 1"
            }
            Self::Oxr => {
                "SELECT observation_id FROM oxr_observations
                 WHERE base = ?1 AND endpoint_kind = ?2 AND obs_timestamp = ?3
                   AND first_fetched_at = ?4 AND payload_json = ?5 LIMIT 1"
            }
            Self::Xetra => {
                "SELECT observation_id FROM xetra_observations
                 WHERE source_key = ?1 AND obs_date = ?2
                   AND first_fetched_at = ?3 AND payload_json = ?4 LIMIT 1"
            }
            Self::Investing => {
                "SELECT observation_id FROM investing_observations
                 WHERE source_key = ?1 AND obs_date = ?2
                   AND first_fetched_at = ?3 AND payload_json = ?4 LIMIT 1"
            }
        }
    }

    const fn select_latest_sql(self) -> &'static str {
        match self {
            Self::MarketstackEod => {
                "SELECT observation_id, first_fetched_at, last_confirmed_at, payload_json
                 FROM marketstack_eod_observations
                 WHERE symbol = ?1 AND exchange = ?2 AND obs_date = ?3
                 ORDER BY first_fetched_at DESC, observation_id DESC LIMIT 1"
            }
            Self::Coinmarketcap => {
                "SELECT observation_id, first_fetched_at, last_confirmed_at, payload_json
                 FROM coinmarketcap_observations
                 WHERE asset_id = ?1 AND obs_timestamp = ?2
                 ORDER BY first_fetched_at DESC, observation_id DESC LIMIT 1"
            }
            Self::Oxr => {
                "SELECT observation_id, first_fetched_at, last_confirmed_at, payload_json
                 FROM oxr_observations
                 WHERE base = ?1 AND endpoint_kind = ?2 AND obs_timestamp = ?3
                 ORDER BY first_fetched_at DESC, observation_id DESC LIMIT 1"
            }
            Self::Xetra => {
                "SELECT observation_id, first_fetched_at, last_confirmed_at, payload_json
                 FROM xetra_observations
                 WHERE source_key = ?1 AND obs_date = ?2
                 ORDER BY first_fetched_at DESC, observation_id DESC LIMIT 1"
            }
            Self::Investing => {
                "SELECT observation_id, first_fetched_at, last_confirmed_at, payload_json
                 FROM investing_observations
                 WHERE source_key = ?1 AND obs_date = ?2
                 ORDER BY first_fetched_at DESC, observation_id DESC LIMIT 1"
            }
        }
    }

    const fn update_confirmed_sql(self) -> &'static str {
        match self {
            Self::MarketstackEod => {
                "UPDATE marketstack_eod_observations SET last_confirmed_at = ?1 WHERE observation_id = ?2"
            }
            Self::Coinmarketcap => {
                "UPDATE coinmarketcap_observations SET last_confirmed_at = ?1 WHERE observation_id = ?2"
            }
            Self::Oxr => {
                "UPDATE oxr_observations SET last_confirmed_at = ?1 WHERE observation_id = ?2"
            }
            Self::Xetra => {
                "UPDATE xetra_observations SET last_confirmed_at = ?1 WHERE observation_id = ?2"
            }
            Self::Investing => {
                "UPDATE investing_observations SET last_confirmed_at = ?1 WHERE observation_id = ?2"
            }
        }
    }

    const fn insert_link_sql(self) -> &'static str {
        match self {
            Self::MarketstackEod => {
                "INSERT OR IGNORE INTO marketstack_eod_fetch_links (fetch_id, observation_id) VALUES (?1, ?2)"
            }
            Self::Coinmarketcap => {
                "INSERT OR IGNORE INTO coinmarketcap_fetch_links (fetch_id, observation_id) VALUES (?1, ?2)"
            }
            Self::Oxr => {
                "INSERT OR IGNORE INTO oxr_fetch_links (fetch_id, observation_id) VALUES (?1, ?2)"
            }
            Self::Xetra => {
                "INSERT OR IGNORE INTO xetra_fetch_links (fetch_id, observation_id) VALUES (?1, ?2)"
            }
            Self::Investing => {
                "INSERT OR IGNORE INTO investing_fetch_links (fetch_id, observation_id) VALUES (?1, ?2)"
            }
        }
    }

    /// Deduplicates an incoming observation against exact or latest-version matches, inserts a new
    /// version via `insert_fn` when needed, and records the `fetch_id <-> observation_id` link.
    /// Returns `true` when a new observation version was inserted.
    pub(crate) fn upsert_and_link_tx<P1, P2, F>(
        self,
        tx: &Transaction<'_>,
        meta: UpsertMeta<'_>,
        exact_params: P1,
        latest_params: P2,
        insert_fn: F,
    ) -> Result<bool, CacheError>
    where
        P1: Params,
        P2: Params,
        F: FnOnce(&Transaction<'_>) -> Result<i64, CacheError>,
    {
        let exact_id: Option<i64> = tx
            .query_row(self.select_exact_sql(), exact_params, |r| r.get(0))
            .optional()?;
        let (observation_id, inserted) = if let Some(id) = exact_id {
            (id, false)
        } else {
            let latest: Option<(i64, String, String, String)> = tx
                .query_row(self.select_latest_sql(), latest_params, |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()?;
            if let Some((id, first_ts, last_ts, existing_payload)) = latest
                && first_ts.as_str() <= meta.fetched_at_str
                && existing_payload == meta.payload_json
            {
                if meta.fetched_at_str > last_ts.as_str() {
                    tx.execute(
                        self.update_confirmed_sql(),
                        params![meta.fetched_at_str, id],
                    )?;
                }
                (id, false)
            } else {
                (insert_fn(tx)?, true)
            }
        };

        tx.execute(
            self.insert_link_sql(),
            params![meta.fetch_id, observation_id],
        )?;
        Ok(inserted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use googletest::prelude::*;

    #[googletest::test]
    fn migrate_in_memory_db_sets_latest_version_and_is_idempotent()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut conn = Connection::open_in_memory()?;
        assert_that!(SchemaMigrator::current_version(&conn)?, eq(0));
        assert_that!(
            SchemaMigrator::migrate(&mut conn)?,
            eq(SchemaMigrator::LATEST_VERSION)
        );
        assert_that!(
            SchemaMigrator::migrate(&mut conn)?,
            eq(SchemaMigrator::LATEST_VERSION)
        );
        Ok(())
    }

    #[googletest::test]
    fn format_utc_timestamps_sort_lexicographically_across_subseconds()
    -> Result<(), Box<dyn std::error::Error>> {
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t1")?;
        let t2 = t1 + Duration::milliseconds(500);
        assert_that!(
            TimestampCodec::format_utc(t1) < TimestampCodec::format_utc(t2),
            is_true()
        );
        assert_that!(
            TimestampCodec::parse_utc(&TimestampCodec::format_utc(t2), "ts")?,
            eq(t2)
        );
        Ok(())
    }
}
