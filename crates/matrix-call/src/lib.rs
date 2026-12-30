//! The media of one MatrixRTC call: audio, camera and screen through a LiveKit SFU with per-participant frame
//! encryption. It only obeys [`CallCommand`]; who is in the call and which keys are good is
//! decided by the signalling.

mod camera;
pub mod share;
mod video;

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use futures_util::StreamExt;
pub use matrix_domain::call::{AudioSettings, CallCommand, CallError, CallEvent, ShareState};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};

use livekit::e2ee::key_provider::{KeyDerivationAlgorithm, KeyProvider, KeyProviderOptions};
use livekit::e2ee::{E2eeOptions, EncryptionType};
use livekit::options::{AudioEncoding, TrackPublishOptions};
use livekit::track::{LocalAudioTrack, LocalTrack, RemoteTrack, TrackKind, TrackSource};
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::native::frame_cryptor::EncryptionState;
use livekit::webrtc::video_stream::native::NativeVideoStream;
use livekit::id::{ParticipantIdentity, TrackSid};
use livekit::{AudioProcessingOptions, PlatformAudio, Room, RoomEvent, RoomOptions};
use livekit::{
    options::VideoCodec,
    track::LocalVideoTrack,
    options::VideoEncoding,
    webrtc::video_frame::{VideoFrame, VideoRotation},
    webrtc::video_source::{RtcVideoSource, VideoResolution, native::NativeVideoSource},
};

pub use camera::{Preview, cameras};
pub use video::{Picture, Screen};

/// A plain frame that slipped in before the decryptor was on the track is decoded by then.
/// shortcut: a delay, not a gate as for audio; an SFU that holds frames back beyond it could show
/// a few. A gate on the video receiver would close it.
const VIDEO_SETTLE: Duration = Duration::from_millis(500);
/// Sample rate of [`Audio::Pcm`], mono.
pub const PCM_RATE: u32 = 48_000;
/// Samples in one frame of [`Audio::Pcm`]: 10 ms.
pub const PCM_FRAME: usize = PCM_RATE as usize / 100;
/// Another member's SFU that does not answer by then is not heard.
const REMOTE_CONNECT: Duration = Duration::from_secs(15);
/// Somebody in the call with no audio track for this long cannot be heard: a muted microphone
/// still has its track.
const NO_AUDIO: Duration = Duration::from_secs(15);

/// Where the sound comes from and goes to.
pub enum Audio {
    /// Microphone and speakers of the system, with WebRTC's processing as set.
    Devices(AudioSettings),
    /// No device: 10 ms frames in, decrypted frames out with the identity of who sent them.
    Pcm {
        input: mpsc::Receiver<Vec<i16>>,
        output: mpsc::Sender<(String, Vec<i16>)>,
    },
}

/// The names of the microphones and of the outputs to choose from. A phone routes the sound
/// itself and lists nothing.
pub fn devices() -> (Vec<String>, Vec<String>) {
    let Ok(platform) = PlatformAudio::new() else {
        return Default::default();
    };
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return Default::default();
    }
    (
        listed(platform.recording_devices().map(|d| d.name)),
        listed(platform.playout_devices().map(|d| d.name)),
    )
}

/// Without the entry that only stands for the system's default.
fn listed(names: impl Iterator<Item = String>) -> Vec<String> {
    names
        .filter(|name| !name.is_empty() && !name.to_lowercase().starts_with("default"))
        .collect()
}

/// Where `saved` is in the system's list. Unset, or unplugged: the first, which is the default.
fn pick(names: impl Iterator<Item = String>, saved: Option<&str>) -> usize {
    saved
        .and_then(|saved| names.into_iter().position(|name| name == saved))
        .unwrap_or(0)
}

/// Which of the two devices to switch: both at the start of a call, later only a changed one,
/// since a switch restarts its stream.
fn switched(before: Option<&AudioSettings>, now: &AudioSettings) -> (bool, bool) {
    before.map_or((true, true), |before| {
        (before.microphone != now.microphone, before.speaker != now.speaker)
    })
}

/// The volumes of `settings` as factors: (sent, played).
fn gains(settings: &AudioSettings) -> (f32, f32) {
    (
        f32::from(settings.input_volume) / 100.0,
        f32::from(settings.output_volume) / 100.0,
    )
}

/// Devices and volumes: what can change while the call runs.
fn route(platform: &PlatformAudio, before: Option<&AudioSettings>, settings: &AudioSettings) {
    let (microphone, speaker) = switched(before, settings);
    choose_devices(platform, settings, microphone, speaker);
    let (sent, played) = gains(settings);
    platform.set_gains(sent, played);
}

/// Desktop only: a phone routes the sound itself.
fn choose_devices(platform: &PlatformAudio, settings: &AudioSettings, microphone: bool, speaker: bool) {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return;
    }
    // shortcut: on Windows the first device is not the default one, so an unset choice is left
    // alone there; going back to «Default» takes effect at the next start of the app.
    let keep = |saved: &Option<String>| cfg!(windows) && saved.is_none();
    if microphone && !keep(&settings.microphone) {
        let names = platform.recording_devices().map(|d| d.name);
        let at = pick(names, settings.microphone.as_deref());
        if let Err(error) = platform.switch_recording_device_by_index(at) {
            tracing::warn!(%error, "call microphone not chosen");
        }
    }
    if speaker && !keep(&settings.speaker) {
        let names = platform.playout_devices().map(|d| d.name);
        let at = pick(names, settings.speaker.as_deref());
        if let Err(error) = platform.switch_playout_device_by_index(at) {
            tracing::warn!(%error, "call output not chosen");
        }
    }
}

fn processing(settings: &AudioSettings) -> AudioProcessingOptions {
    AudioProcessingOptions {
        echo_cancellation: settings.echo_cancellation,
        noise_suppression: settings.noise_suppression,
        auto_gain_control: settings.auto_gain,
        ..Default::default()
    }
}

fn publishing(kbps: Option<u32>) -> TrackPublishOptions {
    TrackPublishOptions {
        source: TrackSource::Microphone,
        audio_encoding: kbps.map(|kbps| AudioEncoding {
            max_bitrate: u64::from(kbps) * 1000,
        }),
        ..Default::default()
    }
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
    if let Ok(mut env) = vm.attach_current_thread_permanently() {
        camera::init(&mut env, &context);
    }
    livekit::webrtc::android::initialize_android_context(&vm, &context)
}

/// Start the media side. Feed it the signalling commands and drain the events until `Ended`;
/// dropping the sender leaves too. Needs a tokio runtime.
pub fn start(audio: Audio) -> (mpsc::Sender<CallCommand>, mpsc::Receiver<CallEvent>) {
    start_with(audio, None)
}

/// [`start`] that also shows the video of the others on `screen`, and can send our camera.
pub fn start_with(
    audio: Audio,
    screen: Option<Screen>,
) -> (mpsc::Sender<CallCommand>, mpsc::Receiver<CallEvent>) {
    install_crypto_provider();
    let (commands, inbox) = mpsc::channel(256);
    let (events, out) = mpsc::channel(64);
    tokio::spawn(async move {
        let end = run(audio, screen, inbox, &events).await;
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

/// What we ask the SFU for: audio, camera and shared screen when there is a `screen` for it, and in an encrypted
/// call only encrypted tracks. The SFU can push a track nobody asked for, so what arrives is judged
/// again.
fn wanted(
    kind: TrackKind,
    source: TrackSource,
    encryption: EncryptionType,
    call_encrypted: bool,
    screen: bool,
) -> bool {
    let kind = match kind {
        TrackKind::Audio => true,
        TrackKind::Video => screen && matches!(source, TrackSource::Camera | TrackSource::Screenshare),
    };
    kind && (!call_encrypted || encryption == EncryptionType::Gcm)
}

/// Whether an audio track says that its sender can be heard.
fn voice(source: TrackSource) -> bool {
    source != TrackSource::ScreenshareAudio
}

/// The video tracks being shown, each with the slot it fills.
struct Shown<K>(HashMap<K, (video::Slot, u64, Option<AbortHandle>)>);

impl<K> Default for Shown<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: std::hash::Hash + Eq> Shown<K> {
    fn add(&mut self, key: K, slot: video::Slot, token: u64, task: Option<AbortHandle>) {
        self.0.insert(key, (slot, token, task));
    }

    /// The sender turned it off: its last frame must not stay.
    fn muted(&mut self, key: &K) {
        if let Some((slot, token, _)) = self.0.get(key) {
            slot.blank(*token);
        }
    }

    fn remove(&mut self, key: &K) {
        if let Some((slot, token, task)) = self.0.remove(key) {
            task.inspect(AbortHandle::abort);
            slot.end(token);
        }
    }
}

/// Whether a track that did arrive may be heard or seen. In an encrypted call it must be declared
/// encrypted and have its decryptor in place: livekit attaches none to a track declared plain, and
/// without one the frames are played as they come.
/// With `Audio::Devices` WebRTC plays a track by itself: ours arrive disabled (vendored livekit)
/// and only one that passes here is enabled.
fn hears(encryption: EncryptionType, decryptor: bool, call_encrypted: bool) -> bool {
    !call_encrypted || (encryption == EncryptionType::Gcm && decryptor)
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

/// In which of the connected SFUs each of the others is: gone only when in none.
#[derive(Default)]
struct Presence(HashMap<String, HashSet<usize>>);

impl Presence {
    /// Whether `identity` was not in that SFU yet.
    fn join(&mut self, sfu: usize, identity: &str) -> bool {
        self.0.entry(identity.to_owned()).or_default().insert(sfu)
    }

    /// Whether `identity` is now nowhere.
    fn leave(&mut self, sfu: usize, identity: &str) -> bool {
        let Some(sfus) = self.0.get_mut(identity) else {
            return false;
        };
        // Only from where they were: an SFU cannot say goodbye for somebody it never had.
        let gone = sfus.remove(&sfu) && sfus.is_empty();
        if gone {
            self.0.remove(identity);
        }
        gone
    }

    /// A lost SFU says nothing about who is still in the call.
    fn lost(&mut self, sfu: usize) {
        for sfus in self.0.values_mut() {
            sfus.remove(&sfu);
        }
    }
}

/// Who of the others has no audio here, and since when: never a mute wait without a word.
#[derive(Default)]
struct Silence {
    /// `None`: their audio arrives.
    since: HashMap<String, Option<Instant>>,
    /// An SFU was not reached: who publishes there may not even show up.
    lost: bool,
    told: bool,
}

impl Silence {
    fn present(&mut self, identity: &str, now: Instant) {
        self.since.entry(identity.to_owned()).or_insert(Some(now));
    }

    fn audio(&mut self, identity: &str, arrives: bool, now: Instant) {
        if arrives {
            self.since.insert(identity.to_owned(), None);
        } else if let Some(since) = self.since.get_mut(identity) {
            // Not inserted: the track of somebody who left may go after them.
            *since = Some(now);
        }
    }

    fn gone(&mut self, identity: &str) {
        self.since.remove(identity);
    }

    /// What is to be told now, if it changed.
    fn changed(&mut self, now: Instant) -> Option<bool> {
        let overdue = self
            .since
            .values()
            .flatten()
            .any(|since| now.saturating_duration_since(*since) >= NO_AUDIO);
        let tell = if self.lost || overdue {
            true
        } else if self.since.values().all(Option::is_none) {
            false
        } else {
            self.told
        };
        (tell != std::mem::replace(&mut self.told, tell)).then_some(tell)
    }
}

/// The URL of an SFU as written by any server: host in lower case, the port always there.
fn sfu_address(url: &str) -> String {
    let url = url.trim_end_matches('/');
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let (host, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let port = match host.rsplit_once(':') {
        Some((_, port)) if port.parse::<u16>().is_ok() => "",
        _ if scheme == "ws" => ":80",
        _ => ":443",
    };
    format!("{scheme}://{}{port}{path}", host.to_ascii_lowercase())
}

/// An SFU error for the log: addresses (and the token in their query) left out.
fn scrub(error: &str) -> String {
    let words = error.split(' ').map(|word| match word.contains("://") {
        true => "<url>",
        false => word,
    });
    words.collect::<Vec<_>>().join(" ")
}

/// A LiveKit room on one SFU.
type Place = (String, String);

/// Which LiveKit room a token opens on the SFU at `url`. Two connections to one room with our one
/// identity would throw each other out (two homeservers may share an SFU). The token is not
/// verified: whoever wrote it may name any room.
fn livekit_room(url: &str, jwt: &str) -> Option<Place> {
    let payload = jwt.split('.').nth(1)?;
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    let room = claims["video"]["room"].as_str()?;
    Some((sfu_address(url), room.to_owned()))
}

/// The places connected or connecting, one connection each, with the tokens that came meanwhile:
/// a failure hands the place to the next.
#[derive(Default)]
struct Places(HashMap<Place, VecDeque<(String, String)>>);

impl Places {
    /// The (URL, token) to connect with now, if the place is free.
    fn take(&mut self, place: Place, token: (String, String)) -> Option<(String, String)> {
        match self.0.entry(place) {
            std::collections::hash_map::Entry::Vacant(free) => {
                free.insert(VecDeque::new());
                Some(token)
            }
            std::collections::hash_map::Entry::Occupied(mut taken) => {
                taken.get_mut().push_back(token);
                None
            }
        }
    }

    /// The connection to `place` failed: what to try next, else the place is free again.
    fn failed(&mut self, place: &Place) -> Option<(String, String)> {
        let next = self.0.get_mut(place).and_then(VecDeque::pop_front);
        if next.is_none() {
            self.0.remove(place);
        }
        next
    }
}

/// Whether an identity seen on the SFU `index` is somebody: on ours anybody is, elsewhere only
/// who publishes there (MSC4195). Everybody has everybody's key, so a stranger's SFU could speak
/// as anyone.
fn expected(
    publishers: &HashSet<(String, String)>,
    index: usize,
    address: &str,
    identity: &str,
) -> bool {
    index == 0 || publishers.contains(&(address.to_owned(), identity.to_owned()))
}

/// Whether the track that arrived has its decryptor. That of somebody not expected there is turned
/// off: not even decrypted, a frame could ratchet the key of who it claims to be. Such a track stays
/// disabled, so the raw frames are never played or shown.
fn decryptor(room: &Room, track: (ParticipantIdentity, TrackSid), expected: bool) -> bool {
    let cryptor = room.e2ee_manager().frame_cryptors().remove(&track);
    if let Some(cryptor) = cryptor.as_ref().filter(|_| !expected) {
        cryptor.set_enabled(false);
    }
    cryptor.is_some()
}

struct Sfu {
    room: Room,
    address: String,
    departures: Departures,
}

/// Connect to one SFU.
async fn connect(
    url: String,
    jwt: String,
    encryption: Option<KeyProvider>,
) -> Result<(Room, mpsc::UnboundedReceiver<RoomEvent>), livekit::RoomError> {
    let mut options = RoomOptions::default();
    // We subscribe by hand, see `wanted`.
    options.auto_subscribe = false;
    // On one shared connection, publishing our camera renegotiates what we receive and libwebrtc
    // drops the sink of the other's video: it froze on the last picture.
    options.single_peer_connection = false;
    options.encryption = encryption.map(|key_provider| E2eeOptions {
        encryption_type: EncryptionType::Gcm,
        key_provider,
    });
    Room::connect(&url, &jwt, options).await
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

/// Our camera: published once, then muted and unmuted; the device runs only while on.
#[derive(Default)]
struct Sending {
    published: Option<(livekit::track::LocalVideoTrack, NativeVideoSource)>,
    device: Option<camera::Camera>,
    /// The rear camera of a phone instead of the front one.
    back: bool,
}

impl Sending {
    /// To the other camera of the phone; nothing while off. `false`: it could not be turned on.
    async fn flip(
        &mut self,
        room: &Room,
        screen: &Screen,
        failed: &mpsc::Sender<()>,
        keys: &Keys,
    ) -> bool {
        if self.device.is_none() {
            return true;
        }
        self.back = !self.back;
        // The device is free before the other one is opened.
        self.device = None;
        self.set(true, room, screen, failed, keys).await
    }

    /// `false`: it could not be turned on.
    async fn set(
        &mut self,
        on: bool,
        room: &Room,
        screen: &Screen,
        failed: &mpsc::Sender<()>,
        keys: &Keys,
    ) -> bool {
        if !on {
            self.device = None;
            if let Some((track, _)) = &self.published {
                track.mute();
            }
            return true;
        }
        if self.published.is_none() {
            let resolution = VideoResolution {
                width: camera::WIDTH,
                height: camera::HEIGHT,
            };
            let source = NativeVideoSource::new(resolution, false);
            let track = LocalVideoTrack::create_video_track(
                "camera",
                RtcVideoSource::Native(source.clone()),
            );
            let options = TrackPublishOptions {
                source: TrackSource::Camera,
                video_codec: VideoCodec::VP8,
                // One to one: one layer is what the other side shows.
                simulcast: false,
                ..Default::default()
            };
            let us = room.local_participant();
            let publish = us.publish_track(LocalTrack::Video(track.clone()), options);
            match publish.await {
                Ok(publication) => tracing::info!(
                    encryption = ?publication.encryption_type(),
                    "call camera published"
                ),
                Err(error) => {
                    tracing::warn!(%error, "call camera not published");
                    return false;
                }
            }
            self.published = Some((track, source));
        }
        let Some((track, source)) = &self.published else {
            return false;
        };
        // Before the first picture reaches the encoder.
        keys.use_own(room);
        let device = camera::Camera::start(
            &screen.camera,
            self.back,
            Some(source.clone()),
            screen.own.clone(),
            failed.clone(),
        );
        match device {
            Ok(device) => {
                self.device = Some(device);
                track.unmute();
                true
            }
            Err(error) => {
                tracing::warn!(%error, "call camera not started");
                track.mute();
                false
            }
        }
    }
}

/// Our screen: captured from the button press, published from the first picture on.
struct Sharing {
    capture: share::Capture,
    /// Set once the track is published.
    source: Arc<OnceLock<NativeVideoSource>>,
}

impl Sharing {
    fn start() -> Self {
        let source = Arc::new(OnceLock::<NativeVideoSource>::new());
        let into = source.clone();
        let capture = share::Capture::start(share::open, move |picture| {
            if let Some(source) = into.get() {
                source.capture_frame(&VideoFrame::new(VideoRotation::VideoRotation0, picture));
            }
        });
        Self { capture, source }
    }

    async fn signal(sharing: &mut Option<Self>) -> share::Signal {
        match sharing {
            Some(sharing) => sharing.capture.signals.recv().await.unwrap_or(share::Signal::Over),
            None => std::future::pending().await,
        }
    }

    /// `false`: nothing of the screen is in the call.
    async fn publish(&self, room: &Room, width: u32, height: u32, keys: &Keys, encrypted: bool) -> bool {
        let source = NativeVideoSource::new(VideoResolution { width, height }, true);
        let track = LocalVideoTrack::create_video_track("screen", RtcVideoSource::Native(source.clone()));
        let options = TrackPublishOptions {
            source: TrackSource::Screenshare,
            video_codec: VideoCodec::VP8,
            simulcast: false,
            video_encoding: Some(VideoEncoding { max_bitrate: 2_500_000, max_framerate: 15.0 }),
            ..Default::default()
        };
        match room.local_participant().publish_track(LocalTrack::Video(track), options).await {
            Ok(publication) => {
                tracing::info!(encryption = ?publication.encryption_type(), "call screen published");
                if encrypted && publication.encryption_type() != EncryptionType::Gcm {
                    tracing::warn!("call screen without encryption, withdrawn");
                    unshare(room).await;
                    return false;
                }
                // Before the first picture reaches the encoder.
                keys.use_own(room);
                let _ = self.source.set(source);
                true
            }
            Err(error) => {
                tracing::warn!(%error, "call screen not published");
                false
            }
        }
    }
}

/// Take our screen out of the call: muted, the others would keep its frame on screen. Found by
/// source, as a reconnect gives the track a new id.
async fn unshare(room: &Room) {
    let us = room.local_participant();
    for publication in us.track_publications().into_values() {
        if publication.source() == TrackSource::Screenshare
            && let Err(error) = us.unpublish_track(&publication.sid()).await
        {
            tracing::warn!(%error, "call screen not unpublished");
        }
    }
}

/// Why our share ends.
#[derive(Clone, Copy)]
enum Stop {
    Pressed,
    /// The capture says nothing more comes.
    Over,
}

/// The capture goes, `withdraw` takes the track out of the call, the result is what to say.
async fn end_share(
    sharing: &mut Option<Sharing>,
    why: Stop,
    withdraw: impl Future<Output = ()>,
) -> Option<ShareState> {
    let published = sharing.take().is_some_and(|share| share.source.get().is_some());
    match why {
        // Looked for by source, so asked even when we never saw it published.
        Stop::Pressed => {
            withdraw.await;
            None
        }
        Stop::Over if published => {
            withdraw.await;
            Some(ShareState::Ended)
        }
        Stop::Over => Some(ShareState::NotStarted),
    }
}

async fn run(
    mut audio: Audio,
    screen: Option<Screen>,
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
            Some(CallCommand::Audio(changed)) => {
                if let Audio::Devices(settings) = &mut audio {
                    *settings = changed;
                }
            }
            // Never before `Join`, and the camera only in a running call.
            Some(
                CallCommand::Subscribe { .. }
                | CallCommand::Publishers(_)
                | CallCommand::Camera(_)
                | CallCommand::FlipCamera
                | CallCommand::Share(_),
            ) => {}
            Some(CallCommand::Leave) | None => return Ok(()),
        }
    };

    let mut tasks = JoinSet::new();
    let mut output = None;
    // Held for the whole call: dropping it turns the devices off.
    let mut devices = None;
    let mut kbps = None;
    // What the devices are set to, to apply a later change.
    let mut applied = None;
    let source = match audio {
        Audio::Devices(settings) => {
            let platform = PlatformAudio::new().map_err(|error| {
                tracing::warn!(%error, "call audio devices not available");
                CallError::Audio
            })?;
            route(&platform, None, &settings);
            // Before the track is made: it takes the processing with it.
            if let Err(error) = platform.configure_audio_processing(processing(&settings)) {
                tracing::warn!(%error, "call audio processing not set");
            }
            kbps = Some(settings.kbps);
            applied = Some(settings);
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

    let encryption = encrypted.then(|| keys.provider.clone());
    matrix_domain::call::at_stage("SFU connection");
    // Nobody reads the events any more: the call is given up, and the devices go with it.
    let connected = tokio::select! {
        connected = connect(url.clone(), jwt.clone(), encryption.clone()) => connected,
        () = events.closed() => return Ok(()),
    };
    let (room, events_of_room) = connected.map_err(|error| {
        tracing::warn!(error = scrub(&error.to_string()), "call SFU not reached");
        CallError::Unreachable
    })?;

    let track = LocalAudioTrack::create_audio_track("microphone", source);
    if muted {
        track.mute();
    }
    matrix_domain::call::at_stage("microphone publication");
    let us = room.local_participant();
    let published = tokio::select! {
        published = us.publish_track(LocalTrack::Audio(track.clone()), publishing(kbps)) => published,
        () = events.closed() => {
            let _ = room.close().await;
            return Ok(());
        }
    };
    if let Err(error) = published {
        tracing::warn!(%error, "call microphone not published");
        let _ = room.close().await;
        return Err(CallError::Media);
    }
    keys.use_own(&room);
    matrix_domain::call::at_stage("waiting for the other participant");
    let _ = events.send(CallEvent::Connected).await;

    let participant = |identity: String, joined| {
        // Never wait here: a reader that stopped must not stop the media.
        let _ = events.try_send(CallEvent::Participant { identity, joined });
    };
    // Every SFU's events in one queue; the first is ours, where we publish.
    let (queue, mut room_events) = mpsc::unbounded_channel();
    let forward = |tasks: &mut JoinSet<()>, index, mut from: mpsc::UnboundedReceiver<RoomEvent>| {
        let queue = queue.clone();
        tasks.spawn(async move {
            while let Some(event) = from.recv().await {
                if queue.send((index, Some(event))).is_err() {
                    return;
                }
            }
            let _ = queue.send((index, None));
        });
    };
    forward(&mut tasks, 0, events_of_room);
    let mut places = Places::default();
    if let Some(place) = livekit_room(&url, &jwt) {
        places.take(place, (url.clone(), jwt.clone()));
    }
    let mut publishers = HashSet::new();
    let mut connecting = JoinSet::new();
    let dial = |connecting: &mut JoinSet<_>, place: Place, (url, jwt): (String, String)| {
        let connect = connect(url, jwt, encryption.clone());
        connecting.spawn(async move {
            (place, tokio::time::timeout(REMOTE_CONNECT, connect).await)
        });
    };
    let mut sfus = vec![Sfu {
        room,
        address: sfu_address(&url),
        departures: Departures::default(),
    }];
    let mut presence = Presence::default();
    let own = sfus[0].room.local_participant().identity().to_string();
    // Who speaks, as each SFU last said.
    let mut speaking = HashMap::<usize, Vec<String>>::new();
    let mut said = Vec::new();
    let mut silence = Silence::default();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    // Video tracks being shown, by their sid.
    let mut shown = Shown::default();
    let mut sharing = None::<Sharing>;
    let mut sending = Sending::default();
    let (camera_failed, mut camera_failures) = mpsc::channel::<()>(1);
    let has_screen = screen.is_some();
    let takes = |publication: &livekit::publication::RemoteTrackPublication| {
        wanted(
            publication.kind(),
            publication.source(),
            publication.encryption_type(),
            encrypted,
            has_screen,
        )
    };
    let end = loop {
        if let Some(unreachable) = silence.changed(Instant::now()) {
            let _ = events.try_send(CallEvent::Unreachable(unreachable));
        }
        let room = &sfus[0].room;
        tokio::select! {
            command = commands.recv() => match command {
                Some(CallCommand::SetKey { identity, index, key }) => {
                    keys.set(identity, index, key);
                    keys.use_own(room);
                }
                Some(CallCommand::Mute(true)) => track.mute(),
                Some(CallCommand::Mute(false)) => track.unmute(),
                Some(CallCommand::Join { .. }) => {}
                Some(CallCommand::Audio(changed)) => {
                    if let Some(platform) = &devices {
                        route(platform, applied.as_ref(), &changed);
                        applied = Some(changed);
                    }
                }
                Some(CallCommand::Share(true)) => {
                    if screen.is_some() && share::available() {
                        sharing.get_or_insert_with(Sharing::start);
                    } else {
                        let _ = events.send(CallEvent::Share(ShareState::NotStarted)).await;
                    }
                }
                Some(CallCommand::Share(false)) => {
                    end_share(&mut sharing, Stop::Pressed, unshare(room)).await;
                }
                Some(command @ (CallCommand::Camera(_) | CallCommand::FlipCamera)) => {
                    let done = match &screen {
                        Some(screen) => {
                            match command {
                                CallCommand::Camera(on) => {
                                    sending.set(on, room, screen, &camera_failed, &keys).await
                                }
                                _ => sending.flip(room, screen, &camera_failed, &keys).await,
                            }
                        }
                        None => false,
                    };
                    if !done {
                        let _ = events.try_send(CallEvent::CameraFailed);
                    }
                }
                Some(CallCommand::Subscribe { sfu_url, jwt }) => {
                    let Some((jwt, place)) = jwt.and_then(|jwt| {
                        let place = livekit_room(&sfu_url, &jwt)?;
                        Some((jwt, place))
                    }) else {
                        silence.lost = true;
                        continue;
                    };
                    if let Some(token) = places.take(place.clone(), (sfu_url, jwt)) {
                        dial(&mut connecting, place, token);
                    }
                }
                Some(CallCommand::Publishers(who)) => {
                    publishers = who
                        .into_iter()
                        .map(|(url, identity)| (sfu_address(&url), identity))
                        .collect();
                    // Their sync may come after the SFU told of them, and they may move.
                    for (index, sfu) in sfus.iter().enumerate().skip(1) {
                        for remote in sfu.room.remote_participants().into_values() {
                            let identity = remote.identity().to_string();
                            let publications = remote.track_publications().into_values();
                            if !expected(&publishers, index, &sfu.address, &identity) {
                                if presence.leave(index, &identity) {
                                    silence.gone(&identity);
                                    participant(identity.clone(), false);
                                }
                                // Off here too: an SFU may ignore the unsubscribe.
                                for ((who, _), cryptor) in sfu.room.e2ee_manager().frame_cryptors() {
                                    if who.as_str() == identity {
                                        cryptor.set_enabled(false);
                                    }
                                }
                                for publication in publications {
                                    shown.remove(&(index, publication.sid()));
                                    if let Some(track) = publication.track() {
                                        track.rtc_track().set_enabled(false);
                                    }
                                    if publication.is_subscribed() {
                                        publication.set_subscribed(false);
                                    }
                                }
                            } else if presence.join(index, &identity) {
                                silence.present(&identity, Instant::now());
                                participant(identity, true);
                                for publication in publications {
                                    if takes(&publication) {
                                        publication.set_subscribed(true);
                                    }
                                }
                            }
                        }
                    }
                }
                Some(CallCommand::Leave) | None => break Ok(()),
            },
            Some(connected) = connecting.join_next() => match connected {
                Ok((place, Ok(Ok((room, from))))) => {
                    forward(&mut tasks, sfus.len(), from);
                    sfus.push(Sfu { room, address: place.0, departures: Departures::default() });
                }
                Ok((place, failed)) => {
                    let error = match failed {
                        Ok(Err(error)) => scrub(&error.to_string()),
                        _ => "no answer in time".to_owned(),
                    };
                    tracing::warn!(error, "SFU of a call member not reached");
                    match places.failed(&place) {
                        Some(token) => dial(&mut connecting, place, token),
                        None => silence.lost = true,
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "SFU connection task failed");
                    silence.lost = true;
                }
            },
            Some(()) = camera_failures.recv() => {
                sending.set(false, room, screen.as_ref().expect("a camera has a screen"), &camera_failed, &keys).await;
                let _ = events.try_send(CallEvent::CameraFailed);
            }
            signal = Sharing::signal(&mut sharing) => {
                let state = match (signal, &sharing) {
                    (share::Signal::First { width, height }, Some(share)) => {
                        if share.publish(room, width, height, &keys, encrypted).await {
                            ShareState::Active
                        } else {
                            sharing = None;
                            ShareState::NotStarted
                        }
                    }
                    (share::Signal::Over, _) => {
                        match end_share(&mut sharing, Stop::Over, unshare(room)).await {
                            Some(state) => state,
                            None => continue,
                        }
                    }
                    (share::Signal::First { .. }, None) => continue,
                };
                // Waited for, unlike other news: the bar must not keep a share that is not there.
                let _ = events.send(CallEvent::Share(state)).await;
            }
            _ = tick.tick() => {}
            // `queue` is held here, so it never closes.
            Some((index, event)) = room_events.recv() => {
                let sfu = &mut sfus[index];
                let room = &sfu.room;
                let known = |identity: &str| expected(&publishers, index, &sfu.address, identity);
                match event {
                    Some(RoomEvent::Connected { participants_with_tracks }) => {
                        for (remote, publications) in participants_with_tracks {
                            let identity = remote.identity().to_string();
                            if !known(&identity) {
                                continue;
                            }
                            presence.join(index, &identity);
                            silence.present(&identity, Instant::now());
                            participant(identity, true);
                            for publication in publications {
                                if takes(&publication) {
                                    publication.set_subscribed(true);
                                }
                            }
                        }
                    }
                    Some(RoomEvent::ParticipantConnected(remote)) if known(remote.identity().as_str()) => {
                        let identity = remote.identity().to_string();
                        presence.join(index, &identity);
                        silence.present(&identity, Instant::now());
                        participant(identity, true);
                    }
                    Some(RoomEvent::ParticipantDisconnected(remote)) => {
                        let identity = remote.identity().to_string();
                        if sfu.departures.left(&identity) && presence.leave(index, &identity) {
                            silence.gone(&identity);
                            participant(identity, false);
                        }
                    }
                    Some(RoomEvent::Reconnecting) => sfu.departures.reconnecting = true,
                    Some(RoomEvent::Reconnected) => {
                        let remotes = room.remote_participants();
                        let present = remotes.keys().map(|identity| identity.to_string()).collect();
                        for identity in sfu.departures.reconnected(&present) {
                            if presence.leave(index, &identity) {
                                silence.gone(&identity);
                                participant(identity, false);
                            }
                        }
                        // We subscribe by hand, so nobody asks again on a new session.
                        for remote in remotes.into_values().filter(|r| known(r.identity().as_str())) {
                            for publication in remote.track_publications().into_values() {
                                if takes(&publication) {
                                    publication.set_subscribed(true);
                                }
                            }
                        }
                        keys.use_own(room);
                    }
                    Some(RoomEvent::TrackPublished { publication, participant: from }) if known(from.identity().as_str()) => {
                        if takes(&publication) {
                            publication.set_subscribed(true);
                        } else if encrypted && publication.encryption_type() != EncryptionType::Gcm {
                            tracing::warn!("call track without encryption, not subscribed");
                        }
                    }
                    Some(RoomEvent::TrackSubscribed { track: RemoteTrack::Audio(remote), publication, participant: from }) => {
                        let known = known(from.identity().as_str());
                        let decryptor = decryptor(room, (from.identity(), publication.sid()), known);
                        if !known || !hears(publication.encryption_type(), decryptor, encrypted) {
                            tracing::warn!(identity = %from.identity(), "call audio not expected or not encrypted, dropped");
                            remote.rtc_track().set_enabled(false);
                            publication.set_subscribed(false);
                            continue;
                        }
                        remote.enable();
                        if voice(publication.source()) {
                            silence.audio(&from.identity().to_string(), true, Instant::now());
                            // Muted before we came: no event will say it.
                            if publication.is_muted() {
                                let identity = from.identity().to_string();
                                let _ = events.try_send(CallEvent::Muted { identity, muted: true });
                            }
                        }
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
                    Some(RoomEvent::TrackSubscribed { track: RemoteTrack::Video(remote), publication, participant: from }) => {
                        let known = known(from.identity().as_str());
                        let decryptor = decryptor(room, (from.identity(), publication.sid()), known);
                        let Some(screen) = screen.as_ref().filter(|_| {
                            known && takes(&publication) && hears(publication.encryption_type(), decryptor, encrypted)
                        }) else {
                            tracing::warn!(identity = %from.identity(), "call video not expected or not encrypted, dropped");
                            remote.rtc_track().set_enabled(false);
                            publication.set_subscribed(false);
                            continue;
                        };
                        remote.enable();
                        tracing::info!(identity = %from.identity(), "call video subscribed");
                        let source = publication.source();
                        let slot = screen.slot(source).clone();
                        let most = if source == TrackSource::Screenshare { video::SHARE_SIDE } else { video::MAX_SIDE };
                        let token = slot.begin();
                        let sid = publication.sid();
                        let into = slot.clone();
                        let task = tasks.spawn(async move {
                            tokio::time::sleep(VIDEO_SETTLE).await;
                            // Holds only the newest frame: a late one is dropped.
                            let mut stream = NativeVideoStream::new(remote.rtc_track());
                            while let Some(frame) = stream.next().await {
                                if !publication.is_muted() {
                                    into.put(token, video::picture(frame.buffer.as_ref(), frame.rotation, most));
                                }
                            }
                        });
                        shown.add((index, sid), slot, token, Some(task));
                    }
                    Some(RoomEvent::TrackUnsubscribed { track: RemoteTrack::Video(remote), publication, .. }) => {
                        remote.disable();
                        shown.remove(&(index, publication.sid()));
                    }
                    Some(RoomEvent::ActiveSpeakersChanged { speakers }) => {
                        let speakers = speakers.iter().map(|p| p.identity().to_string());
                        // Our own only counts on our SFU, where we publish.
                        speaking.insert(index, speakers.filter(|s| known(s) || (index == 0 && *s == own)).collect());
                        let all: BTreeSet<&String> = speaking.values().flatten().collect();
                        let all: Vec<String> = all.into_iter().cloned().collect();
                        if all != said && events.try_send(CallEvent::Speaking(all.clone())).is_ok() {
                            said = all;
                        }
                    }
                    Some(RoomEvent::TrackUnmuted { participant: from, publication }) => {
                        let identity = from.identity().to_string();
                        if voice(publication.source()) && publication.kind() == TrackKind::Audio && known(&identity) {
                            let _ = events.try_send(CallEvent::Muted { identity, muted: false });
                        }
                    }
                    Some(RoomEvent::TrackMuted { participant: from, publication }) => {
                        let identity = from.identity().to_string();
                        if voice(publication.source()) && publication.kind() == TrackKind::Audio && known(&identity) {
                            let _ = events.try_send(CallEvent::Muted { identity, muted: true });
                        }
                        // The other one turned the camera off: its last frame must not stay.
                        shown.muted(&(index, publication.sid()));
                    }
                    // Its decryptor goes with it: whatever its receiver gets next is checked again.
                    Some(RoomEvent::TrackUnsubscribed { track: RemoteTrack::Audio(remote), publication, participant: from }) => {
                        remote.disable();
                        if known(from.identity().as_str()) && voice(publication.source()) {
                            silence.audio(&from.identity().to_string(), false, Instant::now());
                        }
                    }
                    Some(RoomEvent::LocalTrackRepublished { .. }) => keys.use_own(room),
                    Some(RoomEvent::E2eeStateChanged { participant, state }) => {
                        let identity = participant.identity().to_string();
                        tracing::info!(%identity, ?state, "call frame encryption");
                        if state == EncryptionState::MissingKey && known(&identity) {
                            let _ = events.try_send(CallEvent::MissingKey { identity });
                        }
                    }
                    Some(RoomEvent::Disconnected { reason }) => {
                        tracing::warn!(?reason, index, "call disconnected by an SFU");
                        if index == 0 {
                            break Err(CallError::Media);
                        }
                        presence.lost(index);
                        silence.lost = true;
                    }
                    Some(_) => {}
                    None if index == 0 => break Err(CallError::Media),
                    None => {}
                }
            }
        }
    };
    drop(sending);
    drop(sharing);
    for key in shown.0.keys().cloned().collect::<Vec<_>>() {
        shown.remove(&key);
    }
    for sfu in sfus {
        if let Err(error) = sfu.room.close().await {
            tracing::warn!(%error, "call not closed cleanly");
        }
    }
    drop(devices);
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encrypted_call_takes_only_encrypted_tracks() {
        use TrackKind::{Audio, Video};
        use TrackSource::{Camera, Microphone, Screenshare};
        for (kind, source) in [(Audio, Microphone), (Video, Camera)] {
            assert!(wanted(kind, source, EncryptionType::Gcm, true, true));
            assert!(!wanted(kind, source, EncryptionType::None, true, true));
            assert!(!wanted(kind, source, EncryptionType::Custom, true, true));
            assert!(wanted(kind, source, EncryptionType::None, false, true));
        }
        // No screen, no video; only the camera is shown.
        assert!(!wanted(Video, Camera, EncryptionType::Gcm, true, false));
        assert!(wanted(Video, Screenshare, EncryptionType::Gcm, true, true));
        assert!(!wanted(Video, Screenshare, EncryptionType::None, true, true));
        assert!(!wanted(Video, Screenshare, EncryptionType::Gcm, true, false));
    }

    #[test]
    fn the_sound_of_a_screen_is_not_the_voice_of_its_sender() {
        assert!(voice(TrackSource::Microphone));
        assert!(!voice(TrackSource::ScreenshareAudio));
    }

    /// A share still at the picker, or with its track out.
    fn share(published: bool) -> Option<Sharing> {
        let source = Arc::new(OnceLock::new());
        if published {
            let size = VideoResolution { width: 2, height: 2 };
            let _ = source.set(NativeVideoSource::new(size, true));
        }
        Some(Sharing { capture: share::Capture::start(|| None, |_| {}), source })
    }

    /// Stop pressed or source lost: nothing of the screen is captured or left in the call.
    #[tokio::test]
    async fn a_share_that_ends_leaves_no_capture_and_no_track() {
        for (why, published, withdrawn, said) in [
            (Stop::Pressed, true, true, None),
            // Found by source in the call, so asked for even if we never saw it published.
            (Stop::Pressed, false, true, None),
            (Stop::Over, true, true, Some(ShareState::Ended)),
            (Stop::Over, false, false, Some(ShareState::NotStarted)),
        ] {
            let mut sharing = share(published);
            let mut asked = false;
            let state = end_share(&mut sharing, why, async { asked = true }).await;
            assert!(sharing.is_none(), "the capture lives on");
            assert_eq!((asked, state), (withdrawn, said));
        }
    }

    #[test]
    fn a_camera_off_leaves_the_screen_and_a_share_over_leaves_the_camera() {
        let screen = Screen::new(|| {});
        let one = || Picture { width: 1, height: 1, rgba: vec![9; 4] };
        let shows = |slot: &video::Slot| slot.take().map(|p| p.is_some());
        let mut shown = Shown::default();
        for (key, source) in [("camera", TrackSource::Camera), ("share", TrackSource::Screenshare)] {
            let slot = screen.slot(source).clone();
            let token = slot.begin();
            slot.put(token, one());
            shown.add(key, slot, token, None);
        }
        assert_eq!((shows(&screen.remote), shows(&screen.share)), (Some(true), Some(true)));
        shown.muted(&"camera");
        assert_eq!((shows(&screen.remote), shows(&screen.share)), (Some(false), None));
        shown.remove(&"share");
        assert_eq!((shows(&screen.remote), shows(&screen.share)), (None, Some(false)));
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
    fn somebody_is_gone_only_when_in_no_sfu() {
        let mut presence = Presence::default();
        presence.join(0, "them");
        presence.join(1, "them");
        assert!(!presence.leave(0, "them"));
        assert!(!presence.leave(0, "other"));
        assert!(presence.leave(1, "them"));
        // Losing an SFU is not a departure; leaving the last one still is.
        presence.join(0, "them");
        presence.join(1, "them");
        presence.lost(1);
        assert!(presence.leave(0, "them"));
        // A lost or unrelated SFU cannot report a departure.
        presence.join(1, "them");
        presence.lost(1);
        assert!(!presence.leave(1, "them"));
    }

    #[test]
    fn a_long_silence_is_told_until_the_audio_comes() {
        let (mut silence, t) = (Silence::default(), Instant::now());
        assert_eq!(silence.changed(t), None, "alone");
        silence.present("them", t);
        silence.present("them", t + NO_AUDIO);
        assert_eq!(silence.changed(t + NO_AUDIO / 2), None);
        assert_eq!(silence.changed(t + NO_AUDIO), Some(true));
        assert_eq!(silence.changed(t + NO_AUDIO), None, "told once");
        silence.audio("them", true, t);
        assert_eq!(silence.changed(t + NO_AUDIO), Some(false));
        silence.audio("them", false, t);
        assert_eq!(silence.changed(t + NO_AUDIO), Some(true));
        silence.gone("them");
        silence.audio("them", false, t);
        assert_eq!(silence.changed(t + NO_AUDIO), Some(false));
        silence.lost = true;
        assert_eq!(silence.changed(t), Some(true));
        assert_eq!(silence.changed(t + NO_AUDIO), None, "stays");
    }

    #[test]
    fn one_livekit_room_is_entered_once() {
        let token = |room: &str| {
            let claims = serde_json::json!({ "video": { "room": room } }).to_string();
            format!(
                "h.{}.s",
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims)
            )
        };
        let ours = livekit_room("wss://sfu", &token("r"));
        for same in ["wss://SFU", "wss://sfu:443/"] {
            assert_eq!(ours, livekit_room(same, &token("r")), "{same}");
        }
        assert_ne!(ours, livekit_room("wss://sfu:444", &token("r")));
        assert_eq!(sfu_address("wss://[::1]"), sfu_address("wss://[::1]:443"));
        assert!(ours.is_some());
        assert_eq!(ours, livekit_room("wss://sfu/", &token("r")));
        assert_ne!(ours, livekit_room("wss://other", &token("r")));
        assert_ne!(ours, livekit_room("wss://sfu", &token("q")));
        assert_eq!(livekit_room("wss://sfu", "not.a.token"), None);
    }

    #[test]
    fn a_failed_token_hands_its_place_to_the_next() {
        let mut places = Places::default();
        let place = ("wss://sfu:443".to_owned(), "r".to_owned());
        let token = |jwt: &str| ("wss://sfu".to_owned(), jwt.to_owned());
        assert_eq!(places.take(place.clone(), token("fake")), Some(token("fake")));
        assert_eq!(places.take(place.clone(), token("good")), None, "one at a time");
        assert_eq!(places.failed(&place), Some(token("good")));
        assert_eq!(places.take(place.clone(), token("other")), None, "still one");
        assert_eq!(places.failed(&place), Some(token("other")));
        assert_eq!(places.failed(&place), None);
        assert_eq!(places.take(place, token("late")), Some(token("late")), "free again");
    }

    #[test]
    fn elsewhere_only_who_publishes_there_is_somebody() {
        let publishers = HashSet::from([("wss://eve:443".to_owned(), "eve".to_owned())]);
        assert!(expected(&publishers, 0, "wss://own:443", "them"));
        assert!(expected(&publishers, 1, "wss://eve:443", "eve"));
        assert!(!expected(&publishers, 1, "wss://eve:443", "them"), "as someone else");
        assert!(!expected(&publishers, 2, "wss://other:443", "eve"), "not their SFU");
    }

    #[test]
    fn the_saved_device_is_picked_by_name_and_the_default_when_it_is_gone() {
        let names = || ["default: Built-in", "Built-in", "Headset"].map(String::from);
        assert_eq!(pick(names().into_iter(), Some("Headset")), 2);
        assert_eq!(pick(names().into_iter(), Some("Unplugged")), 0);
        assert_eq!(pick(names().into_iter(), None), 0);
        assert_eq!(listed(names().into_iter()), ["Built-in", "Headset"]);
    }

    #[test]
    fn a_change_in_call_switches_only_what_changed_and_sets_the_volumes() {
        let before = AudioSettings::default();
        let mut now = before.clone();
        assert_eq!(switched(None, &now), (true, true), "a call starts");
        assert_eq!(switched(Some(&before), &now), (false, false));
        now.speaker = Some("Headset".into());
        assert_eq!(switched(Some(&before), &now), (false, true));
        now.microphone = Some("Headset".into());
        assert_eq!(switched(Some(&before), &now), (true, true));
        assert_eq!(gains(&before), (1.0, 1.0));
        now.input_volume = 50;
        now.output_volume = 200;
        assert_eq!(gains(&now), (0.5, 2.0));
    }

    #[test]
    fn the_settings_reach_the_processing_and_the_publication() {
        let settings = AudioSettings {
            echo_cancellation: false,
            auto_gain: false,
            kbps: 24,
            ..Default::default()
        };
        let p = processing(&settings);
        assert!(!p.echo_cancellation && p.noise_suppression && !p.auto_gain_control);
        let bitrate = |o: TrackPublishOptions| o.audio_encoding.map(|e| e.max_bitrate);
        assert_eq!(bitrate(publishing(Some(settings.kbps))), Some(24_000));
        assert_eq!(bitrate(publishing(None)), None);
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
            Some(CallEvent::Ended(Some(CallError::Unreachable)))
        );
    }

    /// The call is given up while the SFU does not answer: the media, and the devices it holds, go at once.
    #[tokio::test]
    async fn dropping_the_events_stops_a_connection_that_hangs() {
        let sfu = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sfu.local_addr().unwrap().port();
        // Accepts and says nothing, keeping the connections open.
        std::thread::spawn(move || {
            let _held: Vec<_> = sfu.incoming().collect();
        });
        let (commands, events) = start(pcm());
        let join = CallCommand::Join { sfu_url: format!("ws://127.0.0.1:{port}"), jwt: "not.a.token".into(), encrypted: false };
        commands.send(join).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(events);
        let gone = tokio::time::timeout(Duration::from_secs(2), commands.closed()).await;
        assert!(gone.is_ok(), "still connecting after the call was given up");
    }

    /// On a phone no file holds root certificates: without bundled ones no `wss` SFU is reached.
    #[test]
    fn phones_bring_their_own_root_certificates() {
        let manifest = include_str!("../Cargo.toml");
        let phones = manifest
            .split("\n[")
            .find(|t| t.starts_with("target.'cfg(any(target_os = \"ios\", target_os = \"android\"))'.dependencies]"));
        assert!(phones.is_some_and(|t| t.contains("\"rustls-tls-webpki-roots\"")));
    }

    #[test]
    fn a_logged_error_names_no_server_and_no_token() {
        assert_eq!(
            scrub("sending request for url (https://sfu.example/rtc?access_token=abc): timed out"),
            "sending request for url <url> timed out"
        );
    }
}
