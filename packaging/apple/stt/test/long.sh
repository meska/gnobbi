#!/bin/sh
# macOS 26+ with the it-IT speech asset. A 4:22 note whose speech is all at the start must not come back empty.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
say -v Alice -o "$out/a.aiff" "Girasole. Oggi controlliamo il magazzino, poi chiamiamo il fornitore e prepariamo la consegna per domani mattina."
afconvert -f WAVE -d LEF32@16000 -c 1 "$out/a.aiff" "$out/a.wav"
# Raw f32 samples, padded with silence to 262 s.
python3 - "$out/a.wav" "$out/a.f32" <<'EOF'
import sys
wav = open(sys.argv[1], 'rb').read()
at = 12
while wav[at:at+4] != b'data':
    at += 8 + int.from_bytes(wav[at+4:at+8], 'little')
pcm = wav[at+8:at+8+int.from_bytes(wav[at+4:at+8], 'little')]
open(sys.argv[2], 'wb').write(pcm.ljust(262 * 16000 * 4, b'\0'))
EOF
cp "$here/long.swift" "$out/main.swift" # top-level code is only allowed in main.swift
swiftc -swift-version 5 -suppress-warnings "$here/../gnobbi_stt.swift" "$out/main.swift" -o "$out/long"
"$out/long" "$out/a.f32"
