//! One picture from the phone's camera, for reading the other device's verification code: the system camera screen (iOS
//! UIImagePickerController, Android `ACTION_IMAGE_CAPTURE`), which asks for the permission itself. Desktop: no camera offered.
//! shortcut: a still picture through the system screen, no live viewfinder; upgrade with AVCaptureSession / CameraX frames.
use std::sync::Mutex;

/// What the camera is doing: `Open` until the system screen answers, then `Got` (`None`: closed without a picture),
/// `Reading` while a thread looks for the code in the picture, then `Done`.
enum State {
    Idle,
    Open,
    Got(Option<Vec<u8>>),
    Reading,
    Done(Scan),
}

/// The outcome of one camera trip.
pub enum Scan {
    /// Closed without a picture.
    Cancelled,
    /// A picture without a readable code.
    NoCode,
    /// The bytes of the code.
    Code(Vec<u8>),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);
/// The context to wake when the answer arrives from another thread.
static WAKE: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether this device has a camera to offer.
pub fn available() -> bool {
    cfg!(any(target_os = "ios", target_os = "android"))
}

/// Opens the camera screen once; a second call while it is open does nothing. An answer nobody read (the flow
/// changed while the camera was open) is dropped, never handed to the next verification.
pub fn start(ctx: &eframe::egui::Context) {
    {
        let mut s = state();
        if matches!(*s, State::Open) {
            return;
        }
        *s = State::Open;
    }
    *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx.clone());
    open();
}

/// The answer, once; `None` while the camera is open or the picture is being read. The picture is decoded off the UI thread.
pub fn poll(ctx: &eframe::egui::Context) -> Option<Scan> {
    let mut s = state();
    match std::mem::replace(&mut *s, State::Idle) {
        State::Got(None) => Some(Scan::Cancelled),
        State::Got(Some(photo)) => {
            *s = State::Reading;
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let scan = matrix_engine::verification::read_qr(&photo).map_or(Scan::NoCode, Scan::Code);
                let mut s = state();
                // Dropped if a new camera trip began meanwhile.
                if matches!(*s, State::Reading) {
                    *s = State::Done(scan);
                    ctx.request_repaint();
                }
            });
            None
        }
        State::Done(scan) => Some(scan),
        keep @ (State::Open | State::Reading) => {
            *s = keep;
            None
        }
        State::Idle => Some(Scan::Cancelled), // the model asked for the camera and nothing runs: it must not wait forever
    }
}

fn finish(photo: Option<Vec<u8>>) {
    *state() = State::Got(photo);
    if let Some(ctx) = WAKE.lock().unwrap_or_else(|e| e.into_inner()).take() {
        ctx.request_repaint();
    }
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn open() {
    finish(None);
}

/// Android: `MainActivity.takePhoto`; the answer comes back through `Native.onShot` with the path of the picture, empty if none.
#[cfg(target_os = "android")]
fn open() {
    use jni::{jni_sig, jni_str, objects::JObject};
    let (Ok(vm_ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return finish(None) };
    // SAFETY: as in pick::ask_android.
    let vm = unsafe { jni::JavaVM::from_raw(vm_ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        env.call_method(&activity, jni_str!("takePhoto"), jni_sig!("()Z"), &[])?.z()
    });
    if !matches!(res, Ok(true)) {
        log::warn!("gnobbi camera: {res:?}");
        finish(None);
    }
}

#[cfg(target_os = "android")]
mod jni_entry {
    use jni::{errors::LogErrorAndDefault, objects::{JClass, JString}, EnvUnowned};

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnShot<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, path: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let path = path.try_to_string(env)?;
            // The picture is read and deleted here: it is a code for this verification only.
            let photo = (!path.is_empty()).then(|| std::fs::read(&path).ok()).flatten();
            let _ = std::fs::remove_file(&path);
            super::finish(photo);
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }
}

#[cfg(target_os = "ios")]
fn open() {
    ios::open();
}

#[cfg(target_os = "ios")]
mod ios {
    use objc2::{
        define_class, msg_send,
        rc::Retained,
        runtime::AnyObject,
        MainThreadMarker, MainThreadOnly,
    };
    use objc2_foundation::{NSDictionary, NSObject, NSObjectProtocol, NSString};
    use objc2_ui_kit::{
        UIApplication, UIImage, UIImagePickerController, UIImagePickerControllerDelegate, UIImagePickerControllerOriginalImage,
        UIImagePickerControllerSourceType, UINavigationControllerDelegate,
    };
    use std::cell::RefCell;

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = ()]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}
        unsafe impl UINavigationControllerDelegate for Delegate {}

        unsafe impl UIImagePickerControllerDelegate for Delegate {
            #[unsafe(method(imagePickerController:didFinishPickingMediaWithInfo:))]
            #[allow(non_snake_case)]
            unsafe fn imagePickerController_didFinishPickingMediaWithInfo(&self, picker: &UIImagePickerController, info: &NSDictionary<NSString, AnyObject>) {
                picker.dismissViewControllerAnimated_completion(true, None);
                LIVE.with(|l| *l.borrow_mut() = None);
                // SAFETY: the key is a constant of UIKit; the value under it is a UIImage.
                let image = unsafe { info.objectForKey(UIImagePickerControllerOriginalImage) };
                let photo = image
                    .and_then(|i| i.downcast::<UIImage>().ok())
                    .and_then(|i| i.jpeg_representation(0.8))
                    .map(|data| data.to_vec());
                super::finish(photo);
            }

            #[unsafe(method(imagePickerControllerDidCancel:))]
            #[allow(non_snake_case)]
            unsafe fn imagePickerControllerDidCancel(&self, picker: &UIImagePickerController) {
                picker.dismissViewControllerAnimated_completion(true, None);
                LIVE.with(|l| *l.borrow_mut() = None);
                super::finish(None);
            }
        }
    );

    thread_local! {
        /// The picker keeps its delegate weakly: this holds the one of the open screen (main thread only).
        static LIVE: RefCell<Option<Retained<Delegate>>> = const { RefCell::new(None) };
    }

    pub fn open() {
        let Some(mtm) = MainThreadMarker::new() else { return super::finish(None) };
        if !UIImagePickerController::isSourceTypeAvailable(UIImagePickerControllerSourceType::Camera, mtm) {
            return super::finish(None);
        }
        #[allow(deprecated)] // as in pick::share
        let Some(root) = UIApplication::sharedApplication(mtm).keyWindow().and_then(|w| w.rootViewController()) else { return super::finish(None) };
        let mut top = root;
        while let Some(next) = top.presentedViewController() { top = next; }
        let delegate = Delegate::alloc(mtm).set_ivars(());
        let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
        let picker = UIImagePickerController::new(mtm);
        picker.setSourceType(UIImagePickerControllerSourceType::Camera);
        let delegate_ref: &AnyObject = &delegate;
        // SAFETY: the delegate implements UIImagePickerControllerDelegate and is kept alive by LIVE.
        unsafe { picker.setDelegate(Some(delegate_ref)) };
        LIVE.with(|l| *l.borrow_mut() = Some(delegate));
        top.presentViewController_animated_completion(&picker, true, None);
    }
}
