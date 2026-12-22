use crate::config::MarketstackCacheConfig;
use crate::db::{
    CoverageDepth, NewCoverageSpan, NewFetchRecord, ObservationTable, SqliteDb, TimestampCodec,
    UpsertMeta,
};
use crate::error::CacheError;
use crate::model::{
    CacheGap, CacheResult, DateRange, FetchOutcome, FetchRequestMeta, FreshnessStatus,
    ImportMetadata, ImportReport, ObservationVersion, ProviderKind, RecordOrigin, RefreshMode,
    SpanNormalizer, TimeSpan, UpdateReport, UpdateStatus,
};
use crate::throttle::ThrottleGate;
use chrono::{DateTime, Days, NaiveDate, Utc};
use marketfeed::marketstack::{
    MarketstackClient, MarketstackEodEntry, MarketstackEodFetch, MarketstackEodRequest,
    MarketstackError, PaginationCompletion,
};
use marketfeed::pagination::{PageLimit, SortOrder};
use rusqlite::params;
use std::collections::BTreeMap;

/// Static-dispatch upstream transport for Marketstack `/v2/eod` using `marketfeed`'s transparent
/// pagination abstraction.
pub trait MarketstackUpstream {
    /// Executes a paginated Marketstack `/v2/eod` request and returns entries plus HTTP request
    /// count.
    ///
    /// # Errors
    ///
    /// Returns [`MarketstackError`] when the upstream request fails.
    fn eod_with_stats(
        &self,
        request: &MarketstackEodRequest,
    ) -> Result<MarketstackEodFetch, MarketstackError>;
}

impl MarketstackUpstream for MarketstackClient {
    fn eod_with_stats(
        &self,
        request: &MarketstackEodRequest,
    ) -> Result<MarketstackEodFetch, MarketstackError> {
        Self::eod_with_stats(self, request)
    }
}

/// Persistence, update, query, and audit operations for Marketstack EOD data.
pub(crate) struct MarketstackStore;

impl MarketstackStore {
    pub(crate) fn update_recent<U: MarketstackUpstream>(
        db: &mut SqliteDb,
        config: &MarketstackCacheConfig,
        client: &U,
        symbols: &[String],
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        Self::check_symbols_non_empty(symbols)?;
        let today = now.date_naive();
        let tail_start = Self::tail_start(today, config.recent_tail_days);
        let tail_range = DateRange::new(tail_start, today)?;
        let stale = Self::find_stale_tail_symbols(db, config, symbols, tail_start, mode, now)?;
        if stale.is_empty() {
            return Ok(UpdateReport::up_to_date());
        }
        if let Some(blocked) =
            ThrottleGate::check(db, ProviderKind::Marketstack, &config.throttle, 1, now)?
        {
            return Ok(UpdateReport::blocked(
                blocked,
                vec![CacheGap {
                    span: TimeSpan::Dates(tail_range),
                }],
            ));
        }

        let one_page = PageLimit::pages(1).ok_or_else(|| CacheError::InvalidConfig {
            message: "expected non-zero PageLimit::pages(1)".to_string(),
        })?;
        let request = MarketstackEodRequest::new(stale.iter().cloned())
            .with_limit(one_page)
            .with_sort(SortOrder::Desc);
        let meta = FetchRequestMeta::MarketstackRecent {
            symbols: stale.clone(),
        };
        let (cost, report) =
            Self::execute_and_record(db, config, client, &request, meta, now, |f| {
                Self::recent_coverage(
                    &stale,
                    tail_range,
                    &f.entries,
                    f.completion == PaginationCompletion::Complete,
                )
            })?;
        Ok(UpdateReport::from_import(cost, report))
    }

    pub(crate) fn update_history<U: MarketstackUpstream>(
        db: &mut SqliteDb,
        config: &MarketstackCacheConfig,
        client: &U,
        symbol: &str,
        range: Option<DateRange>,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        Self::check_symbols_non_empty(&[symbol])?;
        if let Some(target_range) = range {
            return Self::backfill_range(db, config, client, symbol, target_range, mode, now);
        }
        Self::reload_full_history(db, config, client, symbol, mode, now)
    }

    pub(crate) fn query(
        db: &SqliteDb,
        config: &MarketstackCacheConfig,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        Self::check_symbols_non_empty(&[symbol])?;
        let mut stmt = db.conn().prepare(
            "WITH ranked AS (
                SELECT payload_json, first_fetched_at, origin, obs_date, exchange,
                    ROW_NUMBER() OVER (
                        PARTITION BY symbol, exchange, obs_date
                        ORDER BY first_fetched_at DESC, observation_id DESC
                    ) AS rn
                FROM marketstack_eod_observations
                WHERE symbol = ?1
                  AND (?2 IS NULL OR obs_date >= ?2)
                  AND (?3 IS NULL OR obs_date <= ?3)
                  AND (?4 IS NULL OR first_fetched_at <= ?4)
            )
            SELECT payload_json, first_fetched_at, origin
            FROM ranked WHERE rn = 1 ORDER BY obs_date ASC, exchange ASC",
        )?;
        let mut records = SqliteDb::collect_cached_records(
            &mut stmt,
            params![
                symbol,
                range.map(|r| TimestampCodec::format_date(r.start)),
                range.map(|r| TimestampCodec::format_date(r.end)),
                as_of.map(TimestampCodec::format_utc),
            ],
        )?;
        records.sort();

        let eval_now = as_of.unwrap_or(now);
        let tail_start = Self::tail_start(eval_now.date_naive(), config.recent_tail_days);
        let stored = db.coverage_spans(ProviderKind::Marketstack, symbol, as_of)?;
        let coverage = SqliteDb::build_date_coverage(&stored, |r, fetched_at| {
            if r.end >= tail_start {
                config
                    .tail_freshness
                    .evaluate_freshness(fetched_at, eval_now)
            } else {
                Ok(FreshnessStatus::Fresh)
            }
        })?;
        Ok(CacheResult {
            records,
            coverage,
            gaps: SqliteDb::compute_date_gaps(range, &stored)?,
        })
    }

    pub(crate) fn import(
        db: &mut SqliteDb,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let mut bounds: BTreeMap<String, (NaiveDate, NaiveDate)> = BTreeMap::new();
        for entry in entries {
            let d = entry.date.date_naive();
            bounds
                .entry(entry.symbol.clone())
                .and_modify(|(lo, hi)| (*lo, *hi) = ((*lo).min(d), (*hi).max(d)))
                .or_insert((d, d));
        }
        let coverage: Vec<NewCoverageSpan> = bounds
            .into_iter()
            .map(|(sym, (s, e))| NewCoverageSpan::dates(sym, s, e, CoverageDepth::Partial))
            .collect();
        let fetch = NewFetchRecord::import(
            ProviderKind::Marketstack,
            "import",
            metadata,
            FetchRequestMeta::Import {
                source_key: None,
                oxr_endpoint_kind: None,
                count: entries.len(),
            },
            entries.len(),
        );
        Self::record_batch(db, &fetch, entries, &coverage)
    }

    pub(crate) fn observations_for_fetch(
        db: &SqliteDb,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        let mut stmt = db.conn().prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM marketstack_eod_observations o
             INNER JOIN marketstack_eod_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_date ASC, o.symbol ASC, o.exchange ASC, o.observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(&mut stmt, params![fetch_id])
    }

    pub(crate) fn observation_history(
        db: &SqliteDb,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        let mut stmt = db.conn().prepare(
            "SELECT observation_id, first_fetched_at, last_confirmed_at, origin, payload_json
             FROM marketstack_eod_observations
             WHERE symbol = ?1 AND obs_date = ?2
             ORDER BY first_fetched_at ASC, observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(
            &mut stmt,
            params![symbol, TimestampCodec::format_date(date)],
        )
    }

    fn backfill_range<U: MarketstackUpstream>(
        db: &mut SqliteDb,
        config: &MarketstackCacheConfig,
        client: &U,
        symbol: &str,
        target_range: DateRange,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        let stored = db.coverage_spans(ProviderKind::Marketstack, symbol, None)?;
        let missing = match mode {
            RefreshMode::Force => vec![target_range],
            RefreshMode::IfStale => SpanNormalizer::uncovered_date_ranges(
                target_range,
                SqliteDb::parse_date_ranges(&stored)?,
            ),
        };
        if missing.is_empty() {
            return Ok(UpdateReport::up_to_date());
        }

        let (mut total_cost, mut inserted, mut deduped) = (0_u64, 0_usize, 0_usize);
        let mut remaining_gaps = Vec::new();
        let mut final_status = UpdateStatus::Updated;

        for (index, gap) in missing.iter().enumerate() {
            if let Some(blocked) =
                ThrottleGate::check(db, ProviderKind::Marketstack, &config.throttle, 1, now)?
            {
                final_status = blocked;
                remaining_gaps.extend(missing.iter().skip(index).map(|r| CacheGap {
                    span: TimeSpan::Dates(*r),
                }));
                break;
            }
            let request = MarketstackEodRequest::new([symbol.to_string()])
                .with_date_from(gap.start)
                .with_date_to(gap.end)
                .with_limit(PageLimit::All)
                .with_sort(SortOrder::Desc);
            let meta = FetchRequestMeta::MarketstackHistory {
                symbol: symbol.to_string(),
                range: Some(*gap),
            };
            let (cost, report) =
                Self::execute_and_record(db, config, client, &request, meta, now, |f| {
                    Self::backfill_coverage(
                        symbol,
                        *gap,
                        &f.entries,
                        f.completion == PaginationCompletion::Complete,
                    )
                })?;
            total_cost = total_cost.saturating_add(cost);
            inserted += report.inserted_versions;
            deduped += report.deduplicated_records;
        }

        Ok(UpdateReport {
            status: final_status,
            cost_units: total_cost,
            inserted_versions: inserted,
            deduplicated_records: deduped,
            remaining_gaps: SpanNormalizer::normalize_gaps(remaining_gaps),
        })
    }

    fn reload_full_history<U: MarketstackUpstream>(
        db: &mut SqliteDb,
        config: &MarketstackCacheConfig,
        client: &U,
        symbol: &str,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        if matches!(mode, RefreshMode::IfStale)
            && let Some(last_at) = db.last_full_history_fetch(ProviderKind::Marketstack, symbol)?
        {
            let Some(schedule) = &config.history_refresh_schedule else {
                return Ok(UpdateReport::up_to_date());
            };
            if matches!(
                schedule.evaluate_freshness(last_at, now)?,
                FreshnessStatus::Fresh
            ) {
                return Ok(UpdateReport::up_to_date());
            }
        }
        if let Some(blocked) =
            ThrottleGate::check(db, ProviderKind::Marketstack, &config.throttle, 1, now)?
        {
            return Ok(UpdateReport::blocked(blocked, Vec::new()));
        }
        let remaining = ThrottleGate::min_remaining_units(
            db,
            ProviderKind::Marketstack,
            &config.throttle,
            now,
        )?;
        if remaining <= config.history_min_remaining_quota {
            return Ok(UpdateReport::blocked(
                UpdateStatus::QuotaExceeded { retry_after: None },
                Vec::new(),
            ));
        }

        let request = MarketstackEodRequest::new([symbol.to_string()])
            .with_limit(PageLimit::All)
            .with_sort(SortOrder::Desc);
        let meta = FetchRequestMeta::MarketstackHistory {
            symbol: symbol.to_string(),
            range: None,
        };
        let today = now.date_naive();
        let (cost, report) =
            Self::execute_and_record(db, config, client, &request, meta, now, |f| {
                let (min_d, max_d) = f
                    .entries
                    .iter()
                    .map(|e| e.date.date_naive())
                    .fold((today, today), |(lo, hi), d| (lo.min(d), hi.max(d)));
                let depth = if f.completion == PaginationCompletion::Complete {
                    CoverageDepth::FullHistory
                } else {
                    CoverageDepth::Partial
                };
                vec![NewCoverageSpan::dates(symbol, min_d, max_d, depth)]
            })?;
        Ok(UpdateReport::from_import(cost, report))
    }

    fn execute_and_record<U, F>(
        db: &mut SqliteDb,
        config: &MarketstackCacheConfig,
        client: &U,
        request: &MarketstackEodRequest,
        meta: FetchRequestMeta,
        now: DateTime<Utc>,
        build_coverage: F,
    ) -> Result<(u64, ImportReport), CacheError>
    where
        U: MarketstackUpstream,
        F: FnOnce(&MarketstackEodFetch) -> Vec<NewCoverageSpan>,
    {
        match client.eod_with_stats(request) {
            Ok(fetched) => {
                let coverage = build_coverage(&fetched);
                let cost = u64::from(fetched.requests_sent).max(1);
                let fetch = NewFetchRecord::live_success(
                    ProviderKind::Marketstack,
                    "eod",
                    now,
                    meta,
                    cost,
                    fetched.entries.len(),
                );
                let report = Self::record_batch(db, &fetch, &fetched.entries, &coverage)?;
                Ok((cost, report))
            }
            Err(err) => {
                let (outcome, cost_units) = Self::classify_error(&err);
                let fetch = NewFetchRecord::live_failure(
                    ProviderKind::Marketstack,
                    "eod",
                    now,
                    meta,
                    outcome,
                    err.to_string(),
                    cost_units,
                );
                let _ = ThrottleGate::record_failure(db, &config.backoff, &fetch)?;
                Err(CacheError::Marketstack(err))
            }
        }
    }

    fn record_batch(
        db: &mut SqliteDb,
        fetch: &NewFetchRecord,
        entries: &[MarketstackEodEntry],
        coverage: &[NewCoverageSpan],
    ) -> Result<ImportReport, CacheError> {
        let tx = db.transaction()?;
        let fetch_id = SqliteDb::insert_fetch_tx(&tx, fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);
        let (mut inserted_versions, mut deduplicated_records) = (0_usize, 0_usize);

        for entry in entries {
            let obs_date = TimestampCodec::format_date(entry.date.date_naive());
            let obs_ts = TimestampCodec::format_utc(entry.date);
            let payload_json = serde_json::to_string(entry)?;
            let meta = UpsertMeta {
                fetch_id,
                fetched_at_str: &fetched_at_str,
                payload_json: &payload_json,
            };
            let inserted = ObservationTable::MarketstackEod.upsert_and_link_tx(
                &tx,
                meta,
                params![
                    &entry.symbol,
                    &entry.exchange,
                    &obs_date,
                    &fetched_at_str,
                    &payload_json
                ],
                params![&entry.symbol, &entry.exchange, &obs_date],
                |tx| {
                    tx.execute(
                        "INSERT INTO marketstack_eod_observations
                            (symbol, exchange, obs_date, obs_timestamp,
                             first_fetched_at, last_confirmed_at, origin, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            &entry.symbol,
                            &entry.exchange,
                            &obs_date,
                            &obs_ts,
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

    fn classify_error(err: &MarketstackError) -> (FetchOutcome, u64) {
        match err {
            MarketstackError::UnexpectedStatus { status: 429, .. } => {
                (FetchOutcome::RateLimited, 1)
            }
            MarketstackError::Server(s)
                if s.code.contains("rate_limit") || s.code.contains("usage_limit") =>
            {
                (FetchOutcome::RateLimited, 1)
            }
            MarketstackError::UnexpectedStatus { .. }
            | MarketstackError::Server(_)
            | MarketstackError::Json(_) => (FetchOutcome::Error, 1),
            MarketstackError::MissingAccessKey
            | MarketstackError::MissingSymbols
            | MarketstackError::InvalidPaginationLimit { .. }
            | MarketstackError::InvalidBaseUrl(_)
            | MarketstackError::Http(_) => (FetchOutcome::Error, 0),
        }
    }

    fn check_symbols_non_empty<S: AsRef<str>>(symbols: &[S]) -> Result<(), CacheError> {
        if symbols.is_empty() || symbols.iter().any(|s| s.as_ref().trim().is_empty()) {
            return Err(CacheError::InvalidInput {
                message: "Marketstack requires at least one non-empty symbol".to_string(),
            });
        }
        Ok(())
    }

    fn tail_start(today: NaiveDate, recent_tail_days: u16) -> NaiveDate {
        today
            .checked_sub_days(Days::new(u64::from(recent_tail_days)))
            .unwrap_or(today)
    }

    fn find_stale_tail_symbols(
        db: &SqliteDb,
        config: &MarketstackCacheConfig,
        symbols: &[String],
        tail_start: NaiveDate,
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, CacheError> {
        if matches!(mode, RefreshMode::Force) {
            return Ok(symbols.to_vec());
        }
        let mut stale = Vec::new();
        for symbol in symbols {
            let spans = db.coverage_spans(ProviderKind::Marketstack, symbol, None)?;
            let latest_tail = spans
                .iter()
                .filter(|s| {
                    TimestampCodec::parse_date(&s.range_end, "range_end")
                        .is_ok_and(|end| end >= tail_start)
                })
                .map(|s| s.fetched_at)
                .max();
            let is_stale = match latest_tail {
                None => true,
                Some(last_at) => matches!(
                    config.tail_freshness.evaluate_freshness(last_at, now)?,
                    FreshnessStatus::Stale { .. }
                ),
            };
            if is_stale {
                stale.push(symbol.clone());
            }
        }
        Ok(stale)
    }

    fn recent_coverage(
        symbols: &[String],
        tail_range: DateRange,
        entries: &[MarketstackEodEntry],
        complete: bool,
    ) -> Vec<NewCoverageSpan> {
        let mut min_dates: BTreeMap<&str, NaiveDate> = BTreeMap::new();
        for entry in entries {
            let d = entry.date.date_naive();
            min_dates
                .entry(entry.symbol.as_str())
                .and_modify(|cur| *cur = (*cur).min(d))
                .or_insert(d);
        }
        symbols
            .iter()
            .filter(|sym| complete || min_dates.contains_key(sym.as_str()))
            .map(|sym| {
                let start = min_dates
                    .get(sym.as_str())
                    .copied()
                    .map_or(tail_range.start, |d| d.min(tail_range.start));
                NewCoverageSpan::dates(sym, start, tail_range.end, CoverageDepth::Partial)
            })
            .collect()
    }

    fn backfill_coverage(
        symbol: &str,
        gap: DateRange,
        entries: &[MarketstackEodEntry],
        complete: bool,
    ) -> Vec<NewCoverageSpan> {
        let start = if complete {
            gap.start
        } else {
            let Some(min_d) = entries.iter().map(|e| e.date.date_naive()).min() else {
                return Vec::new();
            };
            min_d.max(gap.start)
        };
        vec![NewCoverageSpan::dates(
            symbol,
            start,
            gap.end,
            CoverageDepth::Partial,
        )]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        QuotaRule, QuotaWindow, ScheduleRule, SqliteStorageConfig, ThrottleConfig,
    };
    use chrono::TimeZone;
    use googletest::prelude::*;
    use rust_decimal::Decimal;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    struct FakeMarketstack {
        calls: RefCell<Vec<MarketstackEodRequest>>,
        responses: RefCell<VecDeque<Result<MarketstackEodFetch, MarketstackError>>>,
    }

    impl FakeMarketstack {
        fn with_responses(responses: Vec<Result<MarketstackEodFetch, MarketstackError>>) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                responses: RefCell::new(responses.into()),
            }
        }
    }

    impl MarketstackUpstream for FakeMarketstack {
        fn eod_with_stats(
            &self,
            request: &MarketstackEodRequest,
        ) -> Result<MarketstackEodFetch, MarketstackError> {
            self.calls.borrow_mut().push(request.clone());
            self.responses.borrow_mut().pop_front().unwrap_or_else(|| {
                Ok(MarketstackEodFetch {
                    entries: Vec::new(),
                    requests_sent: 1,
                    completion: PaginationCompletion::Complete,
                })
            })
        }
    }

    fn sample_entry(
        symbol: &str,
        date: NaiveDate,
        close: i64,
        adj_close: i64,
    ) -> Result<MarketstackEodEntry, Box<dyn std::error::Error>> {
        let dt = date
            .and_hms_opt(0, 0, 0)
            .map(|n| Utc.from_utc_datetime(&n))
            .ok_or("dt")?;
        Ok(MarketstackEodEntry {
            date: dt,
            open: Some(Decimal::from(close)),
            adj_open: Some(Decimal::from(adj_close)),
            close: Some(Decimal::from(close)),
            adj_close: Some(Decimal::from(adj_close)),
            high: Some(Decimal::from(close)),
            adj_high: Some(Decimal::from(adj_close)),
            low: Some(Decimal::from(close)),
            adj_low: Some(Decimal::from(adj_close)),
            volume: Some(Decimal::from(10_000)),
            adj_volume: Some(Decimal::from(10_000)),
            split_factor: Some(Decimal::from(1)),
            dividend: Some(Decimal::from(0)),
            name: Some(symbol.to_string()),
            symbol: symbol.to_string(),
            exchange: "XNAS".to_string(),
            exchange_code: Some("NASDAQ".to_string()),
            asset_type: Some("Stock".to_string()),
            price_currency: Some("USD".to_string()),
        })
    }

    #[googletest::test]
    fn update_recent_batches_symbols_deduplicates_and_reconstructs_as_of()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let cfg = MarketstackCacheConfig::default();
        let d1 = NaiveDate::from_ymd_opt(2025, 4, 1).ok_or("d1")?;
        let d2 = NaiveDate::from_ymd_opt(2025, 4, 2).ok_or("d2")?;
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 3, 18, 0, 0)
            .single()
            .ok_or("t1")?;
        let t2 = Utc
            .with_ymd_and_hms(2025, 4, 4, 18, 0, 0)
            .single()
            .ok_or("t2")?;
        let t3 = Utc
            .with_ymd_and_hms(2025, 4, 5, 18, 0, 0)
            .single()
            .ok_or("t3")?;

        let client = FakeMarketstack::with_responses(vec![
            Ok(MarketstackEodFetch {
                entries: vec![
                    sample_entry("AAPL", d1, 100, 100)?,
                    sample_entry("AAPL", d2, 102, 102)?,
                    sample_entry("MSFT", d1, 380, 380)?,
                ],
                requests_sent: 1,
                completion: PaginationCompletion::Complete,
            }),
            // T2: d1 unchanged -> deduplicated, advances last_confirmed_at.
            Ok(MarketstackEodFetch {
                entries: vec![sample_entry("AAPL", d1, 100, 100)?],
                requests_sent: 1,
                completion: PaginationCompletion::Complete,
            }),
            // T3: d1 split-adjusted, d2 omitted (gap-filled from T1 on read).
            Ok(MarketstackEodFetch {
                entries: vec![sample_entry("AAPL", d1, 100, 50)?],
                requests_sent: 1,
                completion: PaginationCompletion::Complete,
            }),
        ]);

        let batch = vec!["AAPL".to_string(), "MSFT".to_string()];
        let r1 = MarketstackStore::update_recent(
            &mut db,
            &cfg,
            &client,
            &batch,
            RefreshMode::IfStale,
            t1,
        )?;
        assert_that!(r1.status, eq(UpdateStatus::Updated));
        assert_that!(r1.cost_units, eq(1));
        assert_that!(r1.inserted_versions, eq(3));

        // Second IfStale inside TTL is a no-op.
        let noop = MarketstackStore::update_recent(
            &mut db,
            &cfg,
            &client,
            &batch,
            RefreshMode::IfStale,
            t1,
        )?;
        assert_that!(noop.status, eq(UpdateStatus::UpToDate));
        assert_that!(client.calls.borrow().len(), eq(1));

        // Force update at T2 deduplicates d1.
        let r2 = MarketstackStore::update_recent(
            &mut db,
            &cfg,
            &client,
            &["AAPL".to_string()],
            RefreshMode::Force,
            t2,
        )?;
        assert_that!(r2.inserted_versions, eq(0));
        assert_that!(r2.deduplicated_records, eq(1));

        // Force update at T3 records new version for d1.
        let r3 = MarketstackStore::update_recent(
            &mut db,
            &cfg,
            &client,
            &["AAPL".to_string()],
            RefreshMode::Force,
            t3,
        )?;
        assert_that!(r3.inserted_versions, eq(1));

        // Latest read merges d1 (T3 adj=50) + d2 (gap-filled from T1).
        let latest = MarketstackStore::query(&db, &cfg, "AAPL", None, None, t3)?;
        assert_that!(latest.records.len(), eq(2));
        let first = latest.records.first().ok_or("first")?;
        assert_that!(first.value.adj_close, some(eq(Decimal::from(50))));

        // As-of T1 reconstructs original adj_close=100.
        let as_of_t1 = MarketstackStore::query(&db, &cfg, "AAPL", None, Some(t1), t3)?;
        let hist_first = as_of_t1.records.first().ok_or("hist_first")?;
        assert_that!(hist_first.value.adj_close, some(eq(Decimal::from(100))));

        // Version history shows T1/T2 deduplicated version + T3 version.
        let versions = MarketstackStore::observation_history(&db, "AAPL", d1)?;
        assert_that!(versions.len(), eq(2));
        let v0 = versions.first().ok_or("v0")?;
        assert_that!(v0.first_fetched_at, eq(t1));
        assert_that!(v0.last_confirmed_at, eq(t2));
        Ok(())
    }

    #[googletest::test]
    fn update_history_respects_quota_reserve_and_records_multipage_cost()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 10, 12, 0, 0)
            .single()
            .ok_or("t0")?;
        let d1 = NaiveDate::from_ymd_opt(2024, 1, 2).ok_or("d1")?;

        let cfg = MarketstackCacheConfig {
            history_refresh_schedule: Some(ScheduleRule::max_age_seconds(86_400 * 90)),
            history_min_remaining_quota: 5,
            throttle: ThrottleConfig {
                rules: vec![QuotaRule {
                    max_units: 7,
                    window: QuotaWindow::CalendarMonth,
                }],
            },
            ..Default::default()
        };

        let client = FakeMarketstack::with_responses(vec![Ok(MarketstackEodFetch {
            entries: vec![sample_entry("AAPL", d1, 180, 180)?],
            requests_sent: 3,
            completion: PaginationCompletion::Complete,
        })]);

        // Remaining is 7 > reserve 5 -> allowed, charges 3 requests_sent -> 4 remaining.
        let r1 = MarketstackStore::update_history(
            &mut db,
            &cfg,
            &client,
            "AAPL",
            None,
            RefreshMode::IfStale,
            t0,
        )?;
        assert_that!(r1.status, eq(UpdateStatus::Updated));
        assert_that!(r1.cost_units, eq(3));

        // Remaining is 4 <= reserve 5 -> MSFT full-history reload blocked cleanly.
        let r2 = MarketstackStore::update_history(
            &mut db,
            &cfg,
            &client,
            "MSFT",
            None,
            RefreshMode::IfStale,
            t0,
        )?;
        assert_that!(r2.status, pat!(UpdateStatus::QuotaExceeded { .. }));
        assert_that!(client.calls.borrow().len(), eq(1));
        Ok(())
    }

    #[googletest::test]
    fn import_and_backfill_range_cover_gaps_and_expose_fetch_observations()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let cfg = MarketstackCacheConfig::default();
        let d1 = NaiveDate::from_ymd_opt(2025, 3, 1).ok_or("d1")?;
        let d2 = NaiveDate::from_ymd_opt(2025, 3, 2).ok_or("d2")?;
        let d3 = NaiveDate::from_ymd_opt(2025, 3, 3).ok_or("d3")?;
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t0")?;

        let imp = MarketstackStore::import(
            &mut db,
            &[sample_entry("AAPL", d1, 170, 171)?],
            &ImportMetadata::new(t0).with_provenance("seed"),
        )?;
        assert_that!(imp.inserted_versions, eq(1));
        assert_that!(
            MarketstackStore::observations_for_fetch(&db, imp.fetch_id)?.len(),
            eq(1)
        );

        let client = FakeMarketstack::with_responses(vec![Ok(MarketstackEodFetch {
            entries: vec![
                sample_entry("AAPL", d2, 172, 173)?,
                sample_entry("AAPL", d3, 174, 175)?,
            ],
            requests_sent: 1,
            completion: PaginationCompletion::Complete,
        })]);
        let r = MarketstackStore::update_history(
            &mut db,
            &cfg,
            &client,
            "AAPL",
            Some(DateRange::new(d1, d3)?),
            RefreshMode::IfStale,
            t0,
        )?;
        assert_that!(r.status, eq(UpdateStatus::Updated));
        assert_that!(r.inserted_versions, eq(2));

        // Only uncovered subrange d2..=d3 should have been fetched.
        let calls = client.calls.borrow();
        let req = calls.first().ok_or("missing backfill call")?;
        assert_that!(req.date_from, some(eq(d2)));
        assert_that!(req.date_to, some(eq(d3)));

        let q =
            MarketstackStore::query(&db, &cfg, "AAPL", Some(DateRange::new(d1, d3)?), None, t0)?;
        assert_that!(q.records.len(), eq(3));
        assert_that!(q.gaps.is_empty(), is_true());
        Ok(())
    }
}
