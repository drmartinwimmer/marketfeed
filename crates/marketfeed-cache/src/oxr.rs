use crate::config::OxrCacheConfig;
use crate::db::{
    CoverageDepth, NewCoverageSpan, NewFetchRecord, ObservationTable, SqliteDb, TimestampCodec,
    UpsertMeta,
};
use crate::error::CacheError;
use crate::model::{
    CacheGap, CacheResult, CoverageSpan, DateRange, FetchOutcome, FetchRequestMeta,
    FreshnessStatus, ImportMetadata, ImportReport, ObservationVersion, OxrEndpointKind,
    ProviderKind, RecordOrigin, RefreshMode, SpanNormalizer, TimeSpan, UpdateReport, UpdateStatus,
};
use crate::throttle::ThrottleGate;
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::oxr::{
    OxrAlternativeMode, OxrClient, OxrError, OxrHistoricalRequest, OxrLatestRequest, OxrRates,
};
use rusqlite::params;

/// Static-dispatch upstream transport for OpenExchangeRates.
pub trait OxrUpstream {
    /// Fetches `/api/latest.json`.
    ///
    /// # Errors
    ///
    /// Returns [`OxrError`] when the upstream request fails.
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError>;

    /// Fetches `/api/historical/{date}.json`.
    ///
    /// # Errors
    ///
    /// Returns [`OxrError`] when the upstream request fails.
    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError>;
}

impl OxrUpstream for OxrClient {
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
        Self::latest(self, request)
    }

    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
        Self::historical(self, request)
    }
}

/// Persistence, update, query, and audit operations for OpenExchangeRates snapshots.
pub(crate) struct OxrStore;

impl OxrStore {
    fn scope_key(base: &str, kind: OxrEndpointKind) -> String {
        format!("{base}:{}", kind.as_ref())
    }

    pub(crate) fn update_latest<U: OxrUpstream>(
        db: &mut SqliteDb,
        config: &OxrCacheConfig,
        client: &U,
        base: &str,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        Self::check_base_currency_non_empty(base)?;
        let scope = Self::scope_key(base, OxrEndpointKind::Latest);
        let today = now.date_naive();

        if matches!(mode, RefreshMode::IfStale) {
            let stored = db.coverage_spans(ProviderKind::Oxr, &scope, None)?;
            if let Some(last_at) = stored.iter().map(|s| s.fetched_at).max()
                && matches!(
                    config.latest_freshness.evaluate_freshness(last_at, now)?,
                    FreshnessStatus::Fresh
                )
            {
                return Ok(UpdateReport::up_to_date());
            }
        }

        if let Some(blocked) = ThrottleGate::check(db, ProviderKind::Oxr, &config.throttle, 1, now)?
        {
            return Ok(UpdateReport::blocked(
                blocked,
                vec![CacheGap {
                    span: TimeSpan::Dates(DateRange {
                        start: today,
                        end: today,
                    }),
                }],
            ));
        }

        // Always fetch the unfiltered full currency sheet including alternative/crypto currencies.
        let request = OxrLatestRequest::new()
            .with_base(base)
            .with_alternative(OxrAlternativeMode::IncludeAlternative);
        let meta = FetchRequestMeta::OxrLatest {
            base: base.to_string(),
        };

        match client.latest(&request) {
            Ok(rates) => {
                let obs_date = DateTime::from_timestamp(rates.timestamp, 0)
                    .map_or(today, |dt| dt.date_naive());
                let date_str = TimestampCodec::format_date(obs_date);
                let coverage = [NewCoverageSpan {
                    scope_key: scope,
                    range_start: date_str.clone(),
                    range_end: date_str,
                    depth: CoverageDepth::Partial,
                }];
                let fetch =
                    NewFetchRecord::live_success(ProviderKind::Oxr, "latest", now, meta, 1, 1);
                let report =
                    Self::record_batch(db, &fetch, &[(OxrEndpointKind::Latest, rates)], &coverage)?;
                Ok(UpdateReport::from_import(1, report))
            }
            Err(err) => {
                Self::record_failure(db, config, "latest", now, meta, &err)?;
                Err(CacheError::Oxr(err))
            }
        }
    }

    pub(crate) fn update_historical<U: OxrUpstream>(
        db: &mut SqliteDb,
        config: &OxrCacheConfig,
        client: &U,
        base: &str,
        range: DateRange,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        Self::check_base_currency_non_empty(base)?;
        let Some(yesterday) = now.date_naive().pred_opt() else {
            return Ok(UpdateReport::up_to_date());
        };
        let hist_end = range.end.min(yesterday);
        if range.start > hist_end {
            return Ok(UpdateReport::up_to_date());
        }
        let target = DateRange::new(range.start, hist_end)?;
        let scope = Self::scope_key(base, OxrEndpointKind::Historical);
        let stored = db.coverage_spans(ProviderKind::Oxr, &scope, None)?;
        let covered = SqliteDb::parse_date_ranges(&stored)?;
        let missing_ranges = match mode {
            RefreshMode::Force => vec![target],
            RefreshMode::IfStale => SpanNormalizer::uncovered_date_ranges(target, covered),
        };
        if missing_ranges.is_empty() {
            return Ok(UpdateReport::up_to_date());
        }

        let mut total_cost = 0_u64;
        let mut inserted = 0_usize;
        let mut deduped = 0_usize;
        let mut remaining_gaps = Vec::new();
        let mut final_status = UpdateStatus::Updated;

        for (idx, missing) in missing_ranges.iter().enumerate() {
            let outcome =
                Self::fetch_historical_subrange(db, config, client, base, &scope, *missing, now)?;
            total_cost = total_cost.saturating_add(outcome.cost_units);
            inserted += outcome.inserted_versions;
            deduped += outcome.deduplicated_records;
            remaining_gaps.extend(outcome.remaining_gaps);
            if !matches!(outcome.status, UpdateStatus::Updated) {
                final_status = outcome.status;
                remaining_gaps.extend(missing_ranges.iter().skip(idx + 1).map(|r| CacheGap {
                    span: TimeSpan::Dates(*r),
                }));
                break;
            }
        }

        Ok(UpdateReport {
            status: final_status,
            cost_units: total_cost,
            inserted_versions: inserted,
            deduplicated_records: deduped,
            remaining_gaps: SpanNormalizer::normalize_gaps(remaining_gaps),
        })
    }

    fn fetch_historical_subrange<U: OxrUpstream>(
        db: &mut SqliteDb,
        config: &OxrCacheConfig,
        client: &U,
        base: &str,
        scope: &str,
        range: DateRange,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        let mut day = range.start;
        let mut total_cost = 0_u64;
        let mut inserted = 0_usize;
        let mut deduped = 0_usize;

        while day <= range.end {
            if let Some(blocked) =
                ThrottleGate::check(db, ProviderKind::Oxr, &config.throttle, 1, now)?
            {
                return Ok(UpdateReport {
                    status: blocked,
                    cost_units: total_cost,
                    inserted_versions: inserted,
                    deduplicated_records: deduped,
                    remaining_gaps: vec![CacheGap {
                        span: TimeSpan::Dates(DateRange {
                            start: day,
                            end: range.end,
                        }),
                    }],
                });
            }

            let request = OxrHistoricalRequest::new(day)
                .with_base(base)
                .with_alternative(OxrAlternativeMode::IncludeAlternative);
            let meta = FetchRequestMeta::OxrHistorical {
                base: base.to_string(),
                date: day,
            };

            match client.historical(&request) {
                Ok(rates) => {
                    let date_str = TimestampCodec::format_date(day);
                    let coverage = [NewCoverageSpan {
                        scope_key: scope.to_string(),
                        range_start: date_str.clone(),
                        range_end: date_str,
                        depth: CoverageDepth::Partial,
                    }];
                    let fetch = NewFetchRecord::live_success(
                        ProviderKind::Oxr,
                        "historical",
                        now,
                        meta,
                        1,
                        1,
                    );
                    let report = Self::record_batch(
                        db,
                        &fetch,
                        &[(OxrEndpointKind::Historical, rates)],
                        &coverage,
                    )?;
                    total_cost = total_cost.saturating_add(1);
                    inserted += report.inserted_versions;
                    deduped += report.deduplicated_records;
                }
                Err(err) => {
                    Self::record_failure(db, config, "historical", now, meta, &err)?;
                    return Err(CacheError::Oxr(err));
                }
            }

            let Some(next) = day.succ_opt() else {
                break;
            };
            day = next;
        }

        Ok(UpdateReport {
            status: UpdateStatus::Updated,
            cost_units: total_cost,
            inserted_versions: inserted,
            deduplicated_records: deduped,
            remaining_gaps: Vec::new(),
        })
    }

    pub(crate) fn query(
        db: &SqliteDb,
        config: &OxrCacheConfig,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        Self::check_base_currency_non_empty(base)?;
        let from_str = range.map(|r| TimestampCodec::format_date(r.start));
        let to_str = range.map(|r| TimestampCodec::format_date(r.end));
        let as_of_str = as_of.map(TimestampCodec::format_utc);

        let mut stmt = db.conn().prepare(
            "WITH ranked AS (
                SELECT payload_json, first_fetched_at, origin, obs_timestamp,
                    ROW_NUMBER() OVER (
                        PARTITION BY base, endpoint_kind, obs_timestamp
                        ORDER BY first_fetched_at DESC, observation_id DESC
                    ) AS rn
                FROM oxr_observations
                WHERE base = ?1
                  AND (?2 IS NULL OR obs_date >= ?2)
                  AND (?3 IS NULL OR obs_date <= ?3)
                  AND (?4 IS NULL OR first_fetched_at <= ?4)
            )
            SELECT payload_json, first_fetched_at, origin
            FROM ranked WHERE rn = 1 ORDER BY obs_timestamp ASC",
        )?;
        let mut records = SqliteDb::collect_cached_records(
            &mut stmt,
            params![base, &from_str, &to_str, &as_of_str],
        )?;
        records.sort();

        let eval_now = as_of.unwrap_or(now);
        let hist_scope = Self::scope_key(base, OxrEndpointKind::Historical);
        let latest_scope = Self::scope_key(base, OxrEndpointKind::Latest);
        let stored_hist = db.coverage_spans(ProviderKind::Oxr, &hist_scope, as_of)?;
        let stored_latest = db.coverage_spans(ProviderKind::Oxr, &latest_scope, as_of)?;

        let mut coverage = Vec::with_capacity(stored_hist.len() + stored_latest.len());
        let mut all_covered_dates = Vec::new();

        for (spans, is_latest) in [(&stored_hist, false), (&stored_latest, true)] {
            for row in spans {
                let dr = DateRange::new(
                    TimestampCodec::parse_date(&row.range_start, "range_start")?,
                    TimestampCodec::parse_date(&row.range_end, "range_end")?,
                )?;
                all_covered_dates.push(dr);
                let freshness = if is_latest {
                    config
                        .latest_freshness
                        .evaluate_freshness(row.fetched_at, eval_now)?
                } else {
                    FreshnessStatus::Fresh
                };
                coverage.push(CoverageSpan {
                    span: TimeSpan::Dates(dr),
                    fetched_at: row.fetched_at,
                    freshness,
                });
            }
        }

        let gaps = range.map_or_else(Vec::new, |req| {
            SpanNormalizer::uncovered_date_ranges(req, all_covered_dates)
                .into_iter()
                .map(|r| CacheGap {
                    span: TimeSpan::Dates(r),
                })
                .collect()
        });

        Ok(CacheResult {
            records,
            coverage: SpanNormalizer::normalize_coverage(coverage),
            gaps: SpanNormalizer::normalize_gaps(gaps),
        })
    }

    pub(crate) fn import(
        db: &mut SqliteDb,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let mut pairs = Vec::with_capacity(rates.len());
        let mut coverage = Vec::with_capacity(rates.len());

        for sheet in rates {
            let obs_dt = DateTime::from_timestamp(sheet.timestamp, 0).ok_or_else(|| {
                CacheError::InvalidInput {
                    message: format!("invalid OXR Unix timestamp {}", sheet.timestamp),
                }
            })?;
            let date_str = TimestampCodec::format_date(obs_dt.date_naive());
            coverage.push(NewCoverageSpan {
                scope_key: Self::scope_key(&sheet.base, endpoint_kind),
                range_start: date_str.clone(),
                range_end: date_str,
                depth: CoverageDepth::Partial,
            });
            pairs.push((endpoint_kind, sheet.clone()));
        }

        let fetch = NewFetchRecord::import(
            ProviderKind::Oxr,
            format!("import_{}", endpoint_kind.as_ref()),
            metadata,
            FetchRequestMeta::Import {
                source_key: None,
                oxr_endpoint_kind: Some(endpoint_kind),
                count: rates.len(),
            },
            rates.len(),
        );
        Self::record_batch(db, &fetch, &pairs, &coverage)
    }

    pub(crate) fn observations_for_fetch(
        db: &SqliteDb,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        let mut stmt = db.conn().prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM oxr_observations o
             INNER JOIN oxr_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_timestamp ASC, o.observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(&mut stmt, params![fetch_id])
    }

    pub(crate) fn observation_history(
        db: &SqliteDb,
        base: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        Self::check_base_currency_non_empty(base)?;
        let mut stmt = db.conn().prepare(
            "SELECT observation_id, first_fetched_at, last_confirmed_at, origin, payload_json
             FROM oxr_observations
             WHERE base = ?1 AND obs_date = ?2
             ORDER BY obs_timestamp ASC, first_fetched_at ASC, observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(
            &mut stmt,
            params![base, TimestampCodec::format_date(date)],
        )
    }

    fn record_batch(
        db: &mut SqliteDb,
        fetch: &NewFetchRecord,
        rates: &[(OxrEndpointKind, OxrRates)],
        coverage: &[NewCoverageSpan],
    ) -> Result<ImportReport, CacheError> {
        let tx = db.transaction()?;
        let fetch_id = SqliteDb::insert_fetch_tx(&tx, fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;

        for (endpoint_kind, rate_sheet) in rates {
            let obs_dt = DateTime::from_timestamp(rate_sheet.timestamp, 0).ok_or_else(|| {
                CacheError::InvalidInput {
                    message: format!("invalid OXR Unix timestamp {}", rate_sheet.timestamp),
                }
            })?;
            let obs_date = TimestampCodec::format_date(obs_dt.date_naive());
            let payload_json = serde_json::to_string(rate_sheet)?;

            let meta = UpsertMeta {
                fetch_id,
                fetched_at_str: &fetched_at_str,
                payload_json: &payload_json,
            };
            let inserted = ObservationTable::Oxr.upsert_and_link_tx(
                &tx,
                meta,
                params![
                    &rate_sheet.base,
                    endpoint_kind.as_ref(),
                    rate_sheet.timestamp,
                    &fetched_at_str,
                    &payload_json
                ],
                params![
                    &rate_sheet.base,
                    endpoint_kind.as_ref(),
                    rate_sheet.timestamp
                ],
                |tx| {
                    tx.execute(
                        "INSERT INTO oxr_observations
                            (base, endpoint_kind, obs_date, obs_timestamp,
                             first_fetched_at, last_confirmed_at, origin, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            &rate_sheet.base,
                            endpoint_kind.as_ref(),
                            &obs_date,
                            rate_sheet.timestamp,
                            &fetched_at_str,
                            &fetched_at_str,
                            fetch.origin.as_ref(),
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

        SqliteDb::insert_coverage_tx(&tx, fetch_id, fetch.provider, fetch.fetched_at, coverage)?;
        if matches!(fetch.origin, RecordOrigin::LiveFetch) {
            SqliteDb::record_success_state_tx(&tx, fetch.provider, fetch.fetched_at)?;
        }
        tx.commit()?;

        Ok(ImportReport {
            fetch_id,
            inserted_versions,
            deduplicated_records,
        })
    }

    fn record_failure(
        db: &mut SqliteDb,
        config: &OxrCacheConfig,
        endpoint: &str,
        fetched_at: DateTime<Utc>,
        request: FetchRequestMeta,
        err: &OxrError,
    ) -> Result<(), CacheError> {
        let (outcome, cost_units) = Self::classify_error(err);
        let fetch = NewFetchRecord::live_failure(
            ProviderKind::Oxr,
            endpoint,
            fetched_at,
            request,
            outcome,
            err.to_string(),
            cost_units,
        );
        let _ = ThrottleGate::record_failure(db, &config.backoff, &fetch)?;
        Ok(())
    }

    fn classify_error(err: &OxrError) -> (FetchOutcome, u64) {
        match err {
            OxrError::UnexpectedStatus { status: 429, .. } => (FetchOutcome::RateLimited, 1),
            OxrError::Server(server) if server.status == 429 => (FetchOutcome::RateLimited, 1),
            OxrError::UnexpectedStatus { .. } | OxrError::Server(_) | OxrError::Json(_) => {
                (FetchOutcome::Error, 1)
            }
            OxrError::MissingAppId | OxrError::InvalidBaseUrl(_) | OxrError::Http(_) => {
                (FetchOutcome::Error, 0)
            }
        }
    }

    fn check_base_currency_non_empty(base: &str) -> Result<(), CacheError> {
        if base.trim().is_empty() {
            return Err(CacheError::InvalidInput {
                message: "OXR base currency must not be empty".to_string(),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{QuotaRule, QuotaWindow, SqliteStorageConfig, ThrottleConfig};
    use chrono::{NaiveDate, TimeZone};
    use googletest::prelude::*;
    use rust_decimal::Decimal;
    use std::cell::RefCell;
    use std::collections::{BTreeMap, VecDeque};

    struct FakeOxr {
        historical_calls: RefCell<Vec<OxrHistoricalRequest>>,
        latest_calls: RefCell<Vec<OxrLatestRequest>>,
        historical_responses: RefCell<VecDeque<Result<OxrRates, OxrError>>>,
        latest_responses: RefCell<VecDeque<Result<OxrRates, OxrError>>>,
    }

    impl OxrUpstream for FakeOxr {
        fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
            self.latest_calls.borrow_mut().push(request.clone());
            self.latest_responses
                .borrow_mut()
                .pop_front()
                .ok_or_else(|| OxrError::UnexpectedStatus {
                    status: 500,
                    body: "empty mock".to_string(),
                })?
        }

        fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
            self.historical_calls.borrow_mut().push(request.clone());
            self.historical_responses
                .borrow_mut()
                .pop_front()
                .ok_or_else(|| OxrError::UnexpectedStatus {
                    status: 500,
                    body: "empty mock".to_string(),
                })?
        }
    }

    fn sheet(ts: i64, eur: i64) -> OxrRates {
        OxrRates {
            timestamp: ts,
            base: "USD".to_string(),
            rates: BTreeMap::from([
                ("EUR".to_string(), Decimal::new(eur, 2)),
                ("BTC".to_string(), Decimal::new(12, 6)),
            ]),
            disclaimer: "https://openexchangerates.org/terms".to_string(),
            license: "https://openexchangerates.org/license".to_string(),
        }
    }

    #[googletest::test]
    fn update_oxr_fetches_full_sheet_caches_historical_permanently_and_reports_quota_gaps()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let cfg = OxrCacheConfig {
            throttle: ThrottleConfig {
                rules: vec![QuotaRule {
                    max_units: 1,
                    window: QuotaWindow::CalendarMonth,
                }],
            },
            ..Default::default()
        };
        let d1 = NaiveDate::from_ymd_opt(2025, 4, 1).ok_or("d1")?;
        let d2 = NaiveDate::from_ymd_opt(2025, 4, 2).ok_or("d2")?;
        let now = Utc
            .with_ymd_and_hms(2025, 4, 5, 12, 0, 0)
            .single()
            .ok_or("now")?;
        let ts1 = Utc
            .with_ymd_and_hms(2025, 4, 1, 23, 59, 59)
            .single()
            .ok_or("ts1")?
            .timestamp();

        let client = FakeOxr {
            historical_calls: RefCell::new(Vec::new()),
            latest_calls: RefCell::new(Vec::new()),
            historical_responses: RefCell::new(VecDeque::from([Ok(sheet(ts1, 92))])),
            latest_responses: RefCell::new(VecDeque::new()),
        };

        // Monthly cap is 1: day 1 succeeds, day 2 stops cleanly with remaining_gaps.
        let report = OxrStore::update_historical(
            &mut db,
            &cfg,
            &client,
            "USD",
            DateRange::new(d1, d2)?,
            RefreshMode::IfStale,
            now,
        )?;
        assert_that!(report.status, pat!(UpdateStatus::QuotaExceeded { .. }));
        assert_that!(report.cost_units, eq(1));
        assert_that!(report.remaining_gaps.len(), eq(1));

        let hist_calls = client.historical_calls.borrow();
        let req = hist_calls.first().ok_or("missing hist call")?;
        assert_that!(req.symbols.is_empty(), is_true());
        assert_that!(req.alternative, eq(OxrAlternativeMode::IncludeAlternative));

        // Read-only query sees full sheet (EUR + BTC) for day 1 and gap for day 2.
        let res = OxrStore::query(&db, &cfg, "USD", Some(DateRange::new(d1, d2)?), None, now)?;
        assert_that!(res.records.len(), eq(1));
        assert_that!(res.gaps.len(), eq(1));
        let stored_sheet = res.records.first().ok_or("missing sheet")?;
        assert_that!(stored_sheet.value.rates.contains_key("BTC"), is_true());
        Ok(())
    }

    #[googletest::test]
    fn update_latest_and_import_respect_freshness_and_audit_links()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let cfg = OxrCacheConfig::default();
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 4, 10, 0, 0)
            .single()
            .ok_or("t0")?;
        let client = FakeOxr {
            historical_calls: RefCell::new(Vec::new()),
            latest_calls: RefCell::new(Vec::new()),
            historical_responses: RefCell::new(VecDeque::new()),
            latest_responses: RefCell::new(VecDeque::from([Ok(sheet(t0.timestamp(), 91))])),
        };

        let r1 = OxrStore::update_latest(&mut db, &cfg, &client, "USD", RefreshMode::IfStale, t0)?;
        assert_that!(r1.status, eq(UpdateStatus::Updated));
        assert_that!(r1.inserted_versions, eq(1));

        // Second call at same timestamp is still fresh -> UpToDate, no upstream call.
        let r2 = OxrStore::update_latest(&mut db, &cfg, &client, "USD", RefreshMode::IfStale, t0)?;
        assert_that!(r2.status, eq(UpdateStatus::UpToDate));
        assert_that!(client.latest_calls.borrow().len(), eq(1));

        let imp = OxrStore::import(
            &mut db,
            OxrEndpointKind::Historical,
            &[sheet(t0.timestamp() - 86_400, 90)],
            &ImportMetadata::new(t0).with_provenance("archive"),
        )?;
        assert_that!(imp.inserted_versions, eq(1));
        assert_that!(
            OxrStore::observations_for_fetch(&db, imp.fetch_id)?.len(),
            eq(1)
        );
        Ok(())
    }
}
