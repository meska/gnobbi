#!/bin/sh
# Unsigned Gnobbi.app for a real iPhone (aarch64-apple-ios, dist-ios profile, current SDK). Signing/IPA is a separate step.
# Usage (macOS with Rust + Xcode): packaging/ios/bundle-device.sh [target-dir]   -> target-dir/ios-device/Gnobbi.app
# Voice calls are in: the pinned libwebrtc is downloaded once (../fetch-libwebrtc.sh) unless LK_CUSTOM_WEBRTC is already set.
# Env: GNOBBI_BUILD (CFBundleVersion, default = commit count), GNOBBI_COMMIT (short SHA compiled into the app; set it when the tree has no .git), GNOBBI_VERSION (default 1.0.1)
set -eu
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd)
t=${1:-target}; triple=aarch64-apple-ios
build=${GNOBBI_BUILD:-$(git -C "$root" rev-list --count HEAD)}; version=${GNOBBI_VERSION:-1.0.1}
[ -n "${LK_CUSTOM_WEBRTC:-}" ] || LK_CUSTOM_WEBRTC=$("$here/../fetch-libwebrtc.sh" ios-device-arm64-release)
export LK_CUSTOM_WEBRTC
# deployment target = MinimumOSVersion: the rustc default (10.0) lacks ___chkstk_darwin for aws-lc
IPHONEOS_DEPLOYMENT_TARGET=17.0 CARGO_TARGET_DIR=$t cargo build --locked --profile dist-ios -p matrix-desktop --bin gnobbi --target $triple --features ios-vault,stt-whisper,stt-apple,mt-local,calls
app=$t/ios-device/Gnobbi.app; rm -rf "$app" "$t/ios-device/work"; mkdir -p "$app" "$t/ios-device/work"
cp "$t/$triple/dist-ios/gnobbi" "$app/gnobbi"; cp "$here/Info-device.plist" "$app/Info.plist"; cp -R "$here/en.lproj" "$here/it.lproj" "$app/" # localized InfoPlist.strings (location prompt)
cp "$here/ring.caf" "$app/" # the notification extension's call sound, looked up in the app bundle
cp "$here/../apple/PrivacyInfo.xcprivacy" "$app/"
# MIT/Apache/BSD ask for their notices to travel with the binary
cp "$root/THIRD_PARTY_NOTICES.md" "$root/LICENSE-MIT" "$root/LICENSE-APACHE" "$app/"; cp "$LK_CUSTOM_WEBRTC/LICENSE.md" "$app/LICENSE-libwebrtc.md"
w=$t/ios-device/work
pb=/usr/libexec/PlistBuddy; p=$app/Info.plist
$pb -c "Set :CFBundleVersion $build" -c "Set :CFBundleShortVersionString $version" "$p"
"$here/app-icons.sh" "$app" "$w" iphoneos
# DT* keys that App Store Connect reads from the build toolchain.
sdk=$(xcrun --sdk iphoneos --show-sdk-version); sdkbuild=$(xcrun --sdk iphoneos --show-sdk-build-version); xb=$(xcodebuild -version | sed -n 's/^Build version //p')
for kv in "DTPlatformName=iphoneos" "DTSDKName=iphoneos$sdk" "DTPlatformVersion=$sdk" "DTSDKBuild=$sdkbuild" "DTPlatformBuild=$sdkbuild" "DTXcodeBuild=$xb" "DTCompiler=com.apple.compilers.llvm.clang.1_0"; do
  $pb -c "Add :${kv%%=*} string ${kv#*=}" "$p"; done
plutil -lint "$p" >/dev/null; lipo -archs "$app/gnobbi" | grep -q arm64
# The separately built extensions (build-nse.sh, build-share.sh) are copied unsigned; signing is done inside-out later.
for x in "GnobbiNSE:${GNOBBI_NSE_APPEX:-}" "GnobbiShare:${GNOBBI_SHARE_APPEX:-}"; do
  [ -n "${x#*:}" ] || continue
  [ -d "${x#*:}" ] || { echo "${x%%:*} bundle not found" >&2; exit 1; }
  mkdir -p "$app/PlugIns"
  cp -R "${x#*:}" "$app/PlugIns/${x%%:*}.appex"
done
echo "$app ($version, build $build)"
