use crate::cache::SqliteCache;
use crate::cache::marketstack::MarketstackFailureContext;
use crate::clock::CacheClock;
use crate::config::HistoryRefreshConfig;
use crate::error::CacheError;
use crate::store::{CoverageDepth, NewCoverageSpan, NewFetchRecord, TimestampCodec};
use crate::throttle::ThrottleEvaluator;
use crate::types::{
    CacheGap, CachePolicy, DateRange, FetchOutcome, FreshnessStatus, ProviderKind, RecordOrigin,
    TimeSpan,
};
use chrono::NaiveDate;
use marketfeed::marketstack::MarketstackEodRequest;
use marketfeed::pagination::SortOrder;

impl<C: CacheClock> SqliteCache<C> {
    pub(super) fn backfill_marketstack_gap(
        &mut self,
        symbol: &str,
        exchange: Option<&str>,
        gap_range: DateRange,
        policy: CachePolicy,
        gaps: &mut Vec<CacheGap>,
    ) -> Result<(), CacheError> {
        let scope_key = Self::marketstack_scope_key(symbol, exchange);
        if self.marketstack.is_none() {
            return self.handle_missing_marketstack_upstream(
                &[symbol.to_string()],
                exchange,
                gap_range,
                policy,
                gaps,
            );
        }

        let mut request = MarketstackEodRequest::new([symbol.to_string()])
            .with_sort(SortOrder::Desc)
            .with_date_from(gap_range.start)
            .with_date_to(gap_range.end);
        if let Some(ex) = exchange {
            request = request.with_exchange(ex);
        }

        let page_limit = Self::marketstack_full_page_limit()?;
        let max_pages = self.config.marketstack.max_pages_per_fetch.get();
        let mut offset = 0_u32;
        let mut earliest_seen: Option<NaiveDate> = None;

        for _ in 0..max_pages {
            if let Err(block) = ThrottleEvaluator::acquire_or_block(
                &self.store,
                &self.clock,
                ProviderKind::Marketstack,
                &self.config.marketstack.throttle,
                1,
            )? {
                let remaining_end = earliest_seen
                    .and_then(|d| d.pred_opt())
                    .map_or(gap_range.end, |d| d.min(gap_range.end));
                if gap_range.start <= remaining_end {
                    Self::handle_throttle_block(
                        policy,
                        ProviderKind::Marketstack,
                        block,
                        scope_key,
                        TimeSpan::Dates(DateRange {
                            start: gap_range.start,
                            end: remaining_end,
                        }),
                        gaps,
                    )?;
                }
                return Ok(());
            }

            let fetched_at = self.clock.now();
            let request_json = serde_json::json!({
                "symbols": [symbol],
                "exchange": exchange,
                "date_from": TimestampCodec::format_date(gap_range.start),
                "date_to": TimestampCodec::format_date(gap_range.end),
                "limit": page_limit.get(),
                "offset": offset,
                "sort": "DESC",
                "mode": "backfill",
            })
            .to_string();

            let Some(client) = &self.marketstack else {
                return Err(CacheError::UpstreamNotConfigured {
                    provider: ProviderKind::Marketstack,
                });
            };
            let call_result = client.eod_page(&request, page_limit, offset);

            match call_result {
                Ok(response) => {
                    for entry in &response.data {
                        let d = entry.date.date_naive();
                        earliest_seen = Some(earliest_seen.map_or(d, |cur| cur.min(d)));
                    }
                    let next_offset = response.pagination.next_offset();
                    let coverage = Self::backfill_page_coverage(
                        &scope_key,
                        gap_range,
                        earliest_seen,
                        next_offset.is_none(),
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
                    let _ =
                        self.store
                            .record_marketstack_batch(&fetch, &response.data, &coverage)?;

                    let Some(next) = next_offset else {
                        return Ok(());
                    };
                    offset = next;
                }
                Err(err) => {
                    let single_symbol = [symbol.to_string()];
                    return self.handle_marketstack_fetch_error(
                        MarketstackFailureContext {
                            symbols: &single_symbol,
                            exchange,
                            range: gap_range,
                            fetched_at,
                            request_json,
                            policy,
                        },
                        gaps,
                        err,
                    );
                }
            }
        }

        Ok(())
    }

    fn backfill_page_coverage(
        scope_key: &str,
        gap_range: DateRange,
        earliest_seen: Option<NaiveDate>,
        complete: bool,
    ) -> Vec<NewCoverageSpan> {
        if complete {
            return vec![NewCoverageSpan {
                scope_key: scope_key.to_string(),
                range_start: TimestampCodec::format_date(gap_range.start),
                range_end: TimestampCodec::format_date(gap_range.end),
                depth: CoverageDepth::Partial,
            }];
        }
        let Some(min_d) = earliest_seen else {
            return Vec::new();
        };
        vec![NewCoverageSpan {
            scope_key: scope_key.to_string(),
            range_start: TimestampCodec::format_date(min_d.max(gap_range.start)),
            range_end: TimestampCodec::format_date(gap_range.end),
            depth: CoverageDepth::Partial,
        }]
    }

    pub(super) fn maybe_refresh_marketstack_history(
        &mut self,
        symbols: &[String],
        exchange: Option<&str>,
    ) -> Result<(), CacheError> {
        let Some(refresh_cfg) = self.config.marketstack.history_refresh.clone() else {
            return Ok(());
        };
        if self.marketstack.is_none() {
            return Ok(());
        }

        let max_symbols = refresh_cfg.max_symbols_per_query.get();
        let mut reloaded_symbols = 0_u16;

        for symbol in symbols {
            if reloaded_symbols >= max_symbols {
                break;
            }
            if !self.symbol_needs_history_refresh(symbol, exchange, &refresh_cfg)? {
                continue;
            }
            if self.reload_marketstack_symbol_history(symbol, exchange, &refresh_cfg)? {
                reloaded_symbols = reloaded_symbols.saturating_add(1);
            } else {
                break;
            }
        }

        Ok(())
    }

    fn symbol_needs_history_refresh(
        &self,
        symbol: &str,
        exchange: Option<&str>,
        refresh_cfg: &HistoryRefreshConfig,
    ) -> Result<bool, CacheError> {
        let scope_key = Self::marketstack_scope_key(symbol, exchange);
        let now = self.clock.now();
        let last_full = self
            .store
            .last_full_history_fetch(ProviderKind::Marketstack, &scope_key)?;
        let stale = match last_full {
            None => true,
            Some(last_at) => matches!(
                refresh_cfg.schedule.evaluate_freshness(last_at, now)?,
                FreshnessStatus::Stale { .. }
            ),
        };
        if !stale {
            return Ok(false);
        }
        let remaining = ThrottleEvaluator::min_remaining_units(
            &self.store,
            ProviderKind::Marketstack,
            &self.config.marketstack.throttle,
            now,
        )?;
        Ok(remaining > refresh_cfg.min_remaining_quota)
    }

    fn reload_marketstack_symbol_history(
        &mut self,
        symbol: &str,
        exchange: Option<&str>,
        refresh_cfg: &HistoryRefreshConfig,
    ) -> Result<bool, CacheError> {
        let scope_key = Self::marketstack_scope_key(symbol, exchange);
        let page_limit = Self::marketstack_full_page_limit()?;
        let max_pages = self.config.marketstack.max_pages_per_fetch.get();

        let mut request =
            MarketstackEodRequest::new([symbol.to_string()]).with_sort(SortOrder::Desc);
        if let Some(ex) = exchange {
            request = request.with_exchange(ex);
        }

        let mut offset = 0_u32;
        let mut min_date: Option<NaiveDate> = None;
        let mut max_date: Option<NaiveDate> = None;

        for _ in 0..max_pages {
            let page_now = self.clock.now();
            let rem = ThrottleEvaluator::min_remaining_units(
                &self.store,
                ProviderKind::Marketstack,
                &self.config.marketstack.throttle,
                page_now,
            )?;
            if rem <= refresh_cfg.min_remaining_quota {
                return Ok(false);
            }
            if ThrottleEvaluator::acquire_or_block(
                &self.store,
                &self.clock,
                ProviderKind::Marketstack,
                &self.config.marketstack.throttle,
                1,
            )?
            .is_err()
            {
                return Ok(false);
            }

            let fetched_at = self.clock.now();
            let request_json = serde_json::json!({
                "symbols": [symbol],
                "exchange": exchange,
                "limit": page_limit.get(),
                "offset": offset,
                "sort": "DESC",
                "mode": "history_refresh",
            })
            .to_string();

            let Some(client) = &self.marketstack else {
                return Ok(false);
            };
            let call_result = client.eod_page(&request, page_limit, offset);

            match call_result {
                Ok(response) => {
                    for entry in &response.data {
                        let d = entry.date.date_naive();
                        min_date = Some(min_date.map_or(d, |cur| cur.min(d)));
                        max_date = Some(max_date.map_or(d, |cur| cur.max(d)));
                    }
                    let next_offset = response.pagination.next_offset();
                    let coverage = if next_offset.is_none() {
                        let today = fetched_at.date_naive();
                        let start = min_date.unwrap_or(today);
                        let end = max_date.map_or(today, |d| d.max(today));
                        vec![NewCoverageSpan {
                            scope_key: scope_key.clone(),
                            range_start: TimestampCodec::format_date(start),
                            range_end: TimestampCodec::format_date(end),
                            depth: CoverageDepth::FullHistory,
                        }]
                    } else {
                        Vec::new()
                    };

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
                    let _ =
                        self.store
                            .record_marketstack_batch(&fetch, &response.data, &coverage)?;

                    let Some(next) = next_offset else {
                        return Ok(true);
                    };
                    offset = next;
                }
                Err(err) => {
                    self.record_marketstack_failure(fetched_at, request_json, &err)?;
                    return Ok(false);
                }
            }
        }

        Ok(false)
    }
}
