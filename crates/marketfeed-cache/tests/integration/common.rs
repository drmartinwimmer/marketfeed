use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, TimeZone, Utc};
use marketfeed::coinmarketcap::{
    CoinmarketcapAssetQuote, CoinmarketcapCurrencyQuote, CoinmarketcapError,
    CoinmarketcapQuotesRequest, CoinmarketcapQuotesResponse, CoinmarketcapStatus,
};
use marketfeed::marketstack::{
    MarketstackEodEntry, MarketstackEodRequest, MarketstackEodResponse, MarketstackError,
};
use marketfeed::oxr::{OxrError, OxrHistoricalRequest, OxrLatestRequest, OxrRates};
use marketfeed::pagination::PaginationMeta;
use marketfeed_cache::{CacheClock, CoinmarketcapUpstream, MarketstackUpstream, OxrUpstream};
use rust_decimal::Decimal;
use std::collections::{BTreeMap, VecDeque};
use std::num::NonZero;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct FakeClock {
    now: Arc<Mutex<DateTime<Utc>>>,
    sleeps: Arc<Mutex<Vec<Duration>>>,
}

impl FakeClock {
    pub fn new(initial: DateTime<Utc>) -> Self {
        Self {
            now: Arc::new(Mutex::new(initial)),
            sleeps: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn advance_seconds(&self, seconds: i64) -> Result<(), Box<dyn std::error::Error>> {
        let mut guard = self
            .now
            .lock()
            .map_err(|err| format!("clock lock poisoned: {err}"))?;
        *guard += ChronoDuration::seconds(seconds);
        Ok(())
    }

    pub fn set(&self, ts: DateTime<Utc>) -> Result<(), Box<dyn std::error::Error>> {
        let mut guard = self
            .now
            .lock()
            .map_err(|err| format!("clock lock poisoned: {err}"))?;
        *guard = ts;
        Ok(())
    }

    pub fn recorded_sleeps(&self) -> Result<Vec<Duration>, Box<dyn std::error::Error>> {
        let guard = self
            .sleeps
            .lock()
            .map_err(|err| format!("sleeps lock poisoned: {err}"))?;
        Ok(guard.clone())
    }
}

impl CacheClock for FakeClock {
    fn now(&self) -> DateTime<Utc> {
        self.now
            .lock()
            .map(|guard| *guard)
            .unwrap_or_else(|poisoned| *poisoned.into_inner())
    }

    fn sleep(&self, duration: Duration) {
        if let Ok(mut sleeps) = self.sleeps.lock() {
            sleeps.push(duration);
        }
        if let Ok(delta) = ChronoDuration::from_std(duration)
            && let Ok(mut now) = self.now.lock()
        {
            *now += delta;
        }
    }
}

pub type MarketstackPageCall = (MarketstackEodRequest, u16, u32);

#[derive(Debug, Clone, Default)]
pub struct MockMarketstack {
    calls: Arc<Mutex<Vec<MarketstackPageCall>>>,
    responses: Arc<Mutex<VecDeque<Result<MarketstackEodResponse, MarketstackError>>>>,
}

impl MockMarketstack {
    pub fn push_page(&self, response: Result<MarketstackEodResponse, MarketstackError>) {
        if let Ok(mut guard) = self.responses.lock() {
            guard.push_back(response);
        }
    }

    pub fn calls(&self) -> Result<Vec<MarketstackPageCall>, Box<dyn std::error::Error>> {
        let guard = self
            .calls
            .lock()
            .map_err(|err| format!("calls lock poisoned: {err}"))?;
        Ok(guard.clone())
    }
}

impl MarketstackUpstream for MockMarketstack {
    fn eod_page(
        &self,
        request: &MarketstackEodRequest,
        limit: NonZero<u16>,
        offset: u32,
    ) -> Result<MarketstackEodResponse, MarketstackError> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push((request.clone(), limit.get(), offset));
        }
        let next = self
            .responses
            .lock()
            .ok()
            .and_then(|mut guard| guard.pop_front());
        next.unwrap_or_else(|| {
            Ok(MarketstackEodResponse {
                pagination: PaginationMeta {
                    limit: u32::from(limit.get()),
                    offset,
                    count: 0,
                    total: 0,
                },
                data: Vec::new(),
            })
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct MockCoinmarketcap {
    calls: Arc<Mutex<Vec<CoinmarketcapQuotesRequest>>>,
    responses: Arc<Mutex<VecDeque<Result<CoinmarketcapQuotesResponse, CoinmarketcapError>>>>,
}

impl MockCoinmarketcap {
    pub fn push_response(&self, response: Result<CoinmarketcapQuotesResponse, CoinmarketcapError>) {
        if let Ok(mut guard) = self.responses.lock() {
            guard.push_back(response);
        }
    }

    pub fn calls(&self) -> Result<Vec<CoinmarketcapQuotesRequest>, Box<dyn std::error::Error>> {
        let guard = self
            .calls
            .lock()
            .map_err(|err| format!("calls lock poisoned: {err}"))?;
        Ok(guard.clone())
    }
}

impl CoinmarketcapUpstream for MockCoinmarketcap {
    fn quotes_latest(
        &self,
        request: &CoinmarketcapQuotesRequest,
    ) -> Result<CoinmarketcapQuotesResponse, CoinmarketcapError> {
        if let Ok(mut calls) = self.calls.lock() {
            calls.push(request.clone());
        }
        let next = self
            .responses
            .lock()
            .ok()
            .and_then(|mut guard| guard.pop_front());
        next.unwrap_or_else(|| {
            Err(CoinmarketcapError::UnexpectedStatus {
                status: 500,
                body: "no mock response queued".to_string(),
            })
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct MockOxr {
    latest_calls: Arc<Mutex<Vec<OxrLatestRequest>>>,
    historical_calls: Arc<Mutex<Vec<OxrHistoricalRequest>>>,
    latest_responses: Arc<Mutex<VecDeque<Result<OxrRates, OxrError>>>>,
    historical_responses: Arc<Mutex<VecDeque<Result<OxrRates, OxrError>>>>,
}

impl MockOxr {
    pub fn push_latest(&self, response: Result<OxrRates, OxrError>) {
        if let Ok(mut guard) = self.latest_responses.lock() {
            guard.push_back(response);
        }
    }

    pub fn push_historical(&self, response: Result<OxrRates, OxrError>) {
        if let Ok(mut guard) = self.historical_responses.lock() {
            guard.push_back(response);
        }
    }

    pub fn latest_calls(&self) -> Result<Vec<OxrLatestRequest>, Box<dyn std::error::Error>> {
        let guard = self
            .latest_calls
            .lock()
            .map_err(|err| format!("latest calls lock poisoned: {err}"))?;
        Ok(guard.clone())
    }

    pub fn historical_calls(
        &self,
    ) -> Result<Vec<OxrHistoricalRequest>, Box<dyn std::error::Error>> {
        let guard = self
            .historical_calls
            .lock()
            .map_err(|err| format!("historical calls lock poisoned: {err}"))?;
        Ok(guard.clone())
    }
}

impl OxrUpstream for MockOxr {
    fn latest(&self, request: &OxrLatestRequest) -> Result<OxrRates, OxrError> {
        if let Ok(mut calls) = self.latest_calls.lock() {
            calls.push(request.clone());
        }
        let next = self
            .latest_responses
            .lock()
            .ok()
            .and_then(|mut guard| guard.pop_front());
        next.unwrap_or_else(|| {
            Err(OxrError::UnexpectedStatus {
                status: 500,
                body: "no mock latest response queued".to_string(),
            })
        })
    }

    fn historical(&self, request: &OxrHistoricalRequest) -> Result<OxrRates, OxrError> {
        if let Ok(mut calls) = self.historical_calls.lock() {
            calls.push(request.clone());
        }
        let next = self
            .historical_responses
            .lock()
            .ok()
            .and_then(|mut guard| guard.pop_front());
        next.unwrap_or_else(|| {
            Err(OxrError::UnexpectedStatus {
                status: 500,
                body: "no mock historical response queued".to_string(),
            })
        })
    }
}

pub struct Fixtures;

impl Fixtures {
    pub fn utc(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        min: u32,
        sec: u32,
    ) -> Result<DateTime<Utc>, Box<dyn std::error::Error>> {
        Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
            .single()
            .ok_or_else(|| "invalid UTC timestamp".into())
    }

    pub fn date(year: i32, month: u32, day: u32) -> Result<NaiveDate, Box<dyn std::error::Error>> {
        NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| "invalid NaiveDate".into())
    }

    pub fn marketstack_entry(
        symbol: &str,
        exchange: &str,
        date: NaiveDate,
        close: i64,
        adj_close: i64,
    ) -> Result<MarketstackEodEntry, Box<dyn std::error::Error>> {
        let dt = date
            .and_hms_opt(0, 0, 0)
            .map(|naive| Utc.from_utc_datetime(&naive))
            .ok_or("invalid eod datetime")?;
        Ok(MarketstackEodEntry {
            date: dt,
            open: Some(Decimal::from(close)),
            adj_open: Some(Decimal::from(adj_close)),
            close: Some(Decimal::from(close)),
            adj_close: Some(Decimal::from(adj_close)),
            high: Some(Decimal::from(close + 2)),
            adj_high: Some(Decimal::from(adj_close + 2)),
            low: Some(Decimal::from(close - 2)),
            adj_low: Some(Decimal::from(adj_close - 2)),
            volume: Some(Decimal::from(100_000)),
            adj_volume: Some(Decimal::from(100_000)),
            split_factor: Some(Decimal::from(1)),
            dividend: Some(Decimal::from(0)),
            name: Some(format!("{symbol} Corp")),
            symbol: symbol.to_string(),
            exchange: exchange.to_string(),
            exchange_code: Some("NASDAQ".to_string()),
            asset_type: Some("Stock".to_string()),
            price_currency: Some("USD".to_string()),
        })
    }

    pub fn cmc_response(
        status_ts: DateTime<Utc>,
        credit_count: i64,
        symbol: &str,
        quotes: Vec<CoinmarketcapAssetQuote>,
    ) -> CoinmarketcapQuotesResponse {
        CoinmarketcapQuotesResponse {
            status: CoinmarketcapStatus {
                timestamp: status_ts,
                error_code: 0,
                error_message: None,
                elapsed: 12,
                credit_count,
                notice: None,
            },
            data: BTreeMap::from([(symbol.to_string(), quotes)]),
        }
    }

    pub fn cmc_asset(
        id: u64,
        symbol: &str,
        last_updated: Option<DateTime<Utc>>,
        usd_price: Option<Decimal>,
    ) -> CoinmarketcapAssetQuote {
        CoinmarketcapAssetQuote {
            last_updated,
            id,
            name: format!("{symbol}-{id}"),
            symbol: symbol.to_string(),
            slug: format!("{symbol}-{id}").to_lowercase(),
            num_market_pairs: Some(100),
            date_added: None,
            tags: Vec::new(),
            max_supply: None,
            circulating_supply: None,
            total_supply: None,
            is_active: Some(1),
            infinite_supply: Some(false),
            minted_market_cap: None,
            platform: None,
            cmc_rank: Some(1),
            is_fiat: Some(0),
            self_reported_circulating_supply: None,
            self_reported_market_cap: None,
            tvl_ratio: None,
            quote: BTreeMap::from([(
                "USD".to_string(),
                CoinmarketcapCurrencyQuote {
                    last_updated,
                    price: usd_price,
                    volume_24h: None,
                    volume_change_24h: None,
                    percent_change_1h: None,
                    percent_change_24h: None,
                    percent_change_7d: None,
                    percent_change_30d: None,
                    percent_change_60d: None,
                    percent_change_90d: None,
                    market_cap: None,
                    market_cap_dominance: None,
                    fully_diluted_market_cap: None,
                    tvl: None,
                },
            )]),
        }
    }

    pub fn oxr_sheet(timestamp: i64, base: &str, rates: &[(&str, Decimal)]) -> OxrRates {
        OxrRates {
            timestamp,
            base: base.to_string(),
            rates: rates.iter().map(|(k, v)| ((*k).to_string(), *v)).collect(),
            disclaimer: "https://openexchangerates.org/terms".to_string(),
            license: "https://openexchangerates.org/license".to_string(),
        }
    }
}
