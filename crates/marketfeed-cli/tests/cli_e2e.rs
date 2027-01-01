use googletest::prelude::*;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[googletest::test]
fn run_cli_without_subcommand_and_with_help_succeeds() -> Result<(), Box<dyn std::error::Error>> {
    let bin = env!("CARGO_BIN_EXE_marketfeed");

    let empty = Command::new(bin).output()?;
    assert_that!(empty.status.success(), eq(true));
    assert_that!(String::from_utf8(empty.stdout)?, eq(""));

    let help = Command::new(bin).arg("--help").output()?;
    assert_that!(help.status.success(), eq(true));
    let help_text = String::from_utf8(help.stdout)?;
    assert_that!(&help_text, contains_substring("live"));
    assert_that!(&help_text, contains_substring("parse"));
    Ok(())
}

#[googletest::test]
fn parse_csv_subcommands_output_json_without_loading_broken_default_secrets()
-> Result<(), Box<dyn std::error::Error>> {
    let bin = env!("CARGO_BIN_EXE_marketfeed");
    let temp = TempDir::new()?;

    let xdg_config = temp.path().join("xdg");
    let mf_config = xdg_config.join("marketfeed");
    fs::create_dir_all(&mf_config)?;
    fs::write(mf_config.join("secrets.json"), "{ broken json")?;

    let xetra_path = temp.path().join("ENR.csv");
    fs::write(
        &xetra_path,
        concat!(
            "Xetra;DE000ENER6Y0;\"\";\"\";\"\";\"\";\"\"\n",
            "Date;Open;Close;High;Low;Volume;Volume units\n",
            "04/04/25;42.10;43.50;44.00;41.80;\"1,234,567\";\"28,500\"\n",
        ),
    )?;

    let out = Command::new(bin)
        .env("XDG_CONFIG_HOME", &xdg_config)
        .args(["parse", "xetra", "--file", &xetra_path.to_string_lossy()])
        .output()?;
    assert_that!(out.status.success(), eq(true));
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_that!(parsed.as_array().map(Vec::len), some(eq(1)));

    // Runtime error (missing explicit secrets file) returns exit code 1.
    let err_out = Command::new(bin)
        .args([
            "--secrets-file",
            &temp.path().join("missing.json").to_string_lossy(),
            "live",
            "oxr",
        ])
        .output()?;
    assert_that!(err_out.status.code(), some(eq(1)));
    assert_that!(String::from_utf8(err_out.stdout)?, eq(""));
    assert_that!(
        String::from_utf8(err_out.stderr)?,
        contains_substring("Error:")
    );

    // Usage error returns clap exit code 2.
    let usage_out = Command::new(bin).arg("--nonexistent-flag").output()?;
    assert_that!(usage_out.status.code(), some(eq(2)));
    Ok(())
}

#[cfg(all(feature = "cache", feature = "series"))]
#[googletest::test]
fn run_cache_import_audit_history_series_query_and_validate_end_to_end()
-> Result<(), Box<dyn std::error::Error>> {
    let bin = env!("CARGO_BIN_EXE_marketfeed");
    let temp = TempDir::new()?;
    let db_path = temp.path().join("cache.sqlite");
    let series_path = temp.path().join("series.json");
    let xetra_path = temp.path().join("ENR.csv");
    let oxr_path = temp.path().join("oxr.json");

    fs::write(
        &xetra_path,
        concat!(
            "Xetra;DE000ENER6Y0;\"\";\"\";\"\";\"\";\"\"\n",
            "Date;Open;Close;High;Low;Volume;Volume units\n",
            "04/01/25;100.00;100.00;101.00;99.00;\"1,000\";\"10\"\n",
            "04/02/25;20.00;20.00;21.00;19.00;\"1,000\";\"50\"\n",
        ),
    )?;

    fs::write(
        &oxr_path,
        r#"{
            "disclaimer": "d",
            "license": "l",
            "timestamp": 1743551999,
            "base": "USD",
            "rates": { "EUR": 0.92 }
        }"#,
    )?;

    fs::write(
        &series_path,
        r#"{
            "symbols": [
                { "symbol": "EUR", "base": "EUR" },
                {
                    "symbol": "ENR",
                    "base": "EUR",
                    "day": {
                        "sources": [
                            {
                                "source": { "kind": "xetra", "params": { "source_key": "enr" } }
                            }
                        ],
                        "validator": {
                            "max_daily_change_ratio": 0.5
                        }
                    }
                }
            ]
        }"#,
    )?;

    // 1. Offline cache imports (Xetra + OXR)
    let imp = Command::new(bin)
        .args([
            "--cache-db",
            &db_path.to_string_lossy(),
            "cache",
            "import",
            "xetra",
            "--source-key",
            "enr",
            "--file",
            &xetra_path.to_string_lossy(),
            "--recorded-at",
            "2025-04-03T12:00:00Z",
        ])
        .output()?;
    assert_that!(imp.status.success(), eq(true));
    let imp_json: serde_json::Value = serde_json::from_slice(&imp.stdout)?;
    assert_that!(
        imp_json
            .get("inserted_versions")
            .and_then(serde_json::Value::as_u64),
        some(eq(2))
    );

    let oxr_imp = Command::new(bin)
        .args([
            "--cache-db",
            &db_path.to_string_lossy(),
            "cache",
            "import",
            "oxr",
            "--endpoint-kind",
            "historical",
            "--file",
            &oxr_path.to_string_lossy(),
            "--recorded-at",
            "2025-04-03T12:00:00Z",
        ])
        .output()?;
    assert_that!(oxr_imp.status.success(), eq(true));

    // 1b. Offline cache audit history for OXR
    let oxr_hist = Command::new(bin)
        .args([
            "--cache-db",
            &db_path.to_string_lossy(),
            "cache",
            "audit",
            "history",
            "oxr",
            "--base",
            "USD",
            "--date",
            "2025-04-01",
        ])
        .output()?;
    assert_that!(oxr_hist.status.success(), eq(true));
    let oxr_hist_json: serde_json::Value = serde_json::from_slice(&oxr_hist.stdout)?;
    assert_that!(oxr_hist_json.as_array().map(Vec::len), some(eq(1)));

    // 2. Offline series list (does not require DB)
    let list = Command::new(bin)
        .args([
            "--series-config",
            &series_path.to_string_lossy(),
            "series",
            "list",
        ])
        .output()?;
    assert_that!(list.status.success(), eq(true));
    let list_json: serde_json::Value = serde_json::from_slice(&list.stdout)?;
    assert_that!(list_json.as_array().map(Vec::len), some(eq(2)));

    // 3. Offline series query
    let query = Command::new(bin)
        .args([
            "--cache-db",
            &db_path.to_string_lossy(),
            "--series-config",
            &series_path.to_string_lossy(),
            "--compact",
            "series",
            "query",
            "ENR",
        ])
        .output()?;
    assert_that!(query.status.success(), eq(true));
    let query_stdout = String::from_utf8(query.stdout)?;
    assert_that!(query_stdout.lines().count(), eq(1));
    let query_json: serde_json::Value = serde_json::from_str(&query_stdout)?;
    assert_that!(
        query_json.get("symbol").and_then(serde_json::Value::as_str),
        some(eq("ENR"))
    );

    // 4. Offline series price
    let price = Command::new(bin)
        .args([
            "--cache-db",
            &db_path.to_string_lossy(),
            "--series-config",
            &series_path.to_string_lossy(),
            "series",
            "price",
            "ENR",
            "--date",
            "2025-04-02",
        ])
        .output()?;
    assert_that!(price.status.success(), eq(true));
    let price_json: serde_json::Value = serde_json::from_slice(&price.stdout)?;
    assert_that!(
        price_json.get("value").and_then(serde_json::Value::as_f64),
        some(near(20.0, 1e-9))
    );

    // 5. Validate with --fail-on warning returns exit code 3 (cliff warning on 100 -> 20)
    let val_warn = Command::new(bin)
        .args([
            "--cache-db",
            &db_path.to_string_lossy(),
            "--series-config",
            &series_path.to_string_lossy(),
            "validate",
            "--now",
            "2025-04-03T12:00:00Z",
            "--fail-on",
            "warning",
        ])
        .output()?;
    assert_that!(val_warn.status.code(), some(eq(3)));
    let val_json: serde_json::Value = serde_json::from_slice(&val_warn.stdout)?;
    assert_that!(
        val_json
            .get("diagnostics")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        some(ge(1))
    );

    // 6. Validate with default --fail-on error returns exit code 0 (only warning present)
    let val_ok = Command::new(bin)
        .args([
            "--cache-db",
            &db_path.to_string_lossy(),
            "--series-config",
            &series_path.to_string_lossy(),
            "validate",
            "--now",
            "2025-04-03T12:00:00Z",
        ])
        .output()?;
    assert_that!(val_ok.status.code(), some(eq(0)));
    Ok(())
}

#[cfg(all(feature = "cache", feature = "series", feature = "remote"))]
#[googletest::test]
fn run_remote_server_import_query_audit_series_and_validate_end_to_end()
-> Result<(), Box<dyn std::error::Error>> {
    use marketfeed_cache::{CacheConfig, SqliteCache};
    use marketfeed_server::{CacheServer, ServerConfig};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::sync::mpsc;
    use std::thread;
    use tokio::runtime::Builder;
    use tokio::sync::oneshot;

    let bin = env!("CARGO_BIN_EXE_marketfeed");
    let temp = TempDir::new()?;
    let token_path = temp.path().join("write-token.txt");
    let series_path = temp.path().join("series.json");
    let xetra_path = temp.path().join("ENR.csv");
    fs::write(&token_path, "cli-write-secret\n")?;
    fs::write(
        &xetra_path,
        concat!(
            "Xetra;DE000ENER6Y0;\"\";\"\";\"\";\"\";\"\"\n",
            "Date;Open;Close;High;Low;Volume;Volume units\n",
            "04/01/25;100.00;100.00;101.00;99.00;\"1,000\";\"10\"\n",
            "04/02/25;20.00;20.00;21.00;19.00;\"1,000\";\"50\"\n",
        ),
    )?;
    fs::write(
        &series_path,
        r#"{
            "symbols": [
                { "symbol": "EUR", "base": "EUR" },
                {
                    "symbol": "ENR",
                    "base": "EUR",
                    "day": {
                        "sources": [
                            { "source": { "kind": "xetra", "params": { "source_key": "enr" } } }
                        ],
                        "validator": { "max_daily_change_ratio": 0.5 }
                    }
                }
            ]
        }"#,
    )?;

    let cache = SqliteCache::open_in_memory(CacheConfig::default())?;
    let cfg = ServerConfig::new(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
        .with_write_token("cli-write-secret")?;
    let server = CacheServer::new(cache, cfg)?;
    let (addr_tx, addr_rx) = mpsc::channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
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
                        // Teardown triggered.
                    }
                })
                .await
            {
                // Listener stopped.
            }
        });
    });
    let server_url = format!("http://{}", addr_rx.recv()?);

    // 1. Conflicting --server and --cache-db fails fast.
    let conflict = Command::new(bin)
        .args([
            "--server",
            &server_url,
            "--cache-db",
            &temp.path().join("local.sqlite").to_string_lossy(),
            "cache",
            "query",
            "xetra",
            "--source-key",
            "enr",
        ])
        .output()?;
    assert_that!(conflict.status.code(), some(eq(1)));

    // 2. Remote import without write token (and with empty XDG_CONFIG_HOME) is rejected (401 -> exit code 1).
    let empty_xdg = temp.path().join("empty-xdg");
    fs::create_dir_all(&empty_xdg)?;
    let unauth_imp = Command::new(bin)
        .env("XDG_CONFIG_HOME", &empty_xdg)
        .args([
            "--server",
            &server_url,
            "cache",
            "import",
            "xetra",
            "--source-key",
            "enr",
            "--file",
            &xetra_path.to_string_lossy(),
            "--recorded-at",
            "2025-04-03T12:00:00Z",
        ])
        .output()?;
    assert_that!(unauth_imp.status.code(), some(eq(1)));

    // 2b. Remote import authorizes automatically via default secrets.json (`server_write_token`).
    let xdg_with_secrets = temp.path().join("xdg-secrets");
    let mf_secrets_dir = xdg_with_secrets.join("marketfeed");
    fs::create_dir_all(&mf_secrets_dir)?;
    fs::write(
        mf_secrets_dir.join("secrets.json"),
        r#"{"server_write_token": "cli-write-secret"}"#,
    )?;
    let default_secret_imp = Command::new(bin)
        .env("XDG_CONFIG_HOME", &xdg_with_secrets)
        .args([
            "--server",
            &server_url,
            "cache",
            "import",
            "xetra",
            "--source-key",
            "enr",
            "--file",
            &xetra_path.to_string_lossy(),
            "--recorded-at",
            "2025-04-03T12:00:00Z",
        ])
        .output()?;
    assert_that!(default_secret_imp.status.success(), eq(true));

    // 3. Remote import with explicit --write-token-file also succeeds (idempotent deduplication).
    let auth_imp = Command::new(bin)
        .env("XDG_CONFIG_HOME", &empty_xdg)
        .args([
            "--server",
            &server_url,
            "--write-token-file",
            &token_path.to_string_lossy(),
            "cache",
            "import",
            "xetra",
            "--source-key",
            "enr",
            "--file",
            &xetra_path.to_string_lossy(),
            "--recorded-at",
            "2025-04-03T12:00:00Z",
        ])
        .output()?;
    assert_that!(auth_imp.status.success(), eq(true));
    let imp_json: serde_json::Value = serde_json::from_slice(&auth_imp.stdout)?;
    assert_that!(
        imp_json
            .get("deduplicated_records")
            .and_then(serde_json::Value::as_u64),
        some(eq(2))
    );

    // 4. Remote read-only query, audit, series price, and validate work without write token.
    let query = Command::new(bin)
        .args([
            "--server",
            &server_url,
            "cache",
            "query",
            "xetra",
            "--source-key",
            "enr",
        ])
        .output()?;
    assert_that!(query.status.success(), eq(true));
    let query_json: serde_json::Value = serde_json::from_slice(&query.stdout)?;
    assert_that!(
        query_json
            .get("records")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len),
        some(eq(2))
    );

    let audit = Command::new(bin)
        .args(["--server", &server_url, "cache", "audit", "fetches"])
        .output()?;
    assert_that!(audit.status.success(), eq(true));
    let audit_json: serde_json::Value = serde_json::from_slice(&audit.stdout)?;
    assert_that!(audit_json.as_array().map(Vec::len), some(eq(2)));

    let val = Command::new(bin)
        .args([
            "--server",
            &server_url,
            "--series-config",
            &series_path.to_string_lossy(),
            "validate",
            "--now",
            "2025-04-03T12:00:00Z",
            "--fail-on",
            "warning",
        ])
        .output()?;
    assert_that!(val.status.code(), some(eq(3)));

    if shutdown_tx.send(()).is_err() {
        // Already exited.
    }
    if join.join().is_err() {
        // Ignore teardown join failure.
    }
    Ok(())
}
