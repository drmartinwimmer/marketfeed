//! SQLite-backed cache, persistent non-blocking quota throttler, and bitemporal historical
//! archive for `marketfeed`.

mod cache;
mod coinmarketcap;
mod config;
mod csv_sources;
mod db;
mod error;
mod marketstack;
mod model;
mod oxr;
pub mod protocol;
mod schema;
mod throttle;
mod traits;

pub use cache::SqliteCache;
pub use coinmarketcap::CoinmarketcapUpstream;
pub use config::{
    BackoffStrategy, CacheConfig, CoinmarketcapCacheConfig, MarketstackCacheConfig, OxrCacheConfig,
    QuotaRule, QuotaWindow, ScheduleRule, SqliteStorageConfig, ThrottleConfig,
};
pub use error::CacheError;
pub use marketstack::MarketstackUpstream;
pub use model::{
    CacheGap, CacheResult, CachedRecord, CoverageSpan, DateRange, FetchOutcome, FetchRecord,
    FetchRequestMeta, FreshnessStatus, ImportMetadata, ImportReport, ObservationVersion,
    OxrEndpointKind, ProviderKind, RecordOrigin, RefreshMode, TimeSpan, TimestampRange,
    UpdateReport, UpdateStatus,
};
pub use oxr::OxrUpstream;
pub use protocol::{BatchCacheRequest, BatchCacheResponse};
pub use schema::SchemaMigrator;
pub use traits::{MarketfeedCache, MarketfeedCacheAudit, MarketfeedCacheImport, PrefetchedCache};

#[cfg(test)]
mod tests {
    use googletest::prelude::*;
    use std::fs;
    use std::path::Path;

    #[googletest::test]
    fn verify_msrv_badge_consistency_succeeds() -> Result<(), Box<dyn std::error::Error>> {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let crate_manifest = fs::read_to_string(manifest_dir.join("Cargo.toml"))?;
        let rust_version_line = crate_manifest
            .lines()
            .find(|line| line.trim().starts_with("rust-version"))
            .ok_or("rust-version not found in crate Cargo.toml")?;

        let resolved_line = if rust_version_line
            .trim()
            .starts_with("rust-version.workspace")
        {
            let workspace_manifest = fs::read_to_string(manifest_dir.join("../../Cargo.toml"))?;
            workspace_manifest
                .lines()
                .find(|line| line.trim().starts_with("rust-version"))
                .ok_or("rust-version not found in workspace Cargo.toml")?
                .to_string()
        } else {
            rust_version_line.to_string()
        };

        let rust_version = resolved_line
            .split('=')
            .nth(1)
            .ok_or("Invalid rust-version entry")?
            .trim()
            .trim_matches('"');

        let mut parts = rust_version.split('.');
        let major = parts.next().ok_or("Missing major version component")?;
        let minor = parts.next().ok_or("Missing minor version component")?;
        let badge_target = format!("https://img.shields.io/badge/MSRV-{major}.{minor}%2B-");

        let readme_content = fs::read_to_string(manifest_dir.join("README.md"))?;
        assert_that!(readme_content.contains(&badge_target), is_true());

        let workspace_readme_path = manifest_dir.join("../../README.md");
        if workspace_readme_path.is_file() {
            let workspace_readme = fs::read_to_string(workspace_readme_path)?;
            assert_that!(workspace_readme.contains(&badge_target), is_true());
        }

        Ok(())
    }
}
