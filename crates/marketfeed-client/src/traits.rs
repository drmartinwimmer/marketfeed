use crate::client::{AuthMode, RemoteCache};
use chrono::NaiveDate;
use marketfeed::coinmarketcap::CoinmarketcapAssetQuote;
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::MarketstackEodEntry;
use marketfeed::oxr::OxrRates;
use marketfeed::xetra::XetraEntry;
use marketfeed_cache::protocol::{
    FetchObservationsRequest, ImportCoinmarketcapRequest, ImportInvestingRequest,
    ImportMarketstackRequest, ImportOxrRequest, ImportXetraRequest, ListFetchesRequest,
    ObservationHistoryRequest, ProtocolRoutes,
};
use marketfeed_cache::{
    CacheError, FetchRecord, ImportMetadata, ImportReport, MarketfeedCacheAudit,
    MarketfeedCacheImport, ObservationVersion, OxrEndpointKind, ProviderKind,
};

impl MarketfeedCacheAudit for RemoteCache {
    fn list_fetches(
        &self,
        provider: Option<ProviderKind>,
        limit: Option<u32>,
    ) -> Result<Vec<FetchRecord>, CacheError> {
        let body = ListFetchesRequest { provider, limit };
        Ok(self.post_json(ProtocolRoutes::AUDIT_FETCHES, &body, AuthMode::PublicRead)?)
    }

    fn marketstack_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        let body = FetchObservationsRequest { fetch_id };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_FETCH_MARKETSTACK,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn marketstack_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<MarketstackEodEntry>>, CacheError> {
        let body = ObservationHistoryRequest {
            key: symbol.to_string(),
            date,
        };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_HISTORY_MARKETSTACK,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn coinmarketcap_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        let body = FetchObservationsRequest { fetch_id };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_FETCH_COINMARKETCAP,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn coinmarketcap_observation_history(
        &self,
        symbol: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<CoinmarketcapAssetQuote>>, CacheError> {
        let body = ObservationHistoryRequest {
            key: symbol.to_string(),
            date,
        };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_HISTORY_COINMARKETCAP,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn oxr_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        let body = FetchObservationsRequest { fetch_id };
        Ok(self.post_json(ProtocolRoutes::AUDIT_FETCH_OXR, &body, AuthMode::PublicRead)?)
    }

    fn oxr_observation_history(
        &self,
        base: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<OxrRates>>, CacheError> {
        let body = ObservationHistoryRequest {
            key: base.to_string(),
            date,
        };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_HISTORY_OXR,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn xetra_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        let body = FetchObservationsRequest { fetch_id };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_FETCH_XETRA,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn xetra_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<XetraEntry>>, CacheError> {
        let body = ObservationHistoryRequest {
            key: source_key.to_string(),
            date,
        };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_HISTORY_XETRA,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn investing_observations_for_fetch(
        &self,
        fetch_id: i64,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        let body = FetchObservationsRequest { fetch_id };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_FETCH_INVESTING,
            &body,
            AuthMode::PublicRead,
        )?)
    }

    fn investing_observation_history(
        &self,
        source_key: &str,
        date: NaiveDate,
    ) -> Result<Vec<ObservationVersion<InvestingEntry>>, CacheError> {
        let body = ObservationHistoryRequest {
            key: source_key.to_string(),
            date,
        };
        Ok(self.post_json(
            ProtocolRoutes::AUDIT_HISTORY_INVESTING,
            &body,
            AuthMode::PublicRead,
        )?)
    }
}

impl MarketfeedCacheImport for RemoteCache {
    fn import_marketstack_eod(
        &mut self,
        entries: &[MarketstackEodEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let body = ImportMarketstackRequest {
            entries: entries.to_vec(),
            metadata: metadata.clone(),
        };
        Ok(self.post_json(
            ProtocolRoutes::IMPORT_MARKETSTACK,
            &body,
            AuthMode::BearerWrite,
        )?)
    }

    fn import_coinmarketcap_quotes(
        &mut self,
        quotes: &[CoinmarketcapAssetQuote],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let body = ImportCoinmarketcapRequest {
            quotes: quotes.to_vec(),
            metadata: metadata.clone(),
        };
        Ok(self.post_json(
            ProtocolRoutes::IMPORT_COINMARKETCAP,
            &body,
            AuthMode::BearerWrite,
        )?)
    }

    fn import_oxr_rates(
        &mut self,
        endpoint_kind: OxrEndpointKind,
        rates: &[OxrRates],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let body = ImportOxrRequest {
            endpoint_kind,
            rates: rates.to_vec(),
            metadata: metadata.clone(),
        };
        Ok(self.post_json(ProtocolRoutes::IMPORT_OXR, &body, AuthMode::BearerWrite)?)
    }

    fn import_xetra(
        &mut self,
        source_key: &str,
        entries: &[XetraEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let body = ImportXetraRequest {
            source_key: source_key.to_string(),
            entries: entries.to_vec(),
            metadata: metadata.clone(),
        };
        Ok(self.post_json(ProtocolRoutes::IMPORT_XETRA, &body, AuthMode::BearerWrite)?)
    }

    fn import_investing(
        &mut self,
        source_key: &str,
        entries: &[InvestingEntry],
        metadata: &ImportMetadata,
    ) -> Result<ImportReport, CacheError> {
        let body = ImportInvestingRequest {
            source_key: source_key.to_string(),
            entries: entries.to_vec(),
            metadata: metadata.clone(),
        };
        Ok(self.post_json(
            ProtocolRoutes::IMPORT_INVESTING,
            &body,
            AuthMode::BearerWrite,
        )?)
    }
}
