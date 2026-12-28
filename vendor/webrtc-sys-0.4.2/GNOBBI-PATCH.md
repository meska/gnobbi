# Local changes to webrtc-sys 0.4.2

Upstream: https://github.com/livekit/rust-sdks (crate `webrtc-sys`, Apache-2.0).
Archive SHA-256: `1b84005da1a0089470a5f3ff18b99ac1166f8feee5bd5d6e802059697befba09`.
The full diff is `vendor/webrtc-sys-0.4.2.patch`.

WebRTC starts to play a remote stream before the application can put a decryptor on it, so an SFU could be heard for a moment in an encrypted call.

- `src/audio_mixer.cpp`, `include/livekit/audio_mixer.h`: a playout mixer that wraps `AudioMixerImpl`. Every remote stream starts closed. `allow_remote_audio(ssrc)` (C++ only) opens it, only if a single stream has that SSRC, and then only audio made of packets received afterwards gets through, less the first 10 ms. A second stream with the same SSRC closes the open one. A stream that is removed loses the permission. The stream is read either way, so its sinks still get the audio.
- `src/peer_connection_factory.cpp`: that mixer is the factory's `audio_mixer`.
- `src/rtp_transceiver.cpp`, `src/rtp_transceiver.rs`, `include/livekit/rtp_transceiver.h`: `RtpTransceiver::allow_remote_audio()`, called by `RemoteAudioTrack::enable()` of our patched `livekit` through our patched `libwebrtc`. In one task on the signaling thread it checks that the transceiver receives, reads the receiver's SSRC and opens the stream, so no description of the SFU is applied in between.
- `src/rtp_transceiver.cpp`: `current_direction()` gives `Inactive` instead of aborting the process when no answer has been applied yet.

libwebrtc without FFmpeg and H.264, built by `packaging/build-libwebrtc.sh` (what `calls` links on desktop, checked by `crates/matrix-call/build.rs`):

- `libwebrtc/build_linux.sh`, `build_macos.sh`, `build_windows.cmd`: `rtc_use_h264=false`, no `ffmpeg_branding`. On Windows a failed `gn` or `ninja` now stops the script. `LW_JOBS` limits the `ninja` jobs there, and the patch directory is read before the arguments are shifted away.
- `libwebrtc/.gclient`: the revision is pinned instead of the moving `m150_release` branch.
- `libwebrtc/build_linux.sh`, `build_macos.sh`: object files are archived in sorted order (and on macOS `ld -oso_prefix` keeps the work directory out of the debug map), so two builds give the same library.

In `build.rs`:

- no `download_webrtc()`: without `LK_CUSTOM_WEBRTC` and its library the build stops, never falling back to LiveKit's unchecked prebuilt.
- no VAAPI, NVIDIA or Jetson codecs on Linux: they are H.264/H.265 code added by whatever headers the build host has, and calls have no video.

Remove this directory and the `[patch]` entry once upstream offers a way to hold remote playout until the application accepts the track.
