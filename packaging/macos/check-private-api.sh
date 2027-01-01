#!/bin/sh
# Fails if a macOS binary references non-public API: App Review rejects it.
# Usage: packaging/macos/check-private-api.sh <mach-o binary>
set -eu
bin=${1:?binary}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
nm -u "$bin" >"$tmp/undefined"
[ -s "$tmp/undefined" ] || { echo "no imported symbols read from $bin" >&2; exit 2; }
strings -a "$bin" >"$tmp/strings"
rc=0
# Imported symbols: window server (CGS/SLS) and other private prefixes.
if grep -E '^_(CGS[A-Z]|SLS[A-Z]|_CG|_CF[A-Z]|_CT|_AX|_LS|AXUIElementGetWindow|MGCopyAnswer)' "$tmp/undefined"; then rc=1; fi
# Resolved at run time: selectors, dlsym names and private files only show up as strings.
if grep -oE '_(help|zoomIn|zoomOut|move|wait)Cursor|_windowResize[A-Za-z]*Cursor|busyButClickableCursor|(CGS|SLS)(MainConnectionID|DefaultConnection|(Set|Get|Copy)Window)[A-Za-z]*|/PrivateFrameworks/[A-Za-z]+|HIServices\.framework/Versions/A/Resources' "$tmp/strings"; then rc=1; fi
if [ "$rc" != 0 ]; then echo "private API references in $bin (listed above)" >&2; exit 1; fi
echo "no private API references: $bin"
