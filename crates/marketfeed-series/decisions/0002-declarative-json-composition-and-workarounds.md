# 0002. Declarative JSON Composition, Multi-File Merging, and Auditable Workarounds

## Status

Accepted

## Context

Real-world market data frequently requires combining multiple heterogeneous feeds for a single instrument (for example, historical exchange CSV imports for older years amended by daily REST API records for recent years, or switching providers after an exchange delisting) and working around upstream defects (sub-unit currency quotes such as GBX pence vs. GBP, corrupted single-day spikes, missing split events, or pre-split-adjusted CSV exports).

Workspace Decision 0002 and Decision 0004 require that composition rules and workarounds live in declarative, version-controllable files that both humans and AI agents can read, diff, and update safely without modifying Rust source code or mutating raw SQLite fetch history.

## Decision

Express `marketfeed-series` configuration as strict, `serde`-serializable Rust models backed by JSON files with explicit workaround primitives:

- **JSON as the standard workspace config format**:
  - Use JSON for declarative series configuration (`series.json` plus optional deterministic lexicographical merging of `*.json` files inside a `series/` directory), matching `secrets.json`, `CacheConfig`, CLI JSON output, and future `marketfeed-server` payloads with zero additional parser dependencies.
  - Keep configuration structs `serde`-agnostic and annotated with `#[serde(deny_unknown_fields)]` so typos fail fast and downstream Rust callers can deserialize from alternate formats if desired.
  - Provide explicit optional `note` / `reason` fields on sources, date exclusions, and manual entries so human and AI-agent rationale survives programmatic `serde` round-trips (unlike comments in non-JSON formats).
- **Ordered multi-source composition modes**:
  - Fold each track's declared sources in order using explicit `SourceMode` semantics:
    - `skip`: Keep declaration in config for traceability without applying it.
    - `validate`: Cross-check against the composed track without altering values.
    - `amend` _(default)_: Fill non-`Present` slots and flag overlapping discrepancies beyond tolerance.
    - `overwrite`: Replace existing values where the source provides a `Present` value.
  - On dense `day` tracks, slot coverage merges with precedence `Present > NoTrading > Gap`.
- **Declarative workaround primitives**:
  - Inclusive date windowing (`earliest`, `latest`) per source.
  - Multiplicative positive finite `scale` factor on any source (not restricted to FX feeds).
  - Explicit `exclude_dates` and inclusive `exclude_ranges` per source to filter corrupt observations without touching raw SQLite archives.
  - `manual` inline `(date, value)` source variant available across `day`, `dividend`, and `split` tracks for missing corporate actions or targeted point overrides.
  - `split_adjusted: bool` flag on `day` sources indicating that an input feed already incorporates historical splits; `marketfeed-series` un-adjusts such inputs forward using the symbol's composed `split` track onto the canonical unadjusted `day` baseline before folding, preventing double-adjustment.

## Consequences

- **Positive**: Uniform JSON format across the entire workspace keeps dependencies minimal, formats cleanly with Prettier in CI, and handles deeply nested arrays of tagged source enums cleanly.
- **Positive**: Structured `note`/`reason` fields give AI agents and reviewers round-trippable, machine-readable explanations for every workaround.
- **Positive**: Separating raw unadjusted `day` composition from `split_adjusted` input normalization allows mixing unadjusted REST feeds and pre-split-adjusted CSV exports cleanly without corrupting historical prices.
- **Trade-off**: JSON lacks native inline comments, relying instead on explicit structured `note`/`reason` fields.
