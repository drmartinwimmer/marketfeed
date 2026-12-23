#[cfg(feature = "cache")]
use crate::cache_cmd::CacheAction;
use crate::error::{CliError, CliOutcome};
use crate::paths::ResourcePaths;
use crate::raw::{CoinmarketcapAction, InvestingAction, MarketstackAction, OxrAction, XetraAction};
#[cfg(feature = "series")]
use crate::series_cmd::{SeriesAction, ValidateCommand};
use clap::{Args, Subcommand};
use marketfeed::secrets::MarketfeedSecrets;
use std::path::PathBuf;

/// Top-level command-line arguments for the unified `marketfeed` binary.
#[derive(Args, Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MarketfeedCommand {
    /// Optional path to a JSON file containing provider API credentials.
    #[arg(long, global = true)]
    secrets_file: Option<PathBuf>,

    /// Emit compact single-line JSON instead of pretty-printed JSON on `stdout`.
    #[arg(long, global = true)]
    compact: bool,

    /// Explicit path to the SQLite cache database file.
    #[cfg(feature = "cache")]
    #[arg(long, global = true)]
    cache_db: Option<PathBuf>,

    /// Explicit path to the JSON cache policy configuration file.
    #[cfg(feature = "cache")]
    #[arg(long, global = true)]
    cache_config: Option<PathBuf>,

    /// Explicit path to a declarative series JSON file or directory.
    #[cfg(feature = "series")]
    #[arg(long, global = true)]
    series_config: Option<PathBuf>,

    /// Subcommand to execute.
    #[command(subcommand)]
    subcommand: Option<TopLevelSubcommand>,
}

impl MarketfeedCommand {
    /// Executes the parsed command, printing valid JSON to `stdout` on success.
    pub(crate) fn run(self) -> Result<CliOutcome, CliError> {
        let Some(subcommand) = self.subcommand else {
            return Ok(CliOutcome::Success);
        };
        let compact = self.compact;
        let paths = ResourcePaths {
            secrets_file: self.secrets_file,
            #[cfg(feature = "cache")]
            cache_db: self.cache_db,
            #[cfg(feature = "cache")]
            cache_config: self.cache_config,
            #[cfg(feature = "series")]
            series_config: self.series_config,
        };

        let (json_output, outcome) = subcommand.run(&paths, compact)?;
        println!("{json_output}");
        Ok(outcome)
    }
}

/// Top-level subcommands exposed by `marketfeed`.
#[derive(Subcommand, Debug, Clone, PartialEq, Eq)]
pub(crate) enum TopLevelSubcommand {
    /// Query Marketstack end-of-day (EOD) market data directly.
    Marketstack {
        #[command(subcommand)]
        action: MarketstackAction,
    },
    /// Query CoinMarketCap cryptocurrency quotes directly.
    Coinmarketcap {
        #[command(subcommand)]
        action: CoinmarketcapAction,
    },
    /// Query OpenExchangeRates latest or historical currency rates directly.
    Oxr {
        #[command(subcommand)]
        action: OxrAction,
    },
    /// Parse Deutsche Börse / Xetra historical CSV files.
    Xetra {
        #[command(subcommand)]
        action: XetraAction,
    },
    /// Parse Investing.com historical CSV files.
    Investing {
        #[command(subcommand)]
        action: InvestingAction,
    },
    /// Manage the local SQLite cache (updates, read-only queries, imports, and audit).
    #[cfg(feature = "cache")]
    Cache {
        #[command(subcommand)]
        action: CacheAction,
    },
    /// Query composed time series, point prices, and sync cache from series config.
    #[cfg(feature = "series")]
    Series {
        #[command(subcommand)]
        action: SeriesAction,
    },
    /// Run pure offline data-quality validation across configured series.
    #[cfg(feature = "series")]
    Validate(ValidateCommand),
}

impl TopLevelSubcommand {
    fn run(self, paths: &ResourcePaths, compact: bool) -> Result<(String, CliOutcome), CliError> {
        match self {
            Self::Marketstack { action } => {
                let secrets = paths.load_secrets()?;
                Ok((action.run(&secrets, compact)?, CliOutcome::Success))
            }
            Self::Coinmarketcap { action } => {
                let secrets = paths.load_secrets()?;
                Ok((action.run(&secrets, compact)?, CliOutcome::Success))
            }
            Self::Oxr { action } => {
                let secrets = paths.load_secrets()?;
                Ok((action.run(&secrets, compact)?, CliOutcome::Success))
            }
            Self::Xetra { action } => {
                let _unused = MarketfeedSecrets::default();
                Ok((action.run(compact)?, CliOutcome::Success))
            }
            Self::Investing { action } => Ok((action.run(compact)?, CliOutcome::Success)),
            #[cfg(feature = "cache")]
            Self::Cache { action } => Ok((action.run(paths, compact)?, CliOutcome::Success)),
            #[cfg(feature = "series")]
            Self::Series { action } => Ok((action.run(paths, compact)?, CliOutcome::Success)),
            #[cfg(feature = "series")]
            Self::Validate(cmd) => cmd.run(paths, compact),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::{CoinmarketcapBackend, MarketstackBackend, OxrBackend};
    use chrono::{NaiveDate, Utc};
    use clap::Parser;
    use googletest::prelude::*;
    use marketfeed::coinmarketcap::{
        CoinmarketcapError, CoinmarketcapQuotesRequest, CoinmarketcapQuotesResponse,
        CoinmarketcapStatus,
    };
    use marketfeed::marketstack::{MarketstackEodEntry, MarketstackEodRequest, MarketstackError};
    use marketfeed::oxr::{
        OxrAlternativeMode, OxrError, OxrHistoricalRequest, OxrLatestRequest, OxrRates,
    };
    use marketfeed::pagination::{PageLimit, SortOrder};
    use rust_decimal::Decimal;
    use std::collections::BTreeMap;
    use std::fs;
    use tempfile::TempDir;

    #[derive(Parser, Debug)]
    struct TestCli {
        #[command(flatten)]
        cmd: MarketfeedCommand,
    }

    struct FakeMarketstackBackend {
        expected_request: MarketstackEodRequest,
        response: Vec<MarketstackEodEntry>,
    }

    impl MarketstackBackend for FakeMarketstackBackend {
        fn eod(
            &self,
            request: &MarketstackEodRequest,
        ) -> Result<Vec<MarketstackEodEntry>, MarketstackError> {
            assert_that!(request, eq(&self.expected_request));
            Ok(self.response.clone())
        }
    }

    struct FakeCoinmarketcapBackend {
        expected_request: CoinmarketcapQuotesRequest,
        response: CoinmarketcapQuotesResponse,
    }

    impl CoinmarketcapBackend for FakeCoinmarketcapBackend {
        fn quotes_latest(
            &self,
            request: &CoinmarketcapQuotesRequest,
        ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError> {
            assert_that!(request, eq(&self.expected_request));
            Ok(self.response.clone())
        }
    }

    struct FakeOxrBackend {
        expected_latest: Option<OxrLatestRequest>,
        expected_historical: Option<OxrHistoricalRequest>,
        response: OxrRates,
    }

    impl OxrBackend for FakeOxrBackend {
        fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
            assert_that!(self.expected_latest.as_ref(), some(eq(request)));
            Ok(self.response.clone())
        }

        fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
            assert_that!(self.expected_historical.as_ref(), some(eq(request)));
            Ok(self.response.clone())
        }
    }

    #[googletest::test]
    fn run_xetra_and_investing_parse_subcommands_succeed() -> Result<(), Box<dyn std::error::Error>>
    {
        let temp_dir = TempDir::new()?;
        let xetra_path = temp_dir.path().join("ENR.csv");
        fs::write(
            &xetra_path,
            concat!(
                "Xetra;DE000ENER6Y0;\"\";\"\";\"\";\"\";\"\"\n",
                "Date;Open;Close;High;Low;Volume;Volume units\n",
                "04/04/25;42.10;43.50;44.00;41.80;\"1,234,567\";\"28,500\"\n",
            ),
        )?;

        let xetra_cli = TestCli::try_parse_from([
            "marketfeed",
            "xetra",
            "parse",
            "--file",
            &xetra_path.to_string_lossy(),
        ])?;
        assert_that!(xetra_cli.cmd.run(), ok(eq(&CliOutcome::Success)));

        let investing_path = temp_dir.path().join("GOOG.csv");
        fs::write(
            &investing_path,
            concat!(
                "\"Date\",\"Price\",\"Open\",\"High\",\"Low\",\"Vol.\",\"Change %\"\n",
                "\"04/04/2025\",\"152.45\",\"151.00\",\"153.20\",\"150.10\",\"12.5K\",\"+1.25%\"\n",
            ),
        )?;

        let investing_cli = TestCli::try_parse_from([
            "marketfeed",
            "investing",
            "parse",
            "--file",
            &investing_path.to_string_lossy(),
        ])?;
        assert_that!(investing_cli.cmd.run(), ok(eq(&CliOutcome::Success)));
        Ok(())
    }

    #[googletest::test]
    fn run_raw_provider_subcommands_construct_requests_and_format_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let date_from = NaiveDate::from_ymd_opt(2025, 1, 1).ok_or("invalid date")?;
        let ms_fake = FakeMarketstackBackend {
            expected_request: MarketstackEodRequest::new(["AAPL", "MSFT"])
                .with_date_from(date_from)
                .with_sort(SortOrder::Asc)
                .with_limit(PageLimit::All),
            response: vec![MarketstackEodEntry {
                date: Utc::now(),
                open: None,
                adj_open: None,
                close: Some(Decimal::from(184)),
                adj_close: None,
                high: None,
                adj_high: None,
                low: None,
                adj_low: None,
                volume: None,
                adj_volume: None,
                split_factor: None,
                dividend: None,
                name: None,
                symbol: "AAPL".to_string(),
                exchange: "XNAS".to_string(),
                exchange_code: None,
                asset_type: None,
                price_currency: None,
            }],
        };

        let ms_cli = TestCli::try_parse_from([
            "marketfeed",
            "marketstack",
            "eod",
            "--symbols",
            "AAPL,MSFT",
            "--date-from",
            "2025-01-01",
            "--sort",
            "asc",
            "--all-pages",
        ])?;
        let Some(TopLevelSubcommand::Marketstack {
            action: MarketstackAction::Eod(ms_cmd),
        }) = ms_cli.cmd.subcommand
        else {
            return Err("expected marketstack eod".into());
        };
        assert_that!(
            ms_cmd.run_with_backend(&ms_fake, true)?,
            contains_substring("\"AAPL\"")
        );

        let cmc_fake = FakeCoinmarketcapBackend {
            expected_request: CoinmarketcapQuotesRequest::new(["BTC", "ETH"])
                .with_convert(["USD", "EUR"]),
            response: CoinmarketcapQuotesResponse {
                status: CoinmarketcapStatus {
                    timestamp: Utc::now(),
                    error_code: 0,
                    error_message: None,
                    elapsed: 5,
                    credit_count: 1,
                    notice: None,
                },
                data: BTreeMap::new(),
            },
        };
        let cmc_cli = TestCli::try_parse_from([
            "marketfeed",
            "coinmarketcap",
            "quotes",
            "--symbols",
            "BTC,ETH",
            "--convert",
            "USD,EUR",
        ])?;
        let Some(TopLevelSubcommand::Coinmarketcap {
            action: CoinmarketcapAction::Quotes(cmc_cmd),
        }) = cmc_cli.cmd.subcommand
        else {
            return Err("expected cmc quotes".into());
        };
        assert_that!(
            cmc_cmd.run_with_backend(&cmc_fake, false)?,
            contains_substring("\"credit_count\": 1")
        );

        let oxr_fake = FakeOxrBackend {
            expected_latest: Some(
                OxrLatestRequest::new()
                    .with_base("USD")
                    .with_symbols(["EUR"])
                    .with_alternative(OxrAlternativeMode::StandardOnly),
            ),
            expected_historical: None,
            response: OxrRates {
                disclaimer: "d".to_string(),
                license: "l".to_string(),
                timestamp: 1_743_724_799,
                base: "USD".to_string(),
                rates: [("EUR".to_string(), Decimal::new(91, 2))]
                    .into_iter()
                    .collect(),
            },
        };
        let oxr_cli = TestCli::try_parse_from([
            "marketfeed",
            "oxr",
            "latest",
            "--base",
            "USD",
            "--symbols",
            "EUR",
            "--standard-only",
        ])?;
        let Some(TopLevelSubcommand::Oxr {
            action: OxrAction::Latest(oxr_cmd),
        }) = oxr_cli.cmd.subcommand
        else {
            return Err("expected oxr latest".into());
        };
        assert_that!(
            oxr_cmd.run_with_backend(&oxr_fake, false)?,
            contains_substring("\"EUR\"")
        );
        Ok(())
    }
}
