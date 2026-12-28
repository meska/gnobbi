# Local changes to livekit 0.15.0

Upstream: https://github.com/livekit/rust-sdks (crate `livekit`, Apache-2.0).
Archive SHA-256: `fbf8598a862e3e47b872dc1352c0f532feac5e9904a11476d02d546f47d00b6f`.
The full diff is `vendor/livekit-0.15.0.patch`. Both changes are against an SFU that wants its own audio heard in an encrypted call.

- `src/room/mod.rs`: the join response's `sif_trailer` is not given to the key provider. libwebrtc forwards without decrypting any received frame that ends with those bytes. Upstream uses it for video frames the server injects: decide again when video arrives.
- `src/rtc_engine/rtc_events.rs`, `src/room/participant/remote_participant.rs`: a remote audio track starts disabled and the SDK does not enable it. WebRTC plays enabled tracks by itself, including one the SDK never matches to a publication.

The application must call `enable()` on a track it accepts. Remove this directory and the `[patch]` entry once upstream offers both.
