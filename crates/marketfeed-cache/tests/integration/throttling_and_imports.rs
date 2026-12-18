use crate::common::{FakeClock, Fixtures, MockMarketstack};
use chrono_tz::America::New_York;
use googletest::prelude::*;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::{MarketstackEodEntry, MarketstackEodResponse, MarketstackError};
use marketfeed::pagination::PaginationMeta;
use marketfeed::xetra::XetraEntry;
use marketfeed_cache::{
    BackoffConfig, BackoffStrategy, CacheConfig, CacheError, CachePolicy, CacheResult,
    CsvCacheQuery, FetchOutcome, FreshnessStatus, GapReason, ImportMetadata, MarketfeedCache,
    MarketstackCacheQuery, OxrEndpointKind, ProviderKind, QuotaRule, QuotaWindow, RecordOrigin,
    RetryAfterPolicy, ScheduleRule, SchemaMigrator, SqliteCache, ThrottleConfig,
};
use rusqlite::Connection;
use rust_decimal::Decimal;
use std::time::Duration;
use tempfile::TempDir;

#[googletest::test]
fn open_database_creates_wal_schema_and_rejects_newer_user_version()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("nested").join("cache.sqlite");

    {
        let _cache = SqliteCache::open(&db_path, CacheConfig::default())?;
    }

    let conn = Connection::open(&db_path)?;
    assert_that!(
        SchemaMigrator::current_version(&conn)?,
        eq(SchemaMigrator::LATEST_VERSION)
    );
    let journal: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
    assert_that!(journal.to_lowercase(), eq("wal"));

    let future_version = SchemaMigrator::LATEST_VERSION + 1;
    conn.pragma_update(None, "user_version", future_version)?;
    drop(conn);

    assert_that!(
        SqliteCache::open(&db_path, CacheConfig::default()),
        err(pat!(CacheError::UnsupportedSchemaVersion {
            found: eq(&future_version),
            supported: eq(&SchemaMigrator::LATEST_VERSION),
        }))
    );
    Ok(())
}

#[googletest::test]
fn throttle_waits_for_short_window_and_surfaces_stale_fallback_gaps_on_long_quota()
-> Result<(), Box<dyn std::error::Error>> {
    let t0 = Fixtures::utc(2025, 4, 10, 12, 0, 0)?;
    let clock = FakeClock::new(t0);
    let mock = MockMarketstack::default();
    let d1 = Fixtures::date(2025, 4, 9)?;

    for _ in 0..3 {
        mock.push_page(Ok(MarketstackEodResponse {
            pagination: PaginationMeta {
                limit: 1000,
                offset: 0,
                count: 1,
                total: 1,
            },
            data: vec![Fixtures::marketstack_entry("AAPL", "XNAS", d1, 190, 190)?],
        }));
    }

    let mut config = CacheConfig::default();
    config.marketstack.tail_freshness = ScheduleRule::max_age_seconds(10);
    config.marketstack.throttle = ThrottleConfig {
        rules: vec![
            QuotaRule {
                max_units: 1,
                window: QuotaWindow::Seconds(5),
                max_wait_seconds: Some(10),
            },
            QuotaRule {
                max_units: 2,
                window: QuotaWindow::CalendarMonth,
                max_wait_seconds: None,
            },
        ],
    };

    let mut cache = SqliteCache::open_in_memory_with_clock(config, clock.clone())?
        .with_marketstack(mock.clone());

    let query = MarketstackCacheQuery::new(["AAPL"]);
    let _ = cache.marketstack_eod(&query)?;

    // Immediate ForceRefresh hits 5s short-window rule -> sleeps 5s via FakeClock and succeeds.
    let _ = cache.marketstack_eod(&query.clone().with_policy(CachePolicy::ForceRefresh))?;
    assert_that!(&clock.recorded_sleeps()?, eq(&vec![Duration::from_secs(5)]));
    assert_that!(mock.calls()?.len(), eq(2));

    // Advance past 10s tail freshness; monthly quota (2 units) is exhausted.
    clock.advance_seconds(20)?;

    // Strict CacheOrFetch fails fast with QuotaExceeded + next month retry_after.
    let strict_err = cache.marketstack_eod(&query);
    assert_that!(
        strict_err,
        err(pat!(CacheError::QuotaExceeded {
            provider: eq(&ProviderKind::Marketstack),
            retry_after: some(anything()),
        }))
    );

    // StaleOnThrottle returns cached stale record plus explicit QuotaExceeded gap.
    let fallback = cache.marketstack_eod(&query.with_policy(CachePolicy::StaleOnThrottle))?;
    assert_that!(fallback.records.len(), eq(1));
    assert_that!(fallback.has_stale_data(), is_true());
    assert_that!(fallback.has_gaps(), is_true());
    let gap = fallback.gaps.first().ok_or("missing gap")?;
    assert_that!(
        &gap.reason,
        pat!(GapReason::QuotaExceeded {
            retry_after: some(anything()),
        })
    );
    Ok(())
}

#[googletest::test]
fn evaluate_cron_freshness_and_persist_failure_backoff_across_reopens()
-> Result<(), Box<dyn std::error::Error>> {
    // 18:00 America/New_York weekday cutoff (EDT = UTC-4 in April -> 22:00 UTC).
    let cron_rule = ScheduleRule::cron("0 0 18 * * MON-FRI *", New_York)?;
    let fetched = Fixtures::utc(2025, 4, 7, 15, 0, 0)?; // Monday 11:00 NY
    let before_close = Fixtures::utc(2025, 4, 7, 21, 59, 0)?; // Monday 17:59 NY
    let after_close = Fixtures::utc(2025, 4, 7, 22, 1, 0)?; // Monday 18:01 NY

    assert_that!(
        cron_rule.evaluate_freshness(fetched, before_close)?,
        eq(FreshnessStatus::Fresh)
    );
    assert_that!(
        cron_rule.evaluate_freshness(fetched, after_close)?,
        pat!(FreshnessStatus::Stale { .. })
    );

    let dir = TempDir::new()?;
    let db_path = dir.path().join("backoff.sqlite");
    let t0 = Fixtures::utc(2025, 4, 8, 12, 0, 0)?;
    let clock = FakeClock::new(t0);

    let mut config = CacheConfig::default();
    config.marketstack.backoff = BackoffConfig {
        strategy: BackoffStrategy::Exponential {
            initial_seconds: 120,
            max_seconds: 600,
        },
        retry_after_policy: RetryAfterPolicy::Honor,
    };

    // Process 1: upstream returns HTTP 429 -> recorded in fetches + backoff persisted.
    {
        let mock = MockMarketstack::default();
        mock.push_page(Err(MarketstackError::UnexpectedStatus {
            status: 429,
            body: "rate limited".to_string(),
        }));
        let mut cache = SqliteCache::open_with_clock(&db_path, config.clone(), clock.clone())?
            .with_marketstack(mock);
        assert_that!(
            cache.marketstack_eod(&MarketstackCacheQuery::new(["AAPL"])),
            err(pat!(CacheError::Marketstack(_)))
        );
        let fetches = cache.list_fetches(Some(ProviderKind::Marketstack), None)?;
        let failed = fetches.first().ok_or("missing failed fetch")?;
        assert_that!(failed.outcome, eq(FetchOutcome::RateLimited));
        assert_that!(failed.cost_units, eq(1));
    }

    // Process 2 (fresh reopen): still inside 120s backoff -> blocked without calling upstream.
    {
        let mock = MockMarketstack::default();
        let d1 = Fixtures::date(2025, 4, 7)?;
        mock.push_page(Ok(MarketstackEodResponse {
            pagination: PaginationMeta {
                limit: 1000,
                offset: 0,
                count: 1,
                total: 1,
            },
            data: vec![Fixtures::marketstack_entry("AAPL", "XNAS", d1, 195, 195)?],
        }));

        let mut cache = SqliteCache::open_with_clock(&db_path, config, clock.clone())?
            .with_marketstack(mock.clone());
        assert_that!(
            cache.marketstack_eod(&MarketstackCacheQuery::new(["AAPL"])),
            err(pat!(CacheError::BackoffActive {
                provider: eq(&ProviderKind::Marketstack),
                ..
            }))
        );
        assert_that!(mock.calls()?.len(), eq(0));

        // Once backoff elapses, retry succeeds and clears backoff.
        clock.advance_seconds(120)?;
        let res = cache.marketstack_eod(&MarketstackCacheQuery::new(["AAPL"]))?;
        assert_that!(res.records.len(), eq(1));
        assert_that!(mock.calls()?.len(), eq(1));
    }
    Ok(())
}

#[googletest::test]
fn import_csv_and_provider_records_are_idempotent_zero_quota_and_surface_offline_gaps()
-> Result<(), Box<dyn std::error::Error>> {
    let t0 = Fixtures::utc(2025, 4, 10, 12, 0, 0)?;
    let clock = FakeClock::new(t0);
    let mut cache = SqliteCache::open_in_memory_with_clock(CacheConfig::default(), clock)?;

    let d1 = Fixtures::date(2025, 4, 2)?;
    let d2 = Fixtures::date(2025, 4, 3)?;
    let meta = ImportMetadata::new(t0).with_provenance("historical-export.csv");

    let xetra_rows = vec![
        XetraEntry {
            date: d1,
            open: Decimal::from(40),
            close: Decimal::from(41),
            high: Decimal::from(42),
            low: Decimal::from(39),
            volume: 10_000,
            volume_units: 250,
        },
        XetraEntry {
            date: d2,
            open: Decimal::from(41),
            close: Decimal::from(43),
            high: Decimal::from(44),
            low: Decimal::from(40),
            volume: 12_000,
            volume_units: 300,
        },
    ];

    let report1 = cache.import_xetra("DE000ENER6Y0", &xetra_rows, &meta)?;
    assert_that!(report1.inserted_versions, eq(2));
    assert_that!(report1.deduplicated_records, eq(0));

    // Re-importing identical batch is idempotent.
    let report2 = cache.import_xetra("DE000ENER6Y0", &xetra_rows, &meta)?;
    assert_that!(report2.inserted_versions, eq(0));
    assert_that!(report2.deduplicated_records, eq(2));

    let investing_rows = vec![InvestingEntry {
        date: d1,
        price: Some(Decimal::from(150)),
        open: Some(Decimal::from(149)),
        high: Some(Decimal::from(152)),
        low: Some(Decimal::from(148)),
        volume: Some(Decimal::from(50_000)),
        change_percent: Some(Decimal::new(125, 2)),
    }];
    let inv_report = cache.import_investing("GOOG", &investing_rows, &meta)?;
    assert_that!(inv_report.inserted_versions, eq(1));

    // Importing online provider records charges zero quota.
    let ms_report = cache.import_marketstack_eod(
        &[Fixtures::marketstack_entry("AAPL", "XNAS", d1, 190, 190)?],
        &meta,
    )?;
    assert_that!(ms_report.inserted_versions, eq(1));
    let oxr_report = cache.import_oxr_rates(
        OxrEndpointKind::Historical,
        &[Fixtures::oxr_sheet(
            Fixtures::utc(2025, 4, 2, 23, 59, 59)?.timestamp(),
            "USD",
            &[("EUR", Decimal::new(92, 2))],
        )],
        &meta,
    )?;
    assert_that!(oxr_report.inserted_versions, eq(1));
    let cmc_report = cache.import_coinmarketcap_quotes(
        &[Fixtures::cmc_asset(
            1,
            "BTC",
            Some(t0),
            Some(Decimal::from(80_000)),
        )],
        &meta,
    )?;
    assert_that!(cmc_report.inserted_versions, eq(1));

    let all_fetches = cache.list_fetches(None, None)?;
    assert_that!(
        all_fetches
            .iter()
            .all(|f| f.origin == RecordOrigin::Import && f.cost_units == 0),
        is_true()
    );

    // Querying Xetra over a wider range surfaces exact Offline gaps before and after coverage.
    let xetra_res = cache.xetra_entries(
        &CsvCacheQuery::new("DE000ENER6Y0")
            .with_date_from(Fixtures::date(2025, 4, 1)?)
            .with_date_to(Fixtures::date(2025, 4, 4)?),
    )?;
    assert_that!(xetra_res.records.len(), eq(2));
    assert_that!(xetra_res.gaps.len(), eq(2));
    assert_that!(
        xetra_res
            .gaps
            .iter()
            .all(|g| g.reason == GapReason::Offline),
        is_true()
    );
    Ok(())
}

#[googletest::test]
fn dispatch_through_cache_trait_and_roundtrip_wire_json_succeeds()
-> Result<(), Box<dyn std::error::Error>> {
    let t0 = Fixtures::utc(2025, 4, 10, 12, 0, 0)?;
    let clock = FakeClock::new(t0);
    let mut cache = SqliteCache::open_in_memory_with_clock(CacheConfig::default(), clock)?;

    let config_json = serde_json::to_string(cache.config())?;
    let roundtrip_cfg: CacheConfig = serde_json::from_str(&config_json)?;
    assert_that!(&roundtrip_cfg, eq(cache.config()));

    // Exercise object-safe MarketfeedCache trait dispatch.
    let dyn_cache: &mut dyn MarketfeedCache = &mut cache;
    let d1 = Fixtures::date(2025, 4, 9)?;
    let _ = dyn_cache.import_marketstack_eod(
        &[Fixtures::marketstack_entry("AAPL", "XNAS", d1, 190, 190)?],
        &ImportMetadata::new(t0),
    )?;

    let query = MarketstackCacheQuery::new(["AAPL"])
        .with_date_from(d1)
        .with_date_to(d1)
        .with_policy(CachePolicy::CacheOnly);
    let query_json = serde_json::to_string(&query)?;
    let decoded_query: MarketstackCacheQuery = serde_json::from_str(&query_json)?;
    let result = dyn_cache.marketstack_eod(&decoded_query)?;

    let result_json = serde_json::to_string(&result)?;
    let decoded_result: CacheResult<MarketstackEodEntry> = serde_json::from_str(&result_json)?;
    assert_that!(&decoded_result, eq(&result));
    assert_that!(decoded_result.records.len(), eq(1));
    Ok(())
}
