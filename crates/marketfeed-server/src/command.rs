use crate::config::ServerConfig;
use crate::error::ServerError;
use crate::logging::init_tracing;
use crate::secrets::ServerSecrets;
use crate::server::CacheServer;
use clap::Parser;
use marketfeed::secrets::MarketfeedSecrets;
use marketfeed_cache::{CacheConfig, SqliteCache};
use std::future::pending;
use std::net::SocketAddr;
use std::path::PathBuf;
use tokio::runtime::Builder;
use tokio::signal;
#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal as unix_signal};

/// Command-line options for the `marketfeed-server` cache daemon.
#[derive(Parser, Debug, Clone, PartialEq, Eq)]
#[command(
    name = "marketfeed-server",
    version,
    about = "Cache-only HTTP server owning SQLite for shared marketfeed access"
)]
pub struct MarketfeedServerCli {
    /// Socket address to bind the HTTP server on.
    #[arg(long, default_value = "127.0.0.1:18742")]
    bind: SocketAddr,

    /// Override path to the SQLite cache database file.
    #[arg(long)]
    cache_db: Option<PathBuf>,

    /// Override path to the JSON cache policy configuration file.
    #[arg(long)]
    cache_config: Option<PathBuf>,

    /// Override path to the JSON file containing upstream provider API credentials.
    #[arg(long)]
    secrets_file: Option<PathBuf>,

    /// Path to a file containing the write bearer token (enables import and update endpoints).
    #[arg(long)]
    write_token_file: Option<PathBuf>,

    /// Maximum accepted HTTP request body size in bytes.
    #[arg(long, default_value_t = ServerConfig::DEFAULT_MAX_BODY_BYTES)]
    max_body_bytes: usize,
}

impl MarketfeedServerCli {
    /// Opens the configured SQLite cache, loads secrets and optional write token, and serves
    /// HTTP requests until terminated.
    ///
    /// # Errors
    ///
    /// Returns [`ServerError`] on configuration, storage, secrets, runtime, or bind failure.
    pub fn run(self) -> Result<(), ServerError> {
        init_tracing();

        let cache_config = match self.cache_config.as_deref() {
            Some(path) => CacheConfig::from_path(path)?,
            None => CacheConfig::from_default_path()?,
        };
        let cache = match self.cache_db.as_deref() {
            Some(path) => SqliteCache::open(path, cache_config)?,
            None => SqliteCache::open_default(cache_config)?,
        };
        let (secrets, server_secrets) = match self.secrets_file.as_deref() {
            Some(path) => (
                MarketfeedSecrets::from_path(path)?,
                ServerSecrets::from_path(path)?,
            ),
            None => (
                MarketfeedSecrets::from_default_path()?,
                ServerSecrets::from_default_path()?,
            ),
        };

        let mut config = ServerConfig::new(self.bind)
            .with_max_body_bytes(self.max_body_bytes)
            .with_secrets(secrets);
        if let Some(token_path) = self.write_token_file.as_deref() {
            config = config.with_write_token_file(token_path)?;
        } else if let Some(token) = server_secrets.server_write_token {
            config = config.with_write_token(token)?;
        }

        let writes_enabled = config.write_token.is_some();
        let max_body_bytes = config.max_body_bytes;
        let bind_addr = config.bind;
        let server = CacheServer::new(cache, config)?;
        let runtime = Builder::new_multi_thread().enable_all().build()?;
        runtime.block_on(async move {
            let bound = server.bind().await?;
            tracing::info!(
                bind = %bind_addr,
                writes_enabled,
                max_body_bytes,
                "starting marketfeed-server"
            );
            bound.serve_until(shutdown_signal()).await
        })
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = signal::ctrl_c().await {
            tracing::error!(error = %err, "failed to install Ctrl+C signal handler");
            pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match unix_signal(SignalKind::terminate()) {
            Ok(mut stream) => {
                if stream.recv().await.is_none() {
                    pending::<()>().await;
                }
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to install SIGTERM signal handler");
                pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = pending::<()>();

    tokio::select! {
        () = ctrl_c => tracing::info!("received SIGINT, initiating graceful shutdown"),
        () = terminate => tracing::info!("received SIGTERM, initiating graceful shutdown"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[googletest::test]
    fn parse_default_cli_uses_server_config_default_bind() -> Result<(), Box<dyn std::error::Error>>
    {
        let cli = MarketfeedServerCli::try_parse_from(["marketfeed-server"])?;
        assert_that!(cli.bind, eq(ServerConfig::default().bind));
        assert_that!(cli.bind.port(), eq(ServerConfig::DEFAULT_PORT));
        Ok(())
    }
}
