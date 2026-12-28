# Local changes to livekit 0.15.0

Upstream: https://github.com/livekit/rust-sdks (crate `livekit`, Apache-2.0).
Archive SHA-256: `fbf8598a862e3e47b872dc1352c0f532feac5e9904a11476d02d546f47d00b6f`.
The full diff is `vendor/livekit-0.15.0.patch`. The changes are against an SFU that wants its own audio heard in an encrypted call.

- `src/room/mod.rs`: the join response's `sif_trailer` is not given to the key provider. libwebrtc forwards without decrypting any received frame that ends with those bytes. Upstream uses it for video frames the server injects: decide again when video arrives.
- `src/rtc_engine/rtc_events.rs`, `src/room/participant/remote_participant.rs`: a remote audio track starts disabled and the SDK does not enable it. WebRTC plays enabled tracks by itself, including one the SDK never matches to a publication.
- `src/room/track/remote_audio_track.rs`: `enable()` also opens the playout gate of our patched `webrtc-sys` for the receiver's SSRC (`RtpTransceiver::allow_remote_audio()` of our patched `libwebrtc`, checked and opened in one step), and waits up to 5 s for the answer to be applied (the transceiver receives) and the stream to reach the mixer: before that, a stream the SFU made up could be the only one with that SSRC. Without an SSRC the track stays silent.

The processing of the microphone could not be chosen: `configure_audio_processing` only switches the hardware effects, while the software ones are taken from the track's source, which was always all on.

- `src/platform_audio/mod.rs`, `src/room/track/local_audio_track.rs`: `configure_audio_processing` keeps the options and the next device track takes them.

The volumes of a call could not be set.

- `src/platform_audio/mod.rs`, `src/rtc_engine/lk_runtime.rs`: `PlatformAudio::set_gains`.

The application must call `enable()` on a track it accepts. Remove this directory and the `[patch]` entry once upstream offers both.
