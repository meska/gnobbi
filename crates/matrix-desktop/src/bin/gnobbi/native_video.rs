//! The fullscreen video of the viewer on iOS: the player of the app (the same AVPlayer, so the video stays in memory)
//! shown by AVKit's AVPlayerViewController, modally over the egui view. Native controls, AirPlay route button, rotation and
//! safe area come with the controller; Picture in Picture needs the `audio` background mode (Info-device.plist) and the
//! Playback audio session (`matrix_desktop::audio_session`, on only while the video has sound). What happens to it is told to `matrix_engine::native_fullscreen`.
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::{AnyClass, AnyObject, Bool}};
use objc2_foundation::{NSObject, NSObjectProtocol};
use objc2_ui_kit::{UIApplication, UIViewController};
use std::{cell::RefCell, rc::Rc};

#[link(name = "AVKit", kind = "framework")]
unsafe extern "C" {}

/// What the controller's delegate reports; `Native::take` hands them over once per frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Raw {
    PipStarted,
    /// The user tapped «restore» on the Picture in Picture window: the controller is presented again.
    Restore,
    PipStopped,
}

type Queue = Rc<RefCell<Vec<Raw>>>;

struct Ivars {
    queue: Queue,
    controller: Retained<UIViewController>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    // AVPlayerViewControllerDelegate: the controller only asks `respondsToSelector:`, so no protocol binding (objc2-av-kit) is needed.
    impl Delegate {
        #[unsafe(method(playerViewControllerWillStartPictureInPicture:))]
        fn will_start_pip(&self, _: &AnyObject) {
            self.ivars().queue.borrow_mut().push(Raw::PipStarted);
        }

        #[unsafe(method(playerViewControllerDidStopPictureInPicture:))]
        fn did_stop_pip(&self, _: &AnyObject) {
            self.ivars().queue.borrow_mut().push(Raw::PipStopped);
        }

        #[unsafe(method(playerViewController:restoreUserInterfaceForPictureInPictureStopWithCompletionHandler:))]
        fn restore(&self, _: &AnyObject, done: &block2::Block<dyn Fn(Bool)>) {
            let ok = top_controller(MainThreadMarker::from(self)).is_some_and(|top| {
                let controller = &self.ivars().controller;
                top.presentViewController_animated_completion(controller, true, None);
                true
            });
            if ok { self.ivars().queue.borrow_mut().push(Raw::Restore); }
            done.call((Bool::new(ok),));
        }
    }
);

fn top_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
    #[allow(deprecated)] // as in pick::share
    let mut top = UIApplication::sharedApplication(mtm).keyWindow().and_then(|w| w.rootViewController())?;
    while let Some(next) = top.presentedViewController() { top = next; }
    Some(top)
}

/// A controller on screen (or in Picture in Picture); dropping it takes it off.
pub struct Native {
    controller: Retained<UIViewController>,
    // The controller keeps its delegate weakly.
    _delegate: Retained<Delegate>,
    queue: Queue,
}

/// Shows `player` (an AVPlayer) in an AVPlayerViewController over the app; `None` when it cannot (then the egui viewer plays on).
pub fn present(player: &AnyObject) -> Option<Native> {
    let mtm = MainThreadMarker::new()?;
    let top = top_controller(mtm)?;
    let class = AnyClass::get(c"AVPlayerViewController")?;
    // SAFETY: AVPlayerViewController is a UIViewController; the selectors are its documented properties.
    let controller: Retained<UIViewController> = unsafe { msg_send![class, new] };
    let queue = Queue::default();
    let delegate: Retained<Delegate> = unsafe { msg_send![super(Delegate::alloc(mtm).set_ivars(Ivars { queue: queue.clone(), controller: controller.clone() })), init] };
    unsafe {
        let _: () = msg_send![&*controller, setPlayer: player];
        let _: () = msg_send![&*controller, setShowsPlaybackControls: Bool::YES];
        let _: () = msg_send![&*controller, setAllowsPictureInPicturePlayback: Bool::new(matrix_engine::native_fullscreen::ALLOWS_PIP)];
        let _: () = msg_send![&*controller, setCanStartPictureInPictureAutomaticallyFromInline: Bool::new(matrix_engine::native_fullscreen::ALLOWS_PIP)];
        let _: () = msg_send![&*controller, setDelegate: &*delegate];
        let _: () = msg_send![&*controller, setModalPresentationStyle: 0isize]; // UIModalPresentationFullScreen: rotates with the app, safe area by AVKit
    }
    top.presentViewController_animated_completion(&controller, true, None);
    Some(Native { controller, _delegate: delegate, queue })
}

impl Native {
    pub fn take(&self) -> Vec<Raw> {
        std::mem::take(&mut *self.queue.borrow_mut())
    }

    /// Nothing presents the controller any more: the user closed it (or Picture in Picture took it over).
    pub fn gone(&self) -> bool {
        self.controller.presentingViewController().is_none()
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: clears the weak delegate; a late callback then finds nobody.
        unsafe { let _: () = msg_send![&*self.controller, setDelegate: std::ptr::null::<AnyObject>()]; }
        if self.controller.presentingViewController().is_some() {
            self.controller.dismissViewControllerAnimated_completion(true, None);
        }
    }
}
