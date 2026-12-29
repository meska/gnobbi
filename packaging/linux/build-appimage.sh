#!/bin/sh
# Builds Gnobbi-<architecture>.AppImage from the dist binaries: gnobbi and the video helper it was pinned to (README, "Linux video helper").
# The binary's direct libraries are base-system ones and GPU/Wayland/Vulkan libs are dlopen'd from the host. Only
# libxkbcommon-x11 (dlopen'd for X11 windows, absent on minimal hosts) is bundled, as a fallback for hosts without it.
# Usage: packaging/linux/build-appimage.sh [output-dir]   (needs mksquashfs; appimagetool is fetched once into $APPIMAGETOOL_DIR)
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
src="$root/packaging/linux"
APP_ID=net.meskatech.gnobbi
arch=$(uname -m)
case "$arch" in x86_64|aarch64) ;; *) echo "unsupported architecture: $arch" >&2; exit 1 ;; esac
NAME=Gnobbi-$arch.AppImage
out=${1:-$root/artifacts/appimage}
bin="${CARGO_TARGET_DIR:-$root/target}/dist/gnobbi"
[ -x "$bin" ] || { echo "build first: cargo build --locked -p matrix-desktop --features linux-vault,stt-whisper --profile dist" >&2; exit 1; }
helper="${bin%/*}/gnobbi-video-gst"
[ -x "$helper" ] || { echo "build first: cargo build --locked -p gnobbi-video-gst --profile dist" >&2; exit 1; }
command -v mksquashfs >/dev/null || { echo "mksquashfs (squashfs-tools) is required" >&2; exit 1; }
tooldir=${APPIMAGETOOL_DIR:-$HOME/.local/share/appimagetool}; tool="$tooldir/appimagetool-$arch"
if [ ! -x "$tool" ]; then
  mkdir -p "$tooldir"
  curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
  chmod 755 "$tool"; sha256sum "$tool" > "$tooldir/appimagetool-$arch.sha256"
fi
mkdir -p "$out"; d="$out/AppDir"; rm -rf "$d"
mkdir -p "$d/usr/bin" "$d/usr/share/metainfo" "$d/usr/share/applications"
for s in 16 32 64 128 256 512; do mkdir -p "$d/usr/share/icons/hicolor/${s}x${s}/apps"; cp "$src/icon-$s.png" "$d/usr/share/icons/hicolor/${s}x${s}/apps/$APP_ID.png"; done
cp "$src/icon-512.png" "$d/$APP_ID.png"
cp "$bin" "$d/usr/bin/gnobbi"
cp "$helper" "$d/usr/bin/gnobbi-video-gst" # byte for byte: gnobbi pins its length and SHA-256
cp "$src/$APP_ID.desktop" "$d/$APP_ID.desktop"; cp "$src/$APP_ID.desktop" "$d/usr/share/applications/"
cp "$src/$APP_ID.metainfo.xml" "$d/usr/share/metainfo/"
# Own licences and the third-party dependency notices ship with the package.
mkdir -p "$d/usr/share/doc/gnobbi"
cp "$root/THIRD_PARTY_NOTICES.md" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$d/usr/share/doc/gnobbi/"
[ -z "${LK_CUSTOM_WEBRTC:-}" ] || cp "$LK_CUSTOM_WEBRTC/LICENSE.md" "$d/usr/share/doc/gnobbi/LICENSE-libwebrtc.md"
mkdir -p "$d/usr/lib/fallback"
for l in libxkbcommon-x11.so.0:libxkbcommon-x11-0 libxcb-xkb.so.1:libxcb-xkb1; do
  cp -L "/usr/lib/$arch-linux-gnu/${l%:*}" "$d/usr/lib/fallback/"
  cp "/usr/share/doc/${l#*:}/copyright" "$d/usr/share/doc/gnobbi/copyright.${l#*:}"
done
cat > "$d/AppRun" <<'L'
#!/bin/sh
# Native Wayland when the session has one; the profile lives in the XDG data directory.
HERE=$(dirname "$(readlink -f "$0")")
[ -z "${WAYLAND_DISPLAY:-}" ] || unset DISPLAY
"${LDCONFIG:-/sbin/ldconfig}" -p 2>/dev/null | grep -q 'libxkbcommon-x11\.so\.0' ||
  export LD_LIBRARY_PATH="$HERE/usr/lib/fallback${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
exec "$HERE/usr/bin/gnobbi" "$@"
L
chmod 755 "$d/AppRun"
rm -f "$out/$NAME"
ARCH="$arch" "$tool" --appimage-extract-and-run --no-appstream "$d" "$out/$NAME" > "$out/package.log" 2>&1 || { tail -5 "$out/package.log"; exit 1; }
ldd "$bin" > "$out/ldd.txt"; grep -c 'not found' "$out/ldd.txt" || true
ls -l "$out/$NAME"
