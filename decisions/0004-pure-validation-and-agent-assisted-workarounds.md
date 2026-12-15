# 0004. Pure Validation Analysis and Agent-Assisted Declarative Workarounds

## Status

Accepted

## Context

Real-world financial data sources routinely exhibit quality defects: missing trading days, stale feeds, unadjusted corporate splits, currency-unit mismatches (such as sub-unit vs. major-unit quotes), erroneous spikes, and discrepancies between providers. Silently guessing fixes during ingestion hides upstream bugs and undermines historical reproducibility. Conversely, requiring manual Rust code changes for every broken symbol does not scale.

An AI agent equipped with a domain skill can interpret structured validation diagnostics, research upstream corporate actions or alternative tickers (including via web search), and propose targeted configuration fixes—provided validation output is deterministic and workarounds are cleanly declarative.

## Decision

Model data-quality detection and remediation as a clean two-stage workflow:

- **Pure validation pass (`marketfeed-series`)**:
  - Implement validation as a deterministic, side-effect-free analysis pass over time series and their constituent sources (checking chronological ordering, freshness/max-age, coverage gaps, anomalies, and cross-source discrepancies).
  - Emit structured, machine-readable diagnostics without performing network requests or mutating stored data.
- **CLI exposure (`marketfeed-cli`)**:
  - Expose validation through a feature-gated `validate` subcommand outputting structured diagnostics suitable for both human inspection and consumption by an external agent skill.
- **Declarative workarounds (`marketfeed-series`)**:
  - Represent data-quality remediations—such as date-windowed source selection, multi-source combination policies (e.g., skipping, cross-validating, amending missing points, or overwriting), source scaling factors, or switching part of a time series to an alternate provider—in declarative configuration files that can be proposed by an agent, reviewed by a human, and re-verified by re-running `validate`.

## Consequences

- **Positive**: Raw historical records remain untouched and auditable while composed series reflect explicit, reviewable workarounds.
- **Positive**: Validation is fast, repeatable, offline-capable, and easy to test exhaustively.
- **Positive**: Agents can operate in a closed verification loop (`validate` → investigate → propose declarative workaround → re-run `validate`) without modifying Rust source code.
- **Trade-off**: Remediation requires an explicit review/configuration step rather than automatic silent repair during fetches.
