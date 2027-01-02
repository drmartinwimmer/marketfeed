use crate::auth::WriteAuth;
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use marketfeed::coinmarketcap::{CoinmarketcapAssetQuote, CoinmarketcapClient, CoinmarketcapError};
use marketfeed::investing::InvestingEntry;
use marketfeed::marketstack::{MarketstackClient, MarketstackEodEntry, MarketstackError};
use marketfeed::oxr::{OxrClient, OxrError, OxrRates};
use marketfeed::secrets::MarketfeedSecrets;
use marketfeed::xetra::XetraEntry;
use marketfeed_cache::protocol::{
    CoinmarketcapQueryRequest, CsvQueryRequest, FetchObservationsRequest, HealthResponse,
    ImportCoinmarketcapRequest, ImportInvestingRequest, ImportMarketstackRequest, ImportOxrRequest,
    ImportXetraRequest, ListFetchesRequest, MarketstackQueryRequest, ObservationHistoryRequest,
    OxrQueryRequest, ProtocolRoutes, ServerErrorCode, ServerErrorResponse,
    UpdateCoinmarketcapRequest, UpdateMarketstackHistoryRequest, UpdateMarketstackRecentRequest,
    UpdateOxrHistoricalRequest, UpdateOxrLatestRequest,
};
use marketfeed_cache::{
    BatchCacheRequest, BatchCacheResponse, CacheError, CacheResult, FetchRecord, ImportReport,
    MarketfeedCache, MarketfeedCacheAudit, MarketfeedCacheImport, ObservationVersion, SqliteCache,
    UpdateReport,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::{Arc, Mutex};
use tokio::task;

/// Shared runtime state held by the Axum router.
#[derive(Debug, Clone)]
pub(crate) struct ServerState {
    pub(crate) cache: Arc<Mutex<SqliteCache>>,
    pub(crate) auth: WriteAuth,
    pub(crate) secrets: Arc<MarketfeedSecrets>,
}

/// Structured HTTP error serialized as [`ServerErrorResponse`] JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub(crate) status: StatusCode,
    pub(crate) body: ServerErrorResponse,
}

impl ApiError {
    pub(crate) fn new(
        status: StatusCode,
        code: ServerErrorCode,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            body: ServerErrorResponse {
                code,
                message: message.into(),
            },
        }
    }

    pub(crate) fn upstream(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_GATEWAY,
            ServerErrorCode::UpstreamError,
            message,
        )
    }

    pub(crate) fn from_cache(err: CacheError) -> Self {
        match err {
            CacheError::InvalidInput { .. }
            | CacheError::InvalidDateRange { .. }
            | CacheError::InvalidTimestampRange { .. } => Self::new(
                StatusCode::BAD_REQUEST,
                ServerErrorCode::BadRequest,
                err.to_string(),
            ),
            CacheError::Marketstack(_) | CacheError::Coinmarketcap(_) | CacheError::Oxr(_) => {
                tracing::warn!(error = %err, "upstream market data provider error");
                Self::upstream(err.to_string())
            }
            _ => {
                tracing::error!(error = %err, "cache operation failed");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ServerErrorCode::InternalError,
                    err.to_string(),
                )
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}

/// JSON request extractor that formats rejections as structured [`ServerErrorResponse`] JSON.
pub(crate) struct ApiJson<T>(pub(crate) T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => {
                let status = match &rejection {
                    JsonRejection::BytesRejection(_) => StatusCode::PAYLOAD_TOO_LARGE,
                    _ => StatusCode::BAD_REQUEST,
                };
                Err(ApiError::new(
                    status,
                    ServerErrorCode::BadRequest,
                    rejection.body_text(),
                ))
            }
        }
    }
}

async fn run_blocking<T, F>(state: ServerState, f: F) -> Result<Json<T>, ApiError>
where
    T: Serialize + Send + 'static,
    F: FnOnce(&mut SqliteCache, &MarketfeedSecrets) -> Result<T, ApiError> + Send + 'static,
{
    let outcome = task::spawn_blocking(move || {
        let mut guard = state.cache.lock().map_err(|err| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                ServerErrorCode::InternalError,
                format!("cache lock poisoned: {err}"),
            )
        })?;
        f(&mut guard, &state.secrets)
    })
    .await
    .map_err(|join_err| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ServerErrorCode::InternalError,
            format!("blocking worker failed: {join_err}"),
        )
    })??;
    Ok(Json(outcome))
}

fn marketstack_client(secrets: &MarketfeedSecrets) -> Result<MarketstackClient, ApiError> {
    let key = secrets
        .marketstack_access_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| ApiError::upstream(MarketstackError::MissingAccessKey.to_string()))?;
    MarketstackClient::new(key).map_err(|err| ApiError::upstream(err.to_string()))
}

fn coinmarketcap_client(secrets: &MarketfeedSecrets) -> Result<CoinmarketcapClient, ApiError> {
    let key = secrets
        .coinmarketcap_api_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| ApiError::upstream(CoinmarketcapError::MissingApiKey.to_string()))?;
    CoinmarketcapClient::new(key).map_err(|err| ApiError::upstream(err.to_string()))
}

fn oxr_client(secrets: &MarketfeedSecrets) -> Result<OxrClient, ApiError> {
    let app_id = secrets
        .oxr_app_id
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| ApiError::upstream(OxrError::MissingAppId.to_string()))?;
    OxrClient::new(app_id).map_err(|err| ApiError::upstream(err.to_string()))
}

pub(crate) async fn health(State(state): State<ServerState>) -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
        api_version: ProtocolRoutes::API_VERSION.to_string(),
        writes_enabled: state.auth.writes_enabled(),
    })
}

pub(crate) async fn not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        ServerErrorCode::NotFound,
        "unknown route",
    )
}

pub(crate) async fn query_marketstack(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<MarketstackQueryRequest>,
) -> Result<Json<CacheResult<MarketstackEodEntry>>, ApiError> {
    run_blocking(state, move |cache, _| {
        cache
            .marketstack_eod(&req.symbol, req.range, req.as_of)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn query_coinmarketcap(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<CoinmarketcapQueryRequest>,
) -> Result<Json<CacheResult<CoinmarketcapAssetQuote>>, ApiError> {
    run_blocking(state, move |cache, _| {
        cache
            .coinmarketcap_quotes(&req.symbol, req.range, req.as_of)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn query_oxr(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<OxrQueryRequest>,
) -> Result<Json<CacheResult<OxrRates>>, ApiError> {
    run_blocking(state, move |cache, _| {
        cache
            .oxr_rates(&req.base, req.range, req.as_of)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn query_xetra(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<CsvQueryRequest>,
) -> Result<Json<CacheResult<XetraEntry>>, ApiError> {
    run_blocking(state, move |cache, _| {
        cache
            .xetra_entries(&req.source_key, req.range, req.as_of)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn query_investing(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<CsvQueryRequest>,
) -> Result<Json<CacheResult<InvestingEntry>>, ApiError> {
    run_blocking(state, move |cache, _| {
        cache
            .investing_entries(&req.source_key, req.range, req.as_of)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn query_batch(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<BatchCacheRequest>,
) -> Result<Json<BatchCacheResponse>, ApiError> {
    run_blocking(state, move |cache, _| {
        cache.batch_query(&req).map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_fetches(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ListFetchesRequest>,
) -> Result<Json<Vec<FetchRecord>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::list_fetches(cache, req.provider, req.limit)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_fetch_marketstack(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<FetchObservationsRequest>,
) -> Result<Json<Vec<ObservationVersion<MarketstackEodEntry>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::marketstack_observations_for_fetch(cache, req.fetch_id)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_fetch_coinmarketcap(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<FetchObservationsRequest>,
) -> Result<Json<Vec<ObservationVersion<CoinmarketcapAssetQuote>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::coinmarketcap_observations_for_fetch(cache, req.fetch_id)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_fetch_oxr(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<FetchObservationsRequest>,
) -> Result<Json<Vec<ObservationVersion<OxrRates>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::oxr_observations_for_fetch(cache, req.fetch_id)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_fetch_xetra(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<FetchObservationsRequest>,
) -> Result<Json<Vec<ObservationVersion<XetraEntry>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::xetra_observations_for_fetch(cache, req.fetch_id)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_fetch_investing(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<FetchObservationsRequest>,
) -> Result<Json<Vec<ObservationVersion<InvestingEntry>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::investing_observations_for_fetch(cache, req.fetch_id)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_history_marketstack(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ObservationHistoryRequest>,
) -> Result<Json<Vec<ObservationVersion<MarketstackEodEntry>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::marketstack_observation_history(cache, &req.key, req.date)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_history_coinmarketcap(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ObservationHistoryRequest>,
) -> Result<Json<Vec<ObservationVersion<CoinmarketcapAssetQuote>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::coinmarketcap_observation_history(cache, &req.key, req.date)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_history_oxr(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ObservationHistoryRequest>,
) -> Result<Json<Vec<ObservationVersion<OxrRates>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::oxr_observation_history(cache, &req.key, req.date)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_history_xetra(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ObservationHistoryRequest>,
) -> Result<Json<Vec<ObservationVersion<XetraEntry>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::xetra_observation_history(cache, &req.key, req.date)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn audit_history_investing(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ObservationHistoryRequest>,
) -> Result<Json<Vec<ObservationVersion<InvestingEntry>>>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheAudit::investing_observation_history(cache, &req.key, req.date)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn import_marketstack(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ImportMarketstackRequest>,
) -> Result<Json<ImportReport>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheImport::import_marketstack_eod(cache, &req.entries, &req.metadata)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn import_coinmarketcap(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ImportCoinmarketcapRequest>,
) -> Result<Json<ImportReport>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheImport::import_coinmarketcap_quotes(cache, &req.quotes, &req.metadata)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn import_oxr(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ImportOxrRequest>,
) -> Result<Json<ImportReport>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheImport::import_oxr_rates(cache, req.endpoint_kind, &req.rates, &req.metadata)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn import_xetra(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ImportXetraRequest>,
) -> Result<Json<ImportReport>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheImport::import_xetra(cache, &req.source_key, &req.entries, &req.metadata)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn import_investing(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<ImportInvestingRequest>,
) -> Result<Json<ImportReport>, ApiError> {
    run_blocking(state, move |cache, _| {
        MarketfeedCacheImport::import_investing(cache, &req.source_key, &req.entries, &req.metadata)
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn update_marketstack_recent(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<UpdateMarketstackRecentRequest>,
) -> Result<Json<UpdateReport>, ApiError> {
    run_blocking(state, move |cache, secrets| {
        let client = marketstack_client(secrets)?;
        cache
            .update_marketstack_recent(&client, &req.symbols, req.mode, Utc::now())
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn update_marketstack_history(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<UpdateMarketstackHistoryRequest>,
) -> Result<Json<UpdateReport>, ApiError> {
    run_blocking(state, move |cache, secrets| {
        let client = marketstack_client(secrets)?;
        cache
            .update_marketstack_history(&client, &req.symbol, req.range, req.mode, Utc::now())
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn update_coinmarketcap(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<UpdateCoinmarketcapRequest>,
) -> Result<Json<UpdateReport>, ApiError> {
    run_blocking(state, move |cache, secrets| {
        let client = coinmarketcap_client(secrets)?;
        cache
            .update_coinmarketcap(&client, &req.symbols, &req.convert, req.mode, Utc::now())
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn update_oxr_latest(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<UpdateOxrLatestRequest>,
) -> Result<Json<UpdateReport>, ApiError> {
    run_blocking(state, move |cache, secrets| {
        let client = oxr_client(secrets)?;
        cache
            .update_oxr_latest(&client, &req.base, req.mode, Utc::now())
            .map_err(ApiError::from_cache)
    })
    .await
}

pub(crate) async fn update_oxr_historical(
    State(state): State<ServerState>,
    ApiJson(req): ApiJson<UpdateOxrHistoricalRequest>,
) -> Result<Json<UpdateReport>, ApiError> {
    run_blocking(state, move |cache, secrets| {
        let client = oxr_client(secrets)?;
        cache
            .update_oxr_historical(&client, &req.base, req.range, req.mode, Utc::now())
            .map_err(ApiError::from_cache)
    })
    .await
}
