# 0003. Synchronous-First APIs with Async-Ready Boundaries

## Status

Accepted

## Context

`marketfeed` intentionally uses synchronous blocking HTTP clients (`reqwest::blocking` with `rustls-tls`) to keep CLI tools and batch consumers simple and free of mandatory async runtimes. As the workspace grows to include caching, throttling, time-series construction, and validation, there is a plausible future need for a long-running local service or daemon that serves concurrent requests asynchronously.

Introducing `async` across all crates prematurely would add substantial API complexity, ecosystem coupling (runtime selection, `Send`/`Sync` bounds, async trait friction), and cognitive overhead before a daemon actually exists. Conversely, baking blocking I/O or thread-local state directly into domain logic would make a future async transition painful.

## Decision

Keep the public APIs of `marketfeed`, `marketfeed-cache`, `marketfeed-series`, and `marketfeed-cli` synchronous for now, while enforcing async-ready architectural boundaries across all crates so a future `marketfeed-server` crate can wrap them cleanly:

- **Decouple pure domain logic from I/O**: Data parsing, time-series merging, split/dividend adjustments, FX conversion, workaround application, and validation operate purely on in-memory data or explicit inputs without performing hidden network or filesystem I/O.
- **Avoid process-global or thread-local state**: All stateful components (HTTP clients, SQLite handles, throttle state, configuration) are passed explicitly rather than accessed via globals or thread-locals.
- **Isolate blocking I/O at explicit boundaries**: Network requests, throttling waits, and SQLite transactions are encapsulated behind narrow boundary types so an async runtime or daemon wrapper can later offload or replace the I/O boundary without altering core domain models or algorithms.

## Consequences

- **Positive**: Immediate ergonomics and minimal dependency footprint for synchronous CLI tools and library consumers.
- **Positive**: Core series, workaround, and validation logic is trivially reusable inside a future async service or daemon with zero rewrite.
- **Trade-off**: High-concurrency callers wishing to use the crates from an async runtime in the near term must bridge I/O calls via a blocking thread pool (e.g., `spawn_blocking`) until an async facade is introduced.
