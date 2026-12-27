# rav1d 1.1.0, vendored with a local patch

Source: crates.io `rav1d` 1.1.0 (BSD-2-Clause, see `COPYING`).

- `src/lib.rs`: the eight `dav1d_*` entry points Gnobbi calls are `extern "C-unwind"` instead of `extern "C"`, so a panic
  in the decoder itself reaches the caller's `catch_unwind` instead of aborting the app (`../rav1d-1.1.0.patch`).
- `src/decode.rs`: the error path no longer unwraps a missing frame header (it panicked on almost every broken stream
  and leaked the frames). This is upstream commit `6c6f463785a546dea18fd9ca0f14634c2ee0557c` (memorysafety/rav1d,
  not in a release yet): remove this hunk with the next release.
- Limit: only the eight entry points are `C-unwind`. The DSP functions stay `extern "C"` even without assembly
  (`src/wrap_fn_ptr.rs`), so a panic inside one of them still aborts the process.
- The assembly sources (`*.asm`, `*.S`) are left out: the `asm` feature is not enabled.
