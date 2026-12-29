#!/bin/sh
# Writes ring.caf, the sound of an incoming call notification: our own two-tone bell (the one of `call::ringtone`,
# MIT OR Apache-2.0 like the project), 1 s on and 2 s off, 29 s (iOS refuses notification sounds over 30 s). macOS only.
set -eu
here=$(cd "$(dirname "$0")" && pwd); wav=$(mktemp).wav; trap 'rm -f "$wav"' EXIT
python3 - "$wav" <<'PY'
import math, struct, sys, wave
rate = 16000
with wave.open(sys.argv[1], "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(rate)
    w.writeframes(b"".join(struct.pack("<h", 0 if i % (3 * rate) >= rate else
        int(13000 * (math.sin(math.tau * 440 * i / rate) + math.sin(math.tau * 480 * i / rate)))) for i in range(29 * rate)))
PY
afconvert -f caff -d ima4 "$wav" "$here/ring.caf"
