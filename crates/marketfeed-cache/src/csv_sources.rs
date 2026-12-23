use crate::db::{
    CoverageDepth, NewCoverageSpan, NewFetchRecord, ObservationTable, SqliteDb, TimestampCodec,
    UpsertMeta,
};
use crate::error::CacheError;
use crate::model::{
    CacheResult, DateRange, FetchRequestMeta, FreshnessStatus, ImportMetadata, ImportReport,
    ObservationVersion, ProviderKind, RecordOrigin,
};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::investing::InvestingEntry;
use marketfeed::xetra::XetraEntry;
use rusqlite::params;

/// Persistence, idempotent import, query, and audit operations for offline CSV sources (`Xetra`
/// and `Investing.com`).
pub(crate) struct CsvStore;

impl CsvStore {
    pub(crate) fn import_xetra(
        db: &mut SqliteDb,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        Self::check_source_key_non_empty(source_key)?;
        Self::import_entries(
            db,
            CsvTable::Xetra,
            source_key,
            entries,
            |entry| entry.date,
            metadata,
        )
    }

    pub(crate) fn import_investing(
        db: &mut SqliteDb,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        Self::check_source_key_non_empty(source_key)?;
        Self::import_entries(
            db,
            CsvTable::Investing,
            source_key,
            entries,
            |entry| entry.date,
            metadata,
        )
    }

    pub(crate) fn query_xetra(
        db: &SqliteDb,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError> {
        Self::check_source_key_non_empty(source_key)?;
        Self::query_entries(db, CsvTable::Xetra, source_key, range, as_of)
    }

    pub(crate) fn query_investing(
        db: &SqliteDb,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError> {
        Self::check_source_key_non_empty(source_key)?;
        Self::query_entries(db, CsvTable::Investing, source_key, range, as_of)
    }

    pub(crate) fn xetra_observations_for_fetch(
        db: &SqliteDb,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        let mut stmt = db.conn().prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM xetra_observations o
             INNER JOIN xetra_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_date ASC, o.observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(&mut stmt, params![fetch_id])
    }

    pub(crate) fn investing_observations_for_fetch(
        db: &SqliteDb,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        let mut stmt = db.conn().prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM investing_observations o
             INNER JOIN investing_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_date ASC, o.observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(&mut stmt, params![fetch_id])
    }

    pub(crate) fn xetra_observation_history(
        db: &SqliteDb,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        Self::check_source_key_non_empty(source_key)?;
        let mut stmt = db.conn().prepare(
            "SELECT observation_id, first_fetched_at, last_confirmed_at, origin, payload_json
             FROM xetra_observations
             WHERE source_key = ?1 AND obs_date = ?2
             ORDER BY first_fetched_at ASC, observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(
            &mut stmt,
            params![source_key, TimestampCodec::format_date(date)],
        )
    }

    pub(crate) fn investing_observation_history(
        db: &SqliteDb,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        Self::check_source_key_non_empty(source_key)?;
        let mut stmt = db.conn().prepare(
            "SELECT observation_id, first_fetched_at, last_confirmed_at, origin, payload_json
             FROM investing_observations
             WHERE source_key = ?1 AND obs_date = ?2
             ORDER BY first_fetched_at ASC, observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(
            &mut stmt,
            params![source_key, TimestampCodec::format_date(date)],
        )
    }

    fn import_entries<T, F>(
        db: &mut SqliteDb,
        table: CsvTable,
        source_key: &str,
        entries: &[T],
        date_of: F,
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>
    where
        T: serde::Serialize,
        F: Fn(&T) -> NaiveDate,
    {
        let fetch = NewFetchRecord::import(
            table.provider(),
            "csv_import",
            metadata,
            FetchRequestMeta::Import {
                source_key: Some(source_key.to_string()),
                oxr_endpoint_kind: None,
                count: entries.len(),
            },
            entries.len(),
        );

        let tx = db.transaction()?;
        let fetch_id = SqliteDb::insert_fetch_tx(&tx, &fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(metadata.recorded_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;
        let mut min_date: Option<NaiveDate> = None;
        let mut max_date: Option<NaiveDate> = None;

        for entry in entries {
            let entry_date = date_of(entry);
            min_date = Some(min_date.map_or(entry_date, |d| d.min(entry_date)));
            max_date = Some(max_date.map_or(entry_date, |d| d.max(entry_date)));

            let obs_date = TimestampCodec::format_date(entry_date);
            let payload_json = serde_json::to_string(entry)?;

            let meta = UpsertMeta {
                fetch_id,
                fetched_at_str: &fetched_at_str,
                payload_json: &payload_json,
            };
            let inserted = table.observation_table().upsert_and_link_tx(
                &tx,
                meta,
                params![source_key, &obs_date, &fetched_at_str, &payload_json],
                params![source_key, &obs_date],
                |tx| {
                    tx.execute(
                        table.insert_obs_sql(),
                        params![
                            source_key,
                            &obs_date,
                            &fetched_at_str,
                            &fetched_at_str,
                            RecordOrigin::Import.as_ref(),
                            &payload_json
                        ],
                    )?;
                    Ok(tx.last_insert_rowid())
                },
            )?;
            if inserted {
                inserted_versions += 1;
            } else {
                deduplicated_records += 1;
            }
        }

        if let (Some(start), Some(end)) = (min_date, max_date) {
            let coverage = [NewCoverageSpan::dates(
                source_key,
                start,
                end,
                CoverageDepth::Partial,
            )];
            SqliteDb::insert_coverage_tx(
                &tx,
                fetch_id,
                table.provider(),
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

    fn query_entries<T>(
        db: &SqliteDb,
        table: CsvTable,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<T>, CacheError>
    where
        T: serde::de::DeserializeOwned + Ord,
    {
        let from_str = range.map(|r| TimestampCodec::format_date(r.start));
        let to_str = range.map(|r| TimestampCodec::format_date(r.end));
        let as_of_str = as_of.map(TimestampCodec::format_utc);

        let mut stmt = db.conn().prepare(table.query_latest_sql())?;
        let mut records = SqliteDb::collect_cached_records(
            &mut stmt,
            params![source_key, &from_str, &to_str, &as_of_str],
        )?;
        records.sort();

        let stored_spans = db.coverage_spans(table.provider(), source_key, as_of)?;
        Ok(CacheResult {
            records,
            coverage: SqliteDb::build_date_coverage(&stored_spans, |_, _| {
                Ok(FreshnessStatus::Fresh)
            })?,
            gaps: SqliteDb::compute_date_gaps(range, &stored_spans)?,
        })
    }

    fn check_source_key_non_empty(source_key: &str) -> Result<(), CacheError> {
        if source_key.trim().is_empty() {
            return Err(CacheError::InvalidInput {
                message: "source_key must not be empty".to_string(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
enum CsvTable {
    Xetra,
    Investing,
}

impl CsvTable {
    const fn provider(self) -> ProviderKind {
        match self {
            Self::Xetra => ProviderKind::Xetra,
            Self::Investing => ProviderKind::Investing,
        }
    }

    const fn observation_table(self) -> ObservationTable {
        match self {
            Self::Xetra => ObservationTable::Xetra,
            Self::Investing => ObservationTable::Investing,
        }
    }

    const fn insert_obs_sql(self) -> &'static str {
        match self {
            Self::Xetra => {
                "INSERT INTO xetra_observations (
                    source_key, obs_date, first_fetched_at, last_confirmed_at, origin, payload_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
            }
            Self::Investing => {
                "INSERT INTO investing_observations (
                    source_key, obs_date, first_fetched_at, last_confirmed_at, origin, payload_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
            }
        }
    }

    const fn query_latest_sql(self) -> &'static str {
        match self {
            Self::Xetra => {
                "WITH ranked AS (
                    SELECT payload_json, first_fetched_at, origin, obs_date,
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
                 SELECT payload_json, first_fetched_at, origin FROM ranked
                 WHERE rn = 1 ORDER BY obs_date ASC"
            }
            Self::Investing => {
                "WITH ranked AS (
                    SELECT payload_json, first_fetched_at, origin, obs_date,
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
                 SELECT payload_json, first_fetched_at, origin FROM ranked
                 WHERE rn = 1 ORDER BY obs_date ASC"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SqliteStorageConfig;
    use chrono::TimeZone;
    use googletest::prelude::*;
    use rust_decimal::Decimal;

    #[googletest::test]
    fn import_and_query_csv_sources_is_idempotent_and_reports_gaps()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 10, 12, 0, 0)
            .single()
            .ok_or("t0")?;
        let d1 = NaiveDate::from_ymd_opt(2025, 4, 2).ok_or("d1")?;
        let d2 = NaiveDate::from_ymd_opt(2025, 4, 3).ok_or("d2")?;
        let meta = ImportMetadata::new(t0).with_provenance("enr.csv");

        let xetra = vec![
            XetraEntry {
                date: d1,
                open: Decimal::from(40),
                close: Decimal::from(41),
                high: Decimal::from(42),
                low: Decimal::from(39),
                volume: 10_000,
                volume_units: 250,
            },
            XetraEntry {
                date: d2,
                open: Decimal::from(41),
                close: Decimal::from(43),
                high: Decimal::from(44),
                low: Decimal::from(40),
                volume: 12_000,
                volume_units: 300,
            },
        ];

        let r1 = CsvStore::import_xetra(&mut db, "DE000ENER6Y0", &xetra, &meta)?;
        assert_that!(r1.inserted_versions, eq(2));
        assert_that!(r1.deduplicated_records, eq(0));

        let r2 = CsvStore::import_xetra(&mut db, "DE000ENER6Y0", &xetra, &meta)?;
        assert_that!(r2.inserted_versions, eq(0));
        assert_that!(r2.deduplicated_records, eq(2));

        let investing = vec![InvestingEntry {
            date: d1,
            price: Some(Decimal::from(150)),
            open: None,
            high: None,
            low: None,
            volume: Some(Decimal::from(12_500)),
            change_percent: Some(Decimal::new(125, 2)),
        }];
        let inv = CsvStore::import_investing(&mut db, "GOOG", &investing, &meta)?;
        assert_that!(inv.inserted_versions, eq(1));

        let wide = DateRange::new(
            NaiveDate::from_ymd_opt(2025, 4, 1).ok_or("start")?,
            NaiveDate::from_ymd_opt(2025, 4, 4).ok_or("end")?,
        )?;
        let res = CsvStore::query_xetra(&db, "DE000ENER6Y0", Some(wide), None)?;
        assert_that!(res.records.len(), eq(2));
        assert_that!(res.gaps.len(), eq(2));
        assert_that!(
            CsvStore::xetra_observations_for_fetch(&db, r1.fetch_id)?.len(),
            eq(2)
        );
        assert_that!(
            CsvStore::investing_observations_for_fetch(&db, inv.fetch_id)?.len(),
            eq(1)
        );
        Ok(())
    }
}
