use crate::error::CacheError;
use crate::model::FreshnessStatus;
use api_manifest::ConfigFile;
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use cron::Schedule;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Declarative freshness or retry schedule rule supporting duration TTLs or timezone-aware cron
/// cutoffs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleRule {
    /// Becomes stale or eligible for retry once `seconds` have elapsed since the reference time.
    MaxAgeSeconds {
        /// Duration in seconds.
        seconds: u64,
    },
    /// Becomes stale or eligible for retry once the next cron tick after the reference time
    /// (evaluated in `timezone`) is at or before `now`.
    Cron {
        /// Cron expression accepted by the `cron` crate (6- or 7-field, or `@daily`, etc.).
        expression: String,
        /// IANA timezone used to evaluate the cron expression (e.g., `"America/New_York"`).
        timezone: Tz,
    },
}

impl ScheduleRule {
    /// Constructs a duration-based [`ScheduleRule`].
    #[must_use]
    pub const fn max_age_seconds(seconds: u64) -> Self {
        Self::MaxAgeSeconds { seconds }
    }

    /// Constructs and validates a timezone-aware cron [`ScheduleRule`].
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if `expression` is not a valid cron schedule.
    pub fn cron(expression: impl Into<String>, timezone: Tz) -> Result<Self, CacheError> {
        let rule = Self::Cron {
            expression: expression.into(),
            timezone,
        };
        rule.validate()?;
        Ok(rule)
    }

    /// Validates that the rule can be evaluated cleanly.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if a cron expression fails to parse or a duration
    /// overflows `i64`.
    pub fn validate(&self) -> Result<(), CacheError> {
        match self {
            Self::MaxAgeSeconds { seconds } => {
                i64::try_from(*seconds).map_err(|err| CacheError::InvalidConfig {
                    message: format!("max_age_seconds {seconds} exceeds supported range: {err}"),
                })?;
                Ok(())
            }
            Self::Cron { expression, .. } => {
                Schedule::from_str(expression).map_err(|err| CacheError::InvalidConfig {
                    message: format!("invalid cron expression `{expression}`: {err}"),
                })?;
                Ok(())
            }
        }
    }

    /// Computes the next UTC timestamp after `reference` when the schedule triggers.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if the rule is invalid.
    pub fn next_trigger(
        &self,
        reference: DateTime<Utc>,
    ) -> Result<Option<DateTime<Utc>>, CacheError> {
        match self {
            Self::MaxAgeSeconds { seconds } => {
                let secs = i64::try_from(*seconds).map_err(|err| CacheError::InvalidConfig {
                    message: format!("max_age_seconds {seconds} exceeds supported range: {err}"),
                })?;
                Ok(reference.checked_add_signed(Duration::seconds(secs)))
            }
            Self::Cron {
                expression,
                timezone,
            } => {
                let schedule =
                    Schedule::from_str(expression).map_err(|err| CacheError::InvalidConfig {
                        message: format!("invalid cron expression `{expression}`: {err}"),
                    })?;
                let local_ref = reference.with_timezone(timezone);
                Ok(schedule
                    .after(&local_ref)
                    .next()
                    .map(|dt| dt.with_timezone(&Utc)))
            }
        }
    }

    /// Evaluates whether a resource last updated at `last_fetched` is fresh or stale at `now`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if the schedule cannot be parsed.
    pub fn evaluate_freshness(
        &self,
        last_fetched: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<FreshnessStatus, CacheError> {
        match self.next_trigger(last_fetched)? {
            Some(cutoff) if cutoff <= now => Ok(FreshnessStatus::Stale {
                stale_since: cutoff,
            }),
            _ => Ok(FreshnessStatus::Fresh),
        }
    }
}

/// Time window over which a quota rule is enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "unit", content = "count", rename_all = "snake_case")]
pub enum QuotaWindow {
    /// Rolling window of `N` seconds.
    Seconds(u64),
    /// Rolling window of `N` minutes.
    Minutes(u64),
    /// Rolling window of `N` days.
    Days(u64),
    /// Current UTC calendar month starting at the 1st of the month at `00:00:00Z`.
    CalendarMonth,
}

impl QuotaWindow {
    /// Validates that rolling window counts are non-zero and fit in signed durations.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if a rolling window is zero or overflows.
    pub fn validate(self) -> Result<(), CacheError> {
        match self {
            Self::Seconds(n) | Self::Minutes(n) | Self::Days(n) => {
                if n == 0 {
                    return Err(CacheError::InvalidConfig {
                        message: "quota window count must be greater than zero".to_string(),
                    });
                }
                i64::try_from(n).map_err(|err| CacheError::InvalidConfig {
                    message: format!("quota window count {n} exceeds supported range: {err}"),
                })?;
                Ok(())
            }
            Self::CalendarMonth => Ok(()),
        }
    }
}

/// Single rate-limit or quota-budget rule enforced per provider.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct QuotaRule {
    /// Maximum provider cost units allowed within `window`.
    pub max_units: u64,
    /// Rolling or calendar window over which `max_units` applies.
    pub window: QuotaWindow,
}

impl QuotaRule {
    /// Validates that `max_units > 0` and `window` is valid.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] on invalid rule parameters.
    pub fn validate(&self) -> Result<(), CacheError> {
        if self.max_units == 0 {
            return Err(CacheError::InvalidConfig {
                message: "quota rule max_units must be greater than zero".to_string(),
            });
        }
        self.window.validate()
    }
}

/// Collection of rate-limit and quota-budget rules for a single provider.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct ThrottleConfig {
    /// All active rules; every rule must have capacity before a live upstream request proceeds.
    #[serde(default)]
    pub rules: Vec<QuotaRule>,
}

impl ThrottleConfig {
    /// Validates all configured quota rules.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if any rule is invalid.
    pub fn validate(&self) -> Result<(), CacheError> {
        for rule in &self.rules {
            rule.validate()?;
        }
        Ok(())
    }
}

/// Retry delay calculation strategy after consecutive upstream failures.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackoffStrategy {
    /// Fixed cooldown duration after every failure.
    FixedSeconds {
        /// Cooldown duration in seconds.
        seconds: u64,
    },
    /// Exponential backoff (`initial_seconds * 2^(failures - 1)` capped at `max_seconds`).
    Exponential {
        /// Cooldown after the first failure, in seconds.
        initial_seconds: u64,
        /// Upper bound on cooldown duration, in seconds.
        max_seconds: u64,
    },
    /// Timezone-aware cron schedule defining discrete retry windows.
    Cron {
        /// Cron expression for retry eligibility.
        expression: String,
        /// IANA timezone for evaluating `expression`.
        timezone: Tz,
    },
}

impl Default for BackoffStrategy {
    fn default() -> Self {
        Self::Exponential {
            initial_seconds: 60,
            max_seconds: 3_600,
        }
    }
}

impl BackoffStrategy {
    /// Validates the strategy parameters.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if durations are invalid or cron parsing fails.
    pub fn validate(&self) -> Result<(), CacheError> {
        match self {
            Self::FixedSeconds { seconds } => {
                i64::try_from(*seconds).map_err(|err| CacheError::InvalidConfig {
                    message: format!(
                        "fixed backoff seconds {seconds} exceeds supported range: {err}"
                    ),
                })?;
                Ok(())
            }
            Self::Exponential {
                initial_seconds,
                max_seconds,
            } => {
                if *initial_seconds == 0 || *max_seconds < *initial_seconds {
                    return Err(CacheError::InvalidConfig {
                        message: "exponential backoff requires 0 < initial_seconds <= max_seconds"
                            .to_string(),
                    });
                }
                i64::try_from(*max_seconds).map_err(|err| CacheError::InvalidConfig {
                    message: format!("exponential max_seconds {max_seconds} exceeds range: {err}"),
                })?;
                Ok(())
            }
            Self::Cron { expression, .. } => {
                Schedule::from_str(expression).map_err(|err| CacheError::InvalidConfig {
                    message: format!("invalid backoff cron expression `{expression}`: {err}"),
                })?;
                Ok(())
            }
        }
    }

    /// Computes the next retry timestamp given a failure at `failed_at` and `consecutive_failures`
    /// (`>= 1`).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if the strategy is invalid.
    pub fn next_retry(
        &self,
        failed_at: DateTime<Utc>,
        consecutive_failures: u32,
    ) -> Result<DateTime<Utc>, CacheError> {
        match self {
            Self::FixedSeconds { seconds } => {
                let secs = i64::try_from(*seconds).map_err(|err| CacheError::InvalidConfig {
                    message: format!(
                        "fixed backoff seconds {seconds} exceeds supported range: {err}"
                    ),
                })?;
                Ok(failed_at + Duration::seconds(secs))
            }
            Self::Exponential {
                initial_seconds,
                max_seconds,
            } => {
                let shift = consecutive_failures.saturating_sub(1).min(62);
                let factor = 1_u64.checked_shl(shift).unwrap_or(u64::MAX);
                let delay = initial_seconds.saturating_mul(factor).min(*max_seconds);
                let secs = i64::try_from(delay).map_err(|err| CacheError::InvalidConfig {
                    message: format!("exponential backoff {delay} exceeds supported range: {err}"),
                })?;
                Ok(failed_at + Duration::seconds(secs))
            }
            Self::Cron {
                expression,
                timezone,
            } => {
                let rule = ScheduleRule::Cron {
                    expression: expression.clone(),
                    timezone: *timezone,
                };
                rule.next_trigger(failed_at)?
                    .ok_or_else(|| CacheError::InvalidConfig {
                        message: format!(
                            "backoff cron expression `{expression}` has no future trigger"
                        ),
                    })
            }
        }
    }
}

/// Caching, freshness, throttling, and backoff configuration for Marketstack.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct MarketstackCacheConfig {
    /// Freshness rule governing recent tail updates.
    pub tail_freshness: ScheduleRule,
    /// Number of recent calendar days considered part of the mutable tail.
    pub recent_tail_days: u16,
    /// Optional freshness schedule governing full-history reloads (`None` reloads only on `Force` or when never reloaded).
    #[serde(default)]
    pub history_refresh_schedule: Option<ScheduleRule>,
    /// Minimum remaining quota units required before launching a low-priority full-history reload.
    #[serde(default)]
    pub history_min_remaining_quota: u64,
    /// Rate-limit and quota rules.
    #[serde(default)]
    pub throttle: ThrottleConfig,
    /// Failure retry backoff strategy.
    #[serde(default)]
    pub backoff: BackoffStrategy,
}

impl Default for MarketstackCacheConfig {
    fn default() -> Self {
        Self {
            tail_freshness: ScheduleRule::max_age_seconds(86_400),
            recent_tail_days: 7,
            history_refresh_schedule: None,
            history_min_remaining_quota: 0,
            throttle: ThrottleConfig::default(),
            backoff: BackoffStrategy::default(),
        }
    }
}

impl MarketstackCacheConfig {
    /// Validates all Marketstack cache settings.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] on invalid schedules or throttle rules.
    pub fn validate(&self) -> Result<(), CacheError> {
        self.tail_freshness.validate()?;
        if let Some(schedule) = &self.history_refresh_schedule {
            schedule.validate()?;
        }
        self.throttle.validate()?;
        self.backoff.validate()
    }
}

/// Caching, freshness, throttling, and backoff configuration for CoinMarketCap.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CoinmarketcapCacheConfig {
    /// Freshness rule governing the latest stored snapshot.
    pub freshness: ScheduleRule,
    /// Rate-limit and quota rules (metered by `status.credit_count`).
    #[serde(default)]
    pub throttle: ThrottleConfig,
    /// Failure retry backoff strategy.
    #[serde(default)]
    pub backoff: BackoffStrategy,
}

impl Default for CoinmarketcapCacheConfig {
    fn default() -> Self {
        Self {
            freshness: ScheduleRule::max_age_seconds(3_600),
            throttle: ThrottleConfig::default(),
            backoff: BackoffStrategy::default(),
        }
    }
}

impl CoinmarketcapCacheConfig {
    /// Validates all CoinMarketCap cache settings.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] on invalid schedules or throttle rules.
    pub fn validate(&self) -> Result<(), CacheError> {
        self.freshness.validate()?;
        self.throttle.validate()?;
        self.backoff.validate()
    }
}

/// Caching, freshness, throttling, and backoff configuration for OpenExchangeRates.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct OxrCacheConfig {
    /// Freshness rule governing `/api/latest.json` snapshots.
    pub latest_freshness: ScheduleRule,
    /// Rate-limit and quota rules.
    #[serde(default)]
    pub throttle: ThrottleConfig,
    /// Failure retry backoff strategy.
    #[serde(default)]
    pub backoff: BackoffStrategy,
}

impl Default for OxrCacheConfig {
    fn default() -> Self {
        Self {
            latest_freshness: ScheduleRule::max_age_seconds(3_600),
            throttle: ThrottleConfig::default(),
            backoff: BackoffStrategy::default(),
        }
    }
}

impl OxrCacheConfig {
    /// Validates all OpenExchangeRates cache settings.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] on invalid schedules or throttle rules.
    pub fn validate(&self) -> Result<(), CacheError> {
        self.latest_freshness.validate()?;
        self.throttle.validate()?;
        self.backoff.validate()
    }
}

/// SQLite connection tuning options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub struct SqliteStorageConfig {
    /// SQLite busy timeout in milliseconds for safe concurrent multi-process access.
    pub busy_timeout_ms: u64,
}

impl Default for SqliteStorageConfig {
    fn default() -> Self {
        Self {
            busy_timeout_ms: 5_000,
        }
    }
}

/// Top-level declarative configuration for `marketfeed-cache`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize, ConfigFile)]
#[config_file("cache.json")]
pub struct CacheConfig {
    /// SQLite storage tuning.
    #[serde(default)]
    pub storage: SqliteStorageConfig,
    /// Marketstack caching and throttling rules.
    #[serde(default)]
    pub marketstack: MarketstackCacheConfig,
    /// CoinMarketCap caching and throttling rules.
    #[serde(default)]
    pub coinmarketcap: CoinmarketcapCacheConfig,
    /// OpenExchangeRates caching and throttling rules.
    #[serde(default)]
    pub oxr: OxrCacheConfig,
}

impl CacheConfig {
    /// Standard cache policy configuration file name (`"cache.json"`).
    pub const FILE_NAME: &'static str = "cache.json";

    /// Returns the default OS configuration file path (`<config_dir>/marketfeed/cache.json`).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::DefaultDirUnavailable`] if the user configuration directory cannot be
    /// determined.
    pub fn default_path() -> Result<PathBuf, CacheError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(CacheError::DefaultDirUnavailable)?;
        Ok(dirs.config_dir().join(Self::FILE_NAME))
    }

    /// Loads and validates [`CacheConfig`] from the default OS configuration path
    /// (`<config_dir>/marketfeed/cache.json`), returning [`Self::default()`] if the file does not
    /// exist.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::DefaultDirUnavailable`] if the configuration directory cannot be
    /// determined, or [`CacheError::Io`], [`CacheError::Json`], or [`CacheError::InvalidConfig`]
    /// if an existing default file cannot be read, parsed, or validated.
    pub fn from_default_path() -> Result<Self, CacheError> {
        let path = Self::default_path()?;
        Self::from_optional_path(&path)
    }

    /// Loads and validates a [`CacheConfig`] from an explicit JSON file path.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::Io`], [`CacheError::Json`], or [`CacheError::InvalidConfig`].
    pub fn from_path(path: &Path) -> Result<Self, CacheError> {
        let content = fs::read_to_string(path).map_err(|source| CacheError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let config: Self = serde_json::from_str(&content)?;
        config.validate()?;
        Ok(config)
    }

    fn from_optional_path(path: &Path) -> Result<Self, CacheError> {
        if path.is_file() {
            Self::from_path(path)
        } else {
            Ok(Self::default())
        }
    }

    /// Validates every nested schedule, throttle, and backoff policy.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError::InvalidConfig`] if any rule is malformed.
    pub fn validate(&self) -> Result<(), CacheError> {
        self.marketstack.validate()?;
        self.coinmarketcap.validate()?;
        self.oxr.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use chrono_tz::America::New_York;
    use googletest::prelude::*;
    use tempfile::TempDir;

    #[googletest::test]
    fn evaluate_cron_schedule_respects_exchange_timezone_cutoff()
    -> Result<(), Box<dyn std::error::Error>> {
        let rule = ScheduleRule::cron("0 0 18 * * MON-FRI *", New_York)?;
        let fetched = Utc
            .with_ymd_and_hms(2025, 4, 7, 15, 0, 0)
            .single()
            .ok_or("ts")?;
        let before_close = Utc
            .with_ymd_and_hms(2025, 4, 7, 21, 59, 0)
            .single()
            .ok_or("ts")?;
        let after_close = Utc
            .with_ymd_and_hms(2025, 4, 7, 22, 1, 0)
            .single()
            .ok_or("ts")?;

        assert_that!(
            rule.evaluate_freshness(fetched, before_close)?,
            eq(FreshnessStatus::Fresh)
        );
        assert_that!(
            rule.evaluate_freshness(fetched, after_close)?,
            pat!(FreshnessStatus::Stale { .. })
        );
        Ok(())
    }

    #[googletest::test]
    fn compute_exponential_backoff_doubles_and_caps() -> Result<(), Box<dyn std::error::Error>> {
        let strat = BackoffStrategy::Exponential {
            initial_seconds: 60,
            max_seconds: 180,
        };
        let t0 = Utc
            .with_ymd_and_hms(2025, 4, 7, 12, 0, 0)
            .single()
            .ok_or("ts")?;
        assert_that!(strat.next_retry(t0, 1)?, eq(t0 + Duration::seconds(60)));
        assert_that!(strat.next_retry(t0, 2)?, eq(t0 + Duration::seconds(120)));
        assert_that!(strat.next_retry(t0, 3)?, eq(t0 + Duration::seconds(180)));
        assert_that!(strat.next_retry(t0, 10)?, eq(t0 + Duration::seconds(180)));
        Ok(())
    }

    #[googletest::test]
    fn validate_config_rejects_invalid_cron_and_zero_quota()
    -> Result<(), Box<dyn std::error::Error>> {
        assert_that!(
            ScheduleRule::cron("not a cron", New_York),
            err(pat!(CacheError::InvalidConfig { .. }))
        );
        let bad_rule = QuotaRule {
            max_units: 0,
            window: QuotaWindow::CalendarMonth,
        };
        assert_that!(
            bad_rule.validate(),
            err(pat!(CacheError::InvalidConfig { .. }))
        );
        let zero_window = QuotaRule {
            max_units: 10,
            window: QuotaWindow::Seconds(0),
        };
        assert_that!(
            zero_window.validate(),
            err(pat!(CacheError::InvalidConfig { .. }))
        );
        Ok(())
    }

    #[googletest::test]
    fn load_config_from_path_roundtrips_json() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join("cache.json");
        let cfg = CacheConfig::default();
        fs::write(&path, serde_json::to_string_pretty(&cfg)?)?;
        let loaded = CacheConfig::from_path(&path)?;
        assert_that!(&loaded, eq(&cfg));
        Ok(())
    }

    #[googletest::test]
    fn load_optional_config_defaults_when_missing_and_fails_when_malformed()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let missing = dir.path().join(CacheConfig::FILE_NAME);
        assert_that!(
            &CacheConfig::from_optional_path(&missing)?,
            eq(&CacheConfig::default())
        );

        fs::write(&missing, "{ invalid json")?;
        assert_that!(
            CacheConfig::from_optional_path(&missing),
            err(pat!(CacheError::Json(_)))
        );
        Ok(())
    }
}
