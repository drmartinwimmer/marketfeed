mod local;

use crate::command::ResourceOverrides;
use crate::error::CliError;
use chrono::{DateTime, NaiveDate, Utc};
use local::LocalBackend;
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use marketfeed_cache::{
    BatchCacheRequest, BatchCacheResponse, CacheError, CacheResult, DateRange, FetchRecord,
    ImportMetadata, ImportReport, MarketfeedCache, MarketfeedCacheAudit, MarketfeedCacheImport,
    ObservationVersion, OxrEndpointKind, ProviderKind, RefreshMode, TimestampRange, UpdateReport,
};
#[cfg(feature = "remote")]
use marketfeed_client::{ClientSecrets, RemoteCache, RemoteCacheConfig};

/// Controls whether opening a [`CacheBackend`] loads write authentication credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackendAccess {
    ReadOnly,
    ReadWrite,
}

#[cfg(feature = "remote")]
#[derive(Debug)]
enum BackendInner {
    Local(Box<LocalBackend>),
    Remote(RemoteCache),
}

#[cfg(not(feature = "remote"))]
#[derive(Debug)]
struct BackendInner(LocalBackend);

/// Opaque cache backend encapsulating either local embedded SQLite or a remote
/// `marketfeed-server` connection without exposing backend selection to command handlers.
#[derive(Debug)]
pub(crate) struct CacheBackend(BackendInner);

macro_rules! dispatch_cache {
    ($self:expr, $target:ident => $body:expr) => {{
        #[cfg(feature = "remote")]
        {
            match &$self.0 {
                BackendInner::Local(local) => {
                    let $target = &local.cache;
                    $body
                }
                BackendInner::Remote($target) => $body,
            }
        }
        #[cfg(not(feature = "remote"))]
        {
            let $target = &$self.0.0.cache;
            $body
        }
    }};
}

macro_rules! dispatch_cache_mut {
    ($self:expr, $target:ident => $body:expr) => {{
        #[cfg(feature = "remote")]
        {
            match &mut $self.0 {
                BackendInner::Local(local) => {
                    let $target = &mut local.cache;
                    $body
                }
                BackendInner::Remote($target) => $body,
            }
        }
        #[cfg(not(feature = "remote"))]
        {
            let $target = &mut $self.0.0.cache;
            $body
        }
    }};
}

macro_rules! dispatch_update {
    ($self:expr, $target:ident => $body:expr) => {{
        #[cfg(feature = "remote")]
        {
            match &mut $self.0 {
                BackendInner::Local($target) => $body,
                BackendInner::Remote($target) => Ok($body?),
            }
        }
        #[cfg(not(feature = "remote"))]
        {
            let $target = &mut $self.0.0;
            $body
        }
    }};
}

#[cfg(feature = "remote")]
fn open_remote(
    server_url: &str,
    overrides: &ResourceOverrides,
    access: BackendAccess,
) -> Result<RemoteCache, CliError> {
    if overrides.cache_db.is_some() || overrides.cache_config.is_some() {
        return Err(CliError::ConflictingCacheFlags);
    }
    let cfg = RemoteCacheConfig::from_url(server_url)?;
    if access != BackendAccess::ReadWrite {
        return Ok(RemoteCache::new(cfg)?);
    }
    let secrets = match (
        overrides.write_token_file.as_deref(),
        overrides.secrets_file.as_deref(),
    ) {
        (Some(token_path), _) => ClientSecrets::from_token_file(token_path)?,
        (None, Some(secrets_path)) => ClientSecrets::from_path(secrets_path)?,
        (None, None) => ClientSecrets::from_default_path()?,
    };
    Ok(RemoteCache::with_secrets(cfg, secrets)?)
}

impl CacheBackend {
    pub(crate) fn open(
        overrides: &ResourceOverrides,
        access: BackendAccess,
    ) -> Result<Self, CliError> {
        #[cfg(feature = "remote")]
        if let Some(server_url) = overrides.server.as_deref() {
            return Ok(Self(BackendInner::Remote(open_remote(
                server_url, overrides, access,
            )?)));
        }

        #[cfg(feature = "remote")]
        if overrides.write_token_file.is_some() {
            return Err(CliError::WriteTokenRequiresServer);
        }

        let _ = access;
        let local = LocalBackend::open(overrides)?;
        #[cfg(feature = "remote")]
        {
            Ok(Self(BackendInner::Local(Box::new(local))))
        }
        #[cfg(not(feature = "remote"))]
        {
            Ok(Self(BackendInner(local)))
        }
    }

    pub(crate) fn update_marketstack_recent(
        &mut self,
        symbols: &[String],
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        dispatch_update!(self, backend => backend.update_marketstack_recent(symbols, mode))
    }

    pub(crate) fn update_marketstack_history(
        &mut self,
        symbol: &str,
        range: Option<DateRange>,
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        dispatch_update!(self, backend => backend.update_marketstack_history(symbol, range, mode))
    }

    pub(crate) fn update_coinmarketcap(
        &mut self,
        symbols: &[String],
        convert: &[String],
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        dispatch_update!(self, backend => backend.update_coinmarketcap(symbols, convert, mode))
    }

    pub(crate) fn update_oxr_latest(
        &mut self,
        base: &str,
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        dispatch_update!(self, backend => backend.update_oxr_latest(base, mode))
    }

    pub(crate) fn update_oxr_historical(
        &mut self,
        base: &str,
        range: DateRange,
        mode: RefreshMode,
    ) -> Result<UpdateReport, CliError> {
        dispatch_update!(self, backend => backend.update_oxr_historical(base, range, mode))
    }
}

impl MarketfeedCache for CacheBackend {
    fn marketstack_eod(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        dispatch_cache!(self, cache => cache.marketstack_eod(symbol, range, as_of))
    }

    fn coinmarketcap_quotes(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        dispatch_cache!(self, cache => cache.coinmarketcap_quotes(symbol, range, as_of))
    }

    fn oxr_rates(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        dispatch_cache!(self, cache => cache.oxr_rates(base, range, as_of))
    }

    fn xetra_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError> {
        dispatch_cache!(self, cache => cache.xetra_entries(source_key, range, as_of))
    }

    fn investing_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError> {
        dispatch_cache!(self, cache => cache.investing_entries(source_key, range, as_of))
    }

    fn batch_query(&self, request: &BatchCacheRequest) -> Result<BatchCacheResponse, CacheError> {
        dispatch_cache!(self, cache => cache.batch_query(request))
    }
}

impl MarketfeedCacheAudit for CacheBackend {
    fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError> {
        dispatch_cache!(self, cache => cache.list_fetches(provider, limit))
    }

    fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        dispatch_cache!(self, cache => cache.marketstack_observations_for_fetch(fetch_id))
    }

    fn marketstack_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        dispatch_cache!(self, cache => cache.marketstack_observation_history(symbol, date))
    }

    fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        dispatch_cache!(self, cache => cache.coinmarketcap_observations_for_fetch(fetch_id))
    }

    fn coinmarketcap_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        dispatch_cache!(self, cache => cache.coinmarketcap_observation_history(symbol, date))
    }

    fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        dispatch_cache!(self, cache => cache.oxr_observations_for_fetch(fetch_id))
    }

    fn oxr_observation_history(
        &self,
        base: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        dispatch_cache!(self, cache => cache.oxr_observation_history(base, date))
    }

    fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        dispatch_cache!(self, cache => cache.xetra_observations_for_fetch(fetch_id))
    }

    fn xetra_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        dispatch_cache!(self, cache => cache.xetra_observation_history(source_key, date))
    }

    fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        dispatch_cache!(self, cache => cache.investing_observations_for_fetch(fetch_id))
    }

    fn investing_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        dispatch_cache!(self, cache => cache.investing_observation_history(source_key, date))
    }
}

impl MarketfeedCacheImport for CacheBackend {
    fn import_marketstack_eod(
        &mut self,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        dispatch_cache_mut!(self, cache => cache.import_marketstack_eod(entries, metadata))
    }

    fn import_coinmarketcap_quotes(
        &mut self,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        dispatch_cache_mut!(self, cache => cache.import_coinmarketcap_quotes(quotes, metadata))
    }

    fn import_oxr_rates(
        &mut self,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        dispatch_cache_mut!(self, cache => cache.import_oxr_rates(endpoint_kind, rates, metadata))
    }

    fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        dispatch_cache_mut!(self, cache => cache.import_xetra(source_key, entries, metadata))
    }

    fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        dispatch_cache_mut!(self, cache => cache.import_investing(source_key, entries, metadata))
    }
}
