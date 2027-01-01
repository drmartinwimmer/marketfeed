use crate::cache::SqliteCache;
use crate::error::CacheError;
use crate::model::{
    CacheResult, DateRange, FetchRecord, ImportMetadata, ImportReport, ObservationVersion,
    OxrEndpointKind, ProviderKind, TimestampRange,
};
use crate::protocol::{BatchCacheRequest, BatchCacheResponse};
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;

/// Concise backend-agnostic read interface implemented by [`crate::SqliteCache`] and remote HTTP
/// clients targeting `marketfeed-server`.
///
/// Read operations never perform live upstream fetches or mutate cache state.
pub trait MarketfeedCache {
    /// Queries cached Marketstack EOD records for `symbol`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn marketstack_eod(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError>;

    /// Queries cached CoinMarketCap quote snapshots for `symbol`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn coinmarketcap_quotes(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError>;

    /// Queries cached OpenExchangeRates snapshots for `base` currency.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn oxr_rates(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<OxrRates>, CacheError>;

    /// Queries imported Deutsche Börse / Xetra records for `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn xetra_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError>;

    /// Queries imported Investing.com records for `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input or storage/decoding failures.
    fn investing_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError>;

    /// Executes a batched multi-provider read query.
    ///
    /// The default implementation delegates to the single-key methods; remote cache clients
    /// override this to fulfill multi-symbol workloads in a single network round-trip.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if any requested key fails validation or retrieval.
    fn batch_query(&self, request: &BatchCacheRequest) -> Result<BatchCacheResponse, CacheError> {
        let mut response = BatchCacheResponse::default();
        for symbol in &request.marketstack_symbols {
            let res = self.marketstack_eod(symbol, request.date_range, request.as_of)?;
            response.marketstack.insert(symbol.clone(), res);
        }
        for symbol in &request.coinmarketcap_symbols {
            let res = self.coinmarketcap_quotes(symbol, request.timestamp_range, request.as_of)?;
            response.coinmarketcap.insert(symbol.clone(), res);
        }
        for base in &request.oxr_bases {
            let res = self.oxr_rates(base, request.date_range, request.as_of)?;
            response.oxr.insert(base.clone(), res);
        }
        for key in &request.xetra_source_keys {
            let res = self.xetra_entries(key, request.date_range, request.as_of)?;
            response.xetra.insert(key.clone(), res);
        }
        for key in &request.investing_source_keys {
            let res = self.investing_entries(key, request.date_range, request.as_of)?;
            response.investing.insert(key.clone(), res);
        }
        Ok(response)
    }
}

impl<C: MarketfeedCache + ?Sized> MarketfeedCache for &C {
    fn marketstack_eod(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        (**self).marketstack_eod(symbol, range, as_of)
    }

    fn coinmarketcap_quotes(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        (**self).coinmarketcap_quotes(symbol, range, as_of)
    }

    fn oxr_rates(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        (**self).oxr_rates(base, range, as_of)
    }

    fn xetra_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError> {
        (**self).xetra_entries(source_key, range, as_of)
    }

    fn investing_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError> {
        (**self).investing_entries(source_key, range, as_of)
    }

    fn batch_query(&self, request: &BatchCacheRequest) -> Result<BatchCacheResponse, CacheError> {
        (**self).batch_query(request)
    }
}

/// Backend-agnostic read-only audit query interface implemented by [`crate::SqliteCache`] and
/// remote cache clients targeting `marketfeed-server`.
pub trait MarketfeedCacheAudit {
    /// Lists immutable fetch and import audit records, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on storage, decoding, or remote failures.
    fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError>;

    /// Lists all Marketstack observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on storage, decoding, or remote failures.
    fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError>;

    /// Lists the full bitemporal version history for a Marketstack `(symbol, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, storage, decoding, or remote failures.
    fn marketstack_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError>;

    /// Lists all CoinMarketCap observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on storage, decoding, or remote failures.
    fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError>;

    /// Lists the full bitemporal version history for CoinMarketCap `(symbol, date)` (UTC date).
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, storage, decoding, or remote failures.
    fn coinmarketcap_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError>;

    /// Lists all OpenExchangeRates observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on storage, decoding, or remote failures.
    fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError>;

    /// Lists the full bitemporal version history for OpenExchangeRates `(base, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, storage, decoding, or remote failures.
    fn oxr_observation_history(
        &self,
        base: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError>;

    /// Lists all Xetra observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on storage, decoding, or remote failures.
    fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError>;

    /// Lists the full bitemporal version history for Xetra `(source_key, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, storage, decoding, or remote failures.
    fn xetra_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError>;

    /// Lists all Investing.com observations linked to `fetch_id`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on storage, decoding, or remote failures.
    fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError>;

    /// Lists the full bitemporal version history for Investing.com `(source_key, date)`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid input, storage, decoding, or remote failures.
    fn investing_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError>;
}

/// Backend-agnostic idempotent historical import interface implemented by [`crate::SqliteCache`]
/// and remote cache clients targeting `marketfeed-server`.
pub trait MarketfeedCacheImport {
    /// Imports pre-existing Marketstack EOD entries idempotently with zero quota cost.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on serialization, storage, authorization, or remote failures.
    fn import_marketstack_eod(
        &mut self,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports pre-existing CoinMarketCap quotes idempotently with zero quota cost.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on serialization, storage, authorization, or remote failures.
    fn import_coinmarketcap_quotes(
        &mut self,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports pre-existing OpenExchangeRates snapshots idempotently with zero quota cost.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid timestamps, serialization, storage, authorization, or
    /// remote failures.
    fn import_oxr_rates(
        &mut self,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports Xetra CSV entries under an opaque `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid key, serialization, storage, authorization, or remote
    /// failures.
    fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;

    /// Imports Investing.com CSV entries under an opaque `source_key`.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] on invalid key, serialization, storage, authorization, or remote
    /// failures.
    fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError>;
}

/// In-memory read-through cache populated from a single [`MarketfeedCache::batch_query`] call.
///
/// Queries matching the prefetched range and `as_of` cutoff are served directly from memory;
/// any unprefetched key or differing query scope falls back transparently to `inner`.
#[derive(Debug)]
pub struct PrefetchedCache<'a, C> {
    inner: &'a C,
    prefetched: BatchCacheResponse,
    date_range: Option<DateRange>,
    timestamp_range: Option<TimestampRange>,
    as_of: Option<DateTime<Utc>>,
}

impl<'a, C: MarketfeedCache> PrefetchedCache<'a, C> {
    /// Executes one [`MarketfeedCache::batch_query`] against `inner` and wraps the result.
    ///
    /// # Errors
    ///
    /// Returns [`CacheError`] if the underlying batch query fails.
    pub fn prefetch(inner: &'a C, request: &BatchCacheRequest) -> Result<Self, CacheError> {
        let prefetched = if request.is_empty() {
            BatchCacheResponse::default()
        } else {
            inner.batch_query(request)?
        };
        Ok(Self {
            inner,
            prefetched,
            date_range: request.date_range,
            timestamp_range: request.timestamp_range,
            as_of: request.as_of,
        })
    }
}

impl<C: MarketfeedCache> MarketfeedCache for PrefetchedCache<'_, C> {
    fn marketstack_eod(
        &self,
        symbol: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<MarketstackEodEntry>, CacheError> {
        if range == self.date_range
            && as_of == self.as_of
            && let Some(cached) = self.prefetched.marketstack.get(symbol)
        {
            return Ok(cached.clone());
        }
        self.inner.marketstack_eod(symbol, range, as_of)
    }

    fn coinmarketcap_quotes(
        &self,
        symbol: &str,
        range: Option<TimestampRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<CoinmarketcapAssetQuote>, CacheError> {
        if range == self.timestamp_range
            && as_of == self.as_of
            && let Some(cached) = self.prefetched.coinmarketcap.get(symbol)
        {
            return Ok(cached.clone());
        }
        self.inner.coinmarketcap_quotes(symbol, range, as_of)
    }

    fn oxr_rates(
        &self,
        base: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<OxrRates>, CacheError> {
        if range == self.date_range
            && as_of == self.as_of
            && let Some(cached) = self.prefetched.oxr.get(base)
        {
            return Ok(cached.clone());
        }
        self.inner.oxr_rates(base, range, as_of)
    }

    fn xetra_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<XetraEntry>, CacheError> {
        if range == self.date_range
            && as_of == self.as_of
            && let Some(cached) = self.prefetched.xetra.get(source_key)
        {
            return Ok(cached.clone());
        }
        self.inner.xetra_entries(source_key, range, as_of)
    }

    fn investing_entries(
        &self,
        source_key: &str,
        range: Option<DateRange>,
        as_of: Option<DateTime<Utc>>,
    ) -> Result<CacheResult<InvestingEntry>, CacheError> {
        if range == self.date_range
            && as_of == self.as_of
            && let Some(cached) = self.prefetched.investing.get(source_key)
        {
            return Ok(cached.clone());
        }
        self.inner.investing_entries(source_key, range, as_of)
    }
}

impl MarketfeedCacheAudit for SqliteCache {
    fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError> {
        Self::list_fetches(self, provider, limit)
    }

    fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        Self::marketstack_observations_for_fetch(self, fetch_id)
    }

    fn marketstack_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        Self::marketstack_observation_history(self, symbol, date)
    }

    fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        Self::coinmarketcap_observations_for_fetch(self, fetch_id)
    }

    fn coinmarketcap_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        Self::coinmarketcap_observation_history(self, symbol, date)
    }

    fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        Self::oxr_observations_for_fetch(self, fetch_id)
    }

    fn oxr_observation_history(
        &self,
        base: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        Self::oxr_observation_history(self, base, date)
    }

    fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        Self::xetra_observations_for_fetch(self, fetch_id)
    }

    fn xetra_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        Self::xetra_observation_history(self, source_key, date)
    }

    fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        Self::investing_observations_for_fetch(self, fetch_id)
    }

    fn investing_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        Self::investing_observation_history(self, source_key, date)
    }
}

impl MarketfeedCacheImport for SqliteCache {
    fn import_marketstack_eod(
        &mut self,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        Self::import_marketstack_eod(self, entries, metadata)
    }

    fn import_coinmarketcap_quotes(
        &mut self,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        Self::import_coinmarketcap_quotes(self, quotes, metadata)
    }

    fn import_oxr_rates(
        &mut self,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        Self::import_oxr_rates(self, endpoint_kind, rates, metadata)
    }

    fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        Self::import_xetra(self, source_key, entries, metadata)
    }

    fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        Self::import_investing(self, source_key, entries, metadata)
    }
}
