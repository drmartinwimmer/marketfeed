# 0002. Synchronous Blocking HTTP with Pure-Rust TLS

## Status

Accepted

## Context

`marketfeed`'s online providers (`marketstack`, `coinmarketcap`, `oxr`) perform straightforward request/response REST queries for CLI commands and batch data-ingestion tools. Introducing an `async` public API would force every library consumer to adopt an async runtime (such as `tokio`), and relying on system TLS bindings (such as OpenSSL) complicates cross-platform builds and reproducible Nix packaging.

At the same time, deterministic unit testing of HTTP clients requires pointing requests at a local mock server without exposing arbitrary endpoint overrides as part of the public library API.

## Decision

- Use `reqwest::blocking::Client` with `default-features = false` and pure-Rust TLS (`rustls-tls`), keeping all provider client methods synchronous.
- Target each provider's canonical HTTPS base URL in the public `new(...)` constructors, and gate custom `with_base_url(...)` constructors behind `#[cfg(test)]` for local mock testing.

## Consequences

- **Positive**: Lightweight, ergonomic synchronous API with no mandatory async runtime for callers.
- **Positive**: Self-contained pure-Rust TLS avoids system OpenSSL dependency issues across Linux, macOS, and Nix builds.
- **Positive**: Public client surfaces stay minimal and cannot accidentally be misconfigured to point at untrusted hosts.
- **Trade-off**: Callers requiring high-concurrency non-blocking I/O must offload calls to a blocking thread pool or introduce an async interface in a future major revision.
