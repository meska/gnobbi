//! Wakes the UI when a worker hands it something: the UI sleeps between events instead of polling.
use std::sync::{Arc, Mutex};

type Hook = Arc<dyn Fn() + Send + Sync>;
static HOOK: Mutex<Option<Hook>> = Mutex::new(None);

/// The UI installs its repaint request once; the last call wins.
pub fn set(f: impl Fn() + Send + Sync + 'static) {
    *HOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
}

/// Called by every producer that feeds the UI, after the value is queued.
pub fn now() {
    let hook = HOOK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(hook) = hook {
        hook();
    }
}
