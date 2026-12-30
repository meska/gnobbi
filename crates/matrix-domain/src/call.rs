//! What the MatrixRTC signalling tells the media layer. SDK-free, so the media side needs no
//! Matrix dependency.

/// Somebody in the call of a room, as the membership tells. `identity` is what `CallEvent` speaks
/// of; `name` and `avatar` (an mxc URI) are those of the room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Participant {
    pub user_id: String,
    pub name: String,
    pub avatar: Option<String>,
    pub identity: String,
    /// This device.
    pub own: bool,
}

/// From signalling to media. `Debug` never shows the token or a key.
#[derive(Clone, PartialEq, Eq)]
pub enum CallCommand {
    /// Connect to the SFU. `encrypted`: the room is, so the frames must be too.
    Join {
        sfu_url: String,
        jwt: String,
        encrypted: bool,
    },
    /// Also listen on the SFU another member publishes on. `jwt` is `None` when there is no way
    /// there: a URL we do not trust, or no token for it.
    Subscribe {
        sfu_url: String,
        jwt: Option<String>,
    },
    /// Who publishes where besides our own SFU, as (SFU URL, LiveKit identity), sent whole at
    /// every change: elsewhere nobody else is listened to.
    Publishers(Vec<(String, String)>),
    /// Frame key of one participant (our own included: it encrypts what we publish).
    SetKey {
        identity: String,
        index: u8,
        key: Vec<u8>,
    },
    /// Stop or resume sending our microphone.
    Mute(bool),
    /// Turn our camera on or off.
    Camera(bool),
    /// The other camera of a phone.
    FlipCamera,
    /// Share a screen or a window (the system asks which one), or stop.
    Share(bool),
    /// The sound settings changed during the call: devices and volumes apply now.
    Audio(AudioSettings),
    /// Disconnect. Always the last command.
    Leave,
}

/// The bitrates of the voice (Opus) a call can be set to, in kbit/s.
pub const CALL_KBPS: [u32; 4] = [12, 24, 48, 96];

/// What the user chose for the sound of the calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSettings {
    /// Device names as the system lists them; `None`: the system's own choice.
    pub microphone: Option<String>,
    pub speaker: Option<String>,
    pub echo_cancellation: bool,
    pub noise_suppression: bool,
    pub auto_gain: bool,
    /// One of [`CALL_KBPS`].
    pub kbps: u32,
    /// Percent of the microphone's level that is sent, and of the others' that is played:
    /// 0..=[`CALL_VOLUME_MAX`], 100 leaves it alone.
    pub input_volume: u16,
    pub output_volume: u16,
}

pub const CALL_VOLUME_MAX: u16 = 200;

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            microphone: None,
            speaker: None,
            echo_cancellation: true,
            noise_suppression: true,
            auto_gain: true,
            kbps: 48,
            input_volume: 100,
            output_volume: 100,
        }
    }
}

/// From media to whoever runs the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallEvent {
    /// Connected to the SFU and publishing.
    Connected,
    /// A LiveKit participant came or went.
    Participant { identity: String, joined: bool },
    /// Who speaks now (our own identity included), sent whole at every change.
    Speaking(Vec<String>),
    /// A participant's microphone was muted or unmuted.
    Muted { identity: String, muted: bool },
    /// Frames of this participant cannot be decrypted for lack of their key.
    MissingKey { identity: String },
    /// `true`: somebody in the call cannot be heard (their SFU is not reached, or no audio of
    /// theirs arrives). `false`: everybody is heard again.
    Unreachable(bool),
    /// Our camera could not be used: it is off.
    CameraFailed,
    /// What became of the screen we were asked to share.
    Share(ShareState),
    /// Always the last event; `None` after a `Leave`.
    Ended(Option<CallError>),
}

impl std::fmt::Debug for CallCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Join {
                sfu_url, encrypted, ..
            } => write!(f, "Join {{ sfu_url: {sfu_url:?}, encrypted: {encrypted} }}"),
            Self::Subscribe { sfu_url, .. } => write!(f, "Subscribe {{ sfu_url: {sfu_url:?} }}"),
            Self::Publishers(who) => write!(f, "Publishers({who:?})"),
            Self::SetKey {
                identity, index, ..
            } => write!(f, "SetKey {{ identity: {identity:?}, index: {index} }}"),
            Self::Mute(muted) => write!(f, "Mute({muted})"),
            Self::Camera(on) => write!(f, "Camera({on})"),
            Self::FlipCamera => f.write_str("FlipCamera"),
            Self::Share(on) => write!(f, "Share({on})"),
            Self::Audio(settings) => write!(f, "Audio({settings:?})"),
            Self::Leave => f.write_str("Leave"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareState {
    /// The others see it.
    Active,
    /// It was seen and is over: the window closed, or the system stopped it.
    Ended,
    /// Nothing was ever shared: cancelled, refused or failed (the system does not say which).
    NotStarted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The server advertises no LiveKit transport.
    NoTransport,
    /// Sticky or delayed events are missing.
    ServerUnsupported,
    Token,
    Keys,
    /// The microphone and speakers could not be opened.
    Audio,
    /// The system does not let the app use the microphone.
    MicrophoneDenied,
    /// Our SFU did not answer.
    Unreachable,
    Media,
    /// The call did not connect in time.
    Timeout,
    /// The room's power levels do not let us take part.
    NotAllowed,
}

/// Why the call test of Settings did not pass. Each variant is something the test saw fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestFailure {
    /// The homeserver did not answer.
    Unreachable,
    /// No MSC4354.
    Sticky,
    /// No MSC4140.
    Delayed,
    /// No LiveKit transport advertised.
    Transport,
    /// A token is only given for a joined room, and there is none.
    NoRoom,
    Token,
    /// The media server was not reached, or refused the track.
    Sfu,
    /// Connected, but the sent sound never came back.
    Silence,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_secrets() {
        let join = CallCommand::Join {
            sfu_url: "wss://sfu".into(),
            jwt: "secret".into(),
            encrypted: true,
        };
        let key = CallCommand::SetKey {
            identity: "id".into(),
            index: 1,
            key: vec![77; 4],
        };
        let shown = format!("{join:?} {key:?}");
        assert!(
            !shown.contains("secret") && !shown.contains("77"),
            "{shown}"
        );
    }
}

static STAGE: std::sync::Mutex<&str> = std::sync::Mutex::new("not started");

/// The step the connection of the call is in, for the log when it stops there. One call at a time.
pub fn at_stage(stage: &'static str) {
    *STAGE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = stage;
}

/// The last step [`at_stage`] was told.
pub fn stage() -> &'static str {
    *STAGE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
