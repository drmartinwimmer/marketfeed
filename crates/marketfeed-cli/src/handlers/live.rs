use crate::command::live::{CoinmarketcapLiveArgs, LiveCommand, MarketstackLiveArgs, OxrLiveArgs};
use crate::error::CliError;
use crate::output::encode_json;
use marketfeed::coinmarketcap::{
    CoinmarketcapClient, CoinmarketcapError, CoinmarketcapQuotesRequest,
    CoinmarketcapQuotesResponse,
};
use marketfeed::marketstack::{
    MarketstackClient, MarketstackEodEntry, MarketstackEodRequest, MarketstackError,
};
use marketfeed::oxr::{
    OxrAlternativeMode, OxrClient, OxrError, OxrHistoricalRequest, OxrLatestRequest, OxrRates,
};
use marketfeed::pagination::{PageLimit, SortOrder};
use marketfeed::secrets::MarketfeedSecrets;

pub(crate) trait MarketstackBackend {
    fn eod(
        &self,
        request: &MarketstackEodRequest,
    ) -> Result<Vec<MarketstackEodEntry>, MarketstackError>;
}

impl MarketstackBackend for MarketstackClient {
    fn eod(
        &self,
        request: &MarketstackEodRequest,
    ) -> Result<Vec<MarketstackEodEntry>, MarketstackError> {
        Self::eod(self, request)
    }
}

pub(crate) trait CoinmarketcapBackend {
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError>;
}

impl CoinmarketcapBackend for CoinmarketcapClient {
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError> {
        Self::quotes_latest(self, request)
    }
}

pub(crate) trait OxrBackend {
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError>;
    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError>;
}

impl OxrBackend for OxrClient {
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
        Self::latest(self, request)
    }

    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
        Self::historical(self, request)
    }
}

pub(crate) fn run(
    provider: LiveCommand,
    secrets: &MarketfeedSecrets,
    compact: bool,
) -> Result<String, CliError> {
    match provider {
        LiveCommand::Marketstack(args) => args.run(secrets, compact),
        LiveCommand::Coinmarketcap(args) => args.run(secrets, compact),
        LiveCommand::Oxr(args) => args.run(secrets, compact),
    }
}

pub(crate) fn run_marketstack(
    args: MarketstackLiveArgs,
    secrets: &MarketfeedSecrets,
    compact: bool,
) -> Result<String, CliError> {
    let key = secrets
        .marketstack_access_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or(MarketstackError::MissingAccessKey)?;
    let mut client = MarketstackClient::new(key)?;
    if let Some(ceiling) = args.all_pages_ceiling {
        client = client.with_all_pages_ceiling(ceiling);
    }
    run_marketstack_with_backend(args, &client, compact)
}

pub(crate) fn run_marketstack_with_backend(
    args: MarketstackLiveArgs,
    backend: &impl MarketstackBackend,
    compact: bool,
) -> Result<String, CliError> {
    let mut request = MarketstackEodRequest::new(args.symbols);
    if args.all_pages {
        request = request.with_limit(PageLimit::All);
    } else if let Some(pages) = args.limit_pages {
        request = request.with_limit(PageLimit::Pages(pages));
    } else if let Some(items) = args.limit_items {
        request = request.with_limit(PageLimit::Items(items));
    }
    if let Some(sort) = args.sort {
        request = request.with_sort(SortOrder::from(sort));
    }
    if let Some(from) = args.from {
        request = request.with_date_from(from);
    }
    if let Some(to) = args.to {
        request = request.with_date_to(to);
    }
    if let Some(exchange) = args.exchange {
        request = request.with_exchange(exchange);
    }

    let entries = backend.eod(&request)?;
    encode_json(&entries, compact)
}

pub(crate) fn run_coinmarketcap(
    args: CoinmarketcapLiveArgs,
    secrets: &MarketfeedSecrets,
    compact: bool,
) -> Result<String, CliError> {
    let key = secrets
        .coinmarketcap_api_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or(CoinmarketcapError::MissingApiKey)?;
    let client = CoinmarketcapClient::new(key)?;
    run_coinmarketcap_with_backend(args, &client, compact)
}

pub(crate) fn run_coinmarketcap_with_backend(
    args: CoinmarketcapLiveArgs,
    backend: &impl CoinmarketcapBackend,
    compact: bool,
) -> Result<String, CliError> {
    let mut request = CoinmarketcapQuotesRequest::new(args.symbols);
    if !args.convert.is_empty() {
        request = request.with_convert(args.convert);
    }

    let response = backend.quotes_latest(&request)?;
    encode_json(&response, compact)
}

pub(crate) fn run_oxr(
    args: OxrLiveArgs,
    secrets: &MarketfeedSecrets,
    compact: bool,
) -> Result<String, CliError> {
    let app_id = secrets
        .oxr_app_id
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or(OxrError::MissingAppId)?;
    let client = OxrClient::new(app_id)?;
    run_oxr_with_backend(args, &client, compact)
}

pub(crate) fn run_oxr_with_backend(
    args: OxrLiveArgs,
    backend: &impl OxrBackend,
    compact: bool,
) -> Result<String, CliError> {
    let alternative = if args.standard_only {
        OxrAlternativeMode::StandardOnly
    } else {
        OxrAlternativeMode::IncludeAlternative
    };

    let rates = if let Some(start) = args.from {
        let end = args.to.unwrap_or(start);
        if end < start {
            return Err(CliError::InvalidDateRange { start, end });
        }
        let span_days = u64::try_from(end.signed_duration_since(start).num_days())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        if span_days > u64::from(args.max_days.get()) {
            return Err(CliError::OxrLiveMaxDaysExceeded {
                requested: span_days,
                max_days: args.max_days,
            });
        }

        let mut results = Vec::with_capacity(usize::try_from(span_days).unwrap_or(0));
        let mut day = start;
        while day <= end {
            let mut request = OxrHistoricalRequest::new(day).with_alternative(alternative);
            if let Some(base) = &args.base {
                request = request.with_base(base);
            }
            if !args.symbols.is_empty() {
                request = request.with_symbols(args.symbols.iter().cloned());
            }
            results.push(backend.historical(&request)?);
            let Some(next) = day.succ_opt() else {
                break;
            };
            day = next;
        }
        results
    } else {
        let mut request = OxrLatestRequest::new().with_alternative(alternative);
        if let Some(base) = args.base {
            request = request.with_base(base);
        }
        if !args.symbols.is_empty() {
            request = request.with_symbols(args.symbols);
        }
        vec![backend.latest(&request)?]
    };
    encode_json(&rates, compact)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{MarketfeedCommand, TopLevelCommand};
    use chrono::{NaiveDate, Utc};
    use clap::Parser;
    use googletest::prelude::*;
    use marketfeed::coinmarketcap::CoinmarketcapStatus;
    use rust_decimal::Decimal;
    use std::cell::RefCell;
    use std::collections::{BTreeMap, VecDeque};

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
        expected_historical: RefCell<VecDeque<OxrHistoricalRequest>>,
        response: OxrRates,
    }

    impl OxrBackend for FakeOxrBackend {
        fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
            assert_that!(self.expected_latest.as_ref(), some(eq(request)));
            Ok(self.response.clone())
        }

        fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
            let expected = self.expected_historical.borrow_mut().pop_front();
            assert_that!(expected.as_ref(), some(eq(request)));
            Ok(self.response.clone())
        }
    }

    #[googletest::test]
    fn run_live_provider_subcommands_construct_requests_and_format_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let from = NaiveDate::from_ymd_opt(2025, 1, 1).ok_or("invalid date")?;
        let ms_fake = FakeMarketstackBackend {
            expected_request: MarketstackEodRequest::new(["AAPL", "MSFT"])
                .with_date_from(from)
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
            "live",
            "marketstack",
            "--symbols",
            "AAPL,MSFT",
            "--from",
            "2025-01-01",
            "--sort",
            "asc",
            "--all-pages",
        ])?;
        let Some(TopLevelCommand::Live {
            provider: LiveCommand::Marketstack(ms_args),
        }) = ms_cli.cmd.subcommand
        else {
            return Err("expected live marketstack".into());
        };
        assert_that!(
            run_marketstack_with_backend(ms_args, &ms_fake, true)?,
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
            "live",
            "coinmarketcap",
            "--symbols",
            "BTC,ETH",
            "--convert",
            "USD,EUR",
        ])?;
        let Some(TopLevelCommand::Live {
            provider: LiveCommand::Coinmarketcap(cmc_args),
        }) = cmc_cli.cmd.subcommand
        else {
            return Err("expected live coinmarketcap".into());
        };
        assert_that!(
            run_coinmarketcap_with_backend(cmc_args, &cmc_fake, false)?,
            contains_substring("\"credit_count\": 1")
        );

        let oxr_response = OxrRates {
            disclaimer: "d".to_string(),
            license: "l".to_string(),
            timestamp: 1_743_724_799,
            base: "USD".to_string(),
            rates: [("EUR".to_string(), Decimal::new(91, 2))]
                .into_iter()
                .collect(),
        };

        let oxr_latest_fake = FakeOxrBackend {
            expected_latest: Some(
                OxrLatestRequest::new()
                    .with_base("USD")
                    .with_symbols(["EUR"])
                    .with_alternative(OxrAlternativeMode::StandardOnly),
            ),
            expected_historical: RefCell::new(VecDeque::new()),
            response: oxr_response.clone(),
        };
        let oxr_latest_cli = TestCli::try_parse_from([
            "marketfeed",
            "live",
            "oxr",
            "--base",
            "USD",
            "--symbols",
            "EUR",
            "--standard-only",
        ])?;
        let Some(TopLevelCommand::Live {
            provider: LiveCommand::Oxr(oxr_latest_args),
        }) = oxr_latest_cli.cmd.subcommand
        else {
            return Err("expected live oxr".into());
        };
        let latest_json = run_oxr_with_backend(oxr_latest_args, &oxr_latest_fake, false)?;
        let latest_parsed: Vec<OxrRates> = serde_json::from_str(&latest_json)?;
        assert_that!(latest_parsed.len(), eq(1));

        let d1 = NaiveDate::from_ymd_opt(2025, 4, 1).ok_or("invalid d1")?;
        let d2 = NaiveDate::from_ymd_opt(2025, 4, 2).ok_or("invalid d2")?;
        let oxr_range_fake = FakeOxrBackend {
            expected_latest: None,
            expected_historical: RefCell::new(VecDeque::from([
                OxrHistoricalRequest::new(d1)
                    .with_base("USD")
                    .with_alternative(OxrAlternativeMode::IncludeAlternative),
                OxrHistoricalRequest::new(d2)
                    .with_base("USD")
                    .with_alternative(OxrAlternativeMode::IncludeAlternative),
            ])),
            response: oxr_response.clone(),
        };
        let oxr_range_cli = TestCli::try_parse_from([
            "marketfeed",
            "live",
            "oxr",
            "--from",
            "2025-04-01",
            "--to",
            "2025-04-02",
            "--base",
            "USD",
        ])?;
        let Some(TopLevelCommand::Live {
            provider: LiveCommand::Oxr(oxr_range_args),
        }) = oxr_range_cli.cmd.subcommand
        else {
            return Err("expected live oxr range".into());
        };
        let range_json = run_oxr_with_backend(oxr_range_args, &oxr_range_fake, true)?;
        let range_parsed: Vec<OxrRates> = serde_json::from_str(&range_json)?;
        assert_that!(range_parsed.len(), eq(2));
        assert_that!(
            oxr_range_fake.expected_historical.borrow().is_empty(),
            eq(true)
        );

        // Exceeding --max-days fails fast before issuing any HTTP requests.
        let oxr_capped_fake = FakeOxrBackend {
            expected_latest: None,
            expected_historical: RefCell::new(VecDeque::new()),
            response: oxr_response.clone(),
        };
        let oxr_capped_cli = TestCli::try_parse_from([
            "marketfeed",
            "live",
            "oxr",
            "--from",
            "2025-04-01",
            "--to",
            "2025-04-05",
            "--max-days",
            "3",
        ])?;
        let Some(TopLevelCommand::Live {
            provider: LiveCommand::Oxr(oxr_capped_args),
        }) = oxr_capped_cli.cmd.subcommand
        else {
            return Err("expected live oxr capped".into());
        };
        assert_that!(
            run_oxr_with_backend(oxr_capped_args, &oxr_capped_fake, true),
            err(pat!(CliError::OxrLiveMaxDaysExceeded {
                requested: eq(&5),
                ..
            }))
        );

        // Inverted --from > --to fails fast before issuing any HTTP requests.
        let oxr_inverted_cli = TestCli::try_parse_from([
            "marketfeed",
            "live",
            "oxr",
            "--from",
            "2025-04-05",
            "--to",
            "2025-04-01",
        ])?;
        let Some(TopLevelCommand::Live {
            provider: LiveCommand::Oxr(oxr_inverted_args),
        }) = oxr_inverted_cli.cmd.subcommand
        else {
            return Err("expected live oxr inverted".into());
        };
        assert_that!(
            run_oxr_with_backend(oxr_inverted_args, &oxr_capped_fake, true),
            err(pat!(CliError::InvalidDateRange { .. }))
        );
        Ok(())
    }
}
