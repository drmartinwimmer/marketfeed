# marketfeed-cli

[![CI](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml/badge.svg)](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/marketfeed-cli.svg)](https://crates.io/crates/marketfeed-cli)
[![Docs.rs](https://docs.rs/marketfeed-cli/badge.svg)](https://docs.rs/marketfeed-cli)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![MSRV: 1.89+](https://img.shields.io/badge/MSRV-1.89%2B-blue.svg?logo=rust)](https://www.rust-lang.org/)

Command-line interface (`marketfeed`) for the `marketfeed` crates (`marketfeed`, `marketfeed-cache`, and `marketfeed-series`), enabling live market data API queries, offline exchange CSV parsing, local SQLite cache management, adjusted and currency-converted time-series queries, and offline data-quality validation.

## Installation

```bash
# Full CLI (live queries + CSV parsing + SQLite cache + composed series + validate)
cargo install marketfeed-cli

# Minimal build (live queries & CSV parsers only; no SQLite or series dependencies)
cargo install marketfeed-cli --no-default-features

# Live queries + CSV parsers + SQLite cache (without series)
cargo install marketfeed-cli --no-default-features --features cache
```

## Overview

- **Live Queries & CSV Parsing (always available)**: `live marketstack`, `live coinmarketcap`, `live oxr`, `parse xetra`, `parse investing`
- **Cache (`cache` feature)**: `cache update`, `cache query`, `cache import`, `cache audit`
- **Remote Server (`remote` feature)**: `--server <URL>` and `--write-token-file <PATH>` targeting a shared `marketfeed-server` instance
- **Series & Validation (`series` feature)**: `series list`, `series query`, `series price`, `series update`, and top-level `validate`
- **Machine-Readable Contract**: Valid JSON on `stdout` (pretty by default, `--compact` for single-line output), errors strictly on `stderr`, and deterministic exit codes (`0` clean, `1` runtime/config error, `2` CLI usage error, `3` `validate` findings at or above `--fail-on`).

See [`SPEC.md`](./SPEC.md) and [`decisions/`](./decisions/) for full details.

## License

MIT
