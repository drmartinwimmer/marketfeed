# `marketfeed-cli` Specification

`marketfeed-cli` is the standalone, feature-gated command-line binary crate in the [`marketfeed` workspace](../../SPEC.md), providing the unified `marketfeed` CLI across raw provider queries, cache management, composed time series, and data-quality validation.

## 1. Goals

- **Unified `marketfeed` Binary & Pure Library Core**: Consolidate all command-line tooling into a single `marketfeed` binary owned by `marketfeed-cli` (superseding `crates/marketfeed`'s optional `cli` feature so `crates/marketfeed` becomes strictly a library crate).
- **Feature-Gated Lean Builds**: Modularize CLI subcommands behind additive Cargo features matching the workspace dependency hierarchy (`default = ["cache", "series"]`), enabling minimal raw-only binaries (`--no-default-features`) that pull zero SQLite or series dependencies as well as full-featured builds out of the box.
- **Machine-Readable JSON Contract**: Emit valid, structured JSON to `stdout` across every subcommand (pretty-printed by default, with a `--compact` option for single-line piping) while reserving `stderr` strictly for human-readable error messages and operational notices.
- **Predictable Path Resolution & Lazy Resource Loading**: Resolve secrets, SQLite cache databases, cache policies, and declarative series configs using explicit CLI flags overriding standard OS XDG paths (`directories::ProjectDirs`), loading each resource lazily only when required by the invoked subcommand without hidden environment-variable coupling.
- **Offline-Safe Read & Validation Commands**: Guarantee that read-only commands (`cache query`, `cache audit`, `series list`, `series query`, `series price`, `validate`) never open network connections, never load API secrets, and never mutate SQLite or configuration files.
- **Agent- and CI-Friendly `validate` Workflow**: Expose `validate` as a top-level subcommand emitting structured `ValidationReport` JSON with deterministic, distinct exit codes so CI pipelines and AI agent remediation loops can distinguish clean runs, data-quality findings, CLI usage mistakes, and runtime errors.
- **Thin, Testable Dispatch Layer**: Keep all domain, storage, series, and validation logic inside `marketfeed`, `marketfeed-cache`, and `marketfeed-series`, limiting `marketfeed-cli` to argument parsing, resource wiring, output formatting, and exit-code mapping.

## 2. Non-Goals & Architectural Boundaries

`marketfeed-cli` intentionally excludes library logic, interactive UIs, and long-running services:

- **No Domain or Storage Logic**: Parsing rules, throttling calculations, time-series projection, adjustment math, FX conversion, and validation checks live exclusively in the library crates.
- **No Interactive TUI or Daemon Mode**: Terminal user interfaces belong in downstream applications, and multi-machine HTTP serving belongs in `marketfeed-server`.
- **No Implicit Network Fetching on Read Commands**: Querying cached records, composed series, or validation diagnostics never triggers upstream HTTP requests; updates happen strictly via explicit `cache update` or `series update` subcommands.
- **No Automatic Config Mutation**: `validate` never edits declarative series or workaround files automatically; operators or external agent workflows review diagnostics and update JSON files explicitly.
- **No Blocking Throttle Sleeps by Default**: When `marketfeed-cache` reports `QuotaExceeded` or `BackoffActive`, `cache update` and `series update` surface the structured `UpdateReport` (including `retry_after` and `remaining_gaps`) immediately rather than sleeping indefinitely inside the CLI.

## 3. Cargo Features & Packaging

`marketfeed-cli` produces the `marketfeed` executable (`[[bin]] name = "marketfeed"`) with an additive feature hierarchy:

| Feature Set                              | Enabled Dependencies                         | Exposed Subcommands                                                                  |
| ---------------------------------------- | -------------------------------------------- | ------------------------------------------------------------------------------------ |
| `--no-default-features` _(base / raw)_   | `marketfeed`, `clap`, `serde_json`, `chrono` | Top-level raw providers: `marketstack`, `coinmarketcap`, `oxr`, `xetra`, `investing` |
| `--no-default-features --features cache` | Base + `marketfeed-cache`                    | Base + `cache` (`update`, `query`, `import`, `audit`)                                |
| `default` (`["cache", "series"]`)        | `cache` + `marketfeed-series`                | Base + `cache` + `series` (`list`, `query`, `price`, `update`) + `validate`          |

The `series` feature implies `cache`. When `marketfeed-cli` is implemented, the Nix flake package (`packages.marketfeed` / `packages.default`) and standalone binary installations switch to `marketfeed-cli`, and `crates/marketfeed` drops its `cli` feature and `[[bin]]` target to remain a pure library crate.

## 4. Command Hierarchy & Interface

### 4.1 Global Options

- `--secrets-file <PATH>` _(always available)_: Explicit path to `secrets.json`; overrides `<config_dir>/marketfeed/secrets.json`.
- `--compact` _(always available)_: Emit compact single-line JSON instead of pretty-printed JSON on `stdout`.
- `--cache-db <PATH>` _(`cache` feature)_: Explicit path to the SQLite cache file; overrides `<data_dir>/marketfeed/cache.sqlite`.
- `--cache-config <PATH>` _(`cache` feature)_: Explicit path to `cache.json`; overrides `<config_dir>/marketfeed/cache.json` (defaults to `CacheConfig::default()` if the default file does not exist; fails fast if an explicit `--cache-config` path is missing or invalid).
- `--series-config <PATH>` _(`series` feature)_: Explicit path to a declarative series JSON file or directory; overrides `<config_dir>/marketfeed/series.json` merged with `<config_dir>/marketfeed/series/*.json`.

### 4.2 Raw Provider Subcommands (Base — Always Available)

Preserves full continuity with the existing stateless `marketfeed` CLI:

- `marketfeed marketstack eod --symbols <LIST> [--date-from <DATE>] [--date-to <DATE>] [--exchange <MIC>] [--sort asc|desc] [--limit-items <N> | --limit-pages <N> | --all-pages [--all-pages-ceiling <N>]]`
- `marketfeed coinmarketcap quotes --symbols <LIST> [--convert <LIST>]`
- `marketfeed oxr latest [--base <CUR>] [--symbols <LIST>] [--standard-only]`
- `marketfeed oxr historical --date <DATE> [--base <CUR>] [--symbols <LIST>] [--standard-only]`
- `marketfeed xetra parse --file <PATH>`
- `marketfeed investing parse --file <PATH>`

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
  - `marketfeed cache query oxr --base <CUR> [--from <DATE>] [--to <DATE>] [--as-of <RFC3339>]`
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

### 4.4 Series Subcommands (`series` Feature)

- **`series list`** _(offline; does not open SQLite)_:
  - `marketfeed series list` — outputs configured symbols, canonical names, bases, display labels, aliases, and declared tracks.
- **`series query`** _(strictly offline)_:
  - `marketfeed series query <SYMBOL> [--track day|dividend|split|adjustment] [--adjustment raw|split-adjusted|total-return] [--convert <BASE>] [--granularity day|week|month|year] [--from <DATE>] [--to <DATE>] [--as-of <RFC3339>]`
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

1. **Exclusive `marketfeed` Binary Ownership**: `marketfeed-cli` is the sole provider of the `marketfeed` executable; `crates/marketfeed` carries no CLI dependencies or binary target once `marketfeed-cli` is active.
2. **Strict Feature Isolation**: Building with `--no-default-features`, `--no-default-features --features cache`, and `--all-features` all compile cleanly with zero warnings, and disabled layers do not link unused workspace crates.
3. **Strict `stdout` / `stderr` Separation**: Every successful command writes strictly valid JSON to `stdout` (nothing else); error messages and operational notices go strictly to `stderr`.
4. **Lazy Resource & Secret Loading**: Offline subcommands never read `secrets.json`; raw provider subcommands never open SQLite or read `series.json`; `series list` never opens SQLite.
5. **Explicit Override Fail-Fast Semantics**: Explicit `--secrets-file`, `--cache-config`, or `--series-config` paths fail with a typed error if missing or malformed; absent default config files (`secrets.json`, `cache.json`) fall back to empty/default structs while any existing malformed default file fails explicitly.
6. **Offline Read & Validate Guarantee**: `cache query`, `cache audit`, `series list`, `series query`, `series price`, and `validate` never issue network requests or mutate SQLite.
7. **Deterministic Exit Codes**: Scripts and agents can reliably distinguish clean success (`0`), runtime/config errors (`1`), CLI usage errors (`2`), and validation threshold breaches (`3`).
8. **Thin Dispatch Architecture**: Command handlers remain thin, unit-tested against in-memory/mock backends, and verified by end-to-end CLI tests without duplicating library logic.

## 7. Design Decisions

Crate-specific architectural choices and their rationales are documented in [`decisions/`](./decisions/):

- [0001 — Binary Consolidation and Feature-Gated CLI Layers](./decisions/0001-binary-consolidation-and-feature-gated-layers.md)
- [0002 — Predictable Path Resolution and Lazy Resource Loading](./decisions/0002-path-resolution-and-lazy-resource-loading.md)
- [0003 — JSON `stdout` Contract and Validation Exit Codes](./decisions/0003-json-stdout-contract-and-validation-exit-codes.md)
