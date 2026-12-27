use crate::error::SeriesError;
use chrono::{Days, Months, NaiveDate};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Default base currency name when omitted in declarative configuration.
const DEFAULT_BASE: &str = "USD";

/// Default relative tolerance for cross-source discrepancy checks (`0.01%`).
pub(crate) const DEFAULT_DISCREPANCY_TOLERANCE: f64 = 1e-4;

fn default_base() -> String {
    DEFAULT_BASE.to_string()
}

const fn default_true() -> bool {
    true
}

/// Relative calendar time window used for freshness and event-frequency validation rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "unit", content = "count", rename_all = "snake_case")]
pub enum TimeWindow {
    /// Calendar days.
    Days(u64),
    /// Calendar months.
    Months(u32),
    /// Calendar years.
    Years(u32),
}

impl TimeWindow {
    /// Subtracts this window from `end_date` to produce the inclusive start cutoff date.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::DateArithmeticOverflow`] if subtraction overflows or fails.
    pub fn cutoff_before(self, end_date: NaiveDate) -> Result<NaiveDate, SeriesError> {
        let maybe_date = match self {
            Self::Days(days) => end_date.checked_sub_days(Days::new(days)),
            Self::Months(months) => end_date.checked_sub_months(Months::new(months)),
            Self::Years(years) => years
                .checked_mul(12)
                .and_then(|months| end_date.checked_sub_months(Months::new(months))),
        };
        maybe_date.ok_or(SeriesError::DateArithmeticOverflow {
            reference: end_date,
        })
    }

    /// Validates that the window count is positive.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::ZeroTimeWindow`] if the window count is zero.
    pub fn validate(self) -> Result<(), SeriesError> {
        match self {
            Self::Days(0) | Self::Months(0) | Self::Years(0) => Err(SeriesError::ZeroTimeWindow),
            Self::Days(_) | Self::Months(_) | Self::Years(_) => Ok(()),
        }
    }
}

/// Inclusive calendar date range excluded from a source input.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExcludedDateRangeConfig {
    /// Inclusive start date to exclude.
    pub start: NaiveDate,
    /// Inclusive end date to exclude.
    pub end: NaiveDate,
    /// Optional human- or agent-authored rationale for the exclusion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Optional additional note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Inline declarative `(date, value)` entry for a `manual` source.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManualPointConfig {
    /// Calendar date of the manual observation.
    pub date: NaiveDate,
    /// Finite floating-point value.
    pub value: f64,
    /// Optional human- or agent-authored rationale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Optional additional note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Upstream or inline source binding for a symbol's `day` closing-price track.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "params",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum DaySourceKind {
    /// Marketstack EOD closing prices from `marketfeed-cache`.
    MarketstackEod {
        /// Upstream Marketstack ticker symbol.
        symbol: String,
        /// Optional exchange MIC filter (e.g. `"XNAS"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exchange: Option<String>,
    },
    /// CoinMarketCap quote snapshots projected to latest snapshot per UTC day.
    CoinmarketcapQuote {
        /// Upstream CoinMarketCap symbol (e.g. `"BTC"`).
        symbol: String,
        /// Target quote currency key inside `quote` map (defaults to `"USD"`).
        #[serde(default = "default_base")]
        convert: String,
        /// Optional CoinMarketCap numeric asset ID to disambiguate duplicate symbols.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asset_id: Option<u64>,
    },
    /// OpenExchangeRates snapshots expressing 1 unit of `currency` in the symbol's `base`.
    Oxr {
        /// Currency code inside `OxrRates::rates` (e.g. `"EUR"`).
        currency: String,
        /// Base currency queried from `marketfeed-cache` OXR store (defaults to `"USD"`).
        #[serde(default = "default_base")]
        oxr_base: String,
    },
    /// Imported Deutsche Börse / Xetra CSV records keyed by `source_key`.
    Xetra {
        /// Opaque cache `source_key`.
        source_key: String,
    },
    /// Imported Investing.com CSV records keyed by `source_key`.
    Investing {
        /// Opaque cache `source_key`.
        source_key: String,
    },
    /// Inline declarative points authored directly in configuration.
    Manual {
        /// Manual `(date, value)` points.
        points: Vec<ManualPointConfig>,
    },
}

/// Single configured source input for a symbol's `day` track with composition workarounds.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DaySourceInputConfig {
    /// Provider or inline source specification.
    pub source: DaySourceKind,
    /// Optional inclusive lower date bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest: Option<NaiveDate>,
    /// Optional inclusive upper date bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<NaiveDate>,
    /// Optional multiplicative finite positive scale factor (e.g. `0.01` for sub-unit quotes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// Explicit calendar dates excluded from this source before folding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_dates: Vec<NaiveDate>,
    /// Inclusive calendar date ranges excluded from this source before folding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_ranges: Vec<ExcludedDateRangeConfig>,
    /// Marks this input as already split-adjusted so it is un-adjusted via the symbol's `split`
    /// track onto the canonical unadjusted `day` baseline before folding.
    #[serde(default)]
    pub split_adjusted: bool,
    /// Optional structured rationale for workarounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Optional structured note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl DaySourceInputConfig {
    /// Returns `true` if `date` is included by `earliest`/`latest` and not excluded.
    #[must_use]
    pub fn accepts_date(&self, date: NaiveDate) -> bool {
        if let Some(earliest) = self.earliest
            && date < earliest
        {
            return false;
        }
        if let Some(latest) = self.latest
            && date > latest
        {
            return false;
        }
        if self.exclude_dates.contains(&date) {
            return false;
        }
        if self
            .exclude_ranges
            .iter()
            .any(|range| date >= range.start && date <= range.end)
        {
            return false;
        }
        true
    }
}

/// Upstream or inline source binding for sparse event tracks (`dividend` or `split`).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "params",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum EventSourceKind {
    /// Marketstack EOD dividend or split records from `marketfeed-cache`.
    MarketstackEod {
        /// Upstream Marketstack ticker symbol.
        symbol: String,
        /// Optional exchange MIC filter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exchange: Option<String>,
    },
    /// Inline declarative corporate action points authored in configuration.
    Manual {
        /// Manual `(date, value)` points.
        points: Vec<ManualPointConfig>,
    },
}

/// Single configured source input for a symbol's `dividend` or `split` track.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EventSourceInputConfig {
    /// Provider or inline source specification.
    pub source: EventSourceKind,
    /// Optional inclusive lower date bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest: Option<NaiveDate>,
    /// Optional inclusive upper date bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<NaiveDate>,
    /// Optional multiplicative finite positive scale factor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    /// Explicit calendar dates excluded from this source before folding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_dates: Vec<NaiveDate>,
    /// Inclusive calendar date ranges excluded from this source before folding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_ranges: Vec<ExcludedDateRangeConfig>,
    /// Optional structured rationale for workarounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Optional structured note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl EventSourceInputConfig {
    /// Returns `true` if `date` is included by `earliest`/`latest` and not excluded.
    #[must_use]
    pub fn accepts_date(&self, date: NaiveDate) -> bool {
        if let Some(earliest) = self.earliest
            && date < earliest
        {
            return false;
        }
        if let Some(latest) = self.latest
            && date > latest
        {
            return false;
        }
        if self.exclude_dates.contains(&date) {
            return false;
        }
        if self
            .exclude_ranges
            .iter()
            .any(|range| date >= range.start && date <= range.end)
        {
            return false;
        }
        true
    }
}

/// Bounds on the number of events permitted within a trailing calendar window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EventFrequencyRule {
    /// Trailing calendar window evaluated backwards from `now`.
    pub window: TimeWindow,
    /// Optional minimum event count expected within `window`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_events: Option<usize>,
    /// Optional maximum event count permitted within `window`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_events: Option<usize>,
}

/// Validation rules configured for a symbol's `day` track.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DayValidatorConfig {
    /// Maximum allowed age of the latest `Present` observation relative to `now`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<TimeWindow>,
    /// Maximum allowed consecutive `Gap` calendar days inside the series span.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_gap_days: Option<u32>,
    /// Maximum allowed single-day relative price move (`|p_t - p_{t-1}| / p_{t-1}`) evaluated on
    /// `SplitAdjusted` prices before flagging a cliff anomaly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_daily_change_ratio: Option<f64>,
    /// Relative tolerance for cross-source discrepancies among overlapping or validation sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discrepancy_tolerance: Option<f64>,
    /// Whether to validate provider `price_currency` metadata against the symbol's `base`.
    #[serde(default = "default_true")]
    pub check_currency: bool,
    /// Secondary reference sources compared against the composed `day` track during validation
    /// without contributing points to the track.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validate_sources: Vec<DaySourceInputConfig>,
}

impl Default for DayValidatorConfig {
    fn default() -> Self {
        Self {
            max_age: None,
            max_gap_days: None,
            max_daily_change_ratio: None,
            discrepancy_tolerance: None,
            check_currency: true,
            validate_sources: Vec::new(),
        }
    }
}

/// Validation rules configured for a symbol's `dividend` or `split` track.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EventValidatorConfig {
    /// Maximum allowed age of the latest event relative to `now`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<TimeWindow>,
    /// Relative tolerance for cross-source discrepancies among overlapping or validation sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discrepancy_tolerance: Option<f64>,
    /// Optional minimum/maximum event frequency bounds within a trailing window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<EventFrequencyRule>,
    /// Secondary reference sources compared against the composed event track during validation
    /// without contributing points to the track.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validate_sources: Vec<EventSourceInputConfig>,
}

/// Declarative configuration for a symbol's `day` closing-price track.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DayTrackConfig {
    /// Priority-ordered contributing sources (first source with a point on a date wins).
    #[serde(default)]
    pub sources: Vec<DaySourceInputConfig>,
    /// Per-track validation rules.
    #[serde(default)]
    pub validator: DayValidatorConfig,
}

/// Declarative configuration for a symbol's `dividend` or `split` event track.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EventTrackConfig {
    /// Priority-ordered contributing sources (first source with a point on a date wins).
    #[serde(default)]
    pub sources: Vec<EventSourceInputConfig>,
    /// Per-track validation rules.
    #[serde(default)]
    pub validator: EventValidatorConfig,
}

/// Declarative specification for a single configured symbol (equity, ETF, crypto, or currency).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SymbolConfig {
    /// Unique canonical symbol identifier (e.g. `"AAPL"`, `"EUR"`, `"USD"`).
    pub symbol: String,
    /// Denomination base symbol (defaults to `"USD"`; set equal to `symbol` for a root currency).
    #[serde(default = "default_base")]
    pub base: String,
    /// Optional human-friendly display label (also usable as a lookup alias).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    /// Optional additional lookup aliases resolving to `symbol`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Optional `day` closing-price track configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<DayTrackConfig>,
    /// Optional `dividend` event track configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dividend: Option<EventTrackConfig>,
    /// Optional `split` event track configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<EventTrackConfig>,
    /// Optional human- or agent-authored note about this symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Top-level declarative JSON configuration for `marketfeed-series`.
#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SeriesConfig {
    /// Configured symbols and their track/source definitions.
    #[serde(default)]
    pub symbols: Vec<SymbolConfig>,
}

impl SeriesConfig {
    /// Standard root file name when loading from a configuration directory (`"series.json"`).
    pub const FILE_NAME: &'static str = "series.json";
    /// Standard fragment subdirectory name inside a configuration directory (`"series"`).
    pub const FRAGMENTS_DIR: &'static str = "series";

    /// Returns the default OS configuration directory (`<config_dir>/marketfeed`).
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::DefaultDirUnavailable`] if the user configuration directory cannot
    /// be determined.
    pub fn default_config_dir() -> Result<PathBuf, SeriesError> {
        let dirs =
            ProjectDirs::from("", "", "marketfeed").ok_or(SeriesError::DefaultDirUnavailable)?;
        Ok(dirs.config_dir().to_path_buf())
    }

    /// Loads and merges declarative series configuration from the default OS configuration
    /// directory (`<config_dir>/marketfeed/series.json` and
    /// `<config_dir>/marketfeed/series/*.json`), returning an empty [`SeriesConfig`] if neither
    /// exists.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::DefaultDirUnavailable`] if the user configuration directory cannot
    /// be determined, or [`SeriesError::Io`] / [`SeriesError::Json`] if an existing file cannot be
    /// read or parsed.
    pub fn from_default_path() -> Result<Self, SeriesError> {
        let config_dir = Self::default_config_dir()?;
        Self::from_config_dir(&config_dir)
    }

    /// Loads a [`SeriesConfig`] from a single JSON file path.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::Io`] or [`SeriesError::Json`] if reading or parsing fails.
    pub fn from_file(path: &Path) -> Result<Self, SeriesError> {
        let content = fs::read_to_string(path).map_err(|source| SeriesError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        serde_json::from_str(&content).map_err(|source| SeriesError::Json {
            path: path.to_path_buf(),
            source,
        })
    }

    /// Loads and merges declarative JSON files from `path`.
    ///
    /// - If `path` is a file, loads that single JSON file.
    /// - If `path` is a directory, deterministically merges all `*.json` files directly inside
    ///   `path` in lexicographical order, followed by any `*.json` files inside `<path>/series/`
    ///   if present.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::Io`] or [`SeriesError::Json`] on missing/unreadable/malformed files.
    pub fn from_path(path: &Path) -> Result<Self, SeriesError> {
        if path.is_file() {
            return Self::from_file(path);
        }
        if !path.is_dir() {
            return Err(SeriesError::Io {
                path: path.to_path_buf(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "series config path does not exist",
                ),
            });
        }

        let mut files = Self::collect_sorted_json_files(path)?;
        let nested = path.join(Self::FRAGMENTS_DIR);
        if nested.is_dir() {
            files.extend(Self::collect_sorted_json_files(&nested)?);
        }

        let mut configs = Vec::with_capacity(files.len());
        for file in files {
            configs.push(Self::from_file(&file)?);
        }
        Ok(Self::merge(configs))
    }

    /// Loads and merges `<config_dir>/series.json` (if present) and `<config_dir>/series/*.json`
    /// (if present) in deterministic sorted order.
    ///
    /// Returns an empty [`SeriesConfig`] if neither exists.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::Io`] or [`SeriesError::Json`] if an existing file cannot be read or
    /// parsed.
    pub fn from_config_dir(config_dir: &Path) -> Result<Self, SeriesError> {
        let mut configs = Vec::new();
        let main_file = config_dir.join(Self::FILE_NAME);
        if main_file.is_file() {
            configs.push(Self::from_file(&main_file)?);
        }
        let fragments_dir = config_dir.join(Self::FRAGMENTS_DIR);
        if fragments_dir.is_dir() {
            for file in Self::collect_sorted_json_files(&fragments_dir)? {
                configs.push(Self::from_file(&file)?);
            }
        }
        Ok(Self::merge(configs))
    }

    /// Merges multiple [`SeriesConfig`] fragments in order.
    #[must_use]
    pub fn merge(configs: Vec<Self>) -> Self {
        let mut symbols = Vec::new();
        for cfg in configs {
            symbols.extend(cfg.symbols);
        }
        Self { symbols }
    }

    fn collect_sorted_json_files(dir: &Path) -> Result<Vec<PathBuf>, SeriesError> {
        let entries = fs::read_dir(dir).map_err(|source| SeriesError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let mut files = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|source| SeriesError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|ext| ext == "json") {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use tempfile::TempDir;

    fn d(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid date".into())
    }

    #[googletest::test]
    fn deserialize_series_config_preserves_workarounds_and_notes()
    -> Result<(), Box<dyn std::error::Error>> {
        let json = r#"{
            "symbols": [
                {
                    "symbol": "GBP_EQ",
                    "base": "GBP",
                    "aliases": ["GBPEQ"],
                    "day": {
                        "sources": [
                            {
                                "source": {
                                    "kind": "manual",
                                    "params": {
                                        "points": [
                                            { "date": "2024-05-01", "value": 1.25 }
                                        ]
                                    }
                                },
                                "reason": "manual fix for excluded spike"
                            },
                            {
                                "source": {
                                    "kind": "marketstack_eod",
                                    "params": {
                                        "symbol": "VOD.XLON",
                                        "exchange": "XLON"
                                    }
                                },
                                "earliest": "2020-01-01",
                                "scale": 0.01,
                                "exclude_dates": ["2024-05-01"],
                                "exclude_ranges": [
                                    {
                                        "start": "2024-06-01",
                                        "end": "2024-06-03",
                                        "reason": "corrupt upstream spike"
                                    }
                                ],
                                "reason": "normalize pence to GBP"
                            },
                            {
                                "source": {
                                    "kind": "investing",
                                    "params": {
                                        "source_key": "vod_hist"
                                    }
                                },
                                "split_adjusted": true,
                                "note": "historical backfill"
                            }
                        ],
                        "validator": {
                            "max_age": { "unit": "days", "count": 7 },
                            "max_gap_days": 5,
                            "max_daily_change_ratio": 0.4,
                            "validate_sources": [
                                {
                                    "source": {
                                        "kind": "investing",
                                        "params": { "source_key": "vod_check" }
                                    }
                                }
                            ]
                        }
                    }
                }
            ]
        }"#;

        let parsed: SeriesConfig = serde_json::from_str(json)?;
        assert_that!(parsed.symbols.len(), eq(1));
        let sym = parsed.symbols.first().ok_or("missing symbol")?;
        assert_that!(&sym.symbol, eq("GBP_EQ"));
        let day = sym.day.as_ref().ok_or("missing day track")?;
        let ms_src = day.sources.get(1).ok_or("missing marketstack source")?;
        assert_that!(ms_src.reason.as_deref(), some(eq("normalize pence to GBP")));
        assert_that!(ms_src.accepts_date(d(2019, 12, 31)?), eq(false));
        assert_that!(ms_src.accepts_date(d(2024, 5, 1)?), eq(false));
        assert_that!(ms_src.accepts_date(d(2024, 6, 2)?), eq(false));
        assert_that!(ms_src.accepts_date(d(2024, 6, 4)?), eq(true));
        assert_that!(day.validator.validate_sources.len(), eq(1));

        let roundtrip: SeriesConfig = serde_json::from_str(&serde_json::to_string(&parsed)?)?;
        assert_that!(&roundtrip, eq(&parsed));
        Ok(())
    }

    #[googletest::test]
    fn load_from_config_dir_merges_main_file_and_sorted_fragments()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        fs::write(
            dir.path().join("series.json"),
            r#"{"symbols": [{"symbol": "USD", "base": "USD"}]}"#,
        )?;
        let frag_dir = dir.path().join("series");
        fs::create_dir_all(&frag_dir)?;
        fs::write(
            frag_dir.join("02_b.json"),
            r#"{"symbols": [{"symbol": "BBB", "base": "USD"}]}"#,
        )?;
        fs::write(
            frag_dir.join("01_a.json"),
            r#"{"symbols": [{"symbol": "AAA", "base": "USD"}]}"#,
        )?;

        let loaded = SeriesConfig::from_config_dir(dir.path())?;
        let names: Vec<&str> = loaded.symbols.iter().map(|s| s.symbol.as_str()).collect();
        assert_that!(&names, eq(&vec!["USD", "AAA", "BBB"]));
        Ok(())
    }

    #[googletest::test]
    fn reject_unknown_json_fields_in_series_config() {
        let bad = r#"{"symbols": [{"symbol": "AAPL", "unknown_field": 1}]}"#;
        let res: Result<SeriesConfig, _> = serde_json::from_str(bad);
        assert_that!(res, err(anything()));
    }
}
