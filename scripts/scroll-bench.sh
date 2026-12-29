#!/bin/sh
# Chat scrolling benchmark with autoplaying videos, GIFs and animated stickers (macOS: it uses the real AVPlayer path).
# Usage: scripts/scroll-bench.sh [out dir]   Needs ffmpeg and a graphical session; a window opens for ~30 s per case.
# RES=1280x720 (default) or e.g. 1920x1080 sets the size of the test videos.
set -eu
cd "$(dirname "$0")/.."
RES=${RES:-1280x720}
OUT=${1:-${CARGO_TARGET_DIR:-target}/scroll-bench}
M=$OUT/media-$RES
mkdir -p "$M"
ff() { ffmpeg -v error -y "$@"; }
for i in 1 2 3 4 5 6; do
  [ -f "$M/video$i.mp4" ] || ff -f lavfi -i "testsrc2=size=$RES:rate=30" -f lavfi -i "sine=frequency=$((200 + i * 50))" -t 8 -c:v libx264 -pix_fmt yuv420p -b:v 4M -c:a aac -shortest "$M/video$i.mp4"
  [ -f "$M/video$i.png" ] || ff -i "$M/video$i.mp4" -frames:v 1 -vf scale=640:-2 "$M/video$i.png"
done
for i in 1 2 3; do
  [ -f "$M/gif$i.gif" ] || ff -f lavfi -i "testsrc2=size=480x270:rate=15" -t 3 "$M/gif$i.gif"
  # Animated PNG: an animated sticker of the usual 512 px.
  [ -f "$M/sticker$i.png" ] || ff -f lavfi -i "testsrc=size=512x512:rate=20" -t 2 -plays 0 -f apng "$M/sticker$i.png"
done
cargo build --locked --release -p matrix-desktop --features test-hooks
BIN=${CARGO_TARGET_DIR:-target}/release/gnobbi
LOG=$OUT/results-$RES.txt
: > "$LOG"
uptime | tee -a "$LOG" # a loaded machine invalidates a run: keep the load average next to the numbers
for c in ${CASES:-text:0 photo:0 video:0 video:1 gif:1 sticker:1 mixed:0 mixed:1}; do
  GNOBBI_SCROLL_BENCH=$M GNOBBI_BENCH_SET=${c%:*} GNOBBI_BENCH_AUTOPLAY=${c#*:} "$BIN" 2>/dev/null | tee -a "$LOG"
done
echo "results: $LOG"
