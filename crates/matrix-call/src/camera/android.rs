//! The camera on Android: `CallCamera.java` runs libwebrtc.jar's `Camera2Capturer`, asks for the
//! permission, and hands the pictures back through the two native methods below.

use std::sync::{Arc, Mutex, OnceLock};

use jni::JNIEnv;
use jni::JavaVM;
use jni::objects::{GlobalRef, JByteBuffer, JClass, JObject, JValue};
use jni::sys::{jint, jlong};
use livekit::webrtc::video_frame::{I420Buffer, VideoRotation};

use super::Feed;

struct Java {
    vm: JavaVM,
    class: GlobalRef,
    context: GlobalRef,
}

static JAVA: OnceLock<Java> = OnceLock::new();
/// The running camera, by the number Java knows it as.
static FEED: Mutex<(i64, Option<Arc<Feed>>)> = Mutex::new((0, None));

/// From [`crate::init_android`], on a thread Java entered: only there is the app's class visible.
pub(crate) fn init(env: &mut JNIEnv, context: &JObject) {
    let java = (|| -> jni::errors::Result<Java> {
        let class = env.find_class("net/meskatech/gnobbi/CallCamera")?;
        Ok(Java {
            class: env.new_global_ref(class)?,
            context: env.new_global_ref(context)?,
            vm: env.get_java_vm()?,
        })
    })();
    match java {
        Ok(java) => {
            let _ = JAVA.set(java);
        }
        Err(error) => {
            let _ = env.exception_clear();
            tracing::warn!(%error, "call camera of Android not initialised");
        }
    }
}

pub(super) struct Device(i64);

fn feed(id: i64) -> Option<Arc<Feed>> {
    let current = FEED.lock().unwrap_or_else(|e| e.into_inner());
    (current.0 == id).then(|| current.1.clone()).flatten()
}

fn java(method: &str, signature: &str, args: &[JValue], context: bool) -> std::io::Result<()> {
    let java = JAVA.get().ok_or_else(|| std::io::Error::other("no Java camera"))?;
    let mut env = java.vm.attach_current_thread().map_err(std::io::Error::other)?;
    let class: &JClass = java.class.as_obj().into();
    let mut all = Vec::with_capacity(args.len() + 1);
    if context {
        all.push(JValue::Object(java.context.as_obj()));
    }
    all.extend_from_slice(args);
    let result = env.call_static_method(class, method, signature, &all);
    if result.is_err() {
        let _ = env.exception_clear();
    }
    result.map(drop).map_err(std::io::Error::other)
}

/// Front or back only.
pub(super) fn cameras() -> Vec<(String, String)> {
    Vec::new()
}

pub(super) fn start(_source: &str, back: bool, new: Arc<Feed>) -> std::io::Result<Device> {
    let id = {
        let mut current = FEED.lock().unwrap_or_else(|e| e.into_inner());
        current.0 += 1;
        current.1 = Some(new);
        current.0
    };
    let device = Device(id);
    java(
        "start",
        "(Landroid/content/Context;JZ)V",
        &[JValue::Long(id), JValue::Bool(back.into())],
        true,
    )?;
    Ok(device)
}

impl Drop for Device {
    fn drop(&mut self) {
        {
            let mut current = FEED.lock().unwrap_or_else(|e| e.into_inner());
            if current.0 == self.0 {
                current.1 = None;
            }
        }
        if let Err(error) = java("stop", "(J)V", &[JValue::Long(self.0)], false) {
            tracing::warn!(%error, "call camera not stopped");
        }
    }
}

/// The three planes of an I420 picture, each with its row stride.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_net_meskatech_gnobbi_CallCamera_nativeFrame<'l>(
    env: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
    y: JByteBuffer<'l>,
    stride_y: jint,
    u: JByteBuffer<'l>,
    stride_u: jint,
    v: JByteBuffer<'l>,
    stride_v: jint,
    width: jint,
    height: jint,
    rotation: jint,
) {
    let Some(feed) = feed(id) else {
        return;
    };
    if width <= 0 || height <= 0 {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    let mut buffer = I420Buffer::new(width as u32, height as u32);
    let (dst_y, dst_u, dst_v) = buffer.strides();
    let (to_y, to_u, to_v) = buffer.data_mut();
    let copy = |from: &JByteBuffer, stride: jint, to: &mut [u8], to_stride: u32, row: usize, rows: usize| {
        let (Ok(at), Ok(len)) = (
            env.get_direct_buffer_address(from),
            env.get_direct_buffer_capacity(from),
        ) else {
            return false;
        };
        let stride = stride.max(0) as usize;
        if stride < row || len < stride * (rows - 1) + row {
            return false;
        }
        // SAFETY: a direct buffer of `len` bytes, alive for this call.
        let from = unsafe { std::slice::from_raw_parts(at, len) };
        for i in 0..rows {
            to[i * to_stride as usize..][..row].copy_from_slice(&from[i * stride..][..row]);
        }
        true
    };
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    if !(copy(&y, stride_y, to_y, dst_y, w, h)
        && copy(&u, stride_u, to_u, dst_u, cw, ch)
        && copy(&v, stride_v, to_v, dst_v, cw, ch))
    {
        return;
    }
    let rotation = match rotation {
        90 => VideoRotation::VideoRotation90,
        180 => VideoRotation::VideoRotation180,
        270 => VideoRotation::VideoRotation270,
        _ => VideoRotation::VideoRotation0,
    };
    feed.frame(buffer, rotation);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_net_meskatech_gnobbi_CallCamera_nativeFailed<'l>(
    _: JNIEnv<'l>,
    _: JClass<'l>,
    id: jlong,
) {
    if let Some(feed) = feed(id) {
        feed.fail("refused, missing or taken by another app");
    }
}
