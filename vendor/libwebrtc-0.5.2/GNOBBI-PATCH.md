# Local changes to libwebrtc 0.5.2

Upstream: https://github.com/livekit/rust-sdks (crate `libwebrtc`, Apache-2.0).
Archive SHA-256: `d5b5ed20500bf16a6b0574153de34bc487f5c50a54a0d8ac84d44c7e8a8f4cea`.
The full diff is `vendor/libwebrtc-0.5.2.patch`. libwebrtc itself is not rebuilt.

- `src/rtp_transceiver.rs`: `RtpTransceiver::allow_remote_audio()`, the only way for our patched `livekit` to reach the function of the same name of our patched `webrtc-sys`: the C++ handle is private to this crate.
- `src/peer_connection_factory.rs`, `src/native/peer_connection_factory.rs`: `create_device_audio_track` takes the `AudioSourceOptions` of the microphone track.
- `src/peer_connection_factory.rs`, `src/native/peer_connection_factory.rs`: `set_audio_gains`, the volumes of a call.

Remove this directory and the `[patch]` entry together with those of `livekit` and `webrtc-sys`.
