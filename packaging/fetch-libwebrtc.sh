#!/bin/sh
# Download the prebuilt libwebrtc that the `calls` feature links, check it against our pinned hash and
# print its directory:   export LK_CUSTOM_WEBRTC="$(packaging/fetch-libwebrtc.sh)"
# Argument: the build of libwebrtc, default linux-x64-release.
#   linux-x64-release      clang 21 or newer to build (e.g. CXX=clang++-22)
#   android-arm64-release  also gives libwebrtc.jar: pass -PgnobbiWebrtc=<this directory> to Gradle
#   win-x64-release        needs the static C runtime (.cargo/config.toml asks for it)
set -eu
tag=webrtc-a6e4448
name=${1:-linux-x64-release}
case $name in
    linux-x64-release) sha=f132b5744dc5b3d0a4a5cf5e06b8331a0a71fc955e73901cacb9f0ca027031fa ;;
    android-arm64-release) sha=7641a3e48fc13462a6cf1411e4fba21563c47c0087bc4806df105f5c05786a80 ;;
    win-x64-release) sha=464c2aff2ff84f78e08c205a21cff82ef093a2532cf0bd800bb34347a0f0360c ;;
    *) echo "unknown libwebrtc build: $name" >&2; exit 2 ;;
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
