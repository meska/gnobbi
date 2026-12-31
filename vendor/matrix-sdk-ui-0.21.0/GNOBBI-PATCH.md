# Gnobbi vendored matrix-sdk-ui

- Version: 0.21.0 (Apache-2.0).
- Official archive: https://static.crates.io/crates/matrix-sdk-ui/matrix-sdk-ui-0.21.0.crate
- Archive SHA-256: `16fd6421459b4fb86a563f15075ad6bccb76404c7588b4240e0bb39ea731efac`.
- `src/sync_service.rs` (offline mode): a sliding sync rejected with a 400 (not `M_UNKNOWN_POS`) is repeated after 1, 2, 4, 8, 16, then 30 s; each of the two syncs counts its own rejections and its own success resets them. Upstream retried as soon as `/versions` answered, a tight loop. Test: `crates/matrix-engine/tests/sync_backoff.rs`.
- `src/timeline/controller/aggregations.rs` (`resolve_edits`):
  - Edits received from the server are validated while the latest one is chosen, not only after. Upstream picked the latest by position and, if it was invalid (e.g. an `m.replace` by another user), showed the original again, so any room member could undo other people's edits.
  - A bundled edit is ordered by its own event when the timeline knows it, and by the event that bundled it only otherwise. Upstream let the bundled copy move the latest edit back to the original's position, so an older edit won after back-pagination.
  - Upstream status (checked on 0.21.0, 28/12/2026): `main` of matrix-org/matrix-rust-sdk has the same selection code; no issue or PR known. Drop this patch when upstream fixes it.
- `src/timeline/thread_list_service.rs` (`build_event`): the time of an entry is the event's own `origin_server_ts` (never in the future). Upstream's `TimelineEvent::timestamp` gave a bundled latest reply its root's time, so the thread list could not be ordered by last activity. Upstream issue or PR: none known. Test: `disposable_thread_replies_count_in_the_room_badge`.
- Added distribution files only: this document and `LICENSE` (same upstream revision as `.cargo_vcs_info.json`, 4ce4c515).
- `../matrix-sdk-ui-0.21.0.patch` reproduces this directory from the extracted official archive, excluding `GNOBBI-PATCH.md` and `LICENSE`.
