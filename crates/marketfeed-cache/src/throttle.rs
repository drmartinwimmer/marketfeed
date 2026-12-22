use crate::config::{BackoffStrategy, QuotaRule, QuotaWindow, ThrottleConfig};
use crate::db::{
    NewFetchRecord, ProviderFailureState, QuotaUsageEntry, SqliteDb, WindowLowerBound,
};
use crate::error::CacheError;
use crate::model::{ProviderKind, UpdateStatus};
use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc};

/// Non-blocking evaluator for persistent rate limits, multi-window quota budgets, quota reserves,
/// and failure backoff state.
pub(crate) struct ThrottleGate;

impl ThrottleGate {
    /// Checks whether `provider` has capacity for `requested_units` at `now` and is not in
    /// persistent failure backoff. Returns `Ok(None)` if allowed, or `Ok(Some(UpdateStatus))` if
    /// blocked. Never sleeps.
    pub(crate) fn check(
        db: &SqliteDb,
        provider: ProviderKind,
        throttle: &ThrottleConfig,
        requested_units: u64,
        now: DateTime<Utc>,
    ) -> Result<Option<UpdateStatus>, CacheError> {
        let failure_state = db.failure_state(provider)?;
        if let Some(retry_after) = failure_state.retry_after
            && retry_after > now
        {
            return Ok(Some(UpdateStatus::BackoffActive { retry_after }));
        }

        let mut blocked = false;
        let mut blocking_retry: Option<DateTime<Utc>> = None;

        for rule in &throttle.rules {
            let (window_start, bound) = Self::window_start(rule.window, now)?;
            let entries = db.quota_usage_since(provider, window_start, bound)?;
            let used: u64 = entries
                .iter()
                .fold(0_u64, |acc, item| acc.saturating_add(item.cost_units));

            if used.saturating_add(requested_units) <= rule.max_units {
                continue;
            }

            blocked = true;
            let retry_at = Self::compute_retry_after(rule, now, &entries, used, requested_units)?;
            blocking_retry = match (blocking_retry, retry_at) {
                (Some(existing), Some(candidate)) => Some(existing.max(candidate)),
                (None, Some(candidate)) => Some(candidate),
                (existing, None) => existing,
            };
        }

        if blocked {
            Ok(Some(UpdateStatus::QuotaExceeded {
                retry_after: blocking_retry,
            }))
        } else {
            Ok(None)
        }
    }

    /// Computes the minimum remaining quota units across all configured quota rules for `provider`
    /// (returns `u64::MAX` when no quota rules are configured).
    pub(crate) fn min_remaining_units(
        db: &SqliteDb,
        provider: ProviderKind,
        throttle: &ThrottleConfig,
        now: DateTime<Utc>,
    ) -> Result<u64, CacheError> {
        let mut min_remaining = u64::MAX;
        for rule in &throttle.rules {
            let (window_start, bound) = Self::window_start(rule.window, now)?;
            let entries = db.quota_usage_since(provider, window_start, bound)?;
            let used: u64 = entries
                .iter()
                .fold(0_u64, |acc, item| acc.saturating_add(item.cost_units));
            min_remaining = min_remaining.min(rule.max_units.saturating_sub(used));
        }
        Ok(min_remaining)
    }

    /// Computes the next retry timestamp after a failure at `failed_at`.
    pub(crate) fn next_retry_after(
        backoff: &BackoffStrategy,
        prior_state: &ProviderFailureState,
        failed_at: DateTime<Utc>,
    ) -> Result<DateTime<Utc>, CacheError> {
        backoff.next_retry(
            failed_at,
            prior_state.consecutive_failures.saturating_add(1),
        )
    }

    fn window_start(
        window: QuotaWindow,
        now: DateTime<Utc>,
    ) -> Result<(DateTime<Utc>, WindowLowerBound), CacheError> {
        match window {
            QuotaWindow::Seconds(n) => {
                let secs = i64::try_from(n).map_err(|err| CacheError::InvalidConfig {
                    message: format!("quota window {n}s exceeds supported range: {err}"),
                })?;
                Ok((now - Duration::seconds(secs), WindowLowerBound::Exclusive))
            }
            QuotaWindow::Minutes(n) => {
                let mins = i64::try_from(n).map_err(|err| CacheError::InvalidConfig {
                    message: format!("quota window {n}m exceeds supported range: {err}"),
                })?;
                Ok((now - Duration::minutes(mins), WindowLowerBound::Exclusive))
            }
            QuotaWindow::Days(n) => {
                let days = i64::try_from(n).map_err(|err| CacheError::InvalidConfig {
                    message: format!("quota window {n}d exceeds supported range: {err}"),
                })?;
                Ok((now - Duration::days(days), WindowLowerBound::Exclusive))
            }
            QuotaWindow::CalendarMonth => {
                let first_day = NaiveDate::from_ymd_opt(now.year(), now.month(), 1)
                    .and_then(|d| d.and_hms_opt(0, 0, 0))
                    .ok_or_else(|| CacheError::InvalidConfig {
                        message: "failed to construct calendar month boundary".to_string(),
                    })?;
                Ok((
                    Utc.from_utc_datetime(&first_day),
                    WindowLowerBound::Inclusive,
                ))
            }
        }
    }

    fn compute_retry_after(
        rule: &QuotaRule,
        now: DateTime<Utc>,
        entries: &[QuotaUsageEntry],
        used: u64,
        requested_units: u64,
    ) -> Result<Option<DateTime<Utc>>, CacheError> {
        if requested_units > rule.max_units {
            return Ok(None);
        }
        match rule.window {
            QuotaWindow::CalendarMonth => {
                let (next_year, next_month) = if now.month() == 12 {
                    (now.year() + 1, 1)
                } else {
                    (now.year(), now.month() + 1)
                };
                let next_start = NaiveDate::from_ymd_opt(next_year, next_month, 1)
                    .and_then(|d| d.and_hms_opt(0, 0, 0))
                    .ok_or_else(|| CacheError::InvalidConfig {
                        message: "failed to compute next calendar month boundary".to_string(),
                    })?;
                Ok(Some(Utc.from_utc_datetime(&next_start)))
            }
            QuotaWindow::Seconds(n) => Ok(Self::rolling_release_time(
                entries,
                used,
                requested_units,
                rule.max_units,
                Duration::seconds(i64::try_from(n).unwrap_or(i64::MAX)),
            )),
            QuotaWindow::Minutes(n) => Ok(Self::rolling_release_time(
                entries,
                used,
                requested_units,
                rule.max_units,
                Duration::minutes(i64::try_from(n).unwrap_or(i64::MAX)),
            )),
            QuotaWindow::Days(n) => Ok(Self::rolling_release_time(
                entries,
                used,
                requested_units,
                rule.max_units,
                Duration::days(i64::try_from(n).unwrap_or(i64::MAX)),
            )),
        }
    }

    pub(crate) fn record_failure(
        db: &mut SqliteDb,
        backoff: &BackoffStrategy,
        fetch: &NewFetchRecord,
    ) -> Result<i64, CacheError> {
        let prior = db.failure_state(fetch.provider)?;
        let retry_after = Self::next_retry_after(backoff, &prior, fetch.fetched_at)?;
        db.record_failed_fetch(fetch, retry_after)
    }

    fn rolling_release_time(
        entries: &[QuotaUsageEntry],
        used: u64,
        requested_units: u64,
        max_units: u64,
        window_len: Duration,
    ) -> Option<DateTime<Utc>> {
        let needed_to_free = used
            .saturating_add(requested_units)
            .saturating_sub(max_units);
        let mut freed = 0_u64;
        for entry in entries {
            freed = freed.saturating_add(entry.cost_units);
            if freed >= needed_to_free {
                return Some(entry.fetched_at + window_len);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SqliteStorageConfig;
    use crate::db::NewFetchRecord;
    use crate::model::{FetchOutcome, FetchRequestMeta, RecordOrigin};
    use googletest::prelude::*;

    fn record_cost(
        db: &mut SqliteDb,
        provider: ProviderKind,
        at: DateTime<Utc>,
        cost_units: u64,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let tx = db.transaction()?;
        let fetch = NewFetchRecord {
            provider,
            endpoint: "eod".to_string(),
            origin: RecordOrigin::LiveFetch,
            fetched_at: at,
            request: FetchRequestMeta::MarketstackRecent {
                symbols: vec!["AAPL".to_string()],
            },
            outcome: FetchOutcome::Success,
            error_message: None,
            cost_units,
            row_count: 1,
            provenance: None,
        };
        let _ = SqliteDb::insert_fetch_tx(&tx, &fetch)?;
        tx.commit()?;
        Ok(())
    }

    #[googletest::test]
    fn check_rolling_and_calendar_month_quotas_returns_exact_retry_after()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut db = SqliteDb::open_in_memory(SqliteStorageConfig::default())?;
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 15, 12, 0, 0)
            .single()
            .ok_or("t0")?;
        let throttle = ThrottleConfig {
            rules: vec![
                QuotaRule {
                    max_units: 1,
                    window: QuotaWindow::Seconds(10),
                },
                QuotaRule {
                    max_units: 2,
                    window: QuotaWindow::CalendarMonth,
                },
            ],
        };

        assert_that!(
            ThrottleGate::check(&db, ProviderKind::Marketstack, &throttle, 1, t0)?,
            none()
        );
        record_cost(&mut db, ProviderKind::Marketstack, t0, 1)?;

        // Blocked by 10s rolling window at t0 + 5s -> retry_after == t0 + 10s.
        let blocked_short = ThrottleGate::check(
            &db,
            ProviderKind::Marketstack,
            &throttle,
            1,
            t0 + Duration::seconds(5),
        )?;
        assert_that!(
            blocked_short,
            some(eq(UpdateStatus::QuotaExceeded {
                retry_after: Some(t0 + Duration::seconds(10)),
            }))
        );

        // At exact boundary t0 + 10s, exclusive rolling window allows a 2nd request.
        assert_that!(
            ThrottleGate::check(
                &db,
                ProviderKind::Marketstack,
                &throttle,
                1,
                t0 + Duration::seconds(10)
            )?,
            none()
        );
        record_cost(
            &mut db,
            ProviderKind::Marketstack,
            t0 + Duration::seconds(10),
            1,
        )?;

        // Now calendar month quota (2 units) is exhausted -> retry_after is May 1st 00:00Z.
        let expected_reset = Utc
            .with_ymd_and_hms(2025, 5, 1, 0, 0, 0)
            .single()
            .ok_or("may1")?;
        let blocked_month = ThrottleGate::check(
            &db,
            ProviderKind::Marketstack,
            &throttle,
            1,
            t0 + Duration::seconds(30),
        )?;
        assert_that!(
            blocked_month,
            some(eq(UpdateStatus::QuotaExceeded {
                retry_after: Some(expected_reset),
            }))
        );
        assert_that!(
            ThrottleGate::min_remaining_units(
                &db,
                ProviderKind::Marketstack,
                &throttle,
                t0 + Duration::seconds(30)
            )?,
            eq(0)
        );
        Ok(())
    }
}
