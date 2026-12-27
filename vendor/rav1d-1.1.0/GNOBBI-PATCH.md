# rav1d 1.1.0, vendored with a local patch

Source: crates.io `rav1d` 1.1.0 (BSD-2-Clause, see `COPYING`).

- `src/lib.rs`: the eight `dav1d_*` entry points Gnobbi calls are `extern "C-unwind"` instead of `extern "C"`, so a panic
  on a broken stream reaches the caller's `catch_unwind` instead of aborting the app (`../rav1d-1.1.0.patch`).
- The assembly sources (`*.asm`, `*.S`) are left out: the `asm` feature is not enabled.
