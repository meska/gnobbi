//! The media of one MatrixRTC call: audio through a LiveKit SFU with per-participant frame
//! encryption. It only obeys [`CallCommand`]; who is in the call and which keys are good is
//! decided by the signalling.

use std::collections::{HashMap, HashSet};

use futures_util::StreamExt;
pub use matrix_domain::call::{CallCommand, CallError, CallEvent};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use livekit::e2ee::key_provider::{KeyDerivationAlgorithm, KeyProvider, KeyProviderOptions};
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::options::TrackPublishOptions;
use livekit::track::{LocalAudioTrack, LocalTrack, RemoteTrack, TrackKind, TrackSource};
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::native::frame_cryptor::EncryptionState;
use livekit::{PlatformAudio, Room, RoomEvent, RoomOptions};

/// Sample rate of [`Audio::Pcm`], mono.
pub const PCM_RATE: u32 = 48_000;
/// Samples in one frame of [`Audio::Pcm`]: 10 ms.
pub const PCM_FRAME: usize = PCM_RATE as usize / 100;

/// Where the sound comes from and goes to.
pub enum Audio {
    /// Microphone and speakers of the system, with WebRTC's echo and noise processing.
    Devices,
    /// No device: 10 ms frames in, decrypted frames out with the identity of who sent them.
    Pcm {
        input: mpsc::Receiver<Vec<i16>>,
        output: mpsc::Sender<(String, Vec<i16>)>,
    },
}

/// To call at the start of every process that links this crate: livekit adds a second rustls
/// provider, and rustls panics on the first TLS use without a chosen one.
pub fn install_crypto_provider() {
    // An error only says one is already installed.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// Android: WebRTC needs the JVM and a `Context` before the first call. Call it from a thread that
/// Java entered (inside a native method): WebRTC takes its class loader from the calling thread.
///
/// # Safety
/// `vm` is the process's `JavaVM*` and `context` a live `jobject` of an `android.content.Context`.
#[cfg(target_os = "android")]
pub unsafe fn init_android(vm: *mut std::ffi::c_void, context: *mut std::ffi::c_void) -> bool {
    // SAFETY: the caller's contract; `JObject` does not delete the reference on drop.
    let Ok(vm) = (unsafe { jni::JavaVM::from_raw(vm.cast()) }) else {
        return false;
    };
    let context = unsafe { jni::objects::JObject::from_raw(context.cast()) };
    livekit::webrtc::android::initialize_android_context(&vm, &context)
}

/// Start the media side. Feed it the signalling commands and drain the events until `Ended`;
/// dropping the sender leaves too. Needs a tokio runtime.
pub fn start(audio: Audio) -> (mpsc::Sender<CallCommand>, mpsc::Receiver<CallEvent>) {
    install_crypto_provider();
    let (commands, inbox) = mpsc::channel(256);
    let (events, out) = mpsc::channel(64);
    tokio::spawn(async move {
        let end = run(audio, inbox, &events).await;
        let _ = events.send(CallEvent::Ended(end.err())).await;
    });
    (commands, out)
}

/// Element Call's frame key settings: without HKDF and a ring of 256 nothing decrypts.
fn keys() -> KeyProvider {
    KeyProvider::new(KeyProviderOptions {
        key_derivation_algorithm: KeyDerivationAlgorithm::HKDF,
        key_ring_size: 256,
        ratchet_window_size: 10,
        ..Default::default()
    })
}

/// What we ask the SFU for: only audio, and in an encrypted call only encrypted tracks. The SFU
/// can push a track nobody asked for, so what arrives is judged again by [`hears`].
fn wanted(kind: TrackKind, encryption: EncryptionType, call_encrypted: bool) -> bool {
    kind == TrackKind::Audio && (!call_encrypted || encryption == EncryptionType::Gcm)
}

/// Whether an audio track that did arrive may be heard. In an encrypted call it must be declared
/// encrypted and have its decryptor in place: livekit attaches none to a track declared plain, and
/// without one the frames are played as they come.
/// With `Audio::Devices` WebRTC plays a track by itself: ours arrive disabled (vendored livekit)
/// and only one that passes here is enabled.
fn hears(encryption: EncryptionType, decryptor: bool, call_encrypted: bool) -> bool {
    wanted(TrackKind::Audio, encryption, call_encrypted) && (!call_encrypted || decryptor)
}

/// A full reconnect makes livekit drop every participant and add them back, and the signalling
/// ends a 1:1 call on a departure: while reconnecting they are held until we know who is gone.
#[derive(Default)]
struct Departures {
    reconnecting: bool,
    held: HashSet<String>,
}

impl Departures {
    /// Whether the departure of `identity` is to be reported now.
    fn left(&mut self, identity: &str) -> bool {
        if self.reconnecting {
            self.held.insert(identity.to_owned());
        }
        !self.reconnecting
    }

    /// Connected again: the held departures of those who did not come back.
    fn reconnected(&mut self, present: &HashSet<String>) -> Vec<String> {
        self.reconnecting = false;
        self.held
            .drain()
            .filter(|identity| !present.contains(identity))
            .collect()
    }
}

struct Keys {
    provider: KeyProvider,
    /// The newest key index of each identity: ours must be told to the sender's cryptor.
    latest: HashMap<String, u8>,
}

impl Keys {
    fn set(&mut self, identity: String, index: u8, key: Vec<u8>) {
        if self
            .provider
            .set_key(&identity.as_str().into(), index.into(), key)
        {
            self.latest.insert(identity, index);
        } else {
            tracing::warn!(index, "call key refused");
        }
    }

    /// Encrypt what we send with our newest key: a cryptor starts at index 0 and stays there.
    fn use_own(&self, room: &Room) {
        let own = room.local_participant().identity();
        let Some(&index) = self.latest.get(own.as_str()) else {
            return;
        };
        for ((identity, _), cryptor) in room.e2ee_manager().frame_cryptors() {
            if identity == own {
                cryptor.set_key_index(index.into());
            }
        }
    }
}

async fn run(
    audio: Audio,
    mut commands: mpsc::Receiver<CallCommand>,
    events: &mpsc::Sender<CallEvent>,
) -> Result<(), CallError> {
    let mut keys = Keys {
        provider: keys(),
        latest: HashMap::new(),
    };
    let mut muted = false;
    let (url, jwt, encrypted) = loop {
        match commands.recv().await {
            Some(CallCommand::Join {
                sfu_url,
                jwt,
                encrypted,
            }) => break (sfu_url, jwt, encrypted),
            Some(CallCommand::SetKey {
                identity,
                index,
                key,
            }) => keys.set(identity, index, key),
            Some(CallCommand::Mute(mute)) => muted = mute,
            Some(CallCommand::Leave) | None => return Ok(()),
        }
    };

    let mut tasks = JoinSet::new();
    let mut output = None;
    // Held for the whole call: dropping it turns the devices off.
    let mut devices = None;
    let source = match audio {
        Audio::Devices => {
            let platform = PlatformAudio::new().map_err(|error| {
                tracing::warn!(%error, "call audio devices not available");
                CallError::Media
            })?;
            let source = platform.rtc_source();
            devices = Some(platform);
            source
        }
        Audio::Pcm {
            mut input,
            output: sink,
        } => {
            output = Some(sink);
            let native = NativeAudioSource::new(AudioSourceOptions::default(), PCM_RATE, 1, 100);
            let source = RtcAudioSource::Native(native.clone());
            tasks.spawn(async move {
                while let Some(samples) = input.recv().await {
                    let frame = AudioFrame {
                        samples_per_channel: samples.len() as u32,
                        data: samples.into(),
                        sample_rate: PCM_RATE,
                        num_channels: 1,
                    };
                    if let Err(error) = native.capture_frame(&frame).await {
                        tracing::warn!(%error, "call audio frame refused");
                    }
                }
            });
            source
        }
    };

    let mut options = RoomOptions::default();
    // We subscribe by hand, see `wanted`.
    options.auto_subscribe = false;
    options.encryption = encrypted.then(|| E2eeOptions {
        encryption_type: EncryptionType::Gcm,
        key_provider: keys.provider.clone(),
    });
    let (room, mut room_events) = Room::connect(&url, &jwt, options).await.map_err(|error| {
        tracing::warn!(%error, "call SFU not reached");
        CallError::Media
    })?;

    let track = LocalAudioTrack::create_audio_track("microphone", source);
    if muted {
        track.mute();
    }
    let published = room
        .local_participant()
        .publish_track(
            LocalTrack::Audio(track.clone()),
            TrackPublishOptions {
                source: TrackSource::Microphone,
                ..Default::default()
            },
        )
        .await;
    if let Err(error) = published {
        tracing::warn!(%error, "call microphone not published");
        let _ = room.close().await;
        return Err(CallError::Media);
    }
    keys.use_own(&room);
    let _ = events.send(CallEvent::Connected).await;

    let participant = |identity: String, joined| {
        // Never wait here: a reader that stopped must not stop the media.
        let _ = events.try_send(CallEvent::Participant { identity, joined });
    };
    let mut departures = Departures::default();
    let end = loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(CallCommand::SetKey { identity, index, key }) => {
                    keys.set(identity, index, key);
                    keys.use_own(&room);
                }
                Some(CallCommand::Mute(true)) => track.mute(),
                Some(CallCommand::Mute(false)) => track.unmute(),
                Some(CallCommand::Join { .. }) => {}
                Some(CallCommand::Leave) | None => break Ok(()),
            },
            event = room_events.recv() => match event {
                Some(RoomEvent::Connected { participants_with_tracks }) => {
                    for (remote, publications) in participants_with_tracks {
                        participant(remote.identity().to_string(), true);
                        for publication in publications {
                            if wanted(publication.kind(), publication.encryption_type(), encrypted) {
                                publication.set_subscribed(true);
                            }
                        }
                    }
                }
                Some(RoomEvent::ParticipantConnected(remote)) => {
                    participant(remote.identity().to_string(), true);
                }
                Some(RoomEvent::ParticipantDisconnected(remote)) => {
                    let identity = remote.identity().to_string();
                    if departures.left(&identity) {
                        participant(identity, false);
                    }
                }
                Some(RoomEvent::Reconnecting) => departures.reconnecting = true,
                Some(RoomEvent::Reconnected) => {
                    let remotes = room.remote_participants();
                    let present = remotes.keys().map(|identity| identity.to_string()).collect();
                    for identity in departures.reconnected(&present) {
                        participant(identity, false);
                    }
                    // We subscribe by hand, so nobody asks again on a new session.
                    for remote in remotes.into_values() {
                        for publication in remote.track_publications().into_values() {
                            if wanted(publication.kind(), publication.encryption_type(), encrypted) {
                                publication.set_subscribed(true);
                            }
                        }
                    }
                    keys.use_own(&room);
                }
                Some(RoomEvent::TrackPublished { publication, .. }) => {
                    if wanted(publication.kind(), publication.encryption_type(), encrypted) {
                        publication.set_subscribed(true);
                    } else if publication.kind() == TrackKind::Audio {
                        tracing::warn!("call audio without encryption, not subscribed");
                    }
                }
                Some(RoomEvent::TrackSubscribed { track: RemoteTrack::Audio(remote), publication, participant: from }) => {
                    let decryptor = room
                        .e2ee_manager()
                        .frame_cryptors()
                        .contains_key(&(from.identity(), publication.sid()));
                    if !hears(publication.encryption_type(), decryptor, encrypted) {
                        tracing::warn!(identity = %from.identity(), "call audio without encryption pushed by the SFU, dropped");
                        remote.rtc_track().set_enabled(false);
                        publication.set_subscribed(false);
                        continue;
                    }
                    remote.enable();
                    tracing::info!(identity = %from.identity(), "call audio subscribed");
                    // With devices WebRTC plays it by itself.
                    if let Some(output) = output.clone() {
                        let identity = from.identity().to_string();
                        let mut stream =
                            NativeAudioStream::new(remote.rtc_track(), PCM_RATE as i32, 1);
                        tasks.spawn(async move {
                            while let Some(frame) = stream.next().await {
                                // A slow reader loses frames, it does not grow a queue.
                                let _ = output.try_send((identity.clone(), frame.data.into_owned()));
                            }
                        });
                    }
                }
                // Its decryptor goes with it: whatever its receiver gets next is checked again.
                Some(RoomEvent::TrackUnsubscribed { track: RemoteTrack::Audio(remote), .. }) => {
                    remote.disable();
                }
                Some(RoomEvent::LocalTrackRepublished { .. }) => keys.use_own(&room),
                Some(RoomEvent::E2eeStateChanged { participant, state }) => {
                    let identity = participant.identity().to_string();
                    tracing::info!(%identity, ?state, "call frame encryption");
                    if state == EncryptionState::MissingKey {
                        let _ = events.try_send(CallEvent::MissingKey { identity });
                    }
                }
                Some(RoomEvent::Disconnected { reason }) => {
                    tracing::warn!(?reason, "call disconnected by the SFU");
                    break Err(CallError::Media);
                }
                Some(_) => {}
                None => break Err(CallError::Media),
            },
        }
    };
    if let Err(error) = room.close().await {
        tracing::warn!(%error, "call not closed cleanly");
    }
    drop(devices);
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encrypted_call_takes_only_encrypted_audio() {
        assert!(wanted(TrackKind::Audio, EncryptionType::Gcm, true));
        assert!(!wanted(TrackKind::Audio, EncryptionType::None, true));
        assert!(!wanted(TrackKind::Audio, EncryptionType::Custom, true));
        assert!(!wanted(TrackKind::Video, EncryptionType::Gcm, true));
        assert!(wanted(TrackKind::Audio, EncryptionType::None, false));
    }

    #[test]
    fn a_pushed_track_is_heard_only_with_its_decryptor() {
        assert!(hears(EncryptionType::Gcm, true, true));
        assert!(!hears(EncryptionType::None, true, true));
        assert!(!hears(EncryptionType::Custom, true, true));
        assert!(!hears(EncryptionType::Gcm, false, true));
        assert!(hears(EncryptionType::None, false, false));
    }

    /// What keeps the SFU from being heard (no frame skips decryption, no track plays before we
    /// allow it) is our patch of livekit: a build that takes the published crate loses it silently.
    #[test]
    fn livekit_is_our_patched_copy() {
        assert_vendored("livekit");
    }

    /// Without our copy of webrtc-sys nothing gates the speakers. `livekit` would not build
    /// against the published one, but only while our patch of it calls the gate.
    #[test]
    fn webrtc_sys_is_our_patched_copy() {
        assert_vendored("webrtc-sys");
    }

    fn assert_vendored(name: &str) {
        let lock = include_str!("../../../Cargo.lock");
        let entry = format!("name = \"{name}\"\n");
        let package = lock
            .split("[[package]]")
            .find(|package| package.contains(&entry))
            .unwrap();
        assert!(!package.contains("source ="), "{package}");
    }

    #[test]
    fn a_departure_during_a_reconnect_waits_for_who_comes_back() {
        let mut departures = Departures::default();
        assert!(departures.left("them"));
        departures.reconnecting = true;
        assert!(!departures.left("them"));
        assert!(!departures.left("other"));
        let present = HashSet::from(["them".to_string()]);
        assert_eq!(departures.reconnected(&present), ["other"]);
        // Connected again, a departure is a departure, and nothing is reported twice.
        assert!(departures.left("them"));
        departures.reconnecting = true;
        assert!(departures.reconnected(&present).is_empty());
    }

    #[test]
    fn keys_take_every_index_the_signalling_sends() {
        let mut keys = Keys {
            provider: keys(),
            latest: HashMap::new(),
        };
        keys.set("them".into(), 255, vec![7; 32]);
        assert_eq!(keys.latest.get("them"), Some(&255));
    }

    fn pcm() -> Audio {
        let (_, input) = mpsc::channel(1);
        let (output, _) = mpsc::channel(1);
        Audio::Pcm { input, output }
    }

    #[tokio::test]
    async fn leaving_before_joining_ends_cleanly() {
        let (commands, mut events) = start(pcm());
        commands.send(CallCommand::Leave).await.unwrap();
        assert_eq!(events.recv().await, Some(CallEvent::Ended(None)));
        assert_eq!(events.recv().await, None);
    }

    /// TLS with two rustls providers linked panics unless one was chosen.
    #[tokio::test]
    async fn an_sfu_out_of_reach_ends_the_call_without_a_panic() {
        // It must accept TCP: a refused connection ends before TLS is even set up.
        let sfu = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sfu.local_addr().unwrap().port();
        std::thread::spawn(move || sfu.incoming().for_each(drop));
        let (commands, mut events) = start(pcm());
        let join = CallCommand::Join {
            sfu_url: format!("wss://127.0.0.1:{port}"),
            jwt: "not.a.token".into(),
            encrypted: true,
        };
        commands.send(join).await.unwrap();
        assert_eq!(
            events.recv().await,
            Some(CallEvent::Ended(Some(CallError::Media)))
        );
    }
}
