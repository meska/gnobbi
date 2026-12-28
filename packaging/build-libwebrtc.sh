#!/usr/bin/env bash
# Build libwebrtc without FFmpeg and H.264 from the pinned revision, then refuse to hand it out if either is in it.
# The same script on our hosts and on a GitHub runner; on Windows run it from Git Bash.
#
#   packaging/build-libwebrtc.sh <linux-x64|win-x64|mac-arm64|mac-x64> <work directory>
#
# The work directory keeps the checkout (about 15 GB or more; keep the path short on Windows) and receives
# <target>-release/ (use it as LK_CUSTOM_WEBRTC) and webrtc-<target>-release.zip. Delete it when done.
# Needs git and python3; Linux also cpio and pkg-config; macOS Xcode; Windows Visual Studio 2022 and
# Windows SDK 10.0.26100 with the debugging tools.
set -euo pipefail

depot_tools_rev=f16280dcfa3b87960a46ddd57f019f0f6a66c683

target=${1:-}
work=${2:-}
case $target in
    linux-x64) os=linux arch=x64 lib=libwebrtc.a ;;
    win-x64) os=win arch=x64 lib=webrtc.lib ;;
    mac-arm64) os=mac arch=arm64 lib=libwebrtc.a ;;
    mac-x64) os=mac arch=x64 lib=libwebrtc.a ;;
    *) work= ;;
esac
if [ -z "$work" ]; then
    echo "usage: $0 <linux-x64|win-x64|mac-arm64|mac-x64> <work directory>" >&2
    exit 2
fi
vendor=$(cd "$(dirname "$0")/../vendor/webrtc-sys-0.4.2/libwebrtc" && pwd)
mkdir -p "$work"
work=$(cd "$work" && pwd)
cd "$work"

py=python3
"$py" -c '' 2>/dev/null || py=python

# depot_tools stays at the pinned commit; git settings apply to this process tree only.
export DEPOT_TOOLS_UPDATE=0 DEPOT_TOOLS_METRICS=0 DEPOT_TOOLS_WIN_TOOLCHAIN=0 ZERO_AR_DATE=1
export GIT_CONFIG_COUNT=3 \
    GIT_CONFIG_KEY_0=core.autocrlf GIT_CONFIG_VALUE_0=false \
    GIT_CONFIG_KEY_1=core.longpaths GIT_CONFIG_VALUE_1=true \
    GIT_CONFIG_KEY_2=core.filemode GIT_CONFIG_VALUE_2=false

if [ ! -d depot_tools/.git ]; then
    git init -q depot_tools
    git -C depot_tools fetch -q --depth 1 https://chromium.googlesource.com/chromium/tools/depot_tools.git "$depot_tools_rev"
    git -C depot_tools checkout -q FETCH_HEAD
fi
export PATH="$work/depot_tools:$PATH"
if [ $os = win ]; then
    (cd depot_tools && cmd //c 'bootstrap\win_tools.bat')
    gclient=gclient.bat
else
    # Run, not sourced: sourced it sees our arguments and refuses them.
    (cd depot_tools && ./ensure_bootstrap)
    gclient=gclient
fi

cp "$vendor/.gclient" .gclient
printf '\ntarget_os = ["%s"]\n' $os >>.gclient
# A marker, not the src directory: an interrupted sync leaves a partial src behind.
if [ ! -e .synced ]; then
    # LW_JOBS caps downloads and compilers on a shared or slow host.
    "$gclient" sync -D --no-history ${LW_JOBS:+--jobs=$LW_JOBS}
    touch .synced
fi
# ninja comes with the checkout, so no host needs to install it.
export PATH="$PATH:$work/src/third_party/ninja"

revision=$(sed -n "s/.*webrtc\.git@\([0-9a-f]\{40\}\)'.*/\1/p" "$vendor/.gclient")
if [ -z "$revision" ] || [ "$(git -C src rev-parse HEAD)" != "$revision" ]; then
    echo "error: $work/src is not the pinned WebRTC revision, use an empty work directory" >&2
    exit 1
fi

out=$work/$os-$arch-release
# A leftover out directory, also of another architecture, ends up among the headers of the package.
rm -rf "$out" src/out-*
case $os in
    linux) bash "$vendor/build_linux.sh" --arch $arch --profile release ;;
    mac) bash "$vendor/build_macos.sh" --arch $arch --profile release ;;
    win)
        # A checkout without history leaves the commit time at 0 and lld-link refuses the negative timestamp.
        git -C src log -1 --format=%ct >src/build/util/LASTCHANGE.committime
        cmd //c "$(cygpath -w "$vendor/build_windows.cmd")" --arch $arch --profile release
        ;;
esac

# The gate: no FFmpeg, OpenH264 or software H.264 codec defined in the library.
library=$out/lib/$lib
llvm_nm=$work/src/third_party/llvm-build/Release+Asserts/bin/llvm-nm
[ $os = mac ] && llvm_nm=nm
if [ $os = win ]; then
    # The Windows toolchain has no llvm-nm: read the symbol index of the archive itself.
    "$py" - "$library" <<'PY' | tr -d '\r' >symbols.txt || true
import sys
with open(sys.argv[1], "rb") as f:
    head = f.read(68)  # magic and the header of the first member, the index
    assert head[:8] == b"!<arch>\n" and head[8:24].rstrip() == b"/"
    index = f.read(int(head[56:66]))
count = int.from_bytes(index[:4], "big")
for name in sorted(set(index[4 + 4 * count :].split(b"\0")[:count])):
    print(name.decode("latin-1").removeprefix("__imp_"))
PY
else
    "$llvm_nm" --defined-only "$library" 2>/dev/null | awk 'NF>=3 {print $NF}' | sed 's/^__imp_//' | sort -u >symbols.txt || true
fi
# Without this an nm that reads nothing would pass the gate.
if ! grep -q PeerConnectionFactory symbols.txt; then
    echo "error: cannot read the symbols of $library" >&2
    exit 1
fi
banned='^_?(LK_)?(av|avcodec|avformat|avio|avpriv|avutil|swr|sws|ff|ffio|ffurl)_|^_?Wels(Create|Destroy)|WelsEnc|WelsDec|WelsCommon|WelsVP|H264(Decoder|Encoder)Impl'
if grep -E "$banned" symbols.txt >banned.txt; then
    echo "error: $(wc -l <banned.txt) FFmpeg/H.264 symbols in $library, for example:" >&2
    head -5 banned.txt >&2
    exit 1
fi
if grep -qE '^ *rtc_use_h264 *= *true|ffmpeg_branding' "$out/args.gn"; then
    echo "error: $out/args.gn still asks for H.264" >&2
    exit 1
fi
[ -f "$out/LICENSE.md" ] || { echo "error: $out/LICENSE.md is missing" >&2; exit 1; }
echo "gate passed: $(wc -l <symbols.txt | tr -d ' ') symbols, none from FFmpeg or H.264 codecs"

case $os in
    linux) host=$(ar --version | head -1) ;;
    mac) host=$(xcodebuild -version | tr '\n' ' ') ;;
    win) host=windows ;;
esac
# Writes what the library was made of (crates/matrix-call/build.rs reads it), then a zip whose bytes
# depend only on the files: sorted entries, no timestamps.
"$py" - "$os-$arch-release" "$lib" "$revision" "$depot_tools_rev" \
    "$(cat src/third_party/llvm-build/Release+Asserts/cr_build_revision)" "$host" <<'PY'
import hashlib, os, sys, zipfile
out, lib, revision, depot_tools, clang, host = sys.argv[1:]

def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()

library = sha256(f"{out}/lib/{lib}")
with open(f"{out}/gnobbi-libwebrtc.txt", "w", newline="\n") as f:
    f.write(f"revision {revision}\nsha256 {library}\ndepot_tools {depot_tools}\nclang {clang.strip()}\nhost {host.strip()}\n")
name = f"webrtc-{out}.zip"
with zipfile.ZipFile(name, "w") as z:
    files = (os.path.join(d, n).replace(os.sep, "/") for d, _, names in os.walk(out) for n in names)
    # isfile: the Linux sysroot headers carry dangling symlinks.
    for path in sorted(filter(os.path.isfile, files)):
        entry = zipfile.ZipInfo(path)  # dated 1980-01-01
        entry.compress_type = zipfile.ZIP_DEFLATED
        entry.external_attr = 0o644 << 16
        with open(path, "rb") as f:
            z.writestr(entry, f.read())
print(library, f"{out}/lib/{lib}")
print(sha256(name), name)
PY
echo "LK_CUSTOM_WEBRTC=$out"
