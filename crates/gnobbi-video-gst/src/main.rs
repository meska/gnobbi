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

    struct Pipeline(gst::Pipeline);
    impl Drop for Pipeline {
        fn drop(&mut self) { let _ = self.0.set_state(gst::State::Null); }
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

    fn make_pipeline(bytes: Vec<u8>) -> Result<(Pipeline, gst_app::AppSink, Arc<AtomicBool>), VideoError> {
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
        let pipeline = Pipeline(gst::Pipeline::new());
        pipeline.0.add_many([source.upcast_ref(), &decoder, &convert, sink.upcast_ref()]).map_err(|_| VideoError::BackendFault)?;
        source.link(&decoder).map_err(|_| VideoError::BackendFault)?;
        convert.link(&sink).map_err(|_| VideoError::BackendFault)?;
        let rejected = Arc::new(AtomicBool::new(false));
        let rejected_caps = rejected.clone();
        decoder.connect("autoplug-continue", false, move |values| {
            let caps = values.get(2).and_then(|v| v.get::<gst::Caps>().ok());
            let allowed = caps.as_ref().is_some_and(|caps| allowed_caps(caps));
            if !allowed && caps.as_ref().is_some_and(|caps| caps.iter().any(|s| s.name().starts_with("video/"))) {
                rejected_caps.store(true, Ordering::Relaxed);
            }
            Some(allowed.to_value())
        });
        decoder.connect_pad_added(move |_, pad| {
            let Some(caps) = pad.current_caps() else { return };
            if !caps.structure(0).is_some_and(|s| s.name() == "video/x-raw") { return; }
            if let Some(target) = convert.static_pad("sink") { if !target.is_linked() { let _ = pad.link(&target); } }
        });
        let size = i64::try_from(bytes.len()).map_err(|_| VideoError::InvalidMedia)?;
        let bytes = Arc::new(bytes);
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
                let end = pos.saturating_add((length as usize).clamp(1, 64 * 1024)).min(data.len());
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
        let (pipeline, sink, rejected) = make_pipeline(bytes)?;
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

    fn playback(bytes: Vec<u8>, input: std::io::Stdin, output: &mut impl Write) -> Result<(), VideoError> {
        playback_with(bytes, input, output, |work| std::thread::Builder::new().spawn(work))
    }

    fn playback_with(bytes: Vec<u8>, mut input: std::io::Stdin, output: &mut impl Write, spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>) -> Result<(), VideoError> {
        let how = orientation(&bytes);
        let (pipeline, sink, rejected) = make_pipeline(bytes)?;
        sink.set_property("sync", true);
        sink.set_property("drop", true);
        pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::InvalidMedia)?;
        let bus = pipeline.0.bus().ok_or(VideoError::BackendFault)?;
        let deadline = Instant::now() + Duration::from_secs(14);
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
        let duration = pipeline.0.query_duration::<gst::ClockTime>().map(|t| t.mseconds()).unwrap_or(0);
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
        loop {
            while let Ok(request) = rx.try_recv() {
                match request? {
                    OwnedRequest::Play => {
                        pause_after_seek = false;
                        if ended { pipeline.0.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::ClockTime::ZERO).map_err(|_| VideoError::BackendFault)?; ended = false; }
                        seek_preroll = false;
                        pipeline.0.set_state(gst::State::Playing).map_err(|_| VideoError::BackendFault)?; playing = true; progress = Instant::now();
                    }
                    OwnedRequest::Pause => {
                        if seeking { pause_after_seek = true; seek_preroll = true; }
                        else { pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::BackendFault)?; }
                        playing = false;
                    }
                    OwnedRequest::Seek(ms) => {
                        if duration == 0 || ms > duration || ms.checked_mul(1_000_000).is_none_or(|ns| ns == u64::MAX) {
                            return Err(VideoError::InvalidMedia);
                        }
                        if ended { pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::BackendFault)?; }
                        while let Some(message) = bus.pop() {
                            if matches!(message.view(), gst::MessageView::Error(_)) { return Err(VideoError::BackendFault); }
                        }
                        // An exact end seek has no preroll and can expose a stale frame.
                        let target = if ms == duration { ms.saturating_sub(1) } else { ms };
                        pipeline.0.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::ClockTime::from_mseconds(target)).map_err(|_| VideoError::BackendFault)?;
                        ended = false;
                        seek_preroll = !playing;
                        seeking = true;
                    }
                    OwnedRequest::Loop(on) => looping = on,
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
                    gst::MessageView::Eos(_) if looping => pipeline.0.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::ClockTime::ZERO).map_err(|_| VideoError::BackendFault)?,
                    gst::MessageView::AsyncDone(_) => {
                        seeking = false;
                        if pause_after_seek {
                            pipeline.0.set_state(gst::State::Paused).map_err(|_| VideoError::BackendFault)?;
                            pause_after_seek = false;
                        }
                    }
                    gst::MessageView::Eos(_) => { playing = false; ended = true; protocol::write_response(output, &Response::Ended)?; output.flush().map_err(|_| VideoError::BackendFault)?; }
                    gst::MessageView::Error(_) => return Err(VideoError::BackendFault),
                    _ => (),
                }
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
                OwnedRequest::Open(bytes) => playback(bytes, input, &mut output),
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
            let result = playback_with(video, std::io::stdin(), &mut output, |_| {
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
