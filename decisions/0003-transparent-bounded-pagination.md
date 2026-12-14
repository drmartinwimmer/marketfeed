# 0003. Transparent, Bounded Pagination

## Status

Accepted

## Context

Paginated REST endpoints such as Marketstack `/v2/eod` expose offset/limit paging (`offset`, `limit`, `count`, `total`). Requiring every caller to re-implement paging loops invites off-by-one bugs and duplicated boilerplate. Conversely, an unbounded "fetch everything" loop risks exhausting paid API request quotas or spinning indefinitely if an upstream server returns malformed pagination metadata (such as `count == 0` with `offset < total`).

## Decision

Provide a shared declarative pagination model (`marketfeed::pagination`) and handle page iteration transparently inside paginated clients:

- Express caller intent through `PageLimit`:
  - `Items(NonZero<u16>)` — a single page of up to `N` items (validated against the provider's per-page maximum).
  - `Pages(NonZero<u8>)` — up to `N` full-sized pages concatenated into a single `Vec`.
  - `All` — iterate through all remaining pages up to a configurable safety ceiling.
- Enforce type-level non-zero limits via `NonZero` integers so zero-sized requests are unrepresentable.
- Terminate iteration immediately when `PaginationMeta::next_offset()` returns `None` (either `count == 0` or `offset + count >= total`).
- Guard `PageLimit::All` with a default safety ceiling (100 pages on `MarketstackClient`), configurable via `with_all_pages_ceiling` (and `--all-pages-ceiling` in the CLI) for intentional large backfills.

## Consequences

- **Positive**: Callers write concise queries and receive a single unified `Vec` of entries without manual offset bookkeeping.
- **Positive**: API quota usage is protected against runaway or infinite pagination loops by default, while still permitting explicit overrides when needed.
- **Trade-off**: All fetched pages are buffered in memory before returning; streaming pagination is not currently exposed.
