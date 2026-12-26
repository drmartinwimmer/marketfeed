use crate::config::{
    DaySourceInputConfig, DaySourceKind, EventSourceInputConfig, EventSourceKind,
    ExcludedDateRangeConfig, ManualPointConfig, SeriesConfig, SymbolConfig,
};
use crate::error::SeriesError;
use crate::series::SeriesTrack;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU16;

/// Concise summary of a configured symbol for discovery and CLI listing.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SymbolSummary {
    /// Canonical symbol name.
    pub symbol: String,
    /// Denomination base currency/symbol.
    pub base: String,
    /// Optional display label.
    pub display: Option<String>,
    /// Configured lookup aliases.
    pub aliases: Vec<String>,
    /// Tracks declared in configuration for this symbol.
    pub tracks: Vec<SeriesTrack>,
}

/// Purely internal compact identifier for a canonical symbol in [`SymbolRegistry`].
///
/// Never exposed in declarative configuration files or public crate APIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SymbolId(NonZeroU16);

impl SymbolId {
    fn from_index(index: usize) -> Result<Self, SeriesError> {
        let one_based = index
            .checked_add(1)
            .and_then(|n| u16::try_from(n).ok())
            .and_then(NonZeroU16::new)
            .ok_or(SeriesError::TooManySymbols {
                count: index.saturating_add(1),
            })?;
        Ok(Self(one_based))
    }

    pub(crate) const fn index(self) -> usize {
        (self.0.get() - 1) as usize
    }
}

/// Zero-allocation denomination conversion plan between two registered currencies sharing a root
/// base currency (at most 1 hop from the shared root).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversionPath {
    /// `from == to` (no FX conversion required).
    Identity,
    /// `from` is priced directly in `to` (e.g. `EUR -> USD`): multiply by `from`.
    Multiply(SymbolId),
    /// `to` is priced directly in `from` (e.g. `USD -> EUR`): divide by `to`.
    Divide(SymbolId),
    /// `from` and `to` share the same root base (e.g. `EUR -> CHF` via `USD`): multiply by
    /// `multiply`, divide by `divide`.
    Cross {
        /// Currency leg whose series is multiplied.
        multiply: SymbolId,
        /// Currency leg whose series is divided.
        divide: SymbolId,
    },
}

/// Validated symbol lookup table and denomination graph built from [`SeriesConfig`].
#[derive(Debug, Clone)]
pub(crate) struct SymbolRegistry {
    /// Canonical symbol configs sorted alphabetically so `SymbolId` ordering is deterministic.
    symbols: Vec<SymbolConfig>,
    /// Pre-resolved base [`SymbolId`] parallel to `symbols`.
    base_ids: Vec<SymbolId>,
    /// Lookup from canonical symbol, display label, or alias to compact internal [`SymbolId`].
    lookup: HashMap<String, SymbolId>,
}

impl SymbolRegistry {
    /// Builds and validates a [`SymbolRegistry`] from `config`.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError`] if canonical symbols or aliases collide, a `base` currency is
    /// missing, cyclic, or nested deeper than 1 hop from a root currency, or any source
    /// configuration contains invalid static parameters.
    pub(crate) fn build(config: &SeriesConfig) -> Result<Self, SeriesError> {
        let mut sorted: Vec<SymbolConfig> = config.symbols.clone();
        sorted.sort_by(|a, b| a.symbol.cmp(&b.symbol));

        let mut symbols: Vec<SymbolConfig> = Vec::with_capacity(sorted.len());
        let mut lookup: HashMap<String, SymbolId> = HashMap::with_capacity(sorted.len());

        for sym in sorted {
            if sym.symbol.trim().is_empty() {
                return Err(SeriesError::EmptySymbol);
            }
            if lookup.contains_key(&sym.symbol) {
                return Err(SeriesError::DuplicateSymbol { symbol: sym.symbol });
            }
            Self::validate_symbol_static(&sym)?;
            let id = SymbolId::from_index(symbols.len())?;
            lookup.insert(sym.symbol.clone(), id);
            symbols.push(sym);
        }

        for (idx, sym) in symbols.iter().enumerate() {
            let id = SymbolId::from_index(idx)?;
            if let Some(display) = &sym.display
                && display != &sym.symbol
            {
                Self::register_alias(&mut lookup, &symbols, display, id, &sym.symbol)?;
            }
            for alias in &sym.aliases {
                if alias != &sym.symbol {
                    Self::register_alias(&mut lookup, &symbols, alias, id, &sym.symbol)?;
                }
            }
        }

        let mut base_ids = Vec::with_capacity(symbols.len());
        for sym in &symbols {
            let base_id =
                lookup
                    .get(&sym.base)
                    .copied()
                    .ok_or_else(|| SeriesError::UnknownBase {
                        symbol: sym.symbol.clone(),
                        base: sym.base.clone(),
                    })?;
            base_ids.push(base_id);
        }

        let registry = Self {
            symbols,
            base_ids,
            lookup,
        };
        registry.validate_base_graph()?;
        Ok(registry)
    }

    fn register_alias(
        lookup: &mut HashMap<String, SymbolId>,
        symbols: &[SymbolConfig],
        alias: &str,
        id: SymbolId,
        canonical: &str,
    ) -> Result<(), SeriesError> {
        if alias.trim().is_empty() {
            return Err(SeriesError::EmptyAlias {
                symbol: canonical.to_string(),
            });
        }
        if let Some(&existing_id) = lookup.get(alias) {
            if existing_id != id {
                let existing = symbols
                    .get(existing_id.index())
                    .map(|s| s.symbol.clone())
                    .unwrap_or_default();
                return Err(SeriesError::DuplicateAlias {
                    alias: alias.to_string(),
                    existing,
                    conflicting: canonical.to_string(),
                });
            }
            return Ok(());
        }
        lookup.insert(alias.to_string(), id);
        Ok(())
    }

    fn validate_symbol_static(sym: &SymbolConfig) -> Result<(), SeriesError> {
        if let Some(day) = &sym.day {
            if let Some(max_age) = day.validator.max_age {
                max_age.validate()?;
            }
            if let Some(ratio) = day.validator.max_daily_change_ratio
                && (!ratio.is_finite() || ratio <= 0.0)
            {
                return Err(SeriesError::InvalidMaxDailyChangeRatio {
                    symbol: sym.symbol.clone(),
                    value: ratio,
                });
            }
            if let Some(tol) = day.validator.discrepancy_tolerance
                && (!tol.is_finite() || tol < 0.0)
            {
                return Err(SeriesError::InvalidDiscrepancyTolerance {
                    symbol: sym.symbol.clone(),
                    track: SeriesTrack::Day,
                    value: tol,
                });
            }
            for src in day
                .sources
                .iter()
                .chain(day.validator.validate_sources.iter())
            {
                Self::validate_day_source(&sym.symbol, src)?;
            }
        }
        for (track, track_cfg) in [
            (SeriesTrack::Dividend, &sym.dividend),
            (SeriesTrack::Split, &sym.split),
        ] {
            if let Some(cfg) = track_cfg {
                if let Some(max_age) = cfg.validator.max_age {
                    max_age.validate()?;
                }
                if let Some(tol) = cfg.validator.discrepancy_tolerance
                    && (!tol.is_finite() || tol < 0.0)
                {
                    return Err(SeriesError::InvalidDiscrepancyTolerance {
                        symbol: sym.symbol.clone(),
                        track,
                        value: tol,
                    });
                }
                if let Some(freq) = cfg.validator.frequency {
                    freq.window.validate()?;
                    if let (Some(min_events), Some(max_events)) = (freq.min_events, freq.max_events)
                        && min_events > max_events
                    {
                        return Err(SeriesError::InvalidEventFrequencyBounds {
                            symbol: sym.symbol.clone(),
                            track,
                            min_events,
                            max_events,
                        });
                    }
                }
                for src in cfg
                    .sources
                    .iter()
                    .chain(cfg.validator.validate_sources.iter())
                {
                    Self::validate_event_source(&sym.symbol, src)?;
                }
            }
        }
        Ok(())
    }

    fn validate_day_source(symbol: &str, src: &DaySourceInputConfig) -> Result<(), SeriesError> {
        Self::validate_window_and_scale(
            symbol,
            src.earliest,
            src.latest,
            src.scale,
            &src.exclude_ranges,
        )?;
        if let DaySourceKind::Manual { points } = &src.source {
            Self::validate_manual_points(symbol, points)?;
        }
        Ok(())
    }

    fn validate_event_source(
        symbol: &str,
        src: &EventSourceInputConfig,
    ) -> Result<(), SeriesError> {
        Self::validate_window_and_scale(
            symbol,
            src.earliest,
            src.latest,
            src.scale,
            &src.exclude_ranges,
        )?;
        if let EventSourceKind::Manual { points } = &src.source {
            Self::validate_manual_points(symbol, points)?;
        }
        Ok(())
    }

    fn validate_window_and_scale(
        symbol: &str,
        earliest: Option<chrono::NaiveDate>,
        latest: Option<chrono::NaiveDate>,
        scale: Option<f64>,
        exclude_ranges: &[ExcludedDateRangeConfig],
    ) -> Result<(), SeriesError> {
        if let (Some(start), Some(end)) = (earliest, latest)
            && start > end
        {
            return Err(SeriesError::InvalidDateRange { start, end });
        }
        if let Some(value) = scale
            && (!value.is_finite() || value <= 0.0)
        {
            return Err(SeriesError::InvalidScale {
                symbol: symbol.to_string(),
                value,
            });
        }
        for ex in exclude_ranges {
            if ex.start > ex.end {
                return Err(SeriesError::InvalidDateRange {
                    start: ex.start,
                    end: ex.end,
                });
            }
        }
        Ok(())
    }

    fn validate_manual_points(
        symbol: &str,
        points: &[ManualPointConfig],
    ) -> Result<(), SeriesError> {
        for point in points {
            if !point.value.is_finite() {
                return Err(SeriesError::NonFiniteManualValue {
                    symbol: symbol.to_string(),
                    date: point.date,
                    value: point.value,
                });
            }
        }
        Ok(())
    }

    fn validate_base_graph(&self) -> Result<(), SeriesError> {
        let max_steps = self.symbols.len().saturating_add(1);
        for idx in 0..self.symbols.len() {
            let start_id = SymbolId::from_index(idx)?;
            let mut visited = HashSet::new();
            let mut chain = Vec::new();
            let mut current = start_id;
            for _ in 0..max_steps {
                chain.push(current);
                visited.insert(current);
                let Some(next_base) = self.base_id(current) else {
                    break;
                };
                if next_base == current {
                    break;
                }
                if visited.contains(&next_base) {
                    chain.push(next_base);
                    let names = chain
                        .into_iter()
                        .filter_map(|id| self.get(id).map(|s| s.symbol.clone()))
                        .collect();
                    return Err(SeriesError::CyclicBase { chain: names });
                }
                current = next_base;
            }
        }

        // Enforce that every currency referenced as a `base` is either a root currency or directly
        // priced in a root currency (depth <= 1 among currencies).
        for idx in 0..self.symbols.len() {
            let sym_id = SymbolId::from_index(idx)?;
            let Some(base) = self.base_id(sym_id) else {
                continue;
            };
            let Some(base_of_base) = self.base_id(base) else {
                continue;
            };
            let Some(grand_base) = self.base_id(base_of_base) else {
                continue;
            };
            if grand_base != base_of_base {
                return Err(SeriesError::ConversionChainTooDeep {
                    symbol: self.symbol_name_owned(sym_id),
                    base: self.symbol_name_owned(base),
                    base_of_base: self.symbol_name_owned(base_of_base),
                });
            }
        }
        Ok(())
    }

    fn symbol_name_owned(&self, id: SymbolId) -> String {
        self.get(id).map(|s| s.symbol.clone()).unwrap_or_default()
    }

    /// Resolves a canonical symbol name or alias to its compact internal [`SymbolId`].
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnknownSymbol`] if `name` is not registered.
    pub(crate) fn resolve_id(&self, name: &str) -> Result<SymbolId, SeriesError> {
        self.lookup
            .get(name)
            .copied()
            .ok_or_else(|| SeriesError::UnknownSymbol {
                symbol: name.to_string(),
            })
    }

    /// Returns the [`SymbolConfig`] for an internal [`SymbolId`] in `O(1)` time.
    #[must_use]
    pub(crate) fn get(&self, id: SymbolId) -> Option<&SymbolConfig> {
        self.symbols.get(id.index())
    }

    /// Returns the pre-resolved base [`SymbolId`] for `id` in `O(1)` time.
    #[must_use]
    pub(crate) fn base_id(&self, id: SymbolId) -> Option<SymbolId> {
        self.base_ids.get(id.index()).copied()
    }

    /// Resolves a canonical symbol name or alias to its [`SymbolConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnknownSymbol`] if `name` is not registered.
    pub(crate) fn resolve(&self, name: &str) -> Result<&SymbolConfig, SeriesError> {
        let id = self.resolve_id(name)?;
        self.get(id).ok_or_else(|| SeriesError::UnknownSymbol {
            symbol: name.to_string(),
        })
    }

    /// Resolves the canonical name for a symbol or alias.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::UnknownSymbol`] if `name` is not registered.
    pub(crate) fn canonical_name(&self, name: &str) -> Result<&str, SeriesError> {
        Ok(self.resolve(name)?.symbol.as_str())
    }

    /// Returns all registered canonical symbol IDs in deterministic alphabetical order.
    pub(crate) fn all_ids(&self) -> impl Iterator<Item = SymbolId> + '_ {
        (0..self.symbols.len()).filter_map(|idx| SymbolId::from_index(idx).ok())
    }

    /// Returns all registered canonical symbol configs in deterministic alphabetical order.
    pub(crate) fn all_symbols(&self) -> impl Iterator<Item = &SymbolConfig> {
        self.symbols.iter()
    }

    /// Returns concise [`SymbolSummary`] entries for all registered symbols.
    #[must_use]
    pub(crate) fn summaries(&self) -> Vec<SymbolSummary> {
        self.symbols
            .iter()
            .map(|sym| {
                let mut tracks = Vec::new();
                if sym.day.is_some() {
                    tracks.push(SeriesTrack::Day);
                }
                if sym.dividend.is_some() {
                    tracks.push(SeriesTrack::Dividend);
                }
                if sym.split.is_some() {
                    tracks.push(SeriesTrack::Split);
                }
                if sym.day.is_some() && (sym.dividend.is_some() || sym.split.is_some()) {
                    tracks.push(SeriesTrack::Adjustment);
                }
                SymbolSummary {
                    symbol: sym.symbol.clone(),
                    base: sym.base.clone(),
                    display: sym.display.clone(),
                    aliases: sym.aliases.clone(),
                    tracks,
                }
            })
            .collect()
    }

    /// Returns the bounded ancestor chain (symbol, its base, and root base if distinct) without
    /// heap allocation.
    #[must_use]
    pub(crate) fn ancestors(&self, start: SymbolId) -> [Option<SymbolId>; 3] {
        let mut out = [Some(start), None, None];
        let Some(base) = self.base_id(start) else {
            return out;
        };
        if base == start {
            return out;
        }
        out[1] = Some(base);
        if let Some(root) = self.base_id(base)
            && root != base
        {
            out[2] = Some(root);
        }
        out
    }

    /// Computes the `O(1)` zero-allocation FX [`ConversionPath`] between two currency symbols.
    ///
    /// # Errors
    ///
    /// Returns [`SeriesError::DisconnectedBases`] if `from` and `to` do not share a root base.
    pub(crate) fn conversion_path(
        &self,
        from: SymbolId,
        to: SymbolId,
    ) -> Result<ConversionPath, SeriesError> {
        if from == to {
            return Ok(ConversionPath::Identity);
        }
        let Some(from_base) = self.base_id(from) else {
            return Err(self.disconnected_bases_error(from, to));
        };
        let Some(to_base) = self.base_id(to) else {
            return Err(self.disconnected_bases_error(from, to));
        };

        if from_base == to {
            Ok(ConversionPath::Multiply(from))
        } else if to_base == from {
            Ok(ConversionPath::Divide(to))
        } else if from_base == to_base {
            Ok(ConversionPath::Cross {
                multiply: from,
                divide: to,
            })
        } else {
            Err(self.disconnected_bases_error(from, to))
        }
    }

    fn disconnected_bases_error(&self, from: SymbolId, to: SymbolId) -> SeriesError {
        SeriesError::DisconnectedBases {
            from: self.symbol_name_owned(from),
            to: self.symbol_name_owned(to),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn sym(name: &str, base: &str) -> SymbolConfig {
        SymbolConfig {
            symbol: name.to_string(),
            base: base.to_string(),
            display: None,
            aliases: Vec::new(),
            day: None,
            dividend: None,
            split: None,
            note: None,
        }
    }

    #[googletest::test]
    fn build_registry_detects_cycles_missing_bases_deep_chains_and_alias_collisions() {
        let cyclic = SeriesConfig {
            symbols: vec![sym("EUR", "CHF"), sym("CHF", "EUR")],
        };
        assert_that!(
            SymbolRegistry::build(&cyclic),
            err(pat!(SeriesError::CyclicBase { .. }))
        );

        let missing = SeriesConfig {
            symbols: vec![sym("AAPL", "USD")],
        };
        assert_that!(
            SymbolRegistry::build(&missing),
            err(pat!(SeriesError::UnknownBase { .. }))
        );

        let deep = SeriesConfig {
            symbols: vec![
                sym("USD", "USD"),
                sym("EUR", "USD"),
                sym("BTC", "EUR"),
                sym("SAT", "BTC"),
            ],
        };
        assert_that!(
            SymbolRegistry::build(&deep),
            err(pat!(SeriesError::ConversionChainTooDeep { .. }))
        );

        let mut a = sym("AAPL", "USD");
        a.aliases = vec!["APPLE".to_string()];
        let mut b = sym("APLE", "USD");
        b.aliases = vec!["APPLE".to_string()];
        let dup_alias = SeriesConfig {
            symbols: vec![sym("USD", "USD"), a, b],
        };
        assert_that!(
            SymbolRegistry::build(&dup_alias),
            err(pat!(SeriesError::DuplicateAlias { .. }))
        );
    }

    #[googletest::test]
    fn compute_conversion_path_handles_identity_direct_cross_and_disconnected()
    -> Result<(), Box<dyn std::error::Error>> {
        let cfg = SeriesConfig {
            symbols: vec![
                sym("USD", "USD"),
                sym("EUR", "USD"),
                sym("CHF", "USD"),
                sym("SAP", "EUR"),
                sym("ALT", "ALT"),
            ],
        };
        let reg = SymbolRegistry::build(&cfg)?;
        let usd = reg.resolve_id("USD")?;
        let eur = reg.resolve_id("EUR")?;
        let chf = reg.resolve_id("CHF")?;
        let alt = reg.resolve_id("ALT")?;

        assert_that!(reg.conversion_path(usd, usd)?, eq(ConversionPath::Identity));
        assert_that!(
            reg.conversion_path(eur, usd)?,
            eq(ConversionPath::Multiply(eur))
        );
        assert_that!(
            reg.conversion_path(usd, eur)?,
            eq(ConversionPath::Divide(eur))
        );
        assert_that!(
            reg.conversion_path(eur, chf)?,
            eq(ConversionPath::Cross {
                multiply: eur,
                divide: chf,
            })
        );
        assert_that!(
            reg.conversion_path(eur, alt),
            err(pat!(SeriesError::DisconnectedBases { .. }))
        );
        Ok(())
    }
}
