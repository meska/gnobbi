# Local changes to matrix-sdk-search 0.20.1

Upstream: https://github.com/matrix-org/matrix-rust-sdk (crate `matrix-sdk-search`, Apache-2.0, see LICENSE).
Archive SHA-256: `722c8d88d7770da85ae448e6292ea5beac8b03bf23702c8ccfadf4a2ce420771`.
Only `src/index/mod.rs` changes; the full diff is `vendor/matrix-sdk-search-0.20.1.patch`.

- The "default" text analyzer (simple tokenizer, lower case, ASCII folding) is registered on every index, so search ignores case and accents.
- `search_query`: the upstream query-syntax search. `search`: plain-text search where every word must match and the last word also matches as a prefix; user text is never parsed as tantivy query syntax (`(`, `a:b`, `"…"` raise errors upstream). Results are newest first via upstream ordering.
- `contains()` uses `search_query`.

- `RoomIndex::message_count()`: documents in the committed index (read only), for the debug «Cache» section.

Remove this directory and the `[patch]` entry once upstream offers the same.
