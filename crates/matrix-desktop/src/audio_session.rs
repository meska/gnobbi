//! Who owns the iOS audio session: voice notes, the recorder and the viewer's video say what they are doing and the
//! category follows. Only iOS has a session; elsewhere this is bookkeeping and nothing else.
use crate::video_player::AudioSession;
use std::sync::Mutex;

/// What to do with the session besides setting the category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activation {
    /// At launch: the category alone, nothing is interrupted.
    Keep,
    Activate,
    /// A voice note or a recording ended: deactivate and tell the other apps, so their music resumes.
    Release,
}

type Change = Option<(AudioSession, Activation)>;

#[derive(Default)]
struct Holders {
    voices: u32,
    recordings: u32,
    calls: u32,
    video_sound: bool,
}

impl Holders {
    /// `None` while a note is being recorded or a call is on: their PlayAndRecord stays.
    fn category(&self) -> Option<AudioSession> {
        if self.recordings > 0 || self.calls > 0 {
            None
        } else if self.voices > 0 || self.video_sound {
            Some(AudioSession::Playback)
        } else {
            Some(AudioSession::Ambient)
        }
    }

    fn video(&mut self, sound: bool) -> Change {
        self.video_sound = sound;
        Some((self.category()?, Activation::Activate))
    }

    fn count(&mut self, kind: Kind) -> &mut u32 {
        match kind {
            Kind::Voice => &mut self.voices,
            Kind::Recording => &mut self.recordings,
            Kind::Call => &mut self.calls,
        }
    }

    fn take(&mut self, kind: Kind) -> Change {
        *self.count(kind) += 1;
        Some((self.category()?, Activation::Activate))
    }

    fn release(&mut self, kind: Kind) -> Change {
        *self.count(kind) -= 1;
        let category = self.category()?;
        Some((category, if category == AudioSession::Ambient { Activation::Release } else { Activation::Activate }))
    }
}

/// The AVAudioSessionCategoryOptions of PlayAndRecord, as raw bits: AllowBluetooth and AllowBluetoothA2DP.
/// A plugged or Bluetooth headset (or car) comes first, else the earpiece; the loudspeaker is the call bar's button.
pub fn record_options() -> usize {
    0x4 | 0x20
}

static HOLDERS: Mutex<Holders> = Mutex::new(Holders { voices: 0, recordings: 0, calls: 0, video_sound: false });

fn change(f: impl FnOnce(&mut Holders) -> Change) {
    // Applied under the lock, so two changes reach the system in the order they were decided.
    let mut holders = HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((category, activation)) = f(&mut holders) {
        apply(category, activation);
    }
}

/// At launch: the default category (SoloAmbient) lets a muted video bubble stop the music of another app.
pub fn start() {
    change(|_| Some((AudioSession::Ambient, Activation::Keep)));
}

/// The viewer's video has sound, or not.
pub fn set_video(session: AudioSession) {
    change(|h| h.video(session == AudioSession::Playback));
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Voice,
    Recording,
    Call,
}

/// Holds the session for a playing voice note, a recording or a call; dropping it gives the session back.
/// Drop it after the audio stream: a session with a running stream refuses to deactivate.
#[derive(Debug)]
pub struct Hold(Kind);

impl Hold {
    pub fn voice() -> Self {
        Self::new(Kind::Voice)
    }

    /// Take it before the recorder sets PlayAndRecord.
    pub fn recording() -> Self {
        Self::new(Kind::Recording)
    }

    /// Take it before the call sets PlayAndRecord.
    pub fn call() -> Self {
        Self::new(Kind::Call)
    }

    fn new(kind: Kind) -> Self {
        change(|h| h.take(kind));
        Self(kind)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        change(|h| h.release(self.0));
    }
}

#[cfg(not(target_os = "ios"))]
fn apply(_: AudioSession, _: Activation) {}

/// `Ambient` mixes with the audio of other apps; `Playback` takes it over and ignores the silent switch.
#[cfg(target_os = "ios")]
fn apply(session: AudioSession, activation: Activation) {
    use objc2_avf_audio::{AVAudioSession, AVAudioSessionCategoryAmbient, AVAudioSessionCategoryPlayback, AVAudioSessionSetActiveOptions};
    // SAFETY: plain AVAudioSession calls on the shared session.
    unsafe {
        let shared = AVAudioSession::sharedInstance();
        if activation == Activation::Release
            && let Err(e) = shared.setActive_withOptions_error(false, AVAudioSessionSetActiveOptions::NotifyOthersOnDeactivation)
        {
            log::warn!("gnobbi audio session: deactivation failed: {e}");
        }
        let category = match session {
            AudioSession::Ambient => AVAudioSessionCategoryAmbient,
            AudioSession::Playback => AVAudioSessionCategoryPlayback,
        };
        if let Some(category) = category && shared.setCategory_error(category).is_ok() && activation == Activation::Activate {
            let _ = shared.setActive_error(true);
        }
        log::info!("gnobbi audio session: {} ({activation:?})", shared.category());
    }
}

#[cfg(test)]
mod tests {
    use super::{Activation::*, Holders, Kind::*};
    use crate::video_player::AudioSession::{Ambient, Playback};

    #[test]
    fn a_voice_note_takes_playback_and_gives_it_back_to_the_other_apps() {
        let mut h = Holders::default();
        assert_eq!(h.category(), Some(Ambient), "at launch");
        assert_eq!(h.take(Voice), Some((Playback, Activate)));
        assert_eq!(h.release(Voice), Some((Ambient, Release)));
    }

    #[test]
    fn the_category_does_not_change_while_recording() {
        let mut h = Holders::default();
        h.take(Recording);
        assert_eq!(h.take(Voice), None);
        assert_eq!(h.video(false), None);
        assert_eq!(h.release(Voice), None);
        assert_eq!(h.release(Recording), Some((Ambient, Release)));
    }

    /// Without them the other side is only heard from the earpiece, and a Bluetooth headset not at all.
    #[test]
    fn a_call_is_heard_on_the_earpiece_or_the_headset() {
        const BLUETOOTH: usize = 0x4;
        const BLUETOOTH_A2DP: usize = 0x20;
        // Not DefaultToSpeaker (0x8): a voice call starts on the earpiece, the speaker is the bar's button.
        assert_eq!(super::record_options(), BLUETOOTH | BLUETOOTH_A2DP);
    }

    #[test]
    fn nothing_takes_the_session_from_a_call() {
        let mut h = Holders::default();
        h.take(Call);
        assert_eq!(h.take(Recording), None);
        assert_eq!(h.release(Recording), None, "a note recorded in a call does not end its session");
        h.take(Voice);
        assert_eq!(h.release(Voice), None);
        assert_eq!(h.video(true), None);
        h.video(false);
        assert_eq!(h.release(Call), Some((Ambient, Release)));
    }

    #[test]
    fn a_playing_note_and_a_video_with_sound_keep_playback_for_each_other() {
        let mut h = Holders::default();
        h.take(Voice);
        assert_eq!(h.video(false), Some((Playback, Activate)), "a muted video does not mix the note");
        h.video(true);
        assert_eq!(h.release(Voice), Some((Playback, Activate)), "the video still has sound");
        assert_eq!(h.video(false), Some((Ambient, Activate)));
        // Two accounts each with a note: the first to end does not give the session back.
        h.take(Voice);
        h.take(Voice);
        assert_eq!(h.release(Voice), Some((Playback, Activate)));
        assert_eq!(h.release(Voice), Some((Ambient, Release)));
    }
}
