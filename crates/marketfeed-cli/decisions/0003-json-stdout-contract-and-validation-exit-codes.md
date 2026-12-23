# 0003. JSON `stdout` Contract and Validation Exit Codes

## Status

Accepted

## Context

`marketfeed-cli` serves both human operators inspecting market data in a terminal and automated consumers—shell scripts, CI pipelines, and AI agent skills implementing the remediation loop described in Workspace Decision 0004 (`validate` → investigate → propose declarative JSON workaround → re-run `validate`).

Mixing human prose into `stdout`, returning ambiguous exit codes where validation findings cannot be distinguished from crashed processes, or introducing multiple output formats prematurely adds complexity and breaks downstream parsers.

## Decision

Standardize every subcommand on a strict JSON-to-`stdout` contract with structured exit codes:

- **Pure JSON on `stdout`, diagnostics on `stderr`**:
  - Every successful subcommand serializes its typed output (`MarketstackEodEntry`, `CacheResult`, `UpdateReport`, `ImportReport`, `DailySeries`, `ValidationReport`, etc.) directly to `stdout` as JSON.
  - Pretty-printed JSON is the default for readability in terminals and diffs; a global `--compact` flag emits single-line JSON for streaming/piping workflows.
  - Errors and operational notices are written exclusively to `stderr` so `stdout` is always either valid JSON or empty on execution failure.
- **Distinct exit codes for scripting and agent loops** (refining the earlier single-crate CLI's shared exit code `2` so runtime failures and usage mistakes are clearly separated):
  - `0`: Command succeeded (and for `validate`, no diagnostics at or above `--fail-on`, which defaults to `error`).
  - `1`: Runtime, configuration, database, credential, I/O, or upstream provider error.
  - `2`: Invalid CLI arguments or usage error (`clap`).
  - `3`: `validate` executed cleanly and emitted a valid `ValidationReport` JSON on `stdout`, with one or more diagnostics at or above the configured `--fail-on` threshold (`error`, `warning`, or `never`).

## Consequences

- **Positive**: Every command composes seamlessly with `jq`, scripts, and AI agent tooling without format flags or fragile text scraping.
- **Positive**: Returning exit code `3` for `validate` findings lets CI jobs fail on data-quality errors while allowing agent tooling to distinguish "valid JSON report with findings on `stdout`" (`3`) from "broken config or unreadable DB" (`1`).
- **Trade-off**: Operators wanting tabular terminal output pipe `stdout` through `jq` or external formatters until/unless an optional table renderer is needed later.
