use crate::config::{DaySourceKind, EventSourceKind};
use crate::error::SeriesError;
use crate::registry::{SymbolId, SymbolRegistry};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Deduplicated upstream provider targets derived purely from declarative series configuration.
///
/// Callers (such as `marketfeed-cli` or downstream applications) consume this plan to drive
/// explicit `SqliteCache::update_*` calls without `marketfeed-series` performing network I/O.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
pub struct CacheUpdatePlan {
    /// Deduplicated Marketstack EOD ticker symbols to sync.
    pub marketstack_symbols: BTreeSet<String>,
    /// Deduplicated CoinMarketCap quote targets grouped by conversion currency set
    /// (`symbol -> set of convert currencies`).
    pub coinmarketcap_targets: BTreeMap<String, BTreeSet<String>>,
    /// Deduplicated OpenExchangeRates base currencies to sync.
    pub oxr_bases: BTreeSet<String>,
}

impl CacheUpdatePlan {
    /// Returns `true` if no online upstream targets are required.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.marketstack_symbols.is_empty()
            && self.coinmarketcap_targets.is_empty()
            && self.oxr_bases.is_empty()
    }

    /// Derives a deduplicated [`CacheUpdatePlan`] for the requested `symbols` (or all configured
    /// symbols when `None`), transitively including base-currency ancestors needed for FX
    /// conversion and covering both contributing and validation reference sources.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnknownSymbol`] if any requested symbol is unregistered.
    pub(crate) fn derive(
        registry: &SymbolRegistry,
        symbols: Option<&[String]>,
    ) -> Result<Self, SeriesError> {
        let mut target_ids: BTreeSet<SymbolId> = BTreeSet::new();

        match symbols {
            Some(list) => {
                for name in list {
                    let id = registry.resolve_id(name)?;
                    for ancestor in registry.ancestors(id).into_iter().flatten() {
                        target_ids.insert(ancestor);
                    }
                }
            }
            None => {
                target_ids.extend(registry.all_ids());
            }
        }

        let mut plan = Self::default();

        for id in target_ids {
            let Some(sym) = registry.get(id) else {
                continue;
            };

            if let Some(day) = &sym.day {
                for input in day
                    .sources
                    .iter()
                    .chain(day.validator.validate_sources.iter())
                {
                    match &input.source {
                        DaySourceKind::MarketstackEod { symbol, .. } => {
                            plan.marketstack_symbols.insert(symbol.clone());
                        }
                        DaySourceKind::CoinmarketcapQuote {
                            symbol, convert, ..
                        } => {
                            plan.coinmarketcap_targets
                                .entry(symbol.clone())
                                .or_default()
                                .insert(convert.clone());
                        }
                        DaySourceKind::Oxr { oxr_base, .. } => {
                            plan.oxr_bases.insert(oxr_base.clone());
                        }
                        DaySourceKind::Xetra { .. }
                        | DaySourceKind::Investing { .. }
                        | DaySourceKind::Manual { .. } => {}
                    }
                }
            }

            for event_cfg in [&sym.dividend, &sym.split].into_iter().flatten() {
                for input in event_cfg
                    .sources
                    .iter()
                    .chain(event_cfg.validator.validate_sources.iter())
                {
                    match &input.source {
                        EventSourceKind::MarketstackEod { symbol, .. } => {
                            plan.marketstack_symbols.insert(symbol.clone());
                        }
                        EventSourceKind::Manual { .. } => {}
                    }
                }
            }
        }

        Ok(plan)
    }
}
