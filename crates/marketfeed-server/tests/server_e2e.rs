use chrono::{NaiveDate, TimeZone, Utc};
use googletest::prelude::*;
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use marketfeed_cache::protocol::ServerErrorCode;
use marketfeed_cache::{
    CacheConfig, CacheError, ImportMetadata, MarketfeedCache, MarketfeedCacheAudit,
    MarketfeedCacheImport, OxrEndpointKind, ProviderKind, RefreshMode, SqliteCache,
};
use marketfeed_client::{ClientError, ClientSecrets, RemoteCache, RemoteCacheConfig};
use marketfeed_series::{
    AdjustmentMode, DaySourceInputConfig, DaySourceKind, DayTrackConfig, DayValidatorConfig,
    SeriesConfig, SeriesEngine, SymbolConfig,
};
use marketfeed_server::{CacheServer, ServerConfig};
use rust_decimal::Decimal;
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::thread;
use tokio::runtime::Builder;
use tokio::sync::oneshot;

struct RunningServer {
    base_url: String,
    shutdown: Option<oneshot::Sender<()>>,
    join: Option<thread::JoinHandle<()>>,
}

impl RunningServer {
    fn start(
        cache: SqliteCache,
        write_token: Option<&str>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut config = ServerConfig::new(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0));
        if let Some(token) = write_token {
            config = config.with_write_token(token)?;
        }
        let server = CacheServer::new(cache, config)?;
        let (addr_tx, addr_rx) = std::sync::mpsc::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();

        let join = thread::spawn(move || {
            let Ok(rt) = Builder::new_multi_thread().enable_all().build() else {
                return;
            };
            rt.block_on(async move {
                let Ok(bound) = server.bind().await else {
                    return;
                };
                if addr_tx.send(bound.local_addr()).is_err() {
                    return;
                }
                if let Err(_serve_err) = bound
                    .serve_until(async move {
                        if shutdown_rx.await.is_err() {
                            // Sender dropped on test teardown; shut down cleanly.
                        }
                    })
                    .await
                {
                    // Listener terminated during test teardown.
                }
            });
        });

        let addr = addr_rx.recv()?;
        Ok(Self {
            base_url: format!("http://{addr}"),
            shutdown: Some(shutdown_tx),
            join: Some(join),
        })
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take()
            && tx.send(()).is_err()
        {
            // Server task already stopped before drop.
        }
        if let Some(handle) = self.join.take()
            && handle.join().is_err()
        {
            // Ignore join error during drop.
        }
    }
}

#[googletest::test]
fn server_fail_closes_writes_when_token_unconfigured() -> Result<(), Box<dyn std::error::Error>> {
    let cache = SqliteCache::open_in_memory(CacheConfig::default())?;
    let server = RunningServer::start(cache, None)?;

    let client = RemoteCache::connect(&server.base_url)?;
    let health = client.health()?;
    assert_that!(&health.status, eq("ok"));
    assert_that!(health.writes_enabled, is_false());

    let mut writer = RemoteCache::with_secrets(
        RemoteCacheConfig::from_url(&server.base_url)?,
        ClientSecrets::from_token("anything")?,
    )?;
    let t = Utc
        .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
        .single()
        .ok_or("t")?;
    assert_that!(
        writer.import_xetra("enr", &[], &ImportMetadata::new(t)),
        err(pat!(CacheError::Unauthorized { .. }))
    );
    assert_that!(
        writer.update_oxr_latest("USD", RefreshMode::IfStale),
        err(pat!(ClientError::Forbidden { .. }))
    );
    Ok(())
}

#[googletest::test]
fn server_and_client_roundtrip_imports_queries_audits_and_series_validation()
-> Result<(), Box<dyn std::error::Error>> {
    let cache = SqliteCache::open_in_memory(CacheConfig::default())?;
    let server = RunningServer::start(cache, Some("secret-write-token"))?;

    let mut reader = RemoteCache::connect(&server.base_url)?;
    let mut writer = RemoteCache::with_secrets(
        RemoteCacheConfig::from_url(&server.base_url)?,
        ClientSecrets::from_token("secret-write-token")?,
    )?;

    let health = reader.health()?;
    assert_that!(health.writes_enabled, is_true());

    let d1 = NaiveDate::from_ymd_opt(2025, 4, 4).ok_or("d1")?;
    let t1 = Utc
        .with_ymd_and_hms(2025, 4, 4, 12, 0, 0)
        .single()
        .ok_or("t1")?;

    // Unauthenticated import must fail with 401.
    assert_that!(
        reader.import_xetra("enr", &[], &ImportMetadata::new(t1)),
        err(pat!(CacheError::Unauthorized { .. }))
    );

    // Authenticated imports across all five provider kinds.
    let ms = MarketstackEodEntry {
        date: t1,
        open: Some(Decimal::from(100)),
        adj_open: None,
        close: Some(Decimal::from(101)),
        adj_close: None,
        high: Some(Decimal::from(102)),
        adj_high: None,
        low: Some(Decimal::from(99)),
        adj_low: None,
        volume: Some(Decimal::from(5_000)),
        adj_volume: None,
        split_factor: None,
        dividend: None,
        name: Some("Apple".to_string()),
        symbol: "AAPL".to_string(),
        exchange: "XNAS".to_string(),
        exchange_code: Some("NASDAQ".to_string()),
        asset_type: Some("Stock".to_string()),
        price_currency: Some("USD".to_string()),
    };
    let ms_rep = writer.import_marketstack_eod(&[ms], &ImportMetadata::new(t1))?;
    assert_that!(ms_rep.inserted_versions, eq(1));

    let cmc = CoinmarketcapAssetQuote {
        id: 1,
        name: "Bitcoin".to_string(),
        symbol: "BTC".to_string(),
        slug: "bitcoin".to_string(),
        num_market_pairs: None,
        date_added: None,
        tags: Vec::new(),
        max_supply: None,
        circulating_supply: None,
        total_supply: None,
        is_active: None,
        infinite_supply: None,
        minted_market_cap: None,
        platform: None,
        cmc_rank: None,
        is_fiat: None,
        self_reported_circulating_supply: None,
        self_reported_market_cap: None,
        tvl_ratio: None,
        last_updated: Some(t1),
        quote: BTreeMap::new(),
    };
    let cmc_rep = writer.import_coinmarketcap_quotes(&[cmc], &ImportMetadata::new(t1))?;
    assert_that!(cmc_rep.inserted_versions, eq(1));

    let oxr = OxrRates {
        disclaimer: "d".to_string(),
        license: "l".to_string(),
        timestamp: t1.timestamp(),
        base: "USD".to_string(),
        rates: BTreeMap::from([("EUR".to_string(), Decimal::new(92, 2))]),
    };
    let oxr_rep = writer.import_oxr_rates(
        OxrEndpointKind::Historical,
        &[oxr],
        &ImportMetadata::new(t1),
    )?;
    assert_that!(oxr_rep.inserted_versions, eq(1));

    let xetra = XetraEntry {
        date: d1,
        open: Decimal::from(40),
        close: Decimal::from(41),
        high: Decimal::from(42),
        low: Decimal::from(39),
        volume: 100,
        volume_units: 10,
    };
    let xetra_rep = writer.import_xetra("enr", &[xetra], &ImportMetadata::new(t1))?;
    assert_that!(xetra_rep.inserted_versions, eq(1));

    let inv = InvestingEntry {
        date: d1,
        price: Some(Decimal::from(150)),
        open: Some(Decimal::from(149)),
        high: Some(Decimal::from(151)),
        low: Some(Decimal::from(148)),
        volume: Some(Decimal::from(1_000)),
        change_percent: None,
    };
    let inv_rep = writer.import_investing("goog", &[inv], &ImportMetadata::new(t1))?;
    assert_that!(inv_rep.inserted_versions, eq(1));

    // Read-only client queries all 5 providers and audit trails without any write token.
    assert_that!(
        reader.marketstack_eod("AAPL", None, None)?.records.len(),
        eq(1)
    );
    assert_that!(
        reader
            .coinmarketcap_quotes("BTC", None, None)?
            .records
            .len(),
        eq(1)
    );
    assert_that!(reader.oxr_rates("USD", None, None)?.records.len(), eq(1));
    assert_that!(
        reader.xetra_entries("enr", None, None)?.records.len(),
        eq(1)
    );
    assert_that!(
        reader.investing_entries("goog", None, None)?.records.len(),
        eq(1)
    );

    assert_that!(reader.list_fetches(None, None)?.len(), eq(5));
    assert_that!(
        reader
            .list_fetches(Some(ProviderKind::Marketstack), None)?
            .len(),
        eq(1)
    );
    assert_that!(
        reader
            .marketstack_observations_for_fetch(ms_rep.fetch_id)?
            .len(),
        eq(1)
    );
    assert_that!(
        reader.marketstack_observation_history("AAPL", d1)?.len(),
        eq(1)
    );
    assert_that!(reader.xetra_observation_history("enr", d1)?.len(), eq(1));

    // Authenticated update with missing upstream secret surfaces structured 502 UpstreamError.
    let update_err = writer.update_oxr_latest("USD", RefreshMode::IfStale);
    assert_that!(
        update_err,
        err(pat!(ClientError::Server {
            status: eq(&502),
            code: some(eq(&ServerErrorCode::UpstreamError)),
            ..
        }))
    );

    // SeriesEngine<RemoteCache> composes series and runs single-batch validation cleanly.
    let series_cfg = SeriesConfig {
        symbols: vec![
            SymbolConfig {
                symbol: "USD".to_string(),
                base: "USD".to_string(),
                display: None,
                aliases: Vec::new(),
                day: None,
                dividend: None,
                split: None,
                note: None,
            },
            SymbolConfig {
                symbol: "AAPL".to_string(),
                base: "USD".to_string(),
                display: None,
                aliases: Vec::new(),
                day: Some(DayTrackConfig {
                    sources: vec![DaySourceInputConfig {
                        source: DaySourceKind::MarketstackEod {
                            symbol: "AAPL".to_string(),
                            exchange: None,
                        },
                        earliest: None,
                        latest: None,
                        scale: None,
                        exclude_dates: Vec::new(),
                        exclude_ranges: Vec::new(),
                        split_adjusted: false,
                        reason: None,
                        note: None,
                    }],
                    validator: DayValidatorConfig::default(),
                }),
                dividend: None,
                split: None,
                note: None,
            },
        ],
    };

    let engine = SeriesEngine::new(reader, series_cfg)?;
    let price = engine
        .price_near("AAPL", d1, AdjustmentMode::Raw, None, None)?
        .ok_or("missing price")?;
    assert_that!(price.value, near(101.0, 1e-9));
    let report = engine.validate(None, t1, None)?;
    assert_that!(report.has_errors(), is_false());
    Ok(())
}
