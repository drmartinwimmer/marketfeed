# marketfeed-client

[![CI](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml/badge.svg)](https://github.com/drmartinwimmer/marketfeed/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![MSRV: 1.89+](https://img.shields.io/badge/MSRV-1.89%2B-blue.svg?logo=rust)](https://www.rust-lang.org/)

Synchronous HTTP client (`RemoteCache`) implementing `marketfeed-cache` traits for shared `marketfeed-server` deployments.

## Capabilities

- Drop-in `MarketfeedCache`, `MarketfeedCacheAudit`, and `MarketfeedCacheImport` implementations backed by `marketfeed-server`.
- Single-round-trip `batch_query` support for multi-symbol workloads such as `marketfeed-series` validation.
- Predictable config (`client.json`) and shared file-based secrets (`secrets.json` via `ClientSecrets`) loading with explicit override support.
- Split read/write auth: unauthenticated read/audit requests alongside bearer-token authenticated imports and cache updates.
- Pure-Rust TLS (`rustls-tls`) via `reqwest::blocking` with configurable timeouts.

## Specification

- Crate specification: [`SPEC.md`](./SPEC.md)
- Crate design decisions: [`decisions/`](./decisions/)
- Workspace specification: [`../../SPEC.md`](../../SPEC.md)

## License

MIT
