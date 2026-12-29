# Gnobbi vendored ct2rs-sys

- Version: 0.12.0 (MIT; bundles CTranslate2, MIT, and ruy, Apache-2.0).
- Official archive: https://static.crates.io/crates/ct2rs-sys/ct2rs-sys-0.12.0.crate
- Archive SHA-256: `f830ac34c96ac3ac423a2be6856aaa3824734bc414784ac42bf48e185c8af284`.
- Change (`vendor/ct2rs-sys-0.12.0.patch`): in `CTranslate2/third_party/ruy/ruy/cpuinfo.cc`, a CPU that reports no cache gets ruy's own default sizes (32 KiB, 512 KiB) instead of aborting the process on the first translation. Detected sizes are untouched.
- Upstream: google/ruy `master` also falls back to the defaults, but marks CPU detection as failed, which turns every SIMD path off; CTranslate2 bundles an older ruy and 0.12.0 is the latest ct2rs-sys. Drop this copy when ct2rs-sys ships a ruy that handles it.
- Removed to save space, not built by Gnobbi: `CTranslate2/third_party/{cutlass,thrust}` (CUDA only: the `cuda` features do not build from this copy), `CTranslate2/third_party/googletest` and `CTranslate2/third_party/ruy/third_party/googletest` (tests only).
