# Gnobbi vendored matrix-sdk-ui

- Version: 0.20.1 (Apache-2.0).
- Official archive: https://static.crates.io/crates/matrix-sdk-ui/matrix-sdk-ui-0.20.1.crate
- Archive SHA-256: `d966437257210a1816d389be52f7a4e3b3f4ba313813710f230d8a2413880ac5`.
- Only `src/timeline/controller/aggregations.rs` changes (`resolve_edits`):
  - Edits received from the server are validated while the latest one is chosen, not only after. Upstream picked the latest by position and, if it was invalid (e.g. an `m.replace` by another user), showed the original again, so any room member could undo other people's edits.
  - A bundled edit is ordered by its own event when the timeline knows it, and by the event that bundled it only otherwise. Upstream let the bundled copy move the latest edit back to the original's position, so an older edit won after back-pagination.
  - Upstream status (26/12/2026): `main` of matrix-org/matrix-rust-sdk has the same selection code; no issue or PR known. Drop this patch when upstream fixes it.
- Added distribution files only: this document and `LICENSE` (same upstream revision as `.cargo_vcs_info.json`, 055c8700).
- `../matrix-sdk-ui-0.20.1.patch` reproduces this directory from the extracted official archive, excluding `GNOBBI-PATCH.md` and `LICENSE`.
