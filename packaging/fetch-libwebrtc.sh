#!/bin/sh
# Download the prebuilt libwebrtc that the `calls` feature links, check it against our pinned hash and
# print its directory:   export LK_CUSTOM_WEBRTC="$(packaging/fetch-libwebrtc.sh)"
# Linux x86_64 only for now. It needs clang 21 or newer to build (e.g. CXX=clang++-22).
set -eu
tag=webrtc-a6e4448
name=linux-x64-release
sha=f132b5744dc5b3d0a4a5cf5e06b8331a0a71fc955e73901cacb9f0ca027031fa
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
