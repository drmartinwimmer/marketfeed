use crate::common::{FakeClock, Fixtures, MockCoinmarketcap, MockMarketstack, MockOxr};
use googletest::prelude::*;
use marketfeed::marketstack::MarketstackEodResponse;
use marketfeed::oxr::OxrAlternativeMode;
use marketfeed::pagination::PaginationMeta;
use marketfeed_cache::{
    CacheConfig, CachePolicy, CoinmarketcapCacheQuery, HistoryRefreshConfig, MarketfeedCache,
    MarketstackCacheQuery, OxrCacheQuery, OxrEndpointKind, ProviderKind, QuotaRule, QuotaWindow,
    ScheduleRule, SqliteCache, ThrottleConfig,
};
use rust_decimal::Decimal;
use std::num::NonZero;

#[googletest::test]
fn query_marketstack_batches_symbols_caches_negative_coverage_and_avoids_refetch()
-> Result<(), Box<dyn std::error::Error>> {
    let clock = FakeClock::new(Fixtures::utc(2025, 4, 6, 12, 0, 0)?);
    let mock = MockMarketstack::default();
    let d1 = Fixtures::date(2025, 4, 4)?;
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 2,
            total: 2,
        },
        data: vec![
            Fixtures::marketstack_entry("AAPL", "XNAS", d1, 190, 190)?,
            Fixtures::marketstack_entry("MSFT", "XNAS", d1, 380, 380)?,
        ],
    }));

    let mut cache = SqliteCache::open_in_memory_with_clock(CacheConfig::default(), clock)?
        .with_marketstack(mock.clone());

    let query = MarketstackCacheQuery::new(["AAPL", "MSFT"])
        .with_date_from(Fixtures::date(2025, 4, 4)?)
        .with_date_to(Fixtures::date(2025, 4, 6)?);

    let first = cache.marketstack_eod(&query)?;
    assert_that!(first.records.len(), eq(2));
    assert_that!(first.has_gaps(), is_false());
    assert_that!(first.has_stale_data(), is_false());
    let calls = mock.calls()?;
    assert_that!(calls.len(), eq(1));
    let first_call = calls.first().ok_or("missing first call")?;
    assert_that!(
        &first_call.0.symbols,
        eq(&vec!["AAPL".to_string(), "MSFT".to_string()])
    );
    assert_that!(first_call.1, eq(1000));

    // Querying again (including weekend dates 2025-04-05..2025-04-06 with zero entries)
    // hits negative coverage and makes zero upstream calls.
    let second = cache.marketstack_eod(&query)?;
    assert_that!(second.records.len(), eq(2));
    assert_that!(mock.calls()?.len(), eq(1));
    Ok(())
}

#[googletest::test]
fn query_marketstack_deduplicates_unchanged_rows_and_reconstructs_bitemporal_as_of()
-> Result<(), Box<dyn std::error::Error>> {
    let t1 = Fixtures::utc(2025, 4, 2, 20, 0, 0)?;
    let t2 = Fixtures::utc(2025, 4, 3, 20, 0, 0)?;
    let t3 = Fixtures::utc(2025, 4, 4, 20, 0, 0)?;
    let d1 = Fixtures::date(2025, 4, 1)?;
    let d2 = Fixtures::date(2025, 4, 2)?;
    let d3 = Fixtures::date(2025, 4, 3)?;

    let clock = FakeClock::new(t1);
    let mock = MockMarketstack::default();
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 2,
            total: 2,
        },
        data: vec![
            Fixtures::marketstack_entry("AAPL", "XNAS", d1, 100, 100)?,
            Fixtures::marketstack_entry("AAPL", "XNAS", d2, 102, 102)?,
        ],
    }));
    // T2: d1 unchanged (should deduplicate and advance last_confirmed_at).
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 1,
            total: 1,
        },
        data: vec![Fixtures::marketstack_entry("AAPL", "XNAS", d1, 100, 100)?],
    }));
    // T3: d1 split-adjusted to 50, d3 added, d2 omitted (gap-filled from T1!).
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 2,
            total: 2,
        },
        data: vec![
            Fixtures::marketstack_entry("AAPL", "XNAS", d1, 100, 50)?,
            Fixtures::marketstack_entry("AAPL", "XNAS", d3, 52, 52)?,
        ],
    }));

    let mut cache = SqliteCache::open_in_memory_with_clock(CacheConfig::default(), clock.clone())?
        .with_marketstack(mock.clone());

    let base_query = MarketstackCacheQuery::new(["AAPL"]);
    let _ = cache.marketstack_eod(&base_query)?;

    clock.set(t2)?;
    let _ = cache.marketstack_eod(&base_query.clone().with_policy(CachePolicy::ForceRefresh))?;

    clock.set(t3)?;
    let latest =
        cache.marketstack_eod(&base_query.clone().with_policy(CachePolicy::ForceRefresh))?;
    assert_that!(latest.records.len(), eq(3));
    let r0 = latest.records.first().ok_or("missing r0")?;
    let r1 = latest.records.get(1).ok_or("missing r1")?;
    let r2 = latest.records.get(2).ok_or("missing r2")?;
    assert_that!(r0.value.adj_close, some(eq(Decimal::from(50))));
    assert_that!(r1.value.close, some(eq(Decimal::from(102))));
    assert_that!(r2.value.close, some(eq(Decimal::from(52))));

    // Bitemporal as_of(T1) sees original adj_close=100 and excludes d3 without network calls.
    let calls_before_as_of = mock.calls()?.len();
    let historical = cache.marketstack_eod(&base_query.with_as_of(t1))?;
    assert_that!(mock.calls()?.len(), eq(calls_before_as_of));
    assert_that!(historical.records.len(), eq(2));
    let h0 = historical.records.first().ok_or("missing h0")?;
    assert_that!(h0.value.adj_close, some(eq(Decimal::from(100))));

    // Version history shows deduplicated T1/T2 version + distinct T3 version.
    let history = cache.marketstack_observation_history("AAPL", Some("XNAS"), d1)?;
    assert_that!(history.len(), eq(2));
    let v1 = history.first().ok_or("missing v1")?;
    let v2 = history.get(1).ok_or("missing v2")?;
    assert_that!(v1.first_fetched_at, eq(t1));
    assert_that!(v1.last_confirmed_at, eq(t2));
    assert_that!(v2.first_fetched_at, eq(t3));

    // Fetch #2 membership link still resolves the deduplicated d1 observation.
    let fetches = cache.list_fetches(Some(ProviderKind::Marketstack), None)?;
    assert_that!(fetches.len(), eq(3));
    let fetch_t2 = fetches
        .iter()
        .find(|f| f.fetched_at == t2)
        .ok_or("missing T2 fetch")?;
    let fetch_t2_obs = cache.marketstack_observations_for_fetch(fetch_t2.fetch_id)?;
    assert_that!(fetch_t2_obs.len(), eq(1));
    Ok(())
}

#[googletest::test]
fn query_marketstack_backfills_uncovered_history_with_pagination()
-> Result<(), Box<dyn std::error::Error>> {
    let clock = FakeClock::new(Fixtures::utc(2025, 4, 10, 12, 0, 0)?);
    let mock = MockMarketstack::default();
    let d_recent = Fixtures::date(2025, 4, 9)?;
    let d_old_2 = Fixtures::date(2025, 3, 15)?;
    let d_old_1 = Fixtures::date(2025, 3, 2)?;

    // 1. Tail fetch returns recent data (paginated incomplete -> covers only tail).
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 1,
            total: 5,
        },
        data: vec![Fixtures::marketstack_entry(
            "AAPL", "XNAS", d_recent, 200, 200,
        )?],
    }));
    // 2. Backfill page 1 (offset 0) & page 2 (offset 1).
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 1,
            total: 2,
        },
        data: vec![Fixtures::marketstack_entry(
            "AAPL", "XNAS", d_old_2, 185, 185,
        )?],
    }));
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 1,
            count: 1,
            total: 2,
        },
        data: vec![Fixtures::marketstack_entry(
            "AAPL", "XNAS", d_old_1, 180, 180,
        )?],
    }));

    let mut cache = SqliteCache::open_in_memory_with_clock(CacheConfig::default(), clock)?
        .with_marketstack(mock.clone());

    let query = MarketstackCacheQuery::new(["AAPL"])
        .with_date_from(Fixtures::date(2025, 3, 1)?)
        .with_date_to(Fixtures::date(2025, 4, 10)?);

    let result = cache.marketstack_eod(&query)?;
    assert_that!(result.records.len(), eq(3));
    assert_that!(mock.calls()?.len(), eq(3));
    let dates: Vec<_> = result
        .records
        .iter()
        .map(|r| r.value.date.date_naive())
        .collect();
    assert_that!(&dates, eq(&vec![d_old_1, d_old_2, d_recent]));
    Ok(())
}

#[googletest::test]
fn query_marketstack_respects_quota_reserve_and_stagger_on_history_refresh()
-> Result<(), Box<dyn std::error::Error>> {
    let clock = FakeClock::new(Fixtures::utc(2025, 4, 10, 12, 0, 0)?);
    let mock = MockMarketstack::default();
    let d1 = Fixtures::date(2025, 4, 9)?;

    // 1. Tail batch for ["AAPL", "MSFT"] (cost 1 -> 9 remaining > reserve 7).
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 2,
            total: 2,
        },
        data: vec![
            Fixtures::marketstack_entry("AAPL", "XNAS", d1, 190, 190)?,
            Fixtures::marketstack_entry("MSFT", "XNAS", d1, 380, 380)?,
        ],
    }));
    // 2. Staggered full-history reload for AAPL only (max_symbols_per_query = 1, cost 1 -> 8 remaining).
    mock.push_page(Ok(MarketstackEodResponse {
        pagination: PaginationMeta {
            limit: 1000,
            offset: 0,
            count: 1,
            total: 1,
        },
        data: vec![Fixtures::marketstack_entry("AAPL", "XNAS", d1, 190, 190)?],
    }));

    let mut config = CacheConfig::default();
    config.marketstack.throttle = ThrottleConfig {
        rules: vec![QuotaRule {
            max_units: 10,
            window: QuotaWindow::CalendarMonth,
            max_wait_seconds: None,
        }],
    };
    config.marketstack.history_refresh = Some(HistoryRefreshConfig {
        schedule: ScheduleRule::max_age_seconds(86_400 * 90),
        min_remaining_quota: 8,
        max_symbols_per_query: NonZero::new(1).ok_or("nonzero")?,
    });

    let mut cache =
        SqliteCache::open_in_memory_with_clock(config, clock)?.with_marketstack(mock.clone());

    let query = MarketstackCacheQuery::new(["AAPL", "MSFT"]);
    let _ = cache.marketstack_eod(&query)?;
    // Tail call (1) + AAPL history reload (1) = 2 calls; MSFT skipped by max_symbols_per_query=1.
    assert_that!(mock.calls()?.len(), eq(2));

    // Remaining quota is now 8, which is NOT > reserve 8, so next query skips MSFT reload too.
    let _ = cache.marketstack_eod(&query)?;
    assert_that!(mock.calls()?.len(), eq(2));
    Ok(())
}

#[googletest::test]
fn query_oxr_fetches_unfiltered_full_sheet_and_caches_historical_permanently()
-> Result<(), Box<dyn std::error::Error>> {
    let day1 = Fixtures::date(2025, 4, 1)?;
    let day2 = Fixtures::date(2025, 4, 2)?;
    let clock = FakeClock::new(Fixtures::utc(2025, 4, 2, 14, 0, 0)?);
    let mock = MockOxr::default();

    mock.push_historical(Ok(Fixtures::oxr_sheet(
        Fixtures::utc(2025, 4, 1, 23, 59, 59)?.timestamp(),
        "USD",
        &[
            ("EUR", Decimal::new(92, 2)),
            ("BTC", Decimal::new(12, 6)),
            ("CHF", Decimal::new(89, 2)),
        ],
    )));
    mock.push_latest(Ok(Fixtures::oxr_sheet(
        Fixtures::utc(2025, 4, 2, 13, 0, 0)?.timestamp(),
        "USD",
        &[("EUR", Decimal::new(91, 2)), ("BTC", Decimal::new(11, 6))],
    )));

    let mut cache = SqliteCache::open_in_memory_with_clock(CacheConfig::default(), clock.clone())?
        .with_oxr(mock.clone());

    // Request only EUR -> upstream MUST request full unfiltered sheet including alternative currencies.
    let eur_result = cache.oxr_rates(
        &OxrCacheQuery::new()
            .with_symbols(["EUR"])
            .with_date_from(day1)
            .with_date_to(day2),
    )?;
    assert_that!(eur_result.records.len(), eq(2));
    for rec in &eur_result.records {
        assert_that!(rec.value.rates.len(), eq(1));
        assert_that!(rec.value.rates.contains_key("EUR"), is_true());
    }

    let hist_calls = mock.historical_calls()?;
    assert_that!(hist_calls.len(), eq(1));
    let first_hist = hist_calls.first().ok_or("missing hist call")?;
    assert_that!(first_hist.symbols.is_empty(), is_true());
    assert_that!(
        first_hist.alternative,
        eq(OxrAlternativeMode::IncludeAlternative)
    );

    let latest_calls = mock.latest_calls()?;
    assert_that!(latest_calls.len(), eq(1));
    let first_latest = latest_calls.first().ok_or("missing latest call")?;
    assert_that!(first_latest.symbols.is_empty(), is_true());
    assert_that!(
        first_latest.alternative,
        eq(OxrAlternativeMode::IncludeAlternative)
    );

    // Requesting BTC + CHF for day1 hits full cached sheet with ZERO extra upstream calls,
    // even 30 days later (past historical dates are cached permanently).
    clock.advance_seconds(86_400 * 30)?;
    let alt_result = cache.oxr_rates(
        &OxrCacheQuery::new()
            .with_symbols(["BTC", "CHF"])
            .with_date_from(day1)
            .with_date_to(day1)
            .with_endpoint_kind(OxrEndpointKind::Historical),
    )?;
    assert_that!(alt_result.records.len(), eq(1));
    let sheet = alt_result.records.first().ok_or("missing sheet")?;
    assert_that!(sheet.value.rates.contains_key("BTC"), is_true());
    assert_that!(sheet.value.rates.contains_key("CHF"), is_true());
    assert_that!(mock.historical_calls()?.len(), eq(1));
    Ok(())
}

#[googletest::test]
fn query_coinmarketcap_preserves_multi_asset_null_timestamp_and_credit_cost()
-> Result<(), Box<dyn std::error::Error>> {
    let t1 = Fixtures::utc(2025, 4, 4, 12, 0, 0)?;
    let t2 = Fixtures::utc(2025, 4, 4, 15, 0, 0)?;
    let clock = FakeClock::new(t1);
    let mock = MockCoinmarketcap::default();

    mock.push_response(Ok(Fixtures::cmc_response(
        t1,
        3,
        "BTC",
        vec![
            Fixtures::cmc_asset(1, "BTC", Some(t1), Some(Decimal::from(84_000))),
            Fixtures::cmc_asset(999_999, "BTC", None, None),
        ],
    )));
    mock.push_response(Ok(Fixtures::cmc_response(
        t2,
        2,
        "BTC",
        vec![Fixtures::cmc_asset(
            1,
            "BTC",
            Some(t2),
            Some(Decimal::from(85_500)),
        )],
    )));

    let mut cache = SqliteCache::open_in_memory_with_clock(CacheConfig::default(), clock.clone())?
        .with_coinmarketcap(mock.clone());

    let q = CoinmarketcapCacheQuery::new(["BTC"]);
    let first = cache.coinmarketcap_quotes(&q)?;
    assert_that!(first.records.len(), eq(2));
    assert_that!(
        first
            .records
            .iter()
            .any(|r| r.value.id == 999_999 && r.value.last_updated.is_none()),
        is_true()
    );

    let fetches = cache.list_fetches(Some(ProviderKind::Coinmarketcap), None)?;
    let first_fetch = fetches.first().ok_or("missing cmc fetch")?;
    assert_that!(first_fetch.cost_units, eq(3));

    // Advance past 1h default freshness -> accumulates second snapshot.
    clock.set(t2)?;
    let second = cache.coinmarketcap_quotes(&q)?;
    assert_that!(second.records.len(), eq(3));
    assert_that!(mock.calls()?.len(), eq(2));
    Ok(())
}
