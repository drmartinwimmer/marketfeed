use crate::command::ResourceOverrides;
use crate::error::{CliError, CliOutput};
use crate::handlers::validate as validate_handler;
use chrono::{DateTime, Utc};
use clap::{Args, ValueEnum};
use marketfeed_series::DiagnosticSeverity;

/// CLI value enum mapping onto [`DiagnosticSeverity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliSeverity {
    Info,
    Warning,
    Error,
}

impl From<CliSeverity> for DiagnosticSeverity {
    fn from(value: CliSeverity) -> Self {
        match value {
            CliSeverity::Info => Self::Info,
            CliSeverity::Warning => Self::Warning,
            CliSeverity::Error => Self::Error,
        }
    }
}

/// Threshold controlling when `marketfeed validate` returns exit code `3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub(crate) enum ValidateFailOn {
    Never,
    Warning,
    #[default]
    Error,
}

/// CLI arguments for top-level `marketfeed validate`.
#[derive(Args, Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidateArgs {
    /// Optional comma-separated subset of configured symbols to validate.
    #[arg(long, value_delimiter = ',')]
    pub(crate) symbols: Vec<String>,
    /// Optional bitemporal `as-of` UTC timestamp (RFC3339).
    #[arg(long)]
    pub(crate) as_of: Option<DateTime<Utc>>,
    /// Optional explicit reference UTC timestamp (defaults to current UTC time).
    #[arg(long)]
    pub(crate) now: Option<DateTime<Utc>>,
    /// Filter output diagnostics to at least this severity (`info`, `warning`, `error`).
    #[arg(long)]
    pub(crate) min_severity: Option<CliSeverity>,
    /// Exit with code `3` when diagnostics meet or exceed this threshold (`never`, `warning`, `error`).
    #[arg(long, default_value = "error")]
    pub(crate) fail_on: ValidateFailOn,
}

impl ValidateArgs {
    pub(crate) fn run(
        self,
        overrides: &ResourceOverrides,
        compact: bool,
    ) -> Result<CliOutput, CliError> {
        validate_handler::run(self, overrides, compact)
    }
}
