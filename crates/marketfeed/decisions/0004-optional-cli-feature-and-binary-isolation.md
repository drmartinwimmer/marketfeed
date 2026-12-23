# 0004. Optional CLI Feature and Binary Isolation

## Status

Superseded by [`crates/marketfeed-cli/decisions/0001-binary-consolidation-and-feature-gated-layers.md`](../../marketfeed-cli/decisions/0001-binary-consolidation-and-feature-gated-layers.md)

## Context

`marketfeed` serves two distinct audiences:

1. Rust applications embedding `marketfeed` as a library dependency.
2. Users and scripts invoking the standalone `marketfeed` CLI to query providers or parse CSV exports as JSON.

Exposing `clap` argument types in the library crate or enabling `clap` by default would pull CLI parsing dependencies into every library consumer and couple the public library API to CLI flag conventions.

## Decision

- Define an opt-in `cli` Cargo feature (`default = []`) that enables the optional `clap` dependency and gates the `[[bin]]` target (`required-features = ["cli"]`).
- Isolate all CLI argument definitions, subcommand dispatch, and `stdout` JSON printing inside the binary crate (`src/main.rs` and `src/commands.rs`), leaving the library crate (`src/lib.rs`) free of CLI types and standard-output printing.
- Enable the `cli` feature when building standalone distribution packages (such as the Nix flake package and `cargo install marketfeed --features cli`).

## Consequences

- **Positive**: Library consumers enjoy faster compiles and a smaller dependency tree with zero CLI baggage.
- **Positive**: CLI flags and subcommand ergonomics can evolve without breaking the library's public Rust API.
- **Trade-off**: Running or installing the binary via Cargo requires passing `--features cli` (or `--all-features`).
