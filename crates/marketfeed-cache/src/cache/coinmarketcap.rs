use crate::cache::SqliteCache;
use crate::clock::CacheClock;
use crate::error::CacheError;
use crate::store::{CoverageDepth, NewCoverageSpan, NewFetchRecord, TimestampCodec};
use crate::throttle::ThrottleEvaluator;
use crate::types::{
    CacheGap, CachePolicy, CacheResult, CoinmarketcapCacheQuery, CoverageSpan, FetchOutcome,
    FreshnessStatus, GapReason, ProviderKind, RecordOrigin, SpanNormalizer, TimeSpan,
    TimestampRange,
};
use crate::upstream::UpstreamErrorClassifier;
use chrono::{DateTime, Utc};
use marketfeed::coinmarketcap::{CoinmarketcapAssetQuote, CoinmarketcapQuotesRequest};

impl<C: CacheClock> SqliteCache<C> {
    pub(super) fn execute_coinmarketcap_query(
        &mut self,
        query: &CoinmarketcapCacheQuery,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        if query.symbols.is_empty() || query.symbols.iter().any(|s| s.trim().is_empty()) {
            return Err(CacheError::InvalidQuery {
                message: "CoinMarketCap query requires at least one non-empty symbol".to_string(),
            });
        }
        Self::validate_timestamp_bounds(query.from, query.to)?;

        let now = query.as_of.unwrap_or_else(|| self.clock.now());
        let effective_policy = if query.as_of.is_some() {
            CachePolicy::CacheOnly
        } else {
            query.policy
        };

        let mut gaps = Vec::new();
        let query_wants_latest = query.to.is_none_or(|end| end >= now);
        if !matches!(effective_policy, CachePolicy::CacheOnly) && query_wants_latest {
            let stale_symbols =
                self.find_stale_coinmarketcap_symbols(&query.symbols, now, effective_policy)?;
            if !stale_symbols.is_empty() {
                self.fetch_coinmarketcap_batch(
                    &stale_symbols,
                    &query.convert,
                    now,
                    effective_policy,
                    &mut gaps,
                )?;
            }
        }

        let records = self.store.query_coinmarketcap_quotes(
            &query.symbols,
            query.from,
            query.to,
            query.as_of,
        )?;

        let eval_now = query.as_of.unwrap_or_else(|| self.clock.now());
        let coverage =
            self.collect_coinmarketcap_coverage(query, eval_now, effective_policy, &mut gaps)?;

        Ok(CacheResult {
            records,
            coverage: SpanNormalizer::normalize_coverage(coverage),
            gaps: SpanNormalizer::normalize_gaps(gaps),
        })
    }

    fn find_stale_coinmarketcap_symbols(
        &self,
        symbols: &[String],
        now: DateTime<Utc>,
        policy: CachePolicy,
    ) -> Result<Vec<String>, CacheError> {
        let mut stale = Vec::new();
        for symbol in symbols {
            let stored = self
                .store
                .coverage_spans(ProviderKind::Coinmarketcap, symbol, None)?;
            let latest_fetch = stored.iter().map(|s| s.fetched_at).max();
            let needs_refresh = match (policy, latest_fetch) {
                (CachePolicy::ForceRefresh, _) | (_, None) => true,
                (_, Some(last_at)) => matches!(
                    self.config
                        .coinmarketcap
                        .freshness
                        .evaluate_freshness(last_at, now)?,
                    FreshnessStatus::Stale { .. }
                ),
            };
            if needs_refresh {
                stale.push(symbol.clone());
            }
        }
        Ok(stale)
    }

    fn fetch_coinmarketcap_batch(
        &mut self,
        stale_symbols: &[String],
        requested_convert: &[String],
        now: DateTime<Utc>,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let gap_span = TimeSpan::Timestamps(TimestampRange {
            start: now,
            end: now,
        });

        if self.coinmarketcap.is_none() {
            if matches!(policy, CachePolicy::StaleOnThrottle) {
                for symbol in stale_symbols {
                    gaps.push(CacheGap {
                        scope: symbol.clone(),
                        span: gap_span,
                        reason: GapReason::UpstreamMissing,
                    });
                }
                return Ok(());
            }
            return Err(CacheError::UpstreamNotConfigured {
                provider: ProviderKind::Coinmarketcap,
            });
        }

        if let Err(block) = ThrottleEvaluator::acquire_or_block(
            &self.store,
            &self.clock,
            ProviderKind::Coinmarketcap,
            &self.config.coinmarketcap.throttle,
            1,
        )? {
            for symbol in stale_symbols {
                Self::handle_throttle_block(
                    policy,
                    ProviderKind::Coinmarketcap,
                    block.clone(),
                    symbol.clone(),
                    gap_span,
                    gaps,
                )?;
            }
            return Ok(());
        }

        let convert = if requested_convert.is_empty() {
            self.config.coinmarketcap.default_convert.clone()
        } else {
            requested_convert.to_vec()
        };
        let mut request = CoinmarketcapQuotesRequest::new(stale_symbols.iter().cloned());
        if !convert.is_empty() {
            request = request.with_convert(convert.iter().cloned());
        }
        let fetched_at = self.clock.now();
        let request_json = serde_json::json!({
            "symbols": stale_symbols,
            "convert": &convert,
        })
        .to_string();

        let Some(client) = &self.coinmarketcap else {
            return Err(CacheError::UpstreamNotConfigured {
                provider: ProviderKind::Coinmarketcap,
            });
        };
        let call_result = client.quotes_latest(&request);

        match call_result {
            Ok(response) => {
                let fallback_ts = response.status.timestamp;
                let cost_units = u64::try_from(response.status.credit_count)
                    .unwrap_or(1)
                    .max(1);
                let mut quotes = Vec::new();
                for list in response.data.values() {
                    quotes.extend(list.iter().cloned());
                }
                let ts_str = TimestampCodec::format_utc(fetched_at);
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
                    fetched_at,
                    request_json,
                    outcome: FetchOutcome::Success,
                    error_message: None,
                    cost_units,
                    row_count: u64::try_from(quotes.len()).unwrap_or(u64::MAX),
                    provenance: None,
                };
                let _ = self.store.record_coinmarketcap_batch(
                    &fetch,
                    &quotes,
                    fallback_ts,
                    &coverage,
                )?;
                Ok(())
            }
            Err(err) => {
                let (outcome, cost_units) = UpstreamErrorClassifier::classify_coinmarketcap(&err);
                let prior = self.store.failure_state(ProviderKind::Coinmarketcap)?;
                let retry_after = ThrottleEvaluator::next_retry_after(
                    &self.config.coinmarketcap.backoff,
                    &prior,
                    fetched_at,
                    None,
                )?;
                let fetch = NewFetchRecord {
                    provider: ProviderKind::Coinmarketcap,
                    endpoint: "quotes_latest".to_string(),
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
                if matches!(policy, CachePolicy::StaleOnThrottle) {
                    for symbol in stale_symbols {
                        gaps.push(CacheGap {
                            scope: symbol.clone(),
                            span: gap_span,
                            reason: GapReason::FetchFailed {
                                message: err.to_string(),
                            },
                        });
                    }
                    return Ok(());
                }
                Err(CacheError::Coinmarketcap(err))
            }
        }
    }

    fn collect_coinmarketcap_coverage(
        &self,
        query: &CoinmarketcapCacheQuery,
        eval_now: DateTime<Utc>,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<Vec<CoverageSpan>, CacheError> {
        let mut coverage = Vec::new();
        for symbol in &query.symbols {
            let stored =
                self.store
                    .coverage_spans(ProviderKind::Coinmarketcap, symbol, query.as_of)?;
            for row in &stored {
                let start = TimestampCodec::parse_utc(&row.range_start, "range_start")?;
                let end = TimestampCodec::parse_utc(&row.range_end, "range_end")?;
                let freshness = self
                    .config
                    .coinmarketcap
                    .freshness
                    .evaluate_freshness(row.fetched_at, eval_now)?;
                coverage.push(CoverageSpan {
                    scope: row.scope_key.clone(),
                    span: TimeSpan::Timestamps(TimestampRange::new(start, end)?),
                    fetched_at: row.fetched_at,
                    freshness,
                });
            }
            if matches!(policy, CachePolicy::CacheOnly) && stored.is_empty() {
                let start = query.from.unwrap_or(eval_now);
                let end = query.to.unwrap_or(eval_now);
                if start <= end {
                    gaps.push(CacheGap {
                        scope: symbol.clone(),
                        span: TimeSpan::Timestamps(TimestampRange { start, end }),
                        reason: GapReason::Offline,
                    });
                }
            }
        }
        Ok(coverage)
    }
}
