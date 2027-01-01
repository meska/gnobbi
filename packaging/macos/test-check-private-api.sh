#!/bin/sh
# Check for check-private-api.sh (macOS only: it needs cc, nm).
set -eu
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
build() { printf '%s\n' "$2" | cc -x c - -o "$tmp/$1" -Wl,-undefined,dynamic_lookup; }
build clean 'int puts(const char *); int main(void) { return puts("zoomInCursor"); }'
build symbol 'int CGSSetWindowBackgroundBlurRadius(void); int main(void) { return CGSSetWindowBackgroundBlurRadius(); }'
build selector 'int puts(const char *); int main(void) { return puts("_windowResizeNorthWestCursor"); }'
"$here/check-private-api.sh" "$tmp/clean"
for bad in symbol selector; do
    if "$here/check-private-api.sh" "$tmp/$bad" 2>/dev/null; then echo "FAIL: $bad accepted" >&2; exit 1; fi
done
echo "ok: check-private-api.sh"
