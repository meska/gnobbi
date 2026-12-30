#!/bin/sh
# iOS spike (simulator only): builds gnobbi and wraps it in Gnobbi.app. No Xcode project: winit's run() calls UIApplicationMain itself.
# Usage (macOS with Rust + Xcode): packaging/ios/bundle-sim.sh [target-dir] [debug|dist]   then: xcrun simctl install <udid> <target-dir>/ios/Gnobbi.app
set -eu
t=${1:-target}; prof=${2:-debug}; triple=aarch64-apple-ios-sim; here=$(cd "$(dirname "$0")" && pwd)
flag=; out=debug; [ "$prof" = debug ] || { flag="--profile $prof"; out=$prof; }
# GNOBBI_CALLS=1 adds voice calls (needs LK_CUSTOM_WEBRTC, see ../fetch-libwebrtc.sh).
# The entitlements go in a __TEXT section: the simulator reads them from there, and a codesign --entitlements signature is refused at launch.
CARGO_TARGET_DIR=$t cargo rustc --locked $flag -p matrix-desktop --bin gnobbi --target $triple --features ios-vault,stt-whisper,stt-apple,mt-local${GNOBBI_CALLS:+,calls} -- \
  -C link-arg=-Wl,-sectcreate,__TEXT,__entitlements,"$here/sim.entitlements"
app=$t/ios/Gnobbi.app; rm -rf "$app"; mkdir -p "$app"
cp "$t/$triple/$out/gnobbi" "$app/"; cp "$here/Info.plist" "$app/Info.plist"; cp -R "$here/en.lproj" "$here/it.lproj" "$app/"
cp "$here/ring.caf" "$app/" # the notification extension's call sound, looked up in the app bundle
# Optional extensions (build-nse.sh sim, build-share.sh sim), embedded before signing.
if [ -n "${GNOBBI_NSE_APPEX:-}" ]; then mkdir -p "$app/PlugIns"; cp -R "$GNOBBI_NSE_APPEX" "$app/PlugIns/GnobbiNSE.appex"; fi
if [ -n "${GNOBBI_SHARE_APPEX:-}" ]; then mkdir -p "$app/PlugIns"; cp -R "$GNOBBI_SHARE_APPEX" "$app/PlugIns/GnobbiShare.appex"; fi
"$here/app-icons.sh" "$app" "$t/ios/work" iphonesimulator
codesign -f -s - "$app/gnobbi"
echo "$app"
