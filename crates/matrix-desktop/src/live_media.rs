//! Cancellable media projection: one read at a time, images of the open room loaded on arrival.
use matrix_domain::{EventId, RoomScope};
use matrix_engine::media_format::describe;
use matrix_engine::{
    ViewRequests,
    media::{MediaCommand, MediaError, MediaEvent, MediaFormat, OpenedAudio, Preview, VideoFile},
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// A thumbnail that keeps failing transiently (timeout, network, 5xx) is read again until it shows or its cell leaves:
/// the wait starts at `RETRY_AFTER`, doubles each attempt and stops growing at `RETRY_MAX`.
pub const RETRY_AFTER: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct LiveMedia {
    views: ViewRequests,
    event: Option<EventId>,
    command: Option<MediaCommand>,
    loading: bool,
    error: Option<MediaError>,
    preview: Option<Preview>,
    /// Events already answered (picture or error); never asked again.
    settled: HashSet<EventId>,
    /// Events answered with a picture: asked again if the app drops it (`lost`).
    pictured: HashSet<EventId>,
    /// Events that ended in an error: their tile offers «Retry».
    broken: HashSet<EventId>,
    /// Events whose media the server says is gone (404, redacted): the grid drops their cell.
    gone: HashSet<EventId>,
    /// Transient failures: attempts so far and when the next read may start.
    retry: HashMap<EventId, (u8, Instant)>,
    /// Candidates that are videos: their bubble asks for the thumbnail only.
    videos: HashSet<EventId>,
    /// The large view's original: its own request lane, so it never disturbs the bubble reads.
    large_views: ViewRequests,
    large: Option<EventId>,
    large_command: Option<MediaCommand>,
    large_done: Option<(EventId, Result<Preview, MediaError>)>,
    /// The large lane holds a video, not a picture.
    large_video: bool,
    /// The original on the lane is for «Copy»: the clipboard generation of that tap.
    copy: Option<u64>,
    video_done: Option<(EventId, Result<VideoFile, MediaError>)>,
    /// The file the system player was opened on; deleted when replaced or when the app exits.
    playing: Option<VideoFile>,
    /// «Scarica»: one save at a time on its own lane, so it never disturbs the reads above.
    save_views: ViewRequests,
    saving: Option<EventId>,
    save_command: Option<MediaCommand>,
    save_done: Option<(EventId, Result<(), MediaError>)>,
    /// The in-app audio player: its own lane, so a video or a save never cancels the note.
    audio_views: ViewRequests,
    audio: Option<EventId>,
    audio_command: Option<MediaCommand>,
    audio_done: Option<(EventId, Result<OpenedAudio, MediaError>)>,
    /// The voice note being transcribed, as PCM in memory: its own lane that a room change does not cancel.
    #[cfg(feature = "stt-whisper")]
    speech_views: ViewRequests,
    #[cfg(feature = "stt-whisper")]
    speech: Option<EventId>,
    #[cfg(feature = "stt-whisper")]
    speech_command: Option<MediaCommand>,
    #[cfg(feature = "stt-whisper")]
    speech_done: Option<(EventId, Result<matrix_engine::transcribe::Pcm16k, matrix_engine::transcribe::SttError>)>,
    /// The in-app video player's bytes (memory only): its own lane, one video at a time.
    bytes_views: ViewRequests,
    bytes: Option<EventId>,
    bytes_command: Option<MediaCommand>,
    bytes_done: Option<(EventId, Result<std::sync::Arc<[u8]>, MediaError>)>,
    bytes_transfer: Option<(EventId, u64, Option<u64>)>,
    /// The auto download and the download button: one fetch into the engine's memory at a time, on its own lane.
    fetch_views: ViewRequests,
    fetching: Option<(EventId, bool)>,
    fetch_command: Option<MediaCommand>,
    /// Events whose original is in memory (until the engine drops it for room: then Open and Save fetch it again).
    fetched: HashSet<EventId>,
    /// Completed originals whose inline preview may need replacing.
    refresh: HashSet<EventId>,
    /// Videos with no server thumbnail: their first frame is asked again once the file is in memory.
    awaiting_file: HashSet<EventId>,
    /// Fetches that failed or were cancelled by the user: never started again by themselves.
    stopped: HashSet<EventId>,
    /// A fetch the user asked for failed (not cancelled): the app says so once.
    fetch_failed: bool,
    /// The download of a file (save or open) now running: `(file, bytes received, size the sender declared)`.
    transfer: Option<(EventId, u64, Option<u64>)>,
    /// The debug mode, set by the session: only then video bytes are read for their format.
    pub debug: bool,
    formats: HashMap<EventId, MediaFormat>,
}
impl LiveMedia {
    /// What the bytes of `event` are, when debug mode was on as they came.
    pub fn format(&self, event: &EventId) -> Option<&MediaFormat> {
        self.formats.get(event)
    }
    fn keep_format(&mut self, event: EventId, format: MediaFormat) {
        // A few short strings each: dropped all together if a session ever walks through this many.
        if self.formats.len() >= 512 { self.formats.clear(); }
        self.formats.insert(event, format);
    }
    pub fn clear(&mut self) {
        self.views.cancel();
        self.event = None;
        self.command = None;
        self.loading = false;
        self.error = None;
        self.preview = None;
        self.settled.clear();
        self.pictured.clear();
        self.broken.clear();
        self.gone.clear();
        self.retry.clear();
        self.videos.clear();
        self.refresh.clear();
        self.cancel_original();
        self.cancel_save();
        self.cancel_audio();
        self.cancel_video_bytes();
        self.stop_fetch(false);
    }
    /// The engine's route was replaced: what the old one took is never answered (unsent commands stay queued for the new one).
    /// The reads the app starts again by itself are dropped; the ones someone waits for fail, as on a closed route.
    pub fn rerouted(&mut self) {
        if self.loading && self.command.is_none() {
            self.views.cancel();
            self.loading = false;
        }
        if self.large_command.is_none() && let Some(event) = self.large.take() {
            if self.large_video { self.video_done = Some((event, Err(MediaError::Failed))); }
            else { self.large_done = Some((event, Err(MediaError::Failed))); }
        }
        if self.save_command.is_none() && let Some(event) = self.saving.take() {
            self.save_done = Some((event, Err(MediaError::Failed)));
        }
        if self.fetch_command.is_none() { self.stop_fetch(false); }
        if self.bytes_command.is_none() && self.bytes.is_some() { self.cancel_video_bytes(); }
        if self.audio_command.is_none() && let Some(event) = self.audio.take() {
            self.audio_done = Some((event, Err(MediaError::Failed)));
        }
        #[cfg(feature = "stt-whisper")]
        if self.speech_command.is_none() && let Some(event) = self.speech.take() {
            self.speech_done = Some((event, Err(matrix_engine::transcribe::SttError::Engine)));
        }
        self.transfer = None;
    }
    /// Fetch the original of `event` into memory (`max_bytes` at most). One at a time: a fetch the user asked for replaces
    /// the one the app started, and an automatic one waits for the lane and is never started again after it failed.
    pub fn request_fetch(&mut self, scope: RoomScope, event: EventId, max_bytes: usize, manual: bool) -> bool {
        if self.fetched.contains(&event) || (!manual && self.stopped.contains(&event)) {
            return false;
        }
        if self.fetching.as_ref().is_some_and(|(_, was_manual)| manual && !was_manual) {
            self.stop_fetch(false);
        }
        if self.fetching.is_some() {
            return false;
        }
        let Ok(tag) = self.fetch_views.start(scope) else {
            return false;
        };
        self.stopped.remove(&event);
        self.fetching = Some((event.clone(), manual));
        self.fetch_command = Some(MediaCommand::Prefetch { tag, event, max_bytes });
        true
    }
    /// Stop the running fetch; `declined` keeps it from starting again by itself (the user cancelled it).
    fn stop_fetch(&mut self, declined: bool) {
        if let Some((event, _)) = self.fetching.take() {
            if self.transfer.as_ref().map(|t| &t.0) == Some(&event) { self.transfer = None; }
            if declined { self.stopped.insert(event); }
        }
        self.fetch_views.cancel();
        self.fetch_command = None;
    }
    pub fn fetched(&self, event: &EventId) -> bool {
        self.fetched.contains(event)
    }
    pub fn needs_refresh(&self, event: &EventId) -> bool {
        self.refresh.contains(event)
    }
    /// The drawn picture of `event` is to be read again; it stays up until the new one arrives.
    pub fn refresh_later(&mut self, event: &EventId) {
        self.refresh.insert(event.clone());
    }
    pub fn refreshed(&mut self, event: &EventId) {
        self.refresh.remove(event);
    }
    /// A fetch that failed or was cancelled, and that only the user's button starts again.
    pub fn fetch_stopped(&self, event: &EventId) -> bool {
        self.stopped.contains(event)
    }
    pub fn fetching(&self, event: &EventId) -> bool {
        self.fetching.as_ref().is_some_and(|(e, _)| e == event)
    }
    pub fn fetched_ids(&self) -> HashSet<EventId> {
        self.fetched.clone()
    }
    pub fn stopped_ids(&self) -> HashSet<EventId> {
        self.stopped.clone()
    }
    /// How far the running save or open of a file has got.
    pub fn transfer(&self) -> Option<&(EventId, u64, Option<u64>)> {
        self.transfer.as_ref()
    }

    pub fn video_transfer(&self) -> Option<&(EventId, u64, Option<u64>)> {
        self.bytes_transfer.as_ref()
    }
    /// Stop the running download of a file, whichever lane it runs on.
    pub fn cancel_transfer(&mut self) {
        self.cancel_save();
        self.cancel_original();
        if self.fetching.as_ref().is_some_and(|(_, manual)| *manual) {
            self.stop_fetch(true);
        }
    }
    /// Download and decode the note of `event` for the in-app player, on its own lane.
    pub fn request_audio(&mut self, scope: RoomScope, event: EventId) {
        let Ok(tag) = self.audio_views.start(scope) else {
            return;
        };
        self.audio = Some(event.clone());
        self.audio_done = None;
        self.audio_command = Some(MediaCommand::OpenAudio { tag, event });
    }
    /// Fetch and decode the note of `event` for the transcriber (one at a time; a new request replaces the old).
    #[cfg(feature = "stt-whisper")]
    pub fn request_speech(&mut self, scope: RoomScope, event: EventId) {
        let Ok(tag) = self.speech_views.start(scope) else {
            self.speech_done = Some((event, Err(matrix_engine::transcribe::SttError::Engine)));
            return;
        };
        self.speech = Some(event.clone());
        self.speech_done = None;
        self.speech_command = Some(MediaCommand::SpeechAudio { tag, event });
    }
    /// Stop the fetch: its answer, if it comes, is dropped.
    #[cfg(feature = "stt-whisper")]
    pub fn cancel_speech(&mut self) {
        self.speech_views.cancel();
        (self.speech, self.speech_command, self.speech_done) = (None, None, None);
    }
    #[cfg(feature = "stt-whisper")]
    pub fn take_speech(&mut self) -> Option<(EventId, Result<matrix_engine::transcribe::Pcm16k, matrix_engine::transcribe::SttError>)> {
        self.speech_done.take()
    }
    /// Ask for the bytes of the video `event` for the in-app player; false while another video's bytes are on their way.
    pub fn request_video_bytes(&mut self, scope: RoomScope, event: EventId) -> bool {
        if self.bytes.is_some() {
            return false;
        }
        let Ok(tag) = self.bytes_views.start(scope) else {
            return false;
        };
        self.bytes = Some(event.clone());
        self.bytes_command = Some(MediaCommand::VideoBytes { tag, event });
        true
    }
    /// The video whose bytes are being read.
    pub fn video_bytes_pending(&self) -> Option<&EventId> {
        self.bytes.as_ref()
    }
    /// The bytes of a video asked with `request_video_bytes` (or the error), once.
    pub fn take_video_bytes(&mut self) -> Option<(EventId, Result<std::sync::Arc<[u8]>, MediaError>)> {
        self.bytes_done.take()
    }
    pub fn cancel_video_bytes(&mut self) {
        self.bytes_views.cancel();
        (self.bytes, self.bytes_command, self.bytes_done) = (None, None, None);
        self.bytes_transfer = None;
    }
    /// Stop a read that is still running: its answer, if it comes, is dropped.
    pub fn cancel_audio(&mut self) {
        self.audio_views.cancel();
        self.audio = None;
        self.audio_command = None;
        self.audio_done = None;
    }
    /// The finished decode (samples and waveform, or the error), once.
    pub fn take_audio(&mut self) -> Option<(EventId, Result<OpenedAudio, MediaError>)> {
        self.audio_done.take()
    }
    /// Save the original of `event` to `path`; false while another save runs.
    pub fn request_save(&mut self, scope: RoomScope, event: EventId, path: std::path::PathBuf) -> bool {
        if self.saving.is_some() {
            return false;
        }
        let Ok(tag) = self.save_views.start(scope) else {
            return false;
        };
        self.saving = Some(event.clone());
        self.save_command = Some(MediaCommand::Save { tag, event, path });
        true
    }
    /// Stop the running save; its answer, if it still comes, is dropped.
    pub fn cancel_save(&mut self) {
        if self.transfer.as_ref().map(|t| &t.0) == self.saving.as_ref() { self.transfer = None; }
        self.save_views.cancel();
        self.saving = None;
        if let Some(MediaCommand::Save { path, .. }) = self.save_command.take() {
            drop(matrix_engine::key_export::save_fd(&path)); // never reached the engine: close the document's descriptor
        }
        self.save_done = None;
    }
    /// The finished save (ok or error), once.
    pub fn take_saved(&mut self) -> Option<(EventId, Result<(), MediaError>)> {
        self.save_done.take()
    }
    /// True once after a download the user asked for with the button failed.
    pub fn take_fetch_failed(&mut self) -> bool {
        std::mem::take(&mut self.fetch_failed)
    }
    /// Ask for the full-resolution picture of `event`, replacing any earlier original request.
    pub fn request_original(&mut self, scope: RoomScope, event: EventId) {
        self.copy = None;
        let Ok(tag) = self.large_views.start(scope) else {
            matrix_domain::vtrace!("media request_original refused (generation exhausted) id={}", event.as_str());
            return;
        };
        matrix_domain::vtrace!("media request_original id={} replaces_unsent={}", event.as_str(), self.large_command.is_some());
        self.large = Some(event.clone());
        self.large_done = None;
        self.large_video = false;
        self.large_command = Some(MediaCommand::Download {
            tag,
            event,
            original: true,
            original_allowed: true,
        });
    }
    /// `request_original` for the clipboard; any later use of the lane forgets that it was a copy.
    pub fn request_copy(&mut self, scope: RoomScope, event: EventId, generation: u64) {
        self.cancel_original();
        self.request_original(scope, event);
        self.copy = Some(generation);
    }
    /// Read with the answer of `take_original`: the generation given to `request_copy`, once.
    pub fn take_copy(&mut self) -> Option<u64> {
        self.copy.take()
    }
    /// Ask for the original video of `event` as a private temp file, on the large view's lane.
    pub fn request_video(&mut self, scope: RoomScope, event: EventId) {
        self.copy = None;
        let Ok(tag) = self.large_views.start(scope) else {
            return;
        };
        self.large = Some(event.clone());
        self.large_done = None;
        self.video_done = None;
        self.large_video = true;
        self.large_command = Some(MediaCommand::OpenVideo { tag, event });
    }
    /// The finished video download (file or error), once.
    pub fn take_video(&mut self) -> Option<(EventId, Result<VideoFile, MediaError>)> {
        self.video_done.take()
    }
    pub fn hold_playing(&mut self, file: VideoFile) {
        self.playing = Some(file);
    }
    /// Drops the held file: its plaintext leaves the disk.
    pub fn release_playing(&mut self) {
        self.playing = None;
    }
    pub fn cancel_original(&mut self) {
        if self.transfer.as_ref().map(|t| &t.0) == self.large.as_ref() { self.transfer = None; }
        self.large_views.cancel();
        self.large = None;
        self.large_done = None;
        self.video_done = None;
        self.large_command = None;
        self.copy = None;
    }
    pub fn original_pending(&self) -> bool {
        self.large.is_some()
    }
    /// The original's command waits for the next frame to leave (the channel to the engine was full or the frame was already flushed).
    pub fn large_waiting(&self) -> bool {
        self.large_command.is_some()
    }
    /// The finished original (picture or error), once.
    pub fn take_original(&mut self) -> Option<(EventId, Result<Preview, MediaError>)> {
        self.large_done.take()
    }
    /// Ask for the first candidate not yet answered, unless a read is in flight.
    pub fn next_inline(
        &mut self,
        scope: RoomScope,
        candidates: impl IntoIterator<Item = EventId>,
    ) -> bool {
        if self.loading || self.command.is_some() {
            return false;
        }
        let now = Instant::now();
        let Some(event) = candidates.into_iter().find(|e| !self.settled.contains(e) && self.retry.get(e).is_none_or(|(_, at)| *at <= now)) else {
            return false;
        };
        self.request(scope, event);
        self.loading
    }
    pub fn authorize_inline_original(&mut self, allowed: bool) {
        if let Some(MediaCommand::Download { original_allowed, .. }) = &mut self.command {
            *original_allowed = allowed;
        }
    }
    /// Lets `next_inline` ask for `event` again (its decoded frames were dropped from memory).
    pub fn forget(&mut self, event: &EventId) {
        self.settled.remove(event);
    }
    /// A tile on screen has no picture: if one was delivered it was dropped since, so it is asked again. Errors stay.
    pub fn lost(&mut self, event: &EventId) {
        if self.pictured.remove(event) { self.settled.remove(event); }
    }
    /// The last read of `event` failed: for good, or until the next attempt starts.
    pub fn failed(&self) -> HashSet<EventId> {
        let reading = self.event.as_ref().filter(|_| self.loading);
        self.broken.iter().chain(self.retry.keys()).filter(|e| Some(*e) != reading).cloned().collect()
    }
    /// The user's «Retry»: asked again at once.
    pub fn try_again(&mut self, event: &EventId) {
        self.settled.remove(event);
        self.broken.remove(event);
        self.retry.remove(event);
    }
    pub fn event(&self) -> Option<&EventId> {
        self.event.as_ref()
    }
    /// The server says the media of `event` is gone for good.
    pub fn gone(&self, event: &str) -> bool {
        self.gone.iter().any(|e| e.as_str() == event)
    }
    /// How long until a failed thumbnail may be read again, if one waits.
    pub fn retry_in(&self) -> Option<Duration> {
        let now = Instant::now();
        self.retry.iter().filter(|(e, _)| !self.settled.contains(*e)).map(|(_, (_, at))| at.saturating_duration_since(now)).min()
    }
    pub fn mark_videos(&mut self, events: impl IntoIterator<Item = EventId>) {
        self.videos.extend(events);
    }
    pub fn request(&mut self, scope: RoomScope, event: EventId) {
        let Ok(tag) = self.views.start(scope) else {
            return;
        };
        self.event = Some(event.clone());
        self.command = Some(if self.videos.contains(&event) {
            MediaCommand::VideoThumbnail { tag, event }
        } else {
            MediaCommand::Download {
                tag,
                event,
                original: false,
                original_allowed: false,
            }
        });
        self.loading = true;
        self.error = None;
        self.preview = None;
    }
    pub fn loading(&self) -> bool {
        self.loading
    }
    pub fn error(&self) -> Option<MediaError> {
        self.error
    }
    pub fn take_preview(&mut self) -> Option<Preview> {
        self.preview.take()
    }
    pub fn flush(&mut self, sender: &mut matrix_engine::Sender<MediaCommand>) {
        if let Some(command) = self.large_command.take() {
            match sender.try_send(command) {
                Ok(()) => matrix_domain::vtrace!("media large command sent to the engine"),
                Err(
                    matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c),
                ) => self.large_command = Some(c),
                Err(matrix_engine::TrySendError::Closed(command)) => {
                    // A video that never reached the engine failed to play: it belongs to the
                    // bubble's play lane, not to the large view's picture lane.
                    match (command, self.large.take()) {
                        (MediaCommand::OpenVideo { .. }, Some(event)) => {
                            self.video_done = Some((event, Err(MediaError::Failed)));
                        }
                        (_, Some(event)) => {
                            self.large_done = Some((event, Err(MediaError::Failed)));
                        }
                        (_, None) => {}
                    }
                }
            }
        }
        if let Some(command) = self.save_command.take() {
            match sender.try_send(command) {
                Ok(()) => (),
                Err(
                    matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c),
                ) => self.save_command = Some(c),
                Err(matrix_engine::TrySendError::Closed(_)) => {
                    self.save_done = self.saving.take().map(|e| (e, Err(MediaError::Failed)));
                }
            }
        }
        if let Some(command) = self.fetch_command.take() {
            match sender.try_send(command) {
                Ok(()) => (),
                Err(
                    matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c),
                ) => self.fetch_command = Some(c),
                Err(matrix_engine::TrySendError::Closed(_)) => self.stop_fetch(true),
            }
        }
        if let Some(command) = self.bytes_command.take() {
            match sender.try_send(command) {
                Ok(()) => (),
                Err(
                    matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c),
                ) => self.bytes_command = Some(c),
                Err(matrix_engine::TrySendError::Closed(_)) => {
                    self.bytes_done = self.bytes.take().map(|e| (e, Err(MediaError::Failed)));
                }
            }
        }
        #[cfg(feature = "stt-whisper")]
        if let Some(command) = self.speech_command.take() {
            match sender.try_send(command) {
                Ok(()) => (),
                Err(matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c)) => self.speech_command = Some(c),
                Err(matrix_engine::TrySendError::Closed(_)) => {
                    self.speech_done = self.speech.take().map(|e| (e, Err(matrix_engine::transcribe::SttError::Engine)));
                }
            }
        }
        if let Some(command) = self.audio_command.take() {
            match sender.try_send(command) {
                Ok(()) => (),
                Err(
                    matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c),
                ) => self.audio_command = Some(c),
                Err(matrix_engine::TrySendError::Closed(_)) => {
                    self.audio_done = self.audio.take().map(|e| (e, Err(MediaError::Failed)));
                }
            }
        }
        if let Some(command) = self.command.take() {
            match sender.try_send(command) {
                Ok(()) => (),
                Err(
                    matrix_engine::TrySendError::Full(c) | matrix_engine::TrySendError::Busy(c),
                ) => self.command = Some(c),
                Err(matrix_engine::TrySendError::Closed(_)) => {
                    self.error = Some(MediaError::Failed);
                    self.loading = false;
                    self.settled.extend(self.event.clone());
                    self.broken.extend(self.event.clone());
                }
            }
        }
    }
    pub fn apply(&mut self, result: MediaEvent) -> bool {
        let (tag, event, result) = match result {
            MediaEvent::Downloaded { tag, event, result } => (tag, event, result),
            MediaEvent::VideoDownloaded { tag, event, result } => {
                if self.large.as_ref() != Some(&event) || !self.large_views.accepts(&tag) {
                    return false;
                }
                self.large = None;
                self.transfer = None;
                if self.debug && let Ok(file) = &result && let Ok(opened) = std::fs::File::open(file.path()) {
                    self.keep_format(event.clone(), describe(std::io::BufReader::new(opened)));
                }
                self.video_done = Some((event, result));
                return true;
            }
            MediaEvent::Format { event, format } => {
                if !self.debug { return false; }
                self.keep_format(event, format);
                return true;
            }
            MediaEvent::Saved { tag, event, result } => {
                if self.saving.as_ref() != Some(&event) || !self.save_views.accepts(&tag) {
                    return false;
                }
                self.saving = None;
                self.transfer = None;
                self.save_done = Some((event, result));
                return true;
            }
            MediaEvent::Prefetched { tag, event, result } => {
                if !self.fetching(&event) || !self.fetch_views.accepts(&tag) {
                    return false;
                }
                let manual = self.fetching.take().is_some_and(|(_, manual)| manual);
                if self.transfer.as_ref().map(|t| &t.0) == Some(&event) { self.transfer = None; }
                match result {
                    Ok(()) => {
                        self.awaiting_file.remove(&event);
                        self.settled.remove(&event);
                        self.refresh.insert(event.clone());
                        self.fetched.insert(event);
                    }
                    Err(e) => {
                        self.fetch_failed |= manual && !matches!(e, MediaError::Cancelled);
                        self.stopped.insert(event);
                    }
                }
                return true;
            }
            MediaEvent::Progress { tag, event, received, total } => {
                if self.bytes.as_ref() == Some(&event) && self.bytes_views.accepts(&tag) {
                    self.bytes_transfer = Some((event, received, total));
                    return true;
                }
                // Only a fetch the user asked for shows its progress: the ones the app starts run quietly.
                let fetch = self.fetching.as_ref().is_some_and(|(e, manual)| *manual && *e == event) && self.fetch_views.accepts(&tag);
                let ours = fetch || (self.saving.as_ref() == Some(&event) && self.save_views.accepts(&tag)) || (self.large.as_ref() == Some(&event) && self.large_views.accepts(&tag));
                if ours {
                    self.transfer = Some((event, received, total));
                }
                return ours;
            }
            MediaEvent::VideoBytes { tag, event, result } => {
                if self.bytes.as_ref() != Some(&event) || !self.bytes_views.accepts(&tag) {
                    return false;
                }
                self.bytes = None;
                self.bytes_transfer = None;
                if self.debug && let Ok(bytes) = &result {
                    self.keep_format(event.clone(), describe(std::io::Cursor::new(bytes)));
                }
                self.bytes_done = Some((event, result));
                return true;
            }
            MediaEvent::AudioOpened { tag, event, result } => {
                if self.audio.as_ref() != Some(&event) || !self.audio_views.accepts(&tag) {
                    return false;
                }
                self.audio = None;
                self.audio_done = Some((event, result));
                return true;
            }
            #[cfg(feature = "stt-whisper")]
            MediaEvent::SpeechAudio { tag, event, result } => {
                if self.speech.as_ref() != Some(&event) || !self.speech_views.accepts(&tag) {
                    return false;
                }
                self.speech = None;
                self.speech_done = Some((event, result));
                return true;
            }
            _ => return false,
        };
        if self.large.as_ref() == Some(&event) && self.large_views.accepts(&tag) {
            matrix_domain::vtrace!("media original result id={} ok={} err={:?}", event.as_str(), result.is_ok(), result.as_ref().err());
            self.large = None;
            if self.transfer.as_ref().is_some_and(|t| t.0 == event) { self.transfer = None; }
            self.large_done = Some((event, result.map(|download| download.preview)));
            return true;
        }
        if self.large.is_some() || !self.loading { matrix_domain::vtrace!("media result not ours id={} large={:?} accepts={}", event.as_str(), self.large.as_ref().map(|e| e.as_str().to_owned()), self.large_views.accepts(&tag)); }
        if !self.loading || !self.views.accepts(&tag) || self.event.as_ref() != Some(&event) {
            return false;
        }
        self.loading = false;
        match &result {
            Err(MediaError::NotFound) => { self.gone.insert(event.clone()); }
            Err(MediaError::Failed | MediaError::Deadline) => {
                let tries = self.retry.get(&event).map_or(0, |(n, _)| *n) + 1;
                let wait = RETRY_AFTER.saturating_mul(1 << (tries - 1).min(5)).min(RETRY_MAX);
                self.retry.insert(event.clone(), (tries, Instant::now() + wait));
                self.error = result.err();
                return true;
            }
            _ => {}
        }
        if self.videos.contains(&event) && matches!(result, Err(MediaError::UnsupportedType)) {
            self.awaiting_file.insert(event.clone());
        }
        if matches!(&result, Ok(download) if download.variant == matrix_engine::media::MediaVariant::Original) {
            self.fetched.insert(event.clone());
        }
        self.settled.insert(event.clone());
        match result {
            Ok(download) => {
                self.retry.remove(&event);
                self.broken.remove(&event);
                self.pictured.insert(event);
                self.preview = Some(download.preview);
            }
            Err(error) => {
                // These answers cannot change by asking again (nothing readable, gone, too large; a video without a poster): no «Retry».
                if !matches!(error, MediaError::NotFound | MediaError::InvalidImage | MediaError::UnsupportedType | MediaError::TooLarge) {
                    self.broken.insert(event);
                }
                self.error = Some(error);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId};

    fn video_request() -> (LiveMedia, matrix_engine::RequestTag, EventId) {
        let mut media = LiveMedia::default();
        let event = EventId::new("$clip:fixture.invalid");
        let scope = RoomScope {
            account_id: AccountId::new(1),
            room_id: RoomId::new("!r:fixture.invalid"),
        };
        media.request_video(scope, event.clone());
        let Some(MediaCommand::OpenVideo { tag, .. }) = media.large_command.take() else {
            panic!("a video request asks the engine to open the video");
        };
        (media, tag, event)
    }

    /// The grid's thumbnail lane: ask for the next of `ids`, answer it with `result`; the event that was asked, if any.
    fn answer(media: &mut LiveMedia, ids: &[EventId], result: Result<(), MediaError>) -> Option<EventId> {
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        if !media.next_inline(scope, ids.iter().cloned()) {
            return None;
        }
        let Some(MediaCommand::Download { tag, event, original: false, .. }) = media.command.take() else {
            panic!("a thumbnail read asks for the bubble's picture");
        };
        let preview = || Preview { width: 1, height: 1, rgba: vec![0; 4], anim: None };
        let result = result.map(|()| matrix_engine::media::DownloadedPng { variant: matrix_engine::media::MediaVariant::Thumbnail, bytes: Vec::new(), preview: preview() });
        assert!(media.apply(MediaEvent::Downloaded { tag, event: event.clone(), result }));
        Some(event)
    }

    #[test]
    fn a_thumbnail_that_is_gone_is_never_asked_again_and_marks_its_cell_gone() {
        let mut media = LiveMedia::default();
        let ids = [EventId::new("$gone"), EventId::new("$ok")];
        assert_eq!(answer(&mut media, &ids, Err(MediaError::NotFound)), Some(ids[0].clone()));
        assert!(media.gone("$gone") && !media.gone("$ok"));
        assert_eq!(answer(&mut media, &ids, Ok(())), Some(ids[1].clone()), "the next cell is read at once");
        assert_eq!(answer(&mut media, &ids, Ok(())), None);
        assert!(media.retry_in().is_none());
        media.clear();
        assert!(!media.gone("$gone"), "another room starts clean");
    }

    #[test]
    fn a_failed_thumbnail_is_reported_and_retry_asks_for_it_at_once() {
        let (mut media, id) = (LiveMedia::default(), EventId::new("$broken:fixture.invalid"));
        let asked = answer(&mut media, std::slice::from_ref(&id), Err(MediaError::InvalidScope));
        assert_eq!(asked, Some(id.clone()));
        media.lost(&id);
        assert!(media.failed().contains(&id) && answer(&mut media, std::slice::from_ref(&id), Err(MediaError::Failed)).is_none(), "an error is not a dropped picture");
        media.try_again(&id);
        assert!(media.failed().is_empty());
        assert_eq!(answer(&mut media, std::slice::from_ref(&id), Err(MediaError::Failed)), Some(id));
    }

    #[test]
    fn an_answer_that_asking_again_cannot_change_offers_no_retry() {
        for error in [MediaError::InvalidImage, MediaError::UnsupportedType, MediaError::TooLarge] {
            let (mut media, id) = (LiveMedia::default(), EventId::new("$none:fixture.invalid"));
            assert_eq!(answer(&mut media, std::slice::from_ref(&id), Err(error)), Some(id.clone()));
            assert!(media.failed().is_empty(), "{error:?}");
        }
    }

    #[test]
    fn a_new_route_fails_what_was_waited_for_and_keeps_what_was_not_sent() {
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        let (mut media, id) = (LiveMedia::default(), EventId::new("$a:fixture.invalid"));
        let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(8).unwrap());
        media.request_original(scope.clone(), id.clone());
        media.request_audio(scope.clone(), id.clone());
        media.request_fetch(scope.clone(), id.clone(), 10, false);
        assert!(media.request_video_bytes(scope.clone(), id.clone()));
        media.flush(&mut tx);
        assert!(media.request_save(scope.clone(), id.clone(), "unsent".into()));
        media.rerouted();
        assert_eq!(media.take_original().map(|(e, r)| (e, r.err())), Some((id.clone(), Some(MediaError::Failed))));
        assert_eq!(media.take_audio().map(|(e, r)| (e, r.err())), Some((id.clone(), Some(MediaError::Failed))));
        assert!(!media.fetching(&id) && media.request_video_bytes(scope.clone(), id.clone()), "started again by the app");
        assert!(media.take_saved().is_none(), "the unsent save goes to the new route");
        while rx.try_recv().is_ok() {}
        media.flush(&mut tx);
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|c| matches!(c, MediaCommand::Save { .. })));
        media.request_video(scope, id.clone());
        media.flush(&mut tx);
        media.rerouted();
        assert_eq!(media.take_video().map(|(e, r)| (e, r.err())), Some((id, Some(MediaError::Failed))));
    }

    #[test]
    fn a_thumbnail_that_keeps_timing_out_is_read_again_with_a_growing_wait_and_never_settles() {
        let mut media = LiveMedia::default();
        let ids = [EventId::new("$slow"), EventId::new("$ok")];
        let mut waits = Vec::new();
        for attempt in 0..8 {
            let error = if attempt % 2 == 0 { MediaError::Deadline } else { MediaError::Failed };
            assert_eq!(answer(&mut media, &ids, Err(error)), Some(ids[0].clone()), "attempt {attempt}");
            assert!(!media.gone("$slow"), "a transient error never drops the cell");
            waits.push(media.retry_in().unwrap().as_secs_f32().round() as u64);
            // While it waits, the other cells go ahead; then the time comes and it is read again.
            if attempt == 0 {
                assert_eq!(answer(&mut media, &ids, Ok(())), Some(ids[1].clone()));
            }
            assert_eq!(answer(&mut media, &ids, Ok(())), None, "not before its time");
            media.retry.get_mut(&ids[0]).unwrap().1 = Instant::now();
        }
        assert_eq!(waits, [5, 10, 20, 40, 60, 60, 60, 60]);
        assert_eq!(answer(&mut media, &ids, Ok(())), Some(ids[0].clone()), "still asked after eight failures");
        assert!(media.take_preview().is_some());
    }

    #[test]
    fn a_thumbnail_that_can_never_decode_is_not_asked_again() {
        for error in [MediaError::UnsupportedType, MediaError::InvalidImage] {
            let mut media = LiveMedia::default();
            let ids = [EventId::new("$heic")];
            assert_eq!(answer(&mut media, &ids, Err(error)), Some(ids[0].clone()));
            assert!(media.retry_in().is_none());
            assert_eq!(answer(&mut media, &ids, Ok(())), None, "{error:?}: settled");
        }
    }

    #[test]
    fn a_video_with_no_server_thumbnail_asks_for_its_first_frame_once_the_file_is_fetched() {
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        let ids = [EventId::new("$clip")];
        let mut media = LiveMedia::default();
        media.mark_videos(ids.clone());
        let mut ask = |media: &mut LiveMedia, result: Result<(), MediaError>| {
            if !media.next_inline(scope.clone(), ids.clone()) { return false; }
            let Some(MediaCommand::VideoThumbnail { tag, event }) = media.command.take() else { panic!("a video asks for its thumbnail") };
            let preview = Preview { width: 1, height: 1, rgba: vec![0; 4], anim: None };
            let result = result.map(|()| matrix_engine::media::DownloadedPng { variant: matrix_engine::media::MediaVariant::Thumbnail, bytes: Vec::new(), preview });
            assert!(media.apply(MediaEvent::Downloaded { tag, event, result }));
            true
        };
        assert!(ask(&mut media, Err(MediaError::UnsupportedType)), "no thumbnail and no file yet");
        assert!(!ask(&mut media, Ok(())), "settled until the file is there");
        let (tag, _) = started(&mut media, "$clip", false).unwrap();
        assert!(media.apply(MediaEvent::Prefetched { tag, event: ids[0].clone(), result: Ok(()) }));
        assert!(ask(&mut media, Ok(())), "the file is in memory: the first frame is asked");
        assert!(media.take_preview().is_some());
        assert!(!ask(&mut media, Ok(())), "and then it is settled");
    }

    #[test]
    fn a_thumbnail_that_failed_once_shows_when_the_retry_succeeds() {
        let mut media = LiveMedia::default();
        let ids = [EventId::new("$a")];
        answer(&mut media, &ids, Err(MediaError::Failed));
        media.retry.get_mut(&ids[0]).unwrap().1 = Instant::now();
        assert_eq!(answer(&mut media, &ids, Ok(())), Some(ids[0].clone()));
        assert!(media.take_preview().is_some());
        assert!(media.retry_in().is_none());
    }

    #[test]
    fn a_finished_video_download_is_taken_once_and_an_error_is_kept() {
        let (mut media, tag, event) = video_request();
        assert!(media.original_pending());
        assert!(media.apply(MediaEvent::VideoDownloaded {
            tag,
            event: event.clone(),
            result: Err(MediaError::TooLarge),
        }));
        assert!(!media.original_pending());
        assert!(matches!(
            media.take_video(),
            Some((e, Err(MediaError::TooLarge))) if e == event
        ));
        assert!(media.take_video().is_none());
    }

    #[test]
    fn a_copy_given_up_does_not_take_the_next_original_of_the_same_picture() {
        let mut media = LiveMedia::default();
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        let event = EventId::new("$pic:fixture.invalid");
        media.request_copy(scope.clone(), event.clone(), 3);
        assert_eq!(media.take_copy(), Some(3));
        for other in [LiveMedia::request_original, LiveMedia::request_video] {
            media.request_copy(scope.clone(), event.clone(), 3);
            other(&mut media, scope.clone(), event.clone());
            assert_eq!(media.take_copy(), None);
        }
        media.request_copy(scope, event, 3);
        media.cancel_original();
        assert_eq!(media.take_copy(), None);
    }

    #[test]
    fn closing_the_view_drops_a_download_that_is_still_running() {
        let (mut media, tag, event) = video_request();
        media.cancel_original();
        assert!(!media.original_pending());
        assert!(!media.apply(MediaEvent::VideoDownloaded {
            tag,
            event,
            result: Err(MediaError::Cancelled),
        }));
        assert!(media.take_video().is_none());
    }

    #[test]
    fn a_closed_channel_reports_a_video_that_never_started_on_its_own_lane() {
        let (mut media, tag, event) = video_request();
        // The helper hands over the tag; the command goes back on the lane it belongs to.
        media.large_command = Some(MediaCommand::OpenVideo {
            tag,
            event: event.clone(),
        });
        let (mut sender, receiver) =
            matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
        drop(receiver);
        media.flush(&mut sender);
        assert!(matches!(
            media.take_video(),
            Some((e, Err(MediaError::Failed))) if e == event
        ));
        assert!(media.take_original().is_none());
    }

    #[test]
    fn the_format_of_an_original_and_of_video_bytes_is_kept_only_in_debug_mode() {
        for debug in [false, true] {
            let (mut media, picture) = (LiveMedia { debug, ..Default::default() }, EventId::new("$p"));
            let jpeg = MediaFormat { mime: Some("image/jpeg"), ..Default::default() };
            media.apply(MediaEvent::Format { event: picture.clone(), format: jpeg.clone() });
            assert_eq!(media.format(&picture), debug.then_some(&jpeg));
            let video = EventId::new("$v");
            let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
            assert!(media.request_video_bytes(scope, video.clone()));
            let Some(MediaCommand::VideoBytes { tag, .. }) = media.bytes_command.take() else { panic!("asks the engine for the bytes") };
            let bytes: std::sync::Arc<[u8]> = include_bytes!("../../matrix-engine/tests/fixtures/quad.mp4").as_slice().into();
            assert!(media.apply(MediaEvent::VideoBytes { tag, event: video.clone(), result: Ok(bytes) }));
            assert_eq!(media.format(&video).and_then(|f| f.video.as_deref()), debug.then_some("H.264"));
        }
    }

    fn save_request(media: &mut LiveMedia) -> (matrix_engine::RequestTag, EventId) {
        let event = EventId::new("$file:fixture.invalid");
        let scope = RoomScope {
            account_id: AccountId::new(1),
            room_id: RoomId::new("!r:fixture.invalid"),
        };
        assert!(media.request_save(scope, event.clone(), "/tmp/x".into()));
        let Some(MediaCommand::Save { tag, path, .. }) = media.save_command.take() else {
            panic!("a save asks the engine to save");
        };
        assert_eq!(path, std::path::Path::new("/tmp/x"));
        (tag, event)
    }

    #[test]
    fn a_save_runs_alone_and_its_answer_is_taken_once() {
        let mut media = LiveMedia::default();
        let (tag, event) = save_request(&mut media);
        let scope = tag.scope().clone();
        assert!(!media.request_save(scope, EventId::new("$other"), "/tmp/y".into()), "one at a time");
        assert!(media.apply(MediaEvent::Saved { tag, event: event.clone(), result: Err(MediaError::TooLarge) }));
        assert!(matches!(media.take_saved(), Some((e, Err(MediaError::TooLarge))) if e == event));
        assert!(media.take_saved().is_none());
    }

    #[test]
    fn a_cancelled_save_drops_its_late_answer_and_frees_the_lane() {
        let mut media = LiveMedia::default();
        let (tag, event) = save_request(&mut media);
        let scope = tag.scope().clone();
        media.cancel_save();
        assert!(!media.apply(MediaEvent::Saved { tag, event, result: Ok(()) }));
        assert!(media.take_saved().is_none());
        assert!(media.request_save(scope, EventId::new("$again"), "/tmp/z".into()));
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn the_speech_lane_asks_once_answers_once_and_drops_a_cancelled_answer() {
        use matrix_engine::transcribe::{Pcm16k, SttError};
        let mut media = LiveMedia::default();
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        let event = EventId::new("$note:fixture.invalid");
        media.request_speech(scope.clone(), event.clone());
        let Some(MediaCommand::SpeechAudio { tag, .. }) = media.speech_command.take() else { panic!("the lane asks the engine for the audio") };
        let pcm = || Pcm16k(zeroize::Zeroizing::new(vec![0.1; 4]));
        assert!(!media.apply(MediaEvent::SpeechAudio { tag: tag.clone(), event: EventId::new("$other"), result: Ok(pcm()) }), "another note's answer is not ours");
        assert!(media.apply(MediaEvent::SpeechAudio { tag, event: event.clone(), result: Ok(pcm()) }));
        assert!(matches!(media.take_speech(), Some((e, Ok(_))) if e == event));
        assert!(media.take_speech().is_none());
        media.request_speech(scope.clone(), event.clone());
        let Some(MediaCommand::SpeechAudio { tag, .. }) = media.speech_command.take() else { panic!("asked again") };
        media.cancel_speech();
        assert!(!media.apply(MediaEvent::SpeechAudio { tag, event: event.clone(), result: Err(SttError::Engine) }));
        assert!(media.take_speech().is_none());
        // A room change leaves a running transcription alone; a closed channel fails it on its own lane.
        media.request_speech(scope, event.clone());
        media.clear();
        assert!(media.speech_command.is_some());
        let (mut sender, receiver) = matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
        drop(receiver);
        media.flush(&mut sender);
        assert!(matches!(media.take_speech(), Some((e, Err(SttError::Engine))) if e == event));
    }

    fn audio_request() -> (LiveMedia, matrix_engine::RequestTag, EventId) {
        let mut media = LiveMedia::default();
        let event = EventId::new("$note:fixture.invalid");
        let scope = RoomScope {
            account_id: AccountId::new(1),
            room_id: RoomId::new("!r:fixture.invalid"),
        };
        media.request_audio(scope, event.clone());
        let Some(MediaCommand::OpenAudio { tag, .. }) = media.audio_command.take() else {
            panic!("an audio request asks the engine to open and decode the note");
        };
        (media, tag, event)
    }

    #[test]
    fn a_finished_note_keeps_its_samples_and_a_cancelled_one_drops_them() {
        let (mut media, tag, event) = audio_request();
        assert!(media.apply(MediaEvent::AudioOpened {
            tag,
            event: event.clone(),
            result: Ok(OpenedAudio {
                samples: vec![0.0; 8],
                sample_rate: 48_000,
                waveform: vec![0.5; 4],
            }),
        }));
        assert!(media
            .take_audio()
            .is_some_and(|(e, result)| e == event && result.is_ok()));
        assert!(media.take_audio().is_none());

        let (mut media, tag, event) = audio_request();
        media.cancel_audio();
        assert!(!media.apply(MediaEvent::AudioOpened {
            tag,
            event,
            result: Err(MediaError::Cancelled),
        }));
        assert!(media.take_audio().is_none());
    }

    #[test]
    fn video_bytes_progress_is_shown_until_completion() {
        let mut media = LiveMedia::default();
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        let event = EventId::new("$video:fixture.invalid");
        assert!(media.request_video_bytes(scope, event.clone()));
        let Some(MediaCommand::VideoBytes { tag, .. }) = media.bytes_command.take() else { panic!("missing request") };
        assert!(media.apply(MediaEvent::Progress { tag: tag.clone(), event: event.clone(), received: 10, total: Some(20) }));
        assert_eq!(media.video_transfer(), Some(&(event.clone(), 10, Some(20))));
        assert!(media.apply(MediaEvent::VideoBytes { tag, event, result: Ok(vec![1u8].into()) }));
        assert!(media.video_transfer().is_none());
    }

    #[test]
    fn the_bytes_of_a_video_come_once_and_one_video_at_a_time() {
        let mut media = LiveMedia::default();
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        let (a, b) = (EventId::new("$a:fixture.invalid"), EventId::new("$b:fixture.invalid"));
        assert!(media.request_video_bytes(scope.clone(), a.clone()));
        assert!(!media.request_video_bytes(scope.clone(), b.clone()), "one at a time");
        let Some(MediaCommand::VideoBytes { tag, .. }) = media.bytes_command.take() else { panic!("asks the engine for the bytes") };
        // Another event's answer, or one of a cancelled lane, is not ours.
        assert!(!media.apply(MediaEvent::VideoBytes { tag: tag.clone(), event: b.clone(), result: Ok(vec![1u8].into()) }));
        assert!(media.apply(MediaEvent::VideoBytes { tag, event: a.clone(), result: Ok(vec![1u8, 2].into()) }));
        assert!(media.take_video_bytes().is_some_and(|(e, r)| e == a && r.is_ok_and(|bytes| bytes.len() == 2)));
        assert!(media.take_video_bytes().is_none());
        assert!(media.request_video_bytes(scope, b), "the lane is free again");
    }

    #[test]
    fn a_closed_channel_reports_a_note_that_never_loaded() {
        let (mut media, tag, event) = audio_request();
        media.audio_command = Some(MediaCommand::OpenAudio {
            tag,
            event: event.clone(),
        });
        let (mut sender, receiver) =
            matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
        drop(receiver);
        media.flush(&mut sender);
        assert!(matches!(
            media.take_audio(),
            Some((e, Err(MediaError::Failed))) if e == event
        ));
    }

    fn fetch_scope() -> RoomScope {
        RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") }
    }

    fn started(media: &mut LiveMedia, event: &str, manual: bool) -> Option<(matrix_engine::RequestTag, usize)> {
        if !media.request_fetch(fetch_scope(), EventId::new(event), 1000, manual) {
            return None;
        }
        let Some(MediaCommand::Prefetch { tag, max_bytes, event: asked }) = media.fetch_command.take() else {
            panic!("a fetch asks the engine to prefetch");
        };
        assert_eq!(asked.as_str(), event);
        Some((tag, max_bytes))
    }

    #[test]
    fn a_fetch_runs_alone_and_a_finished_one_is_remembered_and_not_asked_again() {
        let mut media = LiveMedia::default();
        let (tag, max) = started(&mut media, "$a", false).unwrap();
        assert_eq!(max, 1000);
        assert!(started(&mut media, "$b", false).is_none(), "one at a time");
        assert!(media.apply(MediaEvent::Prefetched { tag, event: EventId::new("$a"), result: Ok(()) }));
        assert!(media.fetched(&EventId::new("$a")) && !media.fetching(&EventId::new("$a")));
        assert!(started(&mut media, "$a", true).is_none(), "already in memory");
        assert!(started(&mut media, "$b", false).is_some(), "the lane is free again");
    }

    #[test]
    fn inline_original_is_not_queued_for_download_again() {
        let mut media = LiveMedia::default();
        let event = EventId::new("$original");
        media.request(fetch_scope(), event.clone());
        let Some(MediaCommand::Download { tag, .. }) = media.command.take() else { panic!("expected inline download") };
        let preview = Preview { width: 1, height: 1, rgba: vec![0; 4], anim: None };
        let downloaded = matrix_engine::media::DownloadedPng { variant: matrix_engine::media::MediaVariant::Original, bytes: vec![1], preview };
        assert!(media.apply(MediaEvent::Downloaded { tag, event: event.clone(), result: Ok(downloaded) }));
        assert!(!media.request_fetch(fetch_scope(), event, 1024, false));
    }

    #[test]
    fn finished_prefetch_allows_an_already_shown_preview_to_be_read_again() {
        let mut media = LiveMedia::default();
        let event = EventId::new("$photo");
        media.settled.insert(event.clone());
        let (tag, _) = started(&mut media, "$photo", false).unwrap();
        assert!(media.apply(MediaEvent::Prefetched { tag, event: event.clone(), result: Ok(()) }));
        assert!(media.next_inline(fetch_scope(), [event]));
    }

    #[test]
    fn a_failed_fetch_is_not_retried_by_itself_but_the_button_asks_again() {
        let mut media = LiveMedia::default();
        let (tag, _) = started(&mut media, "$a", false).unwrap();
        assert!(media.apply(MediaEvent::Prefetched { tag, event: EventId::new("$a"), result: Err(MediaError::TooLarge) }));
        assert!(media.fetch_stopped(&EventId::new("$a")) && !media.fetched(&EventId::new("$a")));
        assert!(!media.take_fetch_failed(), "an automatic fetch fails quietly");
        assert!(started(&mut media, "$a", false).is_none());
        let (tag, _) = started(&mut media, "$a", true).expect("the user's button starts it again");
        assert!(media.apply(MediaEvent::Prefetched { tag, event: EventId::new("$a"), result: Err(MediaError::Failed) }));
        assert!(media.take_fetch_failed() && !media.take_fetch_failed(), "the user's failed download is told once");
        let (tag, _) = started(&mut media, "$a", true).unwrap();
        assert!(media.apply(MediaEvent::Prefetched { tag, event: EventId::new("$a"), result: Err(MediaError::Cancelled) }));
        assert!(!media.take_fetch_failed(), "a cancelled one is not a failure");
        started(&mut media, "$a", true).unwrap();
        assert!(!media.fetch_stopped(&EventId::new("$a")));
    }

    #[test]
    fn a_fetch_the_user_asks_for_replaces_the_one_the_app_started_and_only_it_shows_progress() {
        let mut media = LiveMedia::default();
        let (quiet, _) = started(&mut media, "$auto", false).unwrap();
        let progress = |tag: &matrix_engine::RequestTag, event: &str| MediaEvent::Progress { tag: tag.clone(), event: EventId::new(event), received: 5, total: Some(10) };
        assert!(!media.apply(progress(&quiet, "$auto")) && media.transfer().is_none(), "the app's own fetches run quietly");
        let (shown, _) = started(&mut media, "$mine", true).unwrap();
        assert!(quiet.is_cancelled() && !media.fetching(&EventId::new("$auto")));
        assert!(!media.fetch_stopped(&EventId::new("$auto")), "it may start again later");
        assert!(media.apply(progress(&shown, "$mine")));
        assert_eq!(media.transfer().map(|t| (t.0.as_str(), t.1, t.2)), Some(("$mine", 5, Some(10))));
        // A late answer of the replaced one is dropped.
        assert!(!media.apply(MediaEvent::Prefetched { tag: quiet, event: EventId::new("$auto"), result: Ok(()) }));
        // Cancel: the transfer goes, and it does not start again by itself.
        media.cancel_transfer();
        assert!(shown.is_cancelled() && media.transfer().is_none() && media.fetch_stopped(&EventId::new("$mine")));
        assert!(!media.apply(MediaEvent::Prefetched { tag: shown, event: EventId::new("$mine"), result: Ok(()) }));
        assert!(!media.fetched(&EventId::new("$mine")));
    }

    #[test]
    fn a_large_picture_shows_how_far_it_is_and_forgets_it_when_it_ends() {
        let mut media = LiveMedia::default();
        let id = EventId::new("$photo");
        media.request_original(RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") }, id.clone());
        let Some(MediaCommand::Download { tag, .. }) = media.large_command.take() else { panic!("asks for the original") };
        assert!(media.apply(MediaEvent::Progress { tag: tag.clone(), event: id.clone(), received: 5, total: Some(10) }));
        assert_eq!(media.transfer(), Some(&(id.clone(), 5, Some(10))));
        assert!(media.apply(MediaEvent::Downloaded { tag, event: id, result: Err(MediaError::Failed) }));
        assert!(media.transfer().is_none(), "no progress left after the answer");
    }

    #[test]
    fn cancelling_a_download_of_another_file_leaves_the_quiet_fetch_alone() {
        let mut media = LiveMedia::default();
        let (tag, _) = started(&mut media, "$auto", false).unwrap();
        media.cancel_transfer();
        assert!(!tag.is_cancelled() && media.fetching(&EventId::new("$auto")) && !media.fetch_stopped(&EventId::new("$auto")));
    }

    #[test]
    fn a_closed_channel_stops_the_fetch_and_leaving_the_room_cancels_it() {
        let mut media = LiveMedia::default();
        let (tag, _) = started(&mut media, "$a", false).unwrap();
        media.fetch_command = Some(MediaCommand::Prefetch { tag, event: EventId::new("$a"), max_bytes: 1 });
        let (mut sender, receiver) = matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
        drop(receiver);
        media.flush(&mut sender);
        assert!(!media.fetching(&EventId::new("$a")) && media.fetch_stopped(&EventId::new("$a")));
        let (tag, _) = started(&mut media, "$b", false).unwrap();
        media.clear();
        assert!(tag.is_cancelled() && !media.fetching(&EventId::new("$b")));
    }

    #[test]
    fn forget_lets_next_inline_ask_for_the_event_again() {
        let mut media = LiveMedia::default();
        let event = EventId::new("$gif:fixture.invalid");
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:fixture.invalid") };
        media.settled.insert(event.clone());
        assert!(!media.next_inline(scope.clone(), [event.clone()]), "settled: not asked");
        media.forget(&event);
        assert!(media.next_inline(scope, [event]), "forgotten: asked again");
    }
}
