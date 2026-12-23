# 0001. Binary Consolidation and Feature-Gated CLI Layers

## Status

Accepted _(supersedes [`crates/marketfeed/decisions/0004`](../../marketfeed/decisions/0004-optional-cli-feature-and-binary-isolation.md) upon implementation)_

## Context

When `marketfeed` was a single crate, its CLI lived behind an optional `cli` feature inside `crates/marketfeed` (`[[bin]] name = "marketfeed"`). Now that the workspace includes `marketfeed-cache` and `marketfeed-series`, keeping a separate CLI inside `crates/marketfeed` alongside a second `marketfeed-cli` binary would either split user workflows across two overlapping executables or force `crates/marketfeed` to depend upward on higher layers (violating Workspace Invariant #1).

At the same time, callers still need the ability to compile a lean stateless CLI without pulling in SQLite (`libsqlite3`) or time-series dependencies when they only want raw provider queries or CSV parsing.

## Decision

Consolidate the `marketfeed` executable exclusively into `crates/marketfeed-cli` and gate higher workspace layers behind additive Cargo features:

- **Single `marketfeed` binary owned by `marketfeed-cli`**:
  - Move CLI argument parsing, subcommand dispatch, and `main.rs` out of `crates/marketfeed` into `crates/marketfeed-cli`, removing `clap`, `src/main.rs`, `src/commands.rs`, and the `cli` feature from `crates/marketfeed` so `marketfeed` becomes a 100% pure library crate.
  - Preserve the binary name `marketfeed` while organizing direct online provider calls under `marketfeed live <provider>` and offline CSV parsing under `marketfeed parse <source>` so the top-level CLI remains clean and closely symmetric with `marketfeed cache query <provider>` and `marketfeed cache import <source>` (accepting a deliberate pre-1.0 CLI breaking change rather than keeping five provider names at the root).
- **Additive feature hierarchy (`default = ["cache", "series"]`)**:
  - **Base (`--no-default-features`)**: Depends only on `marketfeed` and CLI plumbing; exposes `live` and `parse` subcommands with zero SQLite or series dependencies.
  - **`cache`**: Adds optional `marketfeed-cache` dependency and enables the `cache` subcommand group (`update`, `query`, `import`, `audit`) plus `--cache-db` and `--cache-config` global flags.
  - **`series`**: Enables `cache` and adds optional `marketfeed-series` dependency, enabling the `series` subcommand group (`list`, `query`, `price`, `update`), the top-level `validate` subcommand, and `--series-config`.
  - Enable `["cache", "series"]` by default so `cargo install marketfeed-cli` and the Nix flake package ship the full-featured `marketfeed` binary out of the box, while lean builds remain one `--no-default-features` flag away.
- **Top-level `validate` subcommand**:
  - Place `validate` directly at the top level (`marketfeed validate`) rather than nesting it beneath `series` so operator checks, CI pipelines, and AI agent skills have a concise, first-class entry point aligned with Workspace Decision 0004.

## Consequences

- **Positive**: One canonical `marketfeed` binary covers every layer consistently without duplicating CLI code across crates.
- **Positive**: `crates/marketfeed` sheds `clap` and binary tests completely, staying a minimal pure library crate.
- **Positive**: Lean raw-only and raw+cache builds remain cleanly supported via Cargo feature selection.
- **Trade-off**: Removing the `cli` feature from `crates/marketfeed` is a breaking change for callers previously running `cargo install marketfeed --features cli` (appropriately handled pre-1.0 during `marketfeed-cli`'s release).
