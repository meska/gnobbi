#!/bin/sh
# Mac App Store / TestFlight package of Gnobbi from the dist binary
# (cargo build --locked -p matrix-desktop --features mac-vault,stt-whisper,stt-apple,mt-local,calls --profile dist,
# with LK_CUSTOM_WEBRTC set, see ../build-libwebrtc.sh).
# Needs, in the login keychain of the user running it (a GUI-session user, e.g. the CI LaunchAgent):
#   "Apple Distribution", "3rd Party Mac Developer Installer" identities and a Mac App Store provisioning
#   profile named "Gnobbi Mac App Store" in ~/Library/MobileDevice/Provisioning Profiles.
# Usage: packaging/macos/build-testflight.sh [output-dir]       -> output-dir/Gnobbi.app (signed, sandboxed) and Gnobbi.pkg
# Env: GNOBBI_BUILD (integer, default = commit count), GNOBBI_VERSION (default 1.0.1)
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
OUT=${1:-$root/artifacts/macos}
TEAM=T4RJLVSR79; BID=net.meskatech.gnobbi; APPID="$TEAM.$BID"
VERSION=${GNOBBI_VERSION:-1.0.1}
BUILD=${GNOBBI_BUILD:-$(git -C "$root" rev-list --count HEAD)}
bin="${CARGO_TARGET_DIR:-$root/target}/dist/gnobbi"
[ -x "$bin" ] || { echo "build first: cargo build --locked -p matrix-desktop --features mac-vault,stt-whisper,stt-apple,mt-local,calls --profile dist" >&2; exit 1; }
lipo -archs "$bin" | grep -q arm64 || { echo "binary is not arm64" >&2; exit 1; }
"$root/packaging/macos/check-private-api.sh" "$bin"
PROFILE=$(grep -l -a "Gnobbi Mac App Store" "$HOME/Library/MobileDevice/Provisioning Profiles/"*.provisionprofile 2>/dev/null | head -1 || true)
[ -n "$PROFILE" ] || { echo "provisioning profile 'Gnobbi Mac App Store' missing" >&2; exit 2; }
rm -rf "$OUT"; mkdir -p "$OUT"
APP="$OUT/Gnobbi.app"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$bin" "$APP/Contents/MacOS/Gnobbi"
"$root/packaging/macos/info-plist.sh" "$BID" "$VERSION" "$BUILD" > "$APP/Contents/Info.plist"
cp "$PROFILE" "$APP/Contents/embedded.provisionprofile"
cp "$root/packaging/macos/Gnobbi.icns" "$APP/Contents/Resources/Gnobbi.icns"
cp "$root/packaging/apple/PrivacyInfo.xcprivacy" "$APP/Contents/Resources/"
cp "$root/THIRD_PARTY_NOTICES.md" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$APP/Contents/Resources/"
# libwebrtc's own notices, for a build with calls
[ -z "${LK_CUSTOM_WEBRTC:-}" ] || cp "$LK_CUSTOM_WEBRTC/LICENSE.md" "$APP/Contents/Resources/LICENSE-libwebrtc.md"
cat > "$OUT/app.entitlements" <<E2
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>com.apple.security.app-sandbox</key><true/>
<key>com.apple.security.files.user-selected.read-write</key><true/>
<key>com.apple.security.files.downloads.read-write</key><true/>
<key>com.apple.security.network.client</key><true/>
<!-- calls: WebRTC receives media on its own UDP ports -->
<key>com.apple.security.network.server</key><true/>
<key>com.apple.security.device.audio-input</key><true/>
<key>com.apple.security.device.camera</key><true/>
<key>com.apple.application-identifier</key><string>$APPID</string>
<key>com.apple.developer.team-identifier</key><string>$TEAM</string>
<key>keychain-access-groups</key><array><string>$APPID</string></array>
</dict></plist>
E2
# a restrictive umask (service accounts) would leave root-only files in the bundle: App Store Connect rejects it (90255)
chmod -R u+rwX,go+rX "$APP"
codesign --force --timestamp -s "Apple Distribution" --entitlements "$OUT/app.entitlements" "$APP"
codesign --verify --strict --deep --verbose=2 "$APP"
productbuild --component "$APP" /Applications --sign "3rd Party Mac Developer Installer" "$OUT/Gnobbi.pkg"
echo "built Gnobbi $VERSION ($BUILD): $OUT/Gnobbi.pkg"
