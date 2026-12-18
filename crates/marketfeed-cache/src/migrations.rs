use crate::error::CacheError;
use rusqlite::Connection;

/// Manages embedded forward-only SQLite schema migrations gated by `PRAGMA user_version`.
pub struct SchemaMigrator;

impl SchemaMigrator {
    /// Latest schema version supported by this crate.
    pub const LATEST_VERSION: u32 = 1;

    /// Ordered list of forward-only migration SQL scripts (`index 0` upgrades `v0 -> v1`).
    const MIGRATIONS: &'static [(u32, &'static str)] = &[(
        1,
        r"
        CREATE TABLE fetches (
            fetch_id      INTEGER PRIMARY KEY AUTOINCREMENT,
            provider      TEXT    NOT NULL,
            endpoint      TEXT    NOT NULL,
            origin        TEXT    NOT NULL,
            fetched_at    TEXT    NOT NULL,
            request_json  TEXT    NOT NULL,
            outcome       TEXT    NOT NULL,
            error_message TEXT,
            cost_units    INTEGER NOT NULL DEFAULT 0,
            row_count     INTEGER NOT NULL DEFAULT 0,
            provenance    TEXT
        );

        CREATE INDEX idx_fetches_provider_time
            ON fetches (provider, fetched_at);

        CREATE INDEX idx_fetches_provider_origin_time
            ON fetches (provider, origin, fetched_at);

        CREATE TABLE coverage_spans (
            span_id         INTEGER PRIMARY KEY AUTOINCREMENT,
            fetch_id        INTEGER NOT NULL REFERENCES fetches(fetch_id),
            provider        TEXT    NOT NULL,
            scope_key       TEXT    NOT NULL,
            range_start     TEXT    NOT NULL,
            range_end       TEXT    NOT NULL,
            fetched_at      TEXT    NOT NULL,
            is_full_history INTEGER NOT NULL DEFAULT 0
        );

        CREATE INDEX idx_coverage_provider_scope
            ON coverage_spans (provider, scope_key, range_start, range_end);

        CREATE TABLE provider_failure_state (
            provider             TEXT    PRIMARY KEY,
            last_success_at      TEXT,
            last_failure_at      TEXT,
            consecutive_failures INTEGER NOT NULL DEFAULT 0,
            retry_after          TEXT,
            last_error           TEXT
        );

        CREATE TABLE marketstack_eod_observations (
            observation_id    INTEGER PRIMARY KEY AUTOINCREMENT,
            symbol            TEXT    NOT NULL,
            exchange          TEXT    NOT NULL,
            obs_date          TEXT    NOT NULL,
            obs_timestamp     TEXT    NOT NULL,
            first_fetched_at  TEXT    NOT NULL,
            last_confirmed_at TEXT    NOT NULL,
            origin            TEXT    NOT NULL,
            payload_json      TEXT    NOT NULL
        );

        CREATE INDEX idx_ms_eod_symbol_date
            ON marketstack_eod_observations (symbol, obs_date, first_fetched_at);

        CREATE INDEX idx_ms_eod_natural_key
            ON marketstack_eod_observations (symbol, exchange, obs_date, first_fetched_at, observation_id);

        CREATE TABLE marketstack_eod_fetch_links (
            fetch_id       INTEGER NOT NULL REFERENCES fetches(fetch_id),
            observation_id INTEGER NOT NULL REFERENCES marketstack_eod_observations(observation_id),
            PRIMARY KEY (fetch_id, observation_id)
        );

        CREATE TABLE coinmarketcap_observations (
            observation_id    INTEGER PRIMARY KEY AUTOINCREMENT,
            asset_id          INTEGER NOT NULL,
            symbol            TEXT    NOT NULL,
            obs_timestamp     TEXT    NOT NULL,
            first_fetched_at  TEXT    NOT NULL,
            last_confirmed_at TEXT    NOT NULL,
            origin            TEXT    NOT NULL,
            payload_json      TEXT    NOT NULL
        );

        CREATE INDEX idx_cmc_symbol_time
            ON coinmarketcap_observations (symbol, obs_timestamp, first_fetched_at);

        CREATE INDEX idx_cmc_natural_key
            ON coinmarketcap_observations (asset_id, obs_timestamp, first_fetched_at, observation_id);

        CREATE TABLE coinmarketcap_fetch_links (
            fetch_id       INTEGER NOT NULL REFERENCES fetches(fetch_id),
            observation_id INTEGER NOT NULL REFERENCES coinmarketcap_observations(observation_id),
            PRIMARY KEY (fetch_id, observation_id)
        );

        CREATE TABLE oxr_observations (
            observation_id    INTEGER PRIMARY KEY AUTOINCREMENT,
            base              TEXT    NOT NULL,
            endpoint_kind     TEXT    NOT NULL,
            obs_date          TEXT    NOT NULL,
            obs_timestamp     INTEGER NOT NULL,
            first_fetched_at  TEXT    NOT NULL,
            last_confirmed_at TEXT    NOT NULL,
            origin            TEXT    NOT NULL,
            payload_json      TEXT    NOT NULL
        );

        CREATE INDEX idx_oxr_base_date
            ON oxr_observations (base, obs_date, obs_timestamp, first_fetched_at);

        CREATE INDEX idx_oxr_natural_key
            ON oxr_observations (base, endpoint_kind, obs_timestamp, first_fetched_at, observation_id);

        CREATE TABLE oxr_fetch_links (
            fetch_id       INTEGER NOT NULL REFERENCES fetches(fetch_id),
            observation_id INTEGER NOT NULL REFERENCES oxr_observations(observation_id),
            PRIMARY KEY (fetch_id, observation_id)
        );

        CREATE TABLE xetra_observations (
            observation_id    INTEGER PRIMARY KEY AUTOINCREMENT,
            source_key        TEXT    NOT NULL,
            obs_date          TEXT    NOT NULL,
            first_fetched_at  TEXT    NOT NULL,
            last_confirmed_at TEXT    NOT NULL,
            origin            TEXT    NOT NULL,
            payload_json      TEXT    NOT NULL
        );

        CREATE INDEX idx_xetra_natural_key
            ON xetra_observations (source_key, obs_date, first_fetched_at, observation_id);

        CREATE TABLE xetra_fetch_links (
            fetch_id       INTEGER NOT NULL REFERENCES fetches(fetch_id),
            observation_id INTEGER NOT NULL REFERENCES xetra_observations(observation_id),
            PRIMARY KEY (fetch_id, observation_id)
        );

        CREATE TABLE investing_observations (
            observation_id    INTEGER PRIMARY KEY AUTOINCREMENT,
            source_key        TEXT    NOT NULL,
            obs_date          TEXT    NOT NULL,
            first_fetched_at  TEXT    NOT NULL,
            last_confirmed_at TEXT    NOT NULL,
            origin            TEXT    NOT NULL,
            payload_json      TEXT    NOT NULL
        );

        CREATE INDEX idx_investing_natural_key
            ON investing_observations (source_key, obs_date, first_fetched_at, observation_id);

        CREATE TABLE investing_fetch_links (
            fetch_id       INTEGER NOT NULL REFERENCES fetches(fetch_id),
            observation_id INTEGER NOT NULL REFERENCES investing_observations(observation_id),
            PRIMARY KEY (fetch_id, observation_id)
        );
        ",
    )];

    /// Reads the current `PRAGMA user_version` from `conn`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::Sqlite`] or [`CacheError::InvalidSchemaVersion`] if the pragma value
    /// is negative or out of `u32` bounds.
    pub fn current_version(conn: &Connection) -> Result<u32, CacheError> {
        let raw: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        u32::try_from(raw).map_err(|_int_err| CacheError::InvalidSchemaVersion { version: raw })
    }

    /// Runs all pending forward-only migrations inside transactions and fails fast if the database
    /// schema is newer than [`Self::LATEST_VERSION`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::UnsupportedSchemaVersion`] if the database is newer than supported, or
    /// [`CacheError::Sqlite`] if a migration statement fails.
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
