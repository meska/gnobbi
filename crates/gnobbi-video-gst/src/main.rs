#[cfg(target_os = "linux")]
#[path = "../../matrix-desktop/src/linux_video_protocol.rs"]
mod protocol;

#[cfg(target_os = "linux")]
#[path = "../../matrix-engine/src/video_orientation.rs"]
mod video_orientation;

#[cfg(target_os = "linux")]
#[path = "../../matrix-engine/src/video_brightness.rs"]
mod video_brightness;

#[cfg(target_os = "linux")]
mod linux {
    use super::protocol::{self, OwnedRequest, Response, VideoError};
    use super::video_orientation::{orient, orientation};
    use gstreamer as gst;
    use gstreamer_app as gst_app;
    use gstreamer_video as gst_video;
    use gst::prelude::*;
    use std::{io::Write, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};

    fn allowed_caps(caps: &gst::CapsRef) -> bool {
        !caps.is_any() && !caps.is_empty() && caps.iter().all(|s| matches!(s.name().as_str(),
            "video/quicktime" | "video/x-matroska" | "video/webm" | "video/ogg" | "application/ogg" |
            "video/x-h264" | "video/x-h265" | "video/x-vp8" | "video/x-vp9" | "video/x-av1" | "video/x-theora" | "video/x-raw"))
    }

    /// Audio codecs the helper decodes; anything else plays without sound.
    const AUDIO: [&str; 5] = ["audio/mpeg", "audio/x-opus", "audio/x-vorbis", "audio/x-flac", "audio/x-raw"];

    /// The element of the audio branch that holds the chosen volume.
    const GAIN: &str = "gain";

    #[derive(Default)]
    struct Audio {
        /// The file has an audio track, played or not.
        found: AtomicBool,
        /// The connected sound server output, until an audio track takes it.
        spare: Mutex<Option<gst::Element>>,
        /// The output of the linked audio branch: its `mute` is the stream's own, at the server.
        output: Mutex<Option<gst::Element>>,
    }

    struct Pipeline(gst::Pipeline, Arc<Audio>);
    impl Drop for Pipeline {
        fn drop(&mut self) {
            let _ = self.0.set_state(gst::State::Null);
            if let Ok(mut spare) = self.1.spare.lock() { if let Some(sink) = spare.take() { let _ = sink.set_state(gst::State::Null); } }
        }
    }

    /// Longest wait for the sound server: the app gives up on a video after fifteen seconds.
    const CONNECT: Duration = Duration::from_secs(3);

    /// PulseAudio or PipeWire, or nothing. Not `autoaudiosink`: without a server it silently swallows the sound.
    fn audio_output() -> Option<gst::Element> {
        // `sync=false`: the server paces the sound. Synced to the pipeline clock, `pulsesink` reads its own stream time,
        // which after a flushing seek can come out as centuries: it then writes past the server's buffer and blocks for good.
        // The key of its own keeps the server's memory of this stream's mute away from the app's other sounds.
        let properties = gst::Structure::builder("props").field("module-stream-restore.id", "gnobbi-video").build();
        // shortcut: the sound starts with the pictures whatever the track's first timestamp says; re-sync if a file needs it.
        let sink = gst::ElementFactory::make("pulsesink").property("client-name", "Gnobbi")
            .property("sync", false).property("mute", true).property("stream-properties", &properties).build().ok()?;
        let (done, connected) = std::sync::mpsc::sync_channel(1);
        let connecting = sink.clone();
        std::thread::Builder::new().spawn(move || { let _ = done.send(connecting.set_state(gst::State::Ready).is_ok()); }).ok()?;
        match connected.recv_timeout(CONNECT) {
            Ok(true) => Some(sink),
            Ok(false) => { let _ = sink.set_state(gst::State::Null); None }
            // Still connecting: the element stays with its thread until the process ends, touching it would block too.
            Err(_) => { std::mem::forget(sink); None }
        }
    }

    fn attach_audio(pipeline: &gst::Pipeline, pad: &gst::Pad, sink: gst::Element) -> Option<gst::Element> {
        let make = |name| gst::ElementFactory::make(name).build().ok();
        let (Some(queue), Some(convert), Some(resample), Ok(gain)) =
            (make("queue"), make("audioconvert"), make("audioresample"), gst::ElementFactory::make("volume").name(GAIN).build()) else { let _ = sink.set_state(gst::State::Null); return None };
        // `gain` scales the samples only, so no server can turn it into the device's volume. Never muted or zero: what a
        // `volume` element silences it flags as a gap, which an unsynced sink skips without waiting (mute is the sink's).
        let chain = [&queue, &convert, &gain, &resample, &sink];
        pipeline.add_many(chain).ok()?;
        gst::Element::link_many(chain).ok()?;
        for element in chain.iter().rev() { element.sync_state_with_parent().ok()?; }
        pad.link(&queue.static_pad("sink")?).ok()?;
        Some(sink)
    }

    fn compact(data: &[u8], offset: usize, stride: usize, width: usize, height: usize) -> Result<Vec<u8>, VideoError> {
        if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) { return Err(VideoError::InvalidMedia); }
        let row = width.checked_mul(4).ok_or(VideoError::InvalidMedia)?;
        let end = offset.checked_add(stride.checked_mul(height - 1).ok_or(VideoError::InvalidMedia)?)
            .and_then(|n| n.checked_add(row)).ok_or(VideoError::InvalidMedia)?;
        if stride < row || end > data.len() { return Err(VideoError::InvalidMedia); }
        let mut rgba = Vec::with_capacity(row * height);
        for y in 0..height { let start = offset + y * stride; rgba.extend_from_slice(&data[start..start + row]); }
        Ok(rgba)
    }

    fn make_pipeline(bytes: Arc<Vec<u8>>, sound: bool) -> Result<(Pipeline, gst_app::AppSink, Arc<AtomicBool>), VideoError> {
        if bytes.is_empty() { return Err(VideoError::InvalidMedia); }
        let source = gst::ElementFactory::make("appsrc").build().map_err(|_| VideoError::Unavailable)?
            .downcast::<gst_app::AppSrc>().map_err(|_| VideoError::Unavailable)?;
        let decoder = gst::ElementFactory::make("decodebin").build().map_err(|_| VideoError::Unavailable)?;
        let convert = gst::ElementFactory::make("videoconvert").build().map_err(|_| VideoError::Unavailable)?;
        let sink = gst::ElementFactory::make("appsink").build().map_err(|_| VideoError::Unavailable)?
            .downcast::<gst_app::AppSink>().map_err(|_| VideoError::Unavailable)?;
        let caps = gst::Caps::builder("video/x-raw").field("format", "RGBA").build();
        sink.set_caps(Some(&caps));
        sink.set_property("sync", false);
        sink.set_property("max-buffers", 1u32);
        let audio = Arc::new(Audio::default());
        let output = if sound { audio_output() } else { None };
        let decode_audio = output.is_some();
        if let Ok(mut spare) = audio.spare.lock() { *spare = output; }
        let pipeline = Pipeline(gst::Pipeline::new(), audio.clone());
        // The pictures keep time without the sound output, whose clock can jump (see `audio_output`).
        pipeline.0.use_clock(Some(&gst::SystemClock::obtain()));
        pipeline.0.add_many([source.upcast_ref(), &decoder, &convert, sink.upcast_ref()]).map_err(|_| VideoError::BackendFault)?;
        source.link(&decoder).map_err(|_| VideoError::BackendFault)?;
        convert.link(&sink).map_err(|_| VideoError::BackendFault)?;
        let rejected = Arc::new(AtomicBool::new(false));
        let rejected_caps = rejected.clone();
        let heard = audio.clone();
        decoder.connect("autoplug-continue", false, move |values| {
            let caps = values.get(2).and_then(|v| v.get::<gst::Caps>().ok());
            if let Some(name) = caps.as_ref().and_then(|c| c.structure(0)).map(|s| s.name()).filter(|n| n.starts_with("audio/")) {
                heard.found.store(true, Ordering::Relaxed);
                return Some((decode_audio && AUDIO.contains(&name.as_str())).to_value());
            }
            let allowed = caps.as_ref().is_some_and(|caps| allowed_caps(caps));
            if !allowed && caps.as_ref().is_some_and(|caps| caps.iter().any(|s| s.name().starts_with("video/"))) {
                rejected_caps.store(true, Ordering::Relaxed);
            }
            Some(allowed.to_value())
        });
        let bin = pipeline.0.downgrade();
        decoder.connect_pad_added(move |_, pad| {
            let Some(caps) = pad.current_caps() else { return };
            let Some(name) = caps.structure(0).map(|s| s.name()) else { return };
            if name.starts_with("audio/") {
                audio.found.store(true, Ordering::Relaxed);
                if name != "audio/x-raw" { return; }
                // The first track only: the output is taken once.
                let Some(sink) = audio.spare.lock().ok().and_then(|mut spare| spare.take()) else { return };
                let Some(bin) = bin.upgrade() else { return };
                if let Ok(mut output) = audio.output.lock() { *output = attach_audio(&bin, pad, sink); }
                return;
            }
            if name != "video/x-raw" { return; }
            if let Some(target) = convert.static_pad("sink") { if !target.is_linked() { let _ = pad.link(&target); } }
        });
        let size = i64::try_from(bytes.len()).map_err(|_| VideoError::InvalidMedia)?;
        let position = Arc::new(Mutex::new(0usize));
        source.set_size(size);
        // Random access (demuxers pull): a push-mode Ogg demuxer races its own duration seek against the data and loses the header.
        source.set_stream_type(gst_app::AppStreamType::RandomAccess);
        source.set_format(gst::Format::Bytes);
        let data = bytes.clone();
        let pos = position.clone();
        source.set_callbacks(gst_app::AppSrcCallbacks::builder()
            .need_data(move |src, length| {
                let Ok(mut pos) = pos.lock() else { let _ = src.end_of_stream(); return };
                if *pos >= data.len() { let _ = src.end_of_stream(); return; }
                // All that is asked for: a pulling demuxer takes a whole block in one read, and a keyframe can be any size.
                let end = pos.saturating_add((length as usize).max(1)).min(data.len());
                let buffer = gst::Buffer::from_mut_slice(data[*pos..end].to_vec());
                *pos = end;
                let _ = src.push_buffer(buffer);
            })
            .seek_data(move |_, offset| {
                let Ok(offset) = usize::try_from(offset) else { return false };
                let Ok(mut pos) = position.lock() else { return false };
                if offset > bytes.len() { return false; }
                *pos = offset; true
            }).build());
        Ok((pipeline, sink, rejected))
    }

    fn poster(bytes: Vec<u8>) -> Result<Response, VideoError> {
        let how = orientation(&bytes);
        let (pipeline, sink, rejected) = make_pipeline(Arc::new(bytes), false)?;
        pipeline.0.set_state(gst::State::Playing).map_err(|_| VideoError::InvalidMedia)?;
        let bus = pipeline.0.bus().ok_or(VideoError::BackendFault)?;
        let deadline = Instant::now() + Duration::from_secs(14);
        let mut best: Option<(u64, Response)> = None;
        let times = [100u64, 1000, 2000, 4000];
        let mut index = 0;
        loop {
            if rejected.load(Ordering::Relaxed) { return Err(VideoError::UnsupportedCodec); }
            if Instant::now() >= deadline { return Err(VideoError::Timeout); }
            if let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_mseconds(50)) {
                let buffer = sample.buffer().ok_or(VideoError::InvalidMedia)?;
                let pts = buffer.pts().map(|t| t.mseconds()).unwrap_or(0);
                let eligible = pts >= times[index];
                if !eligible && best.is_some() { continue; }
                let caps = sample.caps().ok_or(VideoError::InvalidMedia)?;
                let info = gst_video::VideoInfo::from_caps(caps).map_err(|_| VideoError::InvalidMedia)?;
                if info.format() != gst_video::VideoFormat::Rgba { return Err(VideoError::InvalidMedia); }
                let width = info.width() as usize;
                let height = info.height() as usize;
                let stride = usize::try_from(info.stride()[0]).map_err(|_| VideoError::InvalidMedia)?;
                let map = buffer.map_readable().map_err(|_| VideoError::InvalidMedia)?;
                let rgba = compact(map.as_slice(), info.offset()[0], stride, width, height)?;
                let light = super::video_brightness::mean_light(&rgba).ok_or(VideoError::InvalidMedia)?;
                if eligible && index == 0 { best = None; }
                if best.as_ref().is_none_or(|(b, _)| light > *b) {
                    let (width, height, rgba) = orient(rgba, width, height, how);
                    best = Some((light, Response::Frame { pts_ms: pts, width: width as u32, height: height as u32, rgba }));
                }
                if !eligible { continue; }
                index += 1;
                if light >= super::video_brightness::MIN_LIGHT || index == times.len() { break; }
            }
            while let Some(message) = bus.pop() {
                match message.view() {
                    gst::MessageView::Error(message) => {
                        let error = message.error();
                        return Err(if error.matches(gst::StreamError::CodecNotFound)
                            || error.matches(gst::CoreError::MissingPlugin) {
                            VideoError::UnsupportedCodec
                        } else { VideoError::InvalidMedia });
                    }
                    gst::MessageView::Eos(_) => return best.map(|(_, frame)| frame).ok_or(VideoError::InvalidMedia),
                    _ => (),
                }
            }
            if sink.is_eos() { break; }
        }
        best.map(|(_, frame)| frame).ok_or(VideoError::InvalidMedia)
    }

    /// The sound is not tied to the pipeline clock (see `audio_output`), so every pause moves it ahead of the pictures.
    /// A flushing seek to the picture on screen, made while paused, puts them back together.
    fn realign(pipeline: &gst::Pipeline, at: u64) -> bool {
        pipeline.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_mseconds(at)).is_ok()
    }

    struct Player { pipeline: Pipeline, sink: gst_app::AppSink, bus: gst::Bus, speaker: Option<gst::Element>, found: bool }

    /// A paused pipeline with its first picture ready.
    fn preroll(bytes: Arc<Vec<u8>>, sound: bool, limit: Duration) -> Result<Player, VideoError> {
        let (pipeline, sink, rejected) = make_pipeline(bytes, sound)?;
        sink.set_property("sync", true);
        sink.set_property("drop", true);
        pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::InvalidMedia)?;
        let bus = pipeline.0.bus().ok_or(VideoError::BackendFault)?;
        let deadline = Instant::now() + limit;
        loop {
            if rejected.load(Ordering::Relaxed) { return Err(VideoError::UnsupportedCodec); }
            if let Some(message) = bus.timed_pop(gst::ClockTime::from_mseconds(50)) {
                match message.view() {
                    gst::MessageView::Error(message) => {
                        let error = message.error();
                        return Err(if error.matches(gst::StreamError::CodecNotFound) || error.matches(gst::CoreError::MissingPlugin) {
                            VideoError::UnsupportedCodec
                        } else { VideoError::InvalidMedia });
                    }
                    gst::MessageView::AsyncDone(_) => break,
                    _ => (),
                }
            }
            if Instant::now() >= deadline { return Err(VideoError::Timeout); }
        }
        let speaker = pipeline.1.output.lock().map_err(|_| VideoError::BackendFault)?.clone();
        let found = pipeline.1.found.load(Ordering::Relaxed);
        Ok(Player { pipeline, sink, bus, speaker, found })
    }

    fn playback(bytes: Vec<u8>, sound: bool, input: std::io::Stdin, output: &mut impl Write) -> Result<(), VideoError> {
        playback_with(bytes, sound, input, output, |work| std::thread::Builder::new().spawn(work))
    }

    fn playback_with(bytes: Vec<u8>, sound: bool, mut input: std::io::Stdin, output: &mut impl Write, spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>) -> Result<(), VideoError> {
        let how = orientation(&bytes);
        let bytes = Arc::new(bytes);
        // Sound that cannot start (server, decoder) must not take the pictures with it.
        let player = preroll(bytes.clone(), sound, Duration::from_secs(6))
            .or_else(|_| preroll(bytes.clone(), false, Duration::from_secs(8)))?;
        let Player { mut pipeline, mut sink, mut bus, mut speaker, found } = player;
        let duration = pipeline.0.query_duration::<gst::ClockTime>().map(|t| t.mseconds()).unwrap_or(0);
        if sound && found { protocol::write_response(output, &Response::Sound(speaker.is_some()))?; }
        protocol::write_response(output, &Response::Ready(duration))?;
        output.flush().map_err(|_| VideoError::BackendFault)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        spawn(Box::new(move || loop {
            let request = protocol::read_request(&mut input);
            let done = request.is_err() || matches!(request, Ok(OwnedRequest::Close));
            if tx.send(request).is_err() || done { break; }
        })).map_err(|_| VideoError::BackendFault)?;
        let mut playing = false;
        let mut ended = false;
        let mut looping = false;
        let mut seek_preroll = false;
        let mut seeking = false;
        let mut pause_after_seek = false;
        let mut progress = Instant::now();
        let mut at = 0;
        let mut broken = false;
        loop {
            while let Ok(request) = rx.try_recv() {
                match request? {
                    OwnedRequest::Play => {
                        pause_after_seek = false;
                        if ended { pipeline.0.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::ClockTime::ZERO).map_err(|_| VideoError::BackendFault)?; ended = false; at = 0; seeking = true; }
                        seek_preroll = false;
                        pipeline.0.set_state(gst::State::Playing).map_err(|_| VideoError::BackendFault)?; playing = true; progress = Instant::now();
                    }
                    OwnedRequest::Pause => {
                        if seeking { pause_after_seek = true; seek_preroll = true; }
                        else {
                            pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::BackendFault)?;
                            if playing && !ended && speaker.is_some() && duration != 0 { seeking = realign(&pipeline.0, at); }
                        }
                        playing = false;
                    }
                    OwnedRequest::Seek(ms) => {
                        if duration == 0 || ms > duration || ms.checked_mul(1_000_000).is_none_or(|ns| ns == u64::MAX) {
                            return Err(VideoError::InvalidMedia);
                        }
                        if ended { pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::BackendFault)?; }
                        while let Some(message) = bus.pop() {
                            if matches!(message.view(), gst::MessageView::Error(_)) {
                                if speaker.is_none() { return Err(VideoError::BackendFault); }
                                broken = true;
                            }
                        }
                        // An exact end seek has no preroll and can expose a stale frame.
                        let target = if ms == duration { ms.saturating_sub(1) } else { ms };
                        at = target;
                        if !broken { pipeline.0.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_mseconds(target)).map_err(|_| VideoError::BackendFault)?; }
                        ended = false;
                        seek_preroll = !playing;
                        seeking = true;
                    }
                    OwnedRequest::Loop(on) => looping = on,
                    OwnedRequest::Mute(on) => if let Some(speaker) = &speaker { speaker.set_property("mute", on); },
                    OwnedRequest::Volume(percent) => if let Some(gain) = pipeline.0.by_name(GAIN) { gain.set_property("volume", f64::from(percent.max(1)) / 100.); },
                    OwnedRequest::Close => return Ok(()),
                    _ => return Err(VideoError::BackendFault),
                }
            }
            if !seeking && (playing || seek_preroll) {
                let sample = if playing { sink.try_pull_sample(gst::ClockTime::from_mseconds(20)) } else { sink.try_pull_preroll(gst::ClockTime::from_mseconds(20)) };
                if let Some(sample) = sample {
                    seek_preroll = false;
                    let buffer = sample.buffer().ok_or(VideoError::InvalidMedia)?;
                    let info = gst_video::VideoInfo::from_caps(sample.caps().ok_or(VideoError::InvalidMedia)?).map_err(|_| VideoError::InvalidMedia)?;
                    if info.format() != gst_video::VideoFormat::Rgba { return Err(VideoError::InvalidMedia); }
                    let map = buffer.map_readable().map_err(|_| VideoError::InvalidMedia)?;
                    let rgba = compact(map.as_slice(), info.offset()[0], usize::try_from(info.stride()[0]).map_err(|_| VideoError::InvalidMedia)?, info.width() as usize, info.height() as usize)?;
                    let (width, height, rgba) = orient(rgba, info.width() as usize, info.height() as usize, how);
                    let pts_ms = buffer.pts().and_then(|pts| sample.segment()?.downcast_ref::<gst::ClockTime>()?.to_stream_time(pts)).map(|t| t.mseconds()).unwrap_or(0);
                    at = pts_ms;
                    protocol::write_response(output, &Response::Frame { pts_ms, width: width as u32, height: height as u32, rgba })?;
                    output.flush().map_err(|_| VideoError::BackendFault)?;
                    progress = Instant::now();
                }
                if playing && progress.elapsed() >= Duration::from_secs(15) { return Err(VideoError::Timeout); }
            } else {
                std::thread::park_timeout(Duration::from_millis(20));
            }
            while let Some(message) = bus.pop() {
                match message.view() {
                    gst::MessageView::Eos(_) if looping => { pipeline.0.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::ClockTime::ZERO).map_err(|_| VideoError::BackendFault)?; at = 0; seeking = true; }
                    gst::MessageView::AsyncDone(_) => {
                        seeking = false;
                        if pause_after_seek {
                            pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::BackendFault)?;
                            pause_after_seek = false;
                            if speaker.is_some() && duration != 0 { seeking = realign(&pipeline.0, at); }
                        }
                    }
                    gst::MessageView::Eos(_) => { playing = false; ended = true; protocol::write_response(output, &Response::Ended)?; output.flush().map_err(|_| VideoError::BackendFault)?; }
                    gst::MessageView::Error(_) if speaker.is_some() => broken = true,
                    gst::MessageView::Error(_) => return Err(VideoError::BackendFault),
                    _ => (),
                }
            }
            if broken {
                // The sound server went away (or the audio decoder failed): go on from here without sound.
                broken = false;
                drop(pipeline);
                Player { pipeline, sink, bus, speaker, found: _ } = preroll(bytes.clone(), false, Duration::from_secs(8))?;
                protocol::write_response(output, &Response::Sound(false))?;
                output.flush().map_err(|_| VideoError::BackendFault)?;
                // A seek asked of the old pipeline will never be answered.
                seeking = false;
                if !ended {
                    if duration != 0 {
                        pipeline.0.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_mseconds(at)).map_err(|_| VideoError::BackendFault)?;
                        seeking = true;
                    }
                    pause_after_seek = false;
                    seek_preroll = !playing;
                    if playing { pipeline.0.set_state(gst::State::Playing).map_err(|_| VideoError::BackendFault)?; }
                }
                progress = Instant::now();
            }
        }
    }

    fn disable_dumps() -> Result<(), VideoError> {
        let limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) } != 0
            || unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) } != 0 {
            return Err(VideoError::Unavailable);
        }
        Ok(())
    }

    pub fn run() -> Result<(), VideoError> {
        // exec resets dumpability, so this must happen before accepting media.
        disable_dumps()?;
        let mut input = std::io::stdin();
        let mut output = std::io::stdout().lock();
        if protocol::read_request(&mut input)? != OwnedRequest::Hello { return Err(VideoError::BackendFault); }
        let result = (|| {
            gst::init().map_err(|_| VideoError::Unavailable)?;
            for name in ["appsrc", "decodebin", "videoconvert", "appsink"] {
                if gst::ElementFactory::find(name).is_none() { return Err(VideoError::Unavailable); }
            }
            protocol::write_response(&mut output, &Response::Available)?;
            output.flush().map_err(|_| VideoError::BackendFault)?;
            match protocol::read_request(&mut input)? {
                OwnedRequest::Poster(bytes) => {
                    let frame = poster(bytes)?;
                    protocol::write_response(&mut output, &frame)?;
                    output.flush().map_err(|_| VideoError::BackendFault)
                }
                OwnedRequest::Open(bytes) => playback(bytes, true, input, &mut output),
                OwnedRequest::OpenPictures(bytes) => playback(bytes, false, input, &mut output),
                OwnedRequest::Close => Ok(()),
                _ => Err(VideoError::Unavailable),
            }
        })();
        if let Err(error) = result { let _ = protocol::write_response(&mut output, &Response::Error(error)); let _ = output.flush(); }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn command_thread_failure_returns_typed_fault_without_retry() {
            gst::init().unwrap();
            let video = include_bytes!("../../matrix-engine/tests/fixtures/red.mp4").to_vec();
            let mut output = Vec::new();
            let mut attempts = 0;
            let result = playback_with(video, false, std::io::stdin(), &mut output, |_| {
                attempts += 1;
                Err(std::io::Error::other("injected"))
            });
            assert_eq!(result, Err(VideoError::BackendFault));
            assert_eq!(attempts, 1);
            assert!(matches!(protocol::read_response(&mut output.as_slice()), Ok(Response::Ready(_))));
        }
        #[test]
        fn helper_disables_dumping_before_media() {
            disable_dumps().unwrap();
            assert_eq!(unsafe { libc::prctl(libc::PR_GET_DUMPABLE) }, 0);
            let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
            assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_CORE, limit.as_mut_ptr()) }, 0);
            assert_eq!(unsafe { limit.assume_init() }.rlim_cur, 0);
        }
        #[test]
        fn codec_allowlist_rejects_nonfree_video_and_unknown_caps() {
            gst::init().unwrap();
            for name in ["video/x-h264", "video/x-h265", "video/x-vp8", "video/x-vp9", "video/x-av1", "video/x-theora", "video/quicktime"] {
                assert!(allowed_caps(&gst::Caps::builder(name).build()), "{name}");
            }
            for name in ["video/mpeg", "video/x-unknown", "audio/mpeg"] {
                assert!(!allowed_caps(&gst::Caps::builder(name).build()), "{name}");
            }
            assert!(!allowed_caps(&gst::Caps::new_any()));
        }
        #[test]
        fn compact_rows_reject_bad_bounds() {
            assert_eq!(compact(&[1,2,3,4,0,0,5,6,7,8], 0, 6, 1, 2).unwrap(), [1,2,3,4,5,6,7,8]);
            assert!(compact(&[0; 7], 0, 4, 1, 2).is_err());
            assert!(compact(&[0; 8], 0, 3, 1, 2).is_err());
            assert!(compact(&[], 0, 0, 0, 1).is_err());
            assert!(compact(&[], 0, 0, 4097, 1).is_err());
        }
    }
}

#[cfg(target_os = "linux")]
fn main() { let _ = linux::run(); }
#[cfg(not(target_os = "linux"))]
fn main() {}
