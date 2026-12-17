# Local changes to matrix-sdk-search 0.20.0

Upstream: https://github.com/matrix-org/matrix-rust-sdk (crate `matrix-sdk-search`, Apache-2.0, see LICENSE).
Archive SHA-256: `5b36ece7848637d7b1a9138c53e953491997958450d9b8ca5514817973e96ab1`.
Only `src/index/mod.rs` changes; the full diff is `vendor/matrix-sdk-search-0.20.0.patch`.

- The "default" text analyzer (simple tokenizer, lower case, ASCII folding) is registered on every index, so search ignores case and accents.
- `search_query`: the upstream query-syntax search. `search`: plain-text search where every word must match and the last word also matches as a prefix; user text is never parsed as tantivy query syntax (`(`, `a:b`, `"…"` raise errors upstream). Results are newest first via upstream ordering.
- `contains()` uses `search_query`.

- `RoomIndex::message_count()`: documents in the committed index (read only), for the debug «Cache» section.

Remove this directory and the `[patch]` entry once upstream offers the same.
