use crate::config::{DaySourceKind, SymbolConfig};
use crate::error::SeriesError;
use crate::projection::sources::day_source_label;
use chrono::{DateTime, NaiveDate, Utc};
use marketfeed_cache::MarketfeedCache;
use serde::{Deserialize, Serialize};

/// Diagnostic emitted when upstream `price_currency` metadata disagrees with a symbol's `base`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Deserialize, Serialize)]
#[error("source {source_label} reported currency `{actual}` on {date}, expected `{expected}`")]
pub struct CurrencyMismatchDiagnostic {
    /// Calendar date of the mismatched record.
    pub date: NaiveDate,
    /// Upstream source identifier.
    pub source_label: String,
    /// Configured symbol `base` currency.
    pub expected: String,
    /// Currency reported by upstream metadata.
    pub actual: String,
}

/// Checks Marketstack EOD `price_currency` metadata across configured `day` sources and
/// `validate_sources` when `check_currency` is enabled.
///
/// # Errors
///
/// Returns [`SeriesError::Cache`] if reading cached Marketstack records fails.
pub(crate) fn check_marketstack_currency_metadata<C: MarketfeedCache>(
    cache: &C,
    symbol: &SymbolConfig,
    as_of: Option<DateTime<Utc>>,
) -> Result<Vec<CurrencyMismatchDiagnostic>, SeriesError> {
    let Some(day_cfg) = &symbol.day else {
        return Ok(Vec::new());
    };
    if !day_cfg.validator.check_currency {
        return Ok(Vec::new());
    }

    let mut findings = Vec::new();
    for input in day_cfg
        .sources
        .iter()
        .chain(day_cfg.validator.validate_sources.iter())
    {
        let DaySourceKind::MarketstackEod {
            symbol: ms_sym,
            exchange,
        } = &input.source
        else {
            continue;
        };
        let label = day_source_label(&input.source);
        let res = cache.marketstack_eod(ms_sym, None, as_of)?;
        for rec in res.records {
            if let Some(ex) = exchange.as_deref()
                && rec.value.exchange != ex
            {
                continue;
            }
            let date = rec.value.date.date_naive();
            if !input.accepts_date(date) {
                continue;
            }
            if let Some(reported) = rec.value.price_currency
                && !reported.eq_ignore_ascii_case(&symbol.base)
            {
                findings.push(CurrencyMismatchDiagnostic {
                    date,
                    source_label: label.clone(),
                    expected: symbol.base.clone(),
                    actual: reported,
                });
            }
        }
    }
    Ok(findings)
}
