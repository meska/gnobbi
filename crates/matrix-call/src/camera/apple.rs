//! The camera on macOS and iOS, through AVFoundation. One thread owns the session: it asks for the
//! permission, starts, and stops when the call drops the camera or no picture comes any more.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use livekit::webrtc::native::yuv_helper::nv12_to_i420;
use livekit::webrtc::video_frame::{I420Buffer, VideoRotation};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput,
    AVCaptureOutput, AVCaptureSession, AVCaptureSessionPreset640x480, AVCaptureVideoDataOutput,
    AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaTypeVideo,
};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight,
    CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags,
    CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};

use super::Feed;

/// A camera that shows nothing for this long is gone (unplugged, or taken by the system).
const SILENT: Duration = Duration::from_secs(5);

/// The thread watches the feed and stops by itself.
pub(super) struct Device;

struct Ivars {
    feed: Arc<Feed>,
    start: Instant,
    /// Milliseconds after `start` of the newest picture.
    last: Arc<AtomicU64>,
    /// Degrees clockwise to upright.
    turn: Arc<AtomicU32>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the ivars are Send.
    #[unsafe(super(NSObject))]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Delegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            let ivars = self.ivars();
            ivars.last.store(ivars.start.elapsed().as_millis() as u64, Ordering::Relaxed);
            if let Some(buffer) = i420(sample) {
                let rotation = match ivars.turn.load(Ordering::Relaxed) {
                    90 => VideoRotation::VideoRotation90,
                    180 => VideoRotation::VideoRotation180,
                    270 => VideoRotation::VideoRotation270,
                    _ => VideoRotation::VideoRotation0,
                };
                ivars.feed.frame(buffer, rotation);
            }
        }
    }
);

fn i420(sample: &CMSampleBuffer) -> Option<I420Buffer> {
    // SAFETY: the sample is live for the callback; the planes are read only while locked, with the
    // sizes CoreVideo reports for them.
    unsafe {
        let pixels = sample.image_buffer()?;
        if CVPixelBufferLockBaseAddress(&pixels, CVPixelBufferLockFlags::ReadOnly) != 0 {
            return None;
        }
        // I420 wants even sides.
        let width = CVPixelBufferGetWidth(&pixels) & !1;
        let height = CVPixelBufferGetHeight(&pixels) & !1;
        let luma = CVPixelBufferGetBaseAddressOfPlane(&pixels, 0).cast::<u8>();
        let chroma = CVPixelBufferGetBaseAddressOfPlane(&pixels, 1).cast::<u8>();
        let stride_y = CVPixelBufferGetBytesPerRowOfPlane(&pixels, 0);
        let stride_uv = CVPixelBufferGetBytesPerRowOfPlane(&pixels, 1);
        let buffer = (!luma.is_null() && !chroma.is_null() && width > 0 && height > 0).then(|| {
            let mut buffer = I420Buffer::new(width as u32, height as u32);
            let (dst_y, dst_u, dst_v) = buffer.strides();
            let (y, u, v) = buffer.data_mut();
            nv12_to_i420(
                std::slice::from_raw_parts(luma, stride_y * height),
                stride_y as u32,
                std::slice::from_raw_parts(chroma, stride_uv * height / 2),
                stride_uv as u32,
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
        CVPixelBufferUnlockBaseAddress(&pixels, CVPixelBufferLockFlags::ReadOnly);
        buffer
    }
}

/// Asks once; blocks while the system prompt is up.
fn allowed(feed: &Feed) -> bool {
    // SAFETY: plain class calls with AVFoundation's own constant; the block is copied by the system.
    unsafe {
        let Some(video) = AVMediaTypeVideo else {
            return false;
        };
        match AVCaptureDevice::authorizationStatusForMediaType(video) {
            AVAuthorizationStatus::Authorized => true,
            AVAuthorizationStatus::NotDetermined => {
                let (answer, answered) = mpsc::channel();
                AVCaptureDevice::requestAccessForMediaType_completionHandler(
                    video,
                    &RcBlock::new(move |ok: Bool| {
                        let _ = answer.send(ok.as_bool());
                    }),
                );
                loop {
                    match answered.recv_timeout(Duration::from_millis(200)) {
                        Ok(ok) => return ok,
                        Err(mpsc::RecvTimeoutError::Timeout) if !feed.stopped() => {}
                        Err(_) => return false,
                    }
                }
            }
            _ => false,
        }
    }
}

#[cfg(target_os = "ios")]
fn device(_id: &str, back: bool) -> Option<Retained<AVCaptureDevice>> {
    use objc2_av_foundation::{AVCaptureDevicePosition, AVCaptureDeviceTypeBuiltInWideAngleCamera};
    let position = if back {
        AVCaptureDevicePosition::Back
    } else {
        AVCaptureDevicePosition::Front
    };
    // SAFETY: AVFoundation's own constants.
    unsafe {
        AVCaptureDevice::defaultDeviceWithDeviceType_mediaType_position(
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVMediaTypeVideo,
            position,
        )
    }
}

/// The camera `id`, else the one chosen in the system.
#[cfg(target_os = "macos")]
fn device(id: &str, _back: bool) -> Option<Retained<AVCaptureDevice>> {
    // SAFETY: AVFoundation's own constant.
    unsafe {
        AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id))
            .or_else(|| AVCaptureDevice::defaultDeviceWithMediaType(AVMediaTypeVideo?))
    }
}

/// Listing asks no permission.
#[cfg(target_os = "macos")]
pub(super) fn cameras() -> Vec<(String, String)> {
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: AVFoundation's own constant and plain getters.
        #[allow(deprecated)] // the discovery session wants a list of device types
        unsafe {
            let Some(video) = AVMediaTypeVideo else {
                return Vec::new();
            };
            AVCaptureDevice::devicesWithMediaType(video)
                .iter()
                .map(|d| (d.uniqueID().to_string(), d.localizedName().to_string()))
                .collect()
        }
    })
}

/// Front or back only.
#[cfg(target_os = "ios")]
pub(super) fn cameras() -> Vec<(String, String)> {
    Vec::new()
}

/// The sensor of a phone is landscape: how far its pictures are from upright follows the way the
/// window is turned, which only the main thread knows.
#[cfg(target_os = "ios")]
fn follow_orientation(turn: &Arc<AtomicU32>, back: bool) {
    use objc2_ui_kit::{UIApplication, UIInterfaceOrientation as Way};
    let turn = turn.clone();
    DispatchQueue::main().exec_async(move || {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return;
        };
        #[allow(deprecated)] // one window
        let Some(scene) = UIApplication::sharedApplication(mtm)
            .keyWindow()
            .and_then(|window| window.windowScene())
        else {
            return;
        };
        #[allow(deprecated)] // effectiveGeometry is iOS 16+
        let way = scene.interfaceOrientation();
        let degrees = match way {
            Way::LandscapeRight => if back { 0 } else { 180 },
            Way::LandscapeLeft => if back { 180 } else { 0 },
            Way::PortraitUpsideDown => 270,
            _ => 90,
        };
        turn.store(degrees, Ordering::Relaxed);
    });
}

#[cfg(target_os = "macos")]
fn follow_orientation(_turn: &Arc<AtomicU32>, _back: bool) {}

/// `Err`: why there is no picture.
fn run(id: &str, back: bool, feed: &Arc<Feed>) -> Result<(), &'static str> {
    if !allowed(feed) {
        return Err("no permission");
    }
    let device = device(id, back).ok_or("no camera")?;
    let turn = Arc::new(AtomicU32::new(if cfg!(target_os = "ios") { 90 } else { 0 }));
    follow_orientation(&turn, back);
    let last = Arc::new(AtomicU64::new(0));
    let start = Instant::now();
    let delegate = Delegate::alloc().set_ivars(Ivars {
        feed: feed.clone(),
        start,
        last: last.clone(),
        turn: turn.clone(),
    });
    // SAFETY: NSObject's plain initializer.
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    let queue = DispatchQueue::new("gnobbi.call-camera", None);
    // SAFETY: the session is built and used by this thread alone; the delegate outlives it here
    // and its callbacks come on `queue`.
    unsafe {
        let session = AVCaptureSession::new();
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
            .map_err(|_| "camera not usable")?;
        let output = AVCaptureVideoDataOutput::new();
        // CFString and NSString are toll-free bridged.
        let key: &NSString = &*std::ptr::from_ref(kCVPixelBufferPixelFormatTypeKey).cast();
        let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        let format: &AnyObject = &format;
        output.setVideoSettings(Some(&NSDictionary::from_slices(&[key], &[format])));
        output.setAlwaysDiscardsLateVideoFrames(true);
        output.setSampleBufferDelegate_queue(
            Some(ProtocolObject::from_ref(&*delegate)),
            Some(&queue),
        );
        if !session.canAddInput(&input) || !session.canAddOutput(&output) {
            return Err("camera not usable");
        }
        session.addInput(&input);
        session.addOutput(&output);
        if session.canSetSessionPreset(AVCaptureSessionPreset640x480) {
            session.setSessionPreset(AVCaptureSessionPreset640x480);
        }
        session.startRunning();
        let mut silent = false;
        while !feed.stopped() && !silent {
            std::thread::sleep(Duration::from_millis(200));
            follow_orientation(&turn, back);
            silent = start.elapsed().saturating_sub(Duration::from_millis(last.load(Ordering::Relaxed)))
                > SILENT;
        }
        session.stopRunning();
        output.setSampleBufferDelegate_queue(None, None);
        if silent {
            return Err("no picture from the camera");
        }
    }
    Ok(())
}

pub(super) fn start(source: &str, back: bool, feed: Arc<Feed>) -> std::io::Result<Device> {
    let id = source.to_owned();
    std::thread::Builder::new()
        .name("call-camera".into())
        .spawn(move || {
            objc2::rc::autoreleasepool(|_| {
                if let Err(why) = run(&id, back, &feed) {
                    feed.fail(why);
                }
            });
        })?;
    Ok(Device)
}
