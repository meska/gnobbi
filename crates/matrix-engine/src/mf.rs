//! Video decoding with the Media Foundation that ships with Windows (the app carries no decoder), straight from memory:
//! the first picture of a clip for the poster, and a player that hands RGBA pictures over like the Apple one.
//!
//! The flat entry points of `mfplat.dll` and `mfreadwrite.dll` are looked up at run time: `windows` links them by name
//! into the executable, and on Windows N (no Media Feature Pack) such an executable does not start at all. The COM
//! interfaces and the constants import nothing. No function here touches the file system.

use crate::{
    video_pixels::{Rect, aperture, rgba, rows},
    video_play::{Frame, container},
};
use std::{
    ffi::c_void,
    ptr::null_mut,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HGLOBAL,
        Media::MediaFoundation::*,
        System::{
            Com::{
                COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, STREAM_SEEK_SET,
                StructuredStorage::*,
            },
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Variant::{VT_I8, VT_UI8},
        },
    },
    core::{GUID, HRESULT, Interface, s, w},
};

type Out = *mut *mut c_void;

struct Api {
    attributes: unsafe extern "system" fn(Out, u32) -> HRESULT,
    media_type: unsafe extern "system" fn(Out) -> HRESULT,
    byte_stream: unsafe extern "system" fn(*mut c_void, Out) -> HRESULT,
    reader: unsafe extern "system" fn(*mut c_void, *mut c_void, Out) -> HRESULT,
}

/// The entry points, or `None` when this Windows has no Media Foundation (then there is no video: tile and system opener).
fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let plat = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let read =
            LoadLibraryExW(w!("mfreadwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let startup: unsafe extern "system" fn(u32, u32) -> HRESULT =
            std::mem::transmute_copy(&GetProcAddress(plat, s!("MFStartup"))?);
        // Started once and kept for the life of the process.
        startup(MF_VERSION, MFSTARTUP_NOSOCKET).ok().ok()?;
        Some(Api {
            attributes: std::mem::transmute_copy(&GetProcAddress(plat, s!("MFCreateAttributes"))?),
            media_type: std::mem::transmute_copy(&GetProcAddress(plat, s!("MFCreateMediaType"))?),
            byte_stream: std::mem::transmute_copy(&GetProcAddress(
                plat,
                s!("MFCreateMFByteStreamOnStream"),
            )?),
            reader: std::mem::transmute_copy(&GetProcAddress(
                read,
                s!("MFCreateSourceReaderFromByteStream"),
            )?),
        })
    })
    .as_ref()
}

/// The object a flat Media Foundation call writes through its out pointer.
unsafe fn out<T: Interface>(call: impl FnOnce(Out) -> HRESULT) -> Option<T> {
    let mut raw = null_mut();
    let done = call(&mut raw).is_ok() && !raw.is_null();
    done.then(|| unsafe { T::from_raw(raw) })
}

/// COM on this thread for as long as it lives (a thread that already has it in another mode keeps that one).
struct Com(bool);

impl Com {
    fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
/// Longest side accepted: a corrupt size must not ask for gigabytes.
const MAX_SIDE: usize = 8192;
/// Media Foundation counts in 100 ns.
const TICKS: f64 = 1e7;

pub enum Next {
    Frame(f64, Frame),
    End,
    Failed,
}

/// A source reader over the bytes of one clip, giving RGBA pictures. Lives and dies on one thread.
pub struct Reader {
    reader: IMFSourceReader,
    size: (usize, usize),
    area: Option<Rect>,
    rotation: u32,
    /// Bytes per row and direction of the flat buffer, only when the buffer has no 2-D view.
    pitch: Option<isize>,
    pub duration: f64,
    _com: Com,
}

impl Reader {
    /// `None` when Media Foundation or the codec is missing, or the bytes are no video it can read.
    pub fn open(bytes: &[u8]) -> Option<Self> {
        let com = Com::new();
        let api = api()?;
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).ok()?;
            let mut written = 0;
            stream
                .Write(
                    bytes.as_ptr().cast(),
                    u32::try_from(bytes.len()).ok()?,
                    Some(&mut written),
                )
                .ok()
                .ok()?;
            if written as usize != bytes.len() {
                return None;
            }
            stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
            let source: IMFByteStream = out(|p| (api.byte_stream)(stream.as_raw(), p))?;
            let kind = if container(bytes).0 == "mov" {
                w!("video/quicktime")
            } else {
                w!("video/mp4")
            };
            source
                .cast::<IMFAttributes>()
                .ok()?
                .SetString(&MF_BYTESTREAM_CONTENT_TYPE, kind)
                .ok()?;
            let attributes: IMFAttributes = out(|p| (api.attributes)(p, 1))?;
            attributes
                .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                .ok()?;
            let reader: IMFSourceReader =
                out(|p| (api.reader)(source.as_raw(), attributes.as_raw(), p))?;
            reader.SetStreamSelection(ALL, false).ok()?;
            reader.SetStreamSelection(VIDEO, true).ok()?;
            let rotation = reader
                .GetNativeMediaType(VIDEO, 0)
                .ok()
                .and_then(|t| t.GetUINT32(&MF_MT_VIDEO_ROTATION).ok())
                .unwrap_or(0);
            let wanted: IMFMediaType = out(|p| (api.media_type)(p))?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).ok()?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32).ok()?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted).ok()?; // fails here when no decoder is installed
            let duration = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .map_or(0., |v| {
                    let inner = &*v.Anonymous.Anonymous;
                    if inner.vt == VT_UI8 {
                        inner.Anonymous.uhVal as f64 / TICKS
                    } else {
                        0.
                    }
                });
            let mut this = Self {
                reader,
                size: (0, 0),
                area: None,
                rotation,
                pitch: None,
                duration,
                _com: com,
            };
            this.geometry()?;
            Some(this)
        }
    }

    /// Size, visible area and row direction of the current output type (they change when the stream changes).
    fn geometry(&mut self) -> Option<()> {
        unsafe {
            let current = self.reader.GetCurrentMediaType(VIDEO).ok()?;
            let packed = current.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
            let (w, h) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
            if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
                return None;
            }
            let mut blob = [0u8; 16];
            self.area = current
                .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut blob, None)
                .ok()
                .and_then(|()| aperture(&blob, w, h));
            // RGB is bottom-up unless the type says otherwise.
            self.pitch = Some(
                current
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .map_or(-((w * 4) as isize), |s| s as i32 as isize),
            );
            self.size = (w, h);
        }
        Some(())
    }

    /// Reads the next picture.
    pub fn read(&mut self) -> Next {
        for _ in 0..1000 {
            let (mut flags, mut stamp, mut sample) = (0u32, 0i64, None);
            let read = unsafe {
                self.reader.ReadSample(
                    VIDEO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut stamp),
                    Some(&mut sample),
                )
            };
            if read.is_err() || flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Next::Failed;
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0
                && self.geometry().is_none()
            {
                return Next::Failed;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Next::End;
            }
            if let Some(sample) = sample {
                return match self.picture(&sample) {
                    Some(frame) => Next::Frame(stamp as f64 / TICKS, frame),
                    None => Next::Failed,
                };
            }
        }
        Next::Failed
    }

    fn picture(&self, sample: &IMFSample) -> Option<Frame> {
        let (w, h) = self.size;
        let area = self.area.unwrap_or(Rect { x: 0, y: 0, w, h });
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer().ok()?;
            // The 2-D view says where the top row is and which way the rows go.
            if let Ok(flat) = buffer.cast::<IMF2DBuffer>() {
                let (mut top, mut pitch) = (null_mut(), 0i32);
                flat.Lock2D(&mut top, &mut pitch).ok()?;
                let lines: Vec<&[u8]> = (0..h)
                    .map(|y| {
                        std::slice::from_raw_parts(top.offset(y as isize * pitch as isize), w * 4)
                    })
                    .collect();
                let frame = rgba(&lines, area, self.rotation);
                let _ = flat.Unlock2D();
                return frame;
            }
            let (mut data, mut length) = (null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut length)).ok()?;
            let frame = rows(
                std::slice::from_raw_parts(data, length as usize),
                self.pitch?,
                w,
                h,
            )
            .and_then(|lines| rgba(&lines, area, self.rotation));
            let _ = buffer.Unlock();
            frame
        }
    }

    fn seek(&mut self, seconds: f64) -> Option<()> {
        let mut at = PROPVARIANT::default();
        let inner = unsafe { &mut *at.Anonymous.Anonymous };
        inner.vt = VT_I8;
        inner.Anonymous.hVal = (seconds.max(0.) * TICKS) as i64;
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &at) }.ok()
    }

    /// The picture on screen at `seconds`: the reader restarts at the keyframe before it, so the pictures up to there are read and dropped.
    pub fn frame_at(&mut self, seconds: f64) -> Option<(f64, Frame)> {
        self.seek(seconds)?;
        let mut last = None;
        for _ in 0..600 {
            let Next::Frame(at, frame) = self.read() else {
                break;
            };
            let due = at >= seconds - 0.02;
            last = Some((at, frame));
            if due {
                break;
            }
        }
        last
    }
}

/// Poster candidates of a clip: the pictures at the given times, read lazily.
pub fn pictures(file: &[u8], times: &'static [f64]) -> impl Iterator<Item = Frame> {
    let mut reader = Reader::open(file);
    times
        .iter()
        .filter_map(move |&t| reader.as_mut()?.frame_at(t).map(|(_, frame)| frame))
}

enum Cmd {
    Play,
    Pause,
    Seek(f64),
    Looping(bool),
}

#[derive(Default)]
struct Shared {
    frame: Mutex<Option<Frame>>,
    position: AtomicU64,
    duration: AtomicU64,
    playing: AtomicBool,
    failed: AtomicBool,
}

fn seconds(cell: &AtomicU64) -> f64 {
    f64::from_bits(cell.load(Ordering::Relaxed))
}

/// Plays a clip from memory without sound: a thread decodes and paces the pictures by their timestamps.
pub struct Player {
    commands: mpsc::Sender<Cmd>,
    shared: Arc<Shared>,
}

impl Player {
    /// Opens paused on the first picture; `None` when the clip cannot be decoded here.
    pub fn open(bytes: Arc<[u8]>) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let (commands, inbox) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let state = shared.clone();
        std::thread::Builder::new()
            .name("video-mf".into())
            .spawn(move || {
                let Some(mut reader) = Reader::open(&bytes) else {
                    let _ = ready.send(false);
                    return;
                };
                drop(bytes);
                let Next::Frame(at, first) = reader.read() else {
                    let _ = ready.send(false);
                    return;
                };
                state
                    .duration
                    .store(reader.duration.to_bits(), Ordering::Relaxed);
                state.position.store(at.to_bits(), Ordering::Relaxed);
                *state.frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(first);
                let _ = ready.send(true);
                run(reader, &inbox, &state);
            })
            .ok()?;
        started.recv().ok()?.then_some(Self { commands, shared })
    }

    pub fn set_looping(&self, on: bool) {
        let _ = self.commands.send(Cmd::Looping(on));
    }
    pub fn play(&self) {
        self.shared.playing.store(true, Ordering::Relaxed);
        let _ = self.commands.send(Cmd::Play);
    }
    pub fn pause(&self) {
        self.shared.playing.store(false, Ordering::Relaxed);
        let _ = self.commands.send(Cmd::Pause);
    }
    pub fn playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }
    pub fn duration(&self) -> f64 {
        seconds(&self.shared.duration)
    }
    pub fn position(&self) -> f64 {
        seconds(&self.shared.position)
    }
    pub fn seek(&self, to: f64) {
        let _ = self.commands.send(Cmd::Seek(to));
    }
    pub fn frame(&self) -> Option<Frame> {
        self.shared
            .frame
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }
}

fn run(mut reader: Reader, inbox: &mpsc::Receiver<Cmd>, shared: &Shared) {
    let publish = |at: f64, frame: Frame| {
        shared.position.store(at.to_bits(), Ordering::Relaxed);
        *shared.frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame);
    };
    let (mut playing, mut looping) = (false, false);
    // Media time of the last picture shown, and the wall clock at that moment.
    let (mut base, mut since) = (seconds(&shared.position), Instant::now());
    let mut waiting: Option<(f64, Frame)> = None;
    loop {
        let now = base + since.elapsed().as_secs_f64();
        let wait = match (&waiting, playing) {
            (_, false) => Duration::from_secs(3600),
            (Some((at, _)), _) => Duration::from_secs_f64((at - now).clamp(0.001, 0.02)),
            (None, _) => Duration::ZERO,
        };
        match inbox.recv_timeout(wait) {
            Ok(Cmd::Play) if !playing => {
                playing = true;
                (base, since) = (seconds(&shared.position), Instant::now());
            }
            Ok(Cmd::Play) => {}
            Ok(Cmd::Pause) => playing = false,
            Ok(Cmd::Looping(on)) => looping = on,
            Ok(Cmd::Seek(to)) => {
                waiting = None;
                if let Some((at, frame)) = reader.frame_at(to) {
                    publish(at, frame);
                    (base, since) = (at, Instant::now());
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if !playing {
            continue;
        }
        if waiting.is_none() {
            match reader.read() {
                Next::Frame(at, frame) => waiting = Some((at, frame)),
                Next::End if looping => match reader.frame_at(0.) {
                    Some((at, frame)) => {
                        publish(at, frame);
                        (base, since) = (at, Instant::now());
                    }
                    None => fail(shared, &mut playing),
                },
                Next::End => {
                    shared
                        .position
                        .store(shared.duration.load(Ordering::Relaxed), Ordering::Relaxed);
                    shared.playing.store(false, Ordering::Relaxed);
                    playing = false;
                }
                Next::Failed => fail(shared, &mut playing),
            }
        }
        if let Some((at, frame)) =
            waiting.take_if(|(at, _)| *at <= base + since.elapsed().as_secs_f64())
        {
            publish(at, frame);
        }
    }
}

fn fail(shared: &Shared, playing: &mut bool) {
    shared.failed.store(true, Ordering::Relaxed);
    shared.playing.store(false, Ordering::Relaxed);
    *playing = false;
}
