# 0002. Predictable Path Resolution and Lazy Resource Loading

## Status

Accepted

## Context

`marketfeed-cli` coordinates up to four local resources depending on which subcommand runs:

1. API credentials (`secrets.json`) for online providers.
2. Cache policy configuration (`cache.json`) for throttling, freshness, and backoff.
3. The SQLite historical archive (`cache.sqlite`).
4. Declarative series and workaround definitions (`series.json` and/or `series/*.json`).

Eagerly loading all four resources on startup breaks offline commands (e.g., `xetra parse` failing because `secrets.json` is absent), forces raw queries to create empty SQLite files on disk, and slows down lightweight invocations. Likewise, reading implicit environment variables makes behavior harder to audit and reproduce across machines and shells.

## Decision

Follow explicit-flag-over-XDG-default path resolution with strict lazy initialization and no implicit environment-variable coupling:

- **Library-owned OS defaults via `directories::ProjectDirs("", "", "marketfeed")`**:
  - Each library crate owns its default path resolution so `marketfeed-cli`, future `marketfeed-server`, and Rust callers share identical conventions without duplicating XDG logic in the CLI:
    - Secrets (`marketfeed`): `MarketfeedSecrets::from_default_path()` → `<config_dir>/marketfeed/secrets.json`.
    - Cache policy config (`marketfeed-cache`): `CacheConfig::from_default_path()` → `<config_dir>/marketfeed/cache.json`.
    - SQLite archive (`marketfeed-cache`): `SqliteCache::open_default(...)` → `<data_dir>/marketfeed/cache.sqlite` (separating machine-managed operational state in `data_dir` from human/agent-authored JSON config in `config_dir`).
    - Declarative series config (`marketfeed-series`): `SeriesConfig::from_default_path()` → `<config_dir>/marketfeed/series.json` merged with `<config_dir>/marketfeed/series/*.json` (if present).
- **Explicit CLI flag overrides**:
  - `--secrets-file`, `--cache-config`, `--cache-db`, and `--series-config` override their respective library defaults deterministically; the CLI never computes OS directories itself.
  - Any explicitly supplied path that is missing, unreadable, or malformed fails fast with a typed error.
  - Absent default `secrets.json` or `cache.json` falls back to empty/default structs (`MarketfeedSecrets::default()`, `CacheConfig::default()`), whereas any _existing_ unreadable or malformed default file fails fast.
- **Strict lazy loading per subcommand**:
  - Offline CSV commands (`parse xetra`, `parse investing`) touch no secrets, no SQLite, and no config files.
  - Online live commands (`live marketstack`, `live coinmarketcap`, `live oxr`) load only `secrets.json`.
  - `cache query` and `cache audit` open SQLite and `cache.json` without reading `secrets.json`; `cache update` loads `secrets.json` only after parsing and only for the invoked provider.
  - `series list` reads only series config without opening SQLite or `secrets.json`.
  - `series query`, `series price`, and `validate` open SQLite + `cache.json` + series config strictly read-only without reading `secrets.json`.
  - `series update` loads `secrets.json` only when the derived `CacheUpdatePlan` actually targets an online provider.

## Consequences

- **Positive**: Clean separation between config files (`config_dir`, easy to version-control or symlink) and SQLite operational state (`data_dir`), matching Workspace Decision 0002.
- **Positive**: Offline and raw commands stay fast, self-contained, and immune to unrelated config or database errors.
- **Positive**: Predictable, self-documenting CLI invocations with zero hidden environment-variable surprises.
- **Trade-off**: Users running non-default layouts pass explicit flags (or shell aliases) rather than relying on implicit environment variables.
