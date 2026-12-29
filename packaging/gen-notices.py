#!/usr/bin/env python3
"""Regenerate THIRD_PARTY_NOTICES.md from the current Cargo.lock.

Run from the repo root (needs cargo and python3):
    python3 packaging/gen-notices.py

Uses `cargo metadata --locked --all-features`, which must resolve exactly the
packages in Cargo.lock (the script fails if it doesn't). Workspace members are
skipped (they are our own crates, MIT OR Apache-2.0). Vendored crates carry a
provenance annotation below instead of the plain upstream repository URL.
"""
import json
import subprocess
import sys

ANNOTATIONS = {
    # matrix-sdk is vendored and patched; see GNOBBI-PATCH.md in the vendor dir.
    ("matrix-sdk", "0.21.0"):
        "https://github.com/matrix-org/matrix-rust-sdk — vendored with local "
        "modifications (optional receive-time response body limit; Room::leave returns Forbidden; offline thread pagination across gaps; "
        "thread summary refreshed after back-pagination; decrypt_room_event_raw; thread auto-subscribe on highlight only; "
        "link preview without retries; login keeps the client's request config; configurable request retries for room joins); provenance, "
        "modified files and license in vendor/matrix-sdk-0.21.0/GNOBBI-PATCH.md, "
        "LICENSE and vendor/matrix-sdk-0.21.0.patch.",
    ("lewton", "0.10.2"):
        "https://github.com/RustAudio/lewton — vendored with a local patch "
        "(the codebooks of a setup header are bounded before anything is allocated); provenance, "
        "modified file and license in vendor/lewton-0.10.2/GNOBBI-PATCH.md, "
        "LICENSE and vendor/lewton-0.10.2.patch.",
    ("whisper-rs-sys", "0.15.0"):
        "https://codeberg.org/tazz4843/whisper-rs — bundles whisper.cpp and ggml "
        "(MIT), see \"Native code\" below.",
    ("ct2rs-sys", "0.12.0"):
        "https://github.com/jkawamoto/ctranslate2-rs — bundles CTranslate2 "
        "(MIT), see \"Native code\" below. Modified, see `vendor/ct2rs-sys-0.12.0/GNOBBI-PATCH.md`.",
    ("sentencepiece-sys", "0.14.0"):
        "https://github.com/danieldk/sentencepiece — bundles SentencePiece "
        "(Apache-2.0), see \"Native code\" below.",
    ("matrix-sdk-search", "0.21.0"):
        "https://github.com/matrix-org/matrix-rust-sdk — vendored with local "
        "modifications (word-start and accent-insensitive plain-text search, newest first); provenance, "
        "modified file and license in vendor/matrix-sdk-search-0.21.0/GNOBBI-PATCH.md, "
        "LICENSE and vendor/matrix-sdk-search-0.21.0.patch.",
    ("matrix-sdk-ui", "0.21.0"):
        "https://github.com/matrix-org/matrix-rust-sdk — vendored with local "
        "modifications (timeline edits: invalid replacements are ignored and a bundled edit keeps its event's order); "
        "provenance, modified file and license in vendor/matrix-sdk-ui-0.21.0/GNOBBI-PATCH.md, "
        "LICENSE and vendor/matrix-sdk-ui-0.21.0.patch.",
    ("livekit", "0.15.0"):
        "https://github.com/livekit/rust-sdks — vendored with local "
        "modifications (the SFU's sif trailer is not applied; remote audio starts disabled; accepting a track opens its playout); "
        "provenance, modified files and license in vendor/livekit-0.15.0/GNOBBI-PATCH.md and "
        "vendor/livekit-0.15.0.patch.",
    ("libwebrtc", "0.5.2"):
        "https://github.com/livekit/rust-sdks — vendored with local "
        "modifications (accepting remote audio is checked and applied in one step); "
        "provenance, modified files and license in vendor/libwebrtc-0.5.2/GNOBBI-PATCH.md and "
        "vendor/libwebrtc-0.5.2.patch.",
    ("webrtc-sys", "0.4.2"):
        "https://github.com/livekit/rust-sdks — vendored with local "
        "modifications (remote audio is played only after the application accepts it); "
        "provenance, modified files and license in vendor/webrtc-sys-0.4.2/GNOBBI-PATCH.md and "
        "vendor/webrtc-sys-0.4.2.patch.",
    ("rav1d", "1.1.0"):
        "https://github.com/memorysafety/rav1d — vendored with a local patch "
        "(panics unwind to the caller instead of aborting; upstream commit "
        "6c6f463785a546dea18fd9ca0f14634c2ee0557c, to drop with the next release; assembly sources left out); "
        "provenance, modified files and license in vendor/rav1d-1.1.0/GNOBBI-PATCH.md, "
        "COPYING and vendor/rav1d-1.1.0.patch. License text below.",
}

HEADER = """# Third-party notices

Gnobbi depends on the crates below (all targets and features, from Cargo.lock). License strings are the SPDX expressions declared by each crate; full texts ship with each crate source. Generated with cargo metadata; not a legal audit.
"""

FOOTER = """
## Native code: libwebrtc (voice calls, `calls` cargo feature)

On iOS and macOS the libvpx inside this library also decodes VP8 WebM video.

- Linked only by builds with `--features calls`: the released iOS, Android, macOS, Windows x64 and Linux x86_64 packages. The Linux and Windows ARM64 packages do not contain it.
- iOS and Android: prebuilt library of LiveKit, release `webrtc-a6e4448` of https://github.com/livekit/rust-sdks, pinned by SHA-256 (`packaging/fetch-libwebrtc.sh`, `crates/matrix-call/build.rs`).
- The iOS and Android builds contain, per the `LICENSE.md` of their archives (full texts and copyright notices there): WebRTC, abseil-cpp, BoringSSL, dav1d, fft, fiat, g711, g722, libaom, libc++, libc++abi, libjpeg-turbo, libsrtp, libvpx, libyuv, llvm-libc, ooura, Opus, perfetto, pffft, protobuf, rnnoise, spl_sqrt_floor, zlib and the platform support code listed in that file. No FFmpeg and no H.264 decoder (`rtc_use_h264 = false`).
- Linux, macOS and Windows: LiveKit's builds of that release carry FFmpeg (LGPL-2.1-or-later) and OpenH264 and are not linked. A desktop build with calls links a library built from WebRTC source (https://github.com/webrtc-sdk/webrtc, revision `a6e44487fb2a1bf9d6e741fe25cb21d21d478215`) by `packaging/build-libwebrtc.sh`, with `rtc_use_h264 = false`: no FFmpeg, no OpenH264. Its components and license texts are in the `LICENSE.md` written next to the library and shipped with the package as `LICENSE-libwebrtc.md`.

## Bundled font: Noto Color Emoji

- Noto Color Emoji 2.051 (NotoColorEmoji.ttf, CBDT/CBLC colour bitmaps), Copyright 2013 Google LLC, SIL Open Font License 1.1.
- Source: https://github.com/googlefonts/noto-emoji/blob/v2.051/fonts/NotoColorEmoji.ttf (release tag v2.051, file unmodified).
- SHA-256: `72a635cb3d2f3524c51620cdde406b217204e8a6a06c6a096ff8ed4b5fd6e27b`
- File: `crates/matrix-desktop/assets/fonts/NotoColorEmoji.ttf`; license text next to it in `NotoColorEmoji-OFL.txt` (SHA-256 `6a73f9541c2de74158c0e7cf6b0a58ef774f5a780bf191f2d7ec9cc53efe2bf2`).
- The font is embedded in the Linux binary at build time (no network at run time, nothing extra in the AppImage); it is used for every emoji cluster, so the set is the same on every Linux system. macOS and Windows use the system emoji font.
- The OFL allows bundling and redistribution with software; the font is not sold by itself and is not renamed or modified.

## Bundled font: Phosphor Icons

- Phosphor Icons, version 2.1 (the version string inside both font files is «Version 2.1»). Copyright (c) 2023 Phosphor Icons (licence file of the `core` repository); the font files name the licence of the `homepage` repository, which carries Copyright (c) 2020 Phosphor Icons. The MIT texts differ only in the year.
- Source: https://github.com/phosphor-icons/core (icon set). The repository has no tag for version 2.1, so the source is not pinned to a tag.
- SHA-256 `e35b3990f6877e1a0639f47deebb509d3e0c4a3be40ea221aaccafc4b1c592e7`: `crates/matrix-desktop/assets/fonts/Phosphor-subset.ttf` (Regular weight).
- SHA-256 `c9cbf927fc276227790a78d0c55006e675a56379f99e00099ff2c1cf62ab4b87`: `crates/matrix-desktop/assets/fonts/Phosphor-Fill-subset.ttf` (Fill weight, for active and selected states).
- Both files are subsets of the upstream fonts: they contain only the glyphs the app uses, listed in `crates/matrix-desktop/src/bin/gnobbi/icons.rs`.
- The fonts are embedded in the binary at build time. Licence text (MIT):

```
MIT License

Copyright (c) 2023 Phosphor Icons

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Linux packages (AppImage and tar.gz)

Both contain the application binary (which embeds the font above) and Gnobbi's own video helper `gnobbi-video-gst` (MIT OR Apache-2.0); the AppImage adds the desktop entry, metadata and icons (own assets) and, for hosts that lack them, `libxkbcommon-x11` and `libxcb-xkb` from Ubuntu (MIT-style licences, copyright files in `usr/share/doc/gnobbi/`). The helper links dynamically to the GStreamer installed on the system (LGPL-2.1-or-later): neither package contains a GStreamer library, plugin or codec. GPU, Wayland and Vulkan libraries come from the host. The AppImage file embeds the upstream type 2 runtime from the AppImage project (MIT; it statically links squashfuse, BSD-2-Clause, and libfuse, LGPL-2.1-or-later): https://github.com/AppImage/type2-runtime

## App icons

The Gnobbi app icons (the default "minimal mark", the gnome and the monster variants) were generated with an AI image model and then only cropped and resized. They are offered under the project license (MIT OR Apache-2.0). They are not a registered trademark.

## Native code: whisper.cpp and ggml (speech-to-text)

The speech-to-text feature (cargo feature `stt-whisper`) builds whisper.cpp and ggml from the sources bundled in the `whisper-rs-sys` 0.15.0 crate. Its own license is Unlicense (see the list above).

- whisper.cpp and ggml: MIT License, Copyright (c) 2023-2024 The ggml authors. Full text: `whisper.cpp/LICENSE` in the crate source.
- Third-party code compiled into the CPU backend: the RoPE YaRN function in `ggml/src/ggml-cpu/ops.cpp`, MIT License, Copyright (c) 2023 Jeffrey Quesnelle and Bowen Peng.
- Other third-party code in the ggml source tree is not compiled in Gnobbi's build, because the backends that use it are off: CUDA, Vulkan, Metal, OpenCL, OpenBLAS, OpenMP, llamafile (Mozilla, MIT), KleidiAI (Arm, MIT) and SYCL (Intel, MIT; Codeplay and others, some files Apache-2.0 WITH LLVM-exception).
- Android packages only: `libc++_shared.so` from the Android NDK (LLVM libc++, Apache-2.0 WITH LLVM-exception, which waives the attribution terms for binary form; listed for completeness), shipped next to `libgnobbi.so` because whisper.cpp needs the C++ runtime.

## Speech model: Whisper base multilingual, ggml Q5_1

- File `ggml-base-q5_1.bin`. It is not in the app packages: the app downloads it only after the user opts in.
- Source: https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin (Hugging Face repository `ggerganov/whisper.cpp`, commit `5359861c739e955e79d9a303bcbc70fb988958b1`).
- SHA-256: `422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898`.
- Conversion to ggml: `ggerganov/whisper.cpp`, MIT License (model card at that commit: `license: mit`).
- Original weights: Whisper by OpenAI, MIT License, Copyright (c) 2022 OpenAI.

## Voice activity model: Silero VAD v5.1.2 (ggml)

- File `ggml-silero-v5.1.2.bin` (`crates/matrix-engine/vad/`), built into the `stt-whisper` builds: whisper only gets the parts of a voice note that contain speech.
- Source: https://huggingface.co/ggml-org/whisper-vad (conversion to ggml, model card `license: mit`).
- SHA-256: `29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf`.
- Original model: Silero VAD (https://github.com/snakers4/silero-vad), MIT License, Copyright (c) 2020-present Silero Team.

## Speech models: Whisper small and large-v3-turbo, ggml

- Files `ggml-small-q5_1.bin` (SHA-256 `ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb`) and `ggml-large-v3-turbo-q5_0.bin` (SHA-256 `394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2`). Not in the app packages: downloaded only when the user chooses one and asks for it, from the same repository and commit as the base model.
- Same licences as the base model: conversion MIT (`ggerganov/whisper.cpp`), original weights Whisper by OpenAI, MIT License, Copyright (c) 2022 OpenAI.

## Native code: CTranslate2 and SentencePiece (translation)

The translation feature (cargo feature `mt-local`) builds CTranslate2 from the sources bundled in the `ct2rs-sys` 0.12.0 crate (vendored, with one change to ruy) and links SentencePiece through `sentencepiece-sys` 0.14.0 (built from the sources in the crate when the system has none). Intel MKL, CUDA, oneDNN and OpenBLAS are off.

- CTranslate2: MIT License, Copyright (c) 2018- SYSTRAN. Full text: `CTranslate2/LICENSE` in the crate source.
- Compiled with it: ruy and cpu_features (Google, Apache License 2.0), spdlog (MIT, Copyright (c) 2016 Gabi Melman), BS::thread_pool (MIT, Barak Shoshany), the SSE/AVX/NEON math headers (zlib, Julien Pommier and others).
- SentencePiece: Apache License 2.0, Copyright Google Inc. With it: Abseil (Apache-2.0), darts-clone (BSD, Copyright (c) 2008-2011 Susumu Yata), esaxx (MIT, Copyright (c) 2010 Daisuke Okanohara), protobuf-lite (BSD-3-Clause, Copyright 2008 Google Inc.). Full texts in `source/third_party` of the crate source.

## Translation models: OPUS-MT (CTranslate2 int8)

- Files `opus-mt-<pair>-ct2-int8.zip` for it-en, en-it, fr-en, en-fr, de-en, en-de, es-en, en-es. They are not in the app packages: the app downloads them only after the user opts in, from https://github.com/meska/gnobbi-models/releases/tag/v1 (size and SHA-256 of each archive are pinned in `crates/matrix-desktop/src/models.rs`). Each archive carries its licence text and attribution.
- By the Language Technology Research Group at the University of Helsinki (Helsinki-NLP), https://huggingface.co/Helsinki-NLP. Source repository `Helsinki-NLP/opus-mt-<pair>` at these commits:
  - it-en: commit `42556a0848fc726f4d27399f20b19ff6f01afe11`, Apache-2.0.
  - en-it: commit `be5a254d936f1a8c8da080406ca582a6615e6658`, Apache-2.0.
  - fr-en: commit `c4aed37b318c763fd177aa449b44e3b783cc6c02`, Apache-2.0.
  - en-fr: commit `dd7f6540a7a48a7f4db59e5c0b9c42c8eea67f18`, Apache-2.0.
  - de-en: commit `1a922f3b32a8e809e17a47d4b32142d8105924e5`, Apache-2.0.
  - en-de: commit `6183067f769a302e3861815543b9f312c71b0ca4`, CC-BY-4.0.
  - es-en: commit `c96e2c5399ebfae4fc43d9669556b9afa74bb69d`, Apache-2.0.
  - en-es: commit `5bc4493d463cf000c1f0b50f8d56886a392ed4ab`, Apache-2.0.
- Modified: converted to the CTranslate2 format and quantized to int8.
- Full text of CC-BY-4.0 (en-de): https://creativecommons.org/licenses/by/4.0/.
- J. Tiedemann and S. Thottingal, "OPUS-MT - Building open translation services for the World", EAMT 2020.
"""


def main() -> int:
    meta = subprocess.run(
        ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"],
        capture_output=True, text=True, check=True,
    ).stdout
    doc = json.loads(meta)
    members = set(doc["workspace_members"])

    lines = []
    seen = set()
    for p in sorted(doc["packages"], key=lambda p: (p["name"], p["version"])):
        if p["id"] in members:
            continue
        key = (p["name"], p["version"])
        if key in seen:  # same crate reachable from several sources
            continue
        seen.add(key)
        source = ANNOTATIONS.get(key) or p.get("repository") or p.get("homepage") or ""
        lines.append(f"- {p['name']} {p['version']} — {p.get('license', 'NO LICENSE FIELD')}"
                     + (f" — {source}" if source else ""))
    with open("THIRD_PARTY_NOTICES.md", "w") as f:
        # BSD-2 wants its text in the documentation shipped with the binaries.
        with open("vendor/rav1d-1.1.0/COPYING") as copying:
            rav1d = f"\n## rav1d 1.1.0 (BSD-2-Clause)\n\n```\n{copying.read().rstrip()}\n```\n"
        f.write(HEADER + "\n" + "\n".join(lines) + "\n" + rav1d + FOOTER)
    print(f"THIRD_PARTY_NOTICES.md: {len(lines)} crates")
    return 0


if __name__ == "__main__":
    sys.exit(main())
