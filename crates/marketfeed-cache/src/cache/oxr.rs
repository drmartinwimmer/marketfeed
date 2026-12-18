use crate::cache::SqliteCache;
use crate::clock::CacheClock;
use crate::error::CacheError;
use crate::store::{
    CoverageDepth, NewCoverageSpan, NewFetchRecord, StoredCoverageSpan, TimestampCodec,
};
use crate::throttle::ThrottleEvaluator;
use crate::types::{
    CacheGap, CachePolicy, CacheResult, CoverageSpan, DateRange, FetchOutcome, FreshnessStatus,
    GapReason, OxrCacheQuery, OxrEndpointKind, ProviderKind, RecordOrigin, SpanNormalizer,
    TimeSpan,
};
use crate::upstream::UpstreamErrorClassifier;
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::oxr::{
    OxrAlternativeMode, OxrError, OxrHistoricalRequest, OxrLatestRequest, OxrRates,
};

struct OxrFailureContext<'a> {
    endpoint: &'a str,
    scope: String,
    span: TimeSpan,
    fetched_at: DateTime<Utc>,
    request_json: String,
    policy: CachePolicy,
}

impl<C: CacheClock> SqliteCache<C> {
    pub(super) fn oxr_scope_key(base: &str, kind: OxrEndpointKind) -> String {
        format!("{base}:{}", kind.as_str())
    }

    pub(super) fn execute_oxr_query(
        &mut self,
        query: &OxrCacheQuery,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        if query.base.trim().is_empty() {
            return Err(CacheError::InvalidQuery {
                message: "OXR base currency must not be empty".to_string(),
            });
        }
        Self::validate_date_bounds(query.date_from, query.date_to)?;

        let now = query.as_of.unwrap_or_else(|| self.clock.now());
        let today = now.date_naive();
        let effective_policy = if query.as_of.is_some() {
            CachePolicy::CacheOnly
        } else {
            query.policy
        };

        let mut gaps = Vec::new();
        if !matches!(effective_policy, CachePolicy::CacheOnly) {
            self.refresh_oxr_live(query, now, today, effective_policy, &mut gaps)?;
        }

        let records = self.store.query_oxr_rates(
            &query.base,
            &query.symbols,
            query.date_from,
            query.date_to,
            query.endpoint_kind,
            query.as_of,
        )?;

        let eval_now = query.as_of.unwrap_or_else(|| self.clock.now());
        let coverage =
            self.collect_oxr_coverage(query, eval_now, today, effective_policy, &mut gaps)?;

        Ok(CacheResult {
            records,
            coverage: SpanNormalizer::normalize_coverage(coverage),
            gaps: SpanNormalizer::normalize_gaps(gaps),
        })
    }

    fn refresh_oxr_live(
        &mut self,
        query: &OxrCacheQuery,
        now: DateTime<Utc>,
        today: NaiveDate,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        if query.endpoint_kind != Some(OxrEndpointKind::Latest) {
            self.refresh_oxr_historical_dates(query, today, policy, gaps)?;
        }
        let include_latest = query.endpoint_kind != Some(OxrEndpointKind::Historical)
            && query.date_to.is_none_or(|end| end >= today);
        if include_latest {
            self.refresh_oxr_latest_if_stale(&query.base, now, today, policy, gaps)?;
        }
        Ok(())
    }

    fn refresh_oxr_historical_dates(
        &mut self,
        query: &OxrCacheQuery,
        today: NaiveDate,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let Some(start) = query.date_from else {
            return Ok(());
        };
        let Some(yesterday) = today.pred_opt() else {
            return Ok(());
        };
        let hist_end = query.date_to.unwrap_or(today).min(yesterday);
        if start > hist_end {
            return Ok(());
        }

        let hist_scope = Self::oxr_scope_key(&query.base, OxrEndpointKind::Historical);
        let stored_hist = self
            .store
            .coverage_spans(ProviderKind::Oxr, &hist_scope, None)?;
        let covered = Self::covered_date_ranges(&stored_hist)?;
        let hist_range = DateRange::new(start, hist_end)?;
        let missing_ranges = if matches!(policy, CachePolicy::ForceRefresh) {
            vec![hist_range]
        } else {
            SpanNormalizer::uncovered_date_ranges(hist_range, covered)
        };

        for missing in missing_ranges {
            self.fetch_oxr_historical_range(&query.base, missing, policy, gaps)?;
        }
        Ok(())
    }

    fn fetch_oxr_historical_range(
        &mut self,
        base: &str,
        range: DateRange,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let mut day = range.start;
        while day <= range.end {
            self.fetch_oxr_historical_date(base, day, policy, gaps)?;
            let Some(next) = day.succ_opt() else {
                break;
            };
            day = next;
        }
        Ok(())
    }

    fn refresh_oxr_latest_if_stale(
        &mut self,
        base: &str,
        now: DateTime<Utc>,
        today: NaiveDate,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let latest_scope = Self::oxr_scope_key(base, OxrEndpointKind::Latest);
        let stored_latest = self
            .store
            .coverage_spans(ProviderKind::Oxr, &latest_scope, None)?;
        let last_fetch = stored_latest.iter().map(|s| s.fetched_at).max();
        let needs_latest = match (policy, last_fetch) {
            (CachePolicy::ForceRefresh, _) | (_, None) => true,
            (_, Some(last_at)) => matches!(
                self.config
                    .oxr
                    .latest_freshness
                    .evaluate_freshness(last_at, now)?,
                FreshnessStatus::Stale { .. }
            ),
        };
        if needs_latest {
            self.fetch_oxr_latest(base, today, policy, gaps)?;
        }
        Ok(())
    }

    fn fetch_oxr_historical_date(
        &mut self,
        base: &str,
        date: NaiveDate,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let scope = Self::oxr_scope_key(base, OxrEndpointKind::Historical);
        let date_span = TimeSpan::Dates(DateRange {
            start: date,
            end: date,
        });

        if self.oxr.is_none() {
            return Self::handle_missing_oxr_upstream(scope, date_span, policy, gaps);
        }

        if let Err(block) = ThrottleEvaluator::acquire_or_block(
            &self.store,
            &self.clock,
            ProviderKind::Oxr,
            &self.config.oxr.throttle,
            1,
        )? {
            return Self::handle_throttle_block(
                policy,
                ProviderKind::Oxr,
                block,
                scope,
                date_span,
                gaps,
            );
        }

        // Always request the unfiltered full currency sheet including alternative currencies.
        let request = OxrHistoricalRequest::new(date)
            .with_base(base)
            .with_alternative(OxrAlternativeMode::IncludeAlternative);
        let fetched_at = self.clock.now();
        let request_json = serde_json::json!({
            "base": base,
            "date": TimestampCodec::format_date(date),
            "show_alternative": true,
        })
        .to_string();

        let Some(client) = &self.oxr else {
            return Err(CacheError::UpstreamNotConfigured {
                provider: ProviderKind::Oxr,
            });
        };
        let call_result = client.historical(&request);

        match call_result {
            Ok(rates) => {
                let date_str = TimestampCodec::format_date(date);
                let coverage = [NewCoverageSpan {
                    scope_key: scope,
                    range_start: date_str.clone(),
                    range_end: date_str,
                    depth: CoverageDepth::Partial,
                }];
                let fetch = NewFetchRecord {
                    provider: ProviderKind::Oxr,
                    endpoint: "historical".to_string(),
                    origin: RecordOrigin::LiveFetch,
                    fetched_at,
                    request_json,
                    outcome: FetchOutcome::Success,
                    error_message: None,
                    cost_units: 1,
                    row_count: 1,
                    provenance: None,
                };
                let _ = self.store.record_oxr_batch(
                    &fetch,
                    &[(OxrEndpointKind::Historical, rates)],
                    &coverage,
                )?;
                Ok(())
            }
            Err(err) => self.handle_oxr_fetch_error(
                OxrFailureContext {
                    endpoint: "historical",
                    scope,
                    span: date_span,
                    fetched_at,
                    request_json,
                    policy,
                },
                gaps,
                err,
            ),
        }
    }

    fn fetch_oxr_latest(
        &mut self,
        base: &str,
        today: NaiveDate,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let scope = Self::oxr_scope_key(base, OxrEndpointKind::Latest);
        let date_span = TimeSpan::Dates(DateRange {
            start: today,
            end: today,
        });

        if self.oxr.is_none() {
            return Self::handle_missing_oxr_upstream(scope, date_span, policy, gaps);
        }

        if let Err(block) = ThrottleEvaluator::acquire_or_block(
            &self.store,
            &self.clock,
            ProviderKind::Oxr,
            &self.config.oxr.throttle,
            1,
        )? {
            return Self::handle_throttle_block(
                policy,
                ProviderKind::Oxr,
                block,
                scope,
                date_span,
                gaps,
            );
        }

        let request = OxrLatestRequest::new()
            .with_base(base)
            .with_alternative(OxrAlternativeMode::IncludeAlternative);
        let fetched_at = self.clock.now();
        let request_json = serde_json::json!({
            "base": base,
            "show_alternative": true,
        })
        .to_string();

        let Some(client) = &self.oxr else {
            return Err(CacheError::UpstreamNotConfigured {
                provider: ProviderKind::Oxr,
            });
        };
        let call_result = client.latest(&request);

        match call_result {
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
                let fetch = NewFetchRecord {
                    provider: ProviderKind::Oxr,
                    endpoint: "latest".to_string(),
                    origin: RecordOrigin::LiveFetch,
                    fetched_at,
                    request_json,
                    outcome: FetchOutcome::Success,
                    error_message: None,
                    cost_units: 1,
                    row_count: 1,
                    provenance: None,
                };
                let _ = self.store.record_oxr_batch(
                    &fetch,
                    &[(OxrEndpointKind::Latest, rates)],
                    &coverage,
                )?;
                Ok(())
            }
            Err(err) => self.handle_oxr_fetch_error(
                OxrFailureContext {
                    endpoint: "latest",
                    scope,
                    span: date_span,
                    fetched_at,
                    request_json,
                    policy,
                },
                gaps,
                err,
            ),
        }
    }

    fn collect_oxr_coverage(
        &self,
        query: &OxrCacheQuery,
        eval_now: DateTime<Utc>,
        today: NaiveDate,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<Vec<CoverageSpan>, CacheError> {
        let hist_scope = Self::oxr_scope_key(&query.base, OxrEndpointKind::Historical);
        let latest_scope = Self::oxr_scope_key(&query.base, OxrEndpointKind::Latest);
        let mut coverage = Vec::new();

        if query.endpoint_kind != Some(OxrEndpointKind::Latest) {
            let stored_hist =
                self.store
                    .coverage_spans(ProviderKind::Oxr, &hist_scope, query.as_of)?;
            coverage.extend(Self::build_date_coverage_spans(
                &stored_hist,
                eval_now,
                None,
                None,
            )?);
            if matches!(policy, CachePolicy::CacheOnly) {
                Self::append_oxr_offline_historical_gaps(
                    query,
                    today,
                    &hist_scope,
                    &stored_hist,
                    gaps,
                )?;
            }
        }

        if query.endpoint_kind != Some(OxrEndpointKind::Historical) {
            let stored_latest =
                self.store
                    .coverage_spans(ProviderKind::Oxr, &latest_scope, query.as_of)?;
            coverage.extend(Self::build_date_coverage_spans(
                &stored_latest,
                eval_now,
                Some(today),
                Some(&self.config.oxr.latest_freshness),
            )?);
            if matches!(policy, CachePolicy::CacheOnly)
                && stored_latest.is_empty()
                && query.date_to.is_none_or(|end| end >= today)
            {
                gaps.push(CacheGap {
                    scope: latest_scope,
                    span: TimeSpan::Dates(DateRange {
                        start: today,
                        end: today,
                    }),
                    reason: GapReason::Offline,
                });
            }
        }

        Ok(coverage)
    }

    fn append_oxr_offline_historical_gaps(
        query: &OxrCacheQuery,
        today: NaiveDate,
        hist_scope: &str,
        stored_hist: &[StoredCoverageSpan],
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let (Some(start), Some(end), Some(yesterday)) =
            (query.date_from, query.date_to, today.pred_opt())
        else {
            return Ok(());
        };
        let hist_end = end.min(yesterday);
        if start > hist_end {
            return Ok(());
        }
        let covered = Self::covered_date_ranges(stored_hist)?;
        for missing in
            SpanNormalizer::uncovered_date_ranges(DateRange::new(start, hist_end)?, covered)
        {
            gaps.push(CacheGap {
                scope: hist_scope.to_string(),
                span: TimeSpan::Dates(missing),
                reason: GapReason::Offline,
            });
        }
        Ok(())
    }

    fn handle_missing_oxr_upstream(
        scope: String,
        span: TimeSpan,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        if matches!(policy, CachePolicy::StaleOnThrottle) {
            gaps.push(CacheGap {
                scope,
                span,
                reason: GapReason::UpstreamMissing,
            });
            return Ok(());
        }
        Err(CacheError::UpstreamNotConfigured {
            provider: ProviderKind::Oxr,
        })
    }

    fn handle_oxr_fetch_error(
        &mut self,
        ctx: OxrFailureContext<'_>,
        gaps: &mut Vec<CacheGap>,
        err: OxrError,
    ) -> Result<(), CacheError> {
        let (outcome, cost_units) = UpstreamErrorClassifier::classify_oxr(&err);
        let prior = self.store.failure_state(ProviderKind::Oxr)?;
        let retry_after = ThrottleEvaluator::next_retry_after(
            &self.config.oxr.backoff,
            &prior,
            ctx.fetched_at,
            None,
        )?;
        let fetch = NewFetchRecord {
            provider: ProviderKind::Oxr,
            endpoint: ctx.endpoint.to_string(),
            origin: RecordOrigin::LiveFetch,
            fetched_at: ctx.fetched_at,
            request_json: ctx.request_json,
            outcome,
            error_message: Some(err.to_string()),
            cost_units,
            row_count: 0,
            provenance: None,
        };
        let _ = self.store.record_failed_fetch(&fetch, retry_after)?;
        if matches!(ctx.policy, CachePolicy::StaleOnThrottle) {
            gaps.push(CacheGap {
                scope: ctx.scope,
                span: ctx.span,
                reason: GapReason::FetchFailed {
                    message: err.to_string(),
                },
            });
            return Ok(());
        }
        Err(CacheError::Oxr(err))
    }
}
