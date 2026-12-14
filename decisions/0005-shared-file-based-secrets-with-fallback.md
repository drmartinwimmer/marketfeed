# 0005. Shared File-Based Secrets with Fallback and Lazy CLI Loading

## Status

Accepted

## Context

Online providers require API credentials (`marketstack_access_key`, `coinmarketcap_api_key`, `oxr_app_id`). Both the `marketfeed` CLI and downstream applications built on `marketfeed` need a consistent way to store and resolve these keys. Reading ambient environment variables across modules conflicts with the repository's code-hygiene rules and makes multi-tool credential sharing fragile, while eagerly requiring a secrets file on every CLI invocation would unnecessarily break offline CSV commands.

## Decision

- Provide `MarketfeedSecrets` in the library crate backed by a standard JSON file (`secrets.json`) located via OS-conventional user configuration directories (`directories::ProjectDirs`).
- Support three explicit loading paths:
  1. `from_default_path()` — loads `<config_dir>/marketfeed/secrets.json`, returning empty defaults if absent.
  2. `from_search_path(config_dir)` — checks `<config_dir>/secrets.json` first (allowing downstream apps to store credentials in their own config directory) and falls back to the default `marketfeed` directory if absent.
  3. `from_path(path)` — loads an explicit file path (used by `--secrets-file` in the CLI) and fails loudly if the file does not exist.
- Always surface I/O and JSON deserialization errors when an existing secrets file cannot be read or parsed.
- In the CLI binary, load secrets lazily only for online provider subcommands (`marketstack`, `coinmarketcap`, `oxr`), so offline CSV subcommands (`xetra`, `investing`) succeed without any secrets file.
- Validate credentials eagerly in online client constructors and calls, rejecting empty or whitespace-only keys with dedicated error variants.

## Consequences

- **Positive**: Downstream binaries and the `marketfeed` CLI share a single credential file format and lookup order with zero duplication.
- **Positive**: Offline CSV workflows work out of the box with no configuration.
- **Positive**: Misconfigured or corrupted secrets files fail immediately with clear path-contextualized errors rather than silently falling back to empty keys.
- **Trade-off**: Credentials are not read from environment variables automatically; callers wishing to source keys from environment variables or a secret manager pass them directly to provider client constructors.
