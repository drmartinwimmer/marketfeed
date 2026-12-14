# 0006. Chronological Total Ordering on Time-Series Entries

## Status

Accepted

## Context

Downstream market-data applications routinely sort records chronologically, merge overlapping fetches, and store entries in ordered collections such as `BTreeSet` or sorted time-series files. Without a canonical ordering on library entry types, every consumer must wrap records in newtypes or supply custom comparators across every provider.

## Decision

- Derive `PartialOrd` and `Ord` on time-series entry and rate types (`MarketstackEodEntry`, `OxrRates`, `XetraEntry`, `InvestingEntry`).
- Declare the primary temporal field (`date` or `timestamp`) as the first struct field so Rust's derived lexicographical order sorts records chronologically first, with deterministic tie-breaking across remaining fields.
- Use `BTreeMap<String, Decimal>` for `OxrRates::rates` so `OxrRates` can derive `Ord` cleanly and produce deterministic key ordering when serialized to JSON.
- Leave `CoinmarketcapQuotesResponse` unordered (`HashMap`), as it represents a multi-symbol, multi-currency response envelope rather than a single time-series row.

## Consequences

- **Positive**: Time-series entries work directly with `.sort()`, `BTreeSet`, and deterministic deduplication without boilerplate wrappers.
- **Positive**: Deterministic JSON key ordering on `OxrRates` improves reproducibility in CLI output and downstream snapshots.
- **Trade-off**: Field declaration order on these structs is part of their semantic ordering contract and must keep the temporal field first.
