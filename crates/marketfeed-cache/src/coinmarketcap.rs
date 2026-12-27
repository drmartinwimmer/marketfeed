use crate::config::CoinmarketcapCacheConfig;
use crate::db::{
    CoverageDepth, NewCoverageSpan, NewFetchRecord, ObservationTable, SqliteDb, TimestampCodec,
    UpsertMeta,
};
use crate::error::CacheError;
use crate::model::{
    CacheGap, CacheResult, CachedRecord, CoverageSpan, FetchOutcome, FetchRequestMeta,
    FreshnessStatus, ImportMetadata, ImportReport, ObservationVersion, ProviderKind, RecordOrigin,
    RefreshMode, SpanNormalizer, TimeSpan, TimestampRange, UpdateReport, UpdateStatus,
};
use crate::throttle::ThrottleGate;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use marketfeed::coinmarketcap::{
    CoinmarketcapAssetQuote, CoinmarketcapClient, CoinmarketcapError, CoinmarketcapQuotesRequest,
    CoinmarketcapQuotesResponse,
};
use rusqlite::params;
use std::collections::BTreeMap;

/// Static-dispatch upstream transport for CoinMarketCap `/v2/cryptocurrency/quotes/latest`.
pub trait CoinmarketcapUpstream {
    /// Fetches latest quotes for `request`.
    ///
    /// # Errors
    ///
    /// Returns [`CoinmarketcapError`] when the upstream request fails.
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError>;
}

impl CoinmarketcapUpstream for CoinmarketcapClient {
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError> {
        Self::quotes_latest(self, request)
    }
}

/// Persistence, update, query, and audit operations for CoinMarketCap snapshots.
pub(crate) struct CoinmarketcapStore;

impl CoinmarketcapStore {
    pub(crate) fn update_latest<U: CoinmarketcapUpstream>(
        db: &mut SqliteDb,
        config: &CoinmarketcapCacheConfig,
        client: &U,
        symbols: &[String],
        convert: &[String],
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<UpdateReport, CacheError> {
        if symbols.is_empty() || symbols.iter().any(|s| s.trim().is_empty()) {
            return Err(CacheError::InvalidInput {
                message: "CoinMarketCap requires at least one non-empty symbol".to_string(),
            });
        }

        let stale_symbols = Self::find_stale_symbols(db, config, symbols, mode, now)?;
        if stale_symbols.is_empty() {
            return Ok(UpdateReport {
                status: UpdateStatus::UpToDate,
                cost_units: 0,
                inserted_versions: 0,
                deduplicated_records: 0,
                remaining_gaps: Vec::new(),
            });
        }

        if let Some(blocked) =
            ThrottleGate::check(db, ProviderKind::Coinmarketcap, &config.throttle, 1, now)?
        {
            return Ok(UpdateReport {
                status: blocked,
                cost_units: 0,
                inserted_versions: 0,
                deduplicated_records: 0,
                remaining_gaps: vec![CacheGap {
                    span: TimeSpan::Timestamps(TimestampRange {
                        start: now,
                        end: now,
                    }),
                }],
            });
        }

        let mut request = CoinmarketcapQuotesRequest::new(stale_symbols.iter().cloned());
        if !convert.is_empty() {
            request = request.with_convert(convert.iter().cloned());
        }
        let request_meta = FetchRequestMeta::CoinmarketcapLatest {
            symbols: stale_symbols.clone(),
            convert: convert.to_vec(),
        };

        match client.quotes_latest(&request) {
            Ok(response) => {
                let fallback_ts = response.status.timestamp;
                let cost = u64::try_from(response.status.credit_count)
                    .unwrap_or(1)
                    .max(1);
                let mut quotes = Vec::new();
                for assets in response.data.values() {
                    quotes.extend(assets.iter().cloned());
                }
                let ts_str = TimestampCodec::format_utc(now);
                let coverage: Vec<NewCoverageSpan> = stale_symbols
                    .iter()
                    .map(|sym| NewCoverageSpan {
                        scope_key: sym.clone(),
                        range_start: ts_str.clone(),
                        range_end: ts_str.clone(),
                        depth: CoverageDepth::Partial,
                    })
                    .collect();

                let fetch = NewFetchRecord {
                    provider: ProviderKind::Coinmarketcap,
                    endpoint: "quotes_latest".to_string(),
                    origin: RecordOrigin::LiveFetch,
                    fetched_at: now,
                    request: request_meta,
                    outcome: FetchOutcome::Success,
                    error_message: None,
                    cost_units: cost,
                    row_count: u64::try_from(quotes.len()).unwrap_or(u64::MAX),
                    provenance: None,
                };
                let report = Self::record_batch(db, &fetch, &quotes, fallback_ts, &coverage)?;
                Ok(UpdateReport {
                    status: UpdateStatus::Updated,
                    cost_units: cost,
                    inserted_versions: report.inserted_versions,
                    deduplicated_records: report.deduplicated_records,
                    remaining_gaps: Vec::new(),
                })
            }
            Err(err) => {
                let (outcome, cost_units) = Self::classify_error(&err);
                let fetch = NewFetchRecord::live_failure(
                    ProviderKind::Coinmarketcap,
                    "quotes_latest",
                    now,
                    request_meta,
                    outcome,
                    err.to_string(),
                    cost_units,
                );
                let _ = ThrottleGate::record_failure(db, &config.backoff, &fetch)?;
                Err(CacheError::Coinmarketcap(err))
            }
        }
    }

    pub(crate) fn query(
        db: &SqliteDb,
        config: &CoinmarketcapCacheConfig,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        if symbol.trim().is_empty() {
            return Err(CacheError::InvalidInput {
                message: "CoinMarketCap symbol must not be empty".to_string(),
            });
        }
        let from_str = range.map(|r| TimestampCodec::format_utc(r.start));
        let to_str = range.map(|r| TimestampCodec::format_utc(r.end));
        let as_of_str = as_of.map(TimestampCodec::format_utc);

        let mut stmt = db.conn().prepare(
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

        let rows = stmt.query_map(params![symbol, &from_str, &to_str, &as_of_str], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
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
        records.sort();

        let eval_now = as_of.unwrap_or(now);
        let stored_spans = db.coverage_spans(ProviderKind::Coinmarketcap, symbol, as_of)?;
        let mut coverage = Vec::with_capacity(stored_spans.len());
        for row in &stored_spans {
            let start = TimestampCodec::parse_utc(&row.range_start, "range_start")?;
            let end = TimestampCodec::parse_utc(&row.range_end, "range_end")?;
            let freshness = config
                .freshness
                .evaluate_freshness(row.fetched_at, eval_now)?;
            coverage.push(CoverageSpan {
                span: TimeSpan::Timestamps(TimestampRange::new(start, end)?),
                fetched_at: row.fetched_at,
                freshness,
            });
        }

        let gaps = match (range, stored_spans.is_empty()) {
            (Some(req), true) => vec![CacheGap {
                span: TimeSpan::Timestamps(req),
            }],
            _ => Vec::new(),
        };

        Ok(CacheResult {
            records,
            coverage: SpanNormalizer::normalize_coverage(coverage),
            gaps,
        })
    }

    pub(crate) fn import(
        db: &mut SqliteDb,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let mut bounds: BTreeMap<String, (DateTime<Utc>, DateTime<Utc>)> = BTreeMap::new();
        for quote in quotes {
            let ts = quote.last_updated.unwrap_or(metadata.recorded_at);
            bounds
                .entry(quote.symbol.clone())
                .and_modify(|(min_t, max_t)| {
                    *min_t = (*min_t).min(ts);
                    *max_t = (*max_t).max(ts);
                })
                .or_insert((ts, ts));
        }

        let coverage: Vec<NewCoverageSpan> = bounds
            .into_iter()
            .map(|(symbol, (start, end))| NewCoverageSpan {
                scope_key: symbol,
                range_start: TimestampCodec::format_utc(start),
                range_end: TimestampCodec::format_utc(end),
                depth: CoverageDepth::Partial,
            })
            .collect();

        let fetch = NewFetchRecord {
            provider: ProviderKind::Coinmarketcap,
            endpoint: "import".to_string(),
            origin: RecordOrigin::Import,
            fetched_at: metadata.recorded_at,
            request: FetchRequestMeta::Import {
                source_key: None,
                oxr_endpoint_kind: None,
                count: quotes.len(),
            },
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units: 0,
            row_count: u64::try_from(quotes.len()).unwrap_or(u64::MAX),
            provenance: metadata.provenance.clone(),
        };

        Self::record_batch(db, &fetch, quotes, metadata.recorded_at, &coverage)
    }

    pub(crate) fn observations_for_fetch(
        db: &SqliteDb,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        let mut stmt = db.conn().prepare(
            "SELECT o.observation_id, o.first_fetched_at, o.last_confirmed_at, o.origin, o.payload_json
             FROM coinmarketcap_observations o
             INNER JOIN coinmarketcap_fetch_links l ON l.observation_id = o.observation_id
             WHERE l.fetch_id = ?1
             ORDER BY o.obs_timestamp ASC, o.asset_id ASC, o.observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(&mut stmt, params![fetch_id])
    }

    pub(crate) fn observation_history(
        db: &SqliteDb,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        if symbol.trim().is_empty() {
            return Err(CacheError::InvalidInput {
                message: "CoinMarketCap symbol must not be empty".to_string(),
            });
        }
        let Some(day_start) = date.and_hms_opt(0, 0, 0) else {
            return Ok(Vec::new());
        };
        let start = TimestampCodec::format_utc(Utc.from_utc_datetime(&day_start));
        let end = date
            .succ_opt()
            .and_then(|next| next.and_hms_opt(0, 0, 0))
            .map(|dt| TimestampCodec::format_utc(Utc.from_utc_datetime(&dt)));

        let mut stmt = db.conn().prepare(
            "SELECT observation_id, first_fetched_at, last_confirmed_at, origin, payload_json
             FROM coinmarketcap_observations
             WHERE symbol = ?1
               AND obs_timestamp >= ?2
               AND (?3 IS NULL OR obs_timestamp < ?3)
             ORDER BY obs_timestamp ASC, first_fetched_at ASC, observation_id ASC",
        )?;
        SqliteDb::collect_observation_versions(&mut stmt, params![symbol, &start, &end])
    }

    fn record_batch(
        db: &mut SqliteDb,
        fetch: &NewFetchRecord,
        quotes: &[CoinmarketcapAssetQuote],
        fallback_timestamp: DateTime<Utc>,
        coverage: &[NewCoverageSpan],
    ) -> Result<ImportReport, CacheError> {
        let tx = db.transaction()?;
        let fetch_id = SqliteDb::insert_fetch_tx(&tx, fetch)?;
        let fetched_at_str = TimestampCodec::format_utc(fetch.fetched_at);

        let mut inserted_versions = 0_usize;
        let mut deduplicated_records = 0_usize;

        for quote in quotes {
            let asset_id = i64::try_from(quote.id).map_err(|err| CacheError::InvalidInput {
                message: format!("CoinMarketCap asset id {} exceeds i64: {err}", quote.id),
            })?;
            let obs_ts =
                TimestampCodec::format_utc(quote.last_updated.unwrap_or(fallback_timestamp));
            let payload_json = serde_json::to_string(quote)?;

            let meta = UpsertMeta {
                fetch_id,
                fetched_at_str: &fetched_at_str,
                payload_json: &payload_json,
            };
            let inserted = ObservationTable::Coinmarketcap.upsert_and_link_tx(
                &tx,
                meta,
                params![asset_id, &obs_ts, &fetched_at_str, &payload_json],
                params![asset_id, &obs_ts],
                |tx| {
                    tx.execute(
                        "INSERT INTO coinmarketcap_observations
                            (asset_id, symbol, obs_timestamp,
                             first_fetched_at, last_confirmed_at, origin, payload_json)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            asset_id,
                            &quote.symbol,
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

    fn find_stale_symbols(
        db: &SqliteDb,
        config: &CoinmarketcapCacheConfig,
        symbols: &[String],
        mode: RefreshMode,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>, CacheError> {
        let mut stale = Vec::new();
        for symbol in symbols {
            if matches!(mode, RefreshMode::Force) {
                stale.push(symbol.clone());
                continue;
            }
            let stored = db.coverage_spans(ProviderKind::Coinmarketcap, symbol, None)?;
            let latest = stored.iter().map(|s| s.fetched_at).max();
            let needs_fetch = match latest {
                None => true,
                Some(last_at) => matches!(
                    config.freshness.evaluate_freshness(last_at, now)?,
                    FreshnessStatus::Stale { .. }
                ),
            };
            if needs_fetch {
                stale.push(symbol.clone());
            }
        }
        Ok(stale)
    }

    fn classify_error(err: &CoinmarketcapError) -> (FetchOutcome, u64) {
        match err {
            CoinmarketcapError::UnexpectedStatus { status: 429, .. }
            | CoinmarketcapError::Server {
                error_code: 1008..=1011,
                ..
            } => (FetchOutcome::RateLimited, 1),
            CoinmarketcapError::UnexpectedStatus { .. }
            | CoinmarketcapError::Server { .. }
            | CoinmarketcapError::Json(_) => (FetchOutcome::Error, 1),
            CoinmarketcapError::MissingApiKey
            | CoinmarketcapError::MissingSymbols
            | CoinmarketcapError::InvalidBaseUrl(_)
            | CoinmarketcapError::Http(_) => (FetchOutcome::Error, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SqliteStorageConfig;
    use chrono::TimeZone;
    use googletest::prelude::*;
    use marketfeed::coinmarketcap::{CoinmarketcapCurrencyQuote, CoinmarketcapStatus};
    use rust_decimal::Decimal;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    struct FakeCmc {
        responses: RefCell<VecDeque<Result<CoinmarketcapQuotesResponse, CoinmarketcapError>>>,
    }

    impl CoinmarketcapUpstream for FakeCmc {
        fn quotes_latest(
            &self,
            _request: &CoinmarketcapQuotesRequest,
        ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError> {
            self.responses.borrow_mut().pop_front().ok_or_else(|| {
                CoinmarketcapError::UnexpectedStatus {
                    status: 500,
                    body: "empty mock".to_string(),
                }
            })?
        }
    }

    fn sample_asset(
        id: u64,
        last_updated: Option<DateTime<Utc>>,
        price: Option<Decimal>,
    ) -> CoinmarketcapAssetQuote {
        CoinmarketcapAssetQuote {
            last_updated,
            id,
            name: format!("BTC-{id}"),
            symbol: "BTC".to_string(),
            slug: format!("btc-{id}"),
            num_market_pairs: None,
            date_added: None,
            tags: Vec::new(),
            max_supply: None,
            circulating_supply: None,
            total_supply: None,
            is_active: Some(1),
            infinite_supply: None,
            minted_market_cap: None,
            platform: None,
            cmc_rank: Some(1),
            is_fiat: Some(0),
            self_reported_circulating_supply: None,
            self_reported_market_cap: None,
            tvl_ratio: None,
            quote: BTreeMap::from([(
                "USD".to_string(),
                CoinmarketcapCurrencyQuote {
                    last_updated,
                    price,
                    volume_24h: None,
                    volume_change_24h: None,
                    percent_change_1h: None,
                    percent_change_24h: None,
                    percent_change_7d: None,
                    percent_change_30d: None,
                    percent_change_60d: None,
                    percent_change_90d: None,
                    market_cap: None,
                    market_cap_dominance: None,
                    fully_diluted_market_cap: None,
                    tvl: None,
                },
            )]),
        }
    }

    #[googletest::test]
    fn update_and_query_cmc_preserves_multi_asset_null_timestamp_and_credits()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let cfg = CoinmarketcapCacheConfig::default();
        let t1 = Utc
            .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
            .single()
            .ok_or("t1")?;
        let t2 = Utc
            .with_ymd_and_hms(2025, 4, 4, 15, 0, 0)
            .single()
            .ok_or("t2")?;

        let client = FakeCmc {
            responses: RefCell::new(VecDeque::from([
                Ok(CoinmarketcapQuotesResponse {
                    status: CoinmarketcapStatus {
                        timestamp: t1,
                        error_code: 0,
                        error_message: None,
                        elapsed: 10,
                        credit_count: 3,
                        notice: None,
                    },
                    data: BTreeMap::from([(
                        "BTC".to_string(),
                        vec![
                            sample_asset(1, Some(t1), Some(Decimal::from(84_000))),
                            sample_asset(999_999, None, None),
                        ],
                    )]),
                }),
                Ok(CoinmarketcapQuotesResponse {
                    status: CoinmarketcapStatus {
                        timestamp: t2,
                        error_code: 0,
                        error_message: None,
                        elapsed: 10,
                        credit_count: 2,
                        notice: None,
                    },
                    data: BTreeMap::from([(
                        "BTC".to_string(),
                        vec![sample_asset(1, Some(t2), Some(Decimal::from(85_000)))],
                    )]),
                }),
            ])),
        };

        let r1 = CoinmarketcapStore::update_latest(
            &mut db,
            &cfg,
            &client,
            &["BTC".to_string()],
            &["USD".to_string()],
            RefreshMode::IfStale,
            t1,
        )?;
        assert_that!(r1.status, eq(UpdateStatus::Updated));
        assert_that!(r1.cost_units, eq(3));
        assert_that!(r1.inserted_versions, eq(2));

        let r2 = CoinmarketcapStore::update_latest(
            &mut db,
            &cfg,
            &client,
            &["BTC".to_string()],
            &["USD".to_string()],
            RefreshMode::IfStale,
            t2,
        )?;
        assert_that!(r2.status, eq(UpdateStatus::Updated));
        assert_that!(r2.cost_units, eq(2));

        let all = CoinmarketcapStore::query(&db, &cfg, "BTC", None, None, t2)?;
        assert_that!(all.records.len(), eq(3));
        assert_that!(
            all.records
                .iter()
                .any(|r| r.value.id == 999_999 && r.value.last_updated.is_none()),
            is_true()
        );

        let as_of_t1 = CoinmarketcapStore::query(&db, &cfg, "BTC", None, Some(t1), t2)?;
        assert_that!(as_of_t1.records.len(), eq(2));
        Ok(())
    }
}
