#!/bin/sh
# Checks finished Linux packages: gnobbi accepts the video helper next to it (--self-check) and no other
# program or library is inside, so no codec or GStreamer plugin can slip in. Lists the contents.
# Usage: packaging/linux/check-package.sh <Gnobbi-*.AppImage | gnobbi-*.tar.gz>...
set -eu
export LC_ALL=C
[ $# -gt 0 ] || { echo "usage: $0 <package>..." >&2; exit 1; }
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
fail() { echo "FAIL: $pkg: $*" >&2; exit 1; }
for pkg in "$@"; do
  file=$(readlink -f "$pkg"); d="$t/x"; rm -rf "$d"; mkdir "$d"
  case "$pkg" in
    *.AppImage)
      (cd "$d" && "$file" --appimage-extract >/dev/null); d="$d/squashfs-root"
      want='usr/bin/gnobbi
usr/bin/gnobbi-video-gst
usr/lib/fallback/libxcb-xkb.so.1
usr/lib/fallback/libxkbcommon-x11.so.0'
      notices=usr/share/doc/gnobbi/THIRD_PARTY_NOTICES.md ;;
    *.tar.gz)
      tar -C "$d" -xzf "$file"
      want='gnobbi
gnobbi-video-gst'
      notices=THIRD_PARTY_NOTICES.md ;;
    *) fail "unknown package type" ;;
  esac
  echo "== $pkg"; (cd "$d" && find . ! -type d | sed 's|^\./||' | sort)
  elf=$(cd "$d" && find . -type f | sed 's|^\./||' | sort | while read -r f; do
    [ "$(head -c4 "$f" | tail -c3)" != ELF ] || echo "$f"; done)
  [ "$elf" = "$want" ] || fail "unexpected or missing binaries, found: $(echo $elf)"
  [ -s "$d/$notices" ] || fail "no $notices"
  rc=0
  case "$pkg" in
    *.AppImage) "$file" --appimage-extract-and-run --self-check || rc=$? ;;
    *) "$d/gnobbi" --self-check || rc=$? ;;
  esac
  [ "$rc" = 0 ] || fail "self-check exit $rc (1 no pin, 2 helper missing, 3 helper differs)"
  echo "OK: $pkg"
done
