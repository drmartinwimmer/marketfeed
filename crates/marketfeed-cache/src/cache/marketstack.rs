use crate::cache::SqliteCache;
use crate::clock::CacheClock;
use crate::error::CacheError;
use crate::store::{CoverageDepth, NewCoverageSpan, NewFetchRecord, TimestampCodec};
use crate::throttle::ThrottleEvaluator;
use crate::types::{
    CacheGap, CachePolicy, CacheResult, CoverageSpan, DateRange, FetchOutcome, FreshnessStatus,
    GapReason, MarketstackCacheQuery, ProviderKind, RecordOrigin, SpanNormalizer, TimeSpan,
};
use crate::upstream::UpstreamErrorClassifier;
use chrono::{DateTime, Days, NaiveDate, Utc};
use marketfeed::marketstack::{
    MarketstackClient, MarketstackEodEntry, MarketstackEodRequest, MarketstackError,
};
use marketfeed::pagination::SortOrder;
use std::collections::BTreeMap;
use std::num::NonZero;

pub(super) struct MarketstackFailureContext<'a> {
    pub(super) symbols: &'a [String],
    pub(super) exchange: Option<&'a str>,
    pub(super) range: DateRange,
    pub(super) fetched_at: DateTime<Utc>,
    pub(super) request_json: String,
    pub(super) policy: CachePolicy,
}

impl<C: CacheClock> SqliteCache<C> {
    pub(super) fn marketstack_scope_key(symbol: &str, exchange: Option<&str>) -> String {
        match exchange {
            Some(ex) => format!("{symbol}@{ex}"),
            None => symbol.to_string(),
        }
    }

    pub(super) fn marketstack_full_page_limit() -> Result<NonZero<u16>, CacheError> {
        NonZero::new(MarketstackClient::MAX_PAGE_SIZE).ok_or_else(|| CacheError::InvalidConfig {
            message: "Marketstack MAX_PAGE_SIZE must be non-zero".to_string(),
        })
    }

    pub(super) fn execute_marketstack_query(
        &mut self,
        query: &MarketstackCacheQuery,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        if query.symbols.is_empty() || query.symbols.iter().any(|s| s.trim().is_empty()) {
            return Err(CacheError::InvalidQuery {
                message: "Marketstack query requires at least one non-empty symbol".to_string(),
            });
        }
        Self::validate_date_bounds(query.date_from, query.date_to)?;

        let now = query.as_of.unwrap_or_else(|| self.clock.now());
        let today = now.date_naive();
        let tail_start = today
            .checked_sub_days(Days::new(u64::from(
                self.config.marketstack.recent_tail_days,
            )))
            .unwrap_or(today);
        let tail_range = DateRange::new(tail_start, today)?;
        let exchange = query.exchange.as_deref();
        let effective_policy = if query.as_of.is_some() {
            CachePolicy::CacheOnly
        } else {
            query.policy
        };

        let mut gaps = Vec::new();
        if !matches!(effective_policy, CachePolicy::CacheOnly) {
            self.refresh_marketstack_live(
                query,
                now,
                today,
                tail_range,
                effective_policy,
                &mut gaps,
            )?;
        }

        let records = self.store.query_marketstack_eod(
            &query.symbols,
            exchange,
            query.date_from,
            query.date_to,
            query.as_of,
        )?;

        let eval_now = query.as_of.unwrap_or_else(|| self.clock.now());
        let coverage = self.collect_marketstack_coverage(
            query,
            eval_now,
            tail_start,
            effective_policy,
            &mut gaps,
        )?;

        Ok(CacheResult {
            records,
            coverage: SpanNormalizer::normalize_coverage(coverage),
            gaps: SpanNormalizer::normalize_gaps(gaps),
        })
    }

    fn refresh_marketstack_live(
        &mut self,
        query: &MarketstackCacheQuery,
        now: DateTime<Utc>,
        today: NaiveDate,
        tail_range: DateRange,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let exchange = query.exchange.as_deref();
        let query_touches_tail = query.date_to.is_none_or(|end| end >= tail_range.start);
        if query_touches_tail {
            let stale_symbols = self.find_stale_marketstack_tail_symbols(
                &query.symbols,
                exchange,
                tail_range,
                now,
                policy,
            )?;
            if !stale_symbols.is_empty() {
                self.fetch_marketstack_tail_batch(
                    &stale_symbols,
                    exchange,
                    tail_range,
                    policy,
                    gaps,
                )?;
            }
        }

        if let Some(req_start) = query.date_from {
            let req_range = DateRange::new(req_start, query.date_to.unwrap_or(today))?;
            self.backfill_marketstack_missing_ranges(
                &query.symbols,
                exchange,
                req_range,
                policy,
                gaps,
            )?;
        }

        if !matches!(policy, CachePolicy::ForceRefresh) {
            self.maybe_refresh_marketstack_history(&query.symbols, exchange)?;
        }

        Ok(())
    }

    fn find_stale_marketstack_tail_symbols(
        &self,
        symbols: &[String],
        exchange: Option<&str>,
        tail_range: DateRange,
        now: DateTime<Utc>,
        policy: CachePolicy,
    ) -> Result<Vec<String>, CacheError> {
        let mut stale = Vec::new();
        for symbol in symbols {
            let scope = Self::marketstack_scope_key(symbol, exchange);
            let spans = self
                .store
                .coverage_spans(ProviderKind::Marketstack, &scope, None)?;
            let latest_tail_fetch = spans
                .iter()
                .filter(|s| {
                    TimestampCodec::parse_date(&s.range_end, "range_end")
                        .is_ok_and(|end| end >= tail_range.start)
                })
                .map(|s| s.fetched_at)
                .max();

            let needs_tail = match (policy, latest_tail_fetch) {
                (CachePolicy::ForceRefresh, _) | (_, None) => true,
                (_, Some(last_at)) => matches!(
                    self.config
                        .marketstack
                        .tail_freshness
                        .evaluate_freshness(last_at, now)?,
                    FreshnessStatus::Stale { .. }
                ),
            };
            if needs_tail {
                stale.push(symbol.clone());
            }
        }
        Ok(stale)
    }

    fn backfill_marketstack_missing_ranges(
        &mut self,
        symbols: &[String],
        exchange: Option<&str>,
        req_range: DateRange,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        for symbol in symbols {
            let scope = Self::marketstack_scope_key(symbol, exchange);
            let spans = self
                .store
                .coverage_spans(ProviderKind::Marketstack, &scope, None)?;
            let covered = Self::covered_date_ranges(&spans)?;
            let missing_ranges = if matches!(policy, CachePolicy::ForceRefresh) {
                vec![req_range]
            } else {
                SpanNormalizer::uncovered_date_ranges(req_range, covered)
            };

            for missing in missing_ranges {
                let already_gapped = gaps.iter().any(|g| {
                    g.scope == scope
                        && matches!(
                            g.span,
                            TimeSpan::Dates(r) if r.start <= missing.start && r.end >= missing.end
                        )
                });
                if already_gapped {
                    continue;
                }
                self.backfill_marketstack_gap(symbol, exchange, missing, policy, gaps)?;
            }
        }
        Ok(())
    }

    fn collect_marketstack_coverage(
        &self,
        query: &MarketstackCacheQuery,
        eval_now: DateTime<Utc>,
        tail_start: NaiveDate,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<Vec<CoverageSpan>, CacheError> {
        let exchange = query.exchange.as_deref();
        let mut all_coverage = Vec::new();

        for symbol in &query.symbols {
            let scope = Self::marketstack_scope_key(symbol, exchange);
            let stored =
                self.store
                    .coverage_spans(ProviderKind::Marketstack, &scope, query.as_of)?;
            all_coverage.extend(Self::build_date_coverage_spans(
                &stored,
                eval_now,
                Some(tail_start),
                Some(&self.config.marketstack.tail_freshness),
            )?);

            if matches!(policy, CachePolicy::CacheOnly)
                && let (Some(start), Some(end)) = (query.date_from, query.date_to)
            {
                let requested = DateRange::new(start, end)?;
                let covered = Self::covered_date_ranges(&stored)?;
                for missing in SpanNormalizer::uncovered_date_ranges(requested, covered) {
                    gaps.push(CacheGap {
                        scope: scope.clone(),
                        span: TimeSpan::Dates(missing),
                        reason: GapReason::Offline,
                    });
                }
            }
        }

        Ok(all_coverage)
    }

    fn fetch_marketstack_tail_batch(
        &mut self,
        symbols: &[String],
        exchange: Option<&str>,
        tail_range: DateRange,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        if self.marketstack.is_none() {
            return self
                .handle_missing_marketstack_upstream(symbols, exchange, tail_range, policy, gaps);
        }

        if let Err(block) = ThrottleEvaluator::acquire_or_block(
            &self.store,
            &self.clock,
            ProviderKind::Marketstack,
            &self.config.marketstack.throttle,
            1,
        )? {
            for symbol in symbols {
                Self::handle_throttle_block(
                    policy,
                    ProviderKind::Marketstack,
                    block.clone(),
                    Self::marketstack_scope_key(symbol, exchange),
                    TimeSpan::Dates(tail_range),
                    gaps,
                )?;
            }
            return Ok(());
        }

        let mut request =
            MarketstackEodRequest::new(symbols.iter().cloned()).with_sort(SortOrder::Desc);
        if let Some(ex) = exchange {
            request = request.with_exchange(ex);
        }
        let page_limit = Self::marketstack_full_page_limit()?;
        let fetched_at = self.clock.now();
        let request_json = serde_json::json!({
            "symbols": symbols,
            "exchange": exchange,
            "limit": page_limit.get(),
            "offset": 0,
            "sort": "DESC",
            "mode": "tail_batch",
        })
        .to_string();

        let Some(client) = &self.marketstack else {
            return Err(CacheError::UpstreamNotConfigured {
                provider: ProviderKind::Marketstack,
            });
        };
        let call_result = client.eod_page(&request, page_limit, 0);

        match call_result {
            Ok(response) => {
                let coverage = Self::tail_batch_coverage(
                    symbols,
                    exchange,
                    tail_range,
                    &response.data,
                    response.pagination.next_offset().is_none(),
                );
                let fetch = NewFetchRecord {
                    provider: ProviderKind::Marketstack,
                    endpoint: "eod".to_string(),
                    origin: RecordOrigin::LiveFetch,
                    fetched_at,
                    request_json,
                    outcome: FetchOutcome::Success,
                    error_message: None,
                    cost_units: 1,
                    row_count: u64::try_from(response.data.len()).unwrap_or(u64::MAX),
                    provenance: None,
                };
                let _ = self
                    .store
                    .record_marketstack_batch(&fetch, &response.data, &coverage)?;
                Ok(())
            }
            Err(err) => self.handle_marketstack_fetch_error(
                MarketstackFailureContext {
                    symbols,
                    exchange,
                    range: tail_range,
                    fetched_at,
                    request_json,
                    policy,
                },
                gaps,
                err,
            ),
        }
    }

    fn tail_batch_coverage(
        symbols: &[String],
        exchange: Option<&str>,
        tail_range: DateRange,
        entries: &[MarketstackEodEntry],
        page_complete: bool,
    ) -> Vec<NewCoverageSpan> {
        let mut per_symbol_min: BTreeMap<String, NaiveDate> = BTreeMap::new();
        for entry in entries {
            let date = entry.date.date_naive();
            per_symbol_min
                .entry(entry.symbol.clone())
                .and_modify(|min_d| {
                    if date < *min_d {
                        *min_d = date;
                    }
                })
                .or_insert(date);
        }

        let mut coverage = Vec::with_capacity(symbols.len());
        for symbol in symbols {
            let scope_key = Self::marketstack_scope_key(symbol, exchange);
            let start = per_symbol_min
                .get(symbol)
                .copied()
                .map_or(tail_range.start, |min_d| min_d.min(tail_range.start));
            if per_symbol_min.contains_key(symbol) || page_complete {
                coverage.push(NewCoverageSpan {
                    scope_key,
                    range_start: TimestampCodec::format_date(start),
                    range_end: TimestampCodec::format_date(tail_range.end),
                    depth: CoverageDepth::Partial,
                });
            }
        }
        coverage
    }

    pub(super) fn handle_missing_marketstack_upstream(
        &self,
        symbols: &[String],
        exchange: Option<&str>,
        range: DateRange,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        if matches!(policy, CachePolicy::StaleOnThrottle) {
            for symbol in symbols {
                gaps.push(CacheGap {
                    scope: Self::marketstack_scope_key(symbol, exchange),
                    span: TimeSpan::Dates(range),
                    reason: GapReason::UpstreamMissing,
                });
            }
            return Ok(());
        }
        Err(CacheError::UpstreamNotConfigured {
            provider: ProviderKind::Marketstack,
        })
    }

    pub(super) fn handle_marketstack_fetch_error(
        &mut self,
        ctx: MarketstackFailureContext<'_>,
        gaps: &mut Vec<CacheGap>,
        err: MarketstackError,
    ) -> Result<(), CacheError> {
        self.record_marketstack_failure(ctx.fetched_at, ctx.request_json, &err)?;
        if matches!(ctx.policy, CachePolicy::StaleOnThrottle) {
            for symbol in ctx.symbols {
                gaps.push(CacheGap {
                    scope: Self::marketstack_scope_key(symbol, ctx.exchange),
                    span: TimeSpan::Dates(ctx.range),
                    reason: GapReason::FetchFailed {
                        message: err.to_string(),
                    },
                });
            }
            return Ok(());
        }
        Err(CacheError::Marketstack(err))
    }

    pub(super) fn record_marketstack_failure(
        &mut self,
        fetched_at: DateTime<Utc>,
        request_json: String,
        err: &MarketstackError,
    ) -> Result<(), CacheError> {
        let (outcome, cost_units) = UpstreamErrorClassifier::classify_marketstack(err);
        let prior = self.store.failure_state(ProviderKind::Marketstack)?;
        let retry_after = ThrottleEvaluator::next_retry_after(
            &self.config.marketstack.backoff,
            &prior,
            fetched_at,
            None,
        )?;
        let fetch = NewFetchRecord {
            provider: ProviderKind::Marketstack,
            endpoint: "eod".to_string(),
            origin: RecordOrigin::LiveFetch,
            fetched_at,
            request_json,
            outcome,
            error_message: Some(err.to_string()),
            cost_units,
            row_count: 0,
            provenance: None,
        };
        let _ = self.store.record_failed_fetch(&fetch, retry_after)?;
        Ok(())
    }
}
