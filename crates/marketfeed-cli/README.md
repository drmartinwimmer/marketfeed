# marketfeed-cli

[![CI](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml/badge.svg)](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/marketfeed-cli.svg)](https://crates.io/crates/marketfeed-cli)
[![Docs.rs](https://docs.rs/marketfeed-cli/badge.svg)](https://docs.rs/marketfeed-cli)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![MSRV: 1.89+](https://img.shields.io/badge/MSRV-1.89%2B-blue.svg?logo=rust)](https://www.rust-lang.org/)

Standalone, feature-gated `marketfeed` command-line binary for querying online market data APIs, parsing exchange CSV exports, managing local SQLite caches, querying composed time series, and running offline data-quality validation.

## Installation

```bash
# Full CLI (raw providers + SQLite cache + composed series + validate)
cargo install marketfeed-cli

# Lean stateless CLI (raw providers & CSV parsers only; no SQLite)
cargo install marketfeed-cli --no-default-features

# Raw providers + SQLite cache without series
cargo install marketfeed-cli --no-default-features --features cache
```

## Overview

- **Raw Providers (always available)**: `marketstack eod`, `coinmarketcap quotes`, `oxr latest|historical`, `xetra parse`, `investing parse`
- **Cache (`cache` feature)**: `cache update`, `cache query`, `cache import`, `cache audit`
- **Series & Validation (`series` feature)**: `series list`, `series query`, `series price`, `series update`, and top-level `validate`
- **Machine-Readable Contract**: Valid JSON on `stdout` (pretty by default, `--compact` for single-line output), errors strictly on `stderr`, and deterministic exit codes (`0` clean, `1` runtime/config error, `2` CLI usage error, `3` `validate` findings at or above `--fail-on`).

See [`SPEC.md`](./SPEC.md) and [`decisions/`](./decisions/) for full details.

## License

MIT
