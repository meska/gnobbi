//! The camera on Windows, through Media Foundation's source reader, which also converts to NV12.
//! shortcut: a call takes the first camera of the list; a choice in Settings when somebody has two.

use std::sync::Arc;

use livekit::webrtc::native::yuv_helper::nv12_to_i420;
use livekit::webrtc::video_frame::{I420Buffer, VideoRotation};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFMediaSource, IMFSample, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION, MFCreateAttributes,
    MFCreateMediaType, MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFMediaType_Video,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::{GUID, PWSTR, Result};

use super::{Feed, WIDTH};

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// The thread watches the feed and stops by itself.
pub(super) struct Device;

fn attributes() -> Result<IMFAttributes> {
    let mut attributes = None;
    // SAFETY: the out pointer is a local.
    unsafe { MFCreateAttributes(&mut attributes, 1)? };
    attributes.ok_or_else(windows::core::Error::empty)
}

fn activators() -> Result<Vec<IMFActivate>> {
    let wanted = attributes()?;
    // SAFETY: the list Media Foundation allocates is read within its count, every entry is taken
    // over (and so released) and the list itself freed.
    unsafe {
        wanted.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )?;
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0;
        MFEnumDeviceSources(&wanted, &mut list, &mut count)?;
        let cameras = (0..count as usize)
            .filter_map(|i| std::ptr::read(list.add(i)))
            .collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(cameras)
    }
}

fn text(camera: &IMFActivate, key: &GUID) -> Option<String> {
    let mut value = PWSTR::null();
    let mut len = 0;
    // SAFETY: the string Media Foundation allocates is copied, then freed.
    unsafe {
        camera.GetAllocatedString(key, &mut value, &mut len).ok()?;
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        text
    }
}

/// The camera whose link is `id`, else the first one.
fn camera(id: &str) -> Result<Option<IMFMediaSource>> {
    let cameras = activators()?;
    let link = &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK;
    let chosen = cameras
        .iter()
        .find(|camera| text(camera, link).as_deref() == Some(id));
    chosen
        .or(cameras.first())
        // SAFETY: a plain COM call.
        .map(|camera| unsafe { camera.ActivateObject::<IMFMediaSource>() })
        .transpose()
}

/// `work` with COM and Media Foundation up, on the calling thread.
fn with_media_foundation<T>(work: impl FnOnce(Result<()>) -> T) -> T {
    // SAFETY: paired with the shutdown and uninitialize below on the same thread.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let done = work(unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) });
    unsafe {
        let _ = MFShutdown();
        if com.is_ok() {
            CoUninitialize();
        }
    }
    done
}

/// On a thread of its own: the window's one has its COM mode already.
pub(super) fn cameras() -> Vec<(String, String)> {
    let listed = std::thread::spawn(|| {
        with_media_foundation(|started| {
            let found = started.and_then(|()| activators()).unwrap_or_default();
            found
                .iter()
                .filter_map(|camera| {
                    Some((
                        text(camera, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)?,
                        text(camera, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)?,
                    ))
                })
                .collect()
        })
    });
    listed.join().unwrap_or_default()
}

/// One NV12 sample of `width`×`height` as I420, no wider than we send.
fn i420(sample: &IMFSample, width: u32, height: u32) -> Result<Option<I420Buffer>> {
    let (w, h) = (width as usize, height as usize);
    // SAFETY: the buffer is read only between Lock and Unlock, within the length Lock reports.
    unsafe {
        // Contiguous: rows without padding.
        let bytes = sample.ConvertToContiguousBuffer()?;
        let mut data = std::ptr::null_mut();
        let mut len = 0;
        bytes.Lock(&mut data, None, Some(&mut len))?;
        let buffer = (len as usize >= w * h * 3 / 2).then(|| {
            let raw = std::slice::from_raw_parts(data, w * h * 3 / 2);
            let mut buffer = I420Buffer::new(width, height);
            let (dst_y, dst_u, dst_v) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            nv12_to_i420(
                &raw[..w * h],
                width,
                &raw[w * h..],
                width,
                y,
                dst_y,
                u,
                dst_u,
                v,
                dst_v,
                width as i32,
                height as i32,
            );
            buffer
        });
        bytes.Unlock()?;
        Ok(buffer.map(|mut buffer| {
            if width <= WIDTH {
                return buffer;
            }
            buffer.scale(WIDTH as i32, ((height * WIDTH / width) & !1) as i32)
        }))
    }
}

fn read(id: &str, feed: &Feed) -> Result<()> {
    let Some(source) = camera(id)? else {
        feed.fail("no camera");
        return Ok(());
    };
    let wanted = attributes()?;
    // SAFETY: Media Foundation objects made and used on this thread only; out pointers are locals.
    unsafe {
        wanted.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &wanted)?;
        let format = MFCreateMediaType()?;
        format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        format.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader.SetCurrentMediaType(STREAM, None, &format)?;
        while !feed.stopped() {
            let mut flags = 0;
            let mut sample = None;
            reader.ReadSample(STREAM, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 {
                feed.fail("the camera stopped");
                break;
            }
            let Some(sample) = sample else {
                continue;
            };
            // Asked every time: the device may change size.
            let size = reader.GetCurrentMediaType(STREAM)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as u32, size as u32);
            if let Some(buffer) = i420(&sample, width, height)? {
                feed.frame(buffer, VideoRotation::VideoRotation0);
            }
        }
        source.Shutdown()?;
    }
    Ok(())
}

pub(super) fn start(source: &str, _back: bool, feed: Arc<Feed>) -> std::io::Result<Device> {
    let id = source.to_owned();
    std::thread::Builder::new()
        .name("call-camera".into())
        .spawn(move || {
            with_media_foundation(|started| {
                if let Err(error) = started.and_then(|()| read(&id, &feed)) {
                    feed.fail(&error.message());
                }
            });
        })?;
    Ok(Device)
}
