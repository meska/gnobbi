//! CoreLocation: «When In Use» permission (asked here, the first time) and one `requestLocation` reading. Main thread only;
//! the manager keeps its delegate weakly, so both stay in `LIVE` until the answer.
use super::{Outcome, finish};
use matrix_domain::Fix;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::ProtocolObject,
};
use objc2_core_location::{CLAuthorizationStatus, CLLocation, CLLocationManager, CLLocationManagerDelegate};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use std::cell::{Cell, RefCell};

/// CoreLocation's `kCLErrorDenied`.
const CL_ERROR_DENIED: isize = 1;

struct Ivars {
    /// `requestLocation` was already called (the authorization callback may arrive twice).
    reading: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl CLLocationManagerDelegate for Delegate {
        #[unsafe(method(locationManagerDidChangeAuthorization:))]
        #[allow(non_snake_case)]
        unsafe fn locationManagerDidChangeAuthorization(&self, manager: &CLLocationManager) {
            self.proceed(manager);
        }

        #[unsafe(method(locationManager:didUpdateLocations:))]
        #[allow(non_snake_case)]
        unsafe fn locationManager_didUpdateLocations(&self, _: &CLLocationManager, locations: &NSArray<CLLocation>) {
            let outcome = locations.lastObject().map_or(Outcome::Unavailable, |l| {
                // SAFETY: plain property reads of a delivered CLLocation.
                let (c, u) = unsafe { (l.coordinate(), l.horizontalAccuracy()) };
                // A negative accuracy means the coordinate is not valid.
                if u < 0. { Outcome::Unavailable } else { Fix::new(c.latitude, c.longitude, Some(u)).map_or(Outcome::Unavailable, Outcome::Fix) }
            });
            done(outcome);
        }

        #[unsafe(method(locationManager:didFailWithError:))]
        #[allow(non_snake_case)]
        unsafe fn locationManager_didFailWithError(&self, _: &CLLocationManager, error: &NSError) {
            done(if error.code() == CL_ERROR_DENIED { Outcome::Denied } else { Outcome::Unavailable });
        }
    }
);

impl Delegate {
    /// The authorization is known (answered now, or already before): read once, or report the refusal. «Not determined»
    /// means the system prompt is still up; its answer comes back here.
    fn proceed(&self, manager: &CLLocationManager) {
        // SAFETY: plain CLLocationManager calls on the main thread.
        let status = unsafe { manager.authorizationStatus() };
        if status == CLAuthorizationStatus::AuthorizedWhenInUse || status == CLAuthorizationStatus::AuthorizedAlways {
            if !self.ivars().reading.replace(true) {
                unsafe { manager.requestLocation() };
            }
        } else if status != CLAuthorizationStatus::NotDetermined {
            done(Outcome::Denied); // refused, or restricted by the parent or the device policy
        }
    }
}

thread_local! {
    static LIVE: RefCell<Option<(Retained<CLLocationManager>, Retained<Delegate>)>> = const { RefCell::new(None) };
}

fn done(outcome: Outcome) {
    LIVE.with(|l| l.borrow_mut().take());
    finish(outcome);
}

/// A new manager per reading, so no update outlives it (`requestLocation` delivers once and stops by itself).
pub fn request() {
    let Some(mtm) = MainThreadMarker::new() else { return finish(Outcome::Unavailable) };
    // SAFETY: plain CoreLocation calls on the main thread; the delegate is kept alive by LIVE.
    unsafe {
        if !CLLocationManager::locationServicesEnabled_class() {
            return finish(Outcome::Unavailable);
        }
        let delegate = Delegate::alloc(mtm).set_ivars(Ivars { reading: Cell::new(false) });
        let delegate: Retained<Delegate> = msg_send![super(delegate), init];
        let manager = CLLocationManager::new();
        manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        LIVE.with(|l| *l.borrow_mut() = Some((manager.clone(), delegate.clone())));
        if manager.authorizationStatus() == CLAuthorizationStatus::NotDetermined {
            manager.requestWhenInUseAuthorization();
        } else {
            delegate.proceed(&manager);
        }
    }
}
