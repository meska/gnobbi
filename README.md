<picture>
  <source media="(prefers-color-scheme: dark)" srcset="screenshots/banner-dark.png">
  <img src="screenshots/banner-light.png" alt="Gnobbi" width="100%">
</picture>

# Gnobbi

Open source [Matrix](https://matrix.org/) client for desktop and mobile, written in Rust with an [egui](https://github.com/emilk/egui) (eframe) interface. Gnobbi talks directly to your homeserver, with no gateways or middle services: account, messages and keys stay between the client and the server you chose.

**[TestFlight beta (iPhone and iPad)](https://testflight.apple.com/join/ZGYennpy) · [Google Play beta](https://play.google.com/apps/testing/net.meskatech.gnobbi) · [Google Play](https://play.google.com/store/apps/details?id=net.meskatech.gnobbi) · [Desktop releases](https://github.com/meska/gnobbi/releases) · [Android APK](https://github.com/meska/gnobbi/releases/tag/nightly)**

<table>
  <tr>
    <td width="66%"><img src="screenshots/desktop-dark.png" alt="Gnobbi desktop, dark theme: gnome avatars in the chat list on the left and the Design team conversation with a reply, a file, reactions and an image"></td>
    <td width="34%"><img src="screenshots/phone-chat.png" alt="Gnobbi on a phone, dark theme: the Design team conversation with a reply, a file, reactions and an image"></td>
  </tr>
  <tr>
    <td><img src="screenshots/desktop-light.png" alt="Gnobbi desktop, light theme: chat list with gnome avatars and an open conversation"></td>
    <td><img src="screenshots/phone-list.png" alt="Gnobbi on a phone, dark theme: the chat list with gnome avatars, previews, times and unread badges"></td>
  </tr>
</table>

Main features:

- sign in with ID and password on your own homeserver (Synapse and Tuwunel are the reference servers);
- multiple accounts, even on different homeservers, signed in at the same time, with a combined chat list;
- end-to-end encryption through the official [Matrix Rust SDK](https://github.com/matrix-org/matrix-rust-sdk);
- native Wayland (and X11) interface on Linux; builds for macOS, Windows, iOS and Android.

**Status: beta.** The interface is constantly evolving.

## Try it

Choose a beta or desktop release from the links above, or build from source (see below).

### Android APK (outside Google Play)

The [nightly release](https://github.com/meska/gnobbi/releases/tag/nightly) has a signed `gnobbi-*-android-arm64.apk`. It updates itself and asks for confirmation before installing.

- It is signed with a different key than the Play version: to switch between the two you must uninstall, which deletes the local data (keep your recovery key).
- The GitHub APK supports Firebase (FCM) and UnifiedPush. Without Google Play Services, UnifiedPush starts automatically if a distributor is installed; without either, push notifications do not arrive. With Google Play Services, FCM is used by default; you can choose an installed distributor under Settings → Notifications → Push.
- We recommend the ntfy distributor with ntfy.sh or a self-hosted ntfy server. The distributor's server must provide an HTTPS Matrix push gateway. The Google Play build continues to use FCM and does not support UnifiedPush.

## Translations

The interface can be translated with plain text files: see [TRANSLATING.md](TRANSLATING.md).

## Translation models

Messages and transcripts are translated on the device. To use your own translation model files, or to contribute one to the catalogue, see [TRANSLATION_MODELS.md](TRANSLATION_MODELS.md).

## Structure

- `crates/matrix-domain`: models and design tokens, no SDK and no UI toolkit;
- `crates/matrix-engine`: adapter for the Matrix Rust SDK (with the `sdk` feature);
- `crates/matrix-desktop`: the client. The library is the toolkit-free application layer (state, preferences, projections); the `gnobbi` binary (`src/bin/gnobbi`) is the app itself — the same binary builds the desktop app (egui interface) and the iOS and Android apps;
- `vendor/`: local copies of patched dependencies (Matrix Rust SDK, egui/eframe, winit), wired through `[patch.crates-io]` in the root `Cargo.toml`;
- `packaging/`: AppImage, macOS package, Windows zip, iOS and Android bundles, icons.

## Building

A recent Rust toolchain is required (edition 2024; developed with rustc 1.99). From the repository root:

```sh
cargo build --locked -p matrix-desktop --features linux-vault
```

The binary is `target/debug/gnobbi`. On macOS the feature is `mac-vault`, on Windows `windows-vault` (system keychain). Plain `cargo build --locked` builds the base libraries (`matrix-domain`, `matrix-engine`).

On Linux the build needs `pkg-config` and system headers; the reference environment (Debian 12) has `build-essential pkg-config libssl-dev libwayland-dev libxkbcommon-dev libasound2-dev libudev-dev libvulkan-dev libdbus-1-dev` installed. At runtime the GPU/Vulkan/Wayland libraries come from the host.

### Linux video helper

In-app video needs the `gnobbi-video-gst` helper next to `gnobbi` (GStreamer comes from the system; sound needs its `pulsesink` plugin, a PulseAudio or PipeWire server and, for AAC, gst-libav). Build the helper first and pin its length and SHA-256 into the app:

```sh
cargo build --locked -p gnobbi-video-gst --profile dist
H=target/dist/gnobbi-video-gst
GNOBBI_VIDEO_HELPER_LEN=$(stat -c%s "$H") GNOBBI_VIDEO_HELPER_SHA256=$(sha256sum "$H" | cut -d' ' -f1) \
  cargo build --locked -p matrix-desktop --features linux-vault --profile dist
```

Do not change the helper afterwards (no `strip`, no repackaging tool that rewrites it). Check a package, without a display:

```sh
./gnobbi --self-check                                        # unpacked tar.gz
./Gnobbi-x86_64.AppImage --appimage-extract-and-run --self-check   # AppImage, no FUSE needed
```

Exit code: `0` the pair matches, `1` the app was built without a valid pin, `2` the helper is missing, `3` the helper differs from the pin (length, SHA-256, or not an executable regular file).

### Tests

```sh
cargo test --locked -p matrix-domain
cargo test --locked -p matrix-desktop
```

Tests that touch the network and a homeserver use disposable fixtures; the unit tests run without a server.

## First run and sign-in

The first sign-in asks for homeserver, Matrix ID and password; the key protecting the local store is kept in the system keychain (Secret Service on Linux), with no passphrase to make up. After signing in, an optional step lets you enter your existing Matrix recovery key (not the local passphrase) to recover previous encrypted history from the backup; not every old message is guaranteed to be in the backup. A wrong key or a network error leaves the backup untouched and you can retry; you can always continue without recovery. An account without a Matrix secret store finds out when it tries a key: at that point Gnobbi offers "Create recovery key", which generates a key and the encryption-key backup, shows the key once (explicit copy, then a confirmation that you saved it) and only then continues; if creation fails, the server is left as it was and you can retry. Gnobbi creates recovery only when both the secret store and the backup are missing: an account with a backup but no store (or the other way around) is refused without changes, and existing keys or backups are never replaced. The backup protects encrypted messages exchanged by this device after creation: previous history, never saved in a backup, does not become readable and is not promised. If the keychain is unavailable or locked, Gnobbi says so and does not touch the profile. Building without `linux-vault` keeps the old module with a local passphrase.

Startup: `target/debug/gnobbi` (or `cargo run --locked -p matrix-desktop --features linux-vault`) opens the default profile in the app's data folder; further profiles are added from the app's account panel. `gnobbi --signin <absolute-profile-folder> [--ca-file <absolute-pem>]` opens an isolated profile, for example to try a test homeserver.

## Command-line accounts

For login, logout, session verification and recovery-key management, also in scripts and CI, see the [account CLI guide](ACCOUNT_CLI.md).

For what is planned, see the [roadmap](ROADMAP.md).

## Contributing

See [CONTRIBUTING](CONTRIBUTING.md). To report vulnerabilities: [SECURITY](SECURITY.md).

## License

Copyright (c) 2026 Marco Mescalchin. Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.

Third-party dependencies have their own licenses: see [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES.md).
