#!/bin/sh
# Download the prebuilt libwebrtc that the `calls` feature links on Android and iOS, check it against our
# pinned hash and print its directory:   export LK_CUSTOM_WEBRTC="$(packaging/fetch-libwebrtc.sh android-arm64-release)"
# Desktop builds are not here: LiveKit's carry FFmpeg and H.264, use packaging/build-libwebrtc.sh.
#   android-arm64-release  also gives libwebrtc.jar: pass -PgnobbiWebrtc=<this directory> to Gradle
#   ios-device-arm64-release, ios-simulator-arm64-release     iOS
set -eu
tag=webrtc-a6e4448
name=${1:-}
case $name in
    android-arm64-release) sha=7641a3e48fc13462a6cf1411e4fba21563c47c0087bc4806df105f5c05786a80 ;;
    ios-device-arm64-release) sha=bbfc180fa6eca3727ce69caec88a40835ef1871cab92f472e0e1b94f112c9aa8 ;;
    ios-simulator-arm64-release) sha=90416e5cccab74305f947eba02351a1c50f44dc787be774f6cf8ebd46b6aa30f ;;
    *) echo "usage: $0 <android-arm64-release|ios-device-arm64-release|ios-simulator-arm64-release>" >&2; exit 2 ;;
esac
base=${XDG_CACHE_HOME:-$HOME/.cache}/gnobbi/libwebrtc/$tag
if [ ! -d "$base/$name" ]; then
    mkdir -p "$base"
    tmp=$(mktemp -d "$base/tmp.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    curl -sSfL -o "$tmp/w.zip" "https://github.com/livekit/rust-sdks/releases/download/$tag/webrtc-$name.zip"
    echo "$sha  $tmp/w.zip" | sha256sum -c - >&2
    unzip -q "$tmp/w.zip" -d "$tmp"
    mv "$tmp/$name" "$base/$name" 2>/dev/null || [ -d "$base/$name" ]
fi
echo "$base/$name"
