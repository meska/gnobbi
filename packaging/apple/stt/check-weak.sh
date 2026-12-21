#!/usr/bin/env bash
# Proves the app still starts below 26: every undefined symbol the wrapper takes from the Speech
# module must be weak at the app's deployment targets (macOS 12, iOS 17). Run on macOS with Xcode 26.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$(mktemp -d)}
build() { # <sdk> <target>
  xcrun --sdk "$1" swiftc -sdk "$(xcrun --sdk "$1" --show-sdk-path)" -target "$2" -swift-version 5 -O \
    -parse-as-library -emit-library -static -module-name gnobbi_stt "$here/gnobbi_stt.swift" -o "$out/lib-$1.a"
}
build macosx arm64-apple-macos12.0
build iphoneos arm64-apple-ios17.0
for sdk in macosx iphoneos; do
  lib=$out/lib-$sdk.a
  echo "== $sdk"
  otool -l "$lib" | awk '/minos/{print "minos", $2}' | sort | uniq -c
  nm -gm "$lib" | grep -E '_gnobbi_stt_(availability|install|transcribe)$' | sed 's/^[0-9a-f ]*//'
  nm -m "$lib" | grep '(undefined)' | grep -E 'Speech|SpeechAnalyzer|SpeechTranscriber|AssetInventory' > "$out/speech-$sdk.txt" || true
  echo "speech undefined: $(wc -l < "$out/speech-$sdk.txt"), weak: $(grep -c 'weak' "$out/speech-$sdk.txt" || true)"
  if grep -v 'weak' "$out/speech-$sdk.txt" | grep -v 'Speech\.framework\|libswift'; then echo "NOT WEAK: $sdk" >&2; exit 1; fi
done
