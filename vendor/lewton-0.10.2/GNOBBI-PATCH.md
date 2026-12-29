# lewton 0.10.2, vendored with a local patch

Source: crates.io `lewton` 0.10.2 (MIT OR Apache-2.0, see `LICENSE`).

- `src/header.rs` (`read_codebook`): the codebooks of one setup header may declare at most 2^17 entries and 2^20 values
  (entries times dimensions) in total, and none without dimensions, checked before anything is allocated. Without this a
  setup header of 30 bytes made the decoder take gigabytes or abort the process (`../lewton-0.10.2.patch`).
- `read_header_comment` is left as it is and trusts lengths from the file: Gnobbi never calls it, nor
  `inside_ogg::OggStreamReader`, which does.
