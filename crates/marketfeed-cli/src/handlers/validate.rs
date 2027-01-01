use crate::command::ResourceOverrides;
use crate::command::validate::{ValidateArgs, ValidateFailOn};
use crate::error::{CliError, CliOutcome, CliOutput};
use crate::handlers::backend::{BackendAccess, CacheBackend};
use crate::handlers::load_series_config;
use crate::output::encode_json;
use chrono::Utc;
use marketfeed_series::{DiagnosticSeverity, SeriesEngine};

pub(crate) fn run(
    args: ValidateArgs,
    overrides: &ResourceOverrides,
    compact: bool,
) -> Result<CliOutput, CliError> {
    let config = load_series_config(overrides)?;
    let cache = CacheBackend::open(overrides, BackendAccess::ReadOnly)?;
    let engine = SeriesEngine::new(cache, config)?;
    let symbol_filter = if args.symbols.is_empty() {
        None
    } else {
        Some(args.symbols.as_slice())
    };
    let now = args.now.unwrap_or_else(Utc::now);
    let full_report = engine.validate(symbol_filter, now, args.as_of)?;

    let outcome = match args.fail_on {
        ValidateFailOn::Never => CliOutcome::Success,
        ValidateFailOn::Warning => {
            if full_report.has_at_or_above(DiagnosticSeverity::Warning) {
                CliOutcome::ValidationFailed
            } else {
                CliOutcome::Success
            }
        }
        ValidateFailOn::Error => {
            if full_report.has_errors() {
                CliOutcome::ValidationFailed
            } else {
                CliOutcome::Success
            }
        }
    };

    let displayed = match args.min_severity {
        Some(min) => full_report.filter_min_severity(DiagnosticSeverity::from(min)),
        None => full_report,
    };

    let json = encode_json(&displayed, compact)?;
    Ok(CliOutput {
        json: Some(json),
        outcome,
    })
}
