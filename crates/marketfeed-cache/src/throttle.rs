use crate::clock::CacheClock;
use crate::config::{BackoffConfig, QuotaRule, QuotaWindow, RetryAfterPolicy, ThrottleConfig};
use crate::error::CacheError;
use crate::store::{ProviderFailureState, QuotaUsageEntry, SqliteStore, WindowLowerBound};
use crate::types::{GapReason, ProviderKind};
use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Utc};

/// Reason why a live upstream call was blocked by throttling or persistent backoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ThrottleBlock {
    QuotaExceeded { retry_after: Option<DateTime<Utc>> },
    BackoffActive { retry_after: DateTime<Utc> },
}

impl ThrottleBlock {
    /// Converts a throttle block into a public [`CacheError`] for strict cache policies.
    #[must_use]
    pub(crate) const fn into_error(self, provider: ProviderKind) -> CacheError {
        match self {
            Self::QuotaExceeded { retry_after } => CacheError::QuotaExceeded {
                provider,
                retry_after,
            },
            Self::BackoffActive { retry_after } => CacheError::BackoffActive {
                provider,
                retry_after,
            },
        }
    }

    /// Converts a throttle block into a [`GapReason`] for stale-fallback reporting.
    #[must_use]
    pub(crate) const fn into_gap_reason(self) -> GapReason {
        match self {
            Self::QuotaExceeded { retry_after } => GapReason::QuotaExceeded { retry_after },
            Self::BackoffActive { retry_after } => GapReason::BackoffActive { retry_after },
        }
    }
}

/// Evaluates persistent rate limits, multi-window quota budgets, quota reserves, and backoff
/// cooldowns against [`SqliteStore`].
pub(crate) struct ThrottleEvaluator;

impl ThrottleEvaluator {
    /// Verifies that `provider` is neither in backoff cooldown nor over any configured quota rule
    /// for `requested_units`, optionally performing a bounded wait via `clock` for short-window
    /// rate limits.
    pub(crate) fn acquire_or_block<C: CacheClock>(
        store: &SqliteStore,
        clock: &C,
        provider: ProviderKind,
        throttle: &ThrottleConfig,
        requested_units: u64,
    ) -> Result<Result<(), ThrottleBlock>, CacheError> {
        loop {
            let now = clock.now();
            let failure_state = store.failure_state(provider)?;
            if let Some(retry_after) = failure_state.retry_after
                && retry_after > now
            {
                return Ok(Err(ThrottleBlock::BackoffActive { retry_after }));
            }

            let mut wait_needed: Option<std::time::Duration> = None;
            let mut blocking_retry: Option<DateTime<Utc>> = None;
            let mut hard_blocked = false;

            for rule in &throttle.rules {
                let (window_start, bound) = Self::window_start(rule.window, now)?;
                let entries = store.quota_usage_since(provider, window_start, bound)?;
                let used: u64 = entries
                    .iter()
                    .fold(0_u64, |acc, item| acc.saturating_add(item.cost_units));

                if used.saturating_add(requested_units) <= rule.max_units {
                    continue;
                }

                let retry_at =
                    Self::compute_retry_after(rule, now, &entries, used, requested_units)?;
                let can_wait = rule.max_wait_seconds.and_then(|max_wait_secs| {
                    let target = retry_at?;
                    let delta = target.signed_duration_since(now);
                    let wait_std = delta.to_std().ok()?;
                    if !wait_std.is_zero()
                        && wait_std <= std::time::Duration::from_secs(max_wait_secs)
                    {
                        Some(wait_std)
                    } else {
                        None
                    }
                });

                if let Some(duration) = can_wait {
                    wait_needed = Some(wait_needed.map_or(duration, |cur| cur.max(duration)));
                } else {
                    hard_blocked = true;
                    blocking_retry = match (blocking_retry, retry_at) {
                        (Some(existing), Some(candidate)) => Some(existing.max(candidate)),
                        (None, Some(candidate)) => Some(candidate),
                        (existing, None) => existing,
                    };
                }
            }

            if hard_blocked {
                return Ok(Err(ThrottleBlock::QuotaExceeded {
                    retry_after: blocking_retry,
                }));
            }

            if let Some(duration) = wait_needed {
                clock.sleep(duration);
                continue;
            }

            return Ok(Ok(()));
        }
    }

    /// Computes the minimum remaining quota units across all configured quota rules for `provider`
    /// (returns `u64::MAX` when no quota rules are configured).
    pub(crate) fn min_remaining_units(
        store: &SqliteStore,
        provider: ProviderKind,
        throttle: &ThrottleConfig,
        now: DateTime<Utc>,
    ) -> Result<u64, CacheError> {
        let mut min_remaining = u64::MAX;
        for rule in &throttle.rules {
            let (window_start, bound) = Self::window_start(rule.window, now)?;
            let entries = store.quota_usage_since(provider, window_start, bound)?;
            let used: u64 = entries
                .iter()
                .fold(0_u64, |acc, item| acc.saturating_add(item.cost_units));
            let remaining = rule.max_units.saturating_sub(used);
            min_remaining = min_remaining.min(remaining);
        }
        Ok(min_remaining)
    }

    /// Computes the next retry timestamp after a failure at `failed_at`, incorporating previous
    /// consecutive failures and any upstream `Retry-After` hint.
    pub(crate) fn next_retry_after(
        backoff: &BackoffConfig,
        prior_state: &ProviderFailureState,
        failed_at: DateTime<Utc>,
        upstream_retry_after: Option<DateTime<Utc>>,
    ) -> Result<DateTime<Utc>, CacheError> {
        let next_failures = prior_state.consecutive_failures.saturating_add(1);
        let computed = backoff.strategy.next_retry(failed_at, next_failures)?;
        Ok(match (backoff.retry_after_policy, upstream_retry_after) {
            (RetryAfterPolicy::Honor, Some(hint)) => computed.max(hint),
            _ => computed,
        })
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
            QuotaWindow::Seconds(n) => {
                let window_len = Duration::seconds(i64::try_from(n).unwrap_or(i64::MAX));
                Ok(Self::rolling_release_time(
                    entries,
                    used,
                    requested_units,
                    rule.max_units,
                    window_len,
                ))
            }
            QuotaWindow::Minutes(n) => {
                let window_len = Duration::minutes(i64::try_from(n).unwrap_or(i64::MAX));
                Ok(Self::rolling_release_time(
                    entries,
                    used,
                    requested_units,
                    rule.max_units,
                    window_len,
                ))
            }
            QuotaWindow::Days(n) => {
                let window_len = Duration::days(i64::try_from(n).unwrap_or(i64::MAX));
                Ok(Self::rolling_release_time(
                    entries,
                    used,
                    requested_units,
                    rule.max_units,
                    window_len,
                ))
            }
        }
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
