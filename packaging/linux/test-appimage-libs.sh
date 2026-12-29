#!/bin/sh
# The AppImage must carry libxkbcommon-x11 (dlopen'd by the X11 window, absent on minimal hosts: the app
# panics before showing anything) and use it only when the host lacks it. Needs no build: stub binary and tool.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
arch=$(uname -m)
mkdir -p "$t/target/dist" "$t/tools"
printf '#!/bin/sh\necho "${LD_LIBRARY_PATH:-}"\n' > "$t/target/dist/gnobbi"
printf '#!/bin/sh\nexit 0\n' > "$t/tools/appimagetool-$arch"
cp "$t/tools/appimagetool-$arch" "$t/target/dist/gnobbi-video-gst"
chmod 755 "$t/target/dist/gnobbi" "$t/target/dist/gnobbi-video-gst" "$t/tools/appimagetool-$arch"
CARGO_TARGET_DIR="$t/target" APPIMAGETOOL_DIR="$t/tools" "$root/packaging/linux/build-appimage.sh" "$t/out" >/dev/null 2>&1 || true
d="$t/out/AppDir"; lib="$d/usr/lib/fallback"
for f in libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
  [ -f "$lib/$f" ] || { echo "FAIL: $f is not bundled" >&2; exit 1; }
done
# A host without the library gets the bundled copy, one that has it keeps its own.
printf '#!/bin/sh\n' > "$t/ldconfig-without"
printf '#!/bin/sh\necho "  libxkbcommon-x11.so.0 (libc6) => /usr/lib/libxkbcommon-x11.so.0"\n' > "$t/ldconfig-with"
chmod 755 "$t/ldconfig-without" "$t/ldconfig-with"
got=$(LD_LIBRARY_PATH='' LDCONFIG="$t/ldconfig-without" "$d/AppRun")
[ "$got" = "$lib" ] || { echo "FAIL: missing on host, LD_LIBRARY_PATH='$got'" >&2; exit 1; }
got=$(LD_LIBRARY_PATH='' LDCONFIG="$t/ldconfig-with" "$d/AppRun")
[ -z "$got" ] || { echo "FAIL: present on host, LD_LIBRARY_PATH='$got'" >&2; exit 1; }
echo OK
