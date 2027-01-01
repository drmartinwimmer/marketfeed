# `marketfeed-cli` Specification

`marketfeed-cli` is the command-line interface (`marketfeed`) for the [`marketfeed` crates](../../SPEC.md) (`marketfeed`, `marketfeed-cache`, and `marketfeed-series`), enabling users, scripts, and AI agents to query live market data APIs, parse exchange CSV exports, manage local SQLite caches, compose adjusted and currency-converted time series, and run offline data-quality validation.

## 1. Goals

- **Unified `marketfeed` Binary & Pure Library Core**: Consolidate all command-line tooling into a single `marketfeed` binary owned by `marketfeed-cli` (superseding `crates/marketfeed`'s optional `cli` feature so `crates/marketfeed` becomes strictly a library crate).
- **Symmetric Live & Cache Interfaces**: Group live upstream API calls under `marketfeed live <provider>` and offline CSV parsing under `marketfeed parse <source>`, keeping provider subcommand names and flags closely aligned with `marketfeed cache query <provider>` and `marketfeed cache import <source>`.
- **Optional Lean Builds**: Modularize CLI subcommands behind additive Cargo features matching the workspace dependency hierarchy (`default = ["cache", "series"]`), enabling minimal builds (`--no-default-features`) that pull zero SQLite or series dependencies as well as full-featured builds out of the box.
- **Machine-Readable JSON Contract**: Emit valid, structured JSON to `stdout` across every subcommand (pretty-printed by default, with a `--compact` option for single-line piping) while reserving `stderr` strictly for human-readable error messages and operational notices.
- **Library-Owned Defaults & Lazy Resource Loading**: Delegate default OS path resolution (`secrets.json`, `cache.json`, `cache.sqlite`, `series.json` / `series/*.json`) to `marketfeed`, `marketfeed-cache`, and `marketfeed-series`, overriding them only when explicit CLI flags are supplied and loading each resource lazily only when required by the invoked subcommand.
- **Offline-Safe Read & Validation Commands**: Guarantee that read-only commands (`parse`, `cache query`, `cache audit`, `series list`, `series query`, `series price`, `validate`) never open network connections, never load API secrets, and never mutate SQLite or configuration files.
- **Agent- and CI-Friendly `validate` Workflow**: Expose `validate` as a top-level subcommand emitting structured `ValidationReport` JSON with deterministic, distinct exit codes so CI pipelines and AI agent remediation loops can distinguish clean runs, data-quality findings, CLI usage mistakes, and runtime errors.
- **Thin, Testable Dispatch Layer**: Keep all domain, storage, path-resolution, series, and validation logic inside `marketfeed`, `marketfeed-cache`, and `marketfeed-series`, cleanly separating `clap` CLI definitions (`command/`) from thin execution handlers (`handlers/`).

## 2. Non-Goals & Architectural Boundaries

`marketfeed-cli` intentionally excludes library logic, interactive UIs, and long-running services:

- **No Domain, Storage, or Path-Evaluation Logic**: Parsing rules, default OS directory conventions, throttling calculations, time-series projection, adjustment math, FX conversion, and validation checks live exclusively in the library crates.
- **No Interactive TUI or Daemon Mode**: Terminal user interfaces belong in downstream applications, and multi-machine HTTP serving belongs in `marketfeed-server` (while `marketfeed-cli` connects to `marketfeed-server` via `marketfeed-client` behind the `remote` Cargo feature so `cache`, `series`, and `validate` commands can target a shared server while still evaluating local `--series-config` files; see [Workspace Decision 0005](../../decisions/0005-shared-cache-server-and-client-architecture.md)).
- **No Implicit Network Fetching on Read Commands**: Querying cached records, composed series, or validation diagnostics never triggers upstream HTTP requests; updates happen strictly via explicit `cache update` or `series update` subcommands.
- **No Automatic Config Mutation**: `validate` never edits declarative series or workaround files automatically; operators or external agent workflows review diagnostics and update JSON files explicitly.
- **No Blocking Throttle Sleeps by Default**: When `marketfeed-cache` reports `QuotaExceeded` or `BackoffActive`, `cache update` and `series update` surface the structured `UpdateReport` (including `retry_after` and `remaining_gaps`) immediately rather than sleeping indefinitely inside the CLI.

## 3. Cargo Features & Packaging

`marketfeed-cli` produces the `marketfeed` executable (`[[bin]] name = "marketfeed"`) with an additive feature hierarchy:

| Feature Set                                     | Enabled Dependencies                                | Exposed Subcommands / Capabilities                                                       |
| ----------------------------------------------- | --------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| `--no-default-features` _(base)_                | `marketfeed`, `clap`, `serde_json`, `chrono`        | `live` (`marketstack`, `coinmarketcap`, `oxr`), `parse` (`xetra`, `investing`)           |
| `--no-default-features --features cache`        | Base + `marketfeed-cache`                           | Base + local `cache` (`update`, `query`, `import`, `audit`)                              |
| `--no-default-features --features cache,remote` | `cache` + `marketfeed-client`                       | `cache` + remote `--server` / `--write-token-file` support                               |
| `default` (`["cache", "series", "remote"]`)     | `cache` + `marketfeed-client` + `marketfeed-series` | Full local & remote `cache` + `series` (`list`, `query`, `price`, `update`) + `validate` |

Both `series` and `remote` imply `cache`. The Nix flake package (`packages.marketfeed` / `packages.default`) and binary installations build `marketfeed-cli`, while `crates/marketfeed` remains a pure library crate.

## 4. Command Hierarchy & Interface

### 4.1 Global Options

- `--secrets-file <PATH>` _(always available)_: Override path to `secrets.json` (defaults to `MarketfeedSecrets::from_default_path()`).
- `--compact` _(always available)_: Emit compact single-line JSON instead of pretty-printed JSON on `stdout`.
- `--cache-db <PATH>` _(`cache` feature)_: Override path to the SQLite cache file (defaults to `SqliteCache::open_default(...)`). Mutually exclusive with `--server`.
- `--cache-config <PATH>` _(`cache` feature)_: Override path to `cache.json` (defaults to `CacheConfig::from_default_path()`). Mutually exclusive with `--server`.
- `--server <URL>` _(`remote` feature)_: Base URL of a `marketfeed-server` instance replacing local SQLite cache access for `cache`, `series`, and `validate` commands. Remote `cache update` and `series update` execute upstream calls on the server (using only `server_write_token` locally when writing).
- `--write-token-file <PATH>` _(`remote` feature)_: Override path to a raw write bearer token file for remote mutating commands (`cache import`, `cache update`, `series update`). When omitted, remote mutating commands fall back to `server_write_token` in `--secrets-file` or the default `secrets.json` (`ClientSecrets::from_default_path()`). Requires `--server`; never read by read-only commands.
- `--series-config <PATH>` _(`series` feature)_: Override path to a declarative series JSON file or directory (defaults to `SeriesConfig::from_default_path()`).

### 4.2 Live Query & Local Parse Subcommands (Base — Always Available)

- **`live`** _(direct online HTTP queries; loads secrets lazily; bypasses local cache)_:
  - `marketfeed live marketstack --symbols <LIST> [--from <DATE>] [--to <DATE>] [--exchange <MIC>] [--sort asc|desc] [--limit-items <N> | --limit-pages <N> | --all-pages [--all-pages-ceiling <N>]]` (`--symbol` accepted as an alias for `--symbols`)
  - `marketfeed live coinmarketcap --symbols <LIST> [--convert <LIST>]` (`--symbol` accepted as an alias for `--symbols`)
  - `marketfeed live oxr [--from <DATE> [--to <DATE>]] [--base <CUR>] [--symbols <LIST>] [--standard-only] [--max-days <N>]` _(fetches `/api/latest.json` when `--from` is omitted, or iterates inclusive calendar days in `from..=to` calling `/api/historical/{date}.json`, returning a JSON array of `OxrRates`; `--to` defaults to `--from` and ranges exceeding `--max-days` (default: 30) fail fast before sending requests)_
- **`parse`** _(strictly offline local CSV parsing; no secrets required)_:
  - `marketfeed parse xetra --file <PATH>`
  - `marketfeed parse investing --file <PATH>`

### 4.3 Cache Subcommands (`cache` Feature)

- **`cache update`** _(loads secrets lazily; opens/creates SQLite DB)_:
  - `marketfeed cache update marketstack-recent --symbols <LIST> [--force]`
  - `marketfeed cache update marketstack-history --symbol <SYM> [--from <DATE> --to <DATE>] [--force]`
  - `marketfeed cache update coinmarketcap --symbols <LIST> [--convert <LIST>] [--force]`
  - `marketfeed cache update oxr-latest [--base <CUR>] [--force]`
  - `marketfeed cache update oxr-historical --from <DATE> --to <DATE> [--base <CUR>] [--force]`
- **`cache query`** _(strictly offline; no secrets required)_:
  - `marketfeed cache query marketstack --symbol <SYM> [--from <DATE>] [--to <DATE>] [--as-of <RFC3339>]`
  - `marketfeed cache query coinmarketcap --symbol <SYM> [--from <RFC3339>] [--to <RFC3339>] [--as-of <RFC3339>]`
  - `marketfeed cache query oxr [--base <CUR>] [--from <DATE>] [--to <DATE>] [--as-of <RFC3339>]`
  - `marketfeed cache query xetra --source-key <KEY> [--from <DATE>] [--to <DATE>] [--as-of <RFC3339>]`
  - `marketfeed cache query investing --source-key <KEY> [--from <DATE>] [--to <DATE>] [--as-of <RFC3339>]`
- **`cache import`** _(offline; zero quota cost; idempotent)_:
  - `marketfeed cache import xetra --source-key <KEY> --file <CSV_PATH> [--recorded-at <RFC3339>] [--provenance <LABEL>]`
  - `marketfeed cache import investing --source-key <KEY> --file <CSV_PATH> [--recorded-at <RFC3339>] [--provenance <LABEL>]`
  - `marketfeed cache import marketstack --file <JSON_PATH> [--recorded-at <RFC3339>] [--provenance <LABEL>]`
  - `marketfeed cache import coinmarketcap --file <JSON_PATH> [--recorded-at <RFC3339>] [--provenance <LABEL>]`
  - `marketfeed cache import oxr --endpoint-kind latest|historical --file <JSON_PATH> [--recorded-at <RFC3339>] [--provenance <LABEL>]`
- **`cache audit`** _(strictly offline)_:
  - `marketfeed cache audit fetches [--provider <PROVIDER>] [--limit <N>]`
  - `marketfeed cache audit fetch --provider <PROVIDER> --id <FETCH_ID>`
  - `marketfeed cache audit history marketstack --symbol <SYM> --date <DATE>`
  - `marketfeed cache audit history coinmarketcap --symbol <SYM> --date <DATE>`
  - `marketfeed cache audit history oxr [--base <CUR>] --date <DATE>`
  - `marketfeed cache audit history xetra --source-key <KEY> --date <DATE>`
  - `marketfeed cache audit history investing --source-key <KEY> --date <DATE>`

### 4.4 Series Subcommands (`series` Feature)

- **`series list`** _(offline; does not open SQLite)_:
  - `marketfeed series list` — outputs configured symbols, canonical names, bases, display labels, aliases, and declared tracks.
- **`series query`** _(strictly offline)_:
  - `marketfeed series query <SYMBOL> [--track day|dividend|split|adjustment] [--adjustment raw|split-adjusted|total-return] [--convert <BASE>] [--granularity day|week|month|year] [--anchor first|last] [--from <DATE>] [--to <DATE>] [--as-of <RFC3339>]`
- **`series price`** _(strictly offline)_:
  - `marketfeed series price <SYMBOL> --date <DATE> [--adjustment raw|split-adjusted|total-return] [--convert <BASE>] [--as-of <RFC3339>]` — nearest-date single-point valuation returning both the resolved value and actual observation date.
- **`series update`** _(loads secrets lazily only for targeted online providers)_:
  - `marketfeed series update [--symbols <LIST>] [--providers marketstack,coinmarketcap,oxr] [--history] [--from <DATE> --to <DATE>] [--force]` — builds a `CacheUpdatePlan` from declarative series config, runs the corresponding `SqliteCache::update_*` operations, and outputs an aggregated JSON report of per-provider `UpdateReport` outcomes.

### 4.5 Validation Subcommand (`series` Feature — Top-Level)

- `marketfeed validate [--symbols <LIST>] [--as-of <RFC3339>] [--now <RFC3339>] [--min-severity info|warning|error] [--fail-on never|warning|error]`
  - Strictly offline and side-effect-free.
  - Emits structured `ValidationReport` JSON to `stdout`.
  - Default `--fail-on` is `error`.

## 5. Exit Codes

`marketfeed-cli` uses deterministic exit codes across all commands:

| Exit Code | Meaning                                                                                             |
| --------- | --------------------------------------------------------------------------------------------------- |
| `0`       | Command succeeded (and for `validate`, no diagnostics at or above `--fail-on` threshold)            |
| `1`       | Runtime, I/O, database, configuration, credential, or upstream provider error (details on `stderr`) |
| `2`       | CLI argument parsing or usage error (produced by `clap`)                                            |
| `3`       | `validate` completed cleanly but produced diagnostics at or above `--fail-on` threshold             |

## 6. Invariants

All changes to `marketfeed-cli` must preserve the following invariants (in addition to all [workspace invariants](../../SPEC.md#4-workspace-invariants)):

1. **Exclusive `marketfeed` Binary Ownership**: `marketfeed-cli` is the sole provider of the `marketfeed` executable; `crates/marketfeed` carries no CLI dependencies or binary target.
2. **Strict Feature Isolation**: Building with `--no-default-features`, `--no-default-features --features cache`, and `--all-features` all compile cleanly with zero warnings, and disabled layers do not link unused workspace crates.
3. **Strict `stdout` / `stderr` Separation**: Every successful command writes strictly valid JSON to `stdout` (nothing else); error messages and operational notices go strictly to `stderr`.
4. **Lazy Resource & Secret Loading**: Offline subcommands never read `secrets.json`; `live` and `parse` subcommands never open SQLite or read `series.json`; `series list` never opens SQLite.
5. **Library-Owned Default Paths & Explicit Override Fail-Fast Semantics**: Default path evaluation lives in the respective library crates (`marketfeed`, `marketfeed-cache`, `marketfeed-series`); CLI flags only override defaults when explicitly provided, and explicit missing or malformed paths fail fast with typed errors.
6. **Offline Read & Validate Guarantee**: `parse`, `cache query`, `cache audit`, `series list`, `series query`, `series price`, and `validate` never issue network requests or mutate SQLite.
7. **Deterministic Exit Codes**: Scripts and agents can reliably distinguish clean success (`0`), runtime/config errors (`1`), CLI usage errors (`2`), and validation threshold breaches (`3`).
8. **Clean Command / Handler Separation**: `clap` argument/subcommand definitions stay cleanly isolated from execution/fetching handlers, keeping command dispatch thin and unit-testable.

## 7. Design Decisions

Crate-specific architectural choices and their rationales are documented in [`decisions/`](./decisions/):

- [0001 — Binary Consolidation and Feature-Gated CLI Layers](./decisions/0001-binary-consolidation-and-feature-gated-layers.md)
- [0002 — Predictable Path Resolution and Lazy Resource Loading](./decisions/0002-path-resolution-and-lazy-resource-loading.md)
- [0003 — JSON `stdout` Contract and Validation Exit Codes](./decisions/0003-json-stdout-contract-and-validation-exit-codes.md)
