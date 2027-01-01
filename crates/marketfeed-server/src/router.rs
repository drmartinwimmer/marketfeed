use crate::auth::require_write_auth;
use crate::handlers::{
    ServerState, audit_fetch_coinmarketcap, audit_fetch_investing, audit_fetch_marketstack,
    audit_fetch_oxr, audit_fetch_xetra, audit_fetches, audit_history_coinmarketcap,
    audit_history_investing, audit_history_marketstack, audit_history_oxr, audit_history_xetra,
    health, import_coinmarketcap, import_investing, import_marketstack, import_oxr, import_xetra,
    not_found, query_batch, query_coinmarketcap, query_investing, query_marketstack, query_oxr,
    query_xetra, update_coinmarketcap, update_marketstack_history, update_marketstack_recent,
    update_oxr_historical, update_oxr_latest,
};
use crate::logging::log_request;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::{Router, middleware};

/// Constructs the configured [`Router`] separating open read routes from bearer-authenticated
/// write routes with request logging and bounded body sizes.
pub(crate) fn build_router(state: ServerState, max_body_bytes: usize) -> Router {
    // Literal paths keep HTTP endpoints statically discoverable by `api-manifest`; unit tests
    // assert exact parity with `marketfeed_cache::protocol::ProtocolRoutes`.
    let read_routes = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/cache/query/marketstack", post(query_marketstack))
        .route("/v1/cache/query/coinmarketcap", post(query_coinmarketcap))
        .route("/v1/cache/query/oxr", post(query_oxr))
        .route("/v1/cache/query/xetra", post(query_xetra))
        .route("/v1/cache/query/investing", post(query_investing))
        .route("/v1/cache/batch", post(query_batch))
        .route("/v1/audit/fetches", post(audit_fetches))
        .route("/v1/audit/fetch/marketstack", post(audit_fetch_marketstack))
        .route(
            "/v1/audit/fetch/coinmarketcap",
            post(audit_fetch_coinmarketcap),
        )
        .route("/v1/audit/fetch/oxr", post(audit_fetch_oxr))
        .route("/v1/audit/fetch/xetra", post(audit_fetch_xetra))
        .route("/v1/audit/fetch/investing", post(audit_fetch_investing))
        .route(
            "/v1/audit/history/marketstack",
            post(audit_history_marketstack),
        )
        .route(
            "/v1/audit/history/coinmarketcap",
            post(audit_history_coinmarketcap),
        )
        .route("/v1/audit/history/oxr", post(audit_history_oxr))
        .route("/v1/audit/history/xetra", post(audit_history_xetra))
        .route("/v1/audit/history/investing", post(audit_history_investing));

    let write_routes = Router::new()
        .route("/v1/import/marketstack", post(import_marketstack))
        .route("/v1/import/coinmarketcap", post(import_coinmarketcap))
        .route("/v1/import/oxr", post(import_oxr))
        .route("/v1/import/xetra", post(import_xetra))
        .route("/v1/import/investing", post(import_investing))
        .route(
            "/v1/update/marketstack-recent",
            post(update_marketstack_recent),
        )
        .route(
            "/v1/update/marketstack-history",
            post(update_marketstack_history),
        )
        .route("/v1/update/coinmarketcap", post(update_coinmarketcap))
        .route("/v1/update/oxr-latest", post(update_oxr_latest))
        .route("/v1/update/oxr-historical", post(update_oxr_historical))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_write_auth,
        ));

    Router::new()
        .merge(read_routes)
        .merge(write_routes)
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .layer(middleware::from_fn(log_request))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;
    use marketfeed_cache::protocol::ProtocolRoutes;

    #[googletest::test]
    fn verify_router_paths_match_protocol_route_constants() {
        assert_that!(ProtocolRoutes::HEALTH, eq("/v1/health"));
        assert_that!(
            ProtocolRoutes::QUERY_MARKETSTACK,
            eq("/v1/cache/query/marketstack")
        );
        assert_that!(
            ProtocolRoutes::QUERY_COINMARKETCAP,
            eq("/v1/cache/query/coinmarketcap")
        );
        assert_that!(ProtocolRoutes::QUERY_OXR, eq("/v1/cache/query/oxr"));
        assert_that!(ProtocolRoutes::QUERY_XETRA, eq("/v1/cache/query/xetra"));
        assert_that!(
            ProtocolRoutes::QUERY_INVESTING,
            eq("/v1/cache/query/investing")
        );
        assert_that!(ProtocolRoutes::QUERY_BATCH, eq("/v1/cache/batch"));
        assert_that!(ProtocolRoutes::AUDIT_FETCHES, eq("/v1/audit/fetches"));
        assert_that!(
            ProtocolRoutes::AUDIT_FETCH_MARKETSTACK,
            eq("/v1/audit/fetch/marketstack")
        );
        assert_that!(
            ProtocolRoutes::AUDIT_FETCH_COINMARKETCAP,
            eq("/v1/audit/fetch/coinmarketcap")
        );
        assert_that!(ProtocolRoutes::AUDIT_FETCH_OXR, eq("/v1/audit/fetch/oxr"));
        assert_that!(
            ProtocolRoutes::AUDIT_FETCH_XETRA,
            eq("/v1/audit/fetch/xetra")
        );
        assert_that!(
            ProtocolRoutes::AUDIT_FETCH_INVESTING,
            eq("/v1/audit/fetch/investing")
        );
        assert_that!(
            ProtocolRoutes::AUDIT_HISTORY_MARKETSTACK,
            eq("/v1/audit/history/marketstack")
        );
        assert_that!(
            ProtocolRoutes::AUDIT_HISTORY_COINMARKETCAP,
            eq("/v1/audit/history/coinmarketcap")
        );
        assert_that!(
            ProtocolRoutes::AUDIT_HISTORY_OXR,
            eq("/v1/audit/history/oxr")
        );
        assert_that!(
            ProtocolRoutes::AUDIT_HISTORY_XETRA,
            eq("/v1/audit/history/xetra")
        );
        assert_that!(
            ProtocolRoutes::AUDIT_HISTORY_INVESTING,
            eq("/v1/audit/history/investing")
        );
        assert_that!(
            ProtocolRoutes::IMPORT_MARKETSTACK,
            eq("/v1/import/marketstack")
        );
        assert_that!(
            ProtocolRoutes::IMPORT_COINMARKETCAP,
            eq("/v1/import/coinmarketcap")
        );
        assert_that!(ProtocolRoutes::IMPORT_OXR, eq("/v1/import/oxr"));
        assert_that!(ProtocolRoutes::IMPORT_XETRA, eq("/v1/import/xetra"));
        assert_that!(ProtocolRoutes::IMPORT_INVESTING, eq("/v1/import/investing"));
        assert_that!(
            ProtocolRoutes::UPDATE_MARKETSTACK_RECENT,
            eq("/v1/update/marketstack-recent")
        );
        assert_that!(
            ProtocolRoutes::UPDATE_MARKETSTACK_HISTORY,
            eq("/v1/update/marketstack-history")
        );
        assert_that!(
            ProtocolRoutes::UPDATE_COINMARKETCAP,
            eq("/v1/update/coinmarketcap")
        );
        assert_that!(
            ProtocolRoutes::UPDATE_OXR_LATEST,
            eq("/v1/update/oxr-latest")
        );
        assert_that!(
            ProtocolRoutes::UPDATE_OXR_HISTORICAL,
            eq("/v1/update/oxr-historical")
        );
    }
}
