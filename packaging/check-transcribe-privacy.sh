#!/usr/bin/env bash
set -euo pipefail

# Restrict the conservative no-logging rule to transcription-specific source files.
mapfile -d '' files < <(find crates packaging/apple/stt -type f \( -iname '*transcrib*.rs' -o -iname '*transcript*.rs' -o -iname 'translat*.rs' -o -path 'packaging/apple/stt/*.swift' \) -print0 2>/dev/null || true)
if [ ${#files[@]} -eq 0 ]; then
  echo 'No transcription sources found' >&2
  exit 1
fi
pattern='tempfile|File[[:space:]]*::[[:space:]]*create|SFSpeechURLRecognitionRequest|RecognizerIntent|SpeechRecognizer|EXTRA_AUDIO_SOURCE|VideoFile|println!|eprintln!|dbg!|tracing[[:space:]]*::|log[[:space:]]*::'
if grep -nE "$pattern" "${files[@]}"; then
  echo 'Forbidden transcription API or logging' >&2
  exit 1
fi
if grep -HnE 'set_(debug_mode|print_realtime)[[:space:]]*\(' "${files[@]}" | grep -vE '^[^:]+:[0-9]+:[[:space:]]*[[:alnum:]_]+\.set_(debug_mode|print_realtime)\(false\);[[:space:]]*$'; then
  echo 'Unsafe Whisper logging configuration' >&2
  exit 1
fi
tree=$(cargo tree --locked -p matrix-engine --features stt-whisper -e features)
if printf '%s\n' "$tree" | grep -E 'whisper-rs(-sys)? feature "force-debug"'; then
  echo 'Whisper force-debug feature enabled' >&2
  exit 1
fi
