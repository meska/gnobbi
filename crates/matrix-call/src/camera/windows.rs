//! The camera on Windows, through Media Foundation's source reader, which also converts to NV12.
//! shortcut: the first camera of the list; a choice in Settings when somebody has two.

use std::sync::Arc;

use livekit::webrtc::native::yuv_helper::nv12_to_i420;
use livekit::webrtc::video_frame::{I420Buffer, VideoRotation};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFMediaSource, IMFSample, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION, MFCreateAttributes,
    MFCreateMediaType, MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFMediaType_Video,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::core::Result;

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

fn first_camera() -> Result<Option<IMFMediaSource>> {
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
        let cameras: Vec<_> = (0..count as usize)
            .filter_map(|i| std::ptr::read(list.add(i)))
            .collect();
        CoTaskMemFree(Some(list.cast()));
        cameras
            .first()
            .map(|camera| camera.ActivateObject::<IMFMediaSource>())
            .transpose()
    }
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

fn read(feed: &Feed) -> Result<()> {
    let Some(source) = first_camera()? else {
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

pub(super) fn start(_source: &str, _back: bool, feed: Arc<Feed>) -> std::io::Result<Device> {
    std::thread::Builder::new()
        .name("call-camera".into())
        .spawn(move || {
            // SAFETY: paired with the shutdown and uninitialize below on the same thread.
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let started = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) };
            if let Err(error) = started.and_then(|()| read(&feed)) {
                feed.fail(&error.message());
            }
            unsafe {
                let _ = MFShutdown();
                if com.is_ok() {
                    CoUninitialize();
                }
            }
        })?;
    Ok(Device)
}
