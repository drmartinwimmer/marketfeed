use crate::auth::WriteAuth;
use crate::config::ServerConfig;
use crate::error::ServerError;
use crate::handlers::ServerState;
use crate::router::build_router;
use axum::Router;
use marketfeed_cache::SqliteCache;
use std::future::{Future, pending};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

/// Configured `marketfeed-server` instance ready to bind and serve HTTP requests.
#[derive(Debug)]
pub struct CacheServer {
    router: Router,
    bind: SocketAddr,
}

impl CacheServer {
    /// Creates a new [`CacheServer`] owning `cache` with validated `config`.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] if `config` fails validation.
    pub fn new(cache: SqliteCache, config: ServerConfig) -> Result<Self, ServerError> {
        config.validate()?;
        let state = ServerState {
            cache: Arc::new(Mutex::new(cache)),
            auth: WriteAuth::new(config.write_token),
            secrets: Arc::new(config.secrets),
        };
        let router = build_router(state, config.max_body_bytes);
        Ok(Self {
            router,
            bind: config.bind,
        })
    }

    /// Binds the TCP listener on the configured address and returns a [`BoundServer`].
    ///
    /// # Errors
    ///
    /// Returns [`ServerError::Bind`] or [`ServerError::Network`] if binding fails.
    pub async fn bind(self) -> Result<BoundServer, ServerError> {
        let listener = TcpListener::bind(self.bind)
            .await
            .map_err(|source| ServerError::Bind {
                addr: self.bind,
                source,
            })?;
        let local_addr = listener.local_addr()?;
        Ok(BoundServer {
            listener,
            local_addr,
            router: self.router,
        })
    }
}

/// Active TCP-bound `marketfeed-server` ready to accept HTTP connections.
#[derive(Debug)]
pub struct BoundServer {
    listener: TcpListener,
    local_addr: SocketAddr,
    router: Router,
}

impl BoundServer {
    /// Returns the actual bound local socket address (useful when binding to port `0`).
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Runs the Axum HTTP server indefinitely until an unrecoverable listener error occurs.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError::Network`] if serving fails.
    pub async fn serve(self) -> Result<(), ServerError> {
        self.serve_until(pending::<()>()).await
    }

    /// Runs the Axum HTTP server until `shutdown` resolves, then gracefully stops accepting new
    /// connections.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError::Network`] if serving fails.
    pub async fn serve_until<F>(self, shutdown: F) -> Result<(), ServerError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        tracing::info!(addr = %self.local_addr, "marketfeed-server listening");
        axum::serve(self.listener, self.router)
            .with_graceful_shutdown(shutdown)
            .await?;
        tracing::info!(addr = %self.local_addr, "marketfeed-server stopped");
        Ok(())
    }
}
